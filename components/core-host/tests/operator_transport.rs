//! The core host against the operator transport contract (`T-030-20`): the calls `calls.rs` dispatches are the calls
//! the contract's catalogue lists, and each fixture of the contract is answered as the contract says. A call added,
//! removed or renamed in `calls.rs` without the contract fails here; so does a body struct that takes what the schema
//! refuses, or refuses what it takes.

mod support;

use std::collections::BTreeSet;
use std::path::Path;

use rutent_contracts::operator_transport::catalogue;
use rutent_core_host::CoreHost;
use serde_json::Value;
use support::Deployment;

/// The calls `calls.rs`'s dispatch names, read from its source: each `"name" =>` arm of `match call`, and the release
/// admission's, which the transport names by a constant.
fn dispatched() -> BTreeSet<String> {
    let source = include_str!("../src/calls.rs");
    let from = source
        .find("let answered = match call {")
        .expect("the dispatch");
    let block = &source[from..];
    let to = block
        .find("_ => Err((404")
        .expect("the dispatch's last arm");
    let mut names: BTreeSet<String> = block[..to]
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let rest = line.strip_prefix('"')?;
            let (name, after) = rest.split_once('"')?;
            after
                .trim_start()
                .starts_with("=>")
                .then(|| name.to_owned())
        })
        .collect();
    if block[..to].contains("crate::transport::ADMIT_RELEASE =>") {
        names.insert(rutent_core_host::transport::ADMIT_RELEASE.to_owned());
    }
    names
}

fn fixtures(kind: &str) -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/operator-transport/fixtures")
        .join(kind);
    let mut out: Vec<(String, Value)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            let value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
            (name, value)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn answer(host: &mut CoreHost, call: &str, body: &Value) -> (u16, Value) {
    let (status, bytes) = host.answer("operator-login", call, body.to_string().as_bytes());
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// What the dispatch names and the catalogue lists are the same calls, and none is an order's.
// verifies: DEC-4
#[test]
fn the_calls_the_core_host_dispatches_are_the_calls_the_contract_lists() {
    let catalogue = catalogue();
    let listed: BTreeSet<String> = catalogue.calls.iter().map(|c| c.call.clone()).collect();
    let dispatched = dispatched();
    assert_eq!(
        dispatched.difference(&listed).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "dispatched by calls.rs, in no catalogue"
    );
    assert_eq!(
        listed.difference(&dispatched).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "in the catalogue, dispatched by no one"
    );
    let orders: BTreeSet<String> = catalogue.intake.iter().cloned().collect();
    let intake: BTreeSet<String> = [
        "open_session",
        "open",
        "quote",
        "accept",
        "told",
        "accept_linked",
    ]
    .map(str::to_owned)
    .into();
    assert_eq!(orders, intake, "the contract names intake's six");
    assert!(listed.is_disjoint(&orders));
}

/// Each valid fixture is taken as the call's body: it reaches the call's own entry point, so the answer is neither the
/// transport's "no such call" nor its "the body is not the call's".
// verifies: DEC-4
#[test]
fn each_valid_fixture_of_the_contract_is_taken_by_its_call() {
    let deployment = Deployment::new("operator-transport-valid");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    for (name, fixture) in fixtures("valid") {
        let call = fixture["call"].as_str().expect("a call");
        let (status, answered) = answer(&mut host, call, &fixture["body"]);
        assert_ne!(status, 404, "{name}: {answered}");
        let why = answered["refused"].as_str().unwrap_or_default();
        assert!(
            !why.contains("the body is not the call's") && !why.contains("names no role"),
            "{name}: {answered}"
        );
    }
}

/// Each invalid fixture is refused as malformed, before the call's entry point and with nothing recorded.
// verifies: DEC-4
#[test]
fn each_invalid_fixture_of_the_contract_is_refused_as_malformed() {
    let deployment = Deployment::new("operator-transport-invalid");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    for (name, fixture) in fixtures("invalid") {
        let call = fixture["call"].as_str().expect("a call");
        let before = host.log().entries().len();
        let (status, answered) = answer(&mut host, call, &fixture["body"]);
        assert_eq!(status, 400, "{name}: {answered}");
        assert_eq!(
            host.log().entries().len(),
            before,
            "{name}: nothing recorded"
        );
    }
}

/// A call the catalogue does not list is answered 404.
// verifies: DEC-4
#[test]
fn a_call_the_contract_does_not_list_is_answered_no_such_call() {
    let deployment = Deployment::new("operator-transport-unknown");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let (status, answered) = answer(
        &mut host,
        "halt_the_world",
        &serde_json::json!({ "role": "operator" }),
    );
    assert_eq!(status, 404, "{answered}");
}
