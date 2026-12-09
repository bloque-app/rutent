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
    std::fs::read_to_string(&path)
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

/// The executable process `pid` runs, read through `/proc`, and its bytes; `None` where the process is gone, which a
/// process listed a moment ago may be by the time it is read (its `/proc` entry is then missing, and every way of reading
/// it fails). A process that made itself undumpable (the reader host does, so no process of its user reads its memory) has
/// its `/proc` entries owned by root: they are read through `sudo -n`, never skipped. A process that is still there and
/// can't be read fails the test.
fn executable(pid: u32) -> Option<(PathBuf, Vec<u8>)> {
    let exe = format!("/proc/{pid}/exe");
    let gone = || !std::path::Path::new(&format!("/proc/{pid}")).exists();
    match (std::fs::read_link(&exe), std::fs::read(&exe)) {
        (Ok(path), Ok(bytes)) => Some((path, bytes)),
        _ if gone() => None,
        _ => {
            let sudo = |args: &[&str]| -> Option<Vec<u8>> {
                let out = std::process::Command::new("sudo")
                    .arg("-n")
                    .args(args)
                    .output()
                    .unwrap_or_else(|e| panic!("sudo: {e}"));
                if !out.status.success() && gone() {
                    return None;
                }
                assert!(
                    out.status.success(),
                    "{exe} can't be read, even through sudo: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                Some(out.stdout)
            };
            let path = String::from_utf8(sudo(&["readlink", &exe])?).expect("a path");
            Some((PathBuf::from(path.trim()), sudo(&["cat", &exe])?))
        }
    }
}

/// The stand-ins a run may run besides the release binaries, each one's SHA-256 by the process it runs under and its
/// path, from the manifest `make --sim-reader` wrote from the files it hashed (`RUN/stand-ins.json`; the engineer's
/// ruling of 2026-12-08); none on a run without one. A run that holds one must be a test-profile run.
fn stand_ins(deployment: &Deployment) -> BTreeMap<(String, PathBuf), String> {
    let Ok(bytes) = std::fs::read(deployment.run().join("stand-ins.json")) else {
        return BTreeMap::new();
    };
    let profile: Value = serde_json::from_slice(
        &std::fs::read(deployment.run().join("reader-host.json")).expect("reader-host.json"),
    )
    .expect("JSON");
    assert_eq!(
        profile["profile"], "test",
        "a production-profile run holds a stand-ins manifest"
    );
    let manifest: Value = serde_json::from_slice(&bytes).expect("stand-ins.json is JSON");
    assert_eq!(manifest["profile"], "test", "{manifest}");
    manifest["stand_ins"]
        .as_array()
        .expect("its stand-ins")
        .iter()
        .map(|s| {
            let text = |key: &str| s[key].as_str().expect("a field").to_owned();
            (
                (text("process"), PathBuf::from(text("path"))),
                text("sha256"),
            )
        })
        .collect()
}

/// Every process the deployment runs is a release binary: each live process of each process group the supervisor
/// started, the core host's state machine and its nodes included, runs an executable that the release manifest lists,
/// with the digest written when it was built (the host's `unshare`, the reader host's jail launcher, with them). The core
/// host and the reader host each lead their own group. The key
/// store is a development container that stands for the deployment's, and is no process of the supervisor's. On a
/// test-profile run, a stand-in its manifest lists under that process, at that path and with those bytes, is the one
/// other thing it may run (the sim chain, and the simulated reader under the reader host); the production deployment
/// beside it holds no stand-ins manifest.
// verifies: REQ-OPS-4
#[test]
fn deployments_processes_start_from_the_release_binaries_alone() {
    let deployment = Deployment::from_env();
    deployment.up();
    let stand_ins = stand_ins(&deployment);
    let production = Deployment::other_from_env();
    assert!(
        !production.run().join("stand-ins.json").exists(),
        "the production deployment holds a stand-ins manifest"
    );
    assert!(
        std::path::Path::new("/proc/self/exe").exists(),
        "this test reads each process's executable through /proc, which only Linux gives"
    );
    let release = manifest();
    assert!(!release.is_empty(), "the release manifest lists nothing");
    let live = deployment.live_processes();
    for leader in ["core-host", "reader-host"] {
        assert!(
            live.iter().any(|(name, _)| name == leader),
            "{leader} isn't running: {live:?}"
        );
    }
    for (name, pid) in &live {
        // A process that ended since the listing has nothing to check; one that runs is held to the manifest.
        let Some((path, bytes)) = executable(*pid) else {
            continue;
        };
        let path = path
            .to_string_lossy()
            .trim_end_matches(" (deleted)")
            .to_owned();
        let path = PathBuf::from(path);
        let built = release
            .get(&path)
            .or_else(|| stand_ins.get(&(name.clone(), path.clone())))
            .unwrap_or_else(|| {
                panic!(
                    "{name}'s process {pid} runs {}, which neither the release manifest nor the run's stand-ins list",
                    path.display()
                )
            });
        assert_eq!(
            &sha256(&bytes),
            built,
            "{name}'s process {pid} runs {} as other bytes than were built",
            path.display()
        );
    }
    let leads = |name: &str, binary: &str| {
        live.iter().any(|(n, pid)| {
            n == name
                && executable(*pid)
                    .is_some_and(|(path, _)| path.file_name().is_some_and(|f| f == binary))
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
    // `rutent-core-call` over the transport; and the outside checker's arguments (`T-033-06`), which the harness only passes
    // to the checker binary; (the networks' listings are `up`'s, from the run's list, and not the harness's).
    let file = &deployment.file;
    let keys =
        |v: &Value| -> Vec<String> { v.as_object().expect("an object").keys().cloned().collect() };
    assert_eq!(
        keys(file),
        [
            "callers",
            "checker",
            "control",
            "cutover",
            "deployment",
            "protocol_version",
            "publication",
            "sim_providers",
            "transport"
        ]
    );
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
    // And, on this CI run (`--sim-guests`, `T-030-02`), where the simulated providers' binaries are and each provider's
    // public statement key and manifest: the binaries are there, and no seed is in the file the harness is handed.
    assert_eq!(
        keys(&file["sim_providers"]),
        ["guests", "launch_origin", "providers"]
    );
    assert_eq!(
        keys(&file["sim_providers"]["launch_origin"]),
        ["address", "chain", "host", "key"]
    );
    let guests = std::path::Path::new(file["sim_providers"]["guests"].as_str().expect("a path"));
    for binary in [
        "sim-reserve-sandboxed.wasm",
        "sim-exchange-sandboxed.wasm",
        "sim-outside.wasm",
        "launch-stub-sandboxed.wasm",
        "launch-stub-outside.wasm",
    ] {
        assert!(
            guests.join(binary).exists(),
            "{} holds no {binary}",
            guests.display()
        );
    }
    let seeds: Value = serde_json::from_slice(
        &std::fs::read(deployment.run().join("secrets/sim-providers.json"))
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
