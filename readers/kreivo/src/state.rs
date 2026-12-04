//! The light client's saved state (`T-031-02` part 4): written about hourly and on a clean shutdown, read on start so
//! the reader finds peers and its runtime without starting from the pinned spec's few boot nodes.
//!
//! **It saves no finality.** The pinned chain spec is the trust root, and a finalised block is trusted only when the
//! light client has verified it from the pinned checkpoint, as it verifies a warp sync's proofs. smoldot-light offers no
//! way to verify a saved finalised state from a checkpoint (it takes a saved database as the start of its chain), so the
//! reader never gives it one: what it keeps is the peer list and the runtime hint, which are always checked on use, and
//! never the chain information (the finalised header and the authorities). On resume the light client warp-syncs from
//! the pinned checkpoint, so every finalised block the reader answers on is one it verified (the engineer's ruling,
//! `agents/builder-e/RULING-T-031-02-saved-state.md`, 2026-12-04).
//!
//! The state is sealed: the host seals its SHA-256 digest with a key it resolves from the key store, which the reader
//! never holds, and checks the seal on resume ([`Sealer`]). That stops a forged peer list from steering the reader to
//! an attacker's peers. A state whose seal fails, or whose genesis isn't the pinned one, is discarded whole.
//!
//! The state sits in a directory of the reader's own, which only the reader may write ([`Role::STATE_DIRECTORY`] in
//! the host's jail).

use std::fs;
use std::io;
use std::path::Path;

use serde_json::{Map, Value};

use crate::pins::sha256_hex;

/// The state's file name in its directory.
pub const STATE_FILE: &str = "state.json";
/// The seal's file name, beside it.
pub const SEAL_FILE: &str = "state.seal";

/// What of a saved database the reader keeps, under the names smoldot-light's own serialiser gives them (`SerdeDatabase`
/// in the `bloque-app/smoldot` fork at the pinned commit; its `chain` is the one dropped): its genesis, to hold it to the pinned one, the peers, and the runtime
/// hint. Everything else, the chain information above all, is dropped.
const KEPT: [&str; 5] = [
    "genesisHash",
    "nodes",
    "codeMerkleValue",
    "runtimeCode",
    "codeClosestAncestor",
];

/// The host's sealing of a state's digest, as the reader asks for it.
pub trait Sealer {
    /// Seals `digest` (lower-case hex SHA-256), or says why not.
    fn seal(&self, digest: &str) -> Result<String, String>;
    /// Whether `seal` is the host's seal of `digest`.
    fn check(&self, digest: &str, seal: &str) -> bool;
}

/// Why a saved state is not trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discard {
    /// There is no state, or no seal beside it.
    Missing,
    /// The seal does not check.
    SealDoesNotCheck,
    /// It does not decode.
    Undecodable,
    /// Its genesis is not the pinned one.
    OtherGenesis,
}

impl Discard {
    /// The reason as a label, for the log.
    pub fn label(&self) -> &'static str {
        match self {
            Discard::Missing => "no_saved_state",
            Discard::SealDoesNotCheck => "seal_does_not_check",
            Discard::Undecodable => "state_undecodable",
            Discard::OtherGenesis => "state_of_another_genesis",
        }
    }
}

/// `content` with only what the reader keeps, if it is of the genesis `genesis_hash` (`0x` and 64 lower-case hex
/// characters): chain information, finalised or not, is dropped whatever it claims.
pub fn without_finality(content: &str, genesis_hash: &str) -> Result<String, Discard> {
    let Value::Object(all) = serde_json::from_str(content).map_err(|_| Discard::Undecodable)?
    else {
        return Err(Discard::Undecodable);
    };
    let genesis = all
        .get("genesisHash")
        .and_then(Value::as_str)
        .ok_or(Discard::Undecodable)?;
    if format!("0x{}", genesis.trim_start_matches("0x")) != genesis_hash {
        return Err(Discard::OtherGenesis);
    }
    let kept: Map<String, Value> = all
        .into_iter()
        .filter(|(key, _)| KEPT.contains(&key.as_str()))
        .collect();
    serde_json::to_string(&Value::Object(kept)).map_err(|_| Discard::Undecodable)
}

/// Writes what [`without_finality`] keeps of `content`, and its seal, into `dir`, each through a file of its own that
/// is written in full before either is renamed into place. A crash between the two renames leaves a state beside a
/// seal that isn't its own, which is discarded on resume: the peers are lost for one start, nothing is trusted wrongly.
pub fn save(
    dir: &Path,
    content: &str,
    genesis_hash: &str,
    sealer: &impl Sealer,
) -> Result<(), SaveError> {
    let kept = without_finality(content, genesis_hash).map_err(SaveError::NotSavable)?;
    let seal = sealer
        .seal(&sha256_hex(kept.as_bytes()))
        .map_err(SaveError::NotSealed)?;
    let write = |name: &str, text: &str| -> io::Result<()> {
        fs::write(dir.join(format!("{name}.tmp")), text)
    };
    write(STATE_FILE, &kept).map_err(SaveError::Io)?;
    write(SEAL_FILE, &seal).map_err(SaveError::Io)?;
    for name in [SEAL_FILE, STATE_FILE] {
        fs::rename(dir.join(format!("{name}.tmp")), dir.join(name)).map_err(SaveError::Io)?;
    }
    Ok(())
}

/// Why a state wasn't saved.
#[derive(Debug)]
pub enum SaveError {
    /// What the light client gave isn't a database of the pinned genesis.
    NotSavable(Discard),
    /// The host wouldn't seal it, and gave this reason.
    NotSealed(String),
    /// The directory wouldn't take it.
    Io(io::Error),
}

/// The saved state in `dir`, if it is trusted, with no chain information in it whatever the file held; or why it is
/// not.
pub fn load(dir: &Path, genesis_hash: &str, sealer: &impl Sealer) -> Result<String, Discard> {
    let content = fs::read_to_string(dir.join(STATE_FILE)).map_err(|_| Discard::Missing)?;
    let seal = fs::read_to_string(dir.join(SEAL_FILE)).map_err(|_| Discard::Missing)?;
    if !sealer.check(&sha256_hex(content.as_bytes()), seal.trim()) {
        return Err(Discard::SealDoesNotCheck);
    }
    // Whatever the file holds, the light client is given nothing it would take as finality.
    without_finality(&content, genesis_hash)
}
