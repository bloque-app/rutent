//! What the platform answers with: the shapes of admission, of an operation's outcome and of what it saw. They
//! name no format and no test harness; the module-boundary suite's binding maps them to the suite's own.

use rutent_contracts::module_interface::{
    AdmissionArtefact, CrossModuleCall, OutboundCallRecord, PartName, Scheme, SecretLookup,
    SecretRefusalReason,
};
use rutent_contracts::provider_role::{Deployment, ResultBody, Statement};

pub use crate::module::limits::{LimitHit, LimitKind, Metered, Scope};

/// An endpoint a module's outside part may try to reach: a scheme, an exact host and a port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    /// The scheme.
    pub scheme: Scheme,
    /// The host name.
    pub host: String,
    /// The port.
    pub port: u16,
}

/// The deployment a platform serves and the protocol version it speaks: what every result it passes on names,
/// whatever the envelope of the operation it answers said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// The deployment.
    pub deployment: Deployment,
    /// The protocol version.
    pub protocol_version: String,
}

/// What admission gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admitted {
    /// The admission artefact: accepted at once where only an automatic acceptance was required, and waiting for
    /// [`Platform::accept`](crate::module::platform::Platform::accept) where a fresh one is.
    Artefact(Box<AdmissionArtefact>),
    /// Refused, with why.
    Refused(AdmissionRefusal),
    /// Refused: the assertion isn't one the platform admits on its word.
    Unverified(crate::module::admission::Unverified),
    /// Refused before anything was judged: the caller's clock is past what a record's time can hold (the year
    /// 9999), so the admission couldn't be recorded at it (`REQ-AUD-1`).
    ClockOutOfRange,
}

pub use rutent_contracts::module_interface::{AdmissionRefusal, PlatformRefusal};

/// What handling one operation gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handled {
    /// The module's result, signed with the declaration's statement key, as the platform passes it on.
    Answered(Box<Statement<ResultBody>>),
    /// The platform refused it.
    Refused(PlatformRefusal),
}

/// One secret lookup a module's part made, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupEvent {
    /// The provider whose module made it.
    pub provider: String,
    /// The part that made it.
    pub part: PartName,
    /// The lookup.
    pub lookup: SecretLookup,
    /// The proxy's answer, by status only, or `None` where the lookup never reached the proxy, as a sandboxed
    /// part's must not. A resolved value is never recorded here.
    pub outcome: Option<LookupOutcome>,
}

/// A secret lookup's outcome, without its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupOutcome {
    /// The proxy resolved it.
    Resolved,
    /// The proxy refused it, for this reason.
    Refused(SecretRefusalReason),
}

/// One state read a module's part made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateEvent {
    /// The provider whose module made it.
    pub provider: String,
    /// The part that read.
    pub part: PartName,
    /// The transaction of the operation it was handling, so the read is recorded for it (`REQ-MDL-8`).
    pub transaction: String,
    /// The entry asked for.
    pub key: String,
    /// Whether the read found a value.
    pub found: bool,
    /// Why the world refused to answer it, where it did (a file-backed store's refusal: a symlink, a file past its cap,
    /// text that is not UTF-8). The reason alone, never the provider's key: the key is the module's own text and is in
    /// `key`. None where the entry was simply not there, or the read was answered.
    pub refused: Option<rutent_contracts::module_interface::StateReadRefusal>,
}

/// What the world made of a conditional state write (`T-031-11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateWrite {
    /// Written, durably: the version it made.
    Written(u64),
    /// `expected` was not the entry's version: nothing was written.
    Conflict,
    /// The write would take the provider past the key count or the bytes its declaration bounds.
    OverBound,
    /// The store couldn't be written or asked: nothing is known to have been written.
    Unavailable,
    /// The write may or may not have been made.
    Unknown,
}

impl StateWrite {
    /// The name the wire gives an outcome that wrote nothing, or `None` for a write made.
    pub fn error(self) -> Option<&'static str> {
        match self {
            StateWrite::Written(_) => None,
            StateWrite::Conflict => Some("conflict"),
            StateWrite::OverBound => Some("over_bound"),
            StateWrite::Unavailable => Some("unavailable"),
            StateWrite::Unknown => Some("unknown"),
        }
    }
}

/// One state write a module's outside part asked for, whatever came of it: recorded for its transaction, never with
/// the key or the value (`T-031-11`, `REQ-MDL-8`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateWriteEvent {
    /// The provider whose module asked, by the process the request came from (`DEC-9`).
    pub provider: String,
    /// The transaction of the operation it was handling.
    pub transaction: String,
    /// The digest of the key, SHA-256 in lower-case hexadecimal.
    pub key_digest: String,
    /// The value's size in bytes.
    pub size: u64,
    /// What came of it.
    pub outcome: StateWrite,
}

/// One bound a module hit (`REQ-MDL-11`): the operation it was handling was refused as
/// [`PlatformRefusal::LimitReached`], or as [`PlatformRefusal::OutcomeUnknown`] where its module had passed
/// something out, and every later request of that operation was refused too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitEvent {
    /// The provider whose module hit it.
    pub provider: String,
    /// The transaction of the operation it was handling.
    pub transaction: String,
    /// Which bound, and which budget of it where it was a count or a total.
    pub hit: LimitHit,
}

/// An operation that ended as [`PlatformRefusal::OutcomeUnknown`]: its module passed something out, and then what
/// is recorded here ended it before an answer the platform passes on (`REQ-ORD-1`, `REQ-AUD-1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownOutcome {
    /// The provider whose module handled it.
    pub provider: String,
    /// The transaction of the operation, as it names it.
    pub transaction: String,
    /// What ended it: the reason it would have been refused for had the module passed nothing out.
    pub ended_by: PlatformRefusal,
}

/// What the platform saw since it was last asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Events {
    /// The outbound call records its egress layer wrote.
    pub records: Vec<OutboundCallRecord>,
    /// The secret lookups modules made.
    pub lookups: Vec<LookupEvent>,
    /// The state reads modules made.
    pub state_reads: Vec<StateEvent>,
    /// The state writes modules asked for, whatever came of them (`T-031-11`).
    pub state_writes: Vec<StateWriteEvent>,
    /// The records of the cross-module calls modules made, delivered, unanswered or refused, as the contract shapes
    /// them.
    pub calls: Vec<CrossModuleCall>,
    /// The bounds modules hit.
    pub limits: Vec<LimitEvent>,
    /// The operations whose module passed something out and then ended with no answer the platform passes on, and
    /// what ended each.
    pub unknown: Vec<UnknownOutcome>,
}

/// An operating-system process, as the platform names it.
pub type ProcessId = u64;

/// One start of a module's process, as the platform names it: minted at each start, never the operating system's
/// process id, which a later start may be given again (`T-024-21`, `REQ-ORD-43`). A module seen at one start and found
/// at another restarted in between, whatever process ids the two had.
pub type StartId = String;
