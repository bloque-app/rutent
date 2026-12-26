//! The platform facts are read with no subprocess (STM-APPARMOR, 2026-12-09). The release's AppArmor profile
//! `rutent-core-host` (`deployment/apparmor/rutent`) lets the core host's children exec only the release's own
//! binaries, so `rutent-stm-vos-serve` and the host check, which inherit it, may run no `uname` and no `sysctl`. On TEST
//! the kernel denied serve's `/usr/bin/uname` (12 `apparmor="DENIED"` lines), its OS came back empty, and serve
//! panicked at the JIT's assertion. Here no program can be found at all (`PATH` names nowhere), as no program may be
//! run there, and the facts still read.
//!
//! One test alone in this binary: it sets `PATH` for the whole process before anything else runs.

use rutent_stm_vos::platform::Facts;

// verifies: DEC-6
#[test]
fn the_platform_facts_read_with_no_program_to_run() {
    // SAFETY: the binary's one test, before any other thread of its own reads the environment.
    unsafe { std::env::set_var("PATH", "/nonexistent-rutent-stm-apparmor") };
    let facts = Facts::read();
    let (os, kernel) = (format!("{:?}", facts.os), format!("{:?}", facts.kernel));
    if cfg!(target_os = "linux") {
        let expected = format!("\"Linux {}\"", std::env::consts::ARCH);
        assert!(os.contains(&expected), "the OS read {os}, not {expected}");
        assert!(facts.kernel_version().is_some(), "the kernel read {kernel}");
    } else if cfg!(target_os = "macos") {
        assert!(os.contains("\"Darwin "), "the OS read {os}");
        assert!(
            kernel.chars().any(|c| c.is_ascii_digit()),
            "the kernel read {kernel}"
        );
    }
    let (cpu, memory) = (
        format!("{:?}", facts.cpu),
        format!("{:?}", facts.memory_mib),
    );
    assert!(
        cpu != "\"\"" && !cpu.contains("Err(\"\")"),
        "the CPU read {cpu}"
    );
    assert!(
        memory != "0" && !memory.starts_with("Ok(0)"),
        "the memory read {memory}"
    );
}
