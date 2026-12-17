//! A part's standing as this log's inputs show it: the one reading the citation table's part rows share, so each row
//! reads where a part stands the same way (`T-020-01`, `T-020-10`, `T-020-11`).
//!
//! The reading is the state machine's own: each of the order's inputs goes, in the log's order, through the
//! state-machine contract's one transition ([`rules::transition`](crate::state_machine::rules::transition)), the
//! very function `CMP-STM` steps by. An input those rules don't take (one `CMP-STM` would answer not applicable)
//! is one the log refuses ([`state_machine_takes`]), so an admitted log holds only inputs the state machine took,
//! and what a row reads of a part is what the state machine holds. The differential oracle in `CMP-STM`'s tests
//! holds the two to each other. A stuck resolution's move counts once its result is `done`, which the state machine
//! doesn't see.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};

use super::relations::History;
use super::types::{
    Action, Entry, OrderRefusalClass, Outcome as EntryOutcome, VerifiedEntry, What,
};
use crate::state_machine::rules::open;
use crate::state_machine::{
    Observed, OperationKind, Order, OrderState, Outcome, Part, RecordedInput, SegmentState,
};

/// The inner node where the value of `part` of `order` rests by `history` (`T-021-16`): the state machine's
/// [`value_at`](crate::state_machine::value_at) of the part as the log's taken inputs leave it, the start of its first
/// segment that hasn't settled. `None` where its value is in flight, still outside the book, delivered, or rests at an
/// outer node, and where the history holds no taken input of the part. A stuck decide step's `held_at` names this node
/// (`stuck-decide-held-at-is-a-held-node`), policy asks the register of holding accounts for it alone, and
/// orchestration reads it the same way.
pub fn resting_node(order: &str, part: &str, history: &History) -> Option<String> {
    let standing = standing(order, part, history)?;
    match &crate::state_machine::value_at(&standing.part)?.node {
        crate::provider_role::NodeRef::Inner(node) => Some(node.clone()),
        crate::provider_role::NodeRef::Outer(_) => None,
    }
}

/// Whether `by` is a holder `order` involves by what `history` holds, a decide step's or a resolution's mover aside
/// (`T-021-16`): its origin reserve, which an acceptance of the order names; a provider of a segment on a route the
/// log gave it, chosen, recalculated or with its destination changed; the reserve of an arrival held against it; or a
/// holding withdrawal's holder of it or of the order it was handed on from, or a reserve start's reserve of either.
/// Never by a decide step's or a `resolve_stuck` effect's mover, so a provider no other entry ties to the order never
/// becomes one by being named a mover; nor by another order's route.
///
/// The one reading of it (`T-020-55`): the log's (`stuck-decide-held-at-is-a-held-node`, the narrowed party rule),
/// policy's (R-MOVER, core-authz's `stuck`) and orchestration's port of the log's party reading (core-orch's
/// `stuck::party`) each call this. Only entries the log holds as `observed` count, which every kind it reads is, by
/// [`What::allows`](super::What::allows)' table: the guard changes nothing on a checked history, and keeps an entry of
/// another outcome from tying anyone.
pub fn holder_of_the_order(
    order: &crate::router_api::Id,
    by: &crate::router_api::Id,
    history: &History,
) -> bool {
    history.iter().any(|(_, e)| {
        let Some(v) = verified(e).filter(|v| v.outcome == EntryOutcome::Observed {}) else {
            return false;
        };
        match &v.what {
            What::Acceptance {
                order: o,
                origin_reserve,
                ..
            } => o == order && origin_reserve == by,
            What::Input { input } if input.subject.order.as_str() == order.as_str() => {
                super::relations::route_segments(&input.observed)
                    .iter()
                    .any(|s| s.provider.as_str() == by.as_str())
            }
            What::Arrival {
                reserve,
                order: Some(o),
                ..
            } => o == order && reserve == by,
            What::HoldingWithdrawal {
                order: o,
                handed_on_from,
                holder,
                ..
            } => (o == order || handed_on_from == order) && holder == by,
            What::ReserveStart {
                order: o,
                handed_on_from,
                reserve,
                ..
            } => (o == order || handed_on_from == order) && reserve == by,
            _ => false,
        }
    })
}

/// Where a part stands after a history.
pub(crate) struct Standing {
    /// The part, as the state machine holds it.
    pub part: Part,
    /// The index in the history of the entry that put the part where it stands: the input that moved it to its
    /// state, or the `done` result of its stuck resolution.
    pub since: usize,
    /// Whether a stuck resolution's move for the part has a `done` result: the part is resolved.
    pub resolved: bool,
    /// Every segment the part ever had, retired ones included, with its kind and its last state.
    pub segments: BTreeMap<String, (OperationKind, SegmentState)>,
}

impl Standing {
    /// Whether the part has ended (`REQ-STM-6`), or was resolved while stuck, its value moved on its resolution.
    pub fn ended(&self) -> bool {
        self.resolved || crate::state_machine::rules::is_ended(self.part.state)
    }

    /// Whether the part is held: waiting for the customer or stuck, where no provider starts on it.
    pub fn held(&self) -> bool {
        matches!(
            self.part.state,
            OrderState::WaitingForCustomer | OrderState::Stuck
        )
    }

    /// Whether `segment` failed with its reversal owed: a withdrawal, a route or an exchange whose value may sit
    /// with its provider until the reversal completes, a dispute (`INV-3`, `REQ-ORD-3`).
    pub fn reversal_owed(&self, segment: &str) -> bool {
        matches!(
            self.segments.get(segment),
            Some((kind, SegmentState::FailedReversalOwed)) if *kind != OperationKind::Deposit
        )
    }

    /// Whether the part's value has left `segment`: it settled, was reversed, or is a deposit that failed, which
    /// leaves the value where it was (`INV-2`, `REQ-ORD-43`).
    pub fn released(&self, segment: &str) -> bool {
        matches!(
            self.segments.get(segment),
            Some((_, SegmentState::Settled | SegmentState::ReversalComplete))
                | Some((OperationKind::Deposit, SegmentState::FailedReversalOwed))
        )
    }
}

fn verified(entry: &Entry) -> Option<&VerifiedEntry> {
    match entry {
        Entry::Verified(v) => Some(v),
        Entry::Stated(_) => None,
    }
}

fn input(entry: &VerifiedEntry) -> Option<&RecordedInput> {
    match &entry.what {
        What::Input { input } => Some(input),
        _ => None,
    }
}

/// One transition: `input` on `order`, by the state-machine contract's own `rules::transition`, as `CMP-STM` steps.
pub(crate) fn step(order: &Order, input: &RecordedInput) -> Order {
    crate::state_machine::rules::transition(order, input)
}

/// Whether the state machine takes `outcome`: it applied the input, or recorded it late or as a repeat.
fn taken(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Applied {} | Outcome::Late {} | Outcome::Repeat {}
    )
}

/// The order `order` after the inputs of `history` the state machine took, with the index of each entry that
/// changed it, or `None` before its route is chosen.
fn order_after(order: &str, history: &History) -> Option<Order> {
    let mut current: Option<Order> = None;
    for (_, entry) in history {
        let Some(input) = verified(entry).and_then(input) else {
            continue;
        };
        if input.subject.order.as_str() != order {
            continue;
        }
        current = match current {
            None => open(input),
            Some(state) => {
                let next = step(&state, input);
                Some(if taken(&next.last_input.outcome) {
                    next
                } else {
                    state
                })
            }
        };
    }
    current
}

/// The input an entry records, and whether the log took it: an `input`'s, taken, or an `input_not_taken`'s, kept as
/// refused. Both hold their record id (the host recorded them).
fn recorded(entry: &Entry) -> Option<(&RecordedInput, bool)> {
    match verified(entry).map(|v| &v.what) {
        Some(What::Input { input }) => Some((input, true)),
        Some(What::InputNotTaken { input, .. }) => Some((input, false)),
        _ => None,
    }
}

/// Why `input` isn't taken after `history`, or `None` where it is: the host's refusal of a reused record id, or the
/// state machine's not-applicable reason.
pub(crate) fn not_taken(
    history: &History,
    input: &RecordedInput,
) -> Option<super::types::NotTaken> {
    if state_machine_takes(history, input) {
        return None;
    }
    let reused = history.iter().any(|(_, e)| {
        recorded(e)
            .is_some_and(|(earlier, _)| earlier.record_id == input.record_id && earlier != input)
    });
    if reused {
        return Some(super::types::NotTaken::RecordIdReused {});
    }
    // The same input as one refused before: the host hands back the refusal it recorded (the host contract's
    // exactly-once), so only an identical trace follows it.
    let refusal = history
        .iter()
        .find_map(|(_, e)| match verified(e).map(|v| &v.what) {
            Some(What::InputNotTaken {
                input: earlier,
                reason,
            }) if earlier == input => Some(*reason),
            _ => None,
        });
    if refusal.is_some() {
        return refusal;
    }
    match order_after(input.subject.order.as_str(), history) {
        Some(order) => match step(&order, input).last_input.outcome {
            Outcome::NotApplicable { reason } => {
                Some(super::types::NotTaken::NotApplicable { reason })
            }
            _ => Some(super::types::NotTaken::NotApplicable {
                reason: crate::state_machine::NotApplicableReason::NotFromThisState,
            }),
        },
        // A route that opens no valid order.
        None => Some(super::types::NotTaken::NotApplicable {
            reason: crate::state_machine::NotApplicableReason::NotFromThisState,
        }),
    }
}

/// Whether the state machine takes `input` after `history`: the log admits a state-machine input only where it
/// does (`input-is-one-the-state-machine-takes`). An input before its order's route is recorded with no state, as
/// the host contract records it, and taken; a `route_chosen` is taken where it opens a valid order.
pub fn state_machine_takes(history: &History, input: &RecordedInput) -> bool {
    // One record id names one content, in the whole log (the host contract's exactly-once, `RecordIdReused`), a
    // refused input's kept in `input_not_taken` too: an input under a record id an earlier taken input holds is that
    // input sent again, or refused; under a refused input's, it is never taken, the same input again included,
    // since the host hands back the refusal it recorded (the host contract's README).
    if let Some((earlier, taken)) = history
        .iter()
        .filter_map(|(_, e)| recorded(e))
        .find(|(earlier, _)| earlier.record_id == input.record_id)
    {
        return taken && earlier == input;
    }
    match order_after(input.subject.order.as_str(), history) {
        None => !matches!(input.observed, Observed::RouteChosen { .. }) || open(input).is_some(),
        Some(order) => match step(&order, input).last_input.outcome {
            // A repeat is the same input sent again: another input under a used record id is the host contract's
            // refusal, never a repeat.
            Outcome::Repeat {} => history.iter().any(|(_, e)| {
                matches!(verified(e).map(|v| &v.what), Some(What::Input { input: earlier })
                    if earlier.record_id == input.record_id && earlier == input)
            }),
            outcome => taken(&outcome),
        },
    }
}

/// The part of `order` a stuck decision of `history` names, by the request and decision `carries` names.
pub(crate) fn decided_part<'a>(
    order: &str,
    carries: &super::types::Decided,
    history: &'a History,
) -> Option<&'a str> {
    history.iter().find_map(|(_, e)| match &verified(e)?.what {
        What::StuckDecide {
            request, decision, ..
        } if request.order.as_str() == order
            && request.request == carries.request
            && *decision == carries.decision =>
        {
            Some(request.part.as_str())
        }
        _ => None,
    })
}

/// Whether `entry` is the `done` result of a stuck resolution's move for `part` of `order`.
fn resolves(entry: &VerifiedEntry, order: &str, part: &str, history: &History) -> bool {
    let (What::Result { effect }, EntryOutcome::Done {}) = (&entry.what, &entry.outcome) else {
        return false;
    };
    history.iter().any(|(r, e)| {
        r == effect
            && verified(e).is_some_and(|v| match &v.what {
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            order: o,
                            carries_out,
                            ..
                        },
                    ..
                } => o.as_str() == order && decided_part(order, carries_out, history) == Some(part),
                _ => false,
            })
    })
}

/// Where `part` of `order` stands after `history`, or `None` if no `route_chosen` of the order planned it.
pub(crate) fn standing(order: &str, part: &str, history: &History) -> Option<Standing> {
    let mut current: Option<Order> = None;
    let mut standing: Option<Standing> = None;
    for (index, (_, entry)) in history.iter().enumerate() {
        let Some(entry) = verified(entry) else {
            continue;
        };
        let Some(input) = input(entry) else {
            if let Some(s) = &mut standing
                && !s.resolved
                && resolves(entry, order, part, history)
            {
                s.resolved = true;
                s.since = index;
            }
            continue;
        };
        if input.subject.order.as_str() != order {
            continue;
        }
        let next = match &current {
            None => open(input),
            Some(state) => {
                let next = step(state, input);
                if !taken(&next.last_input.outcome) {
                    continue;
                }
                Some(next)
            }
        };
        let Some(next) = next else {
            continue;
        };
        if let Some(now) = next.parts.iter().find(|p| p.part_id.as_str() == part) {
            let s = standing.get_or_insert_with(|| Standing {
                part: now.clone(),
                since: index,
                resolved: false,
                segments: BTreeMap::new(),
            });
            if s.part.state != now.state {
                s.since = index;
            }
            s.part = now.clone();
            for segment in &now.segments {
                s.segments.insert(
                    segment.segment_id.as_str().to_string(),
                    (segment.kind, segment.state),
                );
            }
        }
        current = Some(next);
    }
    standing
}

/// How long a part the route guard refuses, with nothing moved, is waited on, where no quote's validity names a longer
/// or shorter wait: fifteen minutes.
pub const REFUSED_UNMOVED_WAIT_SECONDS: i128 = 15 * 60;

/// Whether `order` is one Core may end for want of a route its guard lets through, by what `history` holds, at `at`
/// (`REQ-ORD-12`, `REQ-ORD-4`; `REQ-ORD-2` and `INV-4` forbid a route from where no value is evidenced): all three of
///
/// 1. the route guard's own refusal of the order is logged (an `order_refusal` of the class `no_route_right_now`: a
///    refusal of another class, at intake, at an automatic deposit's filing, at a hand-on or at a destination whose
///    owner changed, starts no wait);
/// 2. the wait is over: the first such refusal after the order's latest acceptance (or route chosen) is older, by the log's time, than the validity of the quote shown,
///    where the log records one (a shown quote's `awaiting.valid_until` less the time it was shown), else
///    [`REFUSED_UNMOVED_WAIT_SECONDS`];
/// 3. the log holds no entry that places value with the order, answered or not (`places_value`, below). A withdrawal logged
///    and not answered may have sent value, and value held is `REQ-ORD-43`'s, the customer's choice, never an end here.
///
/// It reads the log's own time and nothing in memory, so a restart, or a refusal the host repeats, changes nothing. The
/// one place the wait is counted: Core asks it before asking policy, and policy's own source answers by it.
pub fn refused_and_unmoved_past_its_wait(
    order: &crate::router_api::Id,
    at: &crate::router_api::Timestamp,
    history: &History,
) -> bool {
    let ours = |name: &str| name == order.as_str();
    let mut first_refused = None;
    let mut shown: Option<(i128, Option<i128>)> = None;
    for (_, entry) in history {
        let Entry::Verified(v) = entry else { continue };
        if places_value(&v.what, &ours) {
            return false;
        }
        match &v.what {
            // The order's acceptance, or the route chosen for it, starts it over: a refusal from before (at intake, before the
            // customer accepted) is history, and the wait counts from the first guard refusal after the latest of them.
            What::Acceptance {
                order: accepted, ..
            } if ours(accepted.as_str()) => {
                first_refused = None;
            }
            What::Input { input }
                if ours(input.subject.order.as_str())
                    && matches!(
                        input.observed,
                        crate::state_machine::Observed::RouteChosen { .. }
                    ) =>
            {
                first_refused = None;
            }
            What::OrderRefusal {
                order: Some(refused),
                class: OrderRefusalClass::NoRouteRightNow,
                ..
            } if ours(refused.as_str()) && first_refused.is_none() => {
                first_refused = Some(v.when.at.unix_nanos());
            }
            What::Shown {
                order: shown_of,
                awaiting: Some(awaiting),
                ..
            } if ours(shown_of.as_str()) => {
                shown = Some((
                    v.when.at.unix_nanos(),
                    awaiting.valid_until.as_ref().map(|t| t.unix_nanos()),
                ));
            }
            _ => {}
        }
    }
    let Some(first) = first_refused else {
        return false;
    };
    let wait = match shown {
        Some((shown_at, Some(valid_until))) if valid_until > shown_at => valid_until - shown_at,
        _ => REFUSED_UNMOVED_WAIT_SECONDS * 1_000_000_000,
    };
    at.unix_nanos() - first >= wait
}

/// Whether `what` places value with an order `ours` names, or may have: the one list every entry kind that names an
/// order is settled on, so that none is forgotten (each match below has no wildcard: a new kind must be decided here).
///
/// **Places value** (the order is never ended by Core): an effect that moves value, asks a reversal, refiles an arrival,
/// repeats a call, releases a held order or resolves a stuck part; an `arrival` naming the order (a deposit opened it, or
/// filed value to it); a `refiling`; a `holding_withdrawal` or `reserve_start` (a hand-on placed the first order's value
/// with this one); a `holding_check` listing it; a stuck decision or move; a `settlement`, `evidence`, `fee`, `replay`,
/// `stuck_call`, `reversal_carrier`, `public_mismatch`, `part_evidence`, `measure` or `report_pair` of it (a segment ran);
/// `afterwards` (value returned, or approved late); an operator `command` about it; `order_held`; and an `input` of
/// it that is a recalculation, a settled, failed, unknown or reversed segment, a withdrawal cancelled, a wait at the
/// floor, a stuck declaration or resolution, a route chosen as handed on from another order, or either side of a
/// hand-on (the first order's input naming this one as its `linked_order` too).
///
/// **Places none**, and so does not forbid: a `decide` or `authorise` (a decision is no movement, the effect after it is
/// the one that is); a `result` (it names the effect's receipt, an entry listed above if it is this order's); a read, a
/// post of a route, an end, a dispute or an acceptance of fault, a status question (no value moves with them); an
/// `open_session`, `ask_about_person`, `check_read`, grant or revoke of a permission, `raise`, `notice_summary`,
/// `erasure`, `revocations`, `revoked_call`, `hand_over`, `input_not_taken`, `report_outcome`, `confirm_outcome` and
/// `decline_outcome` (none names an order, or names it only as what a question is about; a hand-over's value moved under
/// the effect logged before it); a `charge` (a fee for work counted against a party, not a movement); an `acceptance`,
/// `order_opened`, `destination_check`, `decision_record`, `shown`, `reliance`, `wait_ended` and `order_refusal` (all
/// before value, about the order's terms, or its end).
pub fn places_value(what: &What, ours: &dyn Fn(&str) -> bool) -> bool {
    use crate::state_machine::Observed;
    match what {
        What::Effect { action, .. } => match action {
            Action::MoveValue { order, .. }
            | Action::AskReversal { order, .. }
            | Action::RefileArrival { order, .. }
            | Action::RepeatOperation { order, .. }
            | Action::ReleaseHeld { order, .. }
            | Action::ResolveStuck { order, .. } => ours(order.as_str()),
            Action::PostRoute { .. }
            | Action::ChangeCatalogue { .. }
            | Action::AskStatus { .. }
            | Action::ReadNodeRecord { .. }
            | Action::ReadHoldingBalance { .. }
            | Action::ReadRecordedAnswer { .. }
            | Action::EndOrder { .. }
            | Action::DisputeFault { .. }
            | Action::AcceptFault { .. }
            | Action::Takeover { .. }
            | Action::EraseStatement { .. } => false,
        },
        What::Arrival { order, .. } => order.as_ref().is_some_and(|o| ours(o.as_str())),
        What::Refiling { order, .. }
        | What::HoldingWithdrawal { order, .. }
        | What::ReserveStart { order, .. }
        | What::Settlement { order, .. }
        | What::Evidence { order, .. }
        | What::Fee { order, .. }
        | What::Replay { order, .. }
        | What::StuckCall { order, .. }
        | What::Afterwards { order, .. }
        | What::ReversalCarrier { order, .. }
        | What::PublicMismatch { order, .. }
        | What::PartEvidence { order, .. }
        | What::OrderHeld { order, .. } => ours(order.as_str()),
        What::HoldingCheck { orders, .. } => orders.iter().any(|o| ours(o.as_str())),
        What::StuckDecide { request, .. } => ours(request.order.as_str()),
        What::StuckMove { request, .. } => ours(request.order.as_str()),
        What::Measure { record } => ours(record.order.as_str()),
        What::ReportPair { pair } => ours(pair.order.as_str()),
        What::Command { order, .. } => order.as_ref().is_some_and(|o| ours(o.as_str())),
        What::Input { input } => {
            let named = ours(input.subject.order.as_str());
            match &input.observed {
                Observed::RouteChosen { handed_on_from, .. } => named && handed_on_from.is_some(),
                Observed::RouteRecalculated { .. }
                | Observed::DestinationChanged { .. }
                | Observed::SegmentSettled { .. }
                | Observed::SegmentFailed {}
                | Observed::SegmentOutcomeUnknown {}
                | Observed::ReversalCompleted { .. }
                | Observed::WithdrawalCancelled {}
                | Observed::WaitingAtFloor {}
                | Observed::StuckDeclared { .. }
                | Observed::StuckResolved { .. } => named,
                Observed::HandedOn { linked_order, .. }
                | Observed::HandOnTakenBack { linked_order } => {
                    named || ours(linked_order.as_str())
                }
                Observed::NoRoute { .. }
                | Observed::ProviderBound {}
                | Observed::EndRequested {} => false,
            }
        }
        What::Decide { .. }
        | What::Authorise { .. }
        | What::Result { .. }
        | What::OpenSession { .. }
        | What::Charge { .. }
        | What::AskAboutPerson { .. }
        | What::CheckRead { .. }
        | What::GrantPermission { .. }
        | What::RevokePermission { .. }
        | What::HandOver { .. }
        | What::Raise { .. }
        | What::Acceptance { .. }
        | What::OrderRefusal { .. }
        | What::DestinationCheck { .. }
        | What::DecisionRecord { .. }
        | What::Shown { .. }
        | What::Reliance { .. }
        | What::Erasure { .. }
        | What::InputNotTaken { .. }
        | What::ReportOutcome { .. }
        | What::ConfirmOutcome { .. }
        | What::DeclineOutcome { .. }
        | What::NoticeSummary { .. }
        | What::WaitEnded { .. }
        | What::OrderOpened { .. }
        | What::Revocations { .. }
        | What::RevokedCall { .. } => false,
    }
}

#[cfg(test)]
mod refused_unmoved {
    use super::*;
    use crate::core_internal::{
        Actor, Awaiting, Outcome as EntryOutcome, Receipt, ShownAs, TimeSource, VerifiedKind, When,
    };
    use crate::router_api::{Id, Timestamp};
    use alloc::format;
    use alloc::vec;
    use alloc::vec::Vec;

    fn id(text: &str) -> Id {
        Id::new(text).expect("an id")
    }

    fn time(minutes: i64) -> Timestamp {
        serde_json::from_value(serde_json::json!(format!(
            "2027-01-{:02}T{:02}:{:02}:00Z",
            15 + minutes / 1440,
            minutes / 60 % 24,
            minutes % 60
        )))
        .expect("a timestamp")
    }

    fn core() -> Actor {
        serde_json::from_value(serde_json::json!({
            "acts": "core-1", "party": "operator", "kind": "component", "role": "core"
        }))
        .expect("an actor")
    }

    fn receipt(index: u64) -> Receipt {
        serde_json::from_value(serde_json::json!({
            "log": "log-1", "index": index,
            "entry": { "algorithm": "sha-256", "value": "ab".repeat(32) },
        }))
        .expect("a receipt")
    }

    fn entry(what: crate::core_internal::What, minutes: i64) -> Entry {
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: core(),
            what,
            when: When {
                at: time(minutes),
                source: TimeSource::CoreClock,
            },
            outcome: EntryOutcome::Observed {},
        })
    }

    fn refusal(order: &str, minutes: i64) -> Entry {
        entry(
            What::OrderRefusal {
                request: id("req-1"),
                order: Some(id(order)),
                class: crate::core_internal::OrderRefusalClass::NoRouteRightNow,
            },
            minutes,
        )
    }

    fn log(entries: Vec<Entry>) -> Vec<(Receipt, Entry)> {
        entries
            .into_iter()
            .enumerate()
            .map(|(i, e)| (receipt(i as u64), e))
            .collect()
    }

    fn past(entries: &[(Receipt, Entry)], minutes: i64) -> bool {
        refused_and_unmoved_past_its_wait(&id("ord-1"), &time(minutes), entries)
    }

    /// The wait is over once the first refusal is fifteen minutes old, and not before; a later refusal of the same order
    /// restarts nothing.
    // verifies: REQ-ORD-12, REQ-ORD-4
    #[test]
    fn the_wait_ends_fifteen_minutes_after_the_first_refusal_and_a_later_one_restarts_nothing() {
        let held = log(vec![refusal("ord-1", 0), refusal("ord-1", 10)]);
        assert!(!past(&held, 14));
        assert!(past(&held, 15));
        assert!(past(&held, 600));
    }

    /// No refusal logged, or one of another order, is no wait begun.
    // verifies: REQ-ORD-12
    #[test]
    fn no_refusal_of_the_order_is_no_wait() {
        assert!(!past(&log(vec![]), 600));
        assert!(!past(&log(vec![refusal("ord-2", 0)]), 600));
    }

    /// A move of value the log holds for the order, answered or not, ends it for good: Core never ends it.
    // verifies: REQ-ORD-1, REQ-ORD-12
    #[test]
    fn a_move_of_value_ever_logged_forbids_the_end() {
        let moved_for = |order: &str| {
            let text = include_str!(
                "../../core-internal/fixtures/valid/effect-moving-value-on-a-permit.json"
            )
            .replace("ord-17", order);
            let effect: crate::core_internal::Effect =
                serde_json::from_str(&text).expect("an effect");
            entry(
                What::Effect {
                    action: effect.action,
                    decision: effect.decision,
                },
                0,
            )
        };
        let moved = moved_for("ord-1");
        let held = log(vec![moved, refusal("ord-1", 1)]);
        assert!(!past(&held, 600));
        // A move of another order's value doesn't.
        let elsewhere = log(vec![moved_for("ord-2"), refusal("ord-1", 0)]);
        assert!(past(&elsewhere, 600));
    }

    /// Where the log records a shown quote's validity, the wait is that long, from the time it was shown.
    // verifies: REQ-ORD-12, REQ-QTE-10
    #[test]
    fn the_wait_is_the_validity_of_the_quote_shown_where_the_log_records_one() {
        let shown = entry(
            What::Shown {
                order: id("ord-1"),
                shown: serde_json::from_value(serde_json::json!({
                    "algorithm": "sha-256", "value": "cd".repeat(32)
                }))
                .expect("a digest"),
                shown_as: ShownAs::Quote,
                awaiting: Some(Awaiting {
                    requester: id("cust-1"),
                    valid_until: Some(time(60)),
                    slow: Vec::new(),
                }),
            },
            0,
        );
        let held = log(vec![shown, refusal("ord-1", 1)]);
        assert!(!past(&held, 60), "a validity of an hour is the wait");
        assert!(past(&held, 61));
    }

    /// A fixture entry of the contract's own, with the order ids it names renamed, so the order under test is `ord-1`.
    fn fixture(text: &str, renames: &[(&str, &str)]) -> Entry {
        let mut text = alloc::string::String::from(text);
        for (from, to) in renames {
            text = text.replace(&format!("\"{from}\""), &format!("\"{to}\""));
        }
        serde_json::from_str(&text).expect("an entry")
    }

    /// A refusal of the order of a class other than the route guard's: what a refusal at intake, at an automatic deposit's
    /// filing, at a hand-on or at a destination whose owner changed is, none of them the guard's.
    fn refusal_of(
        order: &str,
        class: crate::core_internal::OrderRefusalClass,
        minutes: i64,
    ) -> Entry {
        entry(
            What::OrderRefusal {
                request: id("req-1"),
                order: Some(id(order)),
                class,
            },
            minutes,
        )
    }

    /// An order a deposit opened holds the value that arrived, whether or not Core ever moved it: Core never ends it,
    /// though its guard refused it past the wait (`REQ-ORD-43`: value held is the customer's choice).
    // verifies: REQ-ORD-43, REQ-ORD-12
    #[test]
    fn an_order_a_deposit_opened_is_never_ended() {
        let arrival = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-an-arrival-naming-its-holder.json"
            ),
            &[("ord-24", "ord-1")],
        );
        assert!(!past(&log(vec![arrival.clone(), refusal("ord-1", 0)]), 600));
        // The control: without the arrival the same log is the end's.
        assert!(past(&log(vec![refusal("ord-1", 0)]), 600));
        // An arrival naming another order doesn't forbid it.
        let elsewhere = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-an-arrival-naming-its-holder.json"
            ),
            &[("ord-24", "ord-2")],
        );
        assert!(past(&log(vec![elsewhere, refusal("ord-1", 0)]), 600));
    }

    /// A linked order holds the value the first order handed it: a reserve start, a holding's withdrawal, or the first
    /// order's input handing on to it each place value with it, and Core never ends it.
    // verifies: REQ-ORD-43, REQ-ORD-12
    #[test]
    fn a_linked_order_value_was_handed_is_never_ended() {
        let swap = [("ord-2", "ord-X"), ("ord-1", "ord-Y"), ("ord-X", "ord-1")];
        let by_reserve = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-a-reserve-start.json"
            ),
            &swap,
        );
        let by_holding = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-a-holding-withdrawal.json"
            ),
            &swap,
        );
        let by_input = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-a-recorded-input-handed-on.json"
            ),
            &swap,
        );
        for (what, held) in [
            ("reserve start", by_reserve),
            ("holding withdrawal", by_holding),
            ("handed-on input", by_input),
        ] {
            assert!(!past(&log(vec![held, refusal("ord-1", 0)]), 600), "{what}");
        }
        assert!(past(&log(vec![refusal("ord-1", 0)]), 600));
    }

    /// The wait starts at the route guard's own refusal, no route right now, and at no other refusal of the order: an
    /// older refusal of another class starts none, and a fresh guard refusal after it waits its own time.
    // verifies: REQ-ORD-12
    #[test]
    fn the_wait_starts_at_the_route_guards_own_refusal() {
        use crate::core_internal::OrderRefusalClass::DestinationOwnerChanged;
        let held = log(vec![
            refusal_of("ord-1", DestinationOwnerChanged, 0),
            refusal("ord-1", 30),
        ]);
        // Fifteen minutes after the other class's refusal, but not after the guard's.
        assert!(!past(&held, 44));
        assert!(past(&held, 45));
        // Another class's refusal alone is no wait begun.
        assert!(!past(
            &log(vec![refusal_of("ord-1", DestinationOwnerChanged, 0)]),
            600
        ));
    }

    /// A `move_value` effect of `order` for the tests below.
    fn move_of(order: &str) -> Entry {
        let text =
            include_str!("../../core-internal/fixtures/valid/effect-moving-value-on-a-permit.json")
                .replace("ord-17", order);
        let effect: crate::core_internal::Effect = serde_json::from_str(&text).expect("an effect");
        entry(
            What::Effect {
                action: effect.action,
                decision: effect.decision,
            },
            0,
        )
    }

    /// A withdrawal logged and never answered may have sent value: the order is never ended.
    // verifies: REQ-ORD-1, REQ-ORD-12
    #[test]
    fn a_withdrawal_logged_and_never_answered_forbids_the_end() {
        assert!(!past(
            &log(vec![move_of("ord-1"), refusal("ord-1", 0)]),
            600
        ));
        assert!(past(&log(vec![refusal("ord-1", 0)]), 600));
    }

    /// A withdrawal answered done (its result logged after it) moved value for certain: the order is never ended, and a
    /// reading that forbade only unanswered moves would end it.
    // verifies: REQ-ORD-1, REQ-ORD-12
    #[test]
    fn a_withdrawal_answered_done_forbids_the_end() {
        let answered = log(vec![
            move_of("ord-1"),
            entry(What::Result { effect: receipt(0) }, 1),
            refusal("ord-1", 2),
        ]);
        assert!(!past(&answered, 600));
        // The answer to another order's withdrawal is not this order's.
        let elsewhere = log(vec![
            move_of("ord-2"),
            entry(What::Result { effect: receipt(0) }, 1),
            refusal("ord-1", 2),
        ]);
        assert!(past(&elsewhere, 600));
    }

    /// A refusal from before the order was accepted starts no wait: the wait counts from the first refusal after the latest
    /// acceptance of the order, or the latest route chosen for it, and an acceptance after a refusal clears it. Refused (at
    /// intake, before the customer accepted) at 0, accepted, refused again at 20: not ended at 34, ended at 35, fifteen
    /// minutes after the refusal that follows its acceptance, not at once.
    // verifies: REQ-ORD-12
    #[test]
    fn the_wait_starts_at_the_first_refusal_after_the_latest_acceptance() {
        let accepted = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-an-acceptance-given-on-a-deposit.json"
            ),
            &[("ord-23", "ord-1")],
        );
        let held = log(vec![
            refusal("ord-1", 0),
            accepted.clone(),
            refusal("ord-1", 20),
        ]);
        assert!(!past(&held, 34));
        assert!(past(&held, 35));
        // An acceptance after the only refusal clears it: no wait is begun until the guard refuses it again.
        let cleared = log(vec![refusal("ord-1", 0), accepted.clone()]);
        assert!(!past(&cleared, 600));
        // Another order's acceptance clears nothing of this one's.
        let elsewhere = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-an-acceptance-given-on-a-deposit.json"
            ),
            &[("ord-23", "ord-2")],
        );
        assert!(past(&log(vec![refusal("ord-1", 0), elsewhere]), 15));
    }

    /// The route chosen for the order starts it over like its acceptance does.
    // verifies: REQ-ORD-12
    #[test]
    fn a_route_chosen_after_a_refusal_clears_it() {
        let chosen = fixture(
            include_str!(
                "../../core-internal/fixtures/valid/verified-entry-of-a-recorded-input-route-chosen-three-parts.json"
            ),
            &[],
        );
        assert!(!past(&log(vec![refusal("ord-1", 0), chosen]), 600));
    }
}
