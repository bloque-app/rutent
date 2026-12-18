//! One simulated public network, as a process of its own (`T-030-02`, the public-rail order on the deployment): the
//! sim chain service. Test code only, never shipped, and never in a production profile.
//!
//! ```text
//! sim_chain --network <name> [--ingest <addr:port>] [--tls-cert <pem> --tls-key <pem>] [--peer <addr:port>] [--until-stdin-closes]
//! ```
//!
//! It keeps the network's record, and nothing else keeps it (the milestone reviewer's and the engineer's ruling of
//! 2026-12-07): a provider reports a movement to the network's ingest endpoint, and the network records it under the
//! movement's own id, in an append-only record. A reader reads the network at the peer endpoint, in the light client's
//! line protocol (one JSON-RPC request a line, one answer a line: `rutent_genesis`, `rutent_rules`,
//! `rutent_movementStatus`, `rutent_movementsIn`, `rutent_movementsTo`), exactly as the in-process scenarios' peers
//! answer it, so a movement the network never recorded is never confirmed, whatever a provider says it did.
//!
//! The ingest endpoint takes one HTTP/1.1 `POST` of a movement as JSON (`network`, `id`, `destination`, `asset`,
//! `amount`), answers `200` with `{"recorded": true}` where the network took it and `422` with the refusal where it
//! didn't, and closes. With `--tls-cert` and `--tls-key` (PEM files) the ingest speaks TLS, as a provider's egress calls
//! it (`https`, the name the leaf holds). On its standard output it prints one JSON line,
//! `{"ingest": "<addr>", "peer": "<addr>"}`, once both listen, and serves until it is killed, or, with `--until-stdin-closes`, until its standard
//! input closes.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use rutent_conformance::sim::Movement;
use rutent_evidence::{Finality, NetworkRules, ReorgRule};
use rutent_scenarios::sim::readers::{Endpoints, peer_of};
use serde_json::json;

/// How long a client of the ingest may take to send its request.
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut network, mut ingest, mut peer) =
        (None, "127.0.0.1:0".to_owned(), "127.0.0.1:0".to_owned());
    let (mut tls_cert, mut tls_key) = (None::<String>, None::<String>);
    let mut until_stdin_closes = false;
    while let Some(flag) = args.next() {
        if flag == "--until-stdin-closes" {
            until_stdin_closes = true;
            continue;
        }
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        match flag.as_str() {
            "--network" => network = Some(value),
            "--ingest" => ingest = value,
            "--peer" => peer = value,
            "--tls-cert" => tls_cert = Some(value),
            "--tls-key" => tls_key = Some(value),
            other => panic!("unknown flag {other}"),
        }
    }
    let network = network.expect("--network <name>");
    let tls = match (tls_cert, tls_key) {
        (None, None) => None,
        (Some(cert), Some(key)) => Some(tls_config(&cert, &key)),
        _ => panic!("--tls-cert and --tls-key go together"),
    };
    // Final at once, never undone: the network's rules, which the reader's listing states.
    let world = Endpoints::default();
    world.serve(
        &network,
        NetworkRules {
            finality: Finality::Instant,
            reorg: ReorgRule::Never,
        },
    );
    let host = peer_of(&network);

    let ingest = TcpListener::bind(&ingest).expect("the ingest address");
    let peer = TcpListener::bind(&peer).expect("the peer address");
    println!(
        "{}",
        json!({
            "ingest": ingest.local_addr().expect("an address").to_string(),
            "peer": peer.local_addr().expect("an address").to_string(),
        })
    );
    {
        let world = world.clone();
        let network = network.clone();
        thread::spawn(move || {
            for stream in ingest.incoming().flatten() {
                // One thread a connection, each with a read timeout: a client that stalls holds only itself.
                let (world, network, tls) = (world.clone(), network.clone(), tls.clone());
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
                    eprintln!("sim-chain: a connection to the ingest");
                    match tls {
                        None => {
                            let _ = take(&world, &network, stream);
                        }
                        Some(config) => {
                            let Ok(connection) = rustls::ServerConnection::new(config) else {
                                return;
                            };
                            let mut stream = rustls::StreamOwned::new(connection, stream);
                            if let Err(why) = take(&world, &network, &mut stream) {
                                eprintln!("sim-chain: the exchange failed: {why}");
                            }
                            stream.conn.send_close_notify();
                            let _ = stream.flush();
                        }
                    }
                });
            }
        });
    }
    {
        let world = world.clone();
        thread::spawn(move || {
            for stream in peer.incoming().flatten() {
                let world = world.clone();
                let host = host.clone();
                thread::spawn(move || {
                    let _ = answer(&world, &host, stream);
                });
            }
        });
    }
    // Served until killed: a process a supervisor starts has no standard input (`/dev/null`), which would end it at once
    // if it served until the input closed. With `--until-stdin-closes`, as a harness that owns the process wants, it
    // ends when its input does.
    if until_stdin_closes {
        let mut sink = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut sink);
    } else {
        loop {
            thread::park();
        }
    }
}

/// One light-client exchange: a request line in, an answer line out; silence where the network gives none.
fn answer(world: &Endpoints, host: &str, stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    let mut line = String::new();
    while reader.read_line(&mut line)? > 0 {
        if let Some(reply) = world.answer(host, line.trim_end()) {
            writer.write_all(reply.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        line.clear();
    }
    Ok(())
}

/// One movement a provider reports: recorded by the network, or refused with why. Each connection has a thread of its own and
/// a read timeout, so a client that stalls holds only itself.
fn take<S: Read + Write>(world: &Endpoints, network: &str, mut stream: S) -> std::io::Result<()> {
    let mut reader = BufReader::new(&mut stream);
    let mut length = 0usize;
    let mut line = String::new();
    // The request line and the headers, to the blank line.
    reader.read_line(&mut line)?;
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let header = line.trim_end().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length.min(1 << 20)];
    reader.read_exact(&mut body)?;
    drop(reader);
    let (status, answer) = match serde_json::from_slice::<Movement>(&body) {
        Ok(movement) if movement.network == network => match held(world, network, &movement) {
            // The network holds it already, as reported: a provider retrying after a lost answer is told so, with a 200.
            Some(true) => ("200 OK", json!({ "recorded": true, "already": true })),
            // The same id with other content: the record is append-only, so the network refuses it.
            Some(false) => (
                "422 Unprocessable Entity",
                json!({ "recorded": false, "refused": "the id is recorded with other content" }),
            ),
            None => match world.record(network, &movement) {
                None => ("200 OK", json!({ "recorded": true })),
                // A concurrent report of the same movement got there between the check and the record: the network
                // holds it as reported, so this one is told so, as the repeat above is.
                Some(_) if held(world, network, &movement) == Some(true) => {
                    ("200 OK", json!({ "recorded": true, "already": true }))
                }
                Some(why) => (
                    "422 Unprocessable Entity",
                    json!({ "recorded": false, "refused": format!("{why:?}") }),
                ),
            },
        },
        Ok(_) => (
            "422 Unprocessable Entity",
            json!({ "recorded": false, "refused": "another network" }),
        ),
        Err(_) => (
            "400 Bad Request",
            json!({ "recorded": false, "refused": "not a movement" }),
        ),
    };
    let answer = answer.to_string();
    // What the network was told and what it said, on the process's log: a test run's only view of its movements.
    eprintln!(
        "sim-chain: {status} {answer} for {}",
        String::from_utf8_lossy(&body)
    );
    write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
        answer.len()
    )
}

/// Whether the network holds `movement`'s id already: `Some(true)` as the same movement, `Some(false)` with other
/// content, `None` where it holds none under that id.
fn held(world: &Endpoints, network: &str, movement: &Movement) -> Option<bool> {
    use rutent_evidence::{MovementId, PublicNetwork as _, Status};
    let id = MovementId::new(movement.id.clone())?;
    let held = match world.network(network)?.status(&id) {
        Status::Pending(m) | Status::Final(m) => m,
        Status::Unknown | Status::ReorgedOut => return None,
    };
    Some(
        held.destination == movement.destination
            && held.asset == movement.asset
            && held.amount == movement.amount,
    )
}

/// The TLS configuration of the ingest: the leaf's chain and its key, from PEM files.
fn tls_config(cert: &str, key: &str) -> Arc<rustls::ServerConfig> {
    use rustls::pki_types::pem::PemObject as _;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(&std::fs::read(cert).expect("the certificate file"))
            .collect::<Result<_, _>>()
            .expect("a certificate chain");
    let key = PrivateKeyDer::from_pem_slice(&std::fs::read(key).expect("the key file"))
        .expect("a private key");
    Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .expect("a certificate and its key"),
    )
}
