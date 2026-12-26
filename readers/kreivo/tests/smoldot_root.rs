//! The relay database as the pinned smoldot-light writes it and reads it back, with no network. smoldot-light drops a
//! database it can't decode without an error, and may change its format, so these start the real light client on the
//! compiled specs and hold it to reading what it wrote. They run with every change, a new smoldot revision included.

mod common;

use std::io::Write;
use std::time::{Duration, Instant};

use common::*;
use rutent_reader_kreivo::client::LightNode;
use rutent_reader_kreivo::link::Link;
use rutent_reader_kreivo::pins::{KREIVO_SPEC, KUSAMA_SPEC};
use rutent_reader_kreivo::platform::HostPlatform;
use rutent_reader_kreivo::startup::Node;
use rutent_reader_kreivo::state::{Discard, load};
use serde_json::Value;
use smoldot_light::platform::{LogLevel, PlatformRef};

/// The light client on the compiled specs, over a host that never answers: no connection is ever made.
fn light(relay_database: &str) -> LightNode {
    let link = Link::new(std::io::sink());
    let platform = HostPlatform::new(link, "rutent-reader-kreivo".to_owned(), "0.0.0".to_owned());
    LightNode::start(platform, KUSAMA_SPEC, KREIVO_SPEC, relay_database, "")
        .expect("the light client starts")
}

/// The relay database the client gives, asked until it gives one. How long it took is written past the test
/// harness's capture, so a slow answer shows in the run's log.
fn exported(node: &mut LightNode) -> Value {
    let from = Instant::now();
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        let said = node.relay_database();
        if let Ok(text) = &said
            && let Ok(value) = serde_json::from_str::<Value>(text)
            && value["chain"]["finalized_block_header"].is_string()
        {
            let _ = writeln!(
                std::io::stderr(),
                "a relay database after {:?}",
                from.elapsed()
            );
            return value;
        }
        assert!(Instant::now() < until, "no relay database: {said:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn finalised(database: &Value) -> Vec<u8> {
    let text = database["chain"]["finalized_block_header"]
        .as_str()
        .expect("a header");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn the_light_client_reads_back_the_relay_root_it_saved() {
    let mut compiled = light("");
    assert!(!compiled.took_saved_root());
    let mut database = exported(&mut compiled);
    drop(compiled);
    // A database it can't read is dropped with no error: the reader must be able to tell.
    assert!(!light("{\"not\": \"a database\"}").took_saved_root());

    // What it writes is saved and passes the load rule, its slot read by the reader's own parser.
    let dir = Dir::new();
    save_in(&dir, &database.to_string());
    let anchor = anchor();
    let now = anchor.at + DAY;
    let loaded = load(&dir.0, &rules(now), &Host("key"))
        .unwrap()
        .relay
        .expect("the light client's own database passes the load rule");

    // Given back as it was loaded, with one byte of the header's extrinsics root changed so that the block is told
    // apart from the compiled checkpoint's: a client that dropped the database would give the checkpoint's again.
    let mut header = finalised(&database);
    let number_length = match header[32] & 0b11 {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => usize::from(header[32] >> 2) + 5,
    };
    header[32 + number_length + 32] ^= 1;
    let mut altered: Value = serde_json::from_str(&loaded).unwrap();
    altered["chain"]["finalized_block_header"] = Value::String(hex(&header));
    let mut resumed = light(&altered.to_string());
    assert!(
        resumed.took_saved_root(),
        "the client says it took the root"
    );
    database = exported(&mut resumed);
    assert_eq!(finalised(&database), header, "the saved root was not read");
}

// verifies: DEC-28
#[test]
fn a_root_from_the_light_client_is_refused_after_a_long_stop() {
    let mut compiled = light("");
    let database = exported(&mut compiled);
    drop(compiled);
    let dir = Dir::new();
    save_in(&dir, &database.to_string());
    let anchor = anchor();
    let later = anchor.at + 8 * DAY;
    assert_eq!(
        load(&dir.0, &rules(later), &Host("key")).unwrap().relay,
        Err(Discard::Stale)
    );
    // And the compiled checkpoint is as old, so the start is refused (the serving loop's own test of it is
    // `stale_saved_root_falls_back_to_the_compiled_checkpoint`).
    let pins = rutent_reader_kreivo::pins::parse(rutent_reader_kreivo::pins::PINS).unwrap();
    assert!(rutent_reader_kreivo::pins::check_age(&pins, later).is_err());
}

/// Whether a platform that was told these lines by the light client takes it that a saved database was used.
fn taken_after(lines: &[(&str, &str)]) -> bool {
    let link = Link::new(std::io::sink());
    let platform = HostPlatform::new(link, "rutent-reader-kreivo".to_owned(), "0.0.0".to_owned());
    for (target, line) in lines {
        platform.log(LogLevel::Info, target, line, std::iter::empty());
    }
    platform.started_from_database()
}

/// The start line of the pinned smoldot-light, for a chain started from a saved database.
const TAKEN: &str = "Chain initialization complete for ksmcc3. Name: \"Kusama\". Genesis hash: \
                     0xb0a8…dafe. Database starting at: 0x9d6d…cc53 (#36671248)";

// verifies: DEC-28
#[test]
fn a_missing_start_line_means_the_saved_root_was_not_taken() {
    assert!(taken_after(&[("smoldot", TAKEN)]), "the line as it is");
    assert!(!taken_after(&[]));
    assert!(!taken_after(&[
        (
            "smoldot",
            "Parachain initialization complete for kreivo. Name: \"Kreivo\"."
        ),
        ("sync-service-ksmcc3", "Database starting at: 0x9d6d…cc53"),
    ]));
}

// verifies: DEC-28
#[test]
fn a_changed_start_line_means_the_saved_root_was_not_taken() {
    for (target, line) in [
        ("runtime", TAKEN.to_owned()),
        (
            "smoldot",
            TAKEN.replace("Database starting at", "Chain specification starting at"),
        ),
        (
            "smoldot",
            TAKEN.replace("Database starting at", "Database loaded at"),
        ),
        (
            "smoldot",
            TAKEN.replace("Database starting at: ", "starting from Database at "),
        ),
        (
            "smoldot",
            TAKEN.replace("initialization complete", "initialisation complete"),
        ),
        ("smoldot", TAKEN.replace(" (#36671248)", "")),
        ("smoldot", TAKEN.replace("(#36671248)", "(#none)")),
        ("smoldot", format!("{TAKEN}, not used")),
    ] {
        assert!(!taken_after(&[(target, &line)]), "{target}: {line}");
    }
}
