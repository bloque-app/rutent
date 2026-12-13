//! The hand-on start question to a reserve (Shape A; `REQ-ORD-16`, `REQ-ORD-40`, `REQ-ORD-43`): the platform's side of
//! the transport call. A module whose release lists `hand_on_start` in `handles` is handed the operator's question and its
//! answer is read as a start, a refusal or unknown; a module that lists none is never run. The question moves no value,
//! so nothing is carried out under its transaction. The reading of an answer, which needs no platform, is tested over the
//! contract's own fixtures: another provider's record inside the reserve's answer, and a record that doesn't verify, are
//! unknown.

#[path = "module_support/mod.rs"]
mod common;
#[path = "module_support/signed.rs"]
mod signed;
#[path = "holding_support/mod.rs"]
mod support;

use std::path::PathBuf;

use common::{TestWorld, standins, withdrawal};
use rutent_contracts::module_interface::PlatformRefusal;
use rutent_contracts::provider_role::{NoDetail, Operation, ResultBody, StartRefusal, Statement};
use rutent_prov::module::record::MemoryRecord;
use rutent_prov::module::types::Admitted;
use rutent_prov::reserve::start::{Asked, ask, handles, read};
use signed::{RESERVE, Signed, release};

/// Admits `provider`'s release of `version`, handling `handles`, whose sandboxed part is the reserve's role stand-in,
/// and gives it its acceptance.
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

/// The operator's hand-on start question, from `withdrawal`'s envelope.
fn start_question(provider: &str, transaction: &str) -> Statement<Operation> {
    let mut value = serde_json::to_value(withdrawal(provider, 1)).expect("JSON");
    value["statement"] = serde_json::json!({
        "kind": "hand_on_start", "transaction": transaction, "provider": provider, "node": "conformance-ledger",
        "asset": "USDC", "amount": "2500000", "from_order": "ord-1", "into": "tx-seg-1", "to_order": "ord-2",
        "first_segment": "seg-2-1"
    });
    serde_json::from_value(value).expect("a hand-on start question")
}

fn fixture(name: &str) -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/provider-role/fixtures")
        .join(format!("{name}.json"));
    serde_json::from_slice(
        &std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .expect("a fixture")
}

/// The question and the answer of a contract fixture of an answered hand-on start.
fn answered(name: &str) -> (Statement<Operation>, Statement<ResultBody>) {
    let bundle = fixture(name);
    (
        serde_json::from_value(bundle["question"].clone()).expect("a question"),
        serde_json::from_value(bundle["answer"].clone()).expect("an answer"),
    )
}

/// Only a reserve whose release lists `hand_on_start` is asked it: with none listed, the module is never run, and the
/// question is `NotHandled` (`REQ-ORD-16`).
// verifies: REQ-ORD-16
#[test]
fn reserve_that_does_not_list_hand_on_start_is_never_asked() {
    let mut s = Signed::new();
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal"]);
    assert!(!handles(&s.platform, RESERVE));
    assert!(!handles(&s.platform, "no-such-provider"));
    let question = start_question(RESERVE, "start-question-1");
    let run = s.platform.operations_run(RESERVE);
    assert_eq!(
        ask(&mut s.platform, &question, &|_| true),
        Asked::Platform(PlatformRefusal::NotHandled)
    );
    assert_eq!(s.platform.operations_run(RESERVE), run);
}

/// The question is handed, through the platform, to a module whose release lists it, and moves nothing: no operation is
/// carried out under its transaction and none is written to the record. The role stand-in refuses what is outside its
/// role, so the answer read is its refusal, attributed to it, under the question's transaction (`REQ-ORD-16`).
// verifies: REQ-ORD-16, REQ-ORD-40
#[test]
fn question_is_handed_to_a_module_that_lists_it_and_moves_nothing() {
    let record = MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), TestWorld::default());
    admit(&mut s, RESERVE, "1.0.0", &["withdrawal", "hand_on_start"]);
    assert!(handles(&s.platform, RESERVE));
    let question = start_question(RESERVE, "start-question-2");
    let run = s.platform.operations_run(RESERVE);
    for _ in 0..2 {
        // The answer verifies only as the caller's check says: here it does.
        match ask(&mut s.platform, &question, &|_| true) {
            Asked::Refused { class, answer } => {
                assert_eq!(class, StartRefusal::Final(NoDetail {}));
                assert!(!answer.is_empty());
            }
            other => panic!("not the stand-in's refusal: {other:?}"),
        }
    }
    assert_eq!(
        s.platform.operations_run(RESERVE),
        run + 2,
        "asked twice, run twice"
    );
    assert!(!s.platform.carries("start-question-2"));
    assert!(
        record
            .lines()
            .iter()
            .all(|line| !line.contains("start-question-2"))
    );
    // An answer that doesn't verify under the reserve's key is unknown, whatever it says.
    assert!(matches!(
        ask(&mut s.platform, &question, &|_| false),
        Asked::Unknown { .. }
    ));
}

/// What a reserve answered is read as a start only where the contract's check finds nothing and both the answer and
/// the record in it verify; a refusal it gave, attributed, is a refusal; anything else is unknown (`REQ-ORD-16`).
// verifies: REQ-ORD-16, REQ-ORD-40
#[test]
fn answer_is_read_as_started_refused_or_unknown() {
    let (question, answer) = answered("valid/answered-hand-on-start-by-the-reserves-record");
    let Asked::Started(started) = read(&question, &answer, &|_| true) else {
        panic!("the reserve's own record is a start");
    };
    assert_eq!(started.reserve, "reserve-bank-co");
    assert_eq!(started.amount, 2_500_000);
    assert_eq!(started.reference, "ref-start-1");
    assert_eq!(started.transaction, "tx-start-1");
    assert!(!started.answer.is_empty());

    // The record is the reserve's own word and must verify by itself: an answer that verifies with a record that
    // doesn't is no start.
    let outer_only = serde_json::to_vec(&answer).expect("bytes");
    assert!(matches!(
        read(&question, &answer, &|bytes| bytes == outer_only.as_slice()),
        Asked::Unknown { .. }
    ));
    assert!(matches!(
        read(&question, &answer, &|_| false),
        Asked::Unknown { .. }
    ));

    let (question, refused) = answered("valid/answered-hand-on-start-refused-as-not-held");
    assert!(matches!(
        read(&question, &refused, &|_| true),
        Asked::Refused {
            class: StartRefusal::NotHeld(_),
            ..
        }
    ));
    assert!(matches!(
        read(&question, &refused, &|_| false),
        Asked::Unknown { .. }
    ));
}

/// Another provider's record inside the reserve's answer is unknown, and so is every answer the contract's check finds
/// differing from the question: its fixtures, each (`F6`).
// verifies: REQ-ORD-16, REQ-ORD-40
#[test]
fn another_providers_record_inside_the_reserves_answer_is_unknown() {
    for name in [
        "carrying-another-providers-record",
        "under-another-transaction",
        "recording-another-amount",
        "recording-another-node",
        "recording-another-account",
        "by-an-answer-to-another-question",
    ] {
        let (question, answer) = answered(&format!("invalid/answered-hand-on-start-{name}"));
        assert!(
            matches!(read(&question, &answer, &|_| true), Asked::Unknown { .. }),
            "{name} was read as more than unknown"
        );
    }
}
