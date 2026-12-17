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

/// What an order is told: its status and, for a status that has one, its class.
type Told = (Option<String>, Option<String>);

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
    // The order is told as it was, by the key its customer gave it: the first order's, not a retry's, and never another
    // order. Each step has its own bound, and any status but the one the step allows fails at once.
    //
    // 1. The release confirmation: after a kill the platform holds the reserve's release (and the operator's wallet's) until
    //    it is confirmed (`ready`), so until the core host's ticks have taken the confirmation the order can't proceed right
    //    now, and is told so (`REQ-ORD-18`). Only this, and only for a few seconds.
    // 2. Then accepted: the route is one the guard passes, so nothing else may be told.
    // 3. Then, until delivered, only accepted: the withdrawal lands in the operator's wallet at the ledger and the closing
    //    deposit leaves it into the private rail (`REQ-ORD-33`). A route the guard can't close is told `cant_proceed` here,
    //    and fails the test at that answer, not at a timeout.
    reserve.ready();
    let told_now = || {
        let told = reserve.customer("told", &serde_json::json!({ "key": key }));
        assert_eq!(told.1["order"], order.as_str(), "{told:?}");
        let status = (
            told.1["status"]["status"].as_str().map(str::to_owned),
            told.1["status"]["class"].as_str().map(str::to_owned),
        );
        (status, told)
    };
    let step = |what: &str, seconds: u64, allowed: &dyn Fn(&Told) -> Option<bool>| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        loop {
            let (status, told) = told_now();
            match allowed(&status) {
                Some(true) => return,
                Some(false) => {}
                None => panic!("{what}: told {status:?}: {told:?}"),
            }
            assert!(
                std::time::Instant::now() < until,
                "{what}: not done in {seconds} s: {told:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    };
    step("the release's confirmation", 10, &|(status, class)| match (
        status.as_deref(),
        class.as_deref(),
    ) {
        (Some("accepted"), _) => Some(true),
        (Some("cant_proceed"), Some("no_route_right_now")) => Some(false),
        _ => None,
    });
    let (status, told) = told_now();
    assert_eq!(status.0.as_deref(), Some("accepted"), "{told:?}");
    step(
        "the order to delivered",
        60,
        &|(status, _)| match status.as_deref() {
            Some("delivered") => Some(true),
            Some("accepted") => Some(false),
            _ => None,
        },
    );
}
