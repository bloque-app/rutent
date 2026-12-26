//! Policy on the deployment (`T-032-02`, `AC-25`): a caller its transport authenticated is still asked of policy, and
//! policy's refusal is recorded. Runs against a deployment that is up (`RUTENT_STANDALONE`), and fails without one.

use rutent_deployment_bdd::Deployment;
use serde_json::{Value, json};

/// The operator's fee as a setting, asked in `role`.
fn the_fee(role: &str) -> Value {
    json!({
        "role": role,
        "setting": {
            "setting": "operator_fee",
            "formula": {
                "flat": "100",
                "proportional": { "numerator": "1", "denominator": "1000" },
                "maximum": "5000",
            },
        },
    })
}

/// A public node's listing, asked in the operator's role.
fn a_public_node() -> Value {
    json!({
        "role": "operator",
        "setting": { "setting": "public_node", "node": { "network": "evm-test-1" }, "listed": false },
    })
}

/// Core's answer was policy's refusal: Core was reached (the call answered) and the command not carried out for a
/// permission the caller doesn't hold.
fn refused_by_policy(deployment: &Deployment, caller: &str, body: &Value) {
    let answer = deployment.call(caller, "set_setting", body);
    assert!(
        answer.answered,
        "Core was reached: {} {}",
        answer.body, answer.said
    );
    let why = answer.body["not_done"]
        .as_str()
        .unwrap_or_else(|| panic!("carried out: {}", answer.body));
    assert!(why.contains("NotPermitted"), "policy refused it: {why}");
}

/// Two callers the deployment's transport authenticates, each by a certificate the run's CA issued and a login its
/// register lists in the role it states, are still asked of policy, and refused where it denies: the regulator's
/// examiner setting the operator's fee in the regulator's role, and the operator's own login setting a public node's
/// listing, which it holds no permission for. Core answers each, carries out neither, and the trail holds each
/// refused decision naming its caller, and no effect after either.
// verifies: AC-25, REQ-AUZ-1
#[test]
fn authenticated_caller_on_the_deployment_is_still_refused_where_policy_denies() {
    let deployment = Deployment::from_env();
    deployment.up();
    let permission = deployment.grant_the_trail();
    let seen = deployment.read_the_trail(&permission).len();

    refused_by_policy(&deployment, "regulator", &the_fee("regulator"));
    refused_by_policy(&deployment, "operator", &a_public_node());

    let trail = deployment.read_the_trail(&permission);
    let since: Vec<&Value> = trail[seen..].iter().map(|e| &e["entry"]).collect();
    let refused: Vec<&str> = since
        .iter()
        .filter(|e| e["what"]["call"] == "decide" && e["outcome"]["status"] == "refused")
        .map(|e| {
            e["what"]["request"]["caller"]["acts"]
                .as_str()
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(
        refused,
        [
            deployment.caller("regulator").login.as_str(),
            deployment.caller("operator").login.as_str()
        ],
        "each refusal is recorded, naming its caller: {since:#?}"
    );
    assert!(
        since.iter().all(|e| e["what"]["call"] != "effect"),
        "no effect follows a refusal: {since:#?}"
    );
}
