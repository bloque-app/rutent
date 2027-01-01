//! The platform with simulated providers admitted to it: each one a pair of Wasm components, listed in the
//! catalogue and admitted like any module (`REQ-MOD-4`, `DEC-23`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant as StdInstant};

use rutent_conformance::role::{
    BankCredit, Received, RoleHarness, RoleProvider, SuiteContext, placeholder_signature,
};
use rutent_conformance::signing::{Signing, public_key, real, sign_statement};
use rutent_conformance::sim::{
    BEGIN, BOOK, CHAIN, CREDENTIAL, DEPLOYMENT_KEY, PROTOCOL_KEY, SETTLE, Spec, Standin,
    chain_host, rail_host,
};
use rutent_contracts::module_interface::{
    AdmissionArtefact, BinaryFormat, BinaryPart, Declaration, Digest, DigestAlgorithm, DigestValue,
    Parts, RELEASE_ASSERTION_SHAPE, ReleaseAssertion,
};
use rutent_contracts::provider_role::{
    Advertisement, ArrivalAnswer, ArrivalNotice, ArrivalQuestion, KeyPurpose, Operation,
    ResultBody, Signature, SignatureScheme, Statement,
};
use rutent_evidence::{Finality, NetworkRules, ReorgRule};
use rutent_prov::catalogue::{
    Bond, Catalogue, Category, Grant, GrantTerms, Instant, ReversalCapacity, tuples_of,
};
use rutent_prov::module::platform::{OperationClock, Platform};
use rutent_prov::module::record::{FileRecord, Record};
use rutent_prov::module::types::{Admitted, Envelope, Handled};
use rutent_prov::module::wire::sha256;
use serde_json::json;

use super::disk;
use super::world::SimWorld;

/// Every kind of operation a module may be handed: a simulated provider refuses what is outside its role itself,
/// as the role asks. A hold request among them (`T-020-56`): only a reserve whose declaration says it answers them holds
/// the quote asked, and Core asks no other; and the question of a private node's record (`T-020-58`): only a provider
/// that serves in the node answers it.
pub const KINDS: [&str; 12] = [
    "withdrawal",
    "deposit",
    "transfer",
    "conversion",
    "balance_verification",
    "judgement",
    "reversal",
    "reversal_confirmation",
    "status_query",
    "hold",
    "inner_segments_query",
    "hand_on_start",
];

/// The clock the admissions are judged at: 2026-11-07T00:00:00Z.
const ADMITTED_AT: Instant = Instant(1_794_009_600);

/// A stand-in as a provider the role suite can run, in process.
pub struct InProcess(pub Box<dyn Standin>);

impl RoleProvider for InProcess {
    fn advertisement(&self) -> Received<Advertisement> {
        self.0.advertisement()
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Received<ResultBody> {
        self.0.handle(operation)
    }

    fn state(&self) -> String {
        self.0.state()
    }

    fn status(&mut self, transaction: &str) -> Option<Received<ResultBody>> {
        self.0.status(transaction)
    }

    fn arrival(
        &mut self,
        question: &Statement<ArrivalQuestion>,
    ) -> Option<Received<ArrivalAnswer>> {
        self.0.arrival(question)
    }

    fn arrival_notice(&mut self, reference: &str) -> Option<Received<ArrivalNotice>> {
        self.0.arrival_notice(reference)
    }
}

impl RoleHarness for InProcess {
    fn credit_arrival(&mut self, credit: &BankCredit) -> bool {
        self.0.credit_arrival(credit)
    }

    fn force_outcome_unknown(&mut self) -> bool {
        self.0.force_outcome_unknown()
    }

    fn force_outcome_unknown_then_failure(&mut self) -> bool {
        self.0.force_outcome_unknown_then_failure()
    }

    fn force_failure(&mut self) -> bool {
        self.0.force_failure()
    }

    fn credit_reversal(&mut self, segment: &str, node: &str, asset: &str, amount: &str) -> bool {
        self.0.credit_reversal(segment, node, asset, amount)
    }
}

/// A simulated provider admitted to a platform.
#[derive(Debug, Clone)]
pub struct Installed {
    /// Its identity.
    pub spec: Spec,
    /// Its advertisement, signed for real: the one the catalogue holds.
    pub advertisement: Received<Advertisement>,
    /// Its declaration, the one its release asserts.
    pub declaration: Declaration,
    /// Its release as accepted, which Core records for a verifier (`T-024-12`): a judgement's origin names the
    /// release of its maker.
    pub released: Option<AdmissionArtefact>,
}

/// The operations a plain wallet handles: a reversal's confirmation among them, which a route handed on from its node
/// asks of it as the route's origin reserve (`T-020-57`).
pub const WALLET_HANDLES: [&str; 5] = [
    "deposit",
    "withdrawal",
    "balance_verification",
    "holding_balance",
    "reversal_confirmation",
];

/// The outside operation a plain wallet's sandboxed part asks its outside part for the reading of one credit, which
/// the deployment keeps among the provider's own state under `reading/{segment}`
/// ([`rutent_core_orch::reversal::READING_PREFIX`]), as the guest names it
/// (`components/prov/guests/plain-wallet/src/wallet.rs`, `T-020-57`, `T-020-60` (6)).
pub const WALLET_CREDIT: &str = "wallet.credit";

/// The plain wallet of a public node, admitted to the platform on the operator's own signed release (`T-024-17`).
#[derive(Debug, Clone)]
pub struct InstalledWallet {
    /// Its provider identifier: the module the operator publishes.
    pub provider: String,
    /// The release's version.
    pub version: String,
    /// The release's declaration: no outside operation, and the statements key its answers are signed with.
    pub declaration: Declaration,
}

impl InstalledWallet {
    /// The statements key the wallet's answers are signed with, which its release declares.
    pub fn statement_key(&self) -> rutent_contracts::provider_role::PublicKey {
        self.declaration.outside.statement_key.clone()
    }
}

/// The simulated public networks a provider's tuples are on (`Spec::networks`).
pub(crate) fn networks_of(spec: &Spec) -> Vec<String> {
    spec.networks()
}

/// The simulated public networks a provider's tuples need a started reader for: the networks its movements land on
/// ([`networks_of`]) and each public node its tuples are at, which is read at the network of its own name (`REQ-CAT-22`,
/// one rule for an inner and an outer end).
pub(crate) fn listed_of(spec: &Spec) -> Vec<String> {
    let mut networks = networks_of(spec);
    for node in spec.public_nodes() {
        if !networks.contains(&node) {
            networks.push(node);
        }
    }
    networks
}

/// The clock every scenario platform's operations run on (`T-013-08`): it stands still, so that whether a quote's or
/// an operation's call is answered never depends on how long a loaded machine took to start the simulated
/// providers. Only a scenario that scripts a silent or late provider, which is about a deadline passing, has its
/// clock follow the operating system's time, from the moment it queues that behaviour and without a jump.
#[derive(Debug)]
struct ScenarioClock {
    wall_time: Arc<AtomicBool>,
    /// The time the clock has reached, and when it began to follow real time, if it has.
    state: Mutex<(StdInstant, Option<StdInstant>)>,
}

impl ScenarioClock {
    fn new(wall_time: Arc<AtomicBool>) -> Self {
        Self {
            wall_time,
            state: Mutex::new((StdInstant::now(), None)),
        }
    }

    fn following(&self) -> bool {
        self.wall_time.load(Ordering::SeqCst)
    }
}

impl OperationClock for ScenarioClock {
    fn now(&self) -> StdInstant {
        let Ok(mut state) = self.state.lock() else {
            return StdInstant::now();
        };
        if state.1.is_none() && self.following() {
            state.1 = Some(StdInstant::now());
        }
        state.0 + state.1.map_or(Duration::ZERO, |since| since.elapsed())
    }

    fn follows_wall_time(&self) -> bool {
        false
    }

    fn wall_due(&self, due: StdInstant) -> StdInstant {
        let wait = if self.following() {
            due.saturating_duration_since(self.now())
        } else {
            Duration::from_secs(60)
        };
        StdInstant::now() + wait
    }
}

/// The platform's record, on a file of its own (`T-013-10`, `T-024-21`), which a restart opens the platform on again
/// ([`Fleet::restart_platform`]); it can be broken, as a disk that fills, so the platform ends with nothing of its closing
/// written (`T-020-66`).
struct FleetRecord {
    inner: FileRecord,
    broken: Arc<AtomicBool>,
}

impl Record for FleetRecord {
    fn load(&mut self) -> std::io::Result<Vec<String>> {
        self.inner.load()
    }

    fn append(&mut self, line: &str) -> std::io::Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("the record is broken"));
        }
        self.inner.append(line)
    }

    fn replace(&mut self, lines: &[String]) -> std::io::Result<()> {
        self.inner.replace(lines)
    }
}

/// A platform over a [`SimWorld`], with the catalogue that vouches for its releases.
pub struct Fleet {
    /// The platform. Its world is the simulation's: [`SimWorld`].
    pub platform: Platform<SimWorld>,
    /// The file its record is kept on, which a restart opens it on again.
    record: RecordFile,
    /// Whether the record the platform runs on is broken ([`Fleet::with_record_broken`]).
    broken: Arc<AtomicBool>,
    /// Every release asserted to the platform, in order, as received with its binaries: what a restarted platform is
    /// handed again, as a deployment's start does.
    admissions: Vec<(Vec<u8>, Parts<Vec<u8>>)>,
    /// The operation deadline and the scenario clock's switch the platform runs under.
    deadline: Duration,
    wall_time: Arc<AtomicBool>,
    /// The staging policy, the deployment's setting, set again on a restarted platform.
    staging: Option<rutent_prov::module::lifecycle::Staging>,
    catalogue: Catalogue,
    listed: BTreeSet<String>,
    context: SuiteContext,
    installed: BTreeMap<String, Installed>,
    /// The placeholder-key seeds in use, each with the provider that holds it.
    seeds: BTreeMap<u8, String>,
}

/// What the platform's record file held at each point of a restart ([`Fleet::restart_platform_carrying`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordCarried {
    /// What the platform that stopped left, once it was gone.
    pub closed: Vec<u8>,
    /// What the platform opened on: `closed`, or the record carried in its place.
    pub opened: Vec<u8>,
    /// What the record held once the platform had opened on it.
    pub after_opening: Vec<u8>,
    /// What the record held once the deployment's releases were handed to the platform again.
    pub after_admissions: Vec<u8>,
}

/// The file the platform's record is kept in, in a directory of its own, removed with the fleet (`T-024-21`).
struct RecordFile {
    dir: std::path::PathBuf,
}

impl RecordFile {
    /// A new, empty record in a fresh directory.
    fn create() -> (Self, FileRecord) {
        use std::sync::atomic::AtomicU64;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rutent-scenarios-record-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory for the platform's record");
        let file = RecordFile { dir };
        let record = FileRecord::create(file.path()).expect("the platform's record is created");
        (file, record)
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.join("record")
    }

    /// The record opened again. Its lock is `flock`'s, shared by every copy of the descriptor: a module process forked
    /// while the last platform held it keeps a copy until its `exec`, so the lock comes free a moment after that
    /// platform drops, not at it. Asked again on `WouldBlock`, a bounded number of times, as `record.rs`'s own test
    /// does (`T-013-10`, 9462a3a8); a lock that stays held still fails.
    fn open(&self) -> FileRecord {
        let path = self.path();
        let mut opened = FileRecord::open(&path);
        for _ in 0..250 {
            match &opened {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                    opened = FileRecord::open(&path);
                }
                _ => break,
            }
        }
        opened.unwrap_or_else(|e| panic!("the platform's record opens again: {e}"))
    }
}

impl Drop for RecordFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fleet {
    /// A platform with no provider, whose upgrades take effect at once and whose operations have the deadline
    /// `deadline`.
    pub fn new(deadline: std::time::Duration) -> Self {
        Self::with_context(deadline, SuiteContext::default())
    }

    /// [`Fleet::new`], in `context`: the assembly's, whose deployment names the operator's real key, so the log
    /// verifies Core's questions by it (`T-024-02`).
    pub fn with_context(deadline: std::time::Duration, context: SuiteContext) -> Self {
        let mut catalogue = Catalogue::new();
        catalogue.set_context(context.deployment.clone(), &context.protocol_version);
        let wall_time = Arc::new(AtomicBool::new(false));
        let mut world = SimWorld::new();
        world.wall_time = Some(wall_time.clone());
        // On a record of its own, on a file, which a restarted platform opens again (`T-024-21`).
        let (record, file) = RecordFile::create();
        let broken = Arc::new(AtomicBool::new(false));
        let platform = Self::opened(
            &context,
            world,
            FleetRecord {
                inner: file,
                broken: broken.clone(),
            },
            deadline,
            &wall_time,
            None,
        );
        Self {
            platform,
            record,
            broken,
            admissions: Vec::new(),
            deadline,
            wall_time,
            staging: None,
            catalogue,
            listed: BTreeSet::new(),
            context,
            installed: BTreeMap::new(),
            seeds: BTreeMap::new(),
        }
    }

    /// A platform over `world`, opened on `record`, set as every scenario's is.
    fn opened(
        context: &SuiteContext,
        world: SimWorld,
        record: FleetRecord,
        deadline: Duration,
        wall_time: &Arc<AtomicBool>,
        staging: Option<rutent_prov::module::lifecycle::Staging>,
    ) -> Platform<SimWorld> {
        let mut platform = Platform::open(
            disk::paths(),
            world,
            Envelope {
                deployment: context.deployment.clone(),
                protocol_version: context.protocol_version.clone(),
            },
            Box::new(record),
        )
        .expect("a platform");
        platform.set_staging(staging);
        // Starting a simulated provider is the machine's work, which a stepped clock can't move: on a loaded machine
        // it can pass the 10 s a production start is given, and no scenario is about start-up time.
        platform.set_start_deadline(std::time::Duration::from_secs(120));
        platform.set_operation_clock(Arc::new(ScenarioClock::new(wall_time.clone())));
        platform.set_deadline(deadline);
        platform.set_output_limit(1 << 20);
        platform
    }

    /// Sets the deployment's staging policy (ADR-0014), which a restarted platform is set to again.
    pub fn set_staging(&mut self, staging: Option<rutent_prov::module::lifecycle::Staging>) {
        self.staging = staging;
        self.platform.set_staging(staging);
    }

    /// The platform stops and opens again on its record, as a restart of its host does (`T-020-66`, `T-024-21`;
    /// `NFR-6`, `INV-8`): its process gone, and every value it held in memory with it, its modules' processes and what
    /// each held in its instance among them (a plain wallet's record of its account). Unclean where `unclean`, as a
    /// crash: its record breaks first so nothing of its closing is written, and the providers it held releases of wait
    /// for the operator's confirmation (`Platform::confirm`, `T-013-11`). What survives is what a platform keeps beyond
    /// its memory: its carried-out record, on its file, opened again (`FleetRecord`, with a bounded retry on the lock),
    /// and the releases the deployment admitted, each handed to it again in order, as a deployment's start does: a
    /// release its record holds is put back as it stood, and a waiting one, which no record holds, waits again. The
    /// world it reached, the providers' books, rails, networks and the keys the deployment keeps, stays, and so does
    /// the catalogue its admissions are judged against, the deployment's; so do its settings, staging among them.
    ///
    /// # Panics
    ///
    /// If the record can't be opened again or the platform refuses it.
    pub fn restart_platform(&mut self, unclean: bool) {
        self.restart_platform_with(unclean, None);
    }

    /// The platform stops, closing whole as a clean restart's does, and opens again on its record, as
    /// [`Fleet::restart_platform`] does it: with `carried`, the record is first replaced, byte for byte, by `carried`,
    /// a record another process's platform left when it closed. What the record file held at each point.
    ///
    /// Test support, for carrying a platform's record from one revision's run to another's (`conformance/carry/`).
    ///
    /// # Panics
    ///
    /// As [`Fleet::restart_platform`], and if the record file can't be read or written.
    pub fn restart_platform_carrying(&mut self, carried: Option<&[u8]>) -> RecordCarried {
        self.restart_platform_with(false, carried)
    }

    /// Each release assertion handed to the platform, as it was received, in the order they were handed over.
    pub fn assertions_received(&self) -> Vec<&[u8]> {
        self.admissions
            .iter()
            .map(|(received, _)| received.as_slice())
            .collect()
    }

    /// What the platform's record file holds now, as the running platform has written it.
    ///
    /// # Panics
    ///
    /// If the record file can't be read.
    pub fn record_now(&self) -> Vec<u8> {
        std::fs::read(self.record.path())
            .unwrap_or_else(|e| panic!("the platform's record reads: {e}"))
    }

    fn restart_platform_with(&mut self, unclean: bool, carried: Option<&[u8]>) -> RecordCarried {
        let read = |path: &std::path::Path| {
            std::fs::read(path).unwrap_or_else(|e| panic!("the platform's record reads: {e}"))
        };
        let world = std::mem::take(&mut self.platform.world);
        if unclean {
            self.broken.store(true, Ordering::SeqCst);
        }
        // The old platform goes first, its processes with it, its close refused by its broken record where unclean: its
        // record's lock is free only once it is gone.
        drop(std::mem::replace(
            &mut self.platform,
            Platform::new(
                disk::paths(),
                SimWorld::new(),
                Envelope {
                    deployment: self.context.deployment.clone(),
                    protocol_version: self.context.protocol_version.clone(),
                },
            )
            .expect("a placeholder platform"),
        ));
        let closed = read(&self.record.path());
        if let Some(carried) = carried {
            std::fs::write(self.record.path(), carried)
                .unwrap_or_else(|e| panic!("the platform's record is replaced: {e}"));
        }
        let opened = read(&self.record.path());
        self.broken = Arc::new(AtomicBool::new(false));
        self.platform = Self::opened(
            &self.context,
            world,
            FleetRecord {
                inner: self.record.open(),
                broken: self.broken.clone(),
            },
            self.deadline,
            &self.wall_time,
            self.staging,
        );
        let after_opening = read(&self.record.path());
        for (received, binaries) in self.admissions.clone() {
            let _ = self
                .platform
                .admit(&received, &binaries, &mut self.catalogue, ADMITTED_AT);
        }
        RecordCarried {
            closed,
            opened,
            after_opening,
            after_admissions: read(&self.record.path()),
        }
    }

    /// The platform's record breaks in place, as a disk that fills, and the platform then takes `decide`: a
    /// restrictive decision it takes now is taken in memory and answered `TakenUnrecorded`, and the platform can end
    /// only unclean (`T-020-66`). The record stays broken until [`Fleet::restart_platform`].
    pub fn with_record_broken<R>(
        &mut self,
        decide: impl FnOnce(&mut Platform<SimWorld>) -> R,
    ) -> R {
        self.broken.store(true, Ordering::SeqCst);
        decide(&mut self.platform)
    }

    /// The context every statement is in.
    pub fn context(&self) -> &SuiteContext {
        &self.context
    }

    /// The simulated world.
    pub fn world(&mut self) -> &mut SimWorld {
        &mut self.platform.world
    }

    /// The provider installed under `provider`.
    pub fn provider(&self, provider: &str) -> Option<&Installed> {
        self.installed.get(provider)
    }

    /// What lists each network a provider installed here has its tuples on (`networks_of`), once each, by name: the
    /// `list_public_network` the operator decides for it, naming its reader service (`T-024-25`, `DEC-28`,
    /// [`super::readers::listing_of`]).
    pub fn public_networks(&self) -> Vec<rutent_contracts::core_internal::PublicNetwork> {
        let networks: BTreeSet<String> = self
            .installed
            .values()
            .flat_map(|one| listed_of(&one.spec))
            .collect();
        networks
            .iter()
            .map(|network| super::readers::listing_of(network))
            .collect()
    }

    /// The installed provider `provider`'s advertisement made again at `made_at`, its statements key replaced by one no
    /// installed provider holds, and signed with its own advertising key: the provider retiring the key it signed its
    /// earlier statements with. With it, the provider it was installed as. Nothing is listed or held here; the world
    /// still signs the provider's answers with its old key.
    ///
    /// # Panics
    ///
    /// If `provider` isn't installed, or every placeholder seed is in use.
    pub fn advertisement_with_another_statements_key(
        &self,
        provider: &str,
        made_at: &str,
    ) -> (Vec<u8>, Spec) {
        self.advertisement_with_statements_key(provider, made_at, 0)
    }

    /// The `nth` seed no provider holds.
    fn free_seed(&self, nth: usize) -> u8 {
        (0..64u8)
            .filter(|seed| !self.seeds.contains_key(seed))
            .nth(nth)
            .expect("a placeholder seed no provider holds")
    }

    /// The private half of the `nth` other statements key a provider may list
    /// ([`Fleet::advertisement_with_statements_key`]).
    pub fn other_statements_key(&self, nth: usize) -> ed25519_dalek::SigningKey {
        rutent_conformance::signing::real(
            rutent_conformance::role::placeholder_key(self.free_seed(nth)).as_str(),
        )
    }

    /// [`Fleet::advertisement_with_another_statements_key`], listing the `nth` of the other keys.
    pub fn advertisement_with_statements_key(
        &self,
        provider: &str,
        made_at: &str,
        nth: usize,
    ) -> (Vec<u8>, Spec) {
        let installed = self
            .installed
            .get(provider)
            .unwrap_or_else(|| panic!("{provider} is installed"));
        let seed = self.free_seed(nth);
        let mut statement = InProcess(installed.spec.make(&self.context))
            .advertisement()
            .into_statement();
        statement.made_at = made_at.to_owned();
        let mut replaced = false;
        for key in &mut statement.statement.keys {
            if key.purpose == KeyPurpose::Statements {
                key.public_key = rutent_conformance::role::placeholder_key(seed);
                replaced = true;
            }
        }
        assert!(replaced, "{provider} lists a statements key");
        let bytes = serde_json::to_vec(&statement).expect("an advertisement serialises");
        (
            rutent_conformance::signing::signed(&bytes),
            installed.spec.clone(),
        )
    }

    /// Takes an advertisement into the catalogue, as the operator does: a grant for what it offers, its advertising
    /// key trusted for advertising, and the advertisement joined. False if the catalogue refuses any step.
    pub fn list(&mut self, advertisement: &Received<Advertisement>) -> bool {
        let statement = advertisement.statement();
        let ad = &statement.statement;
        if !self.listed.insert(ad.provider.clone()) {
            return false;
        }
        let categories: Vec<Category> = [
            (ad.offers.reserve.is_some(), Category::Reserve),
            (ad.offers.exchange.is_some(), Category::Exchange),
            (ad.offers.ramp.is_some(), Category::Ramp),
            (ad.offers.verifier.is_some(), Category::Verifier),
        ]
        .into_iter()
        .filter_map(|(offered, category)| offered.then_some(category))
        .collect();
        let id = format!("grant-{}", ad.provider);
        let capacity = ReversalCapacity::check(
            Bond {
                asset: "USDC".into(),
                amount: 1_000,
                held_by: "escrow-co".into(),
            },
            500,
            "ops-lead",
            Instant(1_000),
        );
        let granted = capacity.ok().and_then(|reversal_capacity| {
            Grant::new(GrantTerms {
                id: id.clone(),
                provider: ad.provider.clone(),
                party: format!("{} Ltd", ad.publisher),
                granted_by: "operator-admin".into(),
                granted_at: Instant(1_000),
                expires_at: Instant(5_000_000_000),
                categories,
                tuples: tuples_of(ad),
                reversal_capacity,
            })
            .ok()
        });
        granted.is_some_and(|grant| {
            self.catalogue.grant(grant).is_ok()
                && self
                    .catalogue
                    .trust_advertising_key(&id, statement.signature.key.clone())
                    .is_ok()
                && self
                    .catalogue
                    .join(advertisement.bytes(), ADMITTED_AT)
                    .is_ok()
        })
    }

    /// Admits the simulated provider `spec` names, as any module is: its advertisement listed, its two components
    /// asserted in a release the provider signs, admitted, and given its fresh acceptance. Its rail and the public
    /// networks its tuples are on are served first.
    ///
    /// # Panics
    ///
    /// If the provider's placeholder keys are another installed provider's: two providers can't share a key
    /// (`Spec::seed`). Rename one.
    pub fn install(&mut self, spec: Spec) -> Installed {
        for seed in [spec.seed() % 64, (spec.seed() + 30) % 64] {
            if let Some(other) = self.seeds.insert(seed, spec.provider.clone()) {
                assert_eq!(
                    other, spec.provider,
                    "{} and {other} have the same placeholder keys (seed {seed}): rename one",
                    spec.provider
                );
            }
        }
        let twin = Signing(InProcess(spec.make(&self.context)));
        let placeholders = InProcess(spec.make(&self.context))
            .advertisement()
            .into_statement()
            .statement;
        let advertisement = twin.advertisement();
        let ad = advertisement.statement().statement.clone();
        let key_of = |keys: &[rutent_contracts::provider_role::SigningKey], purpose| {
            keys.iter()
                .find(|k| k.purpose == purpose)
                .expect("a key")
                .public_key
                .clone()
        };
        let statements = key_of(&ad.keys, KeyPurpose::Statements);
        // The world holds the private half of the statements key the declaration names, which the stand-in's
        // placeholder stands for; the platform resolves it to sign the module's results.
        self.platform.world.hold_statement_key(
            &spec.provider,
            &real(key_of(&placeholders.keys, KeyPurpose::Statements).as_str()),
        );
        self.platform.world.serve_rail(&spec.provider);
        self.platform.world.seed_state(
            &spec.provider,
            DEPLOYMENT_KEY,
            &serde_json::to_string(&self.context.deployment).expect("a deployment is JSON"),
        );
        // The holder's register names its session, the suite's: the world names sessions, so a reserve answers in no
        // other, as the role suite's probe of another session expects (`T-030-16`, the engineer's ruling item 11: only
        // where the world names none does a reserve take a withdrawal's own session).
        if spec.role == rutent_conformance::sim::Role::Reserve {
            self.platform.world.seed_state(
                &spec.provider,
                rutent_conformance::sim::SESSIONS_KEY,
                &serde_json::to_string(&[&self.context.session]).expect("sessions are JSON"),
            );
        }
        // A holdout fleet's providers sign under the version it speaks, and take the versions it names as older.
        if self.context.protocol_version != rutent_contracts::provider_role::VERSION {
            self.platform.world.seed_state(
                &spec.provider,
                PROTOCOL_KEY,
                &serde_json::to_string(&(
                    &self.context.protocol_version,
                    &self.context.older_versions,
                ))
                .expect("versions are JSON"),
            );
        }
        if let Some(opening) = spec.opening {
            self.platform.world.seed_state(
                &spec.provider,
                rutent_conformance::sim::OPENING_KEY,
                &opening.to_string(),
            );
        }
        let networks = networks_of(&spec);
        for network in &listed_of(&spec) {
            if self.platform.world.network(network).is_none() {
                let rules = if network == "polygon" || network == "bsc" {
                    NetworkRules {
                        finality: Finality::Confirmations(2),
                        reorg: ReorgRule::DepthBound(2),
                    }
                } else {
                    NetworkRules {
                        finality: Finality::Instant,
                        reorg: ReorgRule::Never,
                    }
                };
                self.platform.world.serve_network(network, rules);
            }
        }
        let declaration = declaration(&spec, "1.0.0", statements.as_str(), &networks);
        let guests = disk::guests();
        let role = format!("{:?}", spec.role).to_lowercase();
        let binaries = Parts {
            sandboxed: std::fs::read(guests.join(format!("sim-{role}-sandboxed.wasm")))
                .expect("the simulated provider's sandboxed part"),
            outside: std::fs::read(guests.join("sim-outside.wasm"))
                .expect("the simulated providers' outside part"),
        };
        assert!(
            self.list(&advertisement),
            "{}: the catalogue wouldn't take the advertisement",
            spec.provider
        );
        let advertising = key_of(&placeholders.keys, KeyPurpose::Advertising);
        let admitted = self.admit(
            &assertion_in(
                &self.context,
                &declaration,
                &binaries,
                &real(advertising.as_str()),
            ),
            &binaries,
        );
        let Admitted::Artefact(artefact) = admitted else {
            panic!(
                "{}: admission refused the release: {admitted:?}",
                spec.provider
            );
        };
        assert!(
            artefact.acceptance.accepted.is_none(),
            "{}: a first release waits for its acceptance",
            spec.provider
        );
        let released = self.accept(&spec.provider, &artefact);
        let installed = Installed {
            spec: spec.clone(),
            advertisement,
            declaration,
            released,
        };
        self.installed.insert(spec.provider, installed.clone());
        installed
    }

    /// Admits the plain wallet `provider` as a module the operator publishes: recorded as such in the platform's
    /// catalogue, its two components asserted in a release the operator signs with its own key, admitted, and given
    /// its first release's fresh acceptance, so it runs. The world holds the private half of its statements key, as
    /// it does a simulated provider's, for the platform to sign its answers.
    ///
    /// # Panics
    ///
    /// If the wallet is built nowhere, or the platform refuses its release.
    pub fn install_wallet(&mut self, provider: &str) -> InstalledWallet {
        let version = "1.0.0".to_owned();
        let statements = rutent_conformance::signing::statements_key(provider);
        let operator = crate::kit::RealKey::assembly().0;
        self.catalogue
            .publish_operator_module(provider)
            .expect("the operator publishes the wallet");
        self.platform
            .world
            .hold_statement_key(provider, &statements);
        let mut value = json!({
            "provider": provider,
            "version": version,
            "interface": rutent_contracts::module_interface::VERSION,
            "sandboxed": { "handles": WALLET_HANDLES },
            "outside": {
                "operations": [{ "name": WALLET_CREDIT, "destinations": [], "secrets": [] }],
                "destinations": [],
                "secrets": [],
                "calls": [],
                "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
                "statement_key": public_key(&statements),
            },
        });
        value["outside"]["statement_key"] = public_key(&statements).as_str().into();
        let declaration: Declaration =
            serde_json::from_value(value).expect("a valid wallet declaration");
        let guests = disk::wallet_guests();
        let binaries = Parts {
            sandboxed: std::fs::read(guests.join("plain-wallet-sandboxed.wasm"))
                .expect("the wallet's sandboxed part"),
            outside: std::fs::read(guests.join("plain-wallet-outside.wasm"))
                .expect("the wallet's outside part"),
        };
        let mut assertion = assertion_in(&self.context, &declaration, &binaries, &operator);
        // The operator's release is made by the operator, not by the module.
        assertion.maker.clone_from(&self.context.operator);
        let assertion = sign_statement(&assertion, &operator);
        let admitted = self.admit(&assertion, &binaries);
        let Admitted::Artefact(artefact) = admitted else {
            panic!("{provider}: admission refused the wallet's release: {admitted:?}");
        };
        // It waits for the operator's acceptance, which is Core's decided accept (`T-020-61`): the platform runs it
        // only once Core accepted it.
        assert!(
            artefact.acceptance.accepted.is_none() && self.platform.pending(provider).is_some(),
            "{provider}: the wallet's release waits for its acceptance"
        );
        InstalledWallet {
            provider: provider.to_owned(),
            version,
            declaration,
        }
    }

    /// The node's network records the movement that brings a reversed segment's value back into the holding account
    /// `holder`, of `amount` of `asset`, tied to the reversal's own transaction `segment`, the one its failed provider was
    /// asked to reverse under (`T-020-60` (6)): the
    /// failed provider's reversal, as the network itself records it, which nothing of Core's writes. Core reads it only
    /// through the node's reader, and hands the account its reading to confirm on. Why the network refused it, where
    /// it did.
    pub fn return_on_network(
        &mut self,
        network: &str,
        segment: &str,
        holder: &str,
        asset: &str,
        amount: &str,
    ) -> Option<rutent_evidence::RecordRefused> {
        self.platform
            .world
            .record_movement(&rutent_conformance::sim::Movement {
                network: network.to_owned(),
                // Under the reversal's own transaction, as the failed provider's result names it (`T-031-09`).
                id: rutent_conformance::sim::movement_id(segment, 0),
                destination: holder.to_owned(),
                asset: asset.to_owned(),
                amount: amount.to_owned(),
            })
    }

    /// The providers whose releases the platform holds until the operator confirms them, each with the versions it
    /// holds them at, in the order their releases were first admitted (`T-013-11`, `T-024-21`): after a restart whose
    /// record didn't end whole, every one with a release in force.
    pub fn held(&self) -> Vec<(String, BTreeSet<String>)> {
        let mut seen = BTreeSet::new();
        self.admissions
            .iter()
            .filter_map(|(received, _)| {
                let assertion: serde_json::Value = serde_json::from_slice(received).ok()?;
                let provider = assertion["statement"]["declaration"]["provider"]
                    .as_str()?
                    .to_owned();
                if !seen.insert(provider.clone()) {
                    return None;
                }
                let versions = self.platform.awaiting_confirmation(&provider)?;
                Some((provider, versions))
            })
            .collect()
    }

    /// Admits one release.
    pub fn admit(
        &mut self,
        assertion: &Statement<ReleaseAssertion>,
        binaries: &Parts<Vec<u8>>,
    ) -> Admitted {
        let received = serde_json::to_vec(assertion).expect("an assertion is JSON");
        self.admissions.push((received.clone(), binaries.clone()));
        self.platform
            .admit(&received, binaries, &mut self.catalogue, ADMITTED_AT)
    }

    /// Gives a waiting release its fresh acceptance.
    pub fn accept(
        &mut self,
        provider: &str,
        artefact: &AdmissionArtefact,
    ) -> Option<AdmissionArtefact> {
        self.platform.accept(
            provider,
            &artefact.assertion_digest,
            "test-reviewer",
            &self.catalogue,
            ADMITTED_AT,
        )
    }

    /// That Core has done with the late answer to `transaction`: kept, or refused for good. The platform hands it over no
    /// more ([`Platform::late_kept`]).
    pub fn late_kept(&mut self, transaction: &str) {
        let _ = self.platform.late_kept(transaction);
    }

    /// The platform's releases as Core's decided lifecycle actions reach them (`T-020-49`): the platform, with the
    /// catalogue it judges a waiting release's assertion by again when it is accepted.
    pub fn releases(&mut self) -> rutent_core_orch::segments::lifecycle::Judged<'_, SimWorld> {
        rutent_core_orch::segments::lifecycle::Judged {
            platform: &mut self.platform,
            judge: &self.catalogue,
        }
    }

    /// The late answers the production platform holds for the operations named by `transactions` (`T-024-23`, `AC-5`,
    /// `T-020-63`): [`Platform::late_answers`], each handed over again every time it is asked until Core says it kept it
    /// ([`Fleet::late_kept`]). Nothing here holds one: a simulated provider's late answer is the platform's own, the
    /// provider's repeat of an operation the platform handed over and got no answer to.
    pub fn late_answers(
        &mut self,
        transactions: &BTreeSet<String>,
    ) -> Vec<(String, String, Vec<u8>)> {
        self.platform.late_answers(transactions)
    }

    /// Hands one operation to `provider`'s module.
    pub fn handle(&mut self, provider: &str, operation: &Statement<Operation>) -> Handled {
        self.platform.handle(provider, operation)
    }

    /// Admits a release of the installed provider `provider`, signed with its advertising key, as `release` says
    /// (`T-024-07`): its parts are the provider's own, as installed, so a release that changes nothing but its
    /// version is the same module; a widening one declares a destination more; a corrupt one carries a sandboxed part
    /// that is no component, which the platform's compiler refuses. A release that needs a fresh acceptance waits for
    /// it ([`Fleet::accept`]); one that doesn't is accepted automatically.
    ///
    /// # Panics
    ///
    /// If `provider` isn't installed, or its guests are missing.
    pub fn release(&mut self, provider: &str, release: &Release) -> Admitted {
        let installed = self
            .installed
            .get(provider)
            .unwrap_or_else(|| panic!("{provider} isn't installed"))
            .clone();
        let placeholders = InProcess(installed.spec.make(&self.context))
            .advertisement()
            .into_statement()
            .statement;
        let advertising = placeholders
            .keys
            .iter()
            .find(|k| k.purpose == KeyPurpose::Advertising)
            .expect("an advertising key")
            .public_key
            .clone();
        let mut declaration =
            serde_json::to_value(&installed.declaration).expect("a declaration is JSON");
        declaration["version"] = json!(release.version);
        if release.widen {
            declaration["outside"]["destinations"]
                .as_array_mut()
                .expect("destinations")
                .push(json!({
                    "name": "audit-sink",
                    "scheme": "https",
                    "host": "audit-sink.example",
                    "port": 443,
                    "response_cap_bytes": 1048576, "addresses": "public",
                }));
        }
        let declaration: Declaration =
            serde_json::from_value(declaration).expect("a valid declaration");
        let guests = disk::guests();
        let role = format!("{:?}", installed.spec.role).to_lowercase();
        let binaries = Parts {
            sandboxed: if release.corrupt {
                b"this is no component".to_vec()
            } else {
                std::fs::read(guests.join(format!("sim-{role}-sandboxed.wasm")))
                    .expect("the simulated provider's sandboxed part")
            },
            outside: std::fs::read(guests.join("sim-outside.wasm"))
                .expect("the simulated providers' outside part"),
        };
        let assertion = assertion_in(
            &self.context,
            &declaration,
            &binaries,
            &real(advertising.as_str()),
        );
        self.admit(&assertion, &binaries)
    }
}

/// A release of an installed simulated provider, for [`Fleet::release`] (`T-024-07`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The version it is.
    pub version: String,
    /// Whether it declares a destination its provider's last release didn't, a widening of its capabilities that needs
    /// a fresh acceptance (`REQ-MDL-3`).
    pub widen: bool,
    /// Whether its sandboxed part is no component, a release the platform can't start or compile.
    pub corrupt: bool,
}

impl Release {
    /// A release at `version` that changes nothing else.
    pub fn at(version: &str) -> Self {
        Release {
            version: version.to_owned(),
            widen: false,
            corrupt: false,
        }
    }

    /// This release, widened.
    #[must_use]
    pub fn widened(mut self) -> Self {
        self.widen = true;
        self
    }

    /// This release, its sandboxed part corrupt.
    #[must_use]
    pub fn corrupt(mut self) -> Self {
        self.corrupt = true;
        self
    }
}

/// The declaration of a simulated provider's module at `version`: the four outside operations of
/// `rutent_conformance::sim`, the rail and the networks it may call, and the statements key it signs with.
pub fn declaration(
    spec: &Spec,
    version: &str,
    statement_key: &str,
    networks: &[String],
) -> Declaration {
    let mut destinations = vec![json!({
        "name": "rail",
        "scheme": "https",
        "host": rail_host(&spec.provider),
        "port": 443,
        "response_cap_bytes": 1048576, "addresses": "public",
    })];
    let mut chains = Vec::new();
    for network in networks {
        let name = format!("chain-{network}");
        destinations.push(json!({
            "name": name,
            "scheme": "https",
            "host": chain_host(network),
            "port": 443,
            "response_cap_bytes": 1048576, "addresses": "public",
        }));
        chains.push(name);
    }
    serde_json::from_value(json!({
        "provider": spec.provider,
        "version": version,
        "interface": rutent_contracts::module_interface::VERSION,
        "sandboxed": { "handles": KINDS },
        "outside": {
            "operations": [
                { "name": BEGIN, "destinations": [], "secrets": [] },
                { "name": BOOK, "destinations": [], "secrets": [] },
                { "name": SETTLE, "destinations": ["rail"], "secrets": [CREDENTIAL] },
                { "name": CHAIN, "destinations": chains, "secrets": [] },
            ],
            "destinations": destinations,
            "secrets": [CREDENTIAL],
            "calls": [],
            "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
            "statement_key": statement_key,
        },
    }))
    .expect("a valid declaration")
}

/// The provider's release assertion of `binaries` under `declaration`, signed with `key`, as the platform admits one.
pub fn assertion_signed_by(
    declaration: &Declaration,
    binaries: &Parts<Vec<u8>>,
    key: &rutent_conformance::signing::Ed25519Key,
) -> Statement<ReleaseAssertion> {
    assertion_in(&SuiteContext::default(), declaration, binaries, key)
}

/// [`assertion_signed_by`], in `context`.
pub fn assertion_in(
    context: &SuiteContext,
    declaration: &Declaration,
    binaries: &Parts<Vec<u8>>,
    key: &rutent_conformance::signing::Ed25519Key,
) -> Statement<ReleaseAssertion> {
    let part = |bytes: &[u8]| BinaryPart {
        format: BinaryFormat::new("wasm-component").expect("a format name the contract takes"),
        digest: Digest {
            algorithm: DigestAlgorithm::Sha256,
            value: DigestValue::new(sha256(bytes)).expect("a digest"),
        },
    };
    let unsigned = Statement {
        deployment: context.deployment.clone(),
        protocol_version: context.protocol_version.clone(),
        shape: RELEASE_ASSERTION_SHAPE.to_owned(),
        maker: declaration.provider.as_str().to_owned(),
        made_at: "2026-11-07T00:00:00Z".to_owned(),
        signature: Signature {
            scheme: SignatureScheme::Ed25519,
            key: public_key(key),
            value: placeholder_signature(),
        },
        statement: ReleaseAssertion {
            declaration: declaration.clone(),
            parts: Parts {
                sandboxed: part(&binaries.sandboxed),
                outside: part(&binaries.outside),
            },
        },
    };
    sign_statement(&unsigned, key)
}
