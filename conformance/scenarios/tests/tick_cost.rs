//! A tick's cost against the status questions an order has already had (`CORE-TICK-COST`): a few accepted orders whose
//! ramp segment waits on its provider's status, each tick asking it again and writing the question's decision, effect and
//! result. What the log's admission weighs for a tick is bounded by the open orders, not by how many questions each
//! has had. (Not claimed: the tick still copies and walks the whole history for some jobs; bloque-app/rutent#699.)

mod execution_support;
mod failure_support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::core_internal::entries_weighed;
use rutent_core_orch::segments::SegmentOutcome;
use rutent_scenarios::kit::{self, id};

const IN: &str = "sim-join-in";
const EXCHANGE: &str = "sim-join-exchange";
const QUICK: &str = "sim-join-ramp-quick";
const OUT: &str = "sim-join-out";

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

/// Held by each test that reads the admission counter, which is shared by the whole process: under `--include-ignored`
/// the measurement and the flat test share this binary's process, and one's ticks would be counted in the other's.
static COUNTER: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    COUNTER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The asks per order the measurement prints a tick at, each with the log's length.
const SIZES: [usize; 10] = [10, 100, 200, 400, 600, 800, 1000, 1600, 3000, 7000];

// verifies: REQ-AUD-14, REQ-OPS-1
#[test]
#[ignore = "a measurement: cargo test --release -p rutent-scenarios --test tick_cost -- --ignored --nocapture. It reads the process-wide admission counter, so it takes the lock the flat test takes: the two never run at once, with --include-ignored or without"]
fn measure_tick_against_cycles() {
    let _alone = alone();
    let (mut core, _orders) = ticking_three_unknown_orders();
    let _ = id;
    let _ = kit::DECLARED;
    let mut cycles = 0usize;
    for target in SIZES {
        while cycles < target {
            core.clock.advance(1);
            core.tick();
            cycles += 1;
        }
        core.clock.advance(1);
        let before = entries_weighed();
        let started = Instant::now();
        core.tick();
        eprintln!(
            "cycles_per_order={cycles} entries={} weighed_by_admission={} tick={:?}",
            core.log().entries().len(),
            entries_weighed() - before,
            started.elapsed()
        );
    }
}

/// The entries the log's admission weighs during one tick, a period on.
fn weighed_by_a_tick(core: &mut rutent_scenarios::assembly::Core) -> usize {
    core.clock.advance(1);
    let before = entries_weighed();
    core.tick();
    entries_weighed() - before
}

/// What a tick's admissions weigh does not grow with the questions the orders have been asked. With six times the
/// status questions in the log (100 against 600 per order), the four rows that read an index by their fields
/// (`permit-backs-one-effect`, `effect-has-one-result`, `status-is-asked-under-a-fresh-transaction` and
/// `nothing-cites-an-erased-statement`) make a tick weigh exactly as many entries as before: the count of entries the
/// admission of a tick's appends weighs as candidates is the same at both sizes (a deterministic count, not a time).
/// It asserts nothing of the rest of the tick, which still copies and walks the history (bloque-app/rutent#699), nor of
/// any time.
// verifies: REQ-AUD-14, REQ-OPS-1
#[test]
fn what_a_tick_admits_is_weighed_flat_as_questions_pile_up() {
    let _alone = alone();
    let (mut core, _orders) = ticking_three_unknown_orders();
    let mut asked = 0usize;
    let mut at = |core: &mut rutent_scenarios::assembly::Core, cycles: usize| {
        while asked < cycles {
            core.clock.advance(1);
            core.tick();
            asked += 1;
        }
        weighed_by_a_tick(core)
    };
    let few = at(&mut core, 100);
    let entries_few = core.log().entries().len();
    let many = at(&mut core, 600);
    let entries_many = core.log().entries().len();
    assert!(entries_many > entries_few * 3, "the log did not grow");
    assert!(few > 0, "nothing was weighed: the counter is not counting");
    assert_eq!(
        few, many,
        "a tick's admissions weighed {few} entries after 100 questions each and {many} after 600: their cost grows with the log"
    );
}

/// Counts, per thread, the small heap blocks this thread asks for. A copy of the history allocates for the strings and
/// buffers inside every entry it copies, so the count is a deterministic measure of entries copied: it does not depend
/// on time or on other threads. Blocks over [`SMALL`] bytes (the log's own vector and hash tables, which grow at
/// capacity boundaries) and reallocations are not counted.
struct Counting;

const SMALL: usize = 4096;

thread_local! {
    static SMALL_BLOCKS: Cell<usize> = const { Cell::new(0) };
}

fn count(layout: Layout) {
    if layout.size() <= SMALL {
        let _ = SMALL_BLOCKS.try_with(|n| n.set(n.get() + 1));
    }
}

// SAFETY: every call is passed to the system allocator unchanged; the count is beside it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The small blocks this thread allocates during one tick, a period on.
fn allocated_by_a_tick(core: &mut rutent_scenarios::assembly::Core) -> usize {
    core.clock.advance(1);
    let before = SMALL_BLOCKS.with(Cell::get);
    core.tick();
    SMALL_BLOCKS.with(Cell::get) - before
}

/// A tick's work is bounded by the open orders, not by the log: the same three open orders, ticked at two log lengths
/// (100 and 600 questions each), make a tick allocate exactly as many small blocks at both. A tick that copies the
/// history allocates for each entry it copies, so its count grows with the log (bloque-app/rutent#699).
// verifies: REQ-AUD-14, REQ-OPS-1
#[test]
fn what_a_tick_copies_is_flat_as_the_log_grows_at_a_fixed_number_of_open_orders() {
    let (mut core, _orders) = ticking_three_unknown_orders();
    let mut asked = 0usize;
    let mut at = |core: &mut rutent_scenarios::assembly::Core, cycles: usize| {
        while asked < cycles {
            core.clock.advance(1);
            core.tick();
            asked += 1;
        }
        allocated_by_a_tick(core)
    };
    let few = at(&mut core, 100);
    let entries_few = core.log().entries().len();
    let many = at(&mut core, 600);
    let entries_many = core.log().entries().len();
    assert!(entries_many > entries_few * 3, "the log did not grow");
    assert!(few > 0, "nothing was counted: the counter is not counting");
    assert_eq!(
        few, many,
        "a tick allocated {few} small blocks with {entries_few} entries in the log and {many} with {entries_many}: \
         its work grows with the log"
    );
}
