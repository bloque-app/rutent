//! The destination of an order opened on an automatic deposit, confirmed again right before its last segment moves value
//! (`REQ-ORD-13`, `REQ-ORD-24`): the filing's destination is resolved again against the owner the filing resolved it to, and
//! an owner that changed since hands nothing over, as for any order.

use rutent_conformance::signing::{real, sign_value};
use rutent_conformance::sim::{Role as SimRole, Spec};
use rutent_contracts::core_internal::{Action, Destination, DestinationOutcome, Parties, What};
use rutent_contracts::provider_role::{Denomination, KeyPurpose, OuterNode};
use rutent_core_orch::arrival::{Arrived, Filed, Filing, Report};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, Staged, context};
use rutent_scenarios::harness::{Given, Scenario, base_request};
use rutent_scenarios::kit::{self, AMOUNT, RESERVE, id};
use serde_json::{Value, json};

/// The account the customer's standing instruction at the reserve sends automatic deposits to.
const STANDING_ACCOUNT: &str = "acct-standing";

/// The simulated reserve's statements key, the real one its placeholder stands for.
fn statements_key() -> ed25519_dalek::SigningKey {
    let keys = Spec::of(SimRole::Reserve, RESERVE)
        .make(&rutent_conformance::role::SuiteContext::default())
        .advertisement()
        .into_statement()
        .statement
        .keys;
    let placeholder = keys
        .iter()
        .find(|k| k.purpose == KeyPurpose::Statements)
        .expect("a statements key")
        .public_key
        .clone();
    real(placeholder.as_str())
}

/// The reserve's signed notice that `AMOUNT` arrived at the holder's account, naming `destination` where one is given.
fn report(core: &Core, destination: Option<Value>) -> Report {
    let request = base_request("req-shape", AMOUNT, &id("session-shape"));
    let rutent_contracts::provider_role::NodeRef::Outer(node) = request.route.from.node.clone()
    else {
        panic!("the route starts at an outer node");
    };
    let asset: Denomination = request.route.from.asset.clone();
    let mut statement = json!({
        "transaction": "credit-1",
        "node": OuterNode { network: node.network },
        "asset": asset,
        "amount": AMOUNT,
        "account": context().account,
        "holder": kit::customer().party,
    });
    if let Some(destination) = destination {
        statement["destination"] = destination;
    }
    let mut notice = json!({
        "deployment": context().deployment,
        "protocol_version": rutent_contracts::provider_role::VERSION,
        "shape": rutent_contracts::provider_role::ARRIVAL_NOTICE_SHAPE,
        "maker": RESERVE,
        "made_at": core.clock.timestamp().as_str(),
        "signature": { "scheme": "ed25519", "key": "", "value": "" },
        "statement": statement,
    });
    sign_value(&mut notice, &statements_key());
    Report {
        reserve: id(RESERVE),
        notice: serde_json::to_vec(&notice).expect("bytes"),
    }
}

/// A core whose reserve starts routes on automatic deposits, the customer's standing account registered as theirs.
fn core() -> Core {
    core_of(Spec::of(SimRole::Reserve, RESERVE).starting_routes_on_automatic_deposits())
}

/// A core over `reserve`, the customer's standing account registered as theirs.
fn core_of(reserve: Spec) -> Core {
    let given = Given {
        providers: vec![reserve],
        ..Given::one_reserve(Staged::AtOnce)
    };
    let (core, _) = Scenario::new("Deposit destination", "AC-10", given).core(1, &mut Reference);
    core.registers().accounts.insert(
        STANDING_ACCOUNT.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    core
}

/// The operator's filing on the deposit, delivered to `account` as the reserve's instruction names it.
fn filing_to(
    core: &mut Core,
    arrival: rutent_contracts::core_internal::Receipt,
    account: &str,
) -> Filing {
    let session = core.open_session(&kit::customer()).expect("a session");
    let mut request = base_request("req-deposit", AMOUNT, &session);
    request.destination = Destination {
        account: id(account),
        ..request.destination
    };
    request
        .inputs
        .insert("beneficiary.bank_account".to_owned(), account.to_owned());
    let customer = kit::customer().party;
    Filing {
        request: id("deposit-1"),
        filer: kit::operator_login(),
        arrival,
        parties: Parties {
            requester: customer.clone(),
            beneficiary: customer.clone(),
            settlement_account_at: None,
            payer: customer,
        },
        session,
        destination: request.destination,
        route: request.route,
        inputs: request.inputs,
        needs: Vec::new(),
    }
}

fn moves_of(core: &Core, order: &rutent_contracts::router_api::Id) -> usize {
    core.verified_whats()
        .iter()
        .filter(|w| {
            matches!(w, What::Effect { action: Action::MoveValue { order: o, .. }, .. } if o == order)
        })
        .count()
}

/// An order opened on an automatic deposit holds no request in intake: its destination is what its filing and its
/// authorisation name, and the owner it was filed for is its beneficiary. Another owner of that account when its last
/// segment is about to move value hands nothing over and the order waits; the owner back again, it goes on.
// verifies: REQ-ORD-13, REQ-ORD-24
#[test]
fn a_filed_order_is_confirmed_before_its_last_segment_moves_value() {
    let mut core = core();
    let arrival = {
        let reported = report(&core, None);
        let Arrived::NoOrder { arrival } = core.arrive(&reported).expect("the arrival is taken")
        else {
            panic!("the arrival opens no order");
        };
        arrival
    };
    let filing = filing_to(&mut core, arrival, STANDING_ACCOUNT);
    let Ok(Filed::Started { order, .. }) = core.file(filing) else {
        panic!("the deposit starts");
    };
    let owner = kit::customer().party.as_str().to_owned();
    core.registers()
        .accounts
        .insert(STANDING_ACCOUNT.to_owned(), "someone-else".to_owned());
    core.tick();
    core.tick();
    let held = moves_of(&core, &order);
    assert!(
        core.verified_whats().iter().any(|w| matches!(w, What::DestinationCheck { order: o, outcome: DestinationOutcome::OwnerChanged, .. } if o == &order)),
        "the owner that changed was found"
    );
    core.registers()
        .accounts
        .insert(STANDING_ACCOUNT.to_owned(), owner);
    core.tick();
    assert!(
        moves_of(&core, &order) > held,
        "the owner back, the last segment goes on"
    );
    // A filed order's owner is its beneficiary's, which the log holds: no commitment to an owner is made for it, and no key
    // is read for it (`REQ-ORD-24`'s commitment is for the orders a customer requested).
    let checks: Vec<_> = core
        .verified_whats()
        .into_iter()
        .filter_map(|w| match w {
            What::DestinationCheck {
                order: o,
                accepted_owner,
                segment,
                ..
            } if o == order => Some((accepted_owner, segment)),
            _ => None,
        })
        .collect();
    assert!(
        checks.iter().any(|(_, segment)| segment.is_some()),
        "the check before the last segment was written"
    );
    assert!(
        checks.iter().all(|(committed, _)| committed.is_none()),
        "no commitment on any check of a filed order: {checks:?}"
    );
    assert_eq!(core.owner_macs_made(), 0, "the key was not read for it");
}
