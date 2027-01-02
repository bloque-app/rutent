//! `rutent-cutover`: the protocol cutover runner (`T-030-08`; `REQ-PRT-2`, `REQ-PRT-4`). See `deployment/cutover/` and
//! the crate's library.
//!
//! ```text
//! rutent-cutover check CHANGELOG VERSION
//! rutent-cutover set CHANGELOG --to NEW --from OLD --cutover DATE CALL
//! rutent-cutover report --to NEW CALL
//!
//! CALL: --core-call BIN --root ROOT --chain CHAIN --key KEY --host NAME --at ADDRESS
//! ```
//!
//! - `check` holds `VERSION`'s entry in `CHANGELOG` to the rule that each change says whether a party may ignore it.
//! - `set` checks `NEW`'s entry first, and only then sets `OLD`'s cutover to `DATE` (RFC 3339 UTC) through the operator's
//!   command, `set_setting`, which policy decides and the log records (`T-030-03`): the older version stays in force
//!   until the date, and a statement under it is void from then on.
//! - `report` reads the versions providers advertise (`read_advertised_versions`) and writes every provider not yet at
//!   `NEW`. It is one run: the deployment's scheduler runs it daily until the date and once after it (`T-030-12`
//!   writes the timer; `T-033-01`'s runbook names it), and the core host signals a day without one.
//!
//! The calls go through the release command line `rutent-core-call` (`BIN`), as the operator's login whose
//! certificate and key are `CHAIN` and `KEY`. It exits 0 where it did what it was asked, 1 where it was refused or
//! Core didn't carry the call out, and 2 on a usage error.

use std::path::PathBuf;
use std::process::{Command, ExitCode};

use serde_json::{Value, json};

fn usage() -> ExitCode {
    eprintln!(
        "usage: rutent-cutover check CHANGELOG VERSION\n       rutent-cutover set CHANGELOG --to NEW --from OLD \
         --cutover DATE CALL\n       rutent-cutover report --to NEW CALL\nCALL: --core-call BIN --root ROOT --chain \
         CHAIN --key KEY --host NAME --at ADDRESS"
    );
    ExitCode::from(2)
}

/// How the runner reaches Core's transport: the release command line and the operator's credentials.
struct Call {
    bin: PathBuf,
    flags: Vec<String>,
}

impl Call {
    /// Calls `call` with `body`: the answer's `done` value, or why not.
    fn done(&self, call: &str, body: &Value) -> Result<Value, String> {
        let out = Command::new(&self.bin)
            .args(&self.flags)
            .arg(call)
            .arg(body.to_string())
            .output()
            .map_err(|e| format!("{}: {e}", self.bin.display()))?;
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        if !out.status.success() {
            return Err(format!(
                "{call}: the transport answered nothing or refused: {answer} {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        answer
            .get("done")
            .cloned()
            .ok_or_else(|| format!("{call} was not carried out: {answer}"))
    }
}

/// Takes the named flags out of `args`, each once; whatever is left over is refused.
fn flags(
    args: &[String],
    names: &[&str],
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut taken = std::collections::BTreeMap::new();
    let mut at = 0;
    while at < args.len() {
        let name = &args[at];
        if !names.contains(&name.as_str()) {
            return Err(format!("unknown argument {name}"));
        }
        let value = args
            .get(at + 1)
            .ok_or_else(|| format!("{name} needs a value"))?;
        if taken.insert(name.clone(), value.clone()).is_some() {
            return Err(format!("{name} given twice"));
        }
        at += 2;
    }
    Ok(taken)
}

const CALL_FLAGS: [&str; 6] = [
    "--core-call",
    "--root",
    "--chain",
    "--key",
    "--host",
    "--at",
];

fn call_of(taken: &mut std::collections::BTreeMap<String, String>) -> Result<Call, String> {
    let bin = taken
        .remove("--core-call")
        .ok_or("--core-call is required")?
        .into();
    let mut flags = Vec::new();
    for name in &CALL_FLAGS[1..] {
        let value = taken
            .remove(*name)
            .ok_or_else(|| format!("{name} is required"))?;
        flags.extend([(*name).to_owned(), value]);
    }
    Ok(Call { bin, flags })
}

fn checked(changelog: &str, version: &str) -> Result<(), String> {
    let text = std::fs::read_to_string(changelog).map_err(|e| format!("{changelog}: {e}"))?;
    match rutent_cutover::check_entry(&text, version) {
        Ok(changes) => {
            println!("{version}: each of its {changes} changes says whether a party may ignore it");
            Ok(())
        }
        Err(refused) => Err(format!(
            "{version}'s entry is refused:\n{}",
            refused.join("\n")
        )),
    }
}

fn run(args: &[String]) -> Result<(), Result<String, String>> {
    let usage_error = |why: String| Err(Ok(why));
    match args.first().map(String::as_str) {
        Some("check") => match &args[1..] {
            [changelog, version] => checked(changelog, version).map_err(Err),
            _ => usage_error("check takes CHANGELOG VERSION".to_owned()),
        },
        Some("set") => {
            let Some(changelog) = args.get(1) else {
                return usage_error("set takes CHANGELOG first".to_owned());
            };
            let mut names = vec!["--to", "--from", "--cutover"];
            names.extend(CALL_FLAGS);
            let mut taken = flags(&args[2..], &names).map_err(Ok)?;
            let mut need = |name: &str| {
                taken
                    .remove(name)
                    .ok_or_else(|| Ok(format!("{name} is required")))
            };
            let (new, old, date) = (need("--to")?, need("--from")?, need("--cutover")?);
            let call = call_of(&mut taken).map_err(Ok)?;
            checked(changelog, &new).map_err(Err)?;
            let done = call
                .done(
                    "set_setting",
                    &json!({
                        "role": "operator",
                        "setting": { "setting": "cutover", "version": old, "cutover": date },
                    }),
                )
                .map_err(Err)?;
            println!("{old} is in force until {date}, then void; {new} is current: {done}");
            Ok(())
        }
        Some("report") => {
            let mut names = vec!["--to"];
            names.extend(CALL_FLAGS);
            let mut taken = flags(&args[1..], &names).map_err(Ok)?;
            let new = taken
                .remove("--to")
                .ok_or_else(|| Ok("--to is required".to_owned()))?;
            let call = call_of(&mut taken).map_err(Ok)?;
            let done = call
                .done("read_advertised_versions", &json!({ "role": "operator" }))
                .map_err(Err)?;
            let report = rutent_cutover::Report::of(&done, &new).map_err(Err)?;
            print!("{}", report.render());
            Ok(())
        }
        _ => usage_error("no such command".to_owned()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Ok(why)) => {
            eprintln!("rutent-cutover: {why}");
            usage()
        }
        Err(Err(why)) => {
            eprintln!("rutent-cutover: {why}");
            ExitCode::FAILURE
        }
    }
}
