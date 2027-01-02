//! A reserve's withdrawal priced at the quote (`T-030-16`, the engineer's ruling item 8). A withdrawal's dry run needs
//! the holder's session, so Core holds no standing price for one, and the router cuts an operation with no price
//! (`no_price`). Before the shortlist, Core asks the order's origin reserve its withdrawal dry run in the order's own
//! session, charged as fanned-out work, and prices the tuple from a sufficient answer for that routing alone.

mod intake_support;
mod rounds_support;
mod snapshot_support;

use intake_support::*;
use rounds_support::{Sim, customer};
use rutent_contracts::core_internal::{Entry, OrderRefusalClass, What};
use rutent_contracts::router_api::Timestamp;
use rutent_core_orch::intake::{HeldSession, Status, Told};
use rutent_prov::catalogue::Instant;
use serde_json::Value;
use snapshot_support::{RESERVE, id, withdrawal_tuple};

/// An environment whose standing prices hold none for the reserve's withdrawal tuple, as the core host's price refresh
/// leaves it.
fn unpriced() -> Env {
    let mut env = Env::new();
    env.prices.retain(|p| p.tuple != withdrawal_tuple(RESERVE));
    assert_eq!(env.prices.len(), 1, "the deposit's price alone");
    env
}

/// The withdrawals `sim` was asked: each one's transaction and session.
fn withdrawals(sim: &Sim) -> Vec<(String, String)> {
    sim.asked(RESERVE)
        .into_iter()
        .filter(|op| op["kind"] == "withdrawal")
        .map(|op: &Value| {
            (
                op["transaction"].as_str().unwrap().to_owned(),
                op["session"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn status_of(told: &Told) -> &Status {
    match told {
        Told::Exists { status, .. } => status,
        Told::Refused { class } => panic!("refused: {class:?}"),
    }
}

/// With no standing price for its withdrawal, a route that starts at the origin reserve survives the shortlist and is
/// quoted: its withdrawal is priced from its dry run in the order's own session, asked before the shortlist, and asked
/// again after it, as every shortlisted tuple is, for the answer the choice round confirms it on.
// verifies: REQ-QTE-1, REQ-CAT-4
#[test]
fn route_starting_with_a_reserve_withdrawal_survives_and_is_quoted() {
    let mut env = unpriced();
    let mut sim = env.sim();
    env.quoted(&mut sim, &order_request("client-req-1", customer()));
    let asked = withdrawals(&sim);
    assert_eq!(asked.len(), 2, "priced, then confirmed: {asked:?}");
    assert!(
        asked.iter().all(|(_, s)| s == SESSION),
        "in the order's own session"
    );
    assert_ne!(asked[0].0, asked[1].0, "each under its own transaction");
    if let Err((place, why)) = env.admitted() {
        panic!("the log refuses entry {place}: {why}");
    }
}

/// An insufficient answer (the reserve's refusal, which tells no more than no) prices nothing: the router cuts the
/// route as it cuts any operation with no price, and the order isn't quoted.
// verifies: REQ-QTE-1, REQ-CAT-4
#[test]
fn insufficient_withdrawal_answer_drops_the_route() {
    let mut env = unpriced();
    let mut sim = env.sim();
    sim.refuse.insert(RESERVE.into());
    let order = order_of(
        &env.open(&mut sim, &order_request("client-req-1", customer()))
            .unwrap(),
    );
    let told = env.quote(&mut sim, &order).unwrap();
    assert!(
        matches!(
            status_of(&told),
            Status::CantProceed {
                class: OrderRefusalClass::NoRouteRightNow | OrderRefusalClass::NoRouteForAmount
            }
        ),
        "{told:?}"
    );
    assert_eq!(
        withdrawals(&sim).len(),
        1,
        "asked to price it, then dropped before the shortlist kept it"
    );
}

/// A second order, in another session, is asked again under its own session and transaction: nothing of the first
/// order's answer is reused, and no price stands between them.
// verifies: REQ-QTE-1, REQ-CAT-4
#[test]
fn second_order_in_another_session_asks_again_and_reuses_nothing() {
    let mut env = unpriced();
    let mut sim = env.sim();
    env.quoted(&mut sim, &order_request("client-req-1", customer()));
    // The holder's second session, open in the catalogue, in policy's register and in the log.
    let ends = SESSION_ENDS;
    env.catalogue
        .open_session("session-2", "acct-1", Instant(ends));
    env.sessions.held.insert(
        "session-2".into(),
        HeldSession {
            holder: customer().party,
            expires_at: Timestamp::new(Instant(ends).rfc3339().unwrap()).unwrap(),
        },
    );
    env.session_opened_as(&customer().party, "session-2", ends);
    let mut second = order_request("client-req-2", customer());
    second.session = id("session-2");
    env.quoted(&mut sim, &second);
    let asked = withdrawals(&sim);
    assert_eq!(
        asked.len(),
        4,
        "asked again for the second order: {asked:?}"
    );
    let sessions: Vec<&str> = asked.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(sessions, [SESSION, SESSION, "session-2", "session-2"]);
    let mut transactions: Vec<&str> = asked.iter().map(|(t, _)| t.as_str()).collect();
    transactions.dedup();
    transactions.sort_unstable();
    transactions.dedup();
    assert_eq!(transactions.len(), 4, "each under its own transaction");
    assert_eq!(env.prices.len(), 1, "no price stands for the withdrawal");
    if let Err((place, why)) = env.admitted() {
        panic!("the log refuses entry {place}: {why}");
    }
}

/// The acceptance rests on the reserve's yes asked after the shortlist, the answer that confirmed the route, never on
/// the one that priced the step before it (item 9).
// verifies: REQ-ORD-32, REQ-CAT-4
#[test]
fn acceptance_cites_the_withdrawal_asked_after_the_shortlist() {
    let mut env = unpriced();
    let mut sim = env.sim();
    env.accepted(
        &mut sim,
        &order_request("client-req-1", customer()),
        &customer(),
    );
    let asked = withdrawals(&sim);
    assert_eq!(asked.len(), 2, "priced, then confirmed: {asked:?}");
    let acceptances = env.acceptances();
    let What::Acceptance { yeses, .. } = &acceptances[0].what else {
        panic!("an acceptance");
    };
    assert_eq!(yeses.len(), 1);
    let cited = &yeses[0].reserve_yes;
    let history = env.history();
    let (_, entry) = history
        .iter()
        .find(|(receipt, _)| receipt.index == cited.index)
        .expect("the cited yes is in the log");
    let Entry::Stated(stated) = entry else {
        panic!("the yes is a stated entry: {entry:?}");
    };
    let transaction = stated
        .about
        .as_ref()
        .and_then(|about| about.transaction.as_ref())
        .expect("about its transaction");
    assert_eq!(
        transaction.as_str(),
        asked[1].0,
        "the confirming ask's, not the pricing ask's ({})",
        asked[0].0
    );
}
