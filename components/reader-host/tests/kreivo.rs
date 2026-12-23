//! The real Kreivo reader (`readers/kreivo`, a workspace of its own) under the real reader host, with no network: the
//! host starts the binary in its jail, hands it its start frame and serves its calls, and every connection the reader
//! asks for finds nothing listening.
//!
//! The host answers a question with the same reasons whatever keeps a reader from passing its start-up checks
//! (`checks_not_passed` while it starts, `checks_timed_out` once the host gives up on it), so what tells "no network"
//! from "checkpoint too old" is the line the reader itself writes in the host's log.
//!
//! The tests need two builds of the reader, so they are ignored in a plain run; the `jail-probes` workflow builds both
//! and runs them with `--ignored`:
//!
//! - `RUTENT_KREIVO_READER`: the reader as committed;
//! - `RUTENT_KREIVO_READER_STALE`: the same source, built with the checkpoint's time in `specs/PINS` set long past.

#![cfg(target_os = "linux")]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use rutent_contracts::reader::{GenesisHash, NetworkIdentity};
use rutent_reader_host::config::ReaderLimits;
use rutent_reader_host::records::{CallRecord, ConnectionOutcome, ConnectionRecord};
use rutent_reader_host::{ReaderConfig, ReaderState};

/// The reader's pins, as committed: where Kreivo's genesis is read from.
const PINS: &str = include_str!("../../../readers/kreivo/specs/PINS");

/// The relay chain's spec, as committed: where its one bootnode is read from.
const RELAY_SPEC: &str = include_str!("../../../readers/kreivo/specs/kusama-light.json");

/// The name and port of the relay chain's bootnode, a `/dns/<name>/tcp/<port>/...` address: what the reader's light
/// client dials once it has started.
fn relay_bootnode() -> (String, u16) {
    let spec: serde_json::Value = serde_json::from_str(RELAY_SPEC).expect("the relay chain's spec");
    let address = spec["bootNodes"][0].as_str().expect("its bootnode");
    match address.split('/').collect::<Vec<_>>()[..] {
        ["", "dns", name, "tcp", port, ..] => (name.to_owned(), port.parse().expect("a port")),
        _ => panic!("a bootnode reached by name over TCP: {address}"),
    }
}

fn pinned_genesis() -> GenesisHash {
    let line = PINS
        .lines()
        .find(|l| l.starts_with("kreivo-light.json "))
        .expect("Kreivo's pin");
    GenesisHash::new(line.split_whitespace().last().expect("its genesis")).expect("a genesis hash")
}

/// Fails, saying so, once the committed relay checkpoint is 7 or more days old: the reader as committed then refuses
/// at its pins precheck and dials nothing, which would otherwise read as a fault of the network or the host.
fn the_committed_checkpoint_is_under_seven_days_old() {
    let made = PINS
        .lines()
        .find(|l| l.starts_with("kusama-light.json "))
        .and_then(|l| l.split_whitespace().nth(2))
        .expect("the relay checkpoint's time");
    // Both are `YYYY-MM-DDTHH:MM:SS`, then a suffix, so their first 19 characters order as the times do.
    let seven_days_ago = timestamp_before(Duration::from_secs(7 * 86_400));
    assert!(
        made[..19] > seven_days_ago.as_str()[..19],
        "the committed relay checkpoint (readers/kreivo/specs/PINS, made {made}) is 7 or more days old and has to \
         be renewed: the reader refuses it at start, so this test cannot run its no-network case"
    );
}

/// The reader whose binary `variable` names, as a light client, with `start_within` for its start-up checks. It is not
/// started again within the test, so that what the host says once it gave up stays said.
fn kreivo_reader(variable: &str, start_within: Duration) -> ReaderConfig {
    let program = std::env::var_os(variable)
        .unwrap_or_else(|| panic!("{variable} names no reader binary: build it first"));
    let mut reader = light_reader("kreivo", &[], kreivo_rule(8), &[]);
    reader.program = program.into();
    reader.args = Vec::new();
    reader.identity = NetworkIdentity::GenesisHash {
        hash: pinned_genesis(),
    };
    reader.limits = ReaderLimits {
        start_within_ms: u64::try_from(start_within.as_millis()).expect("a bound"),
        restart_after_ms: 600_000,
        ..ReaderLimits::default()
    };
    reader
}

/// A host of `reader` alone, over a network where no peer stands.
fn host_without_a_network(reader: &ReaderConfig) -> Rig {
    rutent_reader_host::jail::harden_host().expect("the host made undumpable");
    Rig::start(
        vec![reader.clone()],
        Arc::new(StubConnector::default()),
        &[],
    )
}

/// Waits up to `within` for a line of the reader's log that `wanted` takes, and gives it.
fn wait_line(
    rig: &Rig,
    reader: &ReaderConfig,
    within: Duration,
    wanted: impl Fn(&str) -> bool,
) -> String {
    let until = Instant::now() + within;
    loop {
        let log = rig.host.log(&reader.name);
        if let Some(line) = log.iter().find(|l| wanted(l)) {
            return line.clone();
        }
        assert!(
            Instant::now() < until && rig.host.state(&reader.name) == Some(ReaderState::Starting),
            "no such line: {:?}, {log:#?}",
            rig.host.state(&reader.name)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn why_unreadable(rig: &Rig, reader: &ReaderConfig) -> String {
    let answer = ask(&rig.host, reader, network_rules());
    unreadable(&answer)
        .unwrap_or_else(|| panic!("an answer with no network: {answer:?}"))
        .to_owned()
}

fn connections(rig: &Rig) -> Vec<ConnectionRecord> {
    rig.records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            CallRecord::Connection(c) => Some(c),
            _ => None,
        })
        .collect()
}

/// Asks while the reader's checks have not passed, then once the host has given up on them, and holds the reader to
/// one start, held to its jail, that never panicked.
fn the_host_never_takes_it(rig: &Rig, reader: &ReaderConfig, give_up: Duration) {
    assert_eq!(why_unreadable(rig, reader), "checks_not_passed");
    let until = Instant::now() + give_up;
    while rig.host.state(&reader.name) != Some(ReaderState::Down) {
        assert!(
            Instant::now() < until,
            "the host never gave up: {:#?}",
            rig.host.log(&reader.name)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(why_unreadable(rig, reader), "checks_timed_out");
    assert_eq!(rig.host.starts(&reader.name), 1);
    let log = rig.host.log(&reader.name);
    eprintln!("the reader's log: {log:#?}");
    assert!(
        log.iter().any(|l| l.starts_with(
            "rutent-reader-host: reader kreivo is down: checks_timed_out; its process: "
        )),
        "{log:#?}"
    );
    for never in [
        "host: the reader is not confined",
        "host: the reader didn't start",
        "host: start-up checks passed",
        "panicked",
    ] {
        assert!(!log.iter().any(|l| l.contains(never)), "{never}: {log:#?}");
    }
}

// verifies: DEC-28, REQ-MDL-7
#[test]
#[ignore = "needs RUTENT_KREIVO_READER, a build of readers/kreivo: the jail-probes workflow runs this"]
fn kreivo_reader_under_the_host_with_no_network_starts_and_says_its_check_got_no_answer() {
    the_committed_checkpoint_is_under_seven_days_old();
    // The reader waits 120 s for each answer of its light client (`CALL_TIMEOUT`); the host gives it longer.
    let start_within = Duration::from_secs(180);
    let reader = kreivo_reader("RUTENT_KREIVO_READER", start_within);
    let rig = host_without_a_network(&reader);

    // It started, confined itself and passed its pins precheck: only then does it start its light client, and only a
    // reader the host holds to its jail is served a connection.
    let (name, port) = relay_bootnode();
    let until = Instant::now() + Duration::from_secs(60);
    let dialled = loop {
        let found = connections(&rig)
            .into_iter()
            .find(|c| c.host == name && c.port == port);
        if let Some(found) = found {
            break found;
        }
        assert!(
            Instant::now() < until,
            "the light client dialled no relay bootnode: {:#?}, {:#?}",
            connections(&rig),
            rig.host.log(&reader.name)
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(dialled.outcome, ConnectionOutcome::Unreachable);

    let line = wait_line(&rig, &reader, start_within, |l| {
        l.starts_with("a start-up check could not be made: ")
    });
    assert_eq!(
        line,
        "a start-up check could not be made: chain_getFinalizedHead: no answer in time",
        "{:#?}",
        rig.host.log(&reader.name)
    );
    the_host_never_takes_it(&rig, &reader, start_within);
    let log = rig.host.log(&reader.name);
    assert!(!log.iter().any(|l| l.contains("checkpoint")), "{log:#?}");
    assert!(
        connections(&rig)
            .iter()
            .all(|c| c.outcome != ConnectionOutcome::Connected)
    );
}

// verifies: DEC-28
#[test]
#[ignore = "needs RUTENT_KREIVO_READER_STALE, a build of readers/kreivo: the jail-probes workflow runs this"]
fn kreivo_reader_under_the_host_with_an_old_checkpoint_says_so_and_starts_no_light_client() {
    let start_within = Duration::from_secs(20);
    let reader = kreivo_reader("RUTENT_KREIVO_READER_STALE", start_within);
    let rig = host_without_a_network(&reader);

    let line = wait_line(&rig, &reader, start_within, |l| {
        l.starts_with("the checkpoint of ")
    });
    let days = line
        .strip_prefix("the checkpoint of kusama-light.json is ")
        .and_then(|rest| rest.strip_suffix(" days old; it must be under 7 days"))
        .and_then(|days| days.parse::<u32>().ok());
    assert!(days.is_some_and(|d| d >= 7), "{line}");

    the_host_never_takes_it(&rig, &reader, start_within * 2);
    let log = rig.host.log(&reader.name);
    assert!(
        !log.iter()
            .any(|l| l.starts_with("a start-up check could not be made")),
        "{log:#?}"
    );
    assert_eq!(connections(&rig), Vec::new(), "no light client was started");
}
