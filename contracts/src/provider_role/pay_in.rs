//! How money comes into a reserve before it withdraws (`REQ-ORD-44`, `REQ-ORD-45`, `REQ-ORD-46`; 7.0.0).
//!
//! The protocol's `withdrawal` is the reserve's segment from its outer node into an inner node, and its `deposit` the
//! segment back out (`REQ-CAT-17`). What a payer does first, paying the reserve, is called a **pay-in** here, so the
//! two words keep their meaning. A reserve has four separate actions, each one operation with one result, each safe to
//! retry under its own transaction (`INV-8`):
//!
//! 1. **Pay-in instructions** ([`PayInInstructionsRequest`], answered with the reserve's signed
//!    [`PayInInstructions`]): how the payer pays in, bound to one order, amount, asset, outer node, inner node, expiry
//!    and the reserve's signing key. Any change is new instructions under a new id ([`check_one_instructions`]).
//! 2. **Pay-in confirmation** ([`PayInConfirmationRequest`], answered with the reserve's signed
//!    [`PayInConfirmation`], or not confirmed, or rejected): the reserve's own word that the money arrived, tied to
//!    the instructions' id. Only it can be value; a payer's or operator's "I paid" is a claim and never value. It
//!    names the evidence it rests on ([`check_pay_in_confirmation`]).
//! 3. **Can a withdrawal be made**: the withdrawal's dry run, as before. A hint with an expiry, never the decision.
//! 4. **The withdrawal**: from protocol 7.0.0 a live withdrawal names the confirmed pay-in it spends
//!    ([`Withdrawal::pay_in`](super::Withdrawal), [`check_withdrawal_names_its_pay_in`]), of the same reserve, asset
//!    and amount ([`check_withdrawal_funding`]), and one pay-in is spent by one withdrawal at most
//!    ([`check_pay_in_spent_once`]).

use alloc::{boxed::Box, string::String, vec::Vec};
use serde::{Deserialize, Serialize};

use super::envelope::{Statement, StatementShape};
use super::operation::Operation;
use super::outcome::{EvidencePiece, NoDetail, PublicTransaction, Refused, ResultBody};
use super::types::{EvidenceGrade, OuterNode};
use super::validate::{not_before, seconds_between, well_formed_time};

/// The `shape` of a reserve's pay-in instructions.
pub const PAY_IN_INSTRUCTIONS_SHAPE: &str = "urn:rutent:provider-role:pay-in-instructions";

/// The `shape` of a reserve's pay-in confirmation.
pub const PAY_IN_CONFIRMATION_SHAPE: &str = "urn:rutent:provider-role:pay-in-confirmation";

/// The longest pay-in instructions hold: 24 hours from when the reserve made them. A payer who hasn't paid by then is
/// given new instructions, under a new id, at the price of that moment; no quote outlives a day, and a standing
/// deposit address is reissued under a new id each day though the address stays.
pub const PAY_IN_INSTRUCTIONS_MAX_SECONDS: i64 = 86_400;

/// The most characters a pay-in method's `value` holds: room for a QR payload or a receiving account's details, as
/// [`PAYER_INSTRUCTION_VALUE_MAX`](super::PAYER_INSTRUCTION_VALUE_MAX) for the same reason.
pub const PAY_IN_METHOD_VALUE_MAX: usize = 1024;

/// How long Core takes a withdrawal's dry-run answer as a hint at most: 15 minutes from when it was made, or its
/// `valid_until` if sooner. The answer reveals sufficiency (`REQ-CAT-4`) and decides nothing, so a stale one is never
/// shown as current; the live withdrawal checks everything again.
pub const CAN_WITHDRAW_HINT_MAX_SECONDS: i64 = 900;

/// The first protocol major under which a live withdrawal must name its pay-in. A statement under an older protocol
/// version in force is read under that version's rules until its cutover (`REQ-PRT-4`).
pub const PAY_IN_REQUIRED_FROM_MAJOR: u64 = 7;

/// The operator's request that a reserve issue pay-in instructions for one order (7.0.0). Never a dry run, and it
/// moves nothing: the instructions are a promise of where to pay, not a payment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInInstructionsRequest {
    /// This request's transaction: its answer, and the instructions it carries, name it.
    pub transaction: String,
    /// The reserve asked.
    pub provider: String,
    /// The order the instructions are for.
    pub order: String,
    /// The reserve's outer node the payer pays into.
    pub origin: OuterNode,
    /// The inner node the withdrawal then goes into.
    pub destination: String,
    /// The asset.
    pub asset: String,
    /// The exact amount the order needs, in the origin unit.
    pub amount: String,
    /// The session of the account holder or their delegate, where there is one (`REQ-CAT-3`).
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session: Option<String>,
}

/// A reserve's instructions for paying in (7.0.0): the body of a statement of shape [`PAY_IN_INSTRUCTIONS_SHAPE`], made
/// by the reserve and signed with its statements key. Every field, and the key that signed it, is bound to its
/// `instructions` id: a change after they were shown to the payer is new instructions under a new id, never an edit
/// ([`check_one_instructions`]). Schema: `urn:rutent:provider-role:pay-in-instructions#/$defs/instructions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInInstructions {
    /// The transaction of the request it answers.
    pub transaction: String,
    /// The instructions' own id, the reserve's, never reused.
    pub instructions: String,
    /// The reserve: the statement's maker.
    pub provider: String,
    /// The order they are for.
    pub order: String,
    /// The reserve's outer node the payer pays into.
    pub origin: OuterNode,
    /// The inner node the withdrawal then goes into.
    pub destination: String,
    /// The asset.
    pub asset: String,
    /// The exact amount, in the origin unit.
    pub amount: String,
    /// How the payer pays.
    pub method: PayInMethod,
    /// Whether the reserve checks a pay-in automatically or by hand.
    pub checked: PayInCheck,
    /// Until when they hold, an RFC 3339 UTC time: at most [`PAY_IN_INSTRUCTIONS_MAX_SECONDS`] after `made_at`.
    pub expires_at: String,
}

impl StatementShape for PayInInstructions {
    const SHAPE: &'static str = PAY_IN_INSTRUCTIONS_SHAPE;
}

/// How the payer pays in: the method's kind and its value, which the module created for these instructions and Core
/// never reads. It is the receiver's side (where to pay), never the payer's own details (`REQ-CPL-11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInMethod {
    /// The kind.
    pub kind: PayInMethodKind,
    /// The instruction itself, opaque to Core: 1 to [`PAY_IN_METHOD_VALUE_MAX`] characters.
    pub value: String,
}

/// The kind of a pay-in method (7.0.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayInMethodKind {
    /// A transfer to a receiving account, quoting a reference.
    AccountTransfer,
    /// A mobile payment to a receiving phone, quoting a reference.
    MobilePayment,
    /// A transfer on a public chain to an address, with a memo where the chain needs one. Its confirmation names the
    /// transaction ([`PayInViolation::ChainPayInWithoutItsTransaction`]).
    ChainAddress,
    /// The reserve collects the money itself (a debit or a charge the payer approves), saying what the payer supplies.
    ProviderCharge,
}

/// How a reserve checks that a pay-in arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayInCheck {
    /// By its own systems, against its rail.
    Automatic,
    /// By a person. The weakest evidence there is: the reserve's bare word (grade 4), labelled so.
    ByHand,
}

/// The operator's question to a reserve: did the pay-in under these instructions arrive? (7.0.0). Never a dry run,
/// and it moves nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInConfirmationRequest {
    /// This question's transaction: its answer names it.
    pub transaction: String,
    /// The reserve asked: the instructions' maker.
    pub provider: String,
    /// The instructions' id.
    pub instructions: String,
}

/// A reserve's own word that a pay-in arrived (7.0.0): the body of a statement of shape [`PAY_IN_CONFIRMATION_SHAPE`],
/// made by the reserve. It is what a withdrawal spends, by its `pay_in` id. It counts as value only as `REQ-ORD-45`
/// says: graded at or above the tuple's floor, and, where the money moved on a public chain, only once a reader has
/// seen its `public_transaction`. Schema: `urn:rutent:provider-role:pay-in-confirmation#/$defs/confirmation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInConfirmation {
    /// The pay-in's own id, the reserve's: the same in every statement of it. A withdrawal names it.
    pub pay_in: String,
    /// The instructions it was paid under.
    pub instructions: String,
    /// The reserve: the statement's maker.
    pub provider: String,
    /// The reserve's outer node it arrived at.
    pub origin: OuterNode,
    /// The inner node the withdrawal goes into.
    pub destination: String,
    /// The asset.
    pub asset: String,
    /// How much arrived, in the origin unit.
    pub amount: String,
    /// The instructions' method kind.
    pub method: PayInMethodKind,
    /// How the reserve checked it.
    pub checked: PayInCheck,
    /// When it arrived, an RFC 3339 UTC time: never after the statement was made.
    pub arrived_at: String,
    /// What it rests on: at least one graded piece.
    pub evidence: Vec<EvidencePiece>,
    /// For a pay-in on a public chain, its transaction, which a reader verifies.
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub public_transaction: Option<PublicTransaction>,
}

impl StatementShape for PayInConfirmation {
    const SHAPE: &'static str = PAY_IN_CONFIRMATION_SHAPE;
}

/// A reserve's answer to a pay-in instructions request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInInstructionsResult {
    /// The transaction this answers: the request's.
    pub transaction: String,
    /// The instructions, or a refusal.
    pub outcome: PayInInstructionsOutcome,
}

/// A pay-in instructions request's outcome, by `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PayInInstructionsOutcome {
    /// The reserve's signed instructions, whole.
    Issued(PayInIssued),
    /// The reserve refused, with its class (`REQ-CAT-18`): no instructions exist.
    Refused(Refused),
}

/// Instructions, carried whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInIssued {
    /// The reserve's own enveloped instructions, made by the answer's maker.
    pub instructions: Box<Statement<PayInInstructions>>,
}

/// A reserve's answer to a pay-in confirmation question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInConfirmationResult {
    /// The transaction this answers: the question's.
    pub transaction: String,
    /// Confirmed, not confirmed, rejected, or refused.
    pub outcome: PayInConfirmationOutcome,
}

/// A pay-in confirmation question's outcome, by `status`. Only `confirmed` can be value. `not_confirmed` is "not
/// yet": it rejects nothing, as silence doesn't.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PayInConfirmationOutcome {
    /// The reserve's signed confirmation, whole.
    Confirmed(PayInConfirmed),
    /// Nothing the reserve can confirm yet. It says nothing else.
    NotConfirmed(NoDetail),
    /// The reserve's signed word that the pay-in under these instructions won't be confirmed, by reason class only:
    /// no bank detail and no personal data.
    Rejected(PayInRejected),
    /// The reserve refused the question, with its class.
    Refused(Refused),
}

/// A confirmation, carried whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInConfirmed {
    /// The reserve's own enveloped confirmation, made by the answer's maker.
    pub confirmation: Box<Statement<PayInConfirmation>>,
}

/// A rejected pay-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInRejected {
    /// Why, by class.
    pub reason: PayInRejection,
}

/// Why a pay-in won't be confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayInRejection {
    /// The instructions expired with nothing paid under them.
    Expired,
    /// Another amount arrived than the instructions state; it is returned or handled as `REQ-ORD-23` says.
    AmountDiffers,
    /// The rail returned it, or the reserve sent it back.
    Returned,
    /// It was confirmed, then reversed (a chargeback or a recall). Before a withdrawal spent it, nothing is
    /// withdrawn and the order is cancelled (`REQ-ORD-40`); after, the reserve carries the loss (`REQ-ORD-30`).
    Reversed,
}

/// Whether a protocol version is one under which a live withdrawal must name its pay-in: major
/// [`PAY_IN_REQUIRED_FROM_MAJOR`] or later. A version that isn't `major.minor.patch` is held to it, failing closed.
pub fn requires_pay_in(protocol_version: &str) -> bool {
    protocol_version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u64>().ok())
        .is_none_or(|major| major >= PAY_IN_REQUIRED_FROM_MAJOR)
}

/// A live withdrawal, under protocol 7.0.0 or later, that names no pay-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamesNoPayIn;

/// Holds a live withdrawal under protocol 7.0.0 or later to naming the pay-in it spends; the schema says the same. A
/// dry run, any other operation, and a statement under an older version in force pass.
pub fn check_withdrawal_names_its_pay_in(
    operation: &Statement<Operation>,
) -> Result<(), NamesNoPayIn> {
    match &operation.statement {
        Operation::Withdrawal(w)
            if !w.dry_run && w.pay_in.is_none() && requires_pay_in(&operation.protocol_version) =>
        {
            Err(NamesNoPayIn)
        }
        _ => Ok(()),
    }
}

/// How a reserve's pay-in instructions or confirmation break the rules the schema leaves to Rust, or states with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayInViolation {
    /// The statement's maker isn't the reserve it names.
    OfAnotherProvider,
    /// The method's `value` is empty.
    EmptyValue,
    /// The method's `value` is longer than [`PAY_IN_METHOD_VALUE_MAX`] characters.
    ValueTooLong,
    /// `expires_at` is no RFC 3339 UTC time in the schema's form.
    MalformedExpiry,
    /// The instructions expire before they were made.
    ExpiresBeforeMade,
    /// The instructions hold longer than [`PAY_IN_INSTRUCTIONS_MAX_SECONDS`].
    ExpiresBeyondItsBound,
    /// `arrived_at` is no time in the schema's form, or after the confirmation was made.
    ArrivedAfterItWasStated,
    /// A confirmation names no evidence.
    NoEvidence,
    /// A confirmation checked by hand claims evidence graded above the reserve's bare word (grade 4).
    ByHandGradedAboveTheReservesWord,
    /// A confirmation of a pay-in on a public chain names no transaction, or one not in its canonical spelling, so no
    /// reader can see it and the reserve's statement would be all there is.
    ChainPayInWithoutItsTransaction,
}

/// Holds a reserve's pay-in instructions to their rules: the reserve's own, a method value of 1 to
/// [`PAY_IN_METHOD_VALUE_MAX`] characters, and an expiry after they were made and within
/// [`PAY_IN_INSTRUCTIONS_MAX_SECONDS`]. The signature is verified outside this pure check.
pub fn check_pay_in_instructions(
    statement: &Statement<PayInInstructions>,
) -> Result<(), Vec<PayInViolation>> {
    let mut out = Vec::new();
    let held = &statement.statement;
    if statement.maker != held.provider {
        out.push(PayInViolation::OfAnotherProvider);
    }
    let length = held.method.value.chars().count();
    if length == 0 {
        out.push(PayInViolation::EmptyValue);
    }
    if length > PAY_IN_METHOD_VALUE_MAX {
        out.push(PayInViolation::ValueTooLong);
    }
    if !well_formed_time(&held.expires_at) {
        out.push(PayInViolation::MalformedExpiry);
    } else if !not_before(&held.expires_at, &statement.made_at) {
        out.push(PayInViolation::ExpiresBeforeMade);
    } else if seconds_between(&statement.made_at, &held.expires_at)
        .is_none_or(|s| s > PAY_IN_INSTRUCTIONS_MAX_SECONDS)
    {
        out.push(PayInViolation::ExpiresBeyondItsBound);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Holds a reserve's pay-in confirmation to its rules: the reserve's own, arrived no later than it was stated, with
/// evidence, no grade above the reserve's word where a person checked it, and, for a pay-in on a public chain, its
/// transaction in canonical spelling. The signature is verified outside this pure check.
pub fn check_pay_in_confirmation(
    statement: &Statement<PayInConfirmation>,
) -> Result<(), Vec<PayInViolation>> {
    let mut out = Vec::new();
    let held = &statement.statement;
    if statement.maker != held.provider {
        out.push(PayInViolation::OfAnotherProvider);
    }
    if !not_before(&statement.made_at, &held.arrived_at) {
        out.push(PayInViolation::ArrivedAfterItWasStated);
    }
    if held.evidence.is_empty() {
        out.push(PayInViolation::NoEvidence);
    }
    if held.checked == PayInCheck::ByHand
        && held
            .evidence
            .iter()
            .any(|piece| piece.grade < EvidenceGrade::Statement)
    {
        out.push(PayInViolation::ByHandGradedAboveTheReservesWord);
    }
    if held.method == PayInMethodKind::ChainAddress
        && !held
            .public_transaction
            .as_ref()
            .is_some_and(PublicTransaction::is_canonical)
    {
        out.push(PayInViolation::ChainPayInWithoutItsTransaction);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Two statements of one instructions id that differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstructionsRestated {
    /// One reserve's two statements under one instructions id differ in a bound field, or were signed with
    /// different keys: a change shown to the payer as the same instructions. A change is new instructions under a
    /// new id.
    RestatedUnderOneId,
}

/// Holds two statements of pay-in instructions to "one id, one set of instructions": where one reserve names one id
/// in both, every field and the signing key are the same, whenever each was signed. Different ids, or different
/// reserves, are different instructions and pass.
pub fn check_one_instructions(
    earlier: &Statement<PayInInstructions>,
    later: &Statement<PayInInstructions>,
) -> Result<(), Vec<InstructionsRestated>> {
    let (a, b) = (&earlier.statement, &later.statement);
    if a.instructions != b.instructions || earlier.maker != later.maker {
        return Ok(());
    }
    if a != b
        || earlier.signature.key != later.signature.key
        || earlier.deployment != later.deployment
    {
        return Err(alloc::vec![InstructionsRestated::RestatedUnderOneId]);
    }
    Ok(())
}

/// How a reserve's answer about a pay-in differs from the question it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayInAnswerMismatch {
    /// The question and the answer aren't a pay-in instructions request and its result, or a pay-in confirmation
    /// question and its result.
    NotAPayInAnswer,
    /// The answer, or the statement it carries, was made by another reserve than the one asked.
    OfAnotherReserve,
    /// It, or the instructions it carries, names another question's transaction.
    AnswersAnotherQuestion,
    /// The instructions it carries are for another order, outer node, inner node, asset or amount than asked.
    InstructionsOfAnotherOrder,
    /// The confirmation it carries is of other instructions than asked.
    ConfirmsOtherInstructions,
}

/// Holds a reserve's answer to a pay-in instructions request or confirmation question: the reserve asked's own, under
/// the question's transaction, and, where it carries a statement, that statement bound to what was asked. The
/// signatures are verified outside this pure check.
pub fn check_pay_in_answer(
    question: &Statement<Operation>,
    answer: &Statement<ResultBody>,
) -> Result<(), Vec<PayInAnswerMismatch>> {
    let mut out = Vec::new();
    match (&question.statement, &answer.statement) {
        (Operation::PayInInstructions(asked), ResultBody::PayInInstructions(answered)) => {
            if answer.maker != asked.provider {
                out.push(PayInAnswerMismatch::OfAnotherReserve);
            }
            let carried = match &answered.outcome {
                PayInInstructionsOutcome::Issued(issued) => Some(&issued.instructions),
                PayInInstructionsOutcome::Refused(_) => None,
            };
            if answered.transaction != asked.transaction
                || carried.is_some_and(|i| i.statement.transaction != asked.transaction)
            {
                out.push(PayInAnswerMismatch::AnswersAnotherQuestion);
            }
            if let Some(issued) = carried {
                let held = &issued.statement;
                if issued.maker != asked.provider || held.provider != asked.provider {
                    out.push(PayInAnswerMismatch::OfAnotherReserve);
                }
                if held.order != asked.order
                    || held.origin != asked.origin
                    || held.destination != asked.destination
                    || held.asset != asked.asset
                    || held.amount != asked.amount
                {
                    out.push(PayInAnswerMismatch::InstructionsOfAnotherOrder);
                }
            }
        }
        (Operation::PayInConfirmation(asked), ResultBody::PayInConfirmation(answered)) => {
            if answer.maker != asked.provider {
                out.push(PayInAnswerMismatch::OfAnotherReserve);
            }
            if answered.transaction != asked.transaction {
                out.push(PayInAnswerMismatch::AnswersAnotherQuestion);
            }
            if let PayInConfirmationOutcome::Confirmed(confirmed) = &answered.outcome {
                let held = &confirmed.confirmation.statement;
                if confirmed.confirmation.maker != asked.provider || held.provider != asked.provider
                {
                    out.push(PayInAnswerMismatch::OfAnotherReserve);
                }
                if held.instructions != asked.instructions {
                    out.push(PayInAnswerMismatch::ConfirmsOtherInstructions);
                }
            }
        }
        _ => out.push(PayInAnswerMismatch::NotAPayInAnswer),
    }
    out.dedup();
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// How a live withdrawal fails to rest on a confirmed pay-in of the same reserve, asset and amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundingMismatch {
    /// The operation isn't a live withdrawal, or the answer isn't a pay-in confirmation's result.
    NotALiveWithdrawal,
    /// The withdrawal names no pay-in.
    NamesNoPayIn,
    /// The pay-in it names isn't confirmed: the answer is not confirmed, rejected or refused. A claim that someone
    /// paid is never value.
    PayInNotConfirmed,
    /// It names another pay-in than the one confirmed.
    AnotherPayIn,
    /// The instructions, the confirmation and the withdrawal aren't all one reserve's.
    OfAnotherReserve,
    /// The confirmation is under other instructions than these.
    AnotherInstructions,
    /// Another asset.
    AnotherAsset,
    /// Another amount.
    AnotherAmount,
    /// Another outer node or inner node.
    AnotherEnd,
    /// The pay-in arrived after the instructions expired, so it confirms nothing under them.
    ArrivedAfterExpiry,
}

/// Holds a live withdrawal to the pay-in it spends (`REQ-ORD-46`): the reserve's instructions, its answer confirming a
/// pay-in under them, and the withdrawal naming that pay-in, all one reserve's, with one asset, amount, outer node and
/// inner node, the pay-in arriving while the instructions held. Signatures are verified outside this pure check, and
/// that no other withdrawal spent the pay-in is Core's log's to hold ([`check_pay_in_spent_once`]).
pub fn check_withdrawal_funding(
    instructions: &Statement<PayInInstructions>,
    confirmation: &Statement<ResultBody>,
    withdrawal: &Statement<Operation>,
) -> Result<(), Vec<FundingMismatch>> {
    let (Operation::Withdrawal(w), ResultBody::PayInConfirmation(answered)) =
        (&withdrawal.statement, &confirmation.statement)
    else {
        return Err(alloc::vec![FundingMismatch::NotALiveWithdrawal]);
    };
    if w.dry_run {
        return Err(alloc::vec![FundingMismatch::NotALiveWithdrawal]);
    }
    let Some(pay_in) = &w.pay_in else {
        return Err(alloc::vec![FundingMismatch::NamesNoPayIn]);
    };
    let PayInConfirmationOutcome::Confirmed(confirmed) = &answered.outcome else {
        return Err(alloc::vec![FundingMismatch::PayInNotConfirmed]);
    };
    let (i, c) = (&instructions.statement, &confirmed.confirmation.statement);
    let mut out = Vec::new();
    if &c.pay_in != pay_in {
        out.push(FundingMismatch::AnotherPayIn);
    }
    if [
        instructions.maker.as_str(),
        i.provider.as_str(),
        confirmation.maker.as_str(),
        confirmed.confirmation.maker.as_str(),
        c.provider.as_str(),
    ]
    .iter()
    .any(|maker| *maker != w.provider)
    {
        out.push(FundingMismatch::OfAnotherReserve);
    }
    if c.instructions != i.instructions {
        out.push(FundingMismatch::AnotherInstructions);
    }
    if c.asset != w.asset || i.asset != w.asset {
        out.push(FundingMismatch::AnotherAsset);
    }
    if c.amount != w.amount || i.amount != w.amount {
        out.push(FundingMismatch::AnotherAmount);
    }
    if c.origin != w.origin
        || i.origin != w.origin
        || c.destination != w.destination
        || i.destination != w.destination
    {
        out.push(FundingMismatch::AnotherEnd);
    }
    if !not_before(&i.expires_at, &c.arrived_at) {
        out.push(FundingMismatch::ArrivedAfterExpiry);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Two withdrawals that would spend one pay-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendMismatch {
    /// Two live withdrawals under different transactions name one reserve's one pay-in: a second order, or a retry
    /// sent as a new request after a lost answer. A lost answer is followed by a status question under the first
    /// transaction (`REQ-ORD-1`), never by a second withdrawal.
    PayInSpentTwice,
    /// One transaction names two different withdrawals: a repeat must be the same request (`INV-8`).
    TransactionReused,
}

/// Holds two withdrawals to "one pay-in, one withdrawal" (`REQ-ORD-46`, `INV-8`): the same request repeated under one
/// transaction is a safe retry and passes; two requests under different transactions that name one reserve's one
/// pay-in, live, are refused, and so is one transaction naming two different requests.
pub fn check_pay_in_spent_once(
    first: &Statement<Operation>,
    second: &Statement<Operation>,
) -> Result<(), Vec<SpendMismatch>> {
    let (Operation::Withdrawal(a), Operation::Withdrawal(b)) =
        (&first.statement, &second.statement)
    else {
        return Ok(());
    };
    if a.transaction == b.transaction {
        return if a == b {
            Ok(())
        } else {
            Err(alloc::vec![SpendMismatch::TransactionReused])
        };
    }
    if !a.dry_run
        && !b.dry_run
        && a.provider == b.provider
        && a.pay_in.is_some()
        && a.pay_in == b.pay_in
    {
        return Err(alloc::vec![SpendMismatch::PayInSpentTwice]);
    }
    Ok(())
}
