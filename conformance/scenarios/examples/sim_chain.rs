//! One simulated public network, as a process of its own (`T-030-02`, the public-rail order on the deployment): the
//! sim chain service. Test code only, never shipped, and never in a production profile.
//!
//! ```text
//! sim_chain --network <name> [--ingest <addr:port>] [--peer <addr:port>] [--until-stdin-closes]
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
//! didn't, and closes. (TLS in front of it is the deployment's.) On its standard output it prints one JSON line,
//! `{"ingest": "<addr>", "peer": "<addr>"}`, once both listen, and serves until it is killed, or, with `--until-stdin-closes`, until its standard input closes.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use rutent_conformance::sim::Movement;
use rutent_evidence::{Finality, NetworkRules, ReorgRule};
use rutent_scenarios::sim::readers::{Endpoints, peer_of};
use serde_json::json;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut network, mut ingest, mut peer) =
        (None, "127.0.0.1:0".to_owned(), "127.0.0.1:0".to_owned());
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
            other => panic!("unknown flag {other}"),
        }
    }
    let network = network.expect("--network <name>");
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
                let _ = take(&world, &network, stream);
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

/// One movement a provider reports: recorded by the network, or refused with why.
fn take(world: &Endpoints, network: &str, stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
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
    let (status, answer) = match serde_json::from_slice::<Movement>(&body) {
        Ok(movement) if movement.network == network => match world.record(network, &movement) {
            None => ("200 OK", json!({ "recorded": true })),
            Some(why) => (
                "422 Unprocessable Entity",
                json!({ "recorded": false, "refused": format!("{why:?}") }),
            ),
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
    write!(
        writer,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
        answer.len()
    )
}
