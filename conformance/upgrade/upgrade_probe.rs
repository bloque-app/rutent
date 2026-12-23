//! The upgrade probe: a log written by Core at one revision, opened by Core at another, in another process.
//!
//! `conformance/upgrade/run.sh` copies this file into `conformance/scenarios/tests/upgrade_probe.rs` of each revision's
//! checkout and runs one test of it at a time, each in a process of its own. Nothing passes between them but files.
//!
//! - A **writer** runs a case's steps on the assembled Core, then writes what Core keeps through Core's own stores:
//!   - the log's records through the log's `FileStore`;
//!   - the checkpoint store's records through another `FileStore`;
//!   - the evidence store's statements through its `DirectoryShelf`.
//!
//!   It also writes the simulated world's fingerprint (`world.json`) and the state of its own Core reopened on its own
//!   log (`state.json`).
//! - A **reader** first replays the case's steps that change the simulated world, so the simulated providers, their
//!   networks and the module platform stand as the writer left them, and asserts that they do. It then drops
//!   everything its own run wrote to its disk, loads the writer's files read back through the same stores, and
//!   restarts Core on them. Core reads only the writer's log, checkpoints and kept evidence.
//!
//! The limit: Core is opened through the assembly's restart, which reopens it through Core's own entry point
//! (`rutent_core_orch::schedule::reopen`, the one the core host's start calls), not through `CoreHost::start`. The
//! standalone deployment runs no stuck order, and its simulated providers have no move of unknown outcome, so no
//! revision can write these logs through the core host without changing it. The core host's start also binds a log to
//! its deployment's keys, registers and platform record, which a scenario's log doesn't carry.
//!
//! Each case prints one line starting `UPGRADE-CASE`, and the control its facts as `UPGRADE-CONTROL` lines; the
//! workflow's gate fails if a case's line is missing. Every test is `#[ignore]`d, so a plain `cargo test` runs none.

#![allow(dead_code)]

mod execution_support;
mod failure_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::core_internal::{Action, Entry, Receipt, What};
use rutent_contracts::router_api::Id;
use rutent_core_audit::log::Store;
use rutent_core_audit::log::store::FileStore;
use rutent_core_audit::receipts::store::{DirectoryShelf, Shelf};
use rutent_core_orch::segments::SegmentOutcome;
use rutent_core_orch::stuck::{Moved, Resolved};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, StepError};
use rutent_scenarios::harness::Scenario;
use rutent_scenarios::kit::{self, id};
use serde_json::{Value, json};

const IN: &str = "sim-join-in";
const EXCHANGE: &str = "sim-join-exchange";
const QUICK: &str = "sim-join-ramp-quick";
const PROOF: &str = "sim-join-ramp-proof";
const OUT: &str = "sim-join-out";

/// The seed every case runs under.
const SEED: u64 = 1;

/// The networks the joined providers' world holds, as far as they exist in it.
const NETWORKS: [&str; 5] = [
    "sim-join-chain",
    "sim-join-ledger",
    "sim-join-in-bank",
    "sim-join-out-bank",
    "sim-join-exchange-ledger",
];

// ---------------------------------------------------------------------------------------------------------------------
// Where the files go, and the run's own name.

fn root() -> PathBuf {
    PathBuf::from(
        std::env::var("RUTENT_UPGRADE_DIR")
            .expect("RUTENT_UPGRADE_DIR names the probe's directory"),
    )
}

/// The commit of the checkout this binary was built in, as that checkout's own `git rev-parse HEAD` says: read from
/// the place the binary was compiled at, never from a value the run passes in.
fn commit() -> String {
    let built_in = env!("CARGO_MANIFEST_DIR");
    let out = std::process::Command::new("git")
        .args(["-C", built_in, "rev-parse", "HEAD"])
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "the checkout at {built_in} names its commit"
    );
    let commit = String::from_utf8(out.stdout)
        .expect("UTF-8")
        .trim()
        .to_owned();
    assert!(
        commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()),
        "a full commit: {commit}"
    );
    commit
}

fn case_dir(name: &str) -> PathBuf {
    root().join(name)
}

// ---------------------------------------------------------------------------------------------------------------------
// The case's steps, on the joined providers' world (from the faults suite, `simulated_faults.rs`).

/// The order across the joined providers.
fn across(name: &str, session: &Id) -> rutent_core_orch::intake::OrderRequest {
    request(
        name,
        session,
        kit::AMOUNT,
        IN,
        outer("sim-join-in-bank", "COP"),
        outer("sim-join-out-bank", "USD"),
        OUT,
        OTHER,
        "lowest_total_cost",
    )
}

/// The scenario every case's Core is put together and restarted under.
fn scenario(ramp: &str) -> Scenario {
    Scenario::new("execution", "AC-5", given(&[IN, EXCHANGE, ramp, OUT]))
}

/// A stuck segment and what its mover reported of it.
struct Reported {
    core: Core,
    order: Id,
    ramp: Id,
    ramp_provider: &'static str,
    version: u64,
    /// The report's statement; none before anything is reported.
    statement: Option<Receipt>,
    outcome: Resolved,
}

/// The ramp's transfer left unknown, as `transfer` says. Where `refused`, the ramp refuses the status question Core's
/// run puts right after, so nothing is kept and the schedule's question at its cadence is the first it answers.
fn ramp_left_unknown(
    ramp_provider: &'static str,
    name: &str,
    transfer: Behaviour,
    refused: bool,
) -> (Core, Id, Id) {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, ramp_provider, OUT]);
    core.world().script_for(ramp_provider, "transfer", transfer);
    if refused {
        core.world()
            .script_for(ramp_provider, "status_query", Behaviour::act(Act::Refuse));
    }
    let (order, ran) = run(&mut core, across(name, &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[2].outcome, SegmentOutcome::Unknown(_)),
        "the ramp's outcome is not known: {segments:?}"
    );
    assert_eq!(segments.len(), 3, "nothing is handed over after it yet");
    let ramp = segments[2].segment.clone();
    (core, order, ramp)
}

/// The ramp's transfer of unknown outcome that failed, Core's run asking where it stands right after.
fn unknown_that_failed(name: &str) -> (Core, Id, Id) {
    ramp_left_unknown(QUICK, name, Behaviour::unknown_that_failed(), false)
}

/// Core's schedule declares the part stuck past its time and reports what the ramp said to its mover.
fn declared_and_reported(core: &mut Core) -> (u64, Receipt) {
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    round
        .reported
        .iter()
        .find_map(|r| r.taken.as_ref().ok().map(|v| (*v, r.statement.clone())))
        .unwrap_or_else(|| panic!("the mover's report was taken: {:?}", round.reported))
}

/// The ramp left unknown that, asked again, said settled below the evidence floor its tuples were raised to: it settled
/// nothing, went stuck, and its settled answer was reported to its mover as done. Not confirmed.
fn reported_done(ramp_provider: &'static str, name: &str) -> Reported {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut core, order, ramp) = ramp_left_unknown(
        ramp_provider,
        name,
        Behaviour {
            act: Act::Unknown,
            unrecorded: true,
            ..Behaviour::default()
        },
        true,
    );
    core.set_status_cadence(ramp_provider, 10);
    floor_on(&mut core, ramp_provider, EvidenceGrade::PublicRecord);
    asked_again(&mut core, &ramp);
    let (version, statement) = declared_and_reported(&mut core);
    Reported {
        core,
        order,
        ramp,
        ramp_provider,
        version,
        statement: Some(statement),
        outcome: Resolved::Done,
    }
}

/// The ramp left unknown that failed, declared stuck and its failure reported to its mover. Not confirmed.
fn reported_failed(name: &str) -> Reported {
    let (mut core, order, ramp) = unknown_that_failed(name);
    let (version, statement) = declared_and_reported(&mut core);
    Reported {
        core,
        order,
        ramp,
        ramp_provider: QUICK,
        version,
        statement: Some(statement),
        outcome: Resolved::Failed,
    }
}

/// The ramp's failed transfer of unknown outcome, not reported yet.
fn not_reported(name: &str) -> Reported {
    let (core, order, ramp) = unknown_that_failed(name);
    Reported {
        core,
        order,
        ramp,
        ramp_provider: QUICK,
        version: 0,
        statement: None,
        outcome: Resolved::Failed,
    }
}

/// Core's schedule asks the ramp again at its cadence, on the first tick it is due, and keeps what it answers.
fn asked_again(core: &mut Core, ramp: &Id) {
    for _ in 0..6 {
        core.clock.advance(10);
        if let Some(tried) = core
            .tick()
            .statuses
            .into_iter()
            .find(|s| &s.unknown.segment == ramp)
        {
            assert!(tried.kept.is_some(), "{tried:?}");
            return;
        }
    }
    panic!("the ramp was asked again")
}

fn floor_on(
    core: &mut Core,
    provider: &str,
    grade: rutent_contracts::provider_role::EvidenceGrade,
) {
    let tuples: Vec<_> = core
        .installed
        .iter()
        .filter(|one| one.advertisement.statement().statement.provider == provider)
        .flat_map(|one| rutent_prov::catalogue::tuples_of(&one.advertisement.statement().statement))
        .collect();
    assert!(!tuples.is_empty());
    for tuple in tuples {
        core.set_evidence_floor(tuple, grade);
    }
}

/// Puts on the public network the movements the ramp's last unrecorded operation says it made.
fn movement_made_public(core: &mut Core, provider: &str, order: &Id, segment: &Id) {
    let word: Value =
        serde_json::from_slice(&core.kept_result(order, segment).expect("kept")).expect("JSON");
    let operation = core
        .world()
        .journal(provider)
        .iter()
        .rev()
        .find(|e| e.behaviour.unrecorded)
        .expect("the operation in its books")
        .operation
        .statement
        .clone();
    let advertisement = core
        .installed
        .iter()
        .find(|one| one.advertisement.statement().statement.provider == provider)
        .expect("installed")
        .advertisement
        .statement()
        .statement
        .clone();
    let movements = rutent_conformance::sim::movements_made(
        &operation,
        &word["statement"],
        Some(&advertisement),
    );
    assert!(!movements.is_empty(), "{word}");
    for movement in &movements {
        assert_eq!(core.world().record_movement(movement), None);
    }
}

/// An actor of `party` acting as `acts`, a person in the operator's role.
fn desk(party: &str, acts: &str) -> rutent_contracts::core_internal::Actor {
    rutent_contracts::core_internal::Actor {
        party: id(party),
        acts: id(acts),
        role: rutent_contracts::core_internal::Role::Operator,
        kind: rutent_contracts::core_internal::ActorKind::Person,
    }
}

/// The confirmer, of another desk than the mover's, listed and let confirm an outcome.
fn bob(core: &Core) -> rutent_contracts::core_internal::Actor {
    let bob = desk("desk-b", "bob");
    let mut registers = core.registers();
    registers.list(&bob);
    registers.permit(&bob, rutent_core_authz::roles::Permission::ConfirmOutcome);
    bob
}

impl Reported {
    /// This report's Core restarted on its own log, as a reader's replay repeats a restart of the writer's.
    fn restarted(mut self) -> Self {
        let core = self.core;
        self.core = scenario(self.ramp_provider).restart(core, SEED, &mut Reference);
        self
    }

    /// The report's confirmation resting on `other`.
    fn confirm_naming(&mut self, other: &[u8]) -> Result<Moved, StepError> {
        let who = bob(&self.core);
        let statement = self.statement.clone().expect("a report to confirm");
        self.core.confirm_reported_outcome(
            &self.order,
            &self.ramp,
            &who,
            rutent_core_orch::schedule::ReportNamed {
                outcome: self.outcome,
                version: self.version,
                evidence: &statement,
            },
            other,
        )
    }

    /// The confirmation on the moving provider's own answer, the report's own statement.
    fn confirm_own(&mut self) -> Result<Moved, StepError> {
        let own = self.own_statement();
        self.confirm_naming(&own)
    }

    /// The bytes of the statement the report rests on, the moving provider's own: the stated entry at the report's
    /// receipt, as the evidence store keeps it.
    fn own_statement(&self) -> Vec<u8> {
        let at = self.statement.as_ref().expect("a report");
        let commitment = self
            .core
            .log()
            .entries()
            .iter()
            .find_map(|(receipt, entry)| match entry {
                Entry::Stated(s) if receipt == at => Some(s.commitment.clone()),
                _ => None,
            })
            .expect("the report's statement is a stated entry of the log");
        let kept = self.core.disk().shelf_contents().expect("the shelf").kept;
        let held = kept
            .iter()
            .find(|k| k.kept.commitment == commitment)
            .expect("the evidence store keeps it");
        rutent_core_audit::log::kept::from_base64url(held.kept.bytes.as_str()).expect("its bytes")
    }

    /// Whether the segment's latest kept result is the statement the report rests on.
    fn report_rests_on_the_kept_result(&mut self) -> bool {
        let own = self.own_statement();
        self.core.kept_result(&self.order, &self.ramp).as_deref() == Some(own.as_slice())
    }

    /// The confirmation on another maker's statement: the ramp's kept result restated and signed by the order's
    /// other party, `OUT`.
    fn confirm_other(&mut self) -> Result<Moved, StepError> {
        let kept = self
            .core
            .kept_result(&self.order, &self.ramp)
            .expect("kept");
        let mut word: Value = serde_json::from_slice(&kept).expect("JSON");
        word["maker"] = OUT.into();
        word["made_at"] = self.core.clock.timestamp().as_str().into();
        rutent_conformance::signing::sign_value(&mut word, &statements_key(OUT));
        self.confirm_naming(&serde_json::to_vec(&word).unwrap())
    }

    /// This report's Core, restarted on the log in `dir` once the simulated world stands as the writer left it.
    fn reopened_on(mut self, dir: &Path) -> Self {
        let core = self.core;
        self.core = reopened_on(core, self.ramp_provider, dir);
        // The report as the writer's log holds it: the evidence store salts what it keeps, so the replay's own log
        // hashes its records otherwise.
        let meta = read_meta(dir);
        self.version = meta["version"].as_u64().expect("the report's version");
        self.statement =
            serde_json::from_value(meta["statement"].clone()).expect("the report's statement");
        self
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// What is read of Core and of the world.

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The kind of a log entry, as its debug form starts.
fn kind_of(entry: &Entry) -> String {
    match entry {
        Entry::Verified(v) => {
            let text = format!("{:?}", v.what);
            text.split([' ', '{', '(']).next().unwrap_or("").to_owned()
        }
        Entry::Stated(_) => "Stated".to_owned(),
        #[allow(unreachable_patterns)]
        _ => "Other".to_owned(),
    }
}

/// How many moves of value Core handed to a provider: the log's `move_value` effects.
fn value_moves(core: &Core) -> usize {
    entries(core)
        .iter()
        .filter(|v| {
            matches!(
                v.what,
                What::Effect {
                    action: Action::MoveValue { .. },
                    ..
                }
            )
        })
        .count()
}

/// How many `segment_settled` inputs the log holds for `segment`.
fn settled_inputs(core: &Core, segment: &Id) -> usize {
    entries(core)
        .iter()
        .filter(|v| {
            matches!(&v.what, What::Input { input }
                if input.subject.segment.as_ref().map(|s| s.as_str()) == Some(segment.as_str())
                    && matches!(input.observed, rutent_contracts::state_machine::Observed::SegmentSettled { .. }))
        })
        .count()
}

/// How many stated entries the log holds.
fn stated_entries(core: &Core) -> usize {
    core.log()
        .entries()
        .iter()
        .filter(|(_, e)| matches!(e, Entry::Stated(_)))
        .count()
}

/// How many confirmations of a reported outcome the log holds.
fn confirmations(core: &Core) -> usize {
    entries(core)
        .iter()
        .filter(|v| matches!(v.what, What::ConfirmOutcome { .. }))
        .count()
}

/// How many segment records of `transaction` the log holds: a segment ended on the platform.
fn segment_records(core: &Core, transaction: &str) -> usize {
    let wanted = format!("SegmentRecord {{ transaction: {:?}", id(transaction));
    entries(core)
        .iter()
        .filter(|v| format!("{:?}", v.what).contains(&wanted))
        .count()
}

/// The transaction the segment's move ran under, as the provider's kept result names it.
fn moved_under(core: &mut Core, order: &Id, segment: &Id) -> String {
    let kept: Value =
        serde_json::from_slice(&core.kept_result(order, segment).expect("kept")).expect("JSON");
    kept["statement"]["transaction"]
        .as_str()
        .expect("a transaction")
        .to_owned()
}

fn in_flight_on_the_platform(core: &Core, transaction: &str) -> bool {
    core.fleet()
        .platform
        .lifecycle()
        .segment(transaction)
        .is_some()
}

fn ended_on_the_platform(core: &Core, transaction: &str) -> bool {
    core.fleet().platform.lifecycle().has_ended(transaction)
}

/// The operations each provider was asked, and how it answered, by kind and transaction; the movements on each
/// network; what was delivered; the platform's segments in flight and ended. This is what the reader's replay must
/// leave as the writer did.
fn world_print(core: &mut Core, ramp: &str) -> Value {
    let mut providers = BTreeMap::new();
    for provider in [IN, EXCHANGE, ramp, OUT] {
        let asked: Vec<Value> = core
            .world()
            .journal(provider)
            .iter()
            .map(|e| {
                let op = serde_json::to_value(&e.operation.statement).expect("JSON");
                json!([
                    op["kind"],
                    op["transaction"],
                    format!("{:?}", e.behaviour.act),
                    e.behaviour.unrecorded
                ])
            })
            .collect();
        providers.insert(provider.to_owned(), Value::Array(asked));
    }
    let mut networks = BTreeMap::new();
    for network in NETWORKS {
        if let Some(n) = core.world().network(network) {
            networks.insert(network.to_owned(), Value::String(format!("{n:?}")));
        }
    }
    let delivered = core.world().delivered().len();
    let lifecycle = core.fleet().platform.lifecycle();
    let mut in_flight: Vec<String> = lifecycle.segments().map(|s| format!("{s:?}")).collect();
    in_flight.sort();
    let mut ended: Vec<String> = lifecycle.ended().map(str::to_owned).collect();
    ended.sort();
    json!({
        "providers": providers,
        "networks": networks,
        "delivered": delivered,
        "platform": { "in_flight": in_flight, "ended": ended },
    })
}

/// How many operations that move value the providers were asked, all together.
fn value_operations(core: &mut Core, ramp: &str) -> usize {
    let mut count = 0;
    for provider in [IN, EXCHANGE, ramp, OUT] {
        count += core
            .world()
            .journal(provider)
            .iter()
            .filter(|e| {
                let op = serde_json::to_value(&e.operation.statement).expect("JSON");
                matches!(
                    op["kind"].as_str(),
                    Some("withdrawal" | "deposit" | "transfer" | "conversion" | "reversal")
                )
            })
            .count();
    }
    count
}

/// How many status questions `provider` was asked.
fn status_questions(core: &mut Core, provider: &str) -> usize {
    core.world()
        .journal(provider)
        .iter()
        .filter(|e| {
            serde_json::to_value(&e.operation.statement).expect("JSON")["kind"] == "status_query"
        })
        .count()
}

/// The state Core holds of the order and its ramp segment, as read from the outside of Core: what a reopened Core
/// holds is compared across revisions by this.
fn state_print(core: &mut Core, order: &Id, ramp: &Id) -> Value {
    let followed = core.followed(order).expect("Core follows the order");
    let parts: Vec<Value> = followed
        .parts
        .iter()
        .map(|part| {
            json!({
                "part": part.part_id.as_str(),
                "segments": part.segments.iter()
                    .map(|s| json!([s.segment_id.as_str(), format!("{:?}", s.state)]))
                    .collect::<Vec<_>>(),
                "stuck": core.is_stuck(order, &id(part.part_id.as_str())),
            })
        })
        .collect();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for (_, entry) in core.log().entries() {
        *kinds.entry(kind_of(entry)).or_default() += 1;
    }
    let kept = core
        .kept_result(order, ramp)
        .map(|b| hex(&rutent_core_audit::log::merkle::sha256(&b)));
    json!({
        "parts": parts,
        "unknown": core.is_unknown(order, ramp),
        "status_asked": core.status_asked(order, ramp).is_some(),
        "kept_result": kept,
        "parts_snapshot": format!("{:?}", core.parts_snapshot()),
        "value_moves": value_moves(core),
        "settled_inputs_of_the_ramp": settled_inputs(core, ramp),
        "confirmations": confirmations(core),
        "entries_by_kind": kinds,
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// The files: written through Core's own stores, read back from the bytes on disk.

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec_pretty(value).expect("JSON")).expect("written");
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(
        &std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .expect("JSON")
}

/// Writes what Core keeps on `core`'s disk to `dir`, through the log's file store and the evidence store's directory
/// shelf, with the world's fingerprint and the case's names; then restarts this Core on its own disk and writes the
/// state it holds.
fn export(mut r: Reported, dir: &Path, case: &str, continues: Option<&str>) -> Reported {
    assert!(!dir.exists(), "{} is written once", dir.display());
    std::fs::create_dir_all(dir).expect("the case's directory");
    let disk = r.core.disk().clone();
    let mut log = FileStore::open(dir.join("log.jsonl")).expect("the log's file");
    for record in disk.records() {
        log.append(&record).expect("appended");
    }
    drop(log);
    let mut checkpoints =
        FileStore::open(dir.join("checkpoints.jsonl")).expect("the checkpoints' file");
    for record in disk.checkpoint_records() {
        checkpoints.append(&record).expect("appended");
    }
    drop(checkpoints);
    let contents = disk.shelf_contents().expect("the shelf");
    assert!(contents.erased.is_empty(), "the probe's logs erase nothing");
    let mut shelf = DirectoryShelf::open(dir.join("evidence")).expect("the evidence directory");
    for one in &contents.kept {
        shelf.put(one).expect("shelved");
    }
    drop(shelf);
    write_json(
        &dir.join("world.json"),
        &world_print(&mut r.core, r.ramp_provider),
    );
    write_json(
        &dir.join("meta.json"),
        &json!({
            "case": case,
            "written_by": commit(),
            "continues_a_log_written_by": continues.map(|first| read_meta(&case_dir(first))["written_by"].clone()),
            "order": r.order.as_str(),
            "ramp": r.ramp.as_str(),
            "ramp_provider": r.ramp_provider,
            "version": r.version,
            "statement": serde_json::to_value(&r.statement).expect("JSON"),
            "records": disk.records().len(),
        }),
    );
    // The writer's own Core reopened on its own log: the state another revision's Core must hold of the same log.
    let core = r.core;
    r.core = scenario(r.ramp_provider).restart(core, SEED, &mut Reference);
    let state = state_print(&mut r.core, &r.order, &r.ramp);
    write_json(&dir.join("state.json"), &state);
    println!(
        "UPGRADE-WRITE {case} by {}: {} records, {} kept statements",
        commit(),
        disk.records().len(),
        contents.kept.len()
    );
    r
}

fn read_meta(dir: &Path) -> Value {
    read_json(&dir.join("meta.json"))
}

/// `core`, its replayed world asserted to stand as the writer's of `dir` left it, restarted on the writer's files
/// alone, read back from disk through the same stores.
fn reopened_on(mut core: Core, ramp: &str, dir: &Path) -> Core {
    world_as_left(&mut core, ramp, dir);
    let records = FileStore::open(dir.join("log.jsonl"))
        .expect("the log's file")
        .records()
        .expect("read back");
    let checkpoints = FileStore::open(dir.join("checkpoints.jsonl"))
        .expect("the checkpoints' file")
        .records()
        .expect("read back");
    let kept = DirectoryShelf::open(dir.join("evidence"))
        .expect("the evidence directory")
        .load()
        .expect("loaded");
    assert!(kept.erased.is_empty());
    assert_eq!(
        records.len() as u64,
        read_meta(dir)["records"].as_u64().expect("a count"),
        "every record the writer wrote is read back"
    );
    core.disk()
        .hold_only(records.clone(), checkpoints, &kept.kept)
        .expect("held");
    assert_eq!(
        core.disk().records(),
        records,
        "Core's disk holds the writer's log alone"
    );
    let core = scenario(ramp).restart(core, SEED, &mut Reference);
    assert!(
        core.disk().records().starts_with(&records),
        "the reopened log begins with the writer's records, byte for byte"
    );
    core
}

/// That the replayed providers, networks and platform stand as the writer of `dir` left them. The module platform's
/// record outlives a Core, as it does across an upgrade: a segment the writer's Core ended on the platform (a confirmed
/// done on this line) is ended on the replay's platform too, and printed. Nothing else is carried; a segment the
/// writer's platform holds in flight, or ended, that the replay doesn't stays a difference, and fails.
fn world_as_left(core: &mut Core, ramp: &str, dir: &Path) {
    let theirs = read_json(&dir.join("world.json"));
    let ours = world_print(core, ramp);
    let ended: Vec<String> = theirs["platform"]["ended"]
        .as_array()
        .expect("the writer's ended segments")
        .iter()
        .filter_map(Value::as_str)
        .filter(|tx| {
            !ours["platform"]["ended"]
                .as_array()
                .is_some_and(|e| e.iter().any(|o| o == tx))
        })
        .map(str::to_owned)
        .collect();
    for transaction in &ended {
        if core.fleet_mut().platform.end_segment(transaction).is_some() {
            println!(
                "UPGRADE-PLATFORM {}: ended {transaction} on the platform, as the writer's platform record has it",
                dir.display()
            );
        }
    }
    assert_eq!(
        world_print(core, ramp),
        theirs,
        "the replayed providers, networks and platform stand as the writer left them"
    );
}

/// That the reader's replay names the writer's order and segment.
fn same_names(r: &Reported, dir: &Path) {
    let meta = read_meta(dir);
    assert_eq!(
        meta["order"].as_str(),
        Some(r.order.as_str()),
        "the same order"
    );
    assert_eq!(
        meta["ramp"].as_str(),
        Some(r.ramp.as_str()),
        "the same segment"
    );
    assert_eq!(meta["version"].as_u64(), Some(r.version), "the same report");
}

/// The state this Core holds equals the writer's own Core's, reopened on the same log.
fn same_state(r: &mut Reported, dir: &Path) -> Value {
    let ours = state_print(&mut r.core, &r.order, &r.ramp);
    let theirs = read_json(&dir.join("state.json"));
    assert_eq!(
        ours, theirs,
        "the reopened Core holds what the writer's reopened Core holds"
    );
    ours
}

fn is_carried_out(moved: &Result<Moved, StepError>, resolved: Resolved) -> bool {
    matches!(moved, Ok(Moved::CarriedOut { resolved: r, .. }) if *r == resolved)
}

/// Who wrote the log in `dir` and, where it continued another, who wrote that one; and who opened it: this binary.
fn hands(dir: &str) -> String {
    let meta = read_meta(&case_dir(dir));
    let written = meta["written_by"].as_str().expect("its writer").to_owned();
    let continued = match meta["continues_a_log_written_by"].as_str() {
        Some(first) => format!(", continuing a log written by {first}"),
        None => String::new(),
    };
    format!(
        "log written by {written}{continued}, opened by {}",
        commit()
    )
}

/// A case's summary line, the one the workflow's gate looks for.
fn line(case: &str, dir: &str, text: &str) {
    println!("UPGRADE-CASE {case} ({}): {text}", hands(dir));
}

/// A step a case's line doesn't stand for alone.
fn step(case: &str, dir: &str, text: &str) {
    println!("UPGRADE-STEP {case} ({}): {text}", hands(dir));
}

// ---------------------------------------------------------------------------------------------------------------------
// The base's side (318191bb): the writers of (a), (d) and (e), the readers of (c) and (e), and the control.

/// (a), written: a done report on the ramp's own answer, below the floor, waiting for a confirmation.
// verifies: INV-4, REQ-ORD-39
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn write_a() {
    let r = reported_done(QUICK, "req-upgrade-a");
    assert!(
        r.core.is_unknown(&r.order, &r.ramp),
        "reported, not confirmed"
    );
    export(r, &case_dir("a"), "a", None);
}

/// (d), written: a done report on the ramp's own answer, its movement on the public network, never confirmed.
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn write_d1() {
    let mut r = reported_done(PROOF, "req-upgrade-d");
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    assert!(
        r.core.is_unknown(&r.order, &r.ramp),
        "reported, not confirmed"
    );
    export(r, &case_dir("d1"), "d1", None);
}

/// (e), written: the ramp's transfer of unknown outcome, not yet declared stuck.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn write_e0() {
    let r = not_reported("req-upgrade-e");
    assert!(r.core.is_unknown(&r.order, &r.ramp));
    export(r, &case_dir("e0"), "e0", None);
}

/// (c), read: the narrow Core's log with no own-statement confirmation opens on the base with the same state.
// verifies: INV-4, REQ-ORD-39
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_c() {
    let dir = case_dir("c");
    let r = reported_done(QUICK, "req-upgrade-c");
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    let state = same_state(&mut r, &dir);
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    line(
        "(c)",
        "c",
        &format!(
            "the narrow Core's log with no own-statement confirmation opened on the base with the same state ({} entries by kind)",
            state["entries_by_kind"]
        ),
    );
}

/// (e), read: the log the narrow Core opened and used opens on the base again with the same state.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_e1() {
    let dir = case_dir("e1");
    // The narrow Core's use of the log, replayed for the world: the tick that declared the part stuck and reported it.
    let mut r = not_reported("req-upgrade-e").restarted();
    let (version, statement) = declared_and_reported(&mut r.core);
    r.version = version;
    r.statement = Some(statement);
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    line(
        "(e)",
        "e1",
        "the narrow Core opened the base's log and used it (a tick declared the part stuck and reported it); the base opened it again with the same state",
    );
}

/// What Core decided of `segment` on its log: handed its value-moving operation to its provider, asked its provider to
/// reverse it, asked its provider where it stands.
fn decided_of(core: &Core, segment: &Id) -> (usize, usize, usize) {
    let mut decided = (0, 0, 0);
    for v in entries(core) {
        match &v.what {
            What::Effect {
                action: Action::MoveValue { segment: s, .. },
                ..
            } if s == segment => decided.0 += 1,
            What::Effect {
                action: Action::AskReversal { segment: s, .. },
                ..
            } if s == segment => decided.1 += 1,
            What::Effect {
                action: Action::AskStatus { segment: s, .. },
                ..
            } if s == segment => decided.2 += 1,
            _ => {}
        }
    }
    decided
}

/// What a Core opened on (b)'s log does over six ticks of 30 seconds, then with a second confirmation on the provider's
/// own statement: the facts the control records of the base, and the baseline of the narrow Core.
fn observe(r: &mut Reported) -> Vec<(String, Value)> {
    let mut facts = Vec::new();
    let (order, ramp) = (r.order.clone(), r.ramp.clone());
    let provider = r.ramp_provider;
    let held = |r: &mut Reported| {
        let s = state_print(&mut r.core, &order, &ramp);
        json!({ "parts": s["parts"], "unknown": s["unknown"] })
    };
    let before = (
        decided_of(&r.core, &ramp),
        value_moves(&r.core),
        value_operations(&mut r.core, provider),
        status_questions(&mut r.core, provider),
        settled_inputs(&r.core, &ramp),
        r.core.log().entries().len(),
    );
    facts.push(("segment after opening".to_owned(), held(r)));
    let mut scheduled = 0;
    for _ in 0..6 {
        r.core.clock.advance(30);
        let round = r.core.tick();
        scheduled += round
            .statuses
            .iter()
            .filter(|s| s.unknown.segment == ramp)
            .count();
    }
    let after = (
        decided_of(&r.core, &ramp),
        value_moves(&r.core),
        value_operations(&mut r.core, provider),
        status_questions(&mut r.core, provider),
        settled_inputs(&r.core, &ramp),
        r.core.log().entries().len(),
    );
    facts.push(("segment after six ticks".to_owned(), held(r)));
    facts.push((
        "status questions over the ticks".to_owned(),
        json!({
            "of the segment, by the schedule": scheduled,
            "of the segment, on the log": after.0.2 - before.0.2,
            "status queries the providers were asked": after.3 - before.3,
        }),
    ));
    facts.push((
        "movements and hand-overs over the ticks".to_owned(),
        json!({
            "moves of the segment's value on the log": after.0.0 - before.0.0,
            "reversals of the segment asked on the log": after.0.1 - before.0.1,
            "moves of value on the log, every segment": after.1 - before.1,
            "value-moving operations the providers were asked": after.2 - before.2,
        }),
    ));
    facts.push((
        "entries the ticks wrote".to_owned(),
        json!(after.5 - before.5),
    ));
    let second = r.confirm_own();
    facts.push((
        "a second confirmation on the provider's own statement".to_owned(),
        json!(match &second {
            Ok(moved) => format!("accepted: {moved:?}"),
            Err(e) => format!("refused: {e:?}"),
        }),
    ));
    facts.push((
        "segment_settled inputs of the segment".to_owned(),
        json!({ "on opening": before.4, "after the ticks": after.4, "at the end": settled_inputs(&r.core, &ramp) }),
    ));
    facts
}

/// (b)'s order replayed for its world, without its confirmation: what a reader of (b)'s log replays.
fn replay_b() -> Reported {
    let mut r = reported_done(PROOF, "req-upgrade-b");
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    r
}

/// The control: what the base does with the narrow Core's log holding an own-statement confirmation, (b)'s. Whether
/// it opens; the segment's state; status questions, movements and hand-overs over six ticks; a second confirmation.
/// Fixed: it moves none of the segment's value and settles it no second time; a second confirmation is refused; and over
/// the ticks it asks, moves and hands over what the narrow Core itself does on the same log ([`baseline_reads_b`]).
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn control_reads_b() {
    let dir = case_dir("b");
    let mut r = replay_b();
    same_names(&r, &dir);
    // Checked before the opening, so a replay that strays isn't taken for a log that doesn't open.
    world_as_left(&mut r.core, r.ramp_provider, &dir);
    let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.reopened_on(&dir)));
    let mut facts = Vec::new();
    match opened {
        Ok(mut r) => {
            facts.push(("opens".to_owned(), json!("yes")));
            same_state(&mut r, &dir);
            facts.push((
                "state on opening".to_owned(),
                json!("the same as the narrow Core's on the same log"),
            ));
            facts.extend(observe(&mut r));
        }
        Err(why) => {
            let why = why
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| why.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            facts.push(("opens".to_owned(), json!(format!("no: {why}"))));
        }
    }
    for (name, value) in &facts {
        println!("UPGRADE-CONTROL {name}: {value}");
    }
    let found: serde_json::Map<String, Value> = facts.into_iter().collect();
    let baseline = read_json(&root().join("b-baseline.json"));
    println!(
        "UPGRADE-CONTROL the narrow Core's own baseline on the same log ({}): {}",
        baseline["by"].as_str().unwrap_or(""),
        baseline["facts"]
    );
    assert_eq!(found["opens"], json!("yes"), "the base opens (b)'s log");
    let moved = &found["movements and hand-overs over the ticks"];
    assert_eq!(
        moved["moves of the segment's value on the log"],
        json!(0),
        "STOP: the base moved the segment's value on (b)'s log"
    );
    let settled = &found["segment_settled inputs of the segment"];
    assert_eq!(
        (&settled["on opening"], &settled["at the end"]),
        (&json!(1), &json!(1)),
        "STOP: the base settled the segment a second time"
    );
    let second = "a second confirmation on the provider's own statement";
    assert!(
        found[second]
            .as_str()
            .is_some_and(|f| f.starts_with("refused")),
        "{second}: {}",
        found[second]
    );
    for name in [
        "segment after opening",
        "segment after six ticks",
        "status questions over the ticks",
        "movements and hand-overs over the ticks",
        "segment_settled inputs of the segment",
    ] {
        assert_eq!(
            found[name], baseline["facts"][name],
            "{name}: the base does what the narrow Core does on the same log"
        );
    }
    line(
        "control",
        "b",
        &format!(
            "the base opened (b)'s log with the same state; over six ticks it asked, moved and handed over what the narrow Core does ({moved}); settled once; a second confirmation refused"
        ),
    );
}

/// The baseline: what the narrow Core itself does with (b)'s log, over the same ticks and the same second confirmation,
/// kept for [`control_reads_b`].
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn baseline_reads_b() {
    let dir = case_dir("b");
    let r = replay_b();
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    let facts: serde_json::Map<String, Value> = observe(&mut r).into_iter().collect();
    for (name, value) in &facts {
        println!("UPGRADE-BASELINE {name}: {value}");
    }
    write_json(
        &root().join("b-baseline.json"),
        &json!({ "by": commit(), "facts": facts }),
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// The narrow head's side: the readers of (a), (d) and (e), and the writers of (b), (c), (d)'s second log, (e)'s second
// log and (f).

/// (a), read: the base's log opens on the narrow Core with the same state, and the evidence-floor rule holds for the
/// report waiting on it: a confirmation on another maker's statement, graded below the floor, settles nothing.
// verifies: INV-4, REQ-ORD-39
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_a() {
    let dir = case_dir("a");
    let r = reported_done(QUICK, "req-upgrade-a");
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    let confirmed = r.confirm_other();
    assert!(
        format!("{confirmed:?}").contains("Ungraded"),
        "below the floor, the narrow Core settles nothing: {confirmed:?}"
    );
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    assert_eq!(settled_inputs(&r.core, &r.ramp), 0);
    line(
        "(a)",
        "a",
        "the base's log opened on the narrow Core with the same state; a confirmation below the floor settled nothing",
    );
}

/// (d), the case the line exists for: the base's log with a done reported and never confirmed opens on the narrow
/// Core, which confirms it on the provider's own statement at grade 1. The segment settles once; a second
/// confirmation is refused. The log, as the narrow Core left it, is written for m4's head.
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_d1_and_confirm() {
    let dir = case_dir("d1");
    let mut r = reported_done(PROOF, "req-upgrade-d");
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    // As the faults suite's reopen case does (`done_on_its_own_answer_sent_again_after_a_reopen_and_a_tick_…`), and as
    // the line's release notes ask after any start of Core: the schedule ticks once on the opened log before the
    // confirmation.
    let stated = stated_entries(&r.core);
    r.core.clock.advance(10);
    r.core.tick();
    let ticked = stated_entries(&r.core) - stated;
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    let rests = r.report_rests_on_the_kept_result();
    let confirmed = r.confirm_own();
    assert!(
        is_carried_out(&confirmed, Resolved::Done),
        "confirmed on its own statement: {confirmed:?} (the tick stated {ticked} entries; the report rests on the segment's latest kept result: {rests})"
    );
    assert!(
        entries(&r.core).iter().any(|v| matches!(
            v.what,
            What::Evidence {
                grade: rutent_contracts::provider_role::EvidenceGrade::PublicRecord,
                ..
            }
        )),
        "graded at grade 1"
    );
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1, "settled once");
    let second = r.confirm_own();
    assert!(
        second.is_err(),
        "a second confirmation is refused: {second:?}"
    );
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1, "still settled once");
    assert_eq!(confirmations(&r.core), 1);
    export(r, &case_dir("d2"), "d2", Some("d1"));
    step(
        "(d)",
        "d1",
        "the base's never-confirmed done opened on the narrow Core and was confirmed on the provider's own statement at grade 1; settled once; a second confirmation refused",
    );
}

/// (e), used: the base's log of a transfer of unknown outcome opens on the narrow Core with the same state, and the
/// narrow Core uses it: its schedule declares the part stuck and reports the failure. Written for the base.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_e0_and_use() {
    let dir = case_dir("e0");
    let r = not_reported("req-upgrade-e");
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    let before = r.core.log().entries().len();
    let (version, statement) = declared_and_reported(&mut r.core);
    assert!(
        r.core.log().entries().len() > before,
        "the narrow Core wrote to the log"
    );
    r.version = version;
    r.statement = Some(statement);
    export(r, &case_dir("e1"), "e1", Some("e0"));
}

/// (b), written: a done confirmed on the moving provider's own statement at grade 1.
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn write_b() {
    let mut r = reported_done(PROOF, "req-upgrade-b");
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    let confirmed = r.confirm_own();
    assert!(is_carried_out(&confirmed, Resolved::Done), "{confirmed:?}");
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1);
    export(r, &case_dir("b"), "b", None);
}

/// (c), written: a done report below the floor, and a confirmation on another maker's statement the floor refused.
// verifies: INV-4, REQ-ORD-39
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn write_c() {
    let mut r = reported_done(QUICK, "req-upgrade-c");
    let refused = r.confirm_other();
    assert!(format!("{refused:?}").contains("Ungraded"), "{refused:?}");
    assert!(r.core.is_unknown(&r.order, &r.ramp));
    export(r, &case_dir("c"), "c", None);
}

/// (f), written: a failure confirmed on another maker's statement. On this line the segment stays in flight on the
/// platform.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn write_f() {
    let mut r = reported_failed("req-upgrade-f");
    let transaction = moved_under(&mut r.core, &r.order, &r.ramp);
    let confirmed = r.confirm_other();
    assert!(
        is_carried_out(&confirmed, Resolved::Failed),
        "{confirmed:?}"
    );
    assert!(
        in_flight_on_the_platform(&r.core, &transaction),
        "on this line a confirmed failure doesn't end the segment on the platform"
    );
    export(r, &case_dir("f"), "f", None);
}

// ---------------------------------------------------------------------------------------------------------------------
// m4's head's side: the readers of (b), (d)'s second log and (f).

/// (b), read: the narrow Core's log with an own-statement confirmation opens on m4's head with the same state; a
/// second confirmation is refused.
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_b() {
    let dir = case_dir("b");
    let mut r = reported_done(PROOF, "req-upgrade-b");
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    let second = r.confirm_own();
    assert!(
        second.is_err(),
        "a second confirmation is refused: {second:?}"
    );
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1, "settled once");
    line(
        "(b)",
        "b",
        "the narrow Core's log with an own-statement confirmation opened on m4's head with the same state; a second confirmation refused",
    );
}

/// (d), read: the log the narrow Core confirmed on opens on m4's head with the same state: settled once, a second
/// confirmation refused.
// verifies: INV-4, REQ-AUZ-4, REQ-ORD-33
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_d2() {
    let dir = case_dir("d2");
    let mut r = reported_done(PROOF, "req-upgrade-d");
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    // The narrow Core's restart on the base's log and its tick, replayed for the world.
    let mut r = r.restarted();
    r.core.clock.advance(10);
    r.core.tick();
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1, "settled once");
    let second = r.confirm_own();
    assert!(
        second.is_err(),
        "a second confirmation is refused: {second:?}"
    );
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1, "still settled once");
    line(
        "(d)",
        "d2",
        "the base's never-confirmed done, confirmed by the narrow Core on the provider's own statement, opened on m4's head with the same state; settled once; a second confirmation refused",
    );
}

/// What a Core opened on (f)'s log does over six ticks of 30 seconds: the segment on the platform, and what it moved
/// and handed over.
fn ticked_f(r: &mut Reported) -> Value {
    let transaction = moved_under(&mut r.core, &r.order, &r.ramp);
    let opened = (
        in_flight_on_the_platform(&r.core, &transaction),
        ended_on_the_platform(&r.core, &transaction),
    );
    let before = (
        decided_of(&r.core, &r.ramp),
        value_moves(&r.core),
        value_operations(&mut r.core, QUICK),
        segment_records(&r.core, &transaction),
    );
    for _ in 0..6 {
        r.core.clock.advance(30);
        r.core.tick();
    }
    let after = (
        decided_of(&r.core, &r.ramp),
        value_moves(&r.core),
        value_operations(&mut r.core, QUICK),
        segment_records(&r.core, &transaction),
    );
    json!({
        "on opening: in flight, ended": [opened.0, opened.1],
        "after six ticks: in flight, ended": [
            in_flight_on_the_platform(&r.core, &transaction),
            ended_on_the_platform(&r.core, &transaction),
        ],
        "segment records the ticks handed the log": after.3 - before.3,
        "moves of the segment's value on the log": after.0.0 - before.0.0,
        "reversals of the segment asked on the log": after.0.1 - before.0.1,
        "moves of value on the log, every segment": after.1 - before.1,
        "value-moving operations the providers were asked": after.2 - before.2,
        "segment": segment_state_of(&r.core, &r.order, &r.ramp),
    })
}

/// What m4's head does with a segment whose failure the narrow Core confirmed without ending it on the platform.
#[derive(Debug, PartialEq, Eq)]
enum FailedSegment {
    /// m4 ends it on the platform, once.
    EndedOnce,
    /// m4 leaves it as it was, in flight on the platform.
    LeftAsItWas,
}

/// (f), read: the narrow Core's confirmed failure on m4's head. m4 either ends the segment on the platform exactly
/// once or leaves it as it was; either way it moves none of the segment's value, and asks, moves and hands over no more
/// than the narrow Core itself does on the same log over the same ticks ([`baseline_reads_f`]).
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn read_f() {
    let dir = case_dir("f");
    let r = reported_failed("req-upgrade-f");
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    let facts = ticked_f(&mut r);
    let baseline = read_json(&root().join("f-baseline.json"));
    println!("UPGRADE-F m4's head: {facts}");
    println!(
        "UPGRADE-F the narrow Core's own baseline on the same log ({}): {}",
        baseline["by"].as_str().unwrap_or(""),
        baseline["facts"]
    );
    let did = match (
        &facts["after six ticks: in flight, ended"],
        &facts["segment records the ticks handed the log"],
    ) {
        (v, n) if *v == json!([false, true]) && *n == json!(1) => FailedSegment::EndedOnce,
        (v, n) if *v == json!([true, false]) && *n == json!(0) => FailedSegment::LeftAsItWas,
        other => panic!(
            "STOP: m4's head did neither with the confirmed failure (in flight and ended, segment records): {other:?}"
        ),
    };
    assert_eq!(
        facts["moves of the segment's value on the log"],
        json!(0),
        "STOP: m4's head moved the segment's value again"
    );
    for name in [
        "moves of value on the log, every segment",
        "value-moving operations the providers were asked",
        "reversals of the segment asked on the log",
    ] {
        let ours = facts[name]
            .as_u64()
            .unwrap_or_else(|| panic!("m4's head's facts count {name}"));
        let theirs = baseline["facts"][name]
            .as_u64()
            .unwrap_or_else(|| panic!("the narrow Core's baseline counts {name}"));
        assert!(
            ours <= theirs,
            "STOP: {name}: m4's head {ours} against the narrow Core's {theirs}"
        );
    }
    // The segment's owed reversal, asked once at most.
    let reversals = facts["reversals of the segment asked on the log"]
        .as_u64()
        .expect("m4's head's facts count the segment's reversals");
    assert!(
        reversals <= 1,
        "STOP: m4's head asked the segment's reversal {reversals} times"
    );
    line(
        "(f)",
        "f",
        &format!(
            "m4's head, on the narrow Core's confirmed failure: {did:?}; over six ticks none of the segment's value moved, and no more was asked or handed over than the narrow Core does ({facts})"
        ),
    );
}

/// The baseline: what the narrow Core itself does with (f)'s log over the same ticks, kept for [`read_f`].
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/upgrade/run.sh"]
fn baseline_reads_f() {
    let dir = case_dir("f");
    let r = reported_failed("req-upgrade-f");
    same_names(&r, &dir);
    let mut r = r.reopened_on(&dir);
    same_state(&mut r, &dir);
    let facts = ticked_f(&mut r);
    println!("UPGRADE-BASELINE (f): {facts}");
    write_json(
        &root().join("f-baseline.json"),
        &json!({ "by": commit(), "facts": facts }),
    );
}

/// The state of `segment` as Core follows it.
fn segment_state_of(core: &Core, order: &Id, segment: &Id) -> String {
    core.followed(order).expect("Core follows the order").parts[0]
        .segments
        .iter()
        .find(|s| s.segment_id.as_str() == segment.as_str())
        .map(|s| format!("{:?}", s.state))
        .expect("the segment is followed")
}
