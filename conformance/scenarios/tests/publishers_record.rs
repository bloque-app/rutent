//! The publishers' signed record of the segments inside their private nodes, read by the assembled Core's books
//! (`T-024-14`, `REQ-ORD-41`, `REQ-ORD-3`, `AC-35`, `DEC-24`): each simulated provider that serves inside a private
//! node states, as its publisher's word, the segments it ran there (`Simulated`'s answer to `inner_segments_query`), and
//! Core asks it through the platform and its `Books` read that statement, held to its maker's advertisement and its signature, where the kit's
//! books used to be rebuilt by hand. Over `T-024-04`'s providers that join one another's node.
//!
//! A route across two private nodes can't be run on the platform: the router joins two segments only where one ends at
//! the endpoint the next starts from, and a reserve enters a private node from an outer node while a ramp, the only
//! segment that leaves one for a public node, ends at an inner one. Where two nodes are replayed together here, they
//! are two reserves' nodes, each run by an order of its own, and the replay is `CMP-EVIDENCE`'s over what the
//! assembly's books read of both.

mod execution_support;

use execution_support::*;
use rutent_conformance::sim::{Behaviour, Spec};
use rutent_contracts::core_internal::{ReplayFound, What};
use rutent_contracts::provider_role::Standing;
use rutent_contracts::router_api::Id;
use rutent_core_orch::intake::OrderRequest;
use rutent_core_orch::segments::{Accounted, Ran, SegmentOutcome};
use rutent_evidence::replay::{
    Mismatch, NodeRecord, PublicExit, RecordedSegment, Replay, RouteEnd, Stated, replay_route,
};
use rutent_evidence::{MovementId, PublicNetwork, Status};
use rutent_scenarios::assembly::Core;
use rutent_scenarios::kit::AMOUNT;
use rutent_scenarios::on_tick::OnTick;

const IN: &str = "sim-join-in";
const EXCHANGE: &str = "sim-join-exchange";
const QUICK: &str = "sim-join-ramp-quick";
const OUT: &str = "sim-join-out";
const NODE: &str = "sim-join-ledger";
const CHAIN: &str = "sim-join-chain";
const RESERVE: &str = "sim-reserve-b";
const OTHER_RESERVE: &str = "sim-reserve-a";

/// What the ramp keeps of the amount it moves.
const RAMP_FEE: u128 = 5_000;

fn across(name: &str, session: &Id) -> OrderRequest {
    request(
        name,
        session,
        AMOUNT,
        IN,
        outer("sim-join-in-bank", "COP"),
        outer("sim-join-out-bank", "USD"),
        OUT,
        OTHER,
        "lowest_total_cost",
    )
}

fn accounted(ran: &[Ran]) -> &[Accounted] {
    let [Ran::Segments(segments)] = ran else {
        panic!("one part ran its segments: {ran:?}");
    };
    segments
}

/// The transaction a segment ran under.
fn transaction(segment: &Accounted) -> Id {
    segment
        .transaction
        .clone()
        .expect("a transaction was assigned")
}

/// What a settled segment gave out.
fn gave(segment: &Accounted) -> &str {
    let SegmentOutcome::Settled { amount_out, .. } = &segment.outcome else {
        panic!("the segment settled: {segment:?}");
    };
    amount_out.as_str()
}

fn core_over(providers: &[&str]) -> (Core, Id) {
    core_with("AC-35", providers)
}

/// The order across the joined providers, run: its core, the order, and its four segments.
fn joined(core: &mut Core, session: &Id) -> (Id, Vec<Accounted>) {
    let (order, ran) = run(core, across("req-join", session));
    let segments = accounted(&ran).to_vec();
    assert_eq!(segments.len(), 4, "{segments:?}");
    assert!(
        segments
            .iter()
            .all(|s| matches!(s.outcome, SegmentOutcome::Settled { .. })),
        "{segments:?}"
    );
    (order, segments)
}

fn recorded(
    asset_in: &str,
    amount_in: &str,
    asset_out: &str,
    amount_out: &str,
    fee: &str,
) -> RecordedSegment {
    RecordedSegment {
        asset_in: asset_in.to_owned(),
        amount_in: amount_in.to_owned(),
        asset_out: asset_out.to_owned(),
        amount_out: amount_out.to_owned(),
        fee: fee.to_owned(),
    }
}

/// What the order's replays found, with the segment each was for.
fn replays(core: &Core, order: &Id) -> Vec<(Id, Vec<Id>, ReplayFound)> {
    entries(core)
        .into_iter()
        .filter_map(|v| match v.what {
            What::Replay {
                order: o,
                segment,
                nodes,
                found,
                ..
            } if &o == order => Some((segment, nodes, found)),
            _ => None,
        })
        .collect()
}

// verifies: REQ-ORD-41
#[test]
fn publishers_emitted_record_is_read_by_the_assemblys_books() {
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    let reserve = within_run(&mut core, &session, "req-reserve", RESERVE);
    let (order, segments) = joined(&mut core, &session);
    let (tx_in, tx_exchange, tx_ramp) = (
        transaction(&segments[0]),
        transaction(&segments[1]),
        transaction(&segments[2]),
    );
    let moved = gave(&segments[2]);
    assert_eq!(moved, (1_000_000 - RAMP_FEE).to_string());

    // Each provider that served in the node states its own record of it, for its publisher, as it signed it.
    let mut records = published(&mut core, NODE);
    // Core asks the providers in name order, so the records come in that order: the route's order here.
    records.sort_by_key(|r| [IN, EXCHANGE, QUICK].iter().position(|p| *p == r.maker));
    assert_eq!(
        records.iter().map(|r| r.maker.as_str()).collect::<Vec<_>>(),
        [IN, EXCHANGE, QUICK],
        "one record for each provider that served in the node, and none of another node's"
    );
    for record in &records {
        assert_eq!(record.statement.node, NODE);
        assert_eq!(record.statement.publisher, "sim-join-publisher");
        assert_eq!(record.statement.standing, Standing::PublishersWord);
        assert_eq!(record.statement.segments.len(), 1);
    }
    let seen = |i: usize| {
        let s = &records[i].statement.segments[0];
        (
            s.transaction.as_str(),
            s.asset_in.as_str(),
            s.amount_in.as_str(),
            s.asset_out.as_str(),
            s.amount_out.as_str(),
            s.fee.as_str(),
        )
    };
    assert_eq!(
        seen(0),
        (tx_in.as_str(), "COP", AMOUNT, "COP", AMOUNT, "0"),
        "the withdrawal into the node"
    );
    assert_eq!(
        seen(1),
        (tx_exchange.as_str(), "COP", AMOUNT, "USD", AMOUNT, "0"),
        "the conversion inside it"
    );
    assert_eq!(
        seen(2),
        (tx_ramp.as_str(), "USD", AMOUNT, "USD", moved, "5000"),
        "the transfer out of it: what it took in, what it gave out, and what it kept"
    );
    // The other reserve's node holds its own record, of its own publisher, and the joined node's books don't read it.
    let other = published(&mut core, "sim-reserve-b-ledger");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].maker, RESERVE);
    assert_eq!(other[0].statement.publisher, "sim-reserve-b-publisher");
    assert_eq!(
        other[0].statement.segments.len(),
        2,
        "its withdrawal and its deposit"
    );
    assert!(
        other[0]
            .statement
            .segments
            .iter()
            .zip(&reserve)
            .all(|(s, t)| s.transaction == transaction(t).as_str())
    );

    // The books read those statements, for the transactions asked, in the order asked.
    let all = [tx_in.clone(), tx_exchange.clone(), tx_ramp.clone()];
    assert_eq!(
        core.books_for(NODE, &all),
        Some(vec![
            recorded("COP", AMOUNT, "COP", AMOUNT, "0"),
            recorded("COP", AMOUNT, "USD", AMOUNT, "0"),
            recorded("USD", AMOUNT, "USD", moved, "5000"),
        ])
    );
    assert_eq!(
        core.books_for(NODE, std::slice::from_ref(&tx_exchange)),
        Some(vec![recorded("COP", AMOUNT, "USD", AMOUNT, "0")]),
        "a transaction that was asked for, and no other"
    );
    assert_eq!(
        core.books_for(NODE, &[transaction(&segments[3])]),
        None,
        "the deposit ran at a public node: no node's book holds it"
    );
    assert_eq!(
        core.books_for(NODE, &reserve.iter().map(transaction).collect::<Vec<_>>()),
        None,
        "the other reserve's segments are in no book of this node"
    );
    assert_eq!(core.books_for("sim-reserve-b-ledger", &all), None);

    // And the replay of what they read agrees with the public movement out, and with nothing more.
    assert_eq!(
        state(&mut core, &order),
        rutent_contracts::state_machine::OrderState::Complete
    );
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, segments[2].segment);
    assert_eq!(found[0].2, ReplayFound::ConsistentWithTheExit {});
    let movement = core
        .world()
        .network(CHAIN)
        .expect("the public node's network")
        .status(
            &MovementId::new(rutent_conformance::sim::movement_id(tx_ramp.as_str(), 0))
                .expect("an id"),
        );
    let Status::Final(movement) = movement else {
        panic!("the movement out is final: {movement:?}");
    };
    assert_eq!(
        movement.amount, moved,
        "the record and the exit are one figure"
    );
}

/// The order `within` the reserve `reserve`, bank to bank, run: its two segments.
fn within_run(core: &mut Core, session: &Id, name: &str, reserve: &str) -> Vec<Accounted> {
    let (_, ran) = run(core, within(name, session, AMOUNT, reserve, OTHER));
    let segments = accounted(&ran).to_vec();
    assert_eq!(
        segments.len(),
        2,
        "a withdrawal and a deposit: {segments:?}"
    );
    segments
}

/// The nodes' records as the books give them, and the exit the second one's last segment made: what `CMP-EVIDENCE`
/// replays, with the network.
fn replayed(
    core: &mut Core,
    first: (&str, &[Accounted]),
    second: (&str, &[Accounted]),
    network: &str,
) -> Replay {
    let node = |core: &Core, (reserve, segments): (&str, &[Accounted])| NodeRecord {
        node: format!("{reserve}-ledger"),
        segments: core
            .books_for(
                &format!("{reserve}-ledger"),
                &segments.iter().map(transaction).collect::<Vec<_>>(),
            )
            .expect("the books hold the node's segments"),
    };
    let nodes = [node(core, first), node(core, second)];
    let exit = transaction(&second.1[1]);
    let net = core.world().network(network).expect("a network").clone();
    let Status::Final(movement) = net.status(
        &MovementId::new(rutent_conformance::sim::movement_id(exit.as_str(), 0)).expect("an id"),
    ) else {
        panic!("the exit is on the network, final");
    };
    replay_route(
        &nodes,
        &RouteEnd::Public(PublicExit {
            movement: MovementId::new(rutent_conformance::sim::movement_id(exit.as_str(), 0))
                .expect("an id"),
            network: network.to_owned(),
            destination: movement.destination,
            stated: Stated {
                asset: "COP".to_owned(),
                amount: gave(&second.1[1]).to_owned(),
            },
        }),
        &net,
    )
}

//
// The platform's part runs one node: a route across two can't run on the platform (the module's doc). The second node's
// part is the replay of two reserves' nodes over what the assembly's books read of both.
// verifies: REQ-ORD-41, DEC-24
#[test]
fn mismatching_record_is_replayed_and_recorded_at_the_second_of_two_private_nodes() {
    // On the platform, a record that says what the segment didn't do still reaches Core's replay, which records it
    // against the node.
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.world().script_for(
        QUICK,
        "transfer",
        Behaviour::misrecording(&(1_000_000 - RAMP_FEE - 1).to_string()),
    );
    let (order, segments) = joined(&mut core, &session);
    let moved = gave(&segments[2]).to_owned();
    assert_eq!(moved, (1_000_000 - RAMP_FEE).to_string());
    let record = published(&mut core, NODE)
        .into_iter()
        .find(|r| r.maker == QUICK)
        .expect("the ramp's record");
    assert_eq!(
        record.statement.segments[0].amount_out,
        (1_000_000 - RAMP_FEE - 1).to_string(),
        "its publisher recorded one less than the ramp gave out"
    );
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1, "{found:?}");
    let ReplayFound::Mismatch { mismatches } = &found[0].2 else {
        panic!("the mismatch is recorded: {:?}", found[0].2);
    };
    assert!(!mismatches.is_empty());
    assert!(
        mismatches.iter().all(|m| m.node.as_str() == NODE),
        "recorded against the node: {mismatches:?}"
    );

    // Across two nodes of two publishers, a record that agrees at the first and not at the second is recorded
    // against the second.
    let (mut core, session) = core_over(&[RESERVE, OTHER_RESERVE]);
    let a = within_run(&mut core, &session, "req-a", OTHER_RESERVE);
    let b = within_run(&mut core, &session, "req-b", RESERVE);
    let network = Spec::of(rutent_conformance::sim::Role::Reserve, RESERVE).bank();
    let (first, second) = ((OTHER_RESERVE, a.as_slice()), (RESERVE, b.as_slice()));
    let consistent = replayed(&mut core, first, second, &network);
    let Replay::Consistent(consistent) = consistent else {
        panic!("both nodes' records agree with the exit: {consistent:?}");
    };
    assert_eq!((consistent.nodes, consistent.amount.as_str()), (2, AMOUNT));

    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour::misrecording(&(1_000_000 - 1).to_string()),
    );
    let b = within_run(&mut core, &session, "req-c", RESERVE);
    let second = (RESERVE, b.as_slice());
    let Replay::Mismatch(found) = replayed(&mut core, first, second, &network) else {
        panic!("the second node's record doesn't agree with its exit");
    };
    let first_node = format!("{OTHER_RESERVE}-ledger");
    let second_node = format!("{RESERVE}-ledger");
    assert!(
        found.contains(&Mismatch::FeeMismatch {
            node: second_node.clone(),
            at: 1
        }),
        "its deposit doesn't add up: {found:?}"
    );
    assert!(
        found
            .iter()
            .any(|m| matches!(m, Mismatch::StatedOutcome { .. })),
        "{found:?}"
    );
    assert!(
        found.iter().any(|m| matches!(m, Mismatch::PublicExit(_))),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|m| matches!(
            m,
            Mismatch::FeeMismatch { node, .. } | Mismatch::BrokenChain { node, .. } if *node == first_node
        )),
        "nothing is recorded against the first: {found:?}"
    );
}

// verifies: REQ-ORD-3, AC-35
#[test]
fn record_of_a_route_ending_inside_the_node_is_labelled_the_publishers_word() {
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    let (order, segments) = joined(&mut core, &session);
    let (tx_in, tx_exchange) = (transaction(&segments[0]), transaction(&segments[1]));

    // The withdrawal and the conversion end inside the node: its publisher's record of them is labelled as its word,
    // and no replay was recorded for either. Only the transfer out of the node was replayed.
    let records = published(&mut core, NODE);
    assert_eq!(records.len(), 3);
    assert!(
        records
            .iter()
            .all(|r| r.statement.standing == Standing::PublishersWord)
    );
    let inside = [tx_in.clone(), tx_exchange.clone()];
    let held: Vec<RecordedSegment> = core.books_for(NODE, &inside).expect("recorded");
    assert_eq!(
        held,
        [
            recorded("COP", AMOUNT, "COP", AMOUNT, "0"),
            recorded("COP", AMOUNT, "USD", AMOUNT, "0"),
        ]
    );
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, segments[2].segment, "the transfer's alone");
    assert!(
        found
            .iter()
            .all(|(s, ..)| { *s != segments[0].segment && *s != segments[1].segment })
    );

    // The same record, where the route ends inside the node, is replayed against no exit: the publisher's word.
    let net = core.world().network(CHAIN).expect("a network").clone();
    let replay = replay_route(
        &[NodeRecord {
            node: NODE.to_owned(),
            segments: held,
        }],
        &RouteEnd::InsideNode,
        &net,
    );
    assert_eq!(replay, Replay::PublishersWord);
}

/// Closing asks the node's publisher for its record, in the operator's name through the platform, and reads what the
/// provider answered: no test asks, no tick is needed, and the assembly names no node and no provider (`REQ-ORD-41`,
/// `T-020-58`). Core chooses them from the route it runs: the node the segments pass and the providers its publisher
/// declares it for, and no other node, such as the other reserve's.
// verifies: REQ-ORD-41
#[test]
fn private_node_record_is_asked_of_its_publisher_and_read_by_closing() {
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    assert!(
        core.publishers_asked().is_empty(),
        "nothing asked before an order runs"
    );
    let (order, segments) = joined(&mut core, &session);
    // Asked while the order ran, from closing: no tick ran and no test asked.
    let asked = core.publishers_asked();
    assert!(
        !asked.is_empty(),
        "closing asked the publisher for its record"
    );
    // The nodes and providers are Core's: the one node the route passes, and the providers that serve in it.
    for (provider, node, _) in &asked {
        assert_eq!(node, NODE, "{provider} asked for another node's record");
        assert!(
            [IN, EXCHANGE, QUICK].contains(&provider.as_str()),
            "{provider}"
        );
    }
    for provider in [IN, EXCHANGE, QUICK] {
        assert!(
            asked.iter().any(|(p, ..)| p == provider),
            "{provider} serves in the node and was asked"
        );
    }
    // Each question under a transaction of its own, none a segment's.
    let mut own: Vec<&str> = asked.iter().map(|(.., t)| t.as_str()).collect();
    let questions = own.len();
    own.sort_unstable();
    own.dedup();
    assert_eq!(own.len(), questions, "a transaction for each question");
    for segment in &segments {
        let tx = transaction(segment);
        assert!(
            !own.contains(&tx.as_str()),
            "a question under a segment's transaction"
        );
    }
    // What closing read is what the providers answered: the books hold their records, and the replay found them
    // consistent with the exit.
    let asked_for: Vec<Id> = segments[..3].iter().map(transaction).collect();
    assert_eq!(core.books_for(NODE, &asked_for).map(|b| b.len()), Some(3));
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].2, ReplayFound::ConsistentWithTheExit {});
    // The order has settled, so no tick reads for it: its record was kept when it settled (`T-020-58`, M1).
    let before = core.publishers_asked().len();
    core.tick();
    assert_eq!(
        core.publishers_asked().len(),
        before,
        "a settled order is read by no tick"
    );
}

/// A provider of the node's publisher that declares no private node is never asked for the node's record: Core asks the
/// providers that declare the node alone (`REQ-ORD-41`, `T-020-58`).
// verifies: REQ-ORD-41
#[test]
fn a_provider_of_the_publisher_that_declares_no_node_is_never_asked_for_its_record() {
    const CLERK: &str = "sim-join-cashier";
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, CLERK]);
    let (_, segments) = joined(&mut core, &session);
    let asked = core.publishers_asked();
    assert!(!asked.is_empty());
    assert!(
        asked.iter().all(|(provider, ..)| provider != CLERK),
        "{CLERK} declares no node and was asked: {asked:?}"
    );
    for provider in [IN, EXCHANGE, QUICK] {
        assert!(asked.iter().any(|(p, ..)| p == provider), "{provider}");
    }
    let books: Vec<Id> = segments[..3].iter().map(transaction).collect();
    assert!(core.books_for(NODE, &books).is_some());
}

/// The read is the operator's, decided by policy (`read_node_record`) and recorded as an effect before the question is
/// put, for each provider of the node and under a fresh transaction each (`REQ-AUZ-1`, `REQ-ORD-41`, `T-020-58`).
/// Where policy denies it, nothing is asked, no effect is recorded, and the node's books say nothing: the replay records
/// that no record was had, and the order is not stopped by it.
// verifies: REQ-AUZ-1, REQ-ORD-41
#[test]
fn private_node_record_is_not_read_where_policy_denies_it() {
    use rutent_contracts::core_internal::Action;
    let read_effects = |core: &Core| {
        entries(core)
            .into_iter()
            .filter(|v| {
                matches!(
                    &v.what,
                    What::Effect {
                        action: Action::ReadNodeRecord { .. },
                        ..
                    }
                )
            })
            .count()
    };
    // The control: with the permission, each read is an effect, one for each question put.
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    let (_, segments) = joined(&mut core, &session);
    assert!(read_effects(&core) > 0);
    assert!(
        core.publishers_asked().len() >= read_effects(&core),
        "every effect is followed by a question"
    );
    let asked: Vec<Id> = segments[..3].iter().map(transaction).collect();
    assert!(core.books_for(NODE, &asked).is_some());

    // Denied: the operator doesn't hold the permission.
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.registers()
        .permissions
        .retain(|(_, p)| *p != rutent_core_authz::roles::Permission::ReadNodeRecord);
    let (order, segments) = joined(&mut core, &session);
    assert!(core.publishers_asked().is_empty(), "nothing was asked");
    assert_eq!(read_effects(&core), 0, "no read was taken as an effect");
    let asked: Vec<Id> = segments[..3].iter().map(transaction).collect();
    assert_eq!(core.books_for(NODE, &asked), None);
    let found = replays(&core, &order);
    assert!(
        found.len() == 1 && matches!(found[0].2, ReplayFound::NothingRecorded { .. }),
        "{found:?}"
    );
}

/// An order across the joined providers whose conversion is left unknown: its withdrawal settled, its conversion not,
/// so the order is still unsettled at the node. Its core, the order, and the segments that ran.
fn unsettled_at_the_node(core: &mut Core, session: &Id, name: &str) -> (Id, Vec<Accounted>) {
    use rutent_conformance::sim::{Act, Behaviour};
    core.world()
        .script_for(EXCHANGE, "conversion", Behaviour::act(Act::Unknown));
    let (order, ran) = run(core, across(name, session));
    (order, accounted(&ran).to_vec())
}

/// The read of the tick, `Job::PublishersRecords`: a read for an order still unsettled at the node, decided and recorded
/// as closing's is: each question it puts is named by a `read_node_record` effect recorded before it, under the same
/// transaction; and where policy denies the read the tick asks nothing, takes no record and records no effect
/// (`REQ-AUZ-1`, `REQ-ORD-41`, `T-020-58`).
// verifies: REQ-AUZ-1, REQ-ORD-41
#[test]
fn ticks_question_about_a_private_node_is_decided_and_recorded_and_a_denial_asks_nothing() {
    use rutent_contracts::core_internal::Action;
    let read_transactions = |core: &Core| -> Vec<String> {
        entries(core)
            .into_iter()
            .filter_map(|v| match v.what {
                What::Effect {
                    action: Action::ReadNodeRecord { transaction, .. },
                    ..
                } => Some(transaction.as_str().to_owned()),
                _ => None,
            })
            .collect()
    };
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    let (_, segments) = unsettled_at_the_node(&mut core, &session, "req-open");
    let (effects_before, asked_before) = (
        read_transactions(&core).len(),
        core.publishers_asked().len(),
    );
    // The job ran on the tick the order ran on, before the run: it is due again past its cadence.
    core.clock
        .advance(rutent_core_orch::schedule::Job::PublishersRecords.default_seconds());
    let round = core.tick();
    let effects = read_transactions(&core);
    let asked = core.publishers_asked();
    assert!(asked.len() > asked_before, "the tick asked");
    assert!(
        effects.len() > effects_before,
        "and each question was decided and recorded"
    );
    for (provider, node, transaction) in &asked[asked_before..] {
        assert!(
            effects.contains(transaction),
            "the tick's question to {provider} about {node} has no effect recorded under {transaction}"
        );
    }
    // The provider that ran the withdrawal states it; the one whose conversion is unknown has nothing to state.
    let published = round.published_in(NODE);
    assert_eq!(
        published
            .iter()
            .map(|r| r.maker.as_str())
            .collect::<Vec<_>>(),
        [IN]
    );
    assert_eq!(
        published[0]
            .statement
            .segments
            .iter()
            .map(|s| s.transaction.as_str())
            .collect::<Vec<_>>(),
        [transaction(&segments[0]).as_str()],
        "about the order's own segments alone"
    );

    // Denied: the tick asks nothing, whatever closing did.
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.registers()
        .permissions
        .retain(|(_, p)| *p != rutent_core_authz::roles::Permission::ReadNodeRecord);
    unsettled_at_the_node(&mut core, &session, "req-open");
    let round = core.tick();
    assert!(core.publishers_asked().is_empty(), "nothing was asked");
    assert!(read_transactions(&core).is_empty(), "no read was recorded");
    assert!(
        round.published_in(NODE).is_empty(),
        "and no record was taken"
    );
}

/// The tick's reads stay bounded: an order that has settled is read by no tick however many run, and an order still
/// unsettled at a node is asked of each of its providers once a tick, about its own segments, under its own name. The job's default is hourly
/// (`T-020-58`, the review's M1).
// verifies: REQ-ORD-41
#[test]
fn ticks_reads_stay_bounded_over_many_ticks() {
    use rutent_core_orch::schedule::Job;
    assert_eq!(Job::PublishersRecords.default_seconds(), 3600);
    // Settled: the log doesn't move however many ticks run, even at a cadence of every tick.
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    joined(&mut core, &session);
    core.set_cadence(Job::PublishersRecords, 0);
    core.tick();
    let (reads_before, asked_before) = (read_effects_of(&core), core.publishers_asked().len());
    for _ in 0..10 {
        core.tick();
    }
    assert_eq!(
        core.publishers_asked().len(),
        asked_before,
        "no question for a settled order"
    );
    assert_eq!(
        read_effects_of(&core),
        reads_before,
        "the log holds the reads closing took and no more"
    );

    // Two orders unsettled at the one node: each tick asks each of its three providers once for each order, about its
    // own segments and under its own name, and no more however many ticks run.
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    let (first, first_segments) = unsettled_at_the_node(&mut core, &session, "req-open-1");
    let (second, second_segments) = unsettled_at_the_node(&mut core, &session, "req-open-2");
    core.set_cadence(Job::PublishersRecords, 0);
    let mut per_tick = Vec::new();
    for _ in 0..5 {
        let (before, effects) = (core.publishers_asked().len(), read_effects_of(&core));
        core.tick();
        per_tick.push((
            core.publishers_asked().len() - before,
            read_effects_of(&core) - effects,
        ));
    }
    // The first tick asks each of its three providers for each order; the providers whose record it took, one for each order,
    // are asked no more (`T-020-67`), so each later tick asks the four that gave none.
    assert_eq!(per_tick[0], (6, 6), "{per_tick:?}");
    assert!(
        per_tick[1..]
            .iter()
            .all(|&(asked, effects)| asked == 4 && effects == 4),
        "{per_tick:?}"
    );
    // Each read names the order it is about, and asks about that order's own segments alone.
    let own = |order: &Id, segments: &[Accounted]| -> Vec<String> {
        let mut own: Vec<String> = segments[..2]
            .iter()
            .map(|s| transaction(s).as_str().to_owned())
            .collect();
        own.sort();
        let _ = order;
        own
    };
    let reads: Vec<(Id, Vec<String>)> = entries(&core)
        .into_iter()
        .filter_map(|v| match v.what {
            What::Effect {
                action:
                    rutent_contracts::core_internal::Action::ReadNodeRecord { order, about, .. },
                ..
            } => {
                let mut about: Vec<String> =
                    about.iter().map(|t| t.as_str().to_owned()).collect();
                about.sort();
                Some((order, about))
            }
            _ => None,
        })
        .collect();
    for (order, segments) in [(&first, &first_segments), (&second, &second_segments)] {
        let own = own(order, segments);
        let mine: Vec<_> = reads.iter().filter(|(o, _)| o == order).collect();
        assert!(!mine.is_empty(), "{order:?} was read");
        assert!(
            mine.iter()
                .all(|(_, about)| about.iter().all(|t| own.contains(t))),
            "a read names an order and asks about that order's segments alone"
        );
    }
}

/// How many `read_node_record` effects the log holds.
fn read_effects_of(core: &Core) -> usize {
    entries(core)
        .into_iter()
        .filter(|v| {
            matches!(
                &v.what,
                What::Effect {
                    action: rutent_contracts::core_internal::Action::ReadNodeRecord { .. },
                    ..
                }
            )
        })
        .count()
}

/// Two orders through one node each keep their own records: the question is about the segments of one order, so the
/// answer lists them alone, and each order's closing cites its own record (`REQ-ORD-41`, `REQ-AUD-9`, the review's M2).
// verifies: REQ-ORD-41
#[test]
fn two_orders_through_one_node_each_keep_their_own_records() {
    use rutent_contracts::core_internal::Entry;
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    let (first, _) = joined(&mut core, &session);
    let second = {
        let (order, ran) = run(&mut core, across("req-join-2", &session));
        assert_eq!(accounted(&ran).len(), 4);
        order
    };
    let kept = |order: &Id| {
        core.log()
            .entries()
            .iter()
            .filter(|(_, e)| {
                matches!(e, Entry::Stated(s)
                    if s.what.statement.as_str() == rutent_contracts::provider_role::INNER_SEGMENTS_SHAPE
                        && s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(order))
            })
            .count()
    };
    assert!(kept(&first) > 0, "the first order kept its records");
    assert_eq!(kept(&first), kept(&second), "and so did the second");
    for order in [&first, &second] {
        let found = replays(&core, order);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].2, ReplayFound::ConsistentWithTheExit {});
    }
}

/// A segment that waits keeps the record it took when another order reads the same node: the books are kept for each
/// order, since each answer covers one order's transactions alone. Order A's deposit waits for its public record after its
/// closing took the node's record; order B runs whole through the same node; the movement of A's deposit then reaches the
/// bank's record and A closes on the record it took, replayed against the exit (`REQ-ORD-41`, `REQ-AUD-9`, the review's
/// M3).
// verifies: REQ-ORD-41
#[test]
fn a_waiting_segments_record_survives_another_orders_read_of_the_same_node() {
    use rutent_conformance::sim::Behaviour;
    const LEDGER: &str = "sim-reserve-b-ledger";
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    let (a, ran) = run(&mut core, within("req-a", &session, AMOUNT, RESERVE, OTHER));
    let waiting = accounted(&ran).to_vec();
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(
        !matches!(waiting[1].outcome, SegmentOutcome::Settled { .. }),
        "the deposit waits for its public record: {:?}",
        waiting[1].outcome
    );
    let a_txs: Vec<Id> = waiting.iter().map(transaction).collect();
    assert!(
        core.books_for(LEDGER, &a_txs).is_some(),
        "A's closing took the node's record"
    );
    // Another order runs whole through the same node.
    let (b, ran_b) = run(&mut core, within("req-b", &session, AMOUNT, RESERVE, OTHER));
    assert_eq!(accounted(&ran_b).len(), 2);
    assert!(
        core.books_for(LEDGER, &a_txs).is_some(),
        "and A's books hold"
    );
    assert!(!replays(&core, &b).is_empty());
    // A's deposit reaches the bank's public record, and A closes on the record it took.
    let deposit = transaction(&waiting[1]);
    let amount = core.world().journal(RESERVE).iter().find_map(|e| {
        let value = serde_json::to_value(&e.operation.statement).ok()?;
        (value["transaction"] == deposit.as_str())
            .then(|| value["amount"].as_str().map(str::to_owned))?
    });
    core.world()
        .network_mut(&format!("{RESERVE}-bank"))
        .expect("the bank's network")
        .record(
            rutent_evidence::MovementId::new(rutent_conformance::sim::movement_id(
                deposit.as_str(),
                0,
            ))
            .expect("an id"),
            rutent_evidence::Movement {
                destination: OTHER.to_owned(),
                asset: "COP".to_owned(),
                amount: amount.expect("the deposit's amount"),
            },
        )
        .expect("recorded");
    core.ran_on_tick(&a).expect("A runs again");
    assert_eq!(
        state(&mut core, &a),
        rutent_contracts::state_machine::OrderState::Complete
    );
    let found = replays(&core, &a);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].2,
        ReplayFound::ConsistentWithTheExit {},
        "{found:?}"
    );
}

/// How many of the publishers' records of a node's segments the log holds for `order`, each a stated entry about it.
fn records_kept(core: &Core, order: &Id) -> usize {
    core.log()
        .entries()
        .iter()
        .filter(|(_, e)| {
            matches!(e, rutent_contracts::core_internal::Entry::Stated(s)
                if s.what.statement.as_str() == rutent_contracts::provider_role::INNER_SEGMENTS_SHAPE
                    && s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(order))
        })
        .count()
}

/// The movement of `deposit`, a transaction of the reserve's, reaches the bank's public record.
fn put_on_the_banks_record(core: &mut Core, deposit: &Id) {
    let amount = core
        .world()
        .journal(RESERVE)
        .iter()
        .find_map(|e| {
            let value = serde_json::to_value(&e.operation.statement).ok()?;
            (value["transaction"] == deposit.as_str())
                .then(|| value["amount"].as_str().map(str::to_owned))?
        })
        .expect("the deposit's amount");
    core.world()
        .network_mut(&format!("{RESERVE}-bank"))
        .expect("the bank's network")
        .record(
            rutent_evidence::MovementId::new(rutent_conformance::sim::movement_id(
                deposit.as_str(),
                0,
            ))
            .expect("an id"),
            rutent_evidence::Movement {
                destination: OTHER.to_owned(),
                asset: "COP".to_owned(),
                amount,
            },
        )
        .expect("recorded");
}

/// A restart while a segment waits doesn't keep its record a second time: the re-read answer is freshly signed, but what
/// it says is what the log holds for that order and node, so it is not appended again, and the replay cites the record
/// the log holds (`REQ-ORD-41`, `REQ-AUD-9`, the review's L-d).
// verifies: REQ-ORD-41
#[test]
fn a_restart_while_a_segment_waits_keeps_its_record_once() {
    use rutent_conformance::sim::Behaviour;
    let names = [IN, EXCHANGE, QUICK, OUT, RESERVE];
    let (mut core, session) = core_over(&names);
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    let (a, ran) = run(&mut core, within("req-a", &session, AMOUNT, RESERVE, OTHER));
    let waiting = accounted(&ran).to_vec();
    let kept = records_kept(&core, &a);
    assert!(kept > 0, "the record was kept while the deposit waits");
    let mut core = rutent_scenarios::harness::Scenario::new("execution", "AC-35", given(&names))
        .reopen(core, 1, &mut rutent_scenarios::assembly::machine::Reference);
    core.ran_on_tick(&a)
        .expect("A runs again after the restart");
    assert_eq!(
        records_kept(&core, &a),
        kept,
        "the re-read record, signed afresh, says what the log holds: it is not kept twice"
    );
    put_on_the_banks_record(&mut core, &transaction(&waiting[1]));
    core.ran_on_tick(&a).expect("A runs again");
    assert_eq!(
        state(&mut core, &a),
        rutent_contracts::state_machine::OrderState::Complete
    );
    assert_eq!(records_kept(&core, &a), kept);
    let found = replays(&core, &a);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].2,
        ReplayFound::ConsistentWithTheExit {},
        "{found:?}"
    );
}

/// What closing's books hold is bounded: an order's records are dropped from them once its segments at the node have
/// settled and their records have been kept, so a grading's scan covers the orders still in flight and no others; a
/// waiting segment keeps its own (`REQ-ORD-41`, the review's L-e).
// verifies: REQ-ORD-41
#[test]
fn closing_books_drop_an_orders_records_once_its_segments_have_settled() {
    use rutent_conformance::sim::Behaviour;
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    let (a, ran) = run(&mut core, within("req-a", &session, AMOUNT, RESERVE, OTHER));
    let waiting = accounted(&ran).to_vec();
    assert_eq!(core.records_held(), 1, "the waiting order holds its own");
    // Another order settles through the same node and leaves nothing in the books.
    let (_, ran_b) = run(&mut core, within("req-b", &session, AMOUNT, RESERVE, OTHER));
    assert_eq!(accounted(&ran_b).len(), 2);
    assert_eq!(core.records_held(), 1, "only the waiting order's remains");
    put_on_the_banks_record(&mut core, &transaction(&waiting[1]));
    core.ran_on_tick(&a).expect("A runs again");
    assert_eq!(
        core.records_held(),
        0,
        "nothing is held for a settled order"
    );
}

/// The production platform answers the question of a private node's record: `impl Modules for Platform` carries it
/// through `Platform::handle` as the permitted effect lets, and never answers `NotHandled` (`REQ-ORD-41`, `T-020-58`).
// verifies: REQ-ORD-41
#[test]
fn production_platform_answers_the_question_of_a_private_nodes_record() {
    use rutent_contracts::core_internal::{Action, Effect, Entry};
    use rutent_contracts::provider_role::{InnerSegmentsOutcome, ResultBody, Statement};
    use rutent_core_orch::segments::Answered;
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    joined(&mut core, &session);
    // An effect Core recorded on a permit of policy's, for a read of the node's record.
    let effect = core
        .log()
        .entries()
        .iter()
        .find_map(|(receipt, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                What::Effect {
                    action: action @ Action::ReadNodeRecord { provider, .. },
                    decision,
                } if provider.as_str() == IN => Some(Effect {
                    action: action.clone(),
                    decision: decision.clone(),
                    receipt: receipt.clone(),
                }),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .expect("closing recorded a read");
    let Action::ReadNodeRecord {
        provider,
        node,
        about,
        transaction,
        ..
    } = &effect.action
    else {
        unreachable!()
    };
    // The question goes under the transaction its effect names: another one is not what the effect permits.
    let transaction = transaction.as_str().to_owned();
    let (provider, node) = (provider.as_str().to_owned(), node.as_str().to_owned());
    let about: Vec<String> = about.iter().map(|t| t.as_str().to_owned()).collect();
    let Answered::Bytes(bytes) =
        core.ask_record_of_the_platform(&effect, &provider, &node, &transaction, &about)
    else {
        panic!("the production platform didn't answer");
    };
    let answer: Statement<ResultBody> = serde_json::from_slice(&bytes).expect("a result");
    let ResultBody::InnerSegmentsQuery(result) = answer.statement else {
        panic!("not an answer to the question of a record");
    };
    assert_eq!(result.transaction, transaction);
    assert_eq!(result.node, node);
    assert!(matches!(result.outcome, InnerSegmentsOutcome::Answered(_)));
}

/// The production platform refuses each call that is not the one its effect permits, before it reaches a module: the
/// late status question, the question of a private node's record, the holding balance, a repeat and the read of the
/// recorded answer, each under another provider or another transaction than its effect names. Each answers
/// `NotPermitted`, and the platform saw nothing and the provider's journal is as it was (`INV-7`, `REQ-AUZ-1`). Deleting
/// the check from any one of the five turns its case red.
// verifies: INV-7, REQ-AUZ-1
#[test]
fn production_platform_refuses_each_call_that_is_not_the_one_its_effect_permits() {
    use rutent_contracts::core_internal::{Action, Effect, Entry};
    use rutent_contracts::module_interface::PlatformRefusal;
    use rutent_core_orch::segments::Answered;
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    joined(&mut core, &session);
    // An effect Core recorded on a permit of policy's, for the read of the node's record: its decision and receipt are
    // the permits' own, and each case below puts another action on them.
    let read = core
        .log()
        .entries()
        .iter()
        .find_map(|(receipt, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                rutent_contracts::core_internal::What::Effect {
                    action: action @ Action::ReadNodeRecord { provider, .. },
                    decision,
                } if provider.as_str() == IN => Some((
                    Effect {
                        action: action.clone(),
                        decision: decision.clone(),
                        receipt: receipt.clone(),
                    },
                    action.clone(),
                )),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .expect("closing recorded a read");
    let (
        effect,
        Action::ReadNodeRecord {
            order,
            segment,
            node,
            provider,
            transaction,
            about,
            by,
        },
    ) = read
    else {
        unreachable!()
    };
    let of = |action| Effect {
        action,
        ..effect.clone()
    };
    let other_provider = Id::new(EXCHANGE).expect("an id");
    let other_transaction = Id::new("tx-another-one").expect("an id");
    let about: Vec<String> = about.iter().map(|t| t.as_str().to_owned()).collect();
    let question = |core: &mut Core, under: &Id| {
        core.record_question(provider.as_str(), node.as_str(), under.as_str(), &about)
            .expect("a question")
    };
    let asked_under_another = question(&mut core, &other_transaction);
    let asked = question(&mut core, &transaction);
    let refused =
        |answer: Answered| matches!(answer, Answered::Refused(PlatformRefusal::NotPermitted));
    // Nothing the platform has seen before the calls, and the journals of the providers the calls name.
    let _ = core.modules().take_events();
    let journals = |core: &mut Core| {
        (
            core.world().journal(provider.as_str()).len(),
            core.world().journal(other_provider.as_str()).len(),
        )
    };
    let before = journals(&mut core);

    // The late status question: another provider, then another transaction than its effect names.
    let status = of(Action::AskStatus {
        order: order.clone(),
        segment: segment.clone(),
        provider: provider.clone(),
        transaction: transaction.clone(),
    });
    assert!(refused(core.modules().status(
        &status,
        &other_provider,
        &transaction,
        &asked
    )));
    assert!(refused(core.modules().status(
        &status,
        &provider,
        &other_transaction,
        &asked
    )));
    // The question of a node's record: another provider, then the question under another transaction.
    let record = of(Action::ReadNodeRecord {
        order: order.clone(),
        segment: segment.clone(),
        node: node.clone(),
        provider: provider.clone(),
        transaction: transaction.clone(),
        about: vec![transaction.clone()],
        by,
    });
    assert!(refused(core.modules().ask_for_record(
        &record,
        &other_provider,
        &asked
    )));
    assert!(refused(core.modules().ask_for_record(
        &record,
        &provider,
        &asked_under_another
    )));
    // The holding balance: another provider, then a question that is not under the transaction its effect names.
    let balance = of(Action::ReadHoldingBalance {
        node: node.clone(),
        provider: provider.clone(),
        asset: Id::new("COP").expect("an id"),
        transaction: transaction.clone(),
    });
    assert!(refused(core.modules().ask_for_balance(
        &balance,
        &other_provider,
        &asked
    )));
    assert!(refused(core.modules().ask_for_balance(
        &balance,
        &provider,
        &asked_under_another
    )));
    // A repeat and the read of the recorded answer: another provider, then another transaction.
    let repeat = of(Action::RepeatOperation {
        order: order.clone(),
        segment: segment.clone(),
        provider: provider.clone(),
        transaction: transaction.clone(),
    });
    assert!(refused(core.modules().repeat_operation(
        &repeat,
        &other_provider,
        &transaction
    )));
    assert!(refused(core.modules().repeat_operation(
        &repeat,
        &provider,
        &other_transaction
    )));
    let recorded = of(Action::ReadRecordedAnswer {
        order,
        segment,
        provider: provider.clone(),
        transaction: transaction.clone(),
    });
    assert!(refused(core.modules().recorded_answer(
        &recorded,
        &other_provider,
        &transaction
    )));
    assert!(refused(core.modules().recorded_answer(
        &recorded,
        &provider,
        &other_transaction
    )));

    assert_eq!(
        core.modules().take_events(),
        rutent_prov::module::types::Events::default(),
        "the platform saw nothing"
    );
    assert_eq!(journals(&mut core), before, "no provider was asked");
}

/// A provider that answers the question with a record it can't stand behind is not taken as the node's record, however
/// it errs: a record of another publisher's, of a node it doesn't declare, signed with a key it doesn't list, or altered
/// after it was signed (`REQ-ORD-41`, `T-020-58`).
// verifies: REQ-ORD-41
#[test]
fn a_record_its_maker_cannot_stand_behind_is_not_the_nodes_record() {
    use rutent_scenarios::assembly::Tamper;
    for how in [
        Tamper::Figure,
        Tamper::Publisher,
        Tamper::Node,
        Tamper::Key,
        Tamper::Answer,
    ] {
        let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
        core.tamper_with_record_of(IN, how);
        let (order, segments) = joined(&mut core, &session);
        let asked: Vec<Id> = segments[..3].iter().map(transaction).collect();
        assert_eq!(core.books_for(NODE, &asked), None, "{how:?}");
        let found = replays(&core, &order);
        assert!(
            found.len() == 1 && matches!(found[0].2, ReplayFound::NothingRecorded { .. }),
            "{how:?}: {found:?}"
        );
    }
}

// verifies: REQ-ORD-41
#[test]
fn record_refused_for_one_provider_of_the_node_leaves_the_node_with_nothing_recorded() {
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.forge_record_of(IN);
    let (order, segments) = joined(&mut core, &session);
    let asked: Vec<Id> = segments[..3].iter().map(transaction).collect();
    // The first provider's record is refused, so the two others' segments are not the node's whole record.
    assert_eq!(
        published(&mut core, NODE)
            .iter()
            .map(|r| r.maker.as_str())
            .collect::<Vec<_>>(),
        [EXCHANGE, QUICK]
    );
    assert_eq!(core.books_for(NODE, &asked), None);
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        matches!(&found[0].2, ReplayFound::NothingRecorded { nodes } if nodes.iter().map(|n| n.as_str()).eq([NODE])),
        "recorded as nothing recorded for the node: {:?}",
        found[0].2
    );
}

/// Core's schedule reads each publisher's signed record of its private node through the platform for an order still
/// unsettled at it, held to its maker's advertisement and signature (`REQ-ORD-41`, `T-020-48`, `T-020-58`).
// verifies: REQ-ORD-41
#[test]
fn publishers_records_are_read_through_the_platform_for_an_order_unsettled_at_the_node() {
    use rutent_core_orch::schedule::Job;
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    unsettled_at_the_node(&mut core, &session, "req-open");
    core.set_cadence(Job::PublishersRecords, 0);
    let round = core.tick();
    assert!(round.did(Job::PublishersRecords));
    assert_eq!(
        round
            .published_in(NODE)
            .iter()
            .map(|r| r.maker.as_str())
            .collect::<Vec<_>>(),
        [IN]
    );
    // A record altered after it was signed is refused: it is not among those the round read.
    core.forge_record_of(IN);
    let round = core.tick();
    assert!(round.published_in(NODE).is_empty());
}

/// How many `read_node_record` effects the log holds for `segment` of `order`, put to `provider`.
fn reads_by(core: &Core, order: &Id, segment: &Id, provider: &str) -> usize {
    entries(core)
        .into_iter()
        .filter(|v| {
            matches!(
                &v.what,
                What::Effect {
                    action: rutent_contracts::core_internal::Action::ReadNodeRecord {
                        order: o,
                        segment: s,
                        provider: p,
                        ..
                    },
                    ..
                } if o == order && s == segment && p.as_str() == provider
            )
        })
        .count()
}

/// A segment that waits is graded again each time its order runs, but a provider that says it holds no record of the node
/// is not asked at each: Core asks again on the retry cadence, a bounded number of times, counting the entries the log
/// holds, and past that it asks no more and the segment waits, across a restart too (`REQ-ORD-41`, `NFR-5`, `T-020-67`).
// verifies: REQ-ORD-41, NFR-5
#[test]
fn segment_graded_many_times_while_it_waits_asks_a_publisher_answering_not_known_a_bounded_number_of_times()
 {
    use rutent_conformance::sim::Behaviour;
    use rutent_core_orch::segments::MAX_RECORD_TRIES;
    use rutent_scenarios::assembly::Tamper;
    let cap = MAX_RECORD_TRIES as usize;
    let names = [IN, EXCHANGE, QUICK, OUT, RESERVE];
    let (mut core, session) = core_over(&names);
    // The reserve holds no record of what it ran, and says so; the last deposit never reaches the bank's record, so
    // it waits and is graded again each run.
    core.tamper_with_record_of(RESERVE, Tamper::NotKnown);
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    let (order, ran) = run(
        &mut core,
        within("req-waits", &session, AMOUNT, RESERVE, OTHER),
    );
    let waiting = accounted(&ran).to_vec();
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(
        !matches!(waiting[1].outcome, SegmentOutcome::Settled { .. }),
        "the deposit waits for its public record: {:?}",
        waiting[1].outcome
    );
    let segment = waiting[1].segment.clone();
    let reads = |core: &Core| reads_by(core, &order, &segment, RESERVE);
    assert_eq!(reads(&core), 1, "asked at the first grading");

    // Graded again and again within the hour: asked no more, and the log holds no more of it.
    let (entries_before, effects_before) = (entries(&core).len(), read_effects_of(&core));
    for _ in 0..20 {
        core.ran_on_tick(&order).expect("the order runs again");
    }
    assert_eq!(reads(&core), 1, "not at every grading");
    assert_eq!(read_effects_of(&core), effects_before);
    assert!(
        entries(&core).len() <= entries_before + 20 * 2,
        "the log grew by what the runs themselves write, not by a read each: {} -> {}",
        entries_before,
        entries(&core).len()
    );

    // An hour on, once: the cadence.
    core.advance(3600);
    core.ran_on_tick(&order).expect("the order runs again");
    assert_eq!(reads(&core), 2, "asked again an hour on");
    core.ran_on_tick(&order).expect("the order runs again");
    assert_eq!(reads(&core), 2, "and once");

    // However long it waits, no more than the cap.
    for _ in 0..cap + 5 {
        core.advance(3600);
        core.ran_on_tick(&order).expect("the order runs again");
    }
    assert_eq!(reads(&core), cap, "bounded");
    assert!(
        !matches!(
            state(&mut core, &order),
            rutent_contracts::state_machine::OrderState::Complete
        ),
        "the order waits"
    );

    // A restart: the cap is the log's, so the reopened Core doesn't start the count again.
    let mut core = rutent_scenarios::harness::Scenario::new("execution", "AC-35", given(&names))
        .reopen(core, 1, &mut rutent_scenarios::assembly::machine::Reference);
    for _ in 0..3 {
        core.advance(3600);
        core.ran_on_tick(&order)
            .expect("the order runs again after the restart");
    }
    let after_restart = reads_by(&core, &order, &segment, RESERVE);
    assert_eq!(
        after_restart, cap,
        "the grading's cap is rebuilt from the log's grading reads"
    );
}

/// A publisher that answers `not_known` for a transaction Core ran at its node leaves closing with nothing recorded for the
/// node: the order is not stopped, and the replay says no record was had (`REQ-ORD-41`, `T-020-67`).
// verifies: REQ-ORD-41
#[test]
fn publisher_answering_not_known_for_a_transaction_core_ran_there_leaves_closing_with_nothing_recorded()
 {
    use rutent_scenarios::assembly::Tamper;
    let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
    core.tamper_with_record_of(IN, Tamper::NotKnown);
    let (order, segments) = joined(&mut core, &session);
    let asked: Vec<Id> = segments[..3].iter().map(transaction).collect();
    assert!(
        core.publishers_asked()
            .iter()
            .any(|(provider, node, tx)| provider == IN
                && node == NODE
                && *tx == transaction_read_by(&core, IN)),
        "the publisher was asked"
    );
    assert_eq!(core.books_for(NODE, &asked), None);
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        matches!(&found[0].2, ReplayFound::NothingRecorded { nodes } if nodes.iter().map(|n| n.as_str()).eq([NODE])),
        "{:?}",
        found[0].2
    );
}

/// The transaction of the first read Core put to `provider`.
fn transaction_read_by(core: &Core, provider: &str) -> String {
    core.publishers_asked()
        .into_iter()
        .find(|(p, _, _)| p == provider)
        .map(|(_, _, tx)| tx)
        .expect("asked")
}

/// An answer that is made a little after its question, as a provider takes a moment to answer, is judged at the time Core
/// got it, not at the question's own: a catalogue that allows two seconds of skew doesn't refuse an answer made three
/// seconds after the question as dated too far ahead. One that came after the question's deadline (the platform's, two
/// seconds here) is judged at the deadline, so it is dated beyond it, and refused (`REQ-ORD-41`, `T-020-67`).
// verifies: REQ-ORD-41
#[test]
fn node_record_answer_made_a_little_after_its_question_is_judged_at_the_time_core_got_it() {
    let taken = |after: u64, skew: u64| {
        let (mut core, session) = core_over(&[IN, EXCHANGE, QUICK, OUT, RESERVE]);
        core.set_clock_skew(skew);
        core.faults.record_answered_after = after;
        let (_, segments) = joined(&mut core, &session);
        let asked: Vec<Id> = segments[..3].iter().map(transaction).collect();
        core.books_for(NODE, &asked).is_some()
    };
    assert!(taken(0, 2), "an answer at once is taken");
    assert!(
        taken(3, 2),
        "an answer three seconds after its question, the platform's deadline two, with two seconds of skew, is taken"
    );
    assert!(
        !taken(60, 2),
        "an answer a minute after it, past the deadline, is judged at the deadline and refused"
    );
    assert!(
        taken(60, 300),
        "unless the catalogue's skew allows it, which is its own rule"
    );
}

/// How often a read Core didn't take is asked again is the operator's `publishers_records` cadence, not a constant: set to
/// a minute, it is asked again a minute on and not before, and the setting stands across a restart, rebuilt from the log
/// (`REQ-ORD-41`, `NFR-5`, `T-020-67`).
// verifies: REQ-ORD-41, NFR-5
#[test]
fn read_not_taken_is_asked_again_at_the_operators_publishers_records_cadence_across_a_restart() {
    use rutent_conformance::sim::Behaviour;
    use rutent_core_orch::schedule::Job;
    use rutent_scenarios::assembly::Tamper;
    let names = [IN, EXCHANGE, QUICK, OUT, RESERVE];
    let (mut core, session) = core_over(&names);
    core.set_cadence(Job::PublishersRecords, 60);
    core.tamper_with_record_of(RESERVE, Tamper::NotKnown);
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    let (order, ran) = run(
        &mut core,
        within("req-cadence", &session, AMOUNT, RESERVE, OTHER),
    );
    let segment = accounted(&ran)[1].segment.clone();
    let reads = |core: &Core| reads_by(core, &order, &segment, RESERVE);
    assert_eq!(reads(&core), 1);
    core.advance(30);
    core.ran_on_tick(&order).expect("runs");
    assert_eq!(reads(&core), 1, "not before the minute");
    core.advance(30);
    core.ran_on_tick(&order).expect("runs");
    assert_eq!(reads(&core), 2, "a minute on, not an hour");
    let mut core = rutent_scenarios::harness::Scenario::new("execution", "AC-35", given(&names))
        .reopen(core, 1, &mut rutent_scenarios::assembly::machine::Reference);
    // The planted fault is the test's, not the log's: put it again on the reopened Core.
    core.tamper_with_record_of(RESERVE, Tamper::NotKnown);
    core.ran_on_tick(&order).expect("runs after the restart");
    let after_restart = reads_by(&core, &order, &segment, RESERVE);
    core.advance(60);
    core.ran_on_tick(&order).expect("runs");
    assert_eq!(
        reads_by(&core, &order, &segment, RESERVE),
        after_restart + 1,
        "the cadence was rebuilt from the log's setting"
    );
}

/// The tick's reads of a node's record are held to the grading's due time and to a bound of their own, and stop once the
/// record is taken; and a segment that waits more than a day is still graded with a record the publisher has by then: the
/// tick, with its own bound beside the grading's cap, takes it and feeds the books (`REQ-ORD-41`, `NFR-5`, `T-020-67`).
// verifies: REQ-ORD-41, NFR-5
#[test]
fn segment_waiting_more_than_a_day_is_graded_with_the_record_the_publisher_has_by_then_and_the_ticks_reads_stay_bounded()
 {
    use rutent_conformance::sim::Behaviour;
    use rutent_core_orch::segments::{MAX_RECORD_TRIES, MAX_TICK_TRIES};
    use rutent_scenarios::assembly::Tamper;
    let names = [IN, EXCHANGE, QUICK, OUT, RESERVE];
    let (mut core, session) = core_over(&names);
    core.tamper_with_record_of(RESERVE, Tamper::NotKnown);
    core.world().script_for(
        RESERVE,
        "deposit",
        Behaviour {
            unrecorded: true,
            ..Behaviour::default()
        },
    );
    let (order, ran) = run(
        &mut core,
        within("req-day", &session, AMOUNT, RESERVE, OTHER),
    );
    let waiting = accounted(&ran).to_vec();
    let segment = waiting[1].segment.clone();
    let reads = |core: &Core| reads_by(core, &order, &segment, RESERVE);
    // The tick asks under the order's first segment at the node, already settled; the grading under the waiting deposit.
    let first = waiting[0].segment.clone();
    let tick_reads = |core: &Core| reads_by(core, &order, &first, RESERVE);
    // More than a day of hours, a tick and a grading each: each its own read an hour, never more.
    for hour in 1..=30 {
        core.advance(3600);
        core.tick();
        core.ran_on_tick(&order).expect("runs");
        assert!(
            reads(&core) <= 1 + 2 * hour,
            "hour {hour}: {}",
            reads(&core)
        );
    }
    // Each is bounded under its own key, and the grading, at its cap, is the one that can ask no more.
    assert_eq!(
        reads(&core),
        MAX_RECORD_TRIES as usize,
        "the waiting segment is at the grading's cap"
    );
    assert!(
        (30..=32).contains(&tick_reads(&core)) && tick_reads(&core) <= MAX_TICK_TRIES as usize,
        "the tick's reads of the first segment: {}",
        tick_reads(&core)
    );
    // The publisher has its record by now: the tick takes it, and the grading cites it.
    core.lift_tamper_of_record_of(RESERVE);
    core.advance(3600);
    core.tick();
    put_on_the_banks_record(&mut core, &transaction(&waiting[1]));
    core.ran_on_tick(&order).expect("runs");
    assert_eq!(
        state(&mut core, &order),
        rutent_contracts::state_machine::OrderState::Complete
    );
    let found = replays(&core, &order);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].2,
        ReplayFound::ConsistentWithTheExit {},
        "{found:?}"
    );
    // And nothing more is asked once it is taken.
    let taken = reads(&core);
    for _ in 0..5 {
        core.advance(3600);
        core.tick();
    }
    assert_eq!(reads(&core), taken, "no read after the record was taken");
}
