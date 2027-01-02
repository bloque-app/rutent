//! An order whose route Core's guard refuses at run time, with nothing moved (`REQ-ORD-12`, `REQ-ORD-4`): the customer is told
//! it can't proceed at once, no recalculation is tried (no value is evidenced to route from: `REQ-ORD-2`, `INV-4`), and Core
//! ends it once its wait is over, by the log's time, if the guard still refuses. A guard that passes first starts the segment.
//! Every step is the deployment's: the operator's floor, the timer's tick, the customer's status call.

use rutent_contracts::core_internal::{Action, Entry, What};
use rutent_contracts::provider_role::EvidenceGrade;
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::{Observed, OrderState};
use rutent_core_orch::intake::{Status, Told};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, Staged};
use rutent_scenarios::harness::{Given, Scenario, base_request};
use rutent_scenarios::kit::{self, AMOUNT, RESERVE};

use rutent_contracts::core_internal::OrderRefusalClass;

const MINUTE: u64 = 60;

fn scenario() -> Scenario {
    Scenario::new(
        "A route the guard refuses",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
}

/// An order requested, quoted and accepted, and nothing else.
fn accepted(core: &mut Core, name: &str) -> Id {
    let customer = kit::customer();
    let session = core.open_session(&customer).expect("a session");
    let order = Core::order_of(&core.request(base_request(name, AMOUNT, &session)).unwrap())
        .expect("an order");
    let Told::Exists {
        status: Status::Quoted { digest, .. },
        ..
    } = core.quote(&customer, &order).expect("quoted")
    else {
        panic!("quoted")
    };
    core.accept(&customer, &order, &digest).expect("accepted");
    order
}

/// The operator sets the evidence floor on each of the reserve's tuples to `grade`: a floor of a public record is above what
/// the reserve declares, so its segments are refused, and one of a bare statement is below it.
fn floor(core: &mut Core, grade: EvidenceGrade) {
    let tuples: Vec<_> = core
        .installed
        .iter()
        .filter(|one| one.advertisement.statement().statement.provider == RESERVE)
        .flat_map(|one| rutent_prov::catalogue::tuples_of(&one.advertisement.statement().statement))
        .collect();
    assert!(!tuples.is_empty());
    for tuple in tuples {
        core.set_evidence_floor(tuple, grade);
    }
}

/// What the customer is told of the order: the status the order's own call gives.
fn told(core: &mut Core, order: &Id) -> Status {
    match core.quote(&kit::customer(), order).expect("told") {
        Told::Exists { status, .. } => status,
        other => panic!("{other:?}"),
    }
}

fn whats(core: &Core) -> Vec<What> {
    core.verified_whats()
}

fn moves_of(core: &Core, order: &Id) -> usize {
    whats(core)
        .iter()
        .filter(|w| {
            matches!(w, What::Effect { action: Action::MoveValue { order: o, .. }, .. } if o == order)
        })
        .count()
}

fn state(core: &mut Core, order: &Id) -> OrderState {
    core.status(&kit::customer(), order)
        .expect("a status")
        .state
}

fn refusals_of(core: &Core, order: &Id) -> usize {
    whats(core)
        .iter()
        .filter(|w| matches!(w, What::OrderRefusal { order: Some(o), .. } if o == order))
        .count()
}

/// Whether the log holds an input of `order` that ends it, a stuck declaration, or a raise.
fn ended_input(core: &Core, order: &Id) -> bool {
    core.inputs().iter().any(|i| {
        i.subject.order.as_str() == order.as_str()
            && matches!(i.observed, Observed::EndRequested {})
    })
}

fn stuck_or_raised(core: &Core, order: &Id) -> bool {
    core.inputs().iter().any(|i| {
        i.subject.order.as_str() == order.as_str()
            && matches!(
                i.observed,
                Observed::StuckDeclared { .. } | Observed::NoRoute { .. }
            )
    }) || whats(core)
        .iter()
        .any(|w| matches!(w, What::Raise { .. } | What::StuckCall { .. }))
}

/// The guard refuses the order's first segment (the operator raised the floor after it was accepted): the customer is told
/// the order can't proceed, `no_route_right_now`, as soon as the refusal is recorded; it is told in progress again once the
/// guard passes and the segment starts (`REQ-ORD-19`).
// verifies: REQ-ORD-18, REQ-ORD-19
#[test]
fn the_customer_is_told_the_order_cant_proceed_while_the_guard_refuses_and_in_progress_once_it_passes()
 {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-told");
    assert!(matches!(told(&mut core, &order), Status::Accepted { .. }));
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    assert_eq!(refusals_of(&core, &order), 1);
    assert_eq!(
        told(&mut core, &order),
        Status::CantProceed {
            class: OrderRefusalClass::NoRouteRightNow
        }
    );
    assert_eq!(moves_of(&core, &order), 0);
    // The operator lowers the floor: the guard passes, the segment starts and the order is in progress again.
    floor(&mut core, EvidenceGrade::Statement);
    core.tick();
    assert!(
        moves_of(&core, &order) >= 1,
        "the first segment was handed over"
    );
    assert!(
        matches!(told(&mut core, &order), Status::Accepted { .. }),
        "{:?}",
        told(&mut core, &order)
    );
}

/// An accepted order is told accepted after a restart, as it was; and a part the guard refuses after the restart (the
/// reserve's release not confirmed yet, a floor raised) is told it can't proceed until the guard passes, then accepted again.
/// A reopened Core has no memory of the refusal before, so the status is repaired on the first tick that refuses.
// verifies: REQ-ORD-18, REQ-ORD-19, NFR-6
#[test]
fn a_restart_keeps_an_accepted_order_accepted_until_the_guard_refuses_it_again() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart-told");
    let mut core = scenario.restart(core, 1, &mut Reference);
    assert!(
        matches!(told(&mut core, &order), Status::Accepted { .. }),
        "told as it was"
    );
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    assert_eq!(
        told(&mut core, &order),
        Status::CantProceed {
            class: OrderRefusalClass::NoRouteRightNow
        },
        "the refusal after the restart is told"
    );
    floor(&mut core, EvidenceGrade::Statement);
    core.tick();
    assert!(matches!(told(&mut core, &order), Status::Accepted { .. }));
}

/// With nothing moved the part is never recalculated: no value is evidenced to route from (`REQ-ORD-2`, `INV-4`), so the
/// schedule's try answers that nothing was withdrawn, tick after tick, and no route is recorded (the probe of ADD 8).
// verifies: REQ-ORD-2, REQ-ORD-22
#[test]
fn a_part_refused_before_anything_moved_is_never_recalculated() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-no-recalc");
    floor(&mut core, EvidenceGrade::PublicRecord);
    for _ in 0..3 {
        core.tick();
        core.clock.advance(MINUTE);
    }
    assert!(
        !core
            .inputs()
            .iter()
            .any(|i| matches!(i.observed, Observed::RouteRecalculated { .. })),
        "no route was recalculated"
    );
    assert_eq!(moves_of(&core, &order), 0);
    assert_eq!(
        refusals_of(&core, &order),
        1,
        "one refusal is recorded, however often it repeats"
    );
}

/// The wait is fifteen minutes from the first refusal on the log's own clock: a tick before it ends nothing, the one at it
/// ends the order without completing, `no_route_right_now` to its customer, with no stuck declaration and no raise.
// verifies: REQ-ORD-12, REQ-ORD-4
#[test]
fn the_order_ends_once_the_wait_is_over_and_not_before() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-ends");
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    core.clock.advance(14 * MINUTE);
    core.tick();
    assert!(!ended_input(&core, &order), "inside the wait nothing ends");
    assert_eq!(state(&mut core, &order), OrderState::NotPastFirstSegment);
    core.clock.advance(MINUTE);
    core.tick();
    assert!(ended_input(&core, &order), "the wait is over");
    assert_eq!(state(&mut core, &order), OrderState::EndedWithoutCompleting);
    assert_eq!(
        told(&mut core, &order),
        Status::CantProceed {
            class: OrderRefusalClass::NoRouteRightNow
        }
    );
    assert_eq!(moves_of(&core, &order), 0, "nothing moved");
    assert!(
        !stuck_or_raised(&core, &order),
        "no stuck declaration and no raise"
    );
    // The end is Core's own, recorded with its actor.
    let ended_by_core = core.log().entries().iter().any(|(_, e)| match e {
        Entry::Verified(v) => matches!(&v.what, What::Input { input } if input.subject.order.as_str() == order.as_str() && matches!(input.observed, Observed::EndRequested {}))
            && v.who.role == rutent_contracts::core_internal::Role::Core,
        Entry::Stated(_) => false,
    });
    assert!(ended_by_core, "the end is recorded with Core as its actor");
}

/// An order ended for want of a route stays told it can't proceed across a restart: what a reopened Core tells of it is
/// what the log holds (the refusal's class), not the in-memory mark of the guard's refusal a restart loses.
// verifies: REQ-ORD-18, REQ-ORD-12
#[test]
fn a_reopened_core_tells_an_order_it_ended_can_not_proceed() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-reopened-end");
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    core.clock.advance(15 * MINUTE);
    core.tick();
    assert!(ended_input(&core, &order));
    let before = told(&mut core, &order);
    assert_eq!(
        before,
        Status::CantProceed {
            class: OrderRefusalClass::NoRouteRightNow
        }
    );
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    assert_eq!(
        told(&mut core, &order),
        before,
        "told the same after a restart"
    );
    assert_eq!(state(&mut core, &order), OrderState::EndedWithoutCompleting);
}

/// The end is decided at Core's clock, not the host's wall time: the scenario's clock is years behind the host's, and the
/// order is not ended inside its wait by it, and is ended at fifteen minutes by it; the decision's `at` is that time.
// verifies: REQ-ORD-12, NFR-6
#[test]
fn the_end_is_decided_at_cores_clock_never_the_hosts() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-clock");
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    let host = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i128;
    let cores = (core.clock.peek() / 1_000_000_000) as i128;
    assert!(
        host - cores > 24 * 3600,
        "the scenario's clock is far behind the host's wall time"
    );
    core.clock.advance(14 * MINUTE);
    core.tick();
    assert!(
        !ended_input(&core, &order),
        "the host's time is long past the wait, Core's is not"
    );
    core.clock.advance(MINUTE);
    core.tick();
    assert!(ended_input(&core, &order));
    let cores = (core.clock.peek() / 1_000_000_000) as i128;
    let decided: Vec<_> = whats(&core)
        .into_iter()
        .filter_map(|w| match w {
            What::Decide { request, .. }
                if matches!(&request.action, Action::EndOrder { order: o } if o == &order) =>
            {
                Some(request.at)
            }
            _ => None,
        })
        .collect();
    assert_eq!(decided.len(), 1, "one decision to end it");
    let at = decided[0].unix_nanos() / 1_000_000_000;
    assert!(
        (cores - at).abs() < 60,
        "decided at Core's clock ({cores}), not the host's ({host}): {at}"
    );
}

/// A restart neither resets nor shortens the clock: the wait is read from the log's first refusal, so Core reopened ten
/// minutes in still ends the order at fifteen, not at twenty-five, and not earlier.
// verifies: REQ-ORD-12, NFR-6
#[test]
fn a_restart_neither_resets_nor_shortens_the_wait() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart");
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    core.clock.advance(10 * MINUTE);
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    assert!(!ended_input(&core, &order));
    core.clock.advance(4 * MINUTE);
    core.tick();
    assert!(
        !ended_input(&core, &order),
        "fourteen minutes from the first refusal"
    );
    core.clock.advance(MINUTE);
    core.tick();
    assert!(
        ended_input(&core, &order),
        "fifteen minutes from the first refusal, restart or not"
    );
}

/// A guard that passes just before the wait is over starts the segment, and nothing ends the order afterwards, however long
/// it takes: a move of value logged forbids Core's end for good.
// verifies: REQ-ORD-12, REQ-ORD-1
#[test]
fn a_pass_just_before_the_wait_is_over_starts_the_segment_and_nothing_ends() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-passes");
    floor(&mut core, EvidenceGrade::PublicRecord);
    core.tick();
    core.clock.advance(14 * MINUTE);
    floor(&mut core, EvidenceGrade::Statement);
    core.tick();
    assert!(moves_of(&core, &order) >= 1, "the segment started");
    core.clock.advance(30 * MINUTE);
    for _ in 0..3 {
        core.tick();
    }
    assert!(
        !ended_input(&core, &order),
        "an order that moved is never ended by Core"
    );
}

/// With value at a holding account the order isn't Core's to end: the first segment settled and the next is refused, and
/// however long the guard refuses, Core records no end, no new route from an origin, and the rest is `REQ-ORD-43`'s and
/// `REQ-ORD-28`'s (today's path, unchanged).
// verifies: REQ-ORD-43, REQ-ORD-28
#[test]
fn an_order_with_value_at_a_holding_account_is_not_ended_by_core() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-holding");
    core.tick();
    assert!(moves_of(&core, &order) >= 1, "the withdrawal moved");
    floor(&mut core, EvidenceGrade::PublicRecord);
    for _ in 0..3 {
        core.tick();
        core.clock.advance(20 * MINUTE);
    }
    assert!(
        !ended_input(&core, &order),
        "Core ended an order whose value had moved"
    );
}
