//! The operator transport contract: every call of the core host's authenticated transport that is not an order's
//! (`DEC-4`, `T-030-20`).
//!
//! A call is a JSON body sent as `POST /v1/<call>`. Each names the role its caller acts in and the call's own fields,
//! never the caller: the transport takes the caller from its certificate. The contract's artefacts are
//! `contracts/operator-transport/schemas/` (the request bodies and the answer) and `catalogue.json`, which names each
//! call, the request body it takes, the permission Core's policy checks for it, the entry point that carries it out,
//! what it answers and why it can be refused. This module holds the catalogue as Rust, parsed from that file, so the
//! core host's tests and an operator's tools read the one list.
//!
//! The five order calls are `intake`'s, a contract of its own, and are only named here.

use alloc::string::String;
use alloc::vec::Vec;

use serde::{Deserialize, Serialize};

/// The contract's version: the first `## ` heading of `contracts/operator-transport/CHANGELOG.md`.
pub const VERSION: &str = "1.1.0";

/// The catalogue as the contract's file holds it.
pub const CATALOGUE: &str = include_str!("../../operator-transport/catalogue.json");

/// The catalogue: the transport's calls and what is common to all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalogue {
    /// How a call is made.
    pub transport: String,
    /// The catalogue's version: the contract's.
    pub version: String,
    /// The order calls, which `intake` holds.
    pub intake: Vec<String>,
    /// Why those five are only named here.
    pub intake_note: String,
    /// Why any call may be refused before its entry point.
    pub common_errors: Vec<CommonError>,
    /// Each call of the operator's.
    pub calls: Vec<Call>,
}

/// A refusal the transport makes before any entry point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommonError {
    /// The HTTP status.
    pub status: u16,
    /// When.
    pub when: String,
}

/// One call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    /// Its name, the last segment of its path.
    pub call: String,
    /// The definition in `schemas/requests.schema.json` its body is held to.
    pub request: String,
    /// The permission Core's policy checks for it.
    pub permission: Permission,
    /// The Core entry point that carries it out.
    pub entry_point: String,
    /// What a `done` answer holds.
    pub response: String,
    /// Anything a caller must know that the other fields don't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// What policy asks for a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permission {
    /// Which family of rule asks it.
    pub kind: String,
    /// The permission, as Core's policy names it.
    pub name: String,
    /// What the rule asks beside it.
    pub asked: String,
}

/// The catalogue, parsed.
///
/// # Panics
///
/// If `catalogue.json` is not a catalogue: the contract's own tests hold it to one.
pub fn catalogue() -> Catalogue {
    serde_json::from_str(CATALOGUE).expect("the contract's catalogue is a catalogue")
}
