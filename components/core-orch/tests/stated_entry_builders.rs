//! Only `settings::listing::advertise` may state an advertisement: the log's key register joins any stated entry of
//! that shape, whichever path wrote it. The entry's types are public in `contracts`, so the compiler can't hold this;
//! this test reads the sources instead. Every place that builds a stated entry outside tests is listed here, and each
//! one asks `rutent_prov::statable_shape` for its shape.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Each source that builds a stated entry, under `components/`, with how many it builds.
const BUILDERS: &[(&str, usize)] = &[
    ("core-audit/src/statements/mod.rs", 1),
    ("core-host/src/host.rs", 1),
    ("core-orch/src/arrival/journal.rs", 1),
    ("core-orch/src/reversal/journal.rs", 1),
    ("core-orch/src/rounds/journal.rs", 1),
    ("core-orch/src/segments/journal.rs", 1),
    ("core-orch/src/settings/listing.rs", 1),
    ("core-orch/src/snapshot/statements.rs", 1),
];

/// What a build of a stated entry reads as.
const BUILDS: [&str; 2] = ["StatedKind::Stated", "\"kind\": \"stated\""];

/// Whether the function that builds the entry at `at` asks for the rule before it builds it: each build on its own, so
/// one function's call doesn't stand for another's.
fn asks_first(code: &str, at: usize) -> bool {
    let before = &code[..at];
    let mut start = 0;
    let mut offset = 0;
    for line in before.split_inclusive('\n') {
        let head = line.trim_start();
        if ["fn ", "pub fn ", "pub(crate) fn ", "pub(super) fn "]
            .iter()
            .any(|f| head.starts_with(f))
        {
            start = offset;
        }
        offset += line.len();
    }
    before[start..].contains("statable_shape(")
}

/// The one builder of an advertisement's entry.
const LISTING: &str = "core-orch/src/settings/listing.rs";

fn sources(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "tests") {
                sources(&path, into);
            }
        } else if path.extension().is_some_and(|e| e == "rs")
            && path.file_name().is_some_and(|n| n != "tests.rs")
        {
            into.push(path);
        }
    }
}

// verifies: REQ-AUD-2, REQ-ORD-1, INV-4
#[test]
fn every_builder_of_a_stated_entry_refuses_the_advertisements_shape() {
    let components = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = BTreeMap::new();
    let mut unruled = Vec::new();
    for package in ["core-audit", "core-host", "core-orch"] {
        let mut files = Vec::new();
        sources(&components.join(package).join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).expect("a source");
            let code = text
                .split("\n#[cfg(test)]\nmod ")
                .next()
                .unwrap_or_default();
            let builds: Vec<usize> = BUILDS
                .iter()
                .flat_map(|b| code.match_indices(b).map(|(at, _)| at))
                .collect();
            if builds.is_empty() {
                continue;
            }
            let name = file
                .strip_prefix(&components)
                .expect("under components")
                .to_string_lossy()
                .into_owned();
            if name != LISTING && !builds.iter().all(|at| asks_first(code, *at)) {
                unruled.push(name.clone());
            }
            found.insert(name, builds.len());
        }
    }
    let listed: BTreeMap<String, usize> = BUILDERS
        .iter()
        .map(|(name, builds)| ((*name).to_owned(), *builds))
        .collect();
    assert_eq!(found, listed, "a builder of a stated entry came or went");
    unruled.sort();
    assert!(unruled.is_empty(), "built without the rule: {unruled:?}");
}
