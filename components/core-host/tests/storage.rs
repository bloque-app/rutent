//! The log, the checkpoints and the evidence store on the deployment's storage (`T-030-05`): a failed sync stops the
//! host, four keys from the key store, the checkpoints and their openings at the publication point, and the stores
//! restored from their copies.

mod support;

use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rutent_contracts::core_internal::calls::Reads;
use rutent_contracts::core_internal::{Actor, ActorKind, ReadCheck, Role};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_core_audit::checkpoint::{Checker, Schedule, tick_of, tick_text};
use rutent_core_audit::receipts::receipt::{Issued, check_receipt};
use rutent_core_authz::engine::{Need, Reply, Said, Source, Sources};
use rutent_core_host::host::StartRefused;
use rutent_core_host::stores::{self, StoreRefused};
use rutent_core_host::{CoreHost, Settings};
use serde_json::json;
use support::Deployment;

fn id(text: &str) -> Id {
    Id::new(text).expect("an identifier")
}

fn provider() -> Actor {
    Actor {
        party: id("provider-party"),
        acts: id("provider-a"),
        role: Role::Provider,
        kind: ActorKind::Component,
    }
}

fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    rutent_prov::catalogue::Instant(secs)
        .rfc3339()
        .expect("a time")
}

/// A statement as a provider hands Core one, made at `made_at`, saying `says`.
fn statement(host: &CoreHost, made_at: &str, says: &str) -> Vec<u8> {
    json!({
        "deployment": host.deployment(),
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": rutent_contracts::provider_role::RESULT_SHAPE,
        "maker": "provider-a",
        "made_at": made_at,
        "signature": {
            "scheme": "ed25519",
            "key": host.deployment().operator_key,
            "value": "A".repeat(86),
        },
        "statement": { "kind": "holding_balance", "says": says },
    })
    .to_string()
    .into_bytes()
}

/// Keeps a statement saying `says` and states it in the log: its commitment.
fn state(host: &mut CoreHost, says: &str) -> Digest {
    let bytes = statement(host, &now(), says);
    let kept = host.keep_statement(&bytes).expect("kept");
    host.state_kept(&bytes, &kept, &provider()).expect("stated");
    kept
}

/// A deployment whose checkpoint schedule began two hours before the current hour, so three ticks of it are due, and
/// whose registers list the provider that states in these tests.
fn deployment(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    deployment.settings["checkpoints"]["first"] = json!(
        rutent_prov::catalogue::Instant(secs / 3600 * 3600 - 7200)
            .rfc3339()
            .expect("a time")
    );
    deployment.settings["registers"]["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({
            "acts": "provider-a", "party": "provider-party", "kind": "component", "roles": ["provider"],
        }));
    deployment
}

fn lines(path: &std::path::Path) -> Vec<Vec<u8>> {
    std::fs::read(path)
        .unwrap_or_default()
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// A failed `fsync` of the log's store is fatal (R-FSYNC): the host stops at once and answers nothing more, neither a
/// statement nor a tick of Core's schedule, and the record whose sync failed never reaches the copy. Started again, as
/// its supervisor does, the host reads every record back from the disk, never from what the failed store answered, and
/// the copy catches up from it.
// verifies: INV-7, NFR-5
#[test]
fn core_host_stops_on_a_failed_fsync_and_reopens_from_the_disk() {
    let deployment = deployment("fsync");
    let settings = deployment.settings();
    let failing = Arc::new(AtomicBool::new(false));
    let fails = Arc::clone(&failing);
    let sync: rutent_core_audit::log::store::Syncer = Arc::new(move |file: &File| {
        if fails.load(Ordering::SeqCst) {
            Err(std::io::Error::other("the disk failed the sync"))
        } else {
            file.sync_all()
        }
    });
    {
        let mut host = CoreHost::start_syncing(&settings, sync).expect("the host starts");
        state(&mut host, "first");
        assert_eq!(host.stopped(), None);
        failing.store(true, Ordering::SeqCst);
        let bytes = statement(&host, &now(), "second");
        let kept = host
            .keep_statement(&bytes)
            .expect("the evidence store's own sync held");
        assert!(
            host.state_kept(&bytes, &kept, &provider()).is_err(),
            "the append whose sync failed is not answered"
        );
        assert!(host.stopped().is_some(), "the host stopped");
        failing.store(false, Ordering::SeqCst);
        assert!(
            host.keep_statement(&statement(&host, &now(), "third"))
                .is_err(),
            "a stopped host takes nothing, even once the disk syncs again"
        );
        assert!(host.tick().ran.is_empty(), "nor runs Core's schedule");
        // The revocation list recorded at the start, and the first statement (`T-030-03`).
        assert_eq!(
            lines(&deployment.dir.join("copies/log.jsonl")).len(),
            2,
            "the record whose sync failed never reached the copy"
        );
    }
    // Started again on the same disk: the log is what the disk holds, the record whose sync failed included, since its
    // write reached the file; nothing the stopped host answered stands in for it.
    let on_disk = lines(&deployment.dir.join("host/log.jsonl"));
    assert_eq!(on_disk.len(), 3);
    let host = CoreHost::start(&settings).expect("the host starts again");
    assert_eq!(host.stopped(), None);
    let records: Vec<Vec<u8>> = host
        .log()
        .entries()
        .iter()
        .map(|(_, e)| rutent_core_audit::log::record(e).expect("a record"))
        .collect();
    assert_eq!(records, on_disk, "every record read back from the disk");
    assert_eq!(host.copies_behind().log, 0, "the copy caught up");
    assert_eq!(lines(&deployment.dir.join("copies/log.jsonl")), on_disk);
}

/// The log's own key signs parties' receipts and the checkpointer's key the checkpoints (R-KEY: this deployment gives
/// the checkpointer a key of its own). Each is resolved by its name from the key store under the deployment's name; the
/// two differ, and neither is the operator's or the notices'. A receipt checks against the receipts' key and not the
/// checkpoints'; the published checkpoints check against the checkpoints' key and not the receipts'.
// verifies: REQ-AUD-9
#[test]
fn checkpoints_and_receipts_are_signed_with_different_keys() {
    let mut deployment = deployment("two-keys");
    // A regulator, and the operator's login that grants it the trail.
    deployment.settings["registers"]["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({
            "acts": "examiner-3", "party": "fin-regulator", "kind": "person", "roles": ["regulator"],
        }));
    deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the permissions")
        .push(json!({ "acts": "operator-login", "permission": "grant_read" }));
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    state(&mut host, "a balance");
    let _ = host.tick();

    let (receipts, checkpoints) = (host.receipts_key().clone(), host.checkpoints_key().clone());
    assert_eq!(receipts.as_str(), deployment.public("receipts"));
    assert_eq!(checkpoints.as_str(), deployment.public("checkpoints"));
    assert_ne!(receipts, checkpoints);
    for other in [deployment.public("operator"), deployment.public("notices")] {
        assert_ne!(receipts.as_str(), other);
        assert_ne!(checkpoints.as_str(), other);
    }
    let asked = support::KeyStore::path("two-keys", "checkpoints");
    assert!(
        deployment
            .keys
            .asked
            .lock()
            .expect("the asks")
            .contains(&asked),
        "resolved by name from the key store"
    );

    // A regulator granted the trail reads it, and is given a receipt of the stated entry.
    let regulator = json!({
        "party": "fin-regulator", "acts": "examiner-3", "role": "regulator", "kind": "person",
    });
    let grant: rutent_contracts::core_internal::PermissionChange = serde_json::from_value(json!({
        "request": "grant-1",
        "permission": "perm-reg-1",
        "grantee": regulator,
        "scope": { "kind": "trail" },
        "by": { "party": "operator-party", "acts": "operator-login", "role": "operator", "kind": "person" },
        "at": now(),
    }))
    .expect("a permission change");
    let granted = <rutent_core_host::policy::PolicySide as Reads>::grant_permission(
        &mut host.policy(),
        &grant,
    )
    .expect("decided");
    assert!(
        matches!(
            granted.outcome,
            rutent_contracts::core_internal::Answer::Permit { .. }
        ),
        "{granted:?}"
    );
    let check: ReadCheck = serde_json::from_value(json!({
        "request": "read-1",
        "reader": regulator,
        "reads": { "kind": "trail" },
        "permission": "perm-reg-1",
        "at": now(),
    }))
    .expect("a read check");
    let receipt = match host.issue_receipt(&check, 0).expect("issued") {
        Issued::Receipt(receipt) => receipt,
        Issued::Refused(answer) => panic!("policy refused the read: {answer:?}"),
    };
    let entry = host.log().entries()[0].1.clone();
    let log = id("two-keys-log");
    assert!(check_receipt(&receipt, &receipts, &log, &entry).is_ok());
    assert!(
        check_receipt(&receipt, &checkpoints, &log, &entry).is_err(),
        "a receipt never checks against the checkpoints' key"
    );

    // The published checkpoints, against each key.
    let published: Vec<Vec<u8>> = host.publication().checkpoints().into_values().collect();
    let openings: Vec<Vec<u8>> = host.publication().openings().into_values().collect();
    assert!(published.len() >= 3, "{}", published.len());
    let records: Vec<Vec<u8>> = lines(&deployment.dir.join("host/log.jsonl"));
    let schedule = Schedule::new(
        &Timestamp::new(settings.checkpoints.first.as_str()).expect("a time"),
        settings.checkpoints.every_seconds,
    )
    .expect("a schedule");
    let through = Some(published.len() as u64 - 1);
    let clean = |key| {
        Checker::new(key, log.clone(), schedule)
            .check(&records, &published, &openings, through)
            .is_clean()
    };
    assert!(
        clean(checkpoints.clone()),
        "signed with the checkpoints' key"
    );
    assert!(!clean(receipts.clone()), "never with the receipts'");
}

/// Each tick of the schedule due has its checkpoint, signed and at the schedule's time, and its opening at the
/// publication point, in their two places (`THR-130`: the openings apart, for the appointed checker alone). Publication
/// is at least once: a tick whose write fails publishes nothing it can't finish and acknowledges nothing, so every
/// checkpoint is handed out again and reaches the point on the next tick, those already there written again as
/// no-ops; and the checker finds the published series whole against the log.
// verifies: REQ-AUD-14, OBL-8
#[test]
fn every_checkpoint_and_its_opening_reach_the_publication_point_on_the_schedule() {
    let deployment = deployment("publish");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    state(&mut host, "a balance");

    // The openings' place can't be written: nothing is acknowledged, and every checkpoint stays pending.
    let openings_dir = deployment.dir.join("publication/openings");
    std::fs::remove_dir(&openings_dir).expect("the openings' directory");
    std::fs::write(&openings_dir, b"not a directory").expect("a file in its place");
    let round = host.tick();
    assert!(
        matches!(round.checkpoints, Some(Err(_))),
        "{:?}",
        round.checkpoints
    );
    let pending = host.checkpoints_pending();
    assert!(
        pending >= 3,
        "every due tick's checkpoint pending: {pending}"
    );
    assert!(
        host.publication().checkpoints().is_empty(),
        "no checkpoint without its opening"
    );

    // A different word already at a tick's place is refused, never overwritten, and nothing is acknowledged.
    std::fs::remove_file(&openings_dir).expect("the file");
    std::fs::create_dir(&openings_dir).expect("the directory again");
    let squatted = deployment
        .dir
        .join(format!("publication/checkpoints/{}.json", tick_text(0)));
    std::fs::write(&squatted, b"another word for tick 0").expect("a file at tick 0's place");
    assert!(matches!(host.tick().checkpoints, Some(Err(_))));
    assert_eq!(host.checkpoints_pending(), pending, "none acknowledged");
    assert_eq!(
        std::fs::read(&squatted).expect("still there"),
        b"another word for tick 0",
        "never overwritten"
    );

    // Once it can be, the next tick publishes every one, in tick order, each with its opening.
    std::fs::remove_file(&squatted).expect("removed");
    let round = host.tick();
    assert!(
        matches!(round.checkpoints, Some(Ok(n)) if n >= pending),
        "{:?}",
        round.checkpoints
    );
    assert_eq!(host.checkpoints_pending(), 0);
    let checkpoints = host.publication().checkpoints();
    let openings = host.publication().openings();
    assert_eq!(
        checkpoints.keys().collect::<Vec<_>>(),
        openings.keys().collect::<Vec<_>>(),
        "every checkpoint with its opening"
    );
    let schedule = Schedule::new(
        &Timestamp::new(settings.checkpoints.first.as_str()).expect("a time"),
        settings.checkpoints.every_seconds,
    )
    .expect("a schedule");
    for (k, (tick, bytes)) in checkpoints.iter().enumerate() {
        assert_eq!(
            tick_of(tick),
            Some(k as u64),
            "each tick from the first, none skipped"
        );
        let checkpoint: serde_json::Value = serde_json::from_slice(bytes).expect("JSON");
        assert_eq!(
            checkpoint["at"].as_str(),
            schedule.at(k as u64).as_ref().map(Timestamp::as_str),
            "at the schedule's time"
        );
        assert!(
            checkpoint.get("salt").is_none() && openings[tick] != *bytes,
            "the salt only in the opening"
        );
    }
    let due = schedule
        .closed_through(
            i128::from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("after 1970")
                    .as_secs(),
            ) * 1_000_000_000,
        )
        .expect("ticks due");
    assert!(checkpoints.len() as u64 > due, "every tick due published");

    // Again: nothing new is due, nothing is pending, and what is there is unchanged.
    let _ = host.tick();
    assert_eq!(host.publication().checkpoints(), checkpoints);
    let report = Checker::new(host.checkpoints_key().clone(), id("publish-log"), schedule).check(
        &lines(&deployment.dir.join("host/log.jsonl")),
        &checkpoints.values().cloned().collect::<Vec<_>>(),
        &openings.values().cloned().collect::<Vec<_>>(),
        Some(checkpoints.len() as u64 - 1),
    );
    assert!(report.is_clean(), "{:?}", report.findings);
}

/// A deployment that ran: two statements stated, its checkpoints published, every copy caught up. Its log's entries'
/// records, and the commitments stated.
fn ran(deployment: &Deployment, settings: &Settings) -> (Vec<Vec<u8>>, Vec<Digest>) {
    let mut host = CoreHost::start(settings).expect("the host starts");
    let stated = vec![state(&mut host, "first"), state(&mut host, "second")];
    let round = host.tick();
    assert!(
        matches!(round.checkpoints, Some(Ok(n)) if n >= 3),
        "{:?}",
        round.checkpoints
    );
    assert_eq!(
        host.copies_behind(),
        stores::Behind::default(),
        "every copy caught up"
    );
    // The revocation list recorded at the start (`T-030-03`), and the two statements.
    let records = lines(&deployment.dir.join("host/log.jsonl"));
    assert_eq!(records.len(), 3);
    (records, stated)
}

/// The restore drill (`T-030-05` (4)): the core host's volume is lost, the log, the evidence store and the checkpoint
/// store are restored from their copies, and Core reopens on the restored log with every entry the copies held, every
/// statement they kept, and the checkpoints already issued, which hold against it. Before the restore, a host started
/// on the empty volume is refused, not started empty: its copies hold what its stores don't.
// verifies: NFR-6, INV-7, REQ-AUD-1
#[test]
fn log_evidence_store_and_checkpoints_restored_from_their_copies_reopen_core_with_every_entry_the_copies_held()
 {
    let deployment = deployment("drill");
    let settings = deployment.settings();
    let (records, stated) = ran(&deployment, &settings);
    let checkpoints = lines(&deployment.dir.join("host/checkpoints.jsonl"));

    deployment.lose_the_host_volume();
    assert!(
        matches!(
            CoreHost::start(&settings),
            Err(StartRefused::Store(StoreRefused::LogStore(
                rutent_core_audit::log::store::StoreError::Diverged(_)
            )))
        ),
        "an empty volume beside a full copy is refused"
    );
    // A restore never writes over a store: a log, or an evidence store, that holds anything is not lost.
    let (log, kept) = (
        deployment.dir.join("host/log.jsonl"),
        deployment.dir.join("host/evidence/kept"),
    );
    std::fs::write(&log, b"{}\n").expect("a log holding a record");
    assert!(
        matches!(stores::restore(&settings), Err(stores::RestoreRefused::NotLost(p)) if p == log),
        "a log holding a record"
    );
    std::fs::write(&log, b"").expect("an empty log");
    std::fs::create_dir_all(&kept).expect("the evidence store's directory");
    std::fs::write(kept.join("left.json"), b"{}").expect("an evidence store holding a file");
    assert!(
        matches!(stores::restore(&settings), Err(stores::RestoreRefused::NotLost(p)) if p == settings.evidence.dir),
        "an evidence store holding a file"
    );
    std::fs::remove_file(kept.join("left.json")).expect("removed");
    let restored = stores::restore(&settings).expect("restored");
    assert_eq!(restored.log, records.len());
    assert_eq!(restored.kept, stated.len());
    assert_eq!(restored.checkpoints, checkpoints.len());
    assert!(
        matches!(
            stores::restore(&settings),
            Err(stores::RestoreRefused::NotLost(_))
        ),
        "a restore never writes over a store"
    );

    let mut host = CoreHost::start(&settings).expect("Core reopens on the restored stores");
    let reopened: Vec<Vec<u8>> = host
        .log()
        .entries()
        .iter()
        .map(|(_, e)| rutent_core_audit::log::record(e).expect("a record"))
        .collect();
    assert_eq!(reopened, records, "every entry the copies held");
    let mut sources = host.sources();
    for commitment in stated {
        assert_eq!(
            sources.supply(&Need {
                input: id("order-1"),
                from: Source::Kept(commitment),
            }),
            Reply::Given(Said::Yes),
            "every statement the copies kept"
        );
    }
    assert_eq!(
        lines(&deployment.dir.join("host/checkpoints.jsonl")),
        checkpoints
    );
    assert_eq!(host.copies_behind(), stores::Behind::default());
    assert!(
        matches!(host.tick().checkpoints, Some(Ok(_))),
        "and runs on"
    );
}

/// A restored log that fails its own checks is refused as the host starts, before Core reopens or takes a call: a record
/// altered so it is no entry is refused by the log as it opens, and a record removed, so the history no longer holds
/// against the checkpoints already issued over it, is refused by the checkpointer.
// verifies: REQ-AUD-1, INV-6
#[test]
fn restored_log_that_fails_its_own_checks_is_refused_before_core_takes_a_call() {
    for (name, tamper) in [("altered", 0usize), ("removed", 1usize)] {
        let deployment = deployment(name);
        let settings = deployment.settings();
        let (records, _) = ran(&deployment, &settings);
        deployment.lose_the_host_volume();
        let copy = deployment.dir.join("copies/log.jsonl");
        let mut held = lines(&copy);
        if tamper == 0 {
            held[1] = b"{\"kind\":\"not an entry\"}".to_vec();
        } else {
            held.remove(0);
        }
        let mut text = held.join(&b'\n');
        text.push(b'\n');
        std::fs::write(&copy, text).expect("the copy, tampered with");
        let restored = stores::restore(&settings).expect("the restore checks nothing itself");
        assert_eq!(restored.log, records.len() - tamper);
        match CoreHost::start(&settings) {
            Err(StartRefused::Store(StoreRefused::Log(_))) if tamper == 0 => {}
            Err(StartRefused::Checkpoints(_)) if tamper == 1 => {}
            other => panic!(
                "{name}: not refused before Core reopened: {:?}",
                other.err()
            ),
        }
    }
}

/// A statement on the evidence store's shelf, as the shelf holds one, at `place`, its commitment ending in `n`.
fn shelved(place: u64, n: u8) -> rutent_core_audit::receipts::store::Shelved {
    serde_json::from_value(json!({
        "place": place,
        "kept": {
            "commitment": { "algorithm": "sha-256", "value": format!("{}{n:02x}", "ab".repeat(31)) },
            "salt": rutent_core_audit::log::kept::base64url(&[n; 32]),
            "bytes": rutent_core_audit::log::kept::base64url(format!("statement {n}").as_bytes()),
        },
    }))
    .expect("a shelved statement")
}

/// The evidence store's copy takes every statement and every erasure, in order, so it never keeps what the store
/// erased (`REQ-AUD-13`); a copy that can't be written falls behind, counted, and catches up on the next change, or on
/// the next start; and a copy keeping a statement the store neither keeps nor erased is refused.
// verifies: NFR-6, REQ-AUD-13
#[test]
fn evidence_stores_copy_takes_every_statement_and_erasure_and_never_keeps_what_was_erased() {
    use rutent_core_audit::receipts::store::{DirectoryShelf, Shelf as _};
    use rutent_core_host::stores::{CopiedShelf, ShelfWatch};
    let deployment = Deployment::new("shelf");
    let (dir, copy) = (
        deployment.dir.join("host/evidence"),
        deployment.dir.join("copies/evidence"),
    );
    let load = |path: &std::path::Path| {
        DirectoryShelf::open(path)
            .and_then(|mut s| s.load())
            .expect("the copy reads")
    };
    let (one, two, three) = (shelved(0, 1), shelved(1, 2), shelved(2, 3));
    {
        let watch = ShelfWatch::default();
        let mut shelf = CopiedShelf::open(&dir, &copy, watch.clone()).expect("opened");
        shelf.put(&one).expect("put");
        shelf.put(&two).expect("put");
        shelf.erase(&one.kept.commitment).expect("erased");
        assert_eq!(watch.behind(), 0);
        // The copy's directory can't be written: the store goes on, and the copy falls behind.
        let kept = copy.join("kept");
        std::fs::rename(&kept, copy.join("kept-away")).expect("moved");
        std::fs::write(&kept, b"not a directory").expect("a file in its place");
        shelf.put(&three).expect("the store takes it");
        assert_eq!(watch.behind(), 1);
        std::fs::remove_file(&kept).expect("the file");
        std::fs::rename(copy.join("kept-away"), &kept).expect("moved back");
        shelf.erase(&two.kept.commitment).expect("erased");
        assert_eq!(watch.behind(), 0, "caught up, in order");
        assert!(
            !watch.failed().is_set(),
            "the copy's failure never stops the store"
        );
    }
    let held = load(&copy);
    assert_eq!(held.kept, vec![three.clone()], "only what the store keeps");
    assert_eq!(held.erased.len(), 2, "and every erasure");

    // An erasure the copy missed is sent to it on the next start.
    {
        let mut shelf = DirectoryShelf::open(&dir).expect("the store alone");
        shelf
            .erase(&three.kept.commitment)
            .expect("erased behind the copy's back");
    }
    let watch = ShelfWatch::default();
    drop(CopiedShelf::open(&dir, &copy, watch.clone()).expect("opened again"));
    assert_eq!(watch.behind(), 0);
    assert!(load(&copy).kept.is_empty(), "the copy erased it too");

    // A copy keeping what the store neither keeps nor erased is refused.
    {
        let mut other = DirectoryShelf::open(&copy).expect("the copy alone");
        other.put(&shelved(3, 4)).expect("put");
    }
    assert!(CopiedShelf::open(&dir, &copy, ShelfWatch::default()).is_err());
}

/// A write to the evidence store's own shelf that fails stops the host too, as a failed sync of the log does: the
/// statement isn't kept, and the host answers nothing more until it is started again on what the disk holds.
// verifies: INV-7, NFR-5
#[test]
fn core_host_stops_when_the_evidence_stores_write_fails() {
    let deployment = deployment("shelf-fails");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    state(&mut host, "first");
    let kept = deployment.dir.join("host/evidence/kept");
    std::fs::rename(&kept, deployment.dir.join("host/evidence/kept-away")).expect("moved");
    std::fs::write(&kept, b"not a directory").expect("a file in its place");
    assert!(
        host.keep_statement(&statement(&host, &now(), "second"))
            .is_err()
    );
    assert!(host.stopped().is_some(), "the host stopped");
    drop(host);
    std::fs::remove_file(&kept).expect("the file");
    std::fs::rename(deployment.dir.join("host/evidence/kept-away"), &kept).expect("moved back");
    let host = CoreHost::start(&settings).expect("the host starts again");
    // The revocation list recorded at the first start (`T-030-03`), and the first statement.
    assert_eq!(host.log().entries().len(), 2);
}

/// Rewrites the copy at `copy` without its last record.
fn drop_last_record(copy: &std::path::Path) -> usize {
    let mut held = lines(copy);
    held.pop();
    let mut text = held.join(&b'\n');
    text.push(b'\n');
    std::fs::write(copy, text).expect("the copy, one record shorter");
    held.len()
}

/// The copies lag independently, so a restore can be taken from copies of different ages (`T-033-01`, the runbook's
/// first operator case). A log copy behind the checkpoints already issued over it is restored as it is, and the host
/// started on it is refused before Core reopens: the history it holds no longer holds against every checkpoint issued
/// for it, which fails closed and needs the operator. A checkpoint copy behind the log is not a hole: the host starts,
/// the checkpointer issues again the checkpoints the copy lacks, to the same bytes, and the publication point is as it
/// was.
// verifies: NFR-6, INV-6
#[test]
fn copies_that_lag_differently_fail_closed_when_the_log_is_behind_and_catch_up_when_the_checkpoints_are()
 {
    // The log's copy a record behind its checkpoints.
    let first = deployment("lag-log");
    let settings = first.settings();
    let (records, _) = ran(&first, &settings);
    let full = std::fs::read(first.dir.join("copies/log.jsonl")).expect("the log's copy");
    first.lose_the_host_volume();
    let kept = drop_last_record(&first.dir.join("copies/log.jsonl"));
    assert_eq!(kept, records.len() - 1);
    let restored = stores::restore(&settings).expect("the restore checks nothing itself");
    assert_eq!(restored.log, records.len() - 1);
    assert!(
        matches!(
            CoreHost::start(&settings),
            Err(StartRefused::Checkpoints(_))
        ),
        "a log behind the checkpoints issued over it is refused before Core reopens"
    );
    // The operator finds the fuller copy (a snapshot of the copies' volume): lost again and restored from it, the
    // host starts and every entry is there.
    first.lose_the_host_volume();
    std::fs::write(first.dir.join("copies/log.jsonl"), full).expect("the fuller copy");
    stores::restore(&settings).expect("restored from the fuller copy");
    let host = CoreHost::start(&settings).expect("the fuller copy starts the host");
    assert_eq!(host.log().entries().len(), records.len());
    drop(host);

    // The checkpoints' copy a checkpoint behind the log.
    let second = deployment("lag-checkpoints");
    let settings = second.settings();
    let (records, _) = ran(&second, &settings);
    let checkpoints = lines(&second.dir.join("host/checkpoints.jsonl"));
    let published = {
        let host = CoreHost::start(&settings).expect("the host starts");
        host.publication().checkpoints()
    };
    second.lose_the_host_volume();
    let kept = drop_last_record(&second.dir.join("copies/checkpoints.jsonl"));
    assert_eq!(kept, checkpoints.len() - 1);
    stores::restore(&settings).expect("restored");
    let mut host = CoreHost::start(&settings).expect("a checkpoint copy behind is not a hole");
    assert_eq!(host.log().entries().len(), records.len());
    let round = host.tick();
    assert!(
        matches!(round.checkpoints, Some(Ok(_))),
        "{:?}",
        round.checkpoints
    );
    assert_eq!(
        lines(&second.dir.join("host/checkpoints.jsonl")),
        checkpoints,
        "the checkpoints issued again are the ones issued before, to the byte"
    );
    assert_eq!(host.publication().checkpoints(), published);
    assert_eq!(host.copies_behind(), stores::Behind::default());
}

/// Another file at a tick's place stops every tick at that checkpoint (`T-033-01`, the runbook's second operator
/// case): it is never overwritten, nothing from it on is published or acknowledged, and every tick keeps failing until
/// the operator removes it, after which every checkpoint from it on is published, in order.
// verifies: REQ-AUD-14, OBL-8
#[test]
fn another_file_at_a_ticks_place_stops_publication_from_that_tick_until_the_operator_removes_it() {
    let deployment = deployment("squat");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    state(&mut host, "a balance");
    let squatted = deployment
        .dir
        .join(format!("publication/checkpoints/{}.json", tick_text(1)));
    std::fs::create_dir_all(squatted.parent().unwrap()).expect("the directory");
    std::fs::write(&squatted, b"another word for tick 1").expect("a file at tick 1's place");
    for round in 0..3 {
        assert!(
            matches!(host.tick().checkpoints, Some(Err(_))),
            "round {round}: every tick stops at it"
        );
        assert!(
            host.publication()
                .checkpoints()
                .keys()
                .all(|t| tick_of(t) <= Some(1)),
            "round {round}: nothing after the squatted tick is published (tick 1's own place holds the other file): {:?}",
            host.publication().checkpoints().keys().collect::<Vec<_>>()
        );
        assert!(host.checkpoints_pending() >= 3, "none acknowledged");
    }
    assert_eq!(
        std::fs::read(&squatted).expect("still there"),
        b"another word for tick 1"
    );
    std::fs::remove_file(&squatted).expect("the operator removes it");
    assert!(matches!(host.tick().checkpoints, Some(Ok(_))));
    assert_eq!(host.checkpoints_pending(), 0);
    let published = host.publication().checkpoints();
    assert!(published.len() >= 3);
    for (k, tick) in published.keys().enumerate() {
        assert_eq!(tick_of(tick), Some(k as u64), "in order, none skipped");
    }
}

/// A checkpoint that waits is a figure in the host's own metrics, from the first tick that leaves it unpublished until
/// one publishes it (`OBL-8`): its count, and how long the oldest has waited against one period of the schedule.
// verifies: REQ-AUD-14
#[test]
fn a_checkpoint_that_cannot_be_published_is_counted_and_timed_in_the_metrics_until_it_is() {
    let deployment = deployment("squat-metrics");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    let mut timer = rutent_core_host::timer::Timer::new(&settings.tick);
    state(&mut host, "a balance");
    let squatted = deployment
        .dir
        .join(format!("publication/checkpoints/{}.json", tick_text(1)));
    std::fs::create_dir_all(squatted.parent().unwrap()).expect("the directory");
    std::fs::write(&squatted, b"another word for tick 1").expect("a file at tick 1's place");
    let bound = std::time::Duration::from_secs(settings.checkpoints.every_seconds);
    for round in 0..2 {
        timer.turn(|| host.tick());
        let seen = host.metrics_snapshot(&timer, std::time::Instant::now());
        assert!(seen.checkpoints_unpublished >= 3, "round {round}");
        assert_eq!(seen.checkpoint_bound, bound);
        let lag = seen.checkpoint_lag.expect("a tick has tried");
        assert!(lag < bound, "round {round}: only just begun waiting");
        assert!(
            seen.firing()
                .iter()
                .all(|a| a.name != "CheckpointPublicationLate")
        );
    }
    // The same waiting, an hour on: past its period, the alert fires.
    let later = std::time::Instant::now() + bound + std::time::Duration::from_secs(1);
    let late = host.metrics_snapshot(&timer, later);
    assert!(
        late.firing()
            .iter()
            .any(|a| a.name == "CheckpointPublicationLate")
    );
    assert!(late.render().contains("rutent_checkpoints_unpublished "));
    std::fs::remove_file(&squatted).expect("the operator removes it");
    timer.turn(|| host.tick());
    let seen = host.metrics_snapshot(&timer, later);
    assert_eq!(seen.checkpoints_unpublished, 0);
    assert_eq!(seen.checkpoint_lag, Some(std::time::Duration::ZERO));
    assert!(
        seen.firing()
            .iter()
            .all(|a| a.name != "CheckpointPublicationLate")
    );
}

/// A write the kill cut off leaves a `<tick>.json.part` at the publication point. It is never published: the listing of
/// published checkpoints doesn't hold it, and the host that starts again completes it from the checkpoint the
/// checkpointer hands out again (`Publication::publish`, at least once), writing the whole checkpoint over whatever the
/// part held and renaming it into place only then: a half-written or altered part is never promoted unverified, and no
/// `.part` remains.
// verifies: REQ-AUD-14, NFR-6
#[test]
fn a_part_the_kill_cut_off_is_never_published_and_is_completed_from_the_checkpoint_handed_out_again()
 {
    let dir = std::env::temp_dir().join(format!("rutent-part-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let publication =
        rutent_core_host::stores::Publication::open(&dir).expect("the publication point");
    let (checkpoint, opening) = (br#"{"tick":"0000000000000014"}"#.to_vec(), b"{}".to_vec());
    // The kill landed after the first bytes of the checkpoint were written to its part.
    let part = dir.join("checkpoints/0000000000000014.json.part");
    std::fs::write(&part, b"{\"tick\":\"00000").expect("a stray part");
    assert!(
        publication.checkpoints().is_empty(),
        "a part is not a published checkpoint"
    );
    publication
        .publish("0000000000000014", &checkpoint, &opening)
        .expect("published again, at least once");
    assert_eq!(
        publication.checkpoints().get("0000000000000014"),
        Some(&checkpoint),
        "the whole checkpoint, not what the part held"
    );
    assert!(!part.exists(), "no part remains");
    // Again: the same bytes are a no-op.
    publication
        .publish("0000000000000014", &checkpoint, &opening)
        .expect("a no-op");
    let _ = std::fs::remove_dir_all(&dir);
}
