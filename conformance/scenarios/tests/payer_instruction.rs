//! A withdrawal's payer instruction, over the assembled Core and its schedule (provider-role 5.0.0): where a payment
//! method has the payer act, the reserve's withdrawal waits on the payer with its outcome unknown, and its signed result
//! carries the per-order instruction its module created. Core's tick takes it from the statement, once its signature
//! verifies, and tells it to the order's caller unchanged; an answer to Core's status question hands it on too (a later
//! statement is taken the same way, `core-orch`'s `segments` tests); a Core that reopens takes it again from the statement the evidence store kept, verified again; and
//! the payer is never shown one that its withdrawal's end, or its own `valid_until` at Core's clock, retired.

mod execution_support;
mod failure_support;

use execution_support::*;
use failure_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::intake::PartPayerInstruction;
use rutent_contracts::provider_role::{
    PayerInstruction, PayerInstructionKind, canonicalize, member, to_canonical,
};
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::OrderState;
use rutent_core_orch::intake::{Status, Told};
use rutent_core_orch::segments::SegmentOutcome;
use rutent_scenarios::assembly::Core;
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::harness::Scenario;
use rutent_scenarios::kit::{AMOUNT, RESERVE, id};
use rutent_scenarios::on_tick::OnTick;

/// A made-up per-order key the reserve's module created for the order, valid until long after any scenario's clock.
fn per_order_key() -> PayerInstruction {
    PayerInstruction {
        kind: PayerInstructionKind::Key,
        value: "made-up-per-order-key/0001/\u{e9}\"quoted\"".to_owned(),
        valid_until: "2099-01-01T00:00:00Z".to_owned(),
    }
}

/// The world of one order whose withdrawal waits on the payer: Core, the request, the order and the withdrawal's segment.
struct Waiting {
    core: Core,
    request: Id,
    order: Id,
    withdrawal: Id,
}

/// The order `name` over [`RESERVE`], accepted and run on a tick, its withdrawal answered as `behaviour` says and the
/// run's own status question refused, so the withdrawal's outcome stays unknown.
fn waiting(name: &str, behaviour: Behaviour) -> Waiting {
    waiting_beside(name, behaviour, &[RESERVE])
}

/// [`waiting`], with `providers` installed beside the reserve.
fn waiting_beside(name: &str, behaviour: Behaviour, providers: &[&str]) -> Waiting {
    let (mut core, session) = core_with("AC-5", providers);
    let order = accepted(&mut core, within(name, &session, AMOUNT, RESERVE, OTHER));
    core.world().script_for(RESERVE, "withdrawal", behaviour);
    core.world()
        .script_for(RESERVE, "status_query", Behaviour::act(Act::Refuse));
    let ran = core.ran_on_tick(&order).expect("the order ran");
    let segments = segments_of(&ran);
    assert!(
        matches!(segments[0].outcome, SegmentOutcome::Unknown(_)),
        "the withdrawal waits: {segments:?}"
    );
    Waiting {
        core,
        request: id(name),
        order,
        withdrawal: segments[0].segment.clone(),
    }
}

/// The withdrawal left unknown on its reserve's own signed word, which carries `instruction`.
fn waiting_on_the_payer(name: &str, instruction: PayerInstruction) -> Waiting {
    waiting(
        name,
        Behaviour {
            act: Act::Unknown,
            payer_instruction: Some(instruction),
            ..Behaviour::default()
        },
    )
}

/// The payer instructions the customer is told of its request now, where it is told the order accepted.
fn told_instructions(core: &mut Core, request: &Id) -> Vec<PartPayerInstruction> {
    match core.told_customer(request) {
        Some(Told::Exists {
            status: Status::Accepted {
                payer_instructions, ..
            },
            ..
        }) => payer_instructions,
        other => panic!("not told accepted: {other:?}"),
    }
}

/// The canonical form of the payer instruction the withdrawal's latest result Core kept carries: what its reserve's
/// signature covers.
fn as_signed(core: &mut Core, order: &Id, withdrawal: &Id) -> Vec<u8> {
    let kept = core.kept_result(order, withdrawal).expect("a result kept");
    canonicalize(
        member(&kept, &["statement", "payer_instruction"])
            .unwrap()
            .expect("the kept result carries a payer instruction"),
    )
    .unwrap()
}

/// Core's schedule asks the reserve again at its cadence, on the first tick it is due.
fn asked_again(core: &mut Core, withdrawal: &Id) {
    core.set_status_cadence(RESERVE, 10);
    for _ in 0..6 {
        core.clock.advance(10);
        if core
            .tick()
            .statuses
            .iter()
            .any(|s| &s.unknown.segment == withdrawal)
        {
            return;
        }
    }
    panic!("the reserve was asked again")
}

/// The scheduled run end to end: the withdrawal waits on the payer, its outcome unknown on the reserve's signed word, and
/// the tick that ran it tells the order's caller the instruction that word carries, through the run's own path from the
/// segments to intake, exactly as the reserve signed it: its canonical form is the one inside the signed result the
/// evidence store kept.
// verifies: REQ-ORD-40, REQ-ORD-1, REQ-PRT-1
#[test]
fn a_tick_tells_the_payer_the_instruction_its_waiting_withdrawal_signed() {
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting_on_the_payer("req-payer-waits", per_order_key());
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].part, 0);
    assert_eq!(
        to_canonical(&told[0].instruction).unwrap(),
        as_signed(&mut core, &order, &withdrawal),
        "told as signed"
    );
    // Told again on the next tick, unchanged, while the withdrawal still waits.
    core.clock.advance(1);
    core.tick();
    assert_eq!(told_instructions(&mut core, &request), told);
}

/// Core restarts while the withdrawal waits on the payer: the reopened Core takes the instruction again from the
/// statement the evidence store kept, verified again, and tells the caller the same canonical bytes from the start,
/// before any tick, and after one.
// verifies: REQ-ORD-40, NFR-6, REQ-PRT-1
#[test]
fn a_reopened_core_tells_the_payer_the_same_signed_instruction() {
    let Waiting {
        core,
        request,
        order,
        withdrawal,
    } = waiting_on_the_payer("req-payer-restart", per_order_key());
    let mut core =
        Scenario::new("execution", "AC-5", given(&[RESERVE])).reopen(core, 1, &mut Reference);
    let signed = as_signed(&mut core, &order, &withdrawal);
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "told from the start: {told:?}");
    assert_eq!(to_canonical(&told[0].instruction).unwrap(), signed);
    core.clock.advance(1);
    core.tick();
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(to_canonical(&told[0].instruction).unwrap(), signed);
}

/// A reopened Core rebuilds the instruction only from the signed statement itself: where the evidence store can't read
/// the withdrawal's result back, or answers bytes whose signature doesn't verify (the instruction changed after the
/// reserve signed it), it holds none, failing closed. As kept, it holds the one the reserve signed.
// verifies: REQ-ORD-40, REQ-PRT-1, REQ-AUD-13
#[test]
fn a_reopened_core_holds_no_instruction_it_cannot_read_back_or_verify() {
    let Waiting {
        mut core, order, ..
    } = waiting_on_the_payer("req-payer-unread", per_order_key());
    let carries = |bytes: &[u8]| {
        member(bytes, &["statement", "payer_instruction"])
            .ok()
            .flatten()
            .is_some()
    };
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
    assert_eq!(held, vec![(0, per_order_key())], "as kept");
    let held = core
        .payer_instructions_reopened(&order, &mut |_, bytes| (!carries(&bytes)).then_some(bytes));
    assert!(held.is_empty(), "unreadable: {held:?}");
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| {
        if !carries(&bytes) {
            return Some(bytes);
        }
        let mut changed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        changed["statement"]["payer_instruction"]["value"] = "made-up-key-of-someone-else".into();
        Some(serde_json::to_vec(&changed).unwrap())
    });
    assert!(held.is_empty(), "its signature fails: {held:?}");
}

/// The withdrawal's own word carried no instruction, but its reserve's answer to Core's status question, at its
/// cadence, carries one in the result it nests, the withdrawal still waiting on the payer: the tick tells it, as signed.
// verifies: REQ-ORD-1, REQ-ORD-40, REQ-PRT-1
#[test]
fn a_status_answer_hands_the_payer_the_instruction_it_carries() {
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting("req-payer-status", Behaviour::act(Act::Unknown));
    assert!(told_instructions(&mut core, &request).is_empty());
    core.world().script_for(
        RESERVE,
        "status_query",
        Behaviour {
            payer_instruction: Some(per_order_key()),
            ..Behaviour::default()
        },
    );
    asked_again(&mut core, &withdrawal);
    assert!(core.is_unknown(&order, &withdrawal), "it still waits");
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        to_canonical(&told[0].instruction).unwrap(),
        as_signed(&mut core, &order, &withdrawal)
    );
}

/// Once the reserve answers Core's status question that the withdrawal succeeded (the payer paid), the instruction is
/// told no more: it is retired, and nothing of it is left held for the order. The statement that carried it stays in
/// the log as the reserve's evidence.
// verifies: REQ-ORD-40, REQ-ORD-1, REQ-CPL-11
#[test]
fn an_instruction_is_told_no_more_once_its_withdrawal_succeeded() {
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting_on_the_payer("req-payer-paid", per_order_key());
    assert_eq!(told_instructions(&mut core, &request).len(), 1);
    core.world()
        .script_for(RESERVE, "status_query", Behaviour::default());
    asked_again(&mut core, &withdrawal);
    assert!(
        !core.is_unknown(&order, &withdrawal),
        "settled on the answer"
    );
    let told = core.told_customer(&request);
    assert!(
        !serde_json::to_string(&told)
            .unwrap()
            .contains("payer_instruction"),
        "told no more: {told:?}"
    );
    assert_eq!(core.held_payer_instructions(), 0, "none left behind");
    assert!(
        core.log().entries().iter().any(|(_, e)| matches!(e,
            rutent_contracts::core_internal::Entry::Stated(s)
                if s.about.as_ref().and_then(|a| a.segment.as_ref()) == Some(&withdrawal)
                    && s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE)),
        "the statement stays in the log"
    );
}

/// An instruction past its own `valid_until` at Core's clock is told no more, though the withdrawal still waits: the
/// time is the platform's, never one the module states.
// verifies: REQ-ORD-40, REQ-CPL-11
#[test]
fn an_instruction_is_told_no_more_past_its_validity_at_cores_clock() {
    let (core, _) = core_with("AC-5", &[RESERVE]);
    let until = rutent_prov::catalogue::Instant(core.clock.instant().0 + 600)
        .rfc3339()
        .expect("a time");
    drop(core);
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting_on_the_payer(
        "req-payer-lapses",
        PayerInstruction {
            valid_until: until,
            ..per_order_key()
        },
    );
    assert_eq!(told_instructions(&mut core, &request).len(), 1, "valid now");
    core.clock.advance(601);
    assert!(
        told_instructions(&mut core, &request).is_empty(),
        "past its validity, at Core's clock"
    );
    assert!(
        core.is_unknown(&order, &withdrawal),
        "though it still waits"
    );
}

/// A made-up per-order reference, `n`.
fn per_order_reference(n: u32) -> PayerInstruction {
    per_order_reference_until(n, "2099-01-01T00:00:00Z")
}

/// [`per_order_reference`], valid until `valid_until`.
fn per_order_reference_until(n: u32, valid_until: &str) -> PayerInstruction {
    PayerInstruction {
        kind: PayerInstructionKind::Reference,
        value: format!("made-up-per-order-reference/{n}"),
        valid_until: valid_until.to_owned(),
    }
}

/// The reserve's status answer carrying the first reference, as the reserve signs it when it says it made that result
/// half a second later than the platform's time: the result made last of the two the scenario asks for, so the second,
/// made at the platform's time, is the older.
fn first_made_later(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    let mut answer: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
    let nested = &mut answer["statement"]["outcome"]["result"];
    if nested["statement"]["payer_instruction"]["value"] != per_order_reference(1).value {
        return bytes;
    }
    let made_at = nested["made_at"].as_str().expect("a time").to_owned();
    let whole = made_at.strip_suffix('Z').expect("UTC");
    assert!(!whole.contains('.'), "{made_at}");
    nested["made_at"] = format!("{whole}.5Z").into();
    assert!(world.sign_as(RESERVE, nested));
    assert!(world.sign_as(RESERVE, &mut answer));
    serde_json::to_vec(&answer).expect("JSON")
}

/// The withdrawal handed over as `withdrawal` says, left unknown, then Core's status question answered in turn as each
/// of `answers` says, with [`first_made_later`] on the way: what each answer left the order's caller told.
fn answered_in_turn(
    name: &str,
    withdrawal: Behaviour,
    answers: Vec<Behaviour>,
) -> (Waiting, Vec<Vec<PartPayerInstruction>>) {
    let mut waiting = waiting(name, withdrawal);
    waiting.core.faults.status_answer = Some(first_made_later);
    let mut told = Vec::new();
    for answer in answers {
        waiting
            .core
            .world()
            .script_for(RESERVE, "status_query", answer);
        asked_again(&mut waiting.core, &waiting.withdrawal);
        assert!(
            waiting.core.is_unknown(&waiting.order, &waiting.withdrawal),
            "it still waits"
        );
        told.push(told_instructions(&mut waiting.core, &waiting.request));
    }
    (waiting, told)
}

/// An answer to Core's status question still waiting on the payer and carrying `instruction`.
fn pending_with(instruction: PayerInstruction) -> Behaviour {
    Behaviour {
        payer_instruction: Some(instruction),
        ..Behaviour::default()
    }
}

/// The reserve answers Core's status question about the waiting withdrawal twice, first with the reference whose result
/// it signed as made later ([`first_made_later`]), then with one made earlier than that, the older after the newer in
/// the log: what each answer left the order's caller told.
fn answered_newer_then_older(name: &str) -> (Waiting, Vec<Vec<PartPayerInstruction>>) {
    answered_in_turn(
        name,
        Behaviour::act(Act::Unknown),
        vec![
            pending_with(per_order_reference(1)),
            pending_with(per_order_reference(2)),
        ],
    )
}

/// Live: once the newer reference is told, the older one answered after it never replaces it.
// verifies: REQ-ORD-40, REQ-ORD-1
#[test]
fn a_payer_is_never_moved_back_to_an_older_instruction() {
    let (_, told) = answered_newer_then_older("req-payer-order-live");
    for (n, told) in told.iter().enumerate() {
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            told[0].instruction,
            per_order_reference(1),
            "after answer {}: the newer one is told",
            n + 1
        );
    }
}

/// Reopened: with both statements in the evidence store, the older after the newer in the log, a reopened Core holds
/// and tells the newer.
// verifies: REQ-ORD-40, NFR-6
#[test]
fn a_reopened_core_holds_the_newer_of_two_instructions_whatever_the_logs_order() {
    let (
        Waiting {
            mut core,
            request,
            order,
            ..
        },
        _,
    ) = answered_newer_then_older("req-payer-order-reopened");
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
    assert_eq!(held, vec![(0, per_order_reference(1))], "the newer is held");
    let mut core =
        Scenario::new("execution", "AC-5", given(&[RESERVE])).reopen(core, 1, &mut Reference);
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        told[0].instruction,
        per_order_reference(1),
        "the newer is told"
    );
}

/// Reopened, the newer statement lost: where the evidence store can't read the newer one back, or answers bytes whose
/// signature fails, a reopened Core holds nothing from the rest of that log, the older readable one after it included,
/// so the payer is told nothing until the reserve's next answer rather than an instruction a live Core had already
/// replaced. With every statement read back as kept, it holds the newer.
// verifies: REQ-ORD-40, NFR-6, REQ-AUD-13
#[test]
fn a_reopened_core_holds_nothing_after_a_statement_it_cannot_read_back_or_verify() {
    let (
        Waiting {
            mut core, order, ..
        },
        _,
    ) = answered_newer_then_older("req-payer-order-lost");
    let newer = |bytes: &[u8]| {
        member(bytes, &["statement", "payer_instruction"])
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_slice::<PayerInstruction>(raw).ok())
            == Some(per_order_reference(1))
    };
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
    assert_eq!(
        held,
        vec![(0, per_order_reference(1))],
        "as kept: the newer"
    );
    let held =
        core.payer_instructions_reopened(&order, &mut |_, bytes| (!newer(&bytes)).then_some(bytes));
    assert!(held.is_empty(), "the newer unreadable: {held:?}");
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| {
        if !newer(&bytes) {
            return Some(bytes);
        }
        let mut changed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        changed["statement"]["payer_instruction"]["valid_until"] = "2098-01-01T00:00:00Z".into();
        Some(serde_json::to_vec(&changed).unwrap())
    });
    assert!(held.is_empty(), "the newer's signature fails: {held:?}");
}

/// The reserve's status answer carrying no instruction, as the reserve signs it when it says the withdrawal failed,
/// with its own evidence, half a second later than the platform's time; any other answer as it came.
fn failed_made_later(world: &rutent_scenarios::sim::SimWorld, bytes: Vec<u8>) -> Vec<u8> {
    let mut answer: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
    let nested = &mut answer["statement"]["outcome"]["result"];
    if !nested.is_object() || !nested["statement"]["payer_instruction"].is_null() {
        return bytes;
    }
    let transaction = nested["statement"]["transaction"]
        .as_str()
        .expect("a transaction")
        .to_owned();
    nested["statement"]["outcome"] = serde_json::json!({
        "status": "failed",
        "evidence": [{ "grade": 3, "reference": format!("{RESERVE}:{transaction}"), "by": RESERVE }],
    });
    let made_at = nested["made_at"].as_str().expect("a time").to_owned();
    let whole = made_at.strip_suffix('Z').expect("UTC");
    nested["made_at"] = format!("{whole}.5Z").into();
    assert!(world.sign_as(RESERVE, nested));
    assert!(world.sign_as(RESERVE, &mut answer));
    serde_json::to_vec(&answer).expect("JSON")
}

/// The reserve's status answers for the waiting withdrawal: first that it failed (a word Core settles nothing on here,
/// made later, [`failed_made_later`]), then an older one still waiting on the payer with a reference.
fn failed_then_older_pending(name: &str) -> (Waiting, Vec<Vec<PartPayerInstruction>>) {
    let mut waiting = waiting(name, Behaviour::act(Act::Unknown));
    waiting.core.faults.status_answer = Some(failed_made_later);
    let mut told = Vec::new();
    for answer in [Behaviour::default(), pending_with(per_order_reference(2))] {
        waiting
            .core
            .world()
            .script_for(RESERVE, "status_query", answer);
        asked_again(&mut waiting.core, &waiting.withdrawal);
        if told.is_empty() {
            let word: serde_json::Value = serde_json::from_slice(
                &waiting
                    .core
                    .kept_result(&waiting.order, &waiting.withdrawal)
                    .expect("kept"),
            )
            .expect("JSON");
            assert_eq!(word["statement"]["outcome"]["status"], "failed", "{word}");
        }
        assert!(
            waiting.core.is_unknown(&waiting.order, &waiting.withdrawal),
            "it still waits"
        );
        told.push(told_instructions(&mut waiting.core, &waiting.request));
    }
    (waiting, told)
}

/// Live: once the reserve's status answer says the withdrawal failed, a pending answer made before it, arriving after,
/// tells the payer nothing; the order is still accepted and its withdrawal still unknown.
// verifies: REQ-ORD-40, REQ-ORD-1
#[test]
fn a_pending_answer_after_the_withdrawal_ended_tells_the_payer_nothing() {
    let (_, told) = failed_then_older_pending("req-payer-ended-live");
    assert!(told[0].is_empty(), "after the final word: {:?}", told[0]);
    assert!(told[1].is_empty(), "after the older pending: {:?}", told[1]);
}

/// Reopened: with the final word and the older pending one after it in the log, a reopened Core holds nothing; and a
/// pending answer that arrives live after the reopen tells the payer nothing either.
// verifies: REQ-ORD-40, NFR-6
#[test]
fn a_reopened_core_keeps_an_ended_withdrawals_instruction_retired() {
    let (
        Waiting {
            mut core,
            request,
            order,
            withdrawal,
        },
        _,
    ) = failed_then_older_pending("req-payer-ended-reopened");
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
    assert!(held.is_empty(), "reopened: {held:?}");
    let mut core =
        Scenario::new("execution", "AC-5", given(&[RESERVE])).reopen(core, 1, &mut Reference);
    assert!(
        told_instructions(&mut core, &request).is_empty(),
        "from the start"
    );
    core.faults.status_answer = Some(first_made_later);
    core.world().script_for(
        RESERVE,
        "status_query",
        pending_with(per_order_reference(3)),
    );
    asked_again(&mut core, &withdrawal);
    let told = told_instructions(&mut core, &request);
    assert!(
        told.is_empty(),
        "a pending answer after the reopen: {told:?}"
    );
}

/// Two references made at the same time (the platform stamps both with the operation's time): the one valid until later
/// is told, whichever arrives first, live and on reopen; one made earlier but valid until later never replaces the one
/// told.
// verifies: REQ-ORD-40, NFR-6
#[test]
fn of_two_instructions_made_at_the_same_time_the_one_valid_until_later_is_told() {
    let shorter = per_order_reference_until(3, "2099-01-01T00:00:00Z");
    let longer = per_order_reference_until(4, "2100-01-01T00:00:00Z");
    for (name, answers) in [
        ("req-payer-until-a", vec![shorter.clone(), longer.clone()]),
        ("req-payer-until-b", vec![longer.clone(), shorter.clone()]),
    ] {
        let (
            Waiting {
                mut core, order, ..
            },
            told,
        ) = answered_in_turn(
            name,
            Behaviour::act(Act::Unknown),
            answers.into_iter().map(pending_with).collect(),
        );
        assert_eq!(told[1].len(), 1, "{name}: {told:?}");
        assert_eq!(told[1][0].instruction, longer, "{name}: live");
        let held = core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
        assert_eq!(held, vec![(0, longer.clone())], "{name}: reopened");
    }
    let newer = per_order_reference_until(1, "2099-01-01T00:00:00Z");
    let (
        Waiting {
            mut core, order, ..
        },
        told,
    ) = answered_in_turn(
        "req-payer-until-older",
        Behaviour::act(Act::Unknown),
        vec![pending_with(newer.clone()), pending_with(longer.clone())],
    );
    assert_eq!(
        told[1][0].instruction, newer,
        "live: the older one never replaces it"
    );
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
    assert_eq!(held, vec![(0, newer)], "reopened");
}

/// The operator sets the evidence floor on each of the reserve's tuples to a public record, above what the reserve's
/// signed word grades to: a success it states then settles nothing.
fn floor_above_the_reserve(core: &mut Core) {
    let tuples: Vec<_> = core
        .installed
        .iter()
        .filter(|one| one.advertisement.statement().statement.provider == RESERVE)
        .flat_map(|one| rutent_prov::catalogue::tuples_of(&one.advertisement.statement().statement))
        .collect();
    assert!(!tuples.is_empty());
    for tuple in tuples {
        core.set_evidence_floor(
            tuple,
            rutent_contracts::provider_role::EvidenceGrade::PublicRecord,
        );
    }
}

/// A success below the evidence floor ends the withdrawal's instruction all the same: the reserve's status answer says
/// the withdrawal succeeded, graded below the floor the operator set after the run, so the withdrawal stays unknown and
/// the order where it was; a pending answer the reserve gives after it tells the payer nothing.
// verifies: REQ-ORD-40, REQ-AUZ-4, REQ-ORD-39
#[test]
fn a_success_below_the_floor_retires_the_instruction_all_the_same() {
    let name = "req-payer-below-floor";
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting(name, Behaviour::late());
    floor_above_the_reserve(&mut core);
    core.world()
        .script_for(RESERVE, "status_query", Behaviour::default());
    asked_again(&mut core, &withdrawal);
    let word: serde_json::Value =
        serde_json::from_slice(&core.kept_result(&order, &withdrawal).expect("kept"))
            .expect("JSON");
    assert_eq!(
        word["statement"]["outcome"]["status"], "succeeded",
        "{word}"
    );
    assert!(
        core.is_unknown(&order, &withdrawal),
        "below the floor, it settles nothing"
    );
    assert_eq!(
        state(&mut core, &order),
        rutent_contracts::state_machine::OrderState::NotPastFirstSegment,
        "the order is held where it was"
    );
    core.world().script_for(
        RESERVE,
        "status_query",
        pending_with(per_order_reference(2)),
    );
    asked_again(&mut core, &withdrawal);
    assert!(core.is_unknown(&order, &withdrawal), "it still waits");
    let told = told_instructions(&mut core, &request);
    assert!(
        told.is_empty(),
        "a pending answer after the success: {told:?}"
    );
}

/// Whether `bytes`, a kept statement, carries `instruction`: as the reserve's result does, or as the result a status
/// answer nests.
fn carries(bytes: &[u8], instruction: &PayerInstruction) -> bool {
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let wanted = serde_json::to_value(instruction).expect("an instruction serialises");
    value["statement"]["payer_instruction"] == wanted
        || value["statement"]["outcome"]["result"]["statement"]["payer_instruction"] == wanted
}

/// Reopened past a statement it can't read back, a Core still finds the reserve's final word after it: the reserve's
/// pending answer carrying the first reference is lost, and then its status answer says the withdrawal succeeded,
/// below the evidence floor, so the withdrawal stays unknown. The reopened Core holds nothing, and an older pending
/// answer arriving live after the reopen tells the payer nothing, as a Core that never stopped would refuse it.
// verifies: REQ-ORD-40, NFR-6, REQ-AUZ-4
#[test]
fn a_reopened_core_finds_the_final_word_after_a_statement_it_cannot_read_back() {
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting("req-payer-lost-then-final", Behaviour::late());
    floor_above_the_reserve(&mut core);
    core.world().script_for(
        RESERVE,
        "status_query",
        pending_with(per_order_reference(1)),
    );
    asked_again(&mut core, &withdrawal);
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "the pending answer is told: {told:?}");
    core.world()
        .script_for(RESERVE, "status_query", Behaviour::default());
    asked_again(&mut core, &withdrawal);
    assert!(
        core.is_unknown(&order, &withdrawal),
        "below the floor, it settles nothing"
    );
    assert!(
        told_instructions(&mut core, &request).is_empty(),
        "retired live"
    );
    let lost = per_order_reference(1);
    core.segments_reopened_reading(&mut |_, bytes| (!carries(&bytes, &lost)).then_some(bytes));
    assert!(
        core.payer_instructions_reopened(&order, &mut |_, bytes| (!carries(&bytes, &lost))
            .then_some(bytes))
            .is_empty(),
        "reopened past the lost statement: nothing held"
    );
    core.world().script_for(
        RESERVE,
        "status_query",
        pending_with(per_order_reference(2)),
    );
    asked_again(&mut core, &withdrawal);
    let told = told_instructions(&mut core, &request);
    assert!(
        told.is_empty(),
        "an older pending answer after the reopen: {told:?}"
    );
}

/// Reopened past a statement it can't read back, with no final word after it: the reopened Core holds nothing, the
/// readable pending answer after the lost one included, and the reserve's next answer, arriving live, is told.
// verifies: REQ-ORD-40, NFR-6
#[test]
fn a_reopened_core_takes_the_reserves_next_answer_after_a_statement_it_cannot_read_back() {
    let (
        Waiting {
            mut core,
            request,
            order,
            withdrawal,
        },
        _,
    ) = answered_in_turn(
        "req-payer-lost-then-pending",
        Behaviour::act(Act::Unknown),
        vec![
            pending_with(per_order_reference(1)),
            pending_with(per_order_reference(2)),
        ],
    );
    let lost = per_order_reference(1);
    core.segments_reopened_reading(&mut |_, bytes| (!carries(&bytes, &lost)).then_some(bytes));
    assert!(
        told_instructions(&mut core, &request).is_empty(),
        "nothing held after the lost statement"
    );
    core.world().script_for(
        RESERVE,
        "status_query",
        pending_with(per_order_reference(3)),
    );
    asked_again(&mut core, &withdrawal);
    assert!(core.is_unknown(&order, &withdrawal), "it still waits");
    let told = told_instructions(&mut core, &request);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        told[0].instruction,
        per_order_reference(3),
        "the next answer is told"
    );
}

/// A second reserve installed beside the withdrawal's: a maker whose signature Core can verify, though it is not the
/// withdrawal's reserve.
const SECOND_RESERVE: &str = "sim-reserve-b";

/// Reopened, a Core passes over a kept statement about the withdrawal's transaction whose signature verifies but that a
/// live Core took as saying nothing of the instruction, as that Core did: one another maker signed, and one the
/// withdrawal's own reserve signed that doesn't count (here naming another transaction). The newer instruction before
/// it is still held, and the payer still told it. One whose signature fails still drops it.
// verifies: REQ-ORD-40, NFR-6, REQ-AUD-13
#[test]
fn a_reopened_core_passes_over_a_verified_statement_a_live_core_ignored() {
    let mut waiting = waiting_beside(
        "req-payer-other-maker",
        Behaviour::act(Act::Unknown),
        &[RESERVE, SECOND_RESERVE],
    );
    waiting.core.faults.status_answer = Some(first_made_later);
    for n in [1, 2] {
        waiting.core.world().script_for(
            RESERVE,
            "status_query",
            pending_with(per_order_reference(n)),
        );
        asked_again(&mut waiting.core, &waiting.withdrawal);
    }
    let Waiting {
        mut core,
        request,
        order,
        withdrawal,
    } = waiting;
    let older = per_order_reference(2);
    let older_bytes = core.kept_result(&order, &withdrawal).expect("kept");
    assert!(
        carries(&older_bytes, &older),
        "the older answer is the one kept last"
    );
    let world = core.world();
    let restated = |maker: &str, change: &dyn Fn(&mut serde_json::Value), bytes: &[u8]| {
        let mut word: serde_json::Value = serde_json::from_slice(bytes).expect("JSON");
        let result = if word["statement"]["outcome"]["result"].is_object() {
            &mut word["statement"]["outcome"]["result"]
        } else {
            &mut word
        };
        result["maker"] = maker.into();
        change(result);
        assert!(world.sign_as(maker, result), "{maker} signs");
        serde_json::to_vec(result).expect("JSON")
    };
    let by_another_maker = restated(SECOND_RESERVE, &|_| {}, &older_bytes);
    let of_another_transaction = restated(
        RESERVE,
        &|result| result["statement"]["transaction"] = "made-up-other-transaction".into(),
        &older_bytes,
    );
    for (case, replacement) in [
        ("another maker's", by_another_maker),
        ("the reserve's, not counted", of_another_transaction),
    ] {
        let held = core.payer_instructions_reopened(&order, &mut |_, bytes| {
            Some(if carries(&bytes, &older) {
                replacement.clone()
            } else {
                bytes
            })
        });
        assert_eq!(
            held,
            vec![(0, per_order_reference(1))],
            "{case}: the newer is held"
        );
    }
    let mut tampered: serde_json::Value = serde_json::from_slice(&older_bytes).expect("JSON");
    let result = if tampered["statement"]["outcome"]["result"].is_object() {
        &mut tampered["statement"]["outcome"]["result"]
    } else {
        &mut tampered
    };
    result["statement"]["payer_instruction"]["value"] = "made-up-reference-of-someone-else".into();
    let tampered = serde_json::to_vec(&tampered).expect("JSON");
    let held = core.payer_instructions_reopened(&order, &mut |_, bytes| {
        Some(if carries(&bytes, &older) {
            tampered.clone()
        } else {
            bytes
        })
    });
    assert!(held.is_empty(), "its signature fails: {held:?}");
    assert_eq!(told_instructions(&mut core, &request).len(), 1);
}

/// The order declared stuck past its time, no status question put again, and its report job run on the next tick.
fn gone_stuck(core: &mut Core) {
    core.set_status_cadence(RESERVE, u64::MAX);
    core.set_cadence(rutent_core_orch::schedule::Job::StuckReports, 1);
    core.clock.advance(2 * rutent_scenarios::kit::DECLARED + 5);
    core.tick();
}

/// The instructions of `told`, without the parts.
fn instructions(told: &[PartPayerInstruction]) -> Vec<&PayerInstruction> {
    told.iter().map(|one| &one.instruction).collect()
}

/// Reopened past a statement it can't read back, a Core holds no instruction older than the lost one. The reporting step
/// of the part, stuck afterwards, only reads what is kept: it never gives the payer an instruction the reopening dropped.
// verifies: REQ-ORD-40, NFR-6, REQ-ORD-1
#[test]
fn a_stuck_parts_report_job_never_gives_the_payer_a_dropped_instruction_again() {
    let (
        Waiting {
            mut core,
            request,
            order,
            ..
        },
        _,
    ) = answered_in_turn(
        "req-payer-stuck-dropped",
        Behaviour::act(Act::Unknown),
        vec![
            pending_with(per_order_reference(1)),
            pending_with(per_order_reference(2)),
        ],
    );
    let lost = per_order_reference(1);
    core.segments_reopened_reading(&mut |_, bytes| (!carries(&bytes, &lost)).then_some(bytes));
    assert!(told_instructions(&mut core, &request).is_empty());
    gone_stuck(&mut core);
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    for _ in 0..3 {
        core.clock.advance(10);
        core.tick();
    }
    let told = told_instructions(&mut core, &request);
    assert!(
        told.is_empty(),
        "told a dropped instruction again: {told:?}"
    );
}

/// An old instruction and then a newer one: rounds of a stuck part's report job, before and after a restart, leave the
/// payer with the newer one and give it nothing again.
// verifies: REQ-ORD-40, NFR-6
#[test]
fn report_rounds_of_a_stuck_part_leave_the_payer_the_newer_instruction() {
    let (
        Waiting {
            mut core,
            request,
            order,
            ..
        },
        _,
    ) = answered_in_turn(
        "req-payer-stuck-newer",
        Behaviour::act(Act::Unknown),
        vec![
            pending_with(per_order_reference(2)),
            pending_with(per_order_reference(1)),
        ],
    );
    // The first reference is the one its reserve signed as made later: the newer.
    let newer = per_order_reference(1);
    assert_eq!(
        instructions(&told_instructions(&mut core, &request)),
        [&newer]
    );
    gone_stuck(&mut core);
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    for round in 0..6 {
        if round == 3 {
            core.segments_reopened_reading(&mut |_, bytes| Some(bytes));
            core.payer_instructions_reopened(&order, &mut |_, bytes| Some(bytes));
        }
        core.clock.advance(10);
        core.tick();
        assert_eq!(
            instructions(&told_instructions(&mut core, &request)),
            [&newer],
            "round {round}"
        );
    }
}

/// Rounds of a stuck part's report job write nothing: the log holds after ten what it held after one.
// verifies: REQ-ORD-1, NFR-6
#[test]
fn report_rounds_of_a_stuck_part_write_nothing_new() {
    use rutent_core_orch::schedule::Job;
    let (
        Waiting {
            mut core, order, ..
        },
        _,
    ) = answered_in_turn(
        "req-payer-stuck-quiet",
        Behaviour::act(Act::Unknown),
        vec![
            pending_with(per_order_reference(1)),
            pending_with(per_order_reference(2)),
        ],
    );
    gone_stuck(&mut core);
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    for job in Job::ALL {
        if job != Job::StuckReports {
            core.set_cadence(job, u64::MAX);
        }
    }
    core.clock.advance(10);
    core.tick();
    let after_one = core.log().entries().len();
    for _ in 0..10 {
        core.clock.advance(10);
        core.tick();
    }
    assert_eq!(core.log().entries().len(), after_one);
}

/// A stuck part's move is still asked where it stands, and what a new answer carries reaches the payer as it arrives.
// verifies: REQ-ORD-40, REQ-ORD-1
#[test]
fn a_new_status_answer_of_a_stuck_part_still_reaches_the_payer() {
    let (
        Waiting {
            mut core,
            request,
            order,
            withdrawal,
        },
        _,
    ) = answered_in_turn(
        "req-payer-stuck-new",
        Behaviour::act(Act::Unknown),
        vec![pending_with(per_order_reference(2))],
    );
    gone_stuck(&mut core);
    assert_eq!(state(&mut core, &order), OrderState::Stuck);
    core.world().script_for(
        RESERVE,
        "status_query",
        pending_with(per_order_reference(1)),
    );
    asked_again(&mut core, &withdrawal);
    assert_eq!(
        instructions(&told_instructions(&mut core, &request)),
        [&per_order_reference(1)]
    );
}

/// A person at the operator's desk who may confirm and decline a reported outcome.
fn desk(core: &Core) -> rutent_contracts::core_internal::Actor {
    use rutent_core_authz::roles::Permission;
    let desk = rutent_contracts::core_internal::Actor {
        party: id("made-up-operator-desk"),
        acts: id("made-up-operator-clerk"),
        role: rutent_contracts::core_internal::Role::Operator,
        kind: rutent_contracts::core_internal::ActorKind::Person,
    };
    let mut registers = core.registers();
    registers.list(&desk);
    registers.permit(&desk, Permission::ConfirmOutcome);
    registers.permit(&desk, Permission::DeclineOutcome);
    desk
}

/// A confirmation, or else a decline, of a failed outcome nobody reported, naming `other`: Core takes `other` as
/// evidence and then refuses.
fn refused_naming(core: &mut Core, order: &Id, withdrawal: &Id, confirms: bool, other: &[u8]) {
    let desk = desk(core);
    let evidence = core.log().entries()[0].0.clone();
    let report = rutent_core_orch::schedule::ReportNamed {
        outcome: rutent_core_orch::stuck::Resolved::Failed,
        version: 1,
        evidence: &evidence,
    };
    let answered = if confirms {
        core.confirm_reported_outcome_as_core_answers(order, withdrawal, &desk, report, other)
    } else {
        core.decline_reported_outcome(order, withdrawal, &desk, report, other)
    }
    .expect("the log takes what was written");
    assert!(answered.is_err(), "no such report: {answered:?}");
    // The next tick tells the order's caller what Core holds, and asks the reserve nothing.
    core.set_status_cadence(RESERVE, u64::MAX);
    core.clock.advance(1);
    core.tick();
}

/// Reopened past the newer reference, a Core holds none. A person then names the reserve's own older statement: the
/// payer's caller is told nothing of it.
fn names_the_older_statement_after_the_instruction_was_dropped(name: &str, confirms: bool) {
    let (
        Waiting {
            mut core,
            request,
            order,
            withdrawal,
        },
        _,
    ) = answered_in_turn(
        name,
        Behaviour::act(Act::Unknown),
        vec![
            pending_with(per_order_reference(1)),
            pending_with(per_order_reference(2)),
        ],
    );
    let older = core.kept_result(&order, &withdrawal).expect("kept");
    assert!(carries(&older, &per_order_reference(2)), "the older one");
    let lost = per_order_reference(1);
    core.segments_reopened_reading(&mut |_, bytes| (!carries(&bytes, &lost)).then_some(bytes));
    assert!(told_instructions(&mut core, &request).is_empty());
    refused_naming(&mut core, &order, &withdrawal, confirms, &older);
    let told = told_instructions(&mut core, &request);
    assert!(
        told.is_empty(),
        "told a dropped instruction again: {told:?}"
    );
}

// verifies: REQ-ORD-40, NFR-6, REQ-ORD-1
#[test]
fn a_decline_naming_an_old_statement_gives_the_payer_no_instruction() {
    names_the_older_statement_after_the_instruction_was_dropped("req-payer-decline-old", false);
}

// verifies: REQ-ORD-40, NFR-6, REQ-ORD-1
#[test]
fn a_confirmation_naming_an_old_statement_gives_the_payer_no_instruction() {
    names_the_older_statement_after_the_instruction_was_dropped("req-payer-confirm-old", true);
}

/// A statement saying the withdrawal ended takes the held instruction away, whoever brings it: here a confirmation that
/// Core then refuses.
// verifies: REQ-ORD-40, REQ-ORD-1
#[test]
fn a_refused_confirmation_naming_the_withdrawals_end_retires_the_instruction() {
    let (
        Waiting {
            mut core,
            request,
            order,
            withdrawal,
        },
        told,
    ) = answered_in_turn(
        "req-payer-confirm-ended",
        Behaviour::act(Act::Unknown),
        vec![pending_with(per_order_reference(1))],
    );
    assert_eq!(told[0].len(), 1, "held: {told:?}");
    let pending = core.kept_result(&order, &withdrawal).expect("kept");
    let mut ended: serde_json::Value = serde_json::from_slice(&pending).expect("JSON");
    let transaction = ended["statement"]["transaction"]
        .as_str()
        .expect("a transaction")
        .to_owned();
    let statement = ended["statement"].as_object_mut().expect("a statement");
    statement.remove("payer_instruction");
    statement.insert(
        "outcome".to_owned(),
        serde_json::json!({
            "status": "failed",
            "evidence": [{ "grade": 3, "reference": format!("{RESERVE}:{transaction}"), "by": RESERVE }],
        }),
    );
    ended["made_at"] = core.clock.timestamp().as_str().into();
    assert!(core.world().sign_as(RESERVE, &mut ended));
    let ended = serde_json::to_vec(&ended).expect("JSON");
    refused_naming(&mut core, &order, &withdrawal, true, &ended);
    let told = told_instructions(&mut core, &request);
    assert!(told.is_empty(), "retired: {told:?}");
}
