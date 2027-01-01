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
            let builds = code.matches("StatedKind::Stated").count()
                + code.matches("\"kind\": \"stated\"").count();
            if builds == 0 {
                continue;
            }
            let name = file
                .strip_prefix(&components)
                .expect("under components")
                .to_string_lossy()
                .into_owned();
            if name != LISTING && code.matches("statable_shape(").count() < builds {
                unruled.push(name.clone());
            }
            found.insert(name, builds);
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
