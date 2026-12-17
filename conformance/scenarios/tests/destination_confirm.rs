//! The destination confirmed again right before the last segment moves value (`REQ-ORD-24`): the same owner as accepted
//! goes on; another owner, one not resolved yet and one that no longer resolves hand nothing over, with no state-machine
//! input, and the customer is told why. Every step is the deployment's: the register of accounts, the timer's tick and
//! the customer's status call.

use rutent_contracts::core_internal::{Action, DestinationOutcome, What};
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::Observed;
use rutent_core_orch::intake::{Status, Told, Wait};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, DESTINATION_ACCOUNT, Staged};
use rutent_scenarios::harness::{Given, Scenario, base_request};
use rutent_scenarios::kit::{self, AMOUNT};

/// The order's route has two segments: the first moves value at once, and the last, which delivers, is the one the
/// destination is confirmed before. A run that confirms nothing moves both.
const ALL: usize = 2;
/// What has moved when the last segment is held back.
const FIRST_ONLY: usize = 1;

fn scenario() -> Scenario {
    Scenario::new(
        "A destination confirmed before the last segment",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
}

/// An order requested, quoted and accepted, and nothing else.
fn accepted(core: &mut Core, name: &str) -> Id {
    let customer = kit::customer();
    let session = core.open_session(&customer).expect("a session");
    let order = Core::order_of(&core.request(base_request(name, AMOUNT, &session)).unwrap())
        .expect("an order");
    let Told::Exists {
        status: Status::Quoted { digest, .. },
        ..
    } = core.quote(&customer, &order).expect("quoted")
    else {
        panic!("quoted")
    };
    core.accept(&customer, &order, &digest).expect("accepted");
    order
}

fn told(core: &mut Core, order: &Id) -> Status {
    match core.quote(&kit::customer(), order).expect("told") {
        Told::Exists { status, .. } => status,
        other => panic!("{other:?}"),
    }
}

fn moves_of(core: &Core, order: &Id) -> usize {
    core.verified_whats()
        .iter()
        .filter(|w| {
            matches!(w, What::Effect { action: Action::MoveValue { order: o, .. }, .. } if o == order)
        })
        .count()
}

/// The outcomes of the order's `destination_check` entries, in the log's order.
fn checks_of(core: &Core, order: &Id) -> Vec<DestinationOutcome> {
    core.verified_whats()
        .into_iter()
        .filter_map(|w| match w {
            What::DestinationCheck {
                order: o, outcome, ..
            } if &o == order => Some(outcome),
            _ => None,
        })
        .collect()
}

/// How many inputs the state machine has taken of the order.
fn inputs_of(core: &Core, order: &Id) -> usize {
    core.inputs()
        .iter()
        .filter(|i| i.subject.order.as_str() == order.as_str())
        .count()
}

fn owner_of_destination(core: &Core) -> String {
    core.registers()
        .accounts
        .get(DESTINATION_ACCOUNT)
        .cloned()
        .expect("the destination account has an owner")
}

/// The owner is the one accepted: the last segment moves value. (The confirmation is a `destination_check` the log
/// can't tell from the one taken at acceptance until the accepted owner is committed to in it; the blocked cases below
/// are what shows it is asked.)
// verifies: REQ-ORD-24
#[test]
fn the_same_owner_goes_on() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-same");
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL, "the last segment moved value");
    assert_eq!(
        checks_of(&core, &order).last(),
        Some(&DestinationOutcome::Resolved)
    );
}

/// Another owner than the one accepted: nothing moves, the check is recorded as an owner change once however long the
/// order waits, and the customer is told it waits; the owner back again, it goes on.
// verifies: REQ-ORD-24
#[test]
fn another_owner_hands_nothing_over_and_the_order_waits() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-owner");
    let owner = owner_of_destination(&core);
    core.registers()
        .accounts
        .insert(DESTINATION_ACCOUNT.to_owned(), "someone-else".to_owned());
    core.tick();
    let inputs = inputs_of(&core, &order);
    core.tick();
    assert_eq!(
        moves_of(&core, &order),
        FIRST_ONLY,
        "the last segment moved nothing"
    );
    assert_eq!(
        checks_of(&core, &order)
            .iter()
            .filter(|o| **o == DestinationOutcome::OwnerChanged)
            .count(),
        1,
        "recorded once, not a tick"
    );
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::OwnerChanged
        }
    );
    assert_eq!(inputs_of(&core, &order), inputs, "no state-machine input");
    core.registers()
        .accounts
        .insert(DESTINATION_ACCOUNT.to_owned(), owner);
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL, "the owner back, it goes on");
}

/// A destination not resolved yet: nothing moves, and the order waits; resolved again as the owner accepted, it goes on.
// verifies: REQ-ORD-24
#[test]
fn a_destination_not_resolved_yet_hands_nothing_over_and_the_order_waits() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-not-yet");
    core.registers()
        .unresolved
        .insert(DESTINATION_ACCOUNT.to_owned());
    core.tick();
    let inputs = inputs_of(&core, &order);
    core.tick();
    assert_eq!(moves_of(&core, &order), FIRST_ONLY);
    assert_eq!(
        checks_of(&core, &order)
            .iter()
            .filter(|o| **o == DestinationOutcome::NotYet)
            .count(),
        1
    );
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::DestinationNotYetResolved
        }
    );
    assert_eq!(inputs_of(&core, &order), inputs);
    core.registers().unresolved.clear();
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL);
}

/// A destination that no longer resolves: no effect and no state-machine input (the log never says a segment failed that
/// was never handed over), the check recorded as refused, and the order told it waits for the customer.
// verifies: REQ-ORD-24, REQ-AUD-1
#[test]
fn a_refused_destination_hands_nothing_over_records_no_input_and_waits_for_the_customer() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-refused");
    core.registers().accounts.remove(DESTINATION_ACCOUNT);
    let round = core.tick();
    // The part's run on the real tick names the refusal: what the operator's line is written from.
    assert!(
        round.runs.parts.iter().any(|p| p.order == order
            && p.held_back == Some(rutent_core_orch::segments::Confirmation::Refused)),
        "the held-back part is reported as refused"
    );
    let inputs = inputs_of(&core, &order);
    core.tick();
    assert_eq!(
        moves_of(&core, &order),
        FIRST_ONLY,
        "no effect of the last segment"
    );
    assert_eq!(inputs_of(&core, &order), inputs, "no input");
    assert!(
        !core
            .inputs()
            .iter()
            .any(|i| matches!(i.observed, Observed::SegmentFailed {})),
        "no segment is said to have failed"
    );
    assert_eq!(
        checks_of(&core, &order)
            .iter()
            .filter(|o| **o == DestinationOutcome::Refused)
            .count(),
        1
    );
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::DestinationRefused
        }
    );
}

/// How many times the destination register was asked about the order's destination account.
fn asked(core: &Core) -> usize {
    core.registers()
        .resolutions
        .get(DESTINATION_ACCOUNT)
        .copied()
        .unwrap_or(0)
}

/// A confirmation is asked, once for each attempt at the last segment, and asked again for the next: the register is
/// asked once in the tick that moves the last segment, and once more in each tick an attempt is made and turned back.
// verifies: REQ-ORD-24
#[test]
fn one_confirmation_is_asked_for_each_attempt_at_the_last_segment() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-asked");
    let at_acceptance = asked(&core);
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL);
    assert_eq!(
        asked(&core),
        at_acceptance + 1,
        "one confirmation, for the one attempt"
    );
    let (mut core, _) = scenario().core(1, &mut Reference);
    let _ = accepted(&mut core, "req-asked-again");
    core.registers()
        .accounts
        .insert(DESTINATION_ACCOUNT.to_owned(), "someone-else".to_owned());
    core.tick();
    let first = asked(&core);
    core.tick();
    assert_eq!(
        asked(&core),
        first + 1,
        "a second attempt asks again, as the first was turned back"
    );
}

/// A refused confirmation is final for that confirmation: the order holds, and the destination resolving to the accepted
/// owner again later is not asked, nor does it hand anything over, until an act of the customer's or the operator's ends
/// the hold.
// verifies: REQ-ORD-24, REQ-ORD-43
#[test]
fn a_refused_order_holds_though_its_destination_resolves_again() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-hold");
    let owner = owner_of_destination(&core);
    core.registers().accounts.remove(DESTINATION_ACCOUNT);
    core.tick();
    let after_refusal = asked(&core);
    core.registers()
        .accounts
        .insert(DESTINATION_ACCOUNT.to_owned(), owner);
    core.tick();
    core.tick();
    assert_eq!(
        moves_of(&core, &order),
        FIRST_ONLY,
        "nothing handed over after the refusal"
    );
    assert_eq!(
        asked(&core),
        after_refusal,
        "the destination isn't asked again"
    );
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::DestinationRefused
        }
    );
}

/// A customer-requested order after a restart takes its first confirmation as the baseline, until the owner accepted is
/// committed to in the log: it is not stalled by the restart, and goes on.
// verifies: REQ-ORD-24
#[test]
fn a_customer_requested_order_after_a_restart_takes_its_first_confirmation_as_the_baseline() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart-baseline");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL, "it goes on after the restart");
}
