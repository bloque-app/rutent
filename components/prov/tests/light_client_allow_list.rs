//! The light-client reader's system-call allow-list (`T-031-02` part 5): a provider's, and what a light client needs
//! beyond it. The reactor of its executor (`async-io` 2.6.0 over `polling` 3.11.0's epoll backend) needs four more,
//! and only those four; every other profile is as it was.
//!
//! The lists are Linux x86_64's (`seccomp_allowed` is empty elsewhere), so off it the tests are ignored.

use rutent_prov::module::sandbox::{Role, seccomp_allowed};

/// What every role may call.
const BASE: [&str; 28] = [
    "read",
    "write",
    "readv",
    "writev",
    "close",
    "fstat",
    "newfstatat",
    "statx",
    "lseek",
    "fcntl",
    "mmap",
    "mprotect",
    "munmap",
    "mremap",
    "madvise",
    "brk",
    "rt_sigaction",
    "rt_sigprocmask",
    "rt_sigreturn",
    "sigaltstack",
    "futex",
    "sched_yield",
    "getrandom",
    "clock_gettime",
    "getpid",
    "gettid",
    "exit",
    "exit_group",
];

/// What a light client had before its reactor: threads, timed sleeps, its state directory's files.
const LIGHT_CLIENT_BEFORE: [&str; 15] = [
    "set_robust_list",
    "rseq",
    "sched_getaffinity",
    "nanosleep",
    "clock_nanosleep",
    "openat",
    "getdents64",
    "ftruncate",
    "fsync",
    "fdatasync",
    "rename",
    "renameat",
    "renameat2",
    "unlink",
    "unlinkat",
];

/// What its reactor needs: `polling` 3.11.0 `src/epoll.rs:45` (`epoll_create1`), `rustix` 1.1.6
/// `backend/linux_raw/event/syscalls.rs` 238-276 (`epoll_ctl`), 286-315 (`epoll_pwait`), and `epoll.rs:444` (`eventfd2`).
const REACTOR: [&str; 4] = ["epoll_create1", "epoll_ctl", "epoll_pwait", "eventfd2"];

fn sorted(mut calls: Vec<&'static str>) -> Vec<&'static str> {
    calls.sort_unstable();
    calls
}

fn expected(parts: &[&[&'static str]]) -> Vec<&'static str> {
    sorted(parts.iter().flat_map(|p| p.iter().copied()).collect())
}

// verifies: DEC-28
#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    ignore = "the allow-lists are Linux x86_64's"
)]
fn the_light_client_gets_its_reactors_four_calls_and_no_more() {
    let got = sorted(seccomp_allowed(Role::LightClient));
    assert!(
        !got.is_empty(),
        "an empty list off Linux x86_64 must not pass"
    );
    assert_eq!(
        got,
        expected(&[&BASE, &LIGHT_CLIENT_BEFORE, &REACTOR]),
        "exactly the calls it had, and the reactor's four"
    );
}

// verifies: DEC-28
#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    ignore = "the allow-lists are Linux x86_64's"
)]
fn the_provider_and_the_compiler_lists_are_as_they_were() {
    assert_eq!(
        sorted(seccomp_allowed(Role::Provider)),
        expected(&[&BASE, &["memfd_create", "ftruncate"]]),
        "the provider's list moved"
    );
    assert_eq!(
        sorted(seccomp_allowed(Role::Compiler)),
        expected(&[&BASE]),
        "the compiler's list moved"
    );
}

// verifies: DEC-28
#[test]
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    ignore = "the allow-lists are Linux x86_64's"
)]
fn no_light_client_call_opens_a_path_a_socket_a_process_or_a_ring() {
    let got = seccomp_allowed(Role::LightClient);
    assert!(!got.is_empty(), "an empty list must not pass");
    for refused in [
        "io_uring_setup",
        "io_uring_enter",
        "io_uring_register",
        "socket",
        "socketpair",
        "connect",
        "bind",
        "listen",
        "accept",
        "accept4",
        "open",
        "creat",
        "execve",
        "execveat",
        "fork",
        "vfork",
        "clone3",
        "timerfd_create",
        "timerfd_settime",
        "pipe",
        "pipe2",
        "epoll_create",
        "epoll_wait",
        "epoll_pwait2",
        "eventfd",
        "ptrace",
    ] {
        assert!(
            !got.contains(&refused),
            "{refused} is on the light client's allow-list"
        );
    }
}
