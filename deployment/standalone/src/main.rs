//! `rutent-standalone`: the standalone deployment's supervisor (`T-030-02`). See `deployment/standalone/README.md`.
//!
//! ```text
//! rutent-standalone make RUN --bin DIR --key-store-image IMAGE [--name NAME] [--ports BASE]
//!     [--state-machine vos --stm-serve PATH --stm-host-check PATH --vos-bin PATH --vos-agent-elf PATH
//!      --stm-program-elf PATH | --state-machine purpose-built] [--networks FILE [--networks-overlay FILE]]
//!     [--cgroup DIR] [--sim-guests DIR [--sim-reader PROGRAM --sim-chain ADDR:PORT]]
//!     (sim_chain is found beside PROGRAM: build both examples together)
//!     [--sim-kreivo-reader PROGRAM --sim-kreivo-node ADDR:PORT]
//!     (TEST only, simulated: trusts one local node, checks no proofs; ADDR is the local fork, on loopback)
//!     [--providers FILE] [--deadline-ms MS] [--max-admission-bytes BYTES]
//! rutent-standalone up RUN
//! rutent-standalone down RUN
//! rutent-standalone status RUN
//! rutent-standalone processes RUN
//! rutent-standalone start RUN PROCESS
//! rutent-standalone kill RUN PROCESS [--signal TERM|KILL|INT|HUP|STOP|CONT]
//! rutent-standalone restart RUN PROCESS
//! rutent-standalone kill-replica RUN NODE [--signal TERM|KILL|INT|HUP|STOP|CONT]
//! rutent-standalone kill-provider RUN [PID] [--signal TERM|KILL|INT|HUP|STOP|CONT]
//! rutent-standalone lose-volume RUN
//! rutent-standalone restore RUN
//! rutent-standalone tamper-copy RUN alter|remove
//! rutent-standalone untamper-copy RUN
//! rutent-standalone restore-stm RUN [BACKUP]
//! rutent-standalone backups RUN
//! rutent-standalone log RUN PROCESS
//! rutent-standalone fail-host RUN NODE
//! rutent-standalone heal-host RUN
//! rutent-standalone failing-host RUN NODE CHECK
//! rutent-standalone digest RUN
//! rutent-standalone key-store-as-reader-host RUN GET|POST|PUT|DELETE PATH
//! rutent-standalone identity RUN
//! rutent-standalone hold-apart RUN IDENTITY
//! rutent-standalone take-identity RUN OTHER-RUN name|key
//! rutent-standalone own-identity RUN
//! rutent-standalone reader-host-cert RUN first|next|other-ca
//! rutent-standalone reader-link-handshake RUN none|stranger|operator|core
//! rutent-standalone register-sim-providers RUN
//! rutent-standalone join-provider RUN MANIFEST [--from grant|advertise|floors|admit|accept]
//! rutent-standalone add-network RUN READER-ENTRY
//! ```
//!
//! It exits 0 once done, 1 where what it was asked failed (and says why on its standard error), and 2 on a usage
//! error. `status`, `processes`, `digest` and `add-network` print JSON; `join-provider` prints a JSON line
//! for each step as Core carries it out (`{"step": ..., "answer": ...}`).

use std::path::PathBuf;
use std::process::ExitCode;

use rutent_standalone::run::{Plan, Ports, Run, StateMachine};
use rutent_standalone::{Tamper, process, util::Failed};

const USAGE: &str = "usage: rutent-standalone VERB RUN [...]: see deployment/standalone/README.md";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(verb), Some(dir)) = (args.first(), args.get(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let run = match Run::at(std::path::Path::new(dir)) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let rest = &args[2..];
    let done = match (verb.as_str(), rest) {
        ("make", flags) => {
            plan(&run, flags).and_then(|plan| rutent_standalone::make::make(&run, &plan))
        }
        ("up", []) => rutent_standalone::up(&run),
        ("down", []) => rutent_standalone::down(&run),
        ("status", []) => rutent_standalone::status(&run).map(|v| println!("{v}")),
        ("processes", []) => {
            println!("{}", rutent_standalone::processes(&run));
            Ok(())
        }
        ("start", [name]) => rutent_standalone::start(&run, name),
        ("kill", [name]) => rutent_standalone::kill(&run, name, libc_term()),
        ("kill", [name, flag, signal]) if flag == "--signal" => {
            process::signal(signal).and_then(|s| rutent_standalone::kill(&run, name, s))
        }
        ("restart", [name]) => rutent_standalone::restart(&run, name),
        ("kill-replica", [node]) => rutent_standalone::kill_replica(&run, node, libc_term()),
        ("kill-replica", [node, flag, signal]) if flag == "--signal" => {
            process::signal(signal).and_then(|s| rutent_standalone::kill_replica(&run, node, s))
        }
        ("kill-provider", []) => rutent_standalone::kill_provider(&run, None, libc_term()),
        ("kill-provider", [pid]) => rutent_standalone::kill_provider(&run, Some(pid), libc_term()),
        ("kill-provider", [flag, signal]) if flag == "--signal" => {
            process::signal(signal).and_then(|s| rutent_standalone::kill_provider(&run, None, s))
        }
        ("kill-provider", [pid, flag, signal]) if flag == "--signal" => process::signal(signal)
            .and_then(|s| rutent_standalone::kill_provider(&run, Some(pid), s)),
        ("lose-volume", []) => rutent_standalone::lose_volume(&run),
        ("restore", []) => rutent_standalone::restore(&run).and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(format!("the restore ended {status}: see logs/restore.log"))
            }
        }),
        ("tamper-copy", [how]) => match how.as_str() {
            "alter" => rutent_standalone::tamper_copy(&run, Tamper::Alter),
            "remove" => rutent_standalone::tamper_copy(&run, Tamper::Remove),
            _ => return usage(),
        },
        ("untamper-copy", []) => rutent_standalone::untamper_copy(&run),
        ("restore-stm", backup) if backup.len() <= 1 => {
            rutent_standalone::restore_stm(&run, backup.first().map(String::as_str)).and_then(
                |status| {
                    if status.success() {
                        Ok(())
                    } else {
                        Err(format!(
                            "the state machine's restore ended {status}: see logs/restore-stm.log"
                        ))
                    }
                },
            )
        }
        ("backups", []) => {
            println!("{}", rutent_standalone::backups(&run));
            Ok(())
        }
        ("log", [name]) => rutent_standalone::log(&run, name).map(|text| print!("{text}")),
        ("fail-host", [node]) => rutent_standalone::fail_host(&run, node),
        ("heal-host", []) => rutent_standalone::heal_host(&run),
        ("failing-host", [node, check]) => {
            return rutent_standalone::failing_host(node, std::path::Path::new(check));
        }
        ("digest", []) => rutent_standalone::digest(&run).map(|v| println!("{v}")),
        ("reader-host-cert", [which]) => rutent_standalone::reader_host_cert(&run, which),
        ("reader-link-handshake", [who]) => {
            rutent_standalone::probe::reader_link_handshake(&run, who)
                .map(|said| println!("{said}"))
        }
        ("key-store-as-reader-host", [method, target]) => {
            rutent_standalone::keystore::as_reader_host(&run, method, target)
                .map(|s| println!("{s}"))
        }
        ("identity", []) => rutent_standalone::identity(&run).map(|v| println!("{v}")),
        ("hold-apart", [identity]) => {
            rutent_standalone::hold_apart(&run, std::path::Path::new(identity))
        }
        ("take-identity", [other, what]) => Run::at(std::path::Path::new(other))
            .and_then(|other| rutent_standalone::take_identity(&run, &other, what)),
        ("own-identity", []) => rutent_standalone::own_identity(&run),
        ("register-sim-providers", []) => rutent_standalone::make::register_sim_providers(&run),
        ("add-network", [entry]) => {
            rutent_standalone::network_add::add_network(&run, std::path::Path::new(entry))
                .map(|told| println!("{told}"))
        }
        ("join-provider", [manifest]) => join(&run, manifest, rutent_standalone::JoinStep::Grant),
        ("join-provider", [manifest, flag, step]) if flag == "--from" => {
            match rutent_standalone::JoinStep::named(step) {
                Some(from) => join(&run, manifest, from),
                None => return usage(),
            }
        }
        _ => return usage(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rutent-standalone {verb}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `join-provider`: one JSON line on the standard output for each step Core carried out, as it is carried out.
fn join(run: &Run, manifest: &str, from: rutent_standalone::JoinStep) -> Result<(), Failed> {
    rutent_standalone::join_provider(run, std::path::Path::new(manifest), from, |step, answer| {
        println!(
            "{}",
            serde_json::json!({ "step": step.name(), "answer": answer })
        );
    })
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn libc_term() -> i32 {
    process::signal("TERM").unwrap_or(15)
}

/// The run's plan from `make`'s flags.
fn plan(run: &Run, flags: &[String]) -> Result<Plan, Failed> {
    let mut values = std::collections::BTreeMap::new();
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        let value = flags
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?;
        if values.insert(flag.as_str(), value.clone()).is_some() {
            return Err(format!("{flag} given twice"));
        }
    }
    let mut take = |flag: &str| values.remove(flag);
    let need =
        |value: Option<String>, flag: &str| value.ok_or_else(|| format!("{flag} is required"));
    let absolute = |value: String| -> Result<PathBuf, Failed> {
        let path = PathBuf::from(value);
        std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let bin = absolute(need(take("--bin"), "--bin")?)?;
    let image = need(take("--key-store-image"), "--key-store-image")?;
    let name = take("--name").unwrap_or_else(|| "rutent-standalone".to_owned());
    let base: u16 = match take("--ports") {
        Some(base) => base
            .parse()
            .map_err(|_| "--ports takes a port".to_owned())?,
        None => 18_440,
    };
    let state_machine = match take("--state-machine").as_deref() {
        None | Some("vos") => StateMachine::Vos {
            serve: absolute(need(take("--stm-serve"), "--stm-serve")?)?,
            host_check: absolute(need(take("--stm-host-check"), "--stm-host-check")?)?,
            vos_bin: absolute(need(take("--vos-bin"), "--vos-bin")?)?,
            agent_elf: absolute(need(take("--vos-agent-elf"), "--vos-agent-elf")?)?,
            program_elf: absolute(need(take("--stm-program-elf"), "--stm-program-elf")?)?,
        },
        Some("purpose-built") => StateMachine::PurposeBuilt,
        Some(other) => return Err(format!("no state machine {other}: vos or purpose-built")),
    };
    let networks = take("--networks").map(absolute).transpose()?;
    let networks_overlay = take("--networks-overlay").map(absolute).transpose()?;
    if networks_overlay.is_some() && networks.is_none() {
        return Err("--networks-overlay goes with --networks".to_owned());
    }
    let cgroup = take("--cgroup").map(absolute).transpose()?;
    let sim_guests = take("--sim-guests").map(absolute).transpose()?;
    let sim_reader = match (take("--sim-reader"), take("--sim-chain")) {
        (None, None) => None,
        (Some(program), Some(peer)) => {
            if sim_guests.is_none() {
                return Err("--sim-reader is a test run's: it needs --sim-guests".to_owned());
            }
            let chain_peer: std::net::SocketAddr = peer
                .parse()
                .map_err(|_| format!("--sim-chain {peer} is not an address and a port"))?;
            // The reader host maps a public-looking address to the chain only if it is on this machine (`sim_dial`).
            if !chain_peer.ip().is_loopback() {
                return Err(format!("--sim-chain {peer} is not a loopback address"));
            }
            Some(rutent_standalone::run::SimReader {
                program: absolute(program)?,
                chain_peer,
            })
        }
        _ => return Err("--sim-reader and --sim-chain go together".to_owned()),
    };
    let providers = take("--providers")
        .map(|file| rutent_standalone::make::read_providers(std::path::Path::new(&file)))
        .transpose()?
        .unwrap_or_default();
    let mut number = |flag: &str, most: u64| -> Result<Option<u64>, Failed> {
        take(flag)
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| format!("{flag} takes a number from 1 to {most}, not {value}"))
            })
            .transpose()
    };
    let deadline_ms = number("--deadline-ms", rutent_standalone::make::MAX_DEADLINE_MS)?;
    let max_admission_bytes = number(
        "--max-admission-bytes",
        rutent_standalone::make::MAX_ADMISSION_BYTES,
    )?;
    let sim_kreivo = match (
        values.remove("--sim-kreivo-reader"),
        values.remove("--sim-kreivo-node"),
    ) {
        (None, None) => None,
        (Some(program), Some(node)) => {
            let node: std::net::SocketAddr = node
                .parse()
                .map_err(|_| format!("--sim-kreivo-node {node} is not an address and a port"))?;
            if !node.ip().is_loopback() {
                return Err(format!(
                    "--sim-kreivo-node {node} is not a loopback address"
                ));
            }
            Some(rutent_standalone::run::SimKreivo {
                program: absolute(program)?,
                node,
            })
        }
        _ => return Err("--sim-kreivo-reader and --sim-kreivo-node go together".to_owned()),
    };
    if let Some(flag) = values.keys().next() {
        return Err(format!("unknown flag {flag}"));
    }
    let container = format!(
        "rutent-standalone-key-store-{}",
        &rutent_standalone::util::sha256(run.dir.to_string_lossy().as_bytes())[..12]
    );
    Ok(Plan {
        name,
        bin,
        state_machine,
        ports: Ports {
            transport: base,
            reader: base + 1,
            key_store: base + 2,
        },
        key_store_image: image,
        key_store_container: container,
        networks,
        networks_overlay,
        cgroup,
        sim_guests,
        sim_reader,
        sim_kreivo,
        providers,
        deadline_ms,
        max_admission_bytes,
    })
}
