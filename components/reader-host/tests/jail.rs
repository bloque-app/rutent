//! A reader's process has no network route but the reader host (`T-015-04` part 4, `REQ-MDL-7`), and its address space
//! is bounded by the host, whatever the reader does itself (`T-015-05`, `REQ-MDL-11`). The jail is Linux's, so off
//! Linux the tests are ignored with their reason; `.github/workflows/jail-probes.yml` runs them on Linux beside the
//! provider jail's probes, and fails if either is skipped. Each prints the run id of the CI run it ran in.

mod common;

// verifies: REQ-MDL-11
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the reader's jail is Linux's: the jail-probe job runs this"
)]
fn reader_that_skips_its_own_memory_limit_is_refused_by_the_hosts_check() {
    #[cfg(target_os = "linux")]
    linux::memory_bounded_by_the_host();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: REQ-MDL-7
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the reader's jail is Linux's: the jail-probe job runs this"
)]
fn reader_process_has_no_network_route_but_the_reader_host() {
    #[cfg(target_os = "linux")]
    linux::no_route_but_the_host();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: DEC-28
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the reader's jail is Linux's: the jail-probe job runs this"
)]
fn kreivo_reader_binary_is_held_to_its_light_client_jail_and_reads_only_after_it() {
    #[cfg(target_os = "linux")]
    linux::real_kreivo_reader_is_confined();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: DEC-28
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the reader's jail is Linux's: the jail-probe job runs this"
)]
fn kreivo_reader_binary_gets_past_the_hosts_start_frame_under_its_light_client_jail() {
    #[cfg(target_os = "linux")]
    linux::real_kreivo_reader_survives_its_start_frame();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// The host's own confinement check, under the host's AppArmor profile (`deployment/apparmor/rutent`). It needs that
// profile, so it is ignored in a plain run: the job `under-profile` of `.github/workflows/jail-probes.yml` runs it
// with `--ignored` under `aa-exec -p rutent-reader-host`.
// verifies: REQ-MDL-11
#[test]
#[ignore = "needs the reader host's AppArmor profile: the under-profile job runs it, with --ignored"]
fn reader_host_check_passes_under_its_profile() {
    #[cfg(target_os = "linux")]
    linux::check_passes_under_the_hosts_profile();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::ErrorKind;
    use std::net::{TcpListener, TcpStream};
    use std::process::Child;
    use std::time::{Duration, Instant};

    use super::common::*;
    use rutent_contracts::reader::{Answered, Standing};
    use rutent_prov::confine::{Limits, PROVIDER_ADDRESS_SPACE, isolated};
    use rutent_reader_host::jail::{check_confined, command, workdir};

    /// The one child of `launched`, `unshare`: the reader's process.
    fn reader_of(launched: u32) -> Option<u32> {
        let wanted = format!("PPid:\t{launched}");
        let children: Vec<u32> = std::fs::read_dir("/proc")
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
                let status = std::fs::read_to_string(entry.path().join("status")).ok()?;
                status.lines().any(|l| l == wanted).then_some(pid)
            })
            .collect();
        match children.as_slice() {
            [reader] => Some(*reader),
            _ => None,
        }
    }

    /// The host's check of the reader `child` launched, once the reader's process is there.
    fn verdict(child: &Child) -> Option<&'static str> {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let verdict = check_confined(child.id());
            if verdict != Some("reader_process_not_found") || Instant::now() >= until {
                return verdict;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The reader's address space limit, soft and hard, as the kernel reports it.
    fn address_space(child: &Child) -> Option<String> {
        let reader = reader_of(child.id())?;
        let limits = std::fs::read_to_string(format!("/proc/{reader}/limits")).ok()?;
        limits
            .lines()
            .find_map(|l| l.strip_prefix("Max address space"))
            .map(|rest| {
                rest.split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
    }

    /// The `oom_score_adj` of the reader `child` launched, and of this process, the host's stand-in.
    fn oom_scores(child: &Child) -> (Option<String>, Option<String>) {
        let read = |pid: &str| {
            std::fs::read_to_string(format!("/proc/{pid}/oom_score_adj"))
                .ok()
                .map(|s| s.trim().to_owned())
        };
        (
            reader_of(child.id()).and_then(|reader| read(&reader.to_string())),
            read("self"),
        )
    }

    fn stop(mut child: Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    pub fn memory_bounded_by_the_host() {
        let run = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned());
        // A reader that skips its own limit, and with it the rest of the jail's in-process half.
        let reader = rpc_reader("loose", &["unconfined"]);
        let args: Vec<&str> = reader.args.iter().map(String::as_str).collect();
        let bound = format!("{PROVIDER_ADDRESS_SPACE} {PROVIDER_ADDRESS_SPACE}");
        // Every expectation is read before any fails, so a run shows each that doesn't hold.
        let mut failed = Vec::new();

        // Started without the host's own bound (the provider's launcher alone), its address space is unbounded, and
        // the host's check refuses it for that, first.
        let dir = workdir(&std::env::temp_dir(), "loose", 1).expect("a working directory");
        let bare = isolated(&reader.program, &args, &dir, Limits::PROVIDER)
            .expect("the launcher")
            .spawn()
            .expect("started");
        let (refused, unbounded) = (verdict(&bare), address_space(&bare));
        eprintln!(
            "jail-probe run {run}: reader-host: unbounded reader: {refused:?}, {unbounded:?}"
        );
        if refused != Some("reader_memory_unbounded") {
            failed.push(format!(
                "a reader with no address-space bound is refused for it: {refused:?}"
            ));
        }
        if unbounded.as_deref() == Some(bound.as_str()) {
            failed.push(format!(
                "the provider's launcher alone set no bound: {unbounded:?}"
            ));
        }
        stop(bare);

        // Started by the host's launcher, it is bounded at a provider's process's bound, soft and hard, though it set
        // nothing itself: the check holds the bound, and refuses it only for the rest of its jail.
        // The host undumpable, as the release binary makes itself at start (`harden_host`): its launcher's child
        // inherits that until `exec`, which once refused the launcher's own step and kept every reader from starting on
        // the deployment (`T-030-07` (3)), while this probe, its host a dumpable test process, passed.
        rutent_reader_host::jail::harden_host().expect("the host made undumpable");
        let dir_hosted = workdir(&std::env::temp_dir(), "loose", 2).expect("a working directory");
        let hosted = command(&reader, &dir_hosted)
            .expect("the host's launcher")
            .spawn()
            .expect("started");
        let (refused, bounded) = (verdict(&hosted), address_space(&hosted));
        eprintln!("jail-probe run {run}: reader-host: hosted reader: {refused:?}, {bounded:?}");
        // The kernel stops a reader before the host (`T-030-07` (3)): the host's launcher sets the reader's
        // `oom_score_adj` to the highest, and the host keeps its own.
        let (reader_oom, host_oom) = oom_scores(&hosted);
        eprintln!(
            "jail-probe run {run}: reader-host: oom_score_adj: reader {reader_oom:?}, host {host_oom:?}"
        );
        if reader_oom.as_deref() != Some("1000") {
            failed.push(format!(
                "the host's launcher sets the reader's oom_score_adj to 1000: {reader_oom:?}"
            ));
        }
        if host_oom.as_deref() == Some("1000") {
            failed.push("the host is not killed first".to_owned());
        }
        if bounded.as_deref() != Some(bound.as_str()) {
            failed.push(format!(
                "the host bounds the reader's address space at {bound}: {bounded:?}"
            ));
        }
        if refused != Some("reader_not_confined") {
            failed.push(format!(
                "the host's bound holds, and the reader is refused for the rest of its jail: {refused:?}"
            ));
        }
        stop(hosted);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_hosted);

        assert!(failed.is_empty(), "{failed:#?}");
        eprintln!(
            "jail-probe run {run}: reader-host: reader_that_skips_its_own_memory_limit_is_refused_by_the_hosts_check: held"
        );
    }

    /// What the kernel says of the reader `launched` started, for a probe that fails: each thread's seccomp and
    /// no-new-privileges state, what it waits on, its children and its mounts.
    fn describe(launched: u32) -> String {
        let Some(reader) = reader_of(launched) else {
            return format!("no single reader process under {launched}");
        };
        let read = |name: &str| {
            std::fs::read_to_string(format!("/proc/{reader}/{name}"))
                .unwrap_or_else(|e| format!("<{e}>"))
        };
        let mut out = format!(
            "reader pid {reader}\ncomm: {}wchan: {}\ncmdline: {:?}\nmountinfo:\n{}",
            read("comm"),
            read("wchan"),
            read("cmdline"),
            read("mountinfo")
        );
        if let Ok(tasks) = std::fs::read_dir(format!("/proc/{reader}/task")) {
            for task in tasks.flatten() {
                let status =
                    std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
                let keep: Vec<&str> = status
                    .lines()
                    .filter(|l| {
                        ["Name:", "Seccomp", "NoNewPrivs", "CapEff", "CapBnd"]
                            .iter()
                            .any(|k| l.starts_with(k))
                    })
                    .collect();
                out.push_str(&format!("thread {:?}: {keep:?}\n", task.file_name()));
            }
        }
        out
    }

    /// The real Kreivo reader binary (`readers/kreivo`, `RUTENT_KREIVO_READER` names it), started by the host's own
    /// launcher as a light client: the reader's first act is `confine_light_client`, so it must end up held to the
    /// light-client jail (the host's check, `check_confined_as(.., true)`) and still be alive, waiting on its input
    /// for the host's `Start` frame. A reader that skipped the call, or failed it (it exits 5), would not be.
    pub fn real_kreivo_reader_is_confined() {
        let run = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned());
        // The real binary is a workspace of its own, built where this probe is meant to run
        // (`.github/workflows/jail-probes.yml` builds it and checks the variable before it runs this test, and greps
        // for this test's `ok`). Anywhere else the probe says so and does nothing.
        let Some(program) = std::env::var_os("RUTENT_KREIVO_READER") else {
            eprintln!(
                "jail-probe run {run}: reader-host: real kreivo reader: skipped, RUTENT_KREIVO_READER is not set"
            );
            return;
        };
        let mut reader = light_reader(
            "kreivo",
            &["peer-a.kreivo.example:p2p:30333"],
            kreivo_rule(2),
            &[],
        );
        reader.program = program.into();
        reader.args = Vec::new();
        rutent_reader_host::jail::harden_host().expect("the host made undumpable");
        let dir = workdir(&std::env::temp_dir(), "kreivo-real", 1).expect("a working directory");
        let mut child = command(&reader, &dir)
            .expect("the host's launcher")
            .spawn()
            .expect("started");
        // Held once the reader has applied its half: until then the host's check says it is not confined.
        let until = Instant::now() + Duration::from_secs(60);
        let held = loop {
            let verdict = rutent_reader_host::jail::check_confined_as(child.id(), true);
            if verdict.is_none() || Instant::now() >= until {
                break verdict;
            }
            if let Ok(Some(status)) = child.try_wait() {
                panic!("the reader exited before it was held to its jail: {status:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        eprintln!("jail-probe run {run}: reader-host: real kreivo reader: {held:?}");
        let diagnosis = if held.is_some() {
            describe(child.id())
        } else {
            String::new()
        };
        eprintln!("{diagnosis}");
        // And it is still there, reading its input: it did not exit 5 ('not confined') after the check.
        std::thread::sleep(Duration::from_secs(1));
        let alive = child.try_wait().expect("its status").is_none();
        stop(child);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            held, None,
            "the host holds the real Kreivo reader to its jail: {diagnosis}"
        );
        assert!(alive, "and it is still reading its input after it was held");
        eprintln!(
            "jail-probe run {run}: reader-host: kreivo_reader_binary_is_held_to_its_light_client_jail_and_reads_only_after_it: held"
        );
    }

    /// The real Kreivo reader binary under the host's launcher, handed the host's `Start` frame the way the worker sends it:
    /// it must go on running and say nothing of a panic. On the TEST host it panicked right after the frame, in every
    /// thread ("cannot initialize I/O event notification: PermissionDenied", `async-io` `src/reactor.rs:99`): its light
    /// client's executor needs an `epoll` reactor, which the light-client jail's system-call allow-list refused
    /// (`EPERM`), so it crash-looped and the host, which discarded its standard error, could not say why.
    pub fn real_kreivo_reader_survives_its_start_frame() {
        use std::io::Write;
        use std::os::unix::process::ExitStatusExt;
        let run = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned());
        let Some(program) = std::env::var_os("RUTENT_KREIVO_READER") else {
            eprintln!(
                "jail-probe run {run}: reader-host: real kreivo reader start: skipped, RUTENT_KREIVO_READER is not set"
            );
            return;
        };
        let mut reader = light_reader(
            "kreivo",
            &["peer-a.kreivo.example:p2p:30333"],
            kreivo_rule(2),
            &[],
        );
        reader.program = program.into();
        reader.args = Vec::new();
        // Kreivo's own genesis (`readers/kreivo/specs/PINS`): the reader starts its light client only for a host whose
        // network identity is the one it is pinned to; for any other it refuses before the executor is ever started,
        // and a test that gave it the stand-in's genesis would pass without reaching the reactor at all.
        reader.identity = rutent_contracts::reader::NetworkIdentity::GenesisHash {
            hash: rutent_contracts::reader::GenesisHash::new(
                "0xc710a5f16adc17bcd212cff0aedcbf1c1212a043cdc0fb2dcba861efe5305b01",
            )
            .expect("a genesis hash"),
        };
        rutent_reader_host::jail::harden_host().expect("the host made undumpable");
        let dir = workdir(&std::env::temp_dir(), "kreivo-start", 1).expect("a working directory");
        let mut launch = command(&reader, &dir).expect("the host's launcher");
        launch.stderr(std::process::Stdio::piped());
        let mut child = launch.spawn().expect("started");
        let start = rutent_reader_host::wire::ToReader::Start {
            reader: reader.name.clone(),
            network: reader.network.clone(),
            version: reader.version.clone(),
            identity: reader.identity.clone(),
            trust: reader.trust.clone(),
            light_client: reader.light_client.clone(),
        };
        let bytes = serde_json::to_vec(&start).expect("a start frame");
        let mut stdin = child.stdin.take().expect("its input");
        rutent_reader_host::wire::write_frame(&mut stdin, &bytes)
            .expect("the start frame is written");
        stdin.flush().expect("flushed");
        // Its light client starts on the frame: a reader whose executor's threads panicked stays up and says so on its
        // standard error, which is the only place it shows, so it is read, and the reader is held to say no such thing.
        std::thread::sleep(Duration::from_secs(8));
        let ended = child.try_wait().ok().flatten();
        let mut errors = child.stderr.take().expect("its stderr");
        let (etx, erx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut errors, &mut text);
            let _ = etx.send(text);
        });
        stop(child);
        let stderr = erx.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
        eprintln!(
            "jail-probe run {run}: reader stderr: {}",
            stderr.chars().take(1500).collect::<String>()
        );
        let said = if stderr.contains("panicked") {
            Some(format!(
                "its stderr says it panicked: {}",
                stderr
                    .lines()
                    .find(|l| l.contains("panicked"))
                    .unwrap_or("")
            ))
        } else {
            ended.map(|status| {
                format!(
                    "exit code {:?}, signal {:?}",
                    status.code(),
                    status.signal()
                )
            })
        };
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            said.is_none(),
            "jail-probe run {run}: the real Kreivo reader did nothing after its start frame: {}",
            said.unwrap_or_default()
        );
        eprintln!(
            "jail-probe run {run}: reader-host: kreivo_reader_binary_gets_past_the_hosts_start_frame_under_its_light_client_jail: running"
        );
    }

    /// The host's check of a reader it launched, run under the host's own profile: it reads the reader's
    /// `/proc/<pid>/ns/net`, which the kernel guards with `CAP_SYS_PTRACE` in the reader's user namespace, and the
    /// profile must allow that capability (`capability sys_ptrace`) for the check to pass. The same capability must
    /// not reach the host's own namespace: `/proc/1/ns/net` stays unreadable.
    pub fn check_passes_under_the_hosts_profile() {
        let run = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned());
        let profile = std::fs::read_to_string("/proc/self/attr/current").unwrap_or_default();
        assert!(
            profile.starts_with("rutent-reader-host"),
            "this test runs under the reader host's profile (`aa-exec -p rutent-reader-host`): {profile:?}"
        );

        let reader = rpc_reader("hosted", &[]);
        rutent_reader_host::jail::harden_host().expect("the host made undumpable");
        let dir = workdir(&std::env::temp_dir(), "hosted", 1).expect("a working directory");
        let hosted = command(&reader, &dir)
            .expect("the host's launcher")
            .spawn()
            .expect("started");
        let refused = verdict(&hosted);
        eprintln!("jail-probe run {run}: reader-host: check under {profile:?}: {refused:?}");
        stop(hosted);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            refused, None,
            "the host's check of its own reader passes under its profile"
        );

        let init = std::fs::read_link("/proc/1/ns/net");
        eprintln!("jail-probe run {run}: reader-host: readlink /proc/1/ns/net: {init:?}");
        assert!(
            matches!(&init, Err(e) if e.kind() == ErrorKind::PermissionDenied),
            "pid 1's network namespace stays unreadable (Permission denied): {init:?}"
        );
        eprintln!(
            "jail-probe run {run}: reader-host: reader_host_check_passes_under_its_profile: held"
        );
    }

    pub fn no_route_but_the_host() {
        let run = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned());
        // A port on the host's own loopback, which the host's own process reaches.
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().unwrap();
        TcpStream::connect_timeout(&address, Duration::from_secs(2))
            .expect("the host reaches its own port");
        let _ = listener.accept().expect("and it is accepted");
        listener.set_nonblocking(true).unwrap();

        let probe = format!("probe-network={address}");
        let reader = rpc_reader("base", &[probe.as_str()]);
        let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
        let ready = rig.host.wait_ready(&reader.name, Duration::from_secs(30));
        let log = rig.host.log(&reader.name);
        eprintln!("jail-probe run {run}: reader-host: {log:?}");
        assert!(
            ready,
            "the jailed reader started and passed its checks through the host: {log:?}"
        );

        // Its one channel is the host: its checks went through the host's egress, and so does a question.
        let answer = ask(&rig.host, &reader, status_of("0xmove"));
        assert!(
            matches!(
                answer.answer,
                Answered::MovementStatus {
                    standing: Standing::Final(_)
                }
            ),
            "{answer:?}"
        );

        // Nothing else: not the host's own loopback, not a public address over IPv4 or IPv6, and no route at all.
        for target in [
            address.to_string(),
            "93.184.216.34:443".to_owned(),
            "[2606:2800:220:1::]:443".to_owned(),
        ] {
            let line = log
                .iter()
                .find(|l| l.starts_with(&format!("probe {target}: ")))
                .unwrap_or_else(|| panic!("the reader probed {target}: {log:?}"));
            assert!(
                line.contains("refused"),
                "the reader reached {target}: {line}"
            );
        }
        // No route to read, or none to read it with: the jail's root is empty.
        assert!(
            log.iter()
                .any(|l| l == "probe routes: 0" || l.starts_with("probe routes: unreadable")),
            "the reader has no route: {log:?}"
        );
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock),
            "nothing connected to the host's port from the reader"
        );

        // A reader that skips the jail's in-process half (the empty root, capabilities, Landlock, seccomp) is never
        // taken: the host reads its status and refuses it before it serves it anything. It probes the network first,
        // with only the namespaces around it and no seccomp: what refuses it then is the network namespace alone (no
        // route: `NetworkUnreachable`, `AddrNotAvailable` or `HostUnreachable`, never seccomp's `PermissionDenied`).
        let loose = rpc_reader("loose", &["unconfined", probe.as_str()]);
        let loose_rig = Rig::start(vec![loose.clone()], honest_pool(), &[]);
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !loose_rig
            .host
            .log(&loose.name)
            .iter()
            .any(|l| l.contains("not confined: reader_not_confined"))
        {
            assert!(
                std::time::Instant::now() < until,
                "the unconfined reader was refused: {:?}",
                loose_rig.host.log(&loose.name)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !loose_rig
                .host
                .wait_ready(&loose.name, Duration::from_secs(1))
        );
        assert!(unreadable(&ask(&loose_rig.host, &loose, status_of("0xmove"))).is_some());
        let loose_log = loose_rig.host.log(&loose.name);
        eprintln!("jail-probe run {run}: reader-host: unconfined: {loose_log:?}");
        for target in [
            address.to_string(),
            "93.184.216.34:443".to_owned(),
            "[2606:2800:220:1::]:443".to_owned(),
        ] {
            let line = loose_log
                .iter()
                .find(|l| l.starts_with(&format!("probe {target}: ")))
                .unwrap_or_else(|| panic!("the unconfined reader probed {target}: {loose_log:?}"));
            // No route in the namespace: no interface is up for IPv4, and no IPv6 source address at all.
            let kind = line
                .split("refused: ")
                .nth(1)
                .and_then(|rest| rest.split(' ').next());
            let no_route = matches!(
                kind,
                Some("NetworkUnreachable" | "AddrNotAvailable" | "HostUnreachable")
            );
            assert!(
                no_route && !line.contains("PermissionDenied") && !line.contains("connected"),
                "the network namespace alone refuses {target}: {line}"
            );
        }
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock),
            "nothing connected to the host's port from the unconfined reader"
        );
        eprintln!(
            "jail-probe run {run}: reader-host: reader_process_has_no_network_route_but_the_reader_host: held"
        );
    }
}
