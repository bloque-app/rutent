//! The state machine's backup and restore on the core host (`T-030-06` (2) and (3)), on the purpose-built store, which
//! keeps the host contract's halt, export and import as VOS's does; the deployment's job runs them on VOS.

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rutent_contracts::state_machine::host::{Delivery, HostError, SnapshotEntry};
use rutent_contracts::state_machine::{Id, Order, RecordedInput};
use rutent_core_host::backup::{self, BackupClock, BackupRefused, Backups, Marker, WINDOW};
use rutent_core_host::machine::{self, BackUpFailed, Feed, Machine};
use rutent_core_host::settings::Backup;
use rutent_core_host::{CoreHost, host::StartRefused};
use serde_json::json;
use support::Deployment;

/// A recorded input of `order`, under `record`: the state-machine contract's fixture of an order with no route.
fn input(order: &str, record: &str) -> RecordedInput {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/state-machine/fixtures/valid/recorded-input-no-route.json"
    ))
    .expect("the fixture");
    value["subject"]["order"] = json!(order);
    value["record_id"] = json!(record);
    serde_json::from_value(value).expect("a recorded input")
}

/// A host that records what it is submitted, by record id, and holds nothing else.
struct Submitted(Rc<RefCell<Vec<String>>>);

impl Machine for Submitted {
    fn submit(&mut self, input: RecordedInput) -> Result<Delivery, HostError> {
        self.0
            .borrow_mut()
            .push(input.record_id.as_str().to_owned());
        Ok(Delivery::Recorded(placeholder_record(&input)))
    }

    fn orders(&mut self) -> Result<Vec<Id>, HostError> {
        Ok(Vec::new())
    }

    fn state(&mut self, _order: &Id) -> Result<Option<Order>, HostError> {
        Ok(None)
    }

    fn back_up(&mut self) -> Result<Vec<SnapshotEntry>, BackUpFailed> {
        Ok(Vec::new())
    }
}

/// A host whose resume after an export fails, so it may be left halted.
struct StaysHalted;

impl Machine for StaysHalted {
    fn submit(&mut self, _: RecordedInput) -> Result<Delivery, HostError> {
        Err(HostError::Halted)
    }

    fn orders(&mut self) -> Result<Vec<Id>, HostError> {
        Ok(Vec::new())
    }

    fn state(&mut self, _order: &Id) -> Result<Option<Order>, HostError> {
        Ok(None)
    }

    fn back_up(&mut self) -> Result<Vec<SnapshotEntry>, BackUpFailed> {
        Err(BackUpFailed::StillHalted(HostError::Unavailable {
            reason: "the resume failed".to_owned(),
        }))
    }
}

/// A record for `input`, as the purpose-built store makes it.
fn placeholder_record(
    input: &RecordedInput,
) -> rutent_contracts::state_machine::host::TransitionRecord {
    let dir = std::env::temp_dir().join(format!(
        "rutent-core-host-record-{}-{}",
        std::process::id(),
        input.record_id.as_str()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut host = machine::purpose_built(&dir).expect("a store");
    let delivered = host.submit(input.clone()).expect("recorded");
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
    match delivered {
        Delivery::Recorded(record) | Delivery::AlreadyRecorded(record) => record,
    }
}

/// The backups' window is fixed at 15 minutes (`m4-backup-window`): a period of zero, or longer than the window, is
/// refused, the core host's start among them. Each backup due is taken and written, the next due a period later; and
/// where none completes within the window, the late signal is raised once, until one does.
// verifies: NFR-6
#[test]
fn backup_runs_at_least_every_fifteen_minutes_and_a_late_one_raises_a_signal() {
    let backup = |period_ms| Backup {
        dir: std::env::temp_dir(),
        period_ms,
    };
    assert_eq!(backup::check(&backup(0)), Err(BackupRefused::ZeroPeriod));
    let over = u64::try_from(WINDOW.as_millis()).unwrap() + 1;
    assert_eq!(
        backup::check(&backup(over)),
        Err(BackupRefused::LongerThanWindow { period_ms: over })
    );
    assert_eq!(backup::check(&backup(over - 1)), Ok(()));
    assert_eq!(WINDOW, Duration::from_secs(15 * 60), "the owner's window");

    // The core host refuses a period past the window at its start.
    let mut deployment = Deployment::new("backup-window");
    let backups = deployment.dir.join("backups");
    deployment.settings["backup"] = json!({ "dir": backups, "period_ms": over });
    assert!(matches!(
        CoreHost::start(&deployment.settings()),
        Err(StartRefused::Backup(BackupRefused::LongerThanWindow { .. }))
    ));

    // Started with a period of ten minutes: a backup is due once the period passes, taken and written. Each check is
    // made at an instant the test names, a period away from the one it must not be due at, and none waits on the
    // wall clock: a slow start-up, or a descheduled test, moves no check across its line (the m4 run of 92d4e956 failed
    // "the first is a period away" on a loaded runner, the period then being 100 ms).
    let period = Duration::from_millis(600_000);
    deployment.settings["backup"] = json!({ "dir": backups, "period_ms": 600_000 });
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let at = Instant::now();
    assert!(!host.backup_due(at), "the first is a period away");
    assert!(
        host.backup_due(at + period + Duration::from_secs(1)),
        "and due once it has passed"
    );
    let taken = host.back_up().expect("taken");
    assert!(taken.file.exists(), "{taken:?}");
    assert!(
        !host.backup_due(Instant::now()),
        "the next is a period away"
    );
    // The backups' names carry the moment they were taken, to the millisecond: the second is taken after it.
    std::thread::sleep(Duration::from_millis(150));
    let second = host.back_up().expect("taken");
    assert_eq!(backup::backups(&backups), vec![taken.file, second.file]);

    // The late signal, on a window of 100 ms: raised once while none completes, ended when one does. Each check is made
    // at an instant the test names: before the clock was made it can't be late, and a window and more past it, it is.
    let before = Instant::now();
    let clock = BackupClock::within(Duration::from_millis(100));
    assert!(!clock.signal_if_late(before), "not late yet");
    let later = Instant::now() + Duration::from_millis(500);
    assert!(clock.signal_if_late(later), "late: raised");
    assert!(clock.raised());
    assert!(!clock.signal_if_late(later), "raised once");
    let dir = deployment.dir.join("clocked");
    let mut backups = Backups::new(
        &Backup {
            dir: dir.join("backups"),
            period_ms: 100,
        },
        clock.clone(),
    );
    let mut stm = machine::purpose_built(&dir.join("stm")).expect("a store");
    let started = Instant::now();
    backups.take(&mut *stm).expect("taken");
    assert!(!clock.raised(), "a backup completed: the signal ends");
    assert!(
        !clock.late(started + Duration::from_millis(100)),
        "and it is not late a window past its start (red if the backup never marks itself completed)"
    );
}

/// A restore makes the state machine hold exactly what the backup held: the directory it replaces is moved aside,
/// never removed, and an input taken after the backup is gone from the restored store (the log holds it, for the next
/// start to hold its order). The marker stays until the core host's next start, which clears it once it has held what
/// the log holds and the store lacks: here, nothing, since the log holds no input.
// verifies: NFR-6, INV-7
#[test]
fn state_machine_restored_from_a_backup_holds_what_the_backup_held_and_the_next_start_clears_its_marker()
 {
    let mut deployment = Deployment::new("restore-stm");
    let backups = deployment.dir.join("backups");
    deployment.settings["backup"] = json!({ "dir": backups, "period_ms": 60_000 });
    let settings = deployment.settings();
    {
        let mut host = machine::open(&settings.state_machine).expect("the store");
        host.submit(input("ord-1", "rec-1")).expect("recorded");
        let mut taken = Backups::new(&settings.backup, BackupClock::new());
        taken.take(&mut *host).expect("the backup");
        host.submit(input("ord-2", "rec-2"))
            .expect("recorded after it");
        let mut orders = host.orders().unwrap();
        orders.sort();
        assert_eq!(
            orders,
            [Id::new("ord-1").unwrap(), Id::new("ord-2").unwrap()]
        );
    }

    let restored = backup::restore(&settings, None).expect("restored");
    let moved = restored.moved.expect("the directory it replaced");
    assert!(moved.exists(), "moved aside, never removed");
    assert_eq!(
        backup::marker(&settings.state_machine),
        Some(Marker::Imported(restored.from.display().to_string())),
        "the marker, beside the directory"
    );
    assert_eq!(
        backup::imported(&settings.state_machine).as_deref(),
        Some(restored.from.to_string_lossy().as_ref())
    );
    {
        let mut host = machine::open(&settings.state_machine).expect("the restored store");
        assert_eq!(
            host.orders().unwrap(),
            [Id::new("ord-1").unwrap()],
            "what the backup held, and no more"
        );
    }

    let host = CoreHost::start(&settings).expect("the host starts on the restored store");
    assert_eq!(backup::imported(&settings.state_machine), None, "cleared");
    assert!(
        !host
            .log()
            .entries()
            .iter()
            .any(|(_, e)| serde_json::to_value(e).unwrap()["what"]["call"] == "order_held"),
        "the log holds no input, so no order is held"
    );
}

/// The feed passes over the inputs of an order held since the state machine's restore, and feeds them all, from the
/// first and in the log's order, once it is released (the milestone reviewer's ruling of 2026-12-04: no order is fed
/// merely because the log has its inputs).
// verifies: NFR-6, INV-8
#[test]
fn feed_passes_over_a_held_orders_inputs_and_feeds_them_from_the_first_once_it_is_released() {
    let submitted = Rc::new(RefCell::new(Vec::new()));
    let mut feed = Feed::new(Box::new(Submitted(Rc::clone(&submitted))));
    let inputs = [
        input("ord-a", "rec-a1"),
        input("ord-h", "rec-h1"),
        input("ord-a", "rec-a2"),
        input("ord-h", "rec-h2"),
    ];
    feed.feed(&inputs, &|order| order == "ord-h").unwrap();
    assert_eq!(*submitted.borrow(), ["rec-a1", "rec-a2"]);
    assert_eq!(
        feed.fed(),
        4,
        "past every input, the held order's passed over"
    );
    feed.feed(&inputs, &|order| order == "ord-h").unwrap();
    assert_eq!(submitted.borrow().len(), 2, "nothing fed twice");

    feed.feed_order(&inputs, "ord-h").unwrap();
    assert_eq!(
        *submitted.borrow(),
        ["rec-a1", "rec-a2", "rec-h1", "rec-h2"]
    );
}

/// A backup whose resume fails says the state machine may be left halted, which stops the core host for its supervisor
/// to start again (`T-030-06`, the row review of #405, L3); one whose export alone fails leaves it running.
// verifies: NFR-6
#[test]
fn backup_whose_resume_fails_says_the_state_machine_may_be_left_halted() {
    let deployment = Deployment::new("backup-halted");
    let settings = deployment.settings();
    let mut backups = Backups::new(&settings.backup, BackupClock::new());
    let failed = backups.take(&mut StaysHalted).expect_err("no backup");
    assert!(failed.halted, "{failed}");
    let taken = backups
        .take(&mut Submitted(Rc::new(RefCell::new(Vec::new()))))
        .expect("a backup of a host that resumes");
    assert_eq!(taken.entries, 0);
}

/// A restore cut off before it finished leaves the marker saying it is importing: the core host refuses to start on
/// the store it may have half made, and the restore run again finishes, after which the host starts and clears the
/// marker (`T-030-06`, the row review of #405, L2).
// verifies: NFR-6, INV-8
#[test]
fn restore_cut_off_before_it_finished_refuses_the_start_until_it_is_run_again() {
    let mut deployment = Deployment::new("restore-cut-off");
    let backups = deployment.dir.join("backups");
    deployment.settings["backup"] = json!({ "dir": backups, "period_ms": 60_000 });
    let settings = deployment.settings();
    {
        let mut host = machine::open(&settings.state_machine).expect("the store");
        host.submit(input("ord-1", "rec-1")).expect("recorded");
        let mut taken = Backups::new(&settings.backup, BackupClock::new());
        taken.take(&mut *host).expect("the backup");
    }
    // Cut off after the marker said it was importing: the directory moved aside, nothing imported.
    let stm = machine::directory(&settings.state_machine)
        .expect("a directory")
        .to_path_buf();
    let name = stm
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    std::fs::write(
        stm.with_file_name(format!("{name}{}", backup::MARKER)),
        "importing a backup\n",
    )
    .expect("the marker");
    std::fs::rename(&stm, stm.with_file_name(format!("{name}.before-restore-0")))
        .expect("moved aside");
    assert_eq!(
        backup::marker(&settings.state_machine),
        Some(Marker::Importing("a backup".to_owned()))
    );
    assert_eq!(backup::imported(&settings.state_machine), None);
    assert!(matches!(
        CoreHost::start(&settings),
        Err(StartRefused::Restore(why)) if why.contains("run restore-stm again")
    ));

    backup::restore(&settings, None).expect("run again, it finishes");
    assert!(matches!(
        backup::marker(&settings.state_machine),
        Some(Marker::Imported(_))
    ));
    CoreHost::start(&settings).expect("the host starts on the restored store");
    assert_eq!(backup::marker(&settings.state_machine), None, "cleared");
}
