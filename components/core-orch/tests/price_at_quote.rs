//! A tuple whose dry run takes neither a session nor an input, priced at the quote when no price of it is in force
//! (`T-030-16`; the engineer's ruling of 2026-12-13, items 8 and 12(2) carried to every sessionless tuple). The price
//! refresh runs on Core's first tick and then once per cadence, while a provider's quote holds for minutes, so a ramp,
//! a reserve's deposit or an exchange is priced only for part of each cadence, and not at all for a release that
//! joins between two refreshes. Before the shortlist, a routing asks each such tuple of the snapshot that has no price
//! in force, at its smallest band, as the other at-quote questions are asked, and prices the routing from the answer.

mod rounds_support;
mod snapshot_support;

use rounds_support::*;
use rutent_core_orch::rounds::prices::{self, PriceBook};
use rutent_core_orch::rounds::{History, NotOffered, Offer, Parts, Routed};
use rutent_core_orch::snapshot::Clock;
use snapshot_support::*;

/// A routing's inputs where every tuple but the last ramp has a price in force, in an environment of the ramp
/// catalogue, and the simulated providers: each ramp reporting gross, the last one stating its signed terms.
fn world() -> (Env, Sim, Inputs) {
    let env = Env::new(ramp_catalogue(), true, 100);
    let mut inputs = polygon_to_base_inputs();
    inputs.prices.retain(|price| price.tuple != ramp_tuple());
    let mut sim = env.sim();
    sim.gross.extend([RAMP_A, RAMP_B, RAMP_C].map(String::from));
    sim.terms
        .insert(RAMP_C.into(), signed_terms(&ramp_tuple(), "0", "0", "1"));
    (env, sim, inputs)
}

fn run(env: &mut Env, sim: &mut Sim, inputs: &Inputs) -> Routed {
    env.route(sim, inputs.routing(), &mut History::new())
        .expect("the routing runs")
}

fn offered(routed: &Routed) -> bool {
    matches!(routed.offer, Offer::Offered { .. })
}

/// The questions `sim` received at each tuple's smallest band: the ones Core asks to price a tuple, before a shortlist.
fn pricing_questions(sim: &Sim, from: usize) -> Vec<&str> {
    sim.received[from..]
        .iter()
        .filter(|(_, op)| op["amount"] == "1")
        .map(|(provider, _)| provider.as_str())
        .collect()
}

/// An order whose route needs a ramp that no price of is in force (a release admitted after the last refresh) is
/// routed: the ramp is asked at its smallest band before the shortlist and priced for this routing, then asked again
/// after it, as every shortlisted tuple is. The tuples that have a price are not asked to price. Before the quote
/// asked it, the router cut the ramp for want of a price and no route was offered.
// verifies: REQ-QTE-1, REQ-OPS-1
#[test]
fn a_ramp_with_no_price_in_force_is_priced_at_the_quote_and_the_order_routed() {
    let (mut env, mut sim, inputs) = world();
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    // The reserve's own deposit, which no price covers either, is asked to price too: no route needs it, and it is
    // not what is under test. The ramps that have a price are not asked.
    let priced = pricing_questions(&sim, 0);
    assert!(priced.contains(&RAMP_C), "the unpriced ramp: {priced:?}");
    for provider in [RAMP_A, RAMP_B, BASE_RESERVE] {
        assert!(!priced.contains(&provider), "{provider}: {priced:?}");
    }
    let asked = sim.asked(RAMP_C);
    assert_eq!(asked.len(), 2, "priced, then asked after the shortlist");
    assert_eq!(asked[0]["amount"], "1");
    assert_ne!(
        asked[0]["transaction"], asked[1]["transaction"],
        "each its own transaction"
    );
}

/// A price that lapsed is no price in force: the refresh prices every tuple, the deployment's window passes, and the
/// routing then asks each at the quote and is offered a route. Before, it found no price for any and was offered none.
// verifies: REQ-QTE-1
#[test]
fn a_price_that_lapsed_is_asked_again_at_the_quote() {
    let (mut env, mut sim, mut inputs) = world();
    let wanted = [RAMP_A, RAMP_B, RAMP_C, BASE_RESERVE];
    for price in polygon_to_base_inputs().prices {
        let provider = price.tuple.provider.as_str().to_owned();
        if wanted.contains(&provider.as_str()) {
            sim.terms
                .insert(provider, signed_terms(&price.tuple, "0", "0", "1"));
        }
    }
    sim.gross.insert(BASE_RESERVE.into());
    let mut book = PriceBook::new(10);
    {
        let mut parts = Parts {
            catalogue: &mut env.catalogue,
            clock: &*env.clock,
            exposures: &env.exposures,
            releases: &env.releases,
            log: &mut env.log,
            evidence: &mut env.evidence,
            charges: &mut env.bound,
            persons: &mut env.people,
            providers: &mut sim,
            operator_key: &mut env.key,
            fresh: &mut *env.ids,
            issued: &mut env.issued,
        };
        prices::refresh(&mut parts, &operator(), &no_ceilings(), &mut book);
    }
    let now = |env: &Env| env.clock.now().timestamp().unwrap();
    assert!(
        !book.current(&now(&env)).is_empty(),
        "priced by the refresh"
    );
    env.clock.set(START + 30);
    inputs.prices = book.current(&now(&env));
    assert!(inputs.prices.is_empty(), "every price lapsed");
    let before = sim.received.len();
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    let priced = pricing_questions(&sim, before);
    for provider in [RAMP_A, RAMP_B, RAMP_C] {
        assert!(priced.contains(&provider), "{provider} asked: {priced:?}");
    }
}

/// A tuple that has a price in force is not asked to price: the common case adds no question. Every tuple of the route
/// is priced here, and none is asked at its smallest band (the reserve's unused deposit, with no price, is).
// verifies: REQ-QTE-1, REQ-OPS-1
#[test]
fn a_ramp_with_a_price_in_force_is_not_asked_again_at_the_quote() {
    let (mut env, mut sim, _) = world();
    let inputs = polygon_to_base_inputs();
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    let priced = pricing_questions(&sim, 0);
    for provider in [RAMP_A, RAMP_B, RAMP_C, BASE_RESERVE] {
        assert!(!priced.contains(&provider), "{provider}: {priced:?}");
    }
    assert_eq!(
        sim.asked(RAMP_C).len(),
        1,
        "asked once, after the shortlist"
    );
}

/// A refused answer, or one already lapsed when it arrives, prices nothing: the ramp stays unpriced, the router cuts it
/// as before and no route is offered, with the ramp asked the one time and never after a shortlist it isn't on. Before
/// the quote asked it, it was asked no time.
// verifies: REQ-QTE-1
#[test]
fn a_refused_or_lapsed_answer_at_the_quote_leaves_the_ramp_unpriced() {
    for why in ["refused", "lapsed"] {
        let (mut env, mut sim, inputs) = world();
        match why {
            "refused" => sim.refuse.insert(RAMP_C.into()),
            _ => sim.expired.insert(RAMP_C.into()),
        };
        let routed = run(&mut env, &mut sim, &inputs);
        assert!(
            matches!(routed.offer, Offer::NotOffered(NotOffered::NoRoute)),
            "{why}: {:?}",
            routed.offer
        );
        assert_eq!(sim.asked(RAMP_C).len(), 1, "{why}: asked at the quote");
    }
}
