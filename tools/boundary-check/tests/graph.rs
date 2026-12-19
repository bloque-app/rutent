//! The crate graph as cargo resolves it, the one the build uses: it keeps the log's handles inside the assembly.

use rutent_boundary_check::load;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Our crates and the crates of ours each depends on, with whether the edge is a dev-dependency.
type Edges = BTreeMap<String, BTreeSet<(String, bool)>>;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `cargo metadata --no-deps` of the workspace, as JSON.
fn metadata_json() -> serde_json::Value {
    let out = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()))
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(root().join("Cargo.toml"))
        .output()
        .expect("cargo runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("cargo metadata is JSON")
}

/// The workspace members' edges between our crates, read from `cargo metadata`: every table, renames and target
/// tables included, by the package each edge names.
fn metadata() -> Edges {
    let json = metadata_json();
    let members: BTreeSet<&str> = json["workspace_members"]
        .as_array()
        .expect("workspace members")
        .iter()
        .map(|m| m.as_str().expect("a member id"))
        .collect();
    let mut edges = Edges::new();
    for package in json["packages"].as_array().expect("packages") {
        if !members.contains(package["id"].as_str().expect("a package id")) {
            continue;
        }
        let name = package["name"].as_str().expect("a package name");
        let deps = edges.entry(name.to_string()).or_default();
        for dep in package["dependencies"].as_array().expect("dependencies") {
            let dep_name = dep["name"].as_str().expect("a dependency name");
            if dep_name.starts_with("rutent-") {
                deps.insert((dep_name.to_string(), dep["kind"] == "dev"));
            }
        }
    }
    edges
}

/// Every crate of ours `krate` reaches through edges of any kind.
fn reaches(edges: &Edges, krate: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut next = vec![krate.to_string()];
    while let Some(k) = next.pop() {
        for (dep, _) in edges.get(&k).into_iter().flatten() {
            if seen.insert(dep.clone()) {
                next.push(dep.clone());
            }
        }
    }
    seen
}

const CORE: [&str; 3] = ["rutent-core-orch", "rutent-core-authz", "rutent-core-audit"];
const SCENARIOS: &str = "rutent-scenarios";
const CORE_HOST: &str = rutent_boundary_check::CORE_HOST;

/// The manifest check reads the same graph cargo does, edge for edge.
// verifies: DEC-2
#[test]
fn the_manifest_graph_is_the_graph_cargo_resolves() {
    let from_manifests: Edges = load(&root())
        .expect("workspace manifests are readable")
        .into_iter()
        .map(|(k, deps)| (k, deps.into_iter().map(|d| (d.name, d.dev)).collect()))
        .collect();
    assert_eq!(from_manifests, metadata());
}

/// `CMP-CORE-AUDIT` builds the log, and with it both its handles; `CMP-CORE-AUTHZ` holds policy's. No part of Core,
/// nor anything but the two assemblies, the scenarios' and production's core host (`T-030-01`), reaches either crate,
/// directly or through another, so an assembly alone hands out the handles, and policy's only to the policy engine.
/// Neither assembly reaches the other, and nothing reaches either.
// verifies: DEC-2, REQ-AUZ-1
#[test]
fn only_the_assembly_reaches_the_log_and_the_policy_engine() {
    let edges = metadata();
    for krate in CORE {
        let reached = reaches(&edges, krate);
        for other in CORE.iter().chain([&SCENARIOS]).filter(|&&o| o != krate) {
            assert!(!reached.contains(*other), "{krate} reaches {other}");
        }
    }
    for minted in ["rutent-core-audit", "rutent-core-authz"] {
        let reaching: Vec<&String> = edges
            .keys()
            .filter(|k| reaches(&edges, k).contains(minted))
            .collect();
        assert_eq!(
            reaching,
            vec![CORE_HOST, SCENARIOS],
            "the crates that reach {minted}"
        );
    }
    for assembly in [SCENARIOS, CORE_HOST] {
        assert!(
            edges.keys().all(|k| !reaches(&edges, k).contains(assembly)),
            "nothing reaches {assembly}"
        );
    }
}

/// The production assembly's build, as cargo resolves it for the core host alone (`cargo tree -p rutent-core-host`,
/// its normal and build edges): no test-only crate of ours is in it, and no crate of ours in it has a test-only
/// feature on (`T-030-01`, `REQ-OPS-4`). The manifest check holds the spellings; this holds what cargo builds. A build
/// of the whole workspace unifies the scenario assembly's features into the same libraries, so the release binary is
/// built from its own package alone.
// verifies: REQ-OPS-4, DEC-2
#[test]
fn core_hosts_build_as_cargo_resolves_it_holds_nothing_test_only() {
    let out = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()))
        .args([
            "tree",
            "--locked",
            "-p",
            CORE_HOST,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}|{f}",
            "--manifest-path",
        ])
        .arg(root().join("Cargo.toml"))
        .output()
        .expect("cargo runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree = String::from_utf8(out.stdout).expect("cargo tree is text");
    let mut ours = BTreeSet::new();
    for line in tree.lines() {
        let (package, features) = line.split_once('|').unwrap_or((line, ""));
        // A package cargo printed before is marked ` (*)`, after its features.
        let features = features.trim_end_matches(" (*)");
        let name = package.split_whitespace().next().unwrap_or_default();
        if !name.starts_with("rutent-") {
            continue;
        }
        ours.insert(name.to_owned());
        assert!(
            !rutent_boundary_check::is_test_only_crate(name),
            "{name} is in the core host's build"
        );
        for (krate, feature) in rutent_boundary_check::PRODUCTION_TEST_ONLY_FEATURES {
            assert!(
                !(name == krate && features.split(',').any(|f| f == feature)),
                "{krate}/{feature} is on in the core host's build"
            );
        }
    }
    assert!(
        ours.contains(CORE_HOST) && ours.contains("rutent-core-orch"),
        "{tree}"
    );
}

/// The provider system's library, as cargo resolves its targets, is the one its admitted paths are read from: one
/// library target, at `components/prov/src/lib.rs`, and no build script (#348's L9, #353's review, Medium 1). The source
/// lint refuses each spelling that moves it; this holds what cargo makes of the manifest, whatever the spelling.
// verifies: DEC-28, DEC-2
#[test]
fn providers_library_is_its_own_root_and_it_has_no_build_script_as_cargo_reads_it() {
    let json = metadata_json();
    let prov = json["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|p| p["name"] == "rutent-prov")
        .expect("the provider system is a member");
    let targets = prov["targets"].as_array().expect("targets");
    let kinds = |t: &serde_json::Value| -> Vec<String> {
        t["kind"]
            .as_array()
            .expect("kinds")
            .iter()
            .map(|k| k.as_str().expect("a kind").to_string())
            .collect()
    };
    let libraries: Vec<&serde_json::Value> = targets
        .iter()
        .filter(|t| kinds(t).iter().any(|k| k.contains("lib")))
        .collect();
    assert_eq!(libraries.len(), 1, "one library target: {libraries:?}");
    let at = Path::new(libraries[0]["src_path"].as_str().expect("its root"))
        .canonicalize()
        .expect("its root exists");
    let expected = root()
        .join("components/prov/src/lib.rs")
        .canonicalize()
        .expect("prov's crate root");
    assert_eq!(at, expected);
    assert!(
        targets
            .iter()
            .all(|t| !kinds(t).iter().any(|k| k == "custom-build")),
        "no build script"
    );
}

/// Nothing of ours reaches the reader host but the scenario assembly's tests, as a dev-dependency, as cargo resolves
/// the graph (`DEC-28`, `T-024-25`): a manifest spelling can't turn the build's edge into a test's.
// verifies: DEC-28, DEC-2
#[test]
fn only_the_assemblys_tests_reach_the_reader_host_as_cargo_resolves_it() {
    let edges = metadata();
    let on_host: Vec<(&str, bool)> = edges
        .iter()
        .flat_map(|(krate, deps)| {
            deps.iter()
                .filter(|(dep, _)| dep == "rutent-reader-host")
                .map(move |(_, dev)| (krate.as_str(), *dev))
        })
        .collect();
    assert_eq!(on_host, vec![(SCENARIOS, true)]);
}
