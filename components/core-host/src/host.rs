//! The core host (`T-030-01`): Core's three parts and the libraries in one process, wired to the deployment the
//! settings name, and reopened from the log before it takes a call.
//!
//! # Start-up, in order
//!
//! 1. **The keys**, resolved by name from the key store (`T-030-05`); any two the same is refused (a key of one
//!    purpose is never another's).
//! 2. **The log's store**, opened and locked first, with its copy: a second core host on the same log is refused here,
//!    before it touches anything else (`INV-8`).
//! 3. **The evidence store and the log**, each with its copy, the log read back and re-attributed as it opens
//!    (`T-022-08`): the log's own checks, run before Core takes a call, on a restored log as on any other.
//! 4. **Policy**: the engine over the log's one policy handle, Core's sources and the deployment's registers, its
//!    register of sessions rebuilt from the log (`T-021-17`); then the evidence store's keeper, its reads checked by
//!    policy, and the store bound to the log.
//! 5. **The platform**, opened on its record (`T-013-10`); a record that didn't end cleanly holds every provider's
//!    releases until the operator confirms them (`T-013-11`), which the host reports and never does itself. The
//!    holding register's accounts are opened again from their node, provider and asset.
//! 6. **The reader link**, the **state machine's host**, the **checkpointer** on its store and copy, which refuses a
//!    log that fails the checkpoints it already holds, the **publication point**, the **receipts' issuer** and the
//!    **notices' outbox**.
//! 7. **Core reopens** through its own entry point ([`rutent_core_orch::schedule::reopen::reopen`], `T-020-46`), which
//!    rebuilds every part from the log; the host holds what it answers, hands each filing that waits for its customer to
//!    Core's sources again (`F-020`'s notes), and lets Core's run resume (`schedule::resume`). Only then does it feed the
//!    state machine and answer.
//! 8. **The timer's period** is held to the cadences Core reopened with: zero, or longer than the shortest cadence
//!    above zero of Core's jobs, is refused (`T-030-04`, [`crate::timer::check`]). A live cadence shorter than the
//!    period is refused when it is set, so no setting taken live refuses a restart. So is a `price_refresh` cadence
//!    shorter than a price's validity window (`T-030-16`, `prices.validity_seconds`), live and here. The state
//!    machine's backups' period is held to 15 minutes at most (`T-030-06`, [`crate::backup::check`]).
//!
//! # A failed write or sync stops the host
//!
//! The log's, the checkpoints' and the evidence store's stores each set a mark when a write or a sync fails, and refuse
//! everything after it (R-FSYNC). The host reads the marks after each call; once one is set it is
//! [stopped](CoreHost::stopped) and answers nothing more, and the process that holds it exits for its supervisor to
//! start it again, which reads every record back from the disk.
//!
//! # What isn't here, and where it goes
//!
//! - Nothing of the timer's: [`crate::timer`] calls [`CoreHost::tick`] at its period on the thread that holds Core,
//!   between the calls the transport (`T-030-03`) hands it for [`CoreHost::answer`] ([`crate::transport`],
//!   [`crate::calls`]).
//! - Re-admitting the releases a restarted platform holds: the host admits no release in this row and keeps no store of
//!   each accepted release's assertion and binaries, so it has none to admit again; the operator's admission and
//!   confirmation are decided commands `T-030-03` carries. The store and the re-admission in accepted order are a fix
//!   row of `F-030`, which `T-033-01`'s drill checks (`F-030`'s notes).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rutent_contracts::core_internal::calls::{AppendFailure, GeneralEntry, KeptStatements, Log};
use rutent_contracts::core_internal::{
    Actor, ActorKind, Authorisation, Entry, Frozen, Receipt, Role, VerifiedEntry, What,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::{Deployment, ProtocolVersions, VERSION};
use rutent_contracts::router_api::{Id, PolicyBounds};
use rutent_core_audit::checkpoint::{Checkpointer, Schedule as CheckpointSchedule};
use rutent_core_audit::log::store::{Failed, Syncer};
use rutent_core_audit::receipts::receipt::{Issued as ReceiptIssued, Issuer};
use rutent_core_audit::receipts::store::{BoundStore, Keeper, LogsRead};
use rutent_core_authz::engine::Engine;
use rutent_core_orch::arrival::Arrivals;
use rutent_core_orch::closing::{Closing, Readers};
use rutent_core_orch::hand_on::HandOn;
use rutent_core_orch::intake::Intake;
use rutent_core_orch::notice::Notices;
use rutent_core_orch::quote::{Holds, Prices};
use rutent_core_orch::recalc::Recalculations;
use rutent_core_orch::reversal::Reversals;
use rutent_core_orch::rounds::Issued;
use rutent_core_orch::schedule::Schedule;
use rutent_core_orch::segments::Segments;
use rutent_core_orch::snapshot::{Exposures, Price, Releases, SystemClock};
use rutent_core_orch::stuck::{Linked, Mover, Stuck};
use rutent_prov::catalogue::{Catalogue, CheckBound};
use rutent_prov::holding::wallet::Holdings;
use rutent_prov::module::types::Envelope;

use crate::fresh::OsFresh;
use crate::keys;
use crate::machine::{self, Feed};
use crate::notices::Outbox;
use crate::platform::{self, CorePlatform, Opened};
use crate::policy::{
    CoreSources, Deployed, FixedRulesOnly, LogRead, PolicyHandle, PolicySide, Registers,
};
use crate::settings::Settings;
use crate::stores::{self, Behind, CoreLog, LogStore, Publication, ShelfWatch, StoreRefused};

/// Orchestration's handle on the log: it appends general entries, and reads the log's history, as core-orch's
/// `Journal` port asks; it takes no decision entry.
pub struct GeneralHandle(pub(crate) Rc<RefCell<CoreLog>>);

impl Log for GeneralHandle {
    fn append(&mut self, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
        self.0.borrow_mut().append(entry)
    }
}

impl rutent_core_orch::segments::lifecycle::Journal for GeneralHandle {
    fn history(&self) -> Frozen<(Receipt, Entry)> {
        self.0.borrow().view()
    }
}

/// Why the core host didn't start.
#[derive(Debug)]
pub enum StartRefused {
    /// A key file.
    Key(keys::KeyRefused),
    /// Two of the deployment's keys are one.
    KeyAcrossPurposes,
    /// A name in the settings isn't an identifier.
    Name(String),
    /// A store: the log's store held by another core host among them.
    Store(StoreRefused),
    /// The registers.
    Registers(crate::policy::RegistersRefused),
    /// The module platform.
    Platform(platform::PlatformRefused),
    /// The reader link.
    Readers(String),
    /// The state machine's host.
    StateMachine(rutent_contracts::state_machine::host::HostError),
    /// The checkpointer refused the log or its store: a log that fails the checkpoints the store holds among them.
    Checkpoints(AppendFailure),
    /// The receipts' issuer refused its key.
    Receipts(rutent_contracts::core_internal::Violation),
    /// The notices' outbox.
    Notices(std::io::Error),
    /// Core didn't reopen on its log.
    Reopen(rutent_core_orch::schedule::reopen::ReopenRefused),
    /// The transport's revocation list couldn't be read, or its change recorded.
    Revocations(AppendFailure),
    /// The release store couldn't be opened.
    Releases(String),
    /// The timer's settings: a period of zero, or longer than the shortest cadence above zero of Core's jobs, or a
    /// bound of zero periods (`T-030-04`).
    Tick(crate::timer::TickRefused),
    /// One of the operator's settings the deployment starts with wasn't set: refused by policy or by its target, or
    /// not recorded (`T-030-14`).
    FirstStart(String),
    /// The backups' settings: a period of zero, or longer than the 15-minute window (`T-030-06`).
    Backup(crate::backup::BackupRefused),
    /// The first start on a restored state machine couldn't hold what the restore lost, or clear the restore's marker
    /// once it had (`T-030-06`).
    Restore(String),
    /// The deployment's name, or one of its keys, is another deployment's that the settings hold it apart from
    /// (`REQ-PRT-1`, `T-030-09`): which, and what they share.
    AnotherDeployment(String),
    /// A setting that would fail open for this kind of deployment: its settings are refused as `check` refuses them
    /// (`P-M1`, `C-M5`).
    FailsOpen(String),
    /// The `price_refresh` cadence Core reopened with is shorter than a price's validity window (`T-030-16`).
    PriceRefresh {
        /// The cadence, in seconds.
        cadence_seconds: u64,
        /// The window, in seconds.
        validity_seconds: u64,
    },
}

impl std::fmt::Display for StartRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the core host didn't start: {self:?}")
    }
}

fn id(text: &str) -> Result<Id, StartRefused> {
    Id::new(text).ok_or_else(|| StartRefused::Name(text.to_owned()))
}

/// The id the deployment names a provider's tuple by: the digest of its canonical description. The operator's grant
/// command names tuples so, and Core's catalogue rebuild reads them back so.
pub fn tuple_id(provider: &str, tuple: &rutent_prov::catalogue::TupleKey) -> Id {
    let node = |end: &rutent_prov::catalogue::Endpoint| match end {
        rutent_prov::catalogue::Endpoint::Inner(n) => serde_json::json!(n),
        rutent_prov::catalogue::Endpoint::Outer(n) => serde_json::json!({ "network": n }),
    };
    let mut value = serde_json::json!({
        "provider": provider,
        "category": tuple.category,
        "origin": node(&tuple.origin),
        "destination": node(&tuple.destination),
        "asset": tuple.asset,
    });
    if let Some(to) = &tuple.to_asset {
        value["to_asset"] = to.clone().into();
    }
    let digest = rutent_contracts::provider_role::to_canonical(&value)
        .map(|canonical| rutent_prov::module::wire::sha256(&canonical))
        .unwrap_or_default();
    Id::new(format!("tuple-{}", digest.get(..32).unwrap_or("none")))
        .expect("a tuple id is an identifier")
}

/// The authorisation `authorisation` of `order` with the terms policy's register holds in force for it.
pub(crate) fn authorised<'a>(
    entries: impl IntoIterator<Item = &'a Entry> + Clone,
    order: &Id,
    authorisation: &Id,
) -> Option<Authorisation> {
    let requester =
        rutent_core_authz::funds::parties_in(entries.clone(), order).map(|p| p.requester);
    rutent_core_authz::funds::Authorised::of(rutent_core_authz::funds::permitted_in(entries))
        .in_force_as(order, None, requester.as_ref(), authorisation)
        .cloned()
}

/// The evidence store's own findings (`CoreHost::evidence_findings`): what it reports of the log's evidence that the
/// outside checker can't read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvidenceFindings {
    /// Statements of stated entries whose bytes are gone with no erasure.
    pub missing: Vec<String>,
    /// Erasures the log decided that the store refused, with why.
    pub refused_erasures: Vec<String>,
    /// Erasures carried out that the log hadn't settled, with why.
    pub unsettled_erasures: Vec<String>,
}

impl EvidenceFindings {
    /// Whether the store reports nothing.
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty()
            && self.refused_erasures.is_empty()
            && self.unsettled_erasures.is_empty()
    }
}

/// The core host.
pub struct CoreHost {
    pub(crate) clock: SystemClock,
    pub(crate) core: Actor,
    pub(crate) operator: Actor,
    pub(crate) deployment: Deployment,
    pub(crate) log: Rc<RefCell<CoreLog>>,
    pub(crate) general: GeneralHandle,
    pub(crate) bound: BoundStore<LogStore, LogsRead>,
    pub(crate) keeper: Keeper,
    pub(crate) kept: LogsRead,
    pub(crate) policy: PolicySide,
    pub(crate) sources: CoreSources,
    pub(crate) deployed: Deployed,
    pub(crate) platform: CorePlatform,
    pub(crate) opened: Opened,
    pub(crate) catalogue: Catalogue,
    pub(crate) intake: Intake,
    /// The providers' state journal, where the settings name one (`T-031-11`): the takeover command's.
    pub(crate) state: Option<crate::state_journal::StateHandle>,
    pub(crate) arrivals: Arrivals,
    pub(crate) segments: Segments,
    pub(crate) stuck: Stuck,
    pub(crate) mover: Mover,
    pub(crate) holdings: Rc<RefCell<Holdings>>,
    pub(crate) linked: Linked,
    pub(crate) hand_on: HandOn,
    pub(crate) notices: Notices,
    pub(crate) notice_key: keys::Notices,
    pub(crate) outbox: Outbox,
    pub(crate) closing: Closing,
    pub(crate) books: crate::ports::KeptBooks,
    pub(crate) holds: Holds,
    pub(crate) readers: Readers,
    pub(crate) issued: Issued,
    pub(crate) reversals: Reversals,
    pub(crate) recalculations: Recalculations,
    pub(crate) exposures: Exposures,
    pub(crate) reported: Prices,
    pub(crate) releases: Releases,
    pub(crate) signer: keys::Operator,
    /// The lines the host wrote as it started, besides its journal's: what an operator was told then.
    pub(crate) start_alerts: Vec<String>,
    pub(crate) fresh: OsFresh,
    pub(crate) bounds: PolicyBounds,
    pub(crate) base_bounds: PolicyBounds,
    pub(crate) settings: rutent_core_orch::settings::Settings,
    /// The prices Core quotes from (`T-030-16`, part 3): each granted tuple's last price from its provider's own signed
    /// dry run, refreshed by the `price_refresh` job and in force until it lapses. A tuple with none is quoted from
    /// nothing, failing closed.
    pub(crate) prices: rutent_core_orch::rounds::prices::PriceBook,
    pub(crate) feed: Feed,
    /// Why the state machine's host last refused an input, while it refuses it: the feed is stalled there.
    pub(crate) feed_stalled: Option<String>,
    /// The checkpoints the store holds that the last tick didn't publish.
    pub(crate) checkpoints_pending: usize,
    /// Since when a checkpoint has been waiting to be published, while one is (`OBL-8`): when a tick first left one
    /// unpublished, cleared by the tick that publishes every one.
    pub(crate) checkpoints_unpublished_since: Option<std::time::Instant>,
    /// The checkpoint schedule's period: a checkpoint unpublished for longer is late (`OBL-8`).
    pub(crate) checkpoints_every: std::time::Duration,
    /// When each login's recent `advertise` calls were taken, to hold it to [`crate::grants::ADVERTISE_PER_WINDOW`]
    /// in [`crate::grants::ADVERTISE_WINDOW`] (`C-M2`).
    pub(crate) advertised:
        std::collections::BTreeMap<String, std::collections::VecDeque<std::time::Instant>>,
    /// The providers' processes run in no cgroup of their own (`"cgroup": "none"`, a development or test deployment's
    /// own choice): bounded by their address space alone. Said as a metric, so a deployment that runs so shows it.
    pub(crate) providers_unbounded: bool,
    /// The host runs under the test profile, said as a metric (`B-M-PROF-1`).
    pub(crate) test_profile: bool,
    /// The timer's settings: a live cadence shorter than its period is refused (`T-030-04`).
    pub(crate) tick: crate::settings::Tick,
    /// The state machine's backups, where the settings name them (`T-030-06`).
    pub(crate) backups: crate::backup::Backups,
    /// Where the state machine's host runs, whose directory a restore leaves its marker in (`T-030-06`).
    pub(crate) state_machine: crate::settings::StateMachine,
    /// Orders released from their hold since the state machine's restore whose inputs aren't all fed yet (`T-030-06`).
    pub(crate) released_unfed: BTreeSet<String>,
    /// The cold store's sweep: its period, and when it is next due (`T-030-06` (5)).
    pub(crate) cold_sweep: (std::time::Duration, std::time::Instant),
    pub(crate) schedule: Schedule,
    pub(crate) checkpoints: Checkpointer<LogStore, LogsRead, LogStore>,
    /// The publication point the checkpoints and their openings are written to.
    pub(crate) publication: Publication,
    /// The issuer of parties' receipts, on the log's own key.
    pub(crate) receipts: Issuer<LogStore, LogsRead>,
    /// The marks the stores set when a write or a sync fails: the log's, the checkpoints' and the evidence store's.
    pub(crate) failed: [Failed; 3],
    /// The evidence store's shelf: its copy's lag.
    pub(crate) shelf: ShelfWatch,
    /// Why the host stopped, once a store's write or sync failed: it answers nothing after.
    pub(crate) stopped: Option<String>,
    /// The decision records Core signed, as the evidence store keeps them, held to the log's digests, by id.
    pub(crate) records: BTreeMap<String, Vec<u8>>,
    /// The transport's revocation list: the logins that reach nothing (`T-030-03`).
    pub(crate) revoked: std::path::PathBuf,
    /// The revocation list in force, as the log last recorded it.
    pub(crate) revocations: crate::calls::Revocations,
    /// The release store (`T-030-16`).
    pub(crate) release_store: crate::releases::ReleaseStore,
    /// The releases held at start, each its provider and version: each needs a new permitted admission.
    pub(crate) releases_held: Vec<(Id, Id, crate::releases::Held)>,
    /// The cutover runner's daily reports, watched for one missed (`T-030-08`).
    pub(crate) report_watch: crate::cutover::ReportWatch,
    /// How many times the readers' re-check has asked each network's reader again since the host started (`T-030-17`),
    /// for the metrics.
    pub(crate) reader_recheck_attempts: std::collections::BTreeMap<String, u64>,
    /// The moves, by order and segment, whose provider has answered both `failed` and `settled` since the host started,
    /// for the metrics: each counted once.
    pub(crate) contradicted: std::collections::BTreeSet<(String, String)>,
    /// Where the metrics file is written once per tick, if the settings name a place (`T-033-02`).
    metrics_dir: Option<std::path::PathBuf>,
    /// A write of the metrics file failed and was said so: it is said again only after one succeeds.
    metrics_failing: bool,
    /// Each listed advertisement the platform's world refused, by its maker, with why (`T-030-16`, part 4a).
    pub(crate) advertisements_refused: Vec<(String, String)>,
    /// The reserve-owned register entries the catalogue refused as their owner's advertisement was listed, each by its
    /// node with why: left out, so its node isn't routable, and told to the operator (L1).
    pub(crate) reserve_refused: Rc<RefCell<Vec<(String, String)>>>,
}

/// Writes `line` to the host's journal (its standard error) and keeps it in `alerts`, the lines the host wrote as it started
/// ([`CoreHost::start_alerts`]): the one place a start line is written, so what an operator reads and what a test reads are one.
fn announce(alerts: &mut Vec<String>, line: String) {
    eprintln!("{line}");
    alerts.push(line);
}

impl CoreHost {
    /// The prices in force now, which Core quotes from: none where Core's clock can't be read, failing closed.
    pub(crate) fn current_prices(&self) -> Vec<Price> {
        rutent_core_orch::snapshot::Clock::now(&self.clock)
            .timestamp()
            .map(|now| self.prices.current(&now))
            .unwrap_or_default()
    }

    /// Starts the core host on `settings`: every port opened in its order, and Core reopened from its log.
    ///
    /// # Errors
    ///
    /// Where any port refuses, a second host on the same log among them, or Core doesn't reopen.
    pub fn start(settings: &Settings) -> Result<Self, StartRefused> {
        Self::start_syncing(settings, rutent_core_audit::log::store::os_sync())
    }

    /// Starts the core host as [`CoreHost::start`] does, its log's and checkpoints' files synced to the disk by `sync`
    /// rather than the operating system's `fsync`: a drill's, which fails where the drill says.
    ///
    /// # Errors
    ///
    /// As [`CoreHost::start`].
    pub fn start_syncing(settings: &Settings, sync: Syncer) -> Result<Self, StartRefused> {
        Self::start_with(settings, sync, stores::CopyWriters::default())
    }

    /// Starts the core host as [`CoreHost::start_syncing`] does, its log's copy and its checkpoints' copy written by
    /// `copies` rather than the operating system's write: a test's, which fails where the test says, so the lag of a
    /// copy the host opens itself can be drilled through the host. The binary starts the host with [`CoreHost::start`]
    /// and no setting, verb or environment variable reaches this.
    ///
    /// # Errors
    ///
    /// As [`CoreHost::start`].
    pub fn start_with(
        settings: &Settings,
        sync: Syncer,
        copies: stores::CopyWriters,
    ) -> Result<Self, StartRefused> {
        // 0. Settings that would fail open, refused before anything is touched, as `check` refuses them.
        settings
            .check_fails_closed()
            .map_err(|e| StartRefused::FailsOpen(e.to_string()))?;
        //    The profile admits the test-only powers the settings ask for, before anything opens (`T-030-02`): a
        //    production host that is given one refuses to start.
        settings
            .platform
            .check_profile()
            .map_err(|e| StartRefused::Platform(crate::platform::PlatformRefused(e.to_string())))?;
        //    Held apart from the deployments the settings name (`REQ-PRT-1`, `T-030-09`): its name before any key is
        //    read, since the key store's bucket is under the name.
        if let Some(other) = settings
            .deployment
            .apart_from
            .iter()
            .find(|other| other.name == settings.deployment.name)
        {
            return Err(StartRefused::AnotherDeployment(format!(
                "the name {} is the deployment's this one is held apart from",
                other.name
            )));
        }
        // 1. The keys.
        let resolved =
            keys::resolve(&settings.keys, &settings.deployment.name).map_err(StartRefused::Key)?;
        if resolved.any_shared() {
            return Err(StartRefused::KeyAcrossPurposes);
        }
        let publics = resolved.publics();
        //    And its keys, once resolved: none may be one of another deployment's.
        for other in &settings.deployment.apart_from {
            if let Some(shared) = publics.iter().find(|key| other.keys.contains(key)) {
                return Err(StartRefused::AnotherDeployment(format!(
                    "the key {} is {}'s",
                    shared.as_str(),
                    other.name
                )));
            }
        }
        let keys::Resolved {
            operator: operator_key,
            receipts: receipts_key,
            checkpoints: checkpoints_key,
            notices: notice_key,
            destination_owner,
        } = resolved;
        // No silent start without the key of the commitments to a destination's owner: the host runs, and says so
        // (`REQ-ORD-24`, readiness row A12).
        let mut start_alerts = Vec::new();
        if let Some(line) = keys::destination_owner_alert(&destination_owner) {
            announce(&mut start_alerts, line);
        }
        let deployment = Deployment {
            name: settings.deployment.name.clone(),
            operator_key: publics[0].clone(),
        };
        let core = Actor {
            party: id(&settings.actors.core.party)?,
            acts: id(&settings.actors.core.acts)?,
            role: Role::Core,
            kind: ActorKind::Component,
        };
        let operator = Actor {
            party: id(&settings.actors.operator.party)?,
            acts: id(&settings.actors.operator.acts)?,
            role: Role::Operator,
            kind: ActorKind::Component,
        };

        // 2. The log's store, locked first; 3. the evidence store and the log.
        let (store, log_failed) =
            stores::log_store_writing(&settings.log, sync.clone(), copies.log)
                .map_err(StartRefused::Store)?;
        let log_settings = rutent_core_audit::log::Settings::new(
            id(&settings.log.name)?,
            deployment.clone(),
            operator.acts.clone(),
            operator.party.clone(),
        );
        let shelf = ShelfWatch::default();
        let (evidence, log) = stores::open_log(log_settings, store, &settings.evidence, &shelf)
            .map_err(StartRefused::Store)?;

        // 4. Policy.
        let registers = Registers::from_settings(
            &settings.registers,
            operator.party.as_str(),
            core.party.as_str(),
        )
        .map_err(StartRefused::Registers)?;
        let deployed = Deployed {
            registers: Rc::new(RefCell::new(registers)),
        };
        let sources = CoreSources::new(
            LogRead(Rc::clone(&log)),
            LogRead(Rc::clone(&log)),
            deployed.clone(),
        );
        let mut engine =
            Engine::with_policy(PolicyHandle::new(&log), FixedRulesOnly, sources.clone());
        engine.reopen();
        let policy = PolicySide::new(Rc::new(RefCell::new(engine)));
        let keeper = evidence.keeper(Box::new(policy.clone()));
        let kept = evidence.for_the_log();
        let bound = evidence
            .bind(Rc::clone(&log))
            .map_err(|e| StartRefused::Store(StoreRefused::Evidence(e)))?;

        let mut catalogue = Catalogue::new();
        catalogue.set_context(deployment.clone(), VERSION);
        catalogue.set_check_bound(CheckBound {
            max_counted: settings.catalogue.checks_per_window,
            window_secs: settings.catalogue.window_seconds,
        });
        catalogue.set_answer_within(settings.catalogue.check_answered_within_seconds);
        policy.engine().borrow().register().open_in(&mut catalogue);

        // 5. The platform, and the holding register's accounts.
        let envelope = Envelope {
            deployment: deployment.clone(),
            protocol_version: VERSION.to_owned(),
        };
        let world = platform::world(&settings.platform, settings.deployment.kind, &envelope)
            .map_err(StartRefused::Platform)?;
        let state = world.state().handle();
        let (platform, opened) =
            platform::open(&settings.platform, world, envelope).map_err(StartRefused::Platform)?;
        let mut holdings = Holdings::default();
        for account in &settings.registers.holding_accounts {
            holdings.reopen_account(&platform, &account.node, &account.asset, &account.provider);
        }

        // 6. The reader link, the state machine's host, the checkpointer and the notices' outbox.
        let read = |path: &std::path::Path| {
            std::fs::read(path)
                .map_err(|e| StartRefused::Readers(format!("{}: {e}", path.display())))
        };
        // The reader host's certificate is held to the operator's root through an accepted intermediate, the list the
        // transport holds its callers to (`T-030-03`, `DEC-28`).
        let intermediates = rutent_core_orch::closing::readers::Intermediates::new(
            &settings.operator_ca.intermediates,
        )
        .map_err(|e| StartRefused::Readers(format!("the accepted intermediates: {e:?}")))?;
        let tls = rutent_core_orch::closing::readers::ReaderTls::through(
            &read(&settings.operator_ca.root)?,
            &read(&settings.readers.chain)?,
            &read(&settings.readers.key)?,
            &intermediates,
        )
        .map_err(|e| StartRefused::Readers(format!("Core's reader link: {e:?}")))?;
        let mut readers = Readers::new(
            tls,
            deployment.clone(),
            ProtocolVersions::only(VERSION),
            Box::new(SystemClock),
        );
        for (setting, address) in &settings.readers.hosts {
            readers = readers.with_host(setting, *address);
        }
        crate::backup::check(&settings.backup).map_err(StartRefused::Backup)?;
        // A restore cut off before it finished leaves a store that may be half made: it is run again first.
        if let Some(crate::backup::Marker::Importing(from)) =
            crate::backup::marker(&settings.state_machine)
        {
            return Err(StartRefused::Restore(format!(
                "the state machine's restore from {from} didn't finish: run restore-stm again"
            )));
        }
        let feed =
            Feed::new(machine::open(&settings.state_machine).map_err(StartRefused::StateMachine)?);
        let schedule = CheckpointSchedule::new(
            &rutent_contracts::router_api::Timestamp::new(&settings.checkpoints.first)
                .ok_or_else(|| StartRefused::Name(settings.checkpoints.first.clone()))?,
            settings.checkpoints.every_seconds,
        )
        .map_err(|v| StartRefused::Checkpoints(AppendFailure::Refused(v)))?;
        let (checkpoint_store, checkpoints_failed) =
            stores::checkpoint_store_writing(&settings.checkpoints, sync, copies.checkpoints)
                .map_err(StartRefused::Store)?;
        let checkpoints =
            Checkpointer::new(Rc::clone(&log), checkpoint_store, checkpoints_key, schedule)
                .map_err(StartRefused::Checkpoints)?;
        let publication =
            Publication::open(&settings.checkpoints.publication).map_err(StartRefused::Store)?;
        let receipts = Issuer::new(Rc::clone(&log), Box::new(policy.clone()), receipts_key)
            .map_err(StartRefused::Receipts)?;
        let outbox = Outbox::open(&settings.notices.outbox).map_err(StartRefused::Notices)?;

        let base_bounds: PolicyBounds = serde_json::from_value(serde_json::json!({
            "deployment": deployment,
            "protocol_version": VERSION,
            "policy_version": settings.routing.policy_version,
            "max_hops": settings.routing.max_hops,
            "max_parts": settings.routing.max_parts,
            "excluded_providers": settings.routing.excluded_providers,
            "excluded_tuples": [],
            "provider_ceilings": [],
            "publisher_ceilings": [],
            "operator_fee": { "flat": "0", "proportional": { "numerator": "0", "denominator": "1" } },
            "slippage_limits": [],
        }))
        .map_err(|e| StartRefused::Name(format!("the routing settings: {e}")))?;

        let mut host = CoreHost {
            clock: SystemClock,
            notices: Notices::new(id(&settings.deployment.name)?, operator.party.clone()),
            core,
            operator,
            deployment,
            general: GeneralHandle(Rc::clone(&log)),
            log,
            bound,
            keeper,
            kept,
            policy,
            sources,
            deployed,
            platform,
            opened,
            catalogue,
            intake: Intake::new(),
            state,
            arrivals: Arrivals::new(),
            segments: {
                let mut segments = Segments::new();
                segments.confirm_destinations();
                segments
            },
            stuck: Stuck::new(),
            mover: Mover::new(),
            holdings: Rc::new(RefCell::new(holdings)),
            linked: Linked::new(),
            hand_on: HandOn::new(),
            notice_key: keys::Notices::new(notice_key),
            outbox,
            closing: Closing::new(),
            books: crate::ports::KeptBooks::default(),
            holds: Holds::new(),
            readers,
            issued: Issued::new(),
            reversals: Reversals::default(),
            recalculations: Recalculations::default(),
            exposures: Exposures::new(),
            reported: Prices::new(),
            releases: Releases::new(),
            signer: keys::Operator::new(operator_key).with_owner_key(destination_owner.held()),
            start_alerts,
            fresh: OsFresh::new(),
            bounds: base_bounds.clone(),
            base_bounds,
            settings: rutent_core_orch::settings::Settings::new(),
            prices: rutent_core_orch::rounds::prices::PriceBook::new(
                settings.prices.validity_seconds,
            ),
            feed,
            schedule: Schedule::new(),
            checkpoints,
            publication,
            receipts,
            failed: [log_failed, checkpoints_failed, shelf.failed()],
            shelf,
            stopped: None,
            records: BTreeMap::new(),
            revoked: settings.transport.revoked.clone(),
            revocations: crate::calls::Revocations::default(),
            release_store: crate::releases::ReleaseStore::open(
                &settings.releases.store,
                &settings.releases.copy,
            )
            .map_err(|e| StartRefused::Releases(e.to_string()))?,
            releases_held: Vec::new(),
            advertisements_refused: Vec::new(),
            reserve_refused: Rc::new(RefCell::new(Vec::new())),
            feed_stalled: None,
            checkpoints_pending: 0,
            checkpoints_unpublished_since: None,
            advertised: std::collections::BTreeMap::new(),
            providers_unbounded: settings.platform.cgroup == crate::settings::Cgroup::None,
            test_profile: settings.platform.profile == rutent_prov::profile::Profile::Test,
            checkpoints_every: std::time::Duration::from_secs(
                settings.checkpoints.every_seconds.max(1),
            ),
            tick: settings.tick,
            backups: crate::backup::Backups::new(
                &settings.backup,
                crate::backup::BackupClock::new(),
            ),
            state_machine: settings.state_machine.clone(),
            released_unfed: BTreeSet::new(),
            cold_sweep: {
                let period = std::time::Duration::from_millis(settings.cold_sweep.period_ms.max(1));
                (period, std::time::Instant::now() + period)
            },
            report_watch: crate::cutover::ReportWatch::default(),
            reader_recheck_attempts: std::collections::BTreeMap::new(),
            contradicted: std::collections::BTreeSet::new(),
            metrics_dir: settings.metrics.as_ref().map(|m| m.dir.clone()),
            metrics_failing: false,
        };
        host.report_watch = crate::cutover::ReportWatch::opened(host.log.borrow().entries());
        // 7. Core reopens from its log, before it takes a call.
        host.reopen_core()?;
        host.log_link_sources();
        // 8. The timer's period, held to the cadences Core reopened with (`T-030-04`).
        crate::timer::check(&settings.tick, host.schedule.cadences())
            .map_err(StartRefused::Tick)?;
        //    And the price refresh's cadence, held to a price's validity window (`T-030-16`).
        let cadence = host
            .schedule
            .cadences()
            .of(rutent_core_orch::schedule::Job::PriceRefresh);
        if cadence < settings.prices.validity_seconds {
            return Err(StartRefused::PriceRefresh {
                cadence_seconds: cadence,
                validity_seconds: settings.prices.validity_seconds,
            });
        }
        // 9. Every release the log holds admitted, admitted again from the store in its order, before Core takes a
        //    call; one withdrawn, revoked or declared exploited stays evidence, never compiled again (`T-030-16`).
        host.releases_held = host.readmit();
        // 10. The transport's revocation list: the one the log holds, and the file's, its change recorded before any
        //    call is taken (`T-030-03`).
        host.revocations = crate::calls::Revocations::recorded(host.log.borrow().entries());
        host.revocations_in_force()
            .map_err(StartRefused::Revocations)?;
        // 11. The operator's settings the deployment starts with, each the log doesn't hold yet set through the
        //     operator's decided command over the transport's own entry point (`T-030-14`).
        host.set_first_settings(&settings.first_start)?;
        Ok(host)
    }

    /// Reopens Core on its log through Core's own entry point, which rebuilds every part in its own order; the host
    /// hands it only the deployment's pieces and holds what it answers, then lets Core's run resume.
    fn reopen_core(&mut self) -> Result<(), StartRefused> {
        use rutent_core_orch::schedule::reopen::{Deployment, Kept, Platform, Relist, reopen};

        struct Store<'a>(&'a mut LogsRead);
        impl Kept for Store<'_> {
            fn bytes(&mut self, commitment: &Digest) -> Option<Vec<u8>> {
                let kept = KeptStatements::kept(self.0, commitment).ok()??;
                rutent_core_audit::receipts::store::bearing_out(&kept)
            }
            fn statements(&mut self) -> &mut dyn KeptStatements {
                self.0
            }
        }
        struct Platformed<'a> {
            platform: &'a mut CorePlatform,
            judge: &'a Catalogue,
            holdings: &'a Rc<RefCell<Holdings>>,
            key: keys::Operator,
            bounds: &'a PolicyBounds,
            maker: Id,
            clock: &'a SystemClock,
        }
        impl Platform for Platformed<'_> {
            fn releases(
                &mut self,
                with: &mut dyn FnMut(&dyn rutent_core_orch::segments::lifecycle::Releases),
            ) {
                let releases = rutent_core_orch::segments::lifecycle::Judged {
                    platform: &mut *self.platform,
                    judge: self.judge,
                };
                with(&releases);
            }
            fn landings(
                &mut self,
                with: &mut dyn FnMut(&mut dyn rutent_core_orch::segments::Landings),
            ) {
                let Some(made_at) = rutent_core_orch::snapshot::Clock::now(self.clock).timestamp()
                else {
                    return;
                };
                let operator = rutent_core_orch::stuck::OperatorSigns::new(
                    &mut self.key,
                    self.bounds,
                    self.maker.clone(),
                    made_at,
                );
                let mut holdings = self.holdings.borrow_mut();
                let mut landing = crate::holding::Landing {
                    holdings: &mut holdings,
                    platform: &mut *self.platform,
                    operator: &operator,
                };
                with(&mut landing);
            }
        }

        let history: Vec<(Receipt, Entry)> = self.log.borrow().entries().to_vec();
        let register = Rc::clone(&self.log);
        let accepted = move |maker: &str| {
            register
                .borrow()
                .accepted_advertisement(maker)
                .map(|a| a.commitment)
        };
        // Each grant's terms (`T-030-16`; the row review of #395, H1, and the review of part 2, M1): a `grant-terms`
        // statement the log verified as the operator's, read back from the evidence store and held to the log's
        // commitment, is the terms of the grant whose effects it names, and of no other. Each such effect that is a
        // `done` grant of the statement's provider reopens on those terms, keyed by its provider and its effect's time
        // (the `at` the rebuild hands over). A grant with no terms of its own (lost to a crash between its effects and
        // its terms, or never kept) gets none, even after a later grant of its provider: the rebuild skips it, and it
        // comes back ungranted, failing closed, until the operator grants it again. Two grants of a provider whose
        // effects share a second, under different terms, get none either: the rebuild can't tell them apart. Terms of
        // no grant, a caller's policy refused among them, never reach the rebuild; terms missing or altered are refused
        // by the evidence store and the log before this.
        let done: Vec<&Receipt> = history
            .iter()
            .filter_map(|(_, e)| match e {
                Entry::Verified(v)
                    if v.outcome == (rutent_contracts::core_internal::Outcome::Done {}) =>
                {
                    match &v.what {
                        rutent_contracts::core_internal::What::Result { effect } => Some(effect),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect();
        let operator_acts = self.operator.acts.clone();
        // Each done grant effect, by its receipt: its provider and its time.
        let mut grant_effects: BTreeMap<u64, (&Receipt, String, u64)> = BTreeMap::new();
        let mut kept_terms: BTreeMap<
            (String, u64),
            Option<rutent_contracts::core_internal::GrantTerms>,
        > = BTreeMap::new();
        for (receipt, entry) in &history {
            match entry {
                Entry::Verified(v) => {
                    if let rutent_contracts::core_internal::What::Effect {
                        action:
                            rutent_contracts::core_internal::Action::ChangeCatalogue {
                                change: rutent_contracts::core_internal::CatalogueChange::Grant,
                                provider,
                                ..
                            },
                        ..
                    } = &v.what
                        && done.contains(&receipt)
                    {
                        grant_effects.insert(
                            u64::from(receipt.index),
                            (
                                receipt,
                                provider.as_str().to_owned(),
                                crate::grants::instant(&v.when.at).0,
                            ),
                        );
                    }
                }
                Entry::Stated(stated) => {
                    if stated.what.statement.as_str()
                        == rutent_contracts::core_internal::GRANT_TERMS_SHAPE
                        && matches!(
                            &stated.attribution,
                            rutent_contracts::core_internal::Attribution::Verified { who }
                                if who.acts == operator_acts
                        )
                        && let Some(Some(kept)) =
                            KeptStatements::kept(&mut self.kept, &stated.commitment).ok()
                        && let Some(bytes) = rutent_core_audit::receipts::store::bearing_out(&kept)
                        && let Ok(statement) = serde_json::from_slice::<
                            rutent_contracts::provider_role::Statement<
                                rutent_contracts::core_internal::GrantTerms,
                            >,
                        >(&bytes)
                        && statement.shape == rutent_contracts::core_internal::GRANT_TERMS_SHAPE
                        && statement.maker == operator_acts.as_str()
                    {
                        let terms = statement.statement;
                        for named in &terms.effects {
                            // The effect named, as the log holds it: a done grant of the terms' own provider.
                            let Some((effect, provider, at)) =
                                grant_effects.get(&u64::from(named.index))
                            else {
                                continue;
                            };
                            if *effect != named || provider != terms.provider.as_str() {
                                continue;
                            }
                            kept_terms
                                .entry((provider.clone(), *at))
                                .and_modify(|held| {
                                    if held.as_ref() != Some(&terms) {
                                        *held = None;
                                    }
                                })
                                .or_insert_with(|| Some(terms.clone()));
                        }
                    }
                }
            }
        }
        let terms = move |provider: &str, decider: &str, at: rutent_prov::catalogue::Instant| {
            kept_terms
                .get(&(provider.to_owned(), at.0))
                .and_then(Option::as_ref)
                .and_then(|terms| crate::grants::platform_terms(terms, decider, at))
        };
        // Each advertisement the log's key register accepted last, as the evidence store keeps it, held to the log's
        // commitment (`T-030-16`, part 4a): the core host installs no provider of its own, so these are the ones the
        // rebuild lists again. Handed none, it listed none, and every provider came back unlisted after a restart.
        let mut installed: Vec<(String, Vec<u8>)> = Vec::new();
        for (_, entry) in &history {
            if let Entry::Stated(stated) = entry
                && stated.what.statement.as_str()
                    == rutent_contracts::provider_role::ADVERTISEMENT_SHAPE
                && accepted(stated.attribution.maker().acts.as_str()).as_ref()
                    == Some(&stated.commitment)
                && let Some(Some(kept)) =
                    KeptStatements::kept(&mut self.kept, &stated.commitment).ok()
                && let Some(bytes) = rutent_core_audit::receipts::store::bearing_out(&kept)
            {
                let maker = stated.attribution.maker().acts.as_str().to_owned();
                installed.retain(|(provider, _)| *provider != maker);
                installed.push((maker, bytes));
            }
        }
        // Each advertisement the rebuild lists: the register's accounts at its private nodes set, and the advertisement
        // handed to the platform's world once the reopening is done (gap B).
        let mut listed_ads: Vec<Vec<u8>> = Vec::new();
        let private_registers = Rc::clone(&self.deployed.registers);
        let reserve_refused = Rc::clone(&self.reserve_refused);
        let mut joined = |catalogue: &mut Catalogue, bytes: &[u8]| {
            let refused =
                crate::grants::hold_private_nodes(catalogue, &private_registers.borrow(), bytes);
            reserve_refused.borrow_mut().extend(refused);
            listed_ads.push(bytes.to_vec());
        };
        let registers = Rc::clone(&self.deployed.registers);
        let holdings = Rc::clone(&self.holdings);
        let mut listed = |catalogue: &mut Catalogue| {
            let registers = registers.borrow();
            for (node, account) in &registers.holding_accounts {
                if holdings.borrow().account(node).is_none() {
                    continue;
                }
                let _ = catalogue.publish_operator_module(&account.provider);
                let _ = catalogue.add_public_node(node);
                // The register was held to its addresses at start-up (`Registers::from_settings`): each canonical, and
                // each held once, so the catalogue refuses none of them for its address.
                let _ =
                    catalogue.register_public_holding(node, &account.provider, &account.address);
            }
            // A reserve's own account is a public node of its own too; the account itself is registered as its owner's
            // advertisement is listed ([`crate::grants::hold_private_nodes`]), never a wallet's.
            for node in registers.reserve_holding_accounts.keys() {
                let _ = catalogue.add_public_node(node);
            }
            for account in registers.publisher_accounts.values() {
                let _ = catalogue.register_private_holding(
                    &account.node,
                    &account.publisher,
                    &account.module,
                );
            }
        };
        let logged: Vec<Entry> = history.iter().map(|(_, e)| e.clone()).collect();
        let mut in_force =
            |order: &Id, authorisation: &Id| authorised(&logged, order, authorisation);
        let mut channel = rutent_core_orch::notice::Channel {
            notices: &mut self.notices,
            key: &mut self.notice_key,
            transport: &mut self.outbox,
        };
        let judge = self.catalogue.clone();
        let reopened = reopen(
            &history,
            &mut Deployment {
                clock: &self.clock,
                core: &self.core,
                log: &mut self.general,
                kept: &mut Store(&mut self.kept),
                in_force: &mut in_force,
                catalogue: &mut self.catalogue,
                listed: &mut listed,
                relisting: Relist {
                    accepted: &accepted,
                    installed: &installed,
                    terms: &terms,
                    tuple_id: &tuple_id,
                    joined: &mut joined,
                    // Its platform's record holds the release in force, admitted again below (`T-030-16`, #454 M1).
                    lifecycle_held: true,
                },
                platform: &mut Platformed {
                    platform: &mut self.platform,
                    judge: &judge,
                    holdings: &self.holdings,
                    key: self.signer.clone(),
                    bounds: &self.bounds,
                    maker: self.operator.acts.clone(),
                    clock: &self.clock,
                },
                fresh: &mut self.fresh,
                erasing: &mut crate::ports::Erasing(&self.bound),
                readers: &mut self.readers,
                operator: &mut channel,
            },
        )
        .map_err(StartRefused::Reopen)?;
        for bytes in &listed_ads {
            // A refusal is kept by its maker (`advertisements_refused`): the host starts, and that provider's module
            // takes no operation until it advertises again.
            let _ = self.hand_to_world(bytes);
        }
        self.records = reopened.records;
        self.settings = reopened.settings;
        self.bounds = self.settings.bounds(&self.base_bounds);
        self.closing = reopened.closing;
        for shared in self.closing.shared_rail_closes() {
            announce(&mut self.start_alerts, shared.line());
        }
        self.holds = reopened.holds;
        self.issued = reopened.issued;
        self.reported = reopened.prices;
        self.intake = reopened.intake;
        self.arrivals = reopened.arrivals;
        self.segments = reopened.segments;
        self.segments.confirm_destinations();
        self.exposures = reopened.exposures;
        self.hand_on = reopened.hand_on;
        self.stuck = reopened.stuck;
        self.reversals = reopened.reversals;
        self.linked = reopened.linked;
        self.schedule = reopened.schedule;
        // Each filing still waiting for its customer, handed to Core's sources' register again (`T-020-51`,
        // `T-020-55`): policy reads its parties from it until the log holds the order.
        for (_, entry) in &history {
            let Entry::Verified(VerifiedEntry {
                what:
                    What::Shown {
                        order,
                        awaiting: Some(_),
                        ..
                    },
                ..
            }) = entry
            else {
                continue;
            };
            if let Some(record) = self.arrivals.record(order) {
                self.sources.opened_orders().opened(
                    &record.order,
                    &record.parties,
                    &record.origin_reserve,
                );
            }
        }
        // The state machine restored from a backup (`T-030-06`): what the restore lost is held for the operator before
        // anything is run or fed.
        self.hold_what_the_restore_lost()?;
        // What each started order runs on, rebuilt by Core's own resume from the parts, all rebuilt now (`T-020-61`).
        rutent_core_orch::schedule::resume(&mut crate::ports::Due(self));
        self.fed();
        Ok(())
    }

    /// On the first start after the state machine's restore, where its directory holds the restore's marker
    /// (`T-030-06`, the milestone reviewer's ruling of 2026-12-04): each order whose inputs the log holds and the restored
    /// store has no record of is held for the operator, an `order_held` entry each, under one fresh restore id; an order
    /// the log holds a hold of already isn't held twice. The marker is cleared only once every hold is recorded, so a
    /// start that stops between the two compares again. Orders the store has are fed from the log as on any start,
    /// inputs newer than the backup included.
    fn hold_what_the_restore_lost(&mut self) -> Result<(), StartRefused> {
        let Some(from) = crate::backup::imported(&self.state_machine) else {
            return Ok(());
        };
        let stored: BTreeSet<String> = self
            .feed
            .machine()
            .orders()
            .map_err(StartRefused::StateMachine)?
            .iter()
            .map(|order| order.as_str().to_owned())
            .collect();
        let logged: BTreeSet<String> = machine::inputs_of(self.log.borrow().entries())
            .iter()
            .map(|input| input.subject.order.as_str().to_owned())
            .collect();
        let restore = rutent_core_orch::rounds::Fresh::id(&mut self.fresh);
        for order in logged.difference(&stored) {
            if self.intake.restored_holds().contains_key(order) {
                continue;
            }
            let id = id(order)?;
            let hold = rutent_core_orch::restored::hold(
                &mut self.general,
                &self.core,
                &self.clock,
                &id,
                &restore,
            )
            .map_err(|e| StartRefused::Restore(format!("holding {order}: {e:?}")))?;
            self.intake.hold_restored(&id, hold);
            eprintln!(
                "rutent-core-host: order {order} is held for the operator: the state machine restored from {from} has no record of it"
            );
        }
        crate::backup::clear_imported(&self.state_machine).map_err(StartRefused::Restore)
    }

    /// Feeds an order released from its hold since the state machine's restore its inputs, from the first
    /// (`T-030-06`); one the host fails is fed again on the next call.
    pub(crate) fn feed_released(&mut self, order: &str) {
        self.released_unfed.insert(order.to_owned());
        self.fed();
    }

    /// Feeds the state machine every input the log took that it wasn't fed. A host that fails leaves what follows for the
    /// next call; the log, Core's durable record, holds every input either way. A refusal stalls the feed at that input
    /// until the host takes it: it is kept ([`CoreHost::feed_stalled`]) and written to the standard error once, when it
    /// starts, so the replicas falling behind the log is seen (`T-033-02` makes it a signal).
    pub(crate) fn fed(&mut self) {
        let inputs = machine::inputs_of(self.log.borrow().entries());
        let mut released = Ok(());
        for order in std::mem::take(&mut self.released_unfed) {
            match self.feed.feed_order(&inputs, &order) {
                Ok(()) => {}
                Err(why) => {
                    released = Err(format!("the inputs of {order}, released: {why:?}"));
                    self.released_unfed.insert(order);
                }
            }
        }
        if let Err(why) = released {
            eprintln!("rutent-core-host: the state machine's host refused {why}");
        }
        let held = self.intake.restored_holds().clone();
        match self
            .feed
            .feed(&inputs, &|order: &str| held.contains_key(order))
        {
            Ok(()) => self.feed_stalled = None,
            Err(why) => {
                let why = format!("input {} of the log: {why:?}", self.feed.fed());
                if self.feed_stalled.as_deref() != Some(why.as_str()) {
                    eprintln!(
                        "rutent-core-host: the state machine's host refused {why}; its feed is stalled"
                    );
                }
                self.feed_stalled = Some(why);
            }
        }
    }

    /// The lines the host wrote as it started, besides its journal's: what an operator was told then (the key of the
    /// commitments to a destination's owner absent, unreadable or malformed, `REQ-ORD-24`).
    pub fn start_alerts(&self) -> &[String] {
        &self.start_alerts
    }

    /// Why the state machine's feed is stalled, if it is: the input the host refused, and its answer.
    pub fn feed_stalled(&self) -> Option<&str> {
        self.feed_stalled.as_deref()
    }

    /// How many checkpoints the store holds that the last tick didn't publish. The checkpointer hands each out again on
    /// every tick until it is published and acknowledged, so none is lost (`REQ-AUD-14`, at least once).
    pub fn checkpoints_pending(&self) -> usize {
        self.checkpoints_pending
    }

    /// The publication point, to read.
    pub fn publication(&self) -> &Publication {
        &self.publication
    }

    /// The checkpointer's key, which signs every checkpoint.
    pub fn checkpoints_key(&self) -> &rutent_contracts::provider_role::PublicKey {
        self.checkpoints.key()
    }

    /// The log's own key, which signs every party's receipt.
    pub fn receipts_key(&self) -> &rutent_contracts::provider_role::PublicKey {
        self.receipts.key()
    }

    /// Issues `check.reader` a receipt of the entry at `index` of the log, where policy allows the read and it covers
    /// that entry (`Issuer::issue`). A seam for `T-030-03`, whose transport answers a party's read with it; reached by
    /// tests alone in this row.
    ///
    /// # Errors
    ///
    /// As the issuer refuses it, or where the host has stopped.
    pub fn issue_receipt(
        &mut self,
        check: &rutent_contracts::core_internal::ReadCheck,
        index: usize,
    ) -> Result<ReceiptIssued, AppendFailure> {
        self.refuse_if_stopped()?;
        let issued = self.receipts.issue(check, index);
        self.watch_storage();
        issued
    }

    /// How far each store's copy is behind it (`T-033-02` makes it a signal).
    pub fn copies_behind(&self) -> Behind {
        let log = self.log.borrow();
        Behind {
            log: log.store().behind(),
            evidence: self.shelf.behind(),
            checkpoints: self.checkpoints.store().behind(),
        }
    }

    /// Why the host stopped, where it has: a store's write or sync failed, so nothing it answers after is trusted
    /// (R-FSYNC). The process holding it exits, and its supervisor starts it again, reading the disk back.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// Stops the host where a store set its mark.
    pub(crate) fn watch_storage(&mut self) {
        if self.stopped.is_none() && self.failed.iter().any(Failed::is_set) {
            let why = "a write or a sync of a store failed: the core host stops, and reopens from the disk (R-FSYNC)";
            eprintln!("rutent-core-host: {why}");
            self.stopped = Some(why.to_owned());
        }
    }

    fn refuse_if_stopped(&self) -> Result<(), AppendFailure> {
        match self.stopped {
            Some(_) => Err(AppendFailure::Unavailable),
            None => Ok(()),
        }
    }

    /// Whether a backup of the state machine is due at `now` (`T-030-06`): never for a stopped host.
    pub fn backup_due(&self, now: std::time::Instant) -> bool {
        self.stopped.is_none() && self.backups.due(now)
    }

    /// How long until the next backup is due, at `now`.
    pub fn backup_wait(&self, now: std::time::Instant) -> std::time::Duration {
        self.backups.wait(now)
    }

    /// Whether the cold store's sweep is due at `now` (`T-030-06` (5)).
    pub fn cold_sweep_due(&self, now: std::time::Instant) -> bool {
        self.stopped.is_none() && now >= self.cold_sweep.1
    }

    /// Moves the archive rows of ended orders to the state machine's cold store now, on the thread that holds Core:
    /// how many, a page at most. A sweep that fails is written to the standard error, and the next is due a period on.
    ///
    /// # Errors
    ///
    /// As the state machine's host fails.
    pub fn sweep_cold(&mut self) -> Result<u64, String> {
        let (period, next) = &mut self.cold_sweep;
        *next = std::time::Instant::now() + *period;
        let swept = self
            .feed
            .machine()
            .sweep_cold()
            .map_err(|e| format!("{e:?}"));
        match &swept {
            Ok(0) => {}
            Ok(dropped) => {
                eprintln!("rutent-core-host: {dropped} archive rows moved to the cold store");
            }
            Err(why) => eprintln!("rutent-core-host: the cold store's sweep stopped: {why}"),
        }
        swept
    }

    /// The clock the backups' late signal reads, for a thread of its own to watch ([`crate::backup::watch`]).
    pub fn backup_clock(&self) -> crate::backup::BackupClock {
        self.backups.clock().clone()
    }

    /// Takes a backup of the state machine now (`T-030-06`). It runs on the thread that holds Core, so nothing is fed
    /// while the host is halted; a backup that fails is written to the standard error, and the late signal comes once
    /// the window passes with none taken. One whose resume failed may leave the state machine halted, taking no
    /// submit: the host stops, and its process exits for its supervisor to start it again (the row review of #405,
    /// L3).
    ///
    /// # Errors
    ///
    /// As the backup fails.
    pub fn back_up(&mut self) -> Result<crate::backup::Taken, crate::backup::BackupFailed> {
        let taken = self.backups.take(self.feed.machine());
        if let Err(failed) = &taken {
            eprintln!("rutent-core-host: the state machine's backup failed: {failed}");
            if failed.halted && self.stopped.is_none() {
                self.stopped = Some(format!(
                    "the state machine may be left halted after a backup: {}",
                    failed.why
                ));
            }
        }
        taken
    }

    /// One tick of Core's schedule: each job due on Core's clock, Core's own body of it over the host's ports. The
    /// timer that calls it is `T-030-04`'s; nothing else in production calls Core's schedule. A stopped host runs
    /// nothing.
    pub fn tick(&mut self) -> rutent_core_orch::schedule::Round {
        self.watch_storage();
        if self.stopped.is_some() {
            return rutent_core_orch::schedule::Round::default();
        }
        let now = rutent_core_orch::snapshot::Clock::now(&self.clock)
            .floor()
            .0;
        let mut schedule = std::mem::take(&mut self.schedule);
        let round = schedule.tick(
            now,
            &mut rutent_core_orch::schedule::Jobs::new(&mut crate::ports::Due(self)),
        );
        self.schedule = schedule;
        self.fed();
        for one in &round.contradicted {
            let (order, segment) = (one.order.as_str(), one.segment.as_str());
            if self
                .contradicted
                .insert((order.to_owned(), segment.to_owned()))
            {
                eprintln!(
                    "rutent-core-host: signal: segment {segment} of order {order}: {}",
                    rutent_core_orch::segments::ALSO_FAILED
                );
            }
        }
        self.watch_storage();
        self.watch_reports();
        self.log_link_sources();
        round
    }

    /// Raises a signal for each cutover report the runner owes and hasn't made (`T-030-08`, [`crate::cutover`]),
    /// written to the standard error once, when raised.
    fn watch_reports(&mut self) {
        let Some(now) = rutent_core_orch::snapshot::Clock::now(&self.clock).timestamp() else {
            return;
        };
        let older = self.catalogue.older_versions();
        for missed in self.report_watch.check(&older, now.unix_nanos()) {
            eprintln!(
                "rutent-core-host: signal: cutover report missed: protocol version {} is in force until {}, and no \
                 report of the advertised versions came within a day of {} s past the epoch",
                missed.version,
                missed.cutover,
                missed.since / 1_000_000_000
            );
        }
    }

    /// The evidence store's own findings, taken when it was bound to the log (`T-022-04`): the outside checker can't
    /// read them, so the operator's review reads them here (`REQ-AUD-13`, `T-033-02`). Each is written as the receipt
    /// it names, and for an erasure with why.
    pub fn evidence_findings(&self) -> EvidenceFindings {
        EvidenceFindings {
            missing: self
                .bound
                .missing()
                .iter()
                .map(|r| format!("{r:?}"))
                .collect(),
            refused_erasures: self
                .bound
                .refused_erasures()
                .iter()
                .map(|(r, why)| format!("{r:?}: {}", why.0))
                .collect(),
            unsettled_erasures: self
                .bound
                .unsettled_erasures()
                .iter()
                .map(|(r, why)| format!("{r:?}: {}", why.0))
                .collect(),
        }
    }

    /// What the host's signals say now, with `timer`'s (`T-033-02`).
    pub fn metrics_snapshot(
        &self,
        timer: &crate::timer::Timer,
        now: std::time::Instant,
    ) -> crate::metrics::Snapshot {
        let clock = self.backups.clock();
        crate::metrics::Snapshot {
            tick_length: timer.last().map(|ticked| ticked.length),
            tick_bound: timer.late_after(),
            tick_late: timer.signals().late,
            ticks_failing: timer.signals().failing,
            backup_age: Some(clock.since_last(now)),
            backup_late: clock.late(now),
            behind: self.copies_behind(),
            checkpoints_unpublished: self.checkpoints_pending,
            // Known once a tick has tried to publish: before that nothing has been left waiting, and nothing said.
            checkpoint_lag: timer.last().map(|_| {
                self.checkpoints_unpublished_since
                    .map_or(std::time::Duration::ZERO, |since| {
                        now.saturating_duration_since(since)
                    })
            }),
            checkpoint_bound: self.checkpoints_every,
            providers_unbounded: self.providers_unbounded,
            test_profile: self.test_profile,
            cutover_reports_missed: self.report_watch.missed().len(),
            reader_recheck_attempts: self.reader_recheck_attempts.clone(),
            reader_signals: self.readers.reader_signals(),
            contradictory_answers: self.contradicted.len(),
            state_journal_records: self.state.as_ref().map(|state| state.records()),
            evidence_missing: self.bound.missing().len(),
            evidence_refused_erasures: self.bound.refused_erasures().len(),
            evidence_unsettled_erasures: self.bound.unsettled_erasures().len(),
            written_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
        }
    }

    /// Writes the metrics file, if the settings name a place for it. A write that fails is said once on the standard
    /// error and never stops the host: the file is a window onto the host, not part of it.
    pub fn publish_metrics(&mut self, timer: &crate::timer::Timer, now: std::time::Instant) {
        let Some(dir) = self.metrics_dir.clone() else {
            return;
        };
        match crate::metrics::write(&dir, &self.metrics_snapshot(timer, now)) {
            Ok(()) => self.metrics_failing = false,
            Err(why) if !self.metrics_failing => {
                self.metrics_failing = true;
                eprintln!("rutent-core-host: the metrics file in {dir:?} wasn't written: {why}");
            }
            Err(_) => {}
        }
    }

    /// The cutover runner's reports the core host waits for and hasn't had, for `T-033-02` to export (`T-030-08`).
    pub fn cutover_reports_missed(&self) -> Vec<crate::cutover::Missed> {
        self.report_watch.missed()
    }

    /// Writes the local address and port of each link Core opened to a reader host since the last time, as Core's
    /// adapter recorded them (`T-030-07` (2), L8): the reader host names the address each link from Core came from, so
    /// the two sides' records match where nothing in between rewrites it.
    pub(crate) fn log_link_sources(&self) {
        for source in self.readers.take_link_sources() {
            eprintln!("rutent-core-host: reader link from {source}");
        }
    }

    /// The deployment the host serves: its name and the operator's key.
    pub fn deployment(&self) -> &Deployment {
        &self.deployment
    }

    /// What opening the platform found: the providers whose releases wait for the operator's confirmation.
    pub fn platform_opened(&self) -> &Opened {
        &self.opened
    }

    /// How the platform stages an upgrade: the settings', never `Lifecycle::default()`.
    pub fn staging(&self) -> Option<rutent_prov::module::lifecycle::Staging> {
        self.platform.lifecycle().staging()
    }

    /// The log, to read.
    pub fn log(&self) -> std::cell::Ref<'_, CoreLog> {
        self.log.borrow()
    }

    /// Core's own sources, as policy's engine asks them (`T-020-55`).
    pub fn sources(&self) -> CoreSources {
        self.sources.clone()
    }

    /// Policy, as the other parts reach it.
    pub fn policy(&self) -> PolicySide {
        self.policy.clone()
    }

    /// Core's intake, to read: the orders Core started.
    pub fn intake(&self) -> &Intake {
        &self.intake
    }

    /// Core's segments, to read.
    pub fn segments(&self) -> &Segments {
        &self.segments
    }

    /// The operator's settings in force, as the log's decided changes set them (`T-020-49`).
    pub fn operator_settings(&self) -> &rutent_core_orch::settings::Settings {
        &self.settings
    }

    /// The router's bounds Core routes and quotes under: the deployment's own, with the operator's settings over them.
    pub fn bounds(&self) -> &PolicyBounds {
        &self.bounds
    }

    /// Core's catalogue, to read: its public nodes among the rest.
    pub fn catalogue(&self) -> &Catalogue {
        &self.catalogue
    }

    /// How many of the log's inputs the state machine was fed.
    pub fn inputs_fed(&self) -> usize {
        self.feed.fed()
    }

    /// The state machine, to read.
    pub fn state_machine(&mut self) -> &mut dyn machine::Machine {
        self.feed.machine()
    }

    /// A fresh identifier, as Core draws one: the source every part of Core is lent. Reached by tests alone in this
    /// row; Core's own questions draw from the same source.
    pub fn fresh_id(&mut self) -> Id {
        rutent_core_orch::rounds::Fresh::id(&mut self.fresh)
    }

    /// Keeps `statement`, as received, in the evidence store, and answers the salted commitment it is kept under
    /// (`calls::Evidence::keep`): the first half of Core taking a statement a caller hands it, which `T-030-03`'s
    /// transport carries. Nothing is stated in the log by it. A seam for `T-030-03`, reached by tests alone in this row.
    ///
    /// # Errors
    ///
    /// As the evidence store refuses it.
    pub fn keep_statement(&mut self, statement: &[u8]) -> Result<Digest, AppendFailure> {
        use rutent_contracts::core_internal::calls::Evidence as _;
        self.refuse_if_stopped()?;
        let kept = self.keeper.keep(statement);
        self.watch_storage();
        Ok(kept?.commitment)
    }

    /// Appends the stated entry of `statement`, a maker's signed statement in the contracts' envelope kept under
    /// `commitment`, as received now, claimed by `claimed_by` and unverified, through orchestration's general handle:
    /// the second half of Core taking a statement. A seam for `T-030-03`, reached by tests alone in this row: the
    /// entry is shaped here as Core's general handle takes a stated entry, and `T-030-03` replaces it with the path
    /// Core's commands take a statement by.
    ///
    /// # Errors
    ///
    /// As the log refuses it, or where `statement` isn't a statement in its envelope.
    pub fn state_kept(
        &mut self,
        statement: &[u8],
        commitment: &Digest,
        claimed_by: &Actor,
    ) -> Result<Receipt, AppendFailure> {
        let value: serde_json::Value =
            serde_json::from_slice(statement).map_err(|_| AppendFailure::Unavailable)?;
        let at = rutent_core_orch::snapshot::Clock::now(&self.clock)
            .timestamp()
            .ok_or(AppendFailure::Unavailable)?;
        let shape = value["shape"]
            .as_str()
            .and_then(|shape| rutent_prov::catalogue::statable_shape(shape.to_owned()))
            .ok_or(AppendFailure::Unavailable)?;
        let entry: GeneralEntry = serde_json::from_value(serde_json::json!({
            "kind": "stated",
            "attribution": {"signature": "unverified", "claimed_by": claimed_by},
            "what": {"statement": shape},
            "when": {"at": value["made_at"], "source": "party_stated"},
            "received_at": at,
            "outcome": {"status": "stated"},
            "signed_with": {"scheme": "ed25519", "key": value["signature"]["key"]},
            "commitment": commitment,
        }))
        .map_err(|_| AppendFailure::Unavailable)?;
        self.refuse_if_stopped()?;
        let appended = self.general.append(&entry);
        self.watch_storage();
        appended
    }
}
