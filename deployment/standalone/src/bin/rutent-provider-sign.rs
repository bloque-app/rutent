//! `rutent-provider-sign`: a provider's statements, signed outside any run (`PROV-ADMIT` (1)). See
//! [`rutent_standalone::provider`] for the manifest.
//!
//! ```text
//! rutent-provider-sign grant|advertise|admit-release|accept MANIFEST --context FILE [--ahead SECONDS]
//! ```
//!
//! It writes the body of the operator's call on its standard output, for `rutent-core-call`'s `BODY` (`-`): `grant` for
//! `grant`, `advertise` for `advertise`, `admit-release` for `admit_release`, `accept` for `change_release`. `FILE` holds
//! the deployment's identity and protocol version (`deployment`, `protocol_version`), as a run's `harness.json` does.
//! A statement is made `SECONDS` from now: by default 0 for the grant, 3 for the advertisement after it and 4 for the
//! release assertion, and at most 300 (the catalogue's skew). Make each just before it is sent: an advertisement is accepted only made after its grant's
//! effect, and within the catalogue's skew of its receipt.
//!
//! It never prints or logs the advertising key. It exits 0 once it wrote the body, 1 where it could not (and says why
//! on its standard error), and 2 on a usage error.

use std::path::Path;
use std::process::ExitCode;

use rutent_standalone::provider::{self, Body, Context, Manifest};

const USAGE: &str = "usage: rutent-provider-sign grant|advertise|admit-release|accept MANIFEST --context FILE [--ahead SECONDS]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (body, manifest, context, ahead) = match args.as_slice() {
        [body, manifest, flag, context] if flag == "--context" => (body, manifest, context, None),
        [body, manifest, flag, context, ahead_flag, ahead]
            if flag == "--context" && ahead_flag == "--ahead" =>
        {
            let Ok(ahead) = ahead.parse::<u64>() else {
                return usage();
            };
            (body, manifest, context, Some(ahead))
        }
        _ => return usage(),
    };
    let Some(which) = Body::named(body) else {
        return usage();
    };
    let written = Manifest::read(Path::new(manifest)).and_then(|manifest| {
        let context = Context::read(Path::new(context))?;
        // The acceptance carries no statement: no key is read for it.
        if which == Body::Accept {
            return Ok(provider::acceptance(&manifest));
        }
        let key = manifest.advertising_key()?;
        provider::body(
            which,
            &manifest,
            &context,
            &key,
            ahead.unwrap_or(which.ahead()),
        )
    });
    match written {
        Ok(body) => {
            println!("{body}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("rutent-provider-sign {body}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
