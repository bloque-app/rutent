//! What `rutent-standalone make` writes, read back from the run's files.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rutent_standalone::make::make;
use rutent_standalone::run::{Plan, Ports, Run, StateMachine};
use serde_json::Value;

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

/// A directory holding stand-ins for `rutent-scenarios`' two examples, `sim_reader` and `sim_chain`, side by side, as a
/// build of both leaves them: what `make --sim-reader` hashes.
fn stand_in_programs(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rutent-standalone-stand-ins-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the directory");
    std::fs::write(dir.join("sim_reader"), b"the simulated reader").expect("sim_reader");
    std::fs::write(dir.join("sim_chain"), b"the sim chain").expect("sim_chain");
    dir
}

/// A run made in a fresh directory, listing T-031-03's EVM reader or not.
fn made(name: &str, cgroup: Option<&str>, sim: Option<&str>) -> PathBuf {
    made_with(name, cgroup, sim, None)
}

/// [`made`], with the simulated network's reader and the sim chain it reads, as `--sim-reader` and `--sim-chain` make it.
fn made_with(
    name: &str,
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
            networks: None,
            networks_overlay: None,
            cgroup: cgroup.map(PathBuf::from),
            sim_guests: sim.map(PathBuf::from),
            sim_reader,
            sim_kreivo: None,
            providers: Vec::new(),
            deadline_ms: None,
            max_admission_bytes: None,
        },
    )
    .expect("made");
    dir
}

/// A run made with the network list `networks` (`--networks`), or none: what `make` answers.
fn make_with_networks(name: &str, networks: Option<PathBuf>) -> (PathBuf, Result<(), String>) {
    let dir = std::env::temp_dir().join(format!(
        "rutent-standalone-make-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let run = Run::at(&dir).expect("the run");
    let made = make(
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
            networks,
            networks_overlay: None,
            cgroup: None,
            sim_guests: None,
            sim_reader: None,
            sim_kreivo: None,
            providers: Vec::new(),
            deadline_ms: None,
            max_admission_bytes: None,
        },
    );
    (dir, made.map(|_| ()).map_err(|e| e.to_string()))
}

/// A run made with the network list `networks` (`--networks`), or none.
fn made_with_networks(name: &str, networks: Option<PathBuf>) -> PathBuf {
    let (dir, made) = make_with_networks(name, networks);
    made.expect("made");
    dir
}

/// A run made without a network list lists no reader, and writes no `.invalid` endpoint anywhere: the EVM reader at a
/// pool that never resolves is the test list's alone (`T-030-07`, the engineer's condition of 2026-12-04; `T-030-11`).
/// One made with the checked-in test list writes the reader in the reader host's configuration and the listing in the
/// run's `networks.json`, and its statement key's seed only under the run's secrets.
// verifies: DEC-28
#[test]
fn make_without_the_test_list_writes_no_invalid_endpoint() {
    let plain = made("plain", None, None);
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

    let test_list = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../networks/test.json");
    let listed = made_with_networks("listed", Some(test_list));
    let holding: Vec<PathBuf> = files(&listed)
        .into_iter()
        .filter(|(_, text)| text.contains(".invalid"))
        .map(|(path, _)| path.strip_prefix(&listed).unwrap().to_path_buf())
        .collect();
    let mut holding: Vec<String> = holding.iter().map(|p| p.display().to_string()).collect();
    holding.sort();
    assert_eq!(holding, ["networks.json", "reader-host.json"]);
    assert!(listed.join("secrets/reader-seeds.json").exists());
    // A run made from the test list is a test run, so its reader host is told: a production host refuses a chain with no
    // confirmation floor, and the test list's chain has none. A production list's run names no profile (the default).
    let host_of = |dir: &PathBuf| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join("reader-host.json")).unwrap()).unwrap()
    };
    assert_eq!(host_of(&listed)["profile"], "test");
    assert!(host_of(&plain).get("profile").is_none());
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
    let bounded = made("cgroup", Some("/sys/fs/cgroup/rutent-test-run"), None);
    assert_eq!(
        settings(&bounded)["platform"]["cgroup"],
        serde_json::json!({ "root": "/sys/fs/cgroup/rutent-test-run" })
    );
    let unbounded = made("no-cgroup", None, None);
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
    let joined = made("sim", None, Some("/guests"));
    let proxy = json(&joined, "proxy.json");
    assert_eq!(proxy["roles"]["providers"]["keys"], "rutent/providers/keys");
    assert_eq!(proxy["providers"]["sim-reserve-settled"], "providers");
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
    assert_eq!(
        settings["registers"]["holding_accounts"],
        serde_json::json!([])
    );
    rutent_standalone::make::register_sim_providers(&Run::at(&joined).expect("the run"))
        .expect("registered");
    // The exchange's and the launch stub's nodes stay their publishers' private ones; the simulated reserve's ledger is the operator's public wallet node, with
    // an account of the operator's at it, and the bank side its orders close into the declared-private rail (`REQ-ORD-33`).
    assert_eq!(
        json(&joined, "settings.json")["registers"]["publisher_accounts"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "the exchange's and the launch stub's accounts stay their publishers' private ones"
    );
    let holding = json(&joined, "settings.json")["registers"]["holding_accounts"].clone();
    let held: Vec<&str> = holding
        .as_array()
        .expect("the holding accounts")
        .iter()
        .map(|account| account["node"].as_str().expect("a node"))
        .collect();
    assert_eq!(held, ["sim-reserve-settled-ledger"]);
    assert!(
        holding
            .as_array()
            .unwrap()
            .iter()
            .all(|account| { account["provider"] == rutent_standalone::make::SIM_OPERATOR_WALLET })
    );
    // The customer's and the beneficiary's accounts come with them, and the customer is a caller from the start.
    assert_eq!(
        json(&joined, "settings.json")["registers"]["accounts"],
        serde_json::json!({ "acct-1": "customer-party", "dest-acct": "beneficiary-party" })
    );
    // The launch stub's one destination reaches the harness's server on loopback, under a test profile (`D-M1`), and
    // the harness is told where to serve it and with which leaf; a run made without `--sim-guests` maps nothing.
    let platform = &json(&joined, "settings.json")["platform"];
    assert_eq!(platform["profile"], "test");
    assert_eq!(
        platform["egress_names"],
        serde_json::json!({ "origin.launch-stub.example": "127.0.0.1:18444" })
    );
    let harness = json(&joined, "harness.json");
    let origin = &harness["sim_providers"]["launch_origin"];
    assert_eq!(origin["address"], "127.0.0.1:18444");
    assert!(joined.join("certs/launch-origin.pem").exists());
    assert!(joined.join("secrets/launch-origin.key.pem").exists());
    assert!(harness["callers"]["customer"]["login"] == "customer-login");
    assert_eq!(harness["sim_providers"]["guests"], "/guests");
    for provider in ["sim-reserve-settled", "sim-join-exchange", "launch-stub"] {
        assert!(harness["sim_providers"]["providers"][provider]["statement_key"].is_string());
        let seeds = json(&joined, "secrets/sim-providers.json");
        assert!(
            seeds[provider]["advertising"].is_string() && seeds[provider]["statement"].is_string()
        );
    }
    let seeds = json(&joined, "secrets/sim-providers.json");
    for provider in ["sim-reserve-settled", "sim-join-exchange"] {
        for kind in ["advertising", "statement"] {
            let seed = seeds[provider][kind].as_str().expect("a seed");
            assert!(
                !harness.to_string().contains(seed),
                "a seed is in harness.json"
            );
        }
    }

    let plain = made("no-sim", None, None);
    assert_eq!(json(&plain, "proxy.json")["roles"], serde_json::json!({}));
    assert_eq!(
        json(&plain, "settings.json")["platform"]["tokens"],
        serde_json::json!({})
    );
    assert!(json(&plain, "harness.json").get("sim_providers").is_none());
    let plain_platform = &json(&plain, "settings.json")["platform"];
    assert!(
        plain_platform.get("profile").is_none() && plain_platform.get("egress_names").is_none()
    );
    assert!(!plain.join("certs/launch-origin.pem").exists());
    assert!(!plain.join("secrets/sim-providers.json").exists());
    // The registers-only fixture (each reserve's ledger on the operator's `holding_accounts`) is the test profile's alone: a run
    // without `--sim-guests` holds no such account, and registering the simulated providers on it is refused.
    assert_eq!(
        json(&plain, "settings.json")["registers"]["holding_accounts"],
        serde_json::json!([])
    );
    assert!(
        rutent_standalone::make::register_sim_providers(&Run::at(&plain).expect("the run"))
            .is_err()
    );
    assert_eq!(
        json(&plain, "settings.json")["registers"]["holding_accounts"],
        serde_json::json!([])
    );
}

/// A run made with `--sim-guests DIR` writes each simulated provider's manifest beside its advertising key's file
/// (`PROV-ADMIT` (3)), for `join-provider` to join it as it joins any provider: the key's file the owner's alone and
/// holding the provider's seed, the manifest naming no seed, its declaration the statement key the harness is handed,
/// its binaries in the guests' directory, and an evidence floor on each of its tuples.
// verifies: REQ-OPS-4, REQ-MDL-8
#[test]
fn make_with_sim_guests_writes_each_providers_manifest_for_join_provider() {
    use std::os::unix::fs::PermissionsExt as _;
    let json = |path: &Path| -> Value {
        serde_json::from_slice(&std::fs::read(path).expect("the file")).expect("JSON")
    };
    let joined = made("sim-manifests", None, Some("/guests"));
    let harness = json(&joined.join("harness.json"));
    let seeds = json(&joined.join("secrets/sim-providers.json"));
    for (provider, floors, sandboxed) in [
        (
            "sim-reserve-settled",
            2,
            "/guests/sim-reserve-sandboxed.wasm",
        ),
        (
            "sim-join-exchange",
            1,
            "/guests/sim-exchange-sandboxed.wasm",
        ),
        ("launch-stub", 2, "/guests/launch-stub-sandboxed.wasm"),
    ] {
        let named = &harness["sim_providers"]["providers"][provider];
        let path = PathBuf::from(named["manifest"].as_str().expect("a manifest"));
        assert_eq!(path, joined.join(format!("providers/{provider}.json")));
        let text = std::fs::read_to_string(&path).expect("the manifest");
        let seed = seeds[provider]["advertising"].as_str().expect("a seed");
        assert!(!text.contains(seed), "{provider}'s manifest holds its seed");
        let manifest = rutent_standalone::provider::Manifest::read(&path).expect("a manifest");
        assert_eq!(manifest.provider, provider);
        assert_eq!(manifest.version(), "1.0.0");
        assert_eq!(
            manifest.statement_key(),
            named["statement_key"].as_str().unwrap()
        );
        assert_eq!(manifest.evidence_floors.len(), floors, "{provider}");
        assert_eq!(manifest.terms.as_ref().unwrap()["provider"], provider);
        let raw = json(&path);
        assert_eq!(raw["parts"]["sandboxed"], sandboxed);
        let key = PathBuf::from(raw["advertising_key"].as_str().expect("a key's file"));
        assert_eq!(
            key,
            joined.join(format!("secrets/providers/{provider}.advertising"))
        );
        assert_eq!(
            std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_to_string(&key).unwrap(), seed);
        let key = manifest.advertising_key().expect("the key reads");
        assert!(!format!("{key:?}").contains(seed));
    }
    let plain = made("no-sim-manifests", None, None);
    assert!(!plain.join("providers").exists());
}

/// A network added after the first start (`PROV-ADMIT` (2), `add-network`): its reader's entry goes into the reader
/// host's configuration with a statement key the run makes (the host's memory grown for it), the key's seed under the
/// run's secrets, the owner's alone, beside any other; the listing names that key and the run's root as the reader's CA.
/// An entry that names its own key, lacks a field, or names a reader or network the run has is refused, writing
/// nothing.
// verifies: REQ-CAT-22, REQ-OPS-4
#[test]
fn a_network_added_after_the_first_start_gets_its_reader_and_seed_and_a_listing() {
    use std::os::unix::fs::PermissionsExt as _;
    let json = |path: &Path| -> Value {
        serde_json::from_slice(&std::fs::read(path).expect("the file")).expect("JSON")
    };
    let dir = made("add-network", None, None);
    let run = Run::at(&dir).expect("the run");
    let entry = dir.join("entry.json");
    let reader = serde_json::json!({
        "name": "added-reader",
        "network": "added-net",
        "version": "0.1.0",
        "identity": { "kind": "chain_id", "id": 4242 },
        "trust": { "rule": "rpc_pool", "quorum": 1, "endpoints": ["https://rpc.added.example"] },
        "program": dir.join("bin/rutent-evm-reader"),
        "args": [],
    });
    std::fs::write(&entry, reader.to_string()).unwrap();
    let before = json(&dir.join("reader-host.json"));
    let (listing, name, seed) =
        rutent_standalone::network_add::prepare(&run, &entry).expect("prepared");
    assert_eq!(name, "added-reader");
    let config = json(&dir.join("reader-host.json"));
    let readers = config["readers"].as_array().unwrap();
    assert_eq!(
        readers.len(),
        before["readers"].as_array().unwrap().len() + 1
    );
    let added = readers.last().unwrap();
    let statement_key = rutent_standalone::make::public_key(&seed).unwrap();
    assert_eq!(added["statement_key"], statement_key.as_str());
    assert_eq!(added["trust"], reader["trust"]);
    assert_eq!(
        config["memory"]["task_bytes"],
        serde_json::json!(
            rutent_standalone::make::READER_HOST_OWN
                + readers.len() as u64 * rutent_standalone::make::READER_BOUND
        )
    );
    let seeds_path = dir.join("secrets/reader-seeds.json");
    assert_eq!(json(&seeds_path)["added-reader"], seed.as_str());
    assert_eq!(
        std::fs::metadata(&seeds_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(listing["network"], "added-net");
    assert_eq!(
        listing["listing"]["reader"]["statement_key"],
        statement_key.as_str()
    );
    assert_eq!(
        listing["listing"]["endpoint"],
        serde_json::json!({ "host_setting": "reader-host", "reader": "added-reader" })
    );
    assert_eq!(listing["listing"]["identity"], reader["identity"]);
    let digest = listing["listing"]["reader"]["ca"]["value"]
        .as_str()
        .unwrap();
    // The CA the reader's leaf chains to: the SHA-256 of the run's root certificate's DER, in lower-case hex.
    let root = {
        use rustls::pki_types::CertificateDer;
        use rustls::pki_types::pem::PemObject as _;
        CertificateDer::from_pem_file(dir.join("ca/root.pem")).expect("the run's root")
    };
    let expected: String = ring::digest::digest(&ring::digest::SHA256, root.as_ref())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(digest, expected, "the listing's CA isn't the run's root");
    assert!(
        !listing.to_string().contains(&seed),
        "the listing holds the seed"
    );

    // Refusals, each writing nothing.
    let config_before = std::fs::read(dir.join("reader-host.json")).unwrap();
    for (edit, reason) in [
        (
            serde_json::json!({ "statement_key": "a2V5" }),
            "statement key",
        ),
        (
            serde_json::json!({ "name": "other", "network": "added-net" }),
            "already has",
        ),
        (serde_json::json!({ "network": "other-net" }), "already has"),
        (
            serde_json::json!({ "colour": "blue", "name": "x", "network": "y" }),
            "unknown field",
        ),
    ] {
        let mut changed = reader.clone();
        for (k, v) in edit.as_object().unwrap() {
            changed[k] = v.clone();
        }
        std::fs::write(&entry, changed.to_string()).unwrap();
        let refused = rutent_standalone::network_add::prepare(&run, &entry).expect_err(reason);
        assert!(refused.contains(reason), "{reason}: {refused}");
    }
    let mut lacking = reader.clone();
    lacking.as_object_mut().unwrap().remove("trust");
    lacking["name"] = serde_json::json!("x");
    lacking["network"] = serde_json::json!("y");
    std::fs::write(&entry, lacking.to_string()).unwrap();
    let refused = rutent_standalone::network_add::prepare(&run, &entry).expect_err("no trust");
    assert!(refused.contains("names no trust"), "{refused}");
    assert_eq!(
        std::fs::read(dir.join("reader-host.json")).unwrap(),
        config_before
    );
}

/// `add-network` on a run whose key store doesn't answer stops after the reader's entry and seed were written, and puts
/// both files back as they were, so the same entry can be added once the cause is fixed (`PROV-ADMIT` (2), #603's
/// review). The failure names the step it stopped at, and says what was rolled back.
// verifies: REQ-CAT-22
#[test]
fn add_network_stopped_after_its_files_were_written_puts_them_back() {
    let dir = made("add-network-back", None, None);
    let run = Run::at(&dir).expect("the run");
    let entry = dir.join("entry.json");
    std::fs::write(
        &entry,
        serde_json::json!({
            "name": "added-reader",
            "network": "added-net",
            "version": "0.1.0",
            "identity": { "kind": "chain_id", "id": "4242" },
            "trust": { "rule": "rpc_pool", "quorum": 1, "endpoints": ["https://rpc.added.example"] },
            "program": dir.join("bin/rutent-evm-reader"),
            "args": [],
        })
        .to_string(),
    )
    .unwrap();
    let config = std::fs::read(dir.join("reader-host.json")).unwrap();
    let seeds_path = dir.join("secrets/reader-seeds.json");
    let seeds = std::fs::read(&seeds_path).ok();
    // The run was made, never started: its key store doesn't answer.
    let refused = rutent_standalone::network_add::add_network(&run, &entry)
        .expect_err("no key store answers");
    assert!(refused.contains("stopped at key store"), "{refused}");
    assert!(refused.contains("rolled back"), "{refused}");
    assert_eq!(std::fs::read(dir.join("reader-host.json")).unwrap(), config);
    assert_eq!(std::fs::read(&seeds_path).ok(), seeds);
    assert!(!dir.join("networks.added").exists());
    // Nothing of it stays: the same entry is prepared again.
    rutent_standalone::network_add::prepare(&run, &entry).expect("the same entry, again");
}

/// `prepare` that writes the reader's seed and then can't write the reader host's configuration puts the seeds back:
/// it leaves nothing half-written (#603's review, Low (b)).
// verifies: REQ-CAT-22
#[test]
fn prepare_that_cannot_write_the_configuration_puts_the_seeds_back() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = made("add-network-half", None, None);
    let run = Run::at(&dir).expect("the run");
    let entry = dir.join("entry.json");
    std::fs::write(
        &entry,
        serde_json::json!({
            "name": "added-reader",
            "network": "added-net",
            "version": "0.1.0",
            "identity": { "kind": "chain_id", "id": "4242" },
            "trust": { "rule": "rpc_pool", "quorum": 1, "endpoints": ["https://rpc.added.example"] },
            "program": dir.join("bin/rutent-evm-reader"),
            "args": [],
        })
        .to_string(),
    )
    .unwrap();
    let config_path = dir.join("reader-host.json");
    let seeds_path = dir.join("secrets/reader-seeds.json");
    let config = std::fs::read(&config_path).unwrap();
    let seeds = std::fs::read(&seeds_path).ok();
    // The configuration can be read, not written.
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o444)).unwrap();
    let refused = rutent_standalone::network_add::prepare(&run, &entry);
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let refused = refused.expect_err("a configuration that can't be written");
    assert!(refused.contains("seeds put back"), "{refused}");
    assert_eq!(std::fs::read(&config_path).unwrap(), config);
    assert_eq!(std::fs::read(&seeds_path).ok(), seeds);
}

/// A run made with a network list configures exactly the readers its networks name and writes exactly its listings, one for
/// each network (`T-030-11`, `REQ-CAT-22`), with the spellings of the route assets its list names (`T-031-09`); a network
/// whose reader the run has no program for refuses the make; a run made with no list writes none.
// verifies: REQ-CAT-22, DEC-28
#[test]
fn make_with_a_network_list_configures_and_lists_exactly_its_networks() {
    let dir = std::env::temp_dir().join(format!("rutent-networks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let list = dir.join("one.json");
    std::fs::write(
        &list,
        r#"{"deployment":"test","networks":[{"network":"evm-a","identity":{"kind":"chain_id","id":"137"},
        "reader":{"name":"evm-reader","program":"evm-reader","version":"0.1.0"},
        "trust":{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]},"confirmations":3,
        "assets":{"USDC":"0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"}}]}"#,
    )
    .unwrap();
    let run = made_with_networks("with-a-list", Some(list.clone()));
    let host: serde_json::Value =
        serde_json::from_slice(&std::fs::read(run.join("reader-host.json")).unwrap()).unwrap();
    let readers = host["readers"].as_array().unwrap();
    assert_eq!(readers.len(), 1);
    assert_eq!(readers[0]["network"], "evm-a");
    assert_eq!(
        readers[0]["identity"],
        serde_json::json!({ "kind": "chain_id", "id": "137" })
    );
    assert_eq!(
        readers[0]["args"],
        serde_json::json!(["--confirmations", "3"])
    );
    let listed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(run.join("networks.json")).unwrap()).unwrap();
    let networks: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["network"].as_str().unwrap())
        .collect();
    assert_eq!(networks, ["evm-a"], "exactly the list's networks");
    assert_eq!(listed[0]["listing"]["trust"]["quorum"], 2);
    // The network's spellings, as its list names them, in the listing Core makes at the first start (`T-031-09`).
    assert_eq!(
        listed[0]["listing"]["assets"],
        serde_json::json!({ "USDC": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913" })
    );
    assert!(
        std::fs::read_to_string(run.join("secrets/reader-seeds.json"))
            .unwrap()
            .contains("evm-reader")
    );

    // A network whose reader this run has no program for refuses the make, rather than being left off the list.
    let other = dir.join("other.json");
    std::fs::write(
        &other,
        std::fs::read_to_string(&list)
            .unwrap()
            .replace("\"program\":\"evm-reader\"", "\"program\":\"sim-reader\""),
    )
    .unwrap();
    let refused =
        std::panic::catch_unwind(|| made_with_networks("with-an-unknown-reader", Some(other)));
    assert!(
        refused.is_err(),
        "the make refuses a network with no reader program"
    );

    // Two networks that share one reader name refuse the make: the reader host refuses a reader named twice.
    let shared = dir.join("shared.json");
    let one = std::fs::read_to_string(&list).unwrap();
    let two = one.replace(
        r#"]}"#,
        r#",{"network":"evm-b","identity":{"kind":"chain_id","id":"138"},"reader":{"name":"evm-reader","program":"evm-reader","version":"0.1.0"},
        "trust":{"rule":"rpc_pool","quorum":2,"endpoints":["https://c.example","https://d.example"]},"confirmations":3}]}"#,
    );
    std::fs::write(&shared, two).unwrap();
    let refused =
        std::panic::catch_unwind(|| made_with_networks("with-a-shared-reader", Some(shared)));
    assert!(
        refused.is_err(),
        "the make refuses two networks that share a reader's name"
    );

    // No list, no switch: no listings, and `up` has none to send and marks nothing.
    let plain = made_with_networks("without-a-list", None);
    assert!(!plain.join("networks.json").exists());
    rutent_standalone::list_networks(&Run::at(&plain).expect("the run")).expect("nothing to list");
    assert!(!plain.join("networks.listed").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The appointed checker is handed what `audit-check` needs and nothing of the run's secrets (`T-033-06`): the release
/// binary, the log's copy off the core host, the checkpoints' public key, the log's name and the schedule the core host's
/// settings name, so the checker's arguments are the host's own; and no seed is in the file.
// verifies: REQ-AUD-10
#[test]
fn the_harness_hands_the_checker_the_log_copy_the_public_key_and_the_schedule() {
    let dir = made("checker", None, None);
    let json = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join(file)).expect("the file")).expect("JSON")
    };
    let harness = json("harness.json");
    let settings = json("settings.json");
    let checker = &harness["checker"];
    assert!(
        checker["program"]
            .as_str()
            .is_some_and(|p| p.ends_with("bin/audit-check")),
        "{checker}"
    );
    assert_eq!(checker["history"], settings["log"]["copy"]);
    assert_eq!(checker["log"], settings["log"]["name"]);
    assert_eq!(checker["first"], settings["checkpoints"]["first"]);
    assert_eq!(
        checker["every_seconds"],
        settings["checkpoints"]["every_seconds"]
    );
    assert!(
        checker["key"].as_str().is_some_and(|k| !k.is_empty()),
        "{checker}"
    );
    // The checker's tool is the checker's, never a process of the deployment: neither the supervisor's list nor the
    // processes the harness is told it may control name it, so a later edit cannot quietly start it inside the run.
    assert!(
        rutent_standalone::run::PROCESSES
            .iter()
            .all(|process| !process.contains("audit-check")),
        "audit-check is among the run's managed processes"
    );
    let named: Vec<&str> = harness["control"]["processes"]
        .as_array()
        .expect("the harness's processes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        named.iter().all(|p| !p.contains("audit-check")),
        "{named:?}"
    );
    let seeds = json("secrets/seeds.json");
    for (_, seed) in seeds.as_object().expect("the seeds") {
        let seed = seed.as_str().expect("a seed");
        assert!(
            !harness.to_string().contains(seed),
            "a seed is in harness.json"
        );
    }
}

/// A run made with `--sim-reader` and `--sim-chain` is a test run: the reader host's configuration says `test` and maps
/// the one TEST-NET-3 address the simulated network's peer is named by to the sim chain's, exactly; the simulated
/// reader, in light-client mode under a rule that names that port, is written as an entry `add-network` adds after
/// `up` (`PROV-ADMIT` (3)), not configured at make. A run made without them is a production-profile run: no profile, no mapped address, no
/// TEST-NET-3 address and no simulated reader anywhere in it (`T-030-02`, the engineer's ruling of 2026-12-07).
// verifies: DEC-28, NFR-6
#[test]
fn a_sim_reader_run_is_a_test_profile_run_and_a_plain_run_maps_nothing() {
    let programs = stand_in_programs("with-sim-reader");
    let sim = rutent_standalone::run::SimReader {
        program: programs.join("sim_reader"),
        chain_peer: "127.0.0.1:41000".parse().unwrap(),
    };
    let test = made_with("with-sim-reader", None, Some("/sim"), Some(sim));
    let host: serde_json::Value =
        serde_json::from_slice(&std::fs::read(test.join("reader-host.json")).unwrap()).unwrap();
    assert_eq!(host["profile"], "test");
    assert_eq!(
        host["sim_dial"],
        serde_json::json!([{ "address": "203.0.113.7:30333", "to": "127.0.0.1:41000" }])
    );
    // The simulated reader isn't configured at make: the run writes its entry for `add-network` after `up` (`PROV-ADMIT`
    // (3)), as any network added after the first start is, and holds no seed or listing for it yet.
    assert_eq!(host["readers"], serde_json::json!([]), "no reader at make");
    let entry: serde_json::Value = serde_json::from_slice(
        &std::fs::read(test.join("sim-reader.json")).expect("the sim reader's entry"),
    )
    .unwrap();
    assert_eq!(entry["name"], "sim-reader");
    assert_eq!(entry["network"], "sim-reserve-settled-ledger");
    assert_eq!(
        entry["args"],
        serde_json::json!(["light-client", "--peer", "203.0.113.7:p2p:30333"])
    );
    assert_eq!(
        entry["light_client"]["ports"],
        serde_json::json!([{ "protocol": "p2p", "port": 30333 }])
    );
    assert!(
        entry.get("statement_key").is_none(),
        "add-network makes the key"
    );
    assert!(
        !std::fs::read_to_string(test.join("secrets/reader-seeds.json"))
            .unwrap_or_default()
            .contains("sim-reader"),
        "no seed for it before add-network"
    );
    let harness: serde_json::Value =
        serde_json::from_slice(&std::fs::read(test.join("harness.json")).unwrap()).unwrap();
    assert!(harness.get("sim_reader_listing").is_none());
    // add-network's files step takes the entry as it is, and lists the simulated network under its genesis hash, read
    // by a light client.
    let run = Run::at(&test).expect("the run");
    let (listing, name, _seed) =
        rutent_standalone::network_add::prepare(&run, &test.join("sim-reader.json"))
            .expect("prepared");
    assert_eq!(name, "sim-reader");
    assert_eq!(listing["network"], "sim-reserve-settled-ledger");
    assert_eq!(listing["listing"]["identity"]["kind"], "genesis_hash");
    assert_eq!(
        listing["listing"]["trust"],
        serde_json::json!({ "rule": "light_client" })
    );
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
    // The two stand-ins the run runs that aren't release binaries, by the process each runs under, at the path it was
    // found at and with the SHA-256 of the bytes make read (the engineer's ruling of 2026-12-08): the sim chain, and the
    // simulated reader, a child of the reader host. Nothing else.
    let stand_ins: serde_json::Value = serde_json::from_slice(
        &std::fs::read(test.join("stand-ins.json")).expect("stand-ins.json"),
    )
    .unwrap();
    let at = |file: &str| std::fs::canonicalize(programs.join(file)).unwrap();
    assert_eq!(
        stand_ins,
        serde_json::json!({
            "profile": "test",
            "stand_ins": [
                { "process": "sim-chain", "path": at("sim_chain"),
                  "sha256": rutent_standalone::util::sha256(b"the sim chain") },
                { "process": "reader-host", "path": at("sim_reader"),
                  "sha256": rutent_standalone::util::sha256(b"the simulated reader") },
            ],
        })
    );
    // The sim chain's ingest speaks TLS on a leaf of the run's own, as a provider's egress calls it.
    for file in ["certs/sim-chain.pem", "secrets/sim-chain.key.pem"] {
        assert!(test.join(file).is_file(), "{file}");
    }
    assert!(
        std::fs::read_to_string(test.join("secrets/reader-seeds.json"))
            .unwrap()
            .contains("sim-reader"),
        "after add-network's files step, its statement key's seed is under the run's secrets"
    );

    let plain = made("plain-test-run", None, Some("/sim"));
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
    let harness: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plain.join("harness.json")).unwrap()).unwrap();
    assert_eq!(
        harness["control"]["processes"],
        serde_json::json!(["key-store", "core-host", "reader-host"]),
        "a run made without --sim-reader has no sim chain"
    );
    assert!(
        !plain.join("stand-ins.json").exists(),
        "a production-profile run has no stand-ins manifest"
    );
}

/// `make --sim-reader` writes the stand-ins manifest from the files it hashes, so a stand-in that isn't built stops it:
/// it names the program, and no manifest is written by hand in its place.
// verifies: NFR-6
#[test]
fn a_sim_reader_run_whose_sim_chain_is_not_built_is_not_made() {
    let programs = stand_in_programs("chain-not-built");
    std::fs::remove_file(programs.join("sim_chain")).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "rutent-standalone-make-chain-not-built-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let run = Run::at(&dir).expect("the run");
    let err = make(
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
            networks: None,
            networks_overlay: None,
            cgroup: None,
            sim_guests: Some(PathBuf::from("/sim")),
            sim_reader: Some(rutent_standalone::run::SimReader {
                program: programs.join("sim_reader"),
                chain_peer: "127.0.0.1:41000".parse().unwrap(),
            }),
            sim_kreivo: None,
            providers: Vec::new(),
            deadline_ms: None,
            max_admission_bytes: None,
        },
    )
    .expect_err("a stand-in that isn't built");
    assert!(err.contains("sim_chain"), "{err}");
    assert!(!dir.join("stand-ins.json").exists());
}

/// A production-profile run refuses any stand-ins manifest (the engineer's ruling of 2026-12-08): with one planted in
/// it, `up` and `start` start nothing and say why, before they reach any process.
// verifies: NFR-6
#[test]
fn a_production_profile_run_refuses_any_stand_ins_manifest() {
    let plain = made("production-with-stand-ins", None, None);
    std::fs::write(
        plain.join("stand-ins.json"),
        r#"{"profile":"test","stand_ins":[]}"#,
    )
    .unwrap();
    let run = Run::at(&plain).expect("the run");
    for refused in [
        rutent_standalone::up(&run),
        rutent_standalone::start(&run, "core-host"),
        rutent_standalone::start(&run, "key-store"),
    ] {
        let err = refused.expect_err("refused");
        assert!(err.contains("stand-ins manifest"), "{err}");
    }
}

/// The reader host lists the same intermediates as the core host (`T-030-23`, `m4-operator-ca`): its configuration names
/// the intermediate that issues the run's leaves, by the fingerprint the core host's settings accept, so withdrawing one
/// is taking it off both.
// verifies: DEC-28
#[test]
fn the_reader_host_lists_the_intermediates_the_core_host_accepts() {
    let dir = made("reader-intermediates", None, None);
    let json = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.join(file)).expect("the file")).expect("JSON")
    };
    let settings = json("settings.json");
    let reader = json("reader-host.json");
    let listed = settings["operator_ca"]["intermediates"].clone();
    assert!(listed.as_array().is_some_and(|l| !l.is_empty()), "{listed}");
    assert_eq!(reader["operator_ca_intermediates"], listed);
}

/// On a production-profile run, `add-network` runs release binaries alone (the engineer's review of #607): a reader
/// whose program isn't in the run's release directory, by its path or by where a link in it leads, is refused before
/// anything is written, and so is any entry while a stand-ins manifest is in the run. A test run's simulated reader,
/// outside the release directory, is the stand-in its manifest lists (`a_sim_reader_run_is_a_test_profile_run_…`).
// verifies: NFR-6, REQ-OPS-4
#[test]
fn add_network_on_a_production_run_refuses_a_program_outside_the_release() {
    let dir = made("add-network-release-only", None, None);
    let run = Run::at(&dir).expect("the run");
    let programs = stand_in_programs("add-network-release-only");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::os::unix::fs::symlink(programs.join("sim_reader"), dir.join("bin/linked-reader")).unwrap();
    let entry = dir.join("entry.json");
    let with = |program: PathBuf| {
        std::fs::write(
            &entry,
            serde_json::json!({
                "name": "added-reader",
                "network": "added-net",
                "version": "0.1.0",
                "identity": { "kind": "chain_id", "id": "4242" },
                "trust": { "rule": "rpc_pool", "quorum": 1, "endpoints": ["https://rpc.added.example"] },
                "program": program,
                "args": [],
            })
            .to_string(),
        )
        .unwrap();
    };
    let config = std::fs::read(dir.join("reader-host.json")).unwrap();
    for (program, why) in [
        (
            programs.join("sim_reader"),
            "a stand-in, outside the release",
        ),
        (
            dir.join("bin/../elsewhere/rutent-evm-reader"),
            "a path that leaves the release",
        ),
        (
            dir.join("bin/linked-reader"),
            "a link in the release that leads out of it",
        ),
        (PathBuf::from("rutent-evm-reader"), "a relative path"),
    ] {
        with(program);
        let refused = rutent_standalone::network_add::prepare(&run, &entry).expect_err(why);
        assert!(refused.contains("release"), "{why}: {refused}");
        assert_eq!(
            std::fs::read(dir.join("reader-host.json")).unwrap(),
            config,
            "{why}"
        );
    }
    // A stand-ins manifest in a production-profile run refuses every entry, the release's own included.
    with(dir.join("bin/rutent-evm-reader"));
    std::fs::write(
        dir.join("stand-ins.json"),
        r#"{"profile":"test","stand_ins":[]}"#,
    )
    .unwrap();
    let refused = rutent_standalone::network_add::prepare(&run, &entry).expect_err("a manifest");
    assert!(refused.contains("stand-ins manifest"), "{refused}");
    std::fs::remove_file(dir.join("stand-ins.json")).unwrap();
    // The release's own reader is taken.
    assert!(rutent_standalone::network_add::prepare(&run, &entry).is_ok());
}

/// The sim chain's ingest leaf verifies against the run's root, through the run's intermediate, for the name a
/// provider's egress dials it by, and for no other (the engineer's review of #607).
// verifies: DEC-28
#[test]
fn the_sim_chains_leaf_verifies_against_the_runs_root_for_its_name_alone() {
    use rustls::client::danger::ServerCertVerifier as _;
    use rustls::pki_types::pem::PemObject as _;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    let programs = stand_in_programs("sim-chain-leaf");
    let dir = made_with(
        "sim-chain-leaf",
        None,
        Some("/sim"),
        Some(rutent_standalone::run::SimReader {
            program: programs.join("sim_reader"),
            chain_peer: "127.0.0.1:41000".parse().unwrap(),
        }),
    );
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_file(dir.join("ca/root.pem")).expect("the run's root"))
        .unwrap();
    let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
        std::sync::Arc::new(roots),
        std::sync::Arc::new(rustls::crypto::ring::default_provider()),
    )
    .build()
    .unwrap();
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(dir.join("certs/sim-chain.pem"))
            .expect("the leaf's chain")
            .collect::<Result<_, _>>()
            .expect("certificates");
    let (leaf, intermediates) = chain.split_first().expect("a leaf");
    let verify = |name: &str| {
        verifier.verify_server_cert(
            leaf,
            intermediates,
            &ServerName::try_from(name.to_owned()).unwrap(),
            &[],
            UnixTime::now(),
        )
    };
    assert!(verify(rutent_standalone::make::SIM_CHAIN_HOST).is_ok());
    assert!(verify("origin.launch-stub.example").is_err());
}

/// A production run's EVM reader is never made without its depth (it exits 2 without one and would restart for ever):
/// `make` refuses a production list's EVM network with no confirmations or zero, naming the network; the shipped
/// production list makes, and each reader's arguments carry Base's 200 and Polygon's 20. A test list keeps today's
/// behaviour.
// verifies: REQ-PRT-1
#[test]
fn make_refuses_a_production_evm_network_without_confirmations() {
    let lists = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../networks");
    let shipped = std::fs::read_to_string(lists.join("production.json")).expect("the list");
    let scratch = std::env::temp_dir().join(format!("rutent-make-lists-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("a directory");
    let list = |name: &str, text: &str| {
        let path = scratch.join(name);
        std::fs::write(&path, text).expect("the list");
        path
    };
    // A list giving Base 5 is refused at `make`, not only when the reader host starts.
    let shallow = shipped.replace("\"confirmations\": 200", "\"confirmations\": 5");
    assert_ne!(shallow, shipped);
    let (dir, made) = make_with_networks("shallow", Some(list("shallow", &shallow)));
    let refused = made.expect_err("a list giving Base 5");
    assert!(
        refused.contains("network evm-a") && refused.contains("floor"),
        "{refused}"
    );
    let _ = std::fs::remove_dir_all(dir);
    let without = shipped.replace(",\n      \"confirmations\": 200", "");
    assert_ne!(without, shipped, "evm-a's depth was removed");
    for (name, text, network) in [
        ("missing", without.clone(), "evm-a"),
        (
            "zero",
            shipped.replace("\"confirmations\": 20\n", "\"confirmations\": 0\n"),
            "evm-b",
        ),
    ] {
        let (dir, made) = make_with_networks(name, Some(list(name, &text)));
        let refused = made.expect_err(name);
        assert!(
            refused.contains(&format!("network {network}")) && refused.contains("confirmations"),
            "{name}: {refused}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    let (dir, made) = make_with_networks("production", Some(list("production.json", &shipped)));
    made.expect("the shipped production list makes");
    let host: Value =
        serde_json::from_slice(&std::fs::read(dir.join("reader-host.json")).expect("the file"))
            .expect("JSON");
    assert!(
        host.get("profile").is_none(),
        "a production list's host runs as production"
    );
    let args = |name: &str| {
        host["readers"]
            .as_array()
            .expect("readers")
            .iter()
            .find(|r| r["name"] == name)
            .map(|r| r["args"].clone())
    };
    assert_eq!(
        args("evm-reader-a"),
        Some(serde_json::json!(["--confirmations", "200"]))
    );
    assert_eq!(
        args("evm-reader-b"),
        Some(serde_json::json!(["--confirmations", "20"]))
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(scratch);
}

/// A directory holding stand-in bytes for the `sim-kreivo-reader` example and another program.
fn sim_kreivo_programs(name: &str) -> PathBuf {
    let programs = std::env::temp_dir().join(format!(
        "rutent-standalone-sim-kreivo-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&programs);
    std::fs::create_dir_all(&programs).unwrap();
    std::fs::write(programs.join("sim-kreivo-reader"), b"the simulated reader").unwrap();
    std::fs::write(programs.join("another"), b"another program").unwrap();
    programs
}

/// The plan of a run at `dir` with the simulated reader of Kreivo at `program`, and no simulated providers.
fn sim_kreivo_plan(dir: &Path, program: PathBuf, networks: Option<PathBuf>) -> Plan {
    Plan {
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
        networks,
        networks_overlay: None,
        cgroup: None,
        sim_guests: None,
        sim_reader: None,
        sim_kreivo: Some(rutent_standalone::run::SimKreivo {
            program,
            node: "127.0.0.1:41002".parse().unwrap(),
        }),
        providers: Vec::new(),
        deadline_ms: None,
        max_admission_bytes: None,
    }
}

/// Such a run, made: its directory and the simulated reader's path.
fn made_sim_kreivo(name: &str) -> (PathBuf, PathBuf) {
    let programs = sim_kreivo_programs(name);
    let (dir, program) = (programs.join("run"), programs.join("sim-kreivo-reader"));
    make(
        &Run::at(&dir).unwrap(),
        &sim_kreivo_plan(&dir, program.clone(), None),
    )
    .expect("made");
    (dir, program)
}

fn json_of(path: PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// The entry `make` wrote, changed by `change`, at `RUN/changed.json`.
fn changed_entry(dir: &Path, change: impl FnOnce(&mut Value)) -> PathBuf {
    let mut entry = json_of(dir.join("sim-kreivo-reader.json"));
    change(&mut entry);
    let path = dir.join("changed.json");
    std::fs::write(&path, entry.to_string()).unwrap();
    path
}

/// The reason `add-network` refuses `entry` in the run at `dir`, having written nothing.
fn refused_add(dir: &Path, entry: &Path) -> String {
    let config = std::fs::read(dir.join("reader-host.json")).unwrap();
    let refused = rutent_standalone::network_add::prepare(&Run::at(dir).unwrap(), entry)
        .expect_err("refused");
    assert_eq!(std::fs::read(dir.join("reader-host.json")).unwrap(), config);
    refused.to_string()
}

/// `--sim-kreivo-reader` (**simulated: trusts one local node, checks no proofs**): the run maps the reader's one address to
/// the local fork under the `test` profile, hashes the program, and writes its entry, saying what it is.
// verifies: DEC-28
#[test]
fn a_run_with_the_simulated_reader_of_kreivo_maps_its_one_address_to_the_fork_and_says_what_it_is()
{
    let (dir, _) = made_sim_kreivo("make");
    let host = json_of(dir.join("reader-host.json"));
    assert_eq!(host["profile"], "test");
    assert_eq!(
        host["sim_dial"],
        serde_json::json!([{ "address": "203.0.113.9:8000", "to": "127.0.0.1:41002" }])
    );
    let entry = json_of(dir.join("sim-kreivo-reader.json"));
    assert_eq!(
        entry["note"],
        "simulated: trusts one local node, checks no proofs"
    );
    assert_eq!(entry["args"], serde_json::json!([]));
    // Kreivo's own genesis, as its reader pins it: a local fork of it carries it too.
    let pins = include_str!("../../../readers/kreivo/specs/PINS");
    assert!(pins.contains(entry["identity"]["hash"].as_str().unwrap()));
    assert_eq!(
        json_of(dir.join("stand-ins.json"))["stand_ins"][0]["sha256"],
        rutent_standalone::util::sha256(b"the simulated reader")
    );
    let programs = sim_kreivo_programs("make-another");
    let other = programs.join("run");
    let plan = sim_kreivo_plan(&other, programs.join("another"), None);
    assert!(make(&Run::at(&other).unwrap(), &plan).is_err());
}

/// The reader trusts one node and checks no proofs, so the Core that asks it runs under the `test` profile too, whatever
/// else the run has.
// verifies: DEC-28, NFR-6
#[test]
fn a_run_with_the_simulated_reader_of_kreivo_puts_core_under_the_test_profile() {
    let (dir, _) = made_sim_kreivo("core-profile");
    assert_eq!(
        json_of(dir.join("settings.json"))["platform"]["profile"],
        "test"
    );
}

// verifies: DEC-28, NFR-6
#[test]
fn a_production_profile_run_refuses_the_simulated_reader_of_kreivo() {
    let (simulated, _) = made_sim_kreivo("for-production");
    let dir = made("sim-kreivo-production", None, None);
    let why = refused_add(&dir, &simulated.join("sim-kreivo-reader.json"));
    assert!(why.contains("from the run's own program path"), "{why}");
}

// verifies: DEC-28
#[test]
fn add_network_takes_the_simulated_reader_of_kreivo_from_the_runs_own_path_with_its_note_alone() {
    let (dir, program) = made_sim_kreivo("add");
    let elsewhere = sim_kreivo_programs("add-elsewhere").join("sim-kreivo-reader");
    let why = refused_add(
        &dir,
        &changed_entry(&dir, |e| e["program"] = serde_json::json!(elsewhere)),
    );
    assert!(why.contains("from the run's own program path"), "{why}");
    let why = refused_add(
        &dir,
        &changed_entry(&dir, |e| {
            e.as_object_mut().unwrap().remove("note");
        }),
    );
    assert!(why.contains("its note says what it is"), "{why}");
    // Its bytes are the ones the run hashed.
    std::fs::write(&program, b"another program under the same name").unwrap();
    let why = refused_add(&dir, &dir.join("sim-kreivo-reader.json"));
    assert!(why.contains("the run hashed"), "{why}");
    std::fs::write(&program, b"the simulated reader").unwrap();
    let (prepared, name, _) = rutent_standalone::network_add::prepare(
        &Run::at(&dir).unwrap(),
        &dir.join("sim-kreivo-reader.json"),
    )
    .expect("the run's own reader");
    assert_eq!(name, "sim-kreivo-reader");
    assert_eq!(
        prepared["note"],
        "simulated: trusts one local node, checks no proofs"
    );
    let host = std::fs::read_to_string(dir.join("reader-host.json")).unwrap();
    assert!(host.contains("sim-kreivo-reader"));
    assert!(
        !host.contains("\"note\"") && !host.contains("checks no proofs"),
        "{host}"
    );
}

/// The simulated reader excuses its own program alone: every other program in its run is a release binary.
// verifies: DEC-28, NFR-6, REQ-OPS-4
#[test]
fn a_run_with_the_simulated_reader_of_kreivo_adds_no_other_program_from_outside_the_release() {
    let (dir, _) = made_sim_kreivo("others");
    let outside = sim_kreivo_programs("others-outside").join("another");
    let other = |program: PathBuf| {
        changed_entry(&dir, |e| {
            e["name"] = serde_json::json!("another-reader");
            e["network"] = serde_json::json!("another-network");
            e["program"] = serde_json::json!(program);
            e.as_object_mut().unwrap().remove("note");
        })
    };
    let why = refused_add(&dir, &other(outside));
    assert!(why.contains("isn't a binary of the run's release"), "{why}");
    rutent_standalone::network_add::prepare(
        &Run::at(&dir).unwrap(),
        &other(dir.join("bin/rutent-evm-reader")),
    )
    .expect("a release binary");
}

// verifies: DEC-28
#[test]
fn make_refuses_the_simulated_reader_of_kreivo_on_a_production_list() {
    let programs = sim_kreivo_programs("production-list");
    let list = programs.join("production.json");
    std::fs::write(&list, r#"{"deployment":"production","networks":[]}"#).unwrap();
    let dir = programs.join("run");
    let plan = sim_kreivo_plan(&dir, programs.join("sim-kreivo-reader"), Some(list));
    let refused = make(&Run::at(&dir).unwrap(), &plan)
        .expect_err("refused")
        .to_string();
    assert!(refused.contains("not a production list's"), "{refused}");
}

// verifies: DEC-28
#[test]
fn the_command_line_refuses_a_fork_that_is_not_on_loopback() {
    let programs = sim_kreivo_programs("cli");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rutent-standalone"))
        .arg("make")
        .arg(programs.join("run"))
        .arg("--bin")
        .arg(&programs)
        .args(["--key-store-image", "key-store:0@sha256:00"])
        .args(["--state-machine", "purpose-built"])
        .arg("--sim-kreivo-reader")
        .arg(programs.join("sim-kreivo-reader"))
        .args(["--sim-kreivo-node", "192.0.2.1:9944"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("is not a loopback address"), "{said}");
    assert!(!programs.join("run/reader-host.json").exists());
}

/// The supervisor's binary, which the command line's flags are read by.
const SUPERVISOR: &str = env!("CARGO_BIN_EXE_rutent-standalone");

/// `rutent-standalone make` on the purpose-built store with `flags`, in a fresh directory: that directory, the run's
/// (`run` under it) and what the command answered. `providers`, where given, is written to a file `--providers` names.
fn cli(name: &str, providers: Option<&str>, flags: &[&str]) -> (PathBuf, PathBuf, Output) {
    let base = std::env::temp_dir()
        .canonicalize()
        .expect("the temporary directory")
        .join(format!(
            "rutent-standalone-cli-{name}-{}",
            std::process::id()
        ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("bin")).expect("the directory");
    let dir = base.join("run");
    let mut command = Command::new(SUPERVISOR);
    command
        .arg("make")
        .arg(&dir)
        .arg("--bin")
        .arg(base.join("bin"))
        .args(["--key-store-image", "key-store:0@sha256:00"])
        .args(["--state-machine", "purpose-built"])
        .args(flags);
    if let Some(list) = providers {
        std::fs::write(base.join("providers.json"), list).expect("the list");
        command.arg("--providers").arg(base.join("providers.json"));
    }
    let output = command.output().expect("the supervisor");
    (base, dir, output)
}

/// [`cli`], which must make the run.
fn cli_made(name: &str, providers: Option<&str>, flags: &[&str]) -> (PathBuf, PathBuf) {
    let (base, dir, output) = cli(name, providers, flags);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (base, dir)
}

/// The JSON in the run's file `file`.
fn read_json(dir: &Path, file: &str) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join(file)).expect(file)).expect("JSON")
}

/// A run made without `--providers` and with no other optional flag holds the files `tests/golden/plain-run` names and no
/// other, and each settings file byte for byte, once what differs from run to run (paths, keys, a fingerprint, a time)
/// is replaced by its name. It holds the two bounds' defaults too.
// verifies: REQ-OPS-4
#[test]
fn make_without_providers_writes_these_bytes() {
    let (base, dir) = cli_made("golden", None, &[]);
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/plain-run");

    let settings = read_json(&dir, "settings.json");
    let text = |value: &Value| value.as_str().expect("text").to_owned();
    let supervisor = Path::new(SUPERVISOR);
    let replaced = [
        (supervisor.display().to_string(), "SUPERVISOR"),
        (
            supervisor
                .with_file_name("rutent-cutover")
                .display()
                .to_string(),
            "CUTOVER",
        ),
        (base.display().to_string(), "BASE"),
        (
            text(&read_json(&dir, "proxy.json")["deployment"]["operator_key"]),
            "OPERATOR_KEY",
        ),
        (
            text(&settings["operator_ca"]["intermediates"][0]),
            "INTERMEDIATE",
        ),
        // Quoted: the bare version is inside the transport's address too.
        (
            format!("\"{}\"", rutent_standalone::make::PROTOCOL_VERSION),
            "\"PROTOCOL_VERSION\"",
        ),
        (text(&settings["checkpoints"]["first"]), "FIRST"),
        (
            text(&read_json(&dir, "harness.json")["checker"]["key"]),
            "CHECKPOINTS_KEY",
        ),
        (
            text(&read_json(&dir, "run.json")["key_store_container"]),
            "CONTAINER",
        ),
    ];
    for file in [
        "harness.json",
        "proxy.json",
        "reader-host.json",
        "reader-key-store.json",
        "revoked.json",
        "run.json",
        "settings.json",
    ] {
        let mut written = std::fs::read_to_string(dir.join(file)).expect(file);
        for (value, name) in &replaced {
            written = written.replace(value, name);
        }
        let expected = std::fs::read_to_string(golden.join(file)).expect(file);
        assert_eq!(written, expected, "{file}");
    }

    let mut held: Vec<String> = files(&dir)
        .into_iter()
        .map(|(path, _)| path.strip_prefix(&dir).unwrap().display().to_string())
        .collect();
    held.sort();
    let expected = std::fs::read_to_string(golden.join("files.txt")).expect("files.txt");
    assert_eq!(held, expected.lines().collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(base);
}

/// `--providers FILE` lets the providers it names join a run made without `--sim-guests`: the proxy gives each the
/// providers' role, the run holds that role's token (which `up` makes in the key store with its policy) and the settings
/// name it, the operator holds the permissions a join needs, and the run is under the test profile. Nothing simulated
/// comes with it.
// verifies: REQ-OPS-4
#[test]
fn make_with_providers_lets_the_named_providers_join() {
    use std::os::unix::fs::PermissionsExt as _;
    let (base, dir) = cli_made("providers", Some(r#"["made-up-one","made.up_2"]"#), &[]);
    let proxy = read_json(&dir, "proxy.json");
    assert_eq!(proxy["roles"]["providers"]["keys"], "rutent/providers/keys");
    assert_eq!(
        proxy["providers"],
        serde_json::json!({ "made-up-one": "providers", "made.up_2": "providers" })
    );
    let settings = read_json(&dir, "settings.json");
    let token = dir.join("secrets/providers.token");
    assert_eq!(
        settings["platform"]["tokens"],
        serde_json::json!({ "providers": token })
    );
    assert_eq!(
        std::fs::metadata(&token).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let permissions = settings["registers"]["permissions"].to_string();
    for permission in [
        "change:grant",
        "change:accept_module",
        "change:confirm_releases",
        "change:withdraw_release",
        "change:revoke_release",
        "change:declare_exploited",
        "setting:evidence_floor",
        "setting:cadence",
    ] {
        assert!(permissions.contains(permission), "{permission}");
    }
    assert_eq!(settings["platform"]["profile"], "test");
    assert!(settings["platform"].get("egress_names").is_none());
    assert!(!dir.join("secrets/sim-providers.json").exists());
    assert!(!dir.join("providers").exists());
    assert!(!dir.join("certs/launch-origin.pem").exists());
    assert!(
        read_json(&dir, "harness.json")
            .get("sim_providers")
            .is_none()
    );
    let _ = std::fs::remove_dir_all(base);
}

/// With `--sim-guests` as well, the named providers join beside the simulated ones, in the same role.
// verifies: REQ-OPS-4
#[test]
fn make_with_providers_and_sim_guests_holds_both() {
    let guests = std::env::temp_dir().display().to_string();
    let (base, dir) = cli_made(
        "both",
        Some(r#"["made-up-one"]"#),
        &["--sim-guests", &guests],
    );
    let providers = read_json(&dir, "proxy.json")["providers"].clone();
    for provider in [
        "made-up-one",
        "sim-reserve-settled",
        "sim-join-exchange",
        "launch-stub",
    ] {
        assert_eq!(providers[provider], "providers", "{provider}");
    }
    let settings = read_json(&dir, "settings.json");
    let grants = settings["registers"]["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["permission"] == "change:grant")
        .count();
    assert_eq!(grants, 1);
    assert!(settings["platform"]["egress_names"].is_object());
    let _ = std::fs::remove_dir_all(base);
}

/// A list `--providers` can't take is refused, saying why, before anything of the run is written: an empty one, one
/// naming a provider twice or a simulated provider's id, one naming something that is no provider id (an identifier of
/// the contracts that is also one plain path segment, as the proxy's settings hold a provider), and a file that is no
/// list of ids.
// verifies: REQ-OPS-4, REQ-MDL-9
#[test]
fn make_refuses_a_provider_list_it_cant_take() {
    let long = format!(r#"["{}"]"#, "a".repeat(129));
    let refused: [(&str, &str); 14] = [
        ("[]", "names no provider"),
        (r#"["made-up-one","made-up-one"]"#, "twice"),
        (r#"["sim-reserve-settled"]"#, "simulated provider"),
        (r#"["sim-join-exchange"]"#, "simulated provider"),
        (r#"["launch-stub"]"#, "simulated provider"),
        (r#"[""]"#, "not a provider id"),
        (r#"["-lead"]"#, "not a provider id"),
        (r#"[".."]"#, "not a provider id"),
        (r#"["a/b"]"#, "not a provider id"),
        (r#"["a b"]"#, "not a provider id"),
        (r#"["a:b"]"#, "not a provider id"),
        (&long, "not a provider id"),
        (r#"{"made-up-one":1}"#, "providers.json"),
        ("[1]", "providers.json"),
    ];
    for (case, (list, reason)) in refused.into_iter().enumerate() {
        let (base, dir, output) = cli(&format!("refused-{case}"), Some(list), &[]);
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{list} was taken");
        assert!(said.contains(reason), "{list}: {said}");
        assert!(!dir.exists(), "{list}: something was written");
        let _ = std::fs::remove_dir_all(base);
    }
    // The longest id there may be is taken.
    let longest = format!(r#"["{}"]"#, "a".repeat(128));
    let (base, _) = cli_made("longest", Some(&longest), &[]);
    let _ = std::fs::remove_dir_all(base);
}

/// `--deadline-ms` and `--max-admission-bytes` set the platform's deadline and the largest admission's body, up to
/// 120000 ms and 64 MiB; more, or zero, is refused before anything is written.
// verifies: REQ-OPS-4
#[test]
fn make_takes_the_deadline_and_the_admission_bound_up_to_their_limits() {
    for (name, deadline, bytes) in [("low", "1", "1"), ("high", "120000", "67108864")] {
        let (base, dir) = cli_made(
            name,
            None,
            &["--deadline-ms", deadline, "--max-admission-bytes", bytes],
        );
        let settings = read_json(&dir, "settings.json");
        assert_eq!(settings["platform"]["deadline_ms"].to_string(), deadline);
        assert_eq!(
            settings["releases"]["max_admission_bytes"].to_string(),
            bytes
        );
        let _ = std::fs::remove_dir_all(base);
    }
    for (case, (flag, value)) in [
        ("--deadline-ms", "120001"),
        ("--deadline-ms", "0"),
        ("--deadline-ms", "soon"),
        ("--max-admission-bytes", "67108865"),
        ("--max-admission-bytes", "0"),
        ("--max-admission-bytes", "-1"),
    ]
    .into_iter()
    .enumerate()
    {
        let (base, dir, output) = cli(&format!("bound-{case}"), None, &[flag, value]);
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{flag} {value} was taken");
        assert!(
            said.contains(flag) && said.contains("from 1 to"),
            "{flag} {value}: {said}"
        );
        assert!(!dir.exists(), "{flag} {value}: something was written");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// `--providers` is a test run's: with a production network list it is refused before anything is written. The same list
/// alone still makes.
// verifies: REQ-OPS-4
#[test]
fn make_refuses_providers_with_a_production_network_list() {
    let list = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../networks/production.json")
        .display()
        .to_string();
    let (base, dir, output) = cli(
        "providers-production",
        Some(r#"["made-up-one"]"#),
        &["--networks", &list],
    );
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "it was taken");
    assert!(
        said.contains("--providers") && said.contains("production list"),
        "{said}"
    );
    assert!(!dir.exists(), "something was written");
    let _ = std::fs::remove_dir_all(base);

    let (base, _) = cli_made("production-alone", None, &["--networks", &list]);
    let _ = std::fs::remove_dir_all(base);
}

/// Providers and the simulated reader of Kreivo go in one run: Core runs under the test profile, the providers get their
/// role, and the reader host maps the reader's one address to the local fork.
// verifies: REQ-OPS-4, DEC-28
#[test]
fn make_with_providers_and_the_simulated_reader_of_kreivo_is_one_test_run() {
    let programs = std::env::temp_dir().join(format!(
        "rutent-standalone-providers-kreivo-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&programs);
    std::fs::create_dir_all(&programs).expect("the directory");
    let program = programs.join("sim-kreivo-reader");
    std::fs::write(&program, b"the simulated reader").expect("the program");
    let program = program.display().to_string();
    let (base, dir) = cli_made(
        "providers-kreivo",
        Some(r#"["made-up-one"]"#),
        &[
            "--sim-kreivo-reader",
            &program,
            "--sim-kreivo-node",
            "127.0.0.1:41002",
        ],
    );
    assert_eq!(
        read_json(&dir, "settings.json")["platform"]["profile"],
        "test"
    );
    assert_eq!(
        read_json(&dir, "proxy.json")["providers"],
        serde_json::json!({ "made-up-one": "providers" })
    );
    let host = read_json(&dir, "reader-host.json");
    assert_eq!(host["profile"], "test");
    assert_eq!(host["sim_dial"][0]["to"], "127.0.0.1:41002");
    assert!(dir.join("sim-kreivo-reader.json").exists());
    let _ = std::fs::remove_dir_all(base);
    let _ = std::fs::remove_dir_all(programs);
}
