//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order and asks for a quote, after the core host restarts, as the core host's own
//! `joined.rs` does in process. The simulated reserve's ledger is its publisher's private node, so the closing deposit
//! into its private bank rail leaves a node that is no public node and could never close (`REQ-ORD-33`): the router
//! never quotes that route, and the customer is told it can't proceed right now (`REQ-ORD-18`).
//!
//! This is the true state of the simulation today, not the end of it: a settled simulated order needs a route the guard
//! can close and a public network whose record Core can read, which the simulation doesn't have yet. SIM-SETTLED-ROUTE
//! adds both, and flips this test to quoted, accepted and delivered.
//!
//! It runs after `sim_join` (`sim_order` sorts after it), which leaves the reserve granted, admitted and accepted on
//! the run, and before `stores_scan`. It confirms the reserve's release first, as the platform holds it after any
//! kill of the core host. Fails without a run made with `--sim-guests` and that file's test run first.

use rutent_deployment_bdd::Deployment;

const AMOUNT: &str = "100000";

// verifies: REQ-OPS-4, REQ-ORD-33
#[test]
fn customers_order_on_the_simulated_reserve_is_not_quoted_and_told_no_route_right_now_over_the_transport()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");

    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back"
    );
    reserve.ready();

    let opened = reserve.customer("open_session", &reserve.session("session-1"));
    assert_eq!(
        (opened.0, opened.1["answer"].as_str()),
        (200, Some("opened")),
        "{opened:?}"
    );
    let opened = reserve.customer(
        "open",
        &reserve.order("client-order-1", "session-1", AMOUNT),
    );
    assert_eq!(
        (opened.0, opened.1["told"].as_str()),
        (200, Some("exists")),
        "{opened:?}"
    );
    let order = opened.1["order"].as_str().expect("an order");
    // The route's closing deposit can't close, so the router quotes nothing: the customer is told it can't proceed right
    // now. Nothing else is an answer: not a quote, and no other status.
    let quoted = reserve.customer("quote", &serde_json::json!({ "order": order }));
    assert_eq!(quoted.0, 200, "{quoted:?}");
    assert_eq!(
        (
            quoted.1["status"]["status"].as_str(),
            quoted.1["status"]["class"].as_str()
        ),
        (Some("cant_proceed"), Some("no_route_right_now")),
        "{quoted:?}"
    );
}
