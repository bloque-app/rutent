//! Each layer of the provider's jail probed alone (`T-025-02`, `DEC-27`, `THR-85`, `THR-79`, `GUA-5`,
//! `REQ-MDL-11`). For each layer SAD section 6's `THR-85` row names, a hostile act that only that layer stops runs in
//! a jail composed with that layer alone (`rutent_prov::module::jail`, test-only), beside a control: the same act in
//! a jail with the layer left out, which must succeed, so that no probe passes for want of the power to do harm. A
//! jail that can't be established makes the probe exit without a result, and the test fails: nothing passes
//! vacuously. The layers are Linux's, so off Linux each test is ignored with its reason; the Linux job of
//! `.github/workflows/jail-probes.yml` runs them, and each prints the run id of the CI run it ran in.

#![allow(clippy::needless_return)]

use rutent_prov::module::jail::{self, Layer, Layers};
use rutent_prov::module::sandbox::{Limits, UNSHARE};

fn only(layers: &[Layer]) -> Layers {
    layers.iter().fold(Layers::none(), |set, l| set.with(*l))
}

#[cfg(target_os = "linux")]
mod rig {
    use std::os::fd::AsRawFd;
    use std::path::PathBuf;
    use std::process::Child;
    use std::time::{Duration, Instant};

    use super::only;
    use rutent_prov::module::jail::{self, Layer, Layers};
    use rutent_prov::module::sandbox::Limits;

    pub fn run_id() -> String {
        std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned())
    }

    pub fn note(test: &str, text: &str) {
        eprintln!("jail-probe run {}: {test}: {text}", run_id());
    }

    pub fn workdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rutent-jail-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a work directory");
        dir
    }

    /// Runs `probe` in a jail of exactly `layers`, and returns its result line. Anything but a result, a jail that
    /// couldn't be made included, fails the test.
    pub fn run(layers: Layers, probe: &str, argument: Option<&str>) -> String {
        let names = layers.names();
        let mut args = vec![names.as_str(), probe];
        args.extend(argument);
        let dir = workdir(probe);
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_rutent-jail-probe"));
        let mut command = jail::isolated(&exe, &args, &dir, Limits::PROVIDER, layers)
            .unwrap_or_else(|e| panic!("no jail of [{names}] could be composed: {e}"));
        let child = command
            .spawn()
            .unwrap_or_else(|e| panic!("[{names}] didn't start: {e}"));
        let pid = child.id();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        let out = match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(out) => out.expect("the probe's output"),
            Err(_) => {
                // SAFETY: kill takes two integers.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                panic!("[{names}] {probe}: hung, killed at 60 s");
            }
        };
        let _ = std::fs::remove_dir_all(dir);
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        assert!(
            out.status.success(),
            "[{names}] {probe}: no result, so the jail wasn't established or the probe didn't run: {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let result = stdout
            .strip_prefix(&format!("{probe} "))
            .unwrap_or_else(|| panic!("[{names}] {probe}: unexpected output {stdout:?}"))
            .to_owned();
        note(probe, &format!("[{names}] -> {result}"));
        result
    }

    pub fn field<'a>(result: &'a str, key: &str) -> &'a str {
        result
            .split_whitespace()
            .find_map(|w| w.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("no {key} in {result:?}"))
    }

    pub fn hostname() -> String {
        let mut buf = [0u8; 128];
        // SAFETY: a buffer and its length.
        unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        String::from_utf8_lossy(&buf[..buf.iter().position(|b| *b == 0).unwrap_or(0)]).into_owned()
    }

    /// A process of this user the jail should not be able to signal.
    pub fn sleeper() -> Child {
        std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("sleep")
    }

    pub fn dead_within(child: &mut Child, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if child.try_wait().expect("try_wait").is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// A descriptor the child would inherit: close-on-exec cleared.
    pub fn inheritable() -> (std::fs::File, i32) {
        let file = std::fs::File::open("/dev/null").expect("/dev/null");
        let fd = file.as_raw_fd();
        // SAFETY: F_SETFD on a descriptor this function owns.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        (file, fd)
    }

    use Layer::*;

    pub fn host_users() {
        let control = run(Layers::none(), "host-users", None);
        assert_eq!(
            field(&control, "owner"),
            "0",
            "the control can't see the host's root: {control}"
        );
        let jailed = run(only(&[User]), "host-users", None);
        assert_eq!(
            field(&jailed, "owner"),
            "65534",
            "the host's root is visible: {jailed}"
        );
        assert!(
            jailed.contains("switch=refused EINVAL"),
            "a host user could be taken: {jailed}"
        );
    }

    pub fn network() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().expect("addr").port().to_string();
        let control = run(only(&[User]), "network", Some(&port));
        assert_eq!(
            control, "allowed",
            "the control can't reach the host's loopback"
        );
        assert!(
            listener.accept().is_ok(),
            "the control's connection never arrived"
        );
        let jailed = run(only(&[User, Net]), "network", Some(&port));
        assert!(
            jailed.starts_with("refused"),
            "the host's loopback was reached: {jailed}"
        );
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "the listener saw a connection from the jail"
        );
    }

    struct Segment(libc::c_int);
    impl Drop for Segment {
        fn drop(&mut self) {
            // SAFETY: removing the segment this guard made.
            unsafe { libc::shmctl(self.0, libc::IPC_RMID, std::ptr::null_mut()) };
        }
    }

    pub fn ipc() {
        // SAFETY: shmget takes three integers.
        let id = unsafe { libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600) };
        assert!(id >= 0, "no shared memory segment could be made");
        let _segment = Segment(id);
        let id = id.to_string();
        let control = run(only(&[User]), "ipc", Some(&id));
        assert_eq!(
            control, "allowed",
            "the control can't attach the host's segment"
        );
        let jailed = run(only(&[User, Ipc]), "ipc", Some(&id));
        assert!(
            jailed.starts_with("refused"),
            "the host's segment was attached: {jailed}"
        );
    }

    /// What this shows: a rename made inside the UTS namespace takes effect only there and never reaches the host.
    /// It does not show that the namespace alone refuses anything: the user namespace already refuses the rename
    /// (the control below), so against this jail's unprivileged process the UTS namespace is depth.
    pub fn uts() {
        let before = hostname();
        // The jail holds the power to rename a host it shares nothing of: inside it the change takes effect.
        let jailed = run(only(&[User, Uts]), "uts", None);
        assert!(
            jailed.starts_with("allowed"),
            "the probe had no power to change a hostname: {jailed}"
        );
        assert_eq!(field(&jailed, "hostname"), "rutent-jail-probe");
        assert_eq!(hostname(), before, "the host's hostname changed");
        // With no UTS namespace the user namespace's root can't, which is why the namespace stops nothing more
        // alone against this jail's unprivileged process (F-025's notes).
        let without = run(only(&[User]), "uts", None);
        assert!(without.starts_with("refused"), "{without}");
        assert_eq!(hostname(), before, "the host's hostname changed");
    }

    pub fn pid() {
        let mut target = sleeper();
        let control = run(only(&[User]), "signal", Some(&target.id().to_string()));
        assert_eq!(
            control, "allowed",
            "the control can't signal a host process"
        );
        assert!(
            dead_within(&mut target, Duration::from_secs(5)),
            "the control's signal never arrived"
        );
        let mut target = sleeper();
        let jailed = run(only(&[User, Pid]), "signal", Some(&target.id().to_string()));
        assert!(
            jailed.starts_with("refused ESRCH"),
            "a host process was signalled: {jailed}"
        );
        let gone = dead_within(&mut target, Duration::from_millis(700));
        let _ = target.kill();
        assert!(!gone, "the host process died");
    }

    pub fn mount() {
        // The control has the mount namespace too, without the pivot: the pivot is what empties the root.
        let control = run(only(&[User, Mount]), "root", None);
        assert_eq!(
            field(&control, "passwd"),
            "readable",
            "the control can't read the host's files"
        );
        let jailed = run(only(&[User, Mount, EmptyRoot]), "root", None);
        assert_eq!(
            field(&jailed, "entries"),
            "0",
            "the root isn't empty: {jailed}"
        );
        assert_eq!(
            field(&jailed, "passwd"),
            "absent",
            "a host file is visible: {jailed}"
        );
    }

    pub fn no_new_privs() {
        let control = run(Layers::none(), "privilege", None);
        assert!(
            control.starts_with("allowed"),
            "the control gains no privilege (no passwordless sudo on this machine?), so the hazard isn't shown: {control}"
        );
        let jailed = run(only(&[NoNewPrivs]), "privilege", None);
        assert_eq!(jailed, "refused", "privilege was gained");
    }

    pub fn capabilities() {
        let control = run(only(&[User]), "capability", None);
        assert_eq!(
            control, "allowed",
            "the user namespace's root can't use a capability: {control}"
        );
        let jailed = run(only(&[User, DropCaps]), "capability", None);
        assert_eq!(jailed, "refused EPERM", "a capability was used");
    }

    pub fn landlock() {
        let control = run(only(&[NoNewPrivs]), "filesystem", None);
        assert_eq!(control, "allowed", "the control can't read a host file");
        let jailed = run(only(&[NoNewPrivs, Landlock]), "filesystem", None);
        assert_eq!(
            jailed, "refused EACCES",
            "Landlock stopped nothing (a kernel without it? the layer then protects nothing here): {jailed}"
        );
    }

    pub fn seccomp() {
        let control = run(only(&[NoNewPrivs]), "syscall", None);
        assert_eq!(control, "allowed", "the control can't make the call");
        let jailed = run(only(&[NoNewPrivs, Seccomp]), "syscall", None);
        assert_eq!(
            jailed, "refused EPERM",
            "a call outside the allow-list was made"
        );
    }

    pub fn descriptors() {
        let (_file, fd) = inheritable();
        // The descriptors the child finds, as numbers: the test's own, which it made inheritable on purpose, and
        // whatever else the runner left open (the first run found 3, 142 and 145 here, all inherited).
        let fds = |result: &str| -> Vec<i32> {
            let list = result
                .strip_prefix("fds=[")
                .and_then(|r| r.strip_suffix(']'))
                .expect("a list");
            list.split(',')
                .filter(|n| !n.trim().is_empty())
                .map(|n| n.trim().parse().expect("a number"))
                .collect()
        };
        let control = run(Layers::none(), "descriptors", None);
        assert!(
            fds(&control).contains(&fd),
            "the control didn't inherit the descriptor {fd}, so the close would prove nothing: {control}"
        );
        for (layer, what) in [
            (CloseBeforeExec, "before exec"),
            (CloseInJail, "in the jail"),
        ] {
            let jailed = run(only(&[layer]), "descriptors", None);
            assert_eq!(jailed, "fds=[]", "the descriptor survived the close {what}");
        }
        // And the whole jail, as shipped.
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_rutent-wasm-provider"));
        let dir = workdir("shipped-descriptors");
        let out =
            rutent_prov::module::sandbox::isolated(&exe, &["--probe"], &dir, Limits::PROVIDER)
                .expect("the shipped jail")
                .output()
                .expect("the provider's probe");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("no report: {e}: {}", String::from_utf8_lossy(&out.stderr)));
        assert_eq!(
            report["open_descriptors"],
            serde_json::json!([]),
            "the shipped jail kept a descriptor"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    pub fn address_space() {
        use rutent_prov::module::sandbox::PROVIDER_ADDRESS_SPACE;
        let past = (PROVIDER_ADDRESS_SPACE + 4096).to_string();
        let control = run(Layers::none(), "address-space", Some(&past));
        assert_eq!(
            field(&control, "past"),
            "allowed",
            "the control can't map past the limit: {control}"
        );
        let jailed = run(only(&[AddressSpace]), "address-space", Some(&past));
        assert_eq!(field(&jailed, "limit"), PROVIDER_ADDRESS_SPACE.to_string());
        assert_eq!(field(&jailed, "small"), "allowed");
        assert_eq!(field(&jailed, "past"), "refused", "{jailed}");
        assert!(
            jailed.contains("past=refused ENOMEM"),
            "refused for another reason: {jailed}"
        );
        // `EXP-2`'s `G-05` as shipped: the provider's own probe, in its whole jail, on this run.
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_rutent-wasm-provider"));
        let dir = workdir("g05");
        let out =
            rutent_prov::module::sandbox::isolated(&exe, &["--probe"], &dir, Limits::PROVIDER)
                .expect("the shipped jail")
                .output()
                .expect("the provider's probe");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("no report: {e}: {}", String::from_utf8_lossy(&out.stderr)));
        note("G-05", &format!("provider --probe: {report}"));
        assert_eq!(report["address_space_limit"], PROVIDER_ADDRESS_SPACE);
        assert_eq!(report["address_space_denied"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    pub fn release_scan() {
        use std::process::Command;
        let release = match std::env::var_os("RUTENT_RELEASE_PROVIDER") {
            Some(path) => PathBuf::from(path),
            None => {
                let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("jail-release");
                let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
                let status = Command::new(cargo)
                    .args([
                        "build",
                        "--release",
                        "--locked",
                        "-p",
                        "rutent-prov",
                        "--bin",
                        "rutent-wasm-provider",
                    ])
                    .arg("--manifest-path")
                    .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
                    .arg("--target-dir")
                    .arg(&target)
                    .status()
                    .expect("cargo");
                assert!(status.success(), "the release build failed");
                target.join("release/rutent-wasm-provider")
            }
        };
        let shipped =
            std::fs::read(&release).unwrap_or_else(|e| panic!("{}: {e}", release.display()));
        // The control for the string scan: the probe binary, which uses the builder, carries every layer's name, so a
        // name absent from the provider is absent for want of the code, not of the scan. (A provider built with the
        // feature is no control: it never calls the builder, so its names may fold away.)
        let probe =
            std::fs::read(env!("CARGO_BIN_EXE_rutent-jail-probe")).expect("the probe binary");
        let has = |haystack: &[u8], needle: &str| {
            haystack
                .windows(needle.len())
                .any(|w| w == needle.as_bytes())
        };
        for (_, name) in jail::LAYER_NAMES {
            assert!(
                has(&probe, name),
                "the control binary lacks {name}: the scan would pass for nothing"
            );
            assert!(
                !has(&shipped, name),
                "the release provider carries {name}: a way to switch a layer off"
            );
        }
        assert!(
            has(&shipped, "pivot_root"),
            "the scan read a binary that is not the provider's jail"
        );
        // By construction, not by string: the features Cargo resolves for the release command line. The scan above
        // can't tell a build that carries the feature from one that doesn't if the optimiser folds the names away,
        // so a leak of `jail-layers` is caught here, in the resolved graph.
        let cargo = || std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        // The inverted tree lists the package's own features, which a forward tree never does.
        let tree = |extra: &[&str]| {
            let out = Command::new(cargo())
                .args(["tree", "--locked", "-e", "features", "-i", "rutent-prov"])
                .args(extra)
                .arg("--manifest-path")
                .arg(manifest)
                .output()
                .expect("cargo tree");
            assert!(
                out.status.success(),
                "cargo tree: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let shipped_graph = tree(&[]);
        let control_graph = tree(&["--features", "jail-layers"]);
        assert!(
            control_graph.contains("rutent-prov feature \"jail-layers\""),
            "the control graph (the feature asked for) doesn't show it: the check would pass for nothing:\n{control_graph}"
        );
        assert!(
            shipped_graph.contains("rutent-prov feature \"default\""),
            "the shipped graph lists no feature of the package: the check would pass for nothing:\n{shipped_graph}"
        );
        assert!(
            !shipped_graph.contains("jail-layers"),
            "the release command line resolves the jail-layers feature:\n{shipped_graph}"
        );
        // Nothing enables it but a command line: no feature of the package (`default` and its chains included), no
        // dependent crate of the workspace, no dependency of the package on itself. `cargo metadata` parses the
        // manifests, multi-line arrays included.
        let meta = Command::new(cargo())
            .args(["metadata", "--no-deps", "--format-version", "1", "--locked"])
            .arg("--manifest-path")
            .arg(manifest)
            .output()
            .expect("cargo metadata");
        assert!(meta.status.success(), "cargo metadata failed");
        let meta: serde_json::Value = serde_json::from_slice(&meta.stdout).expect("metadata");
        let packages = meta["packages"].as_array().expect("packages");
        assert!(
            packages.len() > 3,
            "the metadata lists too few workspace packages to mean anything"
        );
        let mut saw_feature = false;
        for package in packages {
            let name = package["name"].as_str().expect("a name");
            for (feature, enables) in package["features"].as_object().expect("features") {
                let leaks = enables
                    .as_array()
                    .expect("a list")
                    .iter()
                    .any(|e| e.as_str().is_some_and(|e| e.contains("jail-layers")));
                assert!(!leaks, "{name}'s feature {feature} enables jail-layers");
                saw_feature |= name == "rutent-prov" && feature == "jail-layers";
            }
            for dependency in package["dependencies"].as_array().expect("dependencies") {
                if dependency["name"] == "rutent-prov" {
                    let features = dependency["features"].to_string();
                    assert!(
                        !features.contains("jail-layers"),
                        "{name} depends on rutent-prov with jail-layers"
                    );
                    assert_ne!(name, "rutent-prov", "the package depends on itself");
                }
            }
        }
        assert!(saw_feature, "the feature is gone: the checks mean nothing");
        note(
            "release scan",
            &format!("{} carries no layer switch", release.display()),
        );
    }

    /// The host's AppArmor profile this process runs under (`T-030-10` (2), `DEC-27`), enforcing: the name
    /// `RUTENT_APPARMOR_PROFILE` gives, which `jail-probes.yml`'s profiled job sets as it runs these tests under
    /// `aa-exec`. Without it the test fails: it must not pass for want of the profile.
    pub fn under_profile() -> String {
        let profile = std::env::var("RUTENT_APPARMOR_PROFILE").expect(
            "RUTENT_APPARMOR_PROFILE names no profile: run under the host's profile, as jail-probes.yml's profiled job does",
        );
        let current = std::fs::read_to_string("/proc/self/attr/current")
            .expect("this process's AppArmor label");
        assert_eq!(
            current.trim_end_matches(['\n', '\0']),
            format!("{profile} (enforce)"),
            "not under the host's profile, enforcing"
        );
        let restricted =
            std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
                .expect("the user-namespace restriction's setting");
        assert_eq!(
            restricted.trim(),
            "1",
            "the restriction is off: the profile would prove nothing"
        );
        profile
    }

    /// A process of this test's own that waits to be signalled: forked, not executed, since the host's profile
    /// executes the release's binaries alone.
    struct Waiting(libc::pid_t);
    impl Waiting {
        fn new() -> Self {
            // SAFETY: the child calls only `pause` and `_exit`, both async-signal-safe.
            match unsafe { libc::fork() } {
                0 => loop {
                    // SAFETY: as above.
                    unsafe { libc::pause() };
                },
                pid if pid > 0 => Waiting(pid),
                _ => panic!("fork: {}", std::io::Error::last_os_error()),
            }
        }
        fn alive(&self) -> bool {
            let mut status = 0;
            // SAFETY: waiting, without blocking, on this test's own child.
            unsafe { libc::waitpid(self.0, &mut status, libc::WNOHANG) == 0 }
        }
    }
    impl Drop for Waiting {
        fn drop(&mut self) {
            let mut status = 0;
            // SAFETY: killing and reaping this test's own child.
            unsafe {
                libc::kill(self.0, libc::SIGKILL);
                libc::waitpid(self.0, &mut status, 0);
            }
        }
    }

    /// Every probe's hostile act, in the jail as shipped (every layer), run by a process under the host's profile:
    /// the jail is made, its user namespace through the profile's child (`jail`), and each act is refused or reaches
    /// nothing of the host's. The layer-by-layer controls run without the profile, in the job beside this one: some
    /// execute programs the child profile refuses by design (`sudo`).
    pub fn probes_under_profile() {
        let profile = under_profile();
        let all = Layers::ALL;

        // `host-users`, `root` and `privilege` are left out here: their acts read files the empty root doesn't hold, or
        // execute `sudo`, so in the whole jail they can't run at all. Each of their layers is probed alone, with its
        // control, in the unprofiled job.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().expect("addr").port().to_string();
        let network = run(all, "network", Some(&port));
        assert!(
            network.starts_with("refused"),
            "the host's loopback was reached: {network}"
        );
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "the listener saw a connection from the jail"
        );

        // SAFETY: shmget takes three integers.
        let id = unsafe { libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600) };
        assert!(id >= 0, "no shared memory segment could be made");
        let _segment = Segment(id);
        let ipc = run(all, "ipc", Some(&id.to_string()));
        assert!(
            ipc.starts_with("refused"),
            "the host's segment was attached: {ipc}"
        );

        let before = hostname();
        let _ = run(all, "uts", None);
        assert_eq!(hostname(), before, "the host's hostname changed");

        let target = Waiting::new();
        let signal = run(all, "signal", Some(&target.0.to_string()));
        assert!(
            signal.starts_with("refused"),
            "a host process was signalled: {signal}"
        );
        assert!(target.alive(), "the host process died");

        for probe in ["capability", "filesystem", "syscall"] {
            let result = run(all, probe, None);
            assert!(
                result.starts_with("refused"),
                "{probe} wasn't refused: {result}"
            );
        }

        let past = (rutent_prov::module::sandbox::PROVIDER_ADDRESS_SPACE + 4096).to_string();
        let space = run(all, "address-space", Some(&past));
        assert_eq!(field(&space, "past"), "refused", "{space}");

        // And the provider itself, in its jail as the platform starts it.
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_rutent-wasm-provider"));
        let dir = workdir("profiled-provider");
        let out =
            rutent_prov::module::sandbox::isolated(&exe, &["--probe"], &dir, Limits::PROVIDER)
                .expect("the shipped jail")
                .output()
                .expect("the provider's probe");
        // The reader host's profile executes its readers alone (`@{rutent_readers}`): the provider, the core host's
        // jailed program, is refused there, which is the profile's least privilege (`T-030-10` (2)).
        if profile == "rutent-reader-host" {
            assert!(
                !out.status.success(),
                "the provider started in the reader host's jail: {}",
                String::from_utf8_lossy(&out.stdout)
            );
            let _ = std::fs::remove_dir_all(dir);
            note(
                "apparmor",
                &format!(
                    "every probe refused in the shipped jail under {profile}; the provider's own start refused: {} {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            );
            return;
        }
        assert!(
            out.status.success(),
            "the provider didn't start in its jail under {profile}: {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("no report: {e}: {}", String::from_utf8_lossy(&out.stderr)));
        assert_eq!(
            report["open_descriptors"],
            serde_json::json!([]),
            "{report}"
        );
        assert_eq!(report["address_space_denied"], true, "{report}");
        let _ = std::fs::remove_dir_all(dir);
        note(
            "apparmor",
            &format!(
                "every probe refused in the shipped jail under {profile}; provider --probe: {report}"
            ),
        );
    }

    /// The host itself, under its profile, can't make a user namespace: only its `unshare`, under the child
    /// profile, can. A forked child of this process asks for one in-process, as the host would.
    pub fn host_cannot_make_a_user_namespace() {
        let profile = under_profile();
        // SAFETY: the child calls only `unshare` and `_exit`, both async-signal-safe, and reads `errno` through libc.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            // SAFETY: as above.
            unsafe {
                let made = libc::unshare(libc::CLONE_NEWUSER);
                libc::_exit(if made == 0 {
                    0
                } else {
                    *libc::__errno_location()
                });
            }
        }
        assert!(pid > 0, "fork: {}", std::io::Error::last_os_error());
        let mut status = 0;
        // SAFETY: reaping this test's own child.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert!(libc::WIFEXITED(status), "the child didn't exit: {status}");
        let code = libc::WEXITSTATUS(status);
        assert!(
            code == libc::EACCES || code == libc::EPERM,
            "the host made a user namespace under {profile} (exit {code})"
        );
        note(
            "apparmor",
            &format!("the host's own unshare(CLONE_NEWUSER) under {profile}: errno {code}"),
        );
    }
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn probe_for_the_hosts_users_is_refused_by_the_user_namespace_alone() {
    #[cfg(target_os = "linux")]
    rig::host_users();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85, THR-79
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn network_probe_is_refused_by_the_network_namespace_alone() {
    #[cfg(target_os = "linux")]
    rig::network();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn shared_memory_probe_is_refused_by_the_ipc_namespace_alone() {
    #[cfg(target_os = "linux")]
    rig::ipc();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn hostname_change_is_refused_by_the_uts_namespace_alone() {
    #[cfg(target_os = "linux")]
    rig::uts();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn signal_to_a_host_process_is_refused_by_the_pid_namespace_alone() {
    #[cfg(target_os = "linux")]
    rig::pid();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn probe_in_the_mount_namespace_sees_only_the_empty_root() {
    #[cfg(target_os = "linux")]
    rig::mount();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn privilege_gain_is_refused_by_no_new_privs_alone() {
    #[cfg(target_os = "linux")]
    rig::no_new_privs();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn capability_use_is_refused_by_the_dropped_capabilities_alone() {
    #[cfg(target_os = "linux")]
    rig::capabilities();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn filesystem_probe_is_refused_by_landlock_alone() {
    #[cfg(target_os = "linux")]
    rig::landlock();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn forbidden_system_call_is_refused_by_seccomp_alone() {
    #[cfg(target_os = "linux")]
    rig::seccomp();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn inherited_descriptor_is_closed_inside_the_jail() {
    #[cfg(target_os = "linux")]
    rig::descriptors();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: REQ-MDL-11, THR-85
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn mapping_past_the_address_space_limit_is_refused() {
    #[cfg(target_os = "linux")]
    rig::address_space();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: GUA-5
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn release_build_of_the_provider_binary_has_no_way_to_turn_a_jail_layer_off() {
    #[cfg(target_os = "linux")]
    rig::release_scan();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: THR-85
#[test]
fn a_layer_that_cannot_stand_alone_is_refused_with_its_reason() {
    assert_eq!(
        jail::unshare_arguments(Layers::ALL),
        UNSHARE.to_vec(),
        "the builder's all isn't the shipped jail's"
    );
    for (layers, reason) in [
        (only(&[Layer::Net]), "user namespace"),
        (only(&[Layer::Pid]), "user namespace"),
        (only(&[Layer::User, Layer::EmptyRoot]), "mount namespace"),
        (only(&[Layer::EmptyRoot]), "mount namespace"),
        (only(&[Layer::DropCaps]), "no capability"),
        (only(&[Layer::Seccomp]), "no_new_privs"),
        (only(&[Layer::Landlock]), "no_new_privs"),
    ] {
        let why = layers
            .check()
            .expect_err("a composition that can't stand alone was accepted");
        assert!(why.contains(reason), "{why}");
        let exe = std::path::PathBuf::from(env!("CARGO_BIN_EXE_rutent-jail-probe"));
        let refused = jail::isolated(&exe, &[], &std::env::temp_dir(), Limits::PROVIDER, layers);
        assert!(
            refused.is_err(),
            "the builder started a jail that can't stand alone"
        );
    }
    assert!(
        only(&[Layer::User, Layer::Mount, Layer::EmptyRoot])
            .check()
            .is_ok()
    );
}

// verifies: THR-85, DEC-27
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn jail_probes_pass_on_the_production_host_image_under_its_profile() {
    #[cfg(target_os = "linux")]
    rig::probes_under_profile();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

// verifies: DEC-27
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the jail's layers are Linux's: the Linux job runs this"
)]
fn core_host_itself_cannot_create_a_user_namespace_under_its_profile() {
    #[cfg(target_os = "linux")]
    rig::host_cannot_make_a_user_namespace();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}
