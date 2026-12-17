//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order accepted after the core host
//! restarts, and then delivered, as the core host's own `joined.rs` does in process up to the acceptance.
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
    // The order is told as it was, by the key its customer gave it: the first order's, not a retry's. After a kill the
    // platform holds the reserve's release again until it is confirmed (`ready`), so until the core host's ticks have
    // taken the confirmation the order can't proceed right now, and is told so (`REQ-ORD-18`); once the route passes it
    // is told accepted, and then delivered, as its one deposit closes (`REQ-ORD-33`: the reserve's ledger is the
    // operator's public wallet node, so the deposit into the private bank rail can close). It is never told anything
    // else, and never another order.
    reserve.ready();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut seen_accepted = false;
    loop {
        let told = reserve.customer("told", &serde_json::json!({ "key": key }));
        assert_eq!(told.1["order"], order.as_str(), "{told:?}");
        match (
            told.1["status"]["status"].as_str(),
            told.1["status"]["class"].as_str(),
        ) {
            (Some("delivered"), _) => break,
            (Some("accepted"), _) => seen_accepted = true,
            (Some("cant_proceed"), Some("no_route_right_now")) if !seen_accepted => {}
            other => panic!("told {other:?}: {told:?}"),
        }
        assert!(
            std::time::Instant::now() < until,
            "the order is not told delivered once the reserve is back: {told:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}
