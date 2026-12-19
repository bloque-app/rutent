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

// SAFETY: a slot is written once, by the one `AppendOnly` that holds the store for writing, while no view reaches it
// (a view reaches only slots below the `filled` it saw, and `filled` is raised after the write, with release order). A
// slot below `filled` is only ever read. So sharing the store across threads is as safe as sharing `&T`, and sending
// it is as safe as sending `T`.
#[cfg(target_has_atomic = "ptr")]
unsafe impl<T: Send + Sync> Sync for Store<T> {}
// SAFETY: see `Sync`: the store owns its values, as a `Vec<T>` does.
#[cfg(target_has_atomic = "ptr")]
unsafe impl<T: Send> Send for Store<T> {}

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

    /// Writes `value` in the next slot. The caller is the store's one writer and has checked there is room.
    fn put(&self, value: T) {
        let at = self.filled.get();
        assert!(at < self.capacity(), "a push past a store's capacity");
        // SAFETY: slot `at` is not filled, so no view reaches it, and the caller is the only writer.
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

/// The room kept ahead of the run when it grows: a tenth of its length, and at least this many values.
const MIN_ROOM: usize = 1024;

/// The writer of an append-only run: pushes in place, reads as a slice, and gives [`Frozen`] views of what it holds.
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
                for value in self.store.first(self.len) {
                    new.put(value.clone());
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
        self.store.put(value);
        self.len += 1;
    }

    /// A view of the values held now, which shares them and sees no later push. Room is made first where the run is
    /// near its store's end, while no view is held, so that the appends of one pass over it do not clone the run.
    pub fn frozen(&mut self) -> Frozen<T> {
        if self.store.capacity() - self.len < self.len / 10 + MIN_ROOM / 2 {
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
            run.store.put(value);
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
}
