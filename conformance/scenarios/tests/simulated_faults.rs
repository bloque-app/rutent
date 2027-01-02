//! What the simulated providers never exercised, over the assembled Core (`T-024-23`, finding 13 of `M3`'s milestone
//! review of 2026-11-24): the fault a failed result shows and the attribution it carries (`REQ-ORD-11`), reversals the
//! provider refuses, leaves unknown or states short (`NFR-5`, `INV-4`), the success branch of `AC-4` with a party
//! other than the provider and its publisher showing the value back, and a late answer the platform receives
//! (`AC-5`) in place of a test driving it. Each drives Core's own `request`, `quote`, `accept` and `run`, and its
//! reversals, over [`execution_support`]'s world; every entry Core writes is admitted by the log on its way in.

mod execution_support;
mod failure_support;

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour, Crash};
use rutent_contracts::core_internal::{Action, Carrier as Recorded, Entry, What};
use rutent_contracts::provider_role::Fault;
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::{OrderState, SegmentState};
use rutent_core_orch::recalc::Recalculation;
use rutent_core_orch::reversal::{Carrier, Confirmation, NotCounted, ReversalError, Word};
use rutent_core_orch::segments::SegmentOutcome;
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, StepError};
use rutent_scenarios::harness::Scenario;
use rutent_scenarios::kit::{self, AMOUNT, RESERVE, id};
use rutent_scenarios::on_tick::OnTick;

const IN: &str = "sim-join-in";
const EXCHANGE: &str = "sim-join-exchange";
const QUICK: &str = "sim-join-ramp-quick";
/// The quick ramp, declaring a public record: its own answer can back a done at grade 1.
const PROOF: &str = "sim-join-ramp-proof";
const OUT: &str = "sim-join-out";
/// A reserve like [`OUT`] that declares a safe repeat and no status query (`T-020-63`).
const OUT_UNTRACKED: &str = "sim-join-out-untracked";

/// The order that carries `AMOUNT` of COP from the reserve `sim-join-in`'s bank to USD at the bank of `sim-join-out`.
fn across(name: &str, session: &Id) -> rutent_core_orch::intake::OrderRequest {
    request(
        name,
        session,
        AMOUNT,
        IN,
        outer("sim-join-in-bank", "COP"),
        outer("sim-join-out-bank", "USD"),
        OUT,
        OTHER,
        "lowest_total_cost",
    )
}

/// The order across the joined providers to the reserve that declares no status query.
fn across_untracked(name: &str, session: &Id) -> rutent_core_orch::intake::OrderRequest {
    request(
        name,
        session,
        AMOUNT,
        IN,
        outer("sim-join-in-bank", "COP"),
        outer("sim-join-out-untracked-bank", "USD"),
        OUT_UNTRACKED,
        OTHER,
        "lowest_total_cost",
    )
}

/// How many segment moves repeated, as the log holds their effects.
fn repeats(core: &Core) -> usize {
    entries(core)
        .iter()
        .filter(|v| {
            matches!(
                v.what,
                What::Effect {
                    action: Action::RepeatOperation { .. },
                    ..
                }
            )
        })
        .count()
}

/// What a world of one order whose ramp failed holds: Core, the customer's session, the order and the ramp's segment,
/// the withdrawal and the conversion settled and the ramp's reversal owed.
struct Failed {
    core: Core,
    session: Id,
    order: Id,
    ramp: Id,
}

/// The order across the joined providers, run with its ramp failing as `behaviour` says. The ramp is the segment
/// that fails because it is a provider that declares a repeat safe (`REQ-CAT-10`): asked again, the platform answers
/// from what it holds, the first answer, so its signed failed result can be shown to Core as it was given.
fn ramp_failing(accepts: &'static str, behaviour: Behaviour) -> Failed {
    let (mut core, session) = core_with(accepts, &[IN, EXCHANGE, QUICK, OUT]);
    core.world().script_for(QUICK, "transfer", behaviour);
    let (order, ran) = run(&mut core, across("req-fails", &session));
    let segments = segments_of(&ran);
    assert!(
        segments[..2]
            .iter()
            .all(|s| matches!(s.outcome, SegmentOutcome::Settled { .. })),
        "{segments:?}"
    );
    assert!(
        matches!(segments[2].outcome, SegmentOutcome::Failed),
        "the ramp failed: {segments:?}"
    );
    assert_eq!(segments.len(), 3, "nothing is handed over after it");
    let ramp = segments[2].segment.clone();
    Failed {
        core,
        session,
        order,
        ramp,
    }
}

/// The state of `segment` as Core follows it.
fn segment_state(core: &Core, order: &Id, segment: &Id) -> SegmentState {
    core.followed(order).expect("Core follows the order").parts[0]
        .segments
        .iter()
        .find(|s| s.segment_id.as_str() == segment.as_str())
        .expect("the segment is followed")
        .state
}

/// How many moves of value the log holds: what Core handed to a provider.
fn effects(core: &Core) -> usize {
    entries(core)
        .iter()
        .filter(|v| {
            matches!(
                v.what,
                What::Effect {
                    action: Action::MoveValue { .. },
                    ..
                }
            )
        })
        .count()
}

/// The ramp's failed result for its segment, as it gave it: signed under the segment's own transaction.
fn showing(core: &mut Core, order: &Id, segment: &Id) -> Vec<u8> {
    core.kept_result(order, segment)
        .expect("Core kept the provider's result for the segment")
}

/// Replays the log's history through `admit_entry`, each entry against what came before it, by the handle it came by:
/// policy's decisions through policy's, everything else through the general one.
fn admitted(core: &Core) {
    use rutent_contracts::core_internal::{DeploymentOperator, Through, admit_entry, calls};
    let history: Vec<_> = core.log().entries().to_vec();
    let operator = DeploymentOperator {
        maker: kit::operator().acts,
        party: kit::operator().party,
    };
    for (i, (_, entry)) in history.iter().enumerate() {
        let through = match entry {
            rutent_contracts::core_internal::Entry::Verified(v) if calls::is_decision(&v.what) => {
                Through::Policy
            }
            _ => Through::General,
        };
        if let Err(violation) = admit_entry(&history[..i], entry, through, &operator) {
            panic!("entry {i} isn't admitted: {violation:?}");
        }
    }
}

/// The carrier recorded in the log for `segment`, if the log holds one.
fn recorded_carrier(core: &Core, segment: &Id) -> Option<Recorded> {
    entries(core).iter().find_map(|v| match &v.what {
        What::ReversalCarrier {
            segment: s,
            carrier,
            ..
        } if s == segment => Some(*carrier),
        _ => None,
    })
}

/// What Core's own tick found timing `order`'s part, where it was more than running: Core's stuck watch as its
/// schedule runs it, over every order on one `tick`, never asked per order (`T-020-60` item (8)). `None` where the tick
/// found it running, or stuck already.
fn watched_on_tick(core: &mut Core, order: &Id) -> Option<rutent_core_orch::stuck::Watch> {
    core.tick()
        .watched
        .into_iter()
        .find(|w| &w.order == order)
        .map(|w| w.found.expect("the tick timed the part"))
}

// verifies: REQ-ORD-11
#[test]
fn failed_segments_provider_carries_the_reversal_unless_it_shows_the_fault_was_the_customers_or_the_operators()
 {
    // A provider that shows no fault carries the reversal: its failed result names none, so there is nothing to
    // accept, and the log holds no carrier but the provider's own, which is the default.
    let mut failed = ramp_failing("AC-4", Behaviour::act(Act::Fail));
    let Failed {
        core, order, ramp, ..
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    assert_eq!(
        core.reversal_carrier(order, ramp),
        Some(Carrier::Provider(id(QUICK)))
    );
    let bare = showing(core, order, ramp);
    assert!(
        matches!(
            core.show_fault(order, ramp, &bare),
            Err(StepError::Reversal(ReversalError::NoFaultShown))
        ),
        "a failure that names no fault shows none"
    );
    assert_eq!(
        core.reversal_carrier(order, ramp),
        Some(Carrier::Provider(id(QUICK)))
    );
    assert_eq!(recorded_carrier(core, ramp), None);

    // The customer's fault, shown: the provider still carries the reversal until the customer accepts it. The
    // operator can't accept for the customer; the customer's acceptance is policy's permitted decision, read from the
    // log, and from it the customer carries the reversal, recorded with the showing and who accepted it.
    let mut failed = ramp_failing("AC-4", Behaviour::failing_by(Fault::Customer));
    let Failed {
        core,
        session,
        order,
        ramp,
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    let shown = showing(core, order, ramp);
    core.show_fault(order, ramp, &shown).expect("shown");
    assert_eq!(
        core.reversal_carrier(order, ramp),
        Some(Carrier::Provider(id(QUICK))),
        "the provider carries it until the party accepts"
    );
    assert!(
        matches!(
            core.accept_fault(order, ramp, &kit::operator(), session),
            Err(StepError::Reversal(ReversalError::NotTheParty))
        ),
        "the signed result names the customer's fault, not the operator's"
    );
    assert_eq!(
        core.accept_fault(order, ramp, &kit::customer(), session)
            .expect("the customer accepts its fault"),
        Carrier::Customer
    );
    assert_eq!(core.reversal_carrier(order, ramp), Some(Carrier::Customer));
    assert_eq!(recorded_carrier(core, ramp), Some(Recorded::Customer));
    admitted(core);
    assert!(
        matches!(
            core.show_fault(order, ramp, &shown),
            Err(StepError::Reversal(ReversalError::FaultSettled))
        ),
        "an accepted showing can't be replaced"
    );

    // The operator's fault, shown: the operator accepts it, the customer can't.
    let mut failed = ramp_failing("AC-4", Behaviour::failing_by(Fault::Operator));
    let Failed {
        core,
        session,
        order,
        ramp,
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    let shown = showing(core, order, ramp);
    core.show_fault(order, ramp, &shown).expect("shown");
    assert!(
        matches!(
            core.accept_fault(order, ramp, &kit::customer(), session),
            Err(StepError::Reversal(ReversalError::NotTheParty))
        ),
        "the signed result names the operator's fault, not the customer's"
    );
    // A login of the operator's the register lists, holding no permission to accept a fault, is refused by policy, and
    // nothing is carried (`T-020-68`, the third security pass's L8).
    let unpermitted = rutent_contracts::core_internal::Actor {
        acts: id("op-desk-unpermitted"),
        ..kit::operator()
    };
    core.registers().list(&unpermitted);
    assert!(
        matches!(
            core.accept_fault(order, ramp, &unpermitted, session),
            Err(StepError::Reversal(ReversalError::NotPermitted(_)))
        ),
        "policy decides the operator's acceptance"
    );
    assert_eq!(
        core.reversal_carrier(order, ramp),
        Some(Carrier::Provider(id(QUICK)))
    );
    assert_eq!(
        core.accept_fault(order, ramp, &kit::operator(), session)
            .expect("the operator accepts its fault"),
        Carrier::Operator
    );
    assert_eq!(recorded_carrier(core, ramp), Some(Recorded::Operator));
    admitted(core);
}

/// A public network keeps its standing while anything of Core's is at it (the milestone reviewer's check of `T-020-60`,
/// Low-Medium 1; `T-020-68`): a delisting is held to `Segments::touches_node`, and to the open-order rule, not only to
/// the value in flight. With the quick ramp onto `sim-join-chain` failed and its reversal owed; then with that reversal
/// complete, nothing held in flight and the value waiting on the order's route; and, in a second run, with the ramp
/// settled there and the reserve out of it failing its deposit, the delisting is refused and the network stays listed.
/// Policy decides it first: the log holds its permitted decision, and no effect.
// verifies: REQ-CAT-22
#[test]
fn public_network_cannot_be_delisted_while_value_rests_there_or_a_reversal_is_owed_there() {
    const CHAIN: &str = "sim-join-chain";
    let refused_after_its_decision = |core: &mut Core, why: &str| {
        let before = entries(core).len();
        let refused = core
            .delist_public_network(&id(CHAIN))
            .expect_err("the delisting is refused");
        assert!(
            format!("{refused:?}").contains("InUse"),
            "{why}: {refused:?}"
        );
        let after = entries(core);
        let delisting = |action: &Action| {
            matches!(
                action,
                Action::ChangeCatalogue {
                    change: rutent_contracts::core_internal::CatalogueChange::DelistPublicNetwork,
                    ..
                }
            )
        };
        // Policy decided it before anything was checked. Asked again at the same instant under the operator's same
        // request id, the decision is the same entry, which the log holds once.
        assert!(
            after.iter().any(|v| matches!(&v.what,
                What::Decide { request, .. } if delisting(&request.action))
                && v.outcome == rutent_contracts::core_internal::Outcome::Permitted {}),
            "{why}: policy decided it before anything was checked"
        );
        assert!(
            !after[before..].iter().any(|v| matches!(&v.what,
                What::Effect { action, .. } if delisting(action))),
            "{why}: no effect is recorded"
        );
        assert!(
            core.public_networks()
                .iter()
                .any(|n| n.network.as_str() == CHAIN),
            "{why}: still listed"
        );
    };

    // A reversal owed there: the ramp onto the chain failed.
    let mut failed = ramp_failing("AC-4", Behaviour::act(Act::Fail));
    let Failed {
        core, order, ramp, ..
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    refused_after_its_decision(core, "a reversal owed there");
    // The ramp's reversal completes: nothing of the order is held in flight any more, and its value waits, back at the
    // node it left, on the route that names the chain until the part is recalculated. That is not in flight, and still
    // Core's at the network.
    let asked = core.asked_on_tick(order, ramp).expect("asked");
    assert!(asked.completed.is_some(), "{:?}", asked.why);
    assert_ne!(state(core, order), OrderState::Complete);
    refused_after_its_decision(core, "value back on the route after its reversal");
    admitted(core);

    // Value waiting there: the ramp settled onto the chain, and the reserve out of it failed its deposit, which owes
    // no reversal. Nothing is in flight.
    let (mut core, session) = core_with("AC-4", &[IN, EXCHANGE, QUICK, OUT]);
    core.world()
        .script_for(OUT, "deposit", Behaviour::act(Act::Fail));
    let (order, ran) = run(&mut core, across("req-rests", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(
            segments.last().map(|s| &s.outcome),
            Some(SegmentOutcome::Failed)
        ),
        "the deposit failed: {segments:?}"
    );
    assert_ne!(state(&mut core, &order), OrderState::Complete);
    refused_after_its_decision(&mut core, "value waiting there");
    admitted(&core);
}

/// A provider's showing of fault, kept before Core restarts, is rebuilt from the log as Core reopens (the coordinator's
/// ruling on round 3 of #355, under #143's second blocker): the party it names accepts it after the restart with no new
/// showing, and carries the reversal from then, recorded with the showing the log took before the restart.
// verifies: REQ-ORD-11, NFR-6
#[test]
fn fault_shown_before_a_restart_is_accepted_after_it_without_a_new_showing() {
    let mut failed = ramp_failing("AC-4", Behaviour::failing_by(Fault::Customer));
    let Failed {
        core,
        session,
        order,
        ramp,
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    let shown = showing(core, order, ramp);
    let showing_receipt = core.show_fault(order, ramp, &shown).expect("shown");
    let (order, ramp, session) = (order.clone(), ramp.clone(), session.clone());
    let Failed { core, .. } = failed;
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-4", given).reopen(core, 1, &mut Reference);
    assert_eq!(
        core.accept_fault(&order, &ramp, &kit::customer(), &session)
            .expect("the customer accepts the showing kept before the restart"),
        Carrier::Customer
    );
    assert_eq!(
        core.reversal_carrier(&order, &ramp),
        Some(Carrier::Customer)
    );
    assert!(
        entries(&core).iter().any(|v| matches!(
            &v.what,
            What::ReversalCarrier { carrier: Recorded::Customer, showing: Some(s), .. } if *s == showing_receipt
        )),
        "the carrier rests on the showing the log took before the restart"
    );
    admitted(&core);
}

// verifies: REQ-ORD-11
#[test]
fn dispute_over_a_fault_makes_the_order_stuck() {
    for fault in [Fault::Customer, Fault::Operator] {
        let mut failed = ramp_failing("AC-4", Behaviour::failing_by(fault));
        let Failed {
            core, order, ramp, ..
        } = &mut failed;
        core.owed_reversal(order, ramp).expect("owed");
        let shown = showing(core, order, ramp);
        core.show_fault(order, ramp, &shown).expect("shown");
        let (party, other) = match fault {
            Fault::Customer => (kit::customer(), kit::operator()),
            Fault::Operator => (kit::operator(), kit::customer()),
        };
        let part = core.part_of(order).expect("a part");
        assert_eq!(state(core, order), OrderState::FirstSegmentSettled);
        assert!(!core.is_stuck(order, &part));
        assert!(
            matches!(
                core.dispute_fault(order, ramp, &other),
                Err(StepError::Reversal(ReversalError::NotTheParty))
            ),
            "only the party the showing names disputes it"
        );
        assert!(!core.is_stuck(order, &part));
        core.dispute_fault(order, ramp, &party).expect("disputed");
        assert_eq!(state(core, order), OrderState::Stuck, "{fault:?}");
        assert!(core.is_stuck(order, &part));
        assert_eq!(core.stuck_values().len(), 1, "the stuck value is held");
        assert_eq!(
            core.reversal_carrier(order, ramp),
            Some(Carrier::Provider(id(QUICK))),
            "the provider carries it while it is disputed"
        );
        core.notify().expect("notices");
        assert_eq!(
            changes(&core.notices_to(&core.operator_receiver(), order)).last(),
            Some(&("stuck_declared".to_owned(), OrderState::Stuck)),
            "the operator is warned"
        );
        assert!(
            matches!(
                core.accept_fault(order, ramp, &party, &id("unused")),
                Err(StepError::Reversal(
                    ReversalError::NoShowing
                        | ReversalError::NotAnAcceptance
                        | ReversalError::NotPermitted(_)
                ))
            ),
            "a disputed fault isn't accepted: Core's entry point asks policy, which refuses it in a session not open"
        );
        // Its reversal still completes on the stuck part, and the order stays stuck.
        let asked = core.asked_on_tick(order, ramp).expect("asked");
        assert!(asked.completed.is_some(), "{:?}", asked.why);
        assert_eq!(state(core, order), OrderState::Stuck);
        admitted(core);
    }
}

// verifies: NFR-5, INV-4
#[test]
fn refused_unknown_and_short_reversals_each_leave_the_order_stuck_with_nothing_moved_twice() {
    // A reversal that never completes leaves the segment owed, no route starts from the value, nothing moves again,
    // and the order, timed from the failure, is declared stuck once its window passes (`T-020-47`).
    for (name, behaviour, why) in [
        ("refused", Behaviour::act(Act::Refuse), NotCounted::Refused),
        (
            "unknown",
            Behaviour::act(Act::Unknown),
            NotCounted::NotConfirmed,
        ),
        (
            "short",
            Behaviour::short_by(100),
            NotCounted::NotInFull {
                stated: "990000".to_owned(),
            },
        ),
    ] {
        let mut failed = ramp_failing("AC-4", Behaviour::act(Act::Fail));
        let Failed {
            core, order, ramp, ..
        } = &mut failed;
        let moves = effects(core);
        core.owed_reversal(order, ramp).expect("owed");
        core.world().script_for(QUICK, "reversal", behaviour);
        let asked = core.asked_on_tick(order, ramp).expect("asked");
        assert!(asked.completed.is_none(), "{name}: {asked:?}");
        assert_eq!(asked.why, Some(why), "{name}");
        assert_eq!(
            segment_state(core, order, ramp),
            SegmentState::FailedReversalOwed,
            "{name}: still owed"
        );
        assert!(core.completed_reversal(order, ramp).is_none(), "{name}");
        assert_eq!(state(core, order), OrderState::FirstSegmentSettled);
        assert!(
            !matches!(
                core.recalculated_on_tick(order),
                Ok(Recalculation::Recalculated(_))
            ),
            "{name}: no route starts from value in motion, nor from a reversal owed"
        );
        core.clock.advance(7 * 86_400);
        core.tick();
        assert_eq!(
            state(core, order),
            OrderState::Stuck,
            "{name}: the owed reversal is over its window"
        );
        let _ = core.ran_on_tick(order);
        // Nothing moved twice: no move of value beyond the route's three, the withdrawal and the conversion were
        // asked once each, and no reserve was asked to pay out.
        assert_eq!(effects(core), moves, "{name}");
        assert_eq!(core.world().journal(IN).len(), 1, "{name}");
        assert_eq!(core.world().journal(EXCHANGE).len(), 1, "{name}");
        assert_eq!(core.world().journal(OUT).len(), 0, "{name}");
        // An unknown or short reversal may have moved value: it is never asked again under a fresh transaction (the
        // review of #355's round 2, H1), however long it waits.
        if name != "refused" {
            core.clock
                .advance(rutent_core_orch::reversal::DEFAULT_REVERSAL_RETRY_SECONDS);
            assert!(
                matches!(core.asked_on_tick(order, ramp), Err(StepError::NotNow(_))),
                "{name}: never asked again"
            );
        } else {
            // A refusal moved nothing, so the same undo asked again, past the cadence, is the one that happens, once.
            let again = core.asked_on_tick(order, ramp).expect("asked again");
            assert!(again.completed.is_some(), "{name}: {again:?}");
        }
        assert_eq!(effects(core), moves, "{name}");
        admitted(core);
    }
}

/// A reversal the provider refuses, leaves unknown or states short stays owed, and the order it holds the value of is
/// declared stuck once the failed segment's window passes, never before (`INV-3`'s last branch, `REQ-ORD-3`): such an
/// order doesn't rest at `FailedReversalOwed` for ever.
// verifies: INV-3, REQ-ORD-3
#[test]
fn owed_reversal_refused_short_or_unknown_past_its_window_makes_its_order_stuck() {
    use rutent_core_orch::stuck::Watch;
    for (name, behaviour) in [
        ("refused", Behaviour::act(Act::Refuse)),
        ("unknown", Behaviour::act(Act::Unknown)),
        ("short", Behaviour::short_by(100)),
    ] {
        let mut failed = ramp_failing("AC-4", Behaviour::act(Act::Fail));
        let Failed {
            core, order, ramp, ..
        } = &mut failed;
        core.owed_reversal(order, ramp).expect("owed");
        core.world().script_for(QUICK, "reversal", behaviour);
        let asked = core.asked_on_tick(order, ramp).expect("asked");
        assert!(asked.completed.is_none(), "{name}: {asked:?}");
        // The operator asks a reversal again only after the window here, so each tick reads the watch alone: Core's run on
        // the same tick asks nothing again of the refused one meanwhile.
        core.set_reversal_retry_cadence(30 * 86_400);
        // Inside its window nothing is declared: Core's own tick times it, over every order.
        let early = watched_on_tick(core, order);
        assert!(early.is_none(), "{name}: {early:?}");
        assert_eq!(
            state(core, order),
            OrderState::FirstSegmentSettled,
            "{name}"
        );
        core.clock.advance(7 * 86_400);
        let late = watched_on_tick(core, order);
        assert!(matches!(late, Some(Watch::Stuck(_))), "{name}: {late:?}");
        assert_eq!(state(core, order), OrderState::Stuck, "{name}");
        assert_eq!(
            segment_state(core, order, ramp),
            SegmentState::FailedReversalOwed,
            "{name}: still owed, and now to the stuck order's resolution"
        );
        admitted(core);
    }
}

/// An owed reversal at a tuple that never settles, with no history of its own and no time its record declares, is held
/// to the floor window on Core's own tick, and its order goes stuck past twice it: the schedule's watch, not a test's,
/// times it (`INV-3`, `REQ-ORD-29`, `T-020-63`; the milestone reviewer's check of `T-020-48`). The call is on record with
/// a basis of its own, the floor, not an advertised time nothing advertised.
// verifies: INV-3, REQ-ORD-29
#[test]
fn owed_reversal_at_a_never_settling_tuple_goes_stuck_on_cores_tick() {
    use rutent_contracts::core_internal::StuckBasis;
    use rutent_core_orch::stuck::{FLOOR_SECONDS, Watch};
    let mut failed = ramp_failing("AC-4", Behaviour::act(Act::Fail));
    let Failed {
        core, order, ramp, ..
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    core.world()
        .script_for(QUICK, "reversal", Behaviour::act(Act::Refuse));
    let asked = core.asked_on_tick(order, ramp).expect("asked");
    assert!(asked.completed.is_none(), "the reversal stays owed");
    assert!(
        core.plant_unpriced_route(order),
        "the order's record declares no settlement time"
    );
    // Inside twice the floor nothing is declared, however many ticks; it takes the schedule, not a call, to time it.
    core.clock.advance(2 * FLOOR_SECONDS - 120);
    // Core's run asks the ramp again in turn with its confirmation (`T-020-61`, item 10): it keeps refusing.
    core.world()
        .script_for(QUICK, "reversal", Behaviour::act(Act::Refuse));
    let round = core.tick();
    assert!(
        round.watched.iter().all(|w| &w.order != order),
        "still running: {:?}",
        round.watched
    );
    assert_eq!(state(core, order), OrderState::FirstSegmentSettled);
    core.clock.advance(240);
    core.world()
        .script_for(QUICK, "reversal", Behaviour::act(Act::Refuse));
    let round = core.tick();
    let called = round
        .watched
        .iter()
        .find_map(|w| match &w.found {
            Ok(Watch::Stuck(called)) if &w.order == order => Some(called.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the tick declared it stuck: {:?}", round.watched));
    assert_eq!(
        called.segment, *ramp,
        "the owed reversal's segment is the one timed"
    );
    assert_eq!(called.basis, StuckBasis::Floor);
    assert_eq!(called.figure_seconds, FLOOR_SECONDS);
    assert!(called.held_seconds > 2 * FLOOR_SECONDS, "{called:?}");
    assert_eq!(state(core, order), OrderState::Stuck);
    assert_eq!(
        segment_state(core, order, ramp),
        SegmentState::FailedReversalOwed,
        "still owed, and now to the stuck order's resolution"
    );
    // The figures behind the call are on record, with the floor as their basis.
    assert!(
        entries(core).iter().any(|v| matches!(
            &v.what,
            What::StuckCall { basis: StuckBasis::Floor, figure_seconds, .. }
                if u64::from(*figure_seconds) == FLOOR_SECONDS
        )),
        "the stuck call's figures name the floor"
    );
    admitted(core);
}

/// What the ramp's transfer, left unknown by a ramp that says later that it failed, comes to: Core's run asks the ramp,
/// which declares a status query, where it stands, and the answer, a failed result of the transfer's own transaction,
/// is kept as the ramp's statement.
fn ramp_left_unknown() -> Failed {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT]);
    core.world()
        .script_for(QUICK, "transfer", Behaviour::unknown_that_failed());
    let (order, ran) = run(&mut core, across("req-unknown", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[2].outcome, SegmentOutcome::Unknown(_)),
        "the ramp's outcome is not known: {segments:?}"
    );
    let ramp = segments[2].segment.clone();
    Failed {
        core,
        session,
        order,
        ramp,
    }
}

/// Another provider's statement about the ramp's transfer, as the exchange of the route would make it: of another
/// maker than the ramp, so it states nothing of the move itself and only backs a confirmation.
fn by_another_party(core: &mut Core, order: &Id, ramp: &Id) -> Vec<u8> {
    by_maker(core, order, ramp, OUT)
}

/// The kept result of `ramp`, restated and signed by `maker`.
fn by_maker(core: &mut Core, order: &Id, ramp: &Id, maker: &str) -> Vec<u8> {
    let kept = core.kept_result(order, ramp).expect("kept");
    let mut word: serde_json::Value = serde_json::from_slice(&kept).expect("JSON");
    word["maker"] = maker.into();
    word["made_at"] = core.clock.timestamp().as_str().into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(maker));
    serde_json::to_vec(&word).unwrap()
}

/// Core's schedule declares the order stuck past its time and reports the failure the provider stated, its own answer
/// to Core's status question as Core kept it, to the stuck mover; another actor confirms it with another maker's
/// statement: the segment ends failed. No test watches the order or hands an answer in (`T-020-48`, the review's S4).
fn ended_failed(core: &mut Core, order: &Id, ramp: &Id) {
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert!(
        round.watched.iter().any(|w| &w.order == order
            && matches!(w.found, Ok(rutent_core_orch::stuck::Watch::Stuck(_)))),
        "the tick declared it stuck: {:?}",
        round.watched
    );
    let report = round
        .reported
        .iter()
        .find_map(|r| r.taken.as_ref().ok().map(|v| (*v, r.statement.clone())))
        .unwrap_or_else(|| panic!("the mover's report was taken: {:?}", round.reported));
    assert!(core.is_unknown(order, ramp), "reported, not yet confirmed");
    let other = by_another_party(core, order, ramp);
    // A person at another desk than the reporter's, whom policy lets confirm an outcome.
    let confirmer = rutent_contracts::core_internal::Actor {
        party: id("desk-b"),
        acts: id("bob"),
        role: rutent_contracts::core_internal::Role::Operator,
        kind: rutent_contracts::core_internal::ActorKind::Person,
    };
    {
        let mut registers = core.registers();
        registers.list(&rutent_contracts::core_internal::Actor {
            party: kit::operator().party,
            acts: id("desk-b"),
            role: rutent_contracts::core_internal::Role::Operator,
            kind: rutent_contracts::core_internal::ActorKind::Component,
        });
        registers.list(&confirmer);
        registers.permit(
            &confirmer,
            rutent_core_authz::roles::Permission::ConfirmOutcome,
        );
    }
    let moved = core
        .confirm_reported_failure(order, ramp, &confirmer, (report.0, &report.1), &other)
        .expect("another actor confirms it");
    assert!(
        matches!(moved, rutent_core_orch::stuck::Moved::CarriedOut { .. }),
        "{moved:?}"
    );
}

/// How many questions of the status of a segment Core's log holds an effect of.
fn status_asks(core: &Core) -> usize {
    entries(core)
        .iter()
        .filter(|v| {
            matches!(
                v.what,
                What::Effect {
                    action: Action::AskStatus { .. },
                    ..
                }
            )
        })
        .count()
}

/// A segment the run left unknown, at a provider that declares a status query, is asked where it stands by Core's own
/// run, under a transaction of Core's own; the provider answers that its transfer failed, and the answer is kept as
/// the provider's statement of the segment's transaction (`REQ-ORD-1`, `T-020-47`).
// verifies: REQ-ORD-1
#[test]
fn segment_left_unknown_is_asked_its_status_and_ends_failed_on_the_providers_answer() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    let asked = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put");
    let receipt = asked.answer.clone().expect("the answer was kept");
    assert_eq!(status_asks(&core), 1);
    // The answer is the ramp's own result of the transfer's transaction, and it says the transfer failed.
    let bytes = core.kept_result(&order, &ramp).expect("kept");
    let kept: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
    assert_eq!(kept["maker"], QUICK);
    assert_eq!(kept["statement"]["kind"], "transfer");
    assert_eq!(kept["statement"]["outcome"]["status"], "failed", "{kept}");
    assert_ne!(
        kept["statement"]["transaction"].as_str(),
        Some(asked.transaction.as_str()),
        "it is about the transfer's transaction, not the question's own"
    );
    // The entry is the log's, about the order and the segment.
    assert!(core.log().entries().iter().any(|(r, e)| {
        *r == receipt
            && matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                if s.about.as_ref().and_then(|a| a.segment.as_ref()) == Some(&ramp))
    }));
    // Asked once: a run again asks no more.
    core.ran_on_tick(&order).expect("runs again");
    assert_eq!(status_asks(&core), 1);
    // Core only keeps the answer, and moves nothing: the segment is unknown still. It ends failed on the provider's
    // answer through the stuck mover: the schedule reports it, another actor confirms it (`AC-6`, `T-020-48`).
    assert!(core.is_unknown(&order, &ramp));
    ended_failed(&mut core, &order, &ramp);
    assert_eq!(
        segment_state(&core, &order, &ramp),
        SegmentState::FailedReversalOwed,
        "the segment ended failed, its reversal owed"
    );
    admitted(&core);
}

/// Core's answer to a status question moves nothing: the segment is as it was, unknown, no input or evidence is
/// recorded on the answer, no move of value follows it, and the order stays where it was (`INV-4`).
// verifies: INV-4
#[test]
fn status_answer_moves_nothing() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    let asked = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put");
    assert!(asked.answer.is_some());
    assert_eq!(
        effects(&core),
        3,
        "the withdrawal, the conversion and the transfer, and no more"
    );
    assert_eq!(
        segment_state(&core, &order, &ramp),
        SegmentState::OutcomeUnknown
    );
    assert!(matches!(
        core.followed(&order).expect("followed").parts[0].segments[2].state,
        SegmentState::OutcomeUnknown
    ));
    assert_eq!(state(&mut core, &order), OrderState::FirstSegmentSettled);
    // No input follows the question's effect but its own result: nothing the state machine is fed.
    let log = entries(&core);
    let asking = log
        .iter()
        .position(|v| {
            matches!(
                v.what,
                What::Effect {
                    action: Action::AskStatus { .. },
                    ..
                }
            )
        })
        .expect("the question's effect");
    assert!(
        log[asking..]
            .iter()
            .all(|v| !matches!(v.what, What::Input { .. } | What::Evidence { .. })),
        "nothing moved on the answer: {:?}",
        &log[asking..]
    );
    admitted(&core);
}

/// A segment still unknown is asked its status again by Core's schedule, at its provider's cadence and no sooner: the
/// run asked once, the schedule asks again under a fresh transaction once the cadence has passed, and what the provider
/// answers is the result it gave, held, so nothing new is kept and nothing moves (`REQ-ORD-1`, `T-020-48`).
// verifies: REQ-ORD-1
#[test]
fn unknown_segment_is_asked_again_at_its_providers_cadence() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    assert_eq!(status_asks(&core), 1, "the run asked once");
    let first = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put");
    core.set_status_cadence(QUICK, 600);
    let effects_before = effects(&core);
    let results_before = core.log().entries().len();
    // Not due: its provider's cadence counts from the question the run put.
    assert!(core.tick().statuses.is_empty(), "not due yet");
    core.clock.advance(599);
    assert!(core.tick().statuses.is_empty(), "599 seconds is not 600");
    assert_eq!(status_asks(&core), 1);
    // Due: asked again, under a fresh transaction, and what comes of it is held.
    core.clock.advance(1);
    let round = core.tick();
    assert_eq!(round.statuses.len(), 1, "{:?}", round.statuses);
    let again = &round.statuses[0];
    assert_eq!(
        (&again.unknown.order, &again.unknown.segment),
        (&order, &ramp)
    );
    assert!(again.asked.is_ok(), "{again:?}");
    assert_eq!(status_asks(&core), 2);
    assert_ne!(
        core.status_asked(&order, &ramp)
            .and_then(|a| a.as_ref().ok())
            .map(|a| a.transaction.clone()),
        Some(first.transaction.clone()),
        "a fresh transaction of Core's own"
    );
    assert_eq!(
        again.kept, first.answer,
        "the provider's answer is the result it gave, held: the one entry"
    );
    // Nothing moved on it, and the segment is as it was.
    assert_eq!(effects(&core), effects_before, "no value moves");
    assert!(core.is_unknown(&order, &ramp));
    assert!(core.log().entries().len() > results_before);
    // And not again before its cadence has passed once more.
    core.clock.advance(599);
    assert!(core.tick().statuses.is_empty());
    core.clock.advance(1);
    assert_eq!(core.tick().statuses.len(), 1);
    assert_eq!(status_asks(&core), 3);
    admitted(&core);
}

/// What a provider says of a stuck move, kept from Core's status question, reaches the move's mover: the schedule
/// hands the kept statement to the stuck mover's report, so a segment its provider says failed is reported, not left
/// unknown until its window. Nothing is settled by it until another actor confirms (`REQ-ORD-1`, `AC-6`, `T-020-48`).
// verifies: REQ-ORD-1, AC-6
#[test]
fn segment_its_provider_says_failed_is_reported_to_the_stuck_mover_through_the_schedule() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    let reports = |core: &Core| {
        entries(core)
            .iter()
            .filter(|v| matches!(v.what, What::ReportOutcome { .. }))
            .count()
    };
    let kept_of_the_ramp = |core: &Core| {
        core.log()
            .entries()
            .iter()
            .filter(|(_, e)| {
                matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                    if s.about.as_ref().and_then(|a| a.segment.as_ref()) == Some(&ramp))
            })
            .count()
    };
    // The provider's own answer to the question Core put when the run left the segment unknown, as Core kept it.
    let answer = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put")
        .answer
        .expect("the ramp answered");
    // Not stuck yet: nothing is reported, whatever the provider said.
    assert!(core.tick().reported.is_empty());
    let kept_before = kept_of_the_ramp(&core);
    // Past its time the tick declares it stuck and hands the provider's own answer to the mover's report.
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    let taken: Vec<_> = round.reported.iter().filter(|r| r.taken.is_ok()).collect();
    assert_eq!(taken.len(), 1, "{:?}", round.reported);
    assert_eq!(taken[0].unknown.segment, ramp);
    assert_eq!(
        taken[0].statement, answer,
        "the report rests on the provider's own answer, the entry Core kept"
    );
    assert_eq!(
        kept_of_the_ramp(&core),
        kept_before,
        "handed on, it is kept once: no second entry of the same statement"
    );
    assert_eq!(reports(&core), 1, "the log holds the mover's report");
    // The report settles nothing: the move is unknown until another actor confirms.
    assert!(core.is_unknown(&order, &ramp));
    // Told once: a later tick takes none again.
    core.clock.advance(60);
    assert!(core.tick().reported.iter().all(|r| r.taken.is_err()));
    assert_eq!(reports(&core), 1);
    admitted(&core);
}

/// What a provider says of a stuck move, kept, reaches the move's mover whichever way it says it went: a kept answer that
/// says the move settled is reported as done, as one that says it failed is reported as failed (`REQ-ORD-1`, `AC-6`,
/// `T-020-48`). Nothing is settled by it until another actor confirms it: once the part is stuck, Core's own status
/// question settles nothing by itself, however it grades (#634's ruling: only a part that isn't stuck settles on its
/// graded answer).
// verifies: REQ-ORD-1, AC-6
#[test]
fn segment_its_provider_says_settled_is_reported_to_the_stuck_mover_through_the_schedule() {
    let (mut core, session) = core_with("AC-5", &[RESERVE]);
    let order = accepted(
        &mut core,
        within("req-says-settled", &session, AMOUNT, RESERVE, OTHER),
    );
    core.world()
        .script_for(RESERVE, "deposit", Behaviour::late());
    // The run's own question goes unanswered, and the schedule asks again only after the part is stuck.
    core.world()
        .script_for(RESERVE, "status_query", Behaviour::act(Act::Refuse));
    core.set_status_cadence(RESERVE, 3 * kit::DECLARED);
    let ran = core.ran_on_tick(&order).expect("the order ran");
    let deposit = segments_of(&ran)[1].segment.clone();
    assert!(core.is_unknown(&order, &deposit));
    assert!(
        core.kept_result(&order, &deposit).is_none(),
        "nothing kept yet"
    );
    let outcomes = |core: &Core| -> Vec<rutent_contracts::core_internal::MoveOutcome> {
        entries(core)
            .iter()
            .filter_map(|v| match &v.what {
                What::ReportOutcome { request, .. } => Some(request.outcome),
                _ => None,
            })
            .collect()
    };
    // Past its time the tick declares it stuck, the provider not asked again yet.
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert!(round.statuses.is_empty(), "{:?}", round.statuses);
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    assert!(outcomes(&core).is_empty());
    // Asked at its cadence, the reserve says the deposit settled: the stuck part's move is reported as done, and settled
    // by nothing yet.
    core.clock.advance(kit::DECLARED);
    let round = core.tick();
    let asked = round
        .statuses
        .iter()
        .find(|s| s.unknown.segment == deposit)
        .expect("asked again");
    assert!(asked.kept.is_some(), "{asked:?}");
    let word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(&order, &deposit).expect("kept")).expect("JSON");
    assert_eq!(
        word["statement"]["outcome"]["status"], "succeeded",
        "{word}"
    );
    assert!(
        round.reported.iter().any(|r| r.taken.is_ok()),
        "{:?}",
        round.reported
    );
    assert_eq!(
        outcomes(&core),
        [rutent_contracts::core_internal::MoveOutcome::Done],
        "reported as done"
    );
    assert!(core.is_unknown(&order, &deposit), "settled by nothing yet");
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    assert_eq!(
        settled_inputs(&core, &deposit),
        0,
        "no segment_settled without the confirmation"
    );
    admitted(&core);
}

/// How many `segment_settled` inputs of `segment` the log holds.
fn settled_inputs(core: &Core, segment: &Id) -> usize {
    entries(core)
        .iter()
        .filter(|v| {
            matches!(&v.what, What::Input { input }
                if input.subject.segment.as_ref().map(|s| s.as_str()) == Some(segment.as_str())
                    && matches!(input.observed, rutent_contracts::state_machine::Observed::SegmentSettled { .. }))
        })
        .count()
}

/// Whether the log holds a stuck declaration of `order` or the figures of a stuck call on it.
fn declared_stuck(core: &Core, order: &Id) -> bool {
    entries(core).iter().any(|v| match &v.what {
        What::Input { input } => {
            input.subject.order.as_str() == order.as_str()
                && matches!(
                    input.observed,
                    rutent_contracts::state_machine::Observed::StuckDeclared { .. }
                )
        }
        What::StuckCall { order: o, .. } => o == order,
        _ => false,
    })
}

/// How many results, `done`, the log holds of the move of `segment`: its effect's final result.
fn done_moves(core: &Core, segment: &Id) -> usize {
    let moves: Vec<_> = core
        .log()
        .entries()
        .iter()
        .filter(|(_, e)| {
            matches!(e, rutent_contracts::core_internal::Entry::Verified(v)
                if matches!(&v.what, What::Effect { action: Action::MoveValue { segment: s, .. }, .. } if s == segment))
        })
        .map(|(r, _)| r.clone())
        .collect();
    entries(core)
        .iter()
        .filter(|v| {
            v.outcome == rutent_contracts::core_internal::Outcome::Done {}
                && matches!(&v.what, What::Result { effect } if moves.contains(effect))
        })
        .count()
}

/// The order across the joined providers, its ramp's transfer answered outcome unknown, and the ramp's answer to the
/// question the run puts right after refused: nothing kept, so the schedule's question at its cadence is the first the
/// ramp answers. The ramp declares a status query, and its answer, when it gives one, is that the transfer settled.
fn ramp_unknown_then_answering(name: &str, behaviour: Behaviour) -> Failed {
    ramp_unknown_then_answering_by(QUICK, name, behaviour)
}

/// As [`ramp_unknown_then_answering`], the ramp `ramp_provider`'s.
fn ramp_unknown_then_answering_by(ramp_provider: &str, name: &str, behaviour: Behaviour) -> Failed {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, ramp_provider, OUT]);
    core.world()
        .script_for(ramp_provider, "transfer", behaviour);
    core.world()
        .script_for(ramp_provider, "status_query", Behaviour::act(Act::Refuse));
    let (order, ran) = run(&mut core, across(name, &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[2].outcome, SegmentOutcome::Unknown(_)),
        "the ramp's outcome is not known: {segments:?}"
    );
    assert_eq!(segments.len(), 3, "nothing is handed over after it yet");
    let ramp = segments[2].segment.clone();
    let asked = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("the run asked")
        .expect("the question was put");
    assert!(asked.answer.is_none(), "the run's question kept nothing");
    core.set_status_cadence(ramp_provider, 10);
    Failed {
        core,
        session,
        order,
        ramp,
    }
}

/// Core's schedule asks the ramp again at its cadence, on the first tick it is due, and takes what it answers on the
/// segment's own path.
fn asked_again(core: &mut Core, ramp: &Id) -> rutent_core_orch::schedule::StatusTried {
    for _ in 0..6 {
        core.clock.advance(10);
        if let Some(tried) = core
            .tick()
            .statuses
            .into_iter()
            .find(|s| &s.unknown.segment == ramp)
        {
            return tried;
        }
    }
    panic!("the ramp was asked again")
}

/// A segment its provider answered outcome unknown, and then, to Core's own status question, settled, with evidence at
/// its tuple's floor, settles on that answer, as a settlement on the provider's result does: `segment_settled` and the
/// move's final result, `done`, with no report and no second actor; the order goes on to its next segment by itself,
/// and the stuck clock declares nothing (#634). It fails at the base commit: there the answer was only kept, and the
/// part went stuck.
// verifies: REQ-ORD-1, REQ-ORD-33, INV-4
#[test]
fn segment_its_provider_says_settled_to_cores_status_question_settles_and_the_order_goes_on() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-answer-settles", Behaviour::act(Act::Unknown));
    assert_eq!(effects(&core), 3);
    let tried = asked_again(&mut core, &ramp);
    assert!(tried.kept.is_some(), "{tried:?}");
    assert!(
        !core.is_unknown(&order, &ramp),
        "settled on the answer: {tried:?}"
    );
    assert_eq!(segment_state(&core, &order, &ramp), SegmentState::Settled);
    assert_eq!(settled_inputs(&core, &ramp), 1);
    assert_eq!(done_moves(&core, &ramp), 1, "the move's final result");
    assert!(
        !entries(&core).iter().any(|v| matches!(
            v.what,
            What::ReportOutcome { .. } | What::ConfirmOutcome { .. }
        )),
        "no report and no confirmation"
    );
    // The order goes on by itself: the next tick hands the deposit over.
    core.tick();
    assert_eq!(effects(&core), 4, "the deposit was handed over");
    // Past twice the declared time, nothing is stuck.
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    assert!(
        !declared_stuck(&core, &order),
        "no stuck call or declaration"
    );
    assert_ne!(state(&mut core, &order), OrderState::Stuck);
    assert_eq!(settled_inputs(&core, &ramp), 1, "settled once");
    admitted(&core);
}

/// An answer to Core's status question that says the move settled, but grades below the evidence floor the operator set on
/// the segment's tuple, settles nothing: the segment stays unknown, and its part goes stuck past its time, as before
/// (#634).
// verifies: REQ-ORD-1, REQ-ORD-39, INV-4
#[test]
fn status_answer_below_its_tuples_evidence_floor_settles_nothing_and_the_part_goes_stuck() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering(
        "req-answer-below-floor",
        Behaviour {
            act: Act::Unknown,
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    // The operator raises the floor on the ramp's tuples once its segment was handed over: its word alone is below it.
    floor_on_the_ramp(&mut core, EvidenceGrade::PublicRecord);
    let tried = asked_again(&mut core, &ramp);
    assert!(tried.kept.is_some(), "{tried:?}");
    let word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(&order, &ramp).expect("kept")).expect("JSON");
    assert_eq!(
        word["statement"]["outcome"]["status"], "succeeded",
        "{word}"
    );
    assert!(
        core.is_unknown(&order, &ramp),
        "it settled nothing: {tried:?}"
    );
    assert_eq!(settled_inputs(&core, &ramp), 0);
    assert_eq!(done_moves(&core, &ramp), 0);
    assert_eq!(effects(&core), 3, "nothing more is handed over");
    // Past its time, the part goes stuck as before.
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    assert!(declared_stuck(&core, &order));
    assert!(core.is_unknown(&order, &ramp));
    admitted(&core);
}

/// Core restarts between the provider's unknown answer and its settled answer to Core's status question: the reopened
/// Core asks at the cadence the log holds, settles the segment on the answer once, and the order goes on; later ticks
/// settle nothing again (#634, `NFR-6`).
// verifies: REQ-ORD-1, NFR-6, INV-4
#[test]
fn segment_settles_on_its_status_answer_after_core_reopens_exactly_once() {
    let Failed {
        core, order, ramp, ..
    } = ramp_unknown_then_answering("req-answer-after-reopen", Behaviour::act(Act::Unknown));
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-5", given).reopen(core, 1, &mut Reference);
    core.set_status_cadence(QUICK, 10);
    assert!(
        core.is_unknown(&order, &ramp),
        "still unknown after the restart"
    );
    let tried = asked_again(&mut core, &ramp);
    assert!(
        !core.is_unknown(&order, &ramp),
        "settled on the answer after the restart: {tried:?}"
    );
    for _ in 0..3 {
        core.clock.advance(10);
        let round = core.tick();
        assert!(
            round.statuses.iter().all(|s| s.unknown.segment != ramp),
            "a settled segment is asked no more"
        );
    }
    assert_eq!(settled_inputs(&core, &ramp), 1, "settled once");
    assert_eq!(done_moves(&core, &ramp), 1, "one final result");
    assert_eq!(effects(&core), 4, "the deposit was handed over once");
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    assert!(!declared_stuck(&core, &order));
    admitted(&core);
}

/// The operator's evidence floor on each of the ramp's tuples, set to `grade`.
fn floor_on_the_ramp(core: &mut Core, grade: rutent_contracts::provider_role::EvidenceGrade) {
    floor_on(core, QUICK, grade);
}

/// As [`floor_on_the_ramp`], on `provider`'s tuples.
fn floor_on(
    core: &mut Core,
    provider: &str,
    grade: rutent_contracts::provider_role::EvidenceGrade,
) {
    let tuples: Vec<_> = core
        .installed
        .iter()
        .filter(|one| one.advertisement.statement().statement.provider == provider)
        .flat_map(|one| rutent_prov::catalogue::tuples_of(&one.advertisement.statement().statement))
        .collect();
    assert!(!tuples.is_empty());
    for tuple in tuples {
        core.set_evidence_floor(tuple, grade);
    }
}

/// Puts on the public network the movements `provider`'s operation, the last it left unrecorded
/// ([`Behaviour::unrecorded`]), says it made: its proof reaches the network after its answer, as an indexer catching up
/// would show it.
fn movement_made_public(core: &mut Core, provider: &str, order: &Id, segment: &Id) {
    let word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(order, segment).expect("kept")).expect("JSON");
    let operation = core
        .world()
        .journal(provider)
        .iter()
        .rev()
        .find(|e| e.behaviour.unrecorded)
        .expect("the operation in its books")
        .operation
        .statement
        .clone();
    let advertisement = core
        .installed
        .iter()
        .find(|one| one.advertisement.statement().statement.provider == provider)
        .expect("installed")
        .advertisement
        .statement()
        .statement
        .clone();
    let movements = rutent_conformance::sim::movements_made(
        &operation,
        &word["statement"],
        Some(&advertisement),
    );
    assert!(!movements.is_empty(), "{word}");
    for movement in &movements {
        assert_eq!(core.world().record_movement(movement), None);
    }
}

/// The reserve's deposit, outcome unknown, its movement not on the public network yet; the run's own status question
/// refused, so the schedule's at its cadence is the first it answers; the floor on the reserve's tuples a public record.
fn deposit_unknown_its_proof_not_public(name: &str) -> (Core, Id, Id) {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut core, session) = core_with("AC-5", &[RESERVE]);
    let order = accepted(&mut core, within(name, &session, AMOUNT, RESERVE, OTHER));
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            act: Act::Unknown,
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    core.world()
        .script_for(RESERVE, "status_query", Behaviour::act(Act::Refuse));
    let ran = core.ran_on_tick(&order).expect("the order ran");
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[1].outcome, SegmentOutcome::Unknown(_)),
        "{segments:?}"
    );
    let deposit = segments[1].segment.clone();
    let tuples: Vec<_> = core
        .installed
        .iter()
        .filter(|one| one.advertisement.statement().statement.provider == RESERVE)
        .flat_map(|one| rutent_prov::catalogue::tuples_of(&one.advertisement.statement().statement))
        .collect();
    for tuple in tuples {
        core.set_evidence_floor(tuple, EvidenceGrade::PublicRecord);
    }
    core.set_status_cadence(RESERVE, 10);
    (core, order, deposit)
}

/// An answer to Core's status question that says settled, whose public record isn't on the network yet, has its grading
/// deferred: it settles nothing and waits, held in flight; asked again once its movement is public, it grades at the
/// floor and the segment settles on it, once (#634, `REQ-ORD-33`, #637's review, items 2 and 4).
// verifies: REQ-ORD-1, REQ-ORD-33, REQ-ORD-39
#[test]
fn status_answer_whose_proof_is_not_public_yet_waits_then_settles_once_it_is() {
    let (mut core, order, deposit) = deposit_unknown_its_proof_not_public("req-proof-later");
    let first = asked_again(&mut core, &deposit);
    assert!(first.kept.is_some(), "{first:?}");
    assert!(
        matches!(&first.settled, Some(Err(why)) if why.starts_with("Waits")),
        "{first:?}"
    );
    assert!(core.is_unknown(&order, &deposit));
    assert_eq!(settled_inputs(&core, &deposit), 0);
    movement_made_public(&mut core, RESERVE, &order, &deposit);
    let second = asked_again(&mut core, &deposit);
    assert!(matches!(second.settled, Some(Ok(_))), "{second:?}");
    assert!(!core.is_unknown(&order, &deposit));
    assert_eq!(settled_inputs(&core, &deposit), 1);
    assert_eq!(done_moves(&core, &deposit), 1);
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    assert!(!declared_stuck(&core, &order));
    assert_eq!(settled_inputs(&core, &deposit), 1, "settled once");
    admitted(&core);
}

/// An answer that says the move failed settles nothing on this path: it is kept, and the segment stays unknown until
/// its part goes stuck and the move is reported and confirmed, as before (#634).
// verifies: REQ-ORD-1, AC-6
#[test]
fn status_answer_saying_failed_settles_nothing() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-answer-says-failed", Behaviour::unknown_that_failed());
    let tried = asked_again(&mut core, &ramp);
    assert!(tried.kept.is_some(), "{tried:?}");
    let word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(&order, &ramp).expect("kept")).expect("JSON");
    assert_eq!(word["statement"]["outcome"]["status"], "failed", "{word}");
    assert_eq!(tried.settled, None, "{tried:?}");
    assert!(core.is_unknown(&order, &ramp));
    assert_eq!(settled_inputs(&core, &ramp), 0);
    assert_eq!(effects(&core), 3, "nothing more is handed over");
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    admitted(&core);
}

/// The nested result of each answer to Core's status question changed by `change` and signed anew by `signer`, and the
/// answer signed anew by the ramp.
fn nested_changed(
    world: &rutent_scenarios::sim::SimWorld,
    bytes: Vec<u8>,
    signer: &str,
    change: impl FnOnce(&mut serde_json::Value),
) -> Vec<u8> {
    let mut answer: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
    let nested = &mut answer["statement"]["outcome"]["result"];
    assert!(nested.is_object(), "{answer}");
    change(nested);
    assert!(world.sign_as(signer, nested));
    assert!(world.sign_as(QUICK, &mut answer));
    serde_json::to_vec(&answer).expect("JSON")
}

fn of_another_transaction(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    nested_changed(world, bytes, QUICK, |r| {
        r["statement"]["transaction"] = "tx-of-another-segment".into();
    })
}

fn of_another_provider(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    nested_changed(world, bytes, OUT, |r| r["maker"] = OUT.into())
}

fn giving_out_more_than_it_took_in(
    world: &rutent_scenarios::sim::SimWorld,
    bytes: Vec<u8>,
) -> Vec<u8> {
    nested_changed(world, bytes, QUICK, |r| {
        let took = r["statement"]["outcome"]["amount_in"]
            .as_str()
            .expect("an amount in")
            .to_owned();
        r["statement"]["outcome"]["amount_out"] = format!("{took}0").into();
    })
}

fn charging_in_another_asset(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    nested_changed(world, bytes, QUICK, |r| {
        r["statement"]["outcome"]["fee"]["asset"] = "EUR".into();
    })
}

/// An answer to Core's status question that says settled, but about another transaction, as another provider, or with
/// amounts or an asset that don't check, settles nothing: the segment stays unknown, with no `segment_settled` and no
/// final result (#634, `REQ-ORD-1`).
// verifies: REQ-ORD-1, INV-4
#[test]
fn status_answer_of_another_transaction_provider_amount_or_asset_settles_nothing() {
    let changes: [(&str, rutent_scenarios::assembly::StatusAnswerChange); 4] = [
        ("another-transaction", of_another_transaction),
        ("another-provider", of_another_provider),
        ("more-out-than-in", giving_out_more_than_it_took_in),
        ("another-asset", charging_in_another_asset),
    ];
    for (name, change) in changes {
        let Failed {
            mut core,
            order,
            ramp,
            ..
        } = ramp_unknown_then_answering(&format!("req-{name}"), Behaviour::act(Act::Unknown));
        core.faults.status_answer = Some(change);
        let tried = asked_again(&mut core, &ramp);
        assert!(tried.asked.is_ok(), "{name}: {tried:?}");
        // Each stops at its own check: an answer about another transaction isn't kept for the segment; another
        // provider's word is kept and says nothing of it; amounts or an asset that don't check aren't counted.
        let stopped = match name {
            "another-transaction" => tried.kept.is_none() && tried.settled.is_none(),
            "another-provider" => tried.kept.is_some() && tried.settled.is_none(),
            _ => {
                tried.kept.is_some()
                    && matches!(&tried.settled, Some(Err(why)) if why.contains("NotCounted"))
            }
        };
        assert!(stopped, "{name}: {tried:?}");
        assert!(core.is_unknown(&order, &ramp), "{name}: {tried:?}");
        assert_eq!(settled_inputs(&core, &ramp), 0, "{name}");
        assert_eq!(done_moves(&core, &ramp), 0, "{name}");
        assert_eq!(effects(&core), 3, "{name}: nothing more is handed over");
        admitted(&core);
    }
}

/// The run's own status question, put right after the provider answered outcome unknown, settles the segment where its
/// answer says settled and grades: the run's question is the first path to it, before any the schedule asks (#634).
// verifies: REQ-ORD-1, REQ-ORD-33
#[test]
fn status_answer_to_the_runs_own_question_settles_the_segment() {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT]);
    core.world()
        .script_for(QUICK, "transfer", Behaviour::act(Act::Unknown));
    let (order, ran) = run(&mut core, across("req-run-asks", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[2].outcome, SegmentOutcome::Unknown(_)),
        "the transfer answered outcome unknown: {segments:?}"
    );
    let ramp = segments[2].segment.clone();
    let asked = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("the run asked")
        .expect("the question was put");
    assert!(asked.answer.is_some(), "the run's question was answered");
    assert!(
        !core.is_unknown(&order, &ramp),
        "settled on the run's own question"
    );
    assert_eq!(settled_inputs(&core, &ramp), 1);
    assert_eq!(done_moves(&core, &ramp), 1);
    core.tick();
    assert_eq!(effects(&core), 4, "the deposit was handed over");
    admitted(&core);
}

/// Core stops right after it recorded `segment_settled` on the provider's answer to its status question, before the
/// move's final result: the reopened Core reads the segment settled, settles nothing a second time, appends no second
/// final result, and the order goes on, never stuck (#634, `NFR-6`, #637's review, item 4).
// verifies: REQ-ORD-1, NFR-6, INV-4
#[test]
fn segment_settled_on_its_status_answer_then_stopped_before_its_final_result_ends_once_after_reopen()
 {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-stopped-before-done", Behaviour::act(Act::Unknown));
    rutent_scenarios::harness::plant(
        &mut core,
        &rutent_scenarios::harness::Fault::CrashAfterRecord {
            call: "input",
            nth: 0,
        },
    );
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        asked_again(&mut core, &ramp)
    }));
    assert!(crashed.is_err(), "the crash stopped Core");
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-5", given).reopen(core, 1, &mut Reference);
    // What the stopped Core's log store took is what the reopened one reads.
    assert_eq!(
        settled_inputs(&core, &ramp),
        1,
        "segment_settled is in the log"
    );
    assert_eq!(done_moves(&core, &ramp), 0, "its final result is not");
    core.set_status_cadence(QUICK, 10);
    for _ in 0..6 {
        core.clock.advance(10);
        core.tick();
    }
    assert_eq!(settled_inputs(&core, &ramp), 1, "settled once");
    // Never a second final result. The reopened Core reads the segment settled from the log and doesn't append the
    // move's `done` (nor its fee records) that the stopped Core never got to: the gap any settlement stopped between
    // its `segment_settled` and its result shares (`settle_on`'s order of appends), not this path's own.
    assert!(done_moves(&core, &ramp) <= 1, "never a second final result");
    assert!(!core.is_unknown(&order, &ramp));
    assert_eq!(effects(&core), 4, "the deposit was handed over once");
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    assert!(!declared_stuck(&core, &order));
    admitted(&core);
}

/// A segment Core asked the status of while it was unknown is not asked again by a Core that reopened on the log: the
/// log holds the question's effect and its result (`T-020-47`).
// verifies: REQ-ORD-1
#[test]
fn unknown_segment_already_asked_is_not_asked_again_after_core_reopens() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    assert_eq!(status_asks(&core), 1);
    // The schedule's own question again is held off: what this shows is the run's own step after a reopen.
    core.set_status_cadence(QUICK, u64::MAX);
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-5", given).reopen(core, 1, &mut Reference);
    assert!(
        core.is_unknown(&order, &ramp),
        "the reopened Core still holds the move unknown"
    );
    // The reopened Core takes it up on its tick.
    let round = core.tick();
    assert!(
        round
            .runs
            .parts
            .iter()
            .all(|p| p.asked.is_empty() && p.carried_on.is_empty()),
        "{:?}",
        round.runs
    );
    admitted(&core);
}

/// The schedule's own state survives a restart: a provider asked where a segment stands is not asked again by the first
/// tick of a Core that reopened, until its cadence has passed from the question the log holds (`NFR-6`, `REQ-ORD-1`,
/// `T-020-63`; the milestone reviewer's check of `T-020-48`). A schedule that forgot it would press every provider again
/// at each restart.
// verifies: NFR-6
#[test]
fn first_tick_after_a_restart_keeps_each_providers_ask_cadence() {
    use rutent_core_orch::schedule::Job;
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    // The step that left the ramp unknown asked its provider once, now; its cadence is ten minutes.
    core.set_status_cadence(QUICK, 600);
    assert_eq!(status_asks(&core), 1);
    core.clock.advance(100);
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-5", given).reopen(core, 1, &mut Reference);
    assert!(
        core.is_unknown(&order, &ramp),
        "still unknown after the restart"
    );
    // The reopened Core's first tick runs every job, the status question's among them, and presses nobody.
    let round = core.tick();
    assert!(round.did(Job::StatusAsks));
    assert!(
        round.statuses.is_empty(),
        "asked a hundred seconds ago: {:?}",
        round.statuses
    );
    assert_eq!(status_asks(&core), 1);
    // Ten minutes from the question the log holds, it is asked again, once.
    core.clock.advance(500);
    assert!(core.tick().statuses.is_empty(), "599 seconds on, not yet");
    core.clock.advance(1);
    // Due again from the question the log holds, as the first tick would have asked it had the schedule forgotten. The
    // question is put: a reopened Core holds the unknown segment answered as the Core that ran on did (`T-020-61`), so it
    // is asked once and then waits its cadence again, never pressed each tick.
    let round = core.tick();
    assert_eq!(round.statuses.len(), 1, "{:?}", round.statuses);
    assert_eq!(round.statuses[0].unknown.segment, ramp);
    assert!(round.statuses[0].asked.is_ok(), "{:?}", round.statuses[0]);
    assert!(
        core.tick().statuses.is_empty(),
        "not again before its cadence"
    );
    assert_eq!(status_asks(&core), 2);
    admitted(&core);
}

/// What Core keeps of a segment's result after its status question is that one answer: another statement of the segment's
/// result handed to it later, made at another time, is the same result held, never a second result statement for the
/// segment (`INV-4`, `T-020-47`).
// verifies: INV-4
#[test]
fn status_answer_is_never_a_second_result_statement_for_its_segment() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    let asked = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put");
    let receipt = asked.answer.expect("the answer was kept");
    let results = |core: &Core| {
        core.log()
            .entries()
            .iter()
            .filter(|(_, e)| {
                matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                    if s.what.statement.as_str().ends_with("result")
                        && s.about.as_ref().and_then(|a| a.segment.as_ref()) == Some(&ramp)
                        && s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(&order))
            })
            .count()
    };
    let before = results(&core);
    // The provider's result as it would come again, made at another time.
    let kept = core.kept_result(&order, &ramp).expect("kept");
    let mut value: serde_json::Value = serde_json::from_slice(&kept).expect("JSON");
    value["made_at"] = "2026-11-06T15:04:06Z".into();
    let again = serde_json::to_vec(&value).expect("JSON");
    assert_ne!(again, kept);
    let second = core
        .late_delivery(&order, &ramp, &again)
        .expect("taken as what is held");
    assert_eq!(second, receipt, "the one result, the one entry");
    assert_eq!(results(&core), before, "no second result statement");
    admitted(&core);
}

/// A later statement of another body than the result Core's status question brought is kept beside it, a further
/// statement that moves nothing: the log holds what the provider said twice (`REQ-AUD-2`, `REQ-AUD-5`, `INV-4`,
/// `T-020-47`).
// verifies: INV-4, REQ-AUD-5
#[test]
fn status_answer_and_a_later_statement_of_another_body_are_both_kept_and_move_nothing() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    let asked = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put");
    let receipt = asked.answer.expect("the answer was kept");
    let kept = core.kept_result(&order, &ramp).expect("kept");
    let mut value: serde_json::Value = serde_json::from_slice(&kept).expect("JSON");
    value["statement"]["outcome"] = serde_json::json!({ "status": "unknown" });
    let other = serde_json::to_vec(&value).expect("JSON");
    let (log_before, inputs_before, effects_before) = (
        core.log().entries().len(),
        core.inputs().len(),
        effects(&core),
    );
    let second = core
        .late_delivery(&order, &ramp, &other)
        .expect("kept as a further statement");
    assert_ne!(second, receipt, "not the result held");
    assert_eq!(
        core.log().entries().len(),
        log_before + 1,
        "one more statement"
    );
    assert_eq!(core.inputs().len(), inputs_before, "no input");
    assert_eq!(effects(&core), effects_before, "no value moves");
    assert!(matches!(
        core.followed(&order).expect("followed").parts[0].segments[2].state,
        SegmentState::OutcomeUnknown
    ));
    admitted(&core);
}

/// The transactions of the reversals Core carried out are held again by a Core that reopened: a private node's record
/// that lists one is still the order's own (`REQ-ORD-41`, `T-020-47`).
// verifies: REQ-ORD-41
#[test]
fn reversals_core_carried_out_are_known_again_after_core_reopens() {
    let mut failed = ramp_failing("AC-4", Behaviour::act(Act::Fail));
    let Failed {
        core, order, ramp, ..
    } = &mut failed;
    core.owed_reversal(order, ramp).expect("owed");
    core.asked_on_tick(order, ramp).expect("asked");
    let before = core.reversal_transactions(order);
    assert_eq!(before.len(), 1, "one reversal Core carried out");
    let order = order.clone();
    let Failed { core, .. } = failed;
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let core = Scenario::new("execution", "AC-4", given).reopen(core, 1, &mut Reference);
    assert_eq!(core.reversal_transactions(&order), before);
}

/// The duo world's route: `AMOUNT` of COP from `sim-duo-in`'s bank, converted by an exchange of another publisher at
/// the public ledger `sim-duo-in`'s node is, and deposited at a reserve of a third in USD.
const DUO_IN: &str = "sim-duo-in";
const DUO_EXCHANGE: &str = "sim-duo-exchange";
const DUO_OUT: &str = "sim-duo-out-usd";

// verifies: AC-4
#[test]
fn value_undone_at_its_providers_cost_is_shown_back_by_another_party() {
    let (mut core, session) = core_with("AC-4", &[DUO_IN, DUO_EXCHANGE, DUO_OUT]);
    core.world()
        .script_for(DUO_EXCHANGE, "conversion", Behaviour::act(Act::Fail));
    let (order, ran) = run(
        &mut core,
        request(
            "req-duo",
            &session,
            AMOUNT,
            DUO_IN,
            outer("sim-duo-in-bank", "COP"),
            outer("sim-duo-out-usd-bank", "USD"),
            DUO_OUT,
            OTHER,
            "lowest_total_cost",
        ),
    );
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[1].outcome, SegmentOutcome::Failed),
        "{segments:?}"
    );
    let exchange = segments[1].segment.clone();
    // The exchange and the origin reserve are of two publishers.
    let publishers = core.catalogue().publishers();
    assert_ne!(
        publishers.publisher(DUO_IN),
        publishers.publisher(DUO_EXCHANGE)
    );
    core.owed_reversal(&order, &exchange).expect("owed");

    // The exchange's own word that it undid the segment completes nothing: it is the failed provider's.
    let asked = core.asked_on_tick(&order, &exchange).expect("asked");
    assert!(asked.completed.is_none());
    assert_eq!(asked.why, Some(NotCounted::FailedProvidersOwn));
    // The origin reserve says no credit arrived: nothing completes. Then it says one arrived short: nor that.
    let done = core.confirmed_on_tick(&order, &exchange).expect("asked");
    assert!(
        matches!(
            done,
            Confirmation::NotCompleted {
                why: NotCounted::NotConfirmed,
                ..
            }
        ),
        "{done:?}"
    );
    core.world().script(
        DUO_IN,
        Behaviour {
            reversal_credited: true,
            ..Behaviour::short_by(100)
        },
    );
    // Asked again on the retry cadence, never on every tick (the review of #355's round 2, H1).
    core.clock
        .advance(rutent_core_orch::reversal::DEFAULT_REVERSAL_RETRY_SECONDS);
    let done = core.confirmed_on_tick(&order, &exchange).expect("asked");
    assert!(
        matches!(
            done,
            Confirmation::NotCompleted {
                why: NotCounted::NotConfirmed,
                ..
            }
        ),
        "{done:?}"
    );
    assert_eq!(
        segment_state(&core, &order, &exchange),
        SegmentState::FailedReversalOwed
    );
    // The credit arrived in full: the origin reserve, another party than the exchange and its publisher, shows it
    // back at the node, as its word.
    core.world()
        .script(DUO_IN, Behaviour::crediting_a_reversal());
    core.clock
        .advance(rutent_core_orch::reversal::DEFAULT_REVERSAL_RETRY_SECONDS);
    let Confirmation::Completed(completed) =
        core.confirmed_on_tick(&order, &exchange).expect("asked")
    else {
        panic!("the origin reserve's word completes the reversal");
    };
    assert_eq!(completed.whose, id(DUO_IN));
    assert_eq!(completed.word, Word::Reserves);
    assert_eq!(
        segment_state(&core, &order, &exchange),
        SegmentState::ReversalComplete
    );
    // The route is recalculated from there, to the same destination and asset, and runs to the end.
    let Recalculation::Recalculated(recalculated) =
        core.recalculated_on_tick(&order).expect("tried")
    else {
        panic!("a route from where the value is shown back");
    };
    assert_eq!(recalculated.route.to_asset.id, "USD");
    assert_eq!(
        Some(recalculated.route.destination.clone()),
        core.requested_destination(&order)
    );
    admitted(&core);
}

// verifies: AC-5, INV-4
#[test]
fn late_answer_the_platform_receives_moves_nothing_twice() {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world()
        .script_for(OUT_UNTRACKED, "deposit", Behaviour::late());
    let (order, ran) = run(&mut core, across_untracked("req-late", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[3].outcome, SegmentOutcome::Unknown(_)),
        "the deposit's outcome is not known: {segments:?}"
    );
    assert_eq!(
        status_asks(&core),
        0,
        "its provider declares no status query"
    );
    // The provider's answer comes late: Core's own schedule carries the operation out again, as a decided effect on its
    // provider's cadence, and takes the answer the platform holds, with no call of a test's (`T-020-48`, `T-020-63`).
    let results = |core: &Core| {
        core.log()
            .entries()
            .iter()
            .filter(|(_, e)| {
                matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                    if s.what.statement.as_str().ends_with("result")
                        && s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(&order))
            })
            .count()
    };
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, u64::MAX);
    let (results_before, effects_before) = (results(&core), effects(&core));
    let round = core.tick();
    assert_eq!(repeats(&core), 1, "the repeat is a decided effect");
    assert_eq!(round.late.len(), 1, "one late answer: {:?}", round.late);
    assert!(round.late[0].kept.is_ok(), "{:?}", round.late[0]);
    assert_eq!(results(&core), results_before + 1, "kept once");
    assert!(core.tick().late.is_empty(), "the platform takes it once");
    assert_eq!(results(&core), results_before + 1);
    // Past its time the order is stuck.
    core.clock.advance(2 * kit::DECLARED + 5);
    assert!(matches!(
        watched_on_tick(&mut core, &order),
        Some(rutent_core_orch::stuck::Watch::Stuck(_))
    ));
    let held = core.stuck_values();
    // The part's being declared stuck is an input of its own: what follows is held to it.
    let inputs_before = core.inputs().len();
    let log_before = core.log().entries().len();
    // The same answer handed to Core directly, past the platform's once: Core itself moves nothing and records nothing new.
    let segment = id(
        core.followed(&order).expect("followed").parts[0].segments[3]
            .segment_id
            .as_str(),
    );
    let late = core
        .provider_again(&order, &segment)
        .expect("the provider's answer, as it gave it late");
    core.late_delivery(&order, &segment, &late)
        .expect("kept once more");
    assert_eq!(core.log().entries().len(), log_before, "nothing new");
    assert_eq!(core.inputs().len(), inputs_before, "no input");
    assert_eq!(
        effects(&core),
        effects_before,
        "no value moves, by the answer or by the repeat"
    );
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    assert_eq!(core.stuck_values(), held);
    admitted(&core);
}

/// A segment left unknown at a provider that declares a safe repeat and no status query is carried out again by Core's
/// schedule as a decided effect, on its provider's cadence and no oftener, and nothing is handed over where policy
/// refuses (`REQ-AUZ-1`, `REQ-ORD-1`, `AC-5`, `T-020-63`; review M2).
// verifies: REQ-AUZ-1, REQ-ORD-1
#[test]
fn unknown_segment_is_carried_out_again_on_a_decided_effect_at_its_providers_cadence() {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world()
        .script_for(OUT_UNTRACKED, "deposit", Behaviour::late());
    let (_, ran) = run(&mut core, across_untracked("req-repeat", &session));
    assert!(matches!(
        segments_of(&ran)[3].outcome,
        SegmentOutcome::Unknown(_)
    ));
    core.set_status_cadence(OUT_UNTRACKED, 600);
    let before = core.operations_received(OUT_UNTRACKED);
    assert_eq!(repeats(&core), 0, "nothing is carried out again by a run");
    // The first tick carries it out again, once. Its provider can't tell what became of it, so it may be asked again.
    core.world().script_for(OUT_UNTRACKED, "deposit", untold());
    core.tick();
    assert_eq!(repeats(&core), 1);
    assert_eq!(core.operations_received(OUT_UNTRACKED), before + 1);
    // A tick every ten seconds for ten minutes less ten: nothing is handed over, nothing recorded.
    for _ in 0..59 {
        core.clock.advance(10);
        core.tick();
    }
    assert_eq!(repeats(&core), 1, "held to its provider's cadence");
    assert_eq!(core.operations_received(OUT_UNTRACKED), before + 1);
    // Ten minutes from it, due again: policy decides again and it is handed over again.
    core.world().script_for(OUT_UNTRACKED, "deposit", untold());
    core.clock.advance(10);
    core.tick();
    assert_eq!(repeats(&core), 2);
    assert_eq!(core.operations_received(OUT_UNTRACKED), before + 2);
    // Policy no longer lets Core: nothing is handed over, and no effect is recorded.
    core.registers().permissions.retain(|(acts, p)| {
        !(acts == kit::core().acts.as_str()
            && *p == rutent_core_authz::roles::Permission::RepeatOperation)
    });
    core.clock.advance(600);
    core.tick();
    assert_eq!(repeats(&core), 2, "refused, so no effect");
    assert_eq!(core.operations_received(OUT_UNTRACKED), before + 2);
    admitted(&core);
}

/// A late answer Core couldn't record now (its log can't take the entry) is not dropped: the platform holds it until Core
/// says it kept it, and hands it over again the next tick, when it is kept once (`NFR-6`, `AC-5`, `T-020-63`; the
/// milestone reviewer's check of `T-020-48`). The platform's one delivery of it was the first build's only.
// verifies: NFR-6
#[test]
fn late_answer_the_log_could_not_record_is_kept_for_the_next_tick() {
    use rutent_core_orch::schedule::Job;
    // The deposit's outcome is left unknown at a reserve that declares no status query, so Core's schedule carries it out
    // again, and what its late answer says is the first statement of it Core keeps.
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world()
        .script_for(OUT_UNTRACKED, "deposit", Behaviour::late());
    let (order, ran) = run(&mut core, across_untracked("req-late-log", &session));
    assert!(
        matches!(segments_of(&ran)[3].outcome, SegmentOutcome::Unknown(_)),
        "the deposit's outcome is not known: {ran:?}"
    );
    core.set_cadence(Job::StuckReports, u64::MAX);
    let statements = |core: &Core| {
        core.log()
            .entries()
            .iter()
            .filter(|(_, e)| {
                matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                    if s.what.statement.as_str().ends_with("result")
                        && s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(&order))
            })
            .count()
    };
    let before = statements(&core);
    let ran_before = core.operations_received(OUT_UNTRACKED);
    // The log can take no result statement now: three tries are three refusals.
    core.refuse_log_appends(
        rutent_contracts::provider_role::RESULT_SHAPE,
        rutent_core_orch::segments::APPEND_TRIES,
    );
    let round = core.tick();
    assert!(round.did(Job::LateAnswers));
    assert_eq!(round.late.len(), 1, "one late answer: {:?}", round.late);
    assert!(
        round.late[0].kept.is_err(),
        "the log couldn't take it: {:?}",
        round.late[0]
    );
    assert_eq!(statements(&core), before, "nothing was recorded");
    // The platform hands it over again, and this time it is kept, once; the module wasn't run for it again.
    let round = core.tick();
    assert_eq!(
        core.operations_received(OUT_UNTRACKED),
        ran_before + 1,
        "run once, for the repeat"
    );
    assert_eq!(
        round.late.len(),
        1,
        "the same answer again: {:?}",
        round.late
    );
    assert!(round.late[0].kept.is_ok(), "{:?}", round.late[0]);
    assert!(
        core.tick().late.is_empty(),
        "and the platform holds it no more"
    );
    admitted(&core);
}

/// Core's tick alone times each followed order's part and declares it stuck past its time, sends the notices the log's
/// changes call for, compares the pairs of adjacent reports the segments' ends gave, and issues and publishes the
/// checkpoints due on the schedule fixed in advance: no test calls `watch`, `notify`, `write_pairs` or a checkpointer
/// (`REQ-ORD-29`, `REQ-ORD-20`, `REQ-ORD-9`, `REQ-AUD-14`, `T-020-48`; the review of its first build, its B3).
// verifies: REQ-ORD-3, REQ-AUD-14
#[test]
fn stuck_watch_notices_pairs_and_checkpoints_run_on_cores_schedule() {
    use rutent_core_orch::schedule::Job;
    use rutent_scenarios::assembly::checking::{CHECKPOINT_EVERY, checker, history_of};
    let Failed {
        mut core, order, ..
    } = ramp_left_unknown();
    let round = core.tick();
    for job in [Job::Watch, Job::Notify, Job::WritePairs, Job::Checkpoints] {
        assert!(round.did(job), "{job:?} runs on Core's first tick");
    }
    // The notices the run's changes call for went with the tick the run was on, and this one: none is left for a caller.
    assert!(
        matches!(round.notified, Some(Ok(_))),
        "{:?}",
        round.notified
    );
    assert_eq!(core.notify().expect("notified"), 0, "the tick sent them");
    // The pairs of reports the run's settled segments gave were compared by the tick.
    assert!(
        matches!(round.pairs, Some(Ok(written)) if written > 0),
        "{:?}",
        round.pairs
    );
    assert!(
        entries(&core)
            .iter()
            .any(|v| matches!(v.what, What::ReportPair { .. }))
    );
    assert_eq!(core.write_pairs(), Ok(0), "none left for a caller");

    // Inside its time the part runs; past it, the tick declares it stuck, with no test's watch.
    assert_eq!(state(&mut core, &order), OrderState::FirstSegmentSettled);
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert_eq!(
        state(&mut core, &order),
        OrderState::Stuck,
        "the tick timed it"
    );
    assert!(
        round
            .watched
            .iter()
            .any(|w| w.order == order
                && matches!(w.found, Ok(rutent_core_orch::stuck::Watch::Stuck(_)))),
        "{:?}",
        round.watched
    );
    assert!(
        matches!(round.notified, Some(Ok(sent)) if sent > 0),
        "the stuck order's notice went with the same tick: {:?}",
        round.notified
    );
    // A later tick declares it no more.
    core.clock.advance(60);
    assert!(core.tick().watched.is_empty());

    // The checkpoints fall on the schedule fixed in advance, an hour apart from the scenario's start, however busy the
    // log: each due is issued and published once, and an outside checker holding the history finds nothing wrong.
    core.clock.advance(3 * CHECKPOINT_EVERY);
    core.tick();
    let published = core.published_checkpoints().to_vec();
    assert!(published.len() >= 3, "{} published", published.len());
    assert_eq!(published.len(), core.scheduled_checkpoints().len());
    core.tick();
    assert_eq!(
        core.published_checkpoints().len(),
        published.len(),
        "none twice"
    );
    let openings = rutent_scenarios::assembly::checking::openings_of(core.scheduled_checkpoints());
    let through = core
        .scheduled_checkpoints()
        .last()
        .and_then(|k| rutent_core_audit::checkpoint::tick_of(k.opening.tick.as_str()));
    let checked = checker().check(&history_of(&core.log()), &published, &openings, through);
    assert!(checked.findings.is_empty(), "{:?}", checked.findings);
    admitted(&core);
}

/// The nodes of `provider`'s operation on the route Core last recorded, each by the name an unlist gives it.
fn nodes_of(core: &Core, provider: &str) -> Vec<String> {
    let record = core
        .decision_records()
        .last()
        .cloned()
        .expect("the route's record");
    let operation = record.chosen().expect("a route").parts[0]
        .operations
        .iter()
        .find(|o| o.provider.as_str() == provider)
        .cloned()
        .expect("the provider's operation");
    [operation.from.node, operation.to.node]
        .iter()
        .map(|end| match end {
            rutent_contracts::provider_role::NodeRef::Inner(id) => id.as_str().to_owned(),
            rutent_contracts::provider_role::NodeRef::Outer(outer) => outer.network.clone(),
        })
        .collect()
}

/// The operator's unlist of `node` is refused as the unlist rule says: policy is asked (its decision is in the log, the
/// attempt recorded), no `set_setting` effect is recorded, and the node's standing is unchanged.
fn unlist_is_refused(core: &mut Core, node: &str) {
    use rutent_contracts::core_internal::{Action, CatalogueChange, Entry};
    use rutent_core_orch::settings::SettingRefused;
    let listed = core.catalogue().nodes().is_public(node);
    let counted = |core: &Core| {
        let (mut decided, mut effects) = (0, 0);
        for (_, entry) in core.log().entries() {
            let Entry::Verified(v) = entry else { continue };
            match &v.what {
                What::Decide { request, .. }
                    if matches!(
                        request.action,
                        Action::ChangeCatalogue {
                            change: CatalogueChange::SetSetting,
                            ..
                        }
                    ) =>
                {
                    decided += 1;
                }
                What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            change: CatalogueChange::SetSetting,
                            ..
                        },
                    ..
                } => effects += 1,
                _ => {}
            }
        }
        (decided, effects)
    };
    let (decided, effects) = counted(core);
    let unlisted: rutent_contracts::core_internal::OperatorSetting = serde_json::from_value(
        serde_json::json!({"setting": "public_node", "node": {"network": node}, "listed": false}),
    )
    .expect("a setting");
    let refused = core.set_setting(&unlisted);
    assert!(
        matches!(&refused, Err(SettingRefused::Rests { node: n }) if n == node),
        "{node}: {refused:?}"
    );
    assert_eq!(
        counted(core),
        (decided + 1, effects),
        "{node}: policy asked, no effect recorded"
    );
    assert_eq!(
        core.catalogue().nodes().is_public(node),
        listed,
        "{node}: unchanged"
    );
}

/// The unlist rule holds for a segment in flight (`T-020-65`, `REQ-CAT-22`): the ramp's transfer is left unknown, so its
/// segment is in flight at both its nodes; the operator's unlist of either is refused after policy is asked, no effect
/// is recorded, and a node on the public list stays on it, so the segment is graded as it began, against its public
/// record.
// verifies: REQ-CAT-22
#[test]
fn public_node_cannot_be_unlisted_while_a_segment_is_in_flight_there() {
    let Failed { mut core, .. } = ramp_left_unknown();
    for node in nodes_of(&core, QUICK) {
        unlist_is_refused(&mut core, &node);
    }
}

/// A public node can't be unlisted while a failed segment's reversal is owed there (`T-020-66`, `REQ-CAT-22`): the ramp's
/// transfer failed, its reversal owed (`FailedReversalOwed`), so the value it took is still held for the order; the
/// operator's unlist of either of its nodes is refused after policy is asked, with no effect recorded. A failed or
/// refused segment counts until its reversal completes, as one waiting on a person or with no result does.
// verifies: REQ-CAT-22
#[test]
fn public_node_cannot_be_unlisted_while_a_failed_segments_reversal_is_owed_there() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_failing("AC-4", Behaviour::act(Act::Fail));
    assert_eq!(
        segment_state(&core, &order, &ramp),
        SegmentState::FailedReversalOwed
    );
    for node in nodes_of(&core, QUICK) {
        unlist_is_refused(&mut core, &node);
    }
}

/// The operator's setting that takes `node` off the public list.
fn unlisting(node: &str) -> rutent_contracts::core_internal::OperatorSetting {
    serde_json::from_value(
        serde_json::json!({"setting": "public_node", "node": {"network": node}, "listed": false}),
    )
    .expect("a setting")
}

/// An order quoted on a route whose public node the operator unlisted before the customer accepted isn't accepted on
/// it (`T-020-66`, #346's review, L2): the route was chosen on a standing that no longer holds, and a segment begun on it
/// would be graded on a node that is neither public nor its publisher's. The quote is unlisted while nothing of Core's
/// is at the node, so the unlist is permitted; the acceptance then reads each inner node of the route as the catalogue's
/// snapshot does and finds the node off the list, so it is refused as no route right now, nothing started, and the
/// order is quoted again on the standing that holds now.
// verifies: REQ-CAT-22
#[test]
fn quote_whose_route_names_a_node_unlisted_since_is_not_accepted() {
    use rutent_contracts::core_internal::OrderRefusalClass;
    use rutent_core_orch::intake::{Status, Told};
    let (mut core, session) = core_with("AC-1", &[IN, EXCHANGE, QUICK, OUT]);
    let (order, told) = quoted(&mut core, across("req-quoted", &session));
    let Told::Exists {
        status: Status::Quoted { digest, .. },
        ..
    } = told
    else {
        panic!("quoted: {told:?}");
    };
    let chain = "sim-join-chain";
    assert!(core.catalogue().nodes().is_public(chain));
    assert_eq!(core.set_setting(&unlisting(chain)).map(|_| ()), Ok(()));
    let told = core
        .accept(&kit::customer(), &order, &digest)
        .expect("told");
    assert!(
        matches!(
            told,
            Told::Exists {
                status: Status::CantProceed {
                    class: OrderRefusalClass::NoRouteRightNow
                },
                ..
            }
        ),
        "{told:?}"
    );
    assert!(core.followed(&order).is_none(), "nothing started");
    assert!(
        core.accept(&kit::customer(), &order, &digest).is_err(),
        "the quote shown is gone"
    );
    let told = core.quote(&kit::customer(), &order).expect("quoted again");
    assert!(
        !matches!(
            told,
            Told::Exists {
                status: Status::Quoted { .. },
                ..
            }
        ),
        "no route through the unlisted node: {told:?}"
    );
}

/// A public node can't be unlisted while an order Core follows that hasn't ended names it on its route (`T-020-66`, #342's
/// L2): accepted and not yet run, nothing of it is at the ramp's nodes, and its segments there are still to begin; the
/// operator's unlist of either is refused, so the segments are graded on the standing they begin under.
// verifies: REQ-CAT-22
#[test]
fn public_node_cannot_be_unlisted_while_an_open_orders_route_names_it() {
    let (mut core, session) = core_with("AC-1", &[IN, EXCHANGE, QUICK, OUT]);
    let _ = accepted(&mut core, across("req-planned", &session));
    for node in nodes_of(&core, QUICK) {
        unlist_is_refused(&mut core, &node);
    }
}

/// A provider's answer to Core's status question, kept before Core reopens, saying the segment's move failed: the reopened
/// Core rebuilds what it kept from the log and the evidence store (`Reversals::reopened`, `T-020-61` item 6), and once the
/// part is stuck its tick reports that same kept answer to the stuck mover, citing the entry the log took before the
/// restart, with no second stated entry of it.
// verifies: NFR-6, REQ-ORD-29
#[test]
fn late_answer_kept_before_a_restart_is_reported_after_it() {
    let Failed {
        core, order, ramp, ..
    } = ramp_left_unknown();
    let answer = core
        .status_asked(&order, &ramp)
        .cloned()
        .expect("Core asked")
        .expect("the question was put")
        .answer
        .expect("the ramp answered");
    let kept_of_the_ramp = |core: &Core| {
        core.log()
            .entries()
            .iter()
            .filter(|(_, e)| {
                matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                    if s.about.as_ref().and_then(|a| a.segment.as_ref()) == Some(&ramp))
            })
            .count()
    };
    let kept_before = kept_of_the_ramp(&core);
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-5", given).reopen(core, 1, &mut Reference);
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    let taken: Vec<_> = round.reported.iter().filter(|r| r.taken.is_ok()).collect();
    assert_eq!(taken.len(), 1, "{:?}", round.reported);
    assert_eq!(
        taken[0].statement, answer,
        "the report rests on the answer kept before the restart"
    );
    assert_eq!(
        kept_of_the_ramp(&core),
        kept_before,
        "no second entry of it"
    );
    admitted(&core);
}

/// A deposit taken and never answered, its effect's result `unanswered` before Core and its platform restart: the
/// restarted Core holds it answered, as the Core that ran on did, so its provider's late answer is taken after the restart,
/// kept once and moving nothing, and never refused as not answered (`T-020-61`: #350's review, seed 117).
// verifies: NFR-6, REQ-ORD-29
#[test]
fn late_answer_to_a_segment_left_unanswered_before_core_restarts_is_taken_after_it() {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world()
        .script_for(OUT_UNTRACKED, "deposit", Behaviour::late());
    // No repeat before the restart: the answer is the platform's to hand over after it.
    core.set_status_cadence(OUT_UNTRACKED, u64::MAX);
    let (order, ran) = run(&mut core, across_untracked("req-late-restart", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[3].outcome, SegmentOutcome::Unknown(_)),
        "the deposit's outcome is not known: {segments:?}"
    );
    let segment = segments[3].segment.clone();
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    let mut core = Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference);
    assert!(
        core.is_unknown(&order, &segment),
        "held unknown after the restart"
    );
    let effects_before = effects(&core);
    let late = core
        .provider_again(&order, &segment)
        .expect("the provider's answer, as it gave it late");
    let kept = core
        .late_delivery(&order, &segment, &late)
        .expect("taken after the restart, not refused as not answered");
    let again = core
        .late_delivery(&order, &segment, &late)
        .expect("the same answer again is the same entry");
    assert_eq!(kept, again, "kept once");
    assert_eq!(effects(&core), effects_before, "no value moves");
    assert!(
        core.is_unknown(&order, &segment),
        "a late answer settles nothing"
    );
    admitted(&core);
}

// ---------------------------------------------------------------------------------------------------------------------
// `confirm_segment_outcome` (AC-6): another actor's confirmation of the outcome a stuck segment's mover reported,
// through Core's one entry point, failed or done. Its seven requirements and the test of each:
//   1 another actor ..... confirmation_by_the_mover_or_the_segments_provider_is_refused
//   2 policy, own login .. confirmation_without_the_confirm_outcome_grant_is_refused
//   3 the exact report ... confirmation_of_another_version_or_evidence_than_the_reports_is_refused,
//                          confirmation_naming_another_outcome_than_the_reports_is_refused
//   4 done through grading a_done_report_settles_only_on_the_providers_answer_graded_through_cmp_evidence,
//                          a_done_that_does_not_grade_yet_settles_nothing_and_the_report_stands (`Ungraded`)
//   5 once only .......... a_report_is_settled_once_and_a_second_confirmation_settles_nothing,
//                          a_report_is_not_confirmed_after_its_order_ended
//   6 failed unchanged ... a_failed_report_is_confirmed_exactly_as_before
//   7 the log line ....... the core host's `the_confirmation_line_names_the_confirmer_and_the_report_version`
//                          (components/core-host/src/calls.rs): the line is the host's, not Core's
// ---------------------------------------------------------------------------------------------------------------------

/// A stuck segment whose mover reported what Core kept of its provider's answer: Core, the order, the segment, the
/// report's version and the statement it rests on, and what the report says.
struct Reported {
    core: Core,
    order: Id,
    ramp: Id,
    version: u64,
    statement: rutent_contracts::core_internal::Receipt,
    outcome: rutent_core_orch::stuck::Resolved,
    /// Who makes the confirmer's statement.
    maker: &'static str,
}

/// The ramp left unknown that failed, declared stuck and its failure reported to its mover.
fn reported_failed() -> Reported {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_left_unknown();
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    let (version, statement) = round
        .reported
        .iter()
        .find_map(|r| r.taken.as_ref().ok().map(|v| (*v, r.statement.clone())))
        .unwrap_or_else(|| panic!("the mover's report was taken: {:?}", round.reported));
    Reported {
        core,
        order,
        ramp,
        version,
        statement,
        outcome: rutent_core_orch::stuck::Resolved::Failed,
        maker: OUT,
    }
}

/// The ramp left unknown that, asked again, said settled below the evidence floor its tuples were raised to: it settled
/// nothing, went stuck, and its settled answer was reported to its mover as done.
fn reported_done() -> Reported {
    reported_done_by(QUICK)
}

/// As [`reported_done`], the ramp `ramp_provider`'s.
fn reported_done_by(ramp_provider: &str) -> Reported {
    use rutent_contracts::provider_role::EvidenceGrade;
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering_by(
        ramp_provider,
        "req-answer-reported-done",
        Behaviour {
            act: Act::Unknown,
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    floor_on(&mut core, ramp_provider, EvidenceGrade::PublicRecord);
    let tried = asked_again(&mut core, &ramp);
    assert!(tried.kept.is_some(), "{tried:?}");
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    let (version, statement) = round
        .reported
        .iter()
        .find_map(|r| r.taken.as_ref().ok().map(|v| (*v, r.statement.clone())))
        .unwrap_or_else(|| panic!("the mover's report was taken: {:?}", round.reported));
    Reported {
        core,
        order,
        ramp,
        version,
        statement,
        outcome: rutent_core_orch::stuck::Resolved::Done,
        maker: OUT,
    }
}

/// The across order's last deposit, at the bank of `OUT`, its outcome unknown and its movement not on the public network
/// yet, the floor on its tuples a public record: its provider said settled to Core's status question, which grades
/// nothing yet, so the part went stuck and the settled answer was reported to the mover as done. The confirmer's
/// statement is the reserve `IN`'s, another party of the order than the deposit's provider.
fn reported_done_not_public() -> Reported {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT]);
    core.world().script_for(
        OUT,
        "deposit",
        Behaviour {
            act: Act::Unknown,
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    core.world()
        .script_for(OUT, "status_query", Behaviour::act(Act::Refuse));
    let (order, ran) = run(&mut core, across("req-confirm-proof-later", &session));
    let deposit = segments_of(&ran)
        .iter()
        .find(|s| matches!(s.outcome, SegmentOutcome::Unknown(_)))
        .map(|s| s.segment.clone())
        .expect("the deposit's outcome is not known");
    let tuples: Vec<_> = core
        .installed
        .iter()
        .filter(|one| one.advertisement.statement().statement.provider == OUT)
        .flat_map(|one| rutent_prov::catalogue::tuples_of(&one.advertisement.statement().statement))
        .collect();
    for tuple in tuples {
        core.set_evidence_floor(tuple, EvidenceGrade::PublicRecord);
    }
    core.set_status_cadence(OUT, 10);
    let tried = asked_again(&mut core, &deposit);
    assert!(
        matches!(&tried.settled, Some(Err(why)) if why.starts_with("Waits")),
        "{tried:?}"
    );
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    let (version, statement) = round
        .reported
        .iter()
        .find_map(|r| r.taken.as_ref().ok().map(|v| (*v, r.statement.clone())))
        .unwrap_or_else(|| panic!("the mover's report was taken: {:?}", round.reported));
    Reported {
        core,
        order,
        ramp: deposit,
        version,
        statement,
        outcome: rutent_core_orch::stuck::Resolved::Done,
        maker: IN,
    }
}

/// That `error` is the refusal named `expected`.
fn refused(error: &StepError, expected: &str) {
    assert!(format!("{error:?}").contains(expected), "{error:?}");
}

/// An actor of `party` acting as `acts`, a person in the operator's role.
fn desk(party: &str, acts: &str) -> rutent_contracts::core_internal::Actor {
    rutent_contracts::core_internal::Actor {
        party: id(party),
        acts: id(acts),
        role: rutent_contracts::core_internal::Role::Operator,
        kind: rutent_contracts::core_internal::ActorKind::Person,
    }
}

/// Lists `who` in the register, and lets it confirm an outcome where `granted`.
fn listed(core: &Core, who: &rutent_contracts::core_internal::Actor, granted: bool) {
    let mut registers = core.registers();
    registers.list(who);
    if granted {
        registers.permit(who, rutent_core_authz::roles::Permission::ConfirmOutcome);
    }
}

impl Reported {
    /// The confirmation of the report as it stands, resting on another maker's statement.
    fn confirm_as(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
    ) -> Result<rutent_core_orch::stuck::Moved, StepError> {
        let other = by_maker(&mut self.core, &self.order, &self.ramp, self.maker);
        self.confirm_naming(who, self.version, &other)
    }

    fn confirm_naming(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
        version: u64,
        other: &[u8],
    ) -> Result<rutent_core_orch::stuck::Moved, StepError> {
        let statement = self.statement.clone();
        self.core.confirm_reported_outcome(
            &self.order,
            &self.ramp,
            who,
            rutent_core_orch::schedule::ReportNamed {
                outcome: self.outcome,
                version,
                evidence: &statement,
            },
            other,
        )
    }

    fn confirmations(&self) -> usize {
        entries(&self.core)
            .iter()
            .filter(|v| matches!(v.what, What::ConfirmOutcome { .. }))
            .count()
    }
}

/// A confirmer of the reporter's own party, or its own login, or of the segment's own provider, confirms nothing:
/// another actor confirms (`AC-6`, requirement 1).
// verifies: REQ-AUZ-4
#[test]
fn confirmation_by_the_mover_or_the_segments_provider_is_refused() {
    let mut r = reported_failed();
    let mover = r
        .core
        .unknown_mover(&r.order, &r.ramp)
        .expect("the segment's mover");
    // The reporter's own party, under another login.
    let same_party = desk(mover.party.as_str(), "carol");
    listed(&r.core, &same_party, true);
    refused(&r.confirm_as(&same_party).unwrap_err(), "SameParty");
    // Another party under the reporter's own login.
    let same_login = desk("desk-b", mover.acts.as_str());
    listed(&r.core, &same_login, true);
    refused(&r.confirm_as(&same_login).unwrap_err(), "SameLogin");
    // The segment's own provider, whom the register lists and policy lets confirm.
    let publisher = match r.core.catalogue().publishers().publisher(QUICK) {
        Some(rutent_prov::catalogue::Publisher::Party(party)) => party,
        Some(rutent_prov::catalogue::Publisher::Operator) => mover.party.as_str().to_owned(),
        None => panic!("the ramp has a publisher"),
    };
    let provider = desk(&publisher, "provider-desk");
    listed(&r.core, &provider, true);
    refused(
        &r.confirm_as(&provider).unwrap_err(),
        "the confirmer is not the segment's provider",
    );
    let by_login = desk("desk-b", QUICK);
    listed(&r.core, &by_login, true);
    refused(
        &r.confirm_as(&by_login).unwrap_err(),
        "the confirmer is not the segment's provider",
    );
    assert!(r.core.is_unknown(&r.order, &r.ramp), "nothing settled");
    assert_eq!(r.confirmations(), 0);
}

/// On the provider's own statement too, neither the segment's provider nor an actor of its publisher confirms a done
/// report: a provider doesn't confirm its own word, whichever statement it names (`AC-6`, `REQ-AUZ-4`).
// verifies: REQ-AUZ-4
#[test]
fn own_statement_confirmation_by_the_segments_provider_or_its_publisher_is_refused() {
    let mut r = reported_done();
    let mover = r
        .core
        .unknown_mover(&r.order, &r.ramp)
        .expect("the segment's mover");
    let own = r
        .core
        .kept_result(&r.order, &r.ramp)
        .expect("the provider's own answer, kept");
    let publisher = match r.core.catalogue().publishers().publisher(QUICK) {
        Some(rutent_prov::catalogue::Publisher::Party(party)) => party,
        Some(rutent_prov::catalogue::Publisher::Operator) => mover.party.as_str().to_owned(),
        None => panic!("the ramp has a publisher"),
    };
    let provider = desk(&publisher, "provider-desk");
    listed(&r.core, &provider, true);
    refused(
        &r.confirm_naming(&provider, r.version, &own).unwrap_err(),
        "the confirmer is not the segment's provider",
    );
    let by_login = desk("desk-b", QUICK);
    listed(&r.core, &by_login, true);
    refused(
        &r.confirm_naming(&by_login, r.version, &own).unwrap_err(),
        "the confirmer is not the segment's provider",
    );
    assert!(r.core.is_unknown(&r.order, &r.ramp), "nothing settled");
    assert_eq!(r.confirmations(), 0);
}

/// The stated entries Core's log holds.
fn stated_entries(core: &Core) -> usize {
    core.log()
        .entries()
        .iter()
        .filter(|(_, e)| matches!(e, rutent_contracts::core_internal::Entry::Stated(_)))
        .count()
}

/// The ramp's done report confirmed on its provider's own settled answer, the same bytes sent again with the
/// confirmation, once the movement it names is on the public network: after `reopened`, a restart of Core and a tick
/// between, or none. Graded at grade 1 into the registered holding account of the public node the ramp pays into, the
/// segment settles once, on the report's own evidence, and the bytes sent again are no new stated entry.
fn done_on_its_own_answer_sent_again_is_confirmed(reopened: bool) {
    let mut r = reported_done_by(PROOF);
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    if reopened {
        let scenario = Scenario::new("execution", "AC-5", given(&[IN, EXCHANGE, PROOF, OUT]));
        r.core = scenario.restart(r.core, 1, &mut Reference);
        r.core.clock.advance(10);
        r.core.tick();
        assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    }
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    let own = r
        .core
        .kept_result(&r.order, &r.ramp)
        .expect("the provider's own answer, kept");
    let (stated, before) = (stated_entries(&r.core), entries(&r.core).len());
    let moved = r
        .confirm_naming(&bob, r.version, &own)
        .expect("confirmed on its own answer");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Done,
                ..
            }
        ),
        "{moved:?}"
    );
    assert_eq!(stated_entries(&r.core), stated, "no second stated entry");
    let new = &entries(&r.core)[before..];
    assert!(
        new.iter().any(|v| matches!(
            v.what,
            What::Evidence {
                grade: rutent_contracts::provider_role::EvidenceGrade::PublicRecord,
                movement: Some(ref movement),
                ..
            } if movement.held.is_some()
        )),
        "graded at grade 1, into the registered account"
    );
    assert!(
        new.iter().any(|v| matches!(&v.what,
            What::ConfirmOutcome { request, .. } if request.confirmed_with == r.statement)),
        "confirmed on the report's own evidence"
    );
    assert_eq!(r.confirmations(), 1);
    assert_eq!(
        segment_state(&r.core, &r.order, &r.ramp),
        SegmentState::Settled
    );
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1);
    assert_eq!(done_moves(&r.core, &r.ramp), 1);
    admitted(&r.core);
}

/// Through the schedule's own entry point, the provider's own settled answer sent again confirms its done report at
/// grade 1, with no second stated entry (`REQ-AUZ-4`).
// verifies: REQ-AUZ-4, REQ-ORD-33
#[test]
fn done_on_its_own_answer_sent_again_is_confirmed_at_grade_one() {
    done_on_its_own_answer_sent_again_is_confirmed(false);
}

/// The same after Core is reopened from its log and the schedule ticks once (`REQ-AUZ-4`, `INV-4`).
// verifies: REQ-AUZ-4, INV-4
#[test]
fn done_on_its_own_answer_sent_again_after_a_reopen_and_a_tick_is_confirmed_at_grade_one() {
    done_on_its_own_answer_sent_again_is_confirmed(true);
}

/// `core`'s disk carried through files and Core reopened on what was read back: its log and its checkpoints through
/// the log's `FileStore`, its kept statements through the evidence store's `DirectoryShelf`, each read back from the
/// bytes in `dir`, and Core restarted on those alone through the assembly's restart, which reopens it through Core's
/// own entry point (`rutent_core_orch::schedule::reopen`).
fn reopened_through_files(core: Core, dir: &std::path::Path) -> Core {
    use rutent_core_audit::log::Store as _;
    use rutent_core_audit::log::store::FileStore;
    use rutent_core_audit::receipts::store::{DirectoryShelf, Shelf as _};
    assert!(!dir.exists(), "{} is written once", dir.display());
    std::fs::create_dir_all(dir).expect("the directory");
    let disk = core.disk().clone();
    let mut log = FileStore::open(dir.join("log.jsonl")).expect("the log's file");
    for record in disk.records() {
        log.append(&record).expect("appended");
    }
    drop(log);
    let mut checkpoints =
        FileStore::open(dir.join("checkpoints.jsonl")).expect("the checkpoints' file");
    for record in disk.checkpoint_records() {
        checkpoints.append(&record).expect("appended");
    }
    drop(checkpoints);
    let contents = disk.shelf_contents().expect("the shelf");
    assert!(contents.erased.is_empty(), "nothing is erased here");
    let mut shelf = DirectoryShelf::open(dir.join("evidence")).expect("the evidence directory");
    for one in &contents.kept {
        shelf.put(one).expect("shelved");
    }
    drop(shelf);
    let records = FileStore::open(dir.join("log.jsonl"))
        .expect("the log's file")
        .records()
        .expect("read back");
    let checkpoints = FileStore::open(dir.join("checkpoints.jsonl"))
        .expect("the checkpoints' file")
        .records()
        .expect("read back");
    let kept = DirectoryShelf::open(dir.join("evidence"))
        .expect("the evidence directory")
        .load()
        .expect("loaded");
    assert_eq!(
        records,
        disk.records(),
        "every record is read back as written"
    );
    assert_eq!(
        kept.kept.len(),
        contents.kept.len(),
        "every kept statement is read back"
    );
    disk.hold_only(records.clone(), checkpoints, &kept)
        .expect("held");
    let scenario = Scenario::new("execution", "AC-5", given(&[IN, EXCHANGE, PROOF, OUT]));
    let core = scenario.restart(core, 1, &mut Reference);
    assert!(
        core.disk().records().starts_with(&records),
        "the reopened log begins with the records read back, byte for byte"
    );
    core
}

/// A directory of its own for this test's files, under the system's temporary directory, empty.
fn files_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rutent-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// What a segment's confirmation has done so far: the confirmations on the log, whether its outcome is still unknown,
/// its settled inputs and its done moves.
fn confirmed_so_far(r: &Reported) -> (usize, bool, usize, usize) {
    (
        r.confirmations(),
        r.core.is_unknown(&r.order, &r.ramp),
        settled_inputs(&r.core, &r.ramp),
        done_moves(&r.core, &r.ramp),
    )
}

/// The provider's own settled answer, sent again with a confirmation of its done report, after Core reopens through the
/// log's and the evidence store's files and before any tick: the confirmation holds the statement its report names
/// itself, so it is carried out on the report's own evidence, at grade 1 into the registered holding account, with no
/// new stated entry. A further try is refused, and nothing settles twice.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn own_statement_confirmation_after_a_reopen_needs_no_tick_and_confirms_once() {
    let dir = files_dir("own-statement-sequence");
    let mut r = reported_done_by(PROOF);
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    let before = confirmed_so_far(&r);
    assert_eq!(before.0, 0, "nothing confirmed yet");
    assert!(before.1, "the report stands");
    let bob = desk("desk-b", "bob");
    let own = r
        .core
        .kept_result(&r.order, &r.ramp)
        .expect("the provider's own answer, kept");

    // Reopened, before any tick: no job has to take the kept answer again first.
    r.core = reopened_through_files(r.core, &dir.join("reopened"));
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    listed(&r.core, &bob, true);
    let (stated, entries_before) = (stated_entries(&r.core), entries(&r.core).len());
    let moved = r
        .confirm_naming(&bob, r.version, &own)
        .expect("confirmed on its own answer");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Done,
                ..
            }
        ),
        "{moved:?}"
    );
    assert_eq!(stated_entries(&r.core), stated, "no new stated entry");
    let new = &entries(&r.core)[entries_before..];
    assert!(
        new.iter().any(|v| matches!(
            v.what,
            What::Evidence {
                grade: rutent_contracts::provider_role::EvidenceGrade::PublicRecord,
                movement: Some(ref movement),
                ..
            } if movement.held.is_some()
        )),
        "graded at grade 1, into the registered account"
    );
    assert!(
        new.iter().any(|v| matches!(&v.what,
            What::ConfirmOutcome { request, .. } if request.confirmed_with == r.statement)),
        "confirmed on the report's own evidence"
    );
    assert_eq!(
        segment_state(&r.core, &r.order, &r.ramp),
        SegmentState::Settled
    );
    assert_eq!(confirmed_so_far(&r), (1, false, 1, 1), "confirmed once");
    assert!(
        r.confirm_naming(&bob, r.version, &own).is_err(),
        "a further confirmation is refused"
    );
    assert_eq!(
        confirmed_so_far(&r),
        (1, false, 1, 1),
        "nothing settled twice"
    );
    admitted(&r.core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The operations the providers of the route were asked, all of them.
fn operations_asked(core: &mut Core) -> usize {
    [IN, EXCHANGE, PROOF, OUT]
        .into_iter()
        .map(|provider| core.world().journal(provider).len())
        .sum()
}

/// A kept answer and a key since retired: after a reopen, the provider retires the key it signed its answer with, and a
/// tick runs. What an operator sees of it:
///
/// - The tick: nothing an error is made of (`rutent_core_host::timer::errors` reads `late[].kept`, `pairs`, `notified`
///   and `checkpoints`): no `Err` in any of them. `late` holds nothing for the segment, but `late` is filled by the
///   late answers the platform holds (`Job::LateAnswers`), so that says nothing of the kept answer. The tick's stuck
///   reports ran (`Job::StuckReports`), and so did the comparison of pairs, the notices and the checkpoints, each clean.
///   The core host writes no tick error for it.
/// - The confirmation on the provider's own statement, handed in now: refused as no evidence, the statement
///   unattributable (`NotConfirmed::NotEvidence(LateRefused::Unattributable)`). A statement handed in is judged with
///   today's keys, though the one the report names is judged with the key as it was. No entry is written, no value
///   moves, and the move's outcome stays unknown. Putting the original key back isn't possible: the log's key register
///   keeps a dropped statements key dropped (`check_key_history` in `components/core-audit/src/log/keys.rs`).
// verifies: REQ-AUZ-4, INV-4
#[test]
fn own_statement_kept_answer_not_taken_again_after_its_key_is_retired_leaves_no_tick_error_and_the_confirmation_refused()
 {
    let dir = files_dir("own-statement-not-retaken");
    let mut r = reported_done_by(PROOF);
    movement_made_public(&mut r.core, PROOF, &r.order, &r.ramp);
    let bob = desk("desk-b", "bob");
    let own = r
        .core
        .kept_result(&r.order, &r.ramp)
        .expect("the provider's own answer, kept");
    r.core = reopened_through_files(r.core, &dir);
    listed(&r.core, &bob, true);
    let retired = r
        .core
        .retire_statements_key(PROOF)
        .expect("the provider's advertisement with another statements key");
    assert!(
        matches!(
            retired,
            rutent_core_orch::settings::listing::Advertised::Listed(_)
        ),
        "{retired:?}"
    );
    let before = (
        confirmed_so_far(&r),
        effects(&r.core),
        operations_asked(&mut r.core),
    );

    r.core.clock.advance(10);
    let round = r.core.tick();
    {
        use rutent_core_orch::schedule::Job;
        assert!(round.did(Job::StuckReports), "{:?}", round.ran);
        // The comparison of pairs, the notices and the checkpoints are each due on this tick, the first after the
        // reopen, and each ran clean.
        for job in [Job::WritePairs, Job::Notify, Job::Checkpoints] {
            assert!(round.did(job), "{job:?} ran: {:?}", round.ran);
        }
        assert!(
            matches!(round.pairs, Some(Ok(_))),
            "pairs: {:?}",
            round.pairs
        );
        assert!(
            matches!(round.notified, Some(Ok(_))),
            "notified: {:?}",
            round.notified
        );
        assert!(
            matches!(round.checkpoints, Some(Ok(_))),
            "checkpoints: {:?}",
            round.checkpoints
        );
    }
    for late in &round.late {
        assert!(late.kept.is_ok(), "a late answer not kept: {late:?}");
    }
    assert!(
        !round
            .late
            .iter()
            .any(|late| late.order == r.order && late.segment == r.ramp),
        "the late answers taken hold nothing for the segment (filled by the late answers, not this retake): {:?}",
        round.late
    );
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");

    let (stated, written) = (stated_entries(&r.core), r.core.log().entries().len());
    let statement = r.statement.clone();
    let refusal = r
        .core
        .confirm_reported_outcome_as_core_answers(
            &r.order,
            &r.ramp,
            &bob,
            rutent_core_orch::schedule::ReportNamed {
                outcome: r.outcome,
                version: r.version,
                evidence: &statement,
            },
            &own,
        )
        .expect("fed")
        .expect_err("refused");
    assert!(
        matches!(
            refusal,
            rutent_core_orch::schedule::NotConfirmed::NotEvidence(
                rutent_core_orch::segments::LateRefused::Unattributable
            )
        ),
        "refused as no evidence, the statement unattributable: {refusal:?}"
    );
    assert_eq!(stated_entries(&r.core), stated, "no stated entry");
    assert_eq!(r.core.log().entries().len(), written, "no entry on the log");
    assert_eq!(
        (
            confirmed_so_far(&r),
            effects(&r.core),
            operations_asked(&mut r.core),
        ),
        before,
        "nothing confirmed or settled, and no value moved or asked"
    );
    assert!(
        r.core.is_unknown(&r.order, &r.ramp),
        "the move's outcome is still unknown"
    );
    admitted(&r.core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Policy decides the confirmation under the `confirm_outcome` permission, for the confirmer's own login: one the
/// register lists but grants nothing is refused, and settles nothing (`AC-6`, requirement 2).
// verifies: REQ-AUZ-4
#[test]
fn confirmation_without_the_confirm_outcome_grant_is_refused() {
    let mut r = reported_failed();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, false);
    let moved = r.confirm_as(&bob).expect("policy answers");
    assert!(
        matches!(moved, rutent_core_orch::stuck::Moved::NotPermitted(_)),
        "{moved:?}"
    );
    assert!(r.core.is_unknown(&r.order, &r.ramp), "nothing settled");
    // Granted to the login, the same report is confirmed.
    r.core
        .registers()
        .permit(&bob, rutent_core_authz::roles::Permission::ConfirmOutcome);
    assert!(matches!(
        r.confirm_as(&bob),
        Ok(rutent_core_orch::stuck::Moved::CarriedOut { .. })
    ));
}

/// A confirmation names the report's exact version and evidence: a stale or changed one is refused and the report
/// stands (`AC-6`, requirement 3).
// verifies: REQ-AUZ-4
#[test]
fn confirmation_of_another_version_or_evidence_than_the_reports_is_refused() {
    let mut r = reported_failed();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    let other = by_another_party(&mut r.core, &r.order, &r.ramp);
    refused(
        &r.confirm_naming(&bob, r.version + 1, &other).unwrap_err(),
        "NotTheReport",
    );
    refused(
        &r.confirm_naming(&bob, r.version.wrapping_sub(1), &other)
            .unwrap_err(),
        "NotTheReport",
    );
    // The report's own evidence is another statement's receipt.
    let mut changed = r.statement.clone();
    changed.index = (u64::from(changed.index) + 1)
        .try_into()
        .expect("a safe index");
    let named = r.core.confirm_reported_outcome(
        &r.order,
        &r.ramp,
        &bob,
        rutent_core_orch::schedule::ReportNamed {
            outcome: r.outcome,
            version: r.version,
            evidence: &changed,
        },
        &other,
    );
    refused(&named.unwrap_err(), "NotTheReport");
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    assert_eq!(r.confirmations(), 0);
}

/// A done report is confirmed only through the grading of the provider's kept settled answer (`CMP-EVIDENCE`): the
/// evidence is graded and kept on the log before the confirmation is decided, and then the segment settles on it
/// (`segment_settled` and the move's final result, `done`), never as a failed segment. The tuple's evidence floor, which
/// holds back an answer's own settlement, holds back a second actor's confirmation too: a success is confirmed only at
/// or above it (`AC-6`, `REQ-ORD-1`, `REQ-ORD-33`, `REQ-AUZ-4`). A done that grades to nothing yet settles nothing and leaves the report standing
/// ([`rutent_core_orch::stuck::ResolveError::Ungraded`], held by `Stuck::confirm_segment_done`'s own tests), which this
/// entry point passes through unchanged.
// verifies: REQ-ORD-1, REQ-ORD-33, REQ-AUZ-4
#[test]
fn a_done_report_settles_only_on_the_providers_answer_graded_through_cmp_evidence() {
    let mut r = reported_done();
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    assert_eq!(settled_inputs(&r.core, &r.ramp), 0);
    assert_eq!(done_moves(&r.core, &r.ramp), 0);
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    refused(&r.confirm_as(&bob).unwrap_err(), "Ungraded");
    assert!(r.core.is_unknown(&r.order, &r.ramp), "below the floor");
    assert_eq!(r.confirmations(), 0);
    // The operator accepts the provider's word on the tuple: the same report is confirmed.
    floor_on_the_ramp(
        &mut r.core,
        rutent_contracts::provider_role::EvidenceGrade::Statement,
    );
    let before = entries(&r.core).len();
    let moved = r.confirm_as(&bob).expect("a second actor confirms it");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Done,
                ..
            }
        ),
        "{moved:?}"
    );
    assert_eq!(
        segment_state(&r.core, &r.order, &r.ramp),
        SegmentState::Settled
    );
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1);
    assert_eq!(done_moves(&r.core, &r.ramp), 1);
    // The answer was graded, and the grading is on the log with the confirmation that rests on it.
    let new = &entries(&r.core)[before..];
    assert!(
        new.iter().any(|v| matches!(v.what, What::Evidence { .. })),
        "the evidence was graded"
    );
    assert_eq!(
        new.iter()
            .filter(|v| matches!(v.what, What::ConfirmOutcome { .. }))
            .count(),
        1,
        "decided once"
    );
    admitted(&r.core);
}

/// A report is confirmed once: a second confirmation of the same report settles nothing more (`AC-6`, requirement 5).
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_report_is_settled_once_and_a_second_confirmation_settles_nothing() {
    let mut r = reported_done();
    let bob = desk("desk-b", "bob");
    let carol = desk("desk-c", "carol");
    listed(&r.core, &bob, true);
    listed(&r.core, &carol, true);
    // The provider's word meets the floor, so the report can be confirmed.
    floor_on_the_ramp(
        &mut r.core,
        rutent_contracts::provider_role::EvidenceGrade::Statement,
    );
    assert!(r.confirm_as(&bob).is_ok());
    let (settled, done, confirmations, log) = (
        settled_inputs(&r.core, &r.ramp),
        done_moves(&r.core, &r.ramp),
        r.confirmations(),
        entries(&r.core).len(),
    );
    // Refused for what it is: the segment is no longer unknown, whoever asks again.
    refused(&r.confirm_as(&carol).unwrap_err(), "NotUnknown");
    refused(&r.confirm_as(&bob).unwrap_err(), "NotUnknown");
    assert_eq!(settled_inputs(&r.core, &r.ramp), settled);
    assert_eq!(done_moves(&r.core, &r.ramp), done);
    assert_eq!(r.confirmations(), confirmations);
    assert_eq!(entries(&r.core).len(), log, "nothing more is recorded");
}

/// A failed report is confirmed as before the call existed: the segment ends failed, its reversal owed, exactly as
/// `confirm_reported_failure` takes it (`AC-6`, requirement 6).
// verifies: REQ-AUZ-4
#[test]
fn a_failed_report_is_confirmed_exactly_as_before() {
    let mut r = reported_failed();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    let moved = r.confirm_as(&bob).expect("confirmed");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Failed,
                ..
            }
        ),
        "{moved:?}"
    );
    assert_eq!(
        segment_state(&r.core, &r.order, &r.ramp),
        SegmentState::FailedReversalOwed
    );
    assert_eq!(r.confirmations(), 1);
    assert_eq!(settled_inputs(&r.core, &r.ramp), 0, "nothing settled");
    admitted(&r.core);
}

/// The transaction `segment`'s move ran under, as the provider's kept result names it.
fn moved_under(core: &mut Core, order: &Id, segment: &Id) -> String {
    let kept = core.kept_result(order, segment).expect("kept");
    let kept: serde_json::Value = serde_json::from_slice(&kept).expect("JSON");
    kept["statement"]["transaction"]
        .as_str()
        .expect("the result names its transaction")
        .to_owned()
}

/// Whether the platform holds the segment of `transaction` in flight, on its release.
fn in_flight_on_the_platform(core: &Core, transaction: &str) -> bool {
    core.fleet()
        .platform
        .lifecycle()
        .segment(transaction)
        .is_some()
}

/// How many segment records of `transaction` the log was handed.
fn segment_records(core: &Core, transaction: &str) -> usize {
    let wanted = format!("SegmentRecord {{ transaction: {:?}", id(transaction));
    entries(core)
        .iter()
        .filter(|v| format!("{:?}", v.what).contains(&wanted))
        .count()
}

/// A confirmed failure ends the segment on the platform, so its release no longer holds it in flight, and its record
/// reaches the log once. A second confirmation changes nothing.
// verifies: REQ-ORD-1, REQ-AUZ-4
#[test]
fn a_confirmed_failure_ends_the_segment_on_the_platform() {
    let mut r = reported_failed();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    let transaction = moved_under(&mut r.core, &r.order, &r.ramp);
    assert!(
        in_flight_on_the_platform(&r.core, &transaction),
        "unknown, it is in flight"
    );
    assert_eq!(segment_records(&r.core, &transaction), 0);
    r.confirm_as(&bob).expect("confirmed");
    assert!(
        !in_flight_on_the_platform(&r.core, &transaction),
        "confirmed failed, the platform holds it in flight no longer"
    );
    assert!(r.core.fleet().platform.lifecycle().has_ended(&transaction));
    assert_eq!(segment_records(&r.core, &transaction), 1);
    refused(&r.confirm_as(&bob).unwrap_err(), "NotUnknown");
    assert_eq!(segment_records(&r.core, &transaction), 1);
    admitted(&r.core);
}

/// Ending the segment frees nothing: its reversal stays owed and the order's value stays held, and Core's run goes on
/// with what is owed.
// verifies: REQ-ORD-3, INV-4
#[test]
fn a_confirmed_failure_ends_the_segment_and_leaves_its_reversal_owed_and_the_value_held() {
    let mut r = reported_failed();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    let transaction = moved_under(&mut r.core, &r.order, &r.ramp);
    let held = r.core.exposures().held().count();
    let stuck = r.core.exposures().stuck().len();
    assert!(held + stuck > 0, "its value is held");
    r.confirm_as(&bob).expect("confirmed");
    assert!(!in_flight_on_the_platform(&r.core, &transaction));
    assert_eq!(
        segment_state(&r.core, &r.order, &r.ramp),
        SegmentState::FailedReversalOwed
    );
    assert_eq!(r.core.exposures().held().count(), held);
    assert_eq!(r.core.exposures().stuck().len(), stuck);
    // The owed reversal runs on Core's own ticks: asked of the ramp, and completed.
    for _ in 0..2 {
        r.core.clock.advance(240);
        r.core.tick();
    }
    assert_eq!(
        segment_state(&r.core, &r.order, &r.ramp),
        SegmentState::ReversalComplete
    );
    admitted(&r.core);
}

/// A restart between the report and its confirmation, and another after it: the confirmation still ends the segment the
/// platform restored in flight, and once ended it stays ended, confirmed once.
// verifies: REQ-ORD-1, INV-4
#[test]
fn a_segment_confirmed_failed_across_restarts_is_ended_once_and_stays_ended() {
    let scenario = Scenario::new("execution", "AC-5", given(&[IN, EXCHANGE, QUICK, OUT]));
    let mut r = reported_failed();
    let transaction = moved_under(&mut r.core, &r.order, &r.ramp);
    r.core = scenario.restart(r.core, 1, &mut Reference);
    assert!(
        in_flight_on_the_platform(&r.core, &transaction),
        "restored in flight"
    );
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    r.confirm_as(&bob).expect("confirmed after the restart");
    assert!(!in_flight_on_the_platform(&r.core, &transaction));
    r.core = scenario.restart(r.core, 1, &mut Reference);
    assert!(!in_flight_on_the_platform(&r.core, &transaction));
    assert!(r.core.fleet().platform.lifecycle().has_ended(&transaction));
    listed(&r.core, &bob, true);
    refused(&r.confirm_as(&bob).unwrap_err(), "NotUnknown");
    r.core.tick();
    assert!(!in_flight_on_the_platform(&r.core, &transaction));
    assert_eq!(segment_records(&r.core, &transaction), 1);
    admitted(&r.core);
}

/// A confirmed done ends the segment on the platform too.
// verifies: REQ-ORD-1, REQ-ORD-33
#[test]
fn a_confirmed_done_ends_the_segment_on_the_platform() {
    let mut r = reported_done();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    // The provider's word meets the floor, so the report can be confirmed.
    floor_on_the_ramp(
        &mut r.core,
        rutent_contracts::provider_role::EvidenceGrade::Statement,
    );
    let transaction = moved_under(&mut r.core, &r.order, &r.ramp);
    assert!(in_flight_on_the_platform(&r.core, &transaction));
    r.confirm_as(&bob).expect("confirmed");
    assert!(!in_flight_on_the_platform(&r.core, &transaction));
    assert_eq!(segment_records(&r.core, &transaction), 1);
    admitted(&r.core);
}

/// A confirmation names the outcome the report states: one naming the other outcome, a done against a failed report or
/// a failed against a done one, is refused as not the report, and the report stands (`AC-6`, requirement 3: the
/// money-critical mismatch).
// verifies: REQ-AUZ-4
#[test]
fn confirmation_naming_another_outcome_than_the_reports_is_refused() {
    let bob = desk("desk-b", "bob");
    // A failed report confirmed as done.
    let mut failed = reported_failed();
    listed(&failed.core, &bob, true);
    failed.outcome = rutent_core_orch::stuck::Resolved::Done;
    refused(&failed.confirm_as(&bob).unwrap_err(), "NotTheReport");
    assert!(
        failed.core.is_unknown(&failed.order, &failed.ramp),
        "the report stands"
    );
    assert_eq!(failed.confirmations(), 0);
    assert_eq!(settled_inputs(&failed.core, &failed.ramp), 0);
    // A done report confirmed as failed.
    let mut done = reported_done();
    listed(&done.core, &bob, true);
    done.outcome = rutent_core_orch::stuck::Resolved::Failed;
    refused(&done.confirm_as(&bob).unwrap_err(), "NotTheReport");
    assert!(
        done.core.is_unknown(&done.order, &done.ramp),
        "the report stands"
    );
    assert_eq!(done.confirmations(), 0);
    assert_eq!(done_moves(&done.core, &done.ramp), 0);
    assert_eq!(settled_inputs(&done.core, &done.ramp), 0);
}

/// A done whose provider's answer does not grade yet through `CMP-EVIDENCE` (its movement is not on the public network)
/// settles nothing: the confirmation is refused as ungraded, no confirmation, result or settlement is recorded, the
/// report stands; once the movement is public the same report is confirmed and settles once (`AC-6`, `REQ-ORD-33`,
/// requirement 4).
// verifies: REQ-ORD-1, REQ-ORD-33, REQ-AUZ-4
#[test]
fn a_done_that_does_not_grade_yet_settles_nothing_and_the_report_stands() {
    let mut r = reported_done_not_public();
    let bob = desk("desk-b", "bob");
    listed(&r.core, &bob, true);
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    refused(&r.confirm_as(&bob).unwrap_err(), "Ungraded");
    assert!(r.core.is_unknown(&r.order, &r.ramp), "the report stands");
    assert_eq!(r.confirmations(), 0, "no confirmation is recorded");
    assert_eq!(settled_inputs(&r.core, &r.ramp), 0);
    assert_eq!(done_moves(&r.core, &r.ramp), 0);
    // Tried again once its movement is public, it grades and settles, once.
    movement_made_public(&mut r.core, OUT, &r.order, &r.ramp);
    let moved = r.confirm_as(&bob).expect("graded now");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Done,
                ..
            }
        ),
        "{moved:?}"
    );
    assert_eq!(r.confirmations(), 1);
    assert_eq!(settled_inputs(&r.core, &r.ramp), 1);
    assert_eq!(done_moves(&r.core, &r.ramp), 1);
    admitted(&r.core);
}

/// A report confirmed once, its order gone on to settle as a whole, is confirmed no more: asked again after the order
/// ended, the call is refused, and nothing is recorded (`AC-6`, requirement 5).
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_report_is_not_confirmed_after_its_order_ended() {
    let mut r = reported_failed();
    let bob = desk("desk-b", "bob");
    let carol = desk("desk-c", "carol");
    listed(&r.core, &bob, true);
    listed(&r.core, &carol, true);
    assert!(r.confirm_as(&bob).is_ok());
    for _ in 0..8 {
        r.core.clock.advance(2 * kit::DECLARED + 5);
        r.core.tick();
    }
    let log = entries(&r.core).len();
    let error = r.confirm_as(&carol).unwrap_err();
    refused(&error, "Resolve(");
    assert_eq!(r.confirmations(), 1, "still the one");
    assert_eq!(entries(&r.core).len(), log, "nothing more is recorded");
}

/// A shelf that holds an erasure isn't carried: `Disk::hold_only` refuses it, and the disk's records, checkpoints and
/// shelf stay as they were. The shelf handed to it differs from the disk's own (no statement kept, one erasure), and
/// the records and checkpoints handed are none, so a refusal that wrote any of them first would change the disk.
// verifies: INV-4
#[test]
fn a_shelf_with_an_erasure_is_refused_and_the_disk_is_left_as_it_was() {
    let r = reported_done_by(PROOF);
    let disk = r.core.disk().clone();
    let (records, checkpoints) = (disk.records(), disk.checkpoint_records());
    let mut shelf = disk.shelf_contents().expect("the shelf");
    let before = format!("{shelf:?}");
    assert!(!records.is_empty(), "the disk holds the log's records");
    assert!(!checkpoints.is_empty(), "the disk holds checkpoints");
    assert!(!shelf.kept.is_empty(), "the disk's shelf keeps statements");
    assert!(shelf.erased.is_empty(), "nothing erased yet");
    let first = shelf.kept[0].kept.commitment.value.clone();
    shelf.kept.clear();
    shelf.erased.push(first);
    let refusal = disk
        .hold_only(Vec::new(), Vec::new(), &shelf)
        .expect_err("a shelf with an erasure is refused");
    assert!(refusal.contains("1 erasures"), "{refusal}");
    assert_eq!(disk.records(), records, "the log's records as they were");
    assert_eq!(
        disk.checkpoint_records(),
        checkpoints,
        "the checkpoints as they were"
    );
    assert_eq!(
        format!("{:?}", disk.shelf_contents().expect("the shelf")),
        before,
        "the shelf as it was"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// A move left unknown and carried out again: what the repeat's answer can say of it (`REQ-ORD-1`).
// ---------------------------------------------------------------------------------------------------------------------

const REFUSED_REPEAT: &str =
    "the provider refused a repeat: that doesn't say what became of the original";

/// The operation takes effect, and nothing says so.
fn ran_unanswered() -> Behaviour {
    Behaviour {
        crash: Some(Crash::AfterSettle),
        ..Behaviour::default()
    }
}

/// No value moves, though the operation ended with no answer: the network records none.
fn nothing_moved() -> Behaviour {
    Behaviour {
        unrecorded: true,
        ..ran_unanswered()
    }
}

/// The across order's last deposit, at a reserve with a safe repeat and no status query, left unknown as `first`
/// says and carried out again once by Core's schedule, which the provider answers as `repeat` says. Nothing is asked
/// of it again after.
fn carried_out_again(first: Behaviour, repeat: Behaviour) -> (Core, Id, Id) {
    use rutent_core_orch::schedule::Job;
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world().script_for(OUT_UNTRACKED, "deposit", first);
    let (order, ran) = run(&mut core, across_untracked("req-refused-repeat", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[3].outcome, SegmentOutcome::Unknown(_)),
        "the deposit's outcome is not known: {segments:?}"
    );
    let deposit = segments[3].segment.clone();
    core.world().script_for(OUT_UNTRACKED, "deposit", repeat);
    core.set_cadence(Job::StuckReports, u64::MAX);
    let round = core.tick();
    assert_eq!(repeats(&core), 1, "carried out again");
    assert_eq!(round.late.len(), 1, "the repeat's answer: {:?}", round.late);
    assert!(round.late[0].kept.is_ok(), "{:?}", round.late[0]);
    core.set_status_cadence(OUT_UNTRACKED, u64::MAX);
    core.set_cadence(Job::StuckReports, 1);
    (core, order, deposit)
}

/// The order declared stuck past its time, and the one report its schedule made of the deposit.
fn reported_once(core: &mut Core, deposit: &Id) -> rutent_core_orch::schedule::Reported {
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    let mut taken: Vec<_> = round
        .reported
        .into_iter()
        .filter(|r| r.taken.is_ok() && r.unknown.segment == *deposit)
        .collect();
    assert_eq!(taken.len(), 1, "one report: {taken:?}");
    taken.remove(0)
}

/// The provider's settled answer to the deposit arriving after the repeat's refusal, signed by it and kept by Core:
/// its receipt. The platform holds the refusal as the operation's answer and gives it again, so what the provider says
/// settled is taken from the same order run with no fault, under this move's transaction.
fn settled_arrives(
    core: &mut Core,
    order: &Id,
    deposit: &Id,
) -> rutent_contracts::core_internal::Receipt {
    let word = settled_signed(core, order, deposit, &statements_key(OUT_UNTRACKED));
    core.late_delivery(order, deposit, &word).expect("kept")
}

/// The bytes of [`settled_arrives`]'s answer, signed with the provider's key `key`.
fn settled_signed(
    core: &mut Core,
    order: &Id,
    deposit: &Id,
    key: &ed25519_dalek::SigningKey,
) -> Vec<u8> {
    let (mut clean, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    let (other_order, ran) = run(&mut clean, across_untracked("req-refused-repeat", &session));
    let other = segments_of(&ran)[3].segment.clone();
    let settled: serde_json::Value =
        serde_json::from_slice(&clean.kept_result(&other_order, &other).expect("kept"))
            .expect("JSON");
    assert_eq!(settled["statement"]["outcome"]["status"], "succeeded");
    let mut word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(order, deposit).expect("kept")).expect("JSON");
    let moved = word["statement"]["transaction"]
        .as_str()
        .expect("named")
        .to_owned();
    let cleanly = settled["statement"]["transaction"]
        .as_str()
        .expect("named")
        .to_owned();
    word["statement"]["outcome"] = serde_json::from_str(
        &settled["statement"]["outcome"]
            .to_string()
            .replace(&cleanly, &moved),
    )
    .expect("JSON");
    word["made_at"] = core.clock.timestamp().as_str().into();
    rutent_conformance::signing::sign_value(&mut word, key);
    serde_json::to_vec(&word).unwrap()
}

/// The report as another actor reads it, to confirm on `maker`'s statement.
fn to_confirm(
    core: Core,
    order: &Id,
    deposit: &Id,
    report: &rutent_core_orch::schedule::Reported,
    outcome: rutent_core_orch::stuck::Resolved,
) -> Reported {
    Reported {
        version: report.taken.clone().expect("taken"),
        statement: report.statement.clone(),
        outcome,
        maker: IN,
        ramp: deposit.clone(),
        order: order.clone(),
        core,
    }
}

/// The done report confirmed by another actor, the segment settled.
fn confirmed_done(mut confirm: Reported) {
    floor_on(
        &mut confirm.core,
        OUT_UNTRACKED,
        rutent_contracts::provider_role::EvidenceGrade::Statement,
    );
    let bob = desk("desk-b", "bob");
    listed(&confirm.core, &bob, true);
    let moved = confirm.confirm_as(&bob).expect("confirmed");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Done,
                ..
            }
        ),
        "{moved:?}"
    );
    assert!(
        !confirm.core.is_unknown(&confirm.order, &confirm.ramp),
        "closed"
    );
    admitted(&confirm.core);
}

/// A refusal that lifts at a known time is a pause: it files no report, so the move stays unknown and the one report
/// it has stays free for the answer, which is reported when it arrives.
// verifies: REQ-ORD-1, INV-4
#[test]
fn a_repeat_refused_until_a_known_time_files_no_report_and_leaves_its_place_for_the_answer() {
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::RefuseLifting));
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    assert!(round.reported.is_empty(), "{:?}", round.reported);
    assert!(core.is_unknown(&order, &deposit), "still unknown");
    let settled = settled_arrives(&mut core, &order, &deposit);
    core.clock.advance(10);
    let mut reported = core.tick().reported;
    assert_eq!(reported.len(), 1, "{reported:?}");
    let report = reported.remove(0);
    assert_eq!((report.statement.clone(), report.warning), (settled, None));
    confirmed_done(to_confirm(
        core,
        &order,
        &deposit,
        &report,
        rutent_core_orch::stuck::Resolved::Done,
    ));
}

/// Where a refusal and the provider's settled answer are both kept before the report is made, the answer is reported,
/// whichever came first.
// verifies: REQ-ORD-1, INV-4
#[test]
fn a_settled_answer_is_reported_before_a_refusal_kept_ahead_of_it() {
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let settled = settled_arrives(&mut core, &order, &deposit);
    let report = reported_once(&mut core, &deposit);
    assert_eq!((report.statement.clone(), report.warning), (settled, None));
    confirmed_done(to_confirm(
        core,
        &order,
        &deposit,
        &report,
        rutent_core_orch::stuck::Resolved::Done,
    ));
}

/// A report resting on a refusal is not confirmed once the move's provider has answered settled: it is declined, and
/// the answer is then reported by itself.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_refusals_report_is_not_confirmed_once_the_provider_has_answered() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, Some(REFUSED_REPEAT), "{report:?}");
    let settled = settled_arrives(&mut core, &order, &deposit);
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let refusal = confirm.confirm_as(&bob).expect_err("refused");
    refused(
        &refusal,
        "its provider has since answered: decline this report",
    );
    let mut core = confirm.core;
    assert!(core.is_unknown(&order, &deposit), "nothing closes it");
    // Declined, on another maker's statement, through Core's entry point.
    core.registers()
        .permit(&bob, rutent_core_authz::roles::Permission::DeclineOutcome);
    let other = by_maker(&mut core, &order, &deposit, IN);
    let declined = core
        .decline_reported_outcome(
            &order,
            &deposit,
            &bob,
            rutent_core_orch::schedule::ReportNamed {
                outcome: Resolved::Failed,
                version: confirm.version,
                evidence: &report.statement,
            },
            &other,
        )
        .expect("fed");
    assert!(
        matches!(
            declined,
            Ok(rutent_core_orch::stuck::Moved::Declined { .. })
        ),
        "declined: {declined:?}"
    );
    core.clock.advance(10);
    let mut reported = core.tick().reported;
    assert_eq!(reported.len(), 1, "{reported:?}");
    let done = reported.remove(0);
    assert_eq!((done.statement.clone(), done.warning), (settled, None));
    confirmed_done(to_confirm(core, &order, &deposit, &done, Resolved::Done));
}

/// Right after a restart, before any tick, the warning and the guard still stand: both read the statements kept.
// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn right_after_a_restart_a_refusals_report_keeps_its_warning_and_its_guard() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let report = reported_once(&mut core, &deposit);
    settled_arrives(&mut core, &order, &deposit);
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    let mut core = Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference);
    let warning = rutent_core_orch::schedule::report_warning(
        &mut core.ports(),
        &order,
        &deposit,
        &report.statement,
    );
    assert_eq!(warning, Some(REFUSED_REPEAT));
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let refusal = confirm.confirm_as(&bob).expect_err("refused");
    refused(
        &refusal,
        "its provider has since answered: decline this report",
    );
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// The same where the repeat is refused for good.
// verifies: REQ-ORD-1, INV-4
#[test]
fn a_repeat_refused_for_good_leaves_a_move_that_went_out_unknown() {
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, Some(REFUSED_REPEAT), "{report:?}");
    assert!(core.is_unknown(&order, &deposit), "nothing closes it");
    admitted(&core);
}

/// The original moved nothing and the repeat answers failed: that is the provider's word on the operation, reported as
/// failed with no warning.
// verifies: REQ-ORD-1
#[test]
fn a_repeat_that_answers_failed_is_reported_failed() {
    let (core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(
        core,
        &order,
        &deposit,
        &report,
        rutent_core_orch::stuck::Resolved::Failed,
    );
    confirm
        .confirm_as(&bob)
        .expect("the report is the failed one");
    admitted(&confirm.core);
}

/// The deposit whose provider did nothing, said it couldn't tell, and answers the repeat `failed`: reported failed.
fn reported_failed_by_its_repeat() -> (Core, Id, Id, rutent_core_orch::schedule::Reported) {
    let (mut core, order, deposit) = left_unknown_by_its_word();
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let round = asked_after(&mut core, 10, Some(Behaviour::act(Act::Fail)));
    assert_eq!(round.late.len(), 1, "{:?}", round.late);
    core.set_status_cadence(OUT_UNTRACKED, u64::MAX);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, None, "{report:?}");
    assert!(core.is_unknown(&order, &deposit), "reported, not confirmed");
    (core, order, deposit, report)
}

/// Core restarts between the repeat's refusal and any grading of it: the kept answer is judged as before, and the move
/// is still unknown.
// verifies: REQ-ORD-1, NFR-6, INV-4
#[test]
fn a_refused_repeat_judged_after_a_restart_still_leaves_the_move_unknown() {
    let (core, order, deposit) = carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    let mut core = Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference);
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, Some(REFUSED_REPEAT), "{report:?}");
    assert!(core.is_unknown(&order, &deposit), "nothing closes it");
    admitted(&core);
}

/// A move that was really refused still has its way out: another actor, on another maker's statement, confirms the
/// report failed.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn another_actor_still_closes_a_really_refused_move_as_failed() {
    let (mut core, order, deposit) =
        carried_out_again(nothing_moved(), Behaviour::act(Act::Refuse));
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, Some(REFUSED_REPEAT), "{report:?}");
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = Reported {
        version: report.taken.clone().expect("taken"),
        statement: report.statement.clone(),
        outcome: rutent_core_orch::stuck::Resolved::Failed,
        maker: IN,
        ramp: deposit.clone(),
        order: order.clone(),
        core,
    };
    let moved = confirm.confirm_as(&bob).expect("confirmed");
    assert!(
        matches!(
            moved,
            rutent_core_orch::stuck::Moved::CarriedOut {
                resolved: rutent_core_orch::stuck::Resolved::Failed,
                ..
            }
        ),
        "{moved:?}"
    );
    assert!(!confirm.core.is_unknown(&order, &deposit), "closed");
    admitted(&confirm.core);
}

/// A refusal lifting at `lifts_at`.
fn refused_until(lifts_at: &str) -> Behaviour {
    Behaviour {
        lifts_at: Some(lifts_at.to_owned()),
        ..Behaviour::act(Act::RefuseLifting)
    }
}

/// One tick `seconds` on, the deposit's provider answering as `next` says where it is asked: a script waits until it
/// is consumed, so one is given only where the provider is to be asked.
fn asked_after(
    core: &mut Core,
    seconds: u64,
    next: Option<Behaviour>,
) -> rutent_core_orch::schedule::Round {
    if let Some(next) = next {
        core.world().script_for(OUT_UNTRACKED, "deposit", next);
    }
    core.clock.advance(seconds);
    core.tick()
}

/// The late settled answer `round` kept is reported done past the order's time, and another actor confirms it.
fn settled_is_reported_and_confirmed(mut core: Core, order: Id, deposit: Id) {
    core.set_status_cadence(OUT_UNTRACKED, u64::MAX);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, None, "{report:?}");
    confirmed_done(to_confirm(
        core,
        &order,
        &deposit,
        &report,
        rutent_core_orch::stuck::Resolved::Done,
    ));
}

/// An `unknown` of a provider that can't tell what became of the operation, and did nothing about it now.
fn untold() -> Behaviour {
    Behaviour {
        untold: true,
        ..Behaviour::default()
    }
}

/// The deposit left unknown by its provider's own signed `unknown`, which decides nothing.
fn left_unknown_by_its_word() -> (Core, Id, Id) {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world().script_for(OUT_UNTRACKED, "deposit", untold());
    let (order, ran) = run(&mut core, across_untracked("req-refused-repeat", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[3].outcome, SegmentOutcome::Unknown(_)),
        "{segments:?}"
    );
    let deposit = segments[3].segment.clone();
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, u64::MAX);
    (core, order, deposit)
}

/// An `unknown` decides nothing: the provider is asked again, by Core's repeat alone, until it answers; the same
/// `unknown` again is kept once; the `settled` then is reported and confirmed.
// verifies: REQ-ORD-1, AC-5
#[test]
fn an_unknown_answer_does_not_end_the_repeats() {
    let (mut core, order, deposit) = left_unknown_by_its_word();
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let round = asked_after(&mut core, 10, Some(untold()));
    assert_eq!(round.late.len(), 1, "asked again: {:?}", round.late);
    let before = entries(&core).len();
    let round = asked_after(&mut core, 20, Some(untold()));
    assert_eq!(round.late.len(), 1, "and again: {:?}", round.late);
    let added: Vec<_> = entries(&core)[before..]
        .iter()
        .map(|v| format!("{:?}", v.what))
        .collect();
    assert!(
        added.iter().all(|what| ["Decide", "Effect", "Result"]
            .iter()
            .any(|k| what.starts_with(k))),
        "the same answer is no new statement: {added:#?}"
    );
    assert_eq!(added.len(), 3, "{added:#?}");
    let round = asked_after(&mut core, 20, Some(Behaviour::default()));
    assert_eq!(round.late.len(), 1, "{:?}", round.late);
    let round = asked_after(&mut core, 20, None);
    assert!(
        round.late.is_empty(),
        "a settled answer ends the repeats: {:?} after {} repeats",
        round.late,
        repeats(&core)
    );
    settled_is_reported_and_confirmed(core, order, deposit);
}

/// How many decisions, effects and results of a segment move repeated the log holds.
fn repeat_asks(core: &Core) -> (usize, usize, usize) {
    let (mut decided, mut results) = (0, 0);
    let mut effects = Vec::new();
    for (receipt, entry) in core.log().entries().iter() {
        let Entry::Verified(v) = entry else {
            continue;
        };
        match &v.what {
            What::Decide { request, .. }
                if matches!(request.action, Action::RepeatOperation { .. }) =>
            {
                decided += 1;
            }
            What::Effect {
                action: Action::RepeatOperation { .. },
                ..
            } => effects.push(receipt.clone()),
            What::Result { effect } if effects.contains(effect) => results += 1,
            _ => {}
        }
    }
    (decided, effects.len(), results)
}

/// A refusal that lifts at a known time is asked again at that time and not before, across a restart. Before it Core
/// asks the platform alone: no entry is written, and the segment counts as not tried, so it is asked at the first tick
/// its time has passed.
// verifies: REQ-ORD-1, NFR-6
#[test]
fn a_lifting_refusal_is_asked_again_at_its_time_and_not_before_across_a_restart() {
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world()
        .script_for(OUT_UNTRACKED, "deposit", ran_unanswered());
    let (order, ran) = run(&mut core, across_untracked("req-refused-repeat", &session));
    let deposit = segments_of(&ran)[3].segment.clone();
    // About an hour after the scenario's start.
    let lifts = "2026-11-09T02:00:00Z";
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, u64::MAX);
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let round = asked_after(&mut core, 10, Some(refused_until(lifts)));
    assert_eq!(round.late.len(), 1, "{:?}", round.late);
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    let mut core = Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference);
    let before = repeat_asks(&core);
    for _ in 0..3 {
        let round = asked_after(&mut core, 1_000, None);
        assert!(
            round.late.is_empty(),
            "nothing before its time {:?}",
            round.late
        );
    }
    assert_eq!(repeat_asks(&core), before, "no entry before its time");
    // Due by this cadence only if none of those rounds counted as a try.
    core.set_status_cadence(OUT_UNTRACKED, 3_000);
    let round = asked_after(&mut core, 700, Some(untold()));
    assert_eq!(round.late.len(), 1, "asked at its time: {:?}", round.late);
    let (decided, effects, results) = before;
    assert_eq!(
        repeat_asks(&core),
        (decided + 1, effects + 1, results + 1),
        "its decision, its effect and its result"
    );
    let round = asked_after(&mut core, 3_000, Some(Behaviour::default()));
    assert_eq!(round.late.len(), 1, "{:?}", round.late);
    settled_is_reported_and_confirmed(core, order, deposit);
}

/// A refusal naming a far time doesn't switch off the questions: it is asked again after 24 hours. Its `lifts_at`
/// alone changed, the refusal again is no second statement kept.
// verifies: REQ-ORD-1
#[test]
fn a_refusal_lifting_far_off_is_asked_again_after_a_day() {
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), refused_until("2099-01-01T00:00:00Z"));
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let kept = kept_of(&mut core, &order, &deposit);
    let round = asked_after(&mut core, 23 * 3_600, None);
    assert!(round.late.is_empty(), "not yet");
    let again = refused_until("2099-02-01T00:00:00Z");
    let round = asked_after(&mut core, 3_600, Some(again));
    assert_eq!(round.late.len(), 1, "asked after a day: {:?}", round.late);
    assert_eq!(kept_of(&mut core, &order, &deposit), kept, "kept once");
}

/// How many statements Core keeps of the segment's move.
fn kept_of(core: &mut Core, order: &Id, segment: &Id) -> usize {
    use rutent_core_orch::schedule::Ports as _;
    core.ports()
        .reversals()
        .kept_statement_receipts(order, segment)
        .len()
}

/// An answer held as late that Core hasn't said it kept is not replaced: the repeat waits until it has.
// verifies: NFR-6, AC-5
#[test]
fn a_late_answer_not_yet_kept_is_not_replaced() {
    use rutent_core_orch::schedule::Ports as _;
    let (mut core, order, deposit) = left_unknown_by_its_word();
    core.world().script_for(OUT_UNTRACKED, "deposit", untold());
    let transaction = core
        .ports()
        .segments()
        .sent(&order, &deposit)
        .expect("sent")
        .0
        .as_str()
        .to_owned();
    let asked = std::collections::BTreeSet::from([transaction.clone()]);
    core.fleet_mut()
        .platform
        .repeat_operation(OUT_UNTRACKED, &transaction);
    let held = core.fleet_mut().platform.late_answers(&asked);
    assert_eq!(held.len(), 1, "the repeat's answer, held");
    let received = core.operations_received(OUT_UNTRACKED);
    core.world()
        .script_for(OUT_UNTRACKED, "deposit", Behaviour::default());
    core.fleet_mut()
        .platform
        .repeat_operation(OUT_UNTRACKED, &transaction);
    assert_eq!(
        core.operations_received(OUT_UNTRACKED),
        received,
        "it waits"
    );
    assert_eq!(core.fleet_mut().platform.late_answers(&asked), held);
    assert!(core.fleet_mut().platform.late_kept(&transaction));
    core.fleet_mut()
        .platform
        .repeat_operation(OUT_UNTRACKED, &transaction);
    assert_eq!(core.operations_received(OUT_UNTRACKED), received + 1);
}

/// A final refusal decides: it isn't asked again, and Core writes nothing for a repeat that wouldn't run.
// verifies: REQ-ORD-1, INV-8
#[test]
fn a_final_refusal_is_not_asked_again() {
    let (mut core, _, _) = carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let asks = repeat_asks(&core);
    for _ in 0..3 {
        let round = asked_after(&mut core, 100_000, None);
        assert!(round.late.is_empty(), "{:?}", round.late);
    }
    assert_eq!(
        repeat_asks(&core),
        asks,
        "no entry after an answer that decides"
    );
}

/// While a late answer waits for Core to keep it the platform runs no repeat, so Core writes none.
// verifies: NFR-6, AC-5
#[test]
fn no_repeat_is_written_while_a_late_answer_is_not_kept() {
    let (mut core, order, deposit) = left_unknown_by_its_word();
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let transaction = {
        use rutent_core_orch::schedule::Ports as _;
        core.ports()
            .segments()
            .sent(&order, &deposit)
            .expect("sent")
            .0
            .as_str()
            .to_owned()
    };
    core.world().script_for(OUT_UNTRACKED, "deposit", untold());
    core.fleet_mut()
        .platform
        .repeat_operation(OUT_UNTRACKED, &transaction);
    let asks = repeat_asks(&core);
    let round = asked_after(&mut core, 20, None);
    assert_eq!(
        round.late.len(),
        1,
        "the held answer, kept: {:?}",
        round.late
    );
    assert_eq!(repeat_asks(&core), asks, "no entry while it wasn't kept");
    let round = asked_after(&mut core, 20, Some(untold()));
    assert_eq!(round.late.len(), 1, "{:?}", round.late);
    assert_eq!(
        repeat_asks(&core),
        (asks.0 + 1, asks.1 + 1, asks.2 + 1),
        "then asked once"
    );
}

/// A report of a segment's move is declined only by another actor than the one that reported it and than the
/// segment's provider, permitted `DeclineOutcome`, naming the exact report.
// verifies: REQ-AUZ-1, REQ-AUZ-4
#[test]
fn a_segments_report_is_declined_by_another_permitted_actor_naming_it() {
    use rutent_core_orch::schedule::NotConfirmed;
    use rutent_core_orch::stuck::{Moved, ResolveError, Resolved};
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let report = reported_once(&mut core, &deposit);
    let version = report.taken.clone().expect("taken");
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let other = by_maker(&mut core, &order, &deposit, IN);
    let decline = |core: &mut Core, who: &rutent_contracts::core_internal::Actor, version| {
        core.decline_reported_outcome(
            &order,
            &deposit,
            who,
            rutent_core_orch::schedule::ReportNamed {
                outcome: Resolved::Failed,
                version,
                evidence: &report.statement,
            },
            &other,
        )
        .expect("fed")
    };
    let unpermitted = decline(&mut core, &bob, version);
    assert!(
        matches!(unpermitted, Ok(Moved::NotPermitted(_))),
        "{unpermitted:?}"
    );
    core.registers()
        .permit(&bob, rutent_core_authz::roles::Permission::DeclineOutcome);
    let provider = desk("desk-b", OUT_UNTRACKED);
    let own = decline(&mut core, &provider, version);
    assert!(
        matches!(own, Err(NotConfirmed::ConfirmerIsProvider)),
        "{own:?}"
    );
    let stale = decline(&mut core, &bob, version + 1);
    assert!(
        matches!(
            stale,
            Err(NotConfirmed::Refused(ResolveError::NotTheReport))
        ),
        "{stale:?}"
    );
    let declined = decline(&mut core, &bob, version);
    assert!(
        matches!(declined, Ok(Moved::Declined { .. })),
        "{declined:?}"
    );
    assert!(core.is_unknown(&order, &deposit), "nothing is settled");
    admitted(&core);
}

/// The warning of a move its provider answered both ways.
const ALSO_FAILED: &str = "its provider also said failed: check the movement outside the provider";

/// The ramp's answer to Core's status question, saying instead that the transfer failed.
fn saying_failed(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    nested_changed(world, bytes, QUICK, |r| {
        let evidence = r["statement"]["outcome"]["evidence"].clone();
        r["statement"]["outcome"] = serde_json::json!({ "status": "failed", "evidence": evidence });
    })
}

/// A provider with a status query answers `failed` and then `settled`: the path with no second actor takes neither, and
/// the move waits for the stuck path, where it is reported done with its warning.
// verifies: REQ-ORD-1, AC-6, INV-4
#[test]
fn a_settled_status_answer_after_a_failed_one_settles_nothing_by_itself() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-both-answers", Behaviour::act(Act::Unknown));
    core.faults.status_answer = Some(saying_failed);
    let failed = asked_again(&mut core, &ramp);
    assert!(failed.kept.is_some(), "{failed:?}");
    let word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(&order, &ramp).expect("kept")).expect("JSON");
    assert_eq!(word["statement"]["outcome"]["status"], "failed", "{word}");
    core.faults.status_answer = None;
    let settled = asked_again(&mut core, &ramp);
    assert!(settled.kept.is_some(), "{settled:?}");
    assert_eq!(settled.settled, None, "{settled:?}");
    assert!(core.is_unknown(&order, &ramp), "{settled:?}");
    assert_eq!(settled_inputs(&core, &ramp), 0);
    core.set_status_cadence(QUICK, u64::MAX);
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    let contradicted: Vec<_> = round.contradicted.iter().map(|u| &u.segment).collect();
    assert_eq!(contradicted, [&ramp]);
    let mut reported: Vec<_> = round
        .reported
        .into_iter()
        .filter(|r| r.taken.is_ok())
        .collect();
    assert_eq!(reported.len(), 1, "{reported:?}");
    let report = reported.remove(0);
    assert_eq!(report.warning, Some(ALSO_FAILED), "{report:?}");
    assert_eq!(
        outcomes_reported(&core),
        [rutent_contracts::core_internal::MoveOutcome::Done]
    );
    admitted(&core);
}

/// The outcomes the log holds reports of.
fn outcomes_reported(core: &Core) -> Vec<rutent_contracts::core_internal::MoveOutcome> {
    entries(core)
        .iter()
        .filter_map(|v| match &v.what {
            What::ReportOutcome { request, .. } => Some(request.outcome),
            _ => None,
        })
        .collect()
}

/// A `failed` kept ahead of a `settled` is not reported: the `settled` is, and its warning is on the report's line and
/// on the line of what is confirmed or declined.
// verifies: REQ-ORD-1, AC-6, INV-4
#[test]
fn a_failed_answer_kept_first_is_not_reported_once_a_settled_one_is_kept() {
    use rutent_core_orch::schedule::report_warning;
    let (mut core, order, deposit) = left_unknown_by_its_word();
    core.set_status_cadence(OUT_UNTRACKED, 10);
    let round = asked_after(&mut core, 10, Some(Behaviour::act(Act::Fail)));
    assert_eq!(round.late.len(), 1, "{:?}", round.late);
    assert!(round.contradicted.is_empty(), "{:?}", round.contradicted);
    core.set_status_cadence(OUT_UNTRACKED, u64::MAX);
    let settled = settled_arrives(&mut core, &order, &deposit);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.statement, settled, "{report:?}");
    assert_eq!(report.warning, Some(ALSO_FAILED), "{report:?}");
    assert_eq!(
        outcomes_reported(&core),
        [rutent_contracts::core_internal::MoveOutcome::Done]
    );
    assert_eq!(
        report_warning(&mut core.ports(), &order, &deposit, &report.statement),
        Some(ALSO_FAILED)
    );
}

/// No `failed` is confirmed while a `settled` of the move's own provider is kept, whatever the report rests on: it is
/// declined, and the `settled` is then reported by itself.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_failed_report_is_not_confirmed_while_the_provider_says_it_settled() {
    use rutent_core_orch::stuck::{Moved, Resolved};
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let settled = settled_arrives(&mut core, &order, &deposit);
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let refusal = confirm.confirm_as(&bob).expect_err("refused");
    refused(
        &refusal,
        "its provider has since answered: decline this report",
    );
    let mut core = confirm.core;
    assert!(core.is_unknown(&order, &deposit), "nothing closes it");
    {
        use rutent_core_orch::schedule::report_warning;
        // What the confirmation's and the decline's line say of the failed report still standing.
        assert_eq!(
            report_warning(&mut core.ports(), &order, &deposit, &report.statement),
            Some(ALSO_FAILED)
        );
    }
    core.registers()
        .permit(&bob, rutent_core_authz::roles::Permission::DeclineOutcome);
    let other = by_maker(&mut core, &order, &deposit, IN);
    let declined = core
        .decline_reported_outcome(
            &order,
            &deposit,
            &bob,
            rutent_core_orch::schedule::ReportNamed {
                outcome: Resolved::Failed,
                version: confirm.version,
                evidence: &report.statement,
            },
            &other,
        )
        .expect("fed");
    assert!(
        matches!(declined, Ok(Moved::Declined { .. })),
        "{declined:?}"
    );
    core.clock.advance(10);
    let mut taken: Vec<_> = core
        .tick()
        .reported
        .into_iter()
        .filter(|r| r.taken.is_ok())
        .collect();
    assert_eq!(taken.len(), 1, "{taken:?}");
    let done = taken.remove(0);
    assert_eq!(
        done.statement, settled,
        "the settled answer is reported by itself"
    );
    assert_eq!(done.warning, Some(ALSO_FAILED), "{done:?}");
    assert!(core.is_unknown(&order, &deposit), "until it is confirmed");
}

/// What of a clean settled result a case changes before its provider signs it, and what Core then says of a `failed`.
struct NotAccepted {
    cause: &'static str,
    /// Which segment of the across order is left unknown: its last deposit (3), or its conversion (1).
    segment: usize,
    change: fn(&mut serde_json::Value),
    refusal: &'static str,
}

/// An amount of the outcome, divided by or multiplied by ten.
fn tenfold(outcome: &mut serde_json::Value, field: &str, up: bool) {
    let amount = outcome[field].as_str().expect("an amount").to_owned();
    let changed = if up {
        format!("{amount}0")
    } else {
        amount[..amount.len() - 1].to_owned()
    };
    outcome[field] = changed.into();
}

const NOT_ACCEPTED: [NotAccepted; 6] = [
    NotAccepted {
        cause: "amount",
        segment: 3,
        change: |o| tenfold(o, "amount_out", true),
        refusal: "its provider says it settled, but on terms Core doesn't accept: it gives out more than it took in, \
                  or than its quote and slippage allow",
    },
    NotAccepted {
        cause: "undeclared remainder",
        segment: 3,
        change: |o| {
            tenfold(o, "amount_in", false);
            tenfold(o, "amount_out", false);
            o["fee"]["amount"] = "0".into();
        },
        refusal: "its provider says it settled, but on terms Core doesn't accept: it took in less than stated, where \
                  no remainder is declared",
    },
    NotAccepted {
        cause: "fee in another asset",
        segment: 3,
        change: |o| o["fee"]["asset"] = "EUR".into(),
        refusal: "its provider says it settled, but on terms Core doesn't accept: its fee is in another asset than \
                  the one taken in",
    },
    NotAccepted {
        cause: "conversion outside slippage",
        segment: 1,
        change: |o| tenfold(o, "amount_out", true),
        refusal: "its provider says it settled, but on terms Core doesn't accept: it gives out more than it took in, \
                  or than its quote and slippage allow",
    },
    NotAccepted {
        cause: "unreadable body",
        segment: 3,
        change: |o| {
            o.as_object_mut()
                .expect("an outcome")
                .remove("amount_out")
                .expect("stated");
        },
        refusal: "its provider has a result of the move Core can't read",
    },
    NotAccepted {
        cause: "unknown outcome word",
        segment: 3,
        change: |o| o["status"] = "completed".into(),
        refusal: "its provider has a result of the move Core can't read",
    },
];

/// The across order with its `segment`th move left unknown by its provider's own signed `unknown`, and that provider.
fn unknown_at(segment: usize) -> (Core, Id, Id, &'static str) {
    let (provider, operation) = if segment == 3 {
        (OUT_UNTRACKED, "deposit")
    } else {
        (EXCHANGE, "conversion")
    };
    let (mut core, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    core.world()
        .script_for(provider, operation, Behaviour::act(Act::Unknown));
    core.world()
        .script_for(provider, "status_query", Behaviour::act(Act::Refuse));
    let (order, ran) = run(&mut core, across_untracked("req-refused-repeat", &session));
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[segment].outcome, SegmentOutcome::Unknown(_)),
        "{segments:?}"
    );
    let left = segments[segment].segment.clone();
    // Nothing is asked of the provider again: only the case's statements arrive.
    core.set_status_cadence(provider, u64::MAX);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, u64::MAX);
    (core, order, left, provider)
}

/// `provider`'s signed result of the move of `segment`, its outcome the one the same order settles that move on with no
/// fault, under this move's transaction, changed by `change`.
fn signed_result(
    core: &mut Core,
    order: &Id,
    segment: &Id,
    (provider, at): (&str, usize),
    change: fn(&mut serde_json::Value),
) -> Vec<u8> {
    let (mut clean, session) = core_with("AC-5", &[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    let (other_order, ran) = run(&mut clean, across_untracked("req-refused-repeat", &session));
    let other = segments_of(&ran)[at].segment.clone();
    let settled: serde_json::Value =
        serde_json::from_slice(&clean.kept_result(&other_order, &other).expect("kept"))
            .expect("JSON");
    assert_eq!(settled["statement"]["outcome"]["status"], "succeeded");
    let mut word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(order, segment).expect("kept")).expect("JSON");
    let moved = word["statement"]["transaction"]
        .as_str()
        .expect("named")
        .to_owned();
    let cleanly = settled["statement"]["transaction"]
        .as_str()
        .expect("named")
        .to_owned();
    word["statement"]["outcome"] = serde_json::from_str(
        &settled["statement"]["outcome"]
            .to_string()
            .replace(&cleanly, &moved),
    )
    .expect("JSON");
    change(&mut word["statement"]["outcome"]);
    word["made_at"] = core.clock.timestamp().as_str().into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(provider));
    serde_json::to_vec(&word).unwrap()
}

/// [`signed_result`] saying the move failed.
fn signed_failed(core: &mut Core, order: &Id, segment: &Id, of: (&str, usize)) -> Vec<u8> {
    signed_result(core, order, segment, of, |o| {
        let evidence = o["evidence"].clone();
        *o = serde_json::json!({ "status": "failed", "evidence": evidence });
    })
}

/// One tick past the declared time, its stuck reports run.
fn round_stuck(core: &mut Core) -> rutent_core_orch::schedule::Round {
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick()
}

fn contradicted_of(round: &rutent_core_orch::schedule::Round) -> Vec<Id> {
    round
        .contradicted
        .iter()
        .map(|u| u.segment.clone())
        .collect()
}

/// A `failed` is not reported while its provider also has a result of the move Core doesn't accept, whichever check it
/// fails, and the two are counted as contradicting each other.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn no_failed_is_reported_beside_a_result_core_does_not_accept() {
    let mut wrong = Vec::new();
    for case in &NOT_ACCEPTED {
        let (mut core, order, segment, provider) = unknown_at(case.segment);
        let of = (provider, case.segment);
        let failed = signed_failed(&mut core, &order, &segment, of);
        core.late_delivery(&order, &segment, &failed).expect("kept");
        let other = signed_result(&mut core, &order, &segment, of, case.change);
        core.late_delivery(&order, &segment, &other).expect("kept");
        let round = round_stuck(&mut core);
        let reported = outcomes_reported(&core);
        if !reported.is_empty() || contradicted_of(&round) != [segment] {
            wrong.push((case.cause, reported, contradicted_of(&round)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A `failed` report standing is not confirmed once its provider has a result of the move Core doesn't accept: the
/// confirmer is told which check it fails, and the report's line and the counter say the provider answered both ways.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn no_failed_is_confirmed_beside_a_result_core_does_not_accept() {
    use rutent_core_orch::schedule::report_warning;
    use rutent_core_orch::stuck::Resolved;
    let mut wrong = Vec::new();
    for case in &NOT_ACCEPTED {
        let (mut core, order, segment, provider) = unknown_at(case.segment);
        let of = (provider, case.segment);
        let failed = signed_failed(&mut core, &order, &segment, of);
        core.late_delivery(&order, &segment, &failed).expect("kept");
        core.clock.advance(2 * kit::DECLARED + 5);
        core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
        let report = reported_once_now(&mut core, &segment);
        let other = signed_result(&mut core, &order, &segment, of, case.change);
        core.late_delivery(&order, &segment, &other).expect("kept");
        let warning = report_warning(&mut core.ports(), &order, &segment, &report.statement);
        core.clock.advance(10);
        let round = core.tick();
        let contradicted = contradicted_of(&round);
        let bob = desk("desk-b", "bob");
        listed(&core, &bob, true);
        // Another maker's, of another party than the mover's.
        let maker = if case.segment == 3 { IN } else { OUT_UNTRACKED };
        let by_another = {
            let mut word: serde_json::Value = serde_json::from_slice(&failed).expect("JSON");
            word["maker"] = maker.into();
            rutent_conformance::signing::sign_value(&mut word, &statements_key(maker));
            serde_json::to_vec(&word).unwrap()
        };
        let mut confirm = to_confirm(core, &order, &segment, &report, Resolved::Failed);
        let answered = format!(
            "{:?}",
            confirm.confirm_naming(&bob, confirm.version, &by_another)
        );
        if !answered.contains(case.refusal)
            || warning != Some(ALSO_FAILED)
            || contradicted != [segment.clone()]
            || !confirm.core.is_unknown(&order, &segment)
        {
            wrong.push((case.cause, answered, warning, contradicted));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The one report the next tick makes of `segment`.
fn reported_once_now(core: &mut Core, segment: &Id) -> rutent_core_orch::schedule::Reported {
    let round = core.tick();
    let mut taken: Vec<_> = round
        .reported
        .into_iter()
        .filter(|r| r.taken.is_ok() && r.unknown.segment == *segment)
        .collect();
    assert_eq!(taken.len(), 1, "one report: {taken:?}");
    taken.remove(0)
}

/// A deposit its repeat was refused for good, reported failed: the provider's `succeeded` giving out more than it took
/// in arrives, and another actor's confirmation closes nothing.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_refusals_report_is_not_confirmed_beside_a_success_core_does_not_accept() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::Refuse));
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.warning, Some(REFUSED_REPEAT), "{report:?}");
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let more = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |o| {
        tenfold(o, "amount_out", true)
    });
    core.late_delivery(&order, &deposit, &more).expect("kept");
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let refusal = confirm
        .confirm_naming(&bob, confirm.version, &by_in)
        .expect_err("refused");
    refused(&refusal, "on terms Core doesn't accept");
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// The world of [`across_untracked`] reopened.
fn reopened_untracked(core: Core) -> Core {
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
    Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference)
}

/// A `failed`, or a final refusal, kept before its provider retired the key it signed with is judged as it was when
/// Core took it: it is reported, and another actor confirms it.
fn confirmed_with_the_key_retired(restarted: bool, refused: bool) {
    use rutent_core_orch::stuck::{Moved, Resolved};
    let (mut core, order, deposit) = if refused {
        carried_out_again(nothing_moved(), Behaviour::act(Act::Refuse))
    } else {
        let (mut core, order, deposit, _) = unknown_at(3);
        let failed = signed_failed(&mut core, &order, &deposit, (OUT_UNTRACKED, 3));
        core.late_delivery(&order, &deposit, &failed).expect("kept");
        (core, order, deposit)
    };
    // Retired later than anything kept was made.
    core.clock.advance(10);
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    if restarted {
        core = reopened_untracked(core);
    }
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    assert_eq!(
        report.warning,
        refused.then_some(REFUSED_REPEAT),
        "{report:?}"
    );
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let moved = confirm.confirm_as(&bob).expect("confirmed");
    assert!(
        matches!(
            moved,
            Moved::CarriedOut {
                resolved: Resolved::Failed,
                ..
            }
        ),
        "{moved:?}"
    );
}

// verifies: REQ-ORD-1, REQ-AUZ-4
#[test]
fn a_failed_kept_before_its_providers_key_was_retired_is_reported_and_confirmed() {
    confirmed_with_the_key_retired(false, false);
}

// verifies: REQ-ORD-1, REQ-AUZ-4, NFR-6
#[test]
fn a_failed_kept_before_its_providers_key_was_retired_is_confirmed_after_a_restart() {
    confirmed_with_the_key_retired(true, false);
}

// verifies: REQ-ORD-1, REQ-AUZ-4
#[test]
fn a_refusal_kept_before_its_providers_key_was_retired_is_reported_and_confirmed() {
    confirmed_with_the_key_retired(false, true);
}

// verifies: REQ-ORD-1, REQ-AUZ-4, NFR-6
#[test]
fn a_refusal_kept_before_its_providers_key_was_retired_is_confirmed_after_a_restart() {
    confirmed_with_the_key_retired(true, true);
}

/// A `succeeded` kept before its provider retired the key it signed with still says settled: no `failed` is confirmed
/// beside it.
fn a_success_with_the_key_retired_blocks(restarted: bool) {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    settled_arrives(&mut core, &order, &deposit);
    // Retired later than anything kept was made.
    core.clock.advance(10);
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    if restarted {
        core = reopened_untracked(core);
    }
    core.clock.advance(10);
    let contradicted = contradicted_of(&core.tick());
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let answered = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    assert!(
        answered.contains("its provider has since answered: decline this report"),
        "{answered}"
    );
    assert_eq!(contradicted, std::slice::from_ref(&deposit));
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_success_kept_before_its_providers_key_was_retired_still_blocks_a_failed() {
    a_success_with_the_key_retired_blocks(false);
}

// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_success_kept_before_its_providers_key_was_retired_still_blocks_after_a_restart() {
    a_success_with_the_key_retired_blocks(true);
}

/// How many results the log holds as stated entries.
fn result_entries(core: &Core) -> usize {
    core.log()
        .entries()
        .iter()
        .filter(|(_, e)| {
            matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                if s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE)
        })
        .count()
}

/// A result handed in that the log can't take then is written by the next round, once, whether or not it counts.
// verifies: REQ-AUZ-4, NFR-6, REQ-AUD-1
#[test]
fn a_result_the_log_could_not_take_is_written_once_by_the_next_round() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let more = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |o| {
        tenfold(o, "amount_out", true)
    });
    let written = result_entries(&core);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    confirm
        .core
        .refuse_log_appends(rutent_contracts::provider_role::RESULT_SHAPE, 3);
    assert!(
        confirm
            .confirm_naming(&bob, confirm.version, &more)
            .is_err(),
        "the log took nothing"
    );
    assert_eq!(result_entries(&confirm.core), written);
    confirm.core.clock.advance(10);
    confirm.core.tick();
    assert_eq!(result_entries(&confirm.core), written + 1, "written");
    confirm.core.clock.advance(10);
    confirm.core.tick();
    assert_eq!(result_entries(&confirm.core), written + 1, "once");
    confirm.core = reopened_untracked(confirm.core);
    let answered = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    assert!(
        answered.contains("on terms Core doesn't accept"),
        "{answered}"
    );
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// A statement of the move's provider that a person hands in and that is no result naming this move's transaction is
/// refused for that, and nothing of it is kept: it stands against nothing.
fn handed_in_and_refused(change: fn(&mut serde_json::Value), reason: &str) {
    use rutent_core_orch::stuck::{Moved, Resolved};
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let handed = {
        let bytes = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
        let mut word: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
        change(&mut word);
        rutent_conformance::signing::sign_value(&mut word, &statements_key(OUT_UNTRACKED));
        serde_json::to_vec(&word).unwrap()
    };
    let kept = kept_of(&mut core, &order, &deposit);
    let written = stated_entries(&core);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let named = rutent_core_orch::schedule::ReportNamed {
        outcome: Resolved::Failed,
        version: confirm.version,
        evidence: &report.statement,
    };
    let first = format!(
        "{:?}",
        confirm
            .core
            .confirm_reported_outcome_as_core_answers(&order, &deposit, &bob, named, &handed)
    );
    assert!(first.contains(reason), "{first}");
    assert_eq!(kept_of(&mut confirm.core, &order, &deposit), kept);
    assert_eq!(stated_entries(&confirm.core), written);
    let moved = confirm
        .confirm_naming(&bob, confirm.version, &by_in)
        .expect("nothing stands against it");
    assert!(
        matches!(
            moved,
            Moved::CarriedOut {
                resolved: Resolved::Failed,
                ..
            }
        ),
        "{moved:?}"
    );
}

// verifies: REQ-AUZ-4, NFR-6
#[test]
fn a_statement_handed_in_that_is_no_result_is_refused_and_not_kept() {
    handed_in_and_refused(
        |word| word["shape"] = rutent_contracts::provider_role::OPERATION_SHAPE.into(),
        "the statement handed in is not a result",
    );
}

// verifies: REQ-AUZ-4, NFR-6
#[test]
fn a_result_handed_in_that_names_no_transaction_is_refused_and_not_kept() {
    handed_in_and_refused(
        |word| {
            word["statement"]
                .as_object_mut()
                .expect("a statement")
                .remove("transaction")
                .expect("named");
        },
        "the statement handed in names no transaction",
    );
}

/// A result kept that a Core that reopens can't read back still stands against a `failed`.
// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_kept_result_that_cannot_be_read_back_still_stands_against_a_failed() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    settled_arrives(&mut core, &order, &deposit);
    core.reversals_reopened_reading(&mut |_, bytes| {
        let word: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        (word["statement"]["outcome"]["status"] != "succeeded").then_some(bytes)
    });
    let contradicted = {
        core.clock.advance(10);
        contradicted_of(&core.tick())
    };
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let answered = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    assert!(
        answered.contains("Core can no longer verify or read back"),
        "{answered}"
    );
    assert_eq!(contradicted, std::slice::from_ref(&deposit));
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// A first confirmation naming the provider's `succeeded` is refused; a second, on another maker's statement, is then
/// refused too, and the same statement named again is not kept twice.
fn second_confirmation_after_the_success_was_named(restarted: bool) {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let succeeded = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let first = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &succeeded)
    );
    assert!(first.contains("EvidenceStatesAnother"), "{first}");
    if restarted {
        let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT_UNTRACKED]);
        confirm.core =
            Scenario::new("execution", "AC-5", given).restart(confirm.core, 1, &mut Reference);
    }
    let kept = kept_of(&mut confirm.core, &order, &deposit);
    let written = stated_entries(&confirm.core);
    let second = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    assert!(
        second.contains("its provider has since answered: decline this report"),
        "{second}"
    );
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
    confirm
        .core
        .registers()
        .permit(&bob, rutent_core_authz::roles::Permission::DeclineOutcome);
    let declined = confirm.core.decline_reported_outcome(
        &order,
        &deposit,
        &bob,
        rutent_core_orch::schedule::ReportNamed {
            outcome: Resolved::Failed,
            version: confirm.version,
            evidence: &report.statement,
        },
        &succeeded,
    );
    assert!(declined.is_ok(), "{declined:?}");
    assert_eq!(kept_of(&mut confirm.core, &order, &deposit), kept);
    assert!(stated_entries(&confirm.core) >= written);
}

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_success_a_confirmation_named_stands_against_the_next_confirmation() {
    second_confirmation_after_the_success_was_named(false);
}

// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_success_a_confirmation_named_stands_against_the_next_one_after_a_restart() {
    second_confirmation_after_the_success_was_named(true);
}

/// A result Core doesn't accept, named by a confirmation and refused as evidence, stands against the next one.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_result_core_does_not_accept_named_by_a_confirmation_stands_against_the_next() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let more = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |o| {
        tenfold(o, "amount_out", true)
    });
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let named = rutent_core_orch::schedule::ReportNamed {
        outcome: Resolved::Failed,
        version: confirm.version,
        evidence: &report.statement,
    };
    let first = format!(
        "{:?}",
        confirm
            .core
            .confirm_reported_outcome_as_core_answers(&order, &deposit, &bob, named, &more)
    );
    assert!(first.contains("NotCounted"), "{first}");
    let second = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    assert!(second.contains("on terms Core doesn't accept"), "{second}");
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

// ---- A copy that doesn't verify hides no result that does -------------------------------------------------------------------

/// `bytes`, a signed statement, made again now and signed with `signer`'s key. Another maker's key makes a copy of the
/// same body that doesn't verify.
fn signed_again(core: &mut Core, bytes: &[u8], signer: &str) -> Vec<u8> {
    core.clock.advance(1);
    let mut word: serde_json::Value = serde_json::from_slice(bytes).expect("JSON");
    word["made_at"] = core.clock.timestamp().as_str().into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(signer));
    serde_json::to_vec(&word).unwrap()
}

/// The provider's settled result of the deposit, and a badly signed copy of it.
fn settled_and_its_bad_copy(core: &mut Core, order: &Id, deposit: &Id) -> (Vec<u8>, Vec<u8>) {
    let good = signed_result(core, order, deposit, (OUT_UNTRACKED, 3), |_| {});
    let bad = signed_again(core, &good, IN);
    (good, bad)
}

fn no_failed_is_confirmed(mut confirm: Reported, by_in: &[u8]) {
    let bob = desk("desk-b", "bob");
    let answered = format!("{:?}", confirm.confirm_naming(&bob, confirm.version, by_in));
    assert!(
        answered.contains("its provider has since answered: decline this report"),
        "{answered}"
    );
    assert!(
        confirm.core.is_unknown(&confirm.order, &confirm.ramp),
        "nothing closes it"
    );
}

/// The badly signed copy arrives first, then the result itself by itself or `handed` in by a person: no `failed` is
/// confirmed.
fn good_after_a_bad_copy(handed: bool, restarted: bool) {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let (good, bad) = settled_and_its_bad_copy(&mut core, &order, &deposit);
    core.late_delivery(&order, &deposit, &bad).expect("kept");
    if !handed {
        core.late_delivery(&order, &deposit, &good).expect("kept");
    }
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    if handed {
        assert!(
            confirm
                .confirm_naming(&bob, confirm.version, &good)
                .is_err(),
            "a success bears out no failed"
        );
    }
    if restarted {
        confirm.core = reopened_untracked(confirm.core);
    }
    no_failed_is_confirmed(confirm, &by_in);
}

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_result_arriving_late_after_a_badly_signed_copy_blocks_a_failed() {
    good_after_a_bad_copy(false, false);
}

// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_result_arriving_late_after_a_badly_signed_copy_blocks_a_failed_after_a_restart() {
    good_after_a_bad_copy(false, true);
}

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_result_handed_in_after_a_badly_signed_copy_blocks_the_next_failed() {
    good_after_a_bad_copy(true, false);
}

// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_result_handed_in_after_a_badly_signed_copy_blocks_the_next_failed_after_a_restart() {
    good_after_a_bad_copy(true, true);
}

/// The ramp's answer to Core's status question, its result's signature that of no key it lists.
fn badly_signed_answer(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    let mut answer: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
    let nested = &mut answer["statement"]["outcome"]["result"];
    assert!(nested.is_object(), "{answer}");
    rutent_conformance::signing::sign_value(nested, &statements_key(IN));
    assert!(world.sign_as(QUICK, &mut answer));
    serde_json::to_vec(&answer).expect("JSON")
}

/// The badly signed copy is what Core's status question is answered with first: the answer itself, asked after it, is
/// kept beside it and the move settles on it, so no `failed` of it is left to confirm.
fn status_answer_after_a_bad_copy(restarted: bool) {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-answer-after-bad-copy", Behaviour::act(Act::Unknown));
    core.faults.status_answer = Some(badly_signed_answer);
    let bad = asked_again(&mut core, &ramp);
    assert!(bad.kept.is_some(), "{bad:?}");
    assert!(core.is_unknown(&order, &ramp), "a bad copy settles nothing");
    core.faults.status_answer = None;
    if restarted {
        let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
        core = Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference);
        core.set_status_cadence(QUICK, 10);
    }
    let good = asked_again(&mut core, &ramp);
    assert!(
        !core.is_unknown(&order, &ramp),
        "settled on the answer: {good:?}"
    );
}

// verifies: REQ-ORD-1, INV-4
#[test]
fn a_status_answer_after_a_badly_signed_copy_is_not_hidden_by_it() {
    status_answer_after_a_bad_copy(false);
}

// verifies: REQ-ORD-1, NFR-6, INV-4
#[test]
fn a_status_answer_after_a_badly_signed_copy_is_not_hidden_by_it_after_a_restart() {
    status_answer_after_a_bad_copy(true);
}

// verifies: REQ-AUD-2, INV-4
#[test]
fn a_badly_signed_copy_arriving_after_the_result_adds_no_entry() {
    let (mut core, order, deposit, _) = reported_failed_by_its_repeat();
    let kept = kept_of(&mut core, &order, &deposit);
    let (good, bad) = settled_and_its_bad_copy(&mut core, &order, &deposit);
    core.late_delivery(&order, &deposit, &good).expect("kept");
    core.late_delivery(&order, &deposit, &bad).expect("kept");
    assert_eq!(kept_of(&mut core, &order, &deposit), kept + 1);
}

// verifies: REQ-AUD-2, REQ-AUD-5
#[test]
fn ten_copies_of_a_result_signed_again_add_one_entry() {
    let (mut core, order, deposit, _) = reported_failed_by_its_repeat();
    let kept = kept_of(&mut core, &order, &deposit);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    for _ in 0..10 {
        let again = signed_again(&mut core, &good, OUT_UNTRACKED);
        core.late_delivery(&order, &deposit, &again).expect("kept");
    }
    assert_eq!(kept_of(&mut core, &order, &deposit), kept + 1);
}

// verifies: REQ-AUD-2, REQ-AUD-5
#[test]
fn ten_badly_signed_copies_of_one_body_add_one_entry() {
    let (mut core, order, deposit, _) = reported_failed_by_its_repeat();
    let kept = kept_of(&mut core, &order, &deposit);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    for _ in 0..10 {
        let bad = signed_again(&mut core, &good, IN);
        core.late_delivery(&order, &deposit, &bad).expect("kept");
    }
    assert_eq!(kept_of(&mut core, &order, &deposit), kept + 1);
}

// ---- A done report resting on a key since retired -------------------------------------------------------------------------

/// A settled answer kept before its provider retired the key it signed with is reported done and confirmed, whether the
/// key was retired before the report or after it.
fn done_with_the_key_retired(after_the_report: bool, restarted: bool) {
    use rutent_core_orch::stuck::Resolved;
    // The money did move, so the network holds the movement the settled answer names; the repeat's lifting refusal
    // files no report.
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::RefuseLifting));
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    settled_arrives(&mut core, &order, &deposit);
    // Retired later than anything kept was made.
    core.clock.advance(10);
    if !after_the_report {
        core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    }
    if restarted {
        core = reopened_untracked(core);
    }
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    if after_the_report {
        core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    }
    confirmed_done(to_confirm(core, &order, &deposit, &report, Resolved::Done));
}

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_done_resting_on_a_key_retired_before_its_report_is_confirmed() {
    done_with_the_key_retired(false, false);
}

// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_done_resting_on_a_key_retired_before_its_report_is_confirmed_after_a_restart() {
    done_with_the_key_retired(false, true);
}

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_done_resting_on_a_key_retired_after_its_report_is_confirmed() {
    done_with_the_key_retired(true, false);
}

/// A named statement the log didn't verify as its provider's, signed with a key retired before it arrived, is not taken
/// under that key, and the confirmation says which statement it couldn't take.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_named_statement_the_log_did_not_verify_is_not_taken_under_a_retired_key() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, _) = unknown_at(3);
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    core.clock.advance(10);
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    let receipt = core.late_delivery(&order, &deposit, &good).expect("kept");
    let named = rutent_core_orch::schedule::ReportNamed {
        outcome: Resolved::Done,
        version: 1,
        evidence: &receipt,
    };
    let answered = format!(
        "{:?}",
        core.confirm_reported_outcome_as_core_answers(&order, &deposit, &bob, named, &by_in)
    );
    assert!(answered.contains("ReportStatementNotHeld"), "{answered}");
    assert!(core.is_unknown(&order, &deposit), "nothing closes it");
}

// ---- A result the log hasn't taken, its key since retired ------------------------------------------------------------------

// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_result_not_yet_written_blocks_a_failed_after_its_key_is_retired() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    // The log takes nothing for the tries of the delivery, and takes statements again after them.
    core.refuse_log_appends(rutent_contracts::provider_role::RESULT_SHAPE, 3);
    assert!(
        core.late_delivery(&order, &deposit, &good).is_err(),
        "the log took nothing"
    );
    core.clock.advance(10);
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let answered = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    // Written before the new advertisement, while its key is listed.
    assert!(answered.contains("has since answered"), "{answered}");
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// A `done` naming a statement Core keeps nothing of for the move says so, never that it doesn't grade.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_done_naming_a_statement_not_kept_says_it_is_not_kept() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, _) = unknown_at(3);
    let receipt = settled_arrives(&mut core, &order, &deposit);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    assert_eq!(report.statement, receipt);
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    // The settled answer's receipt, of an entry the log doesn't hold.
    let mut another = receipt.clone();
    another.entry.value = rutent_contracts::module_interface::DigestValue::new("0".repeat(64))
        .expect("a digest's value");
    let named = rutent_core_orch::schedule::ReportNamed {
        outcome: Resolved::Done,
        version: report.taken.clone().expect("taken"),
        evidence: &another,
    };
    let answered = format!(
        "{:?}",
        core.confirm_reported_outcome_as_core_answers(&order, &deposit, &bob, named, &by_in)
    );
    assert!(answered.contains("ReportStatementNotKept"), "{answered}");
    assert!(core.is_unknown(&order, &deposit), "nothing closes it");
}

/// A deposit reported failed, and its provider's `succeeded` handed in by the confirmation while the log takes no
/// result: the confirmation's order, and what confirms `failed` on another maker's statement.
fn succeeded_handed_in_while_the_log_takes_none() -> (Reported, Vec<u8>) {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    confirm
        .core
        .refuse_log_appends(rutent_contracts::provider_role::RESULT_SHAPE, 3);
    assert!(
        confirm
            .confirm_naming(&bob, confirm.version, &good)
            .is_err(),
        "the log took nothing"
    );
    confirm.core.clock.advance(10);
    (confirm, by_in)
}

/// No `failed` of the move is confirmed on `by_in`, and it stays unknown.
fn failed_stays_unconfirmed(confirm: &mut Reported, by_in: &[u8]) {
    let bob = desk("desk-b", "bob");
    let answered = confirm.confirm_naming(&bob, confirm.version, by_in);
    assert!(answered.is_err(), "{answered:?}");
    assert!(
        confirm.core.is_unknown(&confirm.order, &confirm.ramp),
        "nothing closes it"
    );
}

/// The control: written late with its key still listed, the `succeeded` holds the `failed`.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_success_written_late_holds_a_failed() {
    let (mut confirm, by_in) = succeeded_handed_in_while_the_log_takes_none();
    confirm.core.tick();
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// Core verified it when it arrived: a key retired before the log took it changes nothing of that while Core runs.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_success_core_verified_holds_a_failed_though_the_log_took_it_after_its_key_was_retired() {
    let (mut confirm, by_in) = succeeded_handed_in_while_the_log_takes_none();
    confirm
        .core
        .retire_statements_key(OUT_UNTRACKED)
        .expect("listed");
    confirm.core.clock.advance(10);
    confirm.core.tick();
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// A signed copy of the `succeeded` under another shape, and the result itself where `then_the_result`; Core restarts.
fn under_another_shape(then_the_result: bool) {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let mut word: serde_json::Value = serde_json::from_slice(&good).expect("JSON");
    word["shape"] = rutent_contracts::provider_role::OPERATION_SHAPE.into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(OUT_UNTRACKED));
    let other = serde_json::to_vec(&word).unwrap();
    core.late_delivery(&order, &deposit, &other).expect("kept");
    if then_the_result {
        core.late_delivery(&order, &deposit, &good).expect("kept");
    }
    core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_copy_under_another_shape_hides_no_result_across_a_restart() {
    under_another_shape(true);
}

/// A result kept under another shape, as a status answer may carry one, stands after a restart as before it.
// verifies: REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_result_kept_under_another_shape_is_read_back_after_a_restart() {
    under_another_shape(false);
}

/// How a result signed before Core accepted its key comes again once it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Again {
    /// Signed again at another time, so other bytes.
    OtherBytes,
    /// The same bytes.
    SameBytes,
    /// Not delivered again: a round finds it.
    Never,
}

/// `good`, made now and signed with the provider's key `key`.
fn signed_now(core: &Core, good: &[u8], key: &ed25519_dalek::SigningKey) -> Vec<u8> {
    let mut word: serde_json::Value = serde_json::from_slice(good).expect("JSON");
    word["made_at"] = core.clock.timestamp().as_str().into();
    rutent_conformance::signing::sign_value(&mut word, key);
    serde_json::to_vec(&word).unwrap()
}

/// The provider signs its `succeeded` with a key Core hasn't accepted yet, so the log takes it unverified; Core accepts
/// the key; the statement comes `again`; and the key is retired. The `failed` is not confirmed, before a restart or
/// after it.
fn accepted_after_its_first_copy(again: Again) {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    let first = signed_now(&core, &good, &key);
    core.late_delivery(&order, &deposit, &first).expect("kept");
    core.take_statements_key(OUT_UNTRACKED, 0).expect("listed");
    core.clock.advance(10);
    match again {
        Again::OtherBytes => {
            let second = signed_now(&core, &good, &key);
            core.late_delivery(&order, &deposit, &second).expect("kept");
        }
        Again::SameBytes => {
            core.late_delivery(&order, &deposit, &first).expect("kept");
        }
        Again::Never => {
            core.tick();
        }
    }
    core.clock.advance(10);
    core.take_statements_key(OUT_UNTRACKED, 1).expect("listed");
    core.clock.advance(10);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
    confirm.core = reopened_untracked(confirm.core);
    listed(&confirm.core, &bob, true);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

// verifies: REQ-AUD-2, REQ-AUZ-4, INV-4
#[test]
fn a_result_accepted_after_its_first_copy_holds_a_failed_when_other_bytes_follow() {
    accepted_after_its_first_copy(Again::OtherBytes);
}

// verifies: REQ-AUD-2, REQ-AUZ-4, INV-4
#[test]
fn a_result_accepted_after_its_first_copy_holds_a_failed_when_the_same_bytes_follow() {
    accepted_after_its_first_copy(Again::SameBytes);
}

// verifies: REQ-AUD-2, REQ-AUZ-4, INV-4
#[test]
fn a_result_accepted_after_its_first_copy_holds_a_failed_with_nothing_following() {
    accepted_after_its_first_copy(Again::Never);
}

/// A copy that doesn't verify stands in nothing's way: the result behind it is kept, and holds a `failed`.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn copies_that_dont_verify_block_no_result() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    for _ in 0..3 {
        let junk = signed_now(&core, &good, &rutent_conformance::signing::another_key());
        core.late_delivery(&order, &deposit, &junk).expect("kept");
        core.clock.advance(10);
    }
    let mark = core.log().entries().len();
    let junk = signed_now(&core, &good, &rutent_conformance::signing::another_key());
    core.late_delivery(&order, &deposit, &junk).expect("kept");
    assert_eq!(core.log().entries().len(), mark, "junk adds nothing");
    core.late_delivery(&order, &deposit, &good).expect("kept");
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

// ---- A spent statement, a declined report, another shape -------------------------------------------------------------------

/// Core verifies the provider's `succeeded` while the log takes it unverified, and stating it again once doesn't help.
/// A copy that the log does verify, arriving after, is kept beside it: it holds a `failed` after a restart and the
/// key's retiring.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_copy_arriving_after_the_attempt_is_spent_is_kept_beside_and_holds_a_failed() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    let first = signed_now(&core, &good, &key);
    core.late_delivery(&order, &deposit, &first).expect("kept");
    // Listed at the statement's own time, so the key was listed when it says it was made.
    let advertisement = core
        .catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    core.clock.advance(10);
    // The round states it again, and the log takes it unverified once more.
    core.tick();
    let stated = entries_signed_with(&mut core, &key);
    assert_eq!(stated, 2, "stated again once, and unverified again");
    core.append_advertisement(&advertisement).expect("taken");
    core.clock.advance(10);
    let second = signed_now(&core, &good, &key);
    core.late_delivery(&order, &deposit, &second).expect("kept");
    core.clock.advance(10);
    core.take_statements_key(OUT_UNTRACKED, 1).expect("listed");
    core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// How many entries the log holds of statements signed with `key`.
fn entries_signed_with(core: &mut Core, key: &ed25519_dalek::SigningKey) -> usize {
    use rutent_contracts::core_internal::Entry;
    use rutent_core_orch::schedule::Ports as _;
    let signed_with = rutent_conformance::signing::public_key(key);
    core.ports()
        .history()
        .iter()
        .filter(|(_, entry)| matches!(entry, Entry::Stated(s) if s.signed_with.key == signed_with))
        .count()
}

/// A report rests only on an entry the log took verified (`from_a_party`, `stuck/mod.rs:1973`, and `verified_party`,
/// `stuck/party.rs:153`), and only an entry it took unverified is ever stated again: so a report names no entry a later
/// one replaces. Should that change, Core has to know a statement under each of its entries (a declined report, and a
/// confirmation on the report's own statement).
// verifies: REQ-AUD-2, REQ-AUZ-4, INV-4
#[test]
fn no_report_rests_on_an_entry_the_log_took_unverified() {
    use rutent_contracts::provider_role::RESULT_SHAPE;
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::RefuseLifting));
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    let key = core.other_statements_key(0);
    let settled = settled_signed(&mut core, &order, &deposit, &key);
    let earlier = core
        .late_delivery(&order, &deposit, &settled)
        .expect("kept");
    core.take_statements_key(OUT_UNTRACKED, 0).expect("listed");
    core.clock.advance(10);
    core.refuse_log_appends(RESULT_SHAPE, 1_000);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    core.clock.advance(2 * kit::DECLARED + 5);
    let reported = core.tick().reported;
    assert!(
        reported.iter().all(|r| r.taken.is_err()),
        "nothing rests on it: {reported:?}"
    );
    core.refuse_log_appends(RESULT_SHAPE, 0);
    let report = reported_once(&mut core, &deposit);
    assert_ne!(report.statement, earlier, "on the entry stated again");
}

/// The provider's `failed` signed again is the statement the report rests on, and bears nothing out beside itself.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_failed_is_not_confirmed_on_the_providers_failed_signed_again() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let failed = signed_failed(&mut core, &order, &deposit, (OUT_UNTRACKED, 3));
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let answered = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &failed)
    );
    assert!(answered.contains("NoEvidence"), "{answered}");
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// The ramp's answer to Core's status question, its result under the operation's shape.
fn under_the_operation_shape(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    nested_changed(world, bytes, QUICK, |r| {
        r["shape"] = rutent_contracts::provider_role::OPERATION_SHAPE.into();
    })
}

/// A status answer whose result says it settled under another shape settles nothing by itself and is no `done` to
/// report; it stands against the `failed` the ramp said before it, after a restart too.
// verifies: REQ-ORD-1, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_status_answer_under_another_shape_stands_against_failed_and_settles_nothing() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-other-shape", Behaviour::act(Act::Unknown));
    core.faults.status_answer = Some(saying_failed);
    let failed = asked_again(&mut core, &ramp);
    assert!(failed.kept.is_some(), "{failed:?}");
    core.faults.status_answer = Some(under_the_operation_shape);
    let other = asked_again(&mut core, &ramp);
    assert!(other.kept.is_some(), "{other:?}");
    assert_eq!(other.settled, None, "{other:?}");
    assert!(core.is_unknown(&order, &ramp), "{other:?}");
    assert_eq!(settled_inputs(&core, &ramp), 0);
    core.faults.status_answer = None;
    let given = execution_support::given(&[IN, EXCHANGE, QUICK, OUT]);
    let mut core = Scenario::new("execution", "AC-5", given).restart(core, 1, &mut Reference);
    core.set_status_cadence(QUICK, u64::MAX);
    core.clock.advance(2 * kit::DECLARED + 5);
    let round = core.tick();
    assert!(
        round.reported.iter().all(|r| r.taken.is_err()),
        "{:?}",
        round.reported
    );
    assert!(core.is_unknown(&order, &ramp), "nothing closes it");
}

/// Another maker's statement that reads as a result under another shape is not read back as one of the move's.
// verifies: REQ-AUD-2, NFR-6, INV-4
#[test]
fn another_makers_statement_under_another_shape_is_not_read_back() {
    let (mut core, order, deposit, _) = reported_failed_by_its_repeat();
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let mut word: serde_json::Value = serde_json::from_slice(&good).expect("JSON");
    word["shape"] = rutent_contracts::provider_role::OPERATION_SHAPE.into();
    word["maker"] = IN.into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(IN));
    let other = serde_json::to_vec(&word).unwrap();
    core.late_delivery(&order, &deposit, &other).expect("kept");
    let mut core = reopened_untracked(core);
    use rutent_core_orch::schedule::Ports as _;
    let read_back = core
        .ports()
        .reversals()
        .kept_statement_receipts(&order, &deposit)
        .iter()
        .any(|(bytes, _)| *bytes == other.as_slice());
    assert!(!read_back);
}

/// The provider's statement under another shape, its bytes unreadable on reopening, still holds a `failed`.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn an_unreadable_statement_of_the_provider_under_another_shape_holds_a_failed() {
    use rutent_contracts::core_internal::Entry;
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let mut word: serde_json::Value = serde_json::from_slice(&good).expect("JSON");
    word["shape"] = rutent_contracts::provider_role::OPERATION_SHAPE.into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(OUT_UNTRACKED));
    let other = serde_json::to_vec(&word).unwrap();
    let kept = core.late_delivery(&order, &deposit, &other).expect("kept");
    use rutent_core_orch::schedule::Ports as _;
    let commitment = core
        .ports()
        .history()
        .iter()
        .find_map(|(receipt, entry)| match entry {
            Entry::Stated(stated) if *receipt == kept => Some(stated.commitment.clone()),
            _ => None,
        })
        .expect("stated");
    core.unreadable_on_reopen(&commitment);
    core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// A statement dated ahead of the clock is not stated again until Core verifies it; once the clock passes it is, and
/// holds a `failed` after a restart.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_statement_dated_ahead_is_stated_again_once_the_clock_passes_it() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    let mut word: serde_json::Value = serde_json::from_slice(&good).expect("JSON");
    // Dated beyond the skew ahead of Core's clock.
    let later = rutent_prov::catalogue::Instant(core.clock.instant().0 + 1_000);
    word["made_at"] = later.rfc3339().expect("a time").into();
    rutent_conformance::signing::sign_value(&mut word, &key);
    let ahead = serde_json::to_vec(&word).unwrap();
    core.late_delivery(&order, &deposit, &ahead).expect("kept");
    core.take_statements_key(OUT_UNTRACKED, 0).expect("listed");
    core.clock.advance(10);
    core.tick();
    core.clock.advance(1_200);
    core.tick();
    core.take_statements_key(OUT_UNTRACKED, 1).expect("listed");
    core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

// ---- A copy that verifies joins only an entry the log took verified ---------------------------------------------------------

/// The provider's `succeeded` signed with a key the catalogue lists and the log doesn't yet, then again once the log
/// has taken a later advertisement listing it: the log never verifies the first, made before that advertisement. With
/// `log_down`, the log takes no result while both arrive. The key is then retired and Core restarts.
fn a_second_copy_the_log_verifies(log_down: bool) {
    use rutent_contracts::provider_role::RESULT_SHAPE;
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    core.catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    if log_down {
        core.refuse_log_appends(RESULT_SHAPE, 1_000);
    }
    let first = signed_now(&core, &good, &key);
    assert_eq!(
        core.late_delivery(&order, &deposit, &first).is_err(),
        log_down
    );
    core.clock.advance(10);
    let advertisement = core
        .catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    core.append_advertisement(&advertisement).expect("taken");
    core.clock.advance(10);
    let second = signed_now(&core, &good, &key);
    assert_eq!(
        core.late_delivery(&order, &deposit, &second).is_err(),
        log_down
    );
    core.refuse_log_appends(RESULT_SHAPE, 0);
    core.clock.advance(10);
    core.tick();
    core.take_statements_key(OUT_UNTRACKED, 1).expect("listed");
    core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// A copy arriving as the first entry is about to be stated again is its own entry: that restatement can come out
/// unverified.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_copy_arriving_as_an_entry_is_stated_again_is_kept_beside_it() {
    a_second_copy_the_log_verifies(false);
}

/// As above, the first entry not yet written for want of the log.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_copy_arriving_while_the_first_is_unwritten_is_kept_beside_it() {
    a_second_copy_the_log_verifies(true);
}

/// A provider signing its result again and again, while the log takes none and after, adds one entry beside the first
/// for a state of the catalogue.
// verifies: REQ-AUD-2, NFR-6
#[test]
fn copies_signed_again_add_one_entry_beside_the_first() {
    use rutent_contracts::provider_role::RESULT_SHAPE;
    use rutent_core_orch::schedule::Ports as _;
    let (mut core, order, deposit, _) = reported_failed_by_its_repeat();
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    core.catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    core.refuse_log_appends(RESULT_SHAPE, 1_000);
    for _ in 0..6 {
        core.clock.advance(1);
        let copy = signed_now(&core, &good, &key);
        assert!(core.late_delivery(&order, &deposit, &copy).is_err());
    }
    core.refuse_log_appends(RESULT_SHAPE, 0);
    core.clock.advance(10);
    core.tick();
    for _ in 0..3 {
        core.clock.advance(10);
        let copy = signed_now(&core, &good, &key);
        core.late_delivery(&order, &deposit, &copy).expect("kept");
        core.tick();
    }
    let public = rutent_conformance::signing::public_key(&key);
    let kept = core
        .ports()
        .reversals()
        .kept_statement_receipts(&order, &deposit)
        .iter()
        .filter(|(bytes, _)| {
            serde_json::from_slice::<serde_json::Value>(bytes)
                .is_ok_and(|v| v["signature"]["key"] == public.as_str())
        })
        .count();
    assert_eq!(kept, 2);
}

/// A confirmation that verifies a statement holds the `failed` for good: its key retired before any round, a second
/// confirmation is refused too.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_statement_a_confirmation_verified_holds_a_failed_after_its_key_is_retired() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    let first = signed_now(&core, &good, &key);
    // It arrives before Core lists its key, and neither a round nor a copy comes after.
    core.late_delivery(&order, &deposit, &first).expect("kept");
    core.catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
    confirm.core.clock.advance(10);
    confirm
        .core
        .take_statements_key(OUT_UNTRACKED, 1)
        .expect("listed");
    confirm.core.clock.advance(10);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

// ---- A statement arriving again once the move has ended ------------------------------------------------------------------

/// `settled`, signed with a key the log never takes, arrives; the catalogue changes; it arrives again. The entries the
/// log holds under that key, before the second arrival and after it.
fn arrives_again_after_a_change(
    core: &mut Core,
    order: &Id,
    segment: &Id,
    settled: &[u8],
) -> (usize, usize) {
    let key = core.other_statements_key(0);
    core.late_delivery(order, segment, settled).expect("kept");
    let before = entries_signed_with(core, &key);
    core.clock.advance(10);
    core.take_statements_key(QUICK, 1).expect("listed");
    core.clock.advance(10);
    core.late_delivery(order, segment, settled).expect("kept");
    (before, entries_signed_with(core, &key))
}

/// `word` as `maker`'s own, signed with `key`. A statement built from the move's kept result names its last maker,
/// which after a confirmation is the confirming one: Core would verify nothing of it, and state nothing again.
fn made_by(word: &[u8], maker: &str, key: &ed25519_dalek::SigningKey) -> Vec<u8> {
    let mut word: serde_json::Value = serde_json::from_slice(word).expect("JSON");
    word["maker"] = maker.into();
    rutent_conformance::signing::sign_value(&mut word, key);
    serde_json::to_vec(&word).unwrap()
}

/// A `done` reported on a statement the log took verified: Core, the order, the deposit and the report.
fn reported_done_on_a_verified_entry() -> (Core, Id, Id, rutent_core_orch::schedule::Reported) {
    let (mut core, order, deposit) = left_unknown_by_its_word();
    settled_arrives(&mut core, &order, &deposit);
    core.set_status_cadence(OUT_UNTRACKED, u64::MAX);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &deposit);
    (core, order, deposit, report)
}

/// A move confirmed `done` waits for nothing: a statement Core verifies and the log doesn't, arriving again after the
/// catalogue changed, adds no entry.
// verifies: REQ-AUD-2, NFR-6
#[test]
fn a_statement_arriving_again_for_a_move_that_waits_for_nothing_adds_no_entry() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_done_on_a_verified_entry();
    floor_on(
        &mut core,
        OUT_UNTRACKED,
        rutent_contracts::provider_role::EvidenceGrade::Statement,
    );
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Done);
    confirm.confirm_as(&bob).expect("confirmed");
    let mut core = confirm.core;
    assert!(!core.is_unknown(&order, &deposit), "ended");
    let key = core.other_statements_key(0);
    core.catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    // A further statement, not the one the `done` rests on, which the log already holds verified.
    let settled = settled_signed(&mut core, &order, &deposit, &key);
    let mut further: serde_json::Value = serde_json::from_slice(&settled).expect("JSON");
    further["statement"]["outcome"]["evidence"][0]["reference"] = "a further reference".into();
    let further = serde_json::to_vec(&further).unwrap();
    let settled = made_by(&further, OUT_UNTRACKED, &key);
    let (before, after) = arrives_again_after_a_change(&mut core, &order, &deposit, &settled);
    assert_eq!(before, 1, "kept");
    assert_eq!(after, before, "nothing waits for another entry");
}

/// A guard: a move ended `failed` whose part owes a reversal hasn't ended for this. Its statement arriving again after
/// the catalogue changed is stated again.
// verifies: REQ-AUD-2, NFR-6
#[test]
fn a_statement_arriving_again_while_a_reversal_is_open_is_stated_again() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, segment, provider) = unknown_at(1);
    let failed = signed_failed(&mut core, &order, &segment, (provider, 1));
    core.late_delivery(&order, &segment, &failed).expect("kept");
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    let report = reported_once(&mut core, &segment);
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &segment, &report, Resolved::Failed);
    // The reporter is the payer's provider: another maker's word confirms it.
    confirm.maker = OUT_UNTRACKED;
    confirm.confirm_as(&bob).expect("confirmed");
    let mut core = confirm.core;
    assert!(!core.is_unknown(&order, &segment), "ended");
    let key = core.other_statements_key(0);
    core.catalogue_takes_statements_key(provider, 0)
        .expect("listed");
    let settled = signed_result(&mut core, &order, &segment, (provider, 1), |_| {});
    let settled = signed_now(&core, &settled, &key);
    let settled = made_by(&settled, provider, &key);
    let (before, after) = arrives_again_after_a_change(&mut core, &order, &segment, &settled);
    assert_eq!(after, before + 1, "the reversal is still open");
}

/// A statement being stated again, which the log couldn't take, goes in before an advertisement retires its key: a
/// restarted Core reads it verified, and a `failed` is not confirmed against it.
// verifies: REQ-AUD-2, REQ-AUZ-4, INV-4
#[test]
fn a_statement_being_stated_again_is_written_before_an_advertisement_retires_its_key() {
    use rutent_contracts::provider_role::RESULT_SHAPE;
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    let advertisement = core
        .catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    let word = signed_now(&core, &good, &key);
    core.late_delivery(&order, &deposit, &word).expect("kept");
    core.append_advertisement(&advertisement).expect("taken");
    core.refuse_log_appends(RESULT_SHAPE, 1_000);
    core.clock.advance(1_200);
    core.tick();
    assert_eq!(
        entries_signed_with(&mut core, &key),
        1,
        "not stated again yet"
    );
    core.refuse_log_appends(RESULT_SHAPE, 0);
    core.take_statements_key(OUT_UNTRACKED, 1).expect("listed");
    assert_eq!(
        entries_signed_with(&mut core, &key),
        2,
        "stated again first"
    );
    let core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// The deposit carried out again and refused for a while, its order's stuck check run, and a key of the provider's that
/// signs a `succeeded` Core has not listed yet.
fn before_a_settled_answer_under_another_key() -> (Core, Id, Id, Vec<u8>) {
    let (mut core, order, deposit) =
        carried_out_again(ran_unanswered(), Behaviour::act(Act::RefuseLifting));
    core.clock.advance(2 * kit::DECLARED + 5);
    core.tick();
    let key = core.other_statements_key(0);
    let settled = settled_signed(&mut core, &order, &deposit, &key);
    (core, order, deposit, settled)
}

/// A guard of the line a report's standing rests on: a statement Core verifies and the log took unverified is no report,
/// refused as outside the order.
// verifies: REQ-AUD-2, REQ-AUZ-4, INV-4
#[test]
fn a_report_on_an_entry_the_log_took_unverified_is_refused_as_outside_the_order() {
    let (mut core, order, deposit, settled) = before_a_settled_answer_under_another_key();
    core.catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    core.late_delivery(&order, &deposit, &settled)
        .expect("kept");
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    core.clock.advance(2 * kit::DECLARED + 5);
    let reported = core.tick().reported;
    let refused: Vec<_> = reported
        .iter()
        .filter(|r| r.unknown.segment == deposit)
        .map(|r| r.taken.clone().expect_err("refused"))
        .collect();
    assert_eq!(refused, ["OutsideTheOrder"], "{reported:?}");
}

/// A guard: a `done` is not confirmed on a report that names another move's entry.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_done_is_not_confirmed_on_the_receipt_of_another_moves_statement() {
    use rutent_contracts::core_internal::Entry;
    use rutent_core_orch::schedule::Ports as _;
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_done_on_a_verified_entry();
    let another = core
        .ports()
        .history()
        .iter()
        .find(|(_, entry)| {
            matches!(entry, Entry::Stated(s)
            if s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE
                && s.about.as_ref().is_some_and(|a| {
                    a.segment.as_ref().is_some_and(|segment| *segment != deposit)
                }))
        })
        .map(|(receipt, _)| receipt.clone())
        .expect("another move's result");
    floor_on(
        &mut core,
        OUT_UNTRACKED,
        rutent_contracts::provider_role::EvidenceGrade::Statement,
    );
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Done);
    confirm.statement = another;
    confirm.confirm_as(&bob).expect_err("refused");
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// The log can take a key later than the catalogue: an advertisement whose write failed goes in afterwards, the
/// catalogue unchanged. Both the copy and the one kept beside it came out unverified, and both were stated again in
/// vain, before the log took the key. A copy arriving after is still kept as its own entry, which the log verifies.
// verifies: REQ-AUD-2, REQ-AUZ-4, NFR-6, INV-4
#[test]
fn a_copy_arriving_after_the_log_takes_the_key_late_is_kept_beside_the_unverified() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let key = core.other_statements_key(0);
    let advertisement = core
        .catalogue_takes_statements_key(OUT_UNTRACKED, 0)
        .expect("listed");
    for _ in 0..2 {
        core.clock.advance(10);
        let copy = signed_now(&core, &good, &key);
        core.late_delivery(&order, &deposit, &copy).expect("kept");
    }
    // Each is read from the log as unverified and stated again, in vain.
    for _ in 0..2 {
        core.clock.advance(1_200);
        core.tick();
    }
    core.append_advertisement(&advertisement).expect("taken");
    core.clock.advance(10);
    let after = signed_now(&core, &good, &key);
    core.late_delivery(&order, &deposit, &after).expect("kept");
    core.clock.advance(10);
    core.tick();
    core.take_statements_key(OUT_UNTRACKED, 1).expect("listed");
    core = reopened_untracked(core);
    listed(&core, &bob, true);
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    failed_stays_unconfirmed(&mut confirm, &by_in);
}

/// A result the log took no entry of while it was down, then `change`, which can retire a key it is signed with, once
/// the log takes entries again: the result goes in before the change's effect.
fn a_pending_result_goes_in_before(
    change: rutent_contracts::core_internal::CatalogueChange,
    make: impl FnOnce(&mut Core),
) {
    use rutent_contracts::core_internal::{Action, Entry, What};
    use rutent_contracts::provider_role::RESULT_SHAPE;
    let (mut core, order, deposit, _) = unknown_at(3);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    core.refuse_log_appends(RESULT_SHAPE, 1_000);
    assert!(core.late_delivery(&order, &deposit, &good).is_err());
    let before = core.log().entries().len();
    core.refuse_log_appends(RESULT_SHAPE, 0);
    make(&mut core);
    let entries = core.log().entries().to_vec();
    // An earlier change of the same kind is in the log from the setup, so the effect is looked for after the result.
    let effect = entries
        .iter()
        .skip(before)
        .position(|(_, e)| {
            matches!(e, Entry::Verified(v) if matches!(&v.what, What::Effect {
                action: Action::ChangeCatalogue { change: c, .. }, ..
            } if *c == change))
        })
        .expect("the change's effect");
    let result = entries.iter().skip(before).position(
        |(_, e)| matches!(e, Entry::Stated(s) if s.what.statement.as_str() == RESULT_SHAPE),
    );
    assert!(
        result.is_some_and(|at| at < effect),
        "the result at {result:?}, the effect at {effect}, both counted after {before}"
    );
}

// verifies: REQ-AUD-2, REQ-MDL-20, INV-4
#[test]
fn a_pending_statement_is_written_before_its_release_is_revoked() {
    use rutent_contracts::core_internal::CatalogueChange;
    use rutent_core_orch::segments::lifecycle::ReleaseChange;
    a_pending_result_goes_in_before(CatalogueChange::RevokeRelease, |core| {
        let version = rutent_contracts::router_api::Id::new("1.0.0").expect("a version");
        core.change_release(OUT_UNTRACKED, ReleaseChange::Revoke { version: &version })
            .expect("revoked");
    });
}

// verifies: REQ-AUD-2, INV-4
#[test]
fn a_pending_statement_is_written_before_a_cutover() {
    use rutent_contracts::core_internal::{CatalogueChange, OperatorSetting};
    use rutent_contracts::router_api::{ProtocolVersion, Timestamp};
    a_pending_result_goes_in_before(CatalogueChange::SetSetting, |core| {
        core.set_setting(&OperatorSetting::Cutover {
            version: ProtocolVersion::new("3.0.0").expect("a version"),
            cutover: Timestamp::new("2030-01-01T00:00:00Z").expect("a time"),
        })
        .expect("set");
    });
}

/// How many entries of the advertisement's shape the log holds, and the advertisement its register accepted last from
/// `provider`.
fn advertisements_on_the_log(
    core: &Core,
    provider: &str,
) -> (usize, Option<rutent_contracts::module_interface::Digest>) {
    use rutent_contracts::provider_role::ADVERTISEMENT_SHAPE;
    let stated = core
        .log()
        .entries()
        .iter()
        .filter(|(_, e)| {
            matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                if s.what.statement.as_str() == ADVERTISEMENT_SHAPE)
        })
        .count();
    let accepted = core
        .log()
        .accepted_advertisement(provider)
        .map(|a| a.commitment);
    (stated, accepted)
}

/// The status answer whose result is under the advertisement's shape, both signed again by the provider asked.
fn advertisement_shaped_answer(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    let mut answer: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
    let nested = &mut answer["statement"]["outcome"]["result"];
    assert!(nested.is_object(), "{answer}");
    nested["shape"] = rutent_contracts::provider_role::ADVERTISEMENT_SHAPE.into();
    assert!(world.sign_as(QUICK, nested));
    assert!(world.sign_as(QUICK, &mut answer));
    serde_json::to_vec(&answer).expect("JSON")
}

/// A provider that answers under the advertisement's shape has said nothing: the move stays unknown, no entry of the
/// shape reaches the log, and its next answer is taken.
// verifies: REQ-AUD-2, REQ-ORD-1, INV-4
#[test]
fn an_answer_of_the_advertisements_shape_is_unknown_and_reaches_no_log() {
    let Failed {
        mut core,
        order,
        ramp,
        ..
    } = ramp_unknown_then_answering("req-advertisement-shaped", Behaviour::act(Act::Unknown));
    let before = advertisements_on_the_log(&core, QUICK);
    core.faults.status_answer = Some(advertisement_shaped_answer);
    asked_again(&mut core, &ramp);
    assert!(core.is_unknown(&order, &ramp), "it says nothing");
    assert_eq!(advertisements_on_the_log(&core, QUICK), before);
    core.faults.status_answer = None;
    let good = asked_again(&mut core, &ramp);
    assert!(
        !core.is_unknown(&order, &ramp),
        "the answer after it: {good:?}"
    );
}

/// A statement handed in under the advertisement's shape is refused and reaches no log; the result handed in after it
/// is taken.
// verifies: REQ-AUD-2, INV-4
#[test]
fn a_handed_in_statement_of_the_advertisements_shape_is_refused_and_reaches_no_log() {
    let (mut core, order, deposit, _) = unknown_at(3);
    let before = advertisements_on_the_log(&core, OUT_UNTRACKED);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    let mut word: serde_json::Value = serde_json::from_slice(&good).expect("JSON");
    word["shape"] = rutent_contracts::provider_role::ADVERTISEMENT_SHAPE.into();
    rutent_conformance::signing::sign_value(&mut word, &statements_key(OUT_UNTRACKED));
    let word = serde_json::to_vec(&word).expect("JSON");
    let taken = core.late_delivery(&order, &deposit, &word);
    assert!(taken.is_err(), "{taken:?}");
    assert_eq!(advertisements_on_the_log(&core, OUT_UNTRACKED), before);
    core.late_delivery(&order, &deposit, &good)
        .expect("the result after it");
}

/// While the log can't take what is already waiting, neither it nor the provider's new advertisement goes in.
// verifies: REQ-AUD-2, INV-4
#[test]
fn while_the_log_is_down_neither_the_pending_result_nor_the_advertisement_goes_in() {
    let (mut core, order, deposit, _) = unknown_at(3);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    core.refuse_log_appends(rutent_contracts::provider_role::RESULT_SHAPE, 100);
    assert!(
        core.late_delivery(&order, &deposit, &good).is_err(),
        "the log took nothing"
    );
    core.clock.advance(10);
    let before = advertisements_on_the_log(&core, OUT_UNTRACKED);
    let retired = core.retire_statements_key(OUT_UNTRACKED);
    assert!(retired.is_err(), "{retired:?}");
    assert_eq!(advertisements_on_the_log(&core, OUT_UNTRACKED), before);
}

/// A waiting statement the log refuses for good holds back neither the ones after it nor the new advertisement.
// verifies: REQ-AUD-2, INV-4
#[test]
fn a_pending_statement_the_log_refuses_for_good_does_not_stop_the_others_or_the_retirement() {
    use rutent_contracts::provider_role::{ADVERTISEMENT_SHAPE, RESULT_SHAPE};
    let (mut core, order, deposit, _) = unknown_at(3);
    let first = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    core.refuse_log_appends(RESULT_SHAPE, 3);
    assert!(core.late_delivery(&order, &deposit, &first).is_err());
    core.clock.advance(10);
    let second = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |o| {
        tenfold(o, "amount_out", true)
    });
    core.refuse_log_appends(RESULT_SHAPE, 3);
    assert!(core.late_delivery(&order, &deposit, &second).is_err());
    core.clock.advance(10);
    let mark = core.log().entries().len();
    core.refuse_statement_for_good(RESULT_SHAPE);
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    let shapes: Vec<String> = core.log().entries()[mark..]
        .iter()
        .filter_map(|(_, e)| match e {
            rutent_contracts::core_internal::Entry::Stated(s)
                if [RESULT_SHAPE, ADVERTISEMENT_SHAPE].contains(&s.what.statement.as_str()) =>
            {
                Some(s.what.statement.as_str().to_owned())
            }
            _ => None,
        })
        .collect();
    assert_eq!(shapes, [RESULT_SHAPE, ADVERTISEMENT_SHAPE]);
}

/// The one the log refused for good never went in, so under the retired key it verifies no more, and closes nothing.
// verifies: REQ-AUZ-4, INV-4
#[test]
fn a_pending_statement_refused_for_good_no_longer_verifies_once_its_key_is_retired() {
    use rutent_core_orch::stuck::Resolved;
    let (mut core, order, deposit, report) = reported_failed_by_its_repeat();
    let bob = desk("desk-b", "bob");
    listed(&core, &bob, true);
    let by_in = by_maker(&mut core, &order, &deposit, IN);
    let good = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    core.refuse_log_appends(rutent_contracts::provider_role::RESULT_SHAPE, 3);
    assert!(core.late_delivery(&order, &deposit, &good).is_err());
    core.clock.advance(10);
    core.refuse_statement_for_good(rutent_contracts::provider_role::RESULT_SHAPE);
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    let mut confirm = to_confirm(core, &order, &deposit, &report, Resolved::Failed);
    let answered = format!(
        "{:?}",
        confirm.confirm_naming(&bob, confirm.version, &by_in)
    );
    assert!(answered.contains("no longer verify"), "{answered}");
    assert!(
        confirm.core.is_unknown(&order, &deposit),
        "nothing closes it"
    );
}

/// Statements waiting for the log go into it in the order Core received them, before the new advertisement.
// verifies: REQ-AUD-2, INV-4
#[test]
fn pending_statements_are_written_in_the_order_they_were_received() {
    use rutent_contracts::provider_role::{ADVERTISEMENT_SHAPE, RESULT_SHAPE};
    let (mut core, order, deposit, _) = unknown_at(3);
    let first = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |_| {});
    core.refuse_log_appends(RESULT_SHAPE, 3);
    assert!(core.late_delivery(&order, &deposit, &first).is_err());
    core.clock.advance(10);
    let second = signed_result(&mut core, &order, &deposit, (OUT_UNTRACKED, 3), |o| {
        tenfold(o, "amount_out", true)
    });
    core.refuse_log_appends(RESULT_SHAPE, 3);
    assert!(core.late_delivery(&order, &deposit, &second).is_err());
    core.clock.advance(10);
    let mark = core.log().entries().len();
    core.retire_statements_key(OUT_UNTRACKED).expect("listed");
    let written: Vec<_> = core.log().entries()[mark..]
        .iter()
        .filter_map(|(_, e)| match e {
            rutent_contracts::core_internal::Entry::Stated(s)
                if [RESULT_SHAPE, ADVERTISEMENT_SHAPE].contains(&s.what.statement.as_str()) =>
            {
                Some((s.what.statement.as_str().to_owned(), s.when.at.unix_nanos()))
            }
            _ => None,
        })
        .collect();
    let shapes: Vec<&str> = written.iter().map(|(shape, _)| shape.as_str()).collect();
    assert_eq!(
        shapes,
        [RESULT_SHAPE, RESULT_SHAPE, ADVERTISEMENT_SHAPE],
        "{written:?}"
    );
    assert!(written[0].1 < written[1].1, "{written:?}");
}
