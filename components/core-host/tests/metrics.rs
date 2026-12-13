//! The core host's metrics and their alerts (`T-033-02`, part 1): each signal the host keeps is written as a metric, and
//! crosses its alert when it is raised.

mod support;

use std::cell::Cell;
use std::sync::mpsc;
use std::time::Duration;

use rutent_core_host::CoreHost;
use rutent_core_host::metrics::{self, ALERTS, Snapshot};
use rutent_core_host::stores::Behind;
use rutent_core_host::timer::{self, Timer};
use rutent_core_host::transport::{Asked, Served};
use rutent_core_orch::closing::readers::{HeadAsk, HeadProbe, HeadSignal, ReaderSignal};
use serde_json::json;
use support::Deployment;

/// A host with nothing wrong, 10 s into a tick bound of 10 s.
fn healthy() -> Snapshot {
    Snapshot {
        tick_length: Some(Duration::from_millis(40)),
        tick_bound: Duration::from_secs(10),
        backup_age: Some(Duration::from_secs(60)),
        ..Snapshot::default()
    }
}

fn names(snapshot: &Snapshot) -> Vec<&'static str> {
    snapshot.firing().iter().map(|alert| alert.name).collect()
}

// verifies: REQ-OPS-2
#[test]
fn a_healthy_host_fires_no_alert_and_says_so_for_each() {
    let text = healthy().render();
    assert!(names(&healthy()).is_empty());
    for alert in ALERTS {
        assert!(
            text.contains(&format!(
                "rutent_alert_firing{{alert=\"{}\"}} 0",
                alert.name
            )),
            "{} is written as 0",
            alert.name
        );
    }
    assert!(text.contains("rutent_tick_length_seconds 0.04"));
}

// verifies: REQ-OPS-2
#[test]
fn each_signal_the_host_keeps_crosses_its_own_alert() {
    let drills: [(&str, Snapshot); 11] = [
        (
            "TickLate",
            Snapshot {
                tick_late: Some(Duration::from_secs(11)),
                ..healthy()
            },
        ),
        (
            "TicksFailing",
            Snapshot {
                ticks_failing: Some(4),
                ..healthy()
            },
        ),
        (
            "BackupLate",
            Snapshot {
                backup_late: true,
                ..healthy()
            },
        ),
        (
            "LogCopyBehind",
            Snapshot {
                behind: Behind {
                    log: 3,
                    ..Behind::default()
                },
                ..healthy()
            },
        ),
        (
            "EvidenceFindings",
            Snapshot {
                evidence_missing: 1,
                ..healthy()
            },
        ),
        (
            "EvidenceFindings",
            Snapshot {
                evidence_refused_erasures: 2,
                ..healthy()
            },
        ),
        (
            "EvidenceFindings",
            Snapshot {
                evidence_unsettled_erasures: 3,
                ..healthy()
            },
        ),
        (
            "CutoverReportMissed",
            Snapshot {
                cutover_reports_missed: 1,
                ..healthy()
            },
        ),
        (
            "CheckpointPublicationLate",
            Snapshot {
                checkpoints_unpublished: 2,
                checkpoint_lag: Some(Duration::from_secs(3601)),
                checkpoint_bound: Duration::from_secs(3600),
                ..healthy()
            },
        ),
        (
            "ReaderUnreadable",
            Snapshot {
                reader_signals: [(
                    "polygon".to_owned(),
                    ReaderSignal {
                        started: true,
                        streak: metrics::READER_UNREADABLE_STREAK,
                        head: HeadSignal::Fresh,
                    },
                )]
                .into(),
                ..healthy()
            },
        ),
        (
            "StateJournalLong",
            Snapshot {
                state_journal_records: Some(metrics::STATE_JOURNAL_RECORDS_BOUND + 1),
                ..healthy()
            },
        ),
    ];
    let within = Snapshot {
        checkpoints_unpublished: 2,
        checkpoint_lag: Some(Duration::from_secs(3600)),
        checkpoint_bound: Duration::from_secs(3600),
        ..healthy()
    };
    assert!(
        names(&within).is_empty(),
        "a checkpoint waiting no longer than its period is not late"
    );
    let at_its_bound = Snapshot {
        state_journal_records: Some(metrics::STATE_JOURNAL_RECORDS_BOUND),
        ..healthy()
    };
    assert!(
        names(&at_its_bound).is_empty(),
        "a journal at its bound is not over it"
    );
    for (alert, snapshot) in drills {
        assert_eq!(names(&snapshot), [alert], "only {alert} fires");
        assert!(
            snapshot
                .render()
                .contains(&format!("rutent_alert_firing{{alert=\"{alert}\"}} 1")),
            "{alert} is written as 1"
        );
    }
    let evidence = Snapshot {
        behind: Behind {
            evidence: 1,
            ..Behind::default()
        },
        ..healthy()
    };
    assert_eq!(names(&evidence), ["EvidenceCopyBehind"]);
}

// verifies: REQ-OPS-2
#[test]
fn a_figure_not_yet_known_is_left_out_not_written_as_zero() {
    let text = Snapshot {
        tick_bound: Duration::from_secs(10),
        ..Snapshot::default()
    }
    .render();
    assert!(!text.contains("rutent_tick_length_seconds"));
    assert!(!text.contains("rutent_backup_age_seconds"));
    assert!(
        text.contains("rutent_log_copy_behind_records 0"),
        "a lag of nothing is known: it is 0"
    );
}

// verifies: REQ-OPS-2
#[test]
fn the_metrics_file_is_written_whole_and_replaced_without_a_part_left_behind() {
    // The directory is the process's own: the test names nothing outside it.
    let dir = std::env::temp_dir().join(format!("rutent-metrics-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    metrics::write(&dir, &healthy()).unwrap();
    let first = std::fs::read_to_string(dir.join(metrics::FILE)).unwrap();
    metrics::write(
        &dir,
        &Snapshot {
            backup_late: true,
            ..healthy()
        },
    )
    .unwrap();
    let second = std::fs::read_to_string(dir.join(metrics::FILE)).unwrap();
    assert!(first.contains("rutent_alert_firing{alert=\"BackupLate\"} 0"));
    assert!(second.contains("rutent_alert_firing{alert=\"BackupLate\"} 1"));
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, [metrics::FILE], "no .part file stays");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The host started on `deployment`, its timer run through `ticks` ticks with no caller.
fn run(deployment: &Deployment, ticks: u32) {
    run_with(deployment, ticks, CoreHost::tick);
}

/// [`run`], each tick's body `body`: the host's own tick, and in a drill one that is held long or given an error.
fn run_with(
    deployment: &Deployment,
    ticks: u32,
    body: impl FnMut(&mut CoreHost) -> rutent_core_orch::schedule::Round,
) {
    let settings = deployment.settings();
    let host = CoreHost::start(&settings).expect("the host starts");
    run_started(host, deployment, ticks, body);
}

/// [`run_with`] on a host already started: a drill's, started with a copy's writer that fails.
fn run_started(
    mut host: CoreHost,
    deployment: &Deployment,
    ticks: u32,
    mut body: impl FnMut(&mut CoreHost) -> rutent_core_orch::schedule::Round,
) {
    let settings = deployment.settings();
    let mut timer = Timer::new(&settings.tick);
    let (_calls, asked) = mpsc::channel::<Asked>();
    let done = Cell::new(0);
    let served = timer::serve_with(
        &mut host,
        &asked,
        &mut timer,
        || done.get() >= ticks,
        |host| {
            done.set(done.get() + 1);
            body(host)
        },
    );
    assert_eq!(served, Served::Ended);
}

fn quiet(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    deployment.settings["tick"] =
        json!({ "period_ms": 1000, "late_after_periods": 1000, "failures_in_a_row": 3 });
    deployment.settings["checkpoints"]["first"] = json!("2099-01-01T00:00:00Z");
    deployment
}

// verifies: REQ-OPS-2
#[test]
fn the_host_writes_its_metrics_after_each_tick_where_the_settings_name_a_place() {
    let mut deployment = quiet("metrics-written");
    let dir = deployment.dir.join("metrics");
    std::fs::create_dir_all(&dir).unwrap();
    deployment.settings["metrics"] = json!({ "dir": dir });
    run(&deployment, 1);
    let text = std::fs::read_to_string(dir.join(metrics::FILE)).expect("the file is written");
    assert!(
        text.contains("rutent_tick_length_seconds "),
        "the tick that ran is a figure"
    );
    assert!(text.contains("rutent_backup_age_seconds "));
    assert!(text.contains("rutent_metrics_written_unix_seconds "));
    for alert in ALERTS {
        assert!(
            text.contains(&format!(
                "rutent_alert_firing{{alert=\"{}\"}} 0",
                alert.name
            )),
            "{} is quiet on a healthy host",
            alert.name
        );
    }
    let parts: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(parts.len(), 1, "only the file stays in the directory");
}

// verifies: REQ-OPS-2
#[test]
fn a_host_whose_settings_name_no_place_writes_no_metrics() {
    let deployment = quiet("metrics-unset");
    run(&deployment, 1);
    assert!(!deployment.dir.join(metrics::FILE).exists());
}

// verifies: REQ-OPS-2
#[test]
fn a_metrics_directory_that_cannot_be_written_never_stops_the_host() {
    let mut deployment = quiet("metrics-missing-dir");
    deployment.settings["metrics"] = json!({ "dir": deployment.dir.join("no-such-directory") });
    run(&deployment, 2);
}

/// The metrics file a host wrote on `deployment`, which names `metrics` in a directory of its own.
fn written(deployment: &mut Deployment) -> std::path::PathBuf {
    let dir = deployment.dir.join("metrics");
    std::fs::create_dir_all(&dir).unwrap();
    deployment.settings["metrics"] = json!({ "dir": dir });
    dir
}

fn fires(dir: &std::path::Path, alert: &str) -> bool {
    let text = std::fs::read_to_string(dir.join(metrics::FILE)).expect("the file is written");
    assert!(
        text.contains(&format!("rutent_alert_firing{{alert=\"{alert}\"}} 0"))
            || text.contains(&format!("rutent_alert_firing{{alert=\"{alert}\"}} 1")),
        "{alert} is in the file"
    );
    text.contains(&format!("rutent_alert_firing{{alert=\"{alert}\"}} 1"))
}

// verifies: REQ-OPS-2
#[test]
fn a_tick_that_outlasts_its_bound_reads_tick_late_in_the_hosts_own_file() {
    // The host's own signal, through its own wiring: the timer's bound is one 50 ms period, and the tick is held 300 ms.
    let mut deployment = quiet("metrics-late");
    deployment.settings["tick"] =
        json!({ "period_ms": 50, "late_after_periods": 1, "failures_in_a_row": 3 });
    let dir = written(&mut deployment);
    run_with(&deployment, 1, |host| {
        std::thread::sleep(Duration::from_millis(300));
        host.tick()
    });
    assert!(fires(&dir, "TickLate"));
    assert!(
        !fires(&dir, "TicksFailing"),
        "only the one signal is raised"
    );
    // The next tick, within its bound, clears it, and the file says so.
    let mut healthy_host = quiet("metrics-late-clears");
    healthy_host.settings["tick"] =
        json!({ "period_ms": 1000, "late_after_periods": 1000, "failures_in_a_row": 3 });
    let dir = written(&mut healthy_host);
    run(&healthy_host, 1);
    assert!(!fires(&dir, "TickLate"));
}

// verifies: REQ-OPS-2
#[test]
fn ticks_failing_in_a_row_read_ticks_failing_in_the_hosts_own_file_until_one_succeeds() {
    // Failures past a bound of one: the second failing tick raises the signal, and the third, which succeeds, clears it.
    let mut deployment = quiet("metrics-failing");
    deployment.settings["tick"] =
        json!({ "period_ms": 1000, "late_after_periods": 1000, "failures_in_a_row": 1 });
    let dir = written(&mut deployment);
    let ticks = std::cell::Cell::new(0);
    let failing_first_two = |host: &mut CoreHost| {
        ticks.set(ticks.get() + 1);
        let mut round = host.tick();
        if ticks.get() <= 2 {
            round.notified = Some(Err("the outbox refused the notice".to_owned()));
        }
        round
    };
    run_with(&deployment, 2, failing_first_two);
    assert!(fires(&dir, "TicksFailing"));
    assert!(!fires(&dir, "TickLate"));
    let mut clears = quiet("metrics-failing-clears");
    clears.settings["tick"] =
        json!({ "period_ms": 1000, "late_after_periods": 1000, "failures_in_a_row": 1 });
    let dir = written(&mut clears);
    let ticks = std::cell::Cell::new(0);
    run_with(&clears, 3, |host| {
        ticks.set(ticks.get() + 1);
        let mut round = host.tick();
        if ticks.get() <= 2 {
            round.notified = Some(Err("the outbox refused the notice".to_owned()));
        }
        round
    });
    assert!(
        !fires(&dir, "TicksFailing"),
        "a tick that succeeds clears it"
    );
}

// verifies: REQ-AUD-13
#[test]
fn a_host_with_nothing_wrong_in_its_evidence_store_reports_no_findings_and_says_so_in_its_file() {
    let mut deployment = quiet("metrics-evidence-clean");
    let dir = written(&mut deployment);
    run(&deployment, 1);
    let text = std::fs::read_to_string(dir.join(metrics::FILE)).expect("the file is written");
    for gauge in [
        "rutent_evidence_missing_statements",
        "rutent_evidence_refused_erasures",
        "rutent_evidence_unsettled_erasures",
    ] {
        assert!(
            text.contains(&format!("{gauge} 0")),
            "{gauge} is written as a known 0"
        );
    }
    assert!(!fires(&dir, "EvidenceFindings"));
    let host = CoreHost::start(&deployment.settings()).expect("the host starts");
    assert!(host.evidence_findings().is_empty());
}

/// A statement Core took, as the provider "provider-a" made it, never verified as the operator's.
fn a_statement(host: &CoreHost) -> Vec<u8> {
    json!({
        "deployment": host.deployment(),
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": rutent_contracts::provider_role::RESULT_SHAPE,
        "maker": "provider-a",
        "made_at": "2099-01-01T00:00:00Z",
        "signature": {
            "scheme": "ed25519",
            "key": host.deployment().operator_key,
            "value": "A".repeat(86),
        },
        "statement": { "kind": "holding_balance" },
    })
    .to_string()
    .into_bytes()
}

/// Removes every file of the evidence store and its copy whose kept bytes are `bytes`; how many it removed.
fn remove_kept(deployment: &Deployment, bytes: &[u8]) -> usize {
    use base64::Engine as _;
    fn walk(dir: &std::path::Path, bytes: &[u8], removed: &mut usize) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, bytes, removed);
                continue;
            }
            let kept = std::fs::read(&path)
                .ok()
                .and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok())
                .and_then(|shelved| shelved["kept"]["bytes"].as_str().map(str::to_owned))
                .and_then(|text| {
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .decode(text)
                        .ok()
                });
            if kept.as_deref() == Some(bytes) {
                std::fs::remove_file(&path).expect("removed");
                *removed += 1;
            }
        }
    }
    let mut removed = 0;
    walk(&deployment.dir.join("host/evidence"), bytes, &mut removed);
    walk(&deployment.dir.join("copies/evidence"), bytes, &mut removed);
    removed
}

// verifies: REQ-AUD-13
#[test]
fn a_stated_statement_whose_bytes_are_gone_is_a_finding_in_the_hosts_own_file_and_at_start() {
    use rutent_contracts::core_internal::{Actor, ActorKind, Role};
    use rutent_contracts::router_api::Id;
    let mut deployment = quiet("metrics-evidence-gone");
    let dir = written(&mut deployment);
    let provider = Actor {
        party: Id::new("provider-party").expect("an identifier"),
        acts: Id::new("provider-a").expect("an identifier"),
        role: Role::Provider,
        kind: ActorKind::Component,
    };
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let bytes = a_statement(&host);
    let kept = host.keep_statement(&bytes).expect("the statement is kept");
    host.state_kept(&bytes, &kept, &provider)
        .expect("and stated in the log");
    drop(host);
    assert!(
        remove_kept(&deployment, &bytes) > 0,
        "its kept file is there to remove"
    );
    // The host starts on the log all the same: the missing bytes are for the operator to read, not a refusal.
    let host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let findings = host.evidence_findings();
    assert_eq!(findings.missing.len(), 1, "{findings:?}");
    assert!(findings.refused_erasures.is_empty() && findings.unsettled_erasures.is_empty());
    drop(host);
    run(&deployment, 1);
    let text = std::fs::read_to_string(dir.join(metrics::FILE)).expect("the file is written");
    assert!(
        text.contains("rutent_evidence_missing_statements 1"),
        "{text}"
    );
    assert!(fires(&dir, "EvidenceFindings"));
}

// verifies: REQ-OPS-2
#[test]
fn readers_recheck_attempts_are_a_counter_for_each_network_and_fire_no_alert() {
    let none = healthy().render();
    assert!(
        !none.contains("rutent_reader_recheck_attempts_total"),
        "{none}"
    );
    let snapshot = Snapshot {
        reader_recheck_attempts: [("evm-a".to_owned(), 3), ("evm-b".to_owned(), 1)].into(),
        ..healthy()
    };
    let text = snapshot.render();
    assert!(text.contains("# TYPE rutent_reader_recheck_attempts_total counter"));
    assert!(text.contains("rutent_reader_recheck_attempts_total{network=\"evm-a\"} 3"));
    assert!(text.contains("rutent_reader_recheck_attempts_total{network=\"evm-b\"} 1"));
    assert!(
        names(&snapshot).is_empty(),
        "attempts are noise, not an alert"
    );
}

/// A second statement, so the evidence store takes one more while its copy is broken or repaired.
fn another_statement(host: &CoreHost, label: &str) -> Vec<u8> {
    let mut statement: serde_json::Value =
        serde_json::from_slice(&a_statement(host)).expect("a statement");
    statement["statement"] = json!({ "kind": "holding_balance", "label": label });
    statement.to_string().into_bytes()
}

/// A copy writer that fails while `broken` is set, and otherwise writes as the operating system does.
fn writer(
    broken: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> rutent_core_audit::log::store::Writer {
    use std::io::Write as _;
    let broken = broken.clone();
    std::sync::Arc::new(move |mut file: &std::fs::File, bytes: &[u8]| {
        if broken.load(std::sync::atomic::Ordering::SeqCst) {
            Err(std::io::Error::other("the copy's volume is full"))
        } else {
            file.write_all(bytes)
        }
    })
}

fn figure(dir: &std::path::Path, name: &str) -> u64 {
    let text = std::fs::read_to_string(dir.join(metrics::FILE)).expect("the file is written");
    text.lines()
        .find_map(|l| l.strip_prefix(&format!("{name} ")))
        .unwrap_or_else(|| panic!("{name} is in the file: {text}"))
        .trim()
        .parse()
        .expect("a count")
}

// verifies: REQ-OPS-2, NFR-6
#[test]
fn an_evidence_copy_that_cannot_be_written_is_in_the_hosts_own_file_until_it_catches_up() {
    // The drill the lag signal exists for (#381's review): the copy's directory can't be written, the store goes on,
    // and the host's own file says the copy is behind, on every tick it stays so, until the copy takes a change again.
    let mut deployment = quiet("metrics-evidence-copy-behind");
    let dir = written(&mut deployment);
    let kept = deployment.dir.join("copies/evidence/kept");
    let away = deployment.dir.join("copies/evidence/kept-away");
    let ticks = Cell::new(0);
    run_with(&deployment, 4, |host| {
        ticks.set(ticks.get() + 1);
        match ticks.get() {
            1 => {
                std::fs::rename(&kept, &away).expect("the copy's directory moved");
                std::fs::write(&kept, b"not a directory").expect("a file in its place");
                host.keep_statement(&another_statement(host, "one"))
                    .expect("the store takes it");
            }
            2 => {
                assert!(
                    fires(&dir, "EvidenceCopyBehind"),
                    "the file the host wrote after tick 1 says the copy is behind"
                );
                assert!(!fires(&dir, "LogCopyBehind"), "only that copy");
                host.keep_statement(&another_statement(host, "two"))
                    .expect("the store takes it, the copy still can't");
            }
            3 => {
                assert!(
                    fires(&dir, "EvidenceCopyBehind"),
                    "still behind on the next tick while the copy stays broken"
                );
                std::fs::remove_file(&kept).expect("the file");
                std::fs::rename(&away, &kept).expect("the directory back");
                host.keep_statement(&another_statement(host, "three"))
                    .expect("the store takes it and the copy catches up");
            }
            _ => assert!(
                !fires(&dir, "EvidenceCopyBehind"),
                "caught up: the next change cleared it, in order"
            ),
        }
        host.tick()
    });
}

/// The rule names and, for each, whether its block carries the label that routes it to the incident contact.
fn rules() -> Vec<(String, bool)> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../operations/monitoring/rutent-alerts.rules.yml"
    );
    let text = std::fs::read_to_string(path).expect("the alert rules file");
    let mut out: Vec<(String, bool)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("- alert:") {
            out.push((name.trim().to_string(), false));
        } else if line == "route: incident" {
            out.last_mut().expect("a label inside a rule").1 = true;
        }
    }
    out
}

// verifies: DEC-19
#[test]
fn every_alert_routes_to_the_incident_contact() {
    let rules = rules();
    // The host's alerts, and the one the operator's monitoring raises (`operations/slos.md`).
    let mut expected: Vec<&str> = ALERTS.iter().map(|alert| alert.name).collect();
    expected.push("MetricsStale");
    for name in &expected {
        let rule = rules.iter().find(|(rule, _)| rule == name);
        assert!(
            rule.is_some(),
            "alert {name} has no rule in the monitoring directory"
        );
        assert!(
            rule.unwrap().1,
            "alert {name}'s rule is not labelled `route: incident`"
        );
    }
    for (rule, _) in &rules {
        assert!(
            expected.contains(&rule.as_str()),
            "the rule {rule} is for no alert the host raises"
        );
    }
    assert_eq!(rules.len(), expected.len(), "a rule is written twice");

    // The route sends to the one receiver, and the bound is the README's.
    let route = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../operations/monitoring/alertmanager.example.yml"
    ))
    .expect("the alertmanager route");
    let receivers: Vec<&str> = route
        .lines()
        .filter_map(|line| line.trim().strip_prefix("receiver:"))
        .map(str::trim)
        .collect();
    assert!(
        !receivers.is_empty() && receivers.iter().all(|r| *r == "incident"),
        "{receivers:?}"
    );
    assert!(route.contains("repeat_interval: 15m"));
    let readme = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../operations/README.md"
    ))
    .expect("the operations page");
    assert!(readme.contains("`acknowledge_within` | **15 minutes**"));
}

// verifies: REQ-OPS-2, NFR-6
#[test]
fn a_log_copy_whose_write_fails_is_in_the_hosts_own_file_until_a_restart_reads_it_back() {
    use rutent_contracts::core_internal::{Actor, ActorKind, Role};
    use rutent_contracts::router_api::Id;
    use rutent_core_audit::log::store::os_sync;
    use rutent_core_host::stores::CopyWriters;
    let mut deployment = quiet("metrics-log-copy-behind");
    let dir = written(&mut deployment);
    let provider = Actor {
        party: Id::new("provider-party").expect("an identifier"),
        acts: Id::new("provider-a").expect("an identifier"),
        role: Role::Provider,
        kind: ActorKind::Component,
    };
    let broken = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let copies = CopyWriters {
        log: writer(&broken),
        ..CopyWriters::default()
    };
    let mut host =
        CoreHost::start_with(&deployment.settings(), os_sync(), copies).expect("the host starts");
    // The copy's writes fail; the store goes on and answers.
    broken.store(true, std::sync::atomic::Ordering::SeqCst);
    let bytes = a_statement(&host);
    let kept = host.keep_statement(&bytes).expect("the statement is kept");
    host.state_kept(&bytes, &kept, &provider)
        .expect("and stated in the log: the copy's failure never stops the store");
    let ticks = Cell::new(0);
    run_started(host, &deployment, 3, |host| {
        ticks.set(ticks.get() + 1);
        if ticks.get() >= 2 {
            assert!(
                fires(&dir, "LogCopyBehind"),
                "the file says the log's copy is behind"
            );
            assert!(figure(&dir, "rutent_log_copy_behind_records") >= 1);
            assert!(!fires(&dir, "EvidenceCopyBehind"), "only that copy");
        }
        if ticks.get() == 2 {
            // The volume is healthy again, but the copy's file stays refused until the process reads it back.
            broken.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        host.tick()
    });
    assert!(
        fires(&dir, "LogCopyBehind"),
        "healthy again, it stays behind: only a restart clears it"
    );
    // A restart reads the disk back, sends the copy what it lacks, and the file says so.
    let host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    assert_eq!(
        host.copies_behind().log,
        0,
        "the copy caught up at the start"
    );
    run_started(host, &deployment, 1, CoreHost::tick);
    assert!(!fires(&dir, "LogCopyBehind"));
    assert_eq!(figure(&dir, "rutent_log_copy_behind_records"), 0);
}

// verifies: REQ-OPS-2, NFR-6
#[test]
fn a_checkpoints_copy_whose_write_fails_is_in_the_hosts_own_file_until_a_restart_reads_it_back() {
    use rutent_core_audit::log::store::os_sync;
    use rutent_core_host::stores::CopyWriters;
    let mut deployment = Deployment::new("metrics-checkpoints-copy-behind");
    let dir = written(&mut deployment);
    let broken = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let copies = CopyWriters {
        checkpoints: writer(&broken),
        ..CopyWriters::default()
    };
    let host =
        CoreHost::start_with(&deployment.settings(), os_sync(), copies).expect("the host starts");
    let ticks = Cell::new(0);
    run_started(host, &deployment, 3, |host| {
        ticks.set(ticks.get() + 1);
        if ticks.get() >= 2 {
            assert!(
                fires(&dir, "LogCopyBehind"),
                "the alert covers the checkpoints' copy too"
            );
            assert!(figure(&dir, "rutent_checkpoints_copy_behind_records") >= 1);
            assert_eq!(
                figure(&dir, "rutent_log_copy_behind_records"),
                0,
                "the log's copy is fine"
            );
        }
        host.tick()
    });
    let host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    assert_eq!(
        host.copies_behind().checkpoints,
        0,
        "the copy caught up at the start"
    );
    run_started(host, &deployment, 1, CoreHost::tick);
    assert!(!fires(&dir, "LogCopyBehind"));
}

// verifies: REQ-OPS-2
#[test]
fn providers_in_no_cgroup_are_said_as_a_metric() {
    assert!(
        healthy()
            .render()
            .contains("rutent_providers_unbounded 0\n")
    );
    let unbounded = Snapshot {
        providers_unbounded: true,
        ..healthy()
    };
    assert!(
        unbounded
            .render()
            .contains("rutent_providers_unbounded 1\n")
    );
}

// verifies: REQ-OPS-2
#[test]
fn the_test_profile_is_said_as_a_metric() {
    assert!(healthy().render().contains("rutent_test_profile 0\n"));
    let test = Snapshot {
        test_profile: true,
        ..healthy()
    };
    assert!(test.render().contains("rutent_test_profile 1\n"));
}

// verifies: REQ-OPS-2
#[test]
fn a_readers_alert_needs_a_streak_of_unreadable_answers_or_a_reader_that_never_started() {
    let signal = |started: bool, streak: u32| ReaderSignal {
        started,
        streak,
        head: HeadSignal::Fresh,
    };
    let with = |entries: &[(&str, ReaderSignal)]| Snapshot {
        reader_signals: entries
            .iter()
            .map(|(network, signal)| ((*network).to_owned(), *signal))
            .collect(),
        ..healthy()
    };
    // Readable, one unreadable answer, and two: none fires.
    for streak in 0..metrics::READER_UNREADABLE_STREAK {
        assert!(
            names(&with(&[("base", signal(true, streak))])).is_empty(),
            "a streak of {streak} does not fire"
        );
    }
    // The streak's length fires; a readable answer in between resets it, which the streak says as 0.
    assert_eq!(
        names(&with(&[(
            "base",
            signal(true, metrics::READER_UNREADABLE_STREAK)
        )])),
        ["ReaderUnreadable"]
    );
    assert!(names(&with(&[("base", signal(true, 0))])).is_empty());
    // A network whose reader never started fires at once, whatever the streak.
    assert_eq!(
        names(&with(&[("base", signal(false, 0))])),
        ["ReaderUnreadable"]
    );
    // The gauges: readable is 1 only for a started network whose last answer was readable.
    let text = with(&[
        ("base", signal(true, 0)),
        ("polygon", signal(true, 2)),
        ("kreivo", signal(false, 0)),
    ])
    .render();
    assert!(text.contains("rutent_reader_last_answer_readable{network=\"base\"} 1"));
    assert!(text.contains("rutent_reader_last_answer_readable{network=\"polygon\"} 0"));
    assert!(text.contains("rutent_reader_last_answer_readable{network=\"kreivo\"} 0"));
    assert!(text.contains("rutent_reader_unreadable_streak{network=\"polygon\"} 2"));
    assert!(text.contains("rutent_reader_unreadable_streak{network=\"base\"} 0"));
    // A reader not asked yet, and not held back, says nothing, never a zero that would read as down.
    let none = healthy().render();
    assert!(!none.contains("rutent_reader_last_answer_readable"));
    assert!(!none.contains("rutent_reader_unreadable_streak"));
}

// verifies: REQ-OPS-2
#[test]
fn the_journals_length_and_its_bound_are_written_when_known_and_left_out_when_not() {
    let known = Snapshot {
        state_journal_records: Some(1234),
        ..healthy()
    };
    let text = known.render();
    assert!(text.contains("rutent_state_journal_records 1234"));
    assert!(text.contains(&format!(
        "rutent_state_journal_records_bound {}",
        metrics::STATE_JOURNAL_RECORDS_BOUND
    )));
    // A host with no journal says nothing of one: a zero would read as healthy.
    let none = healthy().render();
    assert!(!none.contains("rutent_state_journal_records"));
}

// verifies: READER-HEAD-METRIC
#[test]
fn a_reader_is_readable_only_while_its_verified_finalised_head_advances() {
    let render = |head: HeadSignal| {
        Snapshot {
            reader_signals: [(
                "kreivo".to_owned(),
                ReaderSignal {
                    started: true,
                    streak: 0,
                    head,
                },
            )]
            .into(),
            ..healthy()
        }
        .render()
    };
    let readable = "rutent_reader_last_answer_readable{network=\"kreivo\"}";
    // One whose head advanced within five minutes reads 1, with no reason.
    let fresh = render(HeadSignal::Fresh);
    assert!(fresh.contains(&format!("{readable} 1")));
    assert!(!fresh.contains("rutent_reader_unreadable_reason{"));
    // Started and never asked, a head never advanced (a reader at the old checkpoint refuses), one that went stale, one
    // that got no answer, and a probe that stopped: each reads 0 with its own reason.
    for (head, reason) in [
        (HeadSignal::Unprobed, "head_unprobed"),
        (HeadSignal::Refused, "head_not_advancing"),
        (HeadSignal::Unanswered, "head_unanswered"),
        (HeadSignal::Overdue, "head_probe_overdue"),
    ] {
        let text = render(head);
        assert!(text.contains(&format!("{readable} 0")), "{reason}");
        assert!(
            text.contains(&format!(
                "rutent_reader_unreadable_reason{{network=\"kreivo\",reason=\"{reason}\"}} 1"
            )),
            "{reason}"
        );
    }
}

// verifies: READER-HEAD-METRIC
#[test]
fn the_head_signal_follows_the_last_asking_and_its_age() {
    use rutent_core_orch::closing::readers::HEAD_FRESH_FOR;
    let probe = |at: Option<u64>, last| {
        Some(HeadProbe {
            answered_at: at,
            last,
        })
    };
    assert_eq!(HeadSignal::of(None, 1_000), HeadSignal::Unprobed);
    assert_eq!(
        HeadSignal::of(
            probe(Some(1_000), HeadAsk::Answered),
            1_000 + HEAD_FRESH_FOR
        ),
        HeadSignal::Fresh
    );
    assert_eq!(
        HeadSignal::of(
            probe(Some(1_000), HeadAsk::Answered),
            1_000 + HEAD_FRESH_FOR + 1
        ),
        HeadSignal::Overdue
    );
    // A refusal after an answer is a refusal at once, not after the age has run out.
    assert_eq!(
        HeadSignal::of(probe(Some(1_000), HeadAsk::Refused), 1_001),
        HeadSignal::Refused
    );
    assert_eq!(
        HeadSignal::of(probe(None, HeadAsk::Unanswered), 1_001),
        HeadSignal::Unanswered
    );
}
