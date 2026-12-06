//! Kreivo's reader confines itself as a light client (`T-031-02` part 5, `REQ-MDL-7`): started by the reader host's
//! launcher in a light client's jail, the host's check of its process holds, and it stays up, waiting for the host's
//! first frame, instead of being killed by its own `seccomp` filter on the way. The jail is Linux's: off Linux the test
//! is ignored with its reason, and the `kreivo` job in `ci.yml` runs it on Linux, where user namespaces are allowed.

// verifies: REQ-MDL-7
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the reader's jail is Linux's: the kreivo CI job runs this"
)]
fn kreivo_reader_confines_itself_as_a_light_client_and_the_host_accepts_it() {
    #[cfg(target_os = "linux")]
    linux::confines_itself();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux only: an ignored test run by hand off Linux must not pass");
}

use rutent_reader_host::config::{LightClientRule, PortRule, Protocol, ReaderConfig};

/// The reader as the host would list it: a light client, its program this binary. The jail reads its program, its
/// arguments and its light-client rule; the rest is shaped to be accepted.
fn light_client(program: std::path::PathBuf) -> ReaderConfig {
    let genesis = format!("0x{}", "9f".repeat(32));
    // The base point's encoding: a canonical key, which nothing here signs with.
    let key = "WGZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    let mut config = serde_json::from_value::<ReaderConfig>(serde_json::json!({
        "name": "kreivo-reader",
        "network": "kreivo",
        "version": "0.1.0",
        "identity": { "kind": "genesis_hash", "hash": genesis },
        "trust": { "rule": "light_client" },
        "program": program,
        "statement_key": key,
        "light_client": { "ports": [{ "protocol": "p2p", "port": 30333 }], "max_connections": 8 }
    }))
    .expect("a light client's configuration");
    config.light_client = Some(LightClientRule {
        ports: vec![PortRule {
            protocol: Protocol::P2p,
            port: 30333,
        }],
        max_connections: 8,
    });
    config
}

// The configuration the probe lists the reader with is one the host's own parser takes, on every platform, so a probe
// that only runs on Linux can't fail on its set-up alone.
// verifies: REQ-MDL-7
#[test]
fn the_probes_configuration_is_one_the_host_takes() {
    let config = light_client(env!("CARGO_BIN_EXE_rutent-reader-kreivo").into());
    assert!(config.light_client.is_some());
}

#[cfg(target_os = "linux")]
mod linux {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use super::light_client;
    use rutent_reader_host::jail::{check_confined_as, command, harden_host, state_dir, workdir};

    pub fn confines_itself() {
        let run = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned());
        // As the release binary makes itself at start: the launcher's child inherits it until `exec`.
        harden_host().expect("the host made undumpable");
        let program = std::path::PathBuf::from(env!("CARGO_BIN_EXE_rutent-reader-kreivo"));
        let config = light_client(program);
        // A light client's working directory is its state directory, which the host takes as it takes the operator's.
        let state = state_directory();
        let mut child = command(&config, &state)
            .expect("the host's launcher")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("started");

        // The host's check, as a light client's, until it holds or the time is out: the reader confines itself first
        // thing, so the check may see it a moment before it has.
        let until = Instant::now() + Duration::from_secs(20);
        let verdict = loop {
            let verdict = check_confined_as(child.id(), true);
            let settling = matches!(
                verdict,
                Some("reader_process_not_found" | "reader_not_confined")
            );
            if !settling || Instant::now() >= until {
                break verdict;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        eprintln!("jail-probe run {run}: kreivo reader: the host's check: {verdict:?}");
        // And it is still there a moment later: confined, not killed by its own filter.
        std::thread::sleep(Duration::from_secs(1));
        let alive = child.try_wait().expect("waited").is_none();
        eprintln!("jail-probe run {run}: kreivo reader: still running: {alive}");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&state);

        assert_eq!(verdict, None, "the host accepts the reader's jail");
        assert!(alive, "the reader runs on in its jail");
        eprintln!("jail-probe run {run}: kreivo reader: confines_itself_as_a_light_client: held");
    }

    fn state_directory() -> std::path::PathBuf {
        let dir = workdir(&std::env::temp_dir(), "kreivo-state", 1).expect("a state directory");
        state_dir(&dir).expect("one the host takes")
    }
}
