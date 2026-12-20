//! The VOS program on real nodes (`T-010-05`): the host-contract suite on one node and on three, the program's
//! states against the library's, and the leader killed mid-submit. These need the VOS node, the agent and the
//! program, built by `../build.sh`, and the paths of `../test.sh`; without the `vos` feature this file is empty.
//!
//! The suite is typed on its probe and compares states with it, so it scores the host's mechanics on the program
//! built with the probe (`PROBE_PROGRAM_ELF`). The program that ships runs `Stm` (`STM_PROGRAM_ELF`), and the other
//! tests run it: its states are `Stm`'s, and no acknowledged record is lost to a kill. The nodes are the faults
//! build, since the suite's stop after the program computed holds every node's commits.
//!
//! The nodes run the JIT on a Linux x86_64 machine that gives it, and the tests fail closed elsewhere. `VOS_DEV=1`
//! runs the interpreter instead, a development run whose result is not the task's.

#![cfg(feature = "vos")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rutent_conformance::host::probe::{self, Probe};
use rutent_conformance::host::{CellOutcome, Report, RunConfig, Verdict, run_with_fault_seam};
use rutent_contracts::state_machine::host::testing::Harness;
use rutent_contracts::state_machine::host::{Delivery, Host, HostError};
use rutent_contracts::state_machine::{Id, Order, RecordedInput, StateMachine};
use rutent_stm::Stm;
use rutent_stm::reference_host::ReferenceHarness;
use rutent_stm_vos::cluster::{Cluster, ClusterConfig, HostCheck, INSTANCE, NodeBuild};
use rutent_stm_vos::host::{self, VosHarness, VosHost};
use rutent_stm_vos::platform::{Backend, Facts, backend_proof};
use rutent_stm_vos_program::Submitted;

fn var(name: &str) -> PathBuf {
    PathBuf::from(
        std::env::var(name).unwrap_or_else(|_| panic!("{name} names a binary: see test.sh")),
    )
}

fn development() -> bool {
    std::env::var("VOS_DEV").is_ok_and(|v| v == "1")
}

/// The configuration of a cluster of `replicas` nodes, after the platform assertion (fail closed).
fn config(replicas: usize, program: &str) -> ClusterConfig {
    let facts = Facts::read();
    let backend = if development() {
        Backend::Interpreter
    } else {
        facts.assert_jit().unwrap_or_else(|e| {
            panic!("the platform assertion failed, so the nodes did not run: {e}")
        });
        Backend::Jit
    };
    ClusterConfig {
        build: NodeBuild {
            vos: var("VOS_BIN"),
            faults: true,
        },
        agent_elf: var("VOS_AGENT_ELF"),
        program_elf: var(program),
        replicas,
        spares: 0,
        // As the re-score ran them: on three nodes floor(vCPUs / 3), at least 1; on one VOS's own default.
        executors: if replicas > 1 {
            (facts.vcpus / 3).max(1)
        } else {
            facts.vcpus.saturating_sub(1).max(1)
        },
        backend,
        settings: String::new(),
        wait: Duration::from_secs(60),
        strace: None,
        host_check: None,
        cold: None,
    }
}

/// A directory for a test's clusters, removed with it.
struct Base(PathBuf);

impl Base {
    fn new(name: &str) -> Base {
        let dir = std::env::temp_dir().join(format!("rsv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Base(dir)
    }
}

impl Drop for Base {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn assert_passes(report: &Report) {
    assert_passes_but(report, &[]);
    assert_eq!(report.verdict(), Verdict::Pass);
}

/// Every cell passes but the `excused` ones, which must be cells of the suite.
fn assert_passes_but(report: &Report, excused: &[&str]) {
    println!("{}", report.to_markdown());
    for id in excused {
        assert!(
            report.cells.iter().any(|(c, _)| c.id == *id),
            "{id} is not a cell of the suite"
        );
    }
    let failed: Vec<String> = report
        .cells
        .iter()
        .filter(|(c, o)| !matches!(o, CellOutcome::Pass) && !excused.contains(&c.id))
        .map(|(c, o)| format!("{}: {o:?}", c.id))
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The nodes this test started ran the backend asked for: the JIT's perf map names the program, or the interpreter's
/// is empty.
fn prove_backend(program: &str) {
    let backend = if development() {
        Backend::Interpreter
    } else {
        Backend::Jit
    };
    backend_proof(backend, &var(program), &[]).unwrap_or_else(|e| panic!("the backend proof: {e}"));
}

/// The two cells that compare the states a host recorded with the probe's, over shuffled inputs. `Stm` rightly
/// differs from the probe there (forward-only segments), so a host running `Stm` is excused them; the states test
/// scores it against `Stm` itself.
const STATES_OF_THE_PROBE: [&str; 2] = [
    "reordered-delivery-is-applied-in-submit-order",
    "replay-reaches-the-same-states",
];

fn suite_on(replicas: usize, name: &str, program: &str, excused: &[&str]) {
    let base = Base::new(name);
    let report = run_with_fault_seam(
        RunConfig {
            run_id: std::env::var("RUN_ID").unwrap_or_else(|_| format!("T-010-05-{name}")),
            candidate: format!("vos-stm-{replicas}"),
            target: "reference-host".into(),
            seed: 20_261_106,
        },
        &mut VosHarness::<Probe>::new(config(replicas, program), base.0.clone(), "v"),
        &mut ReferenceHarness::<Probe>::new(),
    );
    if excused.is_empty() {
        assert_passes(&report);
    } else {
        assert_passes_but(&report, excused);
    }
    prove_backend(program);
}

// verifies: REQ-OPS-3, NFR-6, DEC-26
#[test]
fn the_host_contract_suite_passes_on_one_vos_node() {
    suite_on(1, "one", "PROBE_PROGRAM_ELF", &[]);
}

// verifies: REQ-OPS-3, NFR-6, DEC-26
#[test]
fn the_host_contract_suite_passes_on_three_vos_nodes() {
    suite_on(3, "three", "PROBE_PROGRAM_ELF", &[]);
}

// verifies: REQ-OPS-3, NFR-6, DEC-26
#[test]
fn the_host_contract_suite_passes_on_one_vos_node_running_the_state_machine_library() {
    suite_on(1, "o-stm", "STM_PROGRAM_ELF", &STATES_OF_THE_PROBE);
}

// verifies: REQ-OPS-3, NFR-6, DEC-26
#[test]
fn the_host_contract_suite_passes_on_three_vos_nodes_running_the_state_machine_library() {
    suite_on(3, "t-stm", "STM_PROGRAM_ELF", &STATES_OF_THE_PROBE);
}

/// The states `Stm` computes over `inputs`, one per input, the way a host folds them over one order.
fn fold_stm(inputs: &[RecordedInput]) -> Vec<Option<Order>> {
    let mut state: Option<Order> = None;
    inputs
        .iter()
        .map(|input| {
            state = match &state {
                Some(order) => Some(Stm::transition(order, input)),
                None => Stm::open(input),
            };
            state.clone()
        })
        .collect()
}

// verifies: REQ-OPS-3, REQ-STM-4, DEC-26
#[test]
fn the_program_records_the_states_the_state_machine_library_computes() {
    states_on(1);
}

// verifies: REQ-OPS-3, REQ-STM-4, DEC-26
#[test]
fn three_vos_nodes_record_the_states_the_state_machine_library_computes() {
    states_on(3);
}

fn states_on(replicas: usize) {
    let base = Base::new(&format!("states-{replicas}"));
    let mut harness =
        VosHarness::<Stm>::new(config(replicas, "STM_PROGRAM_ELF"), base.0.clone(), "s");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    // An order to completion, one whose final deposit fails, and the first order's inputs out of their order, where
    // `Stm` refuses what the probe takes.
    let mut shuffled = probe::order_inputs("ord-c", 300);
    probe::shuffle(&mut shuffled, 20_261_106);
    for (order, inputs) in [
        ("ord-a", probe::order_inputs("ord-a", 0)),
        (
            "ord-b",
            probe::order_inputs_with_a_failed_final_deposit("ord-b", 100),
        ),
        ("ord-c", shuffled),
    ] {
        for input in &inputs {
            let delivered = Host::<Stm>::submit(&mut host, input.clone());
            assert!(
                matches!(delivered, Ok(Delivery::Recorded(_))),
                "{order}: {delivered:?}"
            );
        }
        let journal = Host::<Stm>::journal(&host, &Id::new(order).unwrap()).unwrap();
        let recorded: Vec<Option<Order>> = journal.iter().map(|r| r.state_after.clone()).collect();
        assert_eq!(
            recorded,
            fold_stm(&inputs),
            "{order}: the program's states are not Stm's"
        );
        let last = Host::<Stm>::state(&host, &Id::new(order).unwrap()).unwrap();
        assert_eq!(
            last,
            recorded.last().cloned().flatten(),
            "{order}: the state it serves"
        );
    }
    prove_backend("STM_PROGRAM_ELF");
}

/// What was acknowledged: record id to its order and sequence number.
type Acknowledged = BTreeMap<String, (Id, u64)>;

fn acknowledge(acknowledged: &mut Acknowledged, delivered: &Result<Delivery, HostError>) {
    if let Ok(Delivery::Recorded(r) | Delivery::AlreadyRecorded(r)) = delivered {
        acknowledged.insert(
            r.input.record_id.as_str().into(),
            (r.order_id.clone(), r.seq),
        );
    }
}

/// One submit through `client`, as the host's submit does it.
fn submit_via(
    client: &mut vos_node::client::Client,
    host: &VosHost,
    input: &RecordedInput,
) -> Result<Delivery, HostError> {
    let arguments = host::submit_arguments(input)?;
    let answer: Submitted =
        host::answer(client.call(host.agent, INSTANCE, host.methods.submit, &arguments))?;
    host::delivery(input.clone(), answer)
}

// verifies: NFR-6, INV-7
#[test]
fn killing_the_leader_mid_submit_loses_no_acknowledged_record() {
    let base = Base::new("leader");
    let mut harness = VosHarness::<Stm>::new(config(3, "STM_PROGRAM_ELF"), base.0.clone(), "k");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    let mut acknowledged = Acknowledged::new();

    // Some records first, so there is something durable before any kill.
    for input in probe::order_inputs("ord-warm", 0) {
        let delivered = Host::<Stm>::submit(&mut host, input);
        acknowledge(&mut acknowledged, &delivered);
    }
    assert!(!acknowledged.is_empty(), "the warm-up recorded nothing");

    let mut killed_mid_submit = 0;
    for round in 0u32..3 {
        let leader = host.cluster.leader().expect("a leader");
        let inputs: Vec<RecordedInput> =
            probe::order_inputs(&format!("ord-r{round}"), 1_000 * (round + 1));
        // The load: submits in order from a thread, recording what was acknowledged, until one fails.
        let sent = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let acked = Arc::new(Mutex::new(Acknowledged::new()));
        // The input being submitted: set before the call and cleared after it, so the kill can be seen to land in
        // one.
        let in_flight: Arc<Mutex<Option<RecordedInput>>> = Arc::new(Mutex::new(None));
        let mut client = host.cluster.client_with([21 + round as u8; 32], leader);
        let load = {
            let (sent, stop, acked, in_flight) =
                (sent.clone(), stop.clone(), acked.clone(), in_flight.clone());
            let inputs = inputs.clone();
            let (agent, submit) = (host.agent, host.methods.submit);
            std::thread::spawn(move || {
                let mut left = Vec::new();
                for input in inputs {
                    if !left.is_empty() || stop.load(Ordering::SeqCst) {
                        left.push(input);
                        continue;
                    }
                    *in_flight.lock().unwrap() = Some(input.clone());
                    sent.fetch_add(1, Ordering::SeqCst);
                    let delivered = host::submit_arguments(&input).and_then(|arguments| {
                        let answer: Submitted =
                            host::answer(client.call(agent, INSTANCE, submit, &arguments))?;
                        host::delivery(input.clone(), answer)
                    });
                    *in_flight.lock().unwrap() = None;
                    match delivered {
                        Ok(delivered) => acknowledge(&mut acked.lock().unwrap(), &Ok(delivered)),
                        // Unknown outcome: it goes again after the kill, and the host's dedup makes that safe.
                        Err(_) => left.push(input),
                    }
                }
                left
            })
        };
        // The kill lands once the load is part-way through its order, and in a submit that has not been answered.
        let until = Instant::now() + Duration::from_secs(30);
        while !(sent.load(Ordering::SeqCst) >= 2 + u64::from(round)
            && in_flight.lock().unwrap().is_some())
            && Instant::now() < until
        {
            std::thread::sleep(Duration::from_micros(100));
        }
        let mid_submit = in_flight.lock().unwrap().is_some();
        host.cluster.kill(leader);
        killed_mid_submit += u32::from(mid_submit);
        stop.store(true, Ordering::SeqCst);
        let left = load.join().expect("the load");
        acknowledged.extend(acked.lock().unwrap().clone());

        // The two nodes left elect a leader; what the load did not get acknowledged goes again, in order.
        let survivor = (1..=3).find(|n| *n != leader).unwrap();
        host.cluster
            .leader()
            .expect("a new leader among the survivors");
        let mut resubmitting = host.cluster.client_with([61; 32], survivor);
        for input in left {
            let delivered = submit_via(&mut resubmitting, &host, &input);
            assert!(delivered.is_ok(), "{input:?} after the kill: {delivered:?}");
            acknowledge(&mut acknowledged, &delivered);
        }
        host.cluster
            .start(leader)
            .expect("the killed node starts again");

        // Every acknowledged record is in the journal a surviving node serves, once.
        host.client = host.cluster.client_with([71; 32], survivor);
        for (record_id, (order, seq)) in &acknowledged {
            let journal = Host::<Stm>::journal(&host, order).unwrap();
            let held: Vec<_> = journal
                .iter()
                .filter(|r| r.input.record_id.as_str() == record_id)
                .collect();
            assert_eq!(
                held.len(),
                1,
                "round {round}: {record_id} is held {} times",
                held.len()
            );
            assert_eq!(held[0].seq, *seq, "round {round}: {record_id} moved");
        }
    }
    // The kill is meant to land in a submit that was not answered; the interpreter is slow enough that it does, and
    // the JIT may answer one now and then before the kill, so one round is what is required.
    println!("killed mid-submit in {killed_mid_submit} of 3 rounds");
    assert!(
        killed_mid_submit >= 1,
        "no kill landed in a submit that was in flight"
    );
    prove_backend("STM_PROGRAM_ELF");
}

// verifies: REQ-OPS-3
#[test]
fn a_vos_node_on_the_jit_names_the_program_in_its_perf_map() {
    // What `../host-check.sh` runs on a host: one node, one record, and the backend's proof (`T-010-08`, `G-37`).
    let base = Base::new("perf");
    let mut harness = VosHarness::<Stm>::new(config(1, "STM_PROGRAM_ELF"), base.0.clone(), "p");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    for input in probe::order_inputs("ord-perf", 0).into_iter().take(1) {
        let delivered = Host::<Stm>::submit(&mut host, input);
        assert!(
            matches!(delivered, Ok(Delivery::Recorded(_))),
            "{delivered:?}"
        );
    }
    Host::<Stm>::journal(&host, &Id::new("ord-perf").unwrap()).unwrap();
    prove_backend("STM_PROGRAM_ELF");
}

// The recovery drill for total loss (`T-010-08`, `R-08`): the scheduled halted export, imported onto nodes that have
// none of the lost cluster's data.
// verifies: NFR-6, INV-7
#[test]
fn halted_export_imported_onto_fresh_nodes_keeps_every_record_acknowledged_before_it() {
    let base = Base::new("drill");
    let mut harness = VosHarness::<Stm>::new(config(3, "STM_PROGRAM_ELF"), base.0.clone(), "d");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();

    // Records acknowledged before the export: an order to completion and one whose final deposit fails.
    let mut acknowledged = Acknowledged::new();
    let orders = [
        ("ord-a", probe::order_inputs("ord-a", 0)),
        (
            "ord-b",
            probe::order_inputs_with_a_failed_final_deposit("ord-b", 100),
        ),
    ];
    for (_, inputs) in &orders {
        for input in inputs {
            let delivered = Host::<Stm>::submit(&mut host, input.clone());
            assert!(
                matches!(delivered, Ok(Delivery::Recorded(_))),
                "{delivered:?}"
            );
            acknowledge(&mut acknowledged, &delivered);
        }
    }
    assert!(!acknowledged.is_empty());
    let before: Vec<_> = orders
        .iter()
        .map(|(order, _)| Host::<Stm>::journal(&host, &Id::new(*order).unwrap()).unwrap())
        .collect();

    // The scheduled export: halt, read the stream out whole.
    Host::<Stm>::halt(&mut host).unwrap();
    let entries: Vec<_> = Host::<Stm>::export(&host)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();

    // Total loss: every node of the cluster is gone, and its data with it.
    let lost = <VosHarness<Stm> as Harness<Stm>>::kill(&mut harness, host).unwrap();
    std::fs::remove_dir_all(&lost.dir).unwrap();
    assert!(!lost.dir.exists());

    // Fresh nodes, empty, take the import.
    let fresh = harness.fresh_store().unwrap();
    assert_ne!(fresh.dir, lost.dir);
    let imported: VosHost =
        <VosHost as Host<Stm>>::import(fresh, Box::new(entries.into_iter().map(Ok))).unwrap();
    for (record_id, (order, seq)) in &acknowledged {
        let journal = Host::<Stm>::journal(&imported, order).unwrap();
        let held: Vec<_> = journal
            .iter()
            .filter(|r| r.input.record_id.as_str() == record_id)
            .collect();
        assert_eq!(held.len(), 1, "{record_id} is held {} times", held.len());
        assert_eq!(held[0].seq, *seq, "{record_id} moved");
    }
    for ((order, _), journal) in orders.iter().zip(&before) {
        let after = Host::<Stm>::journal(&imported, &Id::new(*order).unwrap()).unwrap();
        assert_eq!(&after, journal, "{order}: the journal is not what it was");
    }
    prove_backend("STM_PROGRAM_ELF");
}

/// Node `n`'s own replica's record count, asked of that node alone and answered from what it has applied.
fn own_records(host: &VosHost, n: usize) -> Option<u64> {
    let client = vos_node::client::Client::new(
        &host.cluster.target(n),
        ed25519_dalek::SigningKey::from_bytes(&[3; 32]),
    );
    let not_after = vos_node::wall_clock() + 60_000;
    host::answer::<rutent_stm_vos_program::Status>(client.query_with(
        host.agent,
        INSTANCE,
        host.methods.status,
        &[],
        not_after,
        vos_wire::ingress::Consistency::Applied { at: 0 },
    ))
    .ok()
    .map(|status| status.records)
}

/// Submits each of `inputs`, each recorded.
fn record_all(host: &mut VosHost, inputs: Vec<RecordedInput>, acknowledged: &mut Acknowledged) {
    for input in inputs {
        let delivered = Host::<Stm>::submit(host, input);
        assert!(
            matches!(delivered, Ok(Delivery::Recorded(_))),
            "{delivered:?}"
        );
        acknowledge(acknowledged, &delivered);
    }
}

// The host server's restart (`T-030-02`, the milestone reviewer's ruling of 2026-12-03): a cluster stopped whole is
// reattached to its own directory, never wiped, and runs on; an import still needs an empty directory, and a harness
// of other members is refused.
// verifies: NFR-6, INV-7
#[test]
fn three_vos_nodes_reattached_to_their_directory_keep_every_record_and_a_restarted_replica_catches_up()
 {
    let base = Base::new("reattach");
    let mut harness = VosHarness::<Stm>::new(config(3, "STM_PROGRAM_ELF"), base.0.clone(), "a");
    assert!(!harness.attachable(), "nothing to reattach yet");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    let mut acknowledged = Acknowledged::new();
    record_all(
        &mut host,
        probe::order_inputs("ord-before", 0),
        &mut acknowledged,
    );

    // The whole cluster stops, as its server does when the core host stops.
    let stopped = <VosHarness<Stm> as Harness<Stm>>::kill(&mut harness, host).unwrap();

    // A new server's harness on the same directory: an import is refused there, and other members are refused.
    let mut again = VosHarness::<Stm>::new(config(3, "STM_PROGRAM_ELF"), base.0.clone(), "a");
    assert!(again.attachable());
    assert!(again.fresh().is_err(), "an import needs an empty directory");
    let mut other = VosHarness::<Stm>::new(config(1, "STM_PROGRAM_ELF"), base.0.clone(), "a");
    let refused = other.attach().err().map(|e| e.to_string());
    assert!(
        refused
            .as_deref()
            .is_some_and(|e| e.contains("other members")),
        "a cluster of three attached as one: {refused:?}"
    );
    let store = again.attach().unwrap();
    assert_eq!(store.dir, stopped.dir, "the same directory, reattached");
    let mut host: VosHost = <VosHost as Host<Stm>>::open(store).unwrap();

    // One replica stops while the cluster takes more, then starts again on its own data directory.
    let leader = host.cluster.leader().expect("a leader");
    let restarted = (1..=3).find(|n| *n != leader).unwrap();
    host.cluster.kill(restarted);
    host.client = host.cluster.client();
    record_all(
        &mut host,
        probe::order_inputs("ord-after", 1_000),
        &mut acknowledged,
    );
    host.cluster
        .start(restarted)
        .expect("the stopped replica starts again");

    // Both writes are read back, each record once and in its place.
    for (record_id, (order, seq)) in &acknowledged {
        let journal = Host::<Stm>::journal(&host, order).unwrap();
        let held: Vec<_> = journal
            .iter()
            .filter(|r| r.input.record_id.as_str() == record_id)
            .collect();
        assert_eq!(held.len(), 1, "{record_id} is held {} times", held.len());
        assert_eq!(held[0].seq, *seq, "{record_id} moved");
    }
    // The restarted replica catches up: its own count of records reaches every record acknowledged.
    let total = acknowledged.len() as u64;
    let until = Instant::now() + Duration::from_secs(60);
    let mut seen = own_records(&host, restarted);
    while seen != Some(total) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
        seen = own_records(&host, restarted);
    }
    assert_eq!(seen, Some(total), "node {restarted} caught up");
    prove_backend("STM_PROGRAM_ELF");
}

/// Waits until node `n`'s own replica holds `total` records.
fn caught_up(host: &VosHost, n: usize, total: u64) {
    let until = Instant::now() + Duration::from_secs(60);
    let mut seen = own_records(host, n);
    while seen != Some(total) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
        seen = own_records(host, n);
    }
    assert_eq!(seen, Some(total), "node {n} caught up");
}

/// Every acknowledged record is read back once, in its place.
fn every_record_once(host: &VosHost, acknowledged: &Acknowledged) {
    for (record_id, (order, seq)) in acknowledged {
        let journal = Host::<Stm>::journal(host, order).unwrap();
        let held: Vec<_> = journal
            .iter()
            .filter(|r| r.input.record_id.as_str() == record_id)
            .collect();
        assert_eq!(held.len(), 1, "{record_id} is held {} times", held.len());
        assert_eq!(held[0].seq, *seq, "{record_id} moved");
    }
}

// A replica lost with its data is replaced by the spare (`T-030-06`'s (4), `R-02`): the replacement is recorded, so
// a cluster stopped whole and reattached starts the new replicas, never the lost one.
// verifies: REQ-OPS-3, NFR-6, INV-7
#[test]
fn replica_lost_is_replaced_by_the_spare_and_the_cluster_reattached_runs_on_the_new_replicas() {
    let base = Base::new("replace");
    let with_spare = || ClusterConfig {
        spares: 1,
        ..config(3, "STM_PROGRAM_ELF")
    };
    let mut harness = VosHarness::<Stm>::new(with_spare(), base.0.clone(), "a");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    assert!(!host.cluster.is_running(4), "the spare waits, not started");
    let mut acknowledged = Acknowledged::new();
    record_all(
        &mut host,
        probe::order_inputs("ord-before", 0),
        &mut acknowledged,
    );

    // A replica other than the leader loses its host, data and all; the spare comes in at the leader.
    let leader = host.cluster.leader().expect("a leader");
    let lost = (1..=3).find(|n| *n != leader).unwrap();
    host.cluster.lose(lost).unwrap();
    let mut replicas = host.cluster.replace(lost, 4).expect("the spare comes in");
    replicas.sort_unstable();
    let mut expected: Vec<u8> = (1..=3u8)
        .filter(|n| usize::from(*n) != lost)
        .chain([4])
        .collect();
    expected.sort_unstable();
    assert_eq!(replicas, expected, "the replicas once the spare came in");
    host.client = host.cluster.client();
    record_all(
        &mut host,
        probe::order_inputs("ord-after", 1_000),
        &mut acknowledged,
    );
    every_record_once(&host, &acknowledged);
    caught_up(&host, 4, acknowledged.len() as u64);

    // Stopped whole and reattached: the recorded replicas start, and the lost node doesn't.
    drop(<VosHarness<Stm> as Harness<Stm>>::kill(&mut harness, host).unwrap());
    let mut again = VosHarness::<Stm>::new(with_spare(), base.0.clone(), "a");
    let store = again.attach().unwrap();
    let host: VosHost = <VosHost as Host<Stm>>::open(store).unwrap();
    for n in &expected {
        assert!(host.cluster.is_running(usize::from(*n)), "replica {n} runs");
    }
    assert!(
        !host.cluster.is_running(lost),
        "the lost node {lost} stays out"
    );
    every_record_once(&host, &acknowledged);
    prove_backend("STM_PROGRAM_ELF");
}

// `T-010-08`'s host check runs on each node's host before the node starts (`T-030-06`'s (1), `EXP-1`'s `G-37`). A
// fresh cluster is refused when any host fails, since that node's key can't be made; a reattached one starts the
// replicas whose hosts pass if they are a majority, and says which didn't; fewer than a majority is refused.
// verifies: REQ-OPS-3, NFR-6
#[test]
fn node_whose_host_fails_its_check_is_not_started_and_a_reattach_runs_on_the_majority() {
    let base = Base::new("host-check");
    // The fixture's hosts fail where the test marks them, `fail-N` beside the script.
    let script = base.0.join("host-check.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ -e '{}/fail-'\"$RUTENT_STM_NODE\" ]; then\n  echo \"node $RUTENT_STM_NODE: the host fails: the test marked it\" >&2\n  exit 1\nfi\n",
            base.0.display()
        ),
    )
    .unwrap();
    let mark = |n: usize| std::fs::write(base.0.join(format!("fail-{n}")), "").unwrap();
    let unmark = |n: usize| std::fs::remove_file(base.0.join(format!("fail-{n}"))).unwrap();
    let checked = || ClusterConfig {
        host_check: Some(HostCheck {
            program: PathBuf::from("/bin/sh"),
            args: vec![script.display().to_string()],
        }),
        ..config(3, "STM_PROGRAM_ELF")
    };

    // A fresh cluster with a failing host is refused, and names the node.
    mark(2);
    let mut refused = VosHarness::<Stm>::new(checked(), base.0.clone(), "f");
    let store = refused.fresh_store().unwrap();
    let error = <VosHarness<Stm> as Harness<Stm>>::start(&mut refused, store)
        .err()
        .map(|e| format!("{e:?}"));
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("node 2's host failed its check")),
        "a fresh cluster started with a failing host: {error:?}"
    );
    unmark(2);

    // A cluster whose hosts all pass, stopped whole.
    let mut harness = VosHarness::<Stm>::new(checked(), base.0.clone(), "a");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    let mut acknowledged = Acknowledged::new();
    record_all(
        &mut host,
        probe::order_inputs("ord-before", 0),
        &mut acknowledged,
    );
    drop(<VosHarness<Stm> as Harness<Stm>>::kill(&mut harness, host).unwrap());

    // Node 2's host now fails: the cluster starts on 1 and 3, node 2's process is never started, and it says why.
    mark(2);
    let log_before = std::fs::metadata(base.0.join("a1/node-2.log"))
        .map(|m| m.len())
        .ok();
    let mut again = VosHarness::<Stm>::new(checked(), base.0.clone(), "a");
    let store = again.attach().unwrap();
    let mut host: VosHost = <VosHost as Host<Stm>>::open(store).unwrap();
    assert!(
        !host.cluster.is_running(2),
        "node 2 started on a failing host"
    );
    assert!(host.cluster.pids().iter().all(|(n, _)| *n != 2));
    assert_eq!(
        std::fs::metadata(base.0.join("a1/node-2.log"))
            .map(|m| m.len())
            .ok(),
        log_before,
        "node 2's process ran"
    );
    let refusals: Vec<_> = host.cluster.host_refused.iter().map(|(n, _)| *n).collect();
    assert_eq!(refusals, vec![2]);
    assert!(
        host.cluster.host_refused[0]
            .1
            .contains("the test marked it"),
        "{:?}",
        host.cluster.host_refused
    );
    record_all(
        &mut host,
        probe::order_inputs("ord-degraded", 1_000),
        &mut acknowledged,
    );
    every_record_once(&host, &acknowledged);
    drop(<VosHarness<Stm> as Harness<Stm>>::kill(&mut again, host).unwrap());

    // Two of three failing is not a majority: refused, nothing left running.
    mark(3);
    let mut minority = VosHarness::<Stm>::new(checked(), base.0.clone(), "a");
    let store = minority.attach().unwrap();
    let error = <VosHost as Host<Stm>>::open(store)
        .err()
        .map(|e| format!("{e:?}"));
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("not a majority")),
        "a minority started: {error:?}"
    );

    // Both hosts pass again: all three start, and node 2 catches up.
    unmark(2);
    unmark(3);
    let mut healed = VosHarness::<Stm>::new(checked(), base.0.clone(), "a");
    let store = healed.attach().unwrap();
    let host: VosHost = <VosHost as Host<Stm>>::open(store).unwrap();
    assert!((1..=3).all(|n| host.cluster.is_running(n)));
    every_record_once(&host, &acknowledged);
    caught_up(&host, 2, acknowledged.len() as u64);

    // A replica whose data is gone is not started, and doesn't count toward the majority (the row reviewer's L2 on
    // #394): node 1 lost and node 2's host failing leave node 3 alone, refused.
    drop(<VosHarness<Stm> as Harness<Stm>>::kill(&mut healed, host).unwrap());
    std::fs::remove_dir_all(base.0.join("a1/node-1")).unwrap();
    mark(2);
    let mut alone = VosHarness::<Stm>::new(checked(), base.0.clone(), "a");
    let store = alone.attach().unwrap();
    let error = <VosHost as Host<Stm>>::open(store)
        .err()
        .map(|e| format!("{e:?}"));
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("1 of 3 replicas started")),
        "one node started as a majority: {error:?}"
    );
    prove_backend("STM_PROGRAM_ELF");
}

// A replacement cut off between its ask and the record of its outcome (the row reviewer's L1 on #394): the pending
// record, written before the ask, makes a reattach start the nodes of both sets, the node coming in among them, so no
// set VOS may have committed is left without its nodes; asking the same replacement again completes it, records the
// new set, and removes the pending record.
// verifies: REQ-OPS-3, NFR-6, INV-7
#[test]
fn replacement_cut_off_before_its_outcome_is_recorded_starts_both_sets_and_completes_when_asked_again()
 {
    let base = Base::new("pending");
    let with_spare = || ClusterConfig {
        spares: 1,
        ..config(3, "STM_PROGRAM_ELF")
    };
    let mut harness = VosHarness::<Stm>::new(with_spare(), base.0.clone(), "a");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();
    let mut acknowledged = Acknowledged::new();
    record_all(
        &mut host,
        probe::order_inputs("ord-before", 0),
        &mut acknowledged,
    );
    let leader = host.cluster.leader().expect("a leader");
    let lost = (1..=3).find(|n| *n != leader).unwrap();
    host.cluster.lose(lost).unwrap();
    // The ask's pending record is written, and the host stops before VOS answers.
    std::fs::write(
        base.0.join("a1").join(rutent_stm_vos::cluster::PENDING),
        format!("{lost} 4\n"),
    )
    .unwrap();
    drop(<VosHarness<Stm> as Harness<Stm>>::kill(&mut harness, host).unwrap());

    let mut again = VosHarness::<Stm>::new(with_spare(), base.0.clone(), "a");
    let store = again.attach().unwrap();
    let mut host: VosHost = <VosHost as Host<Stm>>::open(store).unwrap();
    assert_eq!(host.cluster.pending().unwrap(), Some((lost, 4)));
    assert!(
        host.cluster.replicas().unwrap().contains(&4),
        "the node coming in"
    );
    assert!(host.cluster.is_running(4), "started with the others");
    assert!(!host.cluster.is_running(lost), "its data is gone");

    let mut replicas = host
        .cluster
        .replace(lost, 4)
        .expect("asked again, it completes");
    replicas.sort_unstable();
    let mut expected: Vec<u8> = (1..=3u8)
        .filter(|n| usize::from(*n) != lost)
        .chain([4])
        .collect();
    expected.sort_unstable();
    assert_eq!(replicas, expected);
    assert_eq!(
        host.cluster.pending().unwrap(),
        None,
        "the pending record removed"
    );
    let mut recorded = host.cluster.replicas().unwrap();
    recorded.sort_unstable();
    assert_eq!(
        recorded,
        expected.iter().map(|n| usize::from(*n)).collect::<Vec<_>>()
    );
    host.client = host.cluster.client();
    record_all(
        &mut host,
        probe::order_inputs("ord-after", 1_000),
        &mut acknowledged,
    );
    every_record_once(&host, &acknowledged);
    prove_backend("STM_PROGRAM_ELF");
}

/// The peer address node `n` is given, from the cluster's space file.
fn peer_of(dir: &std::path::Path, n: usize) -> std::net::SocketAddr {
    std::fs::read_to_string(dir.join("space"))
        .unwrap()
        .lines()
        .find(|l| l.split_whitespace().next() == Some(&n.to_string()))
        .and_then(|l| l.split_whitespace().nth(2))
        .and_then(|a| a.parse().ok())
        .expect("the node's peer address in the space file")
}

// Issue #707: a node's port taken by something else when it starts (another test, a port the OS just handed out)
// made the node exit, and the test fail on the environment. The start retries on that refusal alone, bounded.
// verifies: REQ-OPS-3
#[test]
fn a_node_whose_port_is_held_for_a_moment_starts_once_it_is_free() {
    let base = Base::new("port-held");
    let mut cluster = Cluster::open(&base.0.join("c"), config(3, "STM_PROGRAM_ELF")).unwrap();
    cluster.kill_all();
    let held = std::net::UdpSocket::bind(peer_of(&cluster.dir, 2)).expect("hold node 2's port");
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        drop(held);
    });
    let started = cluster.start(2);
    release.join().unwrap();
    assert!(
        started.is_ok(),
        "node 2 starts once its port is free: {started:?}"
    );
}

// verifies: REQ-OPS-3
#[test]
fn a_node_whose_port_stays_held_fails_to_start_after_a_bounded_retry() {
    let base = Base::new("port-kept");
    let mut cluster = Cluster::open(&base.0.join("c"), config(3, "STM_PROGRAM_ELF")).unwrap();
    cluster.kill_all();
    let _held = std::net::UdpSocket::bind(peer_of(&cluster.dir, 2)).expect("hold node 2's port");
    let begun = Instant::now();
    let error = cluster.start(2).expect_err("a held port is not started on");
    assert!(error.contains("Address already in use"), "{error}");
    assert!(begun.elapsed() < Duration::from_secs(120), "bounded");
}
