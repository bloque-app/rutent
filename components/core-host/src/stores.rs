//! The log, the evidence store and the checkpoint store on the deployment's disk (`T-030-01`'s ports; `T-030-05` puts
//! each on a volume of its own).
//!
//! The log's store is one append-only file, held under an exclusive lock for as long as the host runs
//! ([`FileStore::open`]): a second core host started on the same log is refused there, before it opens anything else
//! (`INV-8`). The evidence store is a directory ([`EvidenceStore::open`]), and the checkpoints a file of their own,
//! apart from the log's (ADR-0005).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use rutent_contracts::core_internal::calls::AppendFailure;
use rutent_core_audit::log::store::{FileStore, StoreError};
use rutent_core_audit::log::{AuditLog, Settings};
use rutent_core_audit::receipts::store::{EvidenceStore, LogsRead};

/// The log as the core host opens it: on its file, reading the evidence store's bytes through the store's own read.
pub type CoreLog = AuditLog<FileStore, LogsRead>;

/// Why a store didn't open.
#[derive(Debug)]
pub enum StoreRefused {
    /// The log's store: another core host holds its lock, or the file can't be opened.
    LogStore(StoreError),
    /// The evidence store.
    Evidence(AppendFailure),
    /// The log, opened on its store and the evidence store's read: a record it can't read back, or a statement gone.
    Log(AppendFailure),
    /// The checkpoint store.
    Checkpoints(StoreError),
}

/// The log's store, opened and locked first, so a second host on the same log is refused before it touches anything.
///
/// # Errors
///
/// Where another store holds the file, or it can't be opened.
pub fn log_store(path: &Path) -> Result<FileStore, StoreRefused> {
    FileStore::open(path).map_err(StoreRefused::LogStore)
}

/// The evidence store on `dir`, and the log opened on `store` with the evidence store's read, each once.
///
/// # Errors
///
/// Where either refuses to open.
pub fn open_log(
    settings: Settings,
    store: FileStore,
    dir: &Path,
) -> Result<(EvidenceStore, Rc<RefCell<CoreLog>>), StoreRefused> {
    let evidence = EvidenceStore::open(dir).map_err(StoreRefused::Evidence)?;
    let log = AuditLog::open(settings, store, evidence.for_the_log()).map_err(StoreRefused::Log)?;
    Ok((evidence, Rc::new(RefCell::new(log))))
}

/// The checkpoint store's file.
///
/// # Errors
///
/// Where another store holds the file, or it can't be opened.
pub fn checkpoint_store(path: &Path) -> Result<FileStore, StoreRefused> {
    FileStore::open(path).map_err(StoreRefused::Checkpoints)
}
