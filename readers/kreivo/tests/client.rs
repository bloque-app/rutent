//! The light client's framing and limits. The client itself needs a network and is run on a test network.

use rutent_reader_kreivo::client::{
    MAX_PENDING_REQUESTS, MAX_SUBSCRIPTIONS, answer, from_hex, request,
};
use serde_json::json;

// verifies: DEC-28
#[test]
fn the_json_rpc_limits_are_real_not_the_maximum() {
    const { assert!(MAX_PENDING_REQUESTS < 1024 && MAX_PENDING_REQUESTS > 0) };
    const { assert!(MAX_SUBSCRIPTIONS < 1024 && MAX_SUBSCRIPTIONS > 0) };
}

// verifies: DEC-28
#[test]
fn a_request_is_json_rpc_2_with_its_id() {
    let text = request(7, "chainSpec_v1_genesisHash", json!([]));
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["jsonrpc"], "2.0");
    assert_eq!(v["id"], 7);
    assert_eq!(v["method"], "chainSpec_v1_genesisHash");
}

// verifies: DEC-28
#[test]
fn only_the_answer_to_the_request_is_taken_and_notifications_are_skipped() {
    let ok = r#"{"jsonrpc":"2.0","id":7,"result":"0xab"}"#;
    assert_eq!(answer(ok, 7), Some(Ok(json!("0xab"))));
    assert_eq!(answer(ok, 8), None);
    let notification = r#"{"jsonrpc":"2.0","method":"chainHead_v1_followEvent","params":{}}"#;
    assert_eq!(answer(notification, 7), None);
    assert_eq!(answer("not json", 7), None);
    let error = r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"no runtime"}}"#;
    assert_eq!(answer(error, 7), Some(Err("no runtime".to_owned())));
}

// verifies: DEC-28
#[test]
fn hex_is_read_strictly() {
    assert_eq!(from_hex("0x00ff"), Ok(vec![0, 255]));
    assert!(from_hex("00ff").is_err());
    assert!(from_hex("0xf").is_err());
    assert!(from_hex("0xzz").is_err());
    // A multi-byte character is refused, never sliced through.
    assert!(from_hex("0xé0").is_err());
    assert!(from_hex("0x0é").is_err());
    assert!(from_hex("0x€€").is_err());
}
