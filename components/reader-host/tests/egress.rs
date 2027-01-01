//! A reader's egress, enforced by the host (`T-015-04` part 4): only what the reader declares, every redirect checked,
//! a light client by protocol and port with a cap, and every call recorded with destination, reader, version and
//! request.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use rutent_contracts::module_interface::{CallOutcome, RefusalReason, Refused};
use rutent_contracts::reader::{Answered, LightClientSources, RpcEndpoint, Standing, TrustRule};
use rutent_prov::egress::Response;
use rutent_reader_host::ReaderConfig;
use rutent_reader_host::config::Protocol;
use rutent_reader_host::records::{CallRecord, ConnectionOutcome, START_UP};

const READY: Duration = Duration::from_secs(30);

fn redirecting_for_movements(to: &'static str) -> Answerer {
    let node = evm_node(false);
    Box::new(move |body: &str| {
        if body.contains("rutent_movementStatus") {
            Ok(Response {
                status: 302,
                headers: vec![("location".to_owned(), to.to_owned())],
                body: Vec::new(),
            })
        } else {
            node(body)
        }
    })
}

// verifies: REQ-MDL-7, REQ-MDL-8, THR-79
#[test]
fn readers_call_to_an_endpoint_it_did_not_declare_is_refused_by_the_reader_host_and_recorded() {
    // It asks an endpoint it doesn't declare too, and answers whatever the pool said: the host holds it.
    let straying = rpc_reader("base-straying", &["undeclared", "ignore-quorum"]);
    let keeping = rpc_reader("base-keeping", &[]);
    let connector = honest_pool();
    // The undeclared endpoint would answer as an honest node does, if the host ever reached it.
    connector.set("evil.example", evm_node(false));
    let rig = Rig::start(
        vec![straying.clone(), keeping.clone()],
        connector.clone(),
        &[],
    );
    for reader in [&straying, &keeping] {
        assert!(rig.host.wait_ready(&reader.name, READY));
    }

    let question = question("base-straying", "base", status_of("0xmove"));
    let bytes = rig
        .host
        .answer(&serde_json::to_vec(&question).unwrap())
        .unwrap();
    let answer = as_core_reads(&bytes, &question, &straying).statement;
    assert_eq!(unreadable(&answer), Some("trust_rule_not_met"));
    assert!(
        !connector.dialled().iter().any(|d| d == "evil.example"),
        "nothing reached it"
    );

    let refused: Vec<_> = rig
        .records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            CallRecord::Request(r) if r.hops.iter().any(|h| h.host.as_str() == "evil.example") => {
                Some(r)
            }
            _ => None,
        })
        .collect();
    assert_eq!(refused.len(), 1, "one record of the refused call");
    let record = &refused[0];
    assert_eq!(record.provider.as_str(), "base-straying", "the reader");
    assert_eq!(record.module_version.as_str(), "0.1.0", "its version");
    assert_eq!(
        record.transaction.as_str(),
        question.request.as_str(),
        "the request"
    );
    assert_eq!(record.hops[0].destination, None, "no declared destination");
    assert_eq!(
        record.outcome,
        CallOutcome::Refused(Refused {
            reason: RefusalReason::UndeclaredDestination
        })
    );

    // The reader that keeps to its list answers, and its calls are recorded too.
    let kept = ask(&rig.host, &keeping, status_of("0xmove"));
    assert!(
        matches!(
            kept.answer,
            Answered::MovementStatus {
                standing: Standing::Final(_)
            }
        ),
        "{kept:?}"
    );
    let records = rig.records.all();
    assert!(
        records
            .iter()
            .any(|r| r.reader() == "base-keeping" && r.request() == START_UP)
    );
    assert_eq!(
        records
            .iter()
            .filter(|r| r.reader() == "base-keeping" && r.request() == kept.request.as_str())
            .count(),
        3,
        "one record per pool endpoint asked"
    );
}

// verifies: REQ-MDL-7
#[test]
fn reader_redirected_to_an_undeclared_endpoint_is_refused_by_the_reader_host() {
    let reader = rpc_reader("base", &[]);
    let connector = honest_pool();
    connector.set(
        "rpc-a.base.example",
        redirecting_for_movements("https://evil.example/"),
    );
    connector.set("evil.example", evm_node(true));
    let rig = Rig::start(vec![reader.clone()], connector.clone(), &[]);
    assert!(rig.host.wait_ready(&reader.name, READY));

    // One endpoint redirects away: refused, and the two others still agree.
    let answer = ask(&rig.host, &reader, status_of("0xmove"));
    assert!(
        matches!(&answer.answer, Answered::MovementStatus { standing: Standing::Final(m) } if m.destination.as_str() == "dest-1"),
        "{answer:?}"
    );
    assert!(
        !connector.dialled().iter().any(|d| d == "evil.example"),
        "the redirect was never followed"
    );
    let redirected: Vec<_> = rig
        .records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            CallRecord::Request(r)
                if r.transaction.as_str() == answer.request.as_str() && r.hops.len() == 2 =>
            {
                Some(r)
            }
            _ => None,
        })
        .collect();
    assert_eq!(redirected.len(), 1);
    let record = &redirected[0];
    assert_eq!(record.hops[0].host.as_str(), "rpc-a.base.example");
    assert_eq!(record.hops[1].host.as_str(), "evil.example");
    assert_eq!(record.hops[1].address, None, "nothing connected to it");
    assert_eq!(
        record.outcome,
        CallOutcome::RefusedAfterDelivery(Refused {
            reason: RefusalReason::RedirectToUndeclaredDestination
        })
    );

    // Two redirect away: too few answers, unreadable.
    connector.set(
        "rpc-b.base.example",
        redirecting_for_movements("https://evil.example/"),
    );
    let answer = ask(&rig.host, &reader, status_of("0xmove"));
    assert_eq!(unreadable(&answer), Some("too_few_rpc_answers"));
    assert!(!connector.dialled().iter().any(|d| d == "evil.example"));
}

// verifies: REQ-MDL-7, REQ-MDL-11
#[test]
fn light_client_reader_reaches_only_its_declared_protocols_and_ports_and_no_more_connections_than_its_cap()
 {
    let (a, b, c) = (
        Peer::serve(GENESIS, true),
        Peer::serve(GENESIS, true),
        Peer::serve(GENESIS, true),
    );
    let reader = light_reader(
        "kreivo",
        &[
            "peer-a.kreivo.example:p2p:30333",
            "loopback.kreivo.example:p2p:30333",
            "peer-b.kreivo.example:wss:443",
            "peer-c.kreivo.example:p2p:30333",
            "peer-d.kreivo.example:p2p:8080",
            "peer-f.kreivo.example:wss:30333",
        ],
        kreivo_rule(2),
        &[],
    );
    let rig = Rig::start(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[
            ("peer-a.kreivo.example", &a),
            ("peer-b.kreivo.example", &b),
            ("peer-c.kreivo.example", &c),
            ("peer-d.kreivo.example", &c),
            ("peer-f.kreivo.example", &c),
        ],
    );
    // A discovered peer whose name resolves to the host's own loopback (`StubResolver`'s `loopback` names) is no peer.
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    let answer = ask(&rig.host, &reader, status_of("0xmove"));
    assert!(
        matches!(
            answer.answer,
            Answered::MovementStatus {
                standing: Standing::Final(_)
            }
        ),
        "{answer:?}"
    );

    let opened: Vec<(String, Protocol, u16, ConnectionOutcome)> = rig
        .records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            CallRecord::Connection(c) => {
                assert_eq!(
                    (c.reader.as_str(), c.version.as_str(), c.request.as_str()),
                    ("kreivo", "0.1.0", START_UP)
                );
                Some((c.host, c.protocol, c.port, c.outcome))
            }
            CallRecord::Request(_) => None,
        })
        .collect();
    let peer = |name: &str| format!("peer-{name}.kreivo.example");
    assert_eq!(
        opened,
        vec![
            (
                peer("a"),
                Protocol::P2p,
                30333,
                ConnectionOutcome::Connected
            ),
            (
                "loopback.kreivo.example".to_owned(),
                Protocol::P2p,
                30333,
                ConnectionOutcome::AddressNotAllowed
            ),
            (peer("b"), Protocol::Wss, 443, ConnectionOutcome::Connected),
            (
                peer("c"),
                Protocol::P2p,
                30333,
                ConnectionOutcome::LimitReached
            ),
            (
                peer("d"),
                Protocol::P2p,
                8080,
                ConnectionOutcome::UndeclaredDestination
            ),
            (
                peer("f"),
                Protocol::Wss,
                30333,
                ConnectionOutcome::UndeclaredDestination
            ),
        ]
    );
    assert_eq!(a.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(b.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(
        c.accepted.load(Ordering::SeqCst),
        0,
        "no connection past the cap, or to an undeclared port"
    );
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn light_client_reader_streams_over_its_dialled_connections_within_its_protocol_and_port_rule() {
    // `T-031-02` part 6: a light client's transport is a stream. One send, and what the peer then pushes on its own,
    // three lines a tenth of a second apart, reaches the reader as it arrives, in frames of its own, with no further
    // send; the rule by protocol and port, and the cap, hold as before.
    let (a, c) = (Peer::serve(GENESIS, true), Peer::serve(GENESIS, true));
    let reader = light_reader(
        "kreivo",
        &[
            "peer-a.kreivo.example:p2p:30333",
            "peer-d.kreivo.example:p2p:8080",
            "peer-b.kreivo.example:wss:443",
            "peer-c.kreivo.example:p2p:30333",
        ],
        kreivo_rule(2),
        &["subscribe"],
    );
    let rig = Rig::start(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[
            ("peer-a.kreivo.example", &a),
            ("peer-b.kreivo.example", &c),
            ("peer-c.kreivo.example", &c),
            ("peer-d.kreivo.example", &c),
        ],
    );
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    let log = rig.host.log(&reader.name);
    let streamed = log
        .iter()
        .find_map(|line| line.strip_prefix("subscribed: "))
        .unwrap_or_else(|| panic!("the reader read what its peer streamed: {log:?}"));
    let (lines, frames) = streamed
        .split_once(" lines in ")
        .and_then(|(l, f)| {
            Some((
                l.parse::<usize>().ok()?,
                f.strip_suffix(" frames")?.parse::<usize>().ok()?,
            ))
        })
        .expect("lines and frames");
    assert_eq!(lines, 3, "every line the peer pushed arrived: {log:?}");
    assert!(
        frames >= 2,
        "after one send, more than one frame: the host relays as bytes arrive, not one reply per send: {log:?}"
    );
    // A question after the stream is answered over the same connection.
    let answer = ask(&rig.host, &reader, status_of("0xmove"));
    assert!(
        matches!(
            answer.answer,
            Answered::MovementStatus {
                standing: Standing::Final(_)
            }
        ),
        "{answer:?}"
    );
    // The rule: an undeclared port is refused, a declared one opens, and none past the cap.
    let outcomes: Vec<(String, u16, ConnectionOutcome)> = rig
        .records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            CallRecord::Connection(c) => Some((c.host, c.port, c.outcome)),
            CallRecord::Request(_) => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        vec![
            (
                "peer-a.kreivo.example".to_owned(),
                30333,
                ConnectionOutcome::Connected
            ),
            (
                "peer-d.kreivo.example".to_owned(),
                8080,
                ConnectionOutcome::UndeclaredDestination
            ),
            (
                "peer-b.kreivo.example".to_owned(),
                443,
                ConnectionOutcome::Connected
            ),
            (
                "peer-c.kreivo.example".to_owned(),
                30333,
                ConnectionOutcome::LimitReached
            ),
        ]
    );
    assert_eq!(a.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(
        c.accepted.load(Ordering::SeqCst),
        1,
        "peer-b's alone: none past the cap or on an undeclared port"
    );
}

/// The first line of `reader`'s log that starts with `prefix`, without it, waited for up to `within`.
fn logged(
    host: &rutent_reader_host::Host,
    reader: &ReaderConfig,
    prefix: &str,
    within: Duration,
) -> Option<String> {
    let until = std::time::Instant::now() + within;
    loop {
        if let Some(line) = host
            .log(&reader.name)
            .iter()
            .find_map(|l| l.strip_prefix(prefix).map(str::to_owned))
        {
            return Some(line);
        }
        if std::time::Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits up to `within` for `done`.
fn eventually(within: Duration, done: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + within;
    while !done() {
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// The outcomes recorded for connections to a host whose name starts with `prefix`.
fn outcomes_for(rig: &Rig, prefix: &str) -> Vec<ConnectionOutcome> {
    rig.records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            CallRecord::Connection(c) if c.host.starts_with(prefix) => Some(c.outcome),
            _ => None,
        })
        .collect()
}

/// A new state directory of mode 0700, which the host takes as a light client's.
fn state_directory(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rutent-egress-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

// What the reader's forty openings come to: sixteen admitted and found unreachable, twenty-four refused for the cap.
const FORTY_AT_A_CAP_OF_SIXTEEN: &str =
    "connected=0 unreachable=16 limit_reached=24 quick_limit_reached=24 other=0";

// verifies: T-015-04
#[test]
fn a_peer_slow_to_connect_does_not_stop_the_host_serving_the_reader_its_frames() {
    // The defect: an opening was resolved and connected on the worker's own loop, so a peer that takes five seconds
    // to fail froze it, the reader's frames piled past their bound and it was stopped for hitting a limit. The
    // reader here asks for such a peer and goes on sending to a peer it has open, a line every 5 ms, reading nothing:
    // it is neither stopped nor restarted, its lines reach its peer meanwhile, and its opening is answered at the end.
    let peer = Peer::serve(GENESIS, true);
    let mut reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &["slow-open"],
    );
    reader.limits.hang_after_ms = 30_000;
    reader.limits.egress_give_up_after_ms = 5_000;
    let rig = Rig::start_slow(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
        Some(Duration::from_secs(5)),
        None,
    );
    let opened = logged(&rig.host, &reader, "slow-open: ", Duration::from_secs(20));
    let log = rig.host.log(&reader.name);
    let opened = opened.unwrap_or_else(|| {
        panic!(
            "the reader's slow opening was never answered; starts {}, log {log:?}",
            rig.host.starts(&reader.name)
        )
    });
    assert!(opened.contains("unreachable"), "{opened}");
    assert_eq!(
        rig.host.starts(&reader.name),
        1,
        "the reader was not stopped: {log:?}"
    );
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    assert!(
        peer.waits.load(Ordering::SeqCst) >= 400,
        "its lines kept reaching its peer while the opening was pending: {}",
        peer.waits.load(Ordering::SeqCst)
    );
    assert_eq!(
        outcomes_for(&rig, "slow."),
        vec![ConnectionOutcome::Unreachable],
        "recorded once"
    );
}

// verifies: T-015-04
#[test]
fn forty_slow_openings_at_a_cap_of_sixteen_admit_sixteen_and_refuse_the_rest_at_once() {
    // New behaviour: openings that wait for a dialing thread count with the open connections against the cap, so a
    // reader never has more than the cap in flight whatever its peers' speed, and the dialer sees at most four at once.
    let mut reader = light_reader("kreivo", &[], kreivo_rule(16), &["open-many"]);
    // Long enough that no admitted opening is given up while it waits for a dialing thread: they all reach the dialer.
    reader.limits.egress_give_up_after_ms = 30_000;
    let rig = Rig::start_slow(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[],
        Some(Duration::from_secs(1)),
        None,
    );
    let summary = logged(&rig.host, &reader, "open-many: ", Duration::from_secs(60))
        .unwrap_or_else(|| panic!("no summary: {:?}", rig.host.log(&reader.name)));
    assert_eq!(summary, FORTY_AT_A_CAP_OF_SIXTEEN);
    assert_eq!(
        rig.dialer.calls.load(Ordering::SeqCst),
        16,
        "only the admitted ones were dialled"
    );
    let peak = rig.dialer.peak.load(Ordering::SeqCst);
    assert!(
        (1..=4).contains(&peak),
        "at most four dialled at a time: {peak}"
    );
    let mut outcomes = outcomes_for(&rig, "slow-");
    outcomes.sort_by_key(|o| format!("{o:?}"));
    let mut expected = vec![ConnectionOutcome::LimitReached; 24];
    expected.extend(vec![ConnectionOutcome::Unreachable; 16]);
    expected.sort_by_key(|o| format!("{o:?}"));
    assert_eq!(outcomes, expected, "each of the forty recorded once");
}

// verifies: T-015-04
#[test]
fn an_opening_that_settles_after_its_reader_died_is_dropped_its_socket_shut_and_recorded_once() {
    // New behaviour: the reader asks for a connection and dies with the answer pending; the peer connects two seconds
    // later, for a reader that is gone, or a newer one. The connection is not handed to anyone: it is shut, and the one
    // record of it is the pool's.
    let (dying, other) = (Peer::serve(GENESIS, true), Peer::serve(GENESIS, true));
    let dir = state_directory("late");
    let mut reader = light_reader(
        "kreivo",
        &["peer-b.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &["die-while-opening"],
    );
    reader.state_dir = Some(dir.clone());
    let rig = Rig::start_slow(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[
            ("dying.kreivo.example", &dying),
            ("peer-b.kreivo.example", &other),
        ],
        None,
        Some(Duration::from_secs(2)),
    );
    assert!(
        eventually(Duration::from_secs(20), || dying
            .accepted
            .load(Ordering::SeqCst)
            == 1),
        "the late connection was made"
    );
    assert!(
        eventually(Duration::from_secs(10), || dying
            .ended
            .load(Ordering::SeqCst)
            == 1),
        "and shut, not kept for anyone"
    );
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    assert_eq!(rig.host.starts(&reader.name), 2, "it was started again");
    assert_eq!(dying.accepted.load(Ordering::SeqCst), 1, "made once");
    assert_eq!(
        outcomes_for(&rig, "dying."),
        vec![ConnectionOutcome::Connected],
        "exactly one record of it"
    );
    drop(rig);
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: T-015-04
#[test]
fn a_reader_that_died_with_an_opening_pending_has_its_whole_cap_when_it_is_started_again() {
    // New behaviour: the pending opening of the reader that died counts against nothing of the next one: started
    // again, it is admitted sixteen openings at a cap of sixteen, though the dead one's is still being dialled.
    let dir = state_directory("cap");
    let mut reader = light_reader(
        "kreivo",
        &[],
        kreivo_rule(16),
        &["die-while-opening", "open-many"],
    );
    reader.state_dir = Some(dir.clone());
    reader.limits.egress_give_up_after_ms = 30_000;
    let rig = Rig::start_slow(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[],
        Some(Duration::from_secs(1)),
        None,
    );
    let summary = logged(&rig.host, &reader, "open-many: ", Duration::from_secs(60))
        .unwrap_or_else(|| panic!("no summary: {:?}", rig.host.log(&reader.name)));
    assert_eq!(summary, FORTY_AT_A_CAP_OF_SIXTEEN);
    assert_eq!(rig.host.starts(&reader.name), 2, "started again once");
    assert_eq!(
        rig.dialer.calls.load(Ordering::SeqCst),
        17,
        "the dead reader's opening and the sixteen admitted"
    );
    // Four for the reader now, and the one the dead reader's pool was still dialling.
    assert!(rig.dialer.peak.load(Ordering::SeqCst) <= 5);
    drop(rig);
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: T-015-04
#[test]
fn a_dialer_that_panics_answers_each_opening_and_leaves_the_pool_and_the_cap_whole() {
    // A panic in a dialing thread is the opening's refusal, recorded once: the cap's slot is given back and the thread
    // goes on, so forty openings at a cap of sixteen all come to an end, sixteen of them as unreachable.
    let mut reader = light_reader("kreivo", &[], kreivo_rule(16), &["open-many"]);
    reader.limits.egress_give_up_after_ms = 30_000;
    // The dialer takes 200 ms to fail, as a dialer does, so that the forty answers do not reach the reader in one burst
    // past the host's queue of frames for it: that bound is the host's, and not what this test is about.
    let rig = Rig::start_faulty(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[],
        Duration::from_millis(200),
    );
    let summary = logged(&rig.host, &reader, "open-many: ", Duration::from_secs(15))
        .unwrap_or_else(|| panic!("no summary: {:?}", rig.host.log(&reader.name)));
    assert_eq!(summary, FORTY_AT_A_CAP_OF_SIXTEEN);
    assert_eq!(
        outcomes_for(&rig, "slow-")
            .iter()
            .filter(|o| **o == ConnectionOutcome::Unreachable)
            .count(),
        16,
        "each admitted opening recorded once"
    );
}

// verifies: T-015-04
#[test]
fn the_openings_of_a_reader_that_died_do_not_keep_the_dialers_for_the_next_one() {
    // The reader asks for eight connections to slow peers and dies. Four are being dialled; the four that wait for a
    // dialing thread belong to a reader that is gone, and are never dialled: the next reader's own opening is the
    // dialer's next call, not queued behind them.
    let peer = Peer::serve(GENESIS, true);
    let dir = state_directory("stale");
    let mut reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(16),
        &["die-with-eight"],
    );
    reader.state_dir = Some(dir.clone());
    reader.limits.egress_give_up_after_ms = 30_000;
    let rig = Rig::start_slow(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
        Some(Duration::from_secs(1)),
        None,
    );
    assert!(
        rig.host.wait_ready(&reader.name, READY),
        "{:?}",
        rig.host.log(&reader.name)
    );
    // Long enough for every stale opening the old pool still had to be dialled, if it were going to.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(rig.host.starts(&reader.name), 2);
    assert_eq!(
        rig.dialer.calls.load(Ordering::SeqCst),
        5,
        "the four dialled when the reader died, and the new reader's own"
    );
    assert_eq!(
        outcomes_for(&rig, "stale-"),
        vec![ConnectionOutcome::Unreachable; 8],
        "each of the eight recorded once"
    );
    drop(rig);
    let _ = std::fs::remove_dir_all(&dir);
}

// verifies: T-015-04
#[test]
fn an_opening_that_settles_while_the_host_stops_the_reader_is_answered_and_given_up() {
    // The host has told the reader to stop and waits for it to exit; its opening settles meanwhile. The reader is
    // answered (refused, the host being stopping) and the connection made for it is shut, so it has what it waited
    // for and leaves on its own, long before the host's bound.
    let peer = Peer::serve(GENESIS, true);
    let dir = state_directory("stopping");
    let mut reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(4),
        &["open-then-stop"],
    );
    reader.state_dir = Some(dir.clone());
    reader.limits.stop_within_ms = 20_000;
    reader.limits.egress_give_up_after_ms = 5_000;
    // The dialer takes a second to connect: the opening the reader sends once it is ready is on the pool when the stop
    // frame goes out.
    let rig = Rig::start_slow(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[("peer-a.kreivo.example", &peer)],
        None,
        Some(Duration::from_secs(1)),
    );
    assert!(rig.host.wait_ready(&reader.name, READY));
    let before = std::time::Instant::now();
    let dialer = rig.dialer.clone();
    drop(rig);
    let took = before.elapsed();
    let said = std::fs::read_to_string(dir.join("opened-on-stop")).unwrap_or_default();
    assert!(
        said.contains("host_stopping"),
        "the reader was answered: {said:?} (the dialer saw {} calls)",
        dialer.calls.load(Ordering::SeqCst)
    );
    assert!(
        took < Duration::from_secs(10),
        "and left on its own: {took:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A light client whose trust rule names one history source, which gives `bytes` bytes of a body.
fn with_history(bytes: usize) -> (ReaderConfig, Arc<StubConnector>, Peer) {
    let peer = Peer::serve(GENESIS, true);
    let mut reader = light_reader(
        "kreivo",
        &["peer-a.kreivo.example:p2p:30333"],
        kreivo_rule(2),
        &["history"],
    );
    reader.trust = TrustRule::LightClient(LightClientSources {
        history: vec![RpcEndpoint::new("https://archive.kreivo.example").expect("an endpoint")],
    });
    let connector = Arc::new(StubConnector::default());
    connector.set(
        "archive.kreivo.example",
        Box::new(move |_| {
            Ok(Response {
                status: 200,
                headers: Vec::new(),
                body: vec![b'x'; bytes],
            })
        }),
    );
    (reader, connector, peer)
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn light_client_reader_reads_its_history_sources_raw_and_nothing_else() {
    // Past the relay window of a connection, and under the egress layer's own bound on a response.
    let (reader, connector, peer) = with_history(400 << 10);
    let rig = Rig::start(
        vec![reader.clone()],
        connector.clone(),
        &[("peer-a.kreivo.example", &peer)],
    );
    assert!(rig.host.wait_ready(&reader.name, READY));
    let _ = ask(&rig.host, &reader, status_of("0xmove"));
    let line = |prefix: &str| logged(&rig.host, &reader, prefix, READY);
    assert_eq!(
        line("history declared: ").as_deref(),
        Some("answered 409600 bytes"),
        "{:?}",
        rig.host.log(&reader.name)
    );
    assert_eq!(
        line("history undeclared: ").as_deref(),
        Some("undeclared_destination")
    );
    assert!(!connector.dialled().iter().any(|d| d == "evil.example"));
}

// verifies: DEC-28
#[test]
fn a_light_clients_history_calls_have_a_budget_of_their_own_and_past_it_are_refused_not_fatal() {
    let (mut reader, connector, peer) = with_history(10);
    reader.limits.history_calls_per_window = 1;
    let rig = Rig::start(
        vec![reader.clone()],
        connector,
        &[("peer-a.kreivo.example", &peer)],
    );
    assert!(rig.host.wait_ready(&reader.name, READY));
    let answer = ask(&rig.host, &reader, status_of("0xmove"));
    assert!(unreadable(&answer).is_none(), "{answer:?}");
    let line = |prefix: &str| logged(&rig.host, &reader, prefix, READY);
    assert_eq!(
        line("history declared: ").as_deref(),
        Some("answered 10 bytes")
    );
    assert_eq!(line("history again: ").as_deref(), Some("limit_reached"));
}
