//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order accepted after the core host
//! restarts, as the core host's own `joined.rs` does in process.
//!
//! The simulated reserve's ledger is the operator's public node, as a FIXTURE of registers alone (no wallet module of the
//! operator's, no reader listed for the ledger): so the route is one the router quotes and the guard passes
//! (`REQ-ORD-33`), and the order is accepted and its withdrawal moves. It does NOT settle: closing reads the withdrawal's
//! evidence at the ledger, where no reader is listed, so on every tick the closing waits by evidence and the core host's log
//! says `grading order=… segment=… network=- asset=- by=evidence outcome=waits reason=reader_unreadable` (observed in CI's
//! run 50053936432; that line names no network, and the in-process run of the same shape names the ledger's: the reader
//! for `sim-reserve-ledger` is not listed). The customer is told `accepted` for as long as it does. SIM-SETTLED-ROUTE
//! gives the simulation a public network Core can read and flips this test to delivered. The private-ledger shape, which
//! the router never quotes, is proven in process (`joined.rs`).
//!
//! It runs after `sim_join` (`sim_order` sorts after it), which leaves the reserve granted, admitted and accepted on
//! the run, and before `stores_scan`. It confirms the reserve's release first, as the platform holds it after any
//! kill of the core host, so it holds whether or not a restart came before it. Fails without a run made with
//! `--sim-guests` and that file's test run first.

use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;

const AMOUNT: &str = "100000";

// verifies: REQ-OPS-4, NFR-6, REQ-ORD-33
#[test]
fn customers_order_on_the_simulated_reserve_is_quoted_and_accepted_over_the_transport_and_stays_accepted_after_a_restart()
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
    reserve.ready();

    // What the order is told, by the key its customer gave it (the first order's, never another), step by step, each step
    // bounded, and any other answer fails at once.
    let told = || {
        let told = reserve.customer("told", &serde_json::json!({ "key": key }));
        assert_eq!(told.1["order"], order.as_str(), "{told:?}");
        let status = (
            told.1["status"]["status"].as_str().map(str::to_owned),
            told.1["status"]["class"].as_str().map(str::to_owned),
        );
        (status, told)
    };
    // 1. The release's confirmation: after the kill the platform holds the reserve's release until it is confirmed, so until
    //    the core host's ticks have taken it the order can't proceed right now (`REQ-ORD-18`). Only this, for a few seconds.
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, told) = told();
        match (status.0.as_deref(), status.1.as_deref()) {
            (Some("accepted"), _) => break,
            (Some("cant_proceed"), Some("no_route_right_now")) => {}
            other => panic!("the release's confirmation: told {other:?}: {told:?}"),
        }
        assert!(
            Instant::now() < until,
            "the release's confirmation: not done in 10 s: {told:?}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    // 2. Then accepted, and only accepted, for the whole bound: the withdrawal moved and the closing waits on the ledger's
    //    evidence (`reason=reader_unreadable` in the core host's log: no reader is listed for the ledger), which no tick
    //    changes. Delivered, or anything else, fails at once.
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        let (status, told) = told();
        assert_eq!(
            (status.0.as_deref(), status.1.as_deref()),
            (Some("accepted"), None),
            "an accepted order waiting on the ledger's evidence: {told:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}
