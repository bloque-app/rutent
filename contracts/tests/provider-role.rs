//! The provider-role contract's tests (`T-002-01`, `T-002-02`, `T-002-03`): its schemas against its fixtures, its Rust types
//! against its schemas, and its Rust validation.

use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::{Registry, Validator};
use rutent_contracts::provider_role::{
    self, Advertisement, AmountMismatch, AnswerMismatch, ArrivalAnswer, ArrivalNotice,
    ArrivalOutcome, ArrivalQuestion, Category, ContextMismatch, CreditRestated, Credits,
    Deployment, Hold, NodeRef, Operation, OuterNode, RedemptionRefused, Remainder, ResultBody,
    RuleViolation, Statement, StatementShape, Terms, TermsViolation, TransferOutcome, TupleTerms,
};
use rutent_contracts::provider_role::{
    AccountFunding, ArrivalFunding, EvidenceGrade, Funding, InformationRestated, OrderFunding,
    PaymentDiffers,
};
use rutent_contracts::provider_role::{
    DepositDestination, HandOnStartMismatch, HoldMismatch, HoldOutcome, HoldRequest,
    InnerSegmentsMismatch, InnerSegmentsOutcome, InnerSegmentsQuery, ProtocolVersions,
    StatusMismatch, StatusOutcome, StatusQuery,
};
use rutent_contracts::provider_role::{
    FundingContext, FundingMismatch, InformationMismatch, InformationRequest, InformationSchema,
    InformationSchemaViolation, InstructionsRestated, ObservationMismatch, Pause, PauseViolation,
    PayInAnswerMismatch, PayInConfirmation, PayInInstructions, PayInRestated, PayInViolation,
    SchemaDigest, SpendMismatch,
};
use rutent_contracts::provider_role::{
    InnerSegments, InnerSegmentsViolation, PAYER_INSTRUCTION_VALUE_MAX, PayerInstruction,
    PayerInstructionKind, PayerInstructionMismatch, ReserveRecord, Standing,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Every schema of the contract, registered by `$id` as `urn:rutent:provider-role:<name>`.
const SCHEMAS: [&str; 21] = [
    "common",
    "declarations",
    "reserve-declaration",
    "advertisement",
    "statement-envelope",
    "operation",
    "result",
    "judgement",
    "reversal-confirmation",
    "terms",
    "hold",
    "reserve-record",
    "arrival-notice",
    "arrival-question",
    "arrival-answer",
    "inner-segments",
    "pay-in-instructions",
    "pay-in-confirmation",
    "pause",
    "information-request",
    "information-schema",
];

/// The shapes fixtures are written in. A fixture's shape is the longest of these its file name starts with,
/// followed by `-`. `successive-advertisements`, `answered-operation`, `arrival-notices` and
/// `answered-arrival-question` are bundles of values, not schemas of their own: see [`SuccessiveAdvertisements`],
/// [`AnsweredOperation`], [`ArrivalNotices`] and [`AnsweredArrivalQuestion`].
const SHAPES: [&str; 33] = [
    "advertisement",
    "statement-envelope",
    "operation",
    "result",
    "terms",
    "hold",
    "reserve-record",
    "arrival-notice",
    "arrival-question",
    "arrival-answer",
    "inner-segments",
    "successive-advertisements",
    "answered-operation",
    "arrival-notices",
    "answered-arrival-question",
    "published-inner-segments",
    "answered-status-query",
    "answered-hold",
    "answered-inner-segments-query",
    "answered-hand-on-start",
    "pay-in-instructions",
    "pay-in-confirmation",
    "pause",
    "information-request",
    "funded-withdrawal",
    "withdrawals-against-one-funding",
    "pay-in-instructions-pair",
    "pay-in-confirmations-pair",
    "paused-and-lifted",
    "pauses-in-arrival-order",
    "answered-information-request",
    "answered-observation",
    "answered-pay-in",
];

/// The members of a `funded-withdrawal` bundle (7.0.0): what Core holds for the withdrawal (its order, whether the
/// node is public, the tuple's floor), the reserve's pay-in instructions, its answer confirming a pay-in under them,
/// and the operator's live withdrawal spending it (`check_withdrawal_funding`).
const FUNDED_WITHDRAWAL_MEMBERS: [(&str, &str); 4] = [
    (
        "context",
        "urn:rutent:provider-role:pay-in-confirmation#/$defs/funding_context",
    ),
    (
        "instructions",
        "urn:rutent:provider-role:pay-in-instructions",
    ),
    ("confirmation", "urn:rutent:provider-role:result"),
    ("withdrawal", "urn:rutent:provider-role:operation"),
];

/// A `funded-withdrawal` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FundedWithdrawal {
    context: FundingContext,
    instructions: Statement<PayInInstructions>,
    confirmation: Statement<ResultBody>,
    withdrawal: Statement<Operation>,
}

/// The members of a `withdrawals-against-one-funding` bundle (7.0.0): two of the operator's withdrawals
/// (`check_funding_spent_once`).
const WITHDRAWALS_AGAINST_ONE_FUNDING_MEMBERS: [(&str, &str); 2] = [
    ("first", "urn:rutent:provider-role:operation"),
    ("second", "urn:rutent:provider-role:operation"),
];

/// A `withdrawals-against-one-funding` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WithdrawalsAgainstOneFunding {
    first: Statement<Operation>,
    second: Statement<Operation>,
}

/// The members of a `pay-in-instructions-pair` bundle (7.0.0): two of a reserve's instructions
/// (`check_one_instructions`).
const PAY_IN_INSTRUCTIONS_PAIR_MEMBERS: [(&str, &str); 2] = [
    ("earlier", "urn:rutent:provider-role:pay-in-instructions"),
    ("later", "urn:rutent:provider-role:pay-in-instructions"),
];

/// A `pay-in-instructions-pair` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PayInInstructionsPair {
    earlier: Statement<PayInInstructions>,
    later: Statement<PayInInstructions>,
}

/// The members of a `pay-in-confirmations-pair` bundle (7.0.0): two pay-in confirmations Core holds
/// (`check_one_pay_in`).
const PAY_IN_CONFIRMATIONS_PAIR_MEMBERS: [(&str, &str); 2] = [
    ("earlier", "urn:rutent:provider-role:pay-in-confirmation"),
    ("later", "urn:rutent:provider-role:pay-in-confirmation"),
];

/// A `pay-in-confirmations-pair` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PayInConfirmationsPair {
    earlier: Statement<PayInConfirmation>,
    later: Statement<PayInConfirmation>,
}

/// The members of a `pauses-in-arrival-order` bundle (7.0.0): a pause or lift Core holds, and one arriving after it
/// (`check_pause_arrival`).
const PAUSES_IN_ARRIVAL_ORDER_MEMBERS: [(&str, &str); 2] = [
    ("held", "urn:rutent:provider-role:pause"),
    ("arriving", "urn:rutent:provider-role:pause"),
];

/// A `pauses-in-arrival-order` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PausesInArrivalOrder {
    held: Statement<Pause>,
    arriving: Statement<Pause>,
}

/// The members of a `paused-and-lifted` bundle (7.0.0): a provider's pause and a lift (`check_lift`).
const PAUSED_AND_LIFTED_MEMBERS: [(&str, &str); 2] = [
    ("paused", "urn:rutent:provider-role:pause"),
    ("lifted", "urn:rutent:provider-role:pause"),
];

/// A `paused-and-lifted` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PausedAndLifted {
    paused: Statement<Pause>,
    lifted: Statement<Pause>,
}

/// The members of an `answered-information-request` bundle (7.0.0): the schema the provider declares, the schemas the
/// operator accepted for it, its request, and the operator's answer (`check_information_request`,
/// `check_information_answer`, and the answer's document against the schema).
const ANSWERED_INFORMATION_REQUEST_MEMBERS: [(&str, &str); 4] = [
    ("schema", "urn:rutent:provider-role:information-schema"),
    (
        "accepted",
        "urn:rutent:provider-role:information-request#/$defs/accepted_schemas",
    ),
    ("request", "urn:rutent:provider-role:information-request"),
    ("answer", "urn:rutent:provider-role:operation"),
];

/// An `answered-information-request` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredInformationRequest {
    schema: InformationSchema,
    accepted: Vec<SchemaDigest>,
    request: Statement<InformationRequest>,
    answer: Statement<Operation>,
}

impl AnsweredInformationRequest {
    /// The bundle's rules, the declared schema's subset among them, then the answer's document against the schema, as
    /// a reader's validator holds it.
    fn check(&self) -> Result<(), String> {
        let subset = provider_role::check_information_schema(&self.schema);
        if !subset.is_empty() {
            return Err(format!("{subset:?}"));
        }
        provider_role::check_information_request(
            &self.request,
            std::slice::from_ref(&self.schema),
            &self.accepted,
            &sha256_hex,
        )
        .map_err(|v| format!("{v:?}"))?;
        provider_role::check_information_answer(&self.request, &self.answer)
            .map_err(|v| format!("{v:?}"))?;
        let Operation::InformationAnswer(answer) = &self.answer.statement else {
            return Err("NotAnInformationAnswer".to_owned());
        };
        let validator = jsonschema::options()
            .offline()
            .build(&self.schema.schema)
            .map_err(|e| format!("the declared schema builds: {e}"))?;
        if validator.is_valid(&answer.answer) {
            Ok(())
        } else {
            Err("AnswerFailsItsSchema".to_owned())
        }
    }
}

/// The members of an `answered-observation` bundle (7.0.0): the operator's observation and the provider's answer
/// (`check_observation_answer`).
const ANSWERED_OBSERVATION_MEMBERS: [(&str, &str); 2] = [
    ("question", "urn:rutent:provider-role:operation"),
    ("answer", "urn:rutent:provider-role:result"),
];

/// The members of an `answered-pay-in` bundle (7.0.0): the operator's pay-in instructions request or confirmation
/// question and the reserve's answer (`check_pay_in_answer`).
const ANSWERED_PAY_IN_MEMBERS: [(&str, &str); 2] = [
    ("question", "urn:rutent:provider-role:operation"),
    ("answer", "urn:rutent:provider-role:result"),
];

/// An `answered-observation` or `answered-pay-in` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestionAndAnswer {
    question: Statement<Operation>,
    answer: Statement<ResultBody>,
}

/// The members of an `answered-status-query` bundle: the operator's enveloped status question and the provider's
/// enveloped answer (`check_status_answer`, 4.0.0).
const ANSWERED_STATUS_QUERY_MEMBERS: [(&str, &str); 2] = [
    ("question", "urn:rutent:provider-role:operation"),
    ("answer", "urn:rutent:provider-role:result"),
];

/// The members of an `answered-hold` bundle: the operator's enveloped hold request and the reserve's enveloped answer
/// (`check_hold_answer`, 4.0.0).
const ANSWERED_HOLD_MEMBERS: [(&str, &str); 2] = [
    ("request", "urn:rutent:provider-role:operation"),
    ("answer", "urn:rutent:provider-role:result"),
];

/// The members of an `answered-inner-segments-query` bundle: the operator's enveloped question of a private node's record
/// and the provider's enveloped answer (`check_inner_segments_answer`, 4.0.0, `T-020-58`).
const ANSWERED_INNER_SEGMENTS_QUERY_MEMBERS: [(&str, &str); 2] = [
    ("question", "urn:rutent:provider-role:operation"),
    ("answer", "urn:rutent:provider-role:result"),
];

/// The members of an `answered-hand-on-start` bundle: the operator's enveloped hand-on start question and the reserve's
/// enveloped answer (`check_hand_on_start_answer`, 5.0.0, Shape A).
const ANSWERED_HAND_ON_START_MEMBERS: [(&str, &str); 2] = [
    ("question", "urn:rutent:provider-role:operation"),
    ("answer", "urn:rutent:provider-role:result"),
];

/// An `answered-hand-on-start` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredHandOnStart {
    question: Statement<Operation>,
    answer: Statement<ResultBody>,
}

impl AnsweredHandOnStart {
    fn check(&self) -> Result<(), String> {
        provider_role::check_hand_on_start_answer(&self.question, &self.answer)
            .map_err(|v| format!("{v:?}"))
    }
}

/// An `answered-inner-segments-query` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredInnerSegmentsQuery {
    question: Statement<Operation>,
    answer: Statement<ResultBody>,
}

impl AnsweredInnerSegmentsQuery {
    fn check(&self) -> Result<(), String> {
        provider_role::check_inner_segments_answer(&self.question.statement, &self.answer)
            .map_err(|v| format!("{v:?}"))
    }
}

/// An `answered-status-query` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredStatusQuery {
    question: Statement<Operation>,
    answer: Statement<ResultBody>,
}

impl AnsweredStatusQuery {
    fn check(&self) -> Result<(), String> {
        provider_role::check_status_answer(&self.question, &self.answer)
            .map_err(|v| format!("{v:?}"))
    }
}

/// An `answered-hold` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredHold {
    request: Statement<Operation>,
    answer: Statement<ResultBody>,
}

impl AnsweredHold {
    fn check(&self) -> Result<(), String> {
        provider_role::check_hold_answer(&self.request, &self.answer).map_err(|v| format!("{v:?}"))
    }
}

/// The versions a fixture's statement is read under: its own, with none older (4.0.0's versions in force), at the
/// time it was made.
fn own_context<T>(statement: &Statement<T>) -> (ProtocolVersions, String) {
    (
        ProtocolVersions::only(statement.protocol_version.clone()),
        statement.made_at.clone(),
    )
}

/// The members of a `successive-advertisements` bundle: the provider's accepted advertisement and the one that
/// follows it, each an enveloped advertisement, for the rules that relate them (`validate_successor`).
const SUCCESSIVE_ADVERTISEMENTS_MEMBERS: [(&str, &str); 2] = [
    ("previous", "urn:rutent:provider-role:advertisement"),
    ("next", "urn:rutent:provider-role:advertisement"),
];

/// The members of an `answered-operation` bundle: an enveloped operation, the enveloped result that answers it,
/// and the terms of the tuple it runs through, for the rules that relate their amounts (`check_amounts`).
const ANSWERED_OPERATION_MEMBERS: [(&str, &str); 3] = [
    ("operation", "urn:rutent:provider-role:operation"),
    ("result", "urn:rutent:provider-role:result"),
    (
        "terms",
        "urn:rutent:provider-role:advertisement#/$defs/terms",
    ),
];

/// The members of an `arrival-notices` bundle: two of a reserve's enveloped arrival notices, for the rule that
/// relates them (`check_one_credit`).
const ARRIVAL_NOTICES_MEMBERS: [(&str, &str); 2] = [
    ("earlier", "urn:rutent:provider-role:arrival-notice"),
    ("later", "urn:rutent:provider-role:arrival-notice"),
];

/// An `arrival-notices` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArrivalNotices {
    earlier: Statement<ArrivalNotice>,
    later: Statement<ArrivalNotice>,
}

/// The members of an `answered-arrival-question` bundle: the operator's enveloped question of what arrived and the
/// reserve's enveloped answer to it, for the rules that relate them (`check_answer`).
const ANSWERED_ARRIVAL_QUESTION_MEMBERS: [(&str, &str); 2] = [
    ("question", "urn:rutent:provider-role:arrival-question"),
    ("answer", "urn:rutent:provider-role:arrival-answer"),
];

/// The members of a `published-inner-segments` bundle: the advertisement of a record's maker and the enveloped
/// record, for the rules that relate them (`check_inner_segments`).
const PUBLISHED_INNER_SEGMENTS_MEMBERS: [(&str, &str); 2] = [
    ("advertisement", "urn:rutent:provider-role:advertisement"),
    ("record", "urn:rutent:provider-role:inner-segments"),
];

/// A `published-inner-segments` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishedInnerSegments {
    advertisement: Statement<Advertisement>,
    record: Statement<InnerSegments>,
}

/// An `answered-arrival-question` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredArrivalQuestion {
    question: Statement<ArrivalQuestion>,
    answer: Statement<ArrivalAnswer>,
}

/// A `successive-advertisements` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SuccessiveAdvertisements {
    previous: Statement<Advertisement>,
    next: Statement<Advertisement>,
}

/// An `answered-operation` fixture.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnsweredOperation {
    operation: Statement<Operation>,
    result: Statement<ResultBody>,
    terms: Terms,
}

impl AnsweredOperation {
    fn check(&self) -> Result<Option<Remainder>, Vec<AmountMismatch>> {
        provider_role::check_amounts(
            &self.operation.statement,
            &self.result.statement,
            &self.terms,
        )
    }
}

/// Invalid fixtures the schemas must reject, each with the exact (instance location, keyword) errors of the one
/// rule it breaks.
fn schema_rule_fixtures() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        // 7.0.0: pay-ins, pauses, observations and information requests.
        (
            "operation-withdrawal-live-under-protocol-7-naming-no-funding",
            vec![("/statement", "required")],
        ),
        (
            "operation-withdrawal-naming-two-fundings",
            vec![("/statement/funding", "oneOf")],
        ),
        (
            "result-pay-in-confirmation-rejected-as-paid-after-it-expired-without-its-amount",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-pay-in-confirmation-rejected-as-another-amount-without-its-amount",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-pay-in-confirmation-rejected-as-expired-naming-an-amount",
            vec![("/statement/outcome", "not")],
        ),
        (
            "result-pay-in-confirmation-not-confirmed-carrying-an-amount",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "pay-in-instructions-without-its-expiry",
            vec![("/statement", "required")],
        ),
        (
            "pay-in-instructions-naming-the-payers-own-account",
            vec![("/statement/method", "additionalProperties")],
        ),
        (
            "pay-in-confirmation-without-evidence",
            vec![("/statement/evidence", "minItems")],
        ),
        (
            "result-pay-in-confirmation-rejected-with-a-bank-detail",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "pause-without-its-reason-class",
            vec![("/statement", "required")],
        ),
        (
            "pause-naming-an-amount-to-move",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "pause-cancelling-an-operation",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-observation-with-a-free-form-query",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-observation-asking-an-unlisted-field",
            vec![("/statement/fields/1", "enum")],
        ),
        (
            "operation-observation-asking-a-field-twice",
            vec![("/statement/fields", "uniqueItems")],
        ),
        (
            // Meant: a fourth field from a closed list of three must repeat one, so it breaks uniqueItems as well.
            "operation-observation-asking-every-field-and-more",
            vec![
                ("/statement/fields", "maxItems"),
                ("/statement/fields", "uniqueItems"),
            ],
        ),
        (
            "operation-observation-asking-a-references-status-naming-none",
            vec![("/statement", "required")],
        ),
        (
            "operation-observation-asking-about-several-references",
            vec![("/statement/reference", "type")],
        ),
        (
            "result-observation-carrying-an-amount",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-observation-naming-an-address",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-observation-naming-a-credential",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "operation-information-answer-naming-no-schema-version",
            vec![("/statement/schema", "required")],
        ),
        (
            "operation-information-answer-with-a-document-that-is-no-object",
            vec![("/statement/answer", "type")],
        ),
        (
            "answered-information-request-with-a-schema-referring-to-a-remote-document",
            vec![("/schema/schema", "additionalProperties")],
        ),
        (
            "advertisement-information-schema-with-a-remote-ref",
            vec![(
                "/statement/declarations/information_schemas/0/schema",
                "additionalProperties",
            )],
        ),
        (
            "advertisement-information-schema-referring-to-itself",
            vec![(
                "/statement/declarations/information_schemas/0/schema/properties/next",
                "oneOf",
            )],
        ),
        (
            "advertisement-information-schema-carrying-definitions",
            vec![(
                "/statement/declarations/information_schemas/0/schema",
                "additionalProperties",
            )],
        ),
        (
            "advertisement-information-schema-four-objects-deep",
            vec![(
                "/statement/declarations/information_schemas/0/schema/properties/document",
                "oneOf",
            )],
        ),
        (
            "advertisement-information-schema-with-a-pattern-over-128-characters",
            vec![(
                "/statement/declarations/information_schemas/0/schema/properties/reference",
                "oneOf",
            )],
        ),
        (
            "advertisement-information-schema-with-an-unbounded-string",
            vec![(
                "/statement/declarations/information_schemas/0/schema/properties/phone",
                "oneOf",
            )],
        ),
        (
            "advertisement-information-schema-open-at-its-root",
            vec![(
                "/statement/declarations/information_schemas/0/schema/additionalProperties",
                "const",
            )],
        ),
        (
            "advertisement-declaring-nine-information-schemas",
            vec![("/statement/declarations/information_schemas", "maxItems")],
        ),
        (
            "result-withdrawal-payer-instruction-of-an-unknown-kind",
            vec![("/statement/payer_instruction/kind", "enum")],
        ),
        (
            "result-withdrawal-payer-instruction-with-an-empty-value",
            vec![("/statement/payer_instruction/value", "minLength")],
        ),
        (
            "result-withdrawal-payer-instruction-with-a-value-over-1024-characters",
            vec![("/statement/payer_instruction/value", "maxLength")],
        ),
        (
            "result-withdrawal-payer-instruction-valid-until-a-time-outside-utc",
            vec![("/statement/payer_instruction/valid_until", "pattern")],
        ),
        (
            "result-withdrawal-payer-instruction-naming-the-payees-account",
            vec![("/statement/payer_instruction", "additionalProperties")],
        ),
        (
            "result-withdrawal-payer-instruction-without-its-validity",
            vec![("/statement/payer_instruction", "required")],
        ),
        (
            "result-withdrawal-payer-instruction-written-as-null",
            vec![("/statement/payer_instruction", "type")],
        ),
        (
            "result-withdrawal-refused-carrying-a-payer-instruction",
            vec![("/statement", "not")],
        ),
        (
            "result-withdrawal-dry-run-carrying-its-payer-instruction-beside-its-answer",
            vec![("/statement", "not")],
        ),
        (
            "result-deposit-carrying-a-payer-instruction",
            vec![("/statement", "not")],
        ),
        (
            "result-deposit-dry-run-carrying-a-payer-instruction",
            vec![("/statement/outcome", "not")],
        ),
        (
            "result-transfer-carrying-a-payer-instruction",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "arrival-notice-naming-a-destination-without-who-set-it",
            vec![("/statement/destination", "required")],
        ),
        (
            "operation-status-query-without-the-transaction-asked-about",
            vec![("/statement", "required")],
        ),
        (
            "operation-hold-without-its-validity",
            vec![("/statement", "required")],
        ),
        (
            "operation-inner-segments-query-without-the-node-asked-about",
            vec![("/statement", "required")],
        ),
        (
            "result-inner-segments-query-without-the-node-asked-about",
            vec![("/statement", "required")],
        ),
        (
            "operation-inner-segments-query-without-the-transactions-asked-about",
            vec![("/statement", "required")],
        ),
        (
            "result-status-query-without-the-transaction-asked-about",
            vec![("/statement", "required")],
        ),
        (
            "result-hold-held-without-its-hold",
            vec![("/statement/outcome", "required")],
        ),
        (
            "arrival-notice-without-its-transaction",
            vec![("/statement", "required")],
        ),
        (
            "arrival-notice-without-its-outer-node",
            vec![("/statement", "required")],
        ),
        (
            "arrival-notice-without-its-asset",
            vec![("/statement", "required")],
        ),
        (
            "arrival-notice-without-its-amount",
            vec![("/statement", "required")],
        ),
        (
            "arrival-notice-without-its-account",
            vec![("/statement", "required")],
        ),
        (
            "arrival-notice-without-its-holder",
            vec![("/statement", "required")],
        ),
        (
            "arrival-notice-at-an-inner-node",
            vec![("/statement/node", "type")],
        ),
        (
            "arrival-notice-of-a-zero-amount",
            vec![("/statement/amount", "pattern")],
        ),
        (
            "arrival-notice-asset-without-its-unit",
            vec![("/statement/asset", "required")],
        ),
        (
            "arrival-notice-under-another-shape",
            vec![("/shape", "const")],
        ),
        (
            "arrival-question-without-its-transaction",
            vec![("/statement", "required")],
        ),
        (
            "arrival-question-without-a-session",
            vec![("/statement", "required")],
        ),
        (
            "arrival-question-under-another-shape",
            vec![("/shape", "const")],
        ),
        (
            "arrival-question-at-an-inner-node",
            vec![("/statement/node", "type")],
        ),
        (
            "arrival-answer-without-its-transaction",
            vec![("/statement", "required")],
        ),
        (
            "arrival-answer-arrived-with-no-notices",
            vec![("/statement/outcome/notices", "minItems")],
        ),
        (
            "arrival-answer-that-nothing-arrived-carrying-a-notice",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "arrival-answer-refusal-saying-when-it-lifts",
            vec![("/statement/outcome/refusal/class", "enum")],
        ),
        (
            "arrival-answer-carrying-another-shape-as-its-notice",
            vec![("/statement/outcome/notices/0/shape", "const")],
        ),
        (
            "arrival-answer-under-another-shape",
            vec![("/shape", "const")],
        ),
        (
            "inner-segments-segment-without-its-amount-in",
            vec![("/statement/segments/0", "required")],
        ),
        (
            "inner-segments-segment-without-its-amount-out",
            vec![("/statement/segments/0", "required")],
        ),
        (
            "inner-segments-segment-without-its-fee",
            vec![("/statement/segments/0", "required")],
        ),
        (
            "inner-segments-segment-without-its-asset-in",
            vec![("/statement/segments/0", "required")],
        ),
        (
            "inner-segments-segment-without-its-transaction",
            vec![("/statement/segments/0", "required")],
        ),
        (
            "inner-segments-fee-with-a-fraction",
            vec![("/statement/segments/0/fee", "pattern")],
        ),
        (
            "inner-segments-without-segments",
            vec![("/statement/segments", "minItems")],
        ),
        (
            "inner-segments-without-its-label",
            vec![("/statement", "required")],
        ),
        (
            "inner-segments-labelled-as-proof",
            vec![("/statement/standing", "const")],
        ),
        (
            "inner-segments-without-its-publisher",
            vec![("/statement", "required")],
        ),
        (
            "inner-segments-under-another-shape",
            vec![("/shape", "const")],
        ),
        (
            "terms-with-a-zero-denominator",
            vec![("/statement/fee/proportional/denominator", "pattern")],
        ),
        ("terms-under-another-shape", vec![("/shape", "const")]),
        (
            "hold-for-no-order-or-session",
            vec![("/statement/for", "oneOf")],
        ),
        (
            "hold-without-its-transaction",
            vec![("/statement", "required")],
        ),
        (
            "hold-of-a-record-without-its-digest",
            vec![("/statement/record", "required")],
        ),
        (
            "result-withdrawal-billing-its-fee-separately-as-text",
            vec![("/statement/outcome/fee/billed_separately", "type")],
        ),
        (
            "result-transfer-failed-showing-the-providers-own-fault",
            vec![("/statement/outcome/fault", "enum")],
        ),
        (
            "result-deposit-naming-its-public-transaction-without-its-hash",
            vec![("/statement/outcome/public_transaction", "required")],
        ),
        (
            "result-deposit-naming-its-public-transaction-in-upper-case",
            vec![("/statement/outcome/public_transaction/hash", "pattern")],
        ),
        (
            "result-deposit-naming-a-negative-log-position",
            vec![(
                "/statement/outcome/public_transaction/log_position",
                "minimum",
            )],
        ),
        (
            "advertisement-key-without-a-purpose",
            vec![("/statement/keys/0", "required")],
        ),
        (
            "advertisement-key-of-an-unknown-purpose",
            vec![("/statement/keys/0/purpose", "enum")],
        ),
        (
            "advertisement-deposit-tuple-declaring-payouts-of-no-kind",
            vec![("/statement/offers/reserve/tuples/1/payouts", "enum")],
        ),
        (
            "operation-signed-with-a-non-canonical-alias-of-the-operator-key",
            vec![("/signature/key", "pattern")],
        ),
        (
            "advertisement-without-offers",
            vec![("/statement/offers", "minProperties")],
        ),
        (
            "advertisement-band-amount-with-a-fraction",
            vec![(
                "/statement/offers/ramp/tuples/0/terms/bands/0/min",
                "pattern",
            )],
        ),
        (
            "advertisement-evidence-availability-beyond-two-to-the-fifty-three",
            vec![("/statement/declarations/evidence/availability", "oneOf")],
        ),
        (
            "advertisement-evidence-grade-out-of-range",
            vec![("/statement/declarations/evidence/grade", "maximum")],
        ),
        (
            "advertisement-evidence-without-availability",
            vec![("/statement/declarations/evidence", "required")],
        ),
        (
            "advertisement-exchange-asset-without-units",
            vec![("/statement/offers/exchange/tuples/0/to", "required")],
        ),
        (
            "advertisement-exchange-outside-an-inner-node",
            vec![("/statement/offers/exchange/tuples/0/node", "type")],
        ),
        (
            // Meant: one defect, two nodes in place of one, so the schema finds both the extra fields and the missing `node`.
            "advertisement-exchange-spanning-two-nodes",
            vec![
                (
                    "/statement/offers/exchange/tuples/0",
                    "additionalProperties",
                ),
                ("/statement/offers/exchange/tuples/0", "required"),
            ],
        ),
        (
            "advertisement-offer-under-an-unknown-category",
            vec![("/statement/offers", "additionalProperties")],
        ),
        (
            "advertisement-offer-without-tuples",
            vec![("/statement/offers/ramp/tuples", "minItems")],
        ),
        (
            "advertisement-outer-node-naming-its-reserve",
            vec![("/statement/offers/reserve/tuples/0", "oneOf")],
        ),
        (
            "advertisement-private-node-declared-twice",
            vec![("/statement/private_nodes", "uniqueItems")],
        ),
        (
            "advertisement-provider-without-identifier-or-status-query",
            vec![("/statement/declarations/tracking", "minItems")],
        ),
        (
            "advertisement-provider-without-publisher",
            vec![("/statement", "required")],
        ),
        (
            "advertisement-provider-without-safe-retry-declaration",
            vec![("/statement/declarations", "required")],
        ),
        (
            // Meant: one defect, two assets in place of one, so the schema finds both the extra fields and the missing ones.
            "advertisement-ramp-changing-its-asset",
            vec![
                ("/statement/offers/ramp/tuples/0", "additionalProperties"),
                ("/statement/offers/ramp/tuples/0", "required"),
                ("/statement/offers/ramp/tuples/0", "required"),
            ],
        ),
        (
            "advertisement-ramp-to-an-outer-node",
            vec![("/statement/offers/ramp/tuples/0/destination", "type")],
        ),
        (
            "advertisement-reserve-between-two-inner-nodes",
            vec![("/statement/offers/reserve/tuples/0", "oneOf")],
        ),
        (
            "advertisement-reserve-between-two-outer-nodes",
            vec![("/statement/offers/reserve/tuples/0", "oneOf")],
        ),
        (
            "advertisement-reserve-declaration-without-automatic-deposit-answer",
            vec![("/statement/offers/reserve/declaration", "required")],
        ),
        (
            "advertisement-reserve-declaration-without-maker",
            vec![("/statement/offers/reserve/declaration", "required")],
        ),
        (
            "advertisement-reserve-without-declaration",
            vec![("/statement/offers/reserve", "required")],
        ),
        (
            "advertisement-tuple-without-amount-bands",
            vec![("/statement/offers/ramp/tuples/0/terms/bands", "minItems")],
        ),
        (
            "advertisement-tuple-without-gross-or-net",
            vec![("/statement/offers/ramp/tuples/0/terms", "required")],
        ),
        (
            "advertisement-tuple-without-required-inputs-declared",
            vec![("/statement/offers/ramp/tuples/0/terms", "required")],
        ),
        (
            "advertisement-tuple-without-units-at-its-destination",
            vec![("/statement/offers/ramp/tuples/0/decimals", "required")],
        ),
        (
            "advertisement-under-another-shape",
            vec![("/shape", "const")],
        ),
        (
            "advertisement-value-moving-provider-without-evidence-declaration",
            vec![("/statement/declarations", "required")],
        ),
        (
            "advertisement-verifier-advertising-a-tuple",
            vec![("/statement/offers/verifier", "additionalProperties")],
        ),
        (
            "advertisement-verifier-without-classes",
            vec![("/statement/offers/verifier/classes", "minItems")],
        ),
        (
            "advertisement-verifier-without-identifier-or-status-query",
            vec![("/statement/declarations/tracking", "minItems")],
        ),
        (
            // Meant: with no key at all, its signing key is unpublished too, which the Rust rules refuse as well
            // (`SignedWithUnpublishedKey`).
            "advertisement-without-signing-keys",
            vec![("/statement/keys", "minItems")],
        ),
        (
            "advertisement-zero-fill-increment",
            vec![(
                "/statement/offers/exchange/tuples/0/terms/increment",
                "pattern",
            )],
        ),
        (
            "statement-envelope-without-deployment",
            vec![("", "required")],
        ),
        (
            "statement-envelope-without-protocol-version",
            vec![("", "required")],
        ),
        (
            "statement-envelope-without-signature",
            vec![("", "required")],
        ),
        (
            "statement-envelope-made-at-not-a-utc-time",
            vec![("/made_at", "pattern")],
        ),
        (
            "statement-envelope-naming-no-shape",
            vec![("/shape", "pattern")],
        ),
        (
            "statement-envelope-deployment-without-operator-key",
            vec![("/deployment", "required")],
        ),
        (
            "statement-envelope-protocol-version-not-major-minor-patch",
            vec![("/protocol_version", "pattern")],
        ),
        (
            "statement-envelope-signed-with-another-scheme",
            vec![("/signature/scheme", "enum")],
        ),
        (
            "statement-envelope-signature-with-padding",
            vec![("/signature/value", "pattern")],
        ),
        (
            "operation-of-an-unknown-kind",
            vec![("/statement/kind", "enum")],
        ),
        (
            "operation-withdrawal-into-an-outer-node",
            vec![("/statement/destination", "type")],
        ),
        (
            "operation-withdrawal-dry-run-without-a-session",
            vec![("/statement", "required")],
        ),
        (
            "operation-without-a-transaction",
            vec![("/statement", "required")],
        ),
        (
            "operation-conversion-without-a-direction",
            vec![("/statement", "required")],
        ),
        (
            "operation-balance-verification-as-a-dry-run",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-balance-verification-without-an-amount",
            vec![("/statement", "required")],
        ),
        (
            "operation-holding-balance-naming-a-session",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-holding-balance-without-a-node",
            vec![("/statement", "required")],
        ),
        (
            "result-holding-balance-with-a-negative-balance",
            vec![("/statement/outcome/balance", "pattern")],
        ),
        (
            "result-holding-balance-with-a-leading-zero",
            vec![("/statement/outcome/balance", "pattern")],
        ),
        (
            "result-holding-balance-without-a-balance",
            vec![("/statement/outcome", "required")],
        ),
        (
            "operation-with-a-fractional-amount",
            vec![("/statement/amount", "pattern")],
        ),
        (
            "operation-with-an-input-of-a-bad-name",
            vec![("/statement/inputs", "propertyNames")],
        ),
        (
            "operation-judgement-question-carrying-personal-data",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-judgement-question-carrying-a-transaction",
            vec![("/statement", "additionalProperties")],
        ),
        ("operation-under-another-shape", vec![("/shape", "const")]),
        (
            "result-balance-answer-carrying-an-amount",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-balance-answer-neither-yes-nor-no",
            vec![("/statement/outcome/sufficient", "type")],
        ),
        (
            "result-balance-refusal-saying-when-it-lifts",
            vec![("/statement/outcome/refusal/class", "enum")],
        ),
        (
            "result-refusal-without-its-class",
            vec![("/statement/outcome/refusal", "required")],
        ),
        (
            "result-refusal-of-an-unknown-class",
            vec![("/statement/outcome/refusal/class", "enum")],
        ),
        (
            "result-refusal-lifting-at-no-stated-time",
            vec![("/statement/outcome/refusal", "required")],
        ),
        (
            "result-final-refusal-carrying-a-time",
            vec![("/statement/outcome/refusal", "additionalProperties")],
        ),
        (
            "result-outcome-unknown-carrying-amounts",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-success-without-evidence",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-success-with-no-evidence-listed",
            vec![("/statement/outcome/evidence", "minItems")],
        ),
        (
            "result-failure-without-evidence",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-evidence-not-saying-whose-it-is",
            vec![("/statement/outcome/evidence/0", "required")],
        ),
        (
            "result-deposit-closing-on-seventeen-pieces-of-evidence",
            vec![("/statement/outcome/evidence", "maxItems")],
        ),
        (
            "pay-in-confirmation-on-seventeen-pieces-of-evidence",
            vec![("/statement/evidence", "maxItems")],
        ),
        (
            "result-evidence-graded-five",
            vec![("/statement/outcome/evidence/0/grade", "maximum")],
        ),
        (
            "result-conversion-success-without-a-rate",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-transfer-success-carrying-a-rate",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-dry-run-quote-without-validity",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-quote-without-what-voids-it",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-quote-without-a-direction",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-conversion-quote-without-a-slippage-regime",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-transfer-quote-with-a-slippage-regime",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-transfer-quote-without-a-settlement-time",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-settlement-time-beyond-two-to-the-fifty-three",
            vec![("/statement/outcome/settlement_seconds", "maximum")],
        ),
        (
            "result-of-an-unknown-status",
            vec![("/statement/outcome/status", "enum")],
        ),
        (
            "result-judgement-answering-not-known",
            vec![("/statement/outcome/judgement/statement/answer", "enum")],
        ),
        (
            "result-judgement-without-validity",
            vec![("/statement/outcome/judgement/statement", "required")],
        ),
        (
            "result-judgement-under-another-shape",
            vec![("/statement/outcome/judgement/shape", "const")],
        ),
        (
            "result-judgement-carrying-a-transaction",
            vec![("/statement", "additionalProperties")],
        ),
        ("result-under-another-shape", vec![("/shape", "const")]),
        (
            "result-reserve-dry-run-answer-without-what-voids-it",
            vec![("/statement/outcome", "required")],
        ),
        (
            "operation-reversal-as-a-dry-run",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-reversal-without-the-segment-it-reverses",
            vec![("/statement", "required")],
        ),
        (
            "operation-reversal-of-a-zero-amount",
            vec![("/statement/amount", "pattern")],
        ),
        (
            "operation-reversal-confirmation-asking-about-an-account",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-withdrawal-with-a-null-session",
            vec![("/statement/session", "type")],
        ),
        (
            "result-reversal-succeeded-without-evidence",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-reversal-succeeded-with-nothing-back",
            vec![("/statement/outcome/amount", "pattern")],
        ),
        (
            "result-reversal-failed",
            vec![("/statement/outcome/status", "enum")],
        ),
        (
            "result-reversal-confirmation-saying-whether-funds-suffice",
            vec![("/statement/outcome", "additionalProperties")],
        ),
        (
            "result-reversal-confirmation-naming-a-balance",
            vec![(
                "/statement/outcome/confirmation/statement",
                "additionalProperties",
            )],
        ),
        (
            "result-reversal-confirmation-under-another-shape",
            vec![("/statement/outcome/confirmation/shape", "const")],
        ),
        (
            "advertisement-tuple-with-a-null-increment",
            vec![("/statement/offers/ramp/tuples/0/terms/increment", "type")],
        ),
        (
            "advertisement-with-a-null-evidence-declaration",
            vec![("/statement/declarations/evidence", "type")],
        ),
        (
            "advertisement-with-a-null-safe-retry-declaration",
            vec![("/statement/declarations/safe_retry", "type")],
        ),
        (
            "advertisement-reserve-declaring-hold-requests-as-null",
            vec![(
                "/statement/offers/reserve/declaration/answers_hold_requests",
                "type",
            )],
        ),
        (
            "advertisement-reserve-declaring-holding-accounts-as-null",
            vec![(
                "/statement/offers/reserve/declaration/holding_accounts",
                "type",
            )],
        ),
        (
            "advertisement-reserve-declaring-a-holding-account-without-its-address",
            vec![(
                "/statement/offers/reserve/declaration/holding_accounts/0",
                "required",
            )],
        ),
        (
            "advertisement-reserve-declaring-a-holding-account-with-an-extra-field",
            vec![(
                "/statement/offers/reserve/declaration/holding_accounts/0",
                "additionalProperties",
            )],
        ),
        (
            "operation-hand-on-start-without-its-first-segment",
            vec![("/statement", "required")],
        ),
        (
            "operation-hand-on-start-of-a-zero-amount",
            vec![("/statement/amount", "pattern")],
        ),
        (
            "operation-hand-on-start-as-a-dry-run",
            vec![("/statement", "additionalProperties")],
        ),
        (
            "operation-hand-on-start-with-a-null-account",
            vec![("/statement/account", "type")],
        ),
        (
            "result-hand-on-start-started-without-its-record",
            vec![("/statement/outcome", "required")],
        ),
        (
            "result-hand-on-start-refused-in-an-unknown-class",
            vec![("/statement/outcome/refusal/class", "enum")],
        ),
        (
            "reserve-record-without-its-reference",
            vec![("/statement", "required")],
        ),
        (
            "reserve-record-with-a-null-account",
            vec![("/statement/account", "type")],
        ),
        (
            "reserve-record-without-the-order-it-is-for",
            vec![("/statement", "required")],
        ),
        (
            "advertisement-with-a-null-offer",
            vec![("/statement/offers/exchange", "type")],
        ),
        (
            "result-judgement-with-a-null-holder-key",
            vec![("/statement/outcome/judgement/statement/holder_key", "type")],
        ),
        (
            "statement-envelope-key-in-a-non-canonical-encoding",
            vec![("/signature/key", "pattern")],
        ),
        (
            "statement-envelope-signature-in-a-non-canonical-encoding",
            vec![("/signature/value", "pattern")],
        ),
    ]
}

/// Invalid fixtures that pass the schemas and must be rejected by a Rust rule, with the rule each breaks, as
/// `rust_rules` names it.
fn rust_rule_fixtures() -> Vec<(&'static str, String)> {
    let advertisement = |v: RuleViolation| format!("{:?}", vec![v]);
    let amounts = |v: AmountMismatch| format!("{:?}", vec![v]);
    let terms = |v: TermsViolation| format!("{:?}", vec![v]);
    let answer = |v: AnswerMismatch| format!("{:?}", vec![v]);
    let inner = |v: InnerSegmentsViolation| format!("{:?}", vec![v]);
    let status = |v: StatusMismatch| format!("{:?}", vec![v]);
    let hold = |v: HoldMismatch| format!("{:?}", vec![v]);
    let record = |v: InnerSegmentsMismatch| format!("{:?}", vec![v]);
    let started = |v: HandOnStartMismatch| format!("{:?}", vec![v]);
    let payer = |v: PayerInstructionMismatch| format!("{:?}", vec![v]);
    let pay_in = |v: PayInViolation| format!("{:?}", vec![v]);
    let funding = |v: FundingMismatch| format!("{:?}", vec![v]);
    let spend = |v: SpendMismatch| format!("{:?}", vec![v]);
    let restated = |v: InstructionsRestated| format!("{:?}", vec![v]);
    let paused = |v: PauseViolation| format!("{:?}", vec![v]);
    let asked = |v: InformationMismatch| format!("{:?}", vec![v]);
    let seen = |v: ObservationMismatch| format!("{:?}", vec![v]);
    let answered = |v: PayInAnswerMismatch| format!("{:?}", vec![v]);
    let one_pay_in = |v: PayInRestated| format!("{:?}", vec![v]);
    let subset = |v: InformationSchemaViolation| {
        format!(
            "{:?}",
            vec![RuleViolation::InformationSchemaOutsideTheSubset {
                schema: 0,
                violation: v,
            }]
        )
    };
    let at = |at: &str| at.to_owned();
    vec![
        (
            "pay-in-instructions-holding-under-10-minutes",
            pay_in(PayInViolation::HoldsTooShortToPay),
        ),
        (
            "pay-in-confirmation-on-a-chain-without-its-position",
            pay_in(PayInViolation::ChainPayInWithoutItsTransaction),
        ),
        (
            "funded-withdrawal-for-another-order-than-its-instructions",
            funding(FundingMismatch::AnotherOrder),
        ),
        (
            "funded-withdrawal-against-a-pay-in-paid-after-it-expired",
            funding(FundingMismatch::PayInNotConfirmed),
        ),
        (
            "funded-withdrawal-against-a-chain-pay-in-confirmed-as-an-account-transfer",
            funding(FundingMismatch::AnotherMethod),
        ),
        (
            "funded-withdrawal-on-a-public-node-confirmed-without-its-transaction",
            funding(FundingMismatch::PublicPayInWithoutItsTransaction),
        ),
        (
            "funded-withdrawal-against-a-hand-checked-pay-in-confirmed-as-automatic",
            funding(FundingMismatch::AnotherCheck),
        ),
        (
            "funded-withdrawal-against-a-hand-checked-pay-in-below-the-floor",
            funding(FundingMismatch::BelowTheFloor),
        ),
        (
            "funded-withdrawal-against-a-hand-checked-pay-in-on-a-public-node",
            funding(FundingMismatch::ByHandOnAPublicNode),
        ),
        (
            "withdrawals-against-one-funding-spending-an-arrival-under-two-transactions",
            spend(SpendMismatch::FundingSpentTwice),
        ),
        (
            "withdrawals-against-one-funding-spending-an-account-authorisation-under-two-transactions",
            spend(SpendMismatch::FundingSpentTwice),
        ),
        (
            "withdrawals-against-one-funding-spending-one-credit-as-a-pay-in-and-as-an-arrival",
            spend(SpendMismatch::FundingSpentTwice),
        ),
        (
            "pay-in-confirmations-pair-restated-with-another-amount-under-one-id",
            one_pay_in(PayInRestated::RestatedUnderOneId),
        ),
        (
            "pay-in-confirmations-pair-of-two-pay-ins-under-one-instructions",
            one_pay_in(PayInRestated::TwoPayInsUnderOneInstructions),
        ),
        (
            "pay-in-confirmations-pair-of-one-public-movement-backing-two-pay-ins",
            one_pay_in(PayInRestated::OneMovementBacksTwoPayIns),
        ),
        (
            "pauses-in-arrival-order-a-lifted-pause-arriving-again",
            paused(PauseViolation::PausedAgainAfterItsLift),
        ),
        (
            "pauses-in-arrival-order-one-pause-id-restated-with-another-reason",
            paused(PauseViolation::RestatedUnderOneId),
        ),
        (
            "answered-information-request-naming-a-schema-the-operator-has-not-accepted",
            asked(InformationMismatch::SchemaNotAccepted),
        ),
        (
            "answered-information-request-under-a-schema-dropped-and-redeclared-with-other-fields",
            asked(InformationMismatch::AcceptedUnderOtherContent),
        ),
        (
            "funded-withdrawal-against-a-hand-checked-pay-in-claiming-grade-1-against-a-floor-of-1",
            funding(FundingMismatch::BelowTheFloor),
        ),
        (
            "funded-withdrawal-for-an-order-an-arrival-opened",
            funding(FundingMismatch::AnotherKindThanItsOrder),
        ),
        (
            "advertisement-information-schema-with-a-link-in-a-description",
            subset(InformationSchemaViolation::TextNotPlain {
                at: at("/properties/reference/description"),
            }),
        ),
        (
            "advertisement-information-schema-with-markup-in-its-title",
            subset(InformationSchemaViolation::TextNotPlain { at: at("/title") }),
        ),
        (
            "advertisement-information-schema-with-a-link-in-an-option",
            subset(InformationSchemaViolation::TextNotPlain {
                at: at("/properties/bank/enum/1"),
            }),
        ),
        (
            "advertisement-information-schema-asking-for-a-card-number",
            subset(InformationSchemaViolation::SensitiveField {
                at: at("/properties/card_number"),
            }),
        ),
        (
            "advertisement-information-schema-asking-for-a-one-time-code",
            subset(InformationSchemaViolation::SensitiveField {
                at: at("/properties/otp_code"),
            }),
        ),
        (
            "advertisement-information-schema-asking-for-a-password",
            subset(InformationSchemaViolation::SensitiveField {
                at: at("/properties/clave"),
            }),
        ),
        (
            "advertisement-information-schema-asking-for-a-private-key",
            subset(InformationSchemaViolation::SensitiveField {
                at: at("/properties/wallet_private_key"),
            }),
        ),
        (
            "advertisement-information-schema-with-a-pattern-using-a-lookahead",
            subset(InformationSchemaViolation::PatternNotLinearTime {
                at: at("/properties/reference"),
            }),
        ),
        (
            "advertisement-information-schema-with-a-pattern-using-a-backreference",
            subset(InformationSchemaViolation::PatternNotLinearTime {
                at: at("/properties/reference"),
            }),
        ),
        (
            "advertisement-information-schema-requiring-a-field-it-does-not-have",
            subset(InformationSchemaViolation::RequiredNotAProperty {
                at: at("/required/4"),
            }),
        ),
        (
            "pay-in-instructions-expiring-beyond-24-hours",
            pay_in(PayInViolation::ExpiresBeyondItsBound),
        ),
        (
            "pay-in-instructions-made-by-another-provider",
            pay_in(PayInViolation::OfAnotherProvider),
        ),
        (
            "pay-in-confirmation-checked-by-hand-graded-above-the-reserves-word",
            pay_in(PayInViolation::ByHandGradedAboveTheReservesWord),
        ),
        (
            "pay-in-confirmation-on-a-chain-without-its-transaction",
            pay_in(PayInViolation::ChainPayInWithoutItsTransaction),
        ),
        (
            "pay-in-confirmation-arrived-after-it-was-stated",
            pay_in(PayInViolation::ArrivedAfterItWasStated),
        ),
        (
            "result-pay-in-confirmation-confirmed-by-another-reserve",
            "NestedMaker".to_owned(),
        ),
        (
            "answered-pay-in-by-instructions-for-another-amount",
            answered(PayInAnswerMismatch::InstructionsOfAnotherOrder),
        ),
        (
            "answered-pay-in-confirming-other-instructions",
            answered(PayInAnswerMismatch::ConfirmsOtherInstructions),
        ),
        (
            "funded-withdrawal-against-an-unconfirmed-pay-in",
            funding(FundingMismatch::PayInNotConfirmed),
        ),
        (
            "funded-withdrawal-against-a-pay-in-of-another-amount",
            funding(FundingMismatch::AnotherAmount),
        ),
        (
            "funded-withdrawal-against-a-pay-in-of-another-asset",
            funding(FundingMismatch::AnotherAsset),
        ),
        (
            "funded-withdrawal-naming-another-pay-in",
            funding(FundingMismatch::AnotherPayIn),
        ),
        (
            "funded-withdrawal-against-a-pay-in-that-arrived-after-its-instructions-expired",
            funding(FundingMismatch::ArrivedAfterExpiry),
        ),
        (
            "funded-withdrawal-at-another-reserve-than-its-pay-in",
            funding(FundingMismatch::OfAnotherReserve),
        ),
        (
            "withdrawals-against-one-funding-spending-a-pay-in-under-two-transactions",
            spend(SpendMismatch::FundingSpentTwice),
        ),
        (
            "withdrawals-against-one-funding-reusing-a-transaction",
            spend(SpendMismatch::TransactionReused),
        ),
        (
            "pay-in-instructions-pair-restated-with-another-amount-under-one-id",
            restated(InstructionsRestated::RestatedUnderOneId),
        ),
        (
            "pay-in-instructions-pair-signed-with-another-key-under-one-id",
            restated(InstructionsRestated::RestatedUnderOneId),
        ),
        (
            "pay-in-instructions-pair-moving-its-expiry-under-one-id",
            restated(InstructionsRestated::RestatedUnderOneId),
        ),
        (
            "pause-made-by-another-provider",
            paused(PauseViolation::OfAnotherProvider),
        ),
        (
            "pause-expected-end-beyond-30-days",
            paused(PauseViolation::ExpectedEndBeyondItsBound),
        ),
        (
            "paused-and-lifted-by-another-provider",
            paused(PauseViolation::LiftedByAnother),
        ),
        (
            "paused-and-lifted-before-it-was-paused",
            paused(PauseViolation::LiftedBeforePaused),
        ),
        (
            "answered-observation-carrying-a-field-not-asked",
            seen(ObservationMismatch::FieldNotAsked),
        ),
        (
            "answered-observation-of-another-node",
            seen(ObservationMismatch::AnotherNode),
        ),
        (
            "answered-information-request-failing-its-schema",
            "AnswerFailsItsSchema".to_owned(),
        ),
        (
            "answered-information-request-under-another-schema-version",
            asked(InformationMismatch::AnotherSchemaVersion),
        ),
        (
            "answered-information-request-after-it-expired",
            asked(InformationMismatch::AnsweredAfterExpiry),
        ),
        (
            "answered-information-request-expiring-beyond-72-hours",
            asked(InformationMismatch::ExpiresBeyondItsBound),
        ),
        (
            "answered-information-request-naming-an-undeclared-schema",
            asked(InformationMismatch::SchemaNotDeclared),
        ),
        (
            "advertisement-information-schema-over-8192-bytes",
            advertisement(RuleViolation::InformationSchemaOutsideTheSubset {
                schema: 0,
                violation: InformationSchemaViolation::TooLarge,
            }),
        ),
        (
            "advertisement-declaring-one-information-schema-version-twice",
            advertisement(RuleViolation::InformationSchemaDeclaredTwice {
                schema: 1,
                first: 0,
            }),
        ),
        (
            "successive-advertisements-changing-an-information-schema-under-its-version",
            advertisement(RuleViolation::InformationSchemaChangedUnderItsVersion { schema: 0 }),
        ),
        (
            "result-withdrawal-payer-instruction-valid-until-before-it-was-made",
            payer(PayerInstructionMismatch::ValidUntilBeforeMadeAt),
        ),
        (
            "answered-hand-on-start-under-another-transaction",
            started(HandOnStartMismatch::AnswersAnotherQuestion),
        ),
        (
            "answered-hand-on-start-carrying-another-providers-record",
            "NestedMaker".to_owned(),
        ),
        (
            "answered-hand-on-start-recording-another-amount",
            started(HandOnStartMismatch::RecordsAnotherStart),
        ),
        (
            "answered-hand-on-start-recording-another-node",
            started(HandOnStartMismatch::RecordsAnotherStart),
        ),
        (
            "answered-hand-on-start-recording-another-account",
            started(HandOnStartMismatch::RecordsAnotherStart),
        ),
        (
            "answered-hand-on-start-by-an-answer-to-another-question",
            started(HandOnStartMismatch::NotAHandOnStart),
        ),
        (
            "result-inner-segments-query-carrying-another-makers-record",
            "NestedMaker".to_owned(),
        ),
        (
            "answered-inner-segments-query-under-another-transaction",
            record(InnerSegmentsMismatch::AnswersAnotherQuestion),
        ),
        (
            "answered-inner-segments-query-about-another-node",
            record(InnerSegmentsMismatch::OfAnotherNode),
        ),
        (
            "answered-inner-segments-query-carrying-a-record-of-another-node",
            record(InnerSegmentsMismatch::OfAnotherNode),
        ),
        (
            "answered-inner-segments-query-by-another-provider",
            record(InnerSegmentsMismatch::AnsweredByAnotherProvider),
        ),
        (
            "answered-inner-segments-query-carrying-a-segment-not-asked",
            record(InnerSegmentsMismatch::SegmentNotAsked),
        ),
        (
            "answered-inner-segments-query-by-an-answer-to-another-question",
            record(InnerSegmentsMismatch::NotAnInnerSegmentsQuestion),
        ),
        (
            "result-status-query-carrying-another-makers-result",
            "NestedMaker".to_owned(),
        ),
        (
            "result-hold-carrying-another-reserves-hold",
            "NestedMaker".to_owned(),
        ),
        (
            "result-withdrawal-handing-back-another-makers-terms",
            "NestedMaker".to_owned(),
        ),
        (
            "answered-status-query-under-another-transaction",
            status(StatusMismatch::AnswersAnotherQuestion),
        ),
        (
            "answered-status-query-about-another-transaction",
            status(StatusMismatch::AboutAnotherTransaction),
        ),
        (
            "answered-status-query-carrying-another-transactions-result",
            status(StatusMismatch::CarriesAnotherTransactionsResult),
        ),
        (
            "answered-status-query-carrying-a-status-answer",
            status(StatusMismatch::CarriesNoOperationsResult),
        ),
        (
            "answered-hold-under-another-transaction",
            hold(HoldMismatch::AnswersAnotherRequest),
        ),
        (
            "answered-hold-by-another-reserve",
            hold(HoldMismatch::OfAnotherReserve),
        ),
        (
            "answered-status-query-by-another-provider",
            status(StatusMismatch::AnsweredByAnotherProvider),
        ),
        (
            "answered-hold-of-another-candidate",
            hold(HoldMismatch::HoldsAnotherQuote),
        ),
        (
            "answered-hold-past-the-validity-asked",
            hold(HoldMismatch::PastTheValidityAsked),
        ),
        (
            "arrival-notices-of-one-credit-with-another-amount",
            format!("{:?}", CreditRestated::OtherFigures),
        ),
        (
            "published-inner-segments-against-another-providers-advertisement",
            inner(InnerSegmentsViolation::NotItsMakersAdvertisement),
        ),
        (
            "published-inner-segments-for-another-publisher",
            inner(InnerSegmentsViolation::OfAnotherPublisher),
        ),
        (
            "published-inner-segments-at-a-node-its-maker-does-not-declare",
            inner(InnerSegmentsViolation::NodeNotDeclared),
        ),
        (
            "arrival-question-signed-with-another-key",
            "NotSignedByOperator".to_owned(),
        ),
        (
            "arrival-answer-carrying-another-reserves-notice",
            "NestedMaker".to_owned(),
        ),
        (
            "answered-arrival-question-under-another-transaction",
            answer(AnswerMismatch::AnswersAnotherQuestion),
        ),
        (
            "answered-arrival-question-by-another-reserve",
            answer(AnswerMismatch::OfAnotherReserve),
        ),
        (
            "answered-arrival-question-at-another-node",
            answer(AnswerMismatch::AtAnotherNode { notice: 0 }),
        ),
        (
            "answered-arrival-question-in-another-asset",
            answer(AnswerMismatch::InAnotherAsset { notice: 0 }),
        ),
        (
            "answered-arrival-question-in-another-unit",
            answer(AnswerMismatch::InAnotherAsset { notice: 0 }),
        ),
        (
            "answered-arrival-question-about-another-account",
            answer(AnswerMismatch::ToAnotherAccount { notice: 0 }),
        ),
        (
            "terms-made-by-another-party",
            terms(TermsViolation::OfAnotherMaker),
        ),
        (
            "terms-of-an-exchange-without-a-slippage-regime",
            terms(TermsViolation::NoSlippageWhereARate),
        ),
        (
            "terms-of-a-reserve-with-a-slippage-regime",
            terms(TermsViolation::SlippageWhereNoRate),
        ),
        (
            "advertisement-ramp-within-one-node",
            advertisement(RuleViolation::RampWithinOneNode { tuple: 0 }),
        ),
        (
            "advertisement-withdrawal-tuple-declaring-payouts",
            advertisement(RuleViolation::PayoutsOnAWithdrawal { tuple: 0 }),
        ),
        (
            "advertisement-band-with-min-above-max",
            advertisement(RuleViolation::BandMinAboveMax {
                category: Category::Ramp,
                tuple: 0,
                band: 0,
            }),
        ),
        (
            "advertisement-ramp-tuple-declared-twice",
            advertisement(RuleViolation::TupleDeclaredTwice {
                category: Category::Ramp,
                tuple: 1,
                first: 0,
            }),
        ),
        (
            "advertisement-reserve-tuple-declared-twice",
            advertisement(RuleViolation::TupleDeclaredTwice {
                category: Category::Reserve,
                tuple: 2,
                first: 0,
            }),
        ),
        (
            "advertisement-exchange-tuple-declared-twice",
            advertisement(RuleViolation::TupleDeclaredTwice {
                category: Category::Exchange,
                tuple: 1,
                first: 0,
            }),
        ),
        (
            "advertisement-reserve-declaration-of-another-maker",
            advertisement(RuleViolation::ReserveDeclarationOfAnotherMaker),
        ),
        (
            "advertisement-reserve-declaring-a-holding-account-twice",
            advertisement(RuleViolation::ReserveDeclaresAHoldingAccountTwice {
                account: 1,
                first: 0,
            }),
        ),
        (
            "advertisement-made-by-another-party",
            advertisement(RuleViolation::AdvertisementOfAnotherMaker),
        ),
        (
            "advertisement-signed-with-an-unpublished-key",
            advertisement(RuleViolation::SignedWithUnpublishedKey),
        ),
        (
            "advertisement-signed-with-its-own-statements-key",
            advertisement(RuleViolation::SignedWithStatementsKey),
        ),
        (
            "advertisement-listing-one-key-for-both-purposes",
            advertisement(RuleViolation::KeyListedTwice { key: 1, first: 0 }),
        ),
        (
            "successive-advertisements-signed-with-a-key-the-next-one-adds",
            advertisement(RuleViolation::SuccessorNotSignedWithPreviousAdvertisingKey),
        ),
        (
            "successive-advertisements-signed-with-the-previous-statements-key",
            // The one way through trips both rules: a statements key can sign `next` only once `next` lists it for
            // advertising, which promotes it.
            format!(
                "{:?}",
                vec![
                    RuleViolation::SuccessorNotSignedWithPreviousAdvertisingKey,
                    RuleViolation::StatementsKeyPromoted { key: 2 },
                ]
            ),
        ),
        (
            "successive-advertisements-promoting-the-previous-statements-key",
            advertisement(RuleViolation::StatementsKeyPromoted { key: 1 }),
        ),
        (
            "successive-advertisements-replaying-an-older-advertisement",
            advertisement(RuleViolation::SuccessorNotNewer),
        ),
        (
            "successive-advertisements-of-another-provider",
            advertisement(RuleViolation::SuccessorOfAnotherProvider),
        ),
        (
            "successive-advertisements-of-another-deployment",
            advertisement(RuleViolation::SuccessorOfAnotherDeployment),
        ),
        (
            "answered-operation-for-another-transaction",
            amounts(AmountMismatch::AnswersAnotherOperation),
        ),
        (
            "answered-operation-taking-its-fee-on-top-of-the-stated-amount",
            amounts(AmountMismatch::TookInMoreThanStated),
        ),
        (
            "answered-operation-charging-its-fee-in-another-asset",
            amounts(AmountMismatch::FeeInAnotherAsset),
        ),
        (
            "answered-operation-quoting-its-fee-in-another-asset",
            amounts(AmountMismatch::FeeInAnotherAsset),
        ),
        (
            "answered-operation-charging-more-than-it-took-in",
            amounts(AmountMismatch::FeeAboveAmountIn),
        ),
        (
            "answered-operation-leaving-an-undeclared-remainder",
            amounts(AmountMismatch::UndeclaredRemainder),
        ),
        (
            "answered-operation-leaving-a-whole-increment-behind",
            amounts(AmountMismatch::RemainderOfAWholeIncrement),
        ),
        (
            "operation-signed-with-another-key",
            "NotSignedByOperator".to_owned(),
        ),
        (
            "result-judgement-from-another-deployment",
            "Deployment".to_owned(),
        ),
        (
            "result-judgement-made-by-another-verifier",
            "NestedMaker".to_owned(),
        ),
        (
            "result-reversal-confirmation-from-another-deployment",
            "Deployment".to_owned(),
        ),
        (
            "result-reversal-confirmation-made-by-another-reserve",
            "NestedMaker".to_owned(),
        ),
    ]
}

/// The Rust rules of a statement's shape, run on a fixture that deserialises: an advertisement's
/// `validate_statement`, an operation's `check_signed_by_operator`, and a result's `check_context` in its own
/// deployment and protocol version, which reaches a nested judgement. The error is named as
/// `rust_rule_fixtures` names it.
fn rust_rules(shape: &str, value: &Value) -> Result<(), String> {
    match shape {
        "advertisement" => {
            let statement: Statement<Advertisement> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::validate_statement(&statement).map_err(|v| format!("{v:?}"))
        }
        "operation" => {
            let statement: Statement<Operation> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            statement
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            provider_role::check_withdrawal_names_its_funding(&statement)
                .map_err(|_| "NamesNoFunding".to_owned())
        }
        "result" => {
            let statement: Statement<ResultBody> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            let (versions, at) = own_context(&statement);
            statement
                .check_context(&statement.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            provider_role::check_payer_instruction(&statement).map_err(|v| format!("{v:?}"))
        }
        "successive-advertisements" => {
            let bundle: SuccessiveAdvertisements =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::validate_statement(&bundle.previous)
                .map_err(|v| format!("previous: {v:?}"))?;
            provider_role::validate_statement(&bundle.next).map_err(|v| format!("next: {v:?}"))?;
            provider_role::validate_successor(&bundle.previous, &bundle.next)
                .map_err(|v| format!("{v:?}"))
        }
        "answered-operation" => {
            let bundle: AnsweredOperation =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.check().map(|_| ()).map_err(|v| format!("{v:?}"))
        }
        "terms" => {
            let statement: Statement<TupleTerms> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_terms(&statement).map_err(|v| format!("{v:?}"))
        }
        "arrival-notices" => {
            let bundle: ArrivalNotices =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_one_credit(&bundle.earlier, &bundle.later)
                .map(|_| ())
                .map_err(|v| format!("{v:?}"))
        }
        "arrival-question" => {
            let statement: Statement<ArrivalQuestion> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            statement
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())
        }
        "published-inner-segments" => {
            let bundle: PublishedInnerSegments =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::validate_statement(&bundle.advertisement)
                .map_err(|v| format!("advertisement: {v:?}"))?;
            provider_role::check_inner_segments(&bundle.record, &bundle.advertisement)
                .map_err(|v| format!("{v:?}"))
        }
        "arrival-answer" => {
            let statement: Statement<ArrivalAnswer> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            let (versions, at) = own_context(&statement);
            statement
                .check_context(&statement.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))
        }
        "answered-arrival-question" => {
            let bundle: AnsweredArrivalQuestion =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            let (versions, at) = own_context(&bundle.answer);
            bundle
                .answer
                .check_context(&bundle.answer.deployment, &versions, &at)
                .map_err(|e| format!("{e:?}"))?;
            provider_role::check_answer(&bundle.question, &bundle.answer)
                .map_err(|v| format!("{v:?}"))
        }
        "answered-status-query" => {
            let bundle: AnsweredStatusQuery =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            let (versions, at) = own_context(&bundle.answer);
            bundle
                .answer
                .check_context(&bundle.answer.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            bundle.check()
        }
        "answered-inner-segments-query" => {
            let bundle: AnsweredInnerSegmentsQuery =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            let (versions, at) = own_context(&bundle.answer);
            bundle
                .answer
                .check_context(&bundle.answer.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            bundle.check()
        }
        "answered-hand-on-start" => {
            let bundle: AnsweredHandOnStart =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            let (versions, at) = own_context(&bundle.answer);
            bundle
                .answer
                .check_context(&bundle.answer.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            bundle.check()
        }
        "answered-hold" => {
            let bundle: AnsweredHold =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .request
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            let (versions, at) = own_context(&bundle.answer);
            bundle
                .answer
                .check_context(&bundle.answer.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            bundle.check()
        }
        "pay-in-instructions" => {
            let statement: Statement<PayInInstructions> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pay_in_instructions(&statement).map_err(|v| format!("{v:?}"))
        }
        "pay-in-confirmation" => {
            let statement: Statement<PayInConfirmation> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pay_in_confirmation(&statement).map_err(|v| format!("{v:?}"))
        }
        "pause" => {
            let statement: Statement<Pause> =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pause(&statement).map_err(|v| format!("{v:?}"))
        }
        "funded-withdrawal" => {
            let bundle: FundedWithdrawal =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .withdrawal
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            provider_role::check_pay_in_instructions(&bundle.instructions)
                .map_err(|v| format!("instructions: {v:?}"))?;
            let (versions, at) = own_context(&bundle.confirmation);
            bundle
                .confirmation
                .check_context(&bundle.confirmation.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            provider_role::check_withdrawal_funding(
                &bundle.context,
                &bundle.instructions,
                &bundle.confirmation,
                &bundle.withdrawal,
            )
            .map_err(|v| format!("{v:?}"))
        }
        "withdrawals-against-one-funding" => {
            let bundle: WithdrawalsAgainstOneFunding =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_funding_spent_once(&bundle.first, &bundle.second)
                .map_err(|v| format!("{v:?}"))
        }
        "pay-in-confirmations-pair" => {
            let bundle: PayInConfirmationsPair =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pay_in_confirmation(&bundle.earlier)
                .map_err(|v| format!("earlier: {v:?}"))?;
            provider_role::check_pay_in_confirmation(&bundle.later)
                .map_err(|v| format!("later: {v:?}"))?;
            provider_role::check_one_pay_in(&bundle.earlier, &bundle.later)
                .map_err(|v| format!("{v:?}"))
        }
        "pauses-in-arrival-order" => {
            let bundle: PausesInArrivalOrder =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pause(&bundle.held).map_err(|v| format!("held: {v:?}"))?;
            provider_role::check_pause(&bundle.arriving).map_err(|v| format!("arriving: {v:?}"))?;
            provider_role::check_pause_arrival(&bundle.held, &bundle.arriving)
                .map_err(|v| format!("{v:?}"))
        }
        "pay-in-instructions-pair" => {
            let bundle: PayInInstructionsPair =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pay_in_instructions(&bundle.earlier)
                .map_err(|v| format!("earlier: {v:?}"))?;
            provider_role::check_pay_in_instructions(&bundle.later)
                .map_err(|v| format!("later: {v:?}"))?;
            provider_role::check_one_instructions(&bundle.earlier, &bundle.later)
                .map_err(|v| format!("{v:?}"))
        }
        "paused-and-lifted" => {
            let bundle: PausedAndLifted =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            provider_role::check_pause(&bundle.paused).map_err(|v| format!("paused: {v:?}"))?;
            provider_role::check_pause(&bundle.lifted).map_err(|v| format!("lifted: {v:?}"))?;
            provider_role::check_lift(&bundle.paused, &bundle.lifted).map_err(|v| format!("{v:?}"))
        }
        "answered-information-request" => {
            let bundle: AnsweredInformationRequest =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .answer
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            bundle.check()
        }
        "answered-observation" | "answered-pay-in" => {
            let bundle: QuestionAndAnswer =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_signed_by_operator()
                .map_err(|_| "NotSignedByOperator".to_owned())?;
            let (versions, at) = own_context(&bundle.answer);
            bundle
                .answer
                .check_context(&bundle.answer.deployment, &versions, &at)
                .map_err(|e| context_rule(&e))?;
            if shape == "answered-observation" {
                provider_role::check_observation_answer(&bundle.question, &bundle.answer)
                    .map_err(|v| format!("{v:?}"))
            } else {
                provider_role::check_pay_in_answer(&bundle.question, &bundle.answer)
                    .map_err(|v| format!("{v:?}"))
            }
        }
        _ => Ok(()),
    }
}

/// A context refusal, named as `rust_rule_fixtures` names it.
fn context_rule(e: &ContextMismatch) -> String {
    match e {
        ContextMismatch::Deployment { .. } => "Deployment".to_owned(),
        ContextMismatch::ProtocolVersion { .. } => "ProtocolVersion".to_owned(),
        ContextMismatch::PastCutover { .. } => "PastCutover".to_owned(),
        ContextMismatch::NestedMaker { .. } => "NestedMaker".to_owned(),
    }
}

/// Schema-rejected fixtures that the Rust types still deserialise, each with the reason only the schema can
/// reject it. Every other schema-rejected fixture must fail to deserialise.
fn rust_accepts() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "operation-withdrawal-live-under-protocol-7-naming-no-funding",
            "required under 7.0.0: held by check_withdrawal_names_its_funding, since the Rust types read older versions too",
        ),
        (
            "result-pay-in-confirmation-rejected-as-paid-after-it-expired-without-its-amount",
            "if/then: the amount is optional in Rust, held by check_pay_in_answer",
        ),
        (
            "result-pay-in-confirmation-rejected-as-another-amount-without-its-amount",
            "if/then: the amount is optional in Rust, held by check_pay_in_answer",
        ),
        (
            "result-pay-in-confirmation-rejected-as-expired-naming-an-amount",
            "if/then: the amount is optional in Rust, held by check_pay_in_answer",
        ),
        (
            "pay-in-confirmation-without-evidence",
            "minItems: evidence is a Vec in Rust, held by check_pay_in_confirmation",
        ),
        (
            "operation-observation-asking-a-field-twice",
            "uniqueItems: fields is a Vec in Rust",
        ),
        (
            "operation-observation-asking-every-field-and-more",
            "maxItems: fields is a Vec in Rust",
        ),
        (
            "operation-observation-asking-a-references-status-naming-none",
            "if/then: the reference is optional in Rust; only the schema holds it",
        ),
        (
            "operation-information-answer-with-a-document-that-is-no-object",
            "type: the document is a JSON value in Rust, held by the reader's validator",
        ),
        (
            "answered-information-request-with-a-schema-referring-to-a-remote-document",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-with-a-remote-ref",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-referring-to-itself",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-carrying-definitions",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-four-objects-deep",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-with-a-pattern-over-128-characters",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-with-an-unbounded-string",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-information-schema-open-at-its-root",
            "the subset: a declared schema is a JSON value in Rust, held by check_information_schema",
        ),
        (
            "advertisement-declaring-nine-information-schemas",
            "maxItems: the list is a Vec in Rust, held by validate's TooManyInformationSchemas",
        ),
        (
            "result-withdrawal-payer-instruction-with-an-empty-value",
            "minLength: a value is a String in Rust, held by check_payer_instruction",
        ),
        (
            "result-withdrawal-payer-instruction-with-a-value-over-1024-characters",
            "maxLength: a value is a String in Rust, held by check_payer_instruction",
        ),
        (
            "result-withdrawal-payer-instruction-valid-until-a-time-outside-utc",
            "pattern: a time is a String in Rust, held by check_payer_instruction",
        ),
        (
            "result-withdrawal-refused-carrying-a-payer-instruction",
            "not: the result's types are shared by every outcome, held by check_payer_instruction",
        ),
        (
            "result-withdrawal-dry-run-carrying-its-payer-instruction-beside-its-answer",
            "not: the result's types are shared by every outcome, held by check_payer_instruction",
        ),
        (
            "result-deposit-carrying-a-payer-instruction",
            "not: a deposit shares a withdrawal's types, held by check_payer_instruction",
        ),
        (
            "result-deposit-dry-run-carrying-a-payer-instruction",
            "not: a deposit shares a withdrawal's types, held by check_payer_instruction",
        ),
        (
            "operation-hand-on-start-of-a-zero-amount",
            "pattern: amounts are strings in Rust",
        ),
        (
            "result-deposit-naming-its-public-transaction-in-upper-case",
            "pattern: a hash is a string in Rust, held to its spelling by PublicTransaction::is_canonical",
        ),
        (
            "arrival-notice-of-a-zero-amount",
            "pattern: amounts are strings in Rust",
        ),
        (
            "arrival-answer-arrived-with-no-notices",
            "minItems: notices are a Vec",
        ),
        (
            "inner-segments-fee-with-a-fraction",
            "pattern: amounts are strings in Rust",
        ),
        (
            "inner-segments-without-segments",
            "minItems: segments are a Vec",
        ),
        (
            "terms-with-a-zero-denominator",
            "pattern: amounts are strings in Rust",
        ),
        (
            "statement-envelope-signature-in-a-non-canonical-encoding",
            "pattern: the signature value is a string in Rust",
        ),
        (
            "result-holding-balance-with-a-negative-balance",
            "pattern: amounts are strings in Rust",
        ),
        (
            "result-holding-balance-with-a-leading-zero",
            "pattern: amounts are strings in Rust",
        ),
        (
            "advertisement-without-offers",
            "minProperties: every offer is optional in Rust",
        ),
        (
            "advertisement-band-amount-with-a-fraction",
            "pattern: amounts are strings in Rust",
        ),
        (
            "advertisement-offer-without-tuples",
            "minItems: tuples are a Vec",
        ),
        (
            "advertisement-private-node-declared-twice",
            "uniqueItems: private nodes are a Vec",
        ),
        (
            "advertisement-provider-without-identifier-or-status-query",
            "minItems: tracking is a Vec",
        ),
        (
            "advertisement-provider-without-safe-retry-declaration",
            "if/then: safe_retry is optional for verifiers",
        ),
        (
            "advertisement-reserve-between-two-inner-nodes",
            "oneOf: either end of a reserve tuple is a NodeRef",
        ),
        (
            "advertisement-reserve-between-two-outer-nodes",
            "oneOf: either end of a reserve tuple is a NodeRef",
        ),
        (
            "advertisement-tuple-without-amount-bands",
            "minItems: bands are a Vec",
        ),
        (
            "advertisement-value-moving-provider-without-evidence-declaration",
            "if/then: evidence is optional for verifiers",
        ),
        (
            "advertisement-verifier-without-classes",
            "minItems: classes are a Vec",
        ),
        (
            "advertisement-verifier-without-identifier-or-status-query",
            "minItems: tracking is a Vec",
        ),
        (
            "advertisement-without-signing-keys",
            "minItems: keys are a Vec",
        ),
        (
            "advertisement-zero-fill-increment",
            "pattern: amounts are strings in Rust",
        ),
        (
            "statement-envelope-made-at-not-a-utc-time",
            "pattern: times are strings in Rust",
        ),
        (
            "statement-envelope-naming-no-shape",
            "pattern: shape is a string in Rust",
        ),
        (
            "statement-envelope-protocol-version-not-major-minor-patch",
            "pattern: the protocol version is a string in Rust",
        ),
        (
            "statement-envelope-signature-with-padding",
            "pattern: the signature value is a string in Rust",
        ),
        (
            "operation-withdrawal-dry-run-without-a-session",
            "if/then: a withdrawal's session is optional off a dry run",
        ),
        (
            "operation-with-a-fractional-amount",
            "pattern: amounts are strings in Rust",
        ),
        (
            "operation-with-an-input-of-a-bad-name",
            "propertyNames: inputs are a map of strings",
        ),
        (
            "result-deposit-closing-on-seventeen-pieces-of-evidence",
            "maxItems: evidence is a Vec in Rust, and the schema bounds it at 16",
        ),
        (
            "pay-in-confirmation-on-seventeen-pieces-of-evidence",
            "maxItems: evidence is a Vec in Rust, and the schema bounds it at 16",
        ),
        (
            "result-success-with-no-evidence-listed",
            "minItems: evidence is a Vec",
        ),
        (
            "operation-reversal-of-a-zero-amount",
            "pattern: amounts are strings in Rust",
        ),
        (
            "result-reversal-succeeded-with-nothing-back",
            "pattern: amounts are strings in Rust",
        ),
    ]
}

/// The SHA-256 Core takes a schema's digest with, as lowercase hex (FIPS 180-4). The crate takes the function from its
/// caller, so the tests carry their own rather than a new dependency; the fixtures' digests, made by another
/// implementation, and the standard's test vectors check it.
fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = bytes.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((bytes.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (k, wi) in K.iter().zip(w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (state, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *state = state.wrapping_add(add);
        }
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

/// The tests' SHA-256 gives the standard's answers (FIPS 180-4's examples, and the empty message).
// verifies: REQ-CAT-25
#[test]
fn the_tests_sha_256_gives_the_standards_answers() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

fn contract_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("provider-role")
}

fn read_json(path: &Path) -> Value {
    let text =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()))
}

/// A validator for `urn:rutent:provider-role:<shape>`, with every schema of the contract registered by its
/// `$id` and nothing fetched from elsewhere.
fn validator(shape: &str) -> Validator {
    validator_of(&format!("urn:rutent:provider-role:{shape}"))
}

/// A validator for the schema or definition at `reference`, with every schema of the contract registered.
fn validator_of(reference: &str) -> Validator {
    let schemas: Vec<(String, Value)> = SCHEMAS
        .iter()
        .map(|name| {
            let schema = read_json(
                &contract_dir()
                    .join("schemas")
                    .join(format!("{name}.schema.json")),
            );
            let id = schema["$id"]
                .as_str()
                .expect("schema has an $id")
                .to_owned();
            assert_eq!(
                id,
                format!("urn:rutent:provider-role:{name}"),
                "$id of {name}"
            );
            assert_eq!(
                schema["$schema"], "https://json-schema.org/draft/2020-12/schema",
                "$schema of {name}"
            );
            (id, schema)
        })
        .collect();
    let registry = Registry::new()
        .extend(schemas.iter().map(|(id, schema)| (id.as_str(), schema)))
        .expect("schema ids are valid URIs")
        .prepare()
        .expect("registry prepares");
    let root = serde_json::json!({ "$ref": reference });
    jsonschema::options()
        .offline()
        .with_registry(&registry)
        .build(&root)
        .unwrap_or_else(|e| panic!("{reference} schema builds: {e}"))
}

/// The schema errors of a fixture of `shape`, as sorted (instance location, keyword) pairs. A bundle's members
/// are each checked against their own schema or definition, with locations under the member's name, and a
/// missing or extra member is an error at the root.
fn shape_errors(shape: &str, instance: &Value) -> Vec<(String, String)> {
    let bundle: &[(&str, &str)] = match shape {
        "successive-advertisements" => &SUCCESSIVE_ADVERTISEMENTS_MEMBERS,
        "answered-operation" => &ANSWERED_OPERATION_MEMBERS,
        "arrival-notices" => &ARRIVAL_NOTICES_MEMBERS,
        "answered-arrival-question" => &ANSWERED_ARRIVAL_QUESTION_MEMBERS,
        "published-inner-segments" => &PUBLISHED_INNER_SEGMENTS_MEMBERS,
        "answered-status-query" => &ANSWERED_STATUS_QUERY_MEMBERS,
        "answered-hold" => &ANSWERED_HOLD_MEMBERS,
        "answered-hand-on-start" => &ANSWERED_HAND_ON_START_MEMBERS,
        "answered-inner-segments-query" => &ANSWERED_INNER_SEGMENTS_QUERY_MEMBERS,
        "funded-withdrawal" => &FUNDED_WITHDRAWAL_MEMBERS,
        "withdrawals-against-one-funding" => &WITHDRAWALS_AGAINST_ONE_FUNDING_MEMBERS,
        "pay-in-instructions-pair" => &PAY_IN_INSTRUCTIONS_PAIR_MEMBERS,
        "pay-in-confirmations-pair" => &PAY_IN_CONFIRMATIONS_PAIR_MEMBERS,
        "paused-and-lifted" => &PAUSED_AND_LIFTED_MEMBERS,
        "pauses-in-arrival-order" => &PAUSES_IN_ARRIVAL_ORDER_MEMBERS,
        "answered-information-request" => &ANSWERED_INFORMATION_REQUEST_MEMBERS,
        "answered-observation" => &ANSWERED_OBSERVATION_MEMBERS,
        "answered-pay-in" => &ANSWERED_PAY_IN_MEMBERS,
        _ => return schema_errors(&validator(shape), instance),
    };
    let members = instance.as_object().cloned().unwrap_or_default();
    let mut errors = Vec::new();
    if members.len() != bundle.len() {
        errors.push((String::new(), "members".to_owned()));
    }
    for (member, reference) in bundle {
        match members.get(*member) {
            Some(value) => errors.extend(
                schema_errors(&validator_of(reference), value)
                    .into_iter()
                    .map(|(at, keyword)| (format!("/{member}{at}"), keyword)),
            ),
            None => errors.push((String::new(), "members".to_owned())),
        }
    }
    errors.sort();
    errors
}

fn shape_of(name: &str) -> &'static str {
    SHAPES
        .iter()
        .filter(|s| name.starts_with(&format!("{s}-")))
        .max_by_key(|s| s.len())
        .unwrap_or_else(|| panic!("fixture {name} names no shape"))
}

fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> Result<Value, String> {
    let typed: T = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

/// A statement deserialised, its shape checked as a reader would, and serialised back.
fn checked_round_trip<T>(value: &Value) -> Result<Value, String>
where
    T: Serialize + DeserializeOwned + StatementShape,
{
    let typed: Statement<T> = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    typed.check_shape().map_err(|e| format!("{e:?}"))?;
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

/// The fixture deserialised into its shape's Rust type and serialised back.
fn through_rust(shape: &str, value: &Value) -> Result<Value, String> {
    match shape {
        "advertisement" => checked_round_trip::<Advertisement>(value),
        "statement-envelope" => round_trip::<Statement<Value>>(value),
        "operation" => checked_round_trip::<Operation>(value),
        "result" => checked_round_trip::<ResultBody>(value),
        "terms" => checked_round_trip::<TupleTerms>(value),
        "hold" => checked_round_trip::<Hold>(value),
        "reserve-record" => checked_round_trip::<ReserveRecord>(value),
        "arrival-notice" => checked_round_trip::<ArrivalNotice>(value),
        "arrival-question" => checked_round_trip::<ArrivalQuestion>(value),
        "arrival-answer" => checked_round_trip::<ArrivalAnswer>(value),
        "inner-segments" => checked_round_trip::<InnerSegments>(value),
        "pay-in-instructions" => checked_round_trip::<PayInInstructions>(value),
        "pay-in-confirmation" => checked_round_trip::<PayInConfirmation>(value),
        "pause" => checked_round_trip::<Pause>(value),
        "information-request" => checked_round_trip::<InformationRequest>(value),
        "funded-withdrawal" => {
            let bundle: FundedWithdrawal =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .instructions
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle
                .confirmation
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle
                .withdrawal
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "withdrawals-against-one-funding" => {
            let bundle: WithdrawalsAgainstOneFunding =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.first.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.second.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "pay-in-instructions-pair" => {
            let bundle: PayInInstructionsPair =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.earlier.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.later.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "pay-in-confirmations-pair" => {
            let bundle: PayInConfirmationsPair =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.earlier.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.later.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "pauses-in-arrival-order" => {
            let bundle: PausesInArrivalOrder =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.held.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle
                .arriving
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "paused-and-lifted" => {
            let bundle: PausedAndLifted =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.paused.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.lifted.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-information-request" => {
            let bundle: AnsweredInformationRequest =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.request.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-observation" | "answered-pay-in" => {
            let bundle: QuestionAndAnswer =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "published-inner-segments" => {
            let bundle: PublishedInnerSegments =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .advertisement
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.record.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-arrival-question" => {
            let bundle: AnsweredArrivalQuestion =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "arrival-notices" => {
            let bundle: ArrivalNotices =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.earlier.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.later.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "successive-advertisements" => {
            let bundle: SuccessiveAdvertisements =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .previous
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.next.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-status-query" => {
            let bundle: AnsweredStatusQuery =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-inner-segments-query" => {
            let bundle: AnsweredInnerSegmentsQuery =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-hand-on-start" => {
            let bundle: AnsweredHandOnStart =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .question
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-hold" => {
            let bundle: AnsweredHold =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle.request.check_shape().map_err(|e| format!("{e:?}"))?;
            bundle.answer.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        "answered-operation" => {
            let bundle: AnsweredOperation =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            bundle
                .operation
                .check_shape()
                .map_err(|e| format!("{e:?}"))?;
            bundle.result.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&bundle).map_err(|e| e.to_string())
        }
        other => Err(format!("no Rust type for {other}")),
    }
}

fn fixture(kind: &str, name: &str) -> Value {
    read_json(
        &contract_dir()
            .join("fixtures")
            .join(kind)
            .join(format!("{name}.json")),
    )
}

fn fixtures(kind: &str) -> Vec<(String, Value)> {
    let dir = contract_dir().join("fixtures").join(kind);
    let mut out: Vec<(String, Value)> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| {
            let name = path
                .file_stem()
                .expect("file name")
                .to_string_lossy()
                .into_owned();
            (name, read_json(&path))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The schema errors for an instance, as sorted (instance location, keyword) pairs.
fn schema_errors(validator: &Validator, instance: &Value) -> Vec<(String, String)> {
    let mut errors: Vec<(String, String)> = validator
        .iter_errors(instance)
        .map(|e| {
            (
                e.instance_path().as_str().to_owned(),
                e.kind().keyword().to_owned(),
            )
        })
        .collect();
    errors.sort();
    errors
}

/// Asserts the schemas reject `name` with exactly the errors its entry in `schema_rule_fixtures` names, and
/// that the Rust types reject it too unless `rust_accepts` lists it.
fn assert_schema_rejects(name: &str) {
    let table = schema_rule_fixtures();
    let (_, expected) = table
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("{name} is not a schema-rule fixture"));
    let mut expected: Vec<(String, String)> = expected
        .iter()
        .map(|(at, keyword)| ((*at).to_owned(), (*keyword).to_owned()))
        .collect();
    expected.sort();
    let shape = shape_of(name);
    let instance = fixture("invalid", name);
    let errors = shape_errors(shape, &instance);
    assert!(
        !errors.is_empty(),
        "invalid fixture {name} was accepted by the schemas"
    );
    assert_eq!(errors, expected, "schema errors of invalid fixture {name}");

    let allowed = rust_accepts().iter().any(|(n, _)| *n == name);
    match through_rust(shape, &instance) {
        Ok(_) => assert!(
            allowed,
            "invalid fixture {name} was accepted by the Rust types"
        ),
        Err(_) => assert!(
            !allowed,
            "invalid fixture {name} is listed in rust_accepts but the Rust types reject it"
        ),
    }
}

/// Asserts `name` passes the schemas, deserialises, and breaks exactly the Rust rule `expected`.
fn assert_rule_rejects(name: &str, expected: &str) {
    let shape = shape_of(name);
    let instance = fixture("invalid", name);
    let errors = shape_errors(shape, &instance);
    assert!(
        errors.is_empty(),
        "fixture {name} should pass the schemas, got {errors:?}"
    );
    through_rust(shape, &instance)
        .unwrap_or_else(|e| panic!("fixture {name} should deserialise: {e}"));
    match rust_rules(shape, &instance) {
        Ok(()) => panic!("invalid fixture {name} was accepted by the Rust rules"),
        Err(found) => assert_eq!(found, expected, "Rust rule broken by {name}"),
    }
}

// verifies: REQ-CAT-13
#[test]
fn exchange_spanning_two_nodes_is_invalid() {
    assert_schema_rejects("advertisement-exchange-spanning-two-nodes");
}

// verifies: REQ-CAT-13
#[test]
fn ramp_within_one_node_is_invalid() {
    assert_rule_rejects(
        "advertisement-ramp-within-one-node",
        &format!("{:?}", vec![RuleViolation::RampWithinOneNode { tuple: 0 }]),
    );
}

// verifies: REQ-CAT-13, DEC-16
#[test]
fn verifier_advertising_a_tuple_is_invalid() {
    assert_schema_rejects("advertisement-verifier-advertising-a-tuple");
}

// verifies: REQ-CAT-16
#[test]
fn provider_without_an_identifier_or_status_query_is_invalid() {
    assert_schema_rejects("advertisement-provider-without-identifier-or-status-query");
    assert_schema_rejects("advertisement-verifier-without-identifier-or-status-query");
}

// verifies: INV-9
#[test]
fn balance_answer_carrying_anything_but_yes_or_no_is_invalid() {
    assert_schema_rejects("result-balance-answer-carrying-an-amount");
    assert_schema_rejects("result-balance-answer-neither-yes-nor-no");
}

// verifies: REQ-AUD-15, INV-1
#[test]
fn holding_balance_is_the_operators_question_and_a_whole_figure() {
    for name in [
        "operation-holding-balance-naming-a-session",
        "operation-holding-balance-without-a-node",
        "result-holding-balance-with-a-negative-balance",
        "result-holding-balance-with-a-leading-zero",
        "result-holding-balance-without-a-balance",
    ] {
        assert_schema_rejects(name);
    }
}

// verifies: REQ-AUD-15
#[test]
fn holding_balance_statements_read_into_their_rust_types() {
    use rutent_contracts::provider_role::{
        HoldingBalanceOutcome, Operation, ResultBody, Statement,
    };
    for (name, balance) in [
        ("result-holding-balance-answered", Some("150")),
        (
            "result-holding-balance-answered-with-nothing-held",
            Some("0"),
        ),
        ("result-holding-balance-refused-finally", None),
    ] {
        let value = fixture("valid", name);
        let result: Statement<ResultBody> = serde_json::from_value(value).expect("a result");
        let ResultBody::HoldingBalance(r) = result.statement else {
            panic!("{name} isn't a holding balance result");
        };
        match (r.outcome, balance) {
            (HoldingBalanceOutcome::Answered(a), Some(b)) => assert_eq!(a.balance, b),
            (HoldingBalanceOutcome::Refused(_), None) => {}
            _ => panic!("{name}"),
        }
    }
    let value = fixture("valid", "operation-holding-balance");
    let operation: Statement<Operation> = serde_json::from_value(value).expect("an operation");
    assert!(matches!(operation.statement, Operation::HoldingBalance(_)));
}

// verifies: REQ-CAT-18
#[test]
fn refusal_without_its_class_is_invalid() {
    assert_schema_rejects("result-refusal-without-its-class");
}

// verifies: REQ-ORD-1
#[test]
fn outcome_unknown_is_distinct_from_success_and_failure() {
    let unknown = fixture("valid", "result-transfer-outcome-unknown");
    assert_eq!(
        schema_errors(&validator("result"), &unknown),
        vec![],
        "outcome unknown is a valid result"
    );
    let statement: Statement<ResultBody> =
        serde_json::from_value(unknown).expect("outcome unknown deserialises");
    match statement.statement {
        ResultBody::Transfer(result) => assert!(
            matches!(result.outcome, TransferOutcome::Unknown(_)),
            "outcome unknown read as {:?}",
            result.outcome
        ),
        other => panic!("expected a transfer result, got {other:?}"),
    }
    // It carries nothing a success carries, and success and failure each need stated evidence.
    assert_schema_rejects("result-outcome-unknown-carrying-amounts");
    assert_schema_rejects("result-success-without-evidence");
    assert_schema_rejects("result-failure-without-evidence");
}

// verifies: REQ-PRT-1
#[test]
fn statement_without_its_deployment_and_protocol_version_is_invalid() {
    assert_schema_rejects("statement-envelope-without-deployment");
    assert_schema_rejects("statement-envelope-without-protocol-version");
    // Every kind of statement carries the envelope, a judgement nested in a result included.
    for (shape, name, envelope_at) in [
        (
            "advertisement",
            "advertisement-provider-under-several-categories",
            "",
        ),
        ("operation", "operation-transfer-between-two-nodes", ""),
        ("result", "result-transfer-failed", ""),
        (
            "result",
            "result-judgement-yes",
            "/statement/outcome/judgement",
        ),
    ] {
        for field in ["deployment", "protocol_version"] {
            let mut instance = fixture("valid", name);
            instance
                .pointer_mut(envelope_at)
                .and_then(Value::as_object_mut)
                .expect("an envelope")
                .remove(field);
            assert_eq!(
                shape_errors(shape, &instance),
                vec![(envelope_at.to_owned(), "required".to_owned())],
                "{name} without {field}"
            );
            assert!(
                through_rust(shape, &instance).is_err(),
                "{name} without {field} deserialises"
            );
        }
    }
    // A reader refuses a statement replayed from another deployment or protocol version.
    let statement: Statement<ResultBody> =
        serde_json::from_value(fixture("valid", "result-transfer-failed")).expect("deserialises");
    let here = statement.deployment.clone();
    let (version, at) = own_context(&statement);
    assert_eq!(statement.check_context(&here, &version, &at), Ok(()));
    let elsewhere = Deployment {
        name: "rutent-other".into(),
        ..here.clone()
    };
    assert!(statement.check_context(&elsewhere, &version, &at).is_err());
    let other_operator = Deployment {
        operator_key: provider_role::PublicKey::new("A".repeat(43)).expect("a canonical key"),
        ..here.clone()
    };
    assert!(
        statement
            .check_context(&other_operator, &version, &at)
            .is_err()
    );
    assert!(
        statement
            .check_context(&here, &ProtocolVersions::only("1.0.0"), &at)
            .is_err()
    );
}

// verifies: REQ-CAT-2, THR-4
#[test]
fn a_statements_key_never_signs_an_advertisement_nor_grants_an_advertising_key() {
    for (name, rule) in rust_rule_fixtures() {
        if name.starts_with("successive-advertisements-")
            || name == "advertisement-signed-with-its-own-statements-key"
            || name == "advertisement-listing-one-key-for-both-purposes"
        {
            assert_rule_rejects(name, &rule);
        }
    }
    assert_schema_rejects("advertisement-key-without-a-purpose");
    // A new advertising key signed in by a key the accepted advertisement lists for advertising is accepted;
    // retiring the old key is a further advertisement, signed by either.
    let rotation = fixture(
        "valid",
        "successive-advertisements-adding-an-advertising-key-signed-by-the-previous-one",
    );
    assert_eq!(rust_rules("successive-advertisements", &rotation), Ok(()));
}

// verifies: THR-8
#[test]
fn a_non_canonical_alias_of_a_key_is_refused_in_both_layers() {
    assert_schema_rejects("operation-signed-with-a-non-canonical-alias-of-the-operator-key");
    let alias = provider_role::PublicKey::new("AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyB");
    assert!(
        alias.is_none(),
        "an alias with nonzero unused bits is no key"
    );
    let key = provider_role::PublicKey::new("AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA")
        .expect("a canonical key");
    assert_eq!(key.bytes()[..4], [1, 2, 3, 4]);
    assert_eq!(key.bytes()[31], 32);
}

/// The `answered-operation` fixtures of `kind`, asserting there is at least one, so a test over them can't pass
/// on nothing.
fn answered_operations(kind: &str) -> Vec<(String, Value)> {
    let found: Vec<(String, Value)> = fixtures(kind)
        .into_iter()
        .filter(|(name, _)| name.starts_with("answered-operation-"))
        .collect();
    assert!(!found.is_empty(), "no {kind} answered-operation fixtures");
    found
}

/// What `check_amounts` gives for a valid `answered-operation` fixture.
fn amounts_of(name: &str) -> Result<Option<Remainder>, Vec<AmountMismatch>> {
    let bundle: AnsweredOperation =
        serde_json::from_value(fixture("valid", name)).expect("the bundle deserialises");
    bundle.check()
}

/// Asserts every invalid `answered-operation` fixture whose rule is one of `rules` breaks exactly that rule, and
/// that there is at least one for each.
fn assert_amounts_reject(rules: &[AmountMismatch]) {
    let table = rust_rule_fixtures();
    let invalid = answered_operations("invalid");
    for rule in rules {
        let expected = format!("{:?}", vec![rule.clone()]);
        let names: Vec<&str> = table
            .iter()
            .filter(|(_, r)| *r == expected)
            .map(|(n, _)| *n)
            .collect();
        assert!(!names.is_empty(), "no invalid fixture breaks {rule:?}");
        for name in names {
            assert!(
                invalid.iter().any(|(n, _)| n == name),
                "missing invalid fixture {name}"
            );
            assert_rule_rejects(name, &expected);
        }
    }
}

// verifies: INV-1, REQ-CAT-11, THR-108, REQ-ORD-1
#[test]
fn a_result_takes_in_at_most_its_stated_amount_and_names_what_stays_at_the_origin() {
    for (name, _) in answered_operations("valid") {
        assert!(amounts_of(&name).is_ok(), "{name}: {:?}", amounts_of(&name));
    }
    // An exchange that fills in increments of 100000 leaves 50000 of the 25050000 asked unconverted, at its node.
    assert_eq!(
        amounts_of("answered-operation-conversion-filling-in-increments"),
        Ok(Some(Remainder {
            node: NodeRef::Inner("acme-ledger".into()),
            asset: "COP".into(),
            amount: "50000".into(),
        }))
    );
    // A withdrawal that takes in what it was asked leaves nothing at its outer node.
    assert_eq!(
        amounts_of("answered-operation-withdrawal-taking-in-the-stated-amount"),
        Ok(Some(Remainder {
            node: NodeRef::Outer(OuterNode {
                network: "co-bank-transfer".into(),
            }),
            asset: "COP".into(),
            amount: "0".into(),
        }))
    );
    // An `exact_out` operation states no amount in, so no remainder follows from it alone; nor from a quote.
    assert_eq!(
        amounts_of("answered-operation-transfer-fixing-what-it-delivers"),
        Ok(None)
    );
    assert_eq!(
        amounts_of("answered-operation-conversion-quote-charging-in-its-from-asset"),
        Ok(None)
    );
    assert_amounts_reject(&[
        AmountMismatch::AnswersAnotherOperation,
        AmountMismatch::TookInMoreThanStated,
        AmountMismatch::UndeclaredRemainder,
        AmountMismatch::RemainderOfAWholeIncrement,
    ]);
}

// verifies: REQ-QTE-5, REQ-CAT-9
#[test]
fn a_fee_is_charged_in_the_asset_the_segment_takes_in_and_within_it() {
    assert_amounts_reject(&[
        AmountMismatch::FeeInAnotherAsset,
        AmountMismatch::FeeAboveAmountIn,
    ]);
    // A quote is held to the same rule as the execution it prices.
    assert!(
        rust_rule_fixtures()
            .iter()
            .any(|(n, _)| *n == "answered-operation-quoting-its-fee-in-another-asset")
    );
}

// verifies: REQ-CAT-6, REQ-CAT-8, REQ-CAT-9, REQ-CAT-10, REQ-CAT-11, REQ-CAT-12, REQ-CAT-13, REQ-CAT-14, REQ-CAT-16, REQ-CAT-18, REQ-CAT-20, REQ-CAT-22, REQ-ORD-1, REQ-ORD-39, REQ-PRT-1, INV-9
#[test]
fn every_valid_fixture_validates_and_every_invalid_one_is_rejected() {
    let valid = fixtures("valid");
    assert!(!valid.is_empty(), "no valid fixtures");
    for (name, instance) in &valid {
        let shape = shape_of(name);
        let errors = shape_errors(shape, instance);
        assert!(
            errors.is_empty(),
            "valid fixture {name} was rejected by the schemas: {errors:?}"
        );
        let round_trip = through_rust(shape, instance)
            .unwrap_or_else(|e| panic!("valid fixture {name} doesn't deserialise: {e}"));
        assert_eq!(
            &round_trip, instance,
            "valid fixture {name} changes through the Rust types"
        );
        assert_eq!(
            rust_rules(shape, instance),
            Ok(()),
            "valid fixture {name} broke a Rust rule"
        );
    }

    let schema_rules = schema_rule_fixtures();
    let rust_rules = rust_rule_fixtures();
    let invalid = fixtures("invalid");
    assert!(!invalid.is_empty(), "no invalid fixtures");
    for (name, _) in &invalid {
        let listed = schema_rules.iter().filter(|(n, _)| n == name).count()
            + rust_rules.iter().filter(|(n, _)| n == name).count();
        assert_eq!(
            listed, 1,
            "invalid fixture {name} must name its rule exactly once in this test"
        );
    }
    for (name, _) in rust_accepts() {
        assert!(
            schema_rules.iter().any(|(n, _)| *n == name),
            "rust_accepts lists {name}, which is not a schema-rule fixture"
        );
    }
    for (name, _) in &schema_rules {
        assert!(
            invalid.iter().any(|(n, _)| n == name),
            "missing invalid fixture {name}"
        );
        assert_schema_rejects(name);
    }
    for (name, rule) in &rust_rules {
        assert!(
            invalid.iter().any(|(n, _)| n == name),
            "missing invalid fixture {name}"
        );
        assert_rule_rejects(name, rule);
    }
}

/// A provider's terms are its own, with a slippage regime exactly where its tuple sets a rate; a reserve's hold is
/// redeemed only for the order it names, or an order accepted in the session it names (round 3 of `T-020-01`).
// verifies: REQ-QTE-5, REQ-QTE-6, REQ-QTE-15
#[test]
fn terms_are_their_providers_own_and_a_hold_is_redeemed_only_for_its_order() {
    let terms: Statement<TupleTerms> = serde_json::from_value(fixture(
        "valid",
        "terms-of-an-exchange-with-its-slippage-regime",
    ))
    .unwrap();
    assert!(terms.statement.tuple.sets_a_rate());
    assert_eq!(provider_role::check_terms(&terms), Ok(()));
    let mut other = terms.clone();
    other.maker = "us-bank".to_owned();
    other.statement.slippage = None;
    assert_eq!(
        provider_role::check_terms(&other),
        Err(vec![
            TermsViolation::OfAnotherMaker,
            TermsViolation::NoSlippageWhereARate
        ])
    );
    let for_order: Statement<Hold> =
        serde_json::from_value(fixture("valid", "hold-for-an-order")).unwrap();
    assert_eq!(
        provider_role::check_redemption(&for_order, "ord-1", None),
        Ok(())
    );
    assert_eq!(
        provider_role::check_redemption(&for_order, "ord-2", Some("sess-1")),
        Err(RedemptionRefused::ForAnotherOrder)
    );
    let for_session: Statement<Hold> =
        serde_json::from_value(fixture("valid", "hold-for-a-session")).unwrap();
    assert_eq!(
        provider_role::check_redemption(&for_session, "ord-2", Some("sess-1")),
        Ok(())
    );
    assert_eq!(
        provider_role::check_redemption(&for_session, "ord-2", Some("sess-2")),
        Err(RedemptionRefused::ForAnotherSession)
    );
    assert_eq!(
        provider_role::check_redemption(&for_session, "ord-2", None),
        Err(RedemptionRefused::ForAnotherSession)
    );
}

/// A reserve's notice of what arrived names the transaction it gives the credit, its per-credit reference: without
/// it two notices of one credit, signed at different times, couldn't be known as one, nor the deposit keyed on it
/// (`T-020-18`).
// verifies: REQ-ORD-23
#[test]
fn arrival_notice_without_its_per_credit_reference_is_invalid() {
    assert_schema_rejects("arrival-notice-without-its-transaction");
    let notice: Statement<ArrivalNotice> =
        serde_json::from_value(fixture("valid", "arrival-notice-of-a-credit")).unwrap();
    assert_eq!(notice.statement.transaction, "tx-credit-0001");
}

/// A reserve's notice names what arrived: its outer node, the asset with its unit, the amount and the account,
/// with the account's holder, so Core reads the figures from the signed bytes (`T-020-18`).
// verifies: REQ-ORD-14
#[test]
fn arrival_notice_without_its_outer_node_asset_amount_or_account_is_invalid() {
    for name in [
        "arrival-notice-without-its-outer-node",
        "arrival-notice-without-its-asset",
        "arrival-notice-without-its-amount",
        "arrival-notice-without-its-account",
        "arrival-notice-without-its-holder",
        "arrival-notice-at-an-inner-node",
        "arrival-notice-asset-without-its-unit",
        "arrival-notice-of-a-zero-amount",
    ] {
        assert_schema_rejects(name);
    }
    let notice: Statement<ArrivalNotice> =
        serde_json::from_value(fixture("valid", "arrival-notice-of-a-credit")).unwrap();
    assert_eq!(notice.check_shape(), Ok(()));
    assert_eq!(notice.statement.node.network, "co-ach");
    assert_eq!(
        (
            notice.statement.asset.id.as_str(),
            notice.statement.asset.decimals
        ),
        ("COP", 2)
    );
    assert_eq!(notice.statement.amount, "150000");
    assert_eq!(notice.statement.account, "acct-77");
    assert_eq!(notice.statement.holder, "party-ana");
}

/// Two notices of one credit, signed at different times, are one credit; the same transaction at another reserve is
/// another credit, and the same transaction with other figures is refused (`T-020-18`).
// verifies: REQ-ORD-23
#[test]
fn two_notices_of_one_credit_signed_at_different_times_are_one_credit() {
    let one: ArrivalNotices = serde_json::from_value(fixture(
        "valid",
        "arrival-notices-of-one-credit-signed-at-different-times",
    ))
    .unwrap();
    assert_ne!(one.earlier.made_at, one.later.made_at);
    assert_eq!(
        provider_role::check_one_credit(&one.earlier, &one.later),
        Ok(Credits::One)
    );
    let two: ArrivalNotices = serde_json::from_value(fixture(
        "valid",
        "arrival-notices-of-one-reference-at-two-reserves",
    ))
    .unwrap();
    assert_eq!(
        provider_role::check_one_credit(&two.earlier, &two.later),
        Ok(Credits::Two)
    );
    let mut another = one.later.clone();
    another.statement.transaction = "tx-credit-0002".to_owned();
    another.statement.amount = "1".to_owned();
    assert_eq!(
        provider_role::check_one_credit(&one.earlier, &another),
        Ok(Credits::Two)
    );
    for change in [
        |n: &mut ArrivalNotice| n.node.network = "co-pse".to_owned(),
        |n: &mut ArrivalNotice| n.asset.decimals = 0,
        |n: &mut ArrivalNotice| n.account = "acct-78".to_owned(),
        |n: &mut ArrivalNotice| n.holder = "party-bo".to_owned(),
    ] {
        let mut restated = one.later.clone();
        change(&mut restated.statement);
        assert_eq!(
            provider_role::check_one_credit(&one.earlier, &restated),
            Err(CreditRestated::OtherFigures)
        );
    }
}

/// The operator's question of what arrived names its own transaction, fresh for the order it is asked for, so the
/// reserve's answer names it and counts only as that transaction's (`T-020-18`).
// verifies: REQ-ORD-1
#[test]
fn question_of_what_arrived_without_the_orders_transaction_is_invalid() {
    assert_schema_rejects("arrival-question-without-its-transaction");
    assert_schema_rejects("arrival-answer-without-its-transaction");
    let question: Statement<ArrivalQuestion> = serde_json::from_value(fixture(
        "valid",
        "arrival-question-of-what-arrived-at-an-account",
    ))
    .unwrap();
    assert_eq!(question.check_shape(), Ok(()));
    assert_eq!(question.check_signed_by_operator(), Ok(()));
    assert_eq!(question.statement.transaction, "tx-arrival-1");
}

/// The reserve answers the question of what arrived under the question's transaction, carrying its notice of the
/// credit whole, the same notice it sends of its own accord; an answer under another transaction, another
/// reserve's, or carrying a notice of another node, asset or account doesn't answer it, and a notice another
/// reserve made isn't the answering reserve's to carry (`T-020-18`).
// verifies: REQ-ORD-1, REQ-ORD-23
#[test]
fn what_arrived_is_answered_by_the_notice_under_the_questions_transaction() {
    let answered: AnsweredArrivalQuestion = serde_json::from_value(fixture(
        "valid",
        "answered-arrival-question-by-the-notice-of-its-credit",
    ))
    .unwrap();
    assert_eq!(
        provider_role::check_answer(&answered.question, &answered.answer),
        Ok(())
    );
    let unsolicited: Statement<ArrivalNotice> =
        serde_json::from_value(fixture("valid", "arrival-notice-of-a-credit")).unwrap();
    let ArrivalOutcome::Arrived(arrived) = &answered.answer.statement.outcome else {
        panic!("the answer carries what arrived");
    };
    assert_eq!(arrived.notices, vec![unsolicited.clone()]);
    assert_eq!(
        provider_role::check_one_credit(&unsolicited, &arrived.notices[0]),
        Ok(Credits::One)
    );
    let mut stray = answered.answer.clone();
    stray.maker = "eu-bank".to_owned();
    stray.statement.transaction = "tx-arrival-2".to_owned();
    if let ArrivalOutcome::Arrived(arrived) = &mut stray.statement.outcome {
        arrived.notices[0].statement.account = "acct-78".to_owned();
    }
    assert_eq!(
        provider_role::check_answer(&answered.question, &stray),
        Err(vec![
            AnswerMismatch::AnswersAnotherQuestion,
            AnswerMismatch::OfAnotherReserve,
            AnswerMismatch::ToAnotherAccount { notice: 0 },
        ])
    );
    assert!(matches!(
        stray.check_context(
            &stray.deployment,
            &ProtocolVersions::only(stray.protocol_version.clone()),
            &stray.made_at
        ),
        Err(ContextMismatch::NestedMaker { .. })
    ));
    // The same asset counted in another unit is another asset: an amount is read in its unit.
    let mut other_unit = answered.answer.clone();
    if let ArrivalOutcome::Arrived(arrived) = &mut other_unit.statement.outcome {
        arrived.notices[0].statement.asset.decimals = 0;
    }
    assert_eq!(
        provider_role::check_answer(&answered.question, &other_unit),
        Err(vec![AnswerMismatch::InAnotherAsset { notice: 0 }])
    );
    let nothing: AnsweredArrivalQuestion = serde_json::from_value(fixture(
        "valid",
        "answered-arrival-question-that-nothing-arrived",
    ))
    .unwrap();
    assert_eq!(
        provider_role::check_answer(&nothing.question, &nothing.answer),
        Ok(())
    );
}

/// A publisher's record of the segments inside its private node gives, for each, the asset and amount in and out
/// and the fee, which the replay compares with the public movement out (`T-020-18`).
// verifies: REQ-ORD-41
#[test]
fn inner_segment_record_without_its_amounts_in_and_out_or_its_fee_is_invalid() {
    for name in [
        "inner-segments-segment-without-its-amount-in",
        "inner-segments-segment-without-its-amount-out",
        "inner-segments-segment-without-its-fee",
        "inner-segments-segment-without-its-asset-in",
        "inner-segments-fee-with-a-fraction",
    ] {
        assert_schema_rejects(name);
    }
    let record: Statement<InnerSegments> = serde_json::from_value(fixture(
        "valid",
        "inner-segments-of-a-conversion-and-a-transfer",
    ))
    .unwrap();
    let first = &record.statement.segments[0];
    assert_eq!(
        (
            first.asset_in.as_str(),
            first.amount_in.as_str(),
            first.asset_out.as_str(),
            first.amount_out.as_str(),
            first.fee.as_str()
        ),
        ("COP", "150000", "USD", "3600", "1500")
    );
    // A record that doesn't add up is still the publisher's record: the contract refuses no figure, so the replay
    // sees it and records the mismatch.
    let off: Statement<InnerSegments> =
        serde_json::from_value(fixture("valid", "inner-segments-that-do-not-add-up")).unwrap();
    let published: PublishedInnerSegments = serde_json::from_value(fixture(
        "valid",
        "published-inner-segments-of-a-node-its-maker-declares",
    ))
    .unwrap();
    assert_eq!(
        provider_role::check_inner_segments(&off, &published.advertisement),
        Ok(())
    );
}

/// A publisher's record of inner segments carries its label, the publisher's word, and is made by a provider of
/// that publisher's which declares the node, stating for it, since a publisher holds no key: inside a private node
/// there is no other witness (`T-020-18`, `AC-35`).
// verifies: REQ-ORD-3
#[test]
fn publishers_record_of_inner_segments_is_labelled_the_publishers_word() {
    let record: Statement<InnerSegments> = serde_json::from_value(fixture(
        "valid",
        "inner-segments-of-a-conversion-and-a-transfer",
    ))
    .unwrap();
    assert_eq!(record.statement.standing, Standing::PublishersWord);
    assert_eq!(record.check_shape(), Ok(()));
    let published: PublishedInnerSegments = serde_json::from_value(fixture(
        "valid",
        "published-inner-segments-of-a-node-its-maker-declares",
    ))
    .unwrap();
    assert_eq!(published.record, record);
    assert_ne!(record.maker, record.statement.publisher);
    assert_eq!(
        provider_role::check_inner_segments(&record, &published.advertisement),
        Ok(())
    );
    assert_eq!(
        serde_json::to_value(&record).unwrap()["statement"]["standing"],
        "publishers_word"
    );
    assert_schema_rejects("inner-segments-without-its-label");
    assert_schema_rejects("inner-segments-labelled-as-proof");
    assert_schema_rejects("inner-segments-without-its-publisher");
    for (name, rule) in [
        (
            "published-inner-segments-against-another-providers-advertisement",
            InnerSegmentsViolation::NotItsMakersAdvertisement,
        ),
        (
            "published-inner-segments-for-another-publisher",
            InnerSegmentsViolation::OfAnotherPublisher,
        ),
        (
            "published-inner-segments-at-a-node-its-maker-does-not-declare",
            InnerSegmentsViolation::NodeNotDeclared,
        ),
    ] {
        assert_rule_rejects(name, &format!("{:?}", vec![rule]));
    }
}

// verifies: DEC-4
#[test]
fn version_matches_the_changelog() {
    let changelog = fs::read_to_string(contract_dir().join("CHANGELOG.md")).expect("changelog");
    let top = changelog
        .lines()
        .find_map(|line| line.strip_prefix("## "))
        .expect("changelog has a version heading");
    assert_eq!(top.trim(), provider_role::VERSION);
}

/// RFC 8785 §3.2.2's sample, as the RFC writes it, parsed and then canonicalised as §3.2.3 shows.
const RFC_8785_SAMPLE: &str = r#"{
       "numbers": [333333333.33333329, 1E30, 4.50,
                   2e-3, 0.000000000000000000000000001],
       "string": "\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/",
       "literals": [null, true, false]
     }"#;

/// RFC 8785 §3.2.3's canonical form of the sample, with its display line wraps removed.
const RFC_8785_SAMPLE_CANONICAL: &str = "{\"literals\":[null,true,false],\"numbers\":[333333333.3333333,\
1e+30,4.5,0.002,1e-27],\"string\":\"€$\\u000f\\nA'B\\\"\\\\\\\\\\\"/\"}";

/// RFC 8785 §3.2.3's sorting test data.
const RFC_8785_SORTING: &str = r#"{
       "\u20ac": "Euro Sign",
       "\r": "Carriage Return",
       "\ufb33": "Hebrew Letter Dalet With Dagesh",
       "1": "One",
       "\ud83d\ude00": "Emoji: Grinning Face",
       "\u0080": "Control",
       "\u00f6": "Latin Small Letter O With Diaeresis"
     }"#;

/// RFC 8785 Appendix B, Table 1: each finite double, by its IEEE 754 bits, and its JSON representation.
const RFC_8785_NUMBERS: [(u64, &str); 24] = [
    (0x0000000000000000, "0"),
    (0x8000000000000000, "0"),
    (0x0000000000000001, "5e-324"),
    (0x8000000000000001, "-5e-324"),
    (0x7fefffffffffffff, "1.7976931348623157e+308"),
    (0xffefffffffffffff, "-1.7976931348623157e+308"),
    (0x4340000000000000, "9007199254740992"),
    (0xc340000000000000, "-9007199254740992"),
    (0x4430000000000000, "295147905179352830000"),
    (0x44b52d02c7e14af5, "9.999999999999997e+22"),
    (0x44b52d02c7e14af6, "1e+23"),
    (0x44b52d02c7e14af7, "1.0000000000000001e+23"),
    (0x444b1ae4d6e2ef4e, "999999999999999700000"),
    (0x444b1ae4d6e2ef4f, "999999999999999900000"),
    (0x444b1ae4d6e2ef50, "1e+21"),
    (0x3eb0c6f7a0b5ed8c, "9.999999999999997e-7"),
    (0x3eb0c6f7a0b5ed8d, "0.000001"),
    (0x41b3de4355555553, "333333333.3333332"),
    (0x41b3de4355555554, "333333333.33333325"),
    (0x41b3de4355555555, "333333333.3333333"),
    (0x41b3de4355555556, "333333333.3333334"),
    (0x41b3de4355555557, "333333333.33333343"),
    (0xbecbf647612f3696, "-0.0000033333333333333333"),
    (0x43143ff3c1cb0959, "1424953923781206.2"),
];

fn canonical_text(json: &str) -> String {
    String::from_utf8(provider_role::canonicalize(json.as_bytes()).expect("canonical"))
        .expect("UTF-8")
}

// verifies: REQ-STM-4, INV-8, REQ-PRT-1
#[test]
fn canonical_encoding_matches_the_rfc_8785_test_vectors() {
    // §3.2.2 and §3.2.3: primitives and the members sorted.
    assert_eq!(canonical_text(RFC_8785_SAMPLE), RFC_8785_SAMPLE_CANONICAL);

    // §3.2.3: members sorted by their names' UTF-16 code units, in the order the RFC expects.
    let sorted = canonical_text(RFC_8785_SORTING);
    let values: Vec<&str> = sorted
        .split('"')
        .filter(|part| part.contains(' ') || *part == "One" || *part == "Control")
        .collect();
    assert_eq!(
        values,
        [
            "Carriage Return",
            "One",
            "Control",
            "Latin Small Letter O With Diaeresis",
            "Euro Sign",
            "Emoji: Grinning Face",
            "Hebrew Letter Dalet With Dagesh",
        ]
    );
    assert_eq!(
        sorted,
        "{\"\\r\":\"Carriage Return\",\"1\":\"One\",\"\u{80}\":\"Control\",\
         \"\u{f6}\":\"Latin Small Letter O With Diaeresis\",\"\u{20ac}\":\"Euro Sign\",\
         \"\u{1f600}\":\"Emoji: Grinning Face\",\"\u{fb33}\":\"Hebrew Letter Dalet With Dagesh\"}"
    );

    // Appendix B: every finite sample, written in any exact form and read back as its double.
    for (bits, expected) in RFC_8785_NUMBERS {
        let value = f64::from_bits(bits);
        for written in [
            format!("{value:e}"),
            format!("{value:.780e}"),
            format!("[{value:?}]"),
        ] {
            let canonical = canonical_text(&written);
            let canonical = canonical.trim_start_matches('[').trim_end_matches(']');
            assert_eq!(canonical, expected, "{bits:016x} written as {written:.40}");
        }
        assert_eq!(
            provider_role::to_canonical(&value).map(|b| String::from_utf8(b).expect("UTF-8")),
            Ok(expected.to_owned()),
            "{bits:016x} as a value"
        );
    }
    // Appendix B's NaN and Infinity rows: no JSON form, so an error (§3.2.2.3), never `null`.
    for bits in [
        0x7fffffffffffffff_u64,
        0x7ff0000000000000,
        0xfff0000000000000,
    ] {
        let value = f64::from_bits(bits);
        assert_eq!(
            provider_role::to_canonical(&value),
            Err(provider_role::CanonicalError::NonFiniteNumber),
            "{bits:016x}"
        );
        assert_eq!(
            provider_role::to_canonical(&[(String::from("x"), vec![value])]),
            Err(provider_role::CanonicalError::NonFiniteNumber),
            "{bits:016x} nested in a value"
        );
    }
}

// verifies: REQ-PRT-1
#[test]
fn text_with_no_canonical_form_is_refused() {
    use provider_role::CanonicalError;
    let refused = |text: &str| provider_role::canonicalize(text.as_bytes()).unwrap_err();
    assert_eq!(
        refused(r#"{"a":1,"a":2}"#),
        CanonicalError::DuplicateMember { at: 7 }
    );
    assert_eq!(
        refused(r#"{"a":{"b":1,"\u0062":2}}"#),
        CanonicalError::DuplicateMember { at: 12 }
    );
    assert_eq!(
        refused(r#"["\udead"]"#),
        CanonicalError::LoneSurrogate { at: 2 }
    );
    assert_eq!(
        refused(r#"["\ud83d x"]"#),
        CanonicalError::LoneSurrogate { at: 2 }
    );
    assert_eq!(
        refused("[1e400]"),
        CanonicalError::NumberOutOfRange { at: 1 }
    );
    // RFC 7493 §2.1: no noncharacter, written or escaped.
    assert_eq!(
        refused("[\"a\u{ffff}\"]"),
        CanonicalError::Noncharacter { at: 3 }
    );
    assert_eq!(
        refused(r#"["ab\ufdd0"]"#),
        CanonicalError::Noncharacter { at: 4 }
    );
    assert_eq!(
        refused(r#"{"\ud83f\udffe":1}"#),
        CanonicalError::Noncharacter { at: 2 }
    );
    assert!(provider_role::canonicalize("[\"\u{fffd}\u{fdcf}\u{fdf0}\"]".as_bytes()).is_ok());
    assert_eq!(refused("[01]"), CanonicalError::Syntax { at: 2 });
    assert_eq!(refused("[1,]"), CanonicalError::Syntax { at: 3 });
    assert_eq!(refused("{} {}"), CanonicalError::Syntax { at: 3 });
    assert_eq!(refused("[\"a\tb\"]"), CanonicalError::Syntax { at: 3 });
    assert_eq!(
        provider_role::canonicalize(b"[\"\xff\"]").unwrap_err(),
        CanonicalError::NotUtf8
    );
    let deep = format!("{}{}", "[".repeat(129), "]".repeat(129));
    assert_eq!(refused(&deep), CanonicalError::TooDeep { at: 128 });
    let deepest = format!("{}{}", "[".repeat(128), "]".repeat(128));
    assert!(provider_role::canonicalize(deepest.as_bytes()).is_ok());
}

// verifies: REQ-PRT-1, REQ-STM-4
#[test]
fn a_value_and_its_text_have_one_canonical_form() {
    let statement: Statement<Advertisement> = serde_json::from_value(fixture(
        "valid",
        "advertisement-provider-under-several-categories",
    ))
    .expect("an advertisement");
    let from_value = provider_role::to_canonical(&statement).expect("canonical");
    let pretty = serde_json::to_vec_pretty(&statement).expect("json");
    assert_eq!(provider_role::canonicalize(&pretty), Ok(from_value.clone()));
    assert_eq!(provider_role::canonicalize(&from_value), Ok(from_value));
}

/// The reserve tuples of one advertisement, read through the Rust types.
fn reserve_tuples(name: &str) -> Vec<provider_role::ReserveTuple> {
    let statement: Statement<Advertisement> =
        serde_json::from_value(fixture("valid", name)).unwrap();
    statement.statement.offers.reserve.unwrap().tuples
}

/// A deposit tuple that declares nothing about its payouts is read as paying each order out on its own, as every
/// reserve was built before the declaration existed; a withdrawal declares none, and one that does is refused
/// (`REQ-ORD-33`, item `shared-movement-reading`, `T-020-39`).
// verifies: REQ-ORD-33
#[test]
fn deposit_tuples_payouts_are_read_as_per_order_where_undeclared() {
    let tuples = reserve_tuples("advertisement-reserve-starting-routes-on-automatic-deposits");
    let deposit = tuples
        .iter()
        .find(|t| t.direction() == Some(provider_role::ReserveDirection::Deposit))
        .expect("a deposit tuple");
    assert_eq!(deposit.payouts, None);
    assert_eq!(deposit.payouts(), provider_role::Payouts::PerOrder);
    // Undeclared, it stays undeclared on the wire.
    let value = fixture(
        "valid",
        "advertisement-reserve-starting-routes-on-automatic-deposits",
    );
    assert!(
        value["statement"]["offers"]["reserve"]["tuples"][1]
            .get("payouts")
            .is_none()
    );
    assert_eq!(
        through_rust("advertisement", &value).unwrap(),
        value,
        "nothing added on the way through"
    );
    // A withdrawal tuple declaring payouts breaks the Rust validation, which the schema leaves to it.
    let name = "advertisement-withdrawal-tuple-declaring-payouts";
    let withdrawal = fixture("invalid", name);
    assert!(
        shape_errors("advertisement", &withdrawal).is_empty(),
        "{name}"
    );
    assert_eq!(
        rust_rules("advertisement", &withdrawal),
        Err(format!(
            "{:?}",
            vec![RuleViolation::PayoutsOnAWithdrawal { tuple: 0 }]
        ))
    );
    // A declaration of another kind than per order or batched: refused by both.
    assert_schema_rejects("advertisement-deposit-tuple-declaring-payouts-of-no-kind");
}

/// A reserve that pays several orders' deposits with one movement says so on its deposit tuple, `batched`, and its
/// advertisement is valid: it is routing's to drop a route ending there (`REQ-ORD-33`, `T-020-39`, `T-020-43`).
// verifies: REQ-ORD-33
#[test]
fn deposit_tuple_declaring_batched_payouts_is_valid() {
    let name = "advertisement-reserve-paying-out-deposits-in-batches";
    let value = fixture("valid", name);
    assert!(shape_errors("advertisement", &value).is_empty(), "{name}");
    assert_eq!(through_rust("advertisement", &value).unwrap(), value);
    assert_eq!(rust_rules("advertisement", &value), Ok(()));
    let tuples = reserve_tuples(name);
    let deposit = tuples
        .iter()
        .find(|t| t.direction() == Some(provider_role::ReserveDirection::Deposit))
        .expect("a deposit tuple");
    assert_eq!(deposit.payouts, Some(provider_role::Payouts::Batched));
    assert_eq!(deposit.payouts(), provider_role::Payouts::Batched);
    // Its withdrawal tuple declares nothing, and reads as per order.
    let withdrawal = tuples
        .iter()
        .find(|t| t.direction() == Some(provider_role::ReserveDirection::Withdrawal))
        .expect("a withdrawal tuple");
    assert_eq!(withdrawal.payouts(), provider_role::Payouts::PerOrder);
    assert_eq!(
        serde_json::to_value(provider_role::Payouts::Batched).unwrap(),
        "batched"
    );
}

/// A provider re-signs under 4.0.0 before 3.0.0's cutover: until then a reader holding 3.0.0 in force takes a
/// statement under it, a nested one included; one holding 4.0.0 alone, or reading a version it holds nowhere, refuses
/// it (finding 9 of `M3`'s milestone review, kept as `T-020-45` named it; the rule doesn't depend on which version is
/// current, so it names 4.0.0 as the current one itself, and the test below holds it for 5.0.0).
// verifies: REQ-PRT-1, REQ-PRT-4
#[test]
fn statement_under_provider_role_3_0_0_is_taken_under_4_0_0_only_while_3_0_0_is_in_force() {
    const CURRENT: &str = "4.0.0";
    let cutover = "2026-12-01T00:00:00Z";
    let before = "2026-11-30T23:59:59.999Z";
    let in_force = ProtocolVersions::only(CURRENT).with_older("3.0.0", cutover);
    for name in ["result-transfer-failed", "result-judgement-yes"] {
        let mut value = fixture("valid", name);
        value["protocol_version"] = "3.0.0".into();
        if let Some(nested) = value.pointer_mut("/statement/outcome/judgement") {
            nested["protocol_version"] = "3.0.0".into();
        }
        let statement: Statement<ResultBody> = serde_json::from_value(value).expect("deserialises");
        let here = statement.deployment.clone();
        assert_eq!(
            statement.check_context(&here, &in_force, before),
            Ok(()),
            "{name}"
        );
        assert!(
            matches!(
                statement.check_context(&here, &ProtocolVersions::only(CURRENT), before),
                Err(ContextMismatch::ProtocolVersion { .. })
            ),
            "{name}: 4.0.0 alone takes nothing under 3.0.0"
        );
        let other = ProtocolVersions::only(CURRENT).with_older("3.1.0", cutover);
        assert!(
            matches!(
                statement.check_context(&here, &other, before),
                Err(ContextMismatch::ProtocolVersion { .. })
            ),
            "{name}: a version in force is named exactly"
        );
    }
    // The current version is never an older one, and a version named twice keeps its first cutover.
    let twice = in_force
        .clone()
        .with_older(CURRENT, cutover)
        .with_older("3.0.0", "2027-01-01T00:00:00Z");
    assert_eq!(twice, in_force);
}

/// A provider re-signs under 7.0.0 before 5.0.0's cutover: until then a reader holding 5.0.0 in force takes a
/// statement under it, a nested one included; one holding 7.0.0 alone, or reading a version it holds nowhere, refuses
/// it (finding 9 of `M3`'s milestone review, first written for 3.0.0 and 4.0.0; `T-031-09` moved it on with 5.0.0,
/// and 7.0.0 moves it on again, so an installed 5.0.0 module keeps working until the operator's cutover;
/// `REQ-PRT-1`'s exact binding kept).
// verifies: REQ-PRT-1, REQ-PRT-4
#[test]
fn statement_under_provider_role_5_0_0_is_taken_under_7_0_0_only_while_5_0_0_is_in_force() {
    assert_eq!(provider_role::VERSION, "7.0.0");
    let cutover = "2026-12-01T00:00:00Z";
    let before = "2026-11-30T23:59:59.999Z";
    let in_force = ProtocolVersions::only(provider_role::VERSION).with_older("5.0.0", cutover);
    for name in ["result-transfer-failed", "result-judgement-yes"] {
        let mut value = fixture("valid", name);
        value["protocol_version"] = "5.0.0".into();
        if let Some(nested) = value.pointer_mut("/statement/outcome/judgement") {
            nested["protocol_version"] = "5.0.0".into();
        }
        let statement: Statement<ResultBody> = serde_json::from_value(value).expect("deserialises");
        let here = statement.deployment.clone();
        assert_eq!(
            statement.check_context(&here, &in_force, before),
            Ok(()),
            "{name}"
        );
        assert!(
            matches!(
                statement.check_context(
                    &here,
                    &ProtocolVersions::only(provider_role::VERSION),
                    before
                ),
                Err(ContextMismatch::ProtocolVersion { .. })
            ),
            "{name}: 7.0.0 alone takes nothing under 5.0.0"
        );
        let other = ProtocolVersions::only(provider_role::VERSION).with_older("5.1.0", cutover);
        assert!(
            matches!(
                statement.check_context(&here, &other, before),
                Err(ContextMismatch::ProtocolVersion { .. })
            ),
            "{name}: a version in force is named exactly"
        );
    }
    // A nested statement under a version not in force voids its result, though the result's own is in force.
    let mut value = fixture("valid", "result-judgement-yes");
    value["protocol_version"] = provider_role::VERSION.into();
    value["statement"]["outcome"]["judgement"]["protocol_version"] = "2.0.1".into();
    let statement: Statement<ResultBody> = serde_json::from_value(value).expect("deserialises");
    assert!(matches!(
        statement.check_context(&statement.deployment, &in_force, before),
        Err(ContextMismatch::ProtocolVersion { .. })
    ));
    // The current version is never an older one, and a version named twice keeps its first cutover.
    let twice = in_force
        .clone()
        .with_older(provider_role::VERSION, cutover)
        .with_older("5.0.0", "2027-01-01T00:00:00Z");
    assert_eq!(twice, in_force);
}

/// From an older version's cutover date on, a statement under it is void (a holdout, `THR-64`); the current version is
/// never past a cutover, and a time that can't be ordered voids the older version's statement.
// verifies: REQ-PRT-4
#[test]
fn statement_under_a_version_past_its_cutover_date_is_void() {
    let cutover = "2026-12-01T00:00:00Z";
    let in_force = ProtocolVersions::only(provider_role::VERSION).with_older("3.0.0", cutover);
    let mut value = fixture("valid", "result-transfer-failed");
    value["protocol_version"] = "3.0.0".into();
    let old: Statement<ResultBody> = serde_json::from_value(value).expect("deserialises");
    let here = old.deployment.clone();
    for at in [
        cutover,
        "2026-12-01T00:00:00.000000001Z",
        "2027-01-01T00:00:00Z",
        "soon",
        "2026-12-01T00:00:00+05:00",
    ] {
        assert_eq!(
            old.check_context(&here, &in_force, at),
            Err(ContextMismatch::PastCutover {
                version: "3.0.0".to_owned(),
                cutover: cutover.to_owned(),
            }),
            "at {at}"
        );
    }
    let mut value = fixture("valid", "result-transfer-failed");
    value["protocol_version"] = provider_role::VERSION.into();
    let current: Statement<ResultBody> = serde_json::from_value(value).expect("deserialises");
    assert_eq!(
        current.check_context(&here, &in_force, "2027-01-01T00:00:00Z"),
        Ok(())
    );
    assert_eq!(in_force.current(), provider_role::VERSION);
    assert_eq!(in_force.older().len(), 1);
}

/// An arrival notice may name where its automatic deposit goes, as the reserve set it from its customer's parameters,
/// and who set them for whom (finding 5 of `M3`'s milestone review); a destination that doesn't say who set it is
/// refused, and two notices naming different destinations aren't one credit's.
// verifies: REQ-ORD-13
#[test]
fn arrival_notice_naming_its_destination_and_who_set_it_is_valid() {
    let name = "arrival-notice-naming-its-automatic-deposits-destination";
    let value = fixture("valid", name);
    assert_eq!(
        shape_errors("arrival-notice", &value),
        Vec::<(String, String)>::new()
    );
    let notice: Statement<ArrivalNotice> = serde_json::from_value(value).expect("deserialises");
    let Some(DepositDestination {
        reserve,
        account,
        set_by,
        set_for,
        ..
    }) = &notice.statement.destination
    else {
        panic!("{name} names its destination");
    };
    assert_eq!(reserve, &notice.maker);
    assert_eq!(set_for, &notice.statement.holder);
    assert_ne!(
        set_by, set_for,
        "an agent set the parameters for the holder"
    );
    assert_ne!(account, &notice.statement.account);
    assert_schema_rejects("arrival-notice-naming-a-destination-without-who-set-it");
    // A notice naming none is a 3.x notice, read the same.
    let plain: Statement<ArrivalNotice> =
        serde_json::from_value(fixture("valid", "arrival-notice-of-a-credit"))
            .expect("deserialises");
    assert_eq!(plain.statement.destination, None);
    let mut other = notice.clone();
    if let Some(destination) = &mut other.statement.destination {
        destination.account = "acct-other".to_owned();
    }
    assert!(!notice.statement.same_figures(&other.statement));
    assert_eq!(
        provider_role::check_one_credit(&notice, &other),
        Err(CreditRestated::OtherFigures)
    );
}

/// A status question is an operation of its own, asked under a transaction of its own and naming the one asked about;
/// its answer carries the provider's own result for that transaction whole, or says it isn't known (finding 4 of `M3`'s
/// milestone review, `T-020-47`, `T-013-11`).
// verifies: REQ-ORD-1
#[test]
fn status_question_is_answered_by_the_providers_own_result_for_the_transaction_asked_about() {
    let answered: AnsweredStatusQuery = serde_json::from_value(fixture(
        "valid",
        "answered-status-query-by-the-providers-result",
    ))
    .expect("deserialises");
    let Operation::StatusQuery(StatusQuery {
        transaction, about, ..
    }) = &answered.question.statement
    else {
        panic!("a status question");
    };
    assert_ne!(transaction, about, "asked under its own transaction");
    assert_eq!(answered.check(), Ok(()));
    let ResultBody::StatusQuery(answer) = &answered.answer.statement else {
        panic!("a status answer");
    };
    let StatusOutcome::Answered(carried) = &answer.outcome else {
        panic!("answered");
    };
    assert_eq!(carried.result.statement.transaction(), Some(about.as_str()));
    assert_eq!(carried.result.maker, answered.answer.maker);
    assert_eq!(
        rutent_contracts::module_interface::OperationKind::of(&answered.question.statement),
        rutent_contracts::module_interface::OperationKind::StatusQuery
    );
    for (name, rule) in rust_rule_fixtures() {
        if name.starts_with("answered-status-query-")
            || name == "result-status-query-carrying-another-makers-result"
        {
            assert_rule_rejects(name, &rule);
        }
    }
}

/// An answer to a hand-on start question as the reserve gave it, and the question it answers.
fn answered_hand_on_start(name: &str) -> AnsweredHandOnStart {
    serde_json::from_value(fixture("valid", name)).expect("deserialises")
}

/// The reserve's record inside an answer to a hand-on start question, for a test to change.
fn started_record(answer: &mut Statement<ResultBody>) -> &mut Statement<ReserveRecord> {
    let ResultBody::HandOnStart(result) = &mut answer.statement else {
        panic!("a hand-on start answer");
    };
    let provider_role::HandOnStartOutcome::Started(started) = &mut result.outcome else {
        panic!("a started answer");
    };
    &mut started.record
}

/// What `check_hand_on_start_answer` finds in the answer once `change` has been made to it.
fn hand_on_start_findings(
    name: &str,
    change: impl FnOnce(&mut AnsweredHandOnStart),
) -> Result<(), Vec<HandOnStartMismatch>> {
    let mut answered = answered_hand_on_start(name);
    change(&mut answered);
    provider_role::check_hand_on_start_answer(&answered.question, &answered.answer)
}

/// A reserve's answer to a hand-on start question holds only where it is the reserve asked's own, under the question's
/// transaction, with a record of that reserve, in the answer's own context, that repeats every field of the question and
/// carries a reference of the reserve's own. Each way it fails is one mismatch (`REQ-ORD-16`, `REQ-ORD-40`, design note
/// 8.4.1, F6). Red first: each case below is the one mismatch it names and no other.
// verifies: REQ-ORD-16, REQ-ORD-40
#[test]
fn hand_on_start_answer_is_held_to_the_question_by_exactly_the_listed_mismatches() {
    for name in [
        "answered-hand-on-start-by-the-reserves-record",
        "answered-hand-on-start-at-a-reserve-owned-public-node",
        "answered-hand-on-start-refused-as-not-held",
    ] {
        assert_eq!(hand_on_start_findings(name, |_| {}), Ok(()), "{name}");
    }
    let base = "answered-hand-on-start-by-the-reserves-record";
    let one = |v| Err(vec![v]);
    // NotAHandOnStart: the question, or the answer, is of another kind.
    assert_eq!(
        hand_on_start_findings(base, |a| {
            a.question = serde_json::from_value(fixture("valid", "operation-holding-balance"))
                .expect("deserialises");
        }),
        one(HandOnStartMismatch::NotAHandOnStart)
    );
    // OfAnotherReserve: the outer answer's maker is not the provider asked.
    assert_eq!(
        hand_on_start_findings(base, |a| a.answer.maker = "reserve-eu-bank".to_owned()),
        one(HandOnStartMismatch::OfAnotherReserve)
    );
    // RecordOfAnotherProvider: another provider's record inside the reserve's answer (F6).
    assert_eq!(
        hand_on_start_findings(base, |a| started_record(&mut a.answer).maker =
            "reserve-eu-bank".to_owned()),
        one(HandOnStartMismatch::RecordOfAnotherProvider)
    );
    // RecordOutOfContext: another deployment, another protocol version, or another shape than the answer's (F6).
    assert_eq!(
        hand_on_start_findings(base, |a| started_record(&mut a.answer).deployment.name =
            "another-deployment".to_owned()),
        one(HandOnStartMismatch::RecordOutOfContext)
    );
    assert_eq!(
        hand_on_start_findings(base, |a| started_record(&mut a.answer).protocol_version =
            "2.0.0".to_owned()),
        one(HandOnStartMismatch::RecordOutOfContext)
    );
    assert_eq!(
        hand_on_start_findings(base, |a| started_record(&mut a.answer).shape =
            provider_role::HOLD_SHAPE.to_owned()),
        one(HandOnStartMismatch::RecordOutOfContext)
    );
    // AnswersAnotherQuestion: the answer's transaction, or the record's, is not the question's.
    assert_eq!(
        hand_on_start_findings(base, |a| {
            let ResultBody::HandOnStart(r) = &mut a.answer.statement else {
                panic!("an answer");
            };
            r.transaction = "tx-start-2".to_owned();
        }),
        one(HandOnStartMismatch::AnswersAnotherQuestion)
    );
    assert_eq!(
        hand_on_start_findings(base, |a| started_record(&mut a.answer)
            .statement
            .transaction = "tx-start-2".to_owned()),
        one(HandOnStartMismatch::AnswersAnotherQuestion)
    );
    // RecordsAnotherStart: any one field of the record is not the question's.
    for field in [
        "provider",
        "node",
        "asset",
        "amount",
        "from_order",
        "into",
        "to_order",
        "account",
    ] {
        assert_eq!(
            hand_on_start_findings(base, |a| {
                let record = &mut started_record(&mut a.answer).statement;
                let other = "another-value".to_owned();
                match field {
                    "provider" => record.provider = other,
                    "node" => record.node = other,
                    "asset" => record.asset = other,
                    "amount" => record.amount = "1".to_owned(),
                    "from_order" => record.from_order = other,
                    "into" => record.into = other,
                    "to_order" => record.to_order = other,
                    _ => record.account = Some(other),
                }
            }),
            one(HandOnStartMismatch::RecordsAnotherStart),
            "{field}"
        );
    }
    // NoReference: the reserve gave no reference of its own.
    assert_eq!(
        hand_on_start_findings(base, |a| started_record(&mut a.answer)
            .statement
            .reference = String::new()),
        one(HandOnStartMismatch::NoReference)
    );
    // A refusal carries no record to check: only the maker and the transaction are held.
    assert_eq!(
        hand_on_start_findings("answered-hand-on-start-refused-as-not-held", |a| a
            .answer
            .maker =
            "reserve-eu-bank".to_owned()),
        one(HandOnStartMismatch::OfAnotherReserve)
    );
    for (name, rule) in rust_rule_fixtures() {
        if name.starts_with("answered-hand-on-start-") {
            assert_rule_rejects(name, &rule);
        }
    }
}

/// The hand-on start question is an operation of its own: it reads as its Rust type with the optional account, is a
/// kind a module's `handles` may list, and is never a dry run (`REQ-ORD-16`).
// verifies: REQ-ORD-16
#[test]
fn hand_on_start_is_an_operation_of_its_own_with_an_optional_account() {
    for (name, account) in [
        ("operation-hand-on-start", None),
        (
            "operation-hand-on-start-at-a-reserve-owned-public-node",
            Some("0x00000000000000000000000000000000000000a1"),
        ),
    ] {
        let question: Statement<Operation> =
            serde_json::from_value(fixture("valid", name)).expect("deserialises");
        let Operation::HandOnStart(asked) = &question.statement else {
            panic!("{name} isn't a hand-on start");
        };
        assert_eq!(asked.account.as_deref(), account, "{name}");
        assert_eq!(
            rutent_contracts::module_interface::OperationKind::of(&question.statement),
            rutent_contracts::module_interface::OperationKind::HandOnStart
        );
    }
}

/// The question of a private node's record is an operation of its own, asked under a transaction of its own and naming the
/// node; its answer carries the provider's own record of that node whole, or says it holds none (`REQ-ORD-41`,
/// `T-020-58`). An answer to another question, transaction, node or provider is no record of the node asked about.
// verifies: REQ-ORD-41
#[test]
fn private_node_record_is_answered_by_the_providers_own_record_of_the_node_asked_about() {
    let answered: AnsweredInnerSegmentsQuery = serde_json::from_value(fixture(
        "valid",
        "answered-inner-segments-query-by-the-providers-record",
    ))
    .expect("deserialises");
    let (
        Operation::InnerSegmentsQuery(InnerSegmentsQuery { node, .. }),
        ResultBody::InnerSegmentsQuery(answer),
    ) = (&answered.question.statement, &answered.answer.statement)
    else {
        panic!("a question of a node's record and its answer");
    };
    assert_eq!(answered.check(), Ok(()));
    let InnerSegmentsOutcome::Answered(carried) = &answer.outcome else {
        panic!("answered");
    };
    assert_eq!(&carried.record.statement.node, node);
    assert_eq!(carried.record.maker, answered.answer.maker);
    assert_eq!(
        answered.answer.statement.transaction(),
        Some(match &answered.question.statement {
            Operation::InnerSegmentsQuery(q) => q.transaction.as_str(),
            _ => unreachable!(),
        })
    );
    assert_eq!(
        rutent_contracts::module_interface::OperationKind::of(&answered.question.statement),
        rutent_contracts::module_interface::OperationKind::InnerSegmentsQuery
    );
    let not_known: AnsweredInnerSegmentsQuery =
        serde_json::from_value(fixture("valid", "answered-inner-segments-query-not-known"))
            .expect("deserialises");
    assert_eq!(not_known.check(), Ok(()));
    // A record whose maker isn't the one that answers is refused here as well as by the context check, which reads it
    // first where a reader runs both.
    let mut other = answered.answer.clone();
    if let ResultBody::InnerSegmentsQuery(a) = &mut other.statement
        && let InnerSegmentsOutcome::Answered(c) = &mut a.outcome
    {
        c.record.maker = "other-co".to_owned();
    }
    assert_eq!(
        provider_role::check_inner_segments_answer(&answered.question.statement, &other),
        Err(vec![InnerSegmentsMismatch::RecordOfAnotherMaker])
    );
    // A question about nothing, or twice about one transaction, is none Rust holds an answer to, as the schemas hold.
    for about in [vec![], vec!["tx-p1-s2".to_owned(), "tx-p1-s2".to_owned()]] {
        let mut asked = answered.question.statement.clone();
        if let Operation::InnerSegmentsQuery(q) = &mut asked {
            q.about = about;
        }
        let Err(found) = provider_role::check_inner_segments_answer(&asked, &answered.answer)
        else {
            panic!(
                "an answer to a question that asks about no transaction, or one twice, was held"
            );
        };
        assert!(
            found.contains(&InnerSegmentsMismatch::AboutNotAList),
            "{found:?}"
        );
    }
    for (name, rule) in rust_rule_fixtures() {
        if name.starts_with("answered-inner-segments-query-")
            || name == "result-inner-segments-query-carrying-another-makers-record"
        {
            assert_rule_rejects(name, &rule);
        }
    }
    for name in [
        "operation-inner-segments-query-without-the-node-asked-about",
        "operation-inner-segments-query-without-the-transactions-asked-about",
        "result-inner-segments-query-without-the-node-asked-about",
    ] {
        assert_schema_rejects(name);
    }
}

/// A hold request is an operation of its own; the reserve's answer carries its own signed hold of exactly the record,
/// candidate and order asked, valid no later than asked (finding 4 of `M3`'s milestone review, `T-020-47`).
// verifies: REQ-QTE-15
#[test]
fn hold_request_is_answered_by_the_reserves_own_hold_of_what_was_asked() {
    let answered: AnsweredHold =
        serde_json::from_value(fixture("valid", "answered-hold-by-the-reserves-hold"))
            .expect("deserialises");
    assert_eq!(answered.check(), Ok(()));
    let (Operation::Hold(HoldRequest { transaction, .. }), ResultBody::Hold(answer)) =
        (&answered.request.statement, &answered.answer.statement)
    else {
        panic!("a hold request and its answer");
    };
    let HoldOutcome::Held(held) = &answer.outcome else {
        panic!("held");
    };
    assert_eq!(&held.hold.statement.transaction, transaction);
    assert_eq!(held.hold.maker, answered.answer.maker);
    // An earlier validity than asked is within it.
    let mut earlier = answered.answer.clone();
    if let ResultBody::Hold(answer) = &mut earlier.statement
        && let HoldOutcome::Held(held) = &mut answer.outcome
    {
        held.hold.statement.valid_until = "2026-11-06T15:01:00Z".to_owned();
    }
    assert_eq!(
        provider_role::check_hold_answer(&answered.request, &earlier),
        Ok(())
    );
    // A request and an answer of another kind are no hold and its answer.
    assert_eq!(
        provider_role::check_hold_answer(
            &serde_json::from_value(fixture("valid", "operation-status-query")).unwrap(),
            &earlier
        ),
        Err(vec![HoldMismatch::NotAHoldRequest])
    );
    for (name, rule) in rust_rule_fixtures() {
        if name.starts_with("answered-hold-")
            || name == "result-hold-carrying-another-reserves-hold"
        {
            assert_rule_rejects(name, &rule);
        }
    }
}

/// A dry-run answer may hand back its provider's signed terms, made by the result's own maker, so a reader keeps terms stated
/// before a later segment starts (finding 4 of `M3`'s milestone review, `T-020-47`).
// verifies: REQ-QTE-6
#[test]
fn terms_handed_back_with_a_result_are_its_makers_own() {
    let result: Statement<ResultBody> =
        serde_json::from_value(fixture("valid", "result-withdrawal-handing-back-its-terms"))
            .expect("deserialises");
    let terms = result.statement.terms().expect("it hands back terms");
    assert_eq!(terms.maker, result.maker);
    assert_eq!(provider_role::check_terms(terms), Ok(()));
    let plain: Statement<ResultBody> =
        serde_json::from_value(fixture("valid", "result-withdrawal-succeeded"))
            .expect("deserialises");
    assert!(plain.statement.terms().is_none());
    assert_rule_rejects(
        "result-withdrawal-handing-back-another-makers-terms",
        "NestedMaker",
    );
}

/// A version is judged at the time the reader takes a statement, never the maker's own `made_at` (the review of
/// `1bb5f4cb`, low 4): a holdout's statement dated before the cutover but received after it is void, so no provider
/// can date its way back past a cutover (`THR-64`).
// verifies: REQ-PRT-4, THR-64
#[test]
fn statement_dated_before_its_cutover_but_received_after_it_is_void() {
    let cutover = "2026-12-01T00:00:00Z";
    let in_force = ProtocolVersions::only(provider_role::VERSION).with_older("3.0.0", cutover);
    let mut value = fixture("valid", "result-transfer-failed");
    value["protocol_version"] = "3.0.0".into();
    value["made_at"] = "2026-11-30T23:00:00Z".into();
    let holdout: Statement<ResultBody> = serde_json::from_value(value).expect("deserialises");
    let received = "2026-12-01T00:00:01Z";
    assert_eq!(
        holdout.check_context(&holdout.deployment, &in_force, received),
        Err(ContextMismatch::PastCutover {
            version: "3.0.0".to_owned(),
            cutover: cutover.to_owned(),
        })
    );
    // Judged at its own `made_at`, the same statement would pass: why no reader may pass it.
    assert_eq!(
        holdout.check_context(&holdout.deployment, &in_force, &holdout.made_at),
        Ok(())
    );
}

/// A reserve declaration admits the optional fields a later version adds, so an older reader ignores them as the entry
/// that adds one says (`REQ-PRT-2`, the milestone reviewer's Low of 2026-11-26): the schema admits an unknown field
/// beside the three declared, and the Rust type reads the declaration without it. The contract guard holds a changelog
/// entry that says a party may ignore a field to the older schema's own text (`tools/contract-guard`).
// verifies: REQ-PRT-2
#[test]
fn reserve_declaration_admits_a_field_a_later_version_adds() {
    let mut value = fixture("valid", "advertisement-reserve-answering-hold-requests");
    let declaration = value
        .pointer_mut("/statement/offers/reserve/declaration")
        .expect("the fixture's reserve declares");
    declaration["a_later_versions_optional_field"] = true.into();
    assert_eq!(shape_errors("advertisement", &value), Vec::new());
    let statement: Statement<Advertisement> =
        serde_json::from_value(value).expect("an older reader ignores the field");
    assert!(
        statement
            .statement
            .offers
            .reserve
            .as_ref()
            .is_some_and(|reserve| reserve.declaration.answers_hold_requests())
    );
}

/// A reserve declares the public nodes' holding accounts it owns (the optional `holding_accounts`, provider-role 5.0.0):
/// read back unchanged, and absent in a declaration that makes none. An older reader's declaration without the field
/// still reads (`REQ-CAT-6`, `REQ-PRT-2`).
// verifies: REQ-CAT-6, REQ-PRT-2
#[test]
fn reserve_declaration_reads_the_holding_accounts_it_declares() {
    let declared: Statement<Advertisement> = serde_json::from_value(fixture(
        "valid",
        "advertisement-reserve-declaring-its-holding-accounts",
    ))
    .expect("deserialises");
    let accounts = declared
        .statement
        .offers
        .reserve
        .as_ref()
        .and_then(|reserve| reserve.declaration.holding_accounts.as_ref())
        .expect("the declaration lists its accounts");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].node, "polygon");
    assert_eq!(accounts[0].asset, "USDC");

    let silent: Statement<Advertisement> = serde_json::from_value(fixture(
        "valid",
        "advertisement-reserve-answering-hold-requests",
    ))
    .expect("deserialises");
    assert_eq!(
        silent
            .statement
            .offers
            .reserve
            .as_ref()
            .expect("a reserve")
            .declaration
            .holding_accounts,
        None
    );
}

/// A succeeded movement's settlement names the on-chain transaction at its public end (provider-role 5.0.0,
/// `T-031-09`): typed, its hash in the one canonical spelling and its log position among its transaction's own logs,
/// read back unchanged; a settlement that moved nothing on a public network names none. The hash in another spelling is
/// refused by the schema, and `PublicTransaction::is_canonical` holds it in Rust.
// verifies: REQ-ORD-1, DEC-13
#[test]
fn succeeded_movement_names_its_on_chain_transaction() {
    let named: Statement<ResultBody> = serde_json::from_value(fixture(
        "valid",
        "result-deposit-naming-its-public-transaction",
    ))
    .expect("deserialises");
    let ResultBody::Deposit(deposit) = &named.statement else {
        panic!("a deposit");
    };
    let provider_role::ReserveMovementOutcome::Succeeded(settled) = &deposit.outcome else {
        panic!("succeeded");
    };
    let public = settled
        .public_transaction
        .as_ref()
        .expect("its public transaction");
    assert_eq!(
        public.hash,
        "0x9f3c2a7b4e1d0c5f8a6b3e2d1c0f9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b3a29"
    );
    assert_eq!(public.log_position, Some(0));
    assert!(public.is_canonical());
    assert_eq!(
        serde_json::to_value(&named).unwrap(),
        fixture("valid", "result-deposit-naming-its-public-transaction")
    );
    let mut upper = public.clone();
    upper.hash = upper.hash.to_uppercase().replacen("0X", "0x", 1);
    assert!(!upper.is_canonical());

    let plain: Statement<ResultBody> =
        serde_json::from_value(fixture("valid", "result-withdrawal-succeeded"))
            .expect("deserialises");
    let ResultBody::Withdrawal(withdrawal) = &plain.statement else {
        panic!("a withdrawal");
    };
    let provider_role::ReserveMovementOutcome::Succeeded(settled) = &withdrawal.outcome else {
        panic!("succeeded");
    };
    assert_eq!(settled.public_transaction, None);
}

/// The valid fixtures whose withdrawal carries a payer instruction (5.0.0), with the kind each carries.
const WITH_A_PAYER_INSTRUCTION: [(&str, PayerInstructionKind); 3] = [
    (
        "result-withdrawal-dry-run-accepted-with-a-payer-instruction",
        PayerInstructionKind::Qr,
    ),
    (
        "result-withdrawal-waiting-on-the-payer-with-a-payer-instruction",
        PayerInstructionKind::Key,
    ),
    (
        "result-withdrawal-succeeded-after-the-payer-quoted-a-reference",
        PayerInstructionKind::Reference,
    ),
];

/// A withdrawal's dry-run answer and its result each carry the payer instruction the module created for the order,
/// read through the Rust types unchanged and passing the contract's checks; and the instruction is inside what its
/// maker signs: the signing input holds its value, and a value changed in transit gives another signing input, so the
/// maker's signature over the first no longer verifies (5.0.0).
// verifies: REQ-PRT-1, REQ-CAT-14, REQ-ORD-40
#[test]
fn a_withdrawals_payer_instruction_reads_back_unchanged_and_is_covered_by_its_signature() {
    for (name, kind) in WITH_A_PAYER_INSTRUCTION {
        let value = fixture("valid", name);
        let result: Statement<ResultBody> = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            provider_role::check_payer_instruction(&result),
            Ok(()),
            "{name}"
        );
        let instruction = result
            .statement
            .payer_instruction()
            .unwrap_or_else(|| panic!("{name} carries no payer instruction"));
        assert_eq!(instruction.kind, kind, "{name}");
        let as_written = value["statement"]
            .get("payer_instruction")
            .or_else(|| value["statement"]["outcome"].get("payer_instruction"))
            .unwrap();
        assert_eq!(
            &serde_json::to_value(instruction).unwrap(),
            as_written,
            "{name}: the instruction reads back as written"
        );
        assert_eq!(serde_json::to_value(&result).unwrap(), value, "{name}");

        let signed = serde_json::to_vec(&value).unwrap();
        let input = provider_role::signing_input(&signed).unwrap();
        let text = String::from_utf8(input.clone()).unwrap();
        assert!(
            text.contains(&format!("\"value\":\"{}\"", instruction.value)),
            "{name}: the signing input holds the instruction's value"
        );
        let mut swapped = value.clone();
        let target = if swapped["statement"].get("payer_instruction").is_some() {
            &mut swapped["statement"]["payer_instruction"]["value"]
        } else {
            &mut swapped["statement"]["outcome"]["payer_instruction"]["value"]
        };
        *target = "made-up-key-of-someone-else".into();
        let swapped_input =
            provider_role::signing_input(&serde_json::to_vec(&swapped).unwrap()).unwrap();
        assert_ne!(
            swapped_input, input,
            "{name}: a swapped value is outside what the maker signed"
        );
    }
}

/// Absent, a payer instruction means what it meant before 5.0.0: every existing result fixture reads as before, carries
/// none, and passes the check.
// verifies: REQ-PRT-2, REQ-ORD-1
#[test]
fn a_result_without_a_payer_instruction_reads_and_checks_as_before() {
    let mut seen = 0;
    for (name, value) in fixtures("valid") {
        if shape_of(&name) != "result" || WITH_A_PAYER_INSTRUCTION.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let result: Statement<ResultBody> = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(result.statement.payer_instruction(), None, "{name}");
        assert_eq!(
            provider_role::check_payer_instruction(&result),
            Ok(()),
            "{name}"
        );
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("payer_instruction"),
            "{name} gains no payer instruction through the Rust types"
        );
        seen += 1;
    }
    assert!(seen > 20, "only {seen} result fixtures");
}

/// Each payer-instruction rule the schema states and the Rust types can't is held by `check_payer_instruction` too,
/// with its own finding; a kind of no known name and a field beyond the three (a payee's account) are refused by the
/// types themselves (5.0.0).
// verifies: REQ-PRT-1, REQ-CPL-11
#[test]
fn a_payer_instruction_breaking_a_rule_is_refused_in_both_layers() {
    let findings = |name: &str| {
        let result: Statement<ResultBody> =
            serde_json::from_value(fixture("invalid", name)).unwrap();
        provider_role::check_payer_instruction(&result)
    };
    for (name, finding) in [
        (
            "result-withdrawal-payer-instruction-with-an-empty-value",
            PayerInstructionMismatch::EmptyValue,
        ),
        (
            "result-withdrawal-payer-instruction-with-a-value-over-1024-characters",
            PayerInstructionMismatch::ValueTooLong,
        ),
        (
            "result-withdrawal-payer-instruction-valid-until-a-time-outside-utc",
            PayerInstructionMismatch::MalformedValidUntil,
        ),
        (
            "result-withdrawal-payer-instruction-valid-until-before-it-was-made",
            PayerInstructionMismatch::ValidUntilBeforeMadeAt,
        ),
        (
            "result-withdrawal-refused-carrying-a-payer-instruction",
            PayerInstructionMismatch::BesideARefusal,
        ),
        (
            "result-withdrawal-dry-run-carrying-its-payer-instruction-beside-its-answer",
            PayerInstructionMismatch::BesideADryRunAnswer,
        ),
    ] {
        assert_eq!(findings(name), Err(vec![finding]), "{name}");
    }
    // The bound is the schema's, counted the same way: in characters, not bytes.
    let mut at_the_bound: Statement<ResultBody> = serde_json::from_value(fixture(
        "valid",
        "result-withdrawal-waiting-on-the-payer-with-a-payer-instruction",
    ))
    .unwrap();
    let ResultBody::Withdrawal(r) = &mut at_the_bound.statement else {
        panic!("a withdrawal");
    };
    r.payer_instruction.as_mut().unwrap().value = "\u{e9}".repeat(PAYER_INSTRUCTION_VALUE_MAX);
    assert_eq!(
        provider_role::check_payer_instruction(&at_the_bound),
        Ok(())
    );
    let instance = serde_json::to_value(&at_the_bound).unwrap();
    assert!(shape_errors("result", &instance).is_empty());
    // Valid until the moment it was made is not before it.
    set_valid_until(&mut at_the_bound, "2026-11-06T15:04:05.000Z");
    assert_eq!(
        provider_role::check_payer_instruction(&at_the_bound),
        Ok(())
    );
    for name in [
        "result-withdrawal-payer-instruction-of-an-unknown-kind",
        "result-withdrawal-payer-instruction-naming-the-payees-account",
    ] {
        assert!(
            serde_json::from_value::<PayerInstruction>(
                fixture("invalid", name)["statement"]["payer_instruction"].clone()
            )
            .is_err(),
            "{name}"
        );
    }
}

fn set_valid_until(result: &mut Statement<ResultBody>, at: &str) {
    if let ResultBody::Withdrawal(r) = &mut result.statement {
        r.payer_instruction.as_mut().unwrap().valid_until = at.to_owned();
    }
}

/// A payer instruction is a withdrawal's alone (5.0.0). A deposit shares a withdrawal's types, so its result admits the
/// field in Rust and `check_payer_instruction` refuses it, at the result's top and in a dry run's answer, as the schema
/// does. Every other result's object is closed, so the structure refuses it there: on each valid result fixture of
/// another kind, a payer instruction added at the statement's top is refused by the schema and by the Rust types. A
/// status answer's carried withdrawal result is held against its own time made.
// verifies: REQ-ORD-40, REQ-CAT-9
#[test]
fn a_payer_instruction_is_taken_on_a_withdrawals_statement_alone() {
    for name in [
        "result-deposit-carrying-a-payer-instruction",
        "result-deposit-dry-run-carrying-a-payer-instruction",
    ] {
        let result: Statement<ResultBody> =
            serde_json::from_value(fixture("invalid", name)).unwrap();
        assert_eq!(
            provider_role::check_payer_instruction(&result),
            Err(vec![PayerInstructionMismatch::NotAWithdrawal]),
            "{name}"
        );
        assert_eq!(result.statement.payer_instruction(), None, "{name}");
    }
    let instruction = fixture(
        "valid",
        "result-withdrawal-waiting-on-the-payer-with-a-payer-instruction",
    )["statement"]["payer_instruction"]
        .clone();
    let mut others = 0;
    for (name, value) in fixtures("valid") {
        if shape_of(&name) != "result"
            || matches!(
                value["statement"]["kind"].as_str(),
                Some("withdrawal" | "deposit")
            )
        {
            continue;
        }
        let mut carrying = value.clone();
        carrying["statement"]["payer_instruction"] = instruction.clone();
        assert!(
            !shape_errors("result", &carrying).is_empty(),
            "{name} with a payer instruction passes the schema"
        );
        assert!(
            serde_json::from_value::<Statement<ResultBody>>(carrying).is_err(),
            "{name} with a payer instruction reads into the Rust types"
        );
        others += 1;
    }
    assert!(others > 10, "only {others} results of other kinds");

    // A status answer carrying a withdrawal's result whose instruction lapsed before it was made.
    let mut answered: Statement<ResultBody> = serde_json::from_value(
        fixture("valid", "answered-status-query-by-the-providers-result")["answer"].clone(),
    )
    .unwrap();
    let ResultBody::StatusQuery(status) = &mut answered.statement else {
        panic!("a status answer");
    };
    let StatusOutcome::Answered(carried) = &mut status.outcome else {
        panic!("answered");
    };
    let mut lapsed: PayerInstruction = serde_json::from_value(instruction).unwrap();
    lapsed.valid_until = "2000-01-01T00:00:00Z".to_owned();
    match &mut carried.result.statement {
        ResultBody::Withdrawal(r) | ResultBody::Deposit(r) => r.payer_instruction = Some(lapsed),
        other => panic!("the fixture carries a {other:?}"),
    }
    assert_eq!(
        provider_role::check_payer_instruction(&answered),
        Err(vec![PayerInstructionMismatch::ValidUntilBeforeMadeAt])
    );
}

/// A status answer that carries a withdrawal's result whole names that result's payer instruction as its own: the
/// reserve's answer to Core's status question hands the payer the instruction its result still carries (5.0.0). An
/// answer that knows nothing names none.
// verifies: REQ-ORD-1, REQ-ORD-40
#[test]
fn a_status_answer_names_the_payer_instruction_of_the_withdrawal_it_carries() {
    let instruction: PayerInstruction = serde_json::from_value(
        fixture(
            "valid",
            "result-withdrawal-waiting-on-the-payer-with-a-payer-instruction",
        )["statement"]["payer_instruction"]
            .clone(),
    )
    .unwrap();
    let mut answered: Statement<ResultBody> = serde_json::from_value(
        fixture("valid", "answered-status-query-by-the-providers-result")["answer"].clone(),
    )
    .unwrap();
    assert_eq!(answered.statement.payer_instruction(), None);
    let ResultBody::StatusQuery(status) = &mut answered.statement else {
        panic!("a status answer");
    };
    let StatusOutcome::Answered(carried) = &mut status.outcome else {
        panic!("answered");
    };
    match &mut carried.result.statement {
        ResultBody::Withdrawal(r) => r.payer_instruction = Some(instruction.clone()),
        other => panic!("the fixture carries a {other:?}"),
    }
    assert_eq!(answered.statement.payer_instruction(), Some(&instruction));
    let not_known: Statement<ResultBody> =
        serde_json::from_value(fixture("valid", "result-status-query-not-known")).unwrap();
    assert_eq!(not_known.statement.payer_instruction(), None);
}

/// A payer instruction holds up to its `valid_until`, at the platform's own time: at that very second and before, and
/// no longer one second after. A time that isn't RFC 3339 UTC, on either side, holds nothing (5.0.0).
// verifies: REQ-ORD-40, REQ-CPL-11
#[test]
fn a_payer_instruction_holds_until_its_valid_until_and_not_after() {
    let instruction = PayerInstruction {
        kind: PayerInstructionKind::Reference,
        value: "made-up-reference-0001".to_owned(),
        valid_until: "2026-11-06T16:04:05Z".to_owned(),
    };
    assert!(instruction.holds_at("2026-11-06T15:04:05Z"));
    assert!(instruction.holds_at("2026-11-06T16:04:05Z"));
    assert!(!instruction.holds_at("2026-11-06T16:04:06Z"));
    assert!(!instruction.holds_at("2026-11-06 16:00:00"));
    let mut malformed = instruction.clone();
    malformed.valid_until = "tomorrow".to_owned();
    assert!(!malformed.holds_at("2026-11-06T15:04:05Z"));
}

/// A withdrawal is only against a confirmed pay-in of the same reserve, asset and amount (7.0.0): a claim that someone
/// paid, an unconfirmed pay-in, another amount or asset, another reserve's pay-in, one paid after its instructions
/// expired, and another pay-in than the one confirmed are each refused.
// verifies: REQ-ORD-46, REQ-ORD-45
#[test]
fn a_withdrawal_against_an_unconfirmed_pay_in_is_refused() {
    let funding = |v: FundingMismatch| format!("{:?}", vec![v]);
    assert_rule_rejects(
        "funded-withdrawal-against-an-unconfirmed-pay-in",
        &funding(FundingMismatch::PayInNotConfirmed),
    );
    assert_rule_rejects(
        "funded-withdrawal-against-a-pay-in-of-another-amount",
        &funding(FundingMismatch::AnotherAmount),
    );
    assert_rule_rejects(
        "funded-withdrawal-against-a-pay-in-of-another-asset",
        &funding(FundingMismatch::AnotherAsset),
    );
    assert_rule_rejects(
        "funded-withdrawal-at-another-reserve-than-its-pay-in",
        &funding(FundingMismatch::OfAnotherReserve),
    );
    let fine = fixture("valid", "funded-withdrawal-against-its-confirmed-pay-in");
    assert_eq!(rust_rules("funded-withdrawal", &fine), Ok(()));
    // A withdrawal that names no pay-in, or funding of another kind, is refused before anything else is compared.
    let mut none = fine.clone();
    none["withdrawal"]["statement"]
        .as_object_mut()
        .expect("an object")
        .remove("funding");
    let mut arrival = fine.clone();
    arrival["withdrawal"]["statement"]["funding"] =
        serde_json::json!({ "kind": "arrival", "transaction": "credit-88231" });
    for value in [none, arrival] {
        let bundle: FundedWithdrawal = serde_json::from_value(value).expect("deserialises");
        assert_eq!(
            provider_role::check_withdrawal_funding(
                &bundle.context,
                &bundle.instructions,
                &bundle.confirmation,
                &bundle.withdrawal
            ),
            Err(vec![FundingMismatch::NotFundedByAPayIn])
        );
    }
}

/// Each funding is spent by one withdrawal at most (7.0.0): the same request repeated
/// under its transaction is a safe retry; a second request under a new transaction naming the same pay-in, arrival or
/// account authorisation, whether a second order or a retry after a lost answer, is refused, and so is one transaction
/// naming two requests. A pay-in's id is the reserve's per-credit reference (`REQ-ORD-23`), the one an arrival notice
/// of that credit carries as its transaction, so one credit named once as a pay-in and once as an arrival is one
/// funding, spent once; two credits are two fundings. An account authorisation is no credit, and stands apart.
// verifies: REQ-ORD-46, REQ-ORD-23, INV-8
#[test]
fn each_funding_is_spent_by_one_withdrawal_at_most() {
    for name in [
        "withdrawals-against-one-funding-retried-under-one-transaction",
        "withdrawals-against-one-funding-of-two-credits-as-a-pay-in-and-an-arrival",
    ] {
        assert_eq!(
            rust_rules("withdrawals-against-one-funding", &fixture("valid", name)),
            Ok(()),
            "{name}"
        );
    }
    for name in [
        "withdrawals-against-one-funding-spending-a-pay-in-under-two-transactions",
        "withdrawals-against-one-funding-spending-an-arrival-under-two-transactions",
        "withdrawals-against-one-funding-spending-an-account-authorisation-under-two-transactions",
        "withdrawals-against-one-funding-spending-one-credit-as-a-pay-in-and-as-an-arrival",
    ] {
        assert_rule_rejects(
            name,
            &format!("{:?}", vec![SpendMismatch::FundingSpentTwice]),
        );
    }
    assert_rule_rejects(
        "withdrawals-against-one-funding-reusing-a-transaction",
        &format!("{:?}", vec![SpendMismatch::TransactionReused]),
    );
}

/// From protocol 7.0.0 a live withdrawal names exactly one funding, by kind: a pay-in, the arrival that opened its
/// order, or the holder's own account's authorisation. None is refused, in the schema and in Rust, and two are
/// refused by the schema and by the Rust types. A dry run ("can a withdrawal be made") needs none, since it is a
/// hint; and a live withdrawal under 5.0.0, still in force until its cutover, is read under 5.0.0's rules, so an
/// installed module keeps working.
// verifies: REQ-ORD-46, REQ-ORD-13, REQ-PRT-4
#[test]
fn a_live_withdrawal_under_protocol_7_names_exactly_one_funding_and_a_dry_run_is_only_a_hint() {
    assert_schema_rejects("operation-withdrawal-live-under-protocol-7-naming-no-funding");
    let unnamed: Statement<Operation> = serde_json::from_value(fixture(
        "invalid",
        "operation-withdrawal-live-under-protocol-7-naming-no-funding",
    ))
    .expect("deserialises");
    assert!(provider_role::check_withdrawal_names_its_funding(&unnamed).is_err());
    assert_schema_rejects("operation-withdrawal-naming-two-fundings");
    assert!(
        serde_json::from_value::<Statement<Operation>>(fixture(
            "invalid",
            "operation-withdrawal-naming-two-fundings"
        ))
        .is_err(),
        "the Rust types hold one funding"
    );
    for name in [
        "operation-withdrawal-dry-run-under-protocol-7-asking-whether-it-can-be-made",
        "operation-withdrawal-live-under-protocol-5-read-under-its-own-rules",
        "operation-withdrawal-spending-a-confirmed-pay-in",
        "operation-withdrawal-funded-by-the-arrival-that-opened-its-order",
        "operation-withdrawal-funded-by-the-holders-own-account",
    ] {
        let value = fixture("valid", name);
        assert!(shape_errors("operation", &value).is_empty(), "{name}");
        assert_eq!(rust_rules("operation", &value), Ok(()), "{name}");
    }
    assert!(provider_role::requires_funding("7.0.0"));
    assert!(provider_role::requires_funding("12.1.0"));
    assert!(provider_role::requires_funding("not a version"));
    assert!(!provider_role::requires_funding("5.0.0"));
    assert!(!provider_role::requires_funding("2.0.1"));
    assert_eq!(provider_role::CAN_WITHDRAW_HINT_MAX_SECONDS, 900);
}

/// One payment backs one pay-in (7.0.0): one pay-in id is one confirmation for good, one instructions id has one
/// pay-in at most, and one public movement, by its transaction and position, backs one pay-in at most. A pay-in on a
/// chain names its position, so the movement has a key.
// verifies: REQ-ORD-45, REQ-ORD-46
#[test]
fn one_payment_backs_one_pay_in() {
    for name in [
        "pay-in-confirmations-pair-of-one-pay-in-stated-twice-the-same",
        "pay-in-confirmations-pair-of-two-pay-ins-under-two-instructions",
    ] {
        assert_eq!(
            rust_rules("pay-in-confirmations-pair", &fixture("valid", name)),
            Ok(()),
            "{name}"
        );
    }
    let one_pay_in = |v: PayInRestated| format!("{:?}", vec![v]);
    assert_rule_rejects(
        "pay-in-confirmations-pair-restated-with-another-amount-under-one-id",
        &one_pay_in(PayInRestated::RestatedUnderOneId),
    );
    assert_rule_rejects(
        "pay-in-confirmations-pair-of-two-pay-ins-under-one-instructions",
        &one_pay_in(PayInRestated::TwoPayInsUnderOneInstructions),
    );
    assert_rule_rejects(
        "pay-in-confirmations-pair-of-one-public-movement-backing-two-pay-ins",
        &one_pay_in(PayInRestated::OneMovementBacksTwoPayIns),
    );
    assert_rule_rejects(
        "pay-in-confirmation-on-a-chain-without-its-position",
        &format!(
            "{:?}",
            vec![PayInViolation::ChainPayInWithoutItsTransaction]
        ),
    );
    // Where one confirmation names no position, one transaction is one movement, failing closed.
    let pair = fixture(
        "invalid",
        "pay-in-confirmations-pair-of-one-public-movement-backing-two-pay-ins",
    );
    let mut bundle: PayInConfirmationsPair = serde_json::from_value(pair).expect("deserialises");
    if let Some(t) = bundle.later.statement.public_transaction.as_mut() {
        t.log_position = None;
    }
    assert_eq!(
        provider_role::check_one_pay_in(&bundle.earlier, &bundle.later),
        Err(vec![PayInRestated::OneMovementBacksTwoPayIns])
    );
    if let Some(t) = bundle.later.statement.public_transaction.as_mut() {
        t.log_position = Some(4);
    }
    assert_eq!(
        provider_role::check_one_pay_in(&bundle.earlier, &bundle.later),
        Ok(())
    );
}

/// A withdrawal spends only a pay-in under instructions for the order Core holds for its transaction (7.0.0).
// verifies: REQ-ORD-46
#[test]
fn a_withdrawal_spends_only_its_own_orders_pay_in() {
    assert_rule_rejects(
        "funded-withdrawal-for-another-order-than-its-instructions",
        &format!("{:?}", vec![FundingMismatch::AnotherOrder]),
    );
}

/// A confirmation can't change its instructions' method or check, and whether a reader is needed follows from the
/// node (7.0.0): on a public network the confirmation names its movement whatever method it states, and one checked
/// by hand never counts there; elsewhere a confirmation checked by hand, grade 4, counts only where the tuple's floor
/// admits grade 4.
// verifies: REQ-ORD-45, REQ-ORD-39, REQ-CAT-22
#[test]
fn a_confirmation_keeps_its_instructions_method_and_check_and_a_public_node_needs_a_reader() {
    let funding = |v: FundingMismatch| format!("{:?}", vec![v]);
    assert_rule_rejects(
        "funded-withdrawal-against-a-chain-pay-in-confirmed-as-an-account-transfer",
        &funding(FundingMismatch::AnotherMethod),
    );
    assert_rule_rejects(
        "funded-withdrawal-against-a-hand-checked-pay-in-confirmed-as-automatic",
        &funding(FundingMismatch::AnotherCheck),
    );
    assert_rule_rejects(
        "funded-withdrawal-on-a-public-node-confirmed-without-its-transaction",
        &funding(FundingMismatch::PublicPayInWithoutItsTransaction),
    );
    assert_rule_rejects(
        "funded-withdrawal-against-a-hand-checked-pay-in-on-a-public-node",
        &funding(FundingMismatch::ByHandOnAPublicNode),
    );
    assert_rule_rejects(
        "funded-withdrawal-against-a-hand-checked-pay-in-below-the-floor",
        &funding(FundingMismatch::BelowTheFloor),
    );
    for name in [
        "funded-withdrawal-against-a-chain-pay-in-on-a-public-node",
        "funded-withdrawal-against-a-hand-checked-pay-in-where-the-floor-admits-grade-4",
    ] {
        assert_eq!(
            rust_rules("funded-withdrawal", &fixture("valid", name)),
            Ok(()),
            "{name}"
        );
    }
}

/// A late, short or over payment names its amount, is rejected rather than left unconfirmed, and funds nothing by
/// itself; "expired" means nothing was paid (7.0.0). Instructions that hold less than 10 minutes are refused, and
/// Core shows instructions only while 10 minutes of them are left.
// verifies: REQ-ORD-44, REQ-ORD-45
#[test]
fn a_late_short_or_over_payment_names_its_amount_and_funds_nothing() {
    for name in [
        "result-pay-in-confirmation-rejected-as-paid-after-it-expired-without-its-amount",
        "result-pay-in-confirmation-rejected-as-another-amount-without-its-amount",
        "result-pay-in-confirmation-rejected-as-expired-naming-an-amount",
        "result-pay-in-confirmation-not-confirmed-carrying-an-amount",
    ] {
        assert_schema_rejects(name);
    }
    let question: Statement<Operation> = serde_json::from_value(fixture(
        "valid",
        "operation-pay-in-confirmation-of-its-instructions",
    ))
    .expect("deserialises");
    let answer = |kind: &str, name: &str| -> Statement<ResultBody> {
        serde_json::from_value(fixture(kind, name)).expect("deserialises")
    };
    for (name, expected) in [
        (
            "result-pay-in-confirmation-rejected-as-paid-after-it-expired-without-its-amount",
            PayInAnswerMismatch::RejectedWithoutTheAmountPaid,
        ),
        (
            "result-pay-in-confirmation-rejected-as-another-amount-without-its-amount",
            PayInAnswerMismatch::RejectedWithoutTheAmountPaid,
        ),
        (
            "result-pay-in-confirmation-rejected-as-expired-naming-an-amount",
            PayInAnswerMismatch::ExpiredNamingAnAmount,
        ),
    ] {
        assert_eq!(
            provider_role::check_pay_in_answer(&question, &answer("invalid", name)),
            Err(vec![expected]),
            "{name}"
        );
    }
    for name in [
        "result-pay-in-confirmation-rejected-as-paid-after-it-expired",
        "result-pay-in-confirmation-rejected-as-another-amount",
        "result-pay-in-confirmation-rejected-as-expired-with-nothing-paid",
    ] {
        assert_eq!(
            provider_role::check_pay_in_answer(&question, &answer("valid", name)),
            Ok(()),
            "{name}"
        );
    }
    assert_rule_rejects(
        "funded-withdrawal-against-a-pay-in-paid-after-it-expired",
        &format!("{:?}", vec![FundingMismatch::PayInNotConfirmed]),
    );
    assert_rule_rejects(
        "pay-in-instructions-holding-under-10-minutes",
        &format!("{:?}", vec![PayInViolation::HoldsTooShortToPay]),
    );
    assert_eq!(provider_role::PAY_IN_MIN_SECONDS_LEFT, 600);
    let shown: Statement<PayInInstructions> =
        serde_json::from_value(fixture("valid", "pay-in-instructions-for-a-mobile-payment"))
            .expect("deserialises");
    assert_eq!(shown.statement.expires_at, "2026-12-24T15:30:00Z");
    assert!(provider_role::instructions_may_be_shown(
        &shown,
        "2026-12-24T15:19:59Z"
    ));
    assert!(provider_role::instructions_may_be_shown(
        &shown,
        "2026-12-24T15:20:00Z"
    ));
    assert!(!provider_role::instructions_may_be_shown(
        &shown,
        "2026-12-24T15:20:01Z"
    ));
    assert!(!provider_role::instructions_may_be_shown(
        &shown,
        "2026-12-24 15:00:00"
    ));
}

/// A lifted pause id never pauses again, even when its old pause arrives after the lift; one pause id is one pause,
/// so a repeat whole passes and other content under it is refused (7.0.0).
// verifies: REQ-CAT-24
#[test]
fn a_lifted_pause_never_pauses_again_and_one_pause_id_is_one_pause() {
    for name in [
        "pauses-in-arrival-order-one-pause-repeated-whole",
        "pauses-in-arrival-order-a-new-pause-after-a-lift",
    ] {
        assert_eq!(
            rust_rules("pauses-in-arrival-order", &fixture("valid", name)),
            Ok(()),
            "{name}"
        );
    }
    assert_rule_rejects(
        "pauses-in-arrival-order-a-lifted-pause-arriving-again",
        &format!("{:?}", vec![PauseViolation::PausedAgainAfterItsLift]),
    );
    assert_rule_rejects(
        "pauses-in-arrival-order-one-pause-id-restated-with-another-reason",
        &format!("{:?}", vec![PauseViolation::RestatedUnderOneId]),
    );
}

/// What a provider's schema may ask and show (7.0.0): its title, descriptions and options are plain text, with no
/// link or markup; it asks for no card data, password, one-time code or key; its patterns run in a linear-time
/// matcher; its `required` names only properties it has; and a request with it is shown only once the operator
/// accepted its id and version.
// verifies: REQ-CAT-25
#[test]
fn an_information_schema_asks_for_no_secret_and_shows_only_plain_text() {
    let subset = |v: InformationSchemaViolation| {
        format!(
            "{:?}",
            vec![RuleViolation::InformationSchemaOutsideTheSubset {
                schema: 0,
                violation: v,
            }]
        )
    };
    let field = |name: &str| InformationSchemaViolation::SensitiveField {
        at: format!("/properties/{name}"),
    };
    assert_rule_rejects(
        "advertisement-information-schema-with-a-link-in-a-description",
        &subset(InformationSchemaViolation::TextNotPlain {
            at: "/properties/reference/description".to_owned(),
        }),
    );
    assert_rule_rejects(
        "advertisement-information-schema-with-markup-in-its-title",
        &subset(InformationSchemaViolation::TextNotPlain {
            at: "/title".to_owned(),
        }),
    );
    assert_rule_rejects(
        "advertisement-information-schema-with-a-link-in-an-option",
        &subset(InformationSchemaViolation::TextNotPlain {
            at: "/properties/bank/enum/1".to_owned(),
        }),
    );
    for (name, property) in [
        ("card-number", "card_number"),
        ("one-time-code", "otp_code"),
        ("password", "clave"),
        ("private-key", "wallet_private_key"),
    ] {
        assert_rule_rejects(
            &format!("advertisement-information-schema-asking-for-a-{name}"),
            &subset(field(property)),
        );
    }
    for name in ["lookahead", "backreference"] {
        assert_rule_rejects(
            &format!("advertisement-information-schema-with-a-pattern-using-a-{name}"),
            &subset(InformationSchemaViolation::PatternNotLinearTime {
                at: "/properties/reference".to_owned(),
            }),
        );
    }
    assert_rule_rejects(
        "advertisement-information-schema-requiring-a-field-it-does-not-have",
        &subset(InformationSchemaViolation::RequiredNotAProperty {
            at: "/required/4".to_owned(),
        }),
    );
    assert_rule_rejects(
        "answered-information-request-naming-a-schema-the-operator-has-not-accepted",
        &format!("{:?}", vec![InformationMismatch::SchemaNotAccepted]),
    );
    // Escapes and character classes are literal, so these patterns are linear-time and pass.
    let mut entry: InformationSchema = serde_json::from_value(
        fixture(
            "valid",
            "advertisement-reserve-declaring-its-information-schemas",
        )["statement"]["declarations"]["information_schemas"][0]
            .clone(),
    )
    .expect("deserialises");
    for pattern in [
        r"^\(?=[0-9]{4}$",
        r"^[(?=]{1,4}$",
        r"^[0-9]+?$",
        r"^a{2,3}$",
    ] {
        entry.schema["properties"]["reference"]["pattern"] = Value::from(pattern);
        assert_eq!(
            provider_role::check_information_schema(&entry),
            Vec::new(),
            "{pattern}"
        );
    }
    for pattern in [r"^a++$", r"^(?>a)$", r"^(?<!x)a$", r"^(?<n>a)\k<n>$"] {
        entry.schema["properties"]["reference"]["pattern"] = Value::from(pattern);
        assert_eq!(
            provider_role::check_information_schema(&entry),
            vec![InformationSchemaViolation::PatternNotLinearTime {
                at: "/properties/reference".to_owned()
            }],
            "{pattern}"
        );
    }
}

/// Pay-in instructions are bound to their id, with the key that signed them (7.0.0): the same instructions stated
/// twice pass, new ones under a new id pass, and another amount, another expiry or another key under one id is
/// refused. They hold 24 hours at most.
// verifies: REQ-ORD-44
#[test]
fn pay_in_instructions_changed_after_they_were_shown_are_new_instructions() {
    let restated = format!("{:?}", vec![InstructionsRestated::RestatedUnderOneId]);
    for name in [
        "pay-in-instructions-pair-restated-with-another-amount-under-one-id",
        "pay-in-instructions-pair-signed-with-another-key-under-one-id",
        "pay-in-instructions-pair-moving-its-expiry-under-one-id",
    ] {
        assert_rule_rejects(name, &restated);
    }
    for name in [
        "pay-in-instructions-pair-of-one-id-stated-twice-the-same",
        "pay-in-instructions-pair-reissued-under-a-new-id",
    ] {
        assert_eq!(
            rust_rules("pay-in-instructions-pair", &fixture("valid", name)),
            Ok(()),
            "{name}"
        );
    }
    assert_rule_rejects(
        "pay-in-instructions-expiring-beyond-24-hours",
        &format!("{:?}", vec![PayInViolation::ExpiresBeyondItsBound]),
    );
    assert_schema_rejects("pay-in-instructions-naming-the-payers-own-account");
}

/// A pay-in confirmation is the reserve's word, graded: checked by hand it is never graded above the reserve's bare
/// word, and a pay-in on a public chain names its transaction, so a reader's sight of it, not the statement alone, is
/// what counts there (7.0.0).
// verifies: REQ-ORD-45, REQ-ORD-39
#[test]
fn a_pay_in_confirmation_rests_on_its_evidence() {
    assert_rule_rejects(
        "pay-in-confirmation-checked-by-hand-graded-above-the-reserves-word",
        &format!(
            "{:?}",
            vec![PayInViolation::ByHandGradedAboveTheReservesWord]
        ),
    );
    assert_rule_rejects(
        "pay-in-confirmation-on-a-chain-without-its-transaction",
        &format!(
            "{:?}",
            vec![PayInViolation::ChainPayInWithoutItsTransaction]
        ),
    );
    assert_schema_rejects("pay-in-confirmation-without-evidence");
    assert_schema_rejects("result-pay-in-confirmation-rejected-with-a-bank-detail");
}

/// A pause names its reason class, carries nothing that moves money or cancels anything, and is lifted only by its own
/// provider after it was made; its expected end is bounded (7.0.0).
// verifies: REQ-CAT-24
#[test]
fn a_pause_without_its_reason_class_is_invalid_and_only_its_provider_lifts_it() {
    for name in [
        "pause-without-its-reason-class",
        "pause-naming-an-amount-to-move",
        "pause-cancelling-an-operation",
    ] {
        assert_schema_rejects(name);
    }
    assert_rule_rejects(
        "paused-and-lifted-by-another-provider",
        &format!("{:?}", vec![PauseViolation::LiftedByAnother]),
    );
    assert_rule_rejects(
        "pause-expected-end-beyond-30-days",
        &format!("{:?}", vec![PauseViolation::ExpectedEndBeyondItsBound]),
    );
}

/// An answer to a provider's request for information validates against the schema the request fixed, at its version,
/// while the request holds (7.0.0).
// verifies: REQ-CAT-25
#[test]
fn an_information_answer_that_fails_its_schema_is_refused() {
    let valid = fixture(
        "valid",
        "answered-information-request-valid-against-its-schema",
    );
    assert_eq!(rust_rules("answered-information-request", &valid), Ok(()));
    assert_rule_rejects(
        "answered-information-request-failing-its-schema",
        "AnswerFailsItsSchema",
    );
    assert_rule_rejects(
        "answered-information-request-under-another-schema-version",
        &format!("{:?}", vec![InformationMismatch::AnotherSchemaVersion]),
    );
}

/// A provider's schema is untrusted: one over 8192 bytes, one with a reference of any kind, one nesting objects four
/// deep, one with a long pattern or an unbounded string is refused, in the schema and in Rust (7.0.0).
// verifies: REQ-CAT-25
#[test]
fn an_oversized_or_referring_information_schema_is_refused() {
    assert_rule_rejects(
        "advertisement-information-schema-over-8192-bytes",
        &format!(
            "{:?}",
            vec![RuleViolation::InformationSchemaOutsideTheSubset {
                schema: 0,
                violation: InformationSchemaViolation::TooLarge,
            }]
        ),
    );
    for name in [
        "advertisement-information-schema-with-a-remote-ref",
        "advertisement-information-schema-referring-to-itself",
        "advertisement-information-schema-carrying-definitions",
        "advertisement-information-schema-four-objects-deep",
        "advertisement-information-schema-with-a-pattern-over-128-characters",
        "advertisement-information-schema-with-an-unbounded-string",
        "advertisement-information-schema-open-at-its-root",
    ] {
        assert_schema_rejects(name);
        let statement: Statement<Advertisement> =
            serde_json::from_value(fixture("invalid", name)).expect("deserialises");
        assert!(
            provider_role::validate_statement(&statement).is_err(),
            "{name}: Rust refuses it too"
        );
    }
}

/// An observation asks named fields of a closed list, each once, about at most one reference, and its answer carries
/// no amount, address or credential and only the fields asked (7.0.0).
// verifies: REQ-CAT-26
#[test]
fn an_unbounded_observation_is_invalid_and_its_answer_carries_no_amount_or_address() {
    for name in [
        "operation-observation-with-a-free-form-query",
        "operation-observation-asking-an-unlisted-field",
        "operation-observation-asking-a-field-twice",
        "operation-observation-asking-every-field-and-more",
        "operation-observation-asking-about-several-references",
        "result-observation-carrying-an-amount",
        "result-observation-naming-an-address",
        "result-observation-naming-a-credential",
    ] {
        assert_schema_rejects(name);
    }
    assert_rule_rejects(
        "answered-observation-carrying-a-field-not-asked",
        &format!("{:?}", vec![ObservationMismatch::FieldNotAsked]),
    );
}

// ---- The clean review's rules (7.0.0): each test fails when its rule is removed.

/// A valid fixture, read into its Rust type.
fn valid_as<T: DeserializeOwned>(name: &str) -> T {
    serde_json::from_value(fixture("valid", name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A valid fixture with the values at the given JSON pointers replaced, read into its Rust type.
fn changed<T: DeserializeOwned>(name: &str, changes: &[(&str, Value)]) -> T {
    let mut value = fixture("valid", name);
    for (at, to) in changes {
        *value
            .pointer_mut(at)
            .unwrap_or_else(|| panic!("{name} has no {at}")) = to.clone();
    }
    serde_json::from_value(value).unwrap_or_else(|e| panic!("{name}: {e}"))
}

const FUNDED: &str = "funded-withdrawal-against-its-confirmed-pay-in";
const CONFIRMED_STATEMENT: &str = "/confirmation/statement/outcome/confirmation/statement";

fn funding_findings(bundle: &FundedWithdrawal) -> Result<(), Vec<FundingMismatch>> {
    provider_role::check_withdrawal_funding(
        &bundle.context,
        &bundle.instructions,
        &bundle.confirmation,
        &bundle.withdrawal,
    )
}

fn has<T: PartialEq + std::fmt::Debug>(found: Result<(), Vec<T>>, rule: T) {
    match found {
        Err(found) if found.contains(&rule) => {}
        other => panic!("expected {rule:?}, got {other:?}"),
    }
}

/// A withdrawal spends a pay-in only under the instructions its confirmation names, between the same ends.
// verifies: REQ-ORD-46
#[test]
fn a_withdrawal_spends_a_pay_in_only_under_its_own_instructions_and_between_its_ends() {
    assert_eq!(funding_findings(&valid_as(FUNDED)), Ok(()));
    let other_instructions: FundedWithdrawal = changed(
        FUNDED,
        &[(
            format!("{CONFIRMED_STATEMENT}/instructions").as_str(),
            "ins-2".into(),
        )],
    );
    has(
        funding_findings(&other_instructions),
        FundingMismatch::AnotherInstructions,
    );
    for (at, to) in [
        (
            "/withdrawal/statement/destination",
            Value::from("other-ledger"),
        ),
        (
            "/withdrawal/statement/origin",
            serde_json::json!({"network": "other-rail"}),
        ),
    ] {
        let other_end: FundedWithdrawal = changed(FUNDED, &[(at, to)]);
        has(funding_findings(&other_end), FundingMismatch::AnotherEnd);
    }
}

/// A pay-in answer is the asked reserve's, under the question's transaction.
// verifies: REQ-ORD-44, REQ-ORD-45
#[test]
fn a_pay_in_answer_is_the_asked_reserves_under_its_question() {
    for name in [
        "answered-pay-in-by-its-confirmation",
        "answered-pay-in-by-its-instructions",
    ] {
        let check = |bundle: QuestionAndAnswer| {
            provider_role::check_pay_in_answer(&bundle.question, &bundle.answer)
        };
        assert_eq!(check(valid_as(name)), Ok(()), "{name}");
        has(
            check(changed(
                name,
                &[("/answer/maker", "another-reserve".into())],
            )),
            PayInAnswerMismatch::OfAnotherReserve,
        );
        has(
            check(changed(
                name,
                &[("/answer/statement/transaction", "tx-other".into())],
            )),
            PayInAnswerMismatch::AnswersAnotherQuestion,
        );
    }
}

const ANSWERED_INFORMATION: &str = "answered-information-request-valid-against-its-schema";

fn request_findings(bundle: &AnsweredInformationRequest) -> Result<(), Vec<InformationMismatch>> {
    provider_role::check_information_request(
        &bundle.request,
        std::slice::from_ref(&bundle.schema),
        &bundle.accepted,
        &sha256_hex,
    )
}

fn answer_findings(bundle: &AnsweredInformationRequest) -> Result<(), Vec<InformationMismatch>> {
    provider_role::check_information_answer(&bundle.request, &bundle.answer)
}

/// An information request is its provider's, about its schema's kind of subject, and expires after it was made; its
/// answer answers that request, goes to that provider, is about that subject, and is bounded.
// verifies: REQ-CAT-25
#[test]
fn an_information_request_and_its_answer_are_held_to_each_other() {
    let base: AnsweredInformationRequest = valid_as(ANSWERED_INFORMATION);
    assert_eq!(request_findings(&base), Ok(()));
    assert_eq!(answer_findings(&base), Ok(()));
    let request = |changes: &[(&str, Value)]| {
        request_findings(&changed::<AnsweredInformationRequest>(
            ANSWERED_INFORMATION,
            changes,
        ))
    };
    let answer = |changes: &[(&str, Value)]| {
        answer_findings(&changed::<AnsweredInformationRequest>(
            ANSWERED_INFORMATION,
            changes,
        ))
    };
    has(
        request(&[("/request/maker", "another-provider".into())]),
        InformationMismatch::OfAnotherProvider,
    );
    has(
        request(&[(
            "/request/statement/about",
            serde_json::json!({"kind": "holder", "holder": "subj-77f2"}),
        )]),
        InformationMismatch::AboutAnotherKind,
    );
    has(
        request(&[(
            "/request/statement/expires_at",
            "2026-12-24T15:00:00Z".into(),
        )]),
        InformationMismatch::ExpiresBeforeMade,
    );
    has(
        answer(&[("/answer/statement/request", "req-2".into())]),
        InformationMismatch::AnswersAnotherRequest,
    );
    has(
        answer(&[("/answer/statement/provider", "another-provider".into())]),
        InformationMismatch::ToAnotherProvider,
    );
    has(
        answer(&[(
            "/answer/statement/about",
            serde_json::json!({"kind": "order", "order": "ord-2"}),
        )]),
        InformationMismatch::AboutAnotherSubject,
    );
    has(
        answer(&[(
            "/answer/statement/answer/reference",
            "0".repeat(provider_role::INFORMATION_ANSWER_MAX_BYTES)
                .into(),
        )]),
        InformationMismatch::AnswerTooLarge,
    );
}

/// An observation's answer is its provider's, under its question's transaction, and seen no later than it was made.
// verifies: REQ-CAT-26
#[test]
fn an_observation_answer_is_its_providers_for_its_question_and_not_seen_after_it() {
    let name = "answered-observation-of-what-it-asked";
    let check = |bundle: QuestionAndAnswer| {
        provider_role::check_observation_answer(&bundle.question, &bundle.answer)
    };
    assert_eq!(check(valid_as(name)), Ok(()));
    has(
        check(changed(
            name,
            &[("/answer/maker", "another-reserve".into())],
        )),
        ObservationMismatch::OfAnotherProvider,
    );
    has(
        check(changed(
            name,
            &[("/answer/statement/transaction", "tx-other".into())],
        )),
        ObservationMismatch::AnswersAnotherQuestion,
    );
    has(
        check(changed(
            name,
            &[(
                "/answer/statement/outcome/last_seen_at",
                "2026-12-24T15:00:09Z".into(),
            )],
        )),
        ObservationMismatch::SeenAfterTheAnswer,
    );
}

/// A lift names the pause it lifts, and a pause's expected end comes after the pause was made.
// verifies: REQ-CAT-24
#[test]
fn a_lift_names_its_pause_and_an_expected_end_comes_after_the_pause() {
    let lifted: PausedAndLifted = changed(
        "paused-and-lifted-by-its-provider",
        &[("/lifted/statement/pause", "pause-2".into())],
    );
    has(
        provider_role::check_lift(&lifted.paused, &lifted.lifted),
        PauseViolation::LiftsAnotherPause,
    );
    let pause: Statement<Pause> = changed(
        "pause-for-maintenance-with-an-expected-end",
        &[("/statement/expected_end", "2026-12-24T13:00:00Z".into())],
    );
    has(
        provider_role::check_pause(&pause),
        PauseViolation::ExpectedEndBeforeItWasMade,
    );
}

/// Pay-in instructions name a bounded, non-empty method value and a well-formed expiry after they were made; a
/// confirmation carries evidence.
// verifies: REQ-ORD-44, REQ-ORD-45
#[test]
fn pay_in_instructions_and_confirmations_hold_their_own_rules() {
    let name = "pay-in-instructions-for-a-mobile-payment";
    let check = |changes: &[(&str, Value)]| {
        provider_role::check_pay_in_instructions(&changed::<Statement<PayInInstructions>>(
            name, changes,
        ))
    };
    assert_eq!(check(&[]), Ok(()));
    has(
        check(&[("/statement/method/value", "".into())]),
        PayInViolation::EmptyValue,
    );
    has(
        check(&[(
            "/statement/method/value",
            "x".repeat(provider_role::PAY_IN_METHOD_VALUE_MAX + 1)
                .into(),
        )]),
        PayInViolation::ValueTooLong,
    );
    has(
        check(&[("/statement/expires_at", "soon".into())]),
        PayInViolation::MalformedExpiry,
    );
    has(
        check(&[("/statement/expires_at", "2026-12-24T14:00:00Z".into())]),
        PayInViolation::ExpiresBeforeMade,
    );
    let without_evidence: Statement<PayInConfirmation> = changed(
        "pay-in-confirmation-checked-automatically",
        &[("/statement/evidence", serde_json::json!([]))],
    );
    has(
        provider_role::check_pay_in_confirmation(&without_evidence),
        PayInViolation::NoEvidence,
    );
}

/// A declared schema's object lists at most 32 properties, and an advertisement declares at most eight schemas.
// verifies: REQ-CAT-25
#[test]
fn an_information_schema_lists_at_most_32_properties_and_an_advertisement_at_most_8_schemas() {
    let mut entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let properties = entry.schema["properties"]
        .as_object_mut()
        .expect("properties");
    for n in 0..=provider_role::INFORMATION_SCHEMA_PROPERTIES_MAX {
        properties.insert(format!("extra_{n}"), serde_json::json!({"type": "boolean"}));
    }
    assert!(
        provider_role::check_information_schema(&entry)
            .iter()
            .any(|v| matches!(v, InformationSchemaViolation::TooManyProperties { .. })),
        "{:?}",
        provider_role::check_information_schema(&entry)
    );
    let nine: Statement<Advertisement> = serde_json::from_value(fixture(
        "invalid",
        "advertisement-declaring-nine-information-schemas",
    ))
    .expect("deserialises");
    has(
        provider_role::validate_statement(&nine),
        RuleViolation::TooManyInformationSchemas,
    );
}

/// A confirmation checked by hand is grade 4 inside the funding check itself, whatever its evidence claims: claiming
/// grade 1 against a floor of 1 is refused, with no other check run first; under floor 4 it counts.
// verifies: REQ-ORD-45, REQ-ORD-39
#[test]
fn a_by_hand_confirmation_is_grade_4_inside_the_funding_check_whatever_it_claims() {
    let mut bundle: FundedWithdrawal = serde_json::from_value(fixture(
        "invalid",
        "funded-withdrawal-against-a-hand-checked-pay-in-claiming-grade-1-against-a-floor-of-1",
    ))
    .expect("deserialises");
    assert_eq!(
        funding_findings(&bundle),
        Err(vec![FundingMismatch::BelowTheFloor])
    );
    bundle.context.floor = EvidenceGrade::Statement;
    assert_eq!(funding_findings(&bundle), Ok(()));
}

/// An arrival funds only the order it opened, an account authorisation only the order Core holds it for, and an
/// order paid in by instructions only a pay-in: it can't be withdrawn under the holder's account.
// verifies: REQ-ORD-46, REQ-ORD-13, REQ-AUZ-3
#[test]
fn arrival_and_account_funding_are_tied_to_their_order() {
    let context = |funded_by: OrderFunding| FundingContext {
        order: "ord-1".to_owned(),
        public_node: false,
        floor: EvidenceGrade::SignedByProvider,
        funded_by,
    };
    let arrival = |transaction: &str| {
        OrderFunding::Arrival(ArrivalFunding {
            transaction: transaction.to_owned(),
        })
    };
    let account = |authorisation: &str| {
        OrderFunding::Account(AccountFunding {
            authorisation: authorisation.to_owned(),
        })
    };
    let by_arrival: Statement<Operation> =
        valid_as("operation-withdrawal-funded-by-the-arrival-that-opened-its-order");
    let by_account: Statement<Operation> =
        valid_as("operation-withdrawal-funded-by-the-holders-own-account");
    let check = provider_role::check_withdrawal_funds_its_order;
    assert_eq!(
        check(&context(arrival("credit-88231")), &by_arrival),
        Ok(())
    );
    assert_eq!(
        check(&context(arrival("credit-99999")), &by_arrival),
        Err(FundingMismatch::AnotherArrivalThanItsOrder)
    );
    assert_eq!(
        check(&context(OrderFunding::PayIn), &by_arrival),
        Err(FundingMismatch::AnotherKindThanItsOrder)
    );
    assert_eq!(
        check(&context(account("auth-holder-1")), &by_account),
        Ok(())
    );
    assert_eq!(
        check(&context(account("auth-holder-2")), &by_account),
        Err(FundingMismatch::AnotherAuthorisationThanItsOrder)
    );
    assert_eq!(
        check(&context(OrderFunding::PayIn), &by_account),
        Err(FundingMismatch::AnotherKindThanItsOrder)
    );
    // A pay-in for an order an arrival opened is refused inside the funding check too.
    let mut funded: FundedWithdrawal = valid_as(FUNDED);
    funded.context.funded_by = arrival("credit-88231");
    assert_eq!(
        funding_findings(&funded),
        Err(vec![FundingMismatch::AnotherKindThanItsOrder])
    );
    assert!(matches!(
        &by_account.statement,
        Operation::Withdrawal(w) if matches!(w.funding, Some(Funding::Account(_)))
    ));
}

/// A `confirmed` answer that differs from its instructions is named by how it differs: late, short or over (one
/// unit below or above), another asset or end, other instructions, another reserve. It is never counted as
/// confirmed, and Core records what arrived and raises it. An answer that isn't `confirmed` passes.
// verifies: REQ-ORD-45
#[test]
fn a_confirmed_payment_that_differs_from_its_instructions_is_named_by_how() {
    let check = |bundle: FundedWithdrawal| {
        provider_role::check_confirmed_payment(&bundle.instructions, &bundle.confirmation)
    };
    assert_eq!(check(valid_as(FUNDED)), Ok(()));
    let at = |field: &str| format!("{CONFIRMED_STATEMENT}/{field}");
    for (field, to, differs) in [
        (
            "arrived_at",
            Value::from("2026-12-24T15:30:01Z"),
            PaymentDiffers::PaidLate,
        ),
        ("amount", Value::from("149999"), PaymentDiffers::PaidShort),
        ("amount", Value::from("150001"), PaymentDiffers::PaidOver),
        ("amount", Value::from("15000"), PaymentDiffers::PaidShort),
        ("amount", Value::from("1500000"), PaymentDiffers::PaidOver),
        ("asset", Value::from("USD"), PaymentDiffers::AnotherAsset),
        (
            "destination",
            Value::from("other-ledger"),
            PaymentDiffers::AnotherEnd,
        ),
        (
            "origin",
            serde_json::json!({"network": "other-rail"}),
            PaymentDiffers::AnotherEnd,
        ),
        (
            "instructions",
            Value::from("ins-2"),
            PaymentDiffers::OtherInstructions,
        ),
    ] {
        assert_eq!(
            check(changed(FUNDED, &[(at(field).as_str(), to.clone())])),
            Err(vec![differs]),
            "{field} {to}"
        );
    }
    // Exactly on time is on time.
    assert_eq!(
        check(changed(
            FUNDED,
            &[(at("arrived_at").as_str(), "2026-12-24T15:30:00Z".into())]
        )),
        Ok(())
    );
    has(
        check(changed(
            FUNDED,
            &[("/confirmation/maker", "another-reserve".into())],
        )),
        PaymentDiffers::OfAnotherReserve,
    );
    let not_confirmed: FundedWithdrawal = changed(
        FUNDED,
        &[(
            "/confirmation/statement/outcome",
            serde_json::json!({"status": "not_confirmed"}),
        )],
    );
    assert_eq!(check(not_confirmed), Ok(()));
}

/// A password, passcode, PIN code, CVV or secret is refused inside a longer property name too, and ordinary names
/// still pass.
// verifies: REQ-CAT-25
#[test]
fn refused_names_are_matched_inside_longer_names_and_ordinary_names_pass() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let named = |name: &str| {
        let mut entry = entry.clone();
        let properties = entry.schema["properties"]
            .as_object_mut()
            .expect("properties");
        properties.insert(
            name.to_owned(),
            serde_json::json!({"type": "string", "maxLength": 16}),
        );
        provider_role::check_information_schema(&entry)
    };
    for name in [
        "passwords",
        "userpassword",
        "my_password",
        "passcode_hint",
        "pincode",
        "pin_code",
        "cardpin",
        "card_cvv",
        "cvvnumber",
        "clientsecret",
        "client_secret_value",
    ] {
        assert_eq!(
            named(name),
            vec![InformationSchemaViolation::SensitiveField {
                at: format!("/properties/{name}")
            }],
            "{name}"
        );
    }
    for name in [
        "shipping_address",
        "postcode",
        "spin_count",
        "company_name",
        "opinion",
        "description_of_goods",
    ] {
        assert_eq!(
            named(name),
            Vec::<InformationSchemaViolation>::new(),
            "{name}"
        );
    }
}

/// Text a person is shown holds no bare host, link scheme or hidden mark; ordinary prose with dots and colons passes.
// verifies: REQ-CAT-25
#[test]
fn plain_text_refuses_bare_hosts_schemes_and_hidden_marks() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    for text in [
        "See pay.example/x for it.",
        "Ask at pay.example.",
        "Open //host/path.",
        "Call tel:+580000000.",
        "data:text/html,hello",
        "(mailto:help)",
        "Left\u{200e}to right",
        "Right\u{200f}to left",
        "Arabic\u{061c}mark",
        "Zero\u{200b}width",
        // A soft hyphen or a tag character hides a host's name from the bare-host rule.
        "Ask at pay.e\u{ad}xample.",
        "Soft\u{ad}hyphen",
        "Tag\u{e0041}\u{e007f}mark",
        // A variation selector, a grapheme joiner or a Hangul filler hides one too.
        "Ask at pay.e\u{fe0f}xample.",
        "Ask at pay.e\u{34f}xample.",
        "Ask at pay\u{3002}e\u{3164}xample.",
    ] {
        assert_eq!(
            described(text),
            vec![InformationSchemaViolation::TextNotPlain {
                at: "/properties/reference/description".to_owned()
            }],
            "{text:?}"
        );
    }
    for text in [
        "The reference, e.g. 00123456.",
        "At most 1.5 times the amount.",
        "Your hotel: the one you stay at.",
        "No. 4 on the receipt.",
    ] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// A description with `c` inside a host's name: after U+3002, where nothing else refuses the text, so the character
/// alone refuses it; and after the plain dot, where it would hide the host.
fn assert_hides_no_host(first: char, last: char) {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    for c in [first, last] {
        for text in [
            format!("Ask at pay\u{3002}e{c}xample."),
            format!("Ask at pay.e{c}xample."),
        ] {
            let mut entry = entry.clone();
            entry.schema["properties"]["reference"]["description"] = text.clone().into();
            assert_eq!(
                provider_role::check_information_schema(&entry),
                vec![InformationSchemaViolation::TextNotPlain {
                    at: "/properties/reference/description".to_owned()
                }],
                "U+{:04X} in {text:?}",
                u32::from(c)
            );
        }
    }
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+00AD to U+00AD: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn a_soft_hyphen_hides_no_host() {
    assert_hides_no_host('\u{00ad}', '\u{00ad}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+034F to U+034F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn a_combining_grapheme_joiner_hides_no_host() {
    assert_hides_no_host('\u{034f}', '\u{034f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+0600 to U+0605: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_arabic_number_signs_hide_no_host() {
    assert_hides_no_host('\u{0600}', '\u{0605}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+061C to U+061C: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_arabic_letter_mark_hides_no_host() {
    assert_hides_no_host('\u{061c}', '\u{061c}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+06DD to U+06DD: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_arabic_end_of_ayah_hides_no_host() {
    assert_hides_no_host('\u{06dd}', '\u{06dd}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+070F to U+070F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_syriac_abbreviation_mark_hides_no_host() {
    assert_hides_no_host('\u{070f}', '\u{070f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+0890 to U+0891: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_arabic_currency_marks_above_hide_no_host() {
    assert_hides_no_host('\u{0890}', '\u{0891}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+08E2 to U+08E2: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_arabic_disputed_end_of_ayah_hides_no_host() {
    assert_hides_no_host('\u{08e2}', '\u{08e2}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+115F to U+1160: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_hangul_choseong_and_jungseong_fillers_hide_no_host() {
    assert_hides_no_host('\u{115f}', '\u{1160}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+17B4 to U+17B5: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_khmer_inherent_vowels_hide_no_host() {
    assert_hides_no_host('\u{17b4}', '\u{17b5}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+180B to U+180F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_mongolian_variation_selectors_and_vowel_separator_hide_no_host() {
    assert_hides_no_host('\u{180b}', '\u{180f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+200B to U+200F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_zero_width_characters_and_marks_hide_no_host() {
    assert_hides_no_host('\u{200b}', '\u{200f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+202A to U+202E: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_bidirectional_embeddings_and_overrides_hide_no_host() {
    assert_hides_no_host('\u{202a}', '\u{202e}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+2060 to U+206F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_word_joiner_invisible_operators_and_isolates_hide_no_host() {
    assert_hides_no_host('\u{2060}', '\u{206f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+3164 to U+3164: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_hangul_filler_hides_no_host() {
    assert_hides_no_host('\u{3164}', '\u{3164}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+FE00 to U+FE0F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_variation_selectors_hide_no_host() {
    assert_hides_no_host('\u{fe00}', '\u{fe0f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+FEFF to U+FEFF: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_zero_width_no_break_space_hides_no_host() {
    assert_hides_no_host('\u{feff}', '\u{feff}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+FFA0 to U+FFA0: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_halfwidth_hangul_filler_hides_no_host() {
    assert_hides_no_host('\u{ffa0}', '\u{ffa0}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+FFF0 to U+FFFB: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_interlinear_annotation_marks_and_the_unassigned_before_them_hide_no_host() {
    assert_hides_no_host('\u{fff0}', '\u{fffb}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+110BD to U+110BD: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_kaithi_number_sign_hides_no_host() {
    assert_hides_no_host('\u{110bd}', '\u{110bd}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+110CD to U+110CD: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_kaithi_number_sign_above_hides_no_host() {
    assert_hides_no_host('\u{110cd}', '\u{110cd}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+13430 to U+1343F: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_egyptian_hieroglyph_format_controls_hide_no_host() {
    assert_hides_no_host('\u{13430}', '\u{1343f}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+1BCA0 to U+1BCA3: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_shorthand_format_controls_hide_no_host() {
    assert_hides_no_host('\u{1bca0}', '\u{1bca3}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+1D173 to U+1D17A: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_musical_beam_tie_slur_and_phrase_controls_hide_no_host() {
    assert_hides_no_host('\u{1d173}', '\u{1d17a}');
}

/// One range of Unicode 16.0.0's format and default-ignorable characters, U+E0000 to U+E0FFF: its first and
/// its last character inside a host's name are refused.
// verifies: REQ-CAT-25
#[test]
fn the_tags_and_supplementary_variation_selectors_hide_no_host() {
    assert_hides_no_host('\u{e0000}', '\u{e0fff}');
}

/// The fullwidth full stop U+FF0E makes a host's name, as `.` does. U+3002 and U+FF61, the full stops of Chinese and
/// Japanese text, make none, so ordinary text passes; `pay。example` passing is a known limit.
// verifies: REQ-CAT-25
#[test]
fn the_fullwidth_dot_makes_a_host_name_and_the_ideographic_full_stops_do_not() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    assert_eq!(
        described("Ask at pay\u{ff0e}example."),
        vec![InformationSchemaViolation::TextNotPlain {
            at: "/properties/reference/description".to_owned(),
        }]
    );
    for text in [
        "\u{652f}\u{4ed8}\u{5b8c}\u{6210}\u{3002}\u{8bf7}\u{8f93}\u{5165}\u{53c2}\u{8003}\u{53f7}\u{3002}",
        "pay\u{3002}\u{4e2d}\u{56fd}",
        "PSE\u{3002}ID",
        "\u{8bf7}\u{4f7f}\u{7528}PSE\u{3002}ID\u{53f7}\u{7801}",
        "\u{652f}\u{4ed8}\u{5b8c}\u{6210}\u{3002}ID\u{53f7}\u{7801}\u{5728}\u{6536}\u{636e}\u{4e0a}\u{3002}",
        "\u{652f}\u{6255}\u{3044}\u{304c}\u{5b8c}\u{4e86}\u{3057}\u{307e}\u{3057}\u{305f}\u{3002}OK\u{3092}\u{62bc}\u{3057}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}",
        // Known limits: a name after U+3002 or U+FF61.
        "Ask at pay\u{3002}example.",
        "Ask at pay\u{ff61}example.",
    ] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// A numeric address with a path or a port right after Chinese or Japanese text is a host: only an ASCII letter or
/// digit, a fullwidth digit, or a dot that follows a digit keeps an address from starting.
// verifies: REQ-CAT-25
#[test]
fn a_numeric_address_right_after_chinese_or_japanese_text_is_a_host() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    for text in [
        "\u{8bf7}\u{8bbf}\u{95ee}10.0.0.1/x",
        "\u{5730}\u{5740}\u{662f}192.168.1.1:8080",
        "\u{7ba1}\u{7406}\u{753b}\u{9762}\u{306f}192.168.1.1/admin\u{3067}\u{3059}",
        "Open pay.10.0.0.1/x now.",
    ] {
        assert_eq!(
            described(text),
            vec![InformationSchemaViolation::TextNotPlain {
                at: "/properties/reference/description".to_owned(),
            }],
            "{text:?}"
        );
    }
}

/// Only a closed list of abbreviations is exempt from the host rule, each as a whole word with its ASCII punctuation
/// around it taken off: `EE.UU`, `p.ej` and `P.ej`. A word that only looks like one is a host, `Bs.As` included
/// (`.as` is an ending), and ordinary abbreviations and numbers that aren't host-shaped pass.
// verifies: REQ-CAT-25
#[test]
fn only_a_closed_list_of_abbreviations_is_exempt_from_the_host_rule() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    for text in [
        "EE.UU./x",
        "p.ej.example.com",
        "xp.ej",
        "t.co",
        "Bs.As",
        "Oficina en Bs.As. centro.",
    ] {
        assert_eq!(
            described(text),
            vec![InformationSchemaViolation::TextNotPlain {
                at: "/properties/reference/description".to_owned(),
            }],
            "{text:?}"
        );
    }
    for text in [
        "S.A.",
        "S.A.S.",
        "a.m.",
        "1.5",
        "10.30",
        "EE.UU.",
        "(p.ej.",
        "P.ej.",
        "Pagos desde EE.UU. disponibles.",
        "Use, p.ej., su c\u{e9}dula.",
        "Pague a Banco S.A. hoy.",
    ] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// A host whose ending isn't ASCII is refused after `.` and U+FF0E: Cyrillic, Han or fullwidth letters. Ordinary
/// abbreviations, whose dot is followed by one letter and another dot, pass.
// verifies: REQ-CAT-25
#[test]
fn a_host_whose_ending_is_not_ascii_is_refused_after_a_latin_dot() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    let refused = vec![InformationSchemaViolation::TextNotPlain {
        at: "/properties/reference/description".to_owned(),
    }];
    for text in [
        "Ask at pay.\u{43f}\u{440}\u{438}\u{43c}\u{435}\u{440}.",
        "Ask at pay.\u{4e2d}\u{56fd}.",
        "Ask at pay\u{ff0e}\u{ff45}\u{ff58}\u{ff41}\u{ff4d}\u{ff50}\u{ff4c}\u{ff45}.",
    ] {
        assert_eq!(described(text), refused, "{text:?}");
    }
    for text in [
        "\u{442}.\u{435}. the sum.",
        "z.B. the number.",
        "\u{41e}\u{43f}\u{43b}\u{430}\u{442}\u{430}. \u{421}\u{443}\u{43c}\u{43c}\u{430}.",
    ] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// A numeric address followed by a path or a port is a host, with any of the dots a browser reads as one. A numeric
/// address alone reads as a version number and passes: a known limit.
// verifies: REQ-CAT-25
#[test]
fn a_numeric_address_with_a_path_or_a_port_is_a_host() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    let refused = vec![InformationSchemaViolation::TextNotPlain {
        at: "/properties/reference/description".to_owned(),
    }];
    for text in [
        "Open 10.0.0.1/x to pay.",
        "Call 1.2.3.4:80 to pay.",
        "Open (10.0.0.1/x).",
        "Open 10\u{3002}0\u{3002}0\u{3002}1/x to pay.",
    ] {
        assert_eq!(described(text), refused, "{text:?}");
    }
    for text in [
        "Version 1.2.3.4 or later.",
        "Item 1.2.3.4: the fourth.",
        "Version 1.2.3.4567/8.",
    ] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// A combining accent beside a host's dot hides no host: `cafe` + U+0301 + `.com` opens `xn--caf-dma.com`. The
/// marks of the general combining blocks are skipped when the rule looks at the character before the dot and the two
/// letters after it. An accent at the end of a sentence still passes.
// verifies: REQ-CAT-25
#[test]
fn a_combining_accent_beside_the_dot_hides_no_host() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    let refused = vec![InformationSchemaViolation::TextNotPlain {
        at: "/properties/reference/description".to_owned(),
    }];
    for text in [
        "Ask at cafe\u{301}.com.",
        "Ask at pay.e\u{301}xample.",
        "Ask at pay.ex\u{301}\u{300}ample.",
        "Ask at cafe\u{1dc4}.com.",
        "Ask at cafe\u{20d7}.com.",
    ] {
        assert_eq!(described(text), refused, "{text:?}");
    }
    for text in ["Cafe\u{301}. Thanks.", "Pay at the cafe\u{301}."] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// Fullwidth digits (U+FF10 to U+FF19) count as digits in a numeric address's four groups and in its port:
/// `１０.0.0.1/x` opens `10.0.0.1`. The rule goes by shape and isn't complete: a hexadecimal address passes, a known
/// limit.
// verifies: REQ-CAT-25
#[test]
fn fullwidth_digits_make_a_numeric_address() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let described = |text: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["description"] = text.into();
        provider_role::check_information_schema(&entry)
    };
    let refused = vec![InformationSchemaViolation::TextNotPlain {
        at: "/properties/reference/description".to_owned(),
    }];
    for text in [
        "Open \u{ff11}\u{ff10}.0.0.1/x to pay.",
        "Call 1.2.3.4:\u{ff18}\u{ff10} to pay.",
        "Open \u{ff11}\u{ff10}\u{ff0e}\u{ff10}\u{ff0e}\u{ff10}\u{ff0e}\u{ff11}/x to pay.",
    ] {
        assert_eq!(described(text), refused, "{text:?}");
    }
    for text in [
        "Version \u{ff11}.\u{ff12}.\u{ff13}.\u{ff14} or later.",
        // A known limit: the rule goes by shape, and a hexadecimal address passes.
        "Open 0x0a.0.0.1/x to pay.",
    ] {
        assert_eq!(
            described(text),
            Vec::<InformationSchemaViolation>::new(),
            "{text:?}"
        );
    }
}

/// A string field with no `maxLength`, with 0 or with more than 1024 is refused by the Rust rule itself, called
/// without the schema.
// verifies: REQ-CAT-25
#[test]
fn a_string_field_without_a_bound_is_refused_by_the_rust_rule_alone() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let bounded = |bound: Option<u64>| {
        let mut entry = entry.clone();
        let field = entry.schema["properties"]["reference"]
            .as_object_mut()
            .expect("the reference is an object");
        match bound {
            Some(n) => field.insert("maxLength".to_owned(), n.into()),
            None => field.remove("maxLength"),
        };
        provider_role::check_information_schema(&entry)
    };
    assert_eq!(
        bounded(Some(provider_role::INFORMATION_SCHEMA_STRING_MAX)),
        Vec::<InformationSchemaViolation>::new()
    );
    for bound in [
        None,
        Some(0),
        Some(provider_role::INFORMATION_SCHEMA_STRING_MAX + 1),
    ] {
        assert_eq!(
            bounded(bound),
            vec![InformationSchemaViolation::UnboundedString {
                at: "/properties/reference".to_owned()
            }],
            "{bound:?}"
        );
    }
}

/// A `pattern` longer than 128 characters is refused by the Rust rule itself, called without the schema.
// verifies: REQ-CAT-25
#[test]
fn a_pattern_too_long_is_refused_by_the_rust_rule_alone() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let patterned = |length: usize| {
        let mut entry = entry.clone();
        let pattern = format!("^{}$", "a".repeat(length - 2));
        entry.schema["properties"]["reference"]["pattern"] = pattern.into();
        provider_role::check_information_schema(&entry)
    };
    assert_eq!(
        patterned(provider_role::INFORMATION_SCHEMA_PATTERN_MAX),
        Vec::<InformationSchemaViolation>::new()
    );
    assert_eq!(
        patterned(provider_role::INFORMATION_SCHEMA_PATTERN_MAX + 1),
        vec![InformationSchemaViolation::PatternTooLong {
            at: "/properties/reference".to_owned()
        }]
    );
}

/// A root that isn't a closed object is refused by the Rust rule itself, called without the schema: another type,
/// `additionalProperties` missing or `true`, or no object at all.
// verifies: REQ-CAT-25
#[test]
fn a_root_that_is_not_a_closed_object_is_refused_by_the_rust_rule_alone() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let rooted = |change: &dyn Fn(&mut Value)| {
        let mut entry = entry.clone();
        change(&mut entry.schema);
        provider_role::check_information_schema(&entry)
    };
    let changes: [&dyn Fn(&mut Value); 4] = [
        &|root| root["type"] = "array".into(),
        &|root| {
            root.as_object_mut()
                .expect("the root is an object")
                .remove("additionalProperties");
        },
        &|root| root["additionalProperties"] = true.into(),
        &|root| *root = Value::from("an object"),
    ];
    for (n, change) in changes.iter().enumerate() {
        assert_eq!(
            rooted(change),
            vec![InformationSchemaViolation::NotAClosedObjectAtTheRoot],
            "change {n}"
        );
    }
}

/// An amount on either side that isn't a plain count (a leading zero, a sign, a decimal point, an exponent, or
/// nothing) is named `AmountUnreadable` and never compared as short or over.
// verifies: REQ-ORD-45
#[test]
fn an_unreadable_amount_on_either_side_is_named_and_never_compared() {
    let check = |bundle: FundedWithdrawal| {
        provider_role::check_confirmed_payment(&bundle.instructions, &bundle.confirmation)
    };
    for at in [
        format!("{CONFIRMED_STATEMENT}/amount"),
        "/instructions/statement/amount".to_owned(),
    ] {
        for amount in ["0150000", "-150000", "1500.00", "15e4", ""] {
            assert_eq!(
                check(changed(FUNDED, &[(at.as_str(), amount.into())])),
                Err(vec![PaymentDiffers::AmountUnreadable]),
                "{at} {amount:?}"
            );
        }
    }
}

/// A pattern uses no conditional, recursion, subroutine call or `\g` reference either.
// verifies: REQ-CAT-25
#[test]
fn a_pattern_uses_no_conditional_recursion_or_subroutine() {
    let entry = valid_as::<AnsweredInformationRequest>(ANSWERED_INFORMATION).schema;
    let patterned = |pattern: &str| {
        let mut entry = entry.clone();
        entry.schema["properties"]["reference"]["pattern"] = pattern.into();
        provider_role::check_information_schema(&entry)
    };
    for pattern in [
        r"^(a)?(?(1)b|c)$",
        r"^(a(?R)?b)$",
        r"^(?<n>a)(?&n)$",
        r"^(?P<n>a)(?P>n)$",
        r"^(?P<n>a)(?P=n)$",
        r"^(a)(?1)$",
        r"^(a)(?-1)$",
        r"^(a)\g1$",
    ] {
        assert_eq!(
            patterned(pattern),
            vec![InformationSchemaViolation::PatternNotLinearTime {
                at: "/properties/reference".to_owned()
            }],
            "{pattern}"
        );
    }
    for pattern in [r"^(?i)[a-z]{1,8}$", r"^(?-i:[A-Z]){2}$", r"^[(?R)]{1,4}$"] {
        assert_eq!(
            patterned(pattern),
            Vec::<InformationSchemaViolation>::new(),
            "{pattern}"
        );
    }
}

/// One information request id is one request: a repeat is the same statement, key and deployment; another schema,
/// expiry or key under it is refused.
// verifies: REQ-CAT-25
#[test]
fn one_information_request_id_is_one_request() {
    let name = "information-request-about-an-order";
    let base: Statement<InformationRequest> = valid_as(name);
    let check = |later: Statement<InformationRequest>| {
        provider_role::check_one_information_request(&base, &later)
    };
    assert_eq!(check(valid_as(name)), Ok(()));
    assert_eq!(
        check(changed(
            name,
            &[("/made_at", "2026-12-24T15:02:00Z".into())]
        )),
        Ok(())
    );
    for (at, to) in [
        ("/statement/expires_at", Value::from("2026-12-25T16:00:00Z")),
        ("/statement/schema/version", Value::from(2)),
        (
            "/signature/key",
            Value::from("T1BRUlNUVVZXWFlaW1xdXl9gYWJjZGVmZ2hpamtsbW4"),
        ),
    ] {
        assert_eq!(
            check(changed(name, &[(at, to)])),
            Err(InformationRestated::RestatedUnderOneId),
            "{at}"
        );
    }
    assert_eq!(
        check(changed(name, &[("/statement/request", "req-9".into())])),
        Ok(())
    );
}

/// One schema id and version is one content for good: the operator's acceptance is bound to its digest, so a schema
/// dropped and declared again with other fields is shown to no one, and Core's history of every declared digest
/// refuses it when it reappears.
// verifies: REQ-CAT-25
#[test]
fn a_schema_id_and_version_is_one_content_for_good() {
    let base: AnsweredInformationRequest = valid_as(ANSWERED_INFORMATION);
    let content = provider_role::information_schema_content(&base.schema).expect("canonical");
    let seen = vec![SchemaDigest {
        id: base.schema.id.clone(),
        version: base.schema.version,
        digest: sha256_hex(&content),
    }];
    assert_eq!(
        base.accepted, seen,
        "the fixture's digest is the defined one"
    );
    let mut redeclared = base.schema.clone();
    redeclared.schema["properties"]["note"] =
        serde_json::json!({"type": "string", "maxLength": 64});
    let history = |declared: &[InformationSchema]| {
        provider_role::check_information_schemas_against_history(&seen, declared, &sha256_hex)
    };
    assert_eq!(history(std::slice::from_ref(&base.schema)), Ok(()));
    assert_eq!(
        history(&[base.schema.clone(), redeclared.clone()]),
        Err(vec![
            RuleViolation::InformationSchemaChangedUnderItsVersion { schema: 1 }
        ])
    );
    let mut next_version = redeclared.clone();
    next_version.version = 2u64.try_into().expect("a safe integer");
    assert_eq!(history(&[next_version]), Ok(()));
    let request = provider_role::check_information_request(
        &base.request,
        std::slice::from_ref(&redeclared),
        &base.accepted,
        &sha256_hex,
    );
    assert_eq!(
        request,
        Err(vec![InformationMismatch::AcceptedUnderOtherContent])
    );
}
