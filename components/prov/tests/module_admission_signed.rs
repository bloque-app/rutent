//! Admission of a signed release (`T-013-04`; `REQ-MDL-1`, `REQ-MDL-3`, `AC-21`, `THR-4`): the assertion verified
//! with the catalogue's verifier against the advertisement the catalogue accepted, the acceptance bound to the
//! assertion's digest, no new admission while one waits, and a widened release waiting for a fresh acceptance.

#[path = "module_support/mod.rs"]
mod common;
#[path = "module_support/signed.rs"]
mod signed;

use rutent_contracts::module_interface::{
    AcceptanceMode, AdmissionRefusal, RuleViolation, Time, validate_release,
};
use rutent_contracts::provider_role::ContextMismatch;
use rutent_prov::catalogue::{Instant, SignatureError, StatementRefusal};
use rutent_prov::module::admission::Unverified;
use rutent_prov::module::types::Admitted;
use rutent_prov::module::wire::sha256;
use signed::{RAMP, RESERVE, Signed, release};

// verifies: REQ-MDL-1, THR-4
#[test]
fn release_with_an_unverified_assertion_is_refused() {
    let mut s = Signed::new();
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let advertising = signed::catalogue_support::advertising_key(RESERVE);
    let statements = signed::catalogue_support::statements_key(RESERVE);

    // The signature doesn't verify: a byte of what was signed changed after signing.
    let mut altered = signed::assertion(&declaration, &binaries, &advertising);
    let at = signed::find(&altered, b"\"version\":\"1.0.0\"").expect("the version is in the bytes");
    altered[at + 11] = b'2';
    // Signed with the provider's statements key, which the outside part can resolve.
    let by_statements_key = signed::assertion(&declaration, &binaries, &statements);
    // Of another deployment than the platform's.
    let other_deployment =
        signed::assertion_in(&declaration, &binaries, &advertising, "another-deployment");
    // Made by a provider the catalogue holds no advertisement of.
    let (stranger, stranger_binaries) = release("stranger", "1.0.0", &["withdrawal"]);
    let unknown = signed::assertion(
        &stranger,
        &stranger_binaries,
        &signed::catalogue_support::advertising_key("stranger"),
    );
    // Made and signed by another provider, for this one's module.
    let by_another = signed::assertion_by(
        &declaration,
        &binaries,
        RAMP,
        &signed::catalogue_support::advertising_key(RAMP),
    );

    // Unsigned: the signature's value is no signature, or there is no signature at all.
    let mut value: serde_json::Value =
        serde_json::from_slice(&signed::assertion(&declaration, &binaries, &advertising))
            .expect("JSON");
    value["signature"]["value"] = signed::catalogue_support::base64url(&[0u8; 64]).into();
    let unsigned = serde_json::to_vec(&value).expect("JSON");
    value
        .as_object_mut()
        .expect("an object")
        .remove("signature");
    let no_signature = serde_json::to_vec(&value).expect("JSON");
    let mut another = signed::catalogue_support::deployment();
    another.name = "another-deployment".to_owned();

    let cases = [
        (
            "an altered assertion",
            altered,
            Unverified::Signature(StatementRefusal::BadSignature(
                SignatureError::DoesNotVerify,
            )),
        ),
        (
            "an unsigned assertion",
            unsigned,
            Unverified::Signature(StatementRefusal::BadSignature(
                SignatureError::DoesNotVerify,
            )),
        ),
        (
            "an assertion with no signature",
            no_signature,
            Unverified::Unreadable,
        ),
        (
            "an assertion wrongly signed, with the statements key",
            by_statements_key,
            Unverified::Signature(StatementRefusal::KeyNotInForce),
        ),
        (
            "an assertion of another deployment",
            other_deployment,
            Unverified::WrongContext(ContextMismatch::Deployment {
                expected: signed::catalogue_support::deployment(),
                found: another,
            }),
        ),
        (
            "an assertion by an unknown provider",
            unknown,
            Unverified::Signature(StatementRefusal::NoAdvertisementThen),
        ),
        (
            "an assertion by another provider",
            by_another,
            Unverified::AssertionKey(vec![
                RuleViolation::AssertionOfAnotherMaker,
                RuleViolation::AssertionKeyNotAdvertised,
            ]),
        ),
    ];
    for (what, bytes, why) in cases {
        let compiles = s.platform.measurements.compiles.len();
        let admitted = s.admit(&bytes, &binaries);
        assert_eq!(
            admitted,
            Admitted::Unverified(why),
            "{what} wasn't refused for its reason"
        );
        assert_eq!(
            s.platform.measurements.compiles.len(),
            compiles,
            "{what} was compiled before it was refused"
        );
        assert!(s.platform.pending(RESERVE).is_none(), "{what} was kept");
        assert!(s.platform.pending("stranger").is_none(), "{what} was kept");
        assert_eq!(s.platform.active_version(RESERVE), None);
    }

    // A key the advertisement in force no longer lists can't sign a release, though it signed one before
    // (`THR-4`): the provider retires its advertising key for another.
    let retired = advertising.clone();
    s.rotate_advertising_key(RESERVE);
    let by_retired = signed::assertion(&declaration, &binaries, &retired);
    match s.admit(&by_retired, &binaries) {
        Admitted::Unverified(Unverified::Signature(StatementRefusal::KeyNotInForce)) => {}
        other => panic!("a retired key's assertion wasn't refused as such: {other:?}"),
    }
    // The same release, signed with the key now in force, is admitted.
    let by_current = signed::assertion(&declaration, &binaries, &signed::rotated_key(RESERVE));
    assert!(
        matches!(s.admit(&by_current, &binaries), Admitted::Artefact(_)),
        "the release signed with the key in force wasn't admitted"
    );
}

// verifies: REQ-MDL-1
#[test]
fn acceptance_of_another_assertion_digest_does_not_admit_the_release() {
    let mut s = Signed::new();
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let received = signed::assertion(&declaration, &binaries, &key);
    let Admitted::Artefact(artefact) = s.admit(&received, &binaries) else {
        panic!("the first release wasn't admitted");
    };
    assert_eq!(
        artefact.assertion_digest.value.as_str(),
        sha256(&received),
        "the assertion's digest isn't of the assertion as received"
    );
    assert_eq!(artefact.acceptance.required, AcceptanceMode::Fresh);

    // The same release asserted again, a second later: another assertion, so another digest.
    let other = signed::assertion_at(&declaration, &binaries, &key, "2026-11-07T00:00:01Z");
    let others = [
        signed::digest_of(&other),
        signed::digest_of(&binaries.sandboxed),
        signed::digest_of(&[]),
    ];
    for wrong in &others {
        assert!(
            s.accept(RESERVE, wrong, "test-reviewer").is_none(),
            "an acceptance of another digest admitted the release"
        );
        assert_eq!(s.platform.active_version(RESERVE), None, "the release ran");
        assert_eq!(
            s.platform.pending(RESERVE).map(|a| &a.assertion_digest),
            Some(&artefact.assertion_digest),
            "the release stopped waiting"
        );
    }

    let accepted = s
        .accept(RESERVE, &artefact.assertion_digest, "test-reviewer")
        .expect("the acceptance of its own digest");
    assert_eq!(accepted.assertion_digest, artefact.assertion_digest);
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("1.0.0"));
    assert!(
        s.answers_as(RESERVE, "1.0.0", 1),
        "the accepted release didn't run"
    );

    // The next release's history names the accepted one by that digest.
    let (next, next_binaries) = release(RESERVE, "1.0.1", &["withdrawal"]);
    let Admitted::Artefact(following) = s.admit(
        &signed::assertion(&next, &next_binaries, &key),
        &next_binaries,
    ) else {
        panic!("the next release wasn't admitted");
    };
    assert_eq!(
        following.history.last().map(|e| &e.assertion_digest),
        Some(&artefact.assertion_digest)
    );
}

// verifies: REQ-MDL-1
#[test]
fn admission_while_one_is_pending_is_refused() {
    let mut s = Signed::new();
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let (first, first_binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let Admitted::Artefact(waiting) = s.admit(
        &signed::assertion(&first, &first_binaries, &key),
        &first_binaries,
    ) else {
        panic!("the first release wasn't admitted");
    };
    let compiles = s.platform.measurements.compiles.len();
    // The waiting version itself names the release waiting; any other is refused as pending.
    for version in ["1.0.0", "1.0.1", "2.0.0", "0.9.0"] {
        let (declaration, binaries) = release(RESERVE, version, &["withdrawal"]);
        let expected = if version == "1.0.0" {
            AdmissionRefusal::VersionAlreadyAdmitted
        } else {
            AdmissionRefusal::AdmissionPending
        };
        match s.admit(&signed::assertion(&declaration, &binaries, &key), &binaries) {
            Admitted::Refused(refusal) if refusal == expected => {}
            other => panic!("release {version} was admitted while 1.0.0 waits: {other:?}"),
        }
    }
    assert_eq!(
        s.platform.measurements.compiles.len(),
        compiles,
        "a release refused while one waits was compiled"
    );
    assert_eq!(
        s.platform.pending(RESERVE).map(|a| &a.assertion_digest),
        Some(&waiting.assertion_digest),
        "the waiting release changed"
    );

    // Accepted, it runs, and the provider's next release is admitted again.
    s.accept(RESERVE, &waiting.assertion_digest, "test-reviewer")
        .expect("the waiting release");
    // 1.1.0 widens (it handles deposits too), so it waits in turn, and 1.2.0 is refused while it does, the
    // running version staying in force.
    let (widened, widened_binaries) = release(RESERVE, "1.1.0", &["withdrawal", "deposit"]);
    let Admitted::Artefact(second) = s.admit(
        &signed::assertion(&widened, &widened_binaries, &key),
        &widened_binaries,
    ) else {
        panic!("the widening release wasn't admitted");
    };
    assert_eq!(second.acceptance.accepted, None);
    let (third, third_binaries) = release(RESERVE, "1.2.0", &["withdrawal", "deposit"]);
    assert!(matches!(
        s.admit(
            &signed::assertion(&third, &third_binaries, &key),
            &third_binaries
        ),
        Admitted::Refused(AdmissionRefusal::AdmissionPending)
    ));
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("1.0.0"));
    assert!(
        s.answers_as(RESERVE, "1.0.0", 1),
        "the running version stopped answering"
    );
}

// verifies: AC-21, REQ-MDL-3
#[test]
fn widened_release_needs_fresh_acceptance() {
    let mut s = Signed::new();
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let (first, first_binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let Admitted::Artefact(first) = s.admit(
        &signed::assertion(&first, &first_binaries, &key),
        &first_binaries,
    ) else {
        panic!("the first release wasn't admitted");
    };
    let first = s
        .accept(RESERVE, &first.assertion_digest, "test-reviewer")
        .expect("the first release");

    // A release handling deposits too reaches money the first couldn't: it waits for a fresh acceptance, and
    // the first stays in force.
    let (widened, widened_binaries) = release(RESERVE, "1.1.0", &["withdrawal", "deposit"]);
    let Admitted::Artefact(waiting) = s.admit(
        &signed::assertion(&widened, &widened_binaries, &key),
        &widened_binaries,
    ) else {
        panic!("the widening release wasn't admitted");
    };
    assert_eq!(waiting.acceptance.required, AcceptanceMode::Fresh);
    assert_eq!(waiting.acceptance.accepted, None);
    assert!(!waiting.capabilities.widenings.is_empty());
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("1.0.0"));
    assert!(
        s.answers_as(RESERVE, "1.0.0", 1),
        "the widening release ran before its acceptance"
    );

    let accepted = s
        .accept(RESERVE, &waiting.assertion_digest, "test-reviewer")
        .expect("the widening release");
    assert_eq!(
        accepted
            .acceptance
            .accepted
            .as_ref()
            .and_then(|a| a.by.as_ref())
            .map(|b| b.as_str()),
        Some("test-reviewer")
    );
    assert_eq!(validate_release(&first, &accepted), Ok(()));
    assert!(
        s.answers_as(RESERVE, "1.1.0", 2),
        "the accepted release didn't run"
    );

    // A release that widens nothing is accepted automatically and runs at once.
    let (same, same_binaries) = release(RESERVE, "1.1.1", &["withdrawal", "deposit"]);
    let Admitted::Artefact(automatic) = s.admit(
        &signed::assertion(&same, &same_binaries, &key),
        &same_binaries,
    ) else {
        panic!("the release that widens nothing wasn't admitted");
    };
    assert_eq!(automatic.acceptance.required, AcceptanceMode::Automatic);
    assert!(automatic.acceptance.accepted.is_some());
    assert_eq!(validate_release(&accepted, &automatic), Ok(()));
    assert!(
        s.answers_as(RESERVE, "1.1.1", 3),
        "the automatic release didn't run"
    );
}

// verifies: REQ-MDL-1, THR-4
#[test]
fn acceptance_after_the_signing_keys_rotation_is_refused() {
    let mut s = Signed::new();
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let Admitted::Artefact(waiting) =
        s.admit(&signed::assertion(&declaration, &binaries, &key), &binaries)
    else {
        panic!("the release wasn't admitted");
    };
    // The key that signed it is retired, as a provider does with a key it believes stolen: what it signed is
    // judged again when it is accepted, and is no longer vouched for.
    s.rotate_advertising_key(RESERVE);
    assert!(
        s.accept(RESERVE, &waiting.assertion_digest, "test-reviewer")
            .is_none(),
        "a release signed with a retired key was accepted"
    );
    assert_eq!(s.platform.active_version(RESERVE), None, "the release ran");
    assert_eq!(
        s.platform.pending(RESERVE).map(|a| &a.assertion_digest),
        Some(&waiting.assertion_digest),
        "the refused release stopped waiting"
    );
}

/// An acceptance is recorded at the time it was given, the caller's clock: a fresh acceptance given on 2026-12-01
/// says 2026-12-01, and an automatic one, at the admission's own clock, says that. The platform keeps no clock
/// of its own to make a time up from.
// verifies: REQ-MDL-1, REQ-AUD-1
#[test]
fn acceptance_given_at_a_set_time_is_recorded_at_that_time() {
    let mut s = Signed::new();
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let Admitted::Artefact(artefact) =
        s.admit(&signed::assertion(&declaration, &binaries, &key), &binaries)
    else {
        panic!("the first release wasn't admitted");
    };
    // 2026-12-01T00:00:00Z, 24 days after the admission.
    let given = Instant(signed::AT.0 + 24 * 86_400);
    let accepted = s
        .platform
        .accept(
            RESERVE,
            &artefact.assertion_digest,
            "test-reviewer",
            &s.catalogue,
            given,
        )
        .expect("the acceptance");
    assert_eq!(
        accepted.acceptance.accepted.as_ref().map(|a| &a.at),
        Some(&Time::new("2026-12-01T00:00:00Z").expect("a time")),
        "the fresh acceptance isn't recorded at the time it was given"
    );

    // A release that widens nothing, admitted a day later, is accepted automatically at the admission's clock.
    let (same, same_binaries) = release(RESERVE, "1.0.1", &["withdrawal"]);
    let Admitted::Artefact(automatic) = s.platform.admit(
        &signed::assertion(&same, &same_binaries, &key),
        &same_binaries,
        &mut s.catalogue,
        Instant(given.0 + 86_400),
    ) else {
        panic!("the release that widens nothing wasn't admitted");
    };
    assert_eq!(automatic.acceptance.required, AcceptanceMode::Automatic);
    assert_eq!(
        automatic.acceptance.accepted.as_ref().map(|a| &a.at),
        Some(&Time::new("2026-12-02T00:00:00Z").expect("a time")),
        "the automatic acceptance isn't recorded at the admission's clock"
    );
}

/// A caller's clock past what a record's time can hold, the year 9999, admits nothing and accepts nothing: no time
/// is made up for the record. The release waiting stays waiting, and is accepted at a clock that can be written.
// verifies: REQ-MDL-1, REQ-AUD-1
#[test]
fn clock_past_the_year_9999_admits_and_accepts_nothing() {
    // 10000-01-01T00:00:00Z.
    let past = Instant(253_402_300_800);
    let mut s = Signed::new();
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let received = signed::assertion(&declaration, &binaries, &key);
    assert_eq!(
        s.platform
            .admit(&received, &binaries, &mut s.catalogue, past),
        Admitted::ClockOutOfRange
    );
    assert_eq!(s.platform.pending(RESERVE), None, "a release was kept");

    let Admitted::Artefact(artefact) = s.admit(&received, &binaries) else {
        panic!("the release wasn't admitted at a clock that can be written");
    };
    assert!(
        s.platform
            .accept(
                RESERVE,
                &artefact.assertion_digest,
                "test-reviewer",
                &s.catalogue,
                past,
            )
            .is_none(),
        "an acceptance was recorded at a time made up"
    );
    assert_eq!(
        s.platform.pending(RESERVE).map(|a| &a.assertion_digest),
        Some(&artefact.assertion_digest),
        "the release stopped waiting"
    );
    assert!(
        s.accept(RESERVE, &artefact.assertion_digest, "test-reviewer")
            .is_some()
    );
}

/// A release assertion is judged at the platform's clock when it is admitted, never at its own `made_at`
/// (provider-role 4.0.0, the review of `6cc50683`): one under an older protocol version, dated before that version's
/// cutover but admitted after it, is refused at admission, and the same assertion admitted before the cutover is read.
// verifies: REQ-PRT-4, THR-64
#[test]
fn assertion_dated_before_its_cutover_but_admitted_after_it_is_refused() {
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let advertising = signed::catalogue_support::advertising_key(RESERVE);
    let mut value: serde_json::Value = serde_json::from_slice(&signed::assertion_at(
        &declaration,
        &binaries,
        &advertising,
        "2026-11-30T23:00:00Z",
    ))
    .expect("JSON");
    value["protocol_version"] = "3.0.0".into();
    let bytes = serde_json::to_vec(&value).expect("JSON");
    let cutover = "2026-12-01T00:00:00Z";
    let versions = rutent_contracts::provider_role::ProtocolVersions::only(
        rutent_contracts::provider_role::VERSION,
    )
    .with_older("3.0.0", cutover);
    let deployment = signed::catalogue_support::deployment();
    assert_eq!(
        rutent_prov::module::admission::read(
            &bytes,
            &deployment,
            &versions,
            "2026-12-01T00:00:01Z"
        )
        .map(|_| ()),
        Err(Unverified::WrongContext(ContextMismatch::PastCutover {
            version: "3.0.0".to_owned(),
            cutover: cutover.to_owned(),
        }))
    );
    assert!(
        rutent_prov::module::admission::read(
            &bytes,
            &deployment,
            &versions,
            "2026-11-30T23:30:00Z"
        )
        .is_ok(),
        "admitted before the cutover, it is read"
    );
}

/// The platform admits a release assertion by the protocol versions in force (`REQ-PRT-4`, `THR-64`, `T-020-54`): with
/// 3.0.0 put in force until a date, a release assertion under it is read before the date and void from it, judged at the
/// clock the release is admitted at; one that no cutover names is void whenever, and one under the current version is
/// read always. Without the operator's cutover reaching the platform, a holdout's release would never be refused by date.
// verifies: REQ-PRT-4, THR-64
#[test]
fn platform_admits_a_release_assertion_under_an_older_version_only_before_its_cutover() {
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let under = |version: &str| {
        let mut value: serde_json::Value =
            serde_json::from_slice(&signed::assertion(&declaration, &binaries, &key))
                .expect("JSON");
        value["protocol_version"] = version.into();
        signed::catalogue_support::sign_json(value, &key)
    };
    let old = under("3.0.0");
    let cutover = Instant(signed::AT.0 + 100);
    let void =
        |admitted: Admitted| matches!(admitted, Admitted::Unverified(Unverified::WrongContext(_)));
    // No cutover names 3.0.0: it is no version in force.
    let mut s = Signed::new();
    assert!(void(s.platform.admit(
        &old,
        &binaries,
        &mut s.catalogue,
        signed::AT
    )));
    // In force until the date: read before it, void from it.
    let mut s = Signed::new();
    let date = cutover.rfc3339().expect("a time");
    // The operator's decided cutover reaches the catalogue alone, whose copy the platform judges by (`T-030-08`).
    s.catalogue.set_cutover("3.0.0", &date);
    assert!(matches!(
        s.platform
            .admit(&old, &binaries, &mut s.catalogue, signed::AT),
        Admitted::Artefact(_)
    ));
    let mut s = Signed::new();
    let date = cutover.rfc3339().expect("a time");
    // The operator's decided cutover reaches the catalogue alone, whose copy the platform judges by (`T-030-08`).
    s.catalogue.set_cutover("3.0.0", &date);
    assert!(void(s.platform.admit(
        &old,
        &binaries,
        &mut s.catalogue,
        cutover
    )));
    // The current version is read after the date too.
    assert!(matches!(
        s.platform.admit(
            &under(rutent_contracts::provider_role::VERSION),
            &binaries,
            &mut s.catalogue,
            Instant(cutover.0 + 1)
        ),
        Admitted::Artefact(_)
    ));
}

/// The platform and the catalogue take the protocol versions in force from one setting (`REQ-PRT-4`, `T-030-08`;
/// `F-020`'s R2-3): the operator's cutover reaches the catalogue alone, and the platform judges a release assertion by
/// the catalogue's copy, so the two never differ, whatever a caller wires. With 3.0.0 put in force until a date, a
/// release assertion under it is read by the catalogue's own check and admitted by the platform before the date, and
/// both refuse it from the date on; moved to a later date, both read it again until then.
// verifies: REQ-PRT-4
#[test]
fn platform_and_catalogue_take_their_versions_in_force_from_one_setting() {
    let (declaration, binaries) = release(RESERVE, "1.0.0", &["withdrawal"]);
    let key = signed::catalogue_support::advertising_key(RESERVE);
    let mut value: serde_json::Value =
        serde_json::from_slice(&signed::assertion(&declaration, &binaries, &key)).expect("JSON");
    value["protocol_version"] = "3.0.0".into();
    let old = signed::catalogue_support::sign_json(value, &key);
    let cutover = Instant(signed::AT.0 + 100);
    let later = Instant(cutover.0 + 100);
    let context = |refused: &Result<(), StatementRefusal>| {
        matches!(refused, Err(StatementRefusal::WrongContext))
    };
    let admitted = |admitted: Admitted| matches!(admitted, Admitted::Artefact(_));
    let void =
        |admitted: Admitted| matches!(admitted, Admitted::Unverified(Unverified::WrongContext(_)));
    for (date, at, read) in [
        (cutover, signed::AT, true),
        (cutover, cutover, false),
        (later, cutover, true),
        (later, later, false),
    ] {
        // A fresh platform each time: a release once admitted is admitted again as it was.
        let mut s = Signed::new();
        s.catalogue
            .set_cutover("3.0.0", &date.rfc3339().expect("a time"));
        let by_catalogue = s.catalogue.verify_statement(&old, at);
        let by_platform = s.platform.admit(&old, &binaries, &mut s.catalogue, at);
        if read {
            assert!(by_catalogue.is_ok(), "{by_catalogue:?}");
            assert!(admitted(by_platform), "admitted before {date:?}");
        } else {
            assert!(context(&by_catalogue), "{by_catalogue:?}");
            assert!(void(by_platform), "void from {date:?}");
        }
    }
}
