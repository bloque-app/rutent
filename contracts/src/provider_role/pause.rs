//! A provider's pause: it stops taking new work, and later says so no longer (`REQ-CAT-24`; 7.0.0).
//!
//! A pause is the provider's own signed statement (shape `urn:rutent:provider-role:pause`), sent of its own accord
//! through its module's inbound path. It names a reason by class only, and may name an expected end, which is
//! informative only: nothing happens when it passes. A pause is lifted only by the same provider's own signed lift
//! of the same pause ([`check_lift`]). The shape is closed, so a pause carries no amount, no operation and no order:
//! it never moves money and never cancels anything, and neither does its lift. Core checks again before it sends the
//! provider new work after a lift. A lifted pause id never pauses again, and one pause id is one pause for good
//! ([`check_pause_arrival`]).

use alloc::{string::String, vec::Vec};
use serde::{Deserialize, Serialize};

use super::envelope::{Statement, StatementShape};
use super::validate::{made_after, not_before, seconds_between, well_formed_time};

/// The `shape` of a provider's pause or its lift.
pub const PAUSE_SHAPE: &str = "urn:rutent:provider-role:pause";

/// The furthest ahead a pause's expected end may be: 30 days from when it was made. Further than that is no
/// estimate, and a provider paused longer says so again.
pub const PAUSE_EXPECTED_END_MAX_SECONDS: i64 = 30 * 86_400;

/// A provider's pause, or its lift, by `status`. Schema: `urn:rutent:provider-role:pause#/$defs/pause`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Pause {
    /// The provider takes no new work from the statement's `made_at`.
    Paused(Paused),
    /// The provider says the pause it names is over.
    Lifted(Lifted),
}

impl StatementShape for Pause {
    const SHAPE: &'static str = PAUSE_SHAPE;
}

impl Pause {
    /// The provider it names.
    pub fn provider(&self) -> &str {
        match self {
            Self::Paused(p) => &p.provider,
            Self::Lifted(l) => &l.provider,
        }
    }

    /// The pause's id.
    pub fn pause(&self) -> &str {
        match self {
            Self::Paused(p) => &p.pause,
            Self::Lifted(l) => &l.pause,
        }
    }
}

/// A pause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paused {
    /// The provider paused: the statement's maker.
    pub provider: String,
    /// The pause's own id, the provider's.
    pub pause: String,
    /// Why, by class only.
    pub reason: PauseReason,
    /// When the provider expects to lift it, informative only: at most [`PAUSE_EXPECTED_END_MAX_SECONDS`] ahead.
    /// Absent where it can't say.
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_end: Option<String>,
}

/// A pause lifted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifted {
    /// The provider: the statement's maker, the same as the pause's.
    pub provider: String,
    /// The id of the pause it lifts.
    pub pause: String,
}

/// Why a provider paused, by class only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// Planned work on its own systems.
    Maintenance,
    /// A rail or a party it depends on is unavailable.
    UpstreamUnavailable,
    /// It is at the limit of what it can take.
    Capacity,
    /// A compliance or legal hold of its own.
    Compliance,
    /// It lacks the funds or liquidity to serve.
    Funding,
}

/// How a pause or its lift breaks the rules the schema leaves to Rust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseViolation {
    /// The statement's maker isn't the provider it names: no one pauses or lifts another provider.
    OfAnotherProvider,
    /// The expected end is no time in the schema's form, or is before the pause was made.
    ExpectedEndBeforeItWasMade,
    /// The expected end is further ahead than [`PAUSE_EXPECTED_END_MAX_SECONDS`].
    ExpectedEndBeyondItsBound,
    /// The two statements aren't a pause and then a lift.
    NotAPauseAndItsLift,
    /// The lift was made by another party than the pause.
    LiftedByAnother,
    /// The lift names another pause.
    LiftsAnotherPause,
    /// The lift was made before the pause.
    LiftedBeforePaused,
    /// A pause arrives under an id its provider has lifted already, whenever it was made: a lifted pause id never
    /// pauses again, so an old pause delivered late can't stop a provider that said it is back.
    PausedAgainAfterItsLift,
    /// Two of one provider's pauses under one id differ in a field, or were signed with different keys: one pause id
    /// is one pause for good, and a new reason or expected end is a new pause under a new id.
    RestatedUnderOneId,
}

/// Holds a pause or a lift to its rules: its provider's own, and an expected end, where it names one, after it was
/// made and within [`PAUSE_EXPECTED_END_MAX_SECONDS`].
pub fn check_pause(statement: &Statement<Pause>) -> Result<(), Vec<PauseViolation>> {
    let mut out = Vec::new();
    if statement.maker != statement.statement.provider() {
        out.push(PauseViolation::OfAnotherProvider);
    }
    if let Pause::Paused(Paused {
        expected_end: Some(end),
        ..
    }) = &statement.statement
    {
        if !well_formed_time(end) || !not_before(end, &statement.made_at) {
            out.push(PauseViolation::ExpectedEndBeforeItWasMade);
        } else if seconds_between(&statement.made_at, end)
            .is_none_or(|s| s > PAUSE_EXPECTED_END_MAX_SECONDS)
        {
            out.push(PauseViolation::ExpectedEndBeyondItsBound);
        }
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Holds a pause or lift arriving to what Core already holds of the same provider's same pause id: a pause arriving
/// after that id's lift is refused, whenever it was made; a pause repeated whole is a safe repeat and passes; a pause
/// restated with other content under one id is refused. Statements of other providers or other ids pass, and a lift
/// arriving after its pause is [`check_lift`]'s. Core holds each pause it takes against every one it holds. A repeat is
/// the same statement, key and deployment, whatever its `made_at`: the `made_at` that counts is the one of the first
/// statement Core held under that id, and a repeat moves nothing, the pause's start included.
pub fn check_pause_arrival(
    held: &Statement<Pause>,
    arriving: &Statement<Pause>,
) -> Result<(), Vec<PauseViolation>> {
    if held.maker != arriving.maker
        || held.statement.provider() != arriving.statement.provider()
        || held.statement.pause() != arriving.statement.pause()
    {
        return Ok(());
    }
    match (&held.statement, &arriving.statement) {
        (Pause::Lifted(_), Pause::Paused(_)) => {
            Err(alloc::vec![PauseViolation::PausedAgainAfterItsLift])
        }
        (Pause::Paused(a), Pause::Paused(b))
            if a != b
                || held.signature.key != arriving.signature.key
                || held.deployment != arriving.deployment =>
        {
            Err(alloc::vec![PauseViolation::RestatedUnderOneId])
        }
        _ => Ok(()),
    }
}

/// Holds a lift to the pause it lifts: the same provider's, made by it, naming that pause, made after it. Only the
/// provider that paused lifts its pause; an operator's own restriction of a provider (`REQ-CAT-1`) is not a pause and
/// is lifted only by the operator.
pub fn check_lift(
    paused: &Statement<Pause>,
    lifted: &Statement<Pause>,
) -> Result<(), Vec<PauseViolation>> {
    let (Pause::Paused(p), Pause::Lifted(l)) = (&paused.statement, &lifted.statement) else {
        return Err(alloc::vec![PauseViolation::NotAPauseAndItsLift]);
    };
    let mut out = Vec::new();
    if lifted.maker != paused.maker || l.provider != p.provider {
        out.push(PauseViolation::LiftedByAnother);
    }
    if l.pause != p.pause {
        out.push(PauseViolation::LiftsAnotherPause);
    }
    if !made_after(&lifted.made_at, &paused.made_at) {
        out.push(PauseViolation::LiftedBeforePaused);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}
