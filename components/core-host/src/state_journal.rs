//! The providers' own state, written durably (`T-031-11`): an append-only journal beside the evidence store.
//!
//! **One record per write**: the provider, the key, the version the write made, the value, and the term the host held
//! when it wrote it. The journal is a [`Store`], the log's own interface, so it has what that has: a record is durable
//! once its `append` answers, a line cut short by a crash was never answered and is dropped when the file is read
//! back, and a failed write or sync sets the store's mark and stops the host.
//!
//! **Acknowledged only when a majority holds it.** A write is answered `Written` after the local store has it
//! durably and enough replicas have confirmed their copies that a majority of the replica set holds it: the local
//! store counts as one of the set, so a set of one (no replica configured) is acknowledged by the local sync alone,
//! and a set of three by the local sync and one confirmation. A write whose local append failed, or that too few
//! replicas confirmed, is answered `Unknown`: the module reads the version again, then retries.
//!
//! **Fenced by the term.** Every record carries the term the host held. The host's term never goes below the highest
//! in its journal, and a replica refuses a record under a term lower than one it holds, so a host that lost the lease
//! to another can't be acknowledged by the replicas that follow the new one.
//!
//! **Opening refuses what it can't trust.** A record that isn't whole, or whose version isn't the one after its
//! key's, refuses the open. So does a replica that holds a record the local journal doesn't (the journal is behind an
//! acknowledged write; the operator restores it). A replica behind the journal is brought up to date.
//!
//! **Reads.** The journal answers a key that was written, and the seed layer under it a key that never was: what was
//! written is what is read, whichever layer holds it. A seed entry has the version `0`.
//!
//! **No value in the log.** The journal holds values, as the evidence store does; what reaches the audit log is the
//! outbound call record's line for a write, the key's digest, the size and the version, never the value.

use std::collections::BTreeMap;

use rutent_contracts::module_interface::StateBounds;
use rutent_core_audit::log::store::{FileStore, Store, StoreError};
use rutent_prov::module::types::StateWrite;
use rutent_prov::proxy::{NoState, StateStore};
use serde::{Deserialize, Serialize};

/// One write, as the journal keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    /// The term the host held when it wrote it.
    pub term: u64,
    /// The provider whose module wrote it.
    pub provider: String,
    /// The key.
    pub key: String,
    /// The version it made: one past the key's last, the first being `1`.
    pub version: u64,
    /// The value.
    pub value: String,
}

/// Why a journal didn't open.
#[derive(Debug, PartialEq, Eq)]
pub enum JournalRefused {
    /// The local store can't be read or holds a record that isn't whole.
    Store(String),
    /// The record at this index isn't a frame, or its version isn't the one after its key's.
    Unreadable(usize),
    /// The record at this index holds a lower term than the one before it.
    TermWentBack(usize),
    /// The host's term is lower than one the journal holds: another host held the lease since.
    StaleTerm {
        /// The highest term in the journal.
        held: u64,
        /// The term this host was started under.
        asked: u64,
    },
    /// The replica at this index holds a record the local journal doesn't, at this position: the journal is behind a
    /// write it may have acknowledged. The operator restores one from the other.
    ReplicaAhead {
        /// Which replica.
        replica: usize,
        /// The position of its first record the journal lacks.
        at: usize,
    },
    /// The replica at this index can't be read.
    Replica(usize, String),
}

/// A copy of the journal that confirms the records it holds, refusing one under a term lower than one it has.
pub struct Replica<S> {
    store: S,
    term: u64,
    /// How many records it holds: it confirms only the next in order, so a replica that missed one confirms none
    /// after it until it is caught up.
    held: usize,
}

impl<S: Store> Replica<S> {
    /// The replica over `store`, whose records' highest term it takes as its own.
    ///
    /// # Errors
    ///
    /// Where the store can't be read, or holds a record that isn't a frame.
    pub fn open(mut store: S) -> Result<Self, StoreError> {
        let mut term = 0;
        let records = store.records()?;
        for (at, record) in records.iter().enumerate() {
            let frame: Frame =
                serde_json::from_slice(record).map_err(|_| StoreError::Corrupt(at))?;
            term = term.max(frame.term);
        }
        Ok(Replica {
            store,
            term,
            held: records.len(),
        })
    }

    /// Whether the replica holds `record`, the journal's one at position `at`, which it confirms by appending it
    /// durably. A record that isn't the next in order, or is under a term lower than one the replica holds, is
    /// refused.
    fn confirm(&mut self, at: usize, record: &[u8], frame: &Frame) -> bool {
        if at != self.held || frame.term < self.term {
            return false;
        }
        if self.store.append(record).is_err() {
            return false;
        }
        self.term = frame.term;
        self.held += 1;
        true
    }
}

/// The journal, over its local store and its replicas, with `seed` under it.
pub struct StateJournal<S, R, Seed> {
    local: S,
    replicas: Vec<Replica<R>>,
    term: u64,
    seed: Seed,
    entries: BTreeMap<(String, String), (String, u64)>,
    /// How many records the local store holds.
    len: usize,
    /// The local store may hold what the index doesn't (an append whose answer was an error): read it again before
    /// the next call.
    stale: bool,
}

/// What the journal holds of one provider: the entries it has written and the bytes of their keys and values.
fn held(entries: &BTreeMap<(String, String), (String, u64)>, provider: &str) -> (u64, u64) {
    entries.iter().filter(|((p, _), _)| p == provider).fold(
        (0, 0),
        |(keys, bytes), ((_, key), (value, _))| {
            (keys + 1, bytes + (key.len() + value.len()) as u64)
        },
    )
}

impl<S: Store, R: Store, Seed: StateStore> StateJournal<S, R, Seed> {
    /// Opens the journal on `local`, its `replicas` and `seed`, under `term`.
    ///
    /// # Errors
    ///
    /// See [`JournalRefused`].
    pub fn open(
        mut local: S,
        replicas: Vec<R>,
        term: u64,
        seed: Seed,
    ) -> Result<Self, JournalRefused> {
        let (entries, highest, records) = Self::read(&mut local)?;
        if term < highest {
            return Err(JournalRefused::StaleTerm {
                held: highest,
                asked: term,
            });
        }
        let mut open = Vec::new();
        for (index, store) in replicas.into_iter().enumerate() {
            let mut replica = Replica::open(store)
                .map_err(|e| JournalRefused::Replica(index, format!("{e:?}")))?;
            let held = replica
                .store
                .records()
                .map_err(|e| JournalRefused::Replica(index, format!("{e:?}")))?;
            for (at, record) in held.iter().enumerate() {
                if records.get(at) != Some(record) {
                    return Err(JournalRefused::ReplicaAhead { replica: index, at });
                }
            }
            // Behind: brought up to date. A replica that can't take a record stays behind, and the next write it
            // confirms is not one it holds in order, so it confirms none until an operator catches it up.
            for (at, record) in records.iter().enumerate().skip(held.len()) {
                let Ok(frame) = serde_json::from_slice::<Frame>(record) else {
                    break;
                };
                if !replica.confirm(at, record, &frame) {
                    break;
                }
            }
            open.push(replica);
        }
        Ok(StateJournal {
            local,
            replicas: open,
            term,
            seed,
            entries,
            len: records.len(),
            stale: false,
        })
    }

    /// The local store read back: the latest entry of each key, the highest term, and the records.
    #[allow(clippy::type_complexity)]
    fn read(
        local: &mut S,
    ) -> Result<(BTreeMap<(String, String), (String, u64)>, u64, Vec<Vec<u8>>), JournalRefused>
    {
        let records = local
            .records()
            .map_err(|e| JournalRefused::Store(format!("{e:?}")))?;
        let mut entries: BTreeMap<(String, String), (String, u64)> = BTreeMap::new();
        let mut highest = 0;
        for (at, record) in records.iter().enumerate() {
            let frame: Frame =
                serde_json::from_slice(record).map_err(|_| JournalRefused::Unreadable(at))?;
            if frame.term < highest {
                return Err(JournalRefused::TermWentBack(at));
            }
            highest = frame.term;
            let next = entries
                .get(&(frame.provider.clone(), frame.key.clone()))
                .map_or(1, |(_, version)| version + 1);
            if frame.version != next {
                return Err(JournalRefused::Unreadable(at));
            }
            entries.insert((frame.provider, frame.key), (frame.value, frame.version));
        }
        Ok((entries, highest, records))
    }

    /// The local store read again where an append left it unknown.
    fn refresh(&mut self) {
        if self.stale
            && let Ok((entries, _, records)) = Self::read(&mut self.local)
        {
            self.entries = entries;
            self.len = records.len();
            self.stale = false;
        }
    }

    /// The most that must hold a write for a majority of the set (the local store and the replicas) to have it.
    fn majority(&self) -> usize {
        self.replicas.len().div_ceil(2) + 1
    }

    /// The entry `provider` holds under `key`, from the journal else the seed layer.
    fn current(&mut self, provider: &str, key: &str) -> Option<(String, u64)> {
        self.entries
            .get(&(provider.to_owned(), key.to_owned()))
            .cloned()
            .or_else(|| self.seed.entry(provider, key))
    }
}

impl<S: Store, R: Store, Seed: StateStore> StateStore for StateJournal<S, R, Seed> {
    fn read(&mut self, provider: &str, key: &str) -> Option<String> {
        self.entry(provider, key).map(|(value, _)| value)
    }

    fn entry(&mut self, provider: &str, key: &str) -> Option<(String, u64)> {
        self.refresh();
        self.current(provider, key)
    }

    fn write(
        &mut self,
        provider: &str,
        key: &str,
        value: &str,
        expected: Option<u64>,
        bounds: StateBounds,
    ) -> StateWrite {
        self.refresh();
        if self.stale {
            return StateWrite::Unavailable;
        }
        let current = self.current(provider, key);
        if current.as_ref().map(|(_, version)| *version) != expected {
            return StateWrite::Conflict;
        }
        // The bounds count what the journal holds of the provider, with this write in place of the key's last.
        let (keys, bytes) = held(&self.entries, provider);
        let last = self
            .entries
            .get(&(provider.to_owned(), key.to_owned()))
            .map_or((0, 0), |(v, _)| (1, (key.len() + v.len()) as u64));
        if keys + 1 - last.0 > u64::from(bounds.max_keys)
            || bytes + (key.len() + value.len()) as u64 - last.1 > bounds.max_bytes
        {
            return StateWrite::OverBound;
        }
        let version = self
            .entries
            .get(&(provider.to_owned(), key.to_owned()))
            .map_or(1, |(_, version)| version + 1);
        let frame = Frame {
            term: self.term,
            provider: provider.to_owned(),
            key: key.to_owned(),
            version,
            value: value.to_owned(),
        };
        let record = match serde_json::to_vec(&frame) {
            Ok(record) => record,
            Err(_) => return StateWrite::Unavailable,
        };
        if self.local.append(&record).is_err() {
            // Nothing is known of it: the store is read again before anything else is asked.
            self.stale = true;
            return StateWrite::Unknown;
        }
        self.entries.insert(
            (provider.to_owned(), key.to_owned()),
            (value.to_owned(), version),
        );
        let at = self.len;
        self.len += 1;
        let confirmed = 1 + self
            .replicas
            .iter_mut()
            .map(|replica| replica.confirm(at, &record, &frame))
            .filter(|ok| *ok)
            .count();
        if confirmed >= self.majority() {
            StateWrite::Written(version)
        } else {
            // Durable here, held by too few: the module reads the version and finds it, or not, after a takeover.
            StateWrite::Unknown
        }
    }
}

/// The state a deployment's host gives its providers: none where the settings name no journal, else the journal over
/// files.
pub enum HostState {
    /// No journal: a provider reads nothing and every write is unavailable.
    None(NoState),
    /// The journal, its store and replicas in files.
    Journal(Box<StateJournal<FileStore, FileStore, NoState>>),
}

impl StateStore for HostState {
    fn read(&mut self, provider: &str, key: &str) -> Option<String> {
        match self {
            HostState::None(s) => s.read(provider, key),
            HostState::Journal(j) => j.read(provider, key),
        }
    }

    fn entry(&mut self, provider: &str, key: &str) -> Option<(String, u64)> {
        match self {
            HostState::None(s) => s.entry(provider, key),
            HostState::Journal(j) => j.entry(provider, key),
        }
    }

    fn write(
        &mut self,
        provider: &str,
        key: &str,
        value: &str,
        expected: Option<u64>,
        bounds: StateBounds,
    ) -> StateWrite {
        match self {
            HostState::None(s) => s.write(provider, key, value, expected, bounds),
            HostState::Journal(j) => j.write(provider, key, value, expected, bounds),
        }
    }
}
