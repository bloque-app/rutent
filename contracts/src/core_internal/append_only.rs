//! An append-only run of values that a reader can freeze without copying (`REQ-OPS-1`, bloque-app/rutent#699).
//!
//! [`AppendOnly`] is the writer: it pushes in place and reads as a slice. [`Frozen`] is a reader's view of the first
//! `len` values it held when it was taken: it shares the writer's storage, reads as the same slice, and never sees a
//! later push. Taking one costs a pointer, however long the run is; no value is copied. A value, once pushed, is never
//! moved, changed or dropped while a view of it lives: pushing writes only past every view's length, and growing past
//! the storage's capacity allocates new storage and leaves the old one to the views that still read it.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::fmt;
use core::mem::MaybeUninit;
use core::ops::Deref;

#[cfg(not(target_has_atomic = "ptr"))]
use alloc::rc::Rc as Arc;
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc;

/// How many slots of a store hold a value: an atomic where the target has them, so a log can move between threads, and
/// a plain cell where it has none (a single-threaded target, whose `Rc` is the share).
struct Filled {
    #[cfg(target_has_atomic = "ptr")]
    at: core::sync::atomic::AtomicUsize,
    #[cfg(not(target_has_atomic = "ptr"))]
    at: core::cell::Cell<usize>,
}

impl Filled {
    fn new(n: usize) -> Self {
        #[cfg(target_has_atomic = "ptr")]
        let at = core::sync::atomic::AtomicUsize::new(n);
        #[cfg(not(target_has_atomic = "ptr"))]
        let at = core::cell::Cell::new(n);
        Filled { at }
    }
    fn get(&self) -> usize {
        #[cfg(target_has_atomic = "ptr")]
        return self.at.load(core::sync::atomic::Ordering::Acquire);
        #[cfg(not(target_has_atomic = "ptr"))]
        return self.at.get();
    }
    fn set(&self, n: usize) {
        #[cfg(target_has_atomic = "ptr")]
        self.at.store(n, core::sync::atomic::Ordering::Release);
        #[cfg(not(target_has_atomic = "ptr"))]
        self.at.set(n);
    }
}

/// A fixed-capacity store of values, written once each, front to back.
struct Store<T> {
    slots: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// How many slots, from the front, hold a value.
    filled: Filled,
}

// SAFETY: a slot is written once, by the one `AppendOnly` that holds the store for writing, and only a slot no view
// covers: a view covers only the slots below its own `len`, which is no more than what was filled when it was taken, and
// a push writes the slot at `filled`, at or past every view's `len`. A slot below a view's `len` is never written again,
// so a read of it races with nothing. A view sent to another thread is ordered after the writes it covers by the send
// itself (the spawn, the channel or the lock that carries it); the readers never load `filled` (except a `debug_assert!`). So sharing the store
// across threads is as safe as sharing `&T`. `Send` needs no impl: the store owns its values as a `Vec<T>` does, so it
// is `Send` when `T` is, by itself.
#[cfg(target_has_atomic = "ptr")]
unsafe impl<T: Send + Sync> Sync for Store<T> {}

impl<T> Store<T> {
    fn with_capacity(capacity: usize) -> Self {
        Store {
            slots: (0..capacity)
                .map(|_| UnsafeCell::new(MaybeUninit::uninit()))
                .collect(),
            filled: Filled::new(0),
        }
    }

    fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// The first `len` values, `len` being no more than what a reader saw filled.
    fn first(&self, len: usize) -> &[T] {
        debug_assert!(len <= self.filled.get());
        // SAFETY: slots `..len` hold values (`len <= filled`), written before `filled` reached them and never written
        // again; `UnsafeCell<MaybeUninit<T>>` has the layout of `T`, and the slots lie in one allocation.
        unsafe { core::slice::from_raw_parts(self.slots.as_ptr().cast::<T>(), len) }
    }

    /// Writes `value` in the next slot.
    ///
    /// # Safety
    ///
    /// The caller is the store's sole writer: no other call of `put` on this store runs at the same time, or can (the
    /// store is held for writing by one `AppendOnly`, or is still being built and held by no one else). The caller has
    /// also checked there is room, though a push past the capacity is caught by an `assert!` and does not write.
    unsafe fn put(&self, value: T) {
        let at = self.filled.get();
        assert!(at < self.capacity(), "a push past a store's capacity");
        // SAFETY: slot `at` is not filled, so no view reaches it (a view covers only slots below its own `len`, at or
        // below `filled`), and the caller is the sole writer, per this function's contract.
        unsafe { (*self.slots[at].get()).write(value) };
        self.filled.set(at + 1);
    }
}

impl<T> Drop for Store<T> {
    fn drop(&mut self) {
        let filled = self.filled.get();
        // SAFETY: slots `..filled` hold values nothing else owns, and no view is left (each holds the store).
        unsafe {
            let first =
                core::ptr::slice_from_raw_parts_mut(self.slots.as_mut_ptr().cast::<T>(), filled);
            core::ptr::drop_in_place(first);
        }
    }
}

// How many times, on this thread, [`AppendOnly::frozen`] was called while another view of the same store was alive (the
// store's share count above one at the call): a job that asks for the history a second time before it has let go of the
// first. Making room then would clone the run, so `frozen` skips it, which is why such a call is a defect to count and
// not a cost to pay. It is a counter for tests, which read it before and after a tick (or a call) and assert it did not
// move. It is per thread (with the `std` feature; without it, a single process-wide count where the target has atomics,
// else 0), so a test reads only the calls its own thread made: Core's jobs run on the thread that ticks it, so a test
// that ticks its own Core sees its own nested views and no other test's. The count is of `frozen` only: the fallback
// `view()` of `Ports::history` (taken under a shared borrow of the log) is not counted.
#[cfg(feature = "std")]
std::thread_local! {
    static FROZEN_WHILE_VIEWED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}
#[cfg(all(not(feature = "std"), target_has_atomic = "ptr"))]
static FROZEN_WHILE_VIEWED: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

/// The value of this thread's count of `frozen` calls made while another view of the same store was alive: a job that
/// asked for the history again before letting go of the first view. Per thread with the `std` feature (a test that ticks
/// its own Core reads only its own calls, as Core's jobs run on the ticking thread); otherwise process-wide where the
/// target has atomics, else 0. It counts `frozen` only, not the `view()` fallback of `Ports::history`.
pub fn frozen_while_viewed() -> usize {
    #[cfg(feature = "std")]
    return FROZEN_WHILE_VIEWED.with(core::cell::Cell::get);
    #[cfg(all(not(feature = "std"), target_has_atomic = "ptr"))]
    return FROZEN_WHILE_VIEWED.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(all(not(feature = "std"), not(target_has_atomic = "ptr")))]
    0
}

fn count_frozen_while_viewed() {
    #[cfg(feature = "std")]
    FROZEN_WHILE_VIEWED.with(|n| n.set(n.get() + 1));
    #[cfg(all(not(feature = "std"), target_has_atomic = "ptr"))]
    FROZEN_WHILE_VIEWED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

// How many times, on this thread, the run was cloned to grow (the store moved to new storage while a view still read the
// old one): the cost [`AppendOnly::frozen`] makes room ahead to avoid. A counter for tests, like the one above, per thread
// with the `std` feature; without it, a single process-wide count where the target has atomics, else 0.
#[cfg(feature = "std")]
std::thread_local! {
    static CLONED_TO_GROW: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}
#[cfg(all(not(feature = "std"), target_has_atomic = "ptr"))]
static CLONED_TO_GROW: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// This thread's count of the times a run was cloned to make room, because a view of it was held when its store filled
/// (per thread with the `std` feature, otherwise process-wide where the target has atomics, else 0). A test reads it
/// before and after a job and asserts it did not move.
pub fn cloned_to_grow() -> usize {
    #[cfg(feature = "std")]
    return CLONED_TO_GROW.with(core::cell::Cell::get);
    #[cfg(all(not(feature = "std"), target_has_atomic = "ptr"))]
    return CLONED_TO_GROW.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(all(not(feature = "std"), not(target_has_atomic = "ptr")))]
    0
}

fn count_cloned_to_grow() {
    #[cfg(feature = "std")]
    CLONED_TO_GROW.with(|n| n.set(n.get() + 1));
    #[cfg(all(not(feature = "std"), target_has_atomic = "ptr"))]
    CLONED_TO_GROW.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

/// The room kept ahead of the run when it grows: a tenth of its length, and at least this many values.
const MIN_ROOM: usize = 1024;

/// The writer of an append-only run: pushes in place, reads as a slice, and gives [`Frozen`] views of what it holds.
///
/// It must never be `Clone` (nor `Copy`): a second handle that could push would be a second writer to the same store,
/// and `Store::put` is sound only for a sole writer. A new writer is made by moving to a new store (as `grow` does), not
/// by copying the handle.
pub struct AppendOnly<T> {
    store: Arc<Store<T>>,
    len: usize,
}

impl<T> Default for AppendOnly<T> {
    fn default() -> Self {
        AppendOnly {
            store: Arc::new(Store::with_capacity(MIN_ROOM)),
            len: 0,
        }
    }
}

impl<T: Clone> AppendOnly<T> {
    /// Moves to a store with room for `room` more values, keeping the first `len`. The values move where nothing else
    /// reads the old store, and are cloned where a view still does (the old store is then left to it).
    fn grow(&mut self, room: usize) {
        let new = Store::with_capacity(self.len + room);
        match Arc::get_mut(&mut self.store) {
            Some(old) => {
                // SAFETY: nothing else holds the old store, so its first `len` values are ours to move; it is told it
                // holds none, so it drops none, and the new store is told it holds `len`.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        old.slots.as_ptr().cast::<T>(),
                        new.slots.as_ptr().cast::<T>() as *mut T,
                        self.len,
                    );
                }
                old.filled.set(0);
            }
            None => {
                count_cloned_to_grow();
                for value in self.store.first(self.len) {
                    // SAFETY: `new` is a store built here, held by no one else, so this call is its sole writer; it has
                    // `self.len + room` slots and at most `self.len` are written.
                    unsafe { new.put(value.clone()) };
                }
                self.store = Arc::new(new);
                return;
            }
        }
        new.filled.set(self.len);
        self.store = Arc::new(new);
    }

    /// Appends `value`. Growing past the store's room allocates a new store.
    pub fn push(&mut self, value: T) {
        if self.len == self.store.capacity() {
            self.grow(self.len / 10 + MIN_ROOM);
        }
        // SAFETY: `self` is the one `AppendOnly` that holds this store for writing (it is not `Clone`, and a view
        // writes nothing), and `&mut self` makes this the only push running; the room was checked just above.
        unsafe { self.store.put(value) };
        self.len += 1;
    }

    /// Makes room for `room` more values, so that pushing them allocates nothing: where the store has less, it moves to
    /// one that has that much (the values move where no view reads the old store, and are cloned where one does).
    /// Used by the tick-cost test (`conformance/scenarios/tests/tick_cost.rs`, through `AuditLog::reserve` and
    /// `Core::give_the_log_room`), so that no tick it measures is the one where the log's storage grows.
    pub fn reserve(&mut self, room: usize) {
        if self.store.capacity() - self.len < room {
            self.grow(room);
        }
    }

    /// A view of the values held now, which shares them and sees no later push. Room is made first where the run is
    /// near its store's end and no view is held, so that the appends of one pass over it do not clone the run: where a
    /// view is held, making room would clone, so it is left to a later call (or to the push that fills the store).
    pub fn frozen(&mut self) -> Frozen<T> {
        if Arc::strong_count(&self.store) > 1 {
            count_frozen_while_viewed();
        }
        if Arc::strong_count(&self.store) == 1
            && self.store.capacity() - self.len < self.len / 10 + MIN_ROOM / 2
        {
            self.grow(self.len / 10 + MIN_ROOM);
        }
        self.view()
    }
}

impl<T> AppendOnly<T> {
    /// A view of the values held now, without making room: for a read that appends nothing.
    pub fn view(&self) -> Frozen<T> {
        Frozen {
            store: Arc::clone(&self.store),
            len: self.len,
        }
    }
}

impl<T> Deref for AppendOnly<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.store.first(self.len)
    }
}

impl<T: Clone> From<Vec<T>> for AppendOnly<T> {
    fn from(values: Vec<T>) -> Self {
        let mut run = AppendOnly {
            store: Arc::new(Store::with_capacity(
                values.len() + values.len() / 10 + MIN_ROOM,
            )),
            len: 0,
        };
        for value in values {
            // SAFETY: `run` was just made and holds its store for writing, nothing else has it (no view yet), and the
            // store has room for every value (`values.len()` plus room).
            unsafe { run.store.put(value) };
            run.len += 1;
        }
        run
    }
}

impl<T: fmt::Debug> fmt::Debug for AppendOnly<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// A reader's view of an append-only run as it was when taken: the same values in the same order, however much is
/// appended after. Cloning one copies a pointer.
pub struct Frozen<T> {
    store: Arc<Store<T>>,
    len: usize,
}

impl<T> Clone for Frozen<T> {
    fn clone(&self) -> Self {
        Frozen {
            store: Arc::clone(&self.store),
            len: self.len,
        }
    }
}

impl<T> Deref for Frozen<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.store.first(self.len)
    }
}

impl<'a, T> IntoIterator for &'a Frozen<T> {
    type Item = &'a T;
    type IntoIter = core::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Clone> From<Vec<T>> for Frozen<T> {
    fn from(values: Vec<T>) -> Self {
        AppendOnly::from(values).view()
    }
}

impl<T: fmt::Debug> fmt::Debug for Frozen<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::rc::Rc;
    use alloc::string::{String, ToString};

    // verifies: REQ-OPS-1
    #[test]
    fn a_view_keeps_what_it_saw_across_pushes_and_growth() {
        let mut run: AppendOnly<String> = AppendOnly::default();
        for n in 0..10 {
            run.push(n.to_string());
        }
        let early = run.view();
        for n in 10..5000 {
            run.push(n.to_string());
        }
        assert_eq!(early.len(), 10);
        assert_eq!(early[9], "9");
        assert_eq!(run.len(), 5000);
        assert_eq!(run[4999], "4999");
        assert!(run.starts_with(&early));
    }

    // verifies: REQ-OPS-1
    #[test]
    fn a_view_taken_with_room_survives_the_pass_that_appends() {
        let mut run: AppendOnly<String> =
            (0..2000).map(|n| n.to_string()).collect::<Vec<_>>().into();
        let view = run.frozen();
        for n in 0..500 {
            run.push(format!("late-{n}"));
        }
        assert_eq!(view.len(), 2000);
        assert_eq!(run.len(), 2500);
        assert!(
            Arc::ptr_eq(&run.store, &view.store),
            "the pass cloned the run"
        );
    }

    // verifies: REQ-OPS-1
    #[test]
    fn dropping_runs_and_views_drops_each_value_once() {
        let mark = Rc::new(());
        let mut run: AppendOnly<Rc<()>> = AppendOnly::default();
        for _ in 0..3000 {
            run.push(Rc::clone(&mark));
        }
        let view = run.view();
        for _ in 0..3000 {
            run.push(Rc::clone(&mark));
        }
        drop(run);
        assert_eq!(view.len(), 3000);
        drop(view);
        assert_eq!(Rc::strong_count(&mark), 1);
    }

    // verifies: REQ-OPS-1
    #[test]
    fn a_second_view_taken_while_the_first_lives_does_not_clone_the_run() {
        // A job that asks for the history twice, keeping the first view (`Ports::history` is `frozen`, here the first
        // taken when the run still had room): the run is near its store's end, so the second `frozen` would make room, and cannot move the values under the first
        // view, so it would clone the whole run on a tick.
        let mut run: AppendOnly<String> =
            (0..2000).map(|n| n.to_string()).collect::<Vec<_>>().into();
        for n in 0..600 {
            run.push(format!("late-{n}"));
        }
        let first = run.view();
        let second = run.frozen();
        assert_eq!(second.len(), first.len());
        assert!(
            Arc::ptr_eq(&first.store, &second.store),
            "the second view cloned the run"
        );
        run.push("after".to_string());
        assert!(
            Arc::ptr_eq(&first.store, &run.store),
            "a push after the second view cloned the run"
        );
    }

    use alloc::vec;
    use core::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    // verifies: REQ-OPS-1
    #[test]
    fn a_view_read_on_another_thread_while_the_writer_pushes_and_grows() {
        let mut run: AppendOnly<String> = AppendOnly::default();
        for n in 0..50 {
            run.push(n.to_string());
        }
        let view = run.view();
        let reader = std::thread::spawn(move || {
            // Reads the whole view over and over while the writer pushes past the store's room (a clone, a view held).
            for _ in 0..20 {
                assert_eq!(view.len(), 50);
                for (n, value) in view.iter().enumerate() {
                    assert_eq!(*value, n.to_string());
                }
                std::thread::yield_now();
            }
            view
        });
        for n in 50..2500 {
            run.push(n.to_string());
        }
        let view = reader.join().unwrap();
        assert_eq!(view.len(), 50);
        assert_eq!(run.len(), 2500);
        assert_eq!(run[2499], "2499");
    }

    std::thread_local! {
        static UNITS_MADE: Cell<usize> = const { Cell::new(0) };
        static UNITS_DROPPED: Cell<usize> = const { Cell::new(0) };
    }

    /// A zero-sized value that counts how many were made and dropped on this thread.
    struct Unit;
    impl Unit {
        fn new() -> Self {
            UNITS_MADE.with(|n| n.set(n.get() + 1));
            Unit
        }
    }
    impl Clone for Unit {
        fn clone(&self) -> Self {
            Unit::new()
        }
    }
    impl Drop for Unit {
        fn drop(&mut self) {
            UNITS_DROPPED.with(|n| n.set(n.get() + 1));
        }
    }

    // verifies: REQ-OPS-1
    #[test]
    fn a_run_of_a_zero_sized_value() {
        assert_eq!(core::mem::size_of::<Unit>(), 0);
        let mut run: AppendOnly<Unit> = AppendOnly::default();
        for _ in 0..1500 {
            run.push(Unit::new());
        }
        let view = run.view();
        // Past the store's room, with a view held: the clone branch of `grow`.
        for _ in 0..1500 {
            run.push(Unit::new());
        }
        assert_eq!(view.len(), 1500);
        assert_eq!(run.len(), 3000);
        assert_eq!(view.iter().count(), 1500);
        assert_eq!(run.iter().count(), 3000);
        let mut plain: AppendOnly<()> = AppendOnly::default();
        for _ in 0..3000 {
            plain.push(());
        }
        assert_eq!(plain.frozen().len(), 3000);
        drop(run);
        drop(view);
        assert_eq!(
            UNITS_MADE.with(Cell::get),
            UNITS_DROPPED.with(Cell::get),
            "a zero-sized value was dropped other than once"
        );
    }

    std::thread_local! {
        static SERIALS: Cell<usize> = const { Cell::new(0) };
        static CLONES: Cell<usize> = const { Cell::new(0) };
        static BLOW_AT: Cell<usize> = const { Cell::new(usize::MAX) };
        static DROPPED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }

    /// A value with a serial of its own, whose clone panics on the `BLOW_AT`th call, and that records its drop.
    struct Bomb(usize);
    impl Bomb {
        fn new() -> Self {
            Bomb(SERIALS.with(|n| {
                n.set(n.get() + 1);
                n.get()
            }))
        }
    }
    impl Clone for Bomb {
        fn clone(&self) -> Self {
            let calls = CLONES.with(|n| {
                n.set(n.get() + 1);
                n.get()
            });
            assert!(calls != BLOW_AT.with(Cell::get), "a clone that panics");
            Bomb::new()
        }
    }
    impl Drop for Bomb {
        fn drop(&mut self) {
            DROPPED.with(|d| d.borrow_mut().push(self.0));
        }
    }

    // verifies: REQ-OPS-1
    #[test]
    fn a_clone_that_panics_during_grow_drops_each_value_once_and_leaves_the_view_intact() {
        let mut run: AppendOnly<Bomb> = AppendOnly::default();
        for _ in 0..MIN_ROOM {
            run.push(Bomb::new());
        }
        let seen: Vec<usize> = run.iter().map(|b| b.0).collect();
        let view = run.view();
        // The next push finds the store full and grows by cloning (a view is held); the 500th clone panics.
        BLOW_AT.with(|n| n.set(500));
        let outcome = catch_unwind(AssertUnwindSafe(|| run.push(Bomb::new())));
        assert!(outcome.is_err(), "the clone did not panic");
        // The 499 clones written to the new store were dropped with it, and the pushed value with the unwinding; the
        // run and the view still hold what they held.
        assert_eq!(DROPPED.with(|d| d.borrow().len()), 499 + 1);
        assert_eq!(run.len(), MIN_ROOM);
        assert_eq!(view.len(), MIN_ROOM);
        assert_eq!(view.iter().map(|b| b.0).collect::<Vec<_>>(), seen);
        assert_eq!(run.iter().map(|b| b.0).collect::<Vec<_>>(), seen);
        BLOW_AT.with(|n| n.set(usize::MAX));
        run.push(Bomb::new());
        assert_eq!(run.len(), MIN_ROOM + 1);
        drop(run);
        drop(view);
        let mut dropped = DROPPED.with(|d| d.borrow().clone());
        dropped.sort_unstable();
        let made = SERIALS.with(Cell::get);
        assert_eq!(
            dropped,
            (1..=made).collect::<Vec<_>>(),
            "a value was dropped other than once"
        );
    }

    // verifies: REQ-OPS-1
    #[test]
    fn a_view_taken_then_the_run_dropped_then_the_view_read() {
        let mut run: AppendOnly<String> = AppendOnly::default();
        for n in 0..300 {
            run.push(n.to_string());
        }
        let view = run.view();
        let frozen = run.frozen();
        drop(run);
        assert_eq!(view.len(), 300);
        assert_eq!(view[299], "299");
        assert_eq!(
            frozen.iter().map(String::len).sum::<usize>(),
            10 + 180 + 600
        );
        let none: AppendOnly<String> = vec![].into();
        assert_eq!(none.view().len(), 0);
    }
}
