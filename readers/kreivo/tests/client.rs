//! The light client's framing and limits. The client itself needs a network and is run on a test network.

use rutent_reader_kreivo::client::{
    MAX_PENDING_REQUESTS, MAX_SUBSCRIPTIONS, answer, block_through, from_hex, request,
};
use rutent_reader_kreivo::startup::Block;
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

/// What `block_through` gives of a node whose `state_queryStorageAt` answers `read`, and what it was asked.
fn block_of(read: serde_json::Value) -> (Result<Block, String>, Vec<String>) {
    let mut asked = Vec::new();
    let block = block_through(
        &mut |method, params| {
            asked.push(format!("{method} {params}"));
            match method {
                "chain_getBlock" => Ok(json!({"block": {
                    "header": {"parentHash": "0x01", "number": "0x2"},
                    "extrinsics": [],
                }})),
                "state_queryStorageAt" => Ok(read.clone()),
                "state_getStorage" => Ok(json!("0x00")),
                other => Err(format!("no {other}")),
            }
        },
        "0xab",
    );
    (block, asked)
}

const EVENTS: &str = "0x26aa394eea5630e07c48ae0c9558cef780d41e5e16056765bc8461851072c9d7";
const NOW: &str = "0xf0c365c3cf59d671eb72da0e7a4113c49f1f0515f462cdcf84e0f1d6045dfcbb";

// verifies: DEC-28
#[test]
fn a_blocks_events_and_time_are_read_in_one_request_at_its_hash() {
    let (block, asked) = block_of(json!([{"block": "0xab", "changes": [
        [NOW, "0x0700000000000000"],
        [EVENTS, "0x00"],
    ]}]));
    let block = block.unwrap();
    assert_eq!(block.now, [7, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(block.events, [0]);
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(
        asked[1],
        format!("state_queryStorageAt [[\"{EVENTS}\",\"{NOW}\"],\"0xab\"]")
    );
}

// verifies: DEC-28
#[test]
fn a_block_whose_time_or_events_are_not_given_at_its_hash_is_not_read() {
    let events = json!([EVENTS, "0x00"]);
    let now = json!([NOW, "0x0700000000000000"]);
    for (what, read) in [
        ("no time", json!([{"block": "0xab", "changes": [events]}])),
        (
            "a null time",
            json!([{"block": "0xab", "changes": [events, [NOW, null]]}]),
        ),
        ("no events", json!([{"block": "0xab", "changes": [now]}])),
        (
            "another block",
            json!([{"block": "0xcd", "changes": [events, now]}]),
        ),
        ("nothing", json!([])),
    ] {
        let (block, _) = block_of(read);
        assert!(block.is_err(), "{what}: {block:?}");
    }
}
