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

/// A Substrate network's listing whose reader is a light client at a host the deployment gave no address: its reader
/// never starts, which these tests don't need.
fn listed_by_its_genesis_hash() -> Value {
    json!({
        "network": "kreivo-test",
        "listing": {
            "identity": { "kind": "genesis_hash", "hash": format!("0x{}", "c7".repeat(32)) },
            "endpoint": { "host_setting": "reader-host", "reader": "kreivo-reader" },
            "reader": {
                "ca": { "algorithm": "sha-256", "value": "00".repeat(32) },
                "subject_name": "reader-host.rutent.internal",
                "statement_key": "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr8",
            },
            "version": "0.1.0",
            "trust": { "rule": "light_client" },
        },
    })
}

/// A listing whose asset spelling its network's kind of reader can't take is refused as it is made, before policy is
/// asked and before anything is recorded (the operator's addition to the ruling on the network asset spelling): an EVM
/// network's must be a lower-case `0x` token address, a Substrate network's an asset number in decimal, and no two route
/// assets may share one spelling. The same listings, spelled as their readers take them, are listed.
// verifies: DEC-28, REQ-CAT-22
#[test]
fn a_listing_spelling_an_asset_its_reader_cant_take_is_refused_as_it_is_made() {
    let deployment = deployment("networks-spelling");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let list = |network: Value| {
        let mut list = json!({ "role": "operator" });
        list["network"] = network;
        list
    };
    let spelled = |mut network: Value, assets: Value| {
        network["listing"]["assets"] = assets;
        network
    };
    for (network, assets) in [
        (
            listed(),
            json!({ "usdc": "0x2791BCA1F2DE4661ED88A30C99A7A9449AA84174" }),
        ),
        (listed(), json!({ "usdc": "1337" })),
        (listed(), json!({ "usdc": "usdc" })),
        (
            listed_by_its_genesis_hash(),
            json!({ "usdc": "0x2791bca1f2de4661ed88a30c99a7a9449aa84174" }),
        ),
        (listed_by_its_genesis_hash(), json!({ "usdc": "usdc" })),
        (listed_by_its_genesis_hash(), json!({ "usdc": "07" })),
        // Two route assets spelled alike: one token is one asset (the clean review of #639).
        (
            listed(),
            json!({
                "usdc": "0x2791bca1f2de4661ed88a30c99a7a9449aa84174",
                "usdt": "0x2791bca1f2de4661ed88a30c99a7a9449aa84174",
            }),
        ),
        (
            listed_by_its_genesis_hash(),
            json!({ "usdc": "1337", "usdt": "1337" }),
        ),
    ] {
        let body = list(spelled(network, assets.clone()));
        let refused = call(&mut host, "operator-login", "list_public_network", &body);
        assert!(
            refused["not_done"]
                .as_str()
                .is_some_and(|why| why.contains("Spelling")),
            "{assets}: {refused}"
        );
    }
    assert!(changes(&host).is_empty(), "nothing recorded as an effect");
    for (network, assets) in [
        (
            listed(),
            json!({ "usdc": "0x2791bca1f2de4661ed88a30c99a7a9449aa84174" }),
        ),
        (listed_by_its_genesis_hash(), json!({ "usdc": "1337" })),
    ] {
        let body = list(spelled(network, assets));
        let answer = call(&mut host, "operator-login", "list_public_network", &body);
        assert!(answer["done"].is_object(), "{answer}");
    }
    assert_eq!(changes(&host).len(), 2);
}

/// A body that names one route asset twice in a listing's `assets` is refused as it is read, never taken for either
/// spelling: a JSON object may carry a key twice, which a reading into a map would collapse to its last.
// verifies: DEC-28
#[test]
fn a_listing_naming_one_asset_twice_is_refused_as_it_is_read() {
    let deployment = deployment("networks-twice");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let mut body = json!({ "role": "operator" });
    body["network"] = listed();
    body["network"]["listing"]["assets"] =
        json!({ "usdc": "0x2791bca1f2de4661ed88a30c99a7a9449aa84174" });
    let once = body.to_string();
    let twice = once.replace(
        r#""usdc":"0x2791bca1f2de4661ed88a30c99a7a9449aa84174""#,
        r#""usdc":"0x2791bca1f2de4661ed88a30c99a7a9449aa84174","usdc":"0x1111111111111111111111111111111111111111""#,
    );
    assert_ne!(once, twice, "the key is named twice");
    let (status, answer) = host.answer("operator-login", "list_public_network", twice.as_bytes());
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&answer));
    assert!(
        String::from_utf8_lossy(&answer).contains("a listing spells each route asset once"),
        "{}",
        String::from_utf8_lossy(&answer)
    );
    assert!(changes(&host).is_empty(), "nothing recorded");
    let (status, answer) = host.answer("operator-login", "list_public_network", once.as_bytes());
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
}

/// A listing's spellings are the log's: a network listed with them, and one listed before they existed (no `assets`),
/// each read back as listed when Core reopens on its log, the one without them spelling nothing.
// verifies: DEC-28, NFR-6
#[test]
fn listings_with_and_without_spellings_reopen_as_listed() {
    let deployment = deployment("networks-spellings-restart");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    let mut with = json!({ "role": "operator" });
    with["network"] = listed_by_its_genesis_hash();
    with["network"]["listing"]["assets"] = json!({ "usdc": "1337" });
    let mut without = json!({ "role": "operator" });
    without["network"] = listed();
    for body in [&with, &without] {
        let answer = call(&mut host, "operator-login", "list_public_network", body);
        assert!(answer["done"].is_object(), "{answer}");
    }
    drop(host);
    let host = CoreHost::start(&settings).expect("the second start");
    let listings = rutent_core_orch::closing::readers::listings_of(host.log().entries());
    let spelled = |network: &str| {
        listings
            .iter()
            .find(|l| l.network.as_str() == network)
            .and_then(|l| l.listing.as_ref())
            .map(|l| {
                l.assets
                    .iter()
                    .map(|(a, s)| (a.clone(), s.as_str().to_owned()))
                    .collect::<Vec<_>>()
            })
    };
    assert_eq!(
        spelled("kreivo-test"),
        Some(vec![("usdc".to_owned(), "1337".to_owned())])
    );
    assert_eq!(
        spelled("evm-test"),
        Some(Vec::new()),
        "listed, spelling nothing"
    );
}

/// A listing names exactly one identity, a chain id or a genesis hash (the operator's ruling on #639): the identity's
/// type makes both, or neither, unrepresentable, and a body that tries is refused as it is read, before anything is
/// asked or recorded. Tried three ways: one identity naming a chain id and a genesis hash, a listing naming `identity`
/// twice (a chain id, then a genesis hash, which a reading into a map would collapse to the last), and a listing naming
/// none.
// verifies: DEC-28
#[test]
fn a_listing_with_both_identities_or_neither_is_refused_as_it_is_read() {
    let deployment = deployment("networks-identities");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let mut body = json!({ "role": "operator" });
    body["network"] = listed();
    let once = body.to_string();
    let chain_id = r#""identity":{"id":"424242","kind":"chain_id"}"#;
    assert!(once.contains(chain_id), "{once}");
    let hash = format!("0x{}", "c7".repeat(32));
    let both_in_one = once.replace(
        chain_id,
        &format!(r#""identity":{{"id":"424242","hash":"{hash}","kind":"chain_id"}}"#),
    );
    let named_twice = once.replace(
        chain_id,
        &format!(r#"{chain_id},"identity":{{"hash":"{hash}","kind":"genesis_hash"}}"#),
    );
    let neither = once.replace(&format!("{chain_id},"), "");
    for (what, raw) in [
        ("both in one", &both_in_one),
        ("named twice", &named_twice),
        ("neither", &neither),
    ] {
        assert_ne!(raw, &once, "{what}");
        let (status, answer) = host.answer("operator-login", "list_public_network", raw.as_bytes());
        assert_eq!(status, 400, "{what}: {}", String::from_utf8_lossy(&answer));
    }
    assert!(changes(&host).is_empty(), "nothing recorded");
    // The same body, one identity: listed.
    let (status, answer) = host.answer("operator-login", "list_public_network", once.as_bytes());
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
    assert_eq!(changes(&host), [CatalogueChange::ListPublicNetwork]);
}
