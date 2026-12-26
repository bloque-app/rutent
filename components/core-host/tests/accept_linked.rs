//! The customer's `accept_linked` call on the core host's transport (#635): a stuck part's value handed on to a linked
//! order, from the holding account where it rests. The call is intake's, made in the customer's role, its caller the
//! certificate's; Core's entry point (`rutent_core_orch::intake::linked::accept_linked_call`) holds that caller to the
//! original order's requester, the session to the requester's open one, and the call to the one part Core declared
//! stuck with its value at the named holder's account, with the amount Core's own.
//!
//! The core host's test rig joins a reserve on a private rail and no public node, so no order here goes stuck with its
//! value in a public node's holding account, the only accounts the host's mover hands on from (`holding.rs`). The
//! hand-on end to end, through the same entry point, is the assembled Core's
//! (`conformance/scenarios/tests/assembly_real_wallet.rs`, `customers_accept_linked_call_*`). Here: the dispatch, the
//! contract's body and answer, and Core's refusals of an order the host accepted.

mod rig;
mod support;

use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::{Deployment, Under, https, serve_calls};

/// A body of the call: the original order `from`, the holder `holder`, in `session`, from the reserve's ledger back to
/// its bank's network, with the floor required.
fn body(from: &str, holder: &str, session: &str) -> Value {
    json!({
        "from": from,
        "holder": holder,
        "session": session,
        "route": {
            "from": { "node": rig::LEDGER, "asset": { "id": "COP", "decimals": 2 } },
            "to": { "node": { "network": rig::BANK }, "asset": { "id": "COP", "decimals": 2 } },
            "objective": { "kind": "lowest_total_cost" },
        },
        "inputs": { "beneficiary.bank_account": rig::DESTINATION_ACCOUNT },
        "floor": "1",
    })
}

fn answer(host: &mut CoreHost, login: &str, body: &Value) -> (u16, Value) {
    let (status, bytes) = host.answer(login, "accept_linked", body.to_string().as_bytes());
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A deployment the plain support builds, with a customer listed.
fn customer_deployment(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    deployment.settings["registers"]["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({ "acts": "customer-login", "party": "customer-party", "kind": "person", "roles": ["customer"] }));
    deployment
}

/// `accept_linked` is one of intake's calls: made in the customer's role, with no role in its body, it reaches Core,
/// which tells a caller naming an order it holds no acceptance of that it isn't the requester, and records nothing.
// verifies: REQ-ORD-43, REQ-AUZ-1
#[test]
fn accept_linked_is_an_intake_call_that_reaches_core_for_the_customer() {
    let deployment = customer_deployment("accept-linked-reaches-core");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let (status, told) = answer(
        &mut host,
        "customer-login",
        &body("ord-none", "operator-wallet", "session-1"),
    );
    assert_eq!(status, 200, "{told}");
    assert_eq!(
        told,
        json!({ "linked": "refused", "why": "not_the_requester" })
    );
    assert_eq!(host.log().entries().len(), before, "nothing recorded");
    // A login the register lists in no customer's role makes no intake call.
    let (status, told) = answer(
        &mut host,
        "operator-login",
        &body("ord-none", "operator-wallet", "session-1"),
    );
    assert_eq!(status, 403, "{told}");
}

/// The body is the contract's or nothing reaches Core: one naming an amount, at the route or beside it, one naming its
/// caller, and one without its floor are refused as malformed, with nothing recorded (#635: the amount is Core's, the
/// caller the certificate's, the floor required).
// verifies: REQ-ORD-43, REQ-AUZ-1
#[test]
fn accept_linked_naming_an_amount_or_a_caller_or_no_floor_is_refused_before_core() {
    let deployment = customer_deployment("accept-linked-malformed");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let good = body("ord-none", "operator-wallet", "session-1");
    let mut amount = good.clone();
    amount["route"]["amount"] = json!("100000000000");
    let mut beside = good.clone();
    beside["amount"] = json!("100000000000");
    let mut caller = good.clone();
    caller["by"] = json!("customer-login");
    let mut no_floor = good.clone();
    no_floor.as_object_mut().expect("an object").remove("floor");
    let mut zero_floor = good;
    zero_floor["floor"] = json!("0");
    for (what, bad) in [
        ("an amount on the route", amount),
        ("an amount beside it", beside),
        ("a caller", caller),
        ("no floor", no_floor),
        ("a floor of zero", zero_floor),
    ] {
        let (status, told) = answer(&mut host, "customer-login", &bad);
        assert_eq!(status, 400, "{what}: {told}");
    }
    assert_eq!(host.log().entries().len(), before, "nothing recorded");
}

/// Core's refusals of an order the core host opened, over the transport, each caller its certificate's: another
/// customer naming the order, in a session of its own, isn't its requester; the requester in a session never opened
/// isn't in an open one; and the requester in its open session finds no part of the order stuck at the holder it
/// names, since the order never ran. Nothing is recorded for any of them.
// verifies: REQ-ORD-43, REQ-AUZ-1, REQ-ORD-32
#[test]
fn accept_linked_of_an_order_the_caller_holds_no_acceptance_of_is_refused_as_not_the_requester() {
    let mut deployment = rig::deployment("accept-linked-refusals");
    let registers = &mut deployment.settings["registers"];
    registers["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({ "acts": "other-login", "party": "other-party", "kind": "person", "roles": ["customer"] }));
    registers["accounts"]["acct-2"] = json!("other-party");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    rig::joined_and_admitted(&deployment, &mut host);
    host.tick();
    let quoted = rig::quote_order(
        &deployment,
        &mut host,
        "client-order-1",
        "session-1",
        "1000000",
    );
    // The rig starts no reader, so the order is opened and never quoted or accepted here (the ledger's network has no
    // reader, `REQ-CAT-22`); the refusals below are Core's of an order the caller holds no acceptance of or whose part
    // isn't stuck. The accepted order's own refusals are the assembled Core's
    // (`conformance/scenarios/tests/assembly_real_wallet.rs`).
    assert_eq!(quoted.opened.0, 200, "{:?}", quoted.opened);
    let order = quoted.order().to_owned();

    let settings = deployment.settings();
    let root = deployment.root();
    let (customer, other) = (
        deployment.caller(rig::CUSTOMER, Under::Accepted),
        deployment.caller("other-login", Under::Accepted),
    );
    let now = rutent_core_orch::snapshot::Clock::now(&rutent_core_orch::snapshot::SystemClock);
    let until = rutent_core_orch::snapshot::Reading {
        seconds: now.seconds + 600,
        ..now
    }
    .timestamp()
    .expect("a time");
    let other_session = json!({ "session": "session-2", "account": "acct-2", "until": until });
    let opened = {
        let (root, other) = (root.clone(), other.clone());
        serve_calls(&mut host, &settings, move |at| {
            https(at, &root, &other, "open_session", &other_session).expect("answered")
        })
    };
    assert_eq!(opened.1["answer"], "opened", "{}", opened.1);
    let before = host.log().entries().len();
    let (others, closed, not_stuck) = serve_calls(&mut host, &settings, move |at| {
        let others = https(
            at,
            &root,
            &other,
            "accept_linked",
            &body(&order, rig::PUBLISHER, "session-2"),
        )
        .expect("answered");
        let closed = https(
            at,
            &root,
            &customer,
            "accept_linked",
            &body(&order, rig::PUBLISHER, "session-never-opened"),
        )
        .expect("answered");
        let not_stuck = https(
            at,
            &root,
            &customer,
            "accept_linked",
            &body(&order, rig::PUBLISHER, "session-1"),
        )
        .expect("answered");
        (others, closed, not_stuck)
    });
    assert_eq!(
        others,
        (
            200,
            json!({ "linked": "refused", "why": "not_the_requester" })
        )
    );
    // An order the caller holds no acceptance of is no order it requested, whichever session it names or holder it
    // asks about: the requester is checked first. The refusals of the requester's own accepted order (`session_not_open`,
    // `not_stuck_there`) need an accepted order, which a core host with no reader never has; they are the assembled
    // Core's (`conformance/scenarios/tests/assembly_real_wallet.rs`, `customers_accept_linked_call_*`).
    for answer in [closed, not_stuck] {
        assert_eq!(
            answer,
            (
                200,
                json!({ "linked": "refused", "why": "not_the_requester" })
            )
        );
    }
    assert_eq!(
        host.log().entries().len(),
        before,
        "nothing recorded for the calls"
    );
}
