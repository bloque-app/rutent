//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order delivered, and told it delivered
//! still after the core host is killed and restarts.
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
//! kill of the core host and won't begin a segment at a provider whose release is held (an order accepted in that
//! window has its withdrawal refused and failed), so it holds whether or not a kill came before it. Fails without a run made with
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
    // The reserve's release confirmed where an earlier test's kill left it held: the platform won't begin a segment at a
    // provider whose release is held, and an order accepted before the confirmation has its withdrawal refused and failed.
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

    // What the order is told, by the key its customer gave it (the first order's, never another).
    let told = || {
        let told = reserve.customer("told", &serde_json::json!({ "key": key }));
        assert_eq!(told.1["order"], order.as_str(), "{told:?}");
        let status = told.1["status"]["status"].as_str().map(str::to_owned);
        (status, told)
    };
    // Accepted while the withdrawal moves and the sim chain's record catches up, and then delivered, with its evidence,
    // within the bound: the reserve's guest recorded each movement on its ledger's network through the chain's TLS
    // ingest, the reader the run added reads it there, and the closing settles on that public record. Anything else
    // fails at once.
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        let (status, told) = told();
        match status.as_deref() {
            Some("delivered") => {
                assert!(
                    told.1["status"]["evidence"].is_string(),
                    "delivered with its evidence: {told:?}"
                );
                break;
            }
            Some("accepted") => {}
            other => panic!(
                "an accepted order is told only accepted until delivered: {other:?}: {told:?}"
            ),
        }
        if Instant::now() >= until {
            // Where the order stood, as the trail holds it.
            let permission = deployment.grant_the_trail();
            let trail = deployment.read_the_trail(&permission);
            let short = |e: &serde_json::Value| -> String {
                e["entry"].to_string().chars().take(500).collect()
            };
            let about: Vec<String> = trail
                .iter()
                .filter(|e| e["entry"].to_string().contains(&order))
                .filter(|e| !e["entry"].to_string().contains("check_read"))
                .map(short)
                .collect();
            panic!(
                "the order was not delivered in 90 s (the closing's evidence on the ledger's network): {told:?}\nthe trail about it: {about:#?}"
            );
        }
        std::thread::sleep(Duration::from_secs(1));
    }

    // Across a kill of the core host: the platform holds the reserve's release until the operator confirms it, and the
    // order, once the host is back, is told delivered still, with the same evidence.
    let (_, delivered) = told();
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back"
    );
    reserve.ready();
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let (status, again) = told();
        if status.as_deref() == Some("delivered") {
            assert_eq!(
                again.1["status"]["evidence"], delivered.1["status"]["evidence"],
                "the same evidence after a restart: {again:?}"
            );
            break;
        }
        assert!(
            Instant::now() < until,
            "not told delivered again 30 s after a restart: {again:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}
