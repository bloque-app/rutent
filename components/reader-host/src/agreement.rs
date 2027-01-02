//! What an RPC pool's endpoints agree on (`T-031-10`, `DEC-28`): the fields its reader reads, each in its canonical
//! form, never their whole answers.
//!
//! Nodes on different clients answer one JSON-RPC call with different fields around the ones a reader reads: one adds
//! a receipt's gas figures, another a field of its own chain's, a third leaves out a log's `removed`. A pool that
//! compared whole answers would never agree across clients, and every movement read through it would be unreadable.
//! So the host compares, for each call the EVM reader makes, only what that reader reads from it:
//!
//! - `eth_chainId` and `eth_blockNumber`: the quantity;
//! - `eth_getBlockTransactionCountByNumber`: the quantity, or `null` for a block the node doesn't have;
//! - `eth_getTransactionReceipt`: `null` for a transaction the node doesn't have, or the receipt's status, its block's
//!   number and hash, and each log's address, topics and data, the logs in their order, which is each log's position
//!   among its transaction's own;
//! - `eth_getLogs`: each log's address, topics, data, transaction hash and whether a reorg removed it, in their order;
//! - an error: that there is one, whatever the node says of it, since a reader reads nothing more from it.
//!
//! Each field is taken in its canonical form: a quantity as `0x` and lowercase hex digits with no leading zeros, a hash,
//! an address or data as `0x` and lowercase hex digits of the field's length. A field one endpoint omits, or gives in
//! no form of that field's, is a disagreement on that field: that endpoint's answer agrees with no other, even another
//! that omits it too, and is never taken as agreeing by leaving the field out. A call of any other method is compared
//! whole, as before, so a reader that asks something the host doesn't know agrees no more easily than it did.
//!
//! The host hands the reader the agreed fields alone, in the JSON-RPC answer's own shape (`jsonrpc`, the request's
//! `id`, and `result` or `error`): a reader reads nothing an endpoint said that the quorum didn't agree on.

use serde_json::{Map, Value, json};

/// One endpoint's answer, as the pool compares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Compared {
    /// What the reader reads from it, each field in its canonical form, as the JSON-RPC answer it hands the reader.
    Fields(Value),
    /// A field the reader reads is missing, or in no form of that field's: this answer agrees with no other.
    Disagreeing,
}

/// `answer` to the JSON-RPC `request`, as the pool compares it.
pub(crate) fn compared(request: &Value, answer: &Value) -> Compared {
    let Some(read) = request
        .get("method")
        .and_then(Value::as_str)
        .and_then(Read::of)
    else {
        // A method the host doesn't know: its whole answer, as it came.
        return Compared::Fields(answer.clone());
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(answer) = answer.as_object() else {
        return Compared::Disagreeing;
    };
    let fields = match (answer.get("result"), answer.get("error")) {
        (None, Some(Value::Object(_))) => {
            return Compared::Fields(json!({"jsonrpc": "2.0", "id": id, "error": {}}));
        }
        (Some(result), None) => read.fields(result),
        _ => None,
    };
    match fields {
        Some(result) => Compared::Fields(json!({"jsonrpc": "2.0", "id": id, "result": result})),
        None => Compared::Disagreeing,
    }
}

/// The calls whose answers the host compares by the fields the reader reads.
#[derive(Debug, Clone, Copy)]
enum Read {
    Quantity,
    QuantityOrNull,
    Receipt,
    Logs,
}

impl Read {
    fn of(method: &str) -> Option<Self> {
        Some(match method {
            "eth_chainId" | "eth_blockNumber" => Self::Quantity,
            "eth_getBlockTransactionCountByNumber" => Self::QuantityOrNull,
            "eth_getTransactionReceipt" => Self::Receipt,
            "eth_getLogs" => Self::Logs,
            _ => return None,
        })
    }

    /// The fields read from `result`, canonical, or `None` if one is missing or in no form of its own.
    fn fields(self, result: &Value) -> Option<Value> {
        match self {
            Self::Quantity => quantity(result),
            Self::QuantityOrNull if result.is_null() => Some(Value::Null),
            Self::QuantityOrNull => quantity(result),
            Self::Receipt if result.is_null() => Some(Value::Null),
            Self::Receipt => {
                let receipt = result.as_object()?;
                let logs = receipt
                    .get("logs")?
                    .as_array()?
                    .iter()
                    .map(|log| log_fields(log, &[]))
                    .collect::<Option<Vec<_>>>()?;
                Some(json!({
                    "status": quantity(receipt.get("status")?)?,
                    "blockNumber": quantity(receipt.get("blockNumber")?)?,
                    "blockHash": bytes(receipt.get("blockHash")?, Some(32))?,
                    "logs": logs,
                }))
            }
            Self::Logs => result
                .as_array()?
                .iter()
                .map(|log| log_fields(log, &["transactionHash", "removed"]))
                .collect::<Option<Vec<_>>>()
                .map(Value::Array),
        }
    }
}

/// A log's address, topics and data, and the `also` fields of `transactionHash` and `removed` named, canonical.
fn log_fields(log: &Value, also: &[&str]) -> Option<Value> {
    let log = log.as_object()?;
    let topics = log
        .get("topics")?
        .as_array()?
        .iter()
        .map(|topic| bytes(topic, Some(32)))
        .collect::<Option<Vec<_>>>()?;
    let mut fields = Map::new();
    fields.insert("address".into(), bytes(log.get("address")?, Some(20))?);
    fields.insert("topics".into(), Value::Array(topics));
    fields.insert("data".into(), bytes(log.get("data")?, None)?);
    for name in also {
        let value = log.get(*name)?;
        let canonical = match *name {
            "transactionHash" => bytes(value, Some(32))?,
            "removed" => Value::Bool(value.as_bool()?),
            _ => return None,
        };
        fields.insert((*name).into(), canonical);
    }
    Some(Value::Object(fields))
}

/// A quantity, `0x` and hex digits, as `0x` and lowercase hex digits with no leading zeros.
fn quantity(value: &Value) -> Option<Value> {
    let hex = value.as_str()?.strip_prefix("0x")?;
    if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let digits = hex.trim_start_matches('0').to_ascii_lowercase();
    Some(Value::String(if digits.is_empty() {
        "0x0".to_owned()
    } else {
        format!("0x{digits}")
    }))
}

/// Bytes, `0x` and an even number of hex digits, `length` bytes of them if it is named, as lowercase hex.
fn bytes(value: &Value, length: Option<usize>) -> Option<Value> {
    let hex = value.as_str()?.strip_prefix("0x")?;
    if hex.len() % 2 != 0
        || length.is_some_and(|n| hex.len() != 2 * n)
        || !hex.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some(Value::String(format!("0x{}", hex.to_ascii_lowercase())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": []})
    }

    fn receipt() -> Value {
        json!({
            "status": "0x1",
            "blockNumber": "0xa",
            "blockHash": format!("0x{}", "ab".repeat(32)),
            "logs": [{
                "address": format!("0x{}", "33".repeat(20)),
                "topics": [format!("0x{}", "dd".repeat(32))],
                "data": "0x01",
            }],
        })
    }

    fn answered(result: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 7, "result": result})
    }

    // verifies: DEC-28
    #[test]
    fn quantities_agree_in_their_canonical_form() {
        let one = compared(&request("eth_blockNumber"), &answered(json!("0x00A")));
        let other = compared(&request("eth_blockNumber"), &answered(json!("0xa")));
        assert_eq!(one, other);
        assert_eq!(
            one,
            Compared::Fields(json!({"jsonrpc": "2.0", "id": 7, "result": "0xa"}))
        );
        assert_eq!(
            compared(&request("eth_chainId"), &answered(json!("0x0"))),
            Compared::Fields(json!({"jsonrpc": "2.0", "id": 7, "result": "0x0"}))
        );
        for bad in [
            json!("0x"),
            json!("10"),
            json!("0xg1"),
            json!(10),
            Value::Null,
        ] {
            assert_eq!(
                compared(&request("eth_blockNumber"), &answered(bad.clone())),
                Compared::Disagreeing,
                "{bad}"
            );
        }
    }

    // verifies: DEC-28
    #[test]
    fn a_receipt_is_compared_by_what_the_reader_reads() {
        let mut dressed = receipt();
        dressed["effectiveGasPrice"] = json!("0x5");
        dressed["blockHash"] = json!(format!("0x{}", "AB".repeat(32)));
        dressed["logs"][0]["removed"] = json!(false);
        dressed["logs"][0]["logIndex"] = json!("0x3");
        let ask = request("eth_getTransactionReceipt");
        assert_eq!(
            compared(&ask, &answered(receipt())),
            compared(&ask, &answered(dressed))
        );
        assert_eq!(
            compared(&ask, &answered(Value::Null)),
            Compared::Fields(json!({"jsonrpc": "2.0", "id": 7, "result": null}))
        );
        for field in ["status", "blockNumber", "blockHash", "logs"] {
            let mut short = receipt();
            short.as_object_mut().unwrap().remove(field);
            assert_eq!(
                compared(&ask, &answered(short)),
                Compared::Disagreeing,
                "{field}"
            );
        }
        let mut long_hash = receipt();
        long_hash["blockHash"] = json!(format!("0x{}", "ab".repeat(33)));
        assert_eq!(compared(&ask, &answered(long_hash)), Compared::Disagreeing);
    }

    // verifies: DEC-28
    #[test]
    fn logs_name_their_transaction_and_whether_they_were_removed() {
        let log = json!({
            "address": format!("0x{}", "33".repeat(20)),
            "topics": [],
            "data": "0x",
            "transactionHash": format!("0x{}", "5e".repeat(32)),
            "removed": false,
            "blockNumber": "0xa",
        });
        let ask = request("eth_getLogs");
        let Compared::Fields(fields) = compared(&ask, &answered(json!([log.clone()]))) else {
            panic!("a log in its forms");
        };
        assert_eq!(fields["result"][0]["removed"], json!(false));
        assert!(fields["result"][0].get("blockNumber").is_none());
        let mut without = log;
        without.as_object_mut().unwrap().remove("removed");
        assert_eq!(
            compared(&ask, &answered(json!([without]))),
            Compared::Disagreeing
        );
    }

    // verifies: DEC-28
    #[test]
    fn an_error_is_one_whatever_it_says_and_an_unknown_method_is_compared_whole() {
        let ask = request("eth_getTransactionReceipt");
        let one = json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32000, "message": "a"}});
        let other = json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32603, "message": "b"}});
        assert_eq!(compared(&ask, &one), compared(&ask, &other));
        let both = json!({"jsonrpc": "2.0", "id": 7, "result": null, "error": {}});
        assert_eq!(compared(&ask, &both), Compared::Disagreeing);
        assert_eq!(compared(&ask, &json!("not json")), Compared::Disagreeing);
        let whole = json!({"jsonrpc": "2.0", "id": 7, "result": {"anything": 1}});
        assert_eq!(
            compared(&request("eth_call"), &whole),
            Compared::Fields(whole.clone())
        );
        assert_eq!(compared(&Value::Null, &whole), Compared::Fields(whole));
    }
}
