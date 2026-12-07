//! The appointed checker on the deployment (`T-033-06`, `REQ-AUD-10`, `OBL-4`, `OBL-8`): the checker runs `audit-check`,
//! the release binary, over its own copies of what the deployment publishes and the log's copy off the core host, and a
//! checkpoint withheld from it shows as missing at its next run. The checker is handed what `audit-check` needs and no
//! secret (`harness.json`'s `checker`); the appointment's own record is a later pull request's, and so is the customer's
//! reading of it. Fails without a deployment.
//!
//! The deployment publishes a checkpoint every `CHECKPOINT_EVERY_SECONDS` of the standalone settings (five seconds), so
//! three take fifteen seconds and a runner's slowness a little more: the wait for them is two minutes, and a timeout
//! here reads as timing, the host not publishing, not as a finding of the checker's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;
use serde_json::Value;

/// What the checker keeps: its own copies of the checkpoints and openings as it received them, the history it took from
/// the log's copy, and the arguments the schedule and the keys fix.
struct Kept {
    dir: PathBuf,
    checkpoints: Vec<(u64, String)>,
    openings: Vec<(u64, String)>,
    through: u64,
    from: u64,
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

/// Waits until the publication point holds `count` checkpoints, each with its opening, and takes them as the checker's
/// own copies, with the history from the log's copy taken after them, so the history covers what they commit to.
fn received(deployment: &Deployment, count: usize) -> Kept {
    let until = Instant::now() + Duration::from_secs(120);
    let checker = &deployment.file["checker"];
    loop {
        let publication = deployment.publication();
        let checkpoints = published(&publication, "checkpoints");
        let openings = published(&publication, "openings");
        if checkpoints.len() >= count && openings.len() >= checkpoints.len() {
            let dir = std::env::temp_dir().join(format!(
                "rutent-checker-{}-{}",
                std::process::id(),
                checkpoints.len()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("the checker's directory");
            let history = std::fs::read(text(checker, "/history")).expect("the log's copy");
            std::fs::write(dir.join("history.jsonl"), history).expect("the history");
            let through = checkpoints.last().map(|(t, _)| *t).expect("one");
            let from = checkpoints.first().map(|(t, _)| *t).expect("one");
            return Kept {
                dir,
                checkpoints,
                openings,
                through,
                from,
            };
        }
        assert!(
            Instant::now() < until,
            "the deployment published {} checkpoints in two minutes, not {count}",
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
        .args(["--through", &kept.through.to_string()])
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
/// copies with one tick's checkpoint left out are found short, naming that tick, and the exit is 1.
// verifies: REQ-AUD-10, OBL-8
#[test]
fn checkpoint_withheld_from_the_checker_shows_as_missing_at_its_next_run() {
    let deployment = Deployment::from_env();
    deployment.up();
    let kept = received(&deployment, 3);
    // Not the first or the last published: a tick between two the checker holds.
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
