//! The reader's serving loop over in-memory pipes and a fake node (`T-031-02` part 7).

use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Asked, GenesisHash, NetworkIdentity, ReaderQuestion, RequestId, TrustRule,
};
use rutent_contracts::router_api::{Id, Timestamp, Version};
use rutent_reader_host::wire::{FromReader, ToReader, write_frame};
use rutent_reader_kreivo::pins::{self, PINS, sha256_hex};
use rutent_reader_kreivo::serve::{serve, serve_expecting};
use rutent_reader_kreivo::startup::Node;
use serde_json::Value;

struct Fake {
    genesis: String,
    metadata: Vec<u8>,
}

impl Node for Fake {
    fn genesis_hash(&mut self) -> Result<String, String> {
        Ok(self.genesis.clone())
    }
    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        Ok(self.metadata.clone())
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
    serve(Cursor::new(input), sink.clone(), now, |_, _| Ok(node)).unwrap();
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

fn good_node() -> Fake {
    Fake {
        genesis: pinned_genesis(),
        metadata: b"the metadata the fake node serves".to_vec(),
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
        start(&pinned_genesis(), TrustRule::LightClient(NoDetail {})),
        question(1, network_rules()),
    ]);
    let out = run(input, good_node(), Some(now()));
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
        start(&pinned_genesis(), TrustRule::LightClient(NoDetail {})),
        question(1, network_rules()),
    ]);
    let node = Fake {
        genesis: format!("0x{}", "ab".repeat(32)),
        metadata: Vec::new(),
    };
    let out = run(input, node, Some(now()));
    assert_eq!(why(answers(&out)[0]), "wrong_network");
}

// verifies: DEC-28
#[test]
fn a_host_that_names_another_genesis_is_refused_without_starting_the_client() {
    let other = format!("0x{}", "cd".repeat(32));
    let input = frames(&[
        start(&other, TrustRule::LightClient(NoDetail {})),
        question(1, network_rules()),
    ]);
    let sink = Sink::default();
    serve(
        Cursor::new(input),
        sink.clone(),
        Some(now()),
        |_, _| -> Result<Fake, String> { panic!("the client must not start") },
    )
    .unwrap();
    let out = read_all(&sink);
    assert_eq!(why(answers(&out)[0]), "wrong_network");
}

// verifies: DEC-28
#[test]
fn a_checked_reader_answers_its_rules_and_reads_no_movement_yet() {
    let input = frames(&[
        start(&pinned_genesis(), TrustRule::LightClient(NoDetail {})),
        question(1, network_rules()),
        question(
            2,
            Asked::MovementStatus {
                movement: Id::new("1-2-3").unwrap(),
            },
        ),
    ]);
    let node = good_node();
    let hash = sha256_hex(&node.metadata);
    let sink = Sink::default();
    serve_expecting(
        Cursor::new(input),
        sink.clone(),
        Some(now()),
        |e| rutent_reader_kreivo::startup::Expected {
            metadata_sha256: hash,
            ..e
        },
        |_, _| Ok(node),
    )
    .unwrap();
    let out = read_all(&sink);
    assert!(matches!(out[0], FromReader::Checked { .. }), "{out:?}");
    let answered = answers(&out);
    assert_eq!(answered[0]["answer"]["answer"], "network_rules");
    assert_eq!(
        answered[0]["answer"]["rules"]["finality"]["finality"],
        "checkpoint"
    );
    assert_eq!(why(answered[1]), "movement_not_read");
}

// verifies: DEC-28
#[test]
fn a_stale_checkpoint_refuses() {
    let pins = pins::parse(PINS).unwrap();
    let made = pins.iter().filter_map(|p| p.checkpoint_at).min().unwrap();
    let input = frames(&[
        start(&pinned_genesis(), TrustRule::LightClient(NoDetail {})),
        question(1, network_rules()),
    ]);
    let out = run(input, good_node(), Some(made + 90 * 86_400));
    assert_eq!(why(answers(&out)[0]), "pins_stale");
}

// verifies: DEC-28
#[test]
fn a_first_frame_that_is_not_a_start_is_an_error() {
    let input = frames(&[question(1, network_rules())]);
    let sink = Sink::default();
    let result = serve(
        Cursor::new(input),
        sink,
        Some(now()),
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
            start(&pinned_genesis(), TrustRule::LightClient(NoDetail {})),
            question(1, network_rules()),
        ]);
        let out = run(input, good_node(), clock);
        assert_eq!(why(answers(&out)[0]), label, "{clock:?}");
    }
}
