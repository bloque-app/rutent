//! The reader's start-up checks (`T-031-02` part 1, `DEC-28`): before it answers anything, it checks that the network its
//! light client reached is Kreivo, by its genesis hash, and that the metadata it decodes movements with is the one it
//! was written against. On any failure it declares itself refusing; it never answers on a network it could not
//! check.
//!
//! The metadata is read at the chain's **finalised** block, never the best one, so a block that is later dropped can't
//! pass or fail the check. The same [`check`] is to be run again whenever the runtime changes: that job is a later row's, and until it lands
//! the check runs at start-up only (see `RUNBOOK.md`).
//!
//! The light client is reached through [`Node`], the one seam to it, so the checks run over a fake in tests and over
//! `smoldot-light`'s JSON-RPC in the binary.

use crate::pins::{MetadataPin, Pin, sha256_hex};

/// What the reader asks of its light client at start-up.
pub trait Node {
    /// The genesis hash of the chain the client is on, `0x` and 64 lower-case hex characters, or why it could not say.
    fn genesis_hash(&mut self) -> Result<String, String>;
    /// The runtime metadata at the chain's finalised block, as its raw bytes, or why it could not say.
    fn metadata(&mut self) -> Result<Vec<u8>, String>;
    /// The hash of the chain's latest **finalised** block, `0x` and 64 lower-case hex characters, or why it could not
    /// say. Only the reading of movements (`read.rs`) asks it; a node that can't read blocks says so.
    fn finalized_head(&mut self) -> Result<String, String> {
        Err("this node does not read blocks".to_owned())
    }
    /// Bounds every call the node makes from now to `until` (`None` lifts the bound): a call that would run past it
    /// fails instead. The reading of blocks is bounded this way, so a question is answered inside the host's hang limit.
    fn bound(&mut self, _until: Option<std::time::Instant>) {}
    /// The runtime's `spec_version` at the block with the given hash, or why it could not say.
    fn spec_version(&mut self, _hash: &str) -> Result<u32, String> {
        Err("this node does not read blocks".to_owned())
    }
    /// The `spec_version` of the runtime that ran the block with the given hash, as its `System.LastRuntimeUpgrade`
    /// says.
    fn last_runtime_upgrade(&mut self, hash: &str) -> Result<u32, String> {
        self.spec_version(hash)
    }
    /// The block with the given hash: its number, its parent's hash, its extrinsics as the body carries them and the
    /// raw values of `System.Events` and `Timestamp.Now` at it. A block the client cannot give is an error, never an
    /// empty block.
    fn block(&mut self, _hash: &str) -> Result<Block, String> {
        Err("this node does not read blocks".to_owned())
    }
    /// Kreivo's database as smoldot serialises it, to be reduced to its peers and runtime hint and saved
    /// ([`crate::state`]), or why it could not say.
    fn database(&mut self) -> Result<String, String>;
    /// Whether the relay chain was started from the saved root the node was given. Asked only when it was given one.
    /// A node that doesn't say it was leaves the compiled checkpoint's age to decide, so the default is that it wasn't.
    fn took_saved_root(&self) -> bool {
        false
    }
    /// The relay chain's database, with its finalised chain information, which is saved whole, or why it could not
    /// say.
    fn relay_database(&mut self) -> Result<String, String> {
        Err("this node has no relay database".to_owned())
    }
}

/// A block as the light client gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Its number.
    pub number: u64,
    /// Its parent's hash.
    pub parent: String,
    /// The body's extrinsics, each its own bytes.
    pub extrinsics: Vec<Vec<u8>>,
    /// The raw value of `System.Events` at this block.
    pub events: Vec<u8>,
    /// The raw value of `Timestamp.Now` at this block.
    pub now: Vec<u8>,
}

/// What the reader was written against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    /// The pinned genesis hash (`specs/PINS`).
    pub genesis_hash: String,
    /// The SHA-256, lower-case hex, of the metadata the movement decoding relies on.
    pub metadata_sha256: String,
    /// What the pin says of that metadata, for the refusal's message: its length and the runtime's versions when it
    /// was taken. `None` where the expectation was built from a bare hash.
    pub pinned: Option<MetadataPin>,
}

impl Expected {
    /// The expectation for the chain `pin` names, with the pinned metadata (`specs/METADATA`).
    pub fn pinned(pin: &Pin, metadata: &MetadataPin) -> Self {
        Self {
            pinned: Some(metadata.clone()),
            ..Self::of(pin, &metadata.sha256)
        }
    }

    /// The expectation for the chain `pin` names, with the metadata's pinned SHA-256.
    pub fn of(pin: &Pin, metadata_sha256: &str) -> Self {
        Self {
            genesis_hash: pin.genesis_hash.clone(),
            metadata_sha256: metadata_sha256.to_owned(),
            pinned: None,
        }
    }
}

/// Why the reader refuses to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The client's chain has another genesis than the pinned one.
    WrongGenesis {
        /// What the client reported.
        found: String,
    },
    /// The client's metadata is not the one the decoding relies on.
    WrongMetadata {
        /// The SHA-256 of what the client reported.
        found: String,
        /// Its length in bytes.
        length: usize,
        /// What was pinned, for the operator who has to decide whether the runtime was upgraded.
        pinned: Option<MetadataPin>,
    },
    /// The client could not answer a check: the reader answers nothing until it can.
    Unchecked(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::WrongGenesis { found } => {
                write!(f, "the network's genesis is {found}, not Kreivo's")
            }
            Refusal::WrongMetadata {
                found,
                length,
                pinned,
            } => {
                write!(
                    f,
                    "the network's metadata ({found}, {length} bytes) is not the one relied on"
                )?;
                if let Some(p) = pinned {
                    write!(
                        f,
                        ": pinned {} ({} bytes, spec_version {}, transaction_version {}); see readers/kreivo/RUNBOOK.md",
                        p.sha256, p.length, p.spec_version, p.transaction_version
                    )?;
                }
                Ok(())
            }
            Refusal::Unchecked(why) => write!(f, "a start-up check could not be made: {why}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Runs the checks, genesis first: the metadata of a chain that is not Kreivo's is never read.
pub fn check(node: &mut impl Node, expected: &Expected) -> Result<(), Refusal> {
    check_metadata(node, expected).map(|_| ())
}

/// [`check`], giving the metadata's bytes that passed: the decoding of events is built from those, never from others.
pub fn check_metadata(node: &mut impl Node, expected: &Expected) -> Result<Vec<u8>, Refusal> {
    let genesis = node.genesis_hash().map_err(Refusal::Unchecked)?;
    if genesis != expected.genesis_hash {
        return Err(Refusal::WrongGenesis { found: genesis });
    }
    let metadata = node.metadata().map_err(Refusal::Unchecked)?;
    let found = sha256_hex(&metadata);
    if found != expected.metadata_sha256 {
        return Err(Refusal::WrongMetadata {
            found,
            length: metadata.len(),
            pinned: expected.pinned.clone(),
        });
    }
    Ok(metadata)
}
