//! Reversals and ending.
//!
//! Declared by `T-020-01`; `T-020-12` owns it, and only its owning row edits it (`PLAN.md` §4.4).
//!
//! [`Reversals`] is Core's record of the reversals segments owe and how each ended, which the production assembly
//! keeps durably (`F-030`), as it does [`Segments`]. Every entry is built once and appended as built until the log
//! takes it, so a call that stopped carries on from where it stopped, asking no one twice and recording nothing
//! twice (`INV-8`); a receipt is taken only where it is its own entry's.
//!
//! - **Owed, fed to the catalogue's list** ([`Reversals::owe`], `REQ-CAT-7`, `F-012`'s notes). A segment that failed
//!   with its reversal owed, by the order Core follows (no deposit: a failed deposit leaves its value where it was),
//!   is owed by its provider, for what it took in and in its asset, as Core signed it ([`Segments::sent`]). The
//!   catalogue's list keeps it; silence, lost standing and expiry never discharge it, and only a completed reversal
//!   does ([`Reversals::confirm_reversal`]).
//! - **Closed by a resolution** ([`Reversals::closed_by`]). A stuck resolution that moved all of a part's value (an
//!   operator's hand-on delivering it, for example, to the order's destination or back to its origin) writes the part's
//!   `stuck_resolved`, and only then. That entry in the
//!   log is the closure, read nowhere else: no live state, no provider's word, no amount recomputed, the same way
//!   live ([`Reversals::follow`]) and after a restart ([`Reversals::reopened`]). A part with no `stuck_resolved`, as after
//!   a partial move, keeps its owed reversals. Once closed, Core owes, asks (a provider's status included) and confirms nothing for the part and writes
//!   no `reversal_completed`: a late ask or confirmation is refused, naming the order, the part and that entry
//!   ([`ReversalError::ClosedByResolution`]), and a late statement is kept as its maker's and says it completes nothing
//!   because the part was closed by its resolution ([`NotCounted::ClosedByResolution`]); the schedule's read of a tick names the entry ([`crate::schedule::ReversalRan::closure`]), and the core host writes it as a line of its journal (`rutent-core-host: reversal closed by resolution, unpaid`), once per run of the host: the line comes again after a restart of the host, and a repeat is not a new closure. The reversal stays unpaid: the
//!   catalogue's list still shows it owed. Changing this rule is a `core-internal` contract change, under review.
//! - **Complete only on another party's statement** ([`Reversals::confirm_reversal`], `REQ-ORD-3`, ADR-0008). Core asks the
//!   origin reserve, the provider of the part's withdrawal, whether the credit arrived: a `reversal_confirmation`
//!   question naming the reversed segment's transaction, the asset it left in and what it took in, under a fresh
//!   transaction, signed with the operator key and appended about the order and segment before it is sent, its answer
//!   appended under that transaction. The answer counts as `judge`'s docs say: not the failed provider's own word,
//!   nor its publisher's, unless the failed provider is the reserve itself, whose own statement then counts, labelled
//!   its word; in full and in its asset. What counts is an `evidence` entry saying whose it is, and then the
//!   `reversal_completed` input citing it. Once the log took it, the order Core follows takes it, the segment's hold
//!   is released, the owed reversal discharged, and the part's value is evidenced at the segment's start again, so it
//!   can be recalculated (`T-020-10`). An answer that doesn't count is kept and completes nothing, and the next call
//!   asks again.
//! - **At a later inner node** ([`Reversals::confirm_reversal`], `REQ-ORD-3`, `DEC-24`, `T-020-27`). A segment starting at an
//!   inner node after the first is confirmed by the provider that delivered the value there, where it isn't the one
//!   that failed and the node has a holding account, the reserve at the node `reversal-rests-on-its-evidence` reads; the confirmation counts as its word, graded signed by its maker. Inside
//!   a private node the failed provider's own publisher holds, the publisher's word through [`Reversals::ask`] counts
//!   as before, labelled. With no such party nothing is asked or recorded and the reversal stays owed and held,
//!   failing closed (`NoReserveAtNode`).
//! - **On a route handed on** ([`Reversals::confirm_reversal`], `REQ-ORD-43`, `REQ-ORD-16`, `T-020-57`). A linked order's route
//!   has no withdrawal: it starts from the holding account of the node the value was handed on at, which counts as its
//!   origin reserve. Its first move's reversal is confirmed by that account: the `holder` of the order's
//!   `holding_withdrawal` in the log, the one party the log takes as the reserve there, whatever module the node is
//!   registered with since. A module the operator publishes advertises nothing, so its statements are attributed by
//!   the key its accepted release names in the log; one with no release in force isn't asked
//!   (`HolderNotInForce`). The value is back at the held node for the linked order, and what the confirmation says
//!   came back is landed there again (`Segments::note_reversed`). With no holding record at the node, nothing is
//!   asked, and the reversal stays owed (`NoOriginReserve`).
//! - **A late status** ([`Reversals::ask_status`], `REQ-ORD-1`, `T-020-27`). Policy decides `ask_status`; Core records
//!   the effect under a fresh transaction before the platform is asked where the segment's provider says it stands,
//!   and keeps the answer as that provider's statement ([`Reversals::later`]). It moves nothing.
//! - **Kept as it arrives** ([`Reversals::report`], `REQ-ORD-30`). A statement about a reversal or about an undone
//!   starting segment that answers no question of Core's (the failed provider's own, a piece of an undone start) is
//!   kept and appended as its maker's, about the order and segment, each once, and says why it completes nothing. The
//!   log verifies only an answer under the transaction Core asked it under, so nothing completes on one.
//! - **Asked of the failed provider** ([`Reversals::ask`], `REQ-ORD-3`, `REQ-ORD-11`). Policy decides `ask_reversal`;
//!   on its permit Core records the effect and carries out provider-role's `reversal` under a fresh transaction. The
//!   answer is the failed provider's own word, which completes nothing, except inside a private node its own
//!   publisher holds and the log binds as that publisher's ([`Reversals::follow`]): there it is the publisher's word,
//!   recorded with the `evidence`'s `publisher` label, graded a statement (`REQ-ORD-3`'s third sentence).
//! - **Who carries it** ([`Reversals::show_fault`], [`Reversals::accept_fault`], [`Reversals::dispute`],
//!   `REQ-ORD-11`). The failed provider carries it unless it shows the fault was the customer's or the operator's: its
//!   failed result naming the fault (provider-role's `Failure.fault`), kept as its result statement, and the party it
//!   names accepting it by its act: the customer's permitted decision of policy's `accept_fault` in its open session (it
//!   signs nothing the log can attribute, so Core cites the decision, which the log holds whole), or the operator's
//!   `accept_fault` command, which rests on policy's permitted decision of that login's `accept_fault` under a permission
//!   of its own (`T-020-68`). The `reversal_carrier` records it, resting on both. A dispute over it, by the party it
//!   names, is policy's `dispute_fault`, which [`Reversals::dispute`] asks itself, and on its permit declares the part
//!   stuck through the stuck orders' `declare_dispute`, visible in this crate alone, so it is resolved in the stuck
//!   order's two steps; the log refuses a dispute's declaration no permitted decision is behind
//!   (`dispute-rests-on-a-permitted-dispute`).
//! - **Ending** ([`Reversals::end`], `REQ-ORD-12`). Policy's `end_order`, which [`Reversals::end`] asks itself before
//!   anything of the order, the log refusing an `end_requested` no permitted decision is behind
//!   (`end-requested-rests-on-a-permitted-end`, `T-020-68`). An order ends without completing only until its first segment
//!   settles, and never while a segment of a part that would end moves value: the `end_requested` input, once the
//!   state machine takes it. After that, a part ends only when its start is proven undone ([`Reversals::confirm_reversal`] on
//!   the part's withdrawal): the origin reserve's own word, labelled so, and the part, and so the order, is marked
//!   failed (`REQ-STM-6`). A part still open is undone only once none of its value is in motion: no later segment
//!   handed over without a final outcome, nor failed owing its reversal (`part-waits-for-value-in-motion`). The loss
//!   of an undone start is the origin reserve's.
//! - **After the end** ([`Reversals::returned`], [`Reversals::late_approval`], `REQ-ORD-31`, `REQ-ORD-25`). A
//!   complete order's destination reporting the payment returned, and an origin approval arriving after its order
//!   ended, are each kept as their maker's statement and recorded as `afterwards`, moving nothing: the order stays
//!   as it ended, and nothing starts. They are what [`Reversals::seen`] shows its reader, on a read policy allows,
//!   and what `F-023` notifies.
//! - **A late report** ([`Reversals::later`], `REQ-STM-6`, `AC-5`). A provider's result about a segment Core handed
//!   over, arriving after the segment's answer was taken, is kept and appended as its maker's statement about the
//!   segment and its transaction, and moves nothing: the segments took the segment's one answer, and a stuck part's
//!   value moves only on its resolution, which may cite it.
//!
//! **Residuals.** The log never checks that the node a publisher's word is about is the one its provider's publisher
//! holds: Core does, from the catalogue's holding accounts. A reserve's signed confirmation of its own publisher's
//! provider's reversal can't carry the label the log takes only on a statement, so it completes nothing. Each is named
//! in `F-020`'s notes.

mod asks;
pub mod command;
mod journal;
mod judge;

use std::borrow::Cow;
use std::collections::BTreeMap;

use rutent_contracts::core_internal::calls::{AppendFailure, Decisions, Evidence, Reads};
use rutent_contracts::core_internal::{
    About, Action, Actor, Afterwards, Answer, Carrier as Carries, DecisionRequest, Effect, Entry,
    OperatorCommand, Outcome, Permit, PublicMovement, ReadCheck, ReadOutcome, Receipt, Role, What,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::Tracking;
use rutent_contracts::provider_role::{
    ADVERTISEMENT_SHAPE, ConversionOutcome, EvidenceGrade, OPERATION_SHAPE,
    Operation as ProviderOperation, RESULT_SHAPE, ReserveMovementOutcome, ResultBody,
    Reversal as ReversalOperation, ReversalConfirmationRequest, ReversalOutcome, Signature,
    SignatureScheme, Statement, TransferOutcome, signing_input,
};
use rutent_contracts::router_api::{Id, PolicyBounds};
use rutent_contracts::state_machine::{
    self as stm, Observed, OperationKind, OrderState, RecordedInput, SegmentState, Source,
    SourceKind, Standing, StateMachine, Subject,
};
use rutent_prov::catalogue::{Catalogue, HoldingSource, Observation, OwedError};
use rutent_stm::Stm;

use crate::intake::Actors;
use crate::rounds::{Fresh, Issued, OperatorKey, Providers};
use crate::segments::{Segments, StatusError};
use crate::snapshot::{Clock, Exposures, OrchestrationLog};
use crate::stuck::{self, Stuck, StuckError};

pub use asks::{CarriedReversal, DEFAULT_REVERSAL_RETRY_SECONDS, MAX_REVERSAL_TRIES, ReversalStep};
use journal::Step;
pub use judge::NotCounted;
use judge::{Reversed, Whose};

/// What the reversals reach. The assembly builds it; Core's clock, segments and exposures are those the rest of Core
/// uses, and the catalogue the one whose list of owed reversals it feeds.
pub struct Parts<'a> {
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// The catalogue: statements are attributed by its keys and publishers, and it keeps the reversals owed.
    pub catalogue: &'a mut Catalogue,
    /// Orchestration's handle on the log.
    pub log: &'a mut dyn OrchestrationLog,
    /// The evidence store.
    pub evidence: &'a mut dyn Evidence,
    /// Fresh identifiers: records, evidence and questions' transactions.
    pub fresh: &'a mut dyn Fresh,
    /// The transactions the routing rounds asked under: no question's is one of them.
    pub issued: &'a Issued,
    /// The segments Core handed over, and the orders it follows.
    pub segments: &'a mut Segments,
    /// Core's record of value in flight: a completed reversal releases its segment's hold.
    pub exposures: &'a mut Exposures,
    /// Core, which writes its own entries.
    pub core: &'a Actor,
    /// The operator, in whose name Core signs its questions: its party is the one a module the operator publishes
    /// states for.
    pub operator: &'a Actor,
}

/// A segment of a part of an order.
#[derive(Debug, Clone, Copy)]
pub struct At<'a> {
    /// The order.
    pub order: &'a Id,
    /// The part.
    pub part: &'a Id,
    /// The segment.
    pub segment: &'a Id,
}

/// What Core asks with: the order's bounds, whose deployment and protocol version a question is made for, the
/// operator key that signs it, and the providers' modules it is sent to.
pub struct Asking<'a> {
    /// The bounds of the order's chosen record.
    pub bounds: &'a PolicyBounds,
    /// The operator key.
    pub key: &'a mut dyn OperatorKey,
    /// The providers' modules.
    pub providers: &'a mut dyn Providers,
    /// The public records, as Core's adapter for each listed network's reader reads them in this pass: a reversal
    /// back into a held public node is confirmed on the movement its network records into the holding account
    /// (`T-020-60` (6)). Core's own pass ([`crate::closing::Public::of`]), never a `PublicRecords` of the deployment's.
    pub records: &'a crate::closing::Public<'a>,
    /// Core's record of the movements segments' evidence relies on: a movement back another segment took confirms no
    /// reversal (the review of round 1, L3).
    pub closing: &'a crate::closing::Closing,
}

/// What a reversal Core asks of a failed provider moves through: policy, which decides it, and the platform, which
/// carries it out.
pub struct Moving<'a> {
    /// Policy's one decision call.
    pub decisions: &'a mut dyn rutent_contracts::core_internal::calls::Decisions,
    /// The module platform.
    pub modules: &'a mut dyn crate::segments::Modules,
}

/// A failed provider asked to reverse its segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The receipt of the `ask_reversal` effect.
    pub effect: Receipt,
    /// The reversal's operation, as Core signed it.
    pub operation: Statement<ProviderOperation>,
    /// The receipt of the provider's answer's stated entry, where it answered.
    pub answer: Option<Receipt>,
    /// The reversal, where the answer completed it.
    pub completed: Option<Completed>,
    /// Why the answer completed nothing, where it didn't.
    pub why: Option<NotCounted>,
}

/// A provider asked where a segment stands, late (`REQ-ORD-1`, `T-020-27`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusAsked {
    /// The receipt of the `ask_status` effect.
    pub effect: Receipt,
    /// The fresh transaction Core asked under: never the segment's own, one the rounds asked under, or another's.
    pub transaction: Id,
    /// The receipt of the provider's answer's stated entry, where it answered and the answer could be kept: the
    /// provider's statement, which moves nothing.
    pub answer: Option<Receipt>,
}

/// Whose fault a failed provider shows a failure was (`REQ-ORD-11`): provider-role's, read from its failed result.
pub use rutent_contracts::provider_role::Fault;

/// The act of the party at fault accepting a provider's showing (`reversal-carrier-rests-on-its-acceptance`).
#[derive(Debug, Clone, Copy)]
pub enum Accepting<'a> {
    /// The customer: policy's permitted decision of its `accept_fault` (`Action::AcceptFault`), asked in its open
    /// session. The customer signs nothing the log can attribute, so its act is the decision, which the log holds
    /// whole; the carrier cites it. Core finds the decision in its own history ([`Reversals::follow`]): the permitted
    /// decide of the customer's request for this order, segment and showing. The caller hands in no decision, so a
    /// copy it keeps, stale or made up, carries nothing and blocks nothing (`REQ-ORD-11`).
    Customer {
        /// The customer, in the customer's role: the decision's caller.
        by: &'a Actor,
    },
    /// The operator, by its `accept_fault` command, which Core records in its name.
    Operator {
        /// The operator, in the operator's role.
        by: &'a Actor,
    },
}
/// Who carries a reversal (`REQ-ORD-11`, `REQ-ORD-30`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Carrier {
    /// The failed provider: the default.
    Provider(Id),
    /// The customer, on the provider's showing, which the customer accepted.
    Customer,
    /// The operator, on the provider's showing, which the operator accepted.
    Operator,
    /// The origin reserve, which carries the loss of an undone start (`REQ-ORD-30`).
    OriginReserve(Id),
}

/// A reversal owed, as the catalogue's list keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owing {
    /// Its identifier in the catalogue's list.
    pub id: String,
    /// The provider that owes it.
    pub provider: Id,
    /// The transaction the reversed segment ran under.
    pub transaction: Id,
    /// The asset it is owed in: the one the segment took in.
    pub asset: String,
    /// What is owed: what the segment took in, in full.
    pub amount: String,
}

/// A transaction drawn for a reversal whose decision was refused, with the reversal it was drawn for: the provider that
/// owes it and the transaction it reverses. It is reused only for the same reversal, never across segments, orders or
/// another reversal under the same segment ([`Reversals::kept_for`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    /// The transaction drawn.
    transaction: Id,
    /// The provider that owed the reversal it was drawn for.
    provider: Id,
    /// The transaction the reversed segment ran under.
    reverses: Id,
}

/// A reversal completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completed {
    /// The evidence its `reversal_completed` cites.
    pub evidence: Id,
    /// Whose word it is.
    pub whose: Id,
    /// Its grade.
    pub grade: EvidenceGrade,
    /// Whose word it is labelled: the reserve's, or its publisher's inside the publisher's own private node.
    pub word: Word,
    /// The receipt of the statement it rests on.
    pub statement: Receipt,
    /// The receipt of the `reversal_completed` input.
    pub input: Receipt,
}

/// Whose word a completed reversal rests on (`REQ-ORD-3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// The origin reserve's own.
    Reserves,
    /// The publisher's, inside its own private node: the origin reserve and the failed provider are both of it.
    Publishers(Id),
}

/// How Core's question about a reversal came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// The reversal is complete.
    Completed(Completed),
    /// The answer completes nothing: kept, with why. The next call asks again.
    NotCompleted {
        /// The receipt of the answer's stated entry, where something came back.
        statement: Option<Receipt>,
        /// Why it completes nothing.
        why: NotCounted,
    },
}

/// A statement kept as it arrived, and why it completes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    /// The receipt of its stated entry.
    pub statement: Receipt,
    /// Why it completes nothing.
    pub why: NotCounted,
}

/// Something recorded after an order ended (`REQ-ORD-25`, `REQ-ORD-31`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Afterward {
    /// The order.
    pub order: Id,
    /// What came.
    pub event: Afterwards,
    /// Who reported it.
    pub maker: Id,
    /// The receipt of its stated entry.
    pub statement: Receipt,
    /// The receipt of the `afterwards` entry.
    pub receipt: Receipt,
}

/// Why a reversal or an ending wasn't recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReversalError {
    /// The part was closed by a stuck resolution that moved all its value: nothing is owed, asked or confirmed for it
    /// (`stuck_resolved`'s entry, in the log, is the closure).
    ClosedByResolution {
        /// The order.
        order: Id,
        /// The part.
        part: Id,
        /// The receipt of the part's `stuck_resolved` entry.
        entry: Receipt,
    },
    /// Core follows no such order, part or segment, or handed no such segment over.
    Unknown,
    /// The segment owes no reversal: it didn't fail with its reversal owed, or it is a deposit, or it isn't the
    /// complete part's settled withdrawal.
    NotOwed,
    /// The part has no withdrawal whose reserve is its origin reserve.
    NoOriginReserve,
    /// No party Core can ask confirms the reversal: the segment starts at an inner node after the first, and the node
    /// has no provider that delivered the value there other than the one that failed, or no holding account
    /// (`REQ-ORD-3`, `T-020-27`). Nothing is asked or recorded; the reversal stays owed and held.
    NoReserveAtNode,
    /// The holding account that started a route handed on, the `holder` of the order's `holding_withdrawal` in the
    /// log, is a module the operator publishes with no release in force in the log: none of its statements would be
    /// attributed, so it isn't asked, and the reversal stays owed (`T-020-57`).
    HolderNotInForce(Id),
    /// The state machine wouldn't take the input from the order as it stands: nothing is recorded.
    NotApplicable(stm::Outcome),
    /// A segment of a part that would end moves value: it is handed over with no final outcome.
    InMotion(Id),
    /// The order isn't complete.
    NotComplete,
    /// The order hasn't ended.
    NotEnded,
    /// The statement isn't the failed provider's.
    NotTheProvider,
    /// The statement isn't the destination reserve's.
    NotTheDestination,
    /// The statement isn't the origin reserve's.
    NotTheOriginReserve,
    /// The actor isn't of the party the provider's showing names.
    NotTheParty,
    /// No showing of fault waits for an answer.
    NoShowing,
    /// The statement shows no fault: it isn't a failed result of the segment's transaction naming the customer's or
    /// the operator's.
    NoFaultShown,
    /// A showing of fault was accepted already: the carrier stands.
    FaultSettled,
    /// The log, as Core follows it, holds no permitted decision of the customer's own `accept_fault` of this showing:
    /// none, only a refused one, or only those of another caller, order, segment, transaction or showing.
    NotAnAcceptance,
    /// Policy didn't permit the reversal to be asked: nothing was recorded as an effect.
    NotPermitted(Answer),
    /// The effect was acted on already (`INV-8`).
    AlreadyActed(Receipt),
    /// The reversal was asked already, under this transaction, and that ask may have moved value: it is carried on under
    /// its own transaction or confirmed, never asked again under a fresh one (`reversal-is-asked-again-only-after-a-refusal`).
    AskedAlready(Id),
    /// Not due: the retry cadence hasn't passed since the last ask or confirmation.
    NotDue,
    /// Asked as many times as Core asks ([`MAX_REVERSAL_TRIES`]): the part is the stuck check's.
    TriedEnough,
    /// A dispute of the showing waits on the log, kept by the stuck orders to append: the showing is answered by it
    /// once it is retried to completion, and accepted by no one before.
    DisputePending,
    /// The segment's answer wasn't taken yet: nothing it gives back is late.
    NotAnswered,
    /// The segment settled, or its reversal is complete: its provider isn't asked where it stands.
    StatusNotNeeded,
    /// The statement's signature doesn't verify under a key its maker published for statements.
    Unattributable,
    /// The statement can't be kept: it names no shape, maker or time a stated entry can carry.
    Unrecordable,
    /// No question could be written or signed.
    Unsigned,
    /// The amount the failed provider owes back isn't a positive amount, so no permit can name it.
    NotAPositiveAmount,
    /// The source of fresh identifiers repeats ones Core used.
    Fresh,
    /// The catalogue's list refused.
    Owed(OwedError),
    /// The log or the evidence store refused or failed an append. One the log can't take now is kept, and the next
    /// call appends it as built.
    Append(AppendFailure),
    /// The stuck orders couldn't declare the part.
    Stuck(StuckError),
    /// An identifier Core holds isn't one the state machine's input can carry.
    Id(&'static str),
}

impl From<AppendFailure> for ReversalError {
    fn from(failure: AppendFailure) -> Self {
        ReversalError::Append(failure)
    }
}

/// Core's question to the origin reserve, kept from when it is built until its answer is judged.
#[derive(Debug, Clone)]
struct Question {
    transaction: Id,
    origin: Id,
    bytes: Vec<u8>,
    question: Step,
    sent: bool,
    answer: Option<Vec<u8>>,
    answer_step: Option<Step>,
}

/// A completion built, kept until the log took each of its entries.
#[derive(Debug, Clone)]
struct Completion {
    evidence_id: Id,
    whose: Whose,
    statement: Receipt,
    evidence: Step,
    input: Step,
    recorded: RecordedInput,
}

/// A failed provider's showing of fault, and how it was answered.
#[derive(Debug, Clone)]
struct Showing {
    fault: Fault,
    /// The receipt of its stated entry.
    receipt: Receipt,
    /// The commitment its stated entry names it by.
    commitment: Digest,
    /// The transaction it is about: the failed segment's own.
    transaction: Id,
    disputed: bool,
    /// A dispute of it the log couldn't take now, kept by the stuck orders to append: until it is retried to
    /// completion, no one accepts the showing, or the kept declaration would make the part stuck over a fault
    /// accepted.
    pending: bool,
}

/// One reversal: owed, or of an undone start.
#[derive(Debug, Clone)]
struct Reversal {
    /// The provider whose segment is reversed: the one measured by its reversal (`T-020-31`).
    provider: Id,
    owing: Option<Owing>,
    carrier: Carrier,
    question: Option<Question>,
    completion: Option<Completion>,
    completed: Option<Completed>,
    /// The statements kept as they arrived, each once, by their bytes.
    reports: Statements,
    /// The failed provider's showings of fault, each once, by their bytes.
    showings: Statements,
    /// An acceptance of the showing, built: its act and its carrier entry, kept until the log takes each.
    accepting: Option<Accepted>,
    /// Core's asking the failed provider to reverse, kept from its permit until its answer is judged.
    asking: Option<AskState>,
    showing: Option<Showing>,
    /// Each ask Core sent the failed provider, oldest first, each under its own transaction, as the log holds them
    /// (`asks`, the review of #355's round 2, H1): what decides whether it may be asked again, and how an unknown one
    /// is carried on.
    sent: Vec<asks::Sent>,
    /// The carrying-on of the last ask's unknown outcome, from its decision on: its status asked, its operation repeated
    /// or its recorded answer read, once.
    resolving: Option<asks::Resolving>,
    /// Whether the last ask's unknown outcome was carried on, as the log holds it.
    carried_on: bool,
    /// The confirmations Core asked of the origin reserve, or the node's holder, as the log holds them: bounded by the
    /// cadence and a cap ([`asks::MAX_REVERSAL_TRIES`]).
    confirms: asks::Tries,
    /// The movement back into a held public node's holding account Core read from the node's network, kept from the
    /// question it was read for until the completion that names it (`T-020-60` (6)).
    returned: Option<Returned>,
}

/// A movement into a held public node's holding account, as Core read it from the node's network through the
/// network's reader: the one the network ties to the reversal's own transaction, into the `holder` of the order's
/// `holding_withdrawal`, of the reversed segment's asset and amount in full, taken by no segment's evidence, final there
/// as the reader says, which the reading records (`T-020-60` (6); a pending one is no movement back yet). The reversal's question is asked only on it, and its completion's `evidence`
/// names it and the reader that read it (`REQ-AUD-4`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Returned {
    /// The node's network.
    network: String,
    /// The movement, as the network ties it to the reversal's own transaction, and the reader that read it.
    moved: crate::closing::Moved,
    /// Its figures, as the network records it now: where it went, its asset and amount.
    figures: rutent_evidence::Movement,
    /// Where it stands on the network as its reader says now, recorded in the reading: always `final`, since Core asks
    /// nothing on a pending one (the review of #356's round 2, M2); the holding account's own check of it is a second
    /// one, never the gate.
    standing: &'static str,
}

/// Statements kept as they arrived, each once, by their bytes.
type Statements = Vec<(Vec<u8>, Step)>;

/// An acceptance of a showing, built: its act (the customer's decision or the operator's command), its carrier entry
/// and the carrier it records, each appended once.
#[derive(Debug, Clone)]
struct Accepted {
    by: Actor,
    act: Act,
    carrier: Option<Step>,
    carries: Carrier,
}

/// The act an acceptance rests on.
#[derive(Debug, Clone)]
enum Act {
    /// The customer's decision, in the log already: policy appended it.
    Decided(Receipt),
    /// The operator's `accept_fault` command, appended until the log takes it.
    Command(Box<Step>),
}

impl Act {
    /// The receipt of the act, where the log took it.
    fn receipt(&self) -> Option<&Receipt> {
        match self {
            Act::Decided(receipt) => Some(receipt),
            Act::Command(step) => step.receipt.as_ref(),
        }
    }
}

/// Core's asking the failed provider to reverse its segment, from the decision on.
#[derive(Debug, Clone)]
struct AskState {
    permit: Permit,
    action: Action,
    transaction: Id,
    statement: Statement<ProviderOperation>,
    question: Step,
    effect: Step,
    carried: bool,
    answer: Option<Vec<u8>>,
    answer_step: Option<Step>,
    refused: bool,
    result: Option<Step>,
    /// The outcome its result records, once built.
    outcome: Option<Outcome>,
}

/// Core's asking a segment's provider for its late status, from the decision on.
#[derive(Debug, Clone)]
struct StatusState {
    permit: Permit,
    action: Action,
    transaction: Id,
    effect: Step,
    carried: bool,
    answer: Option<Vec<u8>>,
    refused: bool,
    result: Option<Step>,
}

/// Something after an order ended, built once.
#[derive(Debug, Clone)]
struct After {
    bytes: Vec<u8>,
    event: Afterwards,
    maker: Id,
    statement: Step,
    entry: Option<Step>,
}

/// Core's record of reversals and endings, kept across orders by the assembly, which the production assembly keeps
/// durably (`F-030`), as it does [`Segments`].
#[derive(Debug, Clone, Default)]
pub struct Reversals {
    reversals: BTreeMap<(String, String), Reversal>,
    /// Each order's requester's party, from its acceptance in the log ([`Reversals::follow`]).
    requesters: BTreeMap<String, Id>,
    /// Each order's permitted `accept_fault` decisions the log holds ([`Reversals::follow`]): their receipts, and the
    /// requests they decided.
    faults: BTreeMap<String, Vec<(Receipt, DecisionRequest)>>,
    /// Each order's private nodes the log binds to their publisher ([`Reversals::follow`]), by node.
    bound: BTreeMap<String, BTreeMap<String, Id>>,
    ends: BTreeMap<String, (Step, RecordedInput)>,
    afterwards: BTreeMap<String, Vec<After>>,
    later: BTreeMap<(String, String), Statements>,
    /// For each of those statements, by its bytes: what Core and the log made of it.
    standing: BTreeMap<(String, String), BTreeMap<Vec<u8>, KeptMark>>,
    /// How many of the log's entries change what it may verify ([`changes_what_verifies`]), as last followed.
    log_changes: usize,
    /// The kept statements of each segment a reopening couldn't read back, by the receipts of their entries.
    unread: BTreeMap<(String, String), Vec<Receipt>>,
    /// Core's late-status asks that haven't finished, by segment.
    statuses: BTreeMap<(String, String), StatusState>,
    /// The segments whose unknown outcome Core asked the status of once already ([`Reversals::ask_unknown_status`]).
    unknown_asked: std::collections::BTreeSet<(String, String)>,
    /// The statement keys the log names for each module the operator publishes ([`Reversals::follow`]): how a public
    /// node's holding account, which advertises nothing, is attributed its confirmation (`T-020-57`).
    release_keys: judge::ReleaseKeys,
    /// Each linked order's holding record as the log holds it ([`Reversals::follow`]): the node and the `holder` of its
    /// verified `holding_withdrawal`, the route's starting reserve, which is the one party the log takes as the reserve
    /// at that node (core-internal's `reserve_at_from`, `T-020-57`).
    holders: BTreeMap<String, (String, Id)>,
    /// How often a reversal's confirmation, or a refused ask, is tried again, in seconds: the deployment's setting,
    /// else [`DEFAULT_REVERSAL_RETRY_SECONDS`].
    retry: Option<u64>,
    /// The confirmations the log holds of a reversal Core doesn't follow yet ([`Reversals::rebuild_asks`]).
    pending_confirms: BTreeMap<(String, String), asks::Tries>,
    /// The carriers the log records of a reversal Core doesn't follow yet ([`Reversals::rebuild_asks`]).
    pending_carriers: BTreeMap<(String, String), Carries>,
    /// The parts closed by their resolution, each with the receipt of the part's `stuck_resolved` entry: derived from
    /// the log alone, the same way live ([`Reversals::follow`]) and on reopening ([`Reversals::reopened`]).
    closed: BTreeMap<(String, String), Receipt>,
    /// The transaction a refused `ask_reversal` decision was drawn for, by segment and with the reversal it was drawn
    /// for ([`Kept`]), until an effect names it: the
    /// permit names the reversal's transaction, so it is drawn before the decision, and a policy that keeps refusing
    /// must not draw (and keep) a new one each try. One per segment is the bound: it is reused while the log holds no
    /// effect naming it, and retired by the effect that does ([`Reversals::ask`], [`Reversals::follow`]), even one
    /// never sent. It is in memory only: a restarted Core draws a fresh one, at most one more per segment.
    pending: BTreeMap<(String, String), Kept>,
}

impl Reversals {
    /// The statements it built that the log has not taken ([`crate::pending`]).
    pub(crate) fn unwritten(&mut self) -> impl Iterator<Item = crate::pending::Unwritten<'_>> {
        let later = self.later.values_mut().flatten().map(|(_, step)| step);
        // Being stated again: the next restatement adopts the receipt this gives it.
        let again = self
            .standing
            .values_mut()
            .flat_map(|marks| marks.values_mut())
            .filter_map(|mark| mark.again.as_mut());
        let after_the_end = self
            .afterwards
            .values_mut()
            .flatten()
            .map(|after| &mut after.statement);
        let held = self.reversals.values_mut().flat_map(|reversal| {
            reversal
                .reports
                .iter_mut()
                .chain(reversal.showings.iter_mut())
                .map(|(_, step)| step)
                .chain(
                    reversal
                        .question
                        .as_mut()
                        .and_then(|q| q.answer_step.as_mut()),
                )
                .chain(
                    reversal
                        .asking
                        .as_mut()
                        .and_then(|a| a.answer_step.as_mut()),
                )
                .chain(
                    reversal
                        .resolving
                        .as_mut()
                        .and_then(|r| r.answer_step.as_mut()),
                )
        });
        later
            .chain(again)
            .chain(held)
            .chain(after_the_end)
            .map(|step| (Cow::Borrowed(&step.entry), &mut step.receipt))
    }

    /// Nothing owed yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The `stuck_resolved` entry that closed `part` of `order`, if the log holds one.
    pub fn closed_by(&self, order: &Id, part: &Id) -> Option<&Receipt> {
        self.closed.get(&key(order, part))
    }

    /// Every part closed by its resolution: order and part, each with the entry that closed it.
    pub fn closed_set(&self) -> BTreeMap<(String, String), Receipt> {
        self.closed.clone()
    }

    /// Refuses where `at`'s part is closed by its resolution, naming the order, the part and the entry.
    fn refuse_closed(&self, at: At<'_>) -> Result<(), ReversalError> {
        match self.closed_by(at.order, at.part) {
            Some(entry) => Err(ReversalError::ClosedByResolution {
                order: at.order.clone(),
                part: at.part.clone(),
                entry: entry.clone(),
            }),
            None => Ok(()),
        }
    }

    /// The reversals as a Core that reopens rebuilds them from `history`, the log's own entries (`T-020-61`, item 6): the
    /// statements kept about each segment after its answer was taken ([`Reversals::later`]): each provider's result about
    /// the segment, under its own transaction or naming none, that the log holds after the segment's move had its first
    /// result, its bytes read back through `kept` from the evidence store, each with the receipt the log gave it. So a
    /// kept answer is reported after a restart as before it, and one of the same body arriving again is that entry,
    /// never a second. The rest is followed from the log as the reversals are asked ([`Reversals::follow`]).
    pub fn reopened(
        history: &[(Receipt, Entry)],
        kept: &mut dyn FnMut(&Digest) -> Option<Vec<u8>>,
    ) -> Self {
        use std::collections::BTreeMap as Map;
        let mut reversals = Reversals::new();
        let mut moves: Vec<(Receipt, (String, String))> = Vec::new();
        let mut providers: Map<(String, String), Id> = Map::new();
        let mut answered: Map<(String, String), usize> = Map::new();
        let mut transactions: Map<(String, String), Id> = Map::new();
        for (at, (receipt, entry)) in history.iter().enumerate() {
            match entry {
                Entry::Verified(v) => match &v.what {
                    What::Effect {
                        action:
                            Action::MoveValue {
                                order,
                                segment,
                                provider,
                                ..
                            },
                        ..
                    } => {
                        providers.insert(key(order, segment), provider.clone());
                        moves.push((receipt.clone(), key(order, segment)));
                    }
                    What::Result { effect } => {
                        if let Some((_, at_key)) = moves.iter().find(|(r, _)| r == effect) {
                            answered.entry(at_key.clone()).or_insert(at);
                        }
                    }
                    _ => {}
                },
                Entry::Stated(stated) if stated.what.statement.as_str() == OPERATION_SHAPE => {
                    if let Some(about) = &stated.about
                        && let (Some(order), Some(segment), Some(transaction)) =
                            (&about.order, &about.segment, &about.transaction)
                    {
                        transactions
                            .entry(key(order, segment))
                            .or_insert_with(|| transaction.clone());
                    }
                }
                Entry::Stated(_) => {}
            }
        }
        for (at, (receipt, entry)) in history.iter().enumerate() {
            let Entry::Stated(stated) = entry else {
                continue;
            };
            let result_shaped = stated.what.statement.as_str() == RESULT_SHAPE;
            let Some(about) = &stated.about else {
                continue;
            };
            let (Some(order), Some(segment)) = (&about.order, &about.segment) else {
                continue;
            };
            let at_key = key(order, segment);
            if answered.get(&at_key).is_none_or(|first| at < *first) {
                continue;
            }
            // Only a statement of the segment's own transaction, or one naming none: a reversal's answer is about its own.
            if about
                .transaction
                .as_ref()
                .is_some_and(|t| transactions.get(&at_key) != Some(t))
            {
                continue;
            }
            let provider = providers.get(&at_key);
            let Some(bytes) = kept(&stated.commitment) else {
                if result_shaped || provider == Some(&stated.attribution.maker().acts) {
                    reversals
                        .unread
                        .entry(at_key)
                        .or_default()
                        .push(receipt.clone());
                }
                continue;
            };
            // The move's provider's result is read back whatever shape it was stated under, as Core held it before it
            // stopped.
            if !result_shaped
                && (journal::maker_named(&bytes).as_ref() != provider
                    || serde_json::from_slice::<Statement<ResultBody>>(&bytes).is_err())
            {
                continue;
            }
            let verified = matches!(
                stated.attribution,
                rutent_contracts::core_internal::Attribution::Verified { .. }
            );
            let mut appended = stated.clone();
            appended.attribution = rutent_contracts::core_internal::Attribution::Unverified {
                claimed_by: appended.attribution.maker().clone(),
            };
            let Ok(entry) = rutent_contracts::core_internal::calls::GeneralEntry::try_from(
                Entry::Stated(appended),
            ) else {
                continue;
            };
            let mark = reversals
                .standing
                .entry(at_key.clone())
                .or_default()
                .entry(bytes.clone())
                .or_default();
            let kept_here = reversals.later.entry(at_key).or_default();
            let step = Step {
                entry,
                receipt: Some(receipt.clone()),
            };
            // The same bytes kept twice: the entry the log verified is the one read.
            match kept_here.iter_mut().find(|(b, _)| *b == bytes) {
                None => {
                    mark.logged = Some(verified);
                    kept_here.push((bytes, step));
                }
                Some((_, held)) if verified && mark.logged != Some(true) => {
                    mark.logged = Some(true);
                    *held = step;
                }
                Some(_) => {}
            }
        }
        // Each reversal's asks, their outcomes and answers, its carrying-on, its confirmations and its carrier
        // (`asks`, the review of #355's round 2, H1).
        reversals.rebuild_asks(history, kept);
        // Each failed segment's showing of fault, kept before the restart (the coordinator's ruling on round 3).
        reversals.rebuild_showings(history, kept);
        reversals.closed = closures(history, None);
        reversals
    }

    /// Notes, for each statement kept of `order`'s moves, whether the log verified the entry it took of it.
    fn note_logged(&mut self, order: &Id, history: &[(Receipt, Entry)]) {
        use rutent_contracts::core_internal::Attribution;
        for (at_key, kept) in &self.later {
            if at_key.0 != order.as_str() {
                continue;
            }
            for (bytes, step) in kept {
                let Some(receipt) = &step.receipt else {
                    continue;
                };
                let taken = usize::try_from(u64::from(receipt.index))
                    .ok()
                    .and_then(|at| history.get(at))
                    .filter(|(at, _)| at == receipt);
                if let Some((_, Entry::Stated(stated))) = taken {
                    self.standing
                        .entry(at_key.clone())
                        .or_default()
                        .entry(bytes.clone())
                        .or_default()
                        .logged = Some(matches!(stated.attribution, Attribution::Verified { .. }));
                }
            }
        }
    }

    /// Follows `order` from the log's entries, as the log holds them: the party its acceptance names as requester,
    /// whose acceptance of a fault is the customer's (`reversal-carrier-is-accepted-by-the-party-at-fault`). False
    /// where they hold no acceptance of it.
    ///
    /// It also reads the private nodes the log binds as their publisher's for the order (`reversal-rests-on-its-evidence`,
    /// field `private`): evidence of the order whose movement names the node, or a replay of the order naming it,
    /// resting on a verified statement about the order stating for the publisher. Called again as the log grows.
    pub fn follow(&mut self, order: &Id, history: &[(Receipt, Entry)]) -> bool {
        self.note_logged(order, history);
        let changes = history
            .iter()
            .filter(|(_, e)| changes_what_verifies(e))
            .count();
        self.log_changes = self.log_changes.max(changes);
        fn verified(e: &Entry) -> Option<&rutent_contracts::core_internal::VerifiedEntry> {
            match e {
                Entry::Verified(v) => Some(v),
                Entry::Stated(_) => None,
            }
        }
        let party_of = |receipt: &Receipt| {
            entry_of(history, receipt).and_then(|e| match e {
                Entry::Stated(s)
                    if matches!(
                        s.attribution,
                        rutent_contracts::core_internal::Attribution::Verified { .. }
                    ) && s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(order) =>
                {
                    Some(s.attribution.maker().party.clone())
                }
                _ => None,
            })
        };
        let mut bound = BTreeMap::new();
        let mut requester = None;
        let mut faults = Vec::new();
        // The unknown segments Core asked the status of, and finished asking: a restarted Core asks them no more
        // (`T-020-47`).
        for (_, entry) in history {
            let Some(v) = verified(entry) else { continue };
            if let What::Result { effect } = &v.what
                && let Some(Entry::Verified(asked)) = entry_of(history, effect)
                && let What::Effect {
                    action:
                        Action::AskStatus {
                            order: o, segment, ..
                        },
                    ..
                } = &asked.what
                && o == order
            {
                self.unknown_asked
                    .insert((order.as_str().to_owned(), segment.as_str().to_owned()));
            }
        }
        // A transaction a refused decision kept is retired by any effect the log holds that names it, even one never
        // sent: the next ask draws another.
        for (_, entry) in history {
            if let Some(v) = verified(entry)
                && let What::Effect {
                    action:
                        Action::AskReversal {
                            order: o,
                            segment,
                            transaction: Some(named),
                            ..
                        },
                    ..
                } = &v.what
                && o == order
                && self
                    .pending
                    .get(&key(o, segment))
                    .is_some_and(|kept| &kept.transaction == named)
            {
                self.pending.remove(&key(o, segment));
            }
        }
        for (receipt, entry) in history {
            let Some(v) = verified(entry) else { continue };
            match &v.what {
                What::Decide { request, .. }
                    if matches!(v.outcome, Outcome::Permitted {})
                        && matches!(&request.action, Action::AcceptFault { order: o, .. } if o == order) =>
                {
                    faults.push((receipt.clone(), request.clone()));
                }
                What::Acceptance {
                    order: o, parties, ..
                } if o == order => requester = Some(parties.requester.clone()),
                What::Evidence {
                    order: o,
                    movement: Some(movement),
                    rests_on,
                    ..
                } if o == order => {
                    if let Some(node) = &movement.node {
                        for party in rests_on.iter().filter_map(party_of) {
                            bound.insert(node.as_str().to_owned(), party);
                        }
                    }
                }
                What::Replay {
                    order: o,
                    nodes,
                    rests_on,
                    ..
                } if o == order => {
                    // Bound by the exit's result, the first receipt, as the log binds it (`T-020-30`).
                    if let Some(party) = rests_on.first().and_then(party_of) {
                        for node in nodes {
                            bound.insert(node.as_str().to_owned(), party.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        self.closed
            .retain(|(closed_order, _), _| closed_order != order.as_str());
        self.closed.extend(closures(history, Some(order)));
        self.bound.insert(order.as_str().to_owned(), bound);
        self.faults.insert(order.as_str().to_owned(), faults);
        // The holding record that started the order, if it was handed on: its node and holder, as the log took it.
        if let Some((node, holder)) =
            history
                .iter()
                .find_map(|(_, e)| match verified(e).map(|v| &v.what) {
                    Some(What::HoldingWithdrawal {
                        order: o,
                        holder,
                        node,
                        ..
                    }) if o == order => Some((node.as_str().to_owned(), holder.clone())),
                    _ => None,
                })
        {
            self.holders
                .insert(order.as_str().to_owned(), (node, holder));
        }
        // The modules the operator publishes whose release the log accepted, each with the statement keys its releases
        // in force name, as the log attributes their statements (`T-020-57`).
        self.release_keys.clear();
        for (_, entry) in history {
            if let Some(v) = verified(entry)
                && let What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            change: rutent_contracts::core_internal::CatalogueChange::AcceptModule,
                            provider,
                            ..
                        },
                    ..
                } = &v.what
                && !self.release_keys.contains_key(provider.as_str())
            {
                let keys = rutent_contracts::core_internal::release_statement_keys(
                    history, provider, None,
                )
                .into_iter()
                .cloned()
                .collect();
                self.release_keys.insert(provider.as_str().to_owned(), keys);
            }
        }
        match requester {
            Some(requester) => {
                self.requesters.insert(order.as_str().to_owned(), requester);
                true
            }
            None => false,
        }
    }

    /// The transaction a refused decision kept for this segment, where it was drawn for this very reversal: the same
    /// owing provider and the same reversed transaction. One drawn for another reversal under the segment is not
    /// reused: the next is drawn afresh, and this one stays claimed, never to be drawn again.
    fn kept_for(&self, at_key: &(String, String), owing: &Owing) -> Option<Id> {
        self.pending
            .get(at_key)
            .filter(|kept| kept.provider == owing.provider && kept.reverses == owing.transaction)
            .map(|kept| kept.transaction.clone())
    }

    /// Asks the failed provider of `at` to reverse it (`ask_reversal`, `REQ-ORD-3`, `REQ-ORD-11`): policy decides
    /// the action, and only its permit goes on; the reversal's operation, under a fresh transaction, names the
    /// segment's transaction, the node it took the value from, the asset and what it took in, signed and appended
    /// about the order, segment and transaction, then the effect on the permit, acted on once in the segments' one
    /// register, carried out on the platform; the answer is kept under that transaction and the effect's result
    /// recorded. The answer is the failed provider's own word, which completes nothing, unless the segment starts
    /// in a private node the provider's own publisher holds and the log binds as that publisher's: there it is the
    /// publisher's word and completes the reversal, labelled (`REQ-ORD-3`'s third sentence). A call that stopped
    /// carries on from where it stopped; one whose answer was judged asks again.
    pub fn ask(
        &mut self,
        parts: &mut Parts<'_>,
        asking: &mut Asking<'_>,
        moving: &mut Moving<'_>,
        at: At<'_>,
    ) -> Result<Asked, ReversalError> {
        self.refuse_closed(at)?;
        let target = self.target(parts, at)?;
        let owing = self
            .owing(at.order, at.segment)
            .cloned()
            .ok_or(ReversalError::NotOwed)?;
        let node = target.node.clone().ok_or(ReversalError::NoReserveAtNode)?;
        let at_key = key(at.order, at.segment);
        if self
            .reversals
            .get(&at_key)
            .is_none_or(|r| r.asking.is_none())
        {
            // Sent once under one transaction: asked again only where every earlier ask failed, moving nothing, and
            // then on the cadence and up to the cap (`asks`; the log refuses the rest,
            // `reversal-is-asked-again-only-after-a-refusal`).
            let now = asks::seconds(&journal::now(parts.clock)?);
            self.ask_allowed(at.order, at.segment, now)?;
            // The amount first, so an amount no permit can name draws no identifier.
            let amount = rutent_contracts::router_api::PositiveAmount::new(&owing.amount)
                .ok_or(ReversalError::NotAPositiveAmount)?;
            // The reversal's own transaction and amount are what the permit names, so the transaction is drawn before
            // the decision. A refused decision keeps it for the next try (`pending`), so a policy that keeps refusing
            // draws one identifier for the segment, not one a try.
            let transaction = match self.kept_for(&at_key, &owing) {
                Some(kept) => kept,
                None => {
                    let drawn = parts
                        .segments
                        .claim_transaction(parts.fresh, parts.issued)
                        .map_err(|_| ReversalError::Fresh)?;
                    self.pending.insert(
                        at_key.clone(),
                        Kept {
                            transaction: drawn.clone(),
                            provider: owing.provider.clone(),
                            reverses: owing.transaction.clone(),
                        },
                    );
                    drawn
                }
            };
            let action = Action::AskReversal {
                order: at.order.clone(),
                segment: at.segment.clone(),
                provider: owing.provider.clone(),
                transaction: Some(transaction.clone()),
                amount: Some(amount),
            };
            let request = DecisionRequest {
                request: parts.fresh.id(),
                caller: parts.core.clone(),
                action: action.clone(),
                at: journal::now(parts.clock)?,
            };
            let decision = moving.decisions.decide(&request)?;
            let Some(permit) = decision.permit() else {
                return Err(ReversalError::NotPermitted(decision.outcome));
            };
            // A private node's publisher books the reversal Core carries out there: its record may list it.
            parts.segments.note_reversal_ran(at.order, &transaction);
            let operation = ProviderOperation::Reversal(ReversalOperation {
                transaction: transaction.as_str().to_owned(),
                provider: owing.provider.as_str().to_owned(),
                reverses: owing.transaction.as_str().to_owned(),
                node,
                asset: owing.asset.clone(),
                amount: owing.amount.clone(),
            });
            let bytes = sign(parts, asking, operation)?;
            let statement: Statement<ProviderOperation> =
                serde_json::from_slice(&bytes).map_err(|_| ReversalError::Unsigned)?;
            let about = About {
                order: Some(at.order.clone()),
                segment: Some(at.segment.clone()),
                transaction: Some(transaction.clone()),
                node: None,
            };
            let question = Step::new(journal::stated(
                parts.evidence,
                parts.clock,
                &bytes,
                parts.operator.clone(),
                parts.operator,
                about,
            )?);
            let effect = Step::new(journal::recorded(
                parts.clock,
                parts.core,
                What::Effect {
                    action: action.clone(),
                    decision: permit.clone(),
                },
                Outcome::ToTakeEffect {},
            )?);
            // The effect is built on the permit: the transaction is its from here, and no later try reuses it.
            self.pending.remove(&at_key);
            self.reversal(at, &owing.provider).asking = Some(AskState {
                permit,
                action,
                transaction,
                statement,
                question,
                effect,
                carried: false,
                answer: None,
                answer_step: None,
                refused: false,
                result: None,
                outcome: None,
            });
        }
        let bound = self
            .bound
            .get(at.order.as_str())
            .and_then(|b| target.node.as_ref().and_then(|n| b.get(n)))
            .map(|p| p.as_str().to_owned());
        let reversal = self
            .reversals
            .get_mut(&at_key)
            .ok_or(ReversalError::Unknown)?;
        let state = reversal.asking.as_mut().ok_or(ReversalError::Unknown)?;
        // The operation, then the effect, before anything takes effect (`INV-7`).
        state.question.append_question(parts.log)?;
        let effect_receipt = state.effect.append(parts.log)?;
        let effect = Effect {
            action: state.action.clone(),
            decision: state.permit.clone(),
            receipt: effect_receipt.clone(),
        };
        // Sent, as the log holds it: once its effect is in the log, this reversal is never asked again under a fresh
        // transaction unless this ask fails.
        if !reversal.sent.iter().any(|s| s.effect == effect_receipt) {
            let at_seconds = asks::seconds(&journal::now(parts.clock)?);
            reversal.sent.push(asks::Sent {
                transaction: state.transaction.clone(),
                statement: state.statement.clone(),
                effect: effect_receipt.clone(),
                at: at_seconds,
                outcome: None,
                answer: None,
            });
            reversal.carried_on = false;
        }
        if !state.carried {
            if !parts.segments.act_on(&effect_receipt) {
                return Err(ReversalError::AlreadyActed(effect_receipt));
            }
            match moving
                .modules
                .carry_out(&effect, &owing.provider, &state.statement)
            {
                crate::segments::Answered::Bytes(bytes) => state.answer = Some(bytes),
                crate::segments::Answered::Refused(refusal) => {
                    state.refused = refusal
                        != rutent_contracts::module_interface::PlatformRefusal::OutcomeUnknown;
                }
            }
            state.carried = true;
        }
        if let (Some(answer), None) = (&state.answer, &state.answer_step) {
            let about = About {
                order: Some(at.order.clone()),
                segment: Some(at.segment.clone()),
                transaction: Some(state.transaction.clone()),
                node: None,
            };
            let presenter =
                journal::provider_maker(parts.catalogue, parts.operator, &owing.provider);
            let maker = journal::claimed_by(parts.catalogue, parts.operator, answer, &presenter);
            match journal::stated(
                parts.evidence,
                parts.clock,
                answer,
                maker,
                &presenter,
                about,
            ) {
                Ok(entry) => state.answer_step = Some(Step::new(entry)),
                Err(ReversalError::Unrecordable) => state.answer = None,
                Err(other) => return Err(other),
            }
        }
        let answer_receipt = match state.answer_step.as_mut() {
            Some(step) => Some(step.append(parts.log)?),
            None => None,
        };
        let judged = match &state.answer {
            Some(answer) => judge::judge_reversal(
                parts.catalogue,
                parts.clock.now().floor(),
                parts
                    .segments
                    .began_of(target.reversed().transaction)
                    .as_ref(),
                &target.reversed(),
                &state.transaction,
                bound.as_deref(),
                answer,
            ),
            None => Err(NotCounted::Unanswered),
        };
        // The effect's one result: done where the provider says it reversed, failed where it refused or the platform
        // refused before its module passed anything out, unanswered otherwise.
        if state.result.is_none() {
            let said = state
                .answer
                .as_ref()
                .and_then(|a| serde_json::from_slice::<Statement<ResultBody>>(a).ok())
                .and_then(|r| match r.statement {
                    ResultBody::Reversal(r) => Some(r.outcome),
                    _ => None,
                });
            let outcome = match said {
                Some(ReversalOutcome::Succeeded(_)) => Outcome::Done {},
                Some(ReversalOutcome::Refused(_)) => Outcome::Failed {},
                _ if state.refused => Outcome::Failed {},
                _ => Outcome::Unanswered {},
            };
            state.outcome = Some(outcome);
            state.result = Some(Step::new(journal::recorded(
                parts.clock,
                parts.core,
                What::Result {
                    effect: effect_receipt.clone(),
                },
                outcome,
            )?));
        }
        state
            .result
            .as_mut()
            .ok_or(ReversalError::Unknown)?
            .append(parts.log)?;
        if let Some(sent) = reversal
            .sent
            .iter_mut()
            .find(|s| s.effect == effect_receipt)
        {
            sent.outcome = state.outcome;
            sent.answer = state.answer.clone().zip(answer_receipt.clone());
        }
        let operation = state.statement.clone();
        reversal.asking = None;
        let (completed, why) = match judged {
            Ok(whose) => {
                let statement = answer_receipt.clone().ok_or(ReversalError::Unknown)?;
                let completion = Self::completion(parts, at, whose, statement, None)?;
                self.reversals
                    .get_mut(&at_key)
                    .ok_or(ReversalError::Unknown)?
                    .completion = Some(completion);
                (Some(self.complete(parts, at)?), None)
            }
            Err(why) => (None, Some(why)),
        };
        Ok(Asked {
            effect: effect_receipt,
            operation,
            answer: answer_receipt,
            completed,
            why,
        })
    }

    /// Asks the provider of `at` where its segment stands, late (`ask_status`, `REQ-ORD-1`, `T-020-27`), once the
    /// segment's answer was taken and it hasn't settled or had its reversal completed: Core draws a fresh transaction,
    /// which the action names (`T-020-36`); policy decides the action, and only its permit goes on; Core records the
    /// effect before anything is sent, acts on it once in the segments' one register and asks the platform ([`crate::segments::Modules::status`]). What the
    /// provider answers is kept as its statement ([`Reversals::later`]) and moves nothing (`INV-4`): the segments
    /// stay the one writer of a segment's results, and a stuck part's value moves only on its resolution. The effect's
    /// one result says how it came out. A call that stopped carries on from where it stopped; one that finished asks
    /// again, under a fresh transaction.
    pub fn ask_status(
        &mut self,
        parts: &mut Parts<'_>,
        moving: &mut Moving<'_>,
        at: At<'_>,
    ) -> Result<StatusAsked, ReversalError> {
        self.refuse_closed(at)?;
        let at_key = key(at.order, at.segment);
        let statement = parts
            .segments
            .statement_of(at.order, at.segment)
            .cloned()
            .ok_or(ReversalError::Unknown)?;
        let followed = parts
            .segments
            .order(at.order)
            .ok_or(ReversalError::Unknown)?;
        let (_, segment) = find(followed, at)?;
        let provider = Id::new(segment.provider.as_str()).ok_or(ReversalError::Id("a provider"))?;
        if !self.statuses.contains_key(&at_key) {
            if !parts.segments.answered(at.order, at.segment) {
                return Err(ReversalError::NotAnswered);
            }
            if matches!(
                segment.state,
                SegmentState::Settled | SegmentState::ReversalComplete
            ) {
                return Err(ReversalError::StatusNotNeeded);
            }
            // The fresh transaction is drawn first, so the action policy decides names it, and the effect after it,
            // and a late status is traceable from the log (`T-020-36`). One a refusal leaves unused is never drawn
            // again.
            let transaction = parts
                .segments
                .claim_transaction(parts.fresh, parts.issued)
                .map_err(|_| ReversalError::Fresh)?;
            let action = Action::AskStatus {
                order: at.order.clone(),
                segment: at.segment.clone(),
                provider: provider.clone(),
                transaction: transaction.clone(),
            };
            let request = DecisionRequest {
                request: parts.fresh.id(),
                caller: parts.core.clone(),
                action: action.clone(),
                at: journal::now(parts.clock)?,
            };
            let decision = moving.decisions.decide(&request)?;
            let Some(permit) = decision.permit() else {
                return Err(ReversalError::NotPermitted(decision.outcome));
            };
            let effect = Step::new(journal::recorded(
                parts.clock,
                parts.core,
                What::Effect {
                    action: action.clone(),
                    decision: permit.clone(),
                },
                Outcome::ToTakeEffect {},
            )?);
            self.statuses.insert(
                at_key.clone(),
                StatusState {
                    permit,
                    action,
                    transaction,
                    effect,
                    carried: false,
                    answer: None,
                    refused: false,
                    result: None,
                },
            );
        }
        let state = self
            .statuses
            .get_mut(&at_key)
            .ok_or(ReversalError::Unknown)?;
        // The effect before anything is sent (`INV-7`).
        let effect_receipt = state.effect.append(parts.log)?;
        let effect = Effect {
            action: state.action.clone(),
            decision: state.permit.clone(),
            receipt: effect_receipt.clone(),
        };
        if !state.carried {
            if !parts.segments.act_on(&effect_receipt) {
                return Err(ReversalError::AlreadyActed(effect_receipt));
            }
            match moving
                .modules
                .status(&effect, &provider, &state.transaction, &statement)
            {
                crate::segments::Answered::Bytes(bytes) => state.answer = Some(bytes),
                crate::segments::Answered::Refused(refusal) => {
                    state.refused = refusal
                        != rutent_contracts::module_interface::PlatformRefusal::OutcomeUnknown;
                }
            }
            state.carried = true;
        }
        let answer = state.answer.clone().and_then(|bytes| {
            held_to_its_question(&bytes, &statement.statement, &state.transaction, &provider)
        });
        let kept = match answer {
            Some(bytes) => match self.later(
                parts,
                at,
                &bytes,
                &journal::provider_maker(parts.catalogue, parts.operator, &provider),
            ) {
                Ok(receipt) => Some(receipt),
                Err(ReversalError::Unrecordable) => {
                    if let Some(state) = self.statuses.get_mut(&at_key) {
                        state.answer = None;
                    }
                    None
                }
                Err(other) => return Err(other),
            },
            None => None,
        };
        let state = self
            .statuses
            .get_mut(&at_key)
            .ok_or(ReversalError::Unknown)?;
        if state.result.is_none() {
            let outcome = if kept.is_some() {
                Outcome::Done {}
            } else if state.refused {
                Outcome::Failed {}
            } else {
                Outcome::Unanswered {}
            };
            state.result = Some(Step::new(journal::recorded(
                parts.clock,
                parts.core,
                What::Result {
                    effect: effect_receipt.clone(),
                },
                outcome,
            )?));
        }
        state
            .result
            .as_mut()
            .ok_or(ReversalError::Unknown)?
            .append(parts.log)?;
        let transaction = state.transaction.clone();
        self.statuses.remove(&at_key);
        Ok(StatusAsked {
            effect: effect_receipt,
            transaction,
            answer: kept,
        })
    }

    /// Asks the provider of `at`, once, where its segment stands, where the segment was left unknown (the provider
    /// answered it unknown, or the platform ended the operation with no answer) and the provider declares a status
    /// query among its ways of tracking an operation (`REQ-ORD-1`, `T-020-47`). Nothing is asked of a segment whose
    /// outcome is known, of a provider that declares none, or of one asked about already: asking again, at the
    /// provider's cadence, is Core's schedule's ([`Reversals::ask_status`]). `None` where nothing was asked. What the
    /// provider answers is kept as its statement and moves nothing by itself (`INV-4`); where it is the provider's
    /// answer that its operation settled, and it grades, Core's run and schedule take it as the segment's settlement
    /// while the part isn't stuck ([`crate::segments::Segments::answer_settles`], #634).
    ///
    /// # Errors
    ///
    /// As [`Reversals::ask_status`].
    pub fn ask_unknown_status(
        &mut self,
        parts: &mut Parts<'_>,
        moving: &mut Moving<'_>,
        at: At<'_>,
    ) -> Result<Option<StatusAsked>, ReversalError> {
        self.ask_unknown(parts, moving, at, false)
    }

    /// [`Reversals::ask_unknown_status`] for a segment already asked: Core's schedule asks it again at its provider's
    /// cadence while it stays unknown (`REQ-ORD-1`, `T-020-48`), under a fresh transaction. What the provider answers
    /// is kept as before: the same result held is the same entry, a differing one a further statement, and nothing
    /// moves here (a settled answer that grades is the schedule's to settle on, #634).
    ///
    /// # Errors
    ///
    /// As [`Reversals::ask_status`].
    pub fn ask_unknown_status_again(
        &mut self,
        parts: &mut Parts<'_>,
        moving: &mut Moving<'_>,
        at: At<'_>,
    ) -> Result<Option<StatusAsked>, ReversalError> {
        self.ask_unknown(parts, moving, at, true)
    }

    /// The statements Core kept of `segment` of `order` after its answer was taken, as the bytes they came in: what a
    /// provider said late, or in answer to Core's status question (`REQ-ORD-1`). Oldest first.
    pub fn kept_statements(&self, order: &Id, segment: &Id) -> Vec<&[u8]> {
        self.later
            .get(&key(order, segment))
            .map(|kept| kept.iter().map(|(bytes, _)| bytes.as_slice()).collect())
            .unwrap_or_default()
    }

    /// The receipts of the statements kept about `segment` of `order` whose bytes a reopening couldn't read back.
    pub fn unread_statements(&self, order: &Id, segment: &Id) -> &[Receipt] {
        self.unread
            .get(&key(order, segment))
            .map_or(&[], Vec::as_slice)
    }

    /// [`Reversals::kept_statements`], each with the receipt of its stated entry where the log took it: what a
    /// statement handed on is named by, so it is kept once (`T-020-48`).
    pub fn kept_statement_receipts(
        &self,
        order: &Id,
        segment: &Id,
    ) -> Vec<(&[u8], Option<&Receipt>)> {
        self.later
            .get(&key(order, segment))
            .map(|kept| {
                kept.iter()
                    .map(|(bytes, step)| (bytes.as_slice(), step.receipt.as_ref()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn ask_unknown(
        &mut self,
        parts: &mut Parts<'_>,
        moving: &mut Moving<'_>,
        at: At<'_>,
        again: bool,
    ) -> Result<Option<StatusAsked>, ReversalError> {
        self.refuse_closed(at)?;
        let at_key = key(at.order, at.segment);
        if parts.segments.unknown_move(at.order, at.segment).is_none()
            || (!again
                && self.unknown_asked.contains(&at_key)
                && !self.statuses.contains_key(&at_key))
        {
            return Ok(None);
        }
        let followed = parts
            .segments
            .order(at.order)
            .ok_or(ReversalError::Unknown)?;
        let (_, segment) = find(followed, at)?;
        let declares = parts
            .catalogue
            .declared_by(segment.provider.as_str())
            .is_some_and(|declared| declared.tracking.contains(&Tracking::StatusQuery));
        if !declares {
            return Ok(None);
        }
        let asked = self.ask_status(parts, moving, at)?;
        self.unknown_asked.insert(at_key);
        Ok(Some(asked))
    }

    /// The reversal `segment` of `order` owes, once Core recorded it owed.
    pub fn owing(&self, order: &Id, segment: &Id) -> Option<&Owing> {
        self.reversals
            .get(&key(order, segment))
            .and_then(|r| r.owing.as_ref())
    }

    /// The party the log's acceptance of `order` names as its requester, as Core followed it ([`Reversals::follow`]).
    pub fn requester(&self, order: &Id) -> Option<&Id> {
        self.requesters.get(order.as_str())
    }

    /// Whether Core's asking the failed provider of `segment` of `order` to reverse it stopped before its answer was
    /// judged: the next [`Reversals::ask`] carries it on from where it stopped.
    pub fn asking(&self, order: &Id, segment: &Id) -> bool {
        self.reversals
            .get(&key(order, segment))
            .is_some_and(|r| r.asking.is_some())
    }

    /// Who carries the reversal of `segment` of `order` (`REQ-ORD-11`, `REQ-ORD-30`).
    pub fn carrier(&self, order: &Id, segment: &Id) -> Option<&Carrier> {
        self.reversals.get(&key(order, segment)).map(|r| &r.carrier)
    }

    /// The reversal of `segment` of `order`, once complete.
    pub fn completed(&self, order: &Id, segment: &Id) -> Option<&Completed> {
        self.reversals
            .get(&key(order, segment))
            .and_then(|r| r.completed.as_ref())
    }

    /// Records the reversal `at` owes in the catalogue's list (see the module's docs): once, by its provider, for what
    /// it took in and in its asset. The same segment again answers what was recorded.
    pub fn owe(&mut self, parts: &mut Parts<'_>, at: At<'_>) -> Result<Owing, ReversalError> {
        self.refuse_closed(at)?;
        if let Some(owing) = self.owing(at.order, at.segment) {
            return Ok(owing.clone());
        }
        let followed = parts
            .segments
            .order(at.order)
            .ok_or(ReversalError::Unknown)?;
        let (_, segment) = find(followed, at)?;
        if segment.state != SegmentState::FailedReversalOwed
            || segment.kind == OperationKind::Deposit
        {
            return Err(ReversalError::NotOwed);
        }
        let (transaction, operation) = parts
            .segments
            .sent(at.order, at.segment)
            .ok_or(ReversalError::Unknown)?;
        let (provider, asset, amount) = moved(operation).ok_or(ReversalError::NotOwed)?;
        let owing = Owing {
            id: format!("{}/{}", at.order.as_str(), at.segment.as_str()),
            provider: Id::new(provider).ok_or(ReversalError::Id("a provider"))?,
            transaction: transaction.clone(),
            asset: asset.to_owned(),
            amount: amount.to_owned(),
        };
        match parts.catalogue.owed_mut().owe(
            &owing.id,
            owing.provider.as_str(),
            &owing.asset,
            amount.parse().map_err(|_| ReversalError::Id("an amount"))?,
        ) {
            Ok(()) | Err(OwedError::DuplicateOwed(_)) => {}
            Err(other) => return Err(ReversalError::Owed(other)),
        }
        let reversal = self.reversal(at, &owing.provider);
        reversal.owing = Some(owing.clone());
        Ok(owing)
    }

    /// Asks the origin reserve whether the credit of `at`'s reversal arrived, and completes the reversal on its answer
    /// where it counts (see the module's docs). `at` is a segment that owes its reversal, recorded owed first if it
    /// isn't yet, or the settled withdrawal of a complete part, whose undoing marks the part failed.
    pub fn confirm_reversal(
        &mut self,
        parts: &mut Parts<'_>,
        asking: &mut Asking<'_>,
        at: At<'_>,
    ) -> Result<Confirmation, ReversalError> {
        if let Some(done) = self.completed(at.order, at.segment) {
            return Ok(Confirmation::Completed(done.clone()));
        }
        self.refuse_closed(at)?;
        let target = self.target(parts, at)?;
        let Some(confirmer) = target.confirmer.as_ref() else {
            return Err(ReversalError::NoReserveAtNode);
        };
        // A module the operator publishes is heard only by a release of it in force in the log: with none, its word
        // would be no one's, so it isn't asked, and the reversal stays owed, saying why (`T-020-57`).
        if parts
            .catalogue
            .publishers()
            .published_by_operator(confirmer.as_str())
            && self
                .release_keys
                .get(confirmer.as_str())
                .is_none_or(Vec::is_empty)
        {
            return Err(ReversalError::HolderNotInForce(confirmer.clone()));
        }
        let at_key = key(at.order, at.segment);
        // A completion built already is appended as built, its question spent.
        if self
            .reversals
            .get(&at_key)
            .is_some_and(|r| r.completion.is_some())
        {
            return self.complete(parts, at).map(Confirmation::Completed);
        }
        let now = asks::seconds(&journal::now(parts.clock)?);
        if self
            .reversals
            .get(&at_key)
            .is_none_or(|r| r.question.is_none())
        {
            // On the cadence and up to the cap, counted from the log (`asks`): never pressed on every tick.
            if !self.confirm_due(at.order, at.segment, now) {
                return Err(
                    if self.confirmations_asked(at.order, at.segment) >= MAX_REVERSAL_TRIES {
                        ReversalError::TriedEnough
                    } else {
                        ReversalError::NotDue
                    },
                );
            }
            // A reversal back into a held public node is asked only on its network's record of the value back in the
            // holding account, read through the network's reader in this pass and handed to the account by the
            // deployment: the account confirms on that reading, never on a record of its own (`T-020-60` (6)).
            let returned = if target.held_public {
                // The movement back is the reversal's own: the last ask the failed provider was sent that didn't fail,
                // under its own transaction, never the forward segment's (the review of round 1, L3).
                let under = self.reversals.get(&at_key).and_then(|r| {
                    r.sent
                        .iter()
                        .rev()
                        .find(|s| !s.failed())
                        .map(|s| (s.transaction.clone(), reported_return(s)))
                });
                // The holding account's address on the node's network, as the catalogue registers it (`T-031-09`):
                // what the movement back reaches.
                let address = target
                    .node
                    .as_deref()
                    .and_then(|node| parts.catalogue.holding_in_force(node))
                    .and_then(|account| account.address.as_deref())
                    .and_then(Id::new);
                let returned =
                    match under
                        .ok_or(NotCounted::NotReturned)
                        .and_then(|(under, reported)| {
                            let back = Back {
                                under: &under,
                                address: address.as_ref().ok_or(NotCounted::NotReturned)?,
                                reported,
                            };
                            read_return(asking.records, asking.closing, &target, &back)
                        }) {
                        Ok(returned) => returned,
                        Err(why) => {
                            return Ok(Confirmation::NotCompleted {
                                statement: None,
                                why,
                            });
                        }
                    };
                let kept = asking.providers.keep_reading(
                    confirmer,
                    &format!("{READING_PREFIX}{}", target.transaction.as_str()),
                    &reading_text(&target, &returned, confirmer),
                );
                if !kept {
                    return Ok(Confirmation::NotCompleted {
                        statement: None,
                        why: NotCounted::ReadingNotKept,
                    });
                }
                Some(returned)
            } else {
                None
            };
            let question = self.question(parts, asking, at, &target)?;
            let reversal = self.reversal(at, &target.provider);
            reversal.question = Some(question);
            reversal.returned = returned;
        }
        let reversal = self
            .reversals
            .get_mut(&at_key)
            .ok_or(ReversalError::Unknown)?;
        let question = reversal.question.as_mut().ok_or(ReversalError::Unknown)?;
        // Appended before it is sent, so the log binds its answer to the order and segment before the answer exists.
        question.question.append_question(parts.log)?;
        if !question.sent {
            question.answer = asking.providers.ask(&question.origin, &question.bytes);
            question.sent = true;
            reversal.confirms.note(now);
        }
        let Some(answer) = question.answer.clone() else {
            reversal.question = None;
            return Ok(Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::Unanswered,
            });
        };
        if question.answer_step.is_none() {
            let presenter =
                journal::provider_maker(parts.catalogue, parts.operator, &question.origin);
            let maker = journal::claimed_by(parts.catalogue, parts.operator, &answer, &presenter);
            let about = About {
                order: Some(at.order.clone()),
                segment: Some(at.segment.clone()),
                transaction: Some(question.transaction.clone()),
                node: None,
            };
            match journal::stated(
                parts.evidence,
                parts.clock,
                &answer,
                maker,
                &presenter,
                about,
            ) {
                Ok(entry) => question.answer_step = Some(Step::new(entry)),
                Err(ReversalError::Unrecordable) => {
                    // Nothing can be kept of it: the question is spent, and the next call asks again.
                    reversal.question = None;
                    return Ok(Confirmation::NotCompleted {
                        statement: None,
                        why: NotCounted::Unreadable,
                    });
                }
                Err(other) => return Err(other),
            }
        }
        let statement = question
            .answer_step
            .as_mut()
            .ok_or(ReversalError::Unknown)?
            .append(parts.log)?;
        let transaction = question.transaction.clone();
        let reversed = target.reversed();
        let judged = judge::judge(
            parts.catalogue,
            &self.release_keys,
            parts.clock.now().floor(),
            parts.segments.began_of(reversed.transaction).as_ref(),
            &reversed,
            Some(&transaction),
            &answer,
        );
        let whose = match judged {
            Ok(whose) => whose,
            Err(why) => {
                // Kept, and spent: the next call asks again, under a fresh transaction.
                reversal.question = None;
                return Ok(Confirmation::NotCompleted {
                    statement: Some(statement),
                    why,
                });
            }
        };
        reversal.question = None;
        let movement = reversal.returned.take().as_ref().and_then(public_movement);
        let completion = Self::completion(parts, at, whose, statement, movement)?;
        self.reversals
            .get_mut(&at_key)
            .ok_or(ReversalError::Unknown)?
            .completion = Some(completion);
        self.complete(parts, at).map(Confirmation::Completed)
    }

    /// Keeps `bytes`, a statement about `at`'s reversal or its undone start that answers no question of Core's, as
    /// its maker's stated entry about the order and segment, once, and says why it completes nothing (see the
    /// module's docs). `presented_by` is who handed it to Core, as external authentication established it: the entry
    /// names it as the relay where it isn't the statement's maker (`REQ-AUD-2`).
    pub fn report(
        &mut self,
        parts: &mut Parts<'_>,
        at: At<'_>,
        bytes: &[u8],
        presented_by: &Actor,
    ) -> Result<Reported, ReversalError> {
        // A part closed by its resolution has no owed reversal for `target` to read, as after a restart: its provider
        // is the segment's, and the statement is kept and refused without judging it.
        let closed = self.closed_by(at.order, at.part).cloned();
        let (provider, target) = match &closed {
            Some(_) => {
                let followed = parts
                    .segments
                    .order(at.order)
                    .ok_or(ReversalError::Unknown)?;
                let (_, segment) = find(followed, at)?;
                let provider =
                    Id::new(segment.provider.as_str()).ok_or(ReversalError::Id("a provider"))?;
                (provider, None)
            }
            None => {
                let target = self.target(parts, at)?;
                (target.provider.clone(), Some(target))
            }
        };
        let maker = journal::maker_named(bytes).ok_or(ReversalError::Unrecordable)?;
        let reversal = self.reversal(at, &provider);
        if !reversal.reports.iter().any(|(kept, _)| kept == bytes) {
            let claimed = journal::provider_maker(parts.catalogue, parts.operator, &maker);
            let about = About {
                order: Some(at.order.clone()),
                segment: Some(at.segment.clone()),
                transaction: None,
                node: None,
            };
            let step = Step::new(journal::stated(
                parts.evidence,
                parts.clock,
                bytes,
                claimed,
                presented_by,
                about,
            )?);
            reversal.reports.push((bytes.to_vec(), step));
        }
        let (_, step) = reversal
            .reports
            .iter_mut()
            .find(|(kept, _)| kept == bytes)
            .ok_or(ReversalError::Unknown)?;
        let statement = step.append(parts.log)?;
        let Some(target) = target else {
            let entry = closed.ok_or(ReversalError::Unknown)?;
            return Ok(Reported {
                statement,
                why: NotCounted::ClosedByResolution { entry },
            });
        };
        let why = match judge::judge(
            parts.catalogue,
            &self.release_keys,
            parts.clock.now().floor(),
            parts
                .segments
                .began_of(target.reversed().transaction)
                .as_ref(),
            &target.reversed(),
            None,
            bytes,
        ) {
            Err(why) => why,
            Ok(_) => NotCounted::Unasked,
        };
        Ok(Reported { statement, why })
    }

    /// Keeps the failed provider's showing that the failure of `at` was the customer's or the operator's: its signed
    /// result for the segment's own transaction, verified as the provider's, whose `Failure.fault` names the fault,
    /// read from those bytes and never from the caller, appended as its result statement about the
    /// order, the segment and that transaction. Until the party it names accepts it, the provider carries the
    /// reversal (`REQ-ORD-11`). A later showing replaces one not yet answered; once one is accepted or disputed, the
    /// carrier stands and no other is taken (`FaultSettled`).
    pub fn show_fault(
        &mut self,
        parts: &mut Parts<'_>,
        at: At<'_>,
        bytes: &[u8],
    ) -> Result<Receipt, ReversalError> {
        let owing = self.owe(parts, at)?;
        let reversal = self.reversal(at, &owing.provider);
        if !matches!(reversal.carrier, Carrier::Provider(_))
            || reversal.showing.as_ref().is_some_and(|s| s.disputed)
        {
            return Err(ReversalError::FaultSettled);
        }
        if reversal.showing.as_ref().is_some_and(|s| s.pending) {
            return Err(ReversalError::DisputePending);
        }
        // Read by the versions the segment it reverses began under (`T-020-54`), where Core holds the segment.
        let now = parts.clock.now().floor();
        match parts.segments.began_of(&owing.transaction) {
            Some(began) => {
                parts
                    .catalogue
                    .verify_statement_under(bytes, now, &began.versions, began.at)
            }
            None => parts.catalogue.verify_statement(bytes, now),
        }
        .map_err(|_| ReversalError::Unattributable)?;
        if journal::maker_named(bytes).as_ref() != Some(&owing.provider) {
            return Err(ReversalError::NotTheProvider);
        }
        let fault = fault_shown(bytes, &owing.transaction).ok_or(ReversalError::NoFaultShown)?;
        let about = About {
            order: Some(at.order.clone()),
            segment: Some(at.segment.clone()),
            transaction: Some(owing.transaction.clone()),
            node: None,
        };
        let claimed = journal::provider_maker(parts.catalogue, parts.operator, &owing.provider);
        let reversal = self.reversal(at, &owing.provider);
        if !reversal.showings.iter().any(|(kept, _)| kept == bytes) {
            let step = Step::new(journal::stated(
                parts.evidence,
                parts.clock,
                bytes,
                claimed.clone(),
                &claimed,
                about,
            )?);
            reversal.showings.push((bytes.to_vec(), step));
        }
        let (_, step) = reversal
            .showings
            .iter_mut()
            .find(|(kept, _)| kept == bytes)
            .ok_or(ReversalError::Unknown)?;
        let receipt = step.append(parts.log)?;
        let Entry::Stated(kept) = step.entry.entry() else {
            return Err(ReversalError::Unrecordable);
        };
        let commitment = kept.commitment.clone();
        reversal.showing = Some(Showing {
            fault,
            receipt: receipt.clone(),
            commitment,
            transaction: owing.transaction.clone(),
            disputed: false,
            pending: false,
        });
        reversal.accepting = None;
        Ok(receipt)
    }

    /// The party the provider's showing names, accepting it by its act (see [`Accepting`]): it carries the reversal
    /// from then (`REQ-ORD-11`). The act and a `reversal_carrier` resting on it and on the showing are built once and
    /// appended until the log takes each; Core's carrier changes only once the log took the carrier. The customer is
    /// the order's requester's party, as the order's acceptance in the log names it ([`Reversals::follow`]), and its
    /// statement is its fault acceptance of this showing; the operator is the deployment operator's party. That the
    /// customer's session is open is policy's register's, and the log holds it (`reversal-carrier-rests-on-its-acceptance`).
    pub fn accept_fault(
        &mut self,
        parts: &mut Parts<'_>,
        actors: &mut dyn Actors,
        at: At<'_>,
        accepting: Accepting<'_>,
    ) -> Result<Carrier, ReversalError> {
        let requester = self.requesters.get(at.order.as_str()).cloned();
        // The caller is the party first: only the order's customer or the deployment's operator may accept a fault,
        // and anyone else is told so before anything of the order, its showing or its state, which tells a stranger
        // nothing of whether the order exists (`REQ-AUZ-7`).
        let by = match accepting {
            Accepting::Customer { by } | Accepting::Operator { by } => by,
        };
        if requester.as_ref() != Some(&by.party) && by.party != parts.operator.party {
            return Err(ReversalError::NotTheParty);
        }
        // The operator's act is its own command, which rests on policy's permitted decision of the login's own
        // `accept_fault` (`T-020-68`; the log holds it, `reversal-carrier-rests-on-its-acceptance`, and
        // [`command::accept_fault`] asks it first). The register of actors binds the login to the party and role it
        // states besides, as it does for the arrival filing's `listed_filer` (`T-020-62`).
        if matches!(accepting, Accepting::Operator { .. })
            && !actors.acts_for(&by.acts, &by.party, by.kind, by.role)
        {
            return Err(ReversalError::NotTheParty);
        }
        let owed = parts
            .segments
            .order(at.order)
            .and_then(|o| find(o, at).ok())
            .is_some_and(|(_, s)| s.state == SegmentState::FailedReversalOwed);
        let reversal = self
            .reversals
            .get_mut(&key(at.order, at.segment))
            .ok_or(ReversalError::NoShowing)?;
        let showing = reversal
            .showing
            .as_ref()
            .filter(|s| !s.disputed)
            .ok_or(ReversalError::NoShowing)?
            .clone();
        if showing.pending {
            return Err(ReversalError::DisputePending);
        }
        if !owed {
            return Err(ReversalError::NotOwed);
        }
        let carries = party_of(showing.fault, by)?;
        let party_ok = match carries {
            Carrier::Customer => requester.as_ref() == Some(&by.party),
            Carrier::Operator => by.party == parts.operator.party,
            _ => false,
        };
        if !party_ok {
            return Err(ReversalError::NotTheParty);
        }
        // The customer's act is its decision: policy's, permitted, a request of the customer's own for this showing,
        // as Core's own history holds it. Anything else is no acceptance, a refused decision included: the log holds
        // none that is permitted.
        let decided = match accepting {
            Accepting::Customer { by } => Some(
                self.faults
                    .get(at.order.as_str())
                    .and_then(|held| {
                        held.iter().rev().find(|(_, request)| {
                            matches!(
                                &request.action,
                                Action::AcceptFault { order, segment, showing: named, .. }
                                    if order == at.order
                                        && segment == at.segment
                                        && named.transaction == showing.transaction
                                        && named.commitment == showing.commitment
                            ) && request.caller == *by
                        })
                    })
                    .map(|(receipt, _)| receipt.clone())
                    .ok_or(ReversalError::NotAnAcceptance)?,
            ),
            Accepting::Operator { .. } => None,
        };
        // A kept acceptance by another actor, nothing of its act taken yet, gives way to this one.
        if reversal
            .accepting
            .as_ref()
            .is_some_and(|a| a.act.receipt().is_none() && a.by != *by)
        {
            reversal.accepting = None;
        }
        if reversal.accepting.is_none() {
            let act = match accepting {
                Accepting::Customer { .. } => {
                    Act::Decided(decided.clone().ok_or(ReversalError::NotAnAcceptance)?)
                }
                Accepting::Operator { by } => Act::Command(Box::new(Step::new(journal::recorded(
                    parts.clock,
                    by,
                    What::Command {
                        command: OperatorCommand::AcceptFault,
                        order: Some(at.order.clone()),
                        subject: Some(at.segment.clone()),
                    },
                    Outcome::Done {},
                )?))),
            };
            reversal.accepting = Some(Accepted {
                by: by.clone(),
                act,
                carrier: None,
                carries: carries.clone(),
            });
        }
        let accepted = reversal.accepting.as_mut().ok_or(ReversalError::Unknown)?;
        let acted = match &mut accepted.act {
            Act::Decided(receipt) => receipt.clone(),
            Act::Command(step) => match step.append(parts.log) {
                Ok(receipt) => receipt,
                Err(AppendFailure::Unavailable) => return Err(AppendFailure::Unavailable.into()),
                Err(refused) => {
                    reversal.accepting = None;
                    return Err(refused.into());
                }
            },
        };
        if accepted.carrier.is_none() {
            let carrier = match accepted.carries {
                Carrier::Customer => Carries::Customer,
                _ => Carries::Operator,
            };
            accepted.carrier = Some(Step::new(journal::verified(
                parts.clock,
                parts.core,
                What::ReversalCarrier {
                    order: at.order.clone(),
                    segment: at.segment.clone(),
                    carrier,
                    showing: Some(showing.receipt.clone()),
                    accepted_by: Some(accepted.by.clone()),
                    accepted_with: Some(acted),
                },
            )?));
        }
        let step = accepted.carrier.as_mut().ok_or(ReversalError::Unknown)?;
        match step.append(parts.log) {
            Ok(_) => {}
            Err(AppendFailure::Unavailable) => return Err(AppendFailure::Unavailable.into()),
            Err(refused) => {
                reversal.accepting = None;
                return Err(refused.into());
            }
        }
        let carries = accepted.carries.clone();
        reversal.carrier = carries.clone();
        reversal.showing = None;
        reversal.accepting = None;
        Ok(carries)
    }

    /// The party the provider's showing names, `by`, disputing it, as policy decides its `dispute_fault`, which this
    /// asks first, before anything of the order: on the permit the part is declared stuck, `dispute`, through the
    /// stuck orders, and resolved in their two steps (`REQ-ORD-11`, `REQ-AUZ-4`). The provider carries the reversal
    /// until then. There is no other way to it: the log refuses a dispute's declaration no permitted decision is behind
    /// (`dispute-rests-on-a-permitted-dispute`, `T-020-68`), and the stuck orders' declaration is visible in this crate
    /// alone, reached from here once the permit is taken, which the source scan's rule 4 holds (`T-020-69`).
    ///
    /// # Errors
    ///
    /// [`ReversalError::NotPermitted`] where policy refuses it, [`ReversalError::NotAnAcceptance`] where it couldn't
    /// decide; otherwise why the dispute can't be declared.
    pub fn dispute(
        &mut self,
        parts: &mut Parts<'_>,
        decisions: &mut dyn Decisions,
        stuck: &mut Stuck,
        at: At<'_>,
        by: &Actor,
    ) -> Result<Receipt, ReversalError> {
        // Asked here, in this function's own body, so the scan's rule 4 sees the permit taken before the declaration.
        let request = decision_request(
            parts,
            by,
            Action::DisputeFault {
                order: at.order.clone(),
                segment: at.segment.clone(),
            },
        )?;
        let decision = decisions
            .decide(&request)
            .map_err(|_| ReversalError::NotAnAcceptance)?;
        let Some(_permit) = decision.permit() else {
            return Err(ReversalError::NotPermitted(decision.outcome));
        };
        let permitted = request.request;
        let reversal = self
            .reversals
            .get_mut(&key(at.order, at.segment))
            .ok_or(ReversalError::NoShowing)?;
        let showing = reversal.showing.as_ref().ok_or(ReversalError::NoShowing)?;
        if showing.disputed {
            return Err(ReversalError::FaultSettled);
        }
        party_of(showing.fault, by)?;
        let mut stuck_parts = stuck::Parts {
            clock: parts.clock,
            log: &mut *parts.log,
            fresh: &mut *parts.fresh,
            issued: parts.issued,
            segments: &mut *parts.segments,
            exposures: &mut *parts.exposures,
        };
        let declared =
            stuck.declare_dispute(&mut stuck_parts, at.order, at.part, parts.core, &permitted);
        if let Some(showing) = self
            .reversals
            .get_mut(&key(at.order, at.segment))
            .and_then(|r| r.showing.as_mut())
        {
            match &declared {
                Ok(_) => {
                    showing.disputed = true;
                    showing.pending = false;
                }
                // Kept by the stuck orders, to append as built: the dispute stands, waiting on the log.
                Err(StuckError::Append(AppendFailure::Unavailable)) => showing.pending = true,
                // Refused, nothing kept: the showing stays open.
                Err(_) => showing.pending = false,
            }
        }
        Ok(declared.map_err(ReversalError::Stuck)?.receipt)
    }

    /// Ends `order` without completing, on `by`'s request, as policy decides its `end_order`, which this asks first,
    /// before anything of the order (see the module's docs): only while a part of it hasn't passed its first segment,
    /// and none of such a part's segments moves value. The `end_requested` input is built on the permit and appended in
    /// the same step, with nothing between; then the order Core follows takes it, and no segment of an ended part is
    /// handed over ([`crate::segments::SegmentsError::Ended`]). There is no other way to it: the log refuses an
    /// `end_requested` no permitted decision is behind (`end-requested-rests-on-a-permitted-end`, `T-020-68`), and one
    /// whose permit isn't the order's latest decision, effect or input (its `latest`, R-STALE-END, `T-020-69`).
    ///
    /// An end kept from an earlier call the log couldn't take is appended first, as built: where the log took it
    /// already, its answer lost, the log answers its receipt. Otherwise the log refuses it, since this call's own
    /// decision now follows its permit, and the end is built again on this call's permit.
    ///
    /// # Errors
    ///
    /// [`ReversalError::NotPermitted`] where policy refuses it, [`ReversalError::NotAnAcceptance`] where it couldn't
    /// decide; otherwise why the order can't end now.
    pub fn end(
        &mut self,
        parts: &mut Parts<'_>,
        decisions: &mut dyn Decisions,
        order: &Id,
        by: &Actor,
    ) -> Result<Receipt, ReversalError> {
        let permitted = decided(
            parts,
            decisions,
            by,
            Action::EndOrder {
                order: order.clone(),
            },
        )?;
        if self
            .ends
            .get(order.as_str())
            .is_some_and(|(step, _)| step.receipt.is_none())
        {
            match self.record_end(parts, order) {
                // Refused, and dropped: built again below, on this call's permit.
                Err(ReversalError::Append(AppendFailure::Refused(_))) => {}
                kept => return kept,
            }
        }
        if !self.ends.contains_key(order.as_str()) {
            if let Some(moving) = in_motion(parts.segments, order)? {
                return Err(ReversalError::InMotion(moving));
            }
            // Bound to this decision alone: its request id is the input's record id (the review of #359).
            let mut input = input(parts, order, None, None, Observed::EndRequested {})?;
            input.record_id =
                stm::RecordId::new(permitted.as_str()).ok_or(ReversalError::Id("a record id"))?;
            let entry = journal::verified(
                parts.clock,
                parts.core,
                What::Input {
                    input: input.clone(),
                },
            )?;
            self.ends
                .insert(order.as_str().to_owned(), (Step::new(entry), input));
        }
        self.record_end(parts, order)
    }

    /// Records that `order`, complete, was returned: `bytes`, its destination reserve's report, kept as its stated
    /// entry about the order, and an `afterwards` of `returned` resting on it. The order stays complete
    /// (`REQ-ORD-31`).
    pub fn returned(
        &mut self,
        parts: &mut Parts<'_>,
        order: &Id,
        bytes: &[u8],
    ) -> Result<Afterward, ReversalError> {
        let followed = parts.segments.order(order).ok_or(ReversalError::Unknown)?;
        if followed.state != OrderState::Complete {
            return Err(ReversalError::NotComplete);
        }
        let destinations: Vec<Id> = followed
            .parts
            .iter()
            .filter_map(|p| p.segments.last())
            .filter(|s| s.kind == OperationKind::Deposit)
            .filter_map(|s| Id::new(s.provider.as_str()))
            .collect();
        self.after(
            parts,
            order,
            bytes,
            Afterwards::Returned,
            &destinations,
            ReversalError::NotTheDestination,
        )
    }

    /// Records an origin approval that arrived after `order` ended: `bytes`, its origin reserve's statement, kept as
    /// its stated entry about the order, and an `afterwards` of `late_approval` resting on it. It starts nothing
    /// (`REQ-ORD-25`).
    pub fn late_approval(
        &mut self,
        parts: &mut Parts<'_>,
        order: &Id,
        bytes: &[u8],
    ) -> Result<Afterward, ReversalError> {
        let followed = parts.segments.order(order).ok_or(ReversalError::Unknown)?;
        if !stm::rules::is_ended(followed.state) {
            return Err(ReversalError::NotEnded);
        }
        let origins: Vec<Id> = followed
            .parts
            .iter()
            .filter_map(|p| origin_of(p).ok())
            .collect();
        self.after(
            parts,
            order,
            bytes,
            Afterwards::LateApproval,
            &origins,
            ReversalError::NotTheOriginReserve,
        )
    }

    /// What came after `order` ended, for `reader`, once policy allows its read of the order; the check is recorded
    /// either way (`REQ-ORD-25`, `REQ-AUZ-7`). A refused reader is told [`StatusError::NotReadable`] alone.
    pub fn seen(
        &self,
        reads: &mut dyn Reads,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        reader: &Actor,
        permission: Option<&Id>,
        order: &Id,
    ) -> Result<Vec<Afterward>, StatusError> {
        let at = journal::now(clock).map_err(StatusError::Append)?;
        let answer = reads
            .check_read(&ReadCheck {
                request: fresh.id(),
                reader: reader.clone(),
                reads: rutent_contracts::core_internal::Reads::Order {
                    order: order.clone(),
                },
                permission: permission.cloned(),
                at,
            })
            .map_err(StatusError::Append)?;
        // A refused reader is told one bare refusal, whatever policy's reason, which stays in the log: no answer
        // tells it whether the order exists (`REQ-AUZ-7`, as `Segments::status`).
        if !matches!(answer.outcome, ReadOutcome::Allowed {}) {
            return Err(StatusError::NotReadable);
        }
        Ok(self
            .afterwards
            .get(order.as_str())
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(Afterward {
                    order: order.clone(),
                    event: a.event,
                    maker: a.maker.clone(),
                    statement: a.statement.receipt.clone()?,
                    receipt: a.entry.as_ref()?.receipt.clone()?,
                })
            })
            .collect())
    }

    /// Keeps `bytes`, a provider's result about `at` arriving after the segment's answer was taken, as its maker's
    /// stated entry about the segment and, where it names it, the transaction the segment ran under; once, moving
    /// nothing (`REQ-STM-6`, `AC-5`). `presented_by` is who handed it to Core, named as the relay where it isn't
    /// the maker.
    pub fn later(
        &mut self,
        parts: &mut Parts<'_>,
        at: At<'_>,
        bytes: &[u8],
        presented_by: &Actor,
    ) -> Result<Receipt, ReversalError> {
        let (transaction, _) = parts
            .segments
            .sent(at.order, at.segment)
            .ok_or(ReversalError::Unknown)?;
        let transaction = transaction.clone();
        if !parts.segments.answered(at.order, at.segment) {
            return Err(ReversalError::NotAnswered);
        }
        let at_key = key(at.order, at.segment);
        // Held only where the maker is the segment's provider, on both sides: another provider's answer of the same body
        // is not the provider's result (`REQ-AUD-2`, `INV-4`).
        let provider = {
            let followed = parts
                .segments
                .order(at.order)
                .ok_or(ReversalError::Unknown)?;
            find(followed, at)?.1.provider.as_str().to_owned()
        };
        let from_provider =
            |b: &[u8]| journal::maker_named(b).is_some_and(|m| m.as_str() == provider);
        let body = body_of(bytes);
        // The same result held, not a second: a statement whose body and shape are one already kept (it may be made at
        // another time and signed again) is that entry only where the log has taken the one kept as verified. A copy
        // that verifies joins no other: one unverified, unwritten, being stated again or not read from the log yet may
        // never be verified, so the copy is kept beside it, once for each state of the catalogue and of the log's keys
        // ([`Reversals::kept_state`]). The same bytes are one entry, and so are two that don't verify.
        // One whose body differs is kept beside it, a further statement that moves nothing, whatever it says, so a
        // contradiction is on the log (`REQ-AUD-2`, `REQ-AUD-5`, `T-020-47`).
        let state = self.kept_state(parts);
        let (found, beside) = {
            let verifies = verifier(parts, &transaction)(bytes);
            let kept = self.later.get(&at_key).map_or(&[][..], Vec::as_slice);
            let marks = self.standing.get(&at_key);
            let mark = |b: &[u8]| marks.and_then(|m| m.get(b));
            let same = |b: &[u8]| {
                body.is_some()
                    && from_provider(bytes)
                    && from_provider(b)
                    && body_of(b) == body
                    && shape_of(b) == shape_of(bytes)
            };
            let found = kept
                .iter()
                .position(|(b, _)| same(b) && mark(b).is_some_and(|m| m.logged == Some(true)))
                .or_else(|| kept.iter().position(|(b, _)| b == bytes))
                .or_else(|| {
                    kept.iter().position(|(b, _)| {
                        same(b) && (!verifies || mark(b).is_some_and(|m| m.beside == Some(state)))
                    })
                });
            let beside = found.is_none() && verifies && kept.iter().any(|(b, _)| same(b));
            (found, beside)
        };
        let index = match found {
            Some(index) => index,
            None => {
                let maker = journal::maker_named(bytes).ok_or(ReversalError::Unrecordable)?;
                let names = serde_json::from_slice::<Statement<ResultBody>>(bytes)
                    .ok()
                    .and_then(|s| serde_json::to_value(&s.statement).ok())
                    .is_some_and(|body| body["transaction"] == transaction.as_str());
                let about = About {
                    order: Some(at.order.clone()),
                    segment: Some(at.segment.clone()),
                    transaction: names.then(|| transaction.clone()),
                    node: None,
                };
                let claimed = journal::provider_maker(parts.catalogue, parts.operator, &maker);
                let step = Step::new(journal::stated(
                    parts.evidence,
                    parts.clock,
                    bytes,
                    claimed,
                    presented_by,
                    about,
                )?);
                if beside {
                    let mark = self
                        .standing
                        .entry(at_key.clone())
                        .or_default()
                        .entry(bytes.to_vec())
                        .or_default();
                    mark.beside = Some(state);
                }
                let kept = self.later.entry(at_key.clone()).or_default();
                kept.push((bytes.to_vec(), step));
                kept.len() - 1
            }
        };
        self.note_verified_here(parts, &at_key, index, &transaction, &provider);
        // Once nothing waits for the move, what arrives is kept and not stated again.
        if !parts.segments.nothing_waits(at.order, at.part, at.segment)
            && let Some(receipt) = self.restate(parts, &at_key, index)?
        {
            return Ok(receipt);
        }
        let (_, step) = self
            .later
            .get_mut(&at_key)
            .and_then(|kept| kept.get_mut(index))
            .ok_or(ReversalError::Unknown)?;
        Ok(step.append(parts.log)?)
    }

    /// Marks the statement kept at `index` of the move where Core itself verifies it now: its own verification, and no
    /// other, sets the mark, which stands while Core runs.
    fn note_verified_here(
        &mut self,
        parts: &Parts<'_>,
        at_key: &(String, String),
        index: usize,
        transaction: &Id,
        provider: &str,
    ) {
        let Some((bytes, _)) = self.later.get(at_key).and_then(|kept| kept.get(index)) else {
            return;
        };
        if journal::maker_named(bytes).is_some_and(|m| m.as_str() == provider)
            && verifier(parts, transaction)(bytes)
        {
            self.standing
                .entry(at_key.clone())
                .or_default()
                .entry(bytes.clone())
                .or_default()
                .here = true;
        }
    }

    /// What an attempt to state again, and a copy kept beside another, are counted once under: the catalogue's state,
    /// by which Core verifies, and how many entries the log holds that change what it verifies, since the log may take
    /// a key later than the catalogue did.
    fn kept_state(&self, parts: &Parts<'_>) -> (u64, usize) {
        (parts.catalogue.revision(), self.log_changes)
    }

    /// States the statement kept at `index` of the move again, in a new entry, where the log took it unverified and
    /// Core verified it since: once for each state ([`Reversals::kept_state`]), so a log that keeps taking it
    /// unverified is asked again only when that changes. The earlier entry stays in the log.
    fn restate(
        &mut self,
        parts: &mut Parts<'_>,
        at_key: &(String, String),
        index: usize,
    ) -> Result<Option<Receipt>, ReversalError> {
        use rutent_contracts::core_internal::Attribution;
        use rutent_contracts::core_internal::calls::GeneralEntry;
        let state = self.kept_state(parts);
        let Some((bytes, step)) = self
            .later
            .get_mut(at_key)
            .and_then(|kept| kept.get_mut(index))
        else {
            return Ok(None);
        };
        let Some(mark) = self
            .standing
            .get_mut(at_key)
            .and_then(|marks| marks.get_mut(bytes.as_slice()))
        else {
            return Ok(None);
        };
        if mark.logged != Some(false) || !mark.here || mark.tried == Some(state) {
            return Ok(None);
        }
        let Entry::Stated(mut again) = step.entry.entry().clone() else {
            return Ok(None);
        };
        // Built once: one the log couldn't take now is tried again as it is.
        if mark.again.is_none() {
            again.attribution = Attribution::Unverified {
                claimed_by: again.attribution.maker().clone(),
            };
            again.received_at = journal::now(parts.clock)?;
            again.commitment = parts.evidence.keep(bytes)?.commitment;
            let entry =
                GeneralEntry::try_from(Entry::Stated(again)).map_err(AppendFailure::Refused)?;
            mark.again = Some(Step::new(entry));
        }
        let Some(next) = mark.again.as_mut() else {
            return Ok(None);
        };
        let receipt = next.append(parts.log)?;
        *step = next.clone();
        mark.again = None;
        mark.tried = Some(state);
        // What the log made of it is read from its history ([`Reversals::follow`]).
        mark.logged = None;
        Ok(Some(receipt))
    }

    /// Before a round reads the move's statements: each the log took unverified that Core verifies now is stated again
    /// ([`Reversals::restate`]). Answers those that were, with their new receipts.
    pub(crate) fn restate_unverified(
        &mut self,
        parts: &mut Parts<'_>,
        at: At<'_>,
    ) -> Vec<(Vec<u8>, Receipt)> {
        let at_key = key(at.order, at.segment);
        let Some((transaction, _)) = parts.segments.sent(at.order, at.segment) else {
            return Vec::new();
        };
        let transaction = transaction.clone();
        let Some(provider) = parts
            .segments
            .order(at.order)
            .and_then(|followed| find(followed, at).ok())
            .map(|(_, segment)| segment.provider.as_str().to_owned())
        else {
            return Vec::new();
        };
        let mut restated = Vec::new();
        for index in 0..self.later.get(&at_key).map_or(0, Vec::len) {
            let unverified = self.later[&at_key]
                .get(index)
                .and_then(|(b, _)| self.standing.get(&at_key)?.get(b))
                .is_some_and(|m| m.logged == Some(false));
            if !unverified {
                continue;
            }
            self.note_verified_here(parts, &at_key, index, &transaction, &provider);
            // Only one that verifies now: the mark of one verified earlier states nothing again.
            let verifies_now = self.later[&at_key]
                .get(index)
                .is_some_and(|(b, _)| verifier(parts, &transaction)(b));
            if !verifies_now {
                continue;
            }
            // One the log can't take now waits for the next round.
            if let Ok(Some(receipt)) = self.restate(parts, &at_key, index) {
                restated.push((self.later[&at_key][index].0.clone(), receipt));
            }
        }
        restated
    }

    /// Marks each statement kept of the move that Core verifies now, as a late delivery or a round would: a
    /// confirmation judges them too, and what it verified holds after the key is retired.
    pub(crate) fn note_verified(&mut self, parts: &Parts<'_>, at: At<'_>) {
        let at_key = key(at.order, at.segment);
        let Some((transaction, _)) = parts.segments.sent(at.order, at.segment) else {
            return;
        };
        let transaction = transaction.clone();
        let Some(provider) = parts
            .segments
            .order(at.order)
            .and_then(|followed| find(followed, at).ok())
            .map(|(_, segment)| segment.provider.as_str().to_owned())
        else {
            return;
        };
        for index in 0..self.later.get(&at_key).map_or(0, Vec::len) {
            self.note_verified_here(parts, &at_key, index, &transaction, &provider);
        }
    }

    /// Whether Core itself verified the statement `bytes` kept of the move, while running.
    pub(crate) fn verified_here(&self, order: &Id, segment: &Id, bytes: &[u8]) -> bool {
        self.standing
            .get(&key(order, segment))
            .and_then(|marks| marks.get(bytes))
            .is_some_and(|m| m.here)
    }

    // ---------------------------------------------------------------------------------------------------------------

    /// The reversal of `at`, made if it isn't kept yet, its provider carrying it.
    fn reversal(&mut self, at: At<'_>, provider: &Id) -> &mut Reversal {
        self.reversal_of(at.order, at.segment, provider)
    }

    /// The reversal of `segment` of `order`, which `provider` failed: followed from here on, with what the log held of
    /// it before Core followed it (its confirmations and its carrier, [`Reversals::rebuild_asks`]).
    fn reversal_of(&mut self, order: &Id, segment: &Id, provider: &Id) -> &mut Reversal {
        let at_key = key(order, segment);
        let confirms = self.pending_confirms.remove(&at_key).unwrap_or_default();
        let carrier = self.pending_carriers.remove(&at_key).map_or_else(
            || Carrier::Provider(provider.clone()),
            |c| asks::carried_by(&c, provider),
        );
        self.reversals.entry(at_key).or_insert_with(|| Reversal {
            provider: provider.clone(),
            owing: None,
            carrier,
            question: None,
            completion: None,
            completed: None,
            reports: Vec::new(),
            showings: Vec::new(),
            accepting: None,
            asking: None,
            showing: None,
            sent: Vec::new(),
            resolving: None,
            carried_on: false,
            confirms,
            returned: None,
        })
    }

    /// What `at` reverses, from Core's records: a segment that owes its reversal, recorded owed first, or the settled
    /// withdrawal of a complete part.
    fn target(&mut self, parts: &mut Parts<'_>, at: At<'_>) -> Result<Target, ReversalError> {
        let followed = parts
            .segments
            .order(at.order)
            .ok_or(ReversalError::Unknown)?;
        let (part, segment) = find(followed, at)?;
        // A route handed on starts from the holding account where the value sits, which counts as its origin reserve
        // (`REQ-ORD-16`, `REQ-ORD-43`): the module the operator registered as the account of the node its first move
        // leaves (`T-020-57`).
        let handed_on = handed_on_holder(&self.holders, at.order, followed, part);
        let origin = match origin_of(part) {
            Ok(origin) => origin,
            Err(none) => handed_on.clone().ok_or(none)?,
        };
        let start = part.segments.first().is_some_and(|s| {
            s.segment_id.as_str() == at.segment.as_str() && s.kind == OperationKind::Withdrawal
        });
        let (start, failed) = (
            start && segment.state == SegmentState::Settled && !stm::rules::is_ended(part.state),
            segment.state == SegmentState::FailedReversalOwed,
        );
        let start = start || {
            // A complete part's start too: complete is an ending the state machine lets an undone start leave.
            part.state == OrderState::Complete
                && segment.state == SegmentState::Settled
                && part.segments.first().is_some_and(|s| {
                    s.segment_id.as_str() == at.segment.as_str()
                        && s.kind == OperationKind::Withdrawal
                })
        };
        let provider = Id::new(segment.provider.as_str()).ok_or(ReversalError::Id("a provider"))?;
        let node = inner_node(segment);
        let at_node = part
            .segments
            .first()
            .is_some_and(|withdrawal| starts_where_withdrawn(withdrawal, segment));
        if start {
            // An open part's start is undone only once no value of the part is in motion
            // (`part-waits-for-value-in-motion`): a later segment handed over, or failed owing its reversal.
            if part.state != OrderState::Complete
                && let Some(moving) = part_in_motion(parts.segments, at.order, part)?
            {
                return Err(ReversalError::InMotion(moving));
            }
            let (transaction, operation) = parts
                .segments
                .sent(at.order, at.segment)
                .ok_or(ReversalError::Unknown)?;
            let (_, asset, amount) = moved(operation).ok_or(ReversalError::NotOwed)?;
            let target = Target {
                provider: provider.clone(),
                node: inner_node(segment),
                confirmer: Some(origin.clone()),
                origin,
                held_public: false,
                transaction: transaction.clone(),
                asset: asset.to_owned(),
                amount: amount.to_owned(),
            };
            let reversal = self.reversal(at, &provider);
            if reversal.completion.is_none() && reversal.completed.is_none() {
                reversal.carrier = Carrier::OriginReserve(target.origin.clone());
            }
            return Ok(target);
        }
        let done = self.completed(at.order, at.segment).is_some()
            || self
                .reversals
                .get(&key(at.order, at.segment))
                .is_some_and(|r| r.completion.is_some());
        if !failed && !done {
            return Err(ReversalError::NotOwed);
        }
        // The origin reserve can show the value back only at its own node: the one the withdrawal took it to. At a
        // later inner node the party is that node's holding account, where it is the provider that delivered the
        // value there and isn't the one that failed (`later_confirmer`), and nobody otherwise.
        // A handed-on route's first move left the held node: its holding account, the route's starting reserve, is the
        // party the value is back with, and it isn't the provider that failed (`T-020-57`).
        let first_of_handed_on = handed_on.is_some()
            && part
                .segments
                .first()
                .is_some_and(|first| first.segment_id == segment.segment_id);
        let confirmer = if at_node {
            Some(origin.clone())
        } else if first_of_handed_on {
            Some(origin.clone()).filter(|origin| *origin != provider)
        } else {
            later_confirmer(parts.catalogue, part, segment, &provider)
        };
        let owing = match self.owing(at.order, at.segment) {
            Some(owing) => owing.clone(),
            None => self.owe(parts, at)?,
        };
        let held_public = first_of_handed_on
            && !at_node
            && node
                .as_deref()
                .is_some_and(|node| parts.catalogue.nodes().is_public(node));
        Ok(Target {
            provider: owing.provider,
            node,
            origin,
            confirmer,
            held_public,
            transaction: owing.transaction,
            asset: owing.asset,
            amount: owing.amount,
        })
    }

    /// Core's question to the origin reserve about `target`'s credit, built and kept: signed, its bytes kept, its
    /// stated entry built about the order, the segment and the question's own fresh transaction.
    fn question(
        &mut self,
        parts: &mut Parts<'_>,
        asking: &mut Asking<'_>,
        at: At<'_>,
        target: &Target,
    ) -> Result<Question, ReversalError> {
        let confirmer = target
            .confirmer
            .clone()
            .ok_or(ReversalError::NoReserveAtNode)?;
        let transaction = parts
            .segments
            .claim_transaction(parts.fresh, parts.issued)
            .map_err(|_| ReversalError::Fresh)?;
        let operation = ProviderOperation::ReversalConfirmation(ReversalConfirmationRequest {
            transaction: transaction.as_str().to_owned(),
            provider: confirmer.as_str().to_owned(),
            segment: target.transaction.as_str().to_owned(),
            asset: target.asset.clone(),
            amount: target.amount.clone(),
        });
        let bytes = sign(parts, asking, operation)?;
        let about = About {
            order: Some(at.order.clone()),
            segment: Some(at.segment.clone()),
            transaction: Some(transaction.clone()),
            node: None,
        };
        let question = Step::new(journal::stated(
            parts.evidence,
            parts.clock,
            &bytes,
            parts.operator.clone(),
            parts.operator,
            about,
        )?);
        Ok(Question {
            transaction,
            origin: confirmer,
            bytes,
            question,
            sent: false,
            answer: None,
            answer_step: None,
        })
    }

    /// The completion of `at`'s reversal on `whose` word, at `statement`: its `evidence` and its `reversal_completed`,
    /// built once, the input checked against the order as it stands.
    fn completion(
        parts: &mut Parts<'_>,
        at: At<'_>,
        whose: Whose,
        statement: Receipt,
        movement: Option<PublicMovement>,
    ) -> Result<Completion, ReversalError> {
        let evidence_id = parts.fresh.id();
        let evidence = journal::verified(
            parts.clock,
            parts.core,
            What::Evidence {
                evidence: evidence_id.clone(),
                order: at.order.clone(),
                segment: at.segment.clone(),
                grade: whose.grade,
                whose: whose.maker.clone(),
                rests_on: vec![statement.clone()],
                movement,
                publisher: match &whose.word {
                    Word::Publishers(publisher) => Some(publisher.clone()),
                    Word::Reserves => None,
                },
            },
        )?;
        let observed = Observed::ReversalCompleted {
            evidence: stm::Id::new(evidence_id.as_str()).ok_or(ReversalError::Id("an evidence"))?,
        };
        let recorded = input(parts, at.order, Some(at.part), Some(at.segment), observed)?;
        let input = journal::verified(
            parts.clock,
            parts.core,
            What::Input {
                input: recorded.clone(),
            },
        )?;
        Ok(Completion {
            evidence_id,
            whose,
            statement,
            evidence: Step::new(evidence),
            input: Step::new(input),
            recorded,
        })
    }

    /// Appends a completion built already, each entry once; before its input is appended the order is read again,
    /// and one the state machine no longer takes is dropped. Once the log took it: the order Core follows takes it,
    /// the segment's hold is released and the owed reversal discharged.
    fn complete(&mut self, parts: &mut Parts<'_>, at: At<'_>) -> Result<Completed, ReversalError> {
        let at_key = key(at.order, at.segment);
        let reversal = self
            .reversals
            .get_mut(&at_key)
            .ok_or(ReversalError::Unknown)?;
        let completion = reversal.completion.as_mut().ok_or(ReversalError::Unknown)?;
        if completion.input.receipt.is_none() {
            let followed = parts
                .segments
                .order(at.order)
                .ok_or(ReversalError::Unknown)?;
            let after = Stm::transition(followed, &completion.recorded);
            if after.last_input.outcome != (stm::Outcome::Applied {}) {
                reversal.completion = None;
                return Err(ReversalError::NotApplicable(after.last_input.outcome));
            }
        }
        completion.evidence.append(parts.log)?;
        let input = completion.input.append(parts.log)?;
        let done = Completed {
            evidence: completion.evidence_id.clone(),
            whose: completion.whose.maker.clone(),
            grade: completion.whose.grade,
            word: completion.whose.word.clone(),
            statement: completion.statement.clone(),
            input,
        };
        let recorded = completion.recorded.clone();
        let back = completion.whose.back.clone();
        reversal.completion = None;
        reversal.completed = Some(done.clone());
        // What the segment landed in a holding account at its node is released (`T-020-33`); where the value is back at
        // a held node, what the confirmation says came back is landed there again (`T-020-56`, `T-020-57`). A
        // confirmation whose amount can't be read lands nothing again (failing closed).
        parts.segments.note_reversed(
            at.order,
            at.segment,
            &rutent_contracts::router_api::Amount::new(back)
                .unwrap_or_else(rutent_contracts::router_api::Amount::zero),
        );
        // The measure of it, kept for the writer: what it rests on is the confirmation and the input that recorded
        // it. A measure is a detection: no failure of it touches the reversal (`ADR-0009`).
        if let Ok(when) = journal::now(parts.clock) {
            parts.segments.measure_reversal(
                at.order,
                at.segment,
                &reversal.provider,
                when,
                vec![done.statement.clone(), done.input.clone()],
            );
        }
        parts.segments.observe(parts.clock, &recorded);
        parts.exposures.release(at.order, at.segment);
        if let Some(owing) = &reversal.owing {
            parts
                .catalogue
                .owed_mut()
                .observe(&owing.id, Observation::Confirmed)
                .map_err(ReversalError::Owed)?;
        }
        Ok(done)
    }

    /// Appends `order`'s `end_requested` as built: read again first, and dropped where the state machine no longer
    /// takes it.
    fn record_end(&mut self, parts: &mut Parts<'_>, order: &Id) -> Result<Receipt, ReversalError> {
        let (step, recorded) = self
            .ends
            .get_mut(order.as_str())
            .ok_or(ReversalError::Unknown)?;
        if step.receipt.is_none() {
            // Read again before every append, a retry's included: a withdrawal handed over since the request was
            // kept is in motion now, and the request is dropped.
            if let Some(moving) = in_motion(parts.segments, order)? {
                self.ends.remove(order.as_str());
                return Err(ReversalError::InMotion(moving));
            }
            let followed = parts.segments.order(order).ok_or(ReversalError::Unknown)?;
            let after = Stm::transition(followed, recorded);
            if after.last_input.outcome != (stm::Outcome::Applied {}) {
                self.ends.remove(order.as_str());
                return Err(ReversalError::NotApplicable(after.last_input.outcome));
            }
        }
        let receipt = match step.append(parts.log) {
            Ok(receipt) => receipt,
            Err(AppendFailure::Unavailable) => return Err(AppendFailure::Unavailable.into()),
            Err(refused) => {
                self.ends.remove(order.as_str());
                return Err(refused.into());
            }
        };
        let recorded = recorded.clone();
        parts.segments.observe(parts.clock, &recorded);
        Ok(receipt)
    }

    /// Keeps `bytes` as its maker's statement about `order`, a maker among `makers` (`refused` otherwise), and
    /// records an `afterwards` of `event` resting on it, each once.
    fn after(
        &mut self,
        parts: &mut Parts<'_>,
        order: &Id,
        bytes: &[u8],
        event: Afterwards,
        makers: &[Id],
        refused: ReversalError,
    ) -> Result<Afterward, ReversalError> {
        let kept = self
            .afterwards
            .entry(order.as_str().to_owned())
            .or_default();
        if !kept.iter().any(|a| a.bytes == bytes && a.event == event) {
            // Read by the versions the maker's own segment of the order began under, else the order's latest (`T-020-54`,
            // `T-020-67`): never the earliest segment's, which would let a provider whose segment began after a cutover
            // have an old-version statement taken past it (`THR-64`).
            let now = parts.clock.now().floor();
            match parts
                .segments
                .began_of_maker(order, journal::maker_named(bytes).as_ref())
            {
                Some(began) => {
                    parts
                        .catalogue
                        .verify_statement_under(bytes, now, &began.versions, began.at)
                }
                None => parts.catalogue.verify_statement(bytes, now),
            }
            .map_err(|_| ReversalError::Unattributable)?;
            let maker = journal::maker_named(bytes).ok_or(ReversalError::Unrecordable)?;
            if !makers.contains(&maker) {
                return Err(refused);
            }
            let claimed = journal::provider_maker(parts.catalogue, parts.operator, &maker);
            let about = About {
                order: Some(order.clone()),
                segment: None,
                transaction: None,
                node: None,
            };
            let statement = Step::new(journal::stated(
                parts.evidence,
                parts.clock,
                bytes,
                claimed.clone(),
                &claimed,
                about,
            )?);
            kept.push(After {
                bytes: bytes.to_vec(),
                event,
                maker,
                statement,
                entry: None,
            });
        }
        let after = kept
            .iter_mut()
            .find(|a| a.bytes == bytes && a.event == event)
            .ok_or(ReversalError::Unknown)?;
        let statement = after.statement.append(parts.log)?;
        if after.entry.is_none() {
            after.entry = Some(Step::new(journal::verified(
                parts.clock,
                parts.core,
                What::Afterwards {
                    order: order.clone(),
                    event,
                    statement: statement.clone(),
                },
            )?));
        }
        let receipt = after
            .entry
            .as_mut()
            .ok_or(ReversalError::Unknown)?
            .append(parts.log)?;
        Ok(Afterward {
            order: order.clone(),
            event,
            maker: after.maker.clone(),
            statement,
            receipt,
        })
    }
}

/// What a reversal returns, from Core's records.
#[derive(Debug, Clone)]
struct Target {
    provider: Id,
    /// The inner node the segment starts at, where the value is to be back.
    node: Option<String>,
    origin: Id,
    /// The party that confirms the reversal: the origin reserve for a segment starting where the withdrawal took the
    /// value, the holding account of the segment's node at a later inner node, and none where there is none
    /// (`REQ-ORD-3`, `T-020-27`).
    confirmer: Option<Id>,
    /// Whether the segment is the first move of a route handed on at a public node, out of its holding account: its
    /// value comes back on the node's network, which Core reads through its reader (`T-020-60` (6)).
    held_public: bool,
    transaction: Id,
    asset: String,
    amount: String,
}

impl Target {
    fn reversed(&self) -> Reversed<'_> {
        Reversed {
            provider: &self.provider,
            node: self.node.as_deref(),
            origin: self.confirmer.as_ref(),
            transaction: &self.transaction,
            asset: &self.asset,
            amount: &self.amount,
        }
    }
}

/// The first segment of `order` that moves value, of a part that hasn't passed its first segment: handed over with no
/// final outcome. Such a part doesn't end while it does.
fn in_motion(segments: &Segments, order: &Id) -> Result<Option<Id>, ReversalError> {
    let followed = segments.order(order).ok_or(ReversalError::Unknown)?;
    for part in followed
        .parts
        .iter()
        .filter(|p| p.state == OrderState::NotPastFirstSegment)
    {
        for segment in &part.segments {
            let segment =
                Id::new(segment.segment_id.as_str()).ok_or(ReversalError::Id("a segment"))?;
            if segments.handed_over(order, &segment) {
                return Ok(Some(segment));
            }
        }
    }
    Ok(None)
}

/// The first segment of `part` of `order` whose value is in motion: handed over with no final outcome, or failed
/// owing its reversal, its value disputed with its provider until the reversal completes.
fn part_in_motion(
    segments: &Segments,
    order: &Id,
    part: &stm::Part,
) -> Result<Option<Id>, ReversalError> {
    for segment in &part.segments {
        let id = Id::new(segment.segment_id.as_str()).ok_or(ReversalError::Id("a segment"))?;
        let owes = segment.state == SegmentState::FailedReversalOwed
            && segment.kind != OperationKind::Deposit;
        if owes || segments.handed_over(order, &id) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// The part and segment `at` names in the order Core follows.
fn find<'o>(
    followed: &'o stm::Order,
    at: At<'_>,
) -> Result<(&'o stm::Part, &'o stm::Segment), ReversalError> {
    let part = followed
        .parts
        .iter()
        .find(|p| p.part_id.as_str() == at.part.as_str())
        .ok_or(ReversalError::Unknown)?;
    let segment = part
        .segments
        .iter()
        .find(|s| s.segment_id.as_str() == at.segment.as_str())
        .ok_or(ReversalError::Unknown)?;
    Ok((part, segment))
}

/// Whether `segment` starts where `withdrawal`, a part's first segment, took the value: at the inner node the origin
/// reserve holds it at, in the same asset, so the origin reserve's word is about the segment's origin node. Only a
/// route that starts with a withdrawal has one: where a route is handed on, no segment of it is a withdrawal.
fn starts_where_withdrawn(withdrawal: &stm::Segment, segment: &stm::Segment) -> bool {
    withdrawal.kind == OperationKind::Withdrawal && withdrawal.to == segment.from
}

/// The inner node `segment` starts at, if it starts at one.
fn inner_node(segment: &stm::Segment) -> Option<String> {
    match &segment.from.node {
        rutent_contracts::provider_role::NodeRef::Inner(node) => Some(node.as_str().to_owned()),
        rutent_contracts::provider_role::NodeRef::Outer(_) => None,
    }
}

/// The party that confirms the reversal of `segment`, which starts at an inner node after the first (`REQ-ORD-3`,
/// `DEC-24`, `T-020-27`): the provider of the segment that delivered the value there, the reserve at the node
/// `reversal-rests-on-its-evidence` reads, where the node has a holding account registered and that provider isn't
/// `failed`, whose own word never confirms its failure. A holding account's `reference` is an interface string, never
/// a provider's id, so it names no party. None where no segment delivered there, or the deliverer is the failed
/// provider: the reversal stays owed and held (`INV-2`), failing closed. Inside a private node the failed provider's
/// own publisher holds, its publisher may instead answer a reversal Core asks it for ([`Reversals::ask`]).
fn later_confirmer(
    catalogue: &Catalogue,
    part: &stm::Part,
    segment: &stm::Segment,
    failed: &Id,
) -> Option<Id> {
    let node = inner_node(segment)?;
    let account = catalogue.holding_in_force(&node)?;
    let delivered = part
        .segments
        .iter()
        .find(|s| s.segment_id != segment.segment_id && s.to == segment.from)
        .and_then(|s| Id::new(s.provider.as_str()));
    confirmer_under(&account.source, delivered, failed)
}

/// Who confirms a reversal back into a node whose holding account is of `source`, `delivered` being the provider of the
/// segment that delivered the value there and `failed` the one that failed. Under an operator's or a publisher's account,
/// the deliverer, unless it is the one that failed. Under a reserve's own account, never the deliverer: the owner, unless
/// it is the one that failed, and nobody otherwise, so the reversal stays owed and held (F9, `INV-2`).
fn confirmer_under(source: &HoldingSource, delivered: Option<Id>, failed: &Id) -> Option<Id> {
    match source {
        HoldingSource::Reserve { owner, .. } => {
            Id::new(owner.as_str()).filter(|owner| owner != failed)
        }
        _ => delivered.filter(|delivered| delivered != failed),
    }
}

/// The body of a statement in its envelope, which is what it says: the envelope's time and signature aside, and the
/// time a refusal says it lifts, which a provider asked again states anew each time.
fn body_of(bytes: &[u8]) -> Option<serde_json::Value> {
    let mut body = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()?
        .get("statement")
        .cloned()?;
    if let Some(refusal) = body
        .pointer_mut("/outcome/refusal")
        .and_then(serde_json::Value::as_object_mut)
    {
        refusal.remove("lifts_at");
    }
    Some(body)
}

/// What a provider's answer to Core's status question gives Core to keep: the provider's own result of the transaction
/// asked about, and nothing where the answer is not the answer to that question. The platform checks the answer's
/// shape, transaction and signer but not its `about` (`T-013-11`), so Core holds it to the question it asked
/// (`check_status_answer`): an answer that fails it, says it knows nothing of the transaction or refuses, keeps
/// nothing (fail closed). A result that is no status answer, as a module that answers with the result alone gives, is
/// kept as it is.
/// The provider's own result a status answer carries, where `bytes` are a status answer to the question Core put about
/// `asked_about` under `asking`, checked against it, that carries one (`T-020-61`'s carry-on). `None` for anything
/// else: another answer, a status that knows none, or a refusal.
pub(crate) fn status_result(
    bytes: &[u8],
    asked_about: &ProviderOperation,
    asking: &Id,
    provider: &Id,
) -> Option<Vec<u8>> {
    let answer = serde_json::from_slice::<Statement<ResultBody>>(bytes).ok()?;
    if !matches!(answer.statement, ResultBody::StatusQuery(_)) {
        return None;
    }
    held_to_its_question(bytes, asked_about, asking, provider)
}

fn held_to_its_question(
    bytes: &[u8],
    asked_about: &ProviderOperation,
    asking: &Id,
    provider: &Id,
) -> Option<Vec<u8>> {
    use rutent_contracts::provider_role::{
        Operation as Question, ResultBody, StatusOutcome, StatusQuery, check_status_answer,
    };
    let Ok(answer) = serde_json::from_slice::<Statement<ResultBody>>(bytes) else {
        return Some(bytes.to_vec());
    };
    if !matches!(answer.statement, ResultBody::StatusQuery(_)) {
        return Some(bytes.to_vec());
    }
    let about = serde_json::to_value(asked_about).ok()?["transaction"]
        .as_str()?
        .to_owned();
    // The question as the platform made it from the operation asked about: the same deployment, version, maker and
    // time, naming the question's own transaction, the provider and the transaction asked about.
    let question = Statement {
        deployment: answer.deployment.clone(),
        protocol_version: answer.protocol_version.clone(),
        shape: rutent_contracts::provider_role::OPERATION_SHAPE.to_owned(),
        maker: answer.maker.clone(),
        made_at: answer.made_at.clone(),
        signature: answer.signature.clone(),
        statement: Question::StatusQuery(StatusQuery {
            transaction: asking.as_str().to_owned(),
            provider: provider.as_str().to_owned(),
            about,
        }),
    };
    check_status_answer(&question, &answer).ok()?;
    match answer.statement {
        ResultBody::StatusQuery(answered) => match answered.outcome {
            StatusOutcome::Answered(carried) => serde_json::to_vec(&*carried.result).ok(),
            StatusOutcome::NotKnown(_) | StatusOutcome::Refused(_) => None,
        },
        _ => None,
    }
}

/// What Core keeps of a statement of a move beside its bytes and the entry it is read from.
#[derive(Debug, Clone, Default)]
struct KeptMark {
    /// Whether the log verified that entry: none until Core reads it in the log.
    logged: Option<bool>,
    /// Whether Core itself verified the statement while running.
    here: bool,
    /// The state it was last stated again under ([`Reversals::kept_state`]).
    tried: Option<(u64, usize)>,
    /// The state it was kept beside another copy under.
    beside: Option<(u64, usize)>,
    /// The entry it is being stated again in, built and not taken yet.
    again: Option<Step>,
}

/// Whether `entry` may change whose statements the log verifies: an advertisement, or a change to the catalogue (a
/// grant, a revocation, a release, a cutover), its effect or its result. Counting one that changes nothing only opens
/// one more attempt.
fn changes_what_verifies(entry: &Entry) -> bool {
    match entry {
        Entry::Stated(stated) => stated.what.statement.as_str() == ADVERTISEMENT_SHAPE,
        Entry::Verified(verified) => matches!(
            verified.what,
            What::Effect {
                action: Action::ChangeCatalogue { .. },
                ..
            }
        ),
    }
}

/// The shape a statement names, as its bytes say.
fn shape_of(bytes: &[u8]) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(bytes).ok()?["shape"]
        .as_str()
        .map(str::to_owned)
}

/// Whether a statement about the segment that ran under `transaction` verifies now, by the versions it began under
/// (`T-020-54`).
fn verifier<'a>(parts: &'a Parts<'_>, transaction: &Id) -> impl Fn(&[u8]) -> bool + 'a {
    let now = parts.clock.now().floor();
    let began = parts.segments.began_of(transaction);
    move |received: &[u8]| {
        match &began {
            Some(began) => {
                parts
                    .catalogue
                    .verify_statement_under(received, now, &began.versions, began.at)
            }
            None => parts.catalogue.verify_statement(received, now),
        }
        .is_ok()
    }
}

/// The holding account a route handed on starts from: where `order` was handed on to (`handed_on_from`) and `part`'s
/// first segment leaves an inner node, the `holder` of the order's verified `holding_withdrawal` at that node, as
/// [`Reversals::follow`] read it from the log: the linked order's starting reserve under the hand-on rule
/// (`REQ-ORD-16`, `REQ-ORD-43`) and the one party the log takes as the reserve there (core-internal's
/// `reserve_at_from`), so Core asks whom the log will hear, whatever holding module the node has since. None for any
/// other order or route, or where the log holds no such record at that node: nothing is asked there, and the reversal
/// stays owed (`T-020-57`, failing closed).
fn handed_on_holder(
    holders: &BTreeMap<String, (String, Id)>,
    order_id: &Id,
    order: &stm::Order,
    part: &stm::Part,
) -> Option<Id> {
    order.handed_on_from.as_ref()?;
    let first = part.segments.first()?;
    if first.kind == OperationKind::Withdrawal {
        return None;
    }
    let node = inner_node(first)?;
    let (at, holder) = holders.get(order_id.as_str())?;
    (*at == node).then(|| holder.clone())
}

/// The provider's own state key, `reading/{segment}`, under which the deployment keeps, for a held public node's holding
/// account, Core's reading of the movement back into it for the reversed segment `segment`'s transaction
/// ([`Providers::keep_reading`], `T-020-60` (6)): what the plain wallet's outside part reads and confirms on.
pub const READING_PREFIX: &str = "reading/";

/// The movement back into `holder`, the holding account of the held public node `target`'s segment left, that the
/// reversal is confirmed on, as the node's network records it, read through its reader (`T-020-60` (6)): the movement
/// the network ties to the reversed segment's transaction, into the holding account, final under the network's rules,
/// of the segment's asset and amount in full. A reader unreadable now settles nothing and is asked again on the next
/// pass (ADR-0007 as amended); anything else short of that is not the value back, and nothing is asked.
/// What the movement back is matched by (`T-031-09`): the reversal's own transaction, the holding account's address on
/// the node's network, and the transaction the failed provider reported for its reversal.
struct Back<'a> {
    under: &'a Id,
    address: &'a Id,
    reported: Option<rutent_contracts::provider_role::PublicTransaction>,
}

/// The transaction the failed provider reported bringing the value back, as its reversal's answer names it
/// (provider-role 5.0.0, `T-031-09`).
fn reported_return(
    sent: &asks::Sent,
) -> Option<rutent_contracts::provider_role::PublicTransaction> {
    let (bytes, _) = sent.answer.as_ref()?;
    let result: Statement<rutent_contracts::provider_role::ResultBody> =
        serde_json::from_slice(bytes).ok()?;
    match result.statement {
        rutent_contracts::provider_role::ResultBody::Reversal(r) => match r.outcome {
            rutent_contracts::provider_role::ReversalOutcome::Succeeded(s) => s.public_transaction,
            _ => None,
        },
        _ => None,
    }
}

fn read_return(
    records: &dyn crate::closing::PublicRecords,
    closing: &crate::closing::Closing,
    target: &Target,
    back: &Back<'_>,
) -> Result<Returned, NotCounted> {
    let network = target.node.as_deref().ok_or(NotCounted::NotReturned)?;
    // The asset as the network spells it, as its listing in force names it: what its reader is asked about, and what
    // the movement back is held to. A listing that spells no such asset reads nothing back, never a guess. The
    // segment's asset id is held to an identifier first, as before the spelling: a malformed one is never looked up.
    let asset = Id::new(target.asset.as_str()).ok_or(NotCounted::NotReturned)?;
    let spelled = records
        .spelling(network, asset.as_str())
        .map_err(|_| NotCounted::ReaderUnreadable)?
        .ok_or_else(|| NotCounted::NoSpelling {
            network: network.to_owned(),
            asset: asset.as_str().to_owned(),
        })?;
    let matching = crate::closing::Matching {
        transaction: back.under.clone(),
        asset: spelled.clone(),
        amount: rutent_contracts::router_api::Amount::new(target.amount.clone())
            .ok_or(NotCounted::NotReturned)?,
        to: Some(back.address.clone()),
        from: None,
        reported: back.reported.clone(),
    };
    let holder = back.address;
    let moved = records
        .movement(network, &matching)
        .map_err(|_| NotCounted::ReaderUnreadable)?
        .ok_or(NotCounted::NotReturned)?;
    if moved.destination != holder.as_str() || closing.relied_on(network, moved.id.as_str()) {
        return Err(NotCounted::NotReturned);
    }
    let units = |amount: &str| amount.parse::<u128>().ok();
    let in_full = |m: &rutent_evidence::Movement| {
        m.destination == holder.as_str()
            && m.asset == spelled.as_str()
            && units(&m.amount).is_some_and(|u| Some(u) == units(&target.amount))
    };
    match records
        .status(network, &moved.id)
        .map_err(|_| NotCounted::ReaderUnreadable)?
    {
        rutent_evidence::Status::Final(m) if in_full(&m) => Ok(Returned {
            network: network.to_owned(),
            moved,
            // The token the network moved is the one its listing spells for the segment's asset, which Core just held
            // it to: the holding account reads it by the asset's own id, as the reversal names it.
            figures: rutent_evidence::Movement {
                asset: target.asset.clone(),
                ..m
            },
            standing: "final",
        }),
        // Core judges finality itself (the review of #356's round 2, M2): a movement back its reader reads as pending
        // hasn't come back yet, so nothing is asked of the holding account and the reversal stays owed until a pass
        // reads it final. No holding account's own finality check stands in for Core's.
        rutent_evidence::Status::Pending(m) if in_full(&m) => Err(NotCounted::NotFinal),
        _ => Err(NotCounted::NotReturned),
    }
}

/// The reading the deployment hands the holding account for `target`'s reversal, as its module reads it: the reversed
/// segment's transaction, the network and the movement on it, the account it reached (`holder`, the account's own name,
/// which Core checked the movement reached at the account's address on the network, `T-031-09`), its asset, by the
/// segment's own asset id once Core held the movement to the token the network's listing spells for it, and its amount
/// as the network records it, where it stands as the reader says (`final`: Core asks nothing on a pending one), and
/// the reader and version that read it (`T-020-60` (6)).
fn reading_text(target: &Target, returned: &Returned, holder: &Id) -> String {
    serde_json::json!({
        "segment": target.transaction.as_str(),
        "network": returned.network,
        "movement": returned.moved.id.as_str(),
        "destination": holder.as_str(),
        "asset": returned.figures.asset,
        "amount": returned.figures.amount,
        "standing": returned.standing,
        "reader": returned.moved.read_by.reader.as_str(),
        "version": returned.moved.read_by.version.as_str(),
    })
    .to_string()
}

/// The public movement a completion's `evidence` names for `returned`, with the reader that read it (`REQ-AUD-4`).
fn public_movement(returned: &Returned) -> Option<PublicMovement> {
    Some(PublicMovement {
        network: Id::new(returned.network.as_str())?,
        id: Id::new(returned.moved.id.as_str())?,
        node: None,
        read_by: returned.moved.read_by.clone(),
        held: None,
    })
}

/// A part's origin reserve: the provider of its withdrawal, its first segment. A route handed on has no withdrawal
/// segment: the holding account's withdrawal for the linked order isn't a segment of the route (`DEC-24`, `T-016-05`),
/// its first segment starts at an inner node, and it has no origin reserve here, so none is answered for it.
fn origin_of(part: &stm::Part) -> Result<Id, ReversalError> {
    part.segments
        .first()
        .filter(|s| s.kind == OperationKind::Withdrawal)
        .and_then(|s| Id::new(s.provider.as_str()))
        .ok_or(ReversalError::NoOriginReserve)
}

/// What an operation Core signed moved: its provider, the asset it took in and how much. Core writes every operation
/// `exact_in`, so its amount is what it takes in.
fn moved(operation: &ProviderOperation) -> Option<(&str, &str, &str)> {
    match operation {
        ProviderOperation::Withdrawal(o) => Some((&o.provider, &o.asset, &o.amount)),
        ProviderOperation::Deposit(o) => Some((&o.provider, &o.asset, &o.amount)),
        ProviderOperation::Transfer(o) => Some((&o.provider, &o.asset, &o.amount)),
        ProviderOperation::Conversion(o) => Some((&o.provider, &o.from, &o.amount)),
        _ => None,
    }
}

/// The fault `bytes`, the provider's failed result for `transaction`, show (provider-role's `Failure.fault`): none
/// where it isn't a result, is of another transaction, didn't fail, or names no fault.
fn fault_shown(bytes: &[u8], transaction: &Id) -> Option<Fault> {
    let result: Statement<ResultBody> = serde_json::from_slice(bytes).ok()?;
    if result.shape != RESULT_SHAPE {
        return None;
    }
    let (named, failure) = match &result.statement {
        ResultBody::Withdrawal(r) | ResultBody::Deposit(r) => match &r.outcome {
            ReserveMovementOutcome::Failed(f) => (&r.transaction, f),
            _ => return None,
        },
        ResultBody::Transfer(r) => match &r.outcome {
            TransferOutcome::Failed(f) => (&r.transaction, f),
            _ => return None,
        },
        ResultBody::Conversion(r) => match &r.outcome {
            ConversionOutcome::Failed(f) => (&r.transaction, f),
            _ => return None,
        },
        _ => return None,
    };
    if named != transaction.as_str() {
        return None;
    }
    failure.fault
}

/// The carrier a showing of `fault`, answered by `by`, names: `by` must act in that party's role. A narrowing pre-gate
/// on the stated role only. A customer's acceptance then rests on policy's permitted `accept_fault` decision, which Core
/// finds in its own history; an operator's is its own `accept_fault` command, which Core records in its name and
/// policy doesn't decide (`T-020-62`'s finding: the operator's command is the one gate here that policy doesn't
/// follow).
fn party_of(fault: Fault, by: &Actor) -> Result<Carrier, ReversalError> {
    match (fault, by.role) {
        (Fault::Customer, Role::Customer) => Ok(Carrier::Customer),
        (Fault::Operator, Role::Operator) => Ok(Carrier::Operator),
        _ => Err(ReversalError::NotTheParty),
    }
}

/// The request for policy's decision of `action`, asked by `by`, under a fresh request id, at Core's clock.
fn decision_request(
    parts: &mut Parts<'_>,
    by: &Actor,
    action: Action,
) -> Result<DecisionRequest, ReversalError> {
    Ok(DecisionRequest {
        request: parts.fresh.id(),
        caller: by.clone(),
        action,
        at: journal::now(parts.clock)?,
    })
}

/// Asks policy to decide `action`, asked by `by`: policy appends its decision to the log on its own handle, and only
/// its permit goes on. Answers the request's id, which the input recorded on the permit carries as its record id, so
/// the log binds the input to this decision and to no other (`T-020-68`, the review of #359).
///
/// # Errors
///
/// [`ReversalError::NotAnAcceptance`] where policy couldn't decide; [`ReversalError::NotPermitted`] where it refused.
pub(crate) fn decided(
    parts: &mut Parts<'_>,
    decisions: &mut dyn Decisions,
    by: &Actor,
    action: Action,
) -> Result<Id, ReversalError> {
    let request = decision_request(parts, by, action)?;
    let decision = decisions
        .decide(&request)
        .map_err(|_| ReversalError::NotAnAcceptance)?;
    if decision.permit().is_none() {
        return Err(ReversalError::NotPermitted(decision.outcome));
    }
    Ok(request.request)
}

/// A state-machine input about `order`, and its `part` and `segment` where named, written by Core at its clock,
/// checked against the order as Core follows it: the state machine must take it.
fn input(
    parts: &mut Parts<'_>,
    order: &Id,
    part: Option<&Id>,
    segment: Option<&Id>,
    observed: Observed,
) -> Result<RecordedInput, ReversalError> {
    let state_id = |text: &str, what| stm::Id::new(text).ok_or(ReversalError::Id(what));
    let when = journal::now(parts.clock)?;
    let input = RecordedInput {
        record_id: stm::RecordId::new(parts.fresh.id().as_str())
            .ok_or(ReversalError::Id("a record id"))?,
        recorded_at: stm::Timestamp::new(when.as_str()).ok_or(ReversalError::Id("a time"))?,
        time_source: state_id("core_clock", "a time source")?,
        source: Source {
            kind: SourceKind::Orchestrator,
            id: state_id(parts.core.acts.as_str(), "Core's id")?,
        },
        standing: Standing::Stated,
        subject: Subject {
            order: state_id(order.as_str(), "an order")?,
            part: part.map(|p| state_id(p.as_str(), "a part")).transpose()?,
            segment: segment
                .map(|s| state_id(s.as_str(), "a segment"))
                .transpose()?,
        },
        observed,
    };
    let followed = parts.segments.order(order).ok_or(ReversalError::Unknown)?;
    let after = Stm::transition(followed, &input);
    if after.last_input.outcome != (stm::Outcome::Applied {}) {
        return Err(ReversalError::NotApplicable(after.last_input.outcome));
    }
    Ok(input)
}

/// The question in its envelope, made by the operator at Core's clock for the bounds' deployment and protocol
/// version, signed with the operator key: the bytes as signed.
fn sign(
    parts: &Parts<'_>,
    asking: &mut Asking<'_>,
    operation: ProviderOperation,
) -> Result<Vec<u8>, ReversalError> {
    let made_at = journal::now(parts.clock)?;
    let mut statement = Statement {
        deployment: asking.bounds.deployment.clone(),
        protocol_version: asking.bounds.protocol_version.as_str().to_owned(),
        shape: OPERATION_SHAPE.to_owned(),
        maker: parts.operator.acts.as_str().to_owned(),
        made_at: made_at.as_str().to_owned(),
        signature: Signature {
            scheme: SignatureScheme::Ed25519,
            key: asking.key.key(),
            value: base64url(&[0u8; 64]),
        },
        statement: operation,
    };
    let unsigned = serde_json::to_vec(&statement).map_err(|_| ReversalError::Unsigned)?;
    let input = signing_input(&unsigned).map_err(|_| ReversalError::Unsigned)?;
    let signature = asking.key.sign(&input).ok_or(ReversalError::Unsigned)?;
    statement.signature.value = base64url(&signature);
    serde_json::to_vec(&statement).map_err(|_| ReversalError::Unsigned)
}

/// Bytes as base64url without padding.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

fn key(order: &Id, segment: &Id) -> (String, String) {
    (order.as_str().to_owned(), segment.as_str().to_owned())
}

/// The entry `receipt` names in `history`: where its index says it is, which is where the log keeps it, and only
/// failing that by a search, so a lookup costs one step and not the log's length.
fn entry_of<'h>(history: &'h [(Receipt, Entry)], receipt: &Receipt) -> Option<&'h Entry> {
    let at = usize::try_from(u64::from(receipt.index)).ok();
    at.and_then(|at| history.get(at))
        .filter(|(r, _)| r == receipt)
        .or_else(|| history.iter().find(|(r, _)| r == receipt))
        .map(|(_, e)| e)
}

/// The parts the log closes by their resolution: each part with a `stuck_resolved` input in `history`, which the stuck
/// path writes only once all the part's value moved, with the receipt of that entry. Only `order`'s where one is
/// named. Nothing else decides it: no live state, no provider's word, no amount recomputed.
fn closures(
    history: &[(Receipt, Entry)],
    order: Option<&Id>,
) -> BTreeMap<(String, String), Receipt> {
    let mut closed = BTreeMap::new();
    for (receipt, entry) in history {
        let Entry::Verified(v) = entry else { continue };
        let What::Input { input } = &v.what else {
            continue;
        };
        if !matches!(input.observed, stm::Observed::StuckResolved { .. }) {
            continue;
        }
        let Some(part) = &input.subject.part else {
            continue;
        };
        if order.is_some_and(|o| o.as_str() != input.subject.order.as_str()) {
            continue;
        }
        closed
            .entry((
                input.subject.order.as_str().to_owned(),
                part.as_str().to_owned(),
            ))
            .or_insert_with(|| receipt.clone());
    }
    closed
}

#[cfg(test)]
mod tests {
    use rutent_contracts::state_machine::{Segment, SegmentPlan, SegmentState};

    use super::{confirmer_under, held_to_its_question, starts_where_withdrawn};
    use rutent_contracts::router_api::Id;
    use rutent_prov::catalogue::HoldingSource;
    use serde_json::json;

    fn reserve_source(owner: &str) -> HoldingSource {
        HoldingSource::Reserve {
            owner: owner.into(),
            publisher: "acme".into(),
            asset: "USDC".into(),
        }
    }

    /// F9: a reversal back into a node a reserve owns is never confirmed by the provider that delivered the value there
    /// (the ramp, say), and only the owner confirms it, when it isn't the provider that failed. At any other kind of node
    /// the deliverer confirms as before (`REQ-ORD-3`, `DEC-24`, `INV-2`).
    // verifies: REQ-ORD-3, REQ-CAT-23
    #[test]
    fn a_reversal_into_a_reserve_owned_node_is_confirmed_by_its_owner_and_never_by_the_deliverer() {
        let id = |text: &str| Id::new(text).unwrap();
        let (ramp, owner, failed_other) = (id("ramp"), id("owner"), id("someone"));
        // The deliverer is the ramp: not it, the owner; and none where the owner is the failed provider.
        assert_eq!(
            confirmer_under(&reserve_source("owner"), Some(ramp.clone()), &failed_other),
            Some(owner.clone())
        );
        assert_eq!(
            confirmer_under(&reserve_source("owner"), Some(ramp.clone()), &owner),
            None
        );
        // No deliverer at all changes nothing for a reserve's node: the owner still answers.
        assert_eq!(
            confirmer_under(&reserve_source("owner"), None, &failed_other),
            Some(owner)
        );
        // Another kind of holding account: the deliverer, unless it is the failed one, as before.
        assert_eq!(
            confirmer_under(&HoldingSource::Operator, Some(ramp.clone()), &failed_other),
            Some(ramp.clone())
        );
        assert_eq!(
            confirmer_under(&HoldingSource::Operator, Some(ramp.clone()), &ramp),
            None
        );
        assert_eq!(
            confirmer_under(&HoldingSource::Operator, None, &failed_other),
            None
        );
    }

    fn envelope(statement: serde_json::Value) -> serde_json::Value {
        let key = "A".repeat(43);
        json!({
            "deployment": { "name": "test", "operator_key": key },
            "protocol_version": "2.0.1",
            "shape": rutent_contracts::provider_role::RESULT_SHAPE,
            "maker": "ramp",
            "made_at": "2026-11-10T09:00:00Z",
            "signature": { "scheme": "ed25519", "key": key, "value": format!("{}A", "s".repeat(85)) },
            "statement": statement,
        })
    }

    /// A status answer to the question `q1` about `about`, carrying the provider's result of `carried`.
    fn answer(about: &str, carried: &str) -> Vec<u8> {
        let result = envelope(json!({
            "kind": "transfer", "transaction": carried, "outcome": { "status": "unknown" },
        }));
        let body = envelope(json!({
            "kind": "status_query", "transaction": "q1", "about": about,
            "outcome": { "status": "answered", "result": result },
        }));
        serde_json::to_vec(&body).unwrap()
    }

    /// Core keeps a status answer's carried result only where it answers the question it asked: the transaction asked
    /// about, carrying that transaction's own result; nothing otherwise (`T-020-47`, `REQ-ORD-1`).
    // verifies: REQ-ORD-1
    #[test]
    fn status_answer_to_another_question_keeps_nothing() {
        let asked: rutent_contracts::provider_role::Operation = serde_json::from_value(json!({
            "kind": "transfer", "transaction": "t1", "provider": "ramp", "origin": "a",
            "destination": "b", "asset": "COP", "direction": "exact_in", "amount": "1",
            "dry_run": false, "inputs": {},
        }))
        .unwrap();
        let (asking, provider) = (Id::new("q1").unwrap(), Id::new("ramp").unwrap());
        let held = |bytes: &[u8]| held_to_its_question(bytes, &asked, &asking, &provider);
        assert!(held(&answer("t1", "t1")).is_some(), "the honest answer");
        assert!(
            held(&answer("t9", "t9")).is_none(),
            "about another transaction"
        );
        assert!(
            held(&answer("t1", "t9")).is_none(),
            "carrying another's result"
        );
    }

    fn segment(
        kind: &str,
        provider: &str,
        from: serde_json::Value,
        to: serde_json::Value,
    ) -> Segment {
        let plan: SegmentPlan = serde_json::from_value(serde_json::json!({
            "segment_id": format!("{provider}-s"), "provider": provider, "kind": kind, "from": from, "to": to,
        }))
        .unwrap();
        Segment::new(plan, SegmentState::FailedReversalOwed)
    }

    fn at(node: serde_json::Value, asset: &str) -> serde_json::Value {
        serde_json::json!({ "node": node, "asset": { "id": asset, "decimals": 2 } })
    }

    /// The origin reserve's word is about the node its withdrawal took the value to: a segment starting there is
    /// one whose reversal it can confirm, and one starting at a later inner node isn't.
    // verifies: REQ-ORD-3
    #[test]
    fn origin_reserve_confirms_only_a_segment_starting_at_its_node() {
        let withdrawal = segment(
            "withdrawal",
            "bank",
            at(serde_json::json!({ "network": "co-ach" }), "COP"),
            at("ledger-in".into(), "COP"),
        );
        let first = segment(
            "route",
            "ramp",
            at("ledger-in".into(), "COP"),
            at("ledger-out".into(), "COP"),
        );
        let later = segment(
            "route",
            "ramp-2",
            at("ledger-out".into(), "COP"),
            at("ledger-far".into(), "COP"),
        );
        assert!(starts_where_withdrawn(&withdrawal, &first));
        assert!(!starts_where_withdrawn(&withdrawal, &later));
        assert!(
            !starts_where_withdrawn(&first, &later),
            "only from a withdrawal"
        );
    }

    /// The transaction a refused `ask_reversal` decision kept for a segment is retired by any effect the log holds that
    /// names it, even one never sent, and by no effect that names another: the next ask draws another only then.
    // verifies: INV-7, REQ-AUZ-1
    #[test]
    fn a_kept_transaction_is_retired_by_an_effect_in_the_log_that_names_it() {
        use super::{Kept, Reversals, key};
        use rutent_contracts::core_internal::{Entry, Receipt};
        let id = |text: &str| Id::new(text).unwrap();
        let effect = |transaction: &str| -> (Receipt, Entry) {
            let entry: Entry = serde_json::from_value(json!({
                "kind": "verified",
                "who": { "party": "operator", "acts": "rutent-core", "role": "core", "kind": "component" },
                "what": {
                    "call": "effect",
                    "action": {
                        "kind": "ask_reversal",
                        "order": "ord-1",
                        "segment": "p1-s2",
                        "provider": "exchange-a",
                        "transaction": transaction,
                        "amount": "100",
                    },
                    "decision": {
                        "request": "req-1",
                        "decision": "dec-1",
                        "answer": "permit",
                        "receipt": {
                            "log": "log-1",
                            "index": 0,
                            "entry": { "algorithm": "sha-256", "value": "cd".repeat(32) },
                        },
                    },
                },
                "when": { "at": "2026-12-16T00:00:00Z", "source": "core_clock" },
                "outcome": { "status": "to_take_effect" },
            }))
            .expect("an effect entry");
            let receipt: Receipt = serde_json::from_value(json!({
                "log": "log-1",
                "index": 1,
                "entry": { "algorithm": "sha-256", "value": "ab".repeat(32) },
            }))
            .expect("a receipt");
            (receipt, entry)
        };
        let (order, segment) = (id("ord-1"), id("p1-s2"));
        let mut reversals = Reversals::new();
        reversals.pending.insert(
            key(&order, &segment),
            Kept {
                transaction: id("tx-kept"),
                provider: id("exchange-a"),
                reverses: id("tx-reversed"),
            },
        );
        // An effect naming another transaction retires nothing.
        reversals.follow(&order, &[effect("tx-other")]);
        assert_eq!(
            reversals
                .pending
                .get(&key(&order, &segment))
                .map(|kept| kept.transaction.clone()),
            Some(id("tx-kept"))
        );
        // One naming it does, whether or not anything was sent under it.
        reversals.follow(&order, &[effect("tx-kept")]);
        assert_eq!(reversals.pending.get(&key(&order, &segment)), None);
    }

    /// A kept transaction is reused only for the reversal it was drawn for, under the segment it was drawn for: the same
    /// owing provider and the same reversed transaction, in the same order and segment. Another reversal under the
    /// segment, another segment and another order each get none.
    // verifies: INV-7, REQ-AUZ-1
    #[test]
    fn a_kept_transaction_is_reused_only_for_the_reversal_it_was_drawn_for() {
        use super::{Kept, Owing, Reversals, key};
        let id = |text: &str| Id::new(text).unwrap();
        let owing = |provider: &str, reversed: &str| Owing {
            id: "owed-1".into(),
            provider: id(provider),
            transaction: id(reversed),
            asset: "COP".into(),
            amount: "100".into(),
        };
        let mut reversals = Reversals::new();
        let (order, segment) = (id("ord-1"), id("p1-s2"));
        reversals.pending.insert(
            key(&order, &segment),
            Kept {
                transaction: id("tx-kept"),
                provider: id("exchange-a"),
                reverses: id("tx-reversed"),
            },
        );
        let here = key(&order, &segment);
        assert_eq!(
            reversals.kept_for(&here, &owing("exchange-a", "tx-reversed")),
            Some(id("tx-kept"))
        );
        // Another reversal under the same order and segment: another owing provider, or another reversed transaction.
        assert_eq!(
            reversals.kept_for(&here, &owing("exchange-b", "tx-reversed")),
            None
        );
        assert_eq!(
            reversals.kept_for(&here, &owing("exchange-a", "tx-another")),
            None
        );
        // Another segment of the order, and another order: nothing is kept for them.
        assert_eq!(
            reversals.kept_for(
                &key(&order, &id("p1-s3")),
                &owing("exchange-a", "tx-reversed")
            ),
            None
        );
        assert_eq!(
            reversals.kept_for(
                &key(&id("ord-2"), &segment),
                &owing("exchange-a", "tx-reversed")
            ),
            None
        );
    }

    /// One pool of transactions serves a move and a reversal: what a refused reversal's decision kept is claimed, so a
    /// claim for a move never draws it, and a move's never goes to a reversal, whichever draws first and even where the
    /// source of identifiers offers one again.
    // verifies: INV-7
    #[test]
    fn a_kept_reversal_transaction_is_never_drawn_for_a_move_nor_a_moves_for_a_reversal() {
        use crate::rounds::{Fresh, Issued};
        use crate::segments::Segments;
        struct Offers(Vec<Id>);
        impl Fresh for Offers {
            fn id(&mut self) -> Id {
                self.0.remove(0)
            }
        }
        let id = |text: &str| Id::new(text).unwrap();
        let (mut segments, issued) = (Segments::new(), Issued::new());
        // A reversal's draw, kept by its refused decision.
        let kept = segments
            .claim_transaction(&mut Offers(vec![id("tx-kept")]), &issued)
            .expect("a claim");
        // A move's claim is offered the kept one again first, and passes it by.
        let moved = segments
            .claim_transaction(&mut Offers(vec![kept.clone(), id("tx-move")]), &issued)
            .expect("a claim");
        assert_eq!(moved, id("tx-move"));
        // A reversal's next draw is offered the move's, and passes it by.
        let next = segments
            .claim_transaction(&mut Offers(vec![moved, id("tx-next")]), &issued)
            .expect("a claim");
        assert_eq!(next, id("tx-next"));
    }
}
