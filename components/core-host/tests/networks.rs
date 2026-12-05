//! A public network listed and delisted over the transport (`T-030-07`; the engineer's ruling of 2026-12-04): Core's own
//! command, `change_public_network`, under the permissions it already checks, and no new action, permission or shape.

mod support;

use rutent_contracts::core_internal::{Action, CatalogueChange, Entry, What};
use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::Deployment;

/// An EVM network's listing whose pool never resolves (RFC 2606's `.invalid`): its reader never starts, which these
/// tests don't need.
fn listed() -> Value {
    json!({
        "network": "evm-test",
        "listing": {
            "identity": { "kind": "chain_id", "id": "424242" },
            "endpoint": { "host_setting": "reader-host", "reader": "evm-reader" },
            "reader": {
                "ca": { "algorithm": "sha-256", "value": "00".repeat(32) },
                "subject_name": "reader-host.rutent.internal",
                "statement_key": "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr8",
            },
            "version": "0.1.0",
            "trust": {
                "rule": "rpc_pool",
                "quorum": 2,
                "endpoints": ["https://rpc-a.evm.invalid", "https://rpc-b.evm.invalid"],
            },
        },
    })
}

/// A call by `login` over the transport's entry point, answered as JSON.
fn call(host: &mut CoreHost, login: &str, call: &str, body: &Value) -> Value {
    let (status, answer) = host.answer(login, call, body.to_string().as_bytes());
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
    serde_json::from_slice(&answer).expect("JSON")
}

/// The listings and delistings the log holds as effects, in order.
fn changes(host: &CoreHost) -> Vec<CatalogueChange> {
    host.log()
        .entries()
        .iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(v) => match &v.what {
                What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            change,
                            public_network: Some(_),
                            ..
                        },
                    ..
                } => Some(*change),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// The deployment, its operator's login holding the listing's and the delisting's permissions.
fn deployment(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    let permissions = deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the permissions");
    for change in ["list_public_network", "delist_public_network"] {
        permissions
            .push(json!({ "acts": "operator-login", "permission": format!("change:{change}") }));
    }
    deployment
}

/// The operator lists a public network over the transport, and delists it: each decided by policy, its effect and
/// result recorded, the listed network standing as its reader's check leaves it (here, not started: its reader is
/// listed with another CA, at a pool that never resolves).
// verifies: DEC-28, REQ-ORD-39
#[test]
fn operator_lists_and_delists_a_public_network_over_the_transport() {
    let deployment = deployment("networks-list");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let operator = json!({ "role": "operator" });
    let mut list = operator.clone();
    list["network"] = listed();
    let listed_answer = call(&mut host, "operator-login", "list_public_network", &list);
    assert_eq!(
        listed_answer["done"]["standing"], "not_started",
        "{listed_answer}"
    );
    let mut delist = operator.clone();
    delist["network"] = json!({ "network": "evm-test" });
    let delisted = call(
        &mut host,
        "operator-login",
        "delist_public_network",
        &delist,
    );
    assert_eq!(delisted["done"]["standing"], "not_listed", "{delisted}");
    assert_eq!(
        changes(&host),
        [
            CatalogueChange::ListPublicNetwork,
            CatalogueChange::DelistPublicNetwork
        ]
    );
}

/// A caller without the listing's permission is refused by policy, and nothing is listed: no effect is recorded.
// verifies: DEC-28
#[test]
fn caller_without_the_permission_to_list_a_network_is_refused() {
    let deployment = Deployment::new("networks-refused");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let mut list = json!({ "role": "operator" });
    list["network"] = listed();
    let refused = call(&mut host, "operator-login", "list_public_network", &list);
    assert!(
        refused["not_done"]
            .as_str()
            .is_some_and(|why| why.contains("NotPermitted")),
        "{refused}"
    );
    assert!(changes(&host).is_empty(), "nothing recorded as an effect");
}

/// A listing survives the core host's restart: Core's reopening rebuilds it from the log, so the network the operator
/// listed before is delisted after the restart, and a second delisting is refused, for no listing names it.
// verifies: DEC-28, NFR-6
#[test]
fn listing_survives_the_core_hosts_restart() {
    let deployment = deployment("networks-restart");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    let mut list = json!({ "role": "operator" });
    list["network"] = listed();
    let listed_answer = call(&mut host, "operator-login", "list_public_network", &list);
    assert!(listed_answer["done"].is_object(), "{listed_answer}");
    let before = host.log().entries().len();
    drop(host);

    let mut host = CoreHost::start(&settings).expect("the second start");
    // A start with a listed network whose reader is not started raises it (`reader-not-started`), once per start:
    // that raise is the restart's one write, and a network not listed writes none (the deployment's restart test
    // holds the log byte for byte, on a run with nothing listed).
    assert_eq!(
        host.log().entries().len(),
        before + 1,
        "the restart's writes"
    );
    assert!(
        format!("{:?}", host.log().entries().last()).contains("ReaderNotStarted"),
        "the restart's write is the raise of the reader not started"
    );
    let mut delist = json!({ "role": "operator" });
    delist["network"] = json!({ "network": "evm-test" });
    let delisted = call(
        &mut host,
        "operator-login",
        "delist_public_network",
        &delist,
    );
    assert!(
        delisted["done"].is_object(),
        "listed still after the restart: {delisted}"
    );
    let again = call(
        &mut host,
        "operator-login",
        "delist_public_network",
        &delist,
    );
    assert!(
        again["not_done"]
            .as_str()
            .is_some_and(|why| why.contains("NeverListed")),
        "{again}"
    );
}
