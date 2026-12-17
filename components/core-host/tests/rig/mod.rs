//! A simulated reserve joined to a test deployment of the core host (`T-030-16`, part 4a): its release admitted and
//! accepted through the host's own calls, its advertisement handed to the platform's world, its statement key's seed in
//! the deployment's key store, so an operation reaches its module and is signed.
//!
//! Nothing here is a dependency of the core host. The release is a test fixture loaded by path: the simulated
//! providers' components, which `components/prov/module-guests/sim/build.sh` builds (found by `RUTENT_SIM_GUESTS`, else
//! built here into a directory under the build directory named by a hash of their sources, one build at a time), and
//! `rutent-prov`'s two executables (found by `RUTENT_PROV_EXECUTABLES`, else in the test's own profile directory, built
//! there with `cargo build -p rutent-prov --bins` where they are missing). The advertisement, the declaration and the
//! release assertion are made and signed here, with the test's own keys, from the contracts' types alone.
//!
//! The reserve is the simulated reserve `sim-reserve`, between its bank rail `sim-reserve-bank` and its ledger
//! `sim-reserve-ledger`, in COP. The ledger is the operator's public wallet node (the register's `holding_accounts`, held
//! by the operator's own wallet provider), and only the bank side is a rail its publisher declares private, so a closing
//! deposit leaves a public node into a private rail, as a real route's does (`REQ-ORD-33`); its tuples need no public
//! network and no reader host. [`RESERVE_JOINER_PRIVATE_LEDGER`] is the older shape, a private ledger, which no deposit
//! can close from. Both its tuples need what only an
//! order gives (the holder's session, an order's inputs), so they are priced at an order's quote alone.
//!
//! The exchange is the simulated exchange `sim-join-exchange`, from COP to USD at the private node `sim-join-ledger`,
//! which its publisher declares. Its conversion needs neither a session nor an input, so the core host's own price
//! refresh asks it.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use rutent_core_host::CoreHost;
use serde_json::{Value, json};

use crate::support::{Deployment, TOKEN, Under, https, serve_calls};

/// The simulated reserve, its publisher, its private ledger and its bank rail, which its publisher declares private.
pub const PROVIDER: &str = "sim-reserve";
pub const PUBLISHER: &str = "sim-reserve-publisher";
pub const LEDGER: &str = "sim-reserve-ledger";
/// The operator's own wallet provider, which holds the account at the ledger (an operator's module, never a publisher's).
pub const OPERATOR_WALLET: &str = "sim-operator-wallet";
/// The operator's holding account at the ledger: its address on the node.
pub const LEDGER_ADDRESS: &str = "0x00000000000000000000000000000000000000c1";
pub const BANK: &str = "sim-reserve-bank";

/// The simulated exchange, its publisher and the private node it converts at, as the simulated providers shape it by
/// its name (`rutent_conformance::sim::shape_of`), and the asset it gives out there.
pub const EXCHANGE: &str = "sim-join-exchange";
pub const EXCHANGE_PUBLISHER: &str = "sim-join-publisher";
pub const EXCHANGE_NODE: &str = "sim-join-ledger";
pub const EXCHANGE_TO: &str = "USD";

/// The customer whose orders the rig opens: its login, its party, its account at the reserve, the beneficiary's party
/// and the account the value goes to.
pub const CUSTOMER: &str = "customer-login";
pub const CUSTOMER_PARTY: &str = "customer-party";
pub const CUSTOMER_ACCOUNT: &str = "acct-1";
pub const BENEFICIARY: &str = "beneficiary-party";
pub const DESTINATION_ACCOUNT: &str = "dest-acct";

/// A simulated provider the rig joins: its identifier, its publisher, the role whose sandboxed part it runs, and the
/// seeds of its advertising key and its statement key.
#[derive(Debug, Clone, Copy)]
pub struct Joiner {
    pub provider: &'static str,
    pub publisher: &'static str,
    role: &'static str,
    seeds: (u8, u8),
    /// Whether its publisher declares the ledger a private node, with no public account of the operator's at it: the shape
    /// of a closing deposit nothing could close (`REQ-ORD-33`), which the router never quotes and the guard never passes.
    ledger_private: bool,
}

/// The reserve and the exchange.
pub const RESERVE_JOINER: Joiner = Joiner {
    provider: PROVIDER,
    publisher: PUBLISHER,
    role: "reserve",
    seeds: (41, 42),
    ledger_private: false,
};

/// The reserve as it was before its ledger was the operator's public wallet node: a private ledger the closing deposit
/// leaves, which is no public node. A deposit into the private rail from it can't close.
pub const RESERVE_JOINER_PRIVATE_LEDGER: Joiner = Joiner {
    ledger_private: true,
    ..RESERVE_JOINER
};

pub const EXCHANGE_JOINER: Joiner = Joiner {
    provider: EXCHANGE,
    publisher: EXCHANGE_PUBLISHER,
    role: "exchange",
    seeds: (43, 44),
    ledger_private: false,
};

/// The process role the reserve's module runs in, and where its bucket keeps statement keys and secrets.
const ROLE: &str = "providers";
const MOUNT: &str = "secret";
const ROLE_KEYS: &str = "rutent/providers/keys";
const ROLE_SECRETS: &str = "rutent/providers/secrets";

/// The outside operations of the simulated providers (`rutent_conformance::sim`), by name, and the operation kinds
/// their sandboxed part handles: what their declaration names.
const BEGIN: &str = "sim.begin";
const BOOK: &str = "sim.book";
const SETTLE: &str = "sim.settle";
const CHAIN: &str = "sim.chain";
const CREDENTIAL: &str = "api-key";
const KINDS: [&str; 12] = [
    "withdrawal",
    "deposit",
    "transfer",
    "conversion",
    "balance_verification",
    "judgement",
    "reversal",
    "reversal_confirmation",
    "status_query",
    "hold",
    "inner_segments_query",
    "hand_on_start",
];

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The repository's root, from this package's manifest.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The build directory the running test is in, and the profile's directory in it: the parent of the nearest `deps` or
/// `build` directory above the test's executable, under either of cargo's layouts.
fn build_directories() -> (PathBuf, PathBuf) {
    let exe = std::env::current_exe().expect("the running executable's path");
    let profile = exe
        .ancestors()
        .skip(1)
        .find(|dir| {
            dir.file_name()
                .is_some_and(|name| name == "deps" || name == "build")
        })
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("a profile directory above the running executable");
    let target = profile.parent().expect("a build directory").to_path_buf();
    (target, profile)
}

/// The directory holding `rutent-wasm-compiler` and `rutent-wasm-provider`: `RUTENT_PROV_EXECUTABLES` if set, else the
/// test's own profile directory, where they are built if either is missing.
pub fn executables() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("RUTENT_PROV_EXECUTABLES") {
            return PathBuf::from(dir);
        }
        let (target, profile) = build_directories();
        let missing = ["rutent-wasm-compiler", "rutent-wasm-provider"]
            .iter()
            .any(|name| !profile.join(name).exists());
        if missing {
            let mut build =
                Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            build
                .args(["build", "--quiet", "--locked", "--manifest-path"])
                .arg(root().join("Cargo.toml"))
                .args(["-p", "rutent-prov", "--bins", "--target-dir"])
                .arg(&target);
            if profile.file_name().is_some_and(|n| n == "release") {
                build.arg("--release");
            }
            let status = build.status().expect("cargo runs");
            assert!(
                status.success(),
                "building the platform's executables failed: {status}"
            );
        }
        profile
    })
    .clone()
}

/// A key for the sources `roots` hold: a hash of every file's path, relative to its root, and bytes, in order. The
/// scenarios' build of the simulated providers names its directory the same way, so the two share a build.
fn key_of(roots: &[PathBuf]) -> String {
    fn files(dir: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let mut whole = Vec::new();
    for (n, root) in roots.iter().enumerate() {
        let mut found = Vec::new();
        if root.is_file() {
            found.push(root.clone());
        } else {
            files(root, &mut found);
        }
        found.sort();
        for path in found {
            let relative = if root.is_file() {
                root.file_name().map(PathBuf::from).unwrap_or_default()
            } else {
                path.strip_prefix(root).unwrap_or(&path).to_path_buf()
            };
            let bytes = std::fs::read(&path).unwrap_or_default();
            whole.extend_from_slice(
                format!("{n}:{}:{}\n", relative.display(), bytes.len()).as_bytes(),
            );
            whole.extend_from_slice(&bytes);
        }
    }
    rutent_prov::module::wire::sha256(&whole)[..24].to_owned()
}

/// The lock on building the simulated providers in a build directory: a directory made, its owner's process id in it,
/// taken over where its owner has gone.
struct BuildLock(PathBuf);

impl BuildLock {
    fn take(path: PathBuf) -> Self {
        let started = std::time::Instant::now();
        loop {
            if std::fs::create_dir(&path).is_ok() {
                let _ = std::fs::write(path.join("pid"), std::process::id().to_string());
                return Self(path);
            }
            let owner = std::fs::read_to_string(path.join("pid")).ok();
            let gone = owner.as_deref().map(str::trim).is_some_and(|pid| {
                Command::new("kill")
                    .args(["-0", pid])
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|s| !s.success())
            });
            if gone || started.elapsed() > Duration::from_secs(30 * 60) {
                let _ = std::fs::remove_dir_all(&path);
                continue;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The directory holding `sim-{role}-sandboxed.wasm` and `sim-outside.wasm`: `RUTENT_SIM_GUESTS` if set, else the one
/// `sim/build.sh` writes into the build directory, under a hash of the sources it builds from, moved into place whole.
pub fn guests() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = match std::env::var_os("RUTENT_SIM_GUESTS") {
            Some(dir) => PathBuf::from(dir),
            None => built_guests(),
        };
        assert!(
            dir.join("sim-reserve-sandboxed.wasm").exists(),
            "{} holds no simulated providers: run components/prov/module-guests/sim/build.sh",
            dir.display()
        );
        dir
    })
    .clone()
}

fn built_guests() -> PathBuf {
    let (target, _) = build_directories();
    let root = root();
    let module_guests = root.join("components/prov/module-guests");
    let key = key_of(&[
        module_guests.clone(),
        root.join("components/prov/src/module/wit"),
        root.join("conformance/src"),
        root.join("conformance/Cargo.toml"),
        root.join("contracts/src"),
        root.join("contracts/Cargo.toml"),
        root.join("rust-toolchain.toml"),
    ]);
    let builds = target.join("rutent-sim-guests");
    let out = builds.join(&key);
    std::fs::create_dir_all(&builds).expect("a directory for the simulated providers");
    let _lock = BuildLock::take(target.join("rutent-sim-guests.lock"));
    if !out.join("built").exists() {
        let unfinished = builds.join(format!("{key}.tmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&unfinished);
        let status = Command::new(module_guests.join("sim/build.sh"))
            .arg(&unfinished)
            .env("CARGO_TARGET_DIR", target.join("sim-guests-build"))
            .status()
            .expect("components/prov/module-guests/sim/build.sh runs");
        assert!(
            status.success(),
            "the simulated providers' build failed: {status}"
        );
        let _ = std::fs::remove_dir_all(&out);
        std::fs::rename(&unfinished, &out).expect("the build is moved into place");
    }
    if let Ok(marker) = std::fs::File::options().write(true).open(out.join("built")) {
        let _ = marker.set_modified(SystemTime::now());
    }
    out
}

impl Joiner {
    /// Its advertising key, which signs its advertisements and releases.
    pub fn advertising_key(&self) -> SigningKey {
        SigningKey::from_bytes(&[self.seeds.0; 32])
    }

    /// Its statement key, which the platform signs its module's results with.
    pub fn statement_key(&self) -> SigningKey {
        SigningKey::from_bytes(&[self.seeds.1; 32])
    }

    /// What it offers, as the simulated provider of its name states it: the reserve's two tuples and its declaration,
    /// or the exchange's one conversion.
    fn offers(&self) -> Value {
        if self.role == "exchange" {
            return json!({ "exchange": { "tuples": [{
                "node": EXCHANGE_NODE,
                "from": { "id": "COP", "decimals": 2 },
                "to": { "id": EXCHANGE_TO, "decimals": 2 },
                "terms": {
                    "bands": [{ "min": "1000000", "max": "100000000000" }],
                    "reporting": "gross",
                    "required_inputs": [],
                },
            }] } });
        }
        json!({ "reserve": {
            "tuples": [
                tuple(json!({ "network": BANK }), json!(LEDGER), "payer.bank_account"),
                tuple(json!(LEDGER), json!({ "network": BANK }), "beneficiary.bank_account"),
            ],
            "declaration": {
                "can_require_user_initiated_withdrawal": true,
                "starts_routes_on_automatic_deposits": false,
                "maker": self.provider,
                "declared_in_version": "0.1.0",
            },
        } })
    }

    /// What it declares, as the simulated provider of its name does, and the private nodes its publisher declares.
    fn declarations(&self) -> (Value, Value) {
        if self.role == "exchange" {
            return (
                json!({
                    "tracking": ["identifier"],
                    "evidence": { "grade": 3, "availability": "unbounded" },
                    "safe_retry": false,
                }),
                json!([EXCHANGE_NODE]),
            );
        }
        (
            json!({
                "tracking": ["identifier", "status_query"],
                "evidence": { "grade": 3, "availability": { "seconds": 2_592_000 } },
                "safe_retry": true,
            }),
            if self.ledger_private {
                json!([LEDGER, BANK])
            } else {
                // The ledger is the operator's public wallet node, and only the bank side is a private rail: the
                // closing deposit leaves a public node into a declared-private rail, as a real route's does.
                json!([BANK])
            },
        )
    }

    /// Its advertisement for `deployment`, made `ahead` seconds from now and signed with its advertising key, as the
    /// bytes it was made in: its own tuples, its statement key beside its advertising key, and its private nodes.
    pub fn advertisement(&self, deployment: &Deployment, ahead: u64) -> Vec<u8> {
        let (declarations, private_nodes) = self.declarations();
        let mut ad = json!({
            "deployment": { "name": deployment.name, "operator_key": deployment.public("operator") },
            "protocol_version": rutent_contracts::provider_role::VERSION,
            "shape": rutent_contracts::provider_role::ADVERTISEMENT_SHAPE,
            "maker": self.provider,
            "made_at": now_and(ahead),
            "signature": {},
            "statement": {
                "provider": self.provider,
                "publisher": self.publisher,
                "version": "0.1.0",
                "keys": [
                    { "scheme": "ed25519", "public_key": public(&self.advertising_key()), "purpose": "advertising" },
                    { "scheme": "ed25519", "public_key": public(&self.statement_key()), "purpose": "statements" },
                ],
                "offers": self.offers(),
                "declarations": declarations,
                "private_nodes": private_nodes,
            },
        });
        sign(&mut ad, &self.advertising_key());
        serde_json::to_vec(&ad).expect("JSON")
    }

    /// The grant's terms, as the operator states them.
    pub fn terms(&self) -> Value {
        json!({
            "provider": self.provider,
            "party": format!("{}-party", self.provider),
            "expires_at": "2099-01-01T00:00:00Z",
            "categories": [self.role],
            "reversal_capacity": {
                "bond": { "asset": "COP", "amount": 1_000_000, "held_by": "escrow-holder" },
                "ceiling": 500_000,
                "checked_by": "operator-login",
                "checked_at": "2026-12-04T09:00:00Z",
            },
        })
    }

    /// Its two binaries, as the simulated providers' build made them.
    pub fn binaries(&self) -> (Vec<u8>, Vec<u8>) {
        let guests = guests();
        (
            std::fs::read(guests.join(format!("sim-{}-sandboxed.wasm", self.role)))
                .expect("the simulated provider's sandboxed part"),
            std::fs::read(guests.join("sim-outside.wasm"))
                .expect("the simulated providers' outside part"),
        )
    }

    /// The declaration of its module at `version`: the simulated providers' outside operations it calls, its rail, the
    /// reserve's bank's network as a destination, and its statement key. `widened` declares one destination more, a
    /// widening of its capabilities that needs a fresh acceptance (`REQ-MDL-3`).
    pub fn declaration(&self, version: &str, widened: bool) -> Value {
        let mut destinations = vec![json!({
            "name": "rail", "scheme": "https", "host": format!("rail.{}.example", self.provider),
            "port": 443, "response_cap_bytes": 1048576, "addresses": "public",
        })];
        let mut operations = vec![
            json!({ "name": BEGIN, "destinations": [], "secrets": [] }),
            json!({ "name": BOOK, "destinations": [], "secrets": [] }),
            json!({ "name": SETTLE, "destinations": ["rail"], "secrets": [CREDENTIAL] }),
        ];
        // The reserve's movements land on its bank's network; the exchange's, at a private node, on none.
        if self.role == "reserve" {
            destinations.push(json!({
                "name": format!("chain-{BANK}"), "scheme": "https", "host": format!("{BANK}.chain.example"),
                "port": 443, "response_cap_bytes": 1048576, "addresses": "public",
            }));
            operations.push(json!({
                "name": CHAIN, "destinations": [format!("chain-{BANK}")], "secrets": [],
            }));
        }
        if widened {
            destinations.push(json!({
                "name": "audit-sink", "scheme": "https", "host": "audit-sink.example",
                "port": 443, "response_cap_bytes": 1048576, "addresses": "public",
            }));
        }
        json!({
            "provider": self.provider,
            "version": version,
            "interface": rutent_contracts::module_interface::VERSION,
            "sandboxed": { "handles": KINDS },
            "outside": {
                "operations": operations,
                "destinations": destinations,
                "secrets": [CREDENTIAL],
                "calls": [],
                "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
                "statement_key": public(&self.statement_key()),
            },
        })
    }

    /// Its release assertion of `sandboxed` and `outside` under `declaration`, signed with its advertising key, as
    /// bytes. It is made four seconds ahead: a release is verified against the advertisement its provider had when it
    /// was made, and the one [`Joiner::join`] sends is made three seconds ahead of its receipt.
    pub fn assertion(
        &self,
        deployment: &Deployment,
        declaration: &Value,
        sandboxed: &[u8],
        outside: &[u8],
    ) -> Vec<u8> {
        let part = |bytes: &[u8]| {
            json!({ "format": "wasm-component",
                    "digest": { "algorithm": "sha-256", "value": rutent_prov::module::wire::sha256(bytes) } })
        };
        let mut assertion = json!({
            "deployment": { "name": deployment.name, "operator_key": deployment.public("operator") },
            "protocol_version": rutent_contracts::provider_role::VERSION,
            "shape": rutent_contracts::module_interface::RELEASE_ASSERTION_SHAPE,
            "maker": self.provider,
            "made_at": now_and(4),
            "signature": {},
            "statement": {
                "declaration": declaration,
                "parts": { "sandboxed": part(sandboxed), "outside": part(outside) },
            },
        });
        sign(&mut assertion, &self.advertising_key());
        serde_json::to_vec(&assertion).expect("JSON")
    }

    /// The body of `admit_release` for its release at `version`, by the operator.
    pub fn admission(&self, deployment: &Deployment, version: &str, widened: bool) -> Value {
        let (sandboxed, outside) = self.binaries();
        let assertion = self.assertion(
            deployment,
            &self.declaration(version, widened),
            &sandboxed,
            &outside,
        );
        json!({
            "role": "operator",
            "assertion": b64(&assertion),
            "sandboxed": b64(&sandboxed),
            "outside": b64(&outside),
        })
    }

    /// Admits its release at `version`, by the operator's login: the answer.
    pub fn admit(
        &self,
        host: &mut CoreHost,
        deployment: &Deployment,
        version: &str,
        widened: bool,
    ) -> Value {
        call(
            host,
            "operator-login",
            "admit_release",
            &self.admission(deployment, version, widened),
        )
    }

    /// Changes its release by the operator's login (`change_release`): `change` is the change's body, such as
    /// `{"accept": {...}}`.
    pub fn change(&self, host: &mut CoreHost, change: Value) -> Value {
        call(
            host,
            "operator-login",
            "change_release",
            &json!({ "role": "operator", "provider": self.provider, "change": change }),
        )
    }

    /// Accepts its waiting release at `version`.
    pub fn accept(&self, host: &mut CoreHost, version: &str) -> Value {
        self.change(
            host,
            json!({ "accept": { "version": version, "statement_key": public(&self.statement_key()) } }),
        )
    }

    /// Its tuples, as the router keys them.
    pub fn tuples(&self) -> Vec<Value> {
        if self.role == "exchange" {
            return vec![conversion_tuple()];
        }
        vec![withdrawal_tuple(), deposit_tuple()]
    }

    /// Granted and its advertisement received over the transport, by the operator's login, then the evidence floor its
    /// declared grade meets set on each of its tuples: each answer of the grant and the advertisement.
    pub fn join(&self, deployment: &Deployment, host: &mut CoreHost) -> (Value, Value) {
        let settings = deployment.settings();
        let (root, operator) = (
            deployment.root(),
            deployment.caller("operator-login", Under::Accepted),
        );
        let ad = b64(&self.advertisement(deployment, 0));
        // A provider's first advertisement is accepted only made after its grant's effect, which is dated at the next
        // whole second: the one it sends is made three seconds ahead, within the log's skew of its receipt.
        let fresh = b64(&self.advertisement(deployment, 3));
        let terms = self.terms();
        let answers = serve_calls(host, &settings, move |at| {
            let grant = https(
                at,
                &root,
                &operator,
                "grant",
                &json!({ "role": "operator", "advertisement": ad, "terms": terms }),
            );
            std::thread::sleep(Duration::from_millis(1_100));
            let advertised = https(
                at,
                &root,
                &operator,
                "advertise",
                &json!({ "role": "operator", "advertisement": fresh }),
            );
            (grant.expect("answered").1, advertised.expect("answered").1)
        });
        assert!(answers.0["done"].is_object(), "the grant: {}", answers.0);
        assert!(
            answers.1["done"]["listed"].is_object(),
            "the advertisement: {}",
            answers.1
        );
        for tuple in self.tuples() {
            let floor = call(
                host,
                "operator-login",
                "set_setting",
                &json!({ "role": "operator", "setting": {
                    "setting": "evidence_floor", "tuple": tuple, "grade": 3,
                } }),
            );
            assert!(floor["done"].is_object(), "the evidence floor: {floor}");
        }
        answers
    }

    /// Joined, its first release at 1.0.0 admitted, and accepted, as a first release waits for its acceptance.
    pub fn joined_and_admitted(&self, deployment: &Deployment, host: &mut CoreHost) {
        self.join(deployment, host);
        let admitted = self.admit(host, deployment, "1.0.0", false);
        assert!(admitted["done"].is_object(), "the admission: {admitted}");
        let accepted = self.accept(host, "1.0.0");
        assert!(accepted["done"].is_string(), "the acceptance: {accepted}");
        // A reserve whose ledger is the operator's public wallet node lands its withdrawals in the operator's wallet.
        if self.role == "reserve" && !self.ledger_private {
            wallet_admitted(deployment, host);
        }
    }
}

/// The operator's party, the maker of its own releases.
pub const OPERATOR_PARTY: &str = "rutent-operator";
/// What the plain wallet handles.
const WALLET_HANDLES: [&str; 4] = [
    "deposit",
    "withdrawal",
    "balance_verification",
    "holding_balance",
];

/// The operator wallet's statement key, which the platform signs its module's results with.
pub fn wallet_statement_key() -> SigningKey {
    SigningKey::from_bytes(&[45; 32])
}

/// The plain wallet's two components (`components/prov/guests/plain-wallet/build.sh`): `RUTENT_PLAIN_WALLET` if set, else
/// built here into a directory under the build directory named by a hash of its sources, one build at a time, with the
/// module guests' tool the simulated providers' build left, where it did.
fn wallet_binaries() -> (Vec<u8>, Vec<u8>) {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("RUTENT_PLAIN_WALLET") {
            return PathBuf::from(dir);
        }
        let (target, _) = build_directories();
        let root = root();
        let wallet = root.join("components/prov/guests/plain-wallet");
        let key = key_of(&[
            wallet.clone(),
            root.join("components/prov/src/module/wit"),
            root.join("contracts/src"),
            root.join("contracts/Cargo.toml"),
            root.join("rust-toolchain.toml"),
        ]);
        let builds = target.join("rutent-plain-wallets");
        let out = builds.join(&key);
        std::fs::create_dir_all(&builds).expect("a directory for the plain wallet");
        let _lock = BuildLock::take(target.join("rutent-plain-wallets.lock"));
        if !out.join("built").exists() {
            let unfinished = builds.join(format!("{key}.tmp-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&unfinished);
            let mut build = Command::new(wallet.join("build.sh"));
            build
                .arg(&unfinished)
                .env("CARGO_TARGET_DIR", target.join("plain-wallet-build"));
            let tool = target.join("sim-guests-build/debug/rutent-wasm-guests");
            if tool.exists() {
                build.env("RUTENT_GUEST_TOOL", tool);
            }
            let status = build.status().expect("guests/plain-wallet/build.sh runs");
            assert!(
                status.success(),
                "the plain wallet's build failed: {status}"
            );
            let _ = std::fs::remove_dir_all(&out);
            std::fs::rename(&unfinished, &out).expect("the build is moved into place");
        }
        out
    });
    (
        std::fs::read(dir.join("plain-wallet-sandboxed.wasm")).expect("the sandboxed part"),
        std::fs::read(dir.join("plain-wallet-outside.wasm")).expect("the outside part"),
    )
}

/// The body of `admit_release` for the operator wallet's release at `version`: the operator's own release, signed with the
/// operator's key and not a provider's, the plain wallet's components, no outside operation (`T-016-04`).
pub fn wallet_admission(deployment: &Deployment, version: &str) -> Value {
    let (sandboxed, outside) = wallet_binaries();
    let part = |bytes: &[u8]| {
        json!({ "format": "wasm-component",
                "digest": { "algorithm": "sha-256", "value": rutent_prov::module::wire::sha256(bytes) } })
    };
    let declaration = json!({
        "provider": OPERATOR_WALLET,
        "version": version,
        "interface": rutent_contracts::module_interface::VERSION,
        "sandboxed": { "handles": WALLET_HANDLES },
        "outside": {
            "operations": [], "destinations": [], "secrets": [], "calls": [],
            "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
            "statement_key": public(&wallet_statement_key()),
        },
    });
    let mut assertion = json!({
        "deployment": { "name": deployment.name, "operator_key": deployment.public("operator") },
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": rutent_contracts::module_interface::RELEASE_ASSERTION_SHAPE,
        "maker": OPERATOR_PARTY,
        "made_at": now_and(4),
        "signature": {},
        "statement": {
            "declaration": declaration,
            "parts": { "sandboxed": part(&sandboxed), "outside": part(&outside) },
        },
    });
    let seed = rutent_core_audit::log::kept::from_base64url(&deployment.seeds["operator"])
        .expect("the operator's seed");
    let seed: [u8; 32] = seed.try_into().expect("a 32-byte seed");
    sign(&mut assertion, &SigningKey::from_bytes(&seed));
    json!({
        "role": "operator",
        "assertion": b64(&serde_json::to_vec(&assertion).expect("JSON")),
        "sandboxed": b64(&sandboxed),
        "outside": b64(&outside),
    })
}

/// The operator's wallet for the reserve's ledger published, admitted on the operator's own release and accepted, as a
/// first release waits for its acceptance: it runs (`REQ-CAT-23`, `T-016-04`).
pub fn wallet_admitted(deployment: &Deployment, host: &mut CoreHost) {
    let admitted = call(
        host,
        "operator-login",
        "admit_release",
        &wallet_admission(deployment, "1.0.0"),
    );
    assert!(
        admitted["done"].is_object(),
        "the wallet's admission: {admitted}"
    );
    let accepted = call(
        host,
        "operator-login",
        "change_release",
        &json!({ "role": "operator", "provider": OPERATOR_WALLET, "change": {
            "accept": { "version": "1.0.0", "statement_key": public(&wallet_statement_key()) },
        } }),
    );
    assert!(
        accepted["done"].is_string(),
        "the wallet's acceptance: {accepted}"
    );
}

/// The reserve's two keys: its advertising key, which signs its advertisements and releases, and its statement key,
/// which the platform signs its module's results with.
pub fn advertising_key() -> SigningKey {
    RESERVE_JOINER.advertising_key()
}

pub fn statement_key() -> SigningKey {
    RESERVE_JOINER.statement_key()
}

pub fn public(key: &SigningKey) -> String {
    b64url(key.verifying_key().as_bytes())
}

/// Signs `statement`, a JSON envelope, with `key`: its signature's key set to `key`'s public half, and its value to
/// `key`'s signature over the statement's signing input.
pub fn sign(statement: &mut Value, key: &SigningKey) {
    statement["signature"] =
        json!({ "scheme": "ed25519", "key": public(key), "value": b64url(&[0u8; 64]) });
    let unsigned = serde_json::to_vec(statement).expect("JSON");
    let input = rutent_contracts::provider_role::signing_input(&unsigned).expect("canonical");
    statement["signature"]["value"] = json!(b64url(&key.sign(&input).to_bytes()));
}

/// A test deployment the reserve and the exchange can join: the platform's executables, the proxy's role for providers'
/// modules over the deployment's key store, each one's statement key's seed in it, upgrades in force at once, the
/// operator's login holding the permissions a release's admission and acceptance, a grant and an evidence floor need,
/// the register's accounts of the reserve's ledger and the exchange's node, their publishers', and a customer of the
/// reserve whose orders the rig opens.
/// [`deployment`] with the ledger as it was before: no public account of the operator's at it, its publisher's private
/// account instead (the shape of [`RESERVE_JOINER_PRIVATE_LEDGER`]).
pub fn deployment_with_private_ledger(name: &str) -> Deployment {
    let mut deployment = deployment(name);
    let registers = &mut deployment.settings["registers"];
    registers["holding_accounts"] = json!([]);
    registers["publisher_accounts"]
        .as_array_mut()
        .expect("the publisher accounts")
        .insert(
            0,
            json!({ "node": LEDGER, "publisher": PUBLISHER, "module": PROVIDER, "asset": "COP", "decimals": 2 }),
        );
    deployment
}

pub fn deployment(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    let at = |p: &str| deployment.dir.join(p).to_string_lossy().into_owned();
    let token = deployment.dir.join("providers.token");
    std::fs::write(&token, format!("{TOKEN}\n")).expect("the role's token");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600))
            .expect("the token's mode");
    }
    std::fs::write(
        deployment.dir.join("proxy.json"),
        json!({
            "deployment": { "name": name, "operator_key": deployment.public("operator") },
            "roles": { ROLE: {
                "server": "vault",
                "store": { "scheme": "http", "host": "127.0.0.1", "port": deployment.keys.port },
                "mount": MOUNT,
                "secrets": ROLE_SECRETS,
                "keys": ROLE_KEYS,
            } },
            "providers": { PROVIDER: ROLE, EXCHANGE: ROLE, OPERATOR_WALLET: ROLE },
        })
        .to_string(),
    )
    .expect("the proxy's settings");
    deployment.keys.values.lock().expect("the values").insert(
        format!(
            "/v1/{MOUNT}/data/{ROLE_KEYS}/{OPERATOR_WALLET}/{}",
            public(&wallet_statement_key())
        ),
        b64url(wallet_statement_key().as_bytes()),
    );
    for joiner in [RESERVE_JOINER, EXCHANGE_JOINER] {
        deployment.keys.values.lock().expect("the values").insert(
            format!(
                "/v1/{MOUNT}/data/{ROLE_KEYS}/{}/{}",
                joiner.provider,
                public(&joiner.statement_key())
            ),
            b64url(joiner.statement_key().as_bytes()),
        );
    }
    let executables = executables().to_string_lossy().into_owned();
    let settings = &mut deployment.settings;
    settings["platform"]["executables"] = json!(executables);
    settings["platform"]["tokens"] = json!({ ROLE: at("providers.token") });
    settings["platform"]["staging"] = json!("at_once");
    let registers = &mut settings["registers"];
    let permissions = registers["permissions"]
        .as_array_mut()
        .expect("the permissions");
    for permission in [
        "change:admit_release",
        "change:accept_module",
        "change:withdraw_release",
        "change:revoke_release",
        "change:declare_exploited",
        "setting:evidence_floor",
    ] {
        permissions.push(json!({ "acts": "operator-login", "permission": permission }));
    }
    registers["holding_accounts"] = json!([
        { "node": LEDGER, "provider": OPERATOR_WALLET, "address": LEDGER_ADDRESS, "asset": "COP", "decimals": 2 },
    ]);
    registers["publisher_accounts"] = json!([
        { "node": EXCHANGE_NODE, "publisher": EXCHANGE_PUBLISHER, "module": EXCHANGE, "asset": "COP",
          "decimals": 2 },
    ]);
    registers["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({ "acts": CUSTOMER, "party": CUSTOMER_PARTY, "kind": "person", "roles": ["customer"] }));
    registers["accounts"] = json!({
        CUSTOMER_ACCOUNT: CUSTOMER_PARTY,
        DESTINATION_ACCOUNT: BENEFICIARY,
    });
    deployment
}

/// One of the reserve's two tuples: its terms, as the simulated reserve's own advertisement states them.
fn tuple(origin: Value, destination: Value, input: &str) -> Value {
    json!({
        "origin": origin,
        "destination": destination,
        "asset": "COP",
        "decimals": { "origin": 2, "destination": 2 },
        "terms": {
            "bands": [{ "min": "100", "max": "100000000" }],
            "reporting": "net",
            "required_inputs": [input],
        },
    })
}

/// The reserve's advertisement for `deployment`, made `ahead` seconds from now, as the bytes it was made in.
pub fn advertisement(deployment: &Deployment, ahead: u64) -> Vec<u8> {
    RESERVE_JOINER.advertisement(deployment, ahead)
}

/// The reserve's grant terms, as the operator states them.
pub fn terms() -> Value {
    RESERVE_JOINER.terms()
}

/// The reserve's two binaries.
pub fn binaries() -> (Vec<u8>, Vec<u8>) {
    RESERVE_JOINER.binaries()
}

/// The declaration of the reserve's module at `version` ([`Joiner::declaration`]).
pub fn declaration(version: &str, widened: bool) -> Value {
    RESERVE_JOINER.declaration(version, widened)
}

/// Now, `ahead` seconds on, as the contracts write a time.
fn now_and(ahead: u64) -> String {
    let now = rutent_core_orch::snapshot::Clock::now(&rutent_core_orch::snapshot::SystemClock);
    rutent_core_orch::snapshot::Reading {
        seconds: now.seconds + ahead,
        ..now
    }
    .timestamp()
    .expect("a time")
    .as_str()
    .to_owned()
}

/// The body of `admit_release` for the reserve's release at `version`, by the operator.
pub fn admission(deployment: &Deployment, version: &str, widened: bool) -> Value {
    RESERVE_JOINER.admission(deployment, version, widened)
}

/// The answer to a call by `login`, as JSON.
pub fn call(host: &mut CoreHost, login: &str, call: &str, body: &Value) -> Value {
    let (status, answer) = host.answer(login, call, &serde_json::to_vec(body).expect("JSON"));
    let answer: Value = serde_json::from_slice(&answer).expect("a JSON answer");
    assert_eq!(status, 200, "{call}: {answer}");
    answer
}

/// Admits the reserve's release at `version`, by the operator's login: the answer.
pub fn admit(host: &mut CoreHost, deployment: &Deployment, version: &str, widened: bool) -> Value {
    RESERVE_JOINER.admit(host, deployment, version, widened)
}

/// Changes the reserve's release by the operator's login (`change_release`).
pub fn change(host: &mut CoreHost, change: Value) -> Value {
    RESERVE_JOINER.change(host, change)
}

/// Accepts the reserve's waiting release at `version`.
pub fn accept(host: &mut CoreHost, version: &str) -> Value {
    RESERVE_JOINER.accept(host, version)
}

/// The router's key of the reserve's tuple from `from` to `to`, each a node in the contracts' form.
pub fn tuple_key(from: Value, to: Value) -> Value {
    let end = |node: Value| json!({ "node": node, "asset": { "id": "COP", "decimals": 2 } });
    json!({ "provider": PROVIDER, "from": end(from), "to": end(to) })
}

/// The reserve's withdrawal tuple, bank to ledger, and its deposit tuple, ledger to bank.
pub fn withdrawal_tuple() -> Value {
    tuple_key(json!({ "network": BANK }), json!(LEDGER))
}

pub fn deposit_tuple() -> Value {
    tuple_key(json!(LEDGER), json!({ "network": BANK }))
}

/// The exchange's conversion tuple, COP to USD at its node.
pub fn conversion_tuple() -> Value {
    json!({
        "provider": EXCHANGE,
        "from": { "node": EXCHANGE_NODE, "asset": { "id": "COP", "decimals": 2 } },
        "to": { "node": EXCHANGE_NODE, "asset": { "id": EXCHANGE_TO, "decimals": 2 } },
    })
}

/// The reserve granted and its advertisement received over the transport ([`Joiner::join`]).
pub fn join(deployment: &Deployment, host: &mut CoreHost) -> (Value, Value) {
    RESERVE_JOINER.join(deployment, host)
}

/// The reserve joined, its first release at 1.0.0 admitted, and accepted, as a first release waits for its acceptance.
pub fn joined_and_admitted(deployment: &Deployment, host: &mut CoreHost) {
    RESERVE_JOINER.joined_and_admitted(deployment, host);
}

/// [`joined_and_admitted`] for the reserve with the private ledger ([`RESERVE_JOINER_PRIVATE_LEDGER`]).
pub fn joined_and_admitted_with_private_ledger(deployment: &Deployment, host: &mut CoreHost) {
    RESERVE_JOINER_PRIVATE_LEDGER.joined_and_admitted(deployment, host);
}

/// The customer's order under `key`, in `session`, on the reserve's private rail: `amount` COP units from its bank's
/// network to the same network, the destination's account there, withdrawn into its ledger and deposited back out, with
/// the inputs both its tuples require: the payer's account the withdrawal takes from, the customer's own at the reserve
/// (policy holds an acceptance's origin account to the payer's accounts in the register), and the beneficiary's the
/// deposit pays into. The body of intake's `open`.
pub fn private_rail_order(key: &str, session: &str, amount: &str) -> Value {
    let endpoint = json!({ "node": { "network": BANK }, "asset": { "id": "COP", "decimals": 2 } });
    json!({
        "key": key,
        "parties": { "requester": CUSTOMER_PARTY, "beneficiary": BENEFICIARY, "payer": CUSTOMER_PARTY },
        "origin_reserve": PROVIDER,
        "session": session,
        "destination": { "reserve": PROVIDER, "node": { "network": BANK }, "account": DESTINATION_ACCOUNT },
        "route": {
            "from": endpoint,
            "to": endpoint,
            "amount": amount,
            "objective": { "kind": "lowest_total_cost" },
        },
        "inputs": {
            "payer.bank_account": CUSTOMER_ACCOUNT,
            "beneficiary.bank_account": DESTINATION_ACCOUNT,
        },
    })
}

/// What intake told the customer of an order through the transport: the session's opening, the order's opening and
/// its quote, each as the transport answered it.
#[derive(Debug, Clone)]
pub struct Quoted {
    pub session: (u16, Value),
    pub opened: (u16, Value),
    pub quoted: (u16, Value),
}

impl Quoted {
    /// The order intake opened.
    pub fn order(&self) -> &str {
        self.opened.1["order"].as_str().expect("an order")
    }

    /// The quote's digest, where the order is quoted.
    pub fn digest(&self) -> Option<&Value> {
        (self.quoted.1["status"]["status"] == "quoted").then(|| &self.quoted.1["status"]["digest"])
    }
}

/// The customer opens its session `session` on its account through the transport, opens [`private_rail_order`] under
/// `key` in it, and asks for its quote: each answer.
pub fn quote_order(
    deployment: &Deployment,
    host: &mut CoreHost,
    key: &str,
    session: &str,
    amount: &str,
) -> Quoted {
    let settings = deployment.settings();
    let (root, customer) = (
        deployment.root(),
        deployment.caller(CUSTOMER, Under::Accepted),
    );
    let now = rutent_core_orch::snapshot::Clock::now(&rutent_core_orch::snapshot::SystemClock);
    // Ten minutes: policy bounds a session to fifteen.
    let until = rutent_core_orch::snapshot::Reading {
        seconds: now.seconds + 600,
        ..now
    }
    .timestamp()
    .expect("a time");
    let order = private_rail_order(key, session, amount);
    let session = json!({ "session": session, "account": CUSTOMER_ACCOUNT, "until": until });
    serve_calls(host, &settings, move |at| {
        let session = https(at, &root, &customer, "open_session", &session).expect("answered");
        let opened = https(at, &root, &customer, "open", &order).expect("answered");
        let quoted = https(
            at,
            &root,
            &customer,
            "quote",
            &json!({ "order": opened.1["order"] }),
        )
        .expect("answered");
        Quoted {
            session,
            opened,
            quoted,
        }
    })
}

/// The customer accepts `quoted`'s quote through the transport: the answer.
pub fn accept_order(deployment: &Deployment, host: &mut CoreHost, quoted: &Quoted) -> (u16, Value) {
    let settings = deployment.settings();
    let (root, customer) = (
        deployment.root(),
        deployment.caller(CUSTOMER, Under::Accepted),
    );
    let body = json!({ "order": quoted.order(), "quote": quoted.digest().expect("a quote") });
    serve_calls(host, &settings, move |at| {
        https(at, &root, &customer, "accept", &body).expect("answered")
    })
}

/// The results of `provider`'s module the log holds stated, each entry as JSON.
pub fn results_of(host: &CoreHost, provider: &str) -> Vec<Value> {
    host.log()
        .entries()
        .iter()
        .filter_map(|(_, entry)| match entry {
            rutent_contracts::core_internal::Entry::Stated(stated)
                if stated.attribution.maker().acts.as_str() == provider
                    && stated.what.statement.as_str() == RESULT_SHAPE =>
            {
                serde_json::to_value(stated).ok()
            }
            _ => None,
        })
        .collect()
}

/// The shape of a provider's result.
const RESULT_SHAPE: &str = "urn:rutent:provider-role:result";

/// What the catalogue's snapshot, taken now, says of each of the reserve's tuples: the module version that gives its
/// figure, where it is in the snapshot, or why it is left out.
pub fn in_snapshot(host: &CoreHost) -> Vec<Result<String, String>> {
    let now = rutent_core_orch::snapshot::Clock::now(&rutent_core_orch::snapshot::SystemClock);
    let build = host
        .catalogue()
        .snapshot(
            "snapshot-of-the-test",
            rutent_prov::catalogue::Instant(now.seconds),
        )
        .expect("a snapshot");
    let mut seen = Vec::new();
    for figure in &build.snapshot.figures {
        if let rutent_contracts::router_api::Origin::Provider {
            provider,
            module_version,
            ..
        } = &figure.origin
            && provider.as_str() == PROVIDER
        {
            seen.push(Ok(module_version.as_str().to_owned()));
        }
    }
    for left in &build.left_out {
        if left.provider == PROVIDER {
            seen.push(Err(format!("{:?}", left.reason)));
        }
    }
    seen
}

/// The module version every one of the reserve's tuples is in the snapshot by, where each is in it under one.
pub fn in_force(host: &CoreHost) -> Option<String> {
    let seen = in_snapshot(host);
    let first = seen.first()?.clone().ok()?;
    seen.iter()
        .all(|s| s.as_ref().ok() == Some(&first))
        .then_some(first)
}
