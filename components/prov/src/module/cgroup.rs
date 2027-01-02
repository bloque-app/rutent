//! The cgroup each provider's process runs in (`T-030-10` (1); `EXP-2`'s `G-05`; `NFR-3`, `REQ-MDL-11`), beside the
//! address-space bound its launcher sets ([`super::sandbox::PROVIDER_ADDRESS_SPACE`]): its memory, its CPU over time
//! and its processes, each the operator's setting ([`Bounds`]), so a provider at its bound is slowed or stopped alone.
//!
//! - **The subtree.** The host is handed a cgroup v2 subtree delegated to it ([`Cgroups::open`]): it moves itself into
//!   a leaf of its own, `host`, and turns the memory, cpu and pids controllers on for the root's children (a cgroup
//!   that holds processes of its own can't, by cgroup v2's rule that only leaves hold processes).
//! - **One cgroup per process.** Each provider's process gets a child of its own ([`Cgroups::child`]): `memory.max`,
//!   `cpu.max` (a quota in each period), `pids.max`, no swap (`memory.swap.max`), and `memory.oom.group`, so a
//!   process over its memory is killed whole, its jail's launcher with it, and the platform sees it end as any crash.
//!   The child moves itself in before its program runs ([`join`], between `fork` and `exec`), so it never runs outside
//!   it; the cgroup is removed once the process has ended.
//! - **Where none is delegated** (macOS, or a development run on Linux), the platform runs without one, as before; the
//!   core host refuses to start on Linux without one unless its settings say so (`T-030-10`, the milestone reviewer's
//!   ruling of 2026-12-04).

use std::ffi::CString;
use std::io;
use std::path::{Path, PathBuf};

/// The bounds each provider's process's cgroup holds it to: the operator's settings, with [`Bounds::DEFAULT`] the
/// defaults `T-033-01`'s runbook names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// Its memory, in bytes (`memory.max`): past it, the kernel kills the process.
    pub memory_bytes: u64,
    /// Its CPU in each period, in microseconds (`cpu.max`'s quota): past it, the process waits for the next period.
    pub cpu_quota_us: u64,
    /// The period its CPU quota is counted over, in microseconds.
    pub cpu_period_us: u64,
    /// The most processes and threads it may hold (`pids.max`).
    pub pids: u64,
}

impl Bounds {
    /// The defaults: 1 GiB, half a CPU over time (50 ms in each 100 ms), and 64 tasks.
    pub const DEFAULT: Self = Self {
        memory_bytes: 1 << 30,
        cpu_quota_us: 50_000,
        cpu_period_us: 100_000,
        pids: 64,
    };
}

/// A cgroup v2 subtree delegated to the host, the providers' processes' cgroups made under it.
#[derive(Debug)]
pub struct Cgroups {
    root: PathBuf,
    bounds: Bounds,
}

/// One process's cgroup: removed when dropped, once its process has ended.
#[derive(Debug)]
pub struct Child {
    dir: PathBuf,
    procs: CString,
}

impl Cgroups {
    /// Opens the subtree `root`, delegated to this process: it moves itself into `root/host`, a leaf of its own, and
    /// turns the memory, cpu and pids controllers on for the root's children.
    ///
    /// # Errors
    ///
    /// Where the subtree can't be written: not a delegated cgroup v2 directory this process may write.
    pub fn open(root: &Path, bounds: Bounds) -> io::Result<Cgroups> {
        let host = root.join("host");
        create_dir(&host)?;
        std::fs::write(host.join("cgroup.procs"), b"0")?;
        std::fs::write(root.join("cgroup.subtree_control"), b"+memory +cpu +pids")?;
        Ok(Cgroups {
            root: root.to_path_buf(),
            bounds,
        })
    }

    /// The bounds each child holds.
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// Makes the cgroup of one process, `name`, holding [`Cgroups::bounds`]: a process joins it with [`join`].
    ///
    /// # Errors
    ///
    /// Where it can't be made or written: the process is then not started.
    pub fn child(&self, name: &str) -> io::Result<Child> {
        let dir = self.root.join(name);
        create_dir(&dir)?;
        let b = self.bounds;
        for (file, value) in [
            ("memory.max", b.memory_bytes.to_string()),
            ("memory.oom.group", "1".to_owned()),
            ("cpu.max", format!("{} {}", b.cpu_quota_us, b.cpu_period_us)),
            ("pids.max", b.pids.to_string()),
        ] {
            std::fs::write(dir.join(file), value)?;
        }
        // No swap, where the kernel accounts it: a process at its bound is stopped, not paged out.
        match std::fs::write(dir.join("memory.swap.max"), "0") {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let procs = CString::new(dir.join("cgroup.procs").as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a cgroup path with a NUL"))?;
        Ok(Child { dir, procs })
    }
}

impl Child {
    /// Its `cgroup.procs`, as [`join`] writes it.
    pub fn procs(&self) -> &CString {
        &self.procs
    }

    /// Its directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // A cgroup is removed once it holds no process: its process has ended by now.
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Makes `dir` where it is missing.
fn create_dir(dir: &Path) -> io::Result<()> {
    match std::fs::create_dir(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// Moves the calling process into the cgroup whose `cgroup.procs` is `procs`: in a forked child before `exec`, so it
/// calls only `open`, `write` and `close`, which are async-signal-safe.
///
/// # Errors
///
/// Where the cgroup can't be joined: the child then never runs its program.
#[cfg(unix)]
pub fn join(procs: &CString) -> io::Result<()> {
    // SAFETY: `procs` is a NUL-terminated path made before the fork; the calls are async-signal-safe and read only it
    // and a one-byte buffer for the call's duration.
    unsafe {
        let fd = libc::open(procs.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let wrote = libc::write(fd, b"0".as_ptr().cast(), 1);
        let error = io::Error::last_os_error();
        libc::close(fd);
        if wrote != 1 {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The subtree as the host writes it, into a stand-in directory: the host's leaf joined, the controllers turned
    /// on, and each child holding its bounds and no swap. A child's removal isn't checked here: only cgroupfs removes
    /// a directory that still lists files.
    // verifies: REQ-MDL-11
    #[test]
    fn subtree_and_child_are_written_with_the_bounds() {
        let root = std::env::temp_dir().join(format!("rutent-cgroup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cgroups = Cgroups::open(&root, Bounds::DEFAULT).unwrap();
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        assert_eq!(read(&root.join("host/cgroup.procs")), "0");
        assert_eq!(
            read(&root.join("cgroup.subtree_control")),
            "+memory +cpu +pids"
        );
        let child = cgroups.child("provider-1").unwrap();
        assert_eq!(
            read(&child.dir().join("memory.max")),
            (1u64 << 30).to_string()
        );
        assert_eq!(read(&child.dir().join("memory.oom.group")), "1");
        assert_eq!(read(&child.dir().join("cpu.max")), "50000 100000");
        assert_eq!(read(&child.dir().join("pids.max")), "64");
        assert_eq!(read(&child.dir().join("memory.swap.max")), "0");
        assert!(
            child
                .procs()
                .to_bytes()
                .ends_with(b"provider-1/cgroup.procs")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
