//! What the platform and its children say to each other, one JSON message per frame
//! (`crate::module::sandbox::write_frame`). A provider's process and the admitting compiler each read their machine
//! code or binaries as raw frames after a message announcing them.

use serde::{Deserialize, Serialize};

/// The platform to a provider's process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToProvider {
    /// Load this machine code: two raw frames follow, the sandboxed part's and the outside part's, whose SHA-256
    /// digests must be these, as the admission artefact records them.
    Load {
        /// The sandboxed part's machine-code digest.
        sandboxed: String,
        /// The outside part's machine-code digest.
        outside: String,
    },
    /// Hand this provider-role operation, in the operator's envelope, to the sandboxed part.
    Handle {
        /// The operation, as JSON.
        operation: String,
    },
}

/// A provider's process to the platform: an answer to a [`ToProvider`] message, or a request made while handling
/// one, which the platform answers with a [`Reply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromProvider {
    /// Loaded, and both parts started.
    Ready,
    /// It couldn't load or a part didn't start.
    Failed {
        /// What went wrong, for the operator.
        message: String,
    },
    /// The sandboxed part's output, hex-encoded bytes.
    Done {
        /// The bytes as the part emitted them, in lower-case hexadecimal.
        output: String,
    },
    /// The sandboxed part trapped, ran out of fuel or memory, or its call failed; both parts were set up again.
    Trapped {
        /// What happened.
        message: String,
    },
    /// The sandboxed part's outside request, to be checked.
    OutsideRequest {
        /// The request as the part wrote it.
        json: String,
    },
    /// The outside part's response to the request being served, to be checked.
    OutsideResponse {
        /// The response as the part wrote it.
        json: String,
    },
    /// The sandboxed part tried to look up a secret, which it has no route to.
    DeniedSecret {
        /// The secret's name.
        name: String,
    },
    /// The sandboxed part tried to read state, which it has no route to.
    DeniedState {
        /// The entry.
        key: String,
    },
    /// The outside part's secret lookup.
    Lookup {
        /// The transaction it names.
        transaction: String,
        /// The outside operation it names.
        operation: String,
        /// The secret's name.
        name: String,
    },
    /// The outside part's state read.
    State {
        /// The entry.
        key: String,
    },
    /// The outside part's question of the time, by Core's clock (`T-031-12`).
    Now,
    /// The outside part's read of an entry with its version (`T-031-11`).
    StateGet {
        /// The entry.
        key: String,
    },
    /// The outside part's conditional write to its provider's state (`T-031-11`).
    StateWrite {
        /// The entry.
        key: String,
        /// The value.
        value: String,
        /// The version the entry must hold now; `None` means the key must not exist yet.
        expected: Option<u64>,
    },
    /// The outside part's outbound call.
    Egress {
        /// The outside operation it is for.
        operation: String,
        /// `https` or `wss`.
        scheme: String,
        /// The host.
        host: String,
        /// The port.
        port: u16,
        /// The request's method, as the binding names it: `get`, `post`, `put`, `patch` or `delete`.
        method: String,
        /// The request's target, as the part wrote it; the platform checks that it is an origin-form path.
        path: String,
        /// The request's headers, as the part wrote them; the platform checks each.
        headers: Vec<WireHeader>,
        /// The request body.
        body: String,
    },
    /// The outside part's cross-module call.
    Module {
        /// The provider called.
        callee: String,
        /// The provider-role operation kind asked.
        kind: String,
    },
}

/// One request header as the outside part wrote it. Nothing here is checked: the platform builds the request from it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireHeader {
    /// The header's name.
    pub name: String,
    /// The header's value.
    pub value: String,
    /// Whether the part marked the value as a credential.
    pub sensitive: bool,
}

impl core::fmt::Debug for WireHeader {
    /// Hides the value of a header the part flagged as a credential, and of one named as such (`THR-50`).
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let credential = self.sensitive
            || crate::egress::CREDENTIALS
                .iter()
                .any(|c| self.name.eq_ignore_ascii_case(c));
        let value: &dyn core::fmt::Debug = if credential {
            &"<redacted>"
        } else {
            &self.value
        };
        f.debug_struct("WireHeader")
            .field("name", &self.name)
            .field("value", value)
            .field("sensitive", &self.sensitive)
            .finish()
    }
}

/// A destination's answer as the outside part gets it (`T-031-11`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireResponse {
    /// The status of the call's last hop.
    pub status: u16,
    /// The headers kept, as `(name, value)`, names as received.
    pub headers: Vec<(String, String)>,
    /// The body, in lower-case hexadecimal.
    pub body: String,
}

impl core::fmt::Debug for WireResponse {
    /// Prints the status and the body's size only: a header's value or the body may hold a secret (`THR-50`).
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WireResponse")
            .field("status", &self.status)
            .field("headers", &self.headers.len())
            .field("body_bytes", &(self.body.len() / 2))
            .finish()
    }
}

/// The platform's answer to a request a provider's process made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Reply {
    /// The outside request passed: hand it to the outside part.
    Perform,
    /// The outside response the sandboxed part gets, as JSON.
    Answer {
        /// The response.
        json: String,
    },
    /// Noted; nothing comes back.
    Noted,
    /// The secret's current value.
    Secret {
        /// The value.
        value: String,
    },
    /// The lookup was refused.
    SecretRefused {
        /// `undeclared_secret`, `not_found` or `store_unavailable`.
        reason: String,
    },
    /// The state entry, if the provider has one.
    State {
        /// Its value.
        value: Option<String>,
    },
    /// Now, by Core's clock, as RFC 3339 UTC; none where the clock gives no time a record can hold (`T-031-12`).
    Now {
        /// The time.
        at: Option<String>,
    },
    /// The entry a `StateGet` asked for, if any.
    StateEntry {
        /// Its value and its version.
        entry: Option<(String, u64)>,
    },
    /// What came of a state write: the version it made, else why not.
    StateWritten {
        /// The version the write made.
        version: Option<u64>,
        /// `conflict`, `over_bound`, `unavailable` or `unknown`, where none was made.
        error: Option<String>,
    },
    /// What came of an outbound call.
    Egress {
        /// `answered` where the destination's answer is in `response`, else `unknown` or `refused`.
        outcome: String,
        /// What the destination answered, within its cap and without the credential headers (`T-031-11`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<WireResponse>,
    },
    /// What came of a cross-module call, as its record has it.
    Module {
        /// `delivered`, `unanswered` or `refused`.
        outcome: String,
    },
    /// The request hit a bound (`REQ-MDL-11`), or came after one was hit during this operation: the part that
    /// made it is stopped, and the operation is refused as a limit.
    Limit,
}

/// The platform to the admitting compiler: two raw frames follow, the sandboxed part's binary and the outside
/// part's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileRequest {
    /// The platform version the compiler must be, refused if it isn't.
    pub platform_version: String,
}

/// The compiler's verdict on one part; a raw frame with its machine code follows, empty if refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compiled {
    /// `sandboxed` or `outside`.
    pub part: String,
    /// Why it was refused, if it was.
    pub refusal: Option<String>,
    /// Whether the refusal was for an import the part may not name (`AdmissionRefusal::DisallowedImport`).
    #[serde(default)]
    pub disallowed_import: bool,
    /// Every import the component names.
    pub imports: Vec<String>,
    /// Every export it names.
    pub exports: Vec<String>,
}

/// What a provider's process says when the sandboxed part's output is too large for a frame to carry: a fixed
/// sentence, never the guest's, which the platform gives as `PlatformRefusal::OversizedOutput`.
pub const OUTPUT_TOO_LARGE: &str = "the output is too large for a frame";

/// Lower-case hexadecimal of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}

/// The bytes of lower-case or upper-case hexadecimal, or `None` if it isn't.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let text = text.as_bytes();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

/// The SHA-256 digest of `bytes`, in lower-case hexadecimal.
pub fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex(&sha2::Sha256::digest(bytes))
}
