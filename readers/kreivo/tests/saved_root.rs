//! Restarting from the reader's own saved relay state: the load rule, its two age bounds (the saved block's, seven
//! days; the compiled checkpoint's, 28 days), and what the reader says of the root it starts from.

mod common;

use std::fs;
use std::io::{Cursor, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Asked, GenesisHash, NetworkIdentity, ReaderQuestion, RequestId, TrustRule,
};
use rutent_contracts::router_api::{Id, Timestamp, Version};
use rutent_reader_host::wire::{FromReader, SealResult, ToReader, read_frame, write_frame};
use rutent_reader_kreivo::pins::MAX_ANCHOR_AGE_SECONDS;
use rutent_reader_kreivo::serve::{Resume, Root, Settings, serve};
use rutent_reader_kreivo::startup::Node;
use rutent_reader_kreivo::state::{Discard, SEAL_FILE, STATE_FILE, Sealer, load};

const WEEK: i64 = 7 * DAY;

/// What `load` makes of the relay root in `dir` at `now`.
fn relay_at(dir: &Dir, now: i64) -> Result<String, Discard> {
    load(&dir.0, &rules(now), &Host("key")).unwrap().relay
}

/// A saved root in the slot at `time`.
fn saved_at(time: i64) -> Dir {
    let dir = Dir::new();
    save_in(&dir, &relay_db_at(time));
    dir
}

/// A node that took the saved root it was given, or dropped it.
struct Fake(bool);

impl Node for Fake {
    fn took_saved_root(&self) -> bool {
        self.0
    }
    fn genesis_hash(&mut self) -> Result<String, String> {
        Ok(kreivo_genesis())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Ok(include_bytes!("fixtures/kreivo-metadata-41816076.scale").to_vec())
    }
    fn database(&mut self) -> Result<String, String> {
        Err("a fake has no database".to_owned())
    }
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Sink {
    fn frames(&self) -> Vec<FromReader> {
        let mut cursor = Cursor::new(self.0.lock().unwrap().clone());
        let mut out = Vec::new();
        while let Ok(Some(frame)) = read_frame(&mut cursor, 1 << 24) {
            out.push(serde_json::from_slice(&frame).unwrap());
        }
        out
    }
}

/// A wire the test feeds frame by frame.
struct Feed(mpsc::Receiver<Vec<u8>>, Cursor<Vec<u8>>);

impl Read for Feed {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.1.read(out)?;
            if n > 0 {
                return Ok(n);
            }
            match self.0.recv() {
                Ok(more) => self.1 = Cursor::new(more),
                Err(_) => return Ok(0),
            }
        }
    }
}

fn frame(item: &ToReader) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &serde_json::to_vec(item).unwrap()).unwrap();
    bytes
}

fn wait_for<T>(sink: &Sink, what: &str, found: impl Fn(&FromReader) -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if let Some(t) = sink.frames().iter().find_map(&found) {
            return t;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

/// What one start of the reader came to.
struct Started {
    /// What the light client was started with, if it was.
    resume: Option<Resume>,
    /// The answer to `network_rules`.
    answer: serde_json::Value,
    log: Vec<String>,
}

/// Starts the reader on the state in `dir` at the clock `now`, the host checking seals as `Host("key")` does, and
/// asks it the network's rules.
fn start_on(dir: &Dir, now: i64) -> Started {
    start_taking(dir, now, true)
}

/// [`start_on`] with a light client that takes the saved root (`takes`) or drops it.
fn start_taking(dir: &Dir, now: i64, takes: bool) -> Started {
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let resume = Arc::new(Mutex::new(None));
    let settings = Settings {
        state_dir: Some(dir.0.clone()),
        ..Settings::new(Some(now))
    };
    let served = {
        let (sink, resume) = (sink.clone(), resume.clone());
        std::thread::spawn(move || {
            serve(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                move |_, start| {
                    *resume.lock().unwrap() = Some(start.saved.clone());
                    Ok(Fake(takes))
                },
            )
        })
    };
    feed.send(frame(&ToReader::Start {
        reader: Id::new("kreivo-reader").unwrap(),
        network: Id::new("kreivo").unwrap(),
        version: Version::new("0.1.0").unwrap(),
        identity: NetworkIdentity::GenesisHash {
            hash: GenesisHash::new(kreivo_genesis()).unwrap(),
        },
        trust: TrustRule::LightClient(Default::default()),
        light_client: None,
    }))
    .unwrap();
    if dir.0.join(STATE_FILE).exists() && dir.0.join(SEAL_FILE).exists() {
        let (call, digest, seal) = wait_for(&sink, "a CheckSeal call", |f| match f {
            FromReader::CheckSeal { call, digest, seal } => {
                Some((*call, digest.clone(), seal.clone()))
            }
            _ => None,
        });
        feed.send(frame(&ToReader::SealChecked {
            call,
            holds: Host("key").check(&digest, &seal),
        }))
        .unwrap();
    }
    feed.send(frame(&ToReader::Question {
        question: ReaderQuestion {
            request: RequestId::from_random([1; 16]).unwrap(),
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            deadline: Timestamp::new("2026-12-06T12:00:00Z").unwrap(),
            asked: Asked::NetworkRules(NoDetail {}),
        },
    }))
    .unwrap();
    let answer = wait_for(&sink, "an answer", |f| match f {
        FromReader::Answer { answer } => Some(answer["answer"].clone()),
        _ => None,
    });
    drop(feed);
    served.join().unwrap().unwrap();
    let log = sink
        .frames()
        .into_iter()
        .filter_map(|f| match f {
            FromReader::Log { line } => Some(line),
            _ => None,
        })
        .collect();
    let resume = resume.lock().unwrap().clone();
    Started {
        resume,
        answer,
        log,
    }
}

fn started(s: &Started) -> bool {
    s.answer["answer"].as_str() == Some("network_rules")
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn saved_relay_root_under_seven_days_is_used_when_the_compiled_checkpoint_is_stale() {
    let now = anchor().at + 10 * DAY;
    let dir = saved_at(now - DAY);
    let s = start_on(&dir, now);
    assert!(started(&s), "{} {:?}", s.answer, s.log);
    let resume = s.resume.expect("the light client started");
    assert_eq!(resume.root, Root::Saved);
    assert!(resume.relay.contains("finalized_block_header"));
    assert!(
        s.log
            .iter()
            .any(|l| l.starts_with("relay root: saved; anchor age ")),
        "{:?}",
        s.log
    );
}

// verifies: DEC-28
#[test]
fn saved_relay_root_seven_days_old_is_refused_and_one_second_under_is_used() {
    let (_, made) = slot_at(anchor().at + DAY);
    let dir = saved_at(made);
    assert!(relay_at(&dir, made + WEEK - 1).is_ok());
    assert_eq!(relay_at(&dir, made + WEEK), Err(Discard::Stale));
}

// verifies: DEC-28
#[test]
fn stale_saved_root_falls_back_to_the_compiled_checkpoint() {
    let at = anchor().at;
    // The saved block is over seven days old and the compiled checkpoint is not: only the clock of the saved block
    // is behind, so the start passes on the compiled one.
    let dir = saved_at(at - 2 * DAY);
    let s = start_on(&dir, at + 6 * DAY);
    assert!(started(&s), "{:?}", s.log);
    let resume = s.resume.expect("the light client started");
    assert_eq!(resume.root, Root::Compiled);
    assert_eq!(resume.relay, "");
    assert!(resume.kreivo.contains("nodes"), "the peers are still used");
    assert!(
        s.log
            .iter()
            .any(|l| l == "saved relay root not used: saved_root_stale"),
        "{:?}",
        s.log
    );
    // Both stale: refused.
    let s = start_on(&dir, at + 8 * DAY);
    assert_eq!(s.answer["why"].as_str(), Some("pins_stale"), "{:?}", s.log);
    assert!(s.resume.is_none());
}

// verifies: DEC-28
#[test]
fn truncated_flipped_unsealed_or_v1_sealed_state_falls_back_with_its_label() {
    let now = anchor().at + DAY;
    let load_it = |dir: &Dir| load(&dir.0, &rules(now), &Host("key")).map(|_| ());
    let dir = saved_at(now - 3600);
    let path = dir.0.join(STATE_FILE);
    let whole = fs::read(&path).unwrap();

    fs::write(&path, &whole[..whole.len() - 1]).unwrap();
    assert_eq!(load_it(&dir), Err(Discard::SealDoesNotCheck));
    let mut flipped = whole.clone();
    flipped[whole.len() / 2] ^= 1;
    fs::write(&path, &flipped).unwrap();
    assert_eq!(load_it(&dir), Err(Discard::SealDoesNotCheck));
    fs::write(&path, &whole).unwrap();
    // Sealed for the earlier format: another domain, so another seal.
    put_sealed(&dir, std::str::from_utf8(&whole).unwrap(), &Host("v1"));
    assert_eq!(load_it(&dir), Err(Discard::SealDoesNotCheck));
    // A file of the earlier format, even under a seal that holds, does not decode.
    put_sealed(&dir, &kreivo_db(&kreivo_genesis()), &Host("key"));
    assert_eq!(load_it(&dir), Err(Discard::Undecodable));
    fs::remove_file(dir.0.join(SEAL_FILE)).unwrap();
    assert_eq!(load_it(&dir), Err(Discard::Missing));
    assert_eq!(Discard::SealDoesNotCheck.label(), "seal_does_not_check");
    assert_eq!(Discard::Missing.label(), "no_saved_state");
}

// verifies: DEC-28
#[test]
fn saved_root_of_another_relay_or_parachain_genesis_falls_back() {
    let now = anchor().at + DAY;
    let other = format!("0x{}", "ab".repeat(32));
    let good_relay: serde_json::Value = serde_json::from_str(&relay_db_at(now - 60)).unwrap();
    let other_relay: serde_json::Value =
        serde_json::from_str(&relay_db(&other, anchor().number + 1, slot_at(now - 60).0)).unwrap();
    let good_kreivo: serde_json::Value =
        serde_json::from_str(&kreivo_db(&kreivo_genesis())).unwrap();
    let other_kreivo: serde_json::Value = serde_json::from_str(&kreivo_db(&other)).unwrap();
    for (relay, kreivo) in [(&other_relay, &good_kreivo), (&good_relay, &other_kreivo)] {
        let dir = Dir::new();
        let content = envelope(relay, kreivo);
        put_sealed(&dir, &content, &Host("key"));
        let s = start_on(&dir, now);
        assert_eq!(s.resume.expect("started").root, Root::Compiled);
        assert!(
            s.log
                .iter()
                .any(|l| l == "no saved state used: state_of_another_genesis"),
            "{:?}",
            s.log
        );
    }
}

// verifies: DEC-28
#[test]
fn saved_root_older_than_the_compiled_checkpoint_is_not_used() {
    let anchor = anchor();
    let now = anchor.at + DAY;
    let slot = slot_at(now - 60).0;
    for (number, used) in [(anchor.number - 1, false), (anchor.number, true)] {
        let dir = Dir::new();
        save_in(&dir, &relay_db(&anchor.genesis_hash, number, slot));
        match relay_at(&dir, now) {
            Ok(_) => assert!(used, "block {number}"),
            Err(why) => {
                assert!(!used, "block {number}: {why:?}");
                assert_eq!(why, Discard::BehindCheckpoint);
            }
        }
    }
}

// verifies: DEC-28
#[test]
fn clock_before_the_saved_block_refuses_the_saved_root() {
    let (_, made) = slot_at(anchor().at + DAY);
    let dir = saved_at(made);
    assert_eq!(relay_at(&dir, made - 1), Err(Discard::AheadOfClock));
    assert!(relay_at(&dir, made).is_ok());
}

// verifies: DEC-28
#[test]
fn age_is_read_from_the_slot_not_the_mtime() {
    let now = anchor().at + 9 * DAY;
    // Written this moment, holding an eight days old slot.
    let dir = saved_at(now - 8 * DAY);
    assert_eq!(relay_at(&dir, now), Err(Discard::Stale));
    // Holding a one day old slot, dated to 1970 on disk.
    let dir = saved_at(now - DAY);
    fs::File::options()
        .write(true)
        .open(dir.0.join(STATE_FILE))
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
        .unwrap();
    assert!(relay_at(&dir, now).is_ok());
}

// verifies: DEC-28
#[test]
fn the_slot_duration_agrees_with_the_compiled_checkpoint() {
    let anchor = anchor();
    let slot_time = i64::try_from(anchor.slot).unwrap() * 6;
    assert!(
        (slot_time - anchor.at).abs() <= 120,
        "slot time {slot_time}, pinned {}",
        anchor.at
    );
}

// verifies: DEC-28
#[cfg(unix)]
#[test]
fn state_files_are_0600_in_a_0700_directory_of_the_hosts_user() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = saved_at(anchor().at + DAY);
    // A second save replaces both files, whatever stood at their temporary names.
    fs::write(dir.0.join("state.json.tmp"), "left over").unwrap();
    fs::set_permissions(
        dir.0.join("state.json.tmp"),
        fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    save_in(&dir, &relay_db_at(anchor().at + DAY));
    let owner = fs::metadata(&dir.0).unwrap().uid();
    assert_eq!(fs::metadata(&dir.0).unwrap().mode() & 0o777, 0o700);
    for name in [STATE_FILE, SEAL_FILE] {
        let meta = fs::metadata(dir.0.join(name)).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600, "{name}");
        assert_eq!(meta.uid(), owner, "{name}");
    }
}

// verifies: DEC-28
#[test]
fn a_saved_root_is_used_one_second_under_28_days_from_the_anchor() {
    let at = anchor().at;
    let now = at + 28 * DAY - 1;
    assert_eq!(MAX_ANCHOR_AGE_SECONDS, 28 * DAY - 1);
    let dir = saved_at(now - 60);
    let s = start_on(&dir, now);
    assert!(started(&s), "{:?}", s.log);
    assert_eq!(s.resume.expect("started").root, Root::Saved);
}

// verifies: DEC-28
#[test]
fn a_saved_root_at_or_past_28_days_from_the_anchor_is_refused_as_the_anchors() {
    let at = anchor().at;
    for now in [at + 28 * DAY, at + 28 * DAY + 1, at + 60 * DAY] {
        // The saved block itself is a minute old.
        let dir = saved_at(now - 60);
        assert_eq!(relay_at(&dir, now), Err(Discard::AnchorTooOld));
        let s = start_on(&dir, now);
        assert_eq!(s.answer["why"].as_str(), Some("pins_stale"), "{:?}", s.log);
        let refusal = s
            .log
            .iter()
            .find(|l| l.starts_with("saved relay root not used: "))
            .expect("the refusal");
        assert!(
            refusal.contains("anchor") && !refusal.contains("stale"),
            "{refusal}"
        );
    }
}

// verifies: DEC-28
#[test]
fn the_reader_reports_its_root_and_the_anchors_age() {
    let at = anchor().at;
    let s = start_on(&Dir::new(), at + 3 * DAY);
    assert!(
        s.log
            .iter()
            .any(|l| l == &format!("relay root: compiled; anchor age {} s", 3 * DAY)),
        "{:?}",
        s.log
    );
    let dir = saved_at(at + 2 * DAY);
    let s = start_on(&dir, at + 3 * DAY);
    assert!(
        s.log
            .iter()
            .any(|l| l == &format!("relay root: saved; anchor age {} s", 3 * DAY)),
        "{:?}",
        s.log
    );
}

// verifies: DEC-28
#[test]
fn a_saved_root_the_light_client_drops_leaves_the_compiled_checkpoints_age_to_decide() {
    let at = anchor().at;
    let dir = saved_at(at + 9 * DAY);
    // The compiled checkpoint is stale: the reader refuses, never running on it.
    let s = start_taking(&dir, at + 10 * DAY, false);
    assert_eq!(s.answer["why"].as_str(), Some("pins_stale"), "{:?}", s.log);
    // Fresh: it starts, and says it is on the compiled one.
    let dir = saved_at(at + DAY);
    let s = start_taking(&dir, at + 2 * DAY, false);
    assert!(started(&s), "{:?}", s.log);
    assert!(
        s.log
            .iter()
            .any(|l| l.starts_with("relay root: compiled; ")),
        "{:?}",
        s.log
    );
}

// verifies: DEC-28
#[test]
fn a_torn_saved_state_starts_from_the_compiled_checkpoint_or_refuses() {
    let at = anchor().at;
    // Each file cut short in turn, as a write that did not finish would leave it.
    for name in [STATE_FILE, SEAL_FILE] {
        let dir = saved_at(at + DAY);
        let path = dir.0.join(name);
        let whole = fs::read(&path).unwrap();
        fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        let s = start_on(&dir, at + 2 * DAY);
        assert!(started(&s), "{name}: {:?}", s.log);
        let resume = s.resume.expect("the light client started");
        assert_eq!(resume.root, Root::Compiled, "{name}");
        assert_eq!(resume.relay, "", "{name}");
        assert!(
            s.log
                .iter()
                .any(|l| l == "no saved state used: seal_does_not_check"),
            "{name}: {:?}",
            s.log
        );
        // With the compiled checkpoint stale there is nothing to start from: refused.
        let s = start_on(&dir, at + 8 * DAY);
        assert_eq!(s.answer["why"].as_str(), Some("pins_stale"), "{name}");
        assert!(s.resume.is_none(), "{name}");
    }
}

// verifies: DEC-28
#[test]
fn a_first_save_that_gets_no_export_leaves_the_next_start_on_the_compiled_checkpoint() {
    let at = anchor().at;
    let dir = Dir::new();
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let settings = Settings {
        state_dir: Some(dir.0.clone()),
        save_every: Duration::from_millis(50),
        ..Settings::new(Some(at + DAY))
    };
    let served = {
        let sink = sink.clone();
        std::thread::spawn(move || {
            // Its export fails, as the light client's does when it has not answered in time.
            serve(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                |_, _| Ok(Fake(true)),
            )
        })
    };
    feed.send(frame(&ToReader::Start {
        reader: Id::new("kreivo-reader").unwrap(),
        network: Id::new("kreivo").unwrap(),
        version: Version::new("0.1.0").unwrap(),
        identity: NetworkIdentity::GenesisHash {
            hash: GenesisHash::new(kreivo_genesis()).unwrap(),
        },
        trust: TrustRule::LightClient(Default::default()),
        light_client: None,
    }))
    .unwrap();
    wait_for(&sink, "a failed save", |f| {
        matches!(f, FromReader::Log { line } if line.starts_with("the state was not saved: "))
            .then_some(())
    });
    drop(feed);
    served.join().unwrap().unwrap();
    assert_eq!(
        fs::read_dir(&dir.0).unwrap().count(),
        0,
        "nothing was saved"
    );
    let s = start_on(&dir, at + 2 * DAY);
    assert!(started(&s), "{:?}", s.log);
    assert_eq!(s.resume.expect("started").root, Root::Compiled);
    // And with the compiled checkpoint stale it refuses.
    let s = start_on(&dir, at + 8 * DAY);
    assert_eq!(s.answer["why"].as_str(), Some("pins_stale"), "{:?}", s.log);
    assert!(s.resume.is_none());
}

/// What `load` makes of the whole state in `dir` under `rules`: its root's fate, or why nothing of it is taken.
fn taken(
    dir: &Dir,
    rules: &rutent_reader_kreivo::state::Rules,
) -> Result<Result<(), &'static str>, &'static str> {
    load(&dir.0, rules, &Host("key"))
        .map(|resumed| resumed.relay.map(|_| ()).map_err(|why| why.label()))
        .map_err(|why| why.label())
}

// verifies: DEC-28
#[test]
fn a_state_saved_under_one_compiled_checkpoint_is_not_used_under_another() {
    let now = anchor().at + 2 * DAY;
    let dir = saved_at(now - 60);
    assert_eq!(taken(&dir, &rules(now)), Ok(Ok(())));
    // The next release's binary: its own checkpoint, whichever part of it differs.
    let mut other_genesis = rules(now);
    other_genesis.anchor.genesis_hash = format!("0x{}", "ab".repeat(32));
    let mut other_number = rules(now);
    other_number.anchor.number += 1;
    let mut other_time = rules(now);
    other_time.anchor.at += DAY;
    for later in [other_genesis, other_number, other_time] {
        assert_eq!(
            taken(&dir, &later),
            Err("state_of_another_checkpoint"),
            "{:?}",
            later.anchor
        );
    }
}

// verifies: DEC-28
#[test]
fn a_saved_state_recording_another_checkpoint_or_none_starts_on_the_compiled_one() {
    let now = anchor().at + DAY;
    let saved = saved_at(now - 60);
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(saved.0.join(STATE_FILE)).unwrap()).unwrap();
    assert_eq!(written["checkpoint"], checkpoint_record());
    let other = format!("0x{}", "ab".repeat(32));
    let changed = |field: &str, value: serde_json::Value| {
        let mut state = written.clone();
        state["checkpoint"][field] = value;
        state
    };
    let mut none = written.clone();
    none.as_object_mut().unwrap().remove("checkpoint");
    for state in [
        changed("genesis", other.clone().into()),
        changed("number", (anchor().number - 100_800).into()),
        changed("hash", other.clone().into()),
        changed("generated", (anchor().at - WEEK).into()),
        none,
    ] {
        let dir = Dir::new();
        put_sealed(&dir, &state.to_string(), &Host("key"));
        let s = start_on(&dir, now);
        assert!(started(&s), "{:?}", s.log);
        let resume = s.resume.expect("the light client started");
        assert_eq!(resume.root, Root::Compiled, "{}", state["checkpoint"]);
        assert_eq!(resume.relay, "");
        assert!(
            s.log
                .iter()
                .any(|l| l == "no saved state used: state_of_another_checkpoint"),
            "{:?}",
            s.log
        );
    }
}

// verifies: DEC-28
#[test]
fn a_block_number_the_slots_since_the_checkpoint_cannot_have_made_is_refused() {
    let anchor = anchor();
    let now = anchor.at + DAY;
    let slot = slot_at(now - 60).0;
    // A chain holds at most one block in a slot, so this is the highest number that slot can have.
    let highest = anchor.number + (slot - anchor.slot);
    for (number, expected) in [
        (highest, Ok(())),
        (highest + 1, Err("saved_root_number_false")),
        (u64::from(u32::MAX), Err("saved_root_number_false")),
    ] {
        let dir = Dir::new();
        save_in(&dir, &relay_db(&anchor.genesis_hash, number, slot));
        assert_eq!(taken(&dir, &rules(now)), Ok(expected), "block {number}");
    }
}

// verifies: DEC-28
#[test]
fn a_recorded_block_number_that_is_not_the_headers_is_refused() {
    let now = anchor().at + DAY;
    let relay: serde_json::Value = serde_json::from_str(&relay_db_at(now - 60)).unwrap();
    let kreivo: serde_json::Value = serde_json::from_str(&kreivo_db(&kreivo_genesis())).unwrap();
    let mut state: serde_json::Value = serde_json::from_str(&envelope(&relay, &kreivo)).unwrap();
    state["root_number"] = (anchor().number + 2).into();
    let dir = Dir::new();
    put_sealed(&dir, &state.to_string(), &Host("key"));
    assert_eq!(taken(&dir, &rules(now)), Ok(Err("saved_root_number_false")));
}

/// A node whose every export takes `cost`, cut short by the bound the reader puts on its calls, as the light client's
/// are. It notes when the first export began.
struct Slow {
    cost: Duration,
    until: Option<Instant>,
    began: Arc<Mutex<Option<Instant>>>,
}

impl Slow {
    fn wait(&self) -> Result<(), String> {
        self.began.lock().unwrap().get_or_insert_with(Instant::now);
        let left = self
            .until
            .map(|until| until.saturating_duration_since(Instant::now()));
        match left {
            Some(left) if left < self.cost => {
                std::thread::sleep(left);
                Err("no answer in time".to_owned())
            }
            _ => {
                std::thread::sleep(self.cost);
                Ok(())
            }
        }
    }
}

impl Node for Slow {
    fn genesis_hash(&mut self) -> Result<String, String> {
        Ok(kreivo_genesis())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Fake(true).metadata()
    }
    fn bound(&mut self, until: Option<Instant>) {
        self.until = until;
    }
    fn database(&mut self) -> Result<String, String> {
        self.wait().map(|()| kreivo_db(&kreivo_genesis()))
    }
    fn relay_database(&mut self) -> Result<String, String> {
        self.wait().map(|()| relay_db_at(anchor().at + DAY - 60))
    }
}

/// A reader serving over `node`, saving `every` so often, its host answering only what the test sends.
struct Saving {
    feed: mpsc::Sender<Vec<u8>>,
    sink: Sink,
    began: Arc<Mutex<Option<Instant>>>,
    served: std::thread::JoinHandle<std::io::Result<()>>,
    dir: Dir,
}

fn saving(cost: Duration, every: Duration) -> Saving {
    let dir = Dir::new();
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let began = Arc::new(Mutex::new(None));
    let settings = Settings {
        state_dir: Some(dir.0.clone()),
        save_every: every,
        ..Settings::new(Some(anchor().at + DAY))
    };
    let served = {
        let (sink, began) = (sink.clone(), began.clone());
        std::thread::spawn(move || {
            serve(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                move |_, _| {
                    Ok(Slow {
                        cost,
                        until: None,
                        began,
                    })
                },
            )
        })
    };
    feed.send(frame(&ToReader::Start {
        reader: Id::new("kreivo-reader").unwrap(),
        network: Id::new("kreivo").unwrap(),
        version: Version::new("0.1.0").unwrap(),
        identity: NetworkIdentity::GenesisHash {
            hash: GenesisHash::new(kreivo_genesis()).unwrap(),
        },
        trust: TrustRule::LightClient(Default::default()),
        light_client: None,
    }))
    .unwrap();
    Saving {
        feed,
        sink,
        began,
        served,
        dir,
    }
}

// verifies: DEC-28
#[test]
fn a_saves_two_exports_share_one_time_bound() {
    // Each export alone is within the 3 s bound; the two together are not.
    let s = saving(Duration::from_millis(2_500), Duration::from_millis(200));
    wait_for(&s.sink, "the save to give up", |f| {
        matches!(f, FromReader::Log { line } if line.starts_with("the state was not saved: "))
            .then_some(())
    });
    let took = s.began.lock().unwrap().expect("an export began").elapsed();
    assert!(
        took < Duration::from_millis(3_900),
        "the save took {took:?}"
    );
    assert!(
        !s.sink
            .frames()
            .iter()
            .any(|f| matches!(f, FromReader::Seal { .. }))
    );
    drop(s.feed);
    s.served.join().unwrap().unwrap();
    assert_eq!(fs::read_dir(&s.dir.0).unwrap().count(), 0);
}

// verifies: DEC-28
#[test]
fn a_save_the_host_does_not_seal_holds_a_question_no_longer_than_the_saves_bound() {
    let s = saving(Duration::ZERO, Duration::from_secs(1));
    wait_for(&s.sink, "a Seal call", |f| {
        matches!(f, FromReader::Seal { .. }).then_some(())
    });
    // The host never answers the call. A question that arrives now waits for the save, and for no more than it.
    let asked = Instant::now();
    s.feed
        .send(frame(&ToReader::Question {
            question: ReaderQuestion {
                request: RequestId::from_random([2; 16]).unwrap(),
                reader: Id::new("kreivo-reader").unwrap(),
                network: Id::new("kreivo").unwrap(),
                deadline: Timestamp::new("2026-12-06T12:00:00Z").unwrap(),
                asked: Asked::NetworkRules(NoDetail {}),
            },
        }))
        .unwrap();
    wait_for(&s.sink, "an answer", |f| match f {
        FromReader::Answer { .. } => Some(()),
        _ => None,
    });
    let took = asked.elapsed();
    assert!(
        took < Duration::from_millis(4_500),
        "answered after {took:?}"
    );
    drop(s.feed);
    s.served.join().unwrap().unwrap();
}

/// Runs one save whose two exports take `cost` each and whose host seals it `delay` after being asked. Gives the
/// reader's log and whether a state was written.
fn sealed_late(cost: Duration, delay: Duration) -> (Vec<String>, bool) {
    let s = saving(cost, Duration::from_secs(1));
    let (call, digest) = wait_for(&s.sink, "a Seal call", |f| match f {
        FromReader::Seal { call, digest } => Some((*call, digest.clone())),
        _ => None,
    });
    std::thread::sleep(delay);
    s.feed
        .send(frame(&ToReader::Sealed {
            call,
            result: SealResult::Sealed {
                seal: Host("key").seal(&digest).unwrap(),
            },
        }))
        .unwrap();
    // The serving loop answers a question only once the save is over.
    s.feed
        .send(frame(&ToReader::Question {
            question: ReaderQuestion {
                request: RequestId::from_random([3; 16]).unwrap(),
                reader: Id::new("kreivo-reader").unwrap(),
                network: Id::new("kreivo").unwrap(),
                deadline: Timestamp::new("2026-12-06T12:00:00Z").unwrap(),
                asked: Asked::NetworkRules(NoDetail {}),
            },
        }))
        .unwrap();
    wait_for(&s.sink, "an answer", |f| match f {
        FromReader::Answer { .. } => Some(()),
        _ => None,
    });
    let written = s.dir.0.join(STATE_FILE).exists();
    let log = s
        .sink
        .frames()
        .into_iter()
        .filter_map(|f| match f {
            FromReader::Log { line } => Some(line),
            _ => None,
        })
        .collect();
    drop(s.feed);
    s.served.join().unwrap().unwrap();
    (log, written)
}

// verifies: DEC-28
#[test]
fn a_saves_seal_gets_only_what_its_exports_left_of_the_bound() {
    let delay = Duration::from_millis(1_500);
    // With exports that cost nothing, a seal this late is within the 3 s bound, and the state is written.
    let (log, written) = sealed_late(Duration::ZERO, delay);
    assert!(written, "{log:?}");
    // The exports take 2.5 s of the bound: the same seal would fit in 3 s of its own, not in what is left.
    let (log, written) = sealed_late(Duration::from_millis(1_250), delay);
    assert!(!written, "{log:?}");
    assert!(
        log.iter()
            .any(|l| l.starts_with("the state was not saved: ") && l.contains("no seal in time")),
        "{log:?}"
    );
}

// verifies: DEC-28
#[test]
fn an_idle_read_a_save_and_a_questions_read_in_turn_stay_under_the_hosts_hang_limit() {
    let worst = rutent_reader_kreivo::read::IDLE_READ_TIME
        + rutent_reader_kreivo::client::DATABASE_TIMEOUT
        + rutent_reader_kreivo::read::READ_TIME;
    let limit = rutent_reader_host::config::ReaderLimits::default().hang_after();
    assert_eq!(worst, Duration::from_secs(8));
    assert!(worst < limit, "{worst:?} against {limit:?}");
}
