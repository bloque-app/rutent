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
//! **Fenced by the term.** Every record carries the term the host held, and the term is the highest in the journal:
//! no setting names it. Only a takeover raises it: [`StateJournal::take_over`], an operator's action (its permission and
//! who ran it are the caller's, and the frame it appends names who), appends a frame under the next term, and is
//! refused onto a journal that is missing a frame a replica holds. A host that finds a replica under a higher term, or
//! holding a frame it lacks, has lost the lease: it refuses every write (`Unavailable`), appends nothing, and starts
//! again only as a replica. A replica refuses a record under a term lower than one it holds.
//!
//! **Opening refuses what it can't trust.** A record that isn't whole, or whose version isn't the one after its
//! key's, refuses the open. So does a replica that holds a record the local journal doesn't (the journal is behind an
//! acknowledged write; the operator restores it). A replica behind the journal is brought up to date, at the open and
//! again before each write, so one that missed a frame confirms the next.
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
use rutent_prov::proxy::{FileState, StateStore};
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
    /// Set on a takeover's frame, which makes no entry: who ran the takeover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover: Option<String>,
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

/// Why a takeover was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum TakeoverRefused {
    /// This journal is behind the replica at this index, which holds a frame it lacks: the new primary must hold the
    /// highest acknowledged frame.
    Behind(usize),
    /// A majority of the set didn't confirm the takeover's frame.
    NotConfirmed,
    /// The local store didn't take the frame.
    Store(String),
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
    pub fn open(store: S) -> Result<Self, StoreError> {
        let mut replica = Replica {
            store,
            term: 0,
            held: 0,
        };
        replica.refresh()?;
        Ok(replica)
    }

    /// What the store holds now: its records and their highest term.
    fn refresh(&mut self) -> Result<Vec<Vec<u8>>, StoreError> {
        let records = self.store.records()?;
        let mut term = 0;
        for (at, record) in records.iter().enumerate() {
            let frame: Frame =
                serde_json::from_slice(record).map_err(|_| StoreError::Corrupt(at))?;
            term = term.max(frame.term);
        }
        self.term = term;
        self.held = records.len();
        Ok(records)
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
    /// The highest term in the journal: the term this host writes under.
    term: u64,
    seed: Seed,
    entries: BTreeMap<(String, String), (String, u64)>,
    /// The local store's records, as read and as appended.
    records: Vec<Vec<u8>>,
    /// The local store may hold what the index doesn't (an append whose answer was an error): read it again before
    /// the next call.
    stale: bool,
    /// A replica holds a higher term or a frame this journal lacks: another host holds the lease. Nothing is
    /// written from here; this host starts again only as a replica.
    fenced: bool,
}

type Entries = BTreeMap<(String, String), (String, u64)>;

/// What the journal holds of one provider: the entries it has written and the bytes of their keys and values.
fn held(entries: &Entries, provider: &str) -> (u64, u64) {
    entries.iter().filter(|((p, _), _)| p == provider).fold(
        (0, 0),
        |(keys, bytes), ((_, key), (value, _))| {
            (keys + 1, bytes + (key.len() + value.len()) as u64)
        },
    )
}

impl<S: Store, R: Store, Seed: StateStore> StateJournal<S, R, Seed> {
    /// Opens the journal on `local`, its `replicas` and `seed`. Its term is the highest in `local`, or `1` where it
    /// holds none.
    ///
    /// # Errors
    ///
    /// See [`JournalRefused`].
    pub fn open(mut local: S, replicas: Vec<R>, seed: Seed) -> Result<Self, JournalRefused> {
        let (entries, highest, records) = Self::read(&mut local)?;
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
            open.push(replica);
        }
        let mut journal = StateJournal {
            local,
            replicas: open,
            term: highest.max(1),
            seed,
            entries,
            records,
            stale: false,
            fenced: false,
        };
        journal.catch_up();
        Ok(journal)
    }

    /// The local store read back: the latest entry of each key, the highest term, and the records.
    fn read(local: &mut S) -> Result<(Entries, u64, Vec<Vec<u8>>), JournalRefused> {
        let records = local
            .records()
            .map_err(|e| JournalRefused::Store(format!("{e:?}")))?;
        let mut entries: Entries = BTreeMap::new();
        let mut highest = 0;
        for (at, record) in records.iter().enumerate() {
            let frame: Frame =
                serde_json::from_slice(record).map_err(|_| JournalRefused::Unreadable(at))?;
            if frame.term < highest {
                return Err(JournalRefused::TermWentBack(at));
            }
            highest = frame.term;
            if frame.takeover.is_some() {
                continue;
            }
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
            self.records = records;
            self.stale = false;
        }
    }

    /// Each replica read again and brought up to date with the journal's records: one that missed a frame confirms
    /// the next. A replica under a higher term, or holding a frame the journal lacks, means another host holds the
    /// lease: the journal is fenced for good.
    fn catch_up(&mut self) {
        let (term, len) = (self.term, self.records.len());
        for replica in &mut self.replicas {
            let Ok(held) = replica.refresh() else {
                continue;
            };
            if replica.term > term
                || held.len() > len
                || held
                    .iter()
                    .zip(&self.records)
                    .any(|(theirs, ours)| theirs != ours)
            {
                self.fenced = true;
                return;
            }
            for at in replica.held..len {
                let record = &self.records[at];
                let Ok(frame) = serde_json::from_slice::<Frame>(record) else {
                    break;
                };
                if !replica.confirm(at, record, &frame) {
                    break;
                }
            }
        }
    }

    /// The fewest that must hold a write for a majority of the set (the local store and the replicas) to have it.
    fn majority(&self) -> usize {
        self.replicas.len().div_ceil(2) + 1
    }

    /// The term the journal writes under.
    pub fn term(&self) -> u64 {
        self.term
    }

    /// How many frames the local store holds: every record it has appended, a takeover's and an overwritten value's
    /// included. It is "frames", not "writes": do not compare it with the number of writes a provider made. It is a
    /// measure of the file's size in entries; [`StateJournal::bytes`] is the one in the unit that costs.
    pub fn records(&self) -> usize {
        self.records.len()
    }

    /// How many bytes the local store's frames come to. Each write re-reads every replica's whole file to catch it
    /// up, so a write's cost grows with this number (compaction is not built); a provider writing values near its
    /// `max_bytes` reaches the cost long before it reaches many frames. The host's alarm on it is `StateJournalLong`.
    pub fn bytes(&self) -> u64 {
        self.records.iter().map(|r| r.len() as u64).sum()
    }

    /// Whether this host has lost the lease: it writes nothing and starts again only as a replica.
    pub fn fenced(&self) -> bool {
        self.fenced
    }

    /// The set's size: this journal and its replicas.
    pub fn set(&self) -> usize {
        self.replicas.len() + 1
    }

    /// The entry `provider` holds under `key`, from the journal else the seed layer.
    fn current(&mut self, provider: &str, key: &str) -> Option<(String, u64)> {
        self.entries
            .get(&(provider.to_owned(), key.to_owned()))
            .cloned()
            .or_else(|| self.seed.entry(provider, key))
    }

    /// Appends `frame` to the local store, then to each replica, and says whether a majority holds it.
    fn append(&mut self, frame: &Frame) -> Result<bool, StoreError> {
        let record =
            serde_json::to_vec(frame).map_err(|e| StoreError::Unavailable(e.to_string()))?;
        if let Err(e) = self.local.append(&record) {
            // Nothing is known of it: the store is read again before anything else is asked.
            self.stale = true;
            return Err(e);
        }
        let at = self.records.len();
        self.records.push(record.clone());
        let confirmed = 1 + self
            .replicas
            .iter_mut()
            .map(|replica| replica.confirm(at, &record, frame))
            .filter(|ok| *ok)
            .count();
        Ok(confirmed >= self.majority())
    }

    /// A takeover, run by `by` on the journal of the replica that is to be the primary: the term is raised by one in a
    /// frame that names who ran it. Whether `by` may is the caller's to judge (the takeover's own permission), and
    /// recording who ran it is the caller's too.
    ///
    /// # Errors
    ///
    /// Where this journal is behind a replica (it lacks a frame the replica holds: the new primary must hold the highest
    /// acknowledged frame), a majority of the set doesn't confirm the frame, or the local store doesn't take it.
    pub fn take_over(&mut self, by: &str) -> Result<u64, TakeoverRefused> {
        self.refresh();
        for (index, replica) in self.replicas.iter_mut().enumerate() {
            if let Ok(held) = replica.refresh()
                && held.len() > self.records.len()
            {
                return Err(TakeoverRefused::Behind(index));
            }
        }
        let term = self.term + 1;
        let frame = Frame {
            term,
            provider: String::new(),
            key: String::new(),
            version: 0,
            value: String::new(),
            takeover: Some(by.to_owned()),
        };
        match self.append(&frame) {
            Err(e) => Err(TakeoverRefused::Store(format!("{e:?}"))),
            Ok(false) => Err(TakeoverRefused::NotConfirmed),
            Ok(true) => {
                self.term = term;
                self.fenced = false;
                Ok(term)
            }
        }
    }
}

impl<S: Store, R: Store, Seed: StateStore> StateStore for StateJournal<S, R, Seed> {
    fn refusal(&mut self) -> Option<rutent_contracts::module_interface::StateReadRefusal> {
        self.seed.refusal()
    }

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
        self.catch_up();
        // No primary: nothing is accepted locally.
        if self.stale || self.fenced {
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
            takeover: None,
        };
        match self.append(&frame) {
            Err(_) => StateWrite::Unknown,
            Ok(acknowledged) => {
                self.entries.insert(
                    (provider.to_owned(), key.to_owned()),
                    (value.to_owned(), version),
                );
                if acknowledged {
                    StateWrite::Written(version)
                } else {
                    // Durable here, held by too few: the module reads the version and finds it, or not, after a
                    // takeover.
                    StateWrite::Unknown
                }
            }
        }
    }
}

/// The journal over files, as the core host runs it.
pub type FileJournal = StateJournal<FileStore, FileStore, Option<FileState>>;

/// A handle on the host's journal, shared by the production world, which writes through it, and the takeover command.
#[derive(Clone)]
pub struct StateHandle {
    /// The name the settings give this host's copy of the journal.
    pub copy: String,
    /// The profile the settings give it.
    pub profile: String,
    journal: std::rc::Rc<std::cell::RefCell<FileJournal>>,
}

impl StateHandle {
    /// The handle on `journal`, this host's copy being `copy`.
    pub fn new(copy: String, profile: String, journal: FileJournal) -> Self {
        StateHandle {
            copy,
            profile,
            journal: std::rc::Rc::new(std::cell::RefCell::new(journal)),
        }
    }

    /// The term the journal holds.
    pub fn term(&self) -> u64 {
        self.journal.borrow().term()
    }

    /// The set's size: the journal and its replicas.
    pub fn set(&self) -> usize {
        self.journal.borrow().set()
    }

    /// How many records the journal holds (see [`StateJournal::records`]).
    pub fn records(&self) -> usize {
        self.journal.borrow().records()
    }

    /// How many bytes the journal holds (see [`StateJournal::bytes`]).
    pub fn bytes(&self) -> u64 {
        self.journal.borrow().bytes()
    }

    /// The journal's takeover, run by `by` (see [`StateJournal::take_over`]). Whether `by` may is decided before it
    /// is called, by policy under the takeover permission (`rutent_core_orch::takeover`).
    ///
    /// # Errors
    ///
    /// See [`TakeoverRefused`].
    pub fn take_over(&self, by: &str) -> Result<u64, TakeoverRefused> {
        self.journal.borrow_mut().take_over(by)
    }
}

/// The state a deployment's host gives its providers: none where the settings name no journal, else the journal over
/// files.
pub enum HostState {
    /// No journal: a provider reads nothing and every write is unavailable.
    None(Option<FileState>),
    /// The journal, its store and replicas in files.
    Journal(StateHandle),
}

impl HostState {
    /// The handle on the journal, where there is one.
    pub fn handle(&self) -> Option<StateHandle> {
        match self {
            HostState::None(_) => None,
            HostState::Journal(handle) => Some(handle.clone()),
        }
    }
}

impl StateStore for HostState {
    fn refusal(&mut self) -> Option<rutent_contracts::module_interface::StateReadRefusal> {
        match self {
            HostState::None(s) => s.refusal(),
            HostState::Journal(h) => h.journal.borrow_mut().refusal(),
        }
    }

    fn label(&self) -> Option<(String, u64)> {
        match self {
            HostState::Journal(h) if h.set() == 1 => Some((h.profile.clone(), 1)),
            _ => None,
        }
    }

    fn read(&mut self, provider: &str, key: &str) -> Option<String> {
        match self {
            HostState::None(s) => s.read(provider, key),
            HostState::Journal(h) => h.journal.borrow_mut().read(provider, key),
        }
    }

    fn entry(&mut self, provider: &str, key: &str) -> Option<(String, u64)> {
        match self {
            HostState::None(s) => s.entry(provider, key),
            HostState::Journal(h) => h.journal.borrow_mut().entry(provider, key),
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
            HostState::Journal(h) => h
                .journal
                .borrow_mut()
                .write(provider, key, value, expected, bounds),
        }
    }
}

/// Whether each path is on a device of its own, the directory holding it compared: a majority on one disk isn't
/// durable.
///
/// # Errors
///
/// Where a directory can't be read, or two paths share a device.
pub fn on_separate_devices<'a>(
    paths: impl Iterator<Item = &'a std::path::PathBuf>,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let mut seen: Vec<(u64, &std::path::PathBuf)> = Vec::new();
    for path in paths {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let dev = std::fs::metadata(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .dev();
        if let Some((_, other)) = seen.iter().find(|(d, _)| *d == dev) {
            return Err(format!(
                "{} and {} are on one device: a majority on one disk isn't durable",
                other.display(),
                path.display()
            ));
        }
        seen.push((dev, path));
    }
    Ok(())
}
