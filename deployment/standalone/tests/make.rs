//! What `rutent-standalone make` writes, read back from the run's files.

use std::path::{Path, PathBuf};

use rutent_standalone::make::make;
use rutent_standalone::run::{Plan, Ports, Run, StateMachine};

/// Every file under `dir`, with its text.
fn files(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(&at).expect("the directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else {
                let text =
                    String::from_utf8_lossy(&std::fs::read(&path).expect("the file")).into_owned();
                found.push((path, text));
            }
        }
    }
    found
}

/// A run made in a fresh directory, listing T-031-03's EVM reader or not.
fn made(name: &str, listed_evm_reader: bool, cgroup: Option<&str>, sim: Option<&str>) -> PathBuf {
    made_with(name, listed_evm_reader, cgroup, sim, None)
}

/// [`made`], with the simulated network's reader and the sim chain it reads, as `--sim-reader` and `--sim-chain` make it.
fn made_with(
    name: &str,
    listed_evm_reader: bool,
    cgroup: Option<&str>,
    sim: Option<&str>,
    sim_reader: Option<rutent_standalone::run::SimReader>,
) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rutent-standalone-make-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let run = Run::at(&dir).expect("the run");
    make(
        &run,
        &Plan {
            name: "rutent-standalone".to_owned(),
            bin: dir.join("bin"),
            state_machine: StateMachine::PurposeBuilt,
            ports: Ports {
                transport: 18_440,
                reader: 18_441,
                key_store: 18_442,
            },
            key_store_image: "key-store:0@sha256:00".to_owned(),
            key_store_container: "rutent-standalone-key-store-test".to_owned(),
            listed_evm_reader,
            cgroup: cgroup.map(PathBuf::from),
            sim_guests: sim.map(PathBuf::from),
            sim_reader,
        },
    )
    .expect("made");
    dir
}

/// A run made without `--listed-reader invalid-evm-pool` lists no reader, and writes no `.invalid` endpoint anywhere:
/// the EVM reader at a pool that never resolves is a CI run's alone (`T-030-07`, the engineer's condition of
/// 2026-12-04). One made with it writes the reader in the reader host's configuration and the listing in the harness's
/// file, and its statement key's seed only under the run's secrets.
// verifies: DEC-28
#[test]
fn make_without_the_ci_switch_writes_no_invalid_endpoint() {
    let plain = made("plain", false, None, None);
    for (path, text) in files(&plain) {
        assert!(
            !text.contains(".invalid"),
            "{} names a .invalid endpoint",
            path.display()
        );
    }
    assert!(!plain.join("secrets/reader-seeds.json").exists());
    let reader_host: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plain.join("reader-host.json")).unwrap()).unwrap();
    assert_eq!(reader_host["readers"], serde_json::json!([]));

    let listed = made("listed", true, None, None);
    let holding: Vec<PathBuf> = files(&listed)
        .into_iter()
        .filter(|(_, text)| text.contains(".invalid"))
        .map(|(path, _)| path.strip_prefix(&listed).unwrap().to_path_buf())
        .collect();
    let mut holding: Vec<String> = holding.iter().map(|p| p.display().to_string()).collect();
    holding.sort();
    assert_eq!(holding, ["harness.json", "reader-host.json"]);
    assert!(listed.join("secrets/reader-seeds.json").exists());
    let _ = std::fs::remove_dir_all(plain);
    let _ = std::fs::remove_dir_all(listed);
}

/// A run made with `--cgroup DIR` writes the core host's settings with that subtree, at the platform's default bounds
/// (the settings' defaults), and one made without writes `"none"` (`T-030-10`).
// verifies: NFR-3
#[test]
fn make_names_the_delegated_cgroup_in_the_core_hosts_settings() {
    let settings = |dir: &PathBuf| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join("settings.json")).expect("the settings"))
            .expect("JSON")
    };
    let bounded = made(
        "cgroup",
        false,
        Some("/sys/fs/cgroup/rutent-test-run"),
        None,
    );
    assert_eq!(
        settings(&bounded)["platform"]["cgroup"],
        serde_json::json!({ "root": "/sys/fs/cgroup/rutent-test-run" })
    );
    let unbounded = made("no-cgroup", false, None, None);
    assert_eq!(
        settings(&unbounded)["platform"]["cgroup"],
        serde_json::json!("none")
    );
}

/// A run made with `--sim-guests DIR` lets the simulated reserve and exchange join (`T-030-02`): the proxy holds a role
/// for their modules and names each as its provider, the settings name the role's token and give the operator the
/// permissions a release's acceptance needs, and the seeds sit under the run's
/// secrets with the harness handed their file, each statement key's public half and the binaries' directory. A run made
/// without it holds none of that.
// verifies: REQ-OPS-4
#[test]
fn make_with_sim_guests_lets_the_simulated_providers_join() {
    let json = |dir: &PathBuf, file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join(file)).expect(file)).expect("JSON")
    };
    let joined = made("sim", false, None, Some("/guests"));
    let proxy = json(&joined, "proxy.json");
    assert_eq!(proxy["roles"]["providers"]["keys"], "rutent/providers/keys");
    assert_eq!(proxy["providers"]["sim-reserve"], "providers");
    assert_eq!(proxy["providers"]["sim-join-exchange"], "providers");
    let settings = json(&joined, "settings.json");
    assert!(settings["platform"]["tokens"]["providers"].is_string());
    let permissions = settings["registers"]["permissions"].to_string();
    assert!(
        permissions.contains("change:accept_module"),
        "{permissions}"
    );
    // The accounts come with `register-sim-providers`, not with the first start: a register that holds them has the
    // core host read their balances before any provider is admitted.
    assert_eq!(
        settings["registers"]["publisher_accounts"],
        serde_json::json!([])
    );
    rutent_standalone::make::register_sim_providers(&Run::at(&joined).expect("the run"))
        .expect("registered");
    assert_eq!(
        json(&joined, "settings.json")["registers"]["publisher_accounts"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    // The customer's and the beneficiary's accounts come with them, and the customer is a caller from the start.
    assert_eq!(
        json(&joined, "settings.json")["registers"]["accounts"],
        serde_json::json!({ "acct-1": "customer-party", "dest-acct": "beneficiary-party" })
    );
    let harness = json(&joined, "harness.json");
    assert!(harness["callers"]["customer"]["login"] == "customer-login");
    assert_eq!(harness["sim_providers"]["guests"], "/guests");
    for provider in ["sim-reserve", "sim-join-exchange"] {
        assert!(harness["sim_providers"]["providers"][provider]["statement_key"].is_string());
        let seeds = json(&joined, "secrets/sim-providers.json");
        assert!(
            seeds[provider]["advertising"].is_string() && seeds[provider]["statement"].is_string()
        );
    }
    let seeds = json(&joined, "secrets/sim-providers.json");
    for provider in ["sim-reserve", "sim-join-exchange"] {
        for kind in ["advertising", "statement"] {
            let seed = seeds[provider][kind].as_str().expect("a seed");
            assert!(
                !harness.to_string().contains(seed),
                "a seed is in harness.json"
            );
        }
    }

    let plain = made("no-sim", false, None, None);
    assert_eq!(json(&plain, "proxy.json")["roles"], serde_json::json!({}));
    assert_eq!(
        json(&plain, "settings.json")["platform"]["tokens"],
        serde_json::json!({})
    );
    assert!(json(&plain, "harness.json").get("sim_providers").is_none());
    assert!(!plain.join("secrets/sim-providers.json").exists());
}

/// A run made with `--sim-reader` and `--sim-chain` is a test run: the reader host's configuration says `test` and maps
/// the one TEST-NET-3 address the simulated network's peer is named by to the sim chain's, exactly, the reader is the
/// simulated reader in light-client mode under a rule that names that port, and the harness's file holds the listing
/// Core is asked for. A run made without them is a production-profile run: no profile, no mapped address, no
/// TEST-NET-3 address and no simulated reader anywhere in it (`T-030-02`, the engineer's ruling of 2026-12-07).
// verifies: DEC-28, NFR-6
#[test]
fn a_sim_reader_run_is_a_test_profile_run_and_a_plain_run_maps_nothing() {
    let sim = rutent_standalone::run::SimReader {
        program: PathBuf::from("/bin/sim_reader"),
        chain_peer: "127.0.0.1:41000".parse().unwrap(),
    };
    let test = made_with("with-sim-reader", false, None, Some("/sim"), Some(sim));
    let host: serde_json::Value =
        serde_json::from_slice(&std::fs::read(test.join("reader-host.json")).unwrap()).unwrap();
    assert_eq!(host["profile"], "test");
    assert_eq!(
        host["sim_dial"],
        serde_json::json!([{ "address": "203.0.113.7:30333", "to": "127.0.0.1:41000" }])
    );
    let reader = &host["readers"][0];
    assert_eq!(reader["name"], "sim-reader");
    assert_eq!(reader["network"], "sim-reserve-a-bank");
    assert_eq!(
        reader["args"],
        serde_json::json!(["light-client", "--peer", "203.0.113.7:p2p:30333"])
    );
    assert_eq!(
        reader["light_client"]["ports"],
        serde_json::json!([{ "protocol": "p2p", "port": 30333 }])
    );
    let harness: serde_json::Value =
        serde_json::from_slice(&std::fs::read(test.join("harness.json")).unwrap()).unwrap();
    assert_eq!(
        harness["sim_reader_listing"]["network"],
        "sim-reserve-a-bank"
    );
    // The core host is in the test profile, with the chain's host name mapped to its ingest and the chain's own CA
    // trusted besides the operator's; the chain's leaf and its CA are in the run.
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(test.join("settings.json")).unwrap()).unwrap();
    assert_eq!(settings["platform"]["profile"], "test");
    assert_eq!(
        settings["platform"]["egress_names"],
        serde_json::json!({ "sim-reserve-a-bank.chain.example": "127.0.0.1:41001" })
    );
    assert_eq!(
        settings["platform"]["extra_ca"],
        test.join("ca/sim-chain.pem").to_string_lossy().as_ref()
    );
    for file in [
        "ca/sim-chain.pem",
        "certs/sim-chain.pem",
        "secrets/sim-chain.key.pem",
    ] {
        assert!(test.join(file).is_file(), "{file}");
    }
    // The sim chain is a process of the run, started after the key store; the reader's own program has it beside it,
    // and its ingest is the next port up from its peer.
    assert_eq!(
        harness["control"]["processes"],
        serde_json::json!(["key-store", "sim-chain", "core-host", "reader-host"])
    );
    let sim = rutent_standalone::run::SimReader {
        program: PathBuf::from("/bin/sim_reader"),
        chain_peer: "127.0.0.1:41000".parse().unwrap(),
    };
    assert_eq!(sim.chain_program(), PathBuf::from("/bin/sim_chain"));
    assert_eq!(sim.chain_ingest(), "127.0.0.1:41001".parse().unwrap());
    assert!(
        std::fs::read_to_string(test.join("secrets/reader-seeds.json"))
            .unwrap()
            .contains("sim-reader"),
        "its statement key's seed is under the run's secrets"
    );

    let plain = made("plain-test-run", false, None, Some("/sim"));
    for (path, text) in files(&plain) {
        assert!(
            !text.contains("203.0.113.")
                && !text.contains("sim_dial")
                && !text.contains("\"sim-reader\""),
            "{} holds a simulated reader's power",
            path.display()
        );
    }
    let host: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plain.join("reader-host.json")).unwrap()).unwrap();
    assert!(host.get("profile").is_none(), "no profile: production");
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plain.join("settings.json")).unwrap()).unwrap();
    for key in ["profile", "egress_names", "extra_ca"] {
        assert!(
            settings["platform"].get(key).is_none(),
            "a run made without --sim-reader sets no platform {key}"
        );
    }
    assert!(!plain.join("certs/sim-chain.pem").exists());
    let harness: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plain.join("harness.json")).unwrap()).unwrap();
    assert_eq!(
        harness["control"]["processes"],
        serde_json::json!(["key-store", "core-host", "reader-host"]),
        "a run made without --sim-reader has no sim chain"
    );
}

/// The sim chain's ingest takes no client authentication, so a run made with a `--sim-chain` address that is not loopback
/// is refused, and the loopback ones (v4 and v6) are made (`T-030-02`, the review of #541).
// verifies: NFR-6
#[test]
fn make_refuses_a_sim_chain_that_is_not_on_loopback() {
    let sim = |at: &str| rutent_standalone::run::SimReader {
        program: PathBuf::from("/bin/sim_reader"),
        chain_peer: at.parse().unwrap(),
    };
    for ok in ["127.0.0.1:41000", "[::1]:41000"] {
        let run = made_with("loopback-chain", false, None, Some("/sim"), Some(sim(ok)));
        let _ = std::fs::remove_dir_all(run);
    }
    for bad in [
        "0.0.0.0:41000",
        "10.0.0.7:41000",
        "[::]:41000",
        "203.0.113.9:41000",
    ] {
        let refused = std::panic::catch_unwind(|| {
            made_with("public-chain", false, None, Some("/sim"), Some(sim(bad)))
        });
        assert!(refused.is_err(), "{bad} was made");
    }
}
