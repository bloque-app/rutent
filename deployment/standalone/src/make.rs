//! `make`: a run's directory, its CA, the core host's settings, the reader host's configuration, the deployment's keys
//! and the harness's file. Nothing starts.

use rcgen::ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
use serde_json::{Value, json};

use crate::ca;
use crate::networks::{SIM_KREIVO_READER, SIMULATED};
use crate::run::{CORE_NAME, HOST_NAME, Plan, READER_HOST, Run, SIM_CHAIN, StateMachine};
use crate::util::{
    Failed, base64url, failed, now, private_dir, random, rfc3339, write, write_secret,
};

/// The key store's KV version 2 mount, and the paths under it of the core host's keys and of the readers'.
pub const MOUNT: &str = "secret";
/// The path under [`MOUNT`] of the core host's keys, each under the deployment's name.
pub const CORE_KEYS: &str = "rutent/core/keys";
/// The path under [`MOUNT`] that holds the providers' statement keys and secrets alike: the role's token reads it, and
/// nothing else.
pub const PROVIDERS: &str = "rutent/providers";
/// The path under [`MOUNT`] of the providers' statement keys, each under the provider's name.
pub const PROVIDER_KEYS: &str = "rutent/providers/keys";
/// The path under [`MOUNT`] of the providers' secrets.
pub const PROVIDER_SECRETS: &str = "rutent/providers/secrets";
/// The process role the providers' modules run in at the proxy, the simulated ones and those `--providers` names.
pub const PROVIDER_ROLE: &str = "providers";
/// The simulated providers whose ledger is their publisher's own private node (the exchange's, and the launch stub's, whose
/// balance Core asks its outside part for as its own account's); every other one's ledger is a public node the operator holds
/// an account at ([`register_sim_providers`]).
pub const SIM_PRIVATE_LEDGER_PROVIDERS: [&str; 2] = ["sim-join-exchange", LAUNCH_STUB];
/// The simulated providers a run made with `--sim-guests` lets join: the provider, its publisher and its ledger node, as
/// `core-host`'s rig names them (`components/core-host/tests/rig`). A reserve's ledger is the operator's public wallet node
/// and its bank side the declared-private rail its orders close into; the exchange's node is its publisher's private one.
///
/// That shape is a FIXTURE of registers alone, written only by a run made with `--sim-guests` (the test profile): the ledger
/// is on the register's `holding_accounts`, but no wallet module of the operator's is published or run, and no reader is
/// listed for the ledger. It proves quoting, the route guard and the transport's flows, NOT settlement: the withdrawal into
/// the ledger waits on a public record nothing here serves.
///
/// The third is the launch stub (`D-M1`): a reserve whose holding balance comes from its outside part, built on the
/// outside-part runner, which calls [`LAUNCH_ORIGIN_HOST`] once per question.
pub const SIM_PROVIDERS: [(&str, &str, &str); 3] = [
    (
        "sim-reserve-settled",
        "sim-reserve-publisher",
        "sim-reserve-settled-ledger",
    ),
    ("sim-join-exchange", "sim-join-publisher", "sim-join-ledger"),
    (LAUNCH_STUB, "launch-stub-publisher", "launch-stub-ledger"),
];
/// The launch stub's provider (`D-M1`), whose binaries are `launch-stub-{sandboxed,outside}.wasm` in the guests'
/// directory.
pub const LAUNCH_STUB: &str = "launch-stub";
/// The operator's own wallet provider that holds the account at each simulated reserve's ledger (an operator's module, never a
/// publisher's).
pub const SIM_OPERATOR_WALLET: &str = "sim-operator-wallet";
/// The one destination the launch stub's outside part calls: a name under `.example`, which a run made with
/// `--sim-guests` maps, under the core host's test profile, to the harness's own server on loopback
/// ([`crate::run::Ports::launch_origin`]), whose leaf the run's intermediate issues for this name.
pub const LAUNCH_ORIGIN_HOST: &str = "origin.launch-stub.example";
/// How long the platform waits on a module's answer, in milliseconds, where `--deadline-ms` names no other.
pub const DEADLINE_MS: u64 = 30_000;
/// The longest `--deadline-ms` taken.
pub const MAX_DEADLINE_MS: u64 = 120_000;
/// The largest `admit_release` body, in bytes, where `--max-admission-bytes` names no other.
pub const ADMISSION_BYTES: u64 = 32 << 20;
/// The largest `--max-admission-bytes` taken.
pub const MAX_ADMISSION_BYTES: u64 = 64 << 20;
/// The path under [`MOUNT`] of the readers' keys.
pub const READER_KEYS: &str = "rutent/readers/keys";
/// The simulated reserve's network, which the sim chain keeps and a test run's reader reads (`T-030-02`).
pub const SIM_NETWORK: &str = "sim-reserve-settled-ledger";
/// The simulated reader's name.
pub const SIM_READER: &str = "sim-reader";
/// The name the sim chain's ingest leaf holds (`--tls-cert`), under the run's intermediate (`T-030-02`).
pub const SIM_CHAIN_HOST: &str = "ingest.sim-chain.example";
/// How the simulated light-client network spells the route asset `asset`: an asset number in decimal, from the first four
/// bytes of the SHA-256 of `rutent-sim-asset/{asset}`, as `rutent_scenarios::sim::readers::spelling_of` has the sim reader
/// answer it.
pub fn sim_asset_spelling(asset: &str) -> String {
    let digest = crate::util::sha256(format!("rutent-sim-asset/{asset}").as_bytes());
    u32::from_str_radix(&digest[..8], 16)
        .unwrap_or(0)
        .to_string()
}

/// The host a simulated reserve's guest reports a movement on the network `network` to: `{network}.chain.example`, the
/// destination its module declares (`rutent_conformance::sim::chain_host`). A run with the sim chain maps it, under the
/// test profile, to the sim chain's TLS ingest, and the chain's leaf holds it.
pub fn sim_chain_name(network: &str) -> String {
    format!("{network}.chain.example")
}
/// The manifest of the stand-ins a test run runs that aren't release binaries (the engineer's ruling of 2026-12-08):
/// written by `make --sim-reader` from the files it hashes, never by hand, and refused by a production-profile run.
pub const STAND_INS: &str = "stand-ins.json";
/// Where a `--sim-reader` run writes the simulated reader's entry, for `add-network RUN RUN/sim-reader.json` after `up`
/// (`PROV-ADMIT` (3)).
pub const SIM_READER_ENTRY: &str = "sim-reader.json";
/// The public-looking address (TEST-NET-3, RFC 5737, which routes nowhere) the simulated network's peer is named by: the
/// egress layer holds a light client's peer to a public address, and the reader host's test-profile dialer maps this one
/// to the sim chain's own.
pub const SIM_PEER_PUBLIC: &str = "203.0.113.7";
/// The network's p2p port, which the reader's rule names.
pub const SIM_PEER_PORT: u16 = 30333;
/// Where a `--sim-kreivo-reader` run writes its entry, for `add-network` after `up`.
pub const SIM_KREIVO_ENTRY: &str = "sim-kreivo-reader.json";
/// The one address the simulated reader of Kreivo asks for (`readers/kreivo/examples/sim-kreivo-reader.rs`), in
/// TEST-NET-3: this run's `sim_dial` maps it to the local fork.
pub const SIM_KREIVO_ADDRESS: &str = "203.0.113.9:8000";
/// Kreivo's genesis hash, which a local fork of it carries too (`readers/kreivo/specs/PINS`).
pub const KREIVO_GENESIS: &str =
    "0xc710a5f16adc17bcd212cff0aedcbf1c1212a043cdc0fb2dcba861efe5305b01";
/// The EVM reader's program, `T-031-03`'s, which a network list names (`T-030-11`).
pub const EVM_READER: &str = "evm-reader";
/// The reader host's name on its certificate that a listing names: a DNS name of two labels, as Core's listing holds.
pub const READER_SUBJECT: &str = "reader-host.rutent.internal";
/// Each reader's memory bound, the address space the reader host's jail bounds it at: `rutent_prov`'s
/// `PROVIDER_ADDRESS_SPACE` and `rutent_reader_host::config::READER_BOUND`, written here since this workspace links no
/// crate of rutent's (`T-030-07` (3)). The reader host refuses a reader that doesn't fit, so a figure here that falls
/// behind theirs is seen at once.
pub const READER_BOUND: u64 = 4 << 30;
/// The reader host's own share of its task's memory, in bytes.
pub const READER_HOST_OWN: u64 = 512 << 20;

/// The setting in Core's `readers.hosts` that names the reader host's address, which a listing's endpoint names.
pub const READER_HOST_SETTING: &str = "reader-host";

/// The core host's four keys, by their names in the key store (`T-030-05` (2)).
pub const KEYS: [&str; 4] = ["operator", "receipts", "checkpoints", "notices"];
/// Seconds between two checkpoints: short, so a test sees one published within seconds.
pub const CHECKPOINT_EVERY_SECONDS: u64 = 5;
/// The protocol version the reader host's answers name: the provider role's, which each envelope carries. It is read
/// from `provider_role::VERSION`'s own line as this crate is built, since it links no crate of rutent's, so the run can't
/// name a version Core has left behind.
pub const PROTOCOL_VERSION: &str =
    declared_version(include_str!("../../../contracts/src/provider_role/mod.rs"));

/// The value `source` declares on its `pub const VERSION` line; the build fails where it has none.
const fn declared_version(source: &str) -> &str {
    const DECLARED: &[u8] = b"\npub const VERSION: &str = \"";
    let bytes = source.as_bytes();
    let mut at = 0;
    while at + DECLARED.len() <= bytes.len() {
        let mut same = 0;
        while same < DECLARED.len() && bytes[at + same] == DECLARED[same] {
            same += 1;
        }
        if same == DECLARED.len() {
            let (_, rest) = source.split_at(at + DECLARED.len());
            let mut end = 0;
            while rest.as_bytes()[end] != b'"' {
                end += 1;
            }
            return rest.split_at(end).0;
        }
        at += 1;
    }
    panic!("the source declares no `pub const VERSION`")
}

/// The callers the run issues a certificate for: the name the harness knows each by, its login, its party and its
/// role. The operator's login holds the permissions to grant and to revoke a read of the trail and to set the operator's
/// fee; the regulator's examiner reads the trail by a permission granted to it.
pub const CALLERS: [(&str, &str, &str, &str); 3] = [
    ("operator", "operator-login", "operator-party", "operator"),
    (
        "regulator",
        "examiner-login",
        "regulator-party",
        "regulator",
    ),
    // The customer of the order tests (`T-030-02`): it opens a session and an order on the reserve's private rail.
    ("customer", "customer-login", "customer-party", "customer"),
];
/// The customer's account at the reserve and the beneficiary's: each account and the party it belongs to, as the
/// register holds them once the simulated providers join (`register_sim_providers`).
pub const SIM_ACCOUNTS: [(&str, &str); 2] = [
    ("acct-1", "customer-party"),
    ("dest-acct", "beneficiary-party"),
];

/// The replicas of the state machine's cluster (`T-030-06`): three, and a spare a replacement brings in.
pub const REPLICAS: &str = "3";
/// The spares of the state machine's cluster.
pub const SPARES: &str = "1";

/// How often the run backs its state machine up, in milliseconds: every 30 s, so a test sees one within its wait. The
/// window a restore may lose is 15 minutes at most (`m4-backup-window`), which the core host holds any period to.
pub const BACKUP_PERIOD_MS: u64 = 30_000;

/// The share of the cold store's volume in use, in percent, past which its signal fires (`T-030-06`, the milestone
/// reviewer's ruling of 2026-12-04: 80 by default, in `T-033-01`'s runbook).
pub const COLD_SHARE: &str = "80";

/// The served state machine's arguments: its cluster under `RUN/stm`, three replicas and a spare, its ended orders'
/// archive rows moved to the cold store at `RUN/cold`, and each node's host checked by `host_check` before the node
/// starts.
pub fn served_args(run: &Run, host_check: &[String]) -> Vec<String> {
    let mut args = vec![
        run.path("stm").to_string_lossy().into_owned(),
        REPLICAS.to_owned(),
        "--spares".to_owned(),
        SPARES.to_owned(),
        "--cold".to_owned(),
        run.path("cold").to_string_lossy().into_owned(),
        "--cold-share".to_owned(),
        COLD_SHARE.to_owned(),
        "--host-check".to_owned(),
    ];
    args.extend_from_slice(host_check);
    args
}

/// The providers the file at `path` names, for `--providers`: a JSON list of ids, at least one, each checked as
/// [`make`] checks it.
///
/// # Errors
///
/// Where the file can't be read, is no list of text, names none, or names an id that can't be taken.
pub fn read_providers(path: &std::path::Path) -> Result<Vec<String>, Failed> {
    let bytes = std::fs::read(path).map_err(|e| failed(path.display(), e))?;
    let providers: Vec<String> =
        serde_json::from_slice(&bytes).map_err(|e| failed(path.display(), e))?;
    if providers.is_empty() {
        return Err(format!("{} names no provider", path.display()));
    }
    check_providers(&providers)?;
    Ok(providers)
}

/// Refuses a provider named twice, one that is a simulated provider's, and one that is no provider id: the contracts'
/// identifier (`^[A-Za-z0-9][A-Za-z0-9._:-]*$`, at most 128) without the `:`, which the proxy's settings refuse, since
/// a provider's id is one plain segment of its keys' paths in the key store.
fn check_providers(providers: &[String]) -> Result<(), Failed> {
    let mut named = std::collections::BTreeSet::new();
    for provider in providers {
        let bytes = provider.as_bytes();
        let is_id = bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.len() <= 128
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !is_id {
            return Err(format!("{provider:?} is not a provider id"));
        }
        if SIM_PROVIDERS
            .iter()
            .any(|(sim, ..)| *sim == provider.as_str())
        {
            return Err(format!("{provider} is a simulated provider's id"));
        }
        if !named.insert(provider) {
            return Err(format!("the provider {provider} is named twice"));
        }
    }
    Ok(())
}

/// `value`, or `default` where there is none: refused at zero or past `most`, naming `flag`.
fn bounded(flag: &str, value: Option<u64>, default: u64, most: u64) -> Result<u64, Failed> {
    match value.unwrap_or(default) {
        value if (1..=most).contains(&value) => Ok(value),
        value => Err(format!(
            "{flag} takes a number from 1 to {most}, not {value}"
        )),
    }
}

/// Makes the run at `run` from `plan`. Refused where the directory holds anything, the plan names a provider or a bound
/// it can't take, or it names providers beside a production network list.
pub fn make(run: &Run, plan: &Plan) -> Result<(), Failed> {
    check_providers(&plan.providers)?;
    let deadline_ms = bounded(
        "--deadline-ms",
        plan.deadline_ms,
        DEADLINE_MS,
        MAX_DEADLINE_MS,
    )?;
    let max_admission_bytes = bounded(
        "--max-admission-bytes",
        plan.max_admission_bytes,
        ADMISSION_BYTES,
        MAX_ADMISSION_BYTES,
    )?;
    // The providers a plan names are a test run's: never beside a production network list. Checked here, before anything
    // is written.
    if !plan.providers.is_empty()
        && let Some(path) = &plan.networks
        && crate::networks::List::load(path, plan.networks_overlay.as_deref())
            .map_err(|e| e.to_string())?
            .deployment
            != "test"
    {
        return Err("--providers is a test run's: not a production list's".to_owned());
    }
    // Whether any provider may join: the simulated ones, or those the plan names.
    let joins = plan.sim_guests.is_some() || !plan.providers.is_empty();
    if run.dir.exists()
        && std::fs::read_dir(&run.dir)
            .map_err(|e| failed(run.dir.display(), e))?
            .next()
            .is_some()
    {
        return Err(format!("{} is not empty", run.dir.display()));
    }
    for dir in [
        "ca",
        "certs",
        "callers",
        "host",
        "copies",
        "publication",
        "stm",
        "logs",
        "lost",
        "notices",
        "metrics",
    ] {
        std::fs::create_dir_all(run.path(dir)).map_err(|e| failed(dir, e))?;
    }
    private_dir(&run.path("secrets"))?;
    let at = |p: &str| run.path(p).to_string_lossy().into_owned();

    // The CA made for the run.
    let root = ca::authority("standalone root", None)?;
    let intermediate = ca::authority("standalone intermediate", Some(&root))?;
    write(&run.path("ca/root.pem"), root.certificate.pem())?;
    write(
        &run.path("ca/intermediate.pem"),
        intermediate.certificate.pem(),
    )?;
    // Each leaf has the one purpose its verifier holds it to (`B-M-PKI-1`): the transport and the reader host answer as
    // servers, and Core presents itself to the reader host as a client.
    let leaves = [
        ("transport", vec![HOST_NAME], ServerAuth),
        ("core", vec![CORE_NAME], ClientAuth),
        (
            "reader-host",
            vec!["reader-host", "localhost", READER_SUBJECT],
            ServerAuth,
        ),
    ];
    for (name, dns, purpose) in leaves {
        let leaf = ca::leaf(&intermediate, &dns, &[], purpose)?;
        write(
            &run.path(&format!("certs/{name}.pem")),
            ca::chain(&leaf, &intermediate),
        )?;
        write_secret(
            &run.path(&format!("secrets/{name}.key.pem")),
            leaf.key_pem().as_bytes(),
        )?;
    }
    // The launch stub's destination's leaf (`D-M1`), on a run that lets the simulated providers join: the harness serves
    // it on loopback, and the core host's egress verifies it against the run's root, its `egress_roots`.
    if plan.sim_guests.is_some() {
        let leaf = ca::leaf(&intermediate, &[LAUNCH_ORIGIN_HOST], &[], ServerAuth)?;
        write(
            &run.path("certs/launch-origin.pem"),
            ca::chain(&leaf, &intermediate),
        )?;
        write_secret(
            &run.path("secrets/launch-origin.key.pem"),
            leaf.key_pem().as_bytes(),
        )?;
    }
    // The sim chain's ingest leaf (`T-030-02`), on a run with the sim chain: it speaks TLS, as a provider's egress calls it.
    if plan.sim_reader.is_some() {
        let leaf = ca::leaf(
            &intermediate,
            &[SIM_CHAIN_HOST, &sim_chain_name(SIM_NETWORK)],
            &[],
            ServerAuth,
        )?;
        write(
            &run.path("certs/sim-chain.pem"),
            ca::chain(&leaf, &intermediate),
        )?;
        write_secret(
            &run.path("secrets/sim-chain.key.pem"),
            leaf.key_pem().as_bytes(),
        )?;
    }
    // The reader host's leaves a rotation swaps in (`T-030-07` (4)), issued now, since nothing is issued once the run is
    // made: its first leaf kept to swap back, a next one under the same intermediate for the same names, and one for
    // the same names under another root, which Core must refuse. And a caller under that other root, naming the
    // operator's login, which the reader host must refuse on its link.
    for at in ["pem", "key.pem"] {
        let (from, to) = match at {
            "pem" => ("certs/reader-host.pem", "certs/reader-host.first.pem"),
            _ => (
                "secrets/reader-host.key.pem",
                "secrets/reader-host.first.key.pem",
            ),
        };
        let bytes = std::fs::read(run.path(from)).map_err(|e| failed(from, e))?;
        write_secret(&run.path(to), &bytes)?;
    }
    let other_root = ca::authority("standalone other root", None)?;
    let other_intermediate = ca::authority("standalone other intermediate", Some(&other_root))?;
    for (name, issuer) in [
        ("reader-host.next", &intermediate),
        ("reader-host.other-ca", &other_intermediate),
    ] {
        let leaf = ca::leaf(
            issuer,
            &["reader-host", "localhost", READER_SUBJECT],
            &[],
            ServerAuth,
        )?;
        write(
            &run.path(&format!("certs/{name}.pem")),
            ca::chain(&leaf, issuer),
        )?;
        write_secret(
            &run.path(&format!("secrets/{name}.key.pem")),
            leaf.key_pem().as_bytes(),
        )?;
    }
    let stranger = ca::caller(&other_intermediate, CALLERS[0].1)?;
    write(
        &run.path("callers/stranger.pem"),
        ca::chain(&stranger, &other_intermediate),
    )?;
    write_secret(
        &run.path("callers/stranger.key.pem"),
        stranger.key_pem().as_bytes(),
    )?;
    let mut callers = serde_json::Map::new();
    for (known_as, login, _, _) in CALLERS {
        let leaf = ca::caller(&intermediate, login)?;
        let (chain, key) = (
            run.path(&format!("callers/{login}.pem")),
            run.path(&format!("callers/{login}.key.pem")),
        );
        write(&chain, ca::chain(&leaf, &intermediate))?;
        write_secret(&key, leaf.key_pem().as_bytes())?;
        callers.insert(
            known_as.to_owned(),
            json!({ "login": login, "chain": chain, "key": key }),
        );
    }

    // The deployment's keys, each a fresh Ed25519 seed the key store will hold, and the key store's token.
    let mut seeds = serde_json::Map::new();
    for key in KEYS {
        seeds.insert(key.to_owned(), Value::String(base64url(&random::<32>()?)));
    }
    // The key of the commitments to a destination's owner (`REQ-ORD-24`): 32 random bytes in the store beside the others,
    // which the core host reads as it starts. Without it a customer order waits before its last segment. It is no
    // signing key, so it is no part of [`KEYS`] (the run's identity names those's public halves).
    seeds.insert(
        "destination-owner-mac".to_owned(),
        Value::String(base64url(&random::<32>()?)),
    );
    let operator_key = public_key(seeds["operator"].as_str().unwrap_or_default())?;
    let checkpoints_key = public_key(seeds["checkpoints"].as_str().unwrap_or_default())?;
    write_secret(
        &run.path("secrets/seeds.json"),
        Value::Object(seeds).to_string().as_bytes(),
    )?;
    write_secret(
        &run.path("secrets/key-store.token"),
        format!("{}\n", base64url(&random::<24>()?)).as_bytes(),
    )?;
    // The reader host's own token, which the key store makes under this id at each start, confined to the readers'
    // keys (`T-030-07` (1)).
    write_secret(
        &run.path("secrets/reader-host.token"),
        format!("{}\n", base64url(&random::<24>()?)).as_bytes(),
    )?;
    write(&run.path("revoked.json"), "[]")?;
    let key_store = json!({
        "server": "vault",
        "store": { "scheme": "http", "host": "127.0.0.1", "port": plan.ports.key_store },
        "mount": MOUNT,
        "keys": CORE_KEYS,
    });
    let mut reader_key_store = key_store.clone();
    reader_key_store["keys"] = json!(READER_KEYS);
    write(
        &run.path("reader-key-store.json"),
        reader_key_store.to_string(),
    )?;

    // The proxy's settings: this deployment and, for a run that lets providers join (`--sim-guests`, `--providers`), the
    // role their modules run in at the key store, which holds each one's statement key under its own name. Without
    // either, no role or provider: the platform admits no release.
    let (roles, providers) = if joins {
        let simulated = plan
            .sim_guests
            .iter()
            .flat_map(|_| SIM_PROVIDERS.iter().map(|(provider, ..)| *provider));
        (
            json!({ PROVIDER_ROLE: {
                "server": "vault",
                "store": { "scheme": "http", "host": "127.0.0.1", "port": plan.ports.key_store },
                "mount": MOUNT,
                "secrets": PROVIDER_SECRETS,
                "keys": PROVIDER_KEYS,
            } }),
            simulated
                .chain(plan.providers.iter().map(String::as_str))
                .map(|provider| (provider.to_owned(), json!(PROVIDER_ROLE)))
                .collect::<serde_json::Map<_, _>>(),
        )
    } else {
        (json!({}), serde_json::Map::new())
    };
    write(
        &run.path("proxy.json"),
        json!({
            "deployment": { "name": plan.name, "operator_key": operator_key },
            "roles": roles,
            "providers": providers,
        })
        .to_string(),
    )?;
    // The providers' role's token, which the key store makes under this id at each start, confined to the providers'
    // keys and secrets.
    if joins {
        write_secret(
            &run.path("secrets/providers.token"),
            format!("{}\n", base64url(&random::<24>()?)).as_bytes(),
        )?;
    }
    // The simulated providers' keys: an advertising key and a statement key each, as seeds under the run's secrets (the
    // harness signs as the provider with the first; the key store holds the second, which the platform signs the
    // module's results with).
    let mut sim_seeds = serde_json::Map::new();
    if plan.sim_guests.is_some() {
        for (provider, _, _) in SIM_PROVIDERS {
            sim_seeds.insert(
                provider.to_owned(),
                json!({
                    "advertising": base64url(&random::<32>()?),
                    "statement": base64url(&random::<32>()?),
                    // The credential its module's outside part resolves by name (`api-key`) to call its rail.
                    "credential": base64url(&random::<32>()?),
                }),
            );
        }
        write_secret(
            &run.path("secrets/sim-providers.json"),
            Value::Object(sim_seeds.clone()).to_string().as_bytes(),
        )?;
        // Each provider's manifest and its advertising key's file (`PROV-ADMIT` (3)): the run joins them through
        // `join-provider`, as it joins any provider.
        let guests = plan.sim_guests.as_deref().ok_or("the guests")?;
        private_dir(&run.path("secrets/providers"))?;
        std::fs::create_dir_all(run.path("providers")).map_err(|e| failed("providers", e))?;
        for named @ (provider, _, _) in SIM_PROVIDERS {
            let seeds = &sim_seeds[provider];
            let key = run.path(&format!("secrets/providers/{provider}.advertising"));
            write_secret(
                &key,
                seeds["advertising"].as_str().ok_or("a seed")?.as_bytes(),
            )?;
            let statement_key = public_key(seeds["statement"].as_str().ok_or("a seed")?)?;
            write(
                &run.path(&format!("providers/{provider}.json")),
                pretty(&crate::sim_manifests::manifest(
                    named,
                    &statement_key,
                    guests,
                    &key,
                ))?,
            )?;
        }
    }
    // The reader host's readers and the listings of their networks (`T-030-11`): from the network list the run is made
    // with (`--networks FILE`); a run made with no list has no reader. Each reader's statement key's seed is kept for the key store to hold under the readers' path, and the listings are the ones `up`
    // sends Core at the run's first start and the harness asks for.
    let list = match &plan.networks {
        Some(path) => Some(
            crate::networks::List::load(path, plan.networks_overlay.as_deref())
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };
    let mut readers = Vec::new();
    let mut listings = Vec::new();
    let mut reader_seeds = serde_json::Map::new();
    for network in list.iter().flat_map(|l| &l.networks) {
        // The reader's program, by its name: the release's own where it is one of the release's.
        let (program, args) = match network.reader.program.as_str() {
            EVM_READER => (
                plan.bin.join("rutent-evm-reader"),
                network
                    .confirmations
                    .map(|n| vec!["--confirmations".to_owned(), n.to_string()])
                    .unwrap_or_default(),
            ),
            other => {
                return Err(format!(
                    "the network {} runs the reader program {other}, which this run has none of",
                    network.network
                ));
            }
        };
        let seed = base64url(&random::<32>()?);
        let statement_key = public_key(&seed)?;
        reader_seeds.insert(network.reader.name.clone(), json!(seed));
        let identity =
            serde_json::to_value(&network.identity).map_err(|e| failed("an identity", e))?;
        let trust = match &network.trust {
            crate::networks::Trust::LightClient => json!({ "rule": "light_client" }),
            crate::networks::Trust::RpcPool { quorum, endpoints } => {
                json!({ "rule": "rpc_pool", "quorum": quorum, "endpoints": endpoints })
            }
        };
        readers.push(json!({
            "name": network.reader.name,
            "network": network.network,
            "version": network.reader.version,
            "identity": identity,
            "trust": trust,
            "program": program,
            "args": args,
            "statement_key": statement_key,
        }));
        let mut listing = json!({
            "identity": identity,
            "endpoint": { "host_setting": READER_HOST_SETTING, "reader": network.reader.name },
            "reader": {
                "ca": { "algorithm": "sha-256", "value": crate::util::sha256(root.certificate.der()) },
                "subject_name": READER_SUBJECT,
                "statement_key": statement_key,
            },
            "version": network.reader.version,
            "trust": trust,
        });
        // The network's spellings of the route assets, where its list names them: the listing Core makes at the
        // first start carries them, so its reader can match a movement (`T-031-09`).
        if !network.assets.is_empty() {
            listing["assets"] = json!(network.assets);
        }
        listings.push(json!({ "network": network.network, "listing": listing }));
    }
    // The simulated network's reader (`T-030-02`, a test run's alone): the simulated reader in light-client mode, reading
    // the network at the public-looking address the reader host's test-profile dialer maps to the sim chain's peer. It is
    // added after `up` through `add-network` (`PROV-ADMIT` (3)), as any network added after the first start is: the run
    // writes its entry, without a statement key, at `RUN/sim-reader.json`, and configures, seeds and lists nothing of it
    // here.
    let mut host_profile = json!({});
    // The programs a test run runs that aren't release binaries, each by its process, and the addresses its reader
    // host's dialer maps to loopback.
    let mut programs = Vec::new();
    let mut sim_dial = Vec::new();
    if let Some(sim) = &plan.sim_reader {
        programs.push((SIM_CHAIN, sim.chain_program()));
        programs.push((READER_HOST, sim.program.clone()));
        let genesis = format!(
            "0x{}",
            crate::util::sha256(format!("rutent-sim-genesis/{SIM_NETWORK}").as_bytes())
        );
        write(
            &run.path(SIM_READER_ENTRY),
            pretty(&json!({
                "name": SIM_READER,
                "network": SIM_NETWORK,
                "version": "0.1.0",
                "identity": { "kind": "genesis_hash", "hash": genesis },
                "trust": { "rule": "light_client" },
                "program": sim.program,
                "args": ["light-client", "--peer", format!("{SIM_PEER_PUBLIC}:p2p:{SIM_PEER_PORT}")],
                // The ledger's spelling of the reserve's asset, as the sim reader answers it (a light client's: an asset
                // number in decimal, drawn from the asset's name), so Core can ask it about a movement of COP.
                "assets": { "COP": sim_asset_spelling("COP") },
                "light_client": {
                    "ports": [{ "protocol": "p2p", "port": SIM_PEER_PORT }],
                    "max_connections": 2,
                },
            }))?,
        )?;
        // The one address it maps, exactly.
        sim_dial.push(
            json!({ "address": format!("{SIM_PEER_PUBLIC}:{SIM_PEER_PORT}"), "to": sim.chain_peer }),
        );
    }
    // The simulated reader of a local fork of Kreivo (**simulated: trusts one local node, checks no proofs**): its entry,
    // for `add-network` after `up`, which makes it a statement key of this run's alone. `add-network` lists it with the
    // `assets` the run writes into the entry.
    if let Some(sim) = &plan.sim_kreivo {
        if sim
            .program
            .file_name()
            .is_none_or(|f| f != SIM_KREIVO_READER)
        {
            return Err(format!(
                "--sim-kreivo-reader {} is not the {SIM_KREIVO_READER} example",
                sim.program.display()
            ));
        }
        if list.as_ref().is_some_and(|l| l.deployment != "test") {
            return Err("--sim-kreivo-reader is a test run's: not a production list's".to_owned());
        }
        programs.push((READER_HOST, sim.program.clone()));
        write(
            &run.path(SIM_KREIVO_ENTRY),
            pretty(&json!({
                "name": SIM_KREIVO_READER,
                "network": "sim-kreivo",
                "version": "0.1.0",
                "identity": { "kind": "genesis_hash", "hash": KREIVO_GENESIS },
                "trust": { "rule": "light_client" },
                "program": sim.program,
                "args": [],
                "light_client": {
                    "ports": [{ "protocol": "p2p", "port": 8000 }],
                    "max_connections": 2,
                },
                "note": SIMULATED,
            }))?,
        )?;
        sim_dial.push(json!({ "address": SIM_KREIVO_ADDRESS, "to": sim.node }));
    }
    if !programs.is_empty() {
        // The stand-ins, hashed from the files themselves. One that isn't built stops make.
        let mut stand_ins = Vec::new();
        for (process, program) in programs {
            let path = std::fs::canonicalize(&program)
                .map_err(|e| failed(format!("{} (a stand-in, built?)", program.display()), e))?;
            let bytes = std::fs::read(&path).map_err(|e| failed(path.display().to_string(), e))?;
            stand_ins.push(
                json!({ "process": process, "path": path, "sha256": crate::util::sha256(&bytes) }),
            );
        }
        write(
            &run.path(STAND_INS),
            pretty(&json!({ "profile": "test", "stand_ins": stand_ins }))?,
        )?;
        // The one setting every host with a test-only power checks.
        host_profile = json!({ "profile": "test", "sim_dial": sim_dial });
    }
    if !reader_seeds.is_empty() {
        write_secret(
            &run.path("secrets/reader-seeds.json"),
            Value::Object(reader_seeds).to_string().as_bytes(),
        )?;
    }
    // The listings `up` sends Core at the run's first start, one decided `list_public_network` each, exactly the networks the
    // list names (`T-030-11`).
    if !listings.is_empty() {
        write(
            &run.path("networks.json"),
            pretty(&Value::Array(listings.clone()))?,
        )?;
    }
    let mut reader_host = json!({
        "deployment": { "name": plan.name, "operator_key": operator_key },
        "protocol_version": PROTOCOL_VERSION,
        // The task's memory: room for each listed reader at its bound, and the host's own share (`T-030-07` (3));
        // T-030-12's task definition sets the same figures.
        "memory": {
            "task_bytes": READER_HOST_OWN + readers.len().max(1) as u64 * READER_BOUND,
            "host_bytes": READER_HOST_OWN,
        },
        "readers": readers,
        // The intermediates the reader host takes Core's certificate through: the core host's own list (`T-030-23`).
        "operator_ca_intermediates": [intermediate.fingerprint()],
    });
    // A run made from the test list is a test run: its reader host is told, as a sim run's is below, since a production
    // host refuses a chain with no confirmation floor and the test list's chain has none. A production list's run, and
    // one made with no list, names no profile (the default is production).
    if list.as_ref().is_some_and(|l| l.deployment == "test")
        && host_profile.get("profile").is_none()
        && let Some(extra) = host_profile.as_object_mut()
    {
        extra.insert("profile".to_owned(), json!("test"));
    }
    // A test run's profile and its one mapped address (`T-030-02`); a production-profile run has neither.
    if let (Some(config), Some(extra)) = (reader_host.as_object_mut(), host_profile.as_object()) {
        config.extend(extra.clone());
    }
    write(&run.path("reader-host.json"), reader_host.to_string())?;

    let state_machine = match &plan.state_machine {
        StateMachine::Vos {
            serve, host_check, ..
        } => {
            let check = [host_check.to_string_lossy().into_owned()];
            json!({ "served": { "program": serve, "args": served_args(run, &check) } })
        }
        StateMachine::PurposeBuilt => json!({ "purpose_built": { "dir": at("stm") } }),
    };
    // The checkpoint schedule's start, which the settings and the appointed checker's arguments both name.
    let checkpoints_first = rfc3339(now());
    let mut settings = json!({
        // The deployments this one is held apart from (`REQ-PRT-1`, `T-030-09`): none until `hold-apart` names one.
        "deployment": { "name": plan.name, "kind": "development", "apart_from": [] },
        "actors": {
            "core": { "party": "core-party", "acts": "core" },
            "operator": { "party": "operator-party", "acts": "operator" },
        },
        "keys": {
            "store": key_store,
            "token": at("secrets/key-store.token"),
            "operator": "operator",
            "receipts": "receipts",
            "checkpoints": "checkpoints",
            "notices": "notices",
        },
        "log": {
            "name": format!("{}-log", plan.name),
            "store": at("host/log.jsonl"),
            "copy": at("copies/log.jsonl"),
        },
        "evidence": { "dir": at("host/evidence"), "copy": at("copies/evidence") },
        "checkpoints": {
            "store": at("host/checkpoints.jsonl"),
            "copy": at("copies/checkpoints.jsonl"),
            "publication": at("publication"),
            // The run's start: a schedule begun far before it would be caught up 64 checkpoints a tick, each tick
            // long (`F-030`'s notes, `T-030-04`).
            "first": checkpoints_first,
            "every_seconds": CHECKPOINT_EVERY_SECONDS,
        },
        "tick": { "period_ms": 1000, "late_after_periods": 10, "failures_in_a_row": 3 },
        "backup": { "dir": at("backups"), "period_ms": BACKUP_PERIOD_MS },
        "metrics": { "dir": at("metrics") },
        "cold_sweep": { "period_ms": BACKUP_PERIOD_MS },
        "platform": {
            "executables": plan.bin,
            "record": at("platform.record"),
            "deadline_ms": deadline_ms,
            // The most a module's answer may carry, a mebibyte (`T-030-16`, part 4a): the platform's own default passes
            // none.
            "output_limit_bytes": 1_048_576,
            "staging": { "staged": {
                "share_percent": 25, "window_seconds": 3600, "minimum_operations": 20,
            } },
            "proxy": at("proxy.json"),
            "tokens": if joins {
                json!({ PROVIDER_ROLE: at("secrets/providers.token") })
            } else {
                json!({})
            },
            "egress_roots": at("ca/root.pem"),
            // The subtree `--cgroup` names (`T-030-10`), each provider's process bounded under it at the platform's
            // defaults. Without one, "none": F-030's notes hold that as a finding for a test or production deployment.
            "cgroup": match &plan.cgroup {
                Some(root) => json!({ "root": root }),
                None => json!("none"),
            },
        },
        "state_machine": state_machine,
        "operator_ca": {
            "root": at("ca/root.pem"),
            "intermediates": [intermediate.fingerprint()],
        },
        "transport": {
            "listen": run.transport(plan).to_string(),
            "chain": at("certs/transport.pem"),
            "key": at("secrets/transport.key.pem"),
            "revoked": at("revoked.json"),
        },
        "readers": {
            "chain": at("certs/core.pem"),
            "key": at("secrets/core.key.pem"),
            "hosts": { READER_HOST_SETTING: run.reader(plan).to_string() },
        },
        "notices": { "outbox": at("notices/outbox.jsonl") },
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
                { "acts": CALLERS[0].1, "party": CALLERS[0].2, "kind": "person", "roles": [CALLERS[0].3] },
                { "acts": CALLERS[1].1, "party": CALLERS[1].2, "kind": "person", "roles": [CALLERS[1].3] },
                { "acts": CALLERS[2].1, "party": CALLERS[2].2, "kind": "person", "roles": [CALLERS[2].3] },
            ],
            "permissions": [
                { "acts": "core", "permission": "carry_onward" },
                { "acts": "core", "permission": "read_node_record" },
                { "acts": "core", "permission": "read_holding_balance" },
                { "acts": "core", "permission": "repeat_operation" },
                { "acts": CALLERS[0].1, "permission": "grant_read" },
                { "acts": CALLERS[0].1, "permission": "revoke_read" },
                // The operator lists and delists a public network over the transport (`T-030-07`).
                { "acts": CALLERS[0].1, "permission": "change:list_public_network" },
                { "acts": CALLERS[0].1, "permission": "change:delist_public_network" },
                // The operator releases an order held since the state machine's restore (`T-030-06`).
                { "acts": CALLERS[0].1, "permission": "release_held" },
                { "acts": CALLERS[0].1, "permission": "setting:operator_fee" },
                // A provider's release, as the harness brings one (`T-030-09`'s statements of a deployment).
                { "acts": CALLERS[0].1, "permission": "change:admit_release" },
                // The cutover runner's (`T-030-08`): an older protocol version's cutover, and the versions providers
                // advertise.
                { "acts": CALLERS[0].1, "permission": "setting:cutover" },
                { "acts": CALLERS[0].1, "permission": "read_advertised_versions" },
            ],
            "scopes": [],
            "accounts": {},
            "holding_accounts": [],
            "publisher_accounts": [],
        },
        // The release store and its copy, on the core host's volume and off it, and the admission call's bounds
        // (`T-030-16`): the core host's test deployment's.
        "releases": {
            "store": at("host/releases"),
            "copy": at("copies/releases"),
            "max_admission_bytes": max_admission_bytes,
            "admission_read_seconds": 30,
        },
        // The window a price Core quotes from stays in force after its provider's answer (`T-030-16`, part 3): an hour,
        // the `price_refresh` job's own default cadence, which is never shorter.
        "prices": { "validity_seconds": 3_600 },
        // The operator's settings the deployment starts with (`T-030-14`): none here, so the first start sets nothing
        // and the operator sets each one live.
        "first_start": { "by": CALLERS[0].1, "slippage_limits": [], "public_nodes": [] },
    });
    // Where providers join (`T-030-02`): the operator grants a provider, accepts, withdraws and revokes a release and
    // declares one exploited, and sets a tuple's evidence floor. Each simulated provider's publisher has an account at its
    // ledger node, which the register holds from [`register_sim_providers`] on: a register that holds them from the first
    // start has the core host read their balances at every tick, which appends to its log before any provider is
    // admitted, and the restart test holds the log as it was.
    if joins {
        for permission in [
            "change:grant",
            "change:accept_module",
            // After a kill the platform holds a provider's releases until the operator confirms them (`T-013-11`).
            "change:confirm_releases",
            "change:withdraw_release",
            "change:revoke_release",
            "change:declare_exploited",
            "setting:evidence_floor",
            // How often a job runs: the launch stub's test checks its holding account sooner than hourly (`D-M1`).
            "setting:cadence",
        ] {
            settings["registers"]["permissions"]
                .as_array_mut()
                .ok_or("the permissions")?
                .push(json!({ "acts": CALLERS[0].1, "permission": permission }));
        }
        // A run that lets providers join is a test run, which the core host says it runs under.
        settings["platform"]["profile"] = json!("test");
    }
    if plan.sim_guests.is_some() {
        // The launch stub's one destination reaches the harness's server on loopback (`D-M1`): a test profile's name
        // override, refused at start under production.
        settings["platform"]["egress_names"] = json!({
            LAUNCH_ORIGIN_HOST: format!("127.0.0.1:{}", plan.ports.launch_origin()),
        });
        // The simulated reserve's guest reports each movement to the network its ledger is, `{ledger}.chain.example`: the
        // sim chain's TLS ingest, where a run has the sim chain, so the network records it and its reader answers for it.
        if let Some(sim) = &plan.sim_reader {
            settings["platform"]["egress_names"][sim_chain_name(SIM_NETWORK)] =
                json!(sim.chain_ingest().to_string());
        }
    }
    // The simulated reader of Kreivo trusts one node and checks no proofs: a run with it is a test run for Core too,
    // whatever else it has.
    if plan.sim_kreivo.is_some() {
        settings["platform"]["profile"] = json!("test");
    }
    write(&run.path("settings.json"), pretty(&settings)?)?;

    // What the harness is handed: the transport, the callers, process control, and the publication point, a public
    // artefact. Nothing else of the run.
    let harness = json!({
        "transport": {
            "address": run.transport(plan).to_string(),
            "host_name": HOST_NAME,
            "root": at("ca/root.pem"),
            "call": plan.bin.join("rutent-core-call"),
        },
        "callers": callers,
        "control": {
            "program": std::env::current_exe().map_err(|e| failed("the supervisor's path", e))?,
            "run": run.dir,
            "processes": plan.processes(),
        },
        "publication": at("publication"),
        // What the appointed checker is handed to run `audit-check` (`T-033-06`): the log's copy off the core host, the
        // log's public key and name, and the checkpoint schedule: public, and nothing of the run's secrets.
        "checker": {
            "program": plan.bin.join("audit-check"),
            "history": at("copies/log.jsonl"),
            "key": checkpoints_key,
            "log": format!("{}-log", plan.name),
            "first": checkpoints_first,
            "every_seconds": CHECKPOINT_EVERY_SECONDS,
        },
        // The deployment every statement made for it names, and the protocol version in force (`REQ-PRT-1`): public.
        "deployment": { "name": plan.name, "operator_key": operator_key },
        "protocol_version": PROTOCOL_VERSION,
        // The protocol cutover runner, built beside the supervisor (`T-030-08`).
        "cutover": {
            "program": std::env::current_exe()
                .map_err(|e| failed("the supervisor's path", e))?
                .with_file_name("rutent-cutover"),
        },
    });
    // The listing Core is asked for over the transport, on a CI run alone (`T-030-07`).
    let mut harness = harness;
    // The simulated providers' binaries and their seeds' file, and each one's statement key's public half, which its
    // declaration names (`T-030-02`): on a run made with `--sim-guests` alone.
    if let Some(guests) = &plan.sim_guests {
        let mut providers = serde_json::Map::new();
        for (provider, publisher, node) in SIM_PROVIDERS {
            let seed = sim_seeds[provider]["statement"].as_str().ok_or("a seed")?;
            providers.insert(
                provider.to_owned(),
                json!({
                    "publisher": publisher, "node": node, "statement_key": public_key(seed)?,
                    "manifest": at(&format!("providers/{provider}.json")),
                }),
            );
        }
        harness["sim_providers"] = json!({
            "guests": guests,
            "providers": providers,
            // Where the harness serves the launch stub's destination, and the leaf it serves (`D-M1`).
            "launch_origin": {
                "address": format!("127.0.0.1:{}", plan.ports.launch_origin()),
                "host": LAUNCH_ORIGIN_HOST,
                "chain": at("certs/launch-origin.pem"),
                "key": at("secrets/launch-origin.key.pem"),
            },
        });
    }
    write(&run.path("harness.json"), pretty(&harness)?)?;
    write(
        &run.path("run.json"),
        pretty(&serde_json::to_value(plan).map_err(|e| failed("run.json", e))?)?,
    )
}

/// Puts the simulated providers' publishers' accounts in the core host's register (`T-030-02`): the settings the core host
/// reads at its next start. Before a provider joins, a run holds none of them, so the host has no account to read.
///
/// # Errors
///
/// Where the run was made without `--sim-guests`, holds no such settings, or can't write them.
pub fn register_sim_providers(run: &Run) -> Result<(), Failed> {
    // The fixture belongs to the test profile alone: a run made without `--sim-guests` holds no such account.
    if run.plan()?.sim_guests.is_none() {
        return Err(
            "the run was made without --sim-guests: it lets no simulated provider join".to_owned(),
        );
    }
    let path = run.path("settings.json");
    let mut settings: Value =
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(path.display(), e))?)
            .map_err(|e| failed(path.display(), e))?;
    // A reserve's ledger is the operator's public wallet node, as a real route's is where a closing deposit leaves it into a
    // private rail (`REQ-ORD-33`): the operator holds an account at it. Only the exchange's node stays its publisher's private
    // one. The rail the reserves' orders close INTO, their bank side, stays a declared-private outer node.
    settings["registers"]["holding_accounts"] = json!(
        SIM_PROVIDERS
            .iter()
            .filter(|(provider, ..)| !SIM_PRIVATE_LEDGER_PROVIDERS.contains(provider))
            .enumerate()
            .map(|(i, (_, _, node))| json!({
                "node": node,
                "provider": SIM_OPERATOR_WALLET,
                "address": format!("0x{:040x}", 0xc1 + i),
                "asset": "COP",
                "decimals": 2,
            }))
            .collect::<Vec<_>>()
    );
    settings["registers"]["publisher_accounts"] = json!(
        SIM_PROVIDERS
            .iter()
            .filter(|(provider, ..)| SIM_PRIVATE_LEDGER_PROVIDERS.contains(provider))
            .map(|(provider, publisher, node)| json!({
                "node": node, "publisher": publisher, "module": provider, "asset": "COP", "decimals": 2,
            }))
            .collect::<Vec<_>>()
    );
    settings["registers"]["accounts"] = Value::Object(
        SIM_ACCOUNTS
            .iter()
            .map(|(account, party)| ((*account).to_owned(), json!(party)))
            .collect(),
    );
    write(&path, pretty(&settings)?)
}

/// `value` as indented JSON.
fn pretty(value: &Value) -> Result<String, Failed> {
    serde_json::to_string_pretty(value).map_err(|e| failed("JSON", e))
}

/// The public half of the Ed25519 seed `seed` (unpadded base64url), as the contracts write a key.
pub fn public_key(seed: &str) -> Result<String, Failed> {
    let bytes = from_base64url(seed).ok_or("a seed that is not base64url")?;
    let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&bytes)
        .map_err(|_| "a seed that is not 32 bytes".to_owned())?;
    use ring::signature::KeyPair as _;
    Ok(base64url(pair.public_key().as_ref()))
}

fn from_base64url(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::new();
    for chunk in text.as_bytes().chunks(4) {
        let n = chunk.iter().enumerate().try_fold(0u32, |n, (i, c)| {
            Some(n | u32::from(value(*c)?) << (18 - 6 * i))
        })?;
        for i in 0..chunk.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}
