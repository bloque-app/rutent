//! The core host's children killed one at a time on the deployment (`T-032-02`): a VOS replica, and a provider's
//! process, each in the core host's process group, ended alone by the supervisor's `kill-replica` and `kill-provider`
//! while the core host runs on. Runs against a deployment that is up on VOS (`RUTENT_STANDALONE`), and fails without
//! one.

use rutent_deployment_bdd::Deployment;

/// A replica killed while the core host runs is gone alone: the core host runs on, on the other two replicas, which
/// are a majority, and takes a call; the core host started again runs the replica again on its own data, and the
/// trail holds what was written before and while it was gone. A provider's process can't be killed yet: the
/// platform admits no release, so none runs (`T-030-16`), and `kill-provider` says so rather than signal anything.
// verifies: REQ-OPS-3
#[test]
fn replica_killed_alone_on_the_deployment_leaves_the_core_host_on_the_other_two() {
    let deployment = Deployment::from_env();
    deployment.up();
    assert_eq!(deployment.running_nodes(), vec![1, 2, 3]);
    let permission = deployment.grant_the_trail();
    deployment.set_the_fee(500);
    let before = deployment.read_the_trail(&permission);
    let core_host = || -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(&deployment.controlled("status", &[]))
            .expect("JSON")["core-host"]
            .clone()
    };
    let leader = core_host();
    assert!(leader.is_u64(), "the core host runs: {leader}");

    deployment.controlled("kill-replica", &["3", "--signal", "KILL"]);
    assert_eq!(
        deployment.running_nodes(),
        vec![1, 2],
        "replica 3 runs after its kill, or another went with it"
    );
    assert_eq!(core_host(), leader, "the core host went with its replica");
    deployment.set_the_fee(600);
    let degraded = deployment.read_the_trail(&permission);
    assert!(
        degraded.len() > before.len() && degraded.starts_with(&before),
        "the core host on two replicas took no call"
    );
    let again = deployment.control("kill-replica", &["3"]);
    assert_eq!(
        again.status.code(),
        Some(1),
        "a replica that doesn't run was killed again"
    );
    assert!(String::from_utf8_lossy(&again.stderr).contains("replica 3 isn't running"));

    let provider = deployment.control("kill-provider", &[]);
    assert_eq!(
        provider.status.code(),
        Some(1),
        "a provider's process was killed where none runs"
    );
    assert!(String::from_utf8_lossy(&provider.stderr).contains("no provider's process runs"));

    deployment.controlled("restart", &["core-host"]);
    assert_eq!(deployment.running_nodes(), vec![1, 2, 3]);
    let after = deployment.read_the_trail(&permission);
    assert!(
        after.starts_with(&degraded),
        "the trail changed under the replica's kill and the restart"
    );
}
