//! The appointed checker on the deployment (`T-033-06`, `REQ-AUD-10`, `OBL-4`, `OBL-8`): the checker runs `audit-check`,
//! the release binary, over its own copies of what the deployment publishes and the log's copy off the core host, and a
//! checkpoint withheld from it shows as missing at its next run. The checker is handed what `audit-check` needs and no
//! secret (`harness.json`'s `checker`); the appointment's own record is a later pull request's, and so is the customer's
//! reading of it. Fails without a deployment.
//!
//! The checker's horizon is the schedule and the clock, never its own copies: the checker is told the time (`--now`), and
//! `audit-check` owes a checkpoint for every tick whose period has ended by then, as the real checker's period run does.
//! A horizon taken from the copies held could not see the newest checkpoint withheld.
//!
//! The deployment publishes a checkpoint every `CHECKPOINT_EVERY_SECONDS` of the standalone settings (five seconds), so
//! three owed take about twenty seconds (a tick is owed once its period has ended) and a runner's slowness a little
//! more: the wait for them is two minutes, and a timeout here reads as timing, the host not publishing, not as a finding
//! of the checker's.
//!
//! The history is the log's copy as read while the core host may still be appending to it; `audit-check` drops a last
//! line cut short (`read_lines`), so a read that lands mid-append is a shorter history, not a flake.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rutent_deployment_bdd::Deployment;
use serde_json::Value;

/// What the checker keeps: its own copies of the checkpoints and openings as it received them, the history it took from
/// the log's copy, and the arguments the schedule and the keys fix.
struct Kept {
    dir: PathBuf,
    checkpoints: Vec<(u64, String)>,
    openings: Vec<(u64, String)>,
    /// The time the checker was told (`--now`), in RFC 3339.
    now: String,
    /// The last tick owed at that time, by the schedule: what the clock says, whatever the copies hold.
    owed: u64,
    from: u64,
}

/// Days since the epoch of a civil date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Seconds since the epoch of `YYYY-MM-DDTHH:MM:SSZ`, the form the deployment's settings carry the schedule's start in.
fn epoch_seconds(text: &str) -> i64 {
    let number = |range: std::ops::Range<usize>| -> i64 {
        text.get(range)
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("the schedule's start is not YYYY-MM-DDTHH:MM:SSZ: {text}"))
    };
    days_from_civil(number(0..4), number(5..7), number(8..10)) * 86_400
        + number(11..13) * 3_600
        + number(14..16) * 60
        + number(17..19)
}

/// `YYYY-MM-DDTHH:MM:SSZ` of `seconds` since the epoch.
fn rfc3339(seconds: i64) -> String {
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The last tick whose period has ended by `now` for a schedule that starts at `first` and ticks every `every` seconds,
/// as `audit-check --now` counts it: the tick now falling is not owed yet.
fn owed_at(first: i64, every: i64, now: i64) -> Option<u64> {
    u64::try_from((now - first).div_euclid(every) - 1).ok()
}

/// The drills' own clock arithmetic (the schedule's start read, the time written, the tick owed) is the checker's, so a
/// drill's `--now` owes the tick the drill thinks it owes. Needs no deployment.
// verifies: REQ-AUD-10
#[test]
fn the_clock_and_the_calendar_are_counted_as_the_checker_counts_them() {
    assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(rfc3339(1_798_761_599), "2026-12-31T23:59:59Z");
    for at in [0, 951_782_400, 1_798_761_599, 1_765_152_000] {
        assert_eq!(epoch_seconds(&rfc3339(at)), at);
    }
    // Tick k falls at first + k periods and is owed once tick k + 1 falls: the one now falling is not owed.
    assert_eq!(owed_at(100, 5, 99), None);
    assert_eq!(owed_at(100, 5, 104), None);
    assert_eq!(owed_at(100, 5, 105), Some(0));
    assert_eq!(owed_at(100, 5, 109), Some(0));
    assert_eq!(owed_at(100, 5, 110), Some(1));
}

/// The files at `dir` of `kind` (`checkpoints` or `openings`) at the publication point, by tick: each whole, on one line.
fn published(publication: &BTreeMap<PathBuf, Vec<u8>>, kind: &str) -> Vec<(u64, String)> {
    let mut found: Vec<(u64, String)> = publication
        .iter()
        .filter(|(path, _)| path.starts_with(kind) && path.extension().is_some_and(|e| e == "json"))
        .filter_map(|(path, bytes)| {
            let tick = path.file_stem()?.to_str()?.parse::<u64>().ok()?;
            Some((tick, String::from_utf8_lossy(bytes).trim_end().to_owned()))
        })
        .collect();
    found.sort();
    found
}

fn text(value: &Value, at: &str) -> String {
    value
        .pointer(at)
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
        .unwrap_or_else(|| panic!("harness.json's checker has no {at}"))
}

/// Waits until `count` ticks are owed by the schedule and the clock and the publication point holds a checkpoint for
/// each owed tick, with its opening, and takes what it holds as the checker's own copies, with the history from the log's
/// copy taken after them, so the history covers what they commit to. The newest owed tick is the clock's, not the
/// copies': it is what a checkpoint withheld at the tail is missing against.
fn received(deployment: &Deployment, count: usize) -> Kept {
    let until = Instant::now() + Duration::from_secs(120);
    let checker = &deployment.file["checker"];
    let first = epoch_seconds(&text(checker, "/first"));
    let every: i64 = text(checker, "/every_seconds")
        .parse()
        .expect("the schedule's period");
    loop {
        let now = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("the clock")
                .as_secs(),
        )
        .expect("the clock");
        let owed = owed_at(first, every, now);
        let publication = deployment.publication();
        let checkpoints = published(&publication, "checkpoints");
        let openings = published(&publication, "openings");
        let held_owed = owed.is_some_and(|owed| {
            checkpoints.iter().any(|(tick, _)| *tick == owed) && openings.len() >= checkpoints.len()
        });
        if let (true, Some(owed)) = (held_owed, owed)
            && checkpoints.len() >= count
        {
            let dir = std::env::temp_dir().join(format!(
                "rutent-checker-{}-{}",
                std::process::id(),
                checkpoints.len()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("the checker's directory");
            let history = std::fs::read(text(checker, "/history")).expect("the log's copy");
            std::fs::write(dir.join("history.jsonl"), history).expect("the history");
            let from = checkpoints.first().map(|(t, _)| *t).expect("one");
            return Kept {
                dir,
                checkpoints,
                openings,
                now: rfc3339(now),
                owed,
                from,
            };
        }
        assert!(
            Instant::now() < until,
            "the deployment published {} checkpoints in two minutes, none for the newest tick owed, or not {count}",
            checkpoints.len()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn lines(items: &[(u64, String)], skipping: Option<u64>) -> String {
    items
        .iter()
        .filter(|(tick, _)| Some(*tick) != skipping)
        .map(|(_, line)| format!("{line}\n"))
        .collect()
}

/// What the operator withheld from the checker, if anything: a tick's checkpoint, or a tick's opening.
#[derive(Clone, Copy)]
enum Withheld {
    Nothing,
    Checkpoint(u64),
    Opening(u64),
}

/// `audit-check` run as the checker runs it, over `kept` with `withheld` left out: its exit status and what it printed.
fn audit_check(deployment: &Deployment, kept: &Kept, withheld: Withheld) -> (Option<i32>, String) {
    let (checkpoint_out, opening_out) = match withheld {
        Withheld::Nothing => (None, None),
        Withheld::Checkpoint(tick) => (Some(tick), None),
        Withheld::Opening(tick) => (None, Some(tick)),
    };
    let checker = &deployment.file["checker"];
    let write = |name: &str, body: String| -> PathBuf {
        let path = kept.dir.join(name);
        std::fs::write(&path, body).expect("the checker's copy");
        path
    };
    let checkpoints = write(
        "checkpoints.jsonl",
        lines(&kept.checkpoints, checkpoint_out),
    );
    let openings = write("openings.jsonl", lines(&kept.openings, opening_out));
    let output = Command::new(text(checker, "/program"))
        .args(["--history"])
        .arg(kept.dir.join("history.jsonl"))
        .arg("--checkpoints")
        .arg(&checkpoints)
        .arg("--openings")
        .arg(&openings)
        .args(["--key", &text(checker, "/key")])
        .args(["--log", &text(checker, "/log")])
        .args(["--first", &text(checker, "/first")])
        .args(["--every", &text(checker, "/every_seconds")])
        .args(["--from", &kept.from.to_string()])
        .args(["--now", &kept.now])
        .output()
        .expect("audit-check runs");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

fn forget(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// The appointed checker runs `audit-check`, the release binary, over its own copies of the checkpoints the deployment
/// publishes and the log's copy off the core host, and finds the history holds against every checkpoint: the exit is 0
/// and nothing is missing. (A run without `--evidence` says the evidence was not read, so this shows what it checked.)
// verifies: REQ-AUD-10
#[test]
fn appointed_checker_runs_audit_check_on_the_published_checkpoints() {
    let deployment = Deployment::from_env();
    deployment.up();
    let kept = received(&deployment, 3);
    let (status, said) = audit_check(&deployment, &kept, Withheld::Nothing);
    forget(&kept.dir);
    assert_eq!(status, Some(0), "{said}");
    assert!(
        said.contains("the history holds against every checkpoint"),
        "{said}"
    );
    assert!(
        said.contains("the evidence was not read"),
        "a clean run without the evidence says what it did not check: {said}"
    );
}

/// A checkpoint the operator withheld from the checker shows as missing at the checker's next run (`OBL-8`): the same
/// copies with one tick's checkpoint left out, inside the range the checker holds, are found short, naming that tick, and
/// the exit is 1.
// verifies: REQ-AUD-10, OBL-8
#[test]
fn checkpoint_withheld_from_the_checker_shows_as_missing_at_its_next_run() {
    let deployment = Deployment::from_env();
    deployment.up();
    let kept = received(&deployment, 3);
    // Not the first or the newest owed: a tick between two the checker holds (the newest is the next drill's).
    let (middle, _) = kept.checkpoints[1].clone();
    let (status, said) = audit_check(&deployment, &kept, Withheld::Checkpoint(middle));
    forget(&kept.dir);
    assert_eq!(status, Some(1), "{said}");
    assert!(
        said.contains(&format!("Missing {{ from: {middle}, to: {middle} }}")),
        "{said}"
    );
    assert!(
        !said.contains("the history holds against every checkpoint"),
        "{said}"
    );
}

/// The newest checkpoint owed, withheld from the checker, shows as missing at its next run too (`OBL-8`): the operator
/// holds back the latest tick, so what the checker holds looks complete up to a shorter horizon. The checker's horizon
/// is the schedule's and the clock's, so the tick is owed and the exit is 1, naming it.
// verifies: REQ-AUD-10, OBL-8
#[test]
fn newest_checkpoint_withheld_from_the_checker_shows_as_missing_at_its_next_run() {
    let deployment = Deployment::from_env();
    deployment.up();
    let kept = received(&deployment, 3);
    let newest = kept.owed;
    let (status, said) = audit_check(&deployment, &kept, Withheld::Checkpoint(newest));
    forget(&kept.dir);
    assert_eq!(status, Some(1), "{said}");
    assert!(
        said.contains(&format!("Missing {{ from: {newest}, to: {newest} }}")),
        "{said}"
    );
    assert!(
        !said.contains("the history holds against every checkpoint"),
        "{said}"
    );
}

/// An opening the operator withheld from the checker shows at its next run too: a checkpoint held with no opening is
/// reported for its tick (`NoOpening`), and the exit is 1. The openings are kept apart at the publication point, and a
/// checker without one can not test the checkpoint against the history.
// verifies: REQ-AUD-10, OBL-8
#[test]
fn opening_withheld_from_the_checker_shows_as_a_checkpoint_with_no_opening() {
    let deployment = Deployment::from_env();
    deployment.up();
    let kept = received(&deployment, 3);
    let (middle, _) = kept.openings[1].clone();
    let (status, said) = audit_check(&deployment, &kept, Withheld::Opening(middle));
    forget(&kept.dir);
    assert_eq!(status, Some(1), "{said}");
    assert!(
        said.contains(&format!("NoOpening {{ tick: {middle} }}")),
        "{said}"
    );
    assert!(
        !said.contains("the history holds against every checkpoint"),
        "{said}"
    );
}
