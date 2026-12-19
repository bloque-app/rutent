//! `T-030-05`'s restore drill, run against the standalone deployment (`T-030-02`): the core host's volume is lost, the
//! log, the evidence store and the checkpoint store are restored from their copies by the release
//! `rutent-core-host restore`, and the host started again. Runs against a deployment that is up
//! (`RUTENT_STANDALONE`), and fails without one.

use std::time::Duration;

use rutent_deployment_bdd::Deployment;

/// How long the deployment's schedule (a checkpoint every 5 s) may take to publish one.
const A_CHECKPOINT: Duration = Duration::from_secs(30);

/// The drill: entries logged over the transport and read back with their receipts, a checkpoint published over them,
/// the core host killed outright and its volume lost. Started on the empty volume, the host is refused (its copies
/// hold what its stores don't) and its transport never listens. Restored by the release binary and started again, it
/// reads back every receipt it gave before, as the first entries of the trail, and the publication point holds every
/// checkpoint and opening as it was.
// verifies: NFR-6, INV-7, REQ-AUD-1
#[test]
fn log_and_checkpoints_restored_on_the_deployment_from_their_copies_keep_every_receipt_and_the_publication_point()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let permission = deployment.grant_the_trail();
    deployment.set_the_fee(300);
    deployment.set_the_fee(400);
    let before = deployment.read_the_trail(&permission);
    // A checkpoint published after the read, so it covers every entry above; the host is killed at once, seconds
    // before the next is due.
    deployment.a_checkpoint_after(&deployment.checkpoints(), A_CHECKPOINT);
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    // What is published is the finished checkpoints and openings. A `*.part` is a write the kill cut off: it was never
    // published, and the host that starts again completes it from the checkpoint it hands out again (at least once;
    // `Publication::publish`, `write_once` in `stores.rs`, which truncates the part and renames it only once it holds
    // the whole checkpoint), so it is no more part of the map than a file that was never there.
    let published: std::collections::BTreeMap<_, _> = deployment
        .publication()
        .into_iter()
        .filter(|(path, _)| path.extension().is_none_or(|e| e != "part"))
        .collect();

    deployment.controlled("lose-volume", &[]);
    let refused = deployment.control("start", &["core-host"]);
    assert!(
        !refused.status.success(),
        "a core host started on an empty volume beside its full copies"
    );
    assert!(!deployment.transport_listens());

    deployment.controlled("restore", &[]);
    deployment.controlled("start", &["core-host"]);
    let after = deployment.read_the_trail(&permission);
    assert!(
        after.len() > before.len(),
        "{} entries after, {} before",
        after.len(),
        before.len()
    );
    assert_eq!(
        after[..before.len()],
        before[..],
        "every entry and receipt read before the loss, in its place"
    );
    let now = deployment.publication();
    for (path, bytes) in &published {
        assert_eq!(
            now.get(path),
            Some(bytes),
            "{} at the publication point changed",
            path.display()
        );
    }
}

/// A copy of the log tampered with, a record altered or the first removed, is restored as it is, since the restore
/// checks nothing itself; the core host started on it is refused (the log's own checks, or the checkpointer's over
/// the checkpoints already published), and its transport never listens. The copy put back, the drill restores and
/// starts the host again.
// verifies: REQ-AUD-1, INV-6
#[test]
fn tampered_copy_of_the_log_restores_but_the_core_host_refuses_to_start_and_its_transport_never_listens()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    deployment.set_the_fee(500);
    deployment.set_the_fee(600);
    deployment.a_checkpoint_after(&deployment.checkpoints(), A_CHECKPOINT);
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);

    for how in ["alter", "remove"] {
        deployment.controlled("lose-volume", &[]);
        deployment.controlled("tamper-copy", &[how]);
        deployment.controlled("restore", &[]);
        let refused = deployment.control("start", &["core-host"]);
        assert!(
            !refused.status.success(),
            "{how}: the core host started on a tampered log"
        );
        assert!(
            !deployment.transport_listens(),
            "{how}: the transport listens"
        );
        deployment.controlled("untamper-copy", &[]);
    }

    deployment.controlled("lose-volume", &[]);
    deployment.controlled("restore", &[]);
    deployment.controlled("start", &["core-host"]);
    let permission = deployment.grant_the_trail();
    assert!(!deployment.read_the_trail(&permission).is_empty());
}

/// A core host refused after its state machine started (the checkpointer's refusal of a log whose first record was
/// removed comes after the state machine opens) leaves nothing it started running: the next start, on the restored
/// log, reattaches the state machine to its cluster, comes up, and answers (the row reviewer's M1 on #389: a node
/// left holding its store made that start fail).
// verifies: NFR-6, REQ-OPS-4
#[test]
fn core_host_refused_after_its_state_machine_started_leaves_nothing_running_and_the_next_start_comes_up_and_answers()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    deployment.set_the_fee(700);
    deployment.a_checkpoint_after(&deployment.checkpoints(), A_CHECKPOINT);
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);

    deployment.controlled("lose-volume", &[]);
    deployment.controlled("tamper-copy", &["remove"]);
    deployment.controlled("restore", &[]);
    let refused = deployment.control("start", &["core-host"]);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success(),
        "the core host started on a tampered log"
    );
    assert!(
        said.contains("Checkpoints("),
        "refused by the checkpointer, after the state machine opened: {said}"
    );
    assert!(!deployment.transport_listens());
    deployment.controlled("untamper-copy", &[]);

    deployment.controlled("lose-volume", &[]);
    deployment.controlled("restore", &[]);
    deployment.controlled("start", &["core-host"]);
    let permission = deployment.grant_the_trail();
    assert!(!deployment.read_the_trail(&permission).is_empty());
}
