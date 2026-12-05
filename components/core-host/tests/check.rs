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
