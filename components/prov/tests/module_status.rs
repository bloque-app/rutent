//! The platform's status query (`T-013-11`; `REQ-ORD-1`, `INV-4`): a module whose release lists `status_query` in
//! `handles` is handed a question about a transaction the platform carried out at its provider, under a transaction
//! of the question's own, and its answer is passed on signed as any result is, the transaction asked about left as
//! it was. A module that lists none is never run. The module is the role stand-in of a reserve, which answers
//! every operation outside its role with a refusal of its kind: a valid answer, and one that says nothing of the
//! transaction, which is all these tests need of it.

#[path = "module_support/mod.rs"]
mod common;
#[path = "module_support/signed.rs"]
mod signed;
#[path = "holding_support/mod.rs"]
mod support;

use common::{TestWorld, standins, withdrawal};
use rutent_contracts::module_interface::{Identifier, PlatformRefusal};
use rutent_contracts::provider_role::{ResultBody, StatusOutcome};
use rutent_prov::module::lifecycle::Staging;
use rutent_prov::module::record::MemoryRecord;
use rutent_prov::module::types::{Admitted, Handled};
use signed::{AT, RESERVE, Signed, release};

/// Admits `provider`'s release of `version`, handling `handles`, whose sandboxed part is the reserve's role
/// stand-in, and gives it its acceptance.
fn admit(s: &mut Signed, provider: &str, version: &str, handles: &[&str]) {
    let key = signed::catalogue_support::advertising_key(provider);
    let (declaration, mut binaries) = release(provider, version, handles);
    binaries.sandboxed =
        std::fs::read(standins().join("role-reserve-sandboxed.wasm")).expect("the role stand-in");
    let Admitted::Artefact(artefact) =
        s.admit(&signed::assertion(&declaration, &binaries, &key), &binaries)
    else {
        panic!("the release wasn't admitted");
    };
    if artefact.acceptance.accepted.is_none() {
        s.accept(provider, &artefact.assertion_digest, "test-reviewer")
            .expect("the release is accepted");
    }
}

fn id(text: &str) -> Identifier {
    Identifier::new(text).expect("an identifier")
}

/// The record's lines that name `transaction`.
fn mentioning(record: &MemoryRecord, transaction: &str) -> usize {
    record
        .lines()
        .iter()
        .filter(|line| line.contains(transaction))
        .count()
}

// verifies: REQ-ORD-1, INV-4
#[test]
fn status_question_is_handed_to_a_module_that_handles_it_and_moves_nothing() {
    let record = MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), TestWorld::default());
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "status_query"]);
    let about = withdrawal(RESERVE, 1);
    let about_tx = id(&format!("tx-{RESERVE}-1"));
    s.platform
        .begin_segment(RESERVE, &about_tx)
        .expect("a segment");
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    let run_before = s.platform.operations_run(RESERVE);
    let segment_before = s.platform.lifecycle().segment(about_tx.as_str()).cloned();
    assert!(s.platform.carries(about_tx.as_str()));

    let asking = id("status-question-1");
    let Handled::Answered(answer) = s.platform.status(RESERVE, &asking, &about) else {
        panic!("the module was not asked");
    };
    // The provider's answer, signed as a result of the platform's: the question's own transaction, naming the
    // transaction asked about.
    let ResultBody::StatusQuery(status) = &answer.statement else {
        panic!("not a status answer: {:?}", answer.statement);
    };
    assert_eq!(status.transaction, asking.as_str());
    assert_eq!(status.about, about_tx.as_str());
    assert!(matches!(status.outcome, StatusOutcome::Refused(_)));
    assert_eq!(answer.maker, RESERVE);
    assert_ne!(
        answer.signature.value,
        rutent_conformance::role::placeholder_signature(),
        "the answer is signed with the provider's key"
    );
    assert_eq!(s.platform.operations_run(RESERVE), run_before + 1);

    // It moved nothing: nothing was carried out under the question's transaction, none written to the record, and
    // the transaction asked about is as it was.
    assert!(!s.platform.carries(asking.as_str()));
    assert_eq!(mentioning(&record, asking.as_str()), 0);
    assert!(!s.platform.lifecycle().has_ended(asking.as_str()));
    assert!(s.platform.lifecycle().segment(asking.as_str()).is_none());
    assert!(s.platform.carries(about_tx.as_str()));
    assert_eq!(
        s.platform.lifecycle().segment(about_tx.as_str()).cloned(),
        segment_before
    );
    // Asked again, under another transaction, it is answered again; asked about the very transaction it asks
    // about, or one the platform holds, it isn't a question of its own.
    assert!(matches!(
        s.platform.status(RESERVE, &id("status-question-2"), &about),
        Handled::Answered(_)
    ));
    assert_eq!(
        s.platform.status(RESERVE, &about_tx, &about),
        Handled::Refused(PlatformRefusal::DuplicateTransaction)
    );
    // The transaction asked about is still the platform's: a repeat of its operation is refused, not run.
    assert_eq!(
        s.platform.handle(RESERVE, &about),
        Handled::Refused(PlatformRefusal::DuplicateTransaction)
    );
    // Nothing carried out under a transaction asked about, nothing asked.
    let never = withdrawal(RESERVE, 99);
    let run = s.platform.operations_run(RESERVE);
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-3"), &never),
        Handled::Refused(PlatformRefusal::Unavailable)
    );
    assert_eq!(s.platform.operations_run(RESERVE), run);
}

// verifies: REQ-ORD-1
#[test]
fn module_that_handles_no_status_question_is_not_asked_one() {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    let about = withdrawal(RESERVE, 1);
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    let run = s.platform.operations_run(RESERVE);
    let received = s.platform.operations_received(RESERVE);
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Refused(PlatformRefusal::NotHandled)
    );
    // The module was never run: the platform refused it before it got there.
    assert_eq!(s.platform.operations_run(RESERVE), run);
    assert_eq!(s.platform.operations_received(RESERVE), received + 1);
}

/// A release staged on every new segment, beside the version in force, both handling status questions, and a
/// segment begun on the staged one in which a withdrawal was carried out.
fn staged_with_a_segment() -> (
    Signed,
    rutent_contracts::provider_role::Statement<rutent_contracts::provider_role::Operation>,
) {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "status_query"]);
    s.platform
        .set_staging(Some(Staging::new(100, 0, 1).expect("a policy")));
    admit(&mut s, RESERVE, "1.1.0", &["withdrawal", "status_query"]);
    assert_eq!(s.platform.lifecycle().staged(RESERVE), Some("1.1.0"));
    let about = withdrawal(RESERVE, 1);
    let about_tx = id(&format!("tx-{RESERVE}-1"));
    assert_eq!(
        s.platform.begin_segment(RESERVE, &about_tx).as_deref(),
        Ok("1.1.0")
    );
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    (s, about)
}

// verifies: REQ-ORD-1
#[test]
fn status_question_runs_on_the_version_its_transaction_runs_on() {
    let (mut s, about) = staged_with_a_segment();
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.1.0"), 1);
    assert!(matches!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Answered(_)
    ));
    // Not the version in force, which didn't carry the transaction out: the staged one, where the segment runs.
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.1.0"), 2);
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.0.0"), 0);
}

// verifies: REQ-MDL-4, REQ-ORD-1
#[test]
fn status_questions_count_for_nothing_towards_a_promotion() {
    let (mut s, about) = staged_with_a_segment();
    let counted = |s: &Signed| {
        let counts = s
            .platform
            .lifecycle()
            .observation(RESERVE)
            .expect("staged")
            .staged_counts;
        (counts.answered, counts.refused)
    };
    let before = counted(&s);
    for n in 1..=3 {
        let asking = id(&format!("status-question-{n}"));
        assert!(matches!(
            s.platform.status(RESERVE, &asking, &about),
            Handled::Answered(_)
        ));
    }
    assert_eq!(counted(&s), before);
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.1.0"), 4);
}

/// `about`'s status question, as a caller that signed its own would hand it: the question itself.
fn question(
    provider: &str,
    asking: &str,
    about: &str,
) -> rutent_contracts::provider_role::Statement<rutent_contracts::provider_role::Operation> {
    let mut value = serde_json::to_value(withdrawal(provider, 1)).expect("JSON");
    value["statement"] = serde_json::json!({
        "kind": "status_query", "transaction": asking, "provider": provider, "about": about
    });
    serde_json::from_value(value).expect("a status question")
}

// verifies: REQ-ORD-1
#[test]
fn status_question_handed_to_handle_is_refused_and_the_module_not_run() {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "status_query"]);
    let carried = withdrawal(RESERVE, 1);
    assert!(matches!(
        s.platform.handle(RESERVE, &carried),
        Handled::Answered(_)
    ));
    let run = s.platform.operations_run(RESERVE);
    // About a transaction carried out here, and about one never carried out anywhere: the same refusal, because the
    // checks are `Platform::status`'s alone.
    for about in [&format!("tx-{RESERVE}-1"), "tx-elsewhere-7"] {
        assert_eq!(
            s.platform
                .handle(RESERVE, &question(RESERVE, "status-question-1", about)),
            Handled::Refused(PlatformRefusal::NotHandled),
            "{about}"
        );
    }
    assert_eq!(s.platform.operations_run(RESERVE), run);
}

// verifies: REQ-ORD-1, INV-8
#[test]
fn status_question_about_an_unsegmented_transaction_runs_on_the_version_that_carried_it() {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "status_query"]);
    let about = withdrawal(RESERVE, 1);
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    // Asked of the version that carried it out, which is in force: it runs.
    assert!(matches!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Answered(_)
    ));
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.0.0"), 2);
    // The next release is put in force at once and nothing runs the first any longer: the question is refused, not
    // put to the version in force now, which never saw the transaction.
    admit(&mut s, RESERVE, "1.1.0", &["withdrawal", "status_query"]);
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("1.1.0"));
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-2"), &about),
        Handled::Refused(PlatformRefusal::Unavailable)
    );
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.1.0"), 0);
}

// verifies: REQ-ORD-1
#[test]
fn status_question_about_a_segment_with_nothing_carried_out_in_it_is_refused() {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "status_query"]);
    // Another transaction's operation is carried out; the one asked about has a segment and no operation in the record,
    // so its kind would be the caller's word.
    assert!(matches!(
        s.platform.handle(RESERVE, &withdrawal(RESERVE, 2)),
        Handled::Answered(_)
    ));
    s.platform
        .begin_segment(RESERVE, &id(&format!("tx-{RESERVE}-1")))
        .expect("a segment");
    let run = s.platform.operations_run(RESERVE);
    assert_eq!(
        s.platform
            .status(RESERVE, &id("status-question-1"), &withdrawal(RESERVE, 1)),
        Handled::Refused(PlatformRefusal::Unavailable)
    );
    assert_eq!(s.platform.operations_run(RESERVE), run);
}

/// The operator's question of a private node's record, from `withdrawal`'s envelope.
fn record_question(
    provider: &str,
    transaction: &str,
    node: &str,
) -> rutent_contracts::provider_role::Statement<rutent_contracts::provider_role::Operation> {
    let mut value = serde_json::to_value(withdrawal(provider, 1)).expect("JSON");
    value["statement"] = serde_json::json!({
        "kind": "inner_segments_query", "transaction": transaction, "provider": provider, "node": node,
        "about": ["tx-about"]
    });
    serde_json::from_value(value).expect("a question of a node's record")
}

/// The question of a private node's record is handed, through `handle`, to a module whose release lists it, and moves
/// nothing: no operation is carried out under its transaction, none is written to the record, and asking again under the
/// same transaction is no repeat. A module that lists none is never run (`REQ-ORD-41`, `T-020-58`).
// verifies: REQ-ORD-41
#[test]
fn question_of_a_private_nodes_record_is_handed_to_a_module_that_handles_it_and_moves_nothing() {
    let record = MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), TestWorld::default());
    admit(
        &mut s,
        RESERVE,
        "1.0.0",
        &["withdrawal", "inner_segments_query"],
    );
    let asked = record_question(RESERVE, "record-question-1", "conformance-ledger");
    let run = s.platform.operations_run(RESERVE);
    for _ in 0..2 {
        let Handled::Answered(answer) = s.platform.handle(RESERVE, &asked) else {
            panic!("the module was not asked");
        };
        let ResultBody::InnerSegmentsQuery(result) = &answer.statement else {
            panic!(
                "not an answer to the question of a record: {:?}",
                answer.statement
            );
        };
        assert_eq!(result.transaction, "record-question-1");
        assert_eq!(answer.maker, RESERVE);
    }
    assert_eq!(
        s.platform.operations_run(RESERVE),
        run + 2,
        "asked twice, run twice"
    );
    assert!(!s.platform.carries("record-question-1"));
    assert_eq!(mentioning(&record, "record-question-1"), 0);

    let mut other = Signed::new();
    admit(&mut other, RESERVE, "1.0.0", &["withdrawal"]);
    let run = other.platform.operations_run(RESERVE);
    assert_eq!(
        other.platform.handle(RESERVE, &asked),
        Handled::Refused(PlatformRefusal::NotHandled)
    );
    assert_eq!(other.platform.operations_run(RESERVE), run);
}

/// A segment in flight on `1.0.0`, which handles `withdrawal` and, if `first_handles_status`, `status_query` too, a
/// withdrawal carried out in it, and then `2.0.0`, handling `later` as well, put in force beside it.
fn segment_on_a_version_with_a_newer_one_in_force(
    first: &[&str],
    later: &[&str],
) -> (
    Signed,
    rutent_contracts::provider_role::Statement<rutent_contracts::provider_role::Operation>,
) {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", first);
    let about = withdrawal(RESERVE, 1);
    let about_tx = id(&format!("tx-{RESERVE}-1"));
    assert_eq!(
        s.platform.begin_segment(RESERVE, &about_tx).as_deref(),
        Ok("1.0.0")
    );
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    admit(&mut s, RESERVE, "2.0.0", later);
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("2.0.0"));
    // The segment stays on the release it began on.
    assert_eq!(
        s.platform
            .lifecycle()
            .segment(about_tx.as_str())
            .map(|segment| segment.runs_on.as_str()),
        Some("1.0.0")
    );
    (s, about)
}

// verifies: REQ-ORD-1, T-013-11
#[test]
fn a_status_question_about_a_segment_whose_version_handles_none_goes_to_the_version_in_force_that_does()
 {
    let record = MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), TestWorld::default());
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    let about = withdrawal(RESERVE, 1);
    let about_tx = id(&format!("tx-{RESERVE}-1"));
    s.platform
        .begin_segment(RESERVE, &about_tx)
        .expect("a segment");
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal", "status_query"]);
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("2.0.0"));
    let asking = id("status-question-1");

    let handled = s.platform.status(RESERVE, &asking, &about);

    let Handled::Answered(answer) = handled else {
        panic!("the question was refused, not asked of the version in force: {handled:?}");
    };
    assert!(matches!(answer.statement, ResultBody::StatusQuery(_)));
    // Which version answered is the platform's own record: the version in force ran it, the one the segment runs
    // on did not.
    assert_eq!(s.platform.operations_run_on(RESERVE, "2.0.0"), 1);
    assert_eq!(
        s.platform.operations_run_on(RESERVE, "1.0.0"),
        1,
        "its withdrawal only"
    );
    assert!(
        record
            .lines()
            .iter()
            .any(|line| line.contains(r#""entry":"ran""#) && line.contains(r#""version":"2.0.0""#)),
        "the record names the version that answered: {:?}",
        record.lines()
    );
    // It moved nothing: the segment is where it was, on the version it began on.
    assert!(s.platform.carries(about_tx.as_str()));
    assert!(!s.platform.carries(asking.as_str()));
    assert_eq!(
        s.platform
            .lifecycle()
            .segment(about_tx.as_str())
            .map(|s| s.runs_on.clone()),
        Some("1.0.0".to_owned())
    );
}

// verifies: REQ-ORD-1, T-013-11
#[test]
fn a_status_question_is_not_handled_where_neither_the_segments_version_nor_the_one_in_force_handles_it()
 {
    let (mut s, about) =
        segment_on_a_version_with_a_newer_one_in_force(&["withdrawal"], &["withdrawal"]);
    let run = (
        s.platform.operations_run_on(RESERVE, "1.0.0"),
        s.platform.operations_run_on(RESERVE, "2.0.0"),
    );
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Refused(PlatformRefusal::NotHandled)
    );
    assert_eq!(
        (
            s.platform.operations_run_on(RESERVE, "1.0.0"),
            s.platform.operations_run_on(RESERVE, "2.0.0")
        ),
        run,
        "no module was run"
    );
}

// verifies: REQ-ORD-1, T-013-11
#[test]
fn a_status_question_goes_to_the_segments_own_version_where_it_handles_it_whatever_is_in_force() {
    for later in [&["withdrawal"][..], &["withdrawal", "status_query"][..]] {
        let (mut s, about) =
            segment_on_a_version_with_a_newer_one_in_force(&["withdrawal", "status_query"], later);
        assert!(matches!(
            s.platform.status(RESERVE, &id("status-question-1"), &about),
            Handled::Answered(_)
        ));
        assert_eq!(s.platform.operations_run_on(RESERVE, "1.0.0"), 2);
        assert_eq!(s.platform.operations_run_on(RESERVE, "2.0.0"), 0);
    }
}

// verifies: REQ-ORD-1, T-013-11
#[test]
fn the_fallback_changes_no_other_refusal_of_a_status_question() {
    let (mut s, about) = segment_on_a_version_with_a_newer_one_in_force(
        &["withdrawal"],
        &["withdrawal", "status_query"],
    );
    let about_tx = id(&format!("tx-{RESERVE}-1"));
    // Nothing carried out under the transaction asked about: nothing is asked of any version.
    let never = withdrawal(RESERVE, 99);
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-1"), &never),
        Handled::Refused(PlatformRefusal::Unavailable)
    );
    // A question needs a transaction of its own.
    assert_eq!(
        s.platform.status(RESERVE, &about_tx, &about),
        Handled::Refused(PlatformRefusal::DuplicateTransaction)
    );
    // A segment's version declared exploited answers nothing, and the version in force is not put in its place.
    s.platform
        .declare_exploited(RESERVE, "1.0.0", "test-operator", AT)
        .expect("declared");
    let run = s.platform.operations_run_on(RESERVE, "2.0.0");
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-2"), &about),
        Handled::Refused(PlatformRefusal::VersionExploited)
    );
    assert_eq!(s.platform.operations_run_on(RESERVE, "2.0.0"), run);
}

// verifies: REQ-ORD-1, T-013-11
#[test]
fn a_status_question_never_repeats_the_operation_to_settle_it() {
    // Where no version handles status, the withdrawal is not run again to find out: nothing but a refusal.
    let (mut s, about) =
        segment_on_a_version_with_a_newer_one_in_force(&["withdrawal"], &["withdrawal"]);
    let before = s.platform.operations_run(RESERVE);
    let _ = s.platform.status(RESERVE, &id("status-question-1"), &about);
    assert_eq!(s.platform.operations_run(RESERVE), before);
}

// verifies: REQ-ORD-1, INV-8
#[test]
fn a_status_question_about_an_unsegmented_transaction_whose_version_handles_none_goes_to_the_version_in_force()
 {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    let about = withdrawal(RESERVE, 1);
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal", "status_query"]);
    assert!(matches!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Answered(_)
    ));
    assert_eq!(s.platform.operations_run_on(RESERVE, "2.0.0"), 1);
}

// verifies: REQ-ORD-1, T-013-11
#[test]
fn an_exploited_version_that_carried_out_an_unsegmented_transaction_is_not_put_aside_for_the_one_in_force()
 {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    let about = withdrawal(RESERVE, 1);
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal", "status_query"]);
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("2.0.0"));
    s.platform
        .declare_exploited(RESERVE, "1.0.0", "test-operator", AT)
        .expect("declared");
    let run = s.platform.operations_run_on(RESERVE, "2.0.0");
    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Refused(PlatformRefusal::VersionExploited)
    );
    assert_eq!(
        s.platform.operations_run_on(RESERVE, "2.0.0"),
        run,
        "nothing was run on the version in force"
    );
}

// verifies: REQ-ORD-1, INV-8
#[test]
fn a_fallback_answer_stands_in_the_record_after_the_platform_reopens() {
    let record = MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), TestWorld::default());
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    let about = withdrawal(RESERVE, 1);
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal", "status_query"]);
    assert!(matches!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Answered(_)
    ));
    assert_eq!(s.platform.operations_run_on(RESERVE, "2.0.0"), 1);

    // The host and its platform restart on the same record.
    let world = std::mem::take(&mut s.platform.world);
    drop(s);
    let mut s = Signed::on(Box::new(record), world);
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal", "status_query"]);
    assert_eq!(
        s.platform.operations_run_on(RESERVE, "2.0.0"),
        1,
        "the answer the version in force gave is still counted"
    );
    assert_eq!(s.platform.operations_run_on(RESERVE, "1.0.0"), 1);
    assert!(!s.platform.carries("status-question-1"));
}

/// A segment stranded on a revoked release that no process runs, between the revocation and the operator's stale
/// mark: a status question about it is refused before any module runs (`Unavailable`), never answered, so nothing says
/// its outcome failed and it stays unknown, in flight on the revoked release, unmoved. The status question is the
/// platform's to answer or refuse here; what Core makes of a refused one (it moves nothing, `INV-4`) is Core's. Once
/// the operator marks the revoked release stale, the segment moves to the version in force, its `Revoked` mark kept.
/// The stale mark of a revoked version is `amendments/AMD-024`'s proposed exception to `REQ-MDL-20`, held until it is
/// ruled, so this test doesn't claim `REQ-MDL-20`'s current text, which says the segment finishes on the revoked version.
// verifies: REQ-ORD-1, INV-4, REQ-MDL-19
#[test]
fn status_question_about_a_segment_on_a_revoked_release_that_runs_nowhere_leaves_it_unknown() {
    let record = MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), TestWorld::default());
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "status_query"]);
    let about = withdrawal(RESERVE, 1);
    let about_tx = id(&format!("tx-{RESERVE}-1"));
    s.platform
        .begin_segment(RESERVE, &about_tx)
        .expect("a segment");
    assert!(matches!(
        s.platform.handle(RESERVE, &about),
        Handled::Answered(_)
    ));
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal"]);
    assert_eq!(
        s.platform.revoke(RESERVE, "1.0.0", "test-operator", AT),
        Ok(None)
    );
    // The platform restarts, and the revoked release isn't admitted again: nothing runs it.
    let world = std::mem::take(&mut s.platform.world);
    drop(s);
    let mut s = Signed::on(Box::new(record), world);
    admit(&mut s, RESERVE, "2.0.0", &["withdrawal"]);
    assert_eq!(s.platform.active_version(RESERVE).as_deref(), Some("2.0.0"));
    assert_eq!(s.platform.version_process(RESERVE, "1.0.0"), None);
    let segment_before = s.platform.lifecycle().segment(about_tx.as_str()).cloned();
    let run = s.platform.operations_run(RESERVE);

    assert_eq!(
        s.platform.status(RESERVE, &id("status-question-1"), &about),
        Handled::Refused(PlatformRefusal::Unavailable)
    );
    assert_eq!(s.platform.operations_run(RESERVE), run, "no module ran");
    assert_eq!(
        s.platform.lifecycle().segment(about_tx.as_str()).cloned(),
        segment_before,
        "still in flight on the revoked release, unmoved"
    );
    assert!(s.platform.carries(about_tx.as_str()));
    assert!(!s.platform.lifecycle().has_ended(about_tx.as_str()));

    // The operator's stale mark moves it off the revoked release.
    assert_eq!(
        s.platform.mark_stale(RESERVE, "1.0.0", "test-operator", AT),
        Ok(1)
    );
    let segment = s
        .platform
        .lifecycle()
        .segment(about_tx.as_str())
        .expect("in flight");
    assert_eq!(segment.runs_on, "2.0.0");
    assert_eq!(segment.moves.len(), 1);
    assert_eq!(
        s.platform.lifecycle().mark(RESERVE, "1.0.0"),
        Some(rutent_prov::module::lifecycle::Mark::Revoked)
    );
    assert!(s.platform.carries(about_tx.as_str()));
}
