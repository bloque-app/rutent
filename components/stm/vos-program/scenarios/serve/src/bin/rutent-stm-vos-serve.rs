//! The VOS host server (`T-024-02`): one host of the host contract, `Stm` on a cluster of VOS nodes, served over
//! the wire (`rutent-stm-vos-wire`) on standard input and output, for a caller that can't link VOS.
//!
//! Usage: `rutent-stm-vos-serve DIR REPLICAS [--spares N] [--cold DIR [--cold-share PERCENT]] [--host-check PROGRAM
//! [ARG...]]`, with `../test.sh`'s variables naming the node, the agent and the
//! program (`VOS_BIN`, `VOS_AGENT_ELF`, `STM_PROGRAM_ELF`). The cluster lives under `DIR`, and its nodes stop when the
//! server does. The first call opens the host or imports one; each later one is a host call. A cluster already under
//! `DIR` is reattached, never wiped: an open starts its nodes again on their own data, its members must be the ones
//! `REPLICAS` names or the server exits non-zero before anything starts, and an import is refused, since an import
//! needs an empty directory (the milestone reviewer's ruling of 2026-12-03, `T-030-02`). The nodes run the
//! JIT on a Linux x86_64 machine that gives it, and the server fails closed elsewhere; `VOS_DEV=1` runs the
//! interpreter, a development run.
//!
//! The three replicas and their spare (`T-030-06`): `--spares` lists nodes in the space but not started, for a
//! `Replace` to bring in; `--host-check` names `T-010-08`'s check (`rutent-stm-vos-host-check`), run on each node's host
//! before the node starts. A reattach starts the replicas whose hosts pass, if they are a majority, and for each
//! one that doesn't, says which and why on standard error as the replica-health signal (`T-033-02` exports it), so a
//! degraded cluster is never silent. A `Replace` that leaves a replica not running says so the same way.
//!
//! The cold store (`T-030-06` (5)): `--cold` names its directory, off the replicas, where `SweepCold` moves ended
//! orders' archive rows, each dropped from the actor only once it is held there, and from where every read of one
//! comes back checked. It deletes nothing (`vos-storage-bound`); once its volume is more than `--cold-share` percent in
//! use (80 by default, `T-033-01`'s runbook) a sweep writes the volume signal to its standard error.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use rutent_contracts::state_machine::host::{Host, HostError};
use rutent_stm::Stm;
use rutent_stm_vos::cluster::{ClusterConfig, HostCheck, NodeBuild};
use rutent_stm_vos::host::{VosHarness, VosHost};
use rutent_stm_vos::platform::{Backend, Facts};
use rutent_stm_vos_wire::{Answer, Request};

fn var(name: &str) -> PathBuf {
    PathBuf::from(
        std::env::var(name).unwrap_or_else(|_| panic!("{name} names a binary: see test.sh")),
    )
}

const USAGE: &str = "usage: rutent-stm-vos-serve DIR REPLICAS [--spares N] [--cold DIR [--cold-share PERCENT]] [--host-check PROGRAM [ARG...]]";

/// The share of the cold store's volume in use past which a sweep raises the volume signal, by default (`T-030-06`,
/// the milestone reviewer's ruling of 2026-12-04).
const COLD_SHARE: u8 = 80;

fn config(
    replicas: usize,
    spares: usize,
    host_check: Option<HostCheck>,
    cold: Option<PathBuf>,
) -> ClusterConfig {
    let facts = Facts::read();
    let backend = if std::env::var("VOS_DEV").is_ok_and(|v| v == "1") {
        Backend::Interpreter
    } else {
        facts.assert_jit().unwrap_or_else(|e| {
            panic!("the platform assertion failed, so the nodes did not run: {e}")
        });
        Backend::Jit
    };
    ClusterConfig {
        build: NodeBuild {
            vos: var("VOS_BIN"),
            faults: true,
        },
        agent_elf: var("VOS_AGENT_ELF"),
        program_elf: var("STM_PROGRAM_ELF"),
        replicas,
        spares,
        executors: if replicas > 1 {
            (facts.vcpus / 3).max(1)
        } else {
            facts.vcpus.saturating_sub(1).max(1)
        },
        backend,
        settings: String::new(),
        wait: Duration::from_secs(60),
        strace: None,
        host_check,
        cold,
    }
}

/// Moves what the cold store takes, and raises the volume signal past `share` percent.
fn sweep(host: &mut VosHost, share: u8) -> Answer {
    let Some(cold) = host.cold.clone() else {
        return Answer::Failed {
            error: HostError::Unavailable {
                reason: "this server names no cold store".to_owned(),
            }
            .into(),
        };
    };
    let swept = host.sweep_cold(&cold);
    let used = cold.share_used().map_or(0, |u| (u * 100.0).round() as u8);
    if used > share {
        eprintln!(
            "rutent-stm-vos-serve: signal: cold store volume: {used}% in use, past its {share}% ({})",
            cold.dir.display()
        );
    }
    match swept {
        Ok(swept) => Answer::Swept {
            dropped: swept.dropped,
            used_percent: used,
        },
        Err(e) => Answer::Failed { error: e.into() },
    }
}

/// The replica-health signal: each replica not running, and why where its host failed its check.
fn replica_health(host: &VosHost) {
    // A replacement asked and not recorded as committed: which replicas the agent has is not known here.
    if let Ok(Some((remove, add))) = host.cluster.pending() {
        eprintln!(
            "rutent-stm-vos-serve: signal: replica health: the replacement of node {remove} by node {add} is not confirmed; nodes of both sets are started"
        );
    }
    let Ok(replicas) = host.cluster.replicas() else {
        return;
    };
    let running = replicas
        .iter()
        .filter(|n| host.cluster.is_running(**n))
        .count();
    if running == replicas.len() {
        return;
    }
    for &n in replicas.iter().filter(|n| !host.cluster.is_running(**n)) {
        let why = host
            .cluster
            .host_refused
            .iter()
            .find(|(refused, _)| *refused == n)
            .map_or_else(
                || format!("node {n} is not running"),
                |(_, why)| why.clone(),
            );
        eprintln!(
            "rutent-stm-vos-serve: signal: replica health: {running} of {} replicas run; {why}",
            replicas.len()
        );
    }
}

fn answer(host: &mut VosHost, request: Request, share: u8) -> Answer {
    let failed = |e: HostError| Answer::Failed { error: e.into() };
    match request {
        Request::Open | Request::Import { .. } => failed(HostError::Unavailable {
            reason: "the host is open already".to_owned(),
        }),
        Request::Submit { input } => Host::<Stm>::submit(host, *input).into(),
        Request::Orders => {
            Host::<Stm>::orders(host).map_or_else(failed, |orders| Answer::Orders { orders })
        }
        Request::State { order } => {
            Host::<Stm>::state(host, &order).map_or_else(failed, |state| Answer::State { state })
        }
        Request::Journal { order } => Host::<Stm>::journal(host, &order)
            .map_or_else(failed, |records| Answer::Journal { records }),
        Request::Halt => Host::<Stm>::halt(host).map_or_else(failed, |()| Answer::Done),
        Request::Resume => Host::<Stm>::resume(host).map_or_else(failed, |()| Answer::Done),
        Request::Export => {
            match Host::<Stm>::export(host).and_then(|s| s.collect::<Result<Vec<_>, _>>()) {
                Ok(entries) => Answer::Entries { entries },
                Err(e) => failed(e),
            }
        }
        Request::Replace { remove, add } => {
            match host.cluster.replace(usize::from(remove), usize::from(add)) {
                Ok(replicas) => {
                    host.client = host.cluster.client();
                    replica_health(host);
                    let running = replicas
                        .iter()
                        .copied()
                        .filter(|n| host.cluster.is_running(usize::from(*n)))
                        .collect();
                    Answer::Replicas { replicas, running }
                }
                Err(reason) => failed(HostError::Unavailable { reason }),
            }
        }
        Request::Replicas => match host.cluster.replicas() {
            Ok(replicas) => {
                let running = replicas
                    .iter()
                    .copied()
                    .filter(|n| host.cluster.is_running(*n))
                    .map(|n| n as u8)
                    .collect();
                Answer::Replicas {
                    replicas: replicas.into_iter().map(|n| n as u8).collect(),
                    running,
                }
            }
            Err(reason) => failed(HostError::Unavailable { reason }),
        },
        Request::SweepCold => sweep(host, share),
        Request::Stop => Answer::Done,
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect(USAGE));
    let replicas: usize = args.next().and_then(|n| n.parse().ok()).expect(USAGE);
    let mut spares = 0;
    let mut host_check = None;
    let mut cold = None;
    let mut share = COLD_SHARE;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--spares" => spares = args.next().and_then(|n| n.parse().ok()).expect(USAGE),
            "--cold" => cold = Some(PathBuf::from(args.next().expect(USAGE))),
            "--cold-share" => {
                share = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n <= 100)
                    .expect(USAGE);
            }
            "--host-check" => {
                host_check = Some(HostCheck {
                    program: PathBuf::from(args.next().expect(USAGE)),
                    args: args.by_ref().collect(),
                });
            }
            _ => panic!("{USAGE}"),
        }
    }
    let mut harness = VosHarness::<Stm>::new(config(replicas, spares, host_check, cold), dir, "h");
    // A cluster left by an earlier run is reattached, its members checked before any node starts.
    let attached = if harness.attachable() {
        match harness.attach() {
            Ok(store) => Some(store),
            Err(e) => {
                eprintln!("rutent-stm-vos-serve: the cluster can't be reattached: {e}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut lines = stdin.lock().lines();
    let mut send = |answer: &Answer| {
        let line = serde_json::to_string(answer).expect("an answer is JSON");
        writeln!(stdout, "{line}").expect("the caller reads the answer");
        stdout.flush().expect("the caller reads the answer");
    };
    let first: Request = match lines.next() {
        Some(Ok(line)) => serde_json::from_str(&line).expect("a request"),
        _ => return,
    };
    let reattached = attached.is_some();
    let store = match attached.map_or_else(|| harness.fresh(), Ok) {
        Ok(store) => store,
        Err(e) => {
            send(&Answer::Failed {
                error: HostError::Unavailable {
                    reason: format!("{e:?}"),
                }
                .into(),
            });
            return;
        }
    };
    let opened = match first {
        Request::Open => <VosHost as Host<Stm>>::open(store),
        Request::Import { .. } if reattached => Err(HostError::Unavailable {
            reason: "an import needs an empty directory, and a cluster is there".to_owned(),
        }),
        Request::Import { entries } => {
            <VosHost as Host<Stm>>::import(store, Box::new(entries.into_iter().map(Ok)))
        }
        _ => Err(HostError::Unavailable {
            reason: "the first call opens or imports a host".to_owned(),
        }),
    };
    let mut host = match opened {
        Ok(mut host) => {
            // A replacement cut off before its outcome was recorded is asked again, which completes it (the row
            // reviewer's L1 on #394); one VOS still won't confirm stays pending, and the signal says so.
            if let Ok(Some((remove, add))) = host.cluster.pending() {
                match host.cluster.replace(remove, add) {
                    Ok(_) => host.client = host.cluster.client(),
                    Err(why) => eprintln!(
                        "rutent-stm-vos-serve: the pending replacement of node {remove} by node {add} wasn't confirmed: {why}"
                    ),
                }
            }
            replica_health(&host);
            send(&Answer::Done);
            host
        }
        Err(e) => {
            send(&Answer::Failed { error: e.into() });
            return;
        }
    };
    for line in lines {
        let Ok(line) = line else { break };
        let request: Request = serde_json::from_str(&line).expect("a request");
        let stop = request == Request::Stop;
        send(&answer(&mut host, request, share));
        if stop {
            break;
        }
    }
    drop(host.kill());
}
