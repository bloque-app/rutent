//! A deployment for the core host's tests: a directory of its own holding the settings file, the stores on the host's
//! volume (`host/`), their copies (`copies/`), the publication point (`publication/`), the platform's record, the reader
//! link's certificates under a CA made for the test, and the proxy's settings; and a stand-in key store on loopback
//! holding the deployment's four keys. Nothing in it is a stand-in for Core: the host started on it is the production
//! assembly as shipped.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ed25519_dalek::SigningKey;
use rutent_core_host::Settings;
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// The key store's mount and the path under it holding the keys.
const MOUNT: &str = "secret";
const KEYS: &str = "rutent/core/keys";

/// The token the stand-in key store takes.
pub const TOKEN: &str = "s.core-host-test-token";

/// A stand-in KV version 2 store on loopback: it answers a read of a key's path with the value set for it, while the
/// request carries [`TOKEN`], and keeps each path it was asked for.
pub struct KeyStore {
    pub port: u16,
    pub values: Arc<Mutex<BTreeMap<String, String>>>,
    pub asked: Arc<Mutex<Vec<String>>>,
}

impl KeyStore {
    fn serve() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let values: Arc<Mutex<BTreeMap<String, String>>> = Arc::default();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let (held, seen) = (values.clone(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().expect("the stream"));
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let target = line.split(' ').nth(1).unwrap_or_default().to_owned();
                let mut token = String::new();
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                        break;
                    }
                    if let Some((name, v)) = header.split_once(':')
                        && name.eq_ignore_ascii_case("x-vault-token")
                    {
                        token = v.trim().to_owned();
                    }
                }
                seen.lock().expect("the log of asks").push(target.clone());
                let value = held.lock().expect("the values").get(&target).cloned();
                let (status, body) = match value {
                    Some(v) if token == TOKEN => (
                        "200 OK",
                        json!({"data": {"data": {"value": v}}}).to_string(),
                    ),
                    Some(_) => ("403 Forbidden", "{}".to_owned()),
                    None => ("404 Not Found", "{}".to_owned()),
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.0 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        KeyStore {
            port,
            values,
            asked,
        }
    }

    /// The path a read of `deployment`'s key `name` asks for.
    pub fn path(deployment: &str, name: &str) -> String {
        format!("/v1/{MOUNT}/data/{KEYS}/{deployment}/{name}")
    }

    /// Sets `deployment`'s key `name` to `value`.
    pub fn set(&self, deployment: &str, name: &str, value: &str) {
        self.values
            .lock()
            .expect("the values")
            .insert(Self::path(deployment, name), value.to_owned());
    }
}

/// A fresh Ed25519 seed, as the key store holds one: unpadded base64url.
pub fn fresh_seed() -> String {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).expect("random bytes");
    rutent_core_audit::log::kept::base64url(&seed)
}

/// The public key of the seed `seed`, as the contracts write a key.
pub fn public_of_seed(seed: &str) -> String {
    let bytes: [u8; 32] = rutent_core_audit::log::kept::from_base64url(seed)
        .expect("base64url")
        .try_into()
        .expect("32 bytes");
    rutent_core_host::keys::public_key(&SigningKey::from_bytes(&bytes))
        .as_str()
        .to_owned()
}

/// A test deployment's directory and key store, removed when dropped.
pub struct Deployment {
    pub name: String,
    pub dir: PathBuf,
    pub settings: Value,
    pub keys: KeyStore,
    /// Each key's seed, by its name in the store.
    pub seeds: BTreeMap<String, String>,
}

fn owner_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("the file's mode");
    }
}

impl Deployment {
    /// A fresh deployment named `name`.
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rutent-core-host-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst),
            name
        ));
        for sub in ["host", "copies", "publication"] {
            std::fs::create_dir_all(dir.join(sub)).expect("the deployment's directories");
        }
        let at = |p: &str| dir.join(p).to_string_lossy().into_owned();
        let keys = KeyStore::serve();
        let mut seeds = BTreeMap::new();
        for key in ["operator", "receipts", "checkpoints", "notices"] {
            let seed = fresh_seed();
            keys.set(name, key, &seed);
            seeds.insert(key.to_owned(), seed);
        }
        std::fs::write(dir.join("key-store.token"), format!("{TOKEN}\n")).expect("the token");
        owner_only(&dir.join("key-store.token"));
        // The operator's CA for the reader link, and Core's client certificate under it.
        let ca_key = rcgen::KeyPair::generate().expect("a CA key");
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("CA params");
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).expect("the CA");
        let core_key = rcgen::KeyPair::generate().expect("Core's key");
        let core = rcgen::CertificateParams::new(vec!["core".to_owned()])
            .expect("Core's params")
            .signed_by(&core_key, &ca, &ca_key)
            .expect("Core's certificate");
        std::fs::write(dir.join("ca.pem"), ca.pem()).expect("the CA");
        std::fs::write(dir.join("core.pem"), core.pem()).expect("Core's chain");
        std::fs::write(dir.join("core.key.pem"), core_key.serialize_pem()).expect("Core's key");
        // The proxy's settings: this deployment, and no role or provider yet.
        let operator_key = public_of_seed(&seeds["operator"]);
        std::fs::write(
            dir.join("proxy.json"),
            json!({
                "deployment": { "name": name, "operator_key": operator_key },
                "roles": {},
                "providers": {},
            })
            .to_string(),
        )
        .expect("the proxy's settings");

        let settings = json!({
            "deployment": { "name": name },
            "actors": {
                "core": { "party": "core-party", "acts": "core" },
                "operator": { "party": "operator-party", "acts": "operator" },
            },
            "keys": {
                "store": {
                    "server": "vault",
                    "store": { "scheme": "http", "host": "127.0.0.1", "port": keys.port },
                    "mount": MOUNT,
                    "keys": KEYS,
                },
                "token": at("key-store.token"),
                "operator": "operator",
                "receipts": "receipts",
                "checkpoints": "checkpoints",
                "notices": "notices",
            },
            "log": {
                "name": format!("{name}-log"),
                "store": at("host/log.jsonl"),
                "copy": at("copies/log.jsonl"),
            },
            "evidence": { "dir": at("host/evidence"), "copy": at("copies/evidence") },
            "checkpoints": {
                "store": at("host/checkpoints.jsonl"),
                "copy": at("copies/checkpoints.jsonl"),
                "publication": at("publication"),
                "first": "2026-01-01T00:00:00Z",
                "every_seconds": 3600,
            },
            "platform": {
                "executables": at("bin"),
                "record": at("platform.record"),
                "deadline_ms": 5000,
                // Not `Lifecycle::default()`'s staging, so a test can tell the setting from the default.
                "staging": { "staged": {
                    "share_percent": 25, "window_seconds": 3600, "minimum_operations": 20,
                } },
                "proxy": at("proxy.json"),
                "tokens": {},
                "egress_roots": at("ca.pem"),
            },
            "state_machine": { "purpose_built": { "dir": at("stm") } },
            "readers": {
                "ca": at("ca.pem"),
                "chain": at("core.pem"),
                "key": at("core.key.pem"),
                "hosts": { "reader-host": "127.0.0.1:7443" },
            },
            "notices": { "outbox": at("outbox.jsonl") },
            "routing": {
                "policy_version": "policy-1",
                "max_hops": 4,
                "max_parts": 1,
                "excluded_providers": [],
            },
            "catalogue": {
                "checks_per_window": 10,
                "window_seconds": 86400,
                "check_answered_within_seconds": 60,
            },
            "registers": {
                "actors": [
                    { "acts": "core", "party": "core-party", "kind": "component", "roles": ["core"] },
                    { "acts": "operator", "party": "operator-party", "kind": "component", "roles": ["operator"] },
                    { "acts": "operator-login", "party": "operator-party", "kind": "person", "roles": ["operator"] },
                ],
                "permissions": [
                    { "acts": "core", "permission": "carry_onward" },
                    { "acts": "operator-login", "permission": "decide_stuck" },
                    { "acts": "operator-login", "permission": "change:grant" },
                    { "acts": "operator-login", "permission": "setting:operator_fee" },
                ],
                "scopes": [],
                "accounts": {},
                "holding_accounts": [],
                "publisher_accounts": [],
            },
        });
        Deployment {
            name: name.to_owned(),
            dir,
            settings,
            keys,
            seeds,
        }
    }

    /// The public key of this deployment's key `name`.
    pub fn public(&self, name: &str) -> String {
        public_of_seed(&self.seeds[name])
    }

    /// Loses the host's volume: the log's store, the evidence store and the checkpoint store, as a lost disk does.
    pub fn lose_the_host_volume(&self) {
        std::fs::remove_dir_all(self.dir.join("host")).expect("the host's volume");
        std::fs::create_dir_all(self.dir.join("host")).expect("a new, empty volume");
    }

    /// The settings as the host reads them, from the file written for them.
    pub fn settings(&self) -> Settings {
        let path = self.dir.join("settings.json");
        std::fs::write(&path, self.settings.to_string()).expect("the settings file");
        Settings::read(&path).expect("the settings read")
    }
}

impl Drop for Deployment {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
