//! A launch provider's stub joins the deployment over its transport and runs through the outside-part runner (`D-M1`'s
//! checkpoint): the operator grants it, takes its advertisement, admits its release (declared at module-interface
//! 7.0.0) through the catalogue and accepts it, through `rutent-standalone join-provider` as any provider joins
//! (`PROV-ADMIT` (3)). Then Core's check of its
//! holding account asks its module for the balance; its sandboxed part asks its outside part, built on `rutent-outside`,
//! and the outside part makes its one outbound call through the core host's egress to the destination its declaration
//! names. Under the run's test profile that name reaches the server this test holds on loopback, with a leaf the run's
//! intermediate issued for it, so the call is verified over TLS as any destination's is.
//!
//! It runs after `stores_scan` (`stub_launch_provider` sorts after it), as it leaves the stub joined. Fails without a run made
//! with `--sim-guests`.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rutent_deployment_bdd::Deployment;
use rutent_deployment_bdd::sim::LAUNCH_STUB;
use serde_json::json;

/// What the destination answers every balance question with: the stub's account holds nothing, as Core's own segments
/// rest nothing at its node, so the check finds no difference.
const BALANCE: &str = r#"{"balance":"0"}"#;

/// The destination the stub's outside part calls, served on loopback where the run maps its name: each request line it
/// received, in order.
fn serve_origin(deployment: &Deployment) -> Arc<Mutex<Vec<String>>> {
    let origin = &deployment.file["sim_providers"]["launch_origin"];
    let text = |key: &str| {
        origin[key]
            .as_str()
            .unwrap_or_else(|| panic!("harness.json: launch_origin.{key}"))
    };
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(text("chain"))
        .expect("the origin's chain")
        .collect::<Result<_, _>>()
        .expect("the origin's chain");
    let key = PrivateKeyDer::from_pem_file(text("key")).expect("the origin's key");
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("the protocol versions")
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .expect("the origin's certificate"),
    );
    let listener = TcpListener::bind(text("address")).expect("the origin's address");
    let received = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&received);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut tcp) = stream else { continue };
            let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
            let Ok(mut server) = rustls::ServerConnection::new(Arc::clone(&config)) else {
                continue;
            };
            let mut tls = rustls::Stream::new(&mut server, &mut tcp);
            let mut reader = BufReader::new(&mut tls);
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            // The headers, up to the blank line: a GET carries no body.
            loop {
                let mut header = String::new();
                match reader.read_line(&mut header) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if header == "\r\n" || header == "\n" => break,
                    Ok(_) => {}
                }
            }
            kept.lock()
                .expect("the requests")
                .push(line.trim_end().to_owned());
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{BALANCE}",
                BALANCE.len()
            );
            let _ = tls.write_all(answer.as_bytes());
            let _ = tls.flush();
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    received
}

/// Whether the trail holds a check of the stub's holding account answered by its module: a `holding_check` entry
/// naming the stub, which Core writes only for a balance its module gave (a read with no answer is a raise instead).
fn checked(deployment: &Deployment, permission: &str) -> bool {
    deployment.read_the_trail(permission).iter().any(|entry| {
        let what = &entry["entry"];
        let text = what.to_string();
        text.contains("\"holding_check\"") && text.contains(&format!("\"{LAUNCH_STUB}\""))
    })
}

/// The operator sets how often Core checks the holding accounts, in seconds: the status and the answer, if the transport
/// answered.
fn set_holding_check(deployment: &Deployment, seconds: u64) -> Option<(u16, serde_json::Value)> {
    deployment.https(
        Some("operator"),
        "set_setting",
        &json!({ "role": "operator", "setting": {
            "setting": "cadence", "job": "holding_check", "seconds": seconds,
        } }),
    )
}

/// [`set_holding_check`], which must be done.
fn holding_check_every(deployment: &Deployment, seconds: u64) {
    let (status, answer) = set_holding_check(deployment, seconds).expect("the transport answered");
    assert!(
        status == 200 && answer["done"].is_object(),
        "the cadence: {status} {answer}"
    );
}

/// Sets the holding check back to hourly when dropped, so a test that fails while it waits leaves the run as the next
/// test expects it. Best effort: a drop during a failure never fails again.
struct HourlyAgain<'a>(&'a Deployment);

impl Drop for HourlyAgain<'_> {
    fn drop(&mut self) {
        let _ = set_holding_check(self.0, 3600);
    }
}

// verifies: REQ-MDL-8, REQ-AUD-15
#[test]
fn launch_stub_joins_over_the_transport_and_its_balance_comes_through_the_runner() {
    let deployment = Deployment::from_env();
    deployment.up();
    let received = serve_origin(&deployment);
    let stub = deployment.sim(LAUNCH_STUB);

    // The publishers' accounts in the register, which the core host reads at its start, as `sim_join` puts them there.
    deployment.controlled("register-sim-providers", &[]);
    deployment.controlled("kill", &["core-host", "--signal", "KILL"]);
    deployment.controlled("restart", &["core-host"]);
    assert!(
        deployment.transport_listens(),
        "the core host didn't start with the accounts"
    );

    // A join that stops part-way says what is in force, and is finished from where it stopped (`--from`): here its
    // outside part can't be read, so it stops at the admission, after the grant, the advertisement and the floors.
    let broken =
        std::env::temp_dir().join(format!("launch-stub-broken-{}.json", std::process::id()));
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(stub.manifest()).expect("the manifest"))
            .expect("JSON");
    manifest["parts"]["outside"] = json!("/nonexistent/launch-stub-outside.wasm");
    std::fs::write(&broken, manifest.to_string()).expect("the broken manifest");
    let out = deployment.control("join-provider", &[broken.to_str().expect("a path")]);
    let _ = std::fs::remove_file(&broken);
    assert!(
        !out.status.success(),
        "a join with no outside part went through"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("stopped at admit"),
        "the failed step isn't named: {stderr}"
    );
    let told = rutent_deployment_bdd::sim::steps(&String::from_utf8_lossy(&out.stdout));
    assert!(told["grant"]["done"].is_object(), "the grant: {told}");
    assert!(
        told["advertise"]["done"]["listed"].is_object(),
        "the advertisement: {told}"
    );
    assert_eq!(told["floors"].as_array().map(Vec::len), Some(2), "{told}");
    assert!(told.get("admit").is_none(), "{told}");

    let finished = stub.join_from("admit");
    assert!(
        finished.get("grant").is_none() && finished.get("floors").is_none(),
        "--from admit sent earlier steps: {finished}"
    );
    assert!(
        finished["admit"]["done"].is_object(),
        "the admission: {finished}"
    );
    assert!(
        finished["accept"]["done"].is_string(),
        "the acceptance: {finished}"
    );

    // Core checks the holding accounts every five seconds while this test waits, and hourly again after.
    let permission = deployment.grant_the_trail();
    holding_check_every(&deployment, 5);
    let hourly_again = HourlyAgain(&deployment);
    let until = Instant::now() + Duration::from_secs(90);
    let mut seen = false;
    while Instant::now() < until {
        if checked(&deployment, &permission) {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    drop(hourly_again);
    let requests = received.lock().expect("the requests").clone();
    assert!(
        seen,
        "no answered check of the stub's account within 90 s; the origin received {requests:?}"
    );
    // The answer came from the destination, through the runner: one GET for the stub's node and asset each time.
    assert!(!requests.is_empty(), "the origin received nothing");
    // Exactly: the egress layer sends one HTTP/1.1 request per connection, with `Connection: close`, and takes an answer
    // only when its frame says it is whole (rutent#629, `components/prov/src/proxy/https.rs`); a change to its framing
    // fails here.
    for request in &requests {
        assert_eq!(
            request, "GET /balance?node=launch-stub-ledger&asset=COP HTTP/1.1",
            "{requests:?}"
        );
    }
}
