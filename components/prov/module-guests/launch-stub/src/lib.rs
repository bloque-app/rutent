//! A stub of a launch provider (`D-M1`'s checkpoint): the smallest module that is admitted like a launch provider and
//! reaches the outside world only through the outside-part runner.
//!
//! - The **sandboxed part** is a reserve: `M1`'s role stand-in answers every operation, except the operator's question
//!   of what a holding account holds (`holding_balance`, `REQ-AUD-15`). For that one it asks its outside part
//!   [`FETCH`] under the question's transaction and answers with the balance that comes back, digits only. Anything
//!   else that comes back, or nothing, leaves the question unanswered: the part returns no result, and the platform
//!   reads that as no answer, so the question is asked again (never a guessed zero).
//! - The **outside part** is built on `rutent-outside`: [`FETCH`] is one HTTPS GET to the declared destination
//!   [`ORIGIN_HOST`], whose answer is read as `{"balance": "<digits>"}`. It holds no secret. It remembers the last
//!   balance it read for each node and asset in its own state, by conditional writes only ([`remember`]): the first
//!   claims the key (it must not exist yet); a later one finds it taken, reads its version and writes over that
//!   version. A write that doesn't land never stops the answer: what it remembers is the stub's, not the operator's.
//!
//! The stub names no real service: [`ORIGIN_HOST`] is under `.example`, and a deployment that runs it maps that name to
//! a server of its own (a test profile's egress names).

#[cfg(all(feature = "sandboxed", feature = "outside"))]
compile_error!("choose one part: `sandboxed` or `outside`");

/// The one outside operation.
pub const FETCH: &str = "fetch";

/// The one destination's host.
pub const ORIGIN_HOST: &str = "origin.launch-stub.example";

/// Whether `text` is a balance: one or more digits, no sign, no leading zero but a lone `0`, at most 39 of them.
fn is_balance(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 39
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'))
}

#[cfg(feature = "sandboxed")]
mod sandboxed {
    use std::cell::RefCell;

    use rutent_conformance::role::stand_in::Reserve;
    use rutent_conformance::role::{RoleProvider, SuiteContext};
    use rutent_contracts::provider_role::{
        HoldingBalanceAnswer, HoldingBalanceOutcome, HoldingBalanceResult, Operation, ResultBody,
        Statement,
    };
    use serde_json::{Value, json};

    use super::{FETCH, is_balance};

    wit_bindgen::generate!({ world: "sandboxed", path: "../../src/module/wit" });

    use rutent::binding::outside_requests;

    thread_local! {
        static PROVIDER: RefCell<Option<Reserve>> = const { RefCell::new(None) };
    }

    struct Part;

    impl Guest for Part {
        fn start() -> Result<(), String> {
            PROVIDER.with(|p| *p.borrow_mut() = Some(Reserve::new(&SuiteContext::default())));
            Ok(())
        }

        fn handle(operation: String) -> Vec<u8> {
            let Ok(operation) = serde_json::from_str::<Statement<Operation>>(&operation) else {
                return b"not an operation".to_vec();
            };
            if let Operation::HoldingBalance(question) = &operation.statement {
                let Some(balance) = ask(
                    &question.transaction,
                    FETCH,
                    json!({ "node": question.node, "asset": question.asset }),
                )
                .and_then(|body| body["balance"].as_str().map(str::to_owned))
                .filter(|b| is_balance(b)) else {
                    return b"unanswered".to_vec();
                };
                let result = ResultBody::HoldingBalance(HoldingBalanceResult {
                    transaction: question.transaction.clone(),
                    outcome: HoldingBalanceOutcome::Answered(HoldingBalanceAnswer { balance }),
                });
                return serde_json::to_vec(&result).unwrap_or_default();
            }
            PROVIDER.with(|p| match p.borrow_mut().as_mut() {
                Some(provider) => {
                    serde_json::to_vec(&provider.handle(&operation).statement().statement)
                        .unwrap_or_default()
                }
                None => b"not started".to_vec(),
            })
        }
    }

    /// One outside request; the body of its outcome when it completed and echoes what was asked, else nothing.
    fn ask(transaction: &str, operation: &str, arguments: Value) -> Option<Value> {
        let request =
            json!({ "transaction": transaction, "operation": operation, "arguments": arguments });
        let response: Value =
            serde_json::from_str(&outside_requests::request(&request.to_string())).ok()?;
        (response["transaction"] == transaction
            && response["operation"] == operation
            && response["outcome"]["status"] == "completed")
            .then(|| response["outcome"]["body"].clone())
    }

    export!(Part);
}

#[cfg(feature = "outside")]
mod outside {
    use rutent_outside::serde_json::{Map, Value, json};
    use rutent_outside::{Outcome, Part, Reason, Served, WriteError};

    use super::{FETCH, ORIGIN_HOST, is_balance};

    /// What an identifier may hold, so it goes into a query as it is (`provider-role`'s `identifier`).
    fn is_identifier(text: &str) -> bool {
        !text.is_empty()
            && text.len() <= 128
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    }

    #[derive(Default)]
    struct Stub;

    impl Part for Stub {
        fn perform(&mut self, served: &mut Served<'_>, arguments: &Map<String, Value>) -> Outcome {
            if served.operation() != FETCH {
                return Outcome::Refused(Reason::UndeclaredOperation);
            }
            let (Some(node), Some(asset)) = (
                arguments
                    .get("node")
                    .and_then(Value::as_str)
                    .filter(|t| is_identifier(t)),
                arguments
                    .get("asset")
                    .and_then(Value::as_str)
                    .filter(|t| is_identifier(t)),
            ) else {
                return Outcome::Refused(Reason::RequestNotAllowed);
            };
            let path = format!("/balance?node={node}&asset={asset}");
            match served.endpoint(ORIGIN_HOST, 443).get(&path) {
                Ok((200, body)) => {
                    let balance = serde_json_balance(&body);
                    match balance {
                        Some(balance) => {
                            remember(served, &format!("balance/{node}/{asset}"), &balance);
                            Outcome::completed(json!({ "balance": balance }))
                        }
                        None => {
                            Outcome::failed(json!({ "status": 200, "reason": "not a balance" }))
                        }
                    }
                }
                Ok((status, _)) => Outcome::failed(json!({ "status": status })),
                // No answer: the read is unknown, never a zero.
                Err(_) => Outcome::Unknown,
            }
        }
    }

    /// Keeps `value` under `key`, by conditional writes alone: a claim of a key that must not exist yet; where it
    /// exists, its version read and written over. One retry: a second conflict, or anything else, leaves it as it is.
    fn remember(served: &mut Served<'_>, key: &str, value: &str) {
        match served.write(key, value, None) {
            Err(WriteError::Conflict | WriteError::Unknown) => {
                if let Some(entry) = served.entry(key) {
                    let _ = served.write(key, value, Some(entry.version));
                }
            }
            Ok(_) | Err(WriteError::OverBound | WriteError::Unavailable) => {}
        }
    }

    /// The balance in a `{"balance": "<digits>"}` answer.
    fn serde_json_balance(body: &str) -> Option<String> {
        let value: Value = rutent_outside::serde_json::from_str(body).ok()?;
        value
            .get("balance")
            .and_then(Value::as_str)
            .filter(|b| is_balance(b))
            .map(str::to_owned)
    }

    rutent_outside::export_part!(Stub);
}

#[cfg(test)]
mod tests {
    use super::is_balance;

    // verifies: REQ-AUD-15
    #[test]
    fn a_balance_is_digits_alone() {
        for good in ["0", "7", "12345", &"9".repeat(39)] {
            assert!(is_balance(good), "{good}");
        }
        for bad in ["", "-1", "01", "1.5", "1e3", " 1", &"9".repeat(40)] {
            assert!(!is_balance(bad), "{bad}");
        }
    }
}
