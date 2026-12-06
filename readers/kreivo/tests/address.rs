//! Canonical addresses (`T-031-02` part 5).

use rutent_reader_kreivo::address::{PREFIX, canonical, decode, encode};
use rutent_reader_kreivo::pins;

/// Alice's account, the well-known development key.
const ALICE: [u8; 32] = [
    0xd4, 0x35, 0x93, 0xc7, 0x15, 0xfd, 0xd3, 0x1c, 0x61, 0x14, 0x1a, 0xbd, 0x04, 0xa9, 0x9f, 0xd6,
    0x82, 0x2c, 0x85, 0x58, 0x85, 0x4c, 0xcd, 0xe3, 0x9a, 0x56, 0x84, 0xe7, 0xa5, 0x6d, 0xa2, 0x7d,
];
/// Alice's address with prefix 2 (Kusama's).
const ALICE_KUSAMA: &str = "HNZata7iMYWmk5RvZRTiAsSDhV8366zq2YGb3tLH5Upf74F";
/// Alice's generic-prefix (42) address.
const ALICE_GENERIC: &str = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY";

// verifies: DEC-28
#[test]
fn an_account_has_the_one_address_of_kreivos_prefix() {
    assert_eq!(encode(&ALICE), ALICE_KUSAMA);
    assert_eq!(decode(ALICE_KUSAMA), Some(ALICE));
    assert_eq!(canonical(ALICE_KUSAMA).as_deref(), Some(ALICE_KUSAMA));
}

// verifies: DEC-28
#[test]
fn another_prefix_a_bad_checksum_or_junk_is_not_an_address_of_kreivo() {
    assert_eq!(decode(ALICE_GENERIC), None);
    let mut bad = ALICE_KUSAMA.to_owned();
    bad.pop();
    bad.push('G');
    assert_eq!(decode(&bad), None);
    assert_eq!(decode("not base 58 0OIl"), None);
    assert_eq!(decode(""), None);
}

// verifies: DEC-28
#[test]
fn the_prefix_is_the_one_the_pinned_chain_spec_names() {
    let spec: serde_json::Value = serde_json::from_str(pins::KREIVO_SPEC).unwrap();
    assert_eq!(
        spec["properties"]["ss58Format"].as_u64(),
        Some(u64::from(PREFIX))
    );
}
