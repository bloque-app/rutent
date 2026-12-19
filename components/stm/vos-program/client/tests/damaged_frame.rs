//! `G-54` on VOS (`T-010-06`): damage the frame that holds the last acknowledged append, on one node and on the
//! leader of three, and record what VOS does with it: refuses it, recovers it, or cuts it silently.
//!
//! `EXP-1` could not say: its damage landed in fjall's newest journal file, most likely on the unsynced batch
//! written after the acknowledged append, which the log replays over. So this test measures the append: it reads the
//! length of the node's journal when the node is quiet before the last submit and again when it is quiet after it,
//! so the bytes that submit wrote are a range, and it finds the last input's record id by content inside that range.
//! It does not parse fjall's frames, so each kind of damage is placed by the range and by where the id sits in it,
//! and says where it fell.
//!
//! Why the first cut missed: the public `EXP-1` record (`experiments/2026-11-06-runtime-host/runs/EXP-1-vos-20261107-1.md`,
//! row `G-54`; `experiments/2026-11-06-runtime-host/outcome.md:95-100`) read fjall's journal recovery. A batch has a
//! start tag and a trailer; a bad tag, a short read or an unterminated last batch is discarded by `TolerateCorruptTail`
//! without an error; and which batch holds an acknowledged append "depends on the unsynced commit-index and apply
//! batches that follow it". So the range one submit writes holds several batches, and the first copy of the id can sit
//! in an earlier one than the append. A cut just after that copy, as the test first made it, could leave the batch the
//! record needs. That the old cut missed for exactly this reason is a hypothesis: the bytes of that run were not read.
//!
//! On three nodes every node is killed and only the leader's data is damaged. The leader is then started alone,
//! and its own replica is asked (an applied-consistency query, which a lone node of three answers from what it
//! holds), before the other two start: what the node did with its own store is kept apart from what the cluster
//! did after, since a follower catching a damaged node up is replication (`EXP-1`'s `R-04a`), not damage.
//!
//! The damage is one of three, all in the bytes the last submit wrote: one byte flipped at the first place the id sits
//! (the batch of the append, its length intact, with whatever the submit wrote after it behind), the range's last
//! byte, or the journal cut one byte into the range (a torn tail: the minimal tear, which keeps fewer bytes than a
//! batch header holds, so it exercises the short-read branch only, not a tear inside a batch's keys or values or a
//! missing trailer; a stray write between the quiet read and the submit only moves `begin` earlier, so the cut then
//! removes more, which is safe). The outcome is printed as a line beginning
//! `G-54` and appended to the file `G54_OUT` names, if set: `refused` (the node did not start, or started and
//! never answered with its log naming damage), `recovered` (its own replica holds every acknowledged record), `cut
//! and repaired by replication` (three nodes: its own replica lost the record, said nothing, and the cluster gave it
//! back), `cut and logged` (a loss that the node's log names), `cut silently` (a loss nothing names) and `not
//! reproduced` (the journal was cut and its own replica still holds every acknowledged record, so the cut did not
//! take the record and the run says nothing about a torn tail). The test passes on `refused`, `recovered`, `cut and
//! logged` and `undetermined, whole once the others joined` (a lone node of three that could not answer until the
//! others started, then held every record), and fails on the others, `not reproduced` among them: it records the
//! result and need not pass.
//!
//! The last submit is of one of two kinds, and each kind is its own test. One ends the order (the order's seventh
//! input settles its last segment), and `T-010-07` seals the journal on an order's last input, so a cut after it may
//! not reach the record. One does not (the order's sixth input binds its last segment), so the record is the journal's
//! live tail. It needs the VOS toolchain, built by `../build.sh`, and the paths of
//! `../test.sh`; without the `vos` feature this file is empty.
//!
//! The nodes run the JIT on a Linux x86_64 machine that gives it, and the test fails closed elsewhere. `VOS_DEV=1`
//! runs the interpreter instead, a development run whose result is not the task's.

#![cfg(feature = "vos")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use rutent_conformance::host::probe;
use rutent_contracts::state_machine::RecordedInput;
use rutent_contracts::state_machine::host::testing::Harness;
use rutent_contracts::state_machine::host::{Delivery, Host};
use rutent_stm::Stm;
use rutent_stm_vos::cluster::{ClusterConfig, INSTANCE, NodeBuild};
use rutent_stm_vos::host::{self, VosHarness, VosHost};
use rutent_stm_vos::platform::{Backend, Facts};
use rutent_stm_vos_program::Status;
use vos_wire::ingress::Consistency;

fn var(name: &str) -> PathBuf {
    PathBuf::from(
        std::env::var(name).unwrap_or_else(|_| panic!("{name} names a binary: see test.sh")),
    )
}

fn development() -> bool {
    std::env::var("VOS_DEV").is_ok_and(|v| v == "1")
}

/// The configuration of a cluster of `replicas` nodes, after the platform assertion (fail closed).
fn config(replicas: usize) -> ClusterConfig {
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
        program_elf: var("STM_PROGRAM_ELF"),
        replicas,
        spares: 0,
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

/// A directory for the test's cluster, removed with it.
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

/// What the test saw, in one line.
struct Finding {
    /// `refused`, `recovered`, `cut and repaired by replication` or `cut silently`.
    outcome: &'static str,
    detail: String,
}

impl Finding {
    fn acceptable(&self) -> bool {
        matches!(
            self.outcome,
            "refused"
                | "recovered"
                | "cut and logged"
                | "undetermined, whole once the others joined"
        )
    }
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Where `needle` sits in `haystack`: each offset.
fn occurrences(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle)
        .map(|(at, _)| at)
        .collect()
}

/// One place the acknowledged record's id sits.
struct Place {
    file: PathBuf,
    offset: usize,
    /// How many bytes of the file lie after the id.
    after: usize,
}

/// Every place the id's bytes sit in any file under the node's data directory: a byte search of each file, with no
/// filter on the file's name or on a range. A copy in a rotated journal or a flushed table is in it.
fn every_copy(data: &Path, needle: &[u8]) -> Vec<Place> {
    files_under(data)
        .into_iter()
        .filter_map(|f| std::fs::read(&f).ok().map(|bytes| (f, bytes)))
        .flat_map(|(file, bytes)| {
            occurrences(&bytes, needle)
                .into_iter()
                .map(|offset| Place {
                    file: file.clone(),
                    offset,
                    after: bytes.len() - offset - needle.len(),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Where the id's bytes sit in the node's journal files: every file under its data directory whose path says
/// `journal`, or, if none does, every file that holds them.
fn places(data: &Path, needle: &[u8]) -> Vec<Place> {
    let held = every_copy(data, needle);
    let in_journals: Vec<Place> = held
        .iter()
        .filter(|p| p.file.to_string_lossy().contains("journal"))
        .map(|p| Place {
            file: p.file.clone(),
            offset: p.offset,
            after: p.after,
        })
        .collect();
    if in_journals.is_empty() {
        held
    } else {
        in_journals
    }
}

/// Where to cut the journal so that the last record is certain to go: `begin + 1`, one byte into the bytes the last
/// submit wrote (`begin..end`). Every copy of the id sits at or after `begin`, since the id did not exist before the
/// submit, so a journal cut there cannot hold a whole copy, however many copies the submit wrote and wherever they
/// fall. The cut is the minimal torn write: the submit's first byte is kept and everything after it is gone (a short
/// read of the next batch's header, and no more). It does not depend on which copy of the id is the one the record
/// needs.
///
/// `copies` are the offsets of the id in the cut file, all of them, not only those in `begin..end`: a copy before
/// `begin` means the id existed before the submit, and a copy past `end` means the file is longer than the range, and
/// either makes this refuse the cut.
fn torn_cut(begin: usize, end: usize, copies: impl Iterator<Item = usize>, id_len: usize) -> usize {
    let cut = begin + 1;
    assert!(
        cut < end,
        "the submit wrote {} bytes, too few to tear",
        end - begin
    );
    for copy in copies {
        assert!(
            copy >= begin && copy < end && cut < copy + id_len,
            "a copy of the id at {copy} would survive a cut at {cut}, or lies outside the submit's {begin}..{end}"
        );
    }
    cut
}

/// The length of each of the node's journal files (`*.jnl`).
fn journal_lengths(data: &Path) -> std::collections::BTreeMap<PathBuf, usize> {
    files_under(data)
        .into_iter()
        .filter(|f| f.extension().is_some_and(|e| e == "jnl"))
        .filter_map(|f| std::fs::metadata(&f).ok().map(|m| (f, m.len() as usize)))
        .collect()
}

/// The journal file with the highest number in its name (`9.jnl` is older than `10.jnl`, though it sorts after it).
fn newest_journal(
    lengths: &std::collections::BTreeMap<PathBuf, usize>,
) -> Option<(PathBuf, usize)> {
    lengths
        .iter()
        .max_by_key(|(f, _)| {
            (
                f.file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0),
                (*f).clone(),
            )
        })
        .map(|(f, l)| (f.clone(), *l))
}

/// The journal files other than `cut` whose length differs between `before` and `after`, or that exist in only one.
fn changed_besides(
    before: &std::collections::BTreeMap<PathBuf, usize>,
    after: &std::collections::BTreeMap<PathBuf, usize>,
    cut: &Path,
) -> Vec<PathBuf> {
    let mut files: Vec<&PathBuf> = before.keys().chain(after.keys()).collect();
    files.sort();
    files.dedup();
    files
        .into_iter()
        .filter(|f| f.as_path() != cut && before.get(*f) != after.get(*f))
        .cloned()
        .collect()
}

/// Flips one byte inside each place's id.
fn damage(places: &[Place]) {
    for place in places {
        let mut bytes = std::fs::read(&place.file).expect("a journal file");
        bytes[place.offset + 2] ^= 0x55;
        std::fs::write(&place.file, bytes).expect("damaging a journal file");
    }
}

/// Node `n`'s own replica's status, asked of that node alone and answered from what it has applied.
fn own_status(host: &VosHost, n: usize) -> Result<Status, String> {
    let client =
        vos_node::client::Client::new(&host.cluster.target(n), SigningKey::from_bytes(&[3; 32]));
    let not_after = vos_node::wall_clock() + 60_000;
    host::answer::<Status>(client.query_with(
        host.agent,
        INSTANCE,
        host.methods.status,
        &[],
        not_after,
        Consistency::Applied { at: 0 },
    ))
    .map_err(|e| format!("{e:?}"))
}

/// Node `n`'s own record count: the first answer, then the one a few seconds on, or the error that stopped it.
fn own_records(host: &VosHost, n: usize, wait: Duration) -> Result<(u64, u64), String> {
    let until = Instant::now() + wait;
    let first = loop {
        match own_status(host, n) {
            Ok(status) => break status.records,
            Err(e) if Instant::now() > until => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    std::thread::sleep(Duration::from_secs(5));
    let settled = own_status(host, n).map_or(first, |s| s.records);
    Ok((first, settled))
}

/// The words in a node's log that say it found damage, if any.
fn log_findings(host: &VosHost, n: usize) -> Vec<String> {
    let log = std::fs::read_to_string(host.cluster.log(n)).unwrap_or_default();
    log.lines()
        .filter(|l| {
            let l = l.to_lowercase();
            ["corrupt", "checksum", "crc", "invalid journal", "damaged"]
                .iter()
                .any(|w| l.contains(w))
        })
        .map(|l| l.chars().take(200).collect())
        .collect()
}

/// Where the damage goes.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Where {
    /// One byte flipped in the first place the id sits in the bytes the last submit wrote: inside the batch of the
    /// last acknowledged append, its length intact, with whatever that submit wrote after it still behind.
    InTheRecord,
    /// The last byte of what the last submit wrote: the end of its final frame, whatever that frame holds.
    LastByte,
    /// The journal cut one byte into what the last submit wrote: the minimal torn tail (a short read of the next
    /// batch, not a tear inside a batch), which takes the whole submit, so the record is certain to go. A torn tail
    /// is what a journal's recovery is built to cut.
    TornInTheRecord,
}

impl Where {
    /// Whether the damage removes bytes from the journal, rather than changing them.
    fn is_cut(self) -> bool {
        matches!(self, Where::TornInTheRecord)
    }

    fn name(self) -> &'static str {
        match self {
            Where::InTheRecord => {
                "one byte inside the first place of the id in the last submit's bytes"
            }
            Where::LastByte => "last byte of the last submit's bytes",
            Where::TornInTheRecord => "journal cut one byte into the last submit's bytes",
        }
    }
}

/// `ends_order`: whether the last submit before the damage ends the order (all seven inputs) or leaves it running
/// (the first six).
fn g54(replicas: usize, name: &str, at: Where, ends_order: bool) -> Finding {
    let base = Base::new(name);
    let mut harness = VosHarness::<Stm>::new(config(replicas), base.0.clone(), "g");
    let store = harness.fresh_store().unwrap();
    let mut host: VosHost = <VosHarness<Stm> as Harness<Stm>>::start(&mut harness, store).unwrap();

    // An order's inputs, all acknowledged; the last one's record id is the one to find on disk.
    let mut inputs: Vec<RecordedInput> = probe::order_inputs("ord-g54", 0);
    if !ends_order {
        // The sixth input only binds the last segment: the order is still running after it.
        inputs.pop();
    }
    let mut acknowledged = 0u64;
    assert_eq!(host.status().unwrap().records, acknowledged);

    // The append itself is measured: the journal's length when the node is quiet before the last submit, and again
    // when it is quiet after it, so what that submit wrote is a range of bytes, not a guess.
    let target = if replicas > 1 {
        host.cluster.leader().expect("a leader")
    } else {
        1
    };
    let data = host.cluster.data(target);
    let (done, last_input) = inputs.split_at(inputs.len() - 1);
    for input in done {
        let delivered = Host::<Stm>::submit(&mut host, input.clone());
        assert!(
            matches!(delivered, Ok(Delivery::Recorded(_))),
            "{delivered:?}"
        );
        acknowledged += 1;
    }
    std::thread::sleep(Duration::from_secs(3));
    let before = journal_lengths(&data);
    let delivered = Host::<Stm>::submit(&mut host, last_input[0].clone());
    assert!(
        matches!(delivered, Ok(Delivery::Recorded(_))),
        "{delivered:?}"
    );
    acknowledged += 1;
    let last = last_input[0].record_id.as_str().to_owned();
    assert_eq!(host.status().unwrap().records, acknowledged);
    // Quiet, so the node has written whatever follows an append, then every node dies as a kill leaves it.
    std::thread::sleep(Duration::from_secs(3));
    let after = journal_lengths(&data);
    host.cluster.kill_all();

    // The newest journal file, and the bytes of it the last submit wrote.
    let (file, end) = newest_journal(&after).expect("a journal file");
    let begin = before.get(&file).copied().unwrap_or(0);
    let found: Vec<Place> = places(&data, last.as_bytes())
        .into_iter()
        .filter(|p| p.file == file && (begin..end).contains(&p.offset))
        .collect();
    assert!(
        !found.is_empty(),
        "the last acknowledged record id is nowhere in the {} bytes its submit wrote to node {target}'s journal",
        end - begin
    );
    let where_it_sat = format!(
        "the submit wrote bytes {begin}..{end} of {} and the id sits {} times in them, first at {}",
        file.strip_prefix(&data).unwrap_or(&file).display(),
        found.len(),
        found[0].offset
    );
    match at {
        Where::InTheRecord => {
            // One byte of the first place: inside the batch the append wrote, its length intact.
            damage(&found[..1]);
        }
        Where::LastByte => {
            damage(&[Place {
                file: file.clone(),
                offset: end - 3,
                after: 0,
            }]);
        }
        Where::TornInTheRecord => {
            // The cut is the frame-tail tear only if this submit wrote into a file that was already there, and only
            // into that one: a new file would be cut to a header tear, and a second file would keep its copies.
            assert!(
                before.contains_key(&file),
                "the submit began a new journal file {}: a cut one byte in would be a header tear, not a torn tail",
                file.display()
            );
            let grew = changed_besides(&before, &after, &file);
            assert!(
                grew.is_empty(),
                "the submit also changed journal files other than the one cut: {grew:?}"
            );
            // Every copy of the id in the cut file, in the range or not, so the cut's own checks can fire.
            let in_file: Vec<usize> = every_copy(&data, last.as_bytes())
                .into_iter()
                .filter(|p| p.file == file)
                .map(|p| p.offset)
                .collect();
            let cut = torn_cut(begin, end, in_file.into_iter(), last.len());
            let open = std::fs::OpenOptions::new()
                .write(true)
                .open(&file)
                .expect("a journal file");
            open.set_len(cut as u64).expect("cutting a journal file");
            // Checked before the restart, in every file under the node's data directory with an unfiltered byte
            // search: the cut file holds no copy of the id, and no other file (a rotated journal, a flushed table)
            // holds one either, so a record still on the node would read as recovered.
            let left = std::fs::read(&file).expect("the cut journal file");
            assert_eq!(left.len(), cut, "the journal was cut at {cut}");
            let remaining: Vec<String> = every_copy(&data, last.as_bytes())
                .into_iter()
                .map(|p| format!("{}@{}", p.file.display(), p.offset))
                .collect();
            assert!(
                remaining.is_empty(),
                "a copy of the id {last} is still on the node after the journal was cut at {cut}: {remaining:?}"
            );
        }
    }

    // The damaged node starts alone, so its own store is what answers.
    let started = host.cluster.start(target);
    let own = match &started {
        Ok(()) => own_records(&host, target, Duration::from_secs(30)),
        Err(e) => Err(e.clone()),
    };
    let findings = log_findings(&host, target);
    let report = |what: String| {
        format!(
            "damage {}; node {target} of {replicas}, record {last} sat at {where_it_sat}; {what}; log lines naming damage: {findings:?}",
            at.name()
        )
    };

    let finding = match (&started, &own) {
        (Err(e), _) => Finding {
            outcome: "refused",
            detail: report(format!("the node did not start: {e}")),
        },
        (Ok(()), Err(e)) if !findings.is_empty() => Finding {
            outcome: "refused",
            detail: report(format!("the node started but never answered: {e}")),
        },
        (Ok(()), Err(e)) => {
            // A lone node of three answers "behind" until the others are there; so start them, and ask again.
            let mut whole = false;
            if replicas > 1 {
                for n in (1..=3).filter(|n| *n != target) {
                    let _ = host.cluster.start(n);
                }
                let until = Instant::now() + Duration::from_secs(60);
                while Instant::now() < until && !whole {
                    whole = own_status(&host, target).is_ok_and(|s| s.records >= acknowledged);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            if whole {
                Finding {
                    outcome: "undetermined, whole once the others joined",
                    detail: report(format!(
                        "the lone node could not answer ({e}); with the others up its replica holds all {acknowledged} records, so a loss here, if there was one, was repaired by replication"
                    )),
                }
            } else {
                Finding {
                    outcome: silence(&findings),
                    detail: report(format!("the node started and never held every record: {e}")),
                }
            }
        }
        (Ok(()), Ok((first, settled))) if *settled >= acknowledged => Finding {
            // A cut that left every record is not a recovery: the damage did not take the record, so the run
            // shows nothing about a torn tail.
            outcome: if at.is_cut() {
                "not reproduced"
            } else {
                "recovered"
            },
            detail: report(format!(
                "its own replica holds {first} then {settled} of {acknowledged} records{}",
                if at.is_cut() {
                    ", so the cut did not remove the record"
                } else {
                    ""
                }
            )),
        },
        (Ok(()), Ok((first, settled))) => {
            // Lost locally. On three, the others start and may give it back.
            let mut repaired = false;
            if replicas > 1 {
                for n in (1..=3).filter(|n| *n != target) {
                    let _ = host.cluster.start(n);
                }
                host.client = host.cluster.client();
                let until = Instant::now() + Duration::from_secs(60);
                while Instant::now() < until && !repaired {
                    repaired = own_status(&host, target).is_ok_and(|s| s.records >= acknowledged);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            if repaired {
                Finding {
                    outcome: if findings.is_empty() {
                        "cut and repaired by replication"
                    } else {
                        "cut and logged"
                    },
                    detail: report(format!(
                        "its own replica held {first} then {settled} of {acknowledged} records, and caught up from the others"
                    )),
                }
            } else {
                Finding {
                    outcome: silence(&findings),
                    detail: report(format!(
                        "its own replica holds {first} then {settled} of {acknowledged} records"
                    )),
                }
            }
        }
    };
    host.cluster.kill_all();
    finding
}

/// A loss is silent only if the node's log says nothing of damage.
fn silence(findings: &[String]) -> &'static str {
    if findings.is_empty() {
        "cut silently"
    } else {
        "cut and logged"
    }
}

fn record(setup: &str, finding: &Finding) {
    let line = format!(
        "G-54 {setup}: {} ({}); {}",
        finding.outcome,
        if development() {
            "development run, interpreter"
        } else {
            "JIT"
        },
        finding.detail
    );
    println!("{line}");
    if let Ok(path) = std::env::var("G54_OUT")
        && let Ok(mut out) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(out, "{line}");
    }
}

/// Every place of damage on `replicas` nodes, the last submit ending the order or not: every one is recorded, and
/// every one must be refused or recovered, and none may be cut silently or not reproduced.
fn both(replicas: usize, setup: &str, ends_order: bool) {
    let setup = format!(
        "{setup}, last input {} the order",
        if ends_order { "ends" } else { "does not end" }
    );
    let mut unacceptable = Vec::new();
    for at in [Where::InTheRecord, Where::LastByte, Where::TornInTheRecord] {
        let finding = g54(
            replicas,
            &format!("g54-{replicas}-{}-{}", at as u8, u8::from(ends_order)),
            at,
            ends_order,
        );
        record(&setup, &finding);
        if !finding.acceptable() {
            unacceptable.push(format!("VOS: {}; {}", finding.outcome, finding.detail));
        }
    }
    assert!(unacceptable.is_empty(), "{}", unacceptable.join("\n"));
}

// verifies: NFR-6, INV-7
#[test]
fn damaged_last_append_that_ends_an_order_on_one_vos_node_is_refused_or_recovered_and_neither_cut_silently_nor_unreproduced()
 {
    both(1, "one node", true);
}

// verifies: NFR-6, INV-7
#[test]
fn damaged_last_append_that_leaves_an_order_running_on_one_vos_node_is_refused_or_recovered_and_neither_cut_silently_nor_unreproduced()
 {
    both(1, "one node", false);
}

// verifies: NFR-6, INV-7
#[test]
fn damaged_last_append_that_ends_an_order_on_the_vos_leader_of_three_is_refused_or_recovered_and_neither_cut_silently_nor_unreproduced()
 {
    both(3, "leader of three", true);
}

// verifies: NFR-6, INV-7
#[test]
fn damaged_last_append_that_leaves_an_order_running_on_the_vos_leader_of_three_is_refused_or_recovered_and_neither_cut_silently_nor_unreproduced()
 {
    both(3, "leader of three", false);
}

/// The torn cut keeps one byte of the submit's range, so no whole copy of the id survives it.
// verifies: NFR-6, INV-7
#[test]
fn unit_the_torn_cut_leaves_no_whole_copy_of_the_id_wherever_the_copies_sit() {
    // Copies early, late, and the first at the very start of the range.
    for copies in [vec![40819, 41000, 45000], vec![100], vec![100, 130]] {
        let cut = torn_cut(100, 50000, copies.iter().copied(), 20);
        assert_eq!(cut, 101);
    }
}

/// A copy before the range cannot be cut safely: the cut says so rather than pass.
// verifies: NFR-6, INV-7
#[test]
#[should_panic(expected = "would survive")]
fn unit_the_torn_cut_refuses_a_copy_before_the_range() {
    torn_cut(100, 5000, [50].into_iter(), 20);
}

/// A copy past the range's end means the file is not what the range says: the cut says so rather than pass.
// verifies: NFR-6, INV-7
#[test]
#[should_panic(expected = "would survive")]
fn unit_the_torn_cut_refuses_a_copy_after_the_range() {
    torn_cut(100, 5000, [5000].into_iter(), 20);
}

/// The newest journal is the highest number, not the last path.
// verifies: NFR-6, INV-7
#[test]
fn unit_the_newest_journal_is_the_highest_number_not_the_last_path() {
    let lengths: std::collections::BTreeMap<PathBuf, usize> =
        [("s/9.jnl", 5), ("s/10.jnl", 7), ("s/2.jnl", 9)]
            .into_iter()
            .map(|(f, l)| (PathBuf::from(f), l))
            .collect();
    assert_eq!(
        newest_journal(&lengths),
        Some((PathBuf::from("s/10.jnl"), 7))
    );
}

/// Another journal file that grew, appeared or went is named; the cut one is not.
// verifies: NFR-6, INV-7
#[test]
fn unit_a_journal_file_other_than_the_cut_one_that_changed_is_named() {
    let map = |files: &[(&str, usize)]| -> std::collections::BTreeMap<PathBuf, usize> {
        files.iter().map(|(f, l)| (PathBuf::from(f), *l)).collect()
    };
    let before = map(&[("s/1.jnl", 100), ("s/2.jnl", 50)]);
    let cut = Path::new("s/2.jnl");
    assert!(changed_besides(&before, &map(&[("s/1.jnl", 100), ("s/2.jnl", 90)]), cut).is_empty());
    assert_eq!(
        changed_besides(&before, &map(&[("s/1.jnl", 130), ("s/2.jnl", 90)]), cut),
        vec![PathBuf::from("s/1.jnl")]
    );
    assert_eq!(
        changed_besides(
            &before,
            &map(&[("s/1.jnl", 100), ("s/2.jnl", 50), ("s/3.jnl", 4)]),
            cut
        ),
        vec![PathBuf::from("s/3.jnl")]
    );
}

/// A copy of the id in a file that is not a journal is found by the unfiltered search, which `places` leaves out.
// verifies: NFR-6, INV-7
#[test]
fn unit_every_copy_finds_a_copy_in_any_file_under_the_data_directory() {
    let dir = std::env::temp_dir().join(format!("rsv-every-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("journals")).unwrap();
    std::fs::create_dir_all(dir.join("tables")).unwrap();
    std::fs::write(dir.join("journals/1"), b"rec-7").unwrap();
    std::fs::write(dir.join("tables/9"), b"..rec-7").unwrap();
    let all = every_copy(&dir, b"rec-7");
    let journal_only = places(&dir, b"rec-7");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(all.len(), 2);
    assert_eq!(journal_only.len(), 1);
}

/// The harness can find an id's bytes: the check the test's damage rests on.
// verifies: NFR-6, INV-7
#[test]
fn unit_the_places_of_an_id_are_found_by_its_bytes() {
    let dir = std::env::temp_dir().join(format!("rsv-places-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("journals")).unwrap();
    std::fs::write(dir.join("journals/1"), b"xx rec-7 yy rec-7 zz").unwrap();
    std::fs::write(dir.join("other"), b"rec-7").unwrap();
    let found = places(&dir, b"rec-7");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found.len(), 2, "only the journal's two places");
    assert_eq!(
        (
            found[0].offset,
            found[0].after,
            found[1].offset,
            found[1].after
        ),
        (3, 12, 12, 3)
    );
}
