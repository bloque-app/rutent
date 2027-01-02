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
//! 4. **The withdrawal**: from protocol 7.0.0 a live withdrawal names exactly one [`Funding`] it rests on, by kind: a
//!    confirmed pay-in, the arrival that opened the order (`REQ-ORD-13`), or the authorisation of the holder's own
//!    account at the reserve ([`Withdrawal::funding`](super::Withdrawal), [`check_withdrawal_names_its_funding`]).
//!    A pay-in it spends is of the same order, reserve, asset, amount, method and check ([`check_withdrawal_funding`]),
//!    and each funding is spent by one withdrawal at most ([`check_funding_spent_once`]).
//!
//! One payment backs one pay-in: one instructions id has one pay-in at most, one pay-in id is one confirmation for
//! good, and one public movement backs one pay-in at most ([`check_one_pay_in`]).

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

/// The least time pay-in instructions must still hold for Core to show them to a payer: 10 minutes. A payer shown
/// instructions about to expire pays late, and a late payment funds nothing by itself
/// ([`PayInRejection::PaidAfterExpiry`]), so instructions with less left are reissued under a new id instead
/// ([`instructions_may_be_shown`]). Instructions that hold less than this from when they were made are refused
/// ([`PayInViolation::HoldsTooShortToPay`]). Ten minutes covers a mobile or bank payment typed by hand; a shorter
/// window would make late payments the common case.
pub const PAY_IN_MIN_SECONDS_LEFT: i64 = 600;

/// The first protocol major under which a live withdrawal must name its funding. A statement under an older protocol
/// version in force is read under that version's rules until its cutover (`REQ-PRT-4`).
pub const FUNDING_REQUIRED_FROM_MAJOR: u64 = 7;

/// What a live withdrawal rests on, by `kind` (`REQ-ORD-46`; 7.0.0): exactly one. Each is spent by one withdrawal at
/// most ([`check_funding_spent_once`]). A pay-in and an arrival both name a credit by the reserve's per-credit
/// reference (`REQ-ORD-23`), so one credit is one funding whichever of the two kinds names it ([`Funding::credit`]).
/// Schema: `urn:rutent:provider-role:operation#/$defs/funding`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Funding {
    /// A confirmed pay-in at the reserve, by the id its confirmation gives it ([`check_withdrawal_funding`]).
    PayIn(PayInFunding),
    /// The arrival that opened the order on an automatic deposit (`REQ-ORD-13`), by its notice's transaction.
    Arrival(ArrivalFunding),
    /// The holder's own account at the reserve, by the authorisation the withdrawal rests on (`REQ-AUZ-3`).
    Account(AccountFunding),
}

impl Funding {
    /// The reserve's per-credit reference (`REQ-ORD-23`) this funding names: a pay-in's id or an arrival notice's
    /// transaction, which are the same reference for the same credit. An account authorisation is no credit, and
    /// names none.
    pub fn credit(&self) -> Option<&str> {
        match self {
            Funding::PayIn(f) => Some(&f.pay_in),
            Funding::Arrival(f) => Some(&f.transaction),
            Funding::Account(_) => None,
        }
    }

    /// Whether two fundings at one reserve are one: the same credit, by pay-in or by arrival, or the same account
    /// authorisation.
    fn is_one_with(&self, other: &Funding) -> bool {
        match (self.credit(), other.credit()) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self == other,
            _ => false,
        }
    }
}

/// A pay-in funding a withdrawal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInFunding {
    /// The pay-in's id, as the reserve's confirmation gives it: the reserve's per-credit reference (`REQ-ORD-23`).
    pub pay_in: String,
}

/// An arrival funding a withdrawal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArrivalFunding {
    /// The arrival notice's transaction: the reserve's per-credit reference.
    pub transaction: String,
}

/// The holder's own account funding a withdrawal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountFunding {
    /// The authorisation the withdrawal rests on.
    pub authorisation: String,
}

/// What Core holds when it checks a withdrawal against the pay-in it spends ([`check_withdrawal_funding`]). It is
/// never sent to a provider. Schema: `urn:rutent:provider-role:pay-in-confirmation#/$defs/funding_context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FundingContext {
    /// The order Core holds for the withdrawal's transaction.
    pub order: String,
    /// Whether the reserve's outer node is a public network: true unless the reserve's advertisement declares it a
    /// private node (`REQ-CAT-22`), so a node on neither list is held public, failing closed. On a public network the
    /// confirmation names its transaction and a reader must see it, whatever method it states.
    pub public_node: bool,
    /// The tuple's evidence floor (`REQ-ORD-39`): the weakest grade that counts.
    pub floor: EvidenceGrade,
    /// What Core holds funds the order: a pay-in under the order's instructions, the arrival that opened it, or the
    /// holder's own account under the authorisation Core holds for it ([`check_withdrawal_funds_its_order`]).
    pub funded_by: OrderFunding,
}

/// What Core holds funds an order (7.0.0), so a withdrawal for it may name only that funding
/// ([`check_withdrawal_funds_its_order`]). Schema: `urn:rutent:provider-role:pay-in-confirmation#/$defs/order_funding`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrderFunding {
    /// The order is paid in at the reserve under instructions Core asked for: only a pay-in under them funds it
    /// ([`check_withdrawal_funding`]).
    PayIn,
    /// An arrival opened the order (`REQ-ORD-13`): only that arrival, by its notice's transaction, funds it.
    Arrival(ArrivalFunding),
    /// The holder's own account funds the order, under the authorisation Core holds for it (`REQ-AUZ-3`).
    Account(AccountFunding),
}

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
/// says: graded at or above the tuple's floor, and, on a public network, only once a reader has seen its
/// `public_transaction`, whatever method it states ([`check_withdrawal_funding`]). Schema:
/// `urn:rutent:provider-role:pay-in-confirmation#/$defs/confirmation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInConfirmation {
    /// The pay-in's own id: the reserve's per-credit reference (`REQ-ORD-23`), the same in every statement of it and
    /// the `transaction` an arrival notice of that credit carries. A withdrawal names it.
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

/// A rejected pay-in. It funds nothing; Core raises the order to the operator with it, never folding it into "not
/// confirmed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayInRejected {
    /// Why, by class.
    pub reason: PayInRejection,
    /// How much arrived, in the origin unit: named for a late payment or another amount, so the operator sees it;
    /// absent where the instructions expired with nothing paid ([`check_pay_in_answer`]).
    #[serde(
        default,
        deserialize_with = "crate::provider_role::types::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub amount: Option<String>,
}

/// Why a pay-in won't be confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayInRejection {
    /// The instructions expired with nothing paid under them. It names no amount.
    Expired,
    /// A payment arrived after the instructions expired. It names the amount; it funds nothing by itself, and the
    /// operator decides on it.
    PaidAfterExpiry,
    /// Another amount arrived than the instructions state, short or over. It names the amount; it funds nothing by
    /// itself, and is returned or handled as `REQ-ORD-23` says.
    AmountDiffers,
    /// The rail returned it, or the reserve sent it back.
    Returned,
    /// It was confirmed, then reversed (a chargeback or a recall). Before a withdrawal spent it, nothing is
    /// withdrawn and the order is cancelled (`REQ-ORD-40`); after, the reserve carries the loss (`REQ-ORD-30`).
    Reversed,
}

/// Whether a protocol version is one under which a live withdrawal must name its funding: major
/// [`FUNDING_REQUIRED_FROM_MAJOR`] or later. A version that isn't `major.minor.patch` is held to it, failing closed.
pub fn requires_funding(protocol_version: &str) -> bool {
    protocol_version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u64>().ok())
        .is_none_or(|major| major >= FUNDING_REQUIRED_FROM_MAJOR)
}

/// A live withdrawal, under protocol 7.0.0 or later, that names no funding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamesNoFunding;

/// Holds a live withdrawal under protocol 7.0.0 or later to naming the one funding it rests on; the schema says the
/// same, and names one at most, as [`Funding`] holds one. A dry run, any other operation, and a statement under an
/// older version in force pass.
pub fn check_withdrawal_names_its_funding(
    operation: &Statement<Operation>,
) -> Result<(), NamesNoFunding> {
    match &operation.statement {
        Operation::Withdrawal(w)
            if !w.dry_run
                && w.funding.is_none()
                && requires_funding(&operation.protocol_version) =>
        {
            Err(NamesNoFunding)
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
    /// The instructions hold less than [`PAY_IN_MIN_SECONDS_LEFT`] from when they were made, so they could never be
    /// shown to a payer.
    HoldsTooShortToPay,
    /// `arrived_at` is no time in the schema's form, or after the confirmation was made.
    ArrivedAfterItWasStated,
    /// A confirmation names no evidence.
    NoEvidence,
    /// A confirmation checked by hand claims evidence graded above the reserve's bare word (grade 4).
    ByHandGradedAboveTheReservesWord,
    /// A confirmation of a pay-in on a public chain names no transaction, one not in its canonical spelling, or none
    /// of its position in it, so no reader can see it, nothing keys it as one movement, and the reserve's statement
    /// would be all there is.
    ChainPayInWithoutItsTransaction,
}

/// Holds a reserve's pay-in instructions to their rules: the reserve's own, a method value of 1 to
/// [`PAY_IN_METHOD_VALUE_MAX`] characters, and an expiry at least [`PAY_IN_MIN_SECONDS_LEFT`] and at most
/// [`PAY_IN_INSTRUCTIONS_MAX_SECONDS`] after they were made. The signature is verified outside this pure check.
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
    } else {
        match seconds_between(&statement.made_at, &held.expires_at) {
            Some(s) if s < PAY_IN_MIN_SECONDS_LEFT => out.push(PayInViolation::HoldsTooShortToPay),
            Some(s) if s <= PAY_IN_INSTRUCTIONS_MAX_SECONDS => {}
            _ => out.push(PayInViolation::ExpiresBeyondItsBound),
        }
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Whether Core may show these instructions to a payer at `now`, an RFC 3339 UTC time: only while at least
/// [`PAY_IN_MIN_SECONDS_LEFT`] of them is left. Past that, Core asks the reserve for new instructions under a new id.
/// A time that isn't in the schema's form shows nothing, failing closed.
pub fn instructions_may_be_shown(statement: &Statement<PayInInstructions>, now: &str) -> bool {
    well_formed_time(now)
        && well_formed_time(&statement.statement.expires_at)
        && seconds_between(now, &statement.statement.expires_at)
            .is_some_and(|left| left >= PAY_IN_MIN_SECONDS_LEFT)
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
    if held.method == PayInMethodKind::ChainAddress && !names_its_movement(held) {
        out.push(PayInViolation::ChainPayInWithoutItsTransaction);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Whether a confirmation names its public movement whole: a canonical transaction and its position in it.
fn names_its_movement(held: &PayInConfirmation) -> bool {
    held.public_transaction
        .as_ref()
        .is_some_and(|t| t.is_canonical() && t.log_position.is_some())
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

/// Two confirmations that would make one payment back two pay-ins, or one pay-in two things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayInRestated {
    /// One reserve's two statements under one pay-in id differ in a field, or were signed with different keys: one
    /// pay-in id is one confirmation for good, as one instructions id is one set of instructions.
    RestatedUnderOneId,
    /// One reserve confirms two pay-ins under one instructions id: instructions have one pay-in at most, and a second
    /// payment under them is a late, short or over payment for the operator, never a second pay-in.
    TwoPayInsUnderOneInstructions,
    /// Two pay-ins name one public movement, by its transaction and its position in it, whichever reserves confirm
    /// them: one movement backs one pay-in at most. Where either names no position, one transaction is held one
    /// movement, failing closed.
    OneMovementBacksTwoPayIns,
}

/// Holds two pay-in confirmations to "one payment, one pay-in": where one reserve names one pay-in id in both, every
/// field and the signing key are the same; one reserve's two pay-ins have different instructions; and no two pay-ins
/// name one public movement. Core holds each confirmation it takes against every one it holds.
pub fn check_one_pay_in(
    earlier: &Statement<PayInConfirmation>,
    later: &Statement<PayInConfirmation>,
) -> Result<(), Vec<PayInRestated>> {
    let (a, b) = (&earlier.statement, &later.statement);
    let one_reserve = earlier.maker == later.maker && a.provider == b.provider;
    let mut out = Vec::new();
    if one_reserve && a.pay_in == b.pay_in {
        if a != b
            || earlier.signature.key != later.signature.key
            || earlier.deployment != later.deployment
        {
            out.push(PayInRestated::RestatedUnderOneId);
        }
        return if out.is_empty() { Ok(()) } else { Err(out) };
    }
    if one_reserve && a.instructions == b.instructions {
        out.push(PayInRestated::TwoPayInsUnderOneInstructions);
    }
    if let (Some(x), Some(y)) = (&a.public_transaction, &b.public_transaction) {
        let positions_differ =
            matches!((x.log_position, y.log_position), (Some(p), Some(q)) if p != q);
        if x.hash.eq_ignore_ascii_case(&y.hash) && !positions_differ {
            out.push(PayInRestated::OneMovementBacksTwoPayIns);
        }
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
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
    /// A rejection for a late payment or another amount names no amount: what arrived always reaches the operator.
    RejectedWithoutTheAmountPaid,
    /// A rejection for instructions that expired with nothing paid names an amount: a payment that arrived is a
    /// late payment, rejected as one.
    ExpiredNamingAnAmount,
}

/// Holds a reserve's answer to a pay-in instructions request or confirmation question: the reserve asked's own, under
/// the question's transaction, and, where it carries a statement, that statement bound to what was asked. A
/// `confirmed` answer is also held to the instructions Core holds by [`check_confirmed_payment`], which this check,
/// given only the question, can't see. The signatures are verified outside this pure check.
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
            match &answered.outcome {
                PayInConfirmationOutcome::Confirmed(confirmed) => {
                    let held = &confirmed.confirmation.statement;
                    if confirmed.confirmation.maker != asked.provider
                        || held.provider != asked.provider
                    {
                        out.push(PayInAnswerMismatch::OfAnotherReserve);
                    }
                    if held.instructions != asked.instructions {
                        out.push(PayInAnswerMismatch::ConfirmsOtherInstructions);
                    }
                }
                PayInConfirmationOutcome::Rejected(rejected) => match rejected.reason {
                    PayInRejection::PaidAfterExpiry | PayInRejection::AmountDiffers
                        if rejected.amount.is_none() =>
                    {
                        out.push(PayInAnswerMismatch::RejectedWithoutTheAmountPaid);
                    }
                    PayInRejection::Expired if rejected.amount.is_some() => {
                        out.push(PayInAnswerMismatch::ExpiredNamingAnAmount);
                    }
                    _ => {}
                },
                PayInConfirmationOutcome::NotConfirmed(_)
                | PayInConfirmationOutcome::Refused(_) => {}
            }
        }
        _ => out.push(PayInAnswerMismatch::NotAPayInAnswer),
    }
    out.dedup();
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// How a live withdrawal fails to rest on a confirmed pay-in of the same order, reserve, asset and amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundingMismatch {
    /// The operation isn't a live withdrawal, or the answer isn't a pay-in confirmation's result.
    NotALiveWithdrawal,
    /// The withdrawal names no funding, or another kind than a pay-in.
    NotFundedByAPayIn,
    /// The withdrawal names another kind of funding than the one Core holds for its order: for example an order paid
    /// in by instructions, withdrawn under the holder's account ([`check_withdrawal_funds_its_order`]).
    AnotherKindThanItsOrder,
    /// It names another arrival than the one that opened its order.
    AnotherArrivalThanItsOrder,
    /// It names another authorisation than the one Core holds for its order.
    AnotherAuthorisationThanItsOrder,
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
    /// The instructions are for another order than the one Core holds for the withdrawal's transaction.
    AnotherOrder,
    /// The confirmation states another method than its instructions: a chain pay-in confirmed as an account
    /// transfer would need no reader.
    AnotherMethod,
    /// The confirmation states another check than its instructions: a pay-in checked by hand confirmed as checked
    /// automatically would grade above the reserve's word.
    AnotherCheck,
    /// The reserve's outer node is a public network and the confirmation names no canonical transaction with its
    /// position, whatever method it states: a reader must see it.
    PublicPayInWithoutItsTransaction,
    /// A confirmation checked by hand on a public network: there, independent evidence exists, and the reserve's
    /// bare word never counts.
    ByHandOnAPublicNode,
    /// The confirmation's best evidence grades below the tuple's floor: a confirmation checked by hand, grade 4,
    /// counts only where the floor admits grade 4.
    BelowTheFloor,
}

/// Holds a live withdrawal to the pay-in it spends (`REQ-ORD-46`): the reserve's instructions, for the order Core holds
/// for the withdrawal's transaction; its answer confirming a pay-in under them, with the instructions' method and
/// check; and the withdrawal naming that pay-in, all one reserve's, with one asset, amount, outer node and inner node,
/// the pay-in arriving while the instructions held, for an order Core holds as paid in
/// ([`check_withdrawal_funds_its_order`]). On a public network the confirmation names its movement and is never
/// checked by hand, whatever its method; and its best evidence is at or above the tuple's floor, a confirmation
/// checked by hand counting as grade 4 whatever its evidence claims, so this check holds that by itself. Signatures are
/// verified outside this pure check; that a reader saw the movement is Core's to hold before the withdrawal, and that
/// no other withdrawal spent the pay-in is Core's log's ([`check_funding_spent_once`], [`check_one_pay_in`]).
pub fn check_withdrawal_funding(
    context: &FundingContext,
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
    let Some(Funding::PayIn(PayInFunding { pay_in })) = &w.funding else {
        return Err(alloc::vec![FundingMismatch::NotFundedByAPayIn]);
    };
    check_withdrawal_funds_its_order(context, withdrawal).map_err(|m| alloc::vec![m])?;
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
    if i.order != context.order {
        out.push(FundingMismatch::AnotherOrder);
    }
    if c.method != i.method.kind {
        out.push(FundingMismatch::AnotherMethod);
    }
    if c.checked != i.checked {
        out.push(FundingMismatch::AnotherCheck);
    }
    if context.public_node && !names_its_movement(c) {
        out.push(FundingMismatch::PublicPayInWithoutItsTransaction);
    }
    if context.public_node && (c.checked == PayInCheck::ByHand || i.checked == PayInCheck::ByHand) {
        out.push(FundingMismatch::ByHandOnAPublicNode);
    }
    // A confirmation checked by hand is the reserve's bare word, grade 4, whatever grade its evidence claims.
    let by_hand = c.checked == PayInCheck::ByHand || i.checked == PayInCheck::ByHand;
    if c.evidence
        .iter()
        .map(|piece| {
            if by_hand {
                piece.grade.max(EvidenceGrade::Statement)
            } else {
                piece.grade
            }
        })
        .min()
        .is_none_or(|best| best > context.floor)
    {
        out.push(FundingMismatch::BelowTheFloor);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Holds a live withdrawal to the funding Core holds for its order (`REQ-ORD-46`, `REQ-ORD-13`, `REQ-AUZ-3`; 7.0.0):
/// an order paid in by instructions is withdrawn only by a pay-in (which [`check_withdrawal_funding`] holds to those
/// instructions), an order an arrival opened only by that arrival, and an order of the holder's own account only
/// under the authorisation Core holds for it. It sees only what Core gives it in `context.funded_by`; what it can't
/// see is listed in the provider-role README as Core's.
pub fn check_withdrawal_funds_its_order(
    context: &FundingContext,
    withdrawal: &Statement<Operation>,
) -> Result<(), FundingMismatch> {
    let Operation::Withdrawal(w) = &withdrawal.statement else {
        return Err(FundingMismatch::NotALiveWithdrawal);
    };
    if w.dry_run {
        return Err(FundingMismatch::NotALiveWithdrawal);
    }
    match (&context.funded_by, &w.funding) {
        (OrderFunding::PayIn, Some(Funding::PayIn(_))) => Ok(()),
        (OrderFunding::Arrival(held), Some(Funding::Arrival(named))) => {
            if held == named {
                Ok(())
            } else {
                Err(FundingMismatch::AnotherArrivalThanItsOrder)
            }
        }
        (OrderFunding::Account(held), Some(Funding::Account(named))) => {
            if held == named {
                Ok(())
            } else {
                Err(FundingMismatch::AnotherAuthorisationThanItsOrder)
            }
        }
        _ => Err(FundingMismatch::AnotherKindThanItsOrder),
    }
}

/// How a confirmed pay-in differs from the instructions it names (`REQ-ORD-45`; 7.0.0): money did arrive, but not
/// what the instructions asked. Such an answer is never accepted as `confirmed` and never lost: Core records what
/// arrived, as the confirmation states it, and raises it to the operator, as it does a rejection
/// ([`check_confirmed_payment`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentDiffers {
    /// The answer, or the confirmation it carries, isn't the instructions' reserve's.
    OfAnotherReserve,
    /// The confirmation is under other instructions.
    OtherInstructions,
    /// It arrived after the instructions expired: a late payment.
    PaidLate,
    /// Less arrived than the instructions ask: a short payment.
    PaidShort,
    /// More arrived than the instructions ask: an over payment.
    PaidOver,
    /// Its amount isn't a positive decimal integer, so it can't be compared.
    AmountUnreadable,
    /// Another asset arrived.
    AnotherAsset,
    /// It arrived at another outer node, or for another inner node.
    AnotherEnd,
}

/// Holds a reserve's `confirmed` answer to the instructions Core holds for it (`REQ-ORD-45`; 7.0.0), naming each way
/// the payment differs. Core runs it on every confirmed answer before it counts one: an answer it refuses is never
/// counted as confirmed, and since money arrived, Core records what arrived and raises it to the operator, never as
/// `not_confirmed`. An answer that isn't `confirmed` passes: its own class says what happened
/// ([`check_pay_in_answer`]).
pub fn check_confirmed_payment(
    instructions: &Statement<PayInInstructions>,
    answer: &Statement<ResultBody>,
) -> Result<(), Vec<PaymentDiffers>> {
    let ResultBody::PayInConfirmation(answered) = &answer.statement else {
        return Ok(());
    };
    let PayInConfirmationOutcome::Confirmed(confirmed) = &answered.outcome else {
        return Ok(());
    };
    let (i, c) = (&instructions.statement, &confirmed.confirmation.statement);
    let mut out = Vec::new();
    if [
        answer.maker.as_str(),
        confirmed.confirmation.maker.as_str(),
        c.provider.as_str(),
    ]
    .iter()
    .any(|maker| *maker != instructions.maker || *maker != i.provider)
    {
        out.push(PaymentDiffers::OfAnotherReserve);
    }
    if c.instructions != i.instructions {
        out.push(PaymentDiffers::OtherInstructions);
    }
    if !not_before(&i.expires_at, &c.arrived_at) {
        out.push(PaymentDiffers::PaidLate);
    }
    match compare_amounts(&c.amount, &i.amount) {
        Some(core::cmp::Ordering::Less) => out.push(PaymentDiffers::PaidShort),
        Some(core::cmp::Ordering::Greater) => out.push(PaymentDiffers::PaidOver),
        Some(core::cmp::Ordering::Equal) => {}
        None => out.push(PaymentDiffers::AmountUnreadable),
    }
    if c.asset != i.asset {
        out.push(PaymentDiffers::AnotherAsset);
    }
    if c.origin != i.origin || c.destination != i.destination {
        out.push(PaymentDiffers::AnotherEnd);
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

/// Compares two positive decimal integer strings with no leading zero, by value; `None` if either isn't one.
fn compare_amounts(a: &str, b: &str) -> Option<core::cmp::Ordering> {
    let readable =
        |x: &str| !x.is_empty() && !x.starts_with('0') && x.bytes().all(|d| d.is_ascii_digit());
    (readable(a) && readable(b)).then(|| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
}

/// Two withdrawals that would spend one funding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendMismatch {
    /// Two live withdrawals under different transactions name one reserve's one funding: one credit, whether as a
    /// pay-in or as an arrival, or one account authorisation; a second order, or a retry sent as a new request after a
    /// lost answer. A lost answer is followed by a status question under the
    /// first transaction (`REQ-ORD-1`), never by a second withdrawal.
    FundingSpentTwice,
    /// One transaction names two different withdrawals: a repeat must be the same request (`INV-8`).
    TransactionReused,
}

/// Holds two withdrawals to "one funding, one withdrawal" (`REQ-ORD-46`, `REQ-ORD-23`, `INV-8`): the same request
/// repeated under one transaction is a safe retry and passes; two requests under different transactions that name one
/// reserve's one funding, live, are refused, and so is one transaction naming two different requests. One credit is
/// one funding whether a withdrawal names it as a pay-in or as an arrival ([`Funding::credit`]); an account
/// authorisation is no credit and is one funding only with itself.
pub fn check_funding_spent_once(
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
        && a.funding
            .as_ref()
            .zip(b.funding.as_ref())
            .is_some_and(|(x, y)| x.is_one_with(y))
    {
        return Err(alloc::vec![SpendMismatch::FundingSpentTwice]);
    }
    Ok(())
}
