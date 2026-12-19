//! The log's store on the deployment's storage (`T-030-05`): a failed write or sync is fatal (R-FSYNC), and a store's
//! copy holds what the store answered, in its order, catching up when it fell behind.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use rutent_core_audit::log::store::{Copied, FileStore, MemoryStore, Store, StoreError, Syncer};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A file in the platform's temp directory, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        TempFile(std::env::temp_dir().join(format!(
            "rutent-store-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        )))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A copy in memory that refuses every write while `down` is set, after writing the record where `after` is set.
#[derive(Clone, Default)]
struct Copy {
    inner: Rc<RefCell<MemoryStore>>,
    down: Rc<Cell<bool>>,
    after: Rc<Cell<bool>>,
}

impl Store for Copy {
    fn append(&mut self, record: &[u8]) -> Result<(), StoreError> {
        if self.down.get() {
            if self.after.get() {
                self.inner.borrow_mut().append(record)?;
            }
            return Err(StoreError::Unavailable("the copy is down".into()));
        }
        self.inner.borrow_mut().append(record)
    }

    fn records(&mut self) -> Result<Vec<Vec<u8>>, StoreError> {
        if self.down.get() {
            return Err(StoreError::Unavailable("the copy is down".into()));
        }
        self.inner.borrow_mut().records()
    }
}

fn held(copy: &Copy) -> Vec<Vec<u8>> {
    copy.inner.borrow_mut().records().expect("in memory")
}

/// A failed sync sets the store's mark and refuses every later call, an append or a read back, even once the disk
/// syncs again: what the store answered after the failure is never trusted (R-FSYNC). A new store on the same file,
/// as a restarted process opens, reads back what the disk holds.
// verifies: INV-7, NFR-5
#[test]
fn a_failed_sync_refuses_everything_after_and_a_new_store_reads_the_disk_back() {
    let file = TempFile::new("fsync");
    let failing = Arc::new(AtomicBool::new(false));
    let fails = Arc::clone(&failing);
    let sync: Syncer = Arc::new(move |f: &File| {
        if fails.load(Ordering::SeqCst) {
            Err(std::io::Error::other("the disk failed the sync"))
        } else {
            f.sync_all()
        }
    });
    let mut store = FileStore::open_syncing(&file.0, sync).expect("opened");
    let failed = store.failed();
    store.append(b"one").expect("appended");
    assert!(!failed.is_set());
    failing.store(true, Ordering::SeqCst);
    assert!(store.append(b"two").is_err());
    assert!(failed.is_set(), "the mark is set");
    failing.store(false, Ordering::SeqCst);
    assert!(
        store.append(b"three").is_err(),
        "nothing after, the disk syncing again or not"
    );
    assert!(store.records().is_err(), "not even a read back");
    drop(store);
    let mut again = FileStore::open(&file.0).expect("a new store on the file");
    assert_eq!(
        again.records().expect("read back"),
        vec![b"one".to_vec(), b"two".to_vec()],
        "what the disk holds: the write whose sync failed reached the file"
    );
}

/// The copy holds what the store answered, in its order. A copy that is down never stops the store: it falls behind,
/// counted, and is sent every record it lacks, in order, once it is up again, read back first, so a record its failed
/// write did reach is not sent twice.
// verifies: NFR-6
#[test]
fn a_copy_holds_what_its_store_answered_in_order_and_catches_up() {
    let copy = Copy::default();
    let mut copied = Copied::open(MemoryStore::new(), copy.clone()).expect("opened");
    copied.append(b"one").expect("appended");
    assert_eq!(held(&copy), vec![b"one".to_vec()]);
    assert_eq!(copied.behind(), 0);

    copy.down.set(true);
    copy.after.set(true);
    copied
        .append(b"two")
        .expect("the store takes it, the copy down or not");
    copy.after.set(false);
    copied.append(b"three").expect("appended");
    assert_eq!(copied.behind(), 2, "the copy's lag");

    copy.down.set(false);
    copied.append(b"four").expect("appended");
    assert_eq!(copied.behind(), 0);
    let all: Vec<Vec<u8>> = ["one", "two", "three", "four"]
        .iter()
        .map(|r| r.as_bytes().to_vec())
        .collect();
    assert_eq!(held(&copy), all, "every record once, in order");
    assert_eq!(copied.records().expect("the store's"), all);
}

/// Opened on a store whose copy is short, the rest is sent to it; opened on a copy holding what the store doesn't, at
/// any place, it is refused: either the copy isn't the store's, or the store lost what it answered, and the operator
/// chooses which to keep.
// verifies: NFR-6, INV-7
#[test]
fn a_copy_holding_what_its_store_does_not_is_refused() {
    let records = |rs: &[&str]| {
        let mut store = MemoryStore::new();
        for r in rs {
            store.append(r.as_bytes()).expect("appended");
        }
        store
    };
    let short = Copy::default();
    short.inner.borrow_mut().append(b"one").expect("appended");
    let copied = Copied::open(records(&["one", "two"]), short.clone()).expect("opened");
    assert_eq!(copied.behind(), 0);
    assert_eq!(held(&short), vec![b"one".to_vec(), b"two".to_vec()]);

    for (store, copy) in [
        (vec!["one"], vec!["one", "two"]),
        (vec!["one", "two"], vec!["one", "other"]),
        (vec![], vec!["one"]),
    ] {
        let held = Copy::default();
        for r in &copy {
            held.inner
                .borrow_mut()
                .append(r.as_bytes())
                .expect("appended");
        }
        assert!(
            matches!(
                Copied::open(records(&store), held),
                Err(StoreError::Diverged(_))
            ),
            "{store:?} beside {copy:?}"
        );
    }
}
