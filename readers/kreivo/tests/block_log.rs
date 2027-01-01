//! The reader's log of the finalised blocks it read (`DEC-28`): what it read is answered from after it leaves the
//! window and after a restart, and what it does not hold is said to be unread. The reader is served whole, over a fake
//! chain and a scratch state directory.

mod common;

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use parity_scale_codec::{Compact, Decode, Encode};
use rutent_contracts::provider_role::{NoDetail, PublicTransaction};
use rutent_contracts::reader::{
    Answered, Asked, ChainHash, DispatchErrorBytes, GenesisHash, LightClientSources,
    NetworkIdentity, Outcome, ReadTransfer, ReaderAnswer, ReaderQuestion, Reading, RequestId,
    RpcEndpoint, Standing, TrustRule,
};
use rutent_contracts::router_api::{Amount, Id, Timestamp, Version};
use rutent_reader_host::config::LightClientRule;
use rutent_reader_host::wire::{FromReader, HistoryResult, ToReader, read_frame, write_frame};
use rutent_reader_kreivo::blocklog::{
    Class, Extrinsic, ExtrinsicKind, GapMark, Log, Logged, Mark, RETAIN,
};
use rutent_reader_kreivo::client::TIME_KEY;
use rutent_reader_kreivo::events::Layout;
use rutent_reader_kreivo::events::transaction_hash;
use rutent_reader_kreivo::filler::{EVENTS_KEY, UPGRADE_KEY};
use rutent_reader_kreivo::movement::{Kind, Transfer, movement_id};
use rutent_reader_kreivo::pins;
use rutent_reader_kreivo::read::Chain as Window;
use rutent_reader_kreivo::serve::{Previous, Settings, serve, serve_with_previous};
use rutent_reader_kreivo::startup::{Block, Node};
use rutent_reader_kreivo::state::{STATE_FILE, Sealer, log_mark, save_marked};
use smoldot::trie::proof_decode::{Config, decode_and_verify_proof};

const METADATA: &[u8] = include_bytes!("fixtures/kreivo-metadata-41816076.scale");

/// The runtime before the pinned one.
const PREVIOUS_SPEC: u32 = 134;

/// A stand-in for the previous layout's pin: the fixture's bytes, named as the runtime before.
const STAND_IN: Previous<'static> = Previous {
    pin: "c964f3521dee9e1140ac3bbc6d79a9a3214080b08c99c4d9e5cfdb08b74c9778 429322 134 14",
    metadata: METADATA,
};

// The fake chain.

/// What the fake chain is, which the test changes while the reader runs.
#[derive(Default)]
struct World {
    head: u64,
    /// From this block on the chain is another branch, whose hashes and extrinsics differ.
    fork_at: Option<u64>,
    /// Blocks whose second extrinsic moves nothing.
    quiet: HashSet<u64>,
    /// Blocks whose second extrinsic fails (and so moves nothing).
    failing: HashSet<u64>,
    /// The version byte of a block's second extrinsic, where it is not the signed one of version 4.
    versions: HashMap<u64, u8>,
    /// Blocks whose transfer comes after their two extrinsics, which move nothing.
    after: HashSet<u64>,
    /// Blocks whose second extrinsic is of the mandatory class.
    mandatory: HashSet<u64>,
    /// Blocks whose `Timestamp.Now` is not what their body sets.
    clocks: HashMap<u64, Vec<u8>>,
    /// Blocks whose second extrinsic moves twice.
    twice: HashSet<u64>,
    /// Blocks whose second extrinsic is another block's, byte for byte.
    repeats: HashMap<u64, u64>,
    /// Every block given, in order.
    fetched: Vec<u64>,
    /// The block that applied a runtime upgrade: it and the ones below ran the previous runtime.
    upgraded_at: Option<u64>,
    /// Real blocks, which the chain then is, the last one its head.
    real: Vec<Real>,
}

#[derive(Clone)]
struct Real {
    hash: String,
    /// The `spec_version` of the code in the block's state.
    spec_version: u32,
    block: Option<Block>,
}

impl World {
    fn branch(&self, number: u64) -> u8 {
        u8::from(self.fork_at.is_some_and(|at| number >= at))
    }

    fn hash(&self, number: u64) -> String {
        format!("0x{:02x}{number:062x}", self.branch(number))
    }
}

fn account(n: u8) -> [u8; 32] {
    [n; 32]
}

fn here(asset: u32) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend(asset.encode());
    out
}

fn transferred(asset: u32, from: u8, to: u8, amount: u128) -> Vec<u8> {
    let mut out = vec![13, 2];
    out.extend(here(asset));
    out.extend(account(from));
    out.extend(account(to));
    out.extend(amount.encode());
    out
}

fn created(asset: u32, creator: u8, owner: u8) -> Vec<u8> {
    let mut out = vec![13, 0];
    out.extend(here(asset));
    out.extend(account(creator));
    out.extend(account(owner));
    out
}

fn record(extrinsic: u32, event: Vec<u8>) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend(extrinsic.encode());
    out.extend(event);
    out.extend(Compact(0u32).encode());
    out
}

/// The dispatch classes, as the runtime encodes them.
const NORMAL: u8 = 0;
const MANDATORY: u8 = 2;

/// `System.ExtrinsicSuccess` of the given class, paying its fee.
fn extrinsic_success(class: u8) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(Compact(1u64).encode());
    out.extend(Compact(1u64).encode());
    out.extend([class, 0]);
    out
}

/// `System.ExtrinsicFailed`, with `DispatchError::Other`, the normal class, paying its fee.
fn extrinsic_failed() -> Vec<u8> {
    let mut out = vec![0, 1, 0];
    out.extend(Compact(1u64).encode());
    out.extend(Compact(1u64).encode());
    out.extend([0, 0]);
    out
}

/// An extrinsic as a body carries it: its length, then its version byte, then the rest.
fn extrinsic(version: u8, number: u64, branch: u8) -> Vec<u8> {
    let mut body = vec![version, branch];
    body.extend(number.to_le_bytes());
    let mut out = Compact(body.len() as u32).encode();
    out.extend(body);
    out
}

/// The time of block `number`.
fn time_of(number: u64) -> u64 {
    1_700_000_000_000 + number * 6_000
}

/// The block's first inherent: `Timestamp.set`.
fn inherent(number: u64) -> Vec<u8> {
    let mut body = vec![0x05, 2, 0];
    body.extend(Compact(time_of(number)).encode());
    let mut out = Compact(body.len() as u32).encode();
    out.extend(body);
    out
}

fn signed(number: u64) -> Vec<u8> {
    extrinsic(0x84, number, 0)
}

fn pinned_spec() -> u32 {
    pins::parse_metadata(pins::METADATA).unwrap().spec_version
}

#[derive(Clone)]
struct Chain(Arc<Mutex<World>>);

impl Node for Chain {
    fn genesis_hash(&mut self) -> Result<String, String> {
        Ok(kreivo_genesis())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Ok(METADATA.to_vec())
    }
    fn database(&mut self) -> Result<String, String> {
        Ok(kreivo_db(&kreivo_genesis()))
    }
    fn relay_database(&mut self) -> Result<String, String> {
        Ok(relay_db_at(anchor().at + DAY - 60))
    }
    fn finalized_head(&mut self) -> Result<String, String> {
        let world = self.0.lock().unwrap();
        Ok(match world.real.last() {
            Some(real) => real.hash.clone(),
            None => world.hash(world.head),
        })
    }
    fn spec_version(&mut self, hash: &str) -> Result<u32, String> {
        if let Some(real) = self.0.lock().unwrap().real.iter().find(|r| r.hash == hash) {
            return Ok(real.spec_version);
        }
        let number = u64::from_str_radix(&hash[4..], 16).map_err(|e| e.to_string())?;
        let upgraded_at = self.0.lock().unwrap().upgraded_at;
        // The code in a block's state is the one that runs the next block.
        Ok(match upgraded_at {
            Some(at) if number < at => PREVIOUS_SPEC,
            _ => pinned_spec(),
        })
    }
    /// Block `n`: an inherent, and an extrinsic that moves `n` units of asset 101 from account 1 to account
    /// `n % 200`'s.
    fn block(&mut self, hash: &str) -> Result<Block, String> {
        let mut world = self.0.lock().unwrap();
        if !world.real.is_empty() {
            return world
                .real
                .iter()
                .find(|r| r.hash == hash)
                .and_then(|r| r.block.clone())
                .ok_or_else(|| "no such block".to_owned());
        }
        let number = u64::from_str_radix(&hash[4..], 16).map_err(|e| e.to_string())?;
        if number > world.head || world.hash(number) != hash {
            return Err("no such block".to_owned());
        }
        world.fetched.push(number);
        let mut records = vec![record(1, created(101, 1, 1))];
        if world.failing.contains(&number) {
            records.push(record(1, extrinsic_failed()));
        } else {
            if !world.quiet.contains(&number) && !world.after.contains(&number) {
                let to = (number % 200) as u8;
                records.push(record(1, transferred(101, 1, to, u128::from(number))));
            }
            if world.twice.contains(&number) {
                records.push(record(1, transferred(101, 1, 7, 1)));
            }
            let class = if world.mandatory.contains(&number) {
                MANDATORY
            } else {
                NORMAL
            };
            records.push(record(1, extrinsic_success(class)));
        }
        // The inherent's, after, so that the ids of the events above don't move.
        records.push(record(0, extrinsic_success(MANDATORY)));
        if world.after.contains(&number) {
            let to = (number % 200) as u8;
            records.push(record(2, transferred(101, 1, to, u128::from(number))));
        }
        let mut events = Compact(records.len() as u32).encode();
        events.extend(records.concat());
        let branch = world.branch(number);
        Ok(Block {
            number,
            parent: world.hash(number.wrapping_sub(1)),
            extrinsics: vec![
                inherent(number),
                extrinsic(
                    world.versions.get(&number).copied().unwrap_or(0x84),
                    world.repeats.get(&number).copied().unwrap_or(number),
                    branch,
                ),
            ],
            events,
            now: world
                .clocks
                .get(&number)
                .cloned()
                .unwrap_or_else(|| time_of(number).to_le_bytes().to_vec()),
        })
    }
}

// The reader, served.

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Feed(mpsc::Receiver<Vec<u8>>, Cursor<Vec<u8>>);

impl Read for Feed {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.1.read(out)?;
            if n > 0 {
                return Ok(n);
            }
            match self.0.recv() {
                Ok(more) => self.1 = Cursor::new(more),
                Err(_) => return Ok(0),
            }
        }
    }
}

struct Reader {
    feed: mpsc::Sender<Vec<u8>>,
    sink: Sink,
    /// How many of the reader's frames the host has dealt with.
    seen: usize,
    answers: Vec<ReaderAnswer>,
    log: Vec<String>,
    seals: usize,
    /// The history calls asked: the endpoint and the body.
    history: Vec<(String, String)>,
    served: std::thread::JoinHandle<std::io::Result<()>>,
}

static REQUEST: AtomicU64 = AtomicU64::new(1);

impl Reader {
    /// A reader started on `dir` over `chain`, which reads only when it is asked.
    fn start(dir: &Dir, chain: &Chain) -> Self {
        Self::start_with(dir, chain, |_| {})
    }

    fn start_with(dir: &Dir, chain: &Chain, adjust: impl FnOnce(&mut Settings)) -> Self {
        Self::start_under(dir, chain, None, adjust)
    }

    /// A reader whose host gives it `rule` as its light client's.
    fn start_under(
        dir: &Dir,
        chain: &Chain,
        rule: Option<LightClientRule>,
        adjust: impl FnOnce(&mut Settings),
    ) -> Self {
        Self::start_trusting(
            dir,
            chain,
            rule,
            TrustRule::LightClient(Default::default()),
            adjust,
        )
    }

    fn start_trusting(
        dir: &Dir,
        chain: &Chain,
        rule: Option<LightClientRule>,
        trust: TrustRule,
        adjust: impl FnOnce(&mut Settings),
    ) -> Self {
        Self::start_pinning(dir, chain, rule, trust, None, adjust)
    }

    /// A reader served with the previous layout's pin `previous`, the compiled one where there is none.
    fn start_pinning(
        dir: &Dir,
        chain: &Chain,
        rule: Option<LightClientRule>,
        trust: TrustRule,
        previous: Option<Previous<'static>>,
        adjust: impl FnOnce(&mut Settings),
    ) -> Self {
        let (feed, input) = mpsc::channel();
        let sink = Sink::default();
        let mut settings = Settings {
            state_dir: Some(dir.0.clone()),
            refresh_every: Duration::from_secs(3600),
            ..Settings::new(Some(anchor().at + DAY))
        };
        adjust(&mut settings);
        let served = {
            let (sink, chain) = (sink.clone(), chain.clone());
            std::thread::spawn(move || {
                let input = Feed(input, Cursor::new(Vec::new()));
                match previous {
                    None => serve(input, sink, &settings, move |_, _| Ok(chain)),
                    Some(previous) => {
                        serve_with_previous(input, sink, &settings, previous, move |_, _| Ok(chain))
                    }
                }
            })
        };
        let reader = Reader {
            feed,
            sink,
            seen: 0,
            answers: Vec::new(),
            log: Vec::new(),
            seals: 0,
            history: Vec::new(),
            served,
        };
        reader.send(&ToReader::Start {
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::GenesisHash {
                hash: GenesisHash::new(kreivo_genesis()).unwrap(),
            },
            trust,
            light_client: rule,
        });
        reader
    }

    /// Waits for a state saved from now on: two seals asked after this call, the first of which may be of a state
    /// read before it.
    fn sealed(&mut self) {
        self.pump();
        let had = self.seals;
        self.until("a save", |r| r.seals >= had + 2);
        // The state is written once its seal is answered.
        self.ask(Asked::NetworkRules(NoDetail {}));
    }

    fn said(&mut self, what: &str) -> usize {
        self.pump();
        self.log.iter().filter(|l| l.contains(what)).count()
    }

    fn send(&self, item: &ToReader) {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &serde_json::to_vec(item).unwrap()).unwrap();
        self.feed.send(bytes).unwrap();
    }

    /// Deals with the reader's new frames as its host does: seals, checks seals, keeps answers and log lines.
    fn pump(&mut self) {
        let mut cursor = Cursor::new(self.sink.0.lock().unwrap().clone());
        let mut n = 0;
        while let Ok(Some(frame)) = read_frame(&mut cursor, 1 << 24) {
            n += 1;
            if n <= self.seen {
                continue;
            }
            self.seen = n;
            match serde_json::from_slice::<FromReader>(&frame).unwrap() {
                FromReader::Seal { call, digest } => {
                    self.seals += 1;
                    let seal = Host("key").seal(&digest).unwrap();
                    self.send(&ToReader::Sealed {
                        call,
                        result: rutent_reader_host::wire::SealResult::Sealed { seal },
                    });
                }
                FromReader::CheckSeal { call, digest, seal } => {
                    self.send(&ToReader::SealChecked {
                        call,
                        holds: Host("key").check(&digest, &seal),
                    });
                }
                FromReader::Answer { answer } => {
                    self.answers.push(serde_json::from_value(answer).unwrap());
                }
                FromReader::Log { line } => self.log.push(line),
                FromReader::History {
                    call,
                    endpoint,
                    body,
                } => {
                    self.history.push((endpoint, body));
                    self.send(&ToReader::History {
                        call,
                        result: HistoryResult::Unreadable {
                            why: "no_answer".to_owned(),
                        },
                    });
                }
                _ => {}
            }
        }
    }

    fn until(&mut self, what: &str, found: impl Fn(&Self) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !found(self) {
            assert!(
                Instant::now() < until,
                "timed out waiting for {what}: {:?}",
                self.log
            );
            std::thread::sleep(Duration::from_millis(5));
            self.pump();
        }
    }

    fn ask(&mut self, asked: Asked) -> Answered {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&REQUEST.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        let had = self.answers.len();
        self.send(&ToReader::Question {
            question: ReaderQuestion {
                request: RequestId::from_random(id).unwrap(),
                reader: Id::new("kreivo-reader").unwrap(),
                network: Id::new("kreivo").unwrap(),
                deadline: Timestamp::new("2026-12-06T12:00:00Z").unwrap(),
                asked,
            },
        });
        self.until("an answer", |r| r.answers.len() > had);
        self.answers[had].answer.clone()
    }

    /// Asks until the reader has read as far as `times` refreshes take it.
    fn read(&mut self, times: usize) {
        for _ in 0..times {
            self.ask(report_of(signed(u64::MAX)));
        }
    }

    fn stop(mut self) {
        self.pump();
        drop(self.feed);
        self.served.join().unwrap().unwrap();
    }
}

fn who(n: u8) -> Id {
    Id::new(rutent_reader_kreivo::address::encode(&account(n))).unwrap()
}

fn movement_of(
    amount: u64,
    to: Option<Id>,
    from: Option<Id>,
    reported: Option<PublicTransaction>,
) -> Asked {
    Asked::MovementOf {
        transaction: Id::new("core-tx").unwrap(),
        asset: Id::new("101").unwrap(),
        amount: Amount::new(amount.to_string()).unwrap(),
        to,
        from,
        reported,
    }
}

/// The question about the transaction of `extrinsic`, for one unit or more.
fn report_of(extrinsic: Vec<u8>) -> Asked {
    movement_of(
        1,
        None,
        None,
        Some(PublicTransaction {
            hash: transaction_hash(&extrinsic),
            log_position: None,
        }),
    )
}

fn status_of(number: u64) -> Asked {
    Asked::MovementStatus {
        movement: Id::new(format!("{number}-1-1")).unwrap(),
    }
}

fn label(answered: &Answered) -> String {
    match answered {
        Answered::Unreadable { why } => why.as_str().to_owned(),
        other => panic!("not unreadable: {other:?}"),
    }
}

fn tied(answered: &Answered) -> String {
    match answered {
        Answered::MovementOf {
            movement: Some(t), ..
        } => t.id.to_string(),
        other => panic!("no movement tied: {other:?}"),
    }
}

fn none(answered: &Answered) -> bool {
    matches!(
        answered,
        Answered::MovementOf {
            movement: None,
            ambiguous: None
        }
    )
}

fn chain_at(head: u64) -> Chain {
    Chain(Arc::new(Mutex::new(World {
        head,
        ..World::default()
    })))
}

fn fetched(chain: &Chain) -> Vec<u64> {
    chain.0.lock().unwrap().fetched.clone()
}

fn no_block_twice(chain: &Chain) {
    let all = fetched(chain);
    let once: HashSet<u64> = all.iter().copied().collect();
    assert_eq!(once.len(), all.len(), "a block was read twice");
}

/// Settings of a reader that saves its state often.
fn saves_often(settings: &mut Settings) {
    settings.save_every = Duration::from_millis(50);
}

/// A reader that read the blocks 301 to 500 into `dir`, saved its state, and stopped.
fn read_to_500(dir: &Dir, chain: &Chain) {
    let mut reader = Reader::start_with(dir, chain, saves_often);
    reader.read(4);
    reader.sealed();
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_catch_up_longer_than_the_window_loses_nothing_that_was_read() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader = Reader::start(&dir, &chain);
    reader.read(4);
    // Three hundred new blocks, more than the window, read over several questions.
    for head in [650, 800] {
        chain.0.lock().unwrap().head = head;
        reader.read(3);
    }
    assert_eq!(tied(&reader.ask(report_of(signed(301)))), "301-1-1");
    assert_eq!(tied(&reader.ask(report_of(signed(650)))), "650-1-1");
    assert_eq!(tied(&reader.ask(report_of(signed(800)))), "800-1-1");
    reader.stop();
    assert_eq!(fetched(&chain).len(), 500);
    no_block_twice(&chain);
}

// verifies: DEC-28
#[test]
fn what_was_read_is_answered_after_a_restart_without_being_read_again() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    chain.0.lock().unwrap().head = 560;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(3);
    // 305 is below the window of a reader at 560.
    assert_eq!(tied(&reader.ask(report_of(signed(305)))), "305-1-1");
    assert!(matches!(
        reader.ask(status_of(305)),
        Answered::MovementStatus {
            standing: Standing::Final(_)
        }
    ));
    // The window is full from the log, so a search without a report can say "no movement".
    assert!(none(&reader.ask(movement_of(
        999_999,
        Some(who(1)),
        Some(who(2)),
        None
    ))));
    reader.stop();
    assert_eq!(fetched(&chain).len(), 260);
    no_block_twice(&chain);
}

// verifies: DEC-28
#[test]
fn a_transaction_in_a_block_the_log_does_not_hold_is_history_unavailable() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    // The reader returns 500 blocks later: 501 to 800 are not read.
    chain.0.lock().unwrap().head = 1000;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(4);
    assert_eq!(
        label(&reader.ask(report_of(signed(600)))),
        "history_unavailable"
    );
    assert_eq!(label(&reader.ask(status_of(600))), "history_unavailable");
    // A status below the lowest block ever read is outside what is held.
    assert_eq!(label(&reader.ask(status_of(10))), "outside_window");
    // What was read on both sides of the gap is held.
    assert_eq!(tied(&reader.ask(report_of(signed(301)))), "301-1-1");
    assert_eq!(tied(&reader.ask(report_of(signed(801)))), "801-1-1");
    reader.stop();
    no_block_twice(&chain);
}

// verifies: DEC-28
#[test]
fn a_held_transaction_that_moved_nothing_is_no_movement_and_an_inherent_is_not_kept() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain.0.lock().unwrap().quiet.insert(310);
    read_to_500(&dir, &chain);
    chain.0.lock().unwrap().head = 560;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(3);
    assert!(none(&reader.ask(report_of(signed(310)))));
    assert_eq!(
        label(&reader.ask(report_of(inherent(310)))),
        "report_not_in_window"
    );
    reader.stop();
}

// verifies: DEC-28
#[test]
fn an_absent_report_is_not_in_the_window_where_no_block_is_missing() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(
        label(&reader.ask(report_of(signed(10)))),
        "report_not_in_window"
    );
    assert_eq!(
        label(&reader.ask(report_of(signed(900)))),
        "report_not_in_window"
    );
    assert_eq!(label(&reader.ask(status_of(900))), "block_not_final");
    reader.stop();
}

/// The log's files in `dir`, oldest first.
fn log_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "log"))
        .collect();
    files.sort();
    files
}

/// Saves the state as the previous reader version does: the same format, without the log's top.
fn saved_by_the_previous_version(dir: &Dir) {
    save_in(dir, &relay_db_at(anchor().at + DAY - 60));
}

// verifies: DEC-28
#[test]
fn a_log_left_without_a_seal_is_kept_and_answers_only_what_joins_the_head() {
    // At 490 the window reaches block 305; at 560 it does not.
    for (head, joined) in [(490, true), (560, false), (1000, false)] {
        let (dir, chain) = (Dir::new(), chain_at(500));
        read_to_500(&dir, &chain);
        saved_by_the_previous_version(&dir);
        let before = std::fs::read(&log_files(&dir.0)[0]).unwrap();
        chain.0.lock().unwrap().head = head;
        let mut reader = Reader::start(&dir, &chain);
        reader.read(4);
        let answered = reader.ask(report_of(signed(305)));
        if joined {
            assert_eq!(tied(&answered), "305-1-1");
        } else {
            assert_eq!(label(&answered), "history_unavailable");
            assert_eq!(label(&reader.ask(status_of(305))), "history_unavailable");
        }
        assert_eq!(reader.said("without a seal"), 1, "{:?}", reader.log);
        reader.stop();
        assert!(
            std::fs::read(&log_files(&dir.0)[0])
                .unwrap()
                .starts_with(&before),
            "the log is kept"
        );
    }
}

// verifies: DEC-28
#[test]
fn a_seal_naming_a_block_the_log_does_not_hold_trusts_only_what_joins_the_head() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    // The last record written, block 301, is cut short.
    let file = &log_files(&dir.0)[0];
    let bytes = std::fs::read(file).unwrap();
    std::fs::write(file, &bytes[..bytes.len() - 10]).unwrap();
    chain.0.lock().unwrap().head = 1000;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(4);
    assert_eq!(
        label(&reader.ask(report_of(signed(302)))),
        "history_unavailable"
    );
    assert_eq!(reader.said("without a seal"), 1, "{:?}", reader.log);
    reader.stop();
}

// verifies: DEC-28
#[test]
fn the_seal_records_the_logs_top_in_a_state_the_previous_version_loads() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.0.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["v"], 2);
    assert_eq!(state["log_top"]["number"], 301);
    assert!(
        rutent_reader_kreivo::state::load(&dir.0, &rules(anchor().at + DAY), &Host("key")).is_ok()
    );
}

/// Every question, the network's rules among them, answered unreadable with `why`.
fn stopped(reader: &mut Reader, why: &str) {
    for asked in [
        Asked::NetworkRules(NoDetail {}),
        report_of(signed(470)),
        status_of(470),
    ] {
        assert_eq!(label(&reader.ask(asked)), why);
    }
}

// verifies: DEC-28
#[test]
fn a_logged_block_that_is_not_on_the_chain_stops_the_reader_until_a_person_clears_it() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let before = std::fs::read(&log_files(&dir.0)[0]).unwrap();
    {
        let mut world = chain.0.lock().unwrap();
        world.fork_at = Some(480);
        world.head = 510;
    }
    let mut reader = Reader::start_with(&dir, &chain, |s| {
        s.remind_every = Duration::from_millis(50);
    });
    reader.read(1);
    stopped(&mut reader, "log_not_on_chain");
    reader.until("a reminder", |r| {
        r.log
            .iter()
            .filter(|l| l.contains("log_not_on_chain"))
            .count()
            >= 3
    });
    reader.stop();
    assert!(
        std::fs::read(&log_files(&dir.0)[0])
            .unwrap()
            .starts_with(&before),
        "the log is left as it was"
    );
    // Back on the chain the log agrees with, and restarted: still stopped.
    chain.0.lock().unwrap().fork_at = None;
    let mut reader = Reader::start(&dir, &chain);
    stopped(&mut reader, "log_not_on_chain");
    reader.stop();
    // A person moves the log and its mark aside.
    for entry in std::fs::read_dir(&dir.0).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("blocks")
        {
            std::fs::remove_file(path).unwrap();
        }
    }
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(tied(&reader.ask(report_of(signed(490)))), "490-1-1");
    reader.stop();
}

// verifies: DEC-28
#[test]
fn two_records_of_one_number_are_a_conflict_that_stops_the_reader() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let (other, forked) = (Dir::new(), chain_at(500));
    forked.0.lock().unwrap().fork_at = Some(0);
    read_to_500(&other, &forked);
    std::fs::copy(&log_files(&other.0)[0], dir.0.join("blocks-00000001.log")).unwrap();
    let mut reader = Reader::start(&dir, &chain);
    stopped(&mut reader, "log_conflict");
    assert!(reader.said("log_conflict") >= 1);
    reader.stop();
    assert_eq!(log_files(&dir.0).len(), 2, "nothing is removed");
}

// verifies: DEC-28
#[test]
fn a_last_record_cut_short_is_truncated_and_the_log_goes_on() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let file = &log_files(&dir.0)[0];
    let whole = std::fs::read(file).unwrap();
    let mut torn = whole.clone();
    torn.extend([200, 0, 0]);
    std::fs::write(file, &torn).unwrap();
    chain.0.lock().unwrap().head = 520;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    reader.stop();
    assert_eq!(fetched(&chain).len(), 220);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(tied(&reader.ask(report_of(signed(520)))), "520-1-1");
    assert_eq!(tied(&reader.ask(report_of(signed(301)))), "301-1-1");
    reader.stop();
    // Blocks 501 to 520, written after the seal, are read again; what the seal covers is not.
    assert_eq!(fetched(&chain).len(), 240);
}

// verifies: DEC-28
#[test]
fn a_bad_digest_that_is_no_cut_short_tail_sets_the_file_aside_whole() {
    for from_end in [false, true] {
        let (dir, chain) = (Dir::new(), chain_at(500));
        read_to_500(&dir, &chain);
        let file = log_files(&dir.0)[0].clone();
        let mut bytes = std::fs::read(&file).unwrap();
        // In a record's digest: the last record's, whole, or one in the middle.
        let at = if from_end {
            bytes.len() - 1
        } else {
            bytes.len() / 2
        };
        bytes[at] ^= 1;
        std::fs::write(&file, &bytes).unwrap();
        chain.0.lock().unwrap().head = 1000;
        let mut reader = Reader::start(&dir, &chain);
        reader.read(1);
        assert_eq!(
            label(&reader.ask(report_of(signed(305)))),
            "history_unavailable"
        );
        assert_eq!(reader.said("set aside"), 1, "{:?}", reader.log);
        reader.stop();
        let kept = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| std::fs::read(p).is_ok_and(|b| b == bytes))
            .count();
        assert_eq!(kept, 1, "the file is kept whole under another name");
    }
}

// verifies: DEC-28
#[test]
fn a_file_of_another_format_is_set_aside_whole_and_not_read() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let file = log_files(&dir.0)[0].clone();
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[4] = 9;
    std::fs::write(&file, &bytes).unwrap();
    chain.0.lock().unwrap().head = 1000;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(
        label(&reader.ask(report_of(signed(305)))),
        "history_unavailable"
    );
    assert_eq!(reader.said("another format"), 1, "{:?}", reader.log);
    reader.stop();
    let aside = format!("{}.set-aside", file.display());
    assert_eq!(std::fs::read(aside).unwrap(), bytes);
}

fn from_block(number: u64) -> Option<LightClientRule> {
    Some(LightClientRule {
        ports: Vec::new(),
        max_connections: 1,
        read_from_block: Some(number),
        history_in_flight: None,
    })
}

// verifies: DEC-28
#[test]
fn read_from_block_sets_the_floor_of_an_empty_log_and_of_no_other() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader = Reader::start_under(&dir, &chain, from_block(100), saves_often);
    reader.read(4);
    // 100 to 300 are to be held and are not.
    assert_eq!(
        label(&reader.ask(report_of(signed(200)))),
        "history_unavailable"
    );
    assert_eq!(label(&reader.ask(status_of(200))), "history_unavailable");
    assert_eq!(label(&reader.ask(status_of(50))), "outside_window");
    reader.sealed();
    reader.stop();
    // The floor stays with the log, and a setting given beside a log is not used.
    let mut reader = Reader::start_under(&dir, &chain, from_block(450), |_| {});
    reader.read(1);
    assert_eq!(label(&reader.ask(status_of(200))), "history_unavailable");
    assert_eq!(reader.said("read_from_block"), 1, "{:?}", reader.log);
    reader.stop();
}

fn logged(number: u64) -> Logged {
    Logged {
        number,
        hash: format!("0x{number:064x}"),
        parent: format!("0x{:064x}", number - 1),
        spec_version: 1,
        extrinsics: Vec::new(),
        transfers: Vec::new(),
        time_ms: time_of(number),
    }
}

// verifies: DEC-28
#[test]
fn a_record_keeps_its_blocks_time() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let log = Log::open(&dir.0).unwrap();
    for number in [500, 400] {
        assert_eq!(log.block(number).unwrap().unwrap().time_ms, time_of(number));
    }
}

// verifies: DEC-28
#[test]
fn a_block_whose_time_is_not_what_its_body_sets_is_not_kept() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain
        .0
        .lock()
        .unwrap()
        .clocks
        .insert(450, 1u64.to_le_bytes().to_vec());
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    reader.stop();
    let log = Log::open(&dir.0).unwrap();
    assert_eq!(log.block(450).unwrap(), None);
    assert!(log.block(451).unwrap().is_some());
}

// verifies: DEC-28
#[test]
fn a_file_whose_every_block_is_past_retention_is_deleted_whole() {
    let dir = Dir::new();
    let mut log = Log::open_with(&dir.0, 10, 25).unwrap();
    for number in 1..=100 {
        log.append(&logged(number)).unwrap();
    }
    // 76 to 100 are retained; the file of 71 to 80 holds some of them, and stays whole.
    assert_eq!(log.runs(), [(71, 100)]);
    assert_eq!(log_files(&dir.0).len(), 3);
    assert_eq!(Log::open_with(&dir.0, 10, 25).unwrap().runs(), [(71, 100)]);
}

// verifies: DEC-28
#[test]
fn a_record_keeps_its_runtime_and_each_extrinsics_index_kind_class_and_outcome() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain.0.lock().unwrap().failing.insert(499);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert!(none(&reader.ask(report_of(signed(499)))));
    reader.stop();
    let log = Log::open(&dir.0).unwrap();
    for (number, error) in [(500, None), (499, Some(vec![0]))] {
        let block = log.block(number).unwrap().unwrap();
        assert_eq!(block.spec_version, pinned_spec());
        assert_eq!(
            block.extrinsics,
            [Extrinsic {
                index: 1,
                hash: transaction_hash(&signed(number)),
                kind: ExtrinsicKind::Signed,
                class: Class::Normal,
                error,
            }]
        );
    }
}

/// A reader over blocks 451 to 500 whose second extrinsics are as `adjust` makes them, and then its log.
fn logged_after(adjust: impl FnOnce(&mut World), ask: impl FnOnce(&mut Reader)) -> (Dir, Log) {
    let (dir, chain) = (Dir::new(), chain_at(500));
    adjust(&mut chain.0.lock().unwrap());
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    ask(&mut reader);
    reader.stop();
    let log = Log::open(&dir.0).unwrap();
    (dir, log)
}

/// The kept entry of block `number`'s second extrinsic, of version byte `version`.
fn entry(log: &Log, number: u64, version: u8) -> (ExtrinsicKind, Class) {
    let block = log.block(number).unwrap().unwrap();
    let [kept] = block.extrinsics.as_slice() else {
        panic!("not one entry: {:?}", block.extrinsics);
    };
    assert_eq!(kept.index, 1);
    assert_eq!(kept.hash, transaction_hash(&extrinsic(version, number, 0)));
    (kept.kind, kept.class)
}

// verifies: DEC-28
#[test]
fn a_general_extrinsic_of_version_five_is_kept_and_answered() {
    let (_dir, log) = logged_after(
        |world| {
            world.versions.insert(500, 0x45);
        },
        |reader| {
            let report = report_of(extrinsic(0x45, 500, 0));
            assert_eq!(tied(&reader.ask(report)), "500-1-1");
        },
    );
    assert_eq!(
        entry(&log, 500, 0x45),
        (ExtrinsicKind::General, Class::Normal)
    );
    assert_eq!(
        entry(&log, 499, 0x84),
        (ExtrinsicKind::Signed, Class::Normal)
    );
}

// verifies: DEC-28
#[test]
fn a_mandatory_extrinsic_with_an_assets_transfer_is_kept() {
    let (_dir, log) = logged_after(
        |world| {
            world.versions.insert(500, 0x05);
            world.mandatory.insert(500);
        },
        |_| {},
    );
    assert_eq!(
        entry(&log, 500, 0x05),
        (ExtrinsicKind::Other, Class::Mandatory)
    );
}

// verifies: DEC-28
#[test]
fn a_bare_extrinsic_that_is_not_mandatory_is_kept_and_a_mandatory_one_without_a_transfer_is_not() {
    let (_dir, log) = logged_after(
        |world| {
            world.versions.insert(500, 0x05);
            world.quiet.insert(500);
            world.versions.insert(499, 0x05);
            world.quiet.insert(499);
            world.mandatory.insert(499);
        },
        |reader| {
            assert!(none(&reader.ask(report_of(extrinsic(0x05, 500, 0)))));
        },
    );
    assert_eq!(
        entry(&log, 500, 0x05),
        (ExtrinsicKind::Other, Class::Normal)
    );
    assert!(log.block(499).unwrap().unwrap().extrinsics.is_empty());
}

// verifies: DEC-28
#[test]
fn a_version_byte_this_reader_does_not_know_is_kept_as_other_and_its_block_is_read() {
    let (_dir, log) = logged_after(
        |world| {
            world.versions.insert(500, 0xC7);
            world.quiet.insert(500);
            world.mandatory.insert(500);
        },
        |reader| {
            assert!(none(&reader.ask(report_of(extrinsic(0xC7, 500, 0)))));
        },
    );
    assert_eq!(
        entry(&log, 500, 0xC7),
        (ExtrinsicKind::Other, Class::Mandatory)
    );
    assert_eq!(log.runs().len(), 1);
    assert_eq!(log.highest(), Some(500));
}

/// The host gives a reader 60 seconds to start; the log of 30 days must open in a small part of them. Run with
/// `--release`: it writes the log's 1.24 million blocks first.
// verifies: DEC-28
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "writes 30 days of blocks; run with --release"
)]
fn a_log_of_thirty_days_opens_within_the_start_limit() {
    let dir = Dir::new();
    let started = std::time::Instant::now();
    let mut log = Log::open(&dir.0).unwrap();
    for number in 1..=RETAIN {
        log.append(&logged(number)).unwrap();
    }
    log.sync().unwrap();
    drop(log);
    let wrote = started.elapsed();
    let bytes: u64 = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    let started = std::time::Instant::now();
    let log = Log::open(&dir.0).unwrap();
    let opened = started.elapsed();
    println!("{RETAIN} blocks, {bytes} bytes: written in {wrote:?}, opened in {opened:?}");
    assert_eq!(log.runs(), [(1, RETAIN)]);
    assert!(opened < std::time::Duration::from_secs(5), "{opened:?}");
}

// verifies: DEC-28
#[test]
fn a_block_logged_after_the_seal_is_not_answered_from_until_the_head_reaches_it() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    // Blocks 501 to 520 are read and logged, and the reader closes with no save.
    chain.0.lock().unwrap().head = 520;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    reader.stop();
    chain.0.lock().unwrap().head = 1000;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(tied(&reader.ask(report_of(signed(470)))), "470-1-1");
    assert_eq!(
        label(&reader.ask(report_of(signed(510)))),
        "history_unavailable"
    );
    reader.stop();
}

/// A log of blocks 1 to `last` in files of ten, and the mark of its top.
fn log_in_tens(dir: &Dir, last: u64, adjust: impl Fn(&mut Logged)) -> Mark {
    let mut log = Log::open_with(&dir.0, 10, RETAIN).unwrap();
    for number in 1..=last {
        let mut block = logged(number);
        adjust(&mut block);
        log.append(&block).unwrap();
    }
    log.sync().unwrap();
    log.mark().unwrap()
}

// verifies: DEC-28
#[test]
fn the_seal_joins_back_only_while_each_file_starts_where_the_one_before_ends() {
    // The first of two files rewritten whole, its digests redone.
    let (dir, other) = (Dir::new(), Dir::new());
    let mark = log_in_tens(&dir, 20, |_| {});
    log_in_tens(&other, 20, |block| block.spec_version = 2);
    std::fs::copy(&log_files(&other.0)[0], &log_files(&dir.0)[0]).unwrap();
    let mut log = Log::open_with(&dir.0, 10, RETAIN).unwrap();
    assert!(log.trust(Some(&mark)));
    assert!(log.answerable(15).unwrap().is_some());
    assert!(
        log.answerable(5).unwrap().is_none(),
        "not covered by the seal"
    );
    let notes = log.take_notes();
    assert_eq!(
        notes.iter().filter(|n| n.contains("chain")).count(),
        1,
        "{notes:?}"
    );

    // A file in the middle set aside.
    let dir = Dir::new();
    let mark = log_in_tens(&dir, 30, |_| {});
    let file = log_files(&dir.0)[1].clone();
    let mut bytes = std::fs::read(&file).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 1;
    std::fs::write(&file, bytes).unwrap();
    let mut log = Log::open_with(&dir.0, 10, RETAIN).unwrap();
    assert!(log.trust(Some(&mark)));
    assert!(log.answerable(25).unwrap().is_some());
    assert!(
        log.answerable(5).unwrap().is_none(),
        "beyond the file set aside"
    );
}

// verifies: DEC-28
#[test]
fn a_block_that_cannot_be_written_is_not_read_and_is_read_again() {
    let (dir, mut chain) = (Dir::new(), chain_at(500));
    let pin = pins::parse_metadata(pins::METADATA).unwrap();
    let layout = Layout::from_metadata(METADATA, &pin.sha256).unwrap();
    let log = Log::open(&dir.0).unwrap();
    let mut window = Window::new(layout, pin.spec_version, 200, 50).with_log(log);
    // The log's first file can't be made.
    let blocked = dir.0.join("blocks-00000000.log");
    std::fs::create_dir(&blocked).unwrap();
    for _ in 0..3 {
        let answered = window.answer(&mut chain, &report_of(signed(500)));
        assert!(
            matches!(&answered, Err(_) | Ok(Answered::Unreadable { .. })),
            "{answered:?}"
        );
    }
    std::fs::remove_dir(&blocked).unwrap();
    let answered = window.answer(&mut chain, &report_of(signed(500))).unwrap();
    assert_eq!(tied(&answered), "500-1-1");
    drop(window);
    let log = Log::open(&dir.0).unwrap();
    assert_eq!(log.runs(), [(451, 500)]);
}

// verifies: DEC-28
#[test]
fn a_log_the_disk_will_not_give_keeps_the_reader_from_starting_and_its_sealed_top_stays() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let sealed = std::fs::read_to_string(dir.0.join(STATE_FILE)).unwrap();
    assert!(sealed.contains("log_top"));
    let blocked = dir.0.join("blocks-00000009.log");
    std::fs::create_dir(&blocked).unwrap();
    let mut reader = Reader::start_with(&dir, &chain, saves_often);
    assert_eq!(
        label(&reader.ask(Asked::NetworkRules(NoDetail {}))),
        "log_unavailable"
    );
    std::thread::sleep(Duration::from_millis(200));
    reader.pump();
    reader.stop();
    assert_eq!(
        std::fs::read_to_string(dir.0.join(STATE_FILE)).unwrap(),
        sealed
    );
}

// verifies: DEC-28
#[test]
fn a_record_that_is_not_the_one_indexed_is_a_conflict() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let (other, forked) = (Dir::new(), chain_at(500));
    forked.0.lock().unwrap().fork_at = Some(0);
    read_to_500(&other, &forked);
    chain.0.lock().unwrap().head = 1000;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    // Rewritten under the running reader.
    std::fs::write(
        &log_files(&dir.0)[0],
        std::fs::read(&log_files(&other.0)[0]).unwrap(),
    )
    .unwrap();
    assert_eq!(label(&reader.ask(report_of(signed(305)))), "log_conflict");
    stopped(&mut reader, "log_conflict");
    reader.stop();
}

// verifies: DEC-28
#[test]
fn the_floor_follows_what_is_deleted_for_age() {
    let dir = Dir::new();
    let mut log = Log::open_with(&dir.0, 10, 30).unwrap();
    log.set_floor(1).unwrap();
    for number in 1..=100 {
        log.append(&logged(number)).unwrap();
    }
    log.sync().unwrap();
    let mark = log.mark();
    for reopened in [false, true] {
        let lowest = log.runs()[0].0;
        assert!(lowest > 1, "files were deleted");
        assert_eq!(log.floor(), Some(lowest), "reopened: {reopened}");
        log = Log::open_with(&dir.0, 10, 30).unwrap();
        assert!(log.trust(mark.as_ref()));
        assert!(!log.has_gap(), "reopened: {reopened}");
    }
}

// verifies: DEC-28
#[test]
fn a_floor_moved_for_age_does_not_hide_blocks_not_read_within_retention() {
    for set in [false, true] {
        let dir = Dir::new();
        let mut log = Log::open_with(&dir.0, 10, 100).unwrap();
        if set {
            log.set_floor(1).unwrap();
        }
        // Blocks 1 to 10, then the head at 111 and down to 51: 11 to 50 are never read.
        for number in (1..=10).chain((51..=111).rev()) {
            log.append(&logged(number)).unwrap();
        }
        log.sync().unwrap();
        let mark = log.mark();
        for reopened in [false, true] {
            assert_eq!(log.runs(), [(51, 111)], "the first file was deleted");
            assert!(log.has_gap(), "set: {set}, reopened: {reopened}");
            assert_eq!(log.floor(), Some(12), "set: {set}, reopened: {reopened}");
            log = Log::open_with(&dir.0, 10, 100).unwrap();
            assert!(log.trust(mark.as_ref()));
        }
    }
}

/// Writes the log in `dir` anew, its digests redone: its blocks in the order `written`, block `altered` with its
/// transfers taken out.
fn rewrite(dir: &Dir, written: impl Iterator<Item = u64>, altered: u64) {
    let log = Log::open(&dir.0).unwrap();
    let other = Dir::new();
    let mut anew = Log::open(&other.0).unwrap();
    for number in written {
        let mut block = log.block(number).unwrap().unwrap();
        if number == altered {
            block.transfers.clear();
        }
        anew.append(&block).unwrap();
    }
    anew.sync().unwrap();
    std::fs::copy(&log_files(&other.0)[0], &log_files(&dir.0)[0]).unwrap();
}

// verifies: DEC-28
#[test]
fn without_a_seal_a_block_the_head_does_not_reach_is_not_answered_from() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    saved_by_the_previous_version(&dir);
    rewrite(&dir, (301..=500).rev(), 305);
    chain.0.lock().unwrap().head = 700;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(5);
    assert_eq!(
        label(&reader.ask(report_of(signed(305)))),
        "history_unavailable"
    );
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_logged_block_the_network_gives_otherwise_is_a_conflict() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    saved_by_the_previous_version(&dir);
    rewrite(&dir, (301..=500).rev(), 450);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(5);
    stopped(&mut reader, "log_conflict");
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_block_written_after_the_seal_is_not_joined_by_the_run_that_touches_it() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    // Blocks 501 to 520 are read and logged, and the reader closes with no save.
    chain.0.lock().unwrap().head = 520;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    reader.stop();
    rewrite(&dir, (301..=500).rev().chain((501..=520).rev()), 505);
    // The window is 511 to 710.
    chain.0.lock().unwrap().head = 710;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(5);
    assert_eq!(reader.said("without a seal"), 0, "{:?}", reader.log);
    assert_eq!(tied(&reader.ask(report_of(signed(470)))), "470-1-1");
    assert_eq!(
        label(&reader.ask(report_of(signed(505)))),
        "history_unavailable"
    );
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_transfer_after_the_extrinsics_is_no_reports() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain.0.lock().unwrap().after.insert(500);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    // Neither extrinsic of block 500 is answered with it.
    assert!(none(&reader.ask(report_of(signed(500)))));
    assert!(matches!(
        reader.ask(report_of(inherent(500))),
        Answered::Unreadable { .. }
    ));
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_clean_stop_saves_the_logs_top_and_the_reader_exits() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    reader.send(&ToReader::Stop);
    let until = Instant::now() + Duration::from_secs(5);
    while !reader.served.is_finished() && Instant::now() < until {
        reader.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(reader.served.is_finished(), "the reader exits");
    let state = std::fs::read_to_string(dir.0.join(STATE_FILE)).unwrap_or_default();
    assert!(
        state.contains("log_top"),
        "the log's top is saved: {state:?}"
    );
}

fn with_history() -> TrustRule {
    TrustRule::LightClient(LightClientSources {
        history: vec![RpcEndpoint::new("https://archive.kreivo.example").unwrap()],
    })
}

// verifies: DEC-28
#[test]
fn a_reader_with_a_history_source_asks_it_for_what_its_log_lacks_and_states_its_trust_rule() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader =
        Reader::start_trusting(&dir, &chain, from_block(100), with_history(), saves_often);
    let Answered::NetworkRules { rules } = reader.ask(Asked::NetworkRules(NoDetail {})) else {
        panic!("no rules");
    };
    assert_eq!(rules.trust, with_history(), "as configured");
    reader.read(1);
    reader.until("a history call", |r| !r.history.is_empty());
    let (endpoint, body) = reader.history[0].clone();
    assert_eq!(endpoint, "https://archive.kreivo.example");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["method"], "chain_getHeader", "{body}");
    assert_eq!(body["jsonrpc"], "2.0");
    reader.stop();
}

/// A reader at 500 over a chain whose block 450 applied an upgrade, and the transfer of block 400, which the runtime
/// before it ran.
fn transfer_before_an_upgrade(previous: Option<Previous<'static>>) {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain.0.lock().unwrap().upgraded_at = Some(450);
    let mut reader = Reader::start_pinning(
        &dir,
        &chain,
        None,
        TrustRule::LightClient(Default::default()),
        previous,
        saves_often,
    );
    reader.read(4);
    assert_eq!(tied(&reader.ask(report_of(signed(400)))), "400-1-1");
    reader.stop();
}

// verifies: DEC-28
#[test]
fn the_served_reader_decodes_a_block_of_the_previous_runtime_with_its_pinned_layout() {
    transfer_before_an_upgrade(Some(STAND_IN));
}

/// Kreivo block 40163713 applied spec_version 136: spec_version 134 ran it, and its state reports 136. Block 40163714
/// is the first one 136 ran. The fixtures are their `chain_getBlock` and `state_getReadProof` answers.
const UPGRADE_BLOCK: u64 = 40_163_713;

/// The time each of the upgrade's blocks has.
fn upgrade_time(number: u64) -> u64 {
    if number == UPGRADE_BLOCK {
        1_793_086_878_000
    } else {
        1_793_086_884_000
    }
}

fn bytes(value: &serde_json::Value) -> Vec<u8> {
    let digits = value.as_str().unwrap().strip_prefix("0x").unwrap();
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

/// A real block of the upgrade: as the light client would give it, with the events its proof holds under its header's
/// state root, and the runtime its `LastRuntimeUpgrade` says ran it.
fn real_block(number: u64) -> (Real, u32) {
    let file = |what: &str| -> serde_json::Value {
        let path = format!(
            "{}/tests/fixtures/kreivo-upgrade-40163713/{what}-{number}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let (block, proof) = (file("block"), file("proof"));
    let header = &block["result"]["block"]["header"];
    let root: [u8; 32] = bytes(&header["stateRoot"]).try_into().unwrap();
    let nodes: Vec<Vec<u8>> = proof["result"]["proof"]
        .as_array()
        .unwrap()
        .iter()
        .map(bytes)
        .collect();
    let proven = decode_and_verify_proof(Config {
        proof: nodes.encode(),
    })
    .unwrap();
    let value = |key: &str| {
        let key = bytes(&serde_json::json!(key));
        proven.storage_value(&root, &key).unwrap().unwrap().0
    };
    let ran = Compact::<u32>::decode(&mut &value(UPGRADE_KEY)[..])
        .unwrap()
        .0;
    let real = Real {
        hash: proof["result"]["at"].as_str().unwrap().to_owned(),
        spec_version: pinned_spec(),
        block: Some(Block {
            number,
            parent: header["parentHash"].as_str().unwrap().to_owned(),
            extrinsics: block["result"]["block"]["extrinsics"]
                .as_array()
                .unwrap()
                .iter()
                .map(bytes)
                .collect(),
            events: value(EVENTS_KEY).to_vec(),
            // The proofs of these two hold no time: it is the one each body sets.
            now: upgrade_time(number).to_le_bytes().to_vec(),
        }),
    };
    (real, ran)
}

// verifies: DEC-28
#[test]
fn the_real_proof_of_block_40163714s_time_verifies_and_is_what_its_body_sets() {
    let file = |name: &str| -> serde_json::Value {
        let path = format!(
            "{}/tests/fixtures/kreivo-upgrade-40163713/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let (block, proof) = (file("block-40163714"), file("proof-timestamp-now-40163714"));
    let root: [u8; 32] = bytes(&block["result"]["block"]["header"]["stateRoot"])
        .try_into()
        .unwrap();
    let nodes: Vec<Vec<u8>> = proof["result"]["proof"]
        .as_array()
        .unwrap()
        .iter()
        .map(bytes)
        .collect();
    let proven = decode_and_verify_proof(Config {
        proof: nodes.encode(),
    })
    .unwrap();
    let key = bytes(&serde_json::json!(TIME_KEY));
    let (value, _) = proven.storage_value(&root, &key).unwrap().unwrap();
    assert_eq!(value, 1_793_086_884_000u64.to_le_bytes());
    let (real, _) = real_block(UPGRADE_BLOCK + 1);
    assert_eq!(proof["result"]["at"], real.hash.as_str());
    let body = &real.block.as_ref().unwrap().extrinsics;
    assert_eq!(current_layout().time(value, body), Ok(1_793_086_884_000));
    // The runtime before holds the time the same way, and its layout's load checks it.
    let (before, _) = real_block(UPGRADE_BLOCK);
    let body = &before.block.as_ref().unwrap().extrinsics;
    let time = 1_793_086_878_000u64;
    assert_eq!(previous_layout().time(&time.to_le_bytes(), body), Ok(time));
}

/// The chain up to `head`: the upgrade's blocks, above their parent, of which only the hash and the runtime are known.
fn upgrade_chain(head: u64) -> Chain {
    let blocks: Vec<Real> = (UPGRADE_BLOCK..=head).map(|n| real_block(n).0).collect();
    let parent = Real {
        hash: blocks[0].block.as_ref().unwrap().parent.clone(),
        spec_version: PREVIOUS_SPEC,
        block: None,
    };
    let chain = chain_at(0);
    chain.0.lock().unwrap().real = std::iter::once(parent).chain(blocks).collect();
    chain
}

fn previous_layout() -> Layout {
    let pin = pins::parse_metadata(Previous::COMPILED.pin).unwrap();
    Layout::from_metadata(Previous::COMPILED.metadata, &pin.sha256).unwrap()
}

fn current_layout() -> Layout {
    let pin = pins::parse_metadata(pins::METADATA).unwrap();
    Layout::from_metadata(METADATA, &pin.sha256).unwrap()
}

// verifies: DEC-28
#[test]
fn the_upgrades_blocks_were_run_by_134_and_136_and_134_cannot_decode_the_second() {
    let [(first, ran_first), (second, ran_second)] =
        [UPGRADE_BLOCK, UPGRADE_BLOCK + 1].map(real_block);
    assert_eq!([ran_first, ran_second], [PREVIOUS_SPEC, pinned_spec()]);
    let decode = |layout: Layout, real: &Real| {
        let block = real.block.as_ref().unwrap();
        layout.decode(block.number, &block.events, &block.extrinsics)
    };
    // The upgrade's block reads the same under both layouts, so that it decodes says nothing of the layout chosen.
    assert_eq!(
        decode(previous_layout(), &first).unwrap(),
        decode(current_layout(), &first).unwrap()
    );
    assert!(decode(previous_layout(), &second).is_err());
}

/// What a reader served over the upgrade's blocks up to `head`, with the previous layout `previous`, kept of them and
/// said of the layout it chose.
fn read_upgrade(head: u64, previous: Option<Previous<'static>>) -> (Vec<u64>, Vec<String>) {
    let (dir, chain) = (Dir::new(), upgrade_chain(head));
    let mut reader = Reader::start_pinning(
        &dir,
        &chain,
        None,
        TrustRule::LightClient(Default::default()),
        previous,
        saves_often,
    );
    reader.read(1);
    let said = reader
        .log
        .iter()
        .filter(|l| l.contains("applied a runtime upgrade"))
        .cloned()
        .collect();
    reader.stop();
    let log = Log::open(&dir.0).unwrap();
    let kept = (UPGRADE_BLOCK..=head)
        .filter(|&n| log.block(n).unwrap().is_some())
        .collect();
    (kept, said)
}

// verifies: DEC-28
#[test]
fn an_upgrade_block_whose_parent_cannot_be_read_is_not_kept_and_is_read_again() {
    // The client answers for the block and not for its parent, so its events alone say it installed a runtime.
    let (dir, chain) = (Dir::new(), upgrade_chain(UPGRADE_BLOCK));
    let parent = chain.0.lock().unwrap().real.remove(0);
    let mut reader = Reader::start(&dir, &chain);
    let answer = reader.ask(report_of(signed(u64::MAX)));
    assert!(matches!(answer, Answered::Unreadable { .. }), "{answer:?}");
    let held = || {
        Log::open(&dir.0)
            .unwrap()
            .block(UPGRADE_BLOCK)
            .unwrap()
            .is_some()
    };
    assert!(!held(), "not kept");
    // Read at the next refresh, once the parent is.
    chain.0.lock().unwrap().real.insert(0, parent);
    reader.read(1);
    assert!(reader.said("decoded with the layout of spec_version 134") == 1);
    reader.stop();
    assert!(held());
}

// verifies: DEC-28
#[test]
fn the_seal_records_how_far_a_gaps_headers_file_had_got() {
    let dir = Dir::new();
    let mark = Mark {
        number: 7,
        hash: format!("0x{:064x}", 7),
        digest: format!("0x{:064x}", 8),
        unjoined: Vec::new(),
        gap: Some(GapMark {
            top: 90,
            entries: 12,
            digest: format!("0x{:064x}", 9),
        }),
    };
    save_marked(
        &dir.0,
        &relay_db_at(anchor().at + DAY - 60),
        &kreivo_db(&kreivo_genesis()),
        &anchor().genesis_hash,
        &kreivo_genesis(),
        Some(&mark),
        &Host("key"),
    )
    .unwrap();
    assert_eq!(log_mark(&dir.0, &Host("key")), Some(mark));
}

/// No previous layout pinned.
const NONE_PINNED: Previous<'static> = Previous {
    pin: "",
    metadata: &[],
};

// verifies: DEC-28
#[test]
fn the_served_reader_decodes_the_real_upgrade_block_with_the_layout_of_134() {
    let (kept, said) = read_upgrade(UPGRADE_BLOCK, None);
    assert_eq!(kept, [UPGRADE_BLOCK]);
    assert_eq!(
        said,
        [
            "block 40163713 applied a runtime upgrade: decoded with the layout of spec_version 134, which ran it"
        ]
    );
    // It is the layout of 134 that reads it: without one it is not read.
    assert_eq!(
        read_upgrade(UPGRADE_BLOCK, Some(NONE_PINNED)).0,
        Vec::<u64>::new()
    );
}

// verifies: DEC-28
#[test]
fn the_served_reader_decodes_the_child_of_the_upgrade_block_with_the_layout_of_136() {
    let (kept, said) = read_upgrade(UPGRADE_BLOCK + 1, None);
    assert_eq!(kept, [UPGRADE_BLOCK, UPGRADE_BLOCK + 1]);
    // Only the upgrade's block is decoded with another layout than the pinned one.
    assert_eq!(said.len(), 1, "{said:?}");
}

// verifies: DEC-28
#[test]
fn a_previous_layout_that_is_not_the_pinned_bytes_keeps_the_reader_refusing() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader = Reader::start_pinning(
        &dir,
        &chain,
        None,
        TrustRule::LightClient(Default::default()),
        Some(Previous {
            metadata: &METADATA[1..],
            ..STAND_IN
        }),
        saves_often,
    );
    assert_eq!(
        label(&reader.ask(Asked::NetworkRules(NoDetail {}))),
        "layout_failed"
    );
    reader.stop();
}

// What a transaction did.

/// The question about the transaction of `extrinsic`.
fn read_of(extrinsic: Vec<u8>) -> Asked {
    Asked::TransactionRead {
        transaction: Id::new("core-tx").unwrap(),
        hash: ChainHash::new(transaction_hash(&extrinsic)).unwrap(),
    }
}

/// The block, index, outcome and transfers of a final reading.
fn finally(answered: &Answered) -> (u64, String, u32, Outcome, Vec<ReadTransfer>) {
    match answered {
        Answered::TransactionRead {
            read:
                Reading::Final {
                    block,
                    block_hash,
                    index,
                    outcome,
                    transfers,
                    ..
                },
        } => (
            *block,
            block_hash.to_string(),
            *index,
            outcome.clone(),
            transfers.clone(),
        ),
        other => panic!("not final: {other:?}"),
    }
}

fn succeeded() -> Outcome {
    Outcome::Succeeded(NoDetail {})
}

fn not_seen(from: u64, to: u64) -> Answered {
    Answered::TransactionRead {
        read: Reading::NotSeen { from, to },
    }
}

/// The transfer block `n`'s second extrinsic makes, which is its event `position`, the block's event `event`.
fn moved(n: u64, event: u32, position: u32, to: u8, amount: u64) -> ReadTransfer {
    ReadTransfer {
        id: Id::new(format!("{n}-1-{event}")).unwrap(),
        position,
        asset: Id::new("101").unwrap(),
        amount: Amount::new(amount.to_string()).unwrap(),
        from: Some(who(1)),
        to: Some(who(to)),
    }
}

// verifies: DEC-28
#[test]
fn a_transaction_is_read_with_its_outcome_and_the_transfers_that_happened() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    {
        let mut world = chain.0.lock().unwrap();
        world.quiet.insert(499);
        world.failing.insert(498);
        world.twice.insert(497);
    }
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    let hash = |n: u64| format!("0x00{n:062x}");
    assert_eq!(
        finally(&reader.ask(read_of(signed(500)))),
        (
            500,
            hash(500),
            1,
            succeeded(),
            vec![moved(500, 1, 1, 100, 500)]
        )
    );
    // It succeeded and moved nothing.
    assert_eq!(
        finally(&reader.ask(read_of(signed(499)))),
        (499, hash(499), 1, succeeded(), Vec::new())
    );
    let failed = Outcome::Failed {
        error: DispatchErrorBytes::new("0x00").unwrap(),
    };
    assert_eq!(
        finally(&reader.ask(read_of(signed(498)))),
        (498, hash(498), 1, failed, Vec::new())
    );
    // Only what happened is listed: nothing for a call that moved nothing.
    assert_eq!(
        finally(&reader.ask(read_of(signed(497)))).4,
        [moved(497, 1, 1, 97, 497), moved(497, 2, 2, 7, 1)]
    );
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_final_reading_holds_its_blocks_time() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    let answered = serde_json::to_value(reader.ask(read_of(signed(499)))).unwrap();
    assert_eq!(
        answered["read"]["block_time_ms"],
        time_of(499),
        "{answered}"
    );
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_general_extrinsic_and_a_mandatory_one_that_moves_are_read() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    {
        let mut world = chain.0.lock().unwrap();
        world.versions.insert(500, 0x45);
        world.versions.insert(499, 0x05);
        world.mandatory.insert(499);
    }
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(
        finally(&reader.ask(read_of(extrinsic(0x45, 500, 0)))).4,
        [moved(500, 1, 1, 100, 500)]
    );
    assert_eq!(
        finally(&reader.ask(read_of(extrinsic(0x05, 499, 0)))).4,
        [moved(499, 1, 1, 99, 499)]
    );
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_transaction_not_in_the_blocks_read_and_an_inherent_are_not_seen() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(reader.ask(read_of(signed(900))), not_seen(301, 500));
    assert_eq!(reader.ask(read_of(inherent(400))), not_seen(301, 500));
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_transaction_is_read_the_same_after_a_restart() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    let mut reader = Reader::start_with(&dir, &chain, saves_often);
    reader.read(4);
    let first = reader.ask(read_of(signed(305)));
    reader.sealed();
    reader.stop();
    chain.0.lock().unwrap().head = 560;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(3);
    assert_eq!(reader.ask(read_of(signed(305))), first);
    assert_eq!(finally(&first).0, 305);
    reader.stop();
    no_block_twice(&chain);
}

// verifies: DEC-28
#[test]
fn a_hash_in_two_blocks_is_not_unique() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain.0.lock().unwrap().repeats.insert(499, 498);
    let mut reader = Reader::start(&dir, &chain);
    reader.read(1);
    assert_eq!(label(&reader.ask(read_of(signed(498)))), "hash_not_unique");
    reader.stop();
}

// verifies: DEC-28
#[test]
fn a_transaction_not_found_where_blocks_are_missing_is_history_unavailable() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    read_to_500(&dir, &chain);
    chain.0.lock().unwrap().head = 1000;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(4);
    assert_eq!(
        label(&reader.ask(read_of(signed(600)))),
        "history_unavailable"
    );
    // What is held on either side is still read.
    assert_eq!(finally(&reader.ask(read_of(signed(301)))).0, 301);
    reader.stop();
}

/// A window over a log of blocks 1 to `head`, each with one extrinsic, that of [`signed`], as `adjust` leaves it.
fn window_over(dir: &Dir, head: u64, adjust: impl Fn(&mut Logged)) -> Window {
    let pin = pins::parse_metadata(pins::METADATA).unwrap();
    let layout = Layout::from_metadata(METADATA, &pin.sha256).unwrap();
    let mut log = Log::open(&dir.0).unwrap();
    let world = World::default();
    for number in 1..=head {
        let mut block = Logged {
            number,
            hash: world.hash(number),
            parent: world.hash(number - 1),
            spec_version: pin.spec_version,
            extrinsics: vec![Extrinsic {
                index: 1,
                hash: transaction_hash(&signed(number)),
                kind: ExtrinsicKind::Signed,
                class: Class::Normal,
                error: None,
            }],
            transfers: Vec::new(),
            time_ms: time_of(number),
        };
        adjust(&mut block);
        log.append(&block).unwrap();
    }
    Window::new(layout, pin.spec_version, 200, 50).with_log(log)
}

// verifies: DEC-28
#[test]
fn a_transaction_is_read_from_the_log_hundreds_and_thousands_of_blocks_back() {
    let (dir, mut chain) = (Dir::new(), chain_at(10_201));
    let mut window = window_over(&dir, 10_201, |_| {});
    for number in [10_000, 1] {
        let answered = window.answer(&mut chain, &read_of(signed(number))).unwrap();
        assert_eq!(finally(&answered).0, number);
    }
}

// verifies: DEC-28
#[test]
fn a_failed_transaction_is_not_final_while_blocks_are_missing() {
    // The gap may hide the same hash having succeeded.
    for (gap_long, said) in [
        (Duration::from_secs(3600), "history_unavailable"),
        (Duration::ZERO, "history_gap_long"),
    ] {
        let (dir, mut chain) = (Dir::new(), chain_at(500));
        let window = window_over(&dir, 10, |block| {
            if block.number == 4 {
                block.extrinsics[0].error = Some(vec![0]);
            }
        });
        let mut window = window.with_gap_long(gap_long);
        let answered = window.answer(&mut chain, &read_of(signed(4))).unwrap();
        assert_eq!(label(&answered), said);
        // One that succeeded is final, gap or not.
        let answered = window.answer(&mut chain, &read_of(signed(5))).unwrap();
        assert_eq!(finally(&answered).0, 5);
    }
}

// verifies: DEC-28
#[test]
fn a_transaction_with_more_transfers_than_an_answer_names_is_too_many_transfers() {
    let (dir, mut chain) = (Dir::new(), chain_at(10));
    let mut window = window_over(&dir, 10, |block| {
        let transfers = match block.number {
            4 => 256,
            5 => 257,
            _ => return,
        };
        block.transfers = (0..transfers)
            .map(|event| Transfer {
                kind: Kind::Transferred,
                id: movement_id(block.number, 1, event).unwrap(),
                transaction: block.extrinsics[0].hash.clone(),
                position: event,
                asset: Id::new("101").unwrap(),
                amount: Amount::new("1").unwrap(),
                from: Some(who(1)),
                to: Some(who(2)),
            })
            .collect();
    });
    let answered = window.answer(&mut chain, &read_of(signed(4))).unwrap();
    assert_eq!(finally(&answered).4.len(), 256);
    let answered = window.answer(&mut chain, &read_of(signed(5))).unwrap();
    assert_eq!(label(&answered), "too_many_transfers");
}

// verifies: DEC-28
#[test]
fn a_transaction_not_found_in_a_gap_open_past_its_limit_is_history_gap_long() {
    let (dir, mut chain) = (Dir::new(), chain_at(500));
    // Blocks 1 to 10 are held; those from there to the window below the head are not.
    let mut window = window_over(&dir, 10, |_| {}).with_gap_long(Duration::ZERO);
    let answered = window.answer(&mut chain, &read_of(signed(100))).unwrap();
    assert_eq!(label(&answered), "history_gap_long");
}
