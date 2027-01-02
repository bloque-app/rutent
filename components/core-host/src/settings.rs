//! The deployment's settings (`T-030-01` (2), `REQ-OPS-4`): one file per deployment, read once at start-up, JSON, and
//! refused whole on any field the core host doesn't read, at any depth, so a misspelt or stale setting never passes as
//! its default.
//!
//! Nothing here has a default value. Every setting the core host runs on is written in the file, the staging that
//! replaces `Lifecycle::default()` among them (`F-030`'s notes name each value of the example file and the reason for
//! it); the one exception is the key store's own settings, `rutent_prov::keys::KeyStoreSettings`, whose CA file and
//! namespace may be left out (an HTTPS store is refused without its CA file). What a setting names but doesn't hold (a
//! certificate, the proxy's own settings, a token) is a path, read when the host starts; a key is a name in the key
//! store (`T-030-05`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use rutent_contracts::core_internal::{ActorKind, Count, Role};
use rutent_contracts::provider_role::OuterNode;
use rutent_contracts::router_api::SlippageLimit;
use rutent_prov::keys::KeyStoreSettings;
use serde::Deserialize;

/// The settings file, whole.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The deployment's identity (`REQ-PRT-1`; `T-030-09` holds it apart from another deployment's): its name. Its
    /// operator key is the public half of [`Keys::operator`], never written here a second time.
    pub deployment: Identity,
    /// Who Core acts as, and the operator in whose name Core signs.
    pub actors: Actors,
    /// The deployment's private keys, by name in the key store.
    pub keys: Keys,
    /// The log: its name, the file of its store and of its copy.
    pub log: Log,
    /// The evidence store's directory, and its copy's.
    pub evidence: Evidence,
    /// The checkpoint store and its copy, the publication point, and the schedule fixed in advance (`REQ-AUD-14`).
    pub checkpoints: Checkpoints,
    /// The timer that runs Core's schedule (`T-030-04`).
    pub tick: Tick,
    /// Where the host writes its metrics once per tick (`T-033-02`). Left out, it writes none.
    #[serde(default)]
    pub metrics: Option<Metrics>,
    /// The module platform: its executables, its record, the credential proxy and the egress layer's roots, and
    /// the staging of upgrades.
    pub platform: Platform,
    /// Where the state machine's host runs.
    pub state_machine: StateMachine,
    /// The state machine's backups (`T-030-06`): where, and how often. Required: a deployment that takes none would lose
    /// every order since its start to a restore, and raise no signal (the row review of #405, M2).
    pub backup: Backup,
    /// How often the state machine's ended orders' archive rows are moved to its cold store (`T-030-06` (5)). Required,
    /// as `backup` is (the row review of #406, L3): a deployment that swept none would grow its replicas without bound.
    /// A host with no cold store, the purpose-built one, moves nothing on it.
    pub cold_sweep: ColdSweep,
    /// The operator's CA: its offline root and the intermediates accepted under it (`m4-operator-ca`), which the
    /// transport holds its callers to and Core's reader link holds each reader host to.
    pub operator_ca: OperatorCa,
    /// Core's transport (`T-030-03`): where it listens, its own certificate, and the logins revoked.
    pub transport: Transport,
    /// The release store and its copy, and the admission call's own bounds (`T-030-16`).
    pub releases: Releases,
    /// The prices Core quotes from: how long a price stays in force (`T-030-16`). Left out, an hour.
    #[serde(default)]
    pub prices: Prices,
    /// Core's adapter for each public network's reader service (`T-020-60`, `DEC-28`).
    pub readers: Readers,
    /// The notices channel.
    pub notices: Notices,
    /// The router's bounds that no operator setting names.
    pub routing: Routing,
    /// The catalogue's bound on balance checks (`REQ-CAT-4`).
    pub catalogue: Catalogue,
    /// The deployment's registers, which policy reads for what is the deployment's alone (`T-020-55`).
    pub registers: Registers,
    /// The operator's settings the deployment starts with (`T-030-14`): each set through the operator's decided
    /// command at the first start that finds the log holding none for its tuple or node, and the log's after that.
    pub first_start: FirstStart,
}

/// Why the settings can't be read.
#[derive(Debug)]
pub enum SettingsError {
    /// The file couldn't be read.
    Read(PathBuf, std::io::Error),
    /// The file isn't the core host's settings: a field unknown or missing, or a value of the wrong kind.
    Invalid(String),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingsError::Read(path, e) => write!(f, "{}: {e}", path.display()),
            SettingsError::Invalid(why) => write!(f, "the settings are refused: {why}"),
        }
    }
}

impl Settings {
    /// The settings in `text`.
    ///
    /// # Errors
    ///
    /// Where `text` isn't the core host's settings, an unknown field anywhere among the reasons.
    pub fn from_json(text: &str) -> Result<Self, SettingsError> {
        serde_json::from_str(text).map_err(|e| SettingsError::Invalid(e.to_string()))
    }

    /// The settings in the file at `path`.
    ///
    /// # Errors
    ///
    /// Where the file can't be read, or isn't the core host's settings.
    pub fn read(path: &Path) -> Result<Self, SettingsError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| SettingsError::Read(path.to_path_buf(), e))?;
        Self::from_json(&text)
    }

    /// Holds the settings to what the core host holds them to before it touches anything else: their own form, which
    /// reading them already did (every section it requires, none it doesn't know), and the registers they give, each
    /// permission and scope one the register knows (`crate::policy::Registers::from_settings`). It opens no store,
    /// key or socket, and writes nothing: `rutent-core-host check SETTINGS` runs it on the settings a deployment
    /// writes, so a section the core host comes to require fails the change that adds it.
    ///
    /// # Errors
    ///
    /// Where the registers are refused.
    pub fn check(&self) -> Result<(), SettingsError> {
        if let Some(state) = &self.platform.state {
            state.check().map_err(SettingsError::Invalid)?;
        }
        self.check_fails_closed()?;
        crate::policy::Registers::from_settings(
            &self.registers,
            &self.actors.operator.party,
            &self.actors.core.party,
        )
        .map(|_| ())
        .map_err(|e| SettingsError::Invalid(format!("the registers are refused: {e:?}")))?;
        self.platform.check_profile()
    }
}

impl Settings {
    /// The settings that would fail open, refused (`P-M1`, `C-M5`; the security review's pass 1): a safeguard a
    /// deployment's settings can switch off is one a production file switches off by leaving a line out.
    ///
    /// - A production deployment's providers each run in a cgroup of their own: `cgroup` is `"none"` only in a
    ///   development or a test deployment's settings.
    /// - A production deployment's providers' state, where the settings name a journal, is a production set
    ///   (`platform.state.profile`): a `standalone` or `test` set allows a set of one, which is no majority.
    /// - A production deployment stages its upgrades (`platform.staging`): `at_once` puts an accepted upgrade in
    ///   force the moment it starts, which is for a development or a test deployment alone.
    /// - Outside a development deployment, the settings name the deployments this one is held apart from
    ///   (`REQ-PRT-1`): an empty list skips the check that its name and keys differ from theirs.
    pub(crate) fn check_fails_closed(&self) -> Result<(), SettingsError> {
        let refused = |why: &str| Err(SettingsError::Invalid(why.to_owned()));
        let kind = self.deployment.kind;
        if kind.is_production() && self.platform.cgroup == Cgroup::None {
            return refused(
                "a production deployment's providers each run in a cgroup of their own: cgroup is a delegated subtree, not \"none\"",
            );
        }
        if kind.is_production() && self.platform.profile == rutent_prov::profile::Profile::Test {
            return refused(
                "a production deployment runs under the production profile: platform.profile is not the test profile, which turns the test powers on",
            );
        }
        if kind.is_production()
            && self
                .platform
                .state
                .as_ref()
                .is_some_and(|state| state.profile != StateProfile::Production)
        {
            return refused(
                "a production deployment keeps its providers' state in a production set: platform.state.profile is production, so a set of one is never taken for a majority",
            );
        }
        if kind.is_production() && self.platform.staging == Staging::AtOnce {
            return refused(
                "a production deployment stages its upgrades: platform.staging is `staged`, not `at_once`, which puts an upgrade in force with no share, window or answered operations first",
            );
        }
        if kind != Kind::Development && self.deployment.apart_from.is_empty() {
            return refused(
                "outside a development deployment the settings name the deployments this one is held apart from (deployment.apart_from)",
            );
        }
        Ok(())
    }
}

/// The deployment's identity.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// The deployment's name, which every statement made for it names.
    pub name: String,
    /// The deployments this one is held apart from (`REQ-PRT-1`, `T-030-09`): the test deployment's settings name
    /// production, and production's the test deployment. The core host refuses to start with a name or a key one of
    /// them names. Empty for a development run.
    #[serde(default)]
    pub apart_from: Vec<Apart>,
    /// What kind of deployment this is: `development`, `test` or `production`. Left out, it is production, so a file that
    /// forgets it is held to the strictest rules, never the loosest (`P-M1`, `C-M5`): only a file that says it is a
    /// development or a test deployment may run its providers with no cgroup, and only a development one may name no
    /// deployment to keep apart from.
    #[serde(default)]
    pub kind: Kind,
}

/// What a deployment is for. The default is the strictest: a settings file that doesn't say is production's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A developer's own run, on a laptop or in CI: no subtree is delegated, no other deployment is near.
    Development,
    /// The test deployment, held apart from production.
    Test,
    /// A production deployment.
    #[default]
    Production,
}

impl Kind {
    /// Whether this is production.
    pub fn is_production(self) -> bool {
        self == Kind::Production
    }
}

/// Another deployment, as this one's settings name it to stay apart from it (`T-030-09`): its name, and the public
/// halves of its keys, as its own settings and key store hold them. No key's value crosses between deployments.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Apart {
    /// Its name.
    pub name: String,
    /// The public keys of its operator, receipts, checkpoints and notices keys.
    pub keys: Vec<rutent_contracts::provider_role::PublicKey>,
}

/// One actor, as the log records it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Party {
    /// The accountable party.
    pub party: String,
    /// The actor itself.
    pub acts: String,
}

/// Who Core acts as, and the operator.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actors {
    /// Core, acting on its own account: a component in Core's role.
    pub core: Party,
    /// The operator, in whose name Core signs: a component in the operator's role.
    pub operator: Party,
}

/// The deployment's private keys (`T-030-05` (2)): each an Ed25519 seed, resolved by its name from the key store under
/// the deployment's name. Each key is of one purpose; none may be another.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keys {
    /// The key store: a KV version 2 store over OpenBao or Vault, and the path holding the keys.
    pub store: KeyStoreSettings,
    /// The file of the key store's token, readable by its owner alone: the deployment's secret delivery.
    pub token: PathBuf,
    /// The operator's key, which signs what Core states (`OperatorKey`).
    pub operator: String,
    /// The log's own key, which signs parties' receipts, never the operator's.
    pub receipts: String,
    /// The checkpointer's key, which signs the checkpoints (`REQ-AUD-14`), never the receipts' or the operator's.
    pub checkpoints: String,
    /// The key the notices are signed with.
    pub notices: String,
}

/// The log.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Log {
    /// Its name, which every receipt names.
    pub name: String,
    /// Its store's file, on a volume of its own, held under an exclusive lock while the host runs.
    pub store: PathBuf,
    /// Its copy's file, off the core host's host (`T-030-12` puts it there), each record appended as it is written.
    pub copy: PathBuf,
}

/// The evidence store.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// Its directory, on a volume of its own.
    pub dir: PathBuf,
    /// Its copy's directory, off the core host's host, each statement and erasure made as it is written.
    pub copy: PathBuf,
}

/// The checkpoints.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoints {
    /// The checkpoint store's file, apart from the log's (ADR-0005), on a volume of its own.
    pub store: PathBuf,
    /// Its copy's file, off the core host's host.
    pub copy: PathBuf,
    /// The publication point: the directory each checkpoint and its opening are written to (`T-030-12` hosts it).
    pub publication: PathBuf,
    /// The schedule's tick 0, an RFC 3339 UTC time.
    pub first: String,
    /// Seconds between two ticks.
    pub every_seconds: u64,
}

/// How upgrades are staged: the deployment's setting, which replaces `Lifecycle::default()` (`F-013`, `T-030-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Staging {
    /// An accepted upgrade is put in force once it starts.
    AtOnce,
    /// An accepted upgrade is staged.
    Staged {
        /// The staged release's share of the segments that begin, in percent, 1 to 100.
        share_percent: u8,
        /// Seconds since it was staged before it may be put in force.
        window_seconds: u64,
        /// Operations it answered before it may be put in force.
        minimum_operations: u64,
    },
}

/// The module platform.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Platform {
    /// The directory holding `rutent-wasm-compiler` and `rutent-wasm-provider`.
    pub executables: PathBuf,
    /// The platform's record of what it carried out and of its releases (`T-013-10`, `T-013-11`): created empty on the
    /// first start, opened on every later one.
    pub record: PathBuf,
    /// How long the platform waits on a module's answer, in milliseconds.
    pub deadline_ms: u64,
    /// The largest answer, in bytes as a module emits it, the platform passes on (`T-030-16`, part 4a): a larger one is
    /// refused as oversized output. One mebibyte where the settings name none, as the scenarios' platforms take.
    #[serde(default = "default_output_limit")]
    pub output_limit_bytes: usize,
    /// How upgrades are staged.
    pub staging: Staging,
    /// The credential proxy's own settings file (`rutent_prov::proxy::ProxySettings`): each role's bucket, each
    /// provider's role.
    pub proxy: PathBuf,
    /// The file of each process role's token for its bucket, by role: the deployment's secret delivery.
    pub tokens: BTreeMap<String, PathBuf>,
    /// The PEM file of the certificate authorities a provider's outbound peer must chain to (`B-18`).
    pub egress_roots: PathBuf,
    /// The providers' own state (`T-031-11`): its profile, its journal and its replicas. Left out, a provider's state
    /// writes are refused as unavailable.
    #[serde(default)]
    pub state: Option<ProviderState>,
    /// The cgroup v2 subtree each provider's process gets a cgroup of its own under (`T-030-10`), or `"none"`.
    /// Required, so a host never runs its providers unbounded by omission: `"none"` is for a development run where no
    /// subtree is delegated (macOS among them), and in a test or production deployment's settings it is a finding.
    pub cgroup: Cgroup,
    /// What the host is: production unless the settings say `test` (`rutent_prov::profile`, the one setting every host
    /// with a test-only power checks). An unknown value is refused at read.
    #[serde(default)]
    pub profile: rutent_prov::profile::Profile,
    /// A test profile's name override for the egress layer (`T-030-02`): each exact declared host name, and the address
    /// its connection goes to, which a sim chain's ingest on loopback is reached at; the name resolves to a stand-in
    /// public address the dialer maps (`rutent_prov::egress::NameMap`). No wildcard, no empty name. Refused at start
    /// under production.
    #[serde(default)]
    pub egress_names: BTreeMap<String, std::net::SocketAddr>,
    /// The PEM file of one more certificate authority the egress layer trusts, beside `egress_roots`: the run's own CA,
    /// which issued the sim chain ingest's leaf (`T-030-02`). It is trusted for every destination of the host, not only
    /// a mapped name's: a test profile's power, refused at start under production.
    #[serde(default)]
    pub extra_ca: Option<PathBuf>,
    /// An operator-named private destination (`rutent_prov::egress::PrivateDestination`): the one destination a
    /// provider's outbound call may reach at a private address, opened here by the host's operator and never by a
    /// declaration. Left out, there is none, and the egress layer reaches no private address.
    #[serde(default)]
    pub private_destination: Option<PrivateDestination>,
}

/// An operator-named private destination: one exact host and port over HTTPS, for one provider's release by its
/// identifier and both its parts' digests, reaching only addresses inside `ranges`, and verified only against
/// `roots`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateDestination {
    /// The provider's identifier.
    pub provider: String,
    /// The digests of both parts of the release it opens for, as the platform computes them at admission: another
    /// release, of this provider or of one admitted under its name, doesn't inherit it.
    pub program:
        rutent_contracts::module_interface::Parts<rutent_contracts::module_interface::Digest>,
    /// The exact host name the release declares, and the name its peer is verified for.
    pub host: String,
    /// The port.
    pub port: u16,
    /// The address blocks every address the name resolves to must fall inside, `address/prefix length`. Loopback,
    /// link-local and the listed metadata and platform addresses (`rutent_prov::egress::CLOUD_METADATA`) are never
    /// reached, whatever a block covers, and a block that covers a listed address, `0.0.0.0/0` and `::/0` among them,
    /// refuses the host's start. So does a block that overlaps a NAT64 prefix (`64:ff9b::/96`, `64:ff9b:1::/48`),
    /// where no connect is ever allowed.
    pub ranges: Vec<String>,
    /// The PEM file of the certificate authorities its peer must chain to: this destination's alone, trusted for no
    /// other. Missing or empty, the destination doesn't open.
    pub roots: PathBuf,
}

impl Platform {
    /// The powers these settings ask for, for the profile to admit.
    pub fn powers(&self) -> Vec<rutent_prov::profile::Power> {
        vec![
            rutent_prov::profile::Power {
                name: "egress_names",
                mapped: self
                    .egress_names
                    .iter()
                    .map(|(name, to)| format!("{name} -> {to}"))
                    .collect(),
            },
            rutent_prov::profile::Power {
                name: "extra_ca",
                mapped: self
                    .extra_ca
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect(),
            },
        ]
    }

    /// The platform's test-only powers held to the profile, and the names exact: refused under production, and under a
    /// test profile where a name is a wildcard, empty or a bare suffix.
    ///
    /// # Errors
    ///
    /// The profile's refusal, or the name map's.
    pub fn check_profile(&self) -> Result<(), SettingsError> {
        self.profile
            .admit(&self.powers())
            .map_err(|e| SettingsError::Invalid(e.to_string()))?;
        rutent_prov::egress::NameMap::new(self.egress_names.clone())
            .map(|_| ())
            .map_err(|e| SettingsError::Invalid(e.to_string()))
    }
}

/// The providers' state journal (`T-031-11`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderState {
    /// What the deployment is: a production one needs a set of three, each on a device of its own.
    pub profile: StateProfile,
    /// The name of this host's copy of the journal, which a takeover names and the log records (an identifier).
    pub copy: String,
    /// The journal's file: a write is durable in it before it is answered.
    pub journal: PathBuf,
    /// The replicas' files, off the core host's host: a write is acknowledged once a majority of the set (the journal
    /// and these) holds it. No term is set here: it is the highest in the journal, and only a takeover raises it.
    #[serde(default)]
    pub replicas: Vec<PathBuf>,
}

/// What a deployment's state journal is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateProfile {
    /// A production deployment: the set holds at least three, so a write is acknowledged by two, and no two of them
    /// are on one device (a majority on one disk isn't durable).
    Production,
    /// A standalone deployment: a set of one is allowed, and the host says so when it starts.
    Standalone,
    /// A test: as standalone.
    Test,
}

impl ProviderState {
    /// Whether the set is one its profile allows: a production one holds at least three (journal and replicas).
    ///
    /// # Errors
    ///
    /// Where a production profile's set is smaller than three, or a path is named twice.
    pub fn check(&self) -> Result<(), String> {
        if rutent_contracts::router_api::Id::new(self.copy.as_str()).is_none() {
            return Err("the state journal's copy name is not an identifier".to_owned());
        }
        let mut paths: Vec<_> = std::iter::once(&self.journal)
            .chain(&self.replicas)
            .collect();
        let named = paths.len();
        paths.sort();
        paths.dedup();
        if paths.len() != named {
            return Err("the state journal and its replicas are named twice".to_owned());
        }
        if self.profile == StateProfile::Production && named < 3 {
            return Err(format!(
                "a production deployment's state set holds at least three (the journal and two replicas), not {named}: a majority of one is no majority"
            ));
        }
        Ok(())
    }
}

/// Where each provider's process's cgroup is made (`T-030-10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cgroup {
    /// None: the providers' processes run in the host's own cgroup, bounded by their address space alone.
    None,
    /// A subtree delegated to the host.
    Delegated(Delegated),
}

/// A cgroup v2 subtree delegated to the core host, and the bounds each provider's process's cgroup holds: the
/// operator's settings, each defaulting to `rutent_prov::module::cgroup::Bounds::DEFAULT`'s.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegated {
    /// The subtree's directory, writable by the host's user (`Delegate=yes`, or made so by the deployment).
    pub root: PathBuf,
    /// Each process's memory, in bytes.
    #[serde(default = "default_memory_bytes")]
    pub memory_bytes: u64,
    /// Its CPU in each period, in microseconds.
    #[serde(default = "default_cpu_quota_us")]
    pub cpu_quota_us: u64,
    /// The period, in microseconds.
    #[serde(default = "default_cpu_period_us")]
    pub cpu_period_us: u64,
    /// The most processes and threads it may hold.
    #[serde(default = "default_pids")]
    pub pids: u64,
}

fn default_memory_bytes() -> u64 {
    rutent_prov::module::cgroup::Bounds::DEFAULT.memory_bytes
}

fn default_cpu_quota_us() -> u64 {
    rutent_prov::module::cgroup::Bounds::DEFAULT.cpu_quota_us
}

fn default_cpu_period_us() -> u64 {
    rutent_prov::module::cgroup::Bounds::DEFAULT.cpu_period_us
}

fn default_pids() -> u64 {
    rutent_prov::module::cgroup::Bounds::DEFAULT.pids
}

impl Delegated {
    /// Its bounds, as the platform takes them.
    pub fn bounds(&self) -> rutent_prov::module::cgroup::Bounds {
        rutent_prov::module::cgroup::Bounds {
            memory_bytes: self.memory_bytes,
            cpu_quota_us: self.cpu_quota_us,
            cpu_period_us: self.cpu_period_us,
            pids: self.pids,
        }
    }
}

impl<'de> Deserialize<'de> for Cgroup {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Word(String),
            Delegated(Delegated),
        }
        match Either::deserialize(d).map_err(|_| {
            serde::de::Error::custom(
                "cgroup is \"none\" or {root, memory_bytes, cpu_quota_us, cpu_period_us, pids}, each known field once",
            )
        })? {
            Either::Word(w) if w == "none" => Ok(Cgroup::None),
            Either::Word(w) => Err(serde::de::Error::custom(format!(
                "cgroup is \"none\" or a delegated subtree, not {w:?}"
            ))),
            Either::Delegated(d) => {
                if d.cpu_period_us == 0 || d.cpu_quota_us == 0 || d.memory_bytes == 0 || d.pids == 0 {
                    return Err(serde::de::Error::custom("a cgroup bound of zero"));
                }
                Ok(Cgroup::Delegated(d))
            }
        }
    }
}

/// The platform's output limit where the settings name none: one mebibyte.
fn default_output_limit() -> usize {
    1 << 20
}

/// Where the state machine's host runs (`DEC-26`, ADR-0002).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StateMachine {
    /// The purpose-built store on this host's disk, ADR-0002's fallback.
    PurposeBuilt {
        /// Its directory.
        dir: PathBuf,
    },
    /// A host served by another process over the host server's wire (`rutent-stm-vos-wire`): one JSON request per
    /// line on its standard input, one answer per line on its standard output. VOS's replicas are reached so, since
    /// the client links VOS and its licence keeps it out of this workspace (`T-010-05`).
    Served {
        /// The server's executable.
        program: PathBuf,
        /// Its arguments.
        args: Vec<String>,
    },
}

/// The operator's CA (`m4-operator-ca`): an offline root the owner holds, and intermediates whose keys are in the key
/// store, which issue the leaf certificates online.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorCa {
    /// The root's certificate, PEM: the one anchor of the transport and of the reader link.
    pub root: PathBuf,
    /// The intermediates accepted, each by the SHA-256 digest of its certificate (DER) in lower-case hexadecimal. A
    /// chain through any other is refused before any entry point, even one the root signed; withdrawing an
    /// intermediate is taking it off this list, in force from the core host's next start (`T-030-03`, `T-033-01`).
    pub intermediates: Vec<String>,
}

/// Core's transport (`T-030-03`): `core-internal`'s commands and reads, as JSON over HTTPS with client certificates.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transport {
    /// Where it listens.
    pub listen: SocketAddr,
    /// The core host's server certificate, then its intermediate, PEM, issued under the operator's CA.
    pub chain: PathBuf,
    /// Its private key, PEM, held to the secrets' mode check.
    pub key: PathBuf,
    /// The logins revoked: a JSON array of logins, read again for every call, so a revocation is in force from the
    /// next call. A file that can't be read refuses every call.
    pub revoked: PathBuf,
}

/// The prices Core quotes from (`T-030-16`, part 3; the engineer's ruling of 2026-12-04, item 7).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prices {
    /// The longest a price stays in force after its provider's answer was made, in seconds: a price lapses at the
    /// earlier of its answer's `valid_until` and this window. The `price_refresh` job's cadence is never shorter: the
    /// core host refuses a shorter one, as a live setting and at start, so each tuple appends at most one answer a
    /// window (the engineer's ruling of 2026-12-03).
    pub validity_seconds: u64,
}

impl Default for Prices {
    /// An hour, the `price_refresh` job's own default cadence.
    fn default() -> Self {
        Prices {
            validity_seconds: rutent_core_orch::schedule::Job::PriceRefresh.default_seconds(),
        }
    }
}

/// The release store (`T-030-16`): each admitted release's assertion and binaries, kept for the next start, with a
/// copy as the log's has; and the admission call's own body cap and read deadline, which no other call has.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Releases {
    /// The store's directory, on the host's volume.
    pub store: PathBuf,
    /// Its copy's.
    pub copy: PathBuf,
    /// The largest `admit_release` body, in bytes: the assertion and both binaries in base64.
    pub max_admission_bytes: usize,
    /// How long an admission's body may take to read, in seconds, counted from when its head has been read: the
    /// handshake and the head stay under the transport's own deadline from the accept.
    pub admission_read_seconds: u64,
}

/// Core's reader link, anchored on the operator's root and held to its accepted intermediates
/// ([`OperatorCa`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Readers {
    /// Core's client certificate chain, PEM.
    pub chain: PathBuf,
    /// Core's client key, PEM.
    pub key: PathBuf,
    /// Where each reader host a listing names by its host setting is.
    pub hosts: BTreeMap<String, SocketAddr>,
}

/// The notices channel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notices {
    /// The outbox file each sealed notice is appended to, one per line, with its receiver, for the operator's
    /// delivery to take on (the transport to receivers is `T-030-03`'s and the operator's).
    pub outbox: PathBuf,
}

/// The timer that runs Core's schedule (`T-030-04`): how often it fires, and when a tick that runs long, or ticks that
/// fail in a row, raise a signal. The example file holds the row's values: [`crate::timer::PERIOD`],
/// [`crate::timer::LATE_AFTER_PERIODS`] and [`crate::timer::FAILURES_IN_A_ROW`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tick {
    /// How often the timer fires, in milliseconds. Refused at start-up at zero, or longer than the shortest cadence above
    /// zero of Core's jobs.
    pub period_ms: u64,
    /// How many periods a tick may run before it raises a signal; refused at zero.
    pub late_after_periods: u32,
    /// How many ticks may fail in a row: the next failure past them raises a signal.
    pub failures_in_a_row: u32,
}

/// The metrics file's place (`T-033-02`, [`crate::metrics`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metrics {
    /// The directory the host writes [`crate::metrics::FILE`] to, once per tick. It must exist.
    pub dir: PathBuf,
}

/// The state machine's backups (`T-030-06`, [`crate::backup`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    /// The directory each backup is written to.
    pub dir: PathBuf,
    /// How often a backup is taken, in milliseconds: refused at zero, or longer than
    /// [`WINDOW`](crate::backup::WINDOW), 15 minutes.
    pub period_ms: u64,
}

/// The cold store's sweep (`T-030-06` (5)).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColdSweep {
    /// How often, in milliseconds.
    pub period_ms: u64,
}

/// The router's bounds no operator setting names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routing {
    /// The policy's version (`REQ-AUD-4`).
    pub policy_version: String,
    /// The most operations a part may have.
    pub max_hops: u8,
    /// The most parts a split may have; 1 in v0 (`DEC-8`).
    pub max_parts: u8,
    /// Providers never chosen.
    pub excluded_providers: Vec<String>,
}

/// The catalogue's bound on balance checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalogue {
    /// How many balance checks of one account count in a window.
    pub checks_per_window: u32,
    /// The window, in seconds.
    pub window_seconds: u64,
    /// How long a reserve has to answer a balance check, in seconds.
    pub check_answered_within_seconds: u64,
}

/// One actor the register lists.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    /// The actor.
    pub acts: String,
    /// The party it acts for.
    pub party: String,
    /// What kind of actor it is.
    pub kind: ActorKind,
    /// The roles it acts in for that party.
    pub roles: Vec<Role>,
}

/// One permission an actor holds, as a name: a plain permission in snake case (`carry_onward`), a catalogue change
/// (`change:grant`) or one of the operator's settings (`setting:operator_fee`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    /// The actor.
    pub acts: String,
    /// The permission.
    pub permission: String,
}

/// One call an agent's party lets it make, as a name: a plain scope in snake case (`open_session`) or a catalogue
/// change (`change_catalogue:grant`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scoped {
    /// The agent's party.
    pub party: String,
    /// The agent.
    pub agent: String,
    /// The call.
    pub scope: String,
}

/// One public node's holding account (`REQ-CAT-23`): the provider whose wallet holds it, its address on the node's
/// network, its asset and the asset's decimals.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldingAccount {
    /// The node.
    pub node: String,
    /// The provider whose wallet holds the account.
    pub provider: String,
    /// The account's address on the node's network (`T-031-09`): what Core names to the network's reader as the
    /// address a segment's movement reaches or leaves. The catalogue refuses an account without one, or with one another
    /// public node's account holds.
    pub address: String,
    /// The asset it holds.
    pub asset: String,
    /// The asset's decimals.
    pub decimals: u8,
}

/// One public node's holding account that a reserve provider owns (`REQ-CAT-23`, F-020 Shape A): the reserve whose own
/// account it is, its address on the node's network, its asset and the asset's decimals. It is the operator's reviewed
/// word, and a list of its own: no wallet module is lent for it, and only the reserve's own tuples move value out of it.
/// The reserve's accepted advertisement has to declare the same `(node, address, asset)`, which it never creates.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReserveHoldingAccount {
    /// The node.
    pub node: String,
    /// The reserve provider that owns the account.
    pub reserve: String,
    /// The account's address on the node's network, in its canonical form.
    pub address: String,
    /// The asset it holds.
    pub asset: String,
    /// The asset's decimals.
    pub decimals: u8,
}

/// One private node's account, as its publisher gave the operator the way to it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublisherAccount {
    /// The node.
    pub node: String,
    /// The publisher whose word its balance is.
    pub publisher: String,
    /// The module that answers for it.
    pub module: String,
    /// The asset it holds.
    pub asset: String,
    /// The asset's decimals.
    pub decimals: u8,
}

/// The deployment's registers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registers {
    /// Who acts for whom, as what, in which roles.
    pub actors: Vec<Listed>,
    /// Who holds which permission.
    pub permissions: Vec<Held>,
    /// Each agent's scope.
    pub scopes: Vec<Scoped>,
    /// Each account, by reference, and the party that holds it.
    pub accounts: BTreeMap<String, String>,
    /// The register of holding accounts at public nodes.
    pub holding_accounts: Vec<HoldingAccount>,
    /// The register of holding accounts at public nodes that a reserve owns, apart from the list above: nothing that
    /// reads that list ever sees these. Absent, none.
    #[serde(default)]
    pub reserve_holding_accounts: Vec<ReserveHoldingAccount>,
    /// The register's private nodes' accounts.
    pub publisher_accounts: Vec<PublisherAccount>,
}

/// The operator's settings the deployment starts with (`T-030-14`), which the scenario assembly held for the scenarios
/// (`F-024`'s notes). The host sets each through the operator's decided command (`T-020-49`), by `by`, over the
/// transport's own entry point (`T-030-03`), so policy decides it and the log holds it like any other setting. Each is
/// set at the first start that finds the log holding no setting for its tuple or node; after that the log's stands, and
/// a later change is the operator's `set_setting` over the transport. A value here that the log's no longer matches is
/// named on the standard error at start-up, and left to the log.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstStart {
    /// The login that sets them: one the register lists in the operator's role, holding `setting:slippage_limit` and
    /// `setting:public_node` where the lists below aren't empty. A refusal stops the start.
    pub by: String,
    /// The slippage limit of each exchange tuple (`REQ-QTE-9`).
    pub slippage_limits: Vec<SlippageLimit>,
    /// Each public node's settings (`REQ-CAT-23`, `DEC-13`).
    pub public_nodes: Vec<PublicNode>,
}

/// A public node's settings, as the deployment starts with them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicNode {
    /// The node.
    pub node: OuterNode,
    /// Whether the operator lists it public.
    pub listed: bool,
    /// The confirmations a movement at it waits for before Core takes it as final; left out where the operator sets
    /// none, as the contract's setting leaves it out.
    pub confirmations: Option<Count>,
}
