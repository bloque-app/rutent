//! `rutent-core-host check SETTINGS`: the settings read and held to what the host holds them to before it touches
//! anything, and nothing else touched.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use support::Deployment;

/// Every path under `dir`, depth first.
fn tree(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(&at).expect("the directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path.clone());
            }
            found.insert(path);
        }
    }
    found
}

/// `check` run on `settings`, written to `deployment`'s directory: its exit and what it said, and the directory's paths
/// before and after.
fn checked(
    deployment: &Deployment,
    settings: &Value,
) -> (Output, BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
    let path = deployment.dir.join("checked.json");
    std::fs::write(&path, settings.to_string()).expect("the settings file");
    let before = tree(&deployment.dir);
    let out = Command::new(env!("CARGO_BIN_EXE_rutent-core-host"))
        .arg("check")
        .arg(&path)
        .output()
        .expect("the core host runs");
    (out, before, tree(&deployment.dir))
}

/// The test deployment's settings pass `check`, which exits 0; a copy missing a required section, and one whose
/// registers name a permission the register doesn't know, each exit 1, naming why. None of the three writes anything:
/// the deployment's directory holds the same paths after each as before.
// verifies: REQ-OPS-4
#[test]
fn check_refuses_settings_missing_a_required_section_and_writes_nothing() {
    let deployment = Deployment::new("check");

    let (out, before, after) = checked(&deployment, &deployment.settings);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(before, after, "check wrote nothing");

    // `backup` and `cold_sweep` too, since a deployment without backups would lose every order to a restore and raise
    // no signal, and one without a sweep would grow its replicas without bound (`T-030-06`, the row reviews of #405,
    // M2, and #406, L3).
    for section in ["releases", "backup", "cold_sweep"] {
        let mut missing = deployment.settings.clone();
        missing
            .as_object_mut()
            .expect("an object")
            .remove(section)
            .expect("the section");
        let (out, before, after) = checked(&deployment, &missing);
        assert_eq!(out.status.code(), Some(1));
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains(&format!("missing field `{section}`")),
            "{said}"
        );
        assert_eq!(before, after, "check wrote nothing");
    }

    let mut unknown = deployment.settings.clone();
    unknown["registers"]["permissions"]
        .as_array_mut()
        .expect("the permissions")
        .push(serde_json::json!({ "acts": "operator-login", "permission": "revoke_everything" }));
    let (out, before, after) = checked(&deployment, &unknown);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("revoke_everything"), "{said}");
    assert_eq!(before, after, "check wrote nothing");
}

/// Settings that fail open are refused (`P-M1`, `C-M5`): a production deployment's providers each run in a cgroup of
/// their own, and outside a development deployment the settings name the deployments this one is held apart from. A
/// file that says nothing of its kind is held as production's.
// verifies: REQ-PRT-1
#[test]
fn check_refuses_settings_that_would_fail_open() {
    let deployment = Deployment::new("fails-open");
    let delegated = serde_json::json!({ "root": "/sys/fs/cgroup/rutent" });
    let apart = serde_json::json!([{ "name": "rutent-other", "keys": [] }]);
    let said = |settings: &Value| {
        let (out, ..) = checked(&deployment, settings);
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let with = |kind: Option<&str>, cgroup: &Value, apart_from: &Value| {
        let mut settings = deployment.settings.clone();
        match kind {
            Some(kind) => settings["deployment"]["kind"] = serde_json::json!(kind),
            None => {
                settings["deployment"]
                    .as_object_mut()
                    .expect("an object")
                    .remove("kind");
            }
        }
        settings["platform"]["cgroup"] = cgroup.clone();
        settings["deployment"]["apart_from"] = apart_from.clone();
        settings
    };
    let none = serde_json::json!("none");
    let nothing = serde_json::json!([]);

    // The development run the test deployment's settings are: no cgroup, nothing to keep apart from.
    assert_eq!(said(&with(Some("development"), &none, &nothing)).0, Some(0));
    // A test deployment: no cgroup is its own choice, but it names production.
    assert_eq!(said(&with(Some("test"), &none, &apart)).0, Some(0));
    let (code, why) = said(&with(Some("test"), &delegated, &nothing));
    assert_eq!(code, Some(1), "{why}");
    assert!(why.contains("deployment.apart_from"), "{why}");
    // Production: a delegated subtree, and the test deployment named.
    assert_eq!(
        said(&with(Some("production"), &delegated, &apart)).0,
        Some(0)
    );
    let (code, why) = said(&with(Some("production"), &none, &apart));
    assert_eq!(code, Some(1), "{why}");
    assert!(why.contains("cgroup"), "{why}");
    let (code, why) = said(&with(Some("production"), &delegated, &nothing));
    assert_eq!(code, Some(1), "{why}");
    assert!(why.contains("deployment.apart_from"), "{why}");
    // A file that omits its kind is held as production's, never as the loosest.
    let (code, why) = said(&with(None, &none, &apart));
    assert_eq!(code, Some(1), "{why}");
    assert!(why.contains("cgroup"), "{why}");
    let (code, why) = said(&with(None, &delegated, &nothing));
    assert_eq!(code, Some(1), "{why}");
    assert!(why.contains("deployment.apart_from"), "{why}");
    // A kind the host doesn't know is refused, not read as a default.
    let (code, why) = said(&with(Some("staging"), &delegated, &apart));
    assert_eq!(code, Some(1), "{why}");
    assert!(why.contains("staging"), "{why}");
}

/// A production deployment refuses the test profile (`B-M-PROF-1`): `platform.profile: "test"` gives the egress layer a
/// name map and an extra CA, so one setting in a production file would turn the test powers on. The profile is the file's
/// own word, so it is held to the deployment's kind: a test profile is for a development or test deployment alone.
// verifies: REQ-PRT-1
#[test]
fn check_refuses_the_test_profile_in_a_production_deployment() {
    let deployment = Deployment::new("profile-in-production");
    let delegated = serde_json::json!({ "root": "/sys/fs/cgroup/rutent" });
    let apart = serde_json::json!([{ "name": "rutent-other", "keys": [] }]);
    let mut settings = deployment.settings.clone();
    settings["platform"]["cgroup"] = delegated;
    settings["deployment"]["apart_from"] = apart;
    settings["platform"]["profile"] = serde_json::json!("test");
    for (kind, ok) in [("development", true), ("test", true), ("production", false)] {
        settings["deployment"]["kind"] = serde_json::json!(kind);
        let (out, ..) = checked(&deployment, &settings);
        let why = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.success(), ok, "{kind}: {why}");
        if !ok {
            assert!(why.contains("test profile"), "{why}");
        }
    }
    // The production profile in a production deployment is the one that starts.
    settings["platform"]["profile"] = serde_json::json!("production");
    let (out, ..) = checked(&deployment, &settings);
    assert!(out.status.success());
}

/// A production deployment never runs its upgrades `at_once`: `platform.staging` is the file's own word, and `at_once`
/// puts an accepted upgrade in force the moment it starts, with none of the staged release's share, window or answered
/// operations. It is held to the deployment's kind: `at_once` is for a development or a test deployment alone.
// verifies: REQ-PRT-1
#[test]
fn check_refuses_at_once_staging_in_a_production_deployment() {
    let deployment = Deployment::new("at-once-in-production");
    let mut settings = deployment.settings.clone();
    settings["platform"]["cgroup"] = serde_json::json!({ "root": "/sys/fs/cgroup/rutent" });
    settings["deployment"]["apart_from"] =
        serde_json::json!([{ "name": "rutent-other", "keys": [] }]);
    let staged = settings["platform"]["staging"].clone();
    for (kind, staging, ok) in [
        ("production", serde_json::json!("at_once"), false),
        ("production", staged.clone(), true),
        ("test", serde_json::json!("at_once"), true),
        ("development", serde_json::json!("at_once"), true),
    ] {
        settings["deployment"]["kind"] = serde_json::json!(kind);
        settings["platform"]["staging"] = staging.clone();
        let (out, ..) = checked(&deployment, &settings);
        let why = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.success(), ok, "{kind} {staging}: {why}");
        if !ok {
            assert!(why.contains("platform.staging"), "{why}");
        }
    }
}

/// A production deployment keeps its providers' state in a production set: `platform.state.profile` is the file's own
/// word, as the host's profile is, and a `standalone` or `test` set allows a journal alone, which is no majority. So it is
/// held to the deployment's kind too.
// verifies: REQ-PRT-1
#[test]
fn check_refuses_a_state_set_not_labelled_production_in_a_production_deployment() {
    let deployment = Deployment::new("state-in-production");
    let mut settings = deployment.settings.clone();
    settings["platform"]["cgroup"] = serde_json::json!({ "root": "/sys/fs/cgroup/rutent" });
    settings["deployment"]["apart_from"] =
        serde_json::json!([{ "name": "rutent-other", "keys": [] }]);
    let journal = deployment.dir.join("state");
    for profile in ["test", "standalone"] {
        settings["platform"]["state"] = serde_json::json!({
            "profile": profile,
            "journal": journal.join("journal"),
            "replicas": [],
            "copy": "core-1",
        });
        for (kind, ok) in [("development", true), ("test", true), ("production", false)] {
            settings["deployment"]["kind"] = serde_json::json!(kind);
            let (out, ..) = checked(&deployment, &settings);
            let why = String::from_utf8_lossy(&out.stderr).into_owned();
            assert_eq!(out.status.success(), ok, "{profile} in {kind}: {why}");
            if !ok {
                assert!(why.contains("platform.state.profile"), "{why}");
            }
        }
    }
}
