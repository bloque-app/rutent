//! The operator transport contract's tests: its schemas against its fixtures, its catalogue against its schemas, and
//! the contract held apart from `core-internal`'s Rust (`DEC-4`, `T-030-20`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::{Registry, Validator};
use rutent_contracts::operator_transport::{VERSION, catalogue};
use serde_json::Value;

/// The other contracts whose shapes these schemas refer to by `$id`, and the ones those refer to in turn.
const REFERRED: [&str; 6] = [
    "core-internal",
    "provider-role",
    "router-api",
    "module-interface",
    "reader",
    "state-machine",
];

fn contracts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn contract_dir() -> PathBuf {
    contracts_dir().join("operator-transport")
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn schemas_of(contract: &str) -> Vec<(String, Value)> {
    let dir = contracts_dir().join(contract).join("schemas");
    fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| read_json(&entry.unwrap().path()))
        .map(|s| (s["$id"].as_str().expect("an $id").to_owned(), s))
        .collect()
}

/// A validator of the definition `def` of the requests schema.
fn validator(def: &str) -> Validator {
    let mut registry = Registry::new();
    let own = schemas_of("operator-transport");
    let others = REFERRED.iter().flat_map(|c| schemas_of(c));
    for (id, s) in others.chain(own) {
        registry = registry
            .add(id.clone(), s)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    let registry = registry.prepare().expect("registry");
    let schema = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": format!("urn:rutent:operator-transport:requests#/$defs/{def}"),
    });
    jsonschema::options()
        .offline()
        .with_registry(&registry)
        .build(&schema)
        .unwrap_or_else(|e| panic!("{def}: {e}"))
}

fn fixtures(kind: &str) -> Vec<(String, Value)> {
    let dir = contract_dir().join("fixtures").join(kind);
    let mut out: Vec<(String, Value)> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            (
                p.file_stem().unwrap().to_string_lossy().into_owned(),
                read_json(&p),
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn request_of(call: &str) -> String {
    catalogue()
        .calls
        .into_iter()
        .find(|c| c.call == call)
        .unwrap_or_else(|| panic!("{call} is in the catalogue"))
        .request
}

// verifies: DEC-4
#[test]
fn operator_transport_version_matches_the_changelog() {
    let changelog = fs::read_to_string(contract_dir().join("CHANGELOG.md")).unwrap();
    let heading = changelog
        .lines()
        .find_map(|l| l.strip_prefix("## "))
        .expect("the changelog has no version heading");
    assert_eq!(heading.trim(), VERSION);
    assert_eq!(VERSION, "1.2.0");
    assert_eq!(catalogue().version, VERSION);
}

// verifies: DEC-4
#[test]
fn every_schema_names_draft_2020_12_and_its_urn() {
    for (id, schema) in schemas_of("operator-transport") {
        assert!(id.starts_with("urn:rutent:operator-transport:"), "{id}");
        assert_eq!(
            schema["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{id}"
        );
    }
}

// verifies: DEC-4
#[test]
fn every_call_names_a_request_definition_and_no_call_is_listed_twice() {
    let schema = read_json(&contract_dir().join("schemas/requests.schema.json"));
    let defs = schema["$defs"].as_object().expect("definitions");
    let calls = catalogue().calls;
    let mut seen = BTreeSet::new();
    for call in &calls {
        assert!(
            seen.insert(call.call.clone()),
            "{} is listed twice",
            call.call
        );
        assert!(
            defs.contains_key(&call.request),
            "{}: {}",
            call.call,
            call.request
        );
        assert!(!call.permission.name.is_empty() && !call.entry_point.is_empty());
        assert!(!call.response.is_empty(), "{}", call.call);
    }
    let used: BTreeSet<&str> = calls.iter().map(|c| c.request.as_str()).collect();
    for def in defs.keys() {
        assert!(used.contains(def.as_str()), "{def} is no call's request");
    }
    // An order call is intake's, never also the operator's.
    for order in catalogue().intake {
        assert!(!seen.contains(&order), "{order}");
    }
}

// verifies: DEC-4
#[test]
fn each_valid_fixture_is_taken_by_the_body_its_call_names() {
    let valid = fixtures("valid");
    assert!(!valid.is_empty());
    for (name, fixture) in valid {
        let call = fixture["call"].as_str().expect("a call");
        // A call may have more than one valid fixture: `<call>--<what it shows>`.
        assert!(
            name == call || name.starts_with(&format!("{call}--")),
            "a fixture is named for its call: {name}"
        );
        let v = validator(&request_of(call));
        let errors: Vec<String> = v
            .iter_errors(&fixture["body"])
            .map(|e| e.to_string())
            .collect();
        assert!(errors.is_empty(), "{name}: {errors:?}");
    }
}

// verifies: DEC-4
#[test]
fn each_invalid_fixture_is_refused_by_the_body_its_call_names() {
    let invalid = fixtures("invalid");
    assert!(!invalid.is_empty());
    for (name, fixture) in invalid {
        let call = fixture["call"].as_str().expect("a call");
        let v = validator(&request_of(call));
        assert!(!v.is_valid(&fixture["body"]), "{name} is taken");
    }
}

// verifies: DEC-4
#[test]
fn every_call_but_the_signed_provider_ones_has_a_valid_fixture() {
    let have: BTreeSet<String> = fixtures("valid").into_iter().map(|(n, _)| n).collect();
    for call in catalogue().calls {
        // `grant` carries a real signed advertisement, which no fixture can fake.
        if call.call != "grant" {
            assert!(
                have.contains(&call.call),
                "{} has no valid fixture",
                call.call
            );
        }
    }
}
