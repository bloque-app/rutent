//! A bounded, read-only look at an outer node's state as a provider exposes it (`REQ-CAT-26`; 7.0.0).
//!
//! The operator asks ([`ObservationRequest`]) for named fields from a closed list ([`ObservedField`]): the node's
//! height, how fresh the provider's view of it is, and the status of one known reference. It is never a free-form
//! query: no other field can be asked, at most one reference, and the answer ([`Observed`]) is a closed object with no
//! address, credential or amount in it. What it says is the provider's word about the node, kept for the operator to
//! read; it is never evidence of value and never enters a decision about an order.

use alloc::{string::String, vec::Vec};
use serde::{Deserialize, Serialize};

use super::envelope::Statement;
use super::operation::Operation;
use super::outcome::{Refused, ResultBody};
use super::types::{OuterNode, SafeInteger};
use super::validate::not_before;

/// The most fields one observation asks: the three there are, each once.
pub const OBSERVATION_FIELDS_MAX: usize = 3;

/// The operator's request to look at an outer node (7.0.0). Never a dry run, and it changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationRequest {
    /// This request's transaction: its answer names it.
    pub transaction: String,
    /// The provider asked: the outer node's reserve.
    pub provider: String,
    /// The outer node looked at.
    pub node: OuterNode,
    /// The fields asked: one to [`OBSERVATION_FIELDS_MAX`], each once.
    pub fields: Vec<ObservedField>,
    /// The one known reference whose status is asked; present exactly where `fields` names `reference_status`.
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reference: Option<String>,
}

/// A field an observation may ask for: the closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedField {
    /// The node's height, as the provider last saw it.
    Height,
    /// When the provider last saw the node.
    Freshness,
    /// Where one known reference stands at the node.
    ReferenceStatus,
}

/// A provider's answer to an observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationResult {
    /// The transaction this answers.
    pub transaction: String,
    /// What it saw, or a refusal.
    pub outcome: ObservationOutcome,
}

/// An observation's outcome, by `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ObservationOutcome {
    /// What it saw: only the fields asked.
    Observed(Observed),
    /// The provider refused, with its class.
    Refused(Refused),
}

/// What a provider saw of an outer node. Closed: no address, credential or amount fits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observed {
    /// The node it saw.
    pub node: OuterNode,
    /// The node's height, where asked.
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub height: Option<SafeInteger>,
    /// When it last saw the node, where asked: never after the answer was made.
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_seen_at: Option<String>,
    /// Where the reference asked about stands, where asked.
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reference_status: Option<ReferenceStatus>,
}

/// Where a known reference stands at an outer node, as its provider sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceStatus {
    /// The provider doesn't know it.
    Unknown,
    /// Seen and not yet final.
    Pending,
    /// Final at the node.
    Final,
    /// Failed or gone at the node.
    Failed,
}

/// How an observation's answer differs from its question, or the question from its rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationMismatch {
    /// The question and the answer aren't an observation and its result.
    NotAnObservation,
    /// The answer was made by another provider than the one asked.
    OfAnotherProvider,
    /// It names another question's transaction.
    AnswersAnotherQuestion,
    /// It describes another node than asked.
    AnotherNode,
    /// It carries a field the question didn't ask for.
    FieldNotAsked,
    /// It says the provider saw the node after the answer was made.
    SeenAfterTheAnswer,
}

/// Holds an observation's answer to its question: the provider asked's own, under its transaction, about its node,
/// with only the fields asked. Signatures are verified outside this pure check.
pub fn check_observation_answer(
    question: &Statement<Operation>,
    answer: &Statement<ResultBody>,
) -> Result<(), Vec<ObservationMismatch>> {
    let (Operation::Observation(asked), ResultBody::Observation(answered)) =
        (&question.statement, &answer.statement)
    else {
        return Err(alloc::vec![ObservationMismatch::NotAnObservation]);
    };
    let mut out = Vec::new();
    if answer.maker != asked.provider {
        out.push(ObservationMismatch::OfAnotherProvider);
    }
    if answered.transaction != asked.transaction {
        out.push(ObservationMismatch::AnswersAnotherQuestion);
    }
    if let ObservationOutcome::Observed(seen) = &answered.outcome {
        if seen.node != asked.node {
            out.push(ObservationMismatch::AnotherNode);
        }
        let asks = |f: ObservedField| asked.fields.contains(&f);
        if (seen.height.is_some() && !asks(ObservedField::Height))
            || (seen.last_seen_at.is_some() && !asks(ObservedField::Freshness))
            || (seen.reference_status.is_some() && !asks(ObservedField::ReferenceStatus))
        {
            out.push(ObservationMismatch::FieldNotAsked);
        }
        if seen
            .last_seen_at
            .as_ref()
            .is_some_and(|t| !not_before(&answer.made_at, t))
        {
            out.push(ObservationMismatch::SeenAfterTheAnswer);
        }
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}
