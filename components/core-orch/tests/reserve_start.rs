//! The reserve's start of a route handed on (Shape A, `REQ-ORD-40`, `REQ-ORD-43`), as the log holds it: what a
//! restarted Core proves again from a `reserve_start`, and what it rebuilds of one from the log alone after a done
//! hand-on (`F4`). The histories are the log contract's own fixture, so the two read the same entries.

use rutent_contracts::core_internal::{Entry, Outcome, Receipt, Role, What};
use rutent_core_orch::hand_on::{HandOn, reserve_started_in_the_log};
use rutent_core_orch::segments::Segments;
use serde_json::{Value, json};

mod snapshot_support;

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

/// The history up to the reserve's answer, as a run writes it: the hand-on's effect, the operator's question about the
/// linked order, the reserve's answer, and then the effect's done result.
fn answered() -> Vec<Value> {
    let mut history = fixture();
    let start = position_of(&history, "reserve_start");
    history.truncate(start);
    let answer = history.len() - 1;
    let mut question = history
        .iter()
        .find(|i| {
            i["entry"]["kind"] == "stated" && i["entry"]["attribution"]["who"]["acts"] == "operator"
        })
        .expect("an operator's question")
        .clone();
    question["entry"]["about"] = json!({ "order": "ord-2", "transaction": "tx-hand-1" });
    question["receipt"]["index"] = json!(429);
    question["entry"]["commitment"]["value"] = json!("a1".repeat(32));
    history[answer]["entry"]["commitment"]["value"] = json!("a2".repeat(32));
    // The effect, then its question, the answer, and its result, which closes the effect.
    let effect = history
        .iter()
        .rposition(|i| i["entry"]["what"]["call"] == "effect")
        .expect("the hand-on's effect");
    let result = history
        .iter()
        .position(|i| {
            i["entry"]["what"]["call"] == "result"
                && i["entry"]["outcome"]["status"] == "done"
                && i["entry"]["what"]["effect"] == history[effect]["receipt"]
        })
        .expect("its done result");
    let result = history.remove(result);
    let answer = history
        .iter()
        .position(|i| i["receipt"]["index"] == 430)
        .expect("the answer");
    history.insert(effect + 1, question);
    let answer = answer + 1;
    history.insert(answer + 1, result);
    history
}

/// The operator, who makes the question.
const OPERATOR: &str = "operator";

/// The statements the log's two entries commit to: the operator's question and the reserve's answer, as the evidence
/// store keeps them, each by its commitment.
struct Store(std::collections::BTreeMap<String, Vec<u8>>);

impl Store {
    fn kept(&mut self, digest: &rutent_contracts::module_interface::Digest) -> Option<Vec<u8>> {
        self.0.get(digest.value.as_str()).cloned()
    }
}

fn valid(name: &str) -> Value {
    let path = format!(
        "{}/../../contracts/provider-role/fixtures/valid/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("a fixture")).expect("json")
}

/// The question the fixture's hand-on asked: the operator's `hand_on_start`, of the part's value at the node, under
/// the transaction the log's question names.
fn question() -> Value {
    let mut q = valid("operation-hand-on-start");
    q["maker"] = json!(OPERATOR);
    q["statement"]["transaction"] = json!("tx-hand-1");
    q["statement"]["provider"] = json!("us-bank");
    q["statement"]["node"] = json!("ledger-in");
    q["statement"]["from_order"] = json!("ord-1");
    q["statement"]["to_order"] = json!("ord-2");
    q
}

/// The reserve's started answer to [`question`], its record repeating the question's fields.
fn started() -> Value {
    let q = question();
    let mut a = valid("result-hand-on-start-started");
    a["maker"] = json!("us-bank");
    a["statement"]["transaction"] = json!("tx-hand-1");
    let record = &mut a["statement"]["outcome"]["record"];
    record["maker"] = json!("us-bank");
    for field in [
        "transaction",
        "provider",
        "node",
        "asset",
        "amount",
        "from_order",
        "into",
        "to_order",
    ] {
        record["statement"][field] = q["statement"][field].clone();
    }
    a
}

fn refused() -> Value {
    let mut a = started();
    a["statement"]["outcome"] = json!({ "status": "refused", "refusal": { "class": "not_held" } });
    a
}

/// What the log's question and answer commit to.
fn store(question: &Value, answer: &Value) -> Store {
    let bytes = |v: &Value| serde_json::to_vec(v).expect("bytes");
    Store(
        [
            ("a1".repeat(32), bytes(question)),
            ("a2".repeat(32), bytes(answer)),
        ]
        .into_iter()
        .collect(),
    )
}

fn operator() -> rutent_contracts::router_api::Id {
    rutent_contracts::router_api::Id::new(OPERATOR).expect("an id")
}

/// The effect of the hand-on the history was written for.
fn hand_on_effect(read: &[(Receipt, Entry)]) -> Receipt {
    read.iter()
        .rfind(|(_, e)| {
            matches!(e, Entry::Verified(v) if matches!(&v.what, What::Effect {
                action: rutent_contracts::core_internal::Action::ResolveStuck {
                    resolution: rutent_contracts::core_internal::Resolution::HandOn { .. }, ..
                }, ..
            }))
        })
        .map(|(r, _)| r.clone())
        .expect("a hand-on effect")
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

/// After a done hand-on, the start is rebuilt from the log and the evidence it commits to: its effect, the operator's
/// question that follows it and comes before its result, the reserve's own answer under that question's transaction,
/// held to the question by `check_hand_on_start_answer` and a `started` one, and the `segment_settled` that brought the
/// value there. No catalogue and no declaration is read, so a cut after the done result, with the owner's declaration
/// since dropped, still writes the start, from the answer's own maker.
// verifies: REQ-ORD-43, REQ-ORD-40, INV-5
#[test]
fn a_cut_after_done_with_the_owners_declaration_dropped_still_writes_the_start() {
    let history = answered();
    let read = read(&history);
    let effect = hand_on_effect(&read);
    let mut kept = store(&question(), &started());
    let rebuilt = reserve_started_in_the_log(&read, &operator(), &mut |d| kept.kept(d), &effect)
        .expect("rebuilt from the log and its evidence");
    assert_eq!(rebuilt.reserve.as_str(), "us-bank");
    assert_eq!(rebuilt.linked.as_str(), "ord-2");
    assert_eq!(rebuilt.from.as_str(), "ord-1");
    assert_eq!(rebuilt.part.as_str(), "p3");
    assert_eq!(rebuilt.node.as_str(), "ledger-in");
    assert_eq!(
        rebuilt.publisher.as_str(),
        "us-bank",
        "the answer's own maker"
    );
    // The record is the answer that follows the question, and the effect is the one asked about.
    let answer = read
        .iter()
        .rfind(|(_, e)| matches!(e, Entry::Stated(s) if s.about.as_ref().and_then(|a| a.transaction.as_ref()).map(|t| t.as_str()) == Some("tx-hand-1")
            && matches!(&s.attribution, rutent_contracts::core_internal::Attribution::Verified { who } if who.acts.as_str() == "us-bank")))
        .map(|(r, _)| r.clone())
        .expect("the answer");
    assert_eq!(rebuilt.record, answer);
    assert_eq!(rebuilt.effect, effect);
    // And with no question, no answer is bound to this effect: nothing is rebuilt.
    let mut unasked = history.clone();
    unasked.retain(|i| {
        i["entry"]["about"]["transaction"] != "tx-hand-1"
            || i["entry"]["attribution"]["who"]["acts"] != "operator"
    });
    assert!(
        reserve_started_in_the_log(
            &self::read(&unasked),
            &operator(),
            &mut |d| kept.kept(d),
            &effect
        )
        .is_none()
    );
}

/// The start rests on a `started` answer that matches the question, and on nothing else: a refusal, an answer to
/// another question's amount, one the store keeps no bytes for, or one by another maker writes nothing on reopen.
// verifies: REQ-ORD-40, INV-5
#[test]
fn a_rebuild_takes_only_a_started_answer_that_matches_its_question() {
    let history = answered();
    let read = read(&history);
    let effect = hand_on_effect(&read);
    let rebuilt = |question: &Value, answer: &Value| {
        let mut kept = store(question, answer);
        reserve_started_in_the_log(&read, &operator(), &mut |d| kept.kept(d), &effect)
    };
    assert!(rebuilt(&question(), &started()).is_some());
    assert!(
        rebuilt(&question(), &refused()).is_none(),
        "a refusal is no start"
    );
    let mut other_amount = started();
    other_amount["statement"]["outcome"]["record"]["statement"]["amount"] = json!("1");
    assert!(
        rebuilt(&question(), &other_amount).is_none(),
        "a record of another amount"
    );
    let mut other_transaction = started();
    other_transaction["statement"]["transaction"] = json!("tx-other");
    assert!(
        rebuilt(&question(), &other_transaction).is_none(),
        "an answer to another question"
    );
    let mut of_another = started();
    of_another["maker"] = json!("another-reserve");
    assert!(
        rebuilt(&question(), &of_another).is_none(),
        "an answer of another reserve"
    );
    // The store keeps nothing behind the commitments: nothing is rebuilt.
    let mut empty = Store(Default::default());
    assert!(
        reserve_started_in_the_log(&read, &operator(), &mut |d| empty.kept(d), &effect).is_none()
    );
}

/// The reviewer's case: the answer's append failed with `Unavailable` and a later statement of the reserve under the
/// same transaction landed first. A reopen must not start from that later statement: the first of the reserve's
/// statements under the transaction is the one that is read, and it is no `started` answer to the question.
// verifies: REQ-ORD-40, INV-5, INV-8
#[test]
fn a_later_statement_of_the_reserve_landing_before_the_answer_starts_nothing() {
    let mut history = answered();
    let answer = history
        .iter()
        .position(|i| i["receipt"]["index"] == 430)
        .expect("the answer");
    // The statement that landed first: the reserve's, about the linked order under the same transaction.
    let mut later = history[answer].clone();
    later["receipt"]["index"] = json!(428);
    later["entry"]["commitment"]["value"] = json!("a3".repeat(32));
    history.insert(answer, later);
    let read = read(&history);
    let effect = hand_on_effect(&read);
    // Said under the transaction, it is a refusal; the true answer comes after it.
    let mut kept = store(&question(), &started());
    kept.0.insert(
        "a3".repeat(32),
        serde_json::to_vec(&refused()).expect("bytes"),
    );
    assert!(
        reserve_started_in_the_log(&read, &operator(), &mut |d| kept.kept(d), &effect).is_none(),
        "no start rests on the true answer behind a statement that came first"
    );
    // Were that statement a started answer itself, it is the record the start rests on, and nothing else.
    kept.0.insert(
        "a3".repeat(32),
        serde_json::to_vec(&started()).expect("bytes"),
    );
    let rebuilt = reserve_started_in_the_log(&read, &operator(), &mut |d| kept.kept(d), &effect)
        .expect("a started answer matching the question");
    assert_eq!(serde_json::to_value(&rebuilt.record).unwrap()["index"], 428);
}

/// The question is the operator's, after the effect and before its result: another maker's statement about the linked
/// order, or the operator's after the result, is no question this effect asked.
// verifies: REQ-ORD-40, REQ-AUZ-4
#[test]
fn a_rebuild_takes_the_operators_question_between_the_effect_and_its_result() {
    let history = answered();
    let read = read(&history);
    let effect = hand_on_effect(&read);
    let mut kept = store(&question(), &started());
    // Another maker's.
    let mut by_another = history.clone();
    let q = by_another
        .iter()
        .position(|i| i["receipt"]["index"] == 429)
        .expect("the question");
    by_another[q]["entry"]["attribution"]["who"]["acts"] = json!("someone-else");
    assert!(
        reserve_started_in_the_log(
            &self::read(&by_another),
            &operator(),
            &mut |d| kept.kept(d),
            &effect
        )
        .is_none()
    );
    // After the effect's result.
    let mut after = history.clone();
    let q = after
        .iter()
        .position(|i| i["receipt"]["index"] == 429)
        .expect("the question");
    let moved = after.remove(q);
    after.push(moved);
    assert!(
        reserve_started_in_the_log(
            &self::read(&after),
            &operator(),
            &mut |d| kept.kept(d),
            &effect
        )
        .is_none()
    );
}

/// The log of a WALLET withdrawal hand-on, as a Core that reopened reads it: the operator's question about the linked
/// order carrying the wallet's transaction, the holder's own `RESULT_SHAPE` answer under it (a withdrawal's, not a
/// reserve's `started` answer), and the linked order's `route_chosen` already in the log, which is what gave the
/// log-only rebuild of A2's day a node to start at. Over that log, with the operator's id, the rebuild starts nothing:
/// the hand-on job writes the holding account's own record (`withdrawn_in_the_log`, `T-020-46`), never a `ReserveStart`.
// verifies: REQ-ORD-40, REQ-ORD-43, INV-5
#[test]
fn a_wallet_withdrawals_log_starts_no_reserve_even_with_the_linked_route_chosen() {
    use rutent_contracts::provider_role::{Operation, ResultBody, Statement};
    let mut history = answered();
    for index in [429, 430] {
        let at = history
            .iter()
            .position(|i| i["receipt"]["index"] == index)
            .expect("the question and the answer");
        history[at]["entry"]["about"]["transaction"] = json!("tx-wallet-1");
    }
    let read = read(&history);
    let effect = hand_on_effect(&read);
    // The wallet's question and the holder's answer, the withdrawal's own statements and no `hand_on_start`.
    let mut wallet_question = valid("operation-withdrawal-from-a-bank-reserve");
    wallet_question["maker"] = json!(OPERATOR);
    wallet_question["statement"]["transaction"] = json!("tx-wallet-1");
    let mut wallet_answer = valid("result-withdrawal-succeeded");
    wallet_answer["maker"] = json!("us-bank");
    wallet_answer["statement"]["transaction"] = json!("tx-wallet-1");
    // So that the case is what it says: both are real withdrawal statements, which parse as the provider-role's own.
    assert!(matches!(
        serde_json::from_value::<Statement<Operation>>(wallet_question.clone())
            .expect("a withdrawal operation")
            .statement,
        Operation::Withdrawal(_)
    ));
    assert!(matches!(
        serde_json::from_value::<Statement<ResultBody>>(wallet_answer.clone())
            .expect("a withdrawal result")
            .statement,
        ResultBody::Withdrawal(_)
    ));
    let mut wallet = store(&wallet_question, &wallet_answer);
    assert!(
        reserve_started_in_the_log(&read, &operator(), &mut |d| wallet.kept(d), &effect).is_none(),
        "a wallet withdrawal's log is no reserve's start"
    );
    // The control: the same history, the same effect and `route_chosen`, with the reserve's own question and `started`
    // answer under the reserve's transaction, rebuilds. The log is what the rebuild reads; what it reads in it is the
    // statements, and only a `hand_on_start` and its `started` answer make a start.
    let mut control = history.clone();
    for index in [429, 430] {
        let at = control
            .iter()
            .position(|i| i["receipt"]["index"] == index)
            .expect("the question and the answer");
        control[at]["entry"]["about"]["transaction"] = json!("tx-hand-1");
    }
    let control = self::read(&control);
    let mut reserve = store(&question(), &started());
    assert!(
        reserve_started_in_the_log(&control, &operator(), &mut |d| reserve.kept(d), &effect)
            .is_some(),
        "the same log, read as a reserve's, starts"
    );
}

// The rebuild's account and node (issue 650's gate) -------------------------------------------------------------------

/// The address the logged `HeldAt` and a question's account name.
const ADDRESS: &str = "addr-1";

/// `question()` asking at `node`, carrying `account` where there is one.
fn question_at(node: &str, account: Option<&str>) -> Value {
    let mut q = question();
    q["statement"]["node"] = json!(node);
    if let Some(account) = account {
        q["statement"]["account"] = json!(account);
    }
    q
}

/// `started()` as the answer to `question`, its record repeating every field of it.
fn started_for(question: &Value) -> Value {
    let mut a = started();
    let record = &mut a["statement"]["outcome"]["record"]["statement"];
    for field in ["node", "account"] {
        match question["statement"].get(field) {
            Some(value) => record[field] = value.clone(),
            None => {
                record.as_object_mut().expect("a record").remove(field);
            }
        }
    }
    a
}

/// `history` with the into-segment's evidence holding `held`, a `HeldAt`, as Core checked the movement into the node.
fn holding(history: &[Value], held: Value) -> Vec<Value> {
    let mut history = history.to_vec();
    let at = history
        .iter()
        .position(|i| {
            i["entry"]["what"]["call"] == "evidence" && i["entry"]["what"]["segment"] == "p3-s1"
        })
        .expect("the into-segment's evidence");
    history[at]["entry"]["what"]["movement"] = json!({
        "network": "ledger-net",
        "id": "mv-1",
        "read_by": { "reader": "ledger-reader", "version": "0.1.0" },
        "held": held,
    });
    history
}

/// The publisher of the reserve `owner`: its own id, never the owner's, so a check that compares the holder's owner
/// where it means its publisher is caught.
fn publisher_of(owner: &str) -> String {
    format!("{owner}-group")
}

fn held(node: &str, address: &str, owner: &str) -> Value {
    json!({
        "node": node,
        "address": address,
        "holder": { "kind": "reserve", "owner": owner, "publisher": publisher_of(owner) },
    })
}

/// What the rebuild makes of `history`, asked `question` and answered `answer`.
fn rebuilt_from(
    history: &[Value],
    question: &Value,
    answer: &Value,
) -> Option<rutent_core_orch::hand_on::ReserveStartInLog> {
    let read = read(history);
    let effect = hand_on_effect(&read);
    let mut kept = store(question, answer);
    reserve_started_in_the_log(&read, &operator(), &mut |d| kept.kept(d), &effect)
}

/// At a public node whose holding account is the reserve's own, the question carries the account, and the log's `HeldAt`
/// for the into-segment names the same, held by the reserve that answered at the node asked: the rebuild writes the
/// account. (On the commit before the fix, it writes none.)
// verifies: REQ-ORD-40, INV-5
#[test]
fn a_rebuild_at_a_public_node_writes_the_account_the_logged_holding_names() {
    let q = question_at("ledger-in", Some(ADDRESS));
    let history = holding(&answered(), held("ledger-in", ADDRESS, "us-bank"));
    let rebuilt = rebuilt_from(&history, &q, &started_for(&q)).expect("rebuilt");
    assert_eq!(rebuilt.account.as_deref(), Some(ADDRESS));
}

/// A question that carries an account is rebuilt only where the log's `HeldAt` for the into-segment agrees in every
/// field: another address, another owner, another node, or none at all, and nothing is rebuilt. (Before the fix the
/// account was never read, so each was rebuilt.)
// verifies: REQ-ORD-40, INV-5
#[test]
fn a_rebuild_with_an_account_needs_the_logged_holding_to_agree_in_every_field() {
    let q = question_at("ledger-in", Some(ADDRESS));
    let answer = started_for(&q);
    let base = answered();
    for (why, history) in [
        (
            "another address",
            holding(&base, held("ledger-in", "addr-2", "us-bank")),
        ),
        (
            "another owner",
            holding(&base, held("ledger-in", ADDRESS, "another-reserve")),
        ),
        (
            "another node",
            holding(&base, held("elsewhere", ADDRESS, "us-bank")),
        ),
        ("no HeldAt", base.clone()),
    ] {
        assert!(rebuilt_from(&history, &q, &answer).is_none(), "{why}");
    }
}

/// A private node's question carries no account and the log holds no public holding there: still rebuilt, with no
/// account. (It was before the fix, and stays so.)
// verifies: REQ-ORD-40
#[test]
fn a_rebuild_at_a_private_node_with_no_account_still_rebuilds_with_none() {
    let q = question_at("ledger-in", None);
    let rebuilt = rebuilt_from(&answered(), &q, &started_for(&q)).expect("rebuilt");
    assert_eq!(rebuilt.account, None);
}

/// A question with no account where the log's `HeldAt` names a public holding at the node asked: no rebuild, since a
/// public reserve-owned node's start carries its account. (Before the fix it was rebuilt, as a private node's.)
// verifies: REQ-ORD-40, INV-5
#[test]
fn a_rebuild_with_no_account_where_the_log_names_a_public_holding_there_starts_nothing() {
    let q = question_at("ledger-in", None);
    let history = holding(&answered(), held("ledger-in", ADDRESS, "us-bank"));
    assert!(rebuilt_from(&history, &q, &started_for(&q)).is_none());
}

/// The question names the node the linked order's route starts at, or nothing is rebuilt. (Before the fix a question at
/// another node, answered by a record of that node, was rebuilt at the route's.)
// verifies: REQ-ORD-40, INV-5
#[test]
fn a_rebuild_whose_question_names_another_node_than_the_route_starts_at_starts_nothing() {
    let q = question_at("elsewhere", None);
    assert!(rebuilt_from(&answered(), &q, &started_for(&q)).is_none());
}

// The rebuild's checks, through the run's own job (the follow-up of #651) --------------------------------------------

mod through_jobs {
    use std::collections::{BTreeMap, BTreeSet};

    use rutent_contracts::core_internal::calls::{Authorisations, Comparisons, Measures};
    use rutent_contracts::core_internal::{Actor, ActorKind, Authorisation, Entry, Receipt, Role};
    use rutent_contracts::module_interface::Digest;
    use rutent_contracts::provider_role::Advertisement;
    use rutent_contracts::router_api::{DECISION_RECORD_SHAPE, DecisionRecord, PolicyBounds};
    use rutent_contracts::state_machine::PartPlan;
    use rutent_core_orch::arrival::{Arrivals, FiledOrders};
    use rutent_core_orch::closing::PriceDesk;
    use rutent_core_orch::hand_on::{HandOn, Parts as HandParts, withdrawn_in_the_log};
    use rutent_core_orch::intake::{Desk, Intake};
    use rutent_core_orch::notice::{NoticeKey, Notices, Transport};
    use rutent_core_orch::reversal::{Moving, Parts as ReversalParts, Reversals};
    use rutent_core_orch::schedule::{
        Actors, Jobs, MoverLent, Ports, PublicAccount, PublisherAccount, RecalculationsLent,
        ReversalsLent, Schedule, Started, StuckLent,
    };
    use rutent_core_orch::segments::{Landings, Parts as SegmentParts, Segments};
    use rutent_core_orch::snapshot::Clock;
    use rutent_core_orch::stuck::{Linked, Mover, Stuck};
    use rutent_prov::catalogue::{Catalogue, Instant};
    use serde_json::{Value, json};

    use super::snapshot_support::{
        JOINED_AT, TestClock, advertisement_bytes, catalogue_with, keys_of, no_ceilings,
        statements_key,
    };
    use super::{
        ADDRESS, Store, answered, hand_on_effect, held, holding, publisher_of, question_at, read,
        rebuilt_from, started_for, store,
    };

    type Rid = rutent_contracts::router_api::Id;

    /// A decision record with one part of two operations, as the log's `decision_record` for the linked order names it.
    const ROUTE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contracts/router-api/fixtures/valid/decision-record-naming-the-calls-each-segment-makes.json"
    );

    /// The linked order's record, as the evidence store keeps it, and `history` made to name it: the log's
    /// `decision_record` of the linked order carries the record's id and the digest of its canonical bytes, and a stated
    /// entry commits to the bytes the store keeps. The record is read from the same file the digest is made from.
    fn with_the_linked_orders_route(
        mut history: Vec<Value>,
        kept: &mut Store,
    ) -> (Vec<Value>, DecisionRecord) {
        let bytes = std::fs::read(ROUTE).expect("a decision record");
        let value: Value = serde_json::from_slice(&bytes).expect("json");
        let canonical = rutent_contracts::provider_role::to_canonical(&value).expect("canonical");
        let digest = rutent_prov::module::wire::sha256(&canonical);
        let record: DecisionRecord =
            serde_json::from_value(value["statement"].clone()).expect("a decision record");
        let at = history
            .iter()
            .position(|i| {
                i["entry"]["what"]["call"] == "decision_record"
                    && i["entry"]["what"]["order"] == "ord-2"
            })
            .expect("the linked order's decision record");
        history[at]["entry"]["what"]["decision_record"] = json!(record.record_id().as_str());
        history[at]["entry"]["what"]["record"]["value"] = json!(digest);
        let mut stated = history
            .iter()
            .find(|i| i["entry"]["kind"] == "stated")
            .expect("a stated entry")
            .clone();
        stated["entry"]["what"]["statement"] = json!(DECISION_RECORD_SHAPE);
        stated["entry"]["commitment"]["value"] = json!("a3".repeat(32));
        stated["receipt"]["index"] = json!(9_000);
        stated["receipt"]["entry"]["value"] = json!("a4".repeat(32));
        history.insert(at + 1, stated);
        kept.0.insert("a3".repeat(32), bytes);
        (history, record)
    }

    /// A deployment that answers only what a hand-on read back from the log asks of its ports: the log's history and
    /// the evidence store's bytes, the catalogue, and the intake's started order; it lends nothing, so a hand-on that
    /// reaches the lending is the one that passed every check before it.
    struct Deployed {
        history: Vec<(Receipt, Entry)>,
        kept: Store,
        clock: TestClock,
        intake: Intake,
        arrivals: Arrivals,
        mover: Mover,
        segments: Segments,
        stuck: Stuck,
        reversals: Reversals,
        catalogue: Catalogue,
        next: u32,
        /// How many times a hand-on was lent: the reserve's arm and the wallet's both end there.
        lent: u32,
    }

    impl Ports for Deployed {
        fn clock(&self) -> &dyn Clock {
            &self.clock
        }
        fn actors(&self) -> Actors {
            let actor = |party: &str| Actor {
                party: Rid::new(party).expect("an id"),
                acts: Rid::new(party).expect("an id"),
                role: Role::Core,
                kind: ActorKind::Component,
            };
            Actors {
                core: actor("rutent"),
                operator: actor(super::OPERATOR),
            }
        }
        fn history(&self) -> rutent_contracts::core_internal::Frozen<(Receipt, Entry)> {
            rutent_contracts::core_internal::Frozen::from(self.history.clone())
        }
        fn kept(&mut self, commitment: &Digest) -> Option<Vec<u8>> {
            self.kept.kept(commitment)
        }
        fn in_force(&mut self, _: &Rid, _: &Rid) -> Option<Authorisation> {
            None
        }
        fn intake(&self) -> &Intake {
            &self.intake
        }
        fn arrivals(&self) -> &Arrivals {
            &self.arrivals
        }
        fn mover(&self) -> &Mover {
            &self.mover
        }
        fn segments(&self) -> &Segments {
            &self.segments
        }
        fn stuck(&self) -> &Stuck {
            &self.stuck
        }
        fn reversals(&self) -> &Reversals {
            &self.reversals
        }
        fn catalogue(&self) -> &Catalogue {
            &self.catalogue
        }
        fn fresh(&mut self) -> Rid {
            self.next += 1;
            Rid::new(format!("fresh-{}", self.next)).expect("an id")
        }
        fn bounds(&self) -> PolicyBounds {
            no_ceilings()
        }
        fn late_answers(&mut self, _: &BTreeSet<String>) -> Vec<(String, Vec<u8>)> {
            Vec::new()
        }
        fn late_kept(&mut self, _: &str) {}
        fn public_accounts(&self) -> Vec<PublicAccount> {
            Vec::new()
        }
        fn publisher_accounts(&self) -> Vec<PublisherAccount> {
            Vec::new()
        }
        fn run_checkpoints(&mut self) -> Result<usize, String> {
            Err("no checkpointer".to_owned())
        }
        fn fed(&mut self) {}
        fn with_intake(&mut self, _: &mut dyn FnMut(&mut Intake)) {}
        fn with_authorisations(
            &mut self,
            _: &mut dyn FnMut(&mut dyn Authorisations, &mut dyn FiledOrders),
        ) {
        }
        fn with_linked(&mut self, _: &mut dyn FnMut(&mut Linked)) {}
        fn with_recalculations(&mut self, _: &mut RecalculationsLent<'_>) {}
        fn with_hand_on(&mut self, _: &mut dyn FnMut(&mut HandOn, &mut HandParts<'_>)) {
            self.lent += 1;
        }
        fn with_mover(&mut self, _: &mut MoverLent<'_>) {}
        fn with_segments(&mut self, _: &mut dyn FnMut(&mut Segments, &mut SegmentParts<'_>)) {}
        fn with_reversals(
            &mut self,
            _: &mut dyn FnMut(&mut Reversals, &mut ReversalParts<'_>, &mut Moving<'_>),
        ) {
        }
        fn with_reversal_desk(&mut self, _: &mut ReversalsLent<'_>) {}
        fn with_stuck(&mut self, _: &mut StuckLent<'_>) {}
        fn with_landings(&mut self, _: &mut dyn FnMut(&mut Segments, &mut dyn Landings)) {}
        fn with_audit(
            &mut self,
            _: &mut dyn FnMut(&mut Segments, &mut dyn Comparisons, &mut dyn Measures),
        ) {
        }
        fn with_prices(&mut self, _: &mut dyn FnMut(PriceDesk<'_>, &Segments)) {}
        fn with_arrivals(&mut self, _: &mut dyn FnMut(&mut Arrivals, &mut Desk<'_, '_>)) {}
        fn with_notices(
            &mut self,
            _: &mut dyn FnMut(&mut Notices, &mut dyn NoticeKey, &mut dyn Transport),
        ) {
        }
    }

    /// Which way Core's run took the hand-on of `ord-1` to `ord-2`.
    #[derive(Debug, PartialEq, Eq)]
    enum Went {
        /// On to the reserve's start: every check of the rebuild passed, and the hand-on reached the lending (which
        /// this deployment doesn't make, so it ends there).
        OnToTheReservesStart,
        /// To a wallet's withdrawal, which the log doesn't hold: a check failed, and the lending was never reached.
        ToTheWalletsWithdrawal,
    }

    /// A catalogue of the reserves `(provider, publisher, private nodes)`.
    fn catalogue_of(reserves: &[(&str, &str, &[&str])]) -> Catalogue {
        let pairs: Vec<(&str, &str)> = reserves.iter().map(|(p, u, _)| (*p, *u)).collect();
        catalogue_with(&pairs, 5_000_000_000, |ad| {
            let mut value = serde_json::to_value(&*ad).expect("json");
            let provider = value["provider"].as_str().unwrap_or_default().to_owned();
            let nodes = reserves
                .iter()
                .find(|(p, _, _)| *p == provider)
                .map(|(_, _, nodes)| nodes.to_vec())
                .unwrap_or_default();
            value["private_nodes"] = json!(nodes);
            *ad = serde_json::from_value(value).expect("an advertisement");
        })
    }

    /// `provider` advertises again, as it was accepted but declaring no private node: the catalogue's last accepted
    /// advertisement is the one the rebuild reads.
    fn re_advertised_without_its_private_nodes(catalogue: &mut Catalogue, provider: &str) {
        let accepted = catalogue
            .accepted_advertisement(provider)
            .expect("an accepted advertisement");
        let mut value = serde_json::to_value(&accepted.statement).expect("json");
        value["private_nodes"] = json!(Vec::<String>::new());
        let ad: Advertisement = serde_json::from_value(value).expect("an advertisement");
        let keys = keys_of(provider, &[&statements_key(provider, 1)]);
        catalogue
            .join(
                &advertisement_bytes(&ad, keys, JOINED_AT + 60),
                Instant(JOINED_AT + 60),
            )
            .expect("the later advertisement is accepted");
    }

    /// Which way Core's run takes the hand-on once the log holds `question` answered `started`, the first order's
    /// part held at the node `held_at` names where there is one, and `catalogue` as it stands. The two ways end
    /// differently, and the test asserts both ends: a rebuild that passes reaches the lending once (and the log holds
    /// no wallet withdrawal, which is checked here, so only the reserve's arm can reach it); one that fails never
    /// does, and the run looks for the wallet's withdrawal.
    fn the_run_of(question: &Value, held_at: Option<Value>, catalogue: Catalogue) -> Went {
        let mut kept = store(question, &started_for(question));
        let history = match held_at {
            Some(held) => holding(&answered(), held),
            None => answered(),
        };
        let (history, record) = with_the_linked_orders_route(history, &mut kept);
        let mut intake = Intake::new();
        intake.hold_started(
            &Rid::new("ord-1").expect("an id"),
            Started {
                record,
                plan: vec![PartPlan {
                    part_id: rutent_contracts::state_machine::Id::new("p1").expect("an id"),
                    segments: Vec::new(),
                }],
                authorisation: Rid::new("auth-1").expect("an id"),
                origin: Rid::new("us-bank").expect("an id"),
                route: serde_json::from_value(json!({
                    "destination": { "reserve": "bank-co", "node": { "network": "co-ach" }, "account": "acct-ref-9" },
                    "to_asset": { "id": "COP", "decimals": 2 },
                    "delivers": "2500000",
                }))
                .expect("a route's end"),
                session: None,
                inputs: BTreeMap::new(),
                floor: None,
            },
        );
        let read = read(&history);
        let effect = hand_on_effect(&read);
        let mut keeper = Store(kept.0.clone());
        assert!(
            withdrawn_in_the_log(&read, &mut |d| keeper.kept(d), &effect).is_none(),
            "the log holds no wallet withdrawal for the hand-on: only the reserve's arm can reach the lending"
        );
        let mut deployed = Deployed {
            history: read,
            kept,
            clock: TestClock::at(1_764_000_000),
            intake,
            arrivals: Arrivals::default(),
            mover: Mover::new(),
            segments: Segments::new(),
            stuck: Stuck::new(),
            reversals: Reversals::new(),
            catalogue,
            next: 0,
            lent: 0,
        };
        let round = Schedule::new().tick(1_764_000_000, &mut Jobs::new(&mut deployed));
        let handed = &round.runs.handed_on;
        assert_eq!(handed.len(), 1, "one hand-on to carry on: {handed:?}");
        let why = handed[0]
            .handed
            .clone()
            .expect_err("nothing is lent, so it never completes");
        match (why.as_str(), deployed.lent) {
            ("the hand-ons weren't lent", 1) => Went::OnToTheReservesStart,
            ("no withdrawal is done for the hand-on", 0) => Went::ToTheWalletsWithdrawal,
            other => panic!("neither arm's own end: {other:?}"),
        }
    }

    /// At a public node, where the question carries the account, the start by the reserve's record is taken up only
    /// where the log's holder is held by the publisher the reserve's own advertisement names. A holder of another
    /// publisher's, and one whose publisher is the reserve's own id (the owner compared where the publisher is meant),
    /// leave it to a wallet's withdrawal, which the log doesn't hold (`INV-5`, #651's follow-up).
    // verifies: REQ-ORD-40, INV-5
    #[test]
    fn a_rebuild_at_a_public_node_goes_on_only_where_the_holders_publisher_is_the_reserves() {
        let q = question_at("ledger-in", Some(ADDRESS));
        let holder = || Some(held("ledger-in", ADDRESS, "us-bank"));
        let publisher = publisher_of("us-bank");
        assert_eq!(
            the_run_of(&q, holder(), catalogue_of(&[("us-bank", &publisher, &[])])),
            Went::OnToTheReservesStart,
            "the holder's publisher is the reserve's: the check passes"
        );
        assert_eq!(
            the_run_of(&q, holder(), catalogue_of(&[("us-bank", "acme", &[])])),
            Went::ToTheWalletsWithdrawal,
            "the reserve's publisher isn't the holder's"
        );
        assert_eq!(
            the_run_of(&q, holder(), catalogue_of(&[("us-bank", "us-bank", &[])])),
            Went::ToTheWalletsWithdrawal,
            "the reserve's publisher is the holder's owner, not its publisher"
        );
    }

    /// At a private node, where the question carries no account, the start is taken up only where the node is one the
    /// reserve's own publisher declares for it (`private_to`): with none declared, with another node declared, with
    /// the node declared by a reserve of another publisher, and with the node declared by a sibling of the same
    /// publisher, the run looks for a wallet's withdrawal instead. (A reserve that declares the node while another
    /// publisher holds it can't be made: the catalogue refuses the second publisher's declaration.)
    // verifies: REQ-ORD-40, INV-5
    #[test]
    fn a_rebuild_at_a_private_node_goes_on_only_where_the_reserves_publisher_declares_it() {
        let q = question_at("ledger-in", None);
        let at = |reserves: &[(&str, &str, &[&str])]| the_run_of(&q, None, catalogue_of(reserves));
        assert_eq!(
            at(&[("us-bank", "acme", &["ledger-in"])]),
            Went::OnToTheReservesStart,
            "the node is the reserve's publisher's own: the check passes"
        );
        assert_eq!(
            at(&[("us-bank", "acme", &[])]),
            Went::ToTheWalletsWithdrawal,
            "no private node is declared for the reserve"
        );
        assert_eq!(
            at(&[("us-bank", "acme", &["another-node"])]),
            Went::ToTheWalletsWithdrawal,
            "the node asked at isn't among those declared"
        );
        assert_eq!(
            at(&[
                ("us-bank", "acme", &[]),
                ("other-bank", "other-group", &["ledger-in"]),
            ]),
            Went::ToTheWalletsWithdrawal,
            "another publisher's reserve declares the node"
        );
        assert_eq!(
            at(&[
                ("us-bank", "acme", &[]),
                ("sibling-bank", "acme", &["ledger-in"]),
            ]),
            Went::ToTheWalletsWithdrawal,
            "the node is the publisher's, but the reserve itself doesn't declare it"
        );
    }

    /// The reserve advertises again after it started, declaring no private node: the rebuild reads the catalogue as it
    /// stands, so it fails closed and the hand-on the reserve already started is not proved from the log. The same
    /// catalogue before the later advertisement passes, so the failure is the withdrawal and not a world that was
    /// never valid.
    // verifies: REQ-ORD-40, INV-5
    #[test]
    fn a_reserve_that_withdraws_its_private_node_after_it_started_is_not_proved_again() {
        let q = question_at("ledger-in", None);
        let mut catalogue = catalogue_of(&[("us-bank", "acme", &["ledger-in"])]);
        let before = the_run_of(&q, None, catalogue.clone());
        assert_eq!(before, Went::OnToTheReservesStart, "declared, it passes");
        re_advertised_without_its_private_nodes(&mut catalogue, "us-bank");
        assert_eq!(
            the_run_of(&q, None, catalogue),
            Went::ToTheWalletsWithdrawal,
            "no longer declared, the rebuild fails closed"
        );
    }

    /// The label a rebuilt start carries is the answer's party, and the live path's is the catalogue's publisher of the
    /// reserve: where the answer's party is the reserve's publisher, as the reserve states it, the two are the same
    /// (the review of #648, LOW 1).
    // verifies: REQ-ORD-40, INV-5
    #[test]
    fn a_rebuilt_start_carries_the_publisher_the_catalogue_names_for_the_reserve() {
        let q = question_at("ledger-in", Some(ADDRESS));
        let publisher = publisher_of("us-bank");
        let mut history = holding(&answered(), held("ledger-in", ADDRESS, "us-bank"));
        let answer = history
            .iter()
            .position(|i| i["receipt"]["index"] == 430)
            .expect("the answer");
        history[answer]["entry"]["attribution"]["who"]["party"] = json!(publisher);
        let rebuilt = rebuilt_from(&history, &q, &started_for(&q)).expect("rebuilt");
        let catalogue = catalogue_of(&[("us-bank", &publisher, &[])]);
        assert_eq!(
            Some(rebuilt.publisher.as_str()),
            catalogue.publishers().publisher_of_provider("us-bank")
        );
    }
}
