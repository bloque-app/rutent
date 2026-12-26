//! Tests of what the egress layer hands the outside part back (`T-031-11`): the answer, within the cap its
//! destination declares and without the credential headers, and the record of it, which holds the status, the size
//! and the digest of the body and never the body.
//!
//! No test needs a network: names resolve from a table and a scripted connector answers.

#[path = "egress_support/mod.rs"]
mod support;

use rutent_contracts::module_interface::{
    CallOutcome, DigestAlgorithm, RefusalReason, Refused, validate_record,
};
use rutent_prov::egress::{
    ConnectError, Egress, Endpoint, MAX_RESPONSE_BYTES, Outcome, Refusal, Response, kept_headers,
};
use rutent_prov::module::wire::sha256;
use serde_json::json;

use support::{API, Flight, ScriptedConnector, TableResolver, declaration, post};

fn https_api() -> Endpoint {
    Endpoint {
        scheme: rutent_contracts::module_interface::Scheme::Https,
        host: "api.acme.example".to_owned(),
        port: 443,
    }
}

fn answer(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, ConnectError> {
    Ok(Response {
        status,
        headers: headers
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect(),
        body: body.to_vec(),
    })
}

/// `payout`'s flight with `api`'s cap set to `cap`.
fn flight_with_cap(cap: u32) -> Flight {
    let mut flight = Flight::payout("tx-1");
    let mut value = serde_json::to_value(declaration()).expect("JSON");
    value["outside"]["destinations"][0]["response_cap_bytes"] = json!(cap);
    flight.declaration = serde_json::from_value(value).expect("a declaration");
    flight
}

fn send(
    flight: &Flight,
    answer: Result<Response, ConnectError>,
) -> (
    Outcome,
    Vec<rutent_contracts::module_interface::OutboundCallRecord>,
) {
    let resolver = TableResolver::default();
    resolver.then("api.acme.example", &[API]);
    let connector = ScriptedConnector::default();
    connector.answer(API, answer);
    let mut log = Vec::new();
    let outcome =
        Egress::new(&resolver, &connector).send(&flight.call(), https_api(), post("/p"), &mut log);
    (outcome, log)
}

// verifies: REQ-MDL-7, REQ-MDL-8
#[test]
fn an_answer_within_its_cap_is_handed_over_and_its_record_holds_its_digest_never_its_body() {
    let body = b"{\"id\":\"p-1\"}";
    let flight = flight_with_cap(body.len() as u32);
    let (outcome, log) = send(&flight, answer(200, &[("X-Request-Id", "r-9")], body));

    let Outcome::Completed(response) = outcome else {
        panic!("completed expected, got {outcome:?}");
    };
    assert_eq!(response.body, body);
    let record = &log[0];
    assert_eq!(
        record.outcome,
        CallOutcome::Completed(rutent_contracts::module_interface::Nothing {})
    );
    let kept = record.response.as_ref().expect("the answer's summary");
    assert_eq!((kept.status, kept.size), (200, body.len() as u64));
    assert_eq!(kept.digest.algorithm, DigestAlgorithm::Sha256);
    assert_eq!(kept.digest.value.as_str(), sha256(body));
    // The record carries no body: its JSON holds neither the text nor the bytes.
    let text = serde_json::to_string(record).expect("JSON");
    assert!(!text.contains("p-1"), "{text}");
    validate_record(record).expect("a valid record");
}

// verifies: REQ-MDL-7, REQ-MDL-11
#[test]
fn an_answer_past_its_cap_is_refused_after_delivery_and_recorded_with_its_size() {
    let flight = flight_with_cap(4);
    let (outcome, log) = send(&flight, answer(200, &[], b"12345"));

    assert_eq!(
        outcome,
        Outcome::RefusedAfterDelivery(Refusal::ResponseTooLarge)
    );
    let record = &log[0];
    assert_eq!(
        record.outcome,
        CallOutcome::RefusedAfterDelivery(Refused {
            reason: RefusalReason::ResponseTooLarge
        })
    );
    let kept = record.response.as_ref().expect("what it answered");
    assert_eq!((kept.status, kept.size), (200, 5));
    validate_record(record).expect("a valid record");

    // An answer of exactly the cap is within it.
    let (outcome, _) = send(&flight, answer(200, &[], b"1234"));
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
}

// verifies: REQ-MDL-7, REQ-MDL-8
#[test]
fn a_failed_answer_is_an_answer_with_its_status_recorded() {
    let flight = flight_with_cap(64);
    let (outcome, log) = send(&flight, answer(422, &[], b"{\"error\":\"bad\"}"));

    assert!(
        matches!(outcome, Outcome::Failed(ref r) if r.status == 422),
        "{outcome:?}"
    );
    let kept = log[0].response.as_ref().expect("the answer's summary");
    assert_eq!(kept.status, 422);
    // A failed answer past the cap is refused as well.
    let flight = flight_with_cap(4);
    let (outcome, _) = send(&flight, answer(500, &[], b"too long"));
    assert_eq!(
        outcome,
        Outcome::RefusedAfterDelivery(Refusal::ResponseTooLarge)
    );
}

// verifies: REQ-MDL-6, THR-50
#[test]
fn credential_headers_are_taken_out_of_an_answer_and_the_declared_ones_with_them() {
    let response = Response {
        status: 200,
        headers: [
            ("Set-Cookie", "s=1"),
            ("AUTHORIZATION", "Bearer x"),
            ("Proxy-Authenticate", "Basic"),
            ("proxy-anything", "1"),
            ("X-Session-Token", "t"),
            ("Content-Type", "application/json"),
        ]
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect(),
        body: Vec::new(),
    };
    let names =
        |kept: Vec<(String, String)>| -> Vec<String> { kept.into_iter().map(|(n, _)| n).collect() };
    assert_eq!(
        names(kept_headers(&response, &[])),
        ["X-Session-Token", "Content-Type"]
    );
    assert_eq!(
        names(kept_headers(&response, &["x-session-token".to_owned()])),
        ["Content-Type"]
    );
}

// verifies: REQ-MDL-11
#[test]
fn a_cap_above_the_platforms_ceiling_is_lowered_to_it() {
    let flight = flight_with_cap(u32::MAX);
    let at_the_ceiling = vec![b'x'; MAX_RESPONSE_BYTES as usize];
    let (outcome, _) = send(&flight, answer(200, &[], &at_the_ceiling));
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");

    let past = vec![b'x'; MAX_RESPONSE_BYTES as usize + 1];
    let (outcome, log) = send(&flight, answer(200, &[], &past));
    assert_eq!(
        outcome,
        Outcome::RefusedAfterDelivery(Refusal::ResponseTooLarge)
    );
    assert_eq!(
        log[0].response.as_ref().map(|r| r.size),
        Some(past.len() as u64)
    );
}

// verifies: REQ-MDL-7, REQ-MDL-11
#[test]
fn a_destination_without_a_cap_is_not_a_declaration_the_platform_can_read() {
    // An artefact is admitted only as the typed declaration it holds, so a destination with no cap, or a cap of
    // zero, never reaches admission: there is no default to fall back on.
    for change in [
        |d: &mut serde_json::Value| {
            d["outside"]["destinations"][0]
                .as_object_mut()
                .expect("a destination")
                .remove("response_cap_bytes");
        },
        |d: &mut serde_json::Value| {
            d["outside"]["destinations"][0]["response_cap_bytes"] = json!(0)
        },
    ] {
        let mut value = serde_json::to_value(declaration()).expect("JSON");
        change(&mut value);
        assert!(
            serde_json::from_value::<rutent_contracts::module_interface::Declaration>(value)
                .is_err()
        );
    }
}

// verifies: THR-50
#[test]
fn a_wire_response_prints_its_sizes_never_its_headers_or_body() {
    let response = rutent_prov::module::wire::WireResponse {
        status: 200,
        headers: vec![("X-Id".to_owned(), "secret-header".to_owned())],
        body: rutent_prov::module::wire::hex(b"secret-body"),
    };
    let text = format!("{response:?}");
    assert!(
        text.contains("200") && text.contains("body_bytes: 11"),
        "{text}"
    );
    assert!(!text.contains("secret") && !text.contains("X-Id"), "{text}");
}
