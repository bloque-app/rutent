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
use serde_json::Value;

// verifies: REQ-MDL-8
#[test]
fn secret_uses_of_the_production_proxy_reach_the_log() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");
    reserve.ready();
    let (key, order, digest) = reserve.quoted("client-order-secret", "session-secret", "100000");
    let accepted = reserve.accept_order(&order, &digest);
    assert_eq!(accepted.1["status"]["status"], "accepted", "{accepted:?}");

    // The order's operations run on the core host's own ticks: the use is in the log once one has resolved the
    // credential.
    let permission = deployment.grant_the_trail();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        let trail = deployment.read_the_trail(&permission);
        let mut found = Vec::new();
        for entry in &trail {
            secret_uses(&entry["entry"], &mut found);
        }
        let resolved = |u: &&Value| {
            u["of"]["name"] == "api-key"
                && u["provider"] == "sim-reserve"
                && u["outcome"].to_string().contains("resolved")
        };
        if found.iter().any(resolved) {
            return;
        }
        if Instant::now() >= until {
            // What the trail holds, by kind, and what the order is told: which of "nothing asked for the secret" and
            // "the entries sit under a shape not walked here" this is.
            let mut kinds = std::collections::BTreeMap::<String, usize>::new();
            for entry in &trail {
                let what = &entry["entry"]["what"];
                let kind = [&what["call"], &what["kind"], &entry["entry"]["kind"]]
                    .iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join("/");
                *kinds.entry(kind).or_default() += 1;
            }
            let told = reserve.customer("told", &serde_json::json!({ "key": key }));
            panic!(
                "no resolved use of the reserve's api-key in the trail 90 s after the acceptance; the secret uses it held: {found:#?}; the trail's entries by kind: {kinds:#?}; the order is told: {told:?}"
            );
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Every secret use (`kind: secret_use`) anywhere in `value`.
fn secret_uses<'a>(value: &'a Value, found: &mut Vec<&'a Value>) {
    match value {
        Value::Object(object) => {
            if object.get("kind").is_some_and(|k| k == "secret_use") {
                found.push(value);
            }
            object.values().for_each(|v| secret_uses(v, found));
        }
        Value::Array(items) => items.iter().for_each(|v| secret_uses(v, found)),
        _ => {}
    }
}
