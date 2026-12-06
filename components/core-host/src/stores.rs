//! The log, the evidence store and the checkpoints on the deployment's storage (`T-030-05`).
//!
//! **Each store on a volume of its own.** The log's store is one append-only file, held under an exclusive lock for as
//! long as the host runs ([`FileStore::open`]): a second core host started on the same log is refused there, before it
//! opens anything else (`INV-8`). The evidence store is a directory ([`DirectoryShelf`]), and the checkpoints a file of
//! their own, apart from the log's (ADR-0005). Each path is the settings'; that each sits on a volume of its own,
//! encrypted at rest, is the hosts' infrastructure's (`T-030-12`), since an erased file's blocks may stay on the disk.
//!
//! **A failed write or sync stops the host (R-FSYNC).** The log's and the checkpoints' stores set their [`Failed`] mark
//! when a write or a sync fails, and refuse everything after; the evidence store's shelf does the same here
//! ([`CopiedShelf`]). The host reads the marks after each call and stops ([`crate::CoreHost::stopped`]); its supervisor
//! starts it again, and every record is read back from the disk.
//!
//! **A copy of each, kept off the host as it is written.** Core rebuilds from the log, and the log is the audit trail,
//! so the state machine's backup alone (`T-030-06`) can't restore them. Each store appends what it takes to its copy
//! ([`Copied`], [`CopiedShelf`]); a copy that falls behind never stops the store, and its lag is a signal
//! ([`Behind`], `T-033-02`). A copy that holds what its store doesn't is refused at start-up: the operator chooses.
//!
//! **The restore** ([`restore`]): onto a lost volume, the three stores are written back from their copies, and the
//! host then starts as on any other day: the log's own checks, and the checkpoints' over the log, run before Core
//! takes a call.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rutent_contracts::core_internal::calls::AppendFailure;
use rutent_contracts::module_interface::Digest;
use rutent_core_audit::log::store::{
    Copied, Failed, FileStore, Store, StoreError, Syncer, Writer, os_sync, os_write,
};
use rutent_core_audit::log::{AuditLog, Settings};
use rutent_core_audit::receipts::store::{
    DirectoryShelf, EvidenceStore, LogsRead, Shelf, ShelfContents, ShelfError, Shelved,
};

use crate::settings;

/// The log's store and the checkpoints': a file on the host's volume, copied as it is written.
pub type LogStore = Copied<FileStore, FileStore>;

/// The log as the core host opens it: on its copied file, reading the evidence store's bytes through the store's own
/// read.
pub type CoreLog = AuditLog<LogStore, LogsRead>;

/// Why a store didn't open.
#[derive(Debug)]
pub enum StoreRefused {
    /// The log's store or its copy: another core host holds its lock, the file can't be opened, or the copy holds what
    /// the store doesn't.
    LogStore(StoreError),
    /// The evidence store, or its copy.
    Evidence(AppendFailure),
    /// The log, opened on its store and the evidence store's read: a record it can't read back, or a statement gone.
    Log(AppendFailure),
    /// The checkpoint store, or its copy.
    Checkpoints(StoreError),
    /// The publication point.
    Publication(String),
}

/// A store's file, synced by `sync`, and its copy's: the copy is opened, and locked, before the store is read.
/// How the log's copy and the checkpoints' copy are written: the operating system's, which is the only one the host's
/// binary builds. A test builds others through [`crate::CoreHost::start_with`], to make a copy's write fail. A test
/// seam, as the syncer is: no setting, verb or environment variable reaches it in a deployment.
#[derive(Clone)]
pub struct CopyWriters {
    /// The log's copy.
    pub log: Writer,
    /// The checkpoints' copy.
    pub checkpoints: Writer,
}

impl Default for CopyWriters {
    fn default() -> Self {
        Self {
            log: os_write(),
            checkpoints: os_write(),
        }
    }
}

fn copied(
    path: &Path,
    copy: &Path,
    sync: Syncer,
    copy_write: Writer,
) -> Result<(LogStore, Failed), StoreError> {
    let store = FileStore::open_syncing(path, sync)?;
    let failed = store.failed();
    let copy = FileStore::open_writing(copy, os_sync(), copy_write)?;
    Ok((Copied::open(store, copy)?, failed))
}

/// The log's store and its copy, opened and locked first, so a second host on the same log is refused before it
/// touches anything, with the mark its file sets when a write or a sync fails.
///
/// # Errors
///
/// Where another store holds either file, either can't be opened, or the copy holds what the store doesn't.
pub fn log_store(log: &settings::Log, sync: Syncer) -> Result<(LogStore, Failed), StoreRefused> {
    log_store_writing(log, sync, os_write())
}

/// [`log_store`], its copy written by `copy_write`: a test's.
///
/// # Errors
///
/// As [`log_store`].
pub fn log_store_writing(
    log: &settings::Log,
    sync: Syncer,
    copy_write: Writer,
) -> Result<(LogStore, Failed), StoreRefused> {
    copied(&log.store, &log.copy, sync, copy_write).map_err(StoreRefused::LogStore)
}

/// The evidence store on its directory and its copy's, and the log opened on `store` with the evidence store's read,
/// each once. The shelf's lag and its mark are `shelf`'s.
///
/// # Errors
///
/// Where either refuses to open.
pub fn open_log(
    settings: Settings,
    store: LogStore,
    evidence: &settings::Evidence,
    shelf: &ShelfWatch,
) -> Result<(EvidenceStore, Rc<RefCell<CoreLog>>), StoreRefused> {
    let copied = CopiedShelf::open(&evidence.dir, &evidence.copy, shelf.clone())
        .map_err(StoreRefused::Evidence)?;
    let evidence = EvidenceStore::on(Box::new(copied)).map_err(StoreRefused::Evidence)?;
    let log = AuditLog::open(settings, store, evidence.for_the_log()).map_err(StoreRefused::Log)?;
    Ok((evidence, Rc::new(RefCell::new(log))))
}

/// The checkpoint store's file and its copy's, with the mark its file sets.
///
/// # Errors
///
/// Where another store holds either file, either can't be opened, or the copy holds what the store doesn't.
pub fn checkpoint_store(
    checkpoints: &settings::Checkpoints,
    sync: Syncer,
) -> Result<(LogStore, Failed), StoreRefused> {
    checkpoint_store_writing(checkpoints, sync, os_write())
}

/// [`checkpoint_store`], its copy written by `copy_write`: a test's.
///
/// # Errors
///
/// As [`checkpoint_store`].
pub fn checkpoint_store_writing(
    checkpoints: &settings::Checkpoints,
    sync: Syncer,
    copy_write: Writer,
) -> Result<(LogStore, Failed), StoreRefused> {
    copied(&checkpoints.store, &checkpoints.copy, sync, copy_write)
        .map_err(StoreRefused::Checkpoints)
}

/// How far each store's copy is behind it: what the store took that the copy isn't known to hold (`T-033-02`'s signal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Behind {
    /// The log's records.
    pub log: usize,
    /// The evidence store's statements and erasures.
    pub evidence: usize,
    /// The checkpoint store's records.
    pub checkpoints: usize,
}

/// What the host reads of the evidence store's shelf, which the evidence store holds: its copy's lag, and the mark set
/// when a write to the shelf failed.
#[derive(Debug, Clone, Default)]
pub struct ShelfWatch {
    behind: Rc<Cell<usize>>,
    failed: Failed,
}

impl ShelfWatch {
    /// How many statements and erasures the copy isn't known to hold.
    pub fn behind(&self) -> usize {
        self.behind.get()
    }

    /// The mark set when a write to the shelf failed.
    pub fn failed(&self) -> Failed {
        self.failed.clone()
    }
}

/// A change to a shelf, as its copy is sent it.
#[derive(Debug, Clone)]
enum Change {
    Put(Box<Shelved>),
    Erase(Digest),
}

/// The refusal of a shelf a write to which once failed.
const SHELF_FAILED: &str = "a write to the evidence store's shelf failed: nothing is trusted until a new process reads the disk back";

/// The evidence store's shelf on the host's volume, and its copy, each a [`DirectoryShelf`]. Each statement put and
/// each erasure is made on the shelf first, then on the copy, in order; both are idempotent, so a change the copy
/// didn't take is sent again, with every later one, before the next. A write to the shelf that fails sets the mark,
/// and every later call is refused (R-FSYNC): the host stops on it.
///
/// An erasure reaches the copy too, so the copy never keeps what the store erased (`REQ-AUD-13`); until it does, the
/// erasure is counted behind.
pub struct CopiedShelf {
    shelf: DirectoryShelf,
    copy: DirectoryShelf,
    behind: VecDeque<Change>,
    watch: ShelfWatch,
}

impl CopiedShelf {
    /// The shelf in `dir` and its copy in `copy`, each made where there is none and locked. What the shelf holds that
    /// the copy doesn't is sent to it; what the copy kept that the shelf erased is erased from it.
    ///
    /// # Errors
    ///
    /// Where either can't be opened or read, or the copy keeps a statement the shelf neither keeps nor erased, or
    /// keeps one other than the shelf's: the copy isn't the shelf's, or the shelf lost what it answered.
    pub fn open(dir: &Path, copy: &Path, watch: ShelfWatch) -> Result<Self, AppendFailure> {
        let unavailable = |_| AppendFailure::Unavailable;
        let mut shelf = DirectoryShelf::open(dir).map_err(unavailable)?;
        let mut copy = DirectoryShelf::open(copy).map_err(unavailable)?;
        let held = shelf.load().map_err(refusal)?;
        let copied = copy.load().map_err(refusal)?;
        let behind = changes_behind(&held, &copied).ok_or(AppendFailure::Refused(
            rutent_contracts::core_internal::Violation(
                rutent_core_audit::log::store::COPY_DIVERGED,
            ),
        ))?;
        let mut copied = CopiedShelf {
            shelf,
            copy,
            behind: behind.into(),
            watch,
        };
        copied.send();
        Ok(copied)
    }

    fn send(&mut self) {
        while let Some(change) = self.behind.front() {
            let sent = match change {
                Change::Put(shelved) => self.copy.put(shelved),
                Change::Erase(commitment) => self.copy.erase(commitment),
            };
            if sent.is_err() {
                break;
            }
            self.behind.pop_front();
        }
        self.watch.behind.set(self.behind.len());
    }

    fn refused_if_failed(&self) -> Result<(), ShelfError> {
        if self.watch.failed.is_set() {
            return Err(ShelfError::Unavailable(SHELF_FAILED.to_owned()));
        }
        Ok(())
    }

    fn made(&mut self, made: Result<(), ShelfError>, change: Change) -> Result<(), ShelfError> {
        if let Err(e) = made {
            self.watch.failed.set();
            return Err(e);
        }
        self.behind.push_back(change);
        self.send();
        Ok(())
    }
}

fn refusal(e: ShelfError) -> AppendFailure {
    match e {
        ShelfError::Unavailable(_) => AppendFailure::Unavailable,
        ShelfError::Corrupt(_) => {
            AppendFailure::Refused(rutent_contracts::core_internal::Violation(
                rutent_core_audit::receipts::store::NOT_A_KEPT_STATEMENT,
            ))
        }
    }
}

/// The changes that bring `copied` to `held`: its erasures first, then the statements it lacks, in their places. None
/// where `copied` keeps a statement `held` neither keeps nor erased, or keeps one other than `held`'s.
fn changes_behind(held: &ShelfContents, copied: &ShelfContents) -> Option<Vec<Change>> {
    let kept: BTreeMap<&str, &Shelved> = held
        .kept
        .iter()
        .map(|s| (s.kept.commitment.value.as_str(), s))
        .collect();
    let erased = |value: &str| held.erased.iter().any(|e| e.as_str() == value);
    for c in &copied.kept {
        let value = c.kept.commitment.value.as_str();
        match kept.get(value) {
            Some(s) if *s == c => {}
            None if erased(value) => {}
            _ => return None,
        }
    }
    let mut changes = Vec::new();
    for value in &held.erased {
        if !copied.erased.contains(value) {
            let commitment = held_commitment(value);
            changes.push(Change::Erase(commitment));
        }
    }
    let mut missing: Vec<&Shelved> = held
        .kept
        .iter()
        .filter(|s| !copied.kept.contains(s))
        .collect();
    missing.sort_by_key(|s| s.place);
    changes.extend(
        missing
            .into_iter()
            .map(|s| Change::Put(Box::new(s.clone()))),
    );
    Some(changes)
}

/// The SHA-256 commitment whose digest value is `value`, as a shelf's erasure names it.
fn held_commitment(value: &rutent_contracts::module_interface::DigestValue) -> Digest {
    Digest {
        algorithm: rutent_contracts::module_interface::DigestAlgorithm::Sha256,
        value: value.clone(),
    }
}

impl Shelf for CopiedShelf {
    fn put(&mut self, shelved: &Shelved) -> Result<(), ShelfError> {
        self.refused_if_failed()?;
        let made = self.shelf.put(shelved);
        self.made(made, Change::Put(Box::new(shelved.clone())))
    }

    fn erase(&mut self, commitment: &Digest) -> Result<(), ShelfError> {
        self.refused_if_failed()?;
        let made = self.shelf.erase(commitment);
        self.made(made, Change::Erase(commitment.clone()))
    }

    fn load(&mut self) -> Result<ShelfContents, ShelfError> {
        self.refused_if_failed()?;
        self.shelf.load()
    }
}

/// The publication point (`T-030-05` (3)): a directory, the settings', where each checkpoint is written to
/// `checkpoints/<tick>.json` and its opening to `openings/<tick>.json`, each whole, synced and renamed into place. The
/// openings sit apart because a published salt lets anyone holding a root test a checkpoint against it (`THR-130`,
/// `F-022`'s notes): `T-030-12` gives the appointed checker alone the reach to them.
///
/// Publication is at least once: a checkpoint already there with the same bytes is published again as a no-op. One
/// there with other bytes is refused, never overwritten: it would be a second word for its tick.
#[derive(Debug, Clone)]
pub struct Publication {
    checkpoints: PathBuf,
    openings: PathBuf,
}

impl Publication {
    /// The publication point at `dir`, its two directories made where there are none.
    ///
    /// # Errors
    ///
    /// Where either can't be made.
    pub fn open(dir: &Path) -> Result<Self, StoreRefused> {
        let (checkpoints, openings) = (dir.join("checkpoints"), dir.join("openings"));
        for d in [&checkpoints, &openings] {
            fs::create_dir_all(d)
                .map_err(|e| StoreRefused::Publication(format!("{}: {e}", d.display())))?;
        }
        Ok(Publication {
            checkpoints,
            openings,
        })
    }

    /// Writes `opening`, then `checkpoint`, for `tick`: a checkpoint is never there without its opening.
    ///
    /// # Errors
    ///
    /// Where a write fails, or a different checkpoint or opening is already there for `tick`.
    pub fn publish(&self, tick: &str, checkpoint: &[u8], opening: &[u8]) -> Result<(), String> {
        let name = format!("{tick}.json");
        write_once(&self.openings, &name, opening)?;
        write_once(&self.checkpoints, &name, checkpoint)
    }

    /// The checkpoints published, by tick, as they were written.
    pub fn checkpoints(&self) -> BTreeMap<String, Vec<u8>> {
        read_all(&self.checkpoints)
    }

    /// The openings published, by tick.
    pub fn openings(&self) -> BTreeMap<String, Vec<u8>> {
        read_all(&self.openings)
    }
}

fn read_all(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut all = BTreeMap::new();
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if let Some(tick) = name.strip_suffix(".json")
            && let Ok(bytes) = fs::read(item.path())
        {
            all.insert(tick.to_owned(), bytes);
        }
    }
    all
}

/// Writes `bytes` to `dir/name`, whole and synced, where nothing is there; where the same bytes are, does nothing.
fn write_once(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let path = dir.join(name);
    match fs::read(&path) {
        Ok(there) if there == bytes => return Ok(()),
        Ok(_) => {
            return Err(format!(
                "{} holds another word for its tick",
                path.display()
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let part = dir.join(format!("{name}.part"));
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = File::create(&part).map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    fs::rename(&part, &path).map_err(failed)?;
    File::open(dir).and_then(|d| d.sync_all()).map_err(failed)
}

/// What a restore wrote back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restored {
    /// The log's records.
    pub log: usize,
    /// The statements the evidence store keeps.
    pub kept: usize,
    /// The statements it erased.
    pub erased: usize,
    /// The checkpoint store's records.
    pub checkpoints: usize,
}

/// Why a restore wrote nothing back, or stopped.
#[derive(Debug)]
pub enum RestoreRefused {
    /// The store at this path isn't lost: it holds something, and a restore never writes over a store.
    NotLost(PathBuf),
    /// A store or a copy couldn't be read or written.
    Store(PathBuf, String),
}

/// Restores the log, the evidence store and the checkpoint store from their copies (`T-030-05` (4)), onto a volume that
/// lost them: each store must be empty or missing, or nothing is written. Each copy is opened, and locked, as its store
/// is, so no host may run on it meanwhile. Nothing here checks what the copies hold: the host's start does, before Core
/// takes a call (the log's own checks as it opens, then the checkpoints' over the log).
///
/// # Errors
///
/// Where a store isn't lost, or a store or a copy can't be read or written.
pub fn restore(settings: &crate::Settings) -> Result<Restored, RestoreRefused> {
    for file in [&settings.log.store, &settings.checkpoints.store] {
        if fs::metadata(file).is_ok_and(|m| m.len() > 0) {
            return Err(RestoreRefused::NotLost(file.clone()));
        }
    }
    let dir = &settings.evidence.dir;
    for part in ["kept", "erased"] {
        if fs::read_dir(dir.join(part)).is_ok_and(|mut items| items.next().is_some()) {
            return Err(RestoreRefused::NotLost(dir.clone()));
        }
    }
    let log = restore_file(&settings.log.copy, &settings.log.store)?;
    let checkpoints = restore_file(&settings.checkpoints.copy, &settings.checkpoints.store)?;
    let failed = |path: &Path| {
        let path = path.to_path_buf();
        move |e: ShelfError| RestoreRefused::Store(path, format!("{e:?}"))
    };
    let held = DirectoryShelf::open(&settings.evidence.copy)
        .and_then(|mut copy| copy.load())
        .map_err(failed(&settings.evidence.copy))?;
    let mut shelf = DirectoryShelf::open(dir).map_err(failed(dir))?;
    for commitment in &held.erased {
        shelf
            .erase(&held_commitment(commitment))
            .map_err(failed(dir))?;
    }
    for shelved in &held.kept {
        shelf.put(shelved).map_err(failed(dir))?;
    }
    Ok(Restored {
        log,
        kept: held.kept.len(),
        erased: held.erased.len(),
        checkpoints,
    })
}

/// Appends every record of the store in the file `copy` to the store in the file `store`, in order.
fn restore_file(copy: &Path, store: &Path) -> Result<usize, RestoreRefused> {
    let failed = |path: &Path| {
        let path = path.to_path_buf();
        move |e: StoreError| RestoreRefused::Store(path, format!("{e:?}"))
    };
    let records = FileStore::open(copy)
        .and_then(|mut c| c.records())
        .map_err(failed(copy))?;
    let mut restored = FileStore::open_syncing(store, os_sync()).map_err(failed(store))?;
    for record in &records {
        restored.append(record).map_err(failed(store))?;
    }
    Ok(records.len())
}
