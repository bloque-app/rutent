//! An answer while the filler appends to the log (`DEC-28`). No sleeps: the filler's step runs where the answering
//! thread lets go of the log.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use rutent_contracts::provider_role::PublicTransaction;
use rutent_contracts::router_api::Amount;

use super::*;
use crate::blocklog::{Class, ExtrinsicKind, RETAIN};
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

/// The one extrinsic these tests ask about, unsigned, so that it can be in two blocks.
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
