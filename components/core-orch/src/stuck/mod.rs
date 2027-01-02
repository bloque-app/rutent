//! Stuck orders: with no route left the order is stuck and its processing recorded.
//!
//! Declared by `T-020-01`; `T-020-11` owns it, and only its owning row edits it (`PLAN.md` §4.4).
//!
//! [`Stuck`] is Core's record of the parts it declared stuck, which the production assembly keeps durably
//! (`F-030`), as it does [`Segments`]. Five things reach it:
//!
//! 1. **No route left** ([`Stuck::no_route`], `REQ-ORD-28`). A recalculation that leaves the part no route
//!    ([`Recalculation::NoRouteLeft`], `NoRoute` or `Rejected`, `T-020-10`) is recorded as the state machine's
//!    `no_route` input, citing the decision record it rests on; nothing else records one. The state machine places
//!    the part ([`after_no_route`](rutent_contracts::state_machine::after_no_route)): stuck, or waiting for the
//!    customer where the value sits at the node a failed final deposit left it at (`REQ-ORD-43`). Nothing is rolled
//!    back: no reversal is asked, no hold released and nothing handed over, and a stuck part is never handed over
//!    again ([`SegmentsError::Stuck`]) nor recalculated
//!    ([`NotRecalculable::Held`](crate::recalc::NotRecalculable::Held)). The value resting at the node is held
//!    there ([`Exposures::hold_resting`]), so the ceilings in flight count it.
//! 2. **Over time** ([`Stuck::watch`], `REQ-ORD-29`). A segment carried out with no final outcome (no result that
//!    counts, an outcome unknown, or the person to act) is timed from when it was carried out. Past twice the p99
//!    of its tuple's latest [`WINDOW`] settlements, or twice its advertised time until the tuple has [`HISTORY`]
//!    settlements, the figures are
//!    recorded (`stuck_call`, `REQ-ORD-6`) and then the part declared stuck (`stuck_declared`, `over_time`), and the
//!    declaration is handed back as the operator's warning ([`StuckCalled`]). Exactly twice is not over.
//! 3. **A material change in a provider's p99** ([`Stuck::learn`], `REQ-ORD-6`, `THR-24`). Each settled
//!    segment's actual time joins its tuple's history once. The first p99, formed at [`HISTORY`] settlements, is
//!    compared with the advertised time; each later one, over the latest [`WINDOW`], with the one last raised or
//!    first formed, so it can fall as well as rise. A move of [`MATERIAL_BPS`] of what it is compared with, either
//!    way, is raised to the operator (`Operator::raise`, a `settlement_time` difference citing the settlements it
//!    rests on), and the raise is recorded with whether it was delivered. Detection never holds up the clock.
//! 4. **Seen by value and age** ([`Stuck::stuck_values`], `REQ-OPS-2`): every stuck order's value in each asset,
//!    what its parts hold in flight or at rest, less what resolutions moved, ranked largest first within each asset,
//!    then oldest. The customer reads its order's state through [`Segments::status`]; the
//!    provider reads its own segment's through [`seen_by_provider`], each on a read policy allows
//!    (`REQ-ORD-6`).
//! 5. **Resolved in two steps** ([`Stuck::decide`], [`Stuck::carry_out`], `REQ-AUZ-4`, ADR-0011). One actor
//!    decides the outcome and names its evidence; policy decides that step. Another actor, of another accountable
//!    party, moves the value; policy decides that step too, and only its permit backs the `resolve_stuck` effect.
//!    Core holds both rules itself whatever policy answers: it carries out a move only for a decision it holds,
//!    permitted and answering its own request, of a part it declared stuck and that is still unresolved, and only
//!    where the mover is neither of the decider's party nor its login. A resolution moves no more than the part
//!    still holds, through a provider of the part, to the part's destination or back to its origin, both read
//!    from Core's records ([`Stuck::follow`]) at the decision and again at the move, never from the caller. One
//!    move of a part at a time: while one is in progress, or its outcome unknown, nothing more is decided or moved
//!    for the part, and a move is finished only by its own mover. Each decision is spent by the move that carried it out, whatever its outcome. The effect is
//!    acted on once for its receipt, in the one register the segments keep too (`INV-8`), and only on a receipt
//!    that is its own; the part is resolved once all its value moved.
//!
//! **Against the contract at `T-020-01f`.** A decision names its part; nothing is decided or moved while any of
//! the part's value is in motion (a segment handed over with no final outcome, `part-waits-for-value-in-motion`); a
//! resolution moves the whole of what the part holds, since a part is resolved once; a resolution's unknown outcome
//! is recorded `unanswered`, reported by its mover and confirmed by another actor, each through policy
//! (`StuckOrders::report_outcome`, `confirm_outcome`) and each on its own statement, and then its final result; and
//! a part all of whose value moved records `stuck_resolved`. The ends are the authorisation in force for each part,
//! its origin account intake's. Each decision names a transaction of its own, drawn fresh from the register the
//! segments draw theirs from, never a round's, a move's or another resolution's, and bound to no segment
//! (`stuck-resolution-transaction-is-its-own`); its move's effect goes under it, and its outcome's evidence is two
//! providers' results about the order and that transaction, made after the effect. The production [`Resolutions`]
//! asks its provider under that transaction.
//!
//! **A segment's silent move** (`AC-6`). A segment's `move_value` whose outcome is unknown has its `unanswered`
//! result recorded by the segments, and holds the part back from any decision while it may still move. Its mover,
//! the actor whose request policy permitted, reports it ([`Stuck::report_segment_outcome`]) and another actor, of
//! another party and login, confirms it ([`Stuck::confirm_segment_outcome`]), each through policy and each on its
//! own result about the segment's transaction, made after the move; the segments then record its final result and
//! the segment's input ([`Segments::confirmed_failed`]), the one writer of a segment's results, and the part can be
//! decided. A move confirmed done is taken only through [`Stuck::confirm_segment_done`]: the provider's late result,
//! which the segments took ([`Segments::late_statement`]), is graded through `CMP-EVIDENCE` as any settlement is
//! and held to its tuple's floor before anything is asked of policy, and only then do the segments record the final
//! result and the segment's input ([`Segments::confirmed_done`]); a done that grades to nothing yet, or below the
//! floor, waits, held, and nothing is recorded. A done is confirmed on the moving provider's own statement too, the very
//! one its report rests on, by another actor of another party and login (`REQ-AUZ-4`), but only narrowly: the statement
//! is a verified one by the segment's provider about the move's own transaction, saying it settled
//! ([`ResolveError::NotTheProvidersOwn`] otherwise). Before anything is graded, and so before any reader is asked, the
//! node the route's own plan pays the segment into must be an inner node on the operator's public list with a
//! registered holding account in force that has an address ([`ResolveError::NoRegisteredAccountToHoldItTo`] otherwise:
//! a final deposit, a node taken off the list, a node with no account in force, an account with no address), since a
//! question naming no address would let a reader tie a transfer to any. It then grades late at grade 1, a public record
//! Core checked whatever the tuple's floor, whose movement went to that account's address as it stands now
//! (`Segments::graded_into_its_registered_account`). The registered side of that comparison never comes from the
//! reader; the destination it is compared with is the movement's as the reader reported it, so the trust in the reader
//! to report the chain correctly remains, as for any public record. Core asks the reader for the transfer into the
//! account in force, so an honest reader ties nothing to another address, nor to an account replaced since: below grade
//! 1, or on a movement another segment's evidence relies on, the done waits (`Ungraded`). A movement a reader tied
//! anyway, to another address than it was asked about, is refused ([`ResolveError::NotToTheRegisteredAccount`]). Either
//! way no evidence entry, no confirmation, no permit and no result is recorded, though the reads and questions asked
//! may be on the log, policy is asked nothing, and the report stands. On the provider's own statement, then, `Ungraded`
//! can also mean the value went to another address, or that the account was registered anew since it moved: before any
//! retry the operator compares the transaction's destination on the network with the registered account, the whole
//! address (all 40 hex digits on an EVM network), and where they differ stops and escalates, neither retrying nor
//! registering an account to make it pass. Where the account was registered anew after the value reached the old one,
//! the one recovery is to confirm on another maker's statement, where one exists; otherwise stop and escalate: nobody
//! registers the old address again. Core has no node-level control that stops new orders into a node while it stays
//! listed: taking the node off the operator's public list, or its network off the list of networks, blocks the
//! confirmation itself ([`ResolveError::NoRegisteredAccountToHoldItTo`], or grading stopping short), and an order
//! already accepted can still be handed into the node. Taking the providers that pay into the node out of the catalogue
//! is a coarser lever, which would likely also block the confirmation where one of them is the moving provider. A
//! node-level pause of intake is a possible future change. Before another holding account is registered for a node, the
//! operator checks that no movement into it is unsettled (no segment handed in and not settled, no confirmation
//! pending) and waits if one is: Core doesn't check this.
//! A failed is never confirmed on its own report's evidence, nor a stuck resolution's move. Before
//! the part is declared stuck, the move's own provider's answer to Core's status question that says it settled, and
//! grades at or above its tuple's floor, settles it by Core alone, on the same path
//! ([`Segments::answer_settles`], #634); once stuck, only the report and the confirmation do.
//!
//! **A report that is wrong** (`T-020-20`). A move's outcome is reported once and its report stands until another
//! actor of another party and login confirms it ([`Stuck::confirm_outcome`]) or declines it
//! ([`Stuck::decline_outcome`], [`Stuck::decline_segment_outcome`]), naming the report and its own evidence, each
//! through policy. A decline settles nothing and frees nothing: the part stays held, and only after it is a new
//! report of the move admitted, counting a version beyond every one made before, which a confirmation names as it
//! names the report it confirms. The reporter can't withdraw its own report (a decline is of another party and
//! login than its reporter's), and a declined report is never confirmed. The evidence a report or a confirmation
//! names is held to the outcome claimed ([`Stated::outcome`]): a report rests on a statement stating the outcome it
//! reports, a confirmation on one stating the outcome of the report it confirms or, where it is another maker's and
//! so states none of the move's, on any, for the outcome the report named; a segment's done may rest on the report's
//! own evidence, held as the silent move's paragraph says.
//! The order Core follows takes each part's `stuck_resolved` ([`Segments::observe`]), and a part its resolution
//! ended is never handed over or timed again.
//!
//! **A dispute** (`T-020-12`'s seam): `Stuck::declare_dispute` records a part declared stuck in a dispute over who
//! carries a reversal (`REQ-ORD-11`), as [`Stuck::no_route`] records a part left no route, so it is resolved as any
//! stuck part. It is visible in this crate alone, reached only through [`crate::reversal::Reversals::dispute`], which
//! asks policy and takes the permit first (`T-020-69`).
//!
//! **The production mover** (`T-020-16`): [`Mover`] carries a decided `deliver` out on the platform, in place of
//! [`Unbuilt`], which fails every resolution. It runs only on an effect the log admitted on a stuck move's permit; see
//! its module for what it hands the provider and how each answer maps to [`Resolved`].
//!
//! **Gaps.** Policy's stuck rules are built (`T-021-06`, `T-021-09`); the roles a decider, mover, confirmer and
//! decliner may hold are its. A mover can't withdraw its own report: only a confirmer's decline lets another stand.
//! A part's `stuck_resolved` cites an evidence entry of the log's where the resolution's done rests on a statement
//! Core took ([`Resolutions::evidence_of`], [`Stuck::confirm_outcome`]); a [`Resolutions`] that names none leaves it
//! a bare id, which the log refuses since `T-020-30` holds it to an entry, so the part stays stuck. The hand-on's mover is
//! `T-020-17`'s.
//!
mod command;
mod handing;
mod journal;
mod mover;
mod party;
mod reopen;
mod timing;
mod view;

use std::collections::{BTreeMap, BTreeSet};

use rutent_contracts::core_internal::calls::{
    AppendFailure, Decisions, Delivery, Evidence, Operator, OutcomeDeclines, Reads, StuckOrders,
};
use rutent_contracts::core_internal::{
    Action, Actor, Answer, Decided, Decision, Destination, Difference, Effect, Entry, MoveOutcome,
    Outcome, OutcomeConfirmation, OutcomeDecline, OutcomeReport, Permit, Raise, ReadCheck,
    ReadOutcome, Receipt, Resolution, Role, StuckBasis, StuckDecide, StuckMove, What,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::{Denomination, EvidenceGrade, NodeRef, SafeInteger};
use rutent_contracts::router_api::{
    Amount, DecisionRecord, Endpoint, Id, OperationKind, Timestamp,
};
use rutent_contracts::state_machine::{
    self as stm, Observed, OrderState, RecordedInput, ResolvedTo, SegmentState, Source, SourceKind,
    Standing, StateMachine, StuckReason, Subject,
};
use rutent_router::quote::declared_times;
use rutent_stm::Stm;

use crate::recalc::Recalculation;
use crate::rounds::{Fresh, Issued, OperatorKey};
use crate::segments::{
    Confirmed, ConfirmedDone, Grading, Live, Modules, NotIntoTheRegisteredAccount, Segments,
    SegmentsError, Short, StatusError, Uses,
};
use crate::snapshot::{Clock, Exposures, HoldError, OrchestrationLog, Reading};

pub use command::{
    ConfirmedReport, confirm_stuck_outcome, decide_stuck, decline_stuck_outcome, move_stuck,
    report_stuck_outcome,
};
pub use handing::{
    AcceptedRoute, HandingOn, Linked, LinkedRoutes, LogRead, OperatorSigns, Show, Wallets,
    Withdrawals, ask_the_reserve, refusal_class,
};
pub use journal::{APPEND_TRIES, is_receipt_of};
use journal::{NO_TIME, Step};
pub use mover::{
    Delivering, Facts, Guard, HandOnRefusal, HandOnStartAsk, Held, Holder, Kind, LiveEntry, Mover,
    NotTaken, Ports, RefusalClass, ReserveHanding, ReserveReads, ReserveStartError, ReserveStarted,
    ReserveStarts, Reserved, ShowStart, Stated, Withdrawn, owns_private, private_to,
};
pub use party::Recorded;
pub use timing::{
    Change, FLOOR_SECONDS, HISTORY, History, MATERIAL_BPS, WINDOW, material, over_time, p99,
};
pub use view::{StuckValue, rank};

/// What the stuck orders reach. The assembly builds it; Core's clock, segments and exposures are those the rest of
/// Core uses.
pub struct Parts<'a> {
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// Orchestration's handle on the log.
    pub log: &'a mut dyn OrchestrationLog,
    /// Fresh identifiers: records, raises, requests and resolutions' transactions.
    pub fresh: &'a mut dyn Fresh,
    /// The transactions the routing rounds asked under: no resolution's is one of them.
    pub issued: &'a Issued,
    /// The segments Core handed over, and the orders it follows.
    pub segments: &'a mut Segments,
    /// Core's record of value in flight: a stuck order is marked there, and a resolution releases what it held.
    pub exposures: &'a mut Exposures,
}

/// A part a recalculation left with no route, to record (`REQ-ORD-28`).
#[derive(Debug, Clone, Copy)]
pub struct NoRouteLeft<'a> {
    /// The order.
    pub order: &'a Id,
    /// The part.
    pub part: &'a Id,
    /// What the recalculation answered: only `NoRouteLeft`, `NoRoute` and `Rejected` leave no route.
    pub outcome: &'a Recalculation,
    /// The order's last decision record, which the input cites where the outcome names none (past the bound,
    /// nothing was routed): the one the part's route rests on.
    pub last_record: &'a Id,
    /// Core, acting on its own account: who writes the input.
    pub core: &'a Actor,
}

/// A part to time (`REQ-ORD-29`): the route it runs, as [`Live`] names it.
#[derive(Debug, Clone, Copy)]
pub struct Watching<'a> {
    /// The order.
    pub order: &'a Id,
    /// The part.
    pub part: &'a Id,
    /// The id Core gave each of the part's segments, in the route's order.
    pub segments: &'a [Id],
    /// The router's recorded decision that chose the route: its advertised times.
    pub record: &'a DecisionRecord,
    /// The part's place in the chosen candidate.
    pub at: usize,
    /// Core, acting on its own account: who writes the records.
    pub core: &'a Actor,
}

/// A part declared stuck over time: the warning the operator is handed, with the figures behind it
/// (`REQ-ORD-29`, `REQ-ORD-6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StuckCalled {
    /// The order.
    pub order: Id,
    /// The part.
    pub part: Id,
    /// The segment whose funds took too long.
    pub segment: Id,
    /// Its provider, which holds the funds.
    pub provider: Id,
    /// What the clock ran on.
    pub basis: StuckBasis,
    /// The figure it ran on, in seconds: the p99, or the advertised time.
    pub figure_seconds: u64,
    /// How long the funds had been held, in seconds. For a segment held unread whose start can't be read it was never
    /// measured: it is the least value over the bound (twice the figure, plus one), not an observed hold.
    pub held_seconds: u64,
    /// The receipt of the `stuck_call` entry.
    pub call: Receipt,
    /// The receipt of the `stuck_declared` input.
    pub input: Receipt,
}

/// What timing a part found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Watch {
    /// No segment of the part is over its time.
    Running,
    /// The part was declared stuck now: the warning.
    Stuck(Box<StuckCalled>),
    /// The part was stuck already.
    AlreadyStuck,
}

/// A part's `no_route` recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRouteRecorded {
    /// The state the part went to: stuck, or waiting for the customer (`REQ-ORD-43`).
    pub state: OrderState,
    /// The receipt of the input's entry.
    pub receipt: Receipt,
}

/// A material change in a tuple's p99 raised to the operator (`REQ-ORD-6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raised {
    /// The raise.
    pub raise: Raise,
    /// Whether it reached the operator.
    pub delivered: bool,
    /// The receipt of its entry.
    pub receipt: Receipt,
}

/// Why something stuck couldn't be recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StuckError {
    /// The recalculation's answer leaves a route: nothing is recorded.
    RouteLeft,
    /// Core follows no such order, or the order has no such part.
    Unknown,
    /// The part is stuck already.
    AlreadyStuck,
    /// The state machine wouldn't take the input from the part as it stands: nothing is recorded.
    NotApplicable(stm::Outcome),
    /// The record it would rest on isn't one the route names.
    Plan(&'static str),
    /// The log refused or failed an append. One the log can't take now is kept, and the next call appends it as
    /// built.
    Append(AppendFailure),
    /// An identifier Core holds isn't one the state machine's input can carry.
    Id(&'static str),
    /// The authorisation isn't the order's as Core follows it: another destination, or another origin reserve, or
    /// an order whose first segment isn't a withdrawal from an outer node, where the order has an origin to name: a
    /// route handed on has no withdrawal segment at all (the holding account's withdrawal isn't one of its segments,
    /// `T-016-05`), and its authorisation names no origin.
    NotItsAuthorisation,
}

impl From<AppendFailure> for StuckError {
    fn from(failure: AppendFailure) -> Self {
        StuckError::Append(failure)
    }
}

impl<'a> Settling<'a> {
    /// The segments' own parts, made of what the stuck orders' `parts` share and what this holds, with the segments
    /// themselves apart.
    fn parts<'p>(
        &'p mut self,
        parts: &'p mut Parts<'_>,
    ) -> (&'p mut Segments, crate::segments::Parts<'p>) {
        (
            &mut *parts.segments,
            crate::segments::Parts {
                clock: parts.clock,
                catalogue: self.catalogue,
                log: &mut *parts.log,
                evidence: &mut *self.evidence,
                decisions: &mut *self.decisions,
                modules: &mut *self.modules,
                uses: &mut *self.uses,
                grading: &mut *self.grading,
                operator_key: &mut *self.operator_key,
                fresh: &mut *parts.fresh,
                issued: parts.issued,
                exposures: &mut *parts.exposures,
                channel: &mut *self.channel,
            },
        )
    }
}

/// A decide step to ask (`REQ-AUZ-4`).
#[derive(Debug, Clone, Copy)]
pub struct Deciding<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// Its stuck part.
    pub part: &'a Id,
    /// Who decides.
    pub decider: &'a Actor,
    /// The outcome decided.
    pub resolution: &'a Resolution,
    /// The evidence relied on, by digest in the evidence store: at least one, each once.
    pub evidence: &'a [Digest],
}

/// A reported outcome to confirm (`REQ-AUZ-4`).
#[derive(Debug, Clone, Copy)]
pub struct Confirming<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// The decide step's decision the move carried out.
    pub carries_out: &'a Decided,
    /// Who confirms the outcome: of another party and login than the mover.
    pub confirmer: &'a Actor,
    /// The outcome the confirmer read in the report it confirms.
    pub outcome: Resolved,
    /// The version of the report it confirms ([`Moved::AwaitsConfirmation`]).
    pub report: u64,
    /// The evidence the report it confirms named.
    pub reported_with: &'a Receipt,
    /// The evidence the confirmation relies on: a verified statement about the move's order and part, another than
    /// the report's, by another maker (`outcome-confirmation-rests-on-its-report`), with what it states of the move.
    pub evidence: &'a Stated,
    /// Core, which writes the result.
    pub core: &'a Actor,
}

/// A report of a stuck resolution's move to decline (`REQ-AUZ-4`, `T-020-20`): by an actor of another party and login
/// than its reporter, naming the report and its own evidence.
#[derive(Debug, Clone, Copy)]
pub struct Declining<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// The decide step's decision the move carried out.
    pub carries_out: &'a Decided,
    /// Who declines.
    pub decliner: &'a Actor,
    /// The outcome the decliner read in the report it declines.
    pub outcome: Resolved,
    /// The version of the report it declines.
    pub report: u64,
    /// The evidence the report it declines named.
    pub reported_with: &'a Receipt,
    /// The evidence the decline relies on: a verified statement about the move's order and part, another than the
    /// report's, by another maker.
    pub evidence: &'a Stated,
}

/// A segment's report to decline (`REQ-AUZ-4`, `T-020-20`).
#[derive(Debug, Clone, Copy)]
pub struct DecliningSegment<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// Its stuck part.
    pub part: &'a Id,
    /// The segment whose move's outcome was reported.
    pub segment: &'a Id,
    /// Who declines.
    pub decliner: &'a Actor,
    /// The outcome the decliner read in the report.
    pub outcome: Resolved,
    /// The version of the report it declines.
    pub report: u64,
    /// The evidence the report named.
    pub reported_with: &'a Receipt,
    /// The evidence the decline relies on: another statement than the report's, by another maker.
    pub evidence: &'a Stated,
}

/// What settling a segment's move confirmed done reaches beyond the stuck orders' own [`Parts`] (whose log, clock,
/// identifiers, exposures and segments it shares): what the segments' settlement uses, the grading of its evidence
/// among it, and the part of the order's chosen route the segment is on ([`Stuck::confirm_segment_done`]).
pub struct Settling<'a> {
    /// The catalogue: a result is attributed by its keys.
    pub catalogue: &'a rutent_prov::catalogue::Catalogue,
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
    /// The operator key.
    pub operator_key: &'a mut dyn OperatorKey,
    /// The operator's channel, which a charge above its formula is raised to.
    pub channel: &'a mut dyn Operator,
    /// The part as Core runs it.
    pub live: &'a Live<'a>,
}

/// What a segment's confirmation reaches beyond the stuck orders' own [`Parts`]: the platform the segment ends on, and,
/// for a done, what its settlement uses.
enum Reaching<'r, 'a> {
    Modules(&'r mut dyn Modules),
    Settling(&'r mut Settling<'a>),
}

/// A segment's move of unknown outcome to report, the silent `move_value` of `AC-6` (`REQ-AUZ-4`).
#[derive(Debug, Clone, Copy)]
pub struct Reporting<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// Its stuck part.
    pub part: &'a Id,
    /// The segment whose move's outcome is unknown.
    pub segment: &'a Id,
    /// Who reports: the move's mover, the actor whose request policy permitted, or one of its accountable party
    /// (`outcome-report-rests-on-its-move`).
    pub reporter: &'a Actor,
}

/// A segment's reported outcome to confirm (`REQ-AUZ-4`).
#[derive(Debug, Clone, Copy)]
pub struct ConfirmingSegment<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// Its stuck part.
    pub part: &'a Id,
    /// The segment whose move's outcome was reported.
    pub segment: &'a Id,
    /// Who confirms: of another party and login than the reporter.
    pub confirmer: &'a Actor,
    /// The outcome the confirmer read in the report.
    pub outcome: Resolved,
    /// The version of the report it confirms ([`Moved::AwaitsConfirmation`]).
    pub report: u64,
    /// The evidence the report named.
    pub reported_with: &'a Receipt,
    /// The evidence the confirmation relies on: another statement than the report's, by another maker; or, for a done
    /// ([`Stuck::confirm_segment_done`]), the report's own, the moving provider's own settled answer.
    pub evidence: &'a Stated,
    /// Core, which writes the result and the input.
    pub core: &'a Actor,
}

/// A move step to carry out (`REQ-AUZ-4`).
#[derive(Debug, Clone, Copy)]
pub struct Moving<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// The decide step's decision it carries out.
    pub carries_out: &'a Decided,
    /// Who moves the value.
    pub mover: &'a Actor,
    /// Core, which writes the effect and its result.
    pub core: &'a Actor,
}

/// Why a step of a resolution was refused before anything moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// Core declared no such part stuck, or the part isn't stuck in the order Core follows.
    NotStuck,
    /// The part was resolved already: its value moved on a resolution.
    Resolved,
    /// The decision names no evidence, or names an item twice.
    NoEvidence,
    /// The resolution delivers elsewhere than the order's destination or its origin.
    ElsewhereThanItsEnds,
    /// Core holds no destination and origin for the order ([`Stuck::follow`]): nothing is decided for it.
    NoEnds,
    /// The resolution moves another asset, more than the part still holds, or through a provider that isn't the
    /// part's.
    NotItsValue,
    /// A segment of the part was handed over and has no final outcome: its value may still be in motion, and nothing
    /// is decided or moved for the part until that outcome is settled (`part-waits-for-value-in-motion`).
    ValueInMotion(Id),
    /// A move of the part is in progress: nothing more is decided or moved for it until it ends.
    MoveInProgress,
    /// A move of the part ended with its outcome unknown: the part stays held, and nothing more is decided or moved
    /// for it until the outcome is known.
    OutcomeUnknown,
    /// Policy's answer is to another request than the one Core sent: it is kept for nothing.
    NotItsAnswer,
    /// The move names no decide step Core holds permitted for this order: one never asked, refused, not known, or
    /// of another order (`REQ-AUZ-4`).
    NoDecision,
    /// The mover acts for the decider's accountable party: one party would both decide and move (`REQ-AUZ-4`,
    /// ADR-0011).
    SameParty,
    /// The mover is the decider's own login, under another stated party: one actor would both decide and move
    /// (`REQ-AUZ-4`).
    SameLogin,
    /// A move in progress is taken on again only by the mover policy permitted it to (`REQ-AUZ-4`).
    NotTheMover,
    /// A confirmation names another report than the mover's current one: another outcome, version or evidence.
    /// Nothing is recorded.
    NotTheReport,
    /// A move's reports have run out of versions: no further report is taken, so none is ever confused with another.
    ReportsExhausted,
    /// The move's outcome was reported already: a move's outcome is reported once, and its report stands until it is
    /// confirmed (`one-report-per-effect`).
    AlreadyReported,
    /// The segment named has no move whose outcome is unknown with its `unanswered` result recorded, or isn't a
    /// segment of the part: there is nothing to report or confirm.
    NotUnknown,
    /// A segment's move confirmed done through [`Stuck::confirm_segment_outcome`]: done settles the segment, which
    /// takes graded evidence, so it is taken only through [`Stuck::confirm_segment_done`]; here only failed is, failing
    /// closed, and the part stays held.
    DoneNeedsEvidence,
    /// The evidence names a statement that states another outcome than the one claimed, or, for a report, none of the
    /// move's own: nothing is recorded (`REQ-ORD-1`, `T-020-16`'s gap 5).
    EvidenceStatesAnother,
    /// The report was declined, so it is confirmed or declined no more, and a new report is not the declined one made
    /// again: its confirmer's decline stands (`REQ-AUZ-4`).
    ReportDeclined,
    /// A segment's move confirmed done whose provider's late result grades to nothing yet or below its tuple's floor,
    /// or which Core took no late result of: it settles nothing, and the part stays held, the report standing (`REQ-ORD-1`, `REQ-ORD-33`).
    /// On the moving provider's own statement, below grade 1 too, or on a movement another segment's evidence relies on;
    /// and since Core asks the reader for the transfer into the registered account in force, it can also mean the value
    /// went to another address, or that the account was registered anew since it moved. The operator compares the
    /// transaction's destination on the network with the registered account, the whole address (all 40 hex digits on an
    /// EVM network), before any retry; where they differ, stops and escalates, neither retrying nor registering an
    /// account to make it pass. No evidence entry, no confirmation, no permit and no result is recorded; the reads and
    /// questions asked may be on the log.
    Ungraded(Option<Short>),
    /// A done confirmed on the report's own evidence, a statement that isn't the moving provider's own: not a verified
    /// statement made by the segment's provider about the move's own transaction. Nothing is recorded and policy is
    /// asked nothing (`REQ-AUZ-4`).
    NotTheProvidersOwn,
    /// A done confirmed on the moving provider's own statement whose movement Core saw, graded at grade 1, and which
    /// went elsewhere than the address of the registered holding account in force of the node the route pays into: the
    /// destination the reader reported isn't that address, as when a reader ties a transfer to another address than the
    /// one it was asked about, or the grading names an account registered before the one in force. No older account
    /// stands in for it. No evidence entry, no confirmation, no permit and no result is recorded, though the reads and
    /// questions asked may be on the log; policy is asked nothing, and the report stands (`REQ-AUZ-4`, `REQ-CAT-23`). As
    /// for `Ungraded`, the operator compares the destination on the network with the registered account, all of it,
    /// and escalates where they differ.
    NotToTheRegisteredAccount,
    /// A done confirmed on the moving provider's own statement where there is no registered account to hold its movement
    /// to: the node the route's own plan pays the segment into is no inner node (a final deposit, paid out to the route's
    /// destination), or is no public end (taken off the operator's public list, even after the value moved into its
    /// account, which stays on record), or holds no account in force, or one with no address. Refused before it is
    /// graded, so before any reader is asked: nothing is recorded, policy is asked nothing, and the report stands
    /// (`REQ-AUZ-4`, `REQ-CAT-23`). Listing the node again also opens it to new orders: a decided change, never a quick
    /// fix.
    NoRegisteredAccountToHoldItTo,
    /// The effect was acted on already (`INV-8`).
    AlreadyActed(Receipt),
    /// The source of fresh identifiers repeats ones Core used: no transaction of its own is drawn for the
    /// resolution, and nothing is decided.
    NoFreshTransaction,
    /// The evidence is a statement by a maker the order doesn't involve: a provider none of its routes ran, no holder
    /// of a holding account its value rested at, no publisher of a node it crossed, or a maker the log holds no
    /// statement of (`REQ-AUZ-4`, `confirmer-evidence-party`). Nothing is recorded, policy is asked nothing, and the
    /// part stays held.
    OutsideTheOrder,
    /// A confirmation's or decline's evidence is by the party that made the report's own: the reporter's party can't
    /// bear out, or bear down, its own word (`REQ-AUZ-4`, `confirmer-evidence-party`).
    ReportersOwnParty,
    /// The statement named as evidence wasn't taken (`T-030-18`): not attributable, not a result, of another
    /// transaction, or one that doesn't count. Nothing is recorded and policy is asked nothing.
    StatementNotTaken(NotTaken),
    /// The log or policy refused or failed an append. Nothing moved; where an effect was built, it is kept, and the
    /// next call goes on from it.
    Append(AppendFailure),
}

impl From<AppendFailure> for ResolveError {
    fn from(failure: AppendFailure) -> Self {
        ResolveError::Append(failure)
    }
}

/// How a resolution's move was carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    /// The value moved as the decision named.
    Done,
    /// It didn't: nothing moved, and the part's value stays held. Its decision is spent.
    Failed,
    /// Whether it moved is unknown: the part stays held, its decision spent, and nothing more is decided or moved
    /// for it until the outcome is known. No result is recorded yet.
    Unknown,
}

/// What a move step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    /// Policy didn't permit it: nothing was recorded as an effect, and nothing moved.
    NotPermitted(Answer),
    /// Its mover reported the outcome of a move of unknown outcome: nothing is recorded and the part stays held until
    /// an actor of another party and login confirms it ([`Stuck::confirm_outcome`]), naming this report.
    AwaitsConfirmation {
        /// The report's version: each report of the move counts one more, and a confirmation names the one it
        /// confirms.
        report: u64,
    },
    /// Its confirmer declined the report: it settled nothing and freed nothing, the part stays held, and a new report
    /// of the move stands in its place once made ([`Stuck::known_outcome`]).
    Declined {
        /// The version of the report declined.
        report: u64,
    },
    /// The effect was recorded and carried out.
    CarriedOut {
        /// The receipt of the `resolve_stuck` effect's entry.
        effect: Receipt,
        /// How it went.
        resolved: Resolved,
        /// The receipt of its `result` entry; none while its outcome is unknown.
        result: Option<Receipt>,
    },
}

/// What a move step hands the mover besides the effect: whose order and part it is, and Core as the actor that writes
/// what it records.
#[derive(Debug, Clone, Copy)]
pub struct Carrying<'a> {
    /// The stuck order.
    pub order: &'a Id,
    /// Its stuck part.
    pub part: &'a Id,
    /// Core, which writes what the move records.
    pub core: &'a Actor,
    /// Whether the effect was acted on by an earlier call: this call is a re-entry. A mover that holds no record of
    /// the effect then cannot know what its predecessor handed over, and must not hand it over again.
    pub again: bool,
}

/// What carries a stuck order's resolution out: the value moved as the effect's action names it, by the provider it
/// names. It holds the [`Effect`] it carries out, whose entry the log admitted only on a stuck move's permit
/// (`REQ-AUZ-1`, `REQ-AUZ-4`).
///
/// A call that answers an error stopped before its outcome was kept, because the log couldn't take something now: it
/// is called again with the same effect, and goes on from where it stopped, never handing the provider what it handed
/// it already (`INV-8`). The first call is the one the effect was acted on for: [`Stuck`] marks it acted on once, in
/// the register the segments keep too, and the mover is answerable for the rest.
pub trait Resolutions {
    /// Moves the value `effect` resolves, and records what the move gave back through `parts`' log.
    fn resolve(
        &mut self,
        parts: &mut Parts<'_>,
        carrying: &Carrying<'_>,
        effect: &Effect,
    ) -> Result<Resolved, AppendFailure>;

    /// The receipt of the statement a `deliver`'s done rests on, once `effect` is done: the provider's own answer, as
    /// the log holds it attributed. The part's `stuck_resolved` cites an entry of the log's resting on it
    /// (`REQ-ORD-39`). None where the mover keeps no statement, which leaves the citation a bare id the log refuses.
    fn evidence_of(&self, effect: &Receipt) -> Option<Receipt> {
        let _ = effect;
        None
    }

    /// Whether a call for `effect` may already have handed the provider the operation. A mover that knows it handed
    /// nothing says so, and [`Stuck`] then reads the part's ends again before it goes on (the customer may have
    /// replaced them while the move stalled); the default is that it may have.
    fn may_have_handed_over(&self, effect: &Receipt) -> bool {
        let _ = effect;
        true
    }
}

/// No way to carry a resolution out: each fails, so nothing moves and the part's value stays held. The production
/// one is [`Mover`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Unbuilt;

impl Resolutions for Unbuilt {
    fn resolve(
        &mut self,
        _parts: &mut Parts<'_>,
        _carrying: &Carrying<'_>,
        _effect: &Effect,
    ) -> Result<Resolved, AppendFailure> {
        Ok(Resolved::Failed)
    }
}

/// What the provider of a segment of a stuck order reads of it (`REQ-ORD-6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderView {
    /// The order.
    pub order: Id,
    /// The part the segment is of.
    pub part: Id,
    /// The segment.
    pub segment: Id,
    /// The part's state.
    pub part_state: OrderState,
    /// The segment's state.
    pub segment_state: SegmentState,
    /// The receipt of the platform's own record that the segment's operation ended with no answer, where it did
    /// (`REQ-ORD-1`, `REQ-MDL-8`): what an outcome unknown cites.
    pub platform_record: Option<Receipt>,
}

/// A part Core declared stuck, or left waiting by `no_route`.
#[derive(Debug, Clone)]
struct Declared {
    state: OrderState,
    since: Reading,
    /// The part's segments, and the providers they run at.
    segments: Vec<(Id, Id)>,
    /// What its resolutions moved so far, by asset.
    moved: Vec<(Denomination, Amount)>,
    /// The move of the part in progress, by the request its decision answered.
    in_motion: Option<String>,
    resolved: bool,
}

/// The figures behind a call over time, before the log gave their receipts.
#[derive(Debug, Clone)]
struct Call {
    segment: Id,
    provider: Id,
    basis: StuckBasis,
    figure_seconds: u64,
    held_seconds: u64,
}

/// A part's declaration built, kept until the log takes it.
#[derive(Debug, Clone)]
struct Pending {
    call: Option<(Step, Call)>,
    input: Step,
    recorded: RecordedInput,
}

/// A decide step policy permitted, kept for its move.
#[derive(Debug, Clone)]
struct Kept {
    request: StuckDecide,
    part: Id,
    decision: Id,
}

/// A part's two ends, from Core's records: the destination the authorisation in force for it names, and its origin,
/// the account that authorisation names at its origin reserve, at the outer node the part's withdrawal took the value
/// from. As the log reads them (`delivery-goes-to-the-parts-ends`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ends {
    destination: Destination,
    /// None where the authorisation names no origin account, or the part starts with no withdrawal from an outer
    /// node, as a route handed on doesn't (no segment of it is a withdrawal): no delivery back to the origin is
    /// admitted then.
    origin: Option<Destination>,
}

impl Ends {
    /// Whether a resolution may deliver to `to`: the part's destination exactly, or its origin exactly.
    fn takes(&self, to: &Destination) -> bool {
        *to == self.destination || self.origin.as_ref() == Some(to)
    }
}

/// The input a withdrawal names the payer's account by, the account the value came from: the name provider-role's
/// fixtures and the simulated providers use. provider-role names no input itself (a tuple's terms list the ones
/// its operations require), so a contract-named key for it would be a provider-role item.
pub const PAYER_ACCOUNT: &str = "payer.bank_account";

/// A mover's report of a move's outcome, once unknown, that policy permitted: what it says, the evidence it names,
/// its version, and the receipt of its decision's entry, which the confirmation cites.
#[derive(Debug, Clone)]
struct Report {
    outcome: Resolved,
    evidence: Receipt,
    version: u64,
    receipt: Receipt,
}

/// A move from its permit until its result is recorded.
#[derive(Debug, Clone)]
struct InMotion {
    order: Id,
    part: Id,
    /// Who moves it: only that mover takes the move on again.
    mover: Actor,
    /// The outcome its mover reported, after it was unknown, with the evidence named and the report's version:
    /// recorded, the part resolved or freed, only once another actor confirms that very report. A later report
    /// replaces it.
    reported: Option<Report>,
    /// How many reports its mover made.
    reports: u64,
    /// The reports a confirmer declined, each settling nothing: none is confirmed, and none is made again.
    declined: Vec<Report>,
    /// What a done rests on, the receipt of the statement the part's `stuck_resolved` cites an entry resting on:
    /// the provider's own answer, or the statement a confirmed report named.
    done_on: Option<Receipt>,
    /// Its `unanswered` result, once its outcome was unknown: the first of its two results.
    unanswered: Option<Step>,
    /// Why the move was dropped before it acted, its effect recorded: its result is recorded `failed`, since it
    /// never took effect, and then the move answers this.
    dropped: Option<ResolveError>,
    effect: Step,
    /// Whether the effect was acted on: marked in the register once, the first time the mover was called for it.
    acted: bool,
    action: Action,
    permit: Permit,
    resolved: Option<Resolved>,
    result: Option<Step>,
}

/// The settlement history, by tuple, and the baselines its p99 changes are measured from.
#[derive(Debug, Clone, Default)]
struct Timings {
    seen: BTreeSet<(String, String)>,
    /// Each tuple's settlement history.
    tuples: BTreeMap<String, History>,
    /// The settlement each tuple's baseline rests on.
    baseline: BTreeMap<String, Receipt>,
    /// Raises delivered whose entry the log hasn't taken yet: appended as built, never raised again.
    raises: Vec<(Step, Raise, bool)>,
}

/// Core's record of stuck orders, kept across orders by the assembly, and rebuilt from the log by a Core that reopens
/// ([`Stuck::reopened`], `T-020-46`), as [`Segments`] is.
#[derive(Debug, Clone, Default)]
pub struct Stuck {
    declared: BTreeMap<(String, String), Declared>,
    pending: BTreeMap<(String, String), Pending>,
    timings: Timings,
    kept: BTreeMap<String, Kept>,
    moving: BTreeMap<String, InMotion>,
    /// Each order's destination and origin, from Core's records ([`Stuck::follow`]).
    ends: BTreeMap<(String, String), Ends>,
    /// Each part's `stuck_resolved` input, built once its value all moved, kept until the log takes it, with the
    /// evidence entry it cites, which is appended first.
    resolving: BTreeMap<(String, String), Resolving>,
    /// The report policy permitted of each segment's move of unknown outcome, by order and segment, until it is
    /// confirmed or declined (`AC-6`).
    segment_reports: BTreeMap<(String, String), (Actor, Report)>,
    /// How many reports each segment's move had made, and those a confirmer declined (`T-020-20`).
    segment_history: BTreeMap<(String, String), (u64, Vec<Report>)>,
    /// The segment moves whose confirmation policy permitted, whose outcome the segments haven't recorded yet: a
    /// retried confirmation goes on to record it and asks policy nothing more.
    segment_confirmed: BTreeMap<(String, String), Permitted>,
    /// The parts a Core that reopened found resolved by a `done` move whose `stuck_resolved` the log doesn't hold
    /// (`T-020-46`): finished by [`Stuck::finish_reopened`].
    finishing: Vec<Finishing>,
}

/// A part all of whose value a `done` resolution moved, its `stuck_resolved` not in the log: the move's action, the
/// statement its done rests on, and the part's evidence entry where the log took it already.
#[derive(Debug, Clone)]
struct Finishing {
    order: Id,
    part: Id,
    action: Action,
    done_on: Option<Receipt>,
    evidence: Option<(Id, Receipt, Entry)>,
}

/// A confirmation policy permitted, bound to who it permitted: a retry skips policy only for exactly this one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Permitted {
    confirmer: Actor,
    version: u64,
    evidence: Receipt,
}

/// A part's `stuck_resolved`, built once, with the evidence entry it cites where Core holds a statement the done rests
/// on (`REQ-ORD-39`): the evidence is appended before the input.
#[derive(Debug, Clone)]
struct Resolving {
    evidence: Option<Step>,
    input: Step,
    recorded: RecordedInput,
}

impl Stuck {
    /// Nothing declared yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A test's plant: `part` of `order` held declared stuck since `since`, its value resting nowhere Core follows, as
    /// the watch declares a part over time.
    #[cfg(test)]
    pub(crate) fn plant_stuck(&mut self, order: &Id, part: &Id, since: Reading) {
        self.declared.insert(
            key(order, part),
            Declared {
                state: OrderState::Stuck,
                since,
                segments: Vec::new(),
                moved: Vec::new(),
                in_motion: None,
                resolved: false,
            },
        );
    }

    /// Whether Core declared `part` of `order` stuck and it is still unresolved.
    pub fn is_stuck(&self, order: &Id, part: &Id) -> bool {
        self.declared
            .get(&key(order, part))
            .is_some_and(|d| d.state == OrderState::Stuck && !d.resolved)
    }

    /// Records the `no_route` input of a part a recalculation left no route (see the module's docs). Built once and
    /// appended until the log takes it: a call that finds one kept appends it as built, once the part still takes
    /// it.
    pub fn no_route(
        &mut self,
        parts: &mut Parts<'_>,
        ask: NoRouteLeft<'_>,
    ) -> Result<NoRouteRecorded, StuckError> {
        let at = key(ask.order, ask.part);
        if self.pending.get(&at).is_some_and(|p| p.call.is_some()) {
            return Err(StuckError::AlreadyStuck);
        }
        if !self.pending.contains_key(&at) {
            let record = match ask.outcome {
                Recalculation::NoRouteLeft { .. } => ask.last_record.clone(),
                Recalculation::NoRoute { record } | Recalculation::Rejected { record, .. } => {
                    record.record.record_id().clone()
                }
                _ => return Err(StuckError::RouteLeft),
            };
            let observed = Observed::NoRoute {
                decision_record: stm_id(record.as_str())?,
            };
            let input = Self::part_input(parts, ask.order, ask.part, ask.core, observed)?;
            let entry = journal::built(
                ask.core,
                What::Input {
                    input: input.clone(),
                },
                &now(parts.clock)?,
                Outcome::Observed {},
            )?;
            self.pending.insert(
                at.clone(),
                Pending {
                    call: None,
                    input: Step::new(entry),
                    recorded: input,
                },
            );
        }
        let receipt = self.record_pending(parts, &at)?;
        let state = self
            .declared
            .get(&at)
            .map_or(OrderState::Stuck, |d| d.state);
        Ok(NoRouteRecorded { state, receipt })
    }

    /// Records a part declared stuck in a dispute over who carries a reversal (`REQ-ORD-11`), `T-020-12`'s seam: the
    /// `stuck_declared` input, `dispute`, built once and appended until the log takes it, as [`Stuck::no_route`]'s,
    /// so the part is declared here and resolved in the two steps as any stuck part. Nothing is rolled back.
    ///
    /// `decided` is the request id of policy's permitted `dispute_fault`, which the declaration carries as its record id
    /// so the log binds it to that decision alone (`dispute-rests-on-a-permitted-dispute`, `T-020-68`). Visible in this
    /// crate alone, and reached only through Core's decided path, [`crate::reversal::Reversals::dispute`], which asks
    /// policy and takes the permit first; the source scan's rule 4 holds that no function visible outside the crate
    /// reaches it otherwise (`T-020-69`, the milestone reviewer's check of `T-020-68`).
    pub(crate) fn declare_dispute(
        &mut self,
        parts: &mut Parts<'_>,
        order: &Id,
        part: &Id,
        core: &Actor,
        decided: &Id,
    ) -> Result<NoRouteRecorded, StuckError> {
        let at = key(order, part);
        if let Some(kept) = self.pending.get(&at)
            && !matches!(
                kept.recorded.observed,
                Observed::StuckDeclared {
                    reason: StuckReason::Dispute
                }
            )
        {
            return Err(StuckError::AlreadyStuck);
        }
        if !self.pending.contains_key(&at) {
            let observed = Observed::StuckDeclared {
                reason: StuckReason::Dispute,
            };
            let mut input = Self::part_input(parts, order, part, core, observed)?;
            input.record_id =
                stm::RecordId::new(decided.as_str()).ok_or(StuckError::Id("a record id"))?;
            let entry = journal::built(
                core,
                What::Input {
                    input: input.clone(),
                },
                &now(parts.clock)?,
                Outcome::Observed {},
            )?;
            self.pending.insert(
                at.clone(),
                Pending {
                    call: None,
                    input: Step::new(entry),
                    recorded: input,
                },
            );
        }
        let receipt = self.record_pending(parts, &at)?;
        let state = self
            .declared
            .get(&at)
            .map_or(OrderState::Stuck, |d| d.state);
        Ok(NoRouteRecorded { state, receipt })
    }

    /// Times the part (see the module's docs): learns the settlement history first, raising each material change in
    /// a tuple's p99 to `operator`, then declares the part stuck at its first segment whose funds are over their
    /// time. A declaration the log couldn't take is appended as built on the next call.
    pub fn watch(
        &mut self,
        parts: &mut Parts<'_>,
        operator: &mut dyn Operator,
        watching: Watching<'_>,
    ) -> Result<Watch, StuckError> {
        // Detection never holds up the clock: a raise the log can't take now waits for the next call, and `learn`
        // answers its failure when called on its own (`REQ-ORD-9`'s "only detects").
        let _ = self.learn(parts, operator, watching.core);
        let at = key(watching.order, watching.part);
        match self.pending.get(&at).map(|p| p.call.is_some()) {
            Some(true) => return self.finish_watch(parts, &at),
            // A `no_route` the log hasn't taken yet is appended as built, never overwritten.
            Some(false) => {
                self.record_pending(parts, &at)?;
            }
            None => {}
        }
        // A part stuck, or ended by its resolution, is timed no more: a stuck part's resolution ends it
        // (`REQ-STM-6`), and no later call declares it stuck again.
        if parts.segments.stuck(watching.order, watching.part)
            || self
                .declared
                .get(&at)
                .is_some_and(|declared| declared.resolved)
        {
            return Ok(Watch::AlreadyStuck);
        }
        let chosen = watching
            .record
            .chosen()
            .ok_or(StuckError::Plan("the record chose no route"))?;
        let route = chosen
            .parts
            .get(watching.at)
            .ok_or(StuckError::Plan("the chosen route has no part there"))?;
        let advertised = declared_times(watching.record, chosen);
        let now = parts.clock.now();
        for (place, segment) in watching.segments.iter().enumerate() {
            // A flight is timed from its start. A segment a reopening holds unread has no flight: it is timed from its start
            // effect's logged time where that reads, and where even that time can't be read there is nothing to time it
            // from (the reopening's own clock is never taken for one), so it is over its time at once (#706).
            let since = match parts.segments.carried_since(watching.order, segment) {
                Some(since) => Some(since),
                None => match parts.segments.unread_since(watching.order, segment) {
                    Some(since) => since,
                    None => continue,
                },
            };
            let operation = route
                .operations
                .get(place)
                .ok_or(StuckError::Plan("the route has no operation there"))?;
            let tuple = tuple_key(&operation.provider, &operation.from, &operation.to);
            let declared = advertised
                .iter()
                .find(|t| t.part as usize == watching.at && t.operation as usize == place)
                .map_or(u64::MAX, |t| t.declared_seconds);
            // A tuple that never settles, with no history, is held to a floor window and not left untimed: an owed
            // reversal at it would never make its order stuck (`INV-3`).
            let (basis, figure) = timing::stuck_clock(self.timings.tuples.get(&tuple), declared);
            // Where there is no start to time from (an unread segment whose start can't be read), the hold was never
            // measured: the call records the least value over the bound (twice the figure, plus one), which is all that
            // is known of it, and is not an observed hold.
            let held = match since {
                Some(since) => now.floor().0.saturating_sub(since.floor().0),
                None => figure.saturating_mul(2).saturating_add(1),
            };
            if !over_time(figure, held) {
                continue;
            }
            let when = now_at(now)?;
            let call = Call {
                segment: segment.clone(),
                provider: operation.provider.clone(),
                basis,
                figure_seconds: figure,
                held_seconds: held,
            };
            let call_entry = journal::built(
                watching.core,
                What::StuckCall {
                    order: watching.order.clone(),
                    part: watching.part.clone(),
                    provider: operation.provider.clone(),
                    basis,
                    figure_seconds: safe(figure)?,
                    held_seconds: safe(held)?,
                },
                &when,
                Outcome::Observed {},
            )?;
            let observed = Observed::StuckDeclared {
                reason: StuckReason::OverTime,
            };
            let input = Self::part_input(
                parts,
                watching.order,
                watching.part,
                watching.core,
                observed,
            )?;
            let input_entry = journal::built(
                watching.core,
                What::Input {
                    input: input.clone(),
                },
                &when,
                Outcome::Observed {},
            )?;
            self.pending.insert(
                at.clone(),
                Pending {
                    call: Some((Step::new(call_entry), call)),
                    input: Step::new(input_entry),
                    recorded: input,
                },
            );
            return self.finish_watch(parts, &at);
        }
        Ok(Watch::Running)
    }

    /// Learns each settled segment's time once, in the order the log took them, into its tuple's history, and
    /// raises to `operator` each material change in a tuple's p99 from its baseline (`REQ-ORD-6`). A raise whose
    /// entry the log couldn't take is appended as built on the next call, and never raised again.
    pub fn learn(
        &mut self,
        parts: &mut Parts<'_>,
        operator: &mut dyn Operator,
        core: &Actor,
    ) -> Result<Vec<Raised>, StuckError> {
        let mut raised = Vec::new();
        let mut settled = parts.segments.settlements();
        settled.sort_by_key(|s| u64::from(s.receipt.index));
        for s in settled {
            let seen = (s.order.as_str().to_owned(), s.segment.as_str().to_owned());
            if self.timings.seen.contains(&seen) {
                continue;
            }
            let Some(segment) = parts.segments.order(&s.order).and_then(|o| {
                o.parts
                    .iter()
                    .flat_map(|p| &p.segments)
                    .find(|g| g.segment_id.as_str() == s.segment.as_str())
                    .cloned()
            }) else {
                continue;
            };
            self.timings.seen.insert(seen);
            let tuple = tuple_key(&s.provider, &segment.from, &segment.to);
            let history = self.timings.tuples.entry(tuple.clone()).or_default();
            let Some(change) = history.add(s.actual_seconds, s.declared_seconds) else {
                if !self.timings.baseline.contains_key(&tuple) && history.figure(u64::MAX).is_some()
                {
                    self.timings.baseline.insert(tuple, s.receipt.clone());
                }
                continue;
            };
            // The first p99 rests on the settlement that formed it; a later change on the baseline's too.
            let mut cites = Vec::new();
            if !change.formed
                && let Some(rests_on) = self.timings.baseline.get(&tuple)
            {
                cites.push(rests_on.clone());
            }
            if !cites.contains(&s.receipt) {
                cites.push(s.receipt.clone());
            }
            let raise = Raise {
                raise: parts.fresh.id(),
                difference: Difference::SettlementTime {
                    provider: s.provider.clone(),
                    before_seconds: safe(change.before)?,
                    now_seconds: safe(change.now)?,
                },
                cites,
                at: now_at(parts.clock.now())?,
            };
            let delivered = matches!(operator.raise(&raise), Delivery::Delivered);
            let outcome = if delivered {
                Outcome::Done {}
            } else {
                Outcome::Failed {}
            };
            let entry = journal::built(
                core,
                What::Raise {
                    raise: raise.clone(),
                },
                &raise.at,
                outcome,
            )?;
            self.timings
                .raises
                .push((Step::new(entry), raise, delivered));
            self.timings.baseline.insert(tuple, s.receipt.clone());
        }
        // Every raise delivered is recorded: one the log can't take now waits, one it refuses is dropped, and the
        // others go on.
        let mut failure = None;
        let mut kept = Vec::new();
        for (mut step, raise, delivered) in std::mem::take(&mut self.timings.raises) {
            match step.append(parts.log) {
                Ok(receipt) => raised.push(Raised {
                    raise,
                    delivered,
                    receipt,
                }),
                Err(AppendFailure::Unavailable) => {
                    failure = failure.or(Some(AppendFailure::Unavailable));
                    kept.push((step, raise, delivered));
                }
                Err(refused) => failure = failure.or(Some(refused)),
            }
        }
        self.timings.raises = kept;
        match failure {
            Some(why) => Err(why.into()),
            None => Ok(raised),
        }
    }

    /// Every stuck order's value in each asset, as the operator sees it: ranked largest first within each asset,
    /// then oldest (`REQ-OPS-2`, [`rank`]). A part's value is what it holds, in flight or resting at the node it is
    /// evidenced at ([`Exposures::stuck`]), less what its resolutions moved; a resolved part counts no more.
    pub fn stuck_values(&self, exposures: &Exposures, clock: &dyn Clock) -> Vec<StuckValue> {
        let now = clock.now().floor().0;
        let mut values: BTreeMap<(String, String, u8), StuckValue> = BTreeMap::new();
        for ((order, _), declared) in &self.declared {
            if declared.state != OrderState::Stuck || declared.resolved {
                continue;
            }
            let Some(order_id) = Id::new(order.as_str()) else {
                continue;
            };
            let age = now.saturating_sub(declared.since.floor().0);
            for (asset, amount) in remaining(exposures, &order_id, declared) {
                let slot = values
                    .entry((order.clone(), asset.id.clone(), asset.decimals))
                    .or_insert_with(|| StuckValue {
                        order: order_id.clone(),
                        asset: asset.clone(),
                        amount: Amount::zero(),
                        age_seconds: 0,
                    });
                if let Some(sum) = slot.amount.checked_add(&amount) {
                    slot.amount = sum;
                }
                slot.age_seconds = slot.age_seconds.max(age);
            }
        }
        rank(values.into_values().collect())
    }

    /// Follows `order` for its resolution: each part's two ends, read from Core's records, never from a caller
    /// (`THR-77`), as the log reads them (`delivery-goes-to-the-parts-ends`). For each part, the authorisation in
    /// force is the first permitted one in `recorded` covering it, then each later one its customer gave (the log's
    /// own rule, `T-021-04`); its destination, account included, held to the part's destination as Core follows it,
    /// is the part's destination, and its origin account (intake fills it from the payer's account,
    /// [`PAYER_ACCOUNT`]) at its origin reserve, at the outer node the part's withdrawal took the value from, the
    /// part's origin. The ends first followed for a part stand: following again with others is refused
    /// ([`StuckError::NotItsAuthorisation`]), unless a later authorisation of the customer's covering the part replaced
    /// its terms, when the part takes its new ends and every other part keeps its own (`T-021-04`). The customer is
    /// read as the engine and the log both read it: its role, and the acceptance's requester.
    ///
    /// The origin account isn't one of the terms the engine holds a move to, so two authorisations differing only
    /// there are one set of terms to the engine. The log's rule rules here, since it admits the delivery
    /// (`delivery-goes-to-the-parts-ends`): the customer's later one is in force for the parts it covers, and its
    /// origin account is the parts' origin.
    ///
    /// `recorded` is taken as the log's: this holds only where the assembly passes the log's own entries, never a
    /// caller's, until Core reads authorisations from policy's register (`T-021-04`).
    pub fn follow<'a>(
        &mut self,
        segments: &Segments,
        recorded: impl IntoIterator<Item = &'a Entry> + Clone,
        order: &Id,
    ) -> Result<(), StuckError> {
        let followed = segments.order(order).ok_or(StuckError::Unknown)?;
        let requester = recorded.clone().into_iter().find_map(|entry| match entry {
            Entry::Verified(v) => match &v.what {
                What::Acceptance {
                    order: o, parties, ..
                } if o == order => Some(&parties.requester),
                _ => None,
            },
            Entry::Stated(_) => None,
        });
        let mut found = Vec::new();
        for part in &followed.parts {
            let mut current: Option<&rutent_contracts::core_internal::Authorisation> = None;
            // Whether a later authorisation of the customer's replaced the first in force for the part.
            let mut replaced = false;
            for entry in recorded.clone() {
                let Entry::Verified(v) = entry else { continue };
                if !matches!(v.outcome, Outcome::Permitted {}) {
                    continue;
                }
                let What::Authorise {
                    authorisation: a, ..
                } = &v.what
                else {
                    continue;
                };
                let covers = a
                    .parts
                    .as_ref()
                    .is_none_or(|ps| ps.iter().any(|p| p.as_str() == part.part_id.as_str()));
                // After the first, only the customer's sets the terms: the engine reads the customer by role, the
                // log by the acceptance's requester, and the roles rule holds a customer to the requester, so Core
                // asks both (`T-021-04`).
                let by_the_customer =
                    a.given_by.role == Role::Customer && requester == Some(&a.given_by.party);
                if &a.order == order && covers && (current.is_none() || by_the_customer) {
                    replaced |= current.is_some();
                    current = Some(a);
                }
            }
            let Some(a) = current else { continue };
            let destination = &a.destination;
            if part.destination.provider.as_str() != destination.reserve.as_str()
                || part.destination.to.node != NodeRef::Outer(destination.node.clone())
            {
                return Err(StuckError::NotItsAuthorisation);
            }
            let origin = part
                .segments
                .first()
                .and_then(|first| match &first.from.node {
                    NodeRef::Outer(node)
                        if first.kind == OperationKind::Withdrawal
                            && first.provider.as_str() == a.origin_reserve.as_str() =>
                    {
                        a.origin_account.as_ref().map(|account| Destination {
                            reserve: a.origin_reserve.clone(),
                            node: node.clone(),
                            account: account.clone(),
                        })
                    }
                    _ => None,
                });
            found.push((
                key(
                    order,
                    &Id::new(part.part_id.as_str()).ok_or(StuckError::Id("a part id"))?,
                ),
                Ends {
                    destination: destination.clone(),
                    origin,
                },
                replaced,
            ));
        }
        if found.is_empty() {
            return Err(StuckError::NotItsAuthorisation);
        }
        // The ends first followed stand, part by part: following again with the same is nothing, and with others
        // that no later authorisation of the customer's explains is refused, the order whole. A part whose terms the
        // customer replaced takes its new ends, and no other part's change.
        if found.iter().any(|(at, ends, replaced)| {
            !replaced && self.ends.get(at).is_some_and(|held| held != ends)
        }) {
            return Err(StuckError::NotItsAuthorisation);
        }
        for (at, ends, replaced) in found {
            if replaced {
                self.ends.insert(at, ends);
            } else {
                self.ends.entry(at).or_insert(ends);
            }
        }
        Ok(())
    }

    /// The two ends Core holds for `part` of `order` ([`Stuck::follow`]): its destination, and its origin where one
    /// is admitted.
    pub fn ends_of(&self, order: &Id, part: &Id) -> Option<(Destination, Option<Destination>)> {
        self.ends
            .get(&key(order, part))
            .map(|ends| (ends.destination.clone(), ends.origin.clone()))
    }

    /// The decide step (see the module's docs): Core's own checks first, then policy's decision, recorded by
    /// policy. A permitting decision answering Core's own request is kept for its move; any other is answered and
    /// kept for nothing.
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn decide(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        deciding: Deciding<'_>,
        history: &Recorded,
    ) -> Result<Decision, ResolveError> {
        let declared = self.unresolved(parts.segments, deciding.order, deciding.part)?;
        // Nothing is decided while any of the part's value is in motion: a segment handed over with no final outcome
        // may still deliver, and a resolution around it would move the same value twice. Its outcome is settled
        // first (`part-waits-for-value-in-motion`, `AC-6`).
        in_motion(parts.segments, deciding.order, declared)?;
        // While a move of the part is in progress, or its outcome unknown, nothing more is decided for it.
        self.idle(declared)?;
        let ends = self
            .ends
            .get(&key(deciding.order, deciding.part))
            .ok_or(ResolveError::NoEnds)?;
        // The transaction the resolution goes under at its provider, decided with it: fresh, never a move's, a
        // round's or another resolution's, and bound to no segment and no other order
        // (`stuck-resolution-transaction-is-its-own`, `stuck-resolution-transaction-is-unbound-or-its-orders`).
        let transaction = parts
            .segments
            .claim_transaction(parts.fresh, parts.issued)
            .map_err(|_| ResolveError::NoFreshTransaction)?;
        let request = StuckDecide {
            request: parts.fresh.id(),
            order: deciding.order.clone(),
            part: deciding.part.clone(),
            decider: deciding.decider.clone(),
            resolution: deciding.resolution.clone(),
            transaction,
            evidence: deciding.evidence.to_vec(),
            at: now(parts.clock)?,
        };
        if request.check().is_err() {
            return Err(ResolveError::NoEvidence);
        }
        if let Resolution::Deliver { to, .. } = deciding.resolution
            && !ends.takes(to)
        {
            return Err(ResolveError::ElsewhereThanItsEnds);
        }
        within(
            parts.exposures,
            deciding.order,
            declared,
            deciding.resolution,
        )?;
        digests_from_a_party(deciding.evidence, deciding.order, history)?;
        let decision = policy.decide_stuck(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        if decision.permit().is_some() {
            self.kept.insert(
                request.request.as_str().to_owned(),
                Kept {
                    request,
                    part: deciding.part.clone(),
                    decision: decision.decision.clone(),
                },
            );
        }
        Ok(decision)
    }

    /// The move step (see the module's docs): Core's own checks, then policy's decision, then the `resolve_stuck`
    /// effect on its permit, carried out once by `resolutions`, and its result. A move that stopped after its effect
    /// was built goes on from there, asking policy nothing again, for its own mover and order only.
    pub fn carry_out(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        resolutions: &mut dyn Resolutions,
        moving: Moving<'_>,
    ) -> Result<Moved, ResolveError> {
        let at = moving.carries_out.request.as_str().to_owned();
        if let Some(motion) = self.moving.get(&at) {
            // Only the mover whose move policy permitted takes it on again, for its order: a move that stopped
            // after its effect was built is no one else's to finish (`REQ-AUZ-4`).
            if motion.order != *moving.order {
                return Err(ResolveError::NoDecision);
            }
            if motion.mover != *moving.mover {
                return Err(ResolveError::NotTheMover);
            }
            return self.advance(parts, resolutions, moving.core, &at);
        }
        let kept = self
            .kept
            .get(&at)
            .filter(|k| {
                k.decision == moving.carries_out.decision && k.request.order == *moving.order
            })
            .cloned()
            .ok_or(ResolveError::NoDecision)?;
        // Another accountable party, and another login: one person with logins under two stated parties is one
        // actor (`REQ-AUZ-4`, ADR-0011).
        if kept.request.decider.party == moving.mover.party {
            return Err(ResolveError::SameParty);
        }
        if kept.request.decider.acts == moving.mover.acts {
            return Err(ResolveError::SameLogin);
        }
        let declared = self.unresolved(parts.segments, moving.order, &kept.part)?;
        in_motion(parts.segments, moving.order, declared)?;
        self.idle(declared)?;
        // What it moves is held to what the part still holds now, after every move since it was decided.
        within(
            parts.exposures,
            moving.order,
            declared,
            &kept.request.resolution,
        )?;
        // And where it delivers, to the part's ends as they stand now: a decision made before the customer replaced
        // the part's terms ([`Stuck::follow`]) would deliver where the authorisation in force no longer names, and is
        // refused before policy is asked (`REQ-AUZ-3`, `THR-77`).
        self.to_its_ends(moving.order, &kept.part, &kept.request.resolution)?;
        let request = StuckMove {
            request: parts.fresh.id(),
            order: moving.order.clone(),
            carries_out: moving.carries_out.clone(),
            mover: moving.mover.clone(),
            at: now(parts.clock)?,
        };
        let decision = policy.move_stuck(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        let Some(permit) = decision.permit() else {
            return Ok(Moved::NotPermitted(decision.outcome));
        };
        // The effect goes under the transaction its decide step named (`stuck-effect-moves-the-decided-resolution`).
        let action = Action::ResolveStuck {
            order: moving.order.clone(),
            carries_out: moving.carries_out.clone(),
            resolution: kept.request.resolution.clone(),
            transaction: kept.request.transaction.clone(),
        };
        let entry = journal::built(
            moving.core,
            What::Effect {
                action: action.clone(),
                decision: permit.clone(),
            },
            &now(parts.clock)?,
            Outcome::ToTakeEffect {},
        )?;
        let part = key(moving.order, &kept.part);
        if let Some(declared) = self.declared.get_mut(&part) {
            declared.in_motion = Some(at.clone());
        }
        self.moving.insert(
            at.clone(),
            InMotion {
                order: moving.order.clone(),
                part: kept.part,
                mover: moving.mover.clone(),
                reported: None,
                reports: 0,
                declined: Vec::new(),
                done_on: None,
                unanswered: None,
                dropped: None,
                effect: Step::new(entry),
                acted: false,
                action,
                permit,
                resolved: None,
                result: None,
            },
        );
        self.advance(parts, resolutions, moving.core, &at)
    }

    /// The receipt of the `resolve_stuck` effect of the move `carries_out` decided, where one was recorded and its
    /// outcome is unknown: what the statements that report or settle it must follow (`T-030-18`).
    pub fn unknown_move_effect(&self, carries_out: &Decided) -> Option<Receipt> {
        self.moving
            .get(carries_out.request.as_str())
            .filter(|m| m.resolved == Some(Resolved::Unknown))
            .and_then(|m| m.effect.receipt.clone())
    }

    /// Reports the outcome, now known, of a move whose outcome was unknown, done or failed, as its own mover for its
    /// own order, naming its evidence: a verified statement about the move's order and part, with what it states of
    /// the move. Policy decides the report (`StuckOrders::report_outcome`, `outcome-report-rests-on-its-move`), and a
    /// permitted one settles nothing: done would resolve the part and failed free it, each on the mover's word alone,
    /// which a mover colluding with the provider holding the funds could misuse (`THR-70`). It counts once another
    /// actor confirms it ([`Stuck::confirm_outcome`]). The evidence must state the outcome reported
    /// ([`ResolveError::EvidenceStatesAnother`]): a statement that states another, or none of the move's own, backs
    /// no report (`REQ-ORD-1`). A move's outcome is reported once while its report stands: a second report is refused
    /// ([`ResolveError::AlreadyReported`]) until a confirmer's decline ([`Stuck::decline_outcome`]) lets another take
    /// its place, one version beyond the last, and never the declined report made again
    /// ([`ResolveError::ReportDeclined`]). Nothing is carried out again. Policy's side of reporting and confirming is
    /// `T-021-06`'s. The evidence a report names is, for a move the production mover carried out, a statement it took
    /// ([`Delivering::statement`]).
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn known_outcome(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        moving: Moving<'_>,
        outcome: Resolved,
        evidence: &Stated,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        let at = moving.carries_out.request.as_str().to_owned();
        let motion = self
            .moving
            .get(&at)
            .filter(|m| m.order == *moving.order && m.resolved == Some(Resolved::Unknown))
            .ok_or(ResolveError::NoDecision)?;
        if motion.mover != *moving.mover {
            return Err(ResolveError::NotTheMover);
        }
        // A move's outcome is reported once while its report stands (`one-report-per-effect`): a permitted report
        // stands until it is confirmed or declined, and is never replaced.
        if motion.reported.is_some() {
            return Err(ResolveError::AlreadyReported);
        }
        let reported = match outcome {
            Resolved::Done => MoveOutcome::Done,
            Resolved::Failed => MoveOutcome::Failed,
            Resolved::Unknown => return Err(ResolveError::OutcomeUnknown),
        };
        states(evidence, outcome)?;
        if made_again(&motion.declined, outcome, evidence.receipt()) {
            return Err(ResolveError::ReportDeclined);
        }
        let effect = motion
            .effect
            .receipt
            .clone()
            .ok_or(ResolveError::NoDecision)?;
        // Evidence older than the move can't say what it came to (`outcome-confirmation-cites-verified-evidence`).
        if !follows(evidence.receipt(), &effect) {
            return Err(ResolveError::NoEvidence);
        }
        from_a_party(evidence.receipt(), moving.order, None, history)?;
        let version = motion
            .reports
            .checked_add(1)
            .ok_or(ResolveError::ReportsExhausted)?;
        let request = OutcomeReport {
            request: parts.fresh.id(),
            order: moving.order.clone(),
            effect,
            outcome: reported,
            reporter: moving.mover.clone(),
            evidence: evidence.receipt().clone(),
            at: now(parts.clock)?,
        };
        let decision = policy.report_outcome(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        if decision.permit().is_none() {
            return Ok(Moved::NotPermitted(decision.outcome));
        }
        let motion = self.moving.get_mut(&at).ok_or(ResolveError::NoDecision)?;
        motion.reports = version;
        motion.reported = Some(Report {
            outcome,
            evidence: evidence.receipt().clone(),
            version,
            receipt: decision.receipt,
        });
        Ok(Moved::AwaitsConfirmation { report: version })
    }

    /// Confirms the outcome a move's mover reported ([`Stuck::known_outcome`]), naming the report it confirms (its
    /// outcome, version and evidence, which must all be the current report's, so the mover can't change the outcome
    /// after the confirmer committed) and its own evidence, another statement than the report's: only by an actor
    /// of another party and another login than the mover, as a decision and its move are (`REQ-AUZ-4`, ADR-0011; the
    /// decider may). The evidence must bear the outcome out: a statement of the move's own provider stating another
    /// is refused ([`ResolveError::EvidenceStatesAnother`]); another maker's states none of the move's, and backs
    /// the outcome the report named. A declined report is never confirmed ([`ResolveError::ReportDeclined`]). Policy
    /// decides the confirmation (`StuckOrders::confirm_outcome`), citing the report's receipt; once it permits, the
    /// outcome is recorded as the effect's final result, once: done counts what moved, and the part resolves once all
    /// of it moved, its `stuck_resolved` citing an evidence entry resting on the statement the report named; failed
    /// frees the part for a new decision. The log records who reported and who confirmed, each with its evidence. The
    /// roles a confirmer may hold (no customer, not the desk of the provider holding the funds, `THR-70`) are
    /// policy's rule (`T-021-06`).
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn confirm_outcome(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        confirming: Confirming<'_>,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        let at = confirming.carries_out.request.as_str().to_owned();
        let motion = self
            .moving
            .get(&at)
            .filter(|m| m.order == *confirming.order && m.resolved == Some(Resolved::Unknown))
            .ok_or(ResolveError::NoDecision)?;
        if motion
            .declined
            .iter()
            .any(|d| d.version == confirming.report)
        {
            return Err(ResolveError::ReportDeclined);
        }
        let Some(report) = motion.reported.clone() else {
            return Err(ResolveError::NoDecision);
        };
        two_actors(&motion.mover, confirming.confirmer)?;
        // The confirmer confirms the report it read, never one the mover made since: its outcome, version and
        // evidence must all be the current report's, or nothing is recorded.
        if (
            confirming.outcome,
            confirming.report,
            confirming.reported_with,
        ) != (report.outcome, report.version, &report.evidence)
        {
            return Err(ResolveError::NotTheReport);
        }
        bears_out(confirming.evidence, report.outcome)?;
        let effect = motion
            .effect
            .receipt
            .clone()
            .ok_or(ResolveError::NoDecision)?;
        on_its_own_statement(confirming.evidence.receipt(), &report.evidence, &effect)?;
        from_a_party(
            confirming.evidence.receipt(),
            confirming.order,
            Some(&report.evidence),
            history,
        )?;
        let request = OutcomeConfirmation {
            request: parts.fresh.id(),
            order: confirming.order.clone(),
            effect,
            outcome: match report.outcome {
                Resolved::Done => MoveOutcome::Done,
                _ => MoveOutcome::Failed,
            },
            report: report.receipt.clone(),
            confirmer: confirming.confirmer.clone(),
            confirmed_with: confirming.evidence.receipt().clone(),
            at: now(parts.clock)?,
        };
        let decision = policy.confirm_outcome(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        if decision.permit().is_none() {
            return Ok(Moved::NotPermitted(decision.outcome));
        }
        let outcome = report.outcome;
        let motion = self.moving.get_mut(&at).ok_or(ResolveError::NoDecision)?;
        motion.resolved = Some(outcome);
        if outcome == Resolved::Done {
            motion.done_on = Some(report.evidence.clone());
        }
        if outcome == Resolved::Done
            && let Some((asset, amount)) = moved_by(&motion.action)
            && let Some(declared) = self.declared.get_mut(&key(&motion.order, &motion.part))
        {
            add_moved(&mut declared.moved, &asset, &amount);
        }
        self.advance(parts, &mut Unbuilt, confirming.core, &at)
    }

    /// Declines the outcome a move's mover reported ([`Stuck::known_outcome`]), naming the report it declines (its
    /// outcome, version and evidence) and its own evidence, another statement than the report's, following the move:
    /// only by an actor of another party and another login than the mover, so a mover can't withdraw its own report
    /// and swap its word after the fact (`THR-70`). Policy decides the decline (`OutcomeDeclines::decline_outcome`,
    /// `T-021-09`) as it decides a confirmation, and a refusal of the log's, a report already settled or declined,
    /// comes back as the error it is, with nothing changed. A permitted decline settles nothing and frees nothing:
    /// the part stays held, the report no longer stands, and a new one of the same move is admitted
    /// ([`Stuck::known_outcome`]).
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn decline_outcome(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn OutcomeDeclines,
        declining: Declining<'_>,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        let at = declining.carries_out.request.as_str().to_owned();
        let motion = self
            .moving
            .get(&at)
            .filter(|m| m.order == *declining.order && m.resolved == Some(Resolved::Unknown))
            .ok_or(ResolveError::NoDecision)?;
        if motion
            .declined
            .iter()
            .any(|d| d.version == declining.report)
        {
            return Err(ResolveError::ReportDeclined);
        }
        let Some(report) = motion.reported.clone() else {
            return Err(ResolveError::NoDecision);
        };
        two_actors(&motion.mover, declining.decliner)?;
        if (declining.outcome, declining.report, declining.reported_with)
            != (report.outcome, report.version, &report.evidence)
        {
            return Err(ResolveError::NotTheReport);
        }
        let effect = motion
            .effect
            .receipt
            .clone()
            .ok_or(ResolveError::NoDecision)?;
        on_its_own_statement(declining.evidence.receipt(), &report.evidence, &effect)?;
        from_a_party(
            declining.evidence.receipt(),
            declining.order,
            Some(&report.evidence),
            history,
        )?;
        let request = OutcomeDecline {
            request: parts.fresh.id(),
            order: declining.order.clone(),
            effect,
            report: report.receipt.clone(),
            decliner: declining.decliner.clone(),
            declined_with: declining.evidence.receipt().clone(),
            at: now(parts.clock)?,
        };
        let decision = policy.decline_outcome(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        if decision.permit().is_none() {
            return Ok(Moved::NotPermitted(decision.outcome));
        }
        let motion = self.moving.get_mut(&at).ok_or(ResolveError::NoDecision)?;
        let version = report.version;
        motion.declined.push(report);
        motion.reported = None;
        Ok(Moved::Declined { report: version })
    }

    /// Reports the outcome, now known, of a segment's `move_value` whose outcome was unknown, its `unanswered` result
    /// recorded by the segments: the silent move of `AC-6`, of a part Core declared stuck. Only its mover reports it,
    /// the actor whose request policy permitted or one of its accountable party, naming a verified statement about the
    /// segment, through the transaction it ran under, that follows the move's effect and states the outcome reported
    /// ([`ResolveError::EvidenceStatesAnother`]). Policy decides the report (`StuckOrders::report_outcome`); a permitted
    /// one settles nothing until another actor confirms it ([`Stuck::confirm_segment_outcome`],
    /// [`Stuck::confirm_segment_done`]) and stands until it is confirmed or declined
    /// ([`Stuck::decline_segment_outcome`]), after which another takes its place (`one-report-per-effect`).
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn report_segment_outcome(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        reporting: Reporting<'_>,
        outcome: Resolved,
        evidence: &Stated,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        let declared = self.unresolved(parts.segments, reporting.order, reporting.part)?;
        if !declared
            .segments
            .iter()
            .any(|(segment, _)| segment == reporting.segment)
        {
            return Err(ResolveError::NotUnknown);
        }
        let unknown = parts
            .segments
            .unknown_move(reporting.order, reporting.segment)
            .ok_or(ResolveError::NotUnknown)?;
        if unknown.mover.party != reporting.reporter.party {
            return Err(ResolveError::NotTheMover);
        }
        let at = key(reporting.order, reporting.segment);
        if self.segment_reports.contains_key(&at) {
            return Err(ResolveError::AlreadyReported);
        }
        let reported = match outcome {
            Resolved::Failed => MoveOutcome::Failed,
            Resolved::Done => MoveOutcome::Done,
            Resolved::Unknown => return Err(ResolveError::OutcomeUnknown),
        };
        states(evidence, outcome)?;
        let (made, declined) = self.segment_history.get(&at).cloned().unwrap_or_default();
        if made_again(&declined, outcome, evidence.receipt()) {
            return Err(ResolveError::ReportDeclined);
        }
        if !follows(evidence.receipt(), &unknown.effect) {
            return Err(ResolveError::NoEvidence);
        }
        from_a_party(evidence.receipt(), reporting.order, None, history)?;
        let version = made.checked_add(1).ok_or(ResolveError::ReportsExhausted)?;
        let request = OutcomeReport {
            request: parts.fresh.id(),
            order: reporting.order.clone(),
            effect: unknown.effect,
            outcome: reported,
            reporter: reporting.reporter.clone(),
            evidence: evidence.receipt().clone(),
            at: now(parts.clock)?,
        };
        let decision = policy.report_outcome(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        if decision.permit().is_none() {
            return Ok(Moved::NotPermitted(decision.outcome));
        }
        self.segment_history.insert(at.clone(), (version, declined));
        self.segment_reports.insert(
            at,
            (
                reporting.reporter.clone(),
                Report {
                    outcome,
                    evidence: evidence.receipt().clone(),
                    version,
                    receipt: decision.receipt,
                },
            ),
        );
        Ok(Moved::AwaitsConfirmation { report: version })
    }

    /// Confirms a segment's reported outcome ([`Stuck::report_segment_outcome`]), naming the report's outcome, version
    /// and evidence and its own, another statement by another maker, that follows the move's effect and bears the
    /// outcome out: only by an actor of another party and login than the reporter. A failed is never confirmed on the
    /// report's own evidence. Policy decides it
    /// (`StuckOrders::confirm_outcome`), citing the report's receipt; once permitted, the segments record the move's
    /// final result, `failed`, and the segment's `segment_failed`, the segment ending on the platform, `modules`
    /// ([`Segments::confirmed_failed`]): the segment is no
    /// longer in motion, its value still held, and the part can be decided (`AC-6`). Only failed is taken here: done
    /// settles the segment, which takes graded evidence ([`Stuck::confirm_segment_done`]).
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn confirm_segment_outcome(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        modules: &mut dyn Modules,
        confirming: ConfirmingSegment<'_>,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        self.confirm_segment(
            parts,
            policy,
            confirming,
            Reaching::Modules(modules),
            history,
        )
    }

    /// Confirms a segment's reported outcome as [`Stuck::confirm_segment_outcome`] does, and takes it done too
    /// (`REQ-ORD-1`, `REQ-ORD-33`, `T-020-09`): the provider's late result the report named, which the segments took
    /// ([`Segments::late_statement`]) and judged settled, is graded through `CMP-EVIDENCE` as any settlement is, and
    /// only when it grades, at or above the evidence floor on the segment's tuple (`REQ-AUZ-4`), is policy asked and the
    /// confirmation decided; then the segments record the effect's final
    /// result, `done`, and the segment's `segment_settled` on the evidence graded ([`Segments::confirmed_done`]). A
    /// done that grades to nothing yet or below the floor, or that rests on no late result Core took, settles nothing
    /// ([`ResolveError::Ungraded`]): nothing is recorded, the report stands and the part stays held.
    ///
    /// The confirmer's evidence may be the report's own, the moving provider's own settled answer (`REQ-AUZ-4`): then
    /// the statement is held to the segment's provider, verified and about the move's own transaction
    /// ([`ResolveError::NotTheProvidersOwn`]); the node the route pays into to an inner node whose registered holding
    /// account in force has an address, before anything is graded or any reader asked
    /// ([`ResolveError::NoRegisteredAccountToHoldItTo`]); and the grading to grade 1, whatever the floor, with the
    /// movement into that address as it stands now. Below that it waits ([`ResolveError::Ungraded`]), which on the
    /// provider's own statement can also mean the value went to another address or the account was registered anew
    /// since (the operator compares the destination on the network with the registered account, all 40 hex digits on an
    /// EVM network, before any retry, and escalates where they differ, registering nothing to make it pass); a
    /// movement a reader tied elsewhere is refused ([`ResolveError::NotToTheRegisteredAccount`]); each before policy is
    /// asked and again on a retry after policy permitted, with no evidence entry, no confirmation, no permit and no
    /// result recorded. Two actors' word holds as on another maker's statement.
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn confirm_segment_done(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        confirming: ConfirmingSegment<'_>,
        settling: &mut Settling<'_>,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        self.confirm_segment(
            parts,
            policy,
            confirming,
            Reaching::Settling(settling),
            history,
        )
    }

    fn confirm_segment(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn StuckOrders,
        confirming: ConfirmingSegment<'_>,
        mut reaching: Reaching<'_, '_>,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        self.unresolved(parts.segments, confirming.order, confirming.part)?;
        let at = key(confirming.order, confirming.segment);
        if self
            .segment_history
            .get(&at)
            .is_some_and(|(_, declined)| declined.iter().any(|d| d.version == confirming.report))
        {
            return Err(ResolveError::ReportDeclined);
        }
        let (reporter, report) = self
            .segment_reports
            .get(&at)
            .cloned()
            .ok_or(ResolveError::NoDecision)?;
        let unknown = parts
            .segments
            .unknown_move(confirming.order, confirming.segment)
            .ok_or(ResolveError::NotUnknown)?;
        two_actors(&reporter, confirming.confirmer)?;
        if (
            confirming.outcome,
            confirming.report,
            confirming.reported_with,
        ) != (report.outcome, report.version, &report.evidence)
        {
            return Err(ResolveError::NotTheReport);
        }
        bears_out(confirming.evidence, report.outcome)?;
        // The report's own evidence backs only a done, and only where it is the moving provider's own settled answer;
        // anything else is confirmed on another maker's statement, as before.
        let own = confirming.evidence.receipt() == &report.evidence;
        if own {
            on_the_providers_own_statement(
                confirming.evidence,
                report.outcome,
                &unknown,
                confirming.order,
                history,
            )?;
        } else {
            on_its_own_statement(
                confirming.evidence.receipt(),
                &report.evidence,
                &unknown.effect,
            )?;
            from_a_party(
                confirming.evidence.receipt(),
                confirming.order,
                Some(&report.evidence),
                history,
            )?;
        }
        let outcome = report.outcome;
        // A done is graded, and the grade held to its tuple's floor, before anything is recorded or policy is asked: one
        // that grades to nothing yet, or below the floor, waits, the report standing, and is tried again with no second confirmation on the log.
        if outcome == Resolved::Done {
            let Reaching::Settling(settling) = &mut reaching else {
                return Err(ResolveError::DoneNeedsEvidence);
            };
            let live = settling.live;
            let (segments, mut segment_parts) = settling.parts(parts);
            // On the provider's own statement, an account to hold the movement to before anything is graded: with none,
            // Core's question to the reader would name no address, and a reader would tie a transfer to any.
            if own
                && segments
                    .registered_address_it_pays_into(&segment_parts, live, confirming.segment)
                    .is_none()
            {
                return Err(ResolveError::NoRegisteredAccountToHoldItTo);
            }
            segments
                .grade_late_at_floor(
                    &mut segment_parts,
                    live,
                    confirming.segment,
                    &report.evidence,
                )
                .map_err(ResolveError::Ungraded)?;
            // On the provider's own statement, grade 1 whatever the floor, the movement into the registered account of
            // the node the route pays into, as it stands now; checked again on every try, a retry after a permitted
            // confirmation included. The registered side never comes from the reader.
            if own {
                segments
                    .graded_into_its_registered_account(
                        &segment_parts,
                        live,
                        confirming.segment,
                        history,
                    )
                    .map_err(|why| match why {
                        NotIntoTheRegisteredAccount::Ungraded => ResolveError::Ungraded(None),
                        NotIntoTheRegisteredAccount::Elsewhere => {
                            ResolveError::NotToTheRegisteredAccount
                        }
                        NotIntoTheRegisteredAccount::NoAccount => {
                            ResolveError::NoRegisteredAccountToHoldItTo
                        }
                    })?;
            }
        }
        let permitted = Permitted {
            confirmer: confirming.confirmer.clone(),
            version: report.version,
            evidence: confirming.evidence.receipt().clone(),
        };
        if self.segment_confirmed.get(&at) != Some(&permitted) {
            let request = OutcomeConfirmation {
                request: parts.fresh.id(),
                order: confirming.order.clone(),
                effect: unknown.effect.clone(),
                outcome: match outcome {
                    Resolved::Done => MoveOutcome::Done,
                    _ => MoveOutcome::Failed,
                },
                report: report.receipt.clone(),
                confirmer: confirming.confirmer.clone(),
                confirmed_with: confirming.evidence.receipt().clone(),
                at: now(parts.clock)?,
            };
            let decision = policy.confirm_outcome(&request)?;
            if decision.request != request.request {
                return Err(ResolveError::NotItsAnswer);
            }
            if decision.permit().is_none() {
                return Ok(Moved::NotPermitted(decision.outcome));
            }
            // Permitted and on the log: a retry goes on to record the outcome and asks policy nothing more.
            self.segment_confirmed.insert(at.clone(), permitted);
        }
        let result = match outcome {
            Resolved::Done => {
                let Reaching::Settling(settling) = reaching else {
                    return Err(ResolveError::DoneNeedsEvidence);
                };
                let live = settling.live;
                let (segments, mut segment_parts) = settling.parts(parts);
                segments.confirmed_done(
                    &mut segment_parts,
                    live,
                    ConfirmedDone {
                        order: confirming.order,
                        part: confirming.part,
                        segment: confirming.segment,
                        evidence: &report.evidence,
                    },
                )
            }
            _ => parts.segments.confirmed_failed(Confirmed {
                log: &mut *parts.log,
                clock: parts.clock,
                modules: match reaching {
                    Reaching::Modules(modules) => modules,
                    Reaching::Settling(settling) => &mut *settling.modules,
                },
                fresh: &mut *parts.fresh,
                core: confirming.core,
                order: confirming.order,
                part: confirming.part,
                segment: confirming.segment,
            }),
        }
        .map_err(|why| match why {
            SegmentsError::Append(failure) => ResolveError::Append(failure),
            _ => ResolveError::NotUnknown,
        })?;
        self.segment_reports.remove(&at);
        self.segment_confirmed.remove(&at);
        Ok(Moved::CarriedOut {
            effect: unknown.effect,
            resolved: outcome,
            result: Some(result),
        })
    }

    /// Declines a segment's reported outcome ([`Stuck::report_segment_outcome`]) as [`Stuck::decline_outcome`] declines
    /// a stuck resolution's: by an actor of another party and login than its reporter, naming the report and its own
    /// evidence, through policy. It settles nothing and frees nothing, and a new report of the segment's move is
    /// admitted in its place. A report whose confirmation policy permitted is settled and declined no more.
    ///
    /// `history` is taken as the log's own entries, never a caller's, as [`Stuck::follow`]'s `recorded` is: this holds
    /// only where the assembly passes the log's entries. It holds the evidence to a party the order involves
    /// (`confirmer-evidence-party`); a forged history could admit an outsider's word, which only the log would then
    /// refuse.
    pub fn decline_segment_outcome(
        &mut self,
        parts: &mut Parts<'_>,
        policy: &mut dyn OutcomeDeclines,
        declining: DecliningSegment<'_>,
        history: &Recorded,
    ) -> Result<Moved, ResolveError> {
        self.unresolved(parts.segments, declining.order, declining.part)?;
        let at = key(declining.order, declining.segment);
        if self
            .segment_history
            .get(&at)
            .is_some_and(|(_, declined)| declined.iter().any(|d| d.version == declining.report))
        {
            return Err(ResolveError::ReportDeclined);
        }
        let (reporter, report) = self
            .segment_reports
            .get(&at)
            .cloned()
            .ok_or(ResolveError::NoDecision)?;
        if self.segment_confirmed.contains_key(&at) {
            return Err(ResolveError::NoDecision);
        }
        let unknown = parts
            .segments
            .unknown_move(declining.order, declining.segment)
            .ok_or(ResolveError::NotUnknown)?;
        two_actors(&reporter, declining.decliner)?;
        if (declining.outcome, declining.report, declining.reported_with)
            != (report.outcome, report.version, &report.evidence)
        {
            return Err(ResolveError::NotTheReport);
        }
        on_its_own_statement(
            declining.evidence.receipt(),
            &report.evidence,
            &unknown.effect,
        )?;
        from_a_party(
            declining.evidence.receipt(),
            declining.order,
            Some(&report.evidence),
            history,
        )?;
        let request = OutcomeDecline {
            request: parts.fresh.id(),
            order: declining.order.clone(),
            effect: unknown.effect,
            report: report.receipt.clone(),
            decliner: declining.decliner.clone(),
            declined_with: declining.evidence.receipt().clone(),
            at: now(parts.clock)?,
        };
        let decision = policy.decline_outcome(&request)?;
        if decision.request != request.request {
            return Err(ResolveError::NotItsAnswer);
        }
        if decision.permit().is_none() {
            return Ok(Moved::NotPermitted(decision.outcome));
        }
        let version = report.version;
        self.segment_reports.remove(&at);
        self.segment_history
            .entry(at)
            .or_insert((version, Vec::new()))
            .1
            .push(report);
        Ok(Moved::Declined { report: version })
    }

    /// Takes a move on from where it stopped: its effect appended, acted on once, its result recorded, and the
    /// part's value released once all of it moved.
    fn advance(
        &mut self,
        parts: &mut Parts<'_>,
        resolutions: &mut dyn Resolutions,
        core: &Actor,
        at: &str,
    ) -> Result<Moved, ResolveError> {
        // A move taken on again before its effect was recorded reads its part's ends again first: the customer may
        // have replaced the part's terms while it stalled, and its effect would then deliver where the authorisation
        // in force no longer names. It is dropped as a refused effect is, nothing recorded and its decision spent.
        let motion = self.moving.get(at).ok_or(ResolveError::NoDecision)?;
        if motion.effect.receipt.is_none()
            && motion.resolved.is_none()
            && let Action::ResolveStuck { resolution, .. } = &motion.action
            && let Err(why) = self.to_its_ends(&motion.order, &motion.part, resolution)
        {
            self.drop_unrecorded(at);
            return Err(why);
        }
        let motion = self.moving.get_mut(at).ok_or(ResolveError::NoDecision)?;
        let receipt = match motion.effect.append(parts.log) {
            Ok(receipt) => receipt,
            Err(AppendFailure::Unavailable) => return Err(AppendFailure::Unavailable.into()),
            // A refused effect backs nothing: nothing moved and the permit is unused. The move is dropped, the part
            // freed, and its decision spent, so a new decision and move are asked (`INV-7`).
            Err(refused) => {
                self.drop_unrecorded(at);
                return Err(refused.into());
            }
        };
        let part = key(&motion.order, &motion.part);
        let resolved = match motion.resolved {
            Some(resolved) => resolved,
            None => {
                // The part is read again before anything moves: one that left `stuck` while the move stalled
                // (resolved, or completed by a result recorded since), or holds less than the move names now, is
                // moved no more. The move is dropped and its decision spent (`INV-4`); its effect, recorded already,
                // gets its `failed` result, so no effect is left open. Once the mover was called the value may be
                // moving, so a move that acted is never dropped here.
                let (order, part_id) = (motion.order.clone(), motion.part.clone());
                let resolution = match &motion.action {
                    Action::ResolveStuck { resolution, .. } => resolution.clone(),
                    _ => return Err(ResolveError::NoDecision),
                };
                let acted = motion.acted;
                let handed = acted && resolutions.may_have_handed_over(&receipt);
                let still = if handed {
                    Ok(())
                } else {
                    self.unresolved(parts.segments, &order, &part_id)
                        .and_then(|declared| within(parts.exposures, &order, declared, &resolution))
                        .and_then(|()| self.to_its_ends(&order, &part_id, &resolution))
                };
                if let Err(why) = still {
                    let motion = self.moving.get_mut(at).ok_or(ResolveError::NoDecision)?;
                    if let Some(decided) = carried_out_of(&motion.action) {
                        self.kept.remove(decided.request.as_str());
                    }
                    motion.resolved = Some(Resolved::Failed);
                    motion.dropped = Some(why);
                    Resolved::Failed
                } else {
                    // One register of effects acted on, the segments' and the resolutions' (`INV-8`): marked the
                    // first time only, so a mover that stopped is taken on again, not refused as a second act.
                    let motion = self.moving.get_mut(at).ok_or(ResolveError::NoDecision)?;
                    let again = motion.acted;
                    if !motion.acted {
                        if !parts.segments.act_on(&receipt) {
                            return Err(ResolveError::AlreadyActed(receipt));
                        }
                        motion.acted = true;
                    }
                    let effect = effect_of(
                        motion.action.clone(),
                        motion.permit.clone(),
                        receipt.clone(),
                    );
                    let carrying = Carrying {
                        order: &order,
                        part: &part_id,
                        core,
                        again,
                    };
                    let resolved = resolutions.resolve(parts, &carrying, &effect)?;
                    let done_on = (resolved == Resolved::Done)
                        .then(|| resolutions.evidence_of(&receipt))
                        .flatten();
                    let motion = self.moving.get_mut(at).ok_or(ResolveError::NoDecision)?;
                    motion.resolved = Some(resolved);
                    motion.done_on = done_on;
                    // Its decision is spent, whatever came of it: a new move needs a new decision.
                    let decided = carried_out_of(&motion.action);
                    if let Some(decided) = decided {
                        self.kept.remove(decided.request.as_str());
                    }
                    if resolved == Resolved::Done
                        && let Some((asset, amount)) = moved_by(&self.moving[at].action)
                        && let Some(declared) = self.declared.get_mut(&part)
                    {
                        add_moved(&mut declared.moved, &asset, &amount);
                    }
                    resolved
                }
            }
        };
        let outcome = match resolved {
            Resolved::Done => Outcome::Done {},
            Resolved::Failed => Outcome::Failed {},
            // An outcome unknown is recorded `unanswered`, the first of its two results: the part stays held, and
            // nothing more moves for it until its outcome is reported and confirmed (`REQ-ORD-1`,
            // `unknown-outcome-settles-on-its-confirmation`).
            Resolved::Unknown => {
                let motion = self.moving.get_mut(at).ok_or(ResolveError::NoDecision)?;
                if motion.unanswered.is_none() {
                    let entry = journal::built(
                        core,
                        What::Result {
                            effect: receipt.clone(),
                        },
                        &now(parts.clock)?,
                        Outcome::Unanswered {},
                    )?;
                    motion.unanswered = Some(Step::new(entry));
                }
                let unanswered = motion
                    .unanswered
                    .as_mut()
                    .ok_or(ResolveError::NoDecision)?
                    .append(parts.log)?;
                return Ok(Moved::CarriedOut {
                    effect: receipt,
                    resolved,
                    result: Some(unanswered),
                });
            }
        };
        let motion = self.moving.get_mut(at).ok_or(ResolveError::NoDecision)?;
        if motion.result.is_none() {
            let entry = journal::built(
                core,
                What::Result {
                    effect: receipt.clone(),
                },
                &now(parts.clock)?,
                outcome,
            )?;
            motion.result = Some(Step::new(entry));
        }
        let result = motion
            .result
            .as_mut()
            .ok_or(ResolveError::NoDecision)?
            .append(parts.log)?;
        let motion = self.moving.remove(at).ok_or(ResolveError::NoDecision)?;
        if let Some(declared) = self.declared.get_mut(&part) {
            declared.in_motion = None;
        }
        if let Some(why) = motion.dropped {
            return Err(why);
        }
        if resolved == Resolved::Done {
            let order = motion.order.clone();
            let all_moved = self
                .declared
                .get(&part)
                .is_some_and(|d| remaining(parts.exposures, &order, d).is_empty());
            if all_moved {
                self.release_part(parts.exposures, parts.segments, &order, &motion.part);
                self.resolve(
                    parts,
                    core,
                    (&order, &motion.part),
                    &motion.action,
                    motion.done_on.as_ref(),
                )?;
            }
        }
        Ok(Moved::CarriedOut {
            effect: receipt,
            resolved,
            result: Some(result),
        })
    }

    /// Whether `resolution` delivers to `part`'s ends as Core holds them now ([`Stuck::follow`]): a hand-on, which
    /// delivers to neither, is the hand-on's to hold.
    fn to_its_ends(
        &self,
        order: &Id,
        part: &Id,
        resolution: &Resolution,
    ) -> Result<(), ResolveError> {
        let Resolution::Deliver { to, .. } = resolution else {
            return Ok(());
        };
        let ends = self
            .ends
            .get(&key(order, part))
            .ok_or(ResolveError::NoEnds)?;
        if ends.takes(to) {
            Ok(())
        } else {
            Err(ResolveError::ElsewhereThanItsEnds)
        }
    }

    /// Drops the move at `at` whose effect was never recorded: nothing moved and its permit is unused, so the part is
    /// freed and its decision spent, and a new decision and move are asked (`INV-7`).
    fn drop_unrecorded(&mut self, at: &str) {
        let Some(motion) = self.moving.remove(at) else {
            return;
        };
        if let Some(decided) = carried_out_of(&motion.action) {
            self.kept.remove(decided.request.as_str());
        }
        if let Some(declared) = self.declared.get_mut(&key(&motion.order, &motion.part)) {
            declared.in_motion = None;
        }
    }

    /// Records a part's `stuck_resolved`, once all its value moved on a `deliver` resolution done: where the decision
    /// sent it, the order's destination or its origin, after the done result it follows
    /// (`stuck-resolved-follows-a-done-resolution`). The state machine ends the part there. Built once, and appended
    /// until the log takes it ([`Stuck::flush`]). A `hand_on` resolution's input is the hand-on's (`T-020-13`). Its
    /// evidence is an id of Core's with an entry of the log's behind it, a `part_evidence` of the order and the part
    /// resting on the statement the done rests on, appended before the input, where the resolution's mover or the
    /// report that was confirmed names one ([`Resolutions::evidence_of`]); with none it stays a bare id, which the
    /// log refuses (`T-020-30`), so the part stays stuck.
    fn resolve(
        &mut self,
        parts: &mut Parts<'_>,
        core: &Actor,
        (order, part): (&Id, &Id),
        action: &Action,
        done_on: Option<&Receipt>,
    ) -> Result<(), ResolveError> {
        let at = key(order, part);
        if !self.resolving.contains_key(&at) {
            let Action::ResolveStuck {
                resolution: Resolution::Deliver { to, by, .. },
                ..
            } = action
            else {
                return Ok(());
            };
            let to = match self.ends.get(&at) {
                Some(ends) if *to == ends.destination => ResolvedTo::Destination,
                Some(ends) if ends.origin.as_ref() == Some(to) => ResolvedTo::Origin,
                _ => return Err(ResolveError::ElsewhereThanItsEnds),
            };
            let evidence = parts.fresh.id();
            let observed = Observed::StuckResolved {
                to,
                evidence: stm_id(evidence.as_str()).map_err(|_| ResolveError::NoDecision)?,
            };
            let input = Self::part_input(parts, order, part, core, observed)
                .map_err(|_| ResolveError::NotStuck)?;
            let entry = journal::built(
                core,
                What::Input {
                    input: input.clone(),
                },
                &now(parts.clock)?,
                Outcome::Observed {},
            )?;
            // The evidence it cites is an entry of the log's, of the order and the part, resting on the statement the
            // done rests on: the provider's own, graded as its statement (`REQ-ORD-39`). Where Core holds none the
            // citation stays a bare id, which the log refuses since it is held to an entry (`T-020-30`).
            let evidence = done_on
                .map(|statement| {
                    journal::built(
                        core,
                        What::PartEvidence {
                            evidence: evidence.clone(),
                            order: order.clone(),
                            part: part.clone(),
                            grade: EvidenceGrade::Statement,
                            whose: by.clone(),
                            rests_on: vec![statement.clone()],
                        },
                        &now(parts.clock)?,
                        Outcome::Observed {},
                    )
                    .map(Step::new)
                })
                .transpose()?;
            self.resolving.insert(
                at.clone(),
                Resolving {
                    evidence,
                    input: Step::new(entry),
                    recorded: input,
                },
            );
        }
        self.flush(parts)
    }

    /// Appends every `stuck_resolved` the log hasn't taken yet, as built, and has the order Core follows take it.
    /// Until the segments' `observe` takes a `stuck_resolved` (the segments' owner's), the order Core follows still
    /// reads the part stuck, and Core holds it resolved.
    pub fn flush(&mut self, parts: &mut Parts<'_>) -> Result<(), ResolveError> {
        let mut failure = None;
        for resolving in self.resolving.values_mut() {
            // The evidence it cites reaches the log first.
            if let Some(evidence) = resolving.evidence.as_mut()
                && let Err(why) = evidence.append(parts.log)
            {
                failure = failure.or(Some(why));
                continue;
            }
            match resolving.input.append(parts.log) {
                Ok(_) => {
                    let _ = parts.segments.observe(parts.clock, &resolving.recorded);
                }
                Err(why) => failure = failure.or(Some(why)),
            }
        }
        self.resolving
            .retain(|_, resolving| resolving.input.receipt.is_none());
        match failure {
            Some(why) => Err(why.into()),
            None => Ok(()),
        }
    }

    /// Resolves a part all of whose value moved: its holds released, every decision kept for it spent, any move of
    /// it that never acted dropped, and the order's stuck mark released once the order holds nothing more. Another
    /// part, stuck or still in flight, keeps its holds and the mark, which over-reports a stuck exposure rather than
    /// drop a live one (`REQ-ORD-8`).
    fn release_part(
        &mut self,
        exposures: &mut Exposures,
        segments: &mut Segments,
        order: &Id,
        part: &Id,
    ) {
        let at = key(order, part);
        // The segments take no rest hold for it any more: it holds nothing, though the state machine still reads it
        // stuck until its resolution's input lands (`T-020-01f`).
        segments.mark_resolved(order, part);
        if let Some(declared) = self.declared.get_mut(&at) {
            declared.resolved = true;
            declared.in_motion = None;
            for (segment, _) in &declared.segments {
                exposures.release(order, segment);
            }
        }
        self.kept
            .retain(|_, k| key(&k.request.order, &k.part) != at);
        self.moving
            .retain(|_, m| key(&m.order, &m.part) != at || m.resolved.is_some());
        let unresolved = self
            .declared
            .iter()
            .any(|((o, _), d)| o == order.as_str() && d.state == OrderState::Stuck && !d.resolved);
        let holds = exposures.held().any(|h| &h.order == order);
        if !unresolved && !holds {
            exposures.release_order(order);
        }
    }

    /// The part as Core declared it, stuck and unresolved, and stuck in the order Core follows.
    fn unresolved(
        &self,
        segments: &Segments,
        order: &Id,
        part: &Id,
    ) -> Result<&Declared, ResolveError> {
        let declared = self
            .declared
            .get(&key(order, part))
            .filter(|d| d.state == OrderState::Stuck)
            .ok_or(ResolveError::NotStuck)?;
        if declared.resolved {
            return Err(ResolveError::Resolved);
        }
        if !segments.stuck(order, part) {
            return Err(ResolveError::NotStuck);
        }
        Ok(declared)
    }

    /// Whether no move of the part is in progress: one whose outcome is unknown holds the part until it is known.
    fn idle(&self, declared: &Declared) -> Result<(), ResolveError> {
        match declared.in_motion.as_ref().and_then(|m| self.moving.get(m)) {
            None => Ok(()),
            Some(m) if m.resolved == Some(Resolved::Unknown) => Err(ResolveError::OutcomeUnknown),
            Some(_) => Err(ResolveError::MoveInProgress),
        }
    }

    /// Appends a part's kept declaration and finishes it.
    fn finish_watch(
        &mut self,
        parts: &mut Parts<'_>,
        at: &(String, String),
    ) -> Result<Watch, StuckError> {
        let (step, call) = self
            .pending
            .get_mut(at)
            .and_then(|p| p.call.as_mut())
            .ok_or(StuckError::Plan("a declaration over time has its call"))?;
        // The figures reach the log before the declaration that rests on them (`REQ-ORD-6`).
        let call_receipt = step.append(parts.log)?;
        let call = call.clone();
        let input = self.record_pending(parts, at)?;
        Ok(Watch::Stuck(Box::new(StuckCalled {
            order: Id::new(at.0.as_str()).ok_or(StuckError::Id("an order id"))?,
            part: Id::new(at.1.as_str()).ok_or(StuckError::Id("a part id"))?,
            segment: call.segment,
            provider: call.provider,
            basis: call.basis,
            figure_seconds: call.figure_seconds,
            held_seconds: call.held_seconds,
            call: call_receipt,
            input,
        })))
    }

    /// Appends a part's kept input, once the part still takes it, and once the log took it moves the order Core
    /// follows and marks the order stuck.
    fn record_pending(
        &mut self,
        parts: &mut Parts<'_>,
        at: &(String, String),
    ) -> Result<Receipt, StuckError> {
        let pending = self.pending.get(at).cloned().ok_or(StuckError::Unknown)?;
        let order = Id::new(at.0.as_str()).ok_or(StuckError::Id("an order id"))?;
        let part = Id::new(at.1.as_str()).ok_or(StuckError::Id("a part id"))?;
        // The part is read again first: an input built before it moved on is no input now.
        if pending.input.receipt.is_none() {
            let followed = parts.segments.order(&order).ok_or(StuckError::Unknown)?;
            let after = Stm::transition(followed, &pending.recorded);
            if after.last_input.outcome != (stm::Outcome::Applied {}) {
                self.pending.remove(at);
                return Err(StuckError::NotApplicable(after.last_input.outcome));
            }
        }
        let receipt = match self.pending.get_mut(at) {
            Some(p) => match p.input.append(parts.log) {
                Ok(receipt) => receipt,
                Err(AppendFailure::Unavailable) => return Err(AppendFailure::Unavailable.into()),
                Err(refused) => {
                    self.pending.remove(at);
                    return Err(refused.into());
                }
            },
            None => return Err(StuckError::Unknown),
        };
        self.pending.remove(at);
        let resting = resting(parts.segments, parts.exposures, &order, &part);
        if !parts.segments.observe(parts.clock, &pending.recorded) {
            return Err(StuckError::NotApplicable(stm::Outcome::Applied {}));
        }
        let followed = parts.segments.order(&order).ok_or(StuckError::Unknown)?;
        let now_part = followed
            .parts
            .iter()
            .find(|p| p.part_id.as_str() == part.as_str())
            .ok_or(StuckError::Unknown)?;
        let segments = now_part
            .segments
            .iter()
            .filter_map(|s| {
                Some((
                    Id::new(s.segment_id.as_str())?,
                    Id::new(s.provider.as_str())?,
                ))
            })
            .collect();
        let state = now_part.state;
        if state == OrderState::Stuck {
            // What rests at the node is held there, so the ceilings in flight and the stuck view count it.
            if let Some((segment, provider, asset, amount)) = resting {
                match parts
                    .exposures
                    .hold_resting(&order, &segment, &provider, &asset, &amount)
                {
                    Ok(()) | Err(HoldError::AlreadyHeld) => {}
                    Err(HoldError::Overflow) => {
                        return Err(StuckError::Plan(
                            "the value resting there overflows its provider's",
                        ));
                    }
                }
            }
            parts.exposures.mark_stuck(&order);
        }
        self.declared.insert(
            at.clone(),
            Declared {
                state,
                since: parts.clock.now(),
                segments,
                moved: Vec::new(),
                in_motion: None,
                resolved: false,
            },
        );
        Ok(receipt)
    }

    /// One input about a part, by Core, built and checked to apply to the part as Core follows it.
    fn part_input(
        parts: &mut Parts<'_>,
        order: &Id,
        part: &Id,
        core: &Actor,
        observed: Observed,
    ) -> Result<RecordedInput, StuckError> {
        let followed = parts.segments.order(order).ok_or(StuckError::Unknown)?;
        let current = followed
            .parts
            .iter()
            .find(|p| p.part_id.as_str() == part.as_str())
            .ok_or(StuckError::Unknown)?;
        if current.state == OrderState::Stuck
            && matches!(
                observed,
                Observed::NoRoute { .. } | Observed::StuckDeclared { .. }
            )
        {
            return Err(StuckError::AlreadyStuck);
        }
        let when = now(parts.clock)?;
        let input = RecordedInput {
            record_id: stm::RecordId::new(parts.fresh.id().as_str())
                .ok_or(StuckError::Id("a record id"))?,
            recorded_at: stm::Timestamp::new(when.as_str())
                .ok_or(StuckError::Append(AppendFailure::Refused(NO_TIME)))?,
            time_source: stm_id("core_clock")?,
            source: Source {
                kind: SourceKind::Orchestrator,
                id: stm_id(core.acts.as_str())?,
            },
            standing: Standing::Verified,
            subject: Subject {
                order: stm_id(order.as_str())?,
                part: Some(stm_id(part.as_str())?),
                segment: None,
            },
            observed,
        };
        let followed = parts.segments.order(order).ok_or(StuckError::Unknown)?;
        let after = Stm::transition(followed, &input);
        if after.last_input.outcome != (stm::Outcome::Applied {}) {
            return Err(StuckError::NotApplicable(after.last_input.outcome));
        }
        Ok(input)
    }
}

/// What `reader`, a provider, reads of `segment` of `order`: its state and its part's, on a read of that segment
/// policy allows, recorded either way (`REQ-ORD-6`, `REQ-AUZ-7`). The read names the segment's provider as the
/// order Core follows has it, never the reader's word, and policy holds the reader to it. Policy is asked first,
/// and a refused reader is told [`StatusError::NotReadable`] alone, whether or not the segment exists; only an allowed
/// reader is told [`StatusError::Unknown`] (as `Segments::status`).
pub fn seen_by_provider(
    segments: &Segments,
    reads: &mut dyn Reads,
    clock: &dyn Clock,
    fresh: &mut dyn Fresh,
    reader: &Actor,
    order: &Id,
    segment: &Id,
) -> Result<ProviderView, StatusError> {
    // What Core follows of the segment, if anything; policy is asked either way, before the reader is told anything.
    let followed = segments.order(order).and_then(|followed| {
        followed.parts.iter().find_map(|p| {
            p.segments
                .iter()
                .find(|s| s.segment_id.as_str() == segment.as_str())
                .map(|s| (p, s))
        })
    });
    // A segment Core doesn't follow has no provider of its own to name: the read names the reader's party, which
    // policy holds to the log's record of who moved value on the segment, so a reader that isn't its provider is
    // refused as it is for one that exists.
    let provider = match &followed {
        Some((_, seg)) => Id::new(seg.provider.as_str()).ok_or(StatusError::Unknown)?,
        None => reader.party.clone(),
    };
    let at = clock
        .now()
        .timestamp()
        .ok_or(StatusError::Append(AppendFailure::Refused(NO_TIME)))?;
    let answer = reads
        .check_read(&ReadCheck {
            request: fresh.id(),
            reader: reader.clone(),
            reads: rutent_contracts::core_internal::Reads::Segment {
                order: order.clone(),
                segment: segment.clone(),
                provider,
            },
            permission: None,
            at,
        })
        .map_err(StatusError::Append)?;
    // A refused reader is told nothing of why: the reason stays in the log, so no answer tells it whether the
    // segment exists (`REQ-AUZ-7`, as `Segments::status`). Only an allowed reader is told it is unknown.
    if !matches!(answer.outcome, ReadOutcome::Allowed {}) {
        return Err(StatusError::NotReadable);
    }
    let (part, seg) = followed.ok_or(StatusError::Unknown)?;
    Ok(ProviderView {
        order: order.clone(),
        part: Id::new(part.part_id.as_str()).ok_or(StatusError::Unknown)?,
        segment: segment.clone(),
        part_state: part.state,
        segment_state: seg.state,
        platform_record: segments.platform_record(order, segment).cloned(),
    })
}

/// What rests at the node `part`'s value is evidenced at, where no segment of the part holds anything in flight:
/// what its last settled segment handed on there, in the asset it arrived in, under that segment and at its
/// provider.
fn resting(
    segments: &Segments,
    exposures: &Exposures,
    order: &Id,
    part: &Id,
) -> Option<(Id, Id, Denomination, Amount)> {
    let followed = segments.order(order)?;
    let part = followed
        .parts
        .iter()
        .find(|p| p.part_id.as_str() == part.as_str())?;
    let held = exposures.held().any(|h| {
        &h.order == order
            && part
                .segments
                .iter()
                .any(|s| s.segment_id.as_str() == h.segment.as_str())
    });
    if held {
        return None;
    }
    let index = part
        .segments
        .iter()
        .position(|s| s.state != SegmentState::Settled)
        .unwrap_or(part.segments.len());
    let settled = part.segments.get(index.checked_sub(1)?)?;
    let segment = Id::new(settled.segment_id.as_str())?;
    let amount = segments.handed_on(order, &segment)?.clone();
    let provider = Id::new(settled.provider.as_str())?;
    Some((segment, provider, settled.to.asset.clone(), amount))
}

/// What a declared part still holds, by asset: what it holds in flight or resting at its node, less what its
/// resolutions moved. Only the assets it holds something of.
fn remaining(
    exposures: &Exposures,
    order: &Id,
    declared: &Declared,
) -> Vec<(Denomination, Amount)> {
    let mut held: Vec<(Denomination, Amount)> = Vec::new();
    for h in exposures.stuck() {
        if &h.order == order && declared.segments.iter().any(|(s, _)| s == &h.segment) {
            add_moved(&mut held, &h.asset, &h.amount);
        }
    }
    held.into_iter()
        .filter_map(|(asset, amount)| {
            let moved = declared
                .moved
                .iter()
                .find(|(a, _)| a == &asset)
                .map_or_else(Amount::zero, |(_, m)| m.clone());
            let left = amount.checked_sub(&moved).unwrap_or_else(Amount::zero);
            (!left.is_zero()).then_some((asset, left))
        })
        .collect()
}

/// Whether `resolution` moves the part's own value: in an asset it holds, all that it still holds there (`THR-77`), and
/// a deliver through a provider of the part. A part is resolved once, on its resolution's move done
/// (`only-a-declared-stuck-part-is-resolved`), so a resolution moving less would strand the rest.
///
/// A hand-on's `by` names the holding account of the node where the value rests, which runs no segment of the part's
/// route and, where the node's account is the operator's plain wallet, runs no route at all (`T-020-33`): it is no
/// provider of the part, and what it must be, the node's registered holding account and nothing else, is the
/// production mover's to hold the hand-on to before the account is asked anything (`Mover::plan_hand`), where
/// Core's records of the nodes' accounts are.
fn within(
    exposures: &Exposures,
    order: &Id,
    declared: &Declared,
    resolution: &Resolution,
) -> Result<(), ResolveError> {
    let (by, asset, amount, delivers) = match resolution {
        Resolution::Deliver {
            by, asset, amount, ..
        } => (by, asset, amount, true),
        Resolution::HandOn {
            by, asset, amount, ..
        } => (by, asset, amount, false),
    };
    let left = remaining(exposures, order, declared)
        .into_iter()
        .find(|(a, _)| a == asset)
        .map_or_else(Amount::zero, |(_, l)| l);
    if (delivers && !declared.segments.iter().any(|(_, p)| p == by)) || amount.amount() != &left {
        return Err(ResolveError::NotItsValue);
    }
    Ok(())
}

/// Two actors' word: the confirmer is of another accountable party and another login than the one whose word it
/// confirms (`REQ-AUZ-4`, ADR-0011).
fn two_actors(first: &Actor, second: &Actor) -> Result<(), ResolveError> {
    if first.party == second.party {
        return Err(ResolveError::SameParty);
    }
    if first.acts == second.acts {
        return Err(ResolveError::SameLogin);
    }
    Ok(())
}

/// Whether the statement `evidence` names is a party's word about `order` (`confirmer-evidence-party`, `T-020-40`),
/// and, for a confirmation or a decline, not the party's that made the report's own (`reported_with`). A statement the
/// history doesn't hold names no maker, so it is refused.
fn from_a_party(
    evidence: &Receipt,
    order: &Id,
    reported_with: Option<&Receipt>,
    history: &Recorded,
) -> Result<(), ResolveError> {
    let statement = party::statement_at(evidence, history).ok_or(ResolveError::OutsideTheOrder)?;
    if !party::verified_party(statement, order, history) {
        return Err(ResolveError::OutsideTheOrder);
    }
    if let Some(reported) = reported_with
        && party::statement_at(reported, history)
            .is_some_and(|r| r.attribution.maker().party == statement.attribution.maker().party)
    {
        return Err(ResolveError::ReportersOwnParty);
    }
    Ok(())
}

/// Whether a decision's evidence rests on the log: every digest names a statement the history holds, and each such
/// statement is a party's word about `order`, whatever its kind (a result, a judgement, a hold, an arrival answer, a
/// question): a statement whose maker the log verified, by a party the order involves. Core's own questions are no
/// exception: no log row ties a statement's shape to the operator, so a question shape alone proves nothing. A digest
/// the history holds no statement under names no maker and is refused (`NoEvidence`), so the rule fails closed
/// whatever a production assembly answers for policy's `Source::Kept` (`T-020-53`); and as the evidence is never
/// empty (`StuckDecide::check`) and every digest names a party's statement, the decision rests on at least one. Who
/// counts as a party is [`party::verified_party`]'s alone.
fn digests_from_a_party(
    evidence: &[Digest],
    order: &Id,
    history: &Recorded,
) -> Result<(), ResolveError> {
    if evidence.is_empty() {
        return Err(ResolveError::NoEvidence);
    }
    for digest in evidence {
        // Every stated entry with the digest is held, not the first: one statement entered twice with another
        // attribution must refuse whichever the log holds first.
        let mut named = false;
        for (_, entry) in history {
            if let Entry::Stated(statement) = entry
                && statement.commitment == *digest
            {
                named = true;
                if !party::verified_party(statement, order, history) {
                    return Err(ResolveError::OutsideTheOrder);
                }
            }
        }
        if !named {
            return Err(ResolveError::NoEvidence);
        }
    }
    Ok(())
}

/// A confirmation's evidence is its own: another statement than the report's, following the move's effect.
fn on_its_own_statement(
    evidence: &Receipt,
    reported_with: &Receipt,
    effect: &Receipt,
) -> Result<(), ResolveError> {
    if evidence == reported_with || !follows(evidence, effect) {
        return Err(ResolveError::NoEvidence);
    }
    Ok(())
}

/// A done confirmed on the report's own evidence (`REQ-AUZ-4`): only a done, on a statement stating it settled, that
/// follows the move's effect, by a party the order involves, and that is the moving provider's own: a verified
/// statement its maker made as the segment's provider, about the move's own transaction. A failed, or a statement
/// stating anything else, is no confirmation on its own report (`NoEvidence`); another maker's, or one not verified,
/// isn't the provider's own (`NotTheProvidersOwn`). The grade and the account it reached are held after grading.
fn on_the_providers_own_statement(
    evidence: &Stated,
    claimed: Resolved,
    moved: &crate::segments::UnknownMove,
    order: &Id,
    history: &Recorded,
) -> Result<(), ResolveError> {
    if claimed != Resolved::Done
        || evidence.outcome() != Some(Resolved::Done)
        || !follows(evidence.receipt(), &moved.effect)
    {
        return Err(ResolveError::NoEvidence);
    }
    from_a_party(evidence.receipt(), order, None, history)?;
    let statement =
        party::statement_at(evidence.receipt(), history).ok_or(ResolveError::OutsideTheOrder)?;
    let about = statement.about.as_ref();
    let own = matches!(
        statement.attribution,
        rutent_contracts::core_internal::Attribution::Verified { .. }
    ) && statement.attribution.maker().acts == moved.provider
        && about.is_some_and(|a| {
            a.order.as_ref() == Some(order) && a.transaction.as_ref() == Some(&moved.transaction)
        });
    if own {
        Ok(())
    } else {
        Err(ResolveError::NotTheProvidersOwn)
    }
}

/// Whether `evidence` follows `effect` in the one log both receipts are of.
fn follows(evidence: &Receipt, effect: &Receipt) -> bool {
    evidence.log == effect.log && u64::from(evidence.index) > u64::from(effect.index)
}

/// A report rests on a statement stating the outcome it reports: one that states another, or none of the move's own
/// (another maker's), backs no report (`REQ-ORD-1`). The one exception: a report of failed may rest on the provider's
/// refusal, which states no outcome of the move, as the way a move that was really refused is closed; the confirmer is
/// told what it rests on ([`crate::segments::REFUSED_REPEAT`]).
fn states(evidence: &Stated, claimed: Resolved) -> Result<(), ResolveError> {
    if evidence.outcome() == Some(claimed) || (claimed == Resolved::Failed && evidence.refused()) {
        Ok(())
    } else {
        Err(ResolveError::EvidenceStatesAnother)
    }
}

/// A confirmation's evidence bears the outcome out: a statement that states another outcome is refused, and one that
/// states none (another maker's) backs the outcome the report named.
fn bears_out(evidence: &Stated, claimed: Resolved) -> Result<(), ResolveError> {
    match evidence.outcome() {
        Some(stated) if stated != claimed => Err(ResolveError::EvidenceStatesAnother),
        _ => Ok(()),
    }
}

/// Whether `outcome` on `evidence` is a report a confirmer declined already.
fn made_again(declined: &[Report], outcome: Resolved, evidence: &Receipt) -> bool {
    declined
        .iter()
        .any(|d| d.outcome == outcome && d.evidence == *evidence)
}

/// Whether no segment of a declared part is handed over with no final outcome.
fn in_motion(segments: &Segments, order: &Id, declared: &Declared) -> Result<(), ResolveError> {
    match declared
        .segments
        .iter()
        .find(|(segment, _)| segments.handed_over(order, segment))
    {
        Some((segment, _)) => Err(ResolveError::ValueInMotion(segment.clone())),
        None => Ok(()),
    }
}

/// The decision a `resolve_stuck` action carries out.
fn carried_out_of(action: &Action) -> Option<Decided> {
    match action {
        Action::ResolveStuck { carries_out, .. } => Some(carries_out.clone()),
        _ => None,
    }
}

/// What a `resolve_stuck` action moves: its asset and amount.
fn moved_by(action: &Action) -> Option<(Denomination, Amount)> {
    match action {
        Action::ResolveStuck {
            resolution:
                Resolution::Deliver { asset, amount, .. } | Resolution::HandOn { asset, amount, .. },
            ..
        } => Some((asset.clone(), amount.amount().clone())),
        _ => None,
    }
}

/// Adds `amount` of `asset` to `sums`.
fn add_moved(sums: &mut Vec<(Denomination, Amount)>, asset: &Denomination, amount: &Amount) {
    match sums.iter_mut().find(|(a, _)| a == asset) {
        Some((_, sum)) => {
            if let Some(total) = sum.checked_add(amount) {
                *sum = total;
            }
        }
        None => sums.push((asset.clone(), amount.clone())),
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

fn key(order: &Id, part: &Id) -> (String, String) {
    (order.as_str().to_owned(), part.as_str().to_owned())
}

/// A tuple's key: its provider and the endpoints it runs between.
fn tuple_key(provider: &Id, from: &Endpoint, to: &Endpoint) -> String {
    let endpoint = |e: &Endpoint| serde_json::to_string(e).unwrap_or_default();
    format!("{}|{}|{}", provider.as_str(), endpoint(from), endpoint(to))
}

fn stm_id(text: &str) -> Result<stm::Id, StuckError> {
    stm::Id::new(text).ok_or(StuckError::Id("an id"))
}

fn safe(seconds: u64) -> Result<SafeInteger, StuckError> {
    SafeInteger::try_from(seconds)
        .map_err(|_| StuckError::Plan("a time in seconds is a safe integer"))
}

fn now(clock: &dyn Clock) -> Result<Timestamp, AppendFailure> {
    now_at(clock.now())
}

fn now_at(reading: Reading) -> Result<Timestamp, AppendFailure> {
    reading.timestamp().ok_or(AppendFailure::Refused(NO_TIME))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct At(u64);

    impl Clock for At {
        fn now(&self) -> Reading {
            Reading::at(self.0)
        }
    }

    fn cop() -> Denomination {
        Denomination {
            id: "COP".into(),
            decimals: 2,
        }
    }

    fn id(text: &str) -> Id {
        Id::new(text).unwrap()
    }

    fn declared(
        stuck: &mut Stuck,
        exposures: &mut Exposures,
        order: &str,
        since: u64,
        amount: &str,
    ) {
        let segment = id(&format!("{order}-s1"));
        exposures
            .hold_resting(
                &id(order),
                &segment,
                &id("reserve"),
                &cop(),
                &Amount::new(amount).unwrap(),
            )
            .unwrap();
        exposures.mark_stuck(&id(order));
        stuck.declared.insert(
            (order.to_owned(), "p1".to_owned()),
            Declared {
                state: OrderState::Stuck,
                since: Reading::at(since),
                segments: vec![(segment, id("reserve"))],
                moved: Vec::new(),
                in_motion: None,
                resolved: false,
            },
        );
    }

    /// Fifty small orders stuck for an hour and one large one stuck a minute ago: the large one comes first, then
    /// the small ones oldest first, each at its value; a resolved order and one waiting for the customer are not
    /// on the view.
    // verifies: REQ-OPS-2
    #[test]
    fn one_large_stuck_order_is_seen_among_many_small() {
        let (mut stuck, mut exposures) = (Stuck::new(), Exposures::new());
        for n in 0..50 {
            declared(
                &mut stuck,
                &mut exposures,
                &format!("small-{n:02}"),
                1_000 + n,
                "1000",
            );
        }
        declared(&mut stuck, &mut exposures, "large", 4_540, "500000000");
        declared(&mut stuck, &mut exposures, "resolved", 0, "900000000");
        if let Some(d) = stuck
            .declared
            .get_mut(&("resolved".to_owned(), "p1".to_owned()))
        {
            d.resolved = true;
        }
        declared(&mut stuck, &mut exposures, "waiting", 0, "800000000");
        if let Some(d) = stuck
            .declared
            .get_mut(&("waiting".to_owned(), "p1".to_owned()))
        {
            d.state = OrderState::WaitingForCustomer;
        }
        let seen = stuck.stuck_values(&exposures, &At(4_600));
        assert_eq!(seen.len(), 51);
        assert_eq!(
            seen[0],
            StuckValue {
                order: id("large"),
                asset: cop(),
                amount: Amount::new("500000000").unwrap(),
                age_seconds: 60,
            }
        );
        assert_eq!(seen[1].order.as_str(), "small-00");
        assert_eq!(seen[1].age_seconds, 3_600);
        assert_eq!(seen[50].order.as_str(), "small-49");
        assert!(
            seen.iter()
                .all(|v| v.order.as_str() != "resolved" && v.order.as_str() != "waiting")
        );
    }

    /// A split order's first part is stuck and resolved; its second was never declared stuck and still holds its
    /// segment in flight. Resolving the first releases its own hold and keeps the second's, and the order's stuck
    /// mark with it, so a live hold is never dropped from the ceilings.
    // verifies: REQ-ORD-8, REQ-AUZ-4
    #[test]
    fn resolving_one_part_keeps_another_parts_live_hold() {
        let (mut stuck, mut exposures) = (Stuck::new(), Exposures::new());
        declared(&mut stuck, &mut exposures, "split", 0, "600");
        exposures
            .hold_resting(
                &id("split"),
                &id("p2-s1"),
                &id("reserve"),
                &cop(),
                &Amount::new("400").unwrap(),
            )
            .unwrap();
        stuck.release_part(
            &mut exposures,
            &mut Segments::new(),
            &id("split"),
            &id("p1"),
        );
        let left: Vec<_> = exposures
            .held()
            .map(|h| (h.segment.as_str().to_owned(), h.amount.clone()))
            .collect();
        assert_eq!(
            left,
            vec![("p2-s1".to_owned(), Amount::new("400").unwrap())]
        );
        assert_eq!(exposures.stuck().len(), 1, "the order's stuck mark stays");
        assert!(stuck.stuck_values(&exposures, &At(10)).is_empty());
    }

    /// What the real `resolve` step writes, once all of a part's value moved, is what the reversals read as the
    /// closure: the part's `stuck_resolved` in the log, which `Reversals::follow` finds under the same order and part,
    /// and which closes no other part.
    // verifies: REQ-ORD-3, REQ-AUZ-4
    #[test]
    fn what_resolve_writes_is_what_the_reversals_read_as_the_closure() {
        use rutent_contracts::core_internal::calls::{AppendFailure, GeneralEntry, Log};
        use rutent_contracts::core_internal::{Action, Decided, Entry, Receipt, Resolution};
        use rutent_contracts::state_machine::RecordedInput;

        struct Kept(Vec<(Receipt, Entry)>);
        impl Log for Kept {
            fn append(&mut self, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
                let entry = entry.entry().clone();
                let value = rutent_prov::module::wire::sha256(
                    &rutent_contracts::provider_role::to_canonical(&entry).expect("canonical"),
                );
                let receipt: Receipt = serde_json::from_value(serde_json::json!({
                    "log": "log-1", "index": self.0.len(),
                    "entry": { "algorithm": "sha-256", "value": value },
                }))
                .expect("a receipt");
                self.0.push((receipt.clone(), entry));
                Ok(receipt)
            }
        }
        struct Ids(u32);
        impl Fresh for Ids {
            fn id(&mut self) -> Id {
                self.0 += 1;
                id(&format!("fresh-{}", self.0))
            }
        }

        let chosen: RecordedInput = serde_json::from_str(include_str!(
            "../../../../contracts/state-machine/fixtures/valid/recorded-input-route-chosen-three-parts.json"
        ))
        .expect("a route of three parts");
        let mut declared_stuck: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/state-machine/fixtures/valid/recorded-input-stuck-declared-over-time.json"
        ))
        .expect("a stuck declaration");
        declared_stuck["subject"]["part"] = "p1".into();
        let declared_stuck: RecordedInput = serde_json::from_value(declared_stuck).unwrap();
        let (order, part) = (id("ord-1"), id("p1"));
        let clock = At(1_764_000_000);
        let mut segments = Segments::new();
        assert!(segments.follow_recorded(&clock, &[chosen, declared_stuck]));
        let destination: rutent_contracts::core_internal::Destination =
            serde_json::from_value(serde_json::json!({
                "reserve": "reserve-wallet", "node": { "network": "polygon" }, "account": "0xabc",
            }))
            .expect("a destination");
        let mut stuck = Stuck::new();
        stuck.ends.insert(
            key(&order, &part),
            Ends {
                destination: destination.clone(),
                origin: None,
            },
        );
        let action = Action::ResolveStuck {
            order: order.clone(),
            carries_out: Decided {
                request: id("req-1"),
                decision: id("dec-1"),
            },
            resolution: Resolution::Deliver {
                by: id("reserve-wallet"),
                to: destination,
                asset: cop(),
                amount: serde_json::from_value(serde_json::json!("100")).expect("an amount"),
            },
            transaction: id("tx-resolve"),
        };
        let (mut log, mut fresh) = (Kept(Vec::new()), Ids(0));
        let (issued, mut exposures) = (Issued::default(), Exposures::new());
        let core = Actor {
            party: id("operator"),
            acts: id("rutent-core"),
            role: rutent_contracts::core_internal::Role::Core,
            kind: rutent_contracts::core_internal::ActorKind::Component,
        };
        let mut parts = Parts {
            clock: &clock,
            log: &mut log,
            fresh: &mut fresh,
            issued: &issued,
            segments: &mut segments,
            exposures: &mut exposures,
        };
        stuck
            .resolve(&mut parts, &core, (&order, &part), &action, None)
            .expect("the resolution is recorded");
        let written = log.0.clone();
        let resolved: Vec<_> = written
            .iter()
            .filter(|(_, e)| {
                matches!(e, Entry::Verified(v) if matches!(&v.what,
                    What::Input { input } if matches!(input.observed, Observed::StuckResolved { .. })))
            })
            .collect();
        assert_eq!(resolved.len(), 1, "one stuck_resolved: {written:?}");

        let mut reversals = crate::reversal::Reversals::new();
        reversals.follow(&order, &written);
        assert_eq!(reversals.closed_by(&order, &part), Some(&resolved[0].0));
        assert_eq!(reversals.closed_by(&order, &id("p2")), None);
    }
}
