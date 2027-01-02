//! Decoding a block's transfers with the pinned metadata (`T-031-02` part 8): the events are built by hand in the
//! SCALE encoding the metadata describes, but for one real block of the network.

use parity_scale_codec::{Compact, Encode};
use rutent_reader_kreivo::address;
use rutent_reader_kreivo::events::{Error, Layout, transaction_hash};
use rutent_reader_kreivo::pins::{self, sha256_hex};

const METADATA: &[u8] = include_bytes!("fixtures/kreivo-metadata-41816076.scale");

/// Kreivo block 40163714: its `System.Events` and its body's extrinsics, as the network has them.
const BLOCK_40163714: &str = include_str!("fixtures/kreivo-block-40163714.json");

const ASSETS: u8 = 13;
const ISSUED: u8 = 1;
const TRANSFERRED: u8 = 2;

fn layout() -> Layout {
    Layout::from_metadata(METADATA, &pinned()).expect("the pinned metadata reads")
}

fn pinned() -> String {
    pins::parse_metadata(pins::METADATA).unwrap().sha256
}

fn account(n: u8) -> [u8; 32] {
    [n; 32]
}

fn here(asset: u32) -> Vec<u8> {
    // Location-like asset id: `Here(u32)` is variant 0.
    let mut out = vec![0u8];
    out.extend(asset.encode());
    out
}

fn transferred(asset: u32, from: u8, to: u8, amount: u128) -> Vec<u8> {
    let mut out = vec![ASSETS, TRANSFERRED];
    out.extend(here(asset));
    out.extend(account(from));
    out.extend(account(to));
    out.extend(amount.encode());
    out
}

fn created(asset: u32, creator: u8, owner: u8) -> Vec<u8> {
    // Assets.Created, an event of the pallet the reader doesn't read.
    let mut out = vec![ASSETS, 0];
    out.extend(here(asset));
    out.extend(account(creator));
    out.extend(account(owner));
    out
}

fn issued(asset: u32, owner: u8, amount: u128) -> Vec<u8> {
    let mut out = vec![ASSETS, ISSUED];
    out.extend(here(asset));
    out.extend(account(owner));
    out.extend(amount.encode());
    out
}

/// One event record: its phase (`0` applying extrinsic `n`, `2` initialising), the runtime event, no topics.
fn record(phase: Option<u32>, event: Vec<u8>) -> Vec<u8> {
    let mut out = match phase {
        Some(n) => {
            let mut p = vec![0u8];
            p.extend(n.encode());
            p
        }
        None => vec![2u8],
    };
    out.extend(event);
    out.extend(Compact(0u32).encode());
    out
}

fn events(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Compact(records.len() as u32).encode();
    for r in records {
        out.extend(r);
    }
    out
}

fn extrinsics(n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|i| vec![0x04, i as u8, 0xaa]).collect()
}

// verifies: DEC-28
#[test]
fn the_fixture_is_the_pinned_metadata() {
    let pin = pins::parse_metadata(pins::METADATA).unwrap();
    assert_eq!(sha256_hex(METADATA), pin.sha256);
    assert_eq!(METADATA.len(), pin.length);
}

// verifies: DEC-28
#[test]
fn a_transfer_is_read_with_its_ids_and_its_position_among_all_the_extrinsics_events() {
    let body = extrinsics(3);
    let block = events(&[
        record(None, created(100, 9, 9)),
        record(Some(1), created(100, 9, 8)),
        record(Some(1), transferred(100, 1, 2, 500)),
        record(Some(0), success()),
        record(Some(1), success()),
        record(Some(2), success()),
    ]);
    let got = layout().transfers(41_816_076, &block, &body).unwrap();
    assert_eq!(got.len(), 1);
    let t = &got[0];
    // Event 2 of the block; extrinsic 1; event 1 among that extrinsic's own events (a Created came first).
    assert_eq!(t.id.as_str(), "41816076-1-2");
    assert_eq!(t.position, 1);
    assert_eq!(t.transaction, transaction_hash(&body[1]));
    assert_eq!(t.asset.as_str(), "100");
    assert_eq!(t.amount.as_str(), "500");
    assert_eq!(
        t.from.as_ref().unwrap().as_str(),
        address::encode(&account(1))
    );
    assert_eq!(
        t.to.as_ref().unwrap().as_str(),
        address::encode(&account(2))
    );
}

// verifies: DEC-28
#[test]
fn transfers_come_in_the_networks_order_each_with_its_own_extrinsic() {
    let body = extrinsics(2);
    let block = events(&[
        record(Some(0), transferred(100, 1, 2, 7)),
        record(Some(1), transferred(100, 3, 4, 8)),
        record(Some(1), transferred(100, 3, 4, 9)),
        record(Some(0), success()),
        record(Some(1), success()),
    ]);
    let got = layout().transfers(10, &block, &body).unwrap();
    let ids: Vec<_> = got.iter().map(|t| (t.id.as_str(), t.position)).collect();
    assert_eq!(ids, [("10-0-0", 0), ("10-1-1", 0), ("10-1-2", 1)]);
    assert_ne!(got[0].transaction, got[1].transaction);
    assert_eq!(got[1].transaction, got[2].transaction);
}

// verifies: DEC-28
#[test]
fn a_transfer_outside_an_extrinsic_or_of_a_foreign_asset_is_not_read() {
    let body = extrinsics(1);
    let mut foreign = vec![ASSETS, TRANSFERRED, 1u8];
    // `Sibling(Para { id: 2000, pallet: 50, index: 1984 })`: a sibling parachain's asset, not a local one.
    foreign.extend(2000u16.encode());
    foreign.push(50);
    foreign.extend(1984u32.encode());
    foreign.extend(account(1));
    foreign.extend(account(2));
    foreign.extend(5u128.encode());
    let block = events(&[
        record(None, transferred(100, 1, 2, 7)),
        record(Some(0), foreign),
        record(Some(0), success()),
    ]);
    assert_eq!(layout().transfers(10, &block, &body), Ok(Vec::new()));
}

// verifies: DEC-28
#[test]
fn events_that_are_not_what_the_metadata_says_are_refused() {
    let body = extrinsics(1);
    let l = layout();
    let mut good = events(&[record(Some(0), transferred(100, 1, 2, 7))]);
    good.push(0);
    assert!(matches!(
        l.transfers(1, &good, &body),
        Err(Error::Events(_))
    ));
    let truncated = events(&[record(Some(0), transferred(100, 1, 2, 7))]);
    assert!(matches!(
        l.transfers(1, &truncated[..truncated.len() - 3], &body),
        Err(Error::Events(_))
    ));
    // An event of an extrinsic the block does not have.
    let block = events(&[record(Some(5), transferred(100, 1, 2, 7))]);
    assert!(matches!(
        l.transfers(1, &block, &body),
        Err(Error::Events(_))
    ));
}

// verifies: DEC-28
#[test]
fn metadata_that_is_not_the_pinned_one_or_not_version_fourteen_is_refused() {
    // A hash that is not the pinned one refuses the bytes, whatever they hold.
    let mut other = METADATA.to_vec();
    other[4] = 15;
    assert!(matches!(
        Layout::from_metadata(&other, &pinned()),
        Err(Error::Metadata(why)) if why == "not the pinned metadata"
    ));
    // Bytes that are not metadata, even under their own hash, are refused by their shape.
    assert!(matches!(
        Layout::from_metadata(b"not metadata", &sha256_hex(b"not metadata")),
        Err(Error::Metadata(_))
    ));
    assert!(matches!(
        Layout::from_metadata(&other, &sha256_hex(&other)),
        Err(Error::Metadata(_))
    ));
}

// verifies: DEC-28
#[test]
fn an_event_that_does_not_decode_refuses_the_block_whole() {
    let body = extrinsics(1);
    // The sender's 32 bytes are cut short: the record can't decode, so the block is refused whole. (The fields that
    // decode but are unreadable are tested over built values, in `events.rs`.)
    let mut cut = vec![ASSETS, TRANSFERRED];
    cut.extend(here(100));
    cut.extend(&account(1)[..31]);
    let block = events(&[record(Some(0), cut)]);
    assert!(matches!(
        layout().transfers(1, &block, &body),
        Err(Error::Events(_))
    ));
}

// verifies: DEC-28
#[test]
fn an_extrinsic_hash_is_blake2b_256_of_its_bytes() {
    // blake2b-256 of the empty input.
    assert_eq!(
        transaction_hash(&[]),
        "0x0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8"
    );
}

// verifies: DEC-28
#[test]
fn a_transfer_beside_its_extrinsics_failure_refuses_the_block() {
    let body = extrinsics(1);
    // System.ExtrinsicFailed { dispatch_error: Other, dispatch_info: { weight, class: Normal, pays_fee: Yes } }.
    let mut failed = vec![0u8, 1, 0];
    failed.extend(Compact(0u64).encode());
    failed.extend(Compact(0u64).encode());
    failed.extend([0u8, 0]);
    let with_failure = events(&[
        record(Some(0), transferred(100, 1, 2, 7)),
        record(Some(0), failed.clone()),
    ]);
    assert!(matches!(
        layout().transfers(1, &with_failure, &body),
        Err(Error::Events(why)) if why.contains("failed")
    ));
    // A failure of another extrinsic, or none, leaves the transfer read.
    let body = extrinsics(2);
    let elsewhere = events(&[
        record(Some(0), transferred(100, 1, 2, 7)),
        record(Some(1), failed),
        record(Some(0), success()),
    ]);
    assert_eq!(layout().transfers(1, &elsewhere, &body).unwrap().len(), 1);
}

fn burned(asset: u32, owner: u8, balance: u128) -> Vec<u8> {
    let mut out = vec![ASSETS, 3];
    out.extend(here(asset));
    out.extend(account(owner));
    out.extend(balance.encode());
    out
}

// verifies: DEC-28
#[test]
fn a_mint_has_no_sender_and_a_burn_no_destination() {
    use rutent_reader_kreivo::movement::Kind;
    let body = extrinsics(1);
    let block = events(&[
        record(Some(0), issued(100, 5, 40)),
        record(Some(0), burned(100, 6, 30)),
        record(Some(0), success()),
    ]);
    let got = layout().transfers(9, &block, &body).unwrap();
    assert_eq!(got.len(), 2);
    let (mint, burn) = (&got[0], &got[1]);
    assert_eq!(mint.kind, Kind::Issued);
    assert_eq!(mint.id.as_str(), "9-0-0");
    assert_eq!(mint.amount.as_str(), "40");
    assert_eq!(mint.from, None);
    assert_eq!(
        mint.to.as_ref().unwrap().as_str(),
        address::encode(&account(5))
    );
    assert_eq!(burn.kind, Kind::Burned);
    assert_eq!(burn.id.as_str(), "9-0-1");
    assert_eq!(burn.position, 1);
    assert_eq!(burn.amount.as_str(), "30");
    assert_eq!(burn.to, None);
    assert_eq!(
        burn.from.as_ref().unwrap().as_str(),
        address::encode(&account(6))
    );
    // A burn's answer names the burned account as where it went; a mint's, the account minted to.
    assert_eq!(burn.destination(), burn.from.as_ref());
    assert_eq!(mint.destination(), mint.to.as_ref());
}

fn bytes(text: &serde_json::Value) -> Vec<u8> {
    let digits = text.as_str().unwrap().strip_prefix("0x").unwrap();
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

// verifies: DEC-28
#[test]
fn a_block_with_an_event_after_its_extrinsics_is_read() {
    let block: serde_json::Value = serde_json::from_str(BLOCK_40163714).unwrap();
    let body: Vec<Vec<u8>> = block["extrinsics"]
        .as_array()
        .unwrap()
        .iter()
        .map(bytes)
        .collect();
    assert_eq!(body.len(), 2);
    let number = block["number"].as_u64().unwrap();
    // The last of its events is a migration's step, at the index after the second extrinsic.
    assert_eq!(
        layout().transfers(number, &bytes(&block["events"]), &body),
        Ok(Vec::new())
    );
}

// verifies: DEC-28
#[test]
fn an_event_past_the_index_after_the_extrinsics_refuses_the_block() {
    let block = events(&[record(Some(3), transferred(100, 1, 2, 7))]);
    assert!(matches!(
        layout().transfers(1, &block, &extrinsics(2)),
        Err(Error::Events(_))
    ));
}

// verifies: DEC-28
#[test]
fn a_transfer_at_the_index_after_the_extrinsics_belongs_to_none_of_them() {
    let block = events(&[
        record(Some(1), transferred(100, 1, 2, 7)),
        record(Some(2), transferred(100, 3, 4, 8)),
        record(Some(0), success()),
        record(Some(1), success()),
    ]);
    let body = extrinsics(2);
    let got = layout().transfers(1, &block, &body).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].transaction, transaction_hash(&body[1]));
    assert_eq!(got[0].amount.as_str(), "7");
}

// verifies: DEC-28
#[test]
fn a_body_missing_its_last_extrinsic_refuses_the_block() {
    // `System.ExtrinsicSuccess`, normal, paying its fee; and `System.ExtrinsicFailed`, with no more to say.
    let succeeded = [
        vec![0, 0],
        Compact(1u64).encode(),
        Compact(1u64).encode(),
        vec![0, 0],
    ]
    .concat();
    let failed = [
        vec![0, 1, 0],
        Compact(1u64).encode(),
        Compact(1u64).encode(),
        vec![0, 0],
    ]
    .concat();
    for outcome in [succeeded.clone(), failed] {
        let block = events(&[
            record(Some(0), succeeded.clone()),
            record(Some(1), transferred(100, 1, 2, 7)),
            record(Some(1), outcome),
        ]);
        assert_eq!(
            layout().transfers(1, &block, &extrinsics(1)),
            Err(Error::Events(
                "the outcome of an extrinsic the block does not have".to_owned()
            ))
        );
    }
}

/// `System.ExtrinsicSuccess`, of the normal class.
fn success() -> Vec<u8> {
    let mut out = vec![0u8, 0];
    out.extend(Compact(0u64).encode());
    out.extend(Compact(0u64).encode());
    out.extend([0u8, 0]);
    out
}

/// `System.ExtrinsicFailed` with `DispatchError::Other`, of the normal class.
fn failure() -> Vec<u8> {
    let mut out = vec![0u8, 1, 0];
    out.extend(Compact(0u64).encode());
    out.extend(Compact(0u64).encode());
    out.extend([0u8, 0]);
    out
}

/// Whether a block of two extrinsics, the first succeeding and the second with `outcomes`, is read.
fn with_outcomes(outcomes: &[Vec<u8>]) -> Result<(), Error> {
    let mut records = vec![record(Some(0), success())];
    records.extend(outcomes.iter().map(|o| record(Some(1), o.clone())));
    layout()
        .transfers(1, &events(&records), &extrinsics(2))
        .map(|_| ())
}

fn not_one_outcome() -> Result<(), Error> {
    Err(Error::Events(
        "an extrinsic without exactly one outcome".to_owned(),
    ))
}

// verifies: DEC-28
#[test]
fn an_extrinsic_with_no_outcome_refuses_the_block() {
    assert_eq!(with_outcomes(&[]), not_one_outcome(), "no event at all");
    assert_eq!(
        with_outcomes(&[transferred(100, 1, 2, 7)]),
        not_one_outcome(),
        "other events only"
    );
}

// verifies: DEC-28
#[test]
fn an_extrinsic_with_two_successes_refuses_the_block() {
    assert_eq!(with_outcomes(&[success(), success()]), not_one_outcome());
}

// verifies: DEC-28
#[test]
fn an_extrinsic_with_two_failures_refuses_the_block() {
    assert_eq!(with_outcomes(&[failure(), failure()]), not_one_outcome());
}

// verifies: DEC-28
#[test]
fn an_extrinsic_with_a_success_and_a_failure_refuses_the_block() {
    assert_eq!(with_outcomes(&[success(), failure()]), not_one_outcome());
    assert_eq!(with_outcomes(&[failure(), success()]), not_one_outcome());
}

// verifies: DEC-28
#[test]
fn a_block_whose_every_extrinsic_has_one_outcome_is_read() {
    assert_eq!(with_outcomes(&[success()]), Ok(()));
    assert_eq!(with_outcomes(&[failure()]), Ok(()));
}

/// Kreivo block 40163713, as its `chain_getBlock` answer has it.
const BLOCK_40163713: &str = include_str!("fixtures/kreivo-upgrade-40163713/block-40163713.json");

/// `Timestamp.set(now)` as a bare extrinsic of version byte `version`: the pallet's index and the call's are the pinned
/// metadata's.
fn set_time(version: u8, now: u64) -> Vec<u8> {
    let mut call = vec![version, 2, 0];
    call.extend(Compact(now).encode());
    let mut out = Compact(call.len() as u32).encode();
    out.extend(call);
    out
}

fn time_of(now: u64, body: &[Vec<u8>]) -> Result<u64, Error> {
    layout().time(&now.to_le_bytes(), body)
}

fn unread(why: &str) -> Result<u64, Error> {
    Err(Error::Events(why.to_owned()))
}

// verifies: DEC-28
#[test]
fn both_real_bodies_set_the_time_the_block_has() {
    let second: serde_json::Value = serde_json::from_str(BLOCK_40163714).unwrap();
    let first: serde_json::Value = serde_json::from_str(BLOCK_40163713).unwrap();
    let first = &first["result"]["block"];
    for (block, now) in [(first, 1_793_086_878_000), (&second, 1_793_086_884_000)] {
        let body: Vec<Vec<u8>> = block["extrinsics"]
            .as_array()
            .unwrap()
            .iter()
            .map(bytes)
            .collect();
        assert_eq!(time_of(now, &body), Ok(now));
        assert_eq!(
            time_of(now + 1, &body),
            unread("the block's time is not the one its body sets")
        );
    }
}

// verifies: DEC-28
#[test]
fn a_time_is_read_only_where_one_bare_timestamp_set_states_the_same() {
    let other = extrinsics(1).remove(0);
    for version in [0x04, 0x05] {
        let body = [other.clone(), set_time(version, 7)];
        assert_eq!(time_of(7, &body), Ok(7), "version {version}");
    }
    assert_eq!(
        time_of(8, &[set_time(0x05, 7)]),
        unread("the block's time is not the one its body sets")
    );
    assert_eq!(
        time_of(7, std::slice::from_ref(&other)),
        unread("no Timestamp.set in the block's body")
    );
    // One that is signed is not the block's.
    assert_eq!(
        time_of(7, &[set_time(0x84, 7)]),
        unread("no Timestamp.set in the block's body")
    );
    assert_eq!(
        time_of(7, &[set_time(0x05, 7), set_time(0x04, 7)]),
        unread("more than one Timestamp.set in the block's body")
    );
    let mut long = set_time(0x05, 7);
    long.push(0);
    long[0] += 4;
    assert_eq!(
        time_of(7, &[long]),
        unread("a Timestamp.set that does not read")
    );
}

// verifies: DEC-28
#[test]
fn a_time_of_other_than_eight_bytes_is_refused() {
    let body = [set_time(0x05, 7)];
    for now in [&[][..], &[7, 0, 0, 0], &[7, 0, 0, 0, 0, 0, 0, 0, 0]] {
        assert_eq!(
            layout().time(now, &body),
            unread("the block's time is not eight bytes"),
            "{now:?}"
        );
    }
}

/// The pinned metadata, its `Timestamp` pallet as `change` leaves it, read as pinned.
fn with_timestamp(
    change: impl FnOnce(&mut frame_metadata::v14::PalletMetadata<scale_info::form::PortableForm>),
) -> Result<(), Error> {
    use frame_metadata::{RuntimeMetadata, RuntimeMetadataPrefixed};
    use parity_scale_codec::Decode;
    let mut prefixed = RuntimeMetadataPrefixed::decode(&mut &METADATA[..]).unwrap();
    let RuntimeMetadata::V14(metadata) = &mut prefixed.1 else {
        panic!("not version 14");
    };
    change(
        metadata
            .pallets
            .iter_mut()
            .find(|p| p.name == "Timestamp")
            .unwrap(),
    );
    let bytes = prefixed.encode();
    Layout::from_metadata(&bytes, &sha256_hex(&bytes)).map(|_| ())
}

// verifies: DEC-28
#[test]
fn metadata_without_a_plain_u64_timestamp_now_is_refused() {
    use frame_metadata::v14::StorageEntryType;
    assert_eq!(with_timestamp(|_| {}), Ok(()));
    let refused = |why: &str| Err(Error::Metadata(why.to_owned()));
    assert_eq!(
        with_timestamp(|p| p
            .storage
            .as_mut()
            .unwrap()
            .entries
            .retain(|e| e.name != "Now")),
        refused("no Timestamp.Now storage")
    );
    assert_eq!(
        with_timestamp(|p| {
            let entries = &mut p.storage.as_mut().unwrap().entries;
            let other = entries.iter().find(|e| e.name != "Now").unwrap().ty.clone();
            let now = entries.iter_mut().find(|e| e.name == "Now").unwrap();
            assert!(matches!(other, StorageEntryType::Plain(_)));
            now.ty = other;
        }),
        refused("Timestamp.Now is not a plain u64")
    );
    assert_eq!(
        with_timestamp(|p| p.calls = None),
        refused("no Timestamp.set call")
    );
}

// verifies: DEC-28
#[test]
fn a_block_with_a_repeated_outcome_needs_its_body() {
    let mandatory = || {
        let mut out = success();
        let class = out.len() - 2;
        out[class] = 2;
        out
    };
    let needs_no_body = |outcomes: &[Vec<u8>]| {
        let records: Vec<_> = outcomes
            .iter()
            .map(|o| record(Some(0), o.clone()))
            .collect();
        layout().needs_no_body(&events(&records))
    };
    assert!(needs_no_body(&[mandatory()]));
    assert!(!needs_no_body(&[mandatory(), mandatory()]), "two successes");
    assert!(!needs_no_body(&[success(), mandatory()]), "of two classes");
    assert!(!needs_no_body(&[mandatory(), success()]), "of two classes");
}
