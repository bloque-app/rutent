//! Pass 1's file: the hashes and roots of the blocks of one gap, from the joined block above it down, so that pass 2
//! needs no header a second time and a restart goes on where it was. Its name, `gap-<top>.hashes`, is not a log
//! file's, and nothing is ever answered from it.
//!
//! It is a header of 37 bytes and then entries of the block's number, hash, parent, state root and extrinsics root,
//! each followed by the BLAKE2b digest of the digest before it and the entry. Those digests are unkeyed, and pass 2
//! believes the roots it finds here, so a file read again is taken only as far as a [`GapMark`] under the host's seal
//! (or one this process made) covers it: the rest is cut off, and a file no mark covers is removed.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use blake2_rfc::blake2b::Blake2b;

use super::{Header, hex};
use crate::blocklog::GapMark;

const MAGIC: &[u8; 5] = b"RKGH\x01";
const HEAD: usize = 37;
const ENTRY: usize = 136;

/// One block of the gap.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub number: u64,
    hash: [u8; 32],
    parent: [u8; 32],
    state_root: [u8; 32],
    extrinsics_root: [u8; 32],
}

fn bytes32(text: &str) -> [u8; 32] {
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = text
            .get(2 + 2 * i..4 + 2 * i)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .unwrap_or(0);
    }
    out
}

impl Entry {
    pub fn of(header: &Header) -> Self {
        Entry {
            number: header.number,
            hash: bytes32(&header.hash),
            parent: bytes32(&header.parent),
            state_root: header.state_root,
            extrinsics_root: header.extrinsics_root,
        }
    }

    pub fn header(&self) -> Header {
        Header {
            number: self.number,
            hash: hex(&self.hash),
            parent: self.parent_hash(),
            state_root: self.state_root,
            extrinsics_root: self.extrinsics_root,
        }
    }

    pub fn parent_hash(&self) -> String {
        hex(&self.parent)
    }

    fn bytes(&self) -> [u8; ENTRY] {
        let mut out = [0; ENTRY];
        out[..8].copy_from_slice(&self.number.to_le_bytes());
        out[8..40].copy_from_slice(&self.hash);
        out[40..72].copy_from_slice(&self.parent);
        out[72..104].copy_from_slice(&self.state_root);
        out[104..].copy_from_slice(&self.extrinsics_root);
        out
    }

    fn read(bytes: &[u8]) -> Self {
        let field = |at: usize| {
            let mut out = [0; 32];
            out.copy_from_slice(&bytes[at..at + 32]);
            out
        };
        let mut number = [0; 8];
        number.copy_from_slice(&bytes[..8]);
        Entry {
            number: u64::from_le_bytes(number),
            hash: field(8),
            parent: field(40),
            state_root: field(72),
            extrinsics_root: field(104),
        }
    }
}

fn digest(previous: &[u8; 32], entry: &[u8]) -> [u8; 32] {
    let mut hasher = Blake2b::new(32);
    hasher.update(previous);
    hasher.update(entry);
    let mut out = [0; 32];
    out.copy_from_slice(hasher.finalize().as_bytes());
    out
}

/// The file of one gap, and what it holds: the top first, each block's parent the next.
pub(super) struct GapFile {
    path: PathBuf,
    file: File,
    entries: Vec<Entry>,
    tip: [u8; 32],
}

fn path_of(dir: &Path, top: u64) -> PathBuf {
    dir.join(format!("gap-{top}.hashes"))
}

impl GapFile {
    /// The file of the gap below block `top`, as far as `mark` covers it. Removed, and `None`, where there is no mark
    /// of it, the file is not what was marked, or its first entry is not the block of the hash `held`.
    pub fn open(
        dir: &Path,
        top: u64,
        mark: Option<&GapMark>,
        held: Option<&str>,
    ) -> io::Result<Option<Self>> {
        let path = path_of(dir, top);
        let mut file = match OpenOptions::new().read(true).append(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let covered = mark.filter(|mark| mark.top == top);
        let wanted = covered.map_or(0, |mark| mark.entries);
        let mut entries: Vec<Entry> = Vec::new();
        let mut tip = [0; 32];
        if bytes.get(..MAGIC.len()) == Some(&MAGIC[..]) {
            for record in bytes
                .get(HEAD..)
                .unwrap_or(&[])
                .as_chunks::<{ ENTRY + 32 }>()
                .0
            {
                if entries.len() as u64 >= wanted {
                    break;
                }
                let next = digest(&tip, &record[..ENTRY]);
                let entry = Entry::read(&record[..ENTRY]);
                let follows = match entries.last() {
                    Some(above) => {
                        above.number.checked_sub(1) == Some(entry.number)
                            && above.parent == entry.hash
                    }
                    None => entry.number == top && held == Some(hex(&entry.hash).as_str()),
                };
                if next != record[ENTRY..] || !follows {
                    break;
                }
                tip = next;
                entries.push(entry);
            }
        }
        let as_marked = covered
            .is_some_and(|mark| entries.len() as u64 == mark.entries && hex(&tip) == mark.digest);
        if entries.is_empty() || !as_marked {
            fs::remove_file(&path)?;
            return Ok(None);
        }
        file.set_len((HEAD + entries.len() * (ENTRY + 32)) as u64)?;
        Ok(Some(GapFile {
            path,
            file,
            entries,
            tip,
        }))
    }

    /// What of the file a seal is to cover: all of it, which is synced.
    pub fn mark(&self) -> GapMark {
        GapMark {
            top: self.top(),
            entries: self.entries.len() as u64,
            digest: hex(&self.tip),
        }
    }

    /// A new file, beginning at `top`.
    pub fn create(dir: &Path, top: &Entry) -> io::Result<Self> {
        let path = path_of(dir, top.number);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        let mut head = [0; HEAD];
        head[..MAGIC.len()].copy_from_slice(MAGIC);
        file.write_all(&head)?;
        let mut out = GapFile {
            path,
            file,
            entries: Vec::new(),
            tip: [0; 32],
        };
        out.append(std::slice::from_ref(top))?;
        Ok(out)
    }

    /// Adds the blocks below the lowest held, highest first.
    pub fn append(&mut self, entries: &[Entry]) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(entries.len() * (ENTRY + 32));
        let mut tip = self.tip;
        for entry in entries {
            let record = entry.bytes();
            tip = digest(&tip, &record);
            bytes.extend(record);
            bytes.extend(tip);
        }
        self.file.write_all(&bytes)?;
        self.file.sync_data()?;
        self.tip = tip;
        self.entries.extend_from_slice(entries);
        Ok(())
    }

    pub fn top(&self) -> u64 {
        self.entries[0].number
    }

    pub fn lowest(&self) -> &Entry {
        &self.entries[self.entries.len() - 1]
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn remove(self) -> io::Result<()> {
        fs::remove_file(self.path)
    }
}
