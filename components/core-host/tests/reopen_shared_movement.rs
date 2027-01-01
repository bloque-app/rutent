//! The core host reopened on a log written before one public movement evidenced one segment of a private rail's close
//! (`REQ-ORD-38`): it opens, and says which movement.

mod support;

use rutent_contracts::router_api::Id;
use rutent_core_audit::log::{Store, record};
use rutent_core_host::CoreHost;
use rutent_core_host::stores::log_store;
use serde_json::{Value, json};
use support::Deployment;

/// A verified entry of Core's.
fn entry(what: Value) -> Vec<u8> {
    let outcome = if what["call"] == "effect" {
        "to_take_effect"
    } else {
        "observed"
    };
    let entry = serde_json::from_value(json!({
        "kind": "verified",
        "who": { "party": "rutent", "acts": "rutent-core", "role": "core", "kind": "component" },
        "what": what,
        "when": { "at": "2026-11-10T09:00:00Z", "source": "core_clock" },
        "outcome": { "status": outcome },
    }))
    .expect("a verified entry");
    record(&entry).expect("its record")
}

fn receipt() -> Value {
    json!({ "log": "log-1", "index": 0, "entry": { "algorithm": "sha-256", "value": format!("{:064x}", 0) } })
}

/// An order of two parts, each a deposit into a private rail, both parts' evidence naming one movement.
fn older_records() -> Vec<Vec<u8>> {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let deposit = |segment: &str| {
        json!({ "segment_id": segment, "provider": "reserve-wallet", "kind": "deposit",
                "from": { "node": "polygon", "asset": usdc },
                "to": { "node": { "network": "bank-rail" }, "asset": usdc } })
    };
    let withdrawal = |segment: &str| {
        json!({ "segment_id": segment, "provider": "reserve-x", "kind": "withdrawal",
                "from": { "node": { "network": "co-ach" }, "asset": usdc },
                "to": { "node": "polygon", "asset": usdc } })
    };
    let mut records = vec![entry(json!({ "call": "input", "input": {
        "record_id": "rec-1", "recorded_at": "2026-11-10T09:00:00Z", "time_source": "core_clock",
        "source": { "kind": "orchestrator", "id": "rutent-core" }, "standing": "stated",
        "subject": { "order": "ord-1" },
        "observed": { "kind": "route_chosen", "decision_record": "dr-1", "parts": [
            { "part_id": "p1", "segments": [withdrawal("p1-s1"), deposit("p1-s2")] },
            { "part_id": "p2", "segments": [withdrawal("p2-s1"), deposit("p2-s2")] },
        ] },
    }}))];
    for segment in ["p1-s2", "p2-s2"] {
        records.push(entry(json!({
            "call": "effect",
            "action": {
                "kind": "move_value", "order": "ord-1", "segment": segment, "provider": "reserve-wallet",
                "origin_reserve": "reserve-wallet", "authorisation": "auth-1",
                "route": {
                    "destination": { "reserve": "reserve-wallet", "node": { "network": "bank-rail" }, "account": "acct-9" },
                    "to_asset": usdc, "delivers": "1000",
                },
            },
            "decision": { "request": "req-1", "decision": "dec-1", "answer": "permit", "receipt": receipt() },
        })));
    }
    for segment in ["p1-s2", "p2-s2"] {
        records.push(entry(json!({
            "call": "evidence", "evidence": format!("ev-{segment}"), "order": "ord-1", "segment": segment,
            "grade": 1, "whose": "polygon", "rests_on": [receipt()],
            "movement": { "network": "polygon", "id": "0xabc:0", "node": "bank-rail",
                          "read_by": { "reader": "polygon-reader", "version": "0.1.0" } },
        })));
    }
    records
}

// verifies: REQ-ORD-38, REQ-OPS-1
#[test]
fn the_host_opens_on_an_older_log_holding_one_movement_on_two_parts_and_says_so_at_every_opening() {
    let deployment = Deployment::new("shared-movement");
    let settings = deployment.settings();
    drop(CoreHost::start(&settings).expect("the host runs"));
    {
        let (mut store, _) =
            log_store(&settings.log, rutent_core_audit::log::store::os_sync()).expect("the store");
        for bytes in older_records() {
            store.append(&bytes).expect("appended");
        }
    }
    let order = Id::new("ord-1").expect("an id");
    let mut states = Vec::new();
    for opening in 1..=2 {
        let host = CoreHost::start(&settings).expect("the host opens on the older log");
        let lines: Vec<&String> = host
            .start_alerts()
            .iter()
            .filter(|l| l.contains("private rail"))
            .collect();
        assert_eq!(lines.len(), 1, "{opening}: {:?}", host.start_alerts());
        assert!(
            lines[0].contains("order=ord-1")
                && lines[0].contains("network=polygon")
                && lines[0].contains("segments=p1-s2,p2-s2"),
            "{}",
            lines[0]
        );
        states.push(host.segments().order(&order).cloned());
    }
    assert!(states[0].is_some(), "Core follows the order");
    assert_eq!(states[0], states[1], "an opening changes nothing of it");
}
