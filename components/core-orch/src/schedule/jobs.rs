//! Each job of Core's schedule, as Core runs it (`T-020-48`, the review of its first build, B2): the body of every job
//! is here, in `core-orch`, over [`Ports`], which the deployment answers and which decide nothing.
//!
//! # Whose is what
//!
//! | Job | Core's body here | What the deployment answers ([`Ports`]) |
//! |---|---|---|
//! | late answers | the transactions each segment was sent under, the answer kept once as its maker's statement (`Reversals::later`), and acknowledged to the platform once kept or refused for good | the platform's held late answers to those transactions, which it hands over again until acknowledged |
//! | landing | `Segments::land_settled` | the register of holding accounts, asked through the platform ([`Landings`]) |
//! | measures, pairs, unbuilt pairs | `Segments::write_measures`, `write_pairs`, `write_unbuilt` | the log's comparisons and measure writer (`CMP-CORE-AUDIT`) |
//! | closing | which orders, the records of the routes each ran (intake's, each held to the log's digest), `closing::report_logged_price` | nothing more |
//! | holding check | each account of the register read once a check (`L3`) by a decided read ([`Segments::read_holding_balance`]), the reading built (account, provider, word, what Core's segments rest there, time) and checked, a public node's beside the wallet host's own record as a second comparison; an account not read, or the catalogue's holder the register doesn't name, raised once a spell (`holding_not_read`) | the register of holding accounts and the host's record of each; the platform, which carries the question to the module |
//! | status questions | which segments are unknown, at whose cadence ([`super::Schedule`]), `Reversals::ask_unknown_status_again`; an answer saying the move settled, of a part not stuck, settled on through `Segments::answer_settles` once it grades at or above its tuple's floor (#634) | the platform, policy |
//! | stuck watch | which orders, their current route, `Stuck::watch`; a route Core can't name declared stuck (L7) | the notices channel |
//! | stuck reports | only a stuck part, only the move's own provider's typed answer (`L5`), the mover as reporter, the kept statement named once | policy |
//! | waits | `Arrivals::end_expired` | intake's desk |
//! | notices | `Notices::notify` over the log as it stands | the notice key and the transport |
//! | checkpoints | due on the schedule fixed in advance | the checkpointer and the store it publishes to (`CMP-CORE-AUDIT`, `REQ-AUD-14`) |
//!
//! A job reaches Core's own parts (the segments, the stuck orders, the reversals, the arrivals, the prices, the notices)
//! only as the deployment lends them, beside the ports it reaches them with ([`Ports::with_segments`] and the rest): a
//! lending method builds the parts and hands them over, and adds nothing. No job's rule is the deployment's to write
//! again, and none of its answers moves value by itself: every value-moving path is the segments' own, landing
//! included (`Segments::settled_at_node`).
//!
//! **Fails closed.** A port that can't answer leaves its job's work for the next tick: a late answer not kept, a
//! reading not taken, a price not reported are each answered in the round and tried again; a job never runs on a
//! guess. A holding account whose module doesn't give its balance is raised to the operator, never left silent.

use std::collections::{BTreeMap, BTreeSet};

use rutent_contracts::core_internal::calls::{
    AppendFailure, Authorisations, Comparisons, Measures, Operator, OutcomeDeclines, StuckOrders,
};
use rutent_contracts::core_internal::{
    Actor, Attribution, Authorisation, Difference, Entry, Frozen, HoldingNotRead, HoldingReading,
    Receipt, Role, What, Word,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::{
    Denomination, HoldingBalanceOutcome, RESULT_SHAPE, ResultBody, Statement, Tracking,
};
use rutent_contracts::router_api::{Amount, DecisionRecord, Id, PolicyBounds, PositiveAmount};
use rutent_prov::catalogue::Catalogue;
use rutent_prov::holding::HeldForOrder;

use super::{
    Duties, HoldingChecked, Late, LateTaken, Priced, Published, Reported, StatusTried, Unknown,
    WalletCompared, Watched,
};
use crate::arrival::Arrivals;
use crate::closing::{PriceDesk, report_logged_price};
use crate::hand_on::{HandOn, Parts as HandParts};
use crate::intake::Desk;
use crate::intake::Intake;
use crate::notice::{NoticeKey, Notices, Transport};
use crate::recalc::{Parts as RecalcParts, Recalculations};
use crate::reversal::{At, Moving, Parts as ReversalParts, ReversalError, Reversals};
use crate::segments::{
    ALSO_FAILED, Against, Balance, BalanceRead, ConfirmedDone, GradingOutcome, KeptWord, Landings,
    Late as Answer, LateRefused, Live, Parts as SegmentParts, REFUSED_REPEAT, RaiseDesk, RepeatOf,
    Repeated, Says, Segments, UnbuiltPair,
};
use crate::snapshot::Clock;
use crate::snapshot::Price;
use crate::stuck::{
    ConfirmingSegment, DecliningSegment, Moved, Parts as StuckParts, Reporting, ResolveError,
    Resolved, Settling, Stated, Stuck, Watch, Watching,
};
use crate::stuck::{Delivering, Mover};

pub use crate::intake::{Placed, Started};

fn id(text: &str) -> Option<Id> {
    Id::new(text)
}

/// Who Core acts as, and the deployment's operator, in whose name Core signs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actors {
    /// Core, acting on its own account.
    pub core: Actor,
    /// The operator.
    pub operator: Actor,
}

/// A public node's holding account, as the deployment's register of holding accounts names it (`REQ-CAT-23`): the module
/// that holds it and its asset, with the decimals the register gives the asset, beside the wallet host's own record of
/// what each order holds there (`REQ-AUD-15`). The balance is not here: Core reads it from the module, as a decided read
/// ([`Segments::read_holding_balance`]), and compares it with what its own segments rest at the node
/// ([`Segments::resting_totals`]), keeping the host's record as a second comparison (`T-020-63`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicAccount {
    /// The node.
    pub node: String,
    /// The provider whose module holds the account.
    pub provider: String,
    /// The asset the account holds.
    pub asset: String,
    /// The decimals of the account's asset, as the register gives them.
    pub decimals: u8,
    /// What the wallet host's own record says each order holds there, in order name order.
    pub attribution: Vec<HeldForOrder>,
}

/// A public node's holding account that a reserve provider owns, as the deployment's register of reserve-owned accounts
/// names it (`REQ-CAT-23`, F-020 Shape A): read from the owner's own module under the owner's id, and checked to
/// cover what Core's segments rest there. No wallet host holds a record of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveAccount {
    /// The node.
    pub node: String,
    /// The reserve provider that owns the account, whose module answers for it.
    pub owner: String,
    /// The asset the account holds.
    pub asset: String,
    /// The decimals of the account's asset, as the register gives them.
    pub decimals: u8,
}

/// The account a private node's publisher keeps for the value resting inside it, as the deployment's register of
/// holding accounts names it (`REQ-CAT-23`): it outlives a restart of Core, as the register does (`S1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherAccount {
    /// The private node.
    pub node: String,
    /// The publisher whose word its balance is.
    pub publisher: String,
    /// The module that answers for it, which the platform runs.
    pub module: String,
    /// The asset it holds.
    pub asset: String,
    /// The asset's decimals.
    pub decimals: u8,
}

/// What a job does with the stuck orders the deployment lends: the stuck orders, what they reach, policy and the
/// operator's channel.
pub type StuckLent<'f> =
    dyn FnMut(&mut Stuck, &mut StuckParts<'_>, &mut dyn StuckOrders, &mut dyn Operator) + 'f;

/// What a confirmation of a done report does with what the deployment lends to settle a segment: the stuck orders,
/// what they reach, policy, and what the segments' settlement reaches ([`Settling`]).
pub type SettlingLent<'f> =
    dyn FnMut(&mut Stuck, &mut StuckParts<'_>, &mut dyn StuckOrders, &mut Settling<'_>) + 'f;

/// What a job does with the recalculations the deployment lends: the recalculations, what they reach, and the prices.
pub type RecalculationsLent<'f> =
    dyn FnMut(&mut Recalculations, &mut RecalcParts<'_>, &[Price]) + 'f;

/// What a stuck command does with what the deployment lends to carry a move out: the stuck orders, what they reach,
/// policy, and the production mover with what a hand-on's withdrawal reaches.
pub type MoverLent<'f> =
    dyn FnMut(&mut Stuck, &mut StuckParts<'_>, &mut dyn StuckPolicy, &mut Delivering<'_>) + 'f;

/// The policy a stuck command is decided by: its two steps and the settling of an unknown move
/// ([`StuckOrders`]), and the decline of a report ([`OutcomeDeclines`]). It adds nothing of its own: a policy that
/// offers both is one (`T-030-18`).
pub trait StuckPolicy: StuckOrders + OutcomeDeclines {}

impl<T: StuckOrders + OutcomeDeclines + ?Sized> StuckPolicy for T {}

/// The platform as a reversal reaches it: the modules a reversal asked of a failed provider is carried out through, and
/// the providers' modules a reserve's confirmation question is handed to, exactly as Core signed it (`REQ-ORD-3`).
pub trait ReversalPlatform {
    /// The module platform, which carries out a decided reversal.
    fn modules(&mut self) -> &mut dyn crate::segments::Modules;
    /// The providers' modules, asked a question that moves nothing.
    fn providers(&mut self) -> &mut dyn crate::rounds::Providers;
}

/// What a reversal step reaches besides the reversals' parts: the operator key a question is signed with, policy's one
/// decision call, the platform, the stuck orders a dispute is declared through, and the register of actors that binds
/// an operator's login to the party it states (`REQ-ORD-3`, `REQ-ORD-11`, `REQ-ORD-30`, `T-020-61` item 10).
pub struct ReversalDesk<'a> {
    /// The operator key.
    pub key: &'a mut dyn crate::rounds::OperatorKey,
    /// Policy's one decision call.
    pub decisions: &'a mut dyn rutent_contracts::core_internal::calls::Decisions,
    /// The platform.
    pub platform: &'a mut dyn ReversalPlatform,
    /// The stuck orders.
    pub stuck: &'a mut Stuck,
    /// The register of actors.
    pub actors: &'a mut dyn crate::intake::Actors,
    /// The public records, as Core's own pass over its adapter for each listed network's reader reads them
    /// ([`crate::closing::Public::of`]): a reversal back into a held public node is confirmed on its network's record
    /// (`T-020-60` (6)). Never a `PublicRecords` of the deployment's own (the review of round 1, M1).
    pub records: crate::closing::Public<'a>,
    /// Core's record of the movements segments' evidence relies on, to read.
    pub closing: &'a crate::closing::Closing,
}

/// What a reversal step does with what the deployment lends: the reversals, what they reach, and the desk.
pub type ReversalsLent<'f> =
    dyn FnMut(&mut Reversals, &mut ReversalParts<'_>, &mut ReversalDesk<'_>) + 'f;

/// The deployment's ports, as Core's jobs reach them: what only the deployment can answer, and Core's own parts as the
/// deployment holds them, lent beside the ports they are reached with. No method decides anything: each reads, asks,
/// or lends, and every rule is the job's ([`Jobs`]).
pub trait Ports {
    /// Core's clock.
    fn clock(&self) -> &dyn Clock;
    /// Who Core acts as, and the operator.
    fn actors(&self) -> Actors;
    /// The log's entries, each with its receipt, as the log holds them now: a frozen view that shares them with the
    /// log, so taking it copies none, and that no later append reaches. It never fails where a shared borrow of the log
    /// is alive: the view is then taken without making room first (a plain `view()`, which cannot clone the run, so
    /// taking it copies nothing, but it is not counted by the guard either). A job that asks again drops its first view
    /// before it does, so that the log's room-making has no view to clone for; the count
    /// `rutent_contracts::core_internal::frozen_while_viewed` reads (this thread's) is the guard, and the tick tests
    /// hold it at 0. Each view taken by `frozen()` left at least 512 slots of room (the fallback `view()` is the
    /// exception).
    ///
    /// One path keeps a view across appends whose number grows with the deployment, and it can clone the log once when
    /// the store fills (a bounded clone, accepted for now): `hand_ons` holds one view for all the hand-ons it walks, an
    /// unbounded number of appends, so a tick that appends more than about a tenth of the log's length plus 512 entries
    /// after that view was taken clones the log once. No `history()` is asked inside a hand-on while `hand_ons`' view
    /// lives.
    ///
    /// `check_holdings` holds no view across an append: it takes one view per account it could not read, to see
    /// whether the account was raised already in this spell, and ends it before the lend that writes (0 to 4 entries
    /// per account: an account not read writes one, or none where it was raised already in its spell; a reading and the
    /// wallet reading each write a check, and a `raise` where the balances differ). The guard test
    /// `check_holdings_over_many_accounts_clones_no_log_and_nests_no_view` holds the nested-view count and the clone
    /// count at 0 over more accounts than a held view could cover.
    ///
    /// Every other holder of a view across a `with_*` lend appends at most a few entries under it (some none), so none
    /// can clone: `resume`, `confirm_destination`, `reverse_owed`, `ask_unknown`, `recalculate`, `no_route` and
    /// `end_refused` (`run.rs`); `settle_on_answer`, `report_kept_for`, `confirm_reported_outcome`, `late_answers`,
    /// `ask_status_again` and `notify` (`jobs.rs`); `decide_stuck`, `report_stuck_outcome`, `confirm_stuck_outcome` and
    /// `decline_stuck_outcome` (`stuck/command.rs`); `lent` (`reversal/command.rs`); `accept_linked`
    /// (`intake/linked.rs`, its second view). The rest end their view before any lend (`run_route`, `accept_fault`,
    /// `accept_linked_call`, `check_holdings`, and the first views of `report_kept_for`, `confirm_reported_outcome` and
    /// `accept_linked` (`linked.rs:138`)). That list is exhaustive: it is every caller of `Ports::history()` in
    /// `core-orch`, swept function by function (the table is in the pull request). The residual: a view taken by the
    /// fallback `view()` makes no room, so a push under it can clone once when the store fills (bloque-app/rutent#699).
    fn history(&self) -> Frozen<(Receipt, Entry)>;
    /// The bytes the evidence store keeps behind `commitment`, as the log's own read gives them: what Core reads its
    /// decision records back from, held to the log's digests (`T-020-61`).
    fn kept(&mut self, commitment: &Digest) -> Option<Vec<u8>>;
    /// The authorisation `authorisation` of `order` with the terms policy's register holds in force for it, as policy
    /// reads it from the log: `None` where it holds it in force no more, or holds none (`T-020-61`).
    fn in_force(&mut self, order: &Id, authorisation: &Id) -> Option<Authorisation>;
    /// Core's intake, to read: the orders Core started and what each runs on (`T-020-61`).
    fn intake(&self) -> &Intake;
    /// Core's arrivals, to read: the filings an order filed on an automatic deposit starts on.
    fn arrivals(&self) -> &Arrivals;
    /// Core's stuck mover, to read: the hand-on withdrawals it carried out.
    fn mover(&self) -> &Mover;
    /// Core's segments, to read.
    fn segments(&self) -> &Segments;
    /// Core's stuck orders, to read.
    fn stuck(&self) -> &Stuck;
    /// Core's reversals, to read.
    fn reversals(&self) -> &Reversals;
    /// Core's catalogue, to read.
    fn catalogue(&self) -> &Catalogue;
    /// A fresh identifier.
    fn fresh(&mut self) -> Id;

    /// The bounds Core's questions are made in: the deployment's and protocol version, as the operator's settings leave
    /// them.
    fn bounds(&self) -> PolicyBounds;
    /// The platform's late answers to the operations of `transactions`: its transaction and its bytes. The platform holds
    /// each until Core says it kept it ([`Ports::late_kept`]), so one Core couldn't record now (the log down) comes again
    /// the next tick, a restart included, and is never dropped (`NFR-6`, `T-020-63`).
    fn late_answers(&mut self, transactions: &BTreeSet<String>) -> Vec<(String, Vec<u8>)>;
    /// That Core has done with the late answer to `transaction`: kept, or refused for good. The platform hands it over no
    /// more.
    fn late_kept(&mut self, transaction: &str);
    /// The register's public holding accounts, with the wallet host's own record of each. Core reads their balances
    /// itself, through [`Ports::with_segments`].
    fn public_accounts(&self) -> Vec<PublicAccount>;
    /// The register's private nodes' accounts.
    fn publisher_accounts(&self) -> Vec<PublisherAccount>;
    /// The register's public nodes' accounts a reserve owns (F-020 Shape A): none where the deployment names none.
    fn reserve_accounts(&self) -> Vec<ReserveAccount> {
        Vec::new()
    }
    /// Runs the checkpointer's ticks due and publishes what they issue (`REQ-AUD-14`); how many it published.
    ///
    /// # Errors
    ///
    /// Why it stopped.
    fn run_checkpoints(&mut self) -> Result<usize, String>;
    /// Refreshes the prices Core quotes from ([`crate::rounds::prices::refresh`]); each tuple's refresh. A deployment
    /// that sources no prices this way (the scenario assembly, which builds its prices from its stand-ins) refreshes
    /// none.
    fn refresh_prices(&mut self) -> Vec<crate::rounds::prices::Refreshed> {
        Vec::new()
    }
    /// Asks the start-up check again of each listed network whose reader failed it, where its wait has passed
    /// ([`crate::closing::readers::Readers::recheck`], `T-030-17`); each attempt. A deployment with no reader adapter of
    /// its own (the scenario assembly) asks none.
    fn recheck_readers(&mut self) -> Vec<crate::closing::readers::Rechecked> {
        Vec::new()
    }
    /// What the log took reaches the state machine.
    fn fed(&mut self);

    /// Lends intake, to hold what an order Core started runs on (`T-020-61`).
    fn with_intake(&mut self, with: &mut dyn FnMut(&mut Intake));
    /// Lends policy's authorisations, to register a linked order's authorisation as its acceptance names it, with the
    /// register of the orders' records handed over before the log holds them ([`crate::arrival::FiledOrders`]): a
    /// linked order is authorised before anything of it is recorded (the review of #641, M1), so its record is handed
    /// over for policy to read its parties from, and withdrawn once policy answered.
    fn with_authorisations(
        &mut self,
        with: &mut dyn FnMut(&mut dyn Authorisations, &mut dyn crate::arrival::FiledOrders),
    );
    /// Lends Core's own register of the routes linked orders were accepted on, for Core to keep one in as it accepts
    /// the order ([`crate::intake::linked::accept_linked`], `T-020-68`): the register the mover holds a hand-on's route
    /// to. A deployment that lends none accepts no linked order.
    fn with_linked(&mut self, with: &mut dyn FnMut(&mut crate::stuck::Linked));
    /// Lends the recalculations, with what a recalculation reaches and the prices Core holds (`REQ-ORD-22`).
    fn with_recalculations(&mut self, with: &mut RecalculationsLent<'_>);
    /// Lends the hand-ons, with what a hand-on reaches (`REQ-ORD-43`).
    fn with_hand_on(&mut self, with: &mut dyn FnMut(&mut HandOn, &mut HandParts<'_>));
    /// Lends the stuck orders with the production mover, policy and what a hand-on's withdrawal reaches: what a decided
    /// move of a stuck order is carried out through (`REQ-AUZ-4`).
    fn with_mover(&mut self, with: &mut MoverLent<'_>);
    /// Lends the segments, with what they reach.
    fn with_segments(&mut self, with: &mut dyn FnMut(&mut Segments, &mut SegmentParts<'_>));
    /// Lends the reversals, with what they reach and what a question to a provider moves through.
    fn with_reversals(
        &mut self,
        with: &mut dyn FnMut(&mut Reversals, &mut ReversalParts<'_>, &mut Moving<'_>),
    );
    /// Lends the reversals with what a reversal step reaches: the operator key, policy, the platform, the stuck orders
    /// and the register of actors ([`ReversalDesk`]).
    fn with_reversal_desk(&mut self, with: &mut ReversalsLent<'_>);
    /// Lends the stuck orders, with what they reach, policy and the operator's channel.
    fn with_stuck(&mut self, with: &mut StuckLent<'_>);
    /// Lends the stuck orders with what settling a segment reaches, `live` being the part the segment is on: what a
    /// confirmation of a report is carried out through, a done one settling the segment (`AC-6`, `REQ-ORD-33`) and a
    /// failed one ending it on the platform (`REQ-MDL-20`). A deployment that lends none confirms no report, done or
    /// failed: [`confirm_reported_outcome`] answers [`NotConfirmed::NotLent`].
    fn with_settling(&mut self, _live: &Live<'_>, _with: &mut SettlingLent<'_>) {}
    /// Lends the segments with the register of holding accounts, asked through the platform.
    fn with_landings(&mut self, with: &mut dyn FnMut(&mut Segments, &mut dyn Landings));
    /// Lends the segments with the log's comparisons and measure writer.
    fn with_audit(
        &mut self,
        with: &mut dyn FnMut(&mut Segments, &mut dyn Comparisons, &mut dyn Measures),
    );
    /// Lends the price desk, with the segments to read.
    fn with_prices(&mut self, with: &mut dyn FnMut(PriceDesk<'_>, &Segments));
    /// Lends the arrivals with intake's desk.
    fn with_arrivals(&mut self, with: &mut dyn FnMut(&mut Arrivals, &mut Desk<'_, '_>));
    /// Lends the notices with the notice key and the transport.
    fn with_notices(
        &mut self,
        with: &mut dyn FnMut(&mut Notices, &mut dyn NoticeKey, &mut dyn Transport),
    );
}

/// Core's jobs over the deployment's ports: the schedule's [`Duties`], each job's body Core's own.
pub struct Jobs<'p> {
    ports: &'p mut dyn Ports,
}

impl<'p> Jobs<'p> {
    /// Core's jobs over `ports`.
    pub fn new(ports: &'p mut dyn Ports) -> Self {
        Jobs { ports }
    }

    /// The ports, to read.
    pub(super) fn ports(&self) -> &dyn Ports {
        &*self.ports
    }

    /// The ports, to ask and lend through.
    pub(super) fn ports_mut(&mut self) -> &mut dyn Ports {
        &mut *self.ports
    }

    /// The stuck watch's body for `order` alone, as [`Job::Watch`](super::Job::Watch) runs it on each order, with every
    /// guard it has: its part timed on the route Core's own record names now, and one Core can't name declared stuck on
    /// the last route the log names (`T-020-60` item (8), from the check of `T-020-61` at `7557cd9e`: no deployment keeps
    /// a copy of it, and none asks it per order: only `tick` runs it, over every order). `None` for an order that didn't
    /// start, or has no part.
    fn watch_order(&mut self, order: &Id) -> Option<Result<Watch, String>> {
        let core = self.ports.actors().core;
        let order = order.clone();
        {
            let started = self.ports.intake().started(&order)?;
            let first = started.first()?;
            let Some((record, segments)) = current_route(&*self.ports, &order, started, &first)
            else {
                // Fails closed: a route Core can't name now is never timed on another route. Its part is declared stuck,
                // for the operator, on the last route the log names for it (#316's round-3 L7, `T-020-61`).
                let part = first.part.clone();
                return Some(self.unnamed_route_stuck(&order, &part));
            };
            let part = first.part.clone();
            let mut found = Err("the stuck orders weren't lent".to_owned());
            self.ports.with_stuck(&mut |stuck, parts, _, channel| {
                found = stuck
                    .watch(
                        parts,
                        channel,
                        Watching {
                            order: &order,
                            part: &part,
                            segments: &segments,
                            record: &record,
                            at: 0,
                            core: &core,
                        },
                    )
                    .map_err(|why| format!("{why:?}"));
            });
            if let Ok(Watch::Stuck(called)) = &found {
                self.tell_overdue(&called.order, &called.segment, &core);
            }
            self.ports.fed();
            Some(found)
        }
    }

    /// [`Jobs::tell_overdue`] for each segment Core follows of `order`: for a part declared stuck on a route Core can't
    /// name, whose segments it can't single out. A grading holding nothing of one raises nothing for it.
    pub(super) fn tell_overdue_of(&mut self, order: &Id, core: &Actor) {
        for segment in segments_of(&*self.ports, order) {
            self.tell_overdue(order, &segment, core);
        }
    }

    /// Tells the grading that `segment` of `order` is past its time, and has it raise what it held for that
    /// (`REQ-ORD-29`, `REQ-ORD-33`). A raise whose record the log can't take is recorded on a later raise.
    fn tell_overdue(&mut self, order: &Id, segment: &Id, core: &Actor) {
        self.ports.with_segments(&mut |_, parts| {
            parts.grading.overdue(order, segment);
            let _ = parts.grading.raise(RaiseDesk {
                log: &mut *parts.log,
                clock: parts.clock,
                fresh: &mut *parts.fresh,
                operator: &mut *parts.channel,
                core,
            });
        });
    }
}

/// The ids of the orders Core started, in order.
fn orders(ports: &dyn Ports) -> Vec<Id> {
    ports.intake().started_orders()
}

/// The segments of `order` as Core follows them.
fn segments_of(ports: &dyn Ports, order: &Id) -> Vec<Id> {
    ports
        .segments()
        .order(order)
        .map(|followed| {
            followed
                .parts
                .iter()
                .flat_map(|p| p.segments.iter())
                .filter_map(|s| id(s.segment_id.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

/// The route `order`'s part `first` runs on now, as Core's own record holds it, which a reopened Core rebuilds from its
/// log (`Segments::routes_ran`, the round-2 review of `T-020-48`, its B4): the last recalculated route of the part, its
/// record intake's, held to the log's digest when it was taken (`T-020-61`), and its segments those of the part's current route as Core
/// follows it after the ones that had settled before the recalculation, one for each operation of the record's route;
/// the first route where none was recalculated. `None` where a recalculated route's record isn't held, or its segments
/// aren't the route's (fails closed: the round says so).
pub(super) fn current_route(
    ports: &dyn Ports,
    order: &Id,
    started: &Started,
    first: &Placed,
) -> Option<(DecisionRecord, Vec<Id>)> {
    let last = ports
        .segments()
        .routes_ran(order)
        .and_then(|(_, later)| later.iter().rev().find(|r| r.part == first.part).cloned());
    let Some(last) = last else {
        return Some((started.record.clone(), first.segments.clone()));
    };
    let record = ports.intake().decision_record(&last.record)?.clone();
    // The part's current route is what had settled before the recalculation, then the new route's segments.
    let operations = record.chosen()?.parts.first().operations.len();
    let segments = ports
        .segments()
        .order(order)?
        .parts
        .iter()
        .find(|p| p.part_id.as_str() == first.part.as_str())?
        .segments
        .iter()
        .skip(last.settled_before)
        .map(|s| id(s.segment_id.as_str()))
        .collect::<Option<Vec<_>>>()?;
    (segments.len() == operations).then_some((record, segments))
}

/// The receipt of the log's `decision_record` entry for `record`.
pub(super) fn record_entry(
    history: &[(Receipt, Entry)],
    record: &DecisionRecord,
) -> Option<Receipt> {
    history.iter().find_map(|(receipt, e)| match e {
        Entry::Verified(v) => match &v.what {
            What::DecisionRecord {
                decision_record, ..
            } if decision_record == record.record_id() => Some(receipt.clone()),
            _ => None,
        },
        Entry::Stated(_) => None,
    })
}

/// Who handed Core a statement the platform carried from `provider`'s module: that provider, acting for the publisher
/// the catalogue lists for it (the operator's for a module it publishes), never the maker the statement's envelope
/// claims. The one way Core and the deployment name it (`T-020-68`, the check of `T-020-60`).
pub fn handed_over_by(catalogue: &Catalogue, provider: &Id) -> Actor {
    crate::relay::presenter(catalogue, provider, Role::Provider)
}

/// Whether the log holds a spell of `account` not read: a raise of it since its last check, so it is not raised again
/// until it is read (rebuilt from the log, so a restart raises no spell twice). And the account's last check by
/// `provider`, the module that holds it now: a check another module gave before the account moved to this one is not
/// its check, and a raise citing it would be refused (`raise-of-a-holding-not-read-cites-its-accounts-check`), so the
/// spell would never be recorded and the account raised at every try (`T-020-60`).
fn spell_of(history: &[(Receipt, Entry)], account: &Id, provider: &Id) -> (bool, Option<Receipt>) {
    let mut in_spell = false;
    let mut last = None;
    for (receipt, entry) in history {
        let Entry::Verified(v) = entry else { continue };
        match &v.what {
            What::HoldingCheck {
                account: a,
                provider: p,
                ..
            } if a == account && p == provider => {
                in_spell = false;
                last = Some(receipt.clone());
            }
            What::Raise { raise } => {
                if let Difference::HoldingNotRead { account: a, .. } = &raise.difference
                    && a == account
                {
                    in_spell = true;
                }
            }
            _ => {}
        }
    }
    (in_spell, last)
}

/// A holding reading of the contract's shape: the account named `holding-` and its node, what each order holds there
/// (each once, none at zero), at Core's clock. `None` where a field isn't one the contract carries.
#[allow(clippy::too_many_arguments)]
fn reading_of(
    node: &str,
    provider: &str,
    asset: &str,
    decimals: u8,
    balance: &str,
    word: Word,
    held: &[(String, String)],
    at: &rutent_contracts::router_api::Timestamp,
) -> Option<HoldingReading> {
    Some(HoldingReading {
        account: id(&format!("holding-{node}"))?,
        provider: id(provider)?,
        node: id(node)?,
        asset: Denomination {
            id: asset.to_owned(),
            decimals,
        },
        balance: Amount::new(balance)?,
        word,
        held_for: held
            .iter()
            .filter(|(_, amount)| amount != "0")
            .map(|(order, amount)| {
                Some(rutent_contracts::core_internal::Held {
                    order: id(order)?,
                    amount: PositiveAmount::new(amount.clone())?,
                })
            })
            .collect::<Option<_>>()?,
        at: at.clone(),
    })
}

/// A reserve's own account's reading: the balance as its owner's module answered, beside what Core's segments rest
/// there, under the reserve's own word (M2).
fn reserve_reading_of(
    account: &ReserveAccount,
    balance: &str,
    core: &[(String, String)],
    at: &rutent_contracts::router_api::Timestamp,
) -> Option<HoldingReading> {
    reading_of(
        &account.node,
        &account.owner,
        &account.asset,
        account.decimals,
        balance,
        Word::Reserve,
        core,
        at,
    )
}

/// One account to check: where it is, its module's provider, and what was read of it.
struct ToCheck {
    node: String,
    provider: String,
    /// The account's balance beside what Core's segments rest at the node, or why it couldn't be read.
    reading: Result<HoldingReading, (HoldingNotRead, String)>,
    /// A public node's balance beside the wallet host's own record, where that record's total isn't Core's: the same
    /// balance, a second comparison (`T-020-63`).
    wallet: Option<HoldingReading>,
}

/// What Core's segments rest at `node` in `asset` for each order (`Segments::resting_totals_by_asset`): each order once, as
/// its name and its amount. A holding account holds one asset, so it is held to its own (`T-020-67`).
fn held_by(
    resting: &BTreeMap<(String, String, String), Amount>,
    node: &str,
    asset: &str,
) -> Vec<(String, String)> {
    resting
        .iter()
        .filter(|((at, _, held_asset), _)| at == node && held_asset == asset)
        .map(|((_, order, _), amount)| (order.clone(), amount.as_str().to_owned()))
        .collect()
}

/// Why an account is not read where Core's clock gives no time to stamp the reading with.
fn not_timed() -> (HoldingNotRead, String) {
    (
        HoldingNotRead::NotTimed {},
        "Core's clock gave no time to stamp a reading with".to_owned(),
    )
}

/// The sum of `amounts`, whole units, where each is a plain number: `None` where one is past a `u128`.
fn total<'a>(mut amounts: impl Iterator<Item = &'a str>) -> Option<u128> {
    amounts.try_fold(0u128, |sum, a| sum.checked_add(a.parse::<u128>().ok()?))
}

impl Jobs<'_> {
    /// Every holding account of the deployment's register read once, each once this check (`REQ-AUD-15`, the review's
    /// `L3`): a public node's from its wallet, a private node's from its publisher's module, each balance asked as a
    /// decided read and set beside what Core's own segments rest at the node (`INV-1`'s second half); a public node's
    /// beside the wallet host's own record too, where that record's total differs from Core's, since where the two are
    /// the same the second comparison can't say another thing. A holding account the catalogue lists that the register
    /// doesn't name is not read, and says so; a clock that gives no time reads none, and says so for each (`T-020-63`).
    fn read_accounts(&mut self, only: Option<&BTreeSet<String>>) -> Vec<ToCheck> {
        let at = self.ports.clock().now().timestamp();
        let wanted = |node: &str| only.is_none_or(|nodes| nodes.contains(node));
        let public: Vec<PublicAccount> = self
            .ports
            .public_accounts()
            .into_iter()
            .filter(|a| wanted(&a.node))
            .collect();
        let private: Vec<PublisherAccount> = self
            .ports
            .publisher_accounts()
            .into_iter()
            .filter(|a| wanted(&a.node))
            .collect();
        let reserve: Vec<ReserveAccount> = self
            .ports
            .reserve_accounts()
            .into_iter()
            .filter(|a| wanted(&a.node))
            .collect();
        let registered_all: BTreeSet<String> = self
            .ports
            .public_accounts()
            .into_iter()
            .map(|a| a.node)
            .chain(self.ports.publisher_accounts().into_iter().map(|a| a.node))
            .chain(self.ports.reserve_accounts().into_iter().map(|a| a.node))
            .collect();
        let resting = self.ports.segments().resting_totals_by_asset();
        let mut checks = Vec::new();
        for account in public {
            let reading = match &at {
                Some(at) => self
                    .read_balance(&account.node, &account.provider, &account.asset)
                    .and_then(|balance| {
                        let core = held_by(&resting, &account.node, &account.asset);
                        reading_of(
                            &account.node,
                            &account.provider,
                            &account.asset,
                            account.decimals,
                            &balance,
                            Word::Checked,
                            &core,
                            at,
                        )
                        .map(|reading| (reading, balance))
                        .ok_or((
                            HoldingNotRead::NotABalance {},
                            "the balance isn't an amount".to_owned(),
                        ))
                    }),
                None => Err(not_timed()),
            };
            let (reading, wallet) = match reading {
                Ok((reading, balance)) => {
                    let host: Vec<(String, String)> = account
                        .attribution
                        .iter()
                        .map(|h| (h.order.clone(), h.amount.to_string()))
                        .collect();
                    let core: Vec<(String, String)> =
                        held_by(&resting, &account.node, &account.asset);
                    let same = total(host.iter().map(|(_, a)| a.as_str()))
                        == total(core.iter().map(|(_, a)| a.as_str()))
                        && total(core.iter().map(|(_, a)| a.as_str())).is_some();
                    let wallet = (!same)
                        .then(|| {
                            at.as_ref().and_then(|at| {
                                reading_of(
                                    &account.node,
                                    &account.provider,
                                    &account.asset,
                                    account.decimals,
                                    &balance,
                                    Word::Checked,
                                    &host,
                                    at,
                                )
                            })
                        })
                        .flatten();
                    (Ok(reading), wallet)
                }
                Err(why) => (Err(why), None),
            };
            checks.push(ToCheck {
                node: account.node,
                provider: account.provider,
                reading,
                wallet,
            });
        }
        // A reserve's own account: its owner's module is asked under the owner's id, and the balance has to cover what
        // Core rests there. A read that isn't answered is raised as not read, like any other, and records no zero.
        for account in reserve {
            let reading = match &at {
                Some(at) => self
                    .read_balance(&account.node, &account.owner, &account.asset)
                    .and_then(|balance| {
                        let core = held_by(&resting, &account.node, &account.asset);
                        reserve_reading_of(&account, &balance, &core, at).ok_or((
                            HoldingNotRead::NotABalance {},
                            "the balance isn't an amount".to_owned(),
                        ))
                    }),
                None => Err(not_timed()),
            };
            checks.push(ToCheck {
                node: account.node,
                provider: account.owner,
                reading,
                wallet: None,
            });
        }
        for account in private {
            let reading = match &at {
                Some(at) => self
                    .read_balance(&account.node, &account.module, &account.asset)
                    .and_then(|balance| {
                        reading_of(
                            &account.node,
                            &account.module,
                            &account.asset,
                            account.decimals,
                            &balance,
                            Word::Publisher,
                            &held_by(&resting, &account.node, &account.asset),
                            at,
                        )
                        .ok_or((
                            HoldingNotRead::NotABalance {},
                            "the balance isn't an amount".to_owned(),
                        ))
                    }),
                None => Err(not_timed()),
            };
            checks.push(ToCheck {
                node: account.node,
                provider: account.module,
                reading,
                wallet: None,
            });
        }
        // The register is the definition of what is checked: a holding account the catalogue lists, or a node where Core's
        // own segments rest value, which the register names in neither list, is raised as not read, never silently left
        // out, whether or not value rests there (`T-020-63`, `T-020-67`).
        let mut unregistered: BTreeSet<String> =
            resting.keys().map(|(node, _, _)| node.clone()).collect();
        unregistered.extend(
            self.ports
                .catalogue()
                .nodes()
                .holders()
                .map(|(node, _)| node.to_owned()),
        );
        for node in &unregistered {
            if registered_all.contains(node) || !wanted(node) {
                continue;
            }
            let provider = self.ports.catalogue().nodes().holding(node).map_or_else(
                || "unregistered".to_owned(),
                |holder| holder.reference.clone(),
            );
            checks.push(ToCheck {
                node: node.clone(),
                provider,
                reading: Err((
                    HoldingNotRead::NotRegistered {},
                    "the register of holding accounts doesn't name a holding account the catalogue lists, or a node where Core rests value"
                        .to_owned(),
                )),
                wallet: None,
            });
        }
        self.ports.fed();
        checks
    }

    /// Carries the own operation of each segment of `order` left unknown out again, where it is due its provider's status
    /// cadence (`due`), the provider declares a repeat safe and no status query to ask where it stands by, and policy
    /// permits it: a decided effect, as the original move was (`REQ-AUZ-1`, `T-020-63`). Which segments were tried, whether
    /// or not the platform had an answer: a refusal by policy waits its cadence as an answer does, and a failure to record
    /// it is tried again next tick, as is one the platform would not run now, of which nothing is written.
    fn repeat_unknown(
        &mut self,
        order: &Id,
        sent: &BTreeMap<String, Id>,
        due: &dyn Fn(&Unknown) -> bool,
    ) -> Vec<Unknown> {
        let core = self.ports.actors().core;
        let mut tried = Vec::new();
        for (transaction, segment) in sent {
            let Some(moved) = self.ports.segments().unknown_move(order, segment) else {
                continue;
            };
            let unknown = Unknown {
                order: order.clone(),
                segment: segment.clone(),
                provider: moved.provider.as_str().to_owned(),
            };
            let declared = self.ports.catalogue().declared_by(&unknown.provider);
            let repeatable = declared.is_some_and(|d| {
                d.safe_retry == Some(true) && !d.tracking.contains(&Tracking::StatusQuery)
            });
            let (Some(tx), true) = (id(transaction), repeatable && due(&unknown)) else {
                continue;
            };
            let mut outcome = Repeated::Failed;
            self.ports.with_segments(&mut |segments, parts| {
                outcome = segments.carry_again(
                    parts,
                    &RepeatOf {
                        order,
                        segment,
                        provider: &moved.provider,
                        transaction: &tx,
                        core: &core,
                    },
                );
            });
            if !matches!(outcome, Repeated::Failed | Repeated::NotNow) {
                tried.push(unknown);
            }
        }
        self.ports.fed();
        tried
    }

    /// The balance `provider`'s module states for the account of `node` in `asset`: the read is decided and recorded as
    /// an effect before the module is asked ([`Segments::read_holding_balance`]), and the answer is taken only as the
    /// answer to that question: a result of the transaction asked under, stating a balance. Why it wasn't read, else.
    fn read_balance(
        &mut self,
        node: &str,
        provider: &str,
        asset: &str,
    ) -> Result<String, (HoldingNotRead, String)> {
        let actors = self.ports.actors();
        let bounds = self.ports.bounds();
        let mut read = Balance::Failed;
        self.ports.with_segments(&mut |segments, parts| {
            read = segments.read_holding_balance(
                parts,
                &BalanceRead {
                    node,
                    provider,
                    asset,
                    bounds: &bounds,
                    operator: &actors.operator,
                    core: &actors.core,
                },
            );
        });
        let (transaction, bytes) = match read {
            Balance::Denied => {
                return Err((
                    HoldingNotRead::NotPermitted {},
                    "policy didn't permit the read".to_owned(),
                ));
            }
            Balance::Failed => {
                return Err((
                    HoldingNotRead::NotAnswered {},
                    "the platform passed no answer".to_owned(),
                ));
            }
            Balance::Answered(transaction, bytes) => (transaction, bytes),
        };
        let Ok(answered) = serde_json::from_slice::<Statement<ResultBody>>(&bytes) else {
            return Err((
                HoldingNotRead::AnotherAnswer {},
                "the answer isn't a result".to_owned(),
            ));
        };
        let ResultBody::HoldingBalance(result) = answered.statement else {
            return Err((
                HoldingNotRead::AnotherAnswer {},
                "the module answered another question".to_owned(),
            ));
        };
        if result.transaction != transaction.as_str() {
            return Err((
                HoldingNotRead::AnotherAnswer {},
                "the answer names another transaction".to_owned(),
            ));
        }
        match result.outcome {
            HoldingBalanceOutcome::Answered(answer) => Ok(answer.balance),
            HoldingBalanceOutcome::Refused(_) => {
                Err((HoldingNotRead::Refused {}, "the module refused".to_owned()))
            }
        }
    }

    /// Settles the move of `one`, unknown until now, on `answer`, its own provider's answer to Core's status question as
    /// Core kept it (#634): taken as the segment's own provider's result about the move's transaction
    /// ([`Segments::late_kept`]) and, where it says settled, settled by the segments on it
    /// ([`Segments::answer_settles`]), the path a confirmed done takes, with no report or second actor: only where the
    /// part isn't stuck and the answer grades at or above the evidence floor of the segment's tuple. A stuck part's move
    /// settles only through its mover's report and another actor's confirmation (`AC-6`, [`Jobs::report_kept_for`]); an
    /// answer saying failed is left to that path as before. `None` where the answer says nothing settled, or the part is
    /// stuck; why it didn't settle, where it says settled; each with its outcome in the operator's tokens
    /// ([`GradingOutcome`]).
    pub(super) fn settle_on_answer(
        &mut self,
        one: &Unknown,
        answer: &Receipt,
    ) -> Option<(Result<Receipt, String>, GradingOutcome)> {
        let started = self.ports.intake().started(&one.order).cloned()?;
        let placed = started.placed(&one.segment)?;
        let stuck = self.ports.stuck().is_stuck(&one.order, &placed.part);
        self.ports
            .segments()
            .unknown_move(&one.order, &one.segment)?;
        let bytes = self
            .ports
            .reversals()
            .kept_statement_receipts(&one.order, &one.segment)
            .into_iter()
            .find(|(_, kept)| *kept == Some(answer))
            .map(|(bytes, _)| bytes.to_vec())?;
        // A stuck part's move settles by this path never. What its new answer carries for the payer is handed on here,
        // as it arrives, and never again: the report job's reporting step only reads what is kept.
        if stuck {
            let actors = self.ports.actors();
            let history = self.ports.history();
            let entry = record_entry(&history, &started.record);
            let live = started.live(&one.order, &placed, &actors, entry.as_ref());
            self.ports.with_segments(&mut |segments, parts| {
                segments.late_payer_instruction(parts, &live, &one.segment, &bytes);
            });
            self.ports.fed();
            return None;
        }
        // A provider that also said failed settles nothing with no second actor: the move waits for the stuck path.
        let failed = read_kept(self.ports, &one.order, &one.segment)
            .iter()
            .any(|kept| kept.word.says == Says::Failed);
        if failed {
            self.ports.fed();
            return None;
        }
        let actors = self.ports.actors();
        let history = self.ports.history();
        let entry = record_entry(&history, &started.record);
        let live = started.live(&one.order, &placed, &actors, entry.as_ref());
        let mut settled = None;
        self.ports.with_segments(&mut |segments, parts| {
            let late = match segments.late_kept(parts, &live, &one.segment, &bytes, answer) {
                Ok(late) => late,
                Err(why) => {
                    settled = Some((Err(format!("{why:?}")), GradingOutcome::not_counted()));
                    return;
                }
            };
            if late.says != Says::Settled {
                return;
            }
            settled = Some(
                match segments.answer_settles(
                    parts,
                    &live,
                    ConfirmedDone {
                        order: &one.order,
                        part: &placed.part,
                        segment: &one.segment,
                        evidence: &late.receipt,
                    },
                ) {
                    Ok(done) => (Ok(done), GradingOutcome::settled()),
                    Err(why) => (Err(format!("{why:?}")), GradingOutcome::of_answer(&why)),
                },
            );
        });
        self.ports.fed();
        settled
    }

    /// Writes each statement kept of the move `one` that the log didn't take when it was kept, the same entry tried
    /// again, so that a restarted Core holds it too.
    fn write_unwritten(&mut self, one: &Unknown) {
        let unwritten: Vec<Vec<u8>> = self
            .ports
            .reversals()
            .kept_statement_receipts(&one.order, &one.segment)
            .into_iter()
            .filter(|(_, receipt)| receipt.is_none())
            .map(|(bytes, _)| bytes.to_vec())
            .collect();
        let history = self.ports.history();
        self.ports.with_reversals(&mut |reversals, _, _| {
            reversals.follow(&one.order, &history);
        });
        drop(history);
        let Some(started) = self.ports.intake().started(&one.order).cloned() else {
            return;
        };
        let Some(placed) = started.placed(&one.segment) else {
            return;
        };
        let actors = self.ports.actors();
        let entry = {
            let history = self.ports.history();
            record_entry(&history, &started.record)
        };
        let live = started.live(&one.order, &placed, &actors, entry.as_ref());
        // What the log took unverified and verifies now is stated again.
        let mut restated = Vec::new();
        self.ports.with_reversals(&mut |reversals, parts, _| {
            let at = At {
                order: &one.order,
                part: live.part,
                segment: &one.segment,
            };
            restated = reversals.restate_unverified(parts, at);
        });
        for (bytes, receipt) in restated {
            self.ports.with_segments(&mut |segments, parts| {
                let _ = segments.late_held(parts, &live, &one.segment, &bytes, Some(&receipt));
            });
        }
        for bytes in unwritten {
            // One the log still can't take waits for the next round.
            let Ok(Some(receipt)) = keep_with_the_moves(self.ports, &live, &one.segment, &bytes)
            else {
                continue;
            };
            self.ports.with_segments(&mut |segments, parts| {
                // One that doesn't count is no evidence to hold, and is kept all the same.
                let _ = segments.late_held(parts, &live, &one.segment, &bytes, Some(&receipt));
            });
        }
    }

    /// The stuck move `one` reported to its mover from what Core kept of its provider's answers (`AC-6`, `REQ-ORD-1`):
    /// only a segment of a part Core declared stuck, only an answer the segments judge the move's own provider's and
    /// saying failed or settled (typed, `L5`), the move's mover as the reporter, and the statement named by the entry
    /// it was kept as, once (no second entry of the same bytes). One already reported is not told again.
    fn report_kept_for(&mut self, one: &Unknown) -> Vec<Reported> {
        let Some(started) = self.ports.intake().started(&one.order).cloned() else {
            return Vec::new();
        };
        let Some(placed) = started.placed(&one.segment) else {
            return Vec::new();
        };
        if !self.ports.stuck().is_stuck(&one.order, &placed.part) {
            return Vec::new();
        }
        let Some(moved) = self.ports.segments().unknown_move(&one.order, &one.segment) else {
            return Vec::new();
        };
        let words = read_kept(self.ports, &one.order, &one.segment);
        // No failed is reported while a kept statement stands against it, whichever was kept first: nothing of the move
        // is closed as not having happened on a word the provider also says the opposite of.
        let against = words.iter().any(|kept| kept.word.against.is_some());
        let both = answered_both_ways(&words);
        // Each with the receipts the statement was kept under before, which a report declined already may name.
        let judged: Vec<(Answer, Vec<Receipt>)> = words
            .into_iter()
            .filter_map(|kept| {
                let late = Answer {
                    receipt: kept.receipt?,
                    says: kept.word.says,
                    refused: kept.word.refused,
                };
                Some((late, kept.earlier))
            })
            .collect();
        // The provider's answer is reported ahead of any refusal, whichever was kept first: a move has one report at
        // a time, standing until declined.
        let answered = judged
            .iter()
            .any(|(late, _)| matches!(late.says, Says::Settled | Says::Failed));
        let mut reported = Vec::new();
        for (late, earlier) in judged {
            let outcome = match late.says {
                Says::Failed if against => continue,
                Says::Failed => Resolved::Failed,
                Says::Settled => Resolved::Done,
                // A refusal says nothing of the move, and nothing settles on it: it is still put before a second
                // actor, with its warning, as the only way a move that was really refused is closed.
                Says::Unknown if late.refused && !answered && !against => Resolved::Failed,
                Says::Unknown | Says::Nothing => continue,
            };
            let history = self.ports.history();
            let mut taken = None;
            self.ports
                .with_stuck(&mut |stuck, parts, policy, _channel| {
                    taken = Some(stuck.report_segment_outcome(
                        parts,
                        policy,
                        Reporting {
                            order: &one.order,
                            part: &placed.part,
                            segment: &one.segment,
                            reporter: &moved.mover,
                        },
                        outcome,
                        &Stated::from(&late).also_named(earlier),
                        &history,
                    ));
                });
            let Some(taken) = taken else { continue };
            if matches!(taken, Err(ResolveError::AlreadyReported)) {
                continue;
            }
            reported.push(Reported {
                unknown: one.clone(),
                statement: late.receipt.clone(),
                warning: both
                    .then_some(ALSO_FAILED)
                    .or(late.refused.then_some(REFUSED_REPEAT)),
                taken: taken
                    .map_err(|why| format!("{why:?}"))
                    .and_then(|moved| match moved {
                        Moved::AwaitsConfirmation { report } => Ok(report),
                        other => Err(format!("{other:?}")),
                    }),
            });
        }
        self.ports.fed();
        reported
    }
}

/// One statement kept of a move, as it is judged now.
struct KeptSays {
    bytes: Vec<u8>,
    word: KeptWord,
    receipt: Option<Receipt>,
    /// The receipts the statement was kept under before, which a report may still name.
    earlier: Vec<Receipt>,
    /// Whether Core itself verified it while running.
    here: bool,
}

impl KeptSays {
    /// Whether `receipt` names this statement.
    fn named(&self, receipt: &Receipt) -> bool {
        self.receipt.as_ref() == Some(receipt) || self.earlier.contains(receipt)
    }
}

/// Every statement kept of the move of `segment` of `order` left unknown, in the order kept, each judged as it is now
/// ([`Segments::word_of`]), with nothing of any taken: taking one again would hand the payer what an old one carried.
/// Read from the statements kept, which a restarted Core holds from its start, never from what a pass took since. One
/// that can't be read back, or doesn't verify now, stands against a `failed` where the log says it verified when it was
/// kept.
fn read_kept(ports: &mut dyn Ports, order: &Id, segment: &Id) -> Vec<KeptSays> {
    let Some(started) = ports.intake().started(order).cloned() else {
        return Vec::new();
    };
    let Some(placed) = started.placed(segment) else {
        return Vec::new();
    };
    let Some(provider) = ports
        .segments()
        .unknown_move(order, segment)
        .map(|unknown| unknown.provider.clone())
    else {
        return Vec::new();
    };
    let mut kept: Vec<(Vec<u8>, Option<Receipt>)> = ports
        .reversals()
        .kept_statement_receipts(order, segment)
        .into_iter()
        .map(|(bytes, receipt)| (bytes.to_vec(), receipt.cloned()))
        .collect();
    let unread = ports.reversals().unread_statements(order, segment).to_vec();
    let marks: Vec<(Vec<Receipt>, bool)> = {
        let reversals = ports.reversals();
        kept.iter()
            .map(|(bytes, _)| {
                (
                    reversals.earlier_receipts(order, segment, bytes),
                    reversals.verified_here(order, segment, bytes),
                )
            })
            .collect()
    };
    let actors = ports.actors();
    // The view ends with this block, before a caller asks for another: a view still held would make the log's
    // room-making clone the history on a tick (bloque-app/rutent#699).
    let entry = {
        let history = ports.history();
        record_entry(&history, &started.record)
    };
    let live = started.live(order, &placed, &actors, entry.as_ref());
    let mut words = Vec::new();
    ports.with_segments(&mut |segments, parts| {
        words = std::mem::take(&mut kept)
            .into_iter()
            .zip(marks.clone())
            .map(|((bytes, receipt), (earlier, here))| KeptSays {
                word: segments.word_of(parts, &live, segment, &bytes, false),
                bytes,
                receipt,
                earlier,
                here,
            })
            .collect();
    });
    words.extend(unread.into_iter().map(|receipt| KeptSays {
        bytes: Vec::new(),
        word: KeptWord {
            against: Some(Against::Unverified),
            contradicts: true,
            ..KeptWord::nothing()
        },
        receipt: Some(receipt),
        earlier: Vec::new(),
        here: false,
    }));
    if words
        .iter()
        .any(|kept| kept.word.against == Some(Against::Unverified))
    {
        let verified: Vec<bool> = {
            let history = ports.history();
            words
                .iter()
                .map(|kept| {
                    kept.word.against == Some(Against::Unverified)
                        && verified_when_kept(&history, kept.receipt.as_ref(), provider.as_str())
                })
                .collect()
        };
        ports.with_segments(&mut |segments, parts| {
            for (kept, verified) in words.iter_mut().zip(&verified) {
                if kept.word.against != Some(Against::Unverified) {
                    continue;
                }
                // One the log took and never verified stands against nothing; one it did is judged with its key as it was
                // then, and stands as unverified only where its bytes can't be read back or don't verify even so. One
                // the log hasn't taken yet has no such record, and stands as unverified until it does.
                if !verified && kept.here && !kept.bytes.is_empty() {
                    // Core verified it itself: it goes on standing against a `failed`, and nothing more is read of it.
                    let then = segments.word_of(parts, &live, segment, &kept.bytes, true);
                    kept.word = KeptWord {
                        says: Says::Nothing,
                        refused: false,
                        ..then
                    };
                } else if !verified {
                    if kept.receipt.is_some() {
                        kept.word = KeptWord::nothing();
                    }
                } else if !kept.bytes.is_empty() {
                    kept.word = segments.word_of(parts, &live, segment, &kept.bytes, true);
                }
            }
        });
    }
    words
}

/// Whether the entry at `receipt` is a statement the log verified as `provider`'s when it took it.
fn verified_when_kept(
    history: &[(Receipt, Entry)],
    receipt: Option<&Receipt>,
    provider: &str,
) -> bool {
    history.iter().any(|(at, entry)| {
        Some(at) == receipt
            && matches!(entry, Entry::Stated(stated)
                if matches!(&stated.attribution, Attribution::Verified { who } if who.acts.as_str() == provider))
    })
}

/// Whether the move's provider has answered both ways: it said `failed` of it, and has a result that stands against
/// that ([`KeptWord::contradicts`]).
fn answered_both_ways(words: &[KeptSays]) -> bool {
    words.iter().any(|kept| kept.word.failed) && words.iter().any(|kept| kept.word.contradicts)
}

/// Why no `failed` of the move is confirmed, where a kept statement stands against it: the provider's settled answer
/// first.
fn stands_against_failed(words: &[KeptSays]) -> Option<NotConfirmed> {
    let against = || words.iter().filter_map(|kept| kept.word.against);
    if against().any(|why| why == Against::Settled) {
        return Some(NotConfirmed::ProviderAnsweredSince(ANSWERED_SINCE));
    }
    against().find_map(|why| match why {
        Against::Settled => None,
        Against::NotAccepted(why) => Some(NotConfirmed::NotAccepted(why)),
        Against::Unverified => Some(NotConfirmed::NotAccepted(NOT_VERIFIED_NOW)),
    })
}

/// Whether the report resting on the statement kept at `evidence` rests on its provider's refusal.
fn rests_on_a_refusal(words: &[KeptSays], evidence: &Receipt) -> bool {
    words
        .iter()
        .any(|kept| kept.word.refused && kept.named(evidence))
}

/// What is shown of the report of `segment` of `order` resting on the statement kept at `evidence`: that its provider
/// answered both ways ([`ALSO_FAILED`]), or else that the statement is its provider's refusal ([`REFUSED_REPEAT`]).
pub fn report_warning(
    ports: &mut dyn Ports,
    order: &Id,
    segment: &Id,
    evidence: &Receipt,
) -> Option<&'static str> {
    let words = read_kept(ports, order, segment);
    if answered_both_ways(&words) {
        return Some(ALSO_FAILED);
    }
    rests_on_a_refusal(&words, evidence).then_some(REFUSED_REPEAT)
}

/// Why a mover's reported failure wasn't confirmed.
#[derive(Debug)]
pub enum NotConfirmed {
    /// The order isn't one Core started, or doesn't plan the segment.
    NotStarted,
    /// The statement isn't taken as evidence of the move's outcome.
    NotEvidence(crate::segments::LateRefused),
    /// The stuck mover refused the confirmation.
    Refused(ResolveError),
    /// The deployment lent nothing.
    NotLent,
    /// The confirmer is the segment's own provider, or acts for its publisher: a provider doesn't confirm its own word.
    ConfirmerIsProvider,
    /// The report is `failed` and the move's own provider has answered settled ([`ANSWERED_SINCE`]).
    ProviderAnsweredSince(&'static str),
    /// The report is `failed` and the move's own provider has a result of it Core doesn't accept, or can no longer
    /// verify or read back: which, and the check it fails.
    NotAccepted(&'static str),
    /// The statement handed in is no result, or names no transaction: which. Nothing of it is kept.
    NotHandedIn(&'static str),
    /// The statement a `done` report names can't be held as evidence now: why.
    ReportStatementNotHeld(crate::segments::LateRefused),
    /// Core keeps no statement of the move under the receipt the `done` names.
    ReportStatementNotKept,
    /// The move a `done` names is not one whose outcome is unknown, so it has no provider to hold the statement to.
    ReportMoveNotUnknown,
}

/// Why a `failed` report isn't confirmed while the provider's settled answer is kept.
pub const ANSWERED_SINCE: &str = "its provider has since answered: decline this report";

/// Why a `failed` report isn't confirmed while a kept result of the move no longer verifies or can't be read back.
const NOT_VERIFIED_NOW: &str =
    "its provider has a result of the move Core can no longer verify or read back";

/// The report a confirmation names (`AC-6`): what the confirmer read in it.
#[derive(Debug, Clone, Copy)]
pub struct ReportNamed<'a> {
    /// The outcome the report states.
    pub outcome: Resolved,
    /// The report's version.
    pub version: u64,
    /// The statement the report rests on.
    pub evidence: &'a Receipt,
}

/// Confirms the outcome a mover reported for the unknown `segment` of `order`, failed or done
/// (`Stuck::confirm_segment_outcome`, `Stuck::confirm_segment_done`).
///
/// # Errors
///
/// As [`confirm_reported_failure`].
pub fn confirm_reported_outcome(
    ports: &mut dyn Ports,
    order: &Id,
    segment: &Id,
    confirmer: &Actor,
    report: ReportNamed<'_>,
    other: &[u8],
) -> Result<Moved, NotConfirmed> {
    let started = ports
        .intake()
        .started(order)
        .cloned()
        .ok_or(NotConfirmed::NotStarted)?;
    let placed = started.placed(segment).ok_or(NotConfirmed::NotStarted)?;
    let actors = ports.actors();
    // A provider doesn't confirm its own word.
    not_the_provider(ports, order, segment, confirmer, &actors)?;
    // No failed is confirmed while a kept statement of the segment's own provider stands against it, whatever the report
    // rests on. A failed naming the settled answer itself is no report Core made, and is refused as such below.
    if report.outcome == Resolved::Failed {
        let words = read_kept(ports, order, segment);
        let names_the_settled = words
            .iter()
            .any(|kept| kept.word.says == Says::Settled && kept.named(report.evidence));
        if !names_the_settled && let Some(why) = stands_against_failed(&words) {
            return Err(why);
        }
    }
    // The first view ends with this block, before the second `history()` below (see `report_kept_for`).
    let entry = {
        let history = ports.history();
        record_entry(&history, &started.record)
    };
    let live = started.live(order, &placed, &actors, entry.as_ref());
    // A done is graded on the statement its report names: held here, as a restarted Core holds none yet, and judged as
    // the report judged it. One that can't be held is said, never left to grade as no evidence.
    if report.outcome == Resolved::Done {
        let word = read_kept(ports, order, segment)
            .into_iter()
            .find(|word| word.named(report.evidence))
            .ok_or(NotConfirmed::ReportStatementNotKept)?;
        // Judged by the entry it is read from now, which may be a later one than the report names.
        let read_from = word
            .receipt
            .clone()
            .unwrap_or_else(|| report.evidence.clone());
        let provider = ports
            .segments()
            .unknown_move(order, segment)
            .map(|unknown| unknown.provider.clone())
            .ok_or(NotConfirmed::ReportMoveNotUnknown)?;
        // The view ends with this block, as in `read_kept`.
        let verified = {
            let history = ports.history();
            verified_when_kept(&history, Some(&read_from), provider.as_str())
        };
        let mut held = None;
        ports.with_segments(&mut |segments, parts| {
            held =
                Some(segments.late_named(parts, &live, segment, &word.bytes, &read_from, verified));
        });
        held.ok_or(NotConfirmed::NotLent)?
            .map_err(NotConfirmed::ReportStatementNotHeld)?;
    }
    let stated = taken_as_stated(ports, &live, segment, other)?;
    let history = ports.history();
    let confirming = ConfirmingSegment {
        order,
        part: &placed.part,
        segment,
        confirmer,
        outcome: report.outcome,
        report: report.version,
        reported_with: report.evidence,
        evidence: &stated,
        core: &actors.core,
    };
    let mut moved = None;
    match report.outcome {
        // A failed one needs of the settlement's reach only the platform, which the segment ends on.
        Resolved::Failed => ports.with_settling(&live, &mut |stuck, parts, policy, settling| {
            moved = Some(stuck.confirm_segment_outcome(
                parts,
                policy,
                &mut *settling.modules,
                confirming,
                &history,
            ));
        }),
        // A done one is graded through `CMP-EVIDENCE` and settles the segment only on a grade.
        Resolved::Done => ports.with_settling(&live, &mut |stuck, parts, policy, settling| {
            moved = Some(stuck.confirm_segment_done(parts, policy, confirming, settling, &history));
        }),
        Resolved::Unknown => moved = Some(Err(ResolveError::OutcomeUnknown)),
    }
    ports.fed();
    moved
        .ok_or(NotConfirmed::NotLent)?
        .map_err(NotConfirmed::Refused)
}

/// Declines the outcome reported for the unknown `segment` of `order` ([`Stuck::decline_segment_outcome`],
/// `REQ-AUZ-1`): `decliner` is another actor than the reporter and than the segment's provider, permitted
/// `DeclineOutcome`, `report` what it read in the report and `other` another maker's statement about the move, taken as
/// evidence once. It settles and frees nothing; a new report of the move is admitted in its place.
///
/// # Errors
///
/// As [`confirm_reported_outcome`].
pub fn decline_reported_outcome(
    ports: &mut dyn Ports,
    order: &Id,
    segment: &Id,
    decliner: &Actor,
    report: ReportNamed<'_>,
    other: &[u8],
) -> Result<Moved, NotConfirmed> {
    let started = ports
        .intake()
        .started(order)
        .cloned()
        .ok_or(NotConfirmed::NotStarted)?;
    let placed = started.placed(segment).ok_or(NotConfirmed::NotStarted)?;
    let actors = ports.actors();
    not_the_provider(ports, order, segment, decliner, &actors)?;
    // The first view ends with this block, before the second `history()` below (see `report_kept_for`).
    let entry = {
        let history = ports.history();
        record_entry(&history, &started.record)
    };
    let live = started.live(order, &placed, &actors, entry.as_ref());
    let stated = taken_as_stated(ports, &live, segment, other)?;
    let history = ports.history();
    let mut declined = None;
    ports.with_mover(&mut |stuck, parts, policy, _| {
        declined = Some(stuck.decline_segment_outcome(
            parts,
            policy,
            DecliningSegment {
                order,
                part: &placed.part,
                segment,
                decliner,
                outcome: report.outcome,
                report: report.version,
                reported_with: report.evidence,
                evidence: &stated,
            },
            &history,
        ));
    });
    ports.fed();
    declined
        .ok_or(NotConfirmed::NotLent)?
        .map_err(NotConfirmed::Refused)
}

/// That `actor` may answer the report of `segment`'s unknown move: a provider doesn't answer for its own word, not the
/// module, nor an actor of the party that publishes it.
fn not_the_provider(
    ports: &mut dyn Ports,
    order: &Id,
    segment: &Id,
    actor: &Actor,
    actors: &Actors,
) -> Result<(), NotConfirmed> {
    let unknown = ports
        .segments()
        .unknown_move(order, segment)
        .ok_or(NotConfirmed::Refused(ResolveError::NotUnknown))?;
    if actor.acts.as_str() == unknown.provider.as_str() {
        return Err(NotConfirmed::ConfirmerIsProvider);
    }
    let publisher = match ports
        .catalogue()
        .publishers()
        .publisher(unknown.provider.as_str())
    {
        Some(rutent_prov::catalogue::Publisher::Party(party)) => Some(party),
        Some(rutent_prov::catalogue::Publisher::Operator) => {
            Some(actors.operator.party.as_str().to_owned())
        }
        None => None,
    };
    if publisher.is_some_and(|party| party == actor.party.as_str()) {
        return Err(NotConfirmed::ConfirmerIsProvider);
    }
    Ok(())
}

/// Why what a person hands in is no statement to name a move by, where it reads: it is no result, or names no
/// transaction. Of another shape a reopening would not read it back, and one naming no transaction may be of another
/// move.
fn no_result_of_a_transaction(bytes: &[u8]) -> Option<&'static str> {
    let body: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if body["shape"] != RESULT_SHAPE {
        return Some("the statement handed in is not a result");
    }
    body["statement"]["transaction"]
        .as_str()
        .is_none()
        .then_some("the statement handed in names no transaction")
}

/// `other`, a signed statement about `segment`'s move, taken as evidence, as a confirmation or a decline names it. One
/// about the move is kept with the move's other statements first, once, whether or not it counts, so the next
/// confirmation reads it, as a Core that reopens does. It gives the payer no instruction; one that says the withdrawal
/// ended takes the held instruction away.
fn taken_as_stated(
    ports: &mut dyn Ports,
    live: &Live<'_>,
    segment: &Id,
    other: &[u8],
) -> Result<Stated, NotConfirmed> {
    if let Some(why) = no_result_of_a_transaction(other) {
        return Err(NotConfirmed::NotHandedIn(why));
    }
    let mut of_the_move = false;
    ports.with_segments(&mut |segments, parts| {
        of_the_move = segments.of_the_move(parts, live, segment, other);
    });
    let kept = if of_the_move {
        keep_with_the_moves(ports, live, segment, other).map_err(NotConfirmed::NotEvidence)?
    } else {
        None
    };
    let mut late = None;
    ports.with_segments(&mut |segments, parts| {
        late = Some(segments.late_held(parts, live, segment, other, kept.as_ref()));
    });
    let late = late
        .ok_or(NotConfirmed::NotLent)?
        .map_err(NotConfirmed::NotEvidence)?;
    let earlier = ports
        .reversals()
        .earlier_receipts(live.order, segment, other);
    Ok(Stated::from(&late).also_named(earlier))
}

/// Keeps `bytes` with the statements of the move of `segment`, in the log and then in memory, and gives the receipt of
/// its entry: the one it has already where it, or the same result signed again, is kept. `None` where the move has no
/// first result yet, and so keeps none.
fn keep_with_the_moves(
    ports: &mut dyn Ports,
    live: &Live<'_>,
    segment: &Id,
    bytes: &[u8],
) -> Result<Option<Receipt>, LateRefused> {
    let Some(provider) = ports
        .segments()
        .unknown_move(live.order, segment)
        .map(|unknown| unknown.provider.clone())
    else {
        return Ok(None);
    };
    let history = ports.history();
    let mut kept = Ok(None);
    ports.with_reversals(&mut |reversals, parts, _| {
        reversals.follow(live.order, &history);
        let presented_by = handed_over_by(parts.catalogue, &provider);
        let at = At {
            order: live.order,
            part: live.part,
            segment,
        };
        kept = match reversals.later(parts, at, bytes, &presented_by) {
            Ok(receipt) => Ok(Some(receipt)),
            Err(ReversalError::NotAnswered) => Ok(None),
            Err(ReversalError::Append(failure)) => Err(LateRefused::Append(failure)),
            Err(_) => Err(LateRefused::Unreadable),
        };
    });
    kept
}

/// Confirms the failed outcome a mover reported for the unknown `segment` of `order` (`Stuck::confirm_segment_outcome`,
/// `AC-6`, the review's `L4`): `confirmer` is another actor than the reporter, `report` the report's version and the
/// statement it rests on (what the schedule's round told), and `other` another maker's statement about the move's
/// transaction, which bears the report out, taken as evidence once. Core records the move's final result, `failed`,
/// and the segment's `segment_failed`.
///
/// # Errors
///
/// If the order hasn't started, the statement isn't taken as evidence, or the confirmation is refused.
pub fn confirm_reported_failure(
    ports: &mut dyn Ports,
    order: &Id,
    segment: &Id,
    confirmer: &Actor,
    report: (u64, &Receipt),
    other: &[u8],
) -> Result<Moved, NotConfirmed> {
    confirm_reported_outcome(
        ports,
        order,
        segment,
        confirmer,
        ReportNamed {
            outcome: Resolved::Failed,
            version: report.0,
            evidence: report.1,
        },
        other,
    )
}

impl Duties for Jobs<'_> {
    fn run_orders(&mut self) -> super::run::Runs {
        Jobs::run_orders(self)
    }

    fn late_answers(&mut self, due: &dyn Fn(&Unknown) -> bool) -> Late {
        let mut taken = Vec::new();
        let mut repeated = Vec::new();
        for order in orders(&*self.ports) {
            let Some(started) = self.ports.intake().started(&order).cloned() else {
                continue;
            };
            let mut sent = BTreeMap::new();
            for segment in segments_of(&*self.ports, &order) {
                if let Some((transaction, _)) = self.ports.segments().sent(&order, &segment) {
                    sent.insert(transaction.as_str().to_owned(), segment);
                }
            }
            if sent.is_empty() {
                continue;
            }
            repeated.extend(self.repeat_unknown(&order, &sent, due));
            let transactions = sent.keys().cloned().collect();
            for (transaction, bytes) in self.ports.late_answers(&transactions) {
                let Some(segment) = sent.get(&transaction) else {
                    continue;
                };
                let Some(placed) = started.placed(segment) else {
                    continue;
                };
                let history = self.ports.history();
                let mut kept = Err("the reversals weren't lent".to_owned());
                // Whether it is worth handing over again: nothing was recorded for want of the reversals, the log or the
                // segment's own answer, none of which is the answer's fault.
                let mut again = true;
                // The platform hands over the late answer of the provider the segment was handed to: that provider
                // presents it, as the transport knows, never the maker the answer's own envelope claims (`T-020-68`, the
                // check of `T-020-60`; the deployment's paths name it the same way).
                let provider = self.ports.segments().order(&order).and_then(|followed| {
                    followed
                        .parts
                        .iter()
                        .flat_map(|p| p.segments.iter())
                        .find(|s| s.segment_id.as_str() == segment.as_str())
                        .and_then(|s| id(s.provider.as_str()))
                });
                self.ports.with_reversals(&mut |reversals, parts, _| {
                    reversals.follow(&order, &history);
                    let Some(provider) = provider.as_ref() else {
                        kept = Err("Core follows no provider for the segment".to_owned());
                        again = false;
                        return;
                    };
                    let presented_by = handed_over_by(parts.catalogue, provider);
                    kept = reversals
                        .later(
                            parts,
                            At {
                                order: &order,
                                part: &placed.part,
                                segment,
                            },
                            &bytes,
                            &presented_by,
                        )
                        .map_err(|why| {
                            again = matches!(
                                why,
                                ReversalError::NotAnswered
                                    | ReversalError::Append(AppendFailure::Unavailable)
                            );
                            format!("{why:?}")
                        });
                    if kept.is_ok() {
                        again = false;
                    }
                });
                self.ports.fed();
                // A late answer kept, judged the withdrawal's reserve's own word, hands the payer the instruction it
                // carries or retires the one held (provider-role 5.0.0); it records nothing more.
                if kept.is_ok() {
                    let actors = self.ports.actors();
                    let entry = record_entry(&history, &started.record);
                    let live = started.live(&order, &placed, &actors, entry.as_ref());
                    self.ports.with_segments(&mut |segments, parts| {
                        segments.late_payer_instruction(parts, &live, segment, &bytes);
                    });
                }
                // Kept, or refused for good: the platform hands it over no more. One Core couldn't record now (the log
                // down, the segment's answer not yet taken) stays with the platform, which hands it over again the next
                // tick, so it is never dropped (`T-020-63`, `NFR-6`).
                if !again {
                    self.ports.late_kept(&transaction);
                }
                taken.push(LateTaken {
                    order: order.clone(),
                    segment: segment.clone(),
                    kept,
                });
            }
            self.tell_payer_instructions(&order);
        }
        Late { taken, repeated }
    }

    fn land_settled(&mut self) -> usize {
        let mut landed = 0;
        // What a reopened Core found owed and couldn't confirm is asked again first (`T-020-60` item (8)): Core retries
        // it itself, so a release the operator confirmed since lands it on this tick.
        self.ports.with_landings(&mut |segments, landings| {
            segments.reconcile_owed(landings);
            landed = segments.land_settled(landings);
        });
        self.ports.fed();
        landed
    }

    fn write_measures(&mut self) -> usize {
        let mut written = 0;
        self.ports.with_audit(&mut |segments, _, measures| {
            written = segments.write_measures(measures);
        });
        written
    }

    fn write_pairs(&mut self) -> Result<usize, String> {
        let mut written = Err("the comparisons weren't lent".to_owned());
        self.ports.with_audit(&mut |segments, comparisons, _| {
            written = segments
                .write_pairs(comparisons)
                .map_err(|why| format!("{why:?}"));
        });
        written
    }

    fn close_completed(&mut self) -> Vec<Priced> {
        let mut priced = Vec::new();
        for order in orders(&*self.ports) {
            // The record of each route the order ran, as Core's key signed it and the log names it by digest.
            let mut records = BTreeMap::new();
            if let Some((first, later)) = self.ports.segments().routes_ran(&order) {
                let ids: Vec<Id> = std::iter::once(first.clone())
                    .chain(later.iter().map(|r| r.record.clone()))
                    .collect();
                for record in ids {
                    if let Some(held) = self.ports.intake().decision_record(&record) {
                        records.insert(record.as_str().to_owned(), held.clone());
                    }
                }
            }
            let mut outcome = None;
            self.ports.with_prices(&mut |desk, segments| {
                let before = desk.prices.of(&order).is_some();
                outcome = Some((
                    before,
                    report_logged_price(desk, &order, segments, &|id: &Id| {
                        records.get(id.as_str()).cloned()
                    }),
                ));
            });
            match outcome {
                Some((before, Ok(Some(reported)))) => priced.push(Priced {
                    order: order.clone(),
                    reported: Ok(reported),
                    now: !before,
                }),
                Some((_, Err(why))) => priced.push(Priced {
                    order: order.clone(),
                    reported: Err(why),
                    now: false,
                }),
                Some((_, Ok(None))) | None => {}
            }
        }
        priced
    }

    fn check_holdings(&mut self, only: Option<&BTreeSet<String>>) -> Vec<HoldingChecked> {
        let mut checked = Vec::new();
        for one in self.read_accounts(only) {
            let (reading, check, unread, wallet) = match one.reading {
                Ok(reading) => {
                    let mut check = Err("the comparisons weren't lent".to_owned());
                    self.ports.with_audit(&mut |_, comparisons, _| {
                        check = comparisons
                            .holding_reading(&reading)
                            .map_err(|why| format!("{why:?}"));
                    });
                    // The wallet host's own record, beside the same balance (`T-020-63`).
                    let wallet = one.wallet.map(|reading| {
                        let mut check = Err("the comparisons weren't lent".to_owned());
                        self.ports.with_audit(&mut |_, comparisons, _| {
                            check = comparisons
                                .holding_reading(&reading)
                                .map_err(|why| format!("{why:?}"));
                        });
                        WalletCompared { reading, check }
                    });
                    (Ok(reading), check, None, wallet)
                }
                Err((kind, why)) => {
                    // Raised to the operator, once in a spell of failure (fails closed: a module that keeps refusing
                    // hides no difference silently, `REQ-AUD-15`, `REQ-ORD-7`).
                    let raised = match (
                        id(&format!("holding-{}", one.node)),
                        id(&one.node),
                        id(&one.provider),
                    ) {
                        (Some(account), Some(node), Some(provider)) => {
                            // One view for this account's look at its spell, ended before the lend that appends, so
                            // no view is held across an append (bloque-app/rutent#699).
                            let (in_spell, last) = {
                                let history = self.ports.history();
                                spell_of(&history, &account, &provider)
                            };
                            if in_spell {
                                Err("raised already in this spell".to_owned())
                            } else {
                                let mut raised = Err("the comparisons weren't lent".to_owned());
                                self.ports.with_audit(&mut |_, comparisons, _| {
                                    raised = comparisons
                                        .holding_not_read(
                                            &account,
                                            &node,
                                            &provider,
                                            &kind,
                                            last.as_ref(),
                                        )
                                        .map_err(|why| format!("{why:?}"));
                                });
                                raised
                            }
                        }
                        _ => Err("the account isn't named by identifiers".to_owned()),
                    };
                    (Err(why.clone()), Err(why), Some(raised), None)
                }
            };
            checked.push(HoldingChecked {
                node: one.node,
                reading,
                check,
                not_read: unread,
                against_wallet: wallet,
            });
        }
        checked
    }

    /// Each private node an order Core started is still unsettled at, asked of each provider of the node's publisher
    /// that declares it (`REQ-ORD-41`, `REQ-AUZ-1`, `T-020-58`): for each such order, node and provider, once in a run,
    /// about the transactions of that order's segments there, and the read names that order and one of its segments. An
    /// order whose segments at the node have all settled (or had their reversal completed) is read no more: closing kept
    /// its record when it settled, so the job's reads, and the log's entries for them, are bounded by the orders in flight
    /// and not by those ever started. Each read is decided by policy and recorded as an effect, as closing's is
    /// ([`Segments::read_node_record`]), and its answer is taken as a record only as `closing::publishers::taken` allows.
    ///
    /// **What it serves.** The records go to the round ([`Round::published`](super::Round::published)) and no further: they are what the
    /// publishers state, now, of the orders in flight through their nodes, for the operator's view and for what reads a
    /// round. Closing's books are closing's own: it reads for itself, for each segment it grades, and keeps what it
    /// cites. The deployment carries each question to the platform and chooses neither node, provider nor order; where
    /// policy refuses a read nothing is asked.
    fn read_publishers(&mut self) -> Vec<Published> {
        use rutent_contracts::state_machine::SegmentState;
        use std::collections::BTreeMap;
        // For each order and node it is unsettled at: a segment of it there and the transactions of its segments there.
        let mut places: Vec<(
            Id,
            String,
            Id,
            rutent_contracts::router_api::PolicyBounds,
            BTreeSet<String>,
        )> = Vec::new();
        for order in orders(&*self.ports) {
            let (Some(started), Some(followed)) = (
                self.ports.intake().started(&order),
                self.ports.segments().order(&order),
            ) else {
                continue;
            };
            let mut here: BTreeMap<String, (Id, BTreeSet<String>, bool)> = BTreeMap::new();
            for segment in followed.parts.iter().flat_map(|part| part.segments.iter()) {
                let Some(segment_id) = id(segment.segment_id.as_str()) else {
                    continue;
                };
                // Only a segment handed over has anything to ask about.
                let Some(transaction) = self
                    .ports
                    .segments()
                    .statement_of(&order, &segment_id)
                    .and_then(|s| crate::closing::publishers::transaction_of(&s.statement))
                else {
                    continue;
                };
                let open = !matches!(
                    segment.state,
                    SegmentState::Settled | SegmentState::ReversalComplete
                );
                for end in [&segment.from.node, &segment.to.node] {
                    let name = match end {
                        rutent_contracts::provider_role::NodeRef::Inner(id) => id.as_str(),
                        rutent_contracts::provider_role::NodeRef::Outer(o) => o.network.as_str(),
                    };
                    if self
                        .ports
                        .catalogue()
                        .publishers()
                        .publisher_of_node(name)
                        .is_none()
                    {
                        continue;
                    }
                    let entry = here
                        .entry(name.to_owned())
                        .or_insert_with(|| (segment_id.clone(), BTreeSet::new(), false));
                    entry.1.insert(transaction.clone());
                    entry.2 |= open;
                }
            }
            for (node, (segment, about, open)) in here {
                if open {
                    places.push((
                        order.clone(),
                        node,
                        segment,
                        started.record.bounds.clone(),
                        about,
                    ));
                }
            }
        }
        let actors = self.ports.actors();
        let mut wanted = Vec::new();
        for (order, node, segment, bounds, about) in places {
            let about: Vec<Id> = about.iter().filter_map(|t| id(t)).collect();
            for provider in crate::closing::publishers::serving(self.ports.catalogue(), &node) {
                wanted.push((
                    order.clone(),
                    segment.clone(),
                    node.clone(),
                    provider,
                    bounds.clone(),
                    about.clone(),
                ));
            }
        }
        let mut answers = Vec::new();
        self.ports.with_segments(&mut |segments, parts| {
            for (order, segment, node, provider, bounds, about) in &wanted {
                let read = crate::segments::RecordRead {
                    order,
                    segment,
                    node,
                    provider,
                    about,
                    bounds,
                    operator: &actors.operator,
                    core: &actors.core,
                };
                // Held to its own due time and bound, and not asked once the tick has taken the record
                // (`T-020-67`).
                if let Some(crate::segments::Read::Answered(question, bytes, received)) =
                    segments.read_node_record_on_tick(parts, &read)
                {
                    // What the tick read is the grading's books' too: a segment that waits long is graded with the record
                    // the publisher has by then, whatever the grading's own reads came to.
                    let wanted = crate::segments::RecordWanted {
                        node: node.clone(),
                        provider: provider.clone(),
                        about: about.iter().map(|t| t.as_str().to_owned()).collect(),
                    };
                    let fed = parts.grading.record_read(
                        order,
                        &wanted,
                        Some((&question, bytes.as_slice())),
                        &received,
                    );
                    answers.push((
                        order.clone(),
                        segment.clone(),
                        node.clone(),
                        provider.clone(),
                        question,
                        bytes,
                        fed,
                    ));
                }
            }
        });
        let at = self.ports.clock().now().floor();
        let mut published = Vec::new();
        let mut taken = Vec::new();
        for (order, segment, node, provider, question, bytes, fed) in answers {
            if let Ok(record) = crate::closing::publishers::taken(
                self.ports.catalogue(),
                at,
                &question.statement,
                &bytes,
            ) {
                if fed {
                    let about = wanted
                        .iter()
                        .find(|(o, s, n, p, ..)| {
                            *o == order && *s == segment && *n == node && *p == provider
                        })
                        .map(|(.., about)| about.clone())
                        .unwrap_or_default();
                    taken.push((order.clone(), segment, node.clone(), provider, about));
                }
                published.push(Published {
                    order,
                    node,
                    record,
                });
            }
        }
        self.ports.with_segments(&mut |segments, _| {
            for (order, segment, node, provider, about) in &taken {
                segments.note_record_taken(order, segment, node, provider, about);
            }
        });
        published
    }

    fn unknown_segments(&self) -> Vec<Unknown> {
        let mut unknown = Vec::new();
        for order in orders(&*self.ports) {
            for segment in segments_of(&*self.ports, &order) {
                if let Some(moved) = self.ports.segments().unknown_move(&order, &segment) {
                    unknown.push(Unknown {
                        order: order.clone(),
                        segment,
                        provider: moved.provider.as_str().to_owned(),
                    });
                }
            }
        }
        unknown
    }

    fn ask_status_again(&mut self, unknown: &Unknown) -> StatusTried {
        let placed = self
            .ports
            .intake()
            .started(&unknown.order)
            .and_then(|s| s.placed(&unknown.segment));
        let Some(placed) = placed else {
            return StatusTried {
                unknown: unknown.clone(),
                asked: Err("the order didn't start".to_owned()),
                kept: None,
                status: None,
                settled: None,
                graded: None,
            };
        };
        // The view ends before `settle_on_answer` below takes its own (bloque-app/rutent#699).
        let asked = {
            let history = self.ports.history();
            let mut asked = Err("the reversals weren't lent".to_owned());
            self.ports.with_reversals(&mut |reversals, parts, moving| {
                reversals.follow(&unknown.order, &history);
                asked = match reversals.ask_unknown_status_again(
                    parts,
                    moving,
                    At {
                        order: &unknown.order,
                        part: &placed.part,
                        segment: &unknown.segment,
                    },
                ) {
                    Ok(Some(asked)) => Ok(asked),
                    Ok(None) => Err("no question was put".to_owned()),
                    Err(why) => Err(format!("{why:?}")),
                };
            });
            asked
        };
        self.ports.fed();
        let kept = asked.as_ref().ok().and_then(|a| a.answer.clone());
        // An answer that says the move settled settles it here, where it grades and the part isn't stuck (#634).
        let (settled, graded) = kept
            .as_ref()
            .and_then(|answer| self.settle_on_answer(unknown, answer))
            .unzip();
        StatusTried {
            unknown: unknown.clone(),
            kept,
            status: asked.as_ref().ok().cloned(),
            asked: asked.map(|a| a.effect),
            settled,
            graded,
        }
    }

    fn watch(&mut self) -> Vec<Watched> {
        let mut watched = Vec::new();
        for order in orders(&*self.ports) {
            let Some(found) = self.watch_order(&order) else {
                continue;
            };
            if !matches!(found, Ok(Watch::Running | Watch::AlreadyStuck)) {
                watched.push(Watched { order, found });
            }
        }
        watched
    }

    fn report_kept_answers(&mut self) -> (Vec<Reported>, Vec<Unknown>) {
        let mut reported = Vec::new();
        let mut contradicted = Vec::new();
        for one in self.unknown_segments() {
            self.write_unwritten(&one);
            // Two answers take two statements: a move with fewer is judged only where it is reported.
            let reversals = self.ports.reversals();
            let kept = reversals
                .kept_statement_receipts(&one.order, &one.segment)
                .len()
                + reversals.unread_statements(&one.order, &one.segment).len();
            if kept > 1 && answered_both_ways(&read_kept(self.ports, &one.order, &one.segment)) {
                contradicted.push(one.clone());
            }
            reported.extend(self.report_kept_for(&one));
        }
        self.ports.fed();
        (reported, contradicted)
    }

    fn end_expired(&mut self) -> Vec<Id> {
        let mut ended = Vec::new();
        self.ports.with_arrivals(&mut |arrivals, desk| {
            ended = arrivals.end_expired(desk).unwrap_or_default();
        });
        self.ports.fed();
        ended
    }

    fn unbuilt_pairs(&self) -> Vec<UnbuiltPair> {
        self.ports.segments().unbuilt_pairs().to_vec()
    }

    fn raise_unbuilt_pairs(&mut self) -> usize {
        let mut raised = 0;
        self.ports.with_audit(&mut |segments, comparisons, _| {
            raised = segments.write_unbuilt(comparisons).unwrap_or(0);
        });
        raised
    }

    fn notify(&mut self) -> Result<usize, String> {
        let history = self.ports.history();
        let mut sent = Err("the notices weren't lent".to_owned());
        self.ports.with_notices(&mut |notices, key, transport| {
            sent = notices
                .notify(&history, key, transport)
                .map_err(|why| format!("{why:?}"));
        });
        sent
    }

    fn checkpoints(&mut self) -> Result<usize, String> {
        self.ports.run_checkpoints()
    }

    fn refresh_prices(&mut self) -> Vec<crate::rounds::prices::Refreshed> {
        self.ports.refresh_prices()
    }

    fn recheck_readers(&mut self) -> Vec<crate::closing::readers::Rechecked> {
        self.ports.recheck_readers()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Job, Schedule};
    use crate::snapshot::Reading;
    use rutent_contracts::core_internal::ActorKind;
    use rutent_contracts::core_internal::AppendOnly;
    use rutent_contracts::core_internal::calls::AppendFailure;
    use rutent_contracts::core_internal::{MeasureRecord, PairNotBuilt, ReportPair};
    use rutent_prov::holding::HeldForOrder;

    struct At(u64);

    impl Clock for At {
        fn now(&self) -> Reading {
            Reading::at(self.0)
        }
    }

    /// A run of entries a test's deployment and its comparisons both reach.
    type SharedLog = std::rc::Rc<std::cell::RefCell<AppendOnly<(Receipt, Entry)>>>;

    /// What the log's comparisons were handed.
    #[derive(Default)]
    struct Told {
        readings: Vec<HoldingReading>,
        unread: Vec<(Id, Id, Id, HoldingNotRead, Option<Receipt>)>,
        /// A log each comparison appends one entry to, as the real log does for each check or raise it records.
        into: Option<SharedLog>,
    }

    impl Told {
        fn append(&self) {
            if let Some(log) = &self.into {
                let at = log.borrow().len();
                log.borrow_mut().push((receipt(at), filler(at)));
            }
        }
    }

    /// An entry the log holds, of no meaning to the jobs under test.
    fn filler(n: usize) -> Entry {
        use rutent_contracts::core_internal::{
            Outcome, TimeSource, Token, VerifiedEntry, VerifiedKind, When,
        };
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: Actor {
                party: id("rutent").unwrap(),
                acts: id("rutent").unwrap(),
                role: Role::Core,
                kind: ActorKind::Component,
            },
            what: What::RevokedCall {
                refusal: id(&format!("refusal-{n}")).unwrap(),
                login: id("login-a").unwrap(),
                asked: Token::new("promote").unwrap(),
                revocations: receipt(0),
            },
            when: When {
                at: rutent_contracts::router_api::Timestamp::new("2026-01-01T00:00:00Z").unwrap(),
                source: TimeSource::CoreClock,
            },
            outcome: Outcome::Observed {},
        })
    }

    fn receipt(index: usize) -> Receipt {
        serde_json::from_value(serde_json::json!({
            "log": "log-1", "index": index,
            "entry": { "algorithm": "sha-256", "value": format!("{index:064x}") },
        }))
        .expect("a receipt")
    }

    impl Comparisons for Told {
        fn report_pair(&mut self, _: &ReportPair) -> Result<Receipt, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
        fn holding_reading(&mut self, reading: &HoldingReading) -> Result<Receipt, AppendFailure> {
            self.readings.push(reading.clone());
            self.append();
            Err(AppendFailure::Unavailable)
        }
        fn pair_not_built(
            &mut self,
            _: &Id,
            _: &Id,
            _: &PairNotBuilt,
        ) -> Result<Receipt, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
        fn holding_not_read(
            &mut self,
            account: &Id,
            node: &Id,
            provider: &Id,
            why: &HoldingNotRead,
            last: Option<&Receipt>,
        ) -> Result<Receipt, AppendFailure> {
            self.unread.push((
                account.clone(),
                node.clone(),
                provider.clone(),
                why.clone(),
                last.cloned(),
            ));
            self.append();
            Err(AppendFailure::Unavailable)
        }
    }

    impl Measures for Told {
        fn measure(&mut self, _: &MeasureRecord) -> Result<Receipt, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
    }

    /// A deployment that answers only its ports: its register holds one public account, with the wallet host's record of
    /// what its orders hold there, and one private node's; it lends Core's parts to the log's comparisons alone, and no
    /// other (each other job finds them not lent, so nothing moves on it, and no balance is read, `REQ-AUZ-5`).
    struct Bare {
        exposures: crate::snapshot::Exposures,
        issued: crate::rounds::Issued,
        clock: At,
        intake: Intake,
        arrivals: Arrivals,
        mover: Mover,
        segments: Segments,
        stuck: Stuck,
        reversals: Reversals,
        catalogue: Catalogue,
        told: Told,
        next: u32,
        /// How many identifiers the balance reads have drawn, so no two reads in a tick share a transaction.
        drawn: u32,
        /// The entries the balance reads wrote, kept across reads so each effect has its own receipt.
        entries: Vec<Entry>,
        /// The nodes the register names: the public account's and the private node's, unless left out.
        register: bool,
        /// The public nodes' accounts a reserve owns, as the register names them (F-020 Shape A).
        reserve: Vec<ReserveAccount>,
        /// What each provider's module answers to a balance read, by provider: the balance, or none where it answers
        /// nothing. A deployment with no script lends no segments, so no balance is read (`REQ-AUZ-5`).
        answers: Option<BTreeMap<String, Option<String>>>,
        /// The segments (order, segment) the grading lent was told are past their time.
        overdue: Vec<(String, String)>,
        /// The balance reads the platform was asked: the provider asked, and the node the question names.
        asked: std::rc::Rc<std::cell::RefCell<Vec<(String, String)>>>,
        /// The log `history()` is a frozen view of, where a test wants the deployment to hold one.
        log: Option<SharedLog>,
    }

    impl Ports for Bare {
        fn clock(&self) -> &dyn Clock {
            &self.clock
        }
        fn actors(&self) -> Actors {
            let actor = |party: &str| Actor {
                party: id(party).unwrap(),
                acts: id(party).unwrap(),
                role: Role::Core,
                kind: ActorKind::Component,
            };
            Actors {
                core: actor("rutent"),
                operator: actor("operator"),
            }
        }
        fn history(&self) -> Frozen<(Receipt, Entry)> {
            match &self.log {
                Some(log) => log.borrow_mut().frozen(),
                None => Frozen::from(Vec::new()),
            }
        }
        fn kept(&mut self, _: &Digest) -> Option<Vec<u8>> {
            None
        }
        fn in_force(&mut self, _: &Id, _: &Id) -> Option<Authorisation> {
            None
        }
        fn intake(&self) -> &Intake {
            &self.intake
        }
        fn arrivals(&self) -> &Arrivals {
            &self.arrivals
        }
        fn mover(&self) -> &Mover {
            &self.mover
        }
        fn with_intake(&mut self, _: &mut dyn FnMut(&mut Intake)) {}
        fn with_authorisations(
            &mut self,
            _: &mut dyn FnMut(&mut dyn Authorisations, &mut dyn crate::arrival::FiledOrders),
        ) {
        }
        fn with_linked(&mut self, _: &mut dyn FnMut(&mut crate::stuck::Linked)) {}
        fn with_recalculations(&mut self, _: &mut RecalculationsLent<'_>) {}
        fn with_hand_on(&mut self, _: &mut dyn FnMut(&mut HandOn, &mut HandParts<'_>)) {}
        fn with_mover(&mut self, _: &mut MoverLent<'_>) {}
        fn segments(&self) -> &Segments {
            &self.segments
        }
        fn stuck(&self) -> &Stuck {
            &self.stuck
        }
        fn reversals(&self) -> &Reversals {
            &self.reversals
        }
        fn catalogue(&self) -> &Catalogue {
            &self.catalogue
        }
        fn fresh(&mut self) -> Id {
            self.next += 1;
            id(&format!("fresh-{}", self.next)).unwrap()
        }
        fn bounds(&self) -> PolicyBounds {
            serde_json::from_str(include_str!(
                "../../../../contracts/router-api/fixtures/valid/policy-bounds-without-splitting.json"
            ))
            .expect("bounds")
        }
        fn late_answers(&mut self, _: &BTreeSet<String>) -> Vec<(String, Vec<u8>)> {
            Vec::new()
        }
        fn late_kept(&mut self, _: &str) {}
        fn public_accounts(&self) -> Vec<PublicAccount> {
            if !self.register {
                return Vec::new();
            }
            vec![PublicAccount {
                node: "bank-ledger".to_owned(),
                provider: "operator-wallet".to_owned(),
                asset: "USDC".to_owned(),
                decimals: 2,
                attribution: vec![
                    HeldForOrder {
                        order: "ord-1".to_owned(),
                        amount: 1500,
                    },
                    HeldForOrder {
                        order: "ord-2".to_owned(),
                        amount: 0,
                    },
                ],
            }]
        }
        fn reserve_accounts(&self) -> Vec<ReserveAccount> {
            self.reserve.clone()
        }
        fn publisher_accounts(&self) -> Vec<PublisherAccount> {
            if !self.register {
                return Vec::new();
            }
            vec![PublisherAccount {
                node: "rail".to_owned(),
                publisher: "rail-publisher".to_owned(),
                module: "rail-account".to_owned(),
                asset: "USDC".to_owned(),
                decimals: 2,
            }]
        }
        fn run_checkpoints(&mut self) -> Result<usize, String> {
            Err("the checkpointer can't be reached".to_owned())
        }
        fn fed(&mut self) {}
        fn with_segments(&mut self, with: &mut dyn FnMut(&mut Segments, &mut SegmentParts<'_>)) {
            let Some(answers) = self.answers.clone() else {
                return;
            };
            let (mut log, mut store, mut policy) = (
                TakesAll(std::mem::take(&mut self.entries)),
                NoStore,
                PermitsAll(0),
            );
            let mut key = TestKey(ed25519_dalek::SigningKey::from_bytes(&[7; 32]));
            let mut fresh = Drawn(self.drawn);
            let mut platform = Scripted {
                answers,
                asked: std::rc::Rc::clone(&self.asked),
            };
            let mut grading = Recording(&mut self.overdue);
            let mut parts = SegmentParts {
                clock: &self.clock,
                catalogue: &self.catalogue,
                log: &mut log,
                evidence: &mut store,
                decisions: &mut policy,
                modules: &mut platform,
                uses: &mut crate::segments::NoProxy,
                grading: &mut grading,
                operator_key: &mut key,
                fresh: &mut fresh,
                issued: &self.issued,
                exposures: &mut self.exposures,
                channel: &mut Refuses,
            };
            with(&mut self.segments, &mut parts);
            self.drawn = fresh.0;
            self.entries = std::mem::take(&mut log.0);
        }
        fn with_reversals(
            &mut self,
            _: &mut dyn FnMut(&mut Reversals, &mut ReversalParts<'_>, &mut Moving<'_>),
        ) {
        }
        fn with_reversal_desk(&mut self, _: &mut ReversalsLent<'_>) {}
        fn with_stuck(&mut self, with: &mut StuckLent<'_>) {
            // The stuck orders and what they reach, over a log, a policy and a channel that take nothing.
            let (mut refuses, mut takes) = (Refuses, TakesAll(Vec::new()));
            let (mut policy, mut channel) = (Refuses, Refuses);
            // The log takes the declarations where the deployment lends its segments.
            let log: &mut dyn rutent_contracts::core_internal::calls::Log =
                if self.answers.is_some() {
                    &mut takes
                } else {
                    &mut refuses
                };
            let mut fresh = Drawn(0);
            let mut parts = StuckParts {
                clock: &self.clock,
                log,
                fresh: &mut fresh,
                issued: &self.issued,
                segments: &mut self.segments,
                exposures: &mut self.exposures,
            };
            with(&mut self.stuck, &mut parts, &mut policy, &mut channel);
        }
        fn with_landings(&mut self, _: &mut dyn FnMut(&mut Segments, &mut dyn Landings)) {}
        fn with_audit(
            &mut self,
            with: &mut dyn FnMut(&mut Segments, &mut dyn Comparisons, &mut dyn Measures),
        ) {
            let mut told = std::mem::take(&mut self.told);
            let mut measures = Told::default();
            with(&mut self.segments, &mut told, &mut measures);
            self.told = told;
        }
        fn with_prices(&mut self, _: &mut dyn FnMut(PriceDesk<'_>, &Segments)) {}
        fn with_arrivals(&mut self, _: &mut dyn FnMut(&mut Arrivals, &mut Desk<'_, '_>)) {}
        fn with_notices(
            &mut self,
            _: &mut dyn FnMut(&mut Notices, &mut dyn NoticeKey, &mut dyn Transport),
        ) {
        }
    }

    /// The provider's word, keeping what it is told is past its time.
    struct Recording<'a>(&'a mut Vec<(String, String)>);

    impl crate::segments::Grading for Recording<'_> {
        fn grade(&mut self, settled: &crate::segments::ToGrade<'_>) -> crate::segments::Graded {
            crate::segments::Grading::grade(&mut crate::segments::ProvidersWord, settled)
        }

        fn overdue(&mut self, order: &Id, segment: &Id) {
            self.0
                .push((order.as_str().to_owned(), segment.as_str().to_owned()));
        }
    }

    /// A log, a policy and an operator's channel that take nothing.
    struct Refuses;

    impl rutent_contracts::core_internal::calls::Log for Refuses {
        fn append(
            &mut self,
            _: &rutent_contracts::core_internal::calls::GeneralEntry,
        ) -> Result<Receipt, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
    }

    impl StuckOrders for Refuses {
        fn decide_stuck(
            &mut self,
            _: &rutent_contracts::core_internal::StuckDecide,
        ) -> Result<rutent_contracts::core_internal::Decision, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
        fn move_stuck(
            &mut self,
            _: &rutent_contracts::core_internal::StuckMove,
        ) -> Result<rutent_contracts::core_internal::Decision, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
        fn report_outcome(
            &mut self,
            _: &rutent_contracts::core_internal::OutcomeReport,
        ) -> Result<rutent_contracts::core_internal::Decision, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
        fn confirm_outcome(
            &mut self,
            _: &rutent_contracts::core_internal::OutcomeConfirmation,
        ) -> Result<rutent_contracts::core_internal::Decision, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
    }

    impl Operator for Refuses {
        fn raise(
            &mut self,
            _: &rutent_contracts::core_internal::Raise,
        ) -> rutent_contracts::core_internal::calls::Delivery {
            rutent_contracts::core_internal::calls::Delivery::Undelivered
        }
    }

    /// A log that takes every entry.
    struct TakesAll(Vec<Entry>);

    impl rutent_contracts::core_internal::calls::Log for TakesAll {
        fn append(
            &mut self,
            entry: &rutent_contracts::core_internal::calls::GeneralEntry,
        ) -> Result<Receipt, AppendFailure> {
            self.0.push(entry.entry().clone());
            Ok(serde_json::from_value(serde_json::json!({
                "log": "log-1", "index": self.0.len() - 1,
                "entry": { "algorithm": "sha-256", "value": rutent_prov::module::wire::sha256(
                    &rutent_contracts::provider_role::to_canonical(entry.entry())
                        .expect("canonical bytes"),
                ) },
            }))
            .expect("a receipt"))
        }
    }

    /// An evidence store that keeps nothing.
    struct NoStore;

    impl rutent_contracts::core_internal::calls::Evidence for NoStore {
        fn keep(
            &mut self,
            _: &[u8],
        ) -> Result<rutent_contracts::core_internal::calls::Kept, AppendFailure> {
            Err(AppendFailure::Unavailable)
        }
        fn fetch(
            &mut self,
            _: &rutent_contracts::core_internal::ReadCheck,
        ) -> Result<rutent_contracts::core_internal::calls::Fetched, AppendFailure> {
            Ok(rutent_contracts::core_internal::calls::Fetched::Erased)
        }
    }

    /// A policy that permits every request.
    struct PermitsAll(usize);

    impl rutent_contracts::core_internal::calls::Decisions for PermitsAll {
        fn decide(
            &mut self,
            request: &rutent_contracts::core_internal::DecisionRequest,
        ) -> Result<rutent_contracts::core_internal::Decision, AppendFailure> {
            self.0 += 1;
            Ok(rutent_contracts::core_internal::Decision {
                request: request.request.clone(),
                decision: id(&format!("dec-{}", self.0)).unwrap(),
                outcome: rutent_contracts::core_internal::Answer::Permit {},
                receipt: serde_json::from_value(serde_json::json!({
                    "log": "log-1", "index": 10_000 + self.0,
                    "entry": { "algorithm": "sha-256", "value": format!("{:064x}", 10_000 + self.0) },
                }))
                .expect("a receipt"),
            })
        }
    }

    struct TestKey(ed25519_dalek::SigningKey);

    impl crate::rounds::OperatorKey for TestKey {
        fn key(&self) -> rutent_contracts::provider_role::PublicKey {
            rutent_contracts::provider_role::PublicKey::new("A".repeat(43)).expect("a key")
        }
        fn sign(&mut self, input: &[u8]) -> Option<[u8; 64]> {
            use ed25519_dalek::Signer;
            Some(self.0.sign(input).to_bytes())
        }
    }

    /// The module platform: it answers a balance read from its script, naming the transaction it was asked under, and
    /// records whom it was asked.
    struct Scripted {
        answers: BTreeMap<String, Option<String>>,
        asked: std::rc::Rc<std::cell::RefCell<Vec<(String, String)>>>,
    }

    impl crate::segments::Modules for Scripted {
        fn begin_segment(
            &mut self,
            _: &Id,
            _: &rutent_contracts::module_interface::Identifier,
        ) -> Result<String, rutent_contracts::module_interface::PlatformRefusal> {
            Err(rutent_contracts::module_interface::PlatformRefusal::NotHandled)
        }
        fn name_calls(
            &mut self,
            _: &rutent_contracts::module_interface::Identifier,
            _: &DecisionRecord,
            _: (usize, usize),
            _: &rutent_contracts::module_interface::Identifier,
        ) -> Result<usize, rutent_prov::proxy::RouteNotNamed> {
            Ok(0)
        }
        fn carry_out(
            &mut self,
            _: &rutent_contracts::core_internal::Effect,
            _: &Id,
            _: &Statement<rutent_contracts::provider_role::Operation>,
        ) -> crate::segments::Answered {
            crate::segments::Answered::Refused(
                rutent_contracts::module_interface::PlatformRefusal::NotHandled,
            )
        }
        fn ask_for_balance(
            &mut self,
            _: &rutent_contracts::core_internal::Effect,
            provider: &Id,
            question: &Statement<rutent_contracts::provider_role::Operation>,
        ) -> crate::segments::Answered {
            let asked = serde_json::to_value(&question.statement).unwrap();
            self.asked.borrow_mut().push((
                provider.as_str().to_owned(),
                asked["node"].as_str().unwrap_or_default().to_owned(),
            ));
            match self.answers.get(provider.as_str()) {
                Some(Some(balance)) => {
                    let mut body: serde_json::Value = serde_json::from_str(include_str!(
                        "../../../../contracts/provider-role/fixtures/valid/result-holding-balance-answered.json"
                    ))
                    .expect("the result fixture");
                    body["maker"] = provider.as_str().into();
                    body["statement"]["transaction"] = asked["transaction"].clone();
                    body["statement"]["outcome"]["balance"] = balance.as_str().into();
                    crate::segments::Answered::Bytes(serde_json::to_vec(&body).unwrap())
                }
                _ => crate::segments::Answered::Refused(
                    rutent_contracts::module_interface::PlatformRefusal::Unavailable,
                ),
            }
        }
        fn take_events(&mut self) -> rutent_prov::module::types::Events {
            rutent_prov::module::types::Events::default()
        }
        fn end_segment(
            &mut self,
            _: &rutent_contracts::module_interface::Identifier,
        ) -> Option<rutent_prov::module::lifecycle::SegmentRecord> {
            None
        }
        fn end_calls(&mut self, _: &rutent_contracts::module_interface::Identifier) {}
        fn staged(&self, _: &Id) -> Option<String> {
            None
        }
        fn promote(
            &mut self,
            _: &rutent_contracts::core_internal::Effect,
            _: &Id,
            _: &Id,
            _: rutent_prov::catalogue::Instant,
        ) -> Result<String, rutent_prov::module::lifecycle::LifecycleRefusal> {
            Err(rutent_prov::module::lifecycle::LifecycleRefusal::NotStaged)
        }
    }

    /// Fresh identifiers, counted.
    struct Drawn(u32);

    impl crate::rounds::Fresh for Drawn {
        fn id(&mut self) -> Id {
            self.0 += 1;
            id(&format!("drawn-{}", self.0)).unwrap()
        }
    }

    fn bare() -> Bare {
        Bare {
            exposures: crate::snapshot::Exposures::new(),
            issued: crate::rounds::Issued::default(),
            clock: At(1_764_000_000),
            intake: Intake::new(),
            arrivals: Arrivals::default(),
            mover: Mover::default(),
            segments: Segments::new(),
            stuck: Stuck::new(),
            reversals: Reversals::new(),
            catalogue: Catalogue::new(),
            told: Told::default(),
            next: 0,
            drawn: 0,
            entries: Vec::new(),
            register: true,
            reserve: Vec::new(),
            answers: None,
            overdue: Vec::new(),
            asked: std::rc::Rc::default(),
            log: None,
        }
    }

    /// `check_holdings` takes the history one view at a time, and holds none across the entries it appends: over
    /// enough accounts that a view held across them would be cloned when the log's store fills, the log is cloned never
    /// and no view is taken while another lives (`#699`, part 2). Every account here is one the deployment can't read,
    /// so each one asks for the history to see whether it was raised already, then writes one entry.
    // verifies: REQ-AUD-15
    #[test]
    fn check_holdings_over_many_accounts_clones_no_log_and_nests_no_view() {
        use rutent_contracts::core_internal::{cloned_to_grow, frozen_while_viewed};
        // A run of 400 in a store of 1,024: 624 free, which `frozen()` leaves alone (it makes room only below
        // `len / 10 + 512`, here 552), so a view held across more than 624 pushes is cloned when the store fills.
        const BEFORE: usize = 400;
        const ACCOUNTS: usize = 700;
        let log = std::rc::Rc::new(std::cell::RefCell::new(AppendOnly::default()));
        for n in 0..BEFORE {
            log.borrow_mut().push((receipt(n), filler(n)));
        }
        let mut deployment = bare();
        deployment.register = false;
        deployment.log = Some(std::rc::Rc::clone(&log));
        deployment.told.into = Some(std::rc::Rc::clone(&log));
        deployment.reserve = (0..ACCOUNTS)
            .map(|n| ReserveAccount {
                node: format!("node-{n}"),
                owner: "reserve-q".into(),
                asset: "USDC".into(),
                decimals: 6,
            })
            .collect();
        let (nested, cloned) = (frozen_while_viewed(), cloned_to_grow());
        let checked = Jobs::new(&mut deployment).check_holdings(None);
        assert_eq!(checked.len(), ACCOUNTS);
        assert_eq!(
            log.borrow().len(),
            BEFORE + ACCOUNTS,
            "each unread account wrote one entry"
        );
        assert_eq!(
            frozen_while_viewed() - nested,
            0,
            "check_holdings asked for the history while it held a view of it"
        );
        assert_eq!(
            cloned_to_grow() - cloned,
            0,
            "check_holdings held a view across its appends, so a push cloned the log"
        );
    }

    /// What the mover names as a hand-on it refused for its ends reaches the tick's round, through the run's own read of
    /// the mover (`run_orders`): the host's journal writes it from there, and the mover is emptied of it.
    // verifies: REQ-ORD-43, INV-10
    #[test]
    fn a_hand_on_the_mover_refused_for_its_ends_reaches_the_ticks_round() {
        use crate::hand_on::EndsDiffer;
        let mut deployment = bare();
        let (order, part, linked) = (
            id("ord-1").unwrap(),
            id("p1").unwrap(),
            id("ord-2").unwrap(),
        );
        deployment
            .mover
            .refuse_hand_on(&order, &part, &linked, EndsDiffer::Parts);
        let mut schedule = Schedule::new();
        let round = schedule.tick(1_764_000_000, &mut Jobs::new(&mut deployment));
        assert_eq!(
            round.runs.hand_on_refused,
            [crate::stuck::HandOnRefusal {
                order,
                part,
                linked,
                reason: EndsDiffer::Parts,
            }]
        );
        assert!(
            deployment.mover.take_refusals().is_empty(),
            "the round took it"
        );
    }

    /// A late answer is presented by the provider its segment was handed to, never by the maker its envelope claims
    /// (`T-020-68`, the check of `T-020-60`; the review of #359): `handed_over_by` takes the provider Core follows for the
    /// segment, and the late-answers job reads no maker from the answer's bytes. An answer naming another provider in
    /// its envelope is still presented as the segment's provider, which `relayed_by` then records as relaying it.
    // verifies: REQ-AUD-2
    #[test]
    fn late_answer_is_presented_by_its_segments_provider_not_the_maker_it_claims() {
        let catalogue = Catalogue::new();
        let presented = handed_over_by(&catalogue, &id("fx-desk").unwrap());
        assert_eq!(presented.acts.as_str(), "fx-desk");
        assert_eq!(presented.role, Role::Provider);
        let claimed = handed_over_by(&catalogue, &id("other-provider").unwrap());
        assert_eq!(
            crate::relay::relayed_by(&claimed, &presented),
            Some(presented.clone()),
            "an answer claiming another maker is recorded as relayed by the segment's provider"
        );
        // The job's own body: it presents through the segment's provider and reads no maker out of the bytes.
        let source = include_str!("jobs.rs");
        let body = &source[source
            .find("fn late_answers(&mut self, due")
            .expect("the job")..];
        let body = &body[..body.find("\n    fn ").unwrap_or(body.len())];
        assert!(body.contains("handed_over_by(parts.catalogue, provider)"));
        assert!(
            !body.contains("[\"maker\"]"),
            "no maker is read from the bytes"
        );
    }

    /// A part Core declares stuck because it can't name the route it runs on now is past its time as much as one the
    /// watch times out: the grading is told of each of the order's segments, so what it holds for that is raised.
    // verifies: REQ-ORD-28, REQ-ORD-29
    #[test]
    fn a_part_stuck_on_a_route_core_cannot_name_tells_the_grading_its_segments_are_past_their_time()
    {
        use rutent_contracts::state_machine::RecordedInput;

        let chosen: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/state-machine/fixtures/valid/recorded-input-route-chosen-three-parts.json"
        ))
        .expect("a route of three parts");
        let then = |record: &str, observed: serde_json::Value| {
            let mut input = chosen.clone();
            input["record_id"] = record.into();
            input["subject"] =
                serde_json::json!({ "order": "ord-1", "part": "p1", "segment": "p1-s1" });
            input["observed"] = observed;
            serde_json::from_value::<RecordedInput>(input).expect("an input")
        };
        let inputs = [
            serde_json::from_value(chosen.clone()).expect("the route chosen"),
            then("rec-bound", serde_json::json!({ "kind": "provider_bound" })),
            then(
                "rec-settled",
                serde_json::json!({ "kind": "segment_settled", "evidence": "ev-1" }),
            ),
        ];
        let rutent_contracts::state_machine::Observed::RouteChosen { parts, .. } =
            &inputs[0].observed
        else {
            panic!("the route chosen");
        };
        let order = id("ord-1").unwrap();
        let signed: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/router-api/fixtures/valid/decision-record-split-of-one-part.json"
        ))
        .expect("a signed record");
        let started = Started {
            record: serde_json::from_value(signed["statement"].clone()).expect("a record"),
            plan: parts.clone(),
            authorisation: id("auth-1").unwrap(),
            origin: id("reserve-bank-co").unwrap(),
            route: serde_json::from_value(serde_json::json!({
                "destination": { "reserve": "reserve-wallet", "node": { "network": "polygon" }, "account": "0xabc" },
                "to_asset": { "id": "USDC", "decimals": 6 },
                "delivers": "100",
            }))
            .expect("the route's end"),
            session: None,
            inputs: BTreeMap::new(),
            floor: None,
        };

        let mut deployment = bare();
        deployment.answers = Some(BTreeMap::new());
        assert!(
            deployment
                .segments
                .follow_recorded(&deployment.clock, &inputs)
        );
        deployment.intake.hold_started(&order, started);
        // Recalculated under a record the deployment doesn't hold.
        deployment.segments.plant_recalculated(
            &order,
            &id("p1").unwrap(),
            &id("dr-not-held").unwrap(),
        );
        let watched = Jobs::new(&mut deployment).watch();
        assert!(
            matches!(&watched[0].found, Err(why) if why.contains("declared stuck on")),
            "{watched:?}"
        );
        assert!(
            deployment
                .overdue
                .contains(&("ord-1".to_owned(), "p1-s2".to_owned())),
            "{:?}",
            deployment.overdue
        );
    }

    /// The operator's decide step names any part of a split order (`T-020-61`, the review's M4): over a deployment that
    /// lends a split order of three parts, its second part stuck, Core's entry point takes the part Core holds stuck,
    /// never the first, and goes on to that part's own checks. The deployment's log takes nothing, so the decision stops
    /// at the first of them that needs the log's records, the part's two ends; an order whose parts none is stuck is
    /// not stuck at all.
    // verifies: REQ-AUZ-4, AC-6
    #[test]
    fn stuck_command_decides_the_stuck_part_of_a_split_order() {
        use crate::stuck::{ResolveError, decide_stuck};
        use rutent_contracts::core_internal::Resolution;
        use rutent_contracts::state_machine::RecordedInput;

        let chosen: RecordedInput = serde_json::from_str(include_str!(
            "../../../../contracts/state-machine/fixtures/valid/recorded-input-route-chosen-three-parts.json"
        ))
        .expect("a route of three parts");
        let mut stuck_at: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/state-machine/fixtures/valid/recorded-input-stuck-declared-over-time.json"
        ))
        .expect("a stuck declaration");
        stuck_at["subject"]["part"] = "p2".into();
        let stuck_at: RecordedInput = serde_json::from_value(stuck_at).expect("of the second part");
        let rutent_contracts::state_machine::Observed::RouteChosen { parts, .. } = &chosen.observed
        else {
            panic!("the route chosen");
        };
        let order = id("ord-1").unwrap();
        let signed: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/router-api/fixtures/valid/decision-record-split-of-one-part.json"
        ))
        .expect("a signed record");
        let record: rutent_contracts::router_api::DecisionRecord =
            serde_json::from_value(signed["statement"].clone()).expect("a record");
        let started = |plan| {
            Started {
            record: record.clone(),
            plan,
            authorisation: id("auth-1").unwrap(),
            origin: id("reserve-bank-co").unwrap(),
            route: serde_json::from_value(serde_json::json!({
                "destination": { "reserve": "reserve-wallet", "node": { "network": "polygon" }, "account": "0xabc" },
                "to_asset": { "id": "USDC", "decimals": 6 },
                "delivers": "100",
            }))
            .expect("the route's end"),
            session: None,
            inputs: BTreeMap::new(),
            floor: None,
        }
        };

        let mut deployment = bare();
        assert!(
            deployment
                .segments
                .follow_recorded(&deployment.clock, &[chosen.clone(), stuck_at])
        );
        deployment
            .intake
            .hold_started(&order, started(parts.clone()));
        deployment
            .stuck
            .plant_stuck(&order, &id("p2").unwrap(), Reading::at(1_763_000_000));
        let decider = Bare::actors(&deployment).operator;
        let resolution: Resolution = serde_json::from_value(serde_json::json!({
            "kind": "hand_on", "by": "reserve-wallet", "linked_order": "linked-1",
            "asset": { "id": "USDC", "decimals": 6 }, "amount": "100",
        }))
        .unwrap_or_else(|e| panic!("a resolution: {e}"));
        let decided = decide_stuck(&mut deployment, &order, &decider, &resolution, &[]);
        assert_eq!(
            decided.err(),
            Some(ResolveError::NoEnds),
            "the second part, stuck, is decided: it goes past its selection to its own ends"
        );

        // Neither of the other parts is stuck: an order with only those is not stuck.
        let mut deployment = bare();
        assert!(
            deployment
                .segments
                .follow_recorded(&deployment.clock, std::slice::from_ref(&chosen))
        );
        deployment
            .intake
            .hold_started(&order, started(parts.clone()));
        assert_eq!(
            decide_stuck(&mut deployment, &order, &decider, &resolution, &[]).err(),
            Some(ResolveError::NotStuck)
        );
    }

    /// Every job's body is Core's: over a deployment that answers only its ports, the tick runs every job, and what
    /// each job makes of the answers is Core's rule, not the deployment's: each account of the register is read by Core's
    /// own decided read, which the deployment here can't lend (no balance is asked of any module), so each is raised as
    /// not read, once, citing nothing, and never read as zero; and a job whose parts or port the deployment can't lend or
    /// answer moves nothing and says so (`REQ-AUZ-5`: an input taken away is no permit).
    // verifies: REQ-AUZ-5
    #[test]
    fn every_job_of_the_schedule_is_cores_and_the_deployment_answers_only_its_ports() {
        let mut deployment = bare();
        let mut schedule = Schedule::new();
        let round = schedule.tick(1_764_000_000, &mut Jobs::new(&mut deployment));
        assert_eq!(round.ran, Job::ALL, "every job, in its order");

        // The holding check: the register's two accounts, neither read, each raised, citing nothing: it was never
        // checked. No reading is built from a balance Core wasn't given.
        assert!(
            deployment.told.readings.is_empty(),
            "no balance, no reading"
        );
        let mut unread = deployment.told.unread.clone();
        unread.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        assert_eq!(
            unread,
            [
                (
                    id("holding-bank-ledger").unwrap(),
                    id("bank-ledger").unwrap(),
                    id("operator-wallet").unwrap(),
                    HoldingNotRead::NotAnswered {},
                    None,
                ),
                (
                    id("holding-rail").unwrap(),
                    id("rail").unwrap(),
                    id("rail-account").unwrap(),
                    HoldingNotRead::NotAnswered {},
                    None,
                ),
            ],
            "the accounts nobody answered for are raised, citing nothing: they were never checked"
        );
        for node in ["bank-ledger", "rail"] {
            let one = round.holding_of(node).expect("the account is in the round");
            assert!(one.reading.is_err() && one.check.is_err() && one.not_read.is_some());
            assert!(one.against_wallet.is_none());
        }

        // What the deployment can't lend or answer moves nothing, and the round says so.
        assert_eq!(round.landed, 0);
        assert!(round.closed.is_empty() && round.ended.is_empty() && round.reported.is_empty());
        assert!(matches!(&round.notified, Some(Err(why)) if why.contains("lent")));
        assert!(matches!(&round.checkpoints, Some(Err(_))));
        assert_eq!(
            round.pairs,
            Some(Ok(0)),
            "the comparisons were lent: nothing waits"
        );
    }

    /// E-B3: the holding check's job over a public node a reserve owns, through the real read and the real job. The
    /// balance is asked of the owner's module under the owner's id, at the account's node; the reading handed to the
    /// log's comparison carries the balance as the owner answered, under its own word, for Core's own resting values; a
    /// reserve node is never raised as not registered. An account whose owner answers nothing is raised as not read,
    /// once, with no reading and so no zero recorded; the register keeps the entry; and an answer that isn't an amount
    /// is raised as not read for that.
    // verifies: REQ-AUD-15, REQ-CAT-23
    #[test]
    fn the_holding_check_reads_a_reserve_owned_account_of_its_owner_and_raises_one_not_read() {
        let account = ReserveAccount {
            node: "polygon".into(),
            owner: "reserve-q".into(),
            asset: "USDC".into(),
            decimals: 6,
        };
        let run = |answer: Option<&str>| {
            let mut deployment = bare();
            deployment.register = false;
            deployment.reserve = vec![account.clone()];
            deployment.answers = Some(BTreeMap::from([(
                "reserve-q".to_owned(),
                answer.map(str::to_owned),
            )]));
            let mut schedule = Schedule::new();
            let round = schedule.tick(1_764_000_000, &mut Jobs::new(&mut deployment));
            assert!(
                round.holding_of("polygon").is_some(),
                "the reserve's account is in the round"
            );
            (deployment, round)
        };
        // Answered: the owner's module is asked at the node, and the balance as answered is what the log compares.
        let (deployment, round) = run(Some("900"));
        assert_eq!(
            *deployment.asked.borrow(),
            [("reserve-q".to_owned(), "polygon".to_owned())],
            "asked of the owner, under its id"
        );
        assert_eq!(
            deployment.told.readings.len(),
            1,
            "{:?}",
            deployment.told.unread
        );
        let reading = &deployment.told.readings[0];
        assert_eq!(reading.balance.as_str(), "900", "the balance as read");
        assert_eq!(reading.word, Word::Reserve);
        assert_eq!(reading.provider.as_str(), "reserve-q");
        assert!(
            deployment.told.unread.is_empty(),
            "a reserve node isn't raised as not registered, nor as not read: {:?}",
            deployment.told.unread
        );
        assert!(round.holding_of("polygon").unwrap().not_read.is_none());
        // Nothing answered: not read, raised once, no reading, no zero; the register still names the account.
        let (deployment, round) = run(None);
        assert!(deployment.told.readings.is_empty(), "no zero is recorded");
        assert_eq!(deployment.told.unread.len(), 1);
        assert_eq!(deployment.told.unread[0].2.as_str(), "reserve-q");
        assert_eq!(
            deployment.told.unread[0].3,
            HoldingNotRead::NotAnswered {},
            "raised as not read, not as not registered"
        );
        assert!(round.holding_of("polygon").unwrap().not_read.is_some());
        assert_eq!(
            deployment.reserve_accounts(),
            std::slice::from_ref(&account)
        );
        // An answer that isn't an amount.
        let (deployment, _) = run(Some("lots"));
        assert!(deployment.told.readings.is_empty());
        assert_eq!(deployment.told.unread.len(), 1);
    }

    /// The reserve's word (N3, owed to A4): through the real job, the only reading carried under `Word::Reserve` is the
    /// one of an account the deployment's reserve register names, read of its owner. An operator's public account is
    /// read under `Checked` and a private node's under `Publisher`, whatever the balance each answers, so `Over` is
    /// suppressed for a reserve's own account alone. (Core is the only writer of a reading; a cross-check at the
    /// comparison itself would need product code and is listed in the PR.)
    // verifies: REQ-AUD-15, REQ-CAT-23
    #[test]
    fn only_a_reserves_own_account_is_read_under_the_reserves_word() {
        let mut deployment = bare();
        deployment.reserve = vec![ReserveAccount {
            node: "polygon".into(),
            owner: "reserve-q".into(),
            asset: "USDC".into(),
            decimals: 6,
        }];
        deployment.answers = Some(BTreeMap::from([
            ("reserve-q".to_owned(), Some("900".to_owned())),
            ("operator-wallet".to_owned(), Some("1500".to_owned())),
            ("rail-account".to_owned(), Some("10".to_owned())),
        ]));
        let mut schedule = Schedule::new();
        let _ = schedule.tick(1_764_000_000, &mut Jobs::new(&mut deployment));
        let words: BTreeMap<String, Word> = deployment
            .told
            .readings
            .iter()
            .map(|reading| (reading.provider.as_str().to_owned(), reading.word))
            .collect();
        assert_eq!(
            words.get("reserve-q"),
            Some(&Word::Reserve),
            "{words:?}, asked {:?}, unread {:?}",
            deployment.asked.borrow(),
            deployment.told.unread
        );
        assert_eq!(
            words.get("operator-wallet"),
            Some(&Word::Checked),
            "{words:?}"
        );
        assert_eq!(
            words.get("rail-account"),
            Some(&Word::Publisher),
            "{words:?}"
        );
        assert_eq!(
            words.values().filter(|w| **w == Word::Reserve).count(),
            1,
            "{words:?}"
        );
    }

    /// A clock that gives no time to stamp a reading with doesn't skip the accounts: each is raised as not read, and
    /// nothing is asked of any module (`INV-1`, `REQ-AUD-15`, `T-020-63`; the review of `T-020-48`'s first build).
    // verifies: INV-1
    #[test]
    fn account_the_clock_cannot_time_is_raised_as_not_read() {
        let mut deployment = bare();
        // Past the year 9999: a time no timestamp states.
        deployment.clock = At(u64::MAX / 2);
        let mut schedule = Schedule::new();
        let round = schedule.tick(1_764_000_000, &mut Jobs::new(&mut deployment));
        assert_eq!(round.holding.len(), 2, "both accounts: {:?}", round.holding);
        for one in &round.holding {
            assert!(one.reading.is_err() && one.check.is_err(), "{one:?}");
            assert!(one.not_read.is_some(), "raised, not skipped: {one:?}");
        }
        let mut unread: Vec<_> = deployment
            .told
            .unread
            .iter()
            .map(|(account, _, _, why, _)| (account.as_str().to_owned(), why.clone()))
            .collect();
        unread.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            unread,
            [
                (
                    "holding-bank-ledger".to_owned(),
                    HoldingNotRead::NotTimed {}
                ),
                ("holding-rail".to_owned(), HoldingNotRead::NotTimed {}),
            ]
        );
    }

    /// A node the catalogue lists a holding account at that the deployment's register doesn't name is raised as not
    /// read whether or not Core's own segments rest value there: the register is the definition of what is checked, and
    /// what it leaves out is said, not skipped. Nothing of its module is asked (`REQ-AUD-15`, `T-020-63`, `T-020-67`: the
    /// first build raised it only where value rested).
    // verifies: REQ-AUD-15
    #[test]
    fn holder_with_nothing_of_cores_resting_in_it_is_raised_though_the_register_does_not_name_it() {
        let mut deployment = bare();
        deployment.register = false;
        deployment
            .catalogue
            .publish_operator_module("operator-wallet")
            .expect("the operator publishes the wallet");
        deployment
            .catalogue
            .add_public_node("bank-ledger")
            .expect("a public node");
        deployment
            .catalogue
            .register_public_holding("bank-ledger", "operator-wallet", "bank-ledger-holding")
            .expect("its holding account");
        let mut schedule = Schedule::new();
        let round = schedule.tick(1_764_000_000, &mut Jobs::new(&mut deployment));
        assert_eq!(round.holding.len(), 1, "{:?}", round.holding);
        assert_eq!(round.holding[0].node, "bank-ledger");
        assert!(round.holding[0].reading.is_err(), "{:?}", round.holding);
        assert_eq!(deployment.told.unread.len(), 1);
    }

    /// Policy's session register, holding every session open for `party` until far ahead: so the only thing a call
    /// over [`Bare`] can be refused for is what the test asks.
    struct OpenFor;

    impl crate::intake::SessionRegister for OpenFor {
        fn held(&mut self, _: &Id) -> Option<crate::intake::HeldSession> {
            Some(crate::intake::HeldSession {
                holder: id("customer-party").unwrap(),
                expires_at: rutent_contracts::router_api::Timestamp::new("2999-01-01T00:00:00Z")
                    .unwrap(),
            })
        }
        fn unread(&mut self) -> bool {
            false
        }
    }

    /// The customer's `accept_linked` call over a deployment that lends no register of linked routes is refused before
    /// anything is read, routed, shown or appended (#635): Core keeps the accepted route in its own register, and
    /// without it the mover could hold no hand-on to the route.
    // verifies: REQ-ORD-43
    #[test]
    fn accept_linked_call_over_a_deployment_lending_no_register_is_refused_first() {
        use crate::intake::linked::{LinkedCall, LinkedCallError, LinkedError, accept_linked_call};
        let endpoint = |node: serde_json::Value| -> rutent_contracts::router_api::Endpoint {
            serde_json::from_value(serde_json::json!({
                "node": node, "asset": { "id": "USDC", "decimals": 2 }
            }))
            .unwrap()
        };
        let call = LinkedCall {
            from: id("ord-1").unwrap(),
            holder: id("operator-wallet").unwrap(),
            session: id("session-1").unwrap(),
            start: endpoint(serde_json::json!("ledger")),
            to: endpoint(serde_json::json!({ "network": "chain" })),
            objective: serde_json::from_value(serde_json::json!({ "kind": "lowest_total_cost" }))
                .unwrap(),
            inputs: BTreeMap::new(),
            floor: rutent_contracts::router_api::PositiveAmount::new("1").unwrap(),
        };
        let customer = Actor {
            party: id("customer-party").unwrap(),
            acts: id("alice").unwrap(),
            role: Role::Customer,
            kind: ActorKind::Person,
        };
        let mut ports = bare();
        assert_eq!(
            accept_linked_call(&mut ports, &mut OpenFor, &customer, &call).err(),
            Some(LinkedCallError::Linked(LinkedError::Unrecorded(
                "the register of linked routes"
            )))
        );
    }
}

#[cfg(test)]
mod held_by_tests {
    use super::*;

    fn amount(text: &str) -> Amount {
        Amount::new(text).expect("an amount")
    }

    /// At a node resting two assets, each holding account is compared with what rests in its own asset, not the sum of both:
    /// a short in one is not hidden behind an over in the other, nor a difference raised for the sum (`REQ-AUD-6`,
    /// `INV-1`, `T-020-67`).
    // verifies: REQ-AUD-6
    #[test]
    fn holding_check_at_a_node_resting_two_assets_compares_each_account_with_its_own_asset() {
        let resting: BTreeMap<(String, String, String), Amount> = [
            (("ledger", "ord-1", "COP"), "500"),
            (("ledger", "ord-1", "USDC"), "70"),
            (("ledger", "ord-2", "COP"), "100"),
            (("other", "ord-1", "COP"), "9"),
        ]
        .into_iter()
        .map(|((n, o, a), v)| ((n.to_owned(), o.to_owned(), a.to_owned()), amount(v)))
        .collect();
        assert_eq!(
            held_by(&resting, "ledger", "COP"),
            [
                ("ord-1".to_owned(), "500".to_owned()),
                ("ord-2".to_owned(), "100".to_owned())
            ]
        );
        assert_eq!(
            held_by(&resting, "ledger", "USDC"),
            [("ord-1".to_owned(), "70".to_owned())]
        );
        assert!(held_by(&resting, "ledger", "EUR").is_empty());
    }
}

#[cfg(test)]
mod reserve_reading_tests {
    use super::*;

    fn held(amounts: &[&str]) -> Vec<(String, String)> {
        amounts
            .iter()
            .enumerate()
            .map(|(i, a)| (format!("ord-{i}"), (*a).to_owned()))
            .collect()
    }

    fn account() -> ReserveAccount {
        ReserveAccount {
            node: "polygon".into(),
            owner: "reserve-q".into(),
            asset: "USDC".into(),
            decimals: 6,
        }
    }

    /// M2: the reading carries the balance as the reserve's module answered, however it sits against what Core rests,
    /// under the reserve's own word, never Core's sum under "checked". Whether it covers is the check's comparison.
    // verifies: REQ-AUD-15
    #[test]
    fn a_reserve_owned_reading_logs_the_balance_as_the_reserve_answered_under_its_own_word() {
        let at = rutent_contracts::router_api::Timestamp::new("2026-12-13T00:00:00Z").unwrap();
        for balance in ["900", "700", "699", "5"] {
            let reading =
                reserve_reading_of(&account(), balance, &held(&["300", "400"]), &at).unwrap();
            assert_eq!(reading.balance.as_str(), balance);
            assert_eq!(reading.word, Word::Reserve);
            assert_eq!(reading.held_for.len(), 2);
        }
        assert!(reserve_reading_of(&account(), "lots", &held(&["300"]), &at).is_none());
    }
}
