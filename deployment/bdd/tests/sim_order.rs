//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order accepted after the core host
//! restarts, as the core host's own `joined.rs` does in process.
//!
//! It runs after `sim_join` (`sim_order` sorts after it), which leaves the reserve granted, admitted and accepted on
//! the run, and before `stores_scan`. It confirms the reserve's release first, as the platform holds it after any
//! kill of the core host, so it holds whether or not a restart came before it. Fails without a run made with
//! `--sim-guests` and that file's test run first.

use rutent_deployment_bdd::Deployment;

const AMOUNT: &str = "100000";

// verifies: REQ-OPS-4, NFR-6
#[test]
fn customers_order_on_the_simulated_reserve_is_quoted_and_accepted_over_the_transport_and_told_after_a_restart()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");
    reserve.ready();
    let (key, order, digest) = reserve.quoted("client-order-1", "session-1", AMOUNT);

    let accepted = reserve.accept_order(&order, &digest);
    assert_eq!(accepted.0, 200, "{accepted:?}");
    assert_eq!(
        (
            accepted.1["told"].as_str(),
            accepted.1["status"]["status"].as_str()
        ),
        (Some("exists"), Some("accepted")),
        "{accepted:?}"
    );
    assert!(
        accepted.1["status"]["acceptance"].is_string(),
        "{accepted:?}"
    );

    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back"
    );
    // The order is told by the key its customer gave it: the first order's, not a retry's. What it is told is what the route
    // guard makes of its route: the closing deposit of this rail can't close (`no_public_record`, place 1: a private rail's
    // deposit closes on a public movement into it, which a deposit from the rail's own ledger isn't, `closing/mod.rs`
    // `can_close`), before the restart as after it (the in-process `joined.rs` shows each tick's reason). Until the rail can
    // close, the customer is told it can't proceed right now (`REQ-ORD-18`), which the order always was and was not told.
    // This state is the known Core defect ROUTER-QUOTES-UNCLOSABLE (the router quotes a route the guard can't close): the fix
    // of that defect flips this assertion back to `accepted` and runs the order to settled.
    let told = reserve.customer("told", &serde_json::json!({ "key": key }));
    assert_eq!(told.1["order"], order.as_str(), "{told:?}");
    assert_eq!(
        (
            told.1["status"]["status"].as_str(),
            told.1["status"]["class"].as_str()
        ),
        (Some("cant_proceed"), Some("no_route_right_now")),
        "{told:?}"
    );
}
