//! The reader's serving loop over in-memory pipes and a fake node (`T-031-02` part 7).

mod common;

use std::io::{Cursor, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Asked, GenesisHash, LightClientSources, NetworkIdentity, ReaderQuestion, RequestId,
    RpcEndpoint, TrustRule,
};
use rutent_contracts::router_api::{Id, Timestamp, Version};
use rutent_reader_host::wire::{FromReader, ToReader, write_frame};
use rutent_reader_kreivo::pins::{self, PINS, sha256_hex};
use rutent_reader_kreivo::serve::{Resume, Root, Settings, serve, serve_expecting};
use rutent_reader_kreivo::startup::Node;
use serde_json::Value;

struct Fake {
    genesis: String,
    metadata: Vec<u8>,
    database: Option<String>,
}

impl Node for Fake {
    fn genesis_hash(&mut self) -> Result<String, String> {
        Ok(self.genesis.clone())
    }
    fn database(&mut self) -> Result<String, String> {
        self.database
            .clone()
            .ok_or_else(|| "a fake has no database".to_owned())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Ok(self.metadata.clone())
    }
    fn relay_database(&mut self) -> Result<String, String> {
        self.database
            .as_ref()
            .map(|_| common::relay_db_at(now() - 60))
            .ok_or_else(|| "a fake has no database".to_owned())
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

fn pinned_genesis() -> String {
    let pins = pins::parse(PINS).unwrap();
    pins::pin_of(&pins, "kreivo-light.json")
        .unwrap()
        .genesis_hash
        .clone()
}

/// A moment inside the checkpoint's age bound.
fn now() -> i64 {
    let pins = pins::parse(PINS).unwrap();
    pins.iter().filter_map(|p| p.checkpoint_at).max().unwrap() + 86_400
}

fn start(genesis: &str, trust: TrustRule) -> ToReader {
    ToReader::Start {
        reader: Id::new("kreivo-reader").unwrap(),
        network: Id::new("kreivo").unwrap(),
        version: Version::new("0.1.0").unwrap(),
        identity: NetworkIdentity::GenesisHash {
            hash: GenesisHash::new(genesis).unwrap(),
        },
        trust,
        light_client: None,
    }
}

fn question(n: u8, asked: Asked) -> ToReader {
    ToReader::Question {
        question: ReaderQuestion {
            request: RequestId::from_random([n; 16]).unwrap(),
            reader: Id::new("kreivo-reader").unwrap(),
            network: Id::new("kreivo").unwrap(),
            deadline: Timestamp::new("2026-12-06T12:00:00Z").unwrap(),
            asked,
        },
    }
}

fn frames(items: &[ToReader]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for item in items {
        write_frame(&mut bytes, &serde_json::to_vec(item).unwrap()).unwrap();
    }
    bytes
}

fn run(input: Vec<u8>, node: Fake, now: Option<i64>) -> Vec<FromReader> {
    let sink = Sink::default();
    serve(
        Cursor::new(input),
        sink.clone(),
        &Settings::new(now),
        |_, _| Ok(node),
    )
    .unwrap();
    read_all(&sink)
}

fn read_all(sink: &Sink) -> Vec<FromReader> {
    let mut cursor = Cursor::new(sink.0.lock().unwrap().clone());
    let mut out = Vec::new();
    while let Some(frame) = rutent_reader_host::wire::read_frame(&mut cursor, 1 << 24).unwrap() {
        out.push(serde_json::from_slice(&frame).unwrap());
    }
    out
}

/// A node whose metadata is the pinned one: its layout can be built.
fn good_node() -> Fake {
    Fake {
        genesis: pinned_genesis(),
        metadata: include_bytes!("fixtures/kreivo-metadata-41816076.scale").to_vec(),
        database: None,
    }
}

/// A node whose metadata is not the pinned one, nor any metadata.
fn fake_node() -> Fake {
    Fake {
        metadata: b"the metadata the fake node serves".to_vec(),
        ..good_node()
    }
}

fn network_rules() -> Asked {
    Asked::NetworkRules(NoDetail {})
}

fn answers(out: &[FromReader]) -> Vec<&Value> {
    out.iter()
        .filter_map(|f| match f {
            FromReader::Answer { answer } => Some(answer),
            _ => None,
        })
        .collect()
}

fn why(answer: &Value) -> &str {
    answer["answer"]["why"].as_str().unwrap()
}

// verifies: DEC-28
#[test]
fn a_reader_whose_metadata_is_not_the_pinned_one_refuses_every_question() {
    let input = frames(&[
        start(
            &pinned_genesis(),
            TrustRule::LightClient(Default::default()),
        ),
        question(1, network_rules()),
    ]);
    let out = run(input, fake_node(), Some(now()));
    assert!(!out.iter().any(|f| matches!(f, FromReader::Checked { .. })));
    let logged: Vec<_> = out
        .iter()
        .filter_map(|f| match f {
            FromReader::Log { line } => Some(line.as_str()),
            _ => None,
        })
        .collect();
    assert!(logged.iter().any(|l| l.contains("pinned")), "{logged:?}");
    let answered = answers(&out);
    assert_eq!(answered.len(), 1);
    assert_eq!(why(answered[0]), "wrong_metadata");
}

// verifies: DEC-28
#[test]
fn a_reader_on_another_chain_refuses_before_it_reads_metadata() {
    let input = frames(&[
        start(
            &pinned_genesis(),
            TrustRule::LightClient(Default::default()),
        ),
        question(1, network_rules()),
    ]);
    let node = Fake {
        genesis: format!("0x{}", "ab".repeat(32)),
        metadata: Vec::new(),
        database: None,
    };
    let out = run(input, node, Some(now()));
    assert_eq!(why(answers(&out)[0]), "wrong_network");
}

// verifies: DEC-28
#[test]
fn a_host_that_names_another_genesis_is_refused_without_starting_the_client() {
    let other = format!("0x{}", "cd".repeat(32));
    let input = frames(&[
        start(&other, TrustRule::LightClient(Default::default())),
        question(1, network_rules()),
    ]);
    let sink = Sink::default();
    serve(
        Cursor::new(input),
        sink.clone(),
        &Settings::new(Some(now())),
        |_, _| -> Result<Fake, String> { panic!("the client must not start") },
    )
    .unwrap();
    let out = read_all(&sink);
    assert_eq!(why(answers(&out)[0]), "wrong_network");
}

// verifies: DEC-28
#[test]
fn a_reader_that_cannot_build_the_events_layout_refuses_every_question() {
    let input = frames(&[
        start(
            &pinned_genesis(),
            TrustRule::LightClient(Default::default()),
        ),
        question(1, network_rules()),
        question(
            2,
            Asked::MovementStatus {
                movement: Id::new("1-2-3").unwrap(),
            },
        ),
    ]);
    let node = fake_node();
    let hash = sha256_hex(&node.metadata);
    let sink = Sink::default();
    serve_expecting(
        Cursor::new(input),
        sink.clone(),
        &Settings::new(Some(now())),
        // The fake's bytes pass the (adjusted) pin but are no metadata: no layout can be built from them.
        |e| rutent_reader_kreivo::startup::Expected {
            metadata_sha256: hash,
            ..e
        },
        |_, _| Ok(node),
    )
    .unwrap();
    let out = read_all(&sink);
    assert!(!out.iter().any(|f| matches!(f, FromReader::Checked { .. })));
    let answered = answers(&out);
    assert_eq!(why(answered[0]), "layout_failed");
    assert_eq!(why(answered[1]), "layout_failed");
}

// verifies: DEC-28
#[test]
fn a_reader_with_no_pinned_runtime_version_refuses_every_question() {
    let input = frames(&[
        start(
            &pinned_genesis(),
            TrustRule::LightClient(Default::default()),
        ),
        question(1, network_rules()),
    ]);
    let node = good_node();
    let sink = Sink::default();
    serve_expecting(
        Cursor::new(input),
        sink.clone(),
        &Settings::new(Some(now())),
        // An expectation built from a bare hash names no runtime version.
        |e| rutent_reader_kreivo::startup::Expected { pinned: None, ..e },
        |_, _| Ok(node),
    )
    .unwrap();
    let out = read_all(&sink);
    assert!(!out.iter().any(|f| matches!(f, FromReader::Checked { .. })));
    assert_eq!(why(answers(&out)[0]), "pins_invalid");
}

// verifies: DEC-28
#[test]
fn a_stale_checkpoint_refuses() {
    let pins = pins::parse(PINS).unwrap();
    let made = pins.iter().filter_map(|p| p.checkpoint_at).min().unwrap();
    let input = frames(&[
        start(
            &pinned_genesis(),
            TrustRule::LightClient(Default::default()),
        ),
        question(1, network_rules()),
    ]);
    let out = run(input, good_node(), Some(made + 90 * 86_400));
    assert_eq!(why(answers(&out)[0]), "pins_stale");
}

// verifies: DEC-28
#[test]
fn the_reader_refuses_at_seven_days_and_starts_one_second_under() {
    let pins = pins::parse(PINS).unwrap();
    let made = pins.iter().filter_map(|p| p.checkpoint_at).min().unwrap();
    let seven_days = 7 * 86_400;
    for (clock, refused) in [(made + seven_days, true), (made + seven_days - 1, false)] {
        let input = frames(&[
            start(
                &pinned_genesis(),
                TrustRule::LightClient(Default::default()),
            ),
            question(1, network_rules()),
        ]);
        let out = run(input, good_node(), Some(clock));
        let first = answers(&out)[0];
        if refused {
            assert_eq!(why(first), "pins_stale", "at exactly seven days");
        } else {
            assert!(
                matches!(first["answer"]["answer"].as_str(), Some("network_rules")),
                "one second under seven days must start: {first}"
            );
        }
    }
}

// verifies: DEC-28
#[test]
fn a_start_naming_a_wss_history_source_is_refused() {
    let trust = TrustRule::LightClient(LightClientSources {
        history: vec![RpcEndpoint::new("wss://archive.kreivo.example").unwrap()],
    });
    let sink = Sink::default();
    let refused = serve(
        Cursor::new(frames(&[start(&pinned_genesis(), trust)])),
        sink,
        &Settings::new(Some(now())),
        |_, _| -> Result<Fake, String> { panic!("no client") },
    )
    .unwrap_err();
    assert!(
        refused.to_string().contains("history sources are https"),
        "{refused}"
    );
}

// verifies: DEC-28
#[test]
fn a_first_frame_that_is_not_a_start_is_an_error() {
    let input = frames(&[question(1, network_rules())]);
    let sink = Sink::default();
    let result = serve(
        Cursor::new(input),
        sink,
        &Settings::new(Some(now())),
        |_, _| -> Result<Fake, String> { panic!("no client") },
    );
    assert!(result.is_err());
}

// verifies: DEC-28
#[test]
fn a_clock_that_cannot_be_read_or_is_before_the_checkpoint_refuses() {
    let pins = pins::parse(PINS).unwrap();
    let made = pins.iter().filter_map(|p| p.checkpoint_at).max().unwrap();
    for (clock, label) in [
        (None, "clock_unreadable"),
        (Some(0), "clock_wrong"),
        (Some(made - 1), "clock_wrong"),
    ] {
        let input = frames(&[
            start(
                &pinned_genesis(),
                TrustRule::LightClient(Default::default()),
            ),
            question(1, network_rules()),
        ]);
        let out = run(input, good_node(), clock);
        assert_eq!(why(answers(&out)[0]), label, "{clock:?}");
    }
}

/// A wire the test feeds frame by frame, so the host's replies come after the reader's calls.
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

fn wait_for<T>(sink: &Sink, what: &str, mut found: impl FnMut(&FromReader) -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if let Some(t) = read_all(sink).iter().find_map(&mut found) {
            return t;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kreivo-reader-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// verifies: DEC-28
#[test]
fn a_checked_reader_saves_its_peers_sealed_by_the_host_on_its_timer() {
    let dir = scratch_dir("save");
    let database = format!(
        r#"{{"genesisHash":"{}","nodes":{{"x":1}},"codeMerkleValue":"0x01","chain":{{"finalized":"0xdead"}}}}"#,
        pinned_genesis()
    );
    let node = Fake {
        database: Some(database),
        ..good_node()
    };
    let hash = sha256_hex(&node.metadata);
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let settings = Settings {
        state_dir: Some(dir.clone()),
        save_every: Duration::from_millis(50),
        ..Settings::new(Some(now()))
    };
    let served = {
        let sink = sink.clone();
        std::thread::spawn(move || {
            serve_expecting(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                |e| rutent_reader_kreivo::startup::Expected {
                    metadata_sha256: hash,
                    ..e
                },
                |_, _| Ok(node),
            )
        })
    };
    feed.send(frames(&[start(
        &pinned_genesis(),
        TrustRule::LightClient(Default::default()),
    )]))
    .unwrap();
    wait_for(&sink, "Checked", |f| {
        matches!(f, FromReader::Checked { .. }).then_some(())
    });
    let (call, digest) = wait_for(&sink, "a Seal call", |f| match f {
        FromReader::Seal { call, digest } => Some((*call, digest.clone())),
        _ => None,
    });
    feed.send(frames(&[ToReader::Sealed {
        call,
        result: rutent_reader_host::wire::SealResult::Sealed {
            seal: "the-hosts-seal".to_owned(),
        },
    }]))
    .unwrap();
    let state = dir.join("state.json");
    let until = Instant::now() + Duration::from_secs(10);
    while !(state.exists() && dir.join("state.seal").exists()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let kept = std::fs::read_to_string(&state).unwrap();
    // Of Kreivo, only peers and the runtime hint: its chain information is dropped. Of the relay chain, the chain
    // information too. The seal is over what was kept.
    let parts: Value = serde_json::from_str(&kept).unwrap();
    assert_eq!(parts["v"], 2);
    assert!(parts["kreivo"].get("nodes").is_some());
    assert!(parts["kreivo"].get("codeMerkleValue").is_some());
    assert!(parts["kreivo"].get("chain").is_none(), "{kept}");
    assert!(parts["relay"]["chain"].is_object(), "{kept}");
    assert_eq!(sha256_hex(kept.as_bytes()), digest);
    assert_eq!(
        std::fs::read_to_string(dir.join("state.seal")).unwrap(),
        "the-hosts-seal"
    );
    drop(feed);
    served.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: DEC-28
#[test]
fn a_refusing_reader_saves_nothing() {
    let dir = scratch_dir("refuse");
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let settings = Settings {
        state_dir: Some(dir.clone()),
        save_every: Duration::from_millis(20),
        ..Settings::new(Some(now()))
    };
    let node = Fake {
        database: Some("{}".to_owned()),
        ..fake_node()
    };
    let served = {
        let sink = sink.clone();
        std::thread::spawn(move || {
            serve(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                |_, _| Ok(node),
            )
        })
    };
    feed.send(frames(&[start(
        &pinned_genesis(),
        TrustRule::LightClient(Default::default()),
    )]))
    .unwrap();
    // The fake's metadata is not the pinned one, so the checks fail; give the timer several turns.
    std::thread::sleep(Duration::from_millis(300));
    drop(feed);
    served.join().unwrap().unwrap();
    assert!(
        !read_all(&sink)
            .iter()
            .any(|f| matches!(f, FromReader::Seal { .. }))
    );
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sealer that gives a fixed seal and holds to it, to write a state as the host would have sealed it.
struct FixedSeal;

impl rutent_reader_kreivo::state::Sealer for FixedSeal {
    fn seal(&self, _digest: &str) -> Result<String, String> {
        Ok("the-hosts-seal".to_owned())
    }
    fn check(&self, _digest: &str, seal: &str) -> bool {
        seal == "the-hosts-seal"
    }
}

/// Runs `saved_state` over a link fed by `input`, in its own thread: what it returns, and the sink the link wrote to.
fn resume_over_the_wire(
    dir: std::path::PathBuf,
) -> (mpsc::Sender<Vec<u8>>, Sink, std::thread::JoinHandle<Resume>) {
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let link = rutent_reader_kreivo::link::Link::new(sink.clone());
    let reading = {
        let link = link.clone();
        std::thread::spawn(move || {
            let (questions, _asked) = mpsc::channel();
            link.dispatch(Feed(input, Cursor::new(Vec::new())), &questions);
        })
    };
    let resumed = std::thread::spawn(move || {
        let state = rutent_reader_kreivo::serve::saved_state(&link, &dir, Some(now()));
        drop(link);
        let _ = reading;
        state
    });
    (feed, sink, resumed)
}

fn save_a_state(dir: &std::path::Path) {
    let database = format!(
        r#"{{"genesisHash":"{}","nodes":{{"x":1}},"codeMerkleValue":"0x01","chain":{{"finalized":"0xdead"}}}}"#,
        pinned_genesis()
    );
    rutent_reader_kreivo::state::save(
        dir,
        &common::relay_db_at(now() - 60),
        &database,
        &common::anchor().genesis_hash,
        &pinned_genesis(),
        &FixedSeal,
    )
    .unwrap();
}

// verifies: DEC-28
#[test]
fn a_saved_state_is_resumed_only_if_the_host_says_its_seal_holds() {
    for (holds, expect_state) in [(true, true), (false, false)] {
        let dir = scratch_dir(if holds { "resume-holds" } else { "resume-not" });
        save_a_state(&dir);
        let (feed, sink, resumed) = resume_over_the_wire(dir.clone());
        // The reader asks the host, over the wire, whether the seal kept beside the state is its own.
        let (call, digest, seal) = wait_for(&sink, "a CheckSeal call", |f| match f {
            FromReader::CheckSeal { call, digest, seal } => {
                Some((*call, digest.clone(), seal.clone()))
            }
            _ => None,
        });
        let kept = std::fs::read_to_string(dir.join("state.json")).unwrap();
        assert_eq!(digest, sha256_hex(kept.as_bytes()));
        assert_eq!(seal, "the-hosts-seal");
        feed.send(frames(&[ToReader::SealChecked { call, holds }]))
            .unwrap();
        let state = resumed.join().unwrap();
        if expect_state {
            // Of Kreivo, peers and the runtime hint only; the relay root is taken.
            assert!(state.kreivo.contains("nodes") && state.kreivo.contains("codeMerkleValue"));
            assert!(!state.kreivo.contains("chain\""), "{}", state.kreivo);
            assert_eq!(state.root, Root::Saved);
        } else {
            assert_eq!(state, Resume::default());
            assert!(read_all(&sink).iter().any(
                |f| matches!(f, FromReader::Log { line } if line.contains("no saved state used"))
            ));
        }
        drop(feed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// verifies: DEC-28
#[test]
fn no_saved_state_asks_the_host_nothing() {
    let dir = scratch_dir("resume-none");
    let (feed, sink, resumed) = resume_over_the_wire(dir.clone());
    assert_eq!(resumed.join().unwrap(), Resume::default());
    assert!(
        !read_all(&sink)
            .iter()
            .any(|f| matches!(f, FromReader::CheckSeal { .. }))
    );
    drop(feed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the reader has read of its wire, in bytes: a wire the test feeds, counting what the reader takes of it.
struct Counted(Feed, Arc<std::sync::atomic::AtomicUsize>);

impl Read for Counted {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(out)?;
        self.1.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
        Ok(n)
    }
}

/// A host wire that stops taking what the reader writes, while `blocked` is set, until it is let go.
#[derive(Clone, Default)]
struct Gate(
    Arc<(Mutex<bool>, std::sync::Condvar)>,
    Arc<std::sync::atomic::AtomicUsize>,
);

impl Gate {
    fn shut(&self) {
        *self.0.0.lock().unwrap() = true;
    }
    fn open(&self) {
        *self.0.0.lock().unwrap() = false;
        self.0.1.notify_all();
    }
}

impl Write for Gate {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut blocked = self.0.0.lock().unwrap();
        while *blocked {
            blocked = self.0.1.wait(blocked).unwrap();
        }
        self.1
            .fetch_add(bytes.len(), std::sync::atomic::Ordering::SeqCst);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// verifies: DEC-28
#[test]
fn a_reader_blocked_writing_to_the_host_still_reads_the_hosts_wire() {
    use rutent_reader_host::config::Protocol;
    use rutent_reader_host::wire::{OpenResult, ReceiveResult};
    use std::sync::atomic::Ordering;

    let (feed, wire) = mpsc::channel::<Vec<u8>>();
    let read = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate = Gate::default();
    let first = frames(&[start(
        &pinned_genesis(),
        TrustRule::LightClient(Default::default()),
    )]);
    let input = Counted(Feed(wire, Cursor::new(first)), read.clone());
    let (held, ready) = mpsc::channel::<()>();
    let written = gate.1.clone();
    let reader = {
        let gate = gate.clone();
        std::thread::spawn(move || {
            serve(
                input,
                gate.clone(),
                &Settings::new(Some(now())),
                move |link, _| {
                    // The connection comes up, then the host stops taking what the reader writes, and the reader closes the
                    // connection: a write to the host that waits.
                    let conn = futures_lite::future::block_on(link.open(
                        Protocol::P2p,
                        "peer".into(),
                        30333,
                    ))
                    .expect("the connection opens");
                    gate.shut();
                    let _ = held.send(());
                    link.close(conn.0);
                    Ok(good_node())
                },
            )
        })
    };
    // The host's answer to the reader's first call, once that call is written to the host: connection 7 is open.
    let until = Instant::now() + Duration::from_secs(10);
    while written.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    feed.send(frames(&[ToReader::Opened {
        call: 1,
        result: OpenResult::Open { conn: 7 },
    }]))
    .unwrap();
    ready
        .recv_timeout(Duration::from_secs(10))
        .expect("the reader got to its close");
    // The host keeps sending while the reader waits on it.
    let before = read.load(Ordering::SeqCst);
    let mut sent = 0;
    for _ in 0..200 {
        let frame = frames(&[ToReader::Received {
            conn: 99,
            result: ReceiveResult::Bytes {
                bytes: vec![7; 1024],
            },
        }]);
        sent += frame.len();
        feed.send(frame).unwrap();
    }
    let until = Instant::now() + Duration::from_secs(5);
    while read.load(Ordering::SeqCst) < before + sent && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let took = read.load(Ordering::SeqCst) - before;
    gate.open();
    drop(feed);
    reader.join().unwrap().unwrap();
    assert_eq!(
        took, sent,
        "the reader took {took} of the {sent} bytes the host sent while it waited to write to the host"
    );
}

// verifies: DEC-28
#[test]
fn a_node_that_does_not_say_it_took_the_saved_root_leaves_the_compiled_checkpoints_age_to_decide() {
    let dir = scratch_dir("silent");
    let later = common::anchor().at + 9 * 86_400;
    let database = common::kreivo_db(&pinned_genesis());
    rutent_reader_kreivo::state::save(
        &dir,
        &common::relay_db_at(later - 60),
        &database,
        &common::anchor().genesis_hash,
        &pinned_genesis(),
        &common::Host("host"),
    )
    .unwrap();
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let settings = Settings {
        state_dir: Some(dir.clone()),
        ..Settings::new(Some(later))
    };
    // `good_node` says nothing of the root it was started on.
    let node = good_node();
    let served = {
        let sink = sink.clone();
        std::thread::spawn(move || {
            serve(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                |_, _| Ok(node),
            )
        })
    };
    feed.send(frames(&[start(
        &pinned_genesis(),
        TrustRule::LightClient(Default::default()),
    )]))
    .unwrap();
    let call = wait_for(&sink, "a CheckSeal call", |f| match f {
        FromReader::CheckSeal { call, .. } => Some(*call),
        _ => None,
    });
    feed.send(frames(&[
        ToReader::SealChecked { call, holds: true },
        question(1, network_rules()),
    ]))
    .unwrap();
    let answer = wait_for(&sink, "an answer", |f| match f {
        FromReader::Answer { answer } => Some(answer.clone()),
        _ => None,
    });
    assert_eq!(why(&answer), "pins_stale");
    drop(feed);
    served.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: DEC-28
#[test]
fn a_save_whose_export_gets_no_answer_keeps_the_saved_state_whole_and_the_reader_closes_in_order() {
    let dir = scratch_dir("slow-save");
    save_a_state(&dir);
    let before = [
        std::fs::read(dir.join("state.json")).unwrap(),
        std::fs::read(dir.join("state.seal")).unwrap(),
    ];
    let (feed, input) = mpsc::channel();
    let sink = Sink::default();
    let settings = Settings {
        state_dir: Some(dir.clone()),
        save_every: Duration::from_millis(50),
        ..Settings::new(Some(now()))
    };
    // Its export fails, as the light client's does when it has not answered in time.
    let node = good_node();
    let served = {
        let sink = sink.clone();
        std::thread::spawn(move || {
            serve(
                Feed(input, Cursor::new(Vec::new())),
                sink,
                &settings,
                |_, _| Ok(node),
            )
        })
    };
    feed.send(frames(&[start(
        &pinned_genesis(),
        TrustRule::LightClient(Default::default()),
    )]))
    .unwrap();
    let call = wait_for(&sink, "a CheckSeal call", |f| match f {
        FromReader::CheckSeal { call, .. } => Some(*call),
        _ => None,
    });
    feed.send(frames(&[ToReader::SealChecked { call, holds: true }]))
        .unwrap();
    wait_for(&sink, "a failed save", |f| {
        matches!(f, FromReader::Log { line } if line.starts_with("the state was not saved: "))
            .then_some(())
    });
    // It still answers, and ends cleanly when the host's end of the wire closes.
    feed.send(frames(&[question(1, network_rules())])).unwrap();
    let answer = wait_for(&sink, "an answer", |f| match f {
        FromReader::Answer { answer } => Some(answer.clone()),
        _ => None,
    });
    assert_eq!(answer["answer"]["answer"], "network_rules");
    drop(feed);
    served.join().unwrap().unwrap();
    assert!(
        !read_all(&sink)
            .iter()
            .any(|f| matches!(f, FromReader::Seal { .. }))
    );
    let after = [
        std::fs::read(dir.join("state.json")).unwrap(),
        std::fs::read(dir.join("state.seal")).unwrap(),
    ];
    assert_eq!(before, after);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
