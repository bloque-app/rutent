//! The simulated network's reader, added to the running test deployment after its first start (`PROV-ADMIT` (3)): the
//! run made with `--sim-reader` writes only its entry, `RUN/sim-reader.json`, and the deployment job adds it with
//! `rutent-standalone add-network` once the run is up, as any network added later is. Core lists the network, the reader
//! host runs the simulated reader beside its other readers, and the sim chain it reads is a process of the run.

use rutent_deployment_bdd::Deployment;
use serde_json::Value;

/// The simulated network, as `make` names it.
const SIM_NETWORK: &str = "sim-reserve-settled-ledger";

// verifies: REQ-CAT-22, DEC-28
#[test]
fn the_simulated_reader_is_added_after_up_through_add_network() {
    let deployment = Deployment::from_env();
    deployment.up();
    let read = |file: &str| -> Value {
        serde_json::from_slice(
            &std::fs::read(deployment.run().join(file)).unwrap_or_else(|e| panic!("{file}: {e}")),
        )
        .unwrap_or_else(|e| panic!("{file}: {e}"))
    };
    // What Core told add-network, kept by the run: the simulated network, listed.
    let added = read("networks.added");
    let told = added
        .as_array()
        .expect("a list")
        .iter()
        .find(|t| t["network"] == SIM_NETWORK)
        .unwrap_or_else(|| panic!("networks.added doesn't hold {SIM_NETWORK}: {added}"));
    assert!(told["done"].is_object(), "{told}");
    // The reader host's configuration holds the reader with the statement key add-network made, read by a light client.
    let config = read("reader-host.json");
    let reader = config["readers"]
        .as_array()
        .and_then(|r| r.iter().find(|r| r["name"] == "sim-reader"))
        .unwrap_or_else(|| panic!("reader-host.json doesn't hold sim-reader: {config}"));
    assert_eq!(reader["network"], SIM_NETWORK);
    assert!(reader["statement_key"].is_string(), "{reader}");
    assert_eq!(config["profile"], "test");
    // The sim chain runs as a process of the run, its ingest on TLS with the run's leaf.
    let commands = deployment.live_commands();
    let chain = commands
        .iter()
        .find(|(name, _)| name == "sim-chain")
        .unwrap_or_else(|| panic!("the sim chain isn't running: {commands:?}"));
    assert!(
        chain.1.contains("--tls-cert") && chain.1.contains("certs/sim-chain.pem"),
        "{chain:?}"
    );
}
