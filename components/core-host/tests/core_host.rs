//! The production assembly's tests (`T-030-01`): the core host started on a deployment of its own, as shipped.

mod support;

use rutent_contracts::core_internal::{Actor, ActorKind, Role};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::router_api::Id;
use rutent_core_authz::engine::{Need, Reply, Said, Source, Sources};
use rutent_core_host::host::StartRefused;
use rutent_core_host::stores::StoreRefused;
use rutent_core_host::{CoreHost, Settings};
use serde_json::json;
use support::Deployment;

fn id(text: &str) -> Id {
    Id::new(text).expect("an identifier")
}

/// The host starts on a fresh deployment: every port opened, Core reopened on an empty log, the platform holding
/// nothing for the operator, and the staging the settings name in force.
// verifies: REQ-OPS-4
#[test]
fn core_host_starts_on_a_fresh_deployment_with_the_settings_staging() {
    let deployment = Deployment::new("fresh");
    let host = CoreHost::start(&deployment.settings()).expect("the host starts");
    assert_eq!(host.deployment().name, "fresh");
    assert!(host.platform_opened().held.is_empty());
    assert!(
        only_the_revocation_list(&host),
        "the log holds the transport's revocation list alone (`T-030-03`)"
    );
    assert_eq!(
        host.staging(),
        rutent_prov::module::lifecycle::Staging::new(25, 3_600, 20),
        "the settings' staging"
    );
    assert_ne!(
        host.staging(),
        rutent_prov::module::lifecycle::Lifecycle::default().staging(),
        "set by the deployment, whatever the default"
    );
}

/// The settings file is refused whole on a field the host doesn't read, at any depth: the top, a port's settings, the
/// staging's, a register's entry. A setting with no value is refused too: nothing has a default, the staging that
/// replaces `Lifecycle::default()` among them; and the example file the crate ships reads.
// verifies: REQ-OPS-4
#[test]
fn core_host_refuses_a_settings_file_with_an_unknown_field() {
    let deployment = Deployment::new("settings");
    let valid = deployment.settings.clone();
    assert!(
        Settings::from_json(&valid.to_string()).is_ok(),
        "the valid file reads"
    );
    let refused = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut settings = valid.clone();
        change(&mut settings);
        Settings::from_json(&settings.to_string()).is_err()
    };
    assert!(refused(&|s| s["seed"] = json!(7)), "a field at the top");
    assert!(
        refused(&|s| s["log"]["fsync"] = json!(false)),
        "a field of the log's"
    );
    assert!(
        refused(&|s| s["platform"]["staging"]["staged"]["shares"] = json!(10)),
        "a field of the staging's"
    );
    assert!(
        refused(&|s| s["registers"]["actors"][0]["login"] = json!("x")),
        "a field of a register's entry"
    );
    assert!(
        refused(&|s| s["state_machine"]["purpose_built"]["replicas"] = json!(3)),
        "a field of the state machine's"
    );
    assert!(
        refused(&|s| {
            s["platform"]
                .as_object_mut()
                .expect("an object")
                .remove("staging");
        }),
        "the staging left out: there is no default"
    );
    // The providers' cgroup (`T-030-10`): required, so a host never runs them unbounded by omission; "none" said
    // explicitly, or a delegated subtree, its bounds defaulting.
    assert!(
        refused(&|s| {
            s["platform"]
                .as_object_mut()
                .expect("an object")
                .remove("cgroup");
        }),
        "the cgroup left out: \"none\" is said, never assumed"
    );
    assert!(
        refused(&|s| s["platform"]["cgroup"] = json!("off")),
        "a word other than none"
    );
    assert!(
        refused(&|s| s["platform"]["cgroup"] = json!({ "root": "/c", "swap": 0 })),
        "a field of the cgroup's"
    );
    assert!(
        refused(&|s| s["platform"]["cgroup"] = json!({ "root": "/c", "pids": 0 })),
        "a bound of zero"
    );
    let mut delegated = valid.clone();
    delegated["platform"]["cgroup"] = json!({ "root": "/c", "memory_bytes": 1024 });
    match Settings::from_json(&delegated.to_string())
        .expect("a delegated subtree reads")
        .platform
        .cgroup
    {
        rutent_core_host::settings::Cgroup::Delegated(d) => {
            let bounds = d.bounds();
            assert_eq!(bounds.memory_bytes, 1024);
            assert_eq!(
                (bounds.cpu_quota_us, bounds.cpu_period_us, bounds.pids),
                (50_000, 100_000, 64),
                "the others default"
            );
        }
        other => panic!("not the delegated subtree: {other:?}"),
    }
    // The host reads its settings from the file, and refuses the file as the parse does.
    let path = deployment.dir.join("unknown.json");
    let mut unknown = valid.clone();
    unknown["readers"]["insecure"] = json!(true);
    std::fs::write(&path, unknown.to_string()).expect("a file");
    assert!(Settings::read(&path).is_err());
    let example = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("settings.example.json"),
    )
    .expect("the example settings");
    Settings::from_json(&example).expect("the example settings read");
}

/// Every identifier Core draws comes from the operating system's generator: 128 bits, hex, after `id-`; never the
/// same twice; two hosts started on the same settings draw different first identifiers, which no seeded source does;
/// and over many draws each of the 128 bits is set about half the time. The settings name no seed to draw from.
// verifies: REQ-CAT-5
#[test]
fn core_host_draws_question_identifiers_from_the_operating_system() {
    let first = Deployment::new("fresh-a");
    let mut second = Deployment::new("fresh-a");
    // The same settings but for the paths: the same deployment's name, actors and registers.
    second.settings["deployment"] = first.settings["deployment"].clone();
    let mut a = CoreHost::start(&first.settings()).expect("the first host starts");
    let mut b = CoreHost::start(&second.settings()).expect("the second host starts");
    assert_ne!(a.fresh_id(), b.fresh_id(), "two hosts draw differently");
    let mut seen = std::collections::BTreeSet::new();
    let mut ones = [0u32; 128];
    const DRAWS: u32 = 2_000;
    for _ in 0..DRAWS {
        let drawn = a.fresh_id();
        let hex = drawn
            .as_str()
            .strip_prefix("id-")
            .expect("an identifier starts id-");
        assert_eq!(hex.len(), 32, "128 bits, in hex: {drawn:?}");
        let value = u128::from_str_radix(hex, 16).expect("hex");
        for (bit, count) in ones.iter_mut().enumerate() {
            *count += u32::from((value >> bit) & 1 == 1);
        }
        assert!(seen.insert(drawn.as_str().to_owned()), "never drawn twice");
    }
    for (bit, count) in ones.iter().enumerate() {
        assert!(
            (DRAWS * 2 / 5..=DRAWS * 3 / 5).contains(count),
            "bit {bit} was set {count} times in {DRAWS}"
        );
    }
    let mut seeded = first.settings.clone();
    seeded["seed"] = json!(42);
    assert!(
        Settings::from_json(&seeded.to_string()).is_err(),
        "no seed is read"
    );
}

/// A second core host started on the same log is refused at start-up by the log's store's lock, before it opens
/// anything else; the first goes on, and once it stops a host starts on the log again.
// verifies: INV-8
#[test]
fn second_core_host_on_the_same_log_is_refused_at_start_up() {
    let deployment = Deployment::new("twice");
    let settings = deployment.settings();
    let first = CoreHost::start(&settings).expect("the first host starts");
    match CoreHost::start(&settings) {
        Err(StartRefused::Store(StoreRefused::LogStore(_))) => {}
        Err(other) => panic!("refused, but not at the log's lock: {other:?}"),
        Ok(_) => panic!("a second host started on the same log"),
    }
    // The second host left the first's log as it was.
    assert!(only_the_revocation_list(&first));
    drop(first);
    CoreHost::start(&settings).expect("a host starts once the first has stopped");
}

/// A statement Core took, kept in the evidence store with its stated entry in the log, at the given time.
fn statement(host: &CoreHost, made_at: &str) -> Vec<u8> {
    json!({
        "deployment": host.deployment(),
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": rutent_contracts::provider_role::RESULT_SHAPE,
        "maker": "provider-a",
        "made_at": made_at,
        "signature": {
            "scheme": "ed25519",
            "key": host.deployment().operator_key,
            "value": "A".repeat(86),
        },
        "statement": { "kind": "holding_balance" },
    })
    .to_string()
    .into_bytes()
}

fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    rutent_prov::catalogue::Instant(secs)
        .rfc3339()
        .expect("a time")
}

/// R-DIGEST's condition (`F-025`): in production, `Source::Kept` is answered by Core's own sources from the log's
/// stated entries. A commitment a stated entry holds is kept; one the log never stated is not, though the bytes behind
/// it be in the evidence store; and a digest neither holds is not. So a stuck decision naming a digest the log lacks
/// gets no yes from its source, and policy refuses it, failing closed.
// verifies: REQ-AUZ-5, INV-4
#[test]
fn core_host_answers_source_kept_from_the_logs_stated_entries_and_a_digest_it_lacks_fails_closed() {
    let deployment = Deployment::new("kept");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let provider = Actor {
        party: id("provider-party"),
        acts: id("provider-a"),
        role: Role::Provider,
        kind: ActorKind::Component,
    };
    let at = now();
    let bytes = statement(&host, &at);
    let stated = host.keep_statement(&bytes).expect("the statement is kept");
    host.state_kept(&bytes, &stated, &provider)
        .expect("and stated in the log");
    // The same bytes kept again under a commitment of their own, with no stated entry naming it.
    let unstated = host.keep_statement(&bytes).expect("kept again");
    assert_ne!(unstated, stated, "each keeping is salted afresh");
    let lacking: Digest = serde_json::from_value(json!({
        "algorithm": "sha-256",
        "value": "0".repeat(64),
    }))
    .expect("a digest");
    let order = id("order-1");
    let mut sources = host.sources();
    let mut kept = |commitment: &Digest| {
        sources.supply(&Need {
            input: order.clone(),
            from: Source::Kept(commitment.clone()),
        })
    };
    assert_eq!(kept(&stated), Reply::Given(Said::Yes), "stated in the log");
    // A no, not an unreachable source: the engine takes an unreachable input as not known, not as a refusal.
    assert_eq!(
        kept(&unstated),
        Reply::Given(Said::No),
        "kept, never stated"
    );
    assert_eq!(kept(&lacking), Reply::Given(Said::No), "neither");
}

/// A secret's file, the key store's token or a role's vault token, is refused where its group or others may read or
/// write it, and read where only its owner may; a host whose key store token others may read doesn't start. The keys
/// themselves are in the key store, never in a file (`T-030-05`).
// verifies: REQ-OPS-4
#[test]
fn core_host_refuses_a_key_or_token_file_others_can_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let deployment = Deployment::new("secrets");
    let store_token = deployment.dir.join("key-store.token");
    rutent_core_host::keys::read_secret(&store_token).expect("the owner's alone");
    let token = deployment.dir.join("role.token");
    std::fs::write(&token, "a-token\n").expect("a token file");
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).expect("its mode");
    rutent_core_host::keys::read_secret(&token).expect("the owner's alone");
    for mode in [0o640, 0o604, 0o620] {
        for path in [&store_token, &token] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("a mode");
            assert!(
                rutent_core_host::keys::read_secret(path).is_err(),
                "{} at {mode:o}",
                path.display()
            );
        }
        assert!(
            matches!(
                CoreHost::start(&deployment.settings()),
                Err(StartRefused::Key(_))
            ),
            "the key store's token at {mode:o}"
        );
    }
}

/// The core host's settings name a key per purpose, and one key for two is refused at start-up: one name given for
/// two purposes, or two names the key store holds the same key under.
// verifies: REQ-AUD-9
#[test]
fn core_host_refuses_one_key_for_two_purposes() {
    let mut deployment = Deployment::new("keys");
    deployment.settings["keys"]["receipts"] = deployment.settings["keys"]["operator"].clone();
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::KeyAcrossPurposes) => {}
        other => panic!("not refused as one key for two purposes: {:?}", other.err()),
    }
    deployment.settings["keys"]["receipts"] = json!("receipts");
    let receipts = deployment.seeds["receipts"].clone();
    deployment.keys.set("keys", "checkpoints", &receipts);
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::KeyAcrossPurposes) => {}
        other => panic!("not refused as one key under two names: {:?}", other.err()),
    }
}

/// The core host refuses to start as another deployment it is held apart from (`REQ-PRT-1`, `T-030-09`): under that
/// deployment's name, before any key is read, since the key store's bucket is under the name; or with one of that
/// deployment's keys, whatever its name for it. Apart from a deployment whose name and keys are its own, it starts.
// verifies: REQ-PRT-1
#[test]
fn core_host_refuses_another_deployments_identity_or_keys() {
    let mut deployment = Deployment::new("apart");
    let own = deployment.settings["deployment"]["name"].clone();
    deployment.settings["deployment"]["apart_from"] = json!([{ "name": own, "keys": [] }]);
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::AnotherDeployment(why)) => assert!(why.contains("name"), "{why}"),
        other => panic!("started under another deployment's name: {:?}", other.err()),
    }
    let shared = support::public_of_seed(&deployment.seeds["receipts"]);
    deployment.settings["deployment"]["apart_from"] = json!([{
        "name": "rutent-production",
        "keys": [support::public_of_seed(&support::fresh_seed()), shared],
    }]);
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::AnotherDeployment(why)) => {
            assert!(why.contains("rutent-production"), "{why}");
        }
        other => panic!("started with another deployment's key: {:?}", other.err()),
    }
    deployment.settings["deployment"]["apart_from"] = json!([{
        "name": "rutent-production",
        "keys": [support::public_of_seed(&support::fresh_seed())],
    }]);
    CoreHost::start(&deployment.settings())
        .expect("apart from a deployment of its own name and keys");
}

/// The credential proxy's settings name the deployment the core host runs, or it refuses to start: a proxy set up for
/// another deployment would sign that deployment's statements here (`REQ-PRT-1`, `T-030-09`).
// verifies: REQ-PRT-1
#[test]
fn core_host_refuses_a_proxy_set_up_for_another_deployment() {
    let deployment = Deployment::new("proxy-apart");
    let path = deployment.dir.join("proxy.json");
    let mut proxy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    proxy["deployment"]["name"] = json!("rutent-production");
    std::fs::write(&path, proxy.to_string()).unwrap();
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::Platform(why)) => {
            assert!(format!("{why:?}").contains("another deployment"), "{why:?}");
        }
        other => panic!("started with another deployment's proxy: {:?}", other.err()),
    }
}

/// A public node's holding account names its address on its network in the canonical form, or the core host refuses to
/// start (`T-031-09`; the milestone reviewer, 2026-12-03): Core names that address to the network's reader, which
/// answers EVM addresses in lower case, so a register naming none, one with whitespace around it, or one in its
/// checksum's mixed case stops the host before anything opens, as does one address named for two nodes, since an
/// address is held once across the public list; and a holding account with no address doesn't read.
// verifies: REQ-CAT-23
#[test]
fn a_holding_account_without_a_canonical_address_stops_the_core_host_at_start_up() {
    let account = |address: Option<&str>| {
        let mut account = json!({ "node": "polygon", "provider": "operator-wallet", "asset": "USDC", "decimals": 6 });
        if let Some(address) = address {
            account["address"] = json!(address);
        }
        account
    };
    for address in [
        Some(""),
        Some(" 0x52908400098527886e0f7030069857d2e4169ee7"),
        Some("0x52908400098527886E0F7030069857D2E4169EE7"),
        Some("0X52908400098527886e0f7030069857d2e4169ee7"),
        Some("0x5290840009852788"),
    ] {
        let mut deployment = Deployment::new("holding-address");
        deployment.settings["registers"]["holding_accounts"] = json!([account(address)]);
        match CoreHost::start(&deployment.settings()) {
            Err(StartRefused::Registers(refused)) => {
                assert!(
                    refused.0.contains("canonical form"),
                    "{address:?}: {refused:?}"
                );
            }
            other => panic!("{address:?}: not refused at start-up: {:?}", other.err()),
        }
    }
    // Two nodes naming one address: the second would get no holding account, so the register is refused.
    let mut deployment = Deployment::new("holding-address-twice");
    let mut second = account(Some("0x52908400098527886e0f7030069857d2e4169ee7"));
    second["node"] = json!("base");
    deployment.settings["registers"]["holding_accounts"] = json!([
        account(Some("0x52908400098527886e0f7030069857d2e4169ee7")),
        second
    ]);
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::Registers(refused)) => {
            assert!(refused.0.contains("name one address"), "{refused:?}");
        }
        other => panic!(
            "one address for two nodes not refused at start-up: {:?}",
            other.err()
        ),
    }
    // Without the field at all, the settings themselves don't read.
    let mut deployment = Deployment::new("holding-address-missing");
    deployment.settings["registers"]["holding_accounts"] = json!([account(None)]);
    let path = deployment.dir.join("settings.json");
    std::fs::write(&path, deployment.settings.to_string()).expect("the settings file");
    assert!(
        Settings::read(&path).is_err(),
        "a holding account without its address"
    );
}

/// The settings' checkpoint schedule, starting two hours before now, so a tick has a few ticks of it due.
fn recent_checkpoints(deployment: &mut Deployment) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    deployment.settings["checkpoints"]["first"] = json!(
        rutent_prov::catalogue::Instant(secs / 3600 * 3600 - 7200)
            .rfc3339()
            .expect("a time")
    );
}

/// The core host is the caller of Core's schedule (`T-020-48`): a tick runs every job due over the host's ports, the
/// checkpointer's among them, which stores each due checkpoint in the checkpoint store the settings name and publishes
/// it (`T-030-05`); once published, none is pending. The timer that calls it is `T-030-04`'s.
// verifies: REQ-AUD-14
#[test]
fn core_host_runs_cores_schedule_over_its_ports() {
    let mut deployment = Deployment::new("tick");
    recent_checkpoints(&mut deployment);
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let round = host.tick();
    assert!(
        round.did(rutent_core_orch::schedule::Job::Run),
        "Core's run: {:?}",
        round.ran
    );
    let Some(Ok(published)) = round.checkpoints else {
        panic!("the checkpoints ran: {:?}", round.checkpoints);
    };
    assert!(
        published >= 2,
        "the checkpoints due are published: {published}"
    );
    assert_eq!(host.checkpoints_pending(), 0);
    let kept =
        std::fs::read_to_string(deployment.dir.join("host/checkpoints.jsonl")).expect("the store");
    assert!(
        kept.lines().count() > published,
        "each, and the acknowledgement: {kept}"
    );
    // The next tick hands none out again: each was acknowledged.
    let _ = host.tick();
    assert_eq!(host.checkpoints_pending(), 0, "none pending");
    assert_eq!(host.feed_stalled(), None, "the state machine's feed runs");
}

/// The core host stopped and started again on its disk reopens Core from the log alone: what the log held is held, a
/// statement it stated is still kept by Core's own sources, the checkpointer reads its store back against the log, and
/// the state machine is fed what the log holds.
// verifies: NFR-6
#[test]
fn core_host_started_again_reopens_core_from_its_log() {
    let mut deployment = Deployment::new("again");
    recent_checkpoints(&mut deployment);
    let settings = deployment.settings();
    let provider = Actor {
        party: id("provider-party"),
        acts: id("provider-a"),
        role: Role::Provider,
        kind: ActorKind::Component,
    };
    let stated = {
        let mut host = CoreHost::start(&settings).expect("the host starts");
        let bytes = statement(&host, &now());
        let stated = host.keep_statement(&bytes).expect("kept");
        host.state_kept(&bytes, &stated, &provider).expect("stated");
        let _ = host.tick();
        stated
    };
    let mut host = CoreHost::start(&settings).expect("the host starts again");
    // The revocation list recorded at the first start, unchanged since, and the statement.
    assert_eq!(host.log().entries().len(), 2);
    // The checkpoints the first host published are acknowledged in the store: none is handed out again.
    let published = host.publication().checkpoints().len();
    assert!(published >= 2, "{published}");
    let _ = host.tick();
    assert_eq!(host.checkpoints_pending(), 0);
    assert!(host.publication().checkpoints().len() >= published);
    assert_eq!(host.inputs_fed(), 0, "the log holds no input to feed");
    let mut sources = host.sources();
    assert_eq!(
        sources.supply(&Need {
            input: id("order-1"),
            from: Source::Kept(stated),
        }),
        Reply::Given(Said::Yes)
    );
}

/// Whether the log holds one entry, the transport's revocation list as a fresh host records it at start: empty, naming
/// no login (`T-030-03`).
fn only_the_revocation_list(host: &CoreHost) -> bool {
    use rutent_contracts::core_internal::{Entry, What};
    matches!(
        host.log().entries(),
        [(_, Entry::Verified(v))] if matches!(&v.what,
            What::Revocations { added, removed, .. } if added.is_empty() && removed.is_empty())
    )
}

/// The core host refuses to start on settings that would fail open, as `check` refuses them (`P-M1`, `C-M5`): nothing
/// is touched first, so no key is read and no store opened.
// verifies: REQ-PRT-1
#[test]
fn core_host_refuses_to_start_on_settings_that_fail_open() {
    let mut deployment = Deployment::new("fails-open");
    deployment.settings["deployment"]["kind"] = json!("production");
    deployment.settings["deployment"]["apart_from"] =
        json!([{ "name": "rutent-other", "keys": [] }]);
    // Production, with its providers in no cgroup.
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::FailsOpen(why)) => assert!(why.contains("cgroup"), "{why}"),
        other => panic!(
            "started a production host with no cgroup: {:?}",
            other.err()
        ),
    }
    // A test deployment that names none to keep apart from.
    deployment.settings["deployment"]["kind"] = json!("test");
    deployment.settings["deployment"]["apart_from"] = json!([]);
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::FailsOpen(why)) => assert!(why.contains("apart_from"), "{why}"),
        other => panic!("started a test host apart from none: {:?}", other.err()),
    }
}

/// A production deployment's proxy settings name no state directory (`T-032-05` (d)): it seeds the simulated providers'
/// state under the journal, and files on a production host could seed a real provider's. Any other deployment may.
// verifies: REQ-PRT-1
#[test]
fn production_refuses_a_proxy_state_directory() {
    use rutent_contracts::provider_role::{Deployment as Named, PublicKey, VERSION};
    use rutent_core_host::{platform, settings::Kind};
    use rutent_prov::module::types::Envelope;

    let deployment = Deployment::new("proxy-state");
    let settings = deployment.settings();
    let name = deployment.settings["deployment"]["name"].clone();
    let operator_key = support::public_of_seed(&deployment.seeds["operator"]);
    std::fs::create_dir_all(deployment.dir.join("seed")).expect("the seed directory");
    let proxy = deployment.dir.join("proxy.json");
    std::fs::write(
        &proxy,
        json!({
            "deployment": { "name": name, "operator_key": operator_key },
            "roles": {},
            "providers": {},
            "state": { "dir": deployment.dir.join("seed") },
        })
        .to_string(),
    )
    .expect("the proxy's settings");
    let envelope = Envelope {
        deployment: Named {
            name: name.as_str().unwrap().to_owned(),
            operator_key: PublicKey::new(operator_key).expect("a key"),
        },
        protocol_version: VERSION.to_owned(),
    };
    match platform::world(&settings.platform, Kind::Production, &envelope) {
        Err(why) => assert!(why.0.contains("name no state directory"), "{why:?}"),
        Ok(_) => panic!("a production deployment took a proxy state directory"),
    }
    // A test or development deployment's proxy may seed the simulated providers.
    for kind in [Kind::Test, Kind::Development] {
        if let Err(why) = platform::world(&settings.platform, kind, &envelope) {
            assert!(
                !why.0.contains("name no state directory"),
                "{kind:?}: {why:?}"
            );
        }
    }
}
