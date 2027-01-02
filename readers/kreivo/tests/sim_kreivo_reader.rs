//! The TEST-ONLY `sim-kreivo-reader` example (**simulated: trusts one local node, checks no proofs**): served over a
//! fake host that plays its one node, and held to where it may reach and to never being published.

// The example's own source, so its parts are tested as it has them.
#[path = "../examples/sim-kreivo-reader.rs"]
#[allow(dead_code)]
mod sim;

use std::io::{PipeReader, PipeWriter, pipe};
use std::path::{Path, PathBuf};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Answered, Asked, GenesisHash, NetworkIdentity, ReaderQuestion, RequestId, TrustRule,
};
use rutent_contracts::router_api::{Id, Timestamp, Version};
use rutent_reader_host::config::Protocol;
use rutent_reader_host::wire::{
    FromReader, OpenResult, ReceiveResult, ToReader, read_frame, write_frame,
};
use rutent_reader_kreivo::pins::{self, PINS};
use rutent_reader_kreivo::serve::serve;
use serde_json::{Value, json};

/// The pinned metadata's own bytes.
const METADATA: &[u8] = include_bytes!("fixtures/kreivo-metadata-41816076.scale");

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold("0x".to_owned(), |mut s, b| {
        s.push_str(&format!("{b:02x}"));
        s
    })
}

fn genesis() -> String {
    let pins = pins::parse(PINS).unwrap();
    pins::pin_of(&pins, "kreivo-light.json")
        .unwrap()
        .genesis_hash
        .clone()
}

/// What the host's end of the wire saw of one run of the reader.
struct Seen {
    opened: Vec<(Protocol, String, u16)>,
    closed: usize,
    checked: Option<NetworkIdentity>,
    answer: Answered,
    log: Vec<String>,
}

fn send(to: &mut PipeWriter, frame: &ToReader) {
    write_frame(to, &serde_json::to_vec(frame).unwrap()).unwrap();
}

/// The node's answer to the request in `message`, once it holds all of it, as a chunked HTTP response.
fn node_answers(message: &[u8], genesis: &str, metadata: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(message).ok()?;
    let (_, body) = text.split_once("\r\n\r\n")?;
    let asked: Value = serde_json::from_str(body).ok()?;
    let result = match asked["method"].as_str()? {
        "chainSpec_v1_genesisHash" => json!(genesis),
        "chain_getFinalizedHead" => json!(format!("0x{}", "11".repeat(32))),
        "state_getMetadata" => json!(hex(metadata)),
        other => panic!("the reader asked {other}"),
    };
    let body = json!({ "jsonrpc": "2.0", "id": asked["id"], "result": result }).to_string();
    let (a, b) = body.split_at(body.len() / 2);
    Some(
        format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
             {:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n",
            a.len(),
            b.len()
        )
        .into_bytes(),
    )
}

/// Serves the example's node on the real start-up checks, `genesis` and `metadata` being what its one node says, and
/// asks the network's rules.
fn run(node_genesis: String, metadata: Vec<u8>) -> Seen {
    let (reader_in, mut to_reader): (PipeReader, PipeWriter) = pipe().unwrap();
    let (mut from_reader, reader_out) = pipe().unwrap();
    let serving = std::thread::spawn(move || {
        serve(reader_in, reader_out, &sim::settings(), |link, _| {
            Ok(sim::SimNode::new(link))
        })
    });
    send(
        &mut to_reader,
        &ToReader::Start {
            reader: Id::new("sim-kreivo-reader").unwrap(),
            network: Id::new("sim-kreivo").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::GenesisHash {
                hash: GenesisHash::new(genesis()).unwrap(),
            },
            trust: TrustRule::LightClient(Default::default()),
            light_client: None,
        },
    );
    send(
        &mut to_reader,
        &ToReader::Question {
            question: ReaderQuestion {
                request: RequestId::from_random([1; 16]).unwrap(),
                reader: Id::new("sim-kreivo-reader").unwrap(),
                network: Id::new("sim-kreivo").unwrap(),
                deadline: Timestamp::new("2027-01-01T00:00:00Z").unwrap(),
                asked: Asked::NetworkRules(NoDetail {}),
            },
        },
    );
    let mut opened = Vec::new();
    let mut closed = 0;
    let mut checked = None;
    let mut log = Vec::new();
    let mut messages = std::collections::HashMap::<u64, Vec<u8>>::new();
    let answer = loop {
        let frame = read_frame(&mut from_reader, 1 << 20).unwrap().unwrap();
        match serde_json::from_slice::<FromReader>(&frame).unwrap() {
            FromReader::Open {
                call,
                protocol,
                host,
                port,
            } => {
                opened.push((protocol, host, port));
                let conn = opened.len() as u64;
                send(
                    &mut to_reader,
                    &ToReader::Opened {
                        call,
                        result: OpenResult::Open { conn },
                    },
                );
            }
            FromReader::Send { conn, bytes } => {
                let message = messages.entry(conn).or_default();
                message.extend(bytes);
                if let Some(response) = node_answers(message, &node_genesis, &metadata) {
                    for part in response.chunks(64 << 10) {
                        send(
                            &mut to_reader,
                            &ToReader::Received {
                                conn,
                                result: ReceiveResult::Bytes {
                                    bytes: part.to_vec(),
                                },
                            },
                        );
                    }
                }
            }
            FromReader::Close { .. } => closed += 1,
            FromReader::Checked { identity } => checked = Some(identity),
            FromReader::Log { line } => log.push(line),
            FromReader::Answer { answer } => {
                break serde_json::from_value::<Answered>(answer["answer"].clone()).unwrap();
            }
            other => panic!("the reader sent {other:?}"),
        }
    };
    drop(to_reader);
    serving.join().unwrap().unwrap();
    Seen {
        opened,
        closed,
        checked,
        answer,
        log,
    }
}

// verifies: DEC-28
#[test]
fn it_checks_the_pinned_genesis_and_metadata_and_reaches_its_one_address_alone() {
    let seen = run(genesis(), METADATA.to_vec());
    assert!(seen.checked.is_some(), "{:?}", seen.log);
    assert!(matches!(seen.answer, Answered::NetworkRules { .. }));
    assert!(!seen.opened.is_empty());
    assert_eq!(seen.closed, seen.opened.len(), "every connection is closed");
    for opened in &seen.opened {
        assert_eq!(
            opened,
            &(Protocol::P2p, "203.0.113.9".to_owned(), 8000),
            "one address, which routes nowhere outside a test host's sim_dial"
        );
    }
}

// verifies: DEC-28
#[test]
fn a_node_with_another_genesis_or_metadata_is_refused() {
    let other = run(format!("0x{}", "22".repeat(32)), METADATA.to_vec());
    assert!(other.checked.is_none());
    assert!(
        matches!(&other.answer, Answered::Unreadable { why } if why.as_str() == "wrong_network"),
        "{:?}",
        other.answer
    );
    let mut changed = METADATA.to_vec();
    changed.push(0);
    let other = run(genesis(), changed);
    assert!(other.checked.is_none());
    assert!(
        matches!(&other.answer, Answered::Unreadable { why } if why.as_str() == "wrong_metadata"),
        "{:?}",
        other.answer
    );
}

// verifies: DEC-28
#[test]
fn a_response_is_read_whole_or_not_at_all() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
    assert_eq!(sim::http_body(ok, false), Ok(Some(b"{}".to_vec())));
    assert_eq!(sim::http_body(&ok[..ok.len() - 1], false), Ok(None));
    assert!(sim::http_body(&ok[..ok.len() - 1], true).is_err());
    let cut = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n";
    assert_eq!(sim::http_body(cut, false), Ok(None));
    assert!(sim::http_body(cut, true).is_err());
    assert!(sim::http_body(b"HTTP/1.1 500 No\r\n\r\n", false).is_err());
}

/// The built example, beside this test's own binary.
fn built() -> PathBuf {
    let test = std::env::current_exe().unwrap();
    test.parent()
        .and_then(Path::parent)
        .unwrap()
        .join("examples/sim-kreivo-reader")
}

// verifies: DEC-28
#[test]
fn it_takes_no_address_from_an_argument_and_reads_no_setting() {
    for argument in ["127.0.0.1:9944", "--node=198.51.100.1:8000"] {
        let out = std::process::Command::new(built())
            .arg(argument)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("cargo test builds the examples");
        assert_eq!(out.status.code(), Some(2), "{argument}");
        assert!(out.stdout.is_empty(), "nothing is asked of the host");
    }
    let source = include_str!("../examples/sim-kreivo-reader.rs");
    for way in [
        "env::var",
        "env!(",
        "std::fs",
        "std::net",
        "TcpStream",
        "args()",
    ] {
        assert!(!source.contains(way), "the example has `{way}`");
    }
    assert!(source.contains(sim::LABEL));
    assert_eq!(
        sim::LABEL,
        "simulated: trusts one local node, checks no proofs"
    );
}

fn files(under: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(under).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(name.as_str(), ".git" | "target" | "node_modules") {
                files(&path, into);
            }
        } else {
            into.push(path);
        }
    }
}

/// Never shipped: what builds, packages or releases anything names it nowhere, it is no binary target and no package,
/// and no production list names it.
// verifies: DEC-28
#[test]
fn nothing_published_names_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    files(&root, &mut all);
    let mut held = 0;
    for path in &all {
        let relative = path.strip_prefix(&root).unwrap().to_string_lossy();
        let name = path.file_name().unwrap().to_string_lossy();
        let publishes = relative.starts_with(".github/")
            || name.starts_with("Dockerfile")
            || name.starts_with("Containerfile")
            || name.contains("compose")
            || name == "Cargo.toml"
            || name == "production.json";
        if !publishes {
            continue;
        }
        held += 1;
        let text = std::fs::read_to_string(path).unwrap();
        for spelled in ["sim-kreivo", "sim_kreivo"] {
            assert!(!text.contains(spelled), "{relative} names `{spelled}`");
        }
    }
    assert!(held > 20, "the walk found {held} files to hold");
    let manifest = std::fs::read_to_string(root.join("readers/kreivo/Cargo.toml")).unwrap();
    assert!(manifest.contains("publish = false"));
    assert!(
        !Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/bin")
            .exists()
    );
}
