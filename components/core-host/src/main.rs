//! The core host (`T-030-01`): `rutent-core-host SETTINGS`, where `SETTINGS` is the deployment's settings file.
//!
//! It starts every port, reopens Core from its log, and then holds Core for its callers. The transport that takes
//! their calls (`T-030-03`) and the timer that runs Core's schedule (`T-030-04`) are added on this binary; until then it
//! starts, reports what the platform holds for the operator, and waits to be stopped.

use std::process::ExitCode;

use rutent_core_host::{CoreHost, Settings};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        eprintln!("usage: rutent-core-host SETTINGS");
        return ExitCode::from(2);
    };
    let settings = match Settings::read(std::path::Path::new(&path)) {
        Ok(settings) => settings,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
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
    loop {
        std::thread::park();
    }
}
