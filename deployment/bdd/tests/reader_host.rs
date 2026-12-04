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

/// What a TLS handshake to the reader host's port by `who` came to: `accepted` or `refused`.
fn handshake(deployment: &Deployment, who: &str) -> String {
    deployment
        .controlled("reader-link-handshake", &[who])
        .trim()
        .to_owned()
}

/// The reader host's port answers Core's network and refuses any other (`T-030-07` (2), R-SLOT): Core's link, opened
/// when the operator lists the run's EVM reader, reaches it, and so does a handshake with Core's own link certificate,
/// the probe's control. A handshake with no certificate, with a caller's under another root, or with the operator's
/// own caller certificate under the run's CA is refused: the host answers Core's link alone. The network rule in front
/// of the port is the infrastructure's (`T-030-12`).
// verifies: DEC-28
#[test]
fn reader_hosts_port_answers_cores_network_and_refuses_any_other() {
    let deployment = Deployment::from_env();
    deployment.up();
    let before = deployment.links_from_core().len();
    let listed = deployment.list_the_reader();
    assert_eq!(
        listed["standing"], "not_started",
        "its pool never resolves: {listed}"
    );
    assert!(
        deployment.links_from_core().len() > before,
        "Core's link reached the reader host"
    );
    assert_eq!(
        handshake(&deployment, "core"),
        "accepted",
        "the probe's control"
    );
    let links = deployment.links_from_core().len();
    for who in ["none", "stranger", "operator"] {
        assert_eq!(handshake(&deployment, who), "refused", "{who}");
    }
    assert_eq!(
        deployment.links_from_core().len(),
        links,
        "no refused handshake counts as Core's link"
    );
}

/// The reader host sees Core's own address through the deployment's path (`T-030-07` (2), L8; the row review of #426,
/// L1): each link from Core it accepted names the address and port it came from, and each is the very socket Core's
/// core host recorded opening, address and port both. Every process of the standalone deployment is on one host, so
/// the address alone would prove nothing; the port names Core's own socket, which nothing in between rewrote.
// verifies: DEC-28
#[test]
fn reader_host_sees_cores_own_address_through_the_deployments_path() {
    let deployment = Deployment::from_env();
    deployment.up();
    // Only the links this test's listing made: another test's probe with Core's own certificate is logged as a link
    // from Core that Core never opened (the row review of #426's remark).
    let before = deployment.links_from_core().len();
    deployment.list_the_reader();
    let links = deployment.links_from_core().split_off(before);
    assert!(!links.is_empty(), "Core's link reached the reader host");
    let opened: Vec<String> = deployment
        .core_host_log()
        .lines()
        .filter_map(|line| line.split_once("rutent-core-host: reader link from "))
        .map(|(_, at)| at.trim().to_owned())
        .collect();
    for link in &links {
        assert!(
            link.rsplit_once(':')
                .is_some_and(|(_, port)| port.parse::<u16>().is_ok()),
            "an address and its port: {link}"
        );
        assert!(
            opened.contains(link),
            "{link} is a socket Core opened: {opened:?}"
        );
    }
}

/// The reader host's certificate rotates with no listing change (`T-030-07` (4)): with another leaf for the same names
/// under the operator's CA, the reader host started again and Core started again, Core's start-up check links to it,
/// the listing as it was. A leaf under another root is refused by Core: no link is accepted. The first leaf is put
/// back.
// verifies: DEC-28
#[test]
fn reader_hosts_certificate_rotates_with_no_listing_change() {
    let deployment = Deployment::from_env();
    deployment.up();
    deployment.list_the_reader();
    let restart = |leaf: &str| {
        deployment.controlled("reader-host-cert", &[leaf]);
        deployment.controlled("restart", &["reader-host"]);
        let before = deployment.links_from_core().len();
        deployment.controlled("restart", &["core-host"]);
        deployment.links_from_core().len() - before
    };
    assert!(restart("next") > 0, "Core links to the rotated leaf");
    assert_eq!(handshake(&deployment, "core"), "accepted");
    assert_eq!(
        restart("other-ca"),
        0,
        "Core refuses a leaf under another root"
    );
    assert_eq!(handshake(&deployment, "core"), "refused");
    assert!(restart("first") > 0, "the first leaf put back");
}

/// Every listed reader at its memory bound fits the task, and the kernel stops a reader before the host (`T-030-07`
/// (3), `NFR-3`): the reader host refused no reader at start-up for its memory, and on Linux the run's EVM reader is
/// bounded at its address space and set to be killed first (`oom_score_adj` 1000), while the reader host is not. The
/// task's own memory limit is the infrastructure's (`T-030-12`).
// verifies: DEC-28, NFR-3
#[test]
fn every_listed_reader_at_its_memory_bound_fits_the_task_and_the_kernel_stops_a_reader_before_the_host()
 {
    let deployment = Deployment::from_env();
    deployment.up();
    let log = deployment.controlled("log", &["reader-host"]);
    assert!(!log.contains("refused at start-up"), "{log}");
    if !cfg!(target_os = "linux") {
        return;
    }
    let listed: serde_json::Value =
        serde_json::from_str(&deployment.controlled("processes", &[])).expect("JSON");
    let members: Vec<&serde_json::Value> = listed
        .as_array()
        .expect("a list")
        .iter()
        .filter(|p| p["name"] == "reader-host")
        .collect();
    let read = |pid: &serde_json::Value, file: &str| {
        std::fs::read_to_string(format!("/proc/{}/{file}", pid.as_u64().expect("a pid")))
            .unwrap_or_default()
    };
    let host = members
        .iter()
        .find(|p| p["leads"] == true)
        .expect("the reader host");
    assert_ne!(
        read(&host["pid"], "oom_score_adj").trim(),
        "1000",
        "the host is not killed first"
    );
    // The reader runs under `unshare`, in a process group of its own, so it is found by its ancestry: each process
    // whose command line runs the EVM reader and whose parents lead to the reader host.
    let parent_of = |pid: u64| -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    let host_pid = host["pid"].as_u64().expect("a pid");
    let readers = || -> Vec<u64> {
        std::fs::read_dir("/proc")
            .map(|dir| {
                dir.flatten()
                    .filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok())
                    .filter(|pid| {
                        std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| {
                            String::from_utf8_lossy(&c).contains("rutent-evm-reader")
                        })
                    })
                    .filter(|pid| {
                        let mut at = *pid;
                        while let Some(parent) = parent_of(at) {
                            if parent == host_pid {
                                return true;
                            }
                            if parent <= 1 {
                                break;
                            }
                            at = parent;
                        }
                        false
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // Its pool never resolves, so the reader fails its checks and the host starts it again after a pause: it is
    // looked for until one is caught running, and read while it runs.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        for pid in readers() {
            let pid = serde_json::json!(pid);
            let (oom, limits) = (read(&pid, "oom_score_adj"), read(&pid, "limits"));
            if oom.is_empty() || limits.is_empty() {
                continue;
            }
            assert_eq!(oom.trim(), "1000", "reader {pid} is killed first");
            let address_space = limits
                .lines()
                .find(|l| l.starts_with("Max address space"))
                .unwrap_or_default();
            assert!(
                address_space.contains(&(4u64 << 30).to_string()),
                "{address_space}"
            );
            return;
        }
        assert!(
            std::time::Instant::now() < until,
            "the EVM reader was never caught running under the reader host"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
