//! The core host killed and started again on the deployment (`T-030-02`, the engineer's ruling of 2026-12-03): the
//! supervisor clears nothing, and the host rebuilds its state from the log. Runs against a deployment that is up
//! (`RUTENT_STANDALONE`), and fails without one.

use std::collections::BTreeMap;

use rutent_deployment_bdd::Deployment;
use serde_json::Value;

/// The core host, killed outright and started again through the supervisor, leaves the log's store and its copy, and
/// the evidence store and its copy, byte for byte as they were, and rebuilds its state from them: the trail read
/// after the restart is the trail read before, each entry with its receipt, followed by the second read's own record
/// alone; and the host answers. On VOS, its state machine's server reattaches to the cluster under `RUN/stm`, which
/// the supervisor never clears, and is fed the log again.
///
/// Its precondition: every listed network's reader has started. Core reports one that hasn't again at each start, with a
/// raise it appends to the log, so with such a reader the restart rightly leaves a longer log.
// verifies: NFR-6, REQ-OPS-4
#[test]
fn core_host_restarted_rebuilds_its_state_from_the_log_and_leaves_the_log_and_its_copies_unchanged()
{
    let deployment = Deployment::from_env();
    deployment.up();
    let permission = deployment.grant_the_trail();
    deployment.set_the_fee(100);
    deployment.set_the_fee(200);
    let before = deployment.read_the_trail(&permission);
    every_reader_started(&deployment, &before);

    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    let down = deployment.digest();
    for store in ["host/log.jsonl", "copies/log.jsonl"] {
        assert!(down[store].is_string(), "{store} holds nothing: {down}");
    }

    deployment.controlled("restart", &["core-host"]);
    assert_eq!(
        deployment.digest(),
        down,
        "the restart left the log, its copy, the evidence store and its copy as they were"
    );

    let after = deployment.read_the_trail(&permission);
    assert_eq!(
        after.len(),
        before.len() + 1,
        "the second read's own record, and nothing else, follows"
    );
    assert_eq!(
        after[..before.len()],
        before[..],
        "every entry and receipt read before the restart"
    );
    assert_eq!(
        after[before.len()]["entry"]["what"]["call"],
        "check_read",
        "{}",
        after[before.len()]
    );
}

/// Fails where `trail` leaves a network's reader not started, naming each, the reason its raise gives and what the core
/// host last said of asking it again, which holds the reader's own mismatch.
fn every_reader_started(deployment: &Deployment, trail: &[Value]) {
    let mut not_started = BTreeMap::new();
    for entry in trail {
        let difference = &entry["entry"]["what"]["raise"]["difference"];
        let Some(network) = difference["network"].as_str() else {
            continue;
        };
        match difference["kind"].as_str() {
            Some("reader_not_started") => {
                not_started.insert(network.to_owned(), difference["why"].clone());
            }
            Some("reader_started") => {
                not_started.remove(network);
            }
            _ => {}
        }
    }
    if not_started.is_empty() {
        return;
    }
    let log = deployment.controlled("log", &["core-host"]);
    let readers: Vec<String> = not_started
        .iter()
        .map(|(network, why)| {
            let asked = format!("the core host asked {network}'s reader again");
            let said = log.lines().rev().find(|line| line.starts_with(&asked));
            format!(
                "{network}'s reader did not start ({why}); {}",
                said.unwrap_or("the core host has not asked it again yet")
            )
        })
        .collect();
    panic!(
        "the precondition: every reader started before the kill\n{}",
        readers.join("\n")
    );
}
