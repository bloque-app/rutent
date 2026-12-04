//! The reader host's deployment shape (`T-030-07`, `DEC-28`): its isolation from the core host and its key store
//! token's reach. Runs against a deployment that is up (`RUTENT_STANDALONE`), and fails without one.

use rutent_deployment_bdd::Deployment;

/// What the key store answers `method` on `path` with the reader host's token: its status.
fn as_reader_host(deployment: &Deployment, method: &str, path: &str) -> u16 {
    deployment
        .controlled("key-store-as-reader-host", &[method, path])
        .trim()
        .parse()
        .expect("a status")
}

/// The reader host's key store token reads the readers' keys and nothing else (`T-030-07` (1), R-READER-HOST): under
/// the readers' path the key store answers it as one allowed to read (404 for a key no reader holds yet, never 403),
/// and everywhere else it is refused (403): the core host's keys, the log's among them, a provider's bucket, the key
/// store's policies and its tokens. It writes nothing, not even under the readers' path.
// verifies: DEC-28, REQ-MDL-9
#[test]
fn reader_hosts_key_store_token_reads_the_readers_keys_and_nothing_else() {
    let deployment = Deployment::from_env();
    deployment.up();
    assert_eq!(
        as_reader_host(
            &deployment,
            "GET",
            "/v1/secret/data/rutent/readers/keys/no-reader-yet"
        ),
        404,
        "the readers' keys are the token's to read"
    );
    for refused in [
        "/v1/secret/data/rutent/core/keys/rutent-standalone/operator",
        "/v1/secret/data/rutent/core/keys/rutent-standalone/receipts",
        "/v1/secret/data/rutent/core/keys/rutent-standalone/checkpoints",
        "/v1/secret/metadata/rutent/core/keys?list=true",
        "/v1/secret/data/rutent/providers/acme-co/credentials",
        "/v1/sys/policies/acl",
    ] {
        assert_eq!(
            as_reader_host(&deployment, "GET", refused),
            403,
            "{refused} is out of the token's reach"
        );
    }
    for (method, refused) in [
        ("POST", "/v1/secret/data/rutent/readers/keys/no-reader-yet"),
        ("POST", "/v1/auth/token/create"),
        ("PUT", "/v1/sys/policies/acl/rutent-reader-host"),
    ] {
        assert_eq!(
            as_reader_host(&deployment, method, refused),
            403,
            "{method} {refused}: the token writes nothing"
        );
    }
}

/// The reader host runs as a process of its own, apart from the core host, and reaches none of Core's stores
/// (`T-030-07` (1), R-READER-HOST): its command line names its own configuration, its link and its own key store's
/// settings, and none of the core host's volume, the stores' copies, the state machine, the core host's settings, or
/// the key store's root token.
// verifies: DEC-28
#[test]
fn reader_host_runs_apart_from_the_core_host_and_names_none_of_its_stores() {
    let deployment = Deployment::from_env();
    deployment.up();
    let live = deployment.live_commands();
    let reader: Vec<&String> = live
        .iter()
        .filter(|(name, _)| name == "reader-host")
        .map(|(_, command)| command)
        .collect();
    assert_eq!(reader.len(), 1, "one reader host process: {live:?}");
    let command = reader[0];
    assert!(
        command.contains("rutent-reader-host") && command.contains("reader-key-store.json"),
        "{command}"
    );
    assert!(
        !live
            .iter()
            .any(|(name, c)| name == "core-host" && c == command),
        "a process apart from the core host's"
    );
    for store in [
        "/host/",
        "/copies/",
        "/stm",
        "settings.json",
        "key-store.token",
        "seeds.json",
    ] {
        assert!(!command.contains(store), "{store} in {command}");
    }
}
