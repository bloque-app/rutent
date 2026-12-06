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
    let drills: [(&str, Snapshot); 8] = [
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
    ];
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
    mut body: impl FnMut(&mut CoreHost) -> rutent_core_orch::schedule::Round,
) {
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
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
