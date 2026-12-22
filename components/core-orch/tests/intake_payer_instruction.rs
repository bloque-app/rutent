//! A withdrawal's payer instruction handed to the order's caller as its reserve signed it (provider-role 5.0.0). Where a
//! payment method has the payer act, the reserve's signed yes, and later its withdrawal's signed result, carries the
//! per-order instruction the module created. Core takes it from the statement, checked, and tells it unchanged: it never
//! rebuilds it and never reads its value.

mod intake_support;
mod rounds_support;
mod snapshot_support;

use intake_support::*;
use rounds_support::{Sim, customer};
use rutent_contracts::intake::{PartPayerInstruction, Status as ToldStatus, Told as ToldAnswer};
use rutent_contracts::provider_role::{PayerInstruction, canonicalize, member, to_canonical};
use rutent_core_orch::intake::{Status, Told};
use serde_json::{Value, json};
use snapshot_support::RESERVE;

/// A made-up per-order QR payload, valid until a time long after any answer here is made.
fn instruction() -> Value {
    json!({
        "kind": "qr",
        "value": "made-up-qr-payload/order-0001/\u{e9}\"quoted\"",
        "valid_until": "2099-01-01T00:00:00Z",
    })
}

fn status_of(told: &Told) -> &Status {
    match told {
        Told::Exists { status, .. } => status,
        Told::Refused { class } => panic!("refused: {class:?}"),
    }
}

/// The reserve's last withdrawal dry run's signed answer, as it was sent.
fn last_yes(sim: &Sim) -> Vec<u8> {
    sim.answered
        .iter()
        .rev()
        .find(|(provider, bytes)| {
            provider == RESERVE
                && serde_json::from_slice::<Value>(bytes).unwrap()["statement"]["kind"]
                    == "withdrawal"
        })
        .map(|(_, bytes)| bytes.clone())
        .expect("the reserve answered a withdrawal dry run")
}

/// The canonical form of the payer instruction inside `signed`, at `path`: what its maker's signature covers.
fn as_signed(signed: &[u8], path: &[&str]) -> Vec<u8> {
    let raw = member(signed, path)
        .unwrap()
        .expect("the statement carries a payer instruction");
    canonicalize(raw).unwrap()
}

/// What the core host tells the caller of `told`: Core's answer read into the intake contract's types, as the host
/// reshapes it (its JSON, the absent fields left out).
fn as_the_caller_reads_it(told: &Told) -> ToldAnswer {
    let mut value = serde_json::to_value(told).unwrap();
    strip_nulls(&mut value);
    let answer: ToldAnswer = serde_json::from_value(value).expect("the intake contract's told");
    answer.check().expect("its rules hold");
    answer
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

/// A quote whose origin reserve's yes carries a payer instruction tells it with the quote, for the part it is the
/// yes of, exactly as the reserve signed it: its canonical form, which the reserve's signature covers, is the one the
/// caller reads, through Core's told and through the intake contract the host answers in. It is no part of the quote.
// verifies: REQ-CAT-14, REQ-ORD-40, REQ-PRT-1
#[test]
fn a_quote_tells_the_reserves_payer_instruction_as_the_reserve_signed_it() {
    let mut env = Env::new();
    let mut sim = env.sim();
    sim.payer_instruction.insert(RESERVE.into(), instruction());
    let order = order_of(
        &env.open(&mut sim, &order_request("client-req-1", customer()))
            .unwrap(),
    );
    let told = env.quote(&mut sim, &order).unwrap();
    let Status::Quoted {
        payer_instructions,
        quote,
        ..
    } = status_of(&told)
    else {
        panic!("not quoted: {told:?}");
    };
    assert_eq!(payer_instructions.len(), 1, "{payer_instructions:?}");
    assert_eq!(payer_instructions[0].part, 0);
    let signed = as_signed(
        &last_yes(&sim),
        &["statement", "outcome", "payer_instruction"],
    );
    assert_eq!(
        to_canonical(&payer_instructions[0].instruction).unwrap(),
        signed,
        "Core's told carries the instruction as signed"
    );
    assert!(
        !serde_json::to_string(quote)
            .unwrap()
            .contains("payer_instruction"),
        "the quote, and so its digest, holds none of it"
    );
    let ToldAnswer::Exists {
        status: ToldStatus::Quoted {
            payer_instructions, ..
        },
        ..
    } = as_the_caller_reads_it(&told)
    else {
        panic!("the caller isn't told the quote");
    };
    assert_eq!(
        to_canonical(&payer_instructions[0].instruction).unwrap(),
        signed,
        "the caller reads the instruction as signed"
    );
}

/// A quote whose yes carries no payer instruction tells none: the field is absent, as before provider-role 5.0.0.
// verifies: REQ-ORD-19, REQ-PRT-2
#[test]
fn a_quote_whose_yes_carries_no_payer_instruction_tells_none() {
    let mut env = Env::new();
    let mut sim = env.sim();
    let order = order_of(
        &env.open(&mut sim, &order_request("client-req-1", customer()))
            .unwrap(),
    );
    let told = env.quote(&mut sim, &order).unwrap();
    let Status::Quoted {
        payer_instructions, ..
    } = status_of(&told)
    else {
        panic!("not quoted: {told:?}");
    };
    assert!(payer_instructions.is_empty());
    assert!(
        !serde_json::to_string(&told)
            .unwrap()
            .contains("payer_instruction")
    );
}

/// A yes whose payer instruction fails the contract's check (valid until before the answer was made) still stands as
/// the reserve's yes, and the order is quoted on it, but its instruction is never told: Core hands on only what the
/// check passes. The same yes with a valid instruction, the control, tells it.
// verifies: REQ-PRT-1, REQ-CAT-14
#[test]
fn a_payer_instruction_failing_the_contracts_check_is_never_told() {
    for (valid_until, told) in [("2099-01-01T00:00:00Z", 1), ("1970-01-01T00:00:01Z", 0)] {
        let mut env = Env::new();
        let mut sim = env.sim();
        let mut held = instruction();
        // The test's clock starts 2 000 seconds into 1970, so the second time is before every answer is made.
        held["valid_until"] = valid_until.into();
        sim.payer_instruction.insert(RESERVE.into(), held);
        let order = order_of(
            &env.open(&mut sim, &order_request("client-req-1", customer()))
                .unwrap(),
        );
        let quoted = env.quote(&mut sim, &order).unwrap();
        let Status::Quoted {
            payer_instructions, ..
        } = status_of(&quoted)
        else {
            panic!("{valid_until}: the yes stands, and the order is quoted on it: {quoted:?}");
        };
        assert_eq!(
            payer_instructions.len(),
            told,
            "{valid_until}: {payer_instructions:?}"
        );
    }
}

/// A yes whose payer instruction was changed after the reserve signed it is no yes of the reserve's: its signature
/// fails, so the round keeps no yes, no route stands on it, and nothing of the instruction is told (provider-role 5.0.0).
// verifies: REQ-PRT-1, REQ-CAT-14
#[test]
fn a_payer_instruction_changed_after_the_reserve_signed_its_yes_is_never_told() {
    let mut env = Env::new();
    let mut sim = env.sim();
    sim.payer_instruction.insert(RESERVE.into(), instruction());
    sim.swaps_payer_instruction.insert(RESERVE.into());
    let order = order_of(
        &env.open(&mut sim, &order_request("client-req-1", customer()))
            .unwrap(),
    );
    let quoted = env.quote(&mut sim, &order).unwrap();
    assert!(
        matches!(status_of(&quoted), Status::CantProceed { .. }),
        "the reserve's yes doesn't verify, so no route stands on it: {quoted:?}"
    );
    assert!(
        !serde_json::to_string(&quoted)
            .unwrap()
            .contains("payer_instruction"),
        "{quoted:?}"
    );
}

/// Once accepted, the order is told the payer instruction its withdrawal's signed result carries, as the segments took
/// it, unchanged, through Core's told and the intake contract the host answers in; and told again on a later read. An
/// accepted order with none is told none.
// verifies: REQ-ORD-40, REQ-ORD-19, REQ-PRT-1
#[test]
fn an_accepted_order_tells_its_withdrawals_payer_instruction_unchanged() {
    let mut env = Env::new();
    let mut sim = env.sim();
    let (order, told) = env.accepted(
        &mut sim,
        &order_request("client-req-1", customer()),
        &customer(),
    );
    assert!(
        matches!(status_of(&told), Status::Accepted { payer_instructions, .. } if payer_instructions.is_empty()),
        "{told:?}"
    );
    assert!(
        !serde_json::to_string(&told)
            .unwrap()
            .contains("payer_instruction")
    );
    let signed: PayerInstruction = serde_json::from_value(instruction()).unwrap();
    env.intake
        .payer_instructions(&order, vec![(0, signed.clone())]);
    let told = env.told_customer("client-req-1").expect("told");
    let Status::Accepted {
        payer_instructions, ..
    } = status_of(&told)
    else {
        panic!("not accepted: {told:?}");
    };
    assert_eq!(
        payer_instructions,
        &vec![PartPayerInstruction {
            part: 0,
            instruction: signed.clone()
        }]
    );
    let ToldAnswer::Exists {
        status: ToldStatus::Accepted {
            payer_instructions, ..
        },
        ..
    } = as_the_caller_reads_it(&told)
    else {
        panic!("the caller isn't told it accepted");
    };
    assert_eq!(
        to_canonical(&payer_instructions[0].instruction).unwrap(),
        canonicalize(&serde_json::to_vec(&instruction()).unwrap()).unwrap(),
        "the caller reads the instruction as signed"
    );
}
