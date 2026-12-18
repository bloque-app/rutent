//! The simulated providers' behaviours and books, in process (`T-024-01`): what a script makes a provider do, and
//! that a journal replayed into a fresh stand-in gives its books back.

use rutent_conformance::role::SuiteContext;
use rutent_conformance::sim::{
    Act, Behaviour, Crash, Delivery, Entry, Role, Simulated, Spec, movements_made, movements_of,
    operation, recorded_segments,
};
use rutent_contracts::provider_role::{Operation, Statement};
use serde_json::{Value, json};

fn context() -> SuiteContext {
    SuiteContext::default()
}

fn exchange() -> Simulated {
    Simulated::new(Spec::of(Role::Exchange, "sim-exchange"), &context())
}

fn reserve() -> Simulated {
    Simulated::new(Spec::of(Role::Reserve, "sim-reserve"), &context())
}

fn conversion(transaction: &str, amount: &str, dry_run: bool) -> Statement<Operation> {
    operation(
        &context(),
        json!({
            "kind": "conversion",
            "transaction": transaction,
            "provider": "sim-exchange",
            "node": "polygon",
            "from": "USDC",
            "to": "USDT",
            "direction": "exact_in",
            "amount": amount,
            "dry_run": dry_run,
            "inputs": {},
        }),
    )
}

fn withdrawal(transaction: &str, amount: &str) -> Statement<Operation> {
    operation(
        &context(),
        json!({
            "kind": "withdrawal",
            "transaction": transaction,
            "provider": "sim-reserve",
            "session": context().session,
            "origin": { "network": "sim-reserve-bank" },
            "destination": "sim-reserve-ledger",
            "asset": "COP",
            "amount": amount,
            "dry_run": false,
            "inputs": { "payer.bank_account": "acct-1" },
        }),
    )
}

fn outcome(answer: &[u8]) -> Value {
    serde_json::from_slice::<Value>(answer).expect("a result")["outcome"].clone()
}

// verifies: REQ-MOD-4
#[test]
fn a_provider_with_no_script_answers_as_its_role_asks() {
    let mut sim = exchange();
    let answer = sim.answer(&conversion("tx-1", "2000000", false), &Behaviour::default());
    let done = outcome(&answer.body);
    assert_eq!(done["status"], "succeeded");
    assert_eq!(done["amount_out"], "2000000");
    assert!(
        answer.entry.is_some(),
        "a real conversion changes the books"
    );
    let quote = sim.answer(&conversion("tx-2", "2000000", true), &Behaviour::default());
    assert_eq!(outcome(&quote.body)["status"], "dry_run_accepted");
    assert!(quote.entry.is_none(), "a dry run changes nothing");
    assert!(quote.movements.is_empty());
}

// verifies: REQ-MOD-4
#[test]
fn a_scripted_refusal_changes_no_books() {
    let mut sim = exchange();
    let before = sim.state();
    for act in [
        Act::Refuse,
        Act::RefuseLifting,
        Act::RefuseWaitingOnThePerson,
    ] {
        let answer = sim.answer(&conversion("tx-1", "2000000", false), &Behaviour::act(act));
        assert_eq!(outcome(&answer.body)["status"], "refused", "{act:?}");
        assert!(answer.entry.is_none());
    }
    assert_eq!(sim.state(), before);
}

// verifies: REQ-MOD-4, REQ-ORD-1
#[test]
fn a_scripted_unknown_outcome_is_the_providers_own_result() {
    let mut sim = exchange();
    let answer = sim.answer(
        &conversion("tx-1", "2000000", false),
        &Behaviour::act(Act::Unknown),
    );
    assert_eq!(outcome(&answer.body)["status"], "unknown");
    // It did the operation, so its books changed.
    assert!(answer.entry.is_some());
    assert!(answer.movements.is_empty(), "nothing is said to have moved");
}

// verifies: REQ-MOD-4
#[test]
fn a_scripted_failure_is_a_failure_with_evidence() {
    let mut sim = exchange();
    let answer = sim.answer(
        &conversion("tx-1", "2000000", false),
        &Behaviour::act(Act::Fail),
    );
    let failed = outcome(&answer.body);
    assert_eq!(failed["status"], "failed");
    assert!(!failed["evidence"].as_array().expect("evidence").is_empty());
}

// verifies: REQ-MOD-4, REQ-ORD-21
#[test]
fn a_provider_scripted_to_deliver_short_states_what_it_took_in_and_gives_less() {
    let mut sim = exchange();
    let answer = sim.answer(
        &conversion("tx-1", "2000000", false),
        &Behaviour::delivering(Delivery::Short { bps: 250 }),
    );
    let done = outcome(&answer.body);
    assert_eq!(done["amount_in"], "2000000");
    assert_eq!(done["amount_out"], "1950000");
    // The movement on the network is what was delivered.
    assert_eq!(answer.movements.len(), 1);
    assert_eq!(answer.movements[0].amount, "1950000");
}

// verifies: REQ-MOD-4, REQ-ORD-30
#[test]
fn a_provider_scripted_to_deliver_in_pieces_gives_one_piece_of_evidence_and_one_movement_each() {
    let mut sim = exchange();
    let answer = sim.answer(
        &conversion("tx-1", "2000001", false),
        &Behaviour::delivering(Delivery::Pieces { count: 3 }),
    );
    let done = outcome(&answer.body);
    let references: Vec<&str> = done["evidence"]
        .as_array()
        .expect("evidence")
        .iter()
        .map(|p| p["reference"].as_str().expect("a reference"))
        .collect();
    assert_eq!(references.len(), 3);
    assert!(references[0].ends_with("tx-1.1") && references[2].ends_with("tx-1.3"));
    let ids: Vec<&str> = answer.movements.iter().map(|m| m.id.as_str()).collect();
    // One transaction's three transfers, each at its position among the transaction's logs (`T-031-09`).
    let expected: Vec<String> = (0..3)
        .map(|n| rutent_conformance::sim::movement_id("tx-1", n))
        .collect();
    assert_eq!(ids, expected);
    let total: u128 = answer
        .movements
        .iter()
        .map(|m| m.amount.parse::<u128>().expect("an amount"))
        .sum();
    assert_eq!(total, 2_000_001, "the pieces add up to what was delivered");
}

// verifies: REQ-MOD-4
#[test]
fn a_provider_scripted_to_move_nothing_publicly_sends_no_movement() {
    let mut sim = exchange();
    let behaviour = Behaviour {
        unrecorded: true,
        ..Behaviour::default()
    };
    let answer = sim.answer(&conversion("tx-1", "2000000", false), &behaviour);
    assert_eq!(outcome(&answer.body)["status"], "succeeded");
    assert!(answer.movements.is_empty());
}

// verifies: REQ-MOD-4
#[test]
fn movements_are_made_only_by_a_success() {
    let mut sim = exchange();
    let answer = sim.answer(&conversion("tx-1", "2000000", false), &Behaviour::default());
    let result: Value = serde_json::from_slice(&answer.body).expect("a result");
    let Operation::Conversion(_) = conversion("tx-1", "2000000", false).statement else {
        unreachable!()
    };
    let made = movements_of(&conversion("tx-1", "2000000", false).statement, &result);
    assert_eq!(made, answer.movements);
    let mut failed = result;
    failed["outcome"]["status"] = Value::from("failed");
    assert!(movements_of(&conversion("tx-1", "2000000", false).statement, &failed).is_empty());
}

// verifies: REQ-MOD-4, ADR-0008
#[test]
fn a_reserve_confirms_a_reversal_only_when_its_script_says_the_credit_arrived() {
    let confirmation = operation(
        &context(),
        json!({
            "kind": "reversal_confirmation",
            "transaction": "tx-confirm",
            "provider": "sim-reserve",
            "segment": "seg-1",
            "asset": "COP",
            "amount": "1000",
        }),
    );
    let mut sim = reserve();
    let not = sim.answer(&confirmation, &Behaviour::default());
    assert_eq!(outcome(&not.body)["status"], "not_confirmed");
    let yes = sim.answer(&confirmation, &Behaviour::crediting_a_reversal());
    assert_eq!(outcome(&yes.body)["status"], "confirmed");
    assert!(yes.entry.is_some(), "the credit is on its books");
}

// verifies: REQ-MOD-4
#[test]
fn a_journal_replayed_into_a_fresh_provider_gives_its_books_back() {
    let mut sim = reserve();
    let mut journal: Vec<Entry> = Vec::new();
    for (n, behaviour) in [
        Behaviour::default(),
        Behaviour::delivering(Delivery::Short { bps: 100 }),
        Behaviour::act(Act::Unknown),
        Behaviour::crashing(Crash::AfterSettle),
    ]
    .into_iter()
    .enumerate()
    {
        let answer = sim.answer(&withdrawal(&format!("tx-{n}"), "1000"), &behaviour);
        journal.extend(answer.entry);
    }
    let mut fresh = reserve();
    fresh.restore(&journal);
    assert_eq!(fresh.state(), sim.state());
    assert_eq!(fresh.applied(), journal.len());
    // The journal is what a world stores: JSON, and back.
    let stored = serde_json::to_string(&journal).expect("a journal");
    let read: Vec<Entry> = serde_json::from_str(&stored).expect("a journal reads back");
    let mut again = reserve();
    again.restore(&read);
    assert_eq!(again.state(), sim.state());
}

// verifies: REQ-ORD-41, DEC-24
#[test]
fn a_private_nodes_inner_segments_are_recorded_from_its_journal() {
    let spec = Spec::of(Role::Reserve, "sim-reserve");
    let mut sim = Simulated::new(spec.clone(), &context());
    let mut journal = Vec::new();
    for n in 0..2 {
        let answer = sim.answer(
            &withdrawal(&format!("tx-{n}"), "1000"),
            &Behaviour::default(),
        );
        journal.extend(answer.entry);
    }
    let segments = recorded_segments(&spec, &context(), &journal);
    assert_eq!(segments.len(), 2);
    assert!(segments.iter().all(|s| s.asset_in == "COP"
        && s.amount_in == "1000"
        && s.amount_out == "1000"
        && s.fee == "0"));
}

// verifies: DEC-24
#[test]
fn two_reserves_have_two_publishers_two_nodes_and_two_sets_of_keys() {
    let a = Simulated::new(Spec::of(Role::Reserve, "sim-reserve-a"), &context());
    let b = Simulated::new(Spec::of(Role::Reserve, "sim-reserve-b"), &context());
    let (ad_a, ad_b) = (
        a.advertisement().into_statement().statement,
        b.advertisement().into_statement().statement,
    );
    assert_ne!(ad_a.publisher, ad_b.publisher);
    assert_ne!(ad_a.private_nodes, ad_b.private_nodes);
    assert_ne!(ad_a.provider, ad_b.provider);
    assert_ne!(a.spec().seed(), b.spec().seed());
    assert_ne!(ad_a.keys, ad_b.keys);
}

// verifies: REQ-MOD-4, INV-8
#[test]
fn a_repeat_of_a_real_movement_makes_no_second_entry_in_the_journal() {
    let mut sim = reserve();
    let first = sim.answer(&withdrawal("tx-1", "1000"), &Behaviour::default());
    assert!(first.entry.is_some());
    let repeat = sim.answer(&withdrawal("tx-1", "1000"), &Behaviour::default());
    assert!(repeat.entry.is_none(), "a repeat moves nothing");
    assert_eq!(repeat.body, first.body, "and is answered as before");
    // Asked again of a provider that has restored its books from the journal, it is the same.
    let mut restored = reserve();
    restored.restore(&[first.entry.expect("an entry")]);
    let again = restored.answer(&withdrawal("tx-1", "1000"), &Behaviour::default());
    assert!(again.entry.is_none());
    assert_eq!(again.body, first.body);
}

// verifies: REQ-MOD-4, REQ-MDL-11
#[test]
fn a_journal_of_sixty_withdrawals_fits_the_outside_message_a_restart_reads_it_in() {
    // The platform passes an outside message of 64 KiB at most (`REQ-MDL-11`), and the journal travels in one as a
    // JSON string inside the JSON of the response, so it is escaped once on the way.
    let mut sim = reserve();
    let journal: Vec<Entry> = (0..60)
        .filter_map(|n| {
            sim.answer(
                &withdrawal(&format!("tx-{n:06}"), "1000"),
                &Behaviour::default(),
            )
            .entry
        })
        .collect();
    assert_eq!(journal.len(), 60);
    let text = serde_json::to_string(&journal).expect("a journal");
    let carried = serde_json::to_string(&text).expect("a string");
    assert!(carried.len() < 64 * 1024 - 1024, "{} bytes", carried.len());
}

// verifies: REQ-MOD-4, REQ-ORD-1
#[test]
fn a_hook_scripted_for_a_dry_run_does_not_reach_the_next_real_movement() {
    let mut sim = exchange();
    // The script targets a dry run with unknown: the dry run is answered as the role asks, and arms nothing.
    let quote = sim.answer(
        &conversion("tx-q", "2000000", true),
        &Behaviour::act(Act::Unknown),
    );
    assert_eq!(outcome(&quote.body)["status"], "dry_run_accepted");
    let real = sim.answer(&conversion("tx-1", "2000000", false), &Behaviour::default());
    assert_eq!(outcome(&real.body)["status"], "succeeded");
}

// verifies: REQ-MOD-4, REQ-ORD-1
#[test]
fn a_hook_the_stand_in_didnt_use_is_not_left_armed_or_lost_on_a_restart() {
    let mut sim = reserve();
    // Refused by the stand-in itself: 10 is below its band, so the unknown it was scripted for isn't given.
    let refused = sim.answer(&withdrawal("tx-low", "10"), &Behaviour::act(Act::Unknown));
    assert_eq!(outcome(&refused.body)["status"], "refused");
    let next = sim.answer(&withdrawal("tx-1", "1000"), &Behaviour::default());
    assert_eq!(outcome(&next.body)["status"], "succeeded");
    let journal: Vec<Entry> = [refused.entry, next.entry].into_iter().flatten().collect();
    let mut restored = reserve();
    restored.restore(&journal);
    assert_eq!(restored.state(), sim.state());
    let after = restored.answer(&withdrawal("tx-2", "1000"), &Behaviour::default());
    assert_eq!(outcome(&after.body)["status"], "succeeded");
}

// verifies: REQ-MOD-4, DEC-13
#[test]
fn a_repeat_sends_no_movement_again() {
    let mut sim = reserve();
    let first = sim.answer(&withdrawal("tx-1", "1000"), &Behaviour::default());
    assert_eq!(first.movements.len(), 1);
    let repeat = sim.answer(&withdrawal("tx-1", "1000"), &Behaviour::default());
    assert!(repeat.movements.is_empty());
}

/// What a public network records is what it moved: value entering a reserve from a public network is what entered, the
/// charge included, whatever the tuple reports; value leaving onto one is what arrives, which under a gross tuple is
/// what the reserve gave out less its charge. A net tuple's deposit moves what it gave out.
// verifies: REQ-MOD-4, REQ-CAT-11
#[test]
fn a_public_network_records_what_entered_and_what_arrives() {
    use rutent_contracts::provider_role::Reporting;
    let net = Spec::of(Role::Reserve, "sim-reserve")
        .make(&context())
        .advertisement()
        .into_statement()
        .statement;
    let mut gross = net.clone();
    for tuple in &mut gross.offers.reserve.as_mut().unwrap().tuples {
        tuple.terms.reporting = Reporting::Gross;
    }
    let deposit = operation(
        &context(),
        json!({
            "kind": "deposit", "transaction": "tx-d", "provider": "sim-reserve",
            "origin": "sim-reserve-ledger", "destination": { "network": "sim-reserve-bank" },
            "asset": "COP", "amount": "1000000", "dry_run": false,
            "inputs": { "beneficiary.bank_account": "acct-1" },
        }),
    );
    let withdrawal = withdrawal("tx-w", "1000000");
    // A charge of 4 000 on what it took in, 1 000 000, and gave out, its charge within.
    let result = |kind: &str| -> Value {
        json!({ "kind": kind, "transaction": "tx", "outcome": {
            "status": "succeeded", "amount_in": "1000000", "amount_out": "1000000",
            "fee": { "asset": "COP", "amount": "4000" }, "evidence": [{ "reference": "tx" }] } })
    };
    let amounts = |made: Vec<rutent_conformance::sim::Movement>| -> Vec<String> {
        made.into_iter().map(|m| m.amount).collect()
    };
    assert_eq!(
        amounts(movements_made(
            &deposit.statement,
            &result("deposit"),
            Some(&gross)
        )),
        ["996000"],
        "a gross deposit moves what arrives"
    );
    assert_eq!(
        amounts(movements_made(
            &deposit.statement,
            &result("deposit"),
            Some(&net)
        )),
        ["1000000"],
        "a net deposit moves what it gave out"
    );
    for ad in [&gross, &net] {
        assert_eq!(
            amounts(movements_made(
                &withdrawal.statement,
                &result("withdrawal"),
                Some(ad)
            )),
            ["1000000"],
            "a withdrawal's value entered with its charge, whatever its tuple reports"
        );
    }
}

/// Value moved into or within a private node is on no public network (`T-024-04`): the publisher's book records it,
/// so an operation whose network its provider declares private makes no movement, and the same operation on a
/// public network makes one.
// verifies: REQ-MOD-4
#[test]
fn a_movement_into_a_private_node_is_made_on_no_public_network() {
    let result = |kind: &str| -> Value {
        json!({ "kind": kind, "transaction": "tx", "outcome": {
            "status": "succeeded", "amount_in": "1000000", "amount_out": "1000000",
            "fee": { "asset": "X", "amount": "0" }, "evidence": [{ "reference": "tx" }] } })
    };
    let ad = |role, name: &str| {
        Spec::of(role, name)
            .make(&context())
            .advertisement()
            .into_statement()
            .statement
    };
    let transfer = operation(
        &context(),
        json!({
            "kind": "transfer", "transaction": "tx-t", "provider": "sim-ramp",
            "origin": "polygon", "destination": "bsc", "asset": "USDC",
            "direction": "exact_in", "amount": "1000000", "dry_run": false, "inputs": {},
        }),
    );
    let deposit = operation(
        &context(),
        json!({
            "kind": "deposit", "transaction": "tx-d", "provider": "sim-reserve",
            "origin": "sim-reserve-ledger", "destination": { "network": "sim-reserve-bank" },
            "asset": "COP", "amount": "1000000", "dry_run": false,
            "inputs": { "beneficiary.bank_account": "acct-1" },
        }),
    );
    // Each operation, its result, the advertisement of its provider, and the network it lands on.
    let cases = [
        (
            conversion("tx-c", "2000000", false).statement,
            result("conversion"),
            ad(Role::Exchange, "sim-exchange"),
            "polygon",
        ),
        (
            transfer.statement,
            result("transfer"),
            ad(Role::Ramp, "sim-ramp"),
            "bsc",
        ),
        (
            deposit.statement,
            result("deposit"),
            ad(Role::Reserve, "sim-reserve"),
            "sim-reserve-bank",
        ),
    ];
    for (operation, result, public, network) in cases {
        let made = movements_made(&operation, &result, Some(&public));
        assert_eq!(made.len(), 1, "on the public network {network}");
        assert_eq!(made[0].network, network);
        let mut private = public.clone();
        private.private_nodes = vec![network.to_owned()];
        assert!(
            movements_made(&operation, &result, Some(&private)).is_empty(),
            "no movement on {network} once its provider declares it private"
        );
    }
}

/// A reserve's withdrawal dry run under `session`, or under none.
fn dry_withdrawal(transaction: &str, session: Option<&str>) -> Statement<Operation> {
    let mut body = json!({
        "kind": "withdrawal",
        "transaction": transaction,
        "provider": "sim-reserve",
        "origin": { "network": "sim-reserve-bank" },
        "destination": "sim-reserve-ledger",
        "asset": "COP",
        "amount": "1000000",
        "dry_run": true,
        "inputs": { "payer.bank_account": "acct-1" },
    });
    if let Some(session) = session {
        body["session"] = json!(session);
    }
    operation(&context(), body)
}

/// Where the world names no session, as a production world holds none (`T-030-16`, the engineer's ruling item 11), the
/// reserve takes a withdrawal's session as the holder's for that operation alone: its dry run is answered, and the next
/// operation in that session, answered as the world names sessions, is refused, since nothing was kept. A withdrawal
/// that names no session is still refused.
// verifies: REQ-CAT-4
#[test]
fn reserve_takes_a_withdrawals_session_for_that_operation_alone_where_the_world_names_none() {
    let mut sim = reserve();
    let named = sim.answer_in(
        &dry_withdrawal("tx-s1", Some("sess-of-the-order")),
        &Behaviour::default(),
        &[],
    );
    assert_eq!(outcome(&named.body)["status"], "dry_run_accepted");
    assert!(named.entry.is_none(), "a dry run makes no entry");
    // Nothing kept: the same session, once the world names its own, is another session.
    let after = sim.answer_in(
        &dry_withdrawal("tx-s2", Some("sess-of-the-order")),
        &Behaviour::default(),
        &["sess-the-world-issued".to_owned()],
    );
    assert_eq!(outcome(&after.body)["status"], "refused");
}

/// A withdrawal dry run that names no session is refused whether or not the world names sessions: there is no session
/// to take as the holder's.
// verifies: REQ-CAT-4
#[test]
fn withdrawal_naming_no_session_is_still_refused() {
    let mut sim = reserve();
    for sessions in [Vec::new(), vec!["sess-the-world-issued".to_owned()]] {
        let answer = sim.answer_in(
            &dry_withdrawal("tx-none", None),
            &Behaviour::default(),
            &sessions,
        );
        assert_eq!(
            outcome(&answer.body)["status"],
            "refused",
            "the world names {sessions:?}"
        );
    }
}

/// Where the world names sessions, a withdrawal under one it doesn't name is another session, refused as the role
/// suite's probe expects ("another session"); one it names is answered.
// verifies: REQ-CAT-4
#[test]
fn foreign_session_is_still_refused_where_the_world_names_sessions() {
    let mut sim = reserve();
    let issued = ["sess-the-world-issued".to_owned()];
    let foreign = format!("{}-another", context().session);
    let refused = sim.answer_in(
        &dry_withdrawal("tx-foreign", Some(&foreign)),
        &Behaviour::default(),
        &issued,
    );
    assert_eq!(outcome(&refused.body)["status"], "refused");
    let answered = sim.answer_in(
        &dry_withdrawal("tx-issued", Some("sess-the-world-issued")),
        &Behaviour::default(),
        &issued,
    );
    assert_eq!(outcome(&answered.body)["status"], "dry_run_accepted");
}

/// A dry run's answer holds from its question (`T-030-16`, part 4a): asked after the stand-in's own fixed validity has
/// passed, as on a deployment's own clock, it is valid for an hour from the question; asked before, as every scenario's
/// question is, it keeps the stand-in's own.
// verifies: REQ-QTE-1
#[test]
fn dry_run_asked_after_the_stand_ins_fixed_validity_is_valid_from_its_question() {
    let mut sim = reserve();
    let deposit = |made_at: &str| {
        let mut asked = operation(
            &context(),
            json!({
                "kind": "deposit", "transaction": "tx-dry", "provider": "sim-reserve",
                "origin": "sim-reserve-ledger", "destination": { "network": "sim-reserve-bank" },
                "asset": "COP", "amount": "1000000", "dry_run": true,
                "inputs": { "beneficiary.bank_account": "acct-1" },
            }),
        );
        asked.made_at = made_at.to_owned();
        asked
    };
    let late = sim.answer(&deposit("2026-12-04T10:00:00.5Z"), &Behaviour::default());
    assert_eq!(outcome(&late.body)["status"], "dry_run_accepted");
    assert_eq!(outcome(&late.body)["valid_until"], "2026-12-04T11:00:00Z");
    let early = sim.answer(&deposit("2026-11-09T00:00:00Z"), &Behaviour::default());
    assert_eq!(outcome(&early.body)["valid_until"], "2026-11-13T15:04:05Z");
}

/// The reserve the standalone test deployment runs (`sim-reserve-settled`): a withdrawal from its private bank into its
/// public ledger succeeds and the one movement it makes is recorded on the ledger's network, which a reader serves.
// verifies: REQ-ORD-33, REQ-MOD-4
#[test]
fn the_standalone_reserve_withdraws_into_its_public_ledger_and_records_it_there() {
    let mut sim = Simulated::new(Spec::of(Role::Reserve, "sim-reserve-settled"), &context());
    let operation = operation(
        &context(),
        json!({
            "kind": "withdrawal",
            "transaction": "tx-1",
            "provider": "sim-reserve-settled",
            "session": context().session,
            "origin": { "network": "sim-reserve-settled-bank" },
            "destination": "sim-reserve-settled-ledger",
            "asset": "COP",
            "amount": "100000",
            "dry_run": false,
            "inputs": { "payer.bank_account": "acct-1" },
        }),
    );
    let answer = sim.answer(&operation, &Behaviour::default());
    assert_eq!(
        outcome(&answer.body)["status"],
        "succeeded",
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    let networks: Vec<&str> = answer
        .movements
        .iter()
        .map(|m| m.network.as_str())
        .collect();
    assert_eq!(networks, ["sim-reserve-settled-ledger"]);
}
