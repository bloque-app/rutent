//! An accepted order is run to the reserve's withdrawal on the deployment (`T-030-02`, the public-rail order): the sim
//! reserve's network is listed with a reader (a sim chain, test profile only), so Core's route guard admits the order,
//! hands the reserve its withdrawal, and the module's outside part resolves its credential at the production proxy, which
//! records each use (`REQ-MDL-8`).
//!
//! It runs after `sim_retry` (`sim_run` sorts after it) and before `stores_scan`, on the reserve `sim_join` left in
//! force, and waits on Core's own ticks. Fails without a run made with `--sim-guests --sim-reader --sim-chain`.

use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;
use serde_json::Value;

/// How long Core's ticks are given to run the order: the first tick hands the withdrawal over, the next carry it on.
const WITHIN: Duration = Duration::from_secs(180);

// verifies: REQ-MDL-8, REQ-ORD-40
#[test]
fn accepted_order_on_a_listed_network_reaches_the_reserves_withdrawal_and_its_credential_use_is_recorded()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");
    reserve.ready();
    let (_, order, digest) = reserve.quoted("client-order-run", "session-run", "100000");
    let accepted = reserve.accept_order(&order, &digest);
    assert_eq!(accepted.1["status"]["status"], "accepted", "{accepted:?}");
    let permission = deployment.grant_the_trail();

    // What the trail holds, read until the order's withdrawal has been handed over and the credential used.
    let withdrawn = |entry: &Value| {
        let text = entry["entry"].to_string();
        entry["entry"]["what"]["call"] == "effect"
            && text.contains(&order)
            && text.contains("move_value")
    };
    // A use of the credential the reserve's outside part resolves by name: a secret, for an outside operation, resolved.
    let credential_used = |entry: &Value| {
        entry["entry"]["what"]["call"] == "secret_use"
            && entry["entry"]["what"]["operation"].is_string()
            && entry["entry"]["what"]["outcome"]
                .to_string()
                .contains("resolved")
    };
    let until = Instant::now() + WITHIN;
    let mut trail = deployment.read_the_trail(&permission);
    while !(trail.iter().any(withdrawn) && trail.iter().any(credential_used)) {
        assert!(
            Instant::now() < until,
            "Core never handed the withdrawal over and used the credential: the guard's refusals about the order: {:?}; kinds: {:?}",
            trail
                .iter()
                .filter(|e| e["entry"].to_string().contains(&order))
                .filter(|e| e["entry"]["what"]["call"] == "order_refusal")
                .collect::<Vec<_>>(),
            trail
                .iter()
                .map(|e| e["entry"]["what"]["call"].to_string())
                .collect::<std::collections::BTreeSet<_>>()
        );
        std::thread::sleep(Duration::from_secs(5));
        trail = deployment.read_the_trail(&permission);
    }

    // A provider's own process runs in a cgroup of its own, bounded in memory, cpu and processes (`T-030-10` (1), `NFR-3`),
    // which F-030's notes held as not reached while no provider ran: the withdrawal is handed to the reserve's process
    // now. A process of the core host's group that is in no cgroup of the host's own leaf (`host`) is a provider's; each such cgroup names its three bounds.
    let live = deployment.live_processes();
    let providers: std::collections::BTreeSet<std::path::PathBuf> = live
        .iter()
        .filter(|(name, _)| name == "core-host")
        .map(|(_, pid)| cgroup_of(*pid))
        .filter(|cgroup| cgroup.file_name().is_none_or(|leaf| leaf != "host"))
        .collect();
    assert!(
        !providers.is_empty(),
        "no process of the core host's group runs in a cgroup apart from the host's own: {live:?}"
    );
    for cgroup in &providers {
        for bound in ["memory.max", "cpu.max", "pids.max"] {
            let value = std::fs::read_to_string(cgroup.join(bound))
                .unwrap_or_else(|e| panic!("{}: {e}", cgroup.join(bound).display()));
            assert!(
                !value.trim().starts_with("max"),
                "{} is unbounded ({bound} {})",
                cgroup.display(),
                value.trim()
            );
        }
    }

    // The guard admitted it: no refusal of the order is the last word about it, and the use is recorded without a value.
    let used: Vec<&Value> = trail.iter().filter(|e| credential_used(e)).collect();
    assert!(!used.is_empty());
    let secrets = std::fs::read_to_string(deployment.run().join("secrets/sim-providers.json"))
        .expect("the run's secrets");
    let secrets: Value = serde_json::from_str(&secrets).expect("JSON");
    for entry in &trail {
        let text = entry.to_string();
        for (_, provider) in secrets.as_object().expect("the providers").iter() {
            let credential = provider["credential"].as_str().expect("a credential");
            assert!(
                !text.contains(credential),
                "the trail holds a credential: {text}"
            );
        }
    }
}

/// The cgroup v2 directory `pid` is in, by `/proc/PID/cgroup`, on the usual mount.
fn cgroup_of(pid: u32) -> std::path::PathBuf {
    let text =
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).expect("the process's cgroup");
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .expect("a cgroup v2 line");
    std::path::PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/'))
}
