//! An order runs from accepted to delivered over a route that closes on evidence the way production's does (`REQ-ORD-33`,
//! `REQ-CAT-22`): a public inner node a listed, started reader serves, read at the network of the node's own name, with the
//! operator's real plain wallet as the node's holding account. The assembled Core, simulated providers and readers, and
//! the real wallet built from `components/prov/guests/plain-wallet/` (`T-024-17`).
//!
//! The order ends at an address on a public network. The standalone test deployment's shape (a private bank rail, a
//! public ledger) is the next stage: the sim records its movements on the ledger's network (`movements_made`), which a
//! deployment run proves.

mod execution_support;

use execution_support::*;
use rutent_contracts::state_machine::OrderState;
use rutent_core_orch::segments::{Ran, SegmentOutcome};
use rutent_scenarios::kit::{self, AMOUNT};
use rutent_scenarios::on_tick::OnTick;

const CHAIN_IN: &str = "sim-chain-in";
const RAMP_B: &str = "sim-chain-ramp-b";
const OUT_B: &str = "sim-chain-out-b";

/// The public node the value passes through, which the wallet holds.
const NODE: &str = "sim-chain-b";

/// The address the requester provides for the deposit on chain.
const ADDRESS: &str = "0x5e11a9d0c0ffee";

fn all_settled(ran: &[Ran]) -> bool {
    let [Ran::Segments(segments)] = ran else {
        panic!("one part ran its segments: {ran:?}");
    };
    segments
        .iter()
        .all(|s| matches!(s.outcome, SegmentOutcome::Settled { .. }))
}

/// The order across a reserve, a ramp and a reserve, through the public node the real wallet holds, is quoted, accepted and
/// run to delivered, each segment settled on the public record of a network a started reader serves.
// verifies: REQ-ORD-33, REQ-CAT-22, REQ-CAT-23
#[test]
fn an_order_through_a_public_node_the_real_wallet_holds_is_delivered_on_the_public_record() {
    let (mut core, session) = core_with("AC-27", &[CHAIN_IN, RAMP_B, OUT_B]);
    core.registers().accounts.insert(
        ADDRESS.to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    core.install_wallet(NODE, "USDC")
        .expect("the wallet is installed");
    let asked = request(
        "req-settled",
        &session,
        AMOUNT,
        CHAIN_IN,
        outer("sim-chain-a", "USDC"),
        outer("sim-chain-e", "USDC"),
        OUT_B,
        ADDRESS,
        "lowest_total_cost",
    );
    let (order, ran) = run(&mut core, asked);
    assert!(all_settled(&ran), "{ran:?}");
    assert_eq!(state(&mut core, &order), OrderState::Complete);
    let evidenced = evidence_of(&core, &order);
    assert!(
        evidenced.iter().any(|e| e
            .movement
            .as_ref()
            .is_some_and(|m| m.network.as_str() == NODE)),
        "a segment settled on the public record at the node: {evidenced:?}"
    );
}

/// The reserve whose bank rail its publisher declares private and whose ledger is the operator's public node: the shape
/// the standalone test deployment's reserve has.
const PRIVATE_BANK: &str = "sim-join-out-private";
const PRIVATE_BANK_NODE: &str = "sim-join-chain";

/// The same, on the shape the standalone test deployment's reserve has: withdrawn from a private bank rail into a public
/// ledger the real wallet holds, and deposited back out of it. Both movements are on the ledger's network. A route not
/// quoted says why: the snapshot's left-out reasons and each reader's standing are printed.
// verifies: REQ-ORD-33, REQ-CAT-22, REQ-CAT-23
#[test]
fn an_order_from_a_private_bank_through_its_public_ledger_is_delivered_on_the_ledgers_network() {
    let (mut core, session) = core_with("AC-27", &[PRIVATE_BANK]);
    // The destination account is the requester's own, as the register holds it: the route's destination is refused
    // for an account no party holds.
    core.registers().accounts.insert(
        "dest-acct".to_owned(),
        kit::customer().party.as_str().to_owned(),
    );
    core.install_wallet(PRIVATE_BANK_NODE, "USD")
        .expect("the wallet is installed");
    let bank = outer(&format!("{PRIVATE_BANK}-bank"), "USD");
    let asked = request(
        "req-private-bank",
        &session,
        AMOUNT,
        PRIVATE_BANK,
        bank.clone(),
        bank,
        PRIVATE_BANK,
        "dest-acct",
        "lowest_total_cost",
    );
    let told = core.request(asked).expect("the request opens an order");
    let order = rutent_scenarios::assembly::Core::order_of(&told).expect("an order");
    let quote = core.quote(&kit::customer(), &order);
    let snapshot = core
        .catalogue()
        .snapshot(
            "why-not-quoted",
            rutent_prov::catalogue::Instant(rutent_scenarios::kit::START),
        )
        .map(|built| built.left_out)
        .map(|left| format!("{left:#?}"));
    let quoted = matches!(
        &quote,
        Ok(rutent_core_orch::intake::Told::Exists {
            status: rutent_core_orch::intake::Status::Quoted { .. },
            ..
        })
    );
    assert!(
        quoted,
        "not quoted: {quote:?}\nthe request was told: {told:?}\nleft out of the snapshot: {snapshot:?}\nreaders: {}",
        reader_standings(&core)
    );
    let (order, ran) = {
        let digest = match quote {
            Ok(rutent_core_orch::intake::Told::Exists {
                status: rutent_core_orch::intake::Status::Quoted { digest, .. },
                ..
            }) => digest,
            other => panic!("{other:?}"),
        };
        core.accept(&kit::customer(), &order, &digest)
            .expect("accepted");
        let ran = core.ran_on_tick(&order).expect("the order ran");
        (order, ran)
    };
    assert!(all_settled(&ran), "{ran:?}");
    assert_eq!(state(&mut core, &order), OrderState::Complete);
    // The withdrawal's movement and the deposit's, each on the ledger's network (the deposit's also names the private rail
    // it closed into); the deposit's own word is the provider's alongside.
    let evidenced = evidence_of(&core, &order);
    let networks: Vec<&str> = evidenced
        .iter()
        .filter_map(|e| e.movement.as_ref())
        .map(|m| m.network.as_str())
        .collect();
    assert_eq!(
        networks,
        [PRIVATE_BANK_NODE, PRIVATE_BANK_NODE],
        "the withdrawal and the deposit settled on the ledger's network: {evidenced:?}"
    );
}
