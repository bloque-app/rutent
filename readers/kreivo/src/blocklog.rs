//! The log of the finalised blocks the reader read (`DEC-28`): what it read stays answerable after it leaves the
//! window, and after a restart. It keeps, of each block, its number, hash and parent, its signed extrinsics (hash and
//! outcome) and its transfers; an inherent adds nothing. Blocks are appended as they are read, so the numbers held
//! form runs with gaps between them; a block not held is unread, and nothing is said about it.
//!
//! The log is a sequence of files in the reader's state directory, `blocks-<sequence>.log`, each of at most
//! [`SEGMENT`] records. A file is a header ([`MAGIC`], then the digest of the chain of records before it) and records:
//! a length, a body, and `blake2b-256` of the digest before it followed by the body. The index, by number, by block
//! hash and by transaction hash, is in memory, built from the files at a start.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use blake2_rfc::blake2b::blake2b;
use parity_scale_codec::{Decode, Encode};
use rutent_contracts::router_api::{Amount, Id};

use crate::header;
use crate::movement::{Kind, Transfer};

/// The most records in one file.
pub const SEGMENT: u64 = 10_000;

/// A file's first bytes: the format and its version.
const MAGIC: &[u8; 5] = b"RKBL\x01";

/// The bytes of a file's header.
const HEADER: u64 = MAGIC.len() as u64 + 32;

/// The most bytes of one record's body: far more than a block's transfers take.
const MAX_BODY: usize = 16 << 20;

/// A 32-byte hash.
type Hash = [u8; 32];

/// A block as the log keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    /// Its number.
    pub number: u64,
    /// Its hash, `0x` and 64 lower-case hex characters.
    pub hash: String,
    /// Its parent's hash.
    pub parent: String,
    /// The runtime's `spec_version` at it.
    pub spec_version: u32,
    /// Its signed extrinsics.
    pub signed: Vec<Signed>,
    /// Its transfers, in the network's order.
    pub transfers: Vec<Transfer>,
}

/// A signed extrinsic of a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// Its index among the block's extrinsics.
    pub index: u32,
    /// Its hash.
    pub hash: String,
    /// The error it failed with, as the runtime encodes it; `None` if it succeeded.
    pub error: Option<Vec<u8>>,
}

/// Why a block was not taken into the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// A logged block and this one are not on one chain.
    NotOnChain,
    /// The block is held, and reads differently now.
    Conflict,
    /// The disk or the block's own bytes would not do.
    Io(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::NotOnChain => f.write_str("a logged block is not on the chain"),
            Fault::Conflict => f.write_str("a logged block reads differently"),
            Fault::Io(why) => write!(f, "{why}"),
        }
    }
}

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        Fault::Io(e.to_string())
    }
}

#[derive(Encode, Decode)]
struct StoredTransfer {
    kind: u8,
    id: String,
    transaction: Hash,
    position: u32,
    asset: String,
    amount: String,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Encode, Decode)]
struct Stored {
    number: u64,
    hash: Hash,
    parent: Hash,
    signed: Vec<(Hash, bool)>,
    transfers: Vec<StoredTransfer>,
}

fn unhex(text: &str) -> Option<Hash> {
    header::unhex(text.strip_prefix("0x")?)?.try_into().ok()
}

fn hex(hash: &Hash) -> String {
    let mut text = String::with_capacity(66);
    text.push_str("0x");
    for byte in hash {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

impl Stored {
    fn of(block: &Logged) -> Option<Self> {
        let transfers = block
            .transfers
            .iter()
            .map(|t| {
                Some(StoredTransfer {
                    kind: match t.kind {
                        Kind::Transferred => 0,
                        Kind::Issued => 1,
                        Kind::Burned => 2,
                    },
                    id: t.id.as_str().to_owned(),
                    transaction: unhex(&t.transaction)?,
                    position: t.position,
                    asset: t.asset.as_str().to_owned(),
                    amount: t.amount.as_str().to_owned(),
                    from: t.from.as_ref().map(|a| a.as_str().to_owned()),
                    to: t.to.as_ref().map(|a| a.as_str().to_owned()),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Stored {
            number: block.number,
            hash: unhex(&block.hash)?,
            parent: unhex(&block.parent)?,
            signed: block
                .signed
                .iter()
                .map(|s| Some((unhex(&s.hash)?, s.error.is_some())))
                .collect::<Option<Vec<_>>>()?,
            transfers,
        })
    }

    fn block(self) -> Option<Logged> {
        let address = |a: Option<String>| match a {
            None => Some(None),
            Some(a) => Id::new(a).map(Some),
        };
        let transfers = self
            .transfers
            .into_iter()
            .map(|t| {
                Some(Transfer {
                    kind: match t.kind {
                        0 => Kind::Transferred,
                        1 => Kind::Issued,
                        2 => Kind::Burned,
                        _ => return None,
                    },
                    id: Id::new(t.id)?,
                    transaction: hex(&t.transaction),
                    position: t.position,
                    asset: Id::new(t.asset)?,
                    amount: Amount::new(t.amount)?,
                    from: address(t.from)?,
                    to: address(t.to)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Logged {
            number: self.number,
            hash: hex(&self.hash),
            parent: hex(&self.parent),
            spec_version: 0,
            signed: self
                .signed
                .iter()
                .map(|(hash, failed)| Signed {
                    index: 0,
                    hash: hex(hash),
                    error: failed.then(Vec::new),
                })
                .collect(),
            transfers,
        })
    }
}

fn digest(before: &Hash, body: &[u8]) -> Hash {
    let mut all = Vec::with_capacity(32 + body.len());
    all.extend_from_slice(before);
    all.extend_from_slice(body);
    let mut out = [0; 32];
    out.copy_from_slice(blake2b(32, &[], &all).as_bytes());
    out
}

/// The record at the start of `bytes`, which follows the digest `before`: its body, its digest and its length in all;
/// `None` if it is not whole and as it was written.
fn record<'a>(bytes: &'a [u8], before: &Hash) -> Option<(&'a [u8], Hash, usize)> {
    let length = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if length > MAX_BODY {
        return None;
    }
    let body = bytes.get(4..4 + length)?;
    let stated: Hash = bytes.get(4 + length..36 + length)?.try_into().ok()?;
    (digest(before, body) == stated).then_some((body, stated, 36 + length))
}

fn file_name(sequence: u32) -> String {
    format!("blocks-{sequence:08}.log")
}

/// The sequence numbers of the log's files in `dir`, oldest first.
fn sequences(dir: &Path) -> io::Result<Vec<u32>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if let Some(n) = name
            .to_str()
            .and_then(|n| n.strip_prefix("blocks-")?.strip_suffix(".log"))
            .and_then(|n| n.parse::<u32>().ok())
        {
            all.push(n);
        }
    }
    all.sort_unstable();
    Ok(all)
}

/// Where a block's record is.
#[derive(Clone, Copy)]
struct At {
    hash: Hash,
    file: u32,
    offset: u32,
}

/// The file being appended to.
struct Current {
    sequence: u32,
    file: File,
    length: u64,
    records: u64,
}

/// The log in one directory.
pub struct Log {
    dir: PathBuf,
    segment: u64,
    by_number: BTreeMap<u64, At>,
    by_hash: HashMap<Hash, u64>,
    /// Each transaction held, signed or carrying a transfer, with the block that holds it.
    by_transaction: BTreeSet<(Hash, u64)>,
    current: Option<Current>,
    /// The digest of the last record appended.
    tip: Hash,
    /// Whether records were appended that are not yet synced.
    unsynced: bool,
}

impl Log {
    /// Opens the log in `dir`, empty if it has none, reading every record to build the index.
    pub fn open(dir: &Path) -> Result<Self, Fault> {
        Self::open_with(dir, SEGMENT, u64::MAX)
    }

    /// [`open`](Self::open) with its own number of records in a file, and of blocks retained below the highest.
    pub fn open_with(dir: &Path, segment: u64, _retain: u64) -> Result<Self, Fault> {
        let mut log = Log {
            dir: dir.to_owned(),
            segment: segment.max(1),
            by_number: BTreeMap::new(),
            by_hash: HashMap::new(),
            by_transaction: BTreeSet::new(),
            current: None,
            tip: [0; 32],
            unsynced: false,
        };
        for sequence in sequences(dir)? {
            let bytes = fs::read(dir.join(file_name(sequence)))?;
            let (head, mut rest) = bytes
                .split_at_checked(HEADER as usize)
                .ok_or(Fault::Conflict)?;
            if head[..MAGIC.len()] != MAGIC[..] {
                return Err(Fault::Conflict);
            }
            log.tip.copy_from_slice(&head[MAGIC.len()..]);
            let (mut offset, mut records) = (HEADER, 0);
            while let Some((body, stated, length)) = record(rest, &log.tip) {
                let stored = Stored::decode(&mut &body[..]).map_err(|_| Fault::Conflict)?;
                log.index(&stored, sequence, offset as u32);
                log.tip = stated;
                offset += length as u64;
                records += 1;
                rest = &rest[length..];
            }
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(dir.join(file_name(sequence)))?;
            file.seek(SeekFrom::End(0))?;
            log.current = Some(Current {
                sequence,
                file,
                length: bytes.len() as u64,
                records,
            });
        }
        Ok(log)
    }

    fn index(&mut self, stored: &Stored, file: u32, offset: u32) {
        self.by_number.insert(
            stored.number,
            At {
                hash: stored.hash,
                file,
                offset,
            },
        );
        self.by_hash.insert(stored.hash, stored.number);
        for (hash, _) in &stored.signed {
            self.by_transaction.insert((*hash, stored.number));
        }
        for transfer in &stored.transfers {
            self.by_transaction
                .insert((transfer.transaction, stored.number));
        }
    }

    /// Whether the log holds the block of this hash.
    pub fn holds(&self, hash: &str) -> bool {
        unhex(hash).is_some_and(|h| self.by_hash.contains_key(&h))
    }

    /// The highest block held.
    pub fn highest(&self) -> Option<u64> {
        self.by_number.keys().next_back().copied()
    }

    /// Whether nothing is held.
    pub fn is_empty(&self) -> bool {
        self.by_number.is_empty()
    }

    /// The runs of block numbers held, lowest first.
    pub fn runs(&self) -> Vec<(u64, u64)> {
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for &n in self.by_number.keys() {
            match runs.last_mut() {
                Some((_, last)) if *last + 1 == n => *last = n,
                _ => runs.push((n, n)),
            }
        }
        runs
    }

    /// The block `number`, if held.
    pub fn block(&self, number: u64) -> Result<Option<Logged>, Fault> {
        let Some(at) = self.by_number.get(&number) else {
            return Ok(None);
        };
        let mut file = File::open(self.dir.join(file_name(at.file)))?;
        file.seek(SeekFrom::Start(u64::from(at.offset)))?;
        let mut length = [0; 4];
        file.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length > MAX_BODY {
            return Err(Fault::Conflict);
        }
        let mut body = vec![0; length];
        file.read_exact(&mut body)?;
        Stored::decode(&mut &body[..])
            .ok()
            .and_then(Stored::block)
            .map(Some)
            .ok_or(Fault::Conflict)
    }

    /// The block of this hash, if held.
    pub fn block_by_hash(&self, hash: &str) -> Result<Option<Logged>, Fault> {
        match unhex(hash).and_then(|h| self.by_hash.get(&h)) {
            Some(&number) => self.block(number),
            None => Ok(None),
        }
    }

    /// The transfers of the transaction `hash` in the blocks that hold it: `None` if no block held has it.
    pub fn transaction(&self, hash: &str) -> Result<Option<Vec<Transfer>>, Fault> {
        let Some(wanted) = unhex(hash) else {
            return Ok(None);
        };
        let mut found = None;
        for &(_, number) in self.by_transaction.range((wanted, 0)..=(wanted, u64::MAX)) {
            if let Some(block) = self.block(number)? {
                found.get_or_insert_with(Vec::new).extend(
                    block
                        .transfers
                        .into_iter()
                        .filter(|t| t.transaction == hash),
                );
            }
        }
        Ok(found)
    }

    /// Appends `block`, unless it is held already. A block that doesn't fit the ones held is not taken.
    pub fn append(&mut self, block: &Logged) -> Result<(), Fault> {
        let stored = Stored::of(block).ok_or_else(|| {
            Fault::Io(format!("block {} has a hash that isn't one", block.number))
        })?;
        if let Some(at) = self.by_number.get(&block.number) {
            if at.hash != stored.hash {
                return Err(Fault::NotOnChain);
            }
            return match self.block(block.number)? {
                Some(held) if held == *block => Ok(()),
                _ => Err(Fault::Conflict),
            };
        }
        // Its neighbours, where held, are its parent and its child.
        let below = block.number.checked_sub(1);
        if below
            .and_then(|n| self.by_number.get(&n))
            .is_some_and(|at| at.hash != stored.parent)
        {
            return Err(Fault::NotOnChain);
        }
        let above = match block.number.checked_add(1) {
            Some(n) => self.block(n)?,
            None => None,
        };
        if above.is_some_and(|above| above.parent != block.hash) {
            return Err(Fault::NotOnChain);
        }
        if self
            .current
            .as_ref()
            .is_none_or(|c| c.records >= self.segment)
        {
            self.roll()?;
        }
        let body = stored.encode();
        let next = digest(&self.tip, &body);
        let mut bytes = Vec::with_capacity(36 + body.len());
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&body);
        bytes.extend_from_slice(&next);
        let current = self
            .current
            .as_mut()
            .ok_or_else(|| Fault::Io("the log has no file to append to".to_owned()))?;
        if let Err(e) = current.file.write_all(&bytes) {
            // A part written record would hide every record after it.
            current.file.set_len(current.length)?;
            current.file.seek(SeekFrom::Start(current.length))?;
            return Err(e.into());
        }
        let (sequence, offset) = (current.sequence, current.length as u32);
        current.length += bytes.len() as u64;
        current.records += 1;
        self.tip = next;
        self.unsynced = true;
        self.index(&stored, sequence, offset);
        Ok(())
    }

    /// Syncs the file being appended to, and starts the next.
    fn roll(&mut self) -> Result<(), Fault> {
        self.sync()?;
        let sequence = self.current.as_ref().map_or(0, |c| c.sequence + 1);
        let path = self.dir.join(file_name(sequence));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let mut head = MAGIC.to_vec();
        head.extend_from_slice(&self.tip);
        file.write_all(&head)?;
        file.sync_all()?;
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        self.current = Some(Current {
            sequence,
            file,
            length: HEADER,
            records: 0,
        });
        Ok(())
    }

    /// Makes what was appended last through a power loss.
    pub fn sync(&mut self) -> Result<(), Fault> {
        if self.unsynced
            && let Some(current) = self.current.as_ref()
        {
            current.file.sync_data()?;
            self.unsynced = false;
        }
        Ok(())
    }
}
