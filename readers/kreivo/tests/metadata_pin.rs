//! The metadata pin the start-up check compares the client's metadata with.

use rutent_reader_kreivo::pins::{self, METADATA, PINS};
use rutent_reader_kreivo::startup::Expected;

// verifies: DEC-28
#[test]
fn the_metadata_pin_is_the_one_taken_from_a_live_node() {
    let pin = pins::parse_metadata(METADATA).expect("the metadata pin parses");
    assert_eq!(
        pin.sha256,
        "c964f3521dee9e1140ac3bbc6d79a9a3214080b08c99c4d9e5cfdb08b74c9778"
    );
    assert_eq!(
        (pin.length, pin.spec_version, pin.transaction_version),
        (429_322, 136, 14)
    );
}

// verifies: DEC-28
#[test]
fn the_expectation_holds_kreivos_genesis_and_the_pinned_metadata() {
    let all = pins::parse(PINS).expect("the pins parse");
    let kreivo = pins::pin_of(&all, "kreivo-light.json").expect("kreivo's pin");
    let metadata = pins::parse_metadata(METADATA).expect("the metadata pin parses");
    let expected = Expected::pinned(kreivo, &metadata);
    assert_eq!(expected.genesis_hash, kreivo.genesis_hash);
    assert_eq!(expected.metadata_sha256, metadata.sha256);
}

// verifies: DEC-28
#[test]
fn a_malformed_or_doubled_metadata_pin_is_refused() {
    assert!(pins::parse_metadata("").is_err());
    assert!(pins::parse_metadata("zz 1 2 3").is_err());
    let line = "c964f3521dee9e1140ac3bbc6d79a9a3214080b08c99c4d9e5cfdb08b74c9778 429322 136 14";
    assert!(pins::parse_metadata(&format!("{line}\n{line}")).is_err());
    assert!(pins::parse_metadata(&format!("{line} extra")).is_err());
}
