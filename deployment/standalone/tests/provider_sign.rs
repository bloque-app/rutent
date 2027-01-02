//! The provider's statements signed outside any run (`PROV-ADMIT` (1)): the release-signing command takes a provider's
//! two binaries, its module's declaration and its advertising key, and writes the bodies of `grant`, `advertise`,
//! `admit_release` and `change_release` (accept) in exactly the form the core host takes, its statements signed over
//! their RFC 8785 canonical form. It never prints or logs a key.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use rutent_standalone::provider::{self, AdvertisingKey, Body, Context, Manifest};
use rutent_standalone::util::{base64url, sha256};
use serde_json::{Value, json};

/// The advertising key's seed the tests sign with, unpadded base64url, as a seeds' file holds one.
const SEED: [u8; 32] = [7; 32];
/// The statement key's public half the declaration names.
const STATEMENT_KEY: &str = "O2onvM62pC1io6jQKm8Nc2UyFXcd4kOmOsBIoYtZ2ik";

fn seed_text() -> String {
    base64url(&SEED)
}

fn standard_base64_decode(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("not standard base64: {text}"),
        };
        bits = (bits << 6) | u32::from(v);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push(((bits >> held) & 0xff) as u8);
        }
    }
    out
}

fn base64url_decode(text: &str) -> Vec<u8> {
    standard_base64_decode(&text.replace('-', "+").replace('_', "/"))
}

/// A directory of the test's own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "rutent-provider-sign-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("keys")).expect("the scratch directory");
        Scratch(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A provider's manifest in `dir`: its key file at `mode`, its two parts, and `edit` applied to the manifest.
fn manifest_in(dir: &Scratch, mode: u32, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let key = dir.path("keys/advertising");
    // A key file left read-only by an earlier case is replaced, not written through.
    let _ = std::fs::remove_file(&key);
    std::fs::write(&key, seed_text()).expect("the key file");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode)).expect("the key's mode");
    std::fs::write(dir.path("sandboxed.wasm"), b"\0asm sandboxed part").expect("a part");
    std::fs::write(dir.path("outside.wasm"), b"\0asm outside part").expect("a part");
    let mut manifest = json!({
        "provider": "launch-stub",
        "advertising_key": "keys/advertising",
        "advertisement": {
            "provider": "launch-stub",
            "publisher": "launch-stub-publisher",
            "version": "0.1.0",
            "keys": [{ "scheme": "ed25519", "public_key": STATEMENT_KEY, "purpose": "statements" }],
            "offers": { "reserve": { "tuples": [], "declaration": {
                "can_require_user_initiated_withdrawal": true,
                "starts_routes_on_automatic_deposits": false,
                "maker": "launch-stub",
                "declared_in_version": "0.1.0",
            } } },
            "declarations": {
                "tracking": ["identifier"],
                "evidence": { "grade": 3, "availability": "unbounded" },
                "safe_retry": false,
            },
            "private_nodes": ["launch-stub-ledger"],
        },
        "declaration": {
            "provider": "launch-stub",
            "version": "1.0.0",
            "interface": "7.0.0",
            "sandboxed": { "handles": ["holding_balance"] },
            "outside": {
                "operations": [{ "name": "fetch", "destinations": ["origin"], "secrets": [] }],
                "destinations": [{
                    "name": "origin", "scheme": "https", "host": "origin.launch-stub.example", "port": 443,
                    "response_cap_bytes": 4096, "addresses": "public",
                }],
                "secrets": [],
                "calls": [],
                "sensitive_response_headers": [],
                "state": { "max_keys": 0, "max_bytes": 0 },
                "statement_key": STATEMENT_KEY,
            },
        },
        "parts": { "sandboxed": "sandboxed.wasm", "outside": "outside.wasm" },
        "terms": {
            "provider": "launch-stub",
            "party": "launch-stub-party",
            "expires_at": "2099-01-01T00:00:00Z",
            "categories": ["reserve"],
        },
        "evidence_floors": [],
    });
    edit(&mut manifest);
    let path = dir.path("manifest.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&manifest).expect("JSON"))
        .expect("the manifest");
    path
}

/// The context a statement names: a deployment's identity and its protocol version, as a run's `harness.json` holds them.
fn context_in(dir: &Scratch) -> PathBuf {
    let path = dir.path("context.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "deployment": { "name": "rutent-test", "operator_key": "b3BlcmF0b3Ita2V5LW9mLXRoZS1kZXBsb3ltZW50" },
            "protocol_version": "1.0.0",
            "callers": { "ignored": true },
        }))
        .expect("JSON"),
    )
    .expect("the context");
    path
}

/// The statement `text` holds, checked: signed by the advertising key over the canonical form of the statement without
/// its signature's value, as the contracts' signing rule gives. The statement.
fn verified(text: &[u8]) -> Value {
    let statement: Value = serde_json::from_slice(text).expect("a statement");
    let pair = Ed25519KeyPair::from_seed_unchecked(&SEED).expect("the seed");
    assert_eq!(statement["signature"]["scheme"], "ed25519");
    assert_eq!(
        statement["signature"]["key"],
        json!(base64url(pair.public_key().as_ref()))
    );
    let mut unsigned = statement.clone();
    let value = unsigned["signature"]
        .as_object_mut()
        .expect("a signature")
        .remove("value")
        .expect("a signature's value");
    // The statements' names are ASCII and their numbers integers: `serde_json`'s compact text, members in name order,
    // is their canonical form.
    let input = serde_json::to_vec(&unsigned).expect("JSON");
    UnparsedPublicKey::new(&ED25519, pair.public_key().as_ref())
        .verify(&input, &base64url_decode(value.as_str().expect("a value")))
        .expect("the signature verifies under the advertising key");
    statement
}

fn read(manifest: &Path, context: &Path) -> (Manifest, Context, AdvertisingKey) {
    let manifest = Manifest::read(manifest).expect("the manifest");
    let key = manifest.advertising_key().expect("the key");
    (manifest, Context::read(context).expect("the context"), key)
}

fn is_time(text: &Value) -> bool {
    let t = text.as_str().expect("a time");
    t.len() == 20 && t.ends_with('Z') && t.as_bytes()[10] == b'T'
}

// verifies: REQ-MDL-8
#[test]
fn the_admission_is_admit_releases_body_with_its_binaries_and_their_digests_under_a_signed_assertion()
 {
    let dir = Scratch::new("admission");
    let (manifest, context, key) = read(&manifest_in(&dir, 0o600, |_| {}), &context_in(&dir));
    let body = provider::body(Body::AdmitRelease, &manifest, &context, &key, 4).expect("the body");
    assert_eq!(
        body.as_object()
            .expect("an object")
            .keys()
            .collect::<Vec<_>>(),
        ["assertion", "outside", "role", "sandboxed"]
    );
    assert_eq!(body["role"], "operator");
    let (sandboxed, outside) = (
        standard_base64_decode(body["sandboxed"].as_str().expect("a part")),
        standard_base64_decode(body["outside"].as_str().expect("a part")),
    );
    assert_eq!(sandboxed, b"\0asm sandboxed part");
    assert_eq!(outside, b"\0asm outside part");
    let assertion = verified(&standard_base64_decode(
        body["assertion"].as_str().expect("an assertion"),
    ));
    assert_eq!(
        assertion["shape"],
        "urn:rutent:module-interface:release-assertion"
    );
    assert_eq!(assertion["maker"], "launch-stub");
    assert_eq!(assertion["deployment"]["name"], "rutent-test");
    assert_eq!(assertion["protocol_version"], "1.0.0");
    assert!(is_time(&assertion["made_at"]));
    let parts = &assertion["statement"]["parts"];
    for (part, bytes) in [("sandboxed", &sandboxed), ("outside", &outside)] {
        assert_eq!(
            parts[part],
            json!({ "format": "wasm-component", "digest": { "algorithm": "sha-256", "value": sha256(bytes) } })
        );
    }
    assert_eq!(
        assertion["statement"]["declaration"],
        Manifest::read(&dir.path("manifest.json"))
            .expect("the manifest")
            .declaration
    );
}

// verifies: REQ-MDL-8
#[test]
fn the_advertisement_carries_the_advertising_key_beside_the_statement_key_and_is_made_ahead() {
    let dir = Scratch::new("advertisement");
    let (manifest, context, key) = read(&manifest_in(&dir, 0o600, |_| {}), &context_in(&dir));
    let grant = provider::body(Body::Grant, &manifest, &context, &key, 0).expect("the grant");
    assert_eq!(grant["role"], "operator");
    assert_eq!(grant["terms"]["party"], "launch-stub-party");
    let advertise =
        provider::body(Body::Advertise, &manifest, &context, &key, 3).expect("the advertisement");
    assert_eq!(
        advertise
            .as_object()
            .expect("an object")
            .keys()
            .collect::<Vec<_>>(),
        ["advertisement", "role"]
    );
    let first = verified(&standard_base64_decode(
        grant["advertisement"].as_str().expect("an advertisement"),
    ));
    let fresh = verified(&standard_base64_decode(
        advertise["advertisement"]
            .as_str()
            .expect("an advertisement"),
    ));
    assert_eq!(fresh["shape"], "urn:rutent:provider-role:advertisement");
    assert!(
        fresh["made_at"].as_str() > first["made_at"].as_str(),
        "made three seconds ahead"
    );
    let pair = Ed25519KeyPair::from_seed_unchecked(&SEED).expect("the seed");
    assert_eq!(
        fresh["statement"]["keys"],
        json!([
            { "scheme": "ed25519", "public_key": base64url(pair.public_key().as_ref()), "purpose": "advertising" },
            { "scheme": "ed25519", "public_key": STATEMENT_KEY, "purpose": "statements" },
        ])
    );
    assert_eq!(
        fresh["statement"]["private_nodes"],
        json!(["launch-stub-ledger"])
    );
    let accept =
        provider::body(Body::Accept, &manifest, &context, &key, 0).expect("the acceptance");
    assert_eq!(
        accept,
        json!({ "role": "operator", "provider": "launch-stub", "change": {
            "accept": { "version": "1.0.0", "statement_key": STATEMENT_KEY },
        } })
    );
}

// verifies: REQ-MDL-8
#[test]
fn an_advertising_key_others_can_read_is_refused_and_never_said() {
    let dir = Scratch::new("loose-key");
    let manifest = Manifest::read(&manifest_in(&dir, 0o644, |_| {})).expect("the manifest");
    let refused = manifest
        .advertising_key()
        .expect_err("a key others can read");
    assert!(refused.contains("0600"), "{refused}");
    assert!(
        !refused.contains(&seed_text()),
        "the key was said: {refused}"
    );
    assert!(!format!("{:?}", manifest).contains(&seed_text()));
}

// verifies: REQ-MDL-8
#[test]
fn a_manifest_that_does_not_hold_together_is_refused_with_its_reason() {
    let dir = Scratch::new("mismatch");
    let advertising = base64url(
        Ed25519KeyPair::from_seed_unchecked(&SEED)
            .expect("the seed")
            .public_key()
            .as_ref(),
    );
    type Edit = fn(&mut Value, &str);
    let cases: [(Edit, &str); 6] = [
        (
            |m, _| m["declaration"]["provider"] = json!("another"),
            "the declaration is not launch-stub's",
        ),
        (
            |m, _| m["advertisement"]["provider"] = json!("another"),
            "the advertisement is not launch-stub's",
        ),
        (
            |m, _| {
                m["declaration"]["outside"]["statement_key"] = json!("bm90LXRoZS1zdGF0ZW1lbnQta2V5")
            },
            "the declaration's statement key is not one the advertisement names",
        ),
        (
            |m, key| {
                m["advertisement"]["keys"].as_array_mut().unwrap().push(
                    json!({ "scheme": "ed25519", "public_key": key, "purpose": "advertising" }),
                )
            },
            "the advertisement names an advertising key",
        ),
        (
            |m, _| m["terms"]["provider"] = json!("another"),
            "the terms are not launch-stub's",
        ),
        (|m, _| m["unknown"] = json!(true), "unknown field"),
    ];
    for (edit, reason) in cases {
        let path = manifest_in(&dir, 0o600, |m| edit(m, &advertising));
        let refused = Manifest::read(&path).expect_err(reason);
        assert!(refused.contains(reason), "{reason}: {refused}");
    }
}

// verifies: REQ-MDL-8
#[test]
fn an_advertising_key_file_must_be_exactly_0600_or_0400() {
    let dir = Scratch::new("modes");
    for mode in [0o600, 0o400] {
        let manifest = Manifest::read(&manifest_in(&dir, mode, |_| {})).expect("the manifest");
        let key = manifest.advertising_key().expect("an owner-only key reads");
        let said = format!("{key:?}");
        assert!(
            !said.contains(&seed_text()),
            "the key's Debug says its seed: {said}"
        );
        assert!(said.contains(&key.public_key()), "{said}");
    }
    // A file its owner can't read is refused at its opening.
    let manifest = Manifest::read(&manifest_in(&dir, 0o200, |_| {})).expect("the manifest");
    assert!(manifest.advertising_key().is_err());
    for mode in [0o700, 0o500, 0o644, 0o640, 0o604] {
        let manifest = Manifest::read(&manifest_in(&dir, mode, |_| {})).expect("the manifest");
        let refused = manifest
            .advertising_key()
            .expect_err("a key at another mode");
        assert!(refused.contains("0600 or 0400"), "{mode:o}: {refused}");
        assert!(!refused.contains(&seed_text()));
    }
}

// verifies: REQ-MDL-8
#[test]
fn a_statement_made_further_ahead_than_the_catalogues_skew_is_refused() {
    let dir = Scratch::new("ahead");
    let (manifest, context, key) = read(&manifest_in(&dir, 0o600, |_| {}), &context_in(&dir));
    assert!(provider::body(Body::Advertise, &manifest, &context, &key, 300).is_ok());
    for ahead in [301, u64::MAX] {
        let refused = provider::body(Body::Advertise, &manifest, &context, &key, ahead)
            .expect_err("too far ahead");
        assert!(refused.contains("300"), "{refused}");
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rutent-provider-sign"))
        .arg("advertise")
        .arg(dir.path("manifest.json"))
        .args(["--context"])
        .arg(context_in(&dir))
        .args(["--ahead", "301"])
        .output()
        .expect("the command runs");
    assert_eq!(out.status.code(), Some(1));
}

// verifies: REQ-MDL-8
#[test]
fn a_statement_names_the_deployment_by_its_name_and_operator_key_alone() {
    let dir = Scratch::new("context");
    let manifest = Manifest::read(&manifest_in(&dir, 0o600, |_| {})).expect("the manifest");
    let path = dir.path("wide-context.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "deployment": { "name": "rutent-test", "operator_key": "a2V5", "extra": "not Core's" },
            "protocol_version": "1.0.0",
        }))
        .unwrap(),
    )
    .unwrap();
    let context = Context::read(&path).expect("the context");
    let key = manifest.advertising_key().expect("the key");
    let body = provider::body(Body::Advertise, &manifest, &context, &key, 0).expect("the body");
    let ad = verified(&standard_base64_decode(
        body["advertisement"].as_str().unwrap(),
    ));
    assert_eq!(
        ad["deployment"],
        json!({ "name": "rutent-test", "operator_key": "a2V5" })
    );
}

// verifies: REQ-MDL-8
#[test]
fn a_statement_key_that_is_the_advertising_key_is_refused() {
    let dir = Scratch::new("same-key");
    let advertising = base64url(
        Ed25519KeyPair::from_seed_unchecked(&SEED)
            .expect("the seed")
            .public_key()
            .as_ref(),
    );
    let path = manifest_in(&dir, 0o600, |m| {
        m["advertisement"]["keys"][0]["public_key"] = json!(advertising);
        m["declaration"]["outside"]["statement_key"] = json!(advertising);
    });
    let (manifest, context, key) = read(&path, &context_in(&dir));
    for which in [Body::Grant, Body::Advertise, Body::AdmitRelease] {
        let refused =
            provider::body(which, &manifest, &context, &key, 0).expect_err("one key for both");
        assert!(
            refused.contains("the statement key is the advertising key"),
            "{refused}"
        );
    }
}

// verifies: REQ-MDL-8
#[test]
fn the_acceptance_reads_no_key() {
    let dir = Scratch::new("accept-no-key");
    let manifest = manifest_in(&dir, 0o644, |_| {});
    let out = Command::new(env!("CARGO_BIN_EXE_rutent-provider-sign"))
        .arg("accept")
        .arg(&manifest)
        .arg("--context")
        .arg(context_in(&dir))
        .output()
        .expect("the command runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body: Value = serde_json::from_slice(&out.stdout).expect("a body");
    assert_eq!(body["change"]["accept"]["statement_key"], STATEMENT_KEY);
}

// verifies: REQ-MDL-8
#[test]
fn the_canonical_form_sorts_members_by_utf16_and_refuses_what_it_cannot_write_exactly() {
    assert_eq!(
        provider::canonical(&json!({ "b": 1, "a": [true, null, "x\n\u{1}\"\\"], "c": -7 }))
            .unwrap(),
        br#"{"a":[true,null,"x\n\u0001\"\\"],"b":1,"c":-7}"#
    );
    // U+FF61 sorts after U+1F600 by UTF-16 code units (0xD83D < 0xFF61), before it by code points.
    assert_eq!(
        String::from_utf8(provider::canonical(&json!({ "\u{ff61}": 1, "\u{1f600}": 2 })).unwrap())
            .unwrap(),
        "{\"\u{1f600}\":2,\"\u{ff61}\":1}"
    );
    assert!(provider::canonical(&json!({ "a": 1.5 })).is_err());
    assert!(provider::canonical(&json!(9_007_199_254_740_993_u64)).is_err());
    assert!(provider::canonical(&json!("\u{fdd0}")).is_err());
}

// verifies: REQ-MDL-8
#[test]
fn the_command_writes_each_body_on_its_standard_output_and_never_the_key() {
    let dir = Scratch::new("command");
    let manifest = manifest_in(&dir, 0o600, |_| {});
    let context = context_in(&dir);
    for (body, keys) in [
        ("grant", vec!["advertisement", "role", "terms"]),
        ("advertise", vec!["advertisement", "role"]),
        (
            "admit-release",
            vec!["assertion", "outside", "role", "sandboxed"],
        ),
        ("accept", vec!["change", "provider", "role"]),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_rutent-provider-sign"))
            .arg(body)
            .arg(&manifest)
            .arg("--context")
            .arg(&context)
            .output()
            .expect("the command runs");
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(out.status.success(), "{body}: {stderr}");
        assert!(!stdout.contains(&seed_text()) && !stderr.contains(&seed_text()));
        let written: Value = serde_json::from_str(&stdout).expect("a JSON body");
        assert_eq!(
            written
                .as_object()
                .expect("an object")
                .keys()
                .collect::<Vec<_>>(),
            keys,
            "{body}"
        );
    }
    // A key others can read: refused, exit 1, and the key not said.
    let loose = Scratch::new("command-loose");
    let out = Command::new(env!("CARGO_BIN_EXE_rutent-provider-sign"))
        .arg("admit-release")
        .arg(manifest_in(&loose, 0o640, |_| {}))
        .arg("--context")
        .arg(context_in(&loose))
        .output()
        .expect("the command runs");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&out.stderr).contains(&seed_text()));
    // A usage error: exit 2.
    let out = Command::new(env!("CARGO_BIN_EXE_rutent-provider-sign"))
        .arg("sign-everything")
        .output()
        .expect("the command runs");
    assert_eq!(out.status.code(), Some(2));
}
