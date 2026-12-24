//! A run made with `--providers` is brought up (`T-030-02`). The test makes its own run, from the binaries and the
//! key store image of the run `RUTENT_STANDALONE` names, on ports of its own, with stand-in provider ids and a
//! stand-in file as the simulated reader of Kreivo, which is hashed into the run and never started.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;
use serde_json::{Value, json};

const IDS: [&str; 2] = ["stand-in-one", "stand-in-two"];

/// Takes the run down however the test ends, and says its logs where it failed.
struct Down(Deployment);

impl Drop for Down {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for process in ["core-host", "reader-host"] {
                let out = self.0.control("log", &[process]);
                eprintln!("{process}: {}", String::from_utf8_lossy(&out.stdout));
            }
        }
        let _ = self.0.control("down", &[]);
    }
}

fn read(path: &Path) -> Value {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The status the key store answers a read of `target` with under `token`.
fn key_store_status(port: u16, token: &str, target: &str) -> u16 {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("the key store");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("a timeout");
    write!(
        stream,
        "GET {target} HTTP/1.0\r\nHost: 127.0.0.1\r\nX-Vault-Token: {token}\r\n\r\n"
    )
    .expect("the request");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("the answer");
    answer
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("a status")
}

// verifies: REQ-OPS-4
#[test]
fn a_providers_run_is_made_and_up_under_the_test_profile() {
    let first = Deployment::from_env();
    let plan = read(&first.run().join("run.json"));
    let program = first.file["control"]["program"]
        .as_str()
        .expect("the supervisor");
    let beside = |suffix: &str| {
        let mut path = first.run().as_os_str().to_owned();
        path.push(suffix);
        PathBuf::from(path)
    };
    let (run, inputs) = (beside("-providers"), beside("-providers-in"));
    std::fs::create_dir_all(&inputs).expect("a directory");
    let providers = inputs.join("providers.json");
    std::fs::write(&providers, json!(IDS).to_string()).expect("the providers file");
    let reader = inputs.join("sim-kreivo-reader");
    std::fs::write(&reader, "stands in for the simulated reader; never run\n").expect("a file");

    let made = Command::new(program)
        .arg("make")
        .arg(&run)
        .arg("--bin")
        .arg(plan["bin"].as_str().expect("the release directory"))
        .arg("--key-store-image")
        .arg(plan["key_store_image"].as_str().expect("the image"))
        .args(["--name", "rutent-providers", "--ports", "18560"])
        .args(["--state-machine", "purpose-built"])
        .arg("--providers")
        .arg(&providers)
        .arg("--sim-kreivo-reader")
        .arg(&reader)
        .args(["--sim-kreivo-node", "127.0.0.1:18569"])
        .output()
        .expect("make");
    assert!(
        made.status.success(),
        "make: {}",
        String::from_utf8_lossy(&made.stderr)
    );

    let deployment = Down(Deployment::at(&run));
    deployment.0.up();
    let status: Value =
        serde_json::from_str(&deployment.0.controlled("status", &[])).expect("JSON");
    for process in ["core-host", "reader-host"] {
        assert!(
            status[process].is_u64(),
            "{process} isn't running: {status}"
        );
    }

    // Core says, itself, that it runs under the test profile. It writes its metrics once a tick.
    let metrics = run.join("metrics/rutent-core-host.prom");
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let text = std::fs::read_to_string(&metrics).unwrap_or_default();
        if text.lines().any(|line| line == "rutent_test_profile 1") {
            break;
        }
        assert!(
            Instant::now() < until,
            "Core doesn't say it runs under the test profile: {text}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(read(&run.join("reader-host.json"))["profile"], "test");

    // Each provider has the providers' role, and the role's token is in the key store: it may read under the
    // providers' path (nothing is written there yet) and nowhere else.
    let proxy = read(&run.join("proxy.json"));
    for id in IDS {
        assert_eq!(proxy["providers"][id], "providers", "{proxy}");
    }
    let token = std::fs::read_to_string(run.join("secrets/providers.token")).expect("the token");
    let port = read(&run.join("run.json"))["ports"]["key_store"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .expect("the key store's port");
    let mount = proxy["roles"]["providers"]["mount"]
        .as_str()
        .expect("the mount");
    let under = format!("/v1/{mount}/data/rutent/providers/keys/{}/none", IDS[0]);
    assert_eq!(key_store_status(port, token.trim(), &under), 404);
    let outside = format!("/v1/{mount}/data/rutent/other");
    assert_eq!(key_store_status(port, token.trim(), &outside), 403);
}
