//! The harness that runs tests against the standalone deployment (`T-030-02`, `REQ-OPS-5`, `DEC-18`).
//!
//! It reaches the deployment from outside, and only so:
//!
//! - **Calls** go to Core's transport, through the release command line `rutent-core-call`, or as an agent's plain
//!   HTTPS ([`Deployment::https`]). Each address the harness connects to is kept ([`Deployment::peers`]).
//! - **Process control** goes through `rutent-standalone`'s command line ([`Deployment::control`]): kill, restart, the
//!   host actions on the core host's volume, and what processes run.
//! - **The publication point** is read as the public artefact it is ([`Deployment::publication`]).
//!
//! It is handed a run's `harness.json` and nothing else of it: the run's directory is named by `RUTENT_STANDALONE`.
//! A test run without it fails: there is no deployment to pass against.

pub mod sim;

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use serde_json::{Value, json};

/// A caller the run issued a certificate for.
#[derive(Debug, Clone)]
pub struct Caller {
    /// The login its certificate names.
    pub login: String,
    /// Its certificate chain, PEM.
    pub chain: PathBuf,
    /// Its key, PEM.
    pub key: PathBuf,
}

/// The deployment, as the harness reaches it.
#[derive(Debug)]
pub struct Deployment {
    /// `harness.json`, whole.
    pub file: Value,
    /// Where Core's transport listens.
    pub transport: SocketAddr,
    /// The core host's name on its certificate.
    pub host_name: String,
    /// The run's root, PEM: the transport's one anchor.
    pub root: PathBuf,
    /// The release `rutent-core-call`.
    call: PathBuf,
    /// `rutent-standalone`, and the run it controls.
    control: (PathBuf, PathBuf),
    /// The processes it controls, by name.
    pub processes: Vec<String>,
    /// The publication point.
    pub publication: PathBuf,
    /// The callers, by the name the run gave each.
    callers: BTreeMap<String, Caller>,
    /// Each address the harness connected to.
    peers: Mutex<Vec<SocketAddr>>,
}

/// What a call through the command line came to: whether Core answered (status 200), and the answer's body.
#[derive(Debug, Clone)]
pub struct Answer {
    /// Core answered.
    pub answered: bool,
    /// The body, JSON, or null where there was none.
    pub body: Value,
    /// What the command line said on its standard error.
    pub said: String,
}

fn text(value: &Value, at: &str) -> String {
    value
        .pointer(at)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("harness.json has no {at}"))
        .to_owned()
}

impl Deployment {
    /// The deployment whose run `RUTENT_STANDALONE` names. Panics where it names none, or no run made by
    /// `rutent-standalone make`: a test run without a deployment fails, never passes.
    pub fn from_env() -> Deployment {
        let run = std::env::var_os("RUTENT_STANDALONE").expect(
            "RUTENT_STANDALONE names no run: these tests run against a standalone deployment that is up \
             (deployment/standalone/README.md)",
        );
        Deployment::at(Path::new(&run))
    }

    /// The second deployment, side by side with the first (`T-030-09`): the run `RUTENT_STANDALONE_OTHER` names. The
    /// first is the test deployment's identity, this one production's.
    pub fn other_from_env() -> Deployment {
        let run = std::env::var_os("RUTENT_STANDALONE_OTHER").expect(
            "RUTENT_STANDALONE_OTHER names no run: these tests run against two standalone deployments side by side \
             (deployment/standalone/README.md)",
        );
        Deployment::at(Path::new(&run))
    }

    /// The deployment whose run is at `run`, from its `harness.json`.
    pub fn at(run: &Path) -> Deployment {
        let path = run.join("harness.json");
        let file: Value = serde_json::from_slice(
            &std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
        )
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let callers = file["callers"]
            .as_object()
            .expect("harness.json names its callers")
            .iter()
            .map(|(name, c)| {
                (
                    name.clone(),
                    Caller {
                        login: text(c, "/login"),
                        chain: text(c, "/chain").into(),
                        key: text(c, "/key").into(),
                    },
                )
            })
            .collect();
        Deployment {
            transport: text(&file, "/transport/address")
                .parse()
                .expect("the transport's address"),
            host_name: text(&file, "/transport/host_name"),
            root: text(&file, "/transport/root").into(),
            call: text(&file, "/transport/call").into(),
            control: (
                text(&file, "/control/program").into(),
                text(&file, "/control/run").into(),
            ),
            processes: file["control"]["processes"]
                .as_array()
                .expect("harness.json names the processes")
                .iter()
                .map(|p| p.as_str().expect("a process's name").to_owned())
                .collect(),
            publication: text(&file, "/publication").into(),
            callers,
            peers: Mutex::default(),
            file,
        }
    }

    /// The caller the run named `name`.
    pub fn caller(&self, name: &str) -> &Caller {
        self.callers
            .get(name)
            .unwrap_or_else(|| panic!("the run has no caller {name}"))
    }

    /// Each address the harness connected to, in order.
    pub fn peers(&self) -> Vec<SocketAddr> {
        self.peers.lock().expect("the peers").clone()
    }

    fn connected(&self, to: SocketAddr) {
        self.peers.lock().expect("the peers").push(to);
    }

    /// `rutent-cutover ARGS...`, the protocol cutover runner (`T-030-08`), run as the deployment's scheduler runs it:
    /// with the operator's credentials and the release command line, where `calls` says it calls Core.
    pub fn cutover(&self, args: &[&str], calls: bool) -> Output {
        let program = text(&self.file, "/cutover/program");
        let mut command = Command::new(&program);
        command.args(args);
        if calls {
            let operator = self.caller("operator");
            self.connected(self.transport);
            command
                .arg("--core-call")
                .arg(&self.call)
                .arg("--root")
                .arg(&self.root)
                .arg("--chain")
                .arg(&operator.chain)
                .arg("--key")
                .arg(&operator.key)
                .args([
                    "--host",
                    &self.host_name,
                    "--at",
                    &self.transport.to_string(),
                ]);
        }
        command
            .output()
            .unwrap_or_else(|e| panic!("{program}: {e}"))
    }

    /// `call` with `body`, by caller `caller`, through the release command line.
    pub fn call(&self, caller: &str, call: &str, body: &Value) -> Answer {
        let caller = self.caller(caller);
        self.connected(self.transport);
        let out = Command::new(&self.call)
            .arg("--root")
            .arg(&self.root)
            .arg("--chain")
            .arg(&caller.chain)
            .arg("--key")
            .arg(&caller.key)
            .args([
                "--host",
                &self.host_name,
                "--at",
                &self.transport.to_string(),
            ])
            .arg(call)
            .arg(body.to_string())
            .output()
            .unwrap_or_else(|e| panic!("{}: {e}", self.call.display()));
        Answer {
            answered: out.status.success(),
            body: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
            said: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// `call` with `body`, by caller `caller`, which Core must carry out: its `done` value.
    pub fn done(&self, caller: &str, call: &str, body: &Value) -> Value {
        let answer = self.call(caller, call, body);
        assert!(answer.answered, "{call}: {} {}", answer.body, answer.said);
        answer
            .body
            .get("done")
            .cloned()
            .unwrap_or_else(|| panic!("{call} was not carried out: {}", answer.body))
    }

    /// An agent's call, as plain HTTPS: a `POST /v1/<call>` with its JSON body, presenting `caller`'s certificate, or
    /// none. The answer's status and JSON body, or `None` where the transport answered nothing.
    pub fn https(&self, caller: Option<&str>, call: &str, body: &Value) -> Option<(u16, Value)> {
        let mut roots = rustls::RootCertStore::empty();
        for anchor in CertificateDer::pem_file_iter(&self.root).expect("the root") {
            roots.add(anchor.expect("PEM")).expect("the root");
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_root_certificates(roots);
        let config = match caller.map(|c| self.caller(c)) {
            None => builder.with_no_client_auth(),
            Some(caller) => {
                let chain: Vec<CertificateDer<'static>> =
                    CertificateDer::pem_file_iter(&caller.chain)
                        .expect("the chain")
                        .collect::<Result<_, _>>()
                        .expect("PEM");
                let key = PrivateKeyDer::from_pem_file(&caller.key).expect("the key");
                builder
                    .with_client_auth_cert(chain, key)
                    .expect("a certificate and its key")
            }
        };
        let conn = rustls::ClientConnection::new(
            Arc::new(config),
            ServerName::try_from(self.host_name.clone()).expect("a name"),
        )
        .expect("a connection");
        let tcp = TcpStream::connect_timeout(&self.transport, Duration::from_secs(5)).ok()?;
        self.connected(tcp.peer_addr().ok()?);
        tcp.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
        let mut stream = rustls::StreamOwned::new(conn, tcp);
        let body = serde_json::to_vec(body).expect("JSON");
        let mut request = format!(
            "POST /v1/{call} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            self.host_name,
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(&body);
        stream.write_all(&request).ok()?;
        stream.flush().ok()?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).ok()?;
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
        let head = std::str::from_utf8(&answer[..end]).ok()?;
        let status = head.split(' ').nth(1)?.parse().ok()?;
        let json = serde_json::from_slice(&answer[end + 4..]).ok()?;
        Some((status, json))
    }

    /// Whether the transport accepts a connection.
    pub fn transport_listens(&self) -> bool {
        self.connected(self.transport);
        TcpStream::connect_timeout(&self.transport, Duration::from_secs(2)).is_ok()
    }

    /// `rutent-standalone VERB RUN ARGS...`.
    pub fn control(&self, verb: &str, args: &[&str]) -> Output {
        Command::new(&self.control.0)
            .arg(verb)
            .arg(&self.control.1)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("{}: {e}", self.control.0.display()))
    }

    /// `rutent-standalone VERB RUN ARGS...`, which must succeed: what it printed.
    pub fn controlled(&self, verb: &str, args: &[&str]) -> String {
        let out = self.control(verb, args);
        assert!(
            out.status.success(),
            "rutent-standalone {verb} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Starts each process that isn't running.
    pub fn up(&self) {
        self.controlled("up", &[]);
    }

    /// Every live process of each process group the supervisor started: its group's name and its pid.
    pub fn live_processes(&self) -> Vec<(String, u32)> {
        let listed: Value = serde_json::from_str(&self.controlled("processes", &[])).expect("JSON");
        listed
            .as_array()
            .expect("a list")
            .iter()
            .map(|p| {
                (
                    p["name"].as_str().expect("a name").to_owned(),
                    u32::try_from(p["pid"].as_u64().expect("a pid")).expect("a pid"),
                )
            })
            .collect()
    }

    /// Each live process's command line, by the name of the process the supervisor started it under.
    pub fn live_commands(&self) -> Vec<(String, String)> {
        let listed: Value = serde_json::from_str(&self.controlled("processes", &[])).expect("JSON");
        listed
            .as_array()
            .expect("a list")
            .iter()
            .map(|p| {
                (
                    p["name"].as_str().expect("a name").to_owned(),
                    p["command"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// The state machine's nodes that run, by number: each live `vos node run` on a node directory under `RUN/stm`.
    pub fn running_nodes(&self) -> Vec<usize> {
        let mut nodes: Vec<usize> = self
            .live_commands()
            .iter()
            .filter(|(name, command)| name == "core-host" && command.contains(" node run "))
            .filter_map(|(_, command)| {
                let data = command
                    .split_whitespace()
                    .skip_while(|a| *a != "--data")
                    .nth(1)?;
                data.rsplit('/').next()?.strip_prefix("node-")?.parse().ok()
            })
            .collect();
        nodes.sort_unstable();
        nodes
    }

    /// The state machine's backups the core host wrote, by file name, oldest first (`T-030-06`).
    pub fn backups(&self) -> Vec<String> {
        serde_json::from_str(&self.controlled("backups", &[])).expect("JSON")
    }

    /// Waits up to `within` for a backup the list `seen` doesn't hold, and names it.
    pub fn a_backup_after(&self, seen: &[String], within: Duration) -> String {
        let until = std::time::Instant::now() + within;
        loop {
            if let Some(new) = self.backups().into_iter().find(|b| !seen.contains(b)) {
                return new;
            }
            assert!(
                std::time::Instant::now() < until,
                "no backup within {within:?}"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// The core host's log, as the supervisor keeps its standard output and error and hands it over.
    pub fn core_host_log(&self) -> String {
        self.controlled("log", &["core-host"])
    }

    /// The deployment every statement made for it names (`REQ-PRT-1`): its name and operator key, as `harness.json`
    /// holds them.
    pub fn identity(&self) -> Value {
        self.file["deployment"].clone()
    }

    /// The run's directory, which the supervisor's verbs name.
    pub fn run(&self) -> &Path {
        &self.control.1
    }

    /// A provider's release brought to this deployment's `admit_release` by the operator (`T-030-09`): the contract's
    /// release assertion fixture, made for `made_for` (a deployment's identity) under the protocol version in force, at
    /// `version`, its two parts' digests the binaries'. No provider is granted here, so the platform judges no more than
    /// its context and, past it, finds no advertisement of its maker. The answer's body.
    pub fn bring_a_release(&self, made_for: &Value, version: &str) -> Value {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/module-interface/fixtures/valid/release-assertion-of-a-first-release.json");
        let mut assertion: Value =
            serde_json::from_slice(&std::fs::read(&fixture).expect("the fixture")).expect("JSON");
        let (sandboxed, outside) = (
            format!("sandboxed part {version}").into_bytes(),
            format!("outside part {version}").into_bytes(),
        );
        assertion["deployment"] = made_for.clone();
        assertion["protocol_version"] = self.file["protocol_version"].clone();
        assertion["statement"]["declaration"]["version"] = json!(version);
        assertion["statement"]["parts"]["sandboxed"]["digest"]["value"] = json!(sha256(&sandboxed));
        assertion["statement"]["parts"]["outside"]["digest"]["value"] = json!(sha256(&outside));
        let b64 = |bytes: &[u8]| base64(bytes);
        let body = json!({
            "role": "operator",
            "assertion": b64(&serde_json::to_vec(&assertion).expect("JSON")),
            "sandboxed": b64(&sandboxed),
            "outside": b64(&outside),
        });
        let (status, answer) = self
            .https(Some("operator"), "admit_release", &body)
            .expect("the transport answered");
        assert_eq!(status, 200, "{answer}");
        answer
    }

    /// Lists the run's EVM reader with Core over the transport, by the operator (`T-030-07`): the listing `harness.json`
    /// names on a run made with `--listed-reader invalid-evm-pool`. Core checks the reader at once, over its link to
    /// the reader host. The answer's `done` value.
    pub fn list_the_reader(&self) -> Value {
        let mut body = json!({ "role": "operator" });
        body["network"] = self.file["reader_listing"].clone();
        assert!(
            body["network"].is_object(),
            "the run lists no reader: make it with --listed-reader invalid-evm-pool"
        );
        self.done("operator", "list_public_network", &body)
    }

    /// Takes the run's EVM reader off Core's listing again, by the operator, and answers nothing of how it went. Core
    /// raises `reader-not-started` at each start while a listed network's reader is not started, which is a write to the
    /// log, so a test that lists the reader hands the run back unlisted: the restart test holds the log and its copies
    /// byte for byte, and runs after the tests that list (`T-030-07`'s review of #445, H1).
    pub fn delist_the_reader(&self) {
        let listing = &self.file["reader_listing"];
        if listing.is_object() {
            let mut body = json!({ "role": "operator" });
            body["network"] = json!({ "network": listing["network"] });
            let _ = self.call("operator", "delist_public_network", &body);
        }
    }

    /// Lists the run's EVM reader as [`Deployment::list_the_reader`] does, and takes it off the listing when the
    /// returned guard is dropped, as the test ends or fails.
    pub fn listing_the_reader(&self) -> (Value, UnlistedAfter<'_>) {
        (self.list_the_reader(), UnlistedAfter(self))
    }

    /// Each link from Core the reader host accepted, as its log names it (`T-030-07`): the address it came from.
    pub fn links_from_core(&self) -> Vec<String> {
        self.controlled("log", &["reader-host"])
            .lines()
            .filter_map(|line| line.split_once("rutent-reader-host: link from Core at "))
            .map(|(_, at)| at.trim().to_owned())
            .collect()
    }

    /// The SHA-256 digests of the log's store and copy, and of the evidence store and its copy.
    pub fn digest(&self) -> Value {
        serde_json::from_str(&self.controlled("digest", &[])).expect("JSON")
    }

    /// Every file at the publication point, by its path under it.
    pub fn publication(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).expect("the publication point") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    out.insert(path.strip_prefix(root).expect("under it").into(), bytes);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.publication, &self.publication, &mut out);
        out
    }

    /// The checkpoints at the publication point, by path.
    pub fn checkpoints(&self) -> Vec<PathBuf> {
        self.publication()
            .into_keys()
            .filter(|p| p.starts_with("checkpoints"))
            .collect()
    }

    /// Waits until a checkpoint not among `seen` is at the publication point, at most `within`.
    pub fn a_checkpoint_after(&self, seen: &[PathBuf], within: Duration) -> PathBuf {
        let until = Instant::now() + within;
        loop {
            if let Some(new) = self.checkpoints().into_iter().find(|c| !seen.contains(c)) {
                return new;
            }
            assert!(
                Instant::now() < until,
                "no checkpoint published within {within:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The operator grants the regulator a read of the trail, under a permission of its own: its id.
    pub fn grant_the_trail(&self) -> String {
        let permission = format!("perm-{}", fresh());
        let regulator = self.caller("regulator");
        self.done(
            "operator",
            "grant_permission",
            &json!({
                "role": "operator",
                "permission": permission,
                "grantee": {
                    "party": "regulator-party", "acts": regulator.login, "role": "regulator", "kind": "person",
                },
                "scope": { "kind": "trail" },
            }),
        );
        permission
    }

    /// The regulator's read of the trail under `permission`: each entry and its receipt, up to the read's own record.
    pub fn read_the_trail(&self, permission: &str) -> Vec<Value> {
        let done = self.done(
            "regulator",
            "read_trail",
            &json!({ "role": "regulator", "permission": permission }),
        );
        done["entries"].as_array().expect("the entries").clone()
    }

    /// The operator sets its fee, `flat` the flat part: a decision and its effect in the log.
    pub fn set_the_fee(&self, flat: u64) {
        self.done(
            "operator",
            "set_setting",
            &json!({
                "role": "operator",
                "setting": {
                    "setting": "operator_fee",
                    "formula": {
                        "flat": flat.to_string(),
                        "proportional": { "numerator": "1", "denominator": "1000" },
                        "maximum": "5000",
                    },
                },
            }),
        );
    }
}

/// A fresh suffix for an identifier: the time in nanoseconds, in hexadecimal.
pub fn fresh() -> String {
    format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

/// `bytes` in standard base64, padded, as `admit_release` takes a release's parts.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The SHA-256 digest of `bytes`, lower-case hexadecimal, as `sha256sum` writes one.
pub fn sha256(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Takes the run's EVM reader off Core's listing when it is dropped ([`Deployment::listing_the_reader`]).
pub struct UnlistedAfter<'a>(&'a Deployment);

impl Drop for UnlistedAfter<'_> {
    fn drop(&mut self) {
        self.0.delist_the_reader();
    }
}
