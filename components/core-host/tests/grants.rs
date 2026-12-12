//! A provider joining the catalogue on the core host (`T-030-16`, part 2): its grant over the transport, decided by
//! policy, its terms kept as the operator's statement, and the reopen that reads them back.
//!
//! The provider's advertisement is the contract's own reserve fixture, made for this deployment and signed in the test
//! with a key of the test's: no crate of the conformance suites is a dependency of the core host.

mod support;

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use rutent_contracts::core_internal::{Entry, GRANT_TERMS_SHAPE};
use rutent_core_host::{CoreHost, StartRefused};
use serde_json::{Value, json};
use support::{Deployment, Under, https, serve_calls};

const PROVIDER: &str = "polygon-wallet-reserve";

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The contract's reserve advertisement, made for `deployment` `ahead` seconds from now and signed with the test's
/// provider key, in standard base64 of the bytes it was made in.
fn advertisement(deployment: &Deployment, ahead: u64) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../contracts/provider-role/fixtures/valid/advertisement-reserve-answering-hold-requests.json",
    );
    let mut ad: Value =
        serde_json::from_slice(&std::fs::read(path).expect("the fixture")).expect("JSON");
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let public = b64url(key.verifying_key().as_bytes());
    let now = rutent_core_orch::snapshot::Clock::now(&rutent_core_orch::snapshot::SystemClock);
    let made_at = rutent_core_orch::snapshot::Reading {
        seconds: now.seconds + ahead,
        ..now
    };
    ad["deployment"] =
        json!({ "name": deployment.name, "operator_key": deployment.public("operator") });
    ad["protocol_version"] = json!(rutent_contracts::provider_role::VERSION);
    ad["made_at"] = json!(made_at.timestamp().expect("a time"));
    ad["statement"]["keys"][0]["public_key"] = json!(public);
    ad["signature"]["key"] = json!(public);
    ad["signature"]["value"] = json!(b64url(&[0u8; 64]));
    let unsigned = serde_json::to_vec(&ad).expect("JSON");
    let input = rutent_contracts::provider_role::signing_input(&unsigned).expect("canonical");
    ad["signature"]["value"] = json!(b64url(&key.sign(&input).to_bytes()));
    base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&ad).expect("JSON"))
}

/// The grant's terms, as the operator states them.
fn terms() -> Value {
    json!({
        "provider": PROVIDER,
        "party": "acme",
        "expires_at": "2099-01-01T00:00:00Z",
        "categories": ["reserve"],
        "reversal_capacity": {
            "bond": { "asset": "USDC", "amount": 1_000_000, "held_by": "escrow-holder" },
            "ceiling": 500_000,
            "checked_by": "operator-login",
            "checked_at": "2026-12-04T09:00:00Z",
        },
    })
}

/// Grants the provider and receives its advertisement over the transport, by the operator's login: each answer.
fn granted(deployment: &Deployment, host: &mut CoreHost) -> (Value, Value) {
    let settings = deployment.settings();
    let (root, operator) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    let ad = advertisement(deployment, 0);
    // The provider's first advertisement is accepted only made after its grant's effect: the one it sends is made three
    // seconds ahead, after the grant and within the log's skew of its receipt.
    let fresh = advertisement(deployment, 3);
    serve_calls(host, &settings, move |at| {
        let grant = https(
            at,
            &root,
            &operator,
            "grant",
            &json!({ "role": "operator", "advertisement": ad, "terms": terms() }),
        );
        // The grant's effect is dated at the next whole second, and an advertisement is accepted only received while
        // its grant is in force: the provider's follows its grant by that second.
        std::thread::sleep(std::time::Duration::from_millis(1_100));
        let advertised = https(
            at,
            &root,
            &operator,
            "advertise",
            &json!({ "role": "operator", "advertisement": fresh }),
        );
        (grant.expect("answered").1, advertised.expect("answered").1)
    })
}

/// The statement bytes a shelved file holds: its `kept.bytes`, in base64url.
fn kept_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    let shelved: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(shelved["kept"]["bytes"].as_str()?)
        .ok()
}

/// The kept files of the grant's terms statement, in the evidence store and its copy.
fn kept_terms_files(deployment: &Deployment) -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let shape = GRANT_TERMS_SHAPE.as_bytes();
            if path.is_dir() {
                walk(&path, out);
            } else if kept_bytes(&path).is_some_and(|b| b.windows(shape.len()).any(|w| w == shape))
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&deployment.dir.join("host/evidence"), &mut out);
    walk(&deployment.dir.join("copies/evidence"), &mut out);
    out
}

/// The operator grants a provider over the transport, its terms kept first as the operator's statement, and its
/// advertisement is received and listed; the core host started again on that log reopens, its catalogue's rebuild
/// handed the grant's kept terms (before, the rebuild was handed none, skipped the grant, and the provider came back
/// ungranted).
// verifies: NFR-6
#[test]
fn log_holding_a_grant_reopens_on_the_grants_kept_terms() {
    let deployment = Deployment::new("grant-reopens");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let (grant, advertised) = granted(&deployment, &mut host);
    assert!(grant["done"]["effects"].is_array(), "{grant}");
    assert!(advertised["done"]["listed"].is_object(), "{advertised}");
    let stated_terms = host
        .log()
        .entries()
        .iter()
        .filter(|(_, e)| matches!(e, Entry::Stated(s) if s.what.statement.as_str() == GRANT_TERMS_SHAPE))
        .count();
    assert_eq!(stated_terms, 1, "the terms, stated once");
    assert!(!host.catalogue().grants_of_provider(PROVIDER).is_empty());
    drop(host);
    let host = CoreHost::start(&deployment.settings())
        .expect("the host reopens on the grant's kept terms");
    // Granted again on reopen, under the terms the operator stated: without them the rebuild would skip the grant, and
    // the provider would come back ungranted.
    let grants = host.catalogue().grants_of_provider(PROVIDER);
    assert!(!grants.is_empty(), "granted again on reopen");
    assert!(
        grants.iter().all(|g| g.party() == "acme"),
        "under the kept terms' party"
    );
}

/// The grant's kept terms are the reopen's to read back, held to the log's commitment: altered, or missing from the
/// evidence store and its copy, they give the rebuild nothing, and the log holding the grant refuses to reopen, failing
/// closed.
// verifies: NFR-6, INV-7
#[test]
fn grant_whose_kept_terms_are_missing_or_altered_refuses_the_reopen() {
    for case in ["altered", "missing"] {
        let deployment = Deployment::new(&format!("grant-terms-{case}"));
        let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
        let (grant, _) = granted(&deployment, &mut host);
        assert!(grant["done"].is_object(), "{case}: {grant}");
        drop(host);
        let files = kept_terms_files(&deployment);
        assert!(!files.is_empty(), "{case}: the terms are kept");
        for file in &files {
            if case == "altered" {
                let mut kept: Value =
                    serde_json::from_slice(&std::fs::read(file).expect("the kept terms"))
                        .expect("JSON");
                let altered = String::from_utf8(kept_bytes(file).expect("its bytes"))
                    .expect("text")
                    .replace("\"acme\"", "\"another\"");
                kept["kept"]["bytes"] = json!(b64url(altered.as_bytes()));
                std::fs::write(file, serde_json::to_vec(&kept).expect("JSON")).expect("altered");
            } else {
                std::fs::remove_file(file).expect("removed");
            }
        }
        // The host doesn't start on terms it can't trust. Altered, the evidence store refuses bytes that no longer bear
        // their commitment out as it opens; missing, the log refuses itself, since the operator's statement is verified
        // and every verified statement stays kept; and were either to pass, the rebuild would have no terms and the
        // reopen would refuse.
        match CoreHost::start(&deployment.settings()) {
            Err(StartRefused::Reopen(_) | StartRefused::Store(_)) => {}
            Err(other) => panic!("{case}: refused, but not for its terms: {other:?}"),
            Ok(_) => panic!("{case}: reopened on terms it can't trust"),
        }
    }
}

/// `terms()` with another party.
fn terms_of(party: &str) -> Value {
    let mut terms = terms();
    terms["party"] = json!(party);
    terms
}

/// Grants the provider by `login`, under `terms`: the answer.
fn grant_by(deployment: &Deployment, host: &mut CoreHost, login: &str, terms: Value) -> Value {
    let settings = deployment.settings();
    let (root, caller) = (deployment.root(), deployment.caller(login, Under::Accepted));
    let ad = advertisement(deployment, 0);
    serve_calls(host, &settings, move |at| {
        https(
            at,
            &root,
            &caller,
            "grant",
            &json!({ "role": "operator", "advertisement": ad, "terms": terms }),
        )
        .expect("answered")
        .1
    })
}

/// The parties of the provider's grants, sorted.
fn parties(host: &CoreHost) -> Vec<String> {
    let mut parties: Vec<String> = host
        .catalogue()
        .grants_of_provider(PROVIDER)
        .iter()
        .map(|g| g.party().to_owned())
        .collect();
    parties.sort();
    parties
}

/// A grant policy refuses signs and keeps no terms (the row review of #395, H1): a login without the permission asks
/// for a grant to another party, is refused, and after a restart the provider's grant still carries the terms the
/// permitted grant kept, and the log holds no terms of the refused one.
// verifies: NFR-6, REQ-AUZ-6
#[test]
fn refused_grant_changes_nothing_a_restart_reads() {
    let deployment = Deployment::new("grant-refused");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    granted(&deployment, &mut host);
    let refused = grant_by(&deployment, &mut host, "staff-login", terms_of("mallory"));
    assert!(refused["not_done"].is_string(), "{refused}");
    let stated_terms = host
        .log()
        .entries()
        .iter()
        .filter(|(_, e)| matches!(e, Entry::Stated(s) if s.what.statement.as_str() == GRANT_TERMS_SHAPE))
        .count();
    assert_eq!(stated_terms, 1, "the permitted grant's terms alone");
    drop(host);
    let host = CoreHost::start(&deployment.settings()).expect("the host reopens");
    let parties = parties(&host);
    assert!(!parties.is_empty(), "granted again on reopen");
    assert!(parties.iter().all(|p| p == "acme"), "{parties:?}");
}

/// Each grant reopens on its own terms (the row review of #395, M1): a provider granted twice, under two parties, comes
/// back with both, not both under the later's.
// verifies: NFR-6
#[test]
fn each_grant_reopens_on_its_own_terms() {
    let deployment = Deployment::new("grant-twice");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    granted(&deployment, &mut host);
    // A grant's effect is dated at a whole second: the second grant falls in a later one.
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let second = grant_by(
        &deployment,
        &mut host,
        "operator-login",
        terms_of("acme-two"),
    );
    assert!(second["done"].is_object(), "{second}");
    let before = parties(&host);
    assert!(
        before.contains(&"acme".to_owned()) && before.contains(&"acme-two".to_owned()),
        "{before:?}"
    );
    drop(host);
    let host = CoreHost::start(&deployment.settings()).expect("the host reopens");
    assert_eq!(parties(&host), before, "each grant under its own terms");
}

/// Sets every directory under `dir`, and `dir`, read-only or writable again.
fn writable(dir: &std::path::Path, yes: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            writable(&entry.path(), yes);
        }
    }
    let mode = if yes { 0o755 } else { 0o555 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).expect("its mode set");
}

/// Grants the provider by the operator's login, under `terms`, while the evidence store is read-only: the grant's
/// effects reach the log, then keeping its terms fails, and the host stops (`R-FSYNC`), as a crash between them leaves
/// it. How serving ended.
fn grant_lost_to_a_stop(
    deployment: &Deployment,
    host: &mut CoreHost,
    terms: Value,
) -> rutent_core_host::transport::Served {
    use rutent_core_host::transport::{Transport, TransportTls, serve};
    let settings = deployment.settings();
    let (root, caller) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    let ad = advertisement(deployment, 0);
    let tls = TransportTls::from_settings(&settings).expect("the transport's TLS");
    let (transport, asked) =
        Transport::start(settings.transport.listen, tls).expect("the transport listens");
    let address = transport.address();
    let calls = std::thread::spawn(move || {
        https(
            address,
            &root,
            &caller,
            "grant",
            &json!({ "role": "operator", "advertisement": ad, "terms": terms }),
        )
    });
    let served = serve(host, &asked, || calls.is_finished());
    drop(transport);
    let _ = calls.join();
    served
}

/// A grant whose terms were lost (the review of part 2, M1): its effects reached the log, then its terms couldn't be
/// kept and the host stopped, as a crash between them leaves it. A later grant of the same provider, under other terms,
/// names its own effects, so after a restart the lost one comes back ungranted, never under the later grant's party,
/// expiry, categories or capacity, which the operator never stated for it.
// verifies: NFR-6
#[test]
fn grant_whose_terms_were_lost_reopens_ungranted_even_after_a_later_grant_of_its_provider() {
    let deployment = Deployment::new("grant-terms-lost");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let evidence = deployment.dir.join("host/evidence");
    std::fs::create_dir_all(&evidence).expect("the evidence store");
    writable(&evidence, false);
    let served = grant_lost_to_a_stop(&deployment, &mut host, terms_of("acme"));
    writable(&evidence, true);
    assert!(
        matches!(served, rutent_core_host::transport::Served::Stopped(_)),
        "the host stops on the failed keep: {served:?}"
    );
    let lost: Vec<Entry> = host
        .log()
        .entries()
        .iter()
        .map(|(_, e)| e.clone())
        .collect();
    assert!(
        !lost.iter().any(
            |e| matches!(e, Entry::Stated(s) if s.what.statement.as_str() == GRANT_TERMS_SHAPE)
        ),
        "no terms reached the log"
    );
    let first = host.catalogue().grants_of_provider(PROVIDER).len();
    assert!(first > 0, "the first grant's effects reached the log");
    drop(host);
    // Reopened, the lost grant has no terms of its own and comes back ungranted.
    let mut host = CoreHost::start(&deployment.settings()).expect("the host reopens");
    assert!(parties(&host).is_empty(), "{:?}", parties(&host));
    // A grant's effect is dated at a whole second: the second grant falls in a later one.
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let second = grant_by(
        &deployment,
        &mut host,
        "operator-login",
        terms_of("acme-two"),
    );
    assert!(second["done"].is_object(), "{second}");
    // The provider's advertisement, made after the second grant's effect: the rebuild grants again only tuples an
    // accepted advertisement offers.
    let settings = deployment.settings();
    let (root, operator) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    let fresh = advertisement(&deployment, 3);
    let advertised = serve_calls(&mut host, &settings, move |at| {
        std::thread::sleep(std::time::Duration::from_millis(1_100));
        https(
            at,
            &root,
            &operator,
            "advertise",
            &json!({ "role": "operator", "advertisement": fresh }),
        )
        .expect("answered")
        .1
    });
    assert!(advertised["done"].is_object(), "{advertised}");
    let granted = parties(&host);
    assert!(
        !granted.is_empty() && granted.iter().all(|p| p == "acme-two"),
        "{granted:?}"
    );
    drop(host);
    let host = CoreHost::start(&deployment.settings()).expect("the host reopens");
    assert_eq!(
        parties(&host),
        granted,
        "the second grant alone, under its own terms: the lost one never under them"
    );
}

/// The core host's tick runs the price refresh (`T-030-16`, part 3) once the provider is granted and listed. With no
/// release of its module admitted, its tuples stay out of the snapshot Core quotes from (the catalogue leaves out a
/// tuple whose provider has no admitted module), so the refresh asks nothing and prices nothing: the tuple is quoted
/// from nothing, failing closed, and no price comes from anywhere else.
// verifies: REQ-QTE-1
#[test]
fn granted_tuple_whose_module_answers_nothing_is_quoted_from_nothing() {
    let deployment = Deployment::new("grant-refresh");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    granted(&deployment, &mut host);
    let round = host.tick();
    assert!(round.did(rutent_core_orch::schedule::Job::PriceRefresh));
    assert!(
        round.prices.iter().all(|r| r.outcome.is_err()),
        "nothing priced: {:?}",
        round.prices
    );
}

/// `advertise` is the operator's, behind the permission to grant, and bounded for each login (`C-M2`, the security
/// review's pass 1): each call keeps up to a mebibyte and appends a permanent entry before the advertisement is checked,
/// so a customer's login, or an operator's without the permission, is refused before anything is read or kept, and a
/// login that calls past its bound in a window is told to wait.
// verifies: REQ-AUZ-1
#[test]
fn advertise_is_the_operators_behind_the_permission_to_grant_and_bounded_for_each_login() {
    use rutent_core_host::grants::ADVERTISE_PER_WINDOW;
    let mut deployment = Deployment::new("advertise-held");
    deployment.settings["registers"]["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({
            "acts": "customer-login", "party": "customer-party", "kind": "person", "roles": ["customer"],
        }));
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let settings = deployment.settings();
    let root = deployment.root();
    let customer = deployment.caller("customer-login", Under::Accepted);
    let staff = deployment.caller("staff-login", Under::Accepted);
    let operator = deployment.caller("operator-login", Under::Accepted);
    let before = host.log().entries().len();
    let answers = serve_calls(&mut host, &settings, move |at| {
        // Not a real advertisement: a call past the gate is told its body isn't one (400), a call at it is refused.
        let body = |role: &str| json!({ "role": role, "advertisement": "!" });
        let mut answers = vec![
            https(at, &root, &customer, "advertise", &body("customer")),
            https(at, &root, &staff, "advertise", &body("operator")),
        ];
        for _ in 0..=ADVERTISE_PER_WINDOW {
            answers.push(https(at, &root, &operator, "advertise", &body("operator")));
        }
        answers
    });
    let statuses: Vec<u16> = answers
        .iter()
        .map(|a| a.as_ref().expect("answered").0)
        .collect();
    assert_eq!(statuses[0], 403, "a customer's login: {answers:?}");
    assert_eq!(
        statuses[1], 403,
        "an operator's login without the permission"
    );
    assert!(
        statuses[2..2 + ADVERTISE_PER_WINDOW]
            .iter()
            .all(|s| *s == 400),
        "the operator's calls reach the body: {statuses:?}"
    );
    assert_eq!(statuses[2 + ADVERTISE_PER_WINDOW], 429, "and are bounded");
    assert_eq!(
        host.log().entries().len(),
        before,
        "nothing was kept or recorded"
    );
}
