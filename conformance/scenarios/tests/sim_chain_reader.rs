//! A reader reads the sim chain, and only the sim chain (`T-030-02`, the public-rail order on the deployment): the
//! simulated reader in light-client mode, run by a real reader host behind Core's own adapter, reads a simulated
//! network that a process of its own keeps (`examples/sim_chain.rs`). A movement the network recorded is confirmed;
//! one it never recorded is not, whatever a provider says it did, since a provider reaches the network only at its
//! ingest endpoint and nothing else tells the reader anything.

mod readers_support;

use std::io::{BufRead, BufReader, Read as _, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, ChildStdin, Command, Stdio};

use readers_support::{Plan, Read, Readers};
use rutent_contracts::reader::{Answered, Asked, Standing};
use rutent_contracts::router_api::Id;
use rutent_evidence::{Finality, NetworkRules, ReorgRule};
use rutent_scenarios::sim::readers::{Endpoints, listing_of};
use serde_json::{Value, json};

const NETWORK: &str = "sim-reserve-a-bank";

struct Chain {
    child: Child,
    _stdin: ChildStdin,
    ingest: String,
    peer: SocketAddr,
}

impl Drop for Chain {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The example beside the test binary, built into the target directory where a run of this test binary alone finds none.
fn program() -> std::path::PathBuf {
    let exe = std::env::current_exe().expect("this process's own path");
    let profile = exe.parent().and_then(|d| d.parent()).expect("a profile");
    let path = profile
        .join("examples")
        .join(format!("sim_chain{}", std::env::consts::EXE_SUFFIX));
    if !path.is_file() {
        let target = profile.parent().expect("a target directory");
        let mut build = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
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
}

fn start_chain() -> Chain {
    let mut child = Command::new(program())
        .args(["--network", NETWORK])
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
        _stdin: stdin,
        ingest: ready["ingest"].as_str().expect("an ingest").to_owned(),
        peer: ready["peer"]
            .as_str()
            .expect("a peer")
            .parse()
            .expect("a peer address"),
    }
}

/// A provider reports a movement at the chain's ingest endpoint, as the provider host's egress does.
fn report(chain: &Chain, id: &str, amount: &str) {
    let body = json!({
        "network": NETWORK, "id": id, "destination": "dest-acct", "asset": "COP", "amount": amount,
    })
    .to_string();
    let mut stream = TcpStream::connect(&chain.ingest).expect("the ingest endpoint");
    write!(
        stream,
        "POST / HTTP/1.1\r\nhost: {NETWORK}.chain.example\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("a request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("a response");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
}

fn readers(chain: &Chain) -> Readers {
    // The world's own record of the network is empty and never read: the reader's peer is the chain's.
    let world = Endpoints::default();
    world.serve(
        NETWORK,
        NetworkRules {
            finality: Finality::Instant,
            reorg: ReorgRule::Never,
        },
    );
    let mut plan = Plan::default();
    plan.peer.insert(NETWORK.to_owned(), chain.peer);
    Readers::start(&[listing_of(NETWORK)], world, &plan)
}

fn standing(readers: &Readers, movement: &str) -> Standing {
    let asked = Asked::MovementStatus {
        movement: Id::new(movement).expect("an id"),
    };
    match readers.ask(NETWORK, asked).1 {
        Read::Answered(Answered::MovementStatus { standing }) => standing,
        other => panic!("{movement}: {other:?}"),
    }
}

/// The reader passes its start-up checks against the chain (its identity and rules are the chain's), a movement the
/// chain recorded is final, and one it never recorded is unknown: the reader reads the network's record alone.
// verifies: REQ-ORD-39, DEC-28, REQ-ORD-33
#[test]
fn reader_confirms_what_the_sim_chain_recorded_and_nothing_a_provider_only_says() {
    let chain = start_chain();
    let readers = readers(&chain);

    // Nothing recorded yet: unknown, whatever a provider says it did.
    assert!(matches!(
        standing(&readers, "0xabc:0"),
        Standing::Unknown(_)
    ));

    // The provider's movement reaches the network at its ingest endpoint, and only then does the reader confirm it.
    report(&chain, "0xabc:0", "1000");
    assert!(
        matches!(standing(&readers, "0xabc:0"), Standing::Final(_)),
        "recorded and final under the network's rules"
    );
    // Another movement the network never recorded stays unknown beside it.
    assert!(matches!(
        standing(&readers, "0xdef:0"),
        Standing::Unknown(_)
    ));
}
