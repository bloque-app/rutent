//! The state machine's backup and restore on the deployment (`T-030-06` (2) and (3)). Runs against a deployment that
//! is up (`RUTENT_STANDALONE`), and fails without one.

use std::time::Duration;

use rutent_deployment_bdd::Deployment;

/// How long a test waits for the core host's next backup: two of the run's 30-second periods.
const A_BACKUP: Duration = Duration::from_secs(60);

/// The core host backs the state machine up at its period, each a halted export whose halt it measures; the whole
/// cluster lost, the latest backup is imported onto fresh nodes in its place (the directory it replaces kept, never
/// removed), and the core host started on it comes up, clears the restore's marker, runs its three replicas and
/// answers, the log as it was. With no order in the log, nothing is held; the orders a restore loses are held for the
/// operator (`core-host`'s and `core-orch`'s tests), and the order in flight comes with `T-030-16`.
// verifies: NFR-6, INV-7
#[test]
fn state_machine_backed_up_on_the_deployment_is_restored_onto_fresh_nodes_and_the_core_host_comes_up_on_it()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let permission = deployment.grant_the_trail();
    deployment.set_the_fee(500);
    let before = deployment.read_the_trail(&permission);
    let backup = deployment.a_backup_after(&deployment.backups(), A_BACKUP);
    let log = deployment.core_host_log();
    assert!(
        log.lines()
            .any(|l| l.contains(&backup) && l.contains("the state machine halted for")),
        "the backup and its halt, measured: {log}"
    );

    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    deployment.controlled("restore-stm", &[&backup]);
    let from = deployment.core_host_log().len();
    deployment.controlled("start", &["core-host"]);
    assert_eq!(
        deployment.running_nodes(),
        vec![1, 2, 3],
        "three fresh replicas, the spare a spare"
    );
    let said = deployment.core_host_log()[from..].to_owned();
    assert!(
        !said.contains("is held for the operator"),
        "nothing to hold: {said}"
    );
    let after = deployment.read_the_trail(&permission);
    assert!(
        after.starts_with(&before),
        "the log as it was, and on: {after:?}"
    );
}
