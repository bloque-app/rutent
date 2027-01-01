//! An answer while the filler appends to the log (`DEC-28`). No sleeps: the filler's step runs where the answering
//! thread lets go of the log.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use rutent_contracts::provider_role::PublicTransaction;
use rutent_contracts::router_api::Amount;

use super::*;
use crate::blocklog::{Class, ExtrinsicKind, RETAIN};
use crate::movement::{Kind, movement_id};
use crate::pins;

const METADATA: &[u8] = include_bytes!("../../tests/fixtures/kreivo-metadata-41816076.scale");

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "kreivo-race-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Dir(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hash_of(number: u64) -> String {
    format!("0x{number:064x}")
}

fn the_extrinsic() -> String {
    format!("0x{}", "ab".repeat(32))
}

fn block(number: u64, extrinsics: Vec<Extrinsic>) -> Logged {
    Logged {
        number,
        hash: hash_of(number),
        parent: hash_of(number - 1),
        spec_version: 1,
        extrinsics,
        transfers: Vec::new(),
        time_ms: number * 6_000,
    }
}

/// The one extrinsic these tests ask about, which they put in two blocks. Any extrinsic can be: an unsigned one, and a
/// signed one too, once its emptied account's nonce starts again.
fn included(failed: bool) -> Vec<Extrinsic> {
    vec![Extrinsic {
        index: 1,
        hash: the_extrinsic(),
        kind: ExtrinsicKind::Other,
        class: Class::Normal,
        error: failed.then(|| vec![0, 0]),
    }]
}

/// A reader at the head of a log that holds `blocks`, which need not be all up to the head.
fn reader(dir: &Dir, blocks: &[Logged]) -> Chain {
    let mut log = Log::open_with(&dir.0, 100, RETAIN).unwrap();
    for block in blocks {
        log.append(block).unwrap();
    }
    let pin = pins::parse_metadata(pins::METADATA).unwrap();
    let layout = Layout::from_metadata(METADATA, &pin.sha256).unwrap();
    let mut chain = Chain::new(layout, pin.spec_version, 200, 50).with_log(log);
    let head = blocks.last().map_or(1, |b| b.number);
    chain.head = Some(hash_of(head));
    chain.by_hash.insert(hash_of(head), head);
    chain
}

/// Has the filler append `block` the next time the log is let go.
fn filled_meanwhile(chain: &Chain, block: Logged) {
    let log = chain.shared_log().unwrap();
    released::NEXT.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || locked(&log).append(&block).unwrap()));
    });
}

/// Block 2, where the extrinsic succeeded and moved what [`report`] asks about.
fn moved_five() -> Logged {
    let mut held = block(2, included(false));
    held.transfers = vec![Transfer {
        kind: Kind::Transferred,
        id: movement_id(2, 1, 0).unwrap(),
        transaction: the_extrinsic(),
        position: 0,
        asset: Id::new("101").unwrap(),
        amount: Amount::new("5").unwrap(),
        from: None,
        to: Some(who()),
    }];
    held
}

fn label(answered: &Answered) -> &str {
    match answered {
        Answered::Unreadable { why } => why.as_str(),
        _ => panic!("not unreadable: {answered:?}"),
    }
}

// verifies: DEC-28
#[test]
fn a_block_filled_while_answering_is_not_a_range_that_lacks_its_transaction() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, Vec::new()), block(3, Vec::new())]);
    filled_meanwhile(&chain, block(2, included(false)));
    // The answer is of the moment the log was read, when block 2 was missing.
    assert_eq!(
        label(&chain.read_of(&the_extrinsic())),
        "history_unavailable"
    );
    assert!(matches!(
        chain.read_of(&the_extrinsic()),
        Answered::TransactionRead {
            read: Reading::Final { block: 2, .. }
        }
    ));
}

// verifies: DEC-28
#[test]
fn a_failed_transaction_is_not_final_while_the_block_that_has_it_again_is_filled() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, included(true)), block(3, Vec::new())]);
    filled_meanwhile(&chain, block(2, included(false)));
    assert_eq!(
        label(&chain.read_of(&the_extrinsic())),
        "history_unavailable"
    );
    assert_eq!(label(&chain.read_of(&the_extrinsic())), "hash_not_unique");
}

fn who() -> Id {
    Id::new("somebody").unwrap()
}

/// A `movement_of` that reports the extrinsic: 5 units of asset 101 to [`who`].
fn report() -> Asked {
    Asked::MovementOf {
        transaction: Id::new("core-1").unwrap(),
        asset: Id::new("101").unwrap(),
        amount: Amount::new("5").unwrap(),
        to: Some(who()),
        from: None,
        reported: Some(PublicTransaction {
            hash: the_extrinsic(),
            log_position: None,
        }),
    }
}

// verifies: DEC-28
#[test]
fn a_report_filled_while_answering_is_not_said_to_be_outside_what_is_held() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, Vec::new()), block(3, Vec::new())]);
    filled_meanwhile(&chain, block(2, included(false)));
    assert_eq!(
        label(&chain.answer_refreshed(&report())),
        "history_unavailable"
    );
}

// verifies: DEC-28
#[test]
fn a_report_that_moved_nothing_is_not_none_while_a_block_that_may_have_it_again_is_missing() {
    let dir = Dir::new();
    // The same extrinsic in blocks 1 and 2: in the first it moved nothing, and the second is not held.
    let mut chain = reader(&dir, &[block(1, included(true)), block(3, Vec::new())]);
    assert_eq!(
        label(&chain.answer_refreshed(&report())),
        "history_unavailable"
    );
    let log = chain.shared_log().unwrap();
    locked(&log).append(&moved_five()).unwrap();
    assert!(matches!(
        chain.answer_refreshed(&report()),
        Answered::MovementOf {
            movement: Some(_),
            ..
        }
    ));
}

// verifies: DEC-28
#[test]
fn a_report_that_moved_something_else_is_not_none_while_a_block_is_missing() {
    let dir = Dir::new();
    let mut other = moved_five();
    other.transfers[0].amount = Amount::new("4").unwrap();
    other.number = 1;
    other.hash = hash_of(1);
    other.parent = hash_of(0);
    other.transfers[0].id = movement_id(1, 1, 0).unwrap();
    let mut chain = reader(&dir, &[other, block(3, Vec::new())]);
    assert_eq!(
        label(&chain.answer_refreshed(&report())),
        "history_unavailable"
    );
    let log = chain.shared_log().unwrap();
    locked(&log).append(&block(2, Vec::new())).unwrap();
    // With nothing missing the report is answered: it moved no such thing.
    assert!(matches!(
        chain.answer_refreshed(&report()),
        Answered::MovementOf {
            movement: None,
            ambiguous: None
        }
    ));
}

/// Has the filler find its conflict, after the refresh and before the answer.
fn conflict_found(chain: &Chain) {
    locked(&chain.shared_log().unwrap()).fail(Fault::Conflict(2));
}

// verifies: DEC-28
#[test]
fn a_log_the_filler_found_in_conflict_answers_no_transaction_read() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, included(false))]);
    conflict_found(&chain);
    let why = Fault::Conflict(2).label().unwrap();
    assert_eq!(label(&chain.read_of(&the_extrinsic())), why);
    assert!(chain.stopped().is_some());
}

// verifies: DEC-28
#[test]
fn a_log_the_filler_found_in_conflict_answers_no_report() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, Vec::new()), moved_five()]);
    conflict_found(&chain);
    assert_eq!(
        label(&chain.answer_refreshed(&report())),
        Fault::Conflict(2).label().unwrap()
    );
}

// verifies: DEC-28
#[test]
fn a_log_the_filler_found_in_conflict_answers_no_movement_status() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, Vec::new()), moved_five()]);
    conflict_found(&chain);
    let status = Asked::MovementStatus {
        movement: movement_id(2, 1, 0).unwrap(),
    };
    assert_eq!(
        label(&chain.answer_refreshed(&status)),
        Fault::Conflict(2).label().unwrap()
    );
}

// verifies: DEC-28
#[test]
fn a_log_told_to_begin_above_the_head_says_so_and_names_no_range() {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[]);
    let log = chain.shared_log().unwrap();
    locked(&log).set_floor(1000).unwrap();
    for number in 451..=500 {
        locked(&log).append(&block(number, Vec::new())).unwrap();
    }
    chain.head = Some(hash_of(500));
    chain.by_hash.insert(hash_of(500), 500);
    assert_eq!(
        label(&chain.read_of(&the_extrinsic())),
        "read_from_block_not_reached"
    );
}

/// A node whose head is the one held, and during whose refresh the filler finds its conflict.
struct Conflicting {
    head: String,
    log: Arc<Mutex<Log>>,
}

impl Node for Conflicting {
    fn genesis_hash(&mut self) -> Result<String, String> {
        unreachable!("a refresh does not ask")
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        unreachable!("a refresh does not ask")
    }
    fn database(&mut self) -> Result<String, String> {
        unreachable!("a refresh does not ask")
    }
    fn finalized_head(&mut self) -> Result<String, String> {
        locked(&self.log).fail(Fault::Conflict(2));
        Ok(self.head.clone())
    }
}

fn account(n: u8) -> Id {
    Id::new(address::encode(&[n; 32])).unwrap()
}

/// A `movement_of` with no report, for 5 units of asset 101 between two accounts.
fn unreported() -> Asked {
    Asked::MovementOf {
        transaction: Id::new("core-1").unwrap(),
        asset: Id::new("101").unwrap(),
        amount: Amount::new("5").unwrap(),
        to: Some(account(1)),
        from: Some(account(2)),
        reported: None,
    }
}

/// Asks [`unreported`] of a reader whose window is full and current, holding `transfers`, while the filler finds its
/// conflict during the question's refresh.
fn search_as_the_conflict_is_found(transfers: Vec<Transfer>) {
    let dir = Dir::new();
    let mut chain = reader(&dir, &[block(1, Vec::new())]);
    chain.window = 1;
    chain.segments = vec![Segment {
        blocks: BTreeMap::from([(1, (hash_of(1), transfers))]),
        below: Some(hash_of(0)),
    }];
    let mut node = Conflicting {
        head: hash_of(1),
        log: chain.shared_log().unwrap(),
    };
    let answered = chain.answer(&mut node, &unreported()).unwrap();
    assert_eq!(label(&answered), Fault::Conflict(2).label().unwrap());
    assert!(chain.stopped().is_some());
}

// verifies: DEC-28
#[test]
fn a_conflict_found_during_the_refresh_keeps_a_search_from_saying_none() {
    search_as_the_conflict_is_found(Vec::new());
}

// verifies: DEC-28
#[test]
fn a_conflict_found_during_the_refresh_keeps_a_search_from_tying_a_movement() {
    search_as_the_conflict_is_found(vec![Transfer {
        kind: Kind::Transferred,
        id: movement_id(1, 1, 0).unwrap(),
        transaction: the_extrinsic(),
        position: 0,
        asset: Id::new("101").unwrap(),
        amount: Amount::new("5").unwrap(),
        from: Some(account(2)),
        to: Some(account(1)),
    }]);
}

/// A log that lacks nothing, blocks 1 to 3, the first holding `extrinsics`.
fn whole_log(dir: &Dir, extrinsics: Vec<Extrinsic>) -> Chain {
    reader(
        dir,
        &[
            block(1, extrinsics),
            block(2, Vec::new()),
            block(3, Vec::new()),
        ],
    )
}

/// A run of the window of one block.
fn run(number: u64) -> Segment {
    Segment {
        blocks: BTreeMap::from([(number, (hash_of(number), Vec::new()))]),
        below: Some(hash_of(number - 1)),
    }
}

/// What the log holds would be `not_seen`, or `final` failed; `lacking` has the window alone say a block is missing.
fn neither_not_seen_nor_failed(lacking: impl Fn(&mut Chain)) {
    for extrinsics in [Vec::new(), included(true)] {
        let dir = Dir::new();
        let mut chain = whole_log(&dir, extrinsics);
        assert!(matches!(
            chain.read_of(&the_extrinsic()),
            Answered::TransactionRead { .. }
        ));
        lacking(&mut chain);
        assert_eq!(
            label(&chain.read_of(&the_extrinsic())),
            "history_unavailable"
        );
    }
}

// verifies: DEC-28
#[test]
fn a_head_not_reached_is_a_missing_block_though_the_log_lacks_none() {
    neither_not_seen_nor_failed(|chain| chain.head = Some(hash_of(4)));
}

// verifies: DEC-28
#[test]
fn two_runs_of_the_window_are_a_missing_block_though_the_log_lacks_none() {
    neither_not_seen_nor_failed(|chain| chain.segments = vec![run(3), run(1)]);
}
