//! The state machine's backup and its restore (`T-030-06` (2) and (3); `m4-backup-window`).
//!
//! - **At most 15 minutes lost.** The pinned VOS gives no online snapshot, so a backup is a halted export
//!   ([`Machine::back_up`]): the host halted, everything exported, the host resumed.
//!   The core host takes one every period ([`settings::Backup`]), which may be no longer than [`WINDOW`], on the thread
//!   that holds Core, so no submit meets the halt. The window is the owner's answer, fixed, never a setting.
//! - **Each backup** is written to the backups' directory as `stm-<milliseconds since the epoch>.json` (its entries,
//!   then synced and renamed into place, the directory synced), and the time it held the host halted is written to
//!   the standard error, for `F-030`'s notes. None is deleted here: keeping them is the operator's (`T-033-01`), and
//!   keeping them off the replicas' hosts is `T-030-12`'s.
//! - **A late backup raises a signal.** Where no backup has completed within [`WINDOW`] of the last one (or of the
//!   host's start), the signal is raised once, written to the standard error, and kept for `T-033-02` to export
//!   ([`BackupClock`]); a backup that completes ends it. A thread of its own watches the clock ([`watch`]), so a
//!   backup that hangs still raises it.
//! - **The restore** ([`restore`], `rutent-core-host restore-stm SETTINGS [EXPORT]`): with the core host down, the
//!   restore's marker is written beside the state machine's directory first, saying it is importing; the directory is
//!   moved aside, never removed; the export (the latest by default) is imported onto an empty one and the host
//!   resumed; and only then does the marker say it imported. Each write of the marker is synced, its directory too.
//!   The core host refuses to start on a marker that says importing, so a restore cut off anywhere is run again, and a
//!   start never runs on a half-made store nor loses the holds (the row review of #405, L2). The next start after one
//!   that finished holds for the operator each order the log has and the restored store lacks before it feeds
//!   anything, and clears the marker once every hold is recorded.
//! - **A host left halted.** A backup whose resume fails may leave the state machine halted, taking no submit: the
//!   core host stops, and its process exits for its supervisor to start it again (the row review of #405, L3).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rutent_contracts::state_machine::host::SnapshotEntry;
use serde::{Deserialize, Serialize};

use crate::machine::{self, Machine};
use crate::settings;

/// The most acknowledged work a restore may lose (`m4-backup-window`, the owner's answer of 2026-12-01): 15 minutes.
pub const WINDOW: Duration = Duration::from_secs(15 * 60);

/// The suffix of the restore's marker, a file beside the state machine's directory (`stm` has `stm.restore`): it says
/// the restore is importing, then that it imported, until the core host's start has held every order the restored
/// store lacks.
pub const MARKER: &str = ".restore";

/// What the restore's marker says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker {
    /// A restore from this backup began and hasn't finished: the store may be half made.
    Importing(String),
    /// A restore from this backup finished, and its holds aren't all recorded yet.
    Imported(String),
}

/// Why a backup failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFailed {
    /// What failed.
    pub why: String,
    /// Whether the state machine may be left halted: its resume failed.
    pub halted: bool,
}

impl std::fmt::Display for BackupFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// The file a backup is written to, under the backups' directory.
const PREFIX: &str = "stm-";

/// Why the backup settings are refused at start-up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupRefused {
    /// A period of zero.
    ZeroPeriod,
    /// A period longer than [`WINDOW`]: a restore could lose more than the window.
    LongerThanWindow {
        /// The period, in milliseconds.
        period_ms: u64,
    },
}

/// Refuses a period of zero, or one longer than [`WINDOW`].
///
/// # Errors
///
/// As [`BackupRefused`] says.
pub fn check(backup: &settings::Backup) -> Result<(), BackupRefused> {
    if backup.period_ms == 0 {
        return Err(BackupRefused::ZeroPeriod);
    }
    if u128::from(backup.period_ms) > WINDOW.as_millis() {
        return Err(BackupRefused::LongerThanWindow {
            period_ms: backup.period_ms,
        });
    }
    Ok(())
}

/// A backup file's body.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    entries: Vec<SnapshotEntry>,
}

/// One backup taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    /// Its file.
    pub file: PathBuf,
    /// How many entries it holds.
    pub entries: usize,
    /// How long the host was halted for it.
    pub halted: Duration,
}

/// When the last backup completed, where another thread reads it; and whether the late signal is raised.
#[derive(Debug, Clone)]
pub struct BackupClock {
    since: Instant,
    /// Milliseconds after `since` of the last backup completed, or of the clock's start.
    last: Arc<AtomicU64>,
    raised: Arc<AtomicBool>,
    window: Duration,
}

impl BackupClock {
    /// A clock started now, late past [`WINDOW`].
    pub fn new() -> Self {
        Self::within(WINDOW)
    }

    /// A clock started now, late past `window`: [`WINDOW`] in production, and a short one in a test.
    pub fn within(window: Duration) -> Self {
        BackupClock {
            since: Instant::now(),
            last: Arc::new(AtomicU64::new(0)),
            raised: Arc::new(AtomicBool::new(false)),
            window,
        }
    }

    fn millis(&self, at: Instant) -> u64 {
        u64::try_from(at.saturating_duration_since(self.since).as_millis()).unwrap_or(u64::MAX)
    }

    /// A backup completed at `at`: the late signal, if raised, ends.
    pub fn completed(&self, at: Instant) {
        self.last.store(self.millis(at), Ordering::SeqCst);
        if self.raised.swap(false, Ordering::SeqCst) {
            eprintln!("rutent-core-host: signal ended: a backup completed");
        }
    }

    /// How long since the last backup completed, at `now`.
    pub fn since_last(&self, now: Instant) -> Duration {
        Duration::from_millis(
            self.millis(now)
                .saturating_sub(self.last.load(Ordering::SeqCst)),
        )
    }

    /// Whether no backup has completed within the window, at `now`.
    pub fn late(&self, now: Instant) -> bool {
        self.since_last(now) > self.window
    }

    /// Whether the late signal is raised now (`T-033-02` exports it).
    pub fn raised(&self) -> bool {
        self.raised.load(Ordering::SeqCst)
    }

    /// Raises the late signal at `now` where no backup has completed within the window, once until one does: true
    /// when it is raised by this call.
    pub fn signal_if_late(&self, now: Instant) -> bool {
        if self.late(now) && !self.raised.swap(true, Ordering::SeqCst) {
            eprintln!(
                "rutent-core-host: signal: no backup of the state machine has completed for {:?}, past its window of {:?}",
                self.since_last(now),
                self.window
            );
            return true;
        }
        false
    }
}

impl Default for BackupClock {
    fn default() -> Self {
        Self::new()
    }
}

/// Watches `clock` every `every` on a thread of its own, raising the late signal while no backup completes.
pub fn watch(clock: BackupClock, every: Duration) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(every);
            clock.signal_if_late(Instant::now());
        }
    })
}

/// The backups of one host: where they go, how often, and the clock the signal reads.
#[derive(Debug)]
pub struct Backups {
    dir: PathBuf,
    period: Duration,
    next: Instant,
    clock: BackupClock,
}

impl Backups {
    /// Backups to `settings`' directory every period, the first one period from now.
    pub fn new(settings: &settings::Backup, clock: BackupClock) -> Self {
        let period = Duration::from_millis(settings.period_ms);
        Backups {
            dir: settings.dir.clone(),
            period,
            next: Instant::now() + period,
            clock,
        }
    }

    /// Whether a backup is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        now >= self.next
    }

    /// How long until the next backup is due, at `now`.
    pub fn wait(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    /// The clock the late signal reads.
    pub fn clock(&self) -> &BackupClock {
        &self.clock
    }

    /// Takes a backup of `machine` and writes it. The next is due one period after this one ends, whether it was taken
    /// or not, so an export as long as its period never makes the next due at once, and the calls waiting meanwhile
    /// are answered first (the row review of #411); one not taken leaves the clock as it was, so the late signal comes
    /// once the window passes.
    ///
    /// # Errors
    ///
    /// Where the host refuses the export, or the file can't be written.
    pub fn take(&mut self, machine: &mut dyn Machine) -> Result<Taken, BackupFailed> {
        let taken = self.take_now(machine);
        self.next = Instant::now() + self.period;
        taken
    }

    fn take_now(&mut self, machine: &mut dyn Machine) -> Result<Taken, BackupFailed> {
        let started = Instant::now();
        let entries = machine.back_up().map_err(|e| match e {
            machine::BackUpFailed::Taken(e) => BackupFailed {
                why: format!("the state machine's export: {e:?}"),
                halted: false,
            },
            machine::BackUpFailed::StillHalted(e) => BackupFailed {
                why: format!("the state machine's resume after its export: {e:?}"),
                halted: true,
            },
        })?;
        let halted = started.elapsed();
        let file = write(&self.dir, &entries).map_err(|why| BackupFailed { why, halted: false })?;
        self.clock.completed(Instant::now());
        let taken = Taken {
            file,
            entries: entries.len(),
            halted,
        };
        eprintln!(
            "rutent-core-host: backup {}: {} entries, the state machine halted for {} ms",
            taken.file.display(),
            taken.entries,
            taken.halted.as_millis()
        );
        Ok(taken)
    }
}

fn failed(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

fn sync_dir(dir: &Path) -> Result<(), String> {
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| failed(dir, e))
}

/// Writes `entries` to a new backup file under `dir`, synced and renamed into place, the directory synced.
///
/// # Errors
///
/// Where the file can't be written.
pub fn write(dir: &Path, entries: &[SnapshotEntry]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| failed(dir, e))?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut file = dir.join(format!("{PREFIX}{millis}.json"));
    let mut n = 1;
    while file.exists() {
        file = dir.join(format!("{PREFIX}{millis}-{n}.json"));
        n += 1;
    }
    let staged = file.with_extension("json.new");
    let body = serde_json::to_vec(&Export {
        entries: entries.to_vec(),
    })
    .map_err(|e| failed(&file, e))?;
    std::fs::write(&staged, body).map_err(|e| failed(&staged, e))?;
    std::fs::File::open(&staged)
        .and_then(|f| f.sync_all())
        .map_err(|e| failed(&staged, e))?;
    std::fs::rename(&staged, &file).map_err(|e| failed(&file, e))?;
    sync_dir(dir)?;
    Ok(file)
}

/// Every backup file under `dir`, oldest first.
pub fn backups(dir: &Path) -> Vec<PathBuf> {
    let Ok(items) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(u128, String, PathBuf)> = items
        .filter_map(Result::ok)
        .map(|item| item.path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            let stem = name.strip_prefix(PREFIX)?.strip_suffix(".json")?;
            let millis = stem.split('-').next()?.parse().ok()?;
            Some((millis, name, path))
        })
        .collect();
    files.sort();
    files.into_iter().map(|(_, _, path)| path).collect()
}

/// The entries of the backup file `file`.
///
/// # Errors
///
/// Where it can't be read, or isn't a backup.
pub fn read(file: &Path) -> Result<Vec<SnapshotEntry>, String> {
    let bytes = std::fs::read(file).map_err(|e| failed(file, e))?;
    let export: Export = serde_json::from_slice(&bytes).map_err(|e| failed(file, e))?;
    Ok(export.entries)
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The backup it imported.
    pub from: PathBuf,
    /// Its entries.
    pub entries: usize,
    /// Where the directory it replaced was moved, if there was one.
    pub moved: Option<PathBuf>,
}

/// Restores the state machine `settings` name from the backup `from`, or the latest under the backups' directory: the
/// marker written beside the machine's directory saying it is importing, the directory moved aside, the backup imported
/// onto an empty one and the host resumed, and the marker then saying it imported, each write synced. Run with the
/// core host down; one cut off anywhere is run again.
///
/// # Errors
///
/// Where there is no backup, it can't be read, the directory can't be moved, the marker can't be written, or the host
/// refuses the import.
pub fn restore(settings: &crate::Settings, from: Option<&Path>) -> Result<Restored, String> {
    let from = match from {
        Some(file) => file.to_path_buf(),
        None => {
            let dir = &settings.backup.dir;
            backups(dir)
                .pop()
                .ok_or_else(|| format!("{} holds no backup", dir.display()))?
        }
    };
    let entries = read(&from)?;
    let count = entries.len();
    let dir = machine::directory(&settings.state_machine)
        .map_err(|e| format!("{e:?}"))?
        .to_path_buf();
    let marker = marker_of(&dir);
    write_marker(&marker, &Marker::Importing(from.display().to_string()))?;
    let moved = if dir.exists() {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let name = dir
            .file_name()
            .map_or_else(|| "stm".into(), |n| n.to_string_lossy().into_owned());
        let aside = dir.with_file_name(format!("{name}.before-restore-{millis}"));
        std::fs::rename(&dir, &aside).map_err(|e| failed(&dir, e))?;
        Some(aside)
    } else {
        None
    };
    machine::import(&settings.state_machine, entries)
        .map_err(|e| format!("the import of {}: {e:?}", from.display()))?;
    sync_dir(&dir)?;
    write_marker(&marker, &Marker::Imported(from.display().to_string()))?;
    Ok(Restored {
        from,
        entries: count,
        moved,
    })
}

/// The restore's marker beside `dir`, the state machine's directory.
fn marker_of(dir: &Path) -> PathBuf {
    let name = dir
        .file_name()
        .map_or_else(|| "stm".into(), |n| n.to_string_lossy().into_owned());
    dir.with_file_name(format!("{name}{MARKER}"))
}

/// Writes `said` to the marker at `path`: to a file beside it, synced, renamed into place, its directory synced.
fn write_marker(path: &Path, said: &Marker) -> Result<(), String> {
    let text = match said {
        Marker::Importing(from) => format!("importing {from}\n"),
        Marker::Imported(from) => format!("imported {from}\n"),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
    }
    let partial = path.with_extension("restore-partial");
    std::fs::write(&partial, text).map_err(|e| failed(&partial, e))?;
    std::fs::File::open(&partial)
        .and_then(|f| f.sync_all())
        .map_err(|e| failed(&partial, e))?;
    std::fs::rename(&partial, path).map_err(|e| failed(path, e))?;
    path.parent().map_or(Ok(()), sync_dir)
}

/// What the restore's marker beside the machine `settings` name says, if there is one.
pub fn marker(settings: &settings::StateMachine) -> Option<Marker> {
    let dir = machine::directory(settings).ok()?;
    let text = std::fs::read_to_string(marker_of(dir)).ok()?;
    let text = text.trim();
    if let Some(from) = text.strip_prefix("imported ") {
        Some(Marker::Imported(from.to_owned()))
    } else {
        // A marker that says anything else is a restore not known to have finished.
        Some(Marker::Importing(
            text.strip_prefix("importing ").unwrap_or(text).to_owned(),
        ))
    }
}

/// The backup a finished restore imported, while the marker says so.
pub fn imported(settings: &settings::StateMachine) -> Option<String> {
    match marker(settings)? {
        Marker::Imported(from) => Some(from),
        Marker::Importing(_) => None,
    }
}

/// Removes the restore's marker, once every hold it called for is recorded, its directory synced.
///
/// # Errors
///
/// Where it can't be removed.
pub fn clear_imported(settings: &settings::StateMachine) -> Result<(), String> {
    let dir = machine::directory(settings).map_err(|e| format!("{e:?}"))?;
    let marker = marker_of(dir);
    match std::fs::remove_file(&marker) {
        Ok(()) => marker.parent().map_or(Ok(()), sync_dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failed(&marker, e)),
    }
}
