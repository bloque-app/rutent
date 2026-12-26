//! A tuple whose terms require inputs, priced at the quote (`T-030-16`, the engineer's ruling item 12(2), item 8
//! generalised). A standing dry run carries no order's inputs, so the price refresh asks no such tuple, and the router
//! cuts an operation with no price (`no_price`). Before the shortlist, Core asks each such tuple its dry run with the
//! order's own inputs, where the order holds every one its terms require, and prices it for that routing alone.

mod intake_support;
mod rounds_support;
mod snapshot_support;

use std::collections::BTreeMap;

use intake_support::*;
use rounds_support::{Sim, customer, signed_terms};
use rutent_contracts::core_internal::OrderRefusalClass;
use rutent_contracts::module_interface::Digest;
use rutent_core_orch::intake::{OrderRequest, Status, Told};
use serde_json::Value;
use snapshot_support::{RESERVE, catalogue_with, deposit_tuple};

/// An input the reserve's deposit terms require here beside the beneficiary's address, which intake sets from the
/// order's destination: one only the order itself can carry.
const MEMO: &str = "memo";

/// An environment whose reserve's deposit also requires [`MEMO`], with no standing price: the withdrawal needs the
/// holder's session, and the deposit an order's inputs, so the core host's price refresh prices neither.
fn unpriced() -> Env {
    let mut env = Env::of(catalogue_with(&[(RESERVE, "acme")], 100_000, |ad| {
        for tuple in &mut ad.offers.reserve.as_mut().unwrap().tuples {
            if !tuple.terms.required_inputs.is_empty() {
                tuple.terms.required_inputs.push(MEMO.to_owned());
            }
        }
    }));
    env.prices.clear();
    env
}

/// The simulated providers, the reserve's deposit stating its terms: a tuple asked at its smallest band is priced from
/// signed terms alone (the review of #453, M1).
fn with_terms(env: &mut Env) -> Sim {
    let mut sim = env.sim();
    sim.terms.insert(
        RESERVE.into(),
        signed_terms(&deposit_tuple(RESERVE), "0", "0", "1"),
    );
    sim
}

/// A request under `request` carrying the memo.
fn with_memo(request: &str) -> OrderRequest {
    let mut order = order_request(request, customer());
    order.inputs = BTreeMap::from([(MEMO.to_owned(), "invoice-7".to_owned())]);
    order
}

/// The deposits `sim` was asked: each one's transaction and the memo it carried.
fn deposits(sim: &Sim) -> Vec<(String, Option<String>)> {
    sim.asked(RESERVE)
        .into_iter()
        .filter(|op| op["kind"] == "deposit")
        .map(|op: &Value| {
            (
                op["transaction"].as_str().unwrap().to_owned(),
                op["inputs"][MEMO].as_str().map(str::to_owned),
            )
        })
        .collect()
}

/// A route through a tuple needing the order's inputs is quoted: the tuple is priced from its dry run asked with the
/// order's own inputs before the shortlist, and asked again after it, as every shortlisted tuple is. A second order is
/// asked again under its own transactions: no price stands between them.
// verifies: REQ-QTE-1
#[test]
fn tuple_needing_the_orders_inputs_is_priced_with_them_and_the_route_quoted() {
    let mut env = unpriced();
    let mut sim = with_terms(&mut env);
    env.quoted(&mut sim, &with_memo("client-req-1"));
    let asked = deposits(&sim);
    assert_eq!(asked.len(), 2, "priced, then confirmed: {asked:?}");
    assert!(
        asked
            .iter()
            .all(|(_, memo)| memo.as_deref() == Some("invoice-7")),
        "with the order's own inputs: {asked:?}"
    );
    assert_ne!(asked[0].0, asked[1].0, "each under its own transaction");
    assert!(env.prices.is_empty(), "no price stands for the deposit");
    env.quoted(&mut sim, &with_memo("client-req-2"));
    let asked = deposits(&sim);
    assert_eq!(
        asked.len(),
        4,
        "asked again for the second order: {asked:?}"
    );
    let mut transactions: Vec<&str> = asked.iter().map(|(t, _)| t.as_str()).collect();
    transactions.sort_unstable();
    transactions.dedup();
    assert_eq!(transactions.len(), 4, "each under its own transaction");
    if let Err((place, why)) = env.admitted() {
        panic!("the log refuses entry {place}: {why}");
    }
}

/// A tuple whose required inputs the order doesn't hold isn't asked, and stays unpriced: the router cuts the route as
/// it cuts any operation with no price, and the order isn't quoted.
// verifies: REQ-QTE-1
#[test]
fn tuple_whose_inputs_the_order_lacks_stays_unpriced() {
    let mut env = unpriced();
    let mut sim = env.sim();
    let order = order_of(
        &env.open(&mut sim, &order_request("client-req-1", customer()))
            .unwrap(),
    );
    let told = env.quote(&mut sim, &order).unwrap();
    let Told::Exists { status, .. } = &told else {
        panic!("refused: {told:?}");
    };
    assert!(
        matches!(
            status,
            Status::CantProceed {
                class: OrderRefusalClass::NoRouteRightNow | OrderRefusalClass::NoRouteForAmount
            }
        ),
        "{told:?}"
    );
    assert!(deposits(&sim).is_empty(), "the deposit never asked");
}

/// The statements the evidence store keeps, read back as a Core that reopens reads them.
struct Kept(Vec<Vec<u8>>);

impl rutent_core_orch::segments::Reopening for Kept {
    fn record(
        &self,
        _: &rutent_contracts::router_api::Id,
    ) -> Option<rutent_contracts::router_api::DecisionRecord> {
        None
    }

    fn kept(&mut self, commitment: &Digest) -> Option<Vec<u8>> {
        self.0
            .iter()
            .enumerate()
            .find(|(place, bytes)| &intake_support::commitment(*place, bytes) == commitment)
            .map(|(_, bytes)| bytes.clone())
    }
}

/// Accepting a quote asks no provider anything and takes no price from anywhere: the quote shown is redeemed by its
/// digest, and what priced the route at the quote (an answer to the order's own question) was never kept, so there is
/// nothing for the acceptance to take it from, and nothing to re-price.
// verifies: REQ-QTE-1, REQ-ORD-10
#[test]
fn accepting_a_quote_priced_at_the_quote_asks_no_provider_and_takes_no_price() {
    let mut env = unpriced();
    let mut sim = with_terms(&mut env);
    let (order, digest) = env.quoted(&mut sim, &with_memo("client-req-1"));
    let asked = sim.received.len();
    let told = env.accept(&mut sim, &order, &customer(), &digest).unwrap();
    assert!(
        matches!(told_status(&told), Status::Accepted { .. }),
        "{told:?}"
    );
    assert_eq!(
        sim.received.len(),
        asked,
        "no provider asked at the acceptance"
    );
    assert!(env.prices.is_empty(), "no price stands for the deposit");
    if let Err((place, why)) = env.admitted() {
        panic!("the log refuses entry {place}: {why}");
    }
}

/// A Core that reopens from its log holds no price a quote was priced from: the order is quoted again, and the deposit is
/// asked again at the quote, then after the shortlist, as for any order. Nothing the reopened Core quotes from was read
/// out of a book or the log.
// verifies: REQ-QTE-1, NFR-6
#[test]
fn an_order_reopened_from_the_log_is_priced_at_the_quote_again() {
    let mut env = unpriced();
    let mut sim = with_terms(&mut env);
    let (order, _) = env.quoted(&mut sim, &with_memo("client-req-1"));
    assert_eq!(
        deposits(&sim).len(),
        2,
        "priced, then asked after the shortlist"
    );
    let statements = env.store.borrow().kept.clone();
    env.intake = rutent_core_orch::intake::Intake::reopened(&env.history(), &mut Kept(statements));
    let told = env.quote(&mut sim, &order).unwrap();
    assert!(
        matches!(told_status(&told), Status::Quoted { .. }),
        "{told:?}"
    );
    assert_eq!(
        deposits(&sim).len(),
        4,
        "asked again at the quote and after it"
    );
    assert!(env.prices.is_empty());
}

fn told_status(told: &Told) -> &Status {
    let Told::Exists { status, .. } = told else {
        panic!("not an order: {told:?}");
    };
    status
}
