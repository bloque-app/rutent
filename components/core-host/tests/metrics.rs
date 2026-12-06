//! The core host's metrics and their alerts (`T-033-02`, part 1): each signal the host keeps is written as a metric, and
//! crosses its alert when it is raised.

use std::time::Duration;

use rutent_core_host::metrics::{self, ALERTS, Snapshot};
use rutent_core_host::stores::Behind;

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

#[test]
fn a_healthy_host_fires_no_alert_and_says_so_for_each() {
    let text = healthy().render();
    assert!(names(&healthy()).is_empty());
    for alert in ALERTS {
        assert!(
            text.contains(&format!("rutent_alert_firing{{alert=\"{}\"}} 0", alert.name)),
            "{} is written as 0",
            alert.name
        );
    }
    assert!(text.contains("rutent_tick_length_seconds 0.04"));
}

#[test]
fn each_signal_the_host_keeps_crosses_its_own_alert() {
    // verifies: REQ-OPS-2
    let drills: [(&str, Snapshot); 6] = [
        (
            "TickLate",
            Snapshot { tick_late: Some(Duration::from_secs(11)), ..healthy() },
        ),
        (
            "TickLate",
            Snapshot { tick_running_for: Some(Duration::from_secs(11)), ..healthy() },
        ),
        (
            "TicksFailing",
            Snapshot { ticks_failing: Some(4), ..healthy() },
        ),
        ("BackupLate", Snapshot { backup_late: true, ..healthy() }),
        (
            "LogCopyBehind",
            Snapshot { behind: Behind { log: 3, ..Behind::default() }, ..healthy() },
        ),
        (
            "CutoverReportMissed",
            Snapshot { cutover_reports_missed: 1, ..healthy() },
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
    let evidence = Snapshot { behind: Behind { evidence: 1, ..Behind::default() }, ..healthy() };
    assert_eq!(names(&evidence), ["EvidenceCopyBehind"]);
}

#[test]
fn a_tick_running_within_its_bound_is_not_late() {
    let snapshot = Snapshot { tick_running_for: Some(Duration::from_secs(10)), ..healthy() };
    assert!(names(&snapshot).is_empty(), "the bound is passed only when it is exceeded");
}

#[test]
fn a_figure_not_yet_known_is_left_out_not_written_as_zero() {
    let text = Snapshot { tick_bound: Duration::from_secs(10), ..Snapshot::default() }.render();
    assert!(!text.contains("rutent_tick_length_seconds"));
    assert!(!text.contains("rutent_backup_age_seconds"));
    assert!(!text.contains("rutent_tick_running_seconds"));
    assert!(text.contains("rutent_log_copy_behind_records 0"), "a lag of nothing is known: it is 0");
}

#[test]
fn the_metrics_file_is_written_whole_and_replaced_without_a_part_left_behind() {
    // The directory is the process's own: the test names nothing outside it.
    let dir = std::env::temp_dir().join(format!("rutent-metrics-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    metrics::write(&dir, &healthy()).unwrap();
    let first = std::fs::read_to_string(dir.join(metrics::FILE)).unwrap();
    metrics::write(&dir, &Snapshot { backup_late: true, ..healthy() }).unwrap();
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
