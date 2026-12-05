//! Each provider's process in a cgroup of its own (`T-030-10` (1), `NFR-3`, `REQ-MDL-11`): one past its memory bound
//! is stopped by the kernel within its own cgroup and the others answer on; one at its CPU bound is slowed alone.
//!
//! They need a cgroup v2 directory delegated to the test's user (`RUTENT_TEST_CGROUP`), holding the memory, cpu and
//! pids controllers, whose own ancestor the test process may move itself under: CI's `ci.yml` makes one and runs this
//! file in it. Without one each test says so and passes, except where `RUTENT_TEST_CGROUP_REQUIRED` is set, as CI
//! sets it, where it fails. Each opens a subtree of its own under the root, which moves the test process into it, so
//! they run one at a time.

#[path = "module_support/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use common::{Probe, answers_as, binding, install, spec};
use rutent_conformance::boundary::{Handled, ModuleBinding};
use rutent_prov::module::cgroup::{Bounds, Cgroups};
use rutent_prov::module::platform::SteppedClock;

/// One test at a time: each moves the test process into its own subtree.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Only the Rust stand-in has the `touch` step.
const LANGUAGE: &str = "rs";

/// A fresh subtree for `test` under the delegated root, or `None` where there is no root and none is required.
fn subtree(test: &str) -> Option<PathBuf> {
    let Some(root) = std::env::var_os("RUTENT_TEST_CGROUP") else {
        assert!(
            std::env::var_os("RUTENT_TEST_CGROUP_REQUIRED").is_none(),
            "RUTENT_TEST_CGROUP_REQUIRED is set, and RUTENT_TEST_CGROUP names no delegated cgroup"
        );
        eprintln!("{test}: no delegated cgroup (RUTENT_TEST_CGROUP), so not run");
        return None;
    };
    let dir = PathBuf::from(root).join(format!("{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    Some(dir)
}

/// The cgroup `pid` is in, by `/proc/PID/cgroup`'s cgroup v2 line, on the usual mount.
fn cgroup_of(pid: u32) -> PathBuf {
    let text =
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).expect("the process's cgroup");
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .expect("a cgroup v2 line");
    Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'))
}

/// The process the platform started for `provider`.
fn pid_of(platform: &common::WasmBinding, provider: &str) -> u32 {
    platform
        .processes()
        .into_iter()
        .find_map(|(p, pid)| (p == provider).then_some(pid))
        .unwrap_or_else(|| panic!("{provider} has no process"))
}

/// The value of `key` in the flat-keyed file `file` (`memory.events`, `cpu.stat`).
fn stat(file: &Path, key: &str) -> u64 {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(' ')?.trim().parse().ok())
        .unwrap_or_else(|| panic!("{} holds no {key}: {text}", file.display()))
}

/// A provider that writes memory past its cgroup's bound is killed by the kernel within its own cgroup, and only it:
/// its operation gets no answer, and another provider answers before and after. Its cgroup's bound is lowered to just
/// above what it holds once started, so the test doesn't depend on how much a started provider holds.
// verifies: NFR-3, REQ-MDL-11
#[test]
fn provider_past_its_cgroup_memory_bound_is_stopped_and_the_others_run_on() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(root) = subtree("memory") else {
        return;
    };
    let mut binding = binding("reserve");
    binding
        .set_cgroups(Cgroups::open(&root, Bounds::DEFAULT).expect("the delegated subtree opens"));
    let (steady, toucher) = ("steady-cgroup", "toucher-cgroup");
    install(
        &mut binding,
        &spec(steady, "1.0.0", Vec::new(), true),
        LANGUAGE,
        "reserve",
        &[],
    );
    // 192 pages, 12 MiB: within the part's own memory bound, past the cgroup's headroom.
    install(
        &mut binding,
        &spec(toucher, "1.0.0", Vec::new(), true),
        LANGUAGE,
        "reserve",
        &[Probe::Touch(192)],
    );
    assert!(
        answers_as(&mut binding, steady, "1.0.0", 1),
        "the steady provider answers"
    );

    let (steady_cgroup, toucher_cgroup) = (
        cgroup_of(pid_of(&binding, steady)),
        cgroup_of(pid_of(&binding, toucher)),
    );
    for cgroup in [&steady_cgroup, &toucher_cgroup] {
        assert_eq!(
            cgroup.parent(),
            Some(root.as_path()),
            "{} isn't under the subtree",
            cgroup.display()
        );
    }
    assert_ne!(steady_cgroup, toucher_cgroup, "the two share a cgroup");
    let held: u64 = std::fs::read_to_string(toucher_cgroup.join("memory.current"))
        .expect("its memory.current")
        .trim()
        .parse()
        .expect("a count of bytes");
    let bound = held + (4 << 20);
    std::fs::write(toucher_cgroup.join("memory.max"), bound.to_string())
        .expect("the bound lowered");
    let kills_before = stat(&root.join("memory.events"), "oom_kill");

    let handled = binding.handle(toucher, &common::withdrawal(toucher, 2));
    assert!(
        !matches!(handled, Handled::Answered(_)),
        "a provider past its cgroup's memory bound answered: {handled:?}"
    );
    let kills = stat(&root.join("memory.events"), "oom_kill");
    assert!(
        kills > kills_before,
        "the kernel killed nothing in the subtree ({kills} kills)"
    );
    assert!(
        answers_as(&mut binding, steady, "1.0.0", 3),
        "the steady provider stopped answering"
    );
    assert_eq!(
        cgroup_of(pid_of(&binding, steady)),
        steady_cgroup,
        "the steady provider was restarted"
    );
    eprintln!(
        "T-030-10: {toucher} held {held} bytes, bounded at {bound}; killed ({kills} kills in the subtree)"
    );
}

/// A provider that spins at its cgroup's CPU bound is throttled within its own cgroup, and only it: the kernel counts
/// its periods throttled, its use over the time it ran stays near its quota, and another provider's operation after
/// it is throttled in none of its periods.
// verifies: NFR-3
#[test]
fn provider_at_its_cpu_bound_over_time_is_slowed_alone() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(root) = subtree("cpu") else {
        return;
    };
    // A tight quota, 5 ms in each 100 ms: the spinner's fuel runs out after some milliseconds of CPU (13 ms on CI's
    // runner, under the default's 50 ms), so the default's quota would never throttle a spinner that fast.
    let bounds = Bounds {
        cpu_quota_us: 5_000,
        ..Bounds::DEFAULT
    };
    let mut binding = binding("reserve");
    binding.set_cgroups(Cgroups::open(&root, bounds).expect("the delegated subtree opens"));
    let (steady, spinner) = ("steady-cgroup", "spinner-cgroup");
    install(
        &mut binding,
        &spec(steady, "1.0.0", Vec::new(), true),
        LANGUAGE,
        "reserve",
        &[],
    );
    install(
        &mut binding,
        &spec(spinner, "1.0.0", Vec::new(), true),
        LANGUAGE,
        "reserve",
        &[Probe::Spin],
    );
    assert!(
        answers_as(&mut binding, steady, "1.0.0", 1),
        "the steady provider answers"
    );
    let spinner_cgroup = cgroup_of(pid_of(&binding, spinner));
    let steady_cgroup = cgroup_of(pid_of(&binding, steady));
    let used_before = stat(&spinner_cgroup.join("cpu.stat"), "usage_usec");
    // The operation's clock stands still (`T-013-08`), so only its fuel stops the spinner, however long the throttling
    // makes it take, and its process (and cgroup) live on.
    binding.set_operation_clock(Arc::new(SteppedClock::new()));

    let started = Instant::now();
    let handled = binding.handle(spinner, &common::withdrawal(spinner, 2));
    let took = started.elapsed();
    assert!(
        !matches!(handled, Handled::Answered(_)),
        "a spinning provider answered"
    );
    // Its process lives on after its fuel ran out (`B-03`), so its cgroup is still there to read.
    let cpu = spinner_cgroup.join("cpu.stat");
    let (throttled, used) = (
        stat(&cpu, "nr_throttled"),
        stat(&cpu, "usage_usec") - used_before,
    );
    assert!(
        throttled > 0,
        "the spinner was never throttled, over {took:?}"
    );
    let share = used as f64 / took.as_micros().max(1) as f64;
    let quota = bounds.cpu_quota_us as f64 / bounds.cpu_period_us as f64;
    assert!(
        share <= quota + 0.1,
        "the spinner used {share:.2} of a CPU over {took:?}, past its quota of {quota:.2}"
    );

    let steady_throttled = stat(&steady_cgroup.join("cpu.stat"), "nr_throttled");
    assert!(
        answers_as(&mut binding, steady, "1.0.0", 3),
        "the steady provider stopped answering"
    );
    assert_eq!(
        stat(&steady_cgroup.join("cpu.stat"), "nr_throttled"),
        steady_throttled,
        "the steady provider was throttled too"
    );
    eprintln!(
        "T-030-10: {spinner} throttled in {throttled} periods, {share:.2} of a CPU over {took:?}"
    );
}
