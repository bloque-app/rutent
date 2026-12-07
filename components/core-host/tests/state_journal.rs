//! The providers' state journal (`T-031-11`): conditional writes, durable before they are answered, acknowledged by a
//! majority of the replica set, fenced by the term.

use std::cell::RefCell;
use std::rc::Rc;

use rutent_contracts::module_interface::StateBounds;
use rutent_core_audit::log::store::{MemoryStore, Store, StoreError};
use rutent_core_host::state_journal::{JournalRefused, StateJournal};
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

fn open(local: &Shared, replicas: &[&Shared], term: u64) -> Result<Journal, JournalRefused> {
    StateJournal::open(
        local.clone(),
        replicas.iter().map(|r| (*r).clone()).collect(),
        term,
        NoState,
    )
}

// verifies: REQ-MDL-11
#[test]
fn a_write_is_conditional_on_the_version_it_names() {
    let local = Shared::default();
    let mut journal = open(&local, &[], 1).unwrap();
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

// verifies: REQ-MDL-11
#[test]
fn what_was_written_is_read_back_after_a_reopen() {
    let local = Shared::default();
    let mut journal = open(&local, &[], 1).unwrap();
    journal.write("p", "k", "a", None, BOUNDS);
    journal.write("p", "k", "b", Some(1), BOUNDS);
    drop(journal);
    let mut journal = open(&local, &[], 1).unwrap();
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
    let mut journal = open(&local, &[], 1).unwrap();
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
    let mut journal = open(&local, &[&one, &two], 1).unwrap();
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
    let mut journal = open(&local, &[], 1).unwrap();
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
    let mut journal = open(&local, &[], 1).unwrap();
    journal.write("p", "k", "a", None, BOUNDS);
    journal.write("p", "k", "b", Some(1), BOUNDS);
    drop(journal);
    let journal = open(&local, &[&behind], 1).unwrap();
    drop(journal);
    assert_eq!(behind.records.borrow().len(), 2);
    // A replica that holds a record the journal lacks: the journal is behind a write it may have acknowledged.
    let (empty, ahead) = (Shared::default(), behind.clone());
    assert!(matches!(
        open(&empty, &[&ahead], 1),
        Err(JournalRefused::ReplicaAhead { replica: 0, at: 0 })
    ));
}

// verifies: REQ-MDL-11
#[test]
fn a_term_below_the_journals_is_refused_and_a_newer_replica_refuses_the_open() {
    let (local, replica) = (Shared::default(), Shared::default());
    let mut journal = open(&local, &[&replica], 5).unwrap();
    journal.write("p", "k", "a", None, BOUNDS);
    drop(journal);
    // Another host held the lease since: this one's term is below what the journal holds.
    assert_eq!(
        open(&local, &[&replica], 4).err(),
        Some(JournalRefused::StaleTerm { held: 5, asked: 4 })
    );
    // The same term opens.
    assert!(open(&local, &[&replica], 5).is_ok());
    // A replica holding a record under a newer term than the journal's has one the journal lacks: the open is refused,
    // so the host that lost the lease can't be acknowledged by the replicas that follow the new one.
    let followed = Shared::default();
    let mut new_host = open(&Shared::default(), &[&followed], 6).unwrap();
    new_host.write("p", "k", "x", None, BOUNDS);
    drop(new_host);
    assert!(matches!(
        open(&Shared::default(), &[&followed], 5).err(),
        Some(JournalRefused::ReplicaAhead { .. })
    ));
}

// verifies: REQ-MDL-11
#[test]
fn a_record_that_is_not_whole_refuses_the_open() {
    let local = Shared::default();
    local.records.borrow_mut().push(b"{not a frame".to_vec());
    assert_eq!(
        open(&local, &[], 1).err(),
        Some(JournalRefused::Unreadable(0))
    );
    // The memory store used elsewhere answers what it was given.
    let mut memory = MemoryStore::new();
    memory.append(b"x").unwrap();
    assert!(matches!(
        StateJournal::open(memory, Vec::<MemoryStore>::new(), 1, NoState).err(),
        Some(JournalRefused::Unreadable(0))
    ));
}
