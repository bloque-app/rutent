//! The platform a run asserts before it starts, fail closed (re-score brief, section 4): Linux x86_64 on kernel
//! 6.7 or later, and a userfaultfd that gives asynchronous write-protect, which VOS's JIT needs
//! (`pvm/runtime/src/recompiler/write_tracking.rs`). Also the facts every run note records.

/// How the nodes run the PVM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// `VOS_PVM_BACKEND=recompiler`, the JIT, forced: without write-protect the node errors instead of falling
    /// back. Every node also runs with `VOS_PVM_PERF_MAP=1`, and each must name the program in its perf map.
    Jit,
    /// `VOS_PVM_BACKEND=interpreter`: `R-09`'s interpreter leg, whose perf map must be absent or empty; and every
    /// development run off Linux x86_64, which is never scored.
    Interpreter,
}

impl Backend {
    /// The value of `VOS_PVM_BACKEND`.
    pub fn env(self) -> &'static str {
        match self {
            Backend::Jit => "recompiler",
            Backend::Interpreter => "interpreter",
        }
    }
}

/// What a run note records of the machine it ran on. Each fact is read with no subprocess, by a syscall or a `/proc`
/// read (STM-APPARMOR): the release's AppArmor profile lets serve and the host check exec only the release's own
/// binaries. A fact that can't be read keeps why, never an empty value.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The system's and the machine's names, as `uname -sm` prints them (`Linux x86_64`).
    pub os: Result<String, String>,
    /// The kernel's release, as `uname -r` prints it.
    pub kernel: Result<String, String>,
    pub cpu: Result<String, String>,
    pub vcpus: usize,
    pub memory_mib: Result<u64, String>,
    /// The userfaultfd probe: `Ok` when write-protect is there, else why not.
    pub uffd: Result<(), String>,
}

/// A fact as a run note or a log line shows it: its value, or that it couldn't be read and why.
pub fn shown<T: std::fmt::Display>(fact: &Result<T, String>) -> String {
    match fact {
        Ok(value) => value.to_string(),
        Err(why) => format!("unreadable ({why})"),
    }
}

impl Facts {
    /// The facts of this machine.
    pub fn read() -> Facts {
        let named = uname();
        Facts {
            os: named
                .clone()
                .map(|(system, machine, _)| format!("{system} {machine}")),
            kernel: named.map(|(_, _, release)| release),
            cpu: cpu(),
            vcpus: std::thread::available_parallelism().map_or(1, |n| n.get()),
            memory_mib: memory_mib(),
            uffd: uffd_probe(),
        }
    }

    /// The kernel's version as (major, minor), if its release reads as one.
    pub fn kernel_version(&self) -> Option<(u32, u32)> {
        let mut parts = self.kernel.as_ref().ok()?.split(['.', '-']);
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        Some((major, minor))
    }

    /// Fails unless this machine can run the JIT: Linux x86_64, kernel 6.7 or later, and the userfaultfd probe.
    pub fn assert_jit(&self) -> Result<(), String> {
        let os = self.os.as_deref().map_err(|why| {
            format!("the JIT needs Linux x86_64, and the OS couldn't be read: {why}")
        })?;
        if os != "Linux x86_64" {
            return Err(format!("the JIT needs Linux x86_64, not {os}"));
        }
        match self.kernel_version() {
            Some(v) if v >= (6, 7) => {}
            _ => {
                return Err(format!(
                    "the JIT needs kernel 6.7 or later, not {}",
                    shown(&self.kernel)
                ));
            }
        }
        self.uffd
            .clone()
            .map_err(|e| format!("the userfaultfd probe failed: {e}"))
    }

    /// The facts as the rows of a run note's table.
    pub fn markdown(&self) -> String {
        format!(
            "| OS, architecture | {} |\n| Kernel | {} |\n| CPU | {} |\n| vCPUs | {} |\n| Memory | {} MiB |\n| userfaultfd write-protect probe | {} |\n",
            shown(&self.os),
            shown(&self.kernel),
            shown(&self.cpu),
            self.vcpus,
            shown(&self.memory_mib),
            match &self.uffd {
                Ok(()) => "succeeded".to_string(),
                Err(e) => format!("failed: {e}"),
            }
        )
    }
}

/// What `uname(2)` says of this machine: its system's name, its machine's and its kernel's release. A syscall, not
/// the `uname` program.
fn uname() -> Result<(String, String, String), String> {
    // SAFETY: `uname` fills the struct it is given, every field a NUL-terminated string, and says if it failed.
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut name) } != 0 {
        return Err(format!("uname(2): {}", std::io::Error::last_os_error()));
    }
    // SAFETY: each field is NUL-terminated within its array, as `uname` wrote it.
    let field = |f: &[libc::c_char]| {
        unsafe { std::ffi::CStr::from_ptr(f.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    Ok((
        field(&name.sysname),
        field(&name.machine),
        field(&name.release),
    ))
}

/// The CPU's model: `/proc/cpuinfo`'s `model name` on Linux.
#[cfg(target_os = "linux")]
fn cpu() -> Result<String, String> {
    let text =
        std::fs::read_to_string("/proc/cpuinfo").map_err(|e| format!("/proc/cpuinfo: {e}"))?;
    text.lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
        .ok_or_else(|| "/proc/cpuinfo names no model".to_string())
}

/// The machine's memory: `/proc/meminfo`'s `MemTotal` on Linux.
#[cfg(target_os = "linux")]
fn memory_mib() -> Result<u64, String> {
    let text =
        std::fs::read_to_string("/proc/meminfo").map_err(|e| format!("/proc/meminfo: {e}"))?;
    text.lines()
        .find(|l| l.starts_with("MemTotal:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|kib| kib.parse::<u64>().ok())
        .map(|kib| kib / 1024)
        .ok_or_else(|| "/proc/meminfo names no MemTotal".to_string())
}

/// The CPU's model, on macOS (development runs alone): `sysctlbyname("machdep.cpu.brand_string")`, not the program.
#[cfg(target_os = "macos")]
fn cpu() -> Result<String, String> {
    let bytes = sysctl(c"machdep.cpu.brand_string")?;
    let text = std::ffi::CStr::from_bytes_until_nul(&bytes)
        .map_err(|e| format!("machdep.cpu.brand_string: {e}"))?;
    Ok(text.to_string_lossy().trim().to_string())
}

/// The machine's memory, on macOS (development runs alone): `sysctlbyname("hw.memsize")`, not the program.
#[cfg(target_os = "macos")]
fn memory_mib() -> Result<u64, String> {
    let bytes = sysctl(c"hw.memsize")?;
    let bytes: [u8; 8] = bytes
        .try_into()
        .map_err(|_| "hw.memsize isn't eight bytes".to_string())?;
    Ok(u64::from_ne_bytes(bytes) >> 20)
}

/// The value of the sysctl `name`, by `sysctlbyname(3)`.
#[cfg(target_os = "macos")]
fn sysctl(name: &std::ffi::CStr) -> Result<Vec<u8>, String> {
    let error = || {
        format!(
            "sysctlbyname({}): {}",
            name.to_string_lossy(),
            std::io::Error::last_os_error()
        )
    };
    let mut size = 0usize;
    // SAFETY: the first call asks only the size; the second fills a buffer of that size, and says how much it wrote.
    unsafe {
        if libc::sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return Err(error());
        }
        let mut value = vec![0u8; size];
        if libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return Err(error());
        }
        value.truncate(size);
        Ok(value)
    }
}

/// Elsewhere there is nothing to read the CPU's model from.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cpu() -> Result<String, String> {
    Err(format!("no CPU model is read on {}", std::env::consts::OS))
}

/// Elsewhere there is nothing to read the machine's memory from.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory_mib() -> Result<u64, String> {
    Err(format!(
        "no memory size is read on {}",
        std::env::consts::OS
    ))
}

/// Opens a userfaultfd with `UFFD_USER_MODE_ONLY` and asks for the features VOS's write tracking asks for,
/// asynchronous write-protect included, then opens `/proc/self/pagemap`, as
/// `pvm/runtime/src/recompiler/write_tracking.rs` does.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub fn uffd_probe() -> Result<(), String> {
    const UFFD_USER_MODE_ONLY: libc::c_int = 1;
    const UFFD_API: u64 = 0xaa;
    const UFFD_FEATURE_WP_HUGETLBFS_SHMEM: u64 = 1 << 12;
    const UFFD_FEATURE_WP_ASYNC: u64 = 1 << 15;
    const UFFDIO_API: libc::Ioctl = 0xc018_aa3f_u32 as libc::Ioctl;
    #[repr(C)]
    struct UffdioApi {
        api: u64,
        features: u64,
        ioctls: u64,
    }
    let error = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
    // SAFETY: syscalls with checked results, on a struct laid out as the kernel's uapi; both descriptors are closed.
    unsafe {
        let uffd = libc::syscall(
            libc::SYS_userfaultfd,
            libc::O_CLOEXEC | libc::O_NONBLOCK | UFFD_USER_MODE_ONLY,
        ) as libc::c_int;
        if uffd < 0 {
            return Err(error("userfaultfd(UFFD_USER_MODE_ONLY)"));
        }
        let features = UFFD_FEATURE_WP_ASYNC | UFFD_FEATURE_WP_HUGETLBFS_SHMEM;
        let mut api = UffdioApi {
            api: UFFD_API,
            features,
            ioctls: 0,
        };
        let asked = libc::ioctl(uffd, UFFDIO_API, &mut api);
        let reason = error("UFFDIO_API with asynchronous write-protect");
        libc::close(uffd);
        if asked != 0 || api.features & features != features {
            return Err(reason);
        }
        let pagemap = libc::open(
            c"/proc/self/pagemap".as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC,
        );
        if pagemap < 0 {
            return Err(error("/proc/self/pagemap"));
        }
        libc::close(pagemap);
    }
    Ok(())
}

/// Off Linux x86_64 there is no userfaultfd, and no JIT.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub fn uffd_probe() -> Result<(), String> {
    Err("no userfaultfd off Linux x86_64".into())
}

/// Proves the nodes this process started ran the backend asked for, as the re-score's `backend_proof` did, from the
/// processes [`STARTED`](crate::cluster::STARTED) and [`PROBED`](crate::cluster::PROBED) hold (they are emptied by
/// the call). On the JIT every node's perf map must be non-empty and, for each node that answered a query of the
/// program on its own replica, name `program_elf`'s program; no node's log may say the map is off. On the
/// interpreter no perf map may have a line. `named_by` adds pids known to have run the program.
pub fn backend_proof(
    backend: Backend,
    program_elf: &std::path::Path,
    named_by: &[u32],
) -> Result<(), String> {
    let started = std::mem::take(&mut *crate::cluster::STARTED.lock().unwrap());
    let mut probed = std::mem::take(&mut *crate::cluster::PROBED.lock().unwrap());
    probed.extend_from_slice(named_by);
    let program = std::fs::read(program_elf)
        .map_err(|e| e.to_string())
        .and_then(|elf| perf_map_name(&elf))
        .map_err(|e| format!("the program's perf-map name could not be computed: {e}"))?;
    let mut problems = Vec::new();
    let (mut empty, mut naming) = (0, 0);
    for (pid, log) in &started {
        let (lines, named) = perf_map_lines(*pid, &program);
        if std::fs::read_to_string(log)
            .unwrap_or_default()
            .contains("the PVM's perf map is off")
        {
            problems.push(format!("node pid {pid}'s log says its perf map is off"));
        }
        match backend {
            Backend::Jit => {
                empty += usize::from(lines == 0);
                naming += usize::from(named > 0);
                if probed.contains(pid) && named == 0 {
                    problems.push(format!(
                        "node pid {pid} ran the program but its perf map does not name it"
                    ));
                }
            }
            Backend::Interpreter => {
                if lines > 0 {
                    problems.push(format!(
                        "node pid {pid} ran on the interpreter and its perf map has {lines} lines"
                    ));
                }
            }
        }
    }
    if backend == Backend::Jit {
        if empty > 0 {
            problems.push(format!(
                "{empty} of {} nodes have an empty perf map",
                started.len()
            ));
        }
        if naming == 0 {
            problems.push("no perf map names the program".into());
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// The name the PVM's perf map gives a program it compiles without registered functions
/// (`pvm/runtime/src/perf_map.rs`, `program_name`): `pvm:<first 8 bytes of BLAKE2b-256 of its code, hex>:<code
/// length>`, for the program the node derives from `elf`, as `vos_pvm_compiler::link_elf_spi` links it.
pub fn perf_map_name(elf: &[u8]) -> Result<String, String> {
    let blob =
        vos_pvm_compiler::link_elf_spi(elf).map_err(|e| format!("linking the program: {e:?}"))?;
    let program = vos_pvm::spi::parse_standard_program(&blob)
        .ok_or_else(|| "the linked program is not a standard program".to_string())?;
    let code = &program.code.code;
    let hash = vos_pvm::precompile::blake2b_256(code);
    let hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("pvm:{hex}:{}", code.len()))
}

/// What a node's perf map shows: its line count, and how many name the program.
pub fn perf_map_lines(pid: u32, program: &str) -> (usize, usize) {
    let path = format!("/tmp/perf-{pid}.map");
    let text = std::fs::read_to_string(std::path::Path::new(&path)).unwrap_or_default();
    let lines = text.lines().count();
    let naming = text.lines().filter(|l| l.contains(program)).count();
    (lines, naming)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(os: &str, kernel: &str, uffd: Result<(), String>) -> Facts {
        Facts {
            os: Ok(os.into()),
            kernel: Ok(kernel.into()),
            cpu: Ok("a CPU".into()),
            vcpus: 4,
            memory_mib: Ok(16_000),
            uffd,
        }
    }

    // A probe that fails keeps why (STM-APPARMOR): the assertion names the reason, and the run note shows it in its
    // cell, never an empty one.
    // verifies: DEC-6
    #[test]
    fn a_fact_that_cannot_be_read_says_why() {
        let mut facts = machine("Linux x86_64", "6.8.0", Ok(()));
        facts.os = Err("uname(2): Permission denied (os error 13)".into());
        facts.cpu = Err("/proc/cpuinfo: Permission denied (os error 13)".into());
        let refused = facts.assert_jit().expect_err("an OS that can't be read");
        assert!(refused.contains("uname(2): Permission denied"), "{refused}");
        let note = facts.markdown();
        assert!(
            note.contains("| OS, architecture | unreadable (uname(2): Permission denied"),
            "{note}"
        );
        assert!(note.contains("| CPU | unreadable (/proc/cpuinfo"), "{note}");
        assert!(!note.contains("|  |"), "{note}");

        let mut facts = machine("Linux x86_64", "6.8.0", Ok(()));
        facts.kernel = Err("uname(2): Permission denied (os error 13)".into());
        let refused = facts.assert_jit().expect_err("a kernel that can't be read");
        assert!(refused.contains("unreadable (uname(2)"), "{refused}");
    }

    // verifies: DEC-6
    #[test]
    fn linux_x86_64_on_kernel_6_7_or_later_with_write_protect_passes_the_assertion() {
        assert_eq!(
            machine("Linux x86_64", "6.7.0-1-azure", Ok(())).assert_jit(),
            Ok(())
        );
        assert_eq!(
            machine("Linux x86_64", "7.0.0-1019-azure", Ok(())).assert_jit(),
            Ok(())
        );
    }

    // verifies: DEC-6
    #[test]
    fn a_kernel_before_6_7_fails_the_assertion() {
        let refused = machine("Linux x86_64", "6.6.30-generic", Ok(())).assert_jit();
        assert!(refused.is_err_and(|e| e.contains("6.7")));
    }

    // verifies: DEC-6
    #[test]
    fn a_machine_off_linux_x86_64_fails_the_assertion() {
        assert!(
            machine("Darwin arm64", "25.6.0", Ok(()))
                .assert_jit()
                .is_err()
        );
        assert!(
            machine("Linux aarch64", "6.8.0", Ok(()))
                .assert_jit()
                .is_err()
        );
    }

    // verifies: DEC-6
    #[test]
    fn a_failed_userfaultfd_probe_fails_the_assertion() {
        let refused = machine("Linux x86_64", "6.8.0", Err("EPERM".into())).assert_jit();
        assert!(refused.is_err_and(|e| e.contains("userfaultfd")));
    }

    // verifies: DEC-6
    #[test]
    fn a_kernel_release_that_does_not_read_as_a_version_fails_the_assertion() {
        assert!(
            machine("Linux x86_64", "unknown", Ok(()))
                .assert_jit()
                .is_err()
        );
    }
}
