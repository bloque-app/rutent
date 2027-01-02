//! A network added to a run after its first start (`PROV-ADMIT` (2)): `rutent-standalone add-network RUN READER-ENTRY`.
//! A run lists the networks of the list it was made with at its first start alone ([`crate::list_networks`]); a network
//! a provider needs later (a real provider's chains, joined with `join-provider`) is added here, as the operator adds one
//! to a running deployment.
//!
//! `READER-ENTRY` is a JSON file holding one reader as the reader host's configuration names it, without its statement
//! key: `name`, `network`, `version`, `identity`, `trust`, `program` and `args` (and `light_client` for a light client).
//! The run makes the reader's statement key: its seed goes under the run's secrets and into the key store, where the
//! reader host resolves it, and its public half into the reader's entry and the network's listing.
//!
//! In order: the entry and its seed are written ([`prepare`]), the seed is put in the key store, the reader host is
//! restarted on the new configuration, and Core is asked to list the network (`list_public_network`, through the
//! transport as the operator). Core's answer says whether the reader started: a reader that fails Core's start-up
//! check is listed `not_started` (`DEC-28`). What Core told is printed and recorded in `RUN/networks.added`.

use std::path::Path;

use serde_json::{Value, json};

use crate::make::{
    READER_BOUND, READER_HOST_OWN, READER_HOST_SETTING, READER_SUBJECT, STAND_INS, public_key,
};
use crate::networks::{SIM_KREIVO_READER, SIMULATED};
use crate::run::Run;
use crate::util::{Failed, base64url, failed, random, write, write_secret};

/// What records the networks added after the first start.
const ADDED: &str = "networks.added";
/// What a reader's entry must name, and may.
const REQUIRED: [&str; 7] = [
    "name", "network", "version", "identity", "trust", "program", "args",
];
const ALLOWED: [&str; 10] = [
    "name",
    "network",
    "version",
    "identity",
    "trust",
    "program",
    "args",
    "light_client",
    "assets",
    "note",
];

/// The file name `program` is given by, and the one of the file it leads to once every link is followed.
fn file_names(program: &Path) -> Vec<String> {
    let followed = std::fs::canonicalize(program).ok();
    [Some(program), followed.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

/// Refuses `program` unless its bytes are still the ones `make` hashed into the run's stand-ins.
fn as_hashed(run: &Run, program: &Path) -> Result<(), Failed> {
    let manifest = run.path(STAND_INS);
    let listed: Value = serde_json::from_slice(
        &std::fs::read(&manifest).map_err(|e| failed(manifest.display(), e))?,
    )
    .map_err(|e| failed(manifest.display(), e))?;
    let path = std::fs::canonicalize(program).map_err(|e| failed(program.display(), e))?;
    let bytes = std::fs::read(&path).map_err(|e| failed(path.display(), e))?;
    let now = json!(crate::util::sha256(&bytes));
    let held = listed["stand_ins"].as_array().is_some_and(|all| {
        all.iter()
            .any(|s| s["path"] == json!(path) && s["sha256"] == now)
    });
    if !held {
        return Err(format!(
            "{}: not the bytes the run hashed ({STAND_INS})",
            program.display()
        ));
    }
    Ok(())
}

/// Whether `program` is a binary of the release in `bin`: an absolute path straight under it, with no `.` or `..`, and,
/// where it exists, still under it once every link is followed.
fn in_the_release(bin: &Path, program: &str) -> Result<(), Failed> {
    let path = Path::new(program);
    let plain = path.is_absolute()
        && path.components().all(|c| {
            matches!(
                c,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        });
    // By the name given and by the file a link leads to.
    if file_names(path)
        .iter()
        .any(|file| file.starts_with("sim-") || file.starts_with("sim_"))
    {
        return Err(format!(
            "{program} is a simulated program, which a production-profile run never runs"
        ));
    }
    let outside = || {
        format!(
            "{program} isn't a binary of the run's release ({}): a production-profile run runs release binaries alone",
            bin.display()
        )
    };
    if !plain || path.parent() != Some(bin) {
        return Err(outside());
    }
    if path.exists() {
        let followed = std::fs::canonicalize(path).map_err(|e| failed(program, e))?;
        let release = std::fs::canonicalize(bin).map_err(|e| failed(bin.display(), e))?;
        if followed.parent() != Some(release.as_path()) {
            return Err(outside());
        }
    }
    Ok(())
}

/// The reader `entry` names, written into the run: its entry, with a statement key the run makes, in the reader host's
/// configuration (and the host's memory grown for one more reader), and its seed under the run's secrets. The network's
/// listing for `list_public_network`, and the reader's name and seed.
///
/// # Errors
///
/// Where the entry isn't one reader's, names a statement key, names a reader or network the run already has, or the
/// run's files can't be read or written. Nothing is written then.
pub fn prepare(run: &Run, entry: &Path) -> Result<(Value, String, String), Failed> {
    let mut reader: Value =
        serde_json::from_slice(&std::fs::read(entry).map_err(|e| failed(entry.display(), e))?)
            .map_err(|e| failed(entry.display(), e))?;
    let fields = reader
        .as_object()
        .ok_or_else(|| format!("{}: not a reader's entry", entry.display()))?;
    if fields.contains_key("statement_key") {
        return Err(format!(
            "{}: names a statement key: the run makes the reader's own",
            entry.display()
        ));
    }
    if let Some(missing) = REQUIRED.iter().find(|f| !fields.contains_key(**f)) {
        return Err(format!("{}: names no {missing}", entry.display()));
    }
    if let Some(unknown) = fields.keys().find(|f| !ALLOWED.contains(&f.as_str())) {
        return Err(format!("{}: unknown field {unknown}", entry.display()));
    }
    let plan = run.plan()?;
    let program = Path::new(reader["program"].as_str().unwrap_or_default());
    // The simulated reader of Kreivo is the run's own program alone, at the path the run was made with: its bytes are the
    // ones the run hashed, and its entry says what it is. Every other program is held to the run's rule below.
    let own = plan
        .sim_kreivo
        .as_ref()
        .is_some_and(|s| s.program == program);
    if own {
        as_hashed(run, program)?;
        if reader["note"].as_str() != Some(SIMULATED) {
            return Err(format!(
                "{}: its note says what it is: `{SIMULATED}`",
                entry.display()
            ));
        }
    } else if file_names(program)
        .iter()
        .any(|name| name == SIM_KREIVO_READER)
    {
        return Err(format!(
            "{}: {SIM_KREIVO_READER} runs only in a run made with --sim-kreivo-reader, from the run's own program path",
            entry.display()
        ));
    }
    // A production-profile run runs release binaries alone (the engineer's review of #607): no stand-ins manifest, and
    // a program in the run's release directory. So does every program of a run with the simulated reader of Kreivo but
    // that reader.
    if !own && plan.sim_reader.is_none() {
        crate::no_stand_ins(run, &plan)?;
        in_the_release(
            &plan.bin,
            reader["program"]
                .as_str()
                .ok_or("a program that is not text")?,
        )?;
    }
    let name = reader["name"]
        .as_str()
        .ok_or("a reader's name that is not text")?
        .to_owned();
    let network = reader["network"]
        .as_str()
        .ok_or("a network that is not text")?
        .to_owned();

    let config_path = run.path("reader-host.json");
    let mut config: Value = serde_json::from_slice(
        &std::fs::read(&config_path).map_err(|e| failed(config_path.display(), e))?,
    )
    .map_err(|e| failed(config_path.display(), e))?;
    let readers = config["readers"]
        .as_array_mut()
        .ok_or("the reader host's configuration lists no readers")?;
    if readers
        .iter()
        .any(|r| r["name"] == name.as_str() || r["network"] == network.as_str())
    {
        return Err(format!(
            "the run already has a reader {name} or the network {network}"
        ));
    }
    // The network's spellings of the route assets, which its listing carries so its reader can match a movement
    // (`T-031-09`): not the reader's own configuration, so taken out of the entry the reader host is given.
    let assets = reader
        .as_object_mut()
        .and_then(|fields| fields.remove("assets"));
    // What the entry says the program is, for the run's record: not the reader host's configuration either.
    let note = reader
        .as_object_mut()
        .and_then(|fields| fields.remove("note"));
    let seed = base64url(&random::<32>()?);
    let statement_key = public_key(&seed)?;
    reader["statement_key"] = json!(statement_key);
    readers.push(reader.clone());
    let count = readers.len() as u64;
    config["memory"]["task_bytes"] = json!(READER_HOST_OWN + count * READER_BOUND);

    let mut listing = json!({
        "identity": reader["identity"],
        "endpoint": { "host_setting": READER_HOST_SETTING, "reader": name },
        "reader": {
            "ca": { "algorithm": "sha-256", "value": root_digest(run)? },
            "subject_name": READER_SUBJECT,
            "statement_key": statement_key,
        },
        "version": reader["version"],
        "trust": reader["trust"],
    });
    if let Some(assets) = assets.filter(|a| a.as_object().is_some_and(|m| !m.is_empty())) {
        listing["assets"] = assets;
    }

    // The seed beside the others, the owner's alone; then the configuration the reader host starts on.
    let seeds_path = run.path("secrets/reader-seeds.json");
    let mut seeds: serde_json::Map<String, Value> = if seeds_path.exists() {
        serde_json::from_slice(
            &std::fs::read(&seeds_path).map_err(|e| failed(seeds_path.display(), e))?,
        )
        .map_err(|e| failed(seeds_path.display(), e))?
    } else {
        serde_json::Map::new()
    };
    seeds.insert(name.clone(), json!(seed));
    let seeds_before = std::fs::read(&seeds_path).ok();
    write_secret(&seeds_path, Value::Object(seeds).to_string().as_bytes())?;
    if let Err(e) = write(&config_path, config.to_string()) {
        // Nothing half-written: the seeds as they were.
        let back = match &seeds_before {
            Some(bytes) => write_secret(&seeds_path, bytes),
            None => std::fs::remove_file(&seeds_path).map_err(|e| failed(seeds_path.display(), e)),
        };
        return Err(match back {
            Ok(()) => format!("{e}; the seeds put back"),
            Err(back) => format!("{e}; the seeds couldn't be put back: {back}"),
        });
    }
    let mut told = json!({ "network": network, "listing": listing });
    if let Some(note) = note {
        told["note"] = note;
    }
    Ok((told, name, seed))
}

/// The SHA-256 of the run's root certificate's DER, as a listing names the CA the reader's leaf chains to.
fn root_digest(run: &Run) -> Result<String, Failed> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject as _;
    let path = run.path("ca/root.pem");
    let root = CertificateDer::pem_file_iter(&path)
        .map_err(|e| failed(path.display(), e))?
        .next()
        .ok_or_else(|| format!("{}: no certificate", path.display()))?
        .map_err(|e| failed(path.display(), e))?;
    Ok(crate::util::sha256(root.as_ref()))
}

/// What `add-network` changes in the run's files, as they were before it: put back when it stops after [`prepare`].
struct Before {
    config: Vec<u8>,
    seeds: Option<Vec<u8>>,
    reader_ran: bool,
}

/// How far an add got after [`prepare`]: what a roll-back takes back.
#[derive(Default)]
struct Reached {
    key_written: bool,
    reader_restarted: bool,
}

/// [`prepare`], then the seed put in the key store, the reader host restarted, and Core asked to list the network: what
/// Core told (`done`), also appended to `RUN/networks.added`.
///
/// An add that stops after [`prepare`] (the key store, the reader host or Core's listing) is rolled back: the reader
/// host's configuration and the readers' seeds are put back as they were, the key written is removed from the key
/// store, and the reader host, if it was restarted, is restarted on its old configuration. So the same entry can be
/// added again once the cause is fixed.
///
/// # Errors
///
/// Where [`prepare`] refuses, the key store or the reader host fails, or Core doesn't carry out the listing: the step
/// it stopped at, and what was rolled back (or what of the roll-back failed).
pub fn add_network(run: &Run, entry: &Path) -> Result<Value, Failed> {
    let plan = run.plan()?;
    let config_path = run.path("reader-host.json");
    let seeds_path = run.path("secrets/reader-seeds.json");
    let before = Before {
        config: std::fs::read(&config_path).map_err(|e| failed(config_path.display(), e))?,
        seeds: std::fs::read(&seeds_path).ok(),
        reader_ran: crate::runs(run, crate::run::READER_HOST).unwrap_or(false),
    };
    let (listing, name, seed) =
        prepare(run, entry).map_err(|e| format!("add-network stopped at prepare: {e}"))?;
    let mut reached = Reached::default();
    let told = match list(run, &plan, &listing, &name, &seed, &mut reached) {
        Ok(told) => told,
        Err(e) => return Err(roll_back(run, &plan, &before, &reached, &name, &seed, e)),
    };
    // Core listed it: from here nothing is rolled back.
    let path = run.path(ADDED);
    let mut added: Vec<Value> = if path.exists() {
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(ADDED, e))?)
            .map_err(|e| failed(ADDED, e))?
    } else {
        Vec::new()
    };
    added.push(told.clone());
    write(
        &path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&added).map_err(|e| failed(ADDED, e))?
        ),
    )?;
    Ok(told)
}

/// What Core is sent of what [`prepare`] made: the network and its listing alone, never the entry's note.
fn to_core(prepared: &Value) -> Value {
    let network = json!({ "network": prepared["network"], "listing": prepared["listing"] });
    json!({ "role": "operator", "network": network })
}

/// The steps after [`prepare`], each failure naming its step.
fn list(
    run: &Run,
    plan: &crate::run::Plan,
    listing: &Value,
    name: &str,
    seed: &str,
    reached: &mut Reached,
) -> Result<Value, Failed> {
    fn stopped(step: &'static str) -> impl Fn(Failed) -> Failed {
        move |e| format!("add-network stopped at {step}: {e}")
    }
    crate::keystore::write_reader_key(run, plan, name, seed).map_err(stopped("key store"))?;
    reached.key_written = true;
    reached.reader_restarted = true;
    crate::restart(run, crate::run::READER_HOST).map_err(stopped("reader host"))?;
    let body = to_core(listing);
    // An answer that never came back (the client failed, or said nothing Core answers) doesn't say Core didn't list
    // it: the roll-back below still runs, and the operator is told to look first.
    const MAY_HAVE: &str = "Core may have listed it; check its networks before adding it again";
    let (answered, answer, said) = crate::operator_call(run, plan, "list_public_network", &body)
        .map_err(|e| format!("add-network stopped at listing: {e}; {MAY_HAVE}"))?;
    if !answered || !answer["done"].is_object() {
        let lost = if answer.is_null() {
            format!("; {MAY_HAVE}")
        } else {
            String::new()
        };
        return Err(format!(
            "add-network stopped at listing: the listing of {} wasn't carried out: {answer} {said}{lost}",
            listing["network"]
        ));
    }
    let mut told = json!({ "network": listing["network"], "done": answer["done"] });
    if !listing["note"].is_null() {
        told["note"] = listing["note"].clone();
    }
    Ok(told)
}

/// Takes back what an add that stopped after [`prepare`] changed, and says so after `cause`.
fn roll_back(
    run: &Run,
    plan: &crate::run::Plan,
    before: &Before,
    reached: &Reached,
    name: &str,
    seed: &str,
    cause: Failed,
) -> Failed {
    let mut undone = Vec::new();
    let mut failures = Vec::new();
    let config_path = run.path("reader-host.json");
    let seeds_path = run.path("secrets/reader-seeds.json");
    match write(&config_path, &before.config) {
        Ok(()) => undone.push("reader-host.json restored".to_owned()),
        Err(e) => failures.push(e),
    }
    let seeds = match &before.seeds {
        Some(seeds) => write_secret(&seeds_path, seeds),
        None => std::fs::remove_file(&seeds_path).map_err(|e| failed(seeds_path.display(), e)),
    };
    match seeds {
        Ok(()) => undone.push("reader-seeds.json restored".to_owned()),
        Err(e) => failures.push(e),
    }
    if reached.key_written {
        let public = public_key(seed).unwrap_or_default();
        match crate::keystore::remove_reader_key(run, plan, name, &public) {
            Ok(()) => undone.push(format!("key {public} removed from the key store")),
            Err(e) => failures.push(e),
        }
    }
    if reached.reader_restarted {
        let restarted = if before.reader_ran {
            crate::restart(run, crate::run::READER_HOST)
        } else if crate::runs(run, crate::run::READER_HOST).unwrap_or(false) {
            crate::kill(run, crate::run::READER_HOST, libc::SIGTERM)
        } else {
            Ok(())
        };
        match restarted {
            Ok(()) => undone.push("the reader host on its old configuration".to_owned()),
            Err(e) => failures.push(e),
        }
    }
    let mut said = format!("{cause}; rolled back: {}", undone.join(", "));
    if !failures.is_empty() {
        said.push_str(&format!("; the roll-back failed: {}", failures.join("; ")));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    // verifies: DEC-28
    #[test]
    fn core_is_sent_the_network_and_its_listing_without_the_entrys_note() {
        let prepared =
            json!({ "network": "n", "listing": { "version": "0.1.0" }, "note": SIMULATED });
        assert_eq!(
            to_core(&prepared),
            json!({ "role": "operator", "network": { "network": "n", "listing": { "version": "0.1.0" } } })
        );
    }

    // verifies: DEC-28
    #[test]
    fn a_link_in_the_release_under_another_name_hides_no_sim_program() {
        let bin = std::env::temp_dir().join(format!("rutent-add-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("sim_reader"), b"a simulated reader").unwrap();
        std::os::unix::fs::symlink(bin.join("sim_reader"), bin.join("rutent-other-reader"))
            .unwrap();
        let link = bin.join("rutent-other-reader");
        assert!(in_the_release(&bin, link.to_str().unwrap()).is_err());
    }

    // verifies: DEC-28
    #[test]
    fn a_production_profile_run_refuses_a_sim_program_even_beside_its_release_binaries() {
        let bin = Path::new("/release/bin");
        assert!(in_the_release(bin, "/release/bin/rutent-evm-reader").is_ok());
        for program in ["/release/bin/sim-kreivo-reader", "/release/bin/sim_reader"] {
            assert!(in_the_release(bin, program).is_err(), "{program}");
        }
    }
}
