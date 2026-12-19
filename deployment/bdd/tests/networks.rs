//! The network list on the deployment (`T-030-11`, `REQ-CAT-22`, `DEC-28`, `REQ-PRT-1`): a run made with
//! `--networks deployment/networks/test.json` lists each network of that list at its first start, by a decided
//! `list_public_network` through Core's transport, and no other. Runs against its own deployment, the listed run
//! (`RUTENT_STANDALONE_LISTED`), which the job makes beside the test deployment's and production's: the test deployment
//! stays unlisted, since a listed network whose reader never starts writes `reader-not-started` to the log at each start,
//! and the restart test holds the log byte for byte. Fails without it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rutent_deployment_bdd::Deployment;
use serde_json::Value;

fn listed_run() -> Deployment {
    let run = std::env::var_os("RUTENT_STANDALONE_LISTED").expect(
        "RUTENT_STANDALONE_LISTED names no run: this test runs against a deployment made with --networks \
         (deployment/standalone/README.md)",
    );
    Deployment::at(Path::new(&run))
}

/// The networks the checked-in list names, by name.
fn list_names(file: &str) -> BTreeSet<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../networks")
        .join(file);
    let list: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("the list")).expect("JSON");
    list["networks"]
        .as_array()
        .expect("networks")
        .iter()
        .map(|n| n["network"].as_str().expect("a name").to_owned())
        .collect()
}

// verifies: REQ-CAT-22, DEC-28
#[test]
fn deployment_lists_exactly_the_networks_its_list_names_each_through_a_decided_listing() {
    let deployment = listed_run();
    deployment.up();
    let names = list_names("test.json");
    assert!(!names.is_empty());
    // What the first start told of each listing, the run's own record: exactly the list's networks, each carried out.
    let told: Vec<Value> = serde_json::from_slice(
        &std::fs::read(deployment.run().join("networks.listed")).expect("the run is marked listed"),
    )
    .expect("what Core told");
    let listed: BTreeSet<String> = told
        .iter()
        .map(|t| t["network"].as_str().expect("a network").to_owned())
        .collect();
    assert_eq!(listed, names, "the networks listed are the list's, no more");
    assert_eq!(told.len(), names.len(), "each network once");

    // The log holds each as a decided listing, and none of another network: a network of production's list, or one the
    // test list defers, was never listed.
    let permission = deployment.grant_the_trail();
    let trail = deployment.read_the_trail(&permission);
    let listings: Vec<String> = trail
        .iter()
        .map(|e| e["entry"].to_string())
        .filter(|text| text.contains("list_public_network"))
        .collect();
    for name in &names {
        assert!(
            listings
                .iter()
                .any(|text| text.contains(&format!("\"{name}\""))),
            "the trail holds no decided listing of {name}"
        );
    }
    for other in list_names("production.json")
        .iter()
        .chain(["sim-reserve-settled-ledger".to_owned()].iter())
    {
        assert!(
            !listings
                .iter()
                .any(|text| text.contains(&format!("\"{other}\""))),
            "the trail holds a listing of {other}, which the list doesn't name"
        );
    }
}

// verifies: DEC-28
#[test]
fn network_whose_reader_fails_its_start_up_check_stays_unlisted_as_started() {
    let deployment = listed_run();
    deployment.up();
    let told: Vec<Value> = serde_json::from_slice(
        &std::fs::read(deployment.run().join("networks.listed")).expect("the run is marked listed"),
    )
    .expect("what Core told");
    // The test list's EVM network reads a pool that never resolves, so its reader never starts: Core's listing is
    // carried out, and says the reader isn't started.
    let evm = told
        .iter()
        .find(|t| t["network"] == "evm-test")
        .expect("the EVM network is on the list");
    assert_eq!(evm["done"]["standing"], "not_started", "{evm}");
}
