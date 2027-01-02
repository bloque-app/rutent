//! Stuck orders on the running platform with simulated providers (`T-020-11`): a part a recalculation left no
//! route recorded and stuck with nothing rolled back, a segment's funds timed against its tuple's p99 or its
//! advertised time, a material change in a p99 raised, the stuck state seen by the customer, the provider and the
//! operator, and a resolution decided by one party and moved by another. Over `T-020-08`'s kit, with policy's engine
//! deciding each move and the log replayed as the log itself would admit it; Core's clock is the kit's, moved by the
//! tests, so the timing ones are simulation tests.

mod segments_support;

use std::rc::Rc;

use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::core_internal::{
    Action, Answer, Decided, Destination, Difference, Outcome, Receipt, Resolution, StuckBasis,
    What,
};
use rutent_contracts::provider_role::Denomination;
use rutent_contracts::router_api::{Amount, Id, PositiveAmount};
use rutent_contracts::state_machine::{Observed, OrderState, SegmentState};
use rutent_core_authz::engine::Unbuilt;
use rutent_core_orch::recalc::{NotRecalculable, Recalculation};
use rutent_core_orch::segments::{
    Accounted, Graded, Grading, NoProxy, Ran, RecordWanted, SegmentOutcome, SegmentsError, Short,
    StatusError, ToGrade,
};
use rutent_core_orch::snapshot::Clock;
use rutent_core_orch::stuck::{
    Confirming, ConfirmingSegment, Deciding, DecliningSegment, HISTORY, Moved, Moving, NoRouteLeft,
    Reporting, ResolveError, Resolved, Stated, Stuck, StuckError, StuckValue, Watch,
    seen_by_provider,
};
use segments_support::rerouting::Rerouting;
use segments_support::resolving::{
    Moves, PermitsEveryStep, Raises, destination, follow, on_parts, on_settling, origin, recorded,
    staff, watch,
};
use segments_support::*;

fn segments(ran: &Ran) -> &[Accounted] {
    match ran {
        Ran::Segments(done) => done,
        Ran::Refused { refused, .. } => panic!("the part was refused: {refused:?}"),
    }
}

fn cop_unit() -> Denomination {
    Denomination {
        id: "COP".into(),
        decimals: 2,
    }
}

/// Runs the current order's part on the platform, Core's clock moved on `seconds` while each operation runs.
fn run_taking(core: &mut Core, world: &mut World, seconds: u64) -> Ran {
    let mut watched = Watched::new(&mut world.fleet.platform);
    watched.takes = Some((Rc::clone(&core.clock), seconds));
    core.run_over(&world.catalogue, &mut watched)
}

/// Runs the current order's part on the platform, with why it couldn't run.
fn try_run(core: &mut Core, world: &mut World) -> Result<Ran, SegmentsError> {
    let session = world.context().session;
    core.try_run_with(
        &world.catalogue,
        &mut world.fleet.platform,
        &mut NoProxy,
        &mut Recorded,
        &session,
    )
}

/// When the current order's `segment` was carried out, by Core's clock.
fn carried_since(core: &Core, segment: &str) -> u64 {
    core.segments
        .carried_since(&id(&core.named.order), &id(segment))
        .expect("the segment was carried out and has no final outcome")
        .seconds
}

fn count(core: &Core, pick: impl Fn(&What) -> bool) -> usize {
    core.log.borrow().count(pick)
}

fn is_stuck_declared(what: &What) -> bool {
    matches!(what, What::Input { input } if matches!(input.observed, Observed::StuckDeclared { .. }))
}

fn is_no_route(what: &What) -> bool {
    matches!(what, What::Input { input } if matches!(input.observed, Observed::NoRoute { .. }))
}

fn is_reversal(what: &What) -> bool {
    matches!(what, What::Input { input } if matches!(input.observed, Observed::ReversalCompleted { .. }))
}

fn is_resolve_stuck(what: &What) -> bool {
    matches!(
        what,
        What::Effect {
            action: Action::ResolveStuck { .. },
            ..
        }
    )
}

/// The kit's order and more settled at the reserve, the n-th order's operations each taking `seconds[n]`, so each of
/// the reserve's tuples has a history; the last order is current.
fn settled_history(seconds: &[u64]) -> (World, Core) {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    for (n, s) in seconds.iter().enumerate() {
        if n > 0 {
            core.take_up(Named::another(n as u8 + 1));
        }
        let ran = run_taking(&mut core, &mut world, *s);
        assert!(
            segments(&ran)
                .iter()
                .all(|a| matches!(a.outcome, SegmentOutcome::Settled { .. })),
            "{ran:?}"
        );
    }
    (world, core)
}

/// Runs the current order's part with policy refusing every move from the withdrawal's on: the withdrawal settles,
/// and its deposit is refused, with no effect recorded and nothing handed over. Policy permits again after.
fn run_with_the_deposit_refused(core: &mut Core, world: &mut World) -> Ran {
    let refuser = core.policy.refuser();
    let during = Rc::clone(&refuser);
    let mut watched = Watched::new(&mut world.fleet.platform);
    watched.during = Some(Box::new(move |_, _| {
        during.set(Some(
            rutent_contracts::core_internal::RefusalClass::NotPermitted,
        ));
    }));
    let ran = core.run_over(&world.catalogue, &mut watched);
    drop(watched);
    refuser.set(None);
    ran
}

/// The kit's order with its withdrawal settled and its deposit never begun (the platform refused to begin it, so
/// nothing passed out and its effect's result is `failed`, its value not in motion), then recalculated from the
/// reserve's ledger where its value sits, and offered no route: the reserve refuses every dry run of the deposit.
fn left_no_route() -> (World, Core, Recalculation) {
    left_no_route_in(World::two_parties())
}

/// [`left_no_route`], in `world`.
fn left_no_route_in(mut world: World) -> (World, Core, Recalculation) {
    let mut core = Core::over(&mut world);
    let mut watched = Watched::new(&mut world.fleet.platform);
    watched.refuse_begin = Some(1);
    let ran = core.run_over(&world.catalogue, &mut watched);
    drop(watched);
    let done = segments(&ran);
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Settled { .. }),
        "{done:?}"
    );
    assert!(
        matches!(done[1].outcome, SegmentOutcome::NotHandedOver(_)),
        "{done:?}"
    );
    world
        .fleet
        .world()
        .script_dry_run(last_reserve(), "deposit", Behaviour::act(Act::Refuse));
    let mut rerouting = Rerouting::of(&core);
    let outcome = rerouting
        .recalculate(&mut core, &mut world)
        .expect("the recalculation runs");
    assert!(
        matches!(outcome, Recalculation::NoRoute { .. }),
        "{outcome:?}"
    );
    (world, core, outcome)
}

/// Records the no-route outcome of the kit's current order's part.
fn record_no_route(
    core: &mut Core,
    stuck: &mut Stuck,
    outcome: &Recalculation,
) -> Result<rutent_core_orch::stuck::NoRouteRecorded, StuckError> {
    let (order, part, last) = (
        id(&core.named.order),
        id(PART),
        core.record.record_id().clone(),
    );
    let actor = segments_support::core();
    on_parts(core, |parts| {
        stuck.no_route(
            parts,
            NoRouteLeft {
                order: &order,
                part: &part,
                outcome,
                last_record: &last,
                core: &actor,
            },
        )
    })
}

/// The kit's order stuck by no route, its value resting at the reserve's ledger.
fn stuck_by_no_route() -> (World, Core, Stuck) {
    stuck_by_no_route_in(left_no_route())
}

/// The kit's order stuck by no route in a world of one reserve, which runs the whole route: an order that only ever
/// involved one party. [`OTHER_RESERVE`] is installed beside it, and runs nothing of it.
fn stuck_at_one_party() -> (World, Core, Stuck) {
    stuck_by_no_route_in(left_no_route_in(World::of(&[RESERVE, OTHER_RESERVE])))
}

/// The order left no route, recorded stuck.
fn stuck_by_no_route_in(
    (world, mut core, outcome): (World, Core, Recalculation),
) -> (World, Core, Stuck) {
    let mut stuck = Stuck::new();
    let recorded = record_no_route(&mut core, &mut stuck, &outcome).expect("recorded");
    assert_eq!(recorded.state, OrderState::Stuck);
    follow(&core, &mut stuck).expect("its ends are Core's");
    (world, core, stuck)
}

/// The resolution that returns the stuck value to its origin, through the reserve that holds it.
fn back_to_origin(amount: &str) -> Resolution {
    Resolution::Deliver {
        by: id(origin_reserve()),
        to: origin(),
        asset: cop_unit(),
        amount: PositiveAmount::new(amount).unwrap(),
    }
}

/// What a decision rests on, as the log holds it: a statement of the order's own provider, stated now
/// (`T-020-53`). Handed to [`decide`] as it stands, so the statement is made and logged where the decision is asked.
fn evidence(core: &mut Core) -> Vec<rutent_contracts::module_interface::Digest> {
    own_evidence(core)
}

/// Asks the decide step of the kit's stuck order of `policy`, by `decider`, for `resolution`.
fn decide(
    core: &mut Core,
    stuck: &mut Stuck,
    policy: &mut dyn rutent_contracts::core_internal::calls::StuckOrders,
    decider: &rutent_contracts::core_internal::Actor,
    resolution: &Resolution,
    evidence: impl FnOnce(&mut Core) -> Vec<rutent_contracts::module_interface::Digest>,
) -> Result<rutent_contracts::core_internal::Decision, ResolveError> {
    let (order, part) = (id(&core.named.order), id(PART));
    let evidence = evidence(core);
    let history = core.recorded();
    on_parts(core, |parts| {
        stuck.decide(
            parts,
            policy,
            Deciding {
                order: &order,
                part: &part,
                decider,
                resolution,
                evidence: &evidence,
            },
            &history,
        )
    })
}

/// Asks the move step of `order` of `policy`, by `mover`, carrying out `carries_out`, moved by `moves`.
fn carry_out(
    core: &mut Core,
    stuck: &mut Stuck,
    policy: &mut dyn rutent_contracts::core_internal::calls::StuckOrders,
    moves: &mut Moves,
    order: &str,
    carries_out: &Decided,
    mover: &rutent_contracts::core_internal::Actor,
) -> Result<Moved, ResolveError> {
    let order = id(order);
    let actor = segments_support::core();
    on_parts(core, |parts| {
        stuck.carry_out(
            parts,
            policy,
            moves,
            Moving {
                order: &order,
                carries_out,
                mover,
                core: &actor,
            },
        )
    })
}

fn decided(decision: &rutent_contracts::core_internal::Decision) -> Decided {
    Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    }
}

// The tests -----------------------------------------------------------------------------------------------------

/// The withdrawal settles; the deposit is never handed over, and the recalculation from the reserve's ledger, where
/// the value sits, offers no route. Recorded, the part is stuck: its `no_route` cites the routing's decision record,
/// the order is marked stuck, and nothing is rolled back. The withdrawal stays settled, no reversal is asked, no
/// effect is recorded and nothing is held or released; the value rests at the ledger, where the operator sees it in
/// full. The part hands nothing more over and isn't recalculated, asking no one. An answer that leaves a route
/// records nothing.
// verifies: REQ-ORD-28, INV-4
#[test]
fn no_route_left_makes_the_order_stuck_and_nothing_is_rolled_back() {
    let (mut world, mut core, outcome) = left_no_route();
    let mut stuck = Stuck::new();
    let entries = core.log.borrow().entries.len();
    assert_eq!(
        record_no_route(
            &mut core,
            &mut stuck,
            &Recalculation::NotNow(NotRecalculable::Unknown)
        ),
        Err(StuckError::RouteLeft)
    );
    assert_eq!(core.log.borrow().entries.len(), entries, "nothing recorded");
    let (effects, held) = (count(&core, is_effect), core.exposures.held().count());

    let recorded = record_no_route(&mut core, &mut stuck, &outcome).expect("recorded");
    assert_eq!(recorded.state, OrderState::Stuck);
    let Recalculation::NoRoute { record } = &outcome else {
        unreachable!()
    };
    let log = core.log.borrow();
    let inputs = log.inputs();
    let no_route = inputs.last().expect("an input");
    assert_eq!(
        no_route.observed,
        Observed::NoRoute {
            decision_record: rutent_contracts::state_machine::Id::new(
                record.record.record_id().as_str()
            )
            .unwrap()
        }
    );
    drop(log);
    let order = id(ORDER);
    let part = core.segments.order(&order).unwrap().parts[0].clone();
    assert_eq!(part.state, OrderState::Stuck);
    assert_eq!(part.segments[0].state, SegmentState::Settled);
    assert_eq!(part.segments[1].state, SegmentState::Pending);
    assert_eq!(count(&core, is_reversal), 0, "no reversal is asked");
    assert_eq!(count(&core, is_effect), effects, "no effect is recorded");
    assert_eq!(
        core.exposures.held().count(),
        held + 1,
        "nothing released; the value at rest is held where it sits"
    );
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::new(AMOUNT).unwrap(),
        "the ceilings in flight count the value at rest"
    );
    assert_eq!(
        stuck.stuck_values(&core.exposures, &*core.clock),
        vec![StuckValue {
            order: order.clone(),
            asset: cop_unit(),
            amount: Amount::new(AMOUNT).unwrap(),
            age_seconds: 0,
        }],
        "the value resting at the ledger is seen in full"
    );

    let handled = world.fleet.platform.operations_received(origin_reserve());
    assert_eq!(
        try_run(&mut core, &mut world),
        Err(SegmentsError::Stuck(id(PART)))
    );
    assert_eq!(
        world.fleet.platform.operations_received(origin_reserve()),
        handled,
        "nothing more is handed over"
    );
    let mut rerouting = Rerouting::of(&core);
    let entries = core.log.borrow().entries.len();
    let again = rerouting
        .recalculate(&mut core, &mut world)
        .expect("the recalculation runs");
    assert_eq!(
        again,
        Recalculation::NotNow(NotRecalculable::Held(OrderState::Stuck))
    );
    assert_eq!(rerouting.asked, 0, "no one is asked");
    assert_eq!(core.log.borrow().entries.len(), entries, "nothing recorded");
    assert_eq!(
        record_no_route(&mut core, &mut stuck, &outcome),
        Err(StuckError::AlreadyStuck)
    );
    assert_eq!(count(&core, is_no_route), 1, "recorded once");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A failed final deposit leaves the value at the node where the destination reserve lives: with no route from
/// there, the state machine has the part wait for the customer, not stuck (`REQ-ORD-43`). It isn't on the
/// operator's stuck view and can't be resolved as stuck.
// verifies: REQ-ORD-28, REQ-ORD-43
#[test]
fn no_route_at_a_failed_final_deposit_waits_for_the_customer() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(last_reserve(), "deposit", Behaviour::act(Act::Refuse));
    let ran = core.run(&mut world);
    assert!(
        matches!(segments(&ran)[1].outcome, SegmentOutcome::Refused(_)),
        "{ran:?}"
    );
    world
        .fleet
        .world()
        .script_dry_run(last_reserve(), "deposit", Behaviour::act(Act::Refuse));
    let mut rerouting = Rerouting::of(&core);
    let outcome = rerouting.recalculate(&mut core, &mut world).unwrap();
    assert!(
        matches!(outcome, Recalculation::NoRoute { .. }),
        "{outcome:?}"
    );
    let mut stuck = Stuck::new();
    let recorded = record_no_route(&mut core, &mut stuck, &outcome).expect("recorded");
    assert_eq!(recorded.state, OrderState::WaitingForCustomer);
    assert!(!core.segments.stuck(&id(ORDER), &id(PART)));
    assert!(stuck.stuck_values(&core.exposures, &*core.clock).is_empty());
    assert!(core.exposures.stuck().is_empty());
    let mut policy = PermitsEveryStep::new(&core.log);
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &staff("desk-a", "alice"),
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::NotStuck)
    );
    assert_eq!(policy.asked, 0);
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Twenty orders settle at the reserve, each operation taking 30 s, so each tuple has its history and its p99 is
/// 30 s; formed, it is raised, half the advertised 60 s. The next order's withdrawal is carried out and its outcome
/// is unknown, its funds held. At exactly twice the p99 it isn't stuck; a second later it is: the figures are
/// recorded, the part declared stuck over time, the order marked stuck, and the declaration handed back as the
/// operator's warning, with the order on the operator's stuck view at what it holds. The advertised 60 s would have
/// given it until 120 s. Run again, the part asks nothing of its provider and hands nothing more over.
// verifies: REQ-ORD-29
#[test]
fn segment_past_twice_the_p99_makes_the_order_stuck_and_warns_the_operator() {
    let (mut world, mut core) = settled_history(&[30; HISTORY]);
    core.take_up(Named::another(21));
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let ran = run_taking(&mut core, &mut world, 30);
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::Unknown(_)),
        "{ran:?}"
    );
    let since = carried_since(&core, "p1-s1-of-21");
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());

    core.clock.set(since + 2 * 30);
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Running),
        "exactly twice the p99 is not over it"
    );
    assert_eq!(count(&core, is_stuck_declared), 0);

    core.clock.set(since + 2 * 30 + 1);
    let Ok(Watch::Stuck(called)) = watch(&mut core, &mut stuck, &mut raises) else {
        panic!("stuck past twice the p99");
    };
    assert_eq!(
        (
            called.order.as_str(),
            called.segment.as_str(),
            called.provider.as_str(),
            called.basis,
            called.figure_seconds,
            called.held_seconds,
        ),
        (
            "ord-21",
            "p1-s1-of-21",
            origin_reserve(),
            StuckBasis::TwiceP99,
            30,
            61
        )
    );
    let order = id("ord-21");
    assert!(core.segments.stuck(&order, &id(PART)));
    assert_eq!(
        stuck.stuck_values(&core.exposures, &*core.clock),
        vec![StuckValue {
            order: order.clone(),
            asset: cop_unit(),
            amount: Amount::new(AMOUNT).unwrap(),
            age_seconds: 0,
        }],
        "the operator sees it at what it holds"
    );
    assert_eq!(
        raises.raised.len(),
        2,
        "each tuple's first p99, against 60 s"
    );
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::AlreadyStuck)
    );
    assert_eq!(count(&core, is_stuck_declared), 1);
    let handled = world.fleet.platform.operations_received(origin_reserve());
    let ran = try_run(&mut core, &mut world).expect("what it gave back is recorded");
    assert_eq!(segments(&ran).len(), 1, "the deposit isn't handed over");
    assert!(matches!(
        segments(&ran)[0].outcome,
        SegmentOutcome::Unknown(_)
    ));
    assert_eq!(
        world.fleet.platform.operations_received(origin_reserve()),
        handled,
        "nothing is asked of the provider again"
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A grading that wants its node's record from the origin reserve at each grading, takes no answer as the record, and
/// holds the segment waiting on it.
struct NeverTakes;

impl Grading for NeverTakes {
    fn records_wanted(&mut self, settled: &ToGrade<'_>) -> Vec<RecordWanted> {
        vec![RecordWanted {
            node: format!("{}-ledger", origin_reserve()),
            provider: origin_reserve().into(),
            about: vec![settled.segment.as_str().to_owned()],
        }]
    }

    fn record_read(
        &mut self,
        _: &rutent_contracts::router_api::Id,
        _: &RecordWanted,
        _: Option<(
            &rutent_contracts::provider_role::Statement<rutent_contracts::provider_role::Operation>,
            &[u8],
        )>,
        _: &rutent_contracts::router_api::Timestamp,
    ) -> bool {
        false
    }

    fn grade(&mut self, _: &ToGrade<'_>) -> Graded {
        Graded::Waits(Short::Unreadable)
    }
}

/// A segment whose node record its publisher never gives is asked for it no more than the cap, however long it waits,
/// and then waits on what it waits on: the stuck check names it, a capped segment, on its tuple's clock, so a cap on the
/// reads never hides a segment from the stuck watch (`REQ-ORD-29`, `INV-3`, `T-020-67`'s Low 2).
// verifies: REQ-ORD-29, INV-3
#[test]
fn segment_capped_on_its_node_record_reads_is_named_by_the_stuck_check() {
    segments_support::list_node_record_reads();
    let (mut world, mut core) = settled_history(&[30; HISTORY]);
    core.take_up(Named::another(21));
    let session = world.context().session;
    let reads = |core: &Core| {
        count(core, |w| {
            matches!(
                w,
                What::Effect {
                    action: rutent_contracts::core_internal::Action::ReadNodeRecord { .. },
                    ..
                }
            )
        })
    };
    let cap = rutent_core_orch::segments::MAX_RECORD_TRIES as usize;
    let mut carried = false;
    for _ in 0..cap + 6 {
        let _ = core.try_run_with(
            &world.catalogue,
            &mut world.fleet.platform,
            &mut NoProxy,
            &mut NeverTakes,
            &session,
        );
        carried |= core
            .segments
            .carried_since(&id("ord-21"), &id("p1-s1-of-21"))
            .is_some();
        core.clock.set(core.clock.now().floor().0 + 3600);
    }
    assert_eq!(reads(&core), cap, "asked no more than the cap");
    assert!(
        carried,
        "the withdrawal was carried out and waits on its record"
    );
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    let Ok(Watch::Stuck(called)) = watch(&mut core, &mut stuck, &mut raises) else {
        panic!("a capped segment is still timed");
    };
    assert_eq!(
        (called.order.as_str(), called.segment.as_str(), called.basis),
        ("ord-21", "p1-s1-of-21", StuckBasis::TwiceP99),
        "the stuck check names the capped segment"
    );
    assert!(
        called.held_seconds >= cap as u64 * 3600,
        "held past the cap's reads: {called:?}"
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The withdrawal settles in 30 s, so that tuple has history; the deposit's tuple has none, and its outcome is
/// unknown. Its clock runs on twice its advertised 60 s, not on the withdrawal's p99: still running at 120 s, stuck
/// at 121 s, on the advertised time.
// verifies: REQ-ORD-29
#[test]
fn provider_with_no_history_is_timed_on_twice_its_advertised_time() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(last_reserve(), "deposit", Behaviour::act(Act::Unknown));
    let ran = run_taking(&mut core, &mut world, 30);
    assert!(
        matches!(segments(&ran)[1].outcome, SegmentOutcome::Unknown(_)),
        "{ran:?}"
    );
    let since = carried_since(&core, DEPOSIT);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    core.clock.set(since + 2 * DECLARED);
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Running)
    );
    core.clock.set(since + 2 * DECLARED + 1);
    let Ok(Watch::Stuck(called)) = watch(&mut core, &mut stuck, &mut raises) else {
        panic!("stuck past twice the advertised time");
    };
    assert_eq!(
        (called.segment.as_str(), called.basis, called.figure_seconds),
        (DEPOSIT, StuckBasis::TwiceAdvertised, DECLARED)
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The figures the call ran on are recorded before the declaration that rests on them: the order, the part, the
/// provider holding the funds, the basis, the figure and how long they had been held. A declaration the log can't
/// take now is appended as built on the next call, its figures recorded once.
// verifies: REQ-ORD-6, INV-8
#[test]
fn figures_behind_a_stuck_call_are_on_record() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let ran = core.run(&mut world);
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::Unknown(_)),
        "{ran:?}"
    );
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    core.clock.set(since + 2 * DECLARED + 5);
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Stuck, Fault::Unavailable));
    }
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Err(StuckError::Append(
            rutent_contracts::core_internal::calls::AppendFailure::Unavailable
        ))
    );
    assert!(!core.segments.stuck(&id(ORDER), &id(PART)));
    core.clock.advance(7);
    let Ok(Watch::Stuck(called)) = watch(&mut core, &mut stuck, &mut raises) else {
        panic!("declared on the next call");
    };
    assert_eq!(
        called.held_seconds,
        2 * DECLARED + 5,
        "the figures as first built"
    );
    let log = core.log.borrow();
    let records = log.records();
    let calls: Vec<_> = records
        .iter()
        .filter(|(_, w)| matches!(w, What::StuckCall { .. }))
        .collect();
    assert_eq!(calls.len(), 1, "the figures are recorded once");
    let (
        at,
        What::StuckCall {
            order,
            part,
            provider,
            basis,
            figure_seconds,
            held_seconds,
        },
    ) = calls[0]
    else {
        unreachable!()
    };
    assert_eq!(
        (
            order.as_str(),
            part.as_str(),
            provider.as_str(),
            *basis,
            u64::from(*figure_seconds),
            u64::from(*held_seconds),
        ),
        (
            ORDER,
            PART,
            origin_reserve(),
            StuckBasis::TwiceAdvertised,
            DECLARED,
            2 * DECLARED + 5
        )
    );
    let declared: Vec<usize> = records
        .iter()
        .filter(|(_, w)| is_stuck_declared(w))
        .map(|(i, _)| *i)
        .collect();
    assert_eq!(declared.len(), 1, "declared once");
    assert!(*at < declared[0], "the figures before the declaration");
    drop(log);
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The settlement time differences raised, as (before, now, cited entries), and how each was recorded.
fn settlement_changes(raised: &[rutent_core_orch::stuck::Raised]) -> Vec<(u64, u64, usize, bool)> {
    raised
        .iter()
        .map(|r| {
            let Difference::SettlementTime {
                provider,
                before_seconds,
                now_seconds,
            } = &r.raise.difference
            else {
                panic!("a settlement time difference");
            };
            assert_eq!(provider.as_str(), origin_reserve());
            (
                u64::from(*before_seconds),
                u64::from(*now_seconds),
                r.raise.cites.len(),
                r.delivered,
            )
        })
        .collect()
}

fn raises_recorded(core: &Core, outcome: Outcome) -> usize {
    core.log
        .borrow()
        .verified()
        .iter()
        .filter(|v| matches!(v.what, What::Raise { .. }) && v.outcome == outcome)
        .count()
}

/// Twenty orders settle at the reserve taking 30 s: each tuple's first p99, half the advertised 60 s, is raised,
/// citing the settlement that formed it. One more at 31 s moves it under half, and nothing is raised. One at 60 s
/// doubles it: each tuple's change is raised, citing the baseline's settlement and its own, and recorded as
/// delivered. Learnt again, nothing is raised twice. A raise the operator's channel doesn't deliver is recorded as
/// failed. The p99 falling after a long slow history is the unit test's (`p99_falls_after_a_long_slow_history`).
// verifies: REQ-ORD-6
#[test]
fn material_change_in_a_providers_p99_is_raised() {
    let (mut world, mut core) = settled_history(&[30; HISTORY]);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    let learn = |core: &mut Core, stuck: &mut Stuck, raises: &mut Raises| {
        let actor = segments_support::core();
        on_parts(core, |parts| stuck.learn(parts, raises, &actor)).expect("learnt")
    };
    assert_eq!(
        settlement_changes(&learn(&mut core, &mut stuck, &mut raises)),
        vec![(DECLARED, 30, 1, true); 2],
        "each tuple's first p99, against the advertised time"
    );

    core.take_up(Named::another(21));
    let _ = run_taking(&mut core, &mut world, 31);
    assert!(
        learn(&mut core, &mut stuck, &mut raises).is_empty(),
        "31 s is no material change from 30 s"
    );

    core.take_up(Named::another(22));
    let _ = run_taking(&mut core, &mut world, 60);
    assert_eq!(
        settlement_changes(&learn(&mut core, &mut stuck, &mut raises)),
        vec![(30, 60, 2, true); 2]
    );
    assert_eq!(raises.raised.len(), 4);
    assert_eq!(raises_recorded(&core, Outcome::Done {}), 4);
    assert!(
        learn(&mut core, &mut stuck, &mut raises).is_empty(),
        "nothing raised twice"
    );
    assert_eq!(raises.raised.len(), 4);

    raises.delivers = false;
    core.take_up(Named::another(23));
    let _ = run_taking(&mut core, &mut world, 120);
    assert_eq!(
        settlement_changes(&learn(&mut core, &mut stuck, &mut raises)),
        vec![(60, 120, 2, false); 2]
    );
    assert_eq!(raises_recorded(&core, Outcome::Failed {}), 2);
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Each tuple's first p99 is raised, and the log refuses the raise's entries: the raise is dropped, never retried,
/// and the stuck clock still runs. A part over twice the p99 is declared stuck all the same, since detection never
/// holds up the primary path.
// verifies: REQ-ORD-29, REQ-ORD-9
#[test]
fn raise_the_log_refuses_holds_up_no_stuck_call() {
    let (mut world, mut core) = settled_history(&[30; HISTORY]);
    core.take_up(Named::another(21));
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let _ = run_taking(&mut core, &mut world, 30);
    let since = carried_since(&core, "p1-s1-of-21");
    for _ in 0..2 {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Raise, Fault::Refuse));
    }
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    core.clock.set(since + 2 * 30 + 1);
    let Ok(Watch::Stuck(called)) = watch(&mut core, &mut stuck, &mut raises) else {
        panic!("stuck though the raises were refused");
    };
    assert_eq!(
        (called.basis, called.figure_seconds),
        (StuckBasis::TwiceP99, 30)
    );
    assert_eq!(raises.raised.len(), 2, "each tuple's change raised once");
    assert_eq!(count(&core, |w| matches!(w, What::Raise { .. })), 0);
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::AlreadyStuck)
    );
    assert_eq!(raises.raised.len(), 2, "a refused raise isn't raised again");
    assert_eq!(
        count(&core, |w| matches!(w, What::Raise { .. })),
        0,
        "nor appended again"
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Stuck over time, the order's state is the customer's to read, and its segment the provider's that ran it, each on
/// a read policy allows and records; another provider's read of it is refused, and recorded.
// verifies: REQ-ORD-6
#[test]
fn stuck_state_is_visible_to_the_customer_and_the_provider() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(last_reserve(), "deposit", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let since = carried_since(&core, DEPOSIT);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let order = id(ORDER);
    let reads = |core: &Core| {
        core.log
            .borrow()
            .records()
            .iter()
            .filter(|(_, w)| matches!(w, What::CheckRead { .. }))
            .count()
    };
    let before = reads(&core);
    let status = core
        .segments
        .status(
            &mut core.policy,
            &*core.clock,
            &mut core.ids,
            &customer(),
            None,
            &order,
        )
        .expect("the customer reads its order");
    assert_eq!(status.state, OrderState::Stuck);
    let seen = seen_by_provider(
        &core.segments,
        &mut core.policy,
        &*core.clock,
        &mut core.ids,
        &provider_desk(),
        &order,
        &id(DEPOSIT),
    )
    .expect("the provider reads its segment");
    assert_eq!(
        (seen.part_state, seen.segment_state),
        (OrderState::Stuck, SegmentState::OutcomeUnknown)
    );
    let refused = seen_by_provider(
        &core.segments,
        &mut core.policy,
        &*core.clock,
        &mut core.ids,
        &other_provider_desk(),
        &order,
        &id(DEPOSIT),
    );
    assert!(
        matches!(refused, Err(StatusError::NotReadable)),
        "{refused:?}"
    );
    // A stranger is told the same of a segment that exists and of one that doesn't, and of an order Core doesn't
    // follow: policy is asked first, whatever the order, and only an allowed reader learns it is unknown.
    for (order, segment) in [(ORDER, "no-such-segment"), ("ord-nobody", DEPOSIT)] {
        let unknown = seen_by_provider(
            &core.segments,
            &mut core.policy,
            &*core.clock,
            &mut core.ids,
            &other_provider_desk(),
            &id(order),
            &id(segment),
        );
        assert!(
            matches!(unknown, Err(StatusError::NotReadable)),
            "{order} {segment}: {unknown:?}"
        );
    }
    assert_eq!(reads(&core), before + 5, "each read recorded");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// With policy's stuck rules as they stand, unbuilt, the decide step is not known: it is recorded, kept for nothing,
/// and a move naming it is refused before policy is asked. Where policy permits every step, Core still refuses a move
/// by the decider's own party, through another login, or by the decider's own login under another stated party, and
/// a move naming a decision Core doesn't hold, a forged one, one of another order, or one policy answered as if to
/// another request. Nothing moves and no effect is recorded.
// verifies: REQ-AUZ-4
#[test]
fn move_step_without_another_actors_decision_is_refused() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut moves = Moves::default();
    let resolution = back_to_origin(AMOUNT);
    let (alice, alice_again, bob) = (
        staff("desk-a", "alice"),
        staff("desk-a", "alice-second-login"),
        staff("desk-b", "bob"),
    );

    let mut unbuilt = Unbuilt::new(PolicyPath(Rc::clone(&core.log)));
    unbuilt.reopen();
    let not_known = decide(
        &mut core,
        &mut stuck,
        &mut unbuilt,
        &alice,
        &resolution,
        evidence,
    )
    .expect("asked");
    assert!(matches!(not_known.outcome, Answer::NotKnown { .. }));
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut unbuilt,
            &mut moves,
            ORDER,
            &decided(&not_known),
            &bob
        ),
        Err(ResolveError::NoDecision)
    );

    let mut policy = PermitsEveryStep::new(&core.log);
    let permitted = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &resolution,
        evidence,
    )
    .expect("asked");
    assert!(matches!(permitted.outcome, Answer::Permit {}));
    let asked = policy.asked;
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &decided(&permitted),
            &alice_again
        ),
        Err(ResolveError::SameParty)
    );
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &decided(&permitted),
            &staff("desk-b", "alice")
        ),
        Err(ResolveError::SameLogin),
        "one login under another stated party is one actor"
    );
    let forged = Decided {
        request: permitted.request.clone(),
        decision: id("forged-decision"),
    };
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &forged,
            &bob
        ),
        Err(ResolveError::NoDecision)
    );
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            "ord-9",
            &decided(&permitted),
            &bob
        ),
        Err(ResolveError::NoDecision)
    );
    assert_eq!(policy.asked, asked, "policy isn't asked for a refused move");
    let mut answering_another = PermitsEveryStep::new(&core.log);
    answering_another.answers_another = true;
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut answering_another,
            &alice,
            &resolution,
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::NotItsAnswer)
    );
    assert!(moves.0.is_empty(), "nothing moves");
    assert_eq!(count(&core, is_resolve_stuck), 0, "no effect is recorded");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Decided by one party naming its evidence and moved by another, the resolution is recorded as a `resolve_stuck`
/// effect on the move's permit, carrying out exactly the decided outcome, and moved once: an effect whose append the
/// log couldn't take is appended as built and carried out once, asking policy nothing again, and only by its own
/// mover for its own order; a result the log couldn't take is appended on the next call with nothing carried out
/// again. The part is resolved:
/// the operator's stuck view drops it, the order's stuck mark goes, and no second decision or move is taken.
// verifies: REQ-AUZ-4, INV-8
#[test]
fn resolution_is_moved_once_by_another_party_on_its_decision() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut moves = Moves::stating(&core, []);
    let mut policy = PermitsEveryStep::new(&core.log);
    let resolution = back_to_origin(AMOUNT);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let permitted = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &resolution,
        evidence,
    )
    .expect("asked");
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Effect, Fault::Unavailable));
    }
    assert!(matches!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &decided(&permitted),
            &bob
        ),
        Err(ResolveError::Append(_))
    ));
    assert!(
        moves.0.is_empty(),
        "nothing moves before its effect is recorded"
    );
    let asked = policy.asked;
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &decided(&permitted),
            &alice
        ),
        Err(ResolveError::NotTheMover),
        "the decider can't finish another's move"
    );
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            "ord-9",
            &decided(&permitted),
            &bob
        ),
        Err(ResolveError::NoDecision),
        "nor can it be finished for another order"
    );
    assert!(moves.0.is_empty());
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::LaterResult, Fault::Unavailable));
    }
    assert!(matches!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &decided(&permitted),
            &bob
        ),
        Err(ResolveError::Append(_))
    ));
    assert_eq!(moves.0.len(), 1, "carried out once its effect is recorded");
    let moved = carry_out(
        &mut core,
        &mut stuck,
        &mut policy,
        &mut moves,
        ORDER,
        &decided(&permitted),
        &bob,
    )
    .expect("moved");
    assert!(
        matches!(
            moved,
            Moved::CarriedOut {
                resolved: Resolved::Done,
                ..
            }
        ),
        "{moved:?}"
    );
    assert_eq!(policy.asked, asked, "policy isn't asked again");
    assert_eq!(moves.0.len(), 1, "moved once");
    // The move goes under the transaction its decision named (`stuck-effect-moves-the-decided-resolution`).
    let decided_under = decided_transaction(&core);
    assert_eq!(
        moves.0[0].action,
        Action::ResolveStuck {
            order: id(ORDER),
            carries_out: decided(&permitted),
            resolution: resolution.clone(),
            transaction: decided_under,
        }
    );
    assert_eq!(count(&core, is_resolve_stuck), 1);
    let resolved: Vec<_> = core
        .log
        .borrow()
        .inputs()
        .iter()
        .filter_map(|i| match &i.observed {
            Observed::StuckResolved { to, .. } => Some(*to),
            _ => None,
        })
        .collect();
    assert_eq!(
        resolved,
        vec![rutent_contracts::state_machine::ResolvedTo::Origin],
        "the part's resolution recorded once, back at its origin"
    );
    assert!(stuck.stuck_values(&core.exposures, &*core.clock).is_empty());
    assert!(!stuck.is_stuck(&id(ORDER), &id(PART)));
    assert!(core.exposures.stuck().is_empty());
    assert_eq!(
        carry_out(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            ORDER,
            &decided(&permitted),
            &staff("desk-c", "carol")
        ),
        Err(ResolveError::NoDecision)
    );
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &alice,
            &resolution,
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::Resolved)
    );
    assert_eq!(moves.0.len(), 1);
    // The order Core follows took the `stuck_resolved`: the part ended where its resolution sent it, and running it
    // again hands nothing of it over (`REQ-STM-6`).
    let followed = core.segments.order(&id(ORDER)).expect("followed");
    assert_eq!(followed.parts[0].state, OrderState::EndedWithoutCompleting);
    let mut world = world;
    let handled = world.fleet.platform.operations_received(origin_reserve());
    assert_eq!(
        try_run(&mut core, &mut world).map(|_| ()),
        Err(SegmentsError::Stuck(id(PART)))
    );
    assert_eq!(
        world.fleet.platform.operations_received(origin_reserve()),
        handled
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A decision that names no evidence, delivers to an account that is neither the order's destination nor its
/// origin, moves more than the part holds or another asset, or moves it through a provider the part never ran at,
/// is refused before policy is asked (`THR-77`).
// verifies: REQ-AUZ-4
#[test]
fn resolution_elsewhere_or_beyond_the_stuck_value_is_refused() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let alice = staff("desk-a", "alice");
    // The statement it rests on is logged first, so the log's length is the decision's own to leave as it is.
    let own = evidence(&mut core);
    let entries = core.log.borrow().entries.len();
    let refused =
        |core: &mut Core, stuck: &mut Stuck, policy: &mut PermitsEveryStep, r, e: &[_]| {
            decide(core, stuck, policy, &alice, &r, |_: &mut Core| e.to_vec()).map(|_| ())
        };
    assert_eq!(
        refused(
            &mut core,
            &mut stuck,
            &mut policy,
            back_to_origin(AMOUNT),
            &[]
        ),
        Err(ResolveError::NoEvidence)
    );
    let to_a_friend = Resolution::Deliver {
        by: id(origin_reserve()),
        to: Destination {
            account: id("acct-of-a-friend"),
            ..origin()
        },
        asset: cop_unit(),
        amount: PositiveAmount::new(AMOUNT).unwrap(),
    };
    assert_eq!(
        refused(&mut core, &mut stuck, &mut policy, to_a_friend, &own),
        Err(ResolveError::ElsewhereThanItsEnds)
    );
    assert_eq!(
        refused(
            &mut core,
            &mut stuck,
            &mut policy,
            back_to_origin("1000001"),
            &own
        ),
        Err(ResolveError::NotItsValue)
    );
    let another_asset = Resolution::Deliver {
        by: id(origin_reserve()),
        to: origin(),
        asset: Denomination {
            id: "USD".into(),
            decimals: 2,
        },
        amount: PositiveAmount::new("1").unwrap(),
    };
    assert_eq!(
        refused(&mut core, &mut stuck, &mut policy, another_asset, &own),
        Err(ResolveError::NotItsValue)
    );
    let elsewhere: Id = id("sim-reserve-b");
    let another_provider = Resolution::Deliver {
        by: elsewhere,
        to: origin(),
        asset: cop_unit(),
        amount: PositiveAmount::new(AMOUNT).unwrap(),
    };
    assert_eq!(
        refused(&mut core, &mut stuck, &mut policy, another_provider, &own),
        Err(ResolveError::NotItsValue)
    );
    assert_eq!(policy.asked, 0, "policy isn't asked");
    assert_eq!(core.log.borrow().entries.len(), entries, "nothing recorded");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

fn moves_once(
    core: &mut Core,
    stuck: &mut Stuck,
    policy: &mut PermitsEveryStep,
    moves: &mut Moves,
    decision: &rutent_contracts::core_internal::Decision,
    mover: &rutent_contracts::core_internal::Actor,
) -> Result<Moved, ResolveError> {
    carry_out(core, stuck, policy, moves, ORDER, &decided(decision), mover)
}

fn to_destination(core: &Core, amount: &str) -> Resolution {
    Resolution::Deliver {
        by: id(origin_reserve()),
        to: destination(core),
        asset: cop_unit(),
        amount: PositiveAmount::new(amount).unwrap(),
    }
}

/// The reviewer's sequence: two decisions for the part's whole value; the first's move stops before the log takes
/// its effect. While it is in progress, nothing more is decided for the part and no other decision moves; the move is
/// finished by its mover, the value moves once, and every other decision is spent. Moved once, never twice.
// verifies: REQ-AUZ-4, INV-8
#[test]
fn resumed_move_never_pays_a_part_twice() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let (mut policy, mut moves) = (PermitsEveryStep::new(&core.log), Moves::stating(&core, []));
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let earlier = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("asked");
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("asked");
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Effect, Fault::Unavailable));
    }
    assert!(matches!(
        moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob),
        Err(ResolveError::Append(_))
    ));
    let to = to_destination(&core, AMOUNT);
    assert_eq!(
        decide(&mut core, &mut stuck, &mut policy, &alice, &to, evidence).map(|_| ()),
        Err(ResolveError::MoveInProgress),
        "nothing more is decided while a move is in progress"
    );
    assert_eq!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &earlier,
            &bob
        ),
        Err(ResolveError::MoveInProgress),
        "no other decision moves meanwhile"
    );
    assert!(matches!(
        moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    for decision in [&first, &earlier] {
        assert_eq!(
            moves_once(
                &mut core,
                &mut stuck,
                &mut policy,
                &mut moves,
                decision,
                &bob
            ),
            Err(ResolveError::NoDecision)
        );
    }
    assert_eq!(moves.0.len(), 1, "moved once");
    assert_eq!(count(&core, is_resolve_stuck), 1);
    assert!(stuck.stuck_values(&core.exposures, &*core.clock).is_empty());
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A part is resolved once, on its resolution's move done, so a resolution moves all of what the part holds: one
/// for 1 unit of a 1 000 000 part, which would leave the rest stranded, is refused, and so is one for more. One for
/// the whole is decided and moved, and the part is resolved, its value released.
// verifies: REQ-AUZ-4, REQ-OPS-2
#[test]
fn resolution_moves_the_whole_of_what_the_part_holds() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let (mut policy, mut moves) = (PermitsEveryStep::new(&core.log), Moves::stating(&core, []));
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    for amount in ["1", "999999", "1000001"] {
        assert_eq!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &alice,
                &back_to_origin(amount),
                evidence
            )
            .map(|_| ()),
            Err(ResolveError::NotItsValue),
            "{amount}"
        );
    }
    assert_eq!(policy.asked, 0);
    let whole = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    assert!(matches!(
        moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &whole, &bob),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    assert!(!stuck.is_stuck(&id(ORDER), &id(PART)));
    assert!(stuck.stuck_values(&core.exposures, &*core.clock).is_empty());
    assert!(core.exposures.stuck().is_empty());
    assert_eq!(moves.0.len(), 1);
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The log answers the effect's append with the withdrawal effect's receipt, every try: Core takes no receipt that
/// isn't its entry's, so nothing moves and no effect rests on a record the log didn't take. Tried again, the effect
/// is recorded and moved once, on its own receipt, held in the one register the segments keep.
// verifies: INV-8, REQ-AUZ-4
#[test]
fn replayed_receipt_moves_nothing_without_its_record() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let (mut policy, mut moves) = (PermitsEveryStep::new(&core.log), Moves::stating(&core, []));
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let decision = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Effect, Fault::Replay));
    }
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &decision,
            &bob
        ),
        Err(ResolveError::Append(_))
    ));
    assert!(
        moves.0.is_empty(),
        "nothing moves on another entry's receipt"
    );
    assert_eq!(count(&core, is_resolve_stuck), 0);
    core.log
        .borrow_mut()
        .faults
        .push_back((On::Effect, Fault::Replay));
    let Ok(Moved::CarriedOut {
        effect,
        resolved: Resolved::Done,
        ..
    }) = moves_once(
        &mut core,
        &mut stuck,
        &mut policy,
        &mut moves,
        &decision,
        &bob,
    )
    else {
        panic!("moved on its own receipt");
    };
    assert_eq!(moves.0.len(), 1);
    assert_eq!(moves.0[0].receipt, effect);
    assert_eq!(count(&core, is_resolve_stuck), 1);
    let log = core.log.borrow();
    let at = usize::try_from(u64::from(effect.index)).unwrap();
    assert!(
        matches!(&log.entries[at].0, rutent_contracts::core_internal::Entry::Verified(v) if is_resolve_stuck(&v.what))
    );
    drop(log);
    assert!(
        core.segments.acted_on(&effect),
        "one register of effects acted on"
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A move that failed spends its decision: carol can't take bob's decision on again, nor bob, and a new move needs
/// a new decision. A move whose outcome is unknown spends its decision too and holds the part: nothing more is
/// decided or moved for it, the value stays on the operator's view in full, and taking the move on again carries
/// nothing out.
// verifies: REQ-AUZ-4, REQ-ORD-1
#[test]
fn failed_or_unknown_move_spends_its_decision() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(
        Vec::new(),
        [Resolved::Failed, Resolved::Unknown].into(),
        None,
    );
    let (alice, bob, carol) = (
        staff("desk-a", "alice"),
        staff("desk-b", "bob"),
        staff("desk-c", "carol"),
    );
    let failed = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut {
        resolved: Resolved::Failed,
        result: Some(_),
        ..
    }) = moves_once(
        &mut core,
        &mut stuck,
        &mut policy,
        &mut moves,
        &failed,
        &bob,
    )
    else {
        panic!("failed, its result recorded");
    };
    for mover in [&carol, &bob] {
        assert_eq!(
            moves_once(
                &mut core,
                &mut stuck,
                &mut policy,
                &mut moves,
                &failed,
                mover
            ),
            Err(ResolveError::NoDecision),
            "a failed move's decision is spent"
        );
    }
    let unknown = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut {
        resolved: Resolved::Unknown,
        result: Some(_),
        ..
    }) = moves_once(
        &mut core,
        &mut stuck,
        &mut policy,
        &mut moves,
        &unknown,
        &bob,
    )
    else {
        panic!("unknown, recorded unanswered");
    };
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &alice,
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::OutcomeUnknown)
    );
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &unknown,
            &bob
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Unknown,
            result: Some(_),
            ..
        })
    ));
    assert_eq!(moves.0.len(), 2, "nothing carried out again");
    assert!(stuck.is_stuck(&id(ORDER), &id(PART)));
    assert_eq!(
        stuck.stuck_values(&core.exposures, &*core.clock)[0].amount,
        Amount::new(AMOUNT).unwrap()
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The order's destination and origin come from Core's records, never from the decision's caller: with none
/// followed, nothing is decided. The destination, its account included, is the log's own record of the order's
/// permitted authorisation, never one policy refused; an order the log holds no such record of has none. The origin is the reserve and outer
/// node the order's withdrawal took the value from, and an account the withdrawal Core signed named: a friend's
/// account at the destination or at the origin is refused.
// verifies: REQ-AUZ-4, REQ-AUZ-3
#[test]
fn resolution_ends_come_from_cores_records() {
    let (_world, mut core, outcome) = left_no_route();
    let mut stuck = Stuck::new();
    record_no_route(&mut core, &mut stuck, &outcome).expect("recorded");
    let mut policy = PermitsEveryStep::new(&core.log);
    let alice = staff("desk-a", "alice");
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &alice,
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::NoEnds)
    );
    assert_eq!(
        stuck.follow(
            &core.segments,
            &recorded(&core),
            &id("ord-without-a-record")
        ),
        Err(StuckError::Unknown)
    );
    let unauthorised: Vec<_> = recorded(&core)
        .into_iter()
        .filter(|e| {
            !matches!(e, rutent_contracts::core_internal::Entry::Verified(v)
            if matches!(v.what, What::Authorise { .. }))
        })
        .collect();
    assert_eq!(
        stuck.follow(&core.segments, &unauthorised, &id(ORDER)),
        Err(StuckError::NotItsAuthorisation),
        "no authorisation recorded, no ends"
    );
    assert_eq!(policy.asked, 0);
    // A later authorisation policy refused, naming a friend's account, is no record of the order's destination.
    let mut with_refused = recorded(&core);
    let refused = with_refused
        .iter()
        .find_map(|e| match e {
            rutent_contracts::core_internal::Entry::Verified(v)
                if matches!(v.what, What::Authorise { .. }) =>
            {
                let mut v = v.clone();
                if let What::Authorise { authorisation, .. } = &mut v.what {
                    authorisation.destination.account = id("acct-of-a-friend");
                }
                v.outcome = Outcome::Refused {
                    class: rutent_contracts::core_internal::RefusalClass::NotPermitted,
                };
                Some(rutent_contracts::core_internal::Entry::Verified(v))
            }
            _ => None,
        })
        .unwrap();
    with_refused.push(refused);
    stuck
        .follow(&core.segments, &with_refused, &id(ORDER))
        .expect("its ends are the log's permitted authorisation");
    for resolution in [back_to_origin(AMOUNT), to_destination(&core, AMOUNT)] {
        assert!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &alice,
                &resolution,
                evidence
            )
            .is_ok()
        );
    }
    for to in [
        Destination {
            account: id("acct-of-a-friend"),
            ..destination(&core)
        },
        Destination {
            account: id("acct-of-a-friend"),
            ..origin()
        },
    ] {
        let to_a_friend = Resolution::Deliver {
            by: id(origin_reserve()),
            to,
            asset: cop_unit(),
            amount: PositiveAmount::new(AMOUNT).unwrap(),
        };
        assert_eq!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &alice,
                &to_a_friend,
                evidence
            )
            .map(|_| ()),
            Err(ResolveError::ElsewhereThanItsEnds)
        );
    }
}

/// The withdrawal's outcome is unknown, and the log can't take its result's stated entry: the segment was carried
/// out with something still to record. Declared stuck over time, the part hands nothing over, but running it again
/// records what the segment gave back, each step once, asking nothing of the provider again. A late outcome from
/// the provider itself has no path into Core yet (`T-020-12`, `T-024-06`).
// verifies: REQ-ORD-28, REQ-ORD-1
#[test]
fn stuck_part_records_what_its_carried_segment_gave_back() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    for _ in 0..3 {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::StatedResult, Fault::Unavailable));
    }
    let first = try_run(&mut core, &mut world);
    assert!(first.is_err());
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let handled = world.fleet.platform.operations_received(origin_reserve());
    let results = |core: &Core| {
        core.log
            .borrow()
            .entries
            .iter()
            .filter(|(e, _)| {
                matches!(e,
            rutent_contracts::core_internal::Entry::Stated(s)
                if s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE)
            })
            .count()
    };
    let before = results(&core);
    let ran = try_run(&mut core, &mut world).expect("recorded");
    assert_eq!(segments(&ran).len(), 1);
    assert!(matches!(
        segments(&ran)[0].outcome,
        SegmentOutcome::Unknown(_)
    ));
    assert_eq!(results(&core), before + 1, "what it gave back is recorded");
    assert_eq!(
        world.fleet.platform.operations_received(origin_reserve()),
        handled,
        "nothing asked again"
    );
    let _ = try_run(&mut core, &mut world).expect("recorded");
    assert_eq!(results(&core), before + 1, "recorded once");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A `no_route` the log can't take now is kept: the next timing of the part appends it as built rather than
/// overwriting it, and the part is stuck, recorded once.
// verifies: REQ-ORD-28, INV-8
#[test]
fn no_route_the_log_couldnt_take_is_appended_by_the_next_watch() {
    let (world, mut core, outcome) = left_no_route();
    let mut stuck = Stuck::new();
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Stuck, Fault::Unavailable));
    }
    assert!(matches!(
        record_no_route(&mut core, &mut stuck, &outcome),
        Err(StuckError::Append(_))
    ));
    assert!(!core.segments.stuck(&id(ORDER), &id(PART)));
    let mut raises = Raises::default();
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::AlreadyStuck)
    );
    assert!(core.segments.stuck(&id(ORDER), &id(PART)));
    assert_eq!(count(&core, is_no_route), 1);
    assert_eq!(count(&core, is_stuck_declared), 0, "nothing overwrote it");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// After a restart, the order is rebuilt from the log's inputs: it reads stuck, so it hands nothing over, and a
/// fresh stuck record, which holds no declaration, decides nothing for it. Neither place alone lets its value move.
// verifies: REQ-ORD-28, REQ-AUZ-4
#[test]
fn restart_keeps_a_stuck_part_from_moving() {
    let (mut world, mut core, _) = stuck_by_no_route();
    let inputs: Vec<_> = core.log.borrow().inputs().into_iter().cloned().collect();
    let mut rebuilt = rutent_core_orch::segments::Segments::new();
    assert!(rebuilt.follow_recorded(&*core.clock, &inputs));
    assert!(rebuilt.stuck(&id(ORDER), &id(PART)));
    core.segments = rebuilt;
    assert_eq!(
        try_run(&mut core, &mut world),
        Err(SegmentsError::Stuck(id(PART)))
    );
    let mut fresh = Stuck::new();
    follow(&core, &mut fresh).expect("its ends are Core's");
    let mut policy = PermitsEveryStep::new(&core.log);
    assert_eq!(
        decide(
            &mut core,
            &mut fresh,
            &mut policy,
            &staff("desk-a", "alice"),
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::NotStuck)
    );
    assert_eq!(policy.asked, 0);
}

/// Stuck over time, its withdrawal's outcome unknown, the part's value may still be in motion: nothing is decided
/// for it until that outcome is settled (`AC-6`), and running it again carries nothing out and keeps its hold.
// verifies: REQ-ORD-8, REQ-AUZ-4
#[test]
fn unknown_withdrawal_holds_the_stuck_parts_decision_back() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    follow(&core, &mut stuck).expect("its ends are Core's");
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let mut policy = PermitsEveryStep::new(&core.log);
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &staff("desk-a", "alice"),
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::ValueInMotion(id(WITHDRAWAL)))
    );
    let handled = world.fleet.platform.operations_received(origin_reserve());
    let _ = try_run(&mut core, &mut world);
    assert_eq!(
        world.fleet.platform.operations_received(origin_reserve()),
        handled
    );
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::new(AMOUNT).unwrap(),
        "its value stays held"
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The order's ends are followed when it is taken up. Its deposit is never handed over (policy refuses its move), the
/// route is recalculated from the ledger and its deposit isn't handed over either, and the next routing offers nothing: the part is stuck
/// on a recalculated route, and its ends, followed before, still decide where its value may go. Following again
/// changes nothing, and another authorisation can't replace them.
// verifies: REQ-AUZ-4, REQ-ORD-28
#[test]
fn ends_followed_at_take_up_survive_a_recalculation() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    let mut stuck = Stuck::new();
    follow(&core, &mut stuck).expect("followed at take-up");
    let _ = run_with_the_deposit_refused(&mut core, &mut world);
    let mut rerouting = Rerouting::of(&core);
    let Ok(Recalculation::Recalculated(done)) = rerouting.recalculate(&mut core, &mut world) else {
        panic!("recalculated");
    };
    // Policy refuses the recalculated route's deposit too, so nothing of it is handed over.
    let refuser = core.policy.refuser();
    refuser.set(Some(
        rutent_contracts::core_internal::RefusalClass::NotPermitted,
    ));
    let ran = Rerouting::run(
        &mut core,
        &world.catalogue,
        &mut world.fleet.platform,
        &done,
    )
    .expect("ran");
    refuser.set(None);
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::NotPermitted(_)),
        "{ran:?}"
    );
    world
        .fleet
        .world()
        .script_dry_run(last_reserve(), "deposit", Behaviour::act(Act::Refuse));
    let outcome = rerouting
        .recalculate(&mut core, &mut world)
        .expect("routed");
    assert!(
        matches!(outcome, Recalculation::NoRoute { .. }),
        "{outcome:?}"
    );
    let no_route = record_no_route(&mut core, &mut stuck, &outcome).expect("recorded");
    assert_eq!(no_route.state, OrderState::Stuck);
    follow(&core, &mut stuck).expect("following again keeps what was followed");
    let mut other = recorded(&core);
    for entry in &mut other {
        if let rutent_contracts::core_internal::Entry::Verified(v) = entry
            && let What::Authorise { authorisation, .. } = &mut v.what
        {
            authorisation.destination.account = id("acct-of-a-friend");
        }
    }
    assert_eq!(
        stuck.follow(&core.segments, &other, &id(ORDER)),
        Err(StuckError::NotItsAuthorisation),
        "the ends first followed stand"
    );
    let mut policy = PermitsEveryStep::new(&core.log);
    for resolution in [back_to_origin(AMOUNT), to_destination(&core, AMOUNT)] {
        assert!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &staff("desk-a", "alice"),
                &resolution,
                evidence
            )
            .is_ok_and(|d| matches!(d.outcome, Answer::Permit {})),
        );
    }
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The log refuses the resolution's effect: nothing moved, the permit backs no effect, and the move leaves the part
/// free. Its decision is spent; a new decision and move go through.
// verifies: REQ-AUZ-4, INV-7
#[test]
fn effect_the_log_refuses_frees_the_part_and_spends_its_decision() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let (mut policy, mut moves) = (PermitsEveryStep::new(&core.log), Moves::stating(&core, []));
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let refused = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    core.log
        .borrow_mut()
        .faults
        .push_back((On::Effect, Fault::Refuse));
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &refused,
            &bob
        ),
        Err(ResolveError::Append(
            rutent_contracts::core_internal::calls::AppendFailure::Refused(_)
        ))
    ));
    assert!(moves.0.is_empty());
    assert_eq!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &refused,
            &bob
        ),
        Err(ResolveError::NoDecision),
        "its decision is spent"
    );
    let again = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("the part is free to decide");
    assert!(matches!(
        moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &again, &bob),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    assert_eq!(moves.0.len(), 1);
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The receipt rule Core holds a stuck entry's receipt to is the log's own: an entry `CMP-CORE-AUDIT`'s log takes
/// is answered with a receipt that passes it, and one of another entry doesn't.
// verifies: INV-8, REQ-AUD-2
#[test]
fn real_logs_receipt_passes_the_receipt_rule() {
    use rutent_contracts::core_internal::calls::{GeneralEntry, Log};
    use rutent_contracts::core_internal::{Entry, TimeSource, VerifiedEntry, VerifiedKind, When};
    use rutent_core_audit::log::{AuditLog, KeptInMemory, MemoryStore, Settings};
    use rutent_core_orch::snapshot::Clock as _;
    let context = rutent_conformance::role::SuiteContext::default();
    let settings = Settings::new(
        id("log-1"),
        context.deployment.clone(),
        operator().acts,
        operator().party,
    );
    let mut log =
        AuditLog::open(settings, MemoryStore::new(), KeptInMemory::new()).expect("opened");
    let at = rutent_core_orch::snapshot::SystemClock
        .now()
        .timestamp()
        .unwrap();
    let call = |held: u64| {
        GeneralEntry::try_from(Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: segments_support::core(),
            what: What::StuckCall {
                order: id(ORDER),
                part: id(PART),
                provider: id(origin_reserve()),
                basis: StuckBasis::TwiceAdvertised,
                figure_seconds: rutent_contracts::provider_role::SafeInteger::try_from(60u64)
                    .unwrap(),
                held_seconds: rutent_contracts::provider_role::SafeInteger::try_from(held).unwrap(),
            },
            when: When {
                at: at.clone(),
                source: TimeSource::CoreClock,
            },
            outcome: Outcome::Observed {},
        }))
        .unwrap()
    };
    let (first, second) = (call(121), call(122));
    let receipt = log.append(&first).expect("taken");
    assert!(rutent_core_orch::stuck::is_receipt_of(&receipt, &first));
    assert!(!rutent_core_orch::stuck::is_receipt_of(&receipt, &second));
}

/// The deposit is carried out and its provider answers it settled, but the log can't take its result; the part is
/// declared stuck over time. Its value may still be in motion, so nothing is decided for it: a resolution around a
/// move that may still deliver would pay twice (`part-waits-for-value-in-motion`). Run again, the part records the
/// deposit's result and completes, and then it is no stuck part to decide for. (The stalled move of the re-review's
/// sequence can't arise: no decision is taken while the deposit is in flight.)
// verifies: REQ-AUZ-4, INV-4, INV-8
#[test]
fn nothing_is_decided_while_a_parts_value_is_in_motion() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    let mut stuck = Stuck::new();
    follow(&core, &mut stuck).expect("followed at take-up");
    for _ in 0..3 {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::StatedResultOf(DEPOSIT), Fault::Unavailable));
    }
    assert!(try_run(&mut core, &mut world).is_err());
    let since = carried_since(&core, DEPOSIT);
    let mut raises = Raises::default();
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let mut policy = PermitsEveryStep::new(&core.log);
    let alice = staff("desk-a", "alice");
    let to = to_destination(&core, AMOUNT);
    assert_eq!(
        decide(&mut core, &mut stuck, &mut policy, &alice, &to, evidence).map(|_| ()),
        Err(ResolveError::ValueInMotion(id(DEPOSIT)))
    );
    assert_eq!(policy.asked, 0, "policy isn't asked");
    let ran = try_run(&mut core, &mut world).expect("the deposit's result recorded");
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::Settled { .. }),
        "{ran:?}"
    );
    assert_eq!(
        core.segments.order(&id(ORDER)).unwrap().parts[0].state,
        OrderState::Complete
    );
    assert_eq!(
        decide(&mut core, &mut stuck, &mut policy, &alice, &to, evidence).map(|_| ()),
        Err(ResolveError::NotStuck)
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The re-review's sequence: the withdrawal settles at its provider but the log can't take its result, and the part
/// is declared stuck holding 1 000 000 in flight. Run again, the withdrawal's settlement is recorded and its hold
/// released; the part is still stuck, its value now resting at the ledger, held there, on the operator's view in
/// full, and decidable in full.
// verifies: REQ-ORD-8, REQ-OPS-2, REQ-AUZ-4
#[test]
fn settlement_recorded_late_keeps_a_stuck_parts_value_held() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    let mut stuck = Stuck::new();
    follow(&core, &mut stuck).expect("followed at take-up");
    for _ in 0..3 {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::StatedResultOf(WITHDRAWAL), Fault::Unavailable));
    }
    assert!(try_run(&mut core, &mut world).is_err());
    let since = carried_since(&core, WITHDRAWAL);
    let mut raises = Raises::default();
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let ran = try_run(&mut core, &mut world).expect("the withdrawal's result recorded");
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::Settled { .. }),
        "{ran:?}"
    );
    assert!(core.segments.stuck(&id(ORDER), &id(PART)));
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::new(AMOUNT).unwrap(),
        "the value resting at the ledger is held"
    );
    assert_eq!(
        stuck.stuck_values(&core.exposures, &*core.clock)[0].amount,
        Amount::new(AMOUNT).unwrap()
    );
    let mut policy = PermitsEveryStep::new(&core.log);
    assert!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &staff("desk-a", "alice"),
            &back_to_origin(AMOUNT),
            evidence
        )
        .is_ok_and(|d| matches!(d.outcome, Answer::Permit {}))
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Reports, as `mover`, through `policy`, the known outcome of `decision`'s move, which ended unknown, naming
/// `evidence`.
#[allow(clippy::too_many_arguments)]
fn known_outcome(
    core: &mut Core,
    stuck: &mut Stuck,
    policy: &mut PermitsEveryStep,
    order: &str,
    decision: &rutent_contracts::core_internal::Decision,
    mover: &rutent_contracts::core_internal::Actor,
    outcome: Resolved,
    evidence: &Receipt,
) -> Result<Moved, ResolveError> {
    let (order, carries_out, actor) = (id(order), decided(decision), segments_support::core());
    let history = core.recorded();
    on_parts(core, |parts| {
        stuck.known_outcome(
            parts,
            policy,
            Moving {
                order: &order,
                carries_out: &carries_out,
                mover,
                core: &actor,
            },
            outcome,
            &Stated::for_tests(evidence.clone(), Some(outcome)),
            &history,
        )
    })
}

/// Confirms, as `confirmer`, through `policy`, naming `evidence`, the report `report` of `decision`'s move: its
/// outcome, its version and its evidence, as the confirmer read them.
#[allow(clippy::too_many_arguments)]
fn confirm_outcome(
    core: &mut Core,
    stuck: &mut Stuck,
    policy: &mut PermitsEveryStep,
    order: &str,
    decision: &rutent_contracts::core_internal::Decision,
    confirmer: &rutent_contracts::core_internal::Actor,
    report: (Resolved, u64, &Receipt),
    evidence: &Receipt,
) -> Result<Moved, ResolveError> {
    let (order, carries_out, actor) = (id(order), decided(decision), segments_support::core());
    let history = core.recorded();
    on_parts(core, |parts| {
        stuck.confirm_outcome(
            parts,
            policy,
            Confirming {
                order: &order,
                carries_out: &carries_out,
                confirmer,
                outcome: report.0,
                report: report.1,
                reported_with: report.2,
                evidence: &Stated::for_tests(evidence.clone(), None),
                core: &actor,
            },
            &history,
        )
    })
}

/// How many of the log's decisions are reports, and how many confirmations, of a move's outcome.
fn outcome_decisions(core: &Core) -> (usize, usize) {
    (
        count(core, |w| matches!(w, What::ReportOutcome { .. })),
        count(core, |w| matches!(w, What::ConfirmOutcome { .. })),
    )
}

/// The outcomes of the results the log holds for `effect`, in order.
fn results_of(core: &Core, effect: &Receipt) -> Vec<Outcome> {
    core.log
        .borrow()
        .verified()
        .iter()
        .filter(|v| matches!(&v.what, What::Result { effect: e } if e == effect))
        .map(|v| v.outcome)
        .collect()
}

/// A resolution whose outcome was unknown is recorded `unanswered`, and its known outcome comes later on two actors'
/// word, each decided by policy: its own mover, for its own order, reports it naming a statement about the part, and
/// settles nothing; an actor of another party and another login confirms it, citing the report and naming another
/// statement, by another maker; only then is the final result recorded, once. The log records the report and the
/// confirmation, each with its actor and its evidence. Done counts what moved, and the part resolves once all of it
/// moved. A move's outcome is reported once: a second report is refused. Nothing is carried out again.
// verifies: REQ-AUZ-4, REQ-ORD-1, INV-8
#[test]
fn unknown_move_takes_its_known_outcome_once_on_two_actors_word() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let (alice, bob, carol) = (
        staff("desk-a", "alice"),
        staff("desk-b", "bob"),
        staff("desk-c", "carol"),
    );
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut {
        effect,
        resolved: Resolved::Unknown,
        result: Some(_),
    }) = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob)
    else {
        panic!("unknown, recorded unanswered");
    };
    let (result, other) = results_after_the_resolution(&mut core);
    assert_eq!(results_of(&core, &effect), vec![Outcome::Unanswered {}]);
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &carol,
            Resolved::Done,
            &result
        ),
        Err(ResolveError::NotTheMover)
    );
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            "ord-9",
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Err(ResolveError::NoDecision)
    );
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Unknown,
            &result
        ),
        Err(ResolveError::OutcomeUnknown)
    );
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &other
        ),
        Err(ResolveError::NoDecision),
        "nothing to confirm before a report"
    );
    // A statement older than the move can't say what it came to.
    let older = segments_support::resolving::statements_about(&core, WITHDRAWAL)[0]
        .0
        .clone();
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &older
        ),
        Err(ResolveError::NoEvidence)
    );
    // The mover reports done, once: a second report is refused, and done alone settles nothing.
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Failed,
            &result
        ),
        Err(ResolveError::AlreadyReported),
        "a move's outcome is reported once"
    );
    assert_eq!(
        outcome_decisions(&core),
        (1, 0),
        "the report decided by policy"
    );
    assert!(
        stuck.is_stuck(&id(ORDER), &id(PART)),
        "the mover's done alone resolves nothing"
    );
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &alice,
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::OutcomeUnknown)
    );
    for (confirmer, refused) in [
        (bob.clone(), ResolveError::SameParty),
        (staff("desk-b", "bob-second-login"), ResolveError::SameParty),
        (staff("desk-c", "bob"), ResolveError::SameLogin),
    ] {
        assert_eq!(
            confirm_outcome(
                &mut core,
                &mut stuck,
                &mut policy,
                ORDER,
                &first,
                &confirmer,
                (Resolved::Done, 1, &result),
                &other
            ),
            Err(refused)
        );
    }
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &result
        ),
        Err(ResolveError::NoEvidence),
        "the confirmation rests on another statement than the report's"
    );
    assert!(matches!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &other
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            result: Some(_),
            ..
        })
    ));
    assert_eq!(
        results_of(&core, &effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    assert_eq!(outcome_decisions(&core), (1, 1));
    assert!(
        !stuck.is_stuck(&id(ORDER), &id(PART)),
        "a confirmed done resolves the part"
    );
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &other
        ),
        Err(ResolveError::NoDecision),
        "recorded once"
    );
    assert_eq!(moves.0.len(), 1, "nothing carried out again");
    assert_eq!(open_effects(&core), 0, "its effect has its final result");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A resolution of unknown outcome its mover reports failed is recorded so, and its part freed for a new decision,
/// only once another actor confirms it.
// verifies: REQ-AUZ-4, REQ-ORD-1
#[test]
fn confirmed_failure_frees_the_part_for_a_new_decision() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves::stating(&core, [Resolved::Unknown]);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let _ = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob);
    let (result, other) = results_after_the_resolution(&mut core);
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Failed,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert!(matches!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Failed, 1, &result),
            &other
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            result: Some(_),
            ..
        })
    ));
    let second = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("free for a new decision");
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &second,
            &bob
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    assert!(!stuck.is_stuck(&id(ORDER), &id(PART)));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The grading that refuses every settled segment's evidence, as `CMP-EVIDENCE` refusing it would.
struct RefusesEvidence;

impl rutent_core_orch::segments::Grading for RefusesEvidence {
    fn grade(
        &mut self,
        _settled: &rutent_core_orch::segments::ToGrade<'_>,
    ) -> rutent_core_orch::segments::Graded {
        rutent_core_orch::segments::Graded::Waits(rutent_core_orch::segments::Short::Refused(
            rutent_evidence::Refusal::NoEvidence,
        ))
    }
}

/// The withdrawal's provider answers it settled, and `CMP-EVIDENCE` refuses its evidence: the segment awaits
/// evidence (`AwaitsEvidence(Refused)`, `T-020-09`), carried out with no final outcome and its value held. Its stuck
/// clock runs: past twice its advertised time the part is declared stuck, at what it holds.
// verifies: REQ-ORD-29, REQ-ORD-28
#[test]
fn segment_awaiting_refused_evidence_is_declared_stuck_past_its_limit() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    let session = world.context().session;
    let ran = core
        .try_run_with(
            &world.catalogue,
            &mut world.fleet.platform,
            &mut NoProxy,
            &mut RefusesEvidence,
            &session,
        )
        .expect("the part runs");
    assert!(
        matches!(
            segments(&ran)[0].outcome,
            SegmentOutcome::AwaitsEvidence(rutent_core_orch::segments::Short::Refused(_))
        ),
        "the evidence is refused: {ran:?}"
    );
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    core.clock.set(since + 2 * DECLARED);
    assert_eq!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Running)
    );
    core.clock.set(since + 2 * DECLARED + 1);
    let Ok(Watch::Stuck(called)) = watch(&mut core, &mut stuck, &mut raises) else {
        panic!("stuck past its limit");
    };
    assert_eq!(called.segment.as_str(), WITHDRAWAL);
    assert_eq!(
        stuck.stuck_values(&core.exposures, &*core.clock)[0].amount,
        Amount::new(AMOUNT).unwrap()
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// How many `resolve_stuck` effects the log holds with no result.
fn open_effects(core: &Core) -> usize {
    let log = core.log.borrow();
    let receipts: Vec<_> = (0..log.entries.len())
        .filter(|&i| {
            matches!(&log.entries[i].0,
            rutent_contracts::core_internal::Entry::Verified(v) if is_resolve_stuck(&v.what))
        })
        .map(|i| log.receipt_at(i))
        .collect();
    receipts
        .iter()
        .filter(|r| {
            !log.verified()
                .iter()
                .any(|v| matches!(&v.what, What::Result { effect } if effect == *r))
        })
        .count()
}

/// The withdrawal settles at its provider but the log can't take its result; the part is declared stuck. Nothing is
/// decided while the withdrawal's value may be in motion. Run again, the withdrawal's settlement is recorded and its
/// value rests held at the ledger; then its whole value is returned to its origin, resolving the part, and the rest
/// hold goes with it: a resolved part holds nothing, so nothing of it counts against the ceilings for ever.
// verifies: REQ-ORD-8, REQ-AUZ-4
#[test]
fn resolved_part_takes_no_rest_hold_when_its_settlement_is_recorded_late() {
    let mut world = World::of(&[RESERVE]);
    let mut core = Core::over(&mut world);
    let mut stuck = Stuck::new();
    follow(&core, &mut stuck).expect("followed at take-up");
    for _ in 0..3 {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::StatedResultOf(WITHDRAWAL), Fault::Unavailable));
    }
    assert!(try_run(&mut core, &mut world).is_err());
    let since = carried_since(&core, WITHDRAWAL);
    let mut raises = Raises::default();
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let (mut policy, mut moves) = (PermitsEveryStep::new(&core.log), Moves::stating(&core, []));
    let alice = staff("desk-a", "alice");
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &alice,
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::ValueInMotion(id(WITHDRAWAL)))
    );
    let ran = try_run(&mut core, &mut world).expect("the withdrawal's result recorded");
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::Settled { .. }),
        "{ran:?}"
    );
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::new(AMOUNT).unwrap()
    );
    let decision = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &decision,
            &staff("desk-b", "bob")
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::zero(),
        "a resolved part holds nothing"
    );
    let _ = try_run(&mut core, &mut world);
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::zero()
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A confirmation names the report it confirms: its outcome, its version and its evidence. A confirmation naming
/// another outcome, another version or another evidence than the report's is refused and records nothing, so the
/// confirmer confirms exactly what it read. The report stands: the mover can't replace it. Only a confirmation of
/// the report records it.
// verifies: REQ-AUZ-4, ADR-0011
#[test]
fn confirmation_names_the_report_it_confirms() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let _ = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob);
    let (result, other) = results_after_the_resolution(&mut core);
    let entries = |core: &Core| core.log.borrow().entries.len();
    let refused = |core: &mut Core,
                   stuck: &mut Stuck,
                   policy: &mut PermitsEveryStep,
                   report: (Resolved, u64, &Receipt)| {
        let before = entries(core);
        let answer = confirm_outcome(core, stuck, policy, ORDER, &first, &alice, report, &other);
        assert_eq!(answer, Err(ResolveError::NotTheReport), "{report:?}");
        assert_eq!(entries(core), before, "nothing recorded for {report:?}");
        assert!(stuck.is_stuck(&id(ORDER), &id(PART)));
    };
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Failed,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    refused(
        &mut core,
        &mut stuck,
        &mut policy,
        (Resolved::Done, 1, &result),
    );
    refused(
        &mut core,
        &mut stuck,
        &mut policy,
        (Resolved::Failed, 2, &result),
    );
    refused(
        &mut core,
        &mut stuck,
        &mut policy,
        (Resolved::Failed, 1, &other),
    );
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Err(ResolveError::AlreadyReported),
        "the mover can't replace its report after the confirmer read it"
    );
    assert!(matches!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Failed, 1, &result),
            &other
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            result: Some(_),
            ..
        })
    ));
    assert_eq!(outcome_decisions(&core), (1, 1));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// With policy's side of reporting and confirming as it stands, unbuilt (`T-021-06`), a mover's report of a
/// resolution's unknown outcome is not known: nothing is pending, nothing settles, and the part stays held. Core
/// fails closed.
// verifies: REQ-AUZ-4, REQ-AUZ-5
#[test]
fn outcome_report_under_policys_unbuilt_rules_settles_nothing() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let _ = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob);
    let (result, other) = results_after_the_resolution(&mut core);
    let mut unbuilt = Unbuilt::new(PolicyPath(Rc::clone(&core.log)));
    unbuilt.reopen();
    let (order, carries_out, actor) = (id(ORDER), decided(&first), segments_support::core());
    let history = core.recorded();
    let reported = on_parts(&mut core, |parts| {
        stuck.known_outcome(
            parts,
            &mut unbuilt,
            Moving {
                order: &order,
                carries_out: &carries_out,
                mover: &bob,
                core: &actor,
            },
            Resolved::Done,
            &Stated::for_tests(result.clone(), Some(Resolved::Done)),
            &history,
        )
    });
    assert!(
        matches!(reported, Ok(Moved::NotPermitted(Answer::NotKnown { .. }))),
        "{reported:?}"
    );
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &other
        ),
        Err(ResolveError::NoDecision),
        "nothing pending to confirm"
    );
    assert!(stuck.is_stuck(&id(ORDER), &id(PART)));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Reports, as `reporter`, through `policy`, the outcome of the current order's `segment`'s move, unknown until now,
/// naming `evidence`.
fn report_segment(
    core: &mut Core,
    stuck: &mut Stuck,
    policy: &mut PermitsEveryStep,
    segment: &str,
    reporter: &rutent_contracts::core_internal::Actor,
    outcome: Resolved,
    evidence: &Receipt,
) -> Result<Moved, ResolveError> {
    let (order, part, segment) = (id(ORDER), id(PART), id(segment));
    let history = core.recorded();
    on_parts(core, |parts| {
        stuck.report_segment_outcome(
            parts,
            policy,
            Reporting {
                order: &order,
                part: &part,
                segment: &segment,
                reporter,
            },
            outcome,
            &Stated::for_tests(evidence.clone(), Some(outcome)),
            &history,
        )
    })
}

/// Confirms, as `confirmer`, through `policy`, naming `evidence`, the report of `segment`'s move, its outcome and
/// evidence as the confirmer read them.
#[allow(clippy::too_many_arguments)]
fn confirm_segment(
    core: &mut Core,
    modules: &mut dyn rutent_core_orch::segments::Modules,
    stuck: &mut Stuck,
    policy: &mut PermitsEveryStep,
    segment: &str,
    confirmer: &rutent_contracts::core_internal::Actor,
    report: (Resolved, &Receipt),
    evidence: &Receipt,
) -> Result<Moved, ResolveError> {
    let (order, part, segment, actor) =
        (id(ORDER), id(PART), id(segment), segments_support::core());
    let history = core.recorded();
    on_parts(core, |parts| {
        stuck.confirm_segment_outcome(
            parts,
            policy,
            modules,
            ConfirmingSegment {
                order: &order,
                part: &part,
                segment: &segment,
                confirmer,
                outcome: report.0,
                report: 1,
                reported_with: report.1,
                evidence: &Stated::for_tests(evidence.clone(), None),
                core: &actor,
            },
            &history,
        )
    })
}

/// A confirmed failure whose `failed` result the log can't take ends the segment on the platform first, so the log
/// attributes the result knowing it ran there; the confirmation tried again ends nothing a second time.
// verifies: REQ-ORD-1, REQ-AUZ-4, INV-4
#[test]
fn confirmation_tried_again_after_a_lost_result_ends_the_segment_once() {
    let mut world = World::two_parties();
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    follow(&core, &mut stuck).expect("its ends are Core's");
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let unknown = core
        .segments
        .unknown_move(&id(ORDER), &id(WITHDRAWAL))
        .expect("the withdrawal's move is of unknown outcome");
    let transaction = unknown.transaction.as_str().to_owned();
    let mut policy = PermitsEveryStep::new(&core.log);
    let alice = staff("desk-a", "alice");
    let (reported, confirmed) = results_after_the_move(&mut core, Some(WITHDRAWAL), &transaction);
    assert_eq!(
        report_segment(
            &mut core,
            &mut stuck,
            &mut policy,
            WITHDRAWAL,
            &unknown.mover,
            Resolved::Failed,
            &reported
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let held = |world: &World| {
        world
            .fleet
            .platform
            .lifecycle()
            .segment(&transaction)
            .is_some()
    };
    assert!(held(&world), "unknown, it is in flight");
    let records = |core: &Core| {
        count(core, |w| {
            format!("{w:?}").contains(&format!(
                "SegmentRecord {{ transaction: {:?}",
                id(&transaction)
            ))
        })
    };
    // The `failed` result is the segment's second: the log can't take it, however often it is tried.
    core.log.borrow_mut().faults.extend(std::iter::repeat_n(
        (On::LaterResult, Fault::Unavailable),
        rutent_core_orch::stuck::APPEND_TRIES,
    ));
    let confirm =
        |world: &mut World, core: &mut Core, stuck: &mut Stuck, policy: &mut PermitsEveryStep| {
            confirm_segment(
                core,
                &mut world.fleet.platform,
                stuck,
                policy,
                WITHDRAWAL,
                &alice,
                (Resolved::Failed, &reported),
                &confirmed,
            )
        };
    assert!(matches!(
        confirm(&mut world, &mut core, &mut stuck, &mut policy),
        Err(ResolveError::Append(_))
    ));
    assert!(!held(&world), "ended before its result");
    assert_eq!(records(&core), 1);
    assert!(matches!(
        confirm(&mut world, &mut core, &mut stuck, &mut policy),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            ..
        })
    ));
    assert!(!held(&world));
    assert_eq!(records(&core), 1, "ended once");
    assert_eq!(
        results_of(&core, &unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Failed {}]
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// `AC-6`: a silent `move_value` on a stuck part. The withdrawal's outcome is unknown, so its result is `unanswered`
/// and the part, declared stuck over time, is decided nothing while its value may still move. Its mover, and only
/// its mover, reports it failed, naming one provider's result about the segment's transaction made after the move;
/// another actor, of another party and login, confirms it on another provider's result. Each is decided by policy,
/// and a report settles nothing alone. Once confirmed, the segments record the move's final result, `failed`, and
/// the segment's `segment_failed`; the segment is no longer in motion, its value still held, and the part is decided
/// and resolved, ending where its resolution sent it. A second report is refused. A move reported done is taken only
/// through grading (`T-020-20`'s `stuck_correction.rs`).
// verifies: REQ-AUZ-4, REQ-ORD-1, REQ-ORD-2, INV-4
#[test]
fn silent_move_on_a_stuck_part_settles_on_two_actors_word_and_frees_the_part() {
    let mut world = World::two_parties();
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    follow(&core, &mut stuck).expect("its ends are Core's");
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let unknown = core
        .segments
        .unknown_move(&id(ORDER), &id(WITHDRAWAL))
        .expect("the withdrawal's move is of unknown outcome");
    assert_eq!(
        results_of(&core, &unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    let mut policy = PermitsEveryStep::new(&core.log);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let in_motion = |core: &mut Core, stuck: &mut Stuck, policy: &mut PermitsEveryStep| {
        decide(
            core,
            stuck,
            policy,
            &alice,
            &back_to_origin(AMOUNT),
            evidence,
        )
        .map(|_| ())
    };
    assert_eq!(
        in_motion(&mut core, &mut stuck, &mut policy),
        Err(ResolveError::ValueInMotion(id(WITHDRAWAL)))
    );
    let (reported, confirmed) =
        results_after_the_move(&mut core, Some(WITHDRAWAL), unknown.transaction.as_str());
    let mover = unknown.mover.clone();
    let report = |core: &mut Core,
                  stuck: &mut Stuck,
                  policy: &mut PermitsEveryStep,
                  who: &rutent_contracts::core_internal::Actor,
                  outcome: Resolved| {
        report_segment(core, stuck, policy, WITHDRAWAL, who, outcome, &reported)
    };
    assert_eq!(
        report(&mut core, &mut stuck, &mut policy, &alice, Resolved::Failed),
        Err(ResolveError::NotTheMover),
        "only its mover reports it"
    );
    assert_eq!(
        report(&mut core, &mut stuck, &mut policy, &mover, Resolved::Failed),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert_eq!(
        report(&mut core, &mut stuck, &mut policy, &mover, Resolved::Failed),
        Err(ResolveError::AlreadyReported)
    );
    assert_eq!(
        in_motion(&mut core, &mut stuck, &mut policy),
        Err(ResolveError::ValueInMotion(id(WITHDRAWAL))),
        "a report alone settles nothing"
    );
    assert_eq!(
        confirm_segment(
            &mut core,
            &mut world.fleet.platform,
            &mut stuck,
            &mut policy,
            WITHDRAWAL,
            &mover,
            (Resolved::Failed, &reported),
            &confirmed
        ),
        Err(ResolveError::SameParty)
    );
    assert_eq!(
        confirm_segment(
            &mut core,
            &mut world.fleet.platform,
            &mut stuck,
            &mut policy,
            WITHDRAWAL,
            &alice,
            (Resolved::Failed, &reported),
            &reported
        ),
        Err(ResolveError::NoEvidence),
        "the confirmation rests on its own statement"
    );
    assert!(matches!(
        confirm_segment(
            &mut core,
            &mut world.fleet.platform,
            &mut stuck,
            &mut policy,
            WITHDRAWAL,
            &alice,
            (Resolved::Failed, &reported),
            &confirmed
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            result: Some(_),
            ..
        })
    ));
    assert_eq!(
        results_of(&core, &unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Failed {}]
    );
    assert_eq!(outcome_decisions(&core), (1, 1));
    assert!(!core.segments.handed_over(&id(ORDER), &id(WITHDRAWAL)));
    assert_eq!(
        core.exposures.in_flight(&id(origin_reserve()), &cop_unit()),
        Amount::new(AMOUNT).unwrap(),
        "its value stays held, for the part's resolution"
    );
    let decision = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("decided once nothing of the part is in motion");
    let mut moves = Moves::stating(&core, []);
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &decision,
            &bob
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    let followed = core.segments.order(&id(ORDER)).expect("followed");
    assert_eq!(followed.parts[0].state, OrderState::EndedWithoutCompleting);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::AlreadyStuck)
    ));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// The commitment of the stated entry `receipt` names: the digest a decision's evidence names the statement by.
fn commitment_of(core: &Core, receipt: &Receipt) -> rutent_contracts::module_interface::Digest {
    let at = usize::try_from(u64::from(receipt.index)).expect("a place");
    match &core.log.borrow().entries[at].0 {
        rutent_contracts::core_internal::Entry::Stated(s) => s.commitment.clone(),
        other => panic!("a statement: {other:?}"),
    }
}

/// The transaction the log's first stuck decision named for its resolution.
fn decided_transaction(core: &Core) -> Id {
    core.log
        .borrow()
        .verified()
        .iter()
        .find_map(|v| match &v.what {
            What::StuckDecide { request, .. } => Some(request.transaction.clone()),
            _ => None,
        })
        .expect("a stuck decision")
}

/// Two results about the transaction the current order's stuck decision named, by two providers, made and appended
/// now: [`origin_reserve()`]'s, then [`second_reserve()`]'s. A resolution's outcome is reported and confirmed on them
/// (`outcome-confirmation-cites-verified-evidence`).
fn results_after_the_resolution(core: &mut Core) -> (Receipt, Receipt) {
    let transaction = decided_transaction(core);
    results_after_the_move(core, None, transaction.as_str())
}

/// The order's first permitted authorisation, as the log holds it, given anew: under `authorisation`, for `parts`
/// (none: the whole order), by `given_by`, delivering to `account` at the order's destination and drawing from
/// `origin_account` at its origin.
fn authorised_anew(
    core: &Core,
    authorisation: &str,
    parts: Option<Vec<Id>>,
    given_by: rutent_contracts::core_internal::Actor,
    account: &str,
    origin_account: &str,
) -> rutent_contracts::core_internal::Entry {
    let mut first = recorded(core)
        .into_iter()
        .find_map(|e| match e {
            rutent_contracts::core_internal::Entry::Verified(v)
                if matches!(v.what, What::Authorise { .. })
                    && matches!(v.outcome, Outcome::Permitted {}) =>
            {
                Some(v)
            }
            _ => None,
        })
        .expect("the order's authorisation");
    if let What::Authorise {
        authorisation: a, ..
    } = &mut first.what
    {
        a.authorisation = id(authorisation);
        a.parts = parts;
        a.destination.account = id(account);
        a.origin_account = Some(id(origin_account));
        a.given_by = given_by.clone();
    }
    first.who = given_by;
    rutent_contracts::core_internal::Entry::Verified(first)
}

/// `T-021-04`'s per-part authorisations: a split order whose first part's destination changes, the customer
/// authorising `p1` alone to another account. Following the order again takes `p1`'s new ends, as the log reads the
/// authorisation in force for it, and keeps `p2`'s. A difference no later authorisation of the customer's explains is
/// still refused and changes nothing: the first authorisation read otherwise. A later one by anyone else, or by the
/// customer's own party in another role, is in force for no part, as the engine reads it, and changes nothing either.
/// Where a later one of the customer's differs only in its origin account, its origin rules, as the log's rule takes
/// it for the part's origin (`delivery-goes-to-the-parts-ends`).
// verifies: REQ-AUZ-4, REQ-AUZ-3
#[test]
fn a_parts_new_destination_replaces_its_ends_and_keeps_the_others() {
    let mut world = World::of(&[RESERVE]);
    let core = Core::split(&mut world);
    let mut stuck = Stuck::new();
    follow(&core, &mut stuck).expect("its ends are Core's");
    let (order, p1, p2) = (id(ORDER), id(PART), id(SECOND_PART));
    let at = |account: &str| Destination {
        account: id(account),
        ..destination(&core)
    };
    let origin_at = |account: &str| Destination {
        account: id(account),
        ..origin()
    };
    let first = (destination(&core), Some(origin()));
    assert_eq!(stuck.ends_of(&order, &p1), Some(first.clone()));
    assert_eq!(stuck.ends_of(&order, &p2), Some(first.clone()));

    // Someone else's, and the customer's party in another role: in force for no part.
    let customers_party_as_operator = rutent_contracts::core_internal::Actor {
        role: rutent_contracts::core_internal::Role::Operator,
        ..rutent_scenarios::kit::customer()
    };
    for given_by in [staff("desk-a", "alice"), customers_party_as_operator] {
        let mut others = recorded(&core);
        others.push(authorised_anew(
            &core,
            "auth-p1-by-another",
            Some(vec![p1.clone()]),
            given_by,
            "acct-of-a-friend",
            "acct-1",
        ));
        stuck
            .follow(&core.segments, &others, &order)
            .expect("another's authorisation sets nothing");
        assert_eq!(stuck.ends_of(&order, &p1), Some(first.clone()));
    }

    // The first authorisation read otherwise, with no later one of the customer's: refused, nothing changed.
    let tampered: Vec<_> = recorded(&core)
        .into_iter()
        .map(|e| match e {
            rutent_contracts::core_internal::Entry::Verified(mut v)
                if matches!(v.what, What::Authorise { .. }) =>
            {
                if let What::Authorise { authorisation, .. } = &mut v.what {
                    authorisation.destination.account = id("acct-of-a-friend");
                }
                rutent_contracts::core_internal::Entry::Verified(v)
            }
            other => other,
        })
        .collect();
    assert_eq!(
        stuck.follow(&core.segments, &tampered, &order),
        Err(StuckError::NotItsAuthorisation)
    );
    assert_eq!(stuck.ends_of(&order, &p1), Some(first.clone()));

    // The customer's new destination for p1, appended to the log: p1 takes it, p2 keeps its own.
    authorise_in_the_log(
        &core,
        authorised_anew(
            &core,
            "auth-p1-new",
            Some(vec![p1.clone()]),
            rutent_scenarios::kit::customer(),
            "acct-new",
            "acct-1",
        ),
    );
    follow(&core, &mut stuck).expect("a part's new destination replaces its ends");
    assert_eq!(
        stuck.ends_of(&order, &p1),
        Some((at("acct-new"), Some(origin())))
    );
    assert_eq!(stuck.ends_of(&order, &p2), Some(first.clone()));
    follow(&core, &mut stuck).expect("following again with the same is nothing");
    assert_eq!(
        stuck.ends_of(&order, &p1),
        Some((at("acct-new"), Some(origin())))
    );

    // The customer's, differing only in its origin account: the log's rule takes it for p2's origin.
    authorise_in_the_log(
        &core,
        authorised_anew(
            &core,
            "auth-p2-origin",
            Some(vec![p2.clone()]),
            rutent_scenarios::kit::customer(),
            destination(&core).account.as_str(),
            "acct-9",
        ),
    );
    follow(&core, &mut stuck).expect("the customer's origin account rules");
    assert_eq!(
        stuck.ends_of(&order, &p2),
        Some((destination(&core), Some(origin_at("acct-9"))))
    );
    assert_eq!(
        stuck.ends_of(&order, &p1),
        Some((at("acct-new"), Some(origin())))
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A decision made before its part's terms were replaced is carried out no more: the part's destination changes after
/// the decision to deliver there, the customer authorising the part alone to another account, and following the order
/// again takes the new ends. Moving the old decision is refused before policy is asked, with no effect recorded and
/// nothing moved: it would deliver where the authorisation in force no longer names (`REQ-AUZ-3`, `THR-77`). A
/// decision to the part's origin, which the new authorisation leaves as it was, still moves.
// verifies: REQ-AUZ-4, REQ-AUZ-3
#[test]
fn decision_made_before_its_parts_ends_were_replaced_moves_nothing() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves::stating(&core, []);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let delivery = to_destination(&core, AMOUNT);
    let to_the_old_destination = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &delivery,
        evidence,
    )
    .expect("decided while the destination stood");
    replace_the_parts_destination(&mut core, &mut stuck);
    let asked = policy.asked;
    assert_eq!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &to_the_old_destination,
            &bob
        ),
        Err(ResolveError::ElsewhereThanItsEnds)
    );
    assert_eq!(policy.asked, asked, "policy isn't asked");
    assert!(moves.0.is_empty(), "nothing moves");
    assert_eq!(count(&core, is_resolve_stuck), 0, "no effect is recorded");
    let to_its_origin = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("its origin stands");
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &to_its_origin,
            &bob
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Appends `entry`, a permitted `authorise`, to the kit's log on policy's handle, as the engine records it.
fn authorise_in_the_log(core: &Core, entry: rutent_contracts::core_internal::Entry) {
    use rutent_contracts::core_internal::calls::{DecisionEntry, PolicyLog};
    let rutent_contracts::core_internal::Entry::Verified(entry) = entry else {
        panic!("an authorisation is a verified entry");
    };
    PolicyPath(Rc::clone(&core.log))
        .append_decision(&DecisionEntry::try_from(entry).expect("a decision"))
        .expect("the log takes the customer's authorisation");
}

/// The customer authorises the kit's part alone to another account, recorded in the log, and Core follows the order
/// again, taking the part's new ends.
fn replace_the_parts_destination(core: &mut Core, stuck: &mut Stuck) {
    authorise_in_the_log(
        core,
        authorised_anew(
            core,
            "auth-p1-new",
            Some(vec![id(PART)]),
            rutent_scenarios::kit::customer(),
            "acct-new",
            "acct-1",
        ),
    );
    follow(core, stuck).expect("the part's new destination replaces its ends");
}

/// The reviewer's sequence (`T-020-11b`, U1): a decision to deliver to the part's destination; its move stalls, the
/// log unable to take its effect; the customer then gives the part another destination, which the log records and
/// Core follows. Taken on again by its mover, the stalled move reads the part's ends again before its effect is
/// appended: it would deliver where the authorisation in force no longer names, so it is dropped, with no effect
/// recorded and nothing moved, and its decision spent. A decision to the part's origin still moves.
// verifies: REQ-AUZ-4, REQ-AUZ-3, INV-4
#[test]
fn stalled_move_taken_on_after_its_parts_ends_were_replaced_moves_nothing() {
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves::stating(&core, []);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let delivery = to_destination(&core, AMOUNT);
    let decision = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &delivery,
        evidence,
    )
    .expect("decided while the destination stood");
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        core.log
            .borrow_mut()
            .faults
            .push_back((On::Effect, Fault::Unavailable));
    }
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &decision,
            &bob
        ),
        Err(ResolveError::Append(_))
    ));
    replace_the_parts_destination(&mut core, &mut stuck);
    assert_eq!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &decision,
            &bob
        ),
        Err(ResolveError::ElsewhereThanItsEnds)
    );
    assert!(moves.0.is_empty(), "nothing moves");
    assert_eq!(count(&core, is_resolve_stuck), 0, "no effect is recorded");
    assert_eq!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &decision,
            &bob
        ),
        Err(ResolveError::NoDecision),
        "its decision is spent"
    );
    let to_its_origin = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .expect("the part is free for a new decision");
    assert!(matches!(
        moves_once(
            &mut core,
            &mut stuck,
            &mut policy,
            &mut moves,
            &to_its_origin,
            &bob
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

// A silent move's report that is wrong, and its done taken (`T-020-20`) ---------------------------------------------

/// A grading that settles nothing yet: the evidence is short.
struct Waits;

impl Grading for Waits {
    fn grade(&mut self, _settled: &ToGrade<'_>) -> Graded {
        Graded::Waits(Short::Unreadable)
    }
}

/// The outcome a settled withdrawal of the reserve states, from a run that settles.
fn settled_withdrawal_outcome() -> serde_json::Value {
    let mut world = World::two_parties();
    let mut core = Core::over(&mut world);
    let _ = core.run(&mut world);
    core.store
        .kept
        .borrow()
        .iter()
        .filter_map(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
        .find(|v| {
            v["statement"]["kind"] == "withdrawal"
                && v["statement"]["outcome"]["status"] == "succeeded"
        })
        .expect("a settled withdrawal")["statement"]["outcome"]
        .clone()
}

/// The reserve's answer to the move, stated again now with `outcome` in place of its own where one is given, signed
/// with its statements key: its later word on the move.
fn later_word(core: &Core, transaction: &Id, outcome: Option<serde_json::Value>) -> Vec<u8> {
    later_word_of(core, origin_reserve(), transaction, outcome)
}

/// [`later_word`], `maker`'s: the provider of the segment run under `transaction`.
fn later_word_of(
    core: &Core,
    maker: &str,
    transaction: &Id,
    outcome: Option<serde_json::Value>,
) -> Vec<u8> {
    let mut answer = core
        .store
        .kept
        .borrow()
        .iter()
        .filter_map(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
        .rev()
        .find(|v| {
            v["statement"]["transaction"] == transaction.as_str()
                && v["shape"] == rutent_contracts::provider_role::RESULT_SHAPE
                && v["maker"] == maker
        })
        .expect("the reserve's answer is kept");
    if let Some(outcome) = outcome {
        answer["statement"]["outcome"] = outcome;
    }
    answer["made_at"] = core.clock.now().timestamp().unwrap().as_str().into();
    rutent_conformance::signing::sign_value(&mut answer, &statements_key_of(maker));
    serde_json::to_vec(&answer).unwrap()
}

/// A part declared stuck over time on a withdrawal whose outcome is unknown (`AC-6`), its decider `alice` and its
/// mover Core's own caller.
struct Silent {
    world: World,
    core: Core,
    stuck: Stuck,
    policy: PermitsEveryStep,
    unknown: rutent_core_orch::segments::UnknownMove,
    /// The segment whose move is of unknown outcome.
    segment: &'static str,
    /// Its provider, which makes its later word.
    maker: &'static str,
}

fn silent_withdrawal() -> Silent {
    silent_withdrawal_in(World::two_parties())
}

/// [`silent_withdrawal`] at one reserve, which runs the whole route, with [`OTHER_RESERVE`] installed beside it,
/// running nothing of the order: a provider outside it (`T-020-40`).
fn silent_withdrawal_at_one_reserve() -> Silent {
    silent_withdrawal_in(World::of(&[RESERVE, OTHER_RESERVE]))
}

fn silent_withdrawal_in(mut world: World) -> Silent {
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let since = carried_since(&core, WITHDRAWAL);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    follow(&core, &mut stuck).expect("its ends are Core's");
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let unknown = core
        .segments
        .unknown_move(&id(ORDER), &id(WITHDRAWAL))
        .expect("the withdrawal's move is of unknown outcome");
    let policy = PermitsEveryStep::new(&core.log);
    Silent {
        world,
        core,
        stuck,
        policy,
        unknown,
        segment: WITHDRAWAL,
        maker: origin_reserve(),
    }
}

/// A part declared stuck over time on its final deposit, whose outcome is unknown (`AC-6`), the withdrawal before it
/// settled.
fn silent_deposit_in(mut world: World) -> Silent {
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(last_reserve(), "deposit", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let since = carried_since(&core, DEPOSIT);
    let (mut stuck, mut raises) = (Stuck::new(), Raises::default());
    follow(&core, &mut stuck).expect("its ends are Core's");
    core.clock.set(since + 2 * DECLARED + 1);
    assert!(matches!(
        watch(&mut core, &mut stuck, &mut raises),
        Ok(Watch::Stuck(_))
    ));
    let unknown = core
        .segments
        .unknown_move(&id(ORDER), &id(DEPOSIT))
        .expect("the deposit's move is of unknown outcome");
    let policy = PermitsEveryStep::new(&core.log);
    Silent {
        world,
        core,
        stuck,
        policy,
        unknown,
        segment: DEPOSIT,
        maker: last_reserve(),
    }
}

impl Silent {
    fn mover(&self) -> rutent_contracts::core_internal::Actor {
        self.unknown.mover.clone()
    }

    /// The reserve's later word on the move, taken as the segments take it.
    fn word(&mut self, outcome: Option<serde_json::Value>) -> Stated {
        let bytes = later_word_of(&self.core, self.maker, &self.unknown.transaction, outcome);
        let late = self
            .core
            .late_statement(&mut self.world, self.segment, &bytes)
            .expect("taken");
        Stated::from(&late)
    }

    /// Another provider's statement about the segment's transaction: it states nothing of the move.
    fn others(&mut self) -> Stated {
        let (_, other) = results_after_the_move(
            &mut self.core,
            Some(self.segment),
            self.unknown.transaction.as_str(),
        );
        Stated::for_tests(other, None)
    }

    fn report(&mut self, outcome: Resolved, evidence: &Stated) -> Result<Moved, ResolveError> {
        let who = self.mover();
        let (order, part, segment) = (id(ORDER), id(PART), id(self.segment));
        let (stuck, policy) = (&mut self.stuck, &mut self.policy);
        let history = self.core.recorded();
        on_parts(&mut self.core, |parts| {
            stuck.report_segment_outcome(
                parts,
                policy,
                Reporting {
                    order: &order,
                    part: &part,
                    segment: &segment,
                    reporter: &who,
                },
                outcome,
                evidence,
                &history,
            )
        })
    }

    fn decline(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
        report: (Resolved, u64, &Stated),
        evidence: &Stated,
    ) -> Result<Moved, ResolveError> {
        let (order, part, segment) = (id(ORDER), id(PART), id(self.segment));
        let (stuck, policy) = (&mut self.stuck, &mut self.policy);
        let history = self.core.recorded();
        on_parts(&mut self.core, |parts| {
            stuck.decline_segment_outcome(
                parts,
                policy,
                DecliningSegment {
                    order: &order,
                    part: &part,
                    segment: &segment,
                    decliner: who,
                    outcome: report.0,
                    report: report.1,
                    reported_with: report.2.receipt(),
                    evidence,
                },
                &history,
            )
        })
    }

    fn confirm_failed(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
        report: (Resolved, u64, &Stated),
        evidence: &Stated,
    ) -> Result<Moved, ResolveError> {
        let (order, part, segment, actor) = (
            id(ORDER),
            id(PART),
            id(self.segment),
            segments_support::core(),
        );
        let (stuck, policy) = (&mut self.stuck, &mut self.policy);
        let history = self.core.recorded();
        let modules = &mut self.world.fleet.platform;
        on_parts(&mut self.core, |parts| {
            stuck.confirm_segment_outcome(
                parts,
                policy,
                modules,
                ConfirmingSegment {
                    order: &order,
                    part: &part,
                    segment: &segment,
                    confirmer: who,
                    outcome: report.0,
                    report: report.1,
                    reported_with: report.2.receipt(),
                    evidence,
                    core: &actor,
                },
                &history,
            )
        })
    }

    /// Confirms the report done, graded by `grading` over the world's platform.
    fn confirm_done(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
        report: (Resolved, u64, &Stated),
        evidence: &Stated,
        grading: &mut dyn Grading,
    ) -> Result<Moved, ResolveError> {
        let (order, part, segment, actor) = (
            id(ORDER),
            id(PART),
            id(self.segment),
            segments_support::core(),
        );
        let (stuck, policy) = (&mut self.stuck, &mut self.policy);
        let history = self.core.recorded();
        on_settling(
            &mut self.core,
            &self.world.catalogue,
            &mut self.world.fleet.platform,
            grading,
            |parts, settling| {
                stuck.confirm_segment_done(
                    parts,
                    policy,
                    ConfirmingSegment {
                        order: &order,
                        part: &part,
                        segment: &segment,
                        confirmer: who,
                        outcome: report.0,
                        report: report.1,
                        reported_with: report.2.receipt(),
                        evidence,
                        core: &actor,
                    },
                    settling,
                    &history,
                )
            },
        )
    }

    fn decisions(&self) -> (usize, usize, usize) {
        (
            count(&self.core, |w| matches!(w, What::ReportOutcome { .. })),
            count(&self.core, |w| matches!(w, What::ConfirmOutcome { .. })),
            count(&self.core, |w| matches!(w, What::DeclineOutcome { .. })),
        )
    }

    /// The part can't be decided while the move may still move.
    fn held(&mut self) {
        let alice = staff("desk-a", "alice");
        assert_eq!(
            decide(
                &mut self.core,
                &mut self.stuck,
                &mut self.policy,
                &alice,
                &back_to_origin(AMOUNT),
                evidence
            )
            .map(|_| ()),
            Err(ResolveError::ValueInMotion(id(self.segment)))
        );
    }

    fn admitted(&self) {
        self.core
            .admitted(&self.world.catalogue)
            .expect("the log admits every entry");
    }
}

/// A silent move's report that is wrong is declined by another party and login than its reporter's, through policy,
/// naming its own evidence, and a new report takes its place, one version beyond; the declined one is never confirmed
/// and is not made again, and the part stays held throughout: the decline settles nothing and frees nothing.
// verifies: REQ-AUZ-4, INV-2
#[test]
fn declined_report_of_a_silent_move_is_followed_by_a_new_one_that_stands_until_it_is_confirmed() {
    let mut m = silent_withdrawal();
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let (first, second) = (
        Stated::for_tests(
            results_after_the_move(
                &mut m.core,
                Some(WITHDRAWAL),
                m.unknown.transaction.as_str(),
            )
            .0,
            Some(Resolved::Failed),
        ),
        Stated::for_tests(
            results_after_the_move(
                &mut m.core,
                Some(WITHDRAWAL),
                m.unknown.transaction.as_str(),
            )
            .0,
            Some(Resolved::Failed),
        ),
    );
    let (others, more) = (m.others(), m.others());
    assert_eq!(
        m.report(Resolved::Failed, &first),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert_eq!(
        m.report(Resolved::Failed, &second),
        Err(ResolveError::AlreadyReported),
        "with no decline between"
    );
    // The reporter's own party cannot withdraw it; nor can it be declined on its own evidence.
    let mover = m.mover();
    assert_eq!(
        m.decline(&mover, (Resolved::Failed, 1, &first), &others),
        Err(ResolveError::SameParty)
    );
    assert_eq!(
        m.decline(&alice, (Resolved::Failed, 1, &first), &first),
        Err(ResolveError::NoEvidence)
    );
    assert_eq!(
        m.decline(&alice, (Resolved::Failed, 1, &first), &others),
        Ok(Moved::Declined { report: 1 })
    );
    m.held();
    assert_eq!(
        m.decline(&alice, (Resolved::Failed, 1, &first), &more),
        Err(ResolveError::ReportDeclined),
        "a declined report is declined once"
    );
    assert_eq!(
        m.confirm_failed(&bob, (Resolved::Failed, 1, &first), &more),
        Err(ResolveError::ReportDeclined)
    );
    assert_eq!(
        m.report(Resolved::Failed, &first),
        Err(ResolveError::ReportDeclined),
        "the declined report is not made again"
    );
    assert_eq!(
        m.report(Resolved::Failed, &second),
        Ok(Moved::AwaitsConfirmation { report: 2 })
    );
    assert_eq!(
        m.confirm_failed(&bob, (Resolved::Failed, 1, &first), &more),
        Err(ResolveError::ReportDeclined)
    );
    m.held();
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    assert!(matches!(
        m.confirm_failed(&bob, (Resolved::Failed, 2, &second), &more),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            ..
        })
    ));
    assert_eq!(m.decisions(), (2, 1, 1));
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Failed {}]
    );
    m.admitted();
}

/// The evidence a silent move's report names states the outcome reported: the reserve's later word, which Core took
/// as the segments take a result, states settled, failed or that it can't tell, and a report of another outcome, or
/// on another maker's statement, is refused with policy asked nothing.
// verifies: REQ-ORD-1, REQ-AUZ-4
#[test]
fn silent_move_reported_on_evidence_stating_another_outcome_is_refused() {
    let mut m = silent_withdrawal();
    let cannot_tell = m.word(None);
    assert_eq!(cannot_tell.outcome(), Some(Resolved::Unknown));
    m.core.clock.advance(1);
    let settled = m.word(Some(settled_withdrawal_outcome()));
    assert_eq!(settled.outcome(), Some(Resolved::Done));
    let others = m.others();
    let asked = m.policy.asked;
    for (outcome, evidence) in [
        (Resolved::Failed, &cannot_tell),
        (Resolved::Done, &cannot_tell),
        (Resolved::Failed, &settled),
        (Resolved::Done, &others),
    ] {
        assert_eq!(
            m.report(outcome, evidence),
            Err(ResolveError::EvidenceStatesAnother),
            "{outcome:?} on {evidence:?}"
        );
    }
    assert_eq!(m.policy.asked, asked);
    assert_eq!(m.decisions(), (0, 0, 0));
    // A confirmation's evidence of the move's own provider that states another outcome is refused too.
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let bob = staff("desk-b", "bob");
    assert_eq!(
        m.confirm_done(
            &bob,
            (Resolved::Done, 1, &settled),
            &cannot_tell,
            &mut Recorded
        ),
        Err(ResolveError::EvidenceStatesAnother)
    );
    m.admitted();
}

/// `REQ-ORD-1`, `REQ-ORD-33`: a segment's move confirmed done is graded through `CMP-EVIDENCE` as any settlement is,
/// and only then do the segments record its final result and the segment's input: the report names the reserve's
/// later word, which Core took and judged settled; another party confirms on another maker's statement; the grading
/// settles it; then `done` follows the `unanswered` result, the entries it graded to and the segment's
/// `segment_settled` are on the log, and the segment is no longer in motion.
// verifies: REQ-ORD-1, REQ-ORD-33
#[test]
fn segments_move_confirmed_done_is_graded_and_then_settles_the_segment() {
    let mut m = silent_withdrawal();
    let bob = staff("desk-b", "bob");
    let settled = m.word(Some(settled_withdrawal_outcome()));
    assert_eq!(settled.outcome(), Some(Resolved::Done));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert!(m.core.segments.handed_over(&id(ORDER), &id(WITHDRAWAL)));
    // The done is not taken through the failed-only call.
    assert_eq!(
        m.confirm_failed(&bob, (Resolved::Done, 1, &settled), &others),
        Err(ResolveError::DoneNeedsEvidence)
    );
    assert_eq!(m.decisions(), (1, 0, 0));
    let held = m
        .core
        .exposures
        .in_flight(&id(origin_reserve()), &cop_unit());
    assert_eq!(
        held,
        Amount::new(AMOUNT).unwrap(),
        "the move's value is held"
    );
    let confirmed = m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Recorded);
    assert_eq!(
        m.core
            .exposures
            .in_flight(&id(origin_reserve()), &cop_unit()),
        held,
        "a late settlement keeps the hold, which the part's resolution releases"
    );
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                result: Some(_),
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    assert_eq!(m.decisions(), (1, 1, 0));
    let settled_input = |core: &Core| {
        count(core, |w| {
            matches!(
                w,
                What::Input { input }
                    if matches!(input.observed, Observed::SegmentSettled { .. })
                        && input.subject.segment.as_ref().map(|s| s.as_str()) == Some(WITHDRAWAL)
            )
        })
    };
    assert_eq!(settled_input(&m.core), 1);
    let graded = count(&m.core, |w| matches!(w, What::Evidence { .. }));
    assert!(graded >= 1, "the entries it graded to are on the log");
    assert!(!m.core.segments.handed_over(&id(ORDER), &id(WITHDRAWAL)));
    assert!(
        m.core
            .segments
            .unknown_move(&id(ORDER), &id(WITHDRAWAL))
            .is_none()
    );
    m.admitted();
}

/// A move confirmed done whose late result grades to nothing yet settles nothing: no confirmation, result or input is
/// recorded, policy is asked nothing more, the report stands and the part stays held; once it grades the confirmation
/// is the one on the log. A done resting on no late result Core took settles nothing either.
// verifies: REQ-ORD-1
#[test]
fn segments_move_confirmed_done_with_no_graded_evidence_settles_nothing() {
    let mut m = silent_withdrawal();
    let bob = staff("desk-b", "bob");
    let settled = m.word(Some(settled_withdrawal_outcome()));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let asked = m.policy.asked;
    assert_eq!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Waits),
        Err(ResolveError::Ungraded(Some(Short::Unreadable)))
    );
    assert_eq!(m.policy.asked, asked, "policy is asked nothing");
    assert_eq!(m.decisions(), (1, 0, 0));
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    assert_eq!(
        count(&m.core, |w| matches!(
            w,
            What::Input { input } if matches!(input.observed, Observed::SegmentSettled { .. })
        )),
        0
    );
    assert!(m.core.segments.handed_over(&id(ORDER), &id(WITHDRAWAL)));
    m.held();
    // Graded later, the confirmation is the one on the log.
    assert!(matches!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Recorded),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    assert_eq!(m.decisions(), (1, 1, 0));
    m.admitted();
    // A done on a statement Core never took as the segment's own late result settles nothing.
    let mut n = silent_withdrawal();
    let forged = Stated::for_tests(
        results_after_the_move(
            &mut n.core,
            Some(WITHDRAWAL),
            n.unknown.transaction.as_str(),
        )
        .0,
        Some(Resolved::Done),
    );
    let others = n.others();
    assert_eq!(
        n.report(Resolved::Done, &forged),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert_eq!(
        n.confirm_done(&bob, (Resolved::Done, 1, &forged), &others, &mut Recorded),
        Err(ResolveError::Ungraded(None))
    );
    assert_eq!(
        results_of(&n.core, &n.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    assert_eq!(n.decisions(), (1, 0, 0));
    n.admitted();
}

/// A move confirmed done whose record the log can't take once policy permitted the confirmation: the confirmation is
/// the one on the log, however often the record is tried again, and the segment settles when the log takes it.
// verifies: REQ-ORD-1, INV-8
#[test]
fn segments_move_confirmed_done_whose_record_the_log_could_not_take_is_confirmed_once() {
    let mut m = silent_withdrawal();
    let bob = staff("desk-b", "bob");
    let settled = m.word(Some(settled_withdrawal_outcome()));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        m.core
            .log
            .borrow_mut()
            .faults
            .push_back((On::Evidence, Fault::Unavailable));
    }
    assert!(matches!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Recorded),
        Err(ResolveError::Append(_))
    ));
    assert_eq!(m.decisions(), (1, 1, 0), "permitted and on the log");
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    // The permit is bob's: a retry by another confirmer, from a third desk, is asked of policy (which here refuses
    // it), never carried on the permit bob's confirmation got; nor can the report be declined once confirmed.
    let carol = staff("desk-c", "carol");
    m.policy.log_refuses_outcomes = true;
    assert!(matches!(
        m.confirm_done(
            &carol,
            (Resolved::Done, 1, &settled),
            &others,
            &mut Recorded
        ),
        Err(ResolveError::Append(
            rutent_contracts::core_internal::calls::AppendFailure::Refused(_)
        ))
    ));
    assert_eq!(
        m.decline(&carol, (Resolved::Done, 1, &settled), &others),
        Err(ResolveError::NoDecision),
        "a report whose confirmation was permitted is declined no more"
    );
    assert_eq!(m.decisions(), (1, 1, 0));
    // Nor another's evidence under bob's name.
    let more = m.others();
    assert!(matches!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &more, &mut Recorded),
        Err(ResolveError::Append(
            rutent_contracts::core_internal::calls::AppendFailure::Refused(_)
        ))
    ));
    // Bob's own retry, on the same report and evidence, needs no second permit.
    assert!(matches!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Recorded),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            ..
        })
    ));
    m.policy.log_refuses_outcomes = false;
    assert_eq!(m.decisions(), (1, 1, 0), "confirmed once");
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    m.admitted();
}

/// A confirmation naming a provider outside the order's word frees nothing (`confirmer-evidence-party`,
/// `T-020-40`): a stuck part of an order that only ever involved one party, the reserve that ran its whole route and
/// holds its value, has nobody to confirm a silent resolution. Its mover reports the move done on that reserve's own
/// word. A confirmation on the word of a reserve outside the order is refused by Core before policy is asked or the
/// log is, so nothing is recorded and the log has nothing to refuse; one on another statement of the reporter's own
/// party is refused too, and one on the reporter's own statement is no other statement. The part stays held, its
/// outcome unknown, so it can't be decided again, until the owner rules on the part with no second party
/// (`REQ-AUZ-4`, `REQ-ORD-28`).
// verifies: INV-2, AC-6
#[test]
fn confirmation_naming_an_outside_providers_word_frees_nothing() {
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    // The order stuck at one party, its resolution moved with no answer and reported done on the reserve's word.
    let (world, mut core, mut stuck) = stuck_at_one_party();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut {
        resolved: Resolved::Unknown,
        ..
    }) = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob)
    else {
        panic!("unknown");
    };
    // The reserve's own result, and an outside reserve's, both about the resolution's transaction.
    let (result, outside) = results_after_the_resolution(&mut core);
    assert_eq!(origin_reserve(), last_reserve(), "one party ran the route");
    assert_eq!(
        second_reserve(),
        OTHER_RESERVE,
        "the other reserve runs nothing of it"
    );
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    // Core refuses a confirmation on the outside reserve's word: policy is asked nothing, nothing is recorded, and the
    // log has nothing of it to refuse.
    let (asked, entries) = (policy.asked, core.log.borrow().entries.len());
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &outside,
        ),
        Err(ResolveError::OutsideTheOrder)
    );
    assert_eq!(
        (policy.asked, core.log.borrow().entries.len()),
        (asked, entries)
    );
    // The reporter's own maker's word confirms nothing: it is the report's own evidence, and another statement of
    // its party is no other party's.
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &result
        ),
        Err(ResolveError::NoEvidence)
    );
    let transaction = decided_transaction(&core);
    let again = result_without_a_question(&mut core, origin_reserve(), transaction.as_str());
    let (asked, entries) = (policy.asked, core.log.borrow().entries.len());
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &again
        ),
        Err(ResolveError::ReportersOwnParty)
    );
    assert_eq!(
        (policy.asked, core.log.borrow().entries.len()),
        (asked, entries)
    );
    assert_eq!(
        outcome_decisions(&core),
        (1, 0),
        "a report, and no confirmation"
    );
    assert!(stuck.is_stuck(&id(ORDER), &id(PART)), "still held");
    assert_eq!(
        decide(
            &mut core,
            &mut stuck,
            &mut policy,
            &alice,
            &back_to_origin(AMOUNT),
            evidence
        )
        .map(|_| ()),
        Err(ResolveError::OutcomeUnknown),
        "it can't be decided again while its outcome is unknown"
    );
    core.admitted(&world.catalogue)
        .expect("the log admits every entry it took");
}

/// The statement a resolution rests on is a party's word about the order, at each step that names one
/// (`confirmer-evidence-party`, `T-020-40`): a decision's evidence digest that names a statement of the log's, and a
/// report's evidence, by a provider outside the order, is refused before policy is asked, however verified, and the
/// order's own provider's statement is taken in its place.
// verifies: REQ-AUZ-4
#[test]
fn stuck_resolution_resting_on_a_statement_by_a_provider_outside_the_order_is_refused() {
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let (world, mut core, mut stuck) = stuck_at_one_party();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    // Two statements about the order, by the provider that ran its route and by one that ran none of it.
    let (own, outside) = results_after_the_move(&mut core, None, "tx-earlier");
    let (own, outside) = (commitment_of(&core, &own), commitment_of(&core, &outside));
    let asked = policy.asked;
    for digests in [vec![outside.clone()], vec![own.clone(), outside.clone()]] {
        assert_eq!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &alice,
                &back_to_origin(AMOUNT),
                |_: &mut Core| digests.clone()
            )
            .map(|_| ()),
            Err(ResolveError::OutsideTheOrder),
            "{digests:?}"
        );
    }
    assert_eq!(policy.asked, asked, "policy is asked nothing");
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        |_: &mut Core| vec![own.clone()],
    )
    .expect("the order's own provider's statement is taken");
    let Ok(Moved::CarriedOut {
        resolved: Resolved::Unknown,
        ..
    }) = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob)
    else {
        panic!("unknown");
    };
    // The mover reports the move done on the outside reserve's word, which says it settled: refused, and recorded
    // nowhere; on the reserve's own, it stands.
    let (result, outside) = results_after_the_resolution(&mut core);
    let (asked, entries) = (policy.asked, core.log.borrow().entries.len());
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &outside
        ),
        Err(ResolveError::OutsideTheOrder)
    );
    assert_eq!(
        (policy.asked, core.log.borrow().entries.len()),
        (asked, entries)
    );
    assert_eq!(outcome_decisions(&core), (0, 0));
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert!(stuck.is_stuck(&id(ORDER), &id(PART)), "still held");
    let admitted = core.admitted(&world.catalogue);
    assert!(admitted.is_ok(), "{admitted:?}");
}

/// The kit's order given two routes and left none: its first route withdraws at [`origin_reserve`] and deposits at
/// [`last_reserve`], whose deposit is never handed over; the recalculation from the ledger, where the value sits, finds
/// a second route of the deposit alone, which leaves the withdrawal's provider off it; policy refuses that deposit
/// too, the reserve then refuses every dry run of it, and the second recalculation offers no route. Recorded, the part
/// is stuck on its second route.
fn stuck_after_a_second_route() -> (World, Core, Stuck) {
    let mut world = World::two_parties();
    let mut core = Core::over(&mut world);
    let mut watched = Watched::new(&mut world.fleet.platform);
    watched.refuse_begin = Some(1);
    let ran = core.run_over(&world.catalogue, &mut watched);
    drop(watched);
    let done = segments(&ran);
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Settled { .. }),
        "{done:?}"
    );
    assert!(
        matches!(done[1].outcome, SegmentOutcome::NotHandedOver(_)),
        "{done:?}"
    );
    let mut rerouting = Rerouting::of(&core);
    let Ok(Recalculation::Recalculated(second)) = rerouting.recalculate(&mut core, &mut world)
    else {
        panic!("the second route is found");
    };
    assert_eq!(
        second.segments.len(),
        1,
        "the second route is the deposit alone: the withdrawal's provider is not on it"
    );
    // Policy refuses the second route's deposit, so nothing of it is handed over either.
    let refuser = core.policy.refuser();
    refuser.set(Some(
        rutent_contracts::core_internal::RefusalClass::NotPermitted,
    ));
    let ran = Rerouting::run(
        &mut core,
        &world.catalogue,
        &mut world.fleet.platform,
        &second,
    )
    .expect("ran");
    refuser.set(None);
    assert!(
        matches!(segments(&ran)[0].outcome, SegmentOutcome::NotPermitted(_)),
        "{ran:?}"
    );
    world
        .fleet
        .world()
        .script_dry_run(last_reserve(), "deposit", Behaviour::act(Act::Refuse));
    let outcome = rerouting
        .recalculate(&mut core, &mut world)
        .expect("the recalculation runs");
    assert!(
        matches!(outcome, Recalculation::NoRoute { .. }),
        "{outcome:?}"
    );
    stuck_by_no_route_in((world, core, outcome))
}

/// A stuck decision's evidence fails closed (`T-020-53`): a digest that names no statement the log holds, however the
/// others stand, is refused before policy is asked, so the rule holds whatever a production assembly answers for
/// policy's `Source::Kept`. A digest the log does hold a party's statement under is taken.
// verifies: REQ-AUZ-5
#[test]
fn stuck_decision_whose_digest_names_no_logged_statement_is_refused() {
    let alice = staff("desk-a", "alice");
    let (world, mut core, mut stuck) = stuck_at_one_party();
    let mut policy = PermitsEveryStep::new(&core.log);
    let own = evidence(&mut core);
    let placeholder = digest(&"ab".repeat(32));
    let (asked, entries) = (policy.asked, core.log.borrow().entries.len());
    for digests in [
        vec![placeholder.clone()],
        vec![own[0].clone(), placeholder.clone()],
        vec![placeholder.clone(), own[0].clone()],
    ] {
        assert_eq!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &alice,
                &back_to_origin(AMOUNT),
                |_: &mut Core| digests.clone()
            )
            .map(|_| ()),
            Err(ResolveError::NoEvidence),
            "{digests:?}"
        );
    }
    assert_eq!(policy.asked, asked, "policy is asked nothing");
    assert_eq!(core.log.borrow().entries.len(), entries, "nothing recorded");
    decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        |_: &mut Core| own.clone(),
    )
    .expect("a digest the log holds a party's statement under is taken");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A stuck decision needs at least one digest naming a verified statement by a party to the order (`T-020-53`,
/// `T-020-40`): none at all, a statement of a provider outside the order's, and one the log recorded unattributed
/// (its maker only claimed) each leave it without, and a digest of such a statement beside a party's is refused too.
// verifies: REQ-AUZ-4
#[test]
fn stuck_decision_needs_one_digest_naming_a_verified_statement_by_a_party_to_the_order() {
    let alice = staff("desk-a", "alice");
    let (world, mut core, mut stuck) = stuck_at_one_party();
    let mut policy = PermitsEveryStep::new(&core.log);
    let (own, outside) = results_after_the_move(&mut core, None, "tx-earlier");
    let (own, outside) = (commitment_of(&core, &own), commitment_of(&core, &outside));
    // From here the history names only who claims to have made a statement: no key behind it.
    core.log.borrow_mut().claim_only_from_now();
    let claimed = evidence(&mut core).remove(0);
    let asked = policy.asked;
    let cases: [(Vec<_>, ResolveError); 5] = [
        (Vec::new(), ResolveError::NoEvidence),
        (vec![outside.clone()], ResolveError::OutsideTheOrder),
        (vec![claimed.clone()], ResolveError::OutsideTheOrder),
        (
            vec![own.clone(), claimed.clone()],
            ResolveError::OutsideTheOrder,
        ),
        (
            vec![claimed.clone(), own.clone()],
            ResolveError::OutsideTheOrder,
        ),
    ];
    for (digests, refusal) in cases {
        assert_eq!(
            decide(
                &mut core,
                &mut stuck,
                &mut policy,
                &alice,
                &back_to_origin(AMOUNT),
                |_: &mut Core| digests.clone()
            )
            .map(|_| ()),
            Err(refusal),
            "{digests:?}"
        );
    }
    assert_eq!(policy.asked, asked, "policy is asked nothing");
    decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        |_: &mut Core| vec![own.clone()],
    )
    .expect("one verified statement by a party to the order is enough");
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A statement by a provider on an earlier route of the order backs a resolution (`confirmer-evidence-party`,
/// `T-020-40`): the order was given a second route, of the deposit alone, which leaves the withdrawal's provider off
/// it, and the part is stuck on that second route. The value rests at the withdrawal's provider's ledger, so it moves the
/// value back, and its statement, the report, is a statement by a provider on the first route only, which is still a
/// party to the order; the deposit's provider, on the second route, confirms, and the part resolves. The log admits
/// every entry. This checks the outcome end to end; it does not isolate the rule that a provider on any of the order's
/// routes is a party: the withdrawal's provider is also a party through its first-route move and as the decide and
/// resolve mover, so the test stays green with that arm of `stuck/party.rs` off. The arm is pinned by
/// `orchestrations_reading_of_a_party_follows_the_logs_over_every_admission_case`.
// verifies: REQ-AUZ-4, REQ-ORD-1
#[test]
fn statement_by_a_provider_on_an_earlier_route_of_the_order_backs_a_resolution() {
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let (world, mut core, mut stuck) = stuck_after_a_second_route();
    assert_ne!(
        origin_reserve(),
        last_reserve(),
        "two parties ran the route"
    );
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut {
        resolved: Resolved::Unknown,
        ..
    }) = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob)
    else {
        panic!("unknown");
    };
    // The withdrawal's provider, which only the order's first route named, moves the value back and reports it (a
    // resolution's report is the moving provider's own); the deposit's, on the second route, confirms.
    let (result, earlier) = results_after_the_resolution(&mut core);
    assert_eq!(second_reserve(), last_reserve());
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Failed,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert!(matches!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Failed, 1, &result),
            &earlier
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            ..
        })
    ));
    assert_eq!(outcome_decisions(&core), (1, 1));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// A silent move's report, confirmation and decline each rest on a party's word about the order
/// (`confirmer-evidence-party`, `T-020-40`): a statement by a provider outside it is refused at each, before policy is
/// asked, and the part stays held, the report standing.
// verifies: REQ-AUZ-4, AC-6
#[test]
fn silent_move_reported_confirmed_or_declined_on_an_outside_providers_word_is_refused() {
    let mut m = silent_withdrawal_at_one_reserve();
    let alice = staff("desk-a", "alice");
    let own = Stated::for_tests(
        results_after_the_move(
            &mut m.core,
            Some(WITHDRAWAL),
            m.unknown.transaction.as_str(),
        )
        .0,
        Some(Resolved::Failed),
    );
    let outside = Stated::for_tests(m.others().receipt().clone(), Some(Resolved::Failed));
    let word = m.others();
    let asked = m.policy.asked;
    assert_eq!(
        m.report(Resolved::Failed, &outside),
        Err(ResolveError::OutsideTheOrder),
        "a report on an outside provider's word"
    );
    assert_eq!(m.decisions(), (0, 0, 0));
    assert_eq!(
        m.report(Resolved::Failed, &own),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let asked_reported = m.policy.asked;
    assert!(asked_reported > asked);
    assert_eq!(
        m.decline(&alice, (Resolved::Failed, 1, &own), &word),
        Err(ResolveError::OutsideTheOrder),
        "a decline on an outside provider's word"
    );
    assert_eq!(
        m.confirm_failed(&alice, (Resolved::Failed, 1, &own), &word),
        Err(ResolveError::OutsideTheOrder),
        "a confirmation on an outside provider's word"
    );
    assert_eq!(m.policy.asked, asked_reported, "policy is asked nothing");
    assert_eq!(m.decisions(), (1, 0, 0));
    m.held();
    m.admitted();
}

/// The kit keeps a world's two ends on the thread, so a second world built while the first lives, with other ends,
/// would change the first's: it is refused instead (the review of `T-020-39`, low finding at `segments_support/mod.rs`).
// verifies: REQ-AUZ-4
#[test]
#[should_panic(expected = "is alive")]
fn second_world_with_other_ends_is_refused_while_the_first_lives() {
    let first = World::two_parties();
    let _second = World::of(&[RESERVE]);
    drop(first);
}

/// Worlds that share their ends live together, and a world built after the last was dropped sets its own.
// verifies: REQ-AUZ-4
#[test]
fn worlds_of_the_same_ends_live_together_and_others_follow_once_dropped() {
    let (first, second) = (World::two_parties(), World::two_parties());
    assert_eq!(
        (origin_reserve(), last_reserve()),
        (TWO_PARTY_ORIGIN, TWO_PARTY_LAST)
    );
    drop((first, second));
    let third = World::of(&[RESERVE]);
    assert_eq!((origin_reserve(), last_reserve()), (RESERVE, RESERVE));
    drop(third);
}

/// A resolution's outcome reported by its mover before Core stopped, not yet confirmed: the reopened Core holds the
/// report as the log has it, so another actor confirms it after the reopening, the final result is recorded once, and
/// the mover's second report is refused as before, the log never asked for one (`AC-6`, `REQ-AUZ-4`, `T-020-46`).
// verifies: REQ-AUZ-4, INV-8
#[test]
fn outcome_reported_before_core_reopens_is_confirmed_after_it() {
    let (_world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut { effect, .. }) =
        moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob)
    else {
        panic!("unknown, recorded unanswered");
    };
    let (result, other) = results_after_the_resolution(&mut core);
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    // A restart: Core's stuck record rebuilt from the log.
    let history = segments_support::handing::recorded_with_receipts(&core);
    let mut stuck = Stuck::reopened(&core.segments, &*core.clock, &history, &mut core.exposures);
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Failed,
            &result
        ),
        Err(ResolveError::AlreadyReported),
        "the report the log holds stands"
    );
    assert!(matches!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &other
        ),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Done,
            result: Some(_),
            ..
        })
    ));
    assert_eq!(
        results_of(&core, &effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    assert_eq!(
        outcome_decisions(&core),
        (1, 1),
        "one report, one confirmation"
    );
}

/// A grading that firms up: the first time it grades a segment's evidence at the provider's bare statement, every time
/// after as signed by the provider, as proof indexed later would grade (#637's review, item 2).
#[derive(Default)]
struct Firming {
    graded: usize,
}

impl Grading for Firming {
    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        use rutent_contracts::provider_role::EvidenceGrade;
        let grade = if self.graded == 0 {
            EvidenceGrade::Statement
        } else {
            EvidenceGrade::SignedByProvider
        };
        self.graded += 1;
        match rutent_core_orch::segments::ProvidersWord.grade(settled) {
            Graded::Settles { cites, mut entries } => {
                for entry in &mut entries {
                    if let rutent_contracts::core_internal::Entry::Verified(v) = entry
                        && let What::Evidence { grade: g, .. } = &mut v.what
                    {
                        *g = grade;
                    }
                }
                Graded::Settles { cites, entries }
            }
            waits => waits,
        }
    }
}

/// Runs `with` over Core's segments and the segments' own parts, `grading` grading, over the world's platform.
fn with_segments<T>(
    world: &mut World,
    core: &mut Core,
    grading: &mut dyn Grading,
    with: impl FnOnce(
        &mut rutent_core_orch::segments::Segments,
        &mut rutent_core_orch::segments::Parts<'_>,
        &rutent_core_orch::segments::Live<'_>,
    ) -> T,
) -> T {
    on_settling(
        core,
        &world.catalogue,
        &mut world.fleet.platform,
        grading,
        |parts, settling| {
            let live = settling.live;
            let mut segments_parts = rutent_core_orch::segments::Parts {
                clock: parts.clock,
                catalogue: settling.catalogue,
                log: &mut *parts.log,
                evidence: &mut *settling.evidence,
                decisions: &mut *settling.decisions,
                modules: &mut *settling.modules,
                uses: &mut *settling.uses,
                grading: &mut *settling.grading,
                operator_key: &mut *settling.operator_key,
                fresh: &mut *parts.fresh,
                issued: parts.issued,
                exposures: &mut *parts.exposures,
                channel: &mut *settling.channel,
            };
            with(&mut *parts.segments, &mut segments_parts, live)
        },
    )
}

/// The reserve's withdrawal of outcome unknown, the part not stuck: its later word taken as the segments take Core's
/// status answers, and settled on it through [`rutent_core_orch::segments::Segments::answer_settles`].
fn answer_settles(
    world: &mut World,
    core: &mut Core,
    evidence: &Receipt,
    grading: &mut dyn Grading,
) -> Result<Receipt, rutent_core_orch::segments::AnswerUnsettled> {
    let (order, part, segment) = (id(ORDER), id(PART), id(WITHDRAWAL));
    with_segments(world, core, grading, |segments, parts, live| {
        segments.answer_settles(
            parts,
            live,
            rutent_core_orch::segments::ConfirmedDone {
                order: &order,
                part: &part,
                segment: &segment,
                evidence,
            },
        )
    })
}

/// The reserve's withdrawal left of outcome unknown, its part not stuck.
fn unknown_withdrawal() -> (World, Core, rutent_core_orch::segments::UnknownMove) {
    let mut world = World::two_parties();
    let mut core = Core::over(&mut world);
    world
        .fleet
        .world()
        .script_for(origin_reserve(), "withdrawal", Behaviour::act(Act::Unknown));
    let _ = core.run(&mut world);
    let unknown = core
        .segments
        .unknown_move(&id(ORDER), &id(WITHDRAWAL))
        .expect("the withdrawal's move is of unknown outcome");
    (world, core, unknown)
}

/// A segment graded on one statement and settled on another is graded anew on the one it settles on: its evidence rests
/// on that statement, never on the first one's grading (#634, #637's review, item 2).
// verifies: REQ-ORD-1, REQ-ORD-33
#[test]
fn segment_graded_on_one_statement_settles_on_another_graded_anew() {
    let (mut world, mut core, unknown) = unknown_withdrawal();
    let first = later_word(
        &core,
        &unknown.transaction,
        Some(settled_withdrawal_outcome()),
    );
    let first = core
        .late_statement(&mut world, WITHDRAWAL, &first)
        .expect("taken");
    let segment = id(WITHDRAWAL);
    let graded = with_segments(
        &mut world,
        &mut core,
        &mut rutent_core_orch::segments::ProvidersWord,
        |segments, parts, live| segments.grade_late(parts, live, &segment, &first.receipt),
    );
    assert_eq!(graded, Ok(()), "the first statement grades");
    // The reserve states it again, later: another statement, its own bytes.
    core.clock.advance(60);
    let second = later_word(
        &core,
        &unknown.transaction,
        Some(settled_withdrawal_outcome()),
    );
    let second = core
        .late_statement(&mut world, WITHDRAWAL, &second)
        .expect("taken");
    assert_ne!(second.receipt, first.receipt);
    let settled = answer_settles(
        &mut world,
        &mut core,
        &second.receipt,
        &mut rutent_core_orch::segments::ProvidersWord,
    );
    assert!(settled.is_ok(), "{settled:?}");
    let cited = core
        .log
        .borrow()
        .verified()
        .iter()
        .find_map(|v| match &v.what {
            What::Input { input } => match &input.observed {
                Observed::SegmentSettled { evidence } => Some(evidence.as_str().to_owned()),
                _ => None,
            },
            _ => None,
        })
        .expect("segment_settled");
    let rests_on: Vec<Receipt> = core
        .log
        .borrow()
        .verified()
        .iter()
        .find_map(|v| match &v.what {
            What::Evidence {
                evidence, rests_on, ..
            } if evidence.as_str() == cited => Some(rests_on.clone()),
            _ => None,
        })
        .expect("the evidence segment_settled cites");
    assert!(
        rests_on.contains(&second.receipt),
        "it rests on the statement it settled on: {rests_on:?}"
    );
    assert!(
        !rests_on.contains(&first.receipt),
        "not on the first one's grading"
    );
}

/// An answer graded below its tuple's floor is graded again the next time Core takes it, never read back from the
/// first grading: once its proof grades at the floor, the segment settles on it, once (#634, #637's review, item 2). It
/// fails where the first grading is kept: the answer would stay below the floor however its proof firmed up.
// verifies: REQ-ORD-1, REQ-ORD-33, REQ-ORD-39
#[test]
fn answer_graded_below_the_floor_is_graded_again_and_settles_once_it_grades_at_it() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut world, mut core, unknown) = unknown_withdrawal();
    let advertisement = world
        .catalogue
        .accepted_advertisement(origin_reserve())
        .expect("the reserve's advertisement")
        .statement
        .clone();
    for tuple in rutent_prov::catalogue::tuples_of(&advertisement) {
        world
            .catalogue
            .set_evidence_floor(tuple, EvidenceGrade::SignedByProvider);
    }
    let bytes = later_word(
        &core,
        &unknown.transaction,
        Some(settled_withdrawal_outcome()),
    );
    let late = core
        .late_statement(&mut world, WITHDRAWAL, &bytes)
        .expect("taken");
    let mut grading = Firming::default();
    assert_eq!(
        answer_settles(&mut world, &mut core, &late.receipt, &mut grading),
        Err(rutent_core_orch::segments::AnswerUnsettled::BelowFloor),
        "its bare statement is below the floor"
    );
    let settled_inputs = |core: &Core| {
        count(
            core,
            |w| matches!(w, What::Input { input } if matches!(input.observed, Observed::SegmentSettled { .. })),
        )
    };
    assert_eq!(settled_inputs(&core), 0);
    let settled = answer_settles(&mut world, &mut core, &late.receipt, &mut grading);
    assert!(settled.is_ok(), "graded again, at the floor: {settled:?}");
    assert_eq!(grading.graded, 2, "graded twice");
    assert_eq!(settled_inputs(&core), 1);
    assert!(
        core.segments
            .unknown_move(&id(ORDER), &id(WITHDRAWAL))
            .is_none(),
        "the move's outcome is final"
    );
}

// A done confirmed is held to the tuple's evidence floor (`REQ-AUZ-4`) ------------------------------------------------

/// Sets the operator's evidence floor on every tuple the origin reserve advertises, after the route was chosen.
fn floor_on_the_reserve(world: &mut World, floor: rutent_contracts::provider_role::EvidenceGrade) {
    let advertisement = world
        .catalogue
        .accepted_advertisement(origin_reserve())
        .expect("the reserve's advertisement")
        .statement
        .clone();
    for tuple in rutent_prov::catalogue::tuples_of(&advertisement) {
        world.catalogue.set_evidence_floor(tuple, floor);
    }
}

/// A silent withdrawal reported done on the reserve's later word, its floor `floor`: the report, the confirmer and the
/// confirmer's own statement.
fn reported_done_under(
    floor: rutent_contracts::provider_role::EvidenceGrade,
) -> (
    Silent,
    rutent_contracts::core_internal::Actor,
    Stated,
    Stated,
) {
    let mut m = silent_withdrawal();
    floor_on_the_reserve(&mut m.world, floor);
    let settled = m.word(Some(settled_withdrawal_outcome()));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    (m, staff("desk-b", "bob"), settled, others)
}

impl Silent {
    /// Nothing of a confirmation or a settlement is recorded and the part stays held.
    fn nothing_confirmed(&mut self) {
        assert_eq!(self.decisions(), (1, 0, 0));
        assert_eq!(
            results_of(&self.core, &self.unknown.effect),
            vec![Outcome::Unanswered {}]
        );
        assert_eq!(count(&self.core, |w| matches!(w, What::Evidence { .. })), 0);
        assert_eq!(
            count(&self.core, |w| matches!(
                w,
                What::Input { input } if matches!(input.observed, Observed::SegmentSettled { .. })
            )),
            0
        );
        assert!(
            self.core
                .segments
                .handed_over(&id(ORDER), &id(self.segment))
        );
        self.held();
    }
}

/// A done whose late result grades below the floor on its tuple is refused before policy is asked: nothing is
/// recorded, the report stands and the part stays held.
// verifies: REQ-AUZ-4, REQ-ORD-39
#[test]
fn done_graded_below_the_floor_is_not_confirmed() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut m, bob, settled, others) = reported_done_under(EvidenceGrade::SignedByProvider);
    let asked = m.policy.asked;
    assert_eq!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Recorded),
        Err(ResolveError::Ungraded(None))
    );
    assert_eq!(m.policy.asked, asked, "policy is asked nothing");
    m.nothing_confirmed();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Err(ResolveError::AlreadyReported),
        "the report stands"
    );
    m.admitted();
}

/// The grading kept below the floor is dropped: a later confirmation is graded anew and settles once its proof is at
/// the floor.
// verifies: REQ-AUZ-4, REQ-ORD-39, REQ-ORD-1
#[test]
fn done_refused_below_the_floor_settles_once_it_grades_at_it() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut m, bob, settled, others) = reported_done_under(EvidenceGrade::SignedByProvider);
    let mut grading = Firming::default();
    assert_eq!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut grading),
        Err(ResolveError::Ungraded(None))
    );
    m.nothing_confirmed();
    let confirmed = m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut grading);
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(grading.graded, 2, "graded again");
    assert_eq!(m.decisions(), (1, 1, 0));
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    m.admitted();
}

/// A done graded at its tuple's floor, or above it, is confirmed and settles.
// verifies: REQ-AUZ-4, REQ-ORD-39
#[test]
fn done_graded_at_or_above_the_floor_is_confirmed() {
    use rutent_contracts::provider_role::EvidenceGrade;
    for (floor, graded) in [
        (EvidenceGrade::Statement, 0),
        (EvidenceGrade::Statement, 1),
        (EvidenceGrade::SignedByProvider, 1),
    ] {
        let (mut m, bob, settled, others) = reported_done_under(floor);
        // `Firming` grades the bare statement first, signed by the provider after.
        let mut grading = Firming { graded };
        let confirmed = m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut grading);
        assert!(
            matches!(
                confirmed,
                Ok(Moved::CarriedOut {
                    resolved: Resolved::Done,
                    ..
                })
            ),
            "floor {floor:?}, graded {graded}: {confirmed:?}"
        );
        assert_eq!(m.decisions(), (1, 1, 0));
        m.admitted();
    }
}

/// The floor binds a success only: a failure is confirmed as before.
// verifies: REQ-AUZ-4
#[test]
fn failed_outcome_is_confirmed_whatever_the_floor() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let mut m = silent_withdrawal();
    floor_on_the_reserve(&mut m.world, EvidenceGrade::SignedByProvider);
    let bob = staff("desk-b", "bob");
    let failed = m.word(None);
    let failed = Stated::for_tests(failed.receipt().clone(), Some(Resolved::Failed));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Failed, &failed),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    assert!(matches!(
        m.confirm_failed(&bob, (Resolved::Failed, 1, &failed), &others),
        Ok(Moved::CarriedOut {
            resolved: Resolved::Failed,
            ..
        })
    ));
    m.admitted();
}

/// The refusal and the later settlement are the same after a restart rebuilds Core's stuck record from the log.
// verifies: REQ-AUZ-4, REQ-ORD-39
#[test]
fn done_below_the_floor_is_refused_and_later_confirmed_after_a_restart_too() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut m, bob, settled, others) = reported_done_under(EvidenceGrade::SignedByProvider);
    let mut grading = Firming::default();
    let restart = |m: &mut Silent| {
        let history = segments_support::handing::recorded_with_receipts(&m.core);
        m.stuck = Stuck::reopened(
            &m.core.segments,
            &*m.core.clock,
            &history,
            &mut m.core.exposures,
        );
    };
    restart(&mut m);
    assert_eq!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut grading),
        Err(ResolveError::Ungraded(None))
    );
    assert_eq!(m.decisions(), (1, 0, 0));
    restart(&mut m);
    let confirmed = m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut grading);
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(m.decisions(), (1, 1, 0));
    m.admitted();
}

// A confirmed failure ends the segment on the platform ---------------------------------------------------------------

/// How many segment records of `transaction` the kit's log was handed.
fn records_of(core: &Core, transaction: &str) -> usize {
    let wanted = format!("SegmentRecord {{ transaction: {:?}", id(transaction));
    count(core, |w| format!("{w:?}").contains(&wanted))
}

/// Core stops after the platform ended the segment and before the log took its `failed` result. Reopened from the log,
/// it ends the segment again, once, which hands over no second record, and the result lands once.
// verifies: REQ-ORD-1, REQ-AUZ-4, INV-4
#[test]
fn core_stopped_between_the_platform_end_and_the_failed_result_ends_the_segment_again_once() {
    let mut m = silent_withdrawal();
    let transaction = m.unknown.transaction.as_str().to_owned();
    let bob = staff("desk-b", "bob");
    let failed = m.word(None);
    let failed = Stated::for_tests(failed.receipt().clone(), Some(Resolved::Failed));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Failed, &failed),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    m.core.log.borrow_mut().faults.extend(std::iter::repeat_n(
        (On::LaterResult, Fault::Unavailable),
        rutent_core_orch::stuck::APPEND_TRIES,
    ));
    assert!(matches!(
        m.confirm_failed(&bob, (Resolved::Failed, 1, &failed), &others),
        Err(ResolveError::Append(_))
    ));
    assert!(
        m.world
            .fleet
            .platform
            .lifecycle()
            .segment(&transaction)
            .is_none(),
        "the platform ended it"
    );
    assert_eq!(records_of(&m.core, &transaction), 1);
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );

    // Core stops here: its segments and stuck orders are rebuilt from the log alone.
    reopen_segments(&mut m.core, &m.world.catalogue, &[]);
    let history = segments_support::handing::recorded_with_receipts(&m.core);
    m.stuck = Stuck::reopened(
        &m.core.segments,
        &*m.core.clock,
        &history,
        &mut m.core.exposures,
    );

    let mut watched = Watched::new(&mut m.world.fleet.platform);
    let (order, part, segment, actor) = (
        id(ORDER),
        id(PART),
        id(WITHDRAWAL),
        segments_support::core(),
    );
    let history = m.core.recorded();
    let confirmed = on_parts(&mut m.core, |parts| {
        m.stuck.confirm_segment_outcome(
            parts,
            &mut m.policy,
            &mut watched,
            ConfirmingSegment {
                order: &order,
                part: &part,
                segment: &segment,
                confirmer: &bob,
                outcome: Resolved::Failed,
                report: 1,
                reported_with: failed.receipt(),
                evidence: &others,
                core: &actor,
            },
            &history,
        )
    });
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Failed,
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(
        watched.ended,
        vec![(transaction.clone(), false)],
        "ended again once, with no record to hand over"
    );
    drop(watched);
    assert_eq!(records_of(&m.core, &transaction), 1, "no second record");
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Failed {}]
    );
    assert_eq!(m.decisions(), (1, 1, 0), "confirmed on the decision kept");
    m.admitted();
}

/// The floor and the segment's end together: a done graded below the floor is refused, nothing recorded, the report
/// standing and the segment in flight on the platform. That report declined and the move reported failed, the confirmed
/// failure ends the segment on the platform, whatever the floor.
// verifies: REQ-AUZ-4, REQ-ORD-39, REQ-ORD-1
#[test]
fn done_below_the_floor_leaves_the_segment_in_flight_and_a_confirmed_failure_ends_it() {
    use rutent_contracts::provider_role::EvidenceGrade;
    let mut m = silent_withdrawal();
    floor_on_the_reserve(&mut m.world, EvidenceGrade::SignedByProvider);
    let bob = staff("desk-b", "bob");
    // The reserve's two later words: one that failed, then one that settled.
    let failed = m.word(None);
    let failed = Stated::for_tests(failed.receipt().clone(), Some(Resolved::Failed));
    let settled = m.word(Some(settled_withdrawal_outcome()));
    let others = m.others();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let transaction = m.unknown.transaction.as_str().to_owned();
    let held = |m: &Silent| {
        m.world
            .fleet
            .platform
            .lifecycle()
            .segment(&transaction)
            .is_some()
    };
    assert_eq!(
        m.confirm_done(&bob, (Resolved::Done, 1, &settled), &others, &mut Recorded),
        Err(ResolveError::Ungraded(None))
    );
    m.nothing_confirmed();
    assert!(held(&m), "nothing ended it");
    assert_eq!(records_of(&m.core, &transaction), 0);
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Err(ResolveError::AlreadyReported),
        "the report stands"
    );

    let declined = m.decline(&bob, (Resolved::Done, 1, &settled), &others);
    assert!(declined.is_ok(), "{declined:?}");
    assert_eq!(
        m.report(Resolved::Failed, &failed),
        Ok(Moved::AwaitsConfirmation { report: 2 })
    );
    let confirmed = m.confirm_failed(&bob, (Resolved::Failed, 2, &failed), &others);
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Failed,
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert!(!held(&m), "the platform holds it in flight no longer");
    assert_eq!(records_of(&m.core, &transaction), 1);
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Failed {}]
    );
    m.admitted();
}

// A done confirmed on the moving provider's own statement (`REQ-AUZ-4`) ---------------------------------------------

/// The inner node the withdrawal pays into: the origin reserve's ledger, a public node with a registered holding
/// account in the two-party world.
fn withdrawals_node() -> String {
    ledger(origin_reserve())["node"]
        .as_str()
        .expect("a node")
        .to_owned()
}

/// The address of the holding account registered in force at the withdrawal's node.
fn registered(world: &World) -> String {
    world
        .catalogue
        .holding_in_force(&withdrawals_node())
        .and_then(|account| account.address.clone())
        .expect("the node's holding account is registered with an address")
}

/// A grading that ties the segment's movement into the node its plan goes to, at grade 1, a public record Core checked,
/// as closing records one (`held`, the address it compared the movement's destination with): `to` is where the
/// movement went, as the network records it, and `movement` its id (the segment's transaction where `None`). With no
/// `to`, the provider's word, as [`ProvidersWord`](rutent_core_orch::segments::ProvidersWord) grades it.
struct TiedTo {
    to: Option<String>,
    movement: Option<String>,
}

impl TiedTo {
    fn to(address: &str) -> Self {
        TiedTo {
            to: Some(address.to_owned()),
            movement: None,
        }
    }
}

impl Grading for TiedTo {
    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        use rutent_contracts::core_internal::{
            Entry, HeldAt, Holder, MovementReader, PublicMovement, RegisterText,
        };
        use rutent_contracts::provider_role::{EvidenceGrade, NodeRef};
        let graded = rutent_core_orch::segments::ProvidersWord.grade(settled);
        let Some(to) = self.to.clone() else {
            return graded;
        };
        let Some(NodeRef::Inner(node)) = settled
            .operations
            .get(settled.place)
            .map(|operation| operation.to.node.clone())
        else {
            return graded;
        };
        let movement = self
            .movement
            .clone()
            .unwrap_or_else(|| settled.transaction.as_str().to_owned());
        match graded {
            Graded::Settles { cites, mut entries } => {
                for entry in &mut entries {
                    if let Entry::Verified(v) = entry
                        && let What::Evidence {
                            evidence,
                            grade,
                            whose,
                            movement: named,
                            ..
                        } = &mut v.what
                        && *evidence == cites
                    {
                        *grade = EvidenceGrade::PublicRecord;
                        *whose = id(&node);
                        *named = Some(PublicMovement {
                            network: id(&node),
                            id: id(&movement),
                            node: None,
                            read_by: MovementReader {
                                reader: id(&rutent_scenarios::sim::readers::reader_name(&node)),
                                version: rutent_contracts::router_api::Version::new(
                                    rutent_scenarios::sim::readers::READER_VERSION,
                                )
                                .expect("a version"),
                            },
                            held: Some(Box::new(HeldAt {
                                node: id(&node),
                                address: RegisterText::new(to.clone()).expect("an address"),
                                holder: Holder::Operator {
                                    reference: RegisterText::new(
                                        rutent_scenarios::kit::OPERATOR_WALLET,
                                    )
                                    .expect("a reference"),
                                },
                            })),
                        });
                    }
                }
                Graded::Settles { cites, entries }
            }
            other => other,
        }
    }
}

/// That `got` is the refusal named `name`: the refusals this path adds are told by name.
fn refused_as(got: &Result<Moved, ResolveError>, name: &str) {
    let told = format!("{got:?}");
    assert!(
        told.starts_with(&format!("Err({name}")),
        "{told}, expected {name}"
    );
}

/// What each confirmation of a move's outcome the log holds was confirmed with.
fn confirmed_with(core: &Core) -> Vec<Receipt> {
    core.log
        .borrow()
        .verified()
        .iter()
        .filter_map(|v| match &v.what {
            What::ConfirmOutcome { request, .. } => Some(request.confirmed_with.clone()),
            _ => None,
        })
        .collect()
}

/// A silent withdrawal reported done on its provider's own settled answer: the report's evidence, and the confirmer, of
/// another party and login than the mover.
fn reported_done_on_its_own() -> (Silent, rutent_contracts::core_internal::Actor, Stated) {
    let mut m = silent_withdrawal();
    let settled = m.word(Some(settled_withdrawal_outcome()));
    assert_eq!(settled.outcome(), Some(Resolved::Done));
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    (m, staff("desk-b", "bob"), settled)
}

impl Silent {
    /// How many entries the log holds.
    fn entries(&self) -> usize {
        self.core.log.borrow().entries.len()
    }

    /// Nothing is recorded since `entries`, policy is asked nothing since `asked`, the report on `reported` stands and
    /// the part stays held.
    fn nothing_since(&mut self, asked: usize, entries: usize, reported: &Stated) {
        assert_eq!(self.policy.asked, asked, "policy is asked nothing");
        assert_eq!(self.entries(), entries, "nothing is appended");
        self.nothing_confirmed();
        assert_eq!(
            self.report(Resolved::Done, reported),
            Err(ResolveError::AlreadyReported),
            "the report stands"
        );
    }
}

/// A stuck segment's `done` is confirmed on its moving provider's own settled answer, the very statement the report
/// rests on, by an actor of another party and login: graded late at grade 1, a public record whose movement reached the
/// registered holding account of the node the route pays into. The confirmation cites the report's own evidence, the
/// segment settles, and the log admits every entry.
// verifies: REQ-AUZ-4, REQ-ORD-1, REQ-ORD-33
#[test]
fn done_on_the_moving_providers_own_statement_at_grade_1_to_the_registered_account_is_confirmed() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let address = registered(&m.world);
    let confirmed = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &settled),
        &settled,
        &mut TiedTo::to(&address),
    );
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                result: Some(_),
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(m.decisions(), (1, 1, 0));
    assert_eq!(
        confirmed_with(&m.core),
        vec![settled.receipt().clone()],
        "confirmed with the report's own evidence"
    );
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    assert_eq!(
        count(&m.core, |w| matches!(
            w,
            What::Input { input } if matches!(input.observed, Observed::SegmentSettled { .. })
        )),
        1
    );
    assert!(!m.core.segments.handed_over(&id(ORDER), &id(WITHDRAWAL)));
    m.admitted();
}

/// A `failed` on the provider's own statement is no confirmation: the report's own evidence backs only a done. Nothing
/// is appended and policy is asked nothing.
// verifies: REQ-AUZ-4
#[test]
fn failed_on_the_moving_providers_own_statement_is_not_confirmed() {
    let mut m = silent_withdrawal();
    let bob = staff("desk-b", "bob");
    let failed = m.word(None);
    let failed = Stated::for_tests(failed.receipt().clone(), Some(Resolved::Failed));
    assert_eq!(
        m.report(Resolved::Failed, &failed),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let (asked, entries) = (m.policy.asked, m.entries());
    assert_eq!(
        m.confirm_failed(&bob, (Resolved::Failed, 1, &failed), &failed),
        Err(ResolveError::NoEvidence)
    );
    assert_eq!(
        (m.policy.asked, m.entries()),
        (asked, entries),
        "nothing is appended and policy is asked nothing"
    );
    assert_eq!(m.decisions(), (1, 0, 0));
    m.admitted();
}

/// Below grade 1 the provider's own statement settles nothing, whatever the tuple's floor accepts: the reader tied no
/// movement, so the done is ungraded: no evidence entry, no confirmation, no permit and no result is recorded (the reads and questions asked may be on the log), and policy is asked nothing. A later proof, a public record into the
/// registered account, settles it.
// verifies: REQ-AUZ-4, REQ-ORD-39
#[test]
fn done_on_its_own_statement_below_grade_1_waits_for_a_proof() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let (asked, entries) = (m.policy.asked, m.entries());
    assert_eq!(
        m.confirm_done(
            &bob,
            (Resolved::Done, 1, &settled),
            &settled,
            &mut TiedTo {
                to: None,
                movement: None
            }
        ),
        Err(ResolveError::Ungraded(None))
    );
    m.nothing_since(asked, entries, &settled);
    let address = registered(&m.world);
    let confirmed = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &settled),
        &settled,
        &mut TiedTo::to(&address),
    );
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(m.decisions(), (1, 1, 0));
    m.admitted();
}

/// A defence against a faulty reader: a grading at grade 1 whose movement a reader tied to another address than the one it
/// was asked about, the node's registered holding account, backs nothing on the provider's own statement. Core compares
/// the movement's destination as the reader reported it with the account in force and refuses it as not to the
/// registered account: no evidence entry, no confirmation, no permit and no result is recorded (the reads and questions asked may be on the log), and the report stands. An honest reader ties nothing there
/// (`done_on_its_own_public_record_to_another_address_ties_nothing_and_is_ungraded_through_closings_grading`).
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_statement_to_another_address_is_refused() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let (asked, entries) = (m.policy.asked, m.entries());
    assert_ne!(registered(&m.world), "an-address-of-no-holding-account");
    let got = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &settled),
        &settled,
        &mut TiedTo::to("an-address-of-no-holding-account"),
    );
    refused_as(&got, "NotToTheRegisteredAccount");
    m.nothing_since(asked, entries, &settled);
    m.admitted();
}

/// The registered account is read as it stands when the done is confirmed. A grading that names the old address, the
/// account the value went to before one was registered anew at another (a reader tying an address it wasn't asked
/// about), backs nothing, and Core never falls back to the account the value went to. Refused as not to the registered
/// account: no evidence entry, no confirmation, no permit and no result, and policy is asked nothing; the report stands,
/// and the refusal is what the confirmer is answered. Closing's own grading over an honest reader asks with the account
/// in force and ties nothing (`done_on_its_own_public_record_into_an_account_registered_anew_since_is_ungraded_...`).
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_statement_after_the_registered_account_changed_is_refused() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let moved_to = registered(&m.world);
    m.world
        .catalogue
        .register_public_holding(
            &withdrawals_node(),
            rutent_scenarios::kit::OPERATOR_WALLET,
            "an-address-registered-since",
        )
        .expect("registered anew");
    assert_ne!(registered(&m.world), moved_to);
    let (asked, trail) = (m.policy.asked, m.confirmation_trail());
    let got = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &settled),
        &settled,
        &mut TiedTo::to(&moved_to),
    );
    refused_as(&got, "NotToTheRegisteredAccount");
    assert_eq!(m.policy.asked, asked, "policy is asked nothing");
    assert_eq!(
        m.confirmation_trail(),
        trail,
        "no evidence entry, no confirmation, no permit and no result"
    );
    m.nothing_confirmed();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Err(ResolveError::AlreadyReported),
        "the report stands"
    );
    m.admitted();
}

/// A grading that counts how often it is asked, and grades as `inner` does.
struct Asking<G> {
    inner: G,
    asked: usize,
}

impl<G: Grading> Grading for Asking<G> {
    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        self.asked += 1;
        self.inner.grade(settled)
    }
}

impl Silent {
    /// Confirms the report done on `settled`, the provider's own statement, by `who`, through closing's own grading
    /// over the world's readers: refused before grading as having no registered account to hold the movement to. The
    /// grading is asked nothing and no reader is asked anything, nothing is appended, policy is asked nothing, and the
    /// report stands. With no address to name, Core's question would name none, and a reader would tie a transfer to
    /// any address: the refusal comes before any question.
    fn refused_before_grading(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
        settled: &Stated,
    ) {
        let (asked, entries) = (self.policy.asked, self.entries());
        let mut closing = rutent_core_orch::closing::Closing::recorded(&self.core.recorded());
        let (got, questions, gradings) = self.confirm_done_on_the_chain(who, settled, &mut closing);
        refused_as(&got, "NoRegisteredAccountToHoldItTo");
        assert_eq!(gradings, 0, "refused before grading");
        assert!(questions.is_empty(), "no reader is asked: {questions:?}");
        assert_eq!(self.policy.asked, asked, "policy is asked nothing");
        assert_eq!(self.entries(), entries, "nothing is appended");
        assert_eq!(
            self.report(Resolved::Done, settled),
            Err(ResolveError::AlreadyReported),
            "the report stands"
        );
        self.admitted();
    }
}

/// A node whose register holds no account in force (the reserve it names declares none) has no address to hold the
/// movement to: the done on the provider's own statement is refused before it is graded, as having no registered
/// account to hold it to. Nothing is appended and policy is asked nothing.
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_statement_into_a_node_with_no_account_in_force_is_refused_before_grading() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let moved_to = registered(&m.world);
    m.world
        .catalogue
        .register_reserve_holding(
            &withdrawals_node(),
            TWO_PARTY_LAST,
            &moved_to,
            "an-asset-nobody-declares",
        )
        .expect("registered");
    assert!(
        m.world
            .catalogue
            .holding_in_force(&withdrawals_node())
            .is_none(),
        "no holding account in force"
    );
    m.refused_before_grading(&bob, &settled);
    m.nothing_confirmed();
}

/// A node whose account in force has no address, a private node's publisher's, names no address to hold the movement
/// to: the done on the provider's own statement is refused before it is graded, as having no registered account to hold
/// it to.
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_statement_into_an_account_with_no_address_is_refused_before_grading() {
    // Built and dropped before the world below: one pair of ends per thread.
    let outcome = settled_withdrawal_outcome();
    let mut m = silent_withdrawal_at_one_reserve();
    let node = withdrawals_node();
    if m.world
        .catalogue
        .holding_in_force(&node)
        .is_none_or(|account| account.address.is_some())
    {
        let publisher = m
            .world
            .catalogue
            .publishers()
            .publisher_of_node(&node)
            .expect("its publisher declares the node private")
            .to_owned();
        m.world
            .catalogue
            .register_private_holding(&node, &publisher, "the-publishers-interface")
            .expect("the publisher's account");
    }
    assert!(
        m.world
            .catalogue
            .holding_in_force(&node)
            .is_some_and(|account| account.address.is_none()),
        "an account in force with no address"
    );
    let settled = m.word(Some(outcome));
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let bob = staff("desk-b", "bob");
    m.refused_before_grading(&bob, &settled);
    m.nothing_confirmed();
}

/// A settled deposit's outcome, as a run to its end gives it.
fn settled_deposit_outcome() -> serde_json::Value {
    let mut world = World::two_parties();
    let mut core = Core::over(&mut world);
    let _ = core.run(&mut world);
    core.store
        .kept
        .borrow()
        .iter()
        .filter_map(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
        .find(|v| {
            v["statement"]["kind"] == "deposit"
                && v["statement"]["outcome"]["status"] == "succeeded"
        })
        .expect("a settled deposit")["statement"]["outcome"]
        .clone()
}

/// A node taken off the operator's public list after the value moved into its registered account (the operator's
/// `public_node` setting, `listed: false`) is no public end, and holds no account a done on the provider's own
/// statement can be held to, though its holding account stays on record for the value resting there: the done is
/// refused before it is graded, as having no registered account to hold it to. The grading is asked nothing, no reader
/// is asked anything, nothing is appended, policy is asked nothing, and the report stands.
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_public_record_into_a_node_unlisted_since_is_refused_before_grading() {
    let (mut m, bob, settled, _chain) = reported_done_on_its_own_public_record(None);
    assert!(
        m.world.catalogue.remove_public_node(&withdrawals_node()),
        "the node was on the public list"
    );
    assert!(
        m.world
            .catalogue
            .holding_in_force(&withdrawals_node())
            .is_some(),
        "its holding account stays on record"
    );
    m.refused_before_grading(&bob, &settled);
    m.nothing_confirmed();
}

/// A part's final deposit pays out to the route's destination, an outer node with no registered holding account: a done
/// on the deposit's provider's own statement is refused before it is graded, as having no registered account to hold it
/// to. Nothing is appended and policy is asked nothing.
// verifies: REQ-AUZ-4, REQ-ORD-33
#[test]
fn done_on_its_own_statement_on_a_final_deposit_is_refused_before_grading() {
    let outcome = settled_deposit_outcome();
    let mut m = silent_deposit_in(World::two_parties());
    let settled = m.word(Some(outcome));
    assert_eq!(settled.outcome(), Some(Resolved::Done));
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let bob = staff("desk-b", "bob");
    m.refused_before_grading(&bob, &settled);
    assert_eq!(m.decisions(), (1, 0, 0));
}

/// One movement, one segment (`REQ-ORD-38`): a movement the log already holds as another segment's evidence backs
/// nothing on the provider's own statement. Ungraded: no evidence entry, no confirmation, no permit and no result is recorded (the reads and questions asked may be on the log), and policy is asked nothing.
// verifies: REQ-AUZ-4, REQ-ORD-38
#[test]
fn done_on_its_own_statement_on_another_segments_movement_is_ungraded() {
    use rutent_contracts::core_internal::{
        Entry, MovementReader, PublicMovement, TimeSource, VerifiedEntry, VerifiedKind, When,
    };
    use rutent_contracts::provider_role::EvidenceGrade;
    let (mut m, bob, settled) = reported_done_on_its_own();
    let node = withdrawals_node();
    // The deposit's evidence, as the log would hold it, relying on the movement.
    let theirs = Entry::Verified(VerifiedEntry {
        kind: VerifiedKind::Verified,
        who: segments_support::core(),
        what: What::Evidence {
            evidence: id("evidence-of-another-segment"),
            order: id(ORDER),
            segment: id(DEPOSIT),
            grade: EvidenceGrade::PublicRecord,
            whose: id(&node),
            rests_on: vec![m.unknown.unanswered.clone()],
            movement: Some(PublicMovement {
                network: id(&node),
                id: id("a-movement-of-another-segment"),
                node: None,
                read_by: MovementReader {
                    reader: id(&rutent_scenarios::sim::readers::reader_name(&node)),
                    version: rutent_contracts::router_api::Version::new(
                        rutent_scenarios::sim::readers::READER_VERSION,
                    )
                    .expect("a version"),
                },
                held: None,
            }),
            publisher: None,
        },
        when: When {
            at: m.core.clock.now().timestamp().expect("a time"),
            source: TimeSource::CoreClock,
        },
        outcome: Outcome::Observed {},
    });
    let forged_at = m.entries();
    m.core
        .log
        .borrow_mut()
        .entries
        .push((theirs, rutent_contracts::core_internal::Through::General));
    let (asked, entries) = (m.policy.asked, m.entries());
    let address = registered(&m.world);
    assert_eq!(
        m.confirm_done(
            &bob,
            (Resolved::Done, 1, &settled),
            &settled,
            &mut TiedTo {
                to: Some(address),
                movement: Some("a-movement-of-another-segment".to_owned()),
            }
        ),
        Err(ResolveError::Ungraded(None))
    );
    assert_eq!(m.policy.asked, asked, "policy is asked nothing");
    assert_eq!(m.entries(), entries, "nothing is appended");
    assert_eq!(m.decisions(), (1, 0, 0));
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    m.core
        .admitted_skipping(&m.world.catalogue, Some(forged_at))
        .expect("the log admits every entry Core appended");
}

/// Two people, as on another maker's statement: a confirmer of the reporter's party or login confirms nothing on the
/// provider's own statement either.
// verifies: REQ-AUZ-4, ADR-0011
#[test]
fn done_on_its_own_statement_by_the_reporters_party_or_login_is_refused() {
    let (mut m, _, settled) = reported_done_on_its_own();
    let mover = m.mover();
    let address = registered(&m.world);
    let (asked, entries) = (m.policy.asked, m.entries());
    assert_eq!(
        m.confirm_done(
            &staff(mover.party.as_str(), "carol"),
            (Resolved::Done, 1, &settled),
            &settled,
            &mut TiedTo::to(&address)
        ),
        Err(ResolveError::SameParty)
    );
    assert_eq!(
        m.confirm_done(
            &staff("desk-c", mover.acts.as_str()),
            (Resolved::Done, 1, &settled),
            &settled,
            &mut TiedTo::to(&address)
        ),
        Err(ResolveError::SameLogin)
    );
    m.nothing_since(asked, entries, &settled);
    m.admitted();
}

/// A statement the moving provider didn't make is not its own: another party's result about the segment, on which a
/// done was reported, confirms nothing when cited as the report's own evidence.
// verifies: REQ-AUZ-4
#[test]
fn done_on_another_providers_statement_cited_as_its_own_is_refused() {
    let mut m = silent_withdrawal();
    let bob = staff("desk-b", "bob");
    let others = m.others();
    let theirs = Stated::for_tests(others.receipt().clone(), Some(Resolved::Done));
    assert_eq!(
        m.report(Resolved::Done, &theirs),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let address = registered(&m.world);
    let (asked, entries) = (m.policy.asked, m.entries());
    let got = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &theirs),
        &theirs,
        &mut TiedTo::to(&address),
    );
    refused_as(&got, "NotTheProvidersOwn");
    m.nothing_since(asked, entries, &theirs);
    m.admitted();
}

/// A stuck resolution's move is confirmed on another maker's statement only: its done, on the deliverer's own result,
/// confirmed on that same result, stays refused, and nothing is appended.
// verifies: REQ-AUZ-4
#[test]
fn stuck_resolutions_done_confirmed_on_its_own_report_stays_refused() {
    let (alice, bob) = (staff("desk-a", "alice"), staff("desk-b", "bob"));
    let (world, mut core, mut stuck) = stuck_by_no_route();
    let mut policy = PermitsEveryStep::new(&core.log);
    let mut moves = Moves(Vec::new(), [Resolved::Unknown].into(), None);
    let first = decide(
        &mut core,
        &mut stuck,
        &mut policy,
        &alice,
        &back_to_origin(AMOUNT),
        evidence,
    )
    .unwrap();
    let Ok(Moved::CarriedOut {
        resolved: Resolved::Unknown,
        ..
    }) = moves_once(&mut core, &mut stuck, &mut policy, &mut moves, &first, &bob)
    else {
        panic!("unknown");
    };
    let (result, _) = results_after_the_resolution(&mut core);
    assert_eq!(
        known_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &bob,
            Resolved::Done,
            &result
        ),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    let (asked, entries) = (policy.asked, core.log.borrow().entries.len());
    assert_eq!(
        confirm_outcome(
            &mut core,
            &mut stuck,
            &mut policy,
            ORDER,
            &first,
            &alice,
            (Resolved::Done, 1, &result),
            &result
        ),
        Err(ResolveError::NoEvidence)
    );
    assert_eq!(
        (policy.asked, core.log.borrow().entries.len()),
        (asked, entries)
    );
    assert_eq!(outcome_decisions(&core), (1, 0));
    core.admitted(&world.catalogue)
        .expect("the log admits every entry");
}

/// Core stops between a permitted confirmation on the provider's own statement and the segment's result. Reopened from
/// the log, its stuck record finishes the confirmation without asking policy again, and re-checks the grade first: while
/// the registered account in force isn't the one the movement reached, nothing more is recorded; once it is, the segment
/// settles, the confirmation the one on the log. The test registers the old address back only as its own setup, to show
/// the re-check: the stuck-order runbook forbids registering the old address again as a recovery.
// verifies: REQ-AUZ-4, REQ-ORD-1, INV-8
#[test]
fn own_statement_confirmation_reopened_before_its_result_rechecks_and_finishes_without_policy() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let address = registered(&m.world);
    for _ in 0..rutent_core_orch::stuck::APPEND_TRIES {
        m.core
            .log
            .borrow_mut()
            .faults
            .push_back((On::Evidence, Fault::Unavailable));
    }
    assert!(matches!(
        m.confirm_done(
            &bob,
            (Resolved::Done, 1, &settled),
            &settled,
            &mut TiedTo::to(&address)
        ),
        Err(ResolveError::Append(_))
    ));
    assert_eq!(m.decisions(), (1, 1, 0), "permitted and on the log");
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    let history = segments_support::handing::recorded_with_receipts(&m.core);
    m.stuck = Stuck::reopened(
        &m.core.segments,
        &*m.core.clock,
        &history,
        &mut m.core.exposures,
    );
    let asked = m.policy.asked;
    // Re-checked: the account was registered anew in the meantime.
    m.world
        .catalogue
        .register_public_holding(
            &withdrawals_node(),
            rutent_scenarios::kit::OPERATOR_WALLET,
            "an-address-registered-since",
        )
        .expect("registered anew");
    let got = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &settled),
        &settled,
        &mut TiedTo::to(&address),
    );
    refused_as(&got, "NotToTheRegisteredAccount");
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    // Test setup only, to show the re-check: registered back as it was, the same confirmation finishes. The stuck-order
    // runbook doesn't allow this as a recovery; nobody registers the old address again.
    m.world
        .catalogue
        .register_public_holding(
            &withdrawals_node(),
            rutent_scenarios::kit::OPERATOR_WALLET,
            &address,
        )
        .expect("registered back");
    let confirmed = m.confirm_done(
        &bob,
        (Resolved::Done, 1, &settled),
        &settled,
        &mut TiedTo::to(&address),
    );
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(m.policy.asked, asked, "policy is asked nothing more");
    assert_eq!(m.decisions(), (1, 1, 0), "confirmed once");
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}, Outcome::Done {}]
    );
    m.admitted();
}

/// A report confirmed on another maker's statement reads as before, and a decline after a report is unchanged: it
/// settles nothing, and a new report stands in its place.
// verifies: REQ-AUZ-4
#[test]
fn decline_after_a_done_report_on_its_own_statement_is_unchanged() {
    let (mut m, bob, settled) = reported_done_on_its_own();
    let others = m.others();
    let declined = m.decline(&bob, (Resolved::Done, 1, &settled), &others);
    assert_eq!(declined, Ok(Moved::Declined { report: 1 }));
    assert_eq!(m.decisions(), (1, 0, 1));
    assert_eq!(
        results_of(&m.core, &m.unknown.effect),
        vec![Outcome::Unanswered {}]
    );
    // The declined report is confirmed by nothing, its own statement included.
    let address = registered(&m.world);
    assert_eq!(
        m.confirm_done(
            &bob,
            (Resolved::Done, 1, &settled),
            &settled,
            &mut TiedTo::to(&address)
        ),
        Err(ResolveError::ReportDeclined)
    );
    m.held();
    m.admitted();
}

// The same, graded through closing's own grading (`REQ-AUZ-4`) ------------------------------------------------------

/// The world's reader host, run beside Core as the deployment runs it, for each public network of the world, and Core's
/// own adapter over it, each reader checked at start-up (`T-020-60`), as `tests/closing.rs` builds them: closing's own
/// grading reads the withdrawal's movement through them.
fn readers_of(
    world: &World,
) -> (
    rutent_scenarios::sim::reader_service::ReaderService,
    rutent_core_orch::closing::Readers,
) {
    let networks = world.fleet.public_networks();
    let service = rutent_scenarios::sim::reader_service::ReaderService::start(
        &networks,
        &world.fleet.platform.world.reader_endpoints(),
        &rutent_scenarios::sim::readers::Plan::default(),
    )
    .expect("the reader host");
    let context = rutent_scenarios::assembly::context();
    let mut readers = rutent_core_orch::closing::Readers::new(
        rutent_core_orch::closing::readers::ReaderTls::new(
            service.ca_pem().as_bytes(),
            service.chain_pem().as_bytes(),
            service.key_pem().as_bytes(),
        )
        .expect("Core's side of the link"),
        context.deployment.clone(),
        context.protocol_versions(),
        Box::new(rutent_core_orch::snapshot::SystemClock),
    );
    readers.set_host(
        rutent_scenarios::sim::readers::HOST_SETTING,
        service.address(),
    );
    for network in &networks {
        readers.list(network);
        readers.check_at(
            network.network.as_str(),
            &rutent_core_orch::snapshot::SystemClock,
        );
    }
    (service, readers)
}

/// The withdrawal's movement as its node's network records it, by hand, since the simulated reserve delivers nothing
/// of a move it left unknown: the first movement of the on-chain transaction the reserve reports for the segment,
/// made to `to`, of `amount` of the route's asset. Closing's own grading reads it through the world's reader host.
struct Chain {
    network: String,
    hash: String,
    movement: String,
}

impl Chain {
    /// Records the movement on the withdrawal's network of `m`'s world.
    fn record(m: &mut Silent, to: &str, amount: &str) -> Self {
        let network = withdrawals_node();
        let hash = rutent_conformance::sim::public_hash(m.unknown.transaction.as_str());
        let movement = format!("{hash}:0");
        m.world
            .fleet
            .platform
            .world
            .network_mut(&network)
            .expect("the withdrawal's network")
            .record(
                rutent_evidence::MovementId::new(movement.clone()).expect("a movement id"),
                rutent_evidence::Movement {
                    destination: to.into(),
                    asset: "COP".into(),
                    amount: amount.into(),
                },
            )
            .expect("recorded");
        Chain {
            network,
            hash,
            movement,
        }
    }

    fn read_by(&self) -> rutent_contracts::core_internal::MovementReader {
        rutent_contracts::core_internal::MovementReader {
            reader: id(&rutent_scenarios::sim::readers::reader_name(&self.network)),
            version: rutent_contracts::router_api::Version::new(
                rutent_scenarios::sim::readers::READER_VERSION,
            )
            .expect("a version"),
        }
    }
}

/// No private node's books: the withdrawal leaves value at a public node.
struct NoBooks;

impl rutent_core_orch::closing::Books for NoBooks {
    fn recorded(
        &self,
        _node: &str,
        _transactions: &[Id],
    ) -> Option<rutent_core_orch::closing::Recorded> {
        None
    }
}

/// A silent withdrawal reported done on its provider's own settled answer, which names the movement on its node's
/// network as a public record (grade 1), its provider one that declares a public record: the report's evidence, and
/// the confirmer, of another party and login.
fn reported_done_on_its_own_public_record(
    to: Option<&str>,
) -> (
    Silent,
    rutent_contracts::core_internal::Actor,
    Stated,
    Chain,
) {
    // The settled outcome's figures, from a world of its own run to its end, built and dropped first: one pair of ends
    // per thread.
    let mut outcome = settled_withdrawal_outcome();
    let mut m = silent_withdrawal_in(World::two_parties_on_a_public_record());
    let to = to.map_or_else(|| registered(&m.world), str::to_owned);
    let amount = outcome["amount_out"]
        .as_str()
        .expect("an amount")
        .to_owned();
    let chain = Chain::record(&mut m, &to, &amount);
    outcome["evidence"] = serde_json::json!([{
        "by": chain.network,
        "grade": 1,
        "reference": chain.movement,
    }]);
    outcome["public_transaction"] = serde_json::json!({ "hash": chain.hash });
    let settled = m.word(Some(outcome));
    assert_eq!(settled.outcome(), Some(Resolved::Done));
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Ok(Moved::AwaitsConfirmation { report: 1 })
    );
    (m, staff("desk-b", "bob"), settled, chain)
}

impl Silent {
    /// Confirms the report done on `settled`, graded by closing's own grading through Core's own pass over the
    /// world's readers, with `closing` as Core's record across orders: what it came to, each question Core put to a
    /// reader meanwhile, and how often the grading was asked.
    fn confirm_done_on_the_chain(
        &mut self,
        who: &rutent_contracts::core_internal::Actor,
        settled: &Stated,
        closing: &mut rutent_core_orch::closing::Closing,
    ) -> (
        Result<Moved, ResolveError>,
        Vec<rutent_contracts::reader::Asked>,
        usize,
    ) {
        let catalogue = self.world.catalogue.clone();
        let (_service, readers) = readers_of(&self.world);
        let before = readers.put().len();
        let mut grading = Asking {
            inner: rutent_core_orch::closing::Evidenced {
                catalogue: &catalogue,
                records: rutent_core_orch::closing::Public::of(&readers),
                books: &NoBooks,
                closing,
            },
            asked: 0,
        };
        let got = self.confirm_done(who, (Resolved::Done, 1, settled), settled, &mut grading);
        let gradings = grading.asked;
        drop(grading);
        let asked = readers
            .put()
            .into_iter()
            .skip(before)
            .map(|put| put.asked)
            .collect();
        (got, asked, gradings)
    }

    /// The withdrawal's evidence entries, its confirmations, policy's permits and the effects' results the log holds.
    fn confirmation_trail(&self) -> (usize, usize, usize, usize) {
        (
            count(
                &self.core,
                |w| matches!(w, What::Evidence { segment, .. } if segment.as_str() == WITHDRAWAL),
            ),
            count(&self.core, |w| matches!(w, What::ConfirmOutcome { .. })),
            count(&self.core, |w| {
                matches!(w, What::Decide { .. } | What::Authorise { .. })
            }),
            count(&self.core, |w| matches!(w, What::Result { .. })),
        )
    }
}

/// The address each question for a movement Core put to a reader names as the one the movement reaches, in order.
fn movements_asked_to(questions: &[rutent_contracts::reader::Asked]) -> Vec<Option<String>> {
    questions
        .iter()
        .filter_map(|q| match q {
            rutent_contracts::reader::Asked::MovementOf { to, .. } => {
                Some(to.as_ref().map(|to| to.as_str().to_owned()))
            }
            _ => None,
        })
        .collect()
}

/// The movements Core asked a reader where they stand, in order: only ever one a reader tied to the segment first.
fn statuses_asked(questions: &[rutent_contracts::reader::Asked]) -> Vec<String> {
    questions
        .iter()
        .filter_map(|q| match q {
            rutent_contracts::reader::Asked::MovementStatus { movement } => {
                Some(movement.as_str().to_owned())
            }
            _ => None,
        })
        .collect()
}

/// Graded through closing's own grading, a done on the moving provider's own statement whose movement the network
/// records into the registered holding account of the node the route pays into is confirmed: closing ties the
/// movement at grade 1 and writes `held`, the segment settles on the report's own evidence, and the log admits it.
// verifies: REQ-AUZ-4, REQ-ORD-33, REQ-CAT-23
#[test]
fn done_on_its_own_public_record_into_the_registered_account_is_confirmed_through_closings_grading()
{
    let (mut m, bob, settled, chain) = reported_done_on_its_own_public_record(None);
    let mut closing = rutent_core_orch::closing::Closing::recorded(&m.core.recorded());
    let (confirmed, questions, gradings) =
        m.confirm_done_on_the_chain(&bob, &settled, &mut closing);
    assert_eq!(gradings, 1, "graded once");
    assert_eq!(
        movements_asked_to(&questions),
        vec![Some(registered(&m.world))],
        "one question, for the transfer into the registered account: {questions:?}"
    );
    assert_eq!(
        statuses_asked(&questions),
        vec![chain.movement.clone()],
        "the reader tied the movement: {questions:?}"
    );
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                result: Some(_),
                ..
            })
        ),
        "{confirmed:?}"
    );
    assert_eq!(m.decisions(), (1, 1, 0));
    assert_eq!(confirmed_with(&m.core), vec![settled.receipt().clone()]);
    let held = m
        .core
        .log
        .borrow()
        .records()
        .into_iter()
        .find_map(|(_, w)| match w {
            What::Evidence {
                segment,
                grade,
                movement: Some(movement),
                ..
            } if segment.as_str() == WITHDRAWAL => Some((*grade, movement.held.is_some())),
            _ => None,
        });
    assert_eq!(
        held,
        Some((
            rutent_contracts::provider_role::EvidenceGrade::PublicRecord,
            true
        )),
        "closing tied the movement at grade 1 into the registered account"
    );
    assert_eq!(
        count(&m.core, |w| matches!(
            w,
            What::Input { input } if matches!(input.observed, Observed::SegmentSettled { .. })
        )),
        1,
        "the segment settles"
    );
    m.admitted();
}

/// Graded through closing's own grading, the same amount and on-chain transaction to another address than the
/// registered one ties nothing: Core asks the network's reader for the transfer into the registered holding account, the
/// reader finds none, and closing finds no movement. The claim of a public record stands unchecked, below grade 1, so
/// the done is ungraded (`Ungraded(None)`): no evidence entry, no confirmation, no permit and no result is recorded,
/// policy is asked nothing, and the report stands. On the provider's own statement, ungraded can mean the value went
/// elsewhere; the operator compares the destination on the network with the registered account before any retry.
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_public_record_to_another_address_ties_nothing_and_is_ungraded_through_closings_grading()
 {
    let (mut m, bob, settled, _chain) =
        reported_done_on_its_own_public_record(Some("another-address-on-the-ledger"));
    let mut closing = rutent_core_orch::closing::Closing::recorded(&m.core.recorded());
    let (asked, trail) = (m.policy.asked, m.confirmation_trail());
    let (got, questions, gradings) = m.confirm_done_on_the_chain(&bob, &settled, &mut closing);
    assert_eq!(got, Err(ResolveError::Ungraded(None)));
    assert_eq!(gradings, 1, "graded once");
    assert_eq!(
        movements_asked_to(&questions),
        vec![Some(registered(&m.world))],
        "one question, for the transfer into the registered account: {questions:?}"
    );
    assert_eq!(
        statuses_asked(&questions),
        Vec::<String>::new(),
        "the reader tied nothing: {questions:?}"
    );
    assert_eq!(m.policy.asked, asked, "policy is asked nothing");
    assert_eq!(
        m.confirmation_trail(),
        trail,
        "no evidence entry, no confirmation, no permit and no result"
    );
    m.nothing_confirmed();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Err(ResolveError::AlreadyReported),
        "the report stands"
    );
    m.admitted();
}

/// Graded through closing's own grading, value that reached the account registered when it moved, an account registered
/// anew at another address before the done is confirmed: Core asks the reader for the transfer into the account in force
/// now, the reader ties nothing, and the done is ungraded (`Ungraded(None)`), never confirmed on the account it
/// replaced. No evidence entry, no confirmation, no permit and no result is recorded, policy is asked nothing, and the
/// report stands.
// verifies: REQ-AUZ-4, REQ-CAT-23
#[test]
fn done_on_its_own_public_record_into_an_account_registered_anew_since_is_ungraded_through_closings_grading()
 {
    let (mut m, bob, settled, _chain) = reported_done_on_its_own_public_record(None);
    let moved_to = registered(&m.world);
    m.world
        .catalogue
        .register_public_holding(
            &withdrawals_node(),
            rutent_scenarios::kit::OPERATOR_WALLET,
            "an-address-registered-since",
        )
        .expect("registered anew");
    assert_ne!(registered(&m.world), moved_to);
    let mut closing = rutent_core_orch::closing::Closing::recorded(&m.core.recorded());
    let (asked, trail) = (m.policy.asked, m.confirmation_trail());
    let (got, questions, gradings) = m.confirm_done_on_the_chain(&bob, &settled, &mut closing);
    assert_eq!(got, Err(ResolveError::Ungraded(None)));
    assert_eq!(gradings, 1, "graded once");
    assert_eq!(
        movements_asked_to(&questions),
        vec![Some("an-address-registered-since".to_owned())],
        "one question, for the transfer into the account in force now: {questions:?}"
    );
    assert_eq!(
        statuses_asked(&questions),
        Vec::<String>::new(),
        "the reader tied nothing: {questions:?}"
    );
    assert_eq!(m.policy.asked, asked, "policy is asked nothing");
    assert_eq!(
        m.confirmation_trail(),
        trail,
        "no evidence entry, no confirmation, no permit and no result"
    );
    m.nothing_confirmed();
    assert_eq!(
        m.report(Resolved::Done, &settled),
        Err(ResolveError::AlreadyReported),
        "the report stands"
    );
    m.admitted();
}

/// Graded through closing's own grading, a movement another segment already took backs nothing here: closing's own
/// record across orders (`Closing::free_for`, rebuilt from a log whose evidence names the movement for another order's
/// segment) leaves it untied, so the done is ungraded: no evidence entry, no confirmation, no permit and no result is recorded (the reads and questions asked may be on the log), and policy is asked nothing.
// verifies: REQ-AUZ-4, REQ-ORD-38
#[test]
fn done_on_its_own_public_record_on_a_movement_another_segment_took_is_ungraded_through_closings_grading()
 {
    use rutent_contracts::core_internal::{
        Entry, PublicMovement, TimeSource, VerifiedEntry, VerifiedKind, When,
    };
    let (mut m, bob, settled, chain) = reported_done_on_its_own_public_record(None);
    // Core's record across orders, as it stands after another order's segment took the movement.
    let mut taken = m.core.recorded();
    let (receipt, _) = taken.last().cloned().expect("an entry");
    taken.push((
        receipt.clone(),
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: segments_support::core(),
            what: What::Evidence {
                evidence: id("ev-another-order"),
                order: id("another-order"),
                segment: id("another-segment"),
                grade: rutent_contracts::provider_role::EvidenceGrade::PublicRecord,
                whose: id(&chain.network),
                rests_on: vec![receipt],
                movement: Some(PublicMovement {
                    network: id(&chain.network),
                    id: id(&chain.movement),
                    node: None,
                    read_by: chain.read_by(),
                    held: None,
                }),
                publisher: None,
            },
            when: When {
                at: m.core.clock.now().timestamp().expect("a time"),
                source: TimeSource::CoreClock,
            },
            outcome: Outcome::Done {},
        }),
    ));
    let mut closing = rutent_core_orch::closing::Closing::recorded(&taken);
    assert_eq!(
        closing.evidences(&chain.network, &chain.movement),
        Some(("another-order", "another-segment"))
    );
    let (asked, entries) = (m.policy.asked, m.entries());
    let (got, questions, gradings) = m.confirm_done_on_the_chain(&bob, &settled, &mut closing);
    assert_eq!(got, Err(ResolveError::Ungraded(None)));
    assert_eq!(gradings, 1, "graded once");
    assert_eq!(
        movements_asked_to(&questions),
        vec![Some(registered(&m.world))],
        "one question, for the transfer into the registered account: {questions:?}"
    );
    // The reader did return the movement: Core asks where a movement stands only once a reader tied it.
    assert_eq!(
        statuses_asked(&questions),
        vec![chain.movement.clone()],
        "the reader tied the movement: {questions:?}"
    );
    m.nothing_since(asked, entries, &settled);
    // On Core's record without the other segment's evidence, the same confirmation over the same reader is confirmed:
    // the refusal comes only from the movement being taken.
    let mut untaken = rutent_core_orch::closing::Closing::recorded(&m.core.recorded());
    let (confirmed, _, _) = m.confirm_done_on_the_chain(&bob, &settled, &mut untaken);
    assert!(
        matches!(
            confirmed,
            Ok(Moved::CarriedOut {
                resolved: Resolved::Done,
                ..
            })
        ),
        "{confirmed:?}"
    );
    m.admitted();
}
