//! A tick's cost against the status questions an order has already had (`CORE-TICK-COST`): a few accepted orders whose
//! ramp segment waits on its provider's status, each tick asking it again and writing the question's decision, effect and
//! result. What the log's admission weighs for a tick is bounded by the open orders, not by how many questions each
//! has had. What a tick copies of the history is flat too, at a fixed number of open orders. (Not claimed: the walks a
//! tick still makes over the history, in `Reversals::follow` and in row helpers, nor the copies a hand-on makes;
//! bloque-app/rutent#699.)

mod execution_support;
mod failure_support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::core_internal::{What, entries_weighed, frozen_while_viewed};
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

/// No job asked for the history while it held another view of it, since `before`: every tick of the test (the three
/// orders each go through `ask_unknown` on every tick) took its views one at a time. A second `frozen` under a live view
/// cannot make room, so past the store's end it clones the run (bloque-app/rutent#699).
fn assert_nested_views_none(before: usize) {
    assert_eq!(
        frozen_while_viewed() - before,
        0,
        "a job asked for the history while it held a view of it: its second `frozen` could not make room"
    );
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
    let nested_before = frozen_while_viewed();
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
    assert_nested_views_none(nested_before);
}

/// Counts, per thread, the bytes of the heap blocks this thread asks for that are big enough to hold half of the log's
/// entries: what a copy of the history (a `Vec` of its entries, or of its parts) allocates for itself. Nothing else a
/// tick allocates is that big, except the log's own storage when it grows: the measurement gives the log room first
/// (`give_the_log_room`), so that no tick measured grows it. It is a deterministic measure, with no time and no other
/// thread in it.
struct Counting;

thread_local! {
    /// The size from which a block counts; 0 when nothing is being counted.
    static FROM: Cell<usize> = const { Cell::new(0) };
    static COPIED: Cell<usize> = const { Cell::new(0) };
}

fn count(layout: Layout) {
    let _ = FROM.try_with(|from| {
        if from.get() > 0 && layout.size() >= from.get() {
            let _ = COPIED.try_with(|n| n.set(n.get() + layout.size()));
        }
    });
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
        if new_size > layout.size() {
            count(Layout::from_size_align(new_size, layout.align()).unwrap_or(layout));
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The bytes each of three ticks in a row allocates in blocks big enough to be a copy of the history, after the log is
/// given room for them: every tick is counted, none is the least of anything.
fn copied_by_each_of_three_ticks(core: &mut rutent_scenarios::assembly::Core) -> [usize; 3] {
    use rutent_contracts::core_internal::{Entry, Receipt};
    // Room well past what the log keeps ahead of itself (a tenth of its length and 512), and past what three ticks append.
    let room = core.log().entries().len() / 10 + 4096;
    core.give_the_log_room(room);
    let mut copied = [0usize; 3];
    for each in &mut copied {
        core.clock.advance(1);
        FROM.with(|from| {
            from.set(std::mem::size_of::<(Receipt, Entry)>() * (core.log().entries().len() / 2))
        });
        COPIED.with(|n| n.set(0));
        core.tick();
        FROM.with(|from| from.set(0));
        *each = COPIED.with(Cell::get);
    }
    copied
}

/// (Both tests below take the lock too: their ticks would be counted by the admission test.)
///
/// The counter sees a copy of the history: one taken here is counted, so a count of 0 below means no copy, not a
/// counter that counts nothing.
// verifies: REQ-OPS-1
#[test]
fn the_counter_sees_a_copy_of_the_history() {
    let _alone = alone();
    use rutent_contracts::core_internal::{Entry, Receipt};
    let (mut core, _orders) = ticking_three_unknown_orders();
    core.clock.advance(1);
    core.tick();
    let len = core.log().entries().len();
    FROM.with(|from| from.set(std::mem::size_of::<(Receipt, Entry)>() * (len / 2)));
    COPIED.with(|n| n.set(0));
    let copy: Vec<(Receipt, Entry)> = core.log().entries().to_vec();
    FROM.with(|from| from.set(0));
    assert_eq!(copy.len(), len);
    assert!(COPIED.with(Cell::get) >= std::mem::size_of_val(core.log().entries()));
}

/// What a tick copies of the history is nothing, at any log length: the same three open orders, ticked at two log
/// lengths (100 and 600 questions each), make each of three ticks at each length allocate 0 bytes in history-sized
/// blocks. A tick that copies the history allocates the history's size at each copy, so its figure is not 0 and grows
/// with the log (bloque-app/rutent#699). Not claimed: the walks a tick still makes over the history, which allocate
/// small blocks.
///
/// What it drives is the scenarios assembly's `Ports` (`conformance/scenarios/src/assembly/schedule.rs`), through the
/// real assembled Core's `tick()`; the host's `Ports::history` is checked by `core-host`'s own test
/// (`components/core-host/tests/history_is_not_copied.rs`) with the same counter.
// verifies: REQ-AUD-14, REQ-OPS-1
#[test]
fn what_a_tick_copies_of_the_history_is_nothing_at_any_log_length_with_a_fixed_number_of_open_orders()
 {
    let _alone = alone();
    let nested_before = frozen_while_viewed();
    let (mut core, _orders) = ticking_three_unknown_orders();
    let mut asked = 0usize;
    let mut at = |core: &mut rutent_scenarios::assembly::Core, cycles: usize| {
        while asked < cycles {
            core.clock.advance(1);
            core.tick();
            asked += 1;
        }
        copied_by_each_of_three_ticks(core)
    };
    let few = at(&mut core, 100);
    let entries_few = core.log().entries().len();
    let many = at(&mut core, 600);
    let entries_many = core.log().entries().len();
    assert!(entries_many > entries_few * 3, "the log did not grow");
    assert_eq!(
        few, [0; 3],
        "ticks allocated {few:?} bytes in history-sized blocks with {entries_few} entries in the log: they copy the \
         history"
    );
    assert_eq!(
        many, [0; 3],
        "ticks allocated {many:?} bytes in history-sized blocks with {entries_many} entries in the log: they copy the \
         history"
    );
    assert_nested_views_none(nested_before);
}

/// An order run to its last segment confirms its destination first (`REQ-ORD-24`): `run_route` runs the part, finds it
/// asked to confirm, and `confirm_destination` asks for the history again. It must not do that while `run_route`'s own
/// view of the history is alive (bloque-app/rutent#699): the guard stays at 0 through the order's run and the ticks after.
// verifies: REQ-OPS-1
#[test]
fn an_order_run_to_its_last_segment_asks_for_the_history_one_view_at_a_time() {
    let _alone = alone();
    let nested_before = frozen_while_viewed();
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT]);
    let (order, ran) = run(
        &mut core,
        request(
            "req-confirmed",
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
    assert!(!ran.is_empty(), "the order did not run");
    for _ in 0..3 {
        core.clock.advance(1);
        core.tick();
    }
    // Acceptance writes a `DestinationCheck` too (`segment: None`, `intake/mod.rs`); only `confirm_destination` writes one
    // that names the segment about to move value (`run.rs`, `segment: Some(_)`). So this holds only if `run_route` got
    // as far as `confirm_destination` for this order.
    assert!(
        core.verified_whats().iter().any(|w| matches!(
            w,
            What::DestinationCheck { order: o, segment: Some(_), .. } if o == &order
        )),
        "the run never wrote a last-moment destination check for the order, so it did not reach `confirm_destination`"
    );
    assert_nested_views_none(nested_before);
}

/// The bytes `body` allocates in blocks big enough to be a copy of the log's history (three quarters of its entries).
fn copied_by(
    core: &mut rutent_scenarios::assembly::Core,
    body: impl FnOnce(&mut rutent_scenarios::assembly::Core),
) -> usize {
    use rutent_contracts::core_internal::Entry;
    let len = core.log().entries().len();
    FROM.with(|from| from.set(std::mem::size_of::<Entry>() * len * 3 / 4));
    COPIED.with(|n| n.set(0));
    body(core);
    FROM.with(|from| from.set(0));
    COPIED.with(Cell::get)
}

/// The scenarios assembly's other reads of the history (the notices' read, the charges rebuilt from the log, the reader
/// host's move, the arrivals' open orders) copy none of it either (bloque-app/rutent#699, part 2): each is a view of
/// the log's own storage, as the ticks' are. The same counter as the tick's.
// verifies: REQ-OPS-1
#[test]
fn the_assemblys_other_reads_of_the_history_copy_none_of_it() {
    let _alone = alone();
    let (mut core, _orders) = ticking_three_unknown_orders();
    for _ in 0..50 {
        core.clock.advance(1);
        core.tick();
    }
    let mut copiers = Vec::new();
    let mut read = |what: &str, body: &dyn Fn(&mut rutent_scenarios::assembly::Core)| {
        let copied = copied_by(&mut core, body);
        if copied > 0 {
            copiers.push(format!("{what} ({copied} bytes)"));
        }
    };
    read("notify", &|core| {
        let _ = core.notify();
    });
    read("charges_rebuilt_from_log", &|core| {
        core.charges_rebuilt_from_log()
    });
    read("move_reader_host", &|core| {
        core.move_reader_host("127.0.0.1:9".parse().expect("an address"))
    });
    assert!(
        copiers.is_empty(),
        "these copied the log's history: {copiers:?}"
    );
}
