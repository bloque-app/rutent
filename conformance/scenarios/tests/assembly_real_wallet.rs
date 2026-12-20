//! The assembled Core hands a stuck order on through the real plain wallet (`T-024-17`; `REQ-ORD-43`, `REQ-ORD-40`,
//! `REQ-CAT-23`, `REQ-AUD-2`, `REQ-ORD-34`), where `T-020-26`'s assembled-Core test is the fail-closed one.
//!
//! The order runs over simulated providers to a public node, where its value rests in the operator's plain wallet: a
//! reserve into its private node, a ramp from there to the public node `sim-chain-b`, and the deposit out of it,
//! which the platform refuses to begin, so the part is stuck at the node. The wallet is the real one, built from
//! `components/prov/guests/plain-wallet/` the way the simulated providers are, admitted to the platform on the
//! operator's own signed release, and its release accepted in the log by a decided catalogue change.
//!
//! The wallet is the node's holding account, and a provider of no route: a hand-on names it as the holder, and the
//! linked route's first provider runs the first move (`T-020-33`). The value rests in the wallet because Core landed it
//! there when the segment that brought it settled (`Segments::land_settled`), not because a scenario said so.

mod execution_support;

use rutent_scenarios::on_tick::OnTick;
use std::collections::BTreeMap;

use execution_support::*;
use rutent_contracts::core_internal::calls::Authorisations;
use rutent_contracts::core_internal::{
    About, Action, Actor, ActorKind, Answer, Attribution, Decided, Entry, Outcome, Receipt,
    Resolution, Role, What,
};
use rutent_contracts::provider_role::{BalanceVerification, Denomination, Operation};
use rutent_contracts::router_api::{Id, PositiveAmount, Request};
use rutent_core_authz::roles::Permission;
use rutent_core_orch::segments::{Ran, SegmentOutcome};
use rutent_core_orch::stuck::{Moved, Resolved};
use rutent_scenarios::assembly::linked::{AcceptedLinked, LinkedOrder};
use rutent_scenarios::assembly::machine::Reference;
use rutent_scenarios::assembly::{Core, StepError};
use rutent_scenarios::harness::Scenario;
use rutent_scenarios::kit::{self, AMOUNT, id};
use rutent_scenarios::sim::InstalledWallet;
use serde_json::json;

const CHAIN_IN: &str = "sim-chain-in";
const RAMP_B: &str = "sim-chain-ramp-b";
const OUT_B: &str = "sim-chain-out-b";

/// The public node the order's value rests at, which the wallet holds.
const NODE: &str = "sim-chain-b";

/// The address the requester provides for the deposit on chain, which the destination reserve's register holds as the
/// customer's.
const ADDRESS: &str = "0x5e11a9d0c0ffee";

/// An order across the three providers, a wallet installed at the node it rests at and the order's value landed in
/// it by Core, where the segment that brought it settled: stuck for want of a route from there.
struct Stuck {
    core: Core,
    order: Id,
    part: Id,
    session: Id,
    wallet: InstalledWallet,
}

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

fn usdc() -> Denomination {
    Denomination {
        id: "USDC".into(),
        decimals: 2,
    }
}

/// The order across the three providers, run until the deposit is refused its start, and left no route; the wallet
/// installed at the node and holding the order's value, which Core's schedule has landed there.
fn stuck_at_the_public_node() -> Stuck {
    let mut stuck = stuck_before_the_schedule_runs();
    assert_eq!(stuck.core.tick().landed, 1, "the schedule lands the value");
    stuck
}

/// [`stuck_at_the_public_node`] before Core's schedule has run: the value settled at the node and is not landed yet.
fn stuck_before_the_schedule_runs() -> Stuck {
    let (mut core, session) = core_with("AC-6", &[CHAIN_IN, RAMP_B, OUT_B]);
    core.registers().accounts.insert(
        ADDRESS.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    let wallet = core
        .install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    let asked = request(
        "req-stuck",
        &session,
        AMOUNT,
        CHAIN_IN,
        outer("sim-chain-a", "USDC"),
        outer("sim-chain-e", "USDC"),
        OUT_B,
        ADDRESS,
        "lowest_total_cost",
    );
    let order = accepted(&mut core, asked);
    let part = core.first_part(&order).expect("a started order");
    core.faults.refuse_begin = Some(2);
    core.ran_on_tick(&order).expect("the order runs");
    // Core's run leaves the part with no route on its own ticks; while it does, the operator holds the landing and the
    // measures back, so the schedule has still landed and written nothing when the test reads it (`T-020-60` item (8)).
    use rutent_core_orch::schedule::Job;
    core.set_cadence(Job::LandSettled, u64::MAX);
    core.set_cadence(Job::WriteMeasures, u64::MAX);
    core.leave_no_route(&order).expect("the part is stuck");
    core.set_cadence(Job::LandSettled, 0);
    core.set_cadence(Job::WriteMeasures, 0);
    assert!(core.is_stuck(&order, &part));
    Stuck {
        core,
        order,
        part,
        session,
        wallet,
    }
}

/// What settled at a public node a holding account holds is landed by Core's schedule, and the measures the segments'
/// endings gave are written by it: a run does neither, a tick does each once (`REQ-AUD-7`, `INV-1`, `T-020-48`).
// verifies: REQ-AUD-7, INV-1
#[test]
fn settled_segments_land_and_measures_are_written_on_cores_schedule() {
    let mut stuck = stuck_before_the_schedule_runs();
    let measures = |core: &Core| {
        core.log()
            .entries()
            .iter()
            .filter(
                |(_, e)| matches!(e, Entry::Verified(v) if matches!(v.what, What::Measure { .. })),
            )
            .count()
    };
    assert_eq!(
        stuck.core.holdings().attributions(),
        [(NODE.to_owned(), Vec::new())],
        "the run landed nothing"
    );
    assert_eq!(measures(&stuck.core), 0, "and wrote no measure");
    let round = stuck.core.tick();
    assert_eq!(round.landed, 1, "the schedule landed the segment's value");
    assert!(round.measures > 0, "and wrote the endings' measures");
    assert_eq!(measures(&stuck.core), round.measures);
    assert_eq!(
        stuck.core.holdings().attributions(),
        [(
            NODE.to_owned(),
            vec![rutent_prov::holding::HeldForOrder {
                order: stuck.order.as_str().to_owned(),
                amount: AMOUNT.parse().unwrap(),
            }]
        )]
    );
    // Each once: a later tick lands and writes nothing more.
    let again = stuck.core.tick();
    assert_eq!((again.landed, again.measures), (0, 0));
    assert_eq!(measures(&stuck.core), round.measures);
}

/// An order whose value only passes through the node, its deposit out of it settling, leaves the wallet's account
/// holding nothing for it: the account's attribution is what the node holds (`REQ-AUD-15`, `INV-5`).
// verifies: REQ-AUD-15, INV-5
#[test]
fn value_that_passes_through_the_wallets_node_is_not_held_for_the_order() {
    let (mut core, session) = core_with("AC-6", &[CHAIN_IN, RAMP_B, OUT_B]);
    core.registers().accounts.insert(
        ADDRESS.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    core.install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    let asked = request(
        "req-through",
        &session,
        AMOUNT,
        CHAIN_IN,
        outer("sim-chain-a", "USDC"),
        outer("sim-chain-e", "USDC"),
        OUT_B,
        ADDRESS,
        "lowest_total_cost",
    );
    let order = accepted(&mut core, asked);
    core.ran_on_tick(&order).expect("the order runs");
    assert_eq!(core.tick().landed, 0, "nothing rests at the node");
    assert_eq!(
        core.holdings().attributions(),
        [(NODE.to_owned(), Vec::new())],
        "the account holds nothing for the order"
    );
}

/// The customer's ask of the linked order: from the node to the address, the whole of what rests.
fn linked_order(stuck: &Stuck) -> LinkedOrder {
    let route: Request = serde_json::from_value(json!({
        "request_id": "req-linked",
        "round": {"kind": "shortlist"},
        "from": inner(NODE, "USDC"),
        "to": outer("sim-chain-e", "USDC"),
        "amount": AMOUNT,
        "objective": {"kind": "lowest_total_cost"},
    }))
    .expect("a route request");
    LinkedOrder {
        from: stuck.order.clone(),
        holder: id(&stuck.wallet.provider),
        customer: kit::customer(),
        session: stuck.session.clone(),
        route,
        inputs: BTreeMap::from([
            ("payer.bank_account".to_owned(), "acct-1".to_owned()),
            ("beneficiary.address".to_owned(), ADDRESS.to_owned()),
        ]),
        floor: None,
    }
}

/// The entries of the log, with their receipts.
fn recorded(core: &Core) -> Vec<(Receipt, Entry)> {
    core.log()
        .entries()
        .iter()
        .map(|(r, e)| (r.clone(), e.clone()))
        .collect()
}

/// The attribution the log gave the stated entry at `receipt`.
fn attribution_at(core: &Core, receipt: &Receipt) -> Attribution {
    match recorded(core).into_iter().find(|(r, _)| r == receipt) {
        Some((_, Entry::Stated(s))) => s.attribution,
        other => panic!("a stated entry at {receipt:?}: {other:?}"),
    }
}

fn is_verified(attribution: &Attribution) -> bool {
    matches!(attribution, Attribution::Verified { .. })
}

/// The wallet asked whether it holds the order's value, under `transaction`: the operator's question and the wallet's
/// answer, each recorded as a stated entry about the transaction, as a move records them. The receipts of the two
/// entries and the answer's bytes.
fn balance_asked(
    core: &mut Core,
    wallet: &InstalledWallet,
    transaction: &str,
    account: &str,
) -> (Receipt, Receipt, Vec<u8>) {
    core.ask_wallet_stating(
        &wallet.provider,
        Operation::BalanceVerification(BalanceVerification {
            transaction: transaction.to_owned(),
            provider: wallet.provider.clone(),
            session: "s-1".to_owned(),
            account: account.to_owned(),
            asset: "USDC".to_owned(),
            amount: AMOUNT.to_owned(),
        }),
        &About {
            order: Some(id(account)),
            segment: None,
            transaction: Some(id(transaction)),
            node: None,
        },
    )
    .expect("the wallet is asked and its answer recorded")
}

/// The wallet is a module the operator publishes, whose release Core accepts by its decided accept: the platform runs
/// none of it before, and once it is accepted its answer is verified to the wallet, for the operator's party, by the
/// key the release names.
// verifies: REQ-CAT-23, REQ-AUD-2
#[test]
fn release_of_an_operator_published_wallet_is_accepted_in_the_log_and_its_answers_are_verified() {
    let mut stuck = stuck_at_the_public_node();
    let (wallet, order) = (stuck.wallet.clone(), stuck.order.clone());
    let core = &mut stuck.core;

    // The platform runs no wallet whose release Core hasn't accepted, so there is no answer from before it: the release
    // was accepted at its install through Core's decided accept (`T-020-61`), decided, its effect naming the release's
    // statements key and its done result.
    let whats = core.verified_whats();
    let effect = core
        .log()
        .entries()
        .iter()
        .find_map(|(receipt, e)| match e {
            Entry::Verified(v) => match &v.what {
                What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            change: rutent_contracts::core_internal::CatalogueChange::AcceptModule,
                            provider,
                            statement_key: Some(key),
                            ..
                        },
                    ..
                } if provider.as_str() == wallet.provider && *key == wallet.statement_key() => {
                    Some(receipt.clone())
                }
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .expect("the effect names the release's statements key");
    assert!(
        whats
            .iter()
            .any(|w| matches!(w, What::Result { effect: e } if *e == effect)),
        "and its result is recorded"
    );

    // The same wallet's answer, under another transaction, is now the wallet's, for the operator's party.
    let (_, after, answer) = balance_asked(core, &wallet, "tx-after", order.as_str());
    match attribution_at(core, &after) {
        Attribution::Verified { who } => {
            assert_eq!(who.acts.as_str(), wallet.provider);
            assert_eq!(who.party, kit::operator().party);
            assert_eq!(who.role, Role::Provider);
        }
        other => panic!("the wallet's answer is verified: {other:?}"),
    }
    // The answer is the wallet's own, signed with the key its release declares.
    let said: serde_json::Value = serde_json::from_slice(&answer).expect("a signed result");
    assert_eq!(said["maker"], wallet.provider.as_str());
    assert_eq!(
        said["signature"]["key"],
        wallet.statement_key().as_str(),
        "the key the release names"
    );
    assert!(rutent_conformance::signing::verify(&answer).is_ok());
}

/// The commitment of a provider's result the log holds about `order`: the evidence a decision names, a party's word
/// (Core's own questions are no evidence, `T-020-40`).
fn evidence_about(core: &Core, order: &Id) -> Vec<rutent_contracts::module_interface::Digest> {
    let log = core.log();
    let found = log
        .entries()
        .iter()
        .find_map(|(_, e)| match e {
            Entry::Stated(s)
                if s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE
                    && s.about
                        .as_ref()
                        .is_some_and(|a| a.order.as_ref() == Some(order)) =>
            {
                Some(s.commitment.clone())
            }
            _ => None,
        })
        .expect("a statement about the order");
    vec![found]
}

/// The operator's decision to hand the stuck part's value on to `linked`, by `by`, on the evidence the log holds,
/// with the desks that decide it and move it.
fn operator_decides(
    stuck: &mut Stuck,
    linked: &AcceptedLinked,
    by: &str,
) -> (
    Actor,
    Result<rutent_contracts::core_internal::Decision, rutent_core_orch::stuck::ResolveError>,
) {
    let (alice, bob) = (
        staff(&stuck.core, "desk-a", "alice"),
        staff(&stuck.core, "desk-b", "bob"),
    );
    {
        let mut registers = stuck.core.registers();
        registers.permit(&alice, Permission::DecideStuck);
        registers.permit(&bob, Permission::MoveStuck);
    }
    let resolution = Resolution::HandOn {
        by: id(by),
        linked_order: linked.order.clone(),
        asset: usdc(),
        amount: PositiveAmount::new(AMOUNT).unwrap(),
    };
    let evidence = evidence_about(&stuck.core, &stuck.order);
    let decision = stuck
        .core
        .decide_stuck_in_core(&stuck.order, &alice, &resolution, &evidence);
    (bob, decision)
}

/// `accept_linked` takes the history once, for the original order's parties, and lets that view go before it asks
/// anything that takes the history again (bloque-app/rutent#699): the count of `frozen` calls made under a live view
/// does not move across the call. (The counter is this thread's: the assertion reads only what this test's own call
/// made, whatever this binary's other tests do beside it.)
// verifies: REQ-OPS-1
#[test]
fn accept_linked_takes_its_views_of_the_history_one_at_a_time() {
    let mut stuck = stuck_at_the_public_node();
    let before = rutent_contracts::core_internal::frozen_while_viewed();
    stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    assert_eq!(
        rutent_contracts::core_internal::frozen_while_viewed() - before,
        0,
        "accept_linked asked for the history while it held a view of it"
    );
}

/// The customer's `accept_linked_call` reads the history for the requester, then hands over to `accept_linked`: the view
/// it read with ends before `accept_linked` takes its own (bloque-app/rutent#699).
// verifies: REQ-OPS-1
#[test]
fn accept_linked_call_ends_its_view_of_the_history_before_accept_linked_takes_its_own() {
    let mut stuck = stuck_at_the_public_node();
    let before = rutent_contracts::core_internal::frozen_while_viewed();
    stuck
        .core
        .accept_linked_call(&kit::customer(), &linked_call(&stuck))
        .expect("the customer's call accepts the linked order");
    assert_eq!(
        rutent_contracts::core_internal::frozen_while_viewed() - before,
        0,
        "accept_linked_call asked for the history while it held a view of it"
    );
}

/// A thread-local count of the bytes of the heap blocks this thread asks for that are big enough to be a copy of the log's
/// history, as `tick_cost.rs`'s is (bloque-app/rutent#699, part 2).
struct Counting;

thread_local! {
    static FROM: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count(layout: std::alloc::Layout) {
    let _ = FROM.try_with(|from| {
        if from.get() > 0 && layout.size() >= from.get() {
            let _ = COPIED.try_with(|n| n.set(n.get() + layout.size()));
        }
    });
}

// SAFETY: every call is passed to the system allocator unchanged; the count is beside it.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        count(layout);
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        count(layout);
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        if new_size > layout.size() {
            count(std::alloc::Layout::from_size_align(new_size, layout.align()).unwrap_or(layout));
        }
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The bytes `body` allocates in blocks big enough to hold three quarters of `entries` entries, which is what a copy of
/// the log's history allocates.
fn copied_by(entries: usize, body: impl FnOnce()) -> usize {
    let size = std::mem::size_of::<rutent_contracts::core_internal::Entry>();
    FROM.with(|from| from.set(size * entries * 3 / 4));
    COPIED.with(|n| n.set(0));
    body();
    FROM.with(|from| from.set(0));
    COPIED.with(std::cell::Cell::get)
}

/// The counter sees a copy of the log's history, so a 0 in the tests below is no copy and not a counter that counts
/// nothing.
// verifies: REQ-OPS-1
#[test]
fn the_counter_sees_a_copy_of_the_history() {
    let stuck = stuck_at_the_public_node();
    let entries = stuck.core.log().entries().len();
    let mut copy = Vec::new();
    let seen = copied_by(entries, || copy = stuck.core.log().entries().to_vec());
    assert!(
        seen >= std::mem::size_of_val(stuck.core.log().entries()),
        "a copy of the {entries} entries counted {seen} bytes"
    );
    assert_eq!(copy.len(), entries);
}

/// The customer's `accept_linked_call` reads the requester out of the history in place: it copies none of its entries
/// (it collected every one into a `Vec<Entry>` to find the requester; bloque-app/rutent#699, part 2).
// verifies: REQ-OPS-1
#[test]
fn accept_linked_call_copies_none_of_the_history() {
    let mut stuck = stuck_at_the_public_node();
    let linked = linked_call(&stuck);
    let entries = stuck.core.log().entries().len();
    let copied = copied_by(entries, || {
        stuck
            .core
            .accept_linked_call(&kit::customer(), &linked)
            .expect("the customer's call accepts the linked order");
    });
    assert_eq!(
        copied, 0,
        "accept_linked_call allocated in history-sized blocks with {entries} entries in the log: it copies the history"
    );
}

/// A tick's hand-ons hold one view across them (`hand_ons`, the one bounded clone path: taken only past about a tenth of
/// the log's length in appends in one tick), and no `history()` is asked inside a hand-on while it lives: the guard
/// does not move across the hand-on tick (bloque-app/rutent#699).
// verifies: REQ-OPS-1
#[test]
fn a_hand_on_tick_asks_for_no_second_view_under_the_one_it_holds() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    stuck
        .core
        .move_stuck_in_core(&stuck.order, &carries_out, &bob)
        .expect("moved");
    let before = rutent_contracts::core_internal::frozen_while_viewed();
    stuck
        .core
        .handed_on_on_tick(&stuck.order)
        .expect("handed on");
    assert_eq!(
        rutent_contracts::core_internal::frozen_while_viewed() - before,
        0,
        "a hand-on asked for the history while `hand_ons` held its view"
    );
}

/// A hand-on's tick builds it from the history in place: `build_on` collected every entry into a `Vec<Entry>` to find
/// the requester (bloque-app/rutent#699, part 2).
// verifies: REQ-OPS-1
#[test]
fn a_hand_on_tick_copies_none_of_the_history() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    stuck
        .core
        .move_stuck_in_core(&stuck.order, &carries_out, &bob)
        .expect("moved");
    let entries = stuck.core.log().entries().len();
    let copied = copied_by(entries, || {
        stuck
            .core
            .handed_on_on_tick(&stuck.order)
            .expect("handed on");
    });
    assert_eq!(
        copied, 0,
        "the hand-on tick allocated in history-sized blocks with {entries} entries in the log: it copies the history"
    );
}

/// A linked order the customer accepts is routed from the node by the router, shown as a quote, and accepted on the
/// yes of the provider its route starts with, in the customer's own session, which the log holds. The order isn't
/// opened by its acceptance: it starts, at the inner node where the value rests, when the value is handed on, and
/// then its route is the one it was accepted on.
// verifies: REQ-ORD-43, REQ-ORD-34
#[test]
fn linked_order_is_accepted_through_the_assembled_core_and_starts_at_an_inner_node() {
    let mut stuck = stuck_at_the_public_node();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let core = &stuck.core;

    // The route runs from the node where the value rests: the router's route is the deposit out of it, by the
    // reserve whose public node it is.
    let [part] = linked.route.plan.as_slice() else {
        panic!("one part: {:?}", linked.route.plan)
    };
    let [segment] = part.segments.as_slice() else {
        panic!("one segment: {part:?}")
    };
    assert_eq!(segment.provider.as_str(), OUT_B);
    assert_eq!(
        segment.kind,
        rutent_contracts::state_machine::OperationKind::Deposit
    );
    assert!(matches!(
        segment.from.node,
        rutent_contracts::provider_role::NodeRef::Inner(_)
    ));
    assert_eq!(node_name(&segment.from.node), NODE);
    assert_eq!(segment.from.asset.id, "USDC");

    // The log holds the router's record of the route chosen for the linked order, the quote shown, the starting
    // reserve's yes (its verified answer, about the linked order) and the customer's own acceptance on them.
    let whats = core.verified_whats();
    assert!(
        whats.iter().any(
            |w| matches!(w, What::DecisionRecord { decision_record, order, .. }
            if *decision_record == linked.route.decision_record && *order == linked.order)
        ),
        "the choice round's record is the log's"
    );
    assert!(
        whats
            .iter()
            .any(|w| matches!(w, What::Shown { order, .. } if *order == linked.order))
    );
    let (acceptance, who) = recorded(core)
        .into_iter()
        .find_map(|(_, e)| match e {
            Entry::Verified(v) => match v.what {
                What::Acceptance { ref order, .. } if *order == linked.order => {
                    Some((v.what, v.who))
                }
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .expect("the customer's acceptance");
    assert_eq!(who, kit::customer());
    let What::Acceptance {
        order,
        basis,
        yeses,
        session,
        parties,
        origin_reserve,
        ..
    } = acceptance
    else {
        unreachable!("an acceptance")
    };
    assert_eq!(order, linked.order);
    assert_eq!(
        basis,
        rutent_contracts::core_internal::AcceptanceBasis::Given
    );
    assert_eq!(session.as_ref(), Some(&stuck.session));
    assert_eq!(
        parties.requester,
        kit::customer().party,
        "the original customer is the requester"
    );
    assert_eq!(origin_reserve.as_str(), OUT_B);
    assert_eq!(yeses.len(), 1);
    assert_eq!(yeses[0].origin_reserve.as_str(), OUT_B);
    assert_eq!(yeses[0].reserve_yes, linked.yes);
    match attribution_at(core, &linked.yes) {
        Attribution::Verified { who } => assert_eq!(who.acts.as_str(), OUT_B),
        other => panic!("the starting reserve's yes is verified: {other:?}"),
    }

    // Accepted, the order isn't open: nothing of it reached the state machine, and Core holds the route it was accepted
    // on, which starts at the node.
    assert!(
        !core
            .inputs()
            .iter()
            .any(|i| i.subject.order.as_str() == linked.order.as_str()),
        "no input of the linked order yet"
    );
    assert_eq!(linked.route.order, linked.order);
    assert_eq!(linked.route.acceptance, linked.acceptance);
}

/// The hand-on of a stuck part's value through the holding account of a public node, the real plain wallet, names the
/// node's holding account and no other (`T-020-33`, which fixed `T-024-17`'s gap): the decide step takes the wallet as
/// the holder though it is a provider of no route, and a decision naming any other provider, the one that put the value
/// at the node or the linked route's first provider, is refused by the mover before the wallet is asked anything. The
/// part stays held and no record of a holding account starts a route.
// verifies: REQ-ORD-43, REQ-AUZ-4
#[test]
fn hand_on_through_a_public_nodes_wallet_names_the_wallet_and_refuses_any_other_holder() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let handled = stuck.core.operations_received(&wallet.provider);

    // Neither the provider that put the value at the node nor the linked route's first provider is the node's holding
    // account: each decision is taken, and each move is refused with the wallet asked nothing.
    for other in [RAMP_B, OUT_B] {
        let (bob, decision) = operator_decides(&mut stuck, &linked, other);
        let decision = decision.expect("asked");
        assert_eq!(decision.outcome, Answer::Permit {}, "{other}: {decision:?}");
        let carries_out = Decided {
            request: decision.request.clone(),
            decision: decision.decision.clone(),
        };
        let moved = stuck
            .core
            .move_stuck_in_core(&stuck.order, &carries_out, &bob)
            .expect("moved");
        assert!(
            matches!(
                moved,
                Moved::CarriedOut {
                    resolved: Resolved::Failed,
                    ..
                }
            ),
            "{other}: {moved:?}"
        );
        assert_eq!(
            stuck.core.operations_received(&wallet.provider),
            handled,
            "{other}: the wallet is asked nothing"
        );
        assert!(
            stuck.core.is_stuck(&stuck.order, &stuck.part),
            "{other}: the part stays held"
        );
    }
    let whats = stuck.core.verified_whats();
    assert!(
        !whats
            .iter()
            .any(|w| matches!(w, What::HoldingWithdrawal { .. })),
        "no holding account's record starts a route"
    );
}

/// Value that settles at a public inner node a holding account holds lands in it, by Core (`T-020-33`;
/// `Holdings::land`): the wallet is asked, in the operator's signed statement, to place the part's value in the
/// account, once for the segment that brought it, and the host attributes it to the order; a node with no holding
/// account takes none. Nothing in the scenario lands it.
// verifies: REQ-ORD-40, INV-5
#[test]
fn value_settled_at_a_public_node_held_by_a_holding_account_lands_in_it() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    // The wallet was asked once, to take the value in, and once for its balance by the tick's check, and the account
    // holds it for the order, all of it.
    assert_eq!(
        stuck.core.operations_received(&wallet.provider),
        2,
        "one deposit into the account, and the balance question of the tick's check: {:?}",
        stuck
            .core
            .world()
            .journal(&wallet.provider)
            .iter()
            .map(|e| serde_json::to_value(&e.operation.statement).unwrap()["kind"].clone())
            .collect::<Vec<_>>()
    );
    let held = stuck.core.holdings().attributions();
    assert_eq!(
        held,
        [(
            NODE.to_owned(),
            vec![rutent_prov::holding::HeldForOrder {
                order: stuck.order.as_str().to_owned(),
                amount: AMOUNT.parse().unwrap(),
            }]
        )]
    );
    // Landed once for the segment, however often Core is asked to land what settled.
    assert_eq!(stuck.core.tick().landed, 0);
    assert_eq!(stuck.core.operations_received(&wallet.provider), 2);
    assert_eq!(stuck.core.holdings().attributions(), held);
}

/// The holding check at a public node sets the module's balance beside what Core's own segments rest there, as it does at
/// a private node, and the wallet host's record is a second comparison (`INV-1`'s second half, `REQ-AUD-15`, `T-020-63`;
/// the milestone reviewer's check of `T-020-48`): a difference between what Core attributes and what the wallet holds is
/// raised even where the wallet's own record agrees with its balance, which the first build never compared.
// verifies: INV-1, REQ-AUD-15
#[test]
fn public_nodes_balance_is_checked_against_what_cores_segments_rest_there() {
    use rutent_contracts::core_internal::{Difference, Direction, Word};
    use rutent_core_orch::schedule::Job;
    let mut stuck = stuck_at_the_public_node();
    let (order, wallet) = (stuck.order.clone(), stuck.wallet.clone());
    let core = &mut stuck.core;
    core.set_cadence(Job::HoldingCheck, 0);

    // What Core rests there is what the wallet holds, and its host's record says the same: a match, one comparison.
    let round = core.tick();
    let held = round.holding_of(NODE).expect("the account is read");
    let reading = held.reading.as_ref().expect("read");
    assert_eq!(reading.balance.as_str(), AMOUNT);
    assert_eq!(reading.word, Word::Checked);
    assert_eq!(
        reading
            .held_for
            .iter()
            .map(|h| (h.order.as_str(), h.amount.amount().as_str()))
            .collect::<Vec<_>>(),
        [(order.as_str(), AMOUNT)],
        "what Core's segments rest at the node"
    );
    assert!(
        held.against_wallet.is_none(),
        "the host's record is Core's: nothing more to compare"
    );
    let differences = |core: &Core| {
        core.raised()
            .into_iter()
            .filter(|r| {
                !matches!(
                    r.difference,
                    rutent_contracts::core_internal::Difference::HoldingNotRead { .. }
                )
            })
            .count()
    };
    assert_eq!(differences(core), 0, "a match raises no difference");

    // The wallet takes a hundred more for an order Core's segments never brought: the host's record and the wallet's
    // balance agree with each other, and not with what Core rests. The wallet's record alone would call it a match.
    core.land(NODE, "USDC", "ord-elsewhere", "100")
        .expect("the wallet takes the value");
    let round = core.tick();
    let held = round.holding_of(NODE).expect("the account is read");
    let reading = held.reading.as_ref().expect("read");
    assert_eq!(
        reading.balance.as_str(),
        "1100".replace("1100", &(AMOUNT.parse::<u128>().unwrap() + 100).to_string())
    );
    assert_eq!(
        reading.held_for.len(),
        1,
        "Core attributes the one order's value: {reading:?}"
    );
    held.check.as_ref().expect("the check is recorded");
    let second = held
        .against_wallet
        .as_ref()
        .expect("the host's record, whose total isn't Core's, is a second comparison");
    assert_eq!(
        second.reading.held_for.len(),
        2,
        "the host's record names both orders"
    );
    second.check.as_ref().expect("recorded too");
    // The holders the register doesn't name are raised too (`T-020-67`); the difference this is about is the one.
    let raised: Vec<_> = core
        .raised()
        .into_iter()
        .filter(|r| !matches!(r.difference, Difference::HoldingNotRead { .. }))
        .collect();
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert!(
        matches!(
            &raised[0].difference,
            Difference::Holding {
                direction: Direction::Over,
                word: Word::Checked,
                ..
            }
        ),
        "the wallet holds more than Core attributes: {:?}",
        raised[0].difference
    );

    // The wallet then gives five hundred out that neither record knows of: short of both, and each comparison says so,
    // by no figure (`REQ-AUD-6`, `T-020-68`).
    let statement = serde_json::json!({
        "kind": "withdrawal", "transaction": "direct-withdrawal-1", "provider": wallet.provider,
        "origin": { "network": wallet.provider }, "destination": NODE, "asset": "USDC",
        "amount": "500", "dry_run": false, "inputs": { "order": order.as_str() },
    });
    let operation: Operation = serde_json::from_value(statement).expect("an operation");
    core.ask_wallet(&wallet.provider, operation)
        .expect("the wallet answers the operator");
    core.tick();
    let shorts = core
        .raised()
        .iter()
        .filter(|r| {
            matches!(
                &r.difference,
                Difference::Holding {
                    direction: Direction::Short,
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        shorts, 2,
        "short of what Core attributes, and of what the host's record says"
    );
}

/// A holding account the catalogue lists at a node where Core's segments rest value, and the deployment's register of holding
/// accounts doesn't name, is raised to the operator as not read, once, and nothing is asked of its module: the register is the
/// definition of what is checked, and what it leaves out is said, not skipped (`REQ-AUD-15`, `INV-1`, `T-020-63`).
// verifies: REQ-AUD-15, INV-1
#[test]
fn holder_the_register_does_not_name_is_raised_as_not_read() {
    use rutent_contracts::core_internal::{Difference, HoldingNotRead};
    use rutent_core_orch::schedule::Job;
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let core = &mut stuck.core;
    core.set_cadence(Job::HoldingCheck, 0);
    // The deployment's configuration lost the wallet's entry; the catalogue still lists it, and the order's value rests there.
    core.registers().holding_accounts.remove(NODE);
    let asked = core.operations_received(&wallet.provider);
    let round = core.tick();
    let held = round
        .holding_of(NODE)
        .expect("the node's account is in the round, not left out");
    assert!(held.reading.is_err() && held.check.is_err(), "{held:?}");
    assert!(matches!(held.not_read, Some(Ok(_))), "{held:?}");
    assert_eq!(
        core.operations_received(&wallet.provider),
        asked,
        "its module is asked nothing"
    );
    let unread: Vec<_> = core
        .raised()
        .into_iter()
        .filter_map(|r| match r.difference {
            Difference::HoldingNotRead { node, why, .. } => Some((node.as_str().to_owned(), why)),
            _ => None,
        })
        .collect();
    // The catalogue lists the kit's other holders too, which no register names: each is raised (`T-020-67`), the order's
    // node among them.
    assert!(
        unread.contains(&(NODE.to_owned(), HoldingNotRead::NotRegistered {})),
        "{unread:?}"
    );
    // Once in a spell: the next tick raises no more.
    let raised = core.raised().len();
    core.clock.advance(60);
    core.tick();
    assert_eq!(core.raised().len(), raised);
}

/// A holding account the catalogue lists that the deployment's register doesn't name is raised to the operator as not read
/// whether or not Core's segments rest value at its node: a scenario that has run no order raises each, once, and asks
/// nothing of any module (`REQ-AUD-15`, `T-020-63`, `T-020-67`).
// verifies: REQ-AUD-15
#[test]
fn holder_the_register_does_not_name_is_raised_where_no_value_rests_too() {
    use rutent_contracts::core_internal::{Difference, HoldingNotRead};
    use rutent_core_orch::schedule::Job;
    let (mut core, _) = core_with("AC-6", &[CHAIN_IN, RAMP_B, OUT_B]);
    core.set_cadence(Job::HoldingCheck, 0);
    // The node's holder is the kit's operator wallet, no wallet installed: the deployment's register names the test
    // world's stand-in for it (`kit::LEDGER_HOLDER`), which this world's register is to lack.
    core.registers().stand_in_public.remove(NODE);
    let listed: Vec<String> = core
        .catalogue()
        .nodes()
        .holders()
        .map(|(node, _)| node.to_owned())
        .collect();
    assert!(listed.contains(&NODE.to_owned()), "{listed:?}");
    core.tick();
    let unread: Vec<String> = core
        .raised()
        .into_iter()
        .filter_map(|r| match r.difference {
            Difference::HoldingNotRead {
                node,
                why: HoldingNotRead::NotRegistered {},
                ..
            } => Some(node.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        unread.contains(&NODE.to_owned()),
        "the node's holder is raised though nothing rests there: {unread:?}"
    );
}

/// A public node's reading is stated in the decimals the deployment's register of holding accounts gives its asset, not in
/// a figure of the schedule's own (`REQ-AUD-15`, `T-020-63`; the milestone reviewer's check of `T-020-48`, its Low on
/// `DECIMALS`).
// verifies: REQ-AUD-15
#[test]
fn public_nodes_reading_is_stated_in_the_decimals_the_register_gives_its_asset() {
    use rutent_core_orch::schedule::Job;
    let mut stuck = stuck_at_the_public_node();
    let core = &mut stuck.core;
    core.set_cadence(Job::HoldingCheck, 0);
    let round = core.tick();
    let reading = round
        .holding_of(NODE)
        .and_then(|h| h.reading.as_ref().ok())
        .expect("the account is read");
    assert_eq!(reading.asset.decimals, 2, "as the register was given them");
    core.registers().holding_decimals.insert(NODE.to_owned(), 6);
    let round = core.tick();
    let reading = round
        .holding_of(NODE)
        .and_then(|h| h.reading.as_ref().ok())
        .expect("the account is read");
    assert_eq!(reading.asset.decimals, 6, "as the register now gives them");
}

/// One account that can't be read doesn't make the check read every account again on every tick: it is read again alone,
/// at its own cadence, and the accounts read keep their hour, so neither the modules are pressed nor the log and the
/// operator filled with what was said already (`NFR-6`, `REQ-AUD-15`, `T-020-63`; review M1).
// verifies: NFR-6, REQ-AUD-15
#[test]
fn one_unreadable_account_does_not_make_the_check_read_every_account_every_tick() {
    use rutent_contracts::core_internal::Difference;
    use rutent_core_orch::schedule::{HOLDING_RETRY_SECONDS, Job};
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let core = &mut stuck.core;
    core.set_cadence(Job::HoldingCheck, 3600);
    // A private node's account whose module can't sign an answer: never read; and a difference at the wallet's node.
    let account = core
        .install_publisher_account("sim-chain-ledger", "sim-chain-publisher", "USDC")
        .expect("the publisher's account");
    core.world().make_key_store_unavailable(&account.provider);
    core.land(NODE, "USDC", "ord-elsewhere", "100")
        .expect("the wallet takes the value");
    // The hour has come round: the check reads both, raises the difference once, and the unread account once.
    core.clock.advance(3600);
    let round = core.tick();
    assert!(round.did(Job::HoldingCheck));
    let (log_after_hour, asked_wallet, asked_account) = (
        core.log().entries().len(),
        core.operations_received(&wallet.provider),
        core.operations_received(&account.provider),
    );
    let raised = core.raised().len();
    // Ticks every ten seconds inside the retry's cadence: nothing is asked of any module, nothing recorded or raised.
    for _ in 0..(HOLDING_RETRY_SECONDS / 10 - 1) {
        core.clock.advance(10);
        let round = core.tick();
        assert!(!round.did(Job::HoldingCheck));
    }
    assert_eq!(core.operations_received(&wallet.provider), asked_wallet);
    assert_eq!(core.operations_received(&account.provider), asked_account);
    assert_eq!(core.raised().len(), raised);
    // At its own cadence the unreadable account alone is read again: the wallet keeps its hour, and nothing is raised
    // again for what is raised already.
    core.clock.advance(10);
    let round = core.tick();
    assert!(round.did(Job::HoldingCheck));
    assert_eq!(round.holding.len(), 1, "{:?}", round.holding);
    assert_eq!(round.holding[0].node, "sim-chain-ledger");
    assert_eq!(core.operations_received(&wallet.provider), asked_wallet);
    assert_eq!(core.raised().len(), raised, "once in a spell");
    assert!(
        core.log().entries().len() - log_after_hour < 10,
        "a decision, an effect and a result"
    );
    assert_eq!(
        core.raised()
            .iter()
            .filter(|r| matches!(r.difference, Difference::Holding { .. }))
            .count(),
        1,
        "the difference at the wallet's node was raised once"
    );
}

/// The stuck order's value is handed on through the real plain wallet: the operator decides and another desk moves it,
/// the operator's question and the wallet's own answer are the log's stated entries about the linked order, the
/// answer verified under the wallet's accepted release, the effect's result is done, and the hand-on, the linked
/// order's `route_chosen` at the node and the holding account's withdrawal record follow, each admitted by the log.
///
/// The decision names the wallet, the node's holding account, which is a provider of no route (`T-020-33`).
// verifies: REQ-ORD-43, REQ-ORD-40
#[test]
fn stuck_order_of_the_assembled_core_is_handed_on_through_the_real_plain_wallet() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, &carries_out, &bob)
        .expect("moved");
    let Moved::CarriedOut {
        effect: _,
        resolved: Resolved::Done,
        ..
    } = moved
    else {
        panic!("the move is done: {moved:?}")
    };
    // The question and the wallet's answer are the log's, about the linked order, before the effect's result.
    let stated: Vec<_> = recorded(&stuck.core)
        .into_iter()
        .filter_map(|(r, e)| match e {
            Entry::Stated(s)
                if s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(&linked.order) =>
            {
                Some((r, s))
            }
            _ => None,
        })
        .collect();
    let answered = stated
        .iter()
        .find(|(_, s)| s.what.statement.as_str() == rutent_contracts::provider_role::RESULT_SHAPE)
        .expect("the wallet's answer is the log's");
    assert!(is_verified(&answered.1.attribution));
    let handed = stuck
        .core
        .handed_on_on_tick(&stuck.order)
        .expect("handed on");
    assert_eq!(node_name(&handed.at.node), NODE);
    let whats = stuck.core.verified_whats();
    let holding = whats
        .iter()
        .find_map(|w| match w {
            What::HoldingWithdrawal {
                order,
                holder,
                node,
                ..
            } if *order == linked.order => Some((holder.clone(), node.clone())),
            _ => None,
        })
        .expect("the holding account's record starts the linked order");
    assert_eq!(
        holding.0.as_str(),
        wallet.provider,
        "the wallet is the holder"
    );
    assert_eq!(holding.1.as_str(), NODE, "at the plan's first node");

    // The linked order's first move is the plan's provider's, not the wallet's, and the log admits all of it.
    let moves_before = stuck.core.operations_received(&wallet.provider);
    let ran = stuck
        .core
        .ran_on_tick(&linked.order)
        .expect("the linked order's route runs");
    let Some(Ran::Segments(done)) = ran.first() else {
        panic!("the linked order ran: {ran:?}")
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Settled { .. }),
        "{done:?}"
    );
    assert_eq!(
        done[0].segment.as_str(),
        linked.route.plan[0].segments[0].segment_id.as_str()
    );
    assert_eq!(
        stuck.core.operations_received(&wallet.provider),
        moves_before,
        "the wallet is asked nothing by the first move"
    );
    assert!(
        stuck.core.verified_whats().iter().any(|w| matches!(w,
            What::Effect { action: Action::MoveValue { order, provider, .. }, .. }
                if *order == linked.order && provider.as_str() == OUT_B)),
        "the first move, by the plan's provider, is in the log"
    );
    // The assembled Core's log is the real one, which admits each entry as it is appended: a run that returned
    // settled has every entry of the move admitted.
}

/// The guard inside the hand-on, tripped late: the move was done while the linked order kept the stuck order's ends, and
/// the customer then moved the destination. The tick's hand-on is refused with the typed reason, which the round names
/// for the host's journal (`Runs::hand_on_refused`), and nothing is handed on. Dropping the schedule's naming of it
/// (`schedule/run.rs`, after the lent hand-on) fails this test.
// verifies: REQ-ORD-43, INV-10
#[test]
fn a_hand_on_whose_destination_the_customer_moved_after_the_move_is_named_for_the_journal_by_the_tick()
 {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, &carries_out, &bob)
        .expect("moved");
    let Moved::CarriedOut {
        resolved: Resolved::Done,
        ..
    } = moved
    else {
        panic!("the move is done: {moved:?}")
    };
    // The customer gives a later authorisation for the part, ending at another account.
    let mut later = recorded(&stuck.core)
        .into_iter()
        .find_map(|(_, e)| match e {
            Entry::Verified(v) if matches!(v.outcome, Outcome::Permitted {}) => match v.what {
                What::Authorise {
                    authorisation: a, ..
                } if a.order == stuck.order => Some(a),
                _ => None,
            },
            _ => None,
        })
        .expect("the order's authorisation");
    later.authorisation = id("auth-moved");
    later.destination.account = id("acct-moved");
    later.parts = Some(vec![stuck.part.clone()]);
    later.given_by = kit::customer();
    stuck.core.registers().accounts.insert(
        "acct-moved".to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    let decided = stuck.core.policy().authorise(&later).expect("asked");
    assert!(decided.permit().is_some(), "{decided:?}");

    let round = stuck.core.tick();
    let handed = round
        .runs
        .handed_on(&stuck.order)
        .cloned()
        .expect("the tick tried the hand-on");
    let why = handed.expect_err("the linked order's ends are no longer the stuck order's");
    assert!(why.contains("EndsDiffer(BeneficiaryAccount)"), "{why}");
    assert_eq!(
        round.runs.hand_on_refused,
        vec![rutent_core_orch::stuck::HandOnRefusal {
            order: stuck.order.clone(),
            part: stuck.part.clone(),
            linked: linked.order.clone(),
            reason: rutent_core_orch::hand_on::EndsDiffer::BeneficiaryAccount,
        }]
    );
    assert!(
        !stuck
            .core
            .verified_whats()
            .iter()
            .any(|w| matches!(w, What::HoldingWithdrawal { order, .. } if *order == linked.order)),
        "nothing started the linked order"
    );
}

/// Whether the wallet itself answers that it holds the base amount for `order`: its own word, asked outside any
/// move, never the host's attribution.
fn wallet_holds(core: &mut Core, wallet: &InstalledWallet, order: &str, asking: &str) -> bool {
    wallet_holds_at_least(core, wallet, order, asking, AMOUNT)
}

/// Whether the wallet itself answers that it holds at least `amount` for `order`.
fn wallet_holds_at_least(
    core: &mut Core,
    wallet: &InstalledWallet,
    order: &str,
    asking: &str,
    amount: &str,
) -> bool {
    wallet_holds_in(core, wallet, order, asking, amount, "USDC")
}

/// Whether the wallet itself answers that it holds at least `amount` of `asset` for `order`.
fn wallet_holds_in(
    core: &mut Core,
    wallet: &InstalledWallet,
    order: &str,
    asking: &str,
    amount: &str,
    asset: &str,
) -> bool {
    let (_, answer) = core
        .ask_wallet(
            &wallet.provider,
            Operation::BalanceVerification(BalanceVerification {
                transaction: asking.to_owned(),
                provider: wallet.provider.clone(),
                session: "s-1".to_owned(),
                account: order.to_owned(),
                asset: asset.to_owned(),
                amount: amount.to_owned(),
            }),
        )
        .expect("the wallet answers");
    let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap();
    answer["statement"]["outcome"]["sufficient"] == true
}

/// The stuck order's value handed on once, as the log and the wallet both say: the move done, the hand-on recorded,
/// and the host's attribution of the order gone with the withdrawal.
fn handed_on_once(stuck: &mut Stuck, linked: &AcceptedLinked, bob: &Actor, decision: &Decided) {
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, decision, bob)
        .expect("moved");
    let Moved::CarriedOut {
        effect: _,
        resolved: Resolved::Done,
        ..
    } = moved
    else {
        panic!("the move is done: {moved:?}")
    };
    stuck
        .core
        .handed_on_on_tick(&stuck.order)
        .expect("handed on");
    let withdrawals = stuck
        .core
        .verified_whats()
        .iter()
        .filter(|w| matches!(w, What::HoldingWithdrawal { order, .. } if *order == linked.order))
        .count();
    assert_eq!(withdrawals, 1, "one withdrawal starts the linked order");
    assert_eq!(
        stuck.core.holdings().attributions(),
        [(NODE.to_owned(), Vec::new())],
        "the account holds nothing for the order once it left"
    );
}

/// The wallet's module restarts, and the wallet's record of the order with it; the host still attributes the value,
/// which the wallet now says it doesn't hold. Core, opened again, asks the wallet what it holds for each order the
/// log settled at its node and lands again only what it lacks, under a transaction of its own: the wallet holds the
/// value again, the host attributes it once, and a second reopening lands nothing more. Then the stuck order's value
/// is handed on, its release finding the value in the account (`REQ-ORD-43`, `INV-1`).
// verifies: REQ-ORD-43, INV-1
#[test]
fn holding_account_whose_module_restarted_is_re_landed_from_the_log_before_a_release() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let held = stuck.core.holdings().attributions();
    assert!(stuck.core.restart_module(&wallet.provider));
    assert!(
        !wallet_holds(&mut stuck.core, &wallet, &order, "ask-1"),
        "the wallet's record is gone"
    );
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert!(
        wallet_holds(&mut stuck.core, &wallet, &order, "ask-2"),
        "re-landed from the log"
    );
    assert_eq!(
        stuck.core.holdings().attributions(),
        held,
        "attributed once"
    );
    // Opened again: the wallet is asked, holds it, and nothing more is landed.
    let asked = stuck.core.operations_received(&wallet.provider);
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        stuck.core.operations_received(&wallet.provider),
        asked + 1,
        "one question, no landing"
    );
    assert_eq!(stuck.core.holdings().attributions(), held);
    let twice = (2 * AMOUNT.parse::<u128>().unwrap()).to_string();
    assert!(
        !wallet_holds_at_least(&mut stuck.core, &wallet, &order, "ask-3", &twice),
        "the wallet holds the log's amount once, never twice"
    );
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &decided);
}

/// A public network keeps its standing while a handed-on order's value waits on it (`T-020-68`, the review of #359):
/// the stuck order's value rests in the holding account at `sim-chain-b`, and once it is handed on it waits there for the
/// linked order, whose route starts from the node. At each step a delisting of the node's network is decided by policy
/// and refused, and the network stays listed.
// verifies: REQ-CAT-22
#[test]
fn network_is_not_delisted_while_a_handed_on_orders_value_waits_at_its_node() {
    use rutent_contracts::core_internal::{Action, CatalogueChange};
    let refused = |core: &mut Core, why: &str| {
        let refused = core
            .delist_public_network(&kit::id(NODE))
            .expect_err("the delisting is refused");
        assert!(
            format!("{refused:?}").contains("InUse"),
            "{why}: {refused:?}"
        );
        assert!(
            core.public_networks()
                .iter()
                .any(|n| n.network.as_str() == NODE),
            "{why}: still listed"
        );
        assert!(
            !core.verified_whats().iter().any(|w| matches!(
                w,
                What::Effect {
                    action: Action::ChangeCatalogue {
                        change: CatalogueChange::DelistPublicNetwork,
                        ..
                    },
                    ..
                }
            )),
            "{why}: no effect is recorded"
        );
    };
    let mut stuck = stuck_at_the_public_node();
    refused(&mut stuck.core, "the stuck order's value rests at the node");
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &decided);
    refused(
        &mut stuck.core,
        "the handed-on value waits for the linked order",
    );
}

/// A landing Core owes at a holding account whose module runs no process now is not tried (`Landing::restore`'s
/// `NotNow`, `T-020-46`, `T-024-21`; `T-020-61`, item 9's Low): the wallet's record gone, Core and its platform restart
/// with every release held until the operator confirms it, so the wallet runs nothing, and the restarted Core asks it
/// nothing and lands nothing. Once the operator confirmed its releases, a Core opened again lands the log's amount, once.
// verifies: NFR-6, INV-1
#[test]
fn landing_owed_at_a_holding_account_that_runs_nothing_now_is_tried_once_it_runs() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let held = stuck.core.holdings().attributions();
    assert!(stuck.core.restart_module(&wallet.provider));
    assert!(
        !wallet_holds(&mut stuck.core, &wallet, &order, "ask-1"),
        "the wallet's record is gone"
    );
    stuck.core = scenario().restart_holding(stuck.core, 1, &mut Reference);
    assert!(
        stuck
            .core
            .fleet()
            .platform
            .awaiting_confirmation(&wallet.provider)
            .is_some(),
        "the wallet's release is held"
    );
    assert_eq!(
        stuck.core.restore_transaction(NODE, &order),
        None,
        "no process runs, so no restore can go under a transaction now"
    );
    assert_eq!(
        stuck.core.operations_received(&wallet.provider),
        0,
        "not now: since its platform restarted, the restarted Core asked the wallet nothing"
    );
    stuck
        .core
        .confirm_releases()
        .expect("the operator confirms the releases");
    // Core's own landing job asks again what it owes there, on its next tick: the deployment retries nothing
    // (`T-020-60` item (8)).
    stuck.core.tick();
    assert!(
        wallet_holds(&mut stuck.core, &wallet, &order, "ask-2"),
        "landed by Core's tick once the wallet runs"
    );
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert!(
        wallet_holds(&mut stuck.core, &wallet, &order, "ask-3"),
        "still landed once Core reopens"
    );
    assert_eq!(
        stuck.core.holdings().attributions(),
        held,
        "attributed once"
    );
}

/// The wallet's module restarts after the operator decided to hand the stuck order's value on, and the wallet's record
/// of the order goes with it. Core, which ran on, reads the platform's report of the restart and restores in the account
/// what the log holds for the order before the withdrawal, under a transaction of its own: the move is done, the order
/// handed on once, and the host's attribution of the order gone with the withdrawal (`REQ-ORD-43`).
// verifies: REQ-ORD-43
#[test]
fn stuck_order_is_handed_on_after_the_holding_accounts_module_restarts() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    assert!(stuck.core.restart_module(&wallet.provider));
    assert!(
        !wallet_holds(&mut stuck.core, &wallet, &order, "ask-1"),
        "the wallet's record is gone"
    );
    handed_on_once(&mut stuck, &linked, &bob, &decided);
}

/// A stuck order's value rests in the wallet's account, its linked order accepted, when Core and its platform crash
/// and restart mid-run (`T-024-21`): the platform restarted on its record restarts every module, the wallet's with
/// its record of the account, and holds its releases until the operator confirms them through Core's decided path.
/// The restarted Core finds the wallet's module started anew, asks it what it holds for the order the log settled at
/// its node and lands again only what it lacks: the wallet's own per-order answer is then the log's figure, at least
/// the order's value and not a unit more, and the host attributes it once. The operator decides the hand-on on the
/// restarted Core, and the order is handed on once, after which the wallet's own answer, asked again, holds nothing for
/// the order, as the log's withdrawal says (`REQ-ORD-43`).
// verifies: REQ-ORD-43
#[test]
fn stuck_order_is_handed_on_after_the_holding_account_restarts_mid_run() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let held = stuck.core.holdings().attributions();
    let start = stuck.core.fleet().platform.start_of(&wallet.provider);
    stuck.core = scenario().restart(stuck.core, 1, &mut Reference);
    // The landings owed are Core's own landing job's to ask again, on the deployment's next tick (`T-020-60` item (8)).
    stuck.core.tick();
    assert_eq!(stuck.core.restarts(), 1);
    assert_ne!(
        stuck.core.fleet().platform.start_of(&wallet.provider),
        start,
        "the wallet's module started anew with its platform"
    );
    assert!(
        stuck
            .core
            .fleet()
            .platform
            .awaiting_confirmation(&wallet.provider)
            .is_none(),
        "the operator confirmed the wallet's release as Core opened"
    );
    // What the log settled at the node for the order, against the wallet's own answer for it.
    let settled: u128 = AMOUNT.parse().expect("an amount");
    assert!(
        wallet_holds_at_least(
            &mut stuck.core,
            &wallet,
            &order,
            "ask-1",
            &settled.to_string()
        ),
        "the wallet holds the log's figure for the order again"
    );
    assert!(
        !wallet_holds_at_least(
            &mut stuck.core,
            &wallet,
            &order,
            "ask-2",
            &(settled + 1).to_string()
        ),
        "and not a unit more"
    );
    assert_eq!(
        stuck.core.holdings().attributions(),
        held,
        "the host attributes it once"
    );
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    // One withdrawal in the log, and the host's attribution of the order gone with it.
    handed_on_once(&mut stuck, &linked, &bob, &decided);
    assert!(
        !wallet_holds_at_least(&mut stuck.core, &wallet, &order, "ask-3", "1"),
        "the wallet holds nothing for the handed-on order"
    );
}

/// The wallet's module restarts and the operating system gives its new process the id the old one had (the platform's
/// test hook reports it so): the host still sees the module restarted, since it reads the start the platform minted,
/// not the process id, and a restore goes under a transaction the earlier start never took. Core, opened again, lands
/// again what the log holds for the order and the wallet lost: the wallet holds the order's value once, and the host
/// attributes it once (`REQ-ORD-43`, `INV-1`, `T-024-21`).
// verifies: REQ-ORD-43, INV-1
#[test]
fn module_restarted_under_the_same_process_id_is_seen_as_restarted() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let held = stuck.core.holdings().attributions();
    let pid = stuck
        .core
        .fleet()
        .platform
        .process(&wallet.provider)
        .expect("the wallet runs");
    let start = stuck.core.fleet().platform.start_of(&wallet.provider);
    let restore = stuck.core.restore_transaction(NODE, &order);
    assert!(
        !stuck.core.holding_account_restarted(NODE),
        "not restarted yet"
    );
    assert!(stuck.core.restart_module(&wallet.provider));
    stuck
        .core
        .fleet_mut()
        .platform
        .report_process_as(&wallet.provider, pid);
    assert_eq!(
        stuck.core.fleet().platform.process(&wallet.provider),
        Some(pid),
        "the restarted module's process has the id the old one had"
    );
    assert_ne!(
        stuck.core.fleet().platform.start_of(&wallet.provider),
        start,
        "another start"
    );
    assert!(
        stuck.core.holding_account_restarted(NODE),
        "seen as restarted under the same process id"
    );
    assert!(
        restore.is_some() && stuck.core.restore_transaction(NODE, &order) != restore,
        "a restore goes under a transaction the earlier start never took"
    );
    assert!(
        !wallet_holds(&mut stuck.core, &wallet, &order, "ask-1"),
        "the wallet's record is gone"
    );
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert!(
        wallet_holds(&mut stuck.core, &wallet, &order, "ask-2"),
        "re-landed from the log"
    );
    let twice = (2 * AMOUNT.parse::<u128>().unwrap()).to_string();
    assert!(
        !wallet_holds_at_least(&mut stuck.core, &wallet, &order, "ask-3", &twice),
        "the wallet holds the log's amount once, never twice"
    );
    assert_eq!(
        stuck.core.holdings().attributions(),
        held,
        "attributed once"
    );
}

/// How many inputs of `kind` the log holds about `order`.
fn inputs_of(
    core: &Core,
    order: &Id,
    kind: fn(&rutent_contracts::state_machine::Observed) -> bool,
) -> usize {
    core.inputs()
        .iter()
        .filter(|i| i.subject.order.as_str() == order.as_str() && kind(&i.observed))
        .count()
}

/// The hand-on of a stuck order's value, cut short by a crash right after the first order's `handed_on` reached the
/// log, before the linked order's `route_chosen`. The assembled Core opened again rebuilds from the log the hand-on it
/// holds half of, and the holding account's withdrawal its mover kept (the effect, its `done` result, the linked
/// order's acceptance and decision record, the wallet's own answer): asked again, it appends the linked order's
/// `route_chosen` and the holding account's record of its start, each once, and the `handed_on` stays the one the log
/// took; the route it logged is the one the linked order was accepted on, so its first move runs and settles
/// (`REQ-ORD-43`, `INV-4`).
// verifies: REQ-ORD-43, INV-4
#[test]
fn pending_hand_on_is_rebuilt_from_the_log_through_the_assembly() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, &decided, &bob)
        .expect("moved");
    let Moved::CarriedOut {
        effect: _,
        resolved: Resolved::Done,
        ..
    } = moved
    else {
        panic!("the move is done: {moved:?}")
    };
    rutent_scenarios::harness::plant(
        &mut stuck.core,
        &rutent_scenarios::harness::Fault::CrashAfterRecord {
            call: "input",
            nth: 0,
        },
    );
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stuck.core.handed_on_on_tick(&stuck.order)
    }));
    assert!(crashed.is_err(), "the crash stopped Core");
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    let _bob = staff(&stuck.core, "desk-b", "bob");
    let handed_on = |o: &rutent_contracts::state_machine::Observed| {
        matches!(
            o,
            rutent_contracts::state_machine::Observed::HandedOn { .. }
        )
    };
    let chosen = |o: &rutent_contracts::state_machine::Observed| {
        matches!(
            o,
            rutent_contracts::state_machine::Observed::RouteChosen { .. }
        )
    };
    assert_eq!(
        inputs_of(&stuck.core, &stuck.order, handed_on),
        1,
        "the handed_on is in the log"
    );
    assert_eq!(
        inputs_of(&stuck.core, &linked.order, chosen),
        0,
        "the linked route_chosen is not"
    );
    stuck
        .core
        .handed_on_on_tick(&stuck.order)
        .expect("the hand-on, rebuilt from the log, completes");
    assert_eq!(
        inputs_of(&stuck.core, &stuck.order, handed_on),
        1,
        "the handed_on once"
    );
    assert_eq!(
        inputs_of(&stuck.core, &linked.order, chosen),
        1,
        "the linked route_chosen once"
    );
    let starts = stuck
        .core
        .verified_whats()
        .iter()
        .filter(|w| matches!(w, What::HoldingWithdrawal { order, .. } if *order == linked.order))
        .count();
    assert_eq!(
        starts, 1,
        "the holding account's record starts the linked order once"
    );
    // The route the reopened Core logged is the one the linked order was accepted on, segment by segment: its first
    // move runs on it and settles.
    let ran = stuck
        .core
        .ran_on_tick(&linked.order)
        .expect("the linked order's route runs");
    let Some(Ran::Segments(done)) = ran.first() else {
        panic!("the linked order ran: {ran:?}")
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Settled { .. }),
        "{done:?}"
    );
}

/// A stuck order whose value rests in the wallet's account, its linked order accepted, when Core reopens: the
/// reopened Core holds the account's attribution of the order as the log has it, and the linked order's accepted
/// route rebuilt from the log (its acceptance and the record its route was chosen by), so the operator's hand-on goes
/// ahead on it. Then the linked order, stopped right after policy decided its first move, is started again from the log
/// by a second reopening and runs its first move (`NFR-6`, `REQ-ORD-43`).
// verifies: NFR-6
#[test]
fn holdings_and_accepted_routes_of_a_reopened_order_are_rebuilt_from_the_log() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let held = stuck.core.holdings().attributions();
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        stuck.core.holdings().attributions(),
        held,
        "the account holds the order's value as the log has it"
    );
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &decided);
    rutent_scenarios::harness::plant(
        &mut stuck.core,
        // The linked order's authorisation is the customer's, registered at its acceptance (`T-020-61`, H2): the run
        // stops right after policy decided its first move, before the effect is recorded.
        &rutent_scenarios::harness::Fault::CrashAfterRecord {
            call: "decide",
            nth: 0,
        },
    );
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stuck.core.ran_on_tick(&linked.order)
    }));
    assert!(crashed.is_err(), "the crash stopped Core");
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    let ran = stuck
        .core
        .ran_on_tick(&linked.order)
        .expect("the linked order runs on from the log");
    let Some(Ran::Segments(done)) = ran.first() else {
        panic!("the linked order ran: {ran:?}")
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Settled { .. }),
        "{done:?}"
    );
}

/// A WALLET hand-on cut short by a crash right after the first order's `handed_on` reached the log, before the
/// linked order's `route_chosen` and the holding account's record of the start. The reopened Core holds no
/// mover's record of the withdrawal, and the log holds the wallet's own answer to Core's question about the linked
/// order: the hand-on, asked again, writes the holding account's record of the start (`T-020-46`'s path) and no
/// `reserve_start`, which rests on a reserve's own `hand_on_start` answer the wallet never gave.
// verifies: REQ-ORD-43, REQ-ORD-40, INV-5
#[test]
fn a_wallet_hand_on_cut_after_its_handed_on_is_started_by_the_holding_record_not_a_reserve_start() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, &decided, &bob)
        .expect("moved");
    let Moved::CarriedOut {
        effect: _,
        resolved: Resolved::Done,
        ..
    } = moved
    else {
        panic!("the move is done: {moved:?}")
    };
    // The hand-on records the first order's `handed_on` (the first input), then the linked order's `route_chosen`: the
    // crash falls right after the first. (Once both are in the log the part is handed on, and a hand-on job is
    // refused as `NotWaiting`: the window where the job can run again is this one.)
    rutent_scenarios::harness::plant(
        &mut stuck.core,
        &rutent_scenarios::harness::Fault::CrashAfterRecord {
            call: "input",
            nth: 0,
        },
    );
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stuck.core.handed_on_on_tick(&stuck.order)
    }));
    assert!(crashed.is_err(), "the crash stopped Core");
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    let handed_on = |o: &rutent_contracts::state_machine::Observed| {
        matches!(
            o,
            rutent_contracts::state_machine::Observed::HandedOn { .. }
        )
    };
    let chosen = |o: &rutent_contracts::state_machine::Observed| {
        matches!(
            o,
            rutent_contracts::state_machine::Observed::RouteChosen { .. }
        )
    };
    assert_eq!(inputs_of(&stuck.core, &stuck.order, handed_on), 1);
    assert_eq!(
        inputs_of(&stuck.core, &linked.order, chosen),
        0,
        "the linked route_chosen is not in the log yet"
    );
    let starts_of = |core: &Core| {
        core.verified_whats()
            .iter()
            .filter(
                |w| matches!(w, What::HoldingWithdrawal { order, .. } if *order == linked.order),
            )
            .count()
    };
    assert_eq!(starts_of(&stuck.core), 0, "no start before the reopen");
    stuck
        .core
        .handed_on_on_tick(&stuck.order)
        .expect("the hand-on, rebuilt from the log, completes");
    assert_eq!(
        starts_of(&stuck.core),
        1,
        "the holding account's record starts the linked order once"
    );
    assert_eq!(
        stuck
            .core
            .verified_whats()
            .iter()
            .filter(|w| matches!(w, What::ReserveStart { .. }))
            .count(),
        0,
        "no reserve_start rests on a wallet's answer"
    );
}

/// What the real wallet answers a withdrawal is its own signed statement, which the platform passes on and the host
/// keeps re-serialised as the holder's stated entry (`T-020-26`): the bytes kept still verify under the key the
/// wallet's release publishes, are the wallet's by that key for the operator's party once the log accepted the
/// release, and a changed figure no longer verifies.
// verifies: REQ-AUD-2, REQ-ORD-40
#[test]
fn real_plain_wallets_re_serialised_answer_verifies_under_its_published_key() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let order = stuck.order.clone();
    let core = &mut stuck.core;

    // The holding account's withdrawal for the linked order's route, from where the original order's value rests.
    let (start, question) = core
        .withdraw_handed_on(&linked.route.plan[0].segments, order.as_str(), AMOUNT)
        .expect("the wallet withdraws");
    assert_eq!(start.reserve, wallet.provider);
    assert_eq!(start.node, NODE);
    assert_eq!(start.record.amount, AMOUNT.parse::<u128>().unwrap());

    // The answer, as kept: a signed result under the key the release publishes, which the wallet made.
    let signed: serde_json::Value = serde_json::from_slice(&start.answer).expect("a signed result");
    assert_eq!(signed["maker"], wallet.provider.as_str());
    assert_eq!(
        signed["shape"],
        rutent_contracts::provider_role::RESULT_SHAPE
    );
    assert_eq!(
        signed["statement"]["transaction"],
        start.transaction.as_str()
    );
    assert_eq!(signed["signature"]["key"], wallet.statement_key().as_str());
    assert!(
        rutent_conformance::signing::verify(&start.answer).is_ok(),
        "the re-serialised answer verifies"
    );
    let mut changed = signed.clone();
    changed["statement"]["outcome"]["amount_out"] = "1".into();
    assert!(
        rutent_conformance::signing::verify(&serde_json::to_vec(&changed).unwrap()).is_err(),
        "a changed figure doesn't"
    );

    // The log attributes it to the wallet: the operator's question first, under the wallet's own transaction, about
    // the linked order, then the answer.
    let about = About {
        order: Some(linked.order.clone()),
        segment: None,
        transaction: Some(id(&start.transaction)),
        node: None,
    };
    let asked = core
        .state_by(&question, &kit::operator(), &about)
        .expect("the question is recorded");
    assert!(
        is_verified(&attribution_at(core, &asked)),
        "the operator's question is the operator's"
    );
    let answered = core
        .state_answer(&start.answer, &about)
        .expect("the answer is recorded");
    match attribution_at(core, &answered) {
        Attribution::Verified { who } => {
            assert_eq!(who.acts.as_str(), wallet.provider);
            assert_eq!(who.party, kit::operator().party);
        }
        other => panic!("the wallet's answer is verified: {other:?}"),
    }
}

/// Two values of one order rest at the wallet's node as the log holds them, the wallet's module restarts, and one
/// part is handed on: Core's withdrawal restores the order's whole value at the node first, so after the part leaves
/// the wallet still holds the other value for the order and the host attributes it there (`INV-1`, `REQ-ORD-43`,
/// `T-020-46`). Restoring the part alone would leave the order's other value unheld.
// verifies: INV-1, REQ-ORD-43
#[test]
fn hand_on_after_a_module_restart_restores_the_orders_whole_value_at_the_node() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let route = linked.route.plan[0].segments.clone();
    assert!(stuck.core.restart_module(&wallet.provider));
    let part: u128 = AMOUNT.parse().expect("an amount");
    let whole = (2 * part).to_string();
    stuck
        .core
        .withdraw_for_a_hand_on(&route, &order, AMOUNT, &whole)
        .expect("withdrawn");
    assert!(
        wallet_holds_at_least(&mut stuck.core, &wallet, &order, "ask-other", AMOUNT),
        "the wallet still holds the order's other value"
    );
    let attributed: u128 = stuck
        .core
        .holdings()
        .attributions()
        .into_iter()
        .filter(|(node, _)| node == NODE)
        .flat_map(|(_, held)| held)
        .filter(|h| h.order == order)
        .map(|h| h.amount)
        .sum();
    assert_eq!(
        attributed, part,
        "the host attributes the other value at the node"
    );
}

/// What the host attributes to each order at `node`.
fn attributed_at(core: &mut Core, node: &str) -> Vec<(String, u128)> {
    core.holdings()
        .attributions()
        .into_iter()
        .filter(|(n, _)| n == node)
        .flat_map(|(_, held)| held)
        .map(|h| (h.order, h.amount))
        .collect()
}

/// A stuck order's value handed on, then Core reopened: the reopened Core reads the value as gone from the node with
/// the hand-on, so the host attributes nothing to the order there and the wallet holds nothing for it; nothing is
/// landed again (`INV-1`, `INV-8`, `T-020-46`).
// verifies: INV-1, INV-8
#[test]
fn handed_on_value_is_not_landed_again_after_core_reopens() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &decided);
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        attributed_at(&mut stuck.core, NODE),
        Vec::new(),
        "nothing attributed again"
    );
    assert!(
        !wallet_holds_at_least(&mut stuck.core, &wallet, &order, "ask-after", "1"),
        "the wallet holds nothing for the handed-on order"
    );
}

/// Core reopened between a hand-on's withdrawal and the hand-on itself: the reopened Core reads the value as gone
/// with the done withdrawal, lands nothing again, and the hand-on then goes ahead, the account still holding nothing
/// for the order (`INV-1`, `INV-8`, `T-020-46`).
// verifies: INV-1, INV-8
#[test]
fn value_withdrawn_for_a_hand_on_is_not_landed_again_when_core_reopens_before_the_hand_on() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let order = stuck.order.as_str().to_owned();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, &decided, &bob)
        .expect("moved");
    let Moved::CarriedOut {
        effect: _,
        resolved: Resolved::Done,
        ..
    } = moved
    else {
        panic!("the move is done: {moved:?}")
    };
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        attributed_at(&mut stuck.core, NODE),
        Vec::new(),
        "nothing attributed again"
    );
    assert!(
        !wallet_holds_at_least(&mut stuck.core, &wallet, &order, "ask-after", "1"),
        "the wallet holds nothing for the order"
    );
    stuck
        .core
        .handed_on_on_tick(&stuck.order)
        .expect("handed on");
    assert_eq!(attributed_at(&mut stuck.core, NODE), Vec::new());
}

/// Policy's `HoldingAccount` reads the deployment's register of holding accounts (`T-020-55` (1)): the operator
/// installed the wallet as the node's holding account, and the register names it, before Core reopens and after,
/// the register going on as the deployment keeps it. Once the register names another holder for the node, or none,
/// the answer follows the register, though the host's holdings Core carried across the reopen still name the wallet;
/// and the hand-on through the wallet, which policy would permit by the register, is refused once the register no
/// longer names it.
// verifies: REQ-AUZ-4, NFR-6
#[test]
fn holding_account_answer_reads_the_deployments_register_not_holdings_carried_across_a_reopen() {
    use rutent_core_authz::engine::{Need, Reply, Said, Source, Sources};

    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.provider.clone();
    let ask = |core: &Core, by: &str| {
        core.sources().supply(&Need {
            input: id(by),
            from: Source::HoldingAccount {
                node: NODE.to_owned(),
            },
        })
    };
    assert_eq!(ask(&stuck.core, &wallet), Reply::Given(Said::Yes));
    assert_eq!(ask(&stuck.core, "another-wallet"), Reply::Given(Said::No));

    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        ask(&stuck.core, &wallet),
        Reply::Given(Said::Yes),
        "the register goes on across the reopen"
    );
    let held_by = |core: &mut Core| {
        core.holdings()
            .account(NODE)
            .map(|a| a.provider().to_owned())
    };
    assert_eq!(held_by(&mut stuck.core), Some(wallet.clone()));

    stuck
        .core
        .registers()
        .holding_accounts
        .insert(NODE.to_owned(), "another-wallet".to_owned());
    assert_eq!(ask(&stuck.core, &wallet), Reply::Given(Said::No));
    stuck.core.registers().holding_accounts.remove(NODE);
    assert_eq!(ask(&stuck.core, &wallet), Reply::Missing);
    assert_eq!(
        held_by(&mut stuck.core),
        Some(wallet.clone()),
        "the host's holdings still name the wallet"
    );

    // The hand-on the register no longer backs is refused.
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (_, decision) = operator_decides(&mut stuck, &linked, &wallet);
    assert!(
        !matches!(&decision, Ok(d) if d.outcome == Answer::Permit {}),
        "{decision:?}"
    );
}

// A linked order's reversal back into the held node (`T-020-57`) ------------------------------------------------

const RAMP_C: &str = "sim-chain-ramp-c";
const OUT_C: &str = "sim-chain-out-c";

/// An order across a reserve, two ramps and a reserve out, to the network `sim-chain-d`: its move out of the public
/// node, the second ramp's, is refused its start, so its value rests in the wallet there, stuck for want of a route;
/// the wallet's release accepted in the log.
fn stuck_before_the_second_ramp() -> Stuck {
    let (mut core, session) = core_with("AC-6", &[CHAIN_IN, RAMP_B, RAMP_C, OUT_C]);
    core.registers().accounts.insert(
        ADDRESS.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    let wallet = core
        .install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    let asked = request(
        "req-stuck",
        &session,
        AMOUNT,
        CHAIN_IN,
        outer("sim-chain-a", "USDC"),
        outer("sim-chain-d", "USDC"),
        OUT_C,
        ADDRESS,
        "lowest_total_cost",
    );
    let order = accepted(&mut core, asked);
    let part = core.first_part(&order).expect("a started order");
    core.faults.refuse_begin = Some(2);
    core.ran_on_tick(&order).expect("the order runs");
    // Core's run leaves the part with no route on its own ticks, and the schedule lands the value on the first.
    core.leave_no_route(&order).expect("the part is stuck");
    assert!(core.is_stuck(&order, &part));
    assert_eq!(
        core.holdings().attributions(),
        [(
            NODE.to_owned(),
            vec![rutent_prov::holding::HeldForOrder {
                order: order.as_str().to_owned(),
                amount: AMOUNT.parse().unwrap(),
            }]
        )],
        "the schedule landed the value in the wallet"
    );
    Stuck {
        core,
        order,
        part,
        session,
        wallet,
    }
}

/// The customer's ask of the linked order: from the node, by the second ramp, to the address on `sim-chain-d`.
fn linked_on_the_second_ramp(stuck: &Stuck) -> LinkedOrder {
    let mut linked = linked_order(stuck);
    linked.route = serde_json::from_value(json!({
        "request_id": "req-linked",
        "round": {"kind": "shortlist"},
        "from": inner(NODE, "USDC"),
        "to": outer("sim-chain-d", "USDC"),
        "amount": AMOUNT,
        "objective": {"kind": "lowest_total_cost"},
    }))
    .expect("a route request");
    linked
}

/// The stuck order's value handed on to a linked order whose first move, the second ramp's transfer out of the node,
/// fails owing its reversal: the linked order, its accepted route, and the failed move's segment.
fn linked_first_move_failed() -> (Stuck, LinkedOrder, AcceptedLinked, Id) {
    let mut stuck = stuck_before_the_second_ramp();
    let wallet = stuck.wallet.clone();
    let asked = linked_on_the_second_ramp(&stuck);
    let linked = stuck
        .core
        .accept_linked(&asked)
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &carries_out);
    stuck.core.world().script_for(
        RAMP_C,
        "transfer",
        rutent_conformance::sim::Behaviour::act(rutent_conformance::sim::Act::Fail),
    );
    let ran = stuck
        .core
        .ran_on_tick(&linked.order)
        .expect("the linked order's route runs");
    let Some(Ran::Segments(done)) = ran.first() else {
        panic!("the linked order ran: {ran:?}")
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Failed),
        "{done:?}"
    );
    let segment = done[0].segment.clone();
    (stuck, asked, linked, segment)
}

/// A hand-on's linked order's first move out of the public node fails, owing its reversal. A route handed on has no
/// withdrawal: it starts from the node's holding account, which counts as its origin reserve, so Core asks the wallet
/// whether the credit came back. Until the node's network records the value back in the account, the wallet isn't asked
/// and nothing is landed; once it does, in full, Core reads it through the node's reader and hands the wallet its
/// reading (`T-020-60` (6)), and the wallet's own signed confirmation on that reading completes the reversal,
/// the log takes its evidence as the wallet's, and the value is landed again in the wallet for the linked order, whose
/// value it is now, as the wallet itself says (`REQ-ORD-43`, `INV-1`, `T-020-57`).
// verifies: REQ-ORD-43, INV-1
#[test]
fn linked_orders_reversal_back_into_a_held_node_is_confirmed_by_the_nodes_wallet_and_completes() {
    use rutent_core_orch::reversal::{Confirmation, NotCounted};
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    assert_eq!(owing.provider.as_str(), RAMP_C, "owed by the failed ramp");

    // Nothing came back yet: the node's network records no movement back into the account, so the wallet isn't asked,
    // and nothing is landed again (`T-020-60` (6)).
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the reversal is judged");
    assert!(
        matches!(
            answer,
            Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::NotReturned,
            }
        ),
        "{answer:?}"
    );
    stuck.core.tick();
    assert!(
        !wallet_holds_at_least(
            &mut stuck.core,
            &wallet,
            linked.order.as_str(),
            "ask-short",
            "1"
        ),
        "nothing landed again"
    );
    // That tick judged the reversal again, and found nothing back either.
    let again = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the reversal is judged");
    assert!(
        matches!(
            again,
            Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::NotReturned,
            }
        ),
        "{again:?}"
    );

    // The account took the credit back, in full, on the node's network: Core reads it through the node's reader, the
    // wallet confirms on that reading, and the reversal completes on its word (`T-020-60` (6)).
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the wallet is asked");
    let Confirmation::Completed(done) = answer else {
        panic!("completed: {answer:?}")
    };
    assert_eq!(done.whose.as_str(), wallet.provider, "on the wallet's word");
    assert!(
        stuck.core.verified_whats().iter().any(|w| matches!(w,
            What::Evidence { order, segment: s, whose, .. }
                if *order == linked.order && *s == segment && whose.as_str() == wallet.provider)),
        "the log takes the evidence as the wallet's"
    );
    stuck.core.tick();
    assert!(
        wallet_holds(&mut stuck.core, &wallet, linked.order.as_str(), "ask-back"),
        "landed again in the wallet for the linked order, as the wallet says"
    );
    assert!(
        !wallet_holds(&mut stuck.core, &wallet, stuck.order.as_str(), "ask-first"),
        "nothing for the order it was handed on from"
    );
    stuck.core.tick();
    assert_eq!(
        stuck.core.holdings().attributions(),
        [(
            NODE.to_owned(),
            vec![rutent_prov::holding::HeldForOrder {
                order: linked.order.as_str().to_owned(),
                amount: AMOUNT.parse().unwrap(),
            }]
        )],
        "attributed once, to the linked order"
    );
}

/// A hand-on's linked order's first move out of the held public node fails, owing its reversal, and its value comes
/// back into the node's holding account on the node's network (`T-020-60` (6), `REQ-ORD-3`, `INV-3`). Core confirms it
/// from the network's reader: never from a credit record in the wallet's own state, which a test alone could write, so
/// such a record (and a reading planted beside it) gets the wallet asked nothing. While the node's reader can't be read,
/// nothing is asked or settled, and the reversal waits. Once it reads the movement the network ties to the reversed
/// segment, final, into the holding account the order's `holding_withdrawal` names, in full, Core hands the wallet its
/// reading, the wallet confirms on it, and the completion's evidence names the movement and the reader and version
/// that read it (`REQ-AUD-4`).
// verifies: REQ-ORD-3, INV-3
#[test]
fn reversal_back_into_a_held_public_node_is_confirmed_from_the_networks_reader() {
    use rutent_core_orch::reversal::{Confirmation, NotCounted};
    use rutent_scenarios::sim::readers::{Plan, READER_VERSION, reader_name};
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    let tx = owing.transaction.as_str().to_owned();

    // A credit record in the wallet's own state, and a reading planted beside it: only a test writes either, and Core
    // asks the wallet nothing on them.
    let credit = json!({ "asset": "USDC", "amount": AMOUNT }).to_string();
    let planted = json!({
        "segment": tx, "network": NODE, "movement": tx, "destination": wallet.provider,
        "asset": "USDC", "amount": AMOUNT, "standing": "final", "reader": reader_name(NODE),
        "version": READER_VERSION,
    })
    .to_string();
    stuck
        .core
        .world()
        .seed_state(&wallet.provider, &format!("credit/{tx}"), &credit);
    stuck
        .core
        .world()
        .seed_state(&wallet.provider, &format!("reading/{tx}"), &planted);

    // The node's network listed again without a spelling of the segment's asset: Core asks its reader nothing of the
    // movement back and the wallet nothing, and the reversal waits, its reason naming the network and the asset, which
    // the core host writes as `by=reversal outcome=waits reason=no_spelling` (the clean review of #639, finding 1).
    let listed = stuck
        .core
        .public_networks()
        .into_iter()
        .find(|n| n.network.as_str() == NODE)
        .expect("the node's network is listed");
    let mut unspelled = listed.clone();
    unspelled
        .listing
        .as_mut()
        .expect("a listing")
        .assets
        .clear();
    stuck
        .core
        .list_public_network(unspelled, "list-node-without-spellings")
        .expect("listed without spellings");
    let asked_before = stuck.core.confirmations_asked(&linked.order, &segment);
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the reversal is judged");
    let no_spelling = NotCounted::NoSpelling {
        network: NODE.to_owned(),
        asset: "USDC".to_owned(),
    };
    assert_eq!(
        answer,
        Confirmation::NotCompleted {
            statement: None,
            why: no_spelling.clone(),
        },
        "no spelling, nothing asked"
    );
    assert_eq!(
        stuck.core.confirmations_asked(&linked.order, &segment),
        asked_before,
        "the holding account isn't asked"
    );
    let line = rutent_core_orch::segments::GradingOutcome::of_not_counted(&no_spelling);
    assert_eq!(
        (
            line.outcome,
            line.reason,
            line.network.as_deref(),
            line.asset.as_deref()
        ),
        ("waits", "no_spelling", Some(NODE), Some("USDC"))
    );
    assert!(
        stuck.core.owed_reversal(&linked.order, &segment).is_ok(),
        "the reversal stays owed"
    );
    stuck
        .core
        .list_public_network(listed, "list-node-spelled-again")
        .expect("listed with its spellings again");

    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the reversal is judged");
    assert!(
        matches!(
            answer,
            Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::NotReturned,
            }
        ),
        "no movement on the network, so nothing is asked: {answer:?}"
    );

    // The value comes back on the node's network, but its reader can't stand behind any movement now: nothing is
    // asked, and the reversal waits.
    stuck
        .core
        .return_on_network(NODE, &tx, &wallet.provider, "USDC", AMOUNT);
    let mut plan = Plan::default();
    plan.hostile
        .insert(NODE.to_owned(), vec!["unread-movements".to_owned()]);
    stuck.core.plant_readers(&plan);
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the reversal is judged");
    assert!(
        matches!(
            answer,
            Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::ReaderUnreadable,
            }
        ),
        "an unreadable reader settles nothing: {answer:?}"
    );
    assert!(
        stuck.core.owed_reversal(&linked.order, &segment).is_ok(),
        "the reversal stays owed"
    );

    // The reader reads the movement as not yet final: Core judges finality itself, so a pending movement back is no
    // movement back yet. The holding account isn't asked, and the reversal stays owed (the review of #356's round 2,
    // M2: no holding account's own finality check is the gate).
    let mut pending = Plan::default();
    pending
        .hostile
        .insert(NODE.to_owned(), vec!["pending".to_owned()]);
    stuck.core.plant_readers(&pending);
    let asked_before = stuck.core.confirmations_asked(&linked.order, &segment);
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the reversal is judged");
    assert!(
        matches!(
            answer,
            Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::NotFinal,
            }
        ),
        "a pending movement back asks nothing: {answer:?}"
    );
    assert_eq!(
        stuck.core.confirmations_asked(&linked.order, &segment),
        asked_before,
        "the holding account isn't asked"
    );
    assert!(
        stuck.core.owed_reversal(&linked.order, &segment).is_ok(),
        "the reversal stays owed"
    );

    // The reader reads it again: the wallet confirms on Core's reading, and the completion names the movement and its
    // reader.
    stuck.core.plant_readers(&Plan::default());
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the wallet is asked");
    let Confirmation::Completed(done) = answer else {
        panic!("completed: {answer:?}")
    };
    assert_eq!(done.whose.as_str(), wallet.provider, "on the wallet's word");
    let named = stuck
        .core
        .verified_whats()
        .into_iter()
        .find_map(|w| match w {
            What::Evidence {
                order,
                segment: s,
                whose,
                movement,
                ..
            } if order == linked.order && s == segment && whose.as_str() == wallet.provider => {
                movement
            }
            _ => None,
        });
    let movement = named.expect("the completion's evidence names the movement it rests on");
    let under = stuck
        .core
        .reversal_asked_under(&tx)
        .expect("the reversal's own transaction");
    assert_ne!(under.as_str(), tx, "never the forward segment's");
    assert_eq!(
        (movement.network.as_str(), movement.id.as_str()),
        (
            NODE,
            rutent_conformance::sim::movement_id(under.as_str(), 0).as_str()
        ),
        "the movement back into the holding account, on the node's network, under the reversal's own transaction"
    );
    assert_eq!(
        (
            movement.read_by.reader.as_str(),
            movement.read_by.version.as_str()
        ),
        (reader_name(NODE).as_str(), READER_VERSION),
        "and the reader and version that read it"
    );
    stuck.core.tick();
    assert!(
        wallet_holds(&mut stuck.core, &wallet, linked.order.as_str(), "ask-back"),
        "landed again in the wallet for the linked order"
    );
}

/// The node's network records a movement tied to the reversed segment that isn't the value back in full into the
/// holding account: into another account, or short of what the move took in. Neither is the value back, so the wallet
/// is asked nothing and the reversal stays owed (`T-020-60` (6), `REQ-ORD-3`).
// verifies: REQ-ORD-3, INV-3
#[test]
fn movement_into_another_account_or_short_doesnt_confirm_a_reversal_into_a_held_node() {
    use rutent_core_orch::reversal::{Confirmation, NotCounted};
    for (into_holder, amount) in [(false, AMOUNT), (true, "999999")] {
        let (mut stuck, _, linked, segment) = linked_first_move_failed();
        let wallet = stuck.wallet.clone();
        let owing = stuck
            .core
            .owed_reversal(&linked.order, &segment)
            .expect("the reversal is owed");
        let destination = if into_holder {
            wallet.provider.clone()
        } else {
            "someone-else".to_owned()
        };
        stuck.core.return_on_network(
            NODE,
            owing.transaction.as_str(),
            &destination,
            "USDC",
            amount,
        );
        let answer = stuck
            .core
            .confirmed_on_tick(&linked.order, &segment)
            .expect("the reversal is judged");
        assert!(
            matches!(
                answer,
                Confirmation::NotCompleted {
                    statement: None,
                    why: NotCounted::NotReturned,
                }
            ),
            "{destination} {amount}: {answer:?}"
        );
        assert!(
            stuck.core.owed_reversal(&linked.order, &segment).is_ok(),
            "{destination} {amount}: the reversal stays owed"
        );
    }
}

/// The linked order's first move fails and its value comes back into the node's holding account, confirmed and
/// completed on the network's movement back. The part is recalculated from the node, and the new route's first move
/// fails too, owing a second reversal. Core reopens, so every movement the log's evidence names is relied on again. The
/// node's reader now ties the second movement back by destination and amount, so it answers with the first one: the
/// movement the first reversal's completion relies on. A movement another segment relied on is not the value back, so
/// the wallet is asked nothing and the second reversal stays owed; read as the network ties it, it completes
/// (`T-020-60` (6), the review of round 1, L3; `REQ-ORD-38`, `INV-3`).
// verifies: REQ-ORD-38, INV-3
#[test]
fn movement_back_another_segment_relied_on_confirms_no_reversal_into_a_held_node() {
    use rutent_core_orch::recalc::Recalculation;
    use rutent_core_orch::reversal::{Confirmation, NotCounted};
    use rutent_scenarios::sim::readers::Plan;
    let (mut stuck, _, linked, first) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &first)
        .expect("the first reversal is owed");
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &first)
        .expect("the wallet is asked");
    assert!(matches!(answer, Confirmation::Completed(_)), "{answer:?}");
    stuck.core.tick();
    // Recalculated from the node; the new route's first move fails as well, owing its own reversal.
    match stuck
        .core
        .recalculated_on_tick(&linked.order)
        .expect("the part is recalculated")
    {
        Recalculation::Recalculated(_) => {}
        other => panic!("recalculated: {other:?}"),
    }
    stuck.core.world().script_for(
        RAMP_C,
        "transfer",
        rutent_conformance::sim::Behaviour::act(rutent_conformance::sim::Act::Fail),
    );
    let ran = stuck
        .core
        .ran_once_on_tick(&linked.order)
        .expect("the recalculated route runs");
    let Ran::Segments(done) = ran else {
        panic!("ran: {ran:?}")
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Failed),
        "{done:?}"
    );
    let second = done[0].segment.clone();
    // Core stops and is opened again on its disk.
    let names = [CHAIN_IN, RAMP_B, RAMP_C, OUT_C];
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &second)
        .expect("the second reversal is owed");
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    stuck.core.plant_readers(&Plan {
        ties: true,
        ..Plan::default()
    });
    let asked_before = stuck.core.confirmations_asked(&linked.order, &second);
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &second)
        .expect("the reversal is judged");
    assert!(
        matches!(
            answer,
            Confirmation::NotCompleted {
                statement: None,
                why: NotCounted::NotReturned,
            }
        ),
        "the movement the first reversal relies on is no value back: {answer:?}"
    );
    assert_eq!(
        stuck.core.confirmations_asked(&linked.order, &second),
        asked_before,
        "the holding account isn't asked"
    );
    assert!(
        stuck.core.owed_reversal(&linked.order, &second).is_ok(),
        "the second reversal stays owed"
    );
    // Read as the network ties it, the movement back is the second reversal's own, and it completes.
    stuck.core.plant_readers(&Plan::default());
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &second)
        .expect("the wallet is asked");
    assert!(matches!(answer, Confirmation::Completed(_)), "{answer:?}");
}

/// The linked order's first move fails and its reversal completes on the wallet's word, and then the wallet's
/// confirmation can't be read back from the evidence store. Reopened, Core rebuilds what came back as nothing
/// confirmed (zero, failing closed), so there is no value it can route from: the part is recalculated by no one, and
/// Core's run leaves it to the operator, stuck with no route left, never a part no check times (`INV-3`;
/// `T-020-60` item (8), from `T-020-61`'s gap 1).
// verifies: INV-3, REQ-ORD-28
#[test]
fn confirmation_rebuilt_as_zero_leaves_a_part_the_stuck_check_names() {
    use rutent_core_orch::reversal::Confirmation;
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the wallet is asked");
    assert!(matches!(answer, Confirmation::Completed(_)), "{answer:?}");
    // The confirmation the completion rests on, as the log names it.
    let entries = stuck.core.log().entries().to_vec();
    let rests_on = entries
        .iter()
        .find_map(|(_, e)| match e {
            rutent_contracts::core_internal::Entry::Verified(v) => match &v.what {
                What::Evidence {
                    order,
                    segment: s,
                    rests_on,
                    ..
                } if *order == linked.order && *s == segment => rests_on.first().cloned(),
                _ => None,
            },
            rutent_contracts::core_internal::Entry::Stated(_) => None,
        })
        .expect("the completion's evidence rests on the wallet's confirmation");
    let commitment = entries
        .iter()
        .find_map(|(r, e)| match e {
            rutent_contracts::core_internal::Entry::Stated(s) if *r == rests_on => {
                Some(s.commitment.clone())
            }
            _ => None,
        })
        .expect("the confirmation's stated entry");
    stuck.core.unreadable_on_reopen(&commitment);

    // Core stops before the part is recalculated, and is opened again on its disk.
    let names = [CHAIN_IN, RAMP_B, RAMP_C, OUT_C];
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    let part = stuck.core.part_of(&linked.order).expect("a part");
    for _ in 0..3 {
        stuck.core.tick();
    }
    assert!(
        stuck.core.is_stuck(&linked.order, &part),
        "nothing evidenced to route from: the part is the operator's"
    );
    assert!(
        stuck.core.verified_whats().iter().any(|w| matches!(w,
            What::Input { input } if input.subject.order.as_str() == linked.order.as_str()
                && matches!(input.observed, rutent_contracts::state_machine::Observed::NoRoute { .. }))),
        "the log records the part with no route left, for the operator"
    );
    assert_eq!(
        stuck.core.followed(&linked.order).expect("followed").parts[0].state,
        rutent_contracts::state_machine::OrderState::Stuck,
        "and Core's record of the order names it stuck"
    );
}

/// The linked order's first move fails and its reversal completes on the wallet's word: the value is landed again in
/// the wallet for the linked order. The part is recalculated from the node, which retires the reversed move, and Core
/// stops before the new route runs. Reopened, Core rebuilds the returned value from the log's `reversal_completed` and
/// the wallet's confirmation it rests on, so when the new route's first move takes the value out of the node, the
/// wallet's landing of it is released, once, as a Core that ran on would release it: the wallet holds nothing more
/// for the linked order (`NFR-6`, `INV-1`, `T-020-57`).
// verifies: NFR-6, INV-1
#[test]
fn returned_value_retired_by_a_recalculation_is_rebuilt_after_core_reopens() {
    use rutent_core_orch::recalc::Recalculation;
    use rutent_core_orch::reversal::Confirmation;
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    // The node's network records the value back in the holding account; Core reads it through the node's reader
    // (`T-020-60` (6)).
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the wallet is asked");
    assert!(matches!(answer, Confirmation::Completed(_)), "{answer:?}");
    stuck.core.tick();
    assert!(
        wallet_holds(&mut stuck.core, &wallet, linked.order.as_str(), "ask-back"),
        "landed again for the linked order"
    );

    // Recalculated from the node: the reversed move is retired, and the new route waits to run.
    let _recalculated = match stuck
        .core
        .recalculated_on_tick(&linked.order)
        .expect("the part is recalculated")
    {
        Recalculation::Recalculated(recalculated) => recalculated,
        other => panic!("recalculated: {other:?}"),
    };
    assert!(
        stuck.core.verified_whats().iter().any(|w| matches!(w,
            What::Input { input } if input.subject.order.as_str() == linked.order.as_str()
                && matches!(&input.observed,
                    rutent_contracts::state_machine::Observed::RouteRecalculated { segments, .. }
                        if segments.iter().all(|s| s.segment_id.as_str() != segment.as_str())))),
        "the log recalculated the part, the reversed move left out"
    );

    // Core stops and is opened again on its disk.
    let names = [CHAIN_IN, RAMP_B, RAMP_C, OUT_C];
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    assert!(
        wallet_holds(
            &mut stuck.core,
            &wallet,
            linked.order.as_str(),
            "ask-reopened"
        ),
        "the wallet still holds the returned value"
    );

    // The new route's first move takes the value out of the node: its landing is released, once.
    stuck
        .core
        .ran_once_on_tick(&linked.order)
        .expect("the recalculated route runs");
    stuck.core.tick();
    stuck.core.tick();
    assert!(
        !wallet_holds_at_least(
            &mut stuck.core,
            &wallet,
            linked.order.as_str(),
            "ask-gone",
            "1"
        ),
        "released once the value left the node"
    );
    assert_eq!(
        stuck.core.holdings().attributions(),
        [(NODE.to_owned(), Vec::new())],
        "the account holds nothing for any order"
    );
}

/// The operator registers another module as the node's holding account after the hand-on. Core still asks the holder
/// the log names, the one whose `holding_withdrawal` started the linked order and the one party the log takes as the
/// reserve there, so Core and the log never name different confirmers: the reversal completes on the first wallet's
/// word, not the new module's (`REQ-ORD-43`, `REQ-ORD-3`, `T-020-57`'s review, L1).
// verifies: REQ-ORD-43, REQ-ORD-3
#[test]
fn reversal_is_asked_of_the_holder_the_log_names_after_the_node_is_registered_again() {
    use rutent_core_orch::reversal::Confirmation;
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    stuck
        .core
        .register_node_holding(NODE, "operator-wallet-2")
        .expect("the node is registered to another module");
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    // The node's network records the value back in the holding account; Core reads it through the node's reader
    // (`T-020-60` (6)).
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the holder the log names is asked");
    let Confirmation::Completed(done) = answer else {
        panic!("completed: {answer:?}")
    };
    assert_eq!(
        done.whose.as_str(),
        wallet.provider,
        "on the word of the holder that started the order"
    );
}

/// The holder the log names is a module the operator publishes whose release the log revoked after the hand-on: none
/// of its statements would be attributed, so Core doesn't ask it, says why, and the reversal stays owed (`REQ-ORD-3`,
/// `T-020-57`'s review, L1).
// verifies: REQ-ORD-3
#[test]
fn holder_with_no_release_in_force_is_not_asked_and_the_reversal_stays_owed() {
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    stuck
        .core
        .revoke_release(&wallet)
        .expect("the release is revoked");
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    let asked = stuck.core.operations_received(&wallet.provider);
    let refused = stuck.core.confirmed_on_tick(&linked.order, &segment);
    assert!(
        matches!(
            &refused,
            Err(StepError::Reversal(rutent_core_orch::reversal::ReversalError::HolderNotInForce(h)))
                if h.as_str() == wallet.provider
        ),
        "{refused:?}"
    );
    assert_eq!(
        stuck.core.operations_received(&wallet.provider),
        asked,
        "the wallet is asked nothing"
    );
    assert_eq!(
        stuck
            .core
            .owed_reversal(&linked.order, &segment)
            .expect("still owed")
            .transaction,
        owing.transaction
    );
}

/// The operator's catalogue settings stand when the deployment's own listing touches the catalogue (`T-020-49`, L2 of
/// #337's review): the operator unlists the node, then a wallet is installed there, which lists the node for its
/// registration; the node is off the public list again after it, as the operator's setting says. An advertisement's
/// join re-applies the settings the same way (`Core::advertise`).
// verifies: REQ-AUZ-6
#[test]
fn operators_catalogue_settings_stand_after_the_deployments_own_listing() {
    use rutent_contracts::core_internal::OperatorSetting;
    let (mut core, _) = core_with("AC-6", &[CHAIN_IN, RAMP_B, OUT_B]);
    assert!(
        core.catalogue().nodes().is_public(NODE),
        "the join listed it"
    );
    let unlisted: OperatorSetting = serde_json::from_value(serde_json::json!({
        "setting": "public_node", "node": { "network": NODE }, "listed": false,
    }))
    .expect("a setting");
    core.set_setting(&unlisted)
        .expect("the operator unlists it");
    assert!(!core.catalogue().nodes().is_public(NODE));
    core.install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    assert!(
        !core.catalogue().nodes().is_public(NODE),
        "the operator's setting stands after the wallet's install"
    );
}

/// The operator's `public_node` setting at `node`, listed or not.
fn public_node(node: &str, listed: bool) -> rutent_contracts::core_internal::OperatorSetting {
    serde_json::from_value(json!({
        "setting": "public_node", "node": { "network": node }, "listed": listed,
    }))
    .expect("a setting")
}

/// How many `set_setting` effects Core's log holds.
fn settings_set(core: &Core) -> usize {
    core.verified_whats()
        .iter()
        .filter(|w| {
            matches!(
                w,
                What::Effect {
                    action: rutent_contracts::core_internal::Action::ChangeCatalogue {
                        change: rutent_contracts::core_internal::CatalogueChange::SetSetting,
                        ..
                    },
                    ..
                }
            )
        })
        .count()
}

/// A public node can't be unlisted while a segment or a holding rests there (`T-020-65`, `REQ-CAT-22`, the rule in
/// `F-020`'s notes): with the order's value landed in the node's holding account, the operator's unlist is refused after
/// policy is asked, no effect is recorded and the node stays on the public list. Once nothing of Core's rests at the
/// node, an unlist is permitted, and the snapshot a route is chosen from leaves the node out: the same order is quoted
/// no route through it.
// verifies: REQ-CAT-22
#[test]
fn public_node_cannot_be_unlisted_while_a_segment_or_holding_rests_there() {
    use rutent_core_orch::intake::{Status, Told};
    use rutent_core_orch::settings::SettingRefused;
    let mut stuck = stuck_at_the_public_node();
    let before = settings_set(&stuck.core);
    let refused = stuck.core.set_setting(&public_node(NODE, false));
    assert!(
        matches!(&refused, Err(SettingRefused::Rests { node }) if node == NODE),
        "{refused:?}"
    );
    assert_eq!(settings_set(&stuck.core), before, "no effect recorded");
    assert!(
        stuck.core.catalogue().nodes().is_public(NODE),
        "still public"
    );

    // Nothing of Core's rests at the node: the unlist takes effect, and the snapshot leaves the node out.
    let (mut core, session) = core_with("AC-6", &[CHAIN_IN, RAMP_B, OUT_B]);
    core.registers().accounts.insert(
        ADDRESS.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    core.install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    core.set_setting(&public_node(NODE, false))
        .expect("nothing rests there: unlisted");
    assert!(!core.catalogue().nodes().is_public(NODE));
    let (_, told) = quoted(
        &mut core,
        request(
            "req-after-unlist",
            &session,
            AMOUNT,
            CHAIN_IN,
            outer("sim-chain-a", "USDC"),
            outer("sim-chain-e", "USDC"),
            OUT_B,
            ADDRESS,
            "lowest_total_cost",
        ),
    );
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

/// A stuck part handed on and its linked order, each on Core's own ticks (`T-020-61`, item 3): the operator decides the
/// hand-on and another desk moves it through Core's entry points; the next tick hands the part on, on the wallet's own
/// record of the withdrawal, and the one after registers the linked order's authorisation as its acceptance names it,
/// builds what it runs on from the log, and runs it from the node. No test's call carries either out.
// verifies: REQ-ORD-43
#[test]
fn linked_order_and_its_hand_on_run_on_cores_ticks() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked(&linked_order(&stuck))
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = rutent_core_orch::stuck::move_stuck(
        &mut stuck.core.ports(),
        &stuck.order,
        &carries_out,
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
    assert!(
        stuck.core.started(&linked.order).is_none(),
        "not started yet"
    );
    let round = stuck.core.tick();
    let handed = round
        .runs
        .handed_on(&stuck.order)
        .cloned()
        .expect("the tick hands the part on")
        .expect("handed on");
    assert_eq!(node_name(&handed.at.node), NODE);
    assert!(
        stuck.core.verified_whats().iter().any(|w| matches!(
            w,
            What::HoldingWithdrawal { order, .. } if *order == linked.order
        )),
        "the holding account's record starts the linked order"
    );
    let round = stuck.core.tick();
    assert!(
        round.runs.started.contains(&linked.order),
        "built from the log"
    );
    let ran = round
        .runs
        .ran(&linked.order)
        .expect("the linked order runs");
    let Some(Ran::Segments(done)) = ran.first() else {
        panic!("the linked order ran: {ran:?}")
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Settled { .. }),
        "{done:?}"
    );
    // Both orders' records point to each other: the hand-on's input on the first, the route handed on from it on the second.
    let inputs = stuck.core.inputs();
    assert!(inputs.iter().any(|i| i.subject.order.as_str() == stuck.order.as_str()
        && matches!(&i.observed, rutent_contracts::state_machine::Observed::HandedOn { linked_order, .. }
            if linked_order.as_str() == linked.order.as_str())));
    assert!(inputs.iter().any(|i| i.subject.order.as_str() == linked.order.as_str()
        && matches!(&i.observed, rutent_contracts::state_machine::Observed::RouteChosen { handed_on_from: Some(from), .. }
            if from.as_str() == stuck.order.as_str())));
}

/// A linked order is accepted by Core itself (`T-020-61`, item 10; the review of #355, H2): routed from the node by the
/// rounds, planned, the quote shown and the customer's acceptance taken on the starting provider's yes; the customer's
/// inputs kept as the operator's statement of them, the log holding its commitment, and read back when Core starts the
/// order; and the authorisation the acceptance names given by the customer under its own floor, as policy holds it in force.
// verifies: REQ-ORD-43
#[test]
fn linked_order_is_accepted_by_core_with_the_customers_inputs_logged() {
    use rutent_contracts::core_internal::ORDER_INPUTS_SHAPE;
    use rutent_contracts::router_api::PositiveAmount as Floor;
    use rutent_core_orch::schedule::Ports as _;
    let mut stuck = stuck_at_the_public_node();
    let mut asked = linked_order(&stuck);
    let floor = Floor::new("900000".to_owned()).expect("a floor");
    asked.floor = Some(floor.clone());
    let linked = stuck
        .core
        .accept_linked(&asked)
        .expect("Core accepts the linked order");
    // The customer's inputs, kept: the log holds the commitment of the operator's statement of them, and Core reads them back.
    let commitment = linked.inputs.clone().expect("the inputs were kept");
    assert!(
        stuck.core.log().entries().iter().any(|(_, e)| matches!(e,
            Entry::Stated(s) if s.what.statement.as_str() == ORDER_INPUTS_SHAPE && s.commitment == commitment)),
        "the log holds the inputs' commitment"
    );
    let history = stuck.core.log().entries().to_vec();
    let mut ports = stuck.core.ports();
    let read = rutent_core_orch::intake::linked::linked_inputs(
        &history,
        &mut |c| ports.kept(c),
        &linked.order,
    );
    assert_eq!(read, asked.inputs, "read back as the customer gave them");
    // The authorisation the acceptance names: the customer's, under its own floor, in force.
    let authorised = ports
        .in_force(&linked.order, &linked.authorisation)
        .expect("policy holds it in force");
    assert_eq!(authorised.given_by, kit::customer());
    assert_eq!(authorised.floor, Some(floor));
    // The quote shown and the customer's acceptance, by the customer, naming that authorisation.
    assert!(stuck.core.verified_whats().iter().any(|w| matches!(w,
        What::Shown { order, .. } if *order == linked.order)));
    assert!(stuck.core.verified_whats().iter().any(|w| matches!(w,
        What::Acceptance { order, authorisation, .. } if *order == linked.order && *authorisation == linked.authorisation)));
    assert_eq!(
        linked.route.plan.len(),
        1,
        "one part, planned from the node"
    );
}

/// A restart between a return's landing and its recalculation lands nothing twice (`T-020-61`, the review Lows of
/// `T-020-57`): the reversal of the linked order's first move completes on the wallet's word and Core's tick lands the
/// value again, its run held off for that tick; Core reopens, and the wallet holds exactly the value, once, before the
/// part is recalculated and after; the recalculated route then takes it out of the node, and its landing is released once.
// verifies: NFR-6, INV-4
#[test]
fn return_landed_before_a_restart_is_not_landed_again_before_its_recalculation() {
    use rutent_core_orch::recalc::Recalculation;
    use rutent_core_orch::reversal::Confirmation;
    use rutent_core_orch::schedule::Job;
    let (mut stuck, _, linked, segment) = linked_first_move_failed();
    let wallet = stuck.wallet.clone();
    let owing = stuck
        .core
        .owed_reversal(&linked.order, &segment)
        .expect("the reversal is owed");
    stuck.core.return_on_network(
        NODE,
        owing.transaction.as_str(),
        &wallet.provider,
        "USDC",
        AMOUNT,
    );
    let answer = stuck
        .core
        .confirmed_on_tick(&linked.order, &segment)
        .expect("the wallet is asked");
    assert!(matches!(answer, Confirmation::Completed(_)), "{answer:?}");
    // The landing's tick, Core's run held off by the operator's cadence, so the restart falls before the recalculation.
    stuck.core.set_cadence(Job::Run, u64::MAX);
    stuck.core.tick();
    let exactly = |core: &mut Core, asking: &str| {
        wallet_holds(
            core,
            &wallet,
            linked.order.as_str(),
            &format!("{asking}-once"),
        ) && !wallet_holds_at_least(
            core,
            &wallet,
            linked.order.as_str(),
            &format!("{asking}-twice"),
            &(2 * AMOUNT.parse::<u128>().unwrap()).to_string(),
        )
    };
    assert!(exactly(&mut stuck.core, "ask-landed"), "landed again, once");
    let names = [CHAIN_IN, RAMP_B, RAMP_C, OUT_C];
    stuck.core =
        Scenario::new("execution", "AC-6", given(&names)).reopen(stuck.core, 1, &mut Reference);
    stuck.core.tick();
    assert!(
        exactly(&mut stuck.core, "ask-reopened"),
        "a reopened Core lands nothing again"
    );
    // Core's run on again: the part is recalculated from the node, and the wallet still holds the value once.
    stuck.core.set_cadence(Job::Run, 0);
    assert!(
        matches!(
            stuck.core.recalculated_on_tick(&linked.order),
            Ok(Recalculation::Recalculated(_))
        ),
        "recalculated after the restart"
    );
    assert!(
        exactly(&mut stuck.core, "ask-recalculated"),
        "nothing landed twice"
    );
    stuck
        .core
        .ran_once_on_tick(&linked.order)
        .expect("the recalculated route runs");
    stuck.core.tick();
    stuck.core.tick();
    assert_eq!(
        stuck.core.holdings().attributions(),
        [(NODE.to_owned(), Vec::new())],
        "released once the value left the node: the account holds nothing for any order"
    );
}

// --- The customer's `accept_linked` call (#635) ------------------------------------------------------------------------

/// The customer's `accept_linked` call for the stuck order: from the node where the value rests, in the wallet's
/// account, to the original order's end, in the customer's session, with the inputs the route needs and its floor. It
/// names no amount: Core's records give it.
fn linked_call(stuck: &Stuck) -> rutent_scenarios::assembly::linked::LinkedCall {
    rutent_scenarios::assembly::linked::LinkedCall {
        from: stuck.order.clone(),
        holder: id(&stuck.wallet.provider),
        session: stuck.session.clone(),
        start: serde_json::from_value(inner(NODE, "USDC")).expect("an endpoint"),
        to: serde_json::from_value(outer("sim-chain-e", "USDC")).expect("an endpoint"),
        objective: serde_json::from_value(json!({ "kind": "lowest_total_cost" }))
            .expect("an objective"),
        inputs: BTreeMap::from([
            ("payer.bank_account".to_owned(), "acct-1".to_owned()),
            ("beneficiary.address".to_owned(), ADDRESS.to_owned()),
        ]),
        floor: PositiveAmount::new("1").expect("a floor"),
    }
}

/// How many linked orders the log holds accepted: acceptances of orders intake never opened.
fn linked_acceptances(core: &Core) -> Vec<Id> {
    let whats = core.verified_whats();
    let opened: Vec<Id> = whats
        .iter()
        .filter_map(|w| match w {
            What::OrderOpened { order, .. } => Some(order.clone()),
            _ => None,
        })
        .collect();
    whats
        .iter()
        .filter_map(|w| match w {
            What::Acceptance { order, .. } if !opened.contains(order) => Some(order.clone()),
            _ => None,
        })
        .collect()
}

/// The amount the linked order's route was chosen for, as the decision record the log holds says.
fn linked_amount(core: &mut Core, linked: &AcceptedLinked) -> String {
    use rutent_core_orch::schedule::Ports as _;
    let history = core.log().entries().to_vec();
    let mut ports = core.ports();
    let record = rutent_core_orch::intake::held_record(
        &history,
        &mut |c| ports.kept(c),
        &linked.route.decision_record,
    )
    .expect("the linked route's decision record");
    record.request.amount.amount().as_str().to_owned()
}

/// End to end through the customer's call (#635): an order whose part went stuck after its middle segment, the ramp's,
/// its value resting in the node's holding account. The customer, the original order's requester, calls
/// `accept_linked` in its open session; the operator's decider hands the part on to the linked order (`decide_stuck`,
/// `HandOn`) and another desk moves it (`move_stuck`); Core's ticks hand the value on and run the linked order to
/// complete. Its route was chosen for exactly the value resting there, and both orders' records point at each other.
// verifies: REQ-ORD-43, REQ-AUZ-4
#[test]
fn customers_accept_linked_call_hands_a_stuck_part_on_and_the_linked_order_completes() {
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked_call(&kit::customer(), &linked_call(&stuck))
        .expect("the customer's call accepts the linked order");
    assert_eq!(
        linked_amount(&mut stuck.core, &linked),
        AMOUNT,
        "the linked order's input is the stuck value, Core's"
    );
    assert!(
        stuck.core.followed(&linked.order).is_none(),
        "the call starts nothing"
    );
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    assert_eq!(decision.outcome, Answer::Permit {}, "{decision:?}");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    let moved = stuck
        .core
        .move_stuck_in_core(&stuck.order, &carries_out, &bob)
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
    stuck.core.tick();
    stuck.core.tick();
    let state = stuck
        .core
        .followed(&linked.order)
        .expect("the linked order runs")
        .state;
    assert_eq!(
        state,
        rutent_contracts::state_machine::OrderState::Complete,
        "the linked order completes"
    );
    let inputs = stuck.core.inputs();
    assert!(inputs.iter().any(|i| i.subject.order.as_str() == stuck.order.as_str()
        && matches!(&i.observed, rutent_contracts::state_machine::Observed::HandedOn { linked_order, .. }
            if linked_order.as_str() == linked.order.as_str())), "the original points at the linked order");
    assert!(inputs.iter().any(|i| i.subject.order.as_str() == linked.order.as_str()
        && matches!(&i.observed, rutent_contracts::state_machine::Observed::RouteChosen { handed_on_from: Some(from), .. }
            if from.as_str() == stuck.order.as_str())), "the linked order points at the original");
    // The original order is told handed on, naming its linked order, so a customer whose answer was lost finds the
    // order its value went to after the hand-on (the review of #641, L1).
    let original = stuck
        .core
        .followed(&stuck.order)
        .expect("the original order is followed")
        .state;
    let told =
        rutent_core_orch::intake::standing(&stuck.order, original, stuck.core.log().entries());
    assert!(
        matches!(&told, Some(rutent_contracts::intake::Status::HandedOn { linked_orders })
            if linked_orders == &vec![linked.order.clone()]),
        "the original order's status names its linked order: {told:?}"
    );
    assert_eq!(
        stuck
            .core
            .verified_whats()
            .iter()
            .filter(
                |w| matches!(w, What::HoldingWithdrawal { order, .. } if *order == linked.order)
            )
            .count(),
        1,
        "handed on once"
    );
}

/// One hand-on per stuck part (#635): a second call for the same stuck part opens no second linked order. It is told
/// the one the part has, and the log holds one; so it is after Core reopens.
// verifies: REQ-ORD-43, NFR-6
#[test]
fn second_accept_linked_call_for_the_same_stuck_part_opens_no_second_linked_order() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let call = linked_call(&stuck);
    let first = stuck
        .core
        .accept_linked_call(&kit::customer(), &call)
        .expect("the first call accepts");
    let before = stuck.core.log().entries().len();
    let again = stuck.core.accept_linked_call(&kit::customer(), &call);
    assert_eq!(
        again.err(),
        Some(
            rutent_scenarios::assembly::linked::LinkedCallError::AlreadyLinked {
                order: first.order.clone()
            }
        ),
        "the same call again is told the part's linked order"
    );
    let mut other = call.clone();
    other.floor = PositiveAmount::new("2").expect("a floor");
    assert_eq!(
        stuck
            .core
            .accept_linked_call(&kit::customer(), &other)
            .err(),
        Some(
            rutent_scenarios::assembly::linked::LinkedCallError::AlreadyLinked {
                order: first.order.clone()
            }
        ),
        "another body for the part too"
    );
    assert_eq!(stuck.core.log().entries().len(), before, "nothing recorded");
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        stuck.core.accept_linked_call(&kit::customer(), &call).err(),
        Some(
            rutent_scenarios::assembly::linked::LinkedCallError::AlreadyLinked {
                order: first.order.clone()
            }
        ),
        "after a reopen, the log still holds the part's one linked order"
    );
    assert_eq!(linked_acceptances(&stuck.core), vec![first.order]);
}

/// The caller is the one authentication established, held to the original order's requester (#635): a call naming the
/// right order, made by another customer, in a session of its own, is refused with nothing recorded.
// verifies: REQ-AUZ-1, REQ-ORD-43
#[test]
fn accept_linked_call_from_another_customer_is_refused() {
    let mut stuck = stuck_at_the_public_node();
    let other = Actor {
        party: id("customer-two"),
        acts: id("carol"),
        role: Role::Customer,
        kind: ActorKind::Person,
    };
    stuck.core.registers().list(&other);
    let before = stuck.core.log().entries().len();
    for caller in [
        other.clone(),
        Actor {
            role: Role::Operator,
            ..kit::customer()
        },
    ] {
        assert_eq!(
            stuck
                .core
                .accept_linked_call(&caller, &linked_call(&stuck))
                .err(),
            Some(rutent_scenarios::assembly::linked::LinkedCallError::NotTheRequester),
            "{caller:?}"
        );
    }
    assert_eq!(stuck.core.log().entries().len(), before, "nothing recorded");
    assert!(linked_acceptances(&stuck.core).is_empty());

    // Once the part has its linked order, another caller is refused as before: told neither the linked order nor that
    // the original exists, and nothing recorded (the review of #641, L3).
    let linked = stuck
        .core
        .accept_linked_call(&kit::customer(), &linked_call(&stuck))
        .expect("the requester's call accepts");
    let after = stuck.core.log().entries().len();
    let mut unknown = linked_call(&stuck);
    unknown.from = id("ord-nobody-filed");
    for (caller, call) in [
        (other.clone(), linked_call(&stuck)),
        (other, unknown),
        (
            Actor {
                role: Role::Operator,
                ..kit::customer()
            },
            linked_call(&stuck),
        ),
    ] {
        assert_eq!(
            stuck.core.accept_linked_call(&caller, &call).err(),
            Some(rutent_scenarios::assembly::linked::LinkedCallError::NotTheRequester),
            "{caller:?}"
        );
    }
    assert_eq!(stuck.core.log().entries().len(), after, "nothing recorded");
    assert_eq!(linked_acceptances(&stuck.core), vec![linked.order]);
}

/// What the call is refused for, each with nothing recorded (#635): a session never opened; a holder that isn't the
/// account where the part's value rests; a route that doesn't start where it rests, or ends elsewhere than the
/// original order's end; and an order with no stuck part.
// verifies: REQ-ORD-43, REQ-ORD-32
#[test]
fn accept_linked_call_is_refused_off_a_stuck_part_at_its_holder() {
    use rutent_scenarios::assembly::linked::LinkedCallError;
    let mut stuck = stuck_at_the_public_node();
    let before = stuck.core.log().entries().len();
    let mut closed = linked_call(&stuck);
    closed.session = id("session-never-opened");
    let mut elsewhere = linked_call(&stuck);
    elsewhere.holder = id(OUT_B);
    let mut ramp = linked_call(&stuck);
    ramp.holder = id(RAMP_B);
    let mut start = linked_call(&stuck);
    start.start = serde_json::from_value(inner("sim-chain-c", "USDC")).expect("an endpoint");
    let mut end = linked_call(&stuck);
    end.to = serde_json::from_value(outer("sim-chain-a", "USDC")).expect("an endpoint");
    for (call, why) in [
        (closed, LinkedCallError::SessionNotOpen),
        (elsewhere, LinkedCallError::NotStuckThere),
        (ramp, LinkedCallError::NotStuckThere),
        (start, LinkedCallError::NotFromWhereItRests),
        (end, LinkedCallError::ElsewhereThanItsEnd),
    ] {
        assert_eq!(
            stuck.core.accept_linked_call(&kit::customer(), &call).err(),
            Some(why.clone()),
            "{why:?}"
        );
    }
    assert_eq!(stuck.core.log().entries().len(), before, "nothing recorded");

    // An order whose value passed through the node and completed has no stuck part.
    let (mut core, session) = core_with("AC-6", &[CHAIN_IN, RAMP_B, OUT_B]);
    core.registers().accounts.insert(
        ADDRESS.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    let wallet = core
        .install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    let asked = request(
        "req-through",
        &session,
        AMOUNT,
        CHAIN_IN,
        outer("sim-chain-a", "USDC"),
        outer("sim-chain-e", "USDC"),
        OUT_B,
        ADDRESS,
        "lowest_total_cost",
    );
    let order = accepted(&mut core, asked);
    core.ran_on_tick(&order).expect("the order runs");
    let mut call = linked_call(&stuck);
    call.from = order;
    call.holder = id(&wallet.provider);
    call.session = session;
    assert_eq!(
        core.accept_linked_call(&kit::customer(), &call).err(),
        Some(LinkedCallError::NotStuckThere)
    );
}

/// Core reopens between the customer's acceptance and the hand-on (#635): the linked route and the acceptance are
/// rebuilt from the log, the operator's hand-on carries out on them once, and the linked order completes.
// verifies: NFR-6, REQ-ORD-43
#[test]
fn accept_linked_call_then_a_reopen_then_the_hand_on_carries_out_once() {
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let wallet = stuck.wallet.clone();
    let linked = stuck
        .core
        .accept_linked_call(&kit::customer(), &linked_call(&stuck))
        .expect("accepted");
    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let decided = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &decided);
    stuck.core.tick();
    assert_eq!(
        stuck
            .core
            .followed(&linked.order)
            .expect("the linked order runs")
            .state,
        rutent_contracts::state_machine::OrderState::Complete,
        "the linked order completes"
    );
    assert_eq!(linked_acceptances(&stuck.core), vec![linked.order]);
}

/// How many linked routes Core's own register holds, as the mover reads it.
fn linked_routes_held(core: &mut Core) -> usize {
    use rutent_core_orch::schedule::Ports as _;
    let mut held = None;
    core.ports()
        .with_linked(&mut |linked| held = Some(linked.len()));
    held.expect("the register is lent")
}

/// Policy refuses the linked order's authorisation (the review of #641, M1): the customer is told `not_authorised` and
/// Core records nothing of the linked order (no route, inputs, quote or acceptance; policy's own refusal alone), so
/// its register holds no linked route, and a reopened Core rebuilds none. Asked again once policy permits, the call
/// links the part exactly once.
// verifies: REQ-ORD-34, REQ-ORD-43, NFR-6
#[test]
fn accept_linked_call_policy_refuses_records_nothing_and_an_authorised_retry_links_once() {
    use rutent_contracts::core_internal::{Outcome, RefusalClass};
    use rutent_scenarios::assembly::linked::{LinkedCallError, LinkedError};
    let names = [CHAIN_IN, RAMP_B, OUT_B];
    let scenario = || Scenario::new("execution", "AC-6", given(&names));
    let mut stuck = stuck_at_the_public_node();
    let call = linked_call(&stuck);
    let before = stuck.core.log().entries().len();
    stuck.core.refuse(Some(RefusalClass::NotPermitted));
    assert_eq!(
        stuck.core.accept_linked_call(&kit::customer(), &call).err(),
        Some(LinkedCallError::Linked(LinkedError::NotAuthorised)),
        "policy refuses the authorisation"
    );
    stuck.core.refuse(None);
    let recorded = stuck.core.log().entries()[before..].to_vec();
    assert!(
        recorded.iter().all(|(_, e)| matches!(e,
            Entry::Verified(v) if matches!(v.what, What::Authorise { .. })
                && !matches!(v.outcome, Outcome::Permitted {}))),
        "policy's refusal alone is recorded: {recorded:?}"
    );
    assert!(linked_acceptances(&stuck.core).is_empty(), "no acceptance");
    assert_eq!(linked_routes_held(&mut stuck.core), 0, "no linked route");

    stuck.core = scenario().reopen(stuck.core, 1, &mut Reference);
    assert_eq!(
        linked_routes_held(&mut stuck.core),
        0,
        "a reopened Core rebuilds no linked route from the refused call"
    );

    let linked = stuck
        .core
        .accept_linked_call(&kit::customer(), &call)
        .expect("asked again, policy permitting, the call links the part");
    assert_eq!(
        stuck.core.accept_linked_call(&kit::customer(), &call).err(),
        Some(LinkedCallError::AlreadyLinked {
            order: linked.order.clone()
        }),
        "and once only"
    );
    assert_eq!(linked_acceptances(&stuck.core), vec![linked.order.clone()]);
    assert_eq!(linked_routes_held(&mut stuck.core), 1);
}

/// The authorisation `order` moves under, from the log.
fn authorisation_of(core: &Core, order: &Id) -> rutent_contracts::core_internal::Authorisation {
    core.verified_whats()
        .into_iter()
        .find_map(|w| match w {
            What::Authorise { authorisation, .. } if &authorisation.order == order => {
                Some(authorisation)
            }
            _ => None,
        })
        .expect("the order's authorisation")
}

/// How many `move_value` effects the log holds for `order`.
fn moves_for(core: &Core, order: &Id) -> usize {
    core.verified_whats()
        .iter()
        .filter(|w| {
            matches!(w, What::Effect { action: rutent_contracts::core_internal::Action::MoveValue { order: o, .. }, .. } if o == order)
        })
        .count()
}

/// A linked order, whose value was handed on from a stuck order, is confirmed against the destination its authorisation
/// names (the handed-on order's own: a linked order delivers to the same destination) before its last segment moves
/// value (`REQ-ORD-24`, `REQ-ORD-43`): the owner of that account changed while the order was stuck, so its last segment is
/// held; the owner back again, it goes on.
// verifies: REQ-ORD-24, REQ-ORD-43
#[test]
fn a_linked_orders_last_segment_is_held_when_its_destinations_owner_changed() {
    use rutent_contracts::core_internal::DestinationOutcome;
    let mut stuck = stuck_before_the_second_ramp();
    // The key kept for commitments to an owner has been asked for by now for the stuck order's own customer acceptance,
    // which legitimately commits: everything after this is the linked order's, and none of it may read the key.
    let macs_before = stuck.core.owner_macs_made();
    let wallet = stuck.wallet.clone();
    let asked = linked_on_the_second_ramp(&stuck);
    let linked = stuck
        .core
        .accept_linked(&asked)
        .expect("the linked order is accepted");
    let (bob, decision) = operator_decides(&mut stuck, &linked, &wallet.provider);
    let decision = decision.expect("asked");
    let carries_out = Decided {
        request: decision.request.clone(),
        decision: decision.decision.clone(),
    };
    handed_on_once(&mut stuck, &linked, &bob, &carries_out);
    // The linked order's authorisation names the handed-on order's destination.
    assert_eq!(
        authorisation_of(&stuck.core, &linked.order).destination,
        authorisation_of(&stuck.core, &stuck.order).destination,
        "a linked order delivers to the destination of the order it was handed on from"
    );
    let owner = kit::customer().party.as_str().to_owned();
    stuck
        .core
        .registers()
        .accounts
        .insert(ADDRESS.to_owned(), "someone-else".to_owned());
    for _ in 0..4 {
        stuck.core.tick();
    }
    let held = moves_for(&stuck.core, &linked.order);
    assert!(
        stuck.core.verified_whats().iter().any(|w| matches!(w, What::DestinationCheck { order, outcome: DestinationOutcome::OwnerChanged, .. } if order == &linked.order)),
        "the owner that changed was found for the linked order"
    );
    stuck
        .core
        .registers()
        .accounts
        .insert(ADDRESS.to_owned(), owner);
    for _ in 0..4 {
        stuck.core.tick();
    }
    assert!(
        moves_for(&stuck.core, &linked.order) > held,
        "the owner back, the last segment goes on"
    );
    // A linked order's owner is read from the log, not committed to: no check of it carries a commitment, and the key kept
    // for commitments was not read for it (`REQ-ORD-24`, `REQ-ORD-43`).
    let checks: Vec<_> = stuck
        .core
        .verified_whats()
        .into_iter()
        .filter_map(|w| match w {
            What::DestinationCheck {
                order,
                accepted_owner,
                segment,
                ..
            } if order == linked.order => Some((accepted_owner, segment)),
            _ => None,
        })
        .collect();
    assert!(checks.iter().any(|(_, segment)| segment.is_some()));
    assert!(
        checks.iter().all(|(committed, _)| committed.is_none()),
        "no commitment on any check of a linked order: {checks:?}"
    );
    assert_eq!(
        stuck.core.owner_macs_made(),
        macs_before,
        "the key was not read for the linked order"
    );
}
