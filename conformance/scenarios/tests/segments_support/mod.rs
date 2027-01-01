//! The kit for the segments' tests (`T-020-08`): simulated providers admitted to the platform, a catalogue of their
//! advertisements, a route the router chose over them, and Core's parts around one log that the tests replay as the
//! log itself would admit it.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use ed25519_dalek::{Signer, Verifier};
use rutent_conformance::role::SuiteContext;
use rutent_conformance::signing::real;
use rutent_conformance::sim::{Role as SimRole, Spec};
use rutent_contracts::core_internal::CatalogueChange;
use rutent_contracts::core_internal::Effect;
use rutent_contracts::core_internal::calls::{
    AppendFailure, Authorisations, DecisionEntry, Decisions, Evidence, Fetched, GeneralEntry, Kept,
    KeptStatements, Log, PolicyLog, Reads, Signatures, StatementKeys,
};
use rutent_contracts::core_internal::{
    AcceptanceBasis, Actor, ActorKind, Authorisation, Decision, DecisionRequest, Destination,
    Entry, KeptStatement, Outcome, Parties, PermissionChange, PublicMovement, ReadAnswer,
    ReadCheck, Receipt, RefusalClass, Role, RouteEnd, RoutingRound, SignedWith, Through,
    TimeSource, VerifiedEntry, VerifiedKind, What, When, admit_entry, attribute,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::module_interface::{Identifier, Name, PlatformRefusal};
use rutent_contracts::provider_role::{
    Denomination, Deployment, EvidenceGrade, NodeRef, OuterNode, PublicKey, SafeInteger,
    canonicalize, signing_input,
};
use rutent_contracts::provider_role::{Operation as ProviderOperation, Statement};
use rutent_contracts::router_api::{
    CatalogueSnapshot, DecisionRecord, Endpoint, Id, OperationKind, PositiveAmount, Request,
    Router, Timestamp,
};
use rutent_contracts::state_machine::{
    self as stm, Observed, PartPlan, RecordedInput, SegmentPlan, Source, SourceKind, Standing,
    Subject,
};
use rutent_core_authz::engine::{self as authz, Engine, Input, Need, Reply, Ruling, Said};
use rutent_core_authz::roles::Permission;
use rutent_core_orch::rounds::Issued;
use rutent_core_orch::segments::{
    Answered, Graded, Grading, Live, Modules, NoProxy, Parts, ProvidersWord, Ran, Segments,
    SegmentsError, ToGrade, Uses,
};
use rutent_core_orch::snapshot::{
    Ask, Asked, Clock, Exposures, Reading, Received, Releases, Snapshots,
};
use rutent_prov::catalogue::{Catalogue, Instant, Publisher};
use rutent_prov::module::lifecycle::{LifecycleRefusal, SegmentRecord, Staging};
use rutent_prov::module::platform::Platform;
use rutent_prov::module::types::Events;
use rutent_prov::module::types::Handled;
use rutent_prov::module::wire::sha256;
use rutent_prov::proxy::RouteNotNamed;
use rutent_prov::proxy::Use;
use rutent_router::RouteFinder;
use rutent_scenarios::sim::SimWorld;
use rutent_scenarios::sim::{Fleet, Installed};
use serde_json::{Value, json};

// What every scenario kit shares is the assembly's kit (`T-024-02`): the route, who acts, the operator's key, fresh
// identifiers, the bounds and the prices, and the listing of an advertisement in Core's catalogue.
// Each test crate that mounts this kit uses its own share of these.
use rutent_scenarios::kit::list;
pub use rutent_scenarios::kit::price;
#[allow(unused_imports)]
pub use rutent_scenarios::kit::{
    AMOUNT, Counted as Ids, DECLARED, PlaceholderKey as TestKey, RESERVE, START, bank, bounds,
    core, customer, id, ledger, operator, tuple,
};
// The world's two ends ---------------------------------------------------------------------------------------------

/// The withdrawal's provider of the two-party world ([`World::two_parties`], `T-020-39`): a reserve whose ledger is
/// on the operator's public list, so another publisher's reserve can serve it too.
pub const TWO_PARTY_ORIGIN: &str = "sim-duo-in";
/// The deposit's provider of the two-party world: another publisher's reserve on [`TWO_PARTY_ORIGIN`]'s ledger, with a
/// bank of its own, so the order's route runs through two providers of two parties.
pub const TWO_PARTY_LAST: &str = "sim-duo-out";
/// [`TWO_PARTY_ORIGIN`]'s like on a public ledger of its own, declaring a public record: the withdrawal's provider of
/// [`World::two_parties_on_a_public_record`].
pub const TWO_PARTY_PROOF_ORIGIN: &str = "sim-duo-in-proof";
/// [`TWO_PARTY_LAST`]'s like on [`TWO_PARTY_PROOF_ORIGIN`]'s ledger: the deposit's provider there.
pub const TWO_PARTY_PROOF_LAST: &str = "sim-duo-out-proof";

thread_local! {
    /// The reserves the current world's route starts and ends at: [`RESERVE`] twice, unless [`World::two_parties`]
    /// set them. Each test builds its world first, and every world sets them anew, so a thread the test harness reuses
    /// carries nothing over.
    static ENDS: Cell<(&'static str, &'static str)> = const { Cell::new((RESERVE, RESERVE)) };
    /// How many worlds are alive on this thread: while one is, no world sets other ends than it holds
    /// ([`Alive::with`]).
    static LIVE: Cell<usize> = const { Cell::new(0) };
}

/// A live world's hold on the thread's ends. The ends are read from the thread, not carried by the world, so a second
/// world built while the first is alive with other ends would change the first's: it refuses instead
/// (`T-020-40`, the review of `T-020-39`'s low finding).
struct Alive;

impl Alive {
    /// Sets the thread's ends to `ends` for a world that lives until the guard drops.
    ///
    /// # Panics
    ///
    /// If a world is alive on this thread whose ends differ.
    fn with(ends: (&'static str, &'static str)) -> Self {
        let held = ENDS.with(Cell::get);
        assert!(
            LIVE.with(Cell::get) == 0 || held == ends,
            "a world with ends {ends:?} is built while one with ends {held:?} is alive: the kit keeps one pair of ends \
             per thread, so the first world's would change; drop it first"
        );
        ENDS.with(|e| e.set(ends));
        LIVE.with(|l| l.set(l.get() + 1));
        Alive
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        LIVE.with(|l| l.set(l.get().saturating_sub(1)));
    }
}

/// The reserve the current world's route starts at: its withdrawal's provider, the order's origin reserve.
pub fn origin_reserve() -> &'static str {
    ENDS.with(|e| e.get().0)
}

/// The reserve the current world's route ends at: its deposit's provider, the order's destination reserve.
pub fn last_reserve() -> &'static str {
    ENDS.with(|e| e.get().1)
}

/// The other party whose word confirms or declines a move's outcome: the route's last reserve where it isn't the
/// origin ([`World::two_parties`]), and otherwise [`OTHER_RESERVE`], a reserve the world installs beside the route.
pub fn second_reserve() -> &'static str {
    if last_reserve() != origin_reserve() {
        last_reserve()
    } else {
        OTHER_RESERVE
    }
}

/// The order.
pub const ORDER: &str = "ord-1";
/// The part.
pub const PART: &str = "p1";
/// The withdrawal's segment.
pub const WITHDRAWAL: &str = "p1-s1";
/// The deposit's segment.
pub const DEPOSIT: &str = "p1-s2";

// Core's clock, keys and identifiers --------------------------------------------------------------------------------

/// Core's clock, which a test moves.
pub struct TestClock(pub Cell<Reading>);

impl TestClock {
    pub fn at(seconds: u64) -> Self {
        Self(Cell::new(Reading::at(seconds)))
    }

    pub fn set(&self, seconds: u64) {
        self.0.set(Reading::at(seconds));
    }

    pub fn advance(&self, seconds: u64) {
        let now = self.0.get();
        self.0.set(Reading::at(now.seconds + seconds));
    }
}

impl Clock for TestClock {
    fn now(&self) -> Reading {
        self.0.get()
    }
}

// The log -----------------------------------------------------------------------------------------------------------

/// What the log does with the next append that matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It can't take it now: nothing is appended.
    Unavailable,
    /// It takes it, and its answer is lost: the caller sees `Unavailable`.
    LostAnswer,
    /// It answers with the receipt of the first effect it holds, as a log that mixed up its answers would: the
    /// entry is not appended.
    Replay,
    /// It refuses it: nothing is appended (`T-020-11`).
    Refuse,
}

/// Which entries a fault is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    /// Any effect.
    Effect,
    /// The effect of the segment named.
    EffectOf(&'static str),
    /// Any item handed over.
    HandOver,
    /// A segment's record, handed over.
    Record,
    /// A provider's result, as its stated entry.
    StatedResult,
    /// The operator's question, as its stated entry (`T-020-16`).
    StatedOperation,
    /// The result of the segment named, as its stated entry (`T-020-11`).
    StatedResultOf(&'static str),
    /// The input that binds a segment's provider.
    Bound,
    /// A result, once the log holds one already.
    LaterResult,
    /// An order's refusal.
    Refusal,
    /// A part's route recalculated (`T-020-10`).
    Recalculated,
    /// A part waiting at its floor (`T-020-10b`).
    FloorWait,
    /// A part declared stuck, or left no route (`T-020-11`).
    Stuck,
    /// A raise to the operator (`T-020-11`).
    Raise,
    /// A segment's graded evidence (`T-020-09`).
    Evidence,
    /// A segment's fee record (`T-020-09`).
    Fee,
    /// An order's `route_chosen` (`T-020-13`).
    Chosen,
    /// A part's `handed_on` (`T-020-13`).
    Handed,
    /// A part's `hand_on_taken_back` (`T-020-46`).
    TakenBack,
    /// A route handed on's `holding_withdrawal`, its start (`T-020-13`).
    Start,
    /// A provider's reliance on a judgement (`T-020-23`).
    Reliance,
    /// The result of any effect.
    EffectResult,
}

impl On {
    fn matches(self, entry: &Entry) -> bool {
        match (self, entry) {
            (On::Effect, Entry::Verified(v)) => matches!(v.what, What::Effect { .. }),
            (On::EffectOf(segment), Entry::Verified(v)) => matches!(&v.what,
                What::Effect { action: rutent_contracts::core_internal::Action::MoveValue { segment: s, .. }, .. }
                    if s.as_str() == segment),
            (On::EffectResult, Entry::Verified(v)) => matches!(v.what, What::Result { .. }),
            (On::HandOver, Entry::Verified(v)) => matches!(v.what, What::HandOver { .. }),
            (On::Record, Entry::Verified(v)) => matches!(
                v.what,
                What::HandOver {
                    item: rutent_contracts::core_internal::HandedOver::SegmentRecord { .. },
                    ..
                }
            ),
            (On::StatedResult, Entry::Stated(s)) => {
                s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE
            }
            (On::StatedOperation, Entry::Stated(s)) => {
                s.what.statement.as_str() == rutent_contracts::provider_role::OPERATION_SHAPE
            }
            (On::StatedResultOf(segment), Entry::Stated(s)) => {
                s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE
                    && s.about
                        .as_ref()
                        .and_then(|a| a.segment.as_ref())
                        .is_some_and(|g| g.as_str() == segment)
            }
            (On::Refusal, Entry::Verified(v)) => matches!(v.what, What::OrderRefusal { .. }),
            (On::Recalculated, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if matches!(input.observed, Observed::RouteRecalculated { .. })),
            (On::FloorWait, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if input.observed == Observed::WaitingAtFloor {}),
            (On::Bound, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if input.observed == Observed::ProviderBound {}),
            (On::Raise, Entry::Verified(v)) => matches!(v.what, What::Raise { .. }),
            (On::Stuck, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if matches!(input.observed,
                    Observed::StuckDeclared { .. } | Observed::NoRoute { .. })),
            (On::Evidence, Entry::Verified(v)) => matches!(v.what, What::Evidence { .. }),
            (On::Fee, Entry::Verified(v)) => matches!(v.what, What::Fee { .. }),
            (On::Handed, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if matches!(input.observed, Observed::HandedOn { .. })),
            (On::TakenBack, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if matches!(input.observed, Observed::HandOnTakenBack { .. })),
            (On::Start, Entry::Verified(v)) => matches!(v.what, What::HoldingWithdrawal { .. }),
            (On::Reliance, Entry::Verified(v)) => matches!(v.what, What::Reliance { .. }),
            (On::Chosen, Entry::Verified(v)) => matches!(&v.what,
                What::Input { input } if matches!(input.observed, Observed::RouteChosen { .. })),
            _ => false,
        }
    }
}

/// The log: every entry with the handle it came through. An equal entry appended again is one entry, with its first
/// receipt.
#[derive(Default)]
pub struct TestLog {
    /// The places whose stated entries have a receipt of the entry as the real log records it, attributed, and so not
    /// the digest of the entry as handed in (`T-020-16`). None by default: this log answers before it attributes.
    pub attributed: std::ops::Range<usize>,
    /// From this place on, the history Core is handed ([`Core::recorded`]) reads each stated entry as it came: its
    /// maker only claimed, no key behind it (`T-020-53`).
    pub claimed_only_from: Option<usize>,
    pub entries: Vec<(Entry, Through)>,
    pub faults: VecDeque<(On, Fault)>,
    /// Holds a `reliance` to the log's own row, `reliance-names-its-judges-statement`, as far as this log can: it
    /// refuses one whose judgement is no stated entry it holds, or was claimed by another than its judge
    /// (`T-020-23`). `Core::admitted` holds the whole row on the finished history.
    pub guards_reliance: bool,
    /// How many times a `reliance` was offered to the log, whether or not it was new to it (`T-020-23`): the log
    /// keeps an equal entry once, so its entries alone can't tell a writer that wrote once from one that wrote twice.
    pub reliance_appends: usize,
}

impl TestLog {
    fn take(&mut self, entry: &Entry, through: Through) -> Result<Receipt, AppendFailure> {
        entry.check().map_err(AppendFailure::Refused)?;
        let results = self
            .entries
            .iter()
            .filter(
                |(e, _)| matches!(e, Entry::Verified(v) if matches!(v.what, What::Result { .. })),
            )
            .count();
        let later_result = matches!(entry, Entry::Verified(v) if matches!(v.what, What::Result { .. }))
            && results > 0;
        let fault = match self.faults.front() {
            Some((On::LaterResult, fault)) if later_result => {
                let fault = *fault;
                self.faults.pop_front();
                Some(fault)
            }
            Some((on, fault)) if on.matches(entry) => {
                let fault = *fault;
                self.faults.pop_front();
                Some(fault)
            }
            _ => None,
        };
        if On::Reliance.matches(entry) {
            self.reliance_appends += 1;
        }
        if self.guards_reliance
            && let Entry::Verified(v) = entry
            && let What::Reliance {
                judgement, judge, ..
            } = &v.what
        {
            let held = usize::try_from(judgement.index.get())
                .ok()
                .and_then(|i| self.entries.get(i));
            let by_judge = matches!(held, Some((Entry::Stated(s), _))
                if s.attribution.maker().acts == *judge);
            if !by_judge {
                return Err(AppendFailure::Refused(
                    rutent_contracts::core_internal::Violation(
                        "a reliance names a stated judgement of this log",
                    ),
                ));
            }
        }
        if fault == Some(Fault::Unavailable) {
            return Err(AppendFailure::Unavailable);
        }
        if fault == Some(Fault::Refuse) {
            return Err(AppendFailure::Refused(
                rutent_contracts::core_internal::Violation("the test log refuses it"),
            ));
        }
        if fault == Some(Fault::Replay) {
            let (index, first) = self
                .entries
                .iter()
                .enumerate()
                .find(|(_, (e, _))| On::Effect.matches(e))
                .expect("an effect to replay");
            return Ok(receipt_of(&self.attributed, index, &first.0));
        }
        let index = match self.entries.iter().position(|(e, _)| e == entry) {
            Some(index) => index,
            None => {
                self.entries.push((entry.clone(), through));
                self.entries.len() - 1
            }
        };
        if fault == Some(Fault::LostAnswer) {
            return Err(AppendFailure::Unavailable);
        }
        Ok(receipt_of(&self.attributed, index, entry))
    }

    /// The receipt this log gave the entry at `index` (`T-020-10`: an order's history resumed from the log).
    /// From now, the receipts of stated entries are of the entry as recorded, attributed.
    pub fn attribute_from_now(&mut self) {
        self.attributed = self.entries.len()..usize::MAX;
    }

    /// From now, the log leaves stated entries unattributed: their receipts are of the entry as handed in.
    pub fn stop_attributing(&mut self) {
        self.attributed.end = self.entries.len();
    }

    /// From now, the history Core is handed reads each stated entry appended as claimed only, its maker unverified.
    pub fn claim_only_from_now(&mut self) {
        self.claimed_only_from = Some(self.entries.len());
    }

    pub fn receipt_at(&self, index: usize) -> Receipt {
        receipt_of(&self.attributed, index, &self.entries[index].0)
    }

    /// Every verified entry's `what`, with its place.
    pub fn records(&self) -> Vec<(usize, &What)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, (e, _))| match e {
                Entry::Verified(v) => Some((i, &v.what)),
                Entry::Stated(_) => None,
            })
            .collect()
    }

    /// Every verified entry's `what` and outcome.
    pub fn verified(&self) -> Vec<&VerifiedEntry> {
        self.entries
            .iter()
            .filter_map(|(e, _)| match e {
                Entry::Verified(v) => Some(v),
                Entry::Stated(_) => None,
            })
            .collect()
    }

    /// Every input the segments recorded, as the state machine reads it.
    pub fn inputs(&self) -> Vec<&RecordedInput> {
        self.verified()
            .into_iter()
            .filter_map(|v| match &v.what {
                What::Input { input } => Some(input),
                _ => None,
            })
            .collect()
    }

    pub fn count(&self, pick: impl Fn(&What) -> bool) -> usize {
        self.verified().iter().filter(|v| pick(&v.what)).count()
    }
}

fn receipt_of(attributed: &std::ops::Range<usize>, index: usize, entry: &Entry) -> Receipt {
    let attributed = match entry {
        Entry::Stated(s) if attributed.contains(&index) => {
            let mut s = s.clone();
            s.attribution = rutent_contracts::core_internal::Attribution::Verified {
                who: s.attribution.maker().clone(),
            };
            Entry::Stated(s)
        }
        other => other.clone(),
    };
    let bytes = canonicalize(&serde_json::to_vec(&attributed).unwrap()).unwrap();
    Receipt {
        log: id("log-1"),
        index: SafeInteger::try_from(index as u64).unwrap(),
        entry: digest(&sha256(&bytes)),
    }
}

pub fn digest(hex: &str) -> Digest {
    serde_json::from_value(json!({ "algorithm": "sha-256", "value": hex })).unwrap()
}

/// Orchestration's handle on the shared log.
pub struct General(pub Rc<RefCell<TestLog>>);

impl Log for General {
    fn append(&mut self, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
        self.0.borrow_mut().take(entry.entry(), Through::General)
    }
}

/// The log's history, as a confirmation reads it (`T-020-49`): each entry with the receipt this log gave it.
impl rutent_core_orch::segments::lifecycle::Journal for General {
    fn history(&self) -> rutent_contracts::core_internal::Frozen<(Receipt, Entry)> {
        let log = self.0.borrow();
        log.entries
            .iter()
            .enumerate()
            .map(|(at, (entry, _))| (receipt_of(&log.attributed, at, entry), entry.clone()))
            .collect::<Vec<_>>()
            .into()
    }
}

// The evidence store ------------------------------------------------------------------------------------------------

/// The evidence store's stand-in: each statement's bytes, by the place they were kept at. A clone shares them, so a
/// stand-in mover keeps what it states where the log's replay reads it (`T-020-30`).
#[derive(Default, Clone)]
pub struct Store {
    pub kept: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl Evidence for Store {
    fn keep(&mut self, received: &[u8]) -> Result<Kept, AppendFailure> {
        let mut kept = self.kept.borrow_mut();
        kept.push(received.to_vec());
        Ok(Kept {
            commitment: commitment(kept.len() - 1),
            restates: None,
        })
    }

    fn fetch(&mut self, _: &ReadCheck) -> Result<Fetched, AppendFailure> {
        Ok(Fetched::Erased)
    }
}

fn commitment(place: usize) -> Digest {
    digest(&format!("{place:064x}"))
}

impl Store {
    /// The bytes kept behind `wanted`, as the log reads them (`T-020-46`).
    pub fn bytes_behind(&self, wanted: &Digest) -> Option<Vec<u8>> {
        let kept = self.kept.borrow();
        (0..kept.len())
            .find(|i| &commitment(*i) == wanted)
            .map(|i| kept[i].clone())
    }
}

/// What a restarted Core reads beside the kit's log: the kit's decision records and the bytes its store keeps.
struct Reopened<'a> {
    records: Vec<DecisionRecord>,
    store: &'a Store,
}

impl rutent_core_orch::segments::Reopening for Reopened<'_> {
    fn record(&self, id: &Id) -> Option<DecisionRecord> {
        self.records.iter().find(|r| r.record_id() == id).cloned()
    }
    fn kept(&mut self, commitment: &Digest) -> Option<Vec<u8>> {
        self.store.bytes_behind(commitment)
    }
}

/// Core's record of its hand-ons lost to a restart and rebuilt from the kit's log (`HandOn::reopened`, `T-020-46`).
pub fn reopen_hand_on(core: &Core) -> rutent_core_orch::hand_on::HandOn {
    let history = handing::recorded_with_receipts(core);
    let mut reading = Reopened {
        records: vec![core.record.clone()],
        store: &core.store,
    };
    rutent_core_orch::hand_on::HandOn::reopened(&history, &core.segments, &mut reading)
}

/// Core's segments and value in flight lost to a restart and rebuilt from the kit's log (`Segments::reopened`,
/// `T-020-46`): the decision records are the kit's chosen record and `others`, the kept bytes the kit's store's.
pub fn reopen_segments(core: &mut Core, catalogue: &Catalogue, others: &[DecisionRecord]) {
    let mut records = vec![core.record.clone()];
    records.extend(others.iter().cloned());
    reopen_segments_reading(core, catalogue, records);
}

/// [`reopen_segments`], reading back only `records` of the decision records Core signed (`T-020-46`): a segment
/// whose record isn't among them can't be read back.
pub fn reopen_segments_reading(
    core: &mut Core,
    catalogue: &Catalogue,
    records: Vec<DecisionRecord>,
) {
    let history = handing::recorded_with_receipts(core);
    reopen_segments_over(core, catalogue, records, &history);
}

/// [`reopen_segments_reading`], over `history` as the log it reads back.
pub fn reopen_segments_over(
    core: &mut Core,
    catalogue: &Catalogue,
    records: Vec<DecisionRecord>,
    history: &[(Receipt, Entry)],
) {
    let mut reading = Reopened {
        records,
        store: &core.store,
    };
    let mut exposures = Exposures::new();
    core.segments = Segments::reopened(
        &*core.clock,
        catalogue,
        history,
        &mut reading,
        &mut exposures,
    );
    core.exposures = exposures;
}

// Policy ------------------------------------------------------------------------------------------------------------

/// Policy's handle on the shared log.
pub struct PolicyPath(pub Rc<RefCell<TestLog>>);

impl PolicyLog for PolicyPath {
    fn append_decision(&mut self, entry: &DecisionEntry) -> Result<Receipt, AppendFailure> {
        self.0
            .borrow_mut()
            .take(&Entry::Verified(entry.entry().clone()), Through::Policy)
    }
}

/// Policy's read of the log, on its own handle: the authorisations the log holds as permitted, so the engine's register
/// is the log's (`T-021-04`).
impl rutent_core_authz::funds::Recorded for PolicyPath {
    fn permitted(&mut self) -> Result<Vec<Authorisation>, rutent_core_authz::funds::ReadFailure> {
        let log = self.0.borrow();
        Ok(rutent_core_authz::funds::permitted_in(
            log.entries.iter().map(|(entry, _)| entry),
        ))
    }

    fn charged(
        &mut self,
    ) -> Result<Vec<rutent_core_authz::parties::Counted>, rutent_core_authz::funds::ReadFailure>
    {
        let log = self.0.borrow();
        Ok(rutent_core_authz::parties::charged_in(
            log.entries.iter().map(|(entry, _)| entry),
        ))
    }

    fn part_of(
        &mut self,
        order: &Id,
        segment: &Id,
    ) -> Result<Option<Id>, rutent_core_authz::funds::ReadFailure> {
        let log = self.0.borrow();
        Ok(rutent_core_authz::funds::part_in(
            log.entries.iter().map(|(entry, _)| entry),
            order,
            segment,
        ))
    }

    fn registered(
        &mut self,
    ) -> Result<rutent_core_authz::session::Registered, rutent_core_authz::funds::ReadFailure> {
        let log = self.0.borrow();
        Ok(rutent_core_authz::session::registered_in(
            log.entries.iter().map(|(entry, _)| entry),
        ))
    }
}

/// Policy's read of a stuck order's steps, each entry with the receipt the log gave it (`T-021-06`).
impl rutent_core_authz::stuck::Receipted for PolicyPath {
    fn receipted(
        &mut self,
    ) -> Result<
        rutent_contracts::core_internal::Frozen<(Receipt, Entry)>,
        rutent_core_authz::funds::ReadFailure,
    > {
        let log = self.0.borrow();
        Ok((0..log.entries.len())
            .map(|i| (log.receipt_at(i), log.entries[i].0.clone()))
            .collect::<Vec<_>>()
            .into())
    }
}

/// The deployment's policy: permits whatever the fixed rules let through, or refuses everything with `refuse`.
pub struct Deployment_ {
    pub refuse: Rc<Cell<Option<RefusalClass>>>,
}

impl authz::Policy for Deployment_ {
    fn needs(&mut self, _: authz::Asked<'_>) -> Reply<Vec<Need>> {
        Reply::Given(Vec::new())
    }

    fn rule(&mut self, _: authz::Asked<'_>, _: &[Input]) -> Reply<Ruling> {
        Reply::Given(match self.refuse.get() {
            Some(class) => Ruling::Refuse(class),
            None => Ruling::Permit,
        })
    }
}

thread_local! {
    /// Whether this test's register lists Core's actor for reading private nodes' records ([`list_node_record_reads`]).
    static NODE_RECORD_READS: Cell<bool> = const { Cell::new(false) };
}

/// This test's register lists Core's actor for reading private nodes' records (`T-020-58`): its gradings' reads are then
/// permitted and taken as effects. Off by default, so a test that doesn't ask finds them refused, as the kit always did.
pub fn list_node_record_reads() {
    NODE_RECORD_READS.with(|r| r.set(true));
}

/// The deployment's registers, as the policy engine asks them: which actor acts for which party
/// (`Source::ActsFor`), which actor holds which permission (`Source::Permissions`: Core's actor carries the user's
/// authorisation onward, the operator's login promotes a staged release and reads an order's state and age), whose
/// order this is (the customer is the requester of every order the kit seeds, and its party of [`ORDER`]), and which
/// provider a segment ran at: every segment the kit's routes run is the reserve's (`T-020-11`).
pub struct Register;

impl authz::Sources for Register {
    fn supply(&mut self, need: &Need) -> Reply<Said> {
        let yes = |b: bool| Reply::Given(if b { Said::Yes } else { Said::No });
        match &need.from {
            authz::Source::ActsFor {
                acts,
                party,
                kind,
                role,
            } => {
                let listed = [
                    core(),
                    customer(),
                    operator(),
                    provider_desk(),
                    other_provider_desk(),
                ];
                match listed.iter().find(|a| &a.acts == acts) {
                    Some(actor) => {
                        yes(&actor.party == party && &actor.kind == kind && &actor.role == role)
                    }
                    None => Reply::Missing,
                }
            }
            // The payer's account at the reserve, the customer's, which every order the kit seeds names as its origin
            // account: policy holds it to the payer's (`T-021-04`).
            authz::Source::Account(account) => {
                yes(account.as_str() == "acct-1" && need.input == customer().party)
            }
            authz::Source::Permissions { permission, .. } => yes(match permission {
                Permission::CarryOnward => need.input == core().acts,
                // Core's actor carries the operator's standing permission to read a private node's record onward
                // (`T-020-58`) only in a test that lists it ([`list_node_record_reads`]).
                Permission::ReadNodeRecord => {
                    NODE_RECORD_READS.with(Cell::get) && need.input == core().acts
                }
                Permission::Change(CatalogueChange::Promote | CatalogueChange::MarkStale)
                | Permission::ReadOrderState => need.input == operator().acts,
                _ => false,
            }),
            // The deployment operator's logins (`T-021-15`): a catalogue change is held to one, as the assembly's
            // registers answer it.
            authz::Source::OfOperator => yes(need.input == operator().acts),
            authz::Source::OrderParties(order) => {
                yes(order.as_str() == ORDER && need.input == customer().party)
            }
            authz::Source::SegmentProvider { .. } => {
                yes(need.input.as_str() == origin_reserve()
                    || need.input.as_str() == last_reserve())
            }
            // The customer authorises each order the kit seeds through the engine (`T-021-04`).
            authz::Source::Requester(_) => yes(need.input == customer().party),
            // The kit registers no holding account at any node: nothing is said of one (`T-021-16`).
            authz::Source::HoldingAccount { .. } => Reply::Missing,
            _ => Reply::Missing,
        }
    }
}

/// Policy: the policy engine itself, its fixed rules first, over the deployment's policy and registers, appending
/// each decision through policy's handle before it answers. What it was asked is kept.
pub struct Policy {
    engine: Engine<PolicyPath, Deployment_, Register>,
    refuse: Rc<Cell<Option<RefusalClass>>>,
    pub asked: Vec<DecisionRequest>,
}

impl Policy {
    pub fn new(log: Rc<RefCell<TestLog>>) -> Self {
        let refuse = Rc::new(Cell::new(None));
        let mut engine = Engine::with_policy(
            PolicyPath(log),
            Deployment_ {
                refuse: Rc::clone(&refuse),
            },
            Register,
        );
        // Put together over its log, as every engine is (`T-021-17`).
        engine.reopen();
        Self {
            engine,
            refuse,
            asked: Vec::new(),
        }
    }

    /// From now on, the deployment's policy refuses with `class`.
    pub fn refuse(&self, class: RefusalClass) {
        self.refuse.set(Some(class));
    }

    /// The deployment's switch, to refuse from within a run and permit again after it (`T-020-11`).
    pub fn refuser(&self) -> Rc<Cell<Option<RefusalClass>>> {
        Rc::clone(&self.refuse)
    }
}

impl Decisions for Policy {
    fn decide(&mut self, request: &DecisionRequest) -> Result<Decision, AppendFailure> {
        self.asked.push(request.clone());
        self.engine.decide(request)
    }
}

impl Authorisations for Policy {
    fn authorise(&mut self, authorisation: &Authorisation) -> Result<Decision, AppendFailure> {
        self.engine.authorise(authorisation)
    }
}

impl Reads for Policy {
    fn check_read(&mut self, check: &ReadCheck) -> Result<ReadAnswer, AppendFailure> {
        self.engine.check_read(check)
    }

    fn grant_permission(&mut self, change: &PermissionChange) -> Result<Decision, AppendFailure> {
        self.engine.grant_permission(change)
    }

    fn revoke_permission(&mut self, change: &PermissionChange) -> Result<Decision, AppendFailure> {
        self.engine.revoke_permission(change)
    }
}

// Who acts, besides the shared kit's -----------------------------------------------------------------------------

/// The reserve's own desk, a person acting for the reserve: the provider of every segment the kit's routes run
/// (`T-020-11`).
pub fn provider_desk() -> Actor {
    Actor {
        party: id(RESERVE),
        acts: id("sim-reserve-a-desk"),
        role: Role::Provider,
        kind: ActorKind::Person,
    }
}

/// Another provider's desk, which ran no segment of the kit's routes (`T-020-11`).
pub fn other_provider_desk() -> Actor {
    Actor {
        party: id("sim-reserve-b"),
        acts: id("sim-reserve-b-desk"),
        role: Role::Provider,
        kind: ActorKind::Person,
    }
}

// The fleet and its catalogue ---------------------------------------------------------------------------------------

/// A deadline short enough that silence is quick.
pub const DEADLINE: Duration = Duration::from_secs(2);

/// The simulated providers, and a catalogue of their advertisements as the operator lists them.
pub struct World {
    pub fleet: Fleet,
    pub catalogue: Catalogue,
    pub installed: Vec<Installed>,
    /// What Core's side of a holdout world speaks: the current version, the fleet's the old one still in force.
    core_context: Option<SuiteContext>,
    /// Holds the thread's ends for as long as this world lives.
    _alive: Alive,
}

impl World {
    /// The world whose order involves a second party (`T-020-39`, reused by `T-020-40`): two reserves of two
    /// publishers on one public ledger, [`TWO_PARTY_ORIGIN`] and [`TWO_PARTY_LAST`]; the order's route withdraws at the
    /// first and deposits at the second, so each is a provider of a segment on a route the order was given, and the
    /// second's word is a party's word about the order however the route ends.
    pub fn two_parties() -> Self {
        Self::built(
            &[TWO_PARTY_ORIGIN, TWO_PARTY_LAST],
            (TWO_PARTY_ORIGIN, TWO_PARTY_LAST),
        )
    }

    /// [`World::two_parties`], its withdrawal's provider [`TWO_PARTY_PROOF_ORIGIN`], which declares a public record.
    pub fn two_parties_on_a_public_record() -> Self {
        Self::built(
            &[TWO_PARTY_PROOF_ORIGIN, TWO_PARTY_PROOF_LAST],
            (TWO_PARTY_PROOF_ORIGIN, TWO_PARTY_PROOF_LAST),
        )
    }

    pub fn of(reserves: &[&str]) -> Self {
        let first: &'static str = match reserves.first() {
            Some(&r) if r == RESERVE => RESERVE,
            Some(&r) if r == TWO_PARTY_ORIGIN => TWO_PARTY_ORIGIN,
            Some(&r) => Box::leak(r.to_owned().into_boxed_str()),
            None => RESERVE,
        };
        Self::built(reserves, (first, first))
    }

    /// [`World::two_parties`], its providers holdouts: they speak protocol `old` and take the current version's
    /// operations, and the catalogue reads `old` until `cutover` seconds from [`START`] (`REQ-PRT-4`, `T-020-54`).
    pub fn two_parties_holding_out(old: &str, cutover: u64) -> Self {
        Self::built_under(
            &[TWO_PARTY_ORIGIN, TWO_PARTY_LAST],
            (TWO_PARTY_ORIGIN, TWO_PARTY_LAST),
            Some((old, cutover)),
        )
    }

    fn built(reserves: &[&str], ends: (&'static str, &'static str)) -> Self {
        Self::built_under(reserves, ends, None)
    }

    fn built_under(
        reserves: &[&str],
        ends: (&'static str, &'static str),
        holdout: Option<(&str, u64)>,
    ) -> Self {
        let alive = Alive::with(ends);
        let mut fleet = match holdout {
            None => Fleet::new(DEADLINE),
            Some((old, _)) => {
                let mut context = SuiteContext::default();
                context.older_versions = vec![(
                    context.protocol_version.clone(),
                    "9999-12-31T23:59:59Z".to_owned(),
                )];
                context.protocol_version = old.to_owned();
                Fleet::with_context(DEADLINE, context)
            }
        };
        let context = fleet.context().clone();
        let mut catalogue = Catalogue::new();
        match holdout {
            None => catalogue.set_context(context.deployment.clone(), &context.protocol_version),
            Some((old, cutover)) => {
                catalogue.set_context(
                    context.deployment.clone(),
                    rutent_contracts::provider_role::VERSION,
                );
                catalogue.set_cutover(old, &Instant(START + cutover).rfc3339().unwrap());
            }
        }
        let mut installed = Vec::new();
        for reserve in reserves {
            let spec = Spec::of(SimRole::Reserve, reserve);
            let done = fleet.install(spec);
            list(&mut catalogue, &done);
            installed.push(done);
        }
        // What the routing's questions left behind is not the segments'.
        let _ = fleet.platform.take_events();
        let core_context = holdout.map(|(old, cutover)| {
            let mut core_side = context.clone();
            core_side.protocol_version = rutent_contracts::provider_role::VERSION.to_owned();
            core_side.older_versions =
                vec![(old.to_owned(), Instant(START + cutover).rfc3339().unwrap())];
            core_side
        });
        World {
            fleet,
            catalogue,
            installed,
            core_context,
            _alive: alive,
        }
    }

    pub fn context(&self) -> SuiteContext {
        self.core_context
            .clone()
            .unwrap_or_else(|| self.fleet.context().clone())
    }
}

// The route --------------------------------------------------------------------------------------------------------

/// The route the router chooses for [`AMOUNT`] from `reserve`'s bank network back to it, through its ledger: its
/// withdrawal and its deposit, confirmed by the reserve's own dry runs.
pub fn chosen_route(world: &mut World, clock: &TestClock) -> DecisionRecord {
    let context = world.context();
    let bounds = bounds(&context);
    let (first, last) = (origin_reserve(), last_reserve());
    let withdrawal = tuple(first, bank(first), ledger(first));
    let deposit = tuple(last, ledger(first), bank(last));
    let prices = [price(withdrawal.clone()), price(deposit.clone())];
    let exposures = Exposures::new();
    let releases = Releases::new();
    let snapshots = Snapshots::new(&world.catalogue, clock, &exposures, &releases);
    let request = |round: Value, request_id: &str| -> Request {
        serde_json::from_value(json!({
            "request_id": request_id,
            "round": round,
            "from": bank(first),
            "to": bank(last),
            "amount": AMOUNT,
            "objective": { "kind": "lowest_total_cost" },
        }))
        .unwrap()
    };
    // The shortlist is taken before the reserve's dry runs are made, and the choice after.
    let started = clock.now().seconds;
    clock.set(started - 7_200);
    let shortlist = snapshots
        .form(&Ask {
            snapshot_id: "snap-1",
            bounds: &bounds,
            prices: &prices,
            statements: &[],
        })
        .expect("a shortlist snapshot");
    let shortlist = RouteFinder::route(
        &request(json!({ "kind": "shortlist" }), "req-shortlist"),
        &shortlist.snapshot,
        &bounds,
    );
    shortlist.check().expect("a shortlist record");
    // The reserve's dry runs, as the routing asks them.
    let dry = |world: &mut World, kind: &str, transaction: &str, from: Value, to: Value| {
        let provider = if kind == "withdrawal" { first } else { last };
        let mut statement = json!({
            "kind": kind,
            "transaction": transaction,
            "provider": provider,
            "asset": "COP",
            "amount": AMOUNT,
            "dry_run": true,
        });
        if kind == "withdrawal" {
            statement["inputs"] = json!({ "payer.bank_account": "acct-1" });
            statement["session"] = context.session.clone().into();
            statement["origin"] = from["node"].clone();
            statement["destination"] = to["node"].clone();
        } else {
            statement["inputs"] = json!({ "beneficiary.bank_account": "acct-2" });
            statement["origin"] = from["node"].clone();
            statement["destination"] = to["node"].clone();
        }
        let operation = rutent_conformance::sim::operation(&context, statement);
        match world.fleet.handle(provider, &operation) {
            Handled::Answered(result) => serde_json::to_vec(&*result).unwrap(),
            Handled::Refused(why) => panic!("the dry run was refused: {why:?}"),
        }
    };
    let statements = vec![
        Received {
            tuple: withdrawal.clone(),
            asked: Asked::DryRun {
                amount_in: PositiveAmount::new(
                    rutent_contracts::router_api::Amount::new(AMOUNT).unwrap(),
                )
                .unwrap(),
            },
            bytes: dry(world, "withdrawal", "tx-dry-w", bank(first), ledger(first)),
        },
        Received {
            tuple: deposit.clone(),
            asked: Asked::DryRun {
                amount_in: PositiveAmount::new(
                    rutent_contracts::router_api::Amount::new(AMOUNT).unwrap(),
                )
                .unwrap(),
            },
            bytes: dry(world, "deposit", "tx-dry-d", ledger(first), bank(last)),
        },
    ];
    let _ = world.fleet.platform.take_events();
    clock.set(started);
    let snapshots = Snapshots::new(&world.catalogue, clock, &exposures, &releases);
    let choice = snapshots
        .form(&Ask {
            snapshot_id: "snap-2",
            bounds: &bounds,
            prices: &prices,
            statements: &statements,
        })
        .expect("a choice snapshot");
    assert!(
        choice.refused.is_empty(),
        "{:?}",
        choice
            .refused
            .iter()
            .map(|r| (&r.reason, String::from_utf8_lossy(&r.bytes).into_owned()))
            .collect::<Vec<_>>()
    );
    let record = RouteFinder::route(
        &request(
            json!({ "kind": "choice", "refines": {
                "request_id": "req-shortlist",
                "taken_at": shortlist.snapshot.taken_at,
            }}),
            "req-choice",
        ),
        &choice.snapshot,
        &bounds,
    );
    record.check().expect("a choice record");
    assert!(
        record.chosen().is_some(),
        "the router chose a route: {:?}",
        record
            .candidates()
            .iter()
            .map(|c| &c.dropped)
            .collect::<Vec<_>>()
    );
    record
}

// The order, as the log holds it before its segments run ------------------------------------------------------------

/// What the route ends at.
pub fn route_end() -> RouteEnd {
    RouteEnd {
        destination: Destination {
            reserve: id(last_reserve()),
            node: OuterNode {
                network: format!("{}-bank", last_reserve()),
            },
            account: id("acct-2"),
        },
        to_asset: Denomination {
            id: "COP".into(),
            decimals: 2,
        },
        delivers: rutent_contracts::router_api::Amount::new(AMOUNT).unwrap(),
    }
}

/// An order, as the tests name it and its segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub order: String,
    pub withdrawal: String,
    pub deposit: String,
}

impl Named {
    /// The order every test runs: [`ORDER`], [`WITHDRAWAL`] and [`DEPOSIT`].
    pub fn first() -> Self {
        Named {
            order: ORDER.into(),
            withdrawal: WITHDRAWAL.into(),
            deposit: DEPOSIT.into(),
        }
    }

    /// Another order, `n`, over the same route.
    pub fn another(n: u8) -> Self {
        Named {
            order: format!("ord-{n}"),
            withdrawal: format!("p1-s1-of-{n}"),
            deposit: format!("p1-s2-of-{n}"),
        }
    }

    pub fn authorisation(&self) -> String {
        format!("auth-{}", self.order)
    }
}

/// The plan of the order's one part.
pub fn plan(record: &DecisionRecord) -> PartPlan {
    plan_of(record, &Named::first())
}

/// The plan of `named`'s one part.
pub fn plan_of(record: &DecisionRecord, named: &Named) -> PartPlan {
    let operations = &record.chosen().unwrap().parts[0].operations;
    let ids = [named.withdrawal.as_str(), named.deposit.as_str()];
    PartPlan {
        part_id: stm::Id::new(PART).unwrap(),
        segments: operations
            .iter()
            .zip(ids)
            .map(|(o, s)| SegmentPlan {
                segment_id: stm::Id::new(s).unwrap(),
                provider: stm::Id::new(o.provider.as_str()).unwrap(),
                kind: o.kind,
                from: o.from.clone(),
                to: o.to.clone(),
            })
            .collect(),
    }
}

/// The `route_chosen` input the order was opened by.
pub fn route_chosen(record: &DecisionRecord) -> RecordedInput {
    route_chosen_of(record, &Named::first())
}

/// The `route_chosen` input `named` was opened by.
pub fn route_chosen_of(record: &DecisionRecord, named: &Named) -> RecordedInput {
    RecordedInput {
        record_id: stm::RecordId::new(format!("rec-chosen-{}", named.order)).unwrap(),
        recorded_at: stm::Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap(),
        time_source: stm::Id::new("core_clock").unwrap(),
        source: Source {
            kind: SourceKind::Customer,
            id: stm::Id::new("user-1").unwrap(),
        },
        standing: Standing::Stated,
        subject: Subject {
            order: stm::Id::new(named.order.as_str()).unwrap(),
            part: None,
            segment: None,
        },
        observed: Observed::RouteChosen {
            decision_record: stm::Id::new(record.record_id().as_str()).unwrap(),
            parts: vec![plan_of(record, named)],
            handed_on_from: None,
        },
    }
}

/// The second part of a split order (`T-020-10`): the same route as [`PART`], under its own segment ids.
pub const SECOND_PART: &str = "p2";
/// The second part's withdrawal.
pub const SECOND_WITHDRAWAL: &str = "p2-s1";
/// The second part's deposit.
pub const SECOND_DEPOSIT: &str = "p2-s2";

/// The `route_chosen` input of `named` split in two parts over the same route, [`PART`] and [`SECOND_PART`]
/// (`T-020-10`). The router never splits, so the kit does.
pub fn route_chosen_split(record: &DecisionRecord, named: &Named) -> RecordedInput {
    let mut chosen = route_chosen_of(record, named);
    let Observed::RouteChosen { parts, .. } = &mut chosen.observed else {
        unreachable!("a route chosen");
    };
    let mut second = parts[0].clone();
    second.part_id = stm::Id::new(SECOND_PART).unwrap();
    for (segment, id) in second
        .segments
        .iter_mut()
        .zip([SECOND_WITHDRAWAL, SECOND_DEPOSIT])
    {
        segment.segment_id = stm::Id::new(id).unwrap();
    }
    parts.push(second);
    chosen
}

/// Appends what the log holds of the order before its segments run: the authorisation, the deposit's arrival at the
/// origin reserve, on the reserve's report to the operator's question, the acceptance (an automatic deposit's, which
/// needs no yes and rests on that arrival), the router's decision record and the route chosen. The authorisation is
/// the customer's, given through `policy`, so the engine holds the order's moves to it (`T-021-04`).
pub fn seed(
    log: &Rc<RefCell<TestLog>>,
    policy: &mut Policy,
    store: &mut Store,
    record: &DecisionRecord,
    operator: &Actor,
) {
    seed_order(log, policy, store, record, &Named::first(), operator);
}

/// A stated entry of `bytes`, kept in `store`, claimed by `maker`, unverified, about `order` and `transaction`.
fn stated_seed(
    store: &mut Store,
    bytes: Vec<u8>,
    maker: Actor,
    order: &Id,
    transaction: &str,
) -> Entry {
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    let kept = store.keep(&bytes).unwrap();
    serde_json::from_value(json!({
        "kind": "stated",
        "attribution": { "signature": "unverified", "claimed_by": maker },
        "what": { "statement": value["shape"] },
        "when": { "at": value["made_at"], "source": "party_stated" },
        "received_at": value["made_at"],
        "outcome": { "status": "stated" },
        "signed_with": { "scheme": "ed25519", "key": value["signature"]["key"] },
        "commitment": kept.commitment,
        "about": { "order": order, "transaction": transaction },
    }))
    .unwrap()
}

/// An envelope of `shape` made by `maker` at the start, around `body`, unsigned.
fn seed_envelope(shape: &str, maker: &str, body: Value) -> Value {
    json!({
        "deployment": SuiteContext::default().deployment,
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": shape,
        "maker": maker,
        "made_at": Instant(START).rfc3339().unwrap(),
        "signature": { "scheme": "ed25519", "key": "", "value": "" },
        "statement": body,
    })
}

/// A second simulated reserve, of another party: installed beside [`RESERVE`] where a move's outcome is reported
/// and confirmed, so its two results are by two makers the catalogue knows, neither the operator.
pub const OTHER_RESERVE: &str = "sim-reserve-b";

/// Two results about the current order through `transaction`, and about `segment` where one is named, made at Core's
/// clock now and appended to the log now: [`RESERVE`]'s and [`OTHER_RESERVE`]'s, each signed with its maker's
/// statements key, so the log verifies each. A move's outcome is reported and confirmed on two such results, which
/// follow the move, by two providers' parties (`outcome-confirmation-cites-verified-evidence`,
/// `outcome-confirmation-rests-on-its-report`). The world must have [`OTHER_RESERVE`] installed.
pub fn results_after_the_move(
    core: &mut Core,
    segment: Option<&str>,
    transaction: &str,
) -> (Receipt, Receipt) {
    let order = id(&core.named.order);
    let receipts = stated_results(
        core,
        &order,
        segment,
        transaction,
        &[origin_reserve(), second_reserve()],
    );
    (receipts[0].clone(), receipts[1].clone())
}

/// A stuck decision's evidence: the digest of a statement by the order's own provider ([`origin_reserve()`], a party
/// to it), about the current order, made at Core's clock now, signed with its statements key and appended to the log
/// now after the operator's question it answers, so the log verifies its maker (`T-020-53`: a digest the log holds
/// no statement for is refused). Each call states anew, under a transaction of its own.
pub fn own_evidence(core: &mut Core) -> Vec<Digest> {
    let transaction = format!("tx-evidence-{}", core.log.borrow().entries.len());
    let order = id(&core.named.order);
    // Under the operator's question about it, which a provider's result must follow.
    let receipt = stated_results(core, &order, None, &transaction, &[origin_reserve()]).remove(0);
    let at = usize::try_from(u64::from(receipt.index)).expect("a place");
    match &core.log.borrow().entries[at].0 {
        Entry::Stated(s) => vec![s.commitment.clone()],
        other => panic!("a statement: {other:?}"),
    }
}

/// `maker`'s result about the current order through `transaction`, naming no segment, made at Core's clock now and
/// appended to the log now: with no question of the operator's beside it, since a move's own mover has asked it
/// (`T-020-16`). Another provider's statement that backs a confirmation of the move's outcome.
pub fn result_without_a_question(core: &mut Core, maker: &str, transaction: &str) -> Receipt {
    let order = id(&core.named.order);
    stated_results_asking(core, &order, None, transaction, &[maker], false)[0].clone()
}

/// Each of `makers`' results about `order` through `transaction`, and about `segment` where one is named, signed
/// with its statements key, made at Core's clock now and appended to the log now, after the operator's question
/// under that transaction where no segment is named. Their receipts, in `makers`' order.
fn stated_results(
    core: &mut Core,
    order: &Id,
    segment: Option<&str>,
    transaction: &str,
    makers: &[&str],
) -> Vec<Receipt> {
    stated_results_asking(core, order, segment, transaction, makers, true)
}

fn stated_results_asking(
    core: &mut Core,
    order: &Id,
    segment: Option<&str>,
    transaction: &str,
    makers: &[&str],
    ask: bool,
) -> Vec<Receipt> {
    stated_answers(core, order, segment, transaction, makers, (ask, None))
}

/// [`stated_results_asking`], each maker's result `answer` where one is given (`T-020-46`: a holding account's
/// withdrawal answer as the wallet states it).
pub(crate) fn stated_answers(
    core: &mut Core,
    order: &Id,
    segment: Option<&str>,
    transaction: &str,
    makers: &[&str],
    (ask, answer): (bool, Option<&Value>),
) -> Vec<Receipt> {
    let made_at = core.clock.now().timestamp().unwrap();
    let (question, results) = answered_under(
        &mut core.store,
        &core.operator,
        &made_at,
        order,
        segment,
        transaction,
        makers,
        (ask, answer),
    );
    let mut log = core.log.borrow_mut();
    if let Some(question) = question {
        log.take(&question, Through::General).unwrap();
    }
    results
        .iter()
        .map(|r| log.take(r, Through::General).unwrap())
        .collect()
}

/// The operator's question under `transaction` about `order`, where `ask` and no segment is named, and each of
/// `makers`' results through it, about `segment` where one is named, made at `made_at`, signed and kept in `store`,
/// as the stated entries Core would hand the log: what [`stated_results_asking`] appends, and what a stand-in mover
/// states for a move it answers done (`resolving::Moves::stating`).
#[allow(clippy::too_many_arguments)]
fn answered_under(
    store: &mut Store,
    operator: &Actor,
    made_at: &Timestamp,
    order: &Id,
    segment: Option<&str>,
    transaction: &str,
    makers: &[&str],
    (ask, answer): (bool, Option<&Value>),
) -> (Option<Entry>, Vec<Entry>) {
    let order = order.clone();
    let body = json!({ "kind": "balance_verification", "transaction": transaction });
    let mut result = |maker: &str| {
        let mut e = seed_envelope(
            rutent_contracts::provider_role::RESULT_SHAPE,
            maker,
            answer.unwrap_or(&body).clone(),
        );
        e["made_at"] = made_at.as_str().into();
        rutent_conformance::signing::sign_value(&mut e, &statements_key_of(maker));
        let publisher = Spec::of(SimRole::Reserve, maker)
            .make(&SuiteContext::default())
            .advertisement()
            .into_statement()
            .statement
            .publisher;
        let actor = Actor {
            party: id(&publisher),
            acts: id(maker),
            role: Role::Provider,
            kind: ActorKind::Component,
        };
        match stated_seed(
            store,
            serde_json::to_vec(&e).unwrap(),
            actor,
            &order,
            transaction,
        ) {
            Entry::Stated(mut stated) => {
                stated.about = Some(rutent_contracts::core_internal::About {
                    order: Some(order.clone()),
                    segment: segment.map(id),
                    transaction: Some(id(transaction)),
                    node: None,
                });
                Entry::Stated(stated)
            }
            verified => verified,
        }
    };
    let results: Vec<Entry> = makers.iter().map(|m| result(m)).collect();
    // A stuck resolution's transaction has no question under it yet: the move under it, which the production
    // resolutions would hand the provider (unbuilt), is asked here as the operator's operation about the order,
    // naming no segment, so the providers' results answer it (`answer-follows-its-question`).
    let question = (ask && segment.is_none()).then(|| {
        let placeholder = SuiteContext::default().deployment.operator_key;
        let mut question = seed_envelope(
            rutent_contracts::provider_role::OPERATION_SHAPE,
            operator.acts.as_str(),
            body.clone(),
        );
        question["made_at"] = made_at.as_str().into();
        question["signature"]["key"] = placeholder.as_str().into();
        question["signature"]["value"] = rutent_conformance::signing::base64url(&[0u8; 64]).into();
        let input = signing_input(&serde_json::to_vec(&question).unwrap()).unwrap();
        question["signature"]["value"] = rutent_conformance::signing::base64url(
            &real(placeholder.as_str()).sign(&input).to_bytes(),
        )
        .into();
        stated_seed(
            store,
            serde_json::to_vec(&question).unwrap(),
            operator.clone(),
            &order,
            transaction,
        )
    });
    (question, results)
}

/// Appends `entry` through `through`, as the log would take it: for a test that writes what Core never would.
pub fn append_entry(core: &Core, entry: &Entry, through: Through) -> Receipt {
    core.log.borrow_mut().take(entry, through).unwrap()
}

/// Appends `entry`, a decision on policy's handle, to `log`: for a stand-in of policy that records its own answers.
pub fn append_entry_to(log: &Rc<RefCell<TestLog>>, entry: &Entry) -> Receipt {
    log.borrow_mut().take(entry, Through::Policy).unwrap()
}

/// The deposit's arrival at the origin reserve, on the reserve's report to the operator's question: one deposit, and
/// one arrival, for each part of `chosen`'s route, each naming its part where the route has more than one
/// (`split-deposit-arrival-names-its-part`).
fn seed_arrival(
    log: &mut TestLog,
    store: &mut Store,
    record: &DecisionRecord,
    named: &Named,
    operator: &Actor,
    chosen: &RecordedInput,
    entry: &dyn Fn(What, Outcome) -> Entry,
) {
    let order = id(&named.order);
    let Observed::RouteChosen { parts, .. } = &chosen.observed else {
        panic!("a route chosen");
    };
    let split = parts.len() > 1;
    for plan in parts {
        let transaction = if split {
            format!("tx-deposit-{}-{}", named.order, plan.part_id.as_str())
        } else {
            format!("tx-deposit-{}", named.order)
        };
        let body = json!({ "kind": "balance_verification", "transaction": transaction });
        // The question, signed as the operator, under the placeholder key the log reads it by.
        let placeholder = SuiteContext::default().deployment.operator_key;
        let mut question = seed_envelope(
            rutent_contracts::provider_role::OPERATION_SHAPE,
            operator.acts.as_str(),
            body.clone(),
        );
        question["signature"]["key"] = placeholder.as_str().into();
        question["signature"]["value"] = rutent_conformance::signing::base64url(&[0u8; 64]).into();
        let input = signing_input(&serde_json::to_vec(&question).unwrap()).unwrap();
        question["signature"]["value"] = rutent_conformance::signing::base64url(
            &real(placeholder.as_str()).sign(&input).to_bytes(),
        )
        .into();
        let question = stated_seed(
            store,
            serde_json::to_vec(&question).unwrap(),
            operator.clone(),
            &order,
            &transaction,
        );
        log.take(&question, Through::General).unwrap();
        // The reserve's report, signed with its statements key.
        let mut report = seed_envelope(
            rutent_contracts::provider_role::RESULT_SHAPE,
            origin_reserve(),
            body,
        );
        rutent_conformance::signing::sign_value(&mut report, &statements_key_of(origin_reserve()));
        let publisher = Spec::of(SimRole::Reserve, origin_reserve())
            .make(&SuiteContext::default())
            .advertisement()
            .into_statement()
            .statement
            .publisher;
        let reserve = Actor {
            party: id(&publisher),
            acts: id(origin_reserve()),
            role: Role::Provider,
            kind: ActorKind::Component,
        };
        let report = stated_seed(
            store,
            serde_json::to_vec(&report).unwrap(),
            reserve.clone(),
            &order,
            &transaction,
        );
        let report = log.take(&report, Through::General).unwrap();
        let chosen = record.chosen().unwrap();
        let first = chosen.parts.first().operations.first();
        let NodeRef::Outer(node) = &first.from.node else {
            panic!("the route starts at an outer node");
        };
        // The deposit's notice: the reserve's own arrival notice, the only shape the log takes as one
        // (`arrival-names-its-notice`), signed with its statements key. The transaction it names is the reserve's own
        // per-credit reference, not the one Core's question and the reserve's report go under (`T-020-19`): no
        // simulated reserve issues one yet (`T-024-14`), so the seed gives each deposit its own, as a reserve would.
        let credit = if split {
            format!("credit-{}-{}", named.order, plan.part_id.as_str())
        } else {
            format!("credit-{}", named.order)
        };
        let mut notice = seed_envelope(
            rutent_contracts::provider_role::ARRIVAL_NOTICE_SHAPE,
            origin_reserve(),
            json!({
                "transaction": credit,
                "node": node,
                "asset": first.from.asset,
                "amount": first.amount_in.amount(),
                "account": "acct-1",
                "holder": rutent_scenarios::kit::customer().party,
            }),
        );
        rutent_conformance::signing::sign_value(&mut notice, &statements_key_of(origin_reserve()));
        let notice = stated_seed(
            store,
            serde_json::to_vec(&notice).unwrap(),
            reserve,
            &order,
            &credit,
        );
        log.take(&notice, Through::General).unwrap();
        let notice = match &notice {
            Entry::Stated(stated) => stated.commitment.clone(),
            Entry::Verified(_) => unreachable!("a stated notice"),
        };
        log.take(
            &entry(
                What::Arrival {
                    reserve: id(origin_reserve()),
                    node: node.clone(),
                    asset: first.from.asset.clone(),
                    amount: first.amount_in.amount().clone(),
                    order: Some(order.clone()),
                    matched: rutent_contracts::core_internal::ArrivalMatch::Matches,
                    report,
                    notice: Some(notice),
                    part: split.then(|| id(plan.part_id.as_str())),
                    earlier: None,
                    holder: None,
                    destination: None,
                    request: None,
                    inputs: None,
                },
                Outcome::Observed {},
            ),
            Through::General,
        )
        .unwrap();
    }
}

/// The authorisation the kit seeds for `named`, under `floor` (`T-020-10`).
pub fn authorisation_of(named: &Named, floor: Option<PositiveAmount>) -> Authorisation {
    let end = route_end();
    Authorisation {
        authorisation: id(&named.authorisation()),
        order: id(&named.order),
        origin_reserve: id(origin_reserve()),
        // The payer's account at the reserve, the one the kit's withdrawal names (`payer.bank_account`).
        origin_account: Some(id("acct-1")),
        destination: end.destination,
        to_asset: end.to_asset,
        floor,
        parts: None,
        given_by: customer(),
        at: Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap(),
    }
}

/// [`seed`], for `named`.
pub fn seed_order(
    log: &Rc<RefCell<TestLog>>,
    policy: &mut Policy,
    store: &mut Store,
    record: &DecisionRecord,
    named: &Named,
    operator: &Actor,
) {
    seed_order_under(log, policy, store, record, named, operator, None);
}

/// [`seed_order`], its authorisation naming `floor` (`T-020-10`).
pub fn seed_order_under(
    log: &Rc<RefCell<TestLog>>,
    policy: &mut Policy,
    store: &mut Store,
    record: &DecisionRecord,
    named: &Named,
    operator: &Actor,
    floor: Option<PositiveAmount>,
) {
    seed_chosen(
        log,
        policy,
        store,
        record,
        named,
        operator,
        floor,
        route_chosen_of(record, named),
    );
}

/// [`seed_order_under`], the order opened by `chosen`.
#[allow(clippy::too_many_arguments)]
fn seed_chosen(
    log: &Rc<RefCell<TestLog>>,
    policy: &mut Policy,
    store: &mut Store,
    record: &DecisionRecord,
    named: &Named,
    operator: &Actor,
    floor: Option<PositiveAmount>,
    chosen: RecordedInput,
) {
    let (order, authorisation) = (id(&named.order), id(&named.authorisation()));
    let at = Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap();
    let entry = |what: What, outcome: Outcome| {
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: core(),
            what,
            when: When {
                at: at.clone(),
                source: TimeSource::CoreClock,
            },
            outcome,
        })
    };
    let shared = log;
    let mut log = shared.borrow_mut();
    seed_arrival(&mut log, store, record, named, operator, &chosen, &entry);
    log.take(
        &entry(
            What::Acceptance {
                acceptance: id(&format!("acc-{}", named.order)),
                order: order.clone(),
                request: id(&format!("req-{}", named.order)),
                quote: digest(&"ab".repeat(32)),
                authorisation: authorisation.clone(),
                basis: AcceptanceBasis::AutomaticDeposit,
                parties: Parties {
                    requester: customer().party,
                    beneficiary: customer().party,
                    settlement_account_at: None,
                    payer: customer().party,
                },
                origin_reserve: id(origin_reserve()),
                yeses: Vec::new(),
                held: None,
                session: None,
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
    // The acceptance before the authorisation it gives, as intake records them, so policy reads the order's payer.
    drop(log);
    let authorised = policy.authorise(&authorisation_of(named, floor)).unwrap();
    assert!(
        authorised.permit().is_some(),
        "the customer authorises its order through policy"
    );
    let mut log = shared.borrow_mut();
    log.take(
        &entry(
            What::DecisionRecord {
                decision_record: record.record_id().clone(),
                order: order.clone(),
                round: RoutingRound::Choice,
                record: digest(&"cd".repeat(32)),
                previous: None,
                shortlisted: None,
                verifiers: Vec::new(),
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
    log.take(
        &entry(What::Input { input: chosen }, Outcome::Observed {}),
        Through::General,
    )
    .unwrap();
}

/// Appends what the log holds of `named`, an order the kit's order's value is handed on to (`T-020-13`), before its
/// route is chosen: the customer's authorisation through policy, the session `requester` opened, the quote shown,
/// the reserve's signed yes for its one part from the reserve's ledger, the acceptance `requester` gave, and its
/// decision record, under `decision_record`. Its `route_chosen`, naming `handed_on_from`, is the hand-on's to record.
pub fn seed_linked(core: &mut Core, named: &Named, requester: &Actor, decision_record: &Id) {
    seed_linked_ending(core, named, requester, decision_record, |_| {});
}

/// [`seed_linked`], `ends` run on the linked order's authorisation before policy is asked: an order whose ends are
/// not the stuck order's (`INV-10`).
pub fn seed_linked_ending(
    core: &mut Core,
    named: &Named,
    requester: &Actor,
    decision_record: &Id,
    ends: impl FnOnce(&mut Authorisation),
) {
    // A route handed on starts with the kit's route's deposit, from where the value rests: its last reserve's
    // (`T-020-39`), which says yes to it and stands as its origin reserve; the kit's own reserve where it runs alone.
    let (order, authorisation) = (id(&named.order), id(&named.authorisation()));
    let at = Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap();
    let until = Timestamp::new(Instant(START + 86_400).rfc3339().unwrap()).unwrap();
    let verified = |who: Actor, what: What, outcome: Outcome| {
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who,
            what,
            when: When {
                at: at.clone(),
                source: TimeSource::CoreClock,
            },
            outcome,
        })
    };
    let session = id(&format!("sess-{}", named.order));
    let quote = digest(&"ac".repeat(32));
    let transaction = format!("tx-yes-{}", named.order);
    let yes = stated_results(core, &order, None, &transaction, &[last_reserve()]).remove(0);
    let mut log = core.log.borrow_mut();
    log.take(
        &verified(
            requester.clone(),
            What::OpenSession {
                request: rutent_contracts::core_internal::SessionRequest {
                    request: id(&format!("req-sess-{}", named.order)),
                    account: id("acct-ref-1"),
                    holder: requester.party.clone(),
                    requester: requester.clone(),
                    until: until.clone(),
                    at: at.clone(),
                },
                opened: Some(rutent_contracts::core_internal::Opened {
                    session: session.clone(),
                    expires_at: until,
                }),
            },
            Outcome::Permitted {},
        ),
        Through::Policy,
    )
    .unwrap();
    log.take(
        &verified(
            self::core(),
            What::Shown {
                order: order.clone(),
                shown: quote.clone(),
                shown_as: rutent_contracts::core_internal::ShownAs::Quote,
                awaiting: None,
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
    log.take(
        &verified(
            requester.clone(),
            What::Acceptance {
                acceptance: id(&format!("acc-{}", named.order)),
                order: order.clone(),
                request: id(&format!("req-{}", named.order)),
                quote,
                authorisation,
                basis: AcceptanceBasis::Given,
                parties: Parties {
                    requester: requester.party.clone(),
                    beneficiary: requester.party.clone(),
                    settlement_account_at: None,
                    payer: requester.party.clone(),
                },
                origin_reserve: id(last_reserve()),
                yeses: vec![rutent_contracts::core_internal::PartYes {
                    part: id(PART),
                    origin_reserve: id(last_reserve()),
                    reserve_yes: yes,
                }],
                held: None,
                session: Some(session),
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
    // The acceptance before the authorisation it gives, as intake records them, so policy reads the order's payer.
    // An order another party requested and pays names no origin account of the customer's: policy holds an origin
    // account to the payer's own (`T-021-04`).
    drop(log);
    let mut authorisation = authorisation_of(named, None);
    authorisation.origin_reserve = id(last_reserve());
    if requester.party != customer().party {
        authorisation.origin_account = None;
    }
    // As intake's `accept_linked` gives it: a linked order names no origin account of its own, the value starting at
    // the holding account where it rests, and the operator's hand-on holds it so (`INV-10`, `REQ-ORD-43`).
    authorisation.origin_account = None;
    ends(&mut authorisation);
    let authorised = core.policy.authorise(&authorisation).unwrap();
    assert!(
        authorised.permit().is_some(),
        "the linked order is authorised"
    );
    let mut log = core.log.borrow_mut();
    log.take(
        &verified(
            self::core(),
            What::DecisionRecord {
                decision_record: decision_record.clone(),
                order,
                round: RoutingRound::Choice,
                record: digest(&"ce".repeat(32)),
                previous: None,
                shortlisted: None,
                verifiers: Vec::new(),
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
}

/// [`seed_linked`], the linked order accepted on an automatic deposit's arrival, not by the customer: the
/// acceptance a customer's hand-on refuses (`REQ-ORD-43`).
pub fn seed_linked_on_a_deposit(
    core: &mut Core,
    named: &Named,
    requester: &Id,
    decision_record: &Id,
) {
    let (order, authorisation) = (id(&named.order), id(&named.authorisation()));
    let at = Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap();
    let entry = |what: What, outcome: Outcome| {
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: self::core(),
            what,
            when: When {
                at: at.clone(),
                source: TimeSource::CoreClock,
            },
            outcome,
        })
    };
    let operator = core.operator.clone();
    let chosen = route_chosen_of(&core.record, named);
    let mut log = core.log.borrow_mut();
    seed_arrival(
        &mut log,
        &mut core.store,
        &core.record,
        named,
        &operator,
        &chosen,
        &entry,
    );
    log.take(
        &entry(
            What::Acceptance {
                acceptance: id(&format!("acc-{}", named.order)),
                order: order.clone(),
                request: id(&format!("req-{}", named.order)),
                quote: digest(&"ab".repeat(32)),
                authorisation,
                basis: AcceptanceBasis::AutomaticDeposit,
                parties: Parties {
                    requester: requester.clone(),
                    beneficiary: requester.clone(),
                    settlement_account_at: None,
                    payer: requester.clone(),
                },
                origin_reserve: id(last_reserve()),
                yeses: Vec::new(),
                held: None,
                session: None,
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
    // The acceptance before the authorisation it gives, as intake records them, so policy reads the order's payer.
    drop(log);
    let authorised = core
        .policy
        .authorise(&authorisation_of(named, None))
        .unwrap();
    assert!(
        authorised.permit().is_some(),
        "the linked order is authorised"
    );
    let mut log = core.log.borrow_mut();
    log.take(
        &entry(
            What::DecisionRecord {
                decision_record: decision_record.clone(),
                order,
                round: RoutingRound::Choice,
                record: digest(&"ce".repeat(32)),
                previous: None,
                shortlisted: None,
                verifiers: Vec::new(),
            },
            Outcome::Observed {},
        ),
        Through::General,
    )
    .unwrap();
}

// Core around the platform ------------------------------------------------------------------------------------------

/// Uses of the proxy, as a world with one would report them: what a test hands it, drained once.
#[derive(Default)]
pub struct Reported(pub Vec<Use>);

impl Uses for Reported {
    fn take_uses(&mut self) -> Vec<Use> {
        std::mem::take(&mut self.0)
    }
}

/// Core's parts and state around one log, the world, the clock and policy.
pub struct Core {
    pub log: Rc<RefCell<TestLog>>,
    pub store: Store,
    pub policy: Policy,
    pub clock: Rc<TestClock>,
    pub ids: Ids,
    pub issued: Issued,
    pub exposures: Exposures,
    pub segments: Segments,
    pub record: DecisionRecord,
    pub inputs: BTreeMap<String, String>,
    pub key: TestKey,
    /// The operator, as Core signs in its name and the log reads it: its party is the one a module the operator
    /// publishes states for.
    pub operator: Actor,
    /// The order the runs are of.
    pub named: Named,
    /// The part the runs are of: [`PART`], or [`SECOND_PART`] of a split order (`T-020-46`).
    pub part: String,
    /// The floor its authorisation names (`T-020-10`).
    pub floor: Option<PositiveAmount>,
}

impl Core {
    /// Core with the order's route chosen over `world` and its log seeded.
    pub fn over(world: &mut World) -> Self {
        Self::over_with(world, operator(), |_| {})
    }

    /// [`Core::over`], the order's authorisation naming `floor` (`T-020-10`).
    pub fn under(world: &mut World, floor: Option<PositiveAmount>) -> Self {
        Self::over_under(world, operator(), floor, |_| {})
    }

    /// [`Core::over`], with `operator` as the operator Core signs as, and `before` appended to the log first.
    pub fn over_with(
        world: &mut World,
        operator: Actor,
        before: impl FnOnce(&Rc<RefCell<TestLog>>),
    ) -> Self {
        Self::over_under(world, operator, None, before)
    }

    /// [`Core::over_with`], the order's authorisation naming `floor`.
    fn over_under(
        world: &mut World,
        operator: Actor,
        floor: Option<PositiveAmount>,
        before: impl FnOnce(&Rc<RefCell<TestLog>>),
    ) -> Self {
        Self::opened(world, operator, floor, before, route_chosen_of)
    }

    /// [`Core::over`], the order split in two parts over the same route ([`route_chosen_split`], `T-020-10`).
    pub fn split(world: &mut World) -> Self {
        Self::opened(world, operator(), None, |_| {}, route_chosen_split)
    }

    fn opened(
        world: &mut World,
        operator: Actor,
        floor: Option<PositiveAmount>,
        before: impl FnOnce(&Rc<RefCell<TestLog>>),
        open: fn(&DecisionRecord, &Named) -> RecordedInput,
    ) -> Self {
        let clock = Rc::new(TestClock::at(START));
        let record = chosen_route(world, &clock);
        let log = Rc::new(RefCell::new(TestLog::default()));
        before(&log);
        let mut store = Store::default();
        let mut policy = Policy::new(Rc::clone(&log));
        let chosen = open(&record, &Named::first());
        seed_chosen(
            &log,
            &mut policy,
            &mut store,
            &record,
            &Named::first(),
            &operator,
            floor.clone(),
            chosen.clone(),
        );
        let mut segments = Segments::new();
        assert!(segments.follow(&*clock, &chosen));
        let context = world.context();
        Core {
            policy,
            log,
            store,
            clock,
            ids: Ids::default(),
            issued: Issued::new(),
            exposures: Exposures::new(),
            segments,
            record,
            inputs: BTreeMap::from([
                ("payer.bank_account".to_owned(), "acct-1".to_owned()),
                ("beneficiary.bank_account".to_owned(), "acct-2".to_owned()),
            ]),
            key: TestKey(context.deployment.operator_key.clone()),
            operator,
            named: Named::first(),
            part: PART.to_owned(),
            floor,
        }
    }

    /// Seeds another order over the same route, follows it, and runs it from now on.
    pub fn take_up(&mut self, named: Named) {
        let operator = self.operator.clone();
        seed_order(
            &self.log,
            &mut self.policy,
            &mut self.store,
            &self.record,
            &named,
            &operator,
        );
        assert!(
            self.segments
                .follow(&*self.clock, &route_chosen_of(&self.record, &named))
        );
        self.named = named;
    }

    /// Runs the order's part over `modules`, with `uses` reported and `grading` grading.
    pub fn run_with(
        &mut self,
        catalogue: &Catalogue,
        modules: &mut dyn Modules,
        uses: &mut dyn Uses,
        grading: &mut dyn Grading,
        session: &str,
    ) -> Ran {
        self.try_run_with(catalogue, modules, uses, grading, session)
            .expect("the part runs")
    }

    /// [`Core::run_with`], with why it couldn't run.
    pub fn try_run_with(
        &mut self,
        catalogue: &Catalogue,
        modules: &mut dyn Modules,
        uses: &mut dyn Uses,
        grading: &mut dyn Grading,
        session: &str,
    ) -> Result<Ran, SegmentsError> {
        let (order, part, auth, origin, end) = (
            id(&self.named.order),
            id(&self.part),
            id(&self.named.authorisation()),
            id(origin_reserve()),
            route_end(),
        );
        let segments = [id(&self.named.withdrawal), id(&self.named.deposit)];
        let (caller, core_actor, operator_actor) = (core(), core(), self.operator.clone());
        let session = id(session);
        let live = Live {
            order: &order,
            part: &part,
            segments: &segments,
            record: &self.record,
            at: 0,
            authorisation: &auth,
            origin_reserve: &origin,
            route: &end,
            caller: &caller,
            core: &core_actor,
            operator: &operator_actor,
            session: Some(&session),
            inputs: &self.inputs,
            floor: self.floor.as_ref(),
            record_entry: None,
        };
        let mut general = General(Rc::clone(&self.log));
        let mut parts = Parts {
            clock: &*self.clock,
            catalogue,
            log: &mut general,
            evidence: &mut self.store,
            decisions: &mut self.policy,
            modules,
            uses,
            grading,
            operator_key: &mut self.key,
            fresh: &mut self.ids,
            issued: &self.issued,
            exposures: &mut self.exposures,
            channel: &mut rutent_core_orch::notice::Unbuilt,
        };
        self.segments.run_part(&mut parts, &live)
    }

    /// Runs the order's part over `modules`, as on the platform, with no proxy.
    pub fn run_over(&mut self, world_catalogue: &Catalogue, modules: &mut dyn Modules) -> Ran {
        let session = SuiteContext::default().session;
        self.run_with(
            world_catalogue,
            modules,
            &mut NoProxy,
            &mut Recorded,
            &session,
        )
    }

    /// Runs the order's part on the world's platform.
    pub fn run(&mut self, world: &mut World) -> Ran {
        let session = world.context().session;
        self.run_with(
            &world.catalogue,
            &mut world.fleet.platform,
            &mut NoProxy,
            &mut Recorded,
            &session,
        )
    }

    /// Takes `bytes`, the provider's later statement about `segment`'s move, whose outcome is unknown, as evidence
    /// of what it came to (`T-020-20`): over the world's platform, as the segments take it.
    pub fn late_statement(
        &mut self,
        world: &mut World,
        segment: &str,
        bytes: &[u8],
    ) -> Result<rutent_core_orch::segments::Late, rutent_core_orch::segments::LateRefused> {
        let (order, part, auth, origin, end) = (
            id(&self.named.order),
            id(&self.part),
            id(&self.named.authorisation()),
            id(origin_reserve()),
            route_end(),
        );
        let segments = [id(&self.named.withdrawal), id(&self.named.deposit)];
        let (caller, core_actor, operator_actor) = (core(), core(), self.operator.clone());
        let session = id(&world.context().session);
        let live = Live {
            order: &order,
            part: &part,
            segments: &segments,
            record: &self.record,
            at: 0,
            authorisation: &auth,
            origin_reserve: &origin,
            route: &end,
            caller: &caller,
            core: &core_actor,
            operator: &operator_actor,
            session: Some(&session),
            inputs: &self.inputs,
            floor: self.floor.as_ref(),
            record_entry: None,
        };
        let mut general = General(Rc::clone(&self.log));
        let mut parts = Parts {
            clock: &*self.clock,
            catalogue: &world.catalogue,
            log: &mut general,
            evidence: &mut self.store,
            decisions: &mut self.policy,
            modules: &mut world.fleet.platform,
            uses: &mut NoProxy,
            grading: &mut Recorded,
            operator_key: &mut self.key,
            fresh: &mut self.ids,
            issued: &self.issued,
            exposures: &mut self.exposures,
            channel: &mut rutent_core_orch::notice::Unbuilt,
        };
        self.segments
            .late_statement(&mut parts, &live, &id(segment), bytes)
    }

    /// The log as the log itself would keep it: each stated entry attributed from its kept bytes, and every entry
    /// admitted over the ones before it on the path it came by. Refused at the first entry the log wouldn't admit.
    ///
    /// What it leaves out: a receipt is of the entry as handed in, since this log answers before it attributes, where
    /// the real log's is of the entry it recorded; `signs_for` always answers true, the key's tie to its maker resting on the catalogue's
    /// verification in `Signatures`; the operator's statements are verified under the real key the deployment's
    /// placeholder `operator_key` stands for, the simulated providers' convention.
    pub fn admitted(&self, catalogue: &Catalogue) -> Result<Vec<Entry>, (usize, String)> {
        self.admitted_skipping(catalogue, None)
    }

    /// The log's history as Core is handed it to hold a stuck resolution's evidence to a party the order involves
    /// (`T-020-40`): every entry with the receipt this log gave it, as it stands now.
    pub fn recorded(&self) -> Vec<(Receipt, Entry)> {
        let log = self.log.borrow();
        log.entries
            .iter()
            .enumerate()
            .map(|(at, (entry, _))| {
                // The real log attributes each statement it records; this one answers before it does, so the
                // history Core is handed reads each as verified, as the real log's would, except the statements the
                // log was told to leave claimed only (`claim_only_from_now`).
                let entry = match entry {
                    Entry::Stated(s) if log.claimed_only_from.is_none_or(|from| at < from) => {
                        let mut s = s.clone();
                        s.attribution = rutent_contracts::core_internal::Attribution::Verified {
                            who: s.attribution.maker().clone(),
                        };
                        Entry::Stated(s)
                    }
                    other => other.clone(),
                };
                (log.receipt_at(at), entry)
            })
            .collect()
    }

    /// [`Core::admitted`] with the entry at `skip` left out of what the log is shown, the others keeping the receipts
    /// they were handed: what the log makes of a history that lacks that one record (`T-020-26`).
    pub fn admitted_skipping(
        &self,
        catalogue: &Catalogue,
        skip: Option<usize>,
    ) -> Result<Vec<Entry>, (usize, String)> {
        let log = self.log.borrow();
        let mut history: Vec<(Receipt, Entry)> = Vec::new();
        for (i, (appended, through)) in log.entries.iter().enumerate() {
            if skip == Some(i) {
                continue;
            }
            let entry = match appended {
                Entry::Stated(claim) => {
                    let mut sources = Sources {
                        catalogue,
                        store: &self.store,
                        at: self.clock.now().floor(),
                        operator: &self.operator,
                    };
                    let mut keys = Sources { ..sources };
                    let signatures = Sources { ..sources };
                    Entry::Stated(
                        attribute(claim, &history, &mut sources, &mut keys, &signatures)
                            .map_err(|e| (i, format!("{e:?}")))?,
                    )
                }
                verified => verified.clone(),
            };
            admit_entry(
                &history,
                &entry,
                *through,
                &rutent_contracts::core_internal::DeploymentOperator {
                    maker: operator().acts,
                    party: operator().party,
                },
            )
            .map_err(|v| (i, v.0.to_owned()))?;
            // The receipt the writer was handed: this log answers before it attributes.
            history.push((receipt_of(&log.attributed, i, appended), entry));
        }
        Ok(history.into_iter().map(|(_, e)| e).collect())
    }
}

#[derive(Clone, Copy)]
struct Sources<'a> {
    catalogue: &'a Catalogue,
    store: &'a Store,
    at: Instant,
    operator: &'a Actor,
}

impl KeptStatements for Sources<'_> {
    fn kept(&mut self, wanted: &Digest) -> Result<Option<KeptStatement>, AppendFailure> {
        let kept = self.store.kept.borrow();
        let place = (0..kept.len()).find(|i| &commitment(*i) == wanted);
        Ok(place.map(|i| {
            serde_json::from_value(json!({
                "commitment": wanted,
                "salt": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "bytes": rutent_conformance::signing::base64url(&kept[i]),
            }))
            .unwrap()
        }))
    }
}

impl StatementKeys for Sources<'_> {
    fn deployment(&mut self) -> Result<Deployment, AppendFailure> {
        Ok(SuiteContext::default().deployment)
    }

    fn operator(&mut self) -> Result<Id, AppendFailure> {
        Ok(operator().acts)
    }

    fn publisher(&mut self, maker: &Id) -> Result<Option<Id>, AppendFailure> {
        if maker == &self.operator.acts {
            return Ok(Some(self.operator.party.clone()));
        }
        Ok(
            match self.catalogue.publishers().publisher(maker.as_str()) {
                Some(Publisher::Operator) => Some(self.operator.party.clone()),
                Some(Publisher::Party(party)) => Id::new(party),
                None => None,
            },
        )
    }

    fn signs_for(
        &mut self,
        _: &Id,
        _: &SignedWith,
        _: &Timestamp,
        _: &Timestamp,
    ) -> Result<bool, AppendFailure> {
        Ok(true)
    }
}

impl Signatures for Sources<'_> {
    fn verifies(&self, received: &[u8]) -> bool {
        let value: Value = match serde_json::from_slice(received) {
            Ok(value) => value,
            Err(_) => return false,
        };
        if value["maker"].as_str() == Some(operator().acts.as_str()) {
            let operator_key = SuiteContext::default().deployment.operator_key;
            if value["signature"]["key"].as_str() != Some(operator_key.as_str()) {
                return false;
            }
            let Some(signature) = value["signature"]["value"]
                .as_str()
                .and_then(decode_signature)
            else {
                return false;
            };
            let Ok(input) = signing_input(received) else {
                return false;
            };
            return real(operator_key.as_str())
                .verifying_key()
                .verify(&input, &ed25519_dalek::Signature::from_bytes(&signature))
                .is_ok();
        }
        self.catalogue.verify_statement(received, self.at).is_ok()
    }
}

fn decode_signature(text: &str) -> Option<[u8; 64]> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for c in text.bytes() {
        let v = ALPHABET.iter().position(|a| *a == c)? as u32;
        bits = (bits << 6) | v;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    out.try_into().ok()
}

/// The kinds of `what`, for a test to find entries by.
pub fn is_effect(what: &What) -> bool {
    matches!(what, What::Effect { .. })
}

pub fn is_result(what: &What) -> bool {
    matches!(what, What::Result { .. })
}

pub fn is_hand_over(what: &What) -> bool {
    matches!(what, What::HandOver { .. })
}

/// The node an endpoint is at, as text.
pub fn node_of(endpoint: &Endpoint) -> String {
    match &endpoint.node {
        NodeRef::Inner(n) => n.clone(),
        NodeRef::Outer(o) => o.network.clone(),
    }
}

pub fn kind_of(record: &DecisionRecord, place: usize) -> OperationKind {
    record.chosen().unwrap().parts[0].operations[place].kind
}

pub fn snapshot_of(record: &DecisionRecord) -> &CatalogueSnapshot {
    &record.snapshot
}

// The platform, watched ---------------------------------------------------------------------------------------------

/// What a test does while an operation is handed over, with the platform as it stands then.
pub type During<'a> = Box<dyn FnMut(&mut Platform<SimWorld>, &Statement<ProviderOperation>) + 'a>;

/// What a test makes of the result a module gave for one operation.
pub type Alter<'a> = Box<dyn FnMut(Vec<u8>) -> Vec<u8> + 'a>;

/// The platform with simulated providers, as Core uses it, with what a test watches or changes: each operation
/// handed over, each drain, what happens during an operation, a result changed on its way back, and Core's clock
/// moved on while an operation runs.
pub struct Watched<'a> {
    pub platform: &'a mut Platform<SimWorld>,
    pub carried: Vec<(Id, Statement<ProviderOperation>)>,
    pub drained: Vec<Events>,
    pub during: Option<During<'a>>,
    pub alter: Option<(usize, Alter<'a>)>,
    pub takes: Option<(Rc<TestClock>, u64)>,
    pub transactions: Rc<RefCell<Vec<String>>>,
    /// Each drain of events holds, besides, a state read the contract can't carry: one of no transaction.
    pub spoil: bool,
    /// The platform refuses to begin the segment at this place in the calls to begin, once.
    pub refuse_begin: Option<usize>,
    /// The refusal a refused begin answers (`Unavailable` unless a test says otherwise).
    pub begin_refusal: PlatformRefusal,
    /// The next operation carried out is handed to the platform, and its answer is replaced by this refusal, once:
    /// as a module that passed something out and then gave no answer (`T-020-16`).
    pub refuse_carry: Option<PlatformRefusal>,
    /// A platform that restarted and remembers no segment: it begins any, and never says a transaction began already.
    pub forgets_begins: bool,
    /// Each transaction whose segment Core ended, and whether the platform had a record of it to hand over.
    pub ended: Vec<(String, bool)>,
    begun: usize,
}

impl<'a> Watched<'a> {
    pub fn new(platform: &'a mut Platform<SimWorld>) -> Self {
        Self {
            platform,
            carried: Vec::new(),
            drained: Vec::new(),
            during: None,
            alter: None,
            takes: None,
            transactions: Rc::new(RefCell::new(Vec::new())),
            spoil: false,
            refuse_begin: None,
            begin_refusal: PlatformRefusal::Unavailable,
            refuse_carry: None,
            forgets_begins: false,
            ended: Vec::new(),
            begun: 0,
        }
    }

    /// The operations handed to `kind`'s segments, in order.
    pub fn amounts(&self) -> Vec<String> {
        self.carried
            .iter()
            .map(|(_, op)| {
                serde_json::to_value(&op.statement).unwrap()["amount"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}

impl Modules for Watched<'_> {
    fn releases_held(&self, provider: &Id) -> bool {
        Modules::releases_held(&*self.platform, provider)
    }

    fn begin_segment(
        &mut self,
        provider: &Id,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal> {
        if self.forgets_begins {
            return Ok("restarted".to_owned());
        }
        let place = self.begun;
        self.begun += 1;
        if self.refuse_begin == Some(place) {
            self.refuse_begin = None;
            return Err(self.begin_refusal);
        }
        Modules::begin_segment(&mut *self.platform, provider, transaction)
    }

    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed> {
        Modules::name_calls(&mut *self.platform, transaction, record, at, segment)
    }

    fn carry_out(
        &mut self,
        effect: &Effect,
        provider: &Id,
        operation: &Statement<ProviderOperation>,
    ) -> Answered {
        let place = self.carried.len();
        self.carried.push((provider.clone(), operation.clone()));
        let transaction = serde_json::to_value(&operation.statement).unwrap()["transaction"]
            .as_str()
            .unwrap()
            .to_owned();
        self.transactions.borrow_mut().push(transaction);
        if let Some(during) = self.during.as_mut() {
            during(&mut *self.platform, operation);
        }
        let mut answered = Modules::carry_out(&mut *self.platform, effect, provider, operation);
        if let Some(refusal) = self.refuse_carry.take() {
            answered = Answered::Refused(refusal);
        }
        if let Some((clock, seconds)) = &self.takes {
            clock.advance(*seconds);
        }
        match (answered, self.alter.as_mut()) {
            (Answered::Bytes(bytes), Some((at, alter))) if *at == place => {
                Answered::Bytes(alter(bytes))
            }
            (answered, _) => answered,
        }
    }

    fn take_events(&mut self) -> Events {
        let mut events = Modules::take_events(&mut *self.platform);
        if self.spoil {
            events
                .state_reads
                .push(rutent_prov::module::types::StateEvent {
                    provider: RESERVE.into(),
                    part: rutent_contracts::module_interface::PartName::Outside,
                    transaction: String::new(),
                    key: "book".into(),
                    found: true,
                    refused: None,
                });
        }
        self.drained.push(events.clone());
        events
    }

    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord> {
        let record = Modules::end_segment(&mut *self.platform, transaction);
        self.ended
            .push((transaction.as_str().to_owned(), record.is_some()));
        record
    }

    fn end_calls(&mut self, transaction: &Identifier) {
        Modules::end_calls(&mut *self.platform, transaction)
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
        Modules::promote(&mut *self.platform, effect, provider, by, at)
    }
}

/// The platform a test's [`Watched`] holds, shared: the mover's calls to the modules and a reserve's answer to the
/// operator's question go to the one platform, one call at a time, as the core host's do (`Shared`). `balances` counts
/// the balance questions put to a holding account's module, which a reserve hand-on never asks.
pub struct Sharing<'a, 'p> {
    pub watched: &'a RefCell<Watched<'p>>,
    pub balances: std::cell::Cell<usize>,
}

impl<'a, 'p> Sharing<'a, 'p> {
    pub fn new(watched: &'a RefCell<Watched<'p>>) -> Self {
        Self {
            watched,
            balances: std::cell::Cell::new(0),
        }
    }
}

impl Modules for Sharing<'_, '_> {
    fn releases_held(&self, provider: &Id) -> bool {
        self.watched.borrow().releases_held(provider)
    }

    fn begin_segment(
        &mut self,
        provider: &Id,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal> {
        Modules::begin_segment(&mut *self.watched.borrow_mut(), provider, transaction)
    }

    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed> {
        Modules::name_calls(
            &mut *self.watched.borrow_mut(),
            transaction,
            record,
            at,
            segment,
        )
    }

    fn carry_out(
        &mut self,
        effect: &Effect,
        provider: &Id,
        operation: &Statement<ProviderOperation>,
    ) -> Answered {
        Modules::carry_out(&mut *self.watched.borrow_mut(), effect, provider, operation)
    }

    fn status(
        &mut self,
        effect: &Effect,
        provider: &Id,
        asking: &Id,
        about: &Statement<ProviderOperation>,
    ) -> Answered {
        Modules::status(
            &mut *self.watched.borrow_mut(),
            effect,
            provider,
            asking,
            about,
        )
    }

    fn ask_for_record(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<ProviderOperation>,
    ) -> Answered {
        Modules::ask_for_record(&mut *self.watched.borrow_mut(), effect, provider, question)
    }

    fn ask_for_balance(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<ProviderOperation>,
    ) -> Answered {
        self.balances.set(self.balances.get() + 1);
        Modules::ask_for_balance(&mut *self.watched.borrow_mut(), effect, provider, question)
    }

    fn repeat_operation(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        Modules::repeat_operation(
            &mut *self.watched.borrow_mut(),
            effect,
            provider,
            transaction,
        )
    }

    fn would_repeat(&mut self, provider: &Id, transaction: &Id) -> bool {
        Modules::would_repeat(&mut *self.watched.borrow_mut(), provider, transaction)
    }

    fn recorded_answer(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        Modules::recorded_answer(
            &mut *self.watched.borrow_mut(),
            effect,
            provider,
            transaction,
        )
    }

    fn take_events(&mut self) -> Events {
        Modules::take_events(&mut *self.watched.borrow_mut())
    }

    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord> {
        Modules::end_segment(&mut *self.watched.borrow_mut(), transaction)
    }

    fn end_calls(&mut self, transaction: &Identifier) {
        Modules::end_calls(&mut *self.watched.borrow_mut(), transaction)
    }

    fn staged(&self, provider: &Id) -> Option<String> {
        Modules::staged(&*self.watched.borrow(), provider)
    }

    fn promote(
        &mut self,
        effect: &Effect,
        provider: &Id,
        by: &Id,
        at: Instant,
    ) -> Result<String, LifecycleRefusal> {
        Modules::promote(&mut *self.watched.borrow_mut(), effect, provider, by, at)
    }
}

/// The grading the platform tests that aren't about closing run under (`T-020-09`): a segment on its provider's
/// word, as [`ProvidersWord`] grades it, and a part's final deposit on the movement the simulated reserve records on
/// its destination's network, which it names by the segment's transaction (`rutent_conformance::sim::movements_of`),
/// taken as found rather than read, plus the reserve's statement. The tests of closing grade through
/// `closing::Evidenced`, which reads the networks (`tests/closing.rs`).
pub struct Recorded;

impl Grading for Recorded {
    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        if !rutent_core_orch::closing::is_final_deposit(settled) {
            return ProvidersWord.grade(settled);
        }
        let network = settled.end.destination.node.network.clone();
        let evidence = |evidence: Id, grade, whose: Id, movement| {
            Entry::Verified(VerifiedEntry {
                kind: VerifiedKind::Verified,
                who: settled.core.clone(),
                what: What::Evidence {
                    evidence,
                    order: settled.order.clone(),
                    segment: settled.segment.clone(),
                    grade,
                    whose,
                    rests_on: vec![settled.result.clone()],
                    movement,
                    // A segment's settlement on its provider's word: the label of a private node's publisher counts only for a
                    // reversal's evidence (`reversal-rests-on-its-evidence`), so a settlement carries none.
                    publisher: None,
                },
                when: When {
                    at: settled.at.clone(),
                    source: TimeSource::CoreClock,
                },
                outcome: Outcome::Observed {},
            })
        };
        let movement = PublicMovement {
            network: id(&network),
            id: settled.transaction.clone(),
            node: None,
            read_by: rutent_contracts::core_internal::MovementReader {
                reader: id(&rutent_scenarios::sim::readers::reader_name(&network)),
                version: rutent_contracts::router_api::Version::new(
                    rutent_scenarios::sim::readers::READER_VERSION,
                )
                .expect("a version"),
            },
            held: None,
        };
        Graded::Settles {
            cites: settled.evidence.clone(),
            entries: vec![
                evidence(
                    settled.evidence.clone(),
                    EvidenceGrade::PublicRecord,
                    id(&network),
                    Some(movement),
                ),
                evidence(
                    id(&format!("{}.reserve", settled.evidence.as_str())),
                    EvidenceGrade::Statement,
                    settled.provider.clone(),
                    None,
                ),
            ],
        }
    }
}

/// The proxy's uses as a world with one would report them for each operation handed over: its statement key,
/// resolved, and a secret its outside part asked for and was refused.
pub struct UsesOf(pub Rc<RefCell<Vec<String>>>, pub usize);

impl Uses for UsesOf {
    fn take_uses(&mut self) -> Vec<Use> {
        let transactions = self.0.borrow();
        let fresh = &transactions[self.1..];
        self.1 = transactions.len();
        fresh
            .iter()
            .flat_map(|t| {
                let identifier = |text: &str| Identifier::new(text).unwrap();
                [
                    Use {
                        provider: identifier(RESERVE),
                        module_version: Some(identifier("1.0.0")),
                        transaction: identifier(t),
                        operation: None,
                        of: rutent_prov::proxy::UseOf::StatementKey(None),
                        outcome: Ok(()),
                    },
                    Use {
                        provider: identifier(RESERVE),
                        module_version: Some(identifier("1.0.0")),
                        transaction: identifier(t),
                        operation: Some(Name::new("settle").unwrap()),
                        of: rutent_prov::proxy::UseOf::Secret(Name::new("rail-token").unwrap()),
                        outcome: Err(rutent_prov::proxy::Refusal::UndeclaredSecret),
                    },
                ]
            })
            .collect()
    }
}

/// The private half of the statements key `provider`'s module signs its results with.
pub fn statements_key_of(provider: &str) -> ed25519_dalek::SigningKey {
    let context = SuiteContext::default();
    let keys = Spec::of(SimRole::Reserve, provider)
        .make(&context)
        .advertisement()
        .into_statement()
        .statement
        .keys;
    let placeholder = keys
        .iter()
        .find(|k| k.purpose == rutent_contracts::provider_role::KeyPurpose::Statements)
        .unwrap()
        .public_key
        .clone();
    real(placeholder.as_str())
}

/// `bytes`, a result, changed by `change` and signed anew with `key`.
pub fn resigned(
    bytes: &[u8],
    key: &ed25519_dalek::SigningKey,
    change: impl FnOnce(&mut Value),
) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(bytes).unwrap();
    change(&mut value);
    rutent_conformance::signing::sign_value(&mut value, key);
    serde_json::to_vec(&value).unwrap()
}

// A second release, catalogue changes, the log's own record of them ------------------------------------------------

/// Admits `version` of [`RESERVE`]'s release, the same module under another version, as its provider asserts it, with
/// `staging` set first: `None` puts it in force once accepted, a staging stages it beside the version in force.
pub fn admit_release(world: &mut World, version: &str, staging: Option<Staging>) {
    world.fleet.platform.set_staging(staging);
    let installed = world.installed[0].clone();
    let mut declaration = installed.declaration.clone();
    declaration.version = Identifier::new(version).unwrap();
    let guests = rutent_scenarios::sim::disk::guests();
    let binaries = rutent_contracts::module_interface::Parts {
        sandboxed: std::fs::read(guests.join("sim-reserve-sandboxed.wasm")).unwrap(),
        outside: std::fs::read(guests.join("sim-outside.wasm")).unwrap(),
    };
    let context = SuiteContext::default();
    let keys = Spec::of(SimRole::Reserve, RESERVE)
        .make(&context)
        .advertisement()
        .into_statement()
        .statement
        .keys;
    let advertising = keys
        .iter()
        .find(|k| k.purpose == rutent_contracts::provider_role::KeyPurpose::Advertising)
        .unwrap()
        .public_key
        .clone();
    let assertion = rutent_scenarios::sim::fleet::assertion_signed_by(
        &declaration,
        &binaries,
        &real(advertising.as_str()),
    );
    let admitted = world.fleet.admit(&assertion, &binaries);
    let rutent_prov::module::types::Admitted::Artefact(artefact) = admitted else {
        panic!("the release is admitted: {admitted:?}");
    };
    if artefact.acceptance.accepted.is_none() {
        world
            .fleet
            .accept(RESERVE, &artefact)
            .expect("the release is accepted");
    }
}

/// A catalogue change as the log holds one carried out: policy's permitting decision, its effect and a `done` result.
pub fn seed_change(log: &Rc<RefCell<TestLog>>, action: rutent_contracts::core_internal::Action) {
    let at = Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap();
    let entry = |who: Actor, what: What, outcome: Outcome| {
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who,
            what,
            when: When {
                at: at.clone(),
                source: TimeSource::CoreClock,
            },
            outcome,
        })
    };
    let mut log = log.borrow_mut();
    let n = log.entries.len();
    let request = DecisionRequest {
        request: id(&format!("req-change-{n}")),
        caller: operator(),
        action: action.clone(),
        at: at.clone(),
    };
    let decision = id(&format!("dec-change-{n}"));
    let decided = log
        .take(
            &entry(
                operator(),
                What::Decide {
                    request: request.clone(),
                    decision: decision.clone(),
                },
                Outcome::Permitted {},
            ),
            Through::Policy,
        )
        .unwrap();
    let permit = Decision {
        request: request.request.clone(),
        decision,
        outcome: rutent_contracts::core_internal::Answer::Permit {},
        receipt: decided,
    }
    .permit()
    .unwrap();
    let effect = log
        .take(
            &entry(
                core(),
                What::Effect {
                    action,
                    decision: permit,
                },
                Outcome::ToTakeEffect {},
            ),
            Through::General,
        )
        .unwrap();
    log.take(
        &entry(core(), What::Result { effect }, Outcome::Done {}),
        Through::General,
    )
    .unwrap();
}

/// A change about [`RESERVE`]'s release `version`.
pub fn release_change(
    change: CatalogueChange,
    version: &str,
    statement_key: Option<PublicKey>,
) -> rutent_contracts::core_internal::Action {
    rutent_contracts::core_internal::Action::ChangeCatalogue {
        change,
        provider: id(RESERVE),
        version: Some(id(version)),
        tuple: None,
        class: None,
        advertising_keys: Vec::new(),
        statement_key,
        setting: None,
        versions: Vec::new(),
        public_network: None,
    }
}

// Stuck orders and recalculation, for `T-020-11` --------------------------------------------------------------------

pub mod handing;
pub mod rerouting;
pub mod resolving;

/// The evidence store's read as a recalculation's terms are held to it here: it keeps nothing, so no terms are kept,
/// and none are handed back in the kit (`T-020-56`).
pub struct KeepsNothing;

impl KeptStatements for KeepsNothing {
    fn kept(
        &mut self,
        _: &rutent_contracts::module_interface::Digest,
    ) -> Result<Option<rutent_contracts::core_internal::KeptStatement>, AppendFailure> {
        Ok(None)
    }
}

/// The log's recorded entries as a recalculation reads them back here: none (`T-020-56`).
pub struct ReadsNothing;

impl rutent_core_orch::quote::Recorded for ReadsNothing {
    fn entry(&self, _: &Receipt) -> Option<Entry> {
        None
    }

    fn history(&self) -> rutent_contracts::core_internal::Frozen<(Receipt, Entry)> {
        Vec::new().into()
    }
}
