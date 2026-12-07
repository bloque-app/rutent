//! The standalone deployment itself (`T-030-02`): its processes are the release binaries, and the harness reaches it
//! through its transport alone. Each test runs against a deployment that is up (`RUTENT_STANDALONE`), and fails
//! without one.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rutent_deployment_bdd::{Deployment, sha256};
use serde_json::{Value, json};

/// The release manifest written when the binaries were built: each binary's SHA-256 digest by its path, as
/// `sha256sum` writes it (`RUTENT_RELEASE_MANIFEST`).
fn manifest() -> BTreeMap<PathBuf, String> {
    let path = std::env::var_os("RUTENT_RELEASE_MANIFEST").expect(
        "RUTENT_RELEASE_MANIFEST names no manifest of the release binaries' digests, written when they were built",
    );
    digests(&path)
}

/// The test-only manifest (`RUTENT_TEST_ONLY_MANIFEST`), in the same form, apart from the release one: the two examples
/// a test run's simulated network adds (`sim_reader`, `sim_chain`, `T-030-02`). Empty where none is named.
fn test_only() -> BTreeMap<PathBuf, String> {
    std::env::var_os("RUTENT_TEST_ONLY_MANIFEST")
        .map(|path| digests(&path))
        .unwrap_or_default()
}

/// The host-tools manifest (`RUTENT_HOST_TOOLS_MANIFEST`), in the same form, apart from the release one and the test-only
/// one: the host's own tools the jail runs, `unshare` alone (`DEC-27`: the jail's user namespace), hashed on the runner that
/// runs the job. Both profiles accept it, and only as a direct child of the release binary that launches it. Empty where none
/// is named.
fn host_tools() -> BTreeMap<PathBuf, String> {
    std::env::var_os("RUTENT_HOST_TOOLS_MANIFEST")
        .map(|path| digests(&path))
        .unwrap_or_default()
}

/// The parent of process `pid`, from `/proc/PID/stat` (the field after the command's closing parenthesis and the state).
fn parent_of(pid: u32) -> u32 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("the process's stat");
    let after = stat.rsplit_once(')').expect("a command").1;
    after
        .split_whitespace()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .expect("a parent")
}

/// The release binary a process group's host tool must be a direct child of: the reader host's jail runs `unshare` for each
/// reader, and the platform (in the core host) for each provider.
fn launcher_of(group: &str) -> Option<&'static str> {
    match group {
        "reader-host" => Some("rutent-reader-host"),
        "core-host" => Some("rutent-core-host"),
        _ => None,
    }
}

/// Whether the run's reader host is in the test profile, as its own configuration says (`reader-host.json`'s `profile`).
fn test_profile(deployment: &Deployment) -> bool {
    let config = std::fs::read(deployment.run().join("reader-host.json"))
        .expect("the reader host's configuration");
    let config: Value = serde_json::from_slice(&config).expect("JSON");
    config["profile"] == "test"
}

fn digests(path: &std::ffi::OsStr) -> BTreeMap<PathBuf, String> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", PathBuf::from(&path).display()))
        .lines()
        .filter_map(|line| {
            let (digest, file) = line.split_once(' ')?;
            let file = file.trim_start().trim_start_matches('*');
            let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.into());
            Some((file, digest.to_owned()))
        })
        .collect()
}

/// The executable process `pid` runs, read through `/proc`, and its bytes. A process that made itself undumpable
/// (the reader host does, so no process of its user reads its memory) has its `/proc` entries owned by root: they are
/// read through `sudo -n`, never skipped.
fn executable(pid: u32) -> (PathBuf, Vec<u8>) {
    let exe = format!("/proc/{pid}/exe");
    match (std::fs::read_link(&exe), std::fs::read(&exe)) {
        (Ok(path), Ok(bytes)) => (path, bytes),
        _ => {
            let sudo = |args: &[&str]| {
                let out = std::process::Command::new("sudo")
                    .arg("-n")
                    .args(args)
                    .output()
                    .unwrap_or_else(|e| panic!("sudo: {e}"));
                assert!(
                    out.status.success(),
                    "{exe} can't be read, even through sudo: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                out.stdout
            };
            let path = String::from_utf8(sudo(&["readlink", &exe])).expect("a path");
            (PathBuf::from(path.trim()), sudo(&["cat", &exe]))
        }
    }
}

/// Every process the deployment runs is a release binary: each live process of each process group the supervisor
/// started, the core host's state machine and its nodes included, runs an executable that the release manifest lists,
/// with the digest written when it was built. The core host and the reader host each lead their own group. The key
/// store is a development container that stands for the deployment's, and is no process of the supervisor's.
// verifies: REQ-OPS-4
#[test]
fn deployments_processes_start_from_the_release_binaries_alone() {
    let deployment = Deployment::from_env();
    deployment.up();
    assert!(
        std::path::Path::new("/proc/self/exe").exists(),
        "this test reads each process's executable through /proc, which only Linux gives"
    );
    let release = manifest();
    assert!(!release.is_empty(), "the release manifest lists nothing");
    // The release list is release binaries alone: neither of the test run's two examples is among them.
    let extras = test_only();
    assert!(
        release.keys().all(|p| !extras.contains_key(p)
            && !p
                .file_name()
                .is_some_and(|f| f == "sim_reader" || f == "sim_chain")),
        "the release manifest holds a test-only binary"
    );
    // The host tools are `unshare` alone.
    let tools = host_tools();
    assert!(
        tools
            .keys()
            .all(|p| p.file_name().is_some_and(|f| f == "unshare")),
        "the host-tools list holds something besides unshare: {tools:?}"
    );
    assert!(
        release.keys().all(|p| !tools.contains_key(p)),
        "the release manifest holds a host tool"
    );
    let live = deployment.live_processes();
    for leader in ["core-host", "reader-host"] {
        assert!(
            live.iter().any(|(name, _)| name == leader),
            "{leader} isn't running: {live:?}"
        );
    }
    // A process of the test-only list is accepted only on a run whose reader host is in the test profile, and matched by
    // its absolute path and digest, as a release one is, never by its name (`T-030-02`, the engineer's ruling).
    let check = |deployment: &Deployment, live: &[(String, u32)]| {
        let test = test_profile(deployment);
        for (name, pid) in live {
            let (path, bytes) = executable(*pid);
            let path = path
                .to_string_lossy()
                .trim_end_matches(" (deleted)")
                .to_owned();
            let path = PathBuf::from(path);
            // A host tool is accepted as a direct child, and only of the release binary that launches it, whichever profile
            // the run is in: an `unshare` under any other parent fails.
            let tool = tools.get(&path).filter(|_| {
                let parent = executable(parent_of(*pid)).0;
                let parent = PathBuf::from(
                    parent
                        .to_string_lossy()
                        .trim_end_matches(" (deleted)")
                        .to_owned(),
                );
                launcher_of(name).is_some_and(|binary| {
                    parent.file_name().is_some_and(|f| f == binary) && release.contains_key(&parent)
                })
            });
            let built = release
                .get(&path)
                .or_else(|| extras.get(&path).filter(|_| test))
                .or(tool)
                .unwrap_or_else(|| {
                    panic!(
                        "{name}'s process {pid} runs {}, which the release manifest doesn't list{}",
                        path.display(),
                        if extras.contains_key(&path) {
                            " (it is on the test-only list, which only a test-profile run may run)"
                        } else {
                            ""
                        }
                    )
                });
            assert_eq!(
                &sha256(&bytes),
                built,
                "{name}'s process {pid} runs {} as other bytes than were built",
                path.display()
            );
        }
    };
    check(&deployment, &live);
    // And the production run beside it runs release binaries alone: a test-only binary there would fail this.
    if std::env::var_os("RUTENT_STANDALONE_OTHER").is_some() {
        let production = Deployment::other_from_env();
        assert!(
            !test_profile(&production),
            "the other run is not a production run"
        );
        check(&production, &production.live_processes());
    }
    let leads = |name: &str, binary: &str| {
        live.iter().any(|(n, pid)| {
            n == name && executable(*pid).0.file_name().is_some_and(|f| f == binary)
        })
    };
    assert!(leads("core-host", "rutent-core-host"));
    assert!(leads("reader-host", "rutent-reader-host"));
}

/// The cgroup v2 directory `pid` is in, by `/proc/PID/cgroup`, on the usual mount.
fn cgroup_of(pid: u32) -> PathBuf {
    let text =
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).expect("the process's cgroup");
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .expect("a cgroup v2 line");
    PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/'))
}

/// The core host runs in a cgroup of its own under the subtree the deployment's workflow delegated (`make --cgroup`,
/// `T-030-10`), and the subtree turns the memory, cpu and pids controllers on for its children. The providers' own
/// cgroups are not reached here: the platform admits no release yet, so this deployment runs no provider. The row's
/// provider half waits for a deployment that runs one (`rutent-prov`'s `module_cgroup` tests cover it meanwhile).
// verifies: NFR-3
#[test]
fn core_host_runs_in_a_cgroup_under_the_delegated_subtree() {
    let deployment = Deployment::from_env();
    deployment.up();
    let live = deployment.live_processes();
    let (_, host) = live
        .iter()
        .find(|(name, _)| name == "core-host")
        .expect("core-host isn't running");
    let host_cgroup = cgroup_of(*host);
    assert_eq!(
        host_cgroup.file_name().and_then(|f| f.to_str()),
        Some("host"),
        "the core host isn't in the leaf `host` of a delegated subtree: {}",
        host_cgroup.display()
    );
    let root = host_cgroup.parent().expect("a subtree");
    let controls =
        std::fs::read_to_string(root.join("cgroup.subtree_control")).expect("its controllers");
    for controller in ["memory", "cpu", "pids"] {
        assert!(
            controls.split_whitespace().any(|c| c == controller),
            "the subtree {} doesn't turn {controller} on: {controls}",
            root.display()
        );
    }
}

/// The names of the dependencies a manifest's `[dependencies]`, `[dev-dependencies]` and `[build-dependencies]`
/// tables name.
fn dependencies(manifest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut within = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            within = line.ends_with("dependencies]");
            continue;
        }
        if within
            && !line.starts_with('#')
            && let Some((name, _)) = line.split_once('=')
        {
            out.push(name.trim().to_owned());
        }
    }
    out
}

/// The harness reaches the deployment through its transport alone: it links no crate of rutent's (its manifest names
/// none, and the lock gives it none); the run hands it the transport, its callers, process control and the
/// publication point, and nothing more; a call without a certificate reaches nothing; and every address it connected
/// to is the transport's.
// verifies: REQ-OPS-5
#[test]
fn harness_reaches_the_deployment_only_through_its_transport() {
    let deployment = Deployment::from_env();
    deployment.up();

    // No crate of rutent's, by its manifest and by the lock.
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .expect("the harness's manifest");
    let named = dependencies(&manifest);
    assert!(
        !named.is_empty(),
        "the manifest's dependencies weren't read"
    );
    assert!(
        named.iter().all(|d| !d.starts_with("rutent")),
        "the harness depends on {named:?}"
    );
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock"))
        .expect("the deployment's lock");
    let ours = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"rutent-deployment-bdd\""))
        .expect("the harness in the lock");
    assert!(
        !ours
            .split_once("dependencies = [")
            .is_some_and(|(_, deps)| deps.contains("\"rutent")),
        "the lock gives the harness a crate of rutent's: {ours}"
    );

    // What the run hands the harness: the transport, its callers, process control and the publication point; and the
    // deployment's identity and protocol version (`T-030-09`), which the harness only names in the statements it brings
    // to the transport, and which reach nothing; and the protocol cutover runner (`T-030-08`), which reaches Core only through
    // `rutent-core-call` over the transport; and, on this CI run (`--listed-reader invalid-evm-pool`, `T-030-07`), the listing it asks Core
    // for over the transport, which reaches nothing itself.
    let file = &deployment.file;
    let keys =
        |v: &Value| -> Vec<String> { v.as_object().expect("an object").keys().cloned().collect() };
    // And, on a run made with `--sim-reader` (`T-030-02`), the sim network's listing, asked for the same way.
    let mut expected = vec![
        "callers",
        "control",
        "cutover",
        "deployment",
        "protocol_version",
        "publication",
        "reader_listing",
        "sim_providers",
    ];
    if file.get("sim_reader_listing").is_some() {
        expected.push("sim_reader_listing");
    }
    expected.push("transport");
    assert_eq!(keys(file), expected);
    assert_eq!(keys(&file["cutover"]), ["program"]);
    // The runner links no crate of rutent's but the contract guard, for its one rule; it calls Core as the harness
    // does, through the release command line.
    let runner = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"rutent-cutover\""))
        .expect("the runner in the lock");
    let runner_deps = runner
        .split_once("dependencies = [")
        .map(|(_, deps)| deps.split(']').next().unwrap_or_default())
        .unwrap_or_default();
    assert!(
        runner_deps
            .split('"')
            .filter(|d| d.starts_with("rutent"))
            .all(|d| d == "rutent-contract-guard"),
        "the runner's crates of rutent's: {runner_deps}"
    );
    assert!(file["protocol_version"].is_string());
    // Its name and the operator key's public half, never a key.
    assert_eq!(keys(&file["deployment"]), ["name", "operator_key"]);
    assert_eq!(keys(&file["reader_listing"]), ["listing", "network"]);
    // And, on this CI run (`--sim-guests`, `T-030-02`), where the simulated providers' binaries are, their seeds' file
    // and each provider's public statement key: the binaries are there, and no seed is in the file the harness is handed.
    assert_eq!(
        keys(&file["sim_providers"]),
        ["guests", "providers", "seeds"]
    );
    let guests = std::path::Path::new(file["sim_providers"]["guests"].as_str().expect("a path"));
    for binary in [
        "sim-reserve-sandboxed.wasm",
        "sim-exchange-sandboxed.wasm",
        "sim-outside.wasm",
    ] {
        assert!(
            guests.join(binary).exists(),
            "{} holds no {binary}",
            guests.display()
        );
    }
    let seeds: Value = serde_json::from_slice(
        &std::fs::read(file["sim_providers"]["seeds"].as_str().expect("a path"))
            .expect("the seeds' file"),
    )
    .expect("JSON");
    for (_, kinds) in seeds.as_object().expect("providers") {
        for (_, seed) in kinds.as_object().expect("a provider's seeds") {
            assert!(
                !file.to_string().contains(seed.as_str().expect("a seed")),
                "a seed is in harness.json"
            );
        }
    }
    assert_eq!(
        keys(&file["transport"]),
        ["address", "call", "host_name", "root"]
    );
    assert_eq!(keys(&file["control"]), ["processes", "program", "run"]);
    for caller in file["callers"].as_object().expect("the callers").values() {
        assert_eq!(keys(caller), ["chain", "key", "login"]);
    }

    // A call without a certificate reaches nothing; one with the regulator's certificate and no permission reaches
    // Core, which withholds the trail; the operator's, through the command line, is answered.
    let body = json!({ "role": "regulator", "permission": null });
    assert_eq!(deployment.https(None, "read_trail", &body), None);
    let (status, answer) = deployment
        .https(Some("regulator"), "read_trail", &body)
        .expect("the transport answered the regulator");
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer, json!({ "withheld": {} }));
    let operator = deployment.call(
        "operator",
        "read_trail",
        &json!({ "role": "operator", "permission": null }),
    );
    assert!(operator.answered, "{} {}", operator.body, operator.said);

    // Every peer was the transport.
    let peers = deployment.peers();
    assert!(peers.len() >= 3);
    assert!(
        peers.iter().all(|p| *p == deployment.transport),
        "the harness connected to {peers:?}, not {} alone",
        deployment.transport
    );
}
