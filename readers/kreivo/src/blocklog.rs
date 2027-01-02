//! The log of the finalised blocks the reader read (`DEC-28`): what it read stays answerable after it leaves the
//! window, and after a restart. It keeps, of each block, its number, hash, parent, runtime `spec_version` and time, its
//! extrinsics (index, hash, kind, class and outcome) and its transfers. An extrinsic is kept unless its class is
//! mandatory, it carries no `Assets` transfer and its version byte is a known one: so inherents add nothing. The same
//! bytes may be included twice; a hash is looked up in every block that holds it. Blocks are appended as they are
//! read, so the numbers held form runs with gaps between them; a block not held is unread, and nothing is said about
//! it.
//!
//! **Files.** `blocks-<sequence>.log` in the reader's state directory itself: the reader's jail lets it make no
//! directory. Each is a header (`MAGIC`, the format's number, then the digest its chain starts from) and at most
//! [`SEGMENT`] records. A record is a length, the length's complement, a body, and `blake2b-256` of the digest before it
//! followed by the body. The index, by number, by block hash and by transaction hash, is in memory, built at a start.
//!
//! **A file that fails its checks.** A last record cut short is a write that did not finish, and is truncated. Any
//! other failure is not: the file is set aside whole under another name, never cut or deleted, and its blocks are not
//! held. So is a file of another format.
//!
//! **What is answered from.** A block is *joined* once what its record holds is proven: read from the network by this
//! process, or covered by the host's seal. At a start the host's seal joins what was written up to the record it names, in
//! files each starting where the one before ends, but for the blocks it lists as not joined. Anything else is joined
//! only when it is read from the network again and reads the same; reading otherwise is a conflict. A block's hash
//! chain joins nothing.
//!
//! **What stops the reader.** A logged block that is not on the chain, or two records of one block that differ
//! ([`Fault::label`]): the reader says so, marks its directory ([`Log::stop`]) and answers nothing until a person has
//! moved the mark and the log aside.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use blake2_rfc::blake2b::Blake2b;
use parity_scale_codec::{Decode, Encode};
use rutent_contracts::router_api::{Amount, Id};
use serde::{Deserialize, Serialize};

use crate::header;
use crate::movement::{Kind, Transfer};

mod index;
use index::Index;

/// The most records in one file.
pub const SEGMENT: u64 = 10_000;

/// The blocks retained below the highest held: 30 days of blocks 2.09 seconds apart.
pub const RETAIN: u64 = 30 * 86_400 * 100 / 209 + 1;

/// A file's first bytes, before the number of its format.
const MAGIC: &[u8; 4] = b"RKBL";

/// The format this version writes and reads.
const FORMAT: u8 = 1;

/// The bytes of a file's header: [`MAGIC`], [`FORMAT`] and a digest.
const HEADER: usize = 37;

/// The bytes of a record beside its body: two lengths and a digest.
const AROUND: usize = 40;

/// The most bytes of one record's body: far more than a block's transfers take.
const MAX_BODY: usize = 16 << 20;

/// Why a file with a bad record is set aside.
const BAD_RECORD: &str = "has a record that fails its check";

/// How far below the highest block held a block is looked for by its hash alone.
const NEWEST: usize = 200;

/// The mark that stops the reader.
const STOPPED: &str = "blocks.stopped";

/// The file that keeps the block the log was told to begin at.
const FLOOR: &str = "blocks.floor";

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
    /// Its extrinsics that are kept.
    pub extrinsics: Vec<Extrinsic>,
    /// Its transfers, in the network's order.
    pub transfers: Vec<Transfer>,
    /// Its time, as `Timestamp.Now` holds it: milliseconds since 1970.
    pub time_ms: u64,
}

/// What an extrinsic's version byte says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtrinsicKind {
    /// Signed: its signature is part of its preamble.
    Signed,
    /// General: authorised by its transaction extensions.
    General,
    /// Any other: a bare extrinsic, or a byte this reader doesn't know.
    Other,
}

/// The dispatch class an extrinsic's outcome event states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A normal one.
    Normal,
    /// An operational one.
    Operational,
    /// A mandatory one: an inherent's.
    Mandatory,
    /// No outcome event said.
    Unseen,
}

/// An extrinsic of a block, as the log keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extrinsic {
    /// Its index among the block's extrinsics.
    pub index: u32,
    /// Its hash.
    pub hash: String,
    /// Its kind.
    pub kind: ExtrinsicKind,
    /// Its dispatch class.
    pub class: Class,
    /// The error it failed with, as the runtime encodes it; `None` if it succeeded.
    pub error: Option<Vec<u8>>,
}

/// What the log says of a hash and of what it holds, all as of one moment. The filler appends between two takings of
/// the log's lock, so pieces read apart could say a block is not held in a range that has since been filled.
#[derive(Debug)]
pub struct Snapshot {
    /// Where the extrinsic of the hash is in the joined blocks, two entries at most.
    pub included: Vec<(Logged, Extrinsic)>,
    /// The transfers of the transaction of that hash in the joined blocks that hold it; `None` if none does.
    pub transfers: Option<Vec<Transfer>>,
    /// The block the log begins at.
    pub floor: Option<u64>,
    /// The highest block held.
    pub highest: Option<u64>,
    /// Whether a block from the floor up is missing or not joined.
    pub has_gap: bool,
}

/// The log's top as the host's seal records it: the last record written, and what was not joined then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// The block's number.
    pub number: u64,
    /// Its hash.
    pub hash: String,
    /// Its record's digest.
    pub digest: String,
    /// The runs of blocks held and not joined, first and last number of each.
    #[serde(default)]
    pub unjoined: Vec<(u64, u64)>,
    /// How far the headers file of a gap had got.
    #[serde(skip)]
    pub gap: Option<GapMark>,
}

/// A headers file of a gap (`filler/gap.rs`) as the host's seal records it: what of it the seal covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GapMark {
    /// The block the file begins at.
    pub top: u64,
    /// How many entries it held.
    pub entries: u64,
    /// The digest of the last of them.
    pub digest: String,
}

/// Why a block was not taken into the log, or a log not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The logged block of this number and its neighbour are not on one chain.
    NotOnChain(u64),
    /// Two records of the block of this number differ, or its record no longer reads.
    Conflict(u64),
    /// The disk or the block's own bytes would not do.
    Io(String),
}

impl Fault {
    /// The label the reader is stopped with, if this fault stops it.
    pub fn label(&self) -> Option<&'static str> {
        match self {
            Fault::NotOnChain(_) => Some("log_not_on_chain"),
            Fault::Conflict(_) => Some("log_conflict"),
            Fault::Io(_) => None,
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::NotOnChain(n) => write!(f, "logged block {n} is not on the chain"),
            Fault::Conflict(n) => write!(f, "logged block {n} reads two ways"),
            Fault::Io(why) => f.write_str(why),
        }
    }
}

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        Fault::Io(e.to_string())
    }
}

#[derive(Encode, Decode)]
struct StoredExtrinsic {
    index: u32,
    hash: Hash,
    kind: u8,
    class: u8,
    error: Option<Vec<u8>>,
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
    spec_version: u32,
    extrinsics: Vec<StoredExtrinsic>,
    transfers: Vec<StoredTransfer>,
    time_ms: u64,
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

/// Whether the record `held` and the block `read` again, with its body, are the same. A record made from events alone
/// holds no extrinsic of the mandatory class: such a one of a version byte the reader doesn't know is found only in the
/// body, so its absence from the record is no difference.
fn same(held: &Logged, read: &Logged) -> bool {
    if held == read {
        return true;
    }
    let only_in_the_body = |e: &Extrinsic| {
        e.class == Class::Mandatory
            && e.kind == ExtrinsicKind::Other
            && !read.transfers.iter().any(|t| t.transaction == e.hash)
    };
    held.extrinsics.iter().all(|e| read.extrinsics.contains(e))
        && read
            .extrinsics
            .iter()
            .filter(|e| !held.extrinsics.contains(e))
            .all(only_in_the_body)
        && (
            &held.number,
            &held.hash,
            &held.parent,
            &held.spec_version,
            &held.transfers,
            held.time_ms,
        ) == (
            &read.number,
            &read.hash,
            &read.parent,
            &read.spec_version,
            &read.transfers,
            read.time_ms,
        )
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
        let extrinsics = block
            .extrinsics
            .iter()
            .map(|s| {
                Some(StoredExtrinsic {
                    index: s.index,
                    hash: unhex(&s.hash)?,
                    kind: match s.kind {
                        ExtrinsicKind::Signed => 0,
                        ExtrinsicKind::General => 1,
                        ExtrinsicKind::Other => 2,
                    },
                    class: match s.class {
                        Class::Normal => 0,
                        Class::Operational => 1,
                        Class::Mandatory => 2,
                        Class::Unseen => 3,
                    },
                    error: s.error.clone(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Stored {
            number: block.number,
            hash: unhex(&block.hash)?,
            parent: unhex(&block.parent)?,
            spec_version: block.spec_version,
            extrinsics,
            transfers,
            time_ms: block.time_ms,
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
            spec_version: self.spec_version,
            extrinsics: self
                .extrinsics
                .into_iter()
                .map(|s| {
                    Some(Extrinsic {
                        index: s.index,
                        hash: hex(&s.hash),
                        kind: match s.kind {
                            0 => ExtrinsicKind::Signed,
                            1 => ExtrinsicKind::General,
                            2 => ExtrinsicKind::Other,
                            _ => return None,
                        },
                        class: match s.class {
                            0 => Class::Normal,
                            1 => Class::Operational,
                            2 => Class::Mandatory,
                            3 => Class::Unseen,
                            _ => return None,
                        },
                        error: s.error,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
            transfers,
            time_ms: self.time_ms,
        })
    }

    /// The hashes of the transactions this block is looked up by.
    fn transactions(&self) -> impl Iterator<Item = Hash> {
        self.extrinsics
            .iter()
            .map(|s| s.hash)
            .chain(self.transfers.iter().map(|t| t.transaction))
    }
}

/// The first eight bytes of a hash.
fn start(hash: &Hash) -> u64 {
    let mut first = [0; 8];
    first.copy_from_slice(&hash[..8]);
    u64::from_be_bytes(first)
}

fn digest(before: &Hash, body: &[u8]) -> Hash {
    let mut state = Blake2b::new(32);
    state.update(before);
    state.update(body);
    let mut out = [0; 32];
    out.copy_from_slice(state.finalize().as_bytes());
    out
}

/// What is at a place in a file.
enum Found<'a> {
    /// A whole record: its body, its digest and its length in all.
    Record(&'a [u8], Hash, usize),
    /// A record that stops before its end, or nothing but zeros: a write that did not finish.
    CutShort,
    /// Anything else.
    Bad,
}

/// The record at the start of `bytes`, which follows the digest `before`.
fn record<'a>(bytes: &'a [u8], before: &Hash) -> Found<'a> {
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let (Some(length), Some(complement)) = (word(0), word(4)) else {
        return Found::CutShort;
    };
    if length != !complement || length as usize > MAX_BODY {
        return if bytes.iter().all(|&b| b == 0) {
            Found::CutShort
        } else {
            Found::Bad
        };
    }
    let length = length as usize;
    let Some(whole) = bytes.get(8..AROUND + length) else {
        return Found::CutShort;
    };
    let (body, stated) = whole.split_at(length);
    let expected = digest(before, body);
    if stated == expected {
        Found::Record(body, expected, AROUND + length)
    } else {
        Found::Bad
    }
}

fn file_name(sequence: u32) -> String {
    format!("blocks-{sequence:08}.log")
}

fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn sync_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Writes `text` as a new file of `dir`, synced, its directory too.
fn write_new(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    let mut file = private().create_new(true).open(dir.join(name))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    sync_directory(dir)
}

/// A file of the log, as the chain between files sees it.
struct Held {
    sequence: u32,
    /// The highest block in it.
    highest: u64,
    /// The digest its header starts from.
    starts: Hash,
    /// The digest of its last record, its header's if it has none.
    ends: Hash,
}

/// Where a block's record is.
#[derive(Clone, Copy)]
struct At {
    hash: Hash,
    file: u32,
    offset: u32,
    /// Whether the block is known to be on the chain.
    joined: bool,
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
    retain: u64,
    by_number: Index<At>,
    /// The start of each transaction hash held, with a block that holds it: the record read says whether it does.
    by_transaction: BTreeSet<(u64, u64)>,
    /// The parent of the lowest block of each run, by that block's number.
    bottoms: HashMap<u64, Hash>,
    /// The files read and written, oldest first.
    files: VecDeque<Held>,
    current: Option<Current>,
    next_sequence: u32,
    /// The digest of the last record.
    tip: Hash,
    /// The last record written: its block's number and hash, and its digest.
    last: Option<(u64, Hash, Hash)>,
    /// Whether records were appended that are not yet synced.
    unsynced: bool,
    unjoined: u64,
    /// Whether a file of this directory is held back from the log.
    held_back: bool,
    /// How far the headers file of a gap has got, for the seal: sealed at the start, then as the filler says.
    gap: Option<GapMark>,
    floor: Option<u64>,
    notes: Vec<String>,
    /// A fault found while the log was filled, which stops the reader.
    failed: Option<Fault>,
}

impl Log {
    /// Opens the log in `dir`, empty if it has none, reading every record to build the index. No block of it is joined
    /// yet ([`trust`](Self::trust)).
    pub fn open(dir: &Path) -> Result<Self, Fault> {
        Self::open_with(dir, SEGMENT, RETAIN)
    }

    /// [`open`](Self::open) with its own number of records in a file, and of blocks retained below the highest.
    pub fn open_with(dir: &Path, segment: u64, retain: u64) -> Result<Self, Fault> {
        let mut log = Log {
            dir: dir.to_owned(),
            segment: segment.max(1),
            retain: retain.max(1),
            by_number: Index::new(),
            by_transaction: BTreeSet::new(),
            bottoms: HashMap::new(),
            files: VecDeque::new(),
            current: None,
            next_sequence: 0,
            tip: [0; 32],
            last: None,
            unsynced: false,
            unjoined: 0,
            held_back: false,
            gap: None,
            floor: fs::read_to_string(dir.join(FLOOR))
                .ok()
                .and_then(|text| text.trim().parse().ok()),
            notes: Vec::new(),
            failed: None,
        };
        let mut sequences = Vec::new();
        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            let Some(rest) = name.to_str().and_then(|n| n.strip_prefix("blocks-")) else {
                continue;
            };
            match rest.strip_suffix(".log").map(str::parse::<u32>) {
                Some(Ok(sequence)) => sequences.push(sequence),
                _ => log.held_back = true,
            }
        }
        sequences.sort_unstable();
        for (at, &sequence) in sequences.iter().enumerate() {
            let newest = at + 1 == sequences.len();
            // The newest file with its header unfinished is removed, and leaves its number free: a number skipped says
            // a file was lost.
            let unfinished =
                newest && fs::metadata(dir.join(file_name(sequence)))?.len() < HEADER as u64;
            log.read_file(sequence, newest)?;
            if !unfinished {
                log.next_sequence = sequence.saturating_add(1);
            }
        }
        Ok(log)
    }

    /// Reads the file `sequence` into the index; `newest` is whether it is the one last written.
    fn read_file(&mut self, sequence: u32, newest: bool) -> Result<(), Fault> {
        let name = file_name(sequence);
        let path = self.dir.join(&name);
        let bytes = fs::read(&path)?;
        let Some((head, mut rest)) = bytes.split_at_checked(HEADER) else {
            // Its header was never finished, so it holds no record.
            if newest {
                fs::remove_file(&path)?;
                return Ok(());
            }
            return self.set_aside(&name, BAD_RECORD);
        };
        if head[..4] != MAGIC[..] || head[4] != FORMAT {
            return self.set_aside(&name, "is of another format");
        }
        let mut tip: Hash = [0; 32];
        tip.copy_from_slice(&head[5..]);
        let starts = tip;
        let mut records = Vec::new();
        let mut offset = HEADER;
        let mut cut = false;
        while !rest.is_empty() {
            match record(rest, &tip) {
                Found::Record(body, stated, length) => {
                    let Ok(stored) = Stored::decode(&mut &body[..]) else {
                        return self.set_aside(&name, BAD_RECORD);
                    };
                    records.push((stored, offset as u32, stated));
                    tip = stated;
                    offset += length;
                    rest = &rest[length..];
                }
                Found::CutShort if newest => {
                    cut = true;
                    break;
                }
                Found::CutShort | Found::Bad => return self.set_aside(&name, BAD_RECORD),
            }
        }
        let mut file = private().open(&path)?;
        if cut {
            file.set_len(offset as u64)?;
            file.sync_all()?;
            self.notes.push(format!(
                "block log: {name} ended in a record cut short: truncated"
            ));
        }
        file.seek(SeekFrom::Start(offset as u64))?;
        self.files.push_back(Held {
            sequence,
            highest: 0,
            starts,
            ends: tip,
        });
        let count = records.len() as u64;
        for (stored, at, stated) in records {
            match self.by_number.get(stored.number) {
                Some(held) if held.hash != stored.hash => {
                    return Err(Fault::Conflict(stored.number));
                }
                Some(_) => {
                    let number = stored.number;
                    if self.block(number)? != stored.block() {
                        return Err(Fault::Conflict(number));
                    }
                }
                None => {
                    self.fits(&stored)?;
                    self.last = Some((stored.number, stored.hash, stated));
                    self.index(&stored, sequence, at, false);
                }
            }
        }
        self.tip = tip;
        if newest {
            self.current = Some(Current {
                sequence,
                file,
                length: offset as u64,
                records: count,
            });
        }
        Ok(())
    }

    /// Renames the file `name` to one the log does not read, whole.
    fn set_aside(&mut self, name: &str, why: &str) -> Result<(), Fault> {
        let aside = std::iter::once(format!("{name}.set-aside"))
            .chain((1u32..).map(|n| format!("{name}.set-aside.{n}")))
            .find(|aside| !self.dir.join(aside).exists())
            .ok_or_else(|| Fault::Io("no name to set a file aside under".to_owned()))?;
        fs::rename(self.dir.join(name), self.dir.join(&aside))?;
        sync_directory(&self.dir)?;
        self.held_back = true;
        self.notes.push(format!(
            "block log: {name} {why}: set aside as {aside}, its blocks not held"
        ));
        Ok(())
    }

    /// Whether `stored`, whose number is not held, is on one chain with the neighbours held.
    fn fits(&self, stored: &Stored) -> Result<(), Fault> {
        let n = stored.number;
        let below = n.checked_sub(1).and_then(|b| self.by_number.get(b));
        if below.is_some_and(|at| at.hash != stored.parent) {
            return Err(Fault::NotOnChain(n.saturating_sub(1)));
        }
        let above = n.saturating_add(1);
        if self.bottoms.get(&above).is_some_and(|p| *p != stored.hash) {
            return Err(Fault::NotOnChain(above));
        }
        Ok(())
    }

    fn index(&mut self, stored: &Stored, file: u32, offset: u32, joined: bool) {
        let n = stored.number;
        self.bottoms.remove(&n.saturating_add(1));
        if n.checked_sub(1).is_none_or(|b| !self.by_number.contains(b)) {
            self.bottoms.insert(n, stored.parent);
        }
        let at = At {
            hash: stored.hash,
            file,
            offset,
            joined,
        };
        self.by_number.insert(n, at);
        self.unjoined += u64::from(!joined);
        for hash in stored.transactions() {
            self.by_transaction.insert((start(&hash), n));
        }
        if let Some(held) = self.files.back_mut() {
            held.highest = held.highest.max(n);
        }
    }

    /// Takes the host's sealed record of the log's top. Where the log holds that record, it joins what was written up
    /// to it, in the files that chain to it, but for the blocks it lists as not joined. Where the log doesn't, this
    /// joins nothing and answers `false`.
    pub fn trust(&mut self, mark: Option<&Mark>) -> bool {
        let Some(mark) = mark else {
            return false;
        };
        self.gap.clone_from(&mark.gap);
        let Some(sealed) = self.by_number.get(mark.number).filter(|at| {
            hex(&at.hash) == mark.hash
                && self
                    .digest_of(*at)
                    .is_ok_and(|digest| hex(&digest) == mark.digest)
        }) else {
            return false;
        };
        let Some(mut first) = self.files.iter().position(|f| f.sequence == sealed.file) else {
            return false;
        };
        // Back while each file starts where the one before it ends: the seal covers nothing beyond a break.
        while let (Some(below), Some(above)) = (
            first.checked_sub(1).and_then(|b| self.files.get(b)),
            self.files.get(first),
        ) && below.sequence.checked_add(1) == Some(above.sequence)
            && below.ends == above.starts
        {
            first -= 1;
        }
        let Some(lowest) = self.files.get(first) else {
            return false;
        };
        let lowest = lowest.sequence;
        if first > 0 {
            self.notes.push(format!(
                "block log: the chain of its files breaks before {}: the seal joins nothing older",
                file_name(lowest)
            ));
        }
        for (n, at) in self.by_number.entries_mut() {
            // In the order written: the file, then the place in it.
            let sealed_then =
                at.file >= lowest && (at.file, at.offset) <= (sealed.file, sealed.offset);
            if !at.joined && sealed_then && !mark.unjoined.iter().any(|&(a, b)| a <= n && n <= b) {
                at.joined = true;
                self.unjoined -= 1;
            }
        }
        true
    }

    /// How far the headers file of a gap has got.
    pub fn gap_mark(&self) -> Option<GapMark> {
        self.gap.clone()
    }

    /// Records how far a headers file has got, for the next seal.
    pub fn set_gap(&mut self, gap: Option<GapMark>) {
        self.gap = gap;
    }

    /// The log's top for the host to seal, `None` if nothing is held.
    pub fn mark(&self) -> Option<Mark> {
        let (number, hash, digest) = self.last?;
        let mut unjoined: Vec<(u64, u64)> = Vec::new();
        if self.unjoined > 0 {
            for (n, _) in self.by_number.iter().filter(|(_, at)| !at.joined) {
                match unjoined.last_mut() {
                    Some((_, last)) if *last + 1 == n => *last = n,
                    _ => unjoined.push((n, n)),
                }
            }
        }
        Some(Mark {
            number,
            hash: hex(&hash),
            digest: hex(&digest),
            unjoined,
            gap: self.gap.clone(),
        })
    }

    /// Joins block `number` alone: a parent's hash says which block is below it, not what that block's record holds.
    fn join(&mut self, number: u64) {
        if let Some(at) = self.by_number.get_mut(number)
            && !at.joined
        {
            at.joined = true;
            self.unjoined -= 1;
        }
    }

    /// The lines for the reader's log that opening left, taken.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// The hash of block `number`, if held.
    pub fn hash_of(&self, number: u64) -> Option<String> {
        self.by_number.get(number).map(|at| hex(&at.hash))
    }

    /// The blocks that are joined and whose block below, at or above the floor, is not: lowest first. Each is where
    /// there is work to do below.
    pub fn frontiers(&self) -> Vec<u64> {
        let Some(floor) = self.floor() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut before: Option<(u64, bool)> = None;
        for (n, at) in self.by_number.iter() {
            if at.joined && n > floor && before != Some((n - 1, true)) {
                out.push(n);
            }
            before = Some((n, at.joined));
        }
        out
    }

    /// The lowest and highest blocks from the floor up that are missing or not joined.
    pub fn lacking(&self) -> Option<(u64, u64)> {
        if !self.has_gap() {
            return None;
        }
        let floor = self.floor()?;
        let mut next = floor;
        let mut found: Option<(u64, u64)> = None;
        for (n, at) in self.by_number.iter().filter(|(n, _)| *n >= floor) {
            let first = (n > next).then_some((next, n - 1));
            let second = (!at.joined).then_some((n, n));
            for (low, high) in first.into_iter().chain(second) {
                found = Some(found.map_or((low, high), |(a, b)| (a.min(low), b.max(high))));
            }
            next = n.saturating_add(1);
        }
        found
    }

    /// `Err` with the fault met while filling the log, if there was one: nothing is answered from the log then.
    pub fn sound(&self) -> Result<(), Fault> {
        self.failed.clone().map_or(Ok(()), Err)
    }

    /// Records a fault met while filling the log, which stops the reader.
    pub fn fail(&mut self, fault: Fault) {
        self.failed.get_or_insert(fault);
    }

    /// The fault met while filling the log, if there was one.
    pub fn failed(&self) -> Option<&Fault> {
        self.failed.as_ref()
    }

    /// The highest block held.
    pub fn highest(&self) -> Option<u64> {
        self.by_number.last()
    }

    /// The block the log begins at: the one it was told to, else the lowest held.
    pub fn floor(&self) -> Option<u64> {
        self.floor.or_else(|| self.by_number.first())
    }

    /// Tells an empty log the block it is to begin at.
    pub fn set_floor(&mut self, number: u64) -> Result<(), Fault> {
        if self.floor != Some(number) {
            // Written whole under another name first: the floor is never without a file.
            let next = format!("{FLOOR}.tmp");
            match fs::remove_file(self.dir.join(&next)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            write_new(&self.dir, &next, &number.to_string())?;
            fs::rename(self.dir.join(&next), self.dir.join(FLOOR))?;
            sync_directory(&self.dir)?;
            self.floor = Some(number);
        }
        Ok(())
    }

    /// Whether nothing is held.
    pub fn is_empty(&self) -> bool {
        self.by_number.first().is_none()
    }

    /// Whether a block from the floor up is missing or not joined: a file held back, more than one run, a floor below
    /// the lowest held, or a run not joined.
    pub fn has_gap(&self) -> bool {
        self.held_back
            || self.unjoined > 0
            || self.bottoms.len() > 1
            || self.floor() < self.by_number.first()
    }

    /// Whether a file of the directory is held back, so nothing says what is below the lowest block held.
    pub fn holds_back(&self) -> bool {
        self.held_back
    }

    /// The runs of block numbers held, lowest first.
    pub fn runs(&self) -> Vec<(u64, u64)> {
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for (n, _) in self.by_number.iter() {
            match runs.last_mut() {
                Some((_, last)) if *last + 1 == n => *last = n,
                _ => runs.push((n, n)),
            }
        }
        runs
    }

    fn body_and_digest(&self, at: At) -> io::Result<(Vec<u8>, Hash)> {
        let mut file = File::open(self.dir.join(file_name(at.file)))?;
        file.seek(SeekFrom::Start(u64::from(at.offset)))?;
        let mut lengths = [0; 8];
        file.read_exact(&mut lengths)?;
        let [a, b, c, d, ..] = lengths;
        let length = (u32::from_le_bytes([a, b, c, d]) as usize).min(MAX_BODY);
        let mut body = vec![0; length];
        file.read_exact(&mut body)?;
        let mut digest = [0; 32];
        file.read_exact(&mut digest)?;
        Ok((body, digest))
    }

    fn digest_of(&self, at: At) -> io::Result<Hash> {
        self.body_and_digest(at).map(|(_, digest)| digest)
    }

    fn stored(&self, number: u64, at: At) -> Result<Stored, Fault> {
        let (body, _) = self.body_and_digest(at)?;
        Stored::decode(&mut &body[..])
            .ok()
            .filter(|stored| stored.number == number && stored.hash == at.hash)
            .ok_or(Fault::Conflict(number))
    }

    /// The block `number`, if held, joined or not.
    pub fn block(&self, number: u64) -> Result<Option<Logged>, Fault> {
        let Some(at) = self.by_number.get(number) else {
            return Ok(None);
        };
        self.stored(number, at)?
            .block()
            .map(Some)
            .ok_or(Fault::Conflict(number))
    }

    /// Whether block `number` is held and joined.
    pub fn is_joined(&self, number: u64) -> bool {
        self.by_number.get(number).is_some_and(|at| at.joined)
    }

    /// The block `number`, if held and joined: what may be answered from.
    pub fn answerable(&self, number: u64) -> Result<Option<Logged>, Fault> {
        if self.is_joined(number) {
            self.block(number)
        } else {
            Ok(None)
        }
    }

    /// The number of the block of this hash, if held: block `number` where the caller knows which it must be, else one
    /// of the `NEWEST` highest held.
    pub fn number_of(&self, hash: &str, number: Option<u64>) -> Option<u64> {
        let wanted = unhex(hash)?;
        match number {
            Some(n) => self
                .by_number
                .get(n)
                .filter(|at| at.hash == wanted)
                .map(|_| n),
            None => self
                .by_number
                .iter()
                .rev()
                .take(NEWEST)
                .find(|(_, at)| at.hash == wanted)
                .map(|(n, _)| n),
        }
    }

    /// The transfers of the transaction `hash` in the joined blocks that hold it: `None` if none does.
    fn transaction(&self, hash: &str) -> Result<Option<Vec<Transfer>>, Fault> {
        let Some(wanted) = unhex(hash) else {
            return Ok(None);
        };
        let mut found = None;
        let first = start(&wanted);
        for &(_, number) in self.by_transaction.range((first, 0)..=(first, u64::MAX)) {
            if let Some(block) = self.answerable(number)?
                && (block.extrinsics.iter().any(|e| e.hash == hash)
                    || block.transfers.iter().any(|t| t.transaction == hash))
            {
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

    /// What the log says of `hash` and of what it holds, as of one moment. A log found in conflict says nothing: its
    /// fault is the answer.
    pub fn snapshot(&self, hash: &str) -> Result<Snapshot, Fault> {
        self.sound()?;
        Ok(Snapshot {
            included: self.included(hash)?,
            transfers: self.transaction(hash)?,
            floor: self.floor(),
            highest: self.highest(),
            has_gap: self.has_gap(),
        })
    }

    /// Where the extrinsic of `hash` is in the joined blocks: each block with it and its entry there, two at most,
    /// which is enough to say the hash isn't one extrinsic's.
    fn included(&self, hash: &str) -> Result<Vec<(Logged, Extrinsic)>, Fault> {
        let mut found = Vec::new();
        let Some(wanted) = unhex(hash) else {
            return Ok(found);
        };
        let first = start(&wanted);
        for &(_, number) in self.by_transaction.range((first, 0)..=(first, u64::MAX)) {
            let Some(block) = self.answerable(number)? else {
                continue;
            };
            let entries: Vec<Extrinsic> = block
                .extrinsics
                .iter()
                .filter(|e| e.hash == hash)
                .take(2 - found.len())
                .cloned()
                .collect();
            found.extend(entries.into_iter().map(|e| (block.clone(), e)));
            if found.len() == 2 {
                break;
            }
        }
        Ok(found)
    }

    /// Appends `block`, read from the chain, unless it is held already. A block that doesn't fit the ones held is not
    /// taken.
    pub fn append(&mut self, block: &Logged) -> Result<(), Fault> {
        self.append_read(block, false)
    }

    /// [`append`](Self::append) of a block that `installs` a runtime, or not. A record of one that does may name
    /// either runtime: the one that ran it, or the one its state holds. Everything else of it has to match.
    pub fn append_read(&mut self, block: &Logged, installs: bool) -> Result<(), Fault> {
        let n = block.number;
        let stored = Stored::of(block)
            .ok_or_else(|| Fault::Io(format!("block {n} has a hash that isn't one")))?;
        if let Some(at) = self.by_number.get(n) {
            if at.hash != stored.hash {
                return Err(Fault::NotOnChain(n));
            }
            let read_again = self.block(n)?.is_some_and(|mut held| {
                if installs {
                    held.spec_version = block.spec_version;
                }
                same(&held, block)
            });
            if !read_again {
                return Err(Fault::Conflict(n));
            }
            self.join(n);
            return Ok(());
        }
        self.fits(&stored)?;
        if self
            .current
            .as_ref()
            .is_none_or(|c| c.records >= self.segment)
        {
            self.roll()?;
        }
        let (sequence, offset) = self.write(&stored.encode())?;
        self.last = Some((n, stored.hash, self.tip));
        self.index(&stored, sequence, offset, true);
        // The block is written: only a fault that stops the reader is this append's.
        match self.prune() {
            Err(fault) if fault.label().is_some() => Err(fault),
            Err(fault) => {
                self.notes.push(format!("block log: not pruned: {fault}"));
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// Writes a record of `body` at the end of the current file, and gives where it went.
    fn write(&mut self, body: &[u8]) -> Result<(u32, u32), Fault> {
        let next = digest(&self.tip, body);
        let length = body.len() as u32;
        let mut bytes = Vec::with_capacity(AROUND + body.len());
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(&(!length).to_le_bytes());
        bytes.extend_from_slice(body);
        bytes.extend_from_slice(&next);
        let current = self
            .current
            .as_mut()
            .ok_or_else(|| Fault::Io("the log has no file to append to".to_owned()))?;
        if let Err(e) = current.file.write_all(&bytes) {
            // A part written record would be a bad one once more were written after it.
            let cut = current
                .file
                .set_len(current.length)
                .and_then(|()| current.file.seek(SeekFrom::Start(current.length)));
            if cut.is_err() {
                self.current = None;
            }
            return Err(e.into());
        }
        let at = (current.sequence, current.length as u32);
        current.length += bytes.len() as u64;
        current.records += 1;
        self.tip = next;
        self.unsynced = true;
        if let Some(held) = self.files.back_mut() {
            held.ends = next;
        }
        Ok(at)
    }

    /// Syncs the file being appended to, and starts the next.
    fn roll(&mut self) -> Result<(), Fault> {
        self.sync()?;
        let sequence = self.next_sequence;
        let path = self.dir.join(file_name(sequence));
        let mut file = private().create_new(true).open(&path)?;
        let mut head = MAGIC.to_vec();
        head.push(FORMAT);
        head.extend_from_slice(&self.tip);
        let written = file
            .write_all(&head)
            .and_then(|()| file.sync_all())
            .and_then(|()| sync_directory(&self.dir));
        if let Err(e) = written {
            // Made again at the next append.
            fs::remove_file(&path)?;
            return Err(e.into());
        }
        self.next_sequence = sequence.saturating_add(1);
        self.files.push_back(Held {
            sequence,
            highest: 0,
            starts: self.tip,
            ends: self.tip,
        });
        self.current = Some(Current {
            sequence,
            file,
            length: HEADER as u64,
            records: 0,
        });
        Ok(())
    }

    /// Deletes, oldest first, each file whose every block is more than the retention below the highest held.
    fn prune(&mut self) -> Result<(), Fault> {
        let floor = self
            .highest()
            .map_or(0, |top| (top.saturating_add(1)).saturating_sub(self.retain));
        while self.files.len() > 1
            && let Some(&Held {
                sequence, highest, ..
            }) = self.files.front()
            && highest < floor
        {
            let numbers: Vec<u64> = self
                .by_number
                .iter()
                .filter(|(_, at)| at.file == sequence)
                .map(|(n, _)| n)
                .collect();
            for &n in &numbers {
                let Some(at) = self.by_number.get(n) else {
                    continue;
                };
                for hash in self.stored(n, at)?.transactions() {
                    self.by_transaction.remove(&(start(&hash), n));
                }
                self.by_number.remove(n);
                self.bottoms.remove(&n);
                self.unjoined -= u64::from(!at.joined);
            }
            // A block left above a deleted one now begins its run.
            for &n in &numbers {
                let above = n.saturating_add(1);
                if let Some(at) = self.by_number.get(above) {
                    let parent = self.stored(above, at)?.parent;
                    self.bottoms.insert(above, parent);
                }
            }
            // The floor moves up with what is deleted for age, but never past what the retention still covers: blocks
            // not read there stay a gap. Saved first, so a stop between the two hides none.
            let lowest = self.by_number.first();
            let covered = self
                .highest()
                .map(|top| (top.saturating_add(1)).saturating_sub(self.retain));
            if let Some(reached) = lowest.into_iter().chain(covered).min() {
                self.set_floor(self.floor.map_or(reached, |set| set.max(reached)))?;
            }
            fs::remove_file(self.dir.join(file_name(sequence)))?;
            self.files.pop_front();
        }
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

    /// The label the directory `dir` is marked as stopped with, if it is.
    pub fn stopped(dir: &Path) -> Option<&'static str> {
        let text = fs::read_to_string(dir.join(STOPPED)).ok()?;
        Some(if text.starts_with("log_not_on_chain") {
            "log_not_on_chain"
        } else {
            "log_conflict"
        })
    }

    /// Marks `dir` as stopped for `fault`, if it stops the reader and no mark stands.
    pub fn stop(dir: &Path, fault: &Fault) -> io::Result<()> {
        match fault.label() {
            Some(label) if Self::stopped(dir).is_none() => {
                write_new(dir, STOPPED, &format!("{label}\n{fault}\n"))
            }
            _ => Ok(()),
        }
    }

    /// Whether `dir` has any file of a log.
    pub fn exists(dir: &Path) -> bool {
        fs::read_dir(dir).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("blocks"))
            })
        })
    }

    /// The directory the log is in.
    pub fn directory(&self) -> &Path {
        &self.dir
    }
}
