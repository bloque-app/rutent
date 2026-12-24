//! The key store: the development key-store container `ci.yml` pins by digest, run through `docker` on a loopback
//! port, over plain HTTP (which the key store's settings allow on loopback, for development). Its storage is in memory,
//! so each start seeds the deployment's four keys again, from the run's seeds, at the path the core host reads:
//! `secret/data/rutent/core/keys/<deployment>/<name>`, each `{"value": seed}` (KV version 2).
//!
//! Its token is the run's (`secrets/key-store.token`), handed to the container through `docker`'s environment, never
//! on a command line, and never printed. The core host reads its keys with it.
//!
//! **The reader host's token is its own** (`T-030-07` (1), `DEC-28`, R-READER-HOST): each start writes the policy
//! [`READER_POLICY`], which reads the readers' keys under `secret/data/rutent/readers/keys/` and nothing else, no
//! default policy beside it, and makes the token `secrets/reader-host.token` names under that id with that policy
//! alone. So the reader host reaches neither the core host's keys, the log's among them, nor a provider's bucket, nor
//! the key store's own settings: the token's policy is the bound, since the reader host's facade names no secrets path.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::make::{CORE_KEYS, MOUNT, PROVIDER_KEYS, PROVIDER_SECRETS, PROVIDERS, READER_KEYS};
use crate::run::{Plan, Run};
use crate::util::{Failed, failed};

/// The development container's variable that sets its root token.
const ROOT_TOKEN_VARIABLE: &str = "VAULT_DEV_ROOT_TOKEN_ID";
/// The port the key store listens on inside its container.
const INSIDE: u16 = 8200;

/// The key store's policy for the reader host's token.
pub const READER_POLICY: &str = "rutent-reader-host";

/// The key store's policy for the providers' role's token (`T-030-02`): it reads the providers' keys and
/// secrets, which sit under one path, and nothing else.
pub const PROVIDERS_POLICY: &str = "rutent-providers";

fn token(run: &Run) -> Result<String, Failed> {
    secret(run, "secrets/key-store.token")
}

/// The reader host's token, as the run holds it.
pub fn reader_token(run: &Run) -> Result<String, Failed> {
    secret(run, "secrets/reader-host.token")
}

fn secret(run: &Run, at: &str) -> Result<String, Failed> {
    let path = run.path(at);
    Ok(std::fs::read_to_string(&path)
        .map_err(|e| failed(path.display(), e))?
        .trim()
        .to_owned())
}

fn address(plan: &Plan) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], plan.ports.key_store))
}

/// Whether the key store's container runs.
pub fn running(plan: &Plan) -> bool {
    Command::new("docker")
        .args([
            "inspect",
            "-f",
            "{{.State.Running}}",
            &plan.key_store_container,
        ])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "true")
}

/// Starts the key store's container, waits until it answers, and seeds the deployment's keys.
pub fn start(run: &Run, plan: &Plan) -> Result<(), Failed> {
    if running(plan) {
        return Err("the key store runs already".to_owned());
    }
    let token = token(run)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run.log(crate::run::KEY_STORE))
        .map_err(|e| failed("the key store's log", e))?;
    let status = Command::new("docker")
        .args([
            "run",
            "-d",
            "--rm",
            "--name",
            &plan.key_store_container,
            "-p",
        ])
        .arg(format!("{}:{INSIDE}", address(plan)))
        .args(["-e", ROOT_TOKEN_VARIABLE])
        .arg(&plan.key_store_image)
        .env(ROOT_TOKEN_VARIABLE, &token)
        .stdout(
            log.try_clone()
                .map_err(|e| failed("the key store's log", e))?,
        )
        .stderr(log)
        .status()
        .map_err(|e| failed("docker", e))?;
    if !status.success() {
        return Err(format!("docker run of the key store: {status}"));
    }
    let until = Instant::now() + Duration::from_secs(60);
    while http(plan, "GET", "/v1/sys/health", None, None).map(|(s, _)| s) != Ok(200) {
        if Instant::now() > until {
            return Err("the key store didn't answer within 60 s".to_owned());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    seed(run, plan, &token)?;
    seed_readers(run, plan, &token)?;
    confine_reader_host(run, plan, &token)?;
    seed_providers(run, plan, &token)?;
    confine_providers(run, plan, &token)
}

/// Writes each simulated provider's statement key to the key store (`T-030-02`), where the proxy resolves it: under the
/// providers' keys, the provider's name, then its public key's text. A run made without `--sim-guests` has none.
fn seed_providers(run: &Run, plan: &Plan, token: &str) -> Result<(), Failed> {
    let path = run.path("secrets/sim-providers.json");
    if !path.exists() {
        return Ok(());
    }
    let seeds: serde_json::Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(path.display(), e))?)
            .map_err(|e| failed(path.display(), e))?;
    for (provider, keys) in seeds {
        let seed = keys["statement"]
            .as_str()
            .ok_or("a provider's statement seed that is not text")?;
        let public = crate::make::public_key(seed)?;
        let credential = keys["credential"]
            .as_str()
            .ok_or("a provider's credential that is not text")?;
        for (what, target, value) in [
            (
                "key",
                format!("/v1/{MOUNT}/data/{PROVIDER_KEYS}/{provider}/{public}"),
                seed,
            ),
            (
                "credential",
                format!("/v1/{MOUNT}/data/{PROVIDER_SECRETS}/{provider}/api-key"),
                credential,
            ),
        ] {
            let body = json!({ "data": { "value": value } }).to_string();
            match http(plan, "POST", &target, Some(token), Some(&body)) {
                Ok((200 | 204, _)) => {}
                Ok((status, _)) => {
                    return Err(format!(
                        "the key store refused provider {provider}'s {what}: {status}"
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "the key store, writing provider {provider}'s {what}: {e}"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Writes [`PROVIDERS_POLICY`] and makes the providers' role's token under it alone, with the id the run holds. A run
/// made without `--sim-guests` or `--providers` has no such token, and nothing is made.
fn confine_providers(run: &Run, plan: &Plan, root: &str) -> Result<(), Failed> {
    let path = run.path("secrets/providers.token");
    if !path.exists() {
        return Ok(());
    }
    let id = secret(run, "secrets/providers.token")?;
    let policy =
        format!("path \"{MOUNT}/data/{PROVIDERS}/*\" {{\n  capabilities = [\"read\"]\n}}\n");
    let body = json!({ "policy": policy }).to_string();
    match http(
        plan,
        "PUT",
        &format!("/v1/sys/policies/acl/{PROVIDERS_POLICY}"),
        Some(root),
        Some(&body),
    ) {
        Ok((200 | 204, _)) => {}
        Ok((status, _)) => {
            return Err(format!(
                "the key store refused the providers' policy: {status}"
            ));
        }
        Err(e) => return Err(format!("the key store, writing the providers' policy: {e}")),
    }
    let body = json!({
        "id": id,
        "policies": [PROVIDERS_POLICY],
        "no_default_policy": true,
        "display_name": "providers",
        "renewable": false,
    })
    .to_string();
    match http(
        plan,
        "POST",
        "/v1/auth/token/create",
        Some(root),
        Some(&body),
    ) {
        Ok((200, _)) => Ok(()),
        Ok((status, _)) => Err(format!(
            "the key store refused the providers' token: {status}"
        )),
        Err(e) => Err(format!("the key store, making the providers' token: {e}")),
    }
}

/// Writes each listed reader's statement key to the key store (`T-030-07`), at the path the reader host resolves it
/// by: under the readers' keys, the reader's name, then its public key's text. A run that lists no reader has none.
fn seed_readers(run: &Run, plan: &Plan, token: &str) -> Result<(), Failed> {
    let path = run.path("secrets/reader-seeds.json");
    if !path.exists() {
        return Ok(());
    }
    let seeds: serde_json::Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(path.display(), e))?)
            .map_err(|e| failed(path.display(), e))?;
    for (reader, seed) in seeds {
        let seed = seed.as_str().ok_or("a reader's seed that is not text")?;
        put_reader_key(plan, token, &reader, seed)?;
    }
    Ok(())
}

/// Writes reader `reader`'s statement key `seed` to the key store, under the readers' keys, the reader's name, then its
/// public key's text.
fn put_reader_key(plan: &Plan, token: &str, reader: &str, seed: &str) -> Result<(), Failed> {
    let public = crate::make::public_key(seed)?;
    let target = format!("/v1/{MOUNT}/data/{READER_KEYS}/{reader}/{public}");
    let body = json!({ "data": { "value": seed } }).to_string();
    match http(plan, "POST", &target, Some(token), Some(&body)) {
        Ok((200 | 204, _)) => Ok(()),
        Ok((status, _)) => Err(format!(
            "the key store refused reader {reader}'s key: {status}"
        )),
        Err(e) => Err(format!("the key store, writing reader {reader}'s key: {e}")),
    }
}

/// Writes reader `reader`'s statement key `seed` to the running key store, as its start does for the readers the run
/// was made with: a reader added after the first start (`PROV-ADMIT` (2), `add-network`).
///
/// # Errors
///
/// Where the key store refuses it or can't be reached.
pub fn write_reader_key(run: &Run, plan: &Plan, reader: &str, seed: &str) -> Result<(), Failed> {
    put_reader_key(plan, &token(run)?, reader, seed)
}

/// Removes reader `reader`'s statement key `public` from the running key store, every version of it: what
/// `add-network` wrote, taken back when the add stops after it (`PROV-ADMIT` (2)). A key that isn't there is no error.
///
/// # Errors
///
/// Where the key store refuses it or can't be reached.
pub fn remove_reader_key(run: &Run, plan: &Plan, reader: &str, public: &str) -> Result<(), Failed> {
    let target = format!("/v1/{MOUNT}/metadata/{READER_KEYS}/{reader}/{public}");
    match http(plan, "DELETE", &target, Some(&token(run)?), None) {
        Ok((200 | 204 | 404, _)) => Ok(()),
        Ok((status, _)) => Err(format!(
            "the key store refused to remove reader {reader}'s key: {status}"
        )),
        Err(e) => Err(format!(
            "the key store, removing reader {reader}'s key: {e}"
        )),
    }
}

/// Writes [`READER_POLICY`] and makes the reader host's token under it alone, with the id the run holds.
fn confine_reader_host(run: &Run, plan: &Plan, root: &str) -> Result<(), Failed> {
    let policy =
        format!("path \"{MOUNT}/data/{READER_KEYS}/*\" {{\n  capabilities = [\"read\"]\n}}\n");
    let body = json!({ "policy": policy }).to_string();
    match http(
        plan,
        "PUT",
        &format!("/v1/sys/policies/acl/{READER_POLICY}"),
        Some(root),
        Some(&body),
    ) {
        Ok((200 | 204, _)) => {}
        Ok((status, _)) => {
            return Err(format!(
                "the key store refused the reader host's policy: {status}"
            ));
        }
        Err(e) => {
            return Err(format!(
                "the key store, writing the reader host's policy: {e}"
            ));
        }
    }
    let body = json!({
        "id": reader_token(run)?,
        "policies": [READER_POLICY],
        "no_default_policy": true,
        "display_name": "reader-host",
        "renewable": false,
    })
    .to_string();
    match http(
        plan,
        "POST",
        "/v1/auth/token/create",
        Some(root),
        Some(&body),
    ) {
        Ok((200, _)) => Ok(()),
        Ok((status, _)) => Err(format!(
            "the key store refused the reader host's token: {status}"
        )),
        Err(e) => Err(format!(
            "the key store, making the reader host's token: {e}"
        )),
    }
}

/// What the key store answers `method` on `target` (under `/v1/`) with the reader host's token: its status alone,
/// never the body, so no key is printed (the harness's probe of the token's reach, `T-030-07` (1)).
///
/// # Errors
///
/// Where the run holds no such token, or the key store answers nothing.
pub fn as_reader_host(run: &Run, method: &str, target: &str) -> Result<u16, Failed> {
    if !target.starts_with("/v1/") {
        return Err(format!("{target} is not under /v1/"));
    }
    let body = (method != "GET").then_some(r#"{"data":{"value":"probe"}}"#);
    http(
        &run.plan()?,
        method,
        target,
        Some(&reader_token(run)?),
        body,
    )
    .map(|(status, _)| status)
}

/// Writes each of the deployment's keys to the key store.
/// Writes every key of the run's seeds to the key store again, under the run's name: the run's own keys back in place
/// after the harness's fault (`T-030-09`'s `own-identity`).
pub fn reseed(run: &Run, plan: &Plan) -> Result<(), Failed> {
    seed(run, plan, &token(run)?)
}

/// Writes `seed` as the run's key `name`, under the run's name: the harness's fault of a key another deployment holds
/// (`T-030-09`'s `take-identity key`).
pub fn write_key(run: &Run, plan: &Plan, name: &str, seed: &str) -> Result<(), Failed> {
    let target = format!("/v1/{MOUNT}/data/{CORE_KEYS}/{}/{name}", plan.name);
    let body = json!({ "data": { "value": seed } }).to_string();
    match http(plan, "POST", &target, Some(&token(run)?), Some(&body)) {
        Ok((200 | 204, _)) => Ok(()),
        Ok((status, _)) => Err(format!("the key store refused key {name}: {status}")),
        Err(e) => Err(format!("the key store, writing key {name}: {e}")),
    }
}

fn seed(run: &Run, plan: &Plan, token: &str) -> Result<(), Failed> {
    let path = run.path("secrets/seeds.json");
    let seeds: serde_json::Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| failed(path.display(), e))?)
            .map_err(|e| failed(path.display(), e))?;
    for (name, seed) in seeds {
        let target = format!("/v1/{MOUNT}/data/{CORE_KEYS}/{}/{name}", plan.name);
        let body = json!({ "data": { "value": seed } }).to_string();
        match http(plan, "POST", &target, Some(token), Some(&body)) {
            Ok((200 | 204, _)) => {}
            Ok((status, _)) => return Err(format!("the key store refused key {name}: {status}")),
            Err(e) => return Err(format!("the key store, writing key {name}: {e}")),
        }
    }
    Ok(())
}

/// Stops the key store's container, which removes it and what it held.
pub fn stop(plan: &Plan) -> Result<(), Failed> {
    let status = Command::new("docker")
        .args(["rm", "-f", &plan.key_store_container])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| failed("docker", e))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("docker rm of the key store: {status}"))
    }
}

/// One HTTP/1.0 request to the key store: its status and body.
fn http(
    plan: &Plan,
    method: &str,
    target: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), Failed> {
    let mut stream = TcpStream::connect_timeout(&address(plan), Duration::from_secs(2))
        .map_err(|e| failed("the key store", e))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| failed("the key store", e))?;
    let body = body.unwrap_or_default();
    let mut request = format!(
        "{method} {target} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(token) = token {
        request.push_str(&format!("X-Vault-Token: {token}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream
        .write_all(request.as_bytes())
        .map_err(|e| failed("the key store", e))?;
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .map_err(|e| failed("the key store", e))?;
    let text = String::from_utf8_lossy(&answer);
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("the key store's answer has no status")?;
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    Ok((status, body))
}
