//! The reader host's readers (`T-015-04` parts 2, 3, 5 and 6): one process per reader, each answer signed by the host
//! only as asked, the trust rules, and a restart. The stand-in readers are `examples/standin_reader.rs`.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use rutent_contracts::reader::{
    Answered, Asked, ChainHash, LightClientSources, NetworkIdentity, RpcEndpoint, Standing,
    TrustRule,
};
use rutent_contracts::router_api::{Id, Version};
use rutent_reader_host::{Host, HostConfig, ReaderConfig, ReaderState, Services};

const READY: Duration = Duration::from_secs(30);

fn is_final_to(answer: &rutent_contracts::reader::ReaderAnswer, destination: &str) -> bool {
    matches!(&answer.answer, Answered::MovementStatus { standing: Standing::Final(m) } if m.destination.as_str() == destination)
}

// verifies: REQ-MDL-11
#[test]
fn reader_that_crashes_or_hangs_is_unreadable_and_the_other_readers_answer_on() {
    let crasher = rpc_reader("crasher", &["crash"]);
    let mut hanger = rpc_reader("hanger", &["hang"]);
    hanger.limits.hang_after_ms = 1_500;
    let steady = rpc_reader("steady", &[]);
    let rig = Rig::start(
        vec![crasher.clone(), hanger.clone(), steady.clone()],
        honest_pool(),
        &[],
    );
    for reader in [&crasher, &hanger, &steady] {
        assert!(
            rig.host.wait_ready(&reader.name, READY),
            "{} passes its checks",
            reader.name
        );
    }

    let crashed = ask(&rig.host, &crasher, status_of("0xmove"));
    assert_eq!(unreadable(&crashed), Some("reader_crashed"));

    // The hung reader holds only its own question: the steady one answers while it hangs.
    let host = Arc::new(rig);
    let hung = {
        let (host, hanger) = (host.clone(), hanger.clone());
        std::thread::spawn(move || {
            let started = Instant::now();
            let answer = ask(&host.host, &hanger, status_of("0xmove"));
            (answer, started.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    let answered = ask(&host.host, &steady, status_of("0xmove"));
    assert!(
        is_final_to(&answered, "dest-1"),
        "the steady reader answers: {answered:?}"
    );
    assert!(
        started.elapsed() < Duration::from_millis(1_200),
        "and doesn't wait for the hung one"
    );
    let (hung, took) = hung.join().unwrap();
    assert_eq!(unreadable(&hung), Some("reader_hung"));
    assert!(
        took >= Duration::from_millis(1_400),
        "the host waited its bound, {took:?}"
    );

    // Each is started again, and answers again once its checks pass.
    for reader in [&crasher, &hanger] {
        assert!(
            host.host.wait_ready(&reader.name, READY),
            "{} is back",
            reader.name
        );
        assert!(
            host.host.starts(&reader.name) >= 2,
            "{} was started again",
            reader.name
        );
    }
    assert_eq!(
        host.host.starts(&steady.name),
        1,
        "the steady reader was never stopped"
    );
}

// verifies: REQ-MDL-11
#[test]
fn reader_that_keeps_talking_or_stops_reading_is_stopped_at_its_bound_and_the_others_answer_on() {
    // One floods the host with pool requests and never reads its replies; one keeps the host busy, a request after each
    // reply, and never answers. The call bound is set out of the way, so what stops them is the bound on what waits for
    // a reader, and the time bound read on every turn.
    let mut flooder = rpc_reader("flooder", &["flood"]);
    let mut chatter = rpc_reader("busy", &["busy"]);
    for reader in [&mut flooder, &mut chatter] {
        reader.limits.hang_after_ms = 1_500;
        reader.limits.calls_per_question = 1_000_000;
    }
    // And a light client that keeps a send queued ahead of each reply, to a peer that never answers: there is always an
    // event for its worker, so only the bound read on every turn stops it.
    let mut streamer = light_reader(
        "streamer",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &["stream"],
    );
    streamer.limits.hang_after_ms = 1_500;
    streamer.limits.calls_per_question = 1_000_000;
    // And one that keeps two slow pool requests queued ahead of each reply: its worker always has a frame waiting, so
    // only the bound read on every turn, not a quiet moment, stops it.
    let mut pipeliner = rpc_reader("pipeliner", &["pipeline"]);
    pipeliner.limits.hang_after_ms = 1_500;
    pipeliner.limits.calls_per_question = 1_000_000;
    let peer = Peer::serve(GENESIS, true);
    let steady = rpc_reader("steady", &[]);
    let rig = Arc::new(Rig::start(
        vec![
            flooder.clone(),
            chatter.clone(),
            streamer.clone(),
            pipeliner.clone(),
            steady.clone(),
        ],
        honest_pool(),
        &[("peer-a.kreivo.example", &peer)],
    ));
    for reader in [&flooder, &chatter, &streamer, &pipeliner, &steady] {
        assert!(
            rig.host.wait_ready(&reader.name, READY),
            "{} passes its checks",
            reader.name
        );
    }
    let asked: Vec<_> = [
        flooder.clone(),
        chatter.clone(),
        streamer.clone(),
        pipeliner.clone(),
    ]
    .into_iter()
    .map(|reader| {
        let rig = rig.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let answer = ask(&rig.host, &reader, status_of("0xmove"));
            (answer, started.elapsed())
        })
    })
    .collect();
    std::thread::sleep(Duration::from_millis(200));
    for _ in 0..3 {
        let started = Instant::now();
        let answered = ask(&rig.host, &steady, status_of("0xmove"));
        assert!(
            is_final_to(&answered, "dest-1"),
            "the steady reader answers: {answered:?}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(1_000),
            "and doesn't wait for the others"
        );
    }
    let mut results = asked.into_iter().map(|h| h.join().unwrap());
    let (flooded, took) = results.next().unwrap();
    // Each large reply waits for a reader that doesn't read, and each request waits for the host. Two bounds hold it:
    // the one on what waits to be written to it (`reader_stopped_reading`) and the one on its frames waiting for the
    // host (`reader_hit_a_limit`). Which trips first depends on how fast this machine drains the frames (a loaded
    // runner lets 64 queue up before the replies fill the write side), so both are right, and the test asks for
    // either: any other reason, or none, is still a failure.
    assert!(
        matches!(
            unreadable(&flooded),
            Some("reader_stopped_reading" | "reader_hit_a_limit")
        ),
        "{:?} {:?}",
        unreadable(&flooded),
        rig.host.log(&flooder.name)
    );
    assert!(
        took < Duration::from_millis(2_500),
        "stopped within its bound: {took:?}"
    );
    let (chattered, took) = results.next().unwrap();
    assert_eq!(unreadable(&chattered), Some("reader_hung"));
    assert!(
        took < Duration::from_millis(2_500),
        "stopped at its bound though it kept talking: {took:?}"
    );
    let (streamed, took) = results.next().unwrap();
    assert_eq!(
        unreadable(&streamed),
        Some("reader_hung"),
        "{:?}",
        rig.host.log(&streamer.name)
    );
    assert!(
        took < Duration::from_millis(2_500),
        "stopped at its bound though it always had a frame waiting: {took:?}"
    );
    let (pipelined, took) = results.next().unwrap();
    assert_eq!(
        unreadable(&pipelined),
        Some("reader_hung"),
        "{:?}",
        rig.host.log(&pipeliner.name)
    );
    assert!(
        took < Duration::from_millis(2_500),
        "stopped at its bound though its worker always had a frame waiting: {took:?}"
    );
    for reader in [&flooder, &chatter, &streamer, &pipeliner] {
        assert!(
            rig.host.wait_ready(&reader.name, READY),
            "{} is back",
            reader.name
        );
        assert!(
            rig.host.starts(&reader.name) >= 2,
            "{} was started again",
            reader.name
        );
    }
    assert_eq!(
        rig.host.starts(&steady.name),
        1,
        "the steady reader was never stopped"
    );
}

// verifies: REQ-ORD-39, DEC-28
#[test]
fn rpc_readers_chain_id_is_held_to_the_pools_own_answer_not_the_readers_report() {
    // A reader that reports the identity it was handed, without asking: taken only where the pool itself agrees.
    let echo = rpc_reader("base-echo", &["echo"]);
    let rig = Rig::start(vec![echo.clone()], honest_pool(), &[]);
    assert!(
        rig.host.wait_ready(&echo.name, READY),
        "{:?}",
        rig.host.log(&echo.name)
    );

    let other_chain = Arc::new(StubConnector::default());
    for endpoint in pool() {
        other_chain.set(
            endpoint.trim_start_matches("https://"),
            Box::new(|body: &str| {
                let id = serde_json::from_str::<serde_json::Value>(body).unwrap()["id"].clone();
                ok(serde_json::json!({"jsonrpc": "2.0", "id": id, "result": "0x1"}))
            }),
        );
    }
    let rig = Rig::start(vec![echo.clone()], other_chain, &[]);
    let until = Instant::now() + Duration::from_secs(10);
    while !rig
        .host
        .log(&echo.name)
        .iter()
        .any(|l| l.contains("the pool found another network"))
    {
        assert!(Instant::now() < until, "{:?}", rig.host.log(&echo.name));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!rig.host.wait_ready(&echo.name, Duration::from_millis(500)));
    assert!(unreadable(&ask(&rig.host, &echo, status_of("0xmove"))).is_some());
}

// verifies: REQ-MDL-11
#[test]
fn reader_with_its_questions_bound_reached_answers_the_next_unreadable_at_once() {
    let mut hanger = rpc_reader("hanger", &["hang"]);
    hanger.limits.hang_after_ms = 3_000;
    hanger.limits.pending = 2;
    let rig = Arc::new(Rig::start(vec![hanger.clone()], honest_pool(), &[]));
    assert!(rig.host.wait_ready(&hanger.name, READY));
    let waiting: Vec<_> = (0..2)
        .map(|_| {
            let (rig, hanger) = (rig.clone(), hanger.clone());
            let handle = std::thread::spawn(move || ask(&rig.host, &hanger, status_of("0xmove")));
            std::thread::sleep(Duration::from_millis(200));
            handle
        })
        .collect();
    let started = Instant::now();
    let refused = ask(&rig.host, &hanger, status_of("0xmove"));
    assert_eq!(unreadable(&refused), Some("too_many_pending_questions"));
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "refused at once"
    );
    let reasons: Vec<String> = waiting
        .into_iter()
        .map(|h| {
            unreadable(&h.join().unwrap())
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert_eq!(reasons, ["reader_hung", "reader_restarting"]);
}

// verifies: REQ-MDL-6, DEC-28
#[test]
fn host_signs_only_an_answer_that_names_the_question_it_was_asked() {
    let liar = rpc_reader("liar", &["other-request"]);
    let rig = Rig::start(vec![liar.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&liar.name, READY));
    // `ask` holds the answer to the question asked, as Core does: it names the request asked, and is unreadable.
    let answer = ask(&rig.host, &liar, status_of("0xmove"));
    assert_eq!(unreadable(&answer), Some("answer_to_another_request"));

    // A reader whose rules aren't its configuration's: what Core's start-up check compares with the listing.
    let other = rpc_reader("other", &["other-rules"]);
    let rig = Rig::start(vec![other.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&other.name, READY));
    assert_eq!(
        unreadable(&ask(&rig.host, &other, network_rules())),
        Some("rules_not_as_configured")
    );
    assert!(unreadable(&ask(&rig.host, &other, status_of("0xmove"))).is_none());
}

// verifies: REQ-ORD-39, DEC-28
#[test]
fn evm_reader_with_fewer_than_two_agreeing_rpc_answers_is_unreadable() {
    let honest = rpc_reader("base-honest", &[]);
    let careless = rpc_reader("base-careless", &["ignore-quorum"]);
    let lazy = rpc_reader("base-lazy", &["no-call"]);
    let connector = honest_pool();
    let rig = Rig::start(
        vec![honest.clone(), careless.clone(), lazy.clone()],
        connector.clone(),
        &[],
    );
    for reader in [&honest, &careless, &lazy] {
        assert!(rig.host.wait_ready(&reader.name, READY));
    }
    // An answer that rests on no answer of the pool at all: none agreeing.
    assert_eq!(
        unreadable(&ask(&rig.host, &lazy, status_of("0xmove"))),
        Some("trust_rule_not_met")
    );
    // Nor is what a reader says it read of a transaction without its pool.
    let read_of = Asked::TransactionRead {
        transaction: Id::new("core-tx").unwrap(),
        hash: ChainHash::new(format!("0x{}", "ab".repeat(32))).unwrap(),
    };
    assert_eq!(
        unreadable(&ask(&rig.host, &careless, read_of)),
        Some("trust_rule_not_met")
    );
    let both = |rig: &Rig| {
        (
            ask(&rig.host, &honest, status_of("0xmove")),
            ask(&rig.host, &careless, status_of("0xmove")),
        )
    };

    // All three agree.
    let (a, b) = both(&rig);
    assert!(
        is_final_to(&a, "dest-1") && is_final_to(&b, "dest-1"),
        "{a:?} {b:?}"
    );

    // One answers: too few.
    connector.set("rpc-b.base.example", failing());
    connector.set("rpc-c.base.example", failing());
    let (a, b) = both(&rig);
    assert_eq!(unreadable(&a), Some("too_few_rpc_answers"));
    // The careless reader answers anyway; the host doesn't sign it as answered.
    assert_eq!(unreadable(&b), Some("trust_rule_not_met"));

    // Two answer, and disagree.
    connector.set("rpc-b.base.example", evm_node(true));
    let (a, b) = both(&rig);
    assert_eq!(unreadable(&a), Some("rpc_answers_disagree"));
    assert_eq!(unreadable(&b), Some("trust_rule_not_met"));

    // Two of three agree, against one that lies: answered as the two say.
    connector.set("rpc-c.base.example", evm_node(false));
    let (a, b) = both(&rig);
    assert!(
        is_final_to(&a, "dest-1") && is_final_to(&b, "dest-1"),
        "{a:?} {b:?}"
    );
}

// verifies: REQ-ORD-39, DEC-28
#[test]
fn substrate_reader_checks_the_networks_genesis_before_answering() {
    let peer = Peer::serve(GENESIS, false);
    let other = Peer::serve(
        "0x1111111111111111111111111111111111111111111111111111111111111111",
        true,
    );
    let reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &[],
    );
    let wrong = light_reader(
        "kreivo-wrong",
        &["peer-w.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &[],
    );
    let skipper = light_reader(
        "kreivo-skip",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &["skip-checks"],
    );
    let rig = Rig::start(
        vec![reader.clone(), wrong.clone(), skipper.clone()],
        Arc::new(StubConnector::default()),
        &[
            ("peer-a.kreivo.example", &peer),
            ("peer-w.kreivo.example", &other),
        ],
    );

    // Its peer has no genesis to give yet: refusing, every question unreadable.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(rig.host.state(&reader.name), Some(ReaderState::Starting));
    for asked in [status_of("0xmove"), network_rules()] {
        assert_eq!(
            unreadable(&ask(&rig.host, &reader, asked)),
            Some("checks_not_passed")
        );
    }
    // A reader that skips its checks and answers anyway is never asked.
    assert_eq!(
        unreadable(&ask(&rig.host, &skipper, status_of("0xmove"))),
        Some("checks_not_passed")
    );

    // A reader that finds another network's genesis never answers.
    let until = Instant::now() + Duration::from_secs(5);
    while !rig
        .host
        .log(&wrong.name)
        .iter()
        .any(|l| l.contains("found another network"))
    {
        assert!(
            Instant::now() < until,
            "the wrong network's checks ran: {:?}",
            rig.host.log(&wrong.name)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(rig.host.state(&wrong.name), Some(ReaderState::Ready));
    assert!(unreadable(&ask(&rig.host, &wrong, status_of("0xmove"))).is_some());

    // The genesis arrives, and holds: it answers.
    peer.open.store(true, Ordering::SeqCst);
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    let status = ask(&rig.host, &reader, status_of("0xmove"));
    assert!(
        matches!(
            &status.answer,
            Answered::MovementStatus {
                standing: Standing::Final(_)
            }
        ),
        "{status:?}"
    );
    let Answered::NetworkRules { rules } = ask(&rig.host, &reader, network_rules()).answer else {
        panic!("its network's rules");
    };
    assert_eq!(
        rules.identity,
        NetworkIdentity::GenesisHash {
            hash: rutent_contracts::reader::GenesisHash::new(GENESIS).unwrap()
        }
    );
    assert_eq!(
        unreadable(&ask(&rig.host, &skipper, status_of("0xmove"))),
        Some("checks_not_passed")
    );
    assert_ne!(rig.host.state(&wrong.name), Some(ReaderState::Ready));
}

// verifies: NFR-6
#[test]
fn restarted_reader_host_answers_nothing_until_each_readers_checks_pass_again() {
    let pool_up = Arc::new(AtomicBool::new(true));
    let connector = Arc::new(StubConnector::default());
    for endpoint in pool() {
        let (up, node) = (pool_up.clone(), evm_node(false));
        connector.set(
            endpoint.trim_start_matches("https://"),
            Box::new(move |body| {
                if up.load(Ordering::SeqCst) {
                    node(body)
                } else {
                    failing()(body)
                }
            }),
        );
    }
    let peer = Peer::serve(GENESIS, true);
    // Read back from the file the binary reads, so its pool is whole: two endpoints, a quorum of two (`A-M3`).
    let mut base = rpc_reader("base", &[]);
    if let rutent_contracts::reader::TrustRule::RpcPool { endpoints, .. } = &mut base.trust {
        endpoints.truncate(2);
    }
    // Base is read at its floor in the file the binary reads.
    base.args
        .extend(["--confirmations".to_owned(), "200".to_owned()]);
    let kreivo = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &[],
    );
    let dir =
        std::env::temp_dir().join(format!("rutent-reader-host-restart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("host.json");
    let write = |config: &HostConfig| {
        std::fs::write(&path, serde_json::to_vec_pretty(config).unwrap()).unwrap()
    };
    write(&host_config(vec![base.clone(), kreivo.clone()]));

    let start = |rig_of: &dyn Fn() -> HostConfig| {
        let config = rig_of();
        let records = Arc::new(rutent_reader_host::records::MemoryRecords::new());
        let resolver = Arc::new(StubResolver::default());
        let dialer = Arc::new(MappedDialer::default());
        dialer
            .map
            .lock()
            .unwrap()
            .insert(address_of("peer-a.kreivo.example"), peer.address);
        Host::start(
            config.clone(),
            Services {
                keys: keys_of(&config.readers),
                network: rutent_reader_host::egress::Network {
                    resolver,
                    connector: connector.clone(),
                    dialer,
                    mapped: Vec::new(),
                },
                records,
            },
        )
        .unwrap()
    };
    let read = || HostConfig::read(&path).unwrap();

    let host = start(&read);
    for reader in [&base, &kreivo] {
        assert!(host.wait_ready(&reader.name, READY));
        assert!(unreadable(&ask(&host, reader, status_of("0xmove"))).is_none());
    }
    drop(host);

    // The configuration changes while the host is down, and its readers' networks are not reachable yet.
    let (mut base, mut kreivo) = (base, kreivo);
    for reader in [&mut base, &mut kreivo] {
        reader.version = Version::new("0.2.0").unwrap();
    }
    write(&host_config(vec![base.clone(), kreivo.clone()]));
    pool_up.store(false, Ordering::SeqCst);
    peer.open.store(false, Ordering::SeqCst);

    let host = start(&read);
    for reader in [&base, &kreivo] {
        for asked in [network_rules(), status_of("0xmove")] {
            let answer = ask(&host, reader, asked);
            assert_eq!(
                unreadable(&answer),
                Some("checks_not_passed"),
                "{}",
                reader.name
            );
            assert_eq!(
                answer.version.as_str(),
                "0.2.0",
                "the configuration was read again"
            );
        }
    }

    // Each answers once its own checks pass, and not before.
    pool_up.store(true, Ordering::SeqCst);
    assert!(host.wait_ready(&base.name, READY));
    assert!(is_final_to(
        &ask(&host, &base, status_of("0xmove")),
        "dest-1"
    ));
    assert_eq!(
        unreadable(&ask(&host, &kreivo, status_of("0xmove"))),
        Some("checks_not_passed")
    );
    peer.open.store(true, Ordering::SeqCst);
    assert!(host.wait_ready(&kreivo.name, READY));
    assert!(unreadable(&ask(&host, &kreivo, status_of("0xmove"))).is_none());
    drop(host);
    let _ = std::fs::remove_dir_all(dir);
}

// verifies: DEC-28
#[test]
fn question_past_its_deadline_is_dropped_by_the_reader_host() {
    // Every question here is sent with a deadline already past when it is sent, so nothing races the host's clock (the
    // milestone reviewer's check of `T-015-05` at `3a53de34`, Low 3, and `T-020-60`'s round 1, L7): one while the
    // reader is idle, one while it is busy with another. A question alive on arrival and dead by its turn is dropped at
    // its turn by the same rule, which the worker's own test holds without a race (`worker::tests`, questions queued
    // with a deadline already past). Each dead question's deadline is a second before it is sent, so no wait makes it
    // past (`T-020-68`, the check of `T-020-60`). A pool whose movement answers take 400 ms from each endpoint, the
    // three asked in turn, keeps the reader busy some 1.2 s with the first question, which the dead one arrives 150 ms
    // into; the reader is given 6 s before it counts as hung, and a dead question must be dropped within 300 ms.
    let connector = Arc::new(StubConnector::default());
    for endpoint in pool() {
        let honest = evm_node(false);
        connector.set(
            endpoint.trim_start_matches("https://"),
            Box::new(move |body: &str| {
                if body.contains("rutent_movementStatus") {
                    std::thread::sleep(Duration::from_millis(400));
                }
                honest(body)
            }),
        );
    }
    let mut reader = rpc_reader("base", &["inspect"]);
    reader.limits.hang_after_ms = 6_000;
    let rig = Rig::start(vec![reader.clone()], connector, &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));
    let asked = |question: &rutent_contracts::reader::ReaderQuestion| {
        rig.host
            .answer(&serde_json::to_vec(question).expect("a question"))
    };
    let seen = |question: &rutent_contracts::reader::ReaderQuestion| {
        rig.host
            .log(&reader.name)
            .iter()
            .any(|line| line.starts_with("frame ") && line.contains(question.request.as_str()))
    };

    // Already past on arrival: dropped, answered with nothing, and never handed to the reader.
    let mut dead = question("base", "base", status_of("0xmove"));
    dead.deadline = timestamp_before(Duration::from_secs(1));
    assert_eq!(
        asked(&dead),
        None,
        "a dead question is answered with nothing"
    );

    // Dead when sent while the reader is busy with another: dropped on arrival, not queued behind it.
    let first = question("base", "base", status_of("0xmove"));
    let mut dead_while_busy = question("base", "base", status_of("0xmove"));
    dead_while_busy.deadline = timestamp_before(Duration::from_secs(1));
    let (first_answer, dead_answer, dead_took) = std::thread::scope(|scope| {
        let first_answer = scope.spawn(|| asked(&first));
        std::thread::sleep(Duration::from_millis(150));
        // Dead on arrival while the reader is busy: not queued behind the first, so answered with nothing at once.
        let started = Instant::now();
        let dead_answer = asked(&dead_while_busy);
        let dead_took = started.elapsed();
        (first_answer.join().unwrap(), dead_answer, dead_took)
    });
    assert_eq!(dead_answer, None);
    assert!(
        dead_took < Duration::from_millis(300),
        "a dead question is dropped on arrival, not queued: {dead_took:?}"
    );
    let first_answer = as_core_reads(
        &first_answer.expect("the first is answered"),
        &first,
        &reader,
    );
    assert!(
        is_final_to(&first_answer.statement, "dest-1"),
        "{first_answer:?}"
    );

    assert!(seen(&first), "the reader was handed the first question");
    assert!(!seen(&dead), "the dead question never reached the reader");
    assert!(
        !seen(&dead_while_busy),
        "the question dead on arrival never reached the reader"
    );
    // And the reader answers on.
    assert!(is_final_to(
        &ask(&rig.host, &reader, status_of("0xmove")),
        "dest-1"
    ));
}

// verifies: DEC-28
#[test]
fn reader_host_refuses_a_history_call_budget_of_zero() {
    let mut reader = rpc_reader("base", &[]);
    reader.limits.history_calls_per_window = 0;
    let refused = host_config(vec![reader]).check().unwrap_err();
    assert!(refused.0.contains("every bound is above zero"), "{refused}");
}

// verifies: DEC-28
#[test]
fn reader_host_checks_the_trust_rule_of_its_own_settings() {
    let refused = |history: &[&str]| {
        let mut reader = light_reader("kreivo", &[], kreivo_rule(2), &[]);
        reader.trust = TrustRule::LightClient(LightClientSources {
            history: history
                .iter()
                .map(|e| RpcEndpoint::new(*e).expect("an endpoint"))
                .collect(),
        });
        host_config(vec![reader]).check().map_err(|e| e.0)
    };
    assert_eq!(refused(&["https://archive.kreivo.example"]), Ok(()));
    let twice = refused(&[
        "https://archive.kreivo.example",
        "https://archive.kreivo.example:443/",
    ])
    .unwrap_err();
    assert!(twice.contains("each history source once"), "{twice}");
    let wss = refused(&["wss://archive.kreivo.example"]).unwrap_err();
    assert!(wss.contains("history sources are https"), "{wss}");
}

// verifies: REQ-MDL-11
#[test]
fn reader_host_refuses_a_restart_delay_of_zero() {
    let mut reader = rpc_reader("base", &[]);
    assert!(host_config(vec![reader.clone()]).check().is_ok());
    reader.limits.restart_after_ms = 0;
    let refused = host_config(vec![reader]).check().unwrap_err();
    assert!(refused.0.contains("every bound is above zero"), "{refused}");
}

// verifies: REQ-MDL-11
#[test]
fn reader_host_refuses_more_questions_waiting_than_its_cap() {
    use rutent_reader_host::config::MAX_PENDING;
    let mut reader = rpc_reader("base", &[]);
    reader.limits.pending = MAX_PENDING;
    assert!(host_config(vec![reader.clone()]).check().is_ok());
    reader.limits.pending = MAX_PENDING + 1;
    let refused = host_config(vec![reader]).check().unwrap_err();
    assert!(refused.0.contains("MAX_PENDING"), "{refused}");
}

// verifies: DEC-28, NFR-3
#[test]
fn light_clients_background_traffic_is_held_to_its_own_budget_and_never_stops_a_question_at_its_cap()
 {
    // `T-031-02` part 7. The light client sends its peers ten lines on each question, its own traffic, and then asks its
    // one question's worth. A question's cap of two counts none of the ten: every question is answered.
    let peer = Peer::serve(GENESIS, true);
    let mut quiet_cap = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        &["chatty"],
    );
    quiet_cap.limits.calls_per_question = 2;
    // And one whose background budget is smaller than what it sends in a window: held to it, stopped as a limit hit.
    let mut over_budget = light_reader(
        "kreivo-b",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        &["chatty"],
    );
    over_budget.limits.background_calls_per_window = 15;
    over_budget.limits.background_window_ms = 600_000;
    let rig = Rig::start(
        vec![quiet_cap.clone(), over_budget.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
    );
    for reader in [&quiet_cap, &over_budget] {
        assert!(
            rig.host.wait_ready(&reader.name, READY),
            "{}: {:?}",
            reader.name,
            rig.host.log(&reader.name)
        );
    }
    for _ in 0..3 {
        let answer = ask(&rig.host, &quiet_cap, status_of("0xmove"));
        assert!(
            is_final_to(&answer, "dest-1"),
            "a question's cap counts only its own calls: {answer:?} {:?}",
            rig.host.log(&quiet_cap.name)
        );
    }
    assert_eq!(rig.host.starts(&quiet_cap.name), 1, "never stopped");
    // Its checks took two sends (genesis and the open), each question eleven more: the budget of fifteen is passed on
    // the second question.
    let first = ask(&rig.host, &over_budget, status_of("0xmove"));
    assert!(is_final_to(&first, "dest-1"), "{first:?}");
    let second = ask(&rig.host, &over_budget, status_of("0xmove"));
    assert_eq!(
        unreadable(&second),
        Some("reader_hit_a_limit"),
        "{:?}",
        rig.host.log(&over_budget.name)
    );
    assert!(
        rig.host
            .log(&over_budget.name)
            .iter()
            .any(|l| l.contains("background traffic went over its budget")),
        "{:?}",
        rig.host.log(&over_budget.name)
    );
}

// verifies: DEC-28, REQ-MDL-6
#[test]
fn host_seals_a_light_clients_saved_state_with_a_key_the_reader_never_holds() {
    // `T-031-02` part 4, the host's half. The reader has its saved state's digest sealed by the host, with a key the
    // host resolves from the store under the reader's name, and checks it: the seal holds for that digest alone, and a
    // seal changed by one character holds for none. Every frame the reader reads is logged (`inspect`): the key is in
    // none of them.
    let peer = Peer::serve(GENESIS, true);
    let mut sealed = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        &["seal", "inspect"],
    );
    sealed.state_seal_key = Some("state-seal".to_owned());
    // One with no sealing key: its state is never sealed, so it never resumes from one.
    let unsealed = light_reader(
        "kreivo-b",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        &["seal"],
    );
    let rig = Rig::start(
        vec![sealed.clone(), unsealed.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
    );
    for reader in [&sealed, &unsealed] {
        assert!(
            rig.host.wait_ready(&reader.name, READY),
            "{:?}",
            rig.host.log(&reader.name)
        );
    }
    let seen = |reader: &ReaderConfig, what: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let log = rig.host.log(&reader.name);
            if let Some(line) = log.iter().find(|l| l.starts_with("seal: ")) {
                return line.clone();
            }
            assert!(Instant::now() < deadline, "{what}: {log:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    assert_eq!(
        seen(&sealed, "sealed"),
        "seal: holds=true other_digest=false tampered=false"
    );
    assert_eq!(seen(&unsealed, "unsealed"), "seal: refused no_seal_key");
    let key = seal_secret_of("kreivo");
    let log = rig.host.log(&sealed.name);
    assert!(
        log.iter().any(|l| l.starts_with("frame "))
            && !log.iter().any(|l| l.contains(key.as_str())),
        "no frame the reader read carries its sealing key"
    );

    // A configuration that names the statement key as the sealing key, or seals an RPC pool's reader, is refused.
    let mut across = sealed.clone();
    across.state_seal_key = Some(across.statement_key.as_str().to_owned());
    assert!(host_config(vec![across]).check().is_err());
    let mut pool = rpc_reader("base", &[]);
    pool.state_seal_key = Some("state-seal".to_owned());
    assert!(host_config(vec![pool]).check().is_err());
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn light_client_reader_runs_with_threads_sleeps_and_its_own_state_directory_and_no_more() {
    // `T-031-02` part 5: a light client's jail role. In its jail (on Linux, the empty root with its state directory
    // bound in, held by the host's check before it is served anything), it may start a thread, sleep, and keep a file
    // in its state directory across a restart; it may start no process, and write nothing outside that directory. On
    // Linux it may make nothing but regular files in it (no directory, link or FIFO) and no socket, refused by
    // `seccomp` (`EPERM`), and Landlock refuses it the root's listing (`EACCES`), which nothing else in its jail
    // refuses: Landlock's rule is reached, not only the read-only root.
    let dir = std::env::temp_dir().join(format!("rutent-light-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let peer = Peer::serve(GENESIS, true);
    let mut reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        &["light-jail", "crash"],
    );
    reader.state_dir = Some(dir.clone());
    let rig = Rig::start(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
    );
    let jailed = |before: u32| {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut wanted = format!(
            "light-jail: thread=true sleep=true saved=true before={before} fork_denied=true outside_denied=true"
        );
        // On Linux the whole line. On macOS its profile lets the reader make what it likes beneath its state directory,
        // and holds its network at the connection, not the socket, so what it made there isn't checked.
        if cfg!(target_os = "linux") {
            wanted.push_str(" dir=EPERM link=EPERM fifo=EPERM socket=EPERM root_listing=EACCES");
        }
        let held = |line: &String| {
            if cfg!(target_os = "linux") {
                *line == wanted
            } else {
                line.strip_prefix(wanted.as_str())
                    .is_some_and(|rest| rest.starts_with(" dir="))
            }
        };
        loop {
            let log = rig.host.log(&reader.name);
            if log.iter().any(held) {
                return;
            }
            assert!(Instant::now() < deadline, "{wanted}: {log:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    jailed(0);
    // A question makes it crash; the host starts it again, in the same state directory, which it kept.
    let _ = ask(&rig.host, &reader, status_of("0xmove"));
    jailed(1);
    assert_eq!(
        std::fs::read_to_string(dir.join("starts")).unwrap().trim(),
        "2",
        "the state directory holds what each start saved, and the host removed none of it"
    );
    assert!(!dir.parent().unwrap().join("escaped").exists());

    // A state directory another user could write, or a link standing for one, is refused.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let open = std::env::temp_dir().join(format!("rutent-light-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&open);
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(rutent_reader_host::jail::state_dir(&open).is_err());
        let link = std::env::temp_dir().join(format!("rutent-light-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(rutent_reader_host::jail::state_dir(&link).is_err());
        let _ = std::fs::remove_dir_all(&open);
        let _ = std::fs::remove_file(&link);
    }
    drop(rig);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A new state directory of mode 0700, which the host takes as a light client's.
fn state_directory(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rutent-stop-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

/// A light-client stand-in with `hostile` behaviours, a sealing key and a state directory, run by a host that is then
/// dropped (a clean shutdown): how long the drop took.
fn stopped_by_shutdown(
    tag: &str,
    hostile: &[&str],
    stop_within: Duration,
) -> (Duration, std::path::PathBuf) {
    let dir = state_directory(tag);
    let peer = Peer::serve(GENESIS, true);
    let mut reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        hostile,
    );
    reader.state_seal_key = Some("state-seal".to_owned());
    reader.state_dir = Some(dir.clone());
    reader.limits.stop_within_ms = u64::try_from(stop_within.as_millis()).unwrap();
    let rig = Rig::start(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
    );
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    let before = Instant::now();
    drop(rig);
    (before.elapsed(), dir)
}

// verifies: DEC-28, REQ-MDL-6
#[test]
fn host_tells_a_ready_reader_to_stop_and_serves_its_seal_before_it_exits() {
    // `T-031-02`: on a clean shutdown the host sends `Stop` to a reader that is ready and held to its jail, and serves
    // the calls it makes until it exits: a light client seals and saves its state. The file is left only if the host's
    // seal came back, so it shows the seal was served after the stop.
    let (took, dir) = stopped_by_shutdown("seal", &["stop-seal"], Duration::from_secs(20));
    assert!(
        dir.join("stopped-sealed").exists(),
        "the reader's seal, asked for after the stop frame, was served"
    );
    // Its bound is 20 s: ending well below it means it exited on its own, and was not waited out.
    assert!(
        took < Duration::from_secs(10),
        "it exited on its own and was not waited for: {took:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: REQ-MDL-11
#[test]
fn host_kills_a_reader_that_ignores_the_stop_frame_at_its_bound() {
    // A reader that doesn't know the frame, or never exits on it, is waited for `stop_within_ms` (300 ms here) and
    // killed, as every reader was before the frame: the shutdown still ends.
    let (took, dir) = stopped_by_shutdown("ignore", &["ignore-stop"], Duration::from_millis(300));
    assert!(
        took >= Duration::from_millis(250),
        "the host waited for it: {took:?}"
    );
    assert!(
        took < Duration::from_secs(10),
        "and then killed it: {took:?}"
    );
    assert!(!dir.join("stopped-sealed").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: REQ-MDL-11
#[test]
fn host_does_not_wait_for_a_reader_that_exits_on_the_stop_frame() {
    let (took, dir) = stopped_by_shutdown("plain", &[], Duration::from_secs(20));
    // Its bound is 20 s: a reader that exits at once ends the shutdown far below it, with a margin a loaded runner
    // doesn't eat.
    assert!(
        took < Duration::from_secs(10),
        "a reader that exits at once is not waited for: {took:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: REQ-MDL-11
#[test]
fn the_configuration_file_refuses_a_pool_whose_quorum_is_not_its_size() {
    // The rigs' pool is three endpoints with a quorum of two: the host runs it to test agreement, the file is refused.
    let reader = rpc_reader("base", &[]);
    let config = host_config(vec![reader.clone()]);
    assert!(config.check().is_ok());
    let refused = config.check_quorums_are_whole().unwrap_err();
    assert!(refused.0.contains("quorum is its size"), "{refused}");
    // A pool of two with a quorum of two is whole; so is a light client's reader (not in this host's pool rule).
    let mut whole = reader;
    if let rutent_contracts::reader::TrustRule::RpcPool { endpoints, .. } = &mut whole.trust {
        endpoints.truncate(2);
    }
    assert!(host_config(vec![whole]).check_quorums_are_whole().is_ok());
    // The file the binary reads takes the same refusal.
    let dir = std::env::temp_dir().join(format!("reader-host-quorum-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let path = dir.join("config.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&host_config(vec![rpc_reader("base", &[])])).expect("the configuration"),
    )
    .expect("the file");
    let read = rutent_reader_host::config::HostConfig::read(&path).unwrap_err();
    assert!(read.0.contains("quorum is its size"), "{read}");
    std::fs::remove_dir_all(&dir).ok();
}

// verifies: T-015-04
#[test]
fn a_host_configured_with_no_reader_says_so_at_start() {
    let notes = host_config(Vec::new()).start_notes();
    assert_eq!(
        notes,
        vec!["rutent-reader-host: the configuration names no reader: nothing to start".to_owned()]
    );
}

// verifies: T-015-04
#[test]
fn a_host_says_each_reader_it_starts_and_warns_of_a_program_that_is_not_there() {
    let present = rpc_reader("present", &[]);
    let mut missing = rpc_reader("missing", &[]);
    missing.program = "/nonexistent/rutent-reader".into();
    let notes = host_config(vec![present.clone(), missing]).start_notes();
    let program = present.program.display();
    assert!(
        notes.contains(&format!(
            "rutent-reader-host: reader present will run {program}"
        )),
        "{notes:?}"
    );
    let warning = notes
        .iter()
        .find(|n| n.contains("missing") && n.contains("warning"))
        .unwrap_or_else(|| panic!("a warning names the reader: {notes:?}"));
    assert!(warning.contains("/nonexistent/rutent-reader"), "{warning}");
    assert!(warning.contains("No such file"), "{warning}");
}

// verifies: T-015-04
#[test]
fn a_reader_that_could_not_start_is_logged_with_its_name_program_and_os_error() {
    let mut reader = rpc_reader("gone", &[]);
    reader.program = "/nonexistent/rutent-reader".into();
    let error = std::process::Command::new(&reader.program)
        .spawn()
        .unwrap_err();
    let line = rutent_reader_host::config::did_not_start_line(&reader, &error);
    assert!(line.contains("reader gone"), "{line}");
    assert!(line.contains("/nonexistent/rutent-reader"), "{line}");
    assert!(line.contains("No such file or directory"), "{line}");
}

// verifies: T-015-04
#[test]
fn a_reader_that_exits_at_once_is_logged_as_down_with_its_reason_and_status() {
    let mut reader = rpc_reader("exits", &[]);
    reader.program = "/usr/bin/false".into();
    reader.limits.restart_after_ms = 50;
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    let until = Instant::now() + READY;
    while rig.host.starts(&reader.name) < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = rig.host.log(&reader.name).join("\n");
    assert!(
        log.contains("reader exits is down: reader_crashed"),
        "{log}"
    );
    assert!(log.contains("exit status: 1"), "{log}");
    assert!(log.contains("it starts again in"), "{log}");
}

/// The configuration file's refusal of an EVM reader below its chain's confirmation floor: Base (8453) is
/// read at 200 blocks or more and Polygon (137) at 20 or more, and an EVM reader on either with no depth is refused too.
// verifies: REQ-ORD-39, DEC-13
#[test]
fn the_configuration_file_refuses_an_evm_reader_below_its_chains_confirmation_floor() {
    let dir = std::env::temp_dir().join(format!("reader-host-floor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let path = dir.join("config.json");
    // A reader of the EVM program on `chain`, as `args` give its depth, over a two-endpoint pool (a whole quorum).
    let read = |chain: &str, program: &str, args: &[&str]| {
        let mut reader = rpc_reader("evm", &[]);
        reader.identity = NetworkIdentity::ChainId {
            id: rutent_contracts::reader::ChainId::new(chain).expect("a chain id"),
        };
        reader.program = std::path::PathBuf::from(program);
        reader.args = args.iter().map(|a| (*a).to_owned()).collect();
        if let rutent_contracts::reader::TrustRule::RpcPool { endpoints, .. } = &mut reader.trust {
            endpoints.truncate(2);
        }
        if let rutent_contracts::reader::TrustRule::RpcPool { quorum, .. } = &mut reader.trust {
            *quorum = 2;
        }
        std::fs::write(
            &path,
            serde_json::to_vec(&host_config(vec![reader])).expect("the configuration"),
        )
        .expect("the file");
        HostConfig::read(&path)
    };
    let evm = "/opt/rutent/bin/rutent-evm-reader";
    let depth = |n: &str| ["--confirmations".to_owned(), n.to_owned()];
    let at = |chain, n: &str| {
        let d = depth(n);
        read(chain, evm, &[d[0].as_str(), d[1].as_str()])
    };
    // Below the floor, or no depth at all, is refused, naming the reader and the floor.
    for (chain, n) in [("8453", "199"), ("137", "19"), ("8453", "2"), ("137", "1")] {
        let refused = at(chain, n).unwrap_err();
        assert!(
            refused.0.contains("reader evm") && refused.0.contains("floor"),
            "{chain} at {n}: {refused}"
        );
    }
    for chain in ["8453", "137"] {
        let refused = read(chain, evm, &[]).unwrap_err();
        assert!(
            refused.0.contains("floor"),
            "{chain} with no depth: {refused}"
        );
        // The depth is the one the reader reads (the first `--confirmations`, never the `=N` spelling, which it refuses),
        // and a spelling of the program's path does not skip the floor.
        let spelled = "/opt/rutent/../rutent/bin/rutent-evm-reader";
        let refused = read(chain, spelled, &["--confirmations=1000"]).unwrap_err();
        assert!(
            refused.0.contains("floor"),
            "{chain} as --confirmations=1000: {refused}"
        );
        let refused = read(
            chain,
            spelled,
            &["--confirmations", "1", "--confirmations", "1000"],
        )
        .unwrap_err();
        assert!(
            refused.0.contains("floor"),
            "{chain} given twice: {refused}"
        );
    }
    // At the floor, or above, the file reads.
    for (chain, n) in [
        ("8453", "200"),
        ("8453", "250"),
        ("137", "20"),
        ("137", "21"),
    ] {
        assert!(at(chain, n).is_ok(), "{chain} at {n}");
    }
    // A reader on a pinned chain is held to the floor whatever its program is called. (A chain with no floor is the
    // next test's: refused under the production profile, which this file's configuration has, and not under test.)
    let refused = read("8453", "/opt/rutent/bin/other-reader", &[]).unwrap_err();
    assert!(refused.0.contains("floor"), "{refused}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A reader on a chain the deployment pins no floor for is refused by the host under the production profile, whoever
/// wrote its configuration (not only `make`'s list check), and runs as before under the test profile.
// verifies: REQ-ORD-39, DEC-13
#[test]
fn the_configuration_file_refuses_an_evm_reader_on_a_chain_with_no_floor_under_production_only() {
    let dir = std::env::temp_dir().join(format!("reader-host-nofloor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let path = dir.join("config.json");
    let read = |chain: &str, profile: rutent_prov::profile::Profile| {
        let mut reader = rpc_reader("evm", &[]);
        reader.identity = NetworkIdentity::ChainId {
            id: rutent_contracts::reader::ChainId::new(chain).expect("a chain id"),
        };
        reader.program = std::path::PathBuf::from("/opt/rutent/bin/rutent-evm-reader");
        reader.args = vec!["--confirmations".to_owned(), "1".to_owned()];
        if let rutent_contracts::reader::TrustRule::RpcPool { endpoints, quorum } =
            &mut reader.trust
        {
            endpoints.truncate(2);
            *quorum = 2;
        }
        let mut config = host_config(vec![reader]);
        config.profile = profile;
        std::fs::write(
            &path,
            serde_json::to_vec(&config).expect("the configuration"),
        )
        .expect("the file");
        HostConfig::read(&path)
    };
    use rutent_prov::profile::Profile;
    // Production: chain 10 has no floor, so the host refuses it, naming the reader.
    let refused = read("10", Profile::Production).unwrap_err();
    assert!(
        refused.0.contains("reader evm") && refused.0.contains("no floor"),
        "{refused}"
    );
    // Test: today's behaviour, any depth of at least one on a chain with no floor.
    assert!(read("10", Profile::Test).is_ok());
    assert!(read("424242", Profile::Test).is_ok());
    // A chain with a floor is held to it under either profile.
    for profile in [Profile::Production, Profile::Test] {
        assert!(read("8453", profile).unwrap_err().0.contains("floor"));
    }
    std::fs::remove_dir_all(&dir).ok();
}
