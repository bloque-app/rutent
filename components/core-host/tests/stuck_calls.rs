//! The three transport calls that settle a stuck move whose outcome is unknown (`T-030-18`): `report_stuck_outcome`,
//! `confirm_stuck_outcome` and `decline_stuck_outcome`. The standalone deployment runs no stuck order (`T-030-02`'s
//! order paths), so these tests drive the transport itself: each call's name is dispatched, its body is read as the
//! module documents it, its statement is decoded from standard base64, and Core's entry point answers; what a
//! settled move does is tested through Core and the engine (`conformance/scenarios/tests/assembly_stuck.rs`,
//! `stuck_mover.rs`).

mod support;

use base64::Engine as _;
use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::Deployment;

fn statement() -> String {
    base64::engine::general_purpose::STANDARD.encode(b"a provider's signed statement, as bytes")
}

fn carries_out() -> Value {
    json!({ "request": "req-decide-1", "decision": "dec-1" })
}

fn report() -> Value {
    json!({
        "outcome": "failed",
        "version": 1,
        "evidence": {
            "log": "log-main",
            "index": 7,
            "entry": { "algorithm": "sha-256", "value": "d4".repeat(32) },
        },
    })
}

fn body_of(call: &str) -> Value {
    match call {
        "report_stuck_outcome" => json!({
            "role": "operator", "order": "ord-none", "carries_out": carries_out(),
            "outcome": "failed", "statement": statement(),
        }),
        _ => json!({
            "role": "operator", "order": "ord-none", "carries_out": carries_out(),
            "report": report(), "statement": statement(),
        }),
    }
}

const CALLS: [&str; 3] = [
    "report_stuck_outcome",
    "confirm_stuck_outcome",
    "decline_stuck_outcome",
];

fn answer(host: &mut CoreHost, call: &str, body: &Value) -> (u16, Value) {
    let (status, bytes) = host.answer("operator-login", call, body.to_string().as_bytes());
    (status, serde_json::from_slice(&bytes).expect("JSON"))
}

/// Each call is dispatched by its name and takes its body: an order Core did not start has no stuck part, so Core's
/// entry point answers not done, as the module's other calls answer a refusal, and nothing is recorded.
// verifies: REQ-AUZ-4
#[test]
fn each_call_reaches_core_and_an_order_it_did_not_start_has_no_stuck_part() {
    let deployment = Deployment::new("stuck-calls-reach-core");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    for call in CALLS {
        let before = host.log().entries().len();
        let (status, answered) = answer(&mut host, call, &body_of(call));
        assert_eq!(status, 200, "{call}: {answered}");
        assert!(
            answered["not_done"]
                .as_str()
                .is_some_and(|w| w.contains("NotStuck")),
            "{call}: {answered}"
        );
        assert_eq!(
            host.log().entries().len(),
            before,
            "{call}: nothing is recorded"
        );
    }
}

/// A body the call does not take is refused as malformed before any entry point: a statement that is not standard
/// base64, a field the call does not name, an outcome that is neither done nor failed, and a missing field.
// verifies: REQ-AUZ-4
#[test]
fn a_body_the_call_does_not_take_is_refused_before_core() {
    let deployment = Deployment::new("stuck-calls-malformed");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    for call in CALLS {
        let before = host.log().entries().len();
        let mut bad = body_of(call);
        bad["statement"] = json!("not base64 !!");
        assert_eq!(answer(&mut host, call, &bad).0, 400, "{call}: base64");

        let mut extra = body_of(call);
        extra["unexpected"] = json!(1);
        assert_eq!(
            answer(&mut host, call, &extra).0,
            400,
            "{call}: extra field"
        );

        let mut missing = body_of(call);
        missing.as_object_mut().unwrap().remove("carries_out");
        assert_eq!(answer(&mut host, call, &missing).0, 400, "{call}: missing");

        let mut unknown = body_of(call);
        if call == "report_stuck_outcome" {
            unknown["outcome"] = json!("unknown");
        } else {
            unknown["report"]["outcome"] = json!("unknown");
        }
        assert_eq!(answer(&mut host, call, &unknown).0, 400, "{call}: outcome");
        assert_eq!(
            host.log().entries().len(),
            before,
            "{call}: nothing is recorded"
        );
    }
}

/// A login the register does not list as an operator reaches none of the three.
// verifies: REQ-AUZ-4
#[test]
fn a_login_the_register_does_not_list_reaches_none_of_the_calls() {
    let deployment = Deployment::new("stuck-calls-unlisted");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    for call in CALLS {
        let (status, bytes) =
            host.answer("stranger-login", call, body_of(call).to_string().as_bytes());
        assert_eq!(status, 403, "{call}: {}", String::from_utf8_lossy(&bytes));
    }
}

/// The body of `confirm_segment_outcome`: the order and the segment whose move's outcome was reported, the report it
/// names, and the caller's own statement.
fn segment_body() -> Value {
    json!({
        "role": "operator", "order": "ord-none", "segment": "seg-none",
        "report": report(), "statement": statement(),
    })
}

/// `confirm_segment_outcome` is dispatched and reaches Core's entry point: an order Core did not start has no stuck
/// segment, so it answers not done and records nothing (`AC-6`).
// verifies: REQ-AUZ-4
#[test]
fn confirm_segment_outcome_reaches_core_and_an_order_it_did_not_start_confirms_nothing() {
    let deployment = Deployment::new("confirm-segment-reaches-core");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let (status, answered) = answer(&mut host, "confirm_segment_outcome", &segment_body());
    assert_eq!(status, 200, "{answered}");
    assert!(
        answered["not_done"]
            .as_str()
            .is_some_and(|w| w.contains("NotStarted")),
        "{answered}"
    );
    assert_eq!(host.log().entries().len(), before, "nothing is recorded");
}

/// A body the call does not take is refused as malformed before Core: a statement that is not base64, a field the
/// call does not name (a move step's `carries_out` among them), an outcome that is not done or failed, and a missing
/// field.
// verifies: REQ-AUZ-4
#[test]
fn confirm_segment_outcome_refuses_a_body_it_does_not_take() {
    let deployment = Deployment::new("confirm-segment-malformed");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let call = "confirm_segment_outcome";
    let mut bad = segment_body();
    bad["statement"] = json!("not base64 !!");
    assert_eq!(answer(&mut host, call, &bad).0, 400, "base64");
    let mut move_step = segment_body();
    move_step["carries_out"] = carries_out();
    assert_eq!(answer(&mut host, call, &move_step).0, 400, "carries_out");
    let mut unknown = segment_body();
    unknown["report"]["outcome"] = json!("unknown");
    assert_eq!(answer(&mut host, call, &unknown).0, 400, "outcome");
    for field in ["order", "segment", "report", "statement"] {
        let mut missing = segment_body();
        missing.as_object_mut().unwrap().remove(field);
        assert_eq!(answer(&mut host, call, &missing).0, 400, "missing {field}");
    }
    assert_eq!(host.log().entries().len(), before, "nothing is recorded");
}

/// A login the register does not list as an operator reaches nothing of it.
// verifies: REQ-AUZ-4
#[test]
fn confirm_segment_outcome_is_refused_to_a_login_the_register_does_not_list() {
    let deployment = Deployment::new("confirm-segment-unlisted");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let (status, bytes) = host.answer(
        "stranger-login",
        "confirm_segment_outcome",
        segment_body().to_string().as_bytes(),
    );
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&bytes));
}

/// `decline_segment_outcome` takes the body the confirmation takes, reaches Core's entry point, and refuses a body it
/// does not take and a login the register does not list.
// verifies: REQ-AUZ-4
#[test]
fn decline_segment_outcome_reaches_core_and_refuses_what_the_confirmation_refuses() {
    let deployment = Deployment::new("decline-segment");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let call = "decline_segment_outcome";
    let (status, answered) = answer(&mut host, call, &segment_body());
    assert_eq!(status, 200, "{answered}");
    assert!(
        answered["not_done"]
            .as_str()
            .is_some_and(|w| w.contains("NotStarted")),
        "{answered}"
    );
    let mut move_step = segment_body();
    move_step["carries_out"] = carries_out();
    assert_eq!(answer(&mut host, call, &move_step).0, 400, "carries_out");
    for field in ["order", "segment", "report", "statement"] {
        let mut missing = segment_body();
        missing.as_object_mut().unwrap().remove(field);
        assert_eq!(answer(&mut host, call, &missing).0, 400, "missing {field}");
    }
    let (status, bytes) = host.answer(
        "stranger-login",
        call,
        segment_body().to_string().as_bytes(),
    );
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&bytes));
    assert_eq!(host.log().entries().len(), before, "nothing is recorded");
}
