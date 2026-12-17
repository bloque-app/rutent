//! A simulated provider joins the deployment over its transport (`T-030-02`, step 2; `PROV-ADMIT` (3)): the operator
//! grants the simulated reserve and takes its advertisement, admits its release and accepts it, as the core host's own
//! `joined.rs` does in process, through `rutent-standalone join-provider` and the manifest `make` wrote for it, as any
//! provider joins. Its statements are signed with its own advertising key by the supervisor, never by the harness.
//!
//! It runs after the other test files (`sim_join` sorts after `scenarios`), as it leaves a provider granted and a
//! release accepted on the run, which `stores_scan` then searches. Fails without a run made with `--sim-guests`.

use rutent_deployment_bdd::Deployment;

/// The trail's entries about the reserve's release 1.0.0 being accepted: by their content, as `done` carries the
/// change's debug text and no id the log holds.
fn acceptances(deployment: &Deployment, provider: &str) -> Vec<String> {
    let permission = deployment.grant_the_trail();
    deployment
        .read_the_trail(&permission)
        .iter()
        .map(|entry| entry["entry"].to_string())
        .filter(|text| {
            text.contains(provider)
                && text.contains("1.0.0")
                && text.to_lowercase().contains("accept")
        })
        .collect()
}

// verifies: REQ-OPS-4
#[test]
fn simulated_reserve_is_granted_admitted_and_accepted_over_the_transport_and_survives_a_restart() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");

    // The publishers' accounts at their ledger nodes go in the register, which the core host reads at its start: the
    // grant of a provider needs its publisher's account, and a run that held them from the first start would have the
    // host read their balances at every tick before any provider joined.
    deployment.controlled("register-sim-providers", &[]);
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't start with the accounts"
    );

    // The operator's own wallet at the reserves' ledger nodes, which hold the operator's public account there: its release
    // signed with the operator's key, admitted and accepted, so that the platform runs it and a withdrawal landing at the
    // ledger is made through it (`REQ-CAT-23`, `T-016-04`).
    let wallet = deployment.controlled("install-operator-wallet", &[]);
    let steps: Vec<serde_json::Value> = wallet
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect();
    assert!(
        steps.len() == 2
            && steps[0]["admit"]["done"].is_object()
            && steps[1]["accept"]["done"].is_string(),
        "the operator's wallet admitted and accepted: {wallet}"
    );

    let before = acceptances(&deployment, "sim-reserve").len();
    let told = reserve.join();
    assert!(told["grant"]["done"].is_object(), "the grant: {told}");
    assert!(
        told["advertise"]["done"]["listed"].is_object(),
        "the advertisement: {told}"
    );
    assert_eq!(
        told["floors"].as_array().map(Vec::len),
        Some(2),
        "an evidence floor on each of its two tuples: {told}"
    );
    assert!(told["admit"]["done"].is_object(), "the admission: {told}");
    assert!(told["accept"]["done"].is_string(), "the acceptance: {told}");
    let held = acceptances(&deployment, "sim-reserve");
    assert!(
        held.len() > before,
        "the acceptance isn't in the trail: {held:#?}"
    );

    // The core host starts again on the log that holds the grant, the advertisement, the admission and the acceptance:
    // every accepted release is admitted again at start (`T-030-16`), which fails the start if one can't be.
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    assert!(!deployment.transport_listens(), "the core host is down");
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't come back on a log holding an accepted release"
    );
    assert_eq!(
        acceptances(&deployment, "sim-reserve"),
        held,
        "the acceptance is not in the trail as it was before the restart"
    );
}
