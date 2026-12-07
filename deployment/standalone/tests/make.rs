//! What `rutent-standalone make` writes, read back from the run's files.

use std::path::{Path, PathBuf};

use rutent_standalone::make::make;
use rutent_standalone::run::{Plan, Ports, Run, StateMachine};
use serde_json::Value;

/// Every file under `dir`, with its text.
fn files(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(&at).expect("the directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else {
                let text =
                    String::from_utf8_lossy(&std::fs::read(&path).expect("the file")).into_owned();
                found.push((path, text));
            }
        }
    }
    found
}

/// A run made in a fresh directory, listing T-031-03's EVM reader or not.
fn made(name: &str, listed_evm_reader: bool, cgroup: Option<&str>, sim: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rutent-standalone-make-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let run = Run::at(&dir).expect("the run");
    make(
        &run,
        &Plan {
            name: "rutent-standalone".to_owned(),
            bin: dir.join("bin"),
            state_machine: StateMachine::PurposeBuilt,
            ports: Ports {
                transport: 18_440,
                reader: 18_441,
                key_store: 18_442,
            },
            key_store_image: "key-store:0@sha256:00".to_owned(),
            key_store_container: "rutent-standalone-key-store-test".to_owned(),
            listed_evm_reader,
            cgroup: cgroup.map(PathBuf::from),
            sim_guests: sim.map(PathBuf::from),
        },
    )
    .expect("made");
    dir
}

/// A run made without `--listed-reader invalid-evm-pool` lists no reader, and writes no `.invalid` endpoint anywhere:
/// the EVM reader at a pool that never resolves is a CI run's alone (`T-030-07`, the engineer's condition of
/// 2026-12-04). One made with it writes the reader in the reader host's configuration and the listing in the harness's
/// file, and its statement key's seed only under the run's secrets.
// verifies: DEC-28
#[test]
fn make_without_the_ci_switch_writes_no_invalid_endpoint() {
    let plain = made("plain", false, None, None);
    for (path, text) in files(&plain) {
        assert!(
            !text.contains(".invalid"),
            "{} names a .invalid endpoint",
            path.display()
        );
    }
    assert!(!plain.join("secrets/reader-seeds.json").exists());
    let reader_host: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plain.join("reader-host.json")).unwrap()).unwrap();
    assert_eq!(reader_host["readers"], serde_json::json!([]));

    let listed = made("listed", true, None, None);
    let holding: Vec<PathBuf> = files(&listed)
        .into_iter()
        .filter(|(_, text)| text.contains(".invalid"))
        .map(|(path, _)| path.strip_prefix(&listed).unwrap().to_path_buf())
        .collect();
    let mut holding: Vec<String> = holding.iter().map(|p| p.display().to_string()).collect();
    holding.sort();
    assert_eq!(holding, ["harness.json", "reader-host.json"]);
    assert!(listed.join("secrets/reader-seeds.json").exists());
    let _ = std::fs::remove_dir_all(plain);
    let _ = std::fs::remove_dir_all(listed);
}

/// A run made with `--cgroup DIR` writes the core host's settings with that subtree, at the platform's default bounds
/// (the settings' defaults), and one made without writes `"none"` (`T-030-10`).
// verifies: NFR-3
#[test]
fn make_names_the_delegated_cgroup_in_the_core_hosts_settings() {
    let settings = |dir: &PathBuf| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join("settings.json")).expect("the settings"))
            .expect("JSON")
    };
    let bounded = made(
        "cgroup",
        false,
        Some("/sys/fs/cgroup/rutent-test-run"),
        None,
    );
    assert_eq!(
        settings(&bounded)["platform"]["cgroup"],
        serde_json::json!({ "root": "/sys/fs/cgroup/rutent-test-run" })
    );
    let unbounded = made("no-cgroup", false, None, None);
    assert_eq!(
        settings(&unbounded)["platform"]["cgroup"],
        serde_json::json!("none")
    );
}

/// A run made with `--sim-guests DIR` lets the simulated reserve and exchange join (`T-030-02`): the proxy holds a role
/// for their modules and names each as its provider, the settings name the role's token and give the operator the
/// permissions a release's acceptance needs, and the seeds sit under the run's
/// secrets with the harness handed their file, each statement key's public half and the binaries' directory. A run made
/// without it holds none of that.
// verifies: REQ-OPS-4
#[test]
fn make_with_sim_guests_lets_the_simulated_providers_join() {
    let json = |dir: &PathBuf, file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join(file)).expect(file)).expect("JSON")
    };
    let joined = made("sim", false, None, Some("/guests"));
    let proxy = json(&joined, "proxy.json");
    assert_eq!(proxy["roles"]["providers"]["keys"], "rutent/providers/keys");
    assert_eq!(proxy["providers"]["sim-reserve"], "providers");
    assert_eq!(proxy["providers"]["sim-join-exchange"], "providers");
    let settings = json(&joined, "settings.json");
    assert!(settings["platform"]["tokens"]["providers"].is_string());
    let permissions = settings["registers"]["permissions"].to_string();
    assert!(
        permissions.contains("change:accept_module"),
        "{permissions}"
    );
    // The accounts come with `register-sim-providers`, not with the first start: a register that holds them has the
    // core host read their balances before any provider is admitted.
    assert_eq!(
        settings["registers"]["publisher_accounts"],
        serde_json::json!([])
    );
    rutent_standalone::make::register_sim_providers(&Run::at(&joined).expect("the run"))
        .expect("registered");
    assert_eq!(
        json(&joined, "settings.json")["registers"]["publisher_accounts"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    // The customer's and the beneficiary's accounts come with them, and the customer is a caller from the start.
    assert_eq!(
        json(&joined, "settings.json")["registers"]["accounts"],
        serde_json::json!({ "acct-1": "customer-party", "dest-acct": "beneficiary-party" })
    );
    let harness = json(&joined, "harness.json");
    assert!(harness["callers"]["customer"]["login"] == "customer-login");
    assert_eq!(harness["sim_providers"]["guests"], "/guests");
    for provider in ["sim-reserve", "sim-join-exchange"] {
        assert!(harness["sim_providers"]["providers"][provider]["statement_key"].is_string());
        let seeds = json(&joined, "secrets/sim-providers.json");
        assert!(
            seeds[provider]["advertising"].is_string() && seeds[provider]["statement"].is_string()
        );
    }
    let seeds = json(&joined, "secrets/sim-providers.json");
    for provider in ["sim-reserve", "sim-join-exchange"] {
        for kind in ["advertising", "statement"] {
            let seed = seeds[provider][kind].as_str().expect("a seed");
            assert!(
                !harness.to_string().contains(seed),
                "a seed is in harness.json"
            );
        }
    }

    let plain = made("no-sim", false, None, None);
    assert_eq!(json(&plain, "proxy.json")["roles"], serde_json::json!({}));
    assert_eq!(
        json(&plain, "settings.json")["platform"]["tokens"],
        serde_json::json!({})
    );
    assert!(json(&plain, "harness.json").get("sim_providers").is_none());
    assert!(!plain.join("secrets/sim-providers.json").exists());
}

/// The appointed checker is handed what `audit-check` needs and nothing of the run's secrets (`T-033-06`): the release
/// binary, the log's copy off the core host, the checkpoints' public key, the log's name and the schedule the core host's
/// settings name, so the checker's arguments are the host's own; and no seed is in the file.
// verifies: REQ-AUD-10
#[test]
fn the_harness_hands_the_checker_the_log_copy_the_public_key_and_the_schedule() {
    let dir = made("checker", false, None, None);
    let json = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join(file)).expect("the file")).expect("JSON")
    };
    let harness = json("harness.json");
    let settings = json("settings.json");
    let checker = &harness["checker"];
    assert!(
        checker["program"]
            .as_str()
            .is_some_and(|p| p.ends_with("bin/audit-check")),
        "{checker}"
    );
    assert_eq!(checker["history"], settings["log"]["copy"]);
    assert_eq!(checker["log"], settings["log"]["name"]);
    assert_eq!(checker["first"], settings["checkpoints"]["first"]);
    assert_eq!(
        checker["every_seconds"],
        settings["checkpoints"]["every_seconds"]
    );
    assert!(
        checker["key"].as_str().is_some_and(|k| !k.is_empty()),
        "{checker}"
    );
    // The checker's tool is the checker's, never a process of the deployment: neither the supervisor's list nor the
    // processes the harness is told it may control name it, so a later edit cannot quietly start it inside the run.
    assert!(
        rutent_standalone::run::PROCESSES
            .iter()
            .all(|process| !process.contains("audit-check")),
        "audit-check is among the run's managed processes"
    );
    let named: Vec<&str> = harness["control"]["processes"]
        .as_array()
        .expect("the harness's processes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        named.iter().all(|p| !p.contains("audit-check")),
        "{named:?}"
    );
    let seeds = json("secrets/seeds.json");
    for (_, seed) in seeds.as_object().expect("the seeds") {
        let seed = seed.as_str().expect("a seed");
        assert!(
            !harness.to_string().contains(seed),
            "a seed is in harness.json"
        );
    }
}
