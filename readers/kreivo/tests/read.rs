//! Reading finalised blocks and answering movement questions (`T-031-02` part 8): the window over a fake chain whose
//! events are built by hand in the SCALE encoding the pinned metadata describes.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use parity_scale_codec::{Compact, Encode};
use rutent_contracts::provider_role::PublicTransaction;
use rutent_contracts::reader::{Answered, Asked, Standing};
use rutent_contracts::router_api::{Amount, Id};
use rutent_reader_kreivo::address;
use rutent_reader_kreivo::events::{Layout, transaction_hash};
use rutent_reader_kreivo::pins::{self, sha256_hex};
use rutent_reader_kreivo::read::{BUDGET, Chain, IDLE_READ_TIME, WINDOW};
use rutent_reader_kreivo::serve::REFRESH_EVERY;
use rutent_reader_kreivo::startup::{Block, Node};

const METADATA: &[u8] = include_bytes!("fixtures/kreivo-metadata-41816076.scale");

const ASSETS: u8 = 13;
const TRANSFERRED: u8 = 2;

fn layout() -> Layout {
    Layout::from_metadata(METADATA, &pinned()).expect("the pinned metadata reads")
}

fn pinned() -> String {
    pins::parse_metadata(pins::METADATA).unwrap().sha256
}

fn account(n: u8) -> [u8; 32] {
    [n; 32]
}

fn here(asset: u32) -> Vec<u8> {
    // Location-like asset id: `Here(u32)` is variant 0.
    let mut out = vec![0u8];
    out.extend(asset.encode());
    out
}

fn transferred(asset: u32, from: u8, to: u8, amount: u128) -> Vec<u8> {
    let mut out = vec![ASSETS, TRANSFERRED];
    out.extend(here(asset));
    out.extend(account(from));
    out.extend(account(to));
    out.extend(amount.encode());
    out
}

fn created(asset: u32, creator: u8, owner: u8) -> Vec<u8> {
    // Assets.Created, an event of the pallet the reader doesn't read.
    let mut out = vec![ASSETS, 0];
    out.extend(here(asset));
    out.extend(account(creator));
    out.extend(account(owner));
    out
}

/// One event record: its phase (`0` applying extrinsic `n`, `2` initialising), the runtime event, no topics.
fn record(phase: Option<u32>, event: Vec<u8>) -> Vec<u8> {
    let mut out = match phase {
        Some(n) => {
            let mut p = vec![0u8];
            p.extend(n.encode());
            p
        }
        None => vec![2u8],
    };
    out.extend(event);
    out.extend(Compact(0u32).encode());
    out
}

/// `System.ExtrinsicSuccess`, of the normal class.
fn success() -> Vec<u8> {
    let mut out = vec![0u8, 0];
    out.extend(Compact(0u64).encode());
    out.extend(Compact(0u64).encode());
    out.extend([0u8, 0]);
    out
}

fn events(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Compact(records.len() as u32).encode();
    for r in records {
        out.extend(r);
    }
    out
}

fn hash_of(number: u64) -> String {
    format!("0x{number:064x}")
}

/// A fake chain: blocks by hash, a finalised head, and a count of what was asked.
struct Fake {
    blocks: HashMap<String, Block>,
    head: u64,
    fetched: Vec<u64>,
    broken: bool,
    /// Blocks from this number on are of another runtime.
    upgraded_at: Option<u64>,
    /// How long each block takes to give.
    delay: std::time::Duration,
    /// Each bound the chain set on the node: `true` for one set, `false` for one lifted.
    bounds: Vec<bool>,
    /// How many blocks were given, counted where the test can read it while the fake is in `serve`.
    seen: Arc<std::sync::atomic::AtomicUsize>,
}

impl Node for Fake {
    fn genesis_hash(&mut self) -> Result<String, String> {
        let all = pins::parse(pins::PINS).unwrap();
        Ok(pins::pin_of(&all, "kreivo-light.json")
            .unwrap()
            .genesis_hash
            .clone())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Ok(METADATA.to_vec())
    }
    fn database(&mut self) -> Result<String, String> {
        unreachable!()
    }
    fn spec_version(&mut self, hash: &str) -> Result<u32, String> {
        let number = self
            .blocks
            .get(hash)
            .ok_or_else(|| "no such block".to_owned())?
            .number;
        let pinned = pinned_spec();
        Ok(match self.upgraded_at {
            Some(at) if number >= at => pinned + 1,
            _ => pinned,
        })
    }
    fn finalized_head(&mut self) -> Result<String, String> {
        if self.broken {
            return Err("the client is gone".to_owned());
        }
        Ok(hash_of(self.head))
    }
    fn bound(&mut self, until: Option<std::time::Instant>) {
        self.bounds.push(until.is_some());
    }
    fn block(&mut self, hash: &str) -> Result<Block, String> {
        std::thread::sleep(self.delay);
        self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let block = self
            .blocks
            .get(hash)
            .cloned()
            .ok_or_else(|| "no such block".to_owned())?;
        self.fetched.push(block.number);
        Ok(block)
    }
}

/// The time of every block here.
const TIME: u64 = 1_700_000_000_000;

/// `Timestamp.set(TIME)`, the extrinsic each block ends with.
fn set_time() -> Vec<u8> {
    let mut body = vec![0x05, 2, 0];
    body.extend(Compact(TIME).encode());
    let mut out = Compact(body.len() as u32).encode();
    out.extend(body);
    out
}

fn extrinsic_of(number: u64) -> Vec<u8> {
    number.to_le_bytes().to_vec()
}

/// Blocks `from..=to`; block `n` has one extrinsic and, in it, a transfer of asset 101 from account 1 to account
/// `n % 200`'s, of `n` units; block 7 of the range has none.
fn chain(from: u64, to: u64) -> Fake {
    let mut blocks = HashMap::new();
    for n in from..=to {
        let records = vec![
            record(Some(0), created(101, 1, 1)),
            record(Some(0), transferred(101, 1, (n % 200) as u8, u128::from(n))),
            record(Some(0), success()),
            record(Some(1), success()),
        ];
        blocks.insert(
            hash_of(n),
            Block {
                number: n,
                parent: hash_of(n.wrapping_sub(1)),
                extrinsics: vec![extrinsic_of(n), set_time()],
                events: events(&records),
                now: TIME.to_le_bytes().to_vec(),
            },
        );
    }
    Fake {
        blocks,
        head: to,
        fetched: Vec::new(),
        broken: false,
        upgraded_at: None,
        delay: std::time::Duration::ZERO,
        bounds: Vec::new(),
        seen: Arc::default(),
    }
}

fn who(n: u8) -> Id {
    Id::new(address::encode(&account(n))).unwrap()
}

fn of(
    reported: Option<PublicTransaction>,
    amount: &str,
    to: Option<Id>,
    from: Option<Id>,
) -> Asked {
    Asked::MovementOf {
        transaction: Id::new("core-tx").unwrap(),
        asset: Id::new("101").unwrap(),
        amount: Amount::new(amount).unwrap(),
        to,
        from,
        reported,
    }
}

fn report(number: u64) -> PublicTransaction {
    PublicTransaction {
        hash: transaction_hash(&extrinsic_of(number)),
        log_position: None,
    }
}

fn label(answered: &Answered) -> String {
    match answered {
        Answered::Unreadable { why } => why.as_str().to_owned(),
        other => panic!("not unreadable: {other:?}"),
    }
}

fn tied(answered: &Answered) -> Option<(String, String)> {
    match answered {
        Answered::MovementOf {
            movement: Some(t), ..
        } => Some((t.id.to_string(), t.destination.to_string())),
        _ => None,
    }
}

fn pinned_spec() -> u32 {
    pins::parse_metadata(pins::METADATA).unwrap().spec_version
}

fn start(window: u64) -> Chain {
    Chain::new(layout(), pinned_spec(), window, 1000)
}

// verifies: DEC-28
#[test]
fn a_reported_transaction_is_found_in_the_window_by_its_hash() {
    let mut node = chain(0, 110);
    let mut chain = start(50);
    let answered = chain
        .answer(&mut node, &of(Some(report(105)), "105", None, None))
        .unwrap();
    // Block 105, extrinsic 0, event 1 (the transfer follows the Created event).
    assert_eq!(
        tied(&answered),
        Some(("105-0-1".to_owned(), who(105).to_string()))
    );
}

// verifies: DEC-28
#[test]
fn without_a_report_both_addresses_and_the_exact_amount_find_it() {
    let mut node = chain(0, 110);
    let mut chain = start(50);
    let ask = of(None, "103", Some(who(103)), Some(who(1)));
    let answered = chain.answer(&mut node, &ask).unwrap();
    assert_eq!(tied(&answered).unwrap().0, "103-0-1");
    // Another amount is no movement: the fallback is a bounded window by its contract.
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert!(matches!(
        chain.answer(&mut node, &ask).unwrap(),
        Answered::MovementOf {
            movement: None,
            ambiguous: None
        }
    ));
}

// verifies: DEC-28
#[test]
fn a_finalised_block_is_read_once_and_the_window_follows_the_head() {
    let mut node = chain(0, 110);
    let mut chain = start(5);
    chain.refresh(&mut node).unwrap();
    assert_eq!(node.fetched, vec![110, 109, 108, 107, 106]);
    // The head moves on: only the new blocks are read.
    node.head = 112;
    node.blocks.extend(chain_blocks(111, 112));
    node.fetched.clear();
    chain.refresh(&mut node).unwrap();
    assert_eq!(node.fetched, vec![112, 111]);
    // Block 107 left the window (108..=112 are in it), block 108 is in.
    let status = |n: u64, chain: &mut Chain, node: &mut Fake| {
        chain
            .answer(
                node,
                &Asked::MovementStatus {
                    movement: Id::new(format!("{n}-0-1")).unwrap(),
                },
            )
            .unwrap()
    };
    assert_eq!(label(&status(107, &mut chain, &mut node)), "outside_window");
    assert!(matches!(
        status(108, &mut chain, &mut node),
        Answered::MovementStatus {
            standing: Standing::Final(_)
        }
    ));
}

fn chain_blocks(from: u64, to: u64) -> HashMap<String, Block> {
    chain(from, to).blocks
}

// verifies: DEC-28
#[test]
fn a_status_is_final_unknown_or_unreadable_by_where_the_block_stands() {
    let mut node = chain(0, 110);
    let mut chain = start(50);
    let mut status = |id: &str| {
        chain
            .answer(
                &mut node,
                &Asked::MovementStatus {
                    movement: Id::new(id).unwrap(),
                },
            )
            .unwrap()
    };
    match status("104-0-1") {
        Answered::MovementStatus {
            standing: Standing::Final(m),
        } => {
            assert_eq!(m.asset.as_str(), "101");
            assert_eq!(m.amount.as_str(), "104");
            assert_eq!(m.destination, who(104));
        }
        other => panic!("{other:?}"),
    }
    // A block in the window with no such movement (event 0 is the Created event, not a transfer).
    assert!(matches!(
        status("104-0-0"),
        Answered::MovementStatus {
            standing: Standing::Unknown(_)
        }
    ));
    // Not final yet, and not readable: never "pending" nor "unknown" about a block the reader has not read.
    assert_eq!(label(&status("111-0-1")), "block_not_final");
    assert_eq!(label(&status("60-0-1")), "outside_window");
    // Another spelling of a movement is refused, never "unknown".
    assert_eq!(label(&status("0104-0-1")), "non_canonical_spelling");
    assert_eq!(label(&status("104-0")), "non_canonical_spelling");
}

// verifies: DEC-28
#[test]
fn a_report_the_window_does_not_hold_is_unreadable_not_false() {
    let mut node = chain(0, 110);
    let mut chain = start(5);
    // Block 100 is before the window: its transaction can't be told from one that never was.
    let answered = chain
        .answer(&mut node, &of(Some(report(100)), "100", None, None))
        .unwrap();
    assert_eq!(label(&answered), "report_not_in_window");
    // A transaction the window holds, whose transfer is not the one asked, is "no movement".
    let answered = chain
        .answer(&mut node, &of(Some(report(108)), "500", None, None))
        .unwrap();
    assert!(matches!(
        answered,
        Answered::MovementOf {
            movement: None,
            ambiguous: None
        }
    ));
}

// verifies: DEC-28
#[test]
fn spellings_that_are_not_canonical_are_refused_before_matching() {
    let mut node = chain(0, 110);
    let mut chain = start(50);
    let mut ask = |q: Asked| label(&chain.answer(&mut node, &q).unwrap());
    // An address in another prefix.
    let other_prefix =
        Id::new("5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY".to_owned()).unwrap();
    assert_eq!(
        ask(of(None, "103", Some(other_prefix), Some(who(1)))),
        "non_canonical_spelling"
    );
    // An asset with a leading zero.
    let Asked::MovementOf {
        transaction,
        amount,
        to,
        from,
        reported,
        ..
    } = of(None, "103", Some(who(103)), Some(who(1)))
    else {
        unreachable!()
    };
    assert_eq!(
        ask(Asked::MovementOf {
            transaction,
            asset: Id::new("0101").unwrap(),
            amount,
            to,
            from,
            reported,
        }),
        "non_canonical_spelling"
    );
    // A transaction hash in upper case.
    let mut upper = report(105);
    upper.hash = upper.hash.to_uppercase().replace("0X", "0x");
    assert_eq!(
        ask(of(Some(upper), "105", None, None)),
        "non_canonical_spelling"
    );
    // No report and one address: an invalid question.
    assert_eq!(
        ask(of(None, "103", Some(who(103)), None)),
        "invalid_question"
    );
}

fn status_of(n: u64, chain: &mut Chain, node: &mut Fake) -> Answered {
    chain
        .answer(
            node,
            &Asked::MovementStatus {
                movement: Id::new(format!("{n}-0-1")).unwrap(),
            },
        )
        .unwrap()
}

fn is_final(answered: &Answered) -> bool {
    matches!(
        answered,
        Answered::MovementStatus {
            standing: Standing::Final(_)
        }
    )
}

// verifies: DEC-28
#[test]
fn a_client_that_cannot_give_a_block_at_all_is_an_error_never_an_empty_window() {
    let mut node = chain(0, 110);
    let mut chain = start(50);
    node.broken = true;
    assert!(
        chain
            .answer(&mut node, &of(Some(report(105)), "105", None, None))
            .is_err()
    );
}

// verifies: DEC-28
#[test]
fn a_block_missing_deep_in_the_walk_keeps_what_was_read_above_it_and_never_leaves_a_hole() {
    let mut node = chain(0, 110);
    node.blocks.remove(&hash_of(105));
    let mut chain = start(50);
    // Blocks 110 down to 106 are read and kept; 105 is not there, so the walk ends and says so.
    chain.refresh(&mut node).unwrap();
    assert!(chain.take_log().iter().any(|l| l.contains("in part")));
    assert!(is_final(&status_of(106, &mut chain, &mut node)));
    assert_eq!(
        label(&status_of(104, &mut chain, &mut node)),
        "outside_window"
    );
    // The window is not full, so a fallback search that finds nothing can't say "no movement".
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert_eq!(
        label(&chain.answer(&mut node, &ask).unwrap()),
        "window_filling"
    );
}

// verifies: DEC-28
#[test]
fn a_full_window_that_stops_below_the_head_cannot_say_no_movement() {
    let mut node = chain(0, 110);
    let mut chain = Chain::new(layout(), pinned_spec(), 8, 1000);
    chain.refresh(&mut node).unwrap();
    assert!(chain.is_full() && chain.is_current());
    // The head moves on and the client can't give its block: the window is full but stops at 110, below 111.
    node.blocks.extend(chain_blocks(111, 111));
    node.blocks.remove(&hash_of(111));
    node.head = 111;
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert_eq!(
        label(&chain.answer(&mut node, &ask).unwrap()),
        "window_behind"
    );
    // What the held blocks hold is still found.
    let answered = chain
        .answer(&mut node, &of(Some(report(105)), "105", None, None))
        .unwrap();
    assert_eq!(tied(&answered).unwrap().0, "105-0-1");
    // A search that names no transaction can't call even one match unique from a window behind the head.
    let ask = of(None, "105", Some(who(105)), Some(who(1)));
    assert_eq!(
        label(&chain.answer(&mut node, &ask).unwrap()),
        "window_behind"
    );
    // A head block that does not decode is the same.
    node.blocks.insert(
        hash_of(111),
        Block {
            number: 111,
            parent: hash_of(110),
            extrinsics: vec![],
            events: vec![0xff],
            now: TIME.to_le_bytes().to_vec(),
        },
    );
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert_eq!(
        label(&chain.answer(&mut node, &ask).unwrap()),
        "window_behind"
    );
}

// verifies: DEC-28
#[test]
fn a_block_of_another_runtime_is_not_decoded_with_the_pinned_layout() {
    let mut node = chain(0, 110);
    // A runtime upgrade at block 108: blocks 108 to 110 are of the next runtime, whose events may not decode as pinned.
    node.upgraded_at = Some(108);
    let mut chain = start(50);
    // The head's block is of the other runtime, so nothing is read above the upgrade, and nothing is held.
    let refused = chain
        .answer(&mut node, &of(Some(report(105)), "105", None, None))
        .unwrap_err();
    assert!(refused.contains("spec_version"), "{refused}");
    // Once the upgrade is past and the head is of the pinned runtime again (a fake of a runtime that was not
    // upgraded), blocks are read as before.
    node.upgraded_at = None;
    assert!(
        chain
            .answer(&mut node, &of(Some(report(105)), "105", None, None))
            .is_ok()
    );
}

// verifies: DEC-28
#[test]
fn a_reader_that_reads_faster_than_the_head_moves_keeps_up_across_idle_refreshes() {
    // Three blocks a refresh against two new blocks between refreshes: a light client's pace against the chain's.
    let mut node = chain(0, 30);
    let mut chain = Chain::new(layout(), pinned_spec(), 20, 3);
    let mut head = 30;
    let mut rounds = 0;
    while !(chain.is_full() && chain.is_current()) {
        rounds += 1;
        assert!(rounds < 60, "the window never caught up with the head");
        node.blocks.extend(chain_blocks(head + 1, head + 2));
        head += 2;
        node.head = head;
        chain.refresh(&mut node).unwrap();
    }
    // It is a full window up to the head, and a search that finds nothing may say so.
    assert!(is_final(&status_of(head, &mut chain, &mut node)));
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert!(matches!(
        chain.answer(&mut node, &ask).unwrap(),
        Answered::MovementOf {
            movement: None,
            ambiguous: None
        }
    ));
}

// verifies: DEC-28
#[test]
fn an_idle_cycle_can_read_more_blocks_than_the_chain_makes_in_it() {
    // A block every 2.08 s, and a light client taken to read three a second. A cycle is the wait and then the read.
    const BLOCK_SECONDS: f64 = 2.08;
    const READ_PER_SECOND: f64 = 3.0;
    // What a cycle can read is at least half as much again as what is made in it.
    const MARGIN: f64 = 1.5;
    let read = READ_PER_SECOND * IDLE_READ_TIME.as_secs_f64();
    let made = (REFRESH_EVERY + IDLE_READ_TIME).as_secs_f64() / BLOCK_SECONDS;
    assert!(
        read >= MARGIN * made,
        "an idle cycle reads {read:.2} blocks while the chain makes {made:.2}"
    );
}

// verifies: DEC-28
#[test]
#[ignore = "a measurement, not a check"]
fn reading_while_idle_keeps_up_with_the_chain_at_a_light_clients_pace() {
    // The same on a clock, twenty times faster than on the network: the waits between reads and the time each may run
    // are the serving loop's. It sleeps, so a slow machine can fail it with nothing wrong. Run with
    // `cargo test --test read -- --ignored --nocapture`.
    const SCALE: u32 = 20;
    let block_time = Duration::from_millis(2080) / SCALE;
    let mut node = chain(0, 400);
    let first = 200;
    node.head = first;
    let mut chain = Chain::new(layout(), pinned_spec(), WINDOW, BUDGET);
    while !chain.is_full() {
        chain.refresh(&mut node).unwrap();
    }
    node.delay = Duration::from_secs(1) / 3 / SCALE;
    let started = Instant::now();
    while node.head < first + 60 {
        std::thread::sleep(REFRESH_EVERY / SCALE);
        node.head = first + (started.elapsed().as_nanos() / block_time.as_nanos()) as u64;
        chain
            .refresh_within(&mut node, IDLE_READ_TIME / SCALE)
            .unwrap();
    }
    let read: HashSet<u64> = node.fetched.iter().copied().collect();
    let missing: Vec<u64> = (first + 1..=node.head)
        .filter(|n| !read.contains(n))
        .collect();
    assert!(
        missing.len() <= 4,
        "the reads fell behind the head: {missing:?} not read"
    );
}

// verifies: DEC-28
#[test]
fn blocks_read_while_the_head_ran_ahead_are_never_thrown_away() {
    let mut node = chain(0, 30);
    let mut chain = Chain::new(layout(), pinned_spec(), 60, 3);
    chain.refresh(&mut node).unwrap();
    // 30, 29, 28 are held. The head runs twenty ahead, and the next refresh reads three of the new ones.
    node.blocks.extend(chain_blocks(31, 50));
    node.head = 50;
    chain.refresh(&mut node).unwrap();
    assert_eq!(node.fetched[3..], [50, 49, 48]);
    // The old blocks are still held and still answer, beside the new ones, with the blocks between not yet read (each
    // question reads three more from the top run's bottom, so the gap is still wide at the third).
    assert!(is_final(&status_of(29, &mut chain, &mut node)));
    assert!(is_final(&status_of(49, &mut chain, &mut node)));
    assert_eq!(
        label(&status_of(35, &mut chain, &mut node)),
        "history_unavailable"
    );
    // The gap fills and the runs join, with no block read twice.
    for _ in 0..10 {
        chain.refresh(&mut node).unwrap();
    }
    assert!(is_final(&status_of(35, &mut chain, &mut node)));
    let mut sorted = node.fetched.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), node.fetched.len());
}

// verifies: DEC-28
#[test]
fn a_head_that_moves_far_ahead_restarts_the_window_which_then_says_it_is_filling() {
    let mut node = chain(0, 200);
    let mut chain = Chain::new(layout(), pinned_spec(), 100, 10);
    for _ in 0..10 {
        chain.refresh(&mut node).unwrap();
    }
    assert!(chain.is_full() && chain.is_current());
    // The head runs more than a budget ahead between two questions: the window starts again from the new head.
    node.blocks.extend(chain_blocks(201, 260));
    node.head = 260;
    chain.refresh(&mut node).unwrap();
    assert!(!chain.is_full());
    assert!(is_final(&status_of(260, &mut chain, &mut node)));
    // The blocks held are the new ones; a search that finds nothing can't say "no movement" yet.
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert_eq!(
        label(&chain.answer(&mut node, &ask).unwrap()),
        "window_filling"
    );
    // And it fills again, a budget at a time.
    for _ in 0..10 {
        chain.refresh(&mut node).unwrap();
    }
    assert!(chain.is_full() && chain.is_current());
}

// verifies: DEC-28
#[test]
fn blocks_that_are_not_a_chain_end_the_walk_where_they_break() {
    let mut node = chain(0, 110);
    // Block 108's parent hash points at block 106.
    node.blocks.get_mut(&hash_of(108)).unwrap().parent = hash_of(106);
    let mut chain = start(50);
    chain.refresh(&mut node).unwrap();
    assert!(!chain.take_log().is_empty());
    assert!(is_final(&status_of(108, &mut chain, &mut node)));
    assert_eq!(
        label(&status_of(107, &mut chain, &mut node)),
        "outside_window"
    );
}

// verifies: DEC-28
#[test]
fn a_window_is_filled_a_budget_at_a_time_and_never_more_than_it_holds() {
    let mut node = chain(0, 110);
    let mut chain = Chain::new(layout(), pinned_spec(), 8, 3);
    chain.refresh(&mut node).unwrap();
    assert_eq!(node.fetched, vec![110, 109, 108]);
    assert!(!chain.is_full());
    chain.refresh(&mut node).unwrap();
    chain.refresh(&mut node).unwrap();
    // Eight blocks, 103 to 110, and no more: the third refresh stops when the window is full.
    assert_eq!(node.fetched.len(), 8);
    assert!(chain.is_full());
    assert!(is_final(&status_of(103, &mut chain, &mut node)));
    assert_eq!(
        label(&status_of(102, &mut chain, &mut node)),
        "outside_window"
    );
    // A full window says "no movement" of what it does not hold.
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    assert!(matches!(
        chain.answer(&mut node, &ask).unwrap(),
        Answered::MovementOf {
            movement: None,
            ambiguous: None
        }
    ));
}

// verifies: DEC-28
#[test]
fn several_matches_are_ambiguous_with_the_candidates_named() {
    let mut node = chain(0, 110);
    // Two transfers in block 104's one extrinsic, equal in everything the question names.
    let records = vec![
        record(Some(0), transferred(101, 1, 4, 7)),
        record(Some(0), transferred(101, 1, 4, 7)),
        record(Some(0), success()),
        record(Some(1), success()),
    ];
    node.blocks.get_mut(&hash_of(104)).unwrap().events = events(&records);
    let mut chain = start(50);
    let answered = chain
        .answer(&mut node, &of(Some(report(104)), "7", None, None))
        .unwrap();
    match answered {
        Answered::MovementOf {
            movement: None,
            ambiguous: Some(a),
        } => assert_eq!(
            a.candidates.iter().map(|c| c.as_str()).collect::<Vec<_>>(),
            vec!["104-0-0", "104-0-1"]
        ),
        other => panic!("{other:?}"),
    }
}

// verifies: DEC-28
#[test]
fn the_fixture_is_the_pinned_metadata() {
    assert_eq!(sha256_hex(METADATA), pinned());
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// verifies: DEC-28
#[test]
fn a_checked_reader_answers_movement_questions_from_the_blocks_it_reads() {
    use rutent_contracts::reader::{
        GenesisHash, NetworkIdentity, ReaderQuestion, RequestId, TrustRule,
    };
    use rutent_contracts::router_api::{Timestamp, Version};
    use rutent_reader_host::wire::{FromReader, ToReader, read_frame, write_frame};
    use rutent_reader_kreivo::serve::{Settings, serve};

    let genesis = Node::genesis_hash(&mut chain(0, 0)).unwrap();
    let question = |n: u8, asked: Asked| ToReader::Question {
        question: ReaderQuestion {
            request: RequestId::from_random([n; 16]).unwrap(),
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            deadline: Timestamp::new("2026-12-06T12:00:00Z").unwrap(),
            asked,
        },
    };
    let items = [
        ToReader::Start {
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::GenesisHash {
                hash: GenesisHash::new(&genesis).unwrap(),
            },
            trust: TrustRule::LightClient(Default::default()),
            light_client: None,
        },
        question(
            1,
            Asked::MovementStatus {
                movement: Id::new("5-0-1").unwrap(),
            },
        ),
        question(2, of(Some(report(5)), "5", None, None)),
        question(3, of(Some(report(5)), "5", Some(who(1)), None)),
    ];
    let mut input = Vec::new();
    for item in &items {
        write_frame(&mut input, &serde_json::to_vec(item).unwrap()).unwrap();
    }
    let pins = pins::parse(pins::PINS).unwrap();
    let now = pins.iter().filter_map(|p| p.checkpoint_at).max().unwrap() + 86_400;
    let sink = Sink::default();
    let node = chain(0, 5);
    serve(
        Cursor::new(input),
        sink.clone(),
        &Settings::new(Some(now)),
        |_, _| Ok(node),
    )
    .unwrap();
    let mut cursor = Cursor::new(sink.0.lock().unwrap().clone());
    let mut answers = Vec::new();
    while let Some(frame) = read_frame(&mut cursor, 1 << 24).unwrap() {
        if let FromReader::Answer { answer } = serde_json::from_slice(&frame).unwrap() {
            answers.push(answer);
        }
    }
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0]["answer"]["answer"], "movement_status");
    assert_eq!(answers[0]["answer"]["standing"]["status"], "final");
    assert_eq!(answers[1]["answer"]["answer"], "movement_of");
    assert_eq!(answers[1]["answer"]["movement"]["id"], "5-0-1");
    // A `to` that is not the one the transfer reached: the transaction is read, and holds no such movement.
    assert!(answers[2]["answer"]["movement"].is_null());
}

// verifies: DEC-28
#[test]
fn a_refresh_ends_within_its_time_and_keeps_what_it_read() {
    let mut node = chain(0, 110);
    node.delay = std::time::Duration::from_millis(20);
    let mut chain = Chain::new(layout(), pinned_spec(), 100, 1000);
    let began = std::time::Instant::now();
    chain
        .refresh_within(&mut node, std::time::Duration::from_millis(100))
        .unwrap();
    // About five blocks fit in 100 ms; certainly not all hundred.
    assert!(began.elapsed() < std::time::Duration::from_secs(2));
    assert!(
        !node.fetched.is_empty() && node.fetched.len() < 20,
        "{:?}",
        node.fetched
    );
    assert!(chain.take_log().iter().any(|l| l.contains("out of time")));
    // The node was bounded for the refresh and freed after it.
    assert_eq!(node.bounds, vec![true, false]);
    // What was read stays, and the next refresh goes on from there.
    let first = node.fetched.len();
    chain
        .refresh_within(&mut node, std::time::Duration::from_millis(100))
        .unwrap();
    assert!(node.fetched.len() > first);
    assert!(is_final(&status_of(110, &mut chain, &mut node)));
}

// verifies: DEC-28
#[test]
fn an_idle_reader_reads_new_blocks_on_its_timer() {
    use rutent_contracts::reader::{GenesisHash, NetworkIdentity, TrustRule};
    use rutent_contracts::router_api::Version;
    use rutent_reader_host::wire::{ToReader, write_frame};
    use rutent_reader_kreivo::serve::{Settings, serve};
    use std::sync::atomic::Ordering;

    struct Feed(std::sync::mpsc::Receiver<Vec<u8>>, Cursor<Vec<u8>>);
    impl std::io::Read for Feed {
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

    let node = chain(0, 30);
    let seen = node.seen.clone();
    let genesis = Node::genesis_hash(&mut chain(0, 0)).unwrap();
    let mut first = Vec::new();
    write_frame(
        &mut first,
        &serde_json::to_vec(&ToReader::Start {
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::GenesisHash {
                hash: GenesisHash::new(&genesis).unwrap(),
            },
            trust: TrustRule::LightClient(Default::default()),
            light_client: None,
        })
        .unwrap(),
    )
    .unwrap();
    let pins = pins::parse(pins::PINS).unwrap();
    let now = pins.iter().filter_map(|p| p.checkpoint_at).max().unwrap() + 86_400;
    let settings = Settings {
        refresh_every: std::time::Duration::from_millis(20),
        ..Settings::new(Some(now))
    };
    let (feed, input) = std::sync::mpsc::channel();
    let sink = Sink::default();
    let served = std::thread::spawn(move || {
        serve(
            Feed(input, Cursor::new(Vec::new())),
            sink,
            &settings,
            |_, _| Ok(node),
        )
    });
    feed.send(first).unwrap();
    // No question is asked, and the blocks are read all the same.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while seen.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(feed);
    served.join().unwrap().unwrap();
    assert!(
        seen.load(Ordering::SeqCst) > 0,
        "no block was read while idle"
    );
}

// verifies: DEC-28
#[test]
fn a_cold_window_bigger_than_the_time_answers_window_filling_within_it() {
    let mut node = chain(0, 110);
    node.delay = std::time::Duration::from_millis(20);
    let mut chain = Chain::new(layout(), pinned_spec(), 100, 1000)
        .with_time(std::time::Duration::from_millis(150));
    let ask = of(None, "9999", Some(who(103)), Some(who(1)));
    let began = std::time::Instant::now();
    let answered = chain.answer(&mut node, &ask).unwrap();
    // Answered from what could be read in the time, not after the whole window: the host would have killed a reader
    // that took longer than its hang limit.
    assert!(began.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(label(&answered), "window_filling");
    // The next question resumes from what was read.
    let first = node.fetched.len();
    chain.answer(&mut node, &ask).unwrap();
    assert!(node.fetched.len() > first);
    assert!(node.fetched[first] < node.fetched[first - 1]);
}

// verifies: DEC-28
#[test]
fn a_match_from_a_window_not_yet_full_is_not_called_unique() {
    let mut node = chain(0, 110);
    node.delay = std::time::Duration::ZERO;
    let mut chain = Chain::new(layout(), pinned_spec(), 100, 5);
    // Five blocks read: 106 to 110. Block 108's transfer is there, and may have an identical twin in the unread part.
    let ask = of(None, "108", Some(who(108)), Some(who(1)));
    assert_eq!(
        label(&chain.answer(&mut node, &ask).unwrap()),
        "window_filling"
    );
    // The same transfer asked by its reported transaction is found at once: it lies in one block, which is held.
    let answered = chain
        .answer(&mut node, &of(Some(report(108)), "108", None, None))
        .unwrap();
    assert_eq!(tied(&answered).unwrap().0, "108-0-1");
}
