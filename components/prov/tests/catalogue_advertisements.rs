//! Advertisements and the key history the catalogue keeps (`T-012-02`; `REQ-CAT-2`, `REQ-PRT-1`, `THR-4`,
//! `THR-8`).

mod common;

use common::*;
use ed25519_dalek::SigningKey;
use rutent_contracts::provider_role::{
    Advertisement, KeyPurpose, PublicKey, RESULT_SHAPE, RuleViolation, SignatureScheme,
    SigningKey as ListedKey, VERSION,
};
use rutent_prov::catalogue::{
    Catalogue, DEFAULT_CLOCK_SKEW_SECONDS, Instant, JoinRefusal, SignatureError, StatementRefusal,
};

const NOW: Instant = Instant(2_000);

/// A catalogue serving the tests' deployment, with a grant of `bridge-pay`.
fn catalogue() -> Catalogue {
    let mut catalogue = Catalogue::new();
    catalogue.set_context(deployment(), VERSION);
    catalogue
        .grant(grant(
            "g-1",
            "bridge-pay",
            rutent_prov::catalogue::tuples_of(&ramp_advertisement()),
            100_000,
        ))
        .unwrap();
    catalogue
}

/// A catalogue where the operator trusts `bridge-pay`'s advertising key.
fn trusting() -> Catalogue {
    let mut catalogue = catalogue();
    catalogue
        .trust_advertising_key("g-1", public_key(&advertising_key("bridge-pay")))
        .unwrap();
    catalogue
}

fn listed(key: &SigningKey, purpose: KeyPurpose) -> ListedKey {
    ListedKey {
        scheme: SignatureScheme::Ed25519,
        public_key: public_key(key),
        purpose,
    }
}

/// The ramp advertisement, signed with `signer`, listing `keys`, dated `made_at`.
fn bytes(keys: Vec<ListedKey>, made_at: u64, signer: &SigningKey) -> Vec<u8> {
    advertisement_bytes(&ramp_advertisement(), Some(keys), Instant(made_at), signer)
}

fn adv(n: u8) -> SigningKey {
    signing_key("bridge-pay-advertising", n)
}

fn stm(n: u8) -> SigningKey {
    signing_key("bridge-pay-statements", n)
}

fn keys(advertising: &[&SigningKey], statements: &[&SigningKey]) -> Vec<ListedKey> {
    advertising
        .iter()
        .map(|k| listed(k, KeyPurpose::Advertising))
        .chain(statements.iter().map(|k| listed(k, KeyPurpose::Statements)))
        .collect()
}

/// A catalogue that trusts `adv(1)` for `bridge-pay`, and has accepted its first advertisement, {adv(1), stm(1)},
/// made at 2 000.
fn first_accepted() -> Catalogue {
    let mut catalogue = catalogue();
    catalogue
        .trust_advertising_key("g-1", public_key(&adv(1)))
        .unwrap();
    catalogue
        .join(&bytes(keys(&[&adv(1)], &[&stm(1)]), 2_000, &adv(1)), NOW)
        .expect("a first advertisement signed with a granted key");
    catalogue
}

fn made_by(maker: &str, made_at: u64, signer: &SigningKey, shape: &str) -> Vec<u8> {
    sign_json(
        serde_json::json!({
            "deployment": {"name": "rutent-test", "operator_key": deployment().operator_key.as_str()},
            "protocol_version": VERSION,
            "shape": shape,
            "maker": maker,
            "made_at": Instant(made_at).rfc3339().unwrap(),
            "signature": {"scheme": "ed25519", "key": "", "value": ""},
            "statement": {}
        }),
        signer,
    )
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn advertisement_dated_too_far_ahead_of_the_catalogues_clock_is_refused() {
    let skew = DEFAULT_CLOCK_SKEW_SECONDS;
    let ahead = |made_at: &str| {
        let mut catalogue = trusting();
        let ad = advertisement_bytes_at(
            &ramp_advertisement(),
            None,
            made_at,
            &advertising_key("bridge-pay"),
        );
        let refusal = catalogue.join(&ad, NOW);
        (refusal, catalogue.advertisement_history("bridge-pay").len())
    };
    let exactly = Instant(NOW.0 + skew).rfc3339().unwrap();
    assert_eq!(ahead(&exactly), (Ok(()), 1));

    let one_more = Instant(NOW.0 + skew + 1).rfc3339().unwrap();
    assert_eq!(
        ahead(&one_more),
        (
            Err(JoinRefusal::DatedTooFarAhead {
                latest_allowed: Instant(NOW.0 + skew)
            }),
            0
        )
    );
    // A fraction of a second past the bound counts as the next second.
    let fraction = exactly.replace('Z', ".001Z");
    assert_eq!(ahead(&fraction).1, 0);
    // The year 9999: no later advertisement could ever pass it.
    assert_eq!(ahead("9999-12-31T23:59:59Z").1, 0);
}

// verifies: REQ-CAT-2
#[test]
fn skew_is_the_operators_to_set_and_counts_from_the_callers_clock() {
    let mut catalogue = trusting();
    catalogue.set_clock_skew(0);
    assert_eq!(catalogue.clock_skew(), 0);
    let ad = |made_at| {
        bytes(
            keys_of_bridge_pay(),
            made_at,
            &advertising_key("bridge-pay"),
        )
    };
    assert!(matches!(
        catalogue.join(&ad(NOW.0 + 1), NOW),
        Err(JoinRefusal::DatedTooFarAhead { .. })
    ));
    // The same advertisement is fine on a clock that has caught up, and a stale clock refuses it.
    assert_eq!(catalogue.join(&ad(NOW.0 + 1), Instant(NOW.0 + 1)), Ok(()));
}

fn keys_of_bridge_pay() -> Vec<ListedKey> {
    keys_of("bridge-pay")
}

// verifies: REQ-CAT-2
#[test]
fn advertisement_no_newer_than_the_last_accepted_is_refused() {
    let mut catalogue = first_accepted();
    let same_time = bytes(keys(&[&adv(1)], &[&stm(1)]), 2_000, &adv(1));
    let older = bytes(keys(&[&adv(1)], &[&stm(1)]), 1_999, &adv(1));
    for refused in [same_time, older] {
        let Err(JoinRefusal::NotASuccessor(violations)) = catalogue.join(&refused, NOW) else {
            panic!("a replay is refused");
        };
        assert!(violations.contains(&RuleViolation::SuccessorNotNewer));
    }
    assert_eq!(catalogue.advertisement_history("bridge-pay").len(), 1);

    let newer = bytes(keys(&[&adv(1)], &[&stm(1)]), 2_001, &adv(1));
    assert_eq!(catalogue.join(&newer, NOW), Ok(()));
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn replayed_advertisement_does_not_bring_back_a_retired_statements_key() {
    let mut catalogue = first_accepted();
    let v1 = bytes(keys(&[&adv(1)], &[&stm(1)]), 2_000, &adv(1));
    let v2 = bytes(keys(&[&adv(1)], &[&stm(2)]), 2_001, &adv(1));
    assert_eq!(catalogue.join(&v2, NOW), Ok(()));
    // v1 is public and validly signed; it is not newer, so it is not accepted again.
    assert!(catalogue.join(&v1, NOW).is_err());
    let held = catalogue.accepted_advertisement("bridge-pay").unwrap();
    assert!(
        held.statement
            .keys
            .iter()
            .all(|k| k.public_key != public_key(&stm(1)))
    );
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn dropped_statements_key_is_never_listed_again() {
    let mut catalogue = first_accepted();
    let v2 = bytes(keys(&[&adv(1)], &[&stm(2)]), 2_001, &adv(1));
    assert_eq!(catalogue.join(&v2, NOW), Ok(()));
    // A fresh advertisement, newer than both, signed with the right key, lists the dropped key again.
    let v3 = bytes(keys(&[&adv(1)], &[&stm(1), &stm(2)]), 2_002, &adv(1));
    assert_eq!(
        catalogue.join(&v3, NOW),
        Err(JoinRefusal::DroppedKeyRelisted(public_key(&stm(1))))
    );
    // Under the other purpose too.
    let v3 = bytes(keys(&[&adv(1), &stm(1)], &[&stm(2)]), 2_002, &adv(1));
    assert!(catalogue.join(&v3, NOW).is_err());
    assert_eq!(catalogue.advertisement_history("bridge-pay").len(), 2);
    // A key that was never dropped can be kept.
    let v3 = bytes(keys(&[&adv(1)], &[&stm(2), &stm(3)]), 2_002, &adv(1));
    assert_eq!(catalogue.join(&v3, NOW), Ok(()));
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn key_once_used_for_statements_is_never_accepted_for_advertising_in_any_deployment() {
    // dex-pool's accepted advertisement lists stm_dex for statements.
    let mut catalogue = first_accepted();
    catalogue
        .grant(grant(
            "g-2",
            "dex-pool",
            rutent_prov::catalogue::tuples_of(&exchange_advertisement()),
            100_000,
        ))
        .unwrap();
    let dex_key = advertising_key("dex-pool");
    let stm_dex = statements_key("dex-pool");
    catalogue
        .trust_advertising_key("g-2", public_key(&dex_key))
        .unwrap();
    let ad = advertisement_bytes(
        &exchange_advertisement(),
        Some(keys(&[&dex_key], &[&stm_dex])),
        Instant(2_000),
        &dex_key,
    );
    assert_eq!(catalogue.join(&ad, NOW), Ok(()));

    // The operator's grant can't vouch for it.
    assert_eq!(
        catalogue.trust_advertising_key("g-1", public_key(&stm_dex)),
        Err(rutent_prov::catalogue::CatalogueError::KeyIsAStatementsKey)
    );
    // bridge-pay's successor, signed with the key it has, adds that key for advertising: refused, whoever
    // vouched for what.
    let adds =
        |key: &SigningKey, made_at: u64| bytes(keys(&[&adv(1), key], &[&stm(1)]), made_at, &adv(1));
    assert_eq!(
        catalogue.join(&adds(&stm_dex, 2_001), NOW),
        Err(JoinRefusal::AdvertisingKeyIsAStatementsKey(public_key(
            &stm_dex
        )))
    );
    assert_eq!(catalogue.advertisement_history("bridge-pay").len(), 1);

    // A key a release declared as its statement key, in any deployment, is a statements key too.
    let declared = signing_key("a release's statement key", 1);
    assert_eq!(catalogue.join(&adds(&declared, 2_001), NOW), Ok(()));
    let declared_later = signing_key("a release's statement key", 2);
    catalogue
        .record_statement_key(&public_key(&declared_later))
        .unwrap();
    assert_eq!(
        catalogue.join(&adds(&declared_later, 2_002), NOW),
        Err(JoinRefusal::AdvertisingKeyIsAStatementsKey(public_key(
            &declared_later
        )))
    );
    // And a key that is already an advertising key can't be recorded as a release's statement key.
    assert_eq!(
        catalogue.record_statement_key(&public_key(&declared)),
        Err(rutent_prov::catalogue::CatalogueError::KeyIsAnAdvertisingKey)
    );
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn advertising_key_is_never_listed_as_a_statements_key_by_another_provider() {
    let mut catalogue = first_accepted();
    catalogue
        .grant(grant(
            "g-2",
            "dex-pool",
            rutent_prov::catalogue::tuples_of(&exchange_advertisement()),
            100_000,
        ))
        .unwrap();
    let dex_key = advertising_key("dex-pool");
    catalogue
        .trust_advertising_key("g-2", public_key(&dex_key))
        .unwrap();
    // dex-pool lists bridge-pay's advertising key for statements, which would lock bridge-pay out of its own key.
    let ad = advertisement_bytes(
        &exchange_advertisement(),
        Some(keys(&[&dex_key], &[&adv(1)])),
        Instant(2_000),
        &dex_key,
    );
    assert_eq!(
        catalogue.join(&ad, NOW),
        Err(JoinRefusal::StatementsKeyIsAnAdvertisingKey(public_key(
            &adv(1)
        )))
    );
    let successor = bytes(keys(&[&adv(1)], &[&stm(1), &stm(2)]), 2_001, &adv(1));
    assert_eq!(catalogue.join(&successor, NOW), Ok(()));
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn refused_advertisement_leaves_no_trace_in_the_key_history() {
    let mut catalogue = first_accepted();
    // A refused advertisement that lists a key for statements ...
    let bad = bytes(keys(&[&adv(1)], &[&stm(1), &stm(5)]), 2_001, &adv(2));
    assert!(catalogue.join(&bad, NOW).is_err());
    // ... does not make that key a statements key anywhere.
    let advertising = signing_key("later", 1);
    assert_eq!(catalogue.record_statement_key(&public_key(&stm(5))), Ok(()));
    assert!(
        catalogue
            .record_statement_key(&public_key(&advertising))
            .is_ok()
    );
    assert_eq!(catalogue.advertisement_history("bridge-pay").len(), 1);
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn first_advertisement_vouches_for_nothing_by_listing_its_own_key() {
    // The operator granted no key: an advertisement signed by the key it lists is not trusted.
    let mut catalogue = catalogue();
    let own = bytes(keys_of_bridge_pay(), 2_000, &advertising_key("bridge-pay"));
    assert_eq!(
        catalogue.join(&own, NOW),
        Err(JoinRefusal::NotSignedWithAGrantedKey)
    );
    // The operator granted another key, and the advertisement is signed with a key it lists that isn't it.
    catalogue
        .trust_advertising_key("g-1", public_key(&adv(7)))
        .unwrap();
    assert_eq!(
        catalogue.join(&own, NOW),
        Err(JoinRefusal::NotSignedWithAGrantedKey)
    );
    // Signed with the granted key, it lists one the operator never named: refused.
    let extra = bytes(keys(&[&adv(7), &adv(8)], &[&stm(1)]), 2_000, &adv(7));
    assert_eq!(
        catalogue.join(&extra, NOW),
        Err(JoinRefusal::AdvertisingKeyNotGranted(public_key(&adv(8))))
    );
    assert!(catalogue.accepted_advertisement("bridge-pay").is_none());
    let right = bytes(keys(&[&adv(7)], &[&stm(1)]), 2_000, &adv(7));
    assert_eq!(catalogue.join(&right, NOW), Ok(()));
}

// verifies: REQ-CAT-2
#[test]
fn trust_in_a_key_needs_a_grant_in_force() {
    let mut catalogue = trusting();
    assert_eq!(
        catalogue.trust_advertising_key("no-such-grant", public_key(&adv(1))),
        Err(rutent_prov::catalogue::CatalogueError::UnknownGrant(
            "no-such-grant".into()
        ))
    );
    // The grant lapses: its keys are trusted no longer.
    let ad = bytes(
        keys_of_bridge_pay(),
        200_000,
        &advertising_key("bridge-pay"),
    );
    assert_eq!(
        catalogue.join(&ad, Instant(200_000)),
        Err(JoinRefusal::NoGrantInForce)
    );
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn successor_is_accepted_only_through_the_last_accepted_advertisements_advertising_key() {
    let mut catalogue = first_accepted();
    // Signed with a key it adds itself.
    let own = bytes(keys(&[&adv(1), &adv(2)], &[&stm(1)]), 2_001, &adv(2));
    let Err(JoinRefusal::NotASuccessor(violations)) = catalogue.join(&own, NOW) else {
        panic!("a key the successor adds itself can't sign it");
    };
    assert!(violations.contains(&RuleViolation::SuccessorNotSignedWithPreviousAdvertisingKey));
    // Signed with the accepted advertisement's statements key.
    let with_statements = bytes(keys(&[&adv(1)], &[&stm(1)]), 2_001, &stm(1));
    assert!(catalogue.join(&with_statements, NOW).is_err());
    assert_eq!(catalogue.advertisement_history("bridge-pay").len(), 1);

    // Adding a new advertising key, signed with the old, is accepted; then the old one can be retired, signed
    // with either.
    let add = bytes(keys(&[&adv(1), &adv(2)], &[&stm(1)]), 2_001, &adv(1));
    assert_eq!(catalogue.join(&add, NOW), Ok(()));
    let retire = bytes(keys(&[&adv(2)], &[&stm(1)]), 2_002, &adv(2));
    assert_eq!(catalogue.join(&retire, NOW), Ok(()));
    // The retired key signs no more.
    let after = bytes(keys(&[&adv(2)], &[&stm(1)]), 2_003, &adv(1));
    assert!(catalogue.join(&after, NOW).is_err());
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn advertisement_signed_by_its_own_statements_key_is_refused() {
    let mut catalogue = trusting();
    let ad = bytes(keys(&[&adv(1)], &[&stm(1)]), 2_000, &stm(1));
    assert!(matches!(
        catalogue.join(&ad, NOW),
        Err(JoinRefusal::Invalid(v)) if v.contains(&RuleViolation::SignedWithStatementsKey)
    ));
}

// verifies: REQ-CAT-2
#[test]
fn fresh_grant_recovers_a_provider_that_lost_every_advertising_key() {
    let mut catalogue = first_accepted();
    // adv(1) is lost, and an advertisement signed with adv(2) isn't a successor.
    let recovery = bytes(keys(&[&adv(2)], &[&stm(1)]), 2_100, &adv(2));
    assert!(matches!(
        catalogue.join(&recovery, Instant(2_100)),
        Err(JoinRefusal::NotSignedWithAGrantedKey | JoinRefusal::NotASuccessor(_))
    ));
    // The operator grants again, naming the new key.
    let mut fresh = grant(
        "g-2",
        "bridge-pay",
        rutent_prov::catalogue::tuples_of(&ramp_advertisement()),
        100_000,
    )
    .terms();
    fresh.granted_at = Instant(2_050);
    catalogue
        .grant(rutent_prov::catalogue::Grant::new(fresh).unwrap())
        .unwrap();
    catalogue
        .trust_advertising_key("g-2", public_key(&adv(2)))
        .unwrap();
    assert_eq!(catalogue.join(&recovery, Instant(2_100)), Ok(()));
    // The old key no longer signs successors.
    let old = bytes(keys(&[&adv(2)], &[&stm(1)]), 2_101, &adv(1));
    assert!(catalogue.join(&old, Instant(2_101)).is_err());
    // A recovery is no replay either: it is dated after the last accepted.
    let replay = bytes(keys(&[&adv(2)], &[&stm(1)]), 2_000, &adv(2));
    assert!(catalogue.join(&replay, Instant(2_101)).is_err());
}

// verifies: REQ-PRT-1, THR-8
#[test]
fn advertisement_of_another_deployment_or_protocol_version_is_refused() {
    let ad = bytes(keys_of_bridge_pay(), 2_000, &advertising_key("bridge-pay"));
    let mut catalogue = trusting();
    let other = rutent_contracts::provider_role::Deployment {
        name: "another-deployment".into(),
        operator_key: deployment().operator_key,
    };
    catalogue.set_context(other, VERSION);
    assert!(matches!(
        catalogue.join(&ad, NOW),
        Err(JoinRefusal::WrongContext(_))
    ));
    catalogue.set_context(deployment(), "1.0.0");
    assert!(matches!(
        catalogue.join(&ad, NOW),
        Err(JoinRefusal::WrongContext(_))
    ));
    catalogue.set_context(deployment(), VERSION);
    assert_eq!(catalogue.join(&ad, NOW), Ok(()));
}

// verifies: REQ-PRT-1
#[test]
fn catalogue_told_no_deployment_joins_nothing() {
    let mut catalogue = Catalogue::new();
    let ad = bytes(keys_of_bridge_pay(), 2_000, &advertising_key("bridge-pay"));
    assert_eq!(catalogue.join(&ad, NOW), Err(JoinRefusal::NoContext));
}

// verifies: REQ-PRT-1, THR-8
#[test]
fn advertisement_with_a_bad_signature_is_refused() {
    let mut catalogue = trusting();
    let ad = bytes(keys_of_bridge_pay(), 2_000, &advertising_key("bridge-pay"));
    let text = String::from_utf8(ad.clone()).unwrap();
    // Another version string: the signature no longer covers the statement.
    let tampered = text.replacen("\"version\":\"2.0.0\"", "\"version\":\"2.0.1\"", 1);
    assert_ne!(tampered, text);
    assert_eq!(
        catalogue.join(tampered.as_bytes(), NOW),
        Err(JoinRefusal::BadSignature(SignatureError::DoesNotVerify))
    );
    // A signature in a non-canonical encoding: its last character changed to another that writes the same bytes.
    let value: serde_json::Value = serde_json::from_slice(&ad).unwrap();
    let signature = value["signature"]["value"].as_str().unwrap();
    let last = signature.chars().last().unwrap();
    assert!("AQgw".contains(last));
    let alias = 'B';
    let aliased = text.replacen(signature, &format!("{}{alias}", &signature[..85]), 1);
    assert_eq!(
        catalogue.join(aliased.as_bytes(), NOW),
        Err(JoinRefusal::BadSignature(SignatureError::SignatureEncoding))
    );
    // A member named twice has no signing input.
    let doubled = text.replacen(
        "\"maker\":\"bridge-pay\"",
        "\"maker\":\"bridge-pay\",\"maker\":\"x\"",
        1,
    );
    assert!(matches!(
        catalogue.join(doubled.as_bytes(), NOW),
        Err(JoinRefusal::NoSigningInput(_) | JoinRefusal::Unreadable(_))
    ));
    assert!(catalogue.accepted_advertisement("bridge-pay").is_none());
    assert_eq!(catalogue.join(&ad, NOW), Ok(()));
}

// verifies: REQ-PRT-1
#[test]
fn small_order_public_key_in_an_advertisement_is_refused() {
    let mut catalogue = trusting();
    let identity = PublicKey::new(base64url(&{
        let mut b = [0u8; 32];
        b[0] = 1;
        b
    }))
    .unwrap();
    let mut listed_keys = keys_of_bridge_pay();
    listed_keys.push(ListedKey {
        scheme: SignatureScheme::Ed25519,
        public_key: identity.clone(),
        purpose: KeyPurpose::Statements,
    });
    let ad = bytes(listed_keys, 2_000, &advertising_key("bridge-pay"));
    assert_eq!(
        catalogue.join(&ad, NOW),
        Err(JoinRefusal::ListedKeyRefused {
            key: identity,
            why: SignatureError::KeySmallOrder
        })
    );
}

// verifies: REQ-PRT-1, THR-8
#[test]
fn statement_is_checked_against_the_accepted_advertisement_and_the_key_valid_at_its_time() {
    let mut catalogue = first_accepted();
    let v2 = bytes(keys(&[&adv(1)], &[&stm(2)]), 3_000, &adv(1));
    assert_eq!(catalogue.join(&v2, Instant(3_000)), Ok(()));
    let at = Instant(4_000);
    let result = |made_at: u64, key: &SigningKey| made_by("bridge-pay", made_at, key, RESULT_SHAPE);

    // From the second advertisement on, stm(2) is the statements key and stm(1) is retired.
    assert_eq!(
        catalogue.verify_statement(&result(3_500, &stm(2)), at),
        Ok(())
    );
    assert_eq!(
        catalogue.verify_statement(&result(3_500, &stm(1)), at),
        Err(StatementRefusal::KeyNotInForce)
    );
    // A key not yet listed can't sign a statement dated before it was.
    assert_eq!(
        catalogue.verify_statement(&result(2_500, &stm(2)), at),
        Err(StatementRefusal::KeyNotInForce)
    );
    // Before any advertisement there was no key at all.
    assert_eq!(
        catalogue.verify_statement(&result(1_000, &stm(1)), at),
        Err(StatementRefusal::NoAdvertisementThen)
    );
    // A statements key signs no advertisement, and an advertising key signs no result.
    assert_eq!(
        catalogue.verify_statement(&result(3_500, &adv(1)), at),
        Err(StatementRefusal::KeyNotInForce)
    );
    let advertisement = made_by(
        "bridge-pay",
        3_500,
        &stm(2),
        rutent_contracts::provider_role::ADVERTISEMENT_SHAPE,
    );
    assert_eq!(
        catalogue.verify_statement(&advertisement, at),
        Err(StatementRefusal::KeyNotInForce)
    );
    // Another provider's statement is checked against its own history.
    assert_eq!(
        catalogue.verify_statement(&made_by("dex-pool", 3_500, &stm(2), RESULT_SHAPE), at),
        Err(StatementRefusal::NoAdvertisementThen)
    );
}

// verifies: REQ-PRT-1, THR-4
#[test]
fn retired_key_cannot_sign_a_backdated_statement_or_release_assertion() {
    let mut catalogue = first_accepted();
    // The advertising key adv(1) is retired for adv(2), and the statements key stm(1) for stm(2).
    let add = bytes(keys(&[&adv(1), &adv(2)], &[&stm(1)]), 3_000, &adv(1));
    assert_eq!(catalogue.join(&add, Instant(3_000)), Ok(()));
    let retire = bytes(keys(&[&adv(2)], &[&stm(2)]), 3_001, &adv(2));
    assert_eq!(catalogue.join(&retire, Instant(3_001)), Ok(()));
    let at = Instant(4_000);
    // Leaked after its retirement, each signs a statement dated while it was in force, received now.
    let assertion = made_by(
        "bridge-pay",
        2_500,
        &adv(1),
        rutent_contracts::module_interface::RELEASE_ASSERTION_SHAPE,
    );
    assert_eq!(
        catalogue.verify_statement(&assertion, at),
        Err(StatementRefusal::KeyNotInForce)
    );
    let result = made_by("bridge-pay", 2_500, &stm(1), RESULT_SHAPE);
    assert_eq!(
        catalogue.verify_statement(&result, at),
        Err(StatementRefusal::KeyNotInForce)
    );
    // The key in force signs.
    let assertion = made_by(
        "bridge-pay",
        3_500,
        &adv(2),
        rutent_contracts::module_interface::RELEASE_ASSERTION_SHAPE,
    );
    assert_eq!(catalogue.verify_statement(&assertion, at), Ok(()));
}

// verifies: REQ-PRT-1, THR-8
#[test]
fn statement_of_another_deployment_or_protocol_version_does_not_verify() {
    let catalogue = first_accepted();
    let at = Instant(3_000);
    let envelope = |deployment: serde_json::Value, protocol: &str| {
        sign_json(
            serde_json::json!({
                "deployment": deployment,
                "protocol_version": protocol,
                "shape": RESULT_SHAPE,
                "maker": "bridge-pay",
                "made_at": Instant(2_500).rfc3339().unwrap(),
                "signature": {"scheme": "ed25519", "key": "", "value": ""},
                "statement": {}
            }),
            &stm(1),
        )
    };
    let here = serde_json::to_value(deployment()).unwrap();
    assert_eq!(
        catalogue.verify_statement(&envelope(here.clone(), VERSION), at),
        Ok(())
    );

    let mut renamed = here.clone();
    renamed["name"] = "another-deployment".into();
    let mut rekeyed = here.clone();
    rekeyed["operator_key"] = base64url(&[9u8; 32]).into();
    for other in [renamed, rekeyed] {
        assert_eq!(
            catalogue.verify_statement(&envelope(other, VERSION), at),
            Err(StatementRefusal::WrongContext)
        );
    }
    assert_eq!(
        catalogue.verify_statement(&envelope(here, "1.0.0"), at),
        Err(StatementRefusal::WrongContext)
    );
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn advertising_key_the_operator_trusts_cannot_be_listed_for_statements_first() {
    let mut catalogue = catalogue();
    catalogue
        .grant(grant(
            "g-2",
            "dex-pool",
            rutent_prov::catalogue::tuples_of(&exchange_advertisement()),
            100_000,
        ))
        .unwrap();
    let dex_key = advertising_key("dex-pool");
    catalogue
        .trust_advertising_key("g-2", public_key(&dex_key))
        .unwrap();
    catalogue
        .trust_advertising_key("g-1", public_key(&adv(1)))
        .unwrap();
    // dex-pool lists bridge-pay's trusted key for statements before bridge-pay's first advertisement lands.
    let ad = advertisement_bytes(
        &exchange_advertisement(),
        Some(keys(&[&dex_key], &[&adv(1)])),
        Instant(2_000),
        &dex_key,
    );
    assert_eq!(
        catalogue.join(&ad, NOW),
        Err(JoinRefusal::StatementsKeyIsAnAdvertisingKey(public_key(
            &adv(1)
        )))
    );
    assert_eq!(
        catalogue.record_statement_key(&public_key(&adv(1))),
        Err(rutent_prov::catalogue::CatalogueError::KeyIsAnAdvertisingKey)
    );
    // bridge-pay's first advertisement is not locked out.
    let first = bytes(keys(&[&adv(1)], &[&stm(1)]), 2_000, &adv(1));
    assert_eq!(catalogue.join(&first, NOW), Ok(()));
}

// verifies: REQ-CAT-2, THR-4, THR-8
#[test]
fn statements_key_of_another_deployment_is_never_accepted_for_advertising() {
    // Another deployment's advertisements are refused, so its keys reach this catalogue only as a release's
    // declared statement key: recorded, they can't be listed for advertising here.
    let mut catalogue = first_accepted();
    let mut elsewhere = deployment();
    elsewhere.name = "another-deployment".into();
    let foreign = signing_key("another deployment's statements key", 1);
    let foreign_ad = {
        let mut ad = ramp_advertisement();
        ad.keys = keys(&[&adv(1)], &[&foreign]);
        let statement = rutent_contracts::provider_role::Statement {
            deployment: elsewhere,
            protocol_version: VERSION.into(),
            shape: rutent_contracts::provider_role::ADVERTISEMENT_SHAPE.into(),
            maker: ad.provider.clone(),
            made_at: Instant(2_100).rfc3339().unwrap(),
            signature: rutent_contracts::provider_role::Signature {
                scheme: SignatureScheme::Ed25519,
                key: public_key(&adv(1)),
                value: base64url(&[0u8; 64]),
            },
            statement: ad,
        };
        sign_json(serde_json::to_value(&statement).unwrap(), &adv(1))
    };
    assert!(matches!(
        catalogue.join(&foreign_ad, NOW),
        Err(JoinRefusal::WrongContext(_))
    ));
    catalogue
        .record_statement_key(&public_key(&foreign))
        .unwrap();
    let adds = bytes(keys(&[&adv(1), &foreign], &[&stm(1)]), 2_001, &adv(1));
    assert_eq!(
        catalogue.join(&adds, NOW),
        Err(JoinRefusal::AdvertisingKeyIsAStatementsKey(public_key(
            &foreign
        )))
    );
}

// verifies: REQ-PRT-1, THR-8
#[test]
fn statement_dated_too_far_ahead_of_the_callers_clock_is_refused() {
    let catalogue = first_accepted();
    let ahead = made_by("bridge-pay", 5_000, &stm(1), RESULT_SHAPE);
    assert_eq!(
        catalogue.verify_statement(&ahead, Instant(5_000 - DEFAULT_CLOCK_SKEW_SECONDS - 1)),
        Err(StatementRefusal::DatedTooFarAhead)
    );
    assert_eq!(
        catalogue.verify_statement(&ahead, Instant(5_000 - DEFAULT_CLOCK_SKEW_SECONDS)),
        Ok(())
    );
}

// verifies: REQ-PRT-1
#[test]
fn statement_with_a_bad_signature_does_not_verify() {
    let catalogue = first_accepted();
    let sent = made_by("bridge-pay", 2_500, &stm(1), RESULT_SHAPE);
    let text = String::from_utf8(sent).unwrap();
    let tampered = text.replacen("\"statement\":{}", "\"statement\":{\"x\":1}", 1);
    assert_eq!(
        catalogue.verify_statement(tampered.as_bytes(), Instant(3_000)),
        Err(StatementRefusal::BadSignature(
            SignatureError::DoesNotVerify
        ))
    );
    assert!(matches!(
        catalogue.verify_statement(b"{}", Instant(3_000)),
        Err(StatementRefusal::Unreadable(_))
    ));
}

// verifies: REQ-QTE-4, REQ-CAT-2
#[test]
fn figures_age_counts_from_the_advertisements_made_at() {
    let made_at = Instant(JOINED_AT.0 - 100);
    let catalogue = acme_catalogue_made_at(&[ramp_advertisement()], made_at);
    let built = catalogue.snapshot("snap-1", JOINED_AT).unwrap();
    assert!(!built.snapshot.figures.is_empty());
    for figure in &built.snapshot.figures {
        assert_eq!(figure.age_seconds.get(), 100);
    }
    // Dated a little ahead of the clock, within the skew: no age yet.
    let catalogue = acme_catalogue_made_at(&[ramp_advertisement()], Instant(JOINED_AT.0 + 30));
    let built = catalogue.snapshot("snap-1", JOINED_AT).unwrap();
    assert!(
        built
            .snapshot
            .figures
            .iter()
            .all(|f| f.age_seconds.get() == 0)
    );
}

// verifies: REQ-CAT-8, REQ-CAT-2
#[test]
fn accepted_advertisements_are_kept_for_the_whole_history() {
    let mut catalogue = first_accepted();
    let v2 = bytes(keys(&[&adv(1)], &[&stm(2)]), 2_001, &adv(1));
    assert_eq!(catalogue.join(&v2, NOW), Ok(()));
    let history = catalogue.advertisement_history("bridge-pay");
    assert_eq!(history.len(), 2);
    assert!(history[0].made_at < history[1].made_at);
    let _: &Advertisement = &history[0].statement;
    assert!(catalogue.advertisement_history("nobody").is_empty());
}

/// `bytes` re-signed with `signer` under protocol `version`: a provider that has not moved to the current one.
fn under(version: &str, bytes: &[u8], signer: &SigningKey) -> Vec<u8> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).expect("a statement");
    value["protocol_version"] = version.into();
    sign_json(value, signer)
}

/// The catalogue, with 3.0.0 in force until 5 000.
fn cutting_over() -> Catalogue {
    let mut catalogue = first_accepted();
    catalogue.set_cutover("3.0.0", &Instant(5_000).rfc3339().unwrap());
    catalogue
}

fn result_under(version: &str, made_at: u64) -> Vec<u8> {
    let mut value: serde_json::Value =
        serde_json::from_slice(&made_by("bridge-pay", made_at, &stm(1), RESULT_SHAPE)).unwrap();
    value["protocol_version"] = version.into();
    sign_json(value, &stm(1))
}

/// A provider that has not moved to the current protocol version by its cutover date is a holdout: what it says under
/// the old version is void from the date on, judged at the reader's clock and never at its own `made_at`, so dating it
/// back doesn't bring it in (`REQ-PRT-4`, `THR-64`).
// verifies: REQ-PRT-4, THR-64
#[test]
fn a_holdout_at_a_cutover_is_refused_after_its_date() {
    let ad = under(
        "3.0.0",
        &bytes(keys_of_bridge_pay(), 2_001, &advertising_key("bridge-pay")),
        &advertising_key("bridge-pay"),
    );
    for at in [5_000, 5_001, 90_000] {
        let mut catalogue = trusting();
        catalogue.set_cutover("3.0.0", &Instant(5_000).rfc3339().unwrap());
        assert!(
            matches!(
                catalogue.join(&ad, Instant(at)),
                Err(JoinRefusal::WrongContext(
                    rutent_contracts::provider_role::ContextMismatch::PastCutover { .. }
                ))
            ),
            "joined at {at}"
        );
    }
    // A statement of a provider already known, under the old version, once the date has passed.
    let catalogue = cutting_over();
    for at in [5_000, 5_001] {
        assert_eq!(
            catalogue.verify_statement(&result_under("3.0.0", 2_500), Instant(at)),
            Err(StatementRefusal::WrongContext),
            "verified at {at}"
        );
    }
    // A version nobody put in force is refused whatever the date.
    assert!(matches!(
        trusting().join(&under("2.0.0", &ad, &advertising_key("bridge-pay")), NOW),
        Err(JoinRefusal::WrongContext(_))
    ));
}

/// An advertisement accepted before its version's cutover leaves routing at the date: its tuples are in the snapshot's
/// left-out list as past the cutover from then on, and not before, so a holdout that never re-advertised isn't routed through
/// (`REQ-PRT-4`, `THR-64`, `T-020-67`).
// verifies: REQ-PRT-4, THR-64
#[test]
fn old_version_advertisement_accepted_before_its_cutover_is_dropped_from_routing_at_the_date() {
    use rutent_prov::catalogue::LeftOutReason;
    let ad = under(
        "3.0.0",
        &bytes(keys_of_bridge_pay(), 2_001, &advertising_key("bridge-pay")),
        &advertising_key("bridge-pay"),
    );
    let mut catalogue = trusting();
    catalogue.set_cutover("3.0.0", &Instant(5_000).rfc3339().unwrap());
    assert_eq!(catalogue.join(&ad, Instant(4_999)), Ok(()));
    let past = |at: u64| -> Vec<LeftOutReason> {
        catalogue
            .snapshot("snap-1", Instant(at))
            .expect("a snapshot")
            .left_out
            .into_iter()
            .map(|l| l.reason)
            .filter(|r| matches!(r, LeftOutReason::PastCutover(_)))
            .collect()
    };
    assert!(
        past(4_999).is_empty(),
        "before the date it is routed as any"
    );
    let after = past(5_000);
    assert!(!after.is_empty(), "from the date it is left out");
    assert!(
        after
            .iter()
            .all(|r| *r == LeftOutReason::PastCutover("3.0.0".into()))
    );
}

/// Until the cutover date a provider is read under either version, so it re-signs under the current one at its own
/// pace (`REQ-PRT-4`).
// verifies: REQ-PRT-4
#[test]
fn providers_statements_under_both_versions_are_taken_before_the_cutover_date() {
    let ad = under(
        "3.0.0",
        &bytes(keys_of_bridge_pay(), 2_001, &advertising_key("bridge-pay")),
        &advertising_key("bridge-pay"),
    );
    let mut catalogue = trusting();
    catalogue.set_cutover("3.0.0", &Instant(5_000).rfc3339().unwrap());
    assert_eq!(catalogue.join(&ad, Instant(4_999)), Ok(()));
    let catalogue = cutting_over();
    for version in ["3.0.0", VERSION] {
        assert_eq!(
            catalogue.verify_statement(&result_under(version, 2_500), Instant(4_999)),
            Ok(()),
            "under {version}"
        );
    }
    // The current version is taken after the date too, and a cutover date for it changes nothing.
    let mut catalogue = cutting_over();
    catalogue.set_cutover(VERSION, &Instant(1).rfc3339().unwrap());
    assert_eq!(
        catalogue.verify_statement(&result_under(VERSION, 2_500), Instant(9_000)),
        Ok(())
    );
    // A provider that re-signs under the current version before the date joins at once.
    let mut catalogue = trusting();
    catalogue.set_cutover("3.0.0", &Instant(5_000).rfc3339().unwrap());
    assert_eq!(
        catalogue.join(
            &bytes(keys_of_bridge_pay(), 2_001, &advertising_key("bridge-pay")),
            Instant(9_000)
        ),
        Ok(())
    );
}

/// A change the protocol's changelog marks not ignorable (one that adds a protection) binds every provider from its
/// cutover: the date is the deployment's, not a provider's, so each provider that has not moved to the version carrying
/// the change is void from it, whichever provider and whatever it says; each that has moved is taken (`REQ-PRT-2`,
/// `THR-64`).
// verifies: REQ-PRT-2, THR-64
#[test]
fn change_adding_a_protection_binds_every_provider_from_its_cutover() {
    let reserve = reserve_advertisement();
    let mut catalogue = trusting();
    catalogue
        .grant(grant(
            "g-2",
            &reserve.provider,
            rutent_prov::catalogue::tuples_of(&reserve),
            100_000,
        ))
        .unwrap();
    catalogue
        .trust_advertising_key("g-2", public_key(&advertising_key(&reserve.provider)))
        .unwrap();
    catalogue.set_cutover("3.0.0", &Instant(5_000).rfc3339().unwrap());
    let ramp_key = advertising_key("bridge-pay");
    let reserve_key = advertising_key(&reserve.provider);
    let ramp_old = under(
        "3.0.0",
        &bytes(keys_of_bridge_pay(), 2_001, &ramp_key),
        &ramp_key,
    );
    let reserve_old = under(
        "3.0.0",
        &advertisement_bytes(&reserve, None, Instant(2_001), &reserve_key),
        &reserve_key,
    );
    let reserve_new = advertisement_bytes(&reserve, None, Instant(2_001), &reserve_key);
    // Until the date each provider on 3.0.0 is taken, so the change binds from the date and no earlier.
    for holdout in [&ramp_old, &reserve_old] {
        assert_eq!(catalogue.clone().join(holdout, Instant(4_999)), Ok(()));
    }
    let at = Instant(5_000);
    for holdout in [&ramp_old, &reserve_old] {
        assert!(
            matches!(
                catalogue.clone().join(holdout, at),
                Err(JoinRefusal::WrongContext(_))
            ),
            "every provider still on 3.0.0 is void from the date"
        );
    }
    assert_eq!(catalogue.join(&reserve_new, at), Ok(()));
    assert!(
        catalogue
            .accepted_advertisement(&reserve.provider)
            .is_some()
    );
    assert!(catalogue.accepted_advertisement("bridge-pay").is_none());
}

/// A segment's result is read by the protocol version in force when the segment began: one begun before a cutover
/// resolves the same whether its result lands before or after the date, and one begun at or after it takes no statement
/// under the old version at all, whenever it lands (`REQ-PRT-2`, `REQ-PRT-4`, `T-020-54`).
// verifies: REQ-PRT-2, REQ-PRT-4
#[test]
fn segment_begun_before_a_cutover_resolves_the_same_whether_its_result_lands_before_or_after_it() {
    let catalogue = cutting_over();
    let old = result_under("3.0.0", 2_500);
    let current = result_under(VERSION, 2_500);
    // Begun at 4 000, before the date of 5 000: landing before, at and long after the date, the old version's result
    // and the current's are taken alike.
    for lands in [4_100, 4_999, 5_000, 5_001, 90_000] {
        for (what, bytes) in [("old", &old), ("current", &current)] {
            assert_eq!(
                catalogue.verify_statement_begun(bytes, Instant(lands), Instant(4_000)),
                Ok(()),
                "{what} result of a segment begun before the cutover, landing at {lands}"
            );
        }
    }
    // Begun at or after the date, the old version is void whenever it lands, the current one taken.
    for began in [5_000, 5_001, 6_000] {
        assert_eq!(
            catalogue.verify_statement_begun(&old, Instant(9_000), Instant(began)),
            Err(StatementRefusal::WrongContext),
            "begun at {began}"
        );
        assert_eq!(
            catalogue.verify_statement_begun(&current, Instant(9_000), Instant(began)),
            Ok(())
        );
    }
    // A statement with no segment is judged where it lands, as before.
    assert_eq!(
        catalogue.verify_statement(&old, Instant(5_000)),
        Err(StatementRefusal::WrongContext)
    );
}

/// What verifies can change without anything being added: the count moves then too.
// verifies: REQ-PRT-4
#[test]
fn the_revision_moves_when_a_cutover_date_is_replaced_or_the_skew_changes() {
    let mut catalogue = Catalogue::default();
    catalogue.set_cutover("1.0.0", "2026-12-01T00:00:00Z");
    let first = catalogue.revision();
    catalogue.set_cutover("1.0.0", "2027-01-01T00:00:00Z");
    let replaced = catalogue.revision();
    assert!(replaced > first, "{first} then {replaced}");
    catalogue.set_clock_skew(0);
    assert!(catalogue.revision() > replaced);
}
