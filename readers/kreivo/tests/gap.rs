//! Filling what the log does not hold, and proving what it holds and has not joined, over a synthetic chain whose
//! headers, extrinsics roots and state proofs are real ([`synth`]).

mod common;
mod synth;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Dir;
use rutent_contracts::provider_role::PublicTransaction;
use rutent_contracts::reader::{Answered, Asked};
use rutent_contracts::router_api::{Amount, Id};
use rutent_reader_host::wire::{FromReader, HistoryResult, ToReader, read_frame};
use rutent_reader_kreivo::blocklog::{Fault, GapMark, Log, Logged, Mark};
use rutent_reader_kreivo::events::{Layout, transaction_hash};
use rutent_reader_kreivo::filler::{Filler, Step};
use rutent_reader_kreivo::history::{Archive, Call, Pacer, Reply};
use rutent_reader_kreivo::link::{Link, LinkArchive};
use rutent_reader_kreivo::pins;
use rutent_reader_kreivo::read::{Chain as Window, Layouts};
use rutent_reader_kreivo::startup::{Block, Node};
use serde_json::{Value, json};
use synth::*;

const PREVIOUS: u32 = 135;

fn layout() -> Layout {
    let pin = pins::parse_metadata(pins::METADATA).unwrap();
    Layout::from_metadata(METADATA, &pin.sha256).unwrap()
}

/// The pinned layout for both runtimes: the synthetic upgrade changes the runtime, not the encoding.
fn layouts() -> Arc<Layouts> {
    Arc::new(Layouts::new(SPEC, layout()).and(PREVIOUS, layout()))
}

/// Block `n` of `chain` as the log keeps it.
fn logged(chain: &Chain, n: u64) -> Logged {
    let block = chain.at(n);
    let decoded = layout()
        .decode(n, &block.events, &block.extrinsics)
        .unwrap();
    Logged {
        number: n,
        hash: block.hash.clone(),
        parent: block.parent.clone(),
        spec_version: chain.spec_after(n),
        extrinsics: decoded.extrinsics,
        transfers: decoded.transfers,
        time_ms: time_of(n),
    }
}

// The archive.

type Tamper = Box<dyn FnMut(&Call, &mut Value) + Send>;

struct Source {
    chain: Arc<Chain>,
    /// How many of each method for each block were asked.
    asked: HashMap<(&'static str, String), u32>,
    /// The most calls made at once.
    widest: usize,
    /// How long each reply says it took.
    took: Duration,
    /// Changes the replies of the first source.
    tamper: Option<Tamper>,
    /// Which source is in use, of [`sources`].
    source: usize,
    sources: usize,
    /// Whether it answers at all.
    down: bool,
    /// How long each call takes to be answered.
    latency: Duration,
    /// The calls in flight: when each is answered, and with what.
    flying: VecDeque<(Instant, usize, Reply)>,
    /// How many times the last call in flight was answered.
    drains: u32,
    /// Answers the call sent last first.
    last_first: bool,
    /// The archive's clock: each call is answered `took` after it is sent.
    clock: Instant,
    /// Each call sent (`true`) and each answered, in order, and when.
    events: Vec<(bool, Instant)>,
    /// Refuses the calls numbered from the first, as many as the second, with this reason.
    refused: Option<(usize, usize, &'static str)>,
    sent: usize,
}

impl Source {
    fn new(chain: Chain) -> Self {
        Source {
            chain: Arc::new(chain),
            asked: HashMap::new(),
            widest: 0,
            took: Duration::from_millis(10),
            tamper: None,
            source: 0,
            sources: 1,
            down: false,
            latency: Duration::ZERO,
            flying: VecDeque::new(),
            drains: 0,
            last_first: false,
            clock: Instant::now(),
            events: Vec::new(),
            refused: None,
            sent: 0,
        }
    }

    fn of(&self, method: &str) -> u32 {
        self.asked
            .iter()
            .filter(|((m, _), _)| *m == method)
            .map(|(_, n)| n)
            .sum()
    }

    fn repeated(&self, method: &str) -> Vec<String> {
        self.asked
            .iter()
            .filter(|((m, _), n)| *m == method && **n > 1)
            .map(|((_, block), _)| block.clone())
            .collect()
    }

    fn answer(&self, call: &Call) -> Result<Value, String> {
        let chain = &self.chain;
        let block = |at: &Value| {
            chain
                .find(at.as_str().ok_or("not a hash")?)
                .ok_or_else(|| "no such block".to_owned())
        };
        let p = &call.params;
        match call.method {
            "chain_getBlockHash" => Ok(Value::Array(
                p[0].as_array()
                    .ok_or("not a list")?
                    .iter()
                    .map(|n| json!(chain.at(n.as_u64().unwrap()).hash))
                    .collect(),
            )),
            "chain_getHeader" => {
                let b = block(&p[0])?;
                Ok(json!({
                    "parentHash": b.parent,
                    "number": format!("0x{:x}", b.number),
                    "stateRoot": hex(&b.state_root),
                    "extrinsicsRoot": hex(&b.extrinsics_root),
                    "digest": {"logs": []},
                }))
            }
            "state_getReadProof" => {
                let b = block(&p[1])?;
                Ok(json!({
                    "at": b.hash,
                    "proof": b.proof.iter().map(|n| hex(n)).collect::<Vec<_>>(),
                }))
            }
            "chain_getBlock" => {
                let b = block(&p[0])?;
                Ok(json!({"block": {
                    "extrinsics": b.extrinsics.iter().map(|e| hex(e)).collect::<Vec<_>>(),
                }}))
            }
            other => Err(format!("no method {other}")),
        }
    }
}

impl Archive for Source {
    fn send(&mut self, id: usize, call: &Call) {
        let key = call
            .params
            .as_array()
            .and_then(|p| p.last())
            .map(|v| v.to_string())
            .unwrap_or_default();
        *self.asked.entry((call.method, key)).or_insert(0) += 1;
        let mut result = if self.down {
            Err("unreachable".to_owned())
        } else {
            self.answer(call)
        };
        if self.source == 0
            && let (Some(tamper), Ok(value)) = (&mut self.tamper, &mut result)
        {
            tamper(call, value);
        }
        if let Some((from, many, why)) = self.refused
            && self.sent >= from
            && self.sent - from < many
        {
            result = Err(why.to_owned());
        }
        self.sent += 1;
        self.events.push((true, self.clock));
        let reply = Reply {
            result,
            took: self.took,
            at: self.clock + self.took,
        };
        self.flying
            .push_back((Instant::now() + self.latency, id, reply));
        self.widest = self.widest.max(self.flying.len());
    }

    fn next(&mut self) -> Option<(usize, Reply)> {
        let (due, id, reply) = if self.last_first {
            self.flying.pop_back()?
        } else {
            self.flying.pop_front()?
        };
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        self.drains += u32::from(self.flying.is_empty());
        self.clock = self.clock.max(reply.at);
        self.events.push((false, self.clock));
        let reply = Reply {
            at: self.clock,
            ..reply
        };
        Some((id, reply))
    }

    fn sources(&self) -> usize {
        self.sources
    }

    fn distrust(&mut self) {
        self.source = (self.source + 1) % self.sources;
    }
}

// The log and the filler.

struct Rig {
    dir: Dir,
    log: Mutex<Log>,
    filler: Filler,
    now: Instant,
}

impl Rig {
    fn new() -> Self {
        let dir = Dir::new();
        let log = Mutex::new(Log::open(&dir.0).unwrap());
        Rig {
            dir,
            log,
            filler: Filler::new(layouts(), 8),
            now: Instant::now(),
        }
    }

    /// Reads the blocks of `numbers` into the log as the walk does: joined.
    fn hold(&self, chain: &Chain, numbers: impl IntoIterator<Item = u64>) {
        let mut log = self.log.lock().unwrap();
        for n in numbers {
            log.append(&logged(chain, n)).unwrap();
        }
    }

    /// A restart with no seal: nothing held is joined.
    fn restart(&mut self) {
        self.log = Mutex::new(Log::open(&self.dir.0).unwrap());
        self.filler = Filler::new(layouts(), 8);
    }

    fn step(&mut self, archive: &mut Source) -> Step {
        archive.clock = archive.clock.max(self.now);
        let step = self.filler.step(&self.log, archive, self.now);
        self.now = self.now.max(archive.clock);
        step
    }

    /// A restart under the seal of the log as it is now: what it covers is taken up again.
    fn resume(&mut self, chain: &Chain, mark: Option<&Mark>, held: &[u64]) {
        self.restart();
        self.log.lock().unwrap().trust(mark);
        self.hold(chain, held.iter().copied());
    }

    fn mark(&self) -> Option<Mark> {
        self.log.lock().unwrap().mark()
    }

    /// Steps until there is nothing to do, and at most `most` times; `true` if it got there.
    fn run(&mut self, archive: &mut Source, most: usize) -> bool {
        for _ in 0..most {
            match self.step(archive) {
                Step::Progress => {}
                Step::Idle => return true,
                Step::Wait(d) => self.now += d,
                Step::Stopped(_) => return false,
            }
        }
        false
    }

    fn joined(&self, numbers: impl IntoIterator<Item = u64>) -> Vec<u64> {
        let log = self.log.lock().unwrap();
        numbers.into_iter().filter(|&n| log.is_joined(n)).collect()
    }

    fn block(&self, n: u64) -> Option<Logged> {
        self.log.lock().unwrap().answerable(n).unwrap()
    }

    fn gap_files(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.dir.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("gap-"))
            .collect()
    }
}

/// A gap of blocks 2 to `head - 1` between block 1 and the head, both read by the walk.
fn gap(head: u64) -> (Rig, Source) {
    let chain = Chain::new(head);
    let rig = Rig::new();
    rig.hold(&chain, [1, head]);
    (rig, Source::new(chain))
}

// Filling a gap.

// verifies: DEC-28
#[test]
fn a_block_of_inherents_alone_asks_no_body_and_one_with_a_kept_extrinsic_does() {
    let (mut rig, mut archive) = gap(9);
    assert!(rig.run(&mut archive, 100));
    assert_eq!(rig.joined(1..=9), (1..=9).collect::<Vec<_>>());
    let bodies = |n: u64, a: &Source| {
        let hash = Value::String(a.chain.at(n).hash.clone()).to_string();
        a.asked.get(&("chain_getBlock", hash)).copied().unwrap_or(0)
    };
    assert_eq!(bodies(3, &archive), 0, "inherents only");
    assert_eq!(bodies(6, &archive), 0, "inherents only");
    assert_eq!(bodies(4, &archive), 1, "a signed extrinsic");
    assert_eq!(bodies(5, &archive), 1, "a general one");
    for n in 2..9 {
        assert_eq!(rig.block(n), Some(logged(&archive.chain, n)), "block {n}");
    }
}

// verifies: DEC-28
#[test]
fn a_transfer_in_a_mandatory_extrinsic_fetches_the_body_and_is_found() {
    let chain = Chain::with(
        5,
        |n| {
            if n == 3 {
                Content::MandatoryTransfer
            } else {
                usual(n)
            }
        },
        |_| SPEC,
        |_| 0,
    );
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 5]);
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100));
    let block = rig.block(3).expect("block 3 is filled");
    assert_eq!(block.transfers.len(), 1);
    assert_eq!(block, logged(&archive.chain, 3));
    let hash = Value::String(archive.chain.at(3).hash.clone()).to_string();
    assert_eq!(archive.asked.get(&("chain_getBlock", hash)), Some(&1));
}

/// A gap with block 4 tampered with by the first of two sources: the block stays unread while that source answers,
/// and is filled by the second.
fn refused_then_filled(method: &'static str, mut tamper: impl FnMut(&mut Value) + Send + 'static) {
    let (mut rig, mut archive) = gap(6);
    let bad = archive.chain.at(4).hash.clone();
    archive.sources = 2;
    archive.tamper = Some(Box::new(move |call, value| {
        let about = call.params.as_array().and_then(|p| p.last()).cloned();
        if call.method == method && about == Some(json!(bad)) {
            tamper(value);
        }
    }));
    assert!(rig.run(&mut archive, 200), "{method}");
    assert_eq!(rig.block(4), Some(logged(&archive.chain, 4)), "{method}");
    assert!(
        archive.source == 1,
        "{method}: the first source is not trusted"
    );
}

// verifies: DEC-28
#[test]
fn an_archive_that_lies_is_refused_and_a_truthful_source_fills_the_block() {
    // Events altered: an extrinsic's outcome hidden.
    refused_then_filled("state_getReadProof", |value| {
        let node = value["proof"][1].as_str().unwrap().to_owned();
        let mut bytes = unhex(&node);
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        value["proof"][1] = json!(hex(&bytes));
    });
    // The body altered.
    refused_then_filled("chain_getBlock", |value| {
        value["block"]["extrinsics"][1] = value["block"]["extrinsics"][0].clone();
    });
    // A header off the chain.
    refused_then_filled("chain_getHeader", |value| {
        value["number"] = json!("0x7");
    });
    // A proof of another block's state.
    refused_then_filled("state_getReadProof", |value| {
        value["proof"] = json!([hex(&[0x41, 0x00, 0x04, 0x00])]);
    });
    // An oversized answer.
    refused_then_filled("state_getReadProof", |value| {
        value["proof"]
            .as_array_mut()
            .unwrap()
            .push(json!(hex(&vec![0; (256 << 10) + 1])));
    });
}

// verifies: DEC-28
#[test]
fn a_proof_without_the_events_leaves_the_block_unread_proven_absent_or_missing_alike() {
    // Proven absent: a state with no events at all, under a header that names it.
    for proof_of in ["absent", "missing"] {
        let (mut rig, mut archive) = gap(6);
        let target = archive.chain.at(4).clone();
        let mut chain = Chain::new(6);
        if proof_of == "absent" {
            let (root, proof) = state(None, &upgrade_value(SPEC), Some(&[0; 8]));
            chain.blocks[4].state_root = root;
            chain.blocks[4].proof = proof;
        } else {
            chain.blocks[4].proof.remove(1);
        }
        // The header of the absent case is another block's, so its hash no longer chains; the proof is what is tested,
        // so the case is the state root the header names being the one the proof is of.
        archive.tamper = Some(Box::new(move |call, value| {
            let about = call.params.as_array().and_then(|p| p.last()).cloned();
            if call.method == "state_getReadProof" && about == Some(json!(target.hash)) {
                value["proof"] = json!(
                    chain.blocks[4]
                        .proof
                        .iter()
                        .map(|n| hex(n))
                        .collect::<Vec<_>>()
                );
            }
        }));
        rig.run(&mut archive, 20);
        // Block 3's record holds the runtime its child ran, so it waits on block 4's proof too.
        assert_eq!(rig.joined(1..=6), [1, 2, 6], "{proof_of}: block 4 unread");
        archive.tamper = None;
        rig.now += Duration::from_secs(700);
        assert!(rig.run(&mut archive, 100));
        assert_eq!(rig.joined(1..=6).len(), 6, "{proof_of}");
    }
}

// verifies: DEC-28
#[test]
fn a_gap_across_an_upgrade_is_decoded_with_both_layouts() {
    // The upgrade is applied in block 4: blocks up to it ran the previous runtime.
    let lru = |n| if n <= 4 { PREVIOUS } else { SPEC };
    let chain = Chain::with(8, usual, lru, |_| 0);
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 8]);
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100));
    let spec: Vec<_> = (2..8).map(|n| rig.block(n).unwrap().spec_version).collect();
    // Each record holds the runtime of the code after its block, which the child's `LastRuntimeUpgrade` names.
    assert_eq!(spec, [PREVIOUS, PREVIOUS, SPEC, SPEC, SPEC, SPEC]);
}

// verifies: DEC-28
#[test]
fn a_gap_across_the_next_upgrade_is_filled_on_both_sides_of_it() {
    // The next one: the pinned runtime is then the one before, and a later one, made up here, is current.
    const NEXT: u32 = SPEC + 1;
    let lru = |n| if n <= 4 { SPEC } else { NEXT };
    let chain = Chain::with(8, usual, lru, |_| 0);
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 8]);
    rig.filler = Filler::new(
        Arc::new(Layouts::new(NEXT, layout()).and(SPEC, layout())),
        8,
    );
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100));
    assert_eq!(rig.joined(1..=8), (1..=8).collect::<Vec<_>>());
    let spec: Vec<_> = (2..8).map(|n| rig.block(n).unwrap().spec_version).collect();
    assert_eq!(spec, [SPEC, SPEC, NEXT, NEXT, NEXT, NEXT]);
}

/// Gives no body of block `number`, as for one too large for the host to pass on.
fn no_body_of(archive: &mut Source, number: u64) {
    let hash = json!([archive.chain.at(number).hash]);
    archive.tamper = Some(Box::new(move |call, result| {
        if call.method == "chain_getBlock" && call.params == hash {
            *result = Value::Null;
        }
    }));
}

// verifies: DEC-28
#[test]
fn a_block_whose_body_is_not_given_does_not_hold_back_the_ones_around_it() {
    for in_flight in [1, 8] {
        let (mut rig, mut archive) = gap(9);
        rig.filler = Filler::new(layouts(), in_flight);
        no_body_of(&mut archive, 4);
        rig.run(&mut archive, 60);
        assert_eq!(rig.joined(1..=9), [1, 2, 3, 5, 6, 7, 8, 9], "{in_flight}");
        assert_eq!(rig.block(4), None);
        // It is asked again later, and filled once it is given.
        archive.tamper = None;
        assert!(rig.run(&mut archive, 60), "{in_flight}");
        assert_eq!(rig.block(4), Some(logged(&archive.chain, 4)), "{in_flight}");
    }
}

// verifies: DEC-28
#[test]
fn a_held_block_whose_body_is_not_given_does_not_hold_back_the_re_reading_below_it() {
    for in_flight in [1, 8] {
        let chain = Chain::new(9);
        let mut rig = Rig::new();
        rig.hold(&chain, 1..=9);
        rig.restart();
        rig.hold(&chain, [9]);
        rig.filler = Filler::new(layouts(), in_flight);
        let mut archive = Source::new(chain);
        no_body_of(&mut archive, 4);
        rig.run(&mut archive, 60);
        assert_eq!(rig.joined(1..=9), [1, 2, 3, 5, 6, 7, 8, 9], "{in_flight}");
    }
}

// verifies: DEC-28
#[test]
fn a_call_is_sent_for_each_one_answered_and_replies_are_taken_as_they_come() {
    for last_first in [false, true] {
        let (mut rig, mut archive) = gap(65);
        archive.last_first = last_first;
        assert!(rig.run(&mut archive, 100));
        assert_eq!(rig.joined(1..=65).len(), 65);
        for n in 2..65 {
            assert_eq!(rig.block(n), Some(logged(&archive.chain, n)), "block {n}");
        }
        assert_eq!(archive.widest, 8);
        // The head's header, the hashes, the headers, the proofs and the bodies each run dry once, not once every
        // eight calls.
        assert!(archive.drains <= 6, "ran dry {} times", archive.drains);
    }
}

// verifies: DEC-28
#[test]
fn a_block_the_failed_extrinsic_rule_refuses_does_not_hold_back_the_ones_below_it() {
    for in_flight in [1, 8] {
        let content = |n| match n {
            4 => Content::FailedTransfer,
            n => usual(n),
        };
        let chain = Chain::with(9, content, |_| SPEC, |_| 0);
        let mut rig = Rig::new();
        rig.hold(&chain, [1, 9]);
        rig.filler = Filler::new(layouts(), in_flight);
        let mut archive = Source::new(chain);
        rig.run(&mut archive, 60);
        assert_eq!(rig.joined(1..=9), [1, 2, 3, 5, 6, 7, 8, 9], "{in_flight}");
        assert_eq!(rig.block(4), None);
        let notes = rig.filler.take_notes();
        assert!(
            notes.iter().any(|n| n.contains("block 4 not filled")),
            "{notes:?}"
        );
    }
}

// verifies: DEC-28
#[test]
fn a_block_of_inherents_with_a_repeated_outcome_fetches_its_body_and_is_not_kept() {
    let content = |n| match n {
        3 => Content::RepeatedOutcome,
        n => usual(n),
    };
    let chain = Chain::with(5, content, |_| SPEC, |_| 0);
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 5]);
    let mut archive = Source::new(chain);
    rig.run(&mut archive, 60);
    let hash = Value::String(archive.chain.at(3).hash.clone()).to_string();
    assert!(
        archive.asked.get(&("chain_getBlock", hash)).copied() >= Some(1),
        "its body is asked for"
    );
    assert_eq!(rig.block(3), None);
    assert_eq!(rig.joined(1..=5), [1, 2, 4, 5]);
}

// verifies: DEC-28
#[test]
fn a_blocks_proof_asks_for_its_time_and_its_record_holds_it() {
    let (mut rig, mut archive) = gap(9);
    let proofs = Arc::new(Mutex::new(Vec::new()));
    let seen = proofs.clone();
    archive.tamper = Some(Box::new(move |call, _| {
        if call.method == "state_getReadProof" {
            seen.lock().unwrap().push(call.params[0].clone());
        }
    }));
    assert!(rig.run(&mut archive, 100));
    let proofs = proofs.lock().unwrap();
    assert!(!proofs.is_empty());
    for keys in proofs.iter() {
        assert_eq!(
            keys.as_array().unwrap().last(),
            Some(&json!(format!("0x{TIME_KEY}")))
        );
    }
    for n in 2..9 {
        assert_eq!(rig.block(n).unwrap().time_ms, time_of(n), "block {n}");
    }
}

/// The blocks held after filling a gap whose block 4 holds `content`.
fn filled_around(content: Content) -> (Rig, Source) {
    let chain = Chain::with(
        9,
        |n| if n == 4 { content } else { usual(n) },
        |_| SPEC,
        |_| 0,
    );
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 9]);
    let mut archive = Source::new(chain);
    rig.run(&mut archive, 60);
    (rig, archive)
}

// verifies: DEC-28
#[test]
fn a_block_whose_proof_has_no_time_is_not_filled() {
    let (rig, _) = filled_around(Content::NoTime);
    assert_eq!(rig.block(4), None);
}

// verifies: DEC-28
#[test]
fn a_block_whose_time_is_not_eight_bytes_is_left_out_alone() {
    let (rig, _) = filled_around(Content::ShortTime);
    assert_eq!(rig.joined(1..=9), [1, 2, 3, 5, 6, 7, 8, 9]);
}

// verifies: DEC-28
#[test]
fn a_fetched_body_that_sets_another_time_leaves_its_block_out() {
    let (rig, _) = filled_around(Content::SignedOtherTime);
    assert_eq!(rig.joined(1..=9), [1, 2, 3, 5, 6, 7, 8, 9]);
}

// verifies: DEC-28
#[test]
fn a_block_filled_without_its_body_takes_the_proven_time() {
    let (rig, _) = filled_around(Content::OtherTime);
    assert_eq!(rig.block(4).unwrap().time_ms, time_of(4) + 1);
}

// The headers file after a restart.

/// Rewrites entry `at` of the headers file with `change`, and the digests from it on.
fn rewrite(file: &Path, at: usize, change: impl FnOnce(&mut [u8])) -> (u64, String) {
    let mut bytes = std::fs::read(file).unwrap();
    let mut change = Some(change);
    let mut tip = [0u8; 32];
    let records = bytes[37..].as_chunks_mut::<168>().0;
    for (i, record) in records.iter_mut().enumerate() {
        if i == at
            && let Some(change) = change.take()
        {
            change(&mut record[..136]);
        }
        let mut hasher = blake2_rfc::blake2b::Blake2b::new(32);
        hasher.update(&tip);
        hasher.update(&record[..136]);
        tip.copy_from_slice(hasher.finalize().as_bytes());
        record[136..].copy_from_slice(&tip);
    }
    let entries = records.len() as u64;
    std::fs::write(file, bytes).unwrap();
    (entries, hex(&tip))
}

// verifies: DEC-28
#[test]
fn a_root_planted_in_the_headers_file_joins_nothing() {
    let (mut rig, mut archive) = gap(200);
    assert!(matches!(rig.step(&mut archive), Step::Progress));
    let mark = rig.mark();
    // Block 150 as another chain would have it, its roots in the file and its proof and body from the source.
    let other = Chain::with(
        200,
        |n| if n == 150 { Content::Signed } else { usual(n) },
        |_| SPEC,
        |n| u8::from(n == 150),
    );
    let forged = other.at(150).clone();
    assert_ne!(forged.state_root, Chain::new(200).at(150).state_root);
    rewrite(&rig.gap_files()[0], 50, |entry| {
        entry[72..104].copy_from_slice(&forged.state_root);
        entry[104..136].copy_from_slice(&forged.extrinsics_root);
    });
    let hash = archive.chain.at(150).hash.clone();
    archive.tamper = Some(Box::new(move |call, value| {
        let about = call.params.as_array().and_then(|p| p.last()).cloned();
        if about != Some(json!(hash)) {
            return;
        }
        if call.method == "state_getReadProof" {
            value["proof"] = json!(forged.proof.iter().map(|n| hex(n)).collect::<Vec<_>>());
        } else if call.method == "chain_getBlock" {
            value["block"]["extrinsics"] =
                json!(forged.extrinsics.iter().map(|e| hex(e)).collect::<Vec<_>>());
        }
    }));
    rig.resume(&Chain::new(200), mark.as_ref(), &[1, 200]);
    rig.run(&mut archive, 60);
    let held = rig.block(150);
    assert!(
        held.is_none() || held == Some(logged(&archive.chain, 150)),
        "{held:?}"
    );
}

/// How many blocks' headers were asked twice after a restart, under the seal `mark` picks, following two steps.
fn asked_again(sealed_after: Option<usize>) -> usize {
    let (mut rig, mut archive) = gap(200);
    let mut marks = Vec::new();
    for _ in 0..2 {
        assert!(matches!(rig.step(&mut archive), Step::Progress));
        marks.push(rig.mark());
    }
    let mark = sealed_after.and_then(|step| marks[step - 1].clone());
    rig.resume(&Chain::new(200), mark.as_ref(), &[1, 200]);
    assert!(rig.run(&mut archive, 200));
    assert_eq!(rig.joined(1..=200).len(), 200);
    archive.repeated("chain_getHeader").len()
}

// verifies: DEC-28
#[test]
fn entries_written_after_the_seal_are_cut_off_and_asked_for_again() {
    assert_eq!(asked_again(Some(1)), 64);
}

// verifies: DEC-28
#[test]
fn without_a_seal_the_headers_file_is_removed_and_pass_one_starts_again() {
    // The two steps' 128 headers and the top's own.
    assert_eq!(asked_again(None), 129);
}

// verifies: DEC-28
#[test]
fn a_headers_file_whose_first_block_is_not_the_logs_is_removed() {
    let (mut rig, mut archive) = gap(200);
    assert!(matches!(rig.step(&mut archive), Step::Progress));
    let (entries, digest) = rewrite(&rig.gap_files()[0], 0, |entry| entry[8] ^= 1);
    let mut mark = rig.mark().unwrap();
    // Even under a seal of the file as it is.
    mark.gap = Some(GapMark {
        top: 200,
        entries,
        digest,
    });
    rig.resume(&Chain::new(200), Some(&mark), &[1, 200]);
    assert!(rig.run(&mut archive, 200));
    assert_eq!(rig.joined(1..=200).len(), 200);
}

// The pace, through the filler's steps.

// verifies: DEC-28
#[test]
fn after_five_slow_answers_nothing_is_sent_until_thirty_seconds_after_the_fifth() {
    let (mut rig, mut archive) = gap(200);
    archive.took = Duration::from_millis(1100);
    assert!(rig.run(&mut archive, 12) || rig.filler.in_flight() == 1);
    let answers: Vec<usize> = (0..archive.events.len())
        .filter(|&i| !archive.events[i].0)
        .collect();
    let (fifth, at) = (answers[4], archive.events[answers[4]].1);
    let early = archive.events[fifth..]
        .iter()
        .filter(|(sent, when)| *sent && *when < at + Duration::from_secs(30))
        .count();
    assert_eq!(early, 0, "calls sent within the pause");
}

// verifies: DEC-28
#[test]
fn the_wait_after_a_failure_is_counted_from_when_it_failed() {
    let (mut rig, mut archive) = gap(20);
    archive.took = Duration::from_secs(50);
    archive.down = true;
    rig.run(&mut archive, 4);
    let failed = archive.events.iter().find(|(sent, _)| !sent).unwrap().1;
    let again = archive
        .events
        .iter()
        .filter(|(sent, _)| *sent)
        .nth(1)
        .unwrap()
        .1;
    assert!(
        again >= failed + Duration::from_secs(60),
        "asked again {:?} after",
        again - failed
    );
}

// verifies: DEC-28
#[test]
fn a_hundred_fast_errors_do_not_raise_the_requests_in_flight() {
    let (mut rig, mut archive) = gap(200);
    archive.took = Duration::from_millis(1100);
    rig.run(&mut archive, 3);
    assert_eq!(rig.filler.in_flight(), 1);
    archive.took = Duration::from_millis(50);
    archive.down = true;
    let failures = |a: &Source| a.events.iter().filter(|(sent, _)| !sent).count();
    let before = failures(&archive);
    rig.run(&mut archive, 400);
    assert!(failures(&archive) - before >= 100);
    assert_eq!(rig.filler.in_flight(), 1);
}

// verifies: DEC-28
#[test]
fn a_call_the_host_refuses_for_now_skips_no_block_and_changes_no_source() {
    for why in ["limit_reached", "reader_behind"] {
        let (mut rig, mut archive) = gap(100);
        archive.sources = 2;
        // Bodies among them: well into the second kind of call and the third.
        archive.refused = Some((150, 20, why));
        assert!(rig.run(&mut archive, 400), "{why}");
        let notes = rig.filler.take_notes();
        assert!(
            !notes
                .iter()
                .any(|n| n.contains("not filled") || n.contains("not read")),
            "{why}: {notes:?}"
        );
        assert_eq!(archive.source, 0, "{why}");
        assert_eq!(rig.joined(1..=100).len(), 100, "{why}");
    }
}

/// A chain of `head` blocks that all need their body, and a source that takes over a second for every answer.
fn slow_bodies(head: u64) -> (Chain, Source) {
    let chain = || Chain::with(head, |_| Content::Signed, |_| SPEC, |_| 0);
    let mut archive = Source::new(chain());
    archive.took = Duration::from_millis(1100);
    (chain(), archive)
}

/// Runs `rig` with one request in flight to the end, and checks blocks 1 to `head` are joined and no proof was asked
/// twice.
fn filled_under_the_pause(rig: &mut Rig, archive: &mut Source, head: u64) {
    rig.filler = Filler::new(layouts(), 1);
    let done = rig.run(archive, 300);
    let joined = rig.joined(1..=head);
    assert!(done && joined.len() as u64 == head, "joined {joined:?}");
    assert_eq!(archive.repeated("state_getReadProof"), Vec::<String>::new());
}

// verifies: DEC-28
#[test]
fn a_source_slow_at_every_answer_still_fills_a_gap_of_blocks_that_need_bodies() {
    let (chain, mut archive) = slow_bodies(32);
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 32]);
    filled_under_the_pause(&mut rig, &mut archive, 32);
}

// verifies: DEC-28
#[test]
fn a_source_slow_at_every_answer_still_proves_held_blocks_that_need_bodies() {
    let (chain, mut archive) = slow_bodies(31);
    let mut rig = Rig::new();
    rig.hold(&chain, 1..=31);
    rig.restart();
    rig.hold(&chain, [31]);
    filled_under_the_pause(&mut rig, &mut archive, 31);
}

/// The requests in flight after a source that gives every call `no_answer`, each after `took`.
fn in_flight_after_no_answer(took: Duration) -> usize {
    let (mut rig, mut archive) = gap(200);
    archive.took = took;
    archive.refused = Some((0, usize::MAX, "no_answer"));
    rig.run(&mut archive, 20);
    assert!(archive.events.len() >= 10, "five calls at least");
    rig.filler.in_flight()
}

// verifies: DEC-28
#[test]
fn a_call_that_times_out_counts_as_a_slow_answer() {
    assert_eq!(in_flight_after_no_answer(Duration::from_millis(1100)), 1);
}

// verifies: DEC-28
#[test]
fn a_call_refused_at_once_counts_neither_way() {
    assert_eq!(in_flight_after_no_answer(Duration::from_millis(50)), 8);
}

// A step that takes up again what another gap has since filled the checked blocks behind.

/// Reads below block 20 with one bad answer for block `bad`, then a second gap above it up to `head` (the filler
/// takes the higher one first), and then the first again. The number of reads that failed.
fn failures_coming_back(
    rig: &mut Rig,
    chain: &Chain,
    method: &'static str,
    bad: u64,
    head: u64,
) -> usize {
    rig.filler = Filler::new(layouts(), 1);
    let mut archive = Source::new(Chain::new(110));
    let hash = chain.at(bad).hash.clone();
    let failed = Arc::new(AtomicBool::new(false));
    let once = failed.clone();
    archive.tamper = Some(Box::new(move |call, value| {
        let about = call.params.as_array().and_then(|p| p.last()).cloned();
        if call.method == method && about == Some(json!(hash)) && !once.swap(true, Ordering::SeqCst)
        {
            *value = Value::Null;
        }
    }));
    while !failed.load(Ordering::SeqCst) {
        assert!(matches!(rig.step(&mut archive), Step::Progress));
    }
    rig.hold(chain, [head]);
    assert!(rig.run(&mut archive, 500), "head {head}");
    assert_eq!(rig.joined(1..=head).len() as u64, head, "head {head}");
    let notes = rig.filler.take_notes();
    notes.iter().filter(|n| n.contains("not read")).count()
}

// verifies: DEC-28
#[test]
fn a_gap_taken_up_again_reads_its_proofs_past_the_ones_that_gave_way() {
    let chain = Chain::new(110);
    let failed: Vec<(u64, usize)> = (70..=90)
        .map(|head| {
            let mut rig = Rig::new();
            rig.hold(&chain, [1, 20]);
            let n = failures_coming_back(&mut rig, &chain, "state_getReadProof", 3, head);
            (head, n)
        })
        .filter(|(_, n)| *n != 1)
        .collect();
    assert_eq!(failed, [], "(head, reads failed): only the bad answer's");
}

// verifies: DEC-28
#[test]
fn held_blocks_taken_up_again_are_proven_past_the_ones_that_gave_way() {
    let chain = Chain::new(110);
    let failed: Vec<(u64, usize)> = (70..=90)
        .map(|head| {
            let mut rig = Rig::new();
            rig.hold(&chain, 1..=20);
            rig.restart();
            rig.hold(&chain, [20]);
            let n = failures_coming_back(&mut rig, &chain, "chain_getHeader", 18, head);
            (head, n)
        })
        .filter(|(_, n)| *n != 1)
        .collect();
    assert_eq!(failed, [], "(head, reads failed): only the bad answer's");
}

// verifies: DEC-28
#[test]
fn a_restart_midway_resumes_pass_one_from_its_file_and_asks_no_header_twice() {
    let (mut rig, mut archive) = gap(200);
    for _ in 0..3 {
        assert!(matches!(rig.step(&mut archive), Step::Progress));
    }
    assert_eq!(rig.gap_files().len(), 1);
    assert!(!Log::exists(&{
        let only = Dir::new();
        std::fs::copy(&rig.gap_files()[0], only.0.join("gap-199.hashes")).unwrap();
        only.0.clone()
    }));
    let mark = rig.mark();
    rig.resume(&Chain::new(200), mark.as_ref(), &[1, 200]);
    assert!(rig.run(&mut archive, 200));
    assert_eq!(rig.joined(1..=200).len(), 200);
    assert_eq!(archive.repeated("chain_getHeader"), Vec::<String>::new());
    assert!(rig.gap_files().is_empty(), "removed once filled");
}

// verifies: DEC-28
#[test]
fn pass_two_refuses_a_body_or_a_proof_that_does_not_match_the_roots_pass_one_kept() {
    for method in ["chain_getBlock", "state_getReadProof"] {
        let (mut rig, mut archive) = gap(6);
        let (bad, other) = (
            archive.chain.at(4).hash.clone(),
            archive.chain.at(2).clone(),
        );
        archive.tamper = Some(Box::new(move |call, value| {
            let about = call.params.as_array().and_then(|p| p.last()).cloned();
            if call.method == method && about == Some(json!(bad)) {
                // Another block's, true of that block.
                if method == "chain_getBlock" {
                    value["block"]["extrinsics"] =
                        json!(other.extrinsics.iter().map(|e| hex(e)).collect::<Vec<_>>());
                } else {
                    value["proof"] = json!(other.proof.iter().map(|n| hex(n)).collect::<Vec<_>>());
                }
            }
        }));
        rig.run(&mut archive, 30);
        // A block with no body is left out alone. Block 3's record holds the runtime its child ran: it waits on block
        // 4's proof.
        let read: &[u64] = if method == "chain_getBlock" {
            &[1, 2, 3, 5, 6]
        } else {
            &[1, 2, 6]
        };
        assert_eq!(rig.joined(1..=6), read, "{method}");
    }
}

// verifies: DEC-28
#[test]
fn pass_one_meeting_a_held_block_reads_nothing_below_it_again() {
    let chain = Chain::new(20);
    let mut rig = Rig::new();
    rig.hold(&chain, (1..=10).chain([20]));
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100));
    assert_eq!(rig.joined(1..=20).len(), 20);
    for n in 1..=9 {
        let hash = Value::String(archive.chain.at(n).hash.clone()).to_string();
        for method in ["chain_getHeader", "state_getReadProof", "chain_getBlock"] {
            assert!(
                !archive.asked.contains_key(&(method, hash.clone())),
                "{method} of block {n}"
            );
        }
    }
}

// verifies: DEC-28
#[test]
fn ten_thousand_blocks_fill_with_none_read_twice_and_at_most_eight_requests_in_flight() {
    let (mut rig, mut archive) = gap(10_000);
    assert!(rig.run(&mut archive, 10_000));
    assert_eq!(rig.joined(1..=10_000).len(), 10_000);
    assert!(archive.widest <= 8, "{}", archive.widest);
    assert!(archive.widest > 1, "{}", archive.widest);
    for method in ["chain_getHeader", "state_getReadProof", "chain_getBlock"] {
        assert_eq!(archive.repeated(method), Vec::<String>::new(), "{method}");
    }
}

// verifies: DEC-28
#[test]
fn a_fork_under_the_gap_stops_the_reader() {
    let ours = Chain::new(12);
    // The source's chain forks from ours at block 4, below the held block 5.
    let theirs = Chain::with(12, usual, |_| SPEC, |n| u8::from(n >= 4));
    let mut rig = Rig::new();
    rig.hold(&ours, 1..=5);
    let mut log = rig.log.lock().unwrap();
    log.append(&logged(&theirs, 12)).unwrap();
    drop(log);
    let mut archive = Source::new(theirs);
    let stopped = (0..50).find_map(|_| match rig.step(&mut archive) {
        Step::Stopped(fault) => Some(fault),
        _ => None,
    });
    assert_eq!(
        stopped.as_ref().and_then(Fault::label),
        Some("log_not_on_chain")
    );
}

// verifies: DEC-28
#[test]
fn five_slow_answers_drop_to_one_request_and_twenty_fast_ones_climb_a_step() {
    let mut pacer = Pacer::new(8);
    let now = Instant::now();
    for _ in 0..4 {
        pacer.record(Duration::from_millis(1100), now);
    }
    assert_eq!(pacer.limit(), 8, "four slow answers");
    pacer.record(Duration::from_millis(1100), now);
    assert_eq!(pacer.limit(), 1);
    assert_eq!(pacer.paused(now), Some(Duration::from_secs(30)));
    assert_eq!(pacer.paused(now + Duration::from_secs(31)), None);
    for _ in 0..19 {
        pacer.record(Duration::from_millis(100), now);
    }
    assert_eq!(pacer.limit(), 1);
    pacer.record(Duration::from_millis(100), now);
    assert_eq!(pacer.limit(), 2);
    // A slow answer between them starts the count again.
    for _ in 0..19 {
        pacer.record(Duration::from_millis(100), now);
    }
    pacer.record(Duration::from_millis(700), now);
    pacer.record(Duration::from_millis(100), now);
    assert_eq!(pacer.limit(), 2);
}

// Held blocks not joined.

// verifies: DEC-28
#[test]
fn a_log_with_no_seal_is_proven_newest_first_and_no_headers_file_is_written() {
    let chain = Chain::new(200);
    let mut rig = Rig::new();
    rig.hold(&chain, 1..=200);
    rig.restart();
    rig.hold(&chain, [200]);
    let mut archive = Source::new(chain);
    assert!(matches!(rig.step(&mut archive), Step::Progress));
    let first = rig.joined(1..=200);
    assert!(first.len() > 1 && first.len() < 200, "{first:?}");
    let lowest = first[0];
    assert_eq!(first, (lowest..=200).collect::<Vec<_>>(), "newest first");
    assert!(rig.block(lowest - 1).is_none());
    assert!(rig.gap_files().is_empty());
    // A restart halfway goes on from the lowest joined block.
    let mark = rig.log.lock().unwrap().mark().unwrap();
    rig.restart();
    assert!(rig.log.lock().unwrap().trust(Some(&mark)));
    assert_eq!(rig.joined(1..=200), (lowest..=200).collect::<Vec<_>>());
    let asked = archive.of("chain_getHeader");
    assert!(rig.run(&mut archive, 100));
    assert_eq!(rig.joined(1..=200).len(), 200);
    assert!(archive.of("chain_getHeader") - asked <= lowest as u32);
}

// verifies: DEC-28
#[test]
fn a_held_block_beyond_a_break_with_other_contents_is_read_again_and_stops_the_reader() {
    let chain = Chain::new(8);
    let mut rig = Rig::new();
    rig.hold(&chain, 1..=3);
    // Block 4's record says another amount than the chain.
    let mut wrong = logged(&chain, 4);
    wrong.transfers[0].position += 1;
    rig.log.lock().unwrap().append(&wrong).unwrap();
    rig.restart();
    rig.hold(&chain, [8]);
    let mut archive = Source::new(chain);
    let stopped = (0..50).find_map(|_| match rig.step(&mut archive) {
        Step::Stopped(fault) => Some(fault),
        _ => None,
    });
    assert_eq!(
        stopped.as_ref().and_then(Fault::label),
        Some("log_conflict")
    );
    assert!(!rig.log.lock().unwrap().is_joined(4), "never joined");
}

// verifies: DEC-28
#[test]
fn a_sealed_block_is_not_read_again() {
    let chain = Chain::new(12);
    let mut rig = Rig::new();
    rig.hold(&chain, 1..=8);
    let mark = rig.log.lock().unwrap().mark().unwrap();
    rig.restart();
    assert!(rig.log.lock().unwrap().trust(Some(&mark)));
    rig.hold(&chain, [12]);
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100));
    assert_eq!(rig.joined(1..=12).len(), 12);
    for n in 1..=7 {
        let hash = Value::String(archive.chain.at(n).hash.clone()).to_string();
        assert!(
            !archive.asked.contains_key(&("chain_getHeader", hash)),
            "{n}"
        );
    }
}

// verifies: DEC-28
#[test]
fn a_held_stretch_then_a_gap_then_a_held_stretch_are_one_pass_two_passes_one_pass() {
    let chain = Chain::new(40);
    let mut rig = Rig::new();
    rig.hold(&chain, (2..=10).chain(25..=35));
    rig.restart();
    rig.hold(&chain, [40]);
    rig.log.lock().unwrap().set_floor(2).unwrap();
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 300));
    assert_eq!(rig.joined(2..=40), (2..=40).collect::<Vec<_>>());
    for method in ["chain_getHeader", "state_getReadProof", "chain_getBlock"] {
        assert_eq!(archive.repeated(method), Vec::<String>::new(), "{method}");
    }
}

// verifies: DEC-28
#[test]
fn a_mandatory_extrinsic_of_an_unknown_version_is_no_conflict_the_body_is_fetched_first() {
    // The record holds it, as the walk keeps it; the events alone, with no transfer, would not.
    let chain = Chain::with(
        6,
        |n| {
            if n == 3 {
                Content::UnknownMandatory
            } else {
                usual(n)
            }
        },
        |_| SPEC,
        |_| 0,
    );
    let mut rig = Rig::new();
    rig.hold(&chain, 1..=6);
    assert_eq!(logged(&chain, 3).extrinsics.len(), 1);
    rig.restart();
    rig.hold(&chain, [6]);
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100), "no conflict");
    assert_eq!(rig.joined(1..=6).len(), 6);
    let hash = Value::String(archive.chain.at(3).hash.clone()).to_string();
    assert_eq!(archive.asked.get(&("chain_getBlock", hash)), Some(&1));
}

// verifies: DEC-28
#[test]
fn an_unknown_version_in_a_filled_block_does_not_conflict_when_the_walk_reads_it_with_its_body() {
    let chain = Chain::with(
        6,
        |n| {
            if n == 3 {
                Content::UnknownMandatory
            } else {
                usual(n)
            }
        },
        |_| SPEC,
        |_| 0,
    );
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 6]);
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100));
    assert_eq!(rig.joined(1..=6).len(), 6, "filled first");
    rig.restart();
    rig.log
        .lock()
        .unwrap()
        .append(&logged(&archive.chain, 3))
        .expect("no conflict");
}

/// The log PR 1 wrote over the synthetic chain, whose block 5 has a mandatory extrinsic of an unknown version and
/// block 7 a mandatory one with a transfer.
fn fixture_chain() -> Chain {
    Chain::with(
        12,
        |n| match n {
            0 => Content::Inherent,
            5 => Content::UnknownMandatory,
            7 => Content::MandatoryTransfer,
            n => usual(n),
        },
        |_| SPEC,
        |_| 0,
    )
}

const FIXTURE: &[u8] = include_bytes!("fixtures/log-format1/blocks-00000000.log");

// verifies: DEC-28
#[test]
fn a_log_the_first_format_wrote_reads_whole_and_verifies_equal() {
    let dir = Dir::new();
    std::fs::write(dir.0.join("blocks-00000000.log"), FIXTURE).unwrap();
    let chain = fixture_chain();
    let log = Log::open(&dir.0).unwrap();
    assert_eq!(log.runs(), [(1, 12)], "read, not set aside");
    for n in 1..=12 {
        assert_eq!(log.block(n).unwrap(), Some(logged(&chain, n)), "block {n}");
    }
    let mut rig = Rig {
        log: Mutex::new(log),
        dir,
        filler: Filler::new(layouts(), 8),
        now: Instant::now(),
    };
    rig.hold(&chain, [12]);
    let mut archive = Source::new(chain);
    assert!(rig.run(&mut archive, 100), "no block differs");
    assert_eq!(rig.joined(1..=12).len(), 12, "block for block");
}

// Upgrade blocks.

/// A held log of blocks 1 to 6 whose block 4 applied an upgrade: its record says what the new layout made of it.
fn upgraded(differ_at: u64) -> (Rig, Source) {
    let lru = |n| if n <= 4 { PREVIOUS } else { SPEC };
    let chain = Chain::with(6, usual, lru, |_| 0);
    let mut rig = Rig::new();
    for n in 1..=6 {
        let mut block = logged(&chain, n);
        if n == differ_at {
            assert!(!block.extrinsics.is_empty());
            block.extrinsics.clear();
        }
        rig.log.lock().unwrap().append(&block).unwrap();
    }
    rig.restart();
    rig.hold(&chain, [6]);
    (rig, Source::new(chain))
}

// verifies: DEC-28
#[test]
fn a_difference_at_an_upgrade_block_stops_the_reader_like_any_other() {
    let (mut rig, mut archive) = upgraded(4);
    let stopped = (0..50).find_map(|_| match rig.step(&mut archive) {
        Step::Stopped(fault) => Some(fault),
        _ => None,
    });
    assert_eq!(
        stopped.as_ref().and_then(Fault::label),
        Some("log_conflict")
    );
}

// verifies: DEC-28
#[test]
fn the_same_difference_at_any_other_block_stops_the_reader() {
    let (mut rig, mut archive) = upgraded(5);
    let stopped = (0..50).find_map(|_| match rig.step(&mut archive) {
        Step::Stopped(fault) => Some(fault),
        _ => None,
    });
    assert_eq!(
        stopped.as_ref().and_then(Fault::label),
        Some("log_conflict")
    );
}

// A record's time.

// verifies: DEC-28
#[test]
fn a_held_block_with_another_time_stops_the_reader_and_is_not_joined() {
    let chain = Chain::new(6);
    let mut rig = Rig::new();
    rig.hold(&chain, [1, 2]);
    let mut wrong = logged(&chain, 3);
    wrong.time_ms += 1;
    rig.log.lock().unwrap().append(&wrong).unwrap();
    rig.hold(&chain, 4..=6);
    rig.restart();
    rig.hold(&chain, [6]);
    let mut archive = Source::new(chain);
    let stopped = (0..50).find_map(|_| match rig.step(&mut archive) {
        Step::Stopped(fault) => Some(fault),
        _ => None,
    });
    assert_eq!(
        stopped.as_ref().and_then(Fault::label),
        Some("log_conflict")
    );
    assert!(!rig.log.lock().unwrap().is_joined(3), "never joined");
}

// verifies: DEC-28
#[test]
fn a_record_made_from_events_alone_conflicts_on_its_time_alone() {
    let content = |n| {
        if n == 3 {
            Content::UnknownMandatory
        } else {
            usual(n)
        }
    };
    let chain = Chain::with(4, content, |_| SPEC, |_| 0);
    let with_body = logged(&chain, 3);
    assert_eq!(with_body.extrinsics.len(), 1);
    // What the events alone give: no extrinsic of the mandatory class the body alone shows.
    let mut from_events = with_body.clone();
    from_events.extrinsics.clear();
    let read_again = |held: &Logged| {
        let dir = Dir::new();
        let mut log = Log::open(&dir.0).unwrap();
        log.append(held).unwrap();
        log.append(&with_body).map_err(|fault| fault.label())
    };
    assert_eq!(read_again(&from_events), Ok(()), "the same time");
    from_events.time_ms += 1;
    assert_eq!(read_again(&from_events), Err(Some("log_conflict")));
}

// The runtime a record names.

/// The chain of blocks 1 to 6 whose block 4 applied an upgrade, and whose block 2 installed a runtime the next block
/// does not yet run, and a log of it whose record of block `other` names another `spec_version` than the chain.
fn named_otherwise(other: u64) -> (Chain, Dir) {
    let lru = |n| if n <= 4 { PREVIOUS } else { SPEC };
    let content = |n| match n {
        2 => Content::CodeUpdated,
        n => usual(n),
    };
    let chain = Chain::with(6, content, lru, |_| 0);
    let dir = Dir::new();
    let mut log = Log::open(&dir.0).unwrap();
    for n in 1..=6 {
        let mut block = logged(&chain, n);
        if n == other {
            block.spec_version = PREVIOUS + SPEC - block.spec_version;
        }
        log.append(&block).unwrap();
    }
    log.sync().unwrap();
    (chain, dir)
}

/// What the filler, and what the walk, make of that log: the label the reader stops with.
fn reread(other: u64) -> [Option<&'static str>; 2] {
    let (chain, dir) = named_otherwise(other);
    let mut rig = Rig::new();
    rig.dir = dir;
    rig.restart();
    rig.hold(&chain, [6]);
    let mut archive = Source::new(chain);
    let filled = (0..50).find_map(|_| match rig.step(&mut archive) {
        Step::Stopped(fault) => fault.label(),
        _ => None,
    });
    if filled.is_none() {
        assert_eq!(rig.joined(1..=6).len(), 6, "block {other}");
    }
    let (chain, dir) = named_otherwise(other);
    let mut window = Window::new(layout(), SPEC, 20, 20)
        .with_previous(layout(), PREVIOUS)
        .with_log(Log::open(&dir.0).unwrap());
    window.refresh(&mut Walk(chain, 6)).unwrap();
    [filled, window.stopped().map(|(label, _)| label)]
}

// verifies: DEC-28
#[test]
fn a_record_may_name_another_runtime_at_a_block_that_installs_one() {
    // Block 4, whose child another runtime ran than the block itself, and block 2, by its event.
    for block in [4, 2] {
        assert_eq!(reread(block), [None, None], "block {block}");
    }
}

// verifies: DEC-28
#[test]
fn a_record_that_names_another_runtime_at_any_other_block_is_a_log_conflict() {
    for block in [3, 5] {
        assert_eq!(reread(block), [Some("log_conflict"); 2], "block {block}");
    }
}

// The walk.

/// A node over a synthetic chain.
struct Walk(Chain, u64);

impl Node for Walk {
    fn genesis_hash(&mut self) -> Result<String, String> {
        Err("no".to_owned())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Err("no".to_owned())
    }
    fn database(&mut self) -> Result<String, String> {
        Err("no".to_owned())
    }
    fn finalized_head(&mut self) -> Result<String, String> {
        Ok(self.0.at(self.1).hash.clone())
    }
    fn spec_version(&mut self, hash: &str) -> Result<u32, String> {
        Ok(self.0.spec_after(self.0.find(hash).unwrap().number))
    }
    fn block(&mut self, hash: &str) -> Result<Block, String> {
        let b = self.0.find(hash).ok_or("no such block")?;
        Ok(Block {
            number: b.number,
            parent: b.parent.clone(),
            extrinsics: b.extrinsics.clone(),
            events: b.events.clone(),
            now: b.time.clone(),
        })
    }
}

/// A node that says nothing of a block below the 200 of the window, and gives no storage but what a block carries.
struct NoUpgradeStorage(Walk);

impl Node for NoUpgradeStorage {
    fn genesis_hash(&mut self) -> Result<String, String> {
        self.0.genesis_hash()
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        self.0.metadata()
    }
    fn database(&mut self) -> Result<String, String> {
        self.0.database()
    }
    fn finalized_head(&mut self) -> Result<String, String> {
        self.0.finalized_head()
    }
    fn spec_version(&mut self, hash: &str) -> Result<u32, String> {
        if self.0.0.find(hash).is_none_or(|b| b.number <= 100) {
            return Err("the client no longer holds that block".to_owned());
        }
        self.0.spec_version(hash)
    }
    fn block(&mut self, hash: &str) -> Result<Block, String> {
        self.0.block(hash)
    }
}

// verifies: DEC-28
#[test]
fn the_200_live_blocks_are_read_without_last_runtime_upgrade() {
    let chain = Chain::with(300, usual, |_| SPEC, |_| 0);
    let dir = Dir::new();
    let mut window = Window::new(layout(), SPEC, 200, 50).with_log(Log::open(&dir.0).unwrap());
    let mut node = NoUpgradeStorage(Walk(chain, 300));
    for _ in 0..4 {
        window.refresh(&mut node).unwrap();
    }
    assert!(window.is_full(), "{:?}", window.stopped());
    drop(window);
    let log = Log::open(&dir.0).unwrap();
    let kept = (101..=300)
        .filter(|n| log.block(*n).unwrap().is_some())
        .count();
    assert_eq!(kept, 200);
}

// verifies: DEC-28
#[test]
fn the_block_that_applies_an_upgrade_is_decoded_with_the_runtime_that_ran_it() {
    // Block 4 applies the upgrade; the reader's pinned runtime is the new one, and it has no layout for the old.
    let lru = |n| if n <= 4 { PREVIOUS } else { SPEC };
    let dir = Dir::new();
    let chain = Chain::with(6, usual, lru, |_| 0);
    let mut window = Window::new(layout(), SPEC, 20, 20).with_log(Log::open(&dir.0).unwrap());
    window.refresh(&mut Walk(chain, 6)).unwrap();
    drop(window);
    let log = Log::open(&dir.0).unwrap();
    assert_eq!(
        log.runs(),
        [(5, 6)],
        "block 4 ran under a runtime the reader has no layout of"
    );
    let dir = Dir::new();
    let chain = Chain::with(6, usual, lru, |_| 0);
    let mut window = Window::new(layout(), SPEC, 20, 20)
        .with_previous(layout(), PREVIOUS)
        .with_log(Log::open(&dir.0).unwrap());
    window.refresh(&mut Walk(chain, 6)).unwrap();
    drop(window);
    let log = Log::open(&dir.0).unwrap();
    assert_eq!(log.runs(), [(0, 6)]);
    assert_eq!(log.block(4).unwrap().unwrap().spec_version, SPEC);
    assert_eq!(log.block(3).unwrap().unwrap().spec_version, PREVIOUS);
}

// verifies: DEC-28
#[test]
fn a_difference_at_an_upgrade_block_the_walk_reads_again_stops_the_reader() {
    let lru = |n| if n <= 4 { PREVIOUS } else { SPEC };
    let chain = Chain::with(6, usual, lru, |_| 0);
    let dir = Dir::new();
    {
        let mut log = Log::open(&dir.0).unwrap();
        for n in 1..=6 {
            let mut block = logged(&chain, n);
            if n == 4 {
                assert!(!block.extrinsics.is_empty());
                block.extrinsics.clear();
            }
            log.append(&block).unwrap();
        }
        log.sync().unwrap();
    }
    let mut window = Window::new(layout(), SPEC, 20, 20)
        .with_previous(layout(), PREVIOUS)
        .with_log(Log::open(&dir.0).unwrap());
    window.refresh(&mut Walk(chain, 6)).unwrap();
    let stopped = window.stopped().map(|(label, _)| label);
    assert_eq!(stopped, Some("log_conflict"));
}

// A gap's answers.

fn report_of(extrinsic: &[u8]) -> Asked {
    Asked::MovementOf {
        transaction: Id::new("core-tx").unwrap(),
        asset: Id::new("101").unwrap(),
        amount: Amount::new("1").unwrap(),
        to: None,
        from: None,
        reported: Some(PublicTransaction {
            hash: transaction_hash(extrinsic),
            log_position: None,
        }),
    }
}

fn label(answered: &Answered) -> String {
    match answered {
        Answered::Unreadable { why } => why.as_str().to_owned(),
        other => panic!("not unreadable: {other:?}"),
    }
}

/// The reader's window over a chain of 40 blocks, whose log holds block 1 and whose walk reads the five below the head:
/// blocks 2 to 35 are a gap.
fn gapped(dir: &Dir, limit: Duration) -> (Window, Walk) {
    let chain = Chain::new(40);
    let mut log = Log::open(&dir.0).unwrap();
    if log.is_empty() {
        log.append(&logged(&chain, 1)).unwrap();
    }
    let window = Window::new(layout(), SPEC, 5, 5)
        .with_gap_long(limit)
        .with_log(log);
    (window, Walk(chain, 40))
}

// verifies: DEC-28
#[test]
fn a_gap_open_past_an_hour_is_history_gap_long() {
    let dir = Dir::new();
    let (mut window, mut node) = gapped(&dir, Duration::from_secs(3600));
    let asked = report_of(&extrinsic(0x84, 10));
    assert_eq!(
        label(&window.answer(&mut node, &asked).unwrap()),
        "history_unavailable"
    );
    drop(window);
    // A gap first seen an hour and more ago, kept across a restart.
    let seen = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let file = dir.0.join("gap.since");
    assert!(file.exists(), "kept in the directory");
    std::fs::write(&file, (seen - 3700).to_string()).unwrap();
    let (mut window, mut node) = gapped(&dir, Duration::from_secs(3600));
    assert_eq!(
        label(&window.answer(&mut node, &asked).unwrap()),
        "history_gap_long"
    );
    let status = Asked::MovementStatus {
        movement: Id::new("10-1-1").unwrap(),
    };
    assert_eq!(
        label(&window.answer(&mut node, &status).unwrap()),
        "history_gap_long"
    );
}

// verifies: DEC-28
#[test]
fn history_unavailable_answers_by_itself_when_the_source_returns() {
    let dir = Dir::new();
    let (mut window, mut node) = gapped(&dir, Duration::from_secs(3600));
    let asked = report_of(&extrinsic(0x84, 10));
    assert_eq!(
        label(&window.answer(&mut node, &asked).unwrap()),
        "history_unavailable"
    );
    let log = window.shared_log().expect("a log");
    let mut filler = Filler::new(window.layouts(), 8);
    let mut archive = Source::new(Chain::new(40));
    archive.down = true;
    let mut now = Instant::now();
    for _ in 0..3 {
        if let Step::Wait(d) = filler.step(&log, &mut archive, now) {
            now += d;
        }
    }
    assert_eq!(
        label(&window.answer(&mut node, &asked).unwrap()),
        "history_unavailable"
    );
    archive.down = false;
    now += Duration::from_secs(700);
    for _ in 0..100 {
        match filler.step(&log, &mut archive, now) {
            Step::Wait(d) => now += d,
            Step::Idle => break,
            Step::Stopped(fault) => panic!("{fault}"),
            Step::Progress => {}
        }
    }
    let answered = window.answer(&mut node, &asked).unwrap();
    assert!(
        matches!(&answered, Answered::MovementOf { movement: Some(t), .. } if t.id.as_str() == "10-1-1"),
        "{answered:?}"
    );
}

// The archive over the host's link.

#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Wire {
    /// The history calls written, once there are `n`: each call's number, endpoint and body.
    fn calls(&self, n: usize) -> Vec<(u64, String, Value)> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let bytes = self.0.lock().unwrap().clone();
            let mut input = std::io::Cursor::new(bytes);
            let mut out = Vec::new();
            while let Ok(Some(frame)) = read_frame(&mut input, 1 << 20) {
                if let Ok(FromReader::History {
                    call,
                    endpoint,
                    body,
                }) = serde_json::from_slice(&frame)
                {
                    out.push((call, endpoint, serde_json::from_str(&body).unwrap()));
                }
            }
            if out.len() >= n {
                return out;
            }
            assert!(Instant::now() < until, "{} of {n} calls", out.len());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

// verifies: DEC-28
#[test]
fn the_archive_over_the_link_gives_each_call_its_own_result_and_turns_to_another_source() {
    let wire = Wire::default();
    let link = Link::new(wire.clone());
    let mut archive = LinkArchive::new(link.clone(), vec!["https://a".into(), "https://b".into()]);
    assert_eq!(archive.sources(), 2);
    let calls = [
        Call {
            method: "chain_getHeader",
            params: json!(["0x01"]),
        },
        Call {
            method: "chain_getBlock",
            params: json!(["0x02"]),
        },
    ];
    let (questions, _asked) = std::sync::mpsc::channel();
    let answering = {
        let (link, wire) = (link.clone(), wire.clone());
        std::thread::spawn(move || {
            let sent = wire.calls(2);
            // Answered in the other order.
            for (call, _, body) in sent.iter().rev() {
                let result = if body["method"] == "chain_getHeader" {
                    HistoryResult::Answered {
                        body: r#"{"jsonrpc":"2.0","id":1,"result":"header"}"#.into(),
                    }
                } else {
                    HistoryResult::Answered {
                        body: r#"{"jsonrpc":"2.0","id":1,"error":{"code":1}}"#.into(),
                    }
                };
                link.handle(
                    ToReader::History {
                        call: *call,
                        result,
                    },
                    &questions,
                );
            }
            sent
        })
    };
    let replies = archive.request(&calls);
    let sent = answering.join().unwrap();
    assert!(sent.iter().all(|(_, endpoint, _)| endpoint == "https://a"));
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].result, Ok(json!("header")));
    assert!(replies[1].result.is_err());
    archive.distrust();
    let (questions, _asked) = std::sync::mpsc::channel();
    let answering = {
        let (link, wire) = (link.clone(), wire.clone());
        std::thread::spawn(move || {
            let sent = wire.calls(3);
            link.handle(
                ToReader::History {
                    call: sent[2].0,
                    result: HistoryResult::Unreadable {
                        why: "no_answer".into(),
                    },
                },
                &questions,
            );
            sent
        })
    };
    let replies = archive.request(&calls[..1]);
    assert_eq!(answering.join().unwrap()[2].1, "https://b");
    assert_eq!(replies[0].result, Err("no_answer".to_owned()));
    // Of two calls in flight, the one answered first is given first.
    let (questions, _asked) = std::sync::mpsc::channel();
    archive.send(7, &calls[0]);
    archive.send(8, &calls[1]);
    let sent = wire.calls(5);
    link.handle(
        ToReader::History {
            call: sent[4].0,
            result: HistoryResult::Unreadable {
                why: "no_answer".into(),
            },
        },
        &questions,
    );
    assert_eq!(archive.next().map(|(id, _)| id), Some(8));
    link.handle(
        ToReader::History {
            call: sent[3].0,
            result: HistoryResult::Unreadable {
                why: "no_answer".into(),
            },
        },
        &questions,
    );
    assert_eq!(archive.next().map(|(id, _)| id), Some(7));
    assert!(archive.next().is_none());
    link.shut();
    assert!(
        archive.request(&calls[..1])[0].result.is_err(),
        "a closed wire"
    );
}

/// Blocks a second the filler fills, with the real checks of each header, body and proof: against an archive that
/// answers at once (the cost of the checks and the log) and one that takes 250 ms for each call. The
/// synthetic blocks are small, so a real chain's bodies and proofs cost more to fetch and hash. Run with
/// `cargo test --release --test gap -- --ignored --nocapture`.
// verifies: DEC-28
#[test]
#[ignore = "a measurement, not a check"]
fn measure_the_filling_rate() {
    for (blocks, latency) in [(10_000, 0), (400, 250)] {
        let (mut rig, mut archive) = gap(blocks);
        archive.latency = Duration::from_millis(latency);
        let began = Instant::now();
        assert!(rig.run(&mut archive, 10_000));
        let took = began.elapsed().as_secs_f64();
        assert_eq!(rig.joined(1..=blocks).len() as u64, blocks);
        println!(
            "{blocks} blocks, {latency} ms a call: {took:.1} s, {:.1} blocks/s, {} header, {} proof, {} body calls",
            (blocks - 2) as f64 / took,
            archive.of("chain_getHeader"),
            archive.of("state_getReadProof"),
            archive.of("chain_getBlock"),
        );
    }
}

// verifies: DEC-28
#[test]
fn a_fault_the_filler_meets_stops_the_reader_and_the_gap_is_said_while_it_is_open() {
    let dir = Dir::new();
    let (mut window, mut node) = gapped(&dir, Duration::from_secs(3600));
    let asked = report_of(&extrinsic(0x84, 10));
    window.answer(&mut node, &asked).unwrap();
    let line = window.gap_line().expect("a gap is open");
    assert!(
        line.starts_with("history gap open: blocks 2..35, for "),
        "{line}"
    );
    // The source's chain is another than the one the held blocks are on.
    let log = window.shared_log().expect("a log");
    log.lock().unwrap().fail(Fault::NotOnChain(1));
    assert_eq!(
        label(&window.answer(&mut node, &asked).unwrap()),
        "log_not_on_chain"
    );
    assert!(window.stopped().is_some());
}
