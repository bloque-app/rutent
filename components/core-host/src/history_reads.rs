//! The host's reads of the log's history copy none of its entries (bloque-app/rutent#699, part 2): each adapter that
//! hands a read the history (policy's handle, the quote's `LogNow`, orchestration's journal, the mover's log) answers
//! from the log's own storage, as a view that shares it. The counter is a thread-local count of the bytes of the heap
//! blocks the thread asks for that are big enough to hold half of the log's entries, which is what a copy of the
//! history allocates; its self-check shows it sees a copy. The `#[global_allocator]` below applies to the whole
//! `rutent-core-host` lib-test binary: every unit test of the crate runs on it (it only counts, and forwards every call
//! to the system allocator).

#[path = "../tests/support/mod.rs"]
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use rutent_contracts::core_internal::calls::{GeneralEntry, Log};
use rutent_contracts::core_internal::{Entry, What};
use rutent_core_authz::funds::Recorded as PolicyRecorded;
use rutent_core_authz::stuck::Receipted;
use rutent_core_orch::quote::Recorded;
use rutent_core_orch::segments::lifecycle::Journal;
use rutent_core_orch::stuck::LogRead;

use crate::CoreHost;
use crate::holding::LogHandle;
use crate::policy::PolicyHandle;
use crate::ports::LogNow;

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
    FROM.with(|from| from.set(std::mem::size_of::<Entry>() * (entries / 2).max(1)));
    COPIED.with(|n| n.set(0));
    body();
    FROM.with(|from| from.set(0));
    COPIED.with(Cell::get)
}

/// A host with a log of a few hundred entries: the transport's records of refused calls, one each.
fn host_with_a_long_log() -> (CoreHost, usize) {
    let deployment = support::Deployment::new("history-reads");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    host.tick();
    let first = host.log().entries()[0].0.clone();
    for _ in 0..300 {
        let entry = Entry::Verified(rutent_contracts::core_internal::VerifiedEntry {
            kind: rutent_contracts::core_internal::VerifiedKind::Verified,
            who: host.core.clone(),
            what: What::RevokedCall {
                refusal: host.fresh_id(),
                login: rutent_contracts::router_api::Id::new("login-a").expect("an id"),
                asked: rutent_contracts::core_internal::Token::new("promote").expect("a token"),
                revocations: first.clone(),
            },
            when: rutent_contracts::core_internal::When {
                at: rutent_contracts::router_api::Timestamp::new("2026-01-01T00:00:00Z")
                    .expect("a time"),
                source: rutent_contracts::core_internal::TimeSource::CoreClock,
            },
            outcome: rutent_contracts::core_internal::Outcome::Observed {},
        });
        let entry = GeneralEntry::try_from(entry).expect("a general entry");
        host.general.append(&entry).expect("appended");
    }
    let entries = host.log().entries().len();
    assert!(entries >= 300, "the log holds {entries} entries");
    (host, entries)
}

// verifies: REQ-OPS-1
#[test]
fn the_hosts_adapters_read_the_history_without_copying_it() {
    let (host, entries) = host_with_a_long_log();
    let log = &host.log;

    // The counter sees a copy of this log, so a 0 below is no copy and not a counter that counts nothing.
    let copy = Cell::new(Vec::new());
    let seen = copied_by(entries, || copy.set(host.log().entries().to_vec()));
    assert!(seen >= std::mem::size_of_val(host.log().entries()));
    drop(copy);

    let mut policy = PolicyHandle::new(log);
    let copiers = std::cell::RefCell::new(Vec::new());
    let read = |what: &str, mut body: Box<dyn FnMut() + '_>| {
        let copied = copied_by(entries, &mut body);
        if copied > 0 {
            copiers
                .borrow_mut()
                .push(format!("{what} ({copied} bytes)"));
        }
    };
    read("policy's permitted", Box::new(|| drop(policy.permitted())));
    read("policy's charged", Box::new(|| drop(policy.charged())));
    read(
        "policy's registered",
        Box::new(|| drop(policy.registered())),
    );
    let (order, segment) = (
        rutent_contracts::router_api::Id::new("order-1").expect("an id"),
        rutent_contracts::router_api::Id::new("segment-1").expect("an id"),
    );
    read(
        "policy's part_of",
        Box::new(|| drop(policy.part_of(&order, &segment))),
    );
    read("policy's receipted", Box::new(|| drop(policy.receipted())));
    read(
        "the quote's LogNow::history",
        Box::new(|| drop(Recorded::history(&LogNow(log)))),
    );
    read(
        "orchestration's Journal::history",
        Box::new(|| drop(Journal::history(&host.general))),
    );
    read(
        "the mover's LogHandle::entries",
        Box::new(|| drop(LogRead::entries(&LogHandle(std::rc::Rc::clone(log))))),
    );
    assert!(
        copiers.borrow().is_empty(),
        "these copied the log's history ({entries} entries): {:?}",
        copiers.borrow()
    );
}
