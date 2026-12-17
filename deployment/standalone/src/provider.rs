//! A provider's statements, signed outside any run (`PROV-ADMIT` (1)): the bodies of the operator's four calls that
//! bring a provider in, `grant`, `advertise`, `admit_release` and `change_release` (accept), made from the provider's
//! manifest, its two binaries and its advertising key, in exactly the form the core host takes them. Where the
//! harness's `sim.rs` signs for the simulated providers alone, this signs for any provider: `rutent-provider-sign`
//! writes each body for `rutent-core-call` against any deployment.
//!
//! A statement is signed as the contracts' signing rule gives: Ed25519 over the RFC 8785 canonical form of the
//! envelope without its signature's value. [`canonical`] writes that form for what a statement here holds, and refuses
//! what it could not write exactly (a number that isn't an integer a double holds exactly, a noncharacter), never
//! repairing it. This crate links no crate of rutent's, so the canonical encoder is its own, kept to that subset.
//!
//! The advertising key is read from a file only its owner can read, and is never printed, logged or put in an error.
//!
//! # The manifest
//!
//! A JSON file; its paths are relative to its own directory:
//!
//! ```json
//! {
//!   "provider": "evm-dollar-path",
//!   "advertising_key": "keys/advertising",
//!   "advertisement": { "provider": "…", "publisher": "…", "version": "…", "keys": [ the statement key ],
//!                      "offers": {…}, "declarations": {…}, "private_nodes": […] },
//!   "declaration": { the module's declaration, as the release assertion carries it },
//!   "parts": { "sandboxed": "guests/sandboxed.wasm", "outside": "guests/outside.wasm" },
//!   "terms": { the grant's terms, as the operator states them },
//!   "evidence_floors": [ { "tuple": {…}, "grade": 3 } ]
//! }
//! ```
//!
//! The advertising key's file holds its Ed25519 seed, 32 bytes in unpadded base64url, as a run's seeds' file does. The
//! advertisement is the statement without its advertising key: the key's public half is put first in its `keys` here.
//! The declaration must name the manifest's provider and one of the advertisement's statement keys.

use std::path::{Path, PathBuf};

use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::util::{Failed, base64url, failed, now, rfc3339, sha256};

/// The shapes the statements carry, as the contracts name them.
const ADVERTISEMENT_SHAPE: &str = "urn:rutent:provider-role:advertisement";
const RELEASE_ASSERTION_SHAPE: &str = "urn:rutent:module-interface:release-assertion";
/// The role the operator calls in.
const OPERATOR: &str = "operator";
/// The largest integer a double holds exactly, and so the largest RFC 8785 writes as the integer it is.
const EXACT: u64 = 1 << 53;
/// The furthest ahead of now a statement is made, in seconds: the catalogue's clock skew (`prov`'s
/// `DEFAULT_CLOCK_SKEW_SECONDS`), past which Core refuses it as made in the future.
pub const MAX_AHEAD: u64 = 300;

/// A provider's manifest: what it states, what it releases, and where its key and binaries are.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The provider's identifier.
    pub provider: String,
    /// Its advertising key's file, as the manifest names it.
    advertising_key: PathBuf,
    /// Its advertisement's statement, without the advertising key.
    pub advertisement: Value,
    /// Its module's declaration.
    pub declaration: Value,
    /// Its two binaries' files.
    parts: Parts,
    /// The grant's terms.
    #[serde(default)]
    pub terms: Option<Value>,
    /// The evidence floors set on its tuples once it is granted: each `set_setting`'s `evidence_floor` without its name.
    #[serde(default)]
    pub evidence_floors: Vec<Value>,
    /// The manifest's directory, which its paths are relative to.
    #[serde(skip)]
    dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Parts {
    sandboxed: PathBuf,
    outside: PathBuf,
}

impl Manifest {
    /// The manifest at `path`, checked: its declaration names its provider, at a version, with one of its
    /// advertisement's statement keys.
    ///
    /// # Errors
    ///
    /// Where it can't be read, isn't a manifest, or doesn't hold together.
    pub fn read(path: &Path) -> Result<Manifest, Failed> {
        let bytes = std::fs::read(path).map_err(|e| failed(path.display(), e))?;
        let mut manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|e| failed(path.display(), e))?;
        manifest.dir = path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        manifest
            .check()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), Failed> {
        let named =
            |value: &Value, at: &str| value.pointer(at).and_then(Value::as_str).map(str::to_owned);
        if named(&self.advertisement, "/provider").as_deref() != Some(&self.provider) {
            return Err(format!("the advertisement is not {}'s", self.provider));
        }
        if named(&self.declaration, "/provider").as_deref() != Some(&self.provider) {
            return Err(format!("the declaration is not {}'s", self.provider));
        }
        if named(&self.declaration, "/version").is_none() {
            return Err("the declaration names no version".to_owned());
        }
        let statement_key = named(&self.declaration, "/outside/statement_key")
            .ok_or("the declaration names no statement key")?;
        let keys = self.advertisement["keys"]
            .as_array()
            .ok_or("the advertisement lists no keys")?;
        if keys.iter().any(|k| k["purpose"] == "advertising") {
            return Err(
                "the advertisement names an advertising key: it is put there from the key's file"
                    .to_owned(),
            );
        }
        if !keys
            .iter()
            .any(|k| k["purpose"] == "statements" && k["public_key"] == statement_key.as_str())
        {
            return Err(
                "the declaration's statement key is not one the advertisement names".to_owned(),
            );
        }
        if let Some(terms) = &self.terms
            && named(terms, "/provider").as_deref() != Some(&self.provider)
        {
            return Err(format!("the terms are not {}'s", self.provider));
        }
        Ok(())
    }

    /// The release's version, as its declaration names it.
    pub fn version(&self) -> &str {
        self.declaration["version"].as_str().unwrap_or_default()
    }

    /// The statement key its declaration names.
    pub fn statement_key(&self) -> &str {
        self.declaration["outside"]["statement_key"]
            .as_str()
            .unwrap_or_default()
    }

    /// Its advertising key, read from the file the manifest names.
    ///
    /// # Errors
    ///
    /// Where the file can't be read, can be read by anyone but its owner, or holds no seed.
    pub fn advertising_key(&self) -> Result<AdvertisingKey, Failed> {
        AdvertisingKey::read(&self.dir.join(&self.advertising_key))
    }

    /// Its two binaries, sandboxed and outside.
    ///
    /// # Errors
    ///
    /// Where either can't be read.
    pub fn binaries(&self) -> Result<(Vec<u8>, Vec<u8>), Failed> {
        let read = |path: &Path| {
            let path = self.dir.join(path);
            std::fs::read(&path).map_err(|e| failed(path.display(), e))
        };
        Ok((read(&self.parts.sandboxed)?, read(&self.parts.outside)?))
    }
}

/// The deployment a statement is made for: its identity and the protocol version in force, as a run's `harness.json`
/// holds them (`REQ-PRT-1`). Any JSON file holding `deployment` and `protocol_version` names one.
#[derive(Debug, Clone)]
pub struct Context {
    /// The deployment's name and operator key.
    pub deployment: Value,
    /// The protocol version in force.
    pub protocol_version: Value,
}

impl Context {
    /// The context in the file at `path`.
    ///
    /// # Errors
    ///
    /// Where it can't be read or names no deployment and protocol version.
    pub fn read(path: &Path) -> Result<Context, Failed> {
        let file: Value =
            serde_json::from_slice(&std::fs::read(path).map_err(|e| failed(path.display(), e))?)
                .map_err(|e| failed(path.display(), e))?;
        // Core's deployment identity takes its two fields and nothing else.
        let (Some(name), Some(operator_key)) = (
            file["deployment"]["name"].as_str(),
            file["deployment"]["operator_key"].as_str(),
        ) else {
            return Err(format!("{}: names no deployment", path.display()));
        };
        let deployment = json!({ "name": name, "operator_key": operator_key });
        let protocol_version = file["protocol_version"].clone();
        if !protocol_version.is_string() {
            return Err(format!("{}: names no protocol version", path.display()));
        }
        Ok(Context {
            deployment,
            protocol_version,
        })
    }
}

/// A provider's advertising key. Its seed is never printed: its `Debug` says only its public half.
pub struct AdvertisingKey(Ed25519KeyPair);

impl std::fmt::Debug for AdvertisingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AdvertisingKey({})", self.public_key())
    }
}

impl AdvertisingKey {
    /// The key whose seed the file at `path` holds, which only its owner may read.
    ///
    /// # Errors
    ///
    /// Where the file can't be read, can be read by its group or others, or holds no 32-byte seed. No error says the
    /// file's content.
    pub fn read(path: &Path) -> Result<AdvertisingKey, Failed> {
        use std::io::Read as _;
        use std::os::unix::fs::PermissionsExt as _;
        // Opened once: the mode is checked on the handle the seed is read from, so the file can't change between.
        let mut file = std::fs::File::open(path).map_err(|e| failed(path.display(), e))?;
        let mode = file
            .metadata()
            .map_err(|e| failed(path.display(), e))?
            .permissions()
            .mode()
            & 0o777;
        if mode != 0o600 && mode != 0o400 {
            return Err(format!(
                "{}: an advertising key's file must be its owner's alone, 0600 or 0400 (it is {mode:04o})",
                path.display()
            ));
        }
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|_| format!("{}: not an advertising key's seed", path.display()))?;
        let seed = from_base64url(text.trim())
            .filter(|seed| seed.len() == 32)
            .ok_or_else(|| format!("{}: not a 32-byte seed in base64url", path.display()))?;
        Ed25519KeyPair::from_seed_unchecked(&seed)
            .map(AdvertisingKey)
            .map_err(|_| format!("{}: not an Ed25519 seed", path.display()))
    }

    /// The key whose seed is `seed`, 32 bytes in unpadded base64url, such as a run's seeds file holds.
    ///
    /// # Errors
    ///
    /// Where it is not such a seed. The error never says the seed.
    pub fn from_seed(seed: &str) -> Result<AdvertisingKey, Failed> {
        let seed = from_base64url(seed.trim())
            .filter(|seed| seed.len() == 32)
            .ok_or("not a 32-byte seed in base64url")?;
        Ed25519KeyPair::from_seed_unchecked(&seed)
            .map(AdvertisingKey)
            .map_err(|_| "not an Ed25519 seed".to_owned())
    }

    /// Its public half, unpadded base64url, as the contracts write a key.
    pub fn public_key(&self) -> String {
        base64url(self.0.public_key().as_ref())
    }

    /// `statement`, an envelope, signed: its signature names this key's public half, and its value is this key's
    /// signature over the canonical form of the envelope without that value.
    fn sign(&self, mut statement: Value) -> Result<Value, Failed> {
        statement["signature"] = json!({ "scheme": "ed25519", "key": self.public_key() });
        let input = canonical(&statement)?;
        statement["signature"]["value"] = json!(base64url(self.0.sign(&input).as_ref()));
        Ok(statement)
    }
}

/// One of the operator's calls that bring a provider in: the body each writes, and the call it is sent to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// `grant`: the provider's first advertisement and the operator's terms.
    Grant,
    /// `advertise`: its advertisement, made after the grant's effect.
    Advertise,
    /// `admit_release`: its release assertion and its two binaries.
    AdmitRelease,
    /// `change_release` (accept): its release accepted under its statement key.
    Accept,
}

impl Body {
    /// The body named `name` on the command line.
    pub fn named(name: &str) -> Option<Body> {
        Some(match name {
            "grant" => Body::Grant,
            "advertise" => Body::Advertise,
            "admit-release" => Body::AdmitRelease,
            "accept" => Body::Accept,
            _ => return None,
        })
    }

    /// The call the body is sent to.
    pub fn call(self) -> &'static str {
        match self {
            Body::Grant => "grant",
            Body::Advertise => "advertise",
            Body::AdmitRelease => "admit_release",
            Body::Accept => "change_release",
        }
    }

    /// How far ahead of now its statement is made, by default, in seconds, as the harness's `sim.rs` makes them: a first
    /// advertisement now; the advertisement after the grant three seconds ahead, as one is accepted only made after its
    /// grant's effect, dated at the next whole second; the assertion four seconds ahead, as a release is verified
    /// against the advertisement its provider had when it was made. All within the catalogue's skew.
    pub fn ahead(self) -> u64 {
        match self {
            Body::Grant | Body::Accept => 0,
            Body::Advertise => 3,
            Body::AdmitRelease => 4,
        }
    }
}

/// The advertisement `manifest` states, made `ahead` seconds from now for `context` and signed with `key`: the signed
/// envelope's JSON text.
///
/// # Errors
///
/// Where the statement has no canonical form.
pub fn advertisement(
    manifest: &Manifest,
    context: &Context,
    key: &AdvertisingKey,
    ahead: u64,
) -> Result<Vec<u8>, Failed> {
    let mut statement = manifest.advertisement.clone();
    let mut keys = vec![
        json!({ "scheme": "ed25519", "public_key": key.public_key(), "purpose": "advertising" }),
    ];
    keys.extend(statement["keys"].as_array().cloned().unwrap_or_default());
    statement["keys"] = Value::Array(keys);
    let envelope = key.sign(json!({
        "deployment": context.deployment,
        "protocol_version": context.protocol_version,
        "shape": ADVERTISEMENT_SHAPE,
        "maker": manifest.provider,
        "made_at": made_at(ahead)?,
        "statement": statement,
    }))?;
    serde_json::to_vec(&envelope).map_err(|e| failed("JSON", e))
}

/// The release assertion of `manifest`'s release, made `ahead` seconds from now for `context` and signed with `key`: its
/// declaration and its two binaries' digests, and the signed envelope's JSON text.
///
/// # Errors
///
/// Where a binary can't be read or the statement has no canonical form.
pub fn assertion(
    manifest: &Manifest,
    context: &Context,
    key: &AdvertisingKey,
    ahead: u64,
    binaries: &(Vec<u8>, Vec<u8>),
) -> Result<Vec<u8>, Failed> {
    let part = |bytes: &[u8]| json!({ "format": "wasm-component", "digest": { "algorithm": "sha-256", "value": sha256(bytes) } });
    let envelope = key.sign(json!({
        "deployment": context.deployment,
        "protocol_version": context.protocol_version,
        "shape": RELEASE_ASSERTION_SHAPE,
        "maker": manifest.provider,
        "made_at": made_at(ahead)?,
        "statement": {
            "declaration": manifest.declaration,
            "parts": { "sandboxed": part(&binaries.0), "outside": part(&binaries.1) },
        },
    }))?;
    serde_json::to_vec(&envelope).map_err(|e| failed("JSON", e))
}

/// The body of `which` for `manifest`'s provider, its statement made `ahead` seconds from now: what `which.call()`
/// takes from the operator.
///
/// # Errors
///
/// Where the grant has no terms, a binary can't be read, or a statement has no canonical form.
pub fn body(
    which: Body,
    manifest: &Manifest,
    context: &Context,
    key: &AdvertisingKey,
    ahead: u64,
) -> Result<Value, Failed> {
    if which == Body::Accept {
        return Ok(acceptance(manifest));
    }
    if ahead > MAX_AHEAD {
        return Err(format!(
            "a statement made {ahead} s ahead: at most {MAX_AHEAD} s, the catalogue's skew"
        ));
    }
    if key.public_key() == manifest.statement_key() {
        return Err(
            "the statement key is the advertising key: a provider's two keys must differ"
                .to_owned(),
        );
    }
    Ok(match which {
        Body::Grant => json!({
            "role": OPERATOR,
            "advertisement": base64(&advertisement(manifest, context, key, ahead)?),
            "terms": manifest.terms.clone().ok_or("the manifest states no terms for the grant")?,
        }),
        Body::Advertise => json!({
            "role": OPERATOR,
            "advertisement": base64(&advertisement(manifest, context, key, ahead)?),
        }),
        Body::AdmitRelease => {
            let binaries = manifest.binaries()?;
            json!({
                "role": OPERATOR,
                "assertion": base64(&assertion(manifest, context, key, ahead, &binaries)?),
                "sandboxed": base64(&binaries.0),
                "outside": base64(&binaries.1),
            })
        }
        Body::Accept => acceptance(manifest),
    })
}

/// An operator's own wallet module (`T-016-04`, `REQ-CAT-23`): the plain wallet that holds a public node's account, with no
/// advertisement behind it, released by the operator itself.
pub struct Wallet<'a> {
    /// The wallet's provider name, as the register's `holding_accounts` names it.
    pub provider: &'a str,
    /// The release's version.
    pub version: &'a str,
    /// The public half of the statement key the platform signs its module's results with.
    pub statement_key: &'a str,
}

/// The body of `admit_release` for the operator's wallet `wallet`: its release assertion signed with the operator's own
/// key, `operator`, and its two binaries. The plain wallet handles a deposit, a withdrawal and the two balance questions,
/// and has no outside interaction.
///
/// # Errors
///
/// Where the statement has no canonical form.
pub fn wallet_admission(
    wallet: &Wallet,
    context: &Context,
    operator: &AdvertisingKey,
    binaries: &(Vec<u8>, Vec<u8>),
) -> Result<Value, Failed> {
    let part = |bytes: &[u8]| json!({ "format": "wasm-component", "digest": { "algorithm": "sha-256", "value": sha256(bytes) } });
    let envelope = operator.sign(json!({
        "deployment": context.deployment,
        "protocol_version": context.protocol_version,
        "shape": RELEASE_ASSERTION_SHAPE,
        "maker": OPERATOR,
        "made_at": made_at(Body::AdmitRelease.ahead())?,
        "statement": {
            "declaration": {
                "provider": wallet.provider,
                "version": wallet.version,
                "interface": crate::sim_manifests::INTERFACE_VERSION,
                "sandboxed": { "handles": ["deposit", "withdrawal", "balance_verification", "holding_balance"] },
                "outside": {
                    "operations": [], "destinations": [], "secrets": [], "calls": [],
                    "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
                    "statement_key": wallet.statement_key,
                },
            },
            "parts": { "sandboxed": part(&binaries.0), "outside": part(&binaries.1) },
        },
    }))?;
    let assertion = serde_json::to_vec(&envelope).map_err(|e| failed("JSON", e))?;
    Ok(json!({
        "role": OPERATOR,
        "assertion": base64(&assertion),
        "sandboxed": base64(&binaries.0),
        "outside": base64(&binaries.1),
    }))
}

/// The body of `change_release` accepting the operator's wallet's release under its statement key.
pub fn wallet_acceptance(wallet: &Wallet) -> Value {
    json!({
        "role": OPERATOR,
        "provider": wallet.provider,
        "change": { "accept": { "version": wallet.version, "statement_key": wallet.statement_key } },
    })
}

/// The body of `change_release` accepting `manifest`'s release under its statement key: no statement, so no key.
pub fn acceptance(manifest: &Manifest) -> Value {
    json!({
        "role": OPERATOR,
        "provider": manifest.provider,
        "change": { "accept": { "version": manifest.version(), "statement_key": manifest.statement_key() } },
    })
}

/// The time `ahead` seconds from now, as the contracts write one.
fn made_at(ahead: u64) -> Result<String, Failed> {
    now()
        .checked_add(ahead)
        .map(rfc3339)
        .ok_or_else(|| format!("a statement made {ahead} s ahead"))
}

/// The RFC 8785 canonical form of `value`, for what a statement here holds: no whitespace, members sorted by their
/// names' UTF-16 code units, strings with only `"`, `\` and U+0000 to U+001F escaped (the five with short forms short,
/// the rest as lower-case `\u00hh`), and integers as themselves.
///
/// # Errors
///
/// Where `value` holds a number that isn't an integer of at most 2^53 in size (RFC 8785 writes others as ECMAScript
/// does, which this doesn't), or a noncharacter (RFC 7493 §2.1). Refused, never repaired.
pub fn canonical(value: &Value) -> Result<Vec<u8>, Failed> {
    let mut out = Vec::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut Vec<u8>) -> Result<(), Failed> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Number(n) => {
            let exact = n
                .as_u64()
                .filter(|n| *n <= EXACT)
                .map(|n| n.to_string())
                .or_else(|| {
                    n.as_i64()
                        .filter(|n| n.unsigned_abs() <= EXACT)
                        .map(|n| n.to_string())
                });
            out.extend_from_slice(
                exact
                    .ok_or_else(|| format!("{n}: only integers of at most 2^53 are written here"))?
                    .as_bytes(),
            );
        }
        Value::String(s) => write_string(s, out)?,
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canonical(item, out)?;
            }
            out.push(b']');
        }
        Value::Object(members) => {
            let mut names: Vec<&String> = members.keys().collect();
            names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push(b'{');
            for (i, name) in names.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_string(name, out)?;
                out.push(b':');
                write_canonical(&members[name], out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

fn write_string(s: &str, out: &mut Vec<u8>) -> Result<(), Failed> {
    out.push(b'"');
    for c in s.chars() {
        let n = u32::from(c);
        if (0xFDD0..=0xFDEF).contains(&n) || n & 0xFFFE == 0xFFFE {
            return Err(format!("U+{n:04X} is a noncharacter"));
        }
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '\r' => out.extend_from_slice(b"\\r"),
            _ if n < 0x20 => out.extend_from_slice(format!("\\u{n:04x}").as_bytes()),
            c => {
                let mut buf = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
    Ok(())
}

/// `bytes` in standard, padded base64, as the transport's calls carry binaries and statements.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// `text`, unpadded base64url, decoded; `None` where it isn't.
fn from_base64url(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::new();
    for chunk in text.as_bytes().chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let n = chunk.iter().enumerate().try_fold(0u32, |n, (i, c)| {
            Some(n | u32::from(value(*c)?) << (18 - 6 * i))
        })?;
        for i in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        AdvertisingKey, Context, Wallet, base64, from_base64url, wallet_acceptance,
        wallet_admission,
    };
    use crate::util::base64url;

    // verifies: REQ-CAT-23
    #[test]
    fn the_operators_wallet_release_is_signed_with_the_operators_key_and_names_no_outside_operation()
     {
        let operator = AdvertisingKey::from_seed(&base64url(&[7u8; 32])).expect("a seed");
        let context = Context {
            deployment: json!({ "name": "d", "operator_key": operator.public_key() }),
            protocol_version: json!("1.0.0"),
        };
        let wallet = Wallet {
            provider: "sim-operator-wallet",
            version: "1.0.0",
            statement_key: "statement-public-key",
        };
        let body =
            wallet_admission(&wallet, &context, &operator, &(vec![1], vec![2])).expect("a body");
        assert_eq!(body["role"], "operator");
        let assertion: Value = {
            let text = body["assertion"].as_str().expect("an assertion");
            // Standard base64 of the envelope's JSON.
            let mut bytes = Vec::new();
            let table = |c: u8| match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                _ => 63,
            };
            for chunk in text.as_bytes().chunks(4) {
                let n = chunk
                    .iter()
                    .take_while(|c| **c != b'=')
                    .fold((0u32, 0), |(n, k), c| {
                        (n << 6 | u32::from(table(*c)), k + 1)
                    });
                let (n, k) = n;
                let n = n << (6 * (4 - k));
                for i in 0..k - 1 {
                    bytes.push((n >> (16 - 8 * i)) as u8);
                }
            }
            serde_json::from_slice(&bytes).expect("JSON")
        };
        assert_eq!(
            assertion["signature"]["key"],
            operator.public_key().as_str()
        );
        assert_eq!(
            assertion["deployment"]["operator_key"],
            operator.public_key().as_str()
        );
        let declaration = &assertion["statement"]["declaration"];
        assert_eq!(declaration["provider"], "sim-operator-wallet");
        assert_eq!(declaration["outside"]["operations"], json!([]));
        assert_eq!(
            declaration["outside"]["statement_key"],
            "statement-public-key"
        );
        assert_eq!(
            wallet_acceptance(&wallet)["change"]["accept"]["statement_key"],
            "statement-public-key"
        );
    }

    // verifies: REQ-MDL-8
    #[test]
    fn base64_is_padded_and_standard_and_a_seed_reads_back() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
        assert_eq!(from_base64url("-_8").as_deref(), Some(&[0xfb, 0xff][..]));
        assert_eq!(from_base64url("A"), None);
        assert_eq!(from_base64url("A=="), None);
    }
}
