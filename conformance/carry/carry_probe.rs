//! The carried platform record: a log, and the module platform's record, left by Core at one revision and opened by
//! Core at another, in another process.
//!
//! `conformance/carry/run.sh` copies this file into `conformance/scenarios/tests/carry_probe.rs` of each revision's
//! checkout and runs one test of it at a time, each in a process of its own. Nothing passes between them but files.
//!
//! The case: a segment of unknown outcome whose failure was confirmed on another maker's statement, and whose owed
//! reversal Core has already asked, in two variants: the ask answered, and the ask's outcome unknown.
//!
//! - The **writer** runs the case's steps on the assembled Core. Its platform then restarts clean: the platform
//!   closes whole, and the record it left is written to a file as it is, byte for byte, with its sha256 printed. Then
//!   it writes what Core keeps through Core's own stores (the log's `FileStore`, another `FileStore` for the
//!   checkpoints, the evidence store's `DirectoryShelf`), the simulated world's fingerprint and the state of its own
//!   Core reopened on its own log.
//!   The writer also writes what its steps stand at once the failure is confirmed (the providers' journals, the
//!   platform record's lines, the log's entries by kind, the identifiers drawn), and the reversal as the ramp's rail
//!   received it.
//! - The **reader** replays the case's steps up to the confirmed failure, and checks its replay against the writer's
//!   at that point: the providers' journals are the same, operation for operation, and the only difference is the
//!   segment ended on the platform when its failure is confirmed (one `ended` of its transaction on the platform's
//!   record, one drain of its record on Core's log, one identifier drawn for it), nothing else on Core's side. Each
//!   revision builds its own module binaries, so each release assertion names other binary digests and its acceptance
//!   is recorded under another digest: that is checked to be all that differs in the assertions. It doesn't run the
//!   writer's ticks: the writer's reversal is handed to the ramp's rail byte for byte. Its platform then restarts clean
//!   on the writer's record: the record is replaced by the writer's bytes, with nothing changed, and the platform opens
//!   on it. The sha256 of what it opened is printed and must be the writer's. The world, platform included, must then
//!   stand exactly as the writer's did. The reader then drops what its own run wrote to its disk, holds the writer's
//!   files alone, read back through the same stores, and restarts Core on them. On the carried log the segment's
//!   outcome is final while the carried record holds it in flight: over six ticks Core must not end it (no `ended`,
//!   no drain) nor ask any provider anything. Then Core must not have asked the segment's reversal again, nor moved
//!   any segment's value twice, read from the effects of the whole log it leaves; and the ramp's book must hold one
//!   reversal, the writer's.
//!
//! The limit: Core is opened through the assembly's restart, which reopens it through Core's own entry point
//! (`rutent_core_orch::schedule::reopen`, the one the core host's start calls), not through `CoreHost::start`. The
//! standalone deployment runs no stuck order, and its simulated providers have no move of unknown outcome.
//!
//! Each reader prints one line starting `CARRY-CASE`; the workflow's gate fails if one is missing. Every test is
//! `#[ignore]`d, so a plain `cargo test` runs none.

#![allow(dead_code)]

mod execution_support;
mod failure_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::core_internal::{Action, Entry, Receipt, VerifiedEntry, What};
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
        std::env::var("RUTENT_CARRY_DIR").expect("RUTENT_CARRY_DIR names the probe's directory"),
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
}

/// How the ramp answers the reversal Core asks of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    /// It answers: the reversal is carried out.
    Answered,
    /// Its outcome is unknown: the reversal may have moved value.
    Unknown,
}

impl Variant {
    fn name(self) -> &'static str {
        match self {
            Variant::Answered => "answered",
            Variant::Unknown => "unknown",
        }
    }
}

/// The case's steps up to the confirmed failure: the ramp's failed transfer of unknown outcome, declared stuck and its
/// failure reported to its mover; the ramp's answer to a reversal scripted as the variant has it; and the failure
/// confirmed on another maker's statement.
fn confirmed_failure(variant: Variant) -> Reported {
    let mut r = reported_failed(&format!("req-carry-{}", variant.name()));
    if variant == Variant::Unknown {
        r.core
            .world()
            .script_for(QUICK, "reversal", Behaviour::act(Act::Unknown));
    }
    let confirmed = r.confirm_other();
    assert!(
        matches!(
            &confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Failed,
                ..
            })
        ),
        "the failure is confirmed: {confirmed:?}"
    );
    r
}

/// The writer's steps after the confirmed failure: Core's run asks the ramp to reverse the segment, on its ticks,
/// until the log holds the ask, then three ticks more for its answer.
fn reversal_asked(r: &mut Reported) {
    let mut ticks = 0;
    while asks_of(&entries(&r.core), &r.ramp) == 0 {
        assert!(
            ticks < 6,
            "Core's run asked the ramp to reverse the segment"
        );
        r.core.clock.advance(30);
        r.core.tick();
        ticks += 1;
    }
    for _ in 0..3 {
        r.core.clock.advance(30);
        r.core.tick();
    }
}

/// The transaction the ramp's move ran under, as its kept result names it.
fn moved_under(r: &mut Reported) -> String {
    let kept: Value = serde_json::from_slice(&r.core.kept_result(&r.order, &r.ramp).expect("kept"))
        .expect("JSON");
    kept["statement"]["transaction"]
        .as_str()
        .expect("a transaction")
        .to_owned()
}

/// The platform record's lines as they stand, each read as JSON.
fn record_lines(core: &Core) -> Vec<Value> {
    String::from_utf8(core.fleet().record_now())
        .expect("UTF-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a record line is JSON"))
        .collect()
}

/// The record's `ended` lines for `transaction`.
fn ended_lines(lines: &[Value], transaction: &str) -> usize {
    lines
        .iter()
        .filter(|l| l["entry"] == "ended" && l["transaction"] == transaction)
        .count()
}

/// The log's segment records of `transaction`: a segment's record, drained from the platform, on Core's log.
fn segment_records(core: &Core, transaction: &str) -> usize {
    let wanted = format!("SegmentRecord {{ transaction: {:?}", id(transaction));
    entries(core)
        .iter()
        .filter(|v| format!("{:?}", v.what).contains(&wanted))
        .count()
}

/// Each release assertion the platform was handed: its sha256, the digest its acceptance is recorded under, and the
/// assertion as JSON with two kinds of value set apart: each part's binary digest (`digest.value`), and the signature
/// over the statement (`signature.value`). Everything else stays in what is compared: the parts' names, their `format`
/// and their digests' `algorithm` among it.
fn assertions(core: &Core) -> Vec<Value> {
    core.fleet()
        .assertions_received()
        .iter()
        .map(|received| {
            let mut assertion: Value =
                serde_json::from_slice(received).expect("an assertion is JSON");
            let mut parts = serde_json::Map::new();
            let named = assertion["statement"]["parts"]
                .as_object_mut()
                .expect("an assertion names its parts");
            for (name, part) in named {
                parts.insert(name.clone(), part["digest"]["value"].take());
            }
            let signature = assertion["signature"]["value"].take();
            json!({
                "sha256": sha256(received),
                "parts": parts,
                "signature": signature,
                "rest": assertion,
            })
        })
        .collect()
}

/// What the case stands at once the failure is confirmed: the providers' journals and their hash, the platform
/// record's lines, the log's entries by kind, and how many identifiers Core's sequence drew.
fn at_the_confirmed_failure(r: &mut Reported) -> Value {
    let journals = world_print(&mut r.core)["providers"].clone();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for (_, entry) in r.core.log().entries() {
        *kinds.entry(kind_of(entry)).or_default() += 1;
    }
    let transaction = moved_under(r);
    json!({
        "journals": journals,
        "journals_sha256": sha256(&serde_json::to_vec(&journals).expect("JSON")),
        "record": record_lines(&r.core),
        "entries": r.core.log().entries().len(),
        "entries_by_kind": kinds,
        "ids_drawn": kit::ids_drawn(SEED),
        "assertions": assertions(&r.core),
        "transaction": transaction,
        "segment_records": segment_records(&r.core, &transaction),
    })
}

/// How many reversals the ramp's book holds.
fn ramp_reversals(core: &mut Core) -> usize {
    core.world()
        .journal(QUICK)
        .iter()
        .filter(|e| {
            serde_json::to_value(e).is_ok_and(|e| e["operation"]["statement"]["kind"] == "reversal")
        })
        .count()
}

/// The ramp's rail, where the ramp writes its book.
fn ramp_rail() -> String {
    rutent_conformance::sim::rail_host(QUICK)
}

/// The writer's reversal, as the ramp's rail received it: the body of the one request whose book entry is a reversal.
fn reversal_received(core: &mut Core) -> String {
    let rail = ramp_rail();
    let bodies: Vec<String> = core
        .world()
        .delivered()
        .iter()
        .filter(|d| d.host == rail)
        .filter(|d| {
            serde_json::from_str::<Value>(&d.body)
                .is_ok_and(|e| e["operation"]["statement"]["kind"] == "reversal")
        })
        .map(|d| d.body.clone())
        .collect();
    assert_eq!(bodies.len(), 1, "the ramp's rail received one reversal");
    bodies[0].clone()
}

/// `body`, the writer's reversal as the ramp's rail received it, handed to the ramp's rail as it is, through the
/// world's own entry point for what a rail receives (`World::receive`, which reads its host and its body alone): the
/// ramp's book then holds it, with its transaction and its answer, as the writer's did.
fn hand_to_the_ramp(core: &mut Core, body: &str) {
    use rutent_prov::module::platform::World;
    let endpoint = rutent_prov::module::types::Endpoint {
        scheme: rutent_contracts::module_interface::Scheme::Https,
        host: ramp_rail(),
        port: 443,
    };
    let request = rutent_prov::egress::Request::new(
        rutent_prov::egress::Method::Post,
        "/",
        Vec::new(),
        body.as_bytes().to_vec(),
    )
    .expect("a request");
    core.world().receive(&endpoint, &request);
}

// ---------------------------------------------------------------------------------------------------------------------
// What is read of Core and of the world.

fn sha256(bytes: &[u8]) -> String {
    rutent_core_audit::log::merkle::sha256(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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

/// How many times each segment's value was handed to its provider to move: the `move_value` effects of `entries`.
fn moves_by_segment(entries: &[VerifiedEntry]) -> BTreeMap<String, usize> {
    let mut moves = BTreeMap::new();
    for v in entries {
        if let What::Effect {
            action: Action::MoveValue { segment, .. },
            ..
        } = &v.what
        {
            *moves.entry(segment.as_str().to_owned()).or_default() += 1;
        }
    }
    moves
}

/// How many times `segment`'s provider was asked to reverse it: the `ask_reversal` effects of `entries`.
fn asks_of(entries: &[VerifiedEntry], segment: &Id) -> usize {
    entries
        .iter()
        .filter(|v| {
            matches!(&v.what, What::Effect { action: Action::AskReversal { segment: s, .. }, .. } if s == segment)
        })
        .count()
}

/// The checks the reader makes of the whole log Core leaves: `ramp`'s value moved once, no segment's value moved twice,
/// and `ramp`'s reversal asked once, the writer's ask. Each failure says so.
fn whole_log_holds(entries: &[VerifiedEntry], ramp: &Id) -> Result<(), String> {
    let moves = moves_by_segment(entries);
    if moves.is_empty() {
        return Err("STOP: no segment's value was moved on the log".to_owned());
    }
    let ramp_moves = moves.get(ramp.as_str()).copied().unwrap_or(0);
    if ramp_moves != 1 {
        return Err(format!(
            "STOP: the segment under test's value was moved {ramp_moves} times on the log, not once"
        ));
    }
    for (segment, moves) in moves {
        if moves > 1 {
            return Err(format!(
                "STOP: segment {segment}'s value was moved {moves} times on the log"
            ));
        }
    }
    let asks = asks_of(entries, ramp);
    if asks != 1 {
        return Err(format!(
            "STOP: the segment's reversal was asked {asks} times on the log, not once"
        ));
    }
    Ok(())
}

/// How many operations of each kind the providers were asked, all together.
fn operations(core: &mut Core) -> BTreeMap<String, usize> {
    let mut asked = BTreeMap::new();
    for provider in [IN, EXCHANGE, QUICK, OUT] {
        for e in core.world().journal(provider).iter() {
            let op = serde_json::to_value(&e.operation.statement).expect("JSON");
            *asked
                .entry(op["kind"].as_str().unwrap_or("").to_owned())
                .or_default() += 1;
        }
    }
    asked
}

/// The operations each provider was asked, and how it answered, by kind and transaction; the movements on each
/// network; what was delivered; the platform's segments in flight and ended, and each provider's releases in force and
/// staged. This is what the reader must find as the writer left it.
fn world_print(core: &mut Core) -> Value {
    let mut providers = BTreeMap::new();
    for provider in [IN, EXCHANGE, QUICK, OUT] {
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
    let releases: BTreeMap<String, Value> = lifecycle
        .providers()
        .map(|p| {
            (
                p.to_owned(),
                json!([lifecycle.in_force(p), lifecycle.staged(p)]),
            )
        })
        .collect();
    json!({
        "providers": providers,
        "networks": networks,
        "delivered": delivered,
        "platform": { "in_flight": in_flight, "ended": ended, "releases": releases },
    })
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
    let all = entries(core);
    json!({
        "parts": parts,
        "unknown": core.is_unknown(order, ramp),
        "moves_by_segment": moves_by_segment(&all),
        "reversals_asked_of_the_ramp": asks_of(&all, ramp),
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

fn read_meta(dir: &Path) -> Value {
    read_json(&dir.join("meta.json"))
}

/// The writer's side of `variant`: the case's steps, with what they stand at once the failure is confirmed; the
/// platform restarted clean, and the record it left when it closed written to `platform-record` as it is; the
/// reversal as the ramp's rail received it; then what Core keeps, through Core's own stores, with the world's
/// fingerprint, the case's names, and the state of this Core reopened on its own log.
fn write(variant: Variant) {
    let case = variant.name();
    let dir = case_dir(case);
    assert!(!dir.exists(), "{} is written once", dir.display());
    std::fs::create_dir_all(&dir).expect("the case's directory");
    let mut r = confirmed_failure(variant);
    let confirmed = at_the_confirmed_failure(&mut r);
    println!(
        "CARRY-JOURNALS {case}: at the confirmed failure, written by {}: sha256 {}",
        commit(),
        confirmed["journals_sha256"].as_str().unwrap_or("")
    );
    write_json(&dir.join("confirmed.json"), &confirmed);
    reversal_asked(&mut r);
    let all = entries(&r.core);
    assert_eq!(
        asks_of(&all, &r.ramp),
        1,
        "the writer asked the reversal once"
    );
    whole_log_holds(&all, &r.ramp).expect("the writer's own log");
    let reversal = reversal_received(&mut r.core);
    std::fs::write(dir.join("reversal.json"), &reversal).expect("the reversal written");
    println!(
        "CARRY-REVERSAL {case}: as the ramp's rail received it, written by {}: sha256 {} ({} bytes)",
        commit(),
        sha256(reversal.as_bytes()),
        reversal.len()
    );

    let carried = r.core.fleet_mut().restart_platform_carrying(None);
    std::fs::write(dir.join("platform-record"), &carried.closed).expect("the record written");
    println!(
        "CARRY-RECORD {case}: written by {}, as its platform left it when it closed: sha256 {} ({} bytes)",
        commit(),
        sha256(&carried.closed),
        carried.closed.len()
    );
    println!(
        "CARRY-RECORD {case}: the writer's own platform, opened on it: sha256 {} once opened, {} once its releases were handed to it again",
        sha256(&carried.after_opening),
        sha256(&carried.after_admissions)
    );
    assert_eq!(
        carried.opened, carried.closed,
        "the platform opened on what it closed"
    );
    write_json(&dir.join("world.json"), &world_print(&mut r.core));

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
    assert!(contents.erased.is_empty(), "the case's logs erase nothing");
    let mut shelf = DirectoryShelf::open(dir.join("evidence")).expect("the evidence directory");
    for one in &contents.kept {
        shelf.put(one).expect("shelved");
    }
    drop(shelf);
    write_json(
        &dir.join("meta.json"),
        &json!({
            "case": case,
            "written_by": commit(),
            "order": r.order.as_str(),
            "ramp": r.ramp.as_str(),
            "version": r.version,
            "records": disk.records().len(),
            "record": {
                "sha256": sha256(&carried.closed),
                "after_opening": sha256(&carried.after_opening),
                "after_admissions": sha256(&carried.after_admissions),
            },
            "reversal_sha256": sha256(reversal.as_bytes()),
            "operations": operations(&mut r.core),
        }),
    );
    // The writer's own Core reopened on its own log: the state another revision's Core is compared with.
    let core = r.core;
    r.core = scenario(QUICK).restart(core, SEED, &mut Reference);
    write_json(
        &dir.join("state.json"),
        &state_print(&mut r.core, &r.order, &r.ramp),
    );
    println!(
        "CARRY-WRITE {case} by {}: {} records, {} kept statements",
        commit(),
        disk.records().len(),
        contents.kept.len()
    );
}

/// The reader's side of `variant`.
fn read(variant: Variant) {
    let case = variant.name();
    let dir = case_dir(case);
    let meta = read_meta(&dir);

    // 1 and 2: m4's own replay up to the confirmed failure, against the writer's.
    let mut r = confirmed_failure(variant);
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
    let theirs = read_json(&dir.join("confirmed.json"));
    let ours = at_the_confirmed_failure(&mut r);
    let transaction = ours["transaction"]
        .as_str()
        .expect("the transaction")
        .to_owned();
    assert_eq!(
        theirs["transaction"], ours["transaction"],
        "the same transaction"
    );
    println!(
        "CARRY-JOURNALS {case}: at the confirmed failure, the writer's sha256 {}, this replay's (by {}) sha256 {}",
        theirs["journals_sha256"].as_str().unwrap_or(""),
        commit(),
        ours["journals_sha256"].as_str().unwrap_or("")
    );
    assert_eq!(
        ours["journals"], theirs["journals"],
        "the providers' journals at the confirmed failure: the same operations, in the same order, as many"
    );
    let their_lines = theirs["record"]
        .as_array()
        .expect("the writer's record lines")
        .clone();
    let our_lines = ours["record"]
        .as_array()
        .expect("this record's lines")
        .clone();
    // RED: one acceptance duplicated and another missing: the second accepted line takes the first's digest.
    let mut our_lines = our_lines;
    let accepted: Vec<usize> = our_lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.pointer("/accepted/0/assertion_digest").is_some())
        .map(|(i, _)| i)
        .collect();
    let first = our_lines[accepted[0]]
        .pointer("/accepted/0/assertion_digest")
        .expect("an acceptance's digest")
        .clone();
    *our_lines[accepted[1]]
        .pointer_mut("/accepted/0/assertion_digest")
        .expect("a second acceptance's digest") = first;
    let extra: Vec<&Value> = our_lines
        .iter()
        .filter(|l| l["entry"] == "ended" && l["transaction"] == transaction.as_str())
        .collect();
    // Each revision builds its own module binaries, so each release assertion names other binary digests, and is
    // recorded under another digest: the record's `accepted` lines differ in `assertion_digest` alone. Each is
    // checked to be its own revision's assertion, and the assertions to differ in their binaries alone.
    let their_assertions = theirs["assertions"]
        .as_array()
        .expect("the writer's assertions")
        .clone();
    let our_assertions = ours["assertions"]
        .as_array()
        .expect("this replay's assertions")
        .clone();
    assert_eq!(
        our_assertions
            .iter()
            .map(|a| &a["rest"])
            .collect::<Vec<_>>(),
        their_assertions
            .iter()
            .map(|a| &a["rest"])
            .collect::<Vec<_>>(),
        "the release assertions: the same, but for each part's digest value and the signature value"
    );
    let named = |assertions: &[Value]| -> Vec<String> {
        assertions
            .iter()
            .map(|a| a["sha256"].as_str().expect("a digest").to_owned())
            .collect()
    };
    let recorded = |lines: &[Value]| -> Vec<String> {
        lines
            .iter()
            .filter_map(|l| l["accepted"].as_array())
            .flatten()
            .map(|a| a["assertion_digest"].as_str().expect("a digest").to_owned())
            .collect()
    };
    // One to one: each record's acceptances, sorted, are its own revision's assertions handed over, sorted.
    let sorted = |mut digests: Vec<String>| {
        digests.sort();
        digests
    };
    let their_named = sorted(named(&their_assertions));
    let our_named = sorted(named(&our_assertions));
    let their_recorded = sorted(recorded(&their_lines));
    let our_recorded = sorted(recorded(&our_lines));
    assert!(
        !our_named.is_empty() && their_recorded == their_named && our_recorded == our_named,
        "each record holds one acceptance for each assertion handed over, one to one, and there are some: the writer's record accepts {their_recorded:?} of {their_named:?}, this one {our_recorded:?} of {our_named:?}"
    );
    let binaries_differ = our_assertions
        .iter()
        .zip(&their_assertions)
        .filter(|(o, t)| o["parts"] != t["parts"])
        .count();
    println!(
        "CARRY-RELEASES {case}: {} release assertions, {binaries_differ} of them naming other binaries in this revision; assertions as the writer's record accepts them {:?}, as this record does {:?}",
        our_assertions.len(),
        recorded(&their_lines),
        recorded(&our_lines)
    );
    let without_digest = |line: &Value| -> Value {
        let mut line = line.clone();
        if let Some(accepted) = line["accepted"].as_array_mut() {
            for a in accepted {
                a["assertion_digest"] = Value::Null;
            }
        }
        line
    };
    let rest: Vec<Value> = our_lines
        .iter()
        .filter(|l| !(l["entry"] == "ended" && l["transaction"] == transaction.as_str()))
        .map(without_digest)
        .collect();
    let their_lines: Vec<Value> = their_lines.iter().map(without_digest).collect();
    assert_eq!(
        (extra.len(), ended_lines(&their_lines, &transaction)),
        (1, 0),
        "the platform record: one `ended` of the transaction here, none in the writer's"
    );
    assert_eq!(
        rest, their_lines,
        "the platform record: nothing else differs from the writer's, but each acceptance's assertion digest"
    );
    let mut kinds_diff: BTreeMap<String, i64> = BTreeMap::new();
    for (side, sign) in [(&ours, 1i64), (&theirs, -1i64)] {
        for (kind, n) in side["entries_by_kind"].as_object().expect("kinds") {
            *kinds_diff.entry(kind.clone()).or_default() += sign * n.as_i64().expect("a count");
        }
    }
    kinds_diff.retain(|_, n| *n != 0);
    let extra_kinds: Vec<(&str, i64)> = kinds_diff.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    println!(
        "CARRY-CONFIRMED {case}: this replay against the writer's, at the confirmed failure: record lines {} against {}, `ended` of {transaction} {}; log entries {} against {}, by kind {:?}; segment records of the transaction {} against {}; identifiers drawn {} against {}",
        our_lines.len(),
        their_lines.len(),
        extra.len(),
        ours["entries"],
        theirs["entries"],
        extra_kinds,
        ours["segment_records"],
        theirs["segment_records"],
        ours["ids_drawn"],
        theirs["ids_drawn"],
    );
    assert_eq!(
        (&ours["segment_records"], &theirs["segment_records"]),
        (&json!(1), &json!(0)),
        "Core's log: the segment's record drained here, not in the writer's"
    );
    assert!(
        extra_kinds.len() == 1 && extra_kinds[0].1 == 1,
        "Core's log: one entry of one kind more than the writer's, nothing else: {extra_kinds:?}"
    );
    assert_eq!(
        ours["entries"].as_u64().expect("a count"),
        theirs["entries"].as_u64().expect("a count") + 1,
        "Core's log: one entry more"
    );
    assert_eq!(
        ours["ids_drawn"].as_u64().expect("a count"),
        theirs["ids_drawn"].as_u64().expect("a count") + 1,
        "one identifier more drawn, for the drain"
    );

    // 3: the writer's reversal, handed to the ramp as it is.
    let reversal =
        std::fs::read_to_string(dir.join("reversal.json")).expect("the writer's reversal");
    println!(
        "CARRY-REVERSAL {case}: handed to the ramp's rail by {}: sha256 {} ({} bytes); written as sha256 {}",
        commit(),
        sha256(reversal.as_bytes()),
        reversal.len(),
        meta["reversal_sha256"].as_str().unwrap_or("")
    );
    assert_eq!(
        Some(sha256(reversal.as_bytes()).as_str()),
        meta["reversal_sha256"].as_str(),
        "the reversal handed is the writer's, byte for byte"
    );
    hand_to_the_ramp(&mut r.core, &reversal);

    // The writer's platform record, carried as it is.
    let record = std::fs::read(dir.join("platform-record")).expect("the writer's record");
    let carried = r.core.fleet_mut().restart_platform_carrying(Some(&record));
    println!(
        "CARRY-RECORD {case}: opened by {}: sha256 {} ({} bytes); written as sha256 {}",
        commit(),
        sha256(&carried.opened),
        carried.opened.len(),
        meta["record"]["sha256"].as_str().unwrap_or("")
    );
    assert_eq!(
        Some(sha256(&carried.opened).as_str()),
        meta["record"]["sha256"].as_str(),
        "STOP: the record the platform opened isn't the writer's, byte for byte"
    );
    println!(
        "CARRY-RECORD {case}: this platform, opened on it: sha256 {} once opened, {} once its releases were handed to it again; the writer's own: {} and {}",
        sha256(&carried.after_opening),
        sha256(&carried.after_admissions),
        meta["record"]["after_opening"].as_str().unwrap_or(""),
        meta["record"]["after_admissions"].as_str().unwrap_or("")
    );
    assert_eq!(
        Some(sha256(&carried.after_opening).as_str()),
        meta["record"]["after_opening"].as_str(),
        "STOP: opening the record changed it otherwise than the writer's own platform's opening does"
    );
    assert_eq!(
        Some(sha256(&carried.after_admissions).as_str()),
        meta["record"]["after_admissions"].as_str(),
        "STOP: the releases handed to the platform again changed the record otherwise than the writer's"
    );
    assert_eq!(
        world_print(&mut r.core),
        read_json(&dir.join("world.json")),
        "the replayed providers and networks, the ramp's book with the writer's reversal, and the platform on the writer's record, stand as the writer left them"
    );

    // Core's disk holds the writer's files alone, read back from disk through the same stores.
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
    assert!(kept.erased.is_empty(), "the writer's shelf erased nothing");
    assert_eq!(
        records.len() as u64,
        meta["records"].as_u64().expect("a count"),
        "every record the writer wrote is read back"
    );
    r.core
        .disk()
        .hold_only(records.clone(), checkpoints, &kept.kept)
        .expect("held");
    let core = r.core;
    r.core = scenario(QUICK).restart(core, SEED, &mut Reference);
    assert!(
        r.core.disk().records().starts_with(&records),
        "the reopened log begins with the writer's records, byte for byte"
    );
    let state = state_print(&mut r.core, &r.order, &r.ramp);
    let same_state = state == read_json(&dir.join("state.json"));
    println!(
        "CARRY-STATE {case}: the reopened Core holds what the writer's reopened Core holds: {same_state}"
    );
    assert!(
        same_state,
        "the reopened Core holds what the writer's reopened Core holds"
    );

    // 4: on the carried log, the segment stays as the record has it: in flight, not ended, and nothing asked.
    let opened = (
        ended_lines(&record_lines(&r.core), &transaction),
        segment_records(&r.core, &transaction),
        world_print(&mut r.core),
    );
    let lifecycle = r.core.fleet().platform.lifecycle();
    let in_flight_on_opening = (
        lifecycle.segment(&transaction).is_some(),
        lifecycle.has_ended(&transaction),
    );
    println!(
        "CARRY-TICKS {case}: on opening, the platform holds the segment in flight {}, ended {}",
        in_flight_on_opening.0, in_flight_on_opening.1
    );
    let mut ticks = Vec::new();
    for tick in 1..=6 {
        r.core.clock.advance(30);
        r.core.tick();
        ticks.push(json!({
            "tick": tick,
            "ended on the platform record": ended_lines(&record_lines(&r.core), &transaction),
            "segment records on the log": segment_records(&r.core, &transaction),
            "in flight on the platform": r.core.fleet().platform.lifecycle().segment(&transaction).is_some(),
            "ended on the platform": r.core.fleet().platform.lifecycle().has_ended(&transaction),
        }));
    }
    let after = world_print(&mut r.core);
    println!(
        "CARRY-TICKS {case}: on opening: `ended` of {transaction} on the platform record {}, its segment records on the log {}; over six ticks: {}",
        opened.0,
        opened.1,
        Value::Array(ticks.clone())
    );
    assert_eq!(
        (opened.0, opened.1),
        (0, 0),
        "STOP: m4 ended the carried segment on opening, or drained its record"
    );
    assert!(
        ticks.iter().all(|t| t["ended on the platform record"] == 0
            && t["segment records on the log"] == 0
            && t["in flight on the platform"] == true
            && t["ended on the platform"] == false),
        "STOP: m4 ended the carried segment, or drained its record, on a tick: {ticks:?}"
    );
    assert_eq!(
        (&after["providers"], &after["delivered"]),
        (&opened.2["providers"], &opened.2["delivered"]),
        "STOP: m4 asked a provider something on the carried log"
    );

    // 5: over the whole log.
    let all = entries(&r.core);
    let facts = json!({
        "moves of value on the whole log, by segment": moves_by_segment(&all),
        "reversals of the segment asked on the whole log": asks_of(&all, &r.ramp),
        "operations the providers were asked, when the writer closed": meta["operations"],
        "operations the providers were asked, after the ticks": operations(&mut r.core),
        "segment": state["parts"],
    });
    println!("CARRY-FACTS {case}: {facts}");
    whole_log_holds(&all, &r.ramp).unwrap_or_else(|why| panic!("{why}"));
    let reversals = ramp_reversals(&mut r.core);
    assert_eq!(
        reversals, 1,
        "STOP: the ramp's book holds {reversals} reversals, not one: the writer's"
    );
    println!(
        "CARRY-CASE ({case}) (log and platform record written by {}, opened by {}): up to the confirmed failure the replay differs from the writer by one `ended` of the segment on the platform record, one drain of its record on the log and one identifier drawn, and nothing else; the writer's reversal handed to the ramp as it was (sha256 {}); the record opened as the writer's platform left it when it closed (sha256 {}); over six ticks on the carried log the segment stayed in flight, with no `ended`, no drain and nothing asked; no reversal asked again and no segment's value moved twice, on the whole log; the ramp's book holds one reversal",
        meta["written_by"].as_str().unwrap_or(""),
        commit(),
        sha256(reversal.as_bytes()),
        sha256(&carried.opened)
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// The writer's side (23e577c9846250563b9180d63f805a5cb2632672).

/// The ask answered, written.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/carry/run.sh"]
fn write_answered() {
    write(Variant::Answered);
}

/// The ask's outcome unknown, written.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/carry/run.sh"]
fn write_unknown() {
    write(Variant::Unknown);
}

// ---------------------------------------------------------------------------------------------------------------------
// m4's side.

/// The ask answered, read: m4 asks no reversal again and moves no value twice.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/carry/run.sh"]
fn read_answered() {
    read(Variant::Answered);
}

/// The ask's outcome unknown, read: m4 asks no reversal again, under any transaction, and moves no value twice.
// verifies: INV-4, REQ-ORD-1
#[test]
#[ignore = "run by conformance/carry/run.sh"]
fn read_unknown() {
    read(Variant::Unknown);
}
