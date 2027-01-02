//! An order reopened before its acceptance is quoted again, on the deployment (`T-030-02`, step 3d; `T-030-01`'s test of
//! that name, which waited for a quote shown): the order's inputs are what the deployment's reserve needs of it. The
//! customer's order is quoted, the core host is killed and starts again on its log, and the same order is quoted
//! again; the same key with the order's inputs changed is another request, refused with the first order named.
//!
//! The in-process test (`core-orch`'s `intake.rs`) also reopens an order with a need a verifier answers; the deployment
//! has no verifier, so that half is not here. It runs after `sim_order` and before `sim_retry`. Fails without a run made
//! with `--sim-guests`.

use rutent_deployment_bdd::Deployment;

// verifies: NFR-6, REQ-ORD-19
#[test]
fn order_reopened_before_its_acceptance_is_quoted_again() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve-settled");
    reserve.ready();
    let (key, order, _) = reserve.quoted("client-order-reopen", "session-reopen", "100000");

    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back"
    );
    reserve.ready();

    let again = reserve.customer("quote", &serde_json::json!({ "order": order }));
    assert_eq!(again.0, 200, "{again:?}");
    assert_eq!(
        again.1["status"]["status"], "quoted",
        "the reopened order is quoted again: {again:?}"
    );

    let mut changed = reserve.order(&key, "session-reopen", "100000");
    changed["inputs"]["beneficiary.bank_account"] = serde_json::json!("another-account");
    let refused = reserve.customer("open", &changed);
    assert_eq!(
        refused.1,
        serde_json::json!({ "not_told": "conflicting", "order": order }),
        "{refused:?}"
    );
}
