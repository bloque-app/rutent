//! The host's `Ports::history` copies none of the log's entries (`REQ-OPS-1`, bloque-app/rutent#699): the scenarios
//! assembly's test of a tick (`conformance/scenarios/tests/tick_cost.rs`) drives the assembly's own `Ports`, so this one
//! drives the host's (`Due`), with the same kind of counter: a thread-local count of the bytes of the heap blocks the
//! thread asks for that are big enough to hold half of the log's entries (at least one), which is what a copy of the history allocates.

mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use rutent_contracts::core_internal::{Entry, Receipt};
use rutent_core_host::CoreHost;
use rutent_core_host::ports::Due;
use rutent_core_orch::schedule::Ports;
use serde_json::json;
use support::Deployment;

struct Counting;

thread_local! {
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

/// The bytes `body` allocates in blocks big enough to hold half of `entries` entries.
fn copied_by(entries: usize, body: impl FnOnce()) -> usize {
    FROM.with(|from| from.set(std::mem::size_of::<(Receipt, Entry)>() * (entries / 2).max(1)));
    COPIED.with(|n| n.set(0));
    body();
    FROM.with(|from| from.set(0));
    COPIED.with(Cell::get)
}

// verifies: REQ-OPS-1
#[test]
fn the_hosts_history_copies_none_of_the_logs_entries() {
    let mut deployment = Deployment::new("history-is-not-copied");
    deployment.settings["tick"] =
        json!({ "period_ms": 1000, "late_after_periods": 1000, "failures_in_a_row": 3 });
    deployment.settings["checkpoints"]["first"] = json!("2099-01-01T00:00:00Z");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    host.tick();
    let entries = host.log().entries().len();
    assert!(
        entries >= 1,
        "the log holds {entries} entries: nothing to copy"
    );

    // The counter sees a copy of this log, so a 0 below is no copy and not a counter that counts nothing.
    let copy = Cell::new(Vec::new());
    let seen = copied_by(entries, || copy.set(host.log().entries().to_vec()));
    assert!(seen >= std::mem::size_of_val(host.log().entries()));
    drop(copy);

    let mut viewed = 0;
    let copied = copied_by(entries, || {
        let ports = Due(&mut host);
        for _ in 0..3 {
            let history = ports.history();
            viewed += history.len();
        }
    });
    assert_eq!(viewed, 3 * entries, "a view shows the whole log");
    assert_eq!(copied, 0, "the host's history copied the log");
}
