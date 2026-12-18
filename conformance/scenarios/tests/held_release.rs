//! A segment whose provider's releases are held waits to be begun (`NFR-6`, `T-013-11`). After an unclean end the
//! platform holds a provider's releases until the operator confirms them, and refuses to begin any segment of it. Core
//! reads that held state itself, before it begins a segment: it records nothing of the segment, claims no transaction,
//! makes no begin call and appends no result, and begins the segment on a tick after the confirmation. Each test runs
//! the real platform's held state, never a stand-in for it. A begin the platform refuses for any other cause still fails
//! the segment.

use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, Staged};
use rutent_scenarios::harness::{Given, Scenario, Step};
use rutent_scenarios::kit::{self, AMOUNT, RESERVE};
use rutent_scenarios::on_tick::OnTick;
use serde_json::Value;

fn entries(core: &Core) -> Vec<Value> {
    core.log()
        .entries()
        .iter()
        .map(|(_, e)| serde_json::to_value(e).expect("JSON"))
        .collect()
}

/// Whether `log`, after index `at`, holds an effect, an input or a result of `order`'s own.
fn of_order_after(log: &[Value], order: &str, at: usize) -> bool {
    let of_order = |e: &Value| {
        e["kind"] == "verified"
            && (e["what"]["action"]["order"] == order
                || e["what"]["input"]["subject"]["order"] == order)
    };
    log.iter().skip(at + 1).any(|e| {
        of_order(e)
            || (e["kind"] == "verified"
                && e["what"]["call"] == "result"
                && e["what"]["effect"]["index"]
                    .as_u64()
                    .and_then(|i| log.get(usize::try_from(i).ok()?))
                    .is_some_and(of_order))
    })
}

/// An order accepted while the platform holds its provider's releases: a tick before the confirmation writes nothing of
/// it, claims nothing and says the segment waits; the confirmation, then a tick, begins it, and it is delivered.
// verifies: NFR-6
#[test]
fn a_segment_whose_provider_is_held_waits_and_is_begun_after_the_confirmation() {
    for seed in [1, 7] {
        let scenario = Scenario::new(
            "held before begin",
            "AC-28",
            Given::one_reserve(Staged::AtOnce),
        )
        .when(Step::Order {
            request: "req-held-wait".to_owned(),
            amount: AMOUNT.to_owned(),
        });
        let (core, orders) = scenario.core(seed, &mut Reference);
        let order = orders[0].clone();
        // The platform restarts with its releases held; the order, accepted before, has begun nothing.
        let mut core = scenario.restart_holding(core, seed, &mut Reference);
        assert!(
            core.fleet()
                .platform
                .awaiting_confirmation(RESERVE)
                .is_some(),
            "seed {seed}: the reserve's releases are held"
        );
        let before = entries(&core);
        let received = core.operations_received(RESERVE);
        let kept = core.kept_moves();

        for tick in 0..2 {
            let round = core.tick();
            let waited: Vec<_> = round
                .runs
                .parts
                .iter()
                .filter(|p| p.order == order)
                .filter_map(|p| p.waiting_on_release.clone())
                .collect();
            assert_eq!(
                waited.len(),
                1,
                "seed {seed}, tick {tick}: the part says its segment waits"
            );
            assert_eq!(
                waited[0].1.as_str(),
                RESERVE,
                "seed {seed}: for its provider"
            );
            assert!(
                !of_order_after(&entries(&core), order.as_str(), before.len() - 1),
                "seed {seed}, tick {tick}: no effect, input or result of the order is appended"
            );
            assert_eq!(core.kept_moves(), kept, "seed {seed}: no move is claimed");
            assert_eq!(
                core.operations_received(RESERVE),
                received,
                "seed {seed}: nothing reached the provider"
            );
        }
        let state = core.status(&kit::customer(), &order).expect("followed");
        assert_eq!(
            serde_json::to_value(state.state).expect("JSON"),
            "not_past_first_segment",
            "seed {seed}: the order stays at its first segment while it waits"
        );

        core.confirm_releases().expect("the operator confirms");
        let ran = core.ran_on_tick(&order).expect("the order runs");
        assert!(!ran.is_empty(), "seed {seed}: the segment is begun after");
        core.flush()
            .expect("the state machine takes what the log did");
        let state = core.status(&kit::customer(), &order).expect("followed");
        assert_eq!(
            serde_json::to_value(state.state).expect("JSON"),
            "complete",
            "seed {seed}: the order is delivered"
        );
    }
}

/// A begin the platform refuses for another cause than held releases fails the segment as it always did: Core reads the
/// held state before the begin and never takes a refusal for it.
// verifies: NFR-6
#[test]
fn a_begin_refused_for_another_cause_still_fails_the_segment() {
    let (mut core, orders) = Scenario::new(
        "begin refused, not held",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
    .when(Step::Order {
        request: "req-refused".to_owned(),
        amount: AMOUNT.to_owned(),
    })
    .core(1, &mut Reference);
    let order = orders[0].clone();
    assert!(
        core.fleet()
            .platform
            .awaiting_confirmation(RESERVE)
            .is_none()
    );
    core.faults.refuse_begin = Some(0);
    let ran = core.ran_on_tick(&order).expect("the order runs");
    let Some(rutent_core_orch::segments::Ran::Segments(done)) = ran.first() else {
        panic!("a part ran: {ran:?}");
    };
    assert!(
        matches!(
            done.first().map(|d| &d.outcome),
            Some(rutent_core_orch::segments::SegmentOutcome::NotHandedOver(
                rutent_contracts::module_interface::PlatformRefusal::Unavailable
            ))
        ),
        "the segment fails as not handed over: {done:?}"
    );
}

/// Whether the log holds an effect entry of `order`'s own.
fn has_effect_of(log: &[Value], order: &str) -> bool {
    log.iter()
        .any(|e| e["kind"] == "verified" && e["what"]["action"]["order"] == order)
}

/// The behaviour, on the log, the held provider and the order's status alone: an order whose segment ticks while its
/// provider's releases are held is not left `accepted`. Nothing of it is written while the releases are held, and once
/// the operator confirms them the order is delivered.
// verifies: NFR-6
#[test]
fn an_order_ticked_while_its_provider_is_held_is_not_left_stuck() {
    let seed = 1;
    let scenario = Scenario::new(
        "held, not stuck",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
    .when(Step::Order {
        request: "req-held-stuck".to_owned(),
        amount: AMOUNT.to_owned(),
    });
    let (core, orders) = scenario.core(seed, &mut Reference);
    let order = orders[0].clone();
    let mut core = scenario.restart_holding(core, seed, &mut Reference);
    assert!(
        core.fleet()
            .platform
            .awaiting_confirmation(RESERVE)
            .is_some()
    );
    let before = entries(&core).len();
    core.tick();
    assert!(
        !of_order_after(&entries(&core), order.as_str(), before - 1),
        "a tick while the provider is held writes nothing of the order"
    );
    assert_eq!(core.operations_received(RESERVE), 0);
    core.confirm_releases().expect("the operator confirms");
    core.tick();
    core.flush()
        .expect("the state machine takes what the log did");
    let state = core.status(&kit::customer(), &order).expect("followed");
    assert_eq!(
        serde_json::to_value(state.state).expect("JSON"),
        "complete",
        "the order is delivered, not left accepted"
    );
}

/// A segment that already failed, for a cause that isn't a hold, stays failed when its provider is held afterwards and
/// confirmed: it isn't reopened, no second effect is recorded and no line says it waits.
// verifies: NFR-6
#[test]
fn a_segment_that_already_failed_is_not_reopened_by_a_later_hold() {
    let seed = 1;
    let scenario = Scenario::new(
        "failed, then held",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
    .when(Step::Order {
        request: "req-failed-held".to_owned(),
        amount: AMOUNT.to_owned(),
    });
    let (mut core, orders) = scenario.core(seed, &mut Reference);
    let order = orders[0].clone();
    core.faults.refuse_begin = Some(0);
    let ran = core.ran_on_tick(&order).expect("the order runs");
    let Some(rutent_core_orch::segments::Ran::Segments(done)) = ran.first() else {
        panic!("a part ran: {ran:?}");
    };
    assert!(
        matches!(
            done.first().map(|d| &d.outcome),
            Some(rutent_core_orch::segments::SegmentOutcome::NotHandedOver(
                rutent_contracts::module_interface::PlatformRefusal::Unavailable
            ))
        ),
        "the segment fails as not handed over: {done:?}"
    );
    core.flush().expect("the state machine");
    let failed = serde_json::to_value(
        core.status(&kit::customer(), &order)
            .expect("followed")
            .state,
    )
    .expect("JSON");

    // The platform restarts uncleanly: the provider is held, the order's failed segment is in the log.
    let mut core = scenario.restart_holding(core, seed, &mut Reference);
    assert!(
        core.fleet()
            .platform
            .awaiting_confirmation(RESERVE)
            .is_some()
    );
    core.confirm_releases().expect("the operator confirms");
    let before = entries(&core).len();
    let round = core.tick();
    assert!(
        round
            .runs
            .parts
            .iter()
            .filter(|p| p.order == order)
            .all(|p| p.waiting_on_release.is_none()),
        "no waiting line for a segment that failed"
    );
    core.flush().expect("the state machine");
    // What the tick writes of the order is its reads of the holding and the node's record, never a second move.
    let appended = entries(&core)[before..].to_vec();
    assert!(
        appended.iter().all(|e| e["what"]["call"] != "effect"
            || e["what"]["action"]["kind"]
                .as_str()
                .is_some_and(|k| k.starts_with("read_"))),
        "no second effect of the segment: {appended:?}"
    );
    assert_eq!(
        serde_json::to_value(
            core.status(&kit::customer(), &order)
                .expect("followed")
                .state
        )
        .expect("JSON"),
        failed,
        "the order stays as it ended"
    );
}

/// A hold arises only on the platform's unclean restart, which drops every flight of Core's (flights are memory only).
/// Killed after the effect's entry and before the begin, the restarted Core holds the effect as acted and recovers it on
/// its own path, never begun again: a hold changes nothing there. The order ends as it does after a restart whose
/// releases are confirmed, and no segment is reported as waiting, since the pre-check is not on that path.
// verifies: NFR-6
#[test]
fn a_kill_between_the_effect_entry_and_the_begin_is_the_same_held_or_not() {
    let seed = 1;
    let mut ends = Vec::new();
    for held in [true, false] {
        let scenario = Scenario::new(
            "killed before begin",
            "AC-28",
            Given::one_reserve(Staged::AtOnce),
        )
        .when(Step::Order {
            request: "req-killed-begin".to_owned(),
            amount: AMOUNT.to_owned(),
        });
        let (mut core, orders) = scenario.core(seed, &mut Reference);
        let order = orders[0].clone();
        core.faults.crash_before_begin = Some(0);
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| core.tick()));
        assert!(killed.is_err(), "the planted kill fell");
        assert!(
            has_effect_of(&entries(&core), order.as_str()),
            "the effect's entry is in the log"
        );
        let mut core = if held {
            scenario.restart_holding(core, seed, &mut Reference)
        } else {
            scenario.restart(core, seed, &mut Reference)
        };
        assert_eq!(
            core.fleet()
                .platform
                .awaiting_confirmation(RESERVE)
                .is_some(),
            held
        );
        let round = core.tick();
        assert!(
            round
                .runs
                .parts
                .iter()
                .filter(|p| p.order == order)
                .all(|p| p.waiting_on_release.is_none()),
            "held {held}: no segment waits on the pre-check"
        );
        if held {
            core.confirm_releases().expect("the operator confirms");
        }
        core.ran_on_tick(&order).expect("the order runs");
        core.flush().expect("the state machine");
        let state = core.status(&kit::customer(), &order).expect("followed");
        ends.push(serde_json::to_value(state.state).expect("JSON"));
    }
    assert_eq!(ends[0], ends[1], "a hold changes nothing in this window");
}
