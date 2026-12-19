//! A deployment for the core host's tests: a directory of its own holding the settings file, the stores on the host's
//! volume (`host/`), their copies (`copies/`), the publication point (`publication/`), the platform's record, the
//! operator's CA made for the test (an offline root, the intermediate the settings accept and one they don't), the
//! transport's and the reader link's certificates under it, and the proxy's settings; and a stand-in key store on loopback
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
    /// The paths the store answers with a failure of its own, whatever is set for them.
    pub failing: Arc<Mutex<std::collections::BTreeSet<String>>>,
}

impl KeyStore {
    fn serve() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let values: Arc<Mutex<BTreeMap<String, String>>> = Arc::default();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let failing: Arc<Mutex<std::collections::BTreeSet<String>>> = Arc::default();
        let (held, seen, failed) = (values.clone(), asked.clone(), failing.clone());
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
                let failing = failed.lock().expect("the failing paths").contains(&target);
                let (status, body) = match value {
                    _ if failing => ("500 Internal Server Error", "{}".to_owned()),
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
            failing,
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

/// A certificate and its key.
pub struct Issuer {
    pub certificate: rcgen::Certificate,
    pub key: rcgen::KeyPair,
}

impl Issuer {
    /// A CA named `name`: the root where `under` is none, else an intermediate `under` signed.
    fn ca(name: &str, under: Option<&Issuer>) -> Self {
        let key = rcgen::KeyPair::generate().expect("a CA key");
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("CA params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let certificate = match under {
            None => params.self_signed(&key),
            Some(issuer) => params.signed_by(&key, &issuer.certificate, &issuer.key),
        }
        .expect("the CA's certificate");
        Issuer { certificate, key }
    }

    /// A leaf it issues: `dns` names, and `uri` names.
    fn leaf(
        &self,
        dns: &[&str],
        uris: &[String],
        purposes: Vec<rcgen::ExtendedKeyUsagePurpose>,
    ) -> Issuer {
        let key = rcgen::KeyPair::generate().expect("a leaf's key");
        let mut params =
            rcgen::CertificateParams::new(dns.iter().map(|d| (*d).to_owned()).collect::<Vec<_>>())
                .expect("a leaf's params");
        for uri in uris {
            params.subject_alt_names.push(rcgen::SanType::URI(
                rcgen::Ia5String::try_from(uri.as_str()).expect("a URI"),
            ));
        }
        params.extended_key_usages = purposes;
        let certificate = params
            .signed_by(&key, &self.certificate, &self.key)
            .expect("the leaf's certificate");
        Issuer { certificate, key }
    }

    /// The SHA-256 digest of its certificate, lower-case hexadecimal: how the settings name an intermediate.
    pub fn fingerprint(&self) -> String {
        rutent_prov::module::wire::sha256(self.certificate.der())
    }
}

/// The operator's CA made for a test deployment (`m4-operator-ca`): the offline root, the intermediate the settings
/// accept, one the root signed that they don't list (withdrawn), and a stranger's root and intermediate.
pub struct OperatorCa {
    pub root: Issuer,
    pub accepted: Issuer,
    pub withdrawn: Issuer,
    pub stranger_root: Issuer,
    pub stranger: Issuer,
}

/// Under which CA a caller's certificate is issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Under {
    /// The accepted intermediate.
    Accepted,
    /// The intermediate the root signed that the settings don't list.
    Withdrawn,
    /// The root itself, with no intermediate.
    Root,
    /// Another CA's intermediate.
    Stranger,
}

/// A caller's certificate chain and key, as files.
#[derive(Debug, Clone)]
pub struct Caller {
    pub chain: PathBuf,
    pub key: PathBuf,
}

/// The core host's name on the transport's certificate.
pub const HOST_NAME: &str = "core-host";

/// A test deployment's directory and key store, removed when dropped.
pub struct Deployment {
    pub name: String,
    pub dir: PathBuf,
    pub settings: Value,
    pub keys: KeyStore,
    /// Each key's seed, by its name in the store.
    pub seeds: BTreeMap<String, String>,
    /// The operator's CA.
    pub ca: OperatorCa,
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
        // The operator's CA: the offline root, the intermediate the settings accept, one they don't, and a stranger's.
        let root = Issuer::ca("operator root", None);
        let accepted = Issuer::ca("operator intermediate 1", Some(&root));
        let withdrawn = Issuer::ca("operator intermediate 0", Some(&root));
        let stranger_root = Issuer::ca("stranger root", None);
        let stranger = Issuer::ca("stranger intermediate", Some(&stranger_root));
        std::fs::write(dir.join("ca.pem"), root.certificate.pem()).expect("the root");
        // Core's client certificate for the reader link, and the transport's server certificate, each under the
        // accepted intermediate, each chain the leaf then the intermediate.
        let core = accepted.leaf(
            &["core"],
            &[],
            vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth],
        );
        std::fs::write(
            dir.join("core.pem"),
            core.certificate.pem() + &accepted.certificate.pem(),
        )
        .expect("Core's chain");
        std::fs::write(dir.join("core.key.pem"), core.key.serialize_pem()).expect("Core's key");
        let host = accepted.leaf(
            &[HOST_NAME],
            &[],
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
        );
        std::fs::write(
            dir.join("transport.pem"),
            host.certificate.pem() + &accepted.certificate.pem(),
        )
        .expect("the transport's chain");
        std::fs::write(dir.join("transport.key.pem"), host.key.serialize_pem())
            .expect("the transport's key");
        owner_only(&dir.join("transport.key.pem"));
        std::fs::write(dir.join("revoked.json"), "[]").expect("the revocation list");
        std::fs::create_dir_all(dir.join("callers")).expect("the callers' directory");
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
            "deployment": { "name": name, "kind": "development" },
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
            "tick": { "period_ms": 1000, "late_after_periods": 10, "failures_in_a_row": 3 },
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
                // A test's host runs where no subtree is delegated (`T-030-10`): the providers' cgroups are tested in
                // `rutent-prov`, under `RUTENT_TEST_CGROUP`.
                "cgroup": "none",
            },
            "state_machine": { "purpose_built": { "dir": at("stm") } },
            // Required (`T-030-06`); at the window's length, so a test's host takes none unless it asks.
            "backup": { "dir": at("backups"), "period_ms": 900_000 },
            // Required too (`T-030-06` (5)); the purpose-built store has no cold store, so a sweep moves nothing.
            "cold_sweep": { "period_ms": 900_000 },
            "operator_ca": {
                "root": at("ca.pem"),
                "intermediates": [accepted.fingerprint()],
            },
            "transport": {
                "listen": "127.0.0.1:0",
                "chain": at("transport.pem"),
                "key": at("transport.key.pem"),
                "revoked": at("revoked.json"),
            },
            "releases": {
                "store": at("host/releases"),
                "copy": at("copies/releases"),
                "max_admission_bytes": 4_194_304,
                "admission_read_seconds": 30,
            },
            "readers": {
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
                    // The operator's staff and agent who hold no permission: policy decides their every action.
                    { "acts": "staff-login", "party": "operator-party", "kind": "person", "roles": ["operator"] },
                    { "acts": "operator-agent", "party": "operator-party", "kind": "agent", "roles": ["operator"] },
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
            // None to set: a test that starts with the operator's settings writes them.
            "first_start": { "by": "operator-login", "slippage_limits": [], "public_nodes": [] },
        });
        Deployment {
            name: name.to_owned(),
            dir,
            settings,
            keys,
            seeds,
            ca: OperatorCa {
                root,
                accepted,
                withdrawn,
                stranger_root,
                stranger,
            },
        }
    }

    /// A certificate for `login`, issued `under` a CA, its chain the leaf then the intermediate that issued it (none
    /// under the root), written beside the deployment.
    pub fn caller(&self, login: &str, under: Under) -> Caller {
        self.caller_for(
            login,
            under,
            vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth],
        )
    }

    /// As [`Deployment::caller`], the certificate's extended key usage being `purposes`: none is a certificate with no
    /// such extension at all.
    pub fn caller_for(
        &self,
        login: &str,
        under: Under,
        purposes: Vec<rcgen::ExtendedKeyUsagePurpose>,
    ) -> Caller {
        let uri = format!("{}{login}", rutent_core_host::transport::LOGIN_PREFIX);
        let issuer = match under {
            Under::Accepted => &self.ca.accepted,
            Under::Withdrawn => &self.ca.withdrawn,
            Under::Root => &self.ca.root,
            Under::Stranger => &self.ca.stranger,
        };
        let leaf = issuer.leaf(&[], &[uri], purposes);
        let mut chain = leaf.certificate.pem();
        if under != Under::Root {
            chain += &issuer.certificate.pem();
        }
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let at = self.dir.join("callers").join(format!("{login}-{n}"));
        let caller = Caller {
            chain: at.with_extension("pem"),
            key: at.with_extension("key.pem"),
        };
        std::fs::write(&caller.chain, chain).expect("the caller's chain");
        std::fs::write(&caller.key, leaf.key.serialize_pem()).expect("the caller's key");
        caller
    }

    /// The operator's root, PEM.
    pub fn root(&self) -> Vec<u8> {
        std::fs::read(self.dir.join("ca.pem")).expect("the root")
    }

    /// Revokes `logins`: the transport's revocation list names them.
    pub fn revoke(&self, logins: &[&str]) {
        std::fs::write(
            self.dir.join("revoked.json"),
            serde_json::to_string(logins).expect("the list"),
        )
        .expect("the revocation list");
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

/// Serves `host`, already started on `settings`, on its transport, while `calls` runs against the transport's address
/// on a thread of its own: what the calls came to.
pub fn serve_calls<T: Send + 'static>(
    host: &mut rutent_core_host::CoreHost,
    settings: &Settings,
    calls: impl FnOnce(std::net::SocketAddr) -> T + Send + 'static,
) -> T {
    use rutent_core_host::transport::{Served, Transport, TransportTls, serve};
    let tls = TransportTls::from_settings(settings).expect("the transport's TLS");
    let (transport, asked) =
        Transport::start(settings.transport.listen, tls).expect("the transport listens");
    let address = transport.address();
    let caller = std::thread::spawn(move || calls(address));
    let served = serve(host, &asked, || caller.is_finished());
    assert_eq!(served, Served::Ended);
    drop(transport);
    caller.join().expect("the calls ran")
}

/// A call as plain HTTPS, presenting `caller`'s certificate: `POST /v1/<call>` with `body`. The answer's status and
/// JSON body, or `None` where the transport answered nothing.
pub fn https(
    address: std::net::SocketAddr,
    root: &[u8],
    caller: &Caller,
    call: &str,
    body: &Value,
) -> Option<(u16, Value)> {
    let client = rutent_core_host::transport::client::Client::new(
        root,
        &std::fs::read(&caller.chain).expect("the chain"),
        &std::fs::read(&caller.key).expect("the key"),
    )
    .expect("a client");
    let body = serde_json::to_vec(body).expect("JSON");
    let (status, answer) = client.call(address, HOST_NAME, call, &body).ok()?;
    Some((status, serde_json::from_slice(&answer).ok()?))
}

/// The number of entries of `call` the log holds, by its verified entries' `call`.
pub fn entries_of(host: &rutent_core_host::CoreHost, call: &str) -> usize {
    host.log()
        .entries()
        .iter()
        .filter(|(_, entry)| match entry {
            rutent_contracts::core_internal::Entry::Verified(v) => {
                serde_json::to_value(&v.what).expect("JSON")["call"] == call
            }
            rutent_contracts::core_internal::Entry::Stated(_) => false,
        })
        .count()
}
