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

use crate::make::{READER_BOUND, READER_HOST_OWN, READER_HOST_SETTING, READER_SUBJECT, public_key};
use crate::run::Run;
use crate::util::{Failed, base64url, failed, random, write, write_secret};

/// What records the networks added after the first start.
const ADDED: &str = "networks.added";
/// What a reader's entry must name, and may.
const REQUIRED: [&str; 7] = [
    "name", "network", "version", "identity", "trust", "program", "args",
];
const ALLOWED: [&str; 8] = [
    "name",
    "network",
    "version",
    "identity",
    "trust",
    "program",
    "args",
    "light_client",
];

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
    let seed = base64url(&random::<32>()?);
    let statement_key = public_key(&seed)?;
    reader["statement_key"] = json!(statement_key);
    readers.push(reader.clone());
    let count = readers.len() as u64;
    config["memory"]["task_bytes"] = json!(READER_HOST_OWN + count * READER_BOUND);

    let listing = json!({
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
    write_secret(&seeds_path, Value::Object(seeds).to_string().as_bytes())?;
    write(&config_path, config.to_string())?;
    Ok((
        json!({ "network": network, "listing": listing }),
        name,
        seed,
    ))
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

/// [`prepare`], then the seed put in the key store, the reader host restarted, and Core asked to list the network: what
/// Core told (`done`), also appended to `RUN/networks.added`.
///
/// # Errors
///
/// Where [`prepare`] refuses, the key store or the reader host fails, or Core doesn't carry out the listing.
pub fn add_network(run: &Run, entry: &Path) -> Result<Value, Failed> {
    let plan = run.plan()?;
    let (listing, name, seed) = prepare(run, entry)?;
    crate::keystore::write_reader_key(run, &plan, &name, &seed)?;
    crate::restart(run, crate::run::READER_HOST)?;
    let body = json!({ "role": "operator", "network": listing });
    let (answered, answer, said) = crate::operator_call(run, &plan, "list_public_network", &body)?;
    if !answered || answer.get("done").is_none() {
        return Err(format!(
            "the listing of {} wasn't carried out: {answer} {said}",
            listing["network"]
        ));
    }
    let told = json!({ "network": listing["network"], "done": answer["done"] });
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
