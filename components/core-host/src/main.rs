//! The core host (`T-030-01`): `rutent-core-host SETTINGS`, where `SETTINGS` is the deployment's settings file.
//!
//! `rutent-core-host restore SETTINGS` restores the log, the evidence store and the checkpoint store from their copies
//! onto a volume that lost them (`T-030-05`'s drill), and exits; the host is then started as on any other day, and its
//! start runs the log's own checks over what was restored before Core takes a call.
//!
//! It starts every port, reopens Core from its log, starts the transport (`T-030-03`), and then answers its callers on
//! the thread that holds Core, one call at a time, between the ticks of the timer that runs Core's schedule
//! (`T-030-04`, [`rutent_core_host::timer`]), the first as it begins.

use std::process::ExitCode;

use rutent_core_host::timer::{Timer, serve};
use rutent_core_host::transport::{Served, Transport, TransportTls};
use rutent_core_host::{CoreHost, Settings};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (restoring, path) = match args.as_slice() {
        [path] => (false, path),
        [verb, path] if verb == "restore" => (true, path),
        _ => {
            eprintln!("usage: rutent-core-host [restore] SETTINGS");
            return ExitCode::from(2);
        }
    };
    let settings = match Settings::read(std::path::Path::new(&path)) {
        Ok(settings) => settings,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if restoring {
        return match rutent_core_host::stores::restore(&settings) {
            Ok(restored) => {
                eprintln!("restored from the copies: {restored:?}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("the restore wrote nothing back, or stopped: {e:?}");
                ExitCode::FAILURE
            }
        };
    }
    let mut host = match CoreHost::start(&settings) {
        Ok(host) => host,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    for (provider, versions) in &host.platform_opened().held {
        eprintln!(
            "the platform holds {provider}'s releases {versions:?} until the operator confirms them"
        );
    }
    eprintln!(
        "the core host started for {}, its log at {} entries",
        host.deployment().name,
        host.log().entries().len()
    );
    let tls = match TransportTls::from_settings(&settings) {
        Ok(tls) => tls,
        Err(e) => {
            eprintln!("the transport: {e}");
            return ExitCode::FAILURE;
        }
    };
    let admission = rutent_core_host::transport::Admission::from_settings(&settings);
    let limits = rutent_core_host::transport::Limits::default();
    let (transport, asked) =
        match Transport::start_admitting(settings.transport.listen, tls, limits, admission) {
            Ok(started) => started,
            Err(e) => {
                eprintln!("the transport: {e}");
                return ExitCode::FAILURE;
            }
        };
    eprintln!("the transport listens on {}", transport.address());
    // Each call and each tick runs on this thread, and the host is looked at after each: a host whose store failed a
    // write or a sync exits here, for its supervisor to start it again on what the disk holds (R-FSYNC).
    let mut timer = Timer::new(&settings.tick);
    // A tick that hangs raises the late signal while it runs, from a thread of its own (`T-030-04`).
    let _watchdog = rutent_core_host::timer::watch(timer.running(), timer.period());
    match serve(&mut host, &asked, &mut timer, || false) {
        Served::Stopped(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
        Served::Ended => ExitCode::SUCCESS,
    }
}
