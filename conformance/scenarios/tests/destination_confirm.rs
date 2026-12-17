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

/// An order requested and quoted, and the digest of the quote shown.
fn quoted(core: &mut Core, name: &str) -> (Id, rutent_contracts::module_interface::Digest) {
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
    (order, digest)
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

/// A customer-requested order after a restart holds no owner in memory: the owner a fresh resolution names is compared
/// with the acceptance's commitment in the log, and the order, its owner unchanged, is not stalled by the restart.
// verifies: REQ-ORD-24
#[test]
fn a_customer_requested_order_after_a_restart_is_confirmed_against_the_log_and_goes_on() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart-baseline");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL, "it goes on after the restart");
}

/// The `destination_check` entries of the order, with the commitment and the segment each carries, in the log's order.
fn checks_with(
    core: &Core,
    order: &Id,
) -> Vec<(
    DestinationOutcome,
    Option<rutent_contracts::core_internal::OwnerCommitment>,
    Option<Id>,
)> {
    core.verified_whats()
        .into_iter()
        .filter_map(|w| match w {
            What::DestinationCheck {
                order: o,
                outcome,
                accepted_owner,
                segment,
                ..
            } if &o == order => Some((outcome, accepted_owner, segment)),
            _ => None,
        })
        .collect()
}

/// The check right before the last segment moves value is a record of its own, written every time, the normal same-owner
/// path included: it names the segment and carries the commitment to the owner confirmed, and the acceptance's carries
/// the same commitment and no segment.
// verifies: REQ-ORD-24, REQ-AUD-6
#[test]
fn the_check_before_the_last_segment_is_logged_on_the_same_owner_path() {
    let (mut core, _) = scenario().core(1, &mut Reference);
    let order = accepted(&mut core, "req-prelast");
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL);
    let checks = checks_with(&core, &order);
    let accepted_check = checks
        .iter()
        .find(|(_, _, segment)| segment.is_none())
        .expect("the acceptance's check");
    let before_last = checks
        .iter()
        .find(|(_, _, segment)| segment.is_some())
        .expect("the check right before the last segment");
    assert_eq!(before_last.0, DestinationOutcome::Resolved);
    assert!(before_last.1.is_some(), "it carries the commitment");
    assert_eq!(
        before_last.1, accepted_check.1,
        "the same owner, the same commitment"
    );
}

/// The same owner across a restart passes: the commitment recomputed for the owner a fresh resolution names is the one
/// the acceptance recorded.
// verifies: REQ-ORD-24
#[test]
fn the_same_owner_across_a_restart_passes() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart-same");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL);
}

/// An owner that changed across a restart is caught: the commitment for the owner now is not the acceptance's, so the
/// order is another owner's and waits for the customer, and nothing moves.
// verifies: REQ-ORD-24, REQ-AUD-6
#[test]
fn an_owner_that_changed_across_a_restart_is_caught() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart-changed");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.registers()
        .accounts
        .insert(DESTINATION_ACCOUNT.to_owned(), "someone-else".to_owned());
    core.tick();
    core.tick();
    assert_eq!(moves_of(&core, &order), FIRST_ONLY, "nothing moved");
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::OwnerChanged
        }
    );
}

/// An order accepted with no commitment in the log (the key couldn't be read then, as before it existed) has no owner
/// to compare with after a restart: it waits as another owner's, and nothing moves.
// verifies: REQ-ORD-24
#[test]
fn an_acceptance_with_no_commitment_waits_as_another_owner_after_a_restart() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    core.set_owner_key_readable(false);
    let order = accepted(&mut core, "req-restart-none");
    assert!(
        checks_with(&core, &order)
            .iter()
            .all(|(_, committed, _)| committed.is_none()),
        "the acceptance carries no commitment"
    );
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    core.tick();
    assert_eq!(moves_of(&core, &order), FIRST_ONLY, "nothing moved");
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::OwnerChanged
        }
    );
}

/// A key that can't be read is not another owner: nothing moves and the order is retried each tick, and the customer is
/// not told the owner changed; once the key reads again it goes on.
// verifies: REQ-ORD-24
#[test]
fn an_unreadable_key_waits_and_nothing_moves_until_it_reads_again() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-restart-unreadable");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.set_owner_key_readable(false);
    core.tick();
    core.tick();
    assert_eq!(moves_of(&core, &order), FIRST_ONLY, "nothing moved");
    assert_eq!(
        told(&mut core, &order),
        Status::Waiting {
            wait: Wait::DestinationNotYetResolved
        }
    );
    core.set_owner_key_readable(true);
    core.tick();
    assert_eq!(
        moves_of(&core, &order),
        ALL,
        "the key read again, it goes on"
    );
}

/// An order that waited on its destination's owner having changed, whose new owner the customer confirmed, is then a
/// restart's order like any other: the commitment of the acceptance that confirmed it is the one the new owner is compared
/// with, so the new owner passes and nothing is held.
// verifies: REQ-ORD-24, REQ-AUD-6
#[test]
fn a_new_owner_the_customer_confirmed_passes_after_a_restart() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let (order, digest) = quoted(&mut core, "req-confirmed-owner");
    let customer = kit::customer();
    // The account changed hands after the quote was shown: accepting it waits for the customer's word on the new owner.
    core.registers()
        .accounts
        .insert(DESTINATION_ACCOUNT.to_owned(), "new-owner".to_owned());
    let Told::Exists { status, .. } = core.accept(&customer, &order, &digest).expect("told") else {
        panic!("the order exists")
    };
    assert_eq!(
        status,
        Status::Waiting {
            wait: Wait::OwnerChanged
        }
    );
    core.accept_confirming_owner(&customer, &order, &digest, &kit::id("new-owner"))
        .expect("accepted, the new owner confirmed");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    core.tick();
    assert_eq!(
        moves_of(&core, &order),
        ALL,
        "the new owner the customer confirmed passes after the restart"
    );
}

/// After a restart the owner is compared against the log, not merely recorded: the key is asked for the owner a fresh
/// resolution names and again for the check that is written, twice for the one attempt, where a baseline taken in memory
/// would ask once.
// verifies: REQ-ORD-24
#[test]
fn a_restarted_core_compares_the_owner_with_the_acceptance_in_the_log() {
    let scenario = scenario();
    let (mut core, _) = scenario.core(1, &mut Reference);
    let order = accepted(&mut core, "req-compared");
    let mut core = scenario.restart(core, 1, &mut Reference);
    core.tick();
    assert_eq!(moves_of(&core, &order), ALL);
    assert_eq!(core.owner_macs_made(), 2, "compared, then recorded");
    let checks = checks_with(&core, &order);
    let accepted_check = checks
        .iter()
        .find(|(_, _, segment)| segment.is_none())
        .expect("the acceptance's check");
    let before_last = checks
        .iter()
        .find(|(_, _, segment)| segment.is_some())
        .expect("the check right before the last segment");
    assert_eq!(before_last.1, accepted_check.1, "the same commitment");
}
