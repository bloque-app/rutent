//! The mover's reserve arm of a hand-on (Shape A, `REQ-ORD-40`): the value of a stuck part rests at an inner node
//! whose holding account is the reserve's own, and the operator hands it on to a linked order whose route starts
//! there with that reserve's first move, with no withdrawal. The start is proven by two halves: Core's log places the
//! value at the node with the reserve (the taken `segment_settled` that brought it), and the reserve's own signed
//! answer to the operator's `hand_on_start` question.
//!
//! **No balance is read.** The arm reaches the reserve only through [`ReserveStarts`], and reads no holding balance,
//! no balance verification and no wallet: what a holding account holds is its owner's word and the log's, never
//! asked of the account. (`reserve_hand_on_reads_no_holding_balance` scans this file for the names it must not use.)
//!
//! **Every guard refuses before the question enters the log** ([`Guard`]): the effect then has its `Failed` result
//! and nothing else under its transaction. The guards are read into [`Facts`] and decided by [`Facts::plan`], which
//! reads nothing else.

use rutent_contracts::core_internal::{Entry, Receipt};
use rutent_contracts::module_interface::PlatformRefusal;
use rutent_contracts::router_api::{Id, PositiveAmount};

use super::{
    About, Action, AppendFailure, Carrying, Delivering, Effect, GeneralEntry, Kept, NodeRef, Parts,
    Resolution, Resolved, Step, Unappended, is_receipt_of, key, maker, nothing_passed_out, now,
    stated_entry,
};
use crate::hand_on::{acceptance_of, linked_accepted, linked_keeps_ends, requester_of, resting};
use crate::relay;
use crate::stuck::AcceptedRoute;

/// What the caller is shown the operator's signed `hand_on_start` question through, before the reserve is handed it:
/// the transaction it is asked under, and the statement's signed bytes. The call answers whether the question was
/// recorded attributed; `false` means the reserve must not be handed it.
///
/// (Until the transport call lands, the statement is carried as the bytes the operator signed; the frozen trait of the
/// design note shows a typed statement, and takes its type from the transport call's operation.)
pub type ShowStart<'a> = dyn FnMut(&Id, &[u8]) -> bool + 'a;

/// What the reserve is asked: where each field comes from is Core's records, never the caller (design note 8.4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOnStartAsk {
    /// The transaction the question is asked under, drawn by Core once for the flight.
    pub transaction: Id,
    /// The reserve asked, which holds the value.
    pub provider: Id,
    /// The inner node the value rests at.
    pub node: Id,
    /// The asset.
    pub asset: String,
    /// The amount, all of what the part holds.
    pub amount: PositiveAmount,
    /// The stuck order whose value is handed on.
    pub from_order: Id,
    /// The transaction Core signed for the segment of that order that brought the value to the node (design note
    /// 8.4.2): the operation the reserve carried out, which its own books are kept by. Never the segment's id.
    pub into: Id,
    /// The linked order the value goes on to.
    pub to_order: Id,
    /// The linked order's first segment.
    pub first_segment: String,
    /// At a public node whose holding account is the reserve's own, that account's address.
    pub account: Option<String>,
}

/// What the reserve answered, `started`: its own record of the start, kept as the signed bytes it answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveStarted {
    /// The reserve that answered.
    pub reserve: String,
    /// The node.
    pub node: String,
    /// The asset.
    pub asset: String,
    /// The amount, in the asset's unit.
    pub amount: u128,
    /// The stuck order.
    pub from_order: String,
    /// The segment that brought the value.
    pub into: String,
    /// The linked order.
    pub to_order: String,
    /// The reserve's own reference of the start.
    pub reference: String,
    /// The transaction the question was asked under.
    pub transaction: String,
    /// The reserve's signed answer, as received.
    pub answer: Vec<u8>,
}

/// Why a refusal was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalClass {
    /// The reserve doesn't hold the value.
    NotHeld,
    /// It holds another amount.
    AnotherAmount,
    /// It started a route on this value already.
    AlreadyStarted,
    /// Not now.
    NotNow,
}

/// What came back other than `started`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReserveStartError {
    /// The question was never shown, so nothing was handed over.
    NotShown,
    /// The platform refused in a way that may prove nothing passed out (`nothing_passed_out` decides).
    NothingPassedOut(PlatformRefusal),
    /// The reserve answered `refused`, attributed, under the question's transaction, made by itself.
    Refused {
        /// Why.
        class: RefusalClass,
        /// The signed answer.
        answer: Vec<u8>,
    },
    /// An answer that doesn't match the question.
    Mismatch {
        /// The signed answer.
        answer: Vec<u8>,
    },
    /// No answer.
    NoAnswer,
}

/// The port the mover reaches a reserve through (design note 8.4.4): the platform's implementation is the transport
/// call's; the mover's tests run against a fake.
pub trait ReserveStarts {
    /// Whether `provider`'s admitted release lists `hand_on_start` in `handles` (G10).
    fn handles(&self, provider: &str) -> bool;

    /// Asks the reserve once: `shown` is called with the operator's signed statement before the reserve is handed
    /// anything, and a `false` answer means it isn't handed over (`ReserveStartError::NotShown`).
    fn ask(
        &mut self,
        ask: &HandOnStartAsk,
        shown: &mut ShowStart<'_>,
    ) -> Result<ReserveStarted, ReserveStartError>;
}

/// Where a segment's value was held, as the log keeps it: the log contract's own `HeldAt` (the register kind's first
/// commit), which this arm reads and never writes.
pub use rutent_contracts::core_internal::{HeldAt as Held, Holder};

/// The operator's entry for a reserve-owned public node, and what the owner's declaration says now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveEntry {
    /// The owner.
    pub owner: String,
    /// The address.
    pub address: String,
    /// The asset.
    pub asset: String,
}

/// Everything the reserve arm reads that isn't Core's segments or the catalogue's publishers.
pub trait ReserveReads {
    /// The log, with its receipts: a frozen view that shares them with the log
    /// (bloque-app/rutent#699): taking it copies nothing; a push while it is held can clone the run once when the store
    /// fills.
    fn history(&self) -> rutent_contracts::core_internal::Frozen<(Receipt, Entry)>;
    /// The provider whose wallet is the operator's holding account at `node` (G5).
    fn wallet_holder(&self, node: &str) -> Option<String>;
    /// Whether the catalogue's holding entry at `node` is the operator's (G5).
    fn catalogue_holding_is_operator(&self, node: &str) -> bool;
    /// The kept holder of the segment `into` of `order` (G5, G6).
    fn kept_holder(&self, order: &Id, into: &Id) -> Option<Held>;
    /// Whether the segment's landing is in any state at all: owed, unconfirmed or placed (G5, F8).
    fn landing_known(&self, order: &Id, into: &Id) -> bool;
    /// The operator's entry for the node, now (G6, G13).
    fn live_entry(&self, node: &str) -> Option<LiveEntry>;
    /// What `provider`'s accepted declaration names for `node`: its address and asset (G13).
    fn declared(&self, provider: &str, node: &str) -> Option<(String, String)>;
    /// Whether `address` is declared by another provider, or is in a holding-account entry (G13).
    fn address_elsewhere(&self, address: &str, provider: &str) -> bool;
    /// The Core-checked address the log holds for the segment `into`, graded a public record (G14).
    fn logged_held(&self, order: &Id, into: &Id) -> Option<Held>;
}

/// What the reserve arm reaches, on top of the mover's own ports. Without it, every reserve hand-on fails (G1).
pub struct ReserveHanding<'a> {
    /// The reserves.
    pub starts: &'a mut dyn ReserveStarts,
    /// The linked orders' accepted routes.
    pub routes: &'a dyn crate::stuck::LinkedRoutes,
    /// The registers and the log.
    pub reads: &'a dyn ReserveReads,
}

/// The guard that refused (G1 to G14 of design note 8.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// The effect isn't a hand-on, or the reserve ports aren't lent.
    G1,
    /// The part doesn't rest at an inner node in the decided asset, or holds another amount.
    G2,
    /// The decided reserve isn't tied to the node by Core's own plan and operation.
    G3,
    /// The log holds no settled into-segment, or a later input moved the value.
    G4,
    /// The node is operator-held, or its landing is in any state.
    G5,
    /// The node is neither a declared private node of the reserve nor its own public one.
    G6,
    /// Core follows the linked order already, or holds no accepted route of one part.
    G7,
    /// The first segment is a withdrawal, starts elsewhere, is run by another, or isn't advertised.
    G8,
    /// The customer's acceptance of the linked order isn't in the log.
    G9,
    /// The reserve's release doesn't list `hand_on_start`.
    G10,
    /// A start of the linked order, or from the same value, is in the log.
    G11,
    /// A field of the question can't be built.
    G12,
    /// Public node: the operator's entry or the owner's declaration doesn't name the reserve now.
    G13,
    /// Public node: the log holds no Core-checked address that matches the live entry.
    G14,
}

/// Which kind of node the value rests at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A declared private node of the reserve's publisher.
    Private,
    /// A public node whose holding account is the reserve's own.
    PublicReserveOwned,
}

/// Whether a node is a declared private node of the reserve's own publisher (G6's private arm): its publisher is the
/// reserve's, and the reserve's accepted advertisement declares it.
pub fn owns_private(
    publisher_of_node: Option<&str>,
    publisher_of_by: Option<&str>,
    by_declares_node: bool,
) -> bool {
    publisher_of_node.is_some() && publisher_of_node == publisher_of_by && by_declares_node
}

/// [`owns_private`], read from the catalogue: whether `node` is a declared private node of `by`'s publisher.
pub fn private_to(catalogue: &rutent_prov::catalogue::Catalogue, by: &str, node: &str) -> bool {
    let publishers = catalogue.publishers();
    let declares = catalogue
        .accepted_advertisement(by)
        .is_some_and(|ad| ad.statement.private_nodes.iter().any(|p| p == node));
    owns_private(
        publishers.publisher_of_node(node),
        publishers.publisher_of_provider(by),
        declares,
    )
}

/// The facts the guards read, each from Core's records.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// G1: the effect is a hand-on and the reserve ports are lent.
    pub lent: bool,
    /// G2: the node the part rests at, when inner, and whether asset and amount are those decided.
    pub resting_node: Option<String>,
    /// G2.
    pub asset_and_amount_as_decided: bool,
    /// G3: the reserve ran the into-segment, or runs the next; and Core's operation took the value to the node.
    pub tied: bool,
    /// G4: the into-segment's taken `segment_settled` is in the log.
    pub into_settled: bool,
    /// G4: no later taken input settles or begins a segment of the part.
    pub nothing_after: bool,
    /// G5: the wallet register names a holder at the node.
    pub wallet_holder: bool,
    /// G5: the catalogue's holding entry at the node is the operator's.
    pub catalogue_operator: bool,
    /// G5 and G6: the into-segment's kept holder.
    pub kept: Option<Held>,
    /// G5: the into-segment's landing is in any state.
    pub landing_known: bool,
    /// G6: the node's declared publisher, where private.
    pub publisher_of_node: Option<String>,
    /// G6: the reserve's publisher, where a party.
    pub publisher_of_by: Option<String>,
    /// G6: the reserve's accepted advertisement declares the node.
    pub by_declares_node: bool,
    /// G6, G13, G14: the operator's entry for the node, now.
    pub live: Option<LiveEntry>,
    /// G7: Core follows no order of the linked order's id.
    pub linked_unfollowed: bool,
    /// G7: Core holds the linked order's accepted route, of one part.
    pub route_of_one_part: bool,
    /// G8.
    pub first_segment_ok: bool,
    /// G9.
    pub accepted: bool,
    /// G10.
    pub handles: bool,
    /// G11.
    pub started_before: bool,
    /// G12.
    pub buildable: bool,
    /// G13: what the reserve's declaration names for the node, and whether another claims the address.
    pub declared: Option<(String, String)>,
    /// G13.
    pub address_elsewhere: bool,
    /// G14: the Core-checked address in the log.
    pub logged: Option<Held>,
    /// The reserve.
    pub by: String,
    /// The node, as the effect's decided place.
    pub node: String,
}

impl Facts {
    /// Decides the guards in order; the first that fails refuses. Reads nothing else.
    pub fn plan(&self) -> Result<Kind, Guard> {
        if !self.lent {
            return Err(Guard::G1);
        }
        if self.resting_node.is_none() || !self.asset_and_amount_as_decided {
            return Err(Guard::G2);
        }
        if !self.tied {
            return Err(Guard::G3);
        }
        if !self.into_settled || !self.nothing_after {
            return Err(Guard::G4);
        }
        let operator_kept = matches!(
            &self.kept,
            Some(Held {
                holder: Holder::Operator { .. },
                ..
            })
        );
        if self.wallet_holder || self.catalogue_operator || operator_kept || self.landing_known {
            return Err(Guard::G5);
        }
        let kind = match &self.publisher_of_node {
            Some(p) => {
                if owns_private(
                    Some(p.as_str()),
                    self.publisher_of_by.as_deref(),
                    self.by_declares_node,
                ) {
                    Kind::Private
                } else {
                    return Err(Guard::G6);
                }
            }
            None => match (&self.kept, &self.live, &self.publisher_of_by) {
                (
                    Some(Held {
                        holder: Holder::Reserve { owner, publisher },
                        ..
                    }),
                    Some(live),
                    Some(p),
                ) if owner.as_str() == self.by
                    && live.owner == self.by
                    && publisher.as_str() == p =>
                {
                    Kind::PublicReserveOwned
                }
                _ => return Err(Guard::G6),
            },
        };
        if !self.linked_unfollowed || !self.route_of_one_part {
            return Err(Guard::G7);
        }
        if !self.first_segment_ok {
            return Err(Guard::G8);
        }
        if !self.accepted {
            return Err(Guard::G9);
        }
        if !self.handles {
            return Err(Guard::G10);
        }
        if self.started_before {
            return Err(Guard::G11);
        }
        if !self.buildable {
            return Err(Guard::G12);
        }
        if kind == Kind::PublicReserveOwned {
            let live = self.live.as_ref().ok_or(Guard::G13)?;
            if live.owner != self.by
                || self.declared.as_ref() != Some(&(live.address.clone(), live.asset.clone()))
                || self.address_elsewhere
            {
                return Err(Guard::G13);
            }
            let Some(Held {
                node,
                address,
                holder: Holder::Reserve { owner, .. },
            }) = &self.logged
            else {
                return Err(Guard::G14);
            };
            if node.as_str() != self.node
                || owner.as_str() != self.by
                || address.as_str() != live.address
            {
                return Err(Guard::G14);
            }
        }
        Ok(kind)
    }
}

/// One start, from its guards held until its verdict.
#[derive(Debug, Clone)]
pub(super) struct ReserveFlight {
    pub(super) provider: Id,
    pub(super) began: crate::segments::Began,
    pub(super) ask: HandOnStartAsk,
    pub(super) part: Id,
    pub(super) route: AcceptedRoute,
    pub(super) into_receipt: Receipt,
    pub(super) publisher: Id,
    /// The operator's question the log recorded attributed, which the reserve was handed.
    pub(super) question: Option<Step>,
    /// Whether the reserve was handed the question: from then it may hold the start.
    pub(super) asked: bool,
    pub(super) verdict: Option<Resolved>,
    pub(super) started: Option<ReserveStarted>,
    /// The reserve's signed answer, kept as its stated entry about the linked order, and the receipt of that entry
    /// once the log recorded it attributed.
    pub(super) answer: Option<Vec<u8>>,
    pub(super) statement: Option<Receipt>,
    /// The reserve said, in a statement Core took, that the start failed.
    pub(super) failed: bool,
    pub(super) drains: Vec<Step>,
    pub(super) uncarried: bool,
}

/// What a done start rests on, for Core to write its `reserve_start` with.
#[derive(Debug, Clone, Copy)]
pub struct Reserved<'a> {
    /// The linked order.
    pub linked: &'a Id,
    /// The stuck order's part handed on.
    pub part: &'a Id,
    /// The reserve.
    pub reserve: &'a Id,
    /// The node.
    pub node: &'a Id,
    /// The stuck order.
    pub from: &'a Id,
    /// The taken `segment_settled` that brought the value.
    pub into: &'a Receipt,
    /// The reserve's answer, as the log holds it verified.
    pub record: &'a Receipt,
    /// Whose word the record is.
    pub publisher: &'a Id,
    /// The route the hand-on is to take.
    pub route: &'a AcceptedRoute,
    /// The address, at a reserve-owned public node.
    pub account: Option<&'a str>,
}

/// How the answer ends the flight, before the answer is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    /// The log couldn't take the question now: nothing was handed over, and the question is asked again.
    Retry,
    Verdict(Resolved),
}

/// Whether the reserve's answer is the one asked for: its own, of this value, to this order, under this transaction.
pub(super) fn answers(started: &ReserveStarted, ask: &HandOnStartAsk) -> bool {
    started.reserve == ask.provider.as_str()
        && started.node == ask.node.as_str()
        && started.asset == ask.asset
        && ask.amount.amount().as_str().parse::<u128>().ok() == Some(started.amount)
        && started.from_order == ask.from_order.as_str()
        && started.into == ask.into.as_str()
        && started.to_order == ask.to_order.as_str()
        && started.transaction == ask.transaction.as_str()
        && !started.reference.is_empty()
}

/// The verdict of design note 8.3.4, before the answer is kept: `kept` says whether it was kept attributed.
pub(super) fn ended(
    ask: &HandOnStartAsk,
    answered: &Result<ReserveStarted, ReserveStartError>,
    sent: bool,
    unavailable: bool,
) -> Ended {
    match answered {
        _ if !sent => {
            if unavailable {
                Ended::Retry
            } else {
                // The question wasn't recorded: nothing passed out, as Core itself saw.
                Ended::Verdict(Resolved::Failed)
            }
        }
        Ok(started) if answers(started, ask) => Ended::Verdict(Resolved::Done),
        Ok(_) => Ended::Verdict(Resolved::Unknown),
        Err(ReserveStartError::Refused { .. }) => Ended::Verdict(Resolved::Failed),
        Err(ReserveStartError::NothingPassedOut(refusal)) if nothing_passed_out(*refusal) => {
            Ended::Verdict(Resolved::Failed)
        }
        Err(_) => Ended::Verdict(Resolved::Unknown),
    }
}

/// Asks the reserve once. A flight whose question was handed over and whose verdict isn't kept is never asked again:
/// the reserve may hold the start.
pub(super) fn ask_once(
    flight: &mut ReserveFlight,
    starts: &mut dyn ReserveStarts,
    log_question: &mut dyn FnMut(&Id, &[u8]) -> bool,
    unavailable: &std::cell::Cell<bool>,
) -> Result<(), AppendFailure> {
    if flight.asked && flight.verdict.is_none() {
        flight.verdict = Some(Resolved::Unknown);
    }
    if flight.verdict.is_some() {
        return Ok(());
    }
    let mut sent = false;
    let mut shown = |transaction: &Id, bytes: &[u8]| -> bool {
        sent = log_question(transaction, bytes);
        sent
    };
    let answered = starts.ask(&flight.ask, &mut shown);
    flight.asked = sent;
    match ended(&flight.ask, &answered, sent, unavailable.get()) {
        Ended::Retry => return Err(AppendFailure::Unavailable),
        Ended::Verdict(verdict) => flight.verdict = Some(verdict),
    }
    // A flight that failed has no start to write, whatever is said of it later.
    flight.failed |= flight.verdict == Some(Resolved::Failed);
    match answered {
        Ok(started) => {
            flight.answer = Some(started.answer.clone());
            flight.started = Some(started);
        }
        Err(ReserveStartError::Refused { answer, .. })
        | Err(ReserveStartError::Mismatch { answer }) => flight.answer = Some(answer),
        Err(_) => {}
    }
    Ok(())
}

impl Delivering<'_> {
    /// Reads the guards' facts for `effect` from Core's records, or `None` where the effect isn't a hand-on.
    pub(super) fn facts_of(
        &self,
        parts: &Parts<'_>,
        carrying: &Carrying<'_>,
        effect: &Effect,
    ) -> Option<(Facts, Option<ReserveFlight>)> {
        let Action::ResolveStuck {
            resolution:
                Resolution::HandOn {
                    by,
                    linked_order,
                    asset,
                    amount,
                },
            ..
        } = &effect.action
        else {
            return None;
        };
        let mut facts = Facts {
            by: by.as_str().to_owned(),
            ..Facts::default()
        };
        let Some(reserve) = self.reserve.as_ref() else {
            return Some((facts, None));
        };
        facts.lent = true;
        let reads = reserve.reads;
        let history = reads.history();
        let entries = history.iter().map(|(_, e)| e);
        // G2: all of what the part holds, where Core's records say it rests, in the asset decided.
        let rest = resting(parts.segments, carrying.order, carrying.part);
        let mut node_id: Option<Id> = None;
        let mut at_endpoint = None;
        if let Some((at, held)) = &rest {
            if let NodeRef::Inner(node) = &at.node {
                facts.resting_node = Some(node.clone());
                facts.node = node.clone();
                node_id = Id::new(node.as_str());
            }
            facts.asset_and_amount_as_decided = at.asset == *asset && held == amount;
            at_endpoint = Some(at.clone());
        }
        // G3 and G4: the segment that brought the value, as the plan and the log say.
        let into = into_segment(parts, carrying);
        if let (Some(node), Some((into_id, provider, next))) = (&facts.resting_node, &into) {
            let took = parts
                .segments
                .sent(carrying.order, into_id)
                .is_some_and(|(_, op)| took_to(op, node));
            facts.tied = took && (provider == by.as_str() || next.as_deref() == Some(by.as_str()));
        }
        let into_receipt = into.as_ref().and_then(|(into_id, _, _)| {
            history.iter().rev().find_map(|(r, e)| match e {
                Entry::Verified(v) => match &v.what {
                    rutent_contracts::core_internal::What::Input { input }
                        if input.subject.order.as_str() == carrying.order.as_str()
                            && input.subject.segment.as_ref().map(|s| s.as_str())
                                == Some(into_id.as_str())
                            && matches!(
                                &input.observed,
                                rutent_contracts::state_machine::Observed::SegmentSettled { .. }
                            ) =>
                    {
                        Some(r.clone())
                    }
                    _ => None,
                },
                Entry::Stated(_) => None,
            })
        });
        facts.into_settled = into_receipt.is_some();
        facts.nothing_after = into_receipt.as_ref().is_some_and(|settled| {
            let from = history.iter().position(|(r, _)| r == settled).unwrap_or(0);
            !history[from + 1..].iter().any(|(_, e)| match e {
                Entry::Verified(v) => matches!(&v.what,
                    rutent_contracts::core_internal::What::Input { input }
                        if input.subject.order.as_str() == carrying.order.as_str()
                            && input.subject.part.as_ref().map(|p| p.as_str())
                                == Some(carrying.part.as_str())
                            && matches!(&input.observed,
                                rutent_contracts::state_machine::Observed::SegmentSettled { .. }
                                | rutent_contracts::state_machine::Observed::ProviderBound { .. }
                                | rutent_contracts::state_machine::Observed::ReversalCompleted { .. })),
                Entry::Stated(_) => false,
            })
        });
        let into_id = into.as_ref().map(|(i, _, _)| i.clone());
        // The question names the value by the transaction Core signed for that segment, which `sent` holds.
        let into_transaction = into_id.as_ref().and_then(|i| {
            parts
                .segments
                .sent(carrying.order, i)
                .map(|(transaction, _)| transaction.clone())
        });
        // G5, G6: whose the node's holding account is.
        facts.wallet_holder = facts
            .resting_node
            .as_deref()
            .is_some_and(|n| reads.wallet_holder(n).is_some());
        facts.catalogue_operator = facts
            .resting_node
            .as_deref()
            .is_some_and(|n| reads.catalogue_holding_is_operator(n));
        if let Some(i) = &into_id {
            facts.kept = reads.kept_holder(carrying.order, i);
            facts.landing_known = reads.landing_known(carrying.order, i);
            facts.logged = reads.logged_held(carrying.order, i);
        }
        let publishers = self.ports.catalogue.publishers();
        facts.publisher_of_node = facts
            .resting_node
            .as_deref()
            .and_then(|n| publishers.publisher_of_node(n))
            .map(str::to_owned);
        facts.publisher_of_by = publishers
            .publisher_of_provider(by.as_str())
            .map(str::to_owned);
        let ad = self.ports.catalogue.accepted_advertisement(by.as_str());
        facts.by_declares_node = facts.resting_node.as_deref().is_some_and(|n| {
            ad.is_some_and(|ad| ad.statement.private_nodes.iter().any(|p| p == n))
        });
        facts.live = facts
            .resting_node
            .as_deref()
            .and_then(|n| reads.live_entry(n));
        // G7, G8, G9: the linked order's accepted route.
        facts.linked_unfollowed = parts.segments.order(linked_order).is_none();
        let route = reserve
            .routes
            .accepted(linked_order)
            .filter(|r| r.order == *linked_order);
        facts.route_of_one_part = route.as_ref().is_some_and(|r| r.plan.len() == 1);
        let first = route
            .as_ref()
            .and_then(|r| r.plan.first())
            .and_then(|p| p.segments.first());
        facts.first_segment_ok = match (first, &at_endpoint, ad) {
            (Some(first), Some(at), Some(ad)) => {
                first.kind != rutent_contracts::state_machine::OperationKind::Withdrawal
                    && first.from == *at
                    && first.provider.as_str() == by.as_str()
                    && rutent_prov::catalogue::tuples_of(&ad.statement)
                        .iter()
                        .any(|t| {
                            matches!(&t.origin, rutent_prov::catalogue::Endpoint::Inner(n)
                            if Some(n.as_str()) == facts.resting_node.as_deref())
                                && t.asset == asset.id
                        })
            }
            _ => false,
        };
        facts.accepted = match (&route, requester_of(entries.clone(), carrying.order)) {
            (Some(route), Some(requester)) => {
                linked_accepted(
                    entries.clone(),
                    requester,
                    linked_order,
                    &route.decision_record,
                    &route.acceptance,
                    &route.plan,
                )
                .is_ok()
                    && acceptance_of(entries.clone(), &route.acceptance).is_some_and(|accepted| {
                        match linked_keeps_ends(
                            entries,
                            carrying.order,
                            carrying.part,
                            linked_order,
                            accepted.authorisation,
                        ) {
                            Ok(()) => true,
                            Err(reason) => {
                                // Named for the journal, which the refusal's `Failed` result doesn't carry.
                                self.mover.refuse_hand_on(
                                    carrying.order,
                                    carrying.part,
                                    linked_order,
                                    reason,
                                );
                                false
                            }
                        }
                    })
            }
            _ => false,
        };
        facts.handles = reserve.starts.handles(by.as_str());
        // G11: no start of the linked order, and none from the same value.
        facts.started_before = history.iter().any(|(_, e)| match e {
            Entry::Verified(v) => match &v.what {
                rutent_contracts::core_internal::What::ReserveStart { order, into, .. } => {
                    order == linked_order || Some(into) == into_receipt.as_ref()
                }
                rutent_contracts::core_internal::What::HoldingWithdrawal { order, .. } => {
                    order == linked_order
                }
                _ => false,
            },
            Entry::Stated(_) => false,
        });
        // G13, G14.
        if let Some(n) = facts.resting_node.as_deref() {
            facts.declared = reads.declared(by.as_str(), n);
            if let Some(live) = &facts.live {
                facts.address_elsewhere = reads.address_elsewhere(&live.address, by.as_str());
            }
        }
        // G12: every field of the question from the sources above.
        let first_segment = first.map(|f| f.segment_id.as_str().to_owned());
        let account = facts.live.as_ref().map(|l| l.address.clone());
        let publisher_label = facts
            .publisher_of_node
            .clone()
            .or_else(|| facts.publisher_of_by.clone());
        facts.buildable = node_id.is_some()
            && into_transaction.is_some()
            && first_segment.is_some()
            && publisher_label.is_some()
            && (facts.publisher_of_node.is_some() || account.is_some());
        let flight = match (
            node_id,
            into_transaction,
            first_segment,
            route,
            into_receipt,
            publisher_label,
        ) {
            (
                Some(node),
                Some(into),
                Some(first_segment),
                Some(route),
                Some(into_receipt),
                Some(label),
            ) => {
                let publisher = Id::new(label.as_str())?;
                Some(ReserveFlight {
                    began: self.began_now(parts),
                    provider: by.clone(),
                    ask: HandOnStartAsk {
                        transaction: Id::new("pending")?,
                        provider: by.clone(),
                        node,
                        asset: asset.id.clone(),
                        amount: amount.clone(),
                        from_order: carrying.order.clone(),
                        into,
                        to_order: linked_order.clone(),
                        first_segment,
                        account: if facts.publisher_of_node.is_some() {
                            None
                        } else {
                            account
                        },
                    },
                    part: carrying.part.clone(),
                    route,
                    into_receipt,
                    publisher,
                    question: None,
                    asked: false,
                    verdict: None,
                    started: None,
                    answer: None,
                    statement: None,
                    failed: false,
                    drains: Vec::new(),
                    uncarried: false,
                })
            }
            _ => None,
        };
        Some((facts, flight))
    }
}

/// The segment of the part that brought the value to where it rests: its id, its provider, and the provider of the
/// segment that follows it, where the plan shows one.
fn into_segment(
    parts: &Parts<'_>,
    carrying: &Carrying<'_>,
) -> Option<(Id, String, Option<String>)> {
    let followed = parts.segments.order(carrying.order)?;
    let part = followed
        .parts
        .iter()
        .find(|p| p.part_id.as_str() == carrying.part.as_str())?;
    let last = part
        .segments
        .iter()
        .rposition(|s| s.state == rutent_contracts::state_machine::SegmentState::Settled)?;
    let segment = &part.segments[last];
    let next = part
        .segments
        .get(last + 1)
        .map(|s| s.provider.as_str().to_owned());
    Some((
        Id::new(segment.segment_id.as_str())?,
        segment.provider.as_str().to_owned(),
        next,
    ))
}

/// Whether the operation Core signed took the value to `node`.
fn took_to(operation: &rutent_contracts::provider_role::Operation, node: &str) -> bool {
    use rutent_contracts::provider_role::Operation;
    match operation {
        Operation::Withdrawal(w) => w.destination == node,
        Operation::Transfer(t) => t.destination == node,
        Operation::Conversion(c) => c.node == node,
        _ => false,
    }
}

impl Delivering<'_> {
    /// Carries a reserve's hand-on on from where it stopped.
    pub(super) fn start_reserve(
        &mut self,
        parts: &mut Parts<'_>,
        carrying: &Carrying<'_>,
        effect: &Effect,
        flight: &mut ReserveFlight,
    ) -> Result<Resolved, AppendFailure> {
        debug_assert!(matches!(effect.action, Action::ResolveStuck { .. }));
        let linked = flight.ask.to_order.clone();
        if flight.verdict.is_none() {
            let Some(reserve) = self.reserve.as_mut() else {
                // Nothing to ask the reserve through now: where it was asked, what it did is unknown.
                let verdict = if flight.asked {
                    Resolved::Unknown
                } else {
                    Resolved::Failed
                };
                flight.verdict = Some(verdict);
                return Ok(verdict);
            };
            let (evidence, operator) = (&mut *self.ports.evidence, self.ports.operator);
            let unavailable = std::cell::Cell::new(false);
            let question: std::cell::RefCell<Option<Step>> = std::cell::RefCell::new(None);
            let mut log_question = |transaction: &Id, bytes: &[u8]| -> bool {
                let Some(step) = (|| -> Option<Step> {
                    let at = now(parts).ok()?;
                    let about = About {
                        order: Some(linked.clone()),
                        segment: None,
                        transaction: Some(transaction.clone()),
                        node: None,
                    };
                    let entry = match stated_entry(
                        &mut *evidence,
                        &at,
                        bytes,
                        operator.clone(),
                        operator,
                        Some(about),
                    ) {
                        Ok(entry) => entry,
                        Err(Unappended::Append(AppendFailure::Unavailable)) => {
                            unavailable.set(true);
                            return None;
                        }
                        Err(_) => return None,
                    };
                    let entry = GeneralEntry::try_from(entry).ok()?;
                    let mut step = Step::new(entry);
                    match step.append_stated(parts.log) {
                        // One that is the digest of the entry as built was recorded unattributed, its signing key
                        // unknown to the log: no question the log can tie to the operator.
                        Ok(receipt) if is_receipt_of(&receipt, &step.entry) => None,
                        Ok(_) => Some(step),
                        Err(AppendFailure::Unavailable) => {
                            unavailable.set(true);
                            None
                        }
                        Err(_) => None,
                    }
                })() else {
                    return false;
                };
                *question.borrow_mut() = Some(step);
                true
            };
            // A log that couldn't take the question now is `Err(Unavailable)`: nothing was handed over, and the
            // question is asked again on the next call.
            ask_once(
                flight,
                &mut *reserve.starts,
                &mut log_question,
                &unavailable,
            )?;
            flight.question = question.take();
            // Keep what the reserve answered, once, before any step that can fail.
            if let Some(started) = flight.started.clone() {
                let kept = self.keep_reserve_answer(parts, effect, flight, &started.answer);
                if flight.verdict == Some(Resolved::Done) && !kept {
                    flight.verdict = Some(Resolved::Unknown);
                }
            } else if let Some(answer) = flight.answer.clone() {
                let _ = self.keep_reserve_answer(parts, effect, flight, &answer);
            }
            if flight.asked {
                let events = self.ports.modules.take_events();
                let uses = self.ports.uses.take_uses();
                let (drains, uncarried) = (&mut flight.drains, &mut flight.uncarried);
                let kept = Self::keep(
                    drains,
                    uncarried,
                    parts,
                    carrying.core,
                    crate::segments::Drained::Events(events),
                )
                .and_then(|()| {
                    Self::keep(
                        drains,
                        uncarried,
                        parts,
                        carrying.core,
                        crate::segments::Drained::Uses(uses),
                    )
                });
                if kept.is_err() {
                    flight.uncarried = true;
                }
            }
        }
        for step in &mut flight.drains {
            step.append(parts.log)?;
        }
        if let Some(bytes) = flight.answer.clone()
            && let Some(step) = self
                .mover
                .statements
                .get_mut(&(key(&effect.receipt), bytes))
        {
            let receipt = step.append_stated(parts.log)?;
            if is_receipt_of(&receipt, &step.entry) {
                if flight.verdict == Some(Resolved::Done) {
                    flight.verdict = Some(Resolved::Unknown);
                }
            } else {
                flight.statement = Some(receipt);
            }
        }
        let verdict = flight.verdict.unwrap_or(Resolved::Unknown);
        Ok(if flight.uncarried && verdict != Resolved::Failed {
            Resolved::Unknown
        } else {
            verdict
        })
    }

    /// Builds the reserve's own answer as its stated entry about the linked order and the question's transaction,
    /// once, for `effect`: the record the linked order's start rests on (`reserve-start-rests-on-its-record`).
    fn keep_reserve_answer(
        &mut self,
        parts: &Parts<'_>,
        effect: &Effect,
        flight: &ReserveFlight,
        answer: &[u8],
    ) -> bool {
        let Ok(at) = now(parts) else {
            return false;
        };
        let about = About {
            order: Some(flight.ask.to_order.clone()),
            segment: None,
            transaction: Some(flight.ask.transaction.clone()),
            node: None,
        };
        let slot = (key(&effect.receipt), answer.to_vec());
        if !self.mover.statements.contains_key(&slot) {
            let Ok(entry) = stated_entry(
                &mut *self.ports.evidence,
                &at,
                answer,
                maker(self.ports.catalogue, answer),
                &relay::presenter(
                    self.ports.catalogue,
                    &flight.provider,
                    rutent_contracts::core_internal::Role::Provider,
                ),
                Some(about),
            ) else {
                return false;
            };
            let Ok(entry) = GeneralEntry::try_from(entry) else {
                return false;
            };
            self.mover.statements.insert(slot, Step::new(entry));
        }
        true
    }

    /// Carries a hand-on out on the reserve arm where the guards hold, the wallet's otherwise.
    pub(super) fn resolve_reserve(
        &mut self,
        parts: &mut Parts<'_>,
        carrying: &Carrying<'_>,
        effect: &Effect,
        mut flight: Box<ReserveFlight>,
    ) -> Result<Resolved, AppendFailure> {
        let at = key(&effect.receipt);
        let result = self.start_reserve(parts, carrying, effect, &mut flight);
        self.mover.kept.insert(at, Kept::Reserve(flight));
        result
    }
}

impl Delivering<'_> {
    /// Takes a statement about the reserve's start as evidence (`REQ-ORD-1`), as [`Delivering::statement`] takes a
    /// deliver's: attributable, a result, naming the transaction the question was asked under. It is kept once as the
    /// maker's stated entry about the linked order, and nothing is handed to the platform.
    ///
    /// Its outcome is left unread (`None`): the answer's inner record is read by the transport call's own check
    /// (`check_hand_on_start_answer`), which this arm reaches only through [`ReserveStarts`], so a statement frees
    /// nothing here and a `started` after a `Failed` under the same transaction is never a known outcome.
    pub(super) fn reserve_statement(
        &mut self,
        parts: &mut Parts<'_>,
        effect: &Receipt,
        bytes: &[u8],
    ) -> Result<super::Stated, super::NotTaken> {
        use super::NotTaken;
        let Some(Kept::Reserve(flight)) = self.mover.kept.get(&key(effect)) else {
            return Err(NotTaken::NoMove);
        };
        if !flight.asked {
            return Err(NotTaken::NoMove);
        }
        let (provider, linked, transaction) = (
            flight.provider.clone(),
            flight.ask.to_order.clone(),
            flight.ask.transaction.clone(),
        );
        let began = flight.began.clone();
        let at = parts.clock.now().floor();
        self.ports
            .catalogue
            .verify_statement_under(bytes, at, &began.versions, began.at)
            .map_err(|_| NotTaken::Unattributable)?;
        let body: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| NotTaken::Unreadable)?;
        if body["shape"] != rutent_contracts::provider_role::RESULT_SHAPE {
            return Err(NotTaken::Unreadable);
        }
        match body["statement"]["transaction"].as_str() {
            Some(named) if named == transaction.as_str() => {}
            Some(_) => return Err(NotTaken::OfAnotherTransaction),
            None => return Err(NotTaken::Unreadable),
        }
        let failed = says_failed(&body, provider.as_str());
        let slot = (key(effect), bytes.to_vec());
        if !self.mover.statements.contains_key(&slot) {
            let about = About {
                order: Some(linked),
                segment: None,
                transaction: Some(transaction),
                node: None,
            };
            let entry = stated_entry(
                self.ports.evidence,
                &now(parts)?,
                bytes,
                maker(self.ports.catalogue, bytes),
                &relay::presenter(
                    self.ports.catalogue,
                    &provider,
                    rutent_contracts::core_internal::Role::Provider,
                ),
                Some(about),
            )
            .map_err(|why| match why {
                Unappended::Append(failure) => NotTaken::Append(failure),
                Unappended::Unrecordable => NotTaken::Unreadable,
            })?;
            let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
            self.mover.statements.insert(slot.clone(), Step::new(entry));
        }
        let step = self
            .mover
            .statements
            .get_mut(&slot)
            .ok_or(NotTaken::NoMove)?;
        let receipt = step.append_stated(parts.log)?;
        if is_receipt_of(&receipt, &step.entry) {
            return Err(NotTaken::Unattributable);
        }
        // The reserve's own word that the start failed or was refused ends the flight: no start is written on it.
        if failed && let Some(Kept::Reserve(flight)) = self.mover.kept.get_mut(&key(effect)) {
            flight.failed = true;
        }
        Ok(super::Stated {
            receipt,
            outcome: failed.then_some(Resolved::Failed),
            refused: false,
        })
    }
}

/// Whether `body`, a signed result, is `provider`'s own word that its start failed or was refused. Only that: an
/// answer that says anything else is read by the transport call's own check (`check_hand_on_start_answer`), so a
/// statement frees nothing and never counts as a start.
fn says_failed(body: &serde_json::Value, provider: &str) -> bool {
    body["maker"] == provider
        && matches!(
            body["statement"]["outcome"]["status"].as_str(),
            Some("failed" | "refused")
        )
}

impl super::Mover {
    /// What the done reserve hand-on `effect` rests on: once its answer is on record attributed, the linked order's
    /// start is written from it (`HandOn::prove_reserve_start`). `None` for anything else.
    pub fn reserved(&self, effect: &Receipt) -> Option<Reserved<'_>> {
        let Some(Kept::Reserve(flight)) = self.kept.get(&key(effect)) else {
            return None;
        };
        if flight.verdict != Some(Resolved::Done) || flight.uncarried || flight.failed {
            return None;
        }
        Some(Reserved {
            linked: &flight.ask.to_order,
            part: &flight.part,
            reserve: &flight.provider,
            node: &flight.ask.node,
            from: &flight.ask.from_order,
            into: &flight.into_receipt,
            record: flight.statement.as_ref()?,
            publisher: &flight.publisher,
            route: &flight.route,
            account: flight.ask.account.as_deref(),
        })
    }
}

impl Delivering<'_> {
    /// Holds the hand-on to Core's records before the reserve is asked anything: `None` where a guard refuses, and
    /// the log is left as it was (design note 8.3.3).
    pub(super) fn plan_reserve(
        &self,
        parts: &mut Parts<'_>,
        carrying: &Carrying<'_>,
        effect: &Effect,
    ) -> Option<ReserveFlight> {
        let (facts, flight) = self.facts_of(parts, carrying, effect)?;
        facts.plan().ok()?;
        let mut flight = flight?;
        flight.ask.transaction = parts.fresh.id();
        Some(flight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> Id {
        Id::new(text).expect("an id")
    }

    fn live() -> LiveEntry {
        LiveEntry {
            owner: "reserve-a".into(),
            address: "addr-1".into(),
            asset: "USD".into(),
        }
    }

    fn made(node: &str, address: &str, holder: serde_json::Value) -> Held {
        serde_json::from_value(serde_json::json!({
            "node": node,
            "address": address,
            "holder": holder,
        }))
        .expect("a held_at")
    }

    fn reserve_holder(owner: &str) -> serde_json::Value {
        serde_json::json!({ "kind": "reserve", "owner": owner, "publisher": "pub-a" })
    }

    fn held(holder: serde_json::Value) -> Held {
        made("node-1", "addr-1", holder)
    }

    fn owned() -> serde_json::Value {
        reserve_holder("reserve-a")
    }

    /// The facts of a hand-on every guard holds for, at a declared private node.
    fn private() -> Facts {
        Facts {
            lent: true,
            resting_node: Some("node-1".into()),
            asset_and_amount_as_decided: true,
            tied: true,
            into_settled: true,
            nothing_after: true,
            publisher_of_node: Some("pub-a".into()),
            publisher_of_by: Some("pub-a".into()),
            by_declares_node: true,
            linked_unfollowed: true,
            route_of_one_part: true,
            first_segment_ok: true,
            accepted: true,
            handles: true,
            buildable: true,
            by: "reserve-a".into(),
            node: "node-1".into(),
            ..Facts::default()
        }
    }

    /// The facts of a hand-on every guard holds for, at a public node the reserve's own holding account is at.
    fn public() -> Facts {
        Facts {
            publisher_of_node: None,
            by_declares_node: false,
            kept: Some(held(owned())),
            live: Some(live()),
            declared: Some(("addr-1".into(), "USD".into())),
            logged: Some(held(owned())),
            ..private()
        }
    }

    fn refused(facts: Facts, guard: Guard) {
        assert_eq!(facts.plan(), Err(guard));
    }

    // verifies: REQ-ORD-40
    #[test]
    fn every_guard_holds_for_a_good_hand_on_at_either_kind_of_node() {
        assert_eq!(private().plan(), Ok(Kind::Private));
        assert_eq!(public().plan(), Ok(Kind::PublicReserveOwned));
    }

    // verifies: REQ-ORD-40
    #[test]
    fn reserve_arm_without_ports_fails() {
        refused(
            Facts {
                lent: false,
                ..private()
            },
            Guard::G1,
        );
    }

    // verifies: REQ-ORD-40
    #[test]
    fn reserve_hand_on_of_value_moved_on_fails() {
        refused(
            Facts {
                resting_node: None,
                ..private()
            },
            Guard::G2,
        );
        refused(
            Facts {
                asset_and_amount_as_decided: false,
                ..private()
            },
            Guard::G2,
        );
    }

    // verifies: REQ-ORD-40
    #[test]
    fn reserve_hand_on_by_a_reserve_the_value_was_not_handed_to_is_refused() {
        refused(
            Facts {
                tied: false,
                ..private()
            },
            Guard::G3,
        );
    }

    // verifies: REQ-ORD-40
    #[test]
    fn reserve_hand_on_without_a_settled_into_segment_in_the_log_fails() {
        refused(
            Facts {
                into_settled: false,
                ..private()
            },
            Guard::G4,
        );
        refused(
            Facts {
                nothing_after: false,
                ..private()
            },
            Guard::G4,
        );
    }

    /// An operator-held node, or one whose into-segment has any landing at all (owed, unconfirmed or placed), is the
    /// wallet's: the reserve arm refuses it, whichever register says so.
    // verifies: REQ-ORD-40
    #[test]
    fn reserve_hand_on_at_an_operator_held_node_is_the_wallets_and_refused() {
        for facts in [
            Facts {
                wallet_holder: true,
                ..private()
            },
            Facts {
                catalogue_operator: true,
                ..private()
            },
            Facts {
                kept: Some(held(
                    serde_json::json!({ "kind": "operator", "reference": "wallet-1" }),
                )),
                ..private()
            },
            Facts {
                landing_known: true,
                ..private()
            },
            Facts {
                landing_known: true,
                ..public()
            },
        ] {
            refused(facts, Guard::G5);
        }
    }

    /// Only a declared private node of the reserve's publisher, or a public node the reserve's own holding account is
    /// at, is a start's node.
    // verifies: REQ-ORD-40, REQ-CAT-17
    #[test]
    fn reserve_hand_on_at_a_node_that_is_neither_kind_is_refused() {
        // Private: another publisher's node, or one the reserve doesn't declare.
        refused(
            Facts {
                publisher_of_by: Some("pub-b".into()),
                ..private()
            },
            Guard::G6,
        );
        refused(
            Facts {
                by_declares_node: false,
                ..private()
            },
            Guard::G6,
        );
        // Public: no kept holder, another owner's, an operator module's reserve, or another live entry's owner.
        refused(
            Facts {
                kept: None,
                ..public()
            },
            Guard::G6,
        );
        refused(
            Facts {
                kept: Some(held(reserve_holder("reserve-b"))),
                ..public()
            },
            Guard::G6,
        );
        refused(
            Facts {
                publisher_of_by: None,
                ..public()
            },
            Guard::G6,
        );
        refused(
            Facts {
                live: Some(LiveEntry {
                    owner: "reserve-b".into(),
                    ..live()
                }),
                ..public()
            },
            Guard::G6,
        );
    }

    // verifies: REQ-ORD-43
    #[test]
    fn reserve_hand_on_to_a_linked_order_core_follows_or_holds_no_route_of_is_refused() {
        refused(
            Facts {
                linked_unfollowed: false,
                ..private()
            },
            Guard::G7,
        );
        refused(
            Facts {
                route_of_one_part: false,
                ..private()
            },
            Guard::G7,
        );
    }

    // verifies: REQ-ORD-43
    #[test]
    fn reserve_hand_on_whose_first_segment_is_not_the_reserves_move_is_refused() {
        refused(
            Facts {
                first_segment_ok: false,
                ..private()
            },
            Guard::G8,
        );
    }

    // verifies: REQ-ORD-34, REQ-ORD-43
    #[test]
    fn reserve_hand_on_the_customer_did_not_accept_is_refused() {
        refused(
            Facts {
                accepted: false,
                ..private()
            },
            Guard::G9,
        );
    }

    // verifies: REQ-MDL-8
    #[test]
    fn reserve_that_doesnt_handle_hand_on_start_is_never_asked() {
        refused(
            Facts {
                handles: false,
                ..private()
            },
            Guard::G10,
        );
    }

    // verifies: REQ-ORD-40
    #[test]
    fn second_start_of_a_linked_order_or_a_resting_value_fails() {
        refused(
            Facts {
                started_before: true,
                ..private()
            },
            Guard::G11,
        );
    }

    // verifies: REQ-ORD-40
    #[test]
    fn reserve_hand_on_with_a_field_that_cannot_be_built_is_refused() {
        refused(
            Facts {
                buildable: false,
                ..private()
            },
            Guard::G12,
        );
    }

    /// The owner dropped its declaration, changed it, or another provider claims its address: refused, though the
    /// log and the operator's entry still name it.
    // verifies: REQ-CAT-23
    #[test]
    fn reserve_hand_on_after_the_owner_drops_its_declaration_fails() {
        refused(
            Facts {
                declared: None,
                ..public()
            },
            Guard::G13,
        );
        refused(
            Facts {
                declared: Some(("addr-2".into(), "USD".into())),
                ..public()
            },
            Guard::G13,
        );
        refused(
            Facts {
                address_elsewhere: true,
                ..public()
            },
            Guard::G13,
        );
    }

    /// A public node's address is held to the log's own Core-checked record of the segment: none kept, a movement to
    /// another address, or an entry changed since the settlement refuse.
    // verifies: REQ-CAT-23, INV-5
    #[test]
    fn reserve_hand_on_whose_into_segment_closed_elsewhere_fails() {
        // No public movement kept: the settlement was graded a statement, or tied no movement.
        refused(
            Facts {
                logged: None,
                ..public()
            },
            Guard::G14,
        );
        // A movement to another address.
        refused(
            Facts {
                logged: Some(made("node-1", "addr-9", owned())),
                ..public()
            },
            Guard::G14,
        );
        // The entry changed after the settlement.
        refused(
            Facts {
                live: Some(LiveEntry {
                    address: "addr-2".into(),
                    ..live()
                }),
                declared: Some(("addr-2".into(), "USD".into())),
                ..public()
            },
            Guard::G14,
        );
        // Another node, or another owner's.
        refused(
            Facts {
                logged: Some(made("node-2", "addr-1", owned())),
                ..public()
            },
            Guard::G14,
        );
    }

    /// Guards G13 and G14 are the public node's alone: a private node's hand-on holds with neither.
    // verifies: REQ-ORD-40
    #[test]
    fn a_private_node_needs_neither_the_live_entry_nor_the_logged_address() {
        let facts = Facts {
            declared: None,
            logged: None,
            address_elsewhere: true,
            ..private()
        };
        assert_eq!(facts.plan(), Ok(Kind::Private));
    }

    /// A fake reserve: answers what it is told, and counts how often it was asked.
    struct Fake {
        asked: usize,
        shows: bool,
        answer: Option<Result<ReserveStarted, ReserveStartError>>,
    }

    impl ReserveStarts for Fake {
        fn handles(&self, _: &str) -> bool {
            true
        }

        fn ask(
            &mut self,
            ask: &HandOnStartAsk,
            shown: &mut ShowStart<'_>,
        ) -> Result<ReserveStarted, ReserveStartError> {
            self.asked += 1;
            if self.shows && !shown(&ask.transaction, b"{}") {
                return Err(ReserveStartError::NotShown);
            }
            self.answer
                .take()
                .unwrap_or(Err(ReserveStartError::NoAnswer))
        }
    }

    fn ask() -> HandOnStartAsk {
        HandOnStartAsk {
            transaction: id("tx-1"),
            provider: id("reserve-a"),
            node: id("node-1"),
            asset: "USD".into(),
            amount: PositiveAmount::new("500").expect("an amount"),
            from_order: id("ord-1"),
            into: id("p1-s1"),
            to_order: id("ord-2"),
            first_segment: "p1-s1-of-2".into(),
            account: None,
        }
    }

    fn started() -> ReserveStarted {
        ReserveStarted {
            reserve: "reserve-a".into(),
            node: "node-1".into(),
            asset: "USD".into(),
            amount: 500,
            from_order: "ord-1".into(),
            into: "p1-s1".into(),
            to_order: "ord-2".into(),
            reference: "ref-1".into(),
            transaction: "tx-1".into(),
            answer: b"signed".to_vec(),
        }
    }

    /// The verdict table of design note 8.3.4, row by row.
    // verifies: REQ-ORD-1, INV-2
    #[test]
    fn the_verdict_of_each_answer_is_the_design_notes_table() {
        let done = |r: Result<ReserveStarted, ReserveStartError>, sent, unavailable| {
            ended(&ask(), &r, sent, unavailable)
        };
        let verdict = |v| Ended::Verdict(v);
        // `started`, matching the question: done.
        assert_eq!(done(Ok(started()), true, false), verdict(Resolved::Done));
        // `started` for anything else than was asked: unknown, never a start.
        for changed in [
            ReserveStarted {
                reserve: "reserve-b".into(),
                ..started()
            },
            ReserveStarted {
                node: "node-2".into(),
                ..started()
            },
            ReserveStarted {
                asset: "EUR".into(),
                ..started()
            },
            ReserveStarted {
                amount: 499,
                ..started()
            },
            ReserveStarted {
                from_order: "ord-9".into(),
                ..started()
            },
            ReserveStarted {
                into: "p9-s9".into(),
                ..started()
            },
            ReserveStarted {
                to_order: "ord-9".into(),
                ..started()
            },
            ReserveStarted {
                transaction: "tx-9".into(),
                ..started()
            },
            ReserveStarted {
                reference: String::new(),
                ..started()
            },
        ] {
            assert_eq!(done(Ok(changed), true, false), verdict(Resolved::Unknown));
        }
        // An attributed refusal: failed.
        let refusal = ReserveStartError::Refused {
            class: RefusalClass::NotHeld,
            answer: b"refused".to_vec(),
        };
        assert_eq!(done(Err(refusal), true, false), verdict(Resolved::Failed));
        // The platform's refusal proves nothing passed out only where it says so.
        assert_eq!(
            done(
                Err(ReserveStartError::NothingPassedOut(
                    PlatformRefusal::Unavailable
                )),
                true,
                false
            ),
            verdict(Resolved::Failed)
        );
        assert_eq!(
            done(
                Err(ReserveStartError::NothingPassedOut(
                    PlatformRefusal::OutcomeUnknown
                )),
                true,
                false
            ),
            verdict(Resolved::Unknown)
        );
        // No answer, one that doesn't match, or one Core can't tie: unknown.
        assert_eq!(
            done(Err(ReserveStartError::NoAnswer), true, false),
            verdict(Resolved::Unknown)
        );
        assert_eq!(
            done(
                Err(ReserveStartError::Mismatch { answer: Vec::new() }),
                true,
                false
            ),
            verdict(Resolved::Unknown)
        );
        // The question never reached the log attributed: nothing was handed over, failed; or retried where the log
        // couldn't take it now.
        assert_eq!(
            done(Err(ReserveStartError::NotShown), false, false),
            verdict(Resolved::Failed)
        );
        assert_eq!(
            done(Err(ReserveStartError::NotShown), false, true),
            Ended::Retry
        );
    }

    fn flight() -> ReserveFlight {
        ReserveFlight {
            provider: id("reserve-a"),
            began: crate::segments::Began {
                at: crate::snapshot::Reading::at(0).floor(),
                versions: rutent_contracts::provider_role::ProtocolVersions::only("1.0.0"),
            },
            ask: ask(),
            part: id("p1"),
            route: AcceptedRoute {
                order: id("ord-2"),
                decision_record: id("rec-2"),
                acceptance: id("acc-2"),
                plan: Vec::new(),
            },
            into_receipt: serde_json::from_value(serde_json::json!({
                "log": "log-main",
                "index": 1,
                "entry": { "algorithm": "sha-256", "value": "00".repeat(32) },
            }))
            .expect("a receipt"),
            publisher: id("pub-a"),
            question: None,
            asked: false,
            verdict: None,
            started: None,
            answer: None,
            statement: None,
            failed: false,
            drains: Vec::new(),
            uncarried: false,
        }
    }

    /// The flight asks the reserve once; a call made again, answered or not, never asks it again. One whose
    /// question was handed over and whose answer was never kept is unknown for good.
    // verifies: INV-8
    #[test]
    fn the_flight_asks_the_reserve_once_and_a_retry_never_asks_again() {
        let mut fake = Fake {
            asked: 0,
            shows: true,
            answer: Some(Ok(started())),
        };
        let mut flight = flight();
        let unavailable = std::cell::Cell::new(false);
        let mut recorded = |_: &Id, _: &[u8]| true;
        ask_once(&mut flight, &mut fake, &mut recorded, &unavailable).expect("asked");
        assert_eq!(flight.verdict, Some(Resolved::Done));
        assert!(flight.asked);
        ask_once(&mut flight, &mut fake, &mut recorded, &unavailable).expect("kept");
        assert_eq!(fake.asked, 1, "asked once");
        // A flight that stopped after the question was handed over, before its verdict was kept, is unknown.
        let mut stopped = self::flight();
        stopped.asked = true;
        ask_once(&mut stopped, &mut fake, &mut recorded, &unavailable).expect("kept");
        assert_eq!(stopped.verdict, Some(Resolved::Unknown));
        assert_eq!(fake.asked, 1, "never asked again");
    }

    /// A flight that failed has its `failed` flag set, so no start is written from it; so does the reserve's own
    /// word, in a statement Core took, that the start failed or was refused, and no other maker's or other status.
    // verifies: REQ-ORD-40, INV-2
    #[test]
    fn a_failed_flight_is_marked_failed_and_so_is_the_reserves_word_that_it_failed() {
        for (answer, expected) in [
            (
                Err(ReserveStartError::Refused {
                    class: RefusalClass::NotHeld,
                    answer: b"no".to_vec(),
                }),
                true,
            ),
            (
                Err(ReserveStartError::NothingPassedOut(
                    PlatformRefusal::Unavailable,
                )),
                true,
            ),
            (Ok(started()), false),
            (Err(ReserveStartError::NoAnswer), false),
        ] {
            let mut fake = Fake {
                asked: 0,
                shows: true,
                answer: Some(answer.clone()),
            };
            let mut flight = flight();
            let unavailable = std::cell::Cell::new(false);
            let mut recorded = |_: &Id, _: &[u8]| true;
            ask_once(&mut flight, &mut fake, &mut recorded, &unavailable).expect("asked");
            assert_eq!(flight.failed, expected, "{answer:?}");
        }
        let said = |maker: &str, status: &str| {
            says_failed(
                &serde_json::json!({ "maker": maker, "statement": { "outcome": { "status": status } } }),
                "reserve-a",
            )
        };
        assert!(said("reserve-a", "failed"));
        assert!(said("reserve-a", "refused"));
        assert!(!said("reserve-a", "succeeded"));
        assert!(!said("reserve-a", "unknown"));
        assert!(
            !said("another", "failed"),
            "another maker's word is not the reserve's"
        );
    }

    /// A question handed over whose answer was lost, or never came, is unknown for good: the reserve may hold the
    /// start, so it is kept unknown and never asked again, whatever it would answer a second time.
    // verifies: INV-2, INV-8
    #[test]
    fn a_question_handed_over_whose_answer_is_lost_is_unknown_and_never_asked_again() {
        for lost in [
            ReserveStartError::NoAnswer,
            ReserveStartError::Mismatch {
                answer: b"not the answer".to_vec(),
            },
            ReserveStartError::NothingPassedOut(PlatformRefusal::DuplicateTransaction),
        ] {
            let mut fake = Fake {
                asked: 0,
                shows: true,
                answer: Some(Err(lost.clone())),
            };
            let mut flight = flight();
            let unavailable = std::cell::Cell::new(false);
            let mut recorded = |_: &Id, _: &[u8]| true;
            ask_once(&mut flight, &mut fake, &mut recorded, &unavailable).expect("asked");
            assert!(flight.asked, "{lost:?}");
            assert_eq!(flight.verdict, Some(Resolved::Unknown), "{lost:?}");
            fake.answer = Some(Ok(started()));
            ask_once(&mut flight, &mut fake, &mut recorded, &unavailable).expect("kept");
            assert_eq!(fake.asked, 1, "never asked again: {lost:?}");
            assert_eq!(flight.verdict, Some(Resolved::Unknown));
        }
    }

    /// A question the log doesn't record attributed is never shown to the reserve: it isn't handed anything, and the
    /// move fails.
    // verifies: REQ-MDL-8
    #[test]
    fn a_question_the_log_did_not_record_is_not_handed_over() {
        let mut fake = Fake {
            asked: 0,
            shows: true,
            answer: Some(Ok(started())),
        };
        let mut flight = flight();
        let unavailable = std::cell::Cell::new(false);
        let mut not_recorded = |_: &Id, _: &[u8]| false;
        ask_once(&mut flight, &mut fake, &mut not_recorded, &unavailable).expect("answered");
        assert!(!flight.asked);
        assert_eq!(flight.verdict, Some(Resolved::Failed));
    }

    /// The reserve arm reaches the reserve only through [`ReserveStarts`], and reads no holding balance: its source
    /// names none of the readers of one (design note 8.2.5).
    // verifies: INV-1
    #[test]
    fn reserve_hand_on_reads_no_holding_balance() {
        let source = include_str!("reserve.rs");
        let code = source
            .split("#[cfg(test)]")
            .next()
            .expect("the code")
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for name in [
            "HoldingBalance",
            "BalanceVerification",
            "Holdings",
            "Wallets",
            "restore",
            "balance_of",
        ] {
            assert!(!code.contains(name), "the reserve arm names {name}");
        }
    }
}
