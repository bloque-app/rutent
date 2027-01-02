//! The state machine's three replicas and their hosts on the deployment (`T-030-06`). Runs against a deployment that
//! is up on VOS (`RUTENT_STANDALONE`), and fails without one.

use rutent_deployment_bdd::Deployment;

/// The replica-health signal a degraded cluster raises, as the state machine's server writes it.
const REPLICA_HEALTH: &str = "rutent-stm-vos-serve: signal: replica health: 2 of 3 replicas run; node 2's host failed its check";

/// A replica whose host fails `T-010-08`'s check starts no node: the core host started again with node 2's host
/// failing comes up on the other two replicas, which are a majority, and answers; node 2's process is never started,
/// and the replica-health signal names the node and why (the milestone reviewer's addition of 2026-12-04), so a
/// degraded cluster is never silent. Once the host passes again, the next start runs all three replicas, and the
/// spare stays a spare throughout.
// verifies: REQ-OPS-3
#[test]
fn replica_host_that_fails_the_host_check_starts_no_node() {
    let deployment = Deployment::from_env();
    deployment.up();
    assert_eq!(
        deployment.running_nodes(),
        vec![1, 2, 3],
        "the three replicas run, and the spare doesn't"
    );
    let permission = deployment.grant_the_trail();
    deployment.set_the_fee(300);
    let before = deployment.read_the_trail(&permission);

    deployment.controlled("fail-host", &["2"]);
    let log_from = deployment.core_host_log().len();
    deployment.controlled("restart", &["core-host"]);
    assert_eq!(
        deployment.running_nodes(),
        vec![1, 3],
        "node 2 started on a host that failed its check"
    );
    let said = deployment.core_host_log()[log_from..].to_owned();
    assert!(
        said.contains(REPLICA_HEALTH) && said.contains("the harness failed it"),
        "the degraded cluster said nothing of it: {said}"
    );
    deployment.set_the_fee(400);
    let degraded = deployment.read_the_trail(&permission);
    assert!(
        degraded.len() > before.len(),
        "the core host on two replicas took no call"
    );

    deployment.controlled("heal-host", &[]);
    let log_from = deployment.core_host_log().len();
    deployment.controlled("restart", &["core-host"]);
    assert_eq!(deployment.running_nodes(), vec![1, 2, 3]);
    assert!(
        !deployment.core_host_log()[log_from..].contains("replica health"),
        "a healthy cluster raised the replica-health signal"
    );
    let after = deployment.read_the_trail(&permission);
    assert!(
        after.starts_with(&degraded),
        "the trail changed under the restarts"
    );
}
