//! The reserve's start of a route handed on (Shape A, `REQ-ORD-40`, `REQ-ORD-43`), as the log holds it: what a
//! restarted Core proves again from a `reserve_start`, and what it rebuilds of one from the log alone after a done
//! hand-on (`F4`). The histories are the log contract's own fixture, so the two read the same entries.

use rutent_contracts::core_internal::{Entry, Outcome, Receipt, Role, What};
use rutent_core_orch::hand_on::{HandOn, reserve_started_in_the_log};
use rutent_core_orch::segments::Segments;
use serde_json::{Value, json};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../contracts/core-internal/fixtures/admission/",
    "handed-on-route-starts-on-its-holding-record--a-reserve-start-and-the-reserves-own-first-move.json"
);

/// The fixture's history as the log holds it: each entry with its receipt.
fn fixture() -> Vec<Value> {
    let text = std::fs::read_to_string(FIXTURE).expect("the fixture");
    let whole: Value = serde_json::from_str(&text).expect("json");
    whole["history"].as_array().expect("a history").clone()
}

fn read(history: &[Value]) -> Vec<(Receipt, Entry)> {
    history
        .iter()
        .map(|item| {
            (
                serde_json::from_value(item["receipt"].clone()).expect("a receipt"),
                serde_json::from_value(item["entry"].clone()).expect("an entry"),
            )
        })
        .collect()
}

fn entries(history: &[Value]) -> Vec<Entry> {
    read(history).into_iter().map(|(_, e)| e).collect()
}

fn position_of(history: &[Value], call: &str) -> usize {
    history
        .iter()
        .position(|item| item["entry"]["what"]["call"] == call)
        .unwrap_or_else(|| panic!("no {call}"))
}

/// The history up to the reserve's answer, with the operator's question the answer follows, as a run writes them.
fn answered() -> Vec<Value> {
    let mut history = fixture();
    let start = position_of(&history, "reserve_start");
    history.truncate(start);
    let record = history.len() - 1;
    let mut question = history
        .iter()
        .find(|i| {
            i["entry"]["kind"] == "stated" && i["entry"]["attribution"]["who"]["acts"] == "operator"
        })
        .expect("an operator's question")
        .clone();
    question["entry"]["about"] = json!({ "order": "ord-2", "transaction": "tx-hand-1" });
    question["receipt"]["index"] = json!(429);
    history.insert(record, question);
    history
}

/// A `reserve_start` is proven again once, as Core's own observed entry of a linked order opened for the hand-on, at
/// the node and by the reserve the route starts with, and nothing else is: another's entry, a refusal's, another node
/// or another reserve proves nothing.
// verifies: REQ-ORD-43, REQ-ORD-40
#[test]
fn recover_starts_proves_a_reserve_start_once_and_refuses_what_is_not_cores() {
    let history = fixture();
    let all = entries(&history);
    assert_eq!(HandOn::recover_starts(&mut Segments::new(), &all), 1);
    // Once for the order, however often the log repeats it.
    let start = position_of(&history, "reserve_start");
    let mut twice = history.clone();
    twice.push(history[start].clone());
    assert_eq!(
        HandOn::recover_starts(&mut Segments::new(), &entries(&twice)),
        1
    );
    let altered = |change: &dyn Fn(&mut Value)| {
        let mut changed = history.clone();
        change(&mut changed[start]["entry"]);
        entries(&changed)
    };
    for (why, entries) in [
        (
            "not Core's own entry",
            altered(&|e| e["who"]["role"] = json!("provider")),
        ),
        (
            "another node",
            altered(&|e| e["what"]["node"] = json!("elsewhere")),
        ),
        (
            "another reserve",
            altered(&|e| e["what"]["reserve"] = json!("another-reserve")),
        ),
        (
            "another order handed on from",
            altered(&|e| e["what"]["handed_on_from"] = json!("ord-9")),
        ),
    ] {
        assert_eq!(
            HandOn::recover_starts(&mut Segments::new(), &entries),
            0,
            "{why}"
        );
    }
    // Sanity of the reading: the entry is Core's, observed.
    let Entry::Verified(v) = &all[start] else {
        panic!("a verified entry");
    };
    assert!(matches!(v.what, What::ReserveStart { .. }));
    assert_eq!(v.who.role, Role::Core);
    assert!(matches!(v.outcome, Outcome::Observed {}));
}

/// After a done hand-on, the start is rebuilt from the log alone: its effect, the question that follows it, the
/// reserve's own answer under that question's transaction, and the `segment_settled` that brought the value there. No
/// catalogue and no declaration is read, so a cut after the done result, with the owner's declaration since dropped,
/// still writes the start.
// verifies: REQ-ORD-43, REQ-ORD-40, INV-5
#[test]
fn a_cut_after_done_with_the_owners_declaration_dropped_still_writes_the_start() {
    let history = answered();
    let read = read(&history);
    let effect = read
        .iter()
        .enumerate()
        .rfind(|(i, (_, e))| {
            *i <= history.len()
                && matches!(e, Entry::Verified(v) if matches!(&v.what, What::Effect {
                    action: rutent_contracts::core_internal::Action::ResolveStuck {
                        resolution: rutent_contracts::core_internal::Resolution::HandOn { .. }, ..
                    }, ..
                }))
        })
        .map(|(_, (r, _))| r.clone())
        .expect("a hand-on effect");
    let _ = effect;
    let rebuilt = reserve_started_in_the_log(&read, &effect).expect("rebuilt from the log alone");
    assert_eq!(rebuilt.reserve.as_str(), "us-bank");
    assert_eq!(rebuilt.linked.as_str(), "ord-2");
    assert_eq!(rebuilt.from.as_str(), "ord-1");
    assert_eq!(rebuilt.part.as_str(), "p3");
    assert_eq!(rebuilt.node.as_str(), "ledger-in");
    // The record is the answer that follows the question, and the effect is the one asked about.
    let (answer, _) = read
        .iter()
        .rfind(|(_, e)| matches!(e, Entry::Stated(s) if s.about.as_ref().and_then(|a| a.transaction.as_ref()).map(|t| t.as_str()) == Some("tx-hand-1")
            && matches!(&s.attribution, rutent_contracts::core_internal::Attribution::Verified { who } if who.acts.as_str() == "us-bank")))
        .map(|(r, e)| (r.clone(), e.clone()))
        .expect("the answer");
    assert_eq!(rebuilt.record, answer);
    assert_eq!(rebuilt.effect, effect);
    // And with no question, no answer is bound to this effect: nothing is rebuilt.
    let mut unasked = history.clone();
    unasked.retain(|i| {
        i["entry"]["about"]["transaction"] != "tx-hand-1"
            || i["entry"]["attribution"]["who"]["acts"] != "operator"
    });
    assert!(reserve_started_in_the_log(&self::read(&unasked), &effect).is_none());
}

/// An earlier effect of the same linked order that was refused leaves its own question and answer in the log; the
/// start is built on the answer bound to the question of the effect that was done, by its transaction, never on the
/// refusal that came first.
// verifies: REQ-ORD-43, REQ-ORD-40, INV-5
#[test]
fn refused_then_started_on_the_same_linked_order_rebuilds_from_the_bound_answer() {
    let mut history = answered();
    // The first effect of the linked order failed: its own question and its refusal, under another transaction.
    let last_effect = history
        .iter()
        .rposition(|i| i["entry"]["what"]["call"] == "effect")
        .expect("the hand-on effect");
    let done_result = history
        .iter()
        .rposition(|i| i["entry"]["what"]["call"] == "result")
        .expect("its result");
    let mut earlier: Vec<Value> = Vec::new();
    let mut effect = history[last_effect].clone();
    effect["entry"]["what"]["action"]["transaction"] = json!("tx-refused");
    let mut result = history[done_result].clone();
    result["entry"]["outcome"] = json!({ "status": "failed" });
    result["entry"]["what"]["effect"] = effect["receipt"].clone();
    let mut question = history
        .iter()
        .find(|i| {
            i["entry"]["attribution"]["who"]["acts"] == "operator"
                && i["entry"]["about"]["order"] == "ord-2"
        })
        .expect("the question")
        .clone();
    question["entry"]["about"]["transaction"] = json!("tx-refused");
    let mut refusal = history
        .iter()
        .find(|i| {
            i["entry"]["attribution"]["who"]["acts"] == "us-bank"
                && i["entry"]["about"]["order"] == "ord-2"
        })
        .expect("the answer")
        .clone();
    refusal["entry"]["about"]["transaction"] = json!("tx-refused");
    // The refused effect is a different entry from the done one.
    effect["receipt"]["index"] = json!(1);
    result["receipt"]["index"] = json!(2);
    question["receipt"]["index"] = json!(3);
    refusal["receipt"]["index"] = json!(4);
    result["entry"]["what"]["effect"] = effect["receipt"].clone();
    earlier.extend([effect, result, question, refusal]);
    history.splice(last_effect..last_effect, earlier);
    let read = read(&history);
    // The done effect: the last hand-on effect.
    let done = read
        .iter()
        .rfind(|(_, e)| {
            matches!(e, Entry::Verified(v) if matches!(&v.what, What::Effect {
                action: rutent_contracts::core_internal::Action::ResolveStuck {
                    resolution: rutent_contracts::core_internal::Resolution::HandOn { .. }, ..
                }, ..
            }))
        })
        .map(|(r, _)| r.clone())
        .expect("the done effect");
    let rebuilt = reserve_started_in_the_log(&read, &done).expect("rebuilt");
    // The record is the answer under the done effect's question, after it: the last answer of the reserve.
    let last_answer = read
        .iter()
        .rfind(|(_, e)| matches!(e, Entry::Stated(s) if matches!(&s.attribution,
            rutent_contracts::core_internal::Attribution::Verified { who } if who.acts.as_str() == "us-bank")
            && s.about.as_ref().and_then(|a| a.transaction.as_ref()).map(|t| t.as_str()) == Some("tx-hand-1")))
        .map(|(r, _)| r.clone())
        .expect("the answer");
    assert_eq!(rebuilt.record, last_answer);
    assert_eq!(rebuilt.effect, done);
}
