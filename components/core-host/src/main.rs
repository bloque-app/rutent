//! The core host (`T-030-01`): `rutent-core-host SETTINGS`, where `SETTINGS` is the deployment's settings file.
//!
//! `rutent-core-host restore SETTINGS` restores the log, the evidence store and the checkpoint store from their copies
//! onto a volume that lost them (`T-030-05`'s drill), and exits; the host is then started as on any other day, and its
//! start runs the log's own checks over what was restored before Core takes a call.
//!
//! It starts every port, reopens Core from its log, and then holds Core for its callers. The transport that takes
//! their calls (`T-030-03`) and the timer that runs Core's schedule (`T-030-04`) are added on this binary; until then it
//! starts, reports what the platform holds for the operator, and waits to be stopped.

use std::process::ExitCode;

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
    let host = match CoreHost::start(&settings) {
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
    // The seam for `T-030-03`'s transport and `T-030-04`'s timer: until they run here, Core is held and nothing calls it.
    // Each call they make is followed by a look at `CoreHost::stopped`: a host whose store failed a write or a sync
    // exits here, for its supervisor to start it again on what the disk holds (R-FSYNC).
    loop {
        if let Some(why) = host.stopped() {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
        std::thread::park();
    }
}
