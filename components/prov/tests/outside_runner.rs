//! The outside-part runner on the platform (`D-M1`): the launch stub, whose outside part is built on `rutent-outside`,
//! admitted through the catalogue as a launch provider is, and run in a process of its own. The operator's balance
//! question reaches its sandboxed part, which asks its outside part one operation; the runner makes the one outbound
//! call the declaration allows, and what the destination answered comes back to the sandboxed part, whole.

#[path = "module_support/mod.rs"]
mod common;

use common::{WasmBinding, assertion_signed_by, paths, standins};
use rutent_conformance::boundary::{Admitted, BoundaryHarness, Endpoint, Handled, ModuleBinding};
use rutent_conformance::role::stand_in::Reserve;
use rutent_conformance::role::{RoleProvider, SuiteContext, placeholder_signature};
use rutent_conformance::signing::{Signing, real};
use rutent_contracts::module_interface::{Declaration, Parts, Scheme};
use rutent_contracts::provider_role::{
    Advertisement, HoldingBalanceOutcome, KeyPurpose, Operation, ResultBody, Statement,
};
use serde_json::json;

/// The stub's one outside operation and its destination, as its crate names them.
const FETCH: &str = "fetch";
const ORIGIN_HOST: &str = "origin.launch-stub.example";

/// Every kind of operation the stub's sandboxed part handles: the stand-in's, and the holding account's question.
const KINDS: [&str; 6] = [
    "withdrawal",
    "deposit",
    "balance_verification",
    "reversal_confirmation",
    "status_query",
    "holding_balance",
];

fn origin() -> Endpoint {
    Endpoint {
        scheme: Scheme::Https,
        host: ORIGIN_HOST.to_owned(),
        port: 443,
    }
}

/// The stub's declaration at the module interface m4 serves: one operation, one destination with a response cap, no
/// secret, no state, no sensitive response header but the platform's own.
fn declaration(provider: &str, statement_key: &str) -> Declaration {
    serde_json::from_value(json!({
        "provider": provider,
        "version": "1.0.0",
        "interface": rutent_contracts::module_interface::VERSION,
        "sandboxed": { "handles": KINDS },
        "outside": {
            "operations": [{ "name": FETCH, "destinations": ["origin"], "secrets": [] }],
            "destinations": [{
                "name": "origin", "scheme": "https", "host": ORIGIN_HOST, "port": 443,
                "response_cap_bytes": 4096, "addresses": "public",
            }],
            "secrets": [],
            "calls": [],
            "sensitive_response_headers": [],
            "state": { "max_keys": 0, "max_bytes": 0 },
            "statement_key": statement_key,
        },
    }))
    .expect("a valid declaration")
}

/// The public key `advertisement` lists for `purpose`.
fn key_of(advertisement: &Advertisement, purpose: KeyPurpose) -> String {
    advertisement
        .keys
        .iter()
        .find(|k| k.purpose == purpose)
        .expect("a key")
        .public_key
        .as_str()
        .to_owned()
}

/// The stub admitted and accepted: its advertisement listed in the catalogue, its release signed with the advertising
/// key that advertisement lists, the platform holding the statement key its declaration names. The provider's name.
fn admitted() -> (WasmBinding, String) {
    let context = SuiteContext::default();
    let placeholders = Reserve::new(&context)
        .advertisement()
        .into_statement()
        .statement;
    let signed_advertisement = Signing(Reserve::new(&context)).advertisement();
    let advertisement = signed_advertisement.statement().statement.clone();
    let provider = advertisement.provider.clone();
    let declaration = declaration(&provider, &key_of(&advertisement, KeyPurpose::Statements));
    let mut binding = WasmBinding::new(paths(), &["rs"], "reserve").expect("a binding");
    binding.set_output_limit(1 << 20);
    binding.world.hold_statement_key(
        &provider,
        &real(key_of(&placeholders, KeyPurpose::Statements).as_str()),
    );
    let binaries = Parts {
        sandboxed: std::fs::read(standins().join("launch-stub-sandboxed.wasm"))
            .expect("the stub's sandboxed part"),
        outside: std::fs::read(standins().join("launch-stub-outside.wasm"))
            .expect("the stub's outside part"),
    };
    assert!(
        binding.list(signed_advertisement.bytes()),
        "the catalogue wouldn't take the stub's advertisement"
    );
    let admitted = binding.admit(
        &assertion_signed_by(
            &declaration,
            &binaries,
            &real(key_of(&placeholders, KeyPurpose::Advertising).as_str()),
        ),
        &binaries,
    );
    assert!(
        matches!(&admitted, Admitted::Artefact(a) if a.acceptance.accepted.is_none()),
        "the stub's release wasn't admitted to wait for its acceptance: {admitted:?}"
    );
    binding.accept(&provider, "1.0.0", "test-reviewer");
    // The destination resolves to a public address, which the declaration allows.
    binding.serve(
        &origin(),
        "93.184.215.14".parse().expect("an address"),
        None,
    );
    (binding, provider)
}

/// The operator's question of what the stub's account at `node` holds, under `transaction`.
fn holding_balance(provider: &str, transaction: &str, node: &str) -> Statement<Operation> {
    let context = SuiteContext::default();
    serde_json::from_value(json!({
        "deployment": context.deployment,
        "protocol_version": context.protocol_version,
        "shape": rutent_contracts::provider_role::OPERATION_SHAPE,
        "maker": context.operator,
        "made_at": "2026-11-07T00:00:00Z",
        "signature": {
            "scheme": "ed25519",
            "key": context.deployment.operator_key,
            "value": placeholder_signature(),
        },
        "statement": {
            "kind": "holding_balance",
            "transaction": transaction,
            "provider": provider,
            "node": node,
            "asset": "COP",
        },
    }))
    .expect("a valid operation")
}

/// The balance the platform passed on, if it answered one.
fn balance(handled: &Handled) -> Option<String> {
    let Handled::Answered(result) = handled else {
        return None;
    };
    let ResultBody::HoldingBalance(r) = &result.statement else {
        return None;
    };
    match &r.outcome {
        HoldingBalanceOutcome::Answered(a) => Some(a.balance.clone()),
        HoldingBalanceOutcome::Refused(_) => None,
    }
}

// verifies: REQ-MDL-8, REQ-AUD-15
#[test]
fn a_destinations_answer_reaches_the_sandboxed_part_through_the_runner() {
    let (mut binding, provider) = admitted();
    binding
        .world
        .answer_with(&origin(), 200, &[], br#"{"balance":"12345"}"#);
    let handled = binding.handle(
        &provider,
        &holding_balance(&provider, "tx-balance-1", "stub-ledger"),
    );
    assert_eq!(
        balance(&handled).as_deref(),
        Some("12345"),
        "the balance didn't come back: {handled:?}"
    );
    // One GET, to the declared destination, for the question's node and asset.
    let requests = binding.world.requests_received(&origin());
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].target, "/balance?node=stub-ledger&asset=COP");
    assert!(requests[0].body.is_empty());
}

// verifies: REQ-ORD-1, REQ-AUD-15
#[test]
fn an_answer_that_is_not_a_balance_leaves_the_question_unanswered() {
    for (status, body) in [
        (503_u16, br#"{"balance":"1"}"#.as_slice()),
        (200, br#"{"balance":"-1"}"#.as_slice()),
        (200, b"not json".as_slice()),
        (200, br#"{"balance":1}"#.as_slice()),
    ] {
        let (mut binding, provider) = admitted();
        binding.world.answer_with(&origin(), status, &[], body);
        let handled = binding.handle(
            &provider,
            &holding_balance(&provider, "tx-balance-2", "stub-ledger"),
        );
        assert_eq!(
            balance(&handled),
            None,
            "{status} {}: answered {handled:?}",
            String::from_utf8_lossy(body)
        );
    }
}

// verifies: REQ-MDL-8
#[test]
fn the_rest_of_the_role_is_the_stand_ins() {
    let (mut binding, provider) = admitted();
    // The stand-in answers it as it does in process, whatever it answers: the platform passes a withdrawal's result on.
    let operation = common::withdrawal(&provider, 1);
    let handled = binding.handle(&provider, &operation);
    assert!(
        matches!(&handled, Handled::Answered(r) if matches!(r.statement, ResultBody::Withdrawal(_))),
        "{handled:?}"
    );
    // A withdrawal asks the stub's outside part nothing.
    assert!(binding.world.requests_received(&origin()).is_empty());
}
