//! The decoding over real finalised Kreivo blocks of spec_version 136, from a file the environment names.
//!
//! The blocks tie real accounts of Bloque's customers and its bridge contract to what a public repository would
//! publish, so they are not here: they live in `rutent-internal`, whose CI sets `KREIVO_REAL_BLOCKS` to the file and
//! runs this test. The file is a JSON list of blocks, each `{ number, hash, spec_version, transaction_version, events,
//! extrinsics, expect }`: `System.Events` at the block hash as hex, the block's extrinsics as hex, and the transfers
//! the decoding must give (`id`, `position`, `asset`, `amount`, `from`, `to`, and the `extrinsic` whose hash is the
//! transaction). Without the variable the test passes having read nothing, and says so.

use rutent_reader_kreivo::events::{Layout, transaction_hash};
use rutent_reader_kreivo::pins::{self, METADATA};
use serde_json::Value;

const METADATA_BYTES: &[u8] = include_bytes!("fixtures/kreivo-metadata-41816076.scale");

fn hex(text: &str) -> Vec<u8> {
    let digits = text.strip_prefix("0x").unwrap();
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

// verifies: DEC-28
#[test]
fn real_blocks_decode_to_the_transfers_their_file_expects() {
    let Ok(path) = std::env::var("KREIVO_REAL_BLOCKS") else {
        eprintln!("KREIVO_REAL_BLOCKS is not set: no real block was read");
        return;
    };
    let blocks: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pin = pins::parse_metadata(METADATA).unwrap();
    let layout = Layout::from_metadata(METADATA_BYTES, &pin.sha256).unwrap();
    let blocks = blocks.as_array().expect("a list of blocks");
    assert!(!blocks.is_empty(), "the file holds no block");
    for block in blocks {
        assert_eq!(block["spec_version"], 136);
        assert_eq!(block["transaction_version"], 14);
        let number = block["number"].as_u64().unwrap();
        let extrinsics: Vec<Vec<u8>> = block["extrinsics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| hex(e.as_str().unwrap()))
            .collect();
        let got = layout
            .transfers(number, &hex(block["events"].as_str().unwrap()), &extrinsics)
            .unwrap();
        let expect = block["expect"].as_array().unwrap();
        assert_eq!(got.len(), expect.len(), "block {number}: {got:?}");
        for (t, e) in got.iter().zip(expect) {
            assert_eq!(t.id.as_str(), e["id"].as_str().unwrap());
            assert_eq!(u64::from(t.position), e["position"].as_u64().unwrap());
            assert_eq!(t.asset.as_str(), e["asset"].as_str().unwrap());
            assert_eq!(t.amount.as_str(), e["amount"].as_str().unwrap());
            assert_eq!(t.from.as_str(), e["from"].as_str().unwrap());
            assert_eq!(t.to.as_str(), e["to"].as_str().unwrap());
            let extrinsic = usize::try_from(e["extrinsic"].as_u64().unwrap()).unwrap();
            assert_eq!(t.transaction, transaction_hash(&extrinsics[extrinsic]));
        }
    }
}
