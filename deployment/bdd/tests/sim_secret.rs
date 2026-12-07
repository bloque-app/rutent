//! The production proxy's secret uses reach the log, on the deployment (`T-030-02`, step 5; `T-030-01`'s test of that
//! name, which waited for an order that runs): an accepted order's operation has the reserve's module resolve its
//! credential by name, and the record of that use is in the log, read by the regulator's trail, naming the secret and
//! never its value (`stores_scan`, which runs after, searches every file of the run for the value: the credential is
//! among the run's `secrets/`).
//!
//! It runs after `sim_retry` and before `stores_scan`, on the reserve `sim_join` left in force. Fails without a run
//! made with `--sim-guests`.

use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;

// verifies: REQ-MDL-8
#[test]
fn secret_uses_of_the_production_proxy_reach_the_log() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");
    reserve.ready();
    let (_, order, digest) = reserve.quoted("client-order-secret", "session-secret", "100000");
    let accepted = reserve.accept_order(&order, &digest);
    assert_eq!(accepted.1["status"]["status"], "accepted", "{accepted:?}");

    // The order's operations run on the core host's own ticks: the use is in the log once one has resolved the
    // credential.
    let permission = deployment.grant_the_trail();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        let uses: Vec<String> = deployment
            .read_the_trail(&permission)
            .iter()
            .map(|entry| entry["entry"].to_string())
            .filter(|text| text.contains("secret_use") && text.contains("api-key"))
            .collect();
        if !uses.is_empty() {
            assert!(
                uses.iter().all(|u| u.contains("sim-reserve")),
                "a secret use of another provider: {uses:?}"
            );
            return;
        }
        assert!(
            Instant::now() < until,
            "no secret use in the trail 90 s after the acceptance"
        );
        std::thread::sleep(Duration::from_secs(5));
    }
}
