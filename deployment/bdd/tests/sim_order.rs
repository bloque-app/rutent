//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order accepted after the core host
//! restarts, as the core host's own `joined.rs` does in process.
//!
//! The simulated reserve's ledger is the operator's public node, as a FIXTURE of registers alone (no wallet module of the
//! operator's), and the test run's one simulated network is the ledger's (`sim-reserve-settled-ledger`), whose reader the run adds
//! after it is up (`add-network`), listing its spelling of the reserve's asset. The router quotes the route and the guard
//! passes it (`REQ-ORD-33`, `REQ-CAT-22`), the order is accepted, and the reserve's guest records each movement on the
//! ledger's network through the sim chain's TLS ingest (`{ledger}.chain.example`, mapped by the run's test profile), which
//! the reader reads: the closing settles on that public record and the customer is told `delivered`, on the real core-host
//! binary and across a restart. The in-process equivalent is `conformance/scenarios/tests/settled_route.rs`.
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
fn customers_order_on_the_simulated_reserve_is_quoted_accepted_and_delivered_over_the_transport_across_a_restart()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve-settled");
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
    // 2. Then accepted while the withdrawal moves and the sim chain's record catches up, and then delivered, with its
    //    evidence, within the bound: the reserve's guest recorded each movement on its ledger's network through the
    //    chain's TLS ingest, the reader the run added reads it there, and the closing settles on that public record.
    //    Anything else fails at once.
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        // The platform holds a killed host's releases until the operator confirms them: confirmed again each time round, so
        // a hold the first confirmation didn't reach can't be what keeps the withdrawal from being handed to the module (a
        // confirmation of nothing held is refused and no matter).
        let _ = reserve.confirm(&["1.0.0"]);
        let (status, told) = told();
        match (status.0.as_deref(), status.1.as_deref()) {
            (Some("delivered"), _) => {
                assert!(
                    told.1["status"]["evidence"].is_string(),
                    "delivered with its evidence: {told:?}"
                );
                break;
            }
            (Some("accepted"), None) => {}
            other => panic!(
                "an accepted order is told only accepted until delivered: {other:?}: {told:?}"
            ),
        }
        if Instant::now() >= until {
            // Where the order stood, as the trail holds it: the last entries that name it, whole enough to read.
            let permission = deployment.grant_the_trail();
            let trail = deployment.read_the_trail(&permission);
            // The order's own entries, and the last of the whole trail beside them (an outbound call's record names its
            // transaction, not the order).
            let short = |e: &serde_json::Value| -> String {
                e["entry"].to_string().chars().take(500).collect()
            };
            let about: Vec<String> = trail
                .iter()
                .filter(|e| e["entry"].to_string().contains(&order))
                .filter(|e| !e["entry"].to_string().contains("check_read"))
                .map(short)
                .collect();
            let last: Vec<String> = trail
                .iter()
                .filter(|e| {
                    let text = e["entry"].to_string();
                    !text.contains("check_read") && !text.contains("confirm_releases")
                })
                .rev()
                .take(25)
                .map(short)
                .collect();
            panic!(
                "the order was not delivered in 90 s (the closing's evidence on the ledger's network): {told:?}\nthe trail about it: {about:#?}\nthe last of the trail: {last:#?}"
            );
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
