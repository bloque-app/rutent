//! The module platform as the core host opens and reaches it (`T-030-01`'s ports; `T-013-10`, `T-013-11`).
//!
//! **Opened on its record.** The platform keeps what it carried out, its releases' state and who accepted each in a
//! file record ([`FileRecord`]), created empty on the first start and opened on every later one
//! ([`Platform::open`]): a repeat after a restart is answered as one in the same run is (`INV-8`). A record that
//! didn't end with the platform's clean close holds every provider's releases until the operator confirms them
//! (`unclean-end-release-hold`'s default), which the host reports as it starts ([`Opened::held`]) and never confirms
//! itself: the operator's confirmation is a decided command (`T-020-49`), which `T-030-03`'s transport carries.
//!
//! **The production world.** The credential proxy over each role's vault bucket, the egress layer over the operating
//! system's resolver behind a [`ThreadedResolver`] and a [`TlsConnector`] that trusts only the roots the settings name
//! (`T-014-05`, `B-17`, `B-18`).
//!
//! **Staging** is the settings', never `Lifecycle::default()`.
//!
//! **One platform, two ports.** Core's segments and stuck orders reach the platform's modules ([`Modules`]) and the
//! proxy's records of use ([`Uses`]) in one step: each is a view of one [`RefCell`] over the platform, borrowed one call
//! at a time ([`Shared`], [`ProxyUses`]), so a use the production proxy records in a segment's operation or a stuck
//! order's move is drained by Core into the log with that operation (`REQ-MDL-8`, `F-024`'s notes). Core's rounds,
//! reversals and landings take no records of use: a use in one of their calls waits in the proxy until the next drain,
//! naming its transaction (`F-030`'s notes).

use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;

use rutent_contracts::core_internal::Effect;
use rutent_contracts::module_interface::{Identifier, PlatformRefusal};
use rutent_contracts::provider_role::{JudgementOutcome, JudgementResult, ResultBody};
use rutent_contracts::provider_role::{Operation, Statement};
use rutent_contracts::router_api::{DecisionRecord, Id};
use rutent_core_audit::log::store::FileStore;
use rutent_core_orch::rounds::Providers;
use rutent_core_orch::segments::{Answered, Asks, Modules, NotTheOneItPermits, Uses};
use rutent_prov::catalogue::Instant;
use rutent_prov::egress::{
    DirectDialer, MappedDialer, MappedNames, NameMap, OpenedDestination, PrivateDestination,
    SystemResolver, ThreadedResolver, TlsConnector, metadata_address_covered_by,
    overlaps_nat64_prefix,
};
use rutent_prov::module::children::Paths;
use rutent_prov::module::lifecycle::{LifecycleRefusal, SegmentRecord, Staging};
use rutent_prov::module::platform::Platform;
use rutent_prov::module::record::FileRecord;
use rutent_prov::module::types::{Envelope, Events, Handled};
use rutent_prov::proxy::{
    CredentialProxy, FileState, HttpsTransport, InvalidSettings, KvResolver, ProxySettings,
    RouteNotNamed, Token, Use, kv_bucket,
};

use crate::settings;
use crate::state_journal::{HostState, JournalRefused, StateHandle, StateJournal};

/// The platform's world in production (`T-014-05`).
pub type ProductionWorld = rutent_prov::proxy::ProductionWorld<
    KvResolver<HttpsTransport>,
    ThreadedResolver<MappedNames<SystemResolver>>,
    TlsConnector<MappedDialer>,
    HostState,
>;

/// The module platform the core host runs.
pub type CorePlatform = Platform<ProductionWorld>;

/// Why the platform didn't open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformRefused(pub String);

/// What opening the platform found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opened {
    /// The providers whose releases the platform holds until the operator confirms them, each with the versions it
    /// holds: the record it opened on didn't end with a clean close (`T-013-11`).
    pub held: Vec<(String, Vec<String>)>,
}

/// The staging `setting` names.
///
/// # Errors
///
/// Where its share isn't 1 to 100.
pub fn staging(setting: settings::Staging) -> Result<Option<Staging>, PlatformRefused> {
    match setting {
        settings::Staging::AtOnce => Ok(None),
        settings::Staging::Staged {
            share_percent,
            window_seconds,
            minimum_operations,
        } => Staging::new(share_percent, window_seconds, minimum_operations)
            .map(Some)
            .ok_or_else(|| PlatformRefused("a staged share is 1 to 100 percent".to_owned())),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, PlatformRefused> {
    std::fs::read(path).map_err(|e| PlatformRefused(format!("{}: {e}", path.display())))
}

/// The PEM the egress layer's connector trusts: `egress_roots`, and under a test profile `extra_ca` after it
/// (`T-030-02`), trusted for every destination.
///
/// # Errors
///
/// Where either file can't be read.
pub fn egress_roots(settings: &settings::Platform) -> Result<Vec<u8>, PlatformRefused> {
    let mut roots = read(&settings.egress_roots)?;
    if let Some(extra) = &settings.extra_ca {
        roots.push(b'\n');
        roots.extend(read(extra)?);
    }
    Ok(roots)
}

/// The operator-named private destination `settings` open, if they name one (`rutent_prov::egress::PrivateDestination`),
/// verified only against its own roots file: never `egress_roots`, never a test profile's `extra_ca`.
///
/// Its roots file missing, unreadable, empty or holding no usable certificate leaves it closed: the host starts with
/// no private destination, says so on its standard error, and trusts no other store for it.
///
/// # Errors
///
/// Where the destination's settings are malformed: a provider that isn't an identifier, a host that isn't one exact
/// name, port 0, no range, or a range that isn't a block; or where a range covers a listed metadata or platform address
/// (`rutent_prov::egress::CLOUD_METADATA`) or overlaps a NAT64 prefix.
pub fn private_destination(
    settings: &settings::Platform,
) -> Result<Option<OpenedDestination>, PlatformRefused> {
    use rutent_contracts::module_interface::{AddressBlock, Host};
    let Some(setting) = &settings.private_destination else {
        return Ok(None);
    };
    let refused = |what: &str| PlatformRefused(format!("the private destination: {what}"));
    let provider = Identifier::new(setting.provider.clone())
        .ok_or_else(|| refused("the provider is not an identifier"))?;
    let host = Host::new(setting.host.clone()).ok_or_else(|| refused("the host is empty"))?;
    let port = std::num::NonZeroU16::new(setting.port).ok_or_else(|| refused("port 0"))?;
    let ranges = setting
        .ranges
        .iter()
        .map(|range| {
            AddressBlock::new(range.clone()).ok_or_else(|| refused("a range is not a block"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(address) = ranges.iter().find_map(metadata_address_covered_by) {
        return Err(refused(&format!(
            "a range covers a listed address, {address}"
        )));
    }
    if ranges.iter().any(overlaps_nat64_prefix) {
        return Err(refused("a range overlaps a NAT64 prefix"));
    }
    let destination =
        PrivateDestination::new(provider, setting.program.clone(), host, port, ranges)
            .map_err(|e| refused(&e.to_string()))?;
    let closed = |why: String| {
        eprintln!(
            "rutent-core-host: the private destination stays closed: its roots {}: {why}",
            setting.roots.display()
        );
        Ok(None)
    };
    let roots = match std::fs::read(&setting.roots) {
        Ok(roots) => roots,
        Err(e) => return closed(e.to_string()),
    };
    match OpenedDestination::over_roots(destination, &roots, DirectDialer) {
        Ok(opened) => Ok(Some(opened)),
        Err(e) => closed(e.to_string()),
    }
}

/// The production world `settings` describe, for the deployment `envelope` names: the proxy's settings read and checked,
/// each role's bucket reached over HTTPS with its token, and the egress layer over the system's resolver and the roots.
///
/// # Errors
///
/// Where a file can't be read, the proxy's settings are refused or name another deployment, a role has no token, or
/// the roots aren't certificates.
pub fn world(
    settings: &settings::Platform,
    kind: settings::Kind,
    envelope: &Envelope,
) -> Result<ProductionWorld, PlatformRefused> {
    let text = String::from_utf8(read(&settings.proxy)?)
        .map_err(|_| PlatformRefused("the proxy's settings aren't text".to_owned()))?;
    let proxy_settings =
        ProxySettings::from_json(&text).map_err(|e| PlatformRefused(e.to_string()))?;
    if proxy_settings.deployment != envelope.deployment {
        return Err(PlatformRefused(
            "the proxy's settings name another deployment".to_owned(),
        ));
    }
    // The proxy's state directory seeds the simulated providers' state under the journal: with one set, files on a
    // production host could seed a real provider's state. A production deployment names none.
    if kind.is_production() && proxy_settings.state.is_some() {
        return Err(PlatformRefused(
            "a production deployment's proxy settings name no state directory: it seeds the simulated providers' state"
                .to_owned(),
        ));
    }
    let proxy = CredentialProxy::new(&proxy_settings, |role, role_settings| {
        let path = settings
            .tokens
            .get(role)
            .ok_or_else(|| InvalidSettings(format!("the role {role} has no token")))?;
        let bytes = crate::keys::read_secret(path).map_err(|e| InvalidSettings(e.0))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| InvalidSettings(format!("{}: not text", path.display())))?;
        let token = Token::new(text.trim_end())
            .ok_or_else(|| InvalidSettings(format!("the role {role}'s token is not a token")))?;
        let transport = HttpsTransport::for_role(role_settings)
            .map_err(|e| InvalidSettings(format!("the role {role}'s store: {e}")))?;
        kv_bucket(role_settings, token, transport)
    })
    .map_err(|e: InvalidSettings| PlatformRefused(e.to_string()))?;
    // A test profile's name override and extra CA, where the settings give them: the profile admitted them at the start,
    // and under production there are none, so the resolver and the dialer pass every name and address through.
    settings
        .check_profile()
        .map_err(|e| PlatformRefused(e.to_string()))?;
    let names =
        NameMap::new(settings.egress_names.clone()).map_err(|e| PlatformRefused(e.to_string()))?;
    let roots = egress_roots(settings)?;
    let connector = TlsConnector::with_dialer(&roots, names.dialer())
        .map_err(|e| PlatformRefused(format!("the egress roots: {e:?}")))?;
    // The simulated providers' scripts, where the proxy's settings name a directory of state files (`T-032-05` (d)).
    let seed = proxy_settings
        .state
        .as_ref()
        .map(FileState::open)
        .transpose()
        .map_err(|e| PlatformRefused(e.to_string()))?;
    let state = match &settings.state {
        None => HostState::None(seed),
        Some(state) => {
            let file = |path: &Path| {
                FileStore::open(path)
                    .map_err(|e| PlatformRefused(format!("{}: {e:?}", path.display())))
            };
            let replicas = state
                .replicas
                .iter()
                .map(|path| file(path))
                .collect::<Result<Vec<_>, _>>()?;
            state.check().map_err(PlatformRefused)?;
            if state.profile == settings::StateProfile::Production {
                crate::state_journal::on_separate_devices(
                    std::iter::once(&state.journal).chain(&state.replicas),
                )
                .map_err(PlatformRefused)?;
            }
            let journal = StateJournal::open(file(&state.journal)?, replicas, seed).map_err(
                |e: JournalRefused| PlatformRefused(format!("the providers' state journal: {e:?}")),
            )?;
            if journal.fenced() {
                return Err(PlatformRefused(
                    "the providers' state journal: a replica holds a higher term: this host starts as a replica".to_owned(),
                ));
            }
            if journal.set() == 1 {
                eprintln!(
                    "rutent-core-host: the providers' state is a set of one ({:?}): a write is acknowledged by its own disk alone",
                    state.profile
                );
            }
            HostState::Journal(StateHandle::new(
                state.copy.clone(),
                format!("{:?}", state.profile),
                journal,
            ))
        }
    };
    let world = rutent_prov::proxy::ProductionWorld::with_state(
        proxy,
        ThreadedResolver::new(names.resolver(SystemResolver)),
        connector,
        state,
    );
    Ok(match private_destination(settings)? {
        Some(opened) => world.with_private(opened),
        None => world,
    })
}

/// The platform `settings` describe, over `world`, on its record: created empty where there is none, opened where
/// there is; then staged and given its deadline as the settings say.
///
/// # Errors
///
/// Where the record can't be made or opened (another platform holds it, among others), or the platform refuses it.
pub fn open(
    settings: &settings::Platform,
    world: ProductionWorld,
    envelope: Envelope,
) -> Result<(CorePlatform, Opened), PlatformRefused> {
    let refused = |e: std::io::Error| {
        PlatformRefused(format!(
            "the platform's record {}: {e}",
            settings.record.display()
        ))
    };
    let record = match std::fs::symlink_metadata(&settings.record) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            FileRecord::create(&settings.record).map_err(refused)?
        }
        _ => FileRecord::open(&settings.record).map_err(refused)?,
    };
    let mut platform = Platform::open(
        Paths::new(&settings.executables),
        world,
        envelope,
        Box::new(record),
    )
    .map_err(PlatformRefused)?;
    platform.set_staging(staging(settings.staging)?);
    platform.set_deadline(Duration::from_millis(settings.deadline_ms));
    // Before any process starts (opening the platform starts none): each provider's process in a cgroup of its own
    // (`T-030-10`).
    if let settings::Cgroup::Delegated(delegated) = &settings.cgroup {
        let cgroups =
            rutent_prov::module::cgroup::Cgroups::open(&delegated.root, delegated.bounds())
                .map_err(|e| {
                    PlatformRefused(format!(
                        "the cgroup subtree {}: {e}",
                        delegated.root.display()
                    ))
                })?;
        platform.set_cgroups(cgroups);
    }
    // The platform's own default passes no output at all: every answer would be refused as oversized (`T-030-16`).
    platform.set_output_limit(settings.output_limit_bytes);
    let providers: Vec<String> = platform
        .lifecycle()
        .providers()
        .map(str::to_owned)
        .collect();
    let held = providers
        .into_iter()
        .filter_map(|p| {
            let versions = platform.awaiting_confirmation(&p)?;
            Some((p, versions.into_iter().collect()))
        })
        .collect();
    Ok((platform, Opened { held }))
}

/// The platform, as Core's segments, reversals, rounds and stuck orders reach it, one call at a time.
pub struct Running<'a> {
    /// The platform.
    pub platform: &'a mut CorePlatform,
}

/// Hands `question` to `provider`'s module and answers what came back: a verifier's judgement as its own signed
/// statement, any other result as itself (`T-024-18`).
fn ask_platform(platform: &mut CorePlatform, provider: &Id, question: &[u8]) -> Option<Vec<u8>> {
    let operation: Statement<Operation> = serde_json::from_slice(question).ok()?;
    match platform.handle(provider.as_str(), &operation) {
        Handled::Answered(result) => match result.statement {
            ResultBody::Judgement(JudgementResult {
                outcome: JudgementOutcome::Judged(judged),
            }) => serde_json::to_vec(&*judged.judgement).ok(),
            _ => serde_json::to_vec(&*result).ok(),
        },
        Handled::Refused(_) => None,
    }
}

impl Providers for Running<'_> {
    fn ask(&mut self, provider: &Id, question: &[u8]) -> Option<Vec<u8>> {
        ask_platform(self.platform, provider, question)
    }
}

impl Modules for Running<'_> {
    fn releases_held(&self, provider: &Id) -> bool {
        Modules::releases_held(&*self.platform, provider)
    }

    fn operation_deadline(&self) -> Duration {
        Modules::operation_deadline(&*self.platform)
    }

    fn begin_segment(
        &mut self,
        provider: &Id,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal> {
        let begun = Modules::begin_segment(self.platform, provider, transaction);
        if let Err(refusal) = &begun {
            eprintln!("{}", would_not_begin_line(provider, refusal));
        }
        begun
    }

    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed> {
        Modules::name_calls(self.platform, transaction, record, at, segment)
    }

    fn carry_out(
        &mut self,
        effect: &Effect,
        provider: &Id,
        operation: &Statement<Operation>,
    ) -> Answered {
        let answered = Modules::carry_out(self.platform, effect, provider, operation);
        if answered == Answered::Refused(PlatformRefusal::NotPermitted) {
            eprintln!("{}", not_permitted_line(effect, provider, operation));
        }
        if let Some(line) = did_not_answer_line(provider, operation, &answered)
            .or_else(|| answered_otherwise_line(provider, operation, &answered))
        {
            eprintln!("{line}");
        }
        answered
    }

    fn status(
        &mut self,
        effect: &Effect,
        provider: &Id,
        asking: &Id,
        about: &Statement<Operation>,
    ) -> Answered {
        let answered = Modules::status(self.platform, effect, provider, asking, about);
        if answered == Answered::Refused(PlatformRefusal::NotPermitted) {
            eprintln!(
                "{}",
                not_permitted_asking_line(effect, provider, asking, Asks::Status)
            );
        }
        answered
    }

    fn ask_for_record(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        let answered = Modules::ask_for_record(self.platform, effect, provider, question);
        if answered == Answered::Refused(PlatformRefusal::NotPermitted) {
            eprintln!("{}", not_permitted_line(effect, provider, question));
        }
        answered
    }

    fn ask_for_balance(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        let answered = Modules::ask_for_balance(self.platform, effect, provider, question);
        if answered == Answered::Refused(PlatformRefusal::NotPermitted) {
            eprintln!("{}", not_permitted_line(effect, provider, question));
        }
        answered
    }

    fn repeat_operation(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        let answered = Modules::repeat_operation(self.platform, effect, provider, transaction);
        if answered == Answered::Refused(PlatformRefusal::NotPermitted) {
            eprintln!(
                "{}",
                not_permitted_asking_line(effect, provider, transaction, Asks::Repeat)
            );
        }
        answered
    }

    fn would_repeat(&mut self, provider: &Id, transaction: &Id) -> bool {
        Modules::would_repeat(self.platform, provider, transaction)
    }

    fn recorded_answer(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        let answered = Modules::recorded_answer(self.platform, effect, provider, transaction);
        if answered == Answered::Refused(PlatformRefusal::NotPermitted) {
            eprintln!(
                "{}",
                not_permitted_asking_line(effect, provider, transaction, Asks::Recorded)
            );
        }
        answered
    }

    fn take_events(&mut self) -> Events {
        Modules::take_events(self.platform)
    }

    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord> {
        Modules::end_segment(self.platform, transaction)
    }

    fn end_calls(&mut self, transaction: &Identifier) {
        Modules::end_calls(self.platform, transaction);
    }

    fn staged(&self, provider: &Id) -> Option<String> {
        Modules::staged(&*self.platform, provider)
    }

    fn promote(
        &mut self,
        effect: &Effect,
        provider: &Id,
        by: &Id,
        at: Instant,
    ) -> Result<String, LifecycleRefusal> {
        Modules::promote(self.platform, effect, provider, by, at)
    }
}

impl rutent_core_orch::schedule::ReversalPlatform for Running<'_> {
    fn modules(&mut self) -> &mut dyn Modules {
        self
    }

    fn providers(&mut self) -> &mut dyn Providers {
        self
    }
}

/// The platform's modules, shared with the proxy's records of use ([`ProxyUses`]) and the holding accounts' wallets.
pub struct Shared<'a, 'b>(pub &'a RefCell<Running<'b>>);

impl Providers for Shared<'_, '_> {
    fn ask(&mut self, provider: &Id, question: &[u8]) -> Option<Vec<u8>> {
        self.0.borrow_mut().ask(provider, question)
    }
}

impl Modules for Shared<'_, '_> {
    fn releases_held(&self, provider: &Id) -> bool {
        self.0.borrow().releases_held(provider)
    }

    fn operation_deadline(&self) -> Duration {
        self.0.borrow().operation_deadline()
    }

    fn begin_segment(
        &mut self,
        provider: &Id,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal> {
        self.0.borrow_mut().begin_segment(provider, transaction)
    }

    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed> {
        self.0
            .borrow_mut()
            .name_calls(transaction, record, at, segment)
    }

    fn carry_out(
        &mut self,
        effect: &Effect,
        provider: &Id,
        operation: &Statement<Operation>,
    ) -> Answered {
        self.0.borrow_mut().carry_out(effect, provider, operation)
    }

    fn status(
        &mut self,
        effect: &Effect,
        provider: &Id,
        asking: &Id,
        about: &Statement<Operation>,
    ) -> Answered {
        self.0.borrow_mut().status(effect, provider, asking, about)
    }

    fn ask_for_record(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        self.0
            .borrow_mut()
            .ask_for_record(effect, provider, question)
    }

    fn ask_for_balance(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        self.0
            .borrow_mut()
            .ask_for_balance(effect, provider, question)
    }

    fn repeat_operation(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        self.0
            .borrow_mut()
            .repeat_operation(effect, provider, transaction)
    }

    fn would_repeat(&mut self, provider: &Id, transaction: &Id) -> bool {
        self.0.borrow_mut().would_repeat(provider, transaction)
    }

    fn recorded_answer(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        self.0
            .borrow_mut()
            .recorded_answer(effect, provider, transaction)
    }

    fn take_events(&mut self) -> Events {
        self.0.borrow_mut().take_events()
    }

    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord> {
        self.0.borrow_mut().end_segment(transaction)
    }

    fn end_calls(&mut self, transaction: &Identifier) {
        self.0.borrow_mut().end_calls(transaction);
    }

    fn staged(&self, provider: &Id) -> Option<String> {
        self.0.borrow().staged(provider)
    }

    fn promote(
        &mut self,
        effect: &Effect,
        provider: &Id,
        by: &Id,
        at: Instant,
    ) -> Result<String, LifecycleRefusal> {
        self.0.borrow_mut().promote(effect, provider, by, at)
    }
}

impl rutent_core_orch::schedule::ReversalPlatform for Shared<'_, '_> {
    fn modules(&mut self) -> &mut dyn Modules {
        self
    }

    fn providers(&mut self) -> &mut dyn Providers {
        self
    }
}

/// The production proxy's records of use, as Core drains them after each operation (`CredentialProxy::take_uses`,
/// `REQ-MDL-8`): never `NoProxy`, which records none.
pub struct ProxyUses<'a, 'b>(pub &'a RefCell<Running<'b>>);

impl Uses for ProxyUses<'_, '_> {
    fn take_uses(&mut self) -> Vec<Use> {
        self.0.borrow_mut().platform.world.proxy().take_uses()
    }
}

/// The prefix of the line the host writes, loudly, when the platform refused an operation as not the one its effect
/// permits: a bug in Core, not anything of the provider's ([`not_permitted_line`]).
pub const NOT_PERMITTED_PREFIX: &str = "rutent-core-host: ALERT a bug in Core: an operation was not the one its effect permits, and nothing was sent ";

/// The line for what `found` says differs: [`NOT_PERMITTED_PREFIX`], the order and the segment the effect names, and
/// what differed. The platform refused the call, so a `None` is still a line, never an empty one.
fn line_of(found: Option<NotTheOneItPermits>) -> String {
    let (order, segment, differed) = match found {
        Some(found) => (
            found
                .order
                .map_or_else(|| "-".to_owned(), |o| o.as_str().to_owned()),
            found
                .segment
                .map_or_else(|| "-".to_owned(), |s| s.as_str().to_owned()),
            found.differs.to_string(),
        ),
        None => ("-".to_owned(), "-".to_owned(), "nothing found".to_owned()),
    };
    format!("{NOT_PERMITTED_PREFIX}order={order} segment={segment} differed: {differed}")
}

/// The line the host writes when the platform answered an operation with a refusal other than `NotPermitted` (which has
/// its own, [`not_permitted_line`]): the provider, the operation's kind and the refusal's variant name, and nothing of any
/// payload, address or body. `None` for a result, and for a refusal that has its own line.
pub fn did_not_answer_line(
    provider: &Id,
    operation: &Statement<Operation>,
    answered: &Answered,
) -> Option<String> {
    let Answered::Refused(refusal) = answered else {
        return None;
    };
    if *refusal == PlatformRefusal::NotPermitted {
        return None;
    }
    // The operation's kind, as it is written on the wire.
    let value = serde_json::to_value(&operation.statement).ok();
    let kind = value
        .as_ref()
        .and_then(|v| v["kind"].as_str())
        .unwrap_or("operation");
    // The refusal's variant name alone: what a variant carries is cut off.
    let debug = format!("{refusal:?}");
    let name = debug
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    Some(format!(
        "rutent-core-host: {} {kind} did not answer: {name}",
        provider.as_str()
    ))
}

/// The line the host writes when the module's answer is a result whose outcome is not a success: the provider, the
/// operation's kind, the outcome's status and, by field name alone, its fault, its refusal's class and whom each piece
/// of evidence is by. Nothing else of the result: no reference, amount, account or address.
/// `None` for a succeeded outcome, a dry run's and anything that isn't a result.
pub fn answered_otherwise_line(
    provider: &Id,
    operation: &Statement<Operation>,
    answered: &Answered,
) -> Option<String> {
    let Answered::Bytes(bytes) = answered else {
        return None;
    };
    let result: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let outcome = &result["statement"]["outcome"];
    let status = outcome["status"].as_str()?;
    if matches!(status, "succeeded" | "dry_run_accepted") {
        return None;
    }
    // Only a status the provider-role result schema names is told, as written. Anything else, whatever text it holds
    // (a newline could forge a line of the host's own log), is `unrecognised`.
    const STATUSES: [&str; 12] = [
        "succeeded",
        "failed",
        "unknown",
        "refused",
        "dry_run_accepted",
        "answered",
        "judged",
        "confirmed",
        "not_confirmed",
        "not_known",
        "held",
        "started",
    ];
    let status = if STATUSES.contains(&status) {
        status
    } else {
        "unrecognised"
    };
    let kind = serde_json::to_value(&operation.statement)
        .ok()
        .and_then(|v| v["kind"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "operation".to_owned());
    // Only text shaped like an identifier is told: a class, a reason, whom a piece of evidence is by.
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 40
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    };
    let mut told = Vec::new();
    let mut note = |name: &str, value: &serde_json::Value| {
        if let Some(text) = value.as_str().filter(|t| plain(t)) {
            told.push(format!("{name}={text}"));
        }
    };
    // By field NAME, nothing else: the fault, the refusal's class and whom each piece of evidence is by. Any other
    // field, however plain it looks (a reference or an account number of digits alone), is never told.
    note("fault", &outcome["fault"]);
    note("class", &outcome["refusal"]["class"]);
    for piece in outcome["evidence"].as_array().into_iter().flatten() {
        note("by", &piece["by"]);
    }
    let rest = if told.is_empty() {
        String::new()
    } else {
        format!(" {}", told.join(" "))
    };
    Some(format!(
        "rutent-core-host: {} {kind} answered: {status}{rest}",
        provider.as_str()
    ))
}

/// The line the host writes when the platform wouldn't begin a provider's segment, so nothing was handed to its module:
/// the provider and the refusal's variant name alone.
pub fn would_not_begin_line(provider: &Id, refusal: &PlatformRefusal) -> String {
    let debug = format!("{refusal:?}");
    let name = debug
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    format!(
        "rutent-core-host: {} would not begin a segment: {name}",
        provider.as_str()
    )
}

/// The line for an operation that isn't the one `effect` permits.
pub fn not_permitted_line(
    effect: &Effect,
    provider: &Id,
    operation: &Statement<Operation>,
) -> String {
    line_of(rutent_core_orch::segments::not_permitted(
        effect, provider, operation,
    ))
}

/// The line for a question that isn't the one `effect` permits.
pub fn not_permitted_asking_line(
    effect: &Effect,
    provider: &Id,
    transaction: &Id,
    asks: Asks,
) -> String {
    line_of(rutent_core_orch::segments::not_permitted_asking(
        effect,
        provider,
        transaction,
        asks,
    ))
}

#[cfg(test)]
mod not_permitted {
    use super::*;

    fn effect() -> Effect {
        serde_json::from_str(include_str!(
            "../../../contracts/core-internal/fixtures/valid/effect-moving-value-on-a-permit.json"
        ))
        .expect("an effect fixture")
    }

    fn operation(fixture: &str) -> Statement<Operation> {
        serde_json::from_str(fixture).expect("an operation fixture")
    }

    /// The loud line names the order, the segment and what differed, so whoever reads the host's journal finds the
    /// bug in Core without the log.
    // verifies: INV-7
    #[test]
    fn the_line_names_the_order_the_segment_and_what_differed() {
        let reversal = operation(include_str!(
            "../../../contracts/provider-role/fixtures/valid/operation-reversal-of-a-failed-transfer.json"
        ));
        let provider = Id::new("bridge-pay").expect("an id");
        let line = not_permitted_line(&effect(), &provider, &reversal);
        assert!(line.starts_with(NOT_PERMITTED_PREFIX), "{line}");
        assert!(line.contains("order=ord-17"), "{line}");
        assert!(line.contains("segment=seg-2"), "{line}");
        assert!(line.contains("kind"), "{line}");
        assert!(line.contains("reversal"), "{line}");
    }

    /// A question that differs from its effect has its line too: the transaction it was asked under is not the
    /// one its action names.
    // verifies: INV-7
    #[test]
    fn the_line_of_a_question_names_what_differed() {
        let asking: Effect = serde_json::from_value(serde_json::json!({
            "action": {
                "kind": "repeat_operation", "order": "ord-17", "segment": "seg-2",
                "provider": "bridge-pay", "transaction": "tx-003",
            },
            "decision": effect().decision,
            "receipt": effect().receipt,
        }))
        .expect("an effect");
        let line = not_permitted_asking_line(
            &asking,
            &Id::new("bridge-pay").expect("an id"),
            &Id::new("tx-other").expect("an id"),
            Asks::Repeat,
        );
        assert!(line.starts_with(NOT_PERMITTED_PREFIX), "{line}");
        assert!(line.contains("order=ord-17"), "{line}");
        assert!(line.contains("tx-other"), "{line}");
    }
}

#[cfg(test)]
mod did_not_answer {
    use super::*;

    fn withdrawal() -> Statement<Operation> {
        serde_json::from_str(include_str!(
            "../../../contracts/provider-role/fixtures/valid/operation-withdrawal-from-a-bank-reserve.json"
        ))
        .expect("an operation fixture")
    }

    /// A refusal other than the one with its own line is told by provider, operation kind and the refusal's name alone:
    /// whoever reads the journal learns an operation stopped and why, with no payload, address or body in it.
    // verifies: REQ-MDL-12, REQ-OPS-4
    #[test]
    fn a_refused_operation_is_told_by_provider_kind_and_the_refusals_name() {
        let provider = Id::new("bridge-pay").expect("an id");
        for (refusal, name) in [
            (PlatformRefusal::LimitReached, "LimitReached"),
            (PlatformRefusal::Unavailable, "Unavailable"),
            (PlatformRefusal::MalformedOutput, "MalformedOutput"),
        ] {
            let line = did_not_answer_line(&provider, &withdrawal(), &Answered::Refused(refusal))
                .expect("a refusal has a line");
            assert_eq!(
                line,
                format!("rutent-core-host: bridge-pay withdrawal did not answer: {name}")
            );
        }
    }

    /// A result has no line, and neither has the refusal that already has its loud one.
    // verifies: REQ-MDL-12
    #[test]
    fn a_result_and_a_not_permitted_refusal_have_no_such_line() {
        let provider = Id::new("bridge-pay").expect("an id");
        assert_eq!(
            did_not_answer_line(&provider, &withdrawal(), &Answered::Bytes(b"{}".to_vec())),
            None
        );
        assert_eq!(
            did_not_answer_line(
                &provider,
                &withdrawal(),
                &Answered::Refused(PlatformRefusal::NotPermitted)
            ),
            None
        );
    }
}

#[cfg(test)]
mod answered_otherwise {
    use super::*;

    fn withdrawal() -> Statement<Operation> {
        serde_json::from_str(include_str!(
            "../../../contracts/provider-role/fixtures/valid/operation-withdrawal-from-a-bank-reserve.json"
        ))
        .expect("an operation fixture")
    }

    fn result(outcome: serde_json::Value) -> Answered {
        Answered::Bytes(
            serde_json::json!({ "statement": { "kind": "withdrawal", "transaction": "tx-1", "outcome": outcome } })
                .to_string()
                .into_bytes(),
        )
    }

    /// A failed result is told by status and whom its evidence is by, and never by a reference or any other value.
    // verifies: REQ-MDL-12
    #[test]
    fn a_failed_result_is_told_by_status_and_whom_its_evidence_is_by() {
        let provider = Id::new("bridge-pay").expect("an id");
        let answered = result(serde_json::json!({
            "status": "failed",
            "evidence": [{ "grade": 1, "reference": "0x9f3c2a-secret", "by": "polygon" }],
        }));
        let line = answered_otherwise_line(&provider, &withdrawal(), &answered)
            .expect("a failure has a line");
        assert_eq!(
            line,
            "rutent-core-host: bridge-pay withdrawal answered: failed by=polygon"
        );
    }

    /// A status is told only when it is one the result schema names, whatever else the answer says there: a newline or
    /// other text in it could forge a line of the host's own log, so it is told as `unrecognised`.
    // verifies: REQ-MDL-12
    #[test]
    fn a_status_the_schema_does_not_name_is_told_as_unrecognised() {
        let provider = Id::new("bridge-pay").expect("an id");
        for forged in [
            "failed\nrutent-core-host: grading delivered",
            "not-a-status",
            "FAILED",
            "",
        ] {
            let line = answered_otherwise_line(
                &provider,
                &withdrawal(),
                &result(serde_json::json!({ "status": forged })),
            )
            .expect("an unrecognised status has a line");
            assert_eq!(
                line, "rutent-core-host: bridge-pay withdrawal answered: unrecognised",
                "{forged:?}"
            );
            assert!(!line.contains('\n'));
        }
        for named in ["failed", "unknown", "refused"] {
            let line = answered_otherwise_line(
                &provider,
                &withdrawal(),
                &result(serde_json::json!({ "status": named })),
            )
            .expect("a line");
            assert!(line.ends_with(&format!("answered: {named}")), "{line}");
        }
    }

    /// Only the outcome's status, its fault, its refusal's class and whom its evidence is by are told, by field name:
    /// a field that merely looks plain, such as a reference or account number of digits alone, is never printed.
    // verifies: REQ-MDL-12
    #[test]
    fn a_field_that_merely_looks_plain_is_never_told() {
        let provider = Id::new("bridge-pay").expect("an id");
        let failed = result(serde_json::json!({
            "status": "failed",
            "fault": "customer",
            "reference": "123456789",
            "account": "00112233445566",
            "evidence": [{ "grade": 1, "reference": "424242", "by": "polygon", "account": "99887766" }],
        }));
        assert_eq!(
            answered_otherwise_line(&provider, &withdrawal(), &failed).as_deref(),
            Some(
                "rutent-core-host: bridge-pay withdrawal answered: failed fault=customer by=polygon"
            )
        );
        let refused = result(serde_json::json!({
            "status": "refused",
            "refusal": { "class": "waits_on_person", "account": "5566778899" },
            "reference": "13572468",
        }));
        assert_eq!(
            answered_otherwise_line(&provider, &withdrawal(), &refused).as_deref(),
            Some("rutent-core-host: bridge-pay withdrawal answered: refused class=waits_on_person")
        );
    }

    /// A success, and an answer that isn't a result, have no such line.
    // verifies: REQ-MDL-12
    #[test]
    fn a_success_and_a_refusal_have_no_such_line() {
        let provider = Id::new("bridge-pay").expect("an id");
        assert_eq!(
            answered_otherwise_line(
                &provider,
                &withdrawal(),
                &result(serde_json::json!({ "status": "succeeded" }))
            ),
            None
        );
        assert_eq!(
            answered_otherwise_line(
                &provider,
                &withdrawal(),
                &Answered::Refused(PlatformRefusal::Unavailable)
            ),
            None
        );
    }
}

#[cfg(test)]
mod would_not_begin {
    use super::*;

    /// A segment the platform wouldn't begin is told by provider and the refusal's name alone.
    // verifies: REQ-MDL-12, REQ-OPS-4
    #[test]
    fn a_segment_the_platform_wouldnt_begin_is_told_by_provider_and_the_refusals_name() {
        let provider = Id::new("bridge-pay").expect("an id");
        for (refusal, name) in [
            (PlatformRefusal::Unavailable, "Unavailable"),
            (PlatformRefusal::NotHandled, "NotHandled"),
            (
                PlatformRefusal::DuplicateTransaction,
                "DuplicateTransaction",
            ),
        ] {
            assert_eq!(
                would_not_begin_line(&provider, &refusal),
                format!("rutent-core-host: bridge-pay would not begin a segment: {name}")
            );
        }
    }
}
