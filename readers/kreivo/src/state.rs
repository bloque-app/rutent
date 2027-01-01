//! The light client's saved state (`T-031-02` part 4): written about hourly and on a clean shutdown, read on start so
//! the reader finds peers and its runtime without starting from the pinned spec's few boot nodes.
//!
//! **What finality it saves, and when it is used.** The compiled chain spec is where trust starts. The reader also
//! saves the relay chain's finalised chain information, as its own light client verified it, and may restart from
//! that: smoldot-light takes a saved database as a root it does not check, so the checks are made here. A saved relay
//! root is used only if all of these hold ([`load`]):
//!
//! - the host's seal of the file holds, and both chains' genesis hashes are the pinned ones;
//! - the checkpoint the state records (genesis, block number and hash, generated time) is the one compiled into the
//!   reader that starts;
//! - its block is at least the compiled checkpoint's, and its BABE slot is under seven days old and not in the future
//!   ([`MAX_CHECKPOINT_AGE_SECONDS`]; the age is read from the block's own bytes, never from the file);
//! - its number is the one the state records, and no higher than the slots since the checkpoint can have made (a
//!   chain holds at most one block in a slot);
//! - the compiled checkpoint is itself under 28 days old ([`MAX_ANCHOR_AGE_SECONDS`]).
//!
//! So a saved root lives at most until the next release's checkpoint, and at most 28 days: a binary with another
//! checkpoint does not use it. That holds for a falsely sealed root too, as far as its reader recorded the checkpoint
//! it ran with: the record is the sealing reader's own word, and no check here can prove a false chain's numbers.
//!
//! Otherwise the light client starts from the compiled checkpoint, which must itself be under seven days old.
//! Kreivo's own part keeps only the peer list and the runtime hint, never chain information: it follows the relay
//! chain.
//!
//! The state is sealed: the host seals its SHA-256 digest with a key it resolves from the key store, which the reader
//! never holds, and checks the seal on resume ([`Sealer`]). A seal proves the file is the one a reader of this name
//! had sealed, not that that reader was honest. A state whose seal fails, whose genesis isn't the pinned one, or that
//! was saved under another checkpoint is discarded whole.
//!
//! The state sits in a directory of the reader's own, which only the reader may write (`Role::STATE_DIRECTORY` in
//! the host's jail).

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::blocklog::Mark;
use crate::header::{self, Header};
use crate::pins::{
    self, Anchor, MAX_ANCHOR_AGE_SECONDS, MAX_CHECKPOINT_AGE_SECONDS, PinError, RELAY_SLOT_SECONDS,
    sha256_hex,
};

/// The state's file name in its directory.
pub const STATE_FILE: &str = "state.json";
/// The seal's file name, beside it.
pub const SEAL_FILE: &str = "state.seal";

/// The version of the state file's format.
const VERSION: u64 = 2;

/// The spec file whose pin names Kreivo's genesis.
const KREIVO_FILE: &str = "kreivo-light.json";

/// What a saved state is held to at a start.
#[derive(Debug, Clone)]
pub struct Rules {
    /// Kreivo's pinned genesis hash.
    pub kreivo_genesis: String,
    /// The compiled relay checkpoint.
    pub anchor: Anchor,
    /// The clock in seconds since the epoch, `None` if it couldn't be read.
    pub now: Option<i64>,
}

impl Rules {
    /// The rules of the compiled pins, at the clock `now`.
    pub fn pinned(now: Option<i64>) -> Result<Self, PinError> {
        let all = pins::parse(pins::PINS)?;
        Ok(Self {
            kreivo_genesis: pins::pin_of(&all, KREIVO_FILE)?.genesis_hash.clone(),
            anchor: pins::relay_anchor()?,
            now,
        })
    }
}

/// A sealed state as it is taken at a start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resumed {
    /// Kreivo's database: peers and runtime hint only.
    pub kreivo: String,
    /// The relay chain's database, if it passes the load rule, or why it does not.
    pub relay: Result<String, Discard>,
}

/// What of a saved Kreivo database the reader keeps, under the names smoldot-light's own serialiser gives them (`SerdeDatabase`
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
    /// It descends from another compiled checkpoint than this reader's, or records none.
    OtherCheckpoint,
    /// The saved relay block's number is not the recorded one, or the slots since the checkpoint can't have made it.
    FalseNumber,
    /// The saved relay block is older than the compiled checkpoint.
    BehindCheckpoint,
    /// The clock is before the saved relay block, or before the compiled checkpoint.
    AheadOfClock,
    /// The compiled checkpoint is too old for a saved root to be used.
    AnchorTooOld,
    /// The saved relay block is seven days old or more.
    Stale,
    /// The clock could not be read, so no age can be told.
    ClockUnreadable,
}

impl Discard {
    /// The reason as a label, for the log.
    pub fn label(&self) -> &'static str {
        match self {
            Discard::Missing => "no_saved_state",
            Discard::SealDoesNotCheck => "seal_does_not_check",
            Discard::Undecodable => "state_undecodable",
            Discard::OtherGenesis => "state_of_another_genesis",
            Discard::OtherCheckpoint => "state_of_another_checkpoint",
            Discard::FalseNumber => "saved_root_number_false",
            Discard::BehindCheckpoint => "saved_root_behind_the_checkpoint",
            Discard::AheadOfClock => "saved_root_ahead_of_the_clock",
            Discard::AnchorTooOld => "anchor_too_old",
            Discard::Stale => "saved_root_stale",
            Discard::ClockUnreadable => "clock_unreadable",
        }
    }
}

/// The database `text` as a JSON object of the genesis `genesis_hash` (`0x` and 64 lower-case hex characters).
fn of_genesis(text: &str, genesis_hash: &str) -> Result<Map<String, Value>, Discard> {
    let Value::Object(all) = serde_json::from_str(text).map_err(|_| Discard::Undecodable)? else {
        return Err(Discard::Undecodable);
    };
    let genesis = all
        .get("genesisHash")
        .and_then(Value::as_str)
        .ok_or(Discard::Undecodable)?;
    if format!("0x{}", genesis.trim_start_matches("0x")) != genesis_hash {
        return Err(Discard::OtherGenesis);
    }
    Ok(all)
}

/// Kreivo's database `content` with only what the reader keeps: chain information, finalised or not, is dropped
/// whatever it claims.
pub fn without_finality(content: &str, genesis_hash: &str) -> Result<String, Discard> {
    let kept: Map<String, Value> = of_genesis(content, genesis_hash)?
        .into_iter()
        .filter(|(key, _)| KEPT.contains(&key.as_str()))
        .collect();
    serde_json::to_string(&Value::Object(kept)).map_err(|_| Discard::Undecodable)
}

/// The finalised header of a relay database.
fn finalised_header(relay: &Map<String, Value>) -> Option<Header> {
    relay
        .get("chain")?
        .get("finalized_block_header")?
        .as_str()
        .and_then(header::unhex)
        .and_then(|bytes| header::read(&bytes))
}

/// A compiled checkpoint as a saved state records it.
fn record(anchor: &Anchor) -> Value {
    json!({
        "genesis": anchor.genesis_hash,
        "number": anchor.number,
        "hash": anchor.hash,
        "generated": anchor.at,
    })
}

/// The load rule's checks of a relay root whose seal, genesis and checkpoint already hold, `recorded` being the block
/// number the state records for it.
fn check_root(
    relay: &Map<String, Value>,
    recorded: Option<u64>,
    rules: &Rules,
) -> Result<(), Discard> {
    let block = finalised_header(relay).ok_or(Discard::Undecodable)?;
    let now = rules.now.ok_or(Discard::ClockUnreadable)?;
    let made = i64::try_from(block.slot)
        .ok()
        .and_then(|slot| slot.checked_mul(RELAY_SLOT_SECONDS))
        .ok_or(Discard::Undecodable)?;
    if block.number < rules.anchor.number {
        Err(Discard::BehindCheckpoint)
    } else if now < made || now < rules.anchor.at {
        Err(Discard::AheadOfClock)
    } else if now - rules.anchor.at > MAX_ANCHOR_AGE_SECONDS {
        Err(Discard::AnchorTooOld)
    } else if now - made > MAX_CHECKPOINT_AGE_SECONDS {
        Err(Discard::Stale)
    } else if recorded != Some(block.number)
        || block.number - rules.anchor.number > block.slot.saturating_sub(rules.anchor.slot)
    {
        Err(Discard::FalseNumber)
    } else {
        Ok(())
    }
}

/// Writes `text` as a new file only its owner may read or write (0600), replacing whatever stood at `path`.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Makes the renames in `dir` last through a power loss.
fn sync_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Writes the relay database `relay` whole, what [`without_finality`] keeps of Kreivo's `kreivo`, the compiled
/// checkpoint they descend from, and their seal, into `dir`, each through a file of its own that is written in full and
/// synced before either is renamed into place; the directory is synced after. A crash between
/// the two renames leaves a state beside a seal that isn't its own, which is discarded on resume: one start begins
/// from the compiled checkpoint, nothing is trusted wrongly.
pub fn save(
    dir: &Path,
    relay: &str,
    kreivo: &str,
    relay_genesis: &str,
    kreivo_genesis: &str,
    sealer: &impl Sealer,
) -> Result<(), SaveError> {
    save_marked(
        dir,
        relay,
        kreivo,
        relay_genesis,
        kreivo_genesis,
        None,
        sealer,
    )
}

/// [`save`], recording the top of the log of blocks (`blocklog.rs`) under `log_top`, and how far a gap's headers file
/// has got under `gap`, which a reader that doesn't know
/// them ignores: the format's version is the same.
pub fn save_marked(
    dir: &Path,
    relay: &str,
    kreivo: &str,
    relay_genesis: &str,
    kreivo_genesis: &str,
    mark: Option<&Mark>,
    sealer: &impl Sealer,
) -> Result<(), SaveError> {
    let relay = of_genesis(relay, relay_genesis).map_err(SaveError::NotSavable)?;
    let number = finalised_header(&relay)
        .ok_or(SaveError::NotSavable(Discard::Undecodable))?
        .number;
    let anchor =
        pins::relay_anchor().map_err(|_| SaveError::NotSavable(Discard::OtherCheckpoint))?;
    let kreivo = without_finality(kreivo, kreivo_genesis).map_err(SaveError::NotSavable)?;
    let kreivo: Value =
        serde_json::from_str(&kreivo).map_err(|_| SaveError::NotSavable(Discard::Undecodable))?;
    let mut content = json!({
        "v": VERSION,
        "checkpoint": record(&anchor),
        "root_number": number,
        "relay": relay,
        "kreivo": kreivo,
    });
    if let Some(mark) = mark {
        content["log_top"] = json!(mark);
        if let Some(gap) = &mark.gap {
            content["gap"] = json!(gap);
        }
    }
    let content = content.to_string();
    let seal = sealer
        .seal(&sha256_hex(content.as_bytes()))
        .map_err(SaveError::NotSealed)?;
    let write = |name: &str, text: &str| write_private(&dir.join(format!("{name}.tmp")), text);
    write(STATE_FILE, &content).map_err(SaveError::Io)?;
    write(SEAL_FILE, &seal).map_err(SaveError::Io)?;
    for name in [SEAL_FILE, STATE_FILE] {
        fs::rename(dir.join(format!("{name}.tmp")), dir.join(name)).map_err(SaveError::Io)?;
    }
    sync_directory(dir).map_err(SaveError::Io)?;
    Ok(())
}

/// Why a state wasn't saved.
#[derive(Debug)]
pub enum SaveError {
    /// What the light client gave isn't a database of the pinned genesis, or the relay chain's has no readable block.
    NotSavable(Discard),
    /// The host wouldn't seal it, and gave this reason.
    NotSealed(String),
    /// The directory wouldn't take it.
    Io(io::Error),
}

/// The top of the log of blocks the state in `dir` records, if its seal holds. Only the seal is checked: the log's top
/// is the log's, whatever checkpoint the state is of.
pub fn log_mark(dir: &Path, sealer: &impl Sealer) -> Option<Mark> {
    let content = fs::read_to_string(dir.join(STATE_FILE)).ok()?;
    let seal = fs::read_to_string(dir.join(SEAL_FILE)).ok()?;
    if !sealer.check(&sha256_hex(content.as_bytes()), seal.trim()) {
        return None;
    }
    let mut all: Value = serde_json::from_str(&content).ok()?;
    let mut mark: Mark = serde_json::from_value(all.get_mut("log_top")?.take()).ok()?;
    mark.gap = all
        .get_mut("gap")
        .and_then(|gap| serde_json::from_value(gap.take()).ok());
    Some(mark)
}

/// The saved state in `dir`, if its seal holds, it descends from the compiled checkpoint and both its genesis hashes
/// are the pinned ones, with the relay root only if it passes the load rule; or why it is not taken at all.
pub fn load(dir: &Path, rules: &Rules, sealer: &impl Sealer) -> Result<Resumed, Discard> {
    let content = fs::read_to_string(dir.join(STATE_FILE)).map_err(|_| Discard::Missing)?;
    let seal = fs::read_to_string(dir.join(SEAL_FILE)).map_err(|_| Discard::Missing)?;
    if !sealer.check(&sha256_hex(content.as_bytes()), seal.trim()) {
        return Err(Discard::SealDoesNotCheck);
    }
    let all: Value = serde_json::from_str(&content).map_err(|_| Discard::Undecodable)?;
    if all.get("v").and_then(Value::as_u64) != Some(VERSION) {
        return Err(Discard::Undecodable);
    }
    if all.get("checkpoint") != Some(&record(&rules.anchor)) {
        return Err(Discard::OtherCheckpoint);
    }
    let part = |name: &str| {
        all.get(name)
            .map(Value::to_string)
            .ok_or(Discard::Undecodable)
    };
    let kreivo = without_finality(&part("kreivo")?, &rules.kreivo_genesis)?;
    let relay_text = part("relay")?;
    let relay = of_genesis(&relay_text, &rules.anchor.genesis_hash)?;
    Ok(Resumed {
        kreivo,
        relay: check_root(
            &relay,
            all.get("root_number").and_then(Value::as_u64),
            rules,
        )
        .map(|()| relay_text),
    })
}
