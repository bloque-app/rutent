//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order accepted after the core host
//! restarts, as the core host's own `joined.rs` does in process.
//!
//! It runs after `sim_join` (`sim_order` sorts after it), which leaves the reserve granted, admitted and accepted on
//! the run, and before `stores_scan`. Fails without a run made with `--sim-guests` and that file's test run first.

use rutent_deployment_bdd::Deployment;

const AMOUNT: &str = "100000";

// verifies: REQ-OPS-4, REQ-QTE-1
#[test]
fn customers_order_on_the_simulated_reserve_is_quoted_and_accepted_over_the_transport_and_told_after_a_restart()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");

    let session = reserve.customer("open_session", &reserve.session("session-1"));
    assert_eq!(
        (session.0, session.1["answer"].as_str()),
        (200, Some("opened")),
        "{session:?}"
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
    let order = opened.1["order"].as_str().expect("an order").to_owned();
    let quoted = reserve.customer("quote", &serde_json::json!({ "order": order }));
    assert_eq!(quoted.0, 200, "{quoted:?}");
    assert_eq!(quoted.1["status"]["status"], "quoted", "{quoted:?}");
    let digest = quoted.1["status"]["digest"].clone();
    assert!(digest.is_object(), "{quoted:?}");

    let accepted = reserve.customer(
        "accept",
        &serde_json::json!({ "order": order, "quote": digest }),
    );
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
    let told = reserve.customer("told", &serde_json::json!({ "key": "client-order-1" }));
    assert_eq!(told.1["order"], order.as_str(), "{told:?}");
    assert_eq!(told.1["status"]["status"], "accepted", "{told:?}");
}
