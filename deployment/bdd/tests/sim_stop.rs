//! A stop of the core host is a clean close (`CLEAN-STOP`, `T-013-11`): the platform holds a provider's releases only
//! after an unclean end. A `TERM` (what a supervisor sends at every deploy and reboot) lets the core host finish the call
//! or tick in flight and drop, so its platform's record ends `Closed`, and the next start holds nothing: the simulated
//! reserve quotes with no `confirm_releases`. A `KILL` is still an unclean end, held by design until the operator
//! confirms.
//!
//! It runs after `sim_join` (the reserve joined) and `sim_retry`, and leaves the reserve confirmed. Fails without a run
//! made with `--sim-guests`.

use rutent_deployment_bdd::Deployment;

// verifies: NFR-6
#[test]
fn core_host_stopped_by_term_starts_again_holding_nothing_and_by_kill_holds_until_confirmed() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve-settled");
    reserve.ready();
    reserve.quoted("client-order-stop-before", "session-stop", "100000");

    // A TERM: the core host ends of itself (the supervisor's kill waits for it), and starts again holding nothing.
    deployment.controlled("kill", &["core-host", "--signal", "TERM"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back"
    );
    // No confirmation: quoted as before the stop.
    reserve.quoted("client-order-stop-term", "session-stop-term", "100000");

    // A KILL: an unclean end, so the reserve's release is held at the next start until the operator confirms it.
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back"
    );
    // Held: an order is told no route right now until the operator confirms (#604's review).
    let session = reserve.customer("open_session", &reserve.session("session-stop-held"));
    assert_eq!(session.0, 200, "{session:?}");
    let opened = reserve.customer(
        "open",
        &reserve.order("client-order-stop-held", "session-stop-held", "100000"),
    );
    assert_eq!(opened.0, 200, "{opened:?}");
    let order = opened.1["order"].as_str().expect("an order").to_owned();
    let held = reserve.customer("quote", &serde_json::json!({ "order": order }));
    assert_eq!(
        (
            held.1["status"]["status"].as_str(),
            held.1["status"]["class"].as_str()
        ),
        (Some("cant_proceed"), Some("no_route_right_now")),
        "after a KILL the reserve's release is held: {held:?}"
    );
    let confirmed = reserve.confirm(&["1.0.0"]);
    assert!(
        confirmed["done"].is_object() || confirmed["done"].is_string(),
        "after a KILL the release is held, and the confirmation is carried out: {confirmed}"
    );
    reserve.quoted("client-order-stop-kill", "session-stop-kill", "100000");
}
