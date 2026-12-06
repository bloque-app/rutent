//! The reader's start-up checks refuse what is not Kreivo's, and what they could not check.

use rutent_reader_kreivo::pins::{self, PINS, sha256_hex};
use rutent_reader_kreivo::startup::{Expected, Node, Refusal, check};

const METADATA: &[u8] = b"the metadata the decoding relies on";

struct Fake {
    genesis: Result<String, String>,
    metadata: Result<Vec<u8>, String>,
    metadata_read: bool,
}

impl Fake {
    fn kreivo() -> Self {
        Self {
            genesis: Ok(kreivo_genesis()),
            metadata: Ok(METADATA.to_vec()),
            metadata_read: false,
        }
    }
}

impl Node for Fake {
    fn genesis_hash(&mut self) -> Result<String, String> {
        self.genesis.clone()
    }
    fn database(&mut self) -> Result<String, String> {
        Err("a fake has no database".to_owned())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        self.metadata_read = true;
        self.metadata.clone()
    }
}

fn kreivo_genesis() -> String {
    let all = pins::parse(PINS).expect("the pins parse");
    pins::pin_of(&all, "kreivo-light.json")
        .expect("kreivo's pin")
        .genesis_hash
        .clone()
}

fn expected() -> Expected {
    let all = pins::parse(PINS).expect("the pins parse");
    let pin = pins::pin_of(&all, "kreivo-light.json").expect("kreivo's pin");
    Expected::of(pin, &sha256_hex(METADATA))
}

// verifies: DEC-28
#[test]
fn kreivo_reader_refuses_a_network_whose_genesis_is_not_kreivos() {
    let mut node = Fake::kreivo();
    node.genesis = Ok(format!("0x{}", "ab".repeat(32)));
    let refused = check(&mut node, &expected()).expect_err("refuses");
    assert!(matches!(refused, Refusal::WrongGenesis { .. }), "{refused}");
    assert!(
        !node.metadata_read,
        "the metadata of another chain is never read"
    );
}

// verifies: DEC-28
#[test]
fn kreivo_reader_refuses_metadata_it_was_not_written_against() {
    let mut node = Fake::kreivo();
    node.metadata = Ok(b"another runtime".to_vec());
    let refused = check(&mut node, &expected()).expect_err("refuses");
    assert!(
        matches!(refused, Refusal::WrongMetadata { .. }),
        "{refused}"
    );
}

// verifies: DEC-28
#[test]
fn kreivo_reader_refuses_when_a_check_cannot_be_made() {
    let mut node = Fake::kreivo();
    node.genesis = Err("no peers".to_owned());
    assert!(matches!(
        check(&mut node, &expected()),
        Err(Refusal::Unchecked(_))
    ));
    let mut node = Fake::kreivo();
    node.metadata = Err("timed out".to_owned());
    assert!(matches!(
        check(&mut node, &expected()),
        Err(Refusal::Unchecked(_))
    ));
}

// verifies: DEC-28
#[test]
fn kreivo_reader_starts_on_kreivos_genesis_and_its_metadata() {
    assert_eq!(check(&mut Fake::kreivo(), &expected()), Ok(()));
}

// verifies: DEC-28
#[test]
fn the_metadata_refusal_names_what_was_found_and_what_was_pinned() {
    use rutent_reader_kreivo::pins::{MetadataPin, parse};
    let all = parse(PINS).expect("the pins parse");
    let pin = pins::pin_of(&all, "kreivo-light.json").expect("kreivo's pin");
    let metadata = MetadataPin {
        sha256: sha256_hex(METADATA),
        length: METADATA.len(),
        spec_version: 136,
        transaction_version: 14,
    };
    let mut node = Fake::kreivo();
    node.metadata = Ok(b"another runtime".to_vec());
    let refused = check(&mut node, &Expected::pinned(pin, &metadata)).expect_err("refuses");
    let Refusal::WrongMetadata { length, pinned, .. } = &refused else {
        panic!("{refused}")
    };
    assert_eq!(*length, b"another runtime".len());
    assert_eq!(pinned.as_ref(), Some(&metadata));
    let said = refused.to_string();
    assert!(
        said.contains("spec_version 136") && said.contains("transaction_version 14"),
        "{said}"
    );
    assert!(said.contains("RUNBOOK.md"), "{said}");
}
