//! A restart doesn't reset a carried segment's stuck clock (`REQ-ORD-29`). The restarted Core rebuilds the segment from
//! the log, and the stuck watch times it from its start effect's logged time, so time spent before the restart counts:
//! a Core that restarts more often than the stuck bound still declares a hung part stuck and warns the operator.
//! The tuple has no settlement history, so its bound is twice the advertised time ([`DECLARED`]).

mod failure_support;

use failure_support::{changes, observed};
use rutent_contracts::state_machine::{Observed, OrderState, StuckReason};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, Staged};
use rutent_scenarios::harness::{Given, Scenario, Step};
use rutent_scenarios::kit::{self, AMOUNT, DECLARED};
use serde_json::Value;

fn entries(core: &Core) -> Vec<Value> {
    core.log()
        .entries()
        .iter()
        .map(|(_, e)| serde_json::to_value(e).expect("JSON"))
        .collect()
}

/// An order killed after its effect's entry and before the begin, so its segment is carried when Core restarts, the
/// clock advanced by `before` seconds before the restart and by `after` seconds after it.
fn killed_and_restarted(
    request: &str,
    before: u64,
    after: u64,
) -> (
    Core,
    rutent_contracts::router_api::Id,
    rutent_contracts::router_api::Id,
) {
    let seed = 1;
    let scenario = Scenario::new(
        "stuck clock across a restart",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
    .when(Step::Order {
        request: request.to_owned(),
        amount: AMOUNT.to_owned(),
    });
    let (mut core, orders) = scenario.core(seed, &mut Reference);
    let order = orders[0].clone();
    core.faults.crash_before_begin = Some(0);
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| core.tick()));
    assert!(killed.is_err(), "the planted kill fell");
    assert!(
        entries(&core)
            .iter()
            .any(|e| e["kind"] == "verified" && e["what"]["action"]["order"] == order.as_str()),
        "the effect's entry is in the log"
    );
    core.advance(before);
    let core = scenario.restart(core, seed, &mut Reference);
    core.advance(after);
    let part = core.part_of(&order).expect("a part");
    (core, order, part)
}

fn declared_over_time(core: &Core, order: &rutent_contracts::router_api::Id) -> usize {
    observed(core, order)
        .into_iter()
        .filter(|o| {
            matches!(
                o,
                Observed::StuckDeclared {
                    reason: StuckReason::OverTime
                }
            )
        })
        .count()
}

/// Time before the restart counts: past 1.5 times the bound before it, the restarted Core declares the part stuck
/// 0.6 times the bound after it, once, and warns the operator.
// verifies: REQ-ORD-29
#[test]
fn a_segment_carried_past_its_bound_before_a_restart_is_declared_stuck_after_it() {
    let bound = 2 * DECLARED;
    let (mut core, order, part) =
        killed_and_restarted("req-stuck-clock", bound * 3 / 2, bound * 3 / 5);
    for _ in 0..3 {
        core.tick();
        core.flush().expect("the state machine");
    }
    assert!(core.is_stuck(&order, &part), "the part is stuck");
    assert_eq!(
        serde_json::to_value(
            core.status(&kit::customer(), &order)
                .expect("followed")
                .state
        )
        .expect("JSON"),
        "stuck",
        "the order's state is stuck"
    );
    assert_eq!(
        declared_over_time(&core, &order),
        1,
        "stuck_declared / over_time is recorded once for the part"
    );
    core.notify().expect("the notices read the log");
    assert_eq!(
        changes(&core.notices_to(&core.operator_receiver(), &order)).last(),
        Some(&("stuck_declared".to_owned(), OrderState::Stuck)),
        "the operator is warned"
    );
}

/// The other side: a part that has held for less than its bound across a kill and a restart isn't stuck. The clock
/// ran one advertised time before the restart and half of one after it, which is three quarters of the bound.
// verifies: REQ-ORD-29
#[test]
fn a_segment_carried_less_than_its_bound_across_a_restart_is_not_stuck() {
    let (mut core, order, part) = killed_and_restarted("req-not-yet", DECLARED, DECLARED / 2);
    for _ in 0..3 {
        core.tick();
        core.flush().expect("the state machine");
    }
    assert!(!core.is_stuck(&order, &part), "the part is not stuck");
    assert_eq!(
        declared_over_time(&core, &order),
        0,
        "no stuck_declared is recorded"
    );
    core.notify().expect("the notices read the log");
    assert!(
        changes(&core.notices_to(&core.operator_receiver(), &order))
            .iter()
            .all(|(change, _)| change != "stuck_declared"),
        "the operator is not warned"
    );
}

/// A start effect the reopening can't time (its logged time before the epoch; Core never writes one) doesn't restart the
/// clock, in a debug build or a release one: the segment is held unread. It is never handed over again
/// (`SegmentsError::AlreadyActed`, which `Segments::handed_over` without a flight stands for), it stays in the value in
/// flight, and it isn't rebuilt as a flight, whose start would be the reopening's own clock. The stuck watch and the operator's notice cover such a
/// segment all the same (`stuck_unread_segment.rs`, public issue #706).
// verifies: REQ-ORD-29
#[test]
fn a_start_effect_the_reopening_cannot_time_is_held_unread_not_restarted() {
    let seed = 1;
    let scenario = Scenario::new(
        "stuck clock, unreadable start",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
    .when(Step::Order {
        request: "req-unread-start".to_owned(),
        amount: AMOUNT.to_owned(),
    });
    let (mut core, orders) = scenario.core(seed, &mut Reference);
    let order = orders[0].clone();
    core.faults.crash_before_begin = Some(0);
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| core.tick()));
    assert!(killed.is_err(), "the planted kill fell");
    let effect = entries(&core)
        .into_iter()
        .find(|e| e["kind"] == "verified" && e["what"]["action"]["order"] == order.as_str())
        .expect("the effect's entry is in the log");
    let segment = rutent_contracts::router_api::Id::new(
        effect["what"]["action"]["segment"]
            .as_str()
            .expect("a segment"),
    )
    .expect("an id");
    core.advance(DECLARED);

    // The control: on the log as it is, the segment is rebuilt as a flight, timed from its start effect.
    let (read, exposed) = core.segments_reopened(false);
    assert!(
        read.in_flight(&order, &segment).is_some(),
        "rebuilt as a flight"
    );
    assert!(
        read.carried_since(&order, &segment).is_some(),
        "timed from its start"
    );
    let in_flight = exposed.totals();
    assert!(!in_flight.is_empty(), "held in flight");

    // The start effect can't be timed: held unread, in the exposures, no flight and no restarted clock.
    let (unread, exposed) = core.segments_reopened(true);
    assert!(
        unread.in_flight(&order, &segment).is_none(),
        "not rebuilt as a flight"
    );
    assert!(
        unread.carried_since(&order, &segment).is_none(),
        "no restarted clock"
    );
    assert!(
        unread.handed_over(&order, &segment),
        "held unread: never handed over again, as acted on"
    );
    assert_eq!(
        exposed.totals(),
        in_flight,
        "held in the exposures as before"
    );
}
