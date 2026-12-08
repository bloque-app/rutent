//! A network added to the running deployment after its first start (`PROV-ADMIT` (2)-(3)): `rutent-standalone
//! add-network` writes the reader's entry with a statement key the run makes, puts the key in the key store, restarts
//! the reader host and asks Core, as the operator, to list the network. The network added here is an EVM network whose
//! RPC pool never resolves, as the listed run's own (`networks.rs`), so its reader never starts: Core's listing is
//! carried out and says so (`DEC-28`). Before it, the same reader with an identity no reader host takes is refused, and
//! the run comes back as it was (#603's review). Nothing outside the run is reached.
//!
//! It runs after every other test file (`with_network_added` sorts last), as it leaves the test deployment with one more
//! reader, which never starts.

use std::path::Path;

use rutent_deployment_bdd::Deployment;
use serde_json::{Value, json};

// verifies: REQ-CAT-22, DEC-28
#[test]
fn a_network_added_after_the_first_start_is_listed_by_core_with_its_readers_standing() {
    let deployment = Deployment::from_env();
    deployment.up();
    // The release's EVM reader, beside the release's client the harness is handed.
    let call = deployment.file["transport"]["call"]
        .as_str()
        .expect("the client's path");
    let reader = Path::new(call)
        .with_file_name("rutent-evm-reader")
        .to_string_lossy()
        .into_owned();
    let entry = json!({
        "name": "evm-added-reader",
        "network": "evm-added",
        "version": "0.1.0",
        "identity": { "kind": "chain_id", "id": "434343" },
        "trust": {
            "rule": "rpc_pool",
            "quorum": 2,
            "endpoints": ["https://rpc-a.added.invalid", "https://rpc-b.added.invalid"],
        },
        "program": reader,
        "args": ["--confirmations", "2"],
    });
    let path = std::env::temp_dir().join(format!("evm-added-{}.json", std::process::id()));
    let add = |entry: &Value| {
        std::fs::write(&path, entry.to_string()).expect("the reader's entry");
        let out = deployment.control("add-network", &[path.to_str().expect("a path")]);
        let _ = std::fs::remove_file(&path);
        out
    };
    let state = || {
        let read = |name: &str| std::fs::read(deployment.run().join(name)).ok();
        (
            read("reader-host.json"),
            read("secrets/reader-seeds.json"),
            read("networks.added"),
        )
    };

    // First, refused: an identity no reader host takes (a chain id of 0). The run stops after it wrote the reader's
    // entry, its seed and its key, and puts all three back, the reader host on its old configuration; the key it made
    // is gone from the key store.
    let before = state();
    let mut malformed = entry.clone();
    malformed["identity"]["id"] = json!("0");
    let out = add(&malformed);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "a chain id of 0 was added");
    assert!(said.contains("rolled back"), "{said}");
    assert_eq!(
        state(),
        before,
        "a refused add left the run changed: {said}"
    );
    let key = said
        .split_once("rolled back:")
        .and_then(|(_, undone)| undone.split("key ").nth(1))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the rolled-back key named");
    assert_eq!(
        as_reader_host(
            &deployment,
            &format!("/v1/secret/data/rutent/readers/keys/evm-added-reader/{key}")
        ),
        404,
        "the rolled-back key is still in the key store"
    );
    assert!(
        deployment.controlled("status", &[]).contains("reader-host"),
        "the reader host's status"
    );

    // Then the same reader and network, added.
    let out = add(&entry);
    assert!(
        out.status.success(),
        "add-network: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let told: Value = serde_json::from_slice(&out.stdout).expect("what Core told");
    assert_eq!(told["network"], "evm-added", "{told}");
    assert_eq!(
        told["done"]["standing"], "not_started",
        "its pool never resolves: {told}"
    );
    // The run keeps what Core told, and the reader host runs on its new configuration.
    let added: Vec<Value> = serde_json::from_slice(
        &std::fs::read(deployment.run().join("networks.added")).expect("networks.added"),
    )
    .expect("JSON");
    assert_eq!(added.last(), Some(&told));
    // Its key is in the key store, where the reader host reads it (the control for the 404 above).
    let config: Value = serde_json::from_slice(
        &std::fs::read(deployment.run().join("reader-host.json")).expect("reader-host.json"),
    )
    .expect("JSON");
    let key = config["readers"]
        .as_array()
        .and_then(|r| r.iter().find(|r| r["name"] == "evm-added-reader"))
        .and_then(|r| r["statement_key"].as_str())
        .expect("the added reader's statement key")
        .to_owned();
    assert_eq!(
        as_reader_host(
            &deployment,
            &format!("/v1/secret/data/rutent/readers/keys/evm-added-reader/{key}")
        ),
        200,
        "the added reader's key isn't in the key store"
    );
    assert!(
        deployment.controlled("status", &[]).contains("reader-host"),
        "the reader host's status"
    );
    // A second add of the same network is refused, and changes nothing.
    let before = state();
    let again = add(&entry);
    assert!(!again.status.success(), "the same network added twice");
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("already has"),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(state(), before, "a refused second add changed the run");
}

/// What the key store answers a GET of `target` with the reader host's token: its status alone.
fn as_reader_host(deployment: &Deployment, target: &str) -> u16 {
    deployment
        .controlled("key-store-as-reader-host", &["GET", target])
        .trim()
        .parse()
        .expect("a status")
}
