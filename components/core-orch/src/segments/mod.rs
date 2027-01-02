//! Handing segments to the platform and taking their results: each segment begun and ended on the platform, its calls
//! named, and the platform's events, the proxy's uses and each segment record handed to the log.
//!
//! Declared by `T-020-01`; `T-020-08` owns it, and only its owning row edits it (`PLAN.md` §4.4); during
//! `T-020-01f`'s integration, `T-020-11`'s int-stuck holds it.
//!
//! [`Segments::run_part`] runs one part of an order's chosen route, segment after segment:
//!
//! 1. **The route guard first.** The part is checked by `T-020-05`'s [`check_part`] before any segment of it is
//!    handed over; a refusal is recorded through [`record_route_refusal`] as `no_route_right_now`, and nothing is
//!    begun (`REQ-ORD-16`, `REQ-ORD-36`, `REQ-ORD-37`).
//! 2. **A decision, then its effect.** Each segment's operation is decided by policy (`Decisions::decide`, a
//!    `move_value`), and only a permit goes on: its `effect` entry is appended, and its receipt held, before
//!    anything is handed over, so a failure between the record and the effect leaves no effect (`REQ-AUZ-1`,
//!    `INV-7`). Each effect is acted on once for its receipt, however often its append was retried, since the log
//!    admits an identical effect again; a segment is handed over once (`INV-8`).
//! 3. **Held in flight.** The segment's value is held in [`Exposures`] from just before its effect until the
//!    segment is accounted for, so the ceilings in flight count what is live (`REQ-ORD-8`). A settled segment and
//!    a cancelled withdrawal release it; a failed segment, one of unknown outcome and one with no result counted
//!    keep it, for the reversal or the stuck order's resolution to release (`T-020-11`, `T-020-12`).
//! 4. **On the platform.** The segment begins on the platform under a fresh transaction Core assigns, and its calls
//!    are named in the platform's routes from the chosen record (`RouteCalls::name_segment`), so a cross-module
//!    call runs only where the live segment names it (`REQ-MDL-21`, `REQ-MDL-9`). The operation, signed with the
//!    operator key, is appended to the log about its order, segment and transaction before it is handed over, so the
//!    answer binds to it (`REQ-ORD-32`, `REQ-ORD-38`).
//! 5. **Everything handed to the log.** After each operation the platform's events and the proxy's uses are drained
//!    and appended, and when the segment ends its record is too (`REQ-MDL-8`, `REQ-MDL-6`, `REQ-MDL-5`). An append
//!    that fails keeps them, to append again whole, never drained twice.
//! 6. **A result counts only if it is the segment's.** The result's bytes are kept and appended as the provider's
//!    stated entry, and it counts only when attributable to the segment's provider, answering its transaction, with
//!    amounts that hold (`judge`, `REQ-ORD-1`, `INV-1`). One that doesn't count is no result: no outcome is recorded
//!    on it, and the segment waits.
//! 7. **One final outcome per segment.** A result that counts gives the effect's `result` entry and the segment's
//!    input: settled, on the evidence `T-020-09` grades ([`Grading`]); failed; or outcome unknown, only on the
//!    provider's own word or the platform's record that the module passed something out (`REQ-ORD-1`). A
//!    withdrawal that fails cancels the part with nothing moved, and no later segment is handed over
//!    (`REQ-ORD-40`). A provider waiting on the person is the provider's statement, labelled so (`REQ-ORD-26`).
//! 8. **What the next segment moves** is what the one before gave out by its result that counted, never the quote, so
//!    a shortfall arriving at a node is the earlier segment's and not the next provider's failure (`REQ-ORD-21`).
//!    Each settled segment's actual time is recorded beside the one its price declared (`REQ-QTE-3`).
//!
//! An order's state and its age are readable by whoever policy lets read it ([`Segments::status`], `REQ-ORD-5`).
//!
//! **A part stuck** (`T-020-11`'s seams, additive): [`Segments::observe`] takes a part's `no_route` and
//! `stuck_declared` too, so a stuck or waiting part reads so; [`Segments::run_part`] refuses a stuck part whole
//! ([`SegmentsError::Stuck`]), so nothing of it is handed over or carried out again while its resolution may move
//! its value, though what a segment carried out already gave back is still recorded, and a value it settled at an
//! inner node while the part is stuck is held there at rest; `Segments::act_on` holds a
//! resolution's effect to the one register of effects acted on; [`Segments::follow_recorded`] rebuilds an order's
//! state from the log; and [`Segments::stuck`], [`Segments::carried_since`] and [`Segments::settlements`] read what
//! the stuck clock runs on.
//!
//! **A part recalculated** (`T-020-10`'s seams, the one change to this module outside its owning row): a record whose
//! request `follows` another is a recalculation, so its part is checked by [`check_recalculated_part`], which starts
//! it at the inner node where the value is evidenced rather than with a withdrawal; only a withdrawal's failure
//! cancels the part, so a recalculated route's first segment fails as any later one does; a route recalculated
//! elsewhere reaches the order Core follows through [`Segments::observe`]; [`Segments::run_part`] checks the part's floor at each settled segment, holding it there below it, handing nothing more over
//! (`REQ-ORD-27`); a segment the followed order retired is never handed over again; and [`Segments::order`],
//! [`Segments::handed_on`], [`Segments::handed_over`], [`Segments::retired`] and [`Segments::waiting`] read where
//! the value is, what arrived there and what may still move.
//!
//! **Evidence and closing** (`T-020-09`'s seams): a segment whose result counted settles on what [`Grading`] answers,
//! its entries appended each once before `segment_settled`, or waits for evidence, held and in flight, graded again on
//! the next run ([`SegmentOutcome::AwaitsEvidence`], `REQ-ORD-33`); its fee records follow its `segment_settled`
//! (`crate::closing::fees`, `REQ-AUD-11`); and before a segment is first handed over, its tuple's evidence floor and
//! the holding account at the node it leaves the value at are held to the catalogue as it stands
//! (`crate::closing::admits`, `REQ-ORD-39`, `INV-5`), and a part whose final deposit could never close isn't routed
//! (`Grading::can_close`, `REQ-ORD-33`); a refusal there is recorded once per part while its reason stands.
//!
//! **Against the contract at `T-020-01f`** (`T-020-11`'s int-stuck): a segment the platform refused before its
//! module passed anything out has its effect's result `failed`, never `unanswered`, so its value isn't in motion
//! (`part-waits-for-value-in-motion`); a segment whose outcome is unknown, on the platform's record or the
//! provider's word, has its result `unanswered`, the first of its two; [`Segments::unknown_move`] reads such a move's
//! effect, transaction and mover, for its report and confirmation under policy (`AC-6`); and once both are permitted,
//! [`Segments::confirmed_failed`] records its final `failed` result and the segment's `segment_failed`, the segments
//! staying the one writer of a segment's results. [`Segments::observe`] takes a part's `stuck_resolved`, and a part
//! its resolution ended is never handed over again.
//!
//! **Reversals and ending** (`T-020-12`'s seams): [`Segments::observe`] takes a segment's `reversal_completed` and an
//! order's `end_requested`, which `crate::reversal` records; [`Segments::sent`] reads what a segment moved, which its
//! reversal returns in full; [`Segments::answered`] whether its answer was taken, after which a report is late; and a part that has ended hands no segment over for the first time
//! ([`SegmentsError::Ended`]).

mod balances;
mod carry_on;
mod charges;
mod drain;
pub(crate) mod journal;
mod judge;
mod kept;
mod landing;
pub mod lifecycle;
mod measured;
mod pairs;
mod ports;
mod records;
mod reopen;
mod repeats;
mod reserve;
#[cfg(test)]
mod returned;
pub mod roll_back;
mod sign;
mod unread;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use rutent_contracts::core_internal::calls::{
    AppendFailure, Decisions, Evidence, GeneralEntry, Log, Measures, Operator, Reads,
};
use rutent_contracts::core_internal::{
    About, Action, Actor, ActorKind, Answer, CatalogueChange, DecisionRequest, Effect, Entry,
    HandedOver, OrderRefusalClass, Outcome, Permit, ReadCheck, ReadOutcome, Receipt, Role,
    RouteEnd, VerifiedEntry, What,
};
use rutent_contracts::module_interface::{Identifier, PlatformRefusal};
use rutent_contracts::provider_role::{
    Operation as ProviderOperation, PayerInstruction, Refusal, ResultBody, SafeInteger, Statement,
};
use rutent_contracts::router_api::{Amount, DecisionRecord, Id, PositiveAmount, Timestamp};
use rutent_contracts::state_machine::{
    self as stm, Observed, OrderState, RecordedInput, Source, SourceKind, Standing, StateMachine,
    Subject,
};
use rutent_prov::catalogue::{Catalogue, Publisher};
use rutent_prov::module::lifecycle::LifecycleRefusal;
use rutent_prov::module::types::UnknownOutcome;
use rutent_stm::Stm;

use crate::quote::{ChargeError, Charged, Charges, Terms};
use crate::recalc::{holds_floor, left_after};
use crate::relay;
use crate::reliance::{Judgement, Reliances, Rests};
use crate::rounds::{Fresh, Issued, OperatorKey};
use crate::snapshot::{
    Clock, Exposures, HoldError, OrchestrationLog, Reading, RouteRefused, check_part,
    check_recalculated_part, record_route_refusal,
};

pub use balances::{Balance, BalanceRead};
pub use carry_on::{CarriedOn, CarryOn};
pub use drain::Uncarried;
/// What a stuck resolution's mover reuses of the segments' own writing: the drains it hands the log, its signed
/// operation and the stated entry of a statement kept (`T-020-16`).
pub(crate) use drain::{Raw as Drained, entries as drain_entries};
pub use journal::{APPEND_TRIES, Unappended};
pub(crate) use journal::{append_general, stated_entry};
/// What a segment that keeps its asset hands on, as the judge counts it: the quote shown reads it too (`T-020-07`).
pub(crate) use judge::handed_on;
pub use judge::{Began, Counted, NotCounted, Quoted, Units, begun, judge};
pub use landing::{Landed, Landings};
pub use pairs::{Unbuilt, UnbuiltPair};
pub use ports::{
    Answered, Asks, Difference, Graded, Grading, Kept, Modules, NoProxy, NotTheOneItPermits,
    ProvidersWord, RaiseDesk, RecordWanted, Short, ToGrade, ToKeep, Uses, not_permitted,
    not_permitted_asking,
};
pub use records::{MAX_RECORD_TRIES, MAX_TICK_TRIES, Read, RecordRead};
pub use reopen::Reopening;
pub use repeats::{RepeatOf, Repeated};
pub use sign::Unwritten;
pub(crate) use sign::sign as sign_operation;

/// How many fresh identifiers are drawn for a transaction before the source is taken as broken.
const DRAWS: usize = 4;

/// What the segments reach. The assembly builds it; Core's clock, catalogue and exposures are those the snapshots are
/// formed from.
pub struct Parts<'a> {
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// The catalogue: a result is attributed by its keys.
    pub catalogue: &'a Catalogue,
    /// Orchestration's handle on the log.
    pub log: &'a mut dyn OrchestrationLog,
    /// The evidence store.
    pub evidence: &'a mut dyn Evidence,
    /// Policy's one decision call.
    pub decisions: &'a mut dyn Decisions,
    /// The module platform.
    pub modules: &'a mut dyn Modules,
    /// The credential proxy's records of use.
    pub uses: &'a mut dyn Uses,
    /// The grading of a settled segment's evidence (`T-020-09`).
    pub grading: &'a mut dyn Grading,
    /// The operator key, which signs each operation Core hands over.
    pub operator_key: &'a mut dyn OperatorKey,
    /// Fresh identifiers: transactions, requests, drains, records and evidence.
    pub fresh: &'a mut dyn Fresh,
    /// The transactions the routing rounds asked under: no segment's is one of them.
    pub issued: &'a Issued,
    /// Core's record of value in flight.
    pub exposures: &'a mut Exposures,
    /// The operator's channel, which a charge above its formula is raised to (`REQ-QTE-5`, `AC-14`): the notices'
    /// own ([`crate::notice::Channel`]) where Core is assembled. A channel that delivers nothing
    /// ([`crate::notice::Unbuilt`]) leaves each raise recorded as undelivered, never unmade.
    pub channel: &'a mut dyn Operator,
}

/// One part of an order's chosen route, as Core runs it.
#[derive(Debug, Clone, Copy)]
pub struct Live<'a> {
    /// The order.
    pub order: &'a Id,
    /// The part's id in the order's plan.
    pub part: &'a Id,
    /// The id Core gave each of the part's segments in the order's plan, in the route's order.
    pub segments: &'a [Id],
    /// The router's recorded decision that chose the route.
    pub record: &'a DecisionRecord,
    /// The part's place in the chosen candidate.
    pub at: usize,
    /// The authorisation the order's value moves under (`REQ-AUZ-3`).
    pub authorisation: &'a Id,
    /// The order's origin reserve.
    pub origin_reserve: &'a Id,
    /// What the route ends at, as it stands.
    pub route: &'a RouteEnd,
    /// Who asks policy for each move: Core carrying the user's authorisation onward, or the operator acting for the
    /// user (`REQ-AUZ-9`).
    pub caller: &'a Actor,
    /// Core, acting on its own account: who writes Core's own entries.
    pub core: &'a Actor,
    /// The operator, in whose name Core signs each operation: its `acts` is their maker.
    pub operator: &'a Actor,
    /// The user's session, which a withdrawal is asked in.
    pub session: Option<&'a Id>,
    /// The order's inputs, by name; an operation carries only those its tuple's terms require.
    pub inputs: &'a BTreeMap<String, String>,
    /// The least the customer takes at the destination, as its authorisation names it: checked at each settled
    /// segment against what is evidenced there and the quotes still ahead, before the next is handed over
    /// (`REQ-ORD-27`, `AC-42`, `T-020-10`).
    pub floor: Option<&'a PositiveAmount>,
    /// The receipt of the log's `decision_record` entry for `record`, which holds the dry runs and judgements the
    /// route was evaluated with whole: what the measure records of those answers cite besides the segment's own
    /// entries (`T-020-31`). `None` where the caller can't name it: those records cite the segment's entries alone.
    pub record_entry: Option<&'a Receipt>,
}

/// A record of a private node's segments the log held when Core reopened: whose it is, what it says, and the receipt of
/// its stated entry.
#[derive(Debug, Clone)]
pub(crate) struct HeldRecord {
    pub(crate) order: String,
    pub(crate) node: String,
    pub(crate) maker: String,
    pub(crate) body: rutent_contracts::provider_role::InnerSegments,
    pub(crate) receipt: Receipt,
}

/// A provider's statement, labelled as its word: what Core passes on of it is its maker's, never rutent's
/// (`REQ-ORD-26`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvidersStatement {
    /// The provider whose word it is.
    pub maker: Id,
    /// The receipt of its stated entry.
    pub statement: Receipt,
    /// Its bytes, as received and as the platform checked them against the result's schema (`REQ-MDL-12`).
    pub bytes: Vec<u8>,
}

/// Who says a segment's outcome is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnknownBy {
    /// The provider, in a result that counts: its stated entry.
    Provider(Receipt),
    /// The platform: the module passed something out, then the operation ended with no answer (`OutcomeUnknown`).
    /// What it passed out is in the drain handed over with it.
    Platform {
        /// What ended the operation.
        refusal: PlatformRefusal,
        /// The receipt of the platform's own record of it (`HandedOver::OperationUnanswered`), which the outcome
        /// cites (`REQ-MDL-8`, `REQ-ORD-1`). `None` only where the platform reported no such record of the
        /// operation: the answer it gave couldn't be kept, say, and nothing ended it on the platform's side.
        record: Option<Receipt>,
    },
}

/// How one segment was accounted for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentOutcome {
    /// Policy didn't permit it: nothing was recorded as an effect, and nothing moved.
    NotPermitted(Answer),
    /// It wasn't handed over, or the platform refused it before its module passed anything out: nothing moved.
    NotHandedOver(PlatformRefusal),
    /// It settled, on the evidence its `segment_settled` cites; what it gave out is what the next segment moves.
    Settled {
        /// What arrived at its destination net of its charge, as its tuple's terms report it: what the next segment
        /// moves.
        amount_out: Amount,
        /// The evidence it settled on.
        evidence: Id,
    },
    /// It failed: its reversal is owed, and its value stays held.
    Failed,
    /// The provider refused it, finally or until a known time: it is failed, and its value stays held.
    Refused(Refusal),
    /// The part's withdrawal failed or was refused, with nothing moved: the part ends, cancelled, and no later
    /// segment is handed over (`REQ-ORD-40`).
    WithdrawalCancelled,
    /// Its outcome is unknown, on stated evidence.
    Unknown(UnknownBy),
    /// The provider waits on the person: its statement, labelled as its word.
    WaitingOnThePerson(ProvidersStatement),
    /// Its module answered with nothing that counts: no result, and the segment waits.
    NoResult(NotCounted),
    /// Its result counted, but its evidence doesn't settle it yet (`REQ-ORD-33`, `T-020-09`): no `segment_settled`
    /// and no `result`, the value held and the segment in flight, graded again on the next run.
    AwaitsEvidence(Short),
}

/// One segment, accounted for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounted {
    /// The segment.
    pub segment: Id,
    /// The transaction it ran under, once one was assigned.
    pub transaction: Option<Id>,
    /// The receipt of its effect's entry, once recorded.
    pub effect: Option<Receipt>,
    /// How it was accounted for.
    pub outcome: SegmentOutcome,
}

/// What running one part did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    /// The part broke the route guard: refused before any segment was handed over, the refusal recorded.
    Refused {
        /// Why.
        refused: RouteRefused,
        /// The receipt of its `order_refusal` entry.
        receipt: Receipt,
    },
    /// Its segments, in order, up to the one it stopped at.
    Segments(Vec<Accounted>),
}

/// What confirming the destination again, right before the last segment moves value, found (`REQ-ORD-24`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    /// It resolves to the owner accepted: the segment goes on.
    Same,
    /// It resolves to another owner: nothing moves, and the order waits for the customer.
    OwnerChanged,
    /// It isn't resolved yet: nothing moves, and the order waits.
    NotYet,
    /// It doesn't resolve: nothing moves, and the value stays where it rests.
    Refused,
}

/// A settled segment's actual settlement time, as its `settlement` entry recorded it (`REQ-QTE-3`, `T-020-11`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// The order.
    pub order: Id,
    /// The segment.
    pub segment: Id,
    /// Its provider.
    pub provider: Id,
    /// How long it took, in seconds.
    pub actual_seconds: u64,
    /// The time it declared with its quote, in seconds.
    pub declared_seconds: u64,
    /// The receipt of its `settlement` entry.
    pub receipt: Receipt,
}

/// Why a segment couldn't be run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentsError {
    /// The log or the evidence store refused or failed an append. Before the effect's receipt, nothing moved; after
    /// it, everything the segment gave back is kept, and running the part again resumes it from where it stopped.
    Append(AppendFailure),
    /// No operation could be written or signed for the segment.
    Unwritten(Unwritten),
    /// The part names no chosen operation at this place, or the plan's segments don't match its operations.
    Plan(&'static str),
    /// The source of fresh identifiers repeats ones Core used.
    NoFreshTransaction,
    /// The segment was handed over already (`INV-8`).
    AlreadyHandedOver(Id),
    /// The order Core follows retired the segment, its route recalculated: it is never handed over or taken on
    /// again (`INV-4`, `T-020-10`).
    Retired(Id),
    /// The order Core follows no longer takes a wait at the floor built before (the part moved on, or was declared
    /// stuck): the wait was dropped, never appended (`T-020-10b`).
    WaitNotTaken(stm::Outcome),
    /// The part is stuck, or its stuck resolution ended it, and no segment of it was carried out with something still
    /// to record: nothing of it is handed over or carried out again, and only its resolution under policy moves its
    /// value (`REQ-ORD-28`, `REQ-AUZ-4`, `T-020-11`).
    Stuck(Id),
    /// The part has ended, on request or otherwise, and none of its segments not yet handed over is handed over
    /// (`REQ-ORD-12`, `REQ-STM-6`, `T-020-12`).
    Ended(Id),
    /// The effect was acted on already (`INV-8`).
    AlreadyActed(Receipt),
    /// The segment's value couldn't be held in flight.
    Hold(HoldError),
    /// The order is a route handed on whose start no holding account's record proves yet: nothing of it is handed
    /// over until one does (`REQ-ORD-40`, `T-020-13`).
    StartUnproven(Id),
    /// A drain names something the contract can't carry; it is kept whole, not dropped.
    Uncarried(Uncarried),
    /// A settled segment's charge couldn't be checked: why. The segment is accounted for; running the part again
    /// checks it again (`REQ-QTE-5`, `T-020-14`).
    Charge(ChargeError),
}

impl From<Uncarried> for SegmentsError {
    fn from(uncarried: Uncarried) -> Self {
        SegmentsError::Uncarried(uncarried)
    }
}

impl From<AppendFailure> for SegmentsError {
    fn from(failure: AppendFailure) -> Self {
        SegmentsError::Append(failure)
    }
}

/// A segment's move whose outcome is unknown, its `unanswered` result recorded ([`Segments::unknown_move`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownMove {
    /// The receipt of its `move_value` effect.
    pub effect: Receipt,
    /// The receipt of its `unanswered` result.
    pub unanswered: Receipt,
    /// The transaction it ran under, first bound to the segment: what the evidence of its outcome is about.
    pub transaction: Id,
    /// Its provider.
    pub provider: Id,
    /// Its mover: the actor whose request policy permitted, who alone reports its outcome.
    pub mover: Actor,
}

/// What is shown beside a report or a confirmation of a move's outcome that rests on a refusal: an answer doesn't say
/// which run of the operation made it, and a refusal of a repeat says nothing of the original (`REQ-ORD-1`).
pub const REFUSED_REPEAT: &str =
    "the provider refused a repeat: that doesn't say what became of the original";

/// What is shown beside a report, a confirmation or a decline of a move its own provider answered both `failed` and
/// `settled`: the log can't say which is right, so it is checked where the value would have moved (`INV-4`).
pub const ALSO_FAILED: &str =
    "its provider also said failed: check the movement outside the provider";

/// A late statement Core took about a move whose outcome was unknown ([`Segments::late_statement`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Late {
    /// The receipt of its stated entry: the evidence a report or a confirmation of the move's outcome names.
    pub receipt: Receipt,
    /// What it says of the move.
    pub says: Says,
    /// Whether it is the move's own provider's final refusal. It says nothing of what became of the move
    /// ([`Says::Unknown`]), yet a report of the move as failed may rest on it where no answer says more, so that a move
    /// that was really refused can still be closed by a second actor ([`REFUSED_REPEAT`]). A refusal that lifts at a
    /// known time is a pause, and backs no report.
    pub refused: bool,
}

/// What a late statement says of the move it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    /// The move's own provider's result, which counts and says settled.
    Settled,
    /// The move's own provider's result, which counts and says failed.
    Failed,
    /// The move's own provider's result, which counts and says it doesn't know, or refuses: an answer doesn't say
    /// which run of the operation made it, and a refusal of a repeat says nothing of the original.
    Unknown,
    /// Another maker's: it bears out nothing of the move itself, and backs a confirmation only as another maker's.
    Nothing,
}

/// Why a late statement wasn't taken as evidence of a move's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LateRefused {
    /// The segment has no move whose outcome is unknown.
    NotUnknown,
    /// Its signature doesn't verify under a key its maker published for statements, or it is of another deployment or
    /// protocol version: it is attributable to no one.
    Unattributable,
    /// It isn't a result in its envelope, or names no transaction.
    Unreadable,
    /// It is not about the transaction the move ran under.
    OfAnotherTransaction,
    /// The move's own provider's result, which doesn't count against the operation Core signed.
    NotCounted,
    /// The log or the evidence store refused or failed an append.
    Append(AppendFailure),
}

/// A segment's unknown outcome confirmed done, to record ([`Segments::confirmed_done`]).
#[derive(Debug, Clone, Copy)]
pub struct ConfirmedDone<'a> {
    /// The order.
    pub order: &'a Id,
    /// The segment's part.
    pub part: &'a Id,
    /// The segment.
    pub segment: &'a Id,
    /// The receipt of the late result the report named, which Core took and judged settled.
    pub evidence: &'a Receipt,
}

/// Why the grading of a done confirmed on its moving provider's own statement backs nothing
/// ([`Segments::graded_into_its_registered_account`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotIntoTheRegisteredAccount {
    /// The grading is below grade 1: no public record Core checked, or a movement another segment's evidence relies
    /// on already (`REQ-ORD-38`). A later proof may still settle it.
    Ungraded,
    /// Core saw the movement and it went elsewhere than the address of the registered holding account in force of the
    /// node the route pays into: the destination the reader reported, or the account the grading names, isn't it.
    Elsewhere,
    /// There is no registered account to hold the movement to: the node the route pays into is no inner node, or no
    /// public end (off the operator's public list), or holds no account in force, or one with no address.
    NoAccount,
}

/// Why a provider's answer to Core's status question settled nothing ([`Segments::answer_settles`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerUnsettled {
    /// The segment's part stands stuck: its move settles only on a report and a confirmation by another actor
    /// ([`crate::stuck::Stuck::confirm_segment_done`]).
    Stuck,
    /// Core took no such answer of the segment's own provider, or it doesn't say settled.
    NotSettled,
    /// `CMP-EVIDENCE` has it wait.
    Waits(Short),
    /// It grades below the evidence floor the operator set on the segment's tuple, or the tuple has none.
    BelowFloor,
    /// The grading or the settlement stopped before it was recorded, an append refused say.
    Unrecorded(SegmentsError),
}

/// One segment's grading outcome as the operator greps it (the operator's ruling on #639): what it came to and why, in
/// stable tokens, with the network and route asset where the reason names them. The core host writes it as
/// `rutent-core-host: grading order=… segment=… network=… asset=… by=… outcome=… reason=…`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GradingOutcome {
    /// `settled`, `waits`, `below_floor`, `not_settled` or `unrecorded`.
    pub outcome: &'static str,
    /// Why, as one token: `settled` for a settlement; for a wait, its [`Short`]'s ([`GradingOutcome::of_short`]);
    /// `below_floor`; `stuck`, `not_settled` or `not_counted` for an answer that settled nothing; `unrecorded`; for a
    /// reversal's confirmation, its own ([`GradingOutcome::of_not_counted`]).
    pub reason: &'static str,
    /// The network the reason names, where it names one (`no_spelling`).
    pub network: Option<String>,
    /// The route asset the reason names, where it names one (`no_spelling`).
    pub asset: Option<String>,
    /// Why a reader couldn't be read, as [`crate::closing::Unreadable::token`] names it, for `reader_unreadable` alone.
    pub why: Option<&'static str>,
}

impl GradingOutcome {
    fn plain(outcome: &'static str, reason: &'static str) -> Self {
        GradingOutcome {
            outcome,
            reason,
            network: None,
            asset: None,
            why: None,
        }
    }

    /// A settlement.
    pub fn settled() -> Self {
        Self::plain("settled", "settled")
    }

    /// A status answer Core couldn't take as the segment's own provider's result ([`Segments::late_kept`]).
    pub fn not_counted() -> Self {
        Self::plain("not_settled", "not_counted")
    }

    /// A segment whose evidence doesn't settle it yet: it waits, for `short`'s reason.
    pub fn of_short(short: &Short) -> Self {
        let reason = match short {
            Short::NoPublicRecord(_) => "no_public_record",
            Short::MovementShared => "movement_shared",
            Short::NoSourceAccount => "no_source_account",
            Short::Unreadable => "result_unreadable",
            Short::Refused(_) => "evidence_refused",
            Short::ReaderUnreadable { network, why } => {
                return GradingOutcome {
                    outcome: "waits",
                    reason: "reader_unreadable",
                    network: Some(network.clone()),
                    asset: None,
                    why: Some(why.token()),
                };
            }
            Short::NoSpelling { network, asset } => {
                return GradingOutcome {
                    outcome: "waits",
                    reason: "no_spelling",
                    network: Some(network.clone()),
                    asset: Some(asset.clone()),
                    why: None,
                };
            }
        };
        Self::plain("waits", reason)
    }

    /// A reversal's confirmation that completed nothing, for `why` ([`crate::reversal::Reversals::confirm_reversal`]):
    /// `waits` where Core's own reading or question is still to come right (`no_spelling`, its network and asset filled
    /// in; `reader_unreadable`, `not_returned`, `not_final`, `reading_not_kept`, `unanswered`, `unasked`), `not_settled`
    /// where an answer came and doesn't count, with its reason in snake case (`not_confirmed`, `another_asset`,
    /// `answer_unreadable`, …).
    pub fn of_not_counted(why: &crate::reversal::NotCounted) -> Self {
        use crate::reversal::NotCounted as N;
        let (outcome, reason) = match why {
            N::NoSpelling { network, asset } => {
                return GradingOutcome {
                    outcome: "waits",
                    reason: "no_spelling",
                    network: Some(network.clone()),
                    asset: Some(asset.clone()),
                    why: None,
                };
            }
            N::ReaderUnreadable => ("waits", "reader_unreadable"),
            N::NotReturned => ("waits", "not_returned"),
            N::NotFinal => ("waits", "not_final"),
            N::ReadingNotKept => ("waits", "reading_not_kept"),
            N::Unanswered => ("waits", "unanswered"),
            N::Unasked => ("waits", "unasked"),
            N::Unattributable => ("not_settled", "unattributable"),
            N::Unreadable => ("not_settled", "answer_unreadable"),
            N::FailedProvidersOwn => ("not_settled", "failed_providers_own"),
            N::NotTheOriginReserve => ("not_settled", "not_the_origin_reserve"),
            N::SamePublisher => ("not_settled", "same_publisher"),
            N::NoPublisher => ("not_settled", "no_publisher"),
            N::AnotherQuestion => ("not_settled", "another_question"),
            N::NotConfirmed => ("not_settled", "not_confirmed"),
            N::Refused => ("not_settled", "refused"),
            N::NotItsOwn => ("not_settled", "not_its_own"),
            N::AnotherSegment => ("not_settled", "another_segment"),
            N::AnotherAsset => ("not_settled", "another_asset"),
            N::NotInFull { .. } => ("not_settled", "not_in_full"),
            // Refused, under the existing reason: no new grading name (the part was closed by its resolution).
            N::ClosedByResolution { .. } => ("not_settled", "refused"),
        };
        Self::plain(outcome, reason)
    }

    /// A status answer that settled nothing, for `why` ([`Segments::answer_settles`]).
    pub fn of_answer(why: &AnswerUnsettled) -> Self {
        match why {
            AnswerUnsettled::Waits(short) => Self::of_short(short),
            AnswerUnsettled::BelowFloor => Self::plain("below_floor", "below_floor"),
            AnswerUnsettled::Stuck => Self::plain("not_settled", "stuck"),
            AnswerUnsettled::NotSettled => Self::plain("not_settled", "not_settled"),
            AnswerUnsettled::Unrecorded(_) => Self::plain("unrecorded", "unrecorded"),
        }
    }
}

/// Why a statement kept of a move stands against a `failed` of it ([`Segments::word_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Against {
    /// It says settled, and counts.
    Settled,
    /// Its provider's result that doesn't count, or can't be read: what the operator is told of it.
    NotAccepted(&'static str),
    /// It doesn't verify now, or can't be read back.
    Unverified,
}

/// One statement kept of a move, as [`Segments::word_of`] judges it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeptWord {
    /// What it says of the move.
    pub(crate) says: Says,
    /// [`Late::refused`].
    pub(crate) refused: bool,
    /// Whether it says failed, verified now or not.
    pub(crate) failed: bool,
    /// Why no `failed` is reported or confirmed beside it.
    pub(crate) against: Option<Against>,
    /// Whether, beside a `failed`, its provider has answered both ways.
    pub(crate) contradicts: bool,
}

impl KeptWord {
    /// A statement that says nothing of the move, either way.
    pub(crate) fn nothing() -> Self {
        KeptWord {
            says: Says::Nothing,
            refused: false,
            failed: false,
            against: None,
            contradicts: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlainOutcome {
    Failed,
    RefusedOrUnknown,
}

/// The outcome of a move's result whose body reads and says plainly that it failed, was refused or is unknown.
fn plain_outcome(bytes: &[u8]) -> Option<PlainOutcome> {
    use rutent_contracts::provider_role::{
        ConversionOutcome as C, ReserveMovementOutcome as M, TransferOutcome as T,
    };
    let result: Statement<ResultBody> = serde_json::from_slice(bytes).ok()?;
    match &result.statement {
        ResultBody::Withdrawal(r) | ResultBody::Deposit(r) => match r.outcome {
            M::Failed(_) => Some(PlainOutcome::Failed),
            M::Refused(_) | M::Unknown(_) => Some(PlainOutcome::RefusedOrUnknown),
            M::Succeeded(_) | M::DryRunAccepted(_) => None,
        },
        ResultBody::Transfer(r) => match r.outcome {
            T::Failed(_) => Some(PlainOutcome::Failed),
            T::Refused(_) | T::Unknown(_) => Some(PlainOutcome::RefusedOrUnknown),
            T::Succeeded(_) | T::DryRunAccepted(_) => None,
        },
        ResultBody::Conversion(r) => match r.outcome {
            C::Failed(_) => Some(PlainOutcome::Failed),
            C::Refused(_) | C::Unknown(_) => Some(PlainOutcome::RefusedOrUnknown),
            C::Succeeded(_) | C::DryRunAccepted(_) => None,
        },
        _ => None,
    }
}

/// What the operator is told of its provider's result that stands against a `failed` without counting, naming the
/// check it fails.
fn failed_check(why: Option<&NotCounted>) -> &'static str {
    use rutent_contracts::provider_role::AmountMismatch;
    match why {
        Some(NotCounted::Unreadable) => "its provider has a result of the move Core can't read",
        Some(NotCounted::GivesOutMore) => {
            "its provider says it settled, but on terms Core doesn't accept: it gives out more than it took in, or \
             than its quote and slippage allow"
        }
        Some(NotCounted::Amounts(broken))
            if broken.contains(&AmountMismatch::UndeclaredRemainder) =>
        {
            "its provider says it settled, but on terms Core doesn't accept: it took in less than stated, where no \
             remainder is declared"
        }
        Some(NotCounted::Amounts(broken))
            if broken.contains(&AmountMismatch::FeeInAnotherAsset) =>
        {
            "its provider says it settled, but on terms Core doesn't accept: its fee is in another asset than the one \
             taken in"
        }
        Some(NotCounted::Amounts(_)) => {
            "its provider says it settled, but on terms Core doesn't accept: its amounts break the operation's rules"
        }
        _ => {
            "its provider has a result of the move Core doesn't accept as an answer to the operation it signed"
        }
    }
}

/// A later statement judged ([`Segments::judged_late`]).
struct Judged {
    /// What it says of the move.
    says: Says,
    /// [`Late::refused`].
    refused: bool,
    /// Whether it retires the payer instruction held for a withdrawal: a settled or failed result, and a refusal final
    /// or lifting at a known time, after which the payer is asked for nothing more.
    retires: bool,
    /// What it counted for, where it says settled.
    counted: Option<Counted>,
    /// Whether it is the reserve's own word about the part's withdrawal.
    withdrawal: bool,
}

/// Why a late result didn't grade ([`Segments::grade_late`]).
enum Ungraded {
    /// Core took no such result of the segment's own provider, or it doesn't say settled.
    NotSettled,
    /// `CMP-EVIDENCE` has it wait.
    Waits(Short),
    /// The grading stopped: an append refused, say.
    Stopped(SegmentsError),
}

/// What a settled result says, as the segment's settlement needs it.
struct Figures {
    amount_in: String,
    amount_out: String,
    fee: rutent_contracts::provider_role::Fee,
    handed_on: String,
}

/// A result that counted, to settle a segment on.
struct On<'a> {
    stated: &'a Receipt,
    bytes: &'a [u8],
    figures: &'a Figures,
    /// Carried out late, on a move's confirmation ([`Segments::confirmed_done`]).
    late: bool,
    /// Only whether it grades is asked: nothing is recorded.
    grade_only: bool,
}

/// What settling a result came to.
enum Settle {
    Waits(Short),
    Graded,
    Settled { amount_out: Amount, evidence: Id },
}

/// A late statement kept for a move whose outcome is unknown.
#[derive(Debug, Clone)]
struct LateKept {
    /// Its stated entry, until the log takes it; none where Core kept the statement already ([`Segments::late_kept`]).
    entry: Option<GeneralEntry>,
    /// The receipt of its stated entry, once the log took it.
    receipt: Option<Receipt>,
    bytes: Vec<u8>,
    says: Says,
    counted: Option<Counted>,
}

/// A segment's unknown outcome confirmed failed, to record ([`Segments::confirmed_failed`]).
pub struct Confirmed<'a> {
    /// Orchestration's handle on the log.
    pub log: &'a mut dyn Log,
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// The module platform, which the failed segment ends on.
    pub modules: &'a mut dyn Modules,
    /// Fresh identifiers: the input's record id.
    pub fresh: &'a mut dyn Fresh,
    /// Core, which writes the result and the input.
    pub core: &'a Actor,
    /// The order.
    pub order: &'a Id,
    /// The segment's part.
    pub part: &'a Id,
    /// The segment.
    pub segment: &'a Id,
}

/// An order's state and its age, as a reader policy allowed reads it (`REQ-ORD-5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The order.
    pub order: Id,
    /// The order's state.
    pub state: OrderState,
    /// Each part's state, by its id.
    pub parts: Vec<(Id, OrderState)>,
    /// When the order reached its state, by Core's clock.
    pub since: Timestamp,
    /// How long it has been in it, in whole seconds, by Core's clock.
    pub age_seconds: u64,
}

/// Why an order's state wasn't read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusError {
    /// Policy couldn't record the check, so it answered nothing.
    Append(AppendFailure),
    /// Core tracks no such order.
    Unknown,
    /// The read isn't answered: policy refused it, whatever its reason, which stays in the log alone, so a refused
    /// reader can't tell an order that exists from one that doesn't (`REQ-AUZ-7`, as `T-023-01`'s notices).
    NotReadable,
}

/// A promotion to carry out: the release staged at `provider` that `version` names, asked by `caller`.
#[derive(Debug, Clone, Copy)]
pub struct Promotion<'a> {
    /// The provider.
    pub provider: &'a Id,
    /// The staged version to put in force.
    pub version: &'a Id,
    /// Who asks: the operator's login, which policy decides and the platform records as `by`.
    pub caller: &'a Actor,
    /// Core, which writes the effect and its result.
    pub core: &'a Actor,
}

/// Why a promotion wasn't carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromoteRefused {
    /// The provider has nothing staged.
    NothingStaged,
    /// The version asked for isn't the one staged now: a permit to promote one release promotes no other. Policy
    /// permitted the caller, and no effect was recorded.
    NotTheStagedVersion {
        /// The version staged.
        staged: String,
    },
    /// Policy didn't permit it: no effect was recorded.
    NotPermitted(Answer),
    /// The log refused or failed an append: before the effect's receipt nothing changed.
    Append(AppendFailure),
    /// The platform refused: the effect's result is `failed`, and nothing changed.
    Lifecycle(LifecycleRefusal),
}

impl From<AppendFailure> for PromoteRefused {
    fn from(failure: AppendFailure) -> Self {
        PromoteRefused::Append(failure)
    }
}

/// A part's wait at its floor: its `waiting_at_floor` input and entry, built once and appended unchanged until the
/// log gives its receipt (`INV-8`), or dropped where the log refuses it or the order Core follows no longer takes it
/// (`T-020-10b`). Each wait is its own: a part that waits again at the same node records a second.
#[derive(Debug, Clone)]
struct FloorWait {
    input: RecordedInput,
    entry: GeneralEntry,
    receipt: Option<Receipt>,
}

/// One step of a segment's record: the entry, built once and appended again unchanged until the log gives its
/// receipt, so a retried step is one entry (`INV-8`).
#[derive(Debug, Clone)]
struct Step {
    entry: GeneralEntry,
    receipt: Option<Receipt>,
}

/// A segment from its permit until its outcome is final: everything it needs to go on from where it stopped, and
/// everything it gave back, kept before any step that can fail.
#[derive(Debug, Clone)]
struct InFlight {
    place: usize,
    transaction: Id,
    provider: Id,
    /// Who asked policy for the move: its mover, who alone reports its outcome once unknown
    /// (`outcome-report-rests-on-its-move`).
    caller: Actor,
    statement: Statement<ProviderOperation>,
    /// What it began under: the instant and the protocol versions in force then, kept with the segment so a cutover moved
    /// since changes nothing for it (`REQ-PRT-2`, `T-020-54`).
    began: Began,
    effect: Option<Effect>,
    begun: bool,
    carried: bool,
    answered: Option<Answered>,
    started: Option<Reading>,
    /// What the platform reported of an operation that ended with no answer: kept here, with the segment, as well as
    /// handed to the log as `HandedOver::OperationUnanswered`.
    unknown: Vec<UnknownOutcome>,
    steps: BTreeMap<&'static str, Step>,
    evidence: Option<(Id, Timestamp)>,
    /// What the grading settled it on, built once: the evidence `segment_settled` cites, and its entries.
    graded: Option<(Id, Vec<Step>)>,
    /// The statement that grading graded: another one (a later answer to Core's status question, or the late result
    /// a confirmation names) is graded anew while nothing of the grading is appended (#634).
    graded_on: Option<Receipt>,
    /// The statements its grading asked to have kept, each under its key, built once and appended before the grading
    /// (`T-020-32`).
    kept: Option<Vec<(String, Step)>>,
    /// Its fee records, built once, appended after `segment_settled` (`REQ-AUD-11`).
    fees: Option<Vec<Step>>,
    ended: bool,
    outcome: Option<SegmentOutcome>,
    /// What its provider charged, as its result that counted states it, with what the check needs of it: kept once
    /// it settled (`T-020-14`).
    charged: Option<Charged>,
    /// What its result that counted states of what it gave out at its destination, its charge within it where its
    /// tuple reports gross: the figure the executed price is made of (`REQ-QTE-7`, `T-020-47`).
    stated_out: Option<Amount>,
    /// What it reports having given out, for the segment after it (`T-020-35`).
    reported: Option<pairs::Sent>,
    /// The platform's refusal to begin it, kept before its result is appended.
    begin_refused: Option<PlatformRefusal>,
    /// The first verdict on what it gave back, kept: a later try reads the same, whatever changed since.
    verdict: Option<Result<Counted, NotCounted>>,
    /// The drains taken for it, by id: their errors are its own.
    drains: Vec<Id>,
    /// The drain of its record, which reaches the log before its result.
    record: Option<Id>,
    /// The late statements taken about it while its outcome was unknown, by their bytes (`T-020-20`).
    late: BTreeMap<Vec<u8>, LateKept>,
    /// The names of the inputs its operation carries (`T-020-23`).
    carries: Vec<String>,
    /// The judgements those inputs rest on, as declared when it was handed over: the provider's reliance on each is
    /// appended before anything of the segment is, and before its operation is sent (`REQ-CPL-12`, `T-020-23`).
    relies: Vec<Judgement>,
    /// What its operation priced, to measure against what it came to (`T-020-31`).
    priced: measured::Priced,
    /// Rebuilt from the log by a Core that reopened (`T-020-46`): carried out, its answer, if any, gone with the Core
    /// that stopped, so it is never carried out again, and with no final outcome it stays in flight.
    reopened: bool,
    /// Rebuilt by a Core that reopened with its provider's answer, or its evidence, in the log, though the answer isn't
    /// taken up again (its grading cut short): it is not one to carry on (`T-020-61`, item 8), and waits for the stuck check.
    answer_logged: bool,
    /// Carried on once by a Core that reopened (`T-020-61`, item 8): asked its status, or repeated, and not again.
    carried_on: bool,
    /// Whether the withdrawal's own reserve said, in a word counted as its own, that this flight's transaction ended:
    /// it succeeded, failed, or was refused, for good or until a known time, whatever that word's `made_at`, settled on
    /// or not (a success below the evidence floor included). Its payer instruction is then retired for good: no later
    /// word about the transaction, however it arrives, hands the payer one again (provider-role 5.0.0). It goes with
    /// the flight, so a new transaction for the segment starts without it; a Core that reopens rebuilds it from the
    /// same statements (`Segments::reopened`).
    payer_instruction_ended: bool,
    /// The answers its operation was evaluated with: its provider's dry runs, a verifier's judgements.
    heard: Vec<measured::Heard>,
    /// The entry that carries those answers: the order's `decision_record` entry.
    record_entry: Option<Receipt>,
}

/// One drain, kept whole until each of its items is appended.
#[derive(Debug, Clone)]
struct Drain {
    id: Id,
    at: Timestamp,
    who: Actor,
    raw: drain::Raw,
    appended: usize,
    /// The receipts of the platform's records of operations that ended with no answer this drain appended, by
    /// transaction, until they are moved to the segments' register.
    unanswered: Vec<(String, Receipt)>,
}

/// An order whose state Core follows, and when it reached it.
#[derive(Debug, Clone)]
struct Tracked {
    order: stm::Order,
    since: Reading,
}

/// A carry-on's result the log couldn't take now, to be written first on the segment's next carry-on.
#[derive(Debug, Clone)]
pub(crate) struct UnwrittenCarryOn {
    /// The carry-on effect's receipt.
    pub(crate) effect: Receipt,
    /// The result's outcome.
    pub(crate) outcome: rutent_contracts::core_internal::Outcome,
    /// The result's time.
    pub(crate) at: Timestamp,
    /// The answer the segment takes once the result is written, if any.
    pub(crate) answer: Option<Vec<u8>>,
}

/// Core's record of the segments it handed over, kept across orders by the assembly: the effects acted on, the
/// transactions assigned, the drains not yet appended, each segment from its permit to its final outcome, and the
/// orders followed. A Core that reopens rebuilds it from the log ([`Segments::reopened`], `T-020-46`): the effects
/// acted on are every effect the log holds, so no second `move_value` follows a restart.
#[derive(Debug, Clone, Default)]
pub struct Segments {
    /// The transaction a move's refused or failed attempt claimed, by order and segment, with the provider it was claimed for,
    /// until the move's effect is built: the next try of that segment goes under it, so a policy that keeps refusing claims
    /// one transaction, not one a try. Never another segment's, never another provider's; in memory only, so a restart draws
    /// a fresh one.
    kept_moves: kept::KeptMoves,
    /// Whether the last segment of a part is held to a confirmation of its destination before it is first handed over
    /// ([`Segments::confirm_destinations`]); a deployment switches it on, and a run driven by hand without it goes on
    /// as it always did.
    confirming: bool,
    /// The confirmation the caller gave for an order's next attempt at its last segment, by order: consumed by it, so
    /// each attempt is confirmed afresh.
    confirmed: BTreeMap<String, Confirmation>,
    /// The orders whose part stopped before its last segment for want of a confirmation, and the ones whose confirmation
    /// wasn't the owner accepted, with what it was: read once by the caller ([`Segments::asked_to_confirm`],
    /// [`Segments::not_confirmed`]).
    to_confirm: BTreeMap<String, Id>,
    /// The segment of an order, and its provider, that its last run left unbegun because the provider's releases are held
    /// until the operator confirms them: read once by the caller ([`Segments::waiting_on_release`]).
    release_waits: BTreeMap<String, (Id, Id)>,
    not_confirmed: BTreeMap<String, Confirmation>,
    /// The payer instruction each part's withdrawal's signed result carries, by order and segment, as it arrived in the
    /// reserve's statement, once that statement's signature verified and its instruction passed the contract's check
    /// (provider-role 5.0.0): read by the caller for the order's caller ([`Segments::payer_instructions`]), never
    /// rebuilt nor read here. Taken from every result of the withdrawal that counts as its reserve's own: its answer, a
    /// carried-on answer, a later statement and an answer to Core's status question. One made later replaces it
    /// ([`replaces`]); one that says the withdrawal ended drops it and marks the flight, so none is taken again for that
    /// transaction. A Core that reopens takes it again from the statements the evidence store keeps, verified again
    /// ([`Segments::reopened`]).
    payer_instructions: BTreeMap<(String, String), HeldPayerInstruction>,
    /// A carry-on's result the log couldn't take now, by order and segment: its effect's receipt, its outcome, its time
    /// and the answer the segment takes of what came back, written before anything else is tried for the segment, so a
    /// carry-on effect is never followed by a second one without its result (`T-020-60` item (8), from the check of
    /// `T-020-61` at `7557cd9e`). A reopened Core rebuilds each from the log's carry-on effects with no result.
    carry_unwritten: BTreeMap<(String, String), UnwrittenCarryOn>,
    acted: BTreeSet<String>,
    /// The segments, by order and segment, whose move policy was asked to decide, permitted or not: tried, whatever
    /// came of it, so a recalculation may start from a route whose move policy refused with no flight kept
    /// (`T-020-60` item (8)). A reopened Core rebuilds it from the log's decisions.
    moves_decided: BTreeSet<(String, String)>,
    /// The records of private nodes already asked for while a segment was graded, by order, segment, node and provider:
    /// a segment graded again while it waits asks nothing and appends nothing more (`T-020-58`). A Core that reopens
    /// asks again, once.
    records_read: BTreeSet<(String, String, String, String)>,
    /// How often each node-record read was tried, by order, segment, node and provider: the reads the log holds as
    /// `read_node_record` effects, and when the last was put (`T-020-67`). A read Core didn't take is asked again only when
    /// the retry cadence has passed, and no more than [`MAX_RECORD_TRIES`] times; a Core that reopens rebuilds it from the
    /// log's effects, so a restart neither starts the count again nor presses a publisher before its cadence.
    record_tries: BTreeMap<(String, String, String, String), records::Tries>,
    /// How often a node-record read Core didn't take is asked again, in seconds, where the deployment sets it
    /// ([`Segments::set_record_retry_seconds`]); the schedule's own cadence for the publishers' records otherwise.
    record_retry: Option<u64>,
    /// How often the tick asked each read, by order, segment, node and provider, while this Core lives (its own bound).
    tick_tries: BTreeMap<(String, String, String, String), u32>,
    /// When the tick last asked each read, in whole seconds: the tick's own due time.
    tick_last: BTreeMap<(String, String, String, String), u64>,
    /// The reads whose record the tick took, each with the transactions that record was about: the tick asks for no more
    /// of them while what it would ask about is among those, and asks again once a later segment's transaction isn't, so
    /// the books never keep an early record lacking it (#351's round 3). The grading, which the tick's answer feeds, asks
    /// for none either.
    tick_done: BTreeMap<(String, String, String, String), BTreeSet<String>>,
    /// The publishers' records of private nodes the log held when Core reopened, by what they say (`T-020-58`): a record
    /// read again after a restart, signed afresh, that says the same of the same order and node is not kept a second
    /// time, and cites the receipt the log gave the first.
    records_held: Vec<HeldRecord>,
    /// The receipt of the platform's record that the operation of a transaction ended with no answer.
    unanswered: BTreeMap<String, Receipt>,
    transactions: BTreeSet<String>,
    undelivered: Vec<Drain>,
    flights: BTreeMap<(String, String), InFlight>,
    orders: BTreeMap<String, Tracked>,
    /// The stuck parts whose resolution moved all their value, by order and part: they hold nothing, and take no
    /// rest hold (`T-020-11`).
    resolved: BTreeSet<(String, String)>,
    /// Each part's waits at its floor, in order, by order and part (`T-020-10b`).
    floor_waits: BTreeMap<(String, String), Vec<FloorWait>>,
    /// The refusal each part's guard recorded before a segment's first hand-over, by order and part: recorded once,
    /// and answered as recorded while the guard refuses for the same reason (`T-020-09`). Cleared when the guard
    /// passes at a hand-over: a later refusal is a new episode.
    refused: BTreeMap<(String, String), (RouteRefused, Receipt)>,
    /// The guard's refusals a Core that reopened found in the log, by order and the decision record of the route
    /// refused (`T-020-46`): the entry names no reason, so while the guard refuses that route the entry the log took
    /// is the answer, and none is recorded again.
    refused_in_log: BTreeMap<(String, String), Receipt>,
    /// The routes handed on whose start the holding account's own record proved, by order (`T-020-13`).
    proven: BTreeSet<String>,
    /// The charges checked against the formulas that bound them, each segment's once (`REQ-QTE-5`, `T-020-14`).
    charges: Charges,
    /// The terms the providers stated, with their times (`REQ-QTE-6`, `T-020-14`).
    terms: Terms,
    /// The judgements an order's inputs rest on, and the reliance entries written for them (`REQ-CPL-12`,
    /// `T-020-23`).
    reliances: Reliances,
    /// The measure records segments' endings and completed reversals gave, for the writer (`T-020-31`).
    measuring: measured::Measuring,
    /// The pairs of reports segments' ends gave, for the comparison (`T-020-35`).
    pairing: pairs::Pairing,
    /// The value landed in holding accounts, by segment (`T-020-33`).
    landing: landing::Landing,
    /// The value a reversal brought back to the held node a linked order's first move left, by that move's segment: the
    /// node, the asset and what the move took in, kept when the reversal completes, so what is landed for it there is
    /// released once the value leaves again, also after a recalculation retired the segment (`INV-1`, `T-020-56`).
    returned: BTreeMap<(String, String), (String, String, Amount)>,
    /// The segments a reopened Core holds as handed over whose operation it couldn't read back, with their effects'
    /// receipts: never handed over again, and in motion (`T-020-46`, `INV-8`).
    unread: BTreeMap<(String, String), unread::Unread>,
    /// The transactions of the reversals Core carried out for each order: what a private node's publisher's record may
    /// list besides the order's segments, and be read (`REQ-ORD-41`, `T-020-47`).
    reversal_txs: BTreeMap<String, Vec<Id>>,
    /// The routes each order ran: the record that chose its first route and each route recalculated since, in the order
    /// the log took them, rebuilt with the order's state by a Core that reopens (`T-020-47`).
    routes_ran: BTreeMap<String, (Id, Vec<Recalculated>)>,
    /// What the log kept as the holder of a public node an order's value was paid into, by order, segment and node (F1, M1): rebuilt
    /// from the log's evidence by a Core that reopens.
    kept: BTreeMap<(String, String, String), reserve::KeptHolder>,
    /// The receipt of each segment's first evidence entry, by order and segment: what a raise at the node it paid into
    /// cites where nothing was kept.
    evidence_of: BTreeMap<(String, String), Receipt>,
    /// The reserve-owned node refusals already raised, by order, node and finding: once each.
    reserve_raised: std::collections::HashSet<(
        String,
        String,
        rutent_contracts::core_internal::ReserveHolding,
    )>,
}

/// A payer instruction the segments hold for a part's withdrawal ([`Segments::payer_instructions`]): the part, by its
/// place in the chosen route and its id, and the instruction as its reserve signed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeldPayerInstruction {
    pub(crate) part_at: usize,
    pub(crate) part: Id,
    pub(crate) instruction: PayerInstruction,
    /// When the reserve says it made the statement carrying it ([`MadeAt`]).
    pub(crate) made_at: MadeAt,
}

/// When a reserve says it made a statement carrying a payer instruction, as RFC 3339 UTC orders it: the whole seconds
/// as written, and the fraction padded to nine digits. A time that isn't in that form reads as `None`, which is never
/// later than another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MadeAt(Option<(String, String)>);

impl MadeAt {
    fn of(time: &str) -> Self {
        let read = || {
            let body = time.strip_suffix('Z')?;
            let (seconds, fraction) = body.split_once('.').unwrap_or((body, ""));
            let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
            if seconds.len() != 19 || fraction.len() > 9 || !digits(fraction) {
                return None;
            }
            if body.contains('.') && fraction.is_empty() {
                return None;
            }
            Some((seconds.to_owned(), format!("{fraction:0<9}")))
        };
        Self(read())
    }

    /// Whether a statement made at `self` was made strictly later than one made at `held`. One whose time can't be read
    /// is later than none.
    fn later_than(&self, held: &Self) -> bool {
        self.0.is_some() && self > held
    }
}

/// Whether the instruction `taken`, carried by a statement made at the time it is paired with, replaces the one held
/// (provider-role 5.0.0): one made strictly later does; of two made at the same time, the one valid strictly later
/// does; one made earlier never does, whatever its validity. Where both times and both validities are the same, or one
/// can't be read, the first held stays. No clock is read, so a live Core and a reopened one rule alike.
pub(crate) fn replaces(
    taken: &(PayerInstruction, MadeAt),
    held: &(PayerInstruction, MadeAt),
) -> bool {
    taken.1.later_than(&held.1)
        || (taken.1.0.is_some()
            && taken.1 == held.1
            && MadeAt::of(&taken.0.valid_until).later_than(&MadeAt::of(&held.0.valid_until)))
}

/// The payer instruction `bytes`, a withdrawal's result whose signature its caller verified, carries, where it passes
/// the contract's check (provider-role 5.0.0): as it arrived, never rebuilt. `None` where it carries none, or one that
/// fails the check.
pub(crate) fn payer_instruction_in(bytes: &[u8]) -> Option<PayerInstruction> {
    payer_instruction_made(bytes).map(|(instruction, _)| instruction)
}

/// [`payer_instruction_in`], with when the statement carrying it says it was made: for a status answer, the result it
/// carries, which holds the instruction; for any other, the statement itself.
pub(crate) fn payer_instruction_made(bytes: &[u8]) -> Option<(PayerInstruction, MadeAt)> {
    use rutent_contracts::provider_role::{StatusOutcome, StatusQueryResult};
    let result = serde_json::from_slice::<Statement<ResultBody>>(bytes).ok()?;
    rutent_contracts::provider_role::check_payer_instruction(&result).ok()?;
    let instruction = result.statement.payer_instruction().cloned()?;
    let made_at = match &result.statement {
        ResultBody::StatusQuery(StatusQueryResult {
            outcome: StatusOutcome::Answered(answered),
            ..
        }) => &answered.result.made_at,
        _ => &result.made_at,
    };
    Some((instruction, MadeAt::of(made_at)))
}

/// What a held instruction becomes given another the reserve signed, `taken` (provider-role 5.0.0): the one taken where
/// none is held or it replaces the one held ([`replaces`]), else the one held.
pub(crate) fn newer_of(
    held: Option<(PayerInstruction, MadeAt)>,
    taken: Option<(PayerInstruction, MadeAt)>,
) -> Option<(PayerInstruction, MadeAt)> {
    match (held, taken) {
        (Some(held), Some(taken)) if !replaces(&taken, &held) => Some(held),
        (held, None) => held,
        (_, taken) => taken,
    }
}

/// A route recalculated for a part of an order: the record that chose it, and how many of the part's segments had
/// settled by then, which is what ran on the routes before it ([`Segments::routes_ran`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalculated {
    /// The part.
    pub part: Id,
    /// The router's decision record of the new route, by id.
    pub record: Id,
    /// How many of the part's segments had settled when it was recalculated.
    pub settled_before: usize,
}

/// A value a segment left at an inner node ([`Segments::values_at_nodes`]): the segment, by order and segment, the
/// node, the asset, the amount and where it stands there.
type ValueAtNode = ((String, String), String, String, Amount, AtNode);

/// The landing of the value a reversal of `segment` of `order` brought back to the held node the segment left: its own,
/// apart from the segment's landing at the node it brought the value to (`T-020-57`).
fn returned_at(order: &str, segment: &str) -> (String, String) {
    (order.to_owned(), format!("{segment}{RETURNED}"))
}

/// What marks a return's landing apart from its segment's: no segment identifier holds it.
const RETURNED: &str = "\u{0}returned";

/// Where a settled segment's value stands at the inner node it settled at ([`Segments::settled_at_node`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtNode {
    /// It rests there.
    Rests,
    /// It moved on with the segment out of the node, or came back with this one's reversal: a landing of it is
    /// released.
    MovedOn,
    /// Its part's resolution or hand-on took it: the move that did accounts for it at the node.
    LeftByResolution,
}

/// A segment's final outcome: one after which nothing more is recorded on it here.
fn is_final(outcome: &SegmentOutcome) -> bool {
    matches!(
        outcome,
        SegmentOutcome::NotHandedOver(_)
            | SegmentOutcome::Settled { .. }
            | SegmentOutcome::Failed
            | SegmentOutcome::Refused(_)
            | SegmentOutcome::WithdrawalCancelled
    )
}

/// How a later statement is taken.
#[derive(Clone, Copy)]
enum Taking {
    /// As it arrives: what it carries for the payer is handed on, and it is judged with today's keys.
    Told,
    /// Held as evidence for a reader of what is kept, nothing of it handed on; with `verified_then`, judged with the
    /// key as it was when the log verified it.
    Held { verified_then: bool },
}

impl Segments {
    /// The statements its segments built that the log has not taken ([`crate::pending`]).
    pub(crate) fn unwritten(&mut self) -> impl Iterator<Item = crate::pending::Unwritten<'_>> {
        self.flights.values_mut().flat_map(|flight| {
            let kept = flight.kept.iter_mut().flatten().map(|(_, step)| step);
            let steps = flight
                .steps
                .values_mut()
                .chain(kept)
                .map(|step| (Cow::Borrowed(&step.entry), &mut step.receipt));
            let late = flight.late.values_mut().filter_map(|kept| {
                let receipt = &mut kept.receipt;
                kept.entry.as_ref().map(|e| (Cow::Borrowed(e), receipt))
            });
            steps.chain(late)
        })
    }

    /// Nothing handed over yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Holds the last segment of every part to a confirmation of its destination before it is first handed over
    /// (`REQ-ORD-24`): [`Segments::run_part`] stops before it, handing nothing over, and the order is
    /// [`Segments::asked_to_confirm`] until the caller has given [`Segments::confirmed`] for it; where the confirmation
    /// isn't the same owner it hands nothing over, and the order is [`Segments::not_confirmed`].
    pub fn confirm_destinations(&mut self) {
        self.confirming = true;
    }

    /// The caller's confirmation of `order`'s destination, for its next attempt at the last segment of a part: used by
    /// that attempt once.
    pub fn confirmed(&mut self, order: &Id, confirmation: Confirmation) {
        self.confirmed
            .insert(order.as_str().to_owned(), confirmation);
    }

    /// The last segment of `order`, where its last run stopped before it for want of a confirmation of its destination,
    /// read once.
    pub fn asked_to_confirm(&mut self, order: &Id) -> Option<Id> {
        self.to_confirm.remove(order.as_str())
    }

    /// The segment of `order`, and its provider, that its last run left unbegun because the provider's releases are held
    /// until the operator confirms them (`confirm_releases`, `T-013-11`), read once. Nothing of it was recorded: no
    /// hold, no question, no effect, no transaction claimed; a later run begins it once the provider is confirmed.
    pub fn waiting_on_release(&mut self, order: &Id) -> Option<(Id, Id)> {
        self.release_waits.remove(order.as_str())
    }

    /// The payer instructions the signed results of `order`'s withdrawals carry, by part, as each reserve signed them
    /// (provider-role 5.0.0): for the order's caller to hand the payer, unchanged, while the payer may still act on
    /// them. One is retired, handed on no more, once its withdrawal's outcome is final (it succeeded: the payer paid; it
    /// failed or was refused: the part is cancelled), once its part ended, was resolved or handed on, or was
    /// recalculated, and once Core no longer follows the segment; what is retired is dropped here, every order's at
    /// once, so an order that ended leaves nothing behind. The statement it came in stays in the log and the evidence
    /// store, untouched. Its `valid_until` is held at Core's clock where it is told ([`crate::intake::Intake`]).
    pub fn payer_instructions(&mut self, order: &Id) -> Vec<(usize, PayerInstruction)> {
        let retired: Vec<(String, String)> = self
            .payer_instructions
            .iter()
            .filter(|((o, segment), held)| self.payer_instruction_retired(o, segment, &held.part))
            .map(|(key, _)| key.clone())
            .collect();
        for key in retired {
            self.payer_instructions.remove(&key);
        }
        self.payer_instructions
            .iter()
            .filter(|((o, _), _)| o == order.as_str())
            .map(|(_, held)| (held.part_at, held.instruction.clone()))
            .collect()
    }

    /// How many payer instructions the segments hold, every order's, retired ones not yet dropped included: what a
    /// test reads to see an order that ended leaves none behind.
    pub fn held_payer_instructions(&self) -> usize {
        self.payer_instructions.len()
    }

    /// Whether the payer instruction held for `segment` of `order`, the withdrawal of `part`, is retired
    /// ([`Segments::payer_instructions`]).
    fn payer_instruction_retired(&self, order: &str, segment: &str, part: &Id) -> bool {
        let Some(flight) = self.flights.get(&(order.to_owned(), segment.to_owned())) else {
            return true;
        };
        let Some(order) = Id::new(order) else {
            return true;
        };
        flight.ended
            || flight.outcome.as_ref().is_some_and(is_final)
            || self.ended(&order, part)
            || self.ended_by_resolution(&order, part)
            || self
                .routes_ran(&order)
                .is_some_and(|(_, later)| later.iter().any(|r| &r.part == part))
    }

    /// What a result of the withdrawal of `live`'s part at `at`, counted as its reserve's own (its signature verified),
    /// does to the payer instruction held for it (provider-role 5.0.0): one that says the withdrawal ended (`ends`:
    /// succeeded, failed, or refused, for good or until a known time, whatever its `made_at`, settled on or not)
    /// retires it and marks the flight, and once the flight is marked none is taken again for its transaction, whatever
    /// arrives after; any other takes the one it carries, where it passes the contract's check, as it arrived, unless
    /// it doesn't replace the one held ([`replaces`]), and keeps the one held where it carries none. The mark is
    /// checked before anything is inserted, on every path that comes here: the first result, a late answer the platform
    /// hands over and a later statement.
    fn take_payer_instruction(
        &mut self,
        live: &Live<'_>,
        at: &(String, String),
        bytes: &[u8],
        ends: bool,
    ) {
        if ends {
            self.payer_instructions.remove(at);
            if let Some(flight) = self.flights.get_mut(at) {
                flight.payer_instruction_ended = true;
            }
            return;
        }
        if self
            .flights
            .get(at)
            .is_none_or(|flight| flight.payer_instruction_ended)
        {
            return;
        }
        let Some((instruction, made_at)) = payer_instruction_made(bytes) else {
            return;
        };
        let taken = (instruction, made_at);
        if self.payer_instructions.get(at).is_some_and(|held| {
            !replaces(&taken, &(held.instruction.clone(), held.made_at.clone()))
        }) {
            return;
        }
        let (instruction, made_at) = taken;
        self.payer_instructions.insert(
            at.clone(),
            HeldPayerInstruction {
                part_at: live.at,
                part: live.part.clone(),
                instruction,
                made_at,
            },
        );
    }

    /// What the destination was confirmed as, if the last run of `order` stopped before its last segment because it
    /// wasn't the owner accepted, read once.
    pub fn not_confirmed(&mut self, order: &Id) -> Option<Confirmation> {
        self.not_confirmed.remove(order.as_str())
    }

    /// Declares that the order's input `input` rests on `judgement`, a reserve's or a verifier's, the stated entry of
    /// which the log holds at its receipt. A provider handed that input is recorded as relying on the judgement, in a
    /// `reliance` entry appended before its operation is sent; where the log refuses the entry, nothing is sent
    /// (`REQ-CPL-12`, `T-020-23`). To be declared before the segment that carries the input is handed over: one
    /// already handed over is [`Rests::TooLate`], since its reliance would be written after the send. The declaration
    /// stands for the segments after it.
    ///
    /// **What it is kept for** (`T-020-68`, the third security pass's L9). No production path calls it: Core declares
    /// its own reliances with [`Segments::declare_cited`], on whatever stated judgement an operation's eligibility
    /// figure cites, a reserve's included, and `REQ-CPL-8` is met by the reserve's own attributed answer to its own
    /// segment. It is the by-hand seam for a deployment whose inputs rest on a judgement no figure cites, which v0 has
    /// none of, and the one the reliance write path's own tests drive (`conformance/scenarios/tests/reliance.rs`,
    /// `stuck_mover.rs`): what a declaration does once made is the same whoever made it. A declaration moves nothing and
    /// decides nothing; it only adds a `reliance` entry before a send, which the log holds to the judgement it names.
    pub fn rests_on(&mut self, order: &Id, input: &str, judgement: Judgement) -> Result<(), Rests> {
        let carried = self.flights.iter().any(|((o, _), flight)| {
            o == order.as_str() && flight.carries.iter().any(|name| name == input)
        });
        // Kept even where it is late, so every segment handed over after it, and the stuck mover's, writes its
        // reliance; only the one already sent goes without, which the caller is told.
        self.reliances.rests_on(order, input, judgement)?;
        if carried {
            return Err(Rests::TooLate);
        }
        Ok(())
    }

    /// Core's own declarations of what the live part's inputs rest on, made as it hands the part's segments over
    /// (`REQ-CPL-12`, `T-020-61`): for each segment not yet handed over, every input its operation carries rests on the
    /// verifier's judgement that the operation's eligibility figure cites, its stated entry found in the log by `found`
    /// ([`crate::reliance::stated_judgement`]). A provider handed one of those inputs is then recorded as relying on that
    /// judgement before its operation is sent, as [`Segments::rests_on`] records it. An operation that cites no
    /// judgement, or one the log doesn't hold, declares nothing; an input that rests on another judgement already
    /// keeps the first ([`Rests::Another`]: one input rests on one judgement). Declared again on every run, it changes
    /// nothing. Answers what was declared: the segment, the input and the judgement.
    pub fn declare_cited(
        &mut self,
        live: &Live<'_>,
        found: &mut dyn FnMut(
            &Statement<rutent_contracts::provider_role::Judgement>,
        ) -> Option<Judgement>,
    ) -> Vec<(Id, String, Judgement)> {
        let mut declared = Vec::new();
        let Some(part) = live.record.chosen().and_then(|c| c.parts.get(live.at)) else {
            return declared;
        };
        for (segment, operation) in live.segments.iter().zip(part.operations.iter()) {
            let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
            if self.flights.contains_key(&at) {
                continue;
            }
            let Some(cited) = sign::cited(live.record, operation) else {
                continue;
            };
            let judgement = operation.figures.iter().find_map(|id| {
                live.record
                    .snapshot
                    .figures
                    .iter()
                    .find(|f| &f.figure_id == id)
                    .and_then(|f| match &f.value {
                        rutent_contracts::router_api::FigureValue::Eligibility {
                            judgement,
                            ..
                        } => found(judgement),
                        _ => None,
                    })
            });
            let Some(judgement) = judgement else {
                continue;
            };
            for input in cited
                .terms
                .required_inputs
                .iter()
                .filter(|name| live.inputs.contains_key(name.as_str()))
            {
                if self
                    .reliances
                    .rests_on(live.order, input, judgement.clone())
                    .is_ok()
                {
                    declared.push((segment.clone(), input.clone(), judgement.clone()));
                }
            }
        }
        declared
    }

    /// The judgements the order's `inputs` rest on, each once (`T-020-23`): what the stuck mover consults before it
    /// sends an input of its own.
    pub(crate) fn resting<'a>(
        &self,
        order: &Id,
        inputs: impl IntoIterator<Item = &'a str>,
    ) -> Vec<Judgement> {
        self.reliances.resting(order, inputs)
    }

    /// [`Reliances::write`] on this register, for a hand-over that isn't a segment's own.
    pub(crate) fn write_reliance(
        &mut self,
        log: &mut dyn Log,
        core: &Actor,
        at: &Timestamp,
        order: &Id,
        provider: &Id,
        judgements: &[Judgement],
    ) -> Result<(), AppendFailure> {
        self.reliances
            .write(log, core, at, order, provider, judgements)
            .map(|_| ())
    }

    /// Hands `measures` the records the segments' endings and the completed reversals gave since the last call,
    /// oldest first, and answers how many it took (`REQ-AUD-7`, `T-020-31`). A measure is a detection
    /// (`ADR-0009`): a record the log can't take now waits, with those after it, for the caller's next call, as any
    /// other append the caller tries again, and one it refuses is dropped ([`Segments::measures_refused`]). Nothing
    /// of a segment, its outcome, its entries or what it moved, depends on this call or on its answer. The assembly
    /// calls it after each of its entry points that can end a segment or complete a reversal.
    pub fn write_measures(&mut self, measures: &mut dyn Measures) -> usize {
        self.measuring.write(measures)
    }

    /// How many measure records wait for [`Segments::write_measures`]: the log couldn't take them yet, or the
    /// writer isn't called.
    pub fn unmeasured(&self) -> usize {
        self.measuring.waiting()
    }

    /// How many measure records the log refused, which can never be written.
    pub fn measures_refused(&self) -> usize {
        self.measuring.refused()
    }

    /// Keeps the records the end of the segment at `at` gives, with `outcome` as how it ended and `cited` besides
    /// its effect and its stated result as what they rest on. Nothing fails: a measure that can't be built is none.
    fn measure_end(
        &mut self,
        clock: &dyn Clock,
        at: &(String, String),
        outcome: &SegmentOutcome,
        cited: Option<&Receipt>,
    ) {
        let (Some(flight), Ok(when)) = (self.flights.get(at), now(clock)) else {
            return;
        };
        let (Some(effect), Some(order), Some(segment)) = (
            flight.effect.as_ref().map(|e| e.receipt.clone()),
            Id::new(at.0.as_str()),
            Id::new(at.1.as_str()),
        ) else {
            return;
        };
        let mut cites = vec![effect];
        for receipt in flight
            .steps
            .get("stated")
            .and_then(|s| s.receipt.as_ref())
            .into_iter()
            .chain(cited)
        {
            if !cites.contains(receipt) {
                cites.push(receipt.clone());
            }
        }
        let ending = measured::Ending {
            order: &order,
            segment: &segment,
            provider: &flight.provider,
            priced: &flight.priced,
            heard: &flight.heard,
            outcome,
            answers_rest_on: flight.record_entry.clone(),
            cites,
            at: when,
        };
        self.measuring.ended(&ending);
    }

    /// Keeps the record of `segment`'s reversal, completed at `at` on the entries `cites`.
    pub(crate) fn measure_reversal(
        &mut self,
        order: &Id,
        segment: &Id,
        provider: &Id,
        at: Timestamp,
        cites: Vec<Receipt>,
    ) {
        self.measuring.reversed(order, segment, provider, at, cites);
    }

    /// Lands in the holding accounts `landings` the value of each segment that settled at a public inner node they
    /// hold and still rests there, once for the segment, and releases it once the segment out of the node settled or
    /// the segment that brought it was reversed (a value that left before it was landed lands nothing), and answers how many it placed now (`REQ-ORD-40`, `INV-5`, `T-020-33`). A node with
    /// no account takes none. A landing the wallet couldn't take now is asked again by the next call; one it didn't
    /// confirm is never asked again and is counted ([`Segments::landings_unconfirmed`]). Nothing of a segment, its
    /// outcome, its entries or what it moved depends on this call. The assembly calls it after each of its entry
    /// points that can settle a segment.
    pub fn land_settled(&mut self, landings: &mut dyn Landings) -> usize {
        // Each segment that left value at a node a holding account holds, with what became of it there: one that
        // settled there, and a linked order's first move out of it that was reversed back into it (`T-020-56`).
        let mut at_nodes = Vec::new();
        for (key, node, asset, amount, at) in self.values_at_nodes() {
            // A part a resolution or a hand-on ended took its value with it: the move that did accounts for it at
            // the node, so nothing is landed or released for it here.
            if !landings.holds(&node) || at == AtNode::LeftByResolution {
                continue;
            }
            at_nodes.push((key, node, asset, amount, at == AtNode::MovedOn));
        }
        let owed: Vec<_> = at_nodes
            .into_iter()
            .map(|(at, node, asset, amount, moved_on)| {
                let owes = self.landing.owes(&at, moved_on);
                (at, node, asset, amount, owes)
            })
            .collect();
        // Where the account's module restarted, the wallet's record went with it: before a release, what the log holds
        // for the order at the node (what still rests there and what is about to leave) is restored first, per order,
        // as the wallet and the host count it, under a transaction of Core's own (`REQ-ORD-43`, `INV-1`, `T-020-46`).
        // A restore that can't be made now leaves the releases for the next call; one not confirmed asks none.
        let mut restored: Vec<((String, String, String), Landed)> = Vec::new();
        for (at, node, asset, _, owes) in &owed {
            if *owes != landing::Owes::Release || !landings.restarted(node) {
                continue;
            }
            let key = (node.clone(), asset.clone(), at.0.clone());
            if restored.iter().any(|(k, _)| *k == key) {
                continue;
            }
            let held: Vec<&Amount> = owed
                .iter()
                .filter(|(a, n, s, _, o)| {
                    (n, s, &a.0) == (&key.0, &key.1, &key.2)
                        && (*o == landing::Owes::Release || self.landing.is_placed(a))
                })
                .map(|(_, _, _, amount, _)| amount)
                .collect();
            let answered = match landing::sum(held) {
                Some(total) => landings.restore(node, asset, &at.0, &total),
                None => Landed::Unconfirmed,
            };
            restored.push((key, answered));
        }
        let mut placed = 0;
        for (at, node, asset, amount, owes) in owed {
            match owes {
                landing::Owes::Nothing => {}
                landing::Owes::Land => {
                    let landed = landings.land(&node, &asset, &at.0, &amount);
                    if self.landing.landed(at, landed) {
                        placed += 1;
                    }
                }
                landing::Owes::Release => {
                    let key = (node.clone(), asset.clone(), at.0.clone());
                    match restored.iter().find(|(k, _)| *k == key).map(|(_, a)| *a) {
                        Some(Landed::NotNow) => continue,
                        Some(Landed::Unconfirmed) => {
                            self.landing.released(at, Landed::Unconfirmed);
                            continue;
                        }
                        Some(Landed::Placed) | None => {}
                    }
                    let released = landings.release(&node, &asset, &at.0, &amount);
                    self.landing.released(at, released);
                }
            }
        }
        placed
    }

    /// What the log holds for each order at each inner node it settled at, by node and order: the sum of every
    /// segment's value that still rests there, no later segment having moved it on (`T-020-46`). What a holding
    /// account there is to hold for the order, and what a restore of it asks for.
    pub fn resting_totals(&self) -> BTreeMap<(String, String), Amount> {
        let values = self.values_at_nodes();
        let mut resting: Vec<((String, String), &Amount)> = Vec::new();
        for ((order, _), node, _, amount, at) in &values {
            // Through the predicate the landings read: only a value still resting there counts, never a retired
            // segment's, a reversed one's, or a part's a resolution or a hand-on took away (`INV-1`, `INV-8`).
            if *at != AtNode::Rests {
                continue;
            }
            resting.push(((node.clone(), order.clone()), amount));
        }
        landing::totals(resting)
    }

    /// [`Segments::resting_totals`] by node, order and asset: a holding account holds one asset, so at a node where two rest
    /// each account is held to its own (`INV-1`'s second half, `REQ-AUD-6`, `T-020-67`).
    pub fn resting_totals_by_asset(&self) -> BTreeMap<(String, String, String), Amount> {
        let values = self.values_at_nodes();
        type Resting<'a> = Vec<((String, String), &'a Amount)>;
        let mut by_asset: BTreeMap<&str, Resting<'_>> = BTreeMap::new();
        for ((order, _), node, asset, amount, at) in &values {
            if *at != AtNode::Rests {
                continue;
            }
            by_asset
                .entry(asset.as_str())
                .or_default()
                .push(((node.clone(), order.clone()), amount));
        }
        let mut totals = BTreeMap::new();
        for (asset, resting) in by_asset {
            for ((node, order), amount) in landing::totals(resting) {
                totals.insert((node, order, asset.to_owned()), amount);
            }
        }
        totals
    }

    /// Whether anything of Core's is at `node` now (`T-020-65`, `T-020-66`): what an unlist of a public node is held to,
    /// so a node's standing never changes under an order that may still be graded on it:
    ///
    /// - value of an order it follows resting there (a settled segment's, or one a reversal brought back);
    /// - a segment moving value from or to it whose outcome isn't final: every outcome but `Settled`, `NotPermitted`,
    ///   `NotHandedOver` and `WithdrawalCancelled` counts (one not known, waiting on a person, with no result or waiting
    ///   for its evidence), and a `Failed` or `Refused` one counts while its reversal is owed: until it completes, and
    ///   never for a deposit, which owes none (its value stays where the deposit failed, which the first point reads);
    /// - an order it follows that hasn't ended (complete, ended without completing, failed or handed on) whose route
    ///   names the node: a segment of it still to begin, or one that began and that grading reads the node for, as a
    ///   private run's public entry (`closing`'s `movement_into`), is graded on the standing it began under.
    pub fn touches_node(&self, node: &str) -> bool {
        let rests = self
            .values_at_nodes()
            .iter()
            .any(|(_, at, _, _, standing)| at == node && *standing == AtNode::Rests);
        let names = |end: &rutent_contracts::provider_role::NodeRef| match end {
            rutent_contracts::provider_role::NodeRef::Inner(id) => id.as_str() == node,
            rutent_contracts::provider_role::NodeRef::Outer(outer) => outer.network == node,
        };
        let segment_of = |order: &str, segment: &str| {
            self.orders.get(order).and_then(|tracked| {
                tracked
                    .order
                    .parts
                    .iter()
                    .flat_map(|part| &part.segments)
                    .find(|s| s.segment_id.as_str() == segment)
            })
        };
        let in_flight = self.flights.iter().any(|((order, segment), flight)| {
            let Some(planned) = segment_of(order, segment) else {
                return false;
            };
            let open = holds_its_nodes(flight.outcome.as_ref(), planned.kind, planned.state);
            open && (names(&planned.from.node) || names(&planned.to.node))
        });
        let routed = self.orders.values().any(|tracked| {
            !matches!(
                tracked.order.state,
                OrderState::Complete
                    | OrderState::EndedWithoutCompleting
                    | OrderState::Failed
                    | OrderState::HandedOn
            ) && tracked
                .order
                .parts
                .iter()
                .flat_map(|part| &part.segments)
                .any(|s| names(&s.from.node) || names(&s.to.node))
        });
        rests || in_flight || routed
    }

    /// What a Core that reopened finds of the landings its segments owed (`T-020-46`): the landing record is in no
    /// entry, so for each segment the log settled at a node a holding account holds, whose value still rests there,
    /// the account is asked what it holds for the order and only what it lacks is landed again
    /// ([`Landings::restore`]): never landed blind, so a reopened Core attributes nothing twice (`INV-1`). One whose
    /// value moved on is read as passed: its release, if one was owed, is not asked again. Answers how many it found
    /// placed.
    pub fn reconcile_landings(&mut self, landings: &mut dyn Landings) -> usize {
        let mut found = Vec::new();
        for (key, node, asset, amount, at) in self.values_at_nodes() {
            if !landings.holds(&node) || amount.is_zero() {
                continue;
            }
            // Gone from the node, whether a later segment, a reversal or a resolution took it: read as passed, never
            // restored, so a reopened Core attributes nothing a Core that ran on wouldn't (`INV-1`, `INV-8`).
            found.push((key, node, asset, amount, at != AtNode::Rests));
        }
        landing::reconcile(&mut self.landing, landings, found)
    }

    /// The landings a reopened Core found and couldn't confirm, asked of the holding accounts again (`T-020-60` item (8),
    /// from the check of `T-020-61` at `7557cd9e`): Core's own landing job runs this before it lands anything, so once
    /// the operator confirms a held release and the account's module runs, what Core owes there is restored without
    /// the deployment doing anything. Only what is still owed is asked, nothing when nothing is; how many were placed.
    pub fn reconcile_owed(&mut self, landings: &mut dyn Landings) -> usize {
        if !self.landing.owes_reconciling() {
            return 0;
        }
        let mut found = Vec::new();
        for (key, node, asset, amount, at) in self.values_at_nodes() {
            if !self.landing.unreconciled(&key) || !landings.holds(&node) || amount.is_zero() {
                continue;
            }
            found.push((key, node, asset, amount, at != AtNode::Rests));
        }
        landing::reconcile(&mut self.landing, landings, found)
    }

    /// Where `segment` of `order`, settled, left its value, and where that value stands (`T-020-46`): the one reading
    /// [`Segments::land_settled`] and [`Segments::reconcile_landings`] share, so a Core that reopens lands and restores
    /// only what a Core that ran on would hold there. The node and the asset it settled in, at an inner node; `None`
    /// where it settled at none, or the state machine retired it (a recalculation, a resume or a destination change
    /// replaced it).
    fn settled_at_node(&self, order: &str, segment: &str) -> Option<(String, String, AtNode)> {
        let (order_id, segment_id) = (Id::new(order)?, Id::new(segment)?);
        if self.retired(&order_id, &segment_id) {
            return None;
        }
        let tracked = self.orders.get(order)?;
        let (part, place) = tracked.order.parts.iter().find_map(|part| {
            part.segments
                .iter()
                .position(|s| s.segment_id.as_str() == segment)
                .map(|place| (part, place))
        })?;
        let at = &part.segments[place];
        let rutent_contracts::provider_role::NodeRef::Inner(node) = &at.to.node else {
            return None;
        };
        // The value moved on once the segment out of the node settled, or came back once this one was reversed.
        let moved_on = at.state == stm::SegmentState::ReversalComplete
            || part.segments.get(place + 1).is_some_and(|next| {
                self.flights
                    .get(&(order.to_owned(), next.segment_id.as_str().to_owned()))
                    .is_some_and(|f| matches!(f.outcome, Some(SegmentOutcome::Settled { .. })))
            });
        let left =
            Id::new(part.part_id.as_str()).is_some_and(|p| self.ended_by_resolution(&order_id, &p));
        let stands = if moved_on {
            AtNode::MovedOn
        } else if left {
            AtNode::LeftByResolution
        } else {
            AtNode::Rests
        };
        Some((
            node.as_str().to_owned(),
            at.to.asset.id.as_str().to_owned(),
            stands,
        ))
    }

    /// Every value the segments left at an inner node, with where it stands there: each segment that settled at one,
    /// its `amount_out` ([`Segments::settled_at_node`]), and each linked order's first move out of a held node that
    /// was reversed back into it, what that move took in ([`Segments::returned_to_node`], `T-020-56`). The one reading
    /// the landings, the restore and the totals share, so a Core that reopens lands, restores and counts what a Core
    /// that ran on would.
    ///
    /// A segment's value at the node it brought it to and a reversal's return to the node it left are two values, each
    /// its own landing ([`returned_at`]): a linked order's first move that settled and was then reversed, as the state
    /// machine lets a starting segment be proven undone, left its value at the next node, which the reversal took
    /// back, and brought it back to the held node, where it rests for the linked order (`T-020-57`, the milestone
    /// reviewer's check of `T-020-56`).
    fn values_at_nodes(&self) -> Vec<ValueAtNode> {
        let mut values = Vec::new();
        for ((order, segment), flight) in &self.flights {
            let key = (order.clone(), segment.clone());
            if let Some(SegmentOutcome::Settled { amount_out, .. }) = &flight.outcome
                && let Some((node, asset, at)) = self.settled_at_node(order, segment)
            {
                values.push((key, node, asset, amount_out.clone(), at));
            }
            if let Some((node, asset, amount, at)) = self.returned_to_node(order, segment) {
                values.push((returned_at(order, segment), node, asset, amount, at));
            }
        }
        values
    }

    /// The value a reversal brought back to the inner node `segment` of `order` left, where it stands there: the one
    /// reachable reversal out of a held node, a linked order's first move out of the node its value was handed on at
    /// (`INV-1`, `T-020-56`). The value is the linked order's now, whose first move it was: it rests at the node for that
    /// order, unless its part was ended by a resolution or a hand-on, which accounts for it, or, the move retired by a
    /// recalculation, the route after it moved the value on (its first move settled, or was itself reversed back). Read
    /// from what the reversal's completion kept, or, for a move still current, from the order Core follows (a Core that
    /// reopened keeps nothing of a retired one, and restores nothing of it: nothing is landed blind). `None` for any
    /// other segment: a settled one ([`Segments::settled_at_node`]), one not reversed, and the move of an order that
    /// wasn't handed on, whose value the segment that brought it to the node still holds there.
    fn returned_to_node(
        &self,
        order: &str,
        segment: &str,
    ) -> Option<(String, String, Amount, AtNode)> {
        let tracked = self.orders.get(order)?;
        tracked.order.handed_on_from.as_ref()?;
        let order_id = Id::new(order)?;
        let part = tracked.order.parts.iter().find(|part| {
            part.segments
                .first()
                .is_some_and(|first| first.segment_id.as_str() == segment)
                || part.retired_segments.iter().any(|r| r.as_str() == segment)
        })?;
        let current = part
            .segments
            .first()
            .filter(|first| first.segment_id.as_str() == segment);
        let (node, asset, amount) = match (
            self.returned.get(&(order.to_owned(), segment.to_owned())),
            current,
        ) {
            // A return kept at nothing confirmed lands nothing, and the order's reading doesn't replace it.
            (Some((_, _, amount)), _) if amount.is_zero() => return None,
            (Some(kept), _) => kept.clone(),
            (None, Some(first)) if first.state == stm::SegmentState::ReversalComplete => {
                self.returned_value(order, segment)?
            }
            _ => return None,
        };
        let left =
            Id::new(part.part_id.as_str()).is_some_and(|p| self.ended_by_resolution(&order_id, &p));
        let stands = if left {
            AtNode::LeftByResolution
        } else if current.is_some() {
            AtNode::Rests
        } else {
            // Retired: the route after it took the value on, once its first move settled or was reversed back itself.
            let moved_on = part.segments.first().is_some_and(|first| {
                let next = (order.to_owned(), first.segment_id.as_str().to_owned());
                self.flights
                    .get(&next)
                    .is_some_and(|f| matches!(f.outcome, Some(SegmentOutcome::Settled { .. })))
                    || self.returned.contains_key(&next)
                    || first.state == stm::SegmentState::ReversalComplete
            });
            if moved_on {
                AtNode::MovedOn
            } else {
                AtNode::Rests
            }
        };
        Some((node, asset, amount, stands))
    }

    /// What a reversal of `segment` of `order` brings back to a held node: where the segment is the first move of a
    /// linked order's part, out of an inner node, the node, the asset and what the move took in (Core writes every
    /// operation `exact_in`); `None` for any other.
    fn returned_value(&self, order: &str, segment: &str) -> Option<(String, String, Amount)> {
        let tracked = self.orders.get(order)?;
        tracked.order.handed_on_from.as_ref()?;
        let first = tracked.order.parts.iter().find_map(|part| {
            part.segments
                .first()
                .filter(|f| f.segment_id.as_str() == segment)
        })?;
        let rutent_contracts::provider_role::NodeRef::Inner(node) = &first.from.node else {
            return None;
        };
        let flight = self.flights.get(&(order.to_owned(), segment.to_owned()))?;
        let taken_in = match &flight.statement.statement {
            ProviderOperation::Withdrawal(o) => &o.amount,
            ProviderOperation::Deposit(o) => &o.amount,
            ProviderOperation::Transfer(o) => &o.amount,
            ProviderOperation::Conversion(o) => &o.amount,
            _ => return None,
        };
        Some((
            node.as_str().to_owned(),
            first.from.asset.id.as_str().to_owned(),
            Amount::new(taken_in.clone())?,
        ))
    }

    /// Notes that Core carried out a reversal of `order` under `transaction`: the record a private node's publisher
    /// keeps may list it, and a record that does is read, never skipped for it (`REQ-ORD-41`, `T-020-47`).
    pub(crate) fn note_reversal_ran(&mut self, order: &Id, transaction: &Id) {
        let ran = self
            .reversal_txs
            .entry(order.as_str().to_owned())
            .or_default();
        if !ran.contains(transaction) {
            ran.push(transaction.clone());
        }
    }

    /// The transactions of the reversals Core carried out for `order`, in the order it did.
    pub fn reversal_transactions(&self, order: &Id) -> &[Id] {
        self.reversal_txs
            .get(order.as_str())
            .map_or(&[], Vec::as_slice)
    }

    /// A completed reversal of `segment` of `order`: its value is back where it came from, so what its landing holds
    /// at the node is released by the next [`Segments::land_settled`] (`REQ-AUD-15`, `T-020-33`). Where it came from is
    /// a held node, out of which the segment was a linked order's first move, the value is back there for the linked
    /// order, and the next [`Segments::land_settled`] lands it again in the node's holding account for that order
    /// (`INV-1`, `T-020-56`).
    ///
    /// What is landed again is `back`, what the confirmation the completion rests on says came back, never more than
    /// the move took in: less returned attributes less (`INV-1`, `T-020-57`).
    pub(crate) fn note_reversed(&mut self, order: &Id, segment: &Id, back: &Amount) {
        let at = (order.as_str().to_owned(), segment.as_str().to_owned());
        // What the segment landed at the node it brought the value to, if anything, is released: the value is back.
        self.landing.reverse(at.clone());
        if let Some((node, asset, taken_in)) = self.returned_value(order.as_str(), segment.as_str())
        {
            let amount = if *back < taken_in {
                back.clone()
            } else {
                taken_in
            };
            // Kept even where nothing is confirmed to have come back (zero, or an amount that couldn't be read), so the
            // order's reading never stands in for the confirmation: that return lands nothing (failing closed).
            self.returned.insert(at, (node, asset, amount));
        }
    }

    /// Whether the value of `segment` of `order` is landed in a holding account, and not yet released, by
    /// [`Segments::land_settled`].
    pub fn landed(&self, order: &Id, segment: &Id) -> bool {
        self.landing
            .is_placed(&(order.as_str().to_owned(), segment.as_str().to_owned()))
    }

    /// The `(order, segment)` of every segment whose landing is in any state at all: owed, placed, released,
    /// unconfirmed or passed. The reserve arm of a hand-on takes none of these as the reserve's (`REQ-ORD-40`).
    pub fn landings_known(&self) -> std::collections::BTreeSet<(String, String)> {
        self.landing.known()
    }

    /// How many landings the wallet didn't confirm, which are never asked again: the operator's reading of the
    /// account shows what the account holds.
    pub fn landings_unconfirmed(&self) -> usize {
        self.landing.unconfirmed()
    }

    /// How many drains wait to be appended, whole or in part.
    pub fn undelivered(&self) -> usize {
        self.undelivered.len()
    }

    /// Whether the effect at `receipt` was acted on.
    pub fn acted_on(&self, receipt: &Receipt) -> bool {
        self.acted.contains(&key(receipt))
    }

    /// Marks the effect at `receipt` acted on, in the one register every effect Core carries out is held to, a stuck
    /// order's resolution among them: false where it was acted on already, by a segment or a resolution, and so
    /// isn't acted on again (`INV-8`, `T-020-11`).
    pub(crate) fn act_on(&mut self, receipt: &Receipt) -> bool {
        self.acted.insert(key(receipt))
    }

    /// Follows the order `inputs` open, rebuilt from the log: its `route_chosen` and every input recorded about it
    /// since, in order, as a restart finds them (`T-020-11`). Only the order's state: [`Segments::reopened`] rebuilds
    /// the effects acted on and the segments in flight too (`T-020-46`). False if they open no order.
    pub fn follow_recorded(&mut self, clock: &dyn Clock, inputs: &[RecordedInput]) -> bool {
        let Some((first, rest)) = inputs.split_first() else {
            return false;
        };
        let Some(mut order) = Stm::open(first) else {
            return false;
        };
        self.note_route(None, first);
        for input in rest {
            if input.subject.order.as_str() == order.order_id.as_str() {
                let next = Stm::transition(&order, input);
                if next.last_input.outcome == (stm::Outcome::Applied {}) {
                    self.note_route(Some(&order), input);
                }
                order = next;
            }
        }
        self.orders.insert(
            order.order_id.as_str().to_owned(),
            Tracked {
                order,
                since: clock.now(),
            },
        );
        true
    }

    /// The transaction a segment of `order` in flight runs under, until its outcome is final.
    pub fn in_flight(&self, order: &Id, segment: &Id) -> Option<&Id> {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .filter(|f| f.outcome.as_ref().is_none_or(|o| !is_final(o)))
            .map(|f| &f.transaction)
    }

    /// What the platform reported of a segment's operation that ended with no answer (`Events::unknown`): kept with
    /// the segment, beside its record on the log ([`Segments::platform_record`]).
    pub fn unknown_outcomes(&self, order: &Id, segment: &Id) -> &[UnknownOutcome] {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .map_or(&[], |f| f.unknown.as_slice())
    }

    /// The receipt of the platform's record that `segment`'s operation ended with no answer, once the log has it
    /// (`REQ-MDL-8`, `REQ-ORD-1`).
    pub fn platform_record(&self, order: &Id, segment: &Id) -> Option<&Receipt> {
        let flight = self
            .flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))?;
        self.unanswered.get(flight.transaction.as_str())
    }

    /// Appends again, in order, every drain an append failed for, each from its first item not yet appended. A drain
    /// that fails stays where it is, kept whole, and the others are still tried, so one drain the log can't take
    /// holds up no other: none is dropped and none is drained again (`REQ-MDL-8`). The first failure is answered as
    /// the error it is, every time it is tried: an item the contract can't carry, or one the log refuses.
    pub fn flush(&mut self, log: &mut dyn Log) -> Result<(), SegmentsError> {
        match self.flush_all(log).into_iter().next() {
            Some((_, failure)) => Err(failure),
            None => Ok(()),
        }
    }

    /// [`Segments::flush`], answering each drain that failed with its error.
    fn flush_all(&mut self, log: &mut dyn Log) -> Vec<(Id, SegmentsError)> {
        let mut failed = Vec::new();
        let mut kept = Vec::new();
        for mut drain in std::mem::take(&mut self.undelivered) {
            let done = Self::append_drain(log, &mut drain);
            self.unanswered.extend(drain.unanswered.drain(..));
            if let Err(failure) = done {
                failed.push((drain.id.clone(), failure));
                kept.push(drain);
            }
        }
        self.undelivered = kept;
        failed
    }

    /// Appends one drain from its first item not yet appended.
    fn append_drain(log: &mut dyn Log, drain: &mut Drain) -> Result<(), SegmentsError> {
        let items = drain.raw.items()?;
        let whats = drain::entries(items, &drain.id)?;
        for what in whats.into_iter().skip(drain.appended) {
            let ended = match &what {
                What::HandOver {
                    item: HandedOver::OperationUnanswered { transaction, .. },
                    ..
                } => Some(transaction.as_str().to_owned()),
                _ => None,
            };
            let entry = journal::verified(&drain.who, what, &drain.at, Outcome::Observed {});
            let receipt = journal::append(log, entry)?;
            drain.appended += 1;
            if let Some(transaction) = ended {
                drain.unanswered.push((transaction, receipt));
            }
        }
        Ok(())
    }

    /// Since when `part` of `order` waits for the customer, as the order Core follows has it: its `waiting_since`,
    /// from the input that made it wait, a `waiting_at_floor` past its floor among them (`REQ-ORD-27`, `AC-12`,
    /// `T-020-10b`). `None` while it doesn't wait.
    pub fn waiting(&self, order: &Id, part: &Id) -> Option<&stm::Timestamp> {
        self.orders
            .get(order.as_str())?
            .order
            .parts
            .iter()
            .find(|p| p.part_id.as_str() == part.as_str())
            .filter(|p| p.state == OrderState::WaitingForCustomer)?
            .waiting_since
            .as_ref()
    }

    /// Records that `part` of `order` waits past its floor, on the value its last settled segment evidenced at its
    /// node: a `waiting_at_floor` input by `core`, appended until the log takes it, and taken by the order Core
    /// follows then, so the part waits for the customer with its `waiting_since` (`REQ-ORD-27`, `AC-12`,
    /// `T-020-10b`).
    ///
    /// A wait built and not yet taken is the one tried, unchanged, but read again first: where the order Core follows
    /// no longer takes it (the part moved on, or was declared stuck), it is dropped and never appended
    /// ([`SegmentsError::WaitNotTaken`]). One the log refuses is dropped too. A wait recorded while the part still
    /// waits is the answer; once the part no longer waits, a new wait is a wait of its own, at the same node or not.
    pub(crate) fn wait_at_floor(
        &mut self,
        log: &mut dyn Log,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        core: &Actor,
        order: &Id,
        part: &Id,
    ) -> Result<Receipt, SegmentsError> {
        let key = (order.as_str().to_owned(), part.as_str().to_owned());
        let last = self.floor_waits.get(&key).and_then(|w| w.last());
        match last {
            Some(FloorWait {
                receipt: Some(receipt),
                ..
            }) if self.waiting(order, part).is_some() => return Ok(receipt.clone()),
            Some(FloorWait { receipt: None, .. }) => {}
            _ => {
                let reading = clock.now();
                let when = reading
                    .timestamp()
                    .ok_or(AppendFailure::Refused(journal::NO_TIME))?;
                let state_id = |text: &str| stm::Id::new(text).ok_or(SegmentsError::Plan("an id"));
                let input = RecordedInput {
                    record_id: stm::RecordId::new(fresh.id().as_str())
                        .ok_or(SegmentsError::Plan("a record id"))?,
                    recorded_at: stm::Timestamp::new(when.as_str())
                        .ok_or(AppendFailure::Refused(journal::NO_TIME))?,
                    time_source: state_id("core_clock")?,
                    source: Source {
                        kind: SourceKind::Orchestrator,
                        id: state_id(core.acts.as_str())?,
                    },
                    standing: Standing::Stated,
                    subject: Subject {
                        order: state_id(order.as_str())?,
                        part: Some(state_id(part.as_str())?),
                        segment: None,
                    },
                    observed: Observed::WaitingAtFloor {},
                };
                let entry = journal::verified(
                    core,
                    What::Input {
                        input: input.clone(),
                    },
                    &when,
                    Outcome::Observed {},
                );
                entry.check().map_err(AppendFailure::Refused)?;
                let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
                self.floor_waits
                    .entry(key.clone())
                    .or_default()
                    .push(FloorWait {
                        input,
                        entry,
                        receipt: None,
                    });
            }
        }
        let wait = self
            .floor_waits
            .get(&key)
            .and_then(|w| w.last())
            .cloned()
            .ok_or(SegmentsError::Plan("a wait is built before it is appended"))?;
        // Read the part again: a wait the order Core follows no longer takes is dropped, never appended.
        let next = match self.orders.get(order.as_str()) {
            Some(tracked) => {
                let next = Stm::transition(&tracked.order, &wait.input);
                if next.last_input.outcome != (stm::Outcome::Applied {}) {
                    self.drop_wait(&key);
                    return Err(SegmentsError::WaitNotTaken(next.last_input.outcome));
                }
                Some(next)
            }
            None => None,
        };
        let receipt = match journal::append_general(log, &wait.entry) {
            Ok(receipt) => receipt,
            Err(AppendFailure::Unavailable) => {
                return Err(SegmentsError::Append(AppendFailure::Unavailable));
            }
            Err(refused) => {
                self.drop_wait(&key);
                return Err(SegmentsError::Append(refused));
            }
        };
        if let Some(last) = self.floor_waits.get_mut(&key).and_then(|w| w.last_mut()) {
            last.receipt = Some(receipt.clone());
        }
        if let (Some(next), Some(tracked)) = (next, self.orders.get_mut(order.as_str())) {
            tracked.order = next;
            tracked.since = clock.now();
        }
        Ok(receipt)
    }

    /// Drops `key`'s wait built and not yet taken.
    fn drop_wait(&mut self, key: &(String, String)) {
        if let Some(waits) = self.floor_waits.get_mut(key)
            && waits.last().is_some_and(|w| w.receipt.is_none())
        {
            waits.pop();
        }
    }

    /// Whether `part` of `order` has a wait at its floor built and not yet recorded (`T-020-10b`).
    pub fn floor_wait_pending(&self, order: &Id, part: &Id) -> bool {
        self.floor_waits
            .get(&(order.as_str().to_owned(), part.as_str().to_owned()))
            .and_then(|w| w.last())
            .is_some_and(|w| w.receipt.is_none())
    }

    /// Whether the order Core follows retired `segment`: a recalculation replaced it (`T-020-10`).
    pub fn retired(&self, order: &Id, segment: &Id) -> bool {
        self.orders.get(order.as_str()).is_some_and(|t| {
            t.order.parts.iter().any(|p| {
                p.retired_segments
                    .iter()
                    .any(|r| r.as_str() == segment.as_str())
            })
        })
    }

    /// Whether policy was asked to decide the move of `segment` of `order`, permitted or not: a segment Core tried.
    pub fn move_decided(&self, order: &Id, segment: &Id) -> bool {
        self.moves_decided
            .contains(&(order.as_str().to_owned(), segment.as_str().to_owned()))
    }

    /// Whether `segment` of `order` was handed over and has no final outcome: from its permit on, its effect may be
    /// in the log and its value about to move, whatever the state machine says of it yet (`INV-4`, `T-020-10`).
    pub fn handed_over(&self, order: &Id, segment: &Id) -> bool {
        self.in_flight(order, segment).is_some()
            || self
                .unread
                .contains_key(&(order.as_str().to_owned(), segment.as_str().to_owned()))
    }

    /// The order Core follows, as the inputs recorded so far left it: where each part's value sits
    /// (`T-020-10`).
    pub fn order(&self, order: &Id) -> Option<&stm::Order> {
        self.orders.get(order.as_str()).map(|t| &t.order)
    }

    /// What a completed reversal of `segment` of `order` brought back to the held node a route handed on's first move
    /// left: the confirmed amount, never more than the move took in, as `Segments::note_reversed` kept it or a
    /// reopened Core rebuilt it from the log (`T-020-57`). `None` for any other segment: nothing is evidenced on it.
    pub fn returned_amount(&self, order: &Id, segment: &Id) -> Option<&Amount> {
        self.returned
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .map(|(_, _, amount)| amount)
    }

    /// What `segment` of `order` gave out by its result that counted, net of its charge as its tuple reports it,
    /// once it settled: what is evidenced at its end, and what the segment after it moves (`REQ-ORD-21`,
    /// `T-020-10`).
    pub fn handed_on(&self, order: &Id, segment: &Id) -> Option<&Amount> {
        let flight = self
            .flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))?;
        match &flight.outcome {
            Some(SegmentOutcome::Settled { amount_out, .. }) => Some(amount_out),
            _ => None,
        }
    }

    /// Moves the order Core follows by `input`, a part's input recorded outside the segments: a
    /// `route_recalculated` (`T-020-10`), so the inputs the segments record next apply to its new route, a
    /// `no_route` or `stuck_declared` (`T-020-11`), so the part's state is read as stuck or waiting, or a
    /// `stuck_resolved` (`T-020-11`), so a resolved part reads as ended where its resolution sent it, or a
    /// `reversal_completed` or `end_requested` (`T-020-12`), so a reversed segment reads as reversed and an order
    /// ended on request as ended, or a `destination_changed` or `handed_on` (`T-020-13`), the customer's choice for
    /// a waiting part. Only those kinds: every other segment's input the segments record themselves. False where it
    /// is another kind, Core follows no
    /// such order, or it moved nothing.
    pub fn observe(&mut self, clock: &dyn Clock, input: &RecordedInput) -> bool {
        if !matches!(
            input.observed,
            Observed::RouteRecalculated { .. }
                | Observed::NoRoute { .. }
                | Observed::StuckDeclared { .. }
                | Observed::StuckResolved { .. }
                | Observed::ReversalCompleted { .. }
                | Observed::EndRequested {}
                | Observed::DestinationChanged { .. }
                | Observed::HandedOn { .. }
                | Observed::HandOnTakenBack { .. }
        ) {
            return false;
        }
        let Some(tracked) = self.orders.get_mut(input.subject.order.as_str()) else {
            return false;
        };
        let next = Stm::transition(&tracked.order, input);
        let applied = next.last_input.outcome == (stm::Outcome::Applied {});
        if applied {
            let before = std::mem::replace(&mut tracked.order, next);
            tracked.since = clock.now();
            self.note_route(Some(&before), input);
            // A recalculated route replaces the one a wait built and not yet recorded was judged on: that wait goes
            // with it, and the new route's floor is judged afresh (`T-020-10b`).
            if let (Observed::RouteRecalculated { .. }, Some(part)) =
                (&input.observed, &input.subject.part)
            {
                self.drop_wait(&(
                    input.subject.order.as_str().to_owned(),
                    part.as_str().to_owned(),
                ));
            }
        }
        applied
    }

    /// Marks `order`, a route handed on, as started: the holding account's own record proved its withdrawal, so its
    /// segments may be handed over (`REQ-ORD-40`, `T-020-13`).
    pub(crate) fn prove_start(&mut self, order: &Id) {
        self.proven.insert(order.as_str().to_owned());
    }

    /// The transaction `segment` of `order` ran under and the operation Core signed for it, once it was handed over:
    /// what it moved, in which asset and from where, which a reversal returns in full (`REQ-ORD-3`, `T-020-12`).
    pub fn sent(&self, order: &Id, segment: &Id) -> Option<(&Id, &ProviderOperation)> {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .map(|f| (&f.transaction, &f.statement.statement))
    }

    /// The statement Core signed for `segment` of `order`, once it was handed over: what a provider asked for its late
    /// status is asked about (`T-020-27`).
    pub(crate) fn statement_of(
        &self,
        order: &Id,
        segment: &Id,
    ) -> Option<&Statement<ProviderOperation>> {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .map(|f| &f.statement)
    }

    /// Whether the answer of `segment` of `order` was taken: its operation carried out and something given back, the
    /// platform's refusal included. Only after it can something come late (`T-020-12`).
    pub fn answered(&self, order: &Id, segment: &Id) -> bool {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .is_some_and(|f| f.answered.is_some())
    }

    /// Whether `part` of `order` has ended in the order Core follows: complete, failed, handed on, or ended without
    /// completing (`REQ-STM-6`, `T-020-12`).
    fn ended(&self, order: &Id, part: &Id) -> bool {
        self.orders.get(order.as_str()).is_some_and(|t| {
            t.order
                .parts
                .iter()
                .any(|p| p.part_id.as_str() == part.as_str() && stm::rules::is_ended(p.state))
        })
    }

    /// Whether nothing waits for the move of `segment` of `part` of `order` any more: its outcome isn't unknown, the
    /// part has ended and it owes no reversal.
    pub(crate) fn nothing_waits(&self, order: &Id, part: &Id, segment: &Id) -> bool {
        self.unknown_move(order, segment).is_none()
            && self.ended(order, part)
            && !self.orders.get(order.as_str()).is_some_and(|t| {
                t.order
                    .parts
                    .iter()
                    .filter(|p| p.part_id.as_str() == part.as_str())
                    .flat_map(|p| &p.segments)
                    .any(|s| {
                        Id::new(s.segment_id.as_str())
                            .is_some_and(|s| self.reversal_owed(order, &s))
                    })
            })
    }

    /// Marks `part` of `order` resolved: its stuck resolution moved all its value, so a settlement recorded for it
    /// later takes no rest hold, though the state machine still reads it stuck (`T-020-11`).
    pub(crate) fn mark_resolved(&mut self, order: &Id, part: &Id) {
        self.resolved
            .insert((order.as_str().to_owned(), part.as_str().to_owned()));
    }

    /// Whether `part` of `order` was ended by its stuck resolution: Core holds it resolved, or the order Core follows
    /// took its `stuck_resolved`, or the part was handed on to a linked order (`T-020-13`). Such a part is never
    /// handed over again, though what a segment of it carried out
    /// already gave back is still recorded (`REQ-STM-6`, `T-020-11`).
    fn ended_by_resolution(&self, order: &Id, part: &Id) -> bool {
        self.resolved
            .contains(&(order.as_str().to_owned(), part.as_str().to_owned()))
            || self.orders.get(order.as_str()).is_some_and(|t| {
                t.order.parts.iter().any(|p| {
                    p.part_id.as_str() == part.as_str()
                        && (p.resolved_to.is_some() || p.state == OrderState::HandedOn)
                })
            })
    }

    /// The move of `segment` of `order` whose outcome is unknown, once its `unanswered` result is recorded: its
    /// effect, that result, the transaction it ran under, its provider and its mover, the actor whose request policy
    /// permitted. Only such a move is reported and confirmed (`outcome-report-rests-on-its-move`, `AC-6`,
    /// `T-020-11`).
    pub fn unknown_move(&self, order: &Id, segment: &Id) -> Option<UnknownMove> {
        let flight = self
            .flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))?;
        if !matches!(flight.outcome, Some(SegmentOutcome::Unknown(_))) {
            return None;
        }
        Some(UnknownMove {
            effect: flight.effect.as_ref()?.receipt.clone(),
            unanswered: flight.steps.get("result: unanswered")?.receipt.clone()?,
            transaction: flight.transaction.clone(),
            provider: flight.provider.clone(),
            mover: flight.caller.clone(),
        })
    }

    /// Records the outcome of the move of `segment` of `order`, unknown until now, as failed, once its report and a
    /// confirmation of it by another actor were permitted (the stuck orders', `T-020-11`): the segment ends on the
    /// platform, then the effect's final
    /// `result`, `failed`, after its `unanswered` one, then the segment's `segment_failed`, each the segment's own
    /// step, built once and appended until the log takes it. Its value stays held, for the reversal or the stuck
    /// part's resolution, and the segment's outcome is final: it is no longer in motion
    /// (`unknown-outcome-settles-on-its-confirmation`, `part-waits-for-value-in-motion`, `AC-6`). The segments are
    /// the one writer of a segment's results. A move confirmed done isn't taken here: it would settle the segment
    /// with no graded evidence for its `segment_settled`.
    pub fn confirmed_failed(&mut self, confirmed: Confirmed<'_>) -> Result<Receipt, SegmentsError> {
        let at = (
            confirmed.order.as_str().to_owned(),
            confirmed.segment.as_str().to_owned(),
        );
        if self
            .unknown_move(confirmed.order, confirmed.segment)
            .is_none()
        {
            return Err(SegmentsError::Plan(
                "only a move whose outcome is unknown, its result unanswered, is confirmed",
            ));
        }
        let Confirmed {
            log,
            clock,
            modules,
            fresh,
            core,
            order,
            part,
            segment,
        } = confirmed;
        // A final outcome ends the segment before its result is appended (`REQ-MDL-20`).
        self.end_by(modules, log, clock, fresh, core, &at)?;
        let result = self.result_by(log, clock, core, &at, Outcome::Failed {})?;
        self.input_by(
            log,
            clock,
            fresh,
            (core, order, part),
            &at,
            "failed",
            Some(segment),
            Observed::SegmentFailed {},
        )?;
        self.finish(&at, &SegmentOutcome::Failed)?;
        self.measure_end(clock, &at, &SegmentOutcome::Failed, Some(&result));
        Ok(result)
    }

    /// Whether `part` of `order` is stuck in the order Core follows (`T-020-11`).
    pub fn stuck(&self, order: &Id, part: &Id) -> bool {
        self.orders.get(order.as_str()).is_some_and(|t| {
            t.order
                .parts
                .iter()
                .any(|p| p.part_id.as_str() == part.as_str() && p.state == OrderState::Stuck)
        })
    }

    /// When `segment` of `order` was carried out, while its outcome isn't final: from then its value is held at
    /// its provider, with no result that counts, an outcome unknown, or the person to act (`T-020-11`, the stuck
    /// clock).
    ///
    /// A segment that failed and owes its reversal is timed as well, until the reversal completes: its outcome is
    /// final, but its value isn't back where it came from, so a reversal refused, left unknown or stated short never
    /// leaves the order resting at `FailedReversalOwed` for ever (`INV-3`'s last branch, `REQ-ORD-3`, `T-020-47`).
    pub fn carried_since(&self, order: &Id, segment: &Id) -> Option<Reading> {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))
            .filter(|f| {
                f.carried
                    && (f.outcome.as_ref().is_none_or(|o| !is_final(o))
                        || self.reversal_owed(order, segment))
            })
            .and_then(|f| f.started)
    }

    /// The routes `order` ran: the id of the record that chose its first route, and each route recalculated or
    /// re-destined since with what had settled in its part by then, in the order the log took them.
    pub fn routes_ran(&self, order: &Id) -> Option<(&Id, &[Recalculated])> {
        self.routes_ran
            .get(order.as_str())
            .map(|(first, later)| (first, later.as_slice()))
    }

    /// Notes the route `input` chooses for its order or part, `before` being the order as it stood: what the routes
    /// before it came to is what had settled in the part by now.
    fn note_route(&mut self, before: Option<&stm::Order>, input: &RecordedInput) {
        let order = input.subject.order.as_str().to_owned();
        match &input.observed {
            Observed::RouteChosen {
                decision_record, ..
            } => {
                if let Some(record) = Id::new(decision_record.as_str()) {
                    self.routes_ran
                        .entry(order)
                        .or_insert_with(|| (record, Vec::new()));
                }
            }
            Observed::RouteRecalculated {
                decision_record, ..
            }
            | Observed::DestinationChanged {
                decision_record, ..
            } => {
                let (Some(part), Some(before)) = (&input.subject.part, before) else {
                    return;
                };
                let (Some(part), Some(record)) =
                    (Id::new(part.as_str()), Id::new(decision_record.as_str()))
                else {
                    return;
                };
                let settled_before = before
                    .parts
                    .iter()
                    .find(|p| p.part_id.as_str() == part.as_str())
                    .map_or(0, |p| {
                        p.segments
                            .iter()
                            .filter(|s| s.state == stm::SegmentState::Settled)
                            .count()
                    });
                if let Some((_, later)) = self.routes_ran.get_mut(&order) {
                    later.push(Recalculated {
                        part,
                        record,
                        settled_before,
                    });
                }
            }
            _ => {}
        }
    }

    /// A test's plant: `part` of `order` recalculated under `record`, once its first segment had settled.
    #[cfg(test)]
    pub(crate) fn plant_recalculated(&mut self, order: &Id, part: &Id, record: &Id) {
        if let Some((_, later)) = self.routes_ran.get_mut(order.as_str()) {
            later.push(Recalculated {
                part: part.clone(),
                record: record.clone(),
                settled_before: 1,
            });
        }
    }

    /// Whether `segment` of `order` failed and owes a reversal that can come, as the order Core follows has it: a
    /// failed deposit's reversal never applies (its value rests where it was, for the customer to choose,
    /// `REQ-ORD-43`), so it is never timed here.
    fn reversal_owed(&self, order: &Id, segment: &Id) -> bool {
        self.orders.get(order.as_str()).is_some_and(|t| {
            t.order.parts.iter().flat_map(|p| &p.segments).any(|s| {
                s.segment_id.as_str() == segment.as_str()
                    && s.kind != rutent_contracts::router_api::OperationKind::Deposit
                    && s.state == stm::SegmentState::FailedReversalOwed
            })
        })
    }

    /// What the result that counted for `segment` of `order` states of what it gave out at its destination, as its
    /// provider stated it (its charge within it where its tuple reports gross), once it settled: what the executed
    /// price takes of it (`REQ-QTE-7`, `T-020-47`).
    pub fn stated_out(&self, order: &Id, segment: &Id) -> Option<&Amount> {
        self.flights
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))?
            .stated_out
            .as_ref()
    }

    /// Every settled segment's actual settlement time as its `settlement` entry recorded it, with that entry's
    /// receipt, once the log took it: the history the stuck clock's p99 is read from (`REQ-ORD-29`, `T-020-11`).
    pub fn settlements(&self) -> Vec<Settlement> {
        self.flights
            .iter()
            .filter_map(|((order, segment), flight)| {
                let step = flight.steps.get("settlement")?;
                let receipt = step.receipt.clone()?;
                let Entry::Verified(VerifiedEntry {
                    what:
                        What::Settlement {
                            actual_seconds,
                            declared_seconds,
                            ..
                        },
                    ..
                }) = step.entry.entry()
                else {
                    return None;
                };
                Some(Settlement {
                    order: Id::new(order.as_str())?,
                    segment: Id::new(segment.as_str())?,
                    provider: flight.provider.clone(),
                    actual_seconds: u64::from(*actual_seconds),
                    declared_seconds: u64::from(*declared_seconds),
                    receipt,
                })
            })
            .collect()
    }

    /// Follows `chosen`, the order's `route_chosen` input as recorded, so its state and age can be read and the
    /// inputs the segments record move it. False if it opens no order.
    pub fn follow(&mut self, clock: &dyn Clock, chosen: &RecordedInput) -> bool {
        let Some(order) = Stm::open(chosen) else {
            return false;
        };
        self.note_route(None, chosen);
        self.orders.insert(
            order.order_id.as_str().to_owned(),
            Tracked {
                order,
                since: clock.now(),
            },
        );
        true
    }

    /// An order's state and age, for `reader`, once policy allows the read; the check is recorded either way
    /// (`REQ-ORD-5`, `REQ-AUZ-7`). The read is of the order's state and age alone (`Reads::OrderState`), which the
    /// order's customer and the operator's listed login read without a permission (`T-021-02`); a reader that reads
    /// by an identified permission names it.
    ///
    /// Policy is asked first, whether or not Core follows the order, and a refused reader is told
    /// [`StatusError::NotReadable`] alone, whatever policy's reason: the reason stays in the log, so no answer tells
    /// a refused reader whether the order exists (as `T-023-01`'s notices). Only an allowed reader is told
    /// [`StatusError::Unknown`].
    pub fn status(
        &self,
        reads: &mut dyn Reads,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        reader: &Actor,
        permission: Option<&Id>,
        order: &Id,
    ) -> Result<Status, StatusError> {
        let now = clock.now();
        let no_time = || StatusError::Append(AppendFailure::Refused(journal::NO_TIME));
        let at = now.timestamp().ok_or_else(no_time)?;
        let answer = reads
            .check_read(&ReadCheck {
                request: fresh.id(),
                reader: reader.clone(),
                reads: rutent_contracts::core_internal::Reads::OrderState {
                    order: order.clone(),
                },
                permission: permission.cloned(),
                at,
            })
            .map_err(StatusError::Append)?;
        if !matches!(answer.outcome, ReadOutcome::Allowed {}) {
            return Err(StatusError::NotReadable);
        }
        let tracked = self
            .orders
            .get(order.as_str())
            .ok_or(StatusError::Unknown)?;
        let since = tracked.since.timestamp().ok_or_else(no_time)?;
        Ok(Status {
            order: order.clone(),
            state: tracked.order.state,
            parts: tracked
                .order
                .parts
                .iter()
                .filter_map(|p| Some((Id::new(p.part_id.as_str())?, p.state)))
                .collect(),
            since,
            age_seconds: now.floor().0.saturating_sub(tracked.since.floor().0),
        })
    }

    /// Runs one part of an order's chosen route: the route guard, then each segment in turn, while each settles. A
    /// segment that stopped before its outcome was final is resumed from where it stopped, with what it gave back;
    /// one whose outcome is final is refused as handed over.
    ///
    /// After each segment that settles with a later one to hand over, the part's floor ([`Live::floor`]) is checked
    /// against what that segment gave out and the quotes still ahead (`recalc::left_after`, `REQ-ORD-27`, `AC-42`):
    /// below it, nothing more is handed over and the part waits for the customer: a `waiting_at_floor` input is
    /// recorded, the order Core follows takes it, and a part waiting so takes no move however often it is run
    /// ([`Segments::waiting`]). Every run goes through here, so the check can't be skipped (`T-020-10`, `T-020-10b`).
    pub fn run_part(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
    ) -> Result<Ran, SegmentsError> {
        let ran = self.run_segments(parts, live);
        // Every settled segment's charge is held to its formula on every run, also where nothing was handed over
        // this time: a check or raise that couldn't be recorded before is done now, and one done already is not
        // done again (`REQ-QTE-5`, `T-020-14`).
        let checked = self.check_charges(parts, live);
        // What the grading found that it raises, raised and recorded likewise, and once (`T-020-22`).
        let raised = parts
            .grading
            .raise(RaiseDesk {
                log: &mut *parts.log,
                clock: parts.clock,
                fresh: &mut *parts.fresh,
                operator: &mut *parts.channel,
                core: live.core,
            })
            .map_err(SegmentsError::Append);
        match (ran, checked, raised) {
            (Err(failure), _, _) | (Ok(_), Err(failure), _) | (Ok(_), Ok(()), Err(failure)) => {
                Err(failure)
            }
            (Ok(ran), Ok(()), Ok(())) => Ok(ran),
        }
    }

    fn run_segments(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
    ) -> Result<Ran, SegmentsError> {
        let chosen = live
            .record
            .chosen()
            .ok_or(SegmentsError::Plan("the record chose no route"))?;
        let part = chosen
            .parts
            .get(live.at)
            .ok_or(SegmentsError::Plan("the chosen route has no part there"))?;
        // A stuck part hands nothing over and carries nothing out: its value moves only on its resolution. What a
        // segment carried out already gave back is still recorded, each step as it was built, so nothing it kept
        // is lost; nothing is asked of its module again (`T-020-11`).
        if self.stuck(live.order, live.part) || self.ended_by_resolution(live.order, live.part) {
            let mut taken = Vec::new();
            for (place, segment) in live.segments.iter().enumerate() {
                let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
                let carried = self
                    .flights
                    .get(&at)
                    .is_some_and(|f| f.carried && f.outcome.as_ref().is_none_or(|o| !is_final(o)));
                if !carried {
                    continue;
                }
                let operation = part.operations.get(place).ok_or(SegmentsError::Plan(
                    "the chosen route has no operation there",
                ))?;
                let done = self.advance(parts, live, &at, operation, false)?;
                // A segment that settles here released its hold, its value arrived at the node it reached. While
                // the part is still stuck there, that value rests at the node and is held there, so the ceilings
                // and the part's resolution still count it (`REQ-ORD-8`, `T-020-11`).
                if let SegmentOutcome::Settled { amount_out, .. } = &done.outcome
                    && self.stuck(live.order, live.part)
                    && !self.resolved.contains(&(
                        live.order.as_str().to_owned(),
                        live.part.as_str().to_owned(),
                    ))
                    && matches!(
                        operation.to.node,
                        rutent_contracts::provider_role::NodeRef::Inner(_)
                    )
                    && !amount_out.is_zero()
                {
                    match parts.exposures.hold_resting(
                        live.order,
                        segment,
                        &operation.provider,
                        &operation.to.asset,
                        amount_out,
                    ) {
                        Ok(()) | Err(HoldError::AlreadyHeld) => {}
                        Err(other) => return Err(SegmentsError::Hold(other)),
                    }
                }
                taken.push(done);
            }
            if taken.is_empty() {
                return Err(SegmentsError::Stuck(live.part.clone()));
            }
            return Ok(Ran::Segments(taken));
        }
        // The route guard, before any segment is handed over (`REQ-ORD-16`, `REQ-ORD-36`, `REQ-ORD-37`). A
        // recalculated part starts where its value is evidenced, at an inner node (`REQ-ORD-2`).
        // A route handed on (`REQ-ORD-43`, `T-020-13`) starts at the inner node where the first order's value sat,
        // by no withdrawal, and only once the holding account's own record proves the value left it (`REQ-ORD-40`).
        // An order Core doesn't follow (after a restart, say) may be a route handed on whose proof it doesn't hold:
        // a route starting at an inner node is refused for it, failing closed, until Core follows the order again.
        let handed_on = self
            .orders
            .get(live.order.as_str())
            .is_none_or(|t| t.order.handed_on_from.is_some())
            && matches!(
                part.operations.first().from.node,
                rutent_contracts::provider_role::NodeRef::Inner(_)
            );
        if handed_on && !self.proven.contains(live.order.as_str()) {
            return Err(SegmentsError::StartUnproven(live.order.clone()));
        }
        let guard = match live.record.request.follows {
            Some(_) => check_recalculated_part(part),
            None if handed_on => check_recalculated_part(part),
            None => check_part(part),
        };
        if let Err(refused) = guard {
            let receipt = record_route_refusal(
                parts.log,
                parts.clock,
                live.core.clone(),
                live.record.record_id(),
                Some(live.order),
                &refused,
            )?;
            return Ok(Ran::Refused { refused, receipt });
        }
        if part.operations.len() != live.segments.len() {
            return Err(SegmentsError::Plan(
                "the plan's segments are not the route's operations",
            ));
        }
        let mut amount = part.operations[0].amount_in.clone();
        let mut accounted = Vec::new();
        for place in 0..part.operations.len() {
            // A segment whose outcome is final stands as it is: a run that stopped after it goes on from the next
            // one, with what it gave out.
            let done = match self.standing(live, place) {
                Some(done) => done,
                // A part waiting for the customer takes no move, whatever its run is asked (`REQ-ORD-27`, the log's
                // `held-part-takes-no-move`): only the customer's choice moves it on.
                None if self.waiting(live.order, live.part).is_some() => break,
                // A wait built and not yet recorded holds the part as a recorded one does, whatever floor this run
                // names: it is recorded first, and the part waits. One the order Core follows no longer takes is
                // dropped, and the run goes on: the floor this run judged at the segment before held.
                None if self.floor_wait_pending(live.order, live.part)
                    && match self.wait_at_floor(
                        parts.log,
                        parts.clock,
                        parts.fresh,
                        live.core,
                        live.order,
                        live.part,
                    ) {
                        Ok(_) => true,
                        Err(SegmentsError::WaitNotTaken(_)) => false,
                        Err(other) => return Err(other),
                    } =>
                {
                    break;
                }
                None => {
                    // Before a segment is first handed over, its provider and the node it leaves the value at are
                    // held to the catalogue as it stands now (`T-020-09`'s seam): the evidence floor on its tuple
                    // (`REQ-ORD-39`) and a holding account at an inner node between segments (`INV-5`).
                    let key = (
                        live.order.as_str().to_owned(),
                        live.segments[place].as_str().to_owned(),
                    );
                    // A part that ended, on request among them, hands no segment over for the first time: an order
                    // ended before its first segment settled moves nothing (`REQ-ORD-12`, `REQ-STM-6`, `T-020-12`).
                    if !self.flights.contains_key(&key) && self.ended(live.order, live.part) {
                        return Err(SegmentsError::Ended(live.part.clone()));
                    }
                    let ending = part.operations.len() - 1;
                    // A segment out of a node a reserve owns is held to rule 7 and rule 8 before the catalogue's own
                    // admission: a reserve's entry whose declaration is gone is no account in force, which admission
                    // would refuse on its own, and the operator is told why only by the gate's raise.
                    let gated = if self.flights.contains_key(&key) {
                        Ok(())
                    } else {
                        self.reserve_gate(parts, live, place, &part.operations[place])?
                    };
                    let closable = || {
                        let deposit = &part.operations[ending];
                        if crate::closing::pays_in_batches(parts.catalogue, deposit) {
                            Err(crate::closing::Unadmitted::BatchedPayout.at(ending))
                        } else if deposit.kind
                            != rutent_contracts::router_api::OperationKind::Deposit
                            || parts.grading.can_close(deposit)
                        {
                            Ok(())
                        } else {
                            Err(crate::closing::Unadmitted::NoPublicRecord.at(ending))
                        }
                    };
                    let guarded = if self.flights.contains_key(&key) {
                        Ok(())
                    } else {
                        gated.and_then(|()| {
                            crate::closing::admits(
                                parts.catalogue,
                                &part.operations[place],
                                place == ending,
                            )
                            .map_err(|why| why.at(place))
                            .and_then(|()| closable())
                        })
                    };
                    if let Err(reason) = guarded {
                        let held = (
                            live.order.as_str().to_owned(),
                            live.part.as_str().to_owned(),
                        );
                        if let Some((refused, receipt)) = self.refused.get(&held)
                            && refused.reason == reason
                        {
                            return Ok(Ran::Refused {
                                refused: refused.clone(),
                                receipt: receipt.clone(),
                            });
                        }
                        let refused = RouteRefused {
                            reason,
                            class: OrderRefusalClass::NoRouteRightNow,
                        };
                        if let Some(receipt) = self
                            .refused_in_log
                            .get(&(
                                live.order.as_str().to_owned(),
                                live.record.record_id().as_str().to_owned(),
                            ))
                            .cloned()
                        {
                            self.refused
                                .insert(held, (refused.clone(), receipt.clone()));
                            return Ok(Ran::Refused { refused, receipt });
                        }
                        let receipt = record_route_refusal(
                            parts.log,
                            parts.clock,
                            live.core.clone(),
                            live.record.record_id(),
                            Some(live.order),
                            &refused,
                        )?;
                        self.refused
                            .insert(held, (refused.clone(), receipt.clone()));
                        return Ok(Ran::Refused { refused, receipt });
                    }
                    // The guard passes: a refusal it gave this part before is history, in the log, and no longer
                    // what the part is read as (`guard_refused`, so `failed`), nor what a later refusal is answered
                    // with: one now is a new episode and is recorded.
                    self.refused.remove(&(
                        live.order.as_str().to_owned(),
                        live.part.as_str().to_owned(),
                    ));
                    self.refused_in_log.remove(&(
                        live.order.as_str().to_owned(),
                        live.record.record_id().as_str().to_owned(),
                    ));
                    // A segment whose provider's releases are held waits: Core's own read of the platform's unconfirmed set,
                    // before anything of the segment is built or begun. No hold, no entry, no transaction, no begin call and
                    // no result; the part is run again on a later tick, once the operator has confirmed the releases. Only
                    // a segment not yet handed over waits; one the platform refused already keeps that result.
                    // A flight skips this check, and that is safe, for three reasons. A flight rebuilt from the log by
                    // `reopen.rs` has `begun: true`, so `begin_segment` is never reached for it. A flight made by a running
                    // Core cannot meet a held provider: the held set is fixed at `Platform::open` and only shrinks, and this
                    // check runs before a flight is made. And a rebuilt flight can meet a held provider (a kill between
                    // the effect entry and the begin, then an unclean platform restart), but it is never begun again.
                    // This assumes that Core and the platform restart together: a platform that opened unclean under a
                    // Core that kept running would hold a provider a live flight of Core's is about to begin.
                    if !self.flights.contains_key(&key)
                        && parts
                            .modules
                            .releases_held(&part.operations[place].provider)
                    {
                        self.release_waits.insert(
                            live.order.as_str().to_owned(),
                            (
                                live.segments[place].clone(),
                                part.operations[place].provider.clone(),
                            ),
                        );
                        break;
                    }
                    // The last segment, before it is first handed over: the destination is confirmed again, by the
                    // caller, right before value moves, and the segment is handed over only if it is the owner accepted
                    // (`REQ-ORD-24`). A confirmation is used by one attempt.
                    if self.confirming && place == ending && !self.flights.contains_key(&key) {
                        match self.confirmed.remove(live.order.as_str()) {
                            Some(Confirmation::Same) => {}
                            Some(other) => {
                                self.not_confirmed
                                    .insert(live.order.as_str().to_owned(), other);
                                return Ok(Ran::Segments(Vec::new()));
                            }
                            None => {
                                self.to_confirm.insert(
                                    live.order.as_str().to_owned(),
                                    live.segments[place].clone(),
                                );
                                return Ok(Ran::Segments(Vec::new()));
                            }
                        }
                    }
                    self.hand_over(parts, live, place, &amount)?
                }
            };
            let next = match &done.outcome {
                SegmentOutcome::Settled { amount_out, .. } => {
                    match PositiveAmount::new(amount_out.clone()) {
                        Some(next) => Some(next),
                        None if place + 1 < part.operations.len() => {
                            // Nothing arrived to move on: the part can't go on, and the order is told so. The
                            // refusal is the settled segment's step, kept and appended once, so a run that stopped
                            // before the log took it records it when it goes on.
                            let at = (
                                live.order.as_str().to_owned(),
                                done.segment.as_str().to_owned(),
                            );
                            let when = now(parts.clock)?;
                            self.built_step(parts.log, &at, "refusal", || {
                                Ok(journal::verified(
                                    live.core,
                                    What::OrderRefusal {
                                        request: live.record.record_id().clone(),
                                        order: Some(live.order.clone()),
                                        class: OrderRefusalClass::NoRouteForAmount,
                                    },
                                    &when,
                                    Outcome::Observed {},
                                ))
                            })?;
                            None
                        }
                        None => None,
                    }
                }
                _ => None,
            };
            accounted.push(done);
            // What the next segment moves is what this one gave out, by its result that counted (`REQ-ORD-21`).
            match next {
                Some(next) if place + 1 < part.operations.len() => {
                    let left = left_after(
                        part.operations.as_slice(),
                        &live.record.bounds.operator_fee,
                        place,
                        &next,
                    );
                    if !holds_floor(left.as_ref(), live.floor) {
                        // Past the floor, the part waits for the customer, recorded as a state-machine input on
                        // the value the settled segment evidenced at its node (`waiting_at_floor`).
                        self.wait_at_floor(
                            parts.log,
                            parts.clock,
                            parts.fresh,
                            live.core,
                            live.order,
                            live.part,
                        )?;
                        break;
                    }
                    amount = next;
                }
                Some(next) => amount = next,
                None => break,
            }
        }
        Ok(Ran::Segments(accounted))
    }

    /// The segment at `place` of the part, as it stands, where its outcome is final.
    fn standing(&self, live: &Live<'_>, place: usize) -> Option<Accounted> {
        let segment = live.segments.get(place)?;
        let flight = self
            .flights
            .get(&(live.order.as_str().to_owned(), segment.as_str().to_owned()))?;
        let outcome = flight.outcome.clone().filter(is_final)?;
        Some(Accounted {
            segment: segment.clone(),
            transaction: Some(flight.transaction.clone()),
            effect: flight.effect.as_ref().map(|e| e.receipt.clone()),
            outcome,
        })
    }

    /// Hands over the part's segment at `place`, moving `amount`, or resumes it where it stopped, and accounts for it.
    fn hand_over(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        place: usize,
        amount: &PositiveAmount,
    ) -> Result<Accounted, SegmentsError> {
        let chosen = live
            .record
            .chosen()
            .ok_or(SegmentsError::Plan("the record chose no route"))?;
        let operation = chosen
            .parts
            .get(live.at)
            .and_then(|p| p.operations.get(place))
            .ok_or(SegmentsError::Plan(
                "the chosen route has no operation there",
            ))?;
        let segment = live
            .segments
            .get(place)
            .ok_or(SegmentsError::Plan("the plan has no segment there"))?;
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        // A segment the order Core follows retired is never handed over or taken on again, whatever it kept: its
        // value moves only on the route that replaced it (`INV-4`, `T-020-10`).
        if self.retired(live.order, segment) {
            return Err(SegmentsError::Retired(segment.clone()));
        }
        if let Some(flight) = self.flights.get(&at) {
            if flight.outcome.as_ref().is_some_and(is_final) {
                return Err(SegmentsError::AlreadyHandedOver(segment.clone()));
            }
            return self.advance(parts, live, &at, operation, true);
        }
        // A segment a reopened Core holds as handed over, its operation not read back, is never handed over again.
        if let Some(effect) = self.unread_effect(&at) {
            return Err(SegmentsError::AlreadyActed(effect.clone()));
        }
        let cited = sign::cited(live.record, operation).ok_or(SegmentsError::Plan(
            "the record's snapshot names no tuple for the operation",
        ))?;
        let transaction =
            match self
                .kept_moves
                .of(live.order.as_str(), segment.as_str(), &operation.provider)
            {
                Some(kept) => kept,
                None => {
                    let drawn = self.fresh_transaction(parts)?;
                    self.kept_moves.keep(
                        live.order.as_str(),
                        segment.as_str(),
                        &operation.provider,
                        &drawn,
                    );
                    drawn
                }
            };
        let inputs: BTreeMap<String, String> = cited
            .terms
            .required_inputs
            .iter()
            .filter_map(|name| Some((name.clone(), live.inputs.get(name)?.clone())))
            .collect();
        let carries: Vec<String> = inputs.keys().cloned().collect();
        let relies = self
            .reliances
            .resting(live.order, carries.iter().map(String::as_str));
        let provider_operation = sign::operation(&sign::Moving {
            operation,
            transaction: &transaction,
            amount,
            session: live.session,
            inputs,
        })
        .map_err(SegmentsError::Unwritten)?;

        // Policy decides the move; only a permit goes on (`REQ-AUZ-1`).
        let action = Action::MoveValue {
            order: live.order.clone(),
            segment: segment.clone(),
            provider: operation.provider.clone(),
            origin_reserve: live.origin_reserve.clone(),
            authorisation: live.authorisation.clone(),
            route: live.route.clone(),
            // The operation the permit names: the one built above, so nothing else is carried out under it.
            transaction: Some(transaction.clone()),
            amount: Some(amount.clone()),
        };
        let request = DecisionRequest {
            request: parts.fresh.id(),
            caller: live.caller.clone(),
            action: action.clone(),
            at: now(parts.clock)?,
        };
        let decision = parts.decisions.decide(&request)?;
        self.moves_decided
            .insert((live.order.as_str().to_owned(), segment.as_str().to_owned()));
        let Some(permit) = decision.permit() else {
            return Ok(Accounted {
                segment: segment.clone(),
                transaction: None,
                effect: None,
                outcome: SegmentOutcome::NotPermitted(decision.outcome),
            });
        };

        // The operation, signed. It, the question's entry and the effect's are built once, here, and appended
        // unchanged however often a step is tried again.
        let signed = sign::sign(
            parts.operator_key,
            &live.record.bounds,
            &live.operator.acts,
            &now(parts.clock)?,
            provider_operation,
        )
        .map_err(SegmentsError::Unwritten)?;
        let statement: Statement<ProviderOperation> = serde_json::from_slice(&signed)
            .map_err(|_| SegmentsError::Unwritten(Unwritten::Unsigned))?;
        let about = About {
            order: Some(live.order.clone()),
            segment: Some(segment.clone()),
            transaction: Some(transaction.clone()),
            node: None,
        };
        let question = journal::stated_entry(
            parts.evidence,
            &now(parts.clock)?,
            &signed,
            live.operator.clone(),
            live.operator,
            Some(about),
        )
        .map_err(|why| match why {
            Unappended::Append(failure) => SegmentsError::Append(failure),
            Unappended::Unrecordable => SegmentsError::Unwritten(Unwritten::Unsigned),
        })?;
        let effect = journal::verified(
            live.core,
            What::Effect {
                action,
                decision: permit,
            },
            &now(parts.clock)?,
            Outcome::ToTakeEffect {},
        );
        let mut steps = BTreeMap::new();
        for (name, entry) in [("question", question), ("effect", effect)] {
            entry.check().map_err(AppendFailure::Refused)?;
            let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
            steps.insert(
                name,
                Step {
                    entry,
                    receipt: None,
                },
            );
        }
        let started = parts.clock.now().floor();
        let began = Began::of(
            &statement.made_at,
            parts.catalogue.protocol_versions().unwrap_or_else(|| {
                rutent_contracts::provider_role::ProtocolVersions::only(
                    statement.protocol_version.as_str(),
                )
            }),
            started,
        );
        // The effect is built: the transaction is the flight's now, and a try after this one finds it there.
        self.kept_moves.built(live.order.as_str(), segment.as_str());
        self.flights.insert(
            at.clone(),
            InFlight {
                place,
                transaction,
                provider: operation.provider.clone(),
                caller: live.caller.clone(),
                began,
                statement,
                effect: None,
                begun: false,
                carried: false,
                answered: None,
                started: None,
                unknown: Vec::new(),
                steps,
                evidence: None,
                graded: None,
                graded_on: None,
                kept: None,
                fees: None,
                ended: false,
                outcome: None,
                charged: None,
                stated_out: None,
                reported: None,
                begin_refused: None,
                verdict: None,
                drains: Vec::new(),
                record: None,
                late: BTreeMap::new(),
                carries,
                relies,
                priced: measured::Priced::of(operation),
                heard: measured::hear(live.record, operation),
                record_entry: live.record_entry.cloned(),
                reopened: false,
                answer_logged: false,
                carried_on: false,
                payer_instruction_ended: false,
            },
        );
        self.advance(parts, live, &at, operation, true)
    }

    /// Takes a segment on from where it stopped: its question and effect appended, its value held, the segment
    /// begun, its calls named, its operation carried out once for its effect's receipt, and its outcome accounted
    /// for. A step that fails leaves everything before it kept, to go on from next time.
    fn advance(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
        operation: &rutent_contracts::router_api::Operation,
        hold: bool,
    ) -> Result<Accounted, SegmentsError> {
        // A segment a reopened Core rebuilt from the log was carried out, and its answer, if it came, went with the
        // Core that stopped: it is never carried out again, and its outcome is settled as an unknown one is
        // (`T-020-46`, `INV-8`).
        let flight = self.flight(at)?;
        if flight.reopened && flight.answered.is_none() {
            let effect = flight
                .effect
                .as_ref()
                .map(|e| e.receipt.clone())
                .ok_or(SegmentsError::Plan("a rebuilt segment has its effect"))?;
            return Err(SegmentsError::AlreadyActed(effect));
        }
        // The provider's reliance on each judgement its inputs rest on is recorded before anything of the segment is:
        // before its hold, its question, its effect and the operation. The log refusing one stops the segment here,
        // with nothing sent (`REQ-CPL-12`, `INV-7`).
        if !flight.relies.is_empty() {
            let (provider, relies) = (flight.provider.clone(), flight.relies.clone());
            let when = now(parts.clock)?;
            self.reliances
                .write(parts.log, live.core, &when, live.order, &provider, &relies)?;
        }
        let flight = self.flight(at)?;
        let (segment, place) = (id_of(&at.1)?, flight.place);
        let moved = flight.statement.statement.clone();
        // Held in flight from before its effect, at the amount it moves (`REQ-ORD-8`). A hold already there is this
        // segment's, from a try that stopped before.
        let held = held_at(operation, &moved).ok_or(SegmentsError::Plan(
            "the amount moved is one the route's operation can carry",
        ))?;
        // A stuck part's segment takes no hold: it still holds its value, or the part's resolution released it, and
        // a hold taken back would count what it no longer holds (`T-020-11`).
        if hold {
            match parts.exposures.hold(live.order, &segment, &held) {
                Ok(()) | Err(HoldError::AlreadyHeld) => {}
                Err(other) => return Err(SegmentsError::Hold(other)),
            }
        }
        let release = |exposures: &mut Exposures| exposures.release(live.order, &segment);

        if let Err(failure) = self.step(parts.log, at, "question") {
            if self.flight(at)?.effect.is_none() {
                release(parts.exposures);
            }
            return Err(failure);
        }
        // What it began under is read at the point a reopened Core reads it, just before its start effect is appended, not
        // when a first try built it: a try that failed before the effect and was taken up later began under the versions
        // then (`T-020-67`, `T-020-54`).
        if self.flight(at)?.effect.is_none() {
            let started = parts.clock.now().floor();
            let current = self.flight(at)?.statement.protocol_version.clone();
            let versions = parts.catalogue.protocol_versions().unwrap_or_else(|| {
                rutent_contracts::provider_role::ProtocolVersions::only(&current)
            });
            let flight = self.flight_mut(at)?;
            flight.began = Began::of(&flight.statement.made_at, versions, started);
        }
        // The effect's entry and its receipt, before anything takes effect (`INV-7`).
        let receipt = match self.step(parts.log, at, "effect") {
            Ok(receipt) => receipt,
            Err(failure) => {
                release(parts.exposures);
                return Err(failure);
            }
        };
        let flight = self.flight_mut(at)?;
        let effect = match &flight.effect {
            Some(effect) => effect.clone(),
            None => {
                let Entry::Verified(entry) = flight.steps["effect"].entry.entry() else {
                    return Err(SegmentsError::Plan("an effect is a verified entry"));
                };
                let What::Effect { action, decision } = &entry.what else {
                    return Err(SegmentsError::Plan("an effect's entry records an effect"));
                };
                let effect = effect_of(action.clone(), decision.clone(), receipt);
                flight.effect = Some(effect.clone());
                effect
            }
        };
        let (provider, transaction) = (flight.provider.clone(), flight.transaction.clone());
        let identifier = Identifier::new(transaction.as_str())
            .ok_or(SegmentsError::Plan("a transaction is an identifier"))?;
        let accounted = |outcome| Accounted {
            segment: segment.clone(),
            transaction: Some(transaction.clone()),
            effect: Some(effect.receipt.clone()),
            outcome,
        };

        // A segment the platform wouldn't begin stays refused: its outcome is kept before its result is appended, so
        // a run that stopped there finishes it so, and never begins it under a result that says it wasn't. Nothing
        // passed out, so its effect failed: its result is `failed`, never `unanswered`, and its value isn't in motion
        // (`part-waits-for-value-in-motion`).
        let refused = match flight.begin_refused {
            Some(refusal) => Some(refusal),
            None if !flight.begun => parts.modules.begin_segment(&provider, &identifier).err(),
            None => None,
        };
        if let Some(refusal) = refused {
            self.flight_mut(at)?.begin_refused = Some(refusal);
            let outcome = SegmentOutcome::NotHandedOver(refusal);
            self.result(parts, live, at, Outcome::Failed {})?;
            release(parts.exposures);
            self.finish(at, &outcome)?;
            return Ok(accounted(outcome));
        }
        if !self.flight(at)?.begun {
            self.flight_mut(at)?.begun = true;
            // The live segment's calls, from the chosen record: a call it doesn't name is refused (`REQ-MDL-21`). A
            // record that can't name them names none, which fails closed.
            let segment_identifier = Identifier::new(segment.as_str())
                .ok_or(SegmentsError::Plan("a segment is an identifier"))?;
            let _ = parts.modules.name_calls(
                &identifier,
                live.record,
                (live.at, place),
                &segment_identifier,
            );
        }
        self.input(
            parts,
            live,
            at,
            "bound",
            Some(&segment),
            Observed::ProviderBound {},
        )?;

        if !self.flight(at)?.carried {
            // Acted on once for its receipt, whatever retries its append had, and whichever segment it came back
            // for (`INV-8`).
            let started = parts.clock.now();
            let drained_at = now(parts.clock)?;
            if !self.acted.insert(key(&effect.receipt)) {
                return Err(SegmentsError::AlreadyActed(effect.receipt.clone()));
            }
            let statement = self.flight(at)?.statement.clone();
            let answered = parts.modules.carry_out(&effect, &provider, &statement);
            // Everything that came back is kept before any step that can fail.
            let events = parts.modules.take_events();
            let uses = parts.uses.take_uses();
            let flight = self.flight_mut(at)?;
            flight.carried = true;
            flight.started = Some(started);
            flight.answered = Some(answered);
            flight.unknown.extend(events.unknown.iter().cloned());
            let kept = [
                self.keep_drain(parts, live, &drained_at, drain::Raw::Events(events)),
                self.keep_drain(parts, live, &drained_at, drain::Raw::Uses(uses)),
            ];
            self.flight_mut(at)?
                .drains
                .extend(kept.into_iter().flatten());
        }
        self.deliver(parts.log, at)?;
        let outcome = self.account(parts, live, at)?;
        if is_final(&outcome) {
            self.finish(at, &outcome)?;
            self.measure_end(parts.clock, at, &outcome, None);
        } else {
            self.flight_mut(at)?.outcome = Some(outcome.clone());
        }
        Ok(accounted(outcome))
    }

    /// Accounts for what the segment's operation gave back.
    fn account(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
    ) -> Result<SegmentOutcome, SegmentsError> {
        let flight = self.flight(at)?;
        let segment = id_of(&at.1)?;
        let (provider, place) = (flight.provider.clone(), flight.place);
        let answered = flight.answered.clone().ok_or(SegmentsError::Plan(
            "an operation carried out gave something back",
        ))?;
        let bytes = match answered {
            Answered::Refused(PlatformRefusal::OutcomeUnknown) => {
                // The module passed something out, then ended with no answer: the platform's record is the
                // evidence, handed over with it. The segment stays in flight, held, and its effect's result is
                // `unanswered`, the first of its two: its outcome is settled only by a report and its confirmation
                // (`Segments::confirmed_failed`, `AC-6`).
                // The platform's own record of it is on the log first, and the outcome cites it: where the platform
                // reported one that the log hasn't taken yet, nothing more is written until it has (fail closed).
                let transaction = self.flight(at)?.transaction.as_str().to_owned();
                let reported = self
                    .flight(at)?
                    .unknown
                    .iter()
                    .any(|u| u.transaction == transaction);
                let record = self.unanswered.get(&transaction).cloned();
                if reported && record.is_none() {
                    return Err(SegmentsError::Append(AppendFailure::Unavailable));
                }
                self.input(
                    parts,
                    live,
                    at,
                    "unknown",
                    Some(&segment),
                    Observed::SegmentOutcomeUnknown {},
                )?;
                self.result(parts, live, at, Outcome::Unanswered {})?;
                return Ok(SegmentOutcome::Unknown(UnknownBy::Platform {
                    refusal: PlatformRefusal::OutcomeUnknown,
                    record,
                }));
            }
            Answered::Refused(refusal) => {
                // Refused before the module passed anything out: nothing moved, so its effect failed.
                self.end(parts, live, at)?;
                self.result(parts, live, at, Outcome::Failed {})?;
                parts.exposures.release(live.order, &segment);
                return Ok(SegmentOutcome::NotHandedOver(refusal));
            }
            Answered::Bytes(bytes) => bytes,
        };
        let chosen = live
            .record
            .chosen()
            .ok_or(SegmentsError::Plan("the record chose no route"))?;
        let operation = &chosen.parts[live.at].operations[place];
        let cited = sign::cited(live.record, operation).ok_or(SegmentsError::Plan(
            "the record's snapshot names no tuple for the operation",
        ))?;
        // Judged once: a later try reads the first verdict, so a key retired since can't undo a settled segment.
        let counted = match &self.flight(at)?.verdict {
            Some(verdict) => verdict.clone(),
            None => {
                let judged_at = parts.clock.now().floor();
                let began = self.flight(at)?.began.clone();
                let verdict = judge(
                    parts.catalogue,
                    (judged_at, &began),
                    &provider,
                    &self.flight(at)?.statement.statement,
                    cited.terms,
                    cited.quoted.as_ref(),
                    Units {
                        origin_decimals: operation.from.asset.decimals,
                        out_decimals: operation.to.asset.decimals,
                    },
                    &bytes,
                );
                self.flight_mut(at)?.verdict = Some(verdict.clone());
                verdict
            }
        };
        // Only a withdrawal's failure cancels the part: a recalculated route's first segment is no withdrawal.
        let first =
            place == 0 && operation.kind == rutent_contracts::router_api::OperationKind::Withdrawal;
        // A final outcome ends the segment and hands its record over before its result is appended, so the log
        // knows which release it ran on when it attributes the result: a release revoked mid-flight keeps its key
        // only for segments whose record shows they ran on it (`REQ-MDL-20`).
        let ends = matches!(
            counted,
            Ok(Counted::Succeeded { .. }
                | Counted::Failed
                | Counted::Refused(Refusal::Final(_) | Refusal::LiftsAtKnownTime(_)))
        );
        if ends {
            self.end(parts, live, at)?;
        }
        // The result's bytes are kept and appended as the provider's statement, whether or not it counts.
        // The provider the segment ran with hands its result over, whoever its envelope names as its maker.
        let presenter = relay::presenter(parts.catalogue, &provider, Role::Provider);
        let stated = match self.stated(parts, at, &bytes, &presenter) {
            Ok(receipt) => receipt,
            Err(Unappended::Unrecordable) => {
                return Ok(SegmentOutcome::NoResult(NotCounted::Unreadable));
            }
            Err(Unappended::Append(failure)) => return Err(SegmentsError::Append(failure)),
        };
        let counted = match counted {
            Ok(counted) => counted,
            Err(why) => return Ok(SegmentOutcome::NoResult(why)),
        };
        // A withdrawal's result, counted as its reserve's own, may carry what the payer is to do: held for the order's
        // caller as the reserve signed it, until a result says the withdrawal ended (provider-role 5.0.0).
        if first {
            self.take_payer_instruction(live, at, &bytes, ends);
        }
        match counted {
            Counted::Succeeded {
                handed_on,
                amount_in,
                amount_out,
                fee,
                ..
            } => {
                let figures = Figures {
                    amount_in,
                    amount_out,
                    fee,
                    handed_on,
                };
                let on = On {
                    stated: &stated,
                    bytes: &bytes,
                    figures: &figures,
                    late: false,
                    grade_only: false,
                };
                match self.settle_on(parts, live, at, on)? {
                    Settle::Waits(short) => Ok(SegmentOutcome::AwaitsEvidence(short)),
                    Settle::Settled {
                        amount_out,
                        evidence,
                    } => Ok(SegmentOutcome::Settled {
                        amount_out,
                        evidence,
                    }),
                    Settle::Graded => Err(SegmentsError::Plan("a settlement settles")),
                }
            }
            Counted::Failed
            | Counted::Refused(Refusal::Final(_) | Refusal::LiftsAtKnownTime(_))
                if first =>
            {
                // The withdrawal failed: nothing moved, the reserve cancels it, and the part ends (`REQ-ORD-40`).
                self.result(parts, live, at, Outcome::Failed {})?;
                self.input(
                    parts,
                    live,
                    at,
                    "cancelled",
                    None,
                    Observed::WithdrawalCancelled {},
                )?;
                parts.exposures.release(live.order, &segment);
                Ok(SegmentOutcome::WithdrawalCancelled)
            }
            Counted::Failed => {
                self.result(parts, live, at, Outcome::Failed {})?;
                self.input(
                    parts,
                    live,
                    at,
                    "failed",
                    Some(&segment),
                    Observed::SegmentFailed {},
                )?;
                Ok(SegmentOutcome::Failed)
            }
            Counted::Refused(Refusal::WaitsOnPerson(_)) => {
                // The provider sends the person to approve: its word, labelled as its statement (`REQ-ORD-26`).
                Ok(SegmentOutcome::WaitingOnThePerson(ProvidersStatement {
                    maker: provider,
                    statement: stated,
                    bytes,
                }))
            }
            Counted::Refused(refusal) => {
                self.result(parts, live, at, Outcome::Failed {})?;
                self.input(
                    parts,
                    live,
                    at,
                    "failed",
                    Some(&segment),
                    Observed::SegmentFailed {},
                )?;
                Ok(SegmentOutcome::Refused(refusal))
            }
            Counted::Unknown => {
                // The provider's word that the outcome is unknown: as the platform's, `unanswered` (`AC-6`).
                self.input(
                    parts,
                    live,
                    at,
                    "unknown",
                    Some(&segment),
                    Observed::SegmentOutcomeUnknown {},
                )?;
                self.result(parts, live, at, Outcome::Unanswered {})?;
                Ok(SegmentOutcome::Unknown(UnknownBy::Provider(stated)))
            }
        }
    }

    /// Grades a settled result's evidence and, unless only the grading is asked for, settles the segment on it: the
    /// entries graded, the segment's `segment_settled`, the effect's `done` result, its fee records, its charge held to
    /// the formula that bound it. Graded once per statement however often it is tried; one that waits is graded again
    /// next time, and another statement is graded anew until a grading is appended (#634). A
    /// settlement carried out late ([`Segments::confirmed_done`]) records no settlement time (a time the confirmation
    /// stretched says nothing of the provider's p99) and keeps the segment's hold, which the stuck part's own
    /// resolution releases (the hold over-reports rather than drop a live one).
    fn settle_on(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
        on: On<'_>,
    ) -> Result<Settle, SegmentsError> {
        let segment = id_of(&at.1)?;
        let (provider, place) = {
            let flight = self.flight(at)?;
            (flight.provider.clone(), flight.place)
        };
        let chosen = live
            .record
            .chosen()
            .ok_or(SegmentsError::Plan("the record chose no route"))?;
        let operation = &chosen.parts[live.at].operations[place];
        let cited = sign::cited(live.record, operation).ok_or(SegmentsError::Plan(
            "the record's snapshot names no tuple for the operation",
        ))?;
        let Figures {
            amount_in: stated_in,
            amount_out: stated_out,
            fee: stated_fee,
            handed_on,
        } = on.figures;
        let arrives = handed_on.clone();
        let amount_out = Amount::new(handed_on.clone())
            .ok_or(SegmentsError::Plan("a counted result states an amount"))?;
        let reversals = self
            .reversal_txs
            .get(live.order.as_str())
            .cloned()
            .unwrap_or_default();
        let flight = self.flight_mut(at)?;
        // A grading is the statement's it graded. Another statement is graded anew, on its own evidence id and time,
        // so an answer that grades below the floor now and one with its proof later are each judged on their own, and
        // a settlement never takes one statement's figures with another's grading (#634). Once any of a grading's
        // entries is appended, the settlement is that statement's alone.
        if flight.graded.is_some() && flight.graded_on.as_ref() != Some(on.stated) {
            let appended = flight
                .graded
                .as_ref()
                .is_some_and(|(_, steps)| steps.iter().any(|s| s.receipt.is_some()));
            if appended {
                return Err(SegmentsError::Plan(
                    "a segment settles on the statement whose grading was appended",
                ));
            }
            flight.graded = None;
            flight.graded_on = None;
            flight.evidence = None;
        }
        let (evidence, graded_at) = match &flight.evidence {
            Some(graded) => graded.clone(),
            None => {
                let graded = (parts.fresh.id(), now(parts.clock)?);
                flight.evidence = Some(graded.clone());
                graded
            }
        };
        let transaction = flight.transaction.clone();
        let mut settled = ToGrade {
            evidence: &evidence,
            order: live.order,
            part: live.part,
            segment: &segment,
            provider: &provider,
            transaction: &transaction,
            result: on.stated,
            bytes: on.bytes,
            operations: chosen.parts[live.at].operations.as_slice(),
            operator_fee: &live.record.bounds.operator_fee,
            place,
            segments: live.segments,
            end: live.route,
            amount_out: stated_out,
            arrives: &arrives,
            core: live.core,
            operator: live.operator,
            at: &graded_at,
            kept: &[],
            reversals: &reversals,
        };
        // What the grading reads and cites is kept and appended first, each once: a receipt is the log's to give.
        let kept = if self.flight(at)?.graded.is_none() {
            self.keep_asked(parts, live, at, &settled)?
        } else {
            self.kept_receipts(at)?
        };
        settled.kept = &kept;
        // Graded once it settles: what it settled on is kept and appended, each entry once (`INV-8`). One
        // that waits is graded again next time, since what is public may have changed (`REQ-ORD-33`).
        if self.flight(at)?.graded.is_none() {
            match parts.grading.grade(&settled) {
                Graded::Settles { cites, entries } => {
                    let steps = entries
                        .into_iter()
                        .map(kept_step)
                        .collect::<Result<Vec<_>, _>>()?;
                    let flight = self.flight_mut(at)?;
                    flight.graded = Some((cites, steps));
                    flight.graded_on = Some(on.stated.clone());
                }
                Graded::Waits(short) => return Ok(Settle::Waits(short)),
            }
        }
        if on.grade_only {
            return Ok(Settle::Graded);
        }
        let evidence = self.append_graded(parts.log, at)?;
        // What the grading answered is in the log: its entries' receipts, for a grading that raises on one.
        let receipts = self.graded_receipts(at)?;
        parts.grading.recorded(&settled, &receipts);
        // What the entries kept as the node's holder, kept in the record for the gate on what leaves it (F1).
        let appended: Vec<(Entry, Receipt)> = self
            .flight(at)?
            .graded
            .as_ref()
            .map(|(_, steps)| {
                steps
                    .iter()
                    .filter_map(|s| Some((s.entry.entry().clone(), s.receipt.clone()?)))
                    .collect()
            })
            .unwrap_or_default();
        self.note_kept(appended.iter().map(|(entry, receipt)| (entry, receipt)));
        self.note_settled_into(parts, live, operation, &at.1, receipts.first())?;
        let state_evidence = stm::Id::new(evidence.as_str())
            .ok_or(SegmentsError::Plan("an evidence id is an id"))?;
        self.input(
            parts,
            live,
            at,
            "settled",
            Some(&segment),
            Observed::SegmentSettled {
                evidence: state_evidence,
            },
        )?;
        self.result(parts, live, at, Outcome::Done {})?;
        if !on.late
            && let Some(declared) = cited.declared_seconds
        {
            self.settlement(parts, live, at, declared)?;
        }
        // The fee captured, recorded once the segment settled (`REQ-AUD-11`): attributed to its provider,
        // and on a part's final deposit the operator's too, which that provider keeps back.
        if self.flight(at)?.fees.is_none() {
            let fees = crate::closing::fees(&settled)
                .into_iter()
                .map(kept_step)
                .collect::<Result<Vec<_>, _>>()?;
            self.flight_mut(at)?.fees = Some(fees);
        }
        self.append_fees(parts.log, at)?;
        if !on.late {
            parts.exposures.release(live.order, &segment);
        }
        // Its charge, held to the formula that bound it as soon as it settled, before the next segment is
        // handed over (`REQ-QTE-5`, `AC-14`), whatever it states of billing it separately.
        self.note_charge(
            live,
            at,
            operation,
            cited.price,
            on.stated,
            (stated_in.as_str(), stated_fee),
        )?;
        self.flight_mut(at)?.stated_out = Amount::new(stated_out.clone());
        self.check_charge(parts, live, at)?;
        // What it reported, and the pair it makes with the segment before it (`REQ-ORD-9`): a detection, so what it
        // can't build is parked and the settlement goes on (`ADR-0009`).
        self.report_end(
            live,
            at,
            operation,
            cited.terms,
            on.stated,
            pairs::Figures {
                out: stated_out.as_str(),
                fee: stated_fee,
                amount_in: stated_in.as_str(),
            },
        );
        Ok(Settle::Settled {
            amount_out,
            evidence,
        })
    }

    /// Takes the provider's later statement about the move of `segment` of `live`'s order, whose outcome is unknown,
    /// as evidence of what it came to (`REQ-ORD-1`, `T-020-20`): it is attributable (its signature verifies under a
    /// key its maker published for statements), a result, and names the transaction the move ran under; the move's
    /// own provider's is judged as the segment's own result is, against the operation Core signed. It is kept once as
    /// its maker's stated entry about the order, the segment and the transaction, however often it is tried. It moves
    /// nothing and settles nothing by itself: a reporter names it ([`crate::stuck::Stuck::report_segment_outcome`]) and a
    /// confirmer, with another maker's, confirms; or, where it is the provider's answer to Core's own status question
    /// and its part isn't stuck, Core settles on it once it grades ([`Segments::answer_settles`], #634).
    pub fn late_statement(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
    ) -> Result<Late, LateRefused> {
        self.late_taken(parts, live, segment, bytes, None, Taking::Told)
    }

    /// [`Segments::late_statement`] for a reader of what is kept: held as evidence a report or a confirmation can name,
    /// its entry written once where it has none yet (`kept` is `None`), and nothing of it handed to the payer. A
    /// statement kept earlier may carry an instruction a later one, or a reopening, dropped. One that says the
    /// withdrawal ended still takes the held instruction away.
    ///
    /// # Errors
    ///
    /// As [`Segments::late_statement`].
    pub(crate) fn late_held(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
        kept: Option<&Receipt>,
    ) -> Result<Late, LateRefused> {
        let held = Taking::Held {
            verified_then: false,
        };
        self.late_taken(parts, live, segment, bytes, kept, held)
    }

    /// [`Segments::late_held`] of the statement a report names, kept as the stated entry at `kept`: with
    /// `verified_then`, for one the log verified as its maker's when it took it, judged with the key as it was then, as
    /// the report was ([`Segments::word_of`]).
    ///
    /// # Errors
    ///
    /// As [`Segments::late_statement`].
    pub(crate) fn late_named(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
        kept: &Receipt,
        verified_then: bool,
    ) -> Result<Late, LateRefused> {
        let held = Taking::Held { verified_then };
        self.late_taken(parts, live, segment, bytes, Some(kept), held)
    }

    /// [`Segments::late_statement`] of a statement Core kept already, as the stated entry at `kept` (an answer the
    /// reversals took, late or to Core's status question, `T-020-48`): judged as it is, and kept once, that entry
    /// being its evidence, never a second entry of the same bytes.
    ///
    /// # Errors
    ///
    /// As [`Segments::late_statement`].
    pub fn late_kept(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
        kept: &Receipt,
    ) -> Result<Late, LateRefused> {
        self.late_taken(parts, live, segment, bytes, Some(kept), Taking::Told)
    }

    /// Takes, from `bytes`, a later statement about the withdrawal `segment` of `live`'s part whose outcome is unknown,
    /// handed over by the platform, what it does to the payer instruction held for the withdrawal (provider-role 5.0.0):
    /// judged as [`Segments::late_statement`] judges it, its signature verified and its maker the withdrawal's own
    /// reserve, and nothing else recorded or kept by it. Whether it counted as the reserve's word about the withdrawal.
    pub fn late_payer_instruction(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
    ) -> bool {
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        match self.judged_late(parts, live, segment, bytes) {
            Ok(Judged {
                retires,
                withdrawal: true,
                ..
            }) => {
                self.take_payer_instruction(live, &at, bytes, retires);
                true
            }
            _ => false,
        }
    }

    /// Whether `bytes` is a signed statement about the move of `segment` to keep with the others of it: one that counts
    /// as evidence, or its own provider's result that doesn't, which stands against a `failed` all the same.
    pub(crate) fn of_the_move(
        &self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
    ) -> bool {
        match self.judged_late(parts, live, segment, bytes) {
            Ok(_) | Err(LateRefused::NotCounted) => true,
            Err(LateRefused::Unreadable) => self
                .word_of(parts, live, segment, bytes, false)
                .against
                .is_some(),
            Err(_) => false,
        }
    }

    /// What `bytes`, a statement kept of the move of `segment`, says of it, judged as [`Segments::late_statement`]
    /// judges it, and whether and why it stands against a `failed` of it. Nothing of it is taken: no entry, and no
    /// change to what the payer is told. This one judgement is what the report of a move, its confirmation, its warning
    /// and the count of contradictory answers read.
    ///
    /// Any result of the move's own provider about the move's own transaction stands against a `failed`, unless its body
    /// reads and says plainly `failed`, `refused` or `unknown`. One that can't be verified now stands against it too
    /// ([`Against::Unverified`]); the caller holds that to its having verified when it was kept. With `verified_then`,
    /// for one the log verified as its maker's when it took it, it is judged with the key as it was then
    /// ([`Catalogue::verify_statement_kept_under`]).
    pub(crate) fn word_of(
        &self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
        verified_then: bool,
    ) -> KeptWord {
        let (why, not_counted) = match self.judged_why(parts, live, segment, bytes, verified_then) {
            Ok(judged) => {
                let against = (judged.says == Says::Settled).then_some(Against::Settled);
                return KeptWord {
                    says: judged.says,
                    refused: judged.refused,
                    failed: judged.says == Says::Failed,
                    against,
                    contradicts: against.is_some(),
                };
            }
            Err(refused) => refused,
        };
        let mut word = KeptWord::nothing();
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        let Some(flight) = self.flights.get(&at) else {
            return word;
        };
        let Ok(body) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return word;
        };
        // The move's own provider's, about its own transaction or naming none that can be read.
        let named = body["statement"]["transaction"].as_str();
        if body["maker"] != flight.provider.as_str()
            || named.is_some_and(|named| named != flight.transaction.as_str())
        {
            return word;
        }
        let plain = plain_outcome(bytes);
        match why {
            LateRefused::Unattributable => {
                word.failed = plain == Some(PlainOutcome::Failed);
                word.against = Some(Against::Unverified);
                word.contradicts = plain.is_none();
            }
            LateRefused::Unreadable | LateRefused::NotCounted if plain.is_none() => {
                word.against = Some(Against::NotAccepted(failed_check(not_counted.as_ref())));
                word.contradicts = true;
            }
            _ => {}
        }
        word
    }

    /// A later statement about `segment` of `live`'s order, judged ([`Segments::late_statement`]). Nothing is recorded.
    fn judged_late(
        &self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
    ) -> Result<Judged, LateRefused> {
        self.judged_why(parts, live, segment, bytes, false)
            .map_err(|(why, _)| why)
    }

    /// [`Segments::judged_late`], with the check a result that doesn't count fails.
    fn judged_why(
        &self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
        verified_then: bool,
    ) -> Result<Judged, (LateRefused, Option<NotCounted>)> {
        if self.unknown_move(live.order, segment).is_none() {
            return Err((LateRefused::NotUnknown, None));
        }
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        let (provider, place, transaction, statement, began) = {
            let flight = self
                .flights
                .get(&at)
                .ok_or((LateRefused::NotUnknown, None))?;
            (
                flight.provider.clone(),
                flight.place,
                flight.transaction.clone(),
                flight.statement.statement.clone(),
                flight.began.clone(),
            )
        };
        let at_instant = parts.clock.now().floor();
        let verified = if verified_then {
            parts.catalogue.verify_statement_kept_under(
                bytes,
                at_instant,
                &began.versions,
                began.at,
            )
        } else {
            parts
                .catalogue
                .verify_statement_under(bytes, at_instant, &began.versions, began.at)
        };
        verified.map_err(|_| (LateRefused::Unattributable, None))?;
        let body: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| (LateRefused::Unreadable, None))?;
        if body["shape"] != rutent_contracts::provider_role::RESULT_SHAPE {
            return Err((LateRefused::Unreadable, None));
        }
        match body["statement"]["transaction"].as_str() {
            Some(named) if named == transaction.as_str() => {}
            Some(_) => return Err((LateRefused::OfAnotherTransaction, None)),
            None => return Err((LateRefused::Unreadable, None)),
        }
        if body["maker"] != provider.as_str() {
            return Ok(Judged {
                says: Says::Nothing,
                refused: false,
                retires: false,
                counted: None,
                withdrawal: false,
            });
        }
        let chosen = live
            .record
            .chosen()
            .ok_or((LateRefused::NotCounted, None))?;
        let operation = &chosen.parts[live.at].operations[place];
        let cited = sign::cited(live.record, operation).ok_or((LateRefused::NotCounted, None))?;
        let withdrawal =
            place == 0 && operation.kind == rutent_contracts::router_api::OperationKind::Withdrawal;
        let mut retires = true;
        let (says, refused, counted) = match judge::judge_verified(
            &provider,
            &statement,
            cited.terms,
            cited.quoted.as_ref(),
            Units {
                origin_decimals: operation.from.asset.decimals,
                out_decimals: operation.to.asset.decimals,
            },
            bytes,
        ) {
            Ok(counted @ Counted::Succeeded { .. }) => (Says::Settled, false, Some(counted)),
            Ok(Counted::Failed) => (Says::Failed, false, None),
            // The provider may refuse only the repeat (a rate limit, a maintenance window), and its answer doesn't
            // say which run made it: the original may have moved the value.
            Ok(Counted::Refused(Refusal::Final(_))) => (Says::Unknown, true, None),
            Ok(Counted::Refused(Refusal::LiftsAtKnownTime(_))) => (Says::Unknown, false, None),
            Ok(_) => {
                retires = false;
                (Says::Unknown, false, None)
            }
            Err(why) => return Err((LateRefused::NotCounted, Some(why))),
        };
        Ok(Judged {
            says,
            refused,
            retires,
            counted,
            withdrawal,
        })
    }

    fn late_taken(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        bytes: &[u8],
        kept: Option<&Receipt>,
        taking: Taking,
    ) -> Result<Late, LateRefused> {
        let (tell, verified_then) = match taking {
            Taking::Told => (true, false),
            Taking::Held { verified_then } => (false, verified_then),
        };
        let Judged {
            says,
            refused,
            retires,
            counted,
            withdrawal,
        } = self
            .judged_why(parts, live, segment, bytes, verified_then)
            .map_err(|(why, _)| why)?;
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        let (provider, transaction) = {
            let flight = self.flights.get(&at).ok_or(LateRefused::NotUnknown)?;
            (flight.provider.clone(), flight.transaction.clone())
        };
        // The withdrawal's later word, or its answer to Core's status question, counted as its reserve's own (its
        // signature verified): it hands the payer the instruction it carries, or says the withdrawal ended and retires
        // the one held (provider-role 5.0.0). Only handing one over needs `tell`: one that says the withdrawal ended
        // takes the held instruction away whoever brings it.
        if withdrawal && (tell || retires) {
            // A final or lifting refusal retires the instruction held, whatever it says of the move: the payer is
            // asked for nothing more.
            self.take_payer_instruction(live, &at, bytes, retires);
        }
        let flight = self.flights.get_mut(&at).ok_or(LateRefused::NotUnknown)?;
        if !flight.late.contains_key(bytes)
            && let Some(kept) = kept
        {
            flight.late.insert(
                bytes.to_vec(),
                LateKept {
                    entry: None,
                    receipt: Some(kept.clone()),
                    bytes: bytes.to_vec(),
                    says,
                    counted: counted.clone(),
                },
            );
        }
        if !flight.late.contains_key(bytes) {
            let about = About {
                order: Some(live.order.clone()),
                segment: Some(segment.clone()),
                transaction: Some(transaction),
                node: None,
            };
            let received_at = now(parts.clock).map_err(LateRefused::Append)?;
            let entry = journal::stated_entry(
                parts.evidence,
                &received_at,
                bytes,
                maker(parts.catalogue, bytes),
                &relay::presenter(parts.catalogue, &provider, Role::Provider),
                Some(about),
            )
            .map_err(|why| match why {
                Unappended::Append(failure) => LateRefused::Append(failure),
                Unappended::Unrecordable => LateRefused::Unreadable,
            })?;
            let entry = GeneralEntry::try_from(entry)
                .map_err(|v| LateRefused::Append(AppendFailure::Refused(v)))?;
            flight.late.insert(
                bytes.to_vec(),
                LateKept {
                    entry: Some(entry),
                    receipt: None,
                    bytes: bytes.to_vec(),
                    says,
                    counted,
                },
            );
        }
        let kept = flight.late.get_mut(bytes).ok_or(LateRefused::NotUnknown)?;
        let receipt = match (&kept.receipt, &kept.entry) {
            (Some(receipt), _) => receipt.clone(),
            (None, Some(entry)) => {
                let receipt =
                    journal::append_general(parts.log, entry).map_err(LateRefused::Append)?;
                kept.receipt = Some(receipt.clone());
                receipt
            }
            (None, None) => return Err(LateRefused::NotUnknown),
        };
        Ok(Late {
            receipt,
            says,
            refused,
        })
    }

    /// The late result the report named, as Core took it and judged it settled, and what grading it comes to
    /// (`T-020-09`): `Ok` where it grades, `Err(None)` where Core took no such result of the segment's own provider or
    /// it doesn't say settled, or the grading stopped, `Err(Some(why))` where `CMP-EVIDENCE` has it wait. Nothing of the
    /// settlement is recorded; the statements the grading reads are kept in the log, as any grading keeps them.
    pub fn grade_late(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        evidence: &Receipt,
    ) -> Result<(), Option<Short>> {
        match self.grade_late_on(parts, live, segment, evidence) {
            Ok(()) => Ok(()),
            Err(Ungraded::Waits(short)) => Err(Some(short)),
            Err(Ungraded::NotSettled | Ungraded::Stopped(_)) => Err(None),
        }
    }

    /// [`Segments::grade_late`], holding the grade to the floor of the segment's tuple too, as an answer Core settles
    /// on is held ([`Segments::answer_settles`]): a success is confirmed only at or above it (`REQ-AUZ-4`). Below it,
    /// `Err(None)`.
    pub(crate) fn grade_late_at_floor(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        evidence: &Receipt,
    ) -> Result<(), Option<Short>> {
        self.grade_late(parts, live, segment, evidence)?;
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        match self.held_to_floor(parts, live, &at) {
            Ok(true) => Ok(()),
            Ok(false) | Err(_) => Err(None),
        }
    }

    /// The inner node the route's own plan pays `segment` into, and the canonical address of its registered holding
    /// account in force (`REQ-CAT-23`): `None` where the segment pays into no inner node (a final deposit, paid out to
    /// the route's destination), or the node is no public end (taken off the operator's public list, its holding
    /// account still on record for the value resting there: `Catalogue::is_public_end`), or the node holds no account
    /// in force, or one with no address. Read from the catalogue, never from a reader; asked before grading and again
    /// after it, so both refuse alike.
    pub(crate) fn registered_address_it_pays_into(
        &self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
    ) -> Option<(String, String)> {
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        let flight = self.flight(&at).ok()?;
        let node = live
            .record
            .chosen()?
            .parts
            .get(live.at)?
            .operations
            .get(flight.place)
            .map(|operation| &operation.to.node)?;
        let rutent_contracts::provider_role::NodeRef::Inner(node) = node else {
            return None;
        };
        if !parts
            .catalogue
            .is_public_end(&rutent_prov::catalogue::Endpoint::Inner(
                node.as_str().to_owned(),
            ))
        {
            return None;
        }
        let address = parts
            .catalogue
            .holding_in_force(node)?
            .address
            .as_deref()
            .map(rutent_prov::catalogue::canonical_address)?;
        Some((node.as_str().to_owned(), address))
    }

    /// Whether the grading held for `segment` (graded by [`Segments::grade_late_at_floor`]) backs a done confirmed on
    /// its moving provider's own statement (`REQ-AUZ-4`): the strongest grade, a public record Core checked
    /// (grade 1), whatever the tuple's floor, whose movement went to the address of the registered holding account in
    /// force now (`REQ-CAT-23`) of the inner node the route's own plan names as the segment's `to`
    /// ([`Segments::registered_address_it_pays_into`]), never an account registered before. The registered side of the
    /// comparison never comes from the reader; the destination it is compared with is the movement's destination as the
    /// reader reported it, so the trust in the reader to report the chain correctly remains, as before. The movement is
    /// compared by its `held`, which closing writes only where it compared that destination with the registered address
    /// and found them equal, and the address `held` names is compared again, here, with the account in force. Only the
    /// address is compared: this does not detect a new holder registered at the same address, and the value being at
    /// the registered address is what the rule protects. A movement `history` holds as another segment's evidence backs
    /// nothing (`REQ-ORD-38`). Anything less drops the grading, none of whose entries is appended, so a later
    /// confirmation is graded anew; the reads and questions the grading made may be on the log.
    pub(crate) fn graded_into_its_registered_account(
        &mut self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        history: &[(Receipt, Entry)],
    ) -> Result<(), NotIntoTheRegisteredAccount> {
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        let checked = self.check_its_registered_account(parts, live, (&at, segment), history);
        if checked.is_err() {
            self.drop_unappended_grading(&at);
        }
        checked
    }

    fn check_its_registered_account(
        &self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        (at, segment): (&(String, String), &Id),
        history: &[(Receipt, Entry)],
    ) -> Result<(), NotIntoTheRegisteredAccount> {
        use NotIntoTheRegisteredAccount::{Elsewhere, Ungraded};
        let flight = self.flight(at).map_err(|_| Ungraded)?;
        let (cites, steps) = flight.graded.as_ref().ok_or(Ungraded)?;
        let (grade, movement) = steps
            .iter()
            .find_map(|step| match step.entry.entry() {
                Entry::Verified(v) => match &v.what {
                    What::Evidence {
                        evidence,
                        grade,
                        movement,
                        ..
                    } if evidence == cites => Some((*grade, movement.as_ref())),
                    _ => None,
                },
                Entry::Stated(_) => None,
            })
            .ok_or(Ungraded)?;
        let movement = match movement {
            Some(movement)
                if grade == rutent_contracts::provider_role::EvidenceGrade::PublicRecord =>
            {
                movement
            }
            _ => return Err(Ungraded),
        };
        // One movement, one segment: one the log holds as another segment's evidence backs nothing here.
        let theirs = history.iter().any(|(_, entry)| match entry {
            Entry::Verified(v) => matches!(&v.what, What::Evidence {
                order,
                segment,
                movement: Some(other),
                ..
            } if other.network == movement.network
                && other.id == movement.id
                && (order.as_str(), segment.as_str()) != (at.0.as_str(), at.1.as_str())),
            Entry::Stated(_) => false,
        });
        if theirs {
            return Err(Ungraded);
        }
        let (node, registered) = self
            .registered_address_it_pays_into(parts, live, segment)
            .ok_or(NotIntoTheRegisteredAccount::NoAccount)?;
        // Closing writes no `held` where the destination the reader reported isn't the registered address.
        let held = movement.held.as_deref().ok_or(Elsewhere)?;
        if held.node.as_str() != node
            || rutent_prov::catalogue::canonical_address(held.address.as_str()) != registered
        {
            return Err(Elsewhere);
        }
        Ok(())
    }

    /// Drops the grading held for the segment at `at` where none of its entries is appended, as a grading below the
    /// floor is dropped: the next confirmation, or this one once its proof is public, is graded anew.
    fn drop_unappended_grading(&mut self, at: &(String, String)) {
        let Ok(flight) = self.flight_mut(at) else {
            return;
        };
        let appended = flight
            .graded
            .as_ref()
            .is_some_and(|(_, steps)| steps.iter().any(|s| s.receipt.is_some()));
        if !appended {
            flight.graded = None;
            flight.graded_on = None;
            flight.evidence = None;
        }
    }

    /// [`Segments::grade_late`], saying apart a grading that stopped, an append refused say, from an answer that
    /// doesn't settle.
    fn grade_late_on(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
        evidence: &Receipt,
    ) -> Result<(), Ungraded> {
        if self.unknown_move(live.order, segment).is_none() {
            return Err(Ungraded::NotSettled);
        }
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        let (stated, bytes, figures) = self
            .late_figures(&at, evidence)
            .ok_or(Ungraded::NotSettled)?;
        let on = On {
            stated: &stated,
            bytes: &bytes,
            figures: &figures,
            late: true,
            grade_only: true,
        };
        match self.settle_on(parts, live, &at, on) {
            Ok(Settle::Waits(short)) => Err(Ungraded::Waits(short)),
            Ok(_) => Ok(()),
            Err(why) => Err(Ungraded::Stopped(why)),
        }
    }

    /// The late result held for `evidence`: its receipt, its bytes and the figures it counted for, only where it was
    /// taken as the segment's own provider's and says settled.
    fn late_figures(
        &self,
        at: &(String, String),
        evidence: &Receipt,
    ) -> Option<(Receipt, Vec<u8>, Figures)> {
        let kept = self
            .flights
            .get(at)?
            .late
            .values()
            .find(|l| l.receipt.as_ref() == Some(evidence))?;
        let Some(Counted::Succeeded {
            amount_in,
            amount_out,
            fee,
            handed_on,
            ..
        }) = kept.counted.clone()
        else {
            return None;
        };
        (kept.says == Says::Settled).then(|| {
            (
                evidence.clone(),
                kept.bytes.clone(),
                Figures {
                    amount_in,
                    amount_out,
                    fee,
                    handed_on,
                },
            )
        })
    }

    /// Records the outcome of the move of `segment` of `order`, unknown until now, as done, once its report and a
    /// confirmation of it by another actor were permitted and the late result the report named grades
    /// ([`Segments::grade_late`]): the segment ends on the platform, the entries it graded to, the segment's
    /// `segment_settled` on them, then the effect's final `result`, `done`, after its `unanswered` one, each the
    /// segment's own step, built once and appended until the log takes it, and its fee records and charge check as any
    /// settlement's (`REQ-ORD-1`, `REQ-ORD-33`, `unknown-outcome-settles-on-its-confirmation`, `AC-6`). Nothing is
    /// recorded for a result that doesn't grade.
    pub fn confirmed_done(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        confirmed: ConfirmedDone<'_>,
    ) -> Result<Receipt, SegmentsError> {
        let at = (
            confirmed.order.as_str().to_owned(),
            confirmed.segment.as_str().to_owned(),
        );
        if self
            .unknown_move(confirmed.order, confirmed.segment)
            .is_none()
        {
            return Err(SegmentsError::Plan(
                "only a move whose outcome is unknown, its result unanswered, is confirmed",
            ));
        }
        let (stated, bytes, figures) =
            self.late_figures(&at, confirmed.evidence)
                .ok_or(SegmentsError::Plan(
                    "a move is confirmed done on a late result Core took as settled",
                ))?;
        self.end(parts, live, &at)?;
        let on = On {
            stated: &stated,
            bytes: &bytes,
            figures: &figures,
            late: true,
            grade_only: false,
        };
        let amount_out = match self.settle_on(parts, live, &at, on)? {
            Settle::Settled { amount_out, .. } => amount_out,
            Settle::Waits(_) | Settle::Graded => {
                return Err(SegmentsError::Plan(
                    "a late result graded before it settles",
                ));
            }
        };
        let evidence = self.append_graded(parts.log, &at)?;
        let settled = SegmentOutcome::Settled {
            amount_out,
            evidence,
        };
        self.finish(&at, &settled)?;
        self.measure_end(parts.clock, &at, &settled, Some(&stated));
        self.flight(&at)?
            .steps
            .get("result: done")
            .and_then(|s| s.receipt.clone())
            .ok_or(SegmentsError::Plan(
                "a settled segment's result is recorded",
            ))
    }

    /// Settles the move of `answered.segment`, unknown until now, on its own provider's answer to Core's status
    /// question, `answered.evidence`, which the segments took and judged settled ([`Segments::late_kept`]), with no
    /// second actor's confirmation (#634): only while its part isn't stuck, and only where the answer grades through
    /// `CMP-EVIDENCE` ([`Segments::grade_late`]) at or above the evidence floor the operator set on the segment's
    /// tuple. It then takes the path a confirmed done takes ([`Segments::confirmed_done`]): the entries it graded to,
    /// `segment_settled`, the effect's final result, `done`, its fees and charge check (`REQ-ORD-1`, `REQ-ORD-33`,
    /// `REQ-ORD-39`). An answer that doesn't grade, grades below the floor or says anything else settles nothing, and
    /// a stuck part keeps its report and confirmation (`AC-6`).
    ///
    /// # Errors
    ///
    /// Why nothing settled. The grading keeps in the log the statements it reads, as any grading does, whatever it
    /// comes to; nothing of the settlement is recorded but where [`AnswerUnsettled::Unrecorded`] says an append or the
    /// grading stopped, which a later call takes on from where it stopped.
    pub fn answer_settles(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        answered: ConfirmedDone<'_>,
    ) -> Result<Receipt, AnswerUnsettled> {
        if self.stuck(answered.order, answered.part) {
            return Err(AnswerUnsettled::Stuck);
        }
        match self.grade_late_on(parts, live, answered.segment, answered.evidence) {
            Ok(()) => {}
            Err(Ungraded::Waits(short)) => return Err(AnswerUnsettled::Waits(short)),
            Err(Ungraded::NotSettled) => return Err(AnswerUnsettled::NotSettled),
            Err(Ungraded::Stopped(why)) => return Err(AnswerUnsettled::Unrecorded(why)),
        }
        let at = (
            answered.order.as_str().to_owned(),
            answered.segment.as_str().to_owned(),
        );
        if !self
            .held_to_floor(parts, live, &at)
            .map_err(AnswerUnsettled::Unrecorded)?
        {
            return Err(AnswerUnsettled::BelowFloor);
        }
        self.confirmed_done(parts, live, answered)
            .map_err(AnswerUnsettled::Unrecorded)
    }

    /// Whether the grading held for the segment at `at` is at or above the evidence floor the operator set on its
    /// tuple (`REQ-ORD-39`); a tuple with no floor is met by none. A grading below it, none of whose entries is
    /// appended, is dropped.
    fn held_to_floor(
        &mut self,
        parts: &Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
    ) -> Result<bool, SegmentsError> {
        let place = self.flight(at)?.place;
        let graded = self.flight(at)?.graded.as_ref().and_then(|(cites, steps)| {
            steps.iter().find_map(|step| match step.entry.entry() {
                Entry::Verified(v) => match &v.what {
                    What::Evidence {
                        evidence, grade, ..
                    } if evidence == cites => Some(*grade),
                    _ => None,
                },
                Entry::Stated(_) => None,
            })
        });
        let floor = live
            .record
            .chosen()
            .and_then(|chosen| chosen.parts.get(live.at))
            .and_then(|part| part.operations.get(place))
            .and_then(|operation| {
                parts
                    .catalogue
                    .evidence_floor(&crate::closing::tuple_of(operation))
            });
        match (graded, floor) {
            (Some(graded), Some(floor))
                if !rutent_evidence::GradeExt::is_stronger_than(floor, graded) =>
            {
                Ok(true)
            }
            _ => {
                // A grading below the floor is kept for nothing: the next answer, or this one once its proof is
                // public, is graded anew, so proof that firms up over time still settles (#634).
                self.flight(at)?;
                self.drop_unappended_grading(at);
                Ok(false)
            }
        }
    }

    /// Puts `promotion.provider`'s staged release in force, as policy decides, by the decision's caller: only the
    /// version staged now, so a permit to promote one release promotes no other (`REQ-AUZ-6`, `REQ-MDL-4`,
    /// ADR-0014). Core asks the decision itself, before it reads the staging, so a refused caller is told it is not
    /// permitted whether or not anything is staged, and its attempt is recorded (`F-025`'s L6, `T-020-49`); it records
    /// the effect before it calls the platform, and its result after; an effect is marked acted on only once the
    /// platform put the release in force.
    pub fn promote(
        &mut self,
        log: &mut dyn Log,
        decisions: &mut dyn Decisions,
        modules: &mut dyn Modules,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        promotion: &Promotion<'_>,
    ) -> Result<String, PromoteRefused> {
        let action = Action::ChangeCatalogue {
            change: CatalogueChange::Promote,
            provider: promotion.provider.clone(),
            version: Some(promotion.version.clone()),
            tuple: None,
            class: None,
            advertising_keys: Vec::new(),
            statement_key: None,
            setting: None,
            versions: Vec::new(),
            public_network: None,
        };
        let request = DecisionRequest {
            request: fresh.id(),
            caller: promotion.caller.clone(),
            action: action.clone(),
            at: now(clock)?,
        };
        let decision = decisions.decide(&request)?;
        let Some(permit) = decision.permit() else {
            return Err(PromoteRefused::NotPermitted(decision.outcome));
        };
        // Read only once permitted: what is staged is the permitted caller's to learn.
        let staged = modules
            .staged(promotion.provider)
            .ok_or(PromoteRefused::NothingStaged)?;
        if staged != promotion.version.as_str() {
            return Err(PromoteRefused::NotTheStagedVersion { staged });
        }
        let receipt = journal::append(
            log,
            journal::verified(
                promotion.core,
                What::Effect {
                    action: action.clone(),
                    decision: permit.clone(),
                },
                &now(clock)?,
                Outcome::ToTakeEffect {},
            ),
        )?;
        let effect = Effect {
            action,
            decision: permit,
            receipt,
        };
        // Compared again right before the platform is asked, which puts in force whatever is staged.
        let staged_now = modules.staged(promotion.provider);
        let promoted = match staged_now.as_deref() == Some(promotion.version.as_str()) {
            true => carry_promotion(modules, &effect, &request.caller.acts, clock),
            false => Err(PromoteRefused::NotTheStagedVersion {
                staged: staged_now.unwrap_or_default(),
            }),
        };
        let outcome = match promoted {
            Ok(_) => Outcome::Done {},
            Err(_) => Outcome::Failed {},
        };
        journal::append(
            log,
            journal::verified(
                promotion.core,
                What::Result {
                    effect: effect.receipt.clone(),
                },
                &now(clock)?,
                outcome,
            ),
        )?;
        if promoted.is_ok() {
            self.acted.insert(key(&effect.receipt));
        }
        promoted
    }

    /// What the segment of `transaction` began under, as it recorded when it began (`T-020-54`).
    pub fn began_of(&self, transaction: &Id) -> Option<Began> {
        self.flights
            .values()
            .find(|f| &f.transaction == transaction)
            .map(|f| f.began.clone())
    }

    /// What a statement about `order` by `maker`, made after its segments, is read by (`T-020-54`, `T-020-67`): the versions
    /// `maker`'s own latest segment of the order began under, else the latest segment's of the order, so a provider whose
    /// segment began after a cutover has no old-version statement taken past it (`THR-64`). `None` where Core holds
    /// no segment of the order: the catalogue's current table reads it.
    pub fn began_of_maker(&self, order: &Id, maker: Option<&Id>) -> Option<Began> {
        began_for(
            self.flights
                .iter()
                .filter(|((o, _), _)| o == order.as_str())
                .map(|(_, f)| (&f.provider, &f.began)),
            maker,
        )
    }

    fn flight(&self, at: &(String, String)) -> Result<&InFlight, SegmentsError> {
        self.flights
            .get(at)
            .ok_or(SegmentsError::Plan("the segment is in flight"))
    }

    fn flight_mut(&mut self, at: &(String, String)) -> Result<&mut InFlight, SegmentsError> {
        self.flights
            .get_mut(at)
            .ok_or(SegmentsError::Plan("the segment is in flight"))
    }

    /// Marks a segment's outcome final.
    fn finish(
        &mut self,
        at: &(String, String),
        outcome: &SegmentOutcome,
    ) -> Result<(), SegmentsError> {
        self.flight_mut(at)?.outcome = Some(outcome.clone());
        Ok(())
    }

    /// Appends the segment's step `name`, built already, unless its receipt is held.
    fn step(
        &mut self,
        log: &mut dyn Log,
        at: &(String, String),
        name: &'static str,
    ) -> Result<Receipt, SegmentsError> {
        let step = self
            .flight_mut(at)?
            .steps
            .get_mut(name)
            .ok_or(SegmentsError::Plan("a step is built before it is appended"))?;
        if let Some(receipt) = &step.receipt {
            return Ok(receipt.clone());
        }
        let receipt = journal::append_general(log, &step.entry)?;
        step.receipt = Some(receipt.clone());
        Ok(receipt)
    }

    /// Builds the segment's step `name` once, with `build`, and appends it. True with the receipt where this call
    /// is the one that got it.
    fn built_step(
        &mut self,
        log: &mut dyn Log,
        at: &(String, String),
        name: &'static str,
        build: impl FnOnce() -> Result<Entry, SegmentsError>,
    ) -> Result<(Receipt, bool), SegmentsError> {
        let flight = self.flight_mut(at)?;
        if let Some(Step {
            receipt: Some(receipt),
            ..
        }) = flight.steps.get(name)
        {
            return Ok((receipt.clone(), false));
        }
        if !flight.steps.contains_key(name) {
            let entry = build()?;
            entry.check().map_err(AppendFailure::Refused)?;
            let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
            flight.steps.insert(
                name,
                Step {
                    entry,
                    receipt: None,
                },
            );
        }
        Ok((self.step(log, at, name)?, true))
    }

    /// The receipt of the record the log held when Core reopened that is `one`'s, signed afresh: the same order and node,
    /// the same maker and the same things said (`T-020-58`, the review's L-d).
    fn held_record(&self, one: &ToKeep) -> Option<Receipt> {
        let record: Statement<rutent_contracts::provider_role::InnerSegments> =
            serde_json::from_slice(&one.bytes).ok()?;
        let (order, node) = (one.about.order.as_ref()?, one.about.node.as_ref()?);
        self.records_held
            .iter()
            .find(|held| {
                held.order == order.as_str()
                    && held.node == node.as_str()
                    && held.maker == record.maker
                    && held.body == record.statement
            })
            .map(|held| held.receipt.clone())
    }

    /// Keeps and appends the statements the segment's grading asks for, each once under its key, and answers each
    /// with its receipt. Asked of the grading only the first time; a retry appends what is not appended yet.
    fn keep_asked(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
        settled: &ToGrade<'_>,
    ) -> Result<Vec<Kept>, SegmentsError> {
        // Asked every time the segment is graded, until it settles: a statement the grading couldn't read at one try
        // (a book empty then) is asked for again at the next, and one kept already is kept once. Only steps are cached;
        // an empty answer caches nothing, so the grading is never left holding "asked" for what it didn't have.
        // The records the grading reads are asked for first, each decided and taken as an effect (`REQ-ORD-41`,
        // `T-020-58`), so what it reads is what the providers state now.
        self.read_records(parts, live, settled);
        let asked = parts.grading.statements(settled);
        for one in asked {
            if self
                .flight(at)?
                .kept
                .iter()
                .flatten()
                .any(|(key, _)| *key == one.key)
            {
                continue;
            }
            let held = self.held_record(&one);
            let received_at = now(parts.clock)?;
            let entry = journal::stated_entry(
                parts.evidence,
                &received_at,
                &one.bytes,
                maker(parts.catalogue, &one.bytes),
                live.core,
                Some(one.about),
            )
            .map_err(|e| match e {
                Unappended::Append(failure) => SegmentsError::Append(failure),
                Unappended::Unrecordable => {
                    SegmentsError::Plan("a statement to keep is an envelope")
                }
            })?;
            entry.check().map_err(AppendFailure::Refused)?;
            let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
            // A record the log holds already, saying the same, is cited at the receipt it has: never kept twice.
            self.flight_mut(at)?
                .kept
                .get_or_insert_with(Vec::new)
                .push((
                    one.key,
                    Step {
                        entry,
                        receipt: held,
                    },
                ));
        }
        if let Some(steps) = self.flight_mut(at)?.kept.as_mut() {
            for (_, step) in steps {
                if step.receipt.is_none() {
                    step.receipt = Some(journal::append_general(parts.log, &step.entry)?);
                }
            }
        }
        self.kept_receipts(at)
    }

    /// The receipts of the statements the grading asked to have kept, once appended.
    fn kept_receipts(&self, at: &(String, String)) -> Result<Vec<Kept>, SegmentsError> {
        Ok(self
            .flight(at)?
            .kept
            .iter()
            .flatten()
            .filter_map(|(key, step)| {
                Some(Kept {
                    key: key.clone(),
                    receipt: step.receipt.clone()?,
                })
            })
            .collect())
    }

    /// Appends the entries the segment's grading settled it on, each once, and answers the evidence its
    /// `segment_settled` cites.
    fn append_graded(
        &mut self,
        log: &mut dyn Log,
        at: &(String, String),
    ) -> Result<Id, SegmentsError> {
        let (cites, steps) = self
            .flight_mut(at)?
            .graded
            .as_mut()
            .ok_or(SegmentsError::Plan("a segment is graded before it settles"))?;
        append_all(log, steps)?;
        Ok(cites.clone())
    }

    /// The receipts of the entries the segment's grading answered, in the order it answered them: all of them, once
    /// they are appended.
    fn graded_receipts(&self, at: &(String, String)) -> Result<Vec<Receipt>, SegmentsError> {
        let (_, steps) = self
            .flight(at)?
            .graded
            .as_ref()
            .ok_or(SegmentsError::Plan("a segment is graded before it settles"))?;
        steps
            .iter()
            .map(|s| {
                s.receipt
                    .clone()
                    .ok_or(SegmentsError::Plan("what a grading answered is appended"))
            })
            .collect()
    }

    /// Appends the segment's fee records, each once.
    fn append_fees(
        &mut self,
        log: &mut dyn Log,
        at: &(String, String),
    ) -> Result<(), SegmentsError> {
        if let Some(steps) = self.flight_mut(at)?.fees.as_mut() {
            append_all(log, steps)?;
        }
        Ok(())
    }

    /// The result's stated entry, its bytes kept once.
    fn stated(
        &mut self,
        parts: &mut Parts<'_>,
        at: &(String, String),
        bytes: &[u8],
        presented_by: &Actor,
    ) -> Result<Receipt, Unappended> {
        let flight = self.flights.get_mut(at).ok_or(Unappended::Unrecordable)?;
        if !flight.steps.contains_key("stated") {
            let about = About {
                order: Some(id_of(&at.0).map_err(|_| Unappended::Unrecordable)?),
                segment: Some(id_of(&at.1).map_err(|_| Unappended::Unrecordable)?),
                transaction: Some(flight.transaction.clone()),
                node: None,
            };
            let received_at = now(parts.clock).map_err(Unappended::Append)?;
            let entry = journal::stated_entry(
                parts.evidence,
                &received_at,
                bytes,
                maker(parts.catalogue, bytes),
                presented_by,
                Some(about),
            )?;
            entry
                .check()
                .map_err(|v| Unappended::Append(AppendFailure::Refused(v)))?;
            let entry = GeneralEntry::try_from(entry)
                .map_err(|v| Unappended::Append(AppendFailure::Refused(v)))?;
            flight.steps.insert(
                "stated",
                Step {
                    entry,
                    receipt: None,
                },
            );
        }
        self.step(parts.log, at, "stated").map_err(|e| match e {
            SegmentsError::Append(failure) => Unappended::Append(failure),
            _ => Unappended::Unrecordable,
        })
    }

    /// A fresh transaction: never one the rounds asked under, nor one a segment ran under.
    fn fresh_transaction(&mut self, parts: &mut Parts<'_>) -> Result<Id, SegmentsError> {
        self.claim_transaction(parts.fresh, parts.issued)
    }

    /// A fresh transaction, claimed: never one the rounds asked under, nor one a segment or a stuck resolution ran
    /// under, so a stuck resolution's is its own (`stuck-resolution-transaction-is-its-own`, `T-020-11`). One pool serves
    /// a move, a reversal and every other question: a transaction claimed for one is never drawn for another.
    pub(crate) fn claim_transaction(
        &mut self,
        fresh: &mut dyn Fresh,
        issued: &Issued,
    ) -> Result<Id, SegmentsError> {
        for _ in 0..DRAWS {
            let id = fresh.id();
            if !issued.contains(id.as_str())
                && Identifier::new(id.as_str()).is_some()
                && self.transactions.insert(id.as_str().to_owned())
            {
                return Ok(id);
            }
        }
        Err(SegmentsError::NoFreshTransaction)
    }

    /// How many segments hold a transaction kept for their move's next try: what a test reads to show the keeping ends
    /// with the effect. Never part of a build of the assembly.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn kept_move_transactions(&self) -> usize {
        self.kept_moves.len()
    }

    /// [`Segments::claim_transaction`], for the tests of this crate that draw one by hand to show one pool serves a move and
    /// a reversal. Never part of a build of the assembly (`test-support` is enabled by tests alone).
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn claim_transaction_for_test(
        &mut self,
        fresh: &mut dyn Fresh,
        issued: &Issued,
    ) -> Result<Id, SegmentsError> {
        self.claim_transaction(fresh, issued)
    }

    /// Keeps one drain whole, to append; an empty one is nothing to keep.
    fn keep_drain(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &Timestamp,
        raw: drain::Raw,
    ) -> Option<Id> {
        self.keep_drain_by(parts.fresh, live.core, at, raw)
    }

    /// [`Segments::keep_drain`], by `core` with an id of `fresh`.
    fn keep_drain_by(
        &mut self,
        fresh: &mut dyn Fresh,
        core: &Actor,
        at: &Timestamp,
        raw: drain::Raw,
    ) -> Option<Id> {
        if raw.is_empty() {
            return None;
        }
        let id = fresh.id();
        self.undelivered.push(Drain {
            id: id.clone(),
            at: at.clone(),
            who: core.clone(),
            raw,
            appended: 0,
            unanswered: Vec::new(),
        });
        Some(id)
    }

    /// Appends the drains kept. Another segment's drain that fails holds nothing up here, and the log not taking one
    /// now holds nothing up either: they wait, kept. One of this segment's own that the contract can't carry, or the
    /// log refuses, is answered as the error it is.
    fn deliver(&mut self, log: &mut dyn Log, at: &(String, String)) -> Result<(), SegmentsError> {
        let own = self.flight(at)?.drains.clone();
        for (id, failure) in self.flush_all(log) {
            let unavailable = matches!(failure, SegmentsError::Append(AppendFailure::Unavailable));
            if own.contains(&id) && !unavailable {
                return Err(failure);
            }
        }
        Ok(())
    }

    /// Ends a segment on the platform, once, keeps its record to hand over, hands it over, and ends its calls.
    fn end(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
    ) -> Result<(), SegmentsError> {
        self.end_by(
            parts.modules,
            parts.log,
            parts.clock,
            parts.fresh,
            live.core,
            at,
        )
    }

    /// [`Segments::end`] by what ending needs alone, `core` handing the record over.
    fn end_by(
        &mut self,
        modules: &mut dyn Modules,
        log: &mut dyn Log,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        core: &Actor,
        at: &(String, String),
    ) -> Result<(), SegmentsError> {
        let flight = self.flight(at)?;
        if !flight.ended {
            let transaction = Identifier::new(flight.transaction.as_str())
                .ok_or(SegmentsError::Plan("a transaction is an identifier"))?;
            let record = modules.end_segment(&transaction);
            modules.end_calls(&transaction);
            self.flight_mut(at)?.ended = true;
            if let Some(record) = record {
                let drained_at = now(clock)?;
                let kept = self.keep_drain_by(fresh, core, &drained_at, drain::Raw::Record(record));
                self.flight_mut(at)?.record = kept;
            }
        }
        // Its record reaches the log before its result: the result waits for it, and for nothing else.
        let record = self.flight(at)?.record.clone();
        let failed = self.flush_all(log);
        match failed
            .into_iter()
            .find(|(id, _)| Some(id) == record.as_ref())
        {
            Some((_, failure)) => Err(failure),
            None => Ok(()),
        }
    }

    /// The effect's one `result` entry.
    fn result(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
        outcome: Outcome,
    ) -> Result<Receipt, SegmentsError> {
        self.result_by(parts.log, parts.clock, live.core, at, outcome)
    }

    /// The effect's `result` entry, written by `core`: its one result, or, after an `unanswered` one, its final one.
    fn result_by(
        &mut self,
        log: &mut dyn Log,
        clock: &dyn Clock,
        core: &Actor,
        at: &(String, String),
        outcome: Outcome,
    ) -> Result<Receipt, SegmentsError> {
        let effect = self
            .flight(at)?
            .effect
            .as_ref()
            .map(|e| e.receipt.clone())
            .ok_or(SegmentsError::Plan("a result follows its effect"))?;
        let when = now(clock)?;
        // The step is the outcome's own: an entry built for one outcome is never appended for another.
        let step = match outcome {
            Outcome::Done {} => "result: done",
            Outcome::Failed {} => "result: failed",
            Outcome::Unanswered {} => "result: unanswered",
            _ => {
                return Err(SegmentsError::Plan(
                    "an effect's result is done, failed or unanswered",
                ));
            }
        };
        let (receipt, _) = self.built_step(log, at, step, || {
            Ok(journal::verified(
                core,
                What::Result { effect },
                &when,
                outcome,
            ))
        })?;
        Ok(receipt)
    }

    /// The segment's declared and actual settlement times (`REQ-QTE-3`).
    fn settlement(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
        declared: u64,
    ) -> Result<Receipt, SegmentsError> {
        let flight = self.flight(at)?;
        let started = flight
            .started
            .ok_or(SegmentsError::Plan("a settled segment started"))?;
        let provider = flight.provider.clone();
        let segment = id_of(&at.1)?;
        let ended = parts.clock.now();
        let when = now(parts.clock)?;
        let actual = ended.ceil().0.saturating_sub(started.floor().0);
        let seconds = |s: u64| {
            SafeInteger::try_from(s)
                .map_err(|_| SegmentsError::Plan("a settlement time is a safe integer"))
        };
        let (declared, actual) = (seconds(declared)?, seconds(actual)?);
        let (receipt, _) = self.built_step(parts.log, at, "settlement", || {
            Ok(journal::verified(
                live.core,
                What::Settlement {
                    order: live.order.clone(),
                    segment,
                    provider,
                    declared_seconds: declared,
                    actual_seconds: actual,
                },
                &when,
                Outcome::Observed {},
            ))
        })?;
        Ok(receipt)
    }

    /// Appends one state-machine input about the part, or one of its segments, as the segment's step `name`, and
    /// moves the order Core follows, once.
    fn input(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        at: &(String, String),
        name: &'static str,
        segment: Option<&Id>,
        observed: Observed,
    ) -> Result<Receipt, SegmentsError> {
        self.input_by(
            parts.log,
            parts.clock,
            parts.fresh,
            (live.core, live.order, live.part),
            at,
            name,
            segment,
            observed,
        )
    }

    /// [`Segments::input`], written by `core` about `order`'s `part`.
    #[allow(clippy::too_many_arguments)]
    fn input_by(
        &mut self,
        log: &mut dyn Log,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        (core, order, part): (&Actor, &Id, &Id),
        at: &(String, String),
        name: &'static str,
        segment: Option<&Id>,
        observed: Observed,
    ) -> Result<Receipt, SegmentsError> {
        let reading = clock.now();
        let when = reading
            .timestamp()
            .ok_or(AppendFailure::Refused(journal::NO_TIME))?;
        let record_id = fresh.id();
        let mut built = None;
        let (receipt, now_appended) = self.built_step(log, at, name, || {
            let state_id = |text: &str| stm::Id::new(text).ok_or(SegmentsError::Plan("an id"));
            let standing = match observed {
                Observed::ProviderBound {} => Standing::Verified,
                _ => Standing::Stated,
            };
            let input = RecordedInput {
                record_id: stm::RecordId::new(record_id.as_str())
                    .ok_or(SegmentsError::Plan("a record id"))?,
                recorded_at: stm::Timestamp::new(when.as_str())
                    .ok_or(AppendFailure::Refused(journal::NO_TIME))?,
                time_source: state_id("core_clock")?,
                source: Source {
                    kind: SourceKind::Orchestrator,
                    id: state_id(core.acts.as_str())?,
                },
                standing,
                subject: Subject {
                    order: state_id(order.as_str())?,
                    part: Some(state_id(part.as_str())?),
                    segment: segment.map(|s| state_id(s.as_str())).transpose()?,
                },
                observed,
            };
            built = Some(input.clone());
            Ok(journal::verified(
                core,
                What::Input { input },
                &when,
                Outcome::Observed {},
            ))
        })?;
        if now_appended {
            let input = match built {
                Some(input) => input,
                None => match self.flight(at)?.steps[name].entry.entry() {
                    Entry::Verified(VerifiedEntry {
                        what: What::Input { input },
                        ..
                    }) => input.clone(),
                    _ => return Ok(receipt),
                },
            };
            if let Some(tracked) = self.orders.get_mut(order.as_str()) {
                let next = Stm::transition(&tracked.order, &input);
                let moved = next.state != tracked.order.state
                    || next
                        .parts
                        .iter()
                        .zip(&tracked.order.parts)
                        .any(|(a, b)| a.state != b.state);
                tracked.order = next;
                if moved {
                    tracked.since = reading;
                }
            }
        }
        Ok(receipt)
    }
}

/// The effect its entry recorded, on the permit it rests on, at its entry's receipt.
fn effect_of(action: Action, decision: Permit, receipt: Receipt) -> Effect {
    Effect {
        action,
        decision,
        receipt,
    }
}

/// Puts in force the staged release `effect` permits, by `by`, the permitting decision's caller.
pub(crate) fn carry_promotion(
    modules: &mut dyn Modules,
    effect: &Effect,
    by: &Id,
    clock: &dyn Clock,
) -> Result<String, PromoteRefused> {
    let Action::ChangeCatalogue { provider, .. } = &effect.action else {
        return Err(PromoteRefused::NothingStaged);
    };
    modules
        .promote(effect, provider, by, clock.now().floor())
        .map_err(PromoteRefused::Lifecycle)
}

/// The route's operation as it is held in flight: at the amount the segment moves, and, where it changes asset, what
/// it gives out at that amount, by the route's own rate, rounded up so the hold never counts less.
fn held_at(
    operation: &rutent_contracts::router_api::Operation,
    moved: &ProviderOperation,
) -> Option<rutent_contracts::router_api::Operation> {
    let amount = match moved {
        ProviderOperation::Withdrawal(o) => &o.amount,
        ProviderOperation::Deposit(o) => &o.amount,
        ProviderOperation::Transfer(o) => &o.amount,
        ProviderOperation::Conversion(o) => &o.amount,
        _ => return None,
    };
    let mut held = operation.clone();
    held.amount_in = PositiveAmount::new(Amount::new(amount.clone())?)?;
    if operation.to.asset != operation.from.asset {
        let whole = |a: &str| a.parse::<u128>().ok();
        let quoted_in = whole(operation.amount_in.amount().as_str())?;
        let quoted_out = whole(operation.amount_out.as_str())?;
        let out = quoted_out
            .checked_mul(whole(amount)?)?
            .checked_add(quoted_in - 1)?
            .checked_div(quoted_in)?;
        held.amount_out = Amount::new(out.to_string())?;
    } else {
        held.amount_out = Amount::new(amount.clone())?;
    }
    Some(held)
}

/// The maker a result's bytes claim, as its stated entry names it: its provider, for its publisher.
pub(crate) fn maker(catalogue: &Catalogue, bytes: &[u8]) -> Actor {
    let acts = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v["maker"].as_str().and_then(Id::new))
        .unwrap_or_else(|| Id::new("unknown").expect("an id"));
    let party = match catalogue.publishers().publisher(acts.as_str()) {
        Some(Publisher::Operator) => Id::new("operator"),
        Some(Publisher::Party(publisher)) => Id::new(publisher),
        None => None,
    }
    .unwrap_or_else(|| acts.clone());
    Actor {
        party,
        acts,
        role: Role::Provider,
        kind: ActorKind::Component,
    }
}

fn id_of(text: &str) -> Result<Id, SegmentsError> {
    Id::new(text).ok_or(SegmentsError::Plan("an id"))
}

/// A receipt as a key: its log, its place and its digest.
fn key(receipt: &Receipt) -> String {
    serde_json::to_string(receipt).unwrap_or_default()
}

/// Core's clock, as a timestamp.
/// An entry checked and kept as a step, to append until the log gives its receipt.
fn kept_step(entry: Entry) -> Result<Step, SegmentsError> {
    entry.check().map_err(AppendFailure::Refused)?;
    let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
    Ok(Step {
        entry,
        receipt: None,
    })
}

/// Appends each step not yet appended, in order.
fn append_all(log: &mut dyn Log, steps: &mut [Step]) -> Result<(), SegmentsError> {
    for step in steps {
        if step.receipt.is_none() {
            step.receipt = Some(journal::append_general(log, &step.entry)?);
        }
    }
    Ok(())
}

/// Whether a segment whose outcome is `outcome` still holds the nodes it names against an unlist: every outcome but the
/// final ones (`Settled`, `NotPermitted`, `NotHandedOver`, `WithdrawalCancelled`) does, and a `Failed` or `Refused` one
/// holds them while its reversal is owed (until it completes), and never for a deposit, whose reversal never applies, so a
/// failed deposit's nodes aren't held for ever once its order ends (#346's review, L1). A function of its own, so the arm
/// is tested alone: no history of a whole order shows it apart from the route rule (`T-020-67`).
fn holds_its_nodes(
    outcome: Option<&SegmentOutcome>,
    kind: rutent_contracts::router_api::OperationKind,
    state: stm::SegmentState,
) -> bool {
    match outcome {
        Some(
            SegmentOutcome::Settled { .. }
            | SegmentOutcome::NotPermitted(_)
            | SegmentOutcome::NotHandedOver(_)
            | SegmentOutcome::WithdrawalCancelled,
        ) => false,
        Some(SegmentOutcome::Failed | SegmentOutcome::Refused(_)) => {
            kind != rutent_contracts::router_api::OperationKind::Deposit
                && state != stm::SegmentState::ReversalComplete
        }
        _ => true,
    }
}

#[cfg(test)]
mod holds_its_nodes_tests {
    use super::*;
    use rutent_contracts::router_api::OperationKind;
    use stm::SegmentState;

    /// A failed or refused segment holds its nodes while its reversal is owed, and not once it completes, nor ever for a
    /// deposit; a segment still waiting holds them, and a final one doesn't (`REQ-CAT-22`, `T-020-67`: the owed-reversal
    /// arm of `touches_node` alone, which no scenario shows apart from the route rule).
    // verifies: REQ-CAT-22
    #[test]
    fn failed_segment_holds_its_nodes_only_while_its_reversal_is_owed() {
        let owed = SegmentState::FailedReversalOwed;
        let failed = SegmentOutcome::Failed;
        assert!(holds_its_nodes(Some(&failed), OperationKind::Route, owed));
        assert!(
            !holds_its_nodes(
                Some(&failed),
                OperationKind::Route,
                SegmentState::ReversalComplete
            ),
            "released once its reversal completes"
        );
        assert!(
            !holds_its_nodes(Some(&failed), OperationKind::Deposit, owed),
            "a deposit owes no reversal"
        );
        assert!(
            holds_its_nodes(None, OperationKind::Route, owed),
            "no result yet"
        );
        assert!(!holds_its_nodes(
            Some(&SegmentOutcome::WithdrawalCancelled),
            OperationKind::Withdrawal,
            owed
        ));
    }
}

/// The versions a statement by `maker` is read by, among an order's segments `(provider, began)`: its own latest, else the
/// latest of them all.
fn began_for<'a>(
    segments: impl Iterator<Item = (&'a Id, &'a Began)> + Clone,
    maker: Option<&Id>,
) -> Option<Began> {
    let latest = |own: bool| {
        segments
            .clone()
            .filter(|(provider, _)| !own || Some(*provider) == maker)
            .map(|(_, began)| began)
            .max_by_key(|b| b.at.0)
            .cloned()
    };
    latest(true).or_else(|| latest(false))
}

#[cfg(test)]
mod began_for_tests {
    use super::*;
    use rutent_contracts::provider_role::ProtocolVersions;
    use rutent_prov::catalogue::Instant;

    /// A statement about an order by a provider whose segment began after the cutover is read by the versions that segment
    /// began under, where the order's earliest segment began before it: the old version is void for it. A maker with no
    /// segment of the order is read by the latest segment's, and none held means the catalogue's table (`REQ-PRT-2`,
    /// `THR-64`).
    // verifies: REQ-PRT-2, THR-64
    #[test]
    fn statement_about_an_order_by_a_provider_whose_segment_began_after_the_cutover_is_void_under_the_old_version()
     {
        let (first, later) = (Id::new("early-co").unwrap(), Id::new("late-co").unwrap());
        let before = Began {
            at: Instant(100),
            versions: ProtocolVersions::only("2.0.0").with_older("1.0.0", "1970-01-01T00:10:00Z"),
        };
        let after = Began {
            at: Instant(900),
            versions: ProtocolVersions::only("2.0.0"),
        };
        let segments = [(&first, &before), (&later, &after)];
        let read = |maker: Option<&Id>| began_for(segments.iter().copied(), maker);
        assert_eq!(read(Some(&later)), Some(after.clone()));
        assert_eq!(read(Some(&first)), Some(before.clone()));
        // The old version, in force when the first began, is not for the later provider: voided as of 1970-01-01T00:15.
        let void = |began: &Began| {
            began
                .versions
                .in_force("1.0.0", "1970-01-01T00:15:00Z")
                .is_err()
        };
        assert!(void(&read(Some(&later)).unwrap()));
        let stranger = Id::new("other-co").unwrap();
        assert_eq!(
            read(Some(&stranger)),
            Some(after.clone()),
            "the latest of the order's"
        );
        assert_eq!(read(None), read(Some(&stranger)));
        assert_eq!(began_for(std::iter::empty(), Some(&first)), None);
    }
}

fn now(clock: &dyn Clock) -> Result<Timestamp, AppendFailure> {
    clock
        .now()
        .timestamp()
        .ok_or(AppendFailure::Refused(journal::NO_TIME))
}
