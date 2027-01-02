//! The prices Core quotes from (`T-030-16`, part 3): each granted tuple whose dry run needs neither a session nor an
//! input asked its provider's signed dry run in the operator's name, about its own transaction and no order, and priced
//! only from an answer its provider's key binds, until the earlier of the answer's validity and the deployment's window.

mod rounds_support;
mod snapshot_support;

use rounds_support::*;
use rutent_contracts::core_internal::{About, Entry};
use rutent_contracts::router_api::Timestamp;
use rutent_core_orch::rounds::Parts;
use rutent_core_orch::rounds::prices::{self, NotRefreshed, PriceBook, Refreshed};
use rutent_core_orch::snapshot::Clock;
use snapshot_support::*;

/// A day: longer than the simulated providers' hour of validity.
const DAY: u64 = 86_400;

/// The reserve fixture, its deposit's terms requiring no input.
fn env() -> Env {
    Env::new(
        catalogue_with(&[(RESERVE, "acme")], 100_000, |ad| {
            for tuple in &mut ad.offers.reserve.as_mut().unwrap().tuples {
                tuple.terms.required_inputs.clear();
            }
        }),
        false,
        100,
    )
}

/// The simulated providers, the reserve's deposit stating its terms with every answer: a flat fee of nothing, as the
/// sim's deposits charge unless a test sets another (a tuple asked at its smallest band is priced from signed terms alone).
fn with_terms(env: &mut Env) -> Sim {
    let mut sim = env.sim();
    sim.terms.insert(
        RESERVE.into(),
        signed_terms(&deposit_tuple(RESERVE), "0", "0", "1"),
    );
    sim
}

fn refresh(env: &mut Env, sim: &mut Sim, book: &mut PriceBook) -> Vec<Refreshed> {
    let mut parts = Parts {
        catalogue: &mut env.catalogue,
        clock: &*env.clock,
        exposures: &env.exposures,
        releases: &env.releases,
        log: &mut env.log,
        evidence: &mut env.evidence,
        charges: &mut env.bound,
        persons: &mut env.people,
        providers: sim,
        operator_key: &mut env.key,
        fresh: &mut *env.ids,
        issued: &mut env.issued,
    };
    prices::refresh(&mut parts, &operator(), &no_ceilings(), book)
}

fn now(env: &Env) -> Timestamp {
    env.clock.now().timestamp().unwrap()
}

/// The deposit tuple's refresh, the one tuple asked.
fn the_deposit(refreshed: &[Refreshed]) -> &Refreshed {
    assert_eq!(refreshed.len(), 1, "the deposit alone: {refreshed:?}");
    assert_eq!(refreshed[0].tuple, deposit_tuple(RESERVE));
    &refreshed[0]
}

/// A granted tuple is priced from its provider's own signed dry run: its fee, its settlement time. The withdrawal, whose
/// dry run needs the holder's session, is never asked. The question and the answer are each appended about their own
/// transaction alone, no order, before Core quotes from the answer.
// verifies: REQ-QTE-1, REQ-QTE-3
#[test]
fn granted_tuple_is_priced_from_its_providers_signed_dry_run() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    sim.deposit_fees.insert(RESERVE.into(), 7);
    // Its signed terms state the formula, a flat fee of 7: a deposit is asked at its smallest band, so only the terms
    // say what it charges at another amount.
    sim.terms.insert(
        RESERVE.into(),
        signed_terms(&deposit_tuple(RESERVE), "7", "0", "1"),
    );
    // Asked at its smallest band, one unit: reporting gross, its fee is within what it gives out.
    sim.gross.insert(RESERVE.into());
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert!(the_deposit(&refreshed).outcome.is_ok(), "{refreshed:?}");
    assert!(
        sim.asked(RESERVE).iter().all(|op| op["kind"] == "deposit"),
        "no withdrawal asked"
    );
    let prices = book.current(&now(&env));
    assert_eq!(prices.len(), 1);
    assert_eq!(prices[0].tuple, deposit_tuple(RESERVE));
    assert_eq!(prices[0].fee.flat.as_str(), "7");
    assert_eq!(prices[0].settlement_seconds.get(), 60);
    let abouts: Vec<&About> = env
        .log
        .entries
        .iter()
        .filter_map(|e| match e {
            Entry::Stated(s) => s.about.as_ref(),
            Entry::Verified(_) => None,
        })
        .collect();
    assert_eq!(abouts.len(), 2, "the question, then its answer");
    assert!(
        abouts
            .iter()
            .all(|a| a.order.is_none() && a.transaction.is_some())
    );
    assert_eq!(abouts[0].transaction, abouts[1].transaction);
}

/// A provider charging in proportion to the amount is priced from the formula its signed terms state, not from the fee
/// it quoted at the smallest band, which would be that fee, flat, for every amount in the band.
// verifies: REQ-QTE-1, REQ-QTE-3
#[test]
fn proportional_fee_is_priced_from_the_signed_terms() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    sim.deposit_fees.insert(RESERVE.into(), 1);
    sim.terms.insert(
        RESERVE.into(),
        signed_terms(&deposit_tuple(RESERVE), "0", "1", "100"),
    );
    sim.gross.insert(RESERVE.into());
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert!(the_deposit(&refreshed).outcome.is_ok(), "{refreshed:?}");
    let prices = book.current(&now(&env));
    assert_eq!(prices.len(), 1);
    assert_eq!(prices[0].fee.flat.as_str(), "0");
    assert_eq!(
        serde_json::to_value(&prices[0].fee).unwrap()["proportional"],
        serde_json::json!({ "numerator": "1", "denominator": "100" })
    );
}

/// An answer with no signed terms prices a tuple asked at its smallest band from nothing: its fee at that amount, taken
/// flat, would be the band minimum's fee for every amount (the review of #453, M1).
// verifies: REQ-QTE-1, REQ-QTE-3
#[test]
fn tuple_asked_at_its_smallest_band_with_no_signed_terms_is_quoted_from_nothing() {
    let mut env = env();
    let mut sim = env.sim();
    sim.deposit_fees.insert(RESERVE.into(), 1);
    sim.gross.insert(RESERVE.into());
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert_eq!(
        the_deposit(&refreshed).outcome,
        Err(NotRefreshed::Unpriceable)
    );
    assert!(book.current(&now(&env)).is_empty());
}

/// A tuple whose provider answers nothing is quoted from nothing.
// verifies: REQ-QTE-1
#[test]
fn tuple_with_no_valid_dry_run_answer_is_quoted_from_nothing() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    sim.silent.insert(RESERVE.into());
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert_eq!(the_deposit(&refreshed).outcome, Err(NotRefreshed::Silent));
    assert!(book.current(&now(&env)).is_empty());
}

/// An answer signed with a key the provider's advertisement doesn't list is kept as the log records it, and prices
/// nothing.
// verifies: REQ-QTE-1, REQ-AUD-2
#[test]
fn dry_run_answer_the_log_cant_attribute_to_its_provider_is_not_quoted_from() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    sim.wrong_key.insert(RESERVE.into());
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert_eq!(
        the_deposit(&refreshed).outcome,
        Err(NotRefreshed::NotAttributed)
    );
    assert!(book.current(&now(&env)).is_empty());
    let stated = env
        .log
        .entries
        .iter()
        .filter(|e| matches!(e, Entry::Stated(_)))
        .count();
    assert_eq!(stated, 2, "the answer is kept all the same");
}

/// An answer another granted provider made and signed, with a key the log binds to it, prices nothing for a tuple it
/// isn't the provider of: the log keeps it as that provider's, and the tuple asked is quoted from nothing.
// verifies: REQ-QTE-1, REQ-AUD-2
#[test]
fn dry_run_answer_signed_by_another_granted_provider_is_not_quoted_from() {
    let mut env = Env::new(
        catalogue_with(&[(RESERVE, "acme"), (SIBLING, "acme")], 100_000, |ad| {
            for tuple in &mut ad.offers.reserve.as_mut().unwrap().tuples {
                tuple.terms.required_inputs.clear();
            }
        }),
        false,
        100,
    );
    let mut sim = with_terms(&mut env);
    sim.terms.insert(
        SIBLING.into(),
        signed_terms(&deposit_tuple(SIBLING), "0", "0", "1"),
    );
    sim.answer_as.insert(RESERVE.into(), SIBLING.into());
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    let of = |provider: &str| {
        refreshed
            .iter()
            .find(|r| r.tuple == deposit_tuple(provider))
            .unwrap_or_else(|| panic!("{provider} asked: {refreshed:?}"))
    };
    assert_eq!(of(RESERVE).outcome, Err(NotRefreshed::NotAttributed));
    assert!(of(SIBLING).outcome.is_ok(), "{refreshed:?}");
    let prices = book.current(&now(&env));
    assert_eq!(prices.len(), 1, "the sibling's own tuple alone: {prices:?}");
    assert_eq!(prices[0].tuple, deposit_tuple(SIBLING));
}

/// An answer its provider signed about another of its transactions, the one it was asked before, prices nothing: an
/// answer prices only the question it answers. The tuple keeps the price its own earlier answer set.
// verifies: REQ-QTE-1, REQ-AUD-2
#[test]
fn dry_run_answer_about_another_transaction_of_its_provider_is_not_quoted_from() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    sim.deposit_fees.insert(RESERVE.into(), 7);
    sim.gross.insert(RESERVE.into());
    let mut book = PriceBook::new(DAY);
    assert!(
        the_deposit(&refresh(&mut env, &mut sim, &mut book))
            .outcome
            .is_ok()
    );
    let first = book.current(&now(&env));
    // Answered now about the first refresh's transaction, at another fee.
    sim.stale_transaction.insert(RESERVE.into());
    sim.deposit_fees.insert(RESERVE.into(), 9);
    env.clock.set(START + 600);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert_eq!(
        the_deposit(&refreshed).outcome,
        Err(NotRefreshed::NotAttributed)
    );
    assert_eq!(
        book.current(&now(&env)),
        first,
        "the first answer's price stands"
    );
}

/// A tuple whose dry run then fails keeps its last price until that price's answer lapses, then is quoted from nothing.
// verifies: REQ-QTE-1
#[test]
fn tuple_whose_dry_run_fails_is_quoted_from_its_last_valid_answer_and_then_from_nothing() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    let mut book = PriceBook::new(DAY);
    assert!(
        the_deposit(&refresh(&mut env, &mut sim, &mut book))
            .outcome
            .is_ok()
    );
    let first = book.current(&now(&env));
    sim.refuse.insert(RESERVE.into());
    env.clock.set(START + 600);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert_eq!(
        the_deposit(&refreshed).outcome,
        Err(NotRefreshed::NotAccepted)
    );
    assert_eq!(
        book.current(&now(&env)),
        first,
        "its last valid price stands"
    );
    // The simulated answer is valid for an hour from when it was made.
    env.clock.set(START + 3_601);
    assert!(book.current(&now(&env)).is_empty(), "then nothing");
}

/// A price lapses at the deployment's window where that comes before its answer's own validity.
// verifies: REQ-QTE-1
#[test]
fn price_lapses_at_the_validity_window_before_its_answers_validity() {
    let mut env = env();
    let mut sim = with_terms(&mut env);
    let mut book = PriceBook::new(600);
    assert!(
        the_deposit(&refresh(&mut env, &mut sim, &mut book))
            .outcome
            .is_ok()
    );
    env.clock.set(START + 599);
    assert_eq!(book.current(&now(&env)).len(), 1);
    env.clock.set(START + 601);
    assert!(book.current(&now(&env)).is_empty());
}

/// A tuple whose terms require inputs isn't refreshed (the engineer's ruling item 12(2)): a standing dry run carries no
/// order's inputs, so the refresh asks nothing of it, and it is priced only at the quote, with an order's own.
// verifies: REQ-QTE-1
#[test]
fn tuple_whose_terms_require_inputs_isnt_refreshed() {
    let mut env = Env::new(catalogue(&[(RESERVE, "acme")], 100_000), false, 100);
    let mut sim = with_terms(&mut env);
    let mut book = PriceBook::new(DAY);
    let refreshed = refresh(&mut env, &mut sim, &mut book);
    assert!(refreshed.is_empty(), "{refreshed:?}");
    assert!(sim.asked(RESERVE).is_empty(), "nothing asked");
    assert!(book.current(&now(&env)).is_empty());
}
