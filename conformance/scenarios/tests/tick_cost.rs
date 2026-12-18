//! A tick's cost against the status questions an order has already had (`CORE-TICK-COST`): a few accepted orders whose
//! ramp segment waits on its provider's status, each tick asking it again and writing the question's decision, effect and
//! result. A tick's work is bounded by the open orders, not by how many questions each has had.

mod execution_support;
mod failure_support;

use std::time::{Duration, Instant};

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_core_orch::segments::SegmentOutcome;
use rutent_scenarios::kit::{self, id};

const IN: &str = "sim-join-in";
const EXCHANGE: &str = "sim-join-exchange";
const QUICK: &str = "sim-join-ramp-quick";
const OUT: &str = "sim-join-out";

/// The bound of one tick: ten periods of a second (`tick.period_ms` and `late_after_periods` in the example settings).
const BOUND: Duration = Duration::from_secs(10);
const ORDERS: usize = 3;

fn ticking_three_unknown_orders() -> (
    rutent_scenarios::assembly::Core,
    Vec<rutent_contracts::router_api::Id>,
) {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT]);
    let mut orders = Vec::new();
    for n in 0..ORDERS {
        core.world()
            .script_for(QUICK, "transfer", Behaviour::unknown_that_failed());
        core.world()
            .script_for(QUICK, "status_query", Behaviour::act(Act::Refuse));
        let (order, ran) = run(
            &mut core,
            request(
                &format!("req-unknown-{n}"),
                &session,
                AMOUNT,
                IN,
                outer("sim-join-in-bank", "COP"),
                outer("sim-join-out-bank", "USD"),
                OUT,
                OTHER,
                "lowest_total_cost",
            ),
        );
        assert!(matches!(
            segments_of(&ran)[2].outcome,
            SegmentOutcome::Unknown(_)
        ));
        orders.push(order);
    }
    // Asked on every tick, so each tick adds one decide, effect and result per order.
    core.set_status_cadence(QUICK, 0);
    (core, orders)
}

use rutent_scenarios::kit::AMOUNT;

// verifies: REQ-AUD-14, REQ-OPS-1
#[test]
#[ignore = "a measurement: cargo test -p rutent-scenarios --test tick_cost -- --ignored --nocapture"]
fn measure_tick_against_cycles() {
    let (mut core, _orders) = ticking_three_unknown_orders();
    let _ = id;
    let _ = kit::DECLARED;
    let mut cycles = 0usize;
    for target in [1000usize, 3000, 7000] {
        while cycles < target {
            core.clock.advance(1);
            core.tick();
            cycles += 1;
        }
        core.clock.advance(1);
        let started = Instant::now();
        core.tick();
        eprintln!(
            "cycles_per_order={cycles} entries={} tick={:?}",
            core.log().entries().len(),
            started.elapsed()
        );
    }
}

/// The time of one tick now: the median of three, each a period on.
fn tick_now(core: &mut rutent_scenarios::assembly::Core) -> Duration {
    let mut took: Vec<Duration> = (0..3)
        .map(|_| {
            core.clock.advance(1);
            let started = Instant::now();
            core.tick();
            started.elapsed()
        })
        .collect();
    took.sort();
    took[1]
}

/// A tick's work is bounded by the open orders, not by the questions each has been asked: with six times the status
/// questions in the log, a tick takes about as long, nowhere near six times (let alone, as it did, thirty) and within
/// a tenth of its bound.
// verifies: REQ-AUD-14, REQ-OPS-1
#[test]
fn tick_stays_within_its_bound_as_questions_pile_up() {
    let (mut core, _orders) = ticking_three_unknown_orders();
    let mut asked = 0usize;
    let mut at = |core: &mut rutent_scenarios::assembly::Core, cycles: usize| {
        while asked < cycles {
            core.clock.advance(1);
            core.tick();
            asked += 1;
        }
        tick_now(core)
    };
    let few = at(&mut core, 100);
    let many = at(&mut core, 600);
    assert!(
        many < BOUND / 10,
        "a tick took {many:?} after 600 questions"
    );
    assert!(
        many < few * 3 + Duration::from_millis(20),
        "a tick took {few:?} after 100 questions each and {many:?} after 600: its cost grows with the log"
    );
}
