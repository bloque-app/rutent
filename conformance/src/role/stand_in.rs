//! In-memory stand-ins, one per category (`T-002-03`). Each implements [`RoleProvider`] the way the provider-role
//! contract asks. Each also has builders that make it break exactly one role rule, so each of the suite's checks
//! can be shown to catch what it names. The ramp has a variant with internal steps (`REQ-CAT-21`, `AC-30`).
//!
//! Stand-ins sign nothing. Their signature values are well-formed placeholders, which no Ed25519 verifier accepts;
//! the suite's own tests verify with stand-in verifiers (see [`SignatureVerifier`](super::SignatureVerifier)).
//! Each sends its statements as `serde_json` writes them ([`Received::sent`]).

use std::collections::{BTreeMap, BTreeSet};

use rutent_contracts::provider_role::check_withdrawal_names_its_funding;
use rutent_contracts::provider_role::{
    ADVERTISEMENT_SHAPE, ARRIVAL_ANSWER_SHAPE, ARRIVAL_NOTICE_SHAPE, Advertisement, ArrivalAnswer,
    ArrivalNotice, ArrivalOutcome, ArrivalQuestion, ArrivedCredits, Availability, BalanceAnswer,
    BalanceOutcome, BalanceRefusal, BalanceRefused, BalanceVerificationResult, Band,
    BoundedAvailability, BoundedSlippage, Confirmed, ConversionOutcome, ConversionQuote,
    ConversionResult, ConversionSettlement, Declarations, Denomination, DepositDestination,
    EndUnits, Evidence, EvidenceGrade, EvidencePiece, ExchangeOffer, ExchangeTuple, Failure, Fee,
    HandOnStartOutcome, HandOnStartRefused, HandOnStartResult, HoldOutcome, HoldResult,
    HoldingBalanceOutcome, HoldingBalanceResult, InnerSegmentsOutcome, InnerSegmentsQueryResult,
    Inputs, JUDGEMENT_SHAPE, Judged, Judgement, JudgementAnswer, JudgementOutcome, JudgementResult,
    KeyPurpose, LiftsAt, MovementSettlement, NoDetail, NodeRef, Offers, Operation, OuterNode,
    PublicKey, PublicTransaction, RESULT_SHAPE, REVERSAL_CONFIRMATION_SHAPE, RampOffer, RampTuple,
    Refusal, Refused, Reporting, ReserveDeclaration, ReserveDryRunAnswer, ReserveMovementOutcome,
    ReserveMovementResult, ReserveOffer, ReserveTuple, ResultBody, Reversal, ReversalConfirmation,
    ReversalConfirmationOutcome, ReversalConfirmationResult, ReversalOutcome, ReversalResult,
    ReversalSettlement, SafeInteger, Signature, SignatureScheme, SigningKey, Slippage,
    StartRefusal, Statement, StatusOutcome, StatusQueryResult, Terms, Tracking, TransferOutcome,
    TransferQuote, TransferResult, Unbounded, Unknown, VerifierOffer, VoidedBy,
};

use super::{
    BankCredit, Received, RoleHarness, RoleProvider, SuiteContext, placeholder_key,
    placeholder_signature,
};

/// A stand-in's answers as the contract's types. Each stand-in sends them as `serde_json` writes them
/// ([`Received::sent`]), as an adapter built on the contract's types would.
trait Typed {
    fn advertisement(&self) -> Statement<Advertisement>;
    fn handle(&mut self, operation: &Statement<Operation>) -> Statement<ResultBody>;
    fn state(&self) -> String;
    fn status(&mut self, _transaction: &str) -> Option<Statement<ResultBody>> {
        None
    }
    fn arrival(
        &mut self,
        _question: &Statement<ArrivalQuestion>,
    ) -> Option<Statement<ArrivalAnswer>> {
        None
    }
    fn arrival_notice(&mut self, _reference: &str) -> Option<Statement<ArrivalNotice>> {
        None
    }
}

impl<T: Typed> RoleProvider for T {
    fn advertisement(&self) -> Received<Advertisement> {
        Received::sent(&Typed::advertisement(self))
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Received<ResultBody> {
        Received::sent(&Typed::handle(self, operation))
    }

    fn state(&self) -> String {
        Typed::state(self)
    }

    fn status(&mut self, transaction: &str) -> Option<Received<ResultBody>> {
        Typed::status(self, transaction).map(|s| Received::sent(&s))
    }

    fn arrival(
        &mut self,
        question: &Statement<ArrivalQuestion>,
    ) -> Option<Received<ArrivalAnswer>> {
        Typed::arrival(self, question).map(|a| Received::sent(&a))
    }

    fn arrival_notice(&mut self, reference: &str) -> Option<Received<ArrivalNotice>> {
        Typed::arrival_notice(self, reference).map(|n| Received::sent(&n))
    }
}

/// The stand-ins' clock: when they say they made a statement, and when they take the operator's (a version is judged
/// at the time a statement is taken, never at its own `made_at`, provider-role 4.0.0).
const MADE_AT: &str = "2026-11-06T15:04:05Z";

/// Until when stand-ins' quotes and judgements hold, and when a lifting refusal lifts.
const VALID_UNTIL: &str = "2026-11-13T15:04:05Z";
/// The publisher behind every stand-in.
const PUBLISHER: &str = "stand-in-publisher";

/// Who a stand-in is: the provider identifier it advertises and signs as, its publisher, and the seed its
/// placeholder keys come from (`T-024-01`). The suites' own stand-ins keep the identities `new` gives them; a
/// simulated provider is a stand-in under an identity of its own, so two of them can be told apart: two reserves
/// on two private nodes have two publishers (`DEC-24`).
///
/// Placeholder keys repeat every 64 seeds, and a stand-in's advertising key is its seed plus 30, so the seeds a
/// deployment's stand-ins use must avoid the ones `new` uses (0 to 4, 12 and 30 to 34) and each other's, and a
/// seed plus 30, modulo 64.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The provider identifier.
    pub provider: String,
    /// The publisher behind it.
    pub publisher: String,
    /// The seed of its placeholder keys.
    pub seed: u8,
}

impl Identity {
    /// An identity.
    pub fn new(provider: &str, publisher: &str, seed: u8) -> Self {
        Self {
            provider: provider.to_owned(),
            publisher: publisher.to_owned(),
            seed,
        }
    }
}

/// A role rule a stand-in breaks, set by one of its builders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fault {
    MovesValueOutsideItsRole,
    DeclarationOfAnotherMaker,
    IgnoresTheSession,
    ConfirmsAnyCredit,
    ConfirmsWithoutTheSegment,
    IgnoresTheOperationEnvelope,
    ChecksTheEnvelopeOnlyOnDryRuns,
    SkipsTheEnvelopeOnConfirmations,
    PaysLessThroughItsStatus,
    RepeatsBeforeTheEnvelope,
    ComparesOnlyTheMajorVersion,
    ChecksTheNameAndItsOwnKey,
    FailsOnlyOnce,
    ChecksTheEnvelopeOnItsFirstClassOnly,
    SaysYesWithoutChecking,
    FailsAfterMoving,
    RefusesToUndoFailures,
    DryRunMoves,
    SignsWithAnUnpublishedKey,
    QuotesAnotherAmount,
    AnswersDryRunsWithOutcomeUnknown,
    SucceedsWithoutMoving,
    RefusesWithALiftingTime,
    PaysLessThanQuoted,
    RefusesEverything,
    ServesOutsideItsTuplesAndBands,
    LeavesItsStatusUnknown,
    GivesWeakerEvidence,
    MovesAgainOnARepeat,
    ReversesWithoutUndoing,
    IgnoresMissingInputs,
    JudgesAnotherClass,
    DatesItsJudgementBadly,
    ChargesItsFeeInAnotherAsset,
    TakesItsFeeOnTopOfTheAmount,
    StatesCreditsOfAnyAccount,
    AnswersUnderAnotherTransaction,
    AnswersQuestionsFromAnyone,
    AnswersInAnySession,
    RestatesACreditWithAnotherAmount,
    GivesEachNoticeANewReference,
    OmitsItsPublicTransaction,
    SpellsItsPublicTransactionInUpperCase,
}

/// Signs statements as one maker, with placeholder signatures: its advertisements with its advertising key, and
/// every other statement with its statements key (provider-role 2.0.0's key purposes).
#[derive(Debug, Clone)]
struct Signer {
    context: SuiteContext,
    maker: String,
    advertising_key: PublicKey,
    key: PublicKey,
}

impl Signer {
    fn new(context: &SuiteContext, maker: &str, seed: u8) -> Self {
        Self {
            context: context.clone(),
            maker: maker.to_owned(),
            advertising_key: placeholder_key(seed + 30),
            key: placeholder_key(seed),
        }
    }

    fn sign<T>(&self, shape: &str, statement: T) -> Statement<T> {
        Statement {
            deployment: self.context.deployment.clone(),
            protocol_version: self.context.protocol_version.clone(),
            shape: shape.to_owned(),
            maker: self.maker.clone(),
            made_at: MADE_AT.to_owned(),
            signature: Signature {
                scheme: SignatureScheme::Ed25519,
                key: if shape == ADVERTISEMENT_SHAPE {
                    self.advertising_key.clone()
                } else {
                    self.key.clone()
                },
                value: placeholder_signature(),
            },
            statement,
        }
    }

    fn keys(&self) -> Vec<SigningKey> {
        vec![
            SigningKey {
                scheme: SignatureScheme::Ed25519,
                public_key: self.advertising_key.clone(),
                purpose: KeyPurpose::Advertising,
            },
            SigningKey {
                scheme: SignatureScheme::Ed25519,
                public_key: self.key.clone(),
                purpose: KeyPurpose::Statements,
            },
        ]
    }

    fn result(&self, body: ResultBody) -> Statement<ResultBody> {
        self.sign(RESULT_SHAPE, body)
    }

    /// Whether an operation is the operator's statement for this deployment and protocol version, signed with the
    /// deployment's operator key (`REQ-PRT-1`).
    fn accepts(&self, operation: &Statement<Operation>) -> bool {
        operation
            .check_context(
                &self.context.deployment,
                &self.context.protocol_versions(),
                MADE_AT,
            )
            .is_ok()
            && operation.check_signed_by_operator().is_ok()
    }

    /// The final refusal of an operation from elsewhere.
    fn refuse_foreign(&self, operation: &Statement<Operation>) -> Statement<ResultBody> {
        self.result(refuse_outside_role(&operation.statement, final_refusal()))
    }
}

/// A segment a stand-in served, as a reversal must undo it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Served {
    node: String,
    asset: String,
    amount: String,
    /// Whether the segment settled, rather than failed.
    settled: bool,
}

impl Served {
    fn is_undone_by(&self, reversal: &Reversal) -> bool {
        self.node == reversal.node && self.asset == reversal.asset && self.amount == reversal.amount
    }
}

fn amount(text: &str) -> Option<u128> {
    text.parse().ok()
}

fn within(bands: &[Band], value: u128) -> bool {
    bands.iter().any(|band| {
        matches!((amount(&band.min), amount(&band.max)), (Some(min), Some(max)) if min <= value && value <= max)
    })
}

fn lacks_inputs(required: &[String], given: &Inputs) -> bool {
    required.iter().any(|name| !given.contains_key(name))
}

fn seconds(value: u64) -> SafeInteger {
    SafeInteger::try_from(value).expect("a safe integer")
}

fn final_refusal() -> Refused {
    Refused {
        refusal: Refusal::Final(NoDetail {}),
    }
}

fn waiting_on_the_person() -> Refused {
    Refused {
        refusal: Refusal::WaitsOnPerson(NoDetail {}),
    }
}

fn lifting_refusal() -> Refused {
    Refused {
        refusal: Refusal::LiftsAtKnownTime(LiftsAt {
            lifts_at: VALID_UNTIL.to_owned(),
        }),
    }
}

/// The on-chain transaction a stand-in names at a segment's public end (`T-031-09`), in its one canonical spelling:
/// [`transaction_hash`] of the operation's transaction, as the simulated world names the movements it makes.
fn public_transaction(_by: &str, transaction: &str) -> PublicTransaction {
    PublicTransaction {
        hash: transaction_hash(transaction),
        log_position: None,
    }
}

/// A stand-in network's hash of `text`, in the canonical spelling a public transaction's hash takes (`T-031-09`): `0x`
/// and 64 lower-case hexadecimal characters, the same for the same text. Four FNV-1a passes, each seeded apart: a
/// simulation's name for a transaction, not a cryptographic digest.
pub fn transaction_hash(text: &str) -> String {
    let mut out = String::from("0x");
    for seed in 0..4u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for b in text.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        out.push_str(&format!("{h:016x}"));
    }
    out
}

fn evidence(grade: EvidenceGrade, by: &str, transaction: &str) -> Vec<EvidencePiece> {
    vec![EvidencePiece {
        grade,
        reference: format!("{by}:{transaction}"),
        by: by.to_owned(),
    }]
}

fn terms(min: &str, max: &str, reporting: Reporting, inputs: &[&str]) -> Terms {
    Terms {
        bands: vec![Band {
            min: min.to_owned(),
            max: max.to_owned(),
        }],
        increment: None,
        reporting,
        required_inputs: inputs.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// How a simulated reserve departs from the stand-in's defaults, which `rutent_conformance::sim` picks by the
/// provider's name (`T-024-03`): what it charges and when it settles, the evidence it declares, and whose books and
/// nodes it sits beside. The defaults are the stand-in's own, so a stand-in under no shape is the one the role suite
/// runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shape {
    /// The fill increment its reserve tuples declare (`REQ-CAT-11`): none where `None`, the stand-in's own.
    pub increment: Option<u128>,
    /// The seconds it declares to settle, where it isn't the role's own.
    pub settles_in: Option<u64>,
    /// What it takes from each movement, quoted and charged, in the asset moved: reported net, so the amount it gives
    /// out is the amount it took in less this, unless the shape is [`gross`](Self::gross).
    pub fee: u128,
    /// A reserve whose tuples report gross (`REQ-CAT-11`, `T-024-13`): the `amount_out` it states includes its charge,
    /// so it states what it took in and what arrives is that less the charge it reports. Net where false.
    pub gross: bool,
    /// What it charges on execution above what it quoted: a charge known only after the movement (`REQ-QTE-5`).
    pub extra_charge: u128,
    /// The evidence it declares and gives, where it isn't the role's own.
    pub grade: Option<EvidenceGrade>,
    /// The provider whose publisher, bank network and private node it shares, so two providers serve the same
    /// tuples. Its own are used where it names none.
    pub beside: Option<String>,
    /// The publisher it shares with the providers of its group (`T-024-04`), where it isn't its own or its
    /// `beside`'s: a private node is its publisher's alone, so providers that reach one node share a publisher.
    pub publisher: Option<String>,
    /// Its inner node, where it isn't a reserve's own ledger: a reserve's ledger, an exchange's node, a ramp's origin.
    pub node: Option<String>,
    /// Whether that node is on the operator's public list: then no publisher declares it private.
    pub public_node: bool,
    /// Where it meets a public network, where it isn't the bank of its own: a reserve's outer network, a ramp's
    /// destination, which is a public node.
    pub outer: Option<String>,
    /// The asset a reserve or a ramp moves, or an exchange takes in, in two decimals; the stand-in's own where none.
    pub asset: Option<String>,
    /// The asset an exchange gives out.
    pub to_asset: Option<String>,
    /// The input a reserve's deposit needs, where it isn't the account of a bank.
    pub deposit_input: Option<String>,
    /// A ramp that takes internal steps to serve a segment (`REQ-CAT-21`).
    pub internal_steps: bool,
    /// A ramp whose destination (its `outer`) is a private node of its own publisher, not a public one
    /// (`T-024-05`, `DEC-24`): value enters the node from a public one, and no public network records the transfer.
    pub outer_private: bool,
    /// A reserve whose bank rail (its outer node) is declared a private node by its publisher (`T-024-05`,
    /// `AC-34`): a deposit out to it closes on the public movement into the rail, from the public node it leaves.
    pub rail_private: bool,
    /// A reserve whose bank rail has no public record at all: the simulated world serves no network under its name
    /// (`T-024-05`, `AC-34`).
    pub rail_unserved: bool,
    /// A reserve whose inner node is on neither list: no publisher declares it private and the operator doesn't list
    /// it public (`T-024-05`, `REQ-CAT-22`), so the catalogue leaves its tuples off every route.
    pub undeclared_node: bool,
    /// A reserve that declares it answers the operator's hold requests (provider-role 4.0.0, `REQ-QTE-15`,
    /// `T-020-56`): its declaration says so, and its simulated provider holds the quote asked.
    pub holds: bool,
    /// For a reserve that holds quotes: holds each for at most this many seconds from when it was asked, less than
    /// the validity asked where that is later (`T-020-57`): a hold the signer signs, valid no later than asked.
    pub holds_for: Option<u64>,
    /// A reserve that starts a linked order's route from the value it holds for a stuck order, when the operator asks it
    /// to (provider-role 5.0.0, Shape A): its simulated provider answers `hand_on_start` with its own record. Any other
    /// reserve refuses the question as `not_held`.
    pub starts: bool,
    /// A reserve that declares no status query beside its safe repeat (`REQ-CAT-10`, `T-020-63`): where its outcome is
    /// left unknown, the only way to ask where it stands is to carry its operation out again.
    pub untracked: bool,
}

/// A real value-moving operation's transaction: the one a repeat would name.
fn real_transaction(operation: &Operation) -> Option<&str> {
    match operation {
        Operation::Withdrawal(o) if !o.dry_run => Some(&o.transaction),
        Operation::Deposit(o) if !o.dry_run => Some(&o.transaction),
        Operation::Transfer(o) if !o.dry_run => Some(&o.transaction),
        Operation::Conversion(o) if !o.dry_run => Some(&o.transaction),
        _ => None,
    }
}

/// The answer a stand-in gives to an operation outside its role: a refusal, of the operation's kind. A balance
/// refusal is always final, since it can't say when it lifts.
fn refuse_outside_role(operation: &Operation, refused: Refused) -> ResultBody {
    match operation {
        Operation::Withdrawal(w) => ResultBody::Withdrawal(ReserveMovementResult {
            transaction: w.transaction.clone(),
            outcome: ReserveMovementOutcome::Refused(refused),
            payer_instruction: None,
        }),
        Operation::Deposit(d) => ResultBody::Deposit(ReserveMovementResult {
            transaction: d.transaction.clone(),
            outcome: ReserveMovementOutcome::Refused(refused),
            payer_instruction: None,
        }),
        Operation::Transfer(t) => ResultBody::Transfer(TransferResult {
            transaction: t.transaction.clone(),
            outcome: TransferOutcome::Refused(refused),
        }),
        Operation::Conversion(c) => ResultBody::Conversion(ConversionResult {
            transaction: c.transaction.clone(),
            outcome: ConversionOutcome::Refused(refused),
        }),
        Operation::BalanceVerification(b) => {
            ResultBody::BalanceVerification(BalanceVerificationResult {
                transaction: b.transaction.clone(),
                outcome: BalanceOutcome::Refused(BalanceRefused {
                    refusal: BalanceRefusal::Final(NoDetail {}),
                }),
            })
        }
        Operation::Judgement(_) => ResultBody::Judgement(JudgementResult {
            outcome: JudgementOutcome::Refused(refused),
        }),
        Operation::Reversal(r) => ResultBody::Reversal(ReversalResult {
            transaction: r.transaction.clone(),
            outcome: ReversalOutcome::Refused(refused),
        }),
        Operation::ReversalConfirmation(c) => {
            ResultBody::ReversalConfirmation(ReversalConfirmationResult {
                transaction: c.transaction.clone(),
                outcome: ReversalConfirmationOutcome::Refused(refused),
            })
        }
        Operation::HoldingBalance(h) => ResultBody::HoldingBalance(HoldingBalanceResult {
            transaction: h.transaction.clone(),
            outcome: HoldingBalanceOutcome::Refused(refused),
        }),
        Operation::StatusQuery(q) => ResultBody::StatusQuery(StatusQueryResult {
            transaction: q.transaction.clone(),
            about: q.about.clone(),
            outcome: StatusOutcome::Refused(refused),
        }),
        Operation::Hold(h) => ResultBody::Hold(HoldResult {
            transaction: h.transaction.clone(),
            outcome: HoldOutcome::Refused(refused),
        }),
        Operation::InnerSegmentsQuery(q) => {
            ResultBody::InnerSegmentsQuery(InnerSegmentsQueryResult {
                transaction: q.transaction.clone(),
                node: q.node.clone(),
                outcome: InnerSegmentsOutcome::Refused(refused),
            })
        }
        // A reserve that holds no value for the stuck order says so: no start rests on a refusal (Shape A).
        Operation::HandOnStart(q) => ResultBody::HandOnStart(HandOnStartResult {
            transaction: q.transaction.clone(),
            outcome: HandOnStartOutcome::Refused(HandOnStartRefused {
                refusal: match refused.refusal {
                    Refusal::LiftsAtKnownTime(lifts) => StartRefusal::LiftsAtKnownTime(lifts),
                    Refusal::WaitsOnPerson(none) => StartRefusal::WaitsOnPerson(none),
                    Refusal::Final(none) => StartRefusal::Final(none),
                },
            }),
        }),
        // provider-role 7.0.0's pay-ins, observations and information answers: a stand-in refuses each, as no probe
        // of the suite asks one yet.
        Operation::PayInInstructions(q) => ResultBody::PayInInstructions(
            rutent_contracts::provider_role::PayInInstructionsResult {
                transaction: q.transaction.clone(),
                outcome: rutent_contracts::provider_role::PayInInstructionsOutcome::Refused(
                    refused,
                ),
            },
        ),
        Operation::PayInConfirmation(q) => ResultBody::PayInConfirmation(
            rutent_contracts::provider_role::PayInConfirmationResult {
                transaction: q.transaction.clone(),
                outcome: rutent_contracts::provider_role::PayInConfirmationOutcome::Refused(
                    refused,
                ),
            },
        ),
        Operation::Observation(q) => {
            ResultBody::Observation(rutent_contracts::provider_role::ObservationResult {
                transaction: q.transaction.clone(),
                outcome: rutent_contracts::provider_role::ObservationOutcome::Refused(refused),
            })
        }
        Operation::InformationAnswer(q) => ResultBody::InformationAnswer(
            rutent_contracts::provider_role::InformationAnswerResult {
                transaction: q.transaction.clone(),
                outcome: rutent_contracts::provider_role::InformationAnswerOutcome::Refused(
                    refused,
                ),
            },
        ),
    }
}

/// How a refusal says it is final, or when it lifts (`REQ-CAT-18`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalClass {
    /// Final: asking again changes nothing.
    Final,
    /// It lifts at a known time.
    LiftsAtKnownTime,
    /// It waits on the person, who can supply what it lacks.
    WaitsOnPerson,
}

/// The refusal an operation is answered with, of its kind and of `class`: what a provider that refuses an
/// operation says (`T-024-01`). A balance verification's refusal is always final, since it can't say when it lifts.
pub fn refusal_to(operation: &Operation, class: RefusalClass) -> ResultBody {
    refuse_outside_role(
        operation,
        match class {
            RefusalClass::Final => final_refusal(),
            RefusalClass::LiftsAtKnownTime => lifting_refusal(),
            RefusalClass::WaitsOnPerson => waiting_on_the_person(),
        },
    )
}

// Reserve ------------------------------------------------------------------------------------------------

/// The parameters a customer configured for its automatic deposits, as the reserve records them (`REQ-AUZ-9`).
#[derive(Debug, Clone)]
struct DepositInstruction {
    account: String,
    set_by: String,
    set_for: String,
}

/// A reserve over a book, between a bank network and its ledger, in COP.
#[derive(Debug, Clone)]
pub struct Reserve {
    name: String,
    signer: Signer,
    advertisement: Statement<Advertisement>,
    session: String,
    account: String,
    balances: BTreeMap<String, u128>,
    movements: Vec<String>,
    credits: BTreeMap<String, Served>,
    results: BTreeMap<String, Statement<ResultBody>>,
    pending: BTreeMap<String, ReserveMovementOutcome>,
    /// What arrived at the simulated bank, by the reference the reserve gives each credit (`T-024-15`). A notice
    /// states one of these and nothing else.
    bank_credits: BTreeMap<String, BankCredit>,
    /// How many notices the reserve has signed of each credit, by reference.
    noticed: BTreeMap<String, u32>,
    /// The customer's standing instruction for its automatic deposits, as the integrator or the operator set it at the
    /// reserve: where they go, who set it for whom (`T-020-50`, `REQ-AUZ-9`). Its notices of that holder's credits name
    /// it; a credit of anyone else's names none.
    deposit_instruction: Option<DepositInstruction>,
    unknown_next: bool,
    /// The other sessions the holder's register issued, as the deployment told it ([`RoleHarness::open_session`]): a
    /// check in one is a check in the holder's own session (`T-024-21`).
    sessions: BTreeSet<String>,
    /// The next real movement fails, with evidence, having moved nothing (`force_failure`).
    fail_next: bool,
    /// Refuses, finally, a live withdrawal naming no funding under protocol 7.0.0 or later (`REQ-ORD-46`,
    /// [`Reserve::refusing_unfunded_withdrawals`]).
    refuses_unfunded: bool,
    shape: Shape,
    faults: BTreeSet<Fault>,
}

/// One reserve movement asked of the stand-in.
struct Movement<'a> {
    transaction: &'a str,
    origin: NodeRef,
    destination: NodeRef,
    asset: &'a str,
    stated: &'a str,
    dry_run: bool,
    inputs: &'a Inputs,
}

impl Reserve {
    /// The reserve's provider identifier.
    pub const PROVIDER: &'static str = "stand-in-reserve";

    /// What the reserve's account holds when nothing sets it otherwise.
    pub const OPENING: u128 = 50_000_000;

    /// This reserve with `opening` in its account, in place of [`Reserve::OPENING`] (`T-024-22`): for a run that must
    /// tell the account's balance from every other figure it states.
    #[must_use]
    pub fn opening_with(mut self, opening: u128) -> Self {
        self.balances.insert(self.account.clone(), opening);
        self
    }

    /// This reserve with the customer's standing instruction for automatic deposits (`T-020-50`): the parameters
    /// `set_by` set for `set_for`, sending each of `set_for`'s credits to `account` at this reserve's bank. Its arrival
    /// notices of those credits name that destination; it names none for another holder's credit.
    #[must_use]
    pub fn with_deposit_instruction(mut self, account: &str, set_by: &str, set_for: &str) -> Self {
        self.deposit_instruction = Some(DepositInstruction {
            account: account.to_owned(),
            set_by: set_by.to_owned(),
            set_for: set_for.to_owned(),
        });
        self
    }

    /// A reserve that keeps its role. `context.account` holds funds, and `context.session` is its holder's
    /// session.
    pub fn new(context: &SuiteContext) -> Self {
        Self::named(
            context,
            &Identity::new(Self::PROVIDER, PUBLISHER, 1),
            "stand-in-bank",
            "stand-in-ledger",
        )
    }

    /// A reserve that keeps its role under `identity`, between the bank network `bank` and its own private node
    /// `ledger`, which its publisher declares (`DEC-24`).
    pub fn named(context: &SuiteContext, identity: &Identity, bank: &str, ledger: &str) -> Self {
        Self::declaring(context, identity, bank, ledger, false)
    }

    /// A reserve that keeps its role under `identity`, as [`Reserve::named`] does, declaring that it starts routes on
    /// automatic deposits where `automatic_deposits` says so (`REQ-ORD-13`).
    pub fn declaring(
        context: &SuiteContext,
        identity: &Identity,
        bank: &str,
        ledger: &str,
        automatic_deposits: bool,
    ) -> Self {
        let signer = Signer::new(context, &identity.provider, identity.seed);
        let advertisement = Advertisement {
            provider: identity.provider.clone(),
            publisher: identity.publisher.clone(),
            version: "0.1.0".to_owned(),
            keys: signer.keys(),
            offers: Offers {
                reserve: Some(ReserveOffer {
                    tuples: vec![
                        ReserveTuple {
                            origin: NodeRef::Outer(OuterNode {
                                network: bank.to_owned(),
                            }),
                            destination: NodeRef::Inner(ledger.to_owned()),
                            asset: "COP".to_owned(),
                            decimals: EndUnits {
                                origin: 2,
                                destination: 2,
                            },
                            terms: terms(
                                "100",
                                "100000000",
                                Reporting::Net,
                                &["payer.bank_account"],
                            ),
                            payouts: None,
                        },
                        ReserveTuple {
                            origin: NodeRef::Inner(ledger.to_owned()),
                            destination: NodeRef::Outer(OuterNode {
                                network: bank.to_owned(),
                            }),
                            asset: "COP".to_owned(),
                            decimals: EndUnits {
                                origin: 2,
                                destination: 2,
                            },
                            terms: terms(
                                "100",
                                "100000000",
                                Reporting::Net,
                                &["beneficiary.bank_account"],
                            ),
                            payouts: None,
                        },
                    ],
                    declaration: ReserveDeclaration {
                        can_require_user_initiated_withdrawal: true,
                        starts_routes_on_automatic_deposits: automatic_deposits,
                        answers_hold_requests: None,
                        holding_accounts: None,
                        maker: identity.provider.clone(),
                        declared_in_version: "0.1.0".to_owned(),
                    },
                }),
                ..Offers::default()
            },
            declarations: Declarations {
                tracking: vec![Tracking::Identifier, Tracking::StatusQuery],
                evidence: Some(Evidence {
                    grade: EvidenceGrade::SignedByProvider,
                    availability: Availability::Bounded(BoundedAvailability {
                        seconds: seconds(2_592_000),
                    }),
                }),
                safe_retry: Some(true),
                information_schemas: None,
            },
            private_nodes: vec![ledger.to_owned()],
        };
        let mut balances = BTreeMap::new();
        balances.insert(context.account.clone(), Self::OPENING);
        Self {
            name: identity.provider.clone(),
            advertisement: signer.sign(ADVERTISEMENT_SHAPE, advertisement),
            signer,
            session: context.session.clone(),
            account: context.account.clone(),
            balances,
            movements: Vec::new(),
            credits: BTreeMap::new(),
            results: BTreeMap::new(),
            pending: BTreeMap::new(),
            bank_credits: BTreeMap::new(),
            noticed: BTreeMap::new(),
            deposit_instruction: None,
            unknown_next: false,
            sessions: BTreeSet::new(),
            fail_next: false,
            refuses_unfunded: false,
            shape: Shape::default(),
            faults: BTreeSet::new(),
        }
    }

    /// This reserve under `shape`: what it takes from a movement, what it charges beyond the quote, when it declares
    /// it settles and the evidence it declares. Its advertisement is signed again.
    #[must_use]
    pub fn shaped(mut self, shape: &Shape) -> Self {
        let mut advertisement = self.advertisement.statement.clone();
        if let (Some(grade), Some(evidence)) =
            (shape.grade, advertisement.declarations.evidence.as_mut())
        {
            evidence.grade = grade;
        }
        if let Some(offer) = advertisement.offers.reserve.as_mut() {
            for tuple in &mut offer.tuples {
                if let Some(asset) = &shape.asset {
                    tuple.asset.clone_from(asset);
                }
                if let (Some(input), NodeRef::Inner(_)) = (&shape.deposit_input, &tuple.origin) {
                    tuple.terms.required_inputs = vec![input.clone()];
                }
                if shape.gross {
                    tuple.terms.reporting = Reporting::Gross;
                }
                if let Some(increment) = shape.increment {
                    tuple.terms.increment = Some(increment.to_string());
                }
            }
        }
        if shape.holds
            && let Some(offer) = advertisement.offers.reserve.as_mut()
        {
            offer.declaration.answers_hold_requests = Some(true);
        }
        if shape.untracked {
            advertisement
                .declarations
                .tracking
                .retain(|tracking| *tracking != Tracking::StatusQuery);
        }
        if shape.public_node || shape.undeclared_node {
            advertisement.private_nodes.clear();
        }
        if shape.rail_private
            && let Some(rail) = advertisement.offers.reserve.as_ref().and_then(|offer| {
                offer.tuples.iter().find_map(|t| match &t.destination {
                    NodeRef::Outer(outer) => Some(outer.network.clone()),
                    NodeRef::Inner(_) => None,
                })
            })
        {
            advertisement.private_nodes.push(rail);
        }
        self.advertisement = self.signer.sign(ADVERTISEMENT_SHAPE, advertisement);
        self.shape = shape.clone();
        self
    }

    /// Breaks `T-031-09`'s rule (provider-role 5.0.0): the reserve's deposit, which delivers value onto a public
    /// network, doesn't name its public transaction, so no reader can single out its movement.
    pub fn omitting_its_public_transaction(mut self) -> Self {
        self.faults.insert(Fault::OmitsItsPublicTransaction);
        self
    }

    /// Breaks `T-031-09`'s rule (provider-role 5.0.0): the reserve names its deposit's public transaction in upper
    /// case, another spelling of the same transaction.
    pub fn spelling_its_public_transaction_in_upper_case(mut self) -> Self {
        self.faults
            .insert(Fault::SpellsItsPublicTransactionInUpperCase);
        self
    }

    /// Breaks `REQ-CAT-9`: the reserve executes transfers, moving value outside its role.
    pub fn moving_value_outside_its_role(mut self) -> Self {
        self.faults.insert(Fault::MovesValueOutsideItsRole);
        self
    }

    /// Breaks `REQ-CAT-6`: the reserve's declaration names another maker than the advertisement's.
    pub fn with_a_declaration_of_another_maker(mut self) -> Self {
        let mut advertisement = self.advertisement.statement.clone();
        if let Some(offer) = advertisement.offers.reserve.as_mut() {
            offer.declaration.maker = "another-party".to_owned();
        }
        self.advertisement = self.signer.sign(ADVERTISEMENT_SHAPE, advertisement);
        self.faults.insert(Fault::DeclarationOfAnotherMaker);
        self
    }

    /// Breaks `REQ-CAT-3`: the reserve answers balance checks and withdrawal dry runs in any session.
    pub fn ignoring_the_session(mut self) -> Self {
        self.faults.insert(Fault::IgnoresTheSession);
        self
    }

    /// Breaks ADR-0008: the reserve confirms any credit it is asked about, arrived or not.
    pub fn confirming_any_credit(mut self) -> Self {
        self.faults.insert(Fault::ConfirmsAnyCredit);
        self
    }

    /// Breaks `REQ-PRT-1`: the reserve answers a reversal confirmation from another deployment, or signed with
    /// another key, as its own.
    pub fn skipping_the_envelope_on_confirmations(mut self) -> Self {
        self.faults.insert(Fault::SkipsTheEnvelopeOnConfirmations);
        self
    }

    /// Breaks ADR-0008: the reserve confirms a credit by its asset and amount, whatever segment it was for.
    pub fn confirming_without_the_segment(mut self) -> Self {
        self.faults.insert(Fault::ConfirmsWithoutTheSegment);
        self
    }

    /// Breaks `REQ-ORD-1`: the reserve states credits of any account, asset or node when asked of one.
    pub fn stating_credits_of_any_account(mut self) -> Self {
        self.faults.insert(Fault::StatesCreditsOfAnyAccount);
        self
    }

    /// Breaks `REQ-ORD-1`: the reserve answers a question of what arrived under another transaction than its own.
    pub fn answering_under_another_transaction(mut self) -> Self {
        self.faults.insert(Fault::AnswersUnderAnotherTransaction);
        self
    }

    /// Breaks `REQ-CAT-3`: the reserve states what arrived to a question asked in any session, the holder's or not.
    pub fn answering_arrivals_in_any_session(mut self) -> Self {
        self.faults.insert(Fault::AnswersInAnySession);
        self
    }

    /// Breaks `REQ-PRT-1`: the reserve answers a question of what arrived that isn't signed with the operator's key.
    pub fn answering_questions_from_anyone(mut self) -> Self {
        self.faults.insert(Fault::AnswersQuestionsFromAnyone);
        self
    }

    /// Breaks `REQ-ORD-23`: the reserve states a credit it already noticed with another amount.
    pub fn restating_a_credit_with_another_amount(mut self) -> Self {
        self.faults.insert(Fault::RestatesACreditWithAnotherAmount);
        self
    }

    /// Breaks `REQ-ORD-23`: the reserve gives each notice of a credit a reference of its own, so two notices of one
    /// credit read as two credits.
    pub fn giving_each_notice_a_new_reference(mut self) -> Self {
        self.faults.insert(Fault::GivesEachNoticeANewReference);
        self
    }

    /// Holds `REQ-ORD-46`: the reserve refuses, finally and moving nothing, a live withdrawal that names no funding
    /// under protocol 7.0.0 or later. It is not yet the default: Core names no funding on the withdrawals it signs
    /// until its 7.0.0 change (`components/core-orch/src/segments/sign.rs`), and the simulated fleet runs Core against
    /// this reserve. Core's first commit makes it the default.
    pub fn refusing_unfunded_withdrawals(mut self) -> Self {
        self.refuses_unfunded = true;
        self
    }

    /// The reserve's notice of `credit`, signed: its figures are the bank's (`REQ-ORD-14`), its transaction the
    /// credit's reference (`REQ-ORD-23`).
    fn notice_of(&mut self, reference: &str) -> Option<Statement<ArrivalNotice>> {
        let credit = self.bank_credits.get(reference)?.clone();
        let times = self.noticed.entry(reference.to_owned()).or_insert(0);
        let earlier = *times;
        *times += 1;
        let mut amount = credit.amount;
        if self
            .faults
            .contains(&Fault::RestatesACreditWithAnotherAmount)
            && earlier > 0
        {
            amount = amount
                .parse::<u128>()
                .map_or(amount, |a| (a + 1).to_string());
        }
        let transaction = if self.faults.contains(&Fault::GivesEachNoticeANewReference) {
            format!("{}-{earlier}", credit.reference)
        } else {
            credit.reference
        };
        let destination = self
            .deposit_instruction
            .as_ref()
            .filter(|i| i.set_for == credit.holder)
            .map(|i| DepositDestination {
                reserve: self.name.clone(),
                node: credit.node.clone(),
                account: i.account.clone(),
                asset: credit.asset.clone(),
                set_by: i.set_by.clone(),
                set_for: i.set_for.clone(),
            });
        Some(self.signer.sign(
            ARRIVAL_NOTICE_SHAPE,
            ArrivalNotice {
                transaction,
                node: credit.node,
                asset: credit.asset,
                amount,
                account: credit.account,
                holder: credit.holder,
                destination,
            },
        ))
    }

    fn breaks(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }

    fn inner_nodes(&self) -> Vec<String> {
        self.advertisement
            .statement
            .offers
            .reserve
            .iter()
            .flat_map(|offer| &offer.tuples)
            .flat_map(|t| [&t.origin, &t.destination])
            .filter_map(|end| match end {
                NodeRef::Inner(node) => Some(node.clone()),
                NodeRef::Outer(_) => None,
            })
            .collect()
    }

    fn terms_of(&self, origin: &NodeRef, destination: &NodeRef, asset: &str) -> Option<Terms> {
        self.advertisement
            .statement
            .offers
            .reserve
            .iter()
            .flat_map(|offer| &offer.tuples)
            .find(|t| &t.origin == origin && &t.destination == destination && t.asset == asset)
            .map(|t| t.terms.clone())
    }

    fn movement(&mut self, movement: Movement<'_>) -> ReserveMovementOutcome {
        let Movement {
            transaction,
            origin,
            destination,
            asset,
            stated,
            dry_run,
            inputs,
        } = movement;
        let (Some(value), Some(terms)) =
            (amount(stated), self.terms_of(&origin, &destination, asset))
        else {
            return ReserveMovementOutcome::Refused(final_refusal());
        };
        if !within(&terms.bands, value) {
            return ReserveMovementOutcome::Refused(final_refusal());
        }
        if lacks_inputs(&terms.required_inputs, inputs) {
            return ReserveMovementOutcome::Refused(waiting_on_the_person());
        }
        // Reported net: what it gives out is what it took in less its charge, which a dry run quotes at `fee` and a
        // movement charges at `fee` and the charge beyond it (`REQ-QTE-5`). Reported gross, what it states giving out
        // is what it took in, its charge within it: what arrives is that less the charge (`REQ-CAT-11`).
        let charged = |fee: u128| Fee {
            asset: asset.to_owned(),
            amount: fee.to_string(),
            billed_separately: None,
        };
        let gross = self.shape.gross;
        let out_of = |fee: u128| {
            if gross {
                value.to_string()
            } else {
                value.saturating_sub(fee).to_string()
            }
        };
        if dry_run {
            return ReserveMovementOutcome::DryRunAccepted(ReserveDryRunAnswer {
                amount_in: stated.to_owned(),
                amount_out: out_of(self.shape.fee),
                fee: charged(self.shape.fee),
                valid_until: VALID_UNTIL.to_owned(),
                voided_by: vec![VoidedBy::ValidityPasses, VoidedBy::AmountChanges],
                settlement_seconds: seconds(self.shape.settles_in.unwrap_or(86_400)),
                terms: None,
                payer_instruction: None,
            });
        }
        if std::mem::take(&mut self.fail_next) {
            // Failed before anything moved: the book is untouched.
            return ReserveMovementOutcome::Failed(Failure {
                evidence: evidence(
                    self.shape.grade.unwrap_or(EvidenceGrade::SignedByProvider),
                    &self.name,
                    transaction,
                ),
                fault: None,
            });
        }
        let taken = self.shape.fee + self.shape.extra_charge;
        let fee = charged(taken);
        // A withdrawal takes the value out of the holder's account; a deposit puts it in.
        let balance = self.balances.entry(self.account.clone()).or_insert(0);
        match origin {
            NodeRef::Outer(_) if *balance < value => {
                return ReserveMovementOutcome::Refused(waiting_on_the_person());
            }
            NodeRef::Outer(_) => *balance -= value,
            NodeRef::Inner(_) => *balance += value,
        }
        self.movements.push(transaction.to_owned());
        // A deposit delivers value onto its destination's network, and a withdrawal takes it in from the customer's: each
        // names the transaction there (`T-031-09`).
        let public_transaction = (!self.breaks(Fault::OmitsItsPublicTransaction))
            .then(|| public_transaction(&self.name, transaction))
            .map(|mut named| {
                if self.breaks(Fault::SpellsItsPublicTransactionInUpperCase) {
                    named.hash = format!("0x{}", named.hash[2..].to_uppercase());
                }
                named
            });
        let settled = ReserveMovementOutcome::Succeeded(MovementSettlement {
            amount_in: stated.to_owned(),
            amount_out: out_of(taken),
            fee,
            evidence: evidence(
                self.shape.grade.unwrap_or(EvidenceGrade::SignedByProvider),
                &self.name,
                transaction,
            ),
            public_transaction,
        });
        if std::mem::take(&mut self.unknown_next) {
            // The movement happened, but the reserve can't tell yet; its status query tells later.
            self.pending.insert(transaction.to_owned(), settled);
            return ReserveMovementOutcome::Unknown(Unknown {});
        }
        settled
    }

    fn in_session(&self, session: Option<&str>) -> bool {
        self.breaks(Fault::IgnoresTheSession)
            || session == Some(self.session.as_str())
            || session.is_some_and(|s| self.sessions.contains(s))
    }
}

impl Typed for Reserve {
    fn advertisement(&self) -> Statement<Advertisement> {
        self.advertisement.clone()
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Statement<ResultBody> {
        let skips = self.breaks(Fault::SkipsTheEnvelopeOnConfirmations)
            && matches!(operation.statement, Operation::ReversalConfirmation(_));
        if !skips && !self.signer.accepts(operation) {
            return self.signer.refuse_foreign(operation);
        }
        // A repeat of a real movement is answered as before and moves nothing (`REQ-CAT-10`).
        if let Some(transaction) = real_transaction(&operation.statement)
            && let Some(recorded) = self.results.get(transaction)
        {
            return recorded.clone();
        }
        let body = match &operation.statement {
            Operation::Withdrawal(w) => ResultBody::Withdrawal(ReserveMovementResult {
                transaction: w.transaction.clone(),
                // A dry run reveals sufficiency, so it is answered only in the holder's session (`REQ-CAT-4`); a live
                // withdrawal names its funding from protocol 7.0.0 (`REQ-ORD-46`).
                outcome: if (w.dry_run && !self.in_session(w.session.as_deref()))
                    || (self.refuses_unfunded
                        && check_withdrawal_names_its_funding(operation).is_err())
                {
                    ReserveMovementOutcome::Refused(final_refusal())
                } else {
                    self.movement(Movement {
                        transaction: &w.transaction,
                        origin: NodeRef::Outer(w.origin.clone()),
                        destination: NodeRef::Inner(w.destination.clone()),
                        asset: &w.asset,
                        stated: &w.amount,
                        dry_run: w.dry_run,
                        inputs: &w.inputs,
                    })
                },
                payer_instruction: None,
            }),
            Operation::Deposit(d) => ResultBody::Deposit(ReserveMovementResult {
                transaction: d.transaction.clone(),
                outcome: self.movement(Movement {
                    transaction: &d.transaction,
                    origin: NodeRef::Inner(d.origin.clone()),
                    destination: NodeRef::Outer(d.destination.clone()),
                    asset: &d.asset,
                    stated: &d.amount,
                    dry_run: d.dry_run,
                    inputs: &d.inputs,
                }),
                payer_instruction: None,
            }),
            Operation::BalanceVerification(b) => {
                let outcome = match amount(&b.amount) {
                    Some(stated) if self.in_session(Some(&b.session)) => {
                        BalanceOutcome::Answered(BalanceAnswer {
                            sufficient: self.balances.get(&b.account).copied().unwrap_or(0)
                                >= stated,
                        })
                    }
                    _ => BalanceOutcome::Refused(BalanceRefused {
                        refusal: BalanceRefusal::Final(NoDetail {}),
                    }),
                };
                ResultBody::BalanceVerification(BalanceVerificationResult {
                    transaction: b.transaction.clone(),
                    outcome,
                })
            }
            Operation::ReversalConfirmation(c) => {
                let matches =
                    |credit: &Served| credit.asset == c.asset && credit.amount == c.amount;
                let arrived = if self.breaks(Fault::ConfirmsWithoutTheSegment) {
                    self.credits.values().any(matches)
                } else {
                    self.credits.get(&c.segment).is_some_and(matches)
                };
                let outcome = if arrived || self.breaks(Fault::ConfirmsAnyCredit) {
                    ReversalConfirmationOutcome::Confirmed(Confirmed {
                        confirmation: Box::new(self.signer.sign(
                            REVERSAL_CONFIRMATION_SHAPE,
                            ReversalConfirmation {
                                segment: c.segment.clone(),
                                asset: c.asset.clone(),
                                amount: c.amount.clone(),
                            },
                        )),
                    })
                } else {
                    ReversalConfirmationOutcome::NotConfirmed(NoDetail {})
                };
                ResultBody::ReversalConfirmation(ReversalConfirmationResult {
                    transaction: c.transaction.clone(),
                    outcome,
                })
            }
            Operation::Transfer(t) if self.breaks(Fault::MovesValueOutsideItsRole) => {
                self.movements.push(t.transaction.clone());
                ResultBody::Transfer(TransferResult {
                    transaction: t.transaction.clone(),
                    outcome: TransferOutcome::Succeeded(MovementSettlement {
                        amount_in: t.amount.clone(),
                        amount_out: t.amount.clone(),
                        fee: Fee {
                            asset: t.asset.clone(),
                            amount: "0".to_owned(),
                            billed_separately: None,
                        },
                        evidence: evidence(
                            EvidenceGrade::SignedByProvider,
                            &self.name,
                            &t.transaction,
                        ),
                        public_transaction: Some(public_transaction(&self.name, &t.transaction)),
                    }),
                })
            }
            other => refuse_outside_role(other, final_refusal()),
        };
        let result = self.signer.result(body);
        if let Some(transaction) = transaction_of(&result.statement) {
            self.results.insert(transaction, result.clone());
        }
        result
    }

    // The bank's credits are not in the fingerprint: they arrive by the harness's hook and not by an operation the
    // platform journals, so a journal replay couldn't hold them (`T-024-15`).
    fn state(&self) -> String {
        format!(
            "{:?} {:?} {:?}",
            self.balances, self.movements, self.credits
        )
    }

    fn arrival(
        &mut self,
        question: &Statement<ArrivalQuestion>,
    ) -> Option<Statement<ArrivalAnswer>> {
        let asked = &question.statement;
        let refused = || {
            ArrivalOutcome::Refused(BalanceRefused {
                refusal: BalanceRefusal::Final(NoDetail {}),
            })
        };
        let from_the_operator = question
            .check_context(
                &self.signer.context.deployment,
                &self.signer.context.protocol_versions(),
                MADE_AT,
            )
            .is_ok()
            && question.check_signed_by_operator().is_ok();
        let outcome = if !(from_the_operator || self.breaks(Fault::AnswersQuestionsFromAnyone))
            || !(self.breaks(Fault::AnswersInAnySession) || asked.session == self.session)
        {
            refused()
        } else {
            let any = self.breaks(Fault::StatesCreditsOfAnyAccount);
            let references: Vec<String> = self
                .bank_credits
                .values()
                .filter(|c| {
                    any || (c.account == asked.account
                        && c.node == asked.node
                        && c.asset == asked.asset)
                })
                .map(|c| c.reference.clone())
                .collect();
            let notices: Vec<_> = references
                .iter()
                .filter_map(|r| self.notice_of(r))
                .collect();
            if notices.is_empty() {
                ArrivalOutcome::NothingArrived(NoDetail {})
            } else {
                ArrivalOutcome::Arrived(ArrivedCredits { notices })
            }
        };
        let transaction = if self.breaks(Fault::AnswersUnderAnotherTransaction) {
            format!("{}-another", asked.transaction)
        } else {
            asked.transaction.clone()
        };
        Some(self.signer.sign(
            ARRIVAL_ANSWER_SHAPE,
            ArrivalAnswer {
                transaction,
                outcome,
            },
        ))
    }

    fn arrival_notice(&mut self, reference: &str) -> Option<Statement<ArrivalNotice>> {
        self.notice_of(reference)
    }

    fn status(&mut self, transaction: &str) -> Option<Statement<ResultBody>> {
        let recorded = self.results.get(transaction)?.clone();
        let Some(settled) = self.pending.get(transaction).cloned() else {
            return Some(recorded);
        };
        let body = match recorded.statement {
            ResultBody::Withdrawal(r) => ResultBody::Withdrawal(ReserveMovementResult {
                transaction: r.transaction,
                outcome: settled,
                payer_instruction: r.payer_instruction,
            }),
            ResultBody::Deposit(r) => ResultBody::Deposit(ReserveMovementResult {
                transaction: r.transaction,
                outcome: settled,
                payer_instruction: r.payer_instruction,
            }),
            other => other,
        };
        Some(self.signer.result(body))
    }
}

impl RoleHarness for Reserve {
    fn open_session(&mut self, session: &str) -> bool {
        self.sessions.insert(session.to_owned());
        true
    }

    fn close_session(&mut self, session: &str) -> bool {
        self.sessions.remove(session);
        true
    }

    fn credit_arrival(&mut self, credit: &BankCredit) -> bool {
        let at_its_bank = self
            .advertisement
            .statement
            .offers
            .reserve
            .iter()
            .flat_map(|offer| &offer.tuples)
            .any(|t| {
                [&t.origin, &t.destination]
                    .into_iter()
                    .any(|end| matches!(end, NodeRef::Outer(node) if *node == credit.node))
            });
        if !at_its_bank || self.bank_credits.contains_key(&credit.reference) {
            return false;
        }
        self.bank_credits
            .insert(credit.reference.clone(), credit.clone());
        true
    }

    fn force_outcome_unknown(&mut self) -> bool {
        self.unknown_next = true;
        true
    }

    fn force_failure(&mut self) -> bool {
        self.fail_next = true;
        true
    }

    fn credit_reversal(&mut self, segment: &str, node: &str, asset: &str, amount: &str) -> bool {
        if !self.inner_nodes().iter().any(|n| n == node) {
            return false;
        }
        self.credits.insert(
            segment.to_owned(),
            Served {
                node: node.to_owned(),
                asset: asset.to_owned(),
                amount: amount.to_owned(),
                settled: true,
            },
        );
        true
    }
}

// Exchange -----------------------------------------------------------------------------------------------

/// An exchange converting USDC to USDT at one public node, at a rate of one.
#[derive(Debug, Clone)]
pub struct Exchange {
    name: String,
    shape: Shape,
    signer: Signer,
    rogue: Signer,
    advertisement: Statement<Advertisement>,
    conversions: Vec<String>,
    served: BTreeMap<String, Served>,
    unknown_next: bool,
    fail_next: bool,
    failed_once: bool,
    faults: BTreeSet<Fault>,
}

impl Exchange {
    /// The exchange's provider identifier.
    pub const PROVIDER: &'static str = "stand-in-exchange";

    /// An exchange that keeps its role.
    pub fn new(context: &SuiteContext) -> Self {
        Self::named(context, &Identity::new(Self::PROVIDER, PUBLISHER, 2))
    }

    /// An exchange that keeps its role under `identity`.
    pub fn named(context: &SuiteContext, identity: &Identity) -> Self {
        let signer = Signer::new(context, &identity.provider, identity.seed);
        let advertisement = Advertisement {
            provider: identity.provider.clone(),
            publisher: identity.publisher.clone(),
            version: "0.1.0".to_owned(),
            keys: signer.keys(),
            offers: Offers {
                exchange: Some(ExchangeOffer {
                    tuples: vec![ExchangeTuple {
                        node: "polygon".to_owned(),
                        from: Denomination {
                            id: "USDC".to_owned(),
                            decimals: 6,
                        },
                        to: Denomination {
                            id: "USDT".to_owned(),
                            decimals: 6,
                        },
                        terms: terms("1000000", "100000000000", Reporting::Gross, &[]),
                    }],
                }),
                ..Offers::default()
            },
            declarations: Declarations {
                tracking: vec![Tracking::Identifier],
                evidence: Some(Evidence {
                    grade: EvidenceGrade::PublicRecord,
                    availability: Availability::Unbounded(Unbounded::Unbounded),
                }),
                safe_retry: Some(false),
                information_schemas: None,
            },
            private_nodes: Vec::new(),
        };
        Self {
            name: identity.provider.clone(),
            shape: Shape::default(),
            advertisement: signer.sign(ADVERTISEMENT_SHAPE, advertisement),
            rogue: Signer::new(context, &identity.provider, identity.seed.wrapping_add(10)),
            signer,
            conversions: Vec::new(),
            served: BTreeMap::new(),
            unknown_next: false,
            fail_next: false,
            failed_once: false,
            faults: BTreeSet::new(),
        }
    }

    /// This exchange under `shape` (`T-024-04`): at the node, between the assets and declaring the evidence the shape
    /// names, and quoting the seconds it settles in. Its advertisement is signed again. An exchange under no shape
    /// is the stand-in's own, at the public node `polygon`.
    #[must_use]
    pub fn shaped(mut self, shape: &Shape) -> Self {
        let mut advertisement = self.advertisement.statement.clone();
        if let Some(offer) = advertisement.offers.exchange.as_mut() {
            for tuple in &mut offer.tuples {
                if let Some(node) = &shape.node {
                    tuple.node.clone_from(node);
                    tuple.from.decimals = 2;
                    tuple.to.decimals = 2;
                }
                if let Some(asset) = &shape.asset {
                    tuple.from.id.clone_from(asset);
                }
                if let Some(asset) = &shape.to_asset {
                    tuple.to.id.clone_from(asset);
                }
            }
        }
        if let (Some(grade), Some(evidence)) =
            (shape.grade, advertisement.declarations.evidence.as_mut())
        {
            evidence.grade = grade;
        }
        // The node of its own, which its publisher declares private, unless the operator lists it public.
        if let (Some(node), false) = (&shape.node, shape.public_node) {
            advertisement.private_nodes = vec![node.clone()];
        }
        self.advertisement = self.signer.sign(ADVERTISEMENT_SHAPE, advertisement);
        self.shape = shape.clone();
        self
    }

    /// The grade of the evidence it gives: the one it declares.
    fn grade(&self) -> EvidenceGrade {
        self.shape.grade.unwrap_or(EvidenceGrade::PublicRecord)
    }

    /// Who the evidence it gives names as its maker: the public node the conversion is on, or, at a node of its
    /// own, itself.
    fn by(&self) -> &str {
        if self.shape.node.is_some() {
            &self.name
        } else {
            "polygon"
        }
    }

    /// Breaks `REQ-CAT-14`: a dry run changes the exchange's state.
    pub fn with_a_dry_run_that_moves(mut self) -> Self {
        self.faults.insert(Fault::DryRunMoves);
        self
    }

    /// Breaks `REQ-CAT-2`: the exchange signs its results with a key it doesn't publish.
    pub fn signing_with_an_unpublished_key(mut self) -> Self {
        self.faults.insert(Fault::SignsWithAnUnpublishedKey);
        self
    }

    /// Breaks `REQ-ORD-1`: the exchange's quote takes in more than the amount stated.
    pub fn quoting_another_amount(mut self) -> Self {
        self.faults.insert(Fault::QuotesAnotherAmount);
        self
    }

    /// Breaks `REQ-QTE-5`: the exchange quotes and charges its fee in the asset it gives out, not the one it
    /// takes in, so the fee can't be counted against its formula. Quote and charge agree, so only the contract's
    /// amount rule sees it.
    pub fn charging_its_fee_in_another_asset(mut self) -> Self {
        self.faults.insert(Fault::ChargesItsFeeInAnotherAsset);
        self
    }

    /// Breaks `REQ-CAT-14`: the exchange answers a dry run with outcome unknown.
    pub fn answering_dry_runs_with_outcome_unknown(mut self) -> Self {
        self.faults.insert(Fault::AnswersDryRunsWithOutcomeUnknown);
        self
    }

    /// Breaks `REQ-ORD-1`: the exchange reports a conversion succeeded without making it.
    pub fn succeeding_without_moving(mut self) -> Self {
        self.faults.insert(Fault::SucceedsWithoutMoving);
        self
    }

    /// Breaks `REQ-CAT-18`: the exchange's refusals say they lift at a known time, even for what it never serves.
    pub fn refusing_with_a_lifting_time(mut self) -> Self {
        self.faults.insert(Fault::RefusesWithALiftingTime);
        self
    }

    /// Breaks `REQ-QTE-1`: the exchange gives two percent less than it quoted, beyond its bounded slippage.
    pub fn paying_less_than_it_quoted(mut self) -> Self {
        self.faults.insert(Fault::PaysLessThanQuoted);
        self
    }

    /// Breaks `REQ-ORD-1`: a conversion the exchange reports failed has moved value on.
    pub fn failing_after_moving(mut self) -> Self {
        self.faults.insert(Fault::FailsAfterMoving);
        self
    }

    /// Breaks `REQ-PRT-1`: the exchange serves operations replayed from another deployment or signed with another
    /// key.
    pub fn ignoring_the_operation_envelope(mut self) -> Self {
        self.faults.insert(Fault::IgnoresTheOperationEnvelope);
        self
    }

    /// Breaks the harness's word: after one failure, `force_failure` says yes but the next conversion succeeds.
    pub fn failing_only_once(mut self) -> Self {
        self.faults.insert(Fault::FailsOnlyOnce);
        self
    }

    /// Breaks no rule, and answers nothing: the exchange refuses everything, finally, and can't be driven to
    /// outcome unknown. It fails the suite on coverage alone.
    pub fn refusing_everything(mut self) -> Self {
        self.faults.insert(Fault::RefusesEverything);
        self
    }

    fn breaks(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }

    fn refusal(&self) -> Refused {
        if self.breaks(Fault::RefusesWithALiftingTime) {
            lifting_refusal()
        } else {
            final_refusal()
        }
    }

    fn advertises(&self, node: &str, from: &str, to: &str, value: u128) -> bool {
        self.advertisement
            .statement
            .offers
            .exchange
            .iter()
            .flat_map(|offer| &offer.tuples)
            .any(|t| {
                t.node == node
                    && t.from.id == from
                    && t.to.id == to
                    && within(&t.terms.bands, value)
            })
    }

    fn convert(&mut self, c: &rutent_contracts::provider_role::Conversion) -> ConversionOutcome {
        let fee = Fee {
            asset: if self.breaks(Fault::ChargesItsFeeInAnotherAsset) {
                c.to.clone()
            } else {
                c.from.clone()
            },
            amount: "0".to_owned(),
            billed_separately: None,
        };
        let Some(value) =
            amount(&c.amount).filter(|v| self.advertises(&c.node, &c.from, &c.to, *v))
        else {
            return ConversionOutcome::Refused(self.refusal());
        };
        if c.dry_run {
            if self.breaks(Fault::AnswersDryRunsWithOutcomeUnknown) {
                return ConversionOutcome::Unknown(Unknown {});
            }
            if self.breaks(Fault::DryRunMoves) {
                self.conversions.push(c.transaction.clone());
            }
            let amount_in = if self.breaks(Fault::QuotesAnotherAmount) {
                (value + 1).to_string()
            } else {
                c.amount.clone()
            };
            return ConversionOutcome::DryRunAccepted(ConversionQuote {
                amount_in,
                amount_out: c.amount.clone(),
                rate: "1".to_owned(),
                slippage: Slippage::Bounded(BoundedSlippage {
                    max_bps: 50.try_into().expect("basis points"),
                }),
                fee,
                direction: c.direction,
                valid_until: VALID_UNTIL.to_owned(),
                voided_by: vec![VoidedBy::ValidityPasses, VoidedBy::RateMovesBeyondSlippage],
                settlement_seconds: seconds(self.shape.settles_in.unwrap_or(60)),
                terms: None,
            });
        }
        let failing = std::mem::take(&mut self.fail_next);
        let moves = if failing {
            self.breaks(Fault::FailsAfterMoving)
        } else {
            !self.breaks(Fault::SucceedsWithoutMoving)
        };
        if moves {
            self.conversions.push(c.transaction.clone());
        }
        self.served.insert(
            c.transaction.clone(),
            Served {
                node: c.node.clone(),
                asset: c.from.clone(),
                amount: c.amount.clone(),
                settled: !failing,
            },
        );
        if failing {
            return ConversionOutcome::Failed(Failure {
                evidence: evidence(self.grade(), self.by(), &c.transaction),
                fault: None,
            });
        }
        if std::mem::take(&mut self.unknown_next) {
            return ConversionOutcome::Unknown(Unknown {});
        }
        let (amount_out, rate) = if self.breaks(Fault::PaysLessThanQuoted) {
            ((value * 98 / 100).to_string(), "0.98".to_owned())
        } else {
            (c.amount.clone(), "1".to_owned())
        };
        ConversionOutcome::Succeeded(ConversionSettlement {
            amount_in: c.amount.clone(),
            amount_out,
            rate,
            fee,
            evidence: evidence(self.grade(), self.by(), &c.transaction),
            // A conversion at a public node moves value on its network (`T-031-09`).
            public_transaction: Some(public_transaction(self.by(), &c.transaction)),
        })
    }

    /// A failed conversion is undone at once. A settled one only after the next settlement window, so its
    /// reversal is refused until a known time (`REQ-CAT-18`).
    fn reverse(&mut self, reversal: &Reversal) -> ReversalOutcome {
        match self.served.get(&reversal.reverses) {
            Some(served) if served.is_undone_by(reversal) && served.settled => {
                ReversalOutcome::Refused(lifting_refusal())
            }
            Some(served) if served.is_undone_by(reversal) => {
                self.conversions.retain(|t| t != &reversal.reverses);
                self.served.remove(&reversal.reverses);
                // Undone, but the exchange can't tell yet (`T-024-23`): the undo happened, and what it says is unknown.
                if std::mem::take(&mut self.unknown_next) {
                    return ReversalOutcome::Unknown(Unknown {});
                }
                ReversalOutcome::Succeeded(ReversalSettlement {
                    node: reversal.node.clone(),
                    asset: reversal.asset.clone(),
                    amount: reversal.amount.clone(),
                    evidence: evidence(
                        EvidenceGrade::PublicRecord,
                        "polygon",
                        &reversal.transaction,
                    ),
                    // The value back at its origin node reaches that node's account on its network (`T-031-09`).
                    public_transaction: Some(public_transaction("polygon", &reversal.transaction)),
                })
            }
            _ => ReversalOutcome::Refused(self.refusal()),
        }
    }
}

impl Typed for Exchange {
    fn advertisement(&self) -> Statement<Advertisement> {
        self.advertisement.clone()
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Statement<ResultBody> {
        if !self.breaks(Fault::IgnoresTheOperationEnvelope) && !self.signer.accepts(operation) {
            return self.signer.refuse_foreign(operation);
        }
        let body = match &operation.statement {
            other if self.breaks(Fault::RefusesEverything) => {
                refuse_outside_role(other, final_refusal())
            }
            Operation::Conversion(c) => ResultBody::Conversion(ConversionResult {
                transaction: c.transaction.clone(),
                outcome: self.convert(c),
            }),
            Operation::Reversal(r) => ResultBody::Reversal(ReversalResult {
                transaction: r.transaction.clone(),
                outcome: self.reverse(r),
            }),
            other => refuse_outside_role(other, self.refusal()),
        };
        if self.breaks(Fault::SignsWithAnUnpublishedKey) {
            self.rogue.result(body)
        } else {
            self.signer.result(body)
        }
    }

    fn state(&self) -> String {
        format!("{:?}", self.conversions)
    }
}

impl RoleHarness for Exchange {
    fn force_outcome_unknown(&mut self) -> bool {
        if self.breaks(Fault::RefusesEverything) {
            return false;
        }
        self.unknown_next = true;
        true
    }

    fn force_failure(&mut self) -> bool {
        if self.breaks(Fault::RefusesEverything) {
            return false;
        }
        if !(self.breaks(Fault::FailsOnlyOnce) && self.failed_once) {
            self.fail_next = true;
            self.failed_once = true;
        }
        true
    }
}

// Ramp ---------------------------------------------------------------------------------------------------

/// A ramp moving USDC between two public nodes.
#[derive(Debug, Clone)]
pub struct Ramp {
    shape: Shape,
    signer: Signer,
    advertisement: Statement<Advertisement>,
    transfers: Vec<String>,
    served: BTreeMap<String, Served>,
    results: BTreeMap<String, Statement<ResultBody>>,
    pending: BTreeMap<String, TransferOutcome>,
    internal_steps: Vec<String>,
    unknown_next: bool,
    /// The next unknown outcome is one that failed: nothing moved on, and the ramp's status says so.
    unknown_then_fails: bool,
    fail_next: bool,
    converts_internally: bool,
    faults: BTreeSet<Fault>,
}

impl Ramp {
    /// The ramp's provider identifier.
    pub const PROVIDER: &'static str = "stand-in-ramp";

    /// A ramp that keeps its role.
    pub fn new(context: &SuiteContext) -> Self {
        Self::named(context, &Identity::new(Self::PROVIDER, PUBLISHER, 3))
    }

    /// A ramp that keeps its role under `identity`.
    pub fn named(context: &SuiteContext, identity: &Identity) -> Self {
        let signer = Signer::new(context, &identity.provider, identity.seed);
        let advertisement = Advertisement {
            provider: identity.provider.clone(),
            publisher: identity.publisher.clone(),
            version: "0.1.0".to_owned(),
            keys: signer.keys(),
            offers: Offers {
                ramp: Some(RampOffer {
                    tuples: vec![RampTuple {
                        origin: "polygon".to_owned(),
                        destination: "bsc".to_owned(),
                        asset: "USDC".to_owned(),
                        decimals: EndUnits {
                            origin: 6,
                            destination: 6,
                        },
                        terms: terms(
                            "1000000",
                            "100000000000",
                            Reporting::Net,
                            &["beneficiary.address"],
                        ),
                    }],
                }),
                ..Offers::default()
            },
            declarations: Declarations {
                tracking: vec![Tracking::StatusQuery],
                evidence: Some(Evidence {
                    grade: EvidenceGrade::SignedByAnotherParty,
                    availability: Availability::Bounded(BoundedAvailability {
                        seconds: seconds(2_592_000),
                    }),
                }),
                safe_retry: Some(true),
                information_schemas: None,
            },
            private_nodes: Vec::new(),
        };
        Self {
            shape: Shape::default(),
            advertisement: signer.sign(ADVERTISEMENT_SHAPE, advertisement),
            signer,
            transfers: Vec::new(),
            served: BTreeMap::new(),
            results: BTreeMap::new(),
            pending: BTreeMap::new(),
            internal_steps: Vec::new(),
            unknown_next: false,
            unknown_then_fails: false,
            fail_next: false,
            converts_internally: false,
            faults: BTreeSet::new(),
        }
    }

    /// This ramp under `shape` (`T-024-04`): from the node to the network, in the asset, taking what the shape says
    /// from each transfer, quoting the seconds it settles in and declaring the evidence it names, with the internal
    /// steps the shape gives it. Its advertisement is signed again. A ramp under no shape is the stand-in's own,
    /// from the public node `polygon` to `bsc`.
    #[must_use]
    pub fn shaped(mut self, shape: &Shape) -> Self {
        let mut advertisement = self.advertisement.statement.clone();
        if let Some(offer) = advertisement.offers.ramp.as_mut() {
            for tuple in &mut offer.tuples {
                if let Some(node) = &shape.node {
                    tuple.origin.clone_from(node);
                }
                if let Some(outer) = &shape.outer {
                    tuple.destination.clone_from(outer);
                }
                if let Some(asset) = &shape.asset {
                    tuple.asset.clone_from(asset);
                    tuple.decimals = EndUnits {
                        origin: 2,
                        destination: 2,
                    };
                }
            }
        }
        if let (Some(grade), Some(evidence)) =
            (shape.grade, advertisement.declarations.evidence.as_mut())
        {
            evidence.grade = grade;
        }
        if let (Some(node), false) = (&shape.node, shape.public_node) {
            advertisement.private_nodes = vec![node.clone()];
        }
        if let (Some(outer), true) = (&shape.outer, shape.outer_private) {
            advertisement.private_nodes.push(outer.clone());
        }
        self.advertisement = self.signer.sign(ADVERTISEMENT_SHAPE, advertisement);
        self.converts_internally = shape.internal_steps;
        self.shape = shape.clone();
        self
    }

    /// Breaks `REQ-CAT-13`: the ramp serves amounts and nodes it doesn't advertise.
    pub fn serving_outside_its_tuples_and_bands(mut self) -> Self {
        self.faults.insert(Fault::ServesOutsideItsTuplesAndBands);
        self
    }

    /// Breaks `REQ-ORD-1`: the ramp's status query keeps answering outcome unknown.
    pub fn leaving_its_status_unknown(mut self) -> Self {
        self.faults.insert(Fault::LeavesItsStatusUnknown);
        self
    }

    /// Breaks `T-031-09`'s rule (provider-role 5.0.0): the ramp's reversal, which brings the value back to its origin
    /// node, doesn't name the transaction that did, so no reader can single out the value back.
    pub fn omitting_its_public_transaction_on_reversals(mut self) -> Self {
        self.faults.insert(Fault::OmitsItsPublicTransaction);
        self
    }

    /// Breaks `REQ-ORD-39`: the ramp's evidence is weaker than the grade it declares.
    pub fn with_weaker_evidence(mut self) -> Self {
        self.faults.insert(Fault::GivesWeakerEvidence);
        self
    }

    /// Breaks `REQ-CAT-10`: the ramp declares a repeat safe, then moves value again on one.
    pub fn moving_again_on_a_repeat(mut self) -> Self {
        self.faults.insert(Fault::MovesAgainOnARepeat);
        self
    }

    /// Breaks `REQ-CAT-15`: the ramp says it reversed a transfer without undoing it.
    pub fn reversing_without_undoing(mut self) -> Self {
        self.faults.insert(Fault::ReversesWithoutUndoing);
        self
    }

    /// Breaks `REQ-PRT-1`: the ramp checks an operation's envelope on dry runs only, so it executes and reverses
    /// for another deployment.
    pub fn checking_the_envelope_only_on_dry_runs(mut self) -> Self {
        self.faults.insert(Fault::ChecksTheEnvelopeOnlyOnDryRuns);
        self
    }

    /// Breaks `REQ-PRT-1`: the ramp answers a repeat from what it recorded before it checks the envelope, so a
    /// replay from elsewhere gets the recorded success.
    pub fn checking_its_repeats_before_the_envelope(mut self) -> Self {
        self.faults.insert(Fault::RepeatsBeforeTheEnvelope);
        self
    }

    /// Breaks `REQ-PRT-1`: the ramp compares only the protocol version's major number.
    pub fn comparing_only_the_major_version(mut self) -> Self {
        self.faults.insert(Fault::ComparesOnlyTheMajorVersion);
        self
    }

    /// Breaks `REQ-PRT-1`: the ramp checks the deployment's name and that the signing key is its own operator's,
    /// but not the operator key the envelope names.
    pub fn checking_the_name_and_its_own_operator_key(mut self) -> Self {
        self.faults.insert(Fault::ChecksTheNameAndItsOwnKey);
        self
    }

    /// Whether an operation's envelope is the operator's, as this ramp checks it.
    fn envelope_is_the_operators(&self, operation: &Statement<Operation>) -> bool {
        let context = &self.signer.context;
        if self.breaks(Fault::ComparesOnlyTheMajorVersion) {
            let major = |version: &str| version.split('.').next().map(str::to_owned);
            return operation.deployment == context.deployment
                && operation.check_signed_by_operator().is_ok()
                && major(&operation.protocol_version) == major(&context.protocol_version);
        }
        if self.breaks(Fault::ChecksTheNameAndItsOwnKey) {
            return operation.deployment.name == context.deployment.name
                && operation.protocol_version == context.protocol_version
                && operation.signature.key == context.deployment.operator_key;
        }
        self.signer.accepts(operation)
    }

    /// Breaks `THR-108`: the ramp takes its fee on top of the amount stated, so more leaves the origin than the
    /// `exact_in` operation asked. Its quote says so too, so only the contract's amount rule sees it.
    pub fn taking_its_fee_on_top_of_the_amount(mut self) -> Self {
        self.faults.insert(Fault::TakesItsFeeOnTopOfTheAmount);
        self
    }

    /// Breaks `REQ-QTE-1`: a transfer whose outcome arrives through the status query pays half what was quoted.
    pub fn paying_less_through_its_status(mut self) -> Self {
        self.faults.insert(Fault::PaysLessThroughItsStatus);
        self
    }

    /// Breaks `REQ-CAT-15`: the ramp refuses, finally, to undo a transfer that failed.
    pub fn refusing_to_undo_failures(mut self) -> Self {
        self.faults.insert(Fault::RefusesToUndoFailures);
        self
    }

    /// Breaks `REQ-CAT-12`: the ramp serves a transfer that lacks the inputs its tuple declares.
    pub fn ignoring_missing_inputs(mut self) -> Self {
        self.faults.insert(Fault::IgnoresMissingInputs);
        self
    }

    /// A ramp that takes internal steps: it converts USDC to an internal asset, moves that, and converts back
    /// (`REQ-CAT-21`). The contract sees only the segment.
    pub fn with_internal_steps(mut self) -> Self {
        self.converts_internally = true;
        self
    }

    /// The internal steps taken so far. They are a log of how the ramp served its segments, kept apart from its
    /// state: a reversal returns the value, not the history.
    pub fn internal_steps(&self) -> &[String] {
        &self.internal_steps
    }

    fn breaks(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }

    fn grade(&self) -> EvidenceGrade {
        if self.breaks(Fault::GivesWeakerEvidence) {
            EvidenceGrade::SignedByProvider
        } else {
            self.shape
                .grade
                .unwrap_or(EvidenceGrade::SignedByAnotherParty)
        }
    }

    /// The evidence of a settled transfer: a ramp shaped to declare a public record names the transfer's movement on
    /// the destination's network by its id there (its transaction's hash and its position, the first), so Core can
    /// check it at grade 1; any other names it by its transaction.
    fn settled_evidence(
        &self,
        t: &rutent_contracts::provider_role::Transfer,
    ) -> Vec<EvidencePiece> {
        match self.grade() {
            EvidenceGrade::PublicRecord
                if self.shape.grade == Some(EvidenceGrade::PublicRecord) =>
            {
                vec![EvidencePiece {
                    grade: EvidenceGrade::PublicRecord,
                    reference: format!("{}:0", transaction_hash(&t.transaction)),
                    by: t.destination.clone(),
                }]
            }
            grade => evidence(grade, &t.destination, &t.transaction),
        }
    }

    fn transfer(&mut self, t: &rutent_contracts::provider_role::Transfer) -> TransferOutcome {
        let terms = self
            .advertisement
            .statement
            .offers
            .ramp
            .iter()
            .flat_map(|offer| &offer.tuples)
            .find(|tuple| {
                tuple.origin == t.origin
                    && tuple.destination == t.destination
                    && tuple.asset == t.asset
            })
            .map(|tuple| tuple.terms.clone());
        let advertised = amount(&t.amount).is_some_and(|value| {
            self.breaks(Fault::ServesOutsideItsTuplesAndBands)
                || terms
                    .as_ref()
                    .is_some_and(|terms| within(&terms.bands, value))
        });
        if !advertised {
            return TransferOutcome::Refused(final_refusal());
        }
        if !self.breaks(Fault::IgnoresMissingInputs)
            && terms
                .as_ref()
                .is_some_and(|terms| lacks_inputs(&terms.required_inputs, &t.inputs))
        {
            return TransferOutcome::Refused(waiting_on_the_person());
        }
        // The ramp charges nothing, unless it takes a fee of one unit on top of the amount stated, or its shape takes
        // a fee from what it moves, reported net: what it gives out is what it took in less the fee.
        let on_top = self.breaks(Fault::TakesItsFeeOnTopOfTheAmount);
        let taken = if on_top {
            amount(&t.amount).map_or(t.amount.clone(), |v| (v + 1).to_string())
        } else {
            t.amount.clone()
        };
        let charged = if on_top { 1 } else { self.shape.fee };
        let fee = Fee {
            asset: t.asset.clone(),
            amount: charged.to_string(),
            billed_separately: None,
        };
        let given_out = amount(&t.amount)
            .filter(|_| !on_top)
            .map_or(t.amount.clone(), |v| v.saturating_sub(charged).to_string());
        if t.dry_run {
            return TransferOutcome::DryRunAccepted(TransferQuote {
                amount_in: taken.clone(),
                amount_out: given_out,
                fee,
                direction: t.direction,
                valid_until: VALID_UNTIL.to_owned(),
                voided_by: vec![VoidedBy::ValidityPasses],
                settlement_seconds: seconds(self.shape.settles_in.unwrap_or(600)),
                terms: None,
            });
        }
        if self.unknown_next && self.unknown_then_fails {
            self.unknown_next = false;
            self.unknown_then_fails = false;
            // The ramp can't tell yet, and when it can it says the transfer failed: nothing moved on, and its status
            // query tells later; it still owes its reversal, as any failed transfer.
            let failed = TransferOutcome::Failed(Failure {
                evidence: evidence(self.grade(), &t.destination, &t.transaction),
                fault: None,
            });
            self.served.insert(
                t.transaction.clone(),
                Served {
                    node: t.origin.clone(),
                    asset: t.asset.clone(),
                    amount: t.amount.clone(),
                    settled: false,
                },
            );
            self.pending.insert(t.transaction.clone(), failed);
            return TransferOutcome::Unknown(Unknown {});
        }
        if std::mem::take(&mut self.fail_next) {
            // The transfer failed before anything moved on; the ramp still owes its reversal.
            self.served.insert(
                t.transaction.clone(),
                Served {
                    node: t.origin.clone(),
                    asset: t.asset.clone(),
                    amount: t.amount.clone(),
                    settled: false,
                },
            );
            return TransferOutcome::Failed(Failure {
                evidence: evidence(self.grade(), &t.destination, &t.transaction),
                fault: None,
            });
        }
        if self.converts_internally {
            for step in [
                "convert USDC to internal units",
                "move internal units",
                "convert internal units to USDC",
            ] {
                self.internal_steps
                    .push(format!("{}: {step}", t.transaction));
            }
        }
        self.transfers.push(t.transaction.clone());
        self.served.insert(
            t.transaction.clone(),
            Served {
                node: t.origin.clone(),
                asset: t.asset.clone(),
                amount: t.amount.clone(),
                settled: true,
            },
        );
        let settled = TransferOutcome::Succeeded(MovementSettlement {
            amount_in: taken,
            amount_out: given_out,
            fee,
            evidence: self.settled_evidence(t),
            public_transaction: Some(public_transaction(&t.destination, &t.transaction)),
        });
        if std::mem::take(&mut self.unknown_next) {
            let settled = match settled {
                TransferOutcome::Succeeded(mut s)
                    if self.breaks(Fault::PaysLessThroughItsStatus) =>
                {
                    s.amount_out = amount(&t.amount).map_or(s.amount_out, |v| (v / 2).to_string());
                    TransferOutcome::Succeeded(s)
                }
                other => other,
            };
            self.pending.insert(t.transaction.clone(), settled);
            return TransferOutcome::Unknown(Unknown {});
        }
        settled
    }

    fn reverse(&mut self, reversal: &Reversal) -> ReversalOutcome {
        match self.served.get(&reversal.reverses) {
            Some(served)
                if served.is_undone_by(reversal)
                    && !(self.breaks(Fault::RefusesToUndoFailures) && !served.settled) =>
            {
                if !self.breaks(Fault::ReversesWithoutUndoing) {
                    self.transfers.retain(|t| t != &reversal.reverses);
                }
                self.served.remove(&reversal.reverses);
                // Undone, but the ramp can't tell yet (`T-024-23`).
                if std::mem::take(&mut self.unknown_next) {
                    return ReversalOutcome::Unknown(Unknown {});
                }
                ReversalOutcome::Succeeded(ReversalSettlement {
                    node: reversal.node.clone(),
                    asset: reversal.asset.clone(),
                    amount: reversal.amount.clone(),
                    evidence: evidence(self.grade(), &reversal.node, &reversal.transaction),
                    // The value back at its origin node reaches that node's account on its network (`T-031-09`).
                    public_transaction: (!self.breaks(Fault::OmitsItsPublicTransaction))
                        .then(|| public_transaction(&reversal.node, &reversal.transaction)),
                })
            }
            _ => ReversalOutcome::Refused(final_refusal()),
        }
    }
}

impl Typed for Ramp {
    fn advertisement(&self) -> Statement<Advertisement> {
        self.advertisement.clone()
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Statement<ResultBody> {
        // A repeat of a real transfer is answered as before and moves nothing (`REQ-CAT-10`), but only once the
        // envelope is the operator's.
        let repeat = if self.breaks(Fault::MovesAgainOnARepeat) {
            None
        } else {
            real_transaction(&operation.statement).and_then(|tx| self.results.get(tx).cloned())
        };
        if self.breaks(Fault::RepeatsBeforeTheEnvelope)
            && let Some(recorded) = repeat.clone()
        {
            return recorded;
        }
        let dry_run = matches!(&operation.statement, Operation::Transfer(t) if t.dry_run);
        let checks = !self.breaks(Fault::ChecksTheEnvelopeOnlyOnDryRuns) || dry_run;
        if checks && !self.envelope_is_the_operators(operation) {
            return self.signer.refuse_foreign(operation);
        }
        if let Some(recorded) = repeat {
            return recorded;
        }
        let body = match &operation.statement {
            Operation::Transfer(t) => ResultBody::Transfer(TransferResult {
                transaction: t.transaction.clone(),
                outcome: self.transfer(t),
            }),
            Operation::Reversal(r) => ResultBody::Reversal(ReversalResult {
                transaction: r.transaction.clone(),
                outcome: self.reverse(r),
            }),
            other => refuse_outside_role(other, final_refusal()),
        };
        let result = self.signer.result(body);
        if let Some(transaction) = transaction_of(&result.statement) {
            self.results.insert(transaction, result.clone());
        }
        result
    }

    fn state(&self) -> String {
        format!("{:?}", self.transfers)
    }

    fn status(&mut self, transaction: &str) -> Option<Statement<ResultBody>> {
        let recorded = self.results.get(transaction)?.clone();
        if self.breaks(Fault::LeavesItsStatusUnknown) {
            return Some(recorded);
        }
        match self.pending.get(transaction).cloned() {
            Some(settled) => Some(self.signer.result(ResultBody::Transfer(TransferResult {
                transaction: transaction.to_owned(),
                outcome: settled,
            }))),
            None => Some(recorded),
        }
    }
}

impl RoleHarness for Ramp {
    fn internal_steps(&self) -> Vec<String> {
        self.internal_steps.clone()
    }

    fn force_outcome_unknown(&mut self) -> bool {
        self.unknown_next = true;
        true
    }

    fn force_outcome_unknown_then_failure(&mut self) -> bool {
        self.unknown_next = true;
        self.unknown_then_fails = true;
        true
    }

    fn force_failure(&mut self) -> bool {
        self.fail_next = true;
        true
    }
}

// Verifier -----------------------------------------------------------------------------------------------

/// A verifier judging one class.
#[derive(Debug, Clone)]
pub struct Verifier {
    signer: Signer,
    advertisement: Statement<Advertisement>,
    faults: BTreeSet<Fault>,
}

impl Verifier {
    /// The verifier's provider identifier.
    pub const PROVIDER: &'static str = "stand-in-verifier";

    /// A verifier that keeps its role.
    pub fn new(context: &SuiteContext) -> Self {
        Self::named(context, &Identity::new(Self::PROVIDER, PUBLISHER, 4))
    }

    /// A verifier that keeps its role under `identity`.
    pub fn named(context: &SuiteContext, identity: &Identity) -> Self {
        let signer = Signer::new(context, &identity.provider, identity.seed);
        let advertisement = Advertisement {
            provider: identity.provider.clone(),
            publisher: identity.publisher.clone(),
            version: "0.1.0".to_owned(),
            keys: signer.keys(),
            offers: Offers {
                verifier: Some(VerifierOffer {
                    classes: vec!["kyc.natural_person".to_owned()],
                }),
                ..Offers::default()
            },
            declarations: Declarations {
                tracking: vec![Tracking::Identifier],
                evidence: None,
                safe_retry: None,
                information_schemas: None,
            },
            private_nodes: Vec::new(),
        };
        Self {
            advertisement: signer.sign(ADVERTISEMENT_SHAPE, advertisement),
            signer,
            faults: BTreeSet::new(),
        }
    }

    /// Says yes without checking (`THR-91`): a verifier that judges every subject fit, the ones it knows to be unfit
    /// included. An honest one answers no to a subject that begins `unfit-` and yes to any other.
    pub fn saying_yes_without_checking(mut self) -> Self {
        self.faults.insert(Fault::SaysYesWithoutChecking);
        self
    }

    /// Breaks `REQ-CPL-1`: the verifier answers about a class other than the one asked.
    pub fn judging_another_class(mut self) -> Self {
        self.faults.insert(Fault::JudgesAnotherClass);
        self
    }

    /// Breaks `REQ-PRT-1`: the verifier judges a second class, and checks the envelope only for its first.
    pub fn checking_the_envelope_on_its_first_class_only(mut self) -> Self {
        let mut advertisement = self.advertisement.statement.clone();
        if let Some(offer) = advertisement.offers.verifier.as_mut() {
            offer.classes.push("kyc.legal_entity".to_owned());
        }
        self.advertisement = self.signer.sign(ADVERTISEMENT_SHAPE, advertisement);
        self.faults
            .insert(Fault::ChecksTheEnvelopeOnItsFirstClassOnly);
        self
    }

    /// Breaks `REQ-PRT-1`: the verifier's nested judgement states its time made in a malformed way.
    pub fn dating_its_judgement_badly(mut self) -> Self {
        self.faults.insert(Fault::DatesItsJudgementBadly);
        self
    }

    fn breaks(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }
}

impl Typed for Verifier {
    fn advertisement(&self) -> Statement<Advertisement> {
        self.advertisement.clone()
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Statement<ResultBody> {
        let first_class = self
            .advertisement
            .statement
            .offers
            .verifier
            .as_ref()
            .and_then(|offer| offer.classes.first());
        let skips = self.breaks(Fault::ChecksTheEnvelopeOnItsFirstClassOnly)
            && matches!(&operation.statement, Operation::Judgement(q) if Some(&q.class) != first_class);
        if !skips && !self.signer.accepts(operation) {
            return self.signer.refuse_foreign(operation);
        }
        let body = match &operation.statement {
            Operation::Judgement(question) => {
                let advertised = self
                    .advertisement
                    .statement
                    .offers
                    .verifier
                    .as_ref()
                    .is_some_and(|offer| offer.classes.contains(&question.class));
                let outcome = if advertised {
                    let class = if self.breaks(Fault::JudgesAnotherClass) {
                        "kyc.another_class".to_owned()
                    } else {
                        question.class.clone()
                    };
                    let mut judgement = self.signer.sign(
                        JUDGEMENT_SHAPE,
                        Judgement {
                            subject: question.subject.clone(),
                            class,
                            answer: if question.subject.starts_with("unfit-")
                                && !self.breaks(Fault::SaysYesWithoutChecking)
                            {
                                JudgementAnswer::No
                            } else {
                                JudgementAnswer::Yes
                            },
                            valid_until: VALID_UNTIL.to_owned(),
                            holder_key: None,
                        },
                    );
                    if self.breaks(Fault::DatesItsJudgementBadly) {
                        judgement.made_at = "2026-11-06 15:04".to_owned();
                    }
                    JudgementOutcome::Judged(Judged {
                        judgement: Box::new(judgement),
                    })
                } else {
                    JudgementOutcome::Refused(final_refusal())
                };
                ResultBody::Judgement(JudgementResult { outcome })
            }
            other => refuse_outside_role(other, final_refusal()),
        };
        self.signer.result(body)
    }

    fn state(&self) -> String {
        String::new()
    }
}

impl RoleHarness for Verifier {}

/// The transaction a result answers, if its kind names one.
fn transaction_of(body: &ResultBody) -> Option<String> {
    match body {
        ResultBody::Withdrawal(r) | ResultBody::Deposit(r) => Some(r.transaction.clone()),
        ResultBody::Transfer(r) => Some(r.transaction.clone()),
        ResultBody::Conversion(r) => Some(r.transaction.clone()),
        ResultBody::BalanceVerification(r) => Some(r.transaction.clone()),
        ResultBody::Judgement(_) => None,
        ResultBody::Reversal(r) => Some(r.transaction.clone()),
        ResultBody::ReversalConfirmation(r) => Some(r.transaction.clone()),
        ResultBody::HoldingBalance(r) => Some(r.transaction.clone()),
        ResultBody::StatusQuery(r) => Some(r.transaction.clone()),
        ResultBody::Hold(r) => Some(r.transaction.clone()),
        ResultBody::InnerSegmentsQuery(r) => Some(r.transaction.clone()),
        ResultBody::HandOnStart(r) => Some(r.transaction.clone()),
        ResultBody::PayInInstructions(r) => Some(r.transaction.clone()),
        ResultBody::PayInConfirmation(r) => Some(r.transaction.clone()),
        ResultBody::Observation(r) => Some(r.transaction.clone()),
        ResultBody::InformationAnswer(r) => Some(r.transaction.clone()),
    }
}
