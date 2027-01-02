//! An unknown stuck move settled across two parties of the assembled Core (`T-030-18`): an order across a reserve, an
//! exchange, a ramp and a second reserve (`rutent_conformance::sim`'s `sim-duo-*` group), its last segment refused so
//! the value rests at the second reserve's node, and the move that delivers it answered unknown by that reserve. The
//! mover's report rests on that reserve's statement; another actor's confirmation or decline rests on a statement of
//! another party to the order, the first reserve's, which the one-reserve route of `assembly_stuck.rs` can't have.
//! Every step goes through Core's own entry points, as the operator's transport calls them.

mod execution_support;

use execution_support::*;
use rutent_conformance::sim::{Act, Behaviour};
use rutent_contracts::core_internal::{
    Actor, ActorKind, Answer, Decided, Destination, Entry, Resolution, Role,
};
use rutent_contracts::router_api::{Id, PositiveAmount};
use rutent_core_authz::roles::Permission;
use rutent_core_orch::stuck::{ConfirmedReport, Moved, Resolved};
use rutent_scenarios::assembly::Core;
use rutent_scenarios::kit::{self, AMOUNT, id};
use rutent_scenarios::on_tick::OnTick;

/// Providers of three publishers on one public ledger: a route withdraws at the first reserve, converts at the exchange
/// and deposits at the second reserve.
const IN: &str = "sim-duo-in";
const EXCHANGE: &str = "sim-duo-exchange";
const OUT: &str = "sim-duo-out-usd";

fn staff(core: &Core, desk: &str, login: &str) -> Actor {
    let actor = Actor {
        party: id(desk),
        acts: id(login),
        role: Role::Operator,
        kind: ActorKind::Person,
    };
    let mut registers = core.registers();
    registers.list(&Actor {
        party: kit::operator().party,
        acts: id(desk),
        role: Role::Operator,
        kind: ActorKind::Component,
    });
    registers.list(&actor);
    actor
}

struct Across {
    core: Core,
    order: Id,
    part: Id,
    carries_out: Decided,
    bob: Actor,
    carol: Actor,
    alice: Actor,
    resolution: Resolution,
}

/// An order across the four providers, stuck at its deposit for want of a route, its value resting at the second
/// reserve's node; alice decides to deliver it from there, bob moves, and the second reserve answers unknown.
fn unknown_across() -> Across {
    let (mut core, session) = core_with("AC-6", &[IN, EXCHANGE, OUT]);
    let request = request(
        "req-across",
        &session,
        AMOUNT,
        IN,
        outer("sim-duo-in-bank", "COP"),
        outer("sim-duo-out-usd-bank", "USD"),
        OUT,
        OTHER,
        "lowest_total_cost",
    );
    let order = accepted(&mut core, request);
    let part = core.first_part(&order).expect("a started order");
    core.faults.refuse_begin = Some(1);
    core.ran_on_tick(&order).expect("the order runs");
    for _ in 0..4 {
        core.world()
            .script_dry_run(EXCHANGE, "conversion", Behaviour::act(Act::Refuse));
    }
    for _ in 0..6 {
        if core.is_stuck(&order, &part) {
            break;
        }
        core.tick();
    }
    assert!(core.is_stuck(&order, &part), "the part is stuck");
    let alice = staff(&core, "desk-a", "alice");
    let bob = staff(&core, "desk-b", "bob");
    let carol = staff(&core, "desk-c", "carol");
    {
        let mut registers = core.registers();
        registers.permit(&alice, Permission::DecideStuck);
        registers.permit(&bob, Permission::MoveStuck);
        registers.permit(&carol, Permission::ConfirmOutcome);
        registers.permit(&carol, Permission::DeclineOutcome);
    }
    // The value rests at the public ledger the first reserve withdrew into: only that reserve, which has a settled segment
    // of the part, delivers it, to its own bank, back to the payer's account there.
    let destination: Destination = serde_json::from_value(serde_json::json!({
        "reserve": IN,
        "node": { "network": "sim-duo-in-bank" },
        "account": SAME,
    }))
    .expect("a destination");
    // What the order's value rests as at the node: the exchange changed its asset and the ramp its amount.
    let resting = core
        .stuck_values()
        .into_iter()
        .find(|v| v.order == order)
        .expect("the stuck value");
    let resolution = Resolution::Deliver {
        by: id(IN),
        to: destination,
        asset: resting.asset,
        amount: PositiveAmount::new(resting.amount.as_str()).unwrap(),
    };
    let evidence = vec![
        core.log()
            .entries()
            .iter()
            .find_map(|(_, e)| match e {
                Entry::Stated(s)
                    if s.what.statement.as_str()
                        == rutent_contracts::provider_role::RESULT_SHAPE =>
                {
                    Some(s.commitment.clone())
                }
                _ => None,
            })
            .expect("a statement about the order"),
    ];
    let decision = core
        .decide_stuck_in_core(&order, &alice, &resolution, &evidence)
        .expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let carries_out = Decided {
        request: decision.request,
        decision: decision.decision,
    };
    core.world()
        .script_for(IN, "deposit", Behaviour::act(Act::Refuse));
    let moved = core
        .move_stuck_in_core(&order, &carries_out, &bob)
        .expect("moved");
    if !matches!(
        moved,
        Moved::CarriedOut {
            resolved: Resolved::Unknown,
            ..
        }
    ) {
        panic!("{moved:?}");
    }
    Across {
        core,
        order,
        part,
        carries_out,
        bob,
        carol,
        alice,
        resolution,
    }
}

impl Across {
    /// The first reserve's statement of the move, as Core kept it: the bytes the mover reports on.
    fn statement(&mut self) -> Vec<u8> {
        self.core
            .kept_result_about(&self.order)
            .expect("the reserve's statement of the move")
    }

    /// `bytes`, a result, made now by the provider `maker` and signed with its statements key: another party's word
    /// about the same move.
    fn stated_by(&mut self, maker: &str, bytes: &[u8]) -> Vec<u8> {
        let mut answer: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        answer["maker"] = maker.into();
        answer["made_at"] = rutent_core_orch::snapshot::Clock::now(&self.core.clock)
            .timestamp()
            .unwrap()
            .as_str()
            .into();
        let key = self.core.statements_signing_key(maker).expect("its key");
        rutent_conformance::signing::sign_value(&mut answer, &key);
        serde_json::to_vec(&answer).unwrap()
    }

    /// The receipt of the latest statement the log holds about the order: what the report just made rests on.
    fn latest_statement(&self) -> rutent_contracts::core_internal::Receipt {
        self.core
            .log()
            .entries()
            .iter()
            .rev()
            .find_map(|(r, e)| match e {
                Entry::Stated(s)
                    if s.what.statement.as_str()
                        == rutent_contracts::provider_role::RESULT_SHAPE
                        && s.about
                            .as_ref()
                            .is_some_and(|a| a.order.as_ref() == Some(&self.order)) =>
                {
                    Some(r.clone())
                }
                _ => None,
            })
            .expect("a statement about the order")
    }

    fn report(&mut self, bytes: &[u8]) -> Result<Moved, rutent_core_orch::stuck::ResolveError> {
        let bob = self.bob.clone();
        rutent_core_orch::stuck::report_stuck_outcome(
            &mut self.core.ports(),
            &self.order,
            &self.carries_out,
            &bob,
            Resolved::Failed,
            bytes,
        )
    }

    fn answer(
        &mut self,
        confirm: bool,
        report: u64,
        with: &rutent_contracts::core_internal::Receipt,
        bytes: &[u8],
    ) -> Result<Moved, rutent_core_orch::stuck::ResolveError> {
        let carol = self.carol.clone();
        let named = ConfirmedReport {
            outcome: Resolved::Failed,
            version: report,
            evidence: with,
        };
        let (core, order, carries_out) = (&mut self.core, &self.order, &self.carries_out);
        if confirm {
            rutent_core_orch::stuck::confirm_stuck_outcome(
                &mut core.ports(),
                order,
                carries_out,
                &carol,
                named,
                bytes,
            )
        } else {
            rutent_core_orch::stuck::decline_stuck_outcome(
                &mut core.ports(),
                order,
                carries_out,
                &carol,
                named,
                bytes,
            )
        }
    }

    /// The decide step asked again for the same part, as the operator would once the move's outcome is settled.
    fn decided_again(
        &mut self,
    ) -> Result<rutent_contracts::core_internal::Decision, rutent_core_orch::stuck::ResolveError>
    {
        let evidence = vec![
            self.core
                .log()
                .entries()
                .iter()
                .find_map(|(_, e)| match e {
                    Entry::Stated(s)
                        if s.what.statement.as_str()
                            == rutent_contracts::provider_role::RESULT_SHAPE =>
                    {
                        Some(s.commitment.clone())
                    }
                    _ => None,
                })
                .expect("a statement about the order"),
        ];
        let (order, alice, resolution) = (
            self.order.clone(),
            self.alice.clone(),
            self.resolution.clone(),
        );
        self.core
            .decide_stuck_in_core(&order, &alice, &resolution, &evidence)
    }

    fn effects(&self) -> usize {
        self.core
            .verified_whats()
            .iter()
            .filter(|w| {
                matches!(
                    w,
                    rutent_contracts::core_internal::What::Effect {
                        action: rutent_contracts::core_internal::Action::ResolveStuck { .. },
                        ..
                    }
                )
            })
            .count()
    }
}

/// An unknown move is reported by its mover on the reserve's statement and confirmed by another actor on another
/// party's: Core takes both statements through the mover, and only the confirmation settles the move (`T-030-18`).
// verifies: REQ-AUZ-4, REQ-ORD-28
#[test]
fn report_then_confirm_on_another_partys_statement_settles_the_move_through_core() {
    let mut a = unknown_across();
    let bytes = a.statement();
    let Moved::AwaitsConfirmation { report } = a.report(&bytes).expect("reported") else {
        panic!("awaits")
    };
    let with = a.latest_statement();
    assert!(a.core.is_stuck(&a.order, &a.part), "a report frees nothing");
    let others = a.stated_by(EXCHANGE, &bytes);
    let effects = a.effects();
    let settled = a.answer(true, report, &with, &others).expect("confirmed");
    // The confirmation rests on the exchange's statement, recorded after the reserve's that the report rests on.
    assert_ne!(
        a.latest_statement(),
        with,
        "the confirmation cites another party's statement"
    );
    assert!(
        matches!(
            settled,
            Moved::CarriedOut {
                resolved: Resolved::Failed,
                ..
            }
        ),
        "{settled:?}"
    );
    assert_eq!(
        a.effects(),
        effects,
        "a confirmation of a failed move carries nothing out again"
    );
    // The move failed: nothing passed out, so the held part is decided again, which was refused while it was unknown.
    let again = a.decided_again().expect("asked");
    assert_eq!(again.outcome, Answer::Permit {}, "{again:?}");
}

/// A decline settles nothing and frees nothing: the part stays held, the declined report is not admitted again
/// (`T-030-18`).
// verifies: REQ-AUZ-4
#[test]
fn report_then_decline_on_another_partys_statement_holds_the_part_through_core() {
    let mut a = unknown_across();
    let bytes = a.statement();
    let Moved::AwaitsConfirmation { report } = a.report(&bytes).expect("reported") else {
        panic!("awaits")
    };
    let with = a.latest_statement();
    let others = a.stated_by(EXCHANGE, &bytes);
    let declined = a.answer(false, report, &with, &others).expect("declined");
    assert!(matches!(declined, Moved::Declined { .. }), "{declined:?}");
    assert!(a.core.is_stuck(&a.order, &a.part), "nothing is freed");
    assert!(
        matches!(
            a.decided_again(),
            Err(rutent_core_orch::stuck::ResolveError::OutcomeUnknown)
        ),
        "the part is still held for the unknown move"
    );
    // The declined report is not admitted again.
    let same = a.report(&bytes);
    assert!(
        matches!(
            same,
            Err(rutent_core_orch::stuck::ResolveError::ReportDeclined)
        ),
        "{same:?}"
    );
}
