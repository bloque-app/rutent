//! An order whose segment ticks while its provider's releases are held is not left stuck (`NFR-6`, `T-013-11`). This
//! file uses only what the harness offered before Core began to wait on held releases, so it compiles against the
//! code before that change and fails there on the behaviour: the order stays `accepted` once the operator has
//! confirmed the releases. A begin the platform refuses for another cause still fails the segment.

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
