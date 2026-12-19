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

/// The seconds the clock moves on between the kill and the first restart. Timed from the reopening's clock instead of
/// the logged start, a segment would be declared stuck this many whole seconds late.
const BEFORE: u64 = DECLARED;

/// An order killed after its effect's entry and before the begin, so its segment is carried when Core restarts, the
/// clock advanced by [`BEFORE`] first, then restarted with `unread` planted. Answers the scenario, Core as reopened,
/// the order and its part.
fn reopened_with(request: &str, unread: Unread) -> (Scenario, Core, Id, Id) {
    reopened_with_operator(request, unread, true)
}

/// [`reopened_with`], the operator's channel reachable or not at the first reopening.
fn reopened_with_operator(
    request: &str,
    unread: Unread,
    reachable: bool,
) -> (Scenario, Core, Id, Id) {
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
    core.advance(BEFORE);
    core.operator_unreachable(!reachable);
    let core = scenario.restart(core, seed, &mut Reference);
    let part = core.part_of(&order).expect("a part");
    (scenario, core, order, part)
}

/// Core restarted once more, the planted fault still in force on its disk.
fn restarted_again(scenario: &Scenario, core: Core) -> Core {
    scenario.restart(core, 1, &mut Reference)
}

/// The log's `segment_not_read` raises about `order`, each with its receipt-citing JSON, its outcome and its entry's
/// kind: only the verified ones, as the log holds them.
fn logged_raises(core: &Core, order: &Id) -> Vec<Value> {
    core.log()
        .entries()
        .iter()
        .map(|(_, e)| serde_json::to_value(e).expect("JSON"))
        .filter(|e| {
            e["kind"] == "verified"
                && e["what"]["call"] == "raise"
                && e["what"]["raise"]["difference"]["kind"] == "segment_not_read"
                && e["what"]["raise"]["difference"]["order"] == order.as_str()
        })
        .collect()
}

/// The log's `stuck_call` entries about `order`'s parts.
fn stuck_calls(core: &Core, order: &Id) -> Vec<Value> {
    core.log()
        .entries()
        .iter()
        .map(|(_, e)| serde_json::to_value(e).expect("JSON"))
        .filter(|e| {
            e["kind"] == "verified"
                && e["what"]["call"] == "stuck_call"
                && e["what"]["order"] == order.as_str()
        })
        .map(|e| e["what"].clone())
        .collect()
}

/// The log holds exactly one verified `segment_not_read` raise for the segment, citing its start effect's receipt, done.
fn assert_logged_once(core: &Core, order: &Id, part: &Id, why: &str) {
    let raises = logged_raises(core, order);
    assert_eq!(
        raises.len(),
        1,
        "the log holds one segment_not_read raise for the segment: {raises:?}"
    );
    let raise = &raises[0];
    assert_eq!(raise["outcome"]["status"], "done", "it was delivered");
    let difference = &raise["what"]["raise"]["difference"];
    assert_eq!(difference["part"], part.as_str());
    assert_eq!(difference["why"], why);
    let effect: Vec<Value> = core
        .log()
        .entries()
        .iter()
        .filter(|(_, e)| {
            let e = serde_json::to_value(e).expect("JSON");
            e["kind"] == "verified" && e["what"]["action"]["order"] == order.as_str()
        })
        .map(|(r, _)| serde_json::to_value(r).expect("JSON"))
        .collect();
    assert_eq!(
        raise["what"]["raise"]["cites"].as_array().map(Vec::len),
        Some(1),
        "it cites one entry"
    );
    assert!(
        effect.contains(&raise["what"]["raise"]["cites"][0]),
        "it cites the segment's effect receipt"
    );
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
    let (scenario, mut core, order, part) =
        reopened_with("req-unread-operation", Unread::Operation);
    assert_told(&core, &order, &part, "statement_not_read");
    let told_first = told_unread(&core, &order).len();

    // Time before the restart counts as time after it. The effect was logged at the whole second after the clock read
    // when it was written (a log's timestamp rounds up), so `bound` seconds from that stamp are `bound + 1` seconds on
    // from here: until then the part isn't stuck, not even at exactly its bound, and one second past it, it is.
    // `BEFORE` of it passed before the restart: timed from the reopening's clock, the part would be declared stuck
    // `BEFORE` seconds late, which this test fails by whole seconds.
    core.advance(bound - BEFORE);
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

    // A second restart: the segment is still unread, and the notice is not raised, delivered or logged again.
    let mut core = restarted_again(&scenario, core);
    ticked(&mut core);
    assert_eq!(
        told_first + told_unread(&core, &order).len(),
        1,
        "one notice delivered for the segment across both restarts"
    );
    assert_eq!(
        declared_over_time(&core, &order),
        1,
        "stuck_declared is still recorded once"
    );
    assert_logged_once(&core, &order, &part, "statement_not_read");
}

/// A segment whose start effect's logged time can't be read either: nothing it can time the segment from, and the
/// reopening's clock is never taken for one. The operator is told at the reopening and the part is declared stuck at
/// once, with no time passed.
// verifies: REQ-ORD-29
#[test]
fn a_segment_unread_for_its_start_is_raised_at_the_reopening_and_declared_stuck_at_once() {
    let (scenario, mut core, order, part) =
        reopened_with("req-unread-start-restart", Unread::Start);
    assert_told(&core, &order, &part, "start_not_timed");
    let told_first = told_unread(&core, &order).len();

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
    // No start could be read, so the hold was never measured: the call's `held_seconds` is the stand-in the code
    // records, the least value over the bound (twice the figure, plus one), not an observed time.
    let calls = stuck_calls(&core, &order);
    assert_eq!(calls.len(), 1, "one stuck_call for the part: {calls:?}");
    let figure = calls[0]["figure_seconds"].as_u64().expect("a figure");
    assert_eq!(figure, DECLARED, "the figure is the advertised time");
    assert_eq!(
        calls[0]["held_seconds"].as_u64(),
        Some(figure * 2 + 1),
        "held_seconds is the least value over the bound, not a measured hold"
    );
    core.notify().expect("the notices read the log");
    assert_eq!(
        changes(&core.notices_to(&core.operator_receiver(), &order)).last(),
        Some(&("stuck_declared".to_owned(), OrderState::Stuck)),
        "the operator is warned of the stuck part"
    );
    // A second restart: the notice is not raised, delivered or logged again, and the part is not declared again.
    let mut core = restarted_again(&scenario, core);
    ticked(&mut core);
    assert_eq!(
        told_first + told_unread(&core, &order).len(),
        1,
        "one notice delivered for the segment across both restarts"
    );
    assert_eq!(
        declared_over_time(&core, &order),
        1,
        "stuck_declared is still recorded once"
    );
    assert_logged_once(&core, &order, &part, "start_not_timed");
}

/// A raise recorded as not delivered (the operator's channel took nothing) is raised again at the next reopening; one
/// delivered is not raised again after that.
// verifies: REQ-ORD-29
#[test]
fn a_raise_recorded_as_not_delivered_is_raised_again_at_the_next_reopening() {
    let (scenario, core, order, part) =
        reopened_with_operator("req-unread-undelivered", Unread::Start, false);
    assert!(
        told_unread(&core, &order).is_empty(),
        "nothing reached the operator at the first reopening"
    );
    let raises = logged_raises(&core, &order);
    assert_eq!(raises.len(), 1, "the raise is recorded: {raises:?}");
    assert_eq!(
        raises[0]["outcome"]["status"], "failed",
        "recorded as not delivered"
    );

    // The channel is back: the next reopening raises the segment again, delivered.
    core.operator_unreachable(false);
    let core = restarted_again(&scenario, core);
    assert_told(&core, &order, &part, "start_not_timed");
    let raises = logged_raises(&core, &order);
    assert_eq!(raises.len(), 2, "one failed and one done: {raises:?}");
    assert_eq!(raises[1]["outcome"]["status"], "done");

    // Delivered now, so a third reopening raises nothing more.
    let core = restarted_again(&scenario, core);
    assert!(
        told_unread(&core, &order).is_empty(),
        "no notice at the third reopening"
    );
    assert_eq!(
        logged_raises(&core, &order).len(),
        2,
        "the log is as it was"
    );
}
