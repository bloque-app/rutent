//! An order runs from accepted to delivered over a route that closes on evidence the way production's does (`REQ-ORD-33`,
//! `REQ-CAT-22`): a public inner node a listed, started reader serves, read at the network of the node's own name, with the
//! operator's real plain wallet as the node's holding account. The assembled Core, simulated providers and readers, and
//! the real wallet built from `components/prov/guests/plain-wallet/` (`T-024-17`).
//!
//! The first order ends at an address on a public network. The second is the shape the standalone test deployment's
//! reserve has: its bank rail declared private by its publisher and its ledger the operator's public node, so both the
//! withdrawal into the ledger and the deposit out of it are recorded on the ledger's network, which is the one a reader
//! answers for.

mod execution_support;

use execution_support::*;
use rutent_contracts::state_machine::OrderState;
use rutent_core_orch::segments::{Ran, SegmentOutcome};
use rutent_scenarios::kit::{self, AMOUNT};

const CHAIN_IN: &str = "sim-chain-in";
const RAMP_B: &str = "sim-chain-ramp-b";
const OUT_B: &str = "sim-chain-out-b";

/// The public node the value passes through, which the wallet holds.
const NODE: &str = "sim-chain-b";

/// The address the requester provides for the deposit on chain.
const ADDRESS: &str = "0x5e11a9d0c0ffee";

/// The reserve whose bank rail its publisher declares private and whose ledger is the operator's public node.
const PRIVATE_BANK: &str = "sim-join-out-private";
const PRIVATE_BANK_NODE: &str = "sim-join-chain";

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

/// The same, on the shape the standalone test deployment's reserve has: withdrawn from a private bank rail into a public
/// ledger the real wallet holds, and deposited back out of it. Both movements are on the ledger's network.
// verifies: REQ-ORD-33, REQ-CAT-22, REQ-CAT-23
#[test]
fn an_order_from_a_private_bank_through_its_public_ledger_is_delivered_on_the_ledgers_network() {
    let (mut core, session) = core_with("AC-27", &[PRIVATE_BANK]);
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
    let (order, ran) = run(&mut core, asked);
    assert!(all_settled(&ran), "{ran:?}");
    assert_eq!(state(&mut core, &order), OrderState::Complete);
    let evidenced = evidence_of(&core, &order);
    assert!(
        evidenced.iter().all(|e| e
            .movement
            .as_ref()
            .is_some_and(|m| m.network.as_str() == PRIVATE_BANK_NODE)),
        "every segment settled on the ledger's network: {evidenced:?}"
    );
}
