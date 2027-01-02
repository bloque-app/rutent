//! A synthetic chain with real headers and state proofs, so what the reader checks of a block read from an archive
//! source is checked for real: each header's hash, its extrinsics root and a proof of `System.Events` and
//! `System.LastRuntimeUpgrade` under its state root.

#![allow(dead_code)]

use std::collections::HashMap;

use blake2_rfc::blake2b::blake2b;
use parity_scale_codec::{Compact, Encode};
use smoldot::trie::{Nibble, bytes_to_nibbles, trie_node};

pub const METADATA: &[u8] = include_bytes!("../fixtures/kreivo-metadata-41816076.scale");

/// The runtime the pinned metadata is of.
pub const SPEC: u32 = 136;

/// `System.Events` and `System.LastRuntimeUpgrade`.
pub const EVENTS_KEY: &str = "26aa394eea5630e07c48ae0c9558cef780d41e5e16056765bc8461851072c9d7";
pub const UPGRADE_KEY: &str = "26aa394eea5630e07c48ae0c9558cef7f9cce9c888469bb1a0dceaa129672ef8";

/// `Timestamp.Now`.
pub const TIME_KEY: &str = "f0c365c3cf59d671eb72da0e7a4113c49f1f0515f462cdcf84e0f1d6045dfcbb";

/// The time of block `number`, in milliseconds.
pub fn time_of(number: u64) -> u64 {
    1_700_000_000_000 + number * 6_000
}

/// `Timestamp.set(now)`, the first extrinsic of every block.
pub fn set_time(now: u64) -> Vec<u8> {
    let mut body = vec![0x05, 2, 0];
    body.extend(Compact(now).encode());
    let mut out = Compact(body.len() as u32).encode();
    out.extend(body);
    out
}

pub const NORMAL: u8 = 0;
pub const MANDATORY: u8 = 2;

fn hash32(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(blake2b(32, &[], bytes).as_bytes());
    out
}

pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::from("0x");
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

pub fn unhex(text: &str) -> Vec<u8> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

/// An extrinsic as a body carries it: its length, its version byte, the rest.
pub fn extrinsic(version: u8, number: u64) -> Vec<u8> {
    let mut body = vec![version, 0];
    body.extend(number.to_le_bytes());
    let mut out = Compact(body.len() as u32).encode();
    out.extend(body);
    out
}

fn record(extrinsic: u32, event: Vec<u8>) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend(extrinsic.encode());
    out.extend(event);
    out.extend(Compact(0u32).encode());
    out
}

fn success(class: u8) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(Compact(1u64).encode());
    out.extend(Compact(1u64).encode());
    out.extend([class, 0]);
    out
}

/// `System.ExtrinsicFailed`, with `DispatchError::Other`, the normal class, paying its fee.
fn failed() -> Vec<u8> {
    let mut out = vec![0, 1, 0];
    out.extend(Compact(1u64).encode());
    out.extend(Compact(1u64).encode());
    out.extend([0, 0]);
    out
}

fn transferred(from: u8, to: u8, amount: u128) -> Vec<u8> {
    let mut out = vec![13, 2, 0];
    out.extend(101u32.encode());
    out.extend([from; 32]);
    out.extend([to; 32]);
    out.extend(amount.encode());
    out
}

/// What one block holds beside its first inherent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    /// Nothing else.
    Inherent,
    /// A signed extrinsic that moves an asset.
    Signed,
    /// A mandatory extrinsic that moves an asset (an incoming message run inside an inherent).
    MandatoryTransfer,
    /// A mandatory extrinsic whose version byte the reader doesn't know, moving nothing.
    UnknownMandatory,
    /// A general (v5) extrinsic that moves nothing.
    General,
    /// A signed extrinsic that failed and left a transfer: what the decoding refuses.
    FailedTransfer,
    /// Inherents alone, one of which installed a runtime: `System.CodeUpdated`.
    CodeUpdated,
    /// The first inherent alone, with its outcome twice: what the decoding refuses.
    RepeatedOutcome,
    /// Inherents alone, over a state with no `Timestamp.Now`.
    NoTime,
    /// Inherents alone, whose `Timestamp.Now` is four bytes.
    ShortTime,
    /// Inherents alone, whose `Timestamp.Now` is not what the body sets.
    OtherTime,
    /// A signed extrinsic that moves an asset, with a `Timestamp.Now` that is not what the body sets.
    SignedOtherTime,
}

/// The content of block `number`, unless a test says otherwise.
pub fn usual(number: u64) -> Content {
    match number % 3 {
        0 => Content::Inherent,
        1 => Content::Signed,
        _ => Content::General,
    }
}

#[derive(Debug, Clone)]
pub struct SynthBlock {
    pub number: u64,
    pub hash: String,
    pub parent: String,
    pub state_root: [u8; 32],
    pub extrinsics_root: [u8; 32],
    /// The SCALE header.
    pub header: Vec<u8>,
    pub extrinsics: Vec<Vec<u8>>,
    pub events: Vec<u8>,
    /// The runtime that ran it, as its `LastRuntimeUpgrade` says.
    pub lru: u32,
    /// `Timestamp.Now`, empty where the state holds none.
    pub time: Vec<u8>,
    /// The proof's nodes of the keys.
    pub proof: Vec<Vec<u8>>,
}

fn node(
    partial: &[smoldot::trie::Nibble],
    children: [Option<&[u8]>; 16],
    value: Option<&[u8]>,
) -> Vec<u8> {
    trie_node::encode_to_vec(trie_node::Decoded {
        partial_key: partial.iter().copied(),
        children,
        storage_value: match value {
            Some(v) => trie_node::StorageValue::Unhashed(v),
            None => trie_node::StorageValue::None,
        },
    })
    .unwrap()
}

fn merkle(node: &[u8]) -> Vec<u8> {
    if node.len() < 32 {
        node.to_vec()
    } else {
        hash32(node).to_vec()
    }
}

/// The node of a trie holding `entries`, each key's nibbles after the node's place, adding it and those under it to
/// `nodes`.
fn build(entries: &[(Vec<Nibble>, &[u8])], nodes: &mut Vec<Vec<u8>>) -> Vec<u8> {
    if let [(key, value)] = entries {
        let leaf = node(key, [None; 16], Some(value));
        nodes.push(leaf.clone());
        return leaf;
    }
    let first = &entries[0].0;
    let shared = (0..first.len())
        .take_while(|&i| entries.iter().all(|(key, _)| key.get(i) == first.get(i)))
        .count();
    let mut below: [Option<Vec<u8>>; 16] = Default::default();
    for (nibble, slot) in below.iter_mut().enumerate() {
        let under: Vec<_> = entries
            .iter()
            .filter(|(key, _)| usize::from(u8::from(key[shared])) == nibble)
            .map(|(key, value)| (key[shared + 1..].to_vec(), *value))
            .collect();
        if !under.is_empty() {
            *slot = Some(merkle(&build(&under, nodes)));
        }
    }
    let children = std::array::from_fn(|i| below[i].as_deref());
    let branch = node(&first[..shared], children, None);
    nodes.push(branch.clone());
    branch
}

/// The state trie of the reader's keys, those given a value, as its root and its nodes.
pub fn state(
    events: Option<&[u8]>,
    upgrade: &[u8],
    time: Option<&[u8]>,
) -> ([u8; 32], Vec<Vec<u8>>) {
    let entries: Vec<(Vec<Nibble>, &[u8])> = [
        (EVENTS_KEY, events),
        (UPGRADE_KEY, Some(upgrade)),
        (TIME_KEY, time),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((bytes_to_nibbles(unhex(key).into_iter()).collect(), value?)))
    .collect();
    let mut nodes = Vec::new();
    let root = build(&entries, &mut nodes);
    // The root first, as a proof lists it.
    nodes.reverse();
    (hash32(&root), nodes)
}

/// `LastRuntimeUpgrade`'s value.
pub fn upgrade_value(spec: u32) -> Vec<u8> {
    let mut out = Compact(spec).encode();
    out.extend("kreivo".encode());
    out
}

pub struct Chain {
    pub blocks: Vec<SynthBlock>,
    by_hash: HashMap<String, usize>,
}

fn header(
    parent: [u8; 32],
    number: u64,
    state_root: [u8; 32],
    extrinsics_root: [u8; 32],
) -> Vec<u8> {
    let mut out = parent.to_vec();
    out.extend(Compact(number as u32).encode());
    out.extend(state_root);
    out.extend(extrinsics_root);
    out.extend(Compact(0u32).encode());
    out
}

impl Chain {
    /// Blocks 0 to `head`, block `n` holding `content(n)`, run by the runtime `lru(n)`, on the branch `branch(n)`.
    pub fn with(
        head: u64,
        content: impl Fn(u64) -> Content,
        lru: impl Fn(u64) -> u32,
        branch: impl Fn(u64) -> u8,
    ) -> Self {
        let mut blocks: Vec<SynthBlock> = Vec::new();
        let mut by_hash = HashMap::new();
        let mut parent = [0u8; 32];
        for number in 0..=head {
            let mut extrinsics = vec![set_time(time_of(number))];
            let mut events = vec![record(0, success(MANDATORY))];
            let b = branch(number);
            match content(number) {
                Content::Inherent | Content::NoTime | Content::ShortTime | Content::OtherTime => {}
                Content::Signed | Content::SignedOtherTime => {
                    extrinsics.push(extrinsic(0x84, number));
                    events.push(record(
                        1,
                        transferred(1, 2, 1000 + u128::from(number + u64::from(b))),
                    ));
                    events.push(record(1, success(NORMAL)));
                }
                Content::MandatoryTransfer => {
                    extrinsics.push(extrinsic(0x05, number + 1_000_000));
                    events.push(record(1, transferred(3, 4, u128::from(number))));
                    events.push(record(1, success(MANDATORY)));
                }
                Content::UnknownMandatory => {
                    extrinsics.push(extrinsic(0xC7, number));
                    events.push(record(1, success(MANDATORY)));
                }
                Content::FailedTransfer => {
                    extrinsics.push(extrinsic(0x84, number));
                    events.push(record(1, transferred(1, 2, u128::from(number))));
                    events.push(record(1, failed()));
                }
                Content::RepeatedOutcome => events.push(record(0, success(MANDATORY))),
                Content::CodeUpdated => events.push(record(0, [vec![0, 2], vec![7; 32]].concat())),
                Content::General => {
                    extrinsics.push(extrinsic(0x45, number));
                    events.push(record(1, success(NORMAL)));
                }
            }
            let mut value = Compact(events.len() as u32).encode();
            value.extend(events.concat());
            let time = match content(number) {
                Content::NoTime => None,
                Content::ShortTime => Some(vec![1; 4]),
                Content::OtherTime | Content::SignedOtherTime => {
                    Some((time_of(number) + 1).to_le_bytes().to_vec())
                }
                _ => Some(time_of(number).to_le_bytes().to_vec()),
            };
            let (state_root, proof) =
                state(Some(&value), &upgrade_value(lru(number)), time.as_deref());
            let extrinsics_root = smoldot::header::extrinsics_root(&extrinsics);
            let head_bytes = header(parent, number, state_root, extrinsics_root);
            let hash = smoldot::header::hash_from_scale_encoded_header(&head_bytes);
            by_hash.insert(hex(&hash), blocks.len());
            blocks.push(SynthBlock {
                number,
                hash: hex(&hash),
                parent: hex(&parent),
                state_root,
                extrinsics_root,
                header: head_bytes,
                extrinsics,
                events: value,
                lru: lru(number),
                time: time.unwrap_or_default(),
                proof,
            });
            parent = hash;
        }
        Chain { blocks, by_hash }
    }

    pub fn new(head: u64) -> Self {
        Self::with(head, usual, |_| SPEC, |_| 0)
    }

    pub fn at(&self, number: u64) -> &SynthBlock {
        &self.blocks[number as usize]
    }

    pub fn find(&self, hash: &str) -> Option<&SynthBlock> {
        self.by_hash.get(hash).map(|&i| &self.blocks[i])
    }

    /// The code after block `number`: the runtime that runs its child.
    pub fn spec_after(&self, number: u64) -> u32 {
        self.blocks
            .get(number as usize + 1)
            .map_or(self.at(number).lru, |child| child.lru)
    }
}
