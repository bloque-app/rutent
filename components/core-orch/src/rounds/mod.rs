//! The routing rounds: `route` twice per routing, the shortlist round then the choice round, with each question about a
//! tuple its own transaction.
//!
//! Declared by `T-020-01`; `T-020-06` owns it, and only its owning row edits it (`PLAN.md` §4.4).
//!
//! [`route`] runs one routing of one order (router-api's README, "Two rounds"):
//!
//! 1. **The shortlist round.** A snapshot of advertised figures only, formed through [`Snapshots`]; every statement
//!    it refuses recorded through [`record_refused`]; `route` over it; the recorded decision signed with the
//!    operator key and appended as a `decision_record` entry naming the providers it shortlisted and the verifiers
//!    their tuples need, chained to the order's previous decision record ([`History`], `REQ-AUD-4`). A shortlist
//!    that keeps nothing asks no one (`REQ-QTE-13`), and its record names no provider.
//! 2. **The questions.** Only what [`shortlist::asks`] gives: each shortlisted provider about each of its tuples, at
//!    one amount (`REQ-CAT-5`, `cat5-single-amount-asks`), and eligibility only for a shortlisted tuple, for the
//!    parties its rules name, each first put to policy as a question about a person on the shortlisted route
//!    (`REQ-CPL-6`, `REQ-CPL-2`, `F-021`). A judgement enters only from the verifier its need names, about its
//!    subject and class, and a tuple with needs is offered only with a judgement cited for each (`REQ-AUZ-5`).
//!    Before any is sent, all of them are charged to the caller's accountable
//!    party, the questions about people against its limit on asking about people and the rest as fanned-out work,
//!    and over either bound none is sent (`REQ-OPS-1`, `REQ-AUZ-8`). Each question is its own transaction,
//!    drawn fresh ([`Fresh`]), never one Core asked under before ([`Issued`]) and never naming the order, so
//!    two questions share nothing a provider could link them by. Each is signed with the operator key and appended
//!    to the log, about its order and transaction, before it is sent, through `rounds/journal.rs`, the one adapter to
//!    the log.
//! 3. **The reserve's yes** (`REQ-ORD-32`). A withdrawal's dry run reveals whether funds suffice, so it is a balance
//!    check (`REQ-CAT-4`): it is sent only once the catalogue's `begin_check` lets it, in the order's session, and
//!    its answer is read through `answer_check`. `own_order` is set only where the check is the order's own: a
//!    withdrawal at the order's origin reserve (`REQ-CAT-3`, `F-012`'s notes). Only the origin reserve is asked for
//!    a withdrawal: the routing runs under the caller's bounds with every other reserve's withdrawal tuple excluded,
//!    so the record shows it. A yes counts only as the answer to Core's own question, under the transaction Core
//!    asked it: a yes the user carries names a transaction Core never issued, and is refused wherever it arrives. A
//!    route is offered only on the origin reserve's yes for each of its parts' withdrawals, asked in the user's
//!    session, except on an automatic deposit.
//! 4. **The choice round.** A snapshot adding the answers that name Core's transactions, and nothing else; every
//!    statement it refuses recorded before the record is formed ([`record_refused`], `REQ-AUD-2`), and every other
//!    answer appended with its transaction in its `about`; `route` with `refines` copied from the shortlist record
//!    Core keeps, its request id and its snapshot's `taken_at`, never read from the clock; the record appended and
//!    chained to the one before.
//! 5. **Later rounds.** Where the choice round chooses nothing, the operations it left unconfirmed at a shortlisted
//!    tuple, at an amount that tuple wasn't asked at, are asked again at their own amounts, each its own
//!    transaction, charged as before, and a further choice round refines the same shortlist, at most
//!    [`LATER_ROUNDS`] times. The router drops a candidate whose operation's fresh quote, at another amount, lists
//!    `amount_changes` as `quote_voided`, citing that quote (`REQ-QTE-1`, `F-011`'s notes), and one with no answer at
//!    its amount as `unconfirmed`; both are asked again.
//!
//! **A recalculation** (`T-020-10`'s seams, the one change to this module outside its owning row): a request that
//! `follows` another routes a part from where its value is evidenced, so a part of it that starts with no withdrawal
//! has no yes to ask: its value is in the book already, and no reserve's check is the customer's to answer
//! (`REQ-ORD-2`, `REQ-ORD-22`). Every other part still needs its yes. [`History::recorded`] gives back an order's
//! history as the log holds it.
//!
//! **The origin reserve's withdrawal, priced at the quote** (`T-030-16`, the engineer's ruling item 8 of 2026-12-04; a
//! change to this module outside its owning row, which the row's PLAN hunk names). A withdrawal's dry run needs the
//! holder's session, so Core holds no standing price for one, and the router cuts an operation with no price
//! (`no_price`), so a route starting with one would never be shortlisted. Before the shortlist round, a holder's own
//! order asks its origin reserve the dry run of each withdrawal tuple the request starts from, in the order's session,
//! charged as fanned-out work and asked as every withdrawal is; a sufficient answer its maker's key binds, still valid,
//! prices that tuple for this routing alone (`Run::price_at_quote`). A refused or insufficient one leaves it
//! unpriced, cut as before. The answer prices; it doesn't confirm: the choice round counts only statements made from
//! the shortlist's snapshot on, so the shortlisted withdrawal is asked again after it, as above.
//!
//! **A tuple whose terms require inputs, priced at the quote** (the engineer's ruling item 12(2) of 2026-12-04, item
//! 8 generalised). A standing dry run carries no order's inputs, so the price refresh asks no tuple whose terms require
//! one. In the same pass, before the shortlist, the order asks each such tuple the snapshot advertises its dry run with
//! the order's own inputs, where the order holds every one its terms require, under item 8's conditions: charged as
//! fanned-out work with the withdrawal's, used for this routing alone and never kept, and asked again after the
//! shortlist where it is shortlisted. A tuple whose required inputs the order doesn't hold stays unpriced, and the router
//! cuts it as before (`Run::price_at_quote`).
//!
//! **A sessionless tuple with no price in force, priced at the quote** (the engineer's ruling of 2026-12-13, items 8 and
//! 12(2) carried to every tuple). The price refresh runs on Core's first tick and then once per cadence, while a
//! provider's quote holds only for its own validity, so a ramp, a reserve's deposit or an exchange whose terms need no
//! input has a price for part of each cadence, and none for a release that joins between two refreshes. In the same pass,
//! before the shortlist, the order also asks each such tuple the snapshot advertises that has no price in force, at its
//! smallest band, under item 8's conditions: charged as fanned-out work with the others and counted against the same
//! limits (`REQ-OPS-1`), and priced from the answer only where it is Core's own question, its maker's key binds it, its
//! maker is the tuple's provider, it is an accepted dry run and it is still valid.
//!
//! - **No price in force.** A tuple has one where `Routing::prices` holds a price of it that carries no end or whose end
//!   is still to come ([`Price::valid_until`](crate::snapshot::Price)); the caller passes the book's current prices, and
//!   a price that has passed its own end is none even if it is passed (the quote asks again, and the snapshot is formed
//!   without it). A tuple that has one is not asked again, so the common case adds no question; the match is by tuple,
//!   not by amount, since a price is a fee formula, not a quote at one amount.
//! - **Only the tuples a route can use** (`prices::on_a_path`). A tuple is asked only where some path of at most the
//!   bounds' `max_hops` segments from the request's origin to its destination runs through it, over every tuple the
//!   snapshot advertises: the router's own search space. A deployment's other ramps, and a tuple that would need more
//!   hops than the bound allows, are never asked for this order; a tuple on a loop through the route may be, as the
//!   search may walk it. The count asked, and so the fan-out charge, is that of the tuples a route can use.
//! - **Where the time is bounded.** Each question is one synchronous [`Providers::ask`], which the assembly hands to the
//!   provider's module; the platform stops a module that doesn't answer at its operation deadline
//!   (`rutent_prov::module::platform::OPERATION_DEADLINE`, ten seconds, `REQ-MDL-11`), and the ask comes back with no
//!   answer. So a quote waits at most that long for each tuple it asks, a silent one is asked once in the routing, and
//!   the tuple stays unpriced (the router cuts it as before: fails closed). No negative answer is remembered: a
//!   refused or silent tuple is asked again by the next order.
//! - **Not kept, and not the book's.** The answer prices this routing alone and is never put into the price book: it is
//!   the answer to an order's question, so it serves no other order, and the refresh remains the only source of a
//!   standing price. Nor does the answer reach the order's placement: [`crate::intake::Intake::accept`] redeems the quote
//!   shown by its digest and starts the order from the candidate shown, and reads no price (`Intake::quote` alone passes
//!   the book's prices to a routing); the quote shown rests on the answers the choice round asked for after the
//!   shortlist, which a pricing answer never stands in for, and its validity is the earliest of its figures'
//!   (`quote_validity`). A Core that reopens holds no price, and quotes an order again on a new routing, asking again.
//! - **No cap by the window.** The book caps a price it keeps at the deployment's window, and sets that end on the price
//!   ([`Price::valid_until`](crate::snapshot::Price)). A price taken at the quote has the end its answer states, and
//!   no more: it lives in the routing that asked for it and is dropped with it, so one routing's lifetime is far inside
//!   any window and the cap would change nothing.
//!
//! **Core checks the router's record against what it gave it.** A record whose request, snapshot or bounds aren't
//! the round's own is refused before it is recorded or acted on ([`RoutingError::NotItsRecord`]).

mod ask;
mod journal;
mod ports;
pub mod prices;

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

use rutent_contracts::core_internal::calls::{AppendFailure, Charges, Evidence, PersonQuestions};
use rutent_contracts::core_internal::{
    About, Actor, Authority, Charge, ChargeOutcome, Count, NotKnownCause, PersonOutcome,
    PersonQuestion, Receipt, RefusalClass, Role, RoutingRound, Work,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::{
    Denomination, JUDGEMENT_SHAPE, Judgement, JudgementAnswer, NodeRef, PayerInstruction,
    ResultBody, SafeInteger, Statement,
};
use rutent_contracts::router_api::{
    Candidate, CatalogueSnapshot, DecisionRecord, Distinct, DropReason, Endpoint, FigureValue, Id,
    Operation, OperationKind, PolicyBounds, PositiveAmount, Refines, Request, Round, Router,
    Timestamp, TupleKey, Violation,
};
use rutent_prov::catalogue::{Catalogue, CheckRefusal, Verdict};
use rutent_router::shortlist::{self, Wanted};

use crate::snapshot::{
    Ask, Asked, Clock, Exposures, FormError, Formed, OrchestrationLog, Price, Received,
    RecordError, Releases, Snapshots, record_refused,
};

pub use ask::Unsigned;
pub use journal::Unappended;
pub use ports::{Fresh, OperatorKey, OwnerMac, Providers};

/// Signs `body` as the operator's statement of shape `shape`, made by `maker` at `made_at`, under `bounds`' deployment
/// and protocol version: the envelope the rounds sign their questions in, for Core's other statements (an order's
/// inputs, `T-020-46`).
pub(crate) fn sign_statement<T: serde::Serialize>(
    key: &mut dyn OperatorKey,
    bounds: &PolicyBounds,
    shape: &str,
    maker: &Id,
    made_at: &Timestamp,
    body: T,
) -> Result<Vec<u8>, Unsigned> {
    ask::sign(key, bounds, shape, maker, made_at, body)
}

use crate::relay;
use ask::Question;

/// How many choice rounds may follow the first, each asking again at the amounts the one before left unconfirmed.
pub const LATER_ROUNDS: usize = 3;

/// Whether a user is present to be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    /// The user is: the reserve's yes is asked in the user's session, which the catalogue holds (`REQ-CAT-3`).
    User {
        /// The session.
        session: Id,
    },
    /// An automatic deposit started the order and no user is present, so no yes is needed (`REQ-ORD-32`). A
    /// withdrawal's dry run still goes as a check, in the session Core opened for the deposit's account.
    AutomaticDeposit {
        /// The session.
        session: Id,
    },
}

impl Presence {
    fn session(&self) -> &Id {
        match self {
            Presence::User { session } | Presence::AutomaticDeposit { session } => session,
        }
    }
}

/// A judgement a tuple's provider needs before it may be on the order's route: of which verifier, about which
/// person and class, under the relying provider's subject reference (`REQ-CPL-6`, ADR-0012). Asked only when the
/// tuple is shortlisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    /// The relying provider's tuple.
    pub tuple: TupleKey,
    /// The person, by reference, as policy is asked about them.
    pub person: Id,
    /// The verifier the provider's rules name.
    pub verifier: Id,
    /// The person's subject reference, the relying provider's.
    pub subject: String,
    /// The class.
    pub class: String,
}

/// The order a routing is for, as intake gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// The order.
    pub order: Id,
    /// Whose work the routing is: its fanned-out questions are charged to this actor's accountable party.
    pub caller: Actor,
    /// The reserve the order's value leaves from, where the holder's account is.
    pub origin_reserve: Id,
    /// Whether a user is present.
    pub presence: Presence,
    /// The inputs the order carries for tuples that require them, by name; a question carries only those its tuple
    /// requires.
    pub inputs: BTreeMap<String, String>,
    /// The judgements tuples need.
    pub needs: Vec<Need>,
}

/// What Core keeps of an order across its routings: the receipt of its last decision record entry, which the next
/// chains to, and the verifiers asked about a person for it (`REQ-AUD-4`, `REQ-CPL-5`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    previous: Option<Receipt>,
    asked_about_person: Vec<Id>,
}

impl History {
    /// An order's history before its first routing.
    pub fn new() -> Self {
        Self::default()
    }

    /// An order's history as the log recorded it: the receipt of its last `decision_record` entry, and the
    /// verifiers asked about a person for it, each once. For a caller that keeps the history apart from the rounds,
    /// across a restart (`F-030`) or a routing recorded elsewhere, so the next routing chains to it (`REQ-AUD-4`,
    /// `T-020-10`).
    pub fn recorded(previous: Receipt, asked_about_person: Vec<Id>) -> Self {
        let mut asked: Vec<Id> = Vec::new();
        for verifier in asked_about_person {
            if !asked.contains(&verifier) {
                asked.push(verifier);
            }
        }
        History {
            previous: Some(previous),
            asked_about_person: asked,
        }
    }

    /// The receipt of the order's last decision record entry.
    pub fn previous(&self) -> Option<&Receipt> {
        self.previous.as_ref()
    }

    /// The verifiers already asked about a person for the order, each once.
    pub fn asked_about_person(&self) -> &[Id] {
        &self.asked_about_person
    }
}

/// Every transaction Core has asked a question under, across every order: a fresh one is never one of these.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Issued {
    used: BTreeSet<String>,
}

impl Issued {
    /// None issued yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether Core asked under `transaction`.
    pub fn contains(&self, transaction: &str) -> bool {
        self.used.contains(transaction)
    }

    /// Every transaction `history`, the log's own entries, names, as a Core that reopens rebuilds them (`T-020-46`):
    /// a question's, an answer's or any statement's `about`, a move's, a stuck resolution's, a status question's or a
    /// hand-over's. A round appends its question, about the transaction it asks under, before the question is sent,
    /// so every transaction a provider was asked under is here, answered or not (`T-020-45`'s gap 4). A transaction
    /// named only in Core's memory and never sent is not, and a fresh one drawn again then is no reuse of one any
    /// provider saw. Reading every name the log holds, whatever its kind, keeps a fresh one away from all of them.
    pub fn recorded(history: &[(Receipt, rutent_contracts::core_internal::Entry)]) -> Self {
        let mut used = BTreeSet::new();
        for (_, entry) in history {
            if let Ok(value) = serde_json::to_value(entry) {
                transactions_in(&value, &mut used);
            }
        }
        Self { used }
    }

    /// Every transaction it holds, in order.
    pub fn transactions(&self) -> impl Iterator<Item = &str> {
        self.used.iter().map(String::as_str)
    }
}

/// Every text an entry names under a `transaction` key, at any depth.
fn transactions_in(value: &serde_json::Value, into: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(fields) => {
            for (name, field) in fields {
                if name == "transaction"
                    && let Some(text) = field.as_str()
                {
                    into.insert(text.to_owned());
                }
                transactions_in(field, into);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                transactions_in(item, into);
            }
        }
        _ => {}
    }
}

/// What the rounds reach. The assembly builds it; Core's catalogue, clock, exposures and releases are those
/// [`Snapshots`] is built from.
pub struct Parts<'a> {
    /// The catalogue: snapshots read it, and balance checks go through it.
    pub catalogue: &'a mut Catalogue,
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// Core's record of value in flight.
    pub exposures: &'a Exposures,
    /// The releases accepted.
    pub releases: &'a Releases,
    /// Orchestration's handle on the log.
    pub log: &'a mut dyn OrchestrationLog,
    /// The evidence store.
    pub evidence: &'a mut dyn Evidence,
    /// Policy's charges.
    pub charges: &'a mut dyn Charges,
    /// Policy's questions about people.
    pub persons: &'a mut dyn PersonQuestions,
    /// The providers' modules.
    pub providers: &'a mut dyn Providers,
    /// The operator key.
    pub operator_key: &'a mut dyn OperatorKey,
    /// Fresh identifiers.
    pub fresh: &'a mut dyn Fresh,
    /// The transactions Core asked under.
    pub issued: &'a mut Issued,
}

/// One routing to run.
#[derive(Debug, Clone, Copy)]
pub struct Routing<'a> {
    /// What the customer asks for. Its `request_id` and `round` are Core's to set for each round.
    pub request: &'a Request,
    /// The bounds the router runs under.
    pub bounds: &'a PolicyBounds,
    /// The prices Core holds.
    pub prices: &'a [Price],
    /// The order.
    pub order: &'a Order,
    /// Core, acting on its own account: who writes each `decision_record` entry.
    pub core: &'a Actor,
    /// The operator, in whose name Core signs its questions and records: its `acts` is their `maker`, the one the
    /// log's `StatementKeys::operator` names, and its `party` the operator's.
    pub operator: &'a Actor,
}

/// One round's recorded decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// The router's record, as it returned it.
    pub record: DecisionRecord,
    /// The record in its envelope, signed with the operator key, as recorded.
    pub recorded: Vec<u8>,
    /// Its digest, which its entry names.
    pub digest: Digest,
    /// The receipt of its `decision_record` entry.
    pub receipt: Receipt,
}

/// One question Core asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    /// The provider or verifier asked.
    pub provider: Id,
    /// The transaction it was asked under; a judgement's request carries none, so it has none, and its stated
    /// entry is about nothing (a residual, `T-025-05`).
    pub transaction: Option<Id>,
    /// The tuple and amount it was about; a judgement's names the relying tuple and no amount.
    pub tuple: TupleKey,
    /// The amount, for a provider's question.
    pub amount: Option<PositiveAmount>,
    /// After which choice round it was asked: 0 after the shortlist.
    pub batch: usize,
    /// Whether it was asked before the shortlist, to price its tuple for this routing alone (`Run::price_at_quote`).
    pub pricing: bool,
    /// The receipt of its stated entry, appended before it was sent.
    pub receipt: Receipt,
}

/// Why no route was offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotOffered {
    /// The last round chose nothing.
    NoRoute,
    /// The caller's accountable party is at its bound: the questions weren't sent (`REQ-OPS-1`).
    OverBound {
        /// The bound.
        bound: SafeInteger,
    },
    /// The set asked about a person for the order would pass its bound: the order has no route left
    /// (`REQ-CPL-5`).
    PersonQuestionsPastBound,
    /// A part's withdrawal has no yes from the order's origin reserve, asked in the user's session (`REQ-ORD-32`).
    NoReservesYes,
    /// An operation of the choice whose tuple needs a judgement cites none from the verifier the need names, about
    /// its subject and class (`REQ-CPL-6`, `REQ-AUZ-5`).
    NotEligible {
        /// The tuple.
        tuple: TupleKey,
    },
    /// Policy refused the caller's charge for its work, for this class: an agent outside its party's scope, an actor
    /// acting for no accountable party, a counter it couldn't read. The questions weren't sent (`REQ-AUZ-8`).
    ChargeRefused {
        /// Policy's class.
        class: RefusalClass,
    },
    /// Policy couldn't decide the caller's charge: the questions weren't sent, and nothing was refused
    /// (`REQ-AUZ-5`).
    ChargeNotKnown {
        /// Why.
        cause: NotKnownCause,
    },
}

/// What a routing offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// A route: the last choice round's chosen candidate.
    Offered {
        /// The candidate.
        candidate: Id,
        /// The receipt of each part's reserve's yes, in part order: what an acceptance cites; empty on an
        /// automatic deposit.
        reserve_yes: Vec<Receipt>,
        /// The user's session the yes was asked in; `None` on an automatic deposit.
        session: Option<Id>,
    },
    /// None, and why.
    NotOffered(NotOffered),
}

/// One routing's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routed {
    /// The shortlist round.
    pub shortlist: Recorded,
    /// Each choice round, in order; the last decides the offer.
    pub choices: Vec<Recorded>,
    /// What is offered.
    pub offer: Offer,
    /// Every question Core asked, in order.
    pub sent: Vec<Sent>,
    /// The balance checks the catalogue refused to let out, by reserve: those questions weren't sent.
    pub refused_checks: Vec<(Id, CheckRefusal)>,
    /// The terms a provider handed back in its answer to one of Core's own dry runs, as they arrived inside it, each
    /// once (provider-role 4.0.0, `REQ-QTE-6`, `T-020-56`): only from an answer the round kept and its snapshot didn't
    /// refuse, made by the provider asked, of the very tuple it was asked about. Stated before any segment of the order
    /// starts, so the caller takes them for the segments that do ([`crate::quote::TakesTerms`]); the router itself
    /// reads none of them.
    pub terms: Vec<Vec<u8>>,
    /// The payer instruction each reserve's yes carries, by the yes's receipt (provider-role 5.0.0): only from a yes
    /// the round kept, made by the reserve asked, whose instruction passes the contract's check
    /// ([`rutent_contracts::provider_role::check_payer_instruction`]), each as it arrived inside the signed answer. The
    /// caller hands it on unchanged; the router reads none of it.
    pub payer_instructions: Vec<(Receipt, PayerInstruction)>,
}

/// Why a routing stopped. Nothing after the failing step was asked or recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutingError {
    /// No snapshot was formed.
    Form(FormError),
    /// The router returned a record that fails its contract.
    Router(Violation),
    /// The router returned a record of another request, snapshot or bounds than the round gave it.
    NotItsRecord,
    /// The bounds with the other reserves' withdrawals excluded fail their contract or their check against the
    /// snapshot.
    Bounds(Violation),
    /// The log, the evidence store or policy refused or failed.
    Log(AppendFailure),
    /// The operator key didn't sign.
    Unsigned,
    /// Core's clock reads no time a timestamp can hold.
    Clock,
    /// A fresh identifier was one Core used before, or names the order.
    Transaction,
    /// A batch's questions are more than a charge can count.
    Uncountable,
}

impl From<AppendFailure> for RoutingError {
    fn from(failure: AppendFailure) -> Self {
        RoutingError::Log(failure)
    }
}

impl From<Unsigned> for RoutingError {
    fn from(_: Unsigned) -> Self {
        RoutingError::Unsigned
    }
}

/// An answer Core received.
struct Answer {
    provider: Id,
    tuple: TupleKey,
    asked: Asked,
    transaction: Option<Id>,
    bytes: Vec<u8>,
    /// Whether it answers Core's own question: a provider's names the transaction Core asked it under; a
    /// judgement is made by the verifier asked, about the subject and class asked.
    ours: bool,
    /// A withdrawal's dry run at the origin reserve the catalogue read as a yes, asked in the user's session.
    yes: bool,
    /// A dry run asked before the shortlist to price its tuple for this routing (`Run::price_at_quote`): it prices, and
    /// never confirms nor stands as the reserve's yes, which is the answer asked after the shortlist (item 9).
    pricing: bool,
    receipt: Option<Receipt>,
    /// Whether a snapshot's refusal of it was recorded: each refusal is recorded once.
    refusal_recorded: bool,
}

/// One routing's state as it runs.
struct Run<'r, 'p> {
    parts: &'r mut Parts<'p>,
    routing: Routing<'r>,
    /// The bounds every round runs under: the caller's, with the other reserves' withdrawals excluded, once the
    /// shortlist's snapshot shows them.
    bounds: Option<PolicyBounds>,
    answers: Vec<Answer>,
    asked: Vec<(TupleKey, String)>,
    sent: Vec<Sent>,
    refused_checks: Vec<(Id, CheckRefusal)>,
    /// The prices of the origin reserve's withdrawal tuples, and of the tuples whose terms require the order's inputs,
    /// each from its dry run asked before the shortlist (`T-030-16`, the engineer's ruling items 8 and 12(2)): this
    /// routing's alone, never a standing price.
    priced: Vec<Price>,
}

/// Runs one routing of one order (see the module's docs), with router `R`.
pub fn route<R: Router>(
    parts: &mut Parts<'_>,
    routing: Routing<'_>,
    history: &mut History,
) -> Result<Routed, RoutingError> {
    Rounds::<R>(PhantomData).run(parts, routing, history)
}

struct Rounds<R>(PhantomData<R>);

impl<R: Router> Rounds<R> {
    fn run(
        &self,
        parts: &mut Parts<'_>,
        routing: Routing<'_>,
        history: &mut History,
    ) -> Result<Routed, RoutingError> {
        let mut run = Run {
            parts,
            routing,
            bounds: None,
            answers: Vec::new(),
            asked: Vec::new(),
            sent: Vec::new(),
            refused_checks: Vec::new(),
            priced: Vec::new(),
        };
        // The origin reserve's withdrawal, in the order's own session, and each tuple needing the order's inputs, with
        // them: priced before the shortlist from their dry runs.
        let over = run.price_at_quote()?;
        let mut request = routing.request.clone();
        request.request_id = run.parts.fresh.id();
        request.round = Round::Shortlist {};
        let shortlist = self.round(&mut run, &request, RoutingRound::Shortlist, history)?;
        let mut choices = Vec::new();
        let finish = |run: Run<'_, '_>, shortlist, choices, offer| Routed {
            shortlist,
            choices,
            offer,
            terms: terms_handed_back(&run.answers),
            payer_instructions: payer_instructions_of_yes(&run.answers),
            sent: run.sent,
            refused_checks: run.refused_checks,
        };
        if let Some(why) = over {
            return Ok(finish(run, shortlist, choices, Offer::NotOffered(why)));
        }
        let Ok(asks) = shortlist::asks(&shortlist.record) else {
            return Ok(finish(
                run,
                shortlist,
                choices,
                Offer::NotOffered(NotOffered::NoRoute),
            ));
        };
        let shortlisted: Vec<Id> = asks.providers().cloned().collect();
        let verifiers = verifiers_of(&shortlist.record, &routing.order.needs);
        let questions: Vec<Question> = asks
            .providers()
            .flat_map(|p| {
                asks.of(p).iter().map(|q| Question {
                    tuple: TupleKey {
                        provider: p.clone(),
                        from: q.from.clone(),
                        to: q.to.clone(),
                    },
                    kind: q.kind,
                    amount_in: q.amount_in.clone(),
                })
            })
            .collect();
        let tuples: Vec<TupleKey> = questions.iter().map(|q| q.tuple.clone()).collect();
        let needs: Vec<&Need> = routing
            .order
            .needs
            .iter()
            .filter(|n| tuples.contains(&n.tuple))
            .collect();

        // The questions about people count against the caller's party's limit on asking about people, the
        // providers' questions against its limit on work (`REQ-AUZ-8`, `REQ-OPS-1`), each before any is asked.
        let over = match (questions.len(), needs.len()) {
            (sent, 0) => run.charge(Work::FanOut, sent)?,
            (0, people) => run.charge(Work::PersonQuestion, people)?,
            (sent, people) => match run.charge(Work::PersonQuestion, people)? {
                None => run.charge(Work::FanOut, sent)?,
                over => over,
            },
        };
        if let Some(why) = over {
            return Ok(finish(run, shortlist, choices, Offer::NotOffered(why)));
        }
        for need in &needs {
            if !run.ask_about_person(need, &shortlist.digest, &shortlisted, &verifiers, history)? {
                return Ok(finish(
                    run,
                    shortlist,
                    choices,
                    Offer::NotOffered(NotOffered::PersonQuestionsPastBound),
                ));
            }
        }
        for question in &questions {
            run.ask(question, &shortlist.record.snapshot, 0)?;
        }

        let refines = Refines {
            request_id: shortlist.record.request.request_id.clone(),
            taken_at: shortlist.record.snapshot.taken_at.clone(),
        };
        let mut over = None;
        for batch in 1..=LATER_ROUNDS + 1 {
            let mut choice = request.clone();
            choice.request_id = run.parts.fresh.id();
            choice.round = Round::Choice {
                refines: refines.clone(),
            };
            let recorded = self.round(&mut run, &choice, RoutingRound::Choice, history)?;
            let chosen = recorded.record.chosen.is_some();
            let again = unconfirmed(&recorded.record, &tuples, &run.asked);
            choices.push(recorded);
            if chosen || batch > LATER_ROUNDS || again.is_empty() {
                break;
            }
            if let Some(why) = run.charge(Work::FanOut, again.len())? {
                over = Some(why);
                break;
            }
            let last = &choices.last().expect("a choice round").record;
            for question in &again {
                run.ask(question, &last.snapshot, batch)?;
            }
        }
        let offer = match over {
            Some(why) => Offer::NotOffered(why),
            None => run.offer(&choices.last().expect("a choice round").record, &needs),
        };
        Ok(finish(run, shortlist, choices, offer))
    }

    /// One round: its snapshot formed, its refused statements recorded and its answers appended, then `route`; the
    /// record checked to be of what the round gave the router, then signed and appended, chained to the order's
    /// previous one.
    fn round(
        &self,
        run: &mut Run<'_, '_>,
        request: &Request,
        round: RoutingRound,
        history: &mut History,
    ) -> Result<Recorded, RoutingError> {
        let statements: Vec<Received> = match round {
            RoutingRound::Shortlist => Vec::new(),
            RoutingRound::Choice => run
                .answers
                .iter()
                .filter(|a| a.ours)
                .map(|a| Received {
                    tuple: a.tuple.clone(),
                    asked: a.asked.clone(),
                    bytes: a.bytes.clone(),
                })
                .collect(),
        };
        let snapshot_id = run.parts.fresh.id();
        let mut prices = in_force(run.routing.prices, &run.now()?);
        prices.extend(run.priced.iter().cloned());
        let formed = Snapshots::new(
            run.parts.catalogue,
            run.parts.clock,
            run.parts.exposures,
            run.parts.releases,
        )
        .form(&Ask {
            snapshot_id: snapshot_id.as_str(),
            bounds: run.bounds.as_ref().unwrap_or(run.routing.bounds),
            prices: &prices,
            statements: &statements,
        })
        .map_err(RoutingError::Form)?;
        if run.bounds.is_none() {
            let bounds = origin_only(
                run.routing.bounds,
                &formed.snapshot,
                &run.routing.order.origin_reserve,
            )?;
            run.bounds = Some(bounds);
        }
        let bounds = run.bounds.clone().expect("the routing's bounds");
        run.record_answers(&formed)?;

        let record = R::route(request, &formed.snapshot, &bounds);
        record.check().map_err(RoutingError::Router)?;
        if &record.request != request
            || record.snapshot != formed.snapshot
            || record.bounds != bounds
        {
            return Err(RoutingError::NotItsRecord);
        }
        let maker = &run.routing.operator.acts;
        let made_at = run.now()?;
        let recorded = ask::sign_record(run.parts.operator_key, &record, maker, &made_at)?;
        let digest = ask::digest(&recorded).ok_or(RoutingError::Unsigned)?;
        // The record as Core signed it, kept in the evidence store and appended as the operator's statement about
        // nothing before the entry that names it by digest: a Core that reopens reads its routes back from the store
        // it already keeps, never from memory (`T-020-46`, `NFR-6`).
        journal::append_stated(
            run.parts.log,
            run.parts.evidence,
            run.parts.clock,
            &recorded,
            run.routing.operator.clone(),
            run.routing.operator,
            None,
        )
        .map_err(|e| match e {
            Unappended::Append(failure) => RoutingError::Log(failure),
            Unappended::Unrecordable => RoutingError::Unsigned,
        })?;
        let (shortlisted, verifiers) = match round {
            RoutingRound::Shortlist => (
                Some(providers_of(&record)),
                verifiers_of(&record, &run.routing.order.needs),
            ),
            RoutingRound::Choice => (None, Vec::new()),
        };
        let receipt = journal::append_record(
            run.parts.log,
            run.parts.clock,
            journal::RecordEntry {
                who: run.routing.core,
                order: &run.routing.order.order,
                record_id: record.record_id(),
                round,
                digest: &digest,
                previous: history.previous.as_ref(),
                shortlisted,
                verifiers,
            },
        )?;
        history.previous = Some(receipt.clone());
        Ok(Recorded {
            record,
            recorded,
            digest,
            receipt,
        })
    }
}

/// The withdrawal tuples of `reserve` the snapshot advertises: from an outer node into the ledger.
fn withdrawal_tuples(snapshot: &CatalogueSnapshot, reserve: &Id) -> Vec<TupleKey> {
    snapshot
        .figures
        .iter()
        .filter_map(|figure| {
            let FigureValue::ReserveTuple { tuple } = &figure.value else {
                return None;
            };
            if figure.origin.provider() != Some(reserve)
                || !matches!(tuple.origin, NodeRef::Outer(_))
            {
                return None;
            }
            let unit = |decimals| Denomination {
                id: tuple.asset.clone(),
                decimals,
            };
            Some(TupleKey {
                provider: reserve.clone(),
                from: Endpoint {
                    node: tuple.origin.clone(),
                    asset: unit(tuple.decimals.origin),
                },
                to: Endpoint {
                    node: tuple.destination.clone(),
                    asset: unit(tuple.decimals.destination),
                },
            })
        })
        .collect()
}

/// The caller's bounds with every withdrawal tuple of the snapshot excluded but the origin reserve's: the yes an
/// order is routed on is its origin reserve's (`REQ-ORD-32`), and no other reserve is asked about the holder's funds.
fn origin_only(
    bounds: &PolicyBounds,
    snapshot: &CatalogueSnapshot,
    origin: &Id,
) -> Result<PolicyBounds, RoutingError> {
    let mut excluded: Vec<TupleKey> = bounds.excluded_tuples.to_vec();
    for figure in &snapshot.figures {
        let FigureValue::ReserveTuple { tuple } = &figure.value else {
            continue;
        };
        let Some(provider) = figure.origin.provider() else {
            continue;
        };
        if provider == origin || !matches!(tuple.origin, NodeRef::Outer(_)) {
            continue;
        }
        let unit = |decimals| Denomination {
            id: tuple.asset.clone(),
            decimals,
        };
        let key = TupleKey {
            provider: provider.clone(),
            from: Endpoint {
                node: tuple.origin.clone(),
                asset: unit(tuple.decimals.origin),
            },
            to: Endpoint {
                node: tuple.destination.clone(),
                asset: unit(tuple.decimals.destination),
            },
        };
        if !excluded.contains(&key) {
            excluded.push(key);
        }
    }
    let mut bounds = bounds.clone();
    bounds.excluded_tuples = Distinct::new(excluded).ok_or(RoutingError::Bounds(Violation(
        "excluded tuples are distinct",
    )))?;
    bounds.check().map_err(RoutingError::Bounds)?;
    bounds
        .check_against(snapshot)
        .map_err(RoutingError::Bounds)?;
    Ok(bounds)
}

/// The prices of `prices` still in force at `now`: all but those that carry an end and have reached it.
fn in_force(prices: &[Price], now: &Timestamp) -> Vec<Price> {
    prices
        .iter()
        .filter(|price| {
            price
                .valid_until
                .as_ref()
                .is_none_or(|until| until.unix_nanos() > now.unix_nanos())
        })
        .cloned()
        .collect()
}

impl Run<'_, '_> {
    fn now(&self) -> Result<Timestamp, RoutingError> {
        self.parts
            .clock
            .now()
            .timestamp()
            .ok_or(RoutingError::Clock)
    }

    /// Prices, for this routing alone, the tuples no standing price can be asked for (`T-030-16`, the engineer's ruling
    /// items 8 and 12(2)); the router cuts an operation with no price (`no_price`).
    ///
    /// - **The origin reserve's withdrawal tuples a route can start with**, from the request's `from`: a withdrawal's
    ///   dry run needs the holder's session, so each is asked in the order's own session, at the request's amount, as
    ///   the rounds ask a withdrawal, a balance check the catalogue lets out. Only a holder's own order is priced so: a
    ///   routing with no user present (a part recalculated) asks no withdrawal here.
    /// - **Each tuple whose terms require inputs** (a deposit, a transfer, a conversion), where the order holds every
    ///   input they require: a standing dry run carries no order's inputs, so it is asked with the order's own, at its
    ///   smallest band, as the refresh asks one. A tuple whose required inputs the order doesn't hold isn't asked, and
    ///   stays unpriced.
    ///
    /// All are charged first, together, as fanned-out work, then each asked under a fresh transaction, signed and logged
    /// about the order before it is sent. An answer prices its tuple where it is the answer to Core's own question, its
    /// maker's key binds it, its maker is the tuple's provider, it is an accepted dry run still valid, and, for a
    /// withdrawal, the catalogue reads it as a sufficient yes (`prices::price_of`). A refused or insufficient one leaves
    /// the tuple unpriced, and the router cuts it as before. Nothing becomes a standing price, and no answer serves
    /// another order or holder.
    ///
    /// The answer prices the step; it doesn't confirm it. A choice round counts only statements made at or after its
    /// shortlist's snapshot (router-api's two rounds), so a shortlisted tuple is asked again after the shortlist, as
    /// every shortlisted tuple is, and that answer is the one the route is confirmed on, and, for the withdrawal, the
    /// reserve's yes. A routing asks its origin reserve's withdrawal twice, each a balance check of its own.
    ///
    /// A sessionless tuple of the snapshot with no price in force in `Routing::prices` is asked too, at its smallest
    /// band, and priced the same way (the ruling of 2026-12-13).
    ///
    /// `Some(why)` where policy didn't let the questions go out.
    fn price_at_quote(&mut self) -> Result<Option<NotOffered>, RoutingError> {
        let order = self.routing.order;
        let request = self.routing.request;
        let snapshot_id = self.parts.fresh.id();
        // The prices in force now: one that carries an end and has passed it is none, whatever the caller handed in.
        let standing = in_force(self.routing.prices, &self.now()?);
        let formed = Snapshots::new(
            self.parts.catalogue,
            self.parts.clock,
            self.parts.exposures,
            self.parts.releases,
        )
        .form(&Ask {
            snapshot_id: snapshot_id.as_str(),
            bounds: self.routing.bounds,
            prices: &standing,
            statements: &[],
        })
        .map_err(RoutingError::Form)?;
        let wanted = |key: &TupleKey| {
            !standing.iter().any(|p| &p.tuple == key)
                && !self.routing.bounds.excluded_tuples.contains(key)
        };
        // Only the tuples some path from the request's origin to its destination can use are worth a question.
        let usable = prices::on_a_path(
            &formed.snapshot,
            &request.from,
            &request.to,
            self.routing.bounds.max_hops.get(),
        );
        let mut questions: Vec<Question> = Vec::new();
        if matches!(order.presence, Presence::User { .. }) {
            questions.extend(
                withdrawal_tuples(&formed.snapshot, &order.origin_reserve)
                    .into_iter()
                    .filter(|key| key.from == request.from && wanted(key))
                    .map(|tuple| Question {
                        tuple,
                        kind: OperationKind::Withdrawal,
                        amount_in: request.amount.clone(),
                    }),
            );
        }
        questions.extend(
            prices::sessionless(&formed.snapshot)
                .into_iter()
                .filter(|tuple| {
                    tuple
                        .required_inputs
                        .iter()
                        .all(|name| order.inputs.contains_key(name))
                        && wanted(&tuple.question.tuple)
                        && usable.contains(&tuple.question.tuple)
                })
                .map(|tuple| tuple.question),
        );
        if questions.is_empty() {
            return Ok(None);
        }
        if let Some(why) = self.charge(Work::FanOut, questions.len())? {
            return Ok(Some(why));
        }
        for question in questions {
            let before = self.answers.len();
            let sent = self.sent.len();
            self.ask(&question, &formed.snapshot, 0)?;
            if let Some(sent) = self.sent.get_mut(sent) {
                sent.pricing = true;
            }
            let Some(answer) = self.answers.get_mut(before) else {
                continue;
            };
            answer.pricing = true;
            let withdrawal = question.kind == OperationKind::Withdrawal;
            let (Some(transaction), true) = (&answer.transaction, answer.ours) else {
                continue;
            };
            if withdrawal && !answer.yes {
                continue;
            }
            if let Ok((price, _)) = prices::price_of(
                self.parts.catalogue,
                self.parts.clock,
                &question,
                transaction,
                &answer.bytes,
            ) {
                self.priced.push(price);
            }
        }
        Ok(None)
    }

    /// A transaction never asked under, naming nothing of the order.
    fn transaction(&mut self) -> Result<Id, RoutingError> {
        let id = self.parts.fresh.id();
        if self.parts.issued.contains(id.as_str())
            || id.as_str().contains(self.routing.order.order.as_str())
        {
            return Err(RoutingError::Transaction);
        }
        self.parts.issued.used.insert(id.as_str().to_owned());
        Ok(id)
    }

    /// Charges `count` questions of `work` to the caller's accountable party; `Some(why)` where policy didn't let the
    /// work go on: over the bound, refused, or not known. A count a charge can't hold is refused, never taken as
    /// within.
    fn charge(&mut self, work: Work, count: usize) -> Result<Option<NotOffered>, RoutingError> {
        let count = u64::try_from(count)
            .ok()
            .and_then(Count::new)
            .ok_or(RoutingError::Uncountable)?;
        let caller = &self.routing.order.caller;
        let charge = Charge {
            request: self.parts.fresh.id(),
            party: caller.party.clone(),
            caller: caller.clone(),
            work,
            count,
            order: Some(self.routing.order.order.clone()),
            at: self.now()?,
        };
        // Within: the work goes on. Otherwise none is done, and the routing says policy's own answer: over the bound,
        // refused for its class, or not known, never one taken for another.
        Ok(match self.parts.charges.charge(&charge)?.outcome {
            ChargeOutcome::Within { .. } => None,
            ChargeOutcome::Over { bound } => Some(NotOffered::OverBound { bound }),
            ChargeOutcome::Refused { class } => Some(NotOffered::ChargeRefused { class }),
            ChargeOutcome::NotKnown { cause } => Some(NotOffered::ChargeNotKnown { cause }),
        })
    }

    /// Puts a need to policy as a question about a person on the shortlisted route and, where allowed, asks its
    /// verifier. False where the set asked would pass its bound.
    fn ask_about_person(
        &mut self,
        need: &Need,
        shortlist: &Digest,
        shortlisted: &[Id],
        verifiers: &[Id],
        history: &mut History,
    ) -> Result<bool, RoutingError> {
        let order = self.routing.order;
        // The verifier receives the subject, so it is the one asked, recorded and bounded (`REQ-CPL-5`).
        let verifier = need.verifier.clone();
        let question = PersonQuestion {
            request: self.parts.fresh.id(),
            asker: order.caller.clone(),
            person: need.person.clone(),
            order: order.order.clone(),
            authority: Authority::ShortlistedRoute {
                shortlist: shortlist.clone(),
                providers: shortlisted.to_vec(),
                verifiers: verifiers.to_vec(),
            },
            ask: vec![verifier.clone()],
            asked_before: history.asked_about_person.clone(),
            at: self.now()?,
        };
        match self.parts.persons.ask_about_person(&question)?.outcome {
            PersonOutcome::Allowed {} => {}
            PersonOutcome::PastBound { .. } => return Ok(false),
            PersonOutcome::Refused { .. } | PersonOutcome::NotKnown { .. } => return Ok(true),
        }
        if !history.asked_about_person.contains(&verifier) {
            history.asked_about_person.push(verifier);
        }
        // A judgement request carries no transaction, so the question is logged about nothing its body doesn't
        // name, and the verifier's answer is bound by the need it answers alone (a residual, `T-025-05`).
        let operation = ask::judgement(&need.verifier, &need.subject, &need.class);
        let made_at = self.now()?;
        let bytes = ask::sign_question(
            self.parts.operator_key,
            self.bounds.as_ref().unwrap_or(self.routing.bounds),
            &self.routing.operator.acts,
            &made_at,
            operation,
        )?;
        let receipt = self.append_question(&bytes, None)?;
        self.sent.push(Sent {
            provider: need.verifier.clone(),
            transaction: None,
            tuple: need.tuple.clone(),
            amount: None,
            batch: 0,
            pricing: false,
            receipt,
        });
        if let Some(answer) = self.parts.providers.ask(&need.verifier, &bytes) {
            let ours = serde_json::from_slice::<Statement<Judgement>>(&answer)
                .ok()
                .is_some_and(|j| {
                    j.maker == need.verifier.as_str()
                        && j.statement.subject == need.subject
                        && j.statement.class == need.class
                });
            self.answers.push(Answer {
                provider: need.verifier.clone(),
                tuple: need.tuple.clone(),
                asked: Asked::Eligibility,
                transaction: None,
                bytes: answer,
                ours,
                yes: false,
                receipt: None,
                refusal_recorded: false,
                pricing: false,
            });
        }
        Ok(true)
    }

    /// Asks one provider one question, under a fresh transaction, logged before it is sent; a withdrawal only at the
    /// order's origin reserve, as a balance check the catalogue lets out.
    fn ask(
        &mut self,
        question: &Question,
        snapshot: &CatalogueSnapshot,
        batch: usize,
    ) -> Result<(), RoutingError> {
        let order = self.routing.order;
        let provider = question.tuple.provider.clone();
        let withdrawal = question.kind == OperationKind::Withdrawal;
        if withdrawal && provider != order.origin_reserve {
            return Ok(());
        }
        self.asked.push((
            question.tuple.clone(),
            question.amount_in.amount().as_str().to_owned(),
        ));
        let transaction = self.transaction()?;
        let inputs = ask::inputs_for(snapshot, &question.tuple, &order.inputs);
        let session = withdrawal.then(|| order.presence.session());
        let Some(operation) = ask::operation(question, &transaction, session, inputs) else {
            return Ok(());
        };
        let ticket = if withdrawal {
            // The holder's own order: a withdrawal at its origin reserve, in its session.
            let own = (provider == order.origin_reserve).then_some(order.order.as_str());
            match self
                .parts
                .catalogue
                .begin_check(&operation, own, self.parts.clock.now().floor())
            {
                Ok(ticket) => Some(ticket),
                Err(refusal) => {
                    self.refused_checks.push((provider, refusal));
                    return Ok(());
                }
            }
        } else {
            None
        };
        let made_at = self.now()?;
        let bytes = ask::sign_question(
            self.parts.operator_key,
            self.bounds.as_ref().unwrap_or(self.routing.bounds),
            &self.routing.operator.acts,
            &made_at,
            operation,
        )?;
        let about = About {
            order: Some(order.order.clone()),
            segment: None,
            transaction: Some(transaction.clone()),
            node: None,
        };
        let receipt = self.append_question(&bytes, Some(about))?;
        self.sent.push(Sent {
            provider: provider.clone(),
            transaction: Some(transaction.clone()),
            tuple: question.tuple.clone(),
            amount: Some(question.amount_in.clone()),
            batch,
            pricing: false,
            receipt,
        });
        let Some(answer) = self.parts.providers.ask(&provider, &bytes) else {
            if let Some(ticket) = &ticket {
                self.parts.catalogue.abandon_check(ticket);
            }
            return Ok(());
        };
        let ours = ask::transaction_of(&answer).as_deref() == Some(transaction.as_str());
        let mut yes = false;
        if let Some(ticket) = ticket {
            let verdict = serde_json::from_slice::<Statement<ResultBody>>(&answer)
                .ok()
                .map(|result| {
                    self.parts.catalogue.answer_check(
                        &ticket,
                        &result.statement,
                        self.parts.clock.now().floor(),
                    )
                });
            // An answer that couldn't be read as one leaves nothing to wait for.
            self.parts.catalogue.abandon_check(&ticket);
            yes = ours
                && verdict == Some(Verdict::Yes)
                && matches!(order.presence, Presence::User { .. });
        }
        let asked = match Wanted::for_kind(question.kind) {
            Wanted::FreshQuote if accepted(&answer) => Asked::FreshQuote,
            _ => Asked::DryRun {
                amount_in: question.amount_in.clone(),
            },
        };
        self.answers.push(Answer {
            provider,
            tuple: question.tuple.clone(),
            asked,
            transaction: Some(transaction),
            bytes: answer,
            ours,
            yes,
            receipt: None,
            refusal_recorded: false,
            pricing: false,
        });
        Ok(())
    }

    fn append_question(
        &mut self,
        bytes: &[u8],
        about: Option<About>,
    ) -> Result<Receipt, RoutingError> {
        journal::append_stated(
            self.parts.log,
            self.parts.evidence,
            self.parts.clock,
            bytes,
            self.routing.operator.clone(),
            self.routing.operator,
            about,
        )
        .map_err(|e| match e {
            Unappended::Append(failure) => RoutingError::Log(failure),
            Unappended::Unrecordable => RoutingError::Unsigned,
        })
    }

    /// Before a round's record is formed: every statement its snapshot refused, recorded once through
    /// [`record_refused`], and every other answer not yet appended, appended with its transaction in its `about`.
    fn record_answers(&mut self, formed: &Formed) -> Result<(), RoutingError> {
        let order = &self.routing.order.order;
        for refused in &formed.refused {
            let answer = self.answers.iter_mut().find(|a| a.bytes == refused.bytes);
            if answer.as_ref().is_some_and(|a| a.refusal_recorded) {
                continue;
            }
            let about = answer.as_ref().and_then(|a| about_answer(order, a));
            // The provider that handed the statement over presents it, whoever its envelope names as its maker.
            let presenter = answer.as_ref().map_or_else(
                || {
                    let maker = refused.maker().and_then(|m| Id::new(&m));
                    relay::presenter(
                        self.parts.catalogue,
                        &maker.unwrap_or_else(|| Id::new("unknown").expect("an id")),
                        Role::Provider,
                    )
                },
                |a| presented_by(self.parts.catalogue, a),
            );
            match record_refused(
                self.parts.evidence,
                self.parts.log,
                self.parts.clock,
                self.parts.catalogue,
                refused,
                &presenter,
                about,
            ) {
                Ok(receipt) => {
                    if let Some(answer) = answer {
                        answer.receipt.get_or_insert(receipt);
                        answer.refusal_recorded = true;
                    }
                }
                Err(RecordError::Unrecordable) => {}
                Err(RecordError::Append(failure)) => return Err(RoutingError::Log(failure)),
            }
        }
        for i in 0..self.answers.len() {
            if self.answers[i].receipt.is_some() {
                continue;
            }
            let answer = &self.answers[i];
            let maker = maker_of(self.parts.catalogue, answer);
            let presenter = presented_by(self.parts.catalogue, answer);
            let about = about_answer(order, answer);
            match journal::append_stated(
                self.parts.log,
                self.parts.evidence,
                self.parts.clock,
                &answer.bytes,
                maker,
                &presenter,
                about,
            ) {
                Ok(receipt) => self.answers[i].receipt = Some(receipt),
                Err(Unappended::Unrecordable) => {}
                Err(Unappended::Append(failure)) => return Err(RoutingError::Log(failure)),
            }
        }
        Ok(())
    }

    /// What the last choice round offers: its chosen candidate, only on its origin reserve's yes and with every
    /// judgement its tuples need.
    fn offer(&self, record: &DecisionRecord, needs: &[&Need]) -> Offer {
        let Some(chosen) = record.chosen() else {
            return Offer::NotOffered(NotOffered::NoRoute);
        };
        let order = self.routing.order;
        let mut reserve_yes = Vec::new();
        for part in chosen.parts.iter() {
            let first = part.operations.first();
            // A recalculated part's value is already in the book: one that starts with no withdrawal has no yes to
            // ask (`T-020-10`).
            if self.routing.request.follows.is_some() && first.kind != OperationKind::Withdrawal {
                continue;
            }
            // The reserve's yes is the answer asked after the shortlist, never the one that priced the step (item 9).
            let yes = self.answers.iter().find(|a| {
                a.yes
                    && !a.pricing
                    && a.provider == first.provider
                    && a.tuple.from == first.from
                    && a.tuple.to == first.to
                    && a.asked
                        == Asked::DryRun {
                            amount_in: first.amount_in.clone(),
                        }
            });
            match (yes.and_then(|a| a.receipt.clone()), &order.presence) {
                (Some(receipt), Presence::User { .. })
                    if first.provider == order.origin_reserve =>
                {
                    reserve_yes.push(receipt);
                }
                (_, Presence::User { .. }) => {
                    return Offer::NotOffered(NotOffered::NoReservesYes);
                }
                (_, Presence::AutomaticDeposit { .. }) => {}
            }
        }
        if let Some(tuple) = eligible(record, chosen, needs) {
            return Offer::NotOffered(NotOffered::NotEligible { tuple });
        }
        Offer::Offered {
            candidate: chosen.candidate_id.clone(),
            reserve_yes,
            session: match &order.presence {
                Presence::User { session } => Some(session.clone()),
                Presence::AutomaticDeposit { .. } => None,
            },
        }
    }
}

/// Whether `chosen`'s route meets every need: no operation cites a judgement of no, and each need of a tuple the
/// route uses is met by a cited judgement of yes. The tuple that fails, if any.
fn eligible(record: &DecisionRecord, chosen: &Candidate, needs: &[&Need]) -> Option<TupleKey> {
    for operation in chosen.parts.iter().flat_map(|p| p.operations.iter()) {
        let key = TupleKey {
            provider: operation.provider.clone(),
            from: operation.from.clone(),
            to: operation.to.clone(),
        };
        if cites_a_refusal(record, operation) {
            return Some(key);
        }
        for need in needs.iter().filter(|n| n.tuple == key) {
            if !judged(record, operation, need) {
                return Some(key);
            }
        }
    }
    None
}

/// Whether `operation` cites a judgement of its tuple by the verifier `need` names, about its subject and class,
/// whose answer is yes: a no meets no need.
fn judged(record: &DecisionRecord, operation: &Operation, need: &Need) -> bool {
    let tuple = operation.figures.first();
    operation.figures.iter().any(|id| {
        record.snapshot.figures.iter().any(|f| {
            &f.figure_id == id
                && matches!(&f.value, FigureValue::Eligibility { tuple: t, judgement }
                    if t == tuple
                        && judgement.maker == need.verifier.as_str()
                        && judgement.statement.subject == need.subject
                        && judgement.statement.class == need.class
                        && judgement.statement.answer == JudgementAnswer::Yes)
        })
    })
}

/// Whether `operation` cites a judgement whose answer is no.
///
/// The record's contract already refuses a kept candidate citing one; this is the rounds' own line, so a refusal is
/// never offered, and none can be what a need or a reliance rests on (`REQ-AUZ-5`, `REQ-CPL-12`).
fn cites_a_refusal(record: &DecisionRecord, operation: &Operation) -> bool {
    operation.figures.iter().any(|id| {
        record.snapshot.figures.iter().any(|f| {
            &f.figure_id == id
                && matches!(&f.value, FigureValue::Eligibility { judgement, .. }
                    if judgement.statement.answer == JudgementAnswer::No)
        })
    })
}

/// The terms each of Core's own answers handed back (`Routed::terms`), as JSON, each once: an answer the round kept
/// (appended, its snapshot refusing none of it), of Core's own question, carrying terms made by the provider asked for
/// the tuple it was asked about, and nothing else. The platform's signer signs terms only for that tuple; Core holds
/// them to it again, so a provider's terms for another tuple, or another provider's, never bind a segment here.
fn terms_handed_back(answers: &[Answer]) -> Vec<Vec<u8>> {
    let mut terms: Vec<Vec<u8>> = Vec::new();
    for answer in answers {
        if !answer.ours || answer.refusal_recorded || answer.receipt.is_none() {
            continue;
        }
        let Ok(result) = serde_json::from_slice::<Statement<ResultBody>>(&answer.bytes) else {
            continue;
        };
        let Some(stated) = result.statement.terms() else {
            continue;
        };
        let tuple = &stated.statement.tuple;
        let asked = result.maker == answer.provider.as_str()
            && stated.maker == answer.provider.as_str()
            && tuple.provider == answer.provider.as_str()
            && tuple.from.node == answer.tuple.from.node
            && tuple.from.asset == answer.tuple.from.asset
            && tuple.to.node == answer.tuple.to.node
            && tuple.to.asset == answer.tuple.to.asset;
        if !asked {
            continue;
        }
        if let Ok(bytes) = serde_json::to_vec(stated)
            && !terms.contains(&bytes)
        {
            terms.push(bytes);
        }
    }
    terms
}

/// The payer instruction each reserve's yes carries (`Routed::payer_instructions`), by the yes's receipt: an answer the
/// round kept and its snapshot refused none of, Core's own withdrawal dry run in the user's session, made by the reserve
/// asked, whose instruction passes the contract's check. A yes whose instruction fails it hands none on.
fn payer_instructions_of_yes(answers: &[Answer]) -> Vec<(Receipt, PayerInstruction)> {
    let mut out = Vec::new();
    for answer in answers {
        let Some(receipt) = &answer.receipt else {
            continue;
        };
        if !answer.ours || !answer.yes || answer.refusal_recorded {
            continue;
        }
        let Ok(result) = serde_json::from_slice::<Statement<ResultBody>>(&answer.bytes) else {
            continue;
        };
        if result.maker != answer.provider.as_str()
            || rutent_contracts::provider_role::check_payer_instruction(&result).is_err()
        {
            continue;
        }
        if let Some(instruction) = result.statement.payer_instruction() {
            out.push((receipt.clone(), instruction.clone()));
        }
    }
    out
}

/// A question Core asks one provider alone, outside a round, and what came back (`T-020-56`'s hold request).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AskedAlone {
    /// The question as Core signed it.
    pub question: Vec<u8>,
    /// The answer as it arrived, appended about the order and the question's transaction; `None` where nothing came
    /// back or nothing that could be recorded.
    pub answer: Option<Vec<u8>>,
}

/// A fresh transaction for a question about `order`: never one Core asked under, and naming nothing of the order, as
/// a round's are; then counted as issued.
pub(crate) fn fresh_transaction(parts: &mut Parts<'_>, order: &Id) -> Result<Id, RoutingError> {
    let id = parts.fresh.id();
    if parts.issued.contains(id.as_str()) || id.as_str().contains(order.as_str()) {
        return Err(RoutingError::Transaction);
    }
    parts.issued.used.insert(id.as_str().to_owned());
    Ok(id)
}

/// Asks `provider` the operator's `operation` about `order` under `transaction`, alone, as a round asks each of its
/// questions: signed with the operator key under `bounds`' deployment and protocol version, appended about the order
/// and the transaction before it is sent, and its answer, where one came back, appended about the same before anything
/// reads it (`REQ-AUD-2`). What the answer says is the caller's to hold to the question.
pub(crate) fn ask_alone(
    parts: &mut Parts<'_>,
    bounds: &PolicyBounds,
    operator: &Actor,
    order: &Id,
    provider: &Id,
    transaction: &Id,
    operation: rutent_contracts::provider_role::Operation,
) -> Result<AskedAlone, RoutingError> {
    let made_at = parts.clock.now().timestamp().ok_or(RoutingError::Clock)?;
    let question = ask::sign_question(
        parts.operator_key,
        bounds,
        &operator.acts,
        &made_at,
        operation,
    )?;
    let about = || About {
        order: Some(order.clone()),
        segment: None,
        transaction: Some(transaction.clone()),
        node: None,
    };
    let unappended = |e| match e {
        Unappended::Append(failure) => RoutingError::Log(failure),
        Unappended::Unrecordable => RoutingError::Unsigned,
    };
    journal::append_stated(
        parts.log,
        parts.evidence,
        parts.clock,
        &question,
        operator.clone(),
        operator,
        Some(about()),
    )
    .map_err(unappended)?;
    let Some(bytes) = parts.providers.ask(provider, &question) else {
        return Ok(AskedAlone {
            question,
            answer: None,
        });
    };
    let maker = maker_in(parts.catalogue, &bytes, provider);
    let presenter = relay::presenter(parts.catalogue, provider, maker.role);
    match journal::append_stated(
        parts.log,
        parts.evidence,
        parts.clock,
        &bytes,
        maker,
        &presenter,
        Some(about()),
    ) {
        Ok(_) => Ok(AskedAlone {
            question,
            answer: Some(bytes),
        }),
        Err(Unappended::Unrecordable) => Ok(AskedAlone {
            question,
            answer: None,
        }),
        Err(Unappended::Append(failure)) => Err(RoutingError::Log(failure)),
    }
}

/// What an answer is about: its order and the transaction Core asked it under; a judgement, which names no
/// transaction, about nothing (core-internal's README, "Two kinds of entry").
fn about_answer(order: &Id, answer: &Answer) -> Option<About> {
    answer.transaction.as_ref().map(|transaction| About {
        order: Some(order.clone()),
        segment: None,
        transaction: Some(transaction.clone()),
        node: None,
    })
}

/// Who an answer claims made it: its provider, acting for its publisher, or for the operator where the operator
/// publishes it; a judgement in the verifier's role.
fn maker_of(catalogue: &Catalogue, answer: &Answer) -> Actor {
    maker_in(catalogue, &answer.bytes, &answer.provider)
}

/// [`maker_of`], for `bytes` that `provider` handed back.
fn maker_in(catalogue: &Catalogue, bytes: &[u8], provider: &Id) -> Actor {
    let envelope = serde_json::from_slice::<serde_json::Value>(bytes).ok();
    let judgement = envelope
        .as_ref()
        .is_some_and(|v| v.get("shape").and_then(|s| s.as_str()) == Some(JUDGEMENT_SHAPE));
    // The maker its envelope names, as the log reads it; the provider asked where it names none Core can read. Who
    // handed it over is [`presented_by`], and the entry names it apart where it isn't the maker.
    let acts = envelope
        .as_ref()
        .and_then(|v| v.get("maker").and_then(|m| m.as_str()).and_then(Id::new))
        .unwrap_or_else(|| provider.clone());
    relay::presenter(
        catalogue,
        &acts,
        if judgement {
            Role::Verifier
        } else {
            Role::Provider
        },
    )
}

/// Who handed `answer` to Core: the provider (or verifier) Core asked, whoever its envelope names as its maker.
fn presented_by(catalogue: &Catalogue, answer: &Answer) -> Actor {
    let role = maker_of(catalogue, answer).role;
    relay::presenter(catalogue, &answer.provider, role)
}

/// Whether an answer is an accepted dry run: a quote, where a fresh quote was asked for. Anything else is read as a
/// dry run's answer, a refusal among them, as the router's shortlist admits it.
fn accepted(answer: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(answer)
        .ok()
        .and_then(|v| {
            v.get("statement")?
                .get("outcome")?
                .get("status")?
                .as_str()
                .map(|s| s == "dry_run_accepted")
        })
        .unwrap_or(false)
}

/// The verifiers the tuples of a shortlist round's kept candidates need, by the order's needs, each once.
fn verifiers_of(record: &DecisionRecord, needs: &[Need]) -> Vec<Id> {
    let mut verifiers: Vec<Id> = Vec::new();
    for candidate in record.shortlist() {
        for operation in candidate.parts.iter().flat_map(|p| p.operations.iter()) {
            for need in needs.iter().filter(|n| {
                n.tuple.provider == operation.provider
                    && n.tuple.from == operation.from
                    && n.tuple.to == operation.to
            }) {
                if !verifiers.contains(&need.verifier) {
                    verifiers.push(need.verifier.clone());
                }
            }
        }
    }
    verifiers
}

/// The providers a shortlist round shortlisted, each once, in the order the record names them.
fn providers_of(record: &DecisionRecord) -> Vec<Id> {
    let mut providers: Vec<Id> = Vec::new();
    for candidate in record.shortlist() {
        for operation in candidate.parts.iter().flat_map(|p| p.operations.iter()) {
            if !providers.contains(&operation.provider) {
                providers.push(operation.provider.clone());
            }
        }
    }
    providers
}

/// A choice round's operations to ask again: each of a candidate it dropped as unconfirmed or for a voided quote,
/// at a tuple the shortlist asked about, at an amount that tuple wasn't asked at.
fn unconfirmed(
    record: &DecisionRecord,
    shortlisted: &[TupleKey],
    asked: &[(TupleKey, String)],
) -> Vec<Question> {
    let mut again: Vec<Question> = Vec::new();
    for candidate in record.candidates() {
        if !matches!(
            candidate.dropped,
            Some(DropReason::Unconfirmed { .. } | DropReason::QuoteVoided { .. })
        ) {
            continue;
        }
        for operation in candidate.parts.iter().flat_map(|p| p.operations.iter()) {
            let key = TupleKey {
                provider: operation.provider.clone(),
                from: operation.from.clone(),
                to: operation.to.clone(),
            };
            let amount = operation.amount_in.amount().as_str();
            if !shortlisted.contains(&key)
                || asked.iter().any(|(t, a)| t == &key && a == amount)
                || again
                    .iter()
                    .any(|q| q.tuple == key && q.amount_in == operation.amount_in)
            {
                continue;
            }
            again.push(Question {
                tuple: key,
                kind: operation.kind,
                amount_in: operation.amount_in.clone(),
            });
        }
    }
    again
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A choice-round record whose chosen route cites one judgement, of `verifier-kyc` about `subj-42` for
    /// `kyc.natural_person`, from the contract's fixtures; the judgement's answer is set to `answer`.
    fn record_citing(answer: JudgementAnswer) -> DecisionRecord {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../contracts/router-api/fixtures/valid/decision-record-over-a-ceiling-on-what-it-produces.json",
        );
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        // The contract refuses a record choosing a route that cites a no, so the answer is set on the record read.
        let mut record: DecisionRecord =
            serde_json::from_value(value["statement"].clone()).unwrap();
        for figure in record.snapshot.figures.iter_mut() {
            if let FigureValue::Eligibility { judgement, .. } = &mut figure.value {
                judgement.statement.answer = answer;
            }
        }
        assert!(record.chosen().is_some(), "the fixture chooses a route");
        record
    }

    /// The operation of the chosen route that cites the judgement, and the need that judgement meets.
    fn operation_and_need(record: &DecisionRecord) -> (Operation, Need) {
        let chosen = record.chosen().expect("a route is chosen");
        chosen
            .parts
            .iter()
            .flat_map(|p| p.operations.iter())
            .find_map(|operation| {
                operation.figures.iter().find_map(|id| {
                    let figure = record
                        .snapshot
                        .figures
                        .iter()
                        .find(|f| &f.figure_id == id)?;
                    let FigureValue::Eligibility { tuple, judgement } = &figure.value else {
                        return None;
                    };
                    let _ = tuple;
                    Some((
                        operation.clone(),
                        Need {
                            tuple: TupleKey {
                                provider: operation.provider.clone(),
                                from: operation.from.clone(),
                                to: operation.to.clone(),
                            },
                            person: Id::new("person-1").unwrap(),
                            verifier: Id::new(&judgement.maker).unwrap(),
                            subject: judgement.statement.subject.clone(),
                            class: judgement.statement.class.clone(),
                        },
                    ))
                })
            })
            .expect("a chosen operation cites the judgement")
    }

    /// A need is met by a judgement whose answer is yes, and by none whose answer is no: through `eligible`, the
    /// check `offer` makes of the chosen route.
    // verifies: REQ-AUZ-5
    #[test]
    fn tuple_whose_verifier_answered_no_is_not_offered() {
        let yes = record_citing(JudgementAnswer::Yes);
        let (operation, need) = operation_and_need(&yes);
        let tuple = need.tuple.clone();
        let chosen = yes.chosen().unwrap();
        assert!(judged(&yes, &operation, &need), "a yes meets its need");
        assert_eq!(eligible(&yes, chosen, &[&need]), None);
        // A need nothing cited meets holds the route back: the call to `judged` in `eligible`.
        let other = Need {
            subject: "another-subject".to_owned(),
            ..need.clone()
        };
        assert_eq!(eligible(&yes, chosen, &[&other]), Some(tuple.clone()));

        let no = record_citing(JudgementAnswer::No);
        let (_, need) = operation_and_need(&no);
        assert!(!judged(&no, &operation, &need), "a no meets no need");
        assert_eq!(
            eligible(&no, no.chosen().unwrap(), &[&need]),
            Some(tuple),
            "a tuple whose verifier answered no is not eligible"
        );
    }

    /// A route whose operation cites a refusal is refused whether or not a need names it: nothing a reliance could
    /// rest on is a no. The call to `cites_a_refusal` in `eligible`.
    // verifies: REQ-AUZ-5, REQ-CPL-12
    #[test]
    fn route_citing_a_verifiers_refusal_as_its_judgement_is_refused() {
        let yes = record_citing(JudgementAnswer::Yes);
        let (operation, need) = operation_and_need(&yes);
        assert!(!cites_a_refusal(&yes, &operation));
        assert_eq!(eligible(&yes, yes.chosen().unwrap(), &[]), None);

        let no = record_citing(JudgementAnswer::No);
        let (operation, _) = operation_and_need(&no);
        assert!(cites_a_refusal(&no, &operation));
        assert_eq!(
            eligible(&no, no.chosen().unwrap(), &[]),
            Some(need.tuple),
            "no need names the no, and the route is refused all the same"
        );
    }

    /// The rounds hand back the terms of Core's own answers only for the tuple asked, each once, and only from an
    /// answer they kept: never terms of other decimals, another node or another provider than asked, nor from an answer
    /// not Core's, not recorded, or refused by its snapshot. A second layer behind the platform's signer, which compares
    /// a tuple's asset by its id alone (`T-020-56`'s review, gap 4; `REQ-QTE-6`). The reviewer's probe, kept.
    // verifies: REQ-QTE-6
    #[test]
    fn terms_handed_back_are_only_those_of_the_tuple_asked_in_an_answer_kept() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/provider-role/fixtures/valid/result-withdrawal-handing-back-its-terms.json");
        let bytes = std::fs::read(path).unwrap();
        let tuple: TupleKey = serde_json::from_value(serde_json::json!({
            "provider": "acme-co",
            "from": { "node": { "network": "co-ach" }, "asset": { "id": "COP", "decimals": 2 } },
            "to": { "node": "bank-ledger", "asset": { "id": "COP", "decimals": 2 } },
        }))
        .unwrap();
        let receipt: rutent_contracts::core_internal::Receipt = serde_json::from_value(serde_json::json!({
            "log": "log-1", "index": 1, "entry": { "algorithm": "sha-256", "value": format!("{:064x}", 1) },
        }))
        .unwrap();
        let answer = |provider: &str,
                      tuple: TupleKey,
                      ours: bool,
                      receipt: Option<rutent_contracts::core_internal::Receipt>,
                      refused: bool,
                      bytes: Vec<u8>| Answer {
            provider: Id::new(provider).unwrap(),
            tuple,
            asked: crate::snapshot::Asked::FreshQuote,
            transaction: Id::new("tx-012"),
            bytes,
            ours,
            yes: false,
            receipt,
            refusal_recorded: refused,
            pricing: false,
        };
        let honest = || {
            answer(
                "acme-co",
                tuple.clone(),
                true,
                Some(receipt.clone()),
                false,
                bytes.clone(),
            )
        };
        assert_eq!(
            terms_handed_back(&[honest(), honest()]).len(),
            1,
            "honest, once"
        );
        let mut other = tuple.clone();
        other.to.asset.decimals = 0;
        let mut other_node = tuple.clone();
        other_node.to.node = serde_json::from_value(serde_json::json!("other-ledger")).unwrap();
        let mut forged: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        forged["statement"]["outcome"]["terms"]["statement"]["tuple"]["to"]["node"] =
            "other-ledger".into();
        let forged = serde_json::to_vec(&forged).unwrap();
        let cases = [
            (
                "other decimals",
                answer(
                    "acme-co",
                    other,
                    true,
                    Some(receipt.clone()),
                    false,
                    bytes.clone(),
                ),
            ),
            (
                "other node asked",
                answer(
                    "acme-co",
                    other_node,
                    true,
                    Some(receipt.clone()),
                    false,
                    bytes.clone(),
                ),
            ),
            (
                "terms for another node than asked",
                answer(
                    "acme-co",
                    tuple.clone(),
                    true,
                    Some(receipt.clone()),
                    false,
                    forged,
                ),
            ),
            (
                "other provider",
                answer(
                    "other-co",
                    tuple.clone(),
                    true,
                    Some(receipt.clone()),
                    false,
                    bytes.clone(),
                ),
            ),
            (
                "not ours",
                answer(
                    "acme-co",
                    tuple.clone(),
                    false,
                    Some(receipt.clone()),
                    false,
                    bytes.clone(),
                ),
            ),
            (
                "unrecorded",
                answer("acme-co", tuple.clone(), true, None, false, bytes.clone()),
            ),
            (
                "refused",
                answer(
                    "acme-co",
                    tuple.clone(),
                    true,
                    Some(receipt.clone()),
                    true,
                    bytes.clone(),
                ),
            ),
        ];
        for (name, a) in cases {
            let got = terms_handed_back(&[a]);
            assert!(got.is_empty(), "{name}");
        }
    }
}
