//! The prices Core quotes from, refreshed from each granted tuple's own signed dry run (`T-030-16`, part 3; the
//! engineer's rulings of 2026-12-03 (b) and 2026-12-04, item 7). A change to the rounds outside their owning row, which
//! `T-030-16`'s row names.
//!
//! A tuple's price is its provider's word: the fee, the rate where the tuple sets one and the declared settlement time
//! of its signed dry-run answer (`REQ-QTE-1`, `REQ-QTE-3`, `REQ-QTE-6`). [`refresh`] asks each tuple the snapshot
//! advertises whose dry run needs neither a session nor an input (a reserve's deposit, a ramp's transfer, an exchange's
//! conversion, whose terms require no input). A withdrawal's dry run carries the holder's session, and a tuple whose
//! terms require inputs is asked with an order's own: both are priced at the quote, for that routing alone
//! (`Run::price_at_quote`, the engineer's ruling items 8 and 12(2)). A tuple the refresh does ask is priced at the quote
//! too, wherever the book holds no price of it in force (never refreshed, or lapsed): a routing doesn't wait for the
//! next refresh, and the refresh stays the only source of a standing price (the ruling of 2026-12-13). The refresh asks:
//!
//! - each question its own transaction, drawn fresh and never one Core asked under, at the tuple's smallest band;
//! - signed with the operator key and appended about that transaction alone, no order (the ruling's (b)), before it is
//!   sent, through `rounds/journal.rs`, as the rounds ask;
//! - its answer appended as a stated entry about the same transaction, before Core quotes from it.
//!
//! An answer prices its tuple only where it is the answer to Core's own question, its maker's key binds it now (the
//! statement and every statement nested in it, [`bind_statement`], the rule the log's key register holds it to: a key
//! of the provider's accepted advertisement, under a grant in force), its maker is the tuple's own provider, it is an
//! accepted dry run, and it is still valid. Every other answer is kept as the log records it and prices nothing.
//!
//! [`PriceBook`] holds each tuple's last such price until the earlier of its answer's `valid_until` and its `made_at`
//! plus the deployment's validity window, then quotes from nothing for it. A dry run that fails, times out or is
//! refused leaves the tuple's last price standing until then; the failure is the operator's to see in the round
//! ([`Refreshed`]), and counts against nothing of a customer's. No price comes from the settings or a constant.

use std::collections::BTreeMap;

use rutent_contracts::core_internal::calls::AppendFailure;
use rutent_contracts::core_internal::{About, Actor, Receipt, Role};
use rutent_contracts::provider_role::{
    ConversionOutcome, ConversionResult, Denomination, Fee, NodeRef, ReserveMovementOutcome,
    ReserveMovementResult, ResultBody, SafeInteger, Statement, Terms, TransferOutcome,
    TransferResult, TupleTerms,
};
use rutent_contracts::router_api::{
    CatalogueSnapshot, Endpoint, FeeFormula, FigureValue, Id, OperationKind, PolicyBounds,
    PositiveAmount, Pricing, Timestamp, TupleKey,
};

use super::ask::{self, Question};
use super::journal::{self, Unappended};
use super::{Parts, maker_in};
use crate::relay;
use crate::snapshot::{Ask, Clock, Price, Snapshots, bind_statement};

/// The prices Core holds: each tuple's last price from a verified answer, until it lapses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PriceBook {
    validity_seconds: u64,
    /// Each tuple's last price, one per tuple.
    held: Vec<Held>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    price: Price,
    /// Nanoseconds since the epoch at which it lapses.
    until: i128,
}

impl PriceBook {
    /// An empty book, each price it takes lapsing at most `validity_seconds` after its answer was made.
    pub fn new(validity_seconds: u64) -> Self {
        Self {
            validity_seconds,
            held: Vec::new(),
        }
    }

    /// The deployment's validity window, in seconds.
    pub fn validity_seconds(&self) -> u64 {
        self.validity_seconds
    }

    /// The prices still in force at `now`, by tuple.
    pub fn current(&self, now: &Timestamp) -> Vec<Price> {
        self.held
            .iter()
            .filter(|held| now.unix_nanos() < held.until)
            .map(|held| held.price.clone())
            .collect()
    }

    /// Takes `price`, valid until `valid_until`, in place of its tuple's last.
    fn take(&mut self, price: Price, valid_until: &Timestamp) {
        let window = i128::from(self.validity_seconds).saturating_mul(1_000_000_000);
        let until = valid_until
            .unix_nanos()
            .min(price.stated_at.unix_nanos().saturating_add(window));
        // The price carries the end the book holds it to, so a caller that is handed it can see when it lapses: the
        // answer's own where that is the earlier, else the window's, to the second below it, never over it. Where
        // that can't be written, the price's own statement time, already past: lapsed, failing closed.
        let mut price = price;
        price.valid_until = Some(if valid_until.unix_nanos() <= until {
            valid_until.clone()
        } else {
            u64::try_from(until.div_euclid(1_000_000_000))
                .ok()
                .and_then(|seconds| {
                    Timestamp::new(rutent_prov::catalogue::Instant(seconds).rfc3339()?)
                })
                .unwrap_or_else(|| price.stated_at.clone())
        });
        self.held.retain(|held| held.price.tuple != price.tuple);
        self.held.push(Held { price, until });
    }
}

/// One tuple's refresh: its answer's receipt where it priced the tuple, else why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refreshed {
    /// The tuple asked.
    pub tuple: TupleKey,
    /// The receipt of the answer it is now priced from, or why it isn't.
    pub outcome: Result<Receipt, NotRefreshed>,
}

/// Why a tuple's price wasn't refreshed. Its last price stands until it lapses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRefreshed {
    /// No dry run could be stated for it.
    Unaskable,
    /// A fresh transaction was one Core used before.
    Transaction,
    /// The question couldn't be signed.
    Unsigned,
    /// The log didn't take the question or the answer.
    Log(AppendFailure),
    /// The provider answered nothing.
    Silent,
    /// The answer isn't to Core's own question, or its maker's key doesn't bind it, or its maker isn't the tuple's
    /// provider.
    NotAttributed,
    /// The answer isn't an accepted dry run (a refusal among them).
    NotAccepted,
    /// The answer's validity has passed, or what it states isn't a price.
    Unpriceable,
}

/// Refreshes `book` from a dry run of each tuple the catalogue advertises whose dry run needs neither a session nor an
/// input, asked as the module's documentation gives, in `operator`'s name under `bounds`.
pub fn refresh(
    parts: &mut Parts<'_>,
    operator: &Actor,
    bounds: &PolicyBounds,
    book: &mut PriceBook,
) -> Vec<Refreshed> {
    let snapshot_id = parts.fresh.id();
    let Ok(formed) = Snapshots::new(
        parts.catalogue,
        parts.clock,
        parts.exposures,
        parts.releases,
    )
    .form(&Ask {
        snapshot_id: snapshot_id.as_str(),
        bounds,
        prices: &[],
        statements: &[],
    }) else {
        return Vec::new();
    };
    let questions: Vec<Question> = sessionless(&formed.snapshot)
        .into_iter()
        .filter(|tuple| tuple.required_inputs.is_empty())
        .map(|tuple| tuple.question)
        .collect();
    questions
        .into_iter()
        .map(|question| Refreshed {
            tuple: question.tuple.clone(),
            outcome: refresh_one(parts, operator, bounds, &formed.snapshot, &question, book),
        })
        .collect()
}

fn refresh_one(
    parts: &mut Parts<'_>,
    operator: &Actor,
    bounds: &PolicyBounds,
    snapshot: &CatalogueSnapshot,
    question: &Question,
    book: &mut PriceBook,
) -> Result<Receipt, NotRefreshed> {
    let transaction = parts.fresh.id();
    if parts.issued.contains(transaction.as_str()) {
        return Err(NotRefreshed::Transaction);
    }
    parts.issued.used.insert(transaction.as_str().to_owned());
    let inputs = ask::inputs_for(snapshot, &question.tuple, &BTreeMap::new());
    let operation =
        ask::operation(question, &transaction, None, inputs).ok_or(NotRefreshed::Unaskable)?;
    let made_at = parts
        .clock
        .now()
        .timestamp()
        .ok_or(NotRefreshed::Unsigned)?;
    let bytes = ask::sign_question(
        parts.operator_key,
        bounds,
        &operator.acts,
        &made_at,
        operation,
    )
    .map_err(|_| NotRefreshed::Unsigned)?;
    let about = About {
        order: None,
        segment: None,
        transaction: Some(transaction.clone()),
        node: None,
    };
    append(parts, &bytes, operator.clone(), operator, about.clone())?;
    let provider = &question.tuple.provider;
    let answer = parts
        .providers
        .ask(provider, &bytes)
        .ok_or(NotRefreshed::Silent)?;
    let maker = maker_in(parts.catalogue, &answer, provider);
    let presenter = relay::presenter(parts.catalogue, provider, Role::Provider);
    let receipt = append(parts, &answer, maker, &presenter, about)?;
    let price = price_of(
        parts.catalogue,
        parts.clock,
        question,
        &transaction,
        &answer,
    )?;
    book.take(price.0, &price.1);
    Ok(receipt)
}

fn append(
    parts: &mut Parts<'_>,
    bytes: &[u8],
    maker: Actor,
    presenter: &Actor,
    about: About,
) -> Result<Receipt, NotRefreshed> {
    journal::append_stated(
        parts.log,
        parts.evidence,
        parts.clock,
        bytes,
        maker,
        presenter,
        Some(about),
    )
    .map_err(|e| match e {
        Unappended::Append(failure) => NotRefreshed::Log(failure),
        Unappended::Unrecordable => NotRefreshed::Unsigned,
    })
}

/// A tuple whose dry run takes no session: the question that prices it, at its smallest band, and the inputs its terms
/// require of an order.
pub(super) struct Sessionless {
    pub(super) question: Question,
    pub(super) required_inputs: Vec<String>,
}

/// The tuples of `snapshot` whose dry run takes no session: each reserve's deposit, ramp's transfer and exchange's
/// conversion, never a withdrawal, whose dry run carries the holder's session.
pub(super) fn sessionless(snapshot: &CatalogueSnapshot) -> Vec<Sessionless> {
    snapshot
        .figures
        .iter()
        .filter_map(|figure| {
            let provider = figure.origin.provider()?.clone();
            let (kind, from, to, terms) = sessionless_tuple(&figure.value)?;
            Some(Sessionless {
                question: Question {
                    tuple: TupleKey { provider, from, to },
                    kind,
                    amount_in: PositiveAmount::new(terms.bands.first()?.min.clone())?,
                },
                required_inputs: terms.required_inputs.clone(),
            })
        })
        .collect()
}

/// The two ends of a tuple figure, whichever its category and its direction: a reserve's deposit or withdrawal, a
/// ramp's transfer, an exchange's conversion. `None` for a figure that isn't a tuple.
fn ends_of(value: &FigureValue) -> Option<(Endpoint, Endpoint)> {
    let unit = |id: &str, decimals: u8| Denomination {
        id: id.to_owned(),
        decimals,
    };
    let at = |node: NodeRef, asset| Endpoint { node, asset };
    Some(match value {
        FigureValue::ReserveTuple { tuple } => (
            at(
                tuple.origin.clone(),
                unit(&tuple.asset, tuple.decimals.origin),
            ),
            at(
                tuple.destination.clone(),
                unit(&tuple.asset, tuple.decimals.destination),
            ),
        ),
        FigureValue::RampTuple { tuple } => (
            at(
                NodeRef::Inner(tuple.origin.clone()),
                unit(&tuple.asset, tuple.decimals.origin),
            ),
            at(
                NodeRef::Inner(tuple.destination.clone()),
                unit(&tuple.asset, tuple.decimals.destination),
            ),
        ),
        FigureValue::ExchangeTuple { tuple } => (
            at(NodeRef::Inner(tuple.node.clone()), tuple.from.clone()),
            at(NodeRef::Inner(tuple.node.clone()), tuple.to.clone()),
        ),
        _ => return None,
    })
}

/// The tuples of `snapshot` that lie on some path of at most `max_hops` segments from `from` to `to`: the space the
/// router's own search walks (each tuple at most once in a path), taken over every tuple the snapshot advertises, the
/// priced and the unpriced alike, since an unpriced one is what the quote is about to price. A tuple whose origin is no
/// nearer `from`, and whose destination no nearer `to`, than `max_hops` allows is on none, so no route could use it
/// and no price of it is worth a question. Hop distances are the shortest ones, never more than a path's own, so the
/// set is a superset of the tuples a route can use (a tuple on a loop through the route may be in it).
pub(super) fn on_a_path(
    snapshot: &CatalogueSnapshot,
    from: &Endpoint,
    to: &Endpoint,
    max_hops: u8,
) -> Vec<TupleKey> {
    let edges: Vec<(TupleKey, Endpoint, Endpoint)> = snapshot
        .figures
        .iter()
        .filter_map(|figure| {
            let provider = figure.origin.provider()?.clone();
            let (a, b) = ends_of(&figure.value)?;
            let key = TupleKey {
                provider,
                from: a.clone(),
                to: b.clone(),
            };
            Some((key, a, b))
        })
        .collect();
    // Shortest hops from `start`, walking the edges forward (from the origin) or backward (from the destination).
    let distances = |start: &Endpoint, forward: bool| -> Vec<(Endpoint, u8)> {
        let mut seen = vec![(start.clone(), 0u8)];
        for hops in 0..max_hops {
            let level: Vec<Endpoint> = seen
                .iter()
                .filter(|(_, d)| *d == hops)
                .map(|(e, _)| e.clone())
                .collect();
            for (_, a, b) in &edges {
                let (near, far) = if forward { (a, b) } else { (b, a) };
                if level.contains(near) && !seen.iter().any(|(e, _)| e == far) {
                    seen.push((far.clone(), hops + 1));
                }
            }
        }
        seen
    };
    let from_origin = distances(from, true);
    let to_destination = distances(to, false);
    let nearest = |seen: &[(Endpoint, u8)], end: &Endpoint| {
        seen.iter()
            .find(|(e, _)| e == end)
            .map(|(_, d)| u32::from(*d))
    };
    edges
        .into_iter()
        .filter(|(_, a, b)| {
            matches!(
                (nearest(&from_origin, a), nearest(&to_destination, b)),
                (Some(x), Some(y)) if x + 1 + y <= u32::from(max_hops)
            )
        })
        .map(|(key, _, _)| key)
        .collect()
}

/// The kind, ends and terms of a tuple whose dry run takes no session; `None` for a withdrawal, or a figure that isn't
/// a tuple.
fn sessionless_tuple(value: &FigureValue) -> Option<(OperationKind, Endpoint, Endpoint, &Terms)> {
    let unit = |id: &str, decimals: u8| Denomination {
        id: id.to_owned(),
        decimals,
    };
    let at = |node: NodeRef, asset| Endpoint { node, asset };
    Some(match value {
        FigureValue::ReserveTuple { tuple } if matches!(tuple.origin, NodeRef::Inner(_)) => (
            OperationKind::Deposit,
            at(
                tuple.origin.clone(),
                unit(&tuple.asset, tuple.decimals.origin),
            ),
            at(
                tuple.destination.clone(),
                unit(&tuple.asset, tuple.decimals.destination),
            ),
            &tuple.terms,
        ),
        FigureValue::RampTuple { tuple } => (
            OperationKind::Route,
            at(
                NodeRef::Inner(tuple.origin.clone()),
                unit(&tuple.asset, tuple.decimals.origin),
            ),
            at(
                NodeRef::Inner(tuple.destination.clone()),
                unit(&tuple.asset, tuple.decimals.destination),
            ),
            &tuple.terms,
        ),
        FigureValue::ExchangeTuple { tuple } => (
            OperationKind::Exchange,
            at(NodeRef::Inner(tuple.node.clone()), tuple.from.clone()),
            at(NodeRef::Inner(tuple.node.clone()), tuple.to.clone()),
            &tuple.terms,
        ),
        _ => return None,
    })
}

/// An accepted dry run's figures: its fee, validity, settlement time, rate and signed terms.
struct Accepted<'a> {
    fee: &'a Fee,
    valid_until: &'a str,
    settlement_seconds: SafeInteger,
    rate: Option<&'a str>,
    terms: Option<&'a Statement<TupleTerms>>,
}

fn accepted(body: &ResultBody, kind: OperationKind) -> Option<Accepted<'_>> {
    Some(match (kind, body) {
        (
            OperationKind::Deposit,
            ResultBody::Deposit(ReserveMovementResult {
                outcome: ReserveMovementOutcome::DryRunAccepted(a),
                ..
            }),
        )
        | (
            OperationKind::Withdrawal,
            ResultBody::Withdrawal(ReserveMovementResult {
                outcome: ReserveMovementOutcome::DryRunAccepted(a),
                ..
            }),
        ) => Accepted {
            fee: &a.fee,
            valid_until: &a.valid_until,
            settlement_seconds: a.settlement_seconds,
            rate: None,
            terms: a.terms.as_deref(),
        },
        (
            OperationKind::Route,
            ResultBody::Transfer(TransferResult {
                outcome: TransferOutcome::DryRunAccepted(q),
                ..
            }),
        ) => Accepted {
            fee: &q.fee,
            valid_until: &q.valid_until,
            settlement_seconds: q.settlement_seconds,
            rate: None,
            terms: q.terms.as_deref(),
        },
        (
            OperationKind::Exchange,
            ResultBody::Conversion(ConversionResult {
                outcome: ConversionOutcome::DryRunAccepted(q),
                ..
            }),
        ) => Accepted {
            fee: &q.fee,
            valid_until: &q.valid_until,
            settlement_seconds: q.settlement_seconds,
            rate: Some(&q.rate),
            terms: q.terms.as_deref(),
        },
        _ => return None,
    })
}

/// The price `answer` states for `question`'s tuple, and until when it is valid, as the module's documentation gives:
/// the refresh's, and the quote's for a tuple it prices for one routing (`Run::price_at_quote`).
pub(super) fn price_of(
    catalogue: &rutent_prov::catalogue::Catalogue,
    clock: &dyn Clock,
    question: &Question,
    transaction: &Id,
    answer: &[u8],
) -> Result<(Price, Timestamp), NotRefreshed> {
    let tuple = &question.tuple;
    if ask::transaction_of(answer).as_deref() != Some(transaction.as_str())
        || bind_statement(catalogue, clock, answer).is_err()
    {
        return Err(NotRefreshed::NotAttributed);
    }
    let result: Statement<ResultBody> =
        serde_json::from_slice(answer).map_err(|_| NotRefreshed::NotAttributed)?;
    if result.maker != tuple.provider.as_str() {
        return Err(NotRefreshed::NotAttributed);
    }
    let accepted = accepted(&result.statement, question.kind).ok_or(NotRefreshed::NotAccepted)?;
    let now = clock.now().timestamp().ok_or(NotRefreshed::Unpriceable)?;
    let valid_until = Timestamp::new(accepted.valid_until).ok_or(NotRefreshed::Unpriceable)?;
    let stated_at = Timestamp::new(result.made_at.as_str()).ok_or(NotRefreshed::Unpriceable)?;
    if valid_until.unix_nanos() <= now.unix_nanos() {
        return Err(NotRefreshed::Unpriceable);
    }
    let fee = fee_formula(accepted.terms, accepted.fee, tuple, question.kind)
        .ok_or(NotRefreshed::Unpriceable)?;
    let rate = match accepted.rate {
        Some(rate) => Some(
            serde_json::from_value::<Pricing>(serde_json::json!({ "kind": "fixed", "rate": rate }))
                .map_err(|_| NotRefreshed::Unpriceable)?,
        ),
        None => None,
    };
    Ok((
        Price {
            tuple: tuple.clone(),
            stated_at,
            fee,
            rate,
            settlement_seconds: accepted.settlement_seconds,
            valid_until: Some(valid_until.clone()),
        },
        valid_until,
    ))
}

/// The fee formula of a tuple's answer: the one its signed terms state, where they are its provider's. Without them, a
/// withdrawal's own fee at the amount asked, flat, where it is in the tuple's input asset: a withdrawal is asked at the
/// order's own amount, so its fee there is its price. Any other tuple is asked at its smallest band, where a fee stated
/// flat says nothing of the fee at another amount, so without signed terms it has no formula (the review of #453, M1).
pub(super) fn fee_formula(
    terms: Option<&Statement<TupleTerms>>,
    fee: &Fee,
    tuple: &TupleKey,
    kind: OperationKind,
) -> Option<FeeFormula> {
    match terms {
        Some(terms) if terms.maker == tuple.provider.as_str() => {
            serde_json::from_value(serde_json::to_value(&terms.statement.fee).ok()?).ok()
        }
        _ if kind == OperationKind::Withdrawal && fee.asset == tuple.from.asset.id => {
            serde_json::from_value(serde_json::json!({
                "flat": fee.amount,
                "proportional": { "numerator": "0", "denominator": "1" },
            }))
            .ok()
        }
        _ => None,
    }
}
