//! The deployment's live calls and settings (`T-030-14`): the operator's settings the deployment starts with, set
//! through the operator's decided command and rebuilt from the log after the first start, and Core's reapply after the
//! deployment's own catalogue edits.

mod support;

use rutent_contracts::core_internal::{Action, Entry, OperatorSetting, Role, What};
use rutent_core_host::{CoreHost, StartRefused};
use serde_json::{Value, json};
use support::Deployment;

/// An exchange tuple's slippage limit, as the settings write it.
fn limit(max_bps: u16) -> Value {
    json!({
        "tuple": {
            "provider": "fx-desk",
            "from": { "node": "bank-ledger", "asset": { "id": "COP", "decimals": 2 } },
            "to": { "node": "bank-ledger", "asset": { "id": "USD", "decimals": 2 } },
        },
        "max_bps": max_bps,
    })
}

/// The public node the deployment's register holds an account at.
const NODE: &str = "evm-test-1";

/// `deployment` with a holding account at [`NODE`] in its register: the deployment's own catalogue edit, which lists
/// the node public whenever Core's catalogue is built.
fn with_a_holding_account(deployment: &mut Deployment) {
    deployment.settings["registers"]["holding_accounts"] = json!([{
        "node": NODE,
        "provider": "operator-wallet",
        "address": "0x00000000000000000000000000000000000000aa",
        "asset": "USD",
        "decimals": 6,
    }]);
}

/// Gives the operator's login the permission to set `kinds`.
fn may_set(deployment: &mut Deployment, kinds: &[&str]) {
    let permissions = deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the permissions");
    for kind in kinds {
        permissions
            .push(json!({ "acts": "operator-login", "permission": format!("setting:{kind}") }));
    }
}

/// Each `set_setting` effect the log holds, with the caller of the decision it rests on.
fn setting_effects(host: &CoreHost) -> Vec<(OperatorSetting, String, Role)> {
    let entries = host.log().entries().to_vec();
    entries
        .iter()
        .enumerate()
        .filter_map(|(at, (_, e))| {
            let Entry::Verified(v) = e else { return None };
            let What::Effect { action, decision } = &v.what else {
                return None;
            };
            let Action::ChangeCatalogue {
                setting: Some(setting),
                ..
            } = action
            else {
                return None;
            };
            let (acts, role) = entries[..at].iter().find_map(|(_, e)| match e {
                Entry::Verified(v) => match &v.what {
                    What::Decide {
                        decision: d,
                        request,
                    } if d == decision.decision() => {
                        Some((request.caller.acts.as_str().to_owned(), request.caller.role))
                    }
                    _ => None,
                },
                Entry::Stated(_) => None,
            })?;
            Some(((**setting).clone(), acts, role))
        })
        .collect()
}

/// The slippage limit the settings name for an exchange tuple is set at the first start through the operator's
/// decided command: policy permits it for the operator's login, the log holds the effect, and the bounds Core hands the
/// router carry it. Where policy doesn't permit it, the host doesn't start.
// verifies: REQ-QTE-9, REQ-AUZ-6
#[test]
fn slippage_limit_from_the_deployments_settings_is_set_through_a_permitted_decision_and_bounds_the_router()
 {
    let mut deployment = Deployment::new("live-slippage");
    deployment.settings["first_start"]["slippage_limits"] = json!([limit(50)]);

    // Without the permission, policy refuses, and the host doesn't start on settings policy didn't permit.
    let refused = CoreHost::start(&deployment.settings()).err();
    assert!(
        matches!(refused, Some(StartRefused::FirstStart(_))),
        "{refused:?}"
    );

    may_set(&mut deployment, &["slippage_limit"]);
    let host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let expected: rutent_contracts::router_api::SlippageLimit =
        serde_json::from_value(limit(50)).expect("a limit");
    let effects = setting_effects(&host);
    assert_eq!(effects.len(), 1, "{effects:?}");
    let (setting, acts, role) = &effects[0];
    assert_eq!(
        setting,
        &OperatorSetting::SlippageLimit {
            limit: expected.clone()
        }
    );
    assert_eq!(
        (acts.as_str(), *role),
        ("operator-login", Role::Operator),
        "the operator's login's permitted decision"
    );
    assert_eq!(
        host.bounds().slippage_limits,
        vec![expected.clone()],
        "the router's bounds carry the limit"
    );
    drop(host);

    // Started again: the log's limit bounds the router, and nothing is set a second time.
    let host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    assert_eq!(host.bounds().slippage_limits, vec![expected]);
    assert_eq!(setting_effects(&host).len(), 1, "not set again");
}

/// A public node's settings from the deployment's settings are set at the first start and rebuilt from the log at the
/// next: not set again, and where the operator changed them over the transport since, the operator's change stands
/// over the file's.
// verifies: REQ-AUZ-6, NFR-6
#[test]
fn public_node_settings_from_the_deployments_settings_survive_a_restart() {
    let mut deployment = Deployment::new("live-public-node");
    may_set(&mut deployment, &["public_node"]);
    deployment.settings["first_start"]["public_nodes"] =
        json!([{ "node": { "network": NODE }, "listed": true, "confirmations": 12 }]);
    let settings = deployment.settings();
    let listed = rutent_core_orch::settings::PublicNode {
        listed: true,
        confirmations: Some(12),
    };

    let host = CoreHost::start(&settings).expect("the first start");
    assert_eq!(host.operator_settings().public_node(NODE), Some(listed));
    assert!(host.catalogue().nodes().is_public(NODE));
    assert_eq!(setting_effects(&host).len(), 1);
    drop(host);

    // Started again on the same settings: rebuilt from the log, and nothing set a second time.
    let mut host = CoreHost::start(&settings).expect("the second start");
    assert_eq!(host.operator_settings().public_node(NODE), Some(listed));
    assert!(host.catalogue().nodes().is_public(NODE));
    assert_eq!(setting_effects(&host).len(), 1, "not set again");

    // The operator changes them over the transport's entry point; the next start keeps the operator's.
    let body = json!({
        "role": "operator",
        "setting": { "setting": "public_node", "node": { "network": NODE }, "listed": true, "confirmations": 30 },
    });
    let (status, answer) =
        host.answer("operator-login", "set_setting", body.to_string().as_bytes());
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&answer).expect("JSON");
    assert!(answer["done"].is_object(), "{answer}");
    drop(host);
    let host = CoreHost::start(&settings).expect("the third start");
    assert_eq!(
        host.operator_settings().public_node(NODE),
        Some(rutent_core_orch::settings::PublicNode {
            listed: true,
            confirmations: Some(30),
        }),
        "the log's setting stands over the file's"
    );
    assert_eq!(setting_effects(&host).len(), 2);
}

/// The deployment's own catalogue edit, its holding account listing the node public, is followed by Core's reapply of
/// the operator's settings: a node the operator took off the public list stays off it, at the first start and after a
/// restart, where the deployment lists it again before Core's settings are put back.
// verifies: NFR-6
#[test]
fn catalogue_edit_by_the_deployment_is_followed_by_cores_reapply() {
    // With no setting, the deployment's edit lists the node.
    let mut plain = Deployment::new("live-reapply-plain");
    with_a_holding_account(&mut plain);
    let host = CoreHost::start(&plain.settings()).expect("the host starts");
    assert!(host.catalogue().nodes().is_public(NODE));
    drop(host);

    let mut deployment = Deployment::new("live-reapply");
    with_a_holding_account(&mut deployment);
    may_set(&mut deployment, &["public_node"]);
    // The operator takes it off the public list.
    deployment.settings["first_start"]["public_nodes"] =
        json!([{ "node": { "network": NODE }, "listed": false }]);
    let settings = deployment.settings();
    let host = CoreHost::start(&settings).expect("the first start");
    assert!(!host.catalogue().nodes().is_public(NODE));
    drop(host);

    // Started again: the deployment lists the node again as Core's catalogue is built, and Core puts the operator's
    // setting back after it.
    let host = CoreHost::start(&settings).expect("the second start");
    assert!(
        !host.catalogue().nodes().is_public(NODE),
        "the operator's setting is put back after the deployment's edit"
    );
    assert_eq!(setting_effects(&host).len(), 1, "not set again");
}
