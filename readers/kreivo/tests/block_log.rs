//! The reader's log of the finalised blocks it read (`DEC-28`): what it read is answered from after it leaves the
//! window and after a restart, and what it does not hold is said to be unread. The reader is served whole, over a fake
//! chain and a scratch state directory.

mod common;

use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use parity_scale_codec::{Compact, Encode};
use rutent_contracts::provider_role::{NoDetail, PublicTransaction};
use rutent_contracts::reader::{
    Answered, Asked, GenesisHash, NetworkIdentity, ReaderAnswer, ReaderQuestion, RequestId,
    Standing, TrustRule,
};
use rutent_contracts::router_api::{Amount, Id, Timestamp, Version};
use rutent_reader_host::wire::{FromReader, ToReader, read_frame, write_frame};
use rutent_reader_kreivo::events::transaction_hash;
use rutent_reader_kreivo::pins;
use rutent_reader_kreivo::serve::{Settings, serve};
use rutent_reader_kreivo::startup::{Block, Node};
use rutent_reader_kreivo::state::Sealer;

const METADATA: &[u8] = include_bytes!("fixtures/kreivo-metadata-41816076.scale");

// The fake chain.

/// What the fake chain is, which the test changes while the reader runs.
#[derive(Default)]
struct World {
    head: u64,
    /// From this block on the chain is another branch, whose hashes and extrinsics differ.
    fork_at: Option<u64>,
    /// Blocks whose signed extrinsic moves nothing.
    quiet: HashSet<u64>,
    /// Every block given, in order.
    fetched: Vec<u64>,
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

/// An extrinsic as a body carries it: its length, then its version byte, then the rest.
fn extrinsic(version: u8, number: u64, branch: u8) -> Vec<u8> {
    let mut body = vec![version, branch];
    body.extend(number.to_le_bytes());
    let mut out = Compact(body.len() as u32).encode();
    out.extend(body);
    out
}

fn inherent(number: u64) -> Vec<u8> {
    extrinsic(0x04, number, 0)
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
        Ok(world.hash(world.head))
    }
    fn spec_version(&mut self, _hash: &str) -> Result<u32, String> {
        Ok(pinned_spec())
    }
    /// Block `n`: an inherent, and a signed extrinsic that moves `n` units of asset 101 from account 1 to account
    /// `n % 200`'s.
    fn block(&mut self, hash: &str) -> Result<Block, String> {
        let mut world = self.0.lock().unwrap();
        let number = u64::from_str_radix(&hash[4..], 16).map_err(|e| e.to_string())?;
        if number > world.head || world.hash(number) != hash {
            return Err("no such block".to_owned());
        }
        world.fetched.push(number);
        let mut records = vec![record(1, created(101, 1, 1))];
        if !world.quiet.contains(&number) {
            let to = (number % 200) as u8;
            records.push(record(1, transferred(101, 1, to, u128::from(number))));
        }
        let mut events = Compact(records.len() as u32).encode();
        events.extend(records.concat());
        let branch = world.branch(number);
        Ok(Block {
            number,
            parent: world.hash(number.wrapping_sub(1)),
            extrinsics: vec![inherent(number), extrinsic(0x84, number, branch)],
            events,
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
    served: std::thread::JoinHandle<std::io::Result<()>>,
}

static REQUEST: AtomicU64 = AtomicU64::new(1);

impl Reader {
    /// A reader started on `dir` over `chain`, which reads only when it is asked.
    fn start(dir: &Dir, chain: &Chain) -> Self {
        Self::start_with(dir, chain, |_| {})
    }

    fn start_with(dir: &Dir, chain: &Chain, adjust: impl FnOnce(&mut Settings)) -> Self {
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
                serve(
                    Feed(input, Cursor::new(Vec::new())),
                    sink,
                    &settings,
                    move |_, _| Ok(chain),
                )
            })
        };
        let reader = Reader {
            feed,
            sink,
            seen: 0,
            answers: Vec::new(),
            log: Vec::new(),
            served,
        };
        reader.send(&ToReader::Start {
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::GenesisHash {
                hash: GenesisHash::new(kreivo_genesis()).unwrap(),
            },
            trust: TrustRule::LightClient(NoDetail {}),
            light_client: None,
        });
        reader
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

/// A reader that read the blocks 301 to 500 into `dir`, and stopped.
fn read_to_500(dir: &Dir, chain: &Chain) {
    let mut reader = Reader::start(dir, chain);
    reader.read(4);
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
    // Below the lowest block ever read is not held either.
    assert_eq!(
        label(&reader.ask(report_of(signed(10)))),
        "history_unavailable"
    );
    assert_eq!(label(&reader.ask(status_of(10))), "history_unavailable");
    // What was read on both sides of the gap is held.
    assert_eq!(tied(&reader.ask(report_of(signed(301)))), "301-1-1");
    assert_eq!(tied(&reader.ask(report_of(signed(801)))), "801-1-1");
    reader.stop();
    no_block_twice(&chain);
}

// verifies: DEC-28
#[test]
fn a_signed_transaction_held_that_moved_nothing_is_no_movement_and_an_inherent_is_not_kept() {
    let (dir, chain) = (Dir::new(), chain_at(500));
    chain.0.lock().unwrap().quiet.insert(310);
    read_to_500(&dir, &chain);
    chain.0.lock().unwrap().head = 560;
    let mut reader = Reader::start(&dir, &chain);
    reader.read(3);
    assert!(none(&reader.ask(report_of(signed(310)))));
    assert_eq!(
        label(&reader.ask(report_of(inherent(310)))),
        "history_unavailable"
    );
    reader.stop();
}
