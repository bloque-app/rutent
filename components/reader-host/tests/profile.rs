//! The reader host's test-only power, `sim_dial` (`T-030-02`; the engineer's ruling of 2026-12-07): under the
//! production profile, which a configuration is unless it says `test`, a mapped address is refused at start, naming it;
//! under a test profile it is admitted, and the host's dialer connects the mapped address to the one it stands for and
//! every other address directly.

mod common;

use std::net::{SocketAddr, TcpListener};
use std::time::Duration;

use rutent_prov::egress::Dialer as _;
use rutent_prov::profile::Profile;
use rutent_reader_host::config::SimDial;
use rutent_reader_host::egress::MappedDialer;

fn mapped(to: SocketAddr) -> SimDial {
    SimDial {
        address: "203.0.113.7:30333".parse().unwrap(),
        to,
    }
}

// verifies: DEC-28, NFR-6
#[test]
fn a_production_host_refuses_a_mapped_address_and_a_test_host_admits_it() {
    let to: SocketAddr = "127.0.0.1:41000".parse().unwrap();
    let mut config = common::host_config(Vec::new());
    assert_eq!(config.profile, Profile::Production, "production by default");
    assert!(config.check().is_ok(), "no power asked, nothing refused");

    config.sim_dial = vec![mapped(to)];
    let refused = config.check().unwrap_err().to_string();
    assert!(
        refused.contains("sim_dial") && refused.contains("203.0.113.7:30333"),
        "{refused}"
    );

    config.profile = Profile::Test;
    assert!(config.check().is_ok());
    let line = config
        .profile
        .sim_line("rutent-reader-host", &config.powers())
        .expect("a SIM line");
    assert!(
        line.contains("203.0.113.7:30333 -> 127.0.0.1:41000"),
        "{line}"
    );

    config.sim_dial = vec![mapped(to), mapped(to)];
    assert!(
        config.check().unwrap_err().to_string().contains("twice"),
        "an address is mapped once"
    );
}

// verifies: DEC-28, NFR-6
#[test]
fn a_test_host_maps_an_address_only_to_loopback() {
    let mut config = common::host_config(Vec::new());
    config.profile = Profile::Test;
    for to in ["10.0.0.5:41000", "203.0.113.9:41000", "93.184.216.34:443"] {
        config.sim_dial = vec![mapped(to.parse().unwrap())];
        let refused = config.check().unwrap_err().to_string();
        assert!(
            refused.contains("loopback") && refused.contains(to),
            "{to} is not loopback: {refused}"
        );
    }
    for to in ["127.0.0.1:41000", "[::1]:41000"] {
        config.sim_dial = vec![mapped(to.parse().unwrap())];
        assert!(config.check().is_ok(), "{to} is loopback");
    }
}

// verifies: DEC-28
#[test]
fn a_host_with_no_profile_in_its_file_reads_as_production() {
    let text = serde_json::to_string(&common::host_config(Vec::new())).unwrap();
    let read: rutent_reader_host::HostConfig = serde_json::from_str(&text).unwrap();
    assert_eq!(read.profile, Profile::Production);
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    value.as_object_mut().unwrap().remove("profile");
    let without: rutent_reader_host::HostConfig = serde_json::from_value(value).unwrap();
    assert_eq!(without.profile, Profile::Production);
}

// verifies: DEC-28
#[test]
fn the_mapped_dialer_connects_a_mapped_address_to_its_target_and_no_other_address_is_mapped() {
    let stands_for = TcpListener::bind("127.0.0.1:0").unwrap();
    let dialer = MappedDialer::new(vec![mapped(stands_for.local_addr().unwrap())]);
    let timeout = Duration::from_secs(2);
    let stream = dialer
        .connect("203.0.113.7:30333".parse().unwrap(), timeout)
        .expect("the mapped address reaches its target");
    assert_eq!(
        stream.peer_addr().unwrap(),
        stands_for.local_addr().unwrap()
    );
    // Another address, or the same host on another port, is dialled as itself: here a closed loopback port.
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = other.local_addr().unwrap();
    drop(other);
    assert!(dialer.connect(closed, timeout).is_err());
    assert!(
        dialer
            .connect(
                "203.0.113.7:30334".parse().unwrap(),
                Duration::from_millis(200)
            )
            .is_err(),
        "only the exact address is mapped"
    );
}

/// The configuration `rutent-standalone make --sim-reader` writes (`deployment/standalone/src/make.rs`, `T-030-02`) is
/// one the host reads and admits under its test profile, and refuses once the profile is gone.
// verifies: DEC-28
#[test]
fn the_configuration_make_writes_for_a_sim_reader_run_reads_and_is_refused_without_its_profile() {
    let genesis = format!("0x{}", "ab".repeat(32));
    let key = common::listed_key("sim-reader");
    let text = serde_json::json!({
        "deployment": { "name": "rutent-standalone", "operator_key": common::deployment().operator_key },
        "protocol_version": "0.1.0",
        "memory": { "task_bytes": 2_000_000_000u64, "host_bytes": 512u64 << 20 },
        "readers": [{
            "name": "sim-reader",
            "network": "sim-reserve-a-bank",
            "version": "0.1.0",
            "identity": { "kind": "genesis_hash", "hash": genesis },
            "trust": { "rule": "light_client" },
            "program": "/bin/sim_reader",
            "args": ["light-client", "--peer", "203.0.113.7:p2p:30333"],
            "statement_key": key,
            "light_client": { "ports": [{ "protocol": "p2p", "port": 30333 }], "max_connections": 2 },
        }],
        "operator_ca_intermediates": ["0".repeat(64)],
        "profile": "test",
        "sim_dial": [{ "address": "203.0.113.7:30333", "to": "127.0.0.1:41000" }],
    });
    let mut config: rutent_reader_host::HostConfig =
        serde_json::from_value(text).expect("the host reads it");
    assert!(config.check().is_ok());
    config.profile = Profile::Production;
    assert!(config.check().is_err(), "a production host refuses it");
}

/// A host of `reader` under `config`'s profile, its dialer mapping the simulated network's public-looking peer to
/// `peer`, and its egress letting `let_through` past the special-purpose refusal.
fn host_of(
    config: rutent_reader_host::HostConfig,
    reader: &rutent_reader_host::config::ReaderConfig,
    peer: &common::Peer,
    let_through: Vec<SocketAddr>,
    records: std::sync::Arc<rutent_reader_host::records::MemoryRecords>,
) -> Result<rutent_reader_host::Host, rutent_reader_host::config::ConfigError> {
    use std::sync::Arc;
    rutent_reader_host::Host::start(
        config,
        rutent_reader_host::Services {
            keys: common::keys_of(std::slice::from_ref(reader)),
            network: rutent_reader_host::egress::Network {
                resolver: Arc::new(common::StubResolver::default()),
                connector: Arc::new(common::StubConnector::default()),
                dialer: Arc::new(MappedDialer::new(vec![mapped(peer.address)])),
                mapped: let_through,
            },
            records,
        },
    )
}

/// `reader`'s host's configuration: under the test profile, mapping the simulated network's peer to `peer` exactly,
/// or under production, mapping nothing.
fn config_of(
    reader: &rutent_reader_host::config::ReaderConfig,
    peer: &common::Peer,
    test: bool,
) -> rutent_reader_host::HostConfig {
    let mut config = common::host_config(vec![reader.clone()]);
    if test {
        config.profile = Profile::Test;
        config.sim_dial = vec![mapped(peer.address)];
    }
    config
}

/// The light-client connections a host of `reader` opened, by outcome, and whether it was ready: under the test
/// profile mapping the simulated network's peer (`test`) with its egress letting that address through, or under
/// production with nothing let through.
fn sim_peer_connections(
    reader: &rutent_reader_host::config::ReaderConfig,
    peer: &common::Peer,
    test: bool,
) -> (bool, Vec<rutent_reader_host::records::ConnectionOutcome>) {
    let records = std::sync::Arc::new(rutent_reader_host::records::MemoryRecords::new());
    let let_through = if test {
        vec![SIM_PEER.parse().unwrap()]
    } else {
        Vec::new()
    };
    let host = host_of(
        config_of(reader, peer, test),
        reader,
        peer,
        let_through,
        records.clone(),
    )
    .expect("a host");
    let ready = host.wait_ready(&reader.name, Duration::from_secs(10));
    let outcomes = records
        .all()
        .into_iter()
        .filter_map(|r| match r {
            rutent_reader_host::records::CallRecord::Connection(c) => Some(c.outcome),
            rutent_reader_host::records::CallRecord::Request(_) => None,
        })
        .collect();
    (ready, outcomes)
}

/// The simulated network's peer, as `make --sim-reader` names it.
const SIM_PEER: &str = "203.0.113.7:30333";

/// The simulated network's peer is named by a TEST-NET-3 address (RFC 5737), a special-purpose range the egress layer
/// refuses as no public peer. The address a test profile maps exactly is let through, since the dialer never takes it
/// off the host: the reader reaches the sim chain's stand-in and is ready. Deployment run 48182290776 showed the reader
/// refused (`address_not_allowed`) before the dialer was asked.
// verifies: DEC-28
#[test]
fn a_reader_reaches_the_address_a_test_profile_maps_through_the_egress_layer() {
    let peer = common::Peer::serve(common::GENESIS, true);
    let reader = common::light_reader(
        "sim-reader",
        &["203.0.113.7:p2p:30333"],
        common::kreivo_rule(2),
        &[],
    );
    let (ready, outcomes) = sim_peer_connections(&reader, &peer, true);
    assert!(ready, "{outcomes:?}");
    assert_eq!(
        outcomes.first(),
        Some(&rutent_reader_host::records::ConnectionOutcome::Connected),
        "{outcomes:?}"
    );
}

/// Without the address in the egress layer's mapped list (a production host's, which holds none), the same TEST-NET-3
/// peer stays refused, whatever the dialer would do with it.
// verifies: DEC-28
#[test]
fn an_unmapped_special_purpose_peer_stays_refused() {
    let peer = common::Peer::serve(common::GENESIS, true);
    let reader = common::light_reader(
        "sim-reader",
        &["203.0.113.7:p2p:30333"],
        common::kreivo_rule(2),
        &[],
    );
    let (ready, outcomes) = sim_peer_connections(&reader, &peer, false);
    assert!(!ready);
    assert_eq!(
        outcomes.first(),
        Some(&rutent_reader_host::records::ConnectionOutcome::AddressNotAllowed),
        "{outcomes:?}"
    );
}

/// The exception is the exact address and port mapped: the same TEST-NET-3 address on another port the reader's rule
/// declares stays refused (the engineer's review of #607).
// verifies: DEC-28
#[test]
fn the_mapped_address_on_another_declared_port_stays_refused() {
    let peer = common::Peer::serve(common::GENESIS, true);
    let reader = common::light_reader(
        "sim-reader",
        &["203.0.113.7:p2p:30333", "203.0.113.7:wss:443"],
        common::kreivo_rule(2),
        &[],
    );
    let (_, outcomes) = sim_peer_connections(&reader, &peer, true);
    use rutent_reader_host::records::ConnectionOutcome::{AddressNotAllowed, Connected};
    assert_eq!(outcomes, vec![Connected, AddressNotAllowed], "{outcomes:?}");
}

/// The guarantee lives where the egress does (the engineer's review of #607): `Host::start` refuses a network whose
/// mapped addresses aren't exactly its configuration's `sim_dial` under the test profile, so a production host lets
/// nothing through, whoever builds its network, and a test host lets through exactly what it maps.
// verifies: DEC-28
#[test]
fn a_host_refuses_mapped_addresses_its_test_profile_does_not_map() {
    let peer = common::Peer::serve(common::GENESIS, true);
    let reader = common::light_reader(
        "sim-reader",
        &["203.0.113.7:p2p:30333"],
        common::kreivo_rule(2),
        &[],
    );
    let records = || std::sync::Arc::new(rutent_reader_host::records::MemoryRecords::new());
    let sim: SocketAddr = SIM_PEER.parse().unwrap();
    let other: SocketAddr = "203.0.113.8:30333".parse().unwrap();
    for (test, let_through, why) in [
        (
            false,
            vec![sim],
            "a production host with an address let through",
        ),
        (
            true,
            vec![other],
            "a test host letting through an address it doesn't map",
        ),
        (
            true,
            vec![sim, other],
            "a test host letting through more than it maps",
        ),
        (
            true,
            Vec::new(),
            "a test host letting through less than it maps",
        ),
    ] {
        let refused = host_of(
            config_of(&reader, &peer, test),
            &reader,
            &peer,
            let_through,
            records(),
        )
        .expect_err(why);
        assert!(refused.to_string().contains("mapped"), "{why}: {refused}");
    }
    // Exactly what it maps, and, under production, nothing: both start.
    assert!(
        host_of(
            config_of(&reader, &peer, true),
            &reader,
            &peer,
            vec![sim],
            records()
        )
        .is_ok()
    );
    assert!(
        host_of(
            config_of(&reader, &peer, false),
            &reader,
            &peer,
            Vec::new(),
            records()
        )
        .is_ok()
    );
}
