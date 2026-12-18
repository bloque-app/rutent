//! A segment a reopened Core holds unread is timed, declared stuck and raised (`REQ-ORD-29`, public issue #706). When
//! the reopening can't read back a segment's record, operation or start effect, the segment is held: never handed over
//! again, and counted in the value in flight. That hold must not be silent. The reopening tells the operator, with a
//! delivered notice naming the order, the part and why the segment is unread, and the stuck watch times the segment from
//! its start effect's logged time where that can be read, and declares it stuck at once where it can't (never from the
//! reopening's own clock). The tuple has no settlement history, so its bound is twice the advertised time
//! ([`DECLARED`]).

mod failure_support;

use failure_support::{changes, observed};
use rutent_contracts::core_internal::Entry;
use rutent_contracts::provider_role::OPERATION_SHAPE;
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::{Observed, OrderState, StuckReason};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, Staged};
use rutent_scenarios::harness::{Given, Scenario, Step};
use rutent_scenarios::kit::{self, AMOUNT, DECLARED};
use serde_json::Value;

/// How a segment's record, operation or start can fail to be read back.
#[derive(Clone, Copy)]
enum Unread {
    /// Its start effect's logged time reads; the signed operation kept behind its question does not.
    Operation,
    /// Its start effect's logged time doesn't read either.
    Start,
}

/// An order killed after its effect's entry and before the begin, so its segment is carried when Core restarts, then
/// restarted with `unread` planted. Answers Core as reopened, the order and its part.
fn reopened_with(request: &str, unread: Unread) -> (Core, Id, Id) {
    let seed = 1;
    let scenario = Scenario::new(
        "unread segment across a restart",
        "AC-28",
        Given::one_reserve(Staged::AtOnce),
    )
    .when(Step::Order {
        request: request.to_owned(),
        amount: AMOUNT.to_owned(),
    });
    let (mut core, orders) = scenario.core(seed, &mut Reference);
    let order = orders[0].clone();
    core.faults.crash_before_begin = Some(0);
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| core.tick()));
    assert!(killed.is_err(), "the planted kill fell");
    match unread {
        Unread::Operation => {
            // Every signed operation Core kept for the order's segment, so none of them reads back.
            let entries = core.log().entries().to_vec();
            let questions: Vec<_> = entries
                .iter()
                .filter_map(|(_, e)| match e {
                    Entry::Stated(s)
                        if s.what.statement.as_str() == OPERATION_SHAPE
                            && s.about
                                .as_ref()
                                .is_some_and(|a| a.order.as_ref() == Some(&order)) =>
                    {
                        Some(s.commitment.clone())
                    }
                    _ => None,
                })
                .collect();
            assert!(
                !questions.is_empty(),
                "the operation's question is in the log"
            );
            for question in &questions {
                core.unreadable_on_reopen(question);
            }
        }
        Unread::Start => core.starts_unreadable_on_reopen(),
    }
    let core = scenario.restart(core, seed, &mut Reference);
    let part = core.part_of(&order).expect("a part");
    (core, order, part)
}

/// The raises the operator was delivered about `order`'s unread segments, as the JSON the contract writes them in.
fn told_unread(core: &Core, order: &Id) -> Vec<Value> {
    core.raised()
        .into_iter()
        .map(|raise| serde_json::to_value(raise.difference).expect("JSON"))
        .filter(|d| d["kind"] == "segment_not_read" && d["order"] == order.as_str())
        .collect()
}

fn declared_over_time(core: &Core, order: &Id) -> usize {
    observed(core, order)
        .into_iter()
        .filter(|o| {
            matches!(
                o,
                Observed::StuckDeclared {
                    reason: StuckReason::OverTime
                }
            )
        })
        .count()
}

fn ticked(core: &mut Core) {
    for _ in 0..3 {
        core.tick();
        core.flush().expect("the state machine");
    }
}

fn state_of(core: &mut Core, order: &Id) -> Value {
    serde_json::to_value(
        core.status(&kit::customer(), order)
            .expect("followed")
            .state,
    )
    .expect("JSON")
}

/// The raise the reopening owes the operator for an unread segment: a delivered notice naming the order, the part and
/// why, once for the segment.
fn assert_told(core: &Core, order: &Id, part: &Id, why: &str) {
    let told = told_unread(core, order);
    assert_eq!(
        told.len(),
        1,
        "the operator was delivered one notice for the unread segment: {told:?}"
    );
    assert_eq!(told[0]["part"], part.as_str(), "it names the part");
    assert_eq!(told[0]["why"], why, "it says why the segment is unread");
}

/// A segment whose operation can't be read back, its start effect's logged time readable: the operator is told at the
/// reopening, the segment is timed from the logged time (not the reopening's), is not stuck at exactly its bound and is
/// declared stuck, once, just past it.
// verifies: REQ-ORD-29
#[test]
fn a_segment_unread_for_its_operation_is_raised_at_the_reopening_and_timed_from_its_logged_start() {
    let bound = 2 * DECLARED;
    let (mut core, order, part) = reopened_with("req-unread-operation", Unread::Operation);
    assert_told(&core, &order, &part, "statement_not_read");

    // Time before the restart counts as time after it. The effect was logged at the whole second after the clock read
    // when it was written (a log's timestamp rounds up), so `bound` seconds from that stamp are `bound + 1` seconds on
    // from here: until then the part isn't stuck, not even at exactly its bound, and one second past it, it is.
    core.advance(bound);
    ticked(&mut core);
    assert!(
        !core.is_stuck(&order, &part),
        "not stuck short of its bound"
    );
    core.advance(1);
    ticked(&mut core);
    assert!(
        !core.is_stuck(&order, &part),
        "not stuck at exactly its bound from the logged time"
    );
    assert_eq!(declared_over_time(&core, &order), 0, "nothing declared yet");
    core.advance(1);
    ticked(&mut core);
    assert!(core.is_stuck(&order, &part), "stuck just past its bound");
    assert_eq!(
        state_of(&mut core, &order),
        "stuck",
        "the order's state is stuck"
    );
    assert_eq!(
        declared_over_time(&core, &order),
        1,
        "stuck_declared / over_time is recorded once for the part"
    );
    core.notify().expect("the notices read the log");
    assert_eq!(
        changes(&core.notices_to(&core.operator_receiver(), &order)).last(),
        Some(&("stuck_declared".to_owned(), OrderState::Stuck)),
        "the operator is warned of the stuck part"
    );
    assert_eq!(
        told_unread(&core, &order).len(),
        1,
        "and the unread segment was raised once only"
    );
}

/// A segment whose start effect's logged time can't be read either: nothing it can time the segment from, and the
/// reopening's clock is never taken for one. The operator is told at the reopening and the part is declared stuck at
/// once, with no time passed.
// verifies: REQ-ORD-29
#[test]
fn a_segment_unread_for_its_start_is_raised_at_the_reopening_and_declared_stuck_at_once() {
    let (mut core, order, part) = reopened_with("req-unread-start-restart", Unread::Start);
    assert_told(&core, &order, &part, "start_not_timed");

    ticked(&mut core);
    assert!(core.is_stuck(&order, &part), "stuck at once");
    assert_eq!(
        state_of(&mut core, &order),
        "stuck",
        "the order's state is stuck"
    );
    assert_eq!(
        declared_over_time(&core, &order),
        1,
        "stuck_declared / over_time is recorded once for the part"
    );
    core.notify().expect("the notices read the log");
    assert_eq!(
        changes(&core.notices_to(&core.operator_receiver(), &order)).last(),
        Some(&("stuck_declared".to_owned(), OrderState::Stuck)),
        "the operator is warned of the stuck part"
    );
}
