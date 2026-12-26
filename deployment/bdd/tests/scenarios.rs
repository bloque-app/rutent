//! `M3`'s scenarios against the deployment (`T-032-02`, `DEC-18`): each runs through the deployment's transport, not
//! the scenario assembly, and keeps its `verifies:` tags. `F-032`'s notes list each `M3` scenario taken up, the test
//! it runs as here, and each one not run yet, with its reason. Runs against a deployment that is up
//! (`RUTENT_STANDALONE`), and fails without one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rutent_deployment_bdd::{Deployment, fresh};
use serde_json::{Value, json};

/// The operator grants, or revokes, the regulator's read of the trail under `permission`: Core's answer.
fn change_the_read(deployment: &Deployment, call: &str, permission: &str) -> Value {
    let regulator = deployment.caller("regulator");
    let answer = deployment.call(
        "operator",
        call,
        &json!({
            "role": "operator",
            "permission": permission,
            "grantee": {
                "party": "regulator-party", "acts": regulator.login, "role": "regulator", "kind": "person",
            },
            "scope": { "kind": "trail" },
        }),
    );
    assert!(answer.answered, "{call}: {} {}", answer.body, answer.said);
    answer.body
}

/// The regulator's read of the trail under `permission`, or naming none: Core's answer.
fn read(deployment: &Deployment, permission: Option<&str>) -> Value {
    let answer = deployment.call(
        "regulator",
        "read_trail",
        &json!({ "role": "regulator", "permission": permission }),
    );
    assert!(
        answer.answered,
        "read_trail: {} {}",
        answer.body, answer.said
    );
    answer.body
}

/// The read checks among `entries`: each one's check and its outcome.
fn read_checks(entries: &[Value]) -> Vec<(Value, Value)> {
    entries
        .iter()
        .map(|e| &e["entry"])
        .filter(|e| e["what"]["call"] == "check_read")
        .map(|e| (e["what"]["check"].clone(), e["outcome"].clone()))
        .collect()
}

/// A regulator's read of the trail on the deployment (`M3`'s scenario of the same name, `T-020-55` (3)): the
/// operator's login grants the regulator the trail, and the regulator, naming that permission, is handed it. Policy
/// recorded the read before anything was handed: the trail ends with that record, the read's own receipt, and a second
/// read is handed the first's trail and its own record alone. The check names who read, by which permission, and what.
// verifies: REQ-AUD-12
#[test]
fn regulator_holding_the_read_permission_is_handed_the_trail_and_the_read_is_recorded_on_the_deployment()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let permission = format!("perm-{}", fresh());
    assert!(
        change_the_read(&deployment, "grant_permission", &permission)["done"].is_object(),
        "granted"
    );

    let first = read(&deployment, Some(&permission));
    let entries = first["done"]["entries"]
        .as_array()
        .expect("handed the trail");
    let last = entries.last().expect("the read's own record");
    assert_eq!(
        last["receipt"], first["done"]["read"],
        "the trail ends with the read's receipt"
    );
    let (check, outcome) = read_checks(std::slice::from_ref(last))
        .pop()
        .expect("a read check");
    assert_eq!(outcome["status"], "permitted");
    assert_eq!(
        check["reader"]["acts"],
        deployment.caller("regulator").login.as_str(),
        "who read"
    );
    assert_eq!(
        check["permission"],
        permission.as_str(),
        "by which permission"
    );
    assert_eq!(check["reads"], json!({ "kind": "trail" }), "what");

    let second = read(&deployment, Some(&permission));
    let again = second["done"]["entries"]
        .as_array()
        .expect("handed the trail");
    assert_eq!(
        again.len(),
        entries.len() + 1,
        "the second read's record alone follows"
    );
    assert_eq!(
        again[..entries.len()],
        entries[..],
        "the first read's trail, entry by entry"
    );
}

/// A read of the trail on the deployment that policy doesn't allow hands over nothing of it (`M3`'s scenario of the
/// same name, `T-020-55` (3)): the regulator naming no permission, naming one never granted, and naming its grant once
/// the operator revoked it. Each is told the same, `withheld`, with nothing of the trail, and each refusal is recorded:
/// a read under a grant in force afterwards holds the three refused checks.
// verifies: REQ-AUD-12, REQ-AUZ-7
#[test]
fn caller_without_the_read_permission_is_handed_nothing_of_the_trail_on_the_deployment() {
    let deployment = Deployment::from_env();
    deployment.up();
    let granted = format!("perm-{}", fresh());
    let never = format!("perm-{}", fresh());

    let withheld = |permission: Option<&str>| {
        let answer = read(&deployment, permission);
        assert_eq!(answer, json!({ "withheld": {} }), "by {permission:?}");
    };
    withheld(None);
    withheld(Some(&never));
    assert!(change_the_read(&deployment, "grant_permission", &granted)["done"].is_object());
    assert!(change_the_read(&deployment, "revoke_permission", &granted)["done"].is_object());
    withheld(Some(&granted));

    let in_force = deployment.grant_the_trail();
    let trail = deployment.read_the_trail(&in_force);
    let checks = read_checks(&trail);
    let refused: Vec<Value> = checks
        .iter()
        .filter(|(_, outcome)| outcome["status"] == "refused")
        .map(|(check, _)| check["permission"].clone())
        .collect();
    assert!(
        refused.ends_with(&[Value::Null, json!(never), json!(granted)]),
        "each refusal recorded, in turn: {refused:?}"
    );
}

/// Policy's register of read permissions across a restart on the deployment (`M3`'s scenario
/// `read_grant_revoked_and_granted_again_before_core_reopens_is_held_through_the_assembly`, `T-021-17`): the operator's
/// login grants the regulator the trail, revokes it and grants it again under a fresh id; the core host is killed and
/// started again, and the reopened policy, its register rebuilt from the log, holds the first grant revoked and the
/// second in force, and never grants the revoked id again.
// verifies: REQ-AUZ-6, NFR-6
#[test]
fn read_grant_revoked_and_granted_again_before_core_reopens_is_held_on_the_deployment() {
    let deployment = Deployment::from_env();
    deployment.up();
    let first = format!("perm-{}", fresh());
    let second = format!("perm-{}", fresh());
    assert!(change_the_read(&deployment, "grant_permission", &first)["done"].is_object());
    assert!(change_the_read(&deployment, "revoke_permission", &first)["done"].is_object());
    assert!(change_the_read(&deployment, "grant_permission", &second)["done"].is_object());

    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    deployment.controlled("restart", &["core-host"]);

    assert_eq!(
        read(&deployment, Some(&first)),
        json!({ "withheld": {} }),
        "the revoked grant"
    );
    assert!(
        read(&deployment, Some(&second))["done"]["entries"].is_array(),
        "the grant in force"
    );
    let reused = change_the_read(&deployment, "grant_permission", &first);
    assert!(
        reused["not_done"].is_string(),
        "a revoked id is never granted again: {reused}"
    );
}

/// The repository's root, from this crate's.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The `verifies:` tags of test `name` in `file`: the tag line above its `#[test]`.
fn tags_of(file: &Path, name: &str) -> BTreeSet<String> {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.trim_start().starts_with(&format!("fn {name}(")))
        .unwrap_or_else(|| panic!("no test {name} in {}", file.display()));
    lines[..at]
        .iter()
        .rev()
        .take(4)
        .find_map(|l| l.trim_start().strip_prefix("// verifies:"))
        .unwrap_or_else(|| panic!("{name} in {} has no verifies: line", file.display()))
        .split(',')
        .map(|t| t.trim().to_owned())
        .collect()
}

/// `M3`'s scenario files, each with how many scenarios it holds: one for each `#[test]` line.
fn scenario_files() -> BTreeMap<String, usize> {
    std::fs::read_dir(repository().join("conformance/scenarios/tests"))
        .expect("M3's scenarios")
        .filter_map(|f| f.ok().map(|f| f.path()))
        .filter(|f| f.extension().is_some_and(|e| e == "rs"))
        .map(|f| {
            let text =
                std::fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            let tests = text.lines().filter(|l| l.trim() == "#[test]").count();
            let name = f
                .file_name()
                .expect("a file")
                .to_string_lossy()
                .into_owned();
            (name, tests)
        })
        .collect()
}

/// `M3`'s scenario suite on the deployment (`DEC-18`): each scenario `F-032`'s notes list as run here has its test in
/// this crate, run through the deployment's transport, with the `verifies:` tags of the `M3` scenario it stands for;
/// each one not run yet names its reason. The notes' table by file lists every one of `M3`'s scenario files, a row for
/// each thing its scenarios need, the rows together holding as many scenarios as the file does, and why they don't run
/// yet; a file whose scenarios are partly internal names its internal ones (`T-032-05`). It runs only where a
/// deployment is up, with the suite it lists.
// verifies: DEC-18
#[test]
fn scenario_suite_runs_against_the_deployment_through_its_transport() {
    let deployment = Deployment::from_env();
    deployment.up();
    the_notes_table_matches_the_tree();
}

/// The notes' table against the scenarios' tree, with no deployment: the main `ci` job runs it on every pull request
/// (`deployment.yml` runs only on the paths that change a deployment), so a table the tree has left behind fails
/// there and not on `m4` afterwards.
// verifies: DEC-18
#[test]
fn the_notes_table_matches_the_scenarios_tree() {
    the_notes_table_matches_the_tree();
}

fn the_notes_table_matches_the_tree() {
    let notes = repository().join("features/F-032-verification-evidence/notes.md");
    let text =
        std::fs::read_to_string(&notes).unwrap_or_else(|e| panic!("{}: {e}", notes.display()));
    let mut run = 0;
    // The scenarios' table: a scenario, its file, and the test it runs as here or why it doesn't run yet.
    let rows = text.lines().filter(|l| l.starts_with("| `")).map(|row| {
        row.split('|')
            .map(|c| c.trim().trim_matches('`'))
            .collect::<Vec<_>>()
    });
    for cells in rows.filter(|c| c.len() > 4 && c[2].ends_with(".rs")) {
        let (scenario, file, here) = (cells[1], cells[2], cells[3]);
        let theirs = tags_of(
            &repository().join("conformance/scenarios/tests").join(file),
            scenario,
        );
        if here.starts_with("not run") {
            assert!(here.len() > "not run: ".len(), "{scenario} names no reason");
            continue;
        }
        let ours = std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"))
            .expect("the tests")
            .filter_map(|f| f.ok().map(|f| f.path()))
            .find(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains(&format!("fn {here}("))))
            .unwrap_or_else(|| panic!("no test {here} on the deployment for {scenario}"));
        assert_eq!(
            tags_of(&ours, here),
            theirs,
            "{here} keeps {scenario}'s tags"
        );
        run += 1;
    }
    assert!(run > 0, "the notes list no scenario run on the deployment");

    // The table by file and need: a file, how many of its scenarios need what, and why they don't run yet. A file
    // whose scenarios need different things has a row for each.
    let mut needed: BTreeMap<(String, String), usize> = BTreeMap::new();
    for cells in text
        .lines()
        .filter(|l| l.starts_with("| `"))
        .map(|row| {
            row.split('|')
                .map(|c| c.trim().trim_matches('`'))
                .collect::<Vec<_>>()
        })
        .filter(|c| c.len() > 5 && c[1].ends_with(".rs"))
    {
        let (file, count, needs, why) = (cells[1], cells[2], cells[3], cells[4]);
        let count: usize = count
            .parse()
            .unwrap_or_else(|_| panic!("{file}: {count} is no count"));
        assert!(
            ["order", "sim", "internal"].contains(&needs),
            "{file} needs {needs}"
        );
        assert!(!why.is_empty(), "{file} names no reason");
        assert!(
            needed
                .insert((file.to_owned(), needs.to_owned()), count)
                .is_none(),
            "{file} listed twice as needing {needs}"
        );
    }
    let mut listed: BTreeMap<String, usize> = BTreeMap::new();
    for ((file, _), count) in &needed {
        *listed.entry(file.clone()).or_default() += count;
    }
    assert_eq!(
        listed,
        scenario_files(),
        "the notes' table by file lists each of M3's scenario files, its rows together holding as many scenarios as it does"
    );

    // The internal scenarios of a file that also has another row, each named, as a file and its scenarios.
    let mut named: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in text.lines().filter(|l| l.starts_with("- `")) {
        let mut quoted = line.split('`').skip(1).step_by(2);
        let Some(file) = quoted.next().filter(|f| f.ends_with(".rs")) else {
            continue;
        };
        let source =
            std::fs::read_to_string(repository().join("conformance/scenarios/tests").join(file))
                .unwrap_or_else(|e| panic!("{file}: {e}"));
        for scenario in quoted {
            assert!(
                source.contains(&format!("fn {scenario}(")),
                "{file} has no scenario {scenario}"
            );
            assert!(
                named
                    .entry(file.to_owned())
                    .or_default()
                    .insert(scenario.to_owned()),
                "{file}'s {scenario} named twice"
            );
        }
    }
    let split: BTreeMap<String, usize> = needed
        .iter()
        .filter(|((file, needs), _)| {
            needs == "internal" && needed.keys().any(|(f, n)| f == file && n != "internal")
        })
        .map(|((file, _), count)| (file.clone(), *count))
        .collect();
    assert_eq!(
        named
            .iter()
            .map(|(file, scenarios)| (file.clone(), scenarios.len()))
            .collect::<BTreeMap<_, _>>(),
        split,
        "each file with internal scenarios and others names its internal ones, as many as its row counts"
    );
}
