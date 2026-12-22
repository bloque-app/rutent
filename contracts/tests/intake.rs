//! The intake contract's tests: its schemas against its fixtures, its Rust types against its schemas, each invalid
//! fixture against the one rule it names, and the contract held apart from Core's internal one (`DEC-4`, `T-030-15`).

use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::{Registry, Validator};
use rutent_contracts::intake::{
    AcceptLinkedRequest, AcceptRequest, DELIVERS_WHAT_ARRIVES, INPUT_RULE, LinkedTold, NotTold,
    OpenRequest, OpenSessionRequest, PRESENT_AND_EMPTY, QUOTE_OF_THE_ORDER, QuoteRequest,
    RefusalClass, SECONDS_RULE, SHOWN_AS_ITS_PRICE, SessionRefusal, SessionTold, ShownAs, Status,
    Told, ToldRequest, VERSION,
};
use rutent_contracts::rule_switch::without_rule;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The contract's shapes; each has `schemas/<shape>.schema.json` and the `$id` `urn:rutent:intake:<shape>`.
const SHAPES: [&str; 11] = [
    "common",
    "open-session-request",
    "session-told",
    "open-request",
    "quote-request",
    "accept-request",
    "told-request",
    "told",
    "not-told",
    "accept-linked-request",
    "linked-told",
];

/// The other contracts whose shapes these schemas refer to by `$id`.
const REFERRED: [&str; 3] = ["provider-role", "router-api", "module-interface"];

/// Invalid fixtures the schemas accept and the Rust types refuse, each with the rule it breaks. Every other invalid
/// fixture is refused by both.
const RUST_RULES: [(&str, &str); 3] = [
    (
        "told-exists-quoted-shown-otherwise-than-its-price",
        SHOWN_AS_ITS_PRICE,
    ),
    (
        "told-exists-quoted-delivering-other-than-its-price-says-arrives",
        DELIVERS_WHAT_ARRIVES,
    ),
    (
        "told-exists-quoted-with-another-orders-quote",
        QUOTE_OF_THE_ORDER,
    ),
];

const IDENTIFIER: &str = "an identifier is 1 to 128";
const NULL: &str = "invalid type: null";

/// Every invalid fixture: the valid fixture it is made from, by one change, and the refusal the Rust types give it,
/// which names the rule it breaks.
const INVALID: [(&str, &str, &str); 58] = [
    (
        "told-exists-accepted-with-its-payer-instructions-written-empty",
        "told-exists-accepted-with-a-payer-instruction",
        PRESENT_AND_EMPTY,
    ),
    (
        "told-exists-accepted-with-a-payer-instruction-of-an-unknown-kind",
        "told-exists-accepted-with-a-payer-instruction",
        "unknown variant `link`",
    ),
    (
        "told-exists-accepted-with-a-payer-instruction-naming-the-payees-account",
        "told-exists-accepted-with-a-payer-instruction",
        "unknown field `account`",
    ),
    (
        "open-session-request-without-its-until",
        "open-session-request-on-the-callers-own-account",
        "missing field `until`",
    ),
    (
        "open-session-request-with-a-holder-written-as-null",
        "open-session-request-on-the-callers-own-account",
        NULL,
    ),
    (
        "open-session-request-naming-its-caller",
        "open-session-request-on-the-callers-own-account",
        "unknown field `caller`",
    ),
    (
        "open-session-request-until-a-time-outside-utc",
        "open-session-request-on-the-callers-own-account",
        "a timestamp is an RFC 3339 UTC date-time",
    ),
    (
        "session-told-opened-without-its-expiry",
        "session-told-opened",
        "missing field `expires_at`",
    ),
    (
        "session-told-refused-of-an-unknown-class",
        "session-told-refused-not-known",
        "unknown variant `expired`",
    ),
    (
        "session-told-refused-naming-an-expiry",
        "session-told-refused-not-known",
        "unknown field `expires_at`",
    ),
    (
        "open-request-without-a-key",
        "open-request-without-needs-or-inputs",
        "missing field `key`",
    ),
    (
        "open-request-with-a-key-of-129-characters",
        "open-request-without-needs-or-inputs",
        IDENTIFIER,
    ),
    (
        "open-request-with-a-key-outside-the-identifier-grammar",
        "open-request-without-needs-or-inputs",
        IDENTIFIER,
    ),
    (
        "open-request-naming-its-caller",
        "open-request-without-needs-or-inputs",
        "unknown field `caller`",
    ),
    (
        "open-request-with-an-input-written-as-null",
        "open-request-with-needs-and-inputs",
        NULL,
    ),
    (
        "open-request-with-an-input-named-outside-its-grammar",
        "open-request-with-needs-and-inputs",
        INPUT_RULE,
    ),
    (
        "open-request-with-an-empty-input",
        "open-request-with-needs-and-inputs",
        INPUT_RULE,
    ),
    (
        "open-request-with-inputs-written-empty",
        "open-request-without-needs-or-inputs",
        PRESENT_AND_EMPTY,
    ),
    (
        "open-request-with-needs-written-empty",
        "open-request-without-needs-or-inputs",
        PRESENT_AND_EMPTY,
    ),
    (
        "open-request-with-a-need-without-its-verifier",
        "open-request-with-needs-and-inputs",
        "missing field `verifier`",
    ),
    (
        "open-request-with-a-need-of-an-empty-subject",
        "open-request-with-needs-and-inputs",
        IDENTIFIER,
    ),
    (
        "open-request-with-a-settlement-account-written-as-null",
        "open-request-without-needs-or-inputs",
        NULL,
    ),
    (
        "open-request-for-an-amount-of-zero",
        "open-request-without-needs-or-inputs",
        "a positive amount is",
    ),
    (
        "open-request-to-a-destination-at-an-inner-node",
        "open-request-without-needs-or-inputs",
        "expected struct OuterNode",
    ),
    (
        "quote-request-without-its-order",
        "quote-request-for-an-order",
        "missing field `order`",
    ),
    (
        "accept-request-whose-digest-is-not-one",
        "accept-request-of-the-quote-shown",
        "a digest value must be 64 lower-case hexadecimal characters",
    ),
    (
        "accept-request-with-a-hold-written-as-null",
        "accept-request-of-the-quote-shown",
        NULL,
    ),
    (
        "accept-request-naming-its-caller",
        "accept-request-of-the-quote-shown",
        "unknown field `by`",
    ),
    (
        "told-request-without-a-key",
        "told-request-by-its-key",
        "missing field `key`",
    ),
    (
        "told-request-naming-its-caller",
        "told-request-by-its-key",
        "unknown field `caller`",
    ),
    (
        "told-refused-of-an-unknown-class",
        "told-refused-with-no-order",
        "unknown variant `insufficient_funds`",
    ),
    (
        "told-exists-without-its-status",
        "told-exists-accepted",
        "missing field `status`",
    ),
    (
        "told-exists-delivered-without-its-evidence",
        "told-exists-delivered",
        "missing field `evidence`",
    ),
    (
        "told-exists-stuck-of-an-unknown-class",
        "told-exists-stuck",
        "unknown variant `lost`",
    ),
    (
        "told-exists-stuck-with-its-resolution-written-as-null",
        "told-exists-stuck",
        NULL,
    ),
    (
        "told-exists-stuck-with-its-linked-orders-written-empty",
        "told-exists-stuck",
        PRESENT_AND_EMPTY,
    ),
    (
        "told-exists-handed-on-without-its-linked-orders",
        "told-exists-handed-on",
        "missing field `linked_orders`",
    ),
    (
        "told-exists-of-an-unknown-status",
        "told-exists-with-its-outcome-to-come",
        "unknown variant `pending`",
    ),
    (
        "told-exists-with-its-outcome-to-come-naming-an-extra-field",
        "told-exists-with-its-outcome-to-come",
        "unknown field `since`",
    ),
    (
        "told-exists-quoted-without-its-digest",
        "told-exists-quoted",
        "missing field `digest`",
    ),
    (
        "told-exists-quoted-with-its-validity-written-as-null",
        "told-exists-quoted",
        NULL,
    ),
    (
        "told-exists-quoted-with-a-rate-bound-written-as-null",
        "told-exists-quoted",
        NULL,
    ),
    (
        "told-exists-quoted-with-a-rate-bound-past-a-basis-points-count",
        "told-exists-quoted",
        "expected u16",
    ),
    (
        "told-exists-quoted-with-a-declared-time-past-a-safe-integer",
        "told-exists-quoted",
        SECONDS_RULE,
    ),
    (
        "told-exists-quoted-with-a-price-naming-an-extra-line",
        "told-exists-quoted",
        "unknown field `discount`",
    ),
    (
        "told-exists-quoted-shown-otherwise-than-its-price",
        "told-exists-quoted",
        SHOWN_AS_ITS_PRICE,
    ),
    (
        "told-exists-quoted-delivering-other-than-its-price-says-arrives",
        "told-exists-quoted",
        DELIVERS_WHAT_ARRIVES,
    ),
    (
        "told-exists-quoted-with-another-orders-quote",
        "told-exists-quoted",
        QUOTE_OF_THE_ORDER,
    ),
    (
        "not-told-conflicting-naming-null",
        "not-told-conflicting-with-no-order",
        NULL,
    ),
    (
        "not-told-of-an-unknown-kind",
        "not-told-unavailable",
        "unknown variant `timeout`",
    ),
    (
        "not-told-refused-without-its-class",
        "not-told-refused",
        "missing field `class`",
    ),
    (
        "not-told-no-such-order-naming-the-order",
        "not-told-no-such-order",
        "unknown field `order`",
    ),
    (
        "accept-linked-request-without-its-floor",
        "accept-linked-request-with-inputs",
        "missing field `floor`",
    ),
    (
        "accept-linked-request-naming-an-amount",
        "accept-linked-request-with-inputs",
        "unknown field `amount`",
    ),
    (
        "accept-linked-request-naming-its-caller",
        "accept-linked-request-with-inputs",
        "unknown field `by`",
    ),
    (
        "accept-linked-request-with-a-floor-of-zero",
        "accept-linked-request-with-inputs",
        "a positive amount is",
    ),
    (
        "linked-told-accepted-without-its-receipt",
        "linked-told-accepted",
        "missing field `receipt`",
    ),
    (
        "linked-told-refused-of-an-unknown-reason",
        "linked-told-refused-not-stuck-there",
        "unknown variant `too_late`",
    ),
];

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn contract_dir() -> PathBuf {
    contracts_dir().join("intake")
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn schema(shape: &str) -> Value {
    read_json(
        &contract_dir()
            .join("schemas")
            .join(format!("{shape}.schema.json")),
    )
}

fn urn(shape: &str) -> String {
    format!("urn:rutent:intake:{shape}")
}

fn schemas_of(contract: &str) -> Vec<(String, Value)> {
    let dir = contracts_dir().join(contract).join("schemas");
    fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| read_json(&entry.unwrap().path()))
        .map(|s| (s["$id"].as_str().expect("an $id").to_owned(), s))
        .collect()
}

fn validator(shape: &str) -> Validator {
    let mut registry = Registry::new();
    let others = REFERRED.iter().flat_map(|c| schemas_of(c));
    for (id, s) in others.chain(SHAPES.iter().map(|s| (urn(s), schema(s)))) {
        registry = registry
            .add(id.clone(), s)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    let registry = registry.prepare().expect("registry");
    jsonschema::options()
        .offline()
        .with_registry(&registry)
        .build(&schema(shape))
        .unwrap_or_else(|e| panic!("{shape}: {e}"))
}

fn shape_of(name: &str) -> &'static str {
    SHAPES
        .iter()
        .filter(|s| name.starts_with(&format!("{s}-")))
        .max_by_key(|s| s.len())
        .unwrap_or_else(|| panic!("{name} names no shape"))
}

fn fixtures(kind: &str) -> Vec<(String, Value)> {
    let dir = contract_dir().join("fixtures").join(kind);
    let mut out: Vec<(String, Value)> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, read_json(&p))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn fixture(kind: &str, name: &str) -> Value {
    read_json(
        &contract_dir()
            .join("fixtures")
            .join(kind)
            .join(format!("{name}.json")),
    )
}

fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> Result<Value, String> {
    let typed: T = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

/// The fixture through its Rust type and back.
fn through_rust(shape: &str, value: &Value) -> Result<Value, String> {
    match shape {
        "open-session-request" => round_trip::<OpenSessionRequest>(value),
        "session-told" => round_trip::<SessionTold>(value),
        "open-request" => round_trip::<OpenRequest>(value),
        "quote-request" => round_trip::<QuoteRequest>(value),
        "accept-request" => round_trip::<AcceptRequest>(value),
        "told-request" => round_trip::<ToldRequest>(value),
        "told" => round_trip::<Told>(value),
        "not-told" => round_trip::<NotTold>(value),
        "accept-linked-request" => round_trip::<AcceptLinkedRequest>(value),
        "linked-told" => round_trip::<LinkedTold>(value),
        other => Err(format!("no Rust type for {other}")),
    }
}

/// How many places two values differ in: a member one has and the other hasn't, an array of another length, or a
/// value of its own.
fn differences(a: &Value, b: &Value) -> usize {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            keys.into_iter()
                .map(|k| match (x.get(k), y.get(k)) {
                    (Some(a), Some(b)) => differences(a, b),
                    _ => 1,
                })
                .sum()
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            x.iter().zip(y).map(|(a, b)| differences(a, b)).sum()
        }
        _ => usize::from(a != b),
    }
}

// verifies: DEC-4
#[test]
fn every_valid_intake_fixture_validates_and_every_invalid_one_is_rejected() {
    let valid = fixtures("valid");
    let invalid = fixtures("invalid");
    assert!(!valid.is_empty() && !invalid.is_empty(), "fixtures missing");
    let mut failures = Vec::new();
    for (name, value) in &valid {
        let shape = shape_of(name);
        if let Err(e) = validator(shape).validate(value) {
            failures.push(format!("{name} should validate as {shape}: {e}"));
        }
        match through_rust(shape, value) {
            Ok(back) if &back == value => {}
            Ok(back) => failures.push(format!("{name} changes through Rust: {back}")),
            Err(e) => failures.push(format!("{name} doesn't deserialise: {e}")),
        }
    }
    for (name, value) in &invalid {
        let shape = shape_of(name);
        let schema_accepts = validator(shape).is_valid(value);
        let refused = through_rust(shape, value);
        match RUST_RULES.iter().find(|(n, _)| n == name) {
            Some((_, rule)) => {
                if !schema_accepts {
                    failures.push(format!(
                        "{name} breaks a rule only Rust states, so the schema should accept it"
                    ));
                }
                if !refused.as_ref().is_err_and(|e| e.contains(rule)) {
                    failures.push(format!("{name} not refused by its rule: {refused:?}"));
                }
            }
            None => {
                if schema_accepts {
                    failures.push(format!("{name} should be rejected by the {shape} schema"));
                }
                if refused.is_ok() {
                    failures.push(format!("{name} should be refused by the Rust types"));
                }
            }
        }
    }
    for (name, _) in RUST_RULES {
        if !invalid.iter().any(|(n, _)| n == name) {
            failures.push(format!("missing invalid fixture {name}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Each invalid fixture breaks the one rule it names, and no other: it is one change from a valid fixture, a member
/// added, taken away or written otherwise; the Rust types refuse it with that rule; and one only they refuse is
/// accepted with that rule switched off, so a fixture that broke two rules would be refused still, by the other
/// (`T-020-45`'s rule, as `core-internal` and `router-api` hold it). Every invalid fixture is listed, so a new one
/// can't skip its rule.
// verifies: REQ-ORD-19
#[test]
fn each_intake_contract_invalid_fixture_breaks_only_the_rule_it_names() {
    let mut failures = Vec::new();
    let on_disk = fixtures("invalid");
    for (name, _) in &on_disk {
        if !INVALID.iter().any(|(n, ..)| n == name) {
            failures.push(format!("{name} names no rule in INVALID"));
        }
    }
    for (name, base, refusal) in INVALID {
        let shape = shape_of(name);
        let value = fixture("invalid", name);
        if shape_of(base) != shape {
            failures.push(format!("{name} is made from {base}, another shape's"));
        }
        let changes = differences(&fixture("valid", base), &value);
        if changes != 1 {
            failures.push(format!("{name} is {changes} changes from {base}, not one"));
        }
        match through_rust(shape, &value) {
            Err(e) if e.contains(refusal) => {}
            other => failures.push(format!("{name}: {other:?}, not refused for {refusal:?}")),
        }
        if let Some((_, rule)) = RUST_RULES.iter().find(|(n, _)| *n == name)
            && let Err(e) = without_rule(rule, || through_rust(shape, &value))
        {
            failures.push(format!("{name} breaks another rule than its own: {e}"));
        }
    }
    // The switch is the test's alone: off the closure, every rule is back.
    let (name, rule) = RUST_RULES[0];
    assert!(
        through_rust(shape_of(name), &fixture("invalid", name)).is_err_and(|e| e.contains(rule))
    );
    // A value that breaks two rules is caught: shown otherwise than its price, and delivering other than it says
    // arrives, it is refused still with the first rule switched off.
    let mut two = fixture("valid", "told-exists-quoted");
    two["status"]["quote"]["shown_as"] = "price".into();
    two["status"]["quote"]["delivers"] = "25000000".into();
    assert!(through_rust("told", &two).is_err_and(|e| e.contains(SHOWN_AS_ITS_PRICE)));
    assert!(
        without_rule(SHOWN_AS_ITS_PRICE, || through_rust("told", &two))
            .is_err_and(|e| e.contains(DELIVERS_WHAT_ARRIVES))
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// verifies: DEC-4
#[test]
fn every_intake_shape_but_the_shared_atoms_has_a_valid_fixture() {
    let valid = fixtures("valid");
    for shape in SHAPES.iter().filter(|s| **s != "common") {
        assert!(
            valid.iter().any(|(n, _)| shape_of(n) == *shape),
            "{shape} has no valid fixture"
        );
    }
    let on_disk = fs::read_dir(contract_dir().join("schemas"))
        .unwrap()
        .count();
    assert_eq!(on_disk, SHAPES.len(), "a schema file is not a listed shape");
}

// verifies: DEC-4
#[test]
fn intake_version_matches_the_changelog() {
    let changelog = fs::read_to_string(contract_dir().join("CHANGELOG.md")).unwrap();
    let heading = changelog
        .lines()
        .find_map(|l| l.strip_prefix("## "))
        .expect("the changelog has no version heading");
    assert_eq!(heading.trim(), VERSION);
    assert_eq!(VERSION, "2.0.0");
}

// verifies: DEC-4
#[test]
fn every_intake_schema_names_draft_2020_12_and_its_urn() {
    for shape in SHAPES {
        let s = schema(shape);
        assert_eq!(
            s["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{shape}"
        );
        assert_eq!(s["$id"], urn(shape).as_str(), "{shape}");
    }
}

/// The contract is versioned on its own, so Core's internal contract never moves an integrator: no schema names one of
/// its URNs and the Rust module uses none of its types; the refusal classes and the labels a quote is shown under are
/// intake's own copies.
// verifies: DEC-4
#[test]
fn intake_names_nothing_of_core_internal() {
    for shape in SHAPES {
        let text = fs::read_to_string(
            contract_dir()
                .join("schemas")
                .join(format!("{shape}.schema.json")),
        )
        .unwrap();
        assert!(!text.contains("urn:rutent:core-internal"), "{shape}");
    }
    let module = contracts_dir().join("src").join("intake");
    for entry in fs::read_dir(&module).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("core_internal"), "{}", path.display());
    }
}

/// Finds the first `enum` in `value` that lists `member`.
fn enum_listing<'a>(value: &'a Value, member: &str) -> Option<&'a Vec<Value>> {
    match value {
        Value::Object(map) => map
            .get("enum")
            .and_then(Value::as_array)
            .filter(|items| items.iter().any(|i| i == member))
            .or_else(|| map.values().find_map(|v| enum_listing(v, member))),
        Value::Array(items) => items.iter().find_map(|v| enum_listing(v, member)),
        _ => None,
    }
}

/// Intake's refusal classes and the labels a quote is shown under are Core's lists, copied in the same order and
/// spelling: each value of Core's reads as intake's and back. A class Core adds fails this test until intake adds it,
/// under a version of intake's own.
// verifies: DEC-4, REQ-ORD-18
#[test]
fn intakes_refusal_classes_and_labels_are_cores_lists_copied() {
    use rutent_contracts::core_internal::{OrderRefusalClass, ShownAs as CoreShownAs};
    let entry = read_json(
        &contracts_dir()
            .join("core-internal")
            .join("schemas")
            .join("verified-entry.schema.json"),
    );
    let common = schema("common");
    for (def, member) in [
        ("refusal_class", "no_route_for_amount"),
        ("shown_as", "quote_without_firm_rate"),
    ] {
        let core = enum_listing(&entry, member).expect("core's list");
        assert_eq!(
            &common["$defs"][def]["enum"],
            &Value::Array(core.clone()),
            "{def}"
        );
        for item in core {
            let ours = serde_json::to_value(
                match def {
                    "refusal_class" => serde_json::from_value::<RefusalClass>(item.clone())
                        .map(|c| serde_json::to_value(c).unwrap()),
                    _ => serde_json::from_value::<ShownAs>(item.clone())
                        .map(|s| serde_json::to_value(s).unwrap()),
                }
                .unwrap_or_else(|e| panic!("{item}: {e}")),
            )
            .unwrap();
            assert_eq!(&ours, item);
            let theirs = match def {
                "refusal_class" => {
                    serde_json::from_value::<OrderRefusalClass>(item.clone()).is_ok()
                }
                _ => serde_json::from_value::<CoreShownAs>(item.clone()).is_ok(),
            };
            assert!(theirs, "{item}");
        }
    }
}

/// No request names its caller: authentication establishes who calls and nothing more, so the transport takes the
/// caller from its certificate, never the body. A body naming a caller, by any field, is refused by the schema and the
/// Rust types alike.
// verifies: REQ-AUZ-1
#[test]
fn no_intake_request_names_its_caller() {
    for (shape, base) in [
        (
            "open-session-request",
            "open-session-request-by-a-delegate-on-its-holders-account",
        ),
        ("open-request", "open-request-with-needs-and-inputs"),
        ("quote-request", "quote-request-for-an-order"),
        (
            "accept-request",
            "accept-request-confirming-a-new-owner-and-redeeming-a-hold",
        ),
        ("told-request", "told-request-by-its-key"),
        ("accept-linked-request", "accept-linked-request-with-inputs"),
    ] {
        let schema = schema(shape);
        let properties = schema["properties"].as_object().unwrap();
        for field in ["caller", "actor", "by", "acts_for"] {
            assert!(!properties.contains_key(field), "{shape} names {field}");
            let mut value = fixture("valid", base);
            value[field] = "agent-12".into();
            assert!(!validator(shape).is_valid(&value), "{shape}: {field}");
            assert!(through_rust(shape, &value).is_err(), "{shape}: {field}");
        }
        assert_eq!(schema["additionalProperties"], false, "{shape}");
    }
}

/// The key is the caller's own and required, in provider-role's identifier grammar, 128 characters at most: an open
/// without one, or with one outside it, is refused by the schema and the Rust types, and Core draws none.
// verifies: REQ-ORD-19
#[test]
fn an_open_without_a_key_or_with_one_outside_the_identifier_grammar_is_refused() {
    let base = fixture("valid", "open-request-without-needs-or-inputs");
    assert_eq!(
        schema("open-request")["required"][0],
        "key",
        "the key is required"
    );
    let at_most = "k".repeat(128);
    let mut value = base.clone();
    value["key"] = at_most.as_str().into();
    assert!(validator("open-request").is_valid(&value));
    assert!(through_rust("open-request", &value).is_ok());
    for key in [
        Value::Null,
        "".into(),
        "k".repeat(129).into(),
        "order 0001/a".into(),
        "-leading".into(),
    ] {
        let mut value = base.clone();
        value["key"] = key.clone();
        assert!(!validator("open-request").is_valid(&value), "{key}");
        assert!(through_rust("open-request", &value).is_err(), "{key}");
    }
}

/// A caller can tell "refused, nothing exists" from "exists, outcome to come", and either from an answer that tells
/// nothing: each by its tag, and no body of one reads as another.
// verifies: REQ-ORD-19
#[test]
fn a_caller_tells_refused_with_nothing_from_an_order_that_exists() {
    let refused: Told =
        serde_json::from_value(fixture("valid", "told-refused-with-no-order")).unwrap();
    assert_eq!(
        refused,
        Told::Refused {
            class: RefusalClass::MalformedRequest
        }
    );
    let exists: Told =
        serde_json::from_value(fixture("valid", "told-exists-with-its-outcome-to-come")).unwrap();
    assert!(matches!(
        exists,
        Told::Exists {
            status: Status::OutcomeToCome {},
            ..
        }
    ));
    for (name, _) in fixtures("valid") {
        let value = fixture("valid", &name);
        match shape_of(&name) {
            "told" => {
                assert!(!validator("not-told").is_valid(&value), "{name}");
                assert!(serde_json::from_value::<NotTold>(value).is_err(), "{name}");
            }
            "not-told" => {
                assert!(!validator("told").is_valid(&value), "{name}");
                assert!(serde_json::from_value::<Told>(value).is_err(), "{name}");
            }
            _ => {}
        }
    }
}

/// A value built in memory reads back the same: an order request with its inputs and needs, and one with neither,
/// whose empty inputs and needs are left out on the wire, never written empty.
// verifies: DEC-4
#[test]
fn an_order_request_built_in_memory_reads_back_the_same() {
    let full: OpenRequest =
        serde_json::from_value(fixture("valid", "open-request-with-needs-and-inputs")).unwrap();
    let mut bare = full.clone();
    bare.inputs.clear();
    bare.needs.clear();
    for request in [full, bare] {
        let wire = serde_json::to_value(&request).unwrap();
        assert!(validator("open-request").is_valid(&wire), "{wire}");
        if request.inputs.is_empty() {
            assert!(wire.get("inputs").is_none() && wire.get("needs").is_none());
        }
        let back: OpenRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(back, request);
    }
}

/// A session's refusals are policy's classes, copied in the same order and spelling, and `not_known` of intake's own:
/// policy couldn't decide, so no session opened. Each of policy's reads as intake's and back.
// verifies: DEC-4, REQ-AUZ-5
#[test]
fn a_sessions_refusals_are_policys_classes_copied_and_not_known() {
    use rutent_contracts::core_internal::RefusalClass as PolicyClass;
    let ours = &schema("session-told")["$defs"]["session_refusal"]["enum"];
    let ours = ours.as_array().unwrap();
    let (last, copied) = ours.split_last().unwrap();
    assert_eq!(last, "not_known");
    let core = read_json(
        &contracts_dir()
            .join("core-internal")
            .join("schemas")
            .join("common.schema.json"),
    );
    let policy = enum_listing(&core, "not_permitted").expect("policy's list");
    assert_eq!(copied, policy.as_slice());
    for item in policy {
        let class: SessionRefusal = serde_json::from_value(item.clone()).unwrap();
        assert_eq!(&serde_json::to_value(class).unwrap(), item);
        assert!(
            serde_json::from_value::<PolicyClass>(item.clone()).is_ok(),
            "{item}"
        );
    }
    assert!(serde_json::from_value::<PolicyClass>(last.clone()).is_err());
    let refused: SessionTold =
        serde_json::from_value(fixture("valid", "session-told-refused-not-known")).unwrap();
    assert_eq!(
        refused,
        SessionTold::Refused {
            why: SessionRefusal::NotKnown
        }
    );
}
