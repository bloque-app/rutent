//! The cold store for what the program archives (`T-030-06` (5), `EXP-1`'s `G-33`; the milestone reviewer's rulings of
//! 2026-12-04): a directory off the replicas holding ended orders' archive rows, each as the program packed it, at
//! `<order's id in hex>/<row number>.rsa1`.
//!
//! - **Out of the actor, in this order.** [`VosHost::sweep_cold`](crate::host::VosHost::sweep_cold) reads each row the program lists as droppable, writes it here and
//!   syncs the file and its directory, reads it back and compares it byte for byte, and only then asks the program to
//!   drop it, naming the row's BLAKE2b-256 digest, which the program checks against the row it holds and keeps. A
//!   write that fails, or a read-back that differs, stops the sweep before that row is dropped.
//! - **Read back through the digest.** Every row read here is checked against the digest the program kept before it
//!   is used ([`ColdStore::row`]): a row damaged or replaced here fails the read, never answers a wrong record.
//! - **Nothing deleted.** How much the store may hold is the owner's item `vos-storage-bound`; until it is answered the
//!   store deletes nothing, and the share of its volume in use is read ([`ColdStore::share_used`]) for the signal the
//!   host server raises past its setting (80% by default, `T-033-01`'s runbook).

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use rutent_stm::archive::{Entry, unpack};

/// Where a cold row is written and read: the store itself, or a stand-in a test makes fail.
pub trait ColdFiles {
    /// Writes `bytes` as row `chunk` of `order`, durably: once this returns, the file and its directory are synced.
    ///
    /// # Errors
    ///
    /// Where it couldn't be written or synced.
    fn write(&self, order: &[u8], chunk: u64, bytes: &[u8]) -> io::Result<()>;

    /// Row `chunk` of `order`, as stored.
    ///
    /// # Errors
    ///
    /// Where it can't be read.
    fn read(&self, order: &[u8], chunk: u64) -> io::Result<Vec<u8>>;
}

/// The cold store on its directory.
#[derive(Debug, Clone)]
pub struct ColdStore {
    pub dir: PathBuf,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

impl ColdStore {
    /// The store at `dir`.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        ColdStore { dir: dir.into() }
    }

    /// Where row `chunk` of `order` is kept.
    pub fn path(&self, order: &[u8], chunk: u64) -> PathBuf {
        self.dir.join(hex(order)).join(format!("{chunk}.rsa1"))
    }

    /// Row `chunk` of `order`, checked against `digest` before it is unpacked.
    ///
    /// # Errors
    ///
    /// Where it can't be read, isn't the row the digest names, or doesn't unpack.
    pub fn row(&self, order: &[u8], chunk: u64, digest: &[u8; 32]) -> Result<Vec<Entry>, String> {
        let bytes = self
            .read(order, chunk)
            .map_err(|e| format!("{}: {e}", self.path(order, chunk).display()))?;
        if rutent_stm_vos_program::digest(&bytes) != *digest {
            return Err(format!(
                "{} is not the archive row the program kept the digest of",
                self.path(order, chunk).display()
            ));
        }
        unpack(&bytes).map_err(|e| format!("{}: {}", self.path(order, chunk).display(), e.0))
    }

    /// The share of the store's volume in use, from 0 to 1, as `statvfs` reports it.
    ///
    /// # Errors
    ///
    /// Where the volume can't be read.
    pub fn share_used(&self) -> io::Result<f64> {
        std::fs::create_dir_all(&self.dir)?;
        let path = std::ffi::CString::new(self.dir.as_os_str().as_encoded_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        // SAFETY: a zeroed statvfs, filled by the call on a NUL-terminated path.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let total = stat.f_blocks as f64;
        if total == 0.0 {
            return Ok(0.0);
        }
        Ok(1.0 - stat.f_bavail as f64 / total)
    }
}

impl ColdFiles for ColdStore {
    fn write(&self, order: &[u8], chunk: u64, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(order, chunk);
        let dir = path.parent().expect("a row's directory").to_path_buf();
        let fresh = !dir.exists();
        std::fs::create_dir_all(&dir)?;
        if fresh {
            sync_dir(&self.dir)?;
        }
        let staged = path.with_extension("rsa1.new");
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&staged, &path)?;
        sync_dir(&dir)
    }

    fn read(&self, order: &[u8], chunk: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        std::fs::File::open(self.path(order, chunk))?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// What a sweep moved to the cold store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    /// The archive rows dropped from the actor, each held in the cold store first.
    pub dropped: u64,
}
