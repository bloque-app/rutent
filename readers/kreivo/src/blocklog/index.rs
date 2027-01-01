//! Where each held block's record is, by number: contiguous stretches of at most [`STRETCH`] entries, each entry its
//! place alone, the number being its stretch's first plus its position.

use std::collections::{BTreeMap, VecDeque};

/// The most entries of one stretch.
const STRETCH: usize = 4096;

/// Entries by block number.
pub(super) struct Index<T> {
    /// Each stretch by its first number. Two stretches may be adjacent, never overlapping.
    stretches: BTreeMap<u64, VecDeque<T>>,
}

impl<T: Copy> Index<T> {
    pub(super) fn new() -> Self {
        Index {
            stretches: BTreeMap::new(),
        }
    }

    /// The stretch that holds `n`, with `n`'s position in it.
    fn find(&self, n: u64) -> Option<(u64, usize)> {
        let (&first, stretch) = self.stretches.range(..=n).next_back()?;
        let at = usize::try_from(n - first).ok()?;
        (at < stretch.len()).then_some((first, at))
    }

    pub(super) fn get(&self, n: u64) -> Option<T> {
        let (first, at) = self.find(n)?;
        self.stretches.get(&first)?.get(at).copied()
    }

    pub(super) fn get_mut(&mut self, n: u64) -> Option<&mut T> {
        let (first, at) = self.find(n)?;
        self.stretches.get_mut(&first)?.get_mut(at)
    }

    pub(super) fn contains(&self, n: u64) -> bool {
        self.find(n).is_some()
    }

    /// Adds `n`, which is not held.
    pub(super) fn insert(&mut self, n: u64, entry: T) {
        // Onto the end of the stretch that stops just below it.
        if let Some((&first, stretch)) = self.stretches.range_mut(..n).next_back()
            && stretch.len() < STRETCH
            && first + stretch.len() as u64 == n
        {
            stretch.push_back(entry);
            return;
        }
        // Else onto the start of the one that begins just above it: the walk reads downwards.
        if let Some(above) = n.checked_add(1)
            && self
                .stretches
                .get(&above)
                .is_some_and(|s| s.len() < STRETCH)
            && let Some(mut stretch) = self.stretches.remove(&above)
        {
            stretch.push_front(entry);
            self.stretches.insert(n, stretch);
            return;
        }
        self.stretches.insert(n, VecDeque::from([entry]));
    }

    pub(super) fn remove(&mut self, n: u64) -> Option<T> {
        let (first, at) = self.find(n)?;
        let mut stretch = self.stretches.remove(&first)?;
        let mut above = stretch.split_off(at);
        let entry = above.pop_front();
        if !stretch.is_empty() {
            self.stretches.insert(first, stretch);
        }
        if !above.is_empty() {
            self.stretches.insert(n + 1, above);
        }
        entry
    }

    pub(super) fn first(&self) -> Option<u64> {
        self.stretches.keys().next().copied()
    }

    pub(super) fn last(&self) -> Option<u64> {
        self.stretches
            .iter()
            .next_back()
            .map(|(first, s)| first + s.len() as u64 - 1)
    }

    /// Every entry, lowest number first.
    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = (u64, &T)> {
        self.stretches.iter().flat_map(|(&first, s)| {
            s.iter()
                .enumerate()
                .map(move |(i, e)| (first + i as u64, e))
        })
    }

    pub(super) fn entries_mut(&mut self) -> impl Iterator<Item = (u64, &mut T)> {
        self.stretches.iter_mut().flat_map(|(&first, s)| {
            s.iter_mut()
                .enumerate()
                .map(move |(i, e)| (first + i as u64, e))
        })
    }
}
