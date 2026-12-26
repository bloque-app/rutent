//! The reader's saved state (`T-031-02` part 4), on a stand-in for the host's sealing.

mod common;

use std::fs;

use common::{DAY, Dir, Host, anchor, rules};
use rutent_reader_kreivo::state::{Discard, SEAL_FILE, STATE_FILE, load, save, without_finality};
use serde_json::{Value, json};

/// A moment a day after the compiled checkpoint, and a relay database of a block just before it.
fn now() -> i64 {
    anchor().at + DAY
}

fn relay() -> String {
    common::relay_db_at(now() - 60)
}

const GENESIS: &str = "0xc710a5f16adc17bcd212cff0aedcbf1c1212a043cdc0fb2dcba861efe5305b01";

/// A database in the shape smoldot-light's own serialiser writes (`SerdeDatabase`, `light-base/src/database.rs` in the
/// `bloque-app/smoldot` fork at `67ad6c37`): `genesisHash` hex with no prefix, `chain` (what it writes for the chain
/// information), `nodes` a map of base58 peer id to addresses, and the runtime hint as `runtimeCode` (base64, no
/// padding), `codeMerkleValue` (hex) and `codeClosestAncestor` (nibbles).
fn database(genesis: &str, finalised_header: &str) -> String {
    json!({
        "genesisHash": genesis.trim_start_matches("0x"),
        "chain": {"version": "1", "finalized_block_header": finalised_header, "grandpa_authorities": ["x"]},
        "nodes": {"12D3KooWPeer": ["/dns/peer.example/tcp/30333"]},
        "codeMerkleValue": "ab",
        "runtimeCode": "Y2Q",
        "codeClosestAncestor": "0a"
    })
    .to_string()
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// Saves both databases, Kreivo's being `kreivo`.
fn save_both(dir: &Dir, kreivo: &str) -> Result<(), rutent_reader_kreivo::state::SaveError> {
    save(
        &dir.0,
        &relay(),
        kreivo,
        &anchor().genesis_hash,
        GENESIS,
        &Host("key"),
    )
}

/// The saved content with `kreivo` as Kreivo's part, sealed with the host's own key.
fn put(dir: &Dir, kreivo: &str) {
    let content = json!({"v": 2, "relay": parsed(&relay()), "kreivo": parsed(kreivo)}).to_string();
    common::put_sealed(dir, &content, &Host("key"));
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn kreivo_reader_resumes_after_a_restart_from_its_saved_relay_root_and_its_saved_peers() {
    let scratch = Dir::new();
    save_both(&scratch, &database(GENESIS, "0x01")).unwrap();
    // A restart: a new reader, the same host key, reads what the last one saved: its peers and its runtime hint,
    // never Kreivo's chain information, and the relay chain's, which passes the load rule.
    let resumed = load(&scratch.0, &rules(now()), &Host("key")).unwrap();
    let kreivo = parsed(&resumed.kreivo);
    assert_eq!(
        kreivo["nodes"]["12D3KooWPeer"][0],
        "/dns/peer.example/tcp/30333"
    );
    assert_eq!(kreivo["codeMerkleValue"], "ab");
    assert!(kreivo.get("chain").is_none(), "no parachain finality");
    let root = parsed(&resumed.relay.expect("a relay root"));
    assert_eq!(root["chain"], parsed(&relay())["chain"]);
}

// verifies: DEC-28
#[test]
fn kreivo_reader_discards_a_saved_state_that_does_not_descend_from_the_pinned_genesis() {
    let scratch = Dir::new();
    let other = format!("0x{}", "ab".repeat(32));
    // The reader never even saves one, and a sealed one that is there anyway is discarded whole on resume.
    assert!(save_both(&scratch, &database(&other, "0x01")).is_err());
    put(&scratch, &database(&other, "0x01"));
    assert_eq!(
        load(&scratch.0, &rules(now()), &Host("key")),
        Err(Discard::OtherGenesis)
    );
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn kreivo_reader_takes_saved_finality_from_the_relay_root_alone_and_only_within_its_age() {
    // Kreivo's own chain information is never kept, whatever it claims.
    for header in [
        "0x01",
        "0xffffffff",
        &format!("0x{}", "00".repeat(64)),
        "not even hex",
    ] {
        let kept = without_finality(&database(GENESIS, header), GENESIS).unwrap();
        assert!(
            parsed(&kept).get("chain").is_none(),
            "claim {header} kept nothing"
        );
    }
    assert_eq!(without_finality("{}", GENESIS), Err(Discard::Undecodable));
    assert_eq!(without_finality("[]", GENESIS), Err(Discard::Undecodable));
    // The relay chain's is used only while its block is under seven days old.
    let scratch = Dir::new();
    save_both(&scratch, &database(GENESIS, "0x01")).unwrap();
    let later = now() + 7 * DAY;
    let resumed = load(&scratch.0, &rules(later), &Host("key")).unwrap();
    assert_eq!(resumed.relay, Err(Discard::Stale));
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn a_relay_root_whose_header_cannot_be_read_is_not_used() {
    let scratch = Dir::new();
    let mut root = parsed(&relay());
    root["chain"]["finalized_block_header"] = json!("00ff");
    let content = json!({
        "v": 2,
        "relay": root,
        "kreivo": parsed(&database(GENESIS, "0x01")),
    })
    .to_string();
    common::put_sealed(&scratch, &content, &Host("key"));
    let resumed = load(&scratch.0, &rules(now()), &Host("key")).unwrap();
    assert_eq!(resumed.relay, Err(Discard::Undecodable));
    assert!(parsed(&resumed.kreivo).get("chain").is_none());
}

// verifies: DEC-28
#[test]
fn kreivo_reader_discards_a_saved_state_whose_seal_does_not_check() {
    let scratch = Dir::new();
    save_both(&scratch, &database(GENESIS, "0x01")).unwrap();
    // Sealed under another key (not the host's), a state edited after it was sealed (a forged peer), and a state with
    // no seal.
    assert_eq!(
        load(&scratch.0, &rules(now()), &Host("another key")),
        Err(Discard::SealDoesNotCheck)
    );
    let forged = fs::read_to_string(scratch.0.join(STATE_FILE))
        .unwrap()
        .replace("peer.example", "attacker.example");
    fs::write(scratch.0.join(STATE_FILE), forged).unwrap();
    assert_eq!(
        load(&scratch.0, &rules(now()), &Host("key")),
        Err(Discard::SealDoesNotCheck)
    );
    fs::remove_file(scratch.0.join(SEAL_FILE)).unwrap();
    assert_eq!(
        load(&scratch.0, &rules(now()), &Host("key")),
        Err(Discard::Missing)
    );
}
