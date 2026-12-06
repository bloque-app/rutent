//! A file-backed, read-only [`StateStore`] (`T-032-05` (d)): one directory per provider under one root the proxy role's
//! settings name, one file per state key.
//!
//! **This is read-only, operator-seeded state for the simulated providers' scripted behaviours.** It is not the answer
//! for real providers that write state: that is a separate design item (binding 0.3.0's conditional writes,
//! `T-031-11`). The role opens nothing for writing; the harness writes the files from outside, and only where a
//! deployment's settings name a directory at all. With none named, the store is [`NoState`](super::NoState).
//!
//! What keeps a read inside its own provider's directory:
//! - The directory is the **admitted provider's identifier**, which the platform takes from the calling process's
//!   own context (`DEC-9`), never from anything in the call. Provider `x` asking for a key that exists only under `y`
//!   finds nothing, whatever the key says.
//! - The root, then each provider's directory, is opened once, with `O_DIRECTORY` and `O_NOFOLLOW`; a key is read
//!   with `openat` (`openat2` with `RESOLVE_BENEATH` and `RESOLVE_NO_SYMLINKS` where the kernel has it) relative to
//!   that directory's descriptor, and `O_NOFOLLOW`, so a symlink planted in the directory is refused, not followed.
//! - A key becomes a file name by [`escape`]: every byte outside `[A-Za-z0-9._-]` is `%XX`, so `script/next/x` is the
//!   one name `script%2Fnext%2Fx`, with no path syntax left. The mapping is one-to-one (`%` is escaped too). An empty
//!   key, `.` and `..` are refused.
//! - Only a regular file is read (`O_NONBLOCK` and `fstat`, so a FIFO or a device never blocks or answers), no larger
//!   than the settings' cap, and only if it is UTF-8. Past the cap, or not text, the read answers `None` and is
//!   recorded as a refusal ([`FileState::take_refusals`]); it never truncates.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::world::StateStore;

/// The largest file a read answers, in bytes, where the settings name none.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 65_536;

fn default_max_file_bytes() -> u64 {
    DEFAULT_MAX_FILE_BYTES
}

/// The proxy role's state setting: the root directory of the providers' state files, and the largest file a read
/// answers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateSettings {
    /// The root directory: one subdirectory per provider, by the provider's escaped identifier. It lies outside every
    /// provider's sandbox: the platform reads it, never a provider's process.
    pub dir: PathBuf,
    /// The largest file a read answers, in bytes.
    #[serde(default = "default_max_file_bytes")]
    pub max_file_bytes: u64,
}

/// Why the store didn't open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRefused(pub String);

impl std::fmt::Display for StateRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A read the store refused: not a missing file, which is no state, but one that is there and isn't answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRefusal {
    /// The provider that asked.
    pub provider: String,
    /// The key it asked for.
    pub key: String,
    /// Why not.
    pub why: &'static str,
}

/// `text` as one file name: every byte outside `[A-Za-z0-9._-]` as `%` and two uppercase hex digits. One-to-one, and
/// with no `/`, NUL or other path syntax left in it.
#[must_use]
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether `text` may be a name at all: not empty, not `.` or `..`.
fn nameable(text: &str) -> bool {
    !(text.is_empty() || text == "." || text == "..")
}

/// A read-only store of each provider's state, in files. See the module's documentation.
#[derive(Debug)]
pub struct FileState {
    root: OwnedFd,
    max_file_bytes: u64,
    /// Each provider's directory, opened once, by its identifier.
    providers: BTreeMap<String, OwnedFd>,
    refusals: Vec<StateRefusal>,
    said: BTreeSet<(String, String, &'static str)>,
}

impl FileState {
    /// The store over the root `settings` name.
    ///
    /// # Errors
    ///
    /// Where the root isn't a directory, is a symlink, or can't be opened.
    pub fn open(settings: &StateSettings) -> Result<Self, StateRefused> {
        let root = open_path(&settings.dir).map_err(|e| {
            StateRefused(format!(
                "the state directory {}: {e}",
                settings.dir.display()
            ))
        })?;
        Ok(Self {
            root,
            max_file_bytes: settings.max_file_bytes,
            providers: BTreeMap::new(),
            refusals: Vec::new(),
            said: BTreeSet::new(),
        })
    }

    /// The reads refused since this was last asked, each once however often it was asked.
    pub fn take_refusals(&mut self) -> Vec<StateRefusal> {
        std::mem::take(&mut self.refusals)
    }

    fn refuse(&mut self, provider: &str, key: &str, why: &'static str) -> Option<String> {
        if self.said.insert((provider.to_owned(), key.to_owned(), why)) {
            self.refusals.push(StateRefusal {
                provider: provider.to_owned(),
                key: key.to_owned(),
                why,
            });
        }
        None
    }

    /// `provider`'s directory, opened the first time it is asked for and kept; none where it has no directory.
    fn directory(&mut self, provider: &str) -> Result<Option<RawFd>, &'static str> {
        if !self.providers.contains_key(provider) {
            if !nameable(provider) {
                return Err("the provider's identifier is not a name");
            }
            match open_at(
                self.root.as_raw_fd(),
                &escape(provider),
                libc::O_RDONLY | libc::O_DIRECTORY,
            ) {
                Ok(fd) => {
                    self.providers.insert(provider.to_owned(), fd);
                }
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
                Err(_) => return Err("the provider's directory can't be opened"),
            }
        }
        Ok(self.providers.get(provider).map(|fd| fd.as_raw_fd()))
    }
}

impl StateStore for FileState {
    fn read(&mut self, provider: &str, key: &str) -> Option<String> {
        if !nameable(key) {
            return self.refuse(provider, key, "the key is not a name");
        }
        let directory = match self.directory(provider) {
            Ok(Some(directory)) => directory,
            Ok(None) => return None,
            Err(why) => return self.refuse(provider, key, why),
        };
        let file = match open_at(directory, &escape(key), libc::O_RDONLY | libc::O_NONBLOCK) {
            Ok(file) => file,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return None,
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return self.refuse(provider, key, "the entry is a symlink");
            }
            Err(_) => return self.refuse(provider, key, "the entry can't be opened"),
        };
        let mut file = File::from(file);
        let Ok(meta) = file.metadata() else {
            return self.refuse(provider, key, "the entry can't be inspected");
        };
        if !meta.is_file() {
            return self.refuse(provider, key, "the entry is not a regular file");
        }
        if meta.len() > self.max_file_bytes {
            return self.refuse(provider, key, "the file is past the size cap");
        }
        let mut bytes = Vec::new();
        if (&mut file)
            .take(self.max_file_bytes + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return self.refuse(provider, key, "the file can't be read");
        }
        if bytes.len() as u64 > self.max_file_bytes {
            return self.refuse(provider, key, "the file is past the size cap");
        }
        match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(_) => self.refuse(provider, key, "the file is not UTF-8"),
        }
    }
}

/// Opens the directory at `path`, refusing a symlink and anything that is not a directory.
fn open_path(path: &Path) -> io::Result<OwnedFd> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in the path"))?;
    // SAFETY: `c` is a NUL-terminated path that outlives the call.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    owned(fd)
}

fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: `fd` is a descriptor the call just returned, which nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

/// Opens `name`, one path component, relative to the directory `dir`, never following a symlink.
fn open_at(dir: RawFd, name: &str, flags: libc::c_int) -> io::Result<OwnedFd> {
    let c = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in the name"))?;
    #[cfg(target_os = "linux")]
    {
        // `openat2` (Linux 5.6): `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`. Where the kernel lacks
        // it, `openat` below, with `O_NOFOLLOW`, is the same for one component.
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        const SYS_OPENAT2: libc::c_long = 437;
        const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
        const RESOLVE_NO_SYMLINKS: u64 = 0x04;
        const RESOLVE_BENEATH: u64 = 0x08;
        let how = OpenHow {
            flags: (flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64,
            mode: 0,
            resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS,
        };
        // SAFETY: `c` is NUL-terminated and `how` is a live `open_how`, both outliving the call, whose size is passed.
        let fd = unsafe {
            libc::syscall(
                SYS_OPENAT2,
                dir,
                c.as_ptr(),
                &raw const how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if fd >= 0 {
            // SAFETY: a descriptor the call just returned, which nothing else owns.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) });
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOSYS) {
            return Err(error);
        }
    }
    // SAFETY: `c` is a NUL-terminated name that outlives the call.
    let fd = unsafe { libc::openat(dir, c.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    owned(fd)
}
