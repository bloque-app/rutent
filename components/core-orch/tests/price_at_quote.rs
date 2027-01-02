//! A tuple whose dry run takes neither a session nor an input, priced at the quote when no price of it is in force
//! (`T-030-16`; the engineer's ruling of 2026-12-13, items 8 and 12(2) carried to every sessionless tuple). The price
//! refresh runs on Core's first tick and then once per cadence, while a provider's quote holds for minutes, so a ramp,
//! a reserve's deposit or an exchange is priced only for part of each cadence, and not at all for a release that
//! joins between two refreshes. Before the shortlist, a routing asks each such tuple of the snapshot that has no price
//! in force, at its smallest band, as the other at-quote questions are asked, and prices the routing from the answer.

mod rounds_support;
mod snapshot_support;

use std::num::NonZeroU8;

use rounds_support::*;
use rutent_contracts::router_api::{Distinct, Timestamp};
use rutent_core_orch::rounds::prices::{self, PriceBook};
use rutent_core_orch::rounds::{History, NotOffered, Offer, Parts, Routed};
use rutent_core_orch::snapshot::Clock;
use rutent_prov::catalogue::{Category, Instant};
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

/// `env` over `catalogue`, set up as [`Env::new`] sets up a catalogue it takes.
fn use_catalogue(env: &mut Env, mut catalogue: rutent_prov::catalogue::Catalogue) {
    catalogue.set_check_bound(rutent_prov::catalogue::CheckBound {
        max_counted: 10,
        window_secs: 86_400,
    });
    catalogue.set_answer_within(60);
    catalogue.open_session(SESSION, "acct-1", Instant(50_000));
    env.catalogue = catalogue;
}

fn run(env: &mut Env, sim: &mut Sim, inputs: &Inputs) -> Routed {
    env.route(sim, inputs.routing(), &mut History::new())
        .expect("the routing runs")
}

fn offered(routed: &Routed) -> bool {
    matches!(routed.offer, Offer::Offered { .. })
}

/// The providers Core asked before the shortlist, to price a tuple for the routing: the questions the routing marks as
/// pricing ones, by their kind and not by anything about what they ask.
fn pricing_questions(routed: &Routed) -> Vec<&str> {
    routed
        .sent
        .iter()
        .filter(|sent| sent.pricing)
        .map(|sent| sent.provider.as_str())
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
    let priced = pricing_questions(&routed);
    assert!(priced.contains(&RAMP_C), "the unpriced ramp: {priced:?}");
    for provider in [RAMP_A, RAMP_B, BASE_RESERVE] {
        assert!(!priced.contains(&provider), "{provider}: {priced:?}");
    }
    let asked = sim.asked(RAMP_C);
    assert_eq!(asked.len(), 2, "priced, then asked after the shortlist");
    assert_eq!(asked[0]["amount"], "1", "at its smallest band");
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
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    let priced = pricing_questions(&routed);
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
    let priced = pricing_questions(&routed);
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

// Round 2 of the review (M1, M2, L1, L2, T1 to T4) ---------------------------------------------------------------

/// A tuple that no path of the routing's hops runs through, from the request's origin to its destination, is not asked
/// to price: a deployment's other ramps are no part of this order's quote. The ramp the route needs is asked.
// verifies: REQ-QTE-1, REQ-OPS-1
#[test]
fn a_tuple_on_no_path_from_the_origin_to_the_destination_is_not_asked() {
    let mut ads = ramp_ads();
    ads.push((ramp_ad("bridge-isle", "isle-a", "isle-b"), Category::Ramp));
    let nodes = ["polygon", "mid", "base", "isle-a", "isle-b"];
    let (mut env, mut sim, inputs) = world();
    use_catalogue(&mut env, ramp_catalogue_of(&nodes, &ads));
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    let priced = pricing_questions(&routed);
    assert!(priced.contains(&RAMP_C), "{priced:?}");
    assert!(!priced.contains(&"bridge-isle"), "{priced:?}");
    assert!(sim.asked("bridge-isle").is_empty());
}

/// A tuple whose path would need more segments than the routing's bound allows is not asked: the router's search goes no
/// further, so no route could use it. With the bound below the route's own length nothing is offered, and the ramp the
/// route would have needed is asked no more than the others.
// verifies: REQ-QTE-1, REQ-OPS-1
#[test]
fn a_tuple_beyond_the_hop_bound_is_not_asked() {
    let (mut env, mut sim, mut inputs) = world();
    inputs.bounds.max_hops = NonZeroU8::new(3).unwrap();
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(!offered(&routed), "{:?}", routed.offer);
    assert!(sim.asked(RAMP_C).is_empty(), "beyond the bound");
}

/// A price that carries its own end and has passed it is no price in force, whatever the caller passed: the ramp is asked
/// at the quote as if it had none, and the lapsed price prices nothing. Before, a price in the list was taken as in force.
// verifies: REQ-QTE-1
#[test]
fn a_price_past_its_own_validity_is_asked_again_at_the_quote() {
    let (mut env, mut sim, mut inputs) = world();
    let mut lapsed = priced(ramp_tuple(), 0);
    lapsed.valid_until = Some(Timestamp::new(Instant(START).rfc3339().unwrap()).unwrap());
    inputs.prices.push(lapsed);
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    assert!(
        pricing_questions(&routed).contains(&RAMP_C),
        "{:?}",
        pricing_questions(&routed)
    );
}

/// A price that carries an end still to come is in force: not asked. (It prices from the list, as it did.)
// verifies: REQ-QTE-1
#[test]
fn a_price_still_within_its_own_validity_is_not_asked() {
    let (mut env, mut sim, mut inputs) = world();
    let mut standing = priced(ramp_tuple(), 0);
    standing.valid_until = Some(Timestamp::new(Instant(START + 3_600).rfc3339().unwrap()).unwrap());
    inputs.prices.push(standing);
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(offered(&routed), "{:?}", routed.offer);
    assert!(
        !pricing_questions(&routed).contains(&RAMP_C),
        "{:?}",
        pricing_questions(&routed)
    );
}

/// An answer that isn't the tuple's own prices nothing, and the routing fails closed: made by another provider, about a
/// transaction Core didn't ask under, not signed at all, signed with a key the maker doesn't list, not an answer at
/// all, or no answer. In each the ramp is asked the one time, at the quote, and no route is offered.
// verifies: REQ-QTE-1, REQ-AUD-2
#[test]
fn an_answer_that_is_not_the_tuples_own_leaves_it_unpriced() {
    for why in [
        "another maker",
        "another transaction",
        "unsigned",
        "a key it doesn't list",
        "malformed",
        "silent",
    ] {
        let (mut env, mut sim, inputs) = world();
        match why {
            "another maker" => {
                sim.answer_as.insert(RAMP_C.into(), RAMP_A.into());
            }
            "another transaction" => {
                sim.other_transaction.insert(RAMP_C.into());
            }
            "unsigned" => {
                sim.unsigned.insert(RAMP_C.into());
            }
            "a key it doesn't list" => {
                sim.wrong_key.insert(RAMP_C.into());
            }
            "malformed" => {
                sim.relay.insert(RAMP_C.into(), b"not an answer".to_vec());
            }
            _ => {
                sim.silent.insert(RAMP_C.into());
            }
        }
        let routed = run(&mut env, &mut sim, &inputs);
        assert!(
            matches!(routed.offer, Offer::NotOffered(NotOffered::NoRoute)),
            "{why}: {:?}",
            routed.offer
        );
        assert_eq!(
            sim.asked(RAMP_C).len(),
            1,
            "{why}: asked at the quote, once"
        );
        assert!(pricing_questions(&routed).contains(&RAMP_C), "{why}");
    }
}

/// A silent module is asked once and the quote goes on: Core waits for no answer more than the one the platform gives
/// it its deadline for (`OPERATION_DEADLINE`, which stops a module that doesn't answer), and asks it nothing else in the
/// routing. The other tuples are asked as before and the order is told no route.
// verifies: REQ-QTE-1, REQ-OPS-1
#[test]
fn a_silent_module_costs_the_quote_one_question_and_no_more() {
    let (mut env, mut sim, inputs) = world();
    sim.silent.insert(RAMP_C.into());
    let routed = run(&mut env, &mut sim, &inputs);
    assert_eq!(sim.asked(RAMP_C).len(), 1);
    assert!(matches!(
        routed.offer,
        Offer::NotOffered(NotOffered::NoRoute)
    ));
    assert_eq!(
        routed
            .sent
            .iter()
            .filter(|sent| sent.provider.as_str() == RAMP_C)
            .count(),
        1,
        "Core sent it one question"
    );
}

/// A tuple whose terms require an input the order doesn't hold is not asked, and neither is one the bounds exclude.
// verifies: REQ-QTE-1
#[test]
fn a_tuple_the_order_cant_use_is_not_asked() {
    // Its terms require an input the order doesn't hold.
    let mut ads = ramp_ads();
    for (ad, _) in &mut ads {
        if ad.provider == RAMP_C {
            for tuple in &mut ad.offers.ramp.as_mut().unwrap().tuples {
                tuple.terms.required_inputs.push("memo".to_owned());
            }
        }
    }
    let (mut env, mut sim, inputs) = world();
    use_catalogue(
        &mut env,
        ramp_catalogue_of(&["polygon", "mid", "base"], &ads),
    );
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(!offered(&routed), "{:?}", routed.offer);
    assert!(sim.asked(RAMP_C).is_empty(), "inputs it doesn't hold");

    // The bounds exclude it.
    let (mut env, mut sim, mut inputs) = world();
    inputs.bounds.excluded_tuples = Distinct::new(vec![ramp_tuple()]).unwrap();
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(!offered(&routed), "{:?}", routed.offer);
    assert!(sim.asked(RAMP_C).is_empty(), "excluded");
}

/// The widened set counts against the caller's bound: with a bound its questions pass, nothing is asked and the order
/// is told so, as it is for a withdrawal.
// verifies: REQ-OPS-1
#[test]
fn the_widened_set_counts_against_the_callers_bound() {
    let (mut env, mut sim, inputs) = world();
    // Only the ramp is asked at the quote, so a bound of nothing passes it.
    env.bound = Bound::of(0);
    let routed = run(&mut env, &mut sim, &inputs);
    assert!(
        matches!(
            routed.offer,
            Offer::NotOffered(NotOffered::OverBound { .. })
        ),
        "{:?}",
        routed.offer
    );
    assert!(sim.received.is_empty(), "nothing was asked");
}

/// A price in force is kept apart from the amount the order asks: the ramp's price holds for it whatever amount the
/// request moves, so it is asked at no amount at the quote.
// verifies: REQ-QTE-1
#[test]
fn a_price_in_force_holds_for_any_amount_of_the_request() {
    for amount in ["1", "1000", "999999"] {
        let (mut env, mut sim, mut inputs) = world();
        inputs.prices.push(priced(ramp_tuple(), 0));
        inputs.request.amount = serde_json::from_value(serde_json::json!(amount)).unwrap();
        let routed = run(&mut env, &mut sim, &inputs);
        assert!(
            !pricing_questions(&routed).contains(&RAMP_C),
            "{amount}: {:?}",
            pricing_questions(&routed)
        );
    }
}
