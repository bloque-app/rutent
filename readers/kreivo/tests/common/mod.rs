//! What the tests of the saved state share: relay databases in smoldot-light's shape, headers, a stand-in for the
//! host's sealing and a scratch directory.

#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use rutent_reader_kreivo::header as block_header;
use rutent_reader_kreivo::pins::{self, Anchor, KUSAMA_SPEC, PINS, sha256_hex};
use rutent_reader_kreivo::state::{Rules, Sealer};
use serde_json::{Value, json};

/// One day, in seconds.
pub const DAY: i64 = 86_400;

/// A sealer with a key of its own: the seal is the digest hashed with that key.
pub struct Host(pub &'static str);

impl Sealer for Host {
    fn seal(&self, digest: &str) -> Result<String, String> {
        Ok(sha256_hex(format!("{}{digest}", self.0).as_bytes()))
    }
    fn check(&self, digest: &str, seal: &str) -> bool {
        self.seal(digest).is_ok_and(|s| s == seal)
    }
}

/// A scratch directory, the reader's own (0700), removed when dropped.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "kreivo-root-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Dir(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The compiled relay checkpoint: its genesis, block number and pinned time.
pub fn anchor() -> Anchor {
    pins::relay_anchor().expect("the compiled checkpoint reads")
}

pub fn kreivo_genesis() -> String {
    let all = pins::parse(PINS).unwrap();
    pins::pin_of(&all, "kreivo-light.json")
        .unwrap()
        .genesis_hash
        .clone()
}

/// The load rules at the clock `now`.
pub fn rules(now: i64) -> Rules {
    Rules::pinned(Some(now)).expect("the pins read")
}

/// The relay slot (six seconds a slot) at or just before `time`, and the moment that slot started.
pub fn slot_at(time: i64) -> (u64, i64) {
    let slot = time / 6;
    (u64::try_from(slot).unwrap(), slot * 6)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SCALE's compact integer.
pub fn compact(n: u64) -> Vec<u8> {
    if n < 1 << 6 {
        vec![(n as u8) << 2]
    } else if n < 1 << 14 {
        (((n as u16) << 2) | 1).to_le_bytes().to_vec()
    } else if n < 1 << 30 {
        (((n as u32) << 2) | 2).to_le_bytes().to_vec()
    } else {
        let mut out = vec![0b1_0011];
        out.extend_from_slice(&n.to_le_bytes());
        out
    }
}

/// A SCALE header of block `number`, with one BABE pre-runtime digest (a secondary plain one) of `slot`.
pub fn header(number: u64, slot: u64) -> Vec<u8> {
    let mut content = vec![2];
    content.extend_from_slice(&0u32.to_le_bytes());
    content.extend_from_slice(&slot.to_le_bytes());
    let mut out = vec![0; 32];
    out.extend(compact(number));
    out.extend([0; 64]);
    out.extend(compact(1));
    out.push(6);
    out.extend_from_slice(b"BABE");
    out.extend(compact(content.len() as u64));
    out.extend(content);
    out
}

/// A relay database as smoldot-light's serialiser writes one, finalised at block `number` in `slot`.
pub fn relay_db(genesis: &str, number: u64, slot: u64) -> String {
    json!({
        "genesisHash": genesis.trim_start_matches("0x"),
        "chain": {"version": "1", "finalized_block_header": hex(&header(number, slot))},
        "nodes": {}
    })
    .to_string()
}

/// A relay database of Kusama, one block past the checkpoint, in the slot at `time`.
pub fn relay_db_at(time: i64) -> String {
    let anchor = anchor();
    relay_db(&anchor.genesis_hash, anchor.number + 1, slot_at(time).0)
}

/// A Kreivo database: peers, a runtime hint and chain information, which is never kept.
pub fn kreivo_db(genesis: &str) -> String {
    json!({
        "genesisHash": genesis.trim_start_matches("0x"),
        "chain": {"version": "1", "finalized_block_header": "00"},
        "nodes": {"12D3KooWPeer": ["/dns/peer.example/tcp/30333"]},
        "codeMerkleValue": "ab",
        "runtimeCode": "Y2Q",
        "codeClosestAncestor": "0a"
    })
    .to_string()
}

/// Saves a state of both chains in `dir`, sealed by `Host("key")`, with `relay` as the relay database.
pub fn save_in(dir: &Dir, relay: &str) {
    rutent_reader_kreivo::state::save(
        &dir.0,
        relay,
        &kreivo_db(&kreivo_genesis()),
        &anchor().genesis_hash,
        &kreivo_genesis(),
        &Host("key"),
    )
    .unwrap();
}

/// Writes `content` as the state, with `sealer`'s seal of it, whatever it holds.
pub fn put_sealed(dir: &Dir, content: &str, sealer: &Host) {
    fs::write(dir.0.join("state.json"), content).unwrap();
    fs::write(
        dir.0.join("state.seal"),
        sealer.seal(&sha256_hex(content.as_bytes())).unwrap(),
    )
    .unwrap();
}

/// The compiled checkpoint as a saved state records it: the relay chain's genesis, the block's number and hash, and
/// the time `specs/PINS` gives it. The hash is worked out here from the spec's own header.
pub fn checkpoint_record() -> Value {
    let anchor = anchor();
    let spec: Value = serde_json::from_str(KUSAMA_SPEC).unwrap();
    let text = spec["lightSyncState"]["finalizedBlockHeader"]
        .as_str()
        .unwrap();
    let bytes = block_header::unhex(text.trim_start_matches("0x")).unwrap();
    let hash = blake2_rfc::blake2b::blake2b(32, &[], &bytes);
    json!({
        "genesis": anchor.genesis_hash,
        "number": anchor.number,
        "hash": format!("0x{}", hex(hash.as_bytes())),
        "generated": anchor.at,
    })
}

/// The number the header of the relay database `relay` gives, or one past the checkpoint if it can't be read.
fn number_of(relay: &Value) -> u64 {
    relay["chain"]["finalized_block_header"]
        .as_str()
        .and_then(block_header::unhex)
        .and_then(|bytes| block_header::read(&bytes))
        .map_or_else(|| anchor().number + 1, |h| h.number)
}

/// A state file's content, as the reader writes one for the compiled checkpoint.
pub fn envelope(relay: &Value, kreivo: &Value) -> String {
    json!({
        "v": 2,
        "checkpoint": checkpoint_record(),
        "root_number": number_of(relay),
        "relay": relay,
        "kreivo": kreivo,
    })
    .to_string()
}
