//! The runner over a platform the test scripts: what crosses each way, and what the provider's part is handed.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::*;

/// One outbound call as the platform saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sent {
    operation: String,
    scheme: Scheme,
    host: String,
    port: u16,
    request: Request,
}

/// A platform whose answers the test sets, and which keeps what it was asked.
#[derive(Default)]
struct Scripted {
    secrets: BTreeMap<String, String>,
    state: BTreeMap<String, String>,
    versions: BTreeMap<String, u64>,
    writes: Vec<(String, String, Option<u64>)>,
    answer: Option<Result<Response, NoAnswer>>,
    clock: Option<String>,
    looked_up: Vec<(String, String, String)>,
    /// Every state read, versioned read and write the platform was asked, by key.
    state_asked: Vec<String>,
    sent: Vec<Sent>,
}

impl Platform for Scripted {
    fn look_up(
        &mut self,
        transaction: &str,
        operation: &str,
        name: &str,
    ) -> Result<String, SecretRefusal> {
        self.looked_up.push((
            transaction.to_owned(),
            operation.to_owned(),
            name.to_owned(),
        ));
        self.secrets
            .get(name)
            .cloned()
            .ok_or(SecretRefusal::Undeclared)
    }

    fn read(&mut self, key: &str) -> Option<String> {
        self.state_asked.push(key.to_owned());
        self.state.get(key).cloned()
    }

    fn get(&mut self, key: &str) -> Option<Entry> {
        self.state_asked.push(key.to_owned());
        let value = self.state.get(key)?.clone();
        Some(Entry {
            value,
            version: self.versions.get(key).copied().unwrap_or(0),
        })
    }

    fn write(&mut self, key: &str, value: &str, expected: Option<u64>) -> Result<u64, WriteError> {
        self.writes
            .push((key.to_owned(), value.to_owned(), expected));
        let now = self.get(key).map(|e| e.version);
        if now != expected {
            return Err(WriteError::Conflict);
        }
        let version = expected.map_or(1, |v| v + 1);
        self.state.insert(key.to_owned(), value.to_owned());
        self.versions.insert(key.to_owned(), version);
        Ok(version)
    }

    fn call(
        &mut self,
        operation: &str,
        scheme: Scheme,
        host: &str,
        port: u16,
        request: &Request,
    ) -> Result<Response, NoAnswer> {
        self.sent.push(Sent {
            operation: operation.to_owned(),
            scheme,
            host: host.to_owned(),
            port,
            request: request.clone(),
        });
        self.answer.clone().unwrap_or(Err(NoAnswer::Refused))
    }

    fn call_module(&mut self, _: &str, _: &str) -> CallOutcome {
        CallOutcome::Refused
    }

    fn now(&mut self) -> Option<String> {
        self.clock.clone()
    }
}

/// A part with one operation of each kind the tests need.
#[derive(Default)]
struct Probe {
    started: bool,
}

impl Part for Probe {
    fn start(&mut self, _: &mut Setup<'_>) -> Result<(), String> {
        self.started = true;
        Ok(())
    }

    fn perform(&mut self, served: &mut Served<'_>, arguments: &Map<String, Value>) -> Outcome {
        match served.operation() {
            "echo" => Outcome::completed(Value::Object(arguments.clone())),
            "fetch" => {
                let path = arguments.get("path").and_then(Value::as_str).unwrap_or("/");
                match served.endpoint("origin.example", 443).get(path) {
                    Ok((status, body)) if (200..300).contains(&status) => {
                        Outcome::completed(json!({ "status": status, "body": body }))
                    }
                    Ok((status, body)) => {
                        Outcome::failed(json!({ "status": status, "body": body }))
                    }
                    Err(_) => Outcome::Unknown,
                }
            }
            "register" => {
                let Ok(bearer) = served.secret("service.bearer") else {
                    return Outcome::Refused(Reason::UndeclaredSecret);
                };
                match served.endpoint("service.example", 8443).post_json(
                    "/register",
                    r#"{"id":"x"}"#,
                    Some(&bearer),
                ) {
                    Ok((status, _)) => Outcome::completed(json!({ "status": status })),
                    Err(_) => Outcome::Unknown,
                }
            }
            "count" => Outcome::completed(json!(3)),
            "now" => match served.now() {
                Some(now) => Outcome::completed(json!({ "now": now })),
                None => Outcome::Unknown,
            },
            "claim" => {
                let key = arguments.get("key").and_then(Value::as_str).unwrap_or("k");
                match served.write(key, "claimed", None) {
                    Ok(version) => Outcome::completed(json!({ "version": version })),
                    Err(WriteError::Conflict) => {
                        let held = served.entry(key).map(|e| e.version);
                        Outcome::failed(json!({ "held": held }))
                    }
                    Err(_) => Outcome::Unknown,
                }
            }
            _ => Outcome::Refused(Reason::UndeclaredOperation),
        }
    }
}

fn request(transaction: &str, operation: &str, arguments: Value) -> String {
    json!({ "transaction": transaction, "operation": operation, "arguments": arguments })
        .to_string()
}

fn run(platform: &mut Scripted, request: &str) -> Value {
    serde_json::from_str(&perform(platform, &mut Probe::default(), request)).expect("JSON")
}

fn ok(status: u16, body: &str) -> Option<Result<Response, NoAnswer>> {
    Some(Ok(Response {
        status,
        headers: vec![],
        body: body.as_bytes().to_vec(),
    }))
}

// verifies: REQ-MDL-8
#[test]
fn the_response_echoes_the_requests_transaction_and_operation() {
    let answer = run(
        &mut Scripted::default(),
        &request("tx-1", "echo", json!({ "a": 1 })),
    );
    assert_eq!(
        answer,
        json!({
            "transaction": "tx-1",
            "operation": "echo",
            "outcome": { "status": "completed", "body": { "a": 1 } },
        })
    );
}

// verifies: REQ-MDL-8
#[test]
fn what_is_not_an_outside_request_is_refused_and_reaches_no_part() {
    for text in [
        "not json".to_owned(),
        json!({ "transaction": "tx-1", "operation": "echo" }).to_string(),
        json!({ "transaction": "tx-1", "operation": "echo", "arguments": [1] }).to_string(),
        json!({ "transaction": "", "operation": "echo", "arguments": {} }).to_string(),
        json!({ "transaction": "tx-1", "arguments": {} }).to_string(),
    ] {
        let answer = run(&mut Scripted::default(), &text);
        assert_eq!(
            answer["outcome"],
            json!({ "status": "refused", "reason": "request_not_allowed" }),
            "{text}"
        );
    }
}

// verifies: REQ-MDL-8
#[test]
fn a_destinations_answer_reaches_the_part_whole_and_the_call_names_the_operation() {
    let mut platform = Scripted {
        answer: ok(200, r#"{"result":"0x14a34"}"#),
        ..Scripted::default()
    };
    let answer = run(
        &mut platform,
        &request("tx-2", "fetch", json!({ "path": "/v1/x?y=1" })),
    );
    assert_eq!(
        answer["outcome"],
        json!({ "status": "completed", "body": { "status": 200, "body": r#"{"result":"0x14a34"}"# } })
    );
    assert_eq!(
        platform.sent,
        vec![Sent {
            operation: "fetch".to_owned(),
            scheme: Scheme::Https,
            host: "origin.example".to_owned(),
            port: 443,
            request: Request {
                method: Method::Get,
                path: "/v1/x?y=1".to_owned(),
                headers: vec![accept_json()],
                body: String::new(),
            },
        }]
    );
}

// verifies: REQ-ORD-1
#[test]
fn an_error_status_is_an_answer_and_no_answer_is_unknown() {
    let mut platform = Scripted {
        answer: ok(503, "busy"),
        ..Scripted::default()
    };
    let answer = run(&mut platform, &request("tx-3", "fetch", json!({})));
    assert_eq!(
        answer["outcome"],
        json!({ "status": "failed", "body": { "status": 503, "body": "busy" } })
    );
    for no_answer in [NoAnswer::Unknown, NoAnswer::Refused] {
        let mut platform = Scripted {
            answer: Some(Err(no_answer)),
            ..Scripted::default()
        };
        let answer = run(&mut platform, &request("tx-3", "fetch", json!({})));
        assert_eq!(
            answer["outcome"],
            json!({ "status": "unknown" }),
            "{no_answer:?}"
        );
    }
}

// verifies: REQ-MDL-6
#[test]
fn a_secret_is_looked_up_for_the_request_in_flight_and_sent_as_a_sensitive_header() {
    let mut platform = Scripted {
        secrets: BTreeMap::from([("service.bearer".to_owned(), "s3cret".to_owned())]),
        answer: ok(200, "{}"),
        ..Scripted::default()
    };
    let answer = run(&mut platform, &request("tx-4", "register", json!({})));
    assert_eq!(
        answer["outcome"],
        json!({ "status": "completed", "body": { "status": 200 } })
    );
    assert_eq!(
        platform.looked_up,
        vec![(
            "tx-4".to_owned(),
            "register".to_owned(),
            "service.bearer".to_owned()
        )]
    );
    let sent = &platform.sent[0];
    assert_eq!((sent.host.as_str(), sent.port), ("service.example", 8443));
    let authorization = sent
        .request
        .headers
        .iter()
        .find(|h| h.name == "authorization")
        .expect("the bearer");
    assert!(authorization.sensitive);
    assert_eq!(authorization.value, "Bearer s3cret");
    // Nothing of the secret is printed, from the header or the secret itself.
    assert!(!format!("{authorization:?}").contains("s3cret"));
    assert!(!format!("{:?}", Secret("s3cret".to_owned())).contains("s3cret"));
    // And it never reaches the answer.
    assert!(!answer.to_string().contains("s3cret"));
}

// verifies: REQ-MDL-6
#[test]
fn a_refused_secret_sends_nothing() {
    let mut platform = Scripted {
        answer: ok(200, "{}"),
        ..Scripted::default()
    };
    let answer = run(&mut platform, &request("tx-5", "register", json!({})));
    assert_eq!(
        answer["outcome"],
        json!({ "status": "refused", "reason": "undeclared_secret" })
    );
    assert!(platform.sent.is_empty());
}

// verifies: REQ-MDL-8
#[test]
fn every_outcome_is_written_as_the_contract_writes_it() {
    let answer = run(
        &mut Scripted::default(),
        &request("tx-6", "count", json!({})),
    );
    assert_eq!(
        answer["outcome"],
        json!({ "status": "completed", "body": { "value": 3 } })
    );
    let answer = run(
        &mut Scripted::default(),
        &request("tx-6", "other", json!({})),
    );
    assert_eq!(
        answer["outcome"],
        json!({ "status": "refused", "reason": "undeclared_operation" })
    );
    for reason in [
        Reason::UndeclaredOperation,
        Reason::UndeclaredDestination,
        Reason::UndeclaredSecret,
        Reason::AddressNotAllowed,
        Reason::RedirectToUndeclaredDestination,
        Reason::LimitReached,
        Reason::PeerNotVerified,
        Reason::RequestNotAllowed,
        Reason::ResponseTooLarge,
    ] {
        let name = reason.name();
        assert!(
            name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{name}"
        );
    }
}

// verifies: REQ-MDL-8
#[test]
fn a_part_starts_with_nothing_of_the_platform() {
    // The real platform answers a state read only while an outside request is in flight; the runner gives a part none
    // at start, so a part can't load records there that would read as empty after every restart.
    let mut platform = Scripted {
        state: BTreeMap::from([("origin".to_owned(), "seeded".to_owned())]),
        ..Scripted::default()
    };
    let mut part = Probe::default();
    start(&mut platform, &mut part).expect("started");
    assert!(part.started);
    assert!(
        platform.state_asked.is_empty()
            && platform.looked_up.is_empty()
            && platform.sent.is_empty()
            && platform.writes.is_empty()
    );
}

// verifies: REQ-MDL-8
#[test]
fn a_conditional_write_claims_a_key_once_and_a_second_claim_reads_the_version() {
    let mut platform = Scripted::default();
    let first = run(
        &mut platform,
        &request("tx-7", "claim", json!({ "key": "claim/x" })),
    );
    assert_eq!(
        first["outcome"],
        json!({ "status": "completed", "body": { "version": 1 } })
    );
    let second = run(
        &mut platform,
        &request("tx-8", "claim", json!({ "key": "claim/x" })),
    );
    assert_eq!(
        second["outcome"],
        json!({ "status": "failed", "body": { "held": 1 } })
    );
    // Both asked for a key that must not exist yet: never a blind put.
    assert_eq!(
        platform.writes,
        vec![
            ("claim/x".to_owned(), "claimed".to_owned(), None),
            ("claim/x".to_owned(), "claimed".to_owned(), None)
        ]
    );
}

// verifies: REQ-MDL-8
#[test]
fn a_part_takes_the_time_from_cores_clock_and_has_none_when_it_gives_none() {
    let mut platform = Scripted {
        clock: Some("2026-12-08T13:00:00Z".to_owned()),
        ..Scripted::default()
    };
    let answer = run(&mut platform, &request("setup", "now", json!({})));
    assert_eq!(
        answer["outcome"],
        json!({ "status": "completed", "body": { "now": "2026-12-08T13:00:00Z" } })
    );
    let answer = run(
        &mut Scripted::default(),
        &request("setup", "now", json!({})),
    );
    assert_eq!(answer["outcome"], json!({ "status": "unknown" }));
}
