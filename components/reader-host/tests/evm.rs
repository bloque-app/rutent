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
    client(chain, |_, _| {})
}

/// A stand-in node over `chain` on a client of its own, which `dress`es each answer it gives a call of a method as that
/// client does: fields of its own added, some left out, hex in another case.
fn client(chain: Shared, dress: impl Fn(&str, &mut Value) + Send + Sync + 'static) -> Answerer {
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
            Some("eth_blockNumber") => json!(format!("{:#x}", chain.head)),
            // The logs of the token's contract and the topics asked, in the blocks asked, as a node filters them.
            Some("eth_getLogs") => {
                let filter = &request["params"][0];
                let number = |key: &str| {
                    filter[key]
                        .as_str()
                        .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())
                };
                let (low, high) = (
                    number("fromBlock").unwrap_or(0),
                    number("toBlock").unwrap_or(u64::MAX),
                );
                let wanted = filter["topics"].as_array().cloned().unwrap_or_default();
                let mut logs = Vec::new();
                for (hash, receipt) in &chain.receipts {
                    for log in receipt["logs"].as_array().into_iter().flatten() {
                        let block = log["blockNumber"]
                            .as_str()
                            .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())
                            .unwrap_or(0);
                        let address = log["address"].as_str().unwrap_or_default();
                        let topics = log["topics"].as_array().cloned().unwrap_or_default();
                        let matches = (low..=high).contains(&block)
                            && filter["address"]
                                .as_str()
                                .is_none_or(|a| a.eq_ignore_ascii_case(address))
                            && wanted.iter().enumerate().all(|(i, t)| {
                                t.is_null()
                                    || topics.get(i).and_then(Value::as_str).is_some_and(|got| {
                                        t.as_str().is_some_and(|t| t.eq_ignore_ascii_case(got))
                                    })
                            });
                        if matches {
                            let mut log = log.clone();
                            log["transactionHash"] = json!(hash);
                            logs.push(log);
                        }
                    }
                }
                json!(logs)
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
        let mut answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
        dress(request["method"].as_str().unwrap_or_default(), &mut answer);
        ok(answer)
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

/// A client that adds a receipt's gas figures and a field of its own chain's, leaves out each log's `removed` and its
/// index, spells hashes and the token's address in upper case, and pads its quantities with zeros: what a node of
/// another client than the first answers for the same chain.
fn another_client(method: &str, answer: &mut Value) {
    let result = &mut answer["result"];
    match method {
        "eth_getTransactionReceipt" if result.is_object() => {
            result["effectiveGasPrice"] = json!("0x3b9aca00");
            result["cumulativeGasUsed"] = json!("0x5208");
            result["type"] = json!("0x2");
            result["l1Fee"] = json!("0x10");
            let hash = result["blockHash"].as_str().unwrap().to_ascii_uppercase();
            result["blockHash"] = json!(hash.replacen("0X", "0x", 1));
            result["blockNumber"] = json!(format!("0x{BLOCK:04x}"));
            for log in result["logs"].as_array_mut().unwrap() {
                let log = log.as_object_mut().unwrap();
                log.remove("removed");
                log.remove("logIndex");
                let address = log["address"].as_str().unwrap()[2..].to_ascii_uppercase();
                log.insert("address".into(), json!(format!("0x{address}")));
            }
        }
        "eth_chainId" | "eth_blockNumber" => {
            let digits = result.as_str().unwrap()[2..].to_owned();
            *result = json!(format!("0x00{digits}"));
        }
        _ => {}
    }
}

// verifies: DEC-28
#[test]
fn two_endpoints_with_different_clients_agree_on_one_receipt() {
    // Two nodes of the same chain on different clients, the third down: their whole answers differ, the fields the
    // reader reads don't, so the pool agrees and the movement is final as they both say.
    let reader = evm_reader("evm-clients", &POOL, 1);
    let connector = Arc::new(StubConnector::default());
    connector.set(host_of(POOL[0]), node(chain(20, DEST)));
    connector.set(host_of(POOL[1]), client(chain(20, DEST), another_client));
    connector.set(host_of(POOL[2]), failing());
    let rig = Rig::start(vec![reader.clone()], connector.clone(), &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    let answer = status(&rig, &reader);
    assert!(is_final_to(&answer, DEST), "{answer:?}");

    // A third client that adds fields of yet another kind agrees with both.
    connector.set(host_of(POOL[0]), failing());
    connector.set(
        host_of(POOL[2]),
        client(chain(20, DEST), |method, answer| {
            if method == "eth_getTransactionReceipt" && answer["result"].is_object() {
                answer["result"]["logsBloom"] = json!(format!("0x{}", "0".repeat(512)));
                answer["result"]["from"] = json!(OTHER);
            }
        }),
    );
    let answer = status(&rig, &reader);
    assert!(is_final_to(&answer, DEST), "{answer:?}");
}

// verifies: DEC-28, REQ-ORD-39
#[test]
fn endpoints_that_differ_on_a_field_the_reader_reads_disagree() {
    let reader = evm_reader("evm-fields", &POOL, 1);
    let connector = pool([Some(chain(20, DEST)), Some(chain(20, DEST)), None]);
    let rig = Rig::start(vec![reader.clone()], connector.clone(), &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    assert!(is_final_to(&status(&rig, &reader), DEST));

    // Each a node whose receipt differs from the first's on one field the reader reads, or leaves it out.
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 9] = [
        ("status", |r| r["status"] = json!("0x0")),
        ("block number", |r| r["blockNumber"] = json!("0xb")),
        ("block hash", |r| {
            r["blockHash"] = json!(format!("0x{:064x}", BLOCK + 1));
        }),
        ("a log's address", |r| {
            r["logs"][0]["address"] = json!(OTHER)
        }),
        ("a log's topic", |r| {
            r["logs"][0]["topics"][1] = json!(format!("0x{:0>64}", "5".repeat(40)));
        }),
        ("a log's data", |r| {
            r["logs"][0]["data"] = json!(format!("0x{:064x}", 999_999));
        }),
        ("a log's position", |r| {
            let first = r["logs"][0].clone();
            r["logs"].as_array_mut().unwrap().insert(0, first);
        }),
        ("the status, left out", |r| {
            r.as_object_mut().unwrap().remove("status");
        }),
        ("the block hash, in no form of a hash", |r| {
            r["blockHash"] = json!("0x1234");
        }),
    ];
    for (field, change) in changes {
        let other = chain(20, DEST);
        let mut receipt = receipt(DEST, 1_000_000);
        change(&mut receipt);
        other
            .lock()
            .unwrap()
            .receipts
            .insert(TX.to_owned(), receipt);
        set(&connector, [Some(chain(20, DEST)), Some(other), None]);
        assert_eq!(
            unreadable(&status(&rig, &reader)),
            Some("rpc_answers_disagree"),
            "{field}"
        );
    }

    // Two nodes that both leave out the status agree on nothing: a field left out is never taken as agreement.
    let without_status = || {
        let shared = chain(20, DEST);
        shared
            .lock()
            .unwrap()
            .receipts
            .get_mut(TX)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("status");
        shared
    };
    set(
        &connector,
        [Some(without_status()), Some(without_status()), None],
    );
    assert_eq!(
        unreadable(&status(&rig, &reader)),
        Some("rpc_answers_disagree")
    );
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

/// The holding account's address on the network, a wallet every order resting there shares.
const HOLDING: &str = "0xa1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";

/// The segment's provider's sending address.
const SENDER: &str = "0x4444444444444444444444444444444444444444";

/// Someone else's address, sending dust or a stand-in transfer to the holding account.
const STRANGER: &str = "0x5555555555555555555555555555555555555555";

/// A transfer log of `amount` of `TOKEN` from `from` to `to`, in block `block`.
fn transfer(from: &str, to: &str, amount: u64, block: u64) -> Value {
    json!({
        "address": TOKEN,
        "blockNumber": format!("{block:#x}"),
        "logIndex": "0x7",
        "removed": false,
        "topics": [
            "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef",
            format!("0x{:0>64}", from.trim_start_matches("0x")),
            format!("0x{:0>64}", to.trim_start_matches("0x")),
        ],
        "data": format!("0x{amount:064x}"),
    })
}

/// A successful transaction `hash` in block `block` whose own logs are `logs`.
fn transaction(hash: &str, block: u64, logs: Vec<Value>) -> Value {
    json!({
        "transactionHash": hash,
        "blockHash": format!("0x{block:064x}"),
        "blockNumber": format!("{block:#x}"),
        "status": "0x1",
        "logs": logs,
    })
}

/// A transaction hash, `n` repeated, in the canonical spelling.
fn hash(n: char) -> String {
    format!("0x{}", n.to_string().repeat(64))
}

/// A node at block 20 holding `receipts`, each by its hash.
fn holding(receipts: &[(String, Value)]) -> Shared {
    let mut chain = Chain {
        head: 20,
        ..Chain::default()
    };
    for (hash, receipt) in receipts {
        chain.receipts.insert(hash.clone(), receipt.clone());
    }
    Arc::new(Mutex::new(chain))
}

/// A segment's question: `amount` of `TOKEN` reaching `to` from `from`, where named, in the transaction `reported`,
/// at its log position where given.
fn of(
    reported: Option<(&str, Option<u32>)>,
    to: Option<&str>,
    from: Option<&str>,
    amount: &str,
) -> Asked {
    Asked::MovementOf {
        transaction: id("tx-seg"),
        asset: id(TOKEN),
        amount: rutent_contracts::router_api::Amount::new(amount.to_owned()).expect("an amount"),
        to: to.map(id),
        from: from.map(id),
        reported: reported.map(|(hash, log_position)| {
            rutent_contracts::provider_role::PublicTransaction {
                hash: hash.to_owned(),
                log_position,
            }
        }),
    }
}

/// The movement an answer ties, by its id and destination; `None` for none.
fn tied(answer: &ReaderAnswer) -> Option<(String, String)> {
    match &answer.answer {
        Answered::MovementOf {
            movement,
            ambiguous: None,
        } => movement
            .as_ref()
            .map(|t| (t.id.as_str().to_owned(), t.destination.as_str().to_owned())),
        other => panic!("not a movement tied or none: {other:?}"),
    }
}

/// The candidates an ambiguous answer names, and whether it says there are more.
fn candidates(answer: &ReaderAnswer) -> (Vec<String>, bool) {
    match &answer.answer {
        Answered::MovementOf {
            movement: None,
            ambiguous: Some(ambiguous),
        } => (
            ambiguous
                .candidates
                .iter()
                .map(|c| c.as_str().to_owned())
                .collect(),
            ambiguous.more,
        ),
        other => panic!("not ambiguous: {other:?}"),
    }
}

/// A rig over three agreeing nodes holding `receipts`.
fn rig_holding(name: &str, receipts: &[(String, Value)]) -> (Rig, ReaderConfig) {
    let reader = evm_reader(name, &POOL, 1);
    let nodes = [holding(receipts), holding(receipts), holding(receipts)];
    let rig = Rig::start(vec![reader.clone()], pool(nodes.map(Some)), &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    (rig, reader)
}

/// The reader verifies the transaction the segment's provider reported itself (`T-031-09` (5)): the transfer in it of
/// the asset to the holding address, of at least the amount, is the segment's movement, named by its transaction's own
/// log index. A transfer in it to another address isn't, nor is one of less than the amount; a reported transaction
/// holding no such transfer ties none.
// verifies: REQ-ORD-39, DEC-13
#[test]
fn evm_reader_ties_the_reported_transactions_transfer_to_the_holding_address() {
    let paid = hash('a');
    let elsewhere = hash('b');
    let (rig, reader) = rig_holding(
        "evm-reported",
        &[
            (
                paid.clone(),
                transaction(
                    &paid,
                    10,
                    vec![
                        transfer(SENDER, OTHER, 5, 10),
                        transfer(SENDER, HOLDING, 1_000_000, 10),
                    ],
                ),
            ),
            (
                elsewhere.clone(),
                transaction(&elsewhere, 11, vec![transfer(SENDER, OTHER, 1_000_000, 11)]),
            ),
        ],
    );
    let ask_of = |asked| ask(&rig.host, &reader, asked);
    assert_eq!(
        tied(&ask_of(of(
            Some((&paid, None)),
            Some(HOLDING),
            None,
            "1000000"
        ))),
        Some((format!("{paid}:1"), HOLDING.to_owned()))
    );
    // At least the amount: a segment of less is tied to the same transfer.
    assert_eq!(
        tied(&ask_of(of(
            Some((&paid, None)),
            Some(HOLDING),
            None,
            "999999"
        ))),
        Some((format!("{paid}:1"), HOLDING.to_owned()))
    );
    // More than the transfer carried, another recipient, or a transaction with no transfer to it: none.
    assert_eq!(
        tied(&ask_of(of(
            Some((&paid, None)),
            Some(HOLDING),
            None,
            "1000001"
        ))),
        None
    );
    assert_eq!(
        tied(&ask_of(of(
            Some((&elsewhere, None)),
            Some(HOLDING),
            None,
            "1000000"
        ))),
        None
    );
    // A withdrawal from a customer's account names neither address: the reported transaction alone, its one transfer
    // of the asset of at least the amount.
    assert_eq!(
        tied(&ask_of(of(Some((&elsewhere, None)), None, None, "1000000"))),
        Some((format!("{elsewhere}:0"), OTHER.to_owned()))
    );
    // A reported hash in another spelling is no transaction of the reader's.
    let upper = format!("0x{}", "A".repeat(64));
    assert_eq!(
        tied(&ask_of(of(
            Some((&upper, None)),
            Some(HOLDING),
            None,
            "1000000"
        ))),
        None
    );
}

/// Anyone can send the shared holding wallet a dust transfer of the same token, which with the address alone would
/// match every segment there (the review of plan PR #375, H1). Matched by its reported transaction, a segment's answer
/// never sees another transaction's transfer, so dust changes nothing; and a segment that reported the dust's hash has
/// no movement of its amount there.
// verifies: DEC-13
#[test]
fn dust_transfer_to_the_shared_holding_wallet_never_matches_another_segments_reported_transaction()
{
    let paid = hash('c');
    let dust = hash('d');
    let (rig, reader) = rig_holding(
        "evm-dust",
        &[
            (
                paid.clone(),
                transaction(&paid, 10, vec![transfer(SENDER, HOLDING, 1_000_000, 10)]),
            ),
            (
                dust.clone(),
                transaction(&dust, 12, vec![transfer(STRANGER, HOLDING, 1, 12)]),
            ),
        ],
    );
    let ask_of = |asked| ask(&rig.host, &reader, asked);
    assert_eq!(
        tied(&ask_of(of(
            Some((&paid, None)),
            Some(HOLDING),
            None,
            "1000000"
        ))),
        Some((format!("{paid}:0"), HOLDING.to_owned()))
    );
    assert_eq!(
        tied(&ask_of(of(
            Some((&dust, None)),
            Some(HOLDING),
            None,
            "1000000"
        ))),
        None
    );
}

/// With no transaction reported, the reader ties a transfer only by the fallback (`T-031-09` (6)): the transfer of the
/// asset from the sender to the holding address of exactly the amount, the one alone in its window. A stranger's
/// transfer of the same amount isn't the sender's, nor is the sender's transfer of another amount; a second equal
/// transfer makes the answer ambiguous, naming both, for this segment alone.
// verifies: DEC-13
#[test]
fn evm_reader_without_a_reported_transaction_ties_only_a_unique_match_by_sender_and_exact_amount() {
    let paid = hash('e');
    let stranger = hash('f');
    let more = hash('9');
    let mut receipts = vec![
        (
            paid.clone(),
            transaction(&paid, 10, vec![transfer(SENDER, HOLDING, 1_000_000, 10)]),
        ),
        (
            stranger.clone(),
            transaction(
                &stranger,
                11,
                vec![transfer(STRANGER, HOLDING, 1_000_000, 11)],
            ),
        ),
        (
            more.clone(),
            transaction(&more, 12, vec![transfer(SENDER, HOLDING, 1_000_001, 12)]),
        ),
    ];
    let (rig, reader) = rig_holding("evm-fallback", &receipts);
    let asked = of(None, Some(HOLDING), Some(SENDER), "1000000");
    assert_eq!(
        tied(&ask(&rig.host, &reader, asked.clone())),
        Some((format!("{paid}:0"), HOLDING.to_owned()))
    );
    drop(rig);

    let twin = hash('8');
    receipts.push((
        twin.clone(),
        transaction(&twin, 13, vec![transfer(SENDER, HOLDING, 1_000_000, 13)]),
    ));
    let (rig, reader) = rig_holding("evm-fallback-twin", &receipts);
    let (named, more) = candidates(&ask(&rig.host, &reader, asked));
    assert_eq!(
        named.into_iter().collect::<std::collections::BTreeSet<_>>(),
        [format!("{paid}:0"), format!("{twin}:0")]
            .into_iter()
            .collect()
    );
    assert!(!more);
}

/// Several transfers in one reported transaction that match equally, with no log position reported, leave the segment's
/// answer ambiguous, naming each; with its log position, the one at it is tied (`T-031-09` (5), (7)).
// verifies: REQ-ORD-39, DEC-13
#[test]
fn evm_reader_names_the_candidates_of_an_ambiguous_reported_transaction() {
    let batch = hash('7');
    let (rig, reader) = rig_holding(
        "evm-batch",
        &[(
            batch.clone(),
            transaction(
                &batch,
                10,
                vec![
                    transfer(SENDER, HOLDING, 1_000_000, 10),
                    transfer(SENDER, HOLDING, 1_000_000, 10),
                ],
            ),
        )],
    );
    let (named, more) = candidates(&ask(
        &rig.host,
        &reader,
        of(Some((&batch, None)), Some(HOLDING), None, "1000000"),
    ));
    assert_eq!(named, [format!("{batch}:0"), format!("{batch}:1")]);
    assert!(!more);
    assert_eq!(
        tied(&ask(
            &rig.host,
            &reader,
            of(Some((&batch, Some(1))), Some(HOLDING), None, "1000000")
        )),
        Some((format!("{batch}:1"), HOLDING.to_owned()))
    );
}
