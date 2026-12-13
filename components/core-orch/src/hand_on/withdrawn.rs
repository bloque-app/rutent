//! A hand-on's withdrawal and its linked order's accepted route, as the log holds them (`T-020-46`, moved into Core by
//! `T-020-61`): what a Core that reopened, holding no mover's record of the withdrawal, hands the part on from.

use rutent_contracts::core_internal::{
    Action, Attribution, Entry, HeldAt, Holder, Outcome, Receipt, Resolution, VerifiedEntry, What,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::{
    HandOnStartOutcome, NodeRef, OPERATION_SHAPE, Operation, RESULT_SHAPE, ReserveMovementOutcome,
    ResultBody, Statement, check_hand_on_start_answer,
};
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::{self as stm, PartPlan, SegmentPlan};
use rutent_prov::holding::wallet::{HandedOnStart, WithdrawalRecord, proof_of_withdrawal};

use crate::intake::held_record;
use crate::stuck::AcceptedRoute;

/// The identifier of the segment at `place` of a linked order's part `part`: its part's and its place, `{part}-s{n}`.
/// The log's acceptance names the part, so a Core that reopens derives the plan again from the log and the record the
/// route was chosen by (`T-020-46`). Unique within the order, as a plan's ids are.
pub fn linked_segment_id(part: &stm::Id, place: usize) -> Option<stm::Id> {
    stm::Id::new(format!("{}-s{}", part.as_str(), place + 1))
}

/// The route the linked order `linked` was accepted on, from the log: its acceptance (its id and its part) and the
/// decision record its route was chosen by, read back from the evidence store through `kept` and held to the log's
/// digest, each segment under the identifier [`linked_segment_id`] derives. `None` where any of it isn't there.
pub fn accepted_in_the_log(
    history: &[(Receipt, Entry)],
    kept: &mut dyn FnMut(&Digest) -> Option<Vec<u8>>,
    linked: &Id,
) -> Option<AcceptedRoute> {
    let (acceptance, part) = history.iter().find_map(|(_, e)| match e {
        Entry::Verified(v) => match &v.what {
            What::Acceptance {
                acceptance,
                order: o,
                yeses,
                ..
            } if o == linked => Some((acceptance.clone(), yeses.first()?.part.clone())),
            _ => None,
        },
        Entry::Stated(_) => None,
    })?;
    let decision_record = history.iter().rev().find_map(|(_, e)| match e {
        Entry::Verified(v) => match &v.what {
            What::DecisionRecord {
                decision_record,
                order: o,
                ..
            } if o == linked => Some(decision_record.clone()),
            _ => None,
        },
        Entry::Stated(_) => None,
    })?;
    let record = held_record(history, kept, &decision_record)?;
    let [only] = record.chosen()?.parts.as_slice() else {
        return None;
    };
    let part_id = stm::Id::new(part.as_str())?;
    let mut segments = Vec::new();
    for (place, operation) in only.operations.iter().enumerate() {
        segments.push(SegmentPlan {
            segment_id: linked_segment_id(&part_id, place)?,
            provider: stm::Id::new(operation.provider.as_str())?,
            kind: operation.kind,
            from: operation.from.clone(),
            to: operation.to.clone(),
        });
    }
    Some(AcceptedRoute {
        order: linked.clone(),
        decision_record,
        acceptance,
        plan: vec![PartPlan { part_id, segments }],
    })
}

/// The holding account's withdrawal for the hand-on `effect` carried out, as the log holds it: the effect's
/// `resolve_stuck` with its `done` result, handing the part's value on to its linked order; the linked order's accepted
/// route ([`accepted_in_the_log`]); and the holding account's own answer, verified, about the linked order, its record
/// read from the bytes the evidence store keeps (`proof_of_withdrawal`). The linked order, its route, the start the
/// answer proves and the receipt of the answer's stated entry; `None` where any of it isn't there.
pub fn withdrawn_in_the_log(
    history: &[(Receipt, Entry)],
    kept: &mut dyn FnMut(&Digest) -> Option<Vec<u8>>,
    effect: &Receipt,
) -> Option<(Id, AcceptedRoute, HandedOnStart, Receipt)> {
    let (order, holder, linked) = history.iter().find_map(|(r, e)| match e {
        Entry::Verified(VerifiedEntry {
            what:
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            order,
                            resolution:
                                Resolution::HandOn {
                                    by, linked_order, ..
                                },
                            ..
                        },
                    ..
                },
            ..
        }) if r == effect => Some((order.clone(), by.clone(), linked_order.clone())),
        _ => None,
    })?;
    let done = history.iter().any(|(_, e)| {
        matches!(e, Entry::Verified(v) if matches!(&v.what, What::Result { effect: of } if of == effect)
            && matches!(v.outcome, Outcome::Done {}))
    });
    if !done {
        return None;
    }
    let route = accepted_in_the_log(history, kept, &linked)?;
    let first = route.plan.first()?.segments.first()?.clone();
    let NodeRef::Inner(node) = &first.from.node else {
        return None;
    };
    let (statement, commitment) = history.iter().find_map(|(r, e)| match e {
        Entry::Stated(s)
            if s.what.statement.as_str() == RESULT_SHAPE
                && matches!(&s.attribution, Attribution::Verified { who } if who.acts == holder)
                && s.about
                    .as_ref()
                    .is_some_and(|a| a.order.as_ref() == Some(&linked)) =>
        {
            Some((r.clone(), s.commitment.clone()))
        }
        _ => None,
    })?;
    let answer = kept(&commitment)?;
    let result: Statement<ResultBody> = serde_json::from_slice(&answer).ok()?;
    let ResultBody::Withdrawal(withdrawal) = result.statement else {
        return None;
    };
    let ReserveMovementOutcome::Succeeded(settled) = withdrawal.outcome else {
        return None;
    };
    let reference =
        proof_of_withdrawal(holder.as_str(), &withdrawal.transaction, &settled.evidence).ok()?;
    let start = HandedOnStart {
        reserve: holder.as_str().to_owned(),
        node: node.clone(),
        first_segment: first.segment_id.clone(),
        record: WithdrawalRecord {
            by: holder.as_str().to_owned(),
            node: node.clone(),
            asset: first.from.asset.id.clone(),
            order: order.as_str().to_owned(),
            amount: settled.amount_out.parse().ok()?,
            reference,
        },
        transaction: withdrawal.transaction,
        answer,
    };
    Some((linked, route, start, statement))
}

/// What the log alone holds of a start by the reserve's own record (`ReserveStart`): everything its entry names, the
/// account the checked question carried among it, held to the holder the log keeps for the into-segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveStartInLog {
    /// The linked order.
    pub linked: Id,
    /// The stuck order handed on from, and its part.
    pub from: Id,
    /// The part handed on.
    pub part: Id,
    /// The reserve that held the value, and answered.
    pub reserve: Id,
    /// The node the linked order's route starts at.
    pub node: Id,
    /// The taken `segment_settled` of the segment that brought the value there.
    pub into: Receipt,
    /// The done `resolve_stuck` effect.
    pub effect: Receipt,
    /// The reserve's signed answer, as the log holds it verified.
    pub record: Receipt,
    /// The party the answer's maker states for: whose word the record is.
    pub publisher: Id,
    /// The account the checked question carried: at a public node whose holding account is the reserve's own, the
    /// address the log's `HeldAt` holds for the into-segment; absent at a private node.
    pub account: Option<String>,
    /// The holder the log keeps for the into-segment, where it keeps one.
    pub held: Option<HeldAt>,
}

/// The order, the segment and the holder an evidence entry's checked movement names, where it names one.
fn holds(entry: &Entry) -> Option<(&Id, &Id, &HeldAt)> {
    match entry {
        Entry::Verified(VerifiedEntry {
            what:
                What::Evidence {
                    order,
                    segment,
                    movement: Some(movement),
                    ..
                },
            ..
        }) => movement.held.as_deref().map(|held| (order, segment, held)),
        _ => None,
    }
}

/// Rebuilds, from the log alone, the start of the linked order the done hand-on `effect` handed value on to
/// (`reserve_started_in_the_log`, F4): the answer is bound to the question that follows the effect, by its
/// transaction, so a refusal under an earlier effect of the same linked order is never taken for this one's.
/// `None` where the effect isn't a done hand-on by a reserve, the question or its answer isn't in the log, the answer
/// isn't verified as the reserve's own, or no taken `segment_settled` of the part precedes the effect.
pub fn reserve_started_in_the_log(
    history: &[(Receipt, Entry)],
    operator: &Id,
    kept: &mut dyn FnMut(&Digest) -> Option<Vec<u8>>,
    effect: &Receipt,
) -> Option<ReserveStartInLog> {
    let at = history.iter().position(|(r, _)| r == effect)?;
    let Entry::Verified(VerifiedEntry {
        what:
            What::Effect {
                action:
                    Action::ResolveStuck {
                        order,
                        resolution:
                            Resolution::HandOn {
                                by, linked_order, ..
                            },
                        ..
                    },
                ..
            },
        ..
    }) = &history[at].1
    else {
        return None;
    };
    let result_at = history.iter().position(|(_, e)| {
        matches!(e, Entry::Verified(v) if matches!(&v.what, What::Result { effect: of } if of == effect)
            && matches!(v.outcome, Outcome::Done {}))
    })?;
    if result_at <= at {
        return None;
    }
    let after = &history[at + 1..];
    // The question this effect asked: the operator's own statement about the linked order, after the effect and
    // before its result, kept as the evidence store holds it, and a `hand_on_start` of this reserve for this order.
    let (asked, transaction, question) = history[at + 1..result_at]
        .iter()
        .enumerate()
        .find_map(|(i, (_, e))| match e {
            Entry::Stated(s)
                if s.what.statement.as_str() == OPERATION_SHAPE
                    && matches!(&s.attribution, Attribution::Verified { who } if who.acts == *operator)
                    && s.about
                        .as_ref()
                        .is_some_and(|a| a.order.as_ref() == Some(linked_order)) =>
            {
                let transaction = s.about.as_ref()?.transaction.clone()?;
                Some((i, transaction, s.commitment.clone()))
            }
            _ => None,
        })?;
    let question: Statement<Operation> = serde_json::from_slice(&kept(&question)?).ok()?;
    let Operation::HandOnStart(asked_of) = &question.statement else {
        return None;
    };
    if question.maker != operator.as_str()
        || asked_of.provider != by.as_str()
        || asked_of.to_order != linked_order.as_str()
        || asked_of.transaction != transaction.as_str()
    {
        return None;
    }
    // The reserve's first statement under that transaction after the question is the answer, and it is read as it
    // was made: held to the question by the contract's check, and a `started` one. A later statement of the reserve
    // is never taken in its place, so a statement that landed first starts nothing.
    let (record, publisher, answer) = after[asked + 1..].iter().find_map(|(r, e)| match e {
        Entry::Stated(s)
            if s.what.statement.as_str() == RESULT_SHAPE
                && matches!(&s.attribution, Attribution::Verified { who } if who.acts == *by)
                && s.about.as_ref().is_some_and(|a| {
                    a.order.as_ref() == Some(linked_order)
                        && a.transaction.as_ref() == Some(&transaction)
                }) =>
        {
            let Attribution::Verified { who } = &s.attribution else {
                return None;
            };
            Some((r.clone(), who.party.clone(), s.commitment.clone()))
        }
        _ => None,
    })?;
    let answer: Statement<ResultBody> = serde_json::from_slice(&kept(&answer)?).ok()?;
    check_hand_on_start_answer(&question, &answer).ok()?;
    let ResultBody::HandOnStart(answered) = &answer.statement else {
        return None;
    };
    if !matches!(answered.outcome, HandOnStartOutcome::Started { .. }) {
        return None;
    }
    // The part handed on, and the settled segment that brought the value where the route starts.
    let part = history[..at]
        .iter()
        .rev()
        .chain(after.iter())
        .find_map(|(_, e)| match e {
            Entry::Verified(VerifiedEntry {
                what: What::Input { input },
                ..
            }) if input.subject.order.as_str() == order.as_str()
                && matches!(&input.observed, stm::Observed::HandedOn { linked_order: l, .. }
                if l.as_str() == linked_order.as_str()) =>
            {
                input
                    .subject
                    .part
                    .as_ref()
                    .and_then(|p| Id::new(p.as_str()))
            }
            _ => None,
        })?;
    let (into, into_segment) = history[..at].iter().rev().find_map(|(r, e)| match e {
        Entry::Verified(VerifiedEntry {
            what: What::Input { input },
            ..
        }) if input.subject.order.as_str() == order.as_str()
            && input.subject.part.as_ref().map(|p| p.as_str()) == Some(part.as_str())
            && matches!(&input.observed, stm::Observed::SegmentSettled { .. }) =>
        {
            Some((r.clone(), input.subject.segment.clone()))
        }
        _ => None,
    })?;
    let node = history.iter().find_map(|(_, e)| match e {
        Entry::Verified(VerifiedEntry {
            what: What::Input { input },
            ..
        }) if input.subject.order.as_str() == linked_order.as_str() => match &input.observed {
            stm::Observed::RouteChosen { parts, .. } => parts
                .first()
                .and_then(|p| p.segments.first())
                .and_then(|s| match &s.from.node {
                    NodeRef::Inner(n) => Id::new(n.as_str()),
                    NodeRef::Outer(_) => None,
                }),
            _ => None,
        },
        _ => None,
    })?;
    // The question names the node the route starts at, and its account is held to what the log holds for the value's
    // into-segment: a public node's start carries the account Core checked there, held by the reserve that answered; a
    // private node's carries none, and no public holding is logged at it.
    if asked_of.node != node.as_str() {
        return None;
    }
    let held = history[..at].iter().rev().find_map(|(_, e)| {
        holds(e)
            .filter(|(o, segment, _)| {
                *o == order
                    && into_segment
                        .as_ref()
                        .is_some_and(|i| i.as_str() == segment.as_str())
            })
            .map(|(_, _, h)| h.clone())
    });
    match &asked_of.account {
        Some(account) => {
            let held = held.as_ref()?;
            let Holder::Reserve { owner, .. } = &held.holder else {
                return None;
            };
            if held.node.as_str() != node.as_str()
                || held.address.as_str() != account.as_str()
                || owner != by
            {
                return None;
            }
        }
        None => {
            if history
                .iter()
                .filter_map(|(_, e)| holds(e))
                .any(|(_, _, h)| h.node.as_str() == node.as_str())
            {
                return None;
            }
        }
    }
    Some(ReserveStartInLog {
        linked: linked_order.clone(),
        from: order.clone(),
        part,
        reserve: by.clone(),
        node,
        into,
        effect: effect.clone(),
        record,
        publisher,
        account: asked_of.account.clone(),
        held,
    })
}
