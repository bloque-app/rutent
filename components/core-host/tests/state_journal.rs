//! The providers' state journal (`T-031-11`): conditional writes, durable before they are answered, acknowledged by a
//! majority of the replica set, fenced by the term.

use std::cell::RefCell;
use std::rc::Rc;

use rutent_contracts::module_interface::StateBounds;
use rutent_core_audit::log::store::{MemoryStore, Store, StoreError};
use rutent_core_host::settings::{ProviderState, StateProfile};
use rutent_core_host::state_journal::{JournalRefused, StateJournal, TakeoverRefused};
use rutent_prov::module::types::StateWrite;
use rutent_prov::proxy::{NoState, StateStore};

/// A store whose records the test keeps a handle on, and that can be made to fail.
#[derive(Clone, Default)]
struct Shared {
    records: Rc<RefCell<Vec<Vec<u8>>>>,
    down: Rc<RefCell<bool>>,
}

impl Store for Shared {
    fn append(&mut self, record: &[u8]) -> Result<(), StoreError> {
        if *self.down.borrow() {
            return Err(StoreError::Unavailable("down".into()));
        }
        self.records.borrow_mut().push(record.to_vec());
        Ok(())
    }

    fn records(&mut self) -> Result<Vec<Vec<u8>>, StoreError> {
        Ok(self.records.borrow().clone())
    }
}

const BOUNDS: StateBounds = StateBounds {
    max_keys: 3,
    max_bytes: 64,
};

type Journal = StateJournal<Shared, Shared, NoState>;

fn open(local: &Shared, replicas: &[&Shared]) -> Result<Journal, JournalRefused> {
    StateJournal::open(
        local.clone(),
        replicas.iter().map(|r| (*r).clone()).collect(),
        NoState,
    )
}

// verifies: REQ-MDL-11
#[test]
fn a_write_is_conditional_on_the_version_it_names() {
    let local = Shared::default();
    let mut journal = open(&local, &[]).unwrap();
    assert_eq!(
        journal.write("p", "k", "a", Some(1), BOUNDS),
        StateWrite::Conflict
    );
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
    // `none` means the key must not exist.
    assert_eq!(
        journal.write("p", "k", "b", None, BOUNDS),
        StateWrite::Conflict
    );
    assert_eq!(
        journal.write("p", "k", "b", Some(1), BOUNDS),
        StateWrite::Written(2)
    );
    assert_eq!(
        journal.write("p", "k", "c", Some(1), BOUNDS),
        StateWrite::Conflict
    );
    assert_eq!(journal.entry("p", "k"), Some(("b".into(), 2)));
    // Another provider's key of the same name is its own.
    assert_eq!(journal.entry("q", "k"), None);
}

// verifies: REQ-OPS-2
#[test]
fn the_journal_says_how_many_records_it_holds_for_the_alarm_on_its_length() {
    // Each write re-reads every replica's whole file, so the record count is what write latency grows with.
    let local = Shared::default();
    let mut journal = open(&local, &[]).unwrap();
    let opened = journal.records();
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
    assert_eq!(
        journal.write("p", "k", "b", Some(1), BOUNDS),
        StateWrite::Written(2)
    );
    assert_eq!(journal.records(), opened + 2, "one record for each write");
    // A refused write adds none.
    assert_eq!(
        journal.write("p", "k", "c", Some(1), BOUNDS),
        StateWrite::Conflict
    );
    assert_eq!(journal.records(), opened + 2);
    // And a reopen counts what the store holds.
    drop(journal);
    assert_eq!(open(&local, &[]).unwrap().records(), opened + 2);
}

// verifies: REQ-MDL-11
#[test]
fn what_was_written_is_read_back_after_a_reopen() {
    let local = Shared::default();
    let mut journal = open(&local, &[]).unwrap();
    journal.write("p", "k", "a", None, BOUNDS);
    journal.write("p", "k", "b", Some(1), BOUNDS);
    drop(journal);
    let mut journal = open(&local, &[]).unwrap();
    assert_eq!(journal.entry("p", "k"), Some(("b".into(), 2)));
    assert_eq!(
        journal.write("p", "k", "c", Some(2), BOUNDS),
        StateWrite::Written(3)
    );
}

// verifies: REQ-MDL-11
#[test]
fn the_declaration_bounds_keys_and_bytes_and_an_overwrite_replaces_the_last() {
    let local = Shared::default();
    let mut journal = open(&local, &[]).unwrap();
    for key in ["a", "b", "c"] {
        assert!(matches!(
            journal.write("p", key, "v", None, BOUNDS),
            StateWrite::Written(_)
        ));
    }
    assert_eq!(
        journal.write("p", "d", "v", None, BOUNDS),
        StateWrite::OverBound
    );
    // An overwrite adds no key.
    assert_eq!(
        journal.write("p", "a", "w", Some(1), BOUNDS),
        StateWrite::Written(2)
    );
    // 3 keys of 2 bytes each so far; the bytes bound is 64 in all.
    let big = "x".repeat(60);
    assert_eq!(
        journal.write("p", "a", &big, Some(2), BOUNDS),
        StateWrite::OverBound
    );
    // Another provider has its own bound.
    assert_eq!(
        journal.write("q", "a", "v", None, BOUNDS),
        StateWrite::Written(1)
    );
    // Nothing declared: nothing is written.
    let none = StateBounds {
        max_keys: 0,
        max_bytes: 0,
    };
    assert_eq!(
        journal.write("r", "a", "v", None, none),
        StateWrite::OverBound
    );
}

// verifies: REQ-MDL-11
#[test]
fn a_write_is_acknowledged_when_a_majority_of_the_set_holds_it() {
    let (local, one, two) = (Shared::default(), Shared::default(), Shared::default());
    let mut journal = open(&local, &[&one, &two]).unwrap();
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
    assert_eq!(one.records.borrow().len(), 1);
    assert_eq!(two.records.borrow().len(), 1);
    // One replica down: the local store and the other are two of three.
    *one.down.borrow_mut() = true;
    assert_eq!(
        journal.write("p", "k", "b", Some(1), BOUNDS),
        StateWrite::Written(2)
    );
    // Both down: durable here, held by one of three. Unknown, and the module reads the version.
    *two.down.borrow_mut() = true;
    assert_eq!(
        journal.write("p", "k", "c", Some(2), BOUNDS),
        StateWrite::Unknown
    );
    assert_eq!(journal.entry("p", "k"), Some(("c".into(), 3)));
}

// verifies: REQ-MDL-11
#[test]
fn a_local_store_that_fails_answers_unknown_and_is_read_again() {
    let local = Shared::default();
    let mut journal = open(&local, &[]).unwrap();
    *local.down.borrow_mut() = true;
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Unknown
    );
    assert_eq!(journal.entry("p", "k"), None);
    *local.down.borrow_mut() = false;
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
}

// verifies: REQ-MDL-11
#[test]
fn a_replica_behind_is_brought_up_to_date_and_one_ahead_refuses_the_open() {
    let (local, behind) = (Shared::default(), Shared::default());
    let mut journal = open(&local, &[]).unwrap();
    journal.write("p", "k", "a", None, BOUNDS);
    journal.write("p", "k", "b", Some(1), BOUNDS);
    drop(journal);
    let journal = open(&local, &[&behind]).unwrap();
    drop(journal);
    assert_eq!(behind.records.borrow().len(), 2);
    // A replica that holds a record the journal lacks: the journal is behind a write it may have acknowledged.
    let (empty, ahead) = (Shared::default(), behind.clone());
    assert!(matches!(
        open(&empty, &[&ahead]),
        Err(JournalRefused::ReplicaAhead { replica: 0, at: 0 })
    ));
}

// verifies: REQ-MDL-11
#[test]
fn a_record_that_is_not_whole_refuses_the_open() {
    let local = Shared::default();
    local.records.borrow_mut().push(b"{not a frame".to_vec());
    assert_eq!(open(&local, &[]).err(), Some(JournalRefused::Unreadable(0)));
    // The memory store used elsewhere answers what it was given.
    let mut memory = MemoryStore::new();
    memory.append(b"x").unwrap();
    assert!(matches!(
        StateJournal::open(memory, Vec::<MemoryStore>::new(), NoState).err(),
        Some(JournalRefused::Unreadable(0))
    ));
}

// verifies: REQ-MDL-11
#[test]
fn a_replica_that_missed_a_frame_is_caught_up_and_confirms_the_next() {
    let (local, one, two) = (Shared::default(), Shared::default(), Shared::default());
    let mut journal = open(&local, &[&one, &two]).unwrap();
    *one.down.borrow_mut() = true;
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
    *one.down.borrow_mut() = false;
    // The second replica goes down in its turn: only the first, once caught up, makes the majority.
    *two.down.borrow_mut() = true;
    assert_eq!(
        journal.write("p", "k", "b", Some(1), BOUNDS),
        StateWrite::Written(2)
    );
    assert_eq!(one.records.borrow().len(), 2);
    assert_eq!(two.records.borrow().len(), 1);
}

// verifies: REQ-MDL-11
#[test]
fn a_takeover_raises_the_term_names_who_ran_it_and_keeps_every_acknowledged_write() {
    let (local, one, two) = (Shared::default(), Shared::default(), Shared::default());
    let mut old = open(&local, &[&one, &two]).unwrap();
    assert_eq!(old.term(), 1);
    old.write("p", "k", "a", None, BOUNDS);
    old.write("p", "k", "b", Some(1), BOUNDS);
    // The primary is killed after the acknowledgement; the operator takes over on the first replica.
    drop(old);
    let mut new = open(&one, &[&two, &local]).unwrap();
    assert_eq!(new.take_over("operator-1"), Ok(2));
    assert_eq!(new.term(), 2);
    assert_eq!(new.entry("p", "k"), Some(("b".into(), 2)));
    assert_eq!(
        new.write("p", "k", "c", Some(2), BOUNDS),
        StateWrite::Written(3)
    );
    let frame = String::from_utf8(one.records.borrow()[2].clone()).unwrap();
    assert!(frame.contains("\"takeover\":\"operator-1\"") && frame.contains("\"term\":2"));
    // The term is the journal's: a reopen holds it, and no setting names one.
    drop(new);
    assert_eq!(open(&one, &[&two, &local]).unwrap().term(), 2);
}

// verifies: REQ-MDL-11
#[test]
fn a_takeover_onto_a_copy_missing_an_acknowledged_frame_is_refused() {
    let (one, two) = (Shared::default(), Shared::default());
    // The candidate, on `one`, follows `two`; another primary on `two` then writes, which `one` never received.
    let mut candidate = open(&one, &[&two]).unwrap();
    let mut primary = open(&two, &[]).unwrap();
    assert_eq!(
        primary.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
    assert_eq!(
        candidate.take_over("operator-1"),
        Err(TakeoverRefused::Behind(0))
    );
    // Nothing was appended, and the term is unchanged.
    assert_eq!(one.records.borrow().len(), 0);
    assert_eq!(candidate.term(), 1);
    // Opened ahead of by a replica, a journal doesn't start at all.
    assert!(matches!(
        open(&Shared::default(), &[&two]),
        Err(JournalRefused::ReplicaAhead { .. })
    ));
}

// verifies: REQ-MDL-11
#[test]
fn the_old_primary_refuses_every_write_once_a_replica_follows_a_new_term() {
    let (local, one, two) = (Shared::default(), Shared::default(), Shared::default());
    let mut old = open(&local, &[&one, &two]).unwrap();
    old.write("p", "k", "a", None, BOUNDS);
    // Another host takes over on `one` while the old one still runs.
    let mut new = open(&one, &[&two]).unwrap();
    new.take_over("operator-1").unwrap();
    // The old primary's late write is refused, and nothing of it is kept anywhere.
    let before = (local.records.borrow().len(), two.records.borrow().len());
    assert_eq!(
        old.write("p", "k", "late", Some(1), BOUNDS),
        StateWrite::Unavailable
    );
    assert!(old.fenced());
    assert_eq!(
        (local.records.borrow().len(), two.records.borrow().len()),
        before
    );
    // And it stays refused: it starts again only as a replica.
    assert_eq!(
        old.write("p", "j", "late", None, BOUNDS),
        StateWrite::Unavailable
    );
    // The new primary's writes are acknowledged.
    assert_eq!(
        new.write("p", "k", "b", Some(1), BOUNDS),
        StateWrite::Written(2)
    );
}

// verifies: REQ-MDL-11
#[test]
fn a_takeover_a_majority_did_not_confirm_is_refused() {
    let (local, one, two) = (Shared::default(), Shared::default(), Shared::default());
    let mut journal = open(&local, &[&one, &two]).unwrap();
    *one.down.borrow_mut() = true;
    *two.down.borrow_mut() = true;
    assert_eq!(
        journal.take_over("operator-1"),
        Err(TakeoverRefused::NotConfirmed)
    );
    assert_eq!(journal.term(), 1);
}

fn state(profile: StateProfile, journal: &str, replicas: &[&str]) -> ProviderState {
    ProviderState {
        copy: "copy-east".into(),
        profile,
        journal: journal.into(),
        replicas: replicas.iter().map(Into::into).collect(),
    }
}

// verifies: REQ-MDL-11
#[test]
fn a_production_set_below_three_is_refused_and_a_labelled_one_of_one_is_not() {
    assert!(
        state(StateProfile::Production, "/a/j", &[])
            .check()
            .is_err()
    );
    assert!(
        state(StateProfile::Production, "/a/j", &["/b/r"])
            .check()
            .is_err()
    );
    assert!(
        state(StateProfile::Production, "/a/j", &["/b/r", "/c/r"])
            .check()
            .is_ok()
    );
    assert!(state(StateProfile::Standalone, "/a/j", &[]).check().is_ok());
    assert!(state(StateProfile::Test, "/a/j", &[]).check().is_ok());
    // A path named twice is no second copy.
    assert!(
        state(StateProfile::Standalone, "/a/j", &["/a/j"])
            .check()
            .is_err()
    );
}

// verifies: REQ-MDL-11
#[test]
fn a_copy_name_that_is_no_identifier_is_refused() {
    let mut set = state(StateProfile::Standalone, "/a/j", &[]);
    set.copy = "not an identifier".into();
    assert!(set.check().is_err());
}

// verifies: REQ-MDL-11
#[test]
fn replicas_on_one_device_are_refused() {
    let dir = std::env::temp_dir();
    let (a, b) = (dir.join("a-journal"), dir.join("b-replica"));
    assert!(
        rutent_core_host::state_journal::on_separate_devices([&a, &b].into_iter())
            .unwrap_err()
            .contains("one device")
    );
    assert!(rutent_core_host::state_journal::on_separate_devices([&a].into_iter()).is_ok());
}

// verifies: REQ-OPS-2
#[test]
fn the_journal_says_how_many_bytes_it_holds_since_that_is_what_each_write_re_reads() {
    let local = Shared::default();
    let mut journal = open(&local, &[]).unwrap();
    let held =
        |local: &Shared| -> u64 { local.records.borrow().iter().map(|r| r.len() as u64).sum() };
    assert_eq!(
        journal.bytes(),
        held(&local),
        "a fresh journal's own frames"
    );
    let before = journal.bytes();
    assert_eq!(
        journal.write("p", "k", "a", None, BOUNDS),
        StateWrite::Written(1)
    );
    assert!(journal.bytes() > before, "a write adds its frame's bytes");
    assert_eq!(journal.bytes(), held(&local), "the count is the store's");
    // A value near its bound costs more than a small one: the bytes show it where the record count does not.
    let small = journal.bytes();
    let big = "x".repeat(60);
    assert_eq!(
        journal.write("p", "k", &big, Some(1), BOUNDS),
        StateWrite::Written(2)
    );
    assert!(
        journal.bytes() - small > 60,
        "the large value's bytes count"
    );
    // A refused write adds none, and a reopen counts what the store holds.
    let after = journal.bytes();
    assert_eq!(
        journal.write("p", "k", "c", Some(1), BOUNDS),
        StateWrite::Conflict
    );
    assert_eq!(journal.bytes(), after);
    drop(journal);
    assert_eq!(open(&local, &[]).unwrap().bytes(), held(&local));
}
