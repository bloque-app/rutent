//! Core pulls the reserve's proof of its withdrawal (`T-030-21`, `REQ-ORD-40`, `AC-28`): an order's first segment is the
//! reserve's withdrawal, and nothing has moved until the reserve proves it. A reserve that leaves the withdrawal waiting
//! on the person is asked its status on Core's ticks, and its answer carries its signed arrival notice or its signed
//! failure. Every step here is the deployment's (a request, a quote, an acceptance, the timer's tick); what asks and acts
//! is Core's.

mod execution_support;

use execution_support::*;
use rutent_conformance::sim::{Act, Behaviour, StatusProof};
use rutent_contracts::core_internal::{ArrivalMatch, What};
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::OrderState;
use rutent_scenarios::assembly::Core;
use rutent_scenarios::kit::{AMOUNT, RESERVE};

/// An order accepted, then its reserve scripted to leave the withdrawal waiting on the person and to answer its status
/// with `proof`, built from the reserve's notice of a credit. Scripted after the acceptance: the quote and the acceptance
/// ask the reserve's withdrawal as a balance check, and each takes a scripted behaviour.
fn waiting(
    core: &mut Core,
    session: &Id,
    name: &str,
    proof: impl Fn(serde_json::Value) -> Option<StatusProof>,
) -> Id {
    waiting_as(core, session, name, Act::RefuseWaitingOnThePerson, 1, proof)
}

/// [`waiting`], the withdrawal left as `left` says, and the status answered with `proof` `times` times.
fn waiting_as(
    core: &mut Core,
    session: &Id,
    name: &str,
    left: Act,
    times: usize,
    proof: impl Fn(serde_json::Value) -> Option<StatusProof>,
) -> Id {
    let order = accepted(core, within(name, session, AMOUNT, RESERVE, OTHER));
    let bank = format!("{RESERVE}-bank");
    let notice = report(core, RESERVE, &bank, unit("COP"), AMOUNT, "credit-pull-1");
    let notice: serde_json::Value = serde_json::from_slice(&notice.notice).expect("a notice");
    core.world()
        .script_for(RESERVE, "withdrawal", Behaviour::act(left));
    for _ in 0..times {
        core.world().script_for(
            RESERVE,
            "status_query",
            Behaviour {
                status_proof: proof(notice.clone()),
                ..Behaviour::default()
            },
        );
    }
    order
}

/// The arrivals the log holds, with the order each names and how it met it.
fn arrivals(core: &Core) -> Vec<(Option<String>, ArrivalMatch)> {
    entries(core)
        .iter()
        .filter_map(|v| match &v.what {
            What::Arrival { order, matched, .. } => {
                Some((order.as_ref().map(|o| o.as_str().to_owned()), *matched))
            }
            _ => None,
        })
        .collect()
}

/// The ticks of a short cadence, each past the last's, until the session the order was opened in would end.
fn ticks(core: &mut Core, count: usize) {
    for _ in 0..count {
        core.advance(30);
        core.tick();
    }
}

fn arrived(notice: serde_json::Value) -> Option<StatusProof> {
    Some(StatusProof::Arrived(notice))
}

fn failed(_: serde_json::Value) -> Option<StatusProof> {
    Some(StatusProof::Failed)
}

fn nothing(_: serde_json::Value) -> Option<StatusProof> {
    None
}

/// The reserve's signed notice reaches `arrive` as the reserve's, from a withdrawal left waiting on the person, left
/// unknown, or left with no answer at all: each is asked its status, and each takes the notice once.
// verifies: REQ-ORD-40, AC-28
#[test]
fn notice_in_a_status_answer_has_its_arrival_taken_whichever_way_the_withdrawal_was_left() {
    for (left, name) in [
        (Act::RefuseWaitingOnThePerson, "req-waits"),
        (Act::Unknown, "req-unknown"),
    ] {
        let (mut core, session) = core_with("AC-28", &[RESERVE]);
        core.set_status_cadence(RESERVE, 10);
        let order = waiting_as(&mut core, &session, name, left, 1, arrived);
        assert!(arrivals(&core).is_empty(), "nothing arrived before a tick");
        let handed = core.operations_received(RESERVE);
        ticks(&mut core, 4);
        let held = arrivals(&core);
        assert!(
            held.iter()
                .any(|(o, m)| o.as_deref() == Some(order.as_str()) && *m == ArrivalMatch::Matches),
            "{name}: the notice, handed to arrive as it came, matched the order: {held:?}"
        );
        // The withdrawal was handed over once: asking its status is no second effect (`INV-8`).
        let withdrawals = core
            .verified_whats()
            .iter()
            .filter(|w| matches!(w, What::Effect { action: rutent_contracts::core_internal::Action::MoveValue { order: o, .. }, .. } if *o == order))
            .count();
        assert_eq!(
            withdrawals, 1,
            "{name}: the withdrawal was carried out once"
        );
        assert!(core.operations_received(RESERVE) > handed);
    }
}

/// The same notice twice credits once: one deposit is one arrival (`REQ-ORD-23`).
// verifies: REQ-ORD-23, REQ-ORD-40
#[test]
fn same_notice_in_two_status_answers_credits_once() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    let order = waiting_as(
        &mut core,
        &session,
        "req-twice",
        Act::RefuseWaitingOnThePerson,
        3,
        arrived,
    );
    ticks(&mut core, 6);
    let matched = arrivals(&core)
        .into_iter()
        .filter(|(o, m)| o.as_deref() == Some(order.as_str()) && *m == ArrivalMatch::Matches)
        .count();
    assert_eq!(matched, 1, "one credit, one arrival");
}

/// A reserve's signed failure cancels the order while nothing has moved (`REQ-ORD-40`, `REQ-ORD-20`): the part ends,
/// no later segment is handed over.
// verifies: REQ-ORD-40, REQ-ORD-20
#[test]
fn signed_failure_cancels_the_order_with_nothing_moved() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    let order = waiting(&mut core, &session, "req-failed", failed);
    ticks(&mut core, 4);
    assert_eq!(state(&mut core, &order), OrderState::EndedWithoutCompleting);
    let moves = core
        .verified_whats()
        .iter()
        .filter(|w| matches!(w, What::Effect { action: rutent_contracts::core_internal::Action::MoveValue { order: o, .. }, .. } if *o == order))
        .count();
    assert_eq!(
        moves, 1,
        "only the withdrawal was handed over, never the deposit"
    );
}

/// Pending (the reserve knows nothing of it yet) cancels nothing and hands nothing over again.
// verifies: REQ-ORD-40
#[test]
fn pending_withdrawal_is_asked_again_and_never_cancelled() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    let order = waiting(&mut core, &session, "req-pending", nothing);
    ticks(&mut core, 4);
    assert_ne!(
        state(&mut core, &order),
        OrderState::EndedWithoutCompleting,
        "a reserve with no word cancels nothing"
    );
    assert!(arrivals(&core).is_empty());
}

/// A notice of another reserve's node is never signed in this one's name: the platform refuses it, so Core hears
/// nothing, records nothing as an arrival and cancels nothing.
// verifies: REQ-ORD-14, REQ-ORD-40
#[test]
fn notice_naming_another_node_is_no_proof() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    let order = waiting(&mut core, &session, "req-forged", |mut notice| {
        notice["statement"]["node"] = serde_json::json!({ "network": "another-network" });
        Some(StatusProof::Arrived(notice))
    });
    ticks(&mut core, 4);
    assert!(
        arrivals(&core).is_empty(),
        "no arrival from a notice of another node"
    );
    assert_ne!(state(&mut core, &order), OrderState::EndedWithoutCompleting);
}

/// A notice that reaches Core after the order's session has ended is never credited on the notice alone: the reserve is
/// asked to confirm in the holder's session, which has ended, so the arrival waits and is recorded as no match
/// (`REQ-ORD-40`, `T-030-21`; the milestone reviewer's ruling of 2026-12-07, fail closed).
// verifies: REQ-ORD-40
#[test]
fn notice_after_the_session_ended_is_not_credited() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    // The first status question is answered with nothing; the notice comes with the second, after the session ended.
    let order = waiting(&mut core, &session, "req-late", nothing);
    let bank = format!("{RESERVE}-bank");
    let notice = report(&core, RESERVE, &bank, unit("COP"), AMOUNT, "credit-pull-1");
    let notice: serde_json::Value = serde_json::from_slice(&notice.notice).expect("a notice");
    core.world().script_for(
        RESERVE,
        "status_query",
        Behaviour {
            status_proof: Some(StatusProof::Arrived(notice)),
            ..Behaviour::default()
        },
    );
    core.tick();
    core.advance(86_400);
    ticks(&mut core, 3);
    assert!(
        !arrivals(&core)
            .iter()
            .any(|(o, m)| o.as_deref() == Some(order.as_str()) && *m == ArrivalMatch::Matches),
        "no credit on a notice whose session ended"
    );
    assert_ne!(state(&mut core, &order), OrderState::FirstSegmentSettled);
}

/// A reserve that never proves its withdrawal is asked again and never cancelled; past the stuck check's time the order
/// is stuck, for the operator, and never auto-cancelled or reversed (`REQ-ORD-29`, `REQ-ORD-40`).
// verifies: REQ-ORD-29, REQ-ORD-40
#[test]
fn withdrawal_never_proven_goes_stuck_and_is_never_cancelled() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    let order = waiting_as(
        &mut core,
        &session,
        "req-never",
        Act::RefuseWaitingOnThePerson,
        1,
        nothing,
    );
    for _ in 0..8 {
        core.advance(3_600);
        core.tick();
    }
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    assert!(arrivals(&core).is_empty());
}

/// A failure the reserve signs after the part went stuck cancels nothing: the order stays for the operator's decision
/// (`REQ-ORD-28`, `REQ-ORD-40`).
// verifies: REQ-ORD-28, REQ-ORD-40
#[test]
fn signed_failure_after_the_part_went_stuck_does_not_cancel_it() {
    let (mut core, session) = core_with("AC-28", &[RESERVE]);
    core.set_status_cadence(RESERVE, 10);
    let order = waiting(&mut core, &session, "req-stuck-then-failed", nothing);
    for _ in 0..8 {
        core.advance(3_600);
        core.tick();
    }
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    core.world().script_for(
        RESERVE,
        "status_query",
        Behaviour {
            status_proof: Some(StatusProof::Failed),
            ..Behaviour::default()
        },
    );
    for _ in 0..3 {
        core.advance(3_600);
        core.tick();
    }
    assert_eq!(
        core.world().queued(RESERVE),
        0,
        "the reserve was asked, and its signed failure heard"
    );
    assert_eq!(
        state(&mut core, &order),
        OrderState::Stuck,
        "a stuck part is the operator's, whatever the reserve then signs"
    );
}
