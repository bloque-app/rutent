//! What `rutent-standalone make` writes, read back from the run's files.

use std::path::{Path, PathBuf};

use rutent_standalone::make::make;
use rutent_standalone::run::{Plan, Ports, Run, StateMachine};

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
fn made(name: &str, listed_evm_reader: bool, cgroup: Option<&str>) -> PathBuf {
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
    let plain = made("plain", false, None);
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

    let listed = made("listed", true, None);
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
    let bounded = made("cgroup", false, Some("/sys/fs/cgroup/rutent-test-run"));
    assert_eq!(
        settings(&bounded)["platform"]["cgroup"],
        serde_json::json!({ "root": "/sys/fs/cgroup/rutent-test-run" })
    );
    let unbounded = made("no-cgroup", false, None);
    assert_eq!(
        settings(&unbounded)["platform"]["cgroup"],
        serde_json::json!("none")
    );
}
