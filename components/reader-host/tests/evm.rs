//! The first EVM network's reader (`T-031-03`): the real reader, `rutent-evm-reader`, run by the real host against
//! stand-in JSON-RPC nodes the test controls. The pool's quorum is the host's; the reader's finality depth, its
//! start-up checks and its reading of a movement are its own.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use rutent_contracts::reader::{
    Answered, Asked, ChainId, Depth, Finality, NetworkIdentity, ReaderAnswer, RpcEndpoint,
    Standing, TrustRule,
};
use rutent_contracts::router_api::Version;
use rutent_reader_host::ReaderConfig;
use serde_json::{Value, json};

const READY: Duration = Duration::from_secs(30);

/// The stand-in network's chain id, 424242, as `eth_chainId` gives it.
const CHAIN_ID: &str = "424242";

/// The movement every test reads: the first log of this transaction.
const TX: &str = "0x5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f";

/// Where it goes, the token it moves, and the block it is in.
const DEST: &str = "0x1111111111111111111111111111111111111111";
const OTHER: &str = "0x2222222222222222222222222222222222222222";
const TOKEN: &str = "0x3333333333333333333333333333333333333333";
const BLOCK: u64 = 10;

fn movement() -> String {
    format!("{TX}:0")
}

/// A stand-in node's view of its chain: its head, the receipts it has, and a receipt the movement moves to once the
/// node has answered for it, as a reorg that re-includes the transaction in another block between two reads.
#[derive(Clone, Default)]
struct Chain {
    head: u64,
    receipts: BTreeMap<String, Value>,
    moves_to: Option<Value>,
}

type Shared = Arc<Mutex<Chain>>;

/// A successful transaction whose first log is a transfer of `amount` of `TOKEN` to `to`, in block `BLOCK`.
fn receipt(to: &str, amount: u64) -> Value {
    json!({
        "transactionHash": TX,
        "blockHash": format!("0x{:064x}", BLOCK),
        "blockNumber": format!("{BLOCK:#x}"),
        "status": "0x1",
        "logs": [{
            "address": TOKEN,
            "blockNumber": format!("{BLOCK:#x}"),
            "logIndex": "0x0",
            "removed": false,
            "topics": [
                "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef",
                format!("0x{:0>64}", "4".repeat(40)),
                format!("0x{:0>64}", to.trim_start_matches("0x")),
            ],
            "data": format!("0x{amount:064x}"),
        }],
    })
}

/// A node at `head` that has the movement, sent to `to`.
fn chain(head: u64, to: &str) -> Shared {
    let mut chain = Chain {
        head,
        ..Chain::default()
    };
    chain.receipts.insert(TX.to_owned(), receipt(to, 1_000_000));
    Arc::new(Mutex::new(chain))
}

/// A stand-in JSON-RPC node over `chain`, as a real one answers the calls the reader makes.
fn node(chain: Shared) -> Answerer {
    Box::new(move |body: &str| {
        let request: Value =
            serde_json::from_str(body).map_err(|_| rutent_prov::egress::ConnectError::NoAnswer)?;
        let id = request["id"].clone();
        let mut chain = chain.lock().unwrap();
        let result = match request["method"].as_str() {
            Some("eth_chainId") => json!(format!("{:#x}", CHAIN_ID.parse::<u64>().unwrap())),
            Some("eth_getTransactionReceipt") => {
                let read = request["params"][0]
                    .as_str()
                    .and_then(|hash| chain.receipts.get(hash).cloned())
                    .unwrap_or(Value::Null);
                if let Some(moved) = chain.moves_to.take() {
                    chain.receipts.insert(TX.to_owned(), moved);
                }
                read
            }
            Some("eth_getBlockTransactionCountByNumber") => {
                let height = request["params"][0]
                    .as_str()
                    .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok());
                match height {
                    Some(h) if h <= chain.head => json!("0x1"),
                    _ => Value::Null,
                }
            }
            _ => {
                return ok(json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": "method not found"}}));
            }
        };
        ok(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    })
}

/// The pool: three endpoints, a quorum of two.
const POOL: [&str; 3] = [
    "https://rpc-a.evm.example",
    "https://rpc-b.evm.example",
    "https://rpc-c.evm.example",
];

fn host_of(endpoint: &str) -> &str {
    endpoint.split("://").nth(1).unwrap_or(endpoint)
}

/// The real EVM reader over `endpoints`, a quorum of two, at a depth of `confirmations`.
fn evm_reader(name: &str, endpoints: &[&str], confirmations: u32) -> ReaderConfig {
    ReaderConfig {
        name: id(name),
        network: id("evm-test"),
        version: Version::new("0.1.0").expect("a version"),
        identity: NetworkIdentity::ChainId {
            id: ChainId::new(CHAIN_ID).expect("a chain id"),
        },
        trust: TrustRule::RpcPool {
            endpoints: endpoints
                .iter()
                .map(|e| RpcEndpoint::new(*e).expect("an endpoint"))
                .collect(),
            quorum: 2,
        },
        program: PathBuf::from(env!("CARGO_BIN_EXE_rutent-evm-reader")),
        args: vec!["--confirmations".to_owned(), confirmations.to_string()],
        statement_key: listed_key(name),
        state_seal_key: None,
        state_dir: None,
        light_client: None,
        limits: limits(),
    }
}

/// A pool whose endpoints are the nodes given, by position; `None` is unreachable.
fn pool(nodes: [Option<Shared>; 3]) -> Arc<StubConnector> {
    let connector = Arc::new(StubConnector::default());
    set(&connector, nodes);
    connector
}

fn set(connector: &StubConnector, nodes: [Option<Shared>; 3]) {
    for (endpoint, chain) in POOL.iter().zip(nodes) {
        match chain {
            Some(chain) => connector.set(host_of(endpoint), node(chain)),
            None => connector.set(host_of(endpoint), failing()),
        }
    }
}

fn status(rig: &Rig, reader: &ReaderConfig) -> ReaderAnswer {
    ask(&rig.host, reader, status_of(&movement()))
}

/// Where the answer says the movement stands, if it says.
fn standing(answer: &ReaderAnswer) -> Option<&Standing> {
    match &answer.answer {
        Answered::MovementStatus { standing } => Some(standing),
        _ => None,
    }
}

fn is_final_to(answer: &ReaderAnswer, to: &str) -> bool {
    matches!(standing(answer), Some(Standing::Final(m))
        if m.destination.as_str() == to && m.asset.as_str() == TOKEN && m.amount.as_str() == "1000000")
}

// verifies: REQ-ORD-39, DEC-28
#[test]
fn evm_reader_answers_only_when_two_rpcs_of_its_pool_agree() {
    let reader = evm_reader("evm-agree", &POOL, 1);
    let connector = pool([Some(chain(20, DEST)), Some(chain(20, DEST)), None]);
    let rig = Rig::start(vec![reader.clone()], connector.clone(), &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));

    // Two of three agree: answered as they say.
    let answer = status(&rig, &reader);
    assert!(is_final_to(&answer, DEST), "{answer:?}");

    // One alone answers: too few, whatever it says.
    set(&connector, [Some(chain(20, DEST)), None, None]);
    assert_eq!(
        unreadable(&status(&rig, &reader)),
        Some("too_few_rpc_answers")
    );

    // Two agree against one that says otherwise: answered as the two say.
    set(
        &connector,
        [
            Some(chain(20, DEST)),
            Some(chain(20, OTHER)),
            Some(chain(20, DEST)),
        ],
    );
    let answer = status(&rig, &reader);
    assert!(is_final_to(&answer, DEST), "{answer:?}");

    // A movement no node has is unknown, on their agreeing that it is.
    let unknown = ask(
        &rig.host,
        &reader,
        status_of(&format!("0x{}:0", "9".repeat(64))),
    );
    assert!(
        matches!(standing(&unknown), Some(Standing::Unknown(_))),
        "{unknown:?}"
    );

    // Matching a segment's transaction needs the holding account's address, which the question doesn't carry.
    let tied = ask(
        &rig.host,
        &reader,
        Asked::MovementOf {
            transaction: id("tx-1"),
            asset: id(TOKEN),
            amount: rutent_contracts::router_api::Amount::new("1000000".to_owned())
                .expect("an amount"),
            to: Some(id(DEST)),
            from: Some(id(OTHER)),
            reported: None,
        },
    );
    assert_eq!(unreadable(&tied), Some("holding_address_unknown"));
}

// verifies: DEC-28
#[test]
fn evm_reader_with_disagreeing_rpcs_is_unreadable() {
    let reader = evm_reader("evm-disagree", &POOL, 1);
    let third = chain(20, DEST);
    third.lock().unwrap().receipts.insert(
        TX.to_owned(),
        receipt("0x5555555555555555555555555555555555555555", 1_000_000),
    );
    // Each node says the movement went somewhere else, or one is down and the two left disagree.
    let connector = pool([Some(chain(20, DEST)), Some(chain(20, OTHER)), Some(third)]);
    let rig = Rig::start(vec![reader.clone()], connector.clone(), &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    assert_eq!(
        unreadable(&status(&rig, &reader)),
        Some("rpc_answers_disagree")
    );
    set(
        &connector,
        [Some(chain(20, DEST)), Some(chain(20, OTHER)), None],
    );
    assert_eq!(
        unreadable(&status(&rig, &reader)),
        Some("rpc_answers_disagree")
    );
    // They agree on the receipt but not on the block that makes it final: not final, and not pending either, since a
    // question the pool didn't agree on stands behind nothing.
    set(
        &connector,
        [Some(chain(20, DEST)), Some(chain(5, DEST)), None],
    );
    let deep = evm_reader("evm-deep", &POOL, 3);
    let rig = Rig::start(vec![deep.clone()], connector, &[]);
    assert!(rig.host.wait_ready(&deep.name, READY));
    let answer = status(&rig, &deep);
    assert!(unreadable(&answer).is_some(), "{answer:?}");
}

// verifies: DEC-28
#[test]
fn evm_network_listed_with_a_wss_rpc_endpoint_fails_its_start_up_check() {
    let listed = evm_reader(
        "evm-wss",
        &[
            "https://rpc-a.evm.example",
            "wss://rpc-b.evm.example",
            "https://rpc-c.evm.example",
        ],
        1,
    );
    let control = evm_reader("evm-https", &POOL, 1);
    let connector = pool([
        Some(chain(20, DEST)),
        Some(chain(20, DEST)),
        Some(chain(20, DEST)),
    ]);
    let rig = Rig::start(vec![listed.clone(), control.clone()], connector, &[]);

    // The same pool over https alone passes, and declares its rules.
    assert!(rig.host.wait_ready(&control.name, READY));
    let rules = ask(&rig.host, &control, network_rules());
    assert!(
        matches!(&rules.answer, Answered::NetworkRules { .. }),
        "{rules:?}"
    );

    // With a wss endpoint it never passes: its rules, Core's start-up check, are unreadable, and so is all else.
    assert!(!rig.host.wait_ready(&listed.name, Duration::from_secs(3)));
    let rules = ask(&rig.host, &listed, network_rules());
    assert!(unreadable(&rules).is_some(), "{rules:?}");
    assert!(unreadable(&status(&rig, &listed)).is_some());
    let log = rig.host.log(&listed.name);
    assert!(
        log.iter()
            .any(|line| line.contains("start-up check failed") && line.contains("wss")),
        "{log:?}"
    );
}

// verifies: REQ-ORD-39, DEC-13
#[test]
fn evm_reader_answers_final_only_at_the_listed_confirmations_on_two_agreeing_rpcs() {
    // A depth of 3: the movement's block, 10, and two more.
    let reader = evm_reader("evm-depth", &POOL, 3);
    let (a, b, c) = (chain(11, DEST), chain(11, DEST), chain(11, DEST));
    let connector = pool([Some(a.clone()), Some(b.clone()), Some(c.clone())]);
    let rig = Rig::start(vec![reader.clone()], connector, &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));

    // It declares the depth it was given, for Core to hold to the node's confirmations.
    let rules = ask(&rig.host, &reader, network_rules());
    let Answered::NetworkRules { rules } = &rules.answer else {
        panic!("{rules:?}");
    };
    assert_eq!(
        rules.finality,
        Finality::Confirmations {
            count: Depth::new(3).expect("a depth")
        }
    );

    // Two blocks deep everywhere: pending.
    let answer = status(&rig, &reader);
    assert!(
        matches!(standing(&answer), Some(Standing::Pending(m)) if m.destination.as_str() == DEST),
        "{answer:?}"
    );

    // Three deep on one node alone: still pending, since two agree it isn't.
    a.lock().unwrap().head = 12;
    let answer = status(&rig, &reader);
    assert!(
        matches!(standing(&answer), Some(Standing::Pending(_))),
        "{answer:?}"
    );

    // Three deep on two: final.
    b.lock().unwrap().head = 12;
    let answer = status(&rig, &reader);
    assert!(is_final_to(&answer, DEST), "{answer:?}");

    // Then the pool no longer has it: reorged out, since this reader saw it.
    for node in [&a, &b, &c] {
        node.lock().unwrap().receipts.clear();
    }
    let answer = status(&rig, &reader);
    assert!(
        matches!(standing(&answer), Some(Standing::ReorgedOut(_))),
        "{answer:?}"
    );
}

/// The receipt's second read, once the movement's block is deep enough, is what ties "deep enough" to "still in that
/// block": a movement the pool moves to another block between the two reads is unreadable, not final at the old one.
// verifies: REQ-ORD-39, DEC-13
#[test]
fn evm_reader_with_a_movement_moved_while_it_reads_is_unreadable() {
    let reader = evm_reader("evm-moved", &POOL, 3);
    let mut moved = receipt(DEST, 1_000_000);
    moved["blockHash"] = json!(format!("0x{:064x}", BLOCK + 1));
    moved["blockNumber"] = json!(format!("{:#x}", BLOCK + 1));
    moved["logs"][0]["blockNumber"] = json!(format!("{:#x}", BLOCK + 1));
    let (a, b, c) = (chain(12, DEST), chain(12, DEST), chain(12, DEST));
    for node in [&a, &b, &c] {
        node.lock().unwrap().moves_to = Some(moved.clone());
    }
    let connector = pool([Some(a), Some(b), Some(c)]);
    let rig = Rig::start(vec![reader.clone()], connector, &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    assert_eq!(
        unreadable(&status(&rig, &reader)),
        Some("movement_moved_while_read")
    );
    // Read again, the pool agrees on the new block, one short of the depth: pending.
    let answer = status(&rig, &reader);
    assert!(
        matches!(standing(&answer), Some(Standing::Pending(_))),
        "{answer:?}"
    );
}

/// A movement's id has one spelling, the transaction hash in lowercase hex and the transaction's own log index with no
/// leading zeros, and any other spelling of the same transfer is unknown to the reader (the review agent's review of
/// `T-031-03`, M1): Core keys a movement by its id, so an upper-case spelling answered final would let one transfer
/// prove two segments. The canonical spelling is final; the same transfer spelled otherwise is unknown.
// verifies: REQ-ORD-38
#[test]
fn evm_reader_answers_a_non_canonical_movement_id_unknown() {
    let reader = evm_reader("evm-canonical", &POOL, 1);
    let connector = pool([Some(chain(20, DEST)), Some(chain(20, DEST)), None]);
    let rig = Rig::start(vec![reader.clone()], connector, &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    assert!(is_final_to(&status(&rig, &reader), DEST));
    let hex = TX.trim_start_matches("0x");
    for spelling in [
        format!("0x{}:0", hex.to_uppercase()),
        format!("0X{hex}:0"),
        format!("0x{}{}{}:0", &hex[..1], hex[1..2].to_uppercase(), &hex[2..]),
        format!("{TX}:00"),
    ] {
        let answer = ask(&rig.host, &reader, status_of(&spelling));
        assert!(
            matches!(standing(&answer), Some(Standing::Unknown(_))),
            "{spelling}: {answer:?}"
        );
    }
}
