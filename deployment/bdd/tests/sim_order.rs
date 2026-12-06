//! An order on the simulated reserve's private rail through the deployment's transport (`T-030-02`, step 3): the
//! customer opens a session and an order, is quoted, accepts, and is told the order accepted after the core host
//! restarts, as the core host's own `joined.rs` does in process.
//!
//! It runs after `sim_join` (`sim_order` sorts after it), which leaves the reserve granted, admitted and accepted on
//! the run, and before `stores_scan`. Fails without a run made with `--sim-guests` and that file's test run first.

use rutent_deployment_bdd::Deployment;

const AMOUNT: &str = "100000";

// verifies: REQ-OPS-4, NFR-6
#[test]
fn customers_order_on_the_simulated_reserve_is_quoted_and_accepted_over_the_transport_and_told_after_a_restart()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");

    // The core host was killed and restarted by the tests before this one: the platform holds the reserve's release
    // until the operator confirms it, and nothing of the reserve runs till then.
    let confirmed = reserve.confirm(&["1.0.0"]);
    assert!(
        confirmed["done"].is_string() || confirmed["done"].is_object(),
        "the confirmation: {confirmed}"
    );
    let session = reserve.customer("open_session", &reserve.session("session-1"));
    assert_eq!(
        (session.0, session.1["answer"].as_str()),
        (200, Some("opened")),
        "{session:?}"
    );
    // The confirmed module starts, and the snapshot holds its tuples, on the core host's own ticks: an order told no
    // route right now is tried again as a new one, each under a key of its own, for half a minute.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut tries = 0;
    let (key, order, quoted) = loop {
        tries += 1;
        let key = format!("client-order-{tries}");
        let opened = reserve.customer("open", &reserve.order(&key, "session-1", AMOUNT));
        assert_eq!(
            (opened.0, opened.1["told"].as_str()),
            (200, Some("exists")),
            "{opened:?}"
        );
        let order = opened.1["order"].as_str().expect("an order").to_owned();
        let quoted = reserve.customer("quote", &serde_json::json!({ "order": order }));
        assert_eq!(quoted.0, 200, "{quoted:?}");
        if quoted.1["status"]["status"] == "quoted" || std::time::Instant::now() > until {
            break (key, order, quoted);
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    };
    if quoted.1["status"]["status"] != "quoted" {
        // The refusal in the trail carries no reason: the calls the trail holds since the reserve joined, and what the
        // core host and the provider processes said, may.
        let permission = deployment.grant_the_trail();
        let calls: Vec<String> = deployment
            .read_the_trail(&permission)
            .iter()
            .map(|entry| {
                let what = &entry["entry"]["what"];
                format!("{} {}", what["call"], what["statement"])
            })
            .collect();
        let said = |name: &str| {
            let text = std::fs::read_to_string(deployment.run().join("logs").join(name))
                .unwrap_or_default();
            let from = text.len().saturating_sub(4_000);
            let from = (from..text.len())
                .find(|i| text.is_char_boundary(*i))
                .unwrap_or(0);
            text[from..].to_owned()
        };
        panic!(
            "not quoted after {tries} orders: {quoted:?}\nthe trail's calls: {calls:#?}\ncore-host.log: {}",
            said("core-host.log")
        );
    }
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
    let told = reserve.customer("told", &serde_json::json!({ "key": key }));
    assert_eq!(told.1["order"], order.as_str(), "{told:?}");
    assert_eq!(told.1["status"]["status"], "accepted", "{told:?}");
}
