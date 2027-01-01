//! The host's configuration: the deployment it answers for, and each reader it runs (`T-015-04`).
//!
//! It is read at start, and again at each restart ([`HostConfig::read`]): a restarted host runs what its
//! configuration says then, and each reader starts refusing until its checks pass again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rutent_contracts::provider_role::{Deployment, PublicKey};
use rutent_contracts::reader::{NetworkIdentity, TrustRule, check_pairing};
use rutent_contracts::router_api::{Id, ProtocolVersion, Version};
use rutent_prov::confine::PROVIDER_ADDRESS_SPACE;
use serde::{Deserialize, Serialize};

pub use crate::confirmations::CONFIRMATION_FLOORS;

/// What the host runs, and for whom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    /// Core's deployment: each answer's envelope names it (`REQ-PRT-1`).
    pub deployment: Deployment,
    /// The protocol version each answer's envelope names (`REQ-PRT-1`).
    pub protocol_version: ProtocolVersion,
    /// The readers, each a child process of its own.
    pub readers: Vec<ReaderConfig>,
    /// The task's memory, which the readers' bounds and the host's own share (`T-030-07` (3), `DEC-28`).
    pub memory: TaskMemory,
    /// The intermediates of the operator's CA the host accepts Core's client certificate through, each by the SHA-256
    /// digest of its certificate (DER) in lower-case hexadecimal (`m4-operator-ca`, `T-030-23`): the same list the core
    /// host's transport and Core's link read. A host that lists none does not start; withdrawing an intermediate is
    /// taking it off this list, in force from the next start.
    pub operator_ca_intermediates: Vec<String>,
    /// What the host is: production unless the configuration says `test` (`rutent_prov::profile`, the one setting every
    /// host with a test-only power checks).
    #[serde(default)]
    pub profile: rutent_prov::profile::Profile,
    /// A simulated network's peer, which the host's dialer reaches at the address it maps to (`T-030-02`): the egress
    /// layer holds a light client's peer to a public address, so a sim chain on loopback is dialled by a public-looking
    /// address (TEST-NET-3) the dialer maps to it. Exact addresses, no wildcard. Refused at start under production.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sim_dial: Vec<SimDial>,
}

/// One address the dialer maps (`HostConfig::sim_dial`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimDial {
    /// The public-looking address a reader's rule names.
    pub address: std::net::SocketAddr,
    /// Where the dialer connects instead: the sim chain's peer endpoint.
    pub to: std::net::SocketAddr,
}

impl HostConfig {
    /// The powers this configuration asks for, for the profile to admit.
    pub fn powers(&self) -> Vec<rutent_prov::profile::Power> {
        vec![rutent_prov::profile::Power {
            name: "sim_dial",
            mapped: self
                .sim_dial
                .iter()
                .map(|d| format!("{} -> {}", d.address, d.to))
                .collect(),
        }]
    }
}

/// The task's memory (`T-030-07` (3), `DEC-28`; the milestone reviewer's ruling of 2026-12-04): its limit and the
/// host's own share, in bytes, as the deployment's task definition sets them (`T-030-12`). Each listed reader's bound
/// is [`READER_BOUND`], at which the jail bounds its address space. The readers that fit in what the host's share
/// leaves are started, in the configuration's order, and each that doesn't is refused at start-up, its refusal naming
/// it, its bound and the room left: every bound being the same, the order decides only which. A host whose own share
/// leaves the task no room is refused outright ([`HostConfig::check`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskMemory {
    /// The task's memory limit.
    pub task_bytes: u64,
    /// The host's own share of it.
    pub host_bytes: u64,
}

/// Each reader's memory bound: the address space the jail bounds it at, a provider's process's.
pub const READER_BOUND: u64 = PROVIDER_ADDRESS_SPACE;

/// One reader: who it is, the network it reads, the program the host starts for it, its statement key by name, its
/// trust rule and what it may reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderConfig {
    /// The reader's name on this host: the maker of its answers, which the listing's endpoint names.
    pub name: Id,
    /// The network it reads, as an outer node names it.
    pub network: Id,
    /// The reader's version, which each answer names and Core holds to the listing's (`REQ-AUD-4`).
    pub version: Version,
    /// The network's identity, which the reader's start-up checks must report before it answers anything.
    pub identity: NetworkIdentity,
    /// The reader's trust rule, which its `network_rules` answer must name.
    pub trust: TrustRule,
    /// The executable the host starts for it, and its arguments. Its environment is cleared.
    pub program: PathBuf,
    /// The program's arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// The reader's statement key, the public half the listing names: the host resolves its private half by this
    /// key's text, under the reader's name, as the platform resolves a provider's, and never hands it to the reader's
    /// process (`REQ-MDL-6` applied to readers).
    pub statement_key: PublicKey,
    /// The name, in the key store under the reader's name, of the key the host seals the reader's saved state with
    /// (`T-031-02` part 4): a light client's alone. The host resolves it when it seals or checks a seal, and never
    /// hands it to the reader's process; it may not be the reader's statement key. A light client without one can't
    /// have a saved state sealed, so it never resumes from one and syncs from its pinned chain spec each start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_seal_key: Option<String>,
    /// A light client's state directory (`T-031-02` parts 4 and 5): where it keeps its saved state between starts,
    /// its working directory in its jail, and the one directory of the machine's it may read and write. The host
    /// takes it only if it is a directory, not a symbolic link, owned by the host's user and of mode 0700, and never
    /// removes it. Without one, a light client gets a new empty directory each start, as every reader does, and keeps
    /// nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dir: Option<PathBuf>,
    /// What a light-client reader may reach: required for `light_client`, refused for `rpc_pool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_client: Option<LightClientRule>,
    /// The host's bounds on the reader's process.
    #[serde(default)]
    pub limits: ReaderLimits,
}

/// How a light client's connections are reached (`DEC-28`): by protocol and port, not by address, since its peers
/// are discovered, with a cap on how many it holds at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightClientRule {
    /// The protocols and ports it may connect to: the network's p2p ports and `wss`.
    pub ports: Vec<PortRule>,
    /// The most connections it may hold open at once.
    pub max_connections: u32,
    /// The first block the reader is to hold, used only when its log of blocks is empty; without it the log begins at
    /// the first block the reader reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_from_block: Option<u64>,
    /// The most requests its history sources may have in flight at once, at most [`MAX_HISTORY_IN_FLIGHT`]; one where
    /// not given. An operator raises it for a source that takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_in_flight: Option<u32>,
}

/// The most requests a light client's history sources may have in flight at once.
pub const MAX_HISTORY_IN_FLIGHT: u32 = 8;

/// One protocol and port a light client may connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortRule {
    /// The protocol.
    pub protocol: Protocol,
    /// The port.
    pub port: u16,
}

/// The protocols a light client speaks to its peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    /// The network's own peer-to-peer transport over TCP.
    P2p,
    /// WebSocket over TLS.
    Wss,
}

impl Protocol {
    /// Its name, as a record writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::P2p => "p2p",
            Protocol::Wss => "wss",
        }
    }
}

/// The host's bounds on one reader's process (`REQ-MDL-11`). Each is the host's own, on its own monotonic clock;
/// none is the answer's deadline, which is Core's and carried in the question. The reader's memory is bounded by the
/// host's launcher, at a provider's process's bound ([`rutent_prov::confine::PROVIDER_ADDRESS_SPACE`], which the host
/// checks the reader holds, [`crate::jail`]), and by the operator's task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReaderLimits {
    /// How long the reader may take over one question before the host takes it as hung, kills it, answers the
    /// question unreadable and restarts it, in milliseconds.
    pub hang_after_ms: u64,
    /// How long a reader may take over its start-up checks before the host kills it and starts it again, in
    /// milliseconds.
    pub start_within_ms: u64,
    /// The most questions waiting for the reader, the one it is on included; one more is answered unreadable at once.
    /// At most [`MAX_PENDING`].
    pub pending: u32,
    /// How long the host waits before it starts a reader again after a crash, a hang, a limit hit or failed checks,
    /// in milliseconds. Above zero, as every bound is, so a reader that fails at once isn't restarted in a hot loop.
    pub restart_after_ms: u64,
    /// How long one egress call may take, every hop included, before the host gives up on it, in milliseconds.
    pub egress_give_up_after_ms: u64,
    /// The largest frame the reader may send the host, in bytes; a longer one is a limit hit. The frames waiting for
    /// the host from one reader are bounded too, at four such frames' worth of bytes and [`READ_FRAMES`] in number,
    /// and those waiting for the reader at [`WRITE_FRAMES`] and [`WRITE_BYTES`]: a reader over either is stopped.
    pub max_frame: u32,
    /// The most RPC requests the reader may ask for over one question, or over its start-up checks; one more is a limit
    /// hit. A light client's connections and sends are not a question's: they are its background traffic, below.
    pub calls_per_question: u32,
    /// The most light-client connections and sends on them the reader may ask for in one window of
    /// [`ReaderLimits::background_window_ms`], whatever it is doing, a question or none (`T-031-02` part 7): its peers'
    /// traffic is the light client's own, and no question's. One more is a limit hit.
    pub background_calls_per_window: u32,
    /// The window [`ReaderLimits::background_calls_per_window`] counts over, in milliseconds.
    pub background_window_ms: u64,
    /// The most requests to its history sources a light client may ask for in one window of
    /// [`ReaderLimits::background_window_ms`]; one more is refused, not a limit hit. They are no question's.
    pub history_calls_per_window: u32,
    /// How long the host waits for a reader to exit after it sends it [`crate::wire::ToReader::Stop`] on a clean
    /// shutdown, serving the calls it makes meanwhile (sealing its saved state), before it kills the process as it
    /// always did, in milliseconds (`T-031-02`). A reader that doesn't know the frame, or ignores it, costs this much
    /// and is killed.
    pub stop_within_ms: u64,
}

/// The most questions a reader's configuration may let wait for it ([`ReaderLimits::pending`]): each holds an asker,
/// and the worker drops the dead ones among them in turn (`T-015-05`).
pub const MAX_PENDING: u32 = 4096;

/// The most frames from one reader waiting for the host to read them.
pub const READ_FRAMES: usize = 64;

/// The most frames waiting to be written to one reader: the same number as the frames a reader keeps waiting for its own
/// handler. A count is a loose bound on purpose: a writer thread descheduled for a moment while the worker queues a burst
/// (the answers to a reader's openings, bytes relayed from its connections) is no reader that has stopped reading;
/// [`WRITE_BYTES`] is the bound that tells one.
pub const WRITE_FRAMES: usize = 1024;

/// The most bytes waiting to be written to one reader.
pub const WRITE_BYTES: usize = 4 << 20;

impl Default for ReaderLimits {
    fn default() -> Self {
        ReaderLimits {
            hang_after_ms: 10_000,
            start_within_ms: 60_000,
            pending: 16,
            restart_after_ms: 1_000,
            egress_give_up_after_ms: 5_000,
            max_frame: 1 << 20,
            calls_per_question: 64,
            background_calls_per_window: 12_000,
            background_window_ms: 60_000,
            history_calls_per_window: 3_000,
            stop_within_ms: 10_000,
        }
    }
}

impl ReaderLimits {
    /// [`ReaderLimits::hang_after_ms`].
    pub fn hang_after(&self) -> Duration {
        Duration::from_millis(self.hang_after_ms)
    }

    /// [`ReaderLimits::start_within_ms`].
    pub fn start_within(&self) -> Duration {
        Duration::from_millis(self.start_within_ms)
    }

    /// [`ReaderLimits::restart_after_ms`].
    pub fn restart_after(&self) -> Duration {
        Duration::from_millis(self.restart_after_ms)
    }

    /// [`ReaderLimits::background_window_ms`].
    pub fn background_window(&self) -> Duration {
        Duration::from_millis(self.background_window_ms)
    }

    /// [`ReaderLimits::egress_give_up_after_ms`].
    pub fn egress_give_up_after(&self) -> Duration {
        Duration::from_millis(self.egress_give_up_after_ms)
    }

    /// [`ReaderLimits::stop_within_ms`].
    pub fn stop_within(&self) -> Duration {
        Duration::from_millis(self.stop_within_ms)
    }
}

/// Why a configuration was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for ConfigError {}

impl HostConfig {
    /// Reads and checks the configuration at `path`, a JSON file.
    pub fn read(path: &Path) -> Result<Self, ConfigError> {
        let text =
            std::fs::read(path).map_err(|e| ConfigError(format!("{}: {e}", path.display())))?;
        let config: HostConfig = serde_json::from_slice(&text)
            .map_err(|e| ConfigError(format!("{}: {e}", path.display())))?;
        config.check()?;
        config.check_quorums_are_whole()?;
        config.check_confirmation_floors()?;
        Ok(config)
    }

    /// Refuses a reader on a chain the host pins a floor for ([`CONFIRMATION_FLOORS`]) whose `--confirmations`
    /// is missing or below it, and, under the production profile, a reader on a chain with no floor: a shallow depth would take a reorganisable movement as final. Every reader on
    /// such a chain is held to it, whatever its program is called. It runs on the
    /// configuration file the binary reads, as [`HostConfig::check_quorums_are_whole`] does; the tests' rigs run
    /// stand-in programs at these chain ids and hand `Host::start` a configuration of their own.
    pub fn check_confirmation_floors(&self) -> Result<(), ConfigError> {
        for reader in &self.readers {
            let NetworkIdentity::ChainId { id } = &reader.identity else {
                continue;
            };
            let Some(floor) = crate::confirmations::floor_of(id.as_str()) else {
                // A chain with no floor is refused under the production profile, as `make` refuses it: a configuration
                // written without `make` can't run an unpinned chain at any depth. A test run keeps today's behaviour.
                if self.profile == rutent_prov::profile::Profile::Production {
                    return Err(ConfigError(format!(
                        "reader {}: chain {id} has no floor (a confirmation depth pinned for it), which the production profile needs before it reads a chain",
                        reader.name
                    )));
                }
                continue;
            };
            let depth = crate::confirmations::depth_in(&reader.args);
            if depth.is_none_or(|n| n < floor) {
                return Err(ConfigError(format!(
                    "reader {}: chain {id} is read at {floor} confirmations or more (the floor), not {}",
                    reader.name,
                    depth.map_or_else(|| "none".to_owned(), |n| n.to_string())
                )));
            }
        }
        Ok(())
    }

    /// Refuses a pool whose quorum isn't its size (`A-M3`). Quorum is agreed per call, not per question, so in a pool
    /// with more endpoints than its quorum one compromised endpoint can join a stale honest node's answer. Until
    /// agreement is per question, a pool's quorum is its size and every endpoint must agree. It runs on the
    /// configuration file the binary reads ([`HostConfig::read`]); the tests' rigs hand `Host::start` a configuration
    /// of their own, a pool of three with a quorum of two among them, to exercise the agreement itself.
    pub fn check_quorums_are_whole(&self) -> Result<(), ConfigError> {
        for reader in &self.readers {
            if let TrustRule::RpcPool { endpoints, quorum } = &reader.trust
                && endpoints.len() as u64 != u64::from(*quorum)
            {
                return Err(ConfigError(format!(
                    "reader {}: an rpc pool's quorum is its size: every endpoint must agree",
                    reader.name
                )));
            }
        }
        Ok(())
    }

    /// The readers whose memory bound fits the task, in the configuration's order, and each refused with why: its
    /// bound and the room the readers before it left (`T-030-07` (3)).
    pub fn fitting(&self) -> (Vec<&ReaderConfig>, Vec<(&ReaderConfig, String)>) {
        let mut room = self
            .memory
            .task_bytes
            .saturating_sub(self.memory.host_bytes);
        let (mut fit, mut refused) = (Vec::new(), Vec::new());
        for reader in &self.readers {
            if READER_BOUND <= room {
                room -= READER_BOUND;
                fit.push(reader);
            } else {
                refused.push((
                    reader,
                    format!(
                        "reader {}: its memory bound, {READER_BOUND} bytes, does not fit the {room} bytes the task has left",
                        reader.name
                    ),
                ));
            }
        }
        (fit, refused)
    }

    /// The lines the host says at start-up, for the operator's log: one for each reader, naming it and the program it
    /// will run, a warning for each program that isn't there or can't be run, and one line where the configuration
    /// names no reader. Names and paths only.
    pub fn start_notes(&self) -> Vec<String> {
        if self.readers.is_empty() {
            return vec![
                "rutent-reader-host: the configuration names no reader: nothing to start"
                    .to_owned(),
            ];
        }
        let mut notes = Vec::new();
        for reader in &self.readers {
            notes.push(format!(
                "rutent-reader-host: reader {} will run {}",
                reader.name,
                reader.program.display()
            ));
            if let Err(e) = runnable(&reader.program) {
                notes.push(format!(
                    "rutent-reader-host: warning: reader {}: its program {} can't be run: {e}",
                    reader.name,
                    reader.program.display()
                ));
            }
        }
        notes
    }

    /// Checks what JSON can't: each reader named once, its identity paired with its trust rule, a light-client rule
    /// exactly for a light client, and bounds above zero.
    pub fn check(&self) -> Result<(), ConfigError> {
        self.profile
            .admit(&self.powers())
            .map_err(|e| ConfigError(e.to_string()))?;
        // A mapped address leads only to this machine: a test profile's power is a sim chain on loopback, never a way to
        // reach another host by a name a reader's rule calls public.
        if let Some(d) = self.sim_dial.iter().find(|d| !d.to.ip().is_loopback()) {
            return Err(ConfigError(format!(
                "sim_dial maps {} to {}, which is not a loopback address",
                d.address, d.to
            )));
        }
        let mut mapped: Vec<_> = self.sim_dial.iter().map(|d| d.address).collect();
        mapped.sort();
        if mapped.windows(2).any(|w| w[0] == w[1]) {
            return Err(ConfigError("sim_dial maps an address twice".to_owned()));
        }
        crate::link::Intermediates::new(&self.operator_ca_intermediates)
            .map_err(|e| ConfigError(e.to_string()))?;
        if self.memory.host_bytes >= self.memory.task_bytes {
            return Err(ConfigError(format!(
                "the host's own memory, {} bytes, leaves none of the task's {} bytes for a reader",
                self.memory.host_bytes, self.memory.task_bytes
            )));
        }
        let bad = |reader: &Id, why: &str| Err(ConfigError(format!("reader {reader}: {why}")));
        for (i, reader) in self.readers.iter().enumerate() {
            if self.readers[..i].iter().any(|r| r.name == reader.name) {
                return bad(&reader.name, "named twice");
            }
            if check_pairing(&reader.identity, &reader.trust).is_err() {
                return bad(
                    &reader.name,
                    "a chain id is read from an rpc pool, and a genesis hash by a light client",
                );
            }
            if let Err(broken) = reader.trust.check() {
                return bad(&reader.name, broken.0);
            }
            match (&reader.trust, &reader.light_client) {
                (TrustRule::LightClient(_), None) => {
                    return bad(&reader.name, "a light client needs its rule");
                }
                (TrustRule::RpcPool { .. }, Some(_)) => {
                    return bad(&reader.name, "an rpc pool's reader reaches its pool alone");
                }
                _ if (reader.state_seal_key.is_some() || reader.state_dir.is_some())
                    && reader.light_client.is_none() =>
                {
                    return bad(&reader.name, "only a light client has a saved state");
                }
                _ if reader.state_seal_key.as_deref().is_some_and(|k| {
                    k == reader.statement_key.as_str()
                        || rutent_contracts::module_interface::Name::new(k).is_none()
                }) =>
                {
                    return bad(
                        &reader.name,
                        "a sealing key is named, and is not the statement key",
                    );
                }
                (_, Some(rule)) if rule.max_connections == 0 || rule.ports.is_empty() => {
                    return bad(
                        &reader.name,
                        "a light client reaches at least one port and one connection",
                    );
                }
                _ => {}
            }
            let l = &reader.limits;
            // A zero restart delay too (`T-015-05`): a reader that fails at once would be started again without end.
            if l.hang_after_ms == 0
                || l.start_within_ms == 0
                || l.restart_after_ms == 0
                || l.pending == 0
                || l.egress_give_up_after_ms == 0
                || l.max_frame == 0
                || l.calls_per_question == 0
                || l.background_calls_per_window == 0
                || l.background_window_ms == 0
                || l.history_calls_per_window == 0
                || l.stop_within_ms == 0
            {
                return bad(&reader.name, "every bound is above zero");
            }
            if l.pending > MAX_PENDING {
                return bad(
                    &reader.name,
                    "at most MAX_PENDING (4096) questions wait for a reader",
                );
            }
        }
        Ok(())
    }
}

/// Whether `program` is a file the host could execute.
fn runnable(program: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(program)?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a file"));
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    Ok(())
}

/// The line the host logs, when it happens, for a reader whose process didn't start: the reader, its program and the
/// OS error.
pub fn did_not_start_line(reader: &ReaderConfig, error: &std::io::Error) -> String {
    format!(
        "rutent-reader-host: reader {} didn't start: its program {}: {error}",
        reader.name,
        reader.program.display()
    )
}
