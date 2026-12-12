//! The log's own store (ADR-0005): its records, in order, apart from the state machine's store and the provider
//! system's. A record is one entry's RFC 8785 canonical JSON.
//!
//! **A failed write or sync is fatal (R-FSYNC, `T-030-05`).** After a failed `fsync` a later one may succeed with the
//! data gone, so a [`FileStore`] that fails a write or a sync answers nothing after it: every later call is refused,
//! and its [`Failed`] mark is set for the process holding it, which stops. Its supervisor starts it again, and every
//! record is then read back from the disk, never from what the failed store answered.
//!
//! **A copy kept as it is written (`T-030-05`).** [`Copied`] appends each record to a second store, the copy, once
//! its own store has taken it, so the copy only ever holds what the store answered, in its order. Where the copy can't
//! take a record, the store goes on and the copy falls behind: [`Copied::behind`] is the lag, a signal (`T-033-02`).

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Why the store took or gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// It can't be read or written now; the log may try again.
    Unavailable(String),
    /// A record before the last isn't whole, so the history can't be read back: the log refuses to open on it.
    Corrupt(usize),
    /// A store's copy holds a record its store doesn't, at this index: the copy isn't what the store answered, or the
    /// store lost what it answered. Neither is chosen over the other: the operator restores one ([`Copied::open`]).
    Diverged(usize),
}

/// The refusal of a store whose copy holds what the store doesn't ([`StoreError::Diverged`]).
pub const COPY_DIVERGED: &str =
    "a store's copy holds only records its store answered, in the same order";

/// An append-only store of records. A record is durable once [`Store::append`] answers `Ok`. An `Err` says nothing
/// either way: the record may or may not have been written, so the log reads the store back before it appends again.
pub trait Store {
    /// Appends `record` durably.
    fn append(&mut self, record: &[u8]) -> Result<(), StoreError>;

    /// Every record, oldest first.
    fn records(&mut self) -> Result<Vec<Vec<u8>>, StoreError>;
}

/// A store in memory: no durability across processes, for a run that keeps none.
#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    records: Vec<Vec<u8>>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Store for MemoryStore {
    fn append(&mut self, record: &[u8]) -> Result<(), StoreError> {
        self.records.push(record.to_vec());
        Ok(())
    }

    fn records(&mut self) -> Result<Vec<Vec<u8>>, StoreError> {
        Ok(self.records.clone())
    }
}

/// How a store's file is synced to the disk: the operating system's `fsync` ([`os_sync`]), or a drill's, which fails
/// where the drill says (`T-030-05`'s test of the stop).
pub type Syncer = Arc<dyn Fn(&File) -> std::io::Result<()> + Send + Sync>;

/// The operating system's sync of a file's data and metadata.
pub fn os_sync() -> Syncer {
    Arc::new(File::sync_all)
}

/// How a store's file is written: the operating system's write of the whole line ([`os_write`]), or a test's, which
/// fails where the test says. A test seam, as [`Syncer`] is: nothing in a deployment, no setting, verb or environment
/// variable, reaches it, and the production writer is the only one the host's binary builds.
pub type Writer = Arc<dyn Fn(&File, &[u8]) -> std::io::Result<()> + Send + Sync>;

/// The operating system's write of all of `bytes` to the end of a file.
pub fn os_write() -> Writer {
    Arc::new(|mut file: &File, bytes: &[u8]| file.write_all(bytes))
}

/// The mark a [`FileStore`] sets when a write or a sync of its file fails: shared with whoever must stop on it. Once
/// set it stays set; only a new process, reading the disk back, clears it.
#[derive(Debug, Clone, Default)]
pub struct Failed(Arc<AtomicBool>);

impl Failed {
    /// Whether a write or a sync of the store's file has failed.
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Sets the mark: a write or a sync of a store the caller holds has failed.
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The refusal of a store whose write or sync once failed: nothing it holds is trusted until the disk is read back.
const STORE_FAILED: &str = "a write or a sync of the store's file failed: nothing is trusted until a new process reads the disk back";

/// A store in one append-only file: each record on its own line, synced to the disk before an append answers.
/// RFC 8785 escapes every control character inside a string, so a record holds no line break of its own. A last
/// line cut short by a crash was never answered as appended, and is dropped when the file is read back.
///
/// The store holds the file open under an exclusive lock for as long as it lives, so no second store, in this
/// process or another, writes the same log. A write or a sync that fails sets its [`Failed`] mark, and every later
/// call is refused (R-FSYNC): a sync that succeeds after a failed one may have dropped the data, so the store is never
/// read back in the process that saw the failure.
pub struct FileStore {
    file: File,
    sync: Syncer,
    write: Writer,
    failed: Failed,
}

impl std::fmt::Debug for FileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileStore")
            .field("file", &self.file)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl FileStore {
    /// The store in the file at `path`, created empty where there is none, and locked for this store alone; the
    /// directory holding it is synced, so a file just created survives a crash. A file another store holds is
    /// unavailable.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_syncing(path, os_sync())
    }

    /// The store at `path`, as [`FileStore::open`] opens it, synced to the disk by `sync`.
    pub fn open_syncing(path: impl AsRef<Path>, sync: Syncer) -> Result<Self, StoreError> {
        Self::open_writing(path, sync, os_write())
    }

    /// The store at `path`, as [`FileStore::open_syncing`] opens it, its lines written by `write`: a test seam, so a
    /// copy's write can be made to fail from a test of the host.
    pub fn open_writing(
        path: impl AsRef<Path>,
        sync: Syncer,
        write: Writer,
    ) -> Result<Self, StoreError> {
        let path = path.as_ref();
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)
            .map_err(unavailable)?;
        file.try_lock()
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        sync_directory(path)?;
        Ok(FileStore {
            file,
            sync,
            write,
            failed: Failed::default(),
        })
    }

    /// The mark set when a write or a sync of this store's file fails.
    pub fn failed(&self) -> Failed {
        self.failed.clone()
    }

    /// `result`, setting the mark where it failed.
    fn held<T>(&self, result: std::io::Result<T>) -> Result<T, StoreError> {
        result.map_err(|e| {
            self.failed.set();
            unavailable(e)
        })
    }

    fn refused_if_failed(&self) -> Result<(), StoreError> {
        if self.failed.is_set() {
            return Err(StoreError::Unavailable(STORE_FAILED.to_owned()));
        }
        Ok(())
    }
}

/// Syncs the directory holding `path`, so the file's entry in it is durable.
#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), StoreError> {
    let directory = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    File::open(directory)
        .and_then(|d| d.sync_all())
        .map_err(unavailable)
}

/// A directory can't be opened to sync where the platform isn't Unix; the file's own sync stands.
#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

fn unavailable(e: std::io::Error) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

impl Store for FileStore {
    fn append(&mut self, record: &[u8]) -> Result<(), StoreError> {
        self.refused_if_failed()?;
        if record.contains(&b'\n') {
            return Err(StoreError::Unavailable(
                "a record holds a line break".into(),
            ));
        }
        let mut line = Vec::with_capacity(record.len() + 1);
        line.extend_from_slice(record);
        line.push(b'\n');
        self.held((self.write)(&self.file, &line))?;
        self.held((self.sync)(&self.file))
    }

    fn records(&mut self) -> Result<Vec<Vec<u8>>, StoreError> {
        self.refused_if_failed()?;
        let mut bytes = Vec::new();
        (&self.file)
            .seek(SeekFrom::Start(0))
            .and_then(|_| (&self.file).read_to_end(&mut bytes))
            .map_err(unavailable)?;
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        if whole < bytes.len() {
            // A torn last line: cut it off, so the next append starts on a line of its own.
            self.held(self.file.set_len(whole as u64))?;
            self.held((self.sync)(&self.file))?;
        }
        let records: Vec<Vec<u8>> = bytes[..whole]
            .split(|b| *b == b'\n')
            .map(<[u8]>::to_vec)
            .collect();
        // `split` leaves an empty piece after the last line break.
        let records = &records[..records.len().saturating_sub(1)];
        if let Some(i) = records.iter().position(Vec::is_empty) {
            return Err(StoreError::Corrupt(i));
        }
        Ok(records.to_vec())
    }
}

/// A store and its copy: every record appended to the store is then appended to the copy, in order, once the store
/// has taken it (`T-030-05`). The copy is another store, on storage off the host (`T-030-12` puts it there); it only
/// ever holds records the store answered, in the store's order, a prefix of the store's.
///
/// The store answers for durability; the copy never stops it. A record the copy doesn't take waits, with every later
/// one, and is sent again before the next append's; [`Copied::behind`] counts them. Since a copy's `Err` says nothing
/// either way, after one the copy is read back before it is written again, and a copy that can't be read stays
/// behind. A copy written by a store whose write once failed refuses every later call, so it stays behind until the
/// process starts again and reads it back.
pub struct Copied<S: Store, C: Store> {
    store: S,
    copy: C,
    /// The records the store took that the copy isn't known to hold, oldest first.
    behind: VecDeque<Vec<u8>>,
    /// The copy's last answer was an `Err`, or it was never read: read it back before writing it again.
    unread: bool,
}

impl<S: Store, C: Store> Copied<S, C> {
    /// `store` and its copy `copy`. Each is read back; where the copy holds fewer records than the store, the rest
    /// are sent to it, and where it can't be read now, it is read again before the next append.
    ///
    /// # Errors
    ///
    /// Where the store can't be read, or the copy holds a record that isn't the store's at its place
    /// ([`StoreError::Diverged`]): either the copy isn't the store's, or the store lost records it answered. The
    /// operator chooses which to keep; nothing here does.
    pub fn open(mut store: S, copy: C) -> Result<Self, StoreError> {
        let records = store.records()?;
        let mut copied = Copied {
            store,
            copy,
            behind: records.into(),
            unread: true,
        };
        copied.read_copy()?;
        copied.send();
        Ok(copied)
    }

    /// How many records the store took that the copy isn't known to hold: the copy's lag.
    pub fn behind(&self) -> usize {
        self.behind.len()
    }

    /// The store, apart from its copy.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Reads the copy back, where it must be, and drops from `behind` what it already holds. A copy that can't be
    /// read is left for the next append; one that holds what the store doesn't is refused.
    fn read_copy(&mut self) -> Result<(), StoreError> {
        if !self.unread {
            return Ok(());
        }
        let Ok(held) = self.copy.records() else {
            return Ok(());
        };
        let store = self.store.records()?;
        if held.len() > store.len() {
            return Err(StoreError::Diverged(store.len()));
        }
        if let Some(i) = held.iter().zip(&store).position(|(c, s)| c != s) {
            return Err(StoreError::Diverged(i));
        }
        self.behind = store[held.len()..].iter().cloned().collect();
        self.unread = false;
        Ok(())
    }

    /// Sends the copy every record it is behind on, in order, stopping at the first it doesn't take.
    fn send(&mut self) {
        if self.unread {
            return;
        }
        while let Some(record) = self.behind.front() {
            if self.copy.append(record).is_err() {
                self.unread = true;
                return;
            }
            self.behind.pop_front();
        }
    }
}

impl<S: Store, C: Store> Store for Copied<S, C> {
    fn append(&mut self, record: &[u8]) -> Result<(), StoreError> {
        self.store.append(record)?;
        self.behind.push_back(record.to_vec());
        // A copy that diverged was refused on opening; one found so now is left behind, never trusted.
        if self.read_copy().is_ok() {
            self.send();
        }
        Ok(())
    }

    fn records(&mut self) -> Result<Vec<Vec<u8>>, StoreError> {
        self.store.records()
    }
}
