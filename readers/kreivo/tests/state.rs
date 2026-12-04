//! The reader's saved state (`T-031-02` part 4), on a stand-in for the host's sealing.

use std::fs;

use rutent_reader_kreivo::pins::sha256_hex;
use rutent_reader_kreivo::state::{
    Discard, SEAL_FILE, STATE_FILE, Sealer, load, save, without_finality,
};
use serde_json::{Value, json};

/// A sealer with a key of its own: the seal is the digest hashed with that key.
struct Host(&'static str);

impl Sealer for Host {
    fn seal(&self, digest: &str) -> Result<String, String> {
        Ok(sha256_hex(format!("{}{digest}", self.0).as_bytes()))
    }
    fn check(&self, digest: &str, seal: &str) -> bool {
        self.seal(digest).is_ok_and(|s| s == seal)
    }
}

const GENESIS: &str = "0xb0a8d493285c2df73290dfb7e61f870f17b41801197a149ca93654499ea3dafe";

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

/// A scratch directory removed when dropped, without a dependency.
struct Dir(std::path::PathBuf);

impl Dir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "kreivo-state-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Dir(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn kreivo_reader_resumes_after_a_restart_from_its_pinned_checkpoint_with_its_saved_peers_and_trusts_no_saved_finality()
 {
    let scratch = Dir::new();
    save(
        &scratch.0,
        &database(GENESIS, "0x01"),
        GENESIS,
        &Host("key"),
    )
    .unwrap();
    // A restart: a new reader, the same host key, reads what the last one saved: its peers and its runtime hint, and
    // no chain information at all, so the light client warp-syncs from the pinned checkpoint.
    let resumed = parsed(&load(&scratch.0, GENESIS, &Host("key")).unwrap());
    assert_eq!(
        resumed["nodes"]["12D3KooWPeer"][0],
        "/dns/peer.example/tcp/30333"
    );
    assert_eq!(resumed["codeMerkleValue"], "ab");
    assert!(
        resumed.get("chain").is_none(),
        "no finality in what resumes"
    );
}

// verifies: DEC-28
#[test]
fn kreivo_reader_discards_a_saved_state_that_does_not_descend_from_the_pinned_genesis() {
    let scratch = Dir::new();
    let other = format!("0x{}", "ab".repeat(32));
    // The reader never even saves one, and a sealed one that is there anyway is discarded whole on resume.
    assert!(save(&scratch.0, &database(&other, "0x01"), GENESIS, &Host("key")).is_err());
    let content = database(&other, "0x01");
    fs::write(scratch.0.join(STATE_FILE), &content).unwrap();
    fs::write(
        scratch.0.join(SEAL_FILE),
        Host("key").seal(&sha256_hex(content.as_bytes())).unwrap(),
    )
    .unwrap();
    assert_eq!(
        load(&scratch.0, GENESIS, &Host("key")),
        Err(Discard::OtherGenesis)
    );
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn kreivo_reader_discards_a_saved_state_whose_finality_it_cannot_verify_from_the_pinned_checkpoint()
{
    // Whatever finality a state claims, the reader cannot verify it from the pinned checkpoint, so it keeps none of
    // it: chain information of any claim, a header far ahead, one before the checkpoint, or a mangled one, is gone.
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
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn a_sealed_state_carrying_chain_information_is_ignored_for_finality() {
    let scratch = Dir::new();
    // A state a stand-in sealed with the host's own key, chain information and all: the seal checks, and the
    // finality it carries is still not used.
    let content = database(GENESIS, "0x17df6633ce41afccc5626c4ae5706b6a67756ed1");
    fs::write(scratch.0.join(STATE_FILE), &content).unwrap();
    fs::write(
        scratch.0.join(SEAL_FILE),
        Host("key").seal(&sha256_hex(content.as_bytes())).unwrap(),
    )
    .unwrap();
    let resumed = load(&scratch.0, GENESIS, &Host("key")).unwrap();
    let resumed = parsed(&resumed);
    assert!(resumed.get("chain").is_none());
    assert_eq!(
        resumed["nodes"]["12D3KooWPeer"][0],
        "/dns/peer.example/tcp/30333"
    );
}

// verifies: DEC-28
#[test]
fn kreivo_reader_discards_a_saved_state_whose_seal_does_not_check() {
    let scratch = Dir::new();
    save(
        &scratch.0,
        &database(GENESIS, "0x01"),
        GENESIS,
        &Host("key"),
    )
    .unwrap();
    // Sealed under another key (not the host's), a state edited after it was sealed (a forged peer), and a state with
    // no seal.
    assert_eq!(
        load(&scratch.0, GENESIS, &Host("another key")),
        Err(Discard::SealDoesNotCheck)
    );
    let forged = fs::read_to_string(scratch.0.join(STATE_FILE))
        .unwrap()
        .replace("peer.example", "attacker.example");
    fs::write(scratch.0.join(STATE_FILE), forged).unwrap();
    assert_eq!(
        load(&scratch.0, GENESIS, &Host("key")),
        Err(Discard::SealDoesNotCheck)
    );
    fs::remove_file(scratch.0.join(SEAL_FILE)).unwrap();
    assert_eq!(
        load(&scratch.0, GENESIS, &Host("key")),
        Err(Discard::Missing)
    );
}
