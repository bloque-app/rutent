//! The sim chain service (`T-030-02`, the public-rail order on the deployment): one simulated public network as a
//! process of its own, which alone keeps the network's record. A provider's report of a movement reaches it at its ingest
//! endpoint; a reader reads the network at its peer endpoint. What a reader is told is the network's record and never
//! a provider's word: a movement the network didn't record is never confirmed.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};

use serde_json::{Value, json};

mod readers_support;

const NETWORK: &str = "sim-reserve-a-bank";

struct Chain {
    child: Child,
    _stdin: Option<ChildStdin>,
    ingest: String,
    peer: String,
}

impl Drop for Chain {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The example beside the test binary, which a full `cargo test` builds before it runs a test; for a run of this test
/// binary alone, built once here into the target directory the test runs from.
fn program() -> std::path::PathBuf {
    static FOUND: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let exe = std::env::current_exe().expect("this process's own path");
            let profile = exe.parent().and_then(|d| d.parent()).expect("a profile");
            let path = profile
                .join("examples")
                .join(format!("sim_chain{}", std::env::consts::EXE_SUFFIX));
            if !path.is_file() {
                // The target directory this test runs from: `CARGO_TARGET_DIR` where it is set, else the one the
                // running binary's profile directory is in.
                let target = std::env::var_os("CARGO_TARGET_DIR")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| profile.parent().expect("a target directory").to_path_buf());
                let mut build =
                    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
                build
                    .args([
                        "build",
                        "--quiet",
                        "--example",
                        "sim_chain",
                        "--manifest-path",
                    ])
                    .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
                    .arg("--target-dir")
                    .arg(target);
                if profile.file_name().is_some_and(|p| p == "release") {
                    build.arg("--release");
                }
                assert!(
                    build.status().expect("cargo runs").success(),
                    "sim_chain builds"
                );
            }
            assert!(path.is_file(), "{} isn't built", path.display());
            path
        })
        .clone()
}

fn start() -> Chain {
    start_with(&[])
}

fn start_with(extra: &[&str]) -> Chain {
    let mut child = Command::new(program())
        .args(["--network", NETWORK, "--until-stdin-closes"])
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the sim chain starts");
    let stdin = child.stdin.take().expect("its input");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("its output"))
        .read_line(&mut line)
        .expect("its ready line");
    let ready: Value = serde_json::from_str(&line).expect("a ready line");
    Chain {
        child,
        _stdin: Some(stdin),
        ingest: ready["ingest"]
            .as_str()
            .expect("an ingest address")
            .to_owned(),
        peer: ready["peer"].as_str().expect("a peer address").to_owned(),
    }
}

/// A provider reports `movement` at the ingest endpoint: the response's status line and its body.
fn report(chain: &Chain, movement: &Value) -> (String, Value) {
    let body = movement.to_string();
    let mut stream = TcpStream::connect(&chain.ingest).expect("the ingest endpoint");
    write!(
        stream,
        "POST / HTTP/1.1\r\nhost: {NETWORK}.chain.example\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("a request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("a response");
    let (head, body) = response.split_once("\r\n\r\n").expect("a response");
    (
        head.lines().next().unwrap_or_default().to_owned(),
        serde_json::from_str(body).expect("a JSON body"),
    )
}

/// A reader asks the peer endpoint one question: the network's answer.
fn ask(chain: &Chain, method: &str, params: Value) -> Value {
    let mut stream = TcpStream::connect(&chain.peer).expect("the peer endpoint");
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    writeln!(stream, "{request}").expect("a request");
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .expect("an answer");
    serde_json::from_str::<Value>(&line).expect("a JSON answer")["result"].clone()
}

fn movement(id: &str, amount: &str) -> Value {
    json!({
        "network": NETWORK, "id": id, "destination": "dest-acct", "asset": "COP", "amount": amount,
    })
}

/// A movement a provider reports is recorded by the network and read back from it, final; one the network never
/// recorded is never confirmed, however the question is put.
// verifies: REQ-ORD-33, REQ-AUD-4
#[test]
fn network_confirms_only_the_movements_it_recorded() {
    let chain = start();
    let (status, answer) = report(&chain, &movement("0xabc:0", "1000"));
    assert_eq!(
        (status.as_str(), &answer["recorded"]),
        ("HTTP/1.1 200 OK", &json!(true))
    );

    let standing = ask(&chain, "rutent_movementStatus", json!(["0xabc:0"]));
    assert_eq!(standing["status"], "final", "{standing}");
    let tied = ask(&chain, "rutent_movementsIn", json!(["0xabc"]));
    assert_eq!(tied, json!(["0xabc:0"]));

    // The recorded movement is also the one to its destination of its amount, and no other amount is.
    assert_eq!(
        ask(&chain, "rutent_movementsTo", json!(["dest-acct", "1000"])),
        json!(["0xabc:0"])
    );

    // A transaction the network never recorded: unknown, tied to nothing, and no amount at that destination.
    let unknown = ask(&chain, "rutent_movementStatus", json!(["0xdef:0"]));
    assert_ne!(unknown["status"], "final", "{unknown}");
    assert_eq!(
        ask(&chain, "rutent_movementsIn", json!(["0xdef"])),
        json!([])
    );
    assert_eq!(
        ask(&chain, "rutent_movementsTo", json!(["dest-acct", "7"])),
        json!([])
    );
}

/// The record is append-only and the ingest refuses what isn't a movement of this network.
// verifies: REQ-AUD-4
#[test]
fn ingest_takes_only_movements_of_its_network_and_records_each_once() {
    let chain = start();
    let (status, _) = report(&chain, &json!({ "not": "a movement" }));
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let mut other = movement("0x1:0", "5");
    other["network"] = "another-network".into();
    let (status, _) = report(&chain, &other);
    assert_eq!(status, "HTTP/1.1 422 Unprocessable Entity");
    assert_ne!(
        ask(&chain, "rutent_movementStatus", json!(["0x1:0"]))["status"],
        "final"
    );
    // The same movement reported twice is one in the record, and the repeat is told it is there: a provider retrying
    // after a lost answer reads a 200, not a refusal.
    let (status, first) = report(&chain, &movement("0x2:0", "9"));
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(first["already"], Value::Null);
    let (status, repeat) = report(&chain, &movement("0x2:0", "9"));
    assert_eq!(
        (status.as_str(), &repeat["already"]),
        ("HTTP/1.1 200 OK", &json!(true))
    );
    assert_eq!(
        ask(&chain, "rutent_movementsIn", json!(["0x2"])),
        json!(["0x2:0"])
    );
    // The same id with other figures is refused (422), and changes nothing the network recorded: the record is
    // append-only, so only the original is read back.
    let (status, refused) = report(&chain, &movement("0x2:0", "99999"));
    assert_eq!(status, "HTTP/1.1 422 Unprocessable Entity");
    assert_eq!(refused["recorded"], json!(false));
    assert_eq!(
        ask(&chain, "rutent_movementsIn", json!(["0x2"])),
        json!(["0x2:0"])
    );
    assert_eq!(
        ask(&chain, "rutent_movementsTo", json!(["dest-acct", "9"])),
        json!(["0x2:0"])
    );
    assert_eq!(
        ask(&chain, "rutent_movementsTo", json!(["dest-acct", "99999"])),
        json!([])
    );
}

/// A client that connects and sends nothing holds only its own connection: a second report is taken meanwhile.
// verifies: REQ-AUD-4
#[test]
fn stalled_client_does_not_block_another_report() {
    let chain = start();
    let _stalled = TcpStream::connect(&chain.ingest).expect("the ingest endpoint");
    let (status, answer) = report(&chain, &movement("0x3:0", "3"));
    assert_eq!(
        (status.as_str(), &answer["recorded"]),
        ("HTTP/1.1 200 OK", &json!(true))
    );
}

/// A scratch directory of this test's own, private to its user, with a name no one can guess, removed when it drops (so
/// when a test fails too): the leaf's key is in it.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt as _;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "rutent-sim-chain-tls-{}-{nonce:x}",
            std::process::id()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .expect("a private directory");
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// With a leaf and its key the ingest speaks TLS, as a provider's egress calls it: the client here is the platform's own
/// egress connector (`rutent_prov::egress::TlsConnector`), so a refusal is the egress rule itself (`REQ-MDL-8`). A client
/// that trusts the CA and names what the leaf holds has its movement recorded, and the peer then confirms it; one that
/// trusts another CA, and one that trusts this CA but names another host, are refused at the handshake and record nothing.
// verifies: REQ-MDL-8
#[test]
fn ingest_over_tls_records_a_movement_only_for_the_egress_connector_that_verifies_the_leaf() {
    use readers_support::TestCa;
    use rutent_contracts::module_interface::{Host, Scheme};
    use rutent_prov::egress::{
        ConnectError, Connector as _, Dial, Header, Method, Request, TlsConnector,
    };

    let name = format!("{NETWORK}.chain.example");
    let ca = TestCa::new();
    let leaf = ca.issue(&name, rcgen::ExtendedKeyUsagePurpose::ServerAuth);
    let scratch = Scratch::new();
    let (cert, key) = (scratch.0.join("leaf.pem"), scratch.0.join("leaf.key.pem"));
    std::fs::write(&cert, &leaf.chain_pem).expect("the leaf");
    std::fs::write(&key, &leaf.key_pem).expect("its key");
    let chain = start_with(&[
        "--tls-cert",
        cert.to_str().expect("a path"),
        "--tls-key",
        key.to_str().expect("a path"),
    ]);

    // A report as the egress layer makes one: the platform's connector, trusting `trusting`'s CA, dialling the ingest
    // under the declared host `host`.
    let post = |trusting: &TestCa, host: &str, movement: &Value| {
        let connector = TlsConnector::new(trusting.pem().as_bytes()).expect("roots");
        let host = Host::new(host.to_owned()).expect("a host");
        let dial = Dial {
            scheme: Scheme::Https,
            name: &host,
            to: chain.ingest.parse().expect("an address"),
            due: None,
            pin: None,
        };
        let request = Request::new(
            Method::Post,
            "/".to_owned(),
            vec![Header::plain("content-type", "application/json")],
            movement.to_string().into_bytes(),
        )
        .expect("a request");
        connector.exchange(&dial, &request)
    };
    let answer = post(&ca, &name, &movement("0xtls:0", "42")).expect("an answer");
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(
        ask(&chain, "rutent_movementStatus", json!(["0xtls:0"]))["status"],
        "final"
    );
    // A client that trusts another CA is refused at the handshake, and the network records nothing for it.
    assert!(matches!(
        post(&TestCa::other(), &name, &movement("0xno:0", "7")),
        Err(ConnectError::NotVerified)
    ));
    // One that trusts this CA but expects another name is refused too: the leaf holds one name.
    assert!(matches!(
        post(&ca, "another.chain.example", &movement("0xname:0", "7")),
        Err(ConnectError::NotVerified)
    ));
    for refused in ["0xno:0", "0xname:0"] {
        assert_ne!(
            ask(&chain, "rutent_movementStatus", json!([refused]))["status"],
            "final",
            "{refused}"
        );
    }
}

/// Started as a supervisor starts a process, with no standard input, it keeps serving: the peer still answers after a
/// second. (It ended at once when it served until its input closed.)
// verifies: REQ-OPS-4
#[test]
fn chain_started_with_no_standard_input_keeps_serving() {
    let mut child = Command::new(program())
        .args(["--network", NETWORK])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the sim chain starts");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("its output"))
        .read_line(&mut line)
        .expect("its ready line");
    let ready: Value = serde_json::from_str(&line).expect("a ready line");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(
        child.try_wait().expect("a status").is_none(),
        "it still runs after a second"
    );
    let chain = Chain {
        child,
        _stdin: None,
        ingest: ready["ingest"]
            .as_str()
            .expect("an ingest address")
            .to_owned(),
        peer: ready["peer"].as_str().expect("a peer address").to_owned(),
    };
    assert_eq!(
        ask(&chain, "rutent_movementsIn", json!(["0xabc"])),
        json!([])
    );
}
