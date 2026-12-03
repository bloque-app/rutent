//! A deployment for the core host's tests: a directory of its own holding the settings file, the keys, the stores, the
//! platform's record, the reader link's certificates under a CA made for the test, and the proxy's settings. Nothing in
//! it is a stand-in for Core: the host started on it is the production assembly as shipped.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rutent_core_host::Settings;
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A test deployment's directory, removed when dropped.
pub struct Deployment {
    pub dir: PathBuf,
    pub settings: Value,
}

fn write_key(path: &Path) {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).expect("random bytes");
    std::fs::write(path, seed).expect("a key file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("the key's mode");
    }
}

/// The operator's public key in the key file at `path`.
pub fn public_of(path: &Path) -> String {
    let key = rutent_core_host::keys::read_key(path).expect("a key");
    rutent_core_host::keys::public_key(&key).as_str().to_owned()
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
        std::fs::create_dir_all(&dir).expect("the deployment's directory");
        let at = |p: &str| dir.join(p).to_string_lossy().into_owned();
        for key in ["operator.key", "log.key", "notices.key"] {
            write_key(&dir.join(key));
        }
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
        let operator_key = public_of(&dir.join("operator.key"));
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
        std::fs::create_dir_all(dir.join("evidence")).expect("the evidence store's directory");
        let settings = json!({
            "deployment": { "name": name },
            "actors": {
                "core": { "party": "core-party", "acts": "core" },
                "operator": { "party": "operator-party", "acts": "operator" },
            },
            "keys": {
                "operator": at("operator.key"),
                "log": at("log.key"),
                "notices": at("notices.key"),
            },
            "log": { "name": format!("{name}-log"), "store": at("log.jsonl") },
            "evidence": { "dir": at("evidence") },
            "checkpoints": {
                "store": at("checkpoints.jsonl"),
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
        Deployment { dir, settings }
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
