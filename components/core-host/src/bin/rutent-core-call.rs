//! The staff's command-line client for Core's transport (`T-030-03`, `REQ-OPS-5`): one call, on the same contract an
//! agent sends as plain HTTPS.
//!
//! `rutent-core-call --root ROOT --chain CHAIN --key KEY --host NAME --at ADDRESS CALL [BODY]`
//!
//! - `ROOT` is the operator's root (PEM); `CHAIN` the caller's certificate and its intermediate, and `KEY` its key,
//!   issued under the operator's CA for the caller's login;
//! - `NAME` is the core host's name on its certificate, `ADDRESS` where it listens;
//! - `CALL` is the call (`set_setting`, `read_trail`, ...), and `BODY` its JSON body, or `-` (the default) to read it
//!   from the standard input.
//!
//! It prints the answer's body, and exits 0 where Core answered (status 200), 1 where the transport refused the call or
//! answered nothing, and 2 on a usage error.

use std::io::Read as _;
use std::process::ExitCode;

use rutent_core_host::transport::client::Client;

fn usage() -> ExitCode {
    eprintln!(
        "usage: rutent-core-call --root ROOT --chain CHAIN --key KEY --host NAME --at ADDRESS CALL [BODY|-]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut root, mut chain, mut key, mut host, mut at) = (None, None, None, None, None);
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "--root" => &mut root,
            "--chain" => &mut chain,
            "--key" => &mut key,
            "--host" => &mut host,
            "--at" => &mut at,
            _ => {
                rest.push(arg);
                continue;
            }
        };
        *slot = args.next();
    }
    let (Some(root), Some(chain), Some(key), Some(host), Some(at)) = (root, chain, key, host, at)
    else {
        return usage();
    };
    let (call, body) = match rest.as_slice() {
        [call] => (call.clone(), "-".to_owned()),
        [call, body] => (call.clone(), body.clone()),
        _ => return usage(),
    };
    let Ok(address) = at.parse() else {
        return usage();
    };
    let body = if body == "-" {
        let mut text = String::new();
        if std::io::stdin().read_to_string(&mut text).is_err() {
            return usage();
        }
        text
    } else {
        body
    };
    let read = |path: &str| std::fs::read(path).map_err(|e| eprintln!("{path}: {e}"));
    let (Ok(root), Ok(chain), Ok(key)) = (read(&root), read(&chain), read(&key)) else {
        return ExitCode::from(2);
    };
    let client = match Client::new(&root, &chain, &key) {
        Ok(client) => client,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match client.call(address, &host, &call, body.as_bytes()) {
        Ok((status, answer)) => {
            println!("{}", String::from_utf8_lossy(&answer));
            if status == 200 {
                ExitCode::SUCCESS
            } else {
                eprintln!("the transport answered {status}");
                if status == 503 {
                    // Core may still carry the call out: it is in Core's queue (`transport::ANSWER`).
                    eprintln!(
                        "the call may still be carried out: read the trail before sending it again"
                    );
                }
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("no answer: {e}");
            ExitCode::FAILURE
        }
    }
}
