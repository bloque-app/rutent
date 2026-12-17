//! The standalone deployment's supervisor (`T-030-02`, `REQ-OPS-4`): the release binaries as separate processes on
//! one host, under a CA made for the run, with nothing that integrates with rutent present.
//!
//! A run is a directory ([`run`]). `make` writes it: the CA and every certificate, the core host's settings, the
//! reader host's configuration, the deployment's keys and the harness's file ([`make`]). `up` starts the key store,
//! the core host and the reader host, each ready before the next ([`up`]). The harness then kills and restarts any of
//! them through this crate's command line, loses the core host's volume, restores it from its copies, and stops the
//! run (`down`).
//!
//! The state machine's cluster directory (`RUN/stm`) is never cleared: a core host started again reattaches its
//! served state machine to the cluster there (the milestone reviewer's ruling of 2026-12-03).

pub mod ca;
/// The confirmation floors and the one reading of a depth, the reader host's own file (it has one copy): this crate links
/// no crate of rutent's, so it includes the file.
#[path = "../../../components/reader-host/src/confirmations.rs"]
pub mod confirmations;
pub mod keystore;
pub mod make;
pub mod network_add;
pub mod networks;
pub mod probe;
pub mod process;
pub mod provider;
pub mod run;
pub mod sim_manifests;
pub mod util;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::process::{Managed, Ready};
use crate::run::{
    CORE_HOST, CORE_NAME, KEY_STORE, Plan, READER_HOST, Run, SIM_CHAIN, StateMachine,
};
use crate::util::{Failed, failed, sha256};

/// How long the core host may take to start: on VOS, its first start creates three replicas and the program.
const CORE_HOST_WITHIN: Duration = Duration::from_secs(300);

/// The core host as the supervisor starts it: `rutent-core-host RUN/settings.json`, ready once its transport listens.
/// On VOS its served state machine finds the node, the agent and the program through its environment.
fn core_host(run: &Run, plan: &Plan) -> Managed {
    let env = core_host_environment(plan);
    Managed {
        name: CORE_HOST,
        program: plan.bin.join("rutent-core-host"),
        args: vec![run.path("settings.json").into()],
        env,
        ready: Ready::Says("the transport listens on"),
        within: CORE_HOST_WITHIN,
    }
}

/// The environment the core host, and its restore of the state machine, find the VOS node, the agent and the program
/// in: none for the purpose-built store.
fn core_host_environment(plan: &Plan) -> Vec<(&'static str, OsString)> {
    match &plan.state_machine {
        StateMachine::Vos {
            vos_bin,
            agent_elf,
            program_elf,
            ..
        } => vec![
            ("VOS_BIN", vos_bin.into()),
            ("VOS_AGENT_ELF", agent_elf.into()),
            ("STM_PROGRAM_ELF", program_elf.into()),
        ],
        StateMachine::PurposeBuilt => Vec::new(),
    }
}

/// The reader host as the supervisor starts it, ready once its link listens. Its key store's token is its own, which
/// reads the readers' keys alone (`T-030-07` (1), [`keystore::READER_POLICY`]), delivered in its environment, as the
/// binary takes it.
fn reader_host(run: &Run, plan: &Plan) -> Result<Managed, Failed> {
    let token = keystore::reader_token(run)?;
    let flag = |name: &str, value: OsString| [OsString::from(name), value];
    let mut args = vec![run.path("reader-host.json").into_os_string()];
    for pair in [
        flag("--listen", run.reader(plan).to_string().into()),
        flag("--operator-ca", run.path("ca/root.pem").into()),
        flag("--cert", run.path("certs/reader-host.pem").into()),
        flag("--key", run.path("secrets/reader-host.key.pem").into()),
        flag("--core-name", CORE_NAME.into()),
        flag("--rpc-roots", run.path("ca/root.pem").into()),
        flag("--key-store", run.path("reader-key-store.json").into()),
    ] {
        args.extend(pair);
    }
    // The deployment's test reads each link's line (`T-030-07` (2)); the host logs them only when asked.
    args.push("--log-links".into());
    Ok(Managed {
        name: READER_HOST,
        program: plan.bin.join("rutent-reader-host"),
        args,
        env: vec![("RUTENT_READER_KEY_STORE_TOKEN", token.into())],
        ready: Ready::Listens(run.reader(plan)),
        within: Duration::from_secs(60),
    })
}

/// The sim chain as the supervisor starts it, ready once its peer endpoint listens: one simulated public network, which
/// alone keeps the network's record (`T-030-02`, a test run's alone).
fn sim_chain(run: &Run, plan: &Plan) -> Result<Managed, Failed> {
    let sim = plan
        .sim_reader
        .as_ref()
        .ok_or_else(|| "the run was made without --sim-reader: it has no sim chain".to_owned())?;
    // `sim_chain` and `sim_reader` are `rutent-scenarios`' two examples, built side by side: the chain is found beside
    // the reader's own program.
    let program = sim.chain_program();
    if !program.is_file() {
        return Err(format!(
            "{} isn't built: build rutent-scenarios' `sim_chain` example beside `sim_reader` ({})",
            program.display(),
            sim.program.display()
        ));
    }
    Ok(Managed {
        name: SIM_CHAIN,
        program,
        args: vec![
            "--network".into(),
            crate::make::SIM_NETWORK.into(),
            "--peer".into(),
            sim.chain_peer.to_string().into(),
            "--ingest".into(),
            sim.chain_ingest().to_string().into(),
            // Its ingest speaks TLS on the run's leaf for it, as a provider's egress calls it.
            "--tls-cert".into(),
            run.path("certs/sim-chain.pem").into(),
            "--tls-key".into(),
            run.path("secrets/sim-chain.key.pem").into(),
        ],
        env: Vec::new(),
        ready: Ready::Listens(sim.chain_peer),
        within: Duration::from_secs(30),
    })
}

/// A production-profile run (one made without `--sim-reader`) refuses any stand-ins manifest, whoever put it there (the
/// engineer's ruling of 2026-12-08): it runs release binaries alone.
pub(crate) fn no_stand_ins(run: &Run, plan: &Plan) -> Result<(), Failed> {
    let manifest = run.path(crate::make::STAND_INS);
    if plan.sim_reader.is_none() && manifest.exists() {
        return Err(format!(
            "a production-profile run refuses any stand-ins manifest, and {} is in it: only a run made with --sim-reader \
             has one",
            manifest.display()
        ));
    }
    Ok(())
}

/// Starts process `name`, and waits until it is ready.
pub fn start(run: &Run, name: &str) -> Result<(), Failed> {
    let plan = run.plan()?;
    no_stand_ins(run, &plan)?;
    match name {
        KEY_STORE => keystore::start(run, &plan),
        CORE_HOST => process::start(run, &core_host(run, &plan)).map(drop),
        READER_HOST => process::start(run, &reader_host(run, &plan)?).map(drop),
        SIM_CHAIN => process::start(run, &sim_chain(run, &plan)?).map(drop),
        other => Err(format!("no process {other}")),
    }
}

/// Whether process `name` runs.
pub fn runs(run: &Run, name: &str) -> Result<bool, Failed> {
    Ok(match name {
        KEY_STORE => keystore::running(&run.plan()?),
        CORE_HOST | READER_HOST | SIM_CHAIN => process::running(run, name).is_some(),
        other => return Err(format!("no process {other}")),
    })
}

/// Starts every process not running, in order: the key store, the core host, the reader host.
pub fn up(run: &Run) -> Result<(), Failed> {
    let plan = run.plan()?;
    no_stand_ins(run, &plan)?;
    for name in plan.processes() {
        if !runs(run, name)? {
            start(run, name)?;
        }
    }
    list_networks(run)
}

/// What marks a run whose networks were listed.
const LISTED: &str = "networks.listed";

/// At a run's first start, lists each network of the list it was made with (`--networks`, `T-030-11`) by the operator's
/// `list_public_network` through Core's transport, one decided listing each, and marks the run listed: after that
/// nothing is sent, the log holds the listings and the core host rebuilds them (`T-020-60`). A run made with no list sends
/// none, and a list that is a template (a `TBD` still to be written) lists nothing and refuses.
///
/// # Errors
///
/// A template list, or a call Core didn't carry out: the run isn't marked, and the next `up` tries again.
pub fn list_networks(run: &Run) -> Result<(), Failed> {
    let plan = run.plan()?;
    let Some(path) = &plan.networks else {
        return Ok(());
    };
    if run.path(LISTED).exists() {
        return Ok(());
    }
    networks::List::load(path, plan.networks_overlay.as_deref())
        .and_then(|list| list.resolved().map(|_| ()))
        .map_err(|e| e.to_string())?;
    let listings: Vec<Value> = serde_json::from_slice(
        &std::fs::read(run.path("networks.json")).map_err(|e| failed("networks.json", e))?,
    )
    .map_err(|e| failed("networks.json", e))?;
    let mut told = Vec::new();
    for listing in &listings {
        let body = json!({ "role": "operator", "network": listing });
        let (answered, answer, said) = operator_call(run, &plan, "list_public_network", &body)?;
        if !answered || answer.get("done").is_none() {
            return Err(format!(
                "the listing of {} wasn't carried out: {answer} {said}",
                listing["network"],
            ));
        }
        told.push(json!({ "network": listing["network"], "done": answer["done"] }));
    }
    // What Core told of each listing, as the run's record of its first start: a network whose reader fails its start-up
    // check is told `not_started`, and stays unlisted as started (`DEC-28`).
    crate::util::write(
        &run.path(LISTED),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&told).map_err(|e| failed(LISTED, e))?
        ),
    )
}

/// The operator's call `call` with `body` through Core's transport, by the release `rutent-core-call` as the run's
/// operator login, the body on its standard input (a release's binaries are past what one argument may hold): whether
/// Core answered (status 200), the answer's body (null where there was none), and what the client said on its standard
/// error.
///
/// # Errors
///
/// Where the client can't be run.
pub fn operator_call(
    run: &Run,
    plan: &Plan,
    call: &str,
    body: &Value,
) -> Result<(bool, Value, String), Failed> {
    use std::io::Write as _;
    let caller = |name: &str| run.path(&format!("callers/{name}"));
    let mut child = std::process::Command::new(plan.bin.join("rutent-core-call"))
        .arg("--root")
        .arg(run.path("ca/root.pem"))
        .arg("--chain")
        .arg(caller("operator-login.pem"))
        .arg("--key")
        .arg(caller("operator-login.key.pem"))
        .args(["--host", crate::run::HOST_NAME, "--at"])
        .arg(run.transport(plan).to_string())
        .args([call, "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| failed("rutent-core-call", e))?;
    let written = child
        .stdin
        .take()
        .ok_or("rutent-core-call's standard input")?
        .write_all(body.to_string().as_bytes());
    let out = child
        .wait_with_output()
        .map_err(|e| failed("rutent-core-call", e))?;
    // A client that ended before reading its whole body closed the pipe: what it said and how it ended are the error,
    // not the pipe.
    match written {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
            return Err(failed("rutent-core-call's standard input", e));
        }
        _ => {}
    }
    let mut said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    if !out.status.success() {
        said = format!("rutent-core-call ended {}: {said}", out.status);
    }
    Ok((
        out.status.success(),
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        said,
    ))
}

/// A step of [`join_provider`], in its order: where a join stopped part-way is finished from (`--from`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum JoinStep {
    /// `grant`.
    Grant,
    /// `advertise`.
    Advertise,
    /// Each evidence floor's `set_setting`.
    Floors,
    /// `admit_release`.
    Admit,
    /// `change_release` (accept).
    Accept,
}

impl JoinStep {
    /// The step `name` names on the command line: `grant`, `advertise`, `floors`, `admit` or `accept`.
    pub fn named(name: &str) -> Option<JoinStep> {
        Some(match name {
            "grant" => JoinStep::Grant,
            "advertise" => JoinStep::Advertise,
            "floors" => JoinStep::Floors,
            "admit" => JoinStep::Admit,
            "accept" => JoinStep::Accept,
            _ => return None,
        })
    }

    /// Its name, as each line of a join's output and a failure name it.
    pub fn name(self) -> &'static str {
        match self {
            JoinStep::Grant => "grant",
            JoinStep::Advertise => "advertise",
            JoinStep::Floors => "floors",
            JoinStep::Admit => "admit",
            JoinStep::Accept => "accept",
        }
    }
}

/// Joins the provider `manifest` names to the run (`PROV-ADMIT` (2)), through Core's transport as the operator, as the
/// harness's `sim.rs` joined a simulated provider but for any provider: its statements signed with its advertising key
/// ([`provider`]); it granted, under the manifest's terms; its advertisement taken, made after the grant's effect; the
/// evidence floor set on each tuple the manifest names; its release admitted; and that release accepted under its
/// statement key. Each step's answer is handed to `told` as Core gives it, before the next step is sent, so a join that
/// stops part-way has said what is already in force.
///
/// It starts at `from`: a join stopped part-way is finished by running it again from the step that failed (`--from`),
/// as Core refuses a second grant or a second admission of one version. Nothing tracks where a join stopped: the
/// operator says where to start.
///
/// The run's settings must let the operator grant, accept a module and set an evidence floor (`make --sim-guests`'s), and
/// hold the provider's publisher's account at each private node it declares (as `register-sim-providers` does for the
/// simulated providers), for its tuples to enter the catalogue.
///
/// # Errors
///
/// Where the manifest or its key can't be read, or Core didn't carry out a step: the step, and Core's answer or the
/// client's own error.
pub fn join_provider(
    run: &Run,
    manifest: &Path,
    from: JoinStep,
    mut told: impl FnMut(JoinStep, &Value),
) -> Result<(), Failed> {
    use provider::Body;
    let plan = run.plan()?;
    let manifest = provider::Manifest::read(manifest)?;
    let key = manifest.advertising_key()?;
    let context = provider::Context::read(&run.path("harness.json"))?;
    // What carried out means, by step: an object (the effect and its result) for each call but the acceptance, which
    // answers the change's text.
    let done = |step: JoinStep, call: &str, body: &Value| -> Result<Value, Failed> {
        let (answered, answer, said) = operator_call(run, &plan, call, body).map_err(|e| {
            format!(
                "{}'s join stopped at {} ({call}): {e}",
                manifest.provider,
                step.name()
            )
        })?;
        let carried_out = match step {
            JoinStep::Accept => answer["done"].as_str().is_some_and(|d| !d.is_empty()),
            _ => answer["done"].is_object(),
        };
        if !answered || !carried_out {
            return Err(format!(
                "{}'s join stopped at {} ({call}): {answer} {said}",
                manifest.provider,
                step.name()
            ));
        }
        Ok(answer)
    };
    // A body that can't be made (a binary that can't be read) stops the join at its step, as Core's refusal does.
    let body = |step: JoinStep, which: Body| {
        provider::body(which, &manifest, &context, &key, which.ahead()).map_err(|e| {
            format!(
                "{}'s join stopped at {}: {e}",
                manifest.provider,
                step.name()
            )
        })
    };
    if from <= JoinStep::Grant {
        let answer = done(
            JoinStep::Grant,
            "grant",
            &body(JoinStep::Grant, Body::Grant)?,
        )?;
        told(JoinStep::Grant, &answer);
        // A provider's first advertisement is accepted only made after its grant's effect, dated at the next whole
        // second.
        std::thread::sleep(Duration::from_millis(1_100));
    }
    if from <= JoinStep::Advertise {
        let answer = done(
            JoinStep::Advertise,
            "advertise",
            &body(JoinStep::Advertise, Body::Advertise)?,
        )?;
        told(JoinStep::Advertise, &answer);
    }
    if from <= JoinStep::Floors {
        for floor in &manifest.evidence_floors {
            let mut setting = floor.clone();
            setting["setting"] = json!("evidence_floor");
            let answer = done(
                JoinStep::Floors,
                "set_setting",
                &json!({ "role": "operator", "setting": setting }),
            )?;
            told(JoinStep::Floors, &answer);
        }
    }
    if from <= JoinStep::Admit {
        let answer = done(
            JoinStep::Admit,
            "admit_release",
            &body(JoinStep::Admit, Body::AdmitRelease)?,
        )?;
        told(JoinStep::Admit, &answer);
    }
    let accepted = done(
        JoinStep::Accept,
        "change_release",
        &provider::acceptance(&manifest),
    )?;
    told(JoinStep::Accept, &accepted);
    Ok(())
}

/// Installs the operator's own wallet at the simulated reserves' ledger nodes (`T-016-04`, `REQ-CAT-23`): the plain wallet
/// `make --sim-guests` built, its release signed with the operator's key (no advertisement stands behind an operator's
/// module), admitted and accepted through Core's transport as the operator. Each step's answer is handed to `told`.
///
/// The run's register must already hold the ledger nodes' accounts (`register-sim-providers`) and the core host have
/// started with them, as the account's way into the catalogue is made at start.
///
/// # Errors
///
/// Where a file of the run can't be read, or Core didn't carry out a step: the step, and Core's answer.
pub fn install_operator_wallet(
    run: &Run,
    mut told: impl FnMut(&str, &Value),
) -> Result<(), Failed> {
    let plan = run.plan()?;
    let read = |name: &str| -> Result<Value, Failed> {
        let path = run.path(name);
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(path.display(), e))?)
            .map_err(|e| failed(path.display(), e))
    };
    let seeds = read("secrets/seeds.json")?;
    let operator = provider::AdvertisingKey::from_seed(
        seeds["operator"]
            .as_str()
            .ok_or("the run holds no operator seed")?,
    )?;
    let sim = read("secrets/sim-providers.json")?;
    let statement_key =
        make::public_key(sim[make::SIM_OPERATOR_WALLET]["statement"].as_str().ok_or(
            "the run holds no statement seed for the operator's wallet: made without --sim-guests",
        )?)?;
    let guests = PathBuf::from(
        read("harness.json")?["sim_providers"]["guests"]
            .as_str()
            .ok_or("the run lets no simulated provider join")?,
    );
    let binaries = {
        let part = |name: &str| {
            let path = guests.join(name);
            std::fs::read(&path).map_err(|e| failed(path.display(), e))
        };
        (
            part("plain-wallet-sandboxed.wasm")?,
            part("plain-wallet-outside.wasm")?,
        )
    };
    let context = provider::Context::read(&run.path("harness.json"))?;
    let wallet = provider::Wallet {
        provider: make::SIM_OPERATOR_WALLET,
        version: sim_manifests::VERSION,
        statement_key: &statement_key,
    };
    for (step, call, body) in [
        (
            "admit",
            "admit_release",
            provider::wallet_admission(&wallet, &context, &operator, &binaries)?,
        ),
        (
            "accept",
            "change_release",
            provider::wallet_acceptance(&wallet),
        ),
    ] {
        let (answered, answer, said) = operator_call(run, &plan, call, &body)
            .map_err(|e| format!("the operator wallet's {step} ({call}): {e}"))?;
        let carried_out = if step == "accept" {
            answer["done"].as_str().is_some_and(|d| !d.is_empty())
        } else {
            answer["done"].is_object()
        };
        if !answered || !carried_out {
            return Err(format!(
                "the operator wallet's {step} ({call}): {answer} {said}"
            ));
        }
        told(step, &answer);
    }
    Ok(())
}

/// Sends `signal` to process `name`; a signal that ends it is waited out. The key store's container is stopped,
/// whatever the signal.
pub fn kill(run: &Run, name: &str, signal: libc::c_int) -> Result<(), Failed> {
    match name {
        KEY_STORE => keystore::stop(&run.plan()?),
        CORE_HOST | READER_HOST | SIM_CHAIN => process::kill(run, name, signal),
        other => Err(format!("no process {other}")),
    }
}

/// Stops process `name` where it runs, then starts it again.
pub fn restart(run: &Run, name: &str) -> Result<(), Failed> {
    if runs(run, name)? {
        kill(run, name, libc::SIGTERM)?;
    }
    start(run, name)
}

/// Stops every process, the key store last.
pub fn down(run: &Run) -> Result<(), Failed> {
    let mut failures = Vec::new();
    for name in [READER_HOST, CORE_HOST, SIM_CHAIN, KEY_STORE] {
        if runs(run, name).unwrap_or(true)
            && let Err(e) = kill(run, name, libc::SIGTERM)
        {
            failures.push(e);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// Each process by name, and its pid, or null where it isn't running (the key store's container has none here).
pub fn status(run: &Run) -> Result<Value, Failed> {
    let mut out = serde_json::Map::new();
    for name in run.plan()?.processes() {
        let value = match name {
            KEY_STORE => json!(keystore::running(&run.plan()?)),
            _ => json!(process::running(run, name)),
        };
        out.insert(name.to_owned(), value);
    }
    Ok(Value::Object(out))
}

/// Every live process of each process group the supervisor started, by its group's name: the release binaries and
/// what they started themselves.
pub fn processes(run: &Run) -> Value {
    let mut out = Vec::new();
    for name in [CORE_HOST, READER_HOST, SIM_CHAIN] {
        if let Some(pid) = process::running(run, name) {
            for member in process::members(pid) {
                out.push(json!({
                    "name": name,
                    "pid": member,
                    "leads": member == pid,
                    "command": process::command(member),
                }));
            }
        }
    }
    Value::Array(out)
}

/// The core host must not run for a host action on its volume.
fn stopped(run: &Run) -> Result<(), Failed> {
    if process::running(run, CORE_HOST).is_some() {
        Err("the core host runs: kill it first".to_owned())
    } else {
        Ok(())
    }
}

/// Loses the core host's volume, as a lost disk does: `RUN/host` (the log's store, the evidence store, the checkpoint
/// store) is moved aside, kept under `RUN/lost` for the logs, and an empty volume put in its place. The copies, the
/// publication point and the state machine's cluster are not on it.
pub fn lose_volume(run: &Run) -> Result<(), Failed> {
    stopped(run)?;
    let lost = run.path(&format!(
        "lost/host-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::rename(run.path("host"), &lost).map_err(|e| failed("the host's volume", e))?;
    std::fs::create_dir_all(run.path("host")).map_err(|e| failed("a new, empty volume", e))
}

/// Runs the release `rutent-core-host restore RUN/settings.json`: the three stores written back from their copies.
/// Its exit status; what it said is in `logs/restore.log`.
pub fn restore(run: &Run) -> Result<std::process::ExitStatus, Failed> {
    stopped(run)?;
    let plan = run.plan()?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run.path("logs/restore.log"))
        .map_err(|e| failed("the restore's log", e))?;
    std::process::Command::new(plan.bin.join("rutent-core-host"))
        .arg("restore")
        .arg(run.path("settings.json"))
        .stdout(
            log.try_clone()
                .map_err(|e| failed("the restore's log", e))?,
        )
        .stderr(log)
        .status()
        .map_err(|e| failed("rutent-core-host restore", e))
}

/// Runs the release `rutent-core-host restore-stm RUN/settings.json [BACKUP]` (`T-030-06`): the state machine's cluster
/// directory moved aside, and the latest backup, or `backup`, imported onto fresh nodes in its place. Its exit status;
/// what it said is in `logs/restore-stm.log`.
pub fn restore_stm(run: &Run, backup: Option<&str>) -> Result<std::process::ExitStatus, Failed> {
    stopped(run)?;
    let plan = run.plan()?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run.path("logs/restore-stm.log"))
        .map_err(|e| failed("the restore's log", e))?;
    let mut command = std::process::Command::new(plan.bin.join("rutent-core-host"));
    command.arg("restore-stm").arg(run.path("settings.json"));
    if let Some(backup) = backup {
        command.arg(run.path("backups").join(backup));
    }
    command.envs(core_host_environment(&plan));
    command
        .stdout(
            log.try_clone()
                .map_err(|e| failed("the restore's log", e))?,
        )
        .stderr(log)
        .status()
        .map_err(|e| failed("rutent-core-host restore-stm", e))
}

/// The state machine's backups the core host wrote, by file name, oldest first.
pub fn backups(run: &Run) -> Value {
    let mut names: Vec<String> = std::fs::read_dir(run.path("backups"))
        .map(|items| {
            items
                .filter_map(Result::ok)
                .filter_map(|item| item.file_name().into_string().ok())
                .filter(|name| name.starts_with("stm-") && name.ends_with(".json"))
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|name| {
        name.trim_start_matches("stm-")
            .trim_end_matches(".json")
            .split('-')
            .next()
            .and_then(|millis| millis.parse::<u128>().ok())
            .unwrap_or(0)
    });
    json!(names)
}

/// How a copy of the log is tampered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tamper {
    /// Its second record is replaced by one that is no entry.
    Alter,
    /// Its first record is removed.
    Remove,
}

/// Tampers with the log's copy, as one who reached the copies' host would, after keeping it as it was in
/// `RUN/lost/copy-before-tamper.jsonl`. Refused while the core host runs, or while a kept copy waits to be put back.
pub fn tamper_copy(run: &Run, how: Tamper) -> Result<(), Failed> {
    stopped(run)?;
    let (copy, kept) = (
        run.path("copies/log.jsonl"),
        run.path("lost/copy-before-tamper.jsonl"),
    );
    if kept.exists() {
        return Err("a tampered copy waits to be put back: untamper-copy first".to_owned());
    }
    let bytes = std::fs::read(&copy).map_err(|e| failed(copy.display(), e))?;
    let mut records: Vec<&[u8]> = bytes
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .collect();
    if records.len() < 2 {
        return Err("the log's copy holds fewer than two records".to_owned());
    }
    std::fs::copy(&copy, &kept).map_err(|e| failed(kept.display(), e))?;
    match how {
        Tamper::Alter => records[1] = b"{\"kind\":\"not an entry\"}",
        Tamper::Remove => {
            records.remove(0);
        }
    }
    let mut text = records.join(&b'\n');
    text.push(b'\n');
    util::write(&copy, text)
}

/// Puts back the log's copy [`tamper_copy`] kept.
pub fn untamper_copy(run: &Run) -> Result<(), Failed> {
    stopped(run)?;
    let kept = run.path("lost/copy-before-tamper.jsonl");
    std::fs::rename(&kept, run.path("copies/log.jsonl")).map_err(|e| failed(kept.display(), e))
}

/// What process `name` wrote to its standard output and error, as the supervisor keeps it (`RUN/logs/NAME.log`).
pub fn log(run: &Run, name: &str) -> Result<String, Failed> {
    match name {
        CORE_HOST | READER_HOST => {
            let path = run.log(name);
            match std::fs::read(&path) {
                Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                Err(e) => Err(failed(path.display(), e)),
            }
        }
        other => Err(format!("no process {other} with a log")),
    }
}

/// The core host's children the harness kills one at a time (`T-032-02`): a VOS replica and a provider's process each
/// run in the core host's process group, so `kill core-host` ends them with it, and these end one alone.
///
/// The replica a command line runs, where it is a VOS node's: `vos node run --data DIR/node-N ...`.
fn replica_of(command: &str) -> Option<u8> {
    if !command.contains(" node run ") {
        return None;
    }
    let data = command
        .split_whitespace()
        .skip_while(|a| *a != "--data")
        .nth(1)?;
    data.rsplit('/').next()?.strip_prefix("node-")?.parse().ok()
}

/// The provider's process the platform starts (`rutent-wasm-provider`), as itself or as the executable a jail
/// (`unshare`, `sandbox-exec`) runs.
const PROVIDER: &str = "rutent-wasm-provider";

/// Whether a command line runs a provider's process, or the jail it runs in.
fn is_provider(command: &str) -> bool {
    command
        .split_whitespace()
        .any(|a| a.rsplit('/').next() == Some(PROVIDER))
}

/// The core host's group's live processes, each with its command line; none where the core host doesn't run.
fn core_host_children(run: &Run) -> Vec<(u32, String)> {
    process::running(run, CORE_HOST)
        .map(|pid| {
            process::members(pid)
                .into_iter()
                .filter(|m| *m != pid)
                .map(|m| (m, process::command(m)))
                .collect()
        })
        .unwrap_or_default()
}

/// Sends `signal` to replica `node`'s VOS node, alone: the core host and the other replicas run on. For a signal that
/// ends it, waits until it has ended. Refused on the purpose-built state machine, which has no replicas, and where the
/// replica doesn't run.
pub fn kill_replica(run: &Run, node: &str, signal: libc::c_int) -> Result<(), Failed> {
    let node: u8 = node
        .parse()
        .map_err(|_| format!("{node} is no node: a number"))?;
    if matches!(run.plan()?.state_machine, StateMachine::PurposeBuilt) {
        return Err("the purpose-built state machine has no replicas".to_owned());
    }
    let pids: Vec<u32> = core_host_children(run)
        .into_iter()
        .filter(|(_, command)| replica_of(command) == Some(node))
        .map(|(pid, _)| pid)
        .collect();
    if pids.is_empty() {
        return Err(format!("replica {node} isn't running"));
    }
    process::signal_each(&pids, signal, &format!("replica {node}"))
}

/// Sends `signal` to a provider's process the core host's platform started, alone: the core host runs on. `which` is
/// the process's pid, as `processes` lists it, or every provider's process where it is `None`. A process in a jail is
/// signalled with its jail. For a signal that ends it, waits until it has ended. Refused where no provider's process
/// runs, or `which` is none of them.
pub fn kill_provider(run: &Run, which: Option<&str>, signal: libc::c_int) -> Result<(), Failed> {
    let providers: Vec<u32> = core_host_children(run)
        .into_iter()
        .filter(|(_, command)| is_provider(command))
        .map(|(pid, _)| pid)
        .collect();
    if providers.is_empty() {
        return Err("no provider's process runs".to_owned());
    }
    let pids: Vec<u32> = match which {
        None => providers,
        Some(which) => {
            let pid: u32 = which
                .parse()
                .map_err(|_| format!("{which} is no pid: a number"))?;
            if !providers.contains(&pid) {
                return Err(format!("{pid} is no provider's process of the core host"));
            }
            // The process and, in a jail, the provider it runs or the jail it runs in.
            providers
                .iter()
                .copied()
                .filter(|p| {
                    *p == pid
                        || process::parent(*p) == Some(pid)
                        || process::parent(pid) == Some(*p)
                })
                .collect()
        }
    };
    process::signal_each(&pids, signal, "the provider's process")
}

/// The variable the state machine's host check names its node in (`rutent_stm_vos::cluster::NODE_VAR`).
const NODE_VAR: &str = "RUTENT_STM_NODE";

/// The harness's fault (`T-030-06`): from the core host's next start, replica `node`'s host fails its check. The
/// served state machine's host check becomes [`failing_host`] in front of the real one, which every other node still
/// runs.
pub fn fail_host(run: &Run, node: &str) -> Result<(), Failed> {
    let node: u8 = node
        .parse()
        .map_err(|_| format!("{node} is no node: a number"))?;
    let real = real_host_check(run)?;
    let me = std::env::current_exe().map_err(|e| failed("rutent-standalone", e))?;
    set_host_check(
        run,
        &[
            me.to_string_lossy().into_owned(),
            "failing-host".to_owned(),
            run.dir.to_string_lossy().into_owned(),
            node.to_string(),
            real,
        ],
    )
}

/// Puts back the real host check [`fail_host`] stood in front of.
pub fn heal_host(run: &Run) -> Result<(), Failed> {
    let real = real_host_check(run)?;
    set_host_check(run, &[real])
}

/// [`fail_host`]'s check, run for one node: it fails for `node`, and runs `check` for any other.
pub fn failing_host(node: &str, check: &Path) -> std::process::ExitCode {
    let for_node = std::env::var(NODE_VAR).unwrap_or_default();
    if for_node == node {
        eprintln!("node {node}: the host fails: the harness failed it");
        return std::process::ExitCode::FAILURE;
    }
    match std::process::Command::new(check).status() {
        Ok(status) if status.success() => std::process::ExitCode::SUCCESS,
        Ok(_) => std::process::ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{}: {e}", check.display());
            std::process::ExitCode::FAILURE
        }
    }
}

fn real_host_check(run: &Run) -> Result<String, Failed> {
    match run.plan()?.state_machine {
        StateMachine::Vos { host_check, .. } => Ok(host_check.to_string_lossy().into_owned()),
        StateMachine::PurposeBuilt => {
            Err("the purpose-built state machine has no replicas' hosts".to_owned())
        }
    }
}

/// Rewrites the core host's settings so the served state machine checks each node's host with `check`.
fn set_host_check(run: &Run, check: &[String]) -> Result<(), Failed> {
    let path = run.path("settings.json");
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let mut settings: Value = serde_json::from_str(&text).map_err(|e| failed(path.display(), e))?;
    let args = settings
        .pointer_mut("/state_machine/served/args")
        .ok_or_else(|| format!("{} serves no state machine", path.display()))?;
    *args = json!(make::served_args(run, check));
    let pretty = serde_json::to_string_pretty(&settings).map_err(|e| failed(path.display(), e))?;
    util::write(&path, pretty)
}

/// The run's seeds, by key name.
fn seeds(run: &Run) -> Result<serde_json::Map<String, Value>, Failed> {
    let path = run.path("secrets/seeds.json");
    serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(path.display(), e))?)
        .map_err(|e| failed(path.display(), e))
}

/// The run's identity as another deployment's settings name it (`REQ-PRT-1`, `T-030-09`): its name and the public halves
/// of its keys, never a key's value.
pub fn identity(run: &Run) -> Result<Value, Failed> {
    let plan = run.plan()?;
    let seeds = seeds(run)?;
    let keys = make::KEYS
        .iter()
        .map(|key| {
            let seed = seeds
                .get(*key)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("the run has no seed for {key}"))?;
            make::public_key(seed)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "name": plan.name, "keys": keys }))
}

/// The core host's settings, read and written back.
fn with_settings(
    run: &Run,
    change: impl FnOnce(&mut Value) -> Result<(), Failed>,
) -> Result<(), Failed> {
    let path = run.path("settings.json");
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let mut settings: Value = serde_json::from_str(&text).map_err(|e| failed(path.display(), e))?;
    change(&mut settings)?;
    let pretty = serde_json::to_string_pretty(&settings).map_err(|e| failed(path.display(), e))?;
    util::write(&path, pretty)
}

/// Holds the run apart from the deployment `identity` names (the output of [`identity`] for that deployment's run), from
/// the core host's next start (`T-030-09`): its settings' `deployment.apart_from` gains it, once.
pub fn hold_apart(run: &Run, identity: &Path) -> Result<(), Failed> {
    let other: Value = serde_json::from_slice(
        &std::fs::read(identity).map_err(|e| failed(identity.display(), e))?,
    )
    .map_err(|e| failed(identity.display(), e))?;
    let name = other["name"]
        .as_str()
        .ok_or("the identity names no deployment")?
        .to_owned();
    with_settings(run, |settings| {
        let apart = settings
            .pointer_mut("/deployment/apart_from")
            .and_then(Value::as_array_mut)
            .ok_or("the settings hold no deployments apart")?;
        apart.retain(|held| held["name"] != name.as_str());
        apart.push(other);
        Ok(())
    })
}

/// The harness's fault (`T-030-09`): from the core host's next start, the run wears the deployment of `other`'s run:
/// its name (`name`), or its receipts key written to this run's key store under this run's name (`key`).
pub fn take_identity(run: &Run, other: &Run, what: &str) -> Result<(), Failed> {
    let theirs = other.plan()?;
    match what {
        "name" => with_settings(run, |settings| {
            settings["deployment"]["name"] = json!(theirs.name);
            Ok(())
        }),
        "key" => {
            let seed = seeds(other)?
                .get("receipts")
                .and_then(Value::as_str)
                .ok_or("the other run has no receipts seed")?
                .to_owned();
            keystore::write_key(run, &run.plan()?, "receipts", &seed)
        }
        _ => Err(format!("no identity's part {what}: name or key")),
    }
}

/// Puts the run's own name and keys back after [`take_identity`].
pub fn own_identity(run: &Run) -> Result<(), Failed> {
    let plan = run.plan()?;
    with_settings(run, |settings| {
        settings["deployment"]["name"] = json!(plan.name);
        Ok(())
    })?;
    keystore::reseed(run, &plan)
}

/// Puts the reader host's leaf `which` in place, for its next start (`T-030-07` (4)): `first`, the leaf it was made
/// with; `next`, another for the same names under the same intermediate, a rotation that changes no listing; or
/// `other-ca`, one for the same names under another root, which Core refuses.
///
/// # Errors
///
/// Where `which` names none of them, or a file can't be read or written.
pub fn reader_host_cert(run: &Run, which: &str) -> Result<(), Failed> {
    if !["first", "next", "other-ca"].contains(&which) {
        return Err(format!(
            "no reader host leaf {which}: first, next or other-ca"
        ));
    }
    for (from, to) in [
        (
            format!("certs/reader-host.{which}.pem"),
            "certs/reader-host.pem",
        ),
        (
            format!("secrets/reader-host.{which}.key.pem"),
            "secrets/reader-host.key.pem",
        ),
    ] {
        let bytes = std::fs::read(run.path(&from)).map_err(|e| failed(&from, e))?;
        if to.starts_with("secrets/") {
            util::write_secret(&run.path(to), &bytes)?;
        } else {
            util::write(&run.path(to), bytes)?;
        }
    }
    Ok(())
}

/// The SHA-256 digest of each of the log's store and copy, and of the evidence store and its copy (each file's
/// path and bytes, in order), or null where there is none.
pub fn digest(run: &Run) -> Result<Value, Failed> {
    let file = |p: &str| std::fs::read(run.path(p)).ok().map(|b| sha256(&b));
    let dir = |p: &str| -> Result<Option<String>, Failed> {
        let root = run.path(p);
        if !root.exists() {
            return Ok(None);
        }
        let mut files = Vec::new();
        walk(&root, &mut files)?;
        files.sort();
        let mut all = Vec::new();
        for f in files {
            let relative = f.strip_prefix(&root).unwrap_or(&f);
            all.extend_from_slice(relative.to_string_lossy().as_bytes());
            all.push(0);
            all.extend_from_slice(&std::fs::read(&f).map_err(|e| failed(f.display(), e))?);
            all.push(0);
        }
        Ok(Some(sha256(&all)))
    };
    Ok(json!({
        "host/log.jsonl": file("host/log.jsonl"),
        "copies/log.jsonl": file("copies/log.jsonl"),
        "host/evidence": dir("host/evidence")?,
        "copies/evidence": dir("copies/evidence")?,
    }))
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), Failed> {
    for entry in std::fs::read_dir(dir).map_err(|e| failed(dir.display(), e))? {
        let path = entry.map_err(|e| failed(dir.display(), e))?.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_provider, replica_of};

    // verifies: REQ-OPS-4
    #[test]
    fn vos_node_command_names_its_replica() {
        let node = "/rel/vos node run --data /run/stm/node-2 --agent /rel/agent.elf --config /run/stm/node-2.toml \
                    --space /run/stm/space --peer-bind 127.0.0.1:18452";
        assert_eq!(replica_of(node), Some(2));
        assert_eq!(
            replica_of("strace -f -c -o /x /rel/vos node run --data /run/stm/node-3 --agent a"),
            Some(3)
        );
        assert_eq!(replica_of("/rel/rutent-core-host /run/settings.json"), None);
        assert_eq!(
            replica_of("/rel/vos node run --data /run/stm/spare --agent a"),
            None
        );
    }

    // verifies: REQ-OPS-4
    #[test]
    fn provider_command_is_told_from_the_core_host_and_its_replicas() {
        assert!(is_provider("/rel/rutent-wasm-provider"));
        assert!(is_provider(
            "unshare --user --map-root-user --net --pid --fork --kill-child -- /rel/rutent-wasm-provider"
        ));
        assert!(is_provider(
            "/usr/bin/sandbox-exec -p (version 1) /rel/rutent-wasm-provider"
        ));
        assert!(!is_provider("/rel/rutent-wasm-compiler"));
        assert!(!is_provider("/rel/rutent-core-host /run/settings.json"));
        assert!(!is_provider("/rel/vos node run --data /run/stm/node-1"));
    }
}
