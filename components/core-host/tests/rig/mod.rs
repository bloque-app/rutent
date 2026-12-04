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
//! `sim-reserve-ledger`, in COP. Its publisher declares both private, so its tuples need no public network and no reader
//! host: the ledger's holding account is the publisher's, which the register names.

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
pub const BANK: &str = "sim-reserve-bank";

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
const KINDS: [&str; 11] = [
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

/// The reserve's two keys: its advertising key, which signs its advertisements and releases, and its statement key,
/// which the platform signs its module's results with.
pub fn advertising_key() -> SigningKey {
    SigningKey::from_bytes(&[41u8; 32])
}

pub fn statement_key() -> SigningKey {
    SigningKey::from_bytes(&[42u8; 32])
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

/// A test deployment the reserve can join: the platform's executables, the proxy's role for providers' modules over the
/// deployment's key store, the statement key's seed in it, upgrades in force at once, the operator's login holding the
/// permissions a release's admission and acceptance, a grant and an evidence floor need, and the register's account of
/// the reserve's ledger, its publisher's.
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
            "providers": { PROVIDER: ROLE },
        })
        .to_string(),
    )
    .expect("the proxy's settings");
    deployment.keys.values.lock().expect("the values").insert(
        format!(
            "/v1/{MOUNT}/data/{ROLE_KEYS}/{PROVIDER}/{}",
            public(&statement_key())
        ),
        b64url(statement_key().as_bytes()),
    );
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
    registers["publisher_accounts"] = json!([{
        "node": LEDGER, "publisher": PUBLISHER, "module": PROVIDER, "asset": "COP", "decimals": 2,
    }]);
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

/// The reserve's advertisement for `deployment`, made `ahead` seconds from now and signed with its advertising key, as
/// the bytes it was made in: the simulated reserve's own tuples, its statement key beside its advertising key, and its
/// ledger and bank rail declared private.
pub fn advertisement(deployment: &Deployment, ahead: u64) -> Vec<u8> {
    let mut ad = json!({
        "deployment": { "name": deployment.name, "operator_key": deployment.public("operator") },
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": rutent_contracts::provider_role::ADVERTISEMENT_SHAPE,
        "maker": PROVIDER,
        "made_at": now_and(ahead),
        "signature": {},
        "statement": {
            "provider": PROVIDER,
            "publisher": PUBLISHER,
            "version": "0.1.0",
            "keys": [
                { "scheme": "ed25519", "public_key": public(&advertising_key()), "purpose": "advertising" },
                { "scheme": "ed25519", "public_key": public(&statement_key()), "purpose": "statements" },
            ],
            "offers": { "reserve": {
                "tuples": [
                    tuple(json!({ "network": BANK }), json!(LEDGER), "payer.bank_account"),
                    tuple(json!(LEDGER), json!({ "network": BANK }), "beneficiary.bank_account"),
                ],
                "declaration": {
                    "can_require_user_initiated_withdrawal": true,
                    "starts_routes_on_automatic_deposits": false,
                    "maker": PROVIDER,
                    "declared_in_version": "0.1.0",
                },
            } },
            "declarations": {
                "tracking": ["identifier", "status_query"],
                "evidence": { "grade": 3, "availability": { "seconds": 2_592_000 } },
                "safe_retry": true,
            },
            "private_nodes": [LEDGER, BANK],
        },
    });
    sign(&mut ad, &advertising_key());
    serde_json::to_vec(&ad).expect("JSON")
}

/// The grant's terms, as the operator states them.
pub fn terms() -> Value {
    json!({
        "provider": PROVIDER,
        "party": "sim-reserve-party",
        "expires_at": "2099-01-01T00:00:00Z",
        "categories": ["reserve"],
        "reversal_capacity": {
            "bond": { "asset": "COP", "amount": 1_000_000, "held_by": "escrow-holder" },
            "ceiling": 500_000,
            "checked_by": "operator-login",
            "checked_at": "2026-12-04T09:00:00Z",
        },
    })
}

/// The reserve's two binaries, as the simulated providers' build made them.
pub fn binaries() -> (Vec<u8>, Vec<u8>) {
    let guests = guests();
    (
        std::fs::read(guests.join("sim-reserve-sandboxed.wasm"))
            .expect("the simulated reserve's sandboxed part"),
        std::fs::read(guests.join("sim-outside.wasm"))
            .expect("the simulated providers' outside part"),
    )
}

/// The declaration of the reserve's module at `version`: the simulated providers' four outside operations, its rail and
/// its bank's network as destinations, and its statement key. `widened` declares one destination more, a widening of
/// its capabilities that needs a fresh acceptance (`REQ-MDL-3`).
pub fn declaration(version: &str, widened: bool) -> Value {
    let mut destinations = vec![
        json!({ "name": "rail", "scheme": "https", "host": format!("rail.{PROVIDER}.example"),
                "port": 443, "addresses": "public" }),
        json!({ "name": format!("chain-{BANK}"), "scheme": "https", "host": format!("{BANK}.chain.example"),
                "port": 443, "addresses": "public" }),
    ];
    if widened {
        destinations.push(
            json!({ "name": "audit-sink", "scheme": "https", "host": "audit-sink.example",
                                  "port": 443, "addresses": "public" }),
        );
    }
    json!({
        "provider": PROVIDER,
        "version": version,
        "interface": rutent_contracts::module_interface::VERSION,
        "sandboxed": { "handles": KINDS },
        "outside": {
            "operations": [
                { "name": BEGIN, "destinations": [], "secrets": [] },
                { "name": BOOK, "destinations": [], "secrets": [] },
                { "name": SETTLE, "destinations": ["rail"], "secrets": [CREDENTIAL] },
                { "name": CHAIN, "destinations": [format!("chain-{BANK}")], "secrets": [] },
            ],
            "destinations": destinations,
            "secrets": [CREDENTIAL],
            "calls": [],
            "statement_key": public(&statement_key()),
        },
    })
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

/// The reserve's release assertion of `sandboxed` and `outside` under `declaration`, signed with its advertising key, as
/// bytes. It is made four seconds ahead: a release is verified against the advertisement its provider had when it was
/// made, and the reserve's is made three seconds ahead of its receipt ([`join`]).
pub fn assertion(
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
        "maker": PROVIDER,
        "made_at": now_and(4),
        "signature": {},
        "statement": {
            "declaration": declaration,
            "parts": { "sandboxed": part(sandboxed), "outside": part(outside) },
        },
    });
    sign(&mut assertion, &advertising_key());
    serde_json::to_vec(&assertion).expect("JSON")
}

/// The body of `admit_release` for the reserve's release at `version`, by the operator.
pub fn admission(deployment: &Deployment, version: &str, widened: bool) -> Value {
    let (sandboxed, outside) = binaries();
    let assertion = assertion(
        deployment,
        &declaration(version, widened),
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

/// The answer to a call by `login`, as JSON.
pub fn call(host: &mut CoreHost, login: &str, call: &str, body: &Value) -> Value {
    let (status, answer) = host.answer(login, call, &serde_json::to_vec(body).expect("JSON"));
    let answer: Value = serde_json::from_slice(&answer).expect("a JSON answer");
    assert_eq!(status, 200, "{call}: {answer}");
    answer
}

/// Admits the reserve's release at `version`, by the operator's login: the answer.
pub fn admit(host: &mut CoreHost, deployment: &Deployment, version: &str, widened: bool) -> Value {
    call(
        host,
        "operator-login",
        "admit_release",
        &admission(deployment, version, widened),
    )
}

/// Changes the reserve's release by the operator's login (`change_release`): `change` is the change's body, such as
/// `{"accept": {...}}`.
pub fn change(host: &mut CoreHost, change: Value) -> Value {
    call(
        host,
        "operator-login",
        "change_release",
        &json!({ "role": "operator", "provider": PROVIDER, "change": change }),
    )
}

/// Accepts the reserve's waiting release at `version`.
pub fn accept(host: &mut CoreHost, version: &str) -> Value {
    change(
        host,
        json!({ "accept": { "version": version, "statement_key": public(&statement_key()) } }),
    )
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

/// The reserve granted and its advertisement received over the transport, by the operator's login, then the evidence
/// floor its declared grade meets set on each of its tuples: each answer of the grant and the advertisement.
pub fn join(deployment: &Deployment, host: &mut CoreHost) -> (Value, Value) {
    let settings = deployment.settings();
    let (root, operator) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    let ad = b64(&advertisement(deployment, 0));
    // A provider's first advertisement is accepted only made after its grant's effect, which is dated at the next whole
    // second: the one it sends is made three seconds ahead, within the log's skew of its receipt.
    let fresh = b64(&advertisement(deployment, 3));
    let answers = serve_calls(host, &settings, move |at| {
        let grant = https(
            at,
            &root,
            &operator,
            "grant",
            &json!({ "role": "operator", "advertisement": ad, "terms": terms() }),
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
    for tuple in [withdrawal_tuple(), deposit_tuple()] {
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

/// The reserve joined, its first release at 1.0.0 admitted, and accepted, as a first release waits for its acceptance.
pub fn joined_and_admitted(deployment: &Deployment, host: &mut CoreHost) {
    join(deployment, host);
    let admitted = admit(host, deployment, "1.0.0", false);
    assert!(admitted["done"].is_object(), "the admission: {admitted}");
    let accepted = accept(host, "1.0.0");
    assert!(accepted["done"].is_string(), "the acceptance: {accepted}");
}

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
