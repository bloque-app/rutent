//! The plain wallet (`T-016-02`; `REQ-CAT-23`, `INV-5`, `REQ-MDL-1`): a Wasm component the operator publishes,
//! admitted on the operator's own signed release (`T-016-04`), and registered by the operator as a public node's
//! holding account, which keeps the value resting at its node for each order.

#[path = "module_support/mod.rs"]
mod common;
#[path = "module_support/signed.rs"]
mod signed;
#[path = "holding_support/mod.rs"]
mod support;

use rutent_contracts::provider_role::{Operation, ReserveMovementOutcome, ResultBody};
use rutent_prov::catalogue::{HoldingSource, NodeError};
use rutent_prov::holding::wallet::{Holdings, RegisterError, WalletError};
use rutent_prov::holding::{
    BalanceSource, Difference, HoldingError, HoldingReading, Reconciliation, reconcile,
};
use rutent_prov::module::admission::Unverified;
use rutent_prov::module::types::{Admitted, Handled};
use serde_json::json;
use signed::Signed;
use support::{ETHEREUM_WALLET, POLYGON_WALLET, TestOperator, admit_wallet, covers, run_wallet};

use signed::catalogue_support::{CASES, Rng};

/// The reading of a node's account, asked of its wallet.
fn read(s: &mut Signed, holdings: &mut Holdings, node: &str) -> HoldingReading {
    let mut readings = holdings.readings(&mut s.platform, &TestOperator);
    let at = readings
        .iter()
        .position(|(n, _)| n == node)
        .expect("the node has an account");
    readings.swap_remove(at).1.expect("the wallet's reading")
}

fn operation(value: serde_json::Value) -> Operation {
    serde_json::from_value(value).expect("a valid operation")
}

/// What the wallet of `provider` answers to a deposit of `amount` of `asset` for `order` at `node`.
fn deposit_answer(
    s: &mut Signed,
    provider: &str,
    node: &str,
    asset: &str,
    order: &str,
    amount: &str,
) -> ResultBody {
    deposit_under(
        s,
        provider,
        &format!("tx-{order}-{amount}-{node}-{asset}"),
        (node, asset),
        order,
        amount,
    )
}

/// What the wallet of `provider` answers to a deposit under `transaction`.
fn deposit_under(
    s: &mut Signed,
    provider: &str,
    transaction: &str,
    (node, asset): (&str, &str),
    order: &str,
    amount: &str,
) -> ResultBody {
    use rutent_prov::holding::wallet::Operator as _;
    let statement = TestOperator.statement(operation(json!({
        "kind": "deposit",
        "transaction": transaction,
        "provider": provider,
        "origin": node,
        "destination": { "network": provider },
        "asset": asset,
        "amount": amount,
        "dry_run": false,
        "inputs": { "order": order },
    })));
    match s.platform.handle(provider, &statement) {
        Handled::Answered(result) => result.statement,
        Handled::Refused(why) => panic!("the platform refused the deposit: {why:?}"),
    }
}

// verifies: REQ-CAT-23, REQ-MDL-1
#[test]
fn operator_registers_a_plain_wallet_as_a_nodes_holding_account() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    assert!(s.catalogue.nodes().holding("polygon").is_none());

    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("the operator registers the wallet");

    let account = s.catalogue.nodes().holding("polygon").expect("registered");
    assert_eq!(account.reference, POLYGON_WALLET);
    assert_eq!(account.source, HoldingSource::Operator);

    // The wallet is the account: value landing at the node is recorded by it, and read back as its reading.
    holdings
        .land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "100",
        )
        .expect("the wallet takes the value");
    holdings
        .land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-2",
            "50",
        )
        .expect("the wallet takes the value");
    let reading = read(&mut s, &mut holdings, "polygon");
    assert_eq!(reading.node, "polygon");
    assert_eq!(reading.asset, "USDC");
    assert_eq!(reading.balance, 150);
    assert_eq!(reading.source, BalanceSource::Module);
    assert_eq!(reconcile(&reading), Ok(Reconciliation::Matches));
    let held: Vec<(&str, u128)> = reading
        .held
        .iter()
        .map(|h| (h.order.as_str(), h.amount))
        .collect();
    assert_eq!(held, [("o-1", 100), ("o-2", 50)]);
}

// verifies: REQ-CAT-23, REQ-MDL-1
#[test]
fn wallet_that_does_not_run_is_not_registered_and_neither_is_a_node_the_operator_does_not_list() {
    let mut s = Signed::new();
    support::publish(&mut s, ETHEREUM_WALLET);
    let mut holdings = Holdings::default();

    // Never admitted.
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        ),
        Err(RegisterError::NotRunning(POLYGON_WALLET.to_owned()))
    );

    // Admitted, but waiting for its fresh acceptance: it doesn't run.
    let admitted = admit_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    assert!(matches!(&admitted, Admitted::Artefact(a) if a.acceptance.accepted.is_none()));
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        ),
        Err(RegisterError::NotRunning(POLYGON_WALLET.to_owned()))
    );

    // Its assertion doesn't verify, so it was never admitted (signed with the statements key).
    let (declaration, binaries) = support::wallet_release(ETHEREUM_WALLET, "1.0.0");
    let wrongly_signed = signed::assertion(
        &declaration,
        &binaries,
        &signed::catalogue_support::statements_key(ETHEREUM_WALLET),
    );
    assert!(matches!(
        s.admit(&wrongly_signed, &binaries),
        Admitted::Unverified(Unverified::Signature(_))
    ));
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            ETHEREUM_WALLET,
            "USDC",
            "polygon-holding",
        ),
        Err(RegisterError::NotRunning(ETHEREUM_WALLET.to_owned()))
    );

    // A running wallet at a node the operator doesn't list as public.
    run_wallet(&mut s, ETHEREUM_WALLET, "1.0.0");
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "unlisted",
            ETHEREUM_WALLET,
            "USDC",
            "unlisted-holding",
        ),
        Err(RegisterError::Node(NodeError::NotPublic("unlisted".into())))
    );
    for node in ["polygon", "unlisted"] {
        assert!(s.catalogue.nodes().holding(node).is_none(), "{node}");
        assert!(holdings.account(node).is_none(), "{node}");
    }
}

// verifies: REQ-CAT-23
#[test]
fn wallet_answers_in_the_contracts_types_and_checks_a_balance_for_an_order() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");

    let ResultBody::Deposit(result) =
        deposit_answer(&mut s, POLYGON_WALLET, "polygon", "USDC", "o-1", "100")
    else {
        panic!("not a deposit's result");
    };
    let ReserveMovementOutcome::Succeeded(settled) = result.outcome else {
        panic!("the deposit didn't succeed");
    };
    assert_eq!(
        (settled.amount_in.as_str(), settled.amount_out.as_str()),
        ("100", "100")
    );
    assert_eq!(settled.fee.amount, "0");

    assert!(covers(&mut s, POLYGON_WALLET, "USDC", "o-1", 100));
    assert!(!covers(&mut s, POLYGON_WALLET, "USDC", "o-1", 101));
    assert!(
        !covers(&mut s, POLYGON_WALLET, "USDC", "o-2", 1),
        "an order that landed nothing holds nothing"
    );
}

// verifies: REQ-CAT-23, INV-1
#[test]
fn wallet_refuses_another_asset_or_node_and_a_bad_amount_and_holds_nothing_for_them() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    holdings
        .land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "100",
        )
        .expect("lands");

    // The host binds the account to its asset and node before it asks the wallet anything.
    let sent = s.platform.operations_received(POLYGON_WALLET);
    assert_eq!(
        holdings.land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "EURC",
            "o-1",
            "5"
        ),
        Err(WalletError::Holding(HoldingError::WrongAsset {
            expected: "USDC".into(),
            found: "EURC".into()
        }))
    );
    for bad in [
        "0",
        "-5",
        "05",
        "1.5",
        "",
        "abc",
        "340282366920938463463374607431768211456",
    ] {
        assert!(
            matches!(
                holdings.land(
                    &mut s.platform,
                    &TestOperator,
                    "polygon",
                    "USDC",
                    "o-1",
                    bad
                ),
                Err(WalletError::Holding(
                    HoldingError::BadAmount(_) | HoldingError::ZeroAmount
                ))
            ),
            "{bad:?} was taken"
        );
    }
    assert_eq!(
        s.platform.operations_received(POLYGON_WALLET),
        sent,
        "nothing was asked of the wallet"
    );

    // The wallet binds itself too: asked directly, it refuses another asset and another node.
    for (node, asset) in [("polygon", "EURC"), ("ethereum", "USDC")] {
        let ResultBody::Deposit(result) =
            deposit_answer(&mut s, POLYGON_WALLET, node, asset, "o-9", "5")
        else {
            panic!("not a deposit's result");
        };
        assert!(
            matches!(result.outcome, ReserveMovementOutcome::Refused(_)),
            "{node} {asset}"
        );
    }
    let reading = read(&mut s, &mut holdings, "polygon");
    assert_eq!((reading.balance, reading.held.len()), (100, 1));

    // Nor does it release what an order doesn't hold, asked directly: the order holds 100, and 101 is refused. An
    // order the wallet has no record of is not refused but not known (`T-016-05`).
    use rutent_prov::holding::wallet::Operator as _;
    for (order, amount) in [("o-1", "101"), ("o-9", "1")] {
        let statement = TestOperator.statement(operation(json!({
            "kind": "withdrawal",
            "transaction": format!("tx-out-{order}"),
            "provider": POLYGON_WALLET,
            "origin": { "network": POLYGON_WALLET },
            "destination": "polygon",
            "asset": "USDC",
            "amount": amount,
            "dry_run": false,
            "inputs": { "order": order },
        })));
        let Handled::Answered(result) = s.platform.handle(POLYGON_WALLET, &statement) else {
            panic!("not answered");
        };
        let ResultBody::Withdrawal(result) = result.statement else {
            panic!("not a withdrawal's result");
        };
        let expected_refused = order == "o-1";
        assert!(
            if expected_refused {
                matches!(result.outcome, ReserveMovementOutcome::Refused(_))
            } else {
                matches!(result.outcome, ReserveMovementOutcome::Unknown(_))
            },
            "{order}: {:?}",
            result.outcome
        );
    }
    // The answers changed nothing in the wallet: what o-1 landed can still all be released.
    holdings
        .release(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "100",
        )
        .expect("o-1 releases all it landed, so the wallet's own record still holds it");
}

// verifies: REQ-CAT-23, INV-1
#[test]
fn release_above_what_an_order_holds_is_refused_and_changes_nothing() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    holdings
        .land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "100",
        )
        .expect("lands");

    assert!(matches!(
        holdings.release(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "101"
        ),
        Err(WalletError::Holding(HoldingError::ReleaseExceedsHeld {
            held: 100,
            asked: 101,
            ..
        }))
    ));
    assert!(
        holdings
            .release(
                &mut s.platform,
                &TestOperator,
                "polygon",
                "USDC",
                "o-2",
                "1"
            )
            .is_err()
    );
    let reading = read(&mut s, &mut holdings, "polygon");
    assert_eq!(reading.balance, 100);

    // A release within what the order holds goes through, and leaves the rest.
    holdings
        .release(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "40",
        )
        .expect("releases part");
    let reading = read(&mut s, &mut holdings, "polygon");
    assert_eq!((reading.balance, reading.held[0].amount), (60, 60));
}

// verifies: REQ-AUD-15, INV-1
#[test]
fn account_whose_wallet_lost_its_record_is_read_short_of_what_the_host_attributed() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    for (order, amount) in [("o-1", "100"), ("o-2", "50")] {
        holdings
            .land(
                &mut s.platform,
                &TestOperator,
                "polygon",
                "USDC",
                order,
                amount,
            )
            .expect("lands");
    }
    let whole = read(&mut s, &mut holdings, "polygon");
    assert_eq!(
        (whole.balance, reconcile(&whole)),
        (150, Ok(Reconciliation::Matches))
    );

    // The provider's process restarts, and the wallet's record, which lives in its instance, is gone. The host
    // still attributes 150 to two orders; the balance is read from the wallet, which now holds nothing.
    assert!(s.platform.restart(POLYGON_WALLET));
    let reading = read(&mut s, &mut holdings, "polygon");
    assert_eq!(reading.balance, 0);
    assert_eq!(reading.source, BalanceSource::Module);
    let held: Vec<(&str, u128)> = reading
        .held
        .iter()
        .map(|h| (h.order.as_str(), h.amount))
        .collect();
    assert_eq!(held, [("o-1", 100), ("o-2", 50)]);
    let Ok(Reconciliation::Differs(difference)) = reconcile(&reading) else {
        panic!("the lost value wasn't raised");
    };
    assert!(
        matches!(difference, Difference::Short { by: 150, .. }),
        "{difference:?}"
    );
    assert_eq!(difference.node(), "polygon");
}

// verifies: REQ-AUD-15
#[test]
fn account_whose_wallet_cannot_be_read_shows_its_failure_and_not_a_missing_account() {
    let mut s = Signed::new();
    support::publish(&mut s, ETHEREUM_WALLET);
    s.catalogue
        .add_public_node("ethereum")
        .expect("a public node");
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    run_wallet(&mut s, ETHEREUM_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "ethereum",
            ETHEREUM_WALLET,
            "USDC",
            "ethereum-holding",
        )
        .expect("registered");

    // One wallet's process is stopped: its account is still listed, with the reason it could not be read.
    assert!(s.platform.kill(ETHEREUM_WALLET));
    let readings = holdings.readings(&mut s.platform, &TestOperator);
    let nodes: Vec<&str> = readings.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(nodes, ["ethereum", "polygon"]);
    assert!(
        matches!(readings[0].1, Err(WalletError::NotAnswered(_))),
        "{:?}",
        readings[0].1
    );
    assert!(readings[1].1.is_ok());
}

// verifies: REQ-CAT-23
#[test]
fn registering_is_refused_for_a_taken_node_a_taken_wallet_a_blank_asset_and_a_private_node() {
    let mut s = Signed::new();
    support::publish(&mut s, ETHEREUM_WALLET);
    s.catalogue
        .add_public_node("ethereum")
        .expect("a public node");
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    run_wallet(&mut s, ETHEREUM_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");

    // The node already has an account; the wallet is already another node's; the asset is blank.
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            ETHEREUM_WALLET,
            "USDC",
            "polygon-holding",
        ),
        Err(RegisterError::NodeTaken("polygon".into()))
    );
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "ethereum",
            POLYGON_WALLET,
            "USDC",
            "ethereum-holding",
        ),
        Err(RegisterError::WalletTaken {
            provider: POLYGON_WALLET.into(),
            node: "polygon".into()
        })
    );
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            "ethereum",
            ETHEREUM_WALLET,
            "  ",
            "ethereum-holding",
        ),
        Err(RegisterError::BlankAsset)
    );
    // A private node, one a provider declares, is never the operator's to give an account (`REQ-CAT-23`).
    let private = signed::catalogue_support::ramp_advertisement().private_nodes[0].clone();
    assert!(!s.catalogue.nodes().is_public(&private));
    assert_eq!(
        holdings.register(
            &mut s.catalogue,
            &s.platform,
            &private,
            ETHEREUM_WALLET,
            "USDC",
            &format!("{}-holding", private),
        ),
        Err(RegisterError::Node(NodeError::NotPublic(private.clone())))
    );
    for node in ["ethereum", private.as_str()] {
        assert!(s.catalogue.nodes().holding(node).is_none(), "{node}");
        assert!(holdings.account(node).is_none(), "{node}");
    }
}

// verifies: REQ-CAT-23, INV-1
#[test]
fn wallet_whose_first_operation_was_refused_is_not_fixed_to_its_node_and_asset() {
    use rutent_prov::holding::wallet::Operator as _;
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    // A release of what nothing holds, at another node and in another asset: the wallet has no record of the order
    // (not known, `T-016-05`), and it must fix nothing.
    let statement = TestOperator.statement(operation(json!({
        "kind": "withdrawal",
        "transaction": "tx-first",
        "provider": POLYGON_WALLET,
        "origin": { "network": POLYGON_WALLET },
        "destination": "ethereum",
        "asset": "EURC",
        "amount": "5",
        "dry_run": false,
        "inputs": { "order": "o-1" },
    })));
    let Handled::Answered(result) = s.platform.handle(POLYGON_WALLET, &statement) else {
        panic!("not answered");
    };
    let ResultBody::Withdrawal(result) = result.statement else {
        panic!("not a withdrawal's result");
    };
    assert!(matches!(result.outcome, ReserveMovementOutcome::Unknown(_)));
    // The wallet's first real operation is still free to name the node and asset it is for.
    let ResultBody::Deposit(result) =
        deposit_answer(&mut s, POLYGON_WALLET, "polygon", "USDC", "o-1", "10")
    else {
        panic!("not a deposit's result");
    };
    assert!(matches!(
        result.outcome,
        ReserveMovementOutcome::Succeeded(_)
    ));
}

// verifies: INV-5
#[test]
fn value_between_segments_rests_only_in_a_nodes_holding_account() {
    // Two public nodes with a wallet each, a third public node with none, and a fourth the operator doesn't list.
    let mut s = Signed::new();
    s.catalogue
        .add_public_node("ethereum")
        .expect("a public node");
    s.catalogue
        .add_public_node("stellar")
        .expect("a public node");
    support::publish(&mut s, ETHEREUM_WALLET);
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    run_wallet(&mut s, ETHEREUM_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "ethereum",
            ETHEREUM_WALLET,
            "USDC",
            "ethereum-holding",
        )
        .expect("registered");

    let nodes = ["polygon", "ethereum", "stellar", "unlisted"];
    let orders = ["o-1", "o-2", "o-3", "o-4", "o-5"];
    // The model: what each registered node's wallet holds for each order, and what the cases moved in and out. The
    // run is one evolving history, as value at a node is: each case is one step of it, drawn from its seed.
    let mut model: std::collections::BTreeMap<(&str, &str), u128> = Default::default();
    let (mut landed, mut released) = (0u128, 0u128);
    let (mut refused_landings, mut accepted_landings) = (0u64, 0u64);

    for case in 0..CASES {
        let mut rng = Rng::new(case);
        let node = nodes[rng.below(nodes.len() as u64) as usize];
        let order = orders[rng.below(orders.len() as u64) as usize];
        let amount = 1 + rng.below(1_000) as u128;
        let registered = matches!(node, "polygon" | "ethereum");
        let before = holdings.attributions();

        match rng.below(4) {
            // Value lands at a node.
            0 | 1 => {
                let outcome = holdings.land(
                    &mut s.platform,
                    &TestOperator,
                    node,
                    "USDC",
                    order,
                    &amount.to_string(),
                );
                if registered {
                    outcome.unwrap_or_else(|e| panic!("case {case}: a landing was refused: {e:?}"));
                    *model.entry((node, order)).or_default() += amount;
                    landed += amount;
                    accepted_landings += 1;
                } else {
                    // A node with no holding account takes no value (`REQ-CAT-23`): there is nowhere for it to rest.
                    assert_eq!(
                        outcome,
                        Err(WalletError::NoHoldingAccount(node.to_owned())),
                        "case {case}: value landed at {node}"
                    );
                    assert_eq!(
                        holdings.attributions(),
                        before,
                        "case {case}: a refusal changed a record"
                    );
                    refused_landings += 1;
                }
            }
            // Value leaves for an order, up to what it holds there (or a little more).
            2 => {
                let held = model.get(&(node, order)).copied().unwrap_or(0);
                let ask = if rng.chance(3) {
                    held + 1
                } else {
                    held.min(amount)
                };
                let outcome = holdings.release(
                    &mut s.platform,
                    &TestOperator,
                    node,
                    "USDC",
                    order,
                    &ask.to_string(),
                );
                if ask > 0 && ask <= held {
                    outcome.unwrap_or_else(|e| panic!("case {case}: a release was refused: {e:?}"));
                    let left = held - ask;
                    if left == 0 {
                        model.remove(&(node, order));
                    } else {
                        model.insert((node, order), left);
                    }
                    released += ask;
                } else {
                    assert!(
                        outcome.is_err(),
                        "case {case}: {ask} left an order holding {held}"
                    );
                    assert_eq!(
                        holdings.attributions(),
                        before,
                        "case {case}: a refusal changed a record"
                    );
                }
            }
            // Another asset lands, or a landing names a node it doesn't belong to: refused, nothing changes.
            _ => {
                let outcome = holdings.land(
                    &mut s.platform,
                    &TestOperator,
                    node,
                    "EURC",
                    order,
                    &amount.to_string(),
                );
                assert!(
                    outcome.is_err(),
                    "case {case}: another asset landed at {node}"
                );
                assert_eq!(
                    holdings.attributions(),
                    before,
                    "case {case}: a refusal changed a record"
                );
            }
        }

        // The wallet's own word, asked of the wallet and not read from the host's record: the order this step
        // touched at a registered node holds what the model says, and not one unit more.
        if registered {
            let provider = if node == "polygon" {
                POLYGON_WALLET
            } else {
                ETHEREUM_WALLET
            };
            let model_held = model.get(&(node, order)).copied().unwrap_or(0);
            assert!(
                covers(&mut s, provider, "USDC", order, model_held),
                "case {case}: the wallet at {node} doesn't cover {model_held} for {order}"
            );
            assert!(
                !covers(&mut s, provider, "USDC", order, model_held + 1),
                "case {case}: the wallet at {node} covers more than {model_held} for {order}"
            );
        }

        // After every step: each registered account holds exactly what the model says, per order, its balance is
        // the sum, and so every unit that landed and hasn't left rests in a holding account. rutent's own position,
        // what came in less what left less what rests in the accounts, is empty.
        let readings: Vec<HoldingReading> = holdings
            .readings(&mut s.platform, &TestOperator)
            .into_iter()
            .map(|(node, reading)| reading.unwrap_or_else(|e| panic!("case {case}: {node}: {e:?}")))
            .collect();
        let mut resting = 0u128;
        for reading in &readings {
            assert_eq!(
                reconcile(reading),
                Ok(Reconciliation::Matches),
                "case {case}"
            );
            for held in &reading.held {
                assert_eq!(
                    model.get(&(reading.node.as_str(), held.order.as_str())),
                    Some(&held.amount),
                    "case {case}: {} holds a different amount for {}",
                    reading.node,
                    held.order
                );
            }
            let expected: u128 = model
                .iter()
                .filter(|((n, _), _)| *n == reading.node)
                .map(|(_, a)| a)
                .sum();
            assert_eq!(reading.balance, expected, "case {case}: {}", reading.node);
            resting += reading.balance;
        }
        assert!(
            readings.len() == 2,
            "case {case}: only the registered nodes have accounts"
        );
        assert_eq!(
            landed - released - resting,
            0,
            "case {case}: rutent's own position isn't empty"
        );
    }
    // The refusal branch and the landing branch were both drawn.
    assert!(accepted_landings > 50, "only {accepted_landings} landings");
    assert!(
        refused_landings > 20,
        "only {refused_landings} refused landings"
    );
}

/// What the wallet of `provider` answers to a withdrawal of `amount` of `asset` for `order` at `node`, asked
/// directly of the wallet, so the host's own record doesn't answer first.
fn withdrawal_answer(
    s: &mut Signed,
    provider: &str,
    node: &str,
    asset: &str,
    order: &str,
    amount: &str,
) -> ReserveMovementOutcome {
    use rutent_prov::holding::wallet::Operator as _;
    let statement = TestOperator.statement(operation(json!({
        "kind": "withdrawal",
        "transaction": format!("wd-{order}-{amount}"),
        "provider": provider,
        "origin": { "network": provider },
        "destination": node,
        "asset": asset,
        "amount": amount,
        "dry_run": false,
        "inputs": { "order": order },
    })));
    match s.platform.handle(provider, &statement) {
        Handled::Answered(result) => match result.statement {
            ResultBody::Withdrawal(r) => r.outcome,
            other => panic!("not a withdrawal's result: {other:?}"),
        },
        Handled::Refused(why) => panic!("the platform refused the withdrawal: {why:?}"),
    }
}

// verifies: REQ-ORD-43
#[test]
fn release_the_wallet_holds_no_record_of_is_not_known_never_refused() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    for (order, amount) in [("o-1", "100"), ("o-2", "50")] {
        holdings
            .land(
                &mut s.platform,
                &TestOperator,
                "polygon",
                "USDC",
                order,
                amount,
            )
            .expect("lands");
    }
    // The wallet's word attributes every order it holds.
    assert!(covers(&mut s, POLYGON_WALLET, "USDC", "o-1", 100));
    assert!(!covers(&mut s, POLYGON_WALLET, "USDC", "o-1", 101));
    assert!(covers(&mut s, POLYGON_WALLET, "USDC", "o-2", 50));

    // The wallet's process restarts: its record is gone. A release is no refusal: the wallet doesn't know the order,
    // and says so, so that Core lands what the log holds before it releases.
    assert!(s.platform.restart(POLYGON_WALLET));
    for order in ["o-1", "o-3"] {
        assert!(
            matches!(
                withdrawal_answer(&mut s, POLYGON_WALLET, "polygon", "USDC", order, "10"),
                ReserveMovementOutcome::Unknown(_)
            ),
            "{order}: a release with no record behind it was not answered not known"
        );
    }
    assert_eq!(
        holdings.release(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "10"
        ),
        Err(WalletError::NotKnown),
    );
    // Its attribution is empty as well, so the shortfall shows to whoever asks per order.
    assert!(!covers(&mut s, POLYGON_WALLET, "USDC", "o-1", 100));
    assert!(!covers(&mut s, POLYGON_WALLET, "USDC", "o-2", 50));

    // Landed again from the log, the order is known: a release above what it holds is then refused, a release within
    // it goes through, and the order the log put back is the only one the wallet holds.
    deposit_under(
        &mut s,
        POLYGON_WALLET,
        "re-land-o-1",
        ("polygon", "USDC"),
        "o-1",
        "100",
    );
    assert!(matches!(
        withdrawal_answer(&mut s, POLYGON_WALLET, "polygon", "USDC", "o-1", "101"),
        ReserveMovementOutcome::Refused(_)
    ));
    assert!(matches!(
        withdrawal_answer(&mut s, POLYGON_WALLET, "polygon", "USDC", "o-1", "40"),
        ReserveMovementOutcome::Succeeded(_)
    ));
    assert!(covers(&mut s, POLYGON_WALLET, "USDC", "o-1", 60));
    assert!(!covers(&mut s, POLYGON_WALLET, "USDC", "o-2", 1));
}

/// The wallet's own answer for each order it holds attributes that order's value: asked per order
/// (`balance_verification`, a search over the amount), it says it holds what the host attributes to the order, no more,
/// and the account's balance is the sum of those. After its module restarts, it attributes nothing to either order,
/// which is what a reopened Core reads before it lands anything again (`INV-1`, `REQ-CAT-23`, `T-020-46`).
// verifies: INV-1, REQ-CAT-23
#[test]
fn wallets_balance_answer_attributes_every_order_it_holds() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    let held = [("o-1", 100u128), ("o-2", 50u128)];
    for (order, amount) in held {
        holdings
            .land(
                &mut s.platform,
                &TestOperator,
                "polygon",
                "USDC",
                order,
                &amount.to_string(),
            )
            .expect("lands");
    }
    for (order, amount) in held {
        assert_eq!(
            holdings
                .held_by_wallet(
                    &mut s.platform,
                    &TestOperator,
                    "polygon",
                    order,
                    1_000,
                    &format!("ask-{order}"),
                )
                .expect("the wallet answers"),
            amount,
            "{order}: the wallet attributes the order's value"
        );
    }
    let reading = read(&mut s, &mut holdings, "polygon");
    assert_eq!(reading.balance, held.iter().map(|(_, a)| a).sum::<u128>());
    assert!(s.platform.restart(POLYGON_WALLET));
    for (order, _) in held {
        assert_eq!(
            holdings
                .held_by_wallet(
                    &mut s.platform,
                    &TestOperator,
                    "polygon",
                    order,
                    1_000,
                    &format!("again-{order}"),
                )
                .expect("the wallet answers"),
            0,
            "{order}: its record went with the module"
        );
    }
}

/// The transaction a restore goes under is derived, never drawn (`T-020-46`): the same for an order at a node while the
/// wallet's module runs in one process, so a retry is a repeat, and another once the module restarted, so a restore
/// after a restart never goes under one an earlier process took, whatever Core process asks. Nothing of it is in the
/// log, and a Core that reopened draws no fresh identifier for it.
// verifies: INV-1, REQ-ORD-43
#[test]
fn restore_transaction_is_new_for_each_process_of_the_wallets_module() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    let first = holdings
        .restore_transaction(&s.platform, "polygon", "o-1")
        .expect("the module runs");
    assert_eq!(
        holdings.restore_transaction(&s.platform, "polygon", "o-1"),
        Some(first.clone()),
        "the same in the same process"
    );
    assert_ne!(
        holdings.restore_transaction(&s.platform, "polygon", "o-2"),
        Some(first.clone()),
        "another order's is its own"
    );
    assert!(s.platform.restart(POLYGON_WALLET));
    let after = holdings
        .restore_transaction(&s.platform, "polygon", "o-1")
        .expect("the module runs again");
    assert_ne!(after, first, "a new process, a new transaction");
    assert!(
        holdings
            .restore_transaction(&s.platform, "no-such-node", "o-1")
            .is_none()
    );
}

/// An account opened again after the host and its platform restarted takes up the host's transactions after the highest
/// the platform's record knows of, however many numbers before it were drawn and never reached the platform
/// (`T-024-21`, `INV-8`): one landing taken, twenty refused before anything of them ran (the wallet's statement key
/// unavailable, so the record knows none of them), one more taken, and after the restart the next landing goes under
/// the number after the last taken, never one the record holds.
// verifies: INV-8, REQ-ORD-43
#[test]
fn reopened_account_takes_up_its_transactions_after_the_highest_the_record_knows() {
    let record = rutent_prov::module::record::MemoryRecord::new();
    let mut s = Signed::on(Box::new(record.clone()), common::TestWorld::default());
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    let land = |s: &mut Signed, holdings: &mut Holdings, amount: &str| {
        holdings.land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            amount,
        )
    };
    land(&mut s, &mut holdings, "100").expect("the first landing");
    s.platform.world.make_key_store_unavailable(POLYGON_WALLET);
    for _ in 0..20 {
        assert!(
            land(&mut s, &mut holdings, "1").is_err(),
            "refused: the wallet's statement key is unavailable"
        );
    }
    s.platform.world.make_key_store_available(POLYGON_WALLET);
    land(&mut s, &mut holdings, "50").expect("the last landing before the restart");
    let last = format!("{POLYGON_WALLET}-deposit-22");
    assert!(
        s.platform.carries(&last),
        "the last landing went under {last}"
    );

    // The host and its platform restart: nothing of the host's memory goes on.
    let world = std::mem::take(&mut s.platform.world);
    drop(s);
    let mut s = Signed::on(Box::new(record), world);
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut holdings = Holdings::default();
    holdings.reopen_account(&s.platform, "polygon", "USDC", POLYGON_WALLET);
    land(&mut s, &mut holdings, "10").expect("a landing after the restart");
    let next = format!("{POLYGON_WALLET}-deposit-23");
    assert!(
        s.platform.carries(&next),
        "the landing after the restart went under {next}, after the highest the record knows"
    );
}

/// A host that restarted restores what the log holds for an order in a wallet that still holds it (`T-024-21`): the
/// wallet is asked, nothing is landed again, and the host's attribution, empty on the reopened account, is raised to
/// the log's figure, so the order's value is the host's again and never twice.
// verifies: INV-1, REQ-ORD-43
#[test]
fn restore_on_a_reopened_account_attributes_what_the_wallet_still_holds() {
    let mut s = Signed::new();
    run_wallet(&mut s, POLYGON_WALLET, "1.0.0");
    let mut before = Holdings::default();
    before
        .register(
            &mut s.catalogue,
            &s.platform,
            "polygon",
            POLYGON_WALLET,
            "USDC",
            "polygon-holding",
        )
        .expect("registered");
    before
        .land(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "USDC",
            "o-1",
            "100",
        )
        .expect("landed");
    // The host opened again on the same platform: its attribution is empty.
    let mut holdings = Holdings::default();
    holdings.reopen_account(&s.platform, "polygon", "USDC", POLYGON_WALLET);
    assert_eq!(
        holdings.attributions(),
        [("polygon".to_owned(), Vec::new())]
    );
    let landed = holdings
        .restore(
            &mut s.platform,
            &TestOperator,
            "polygon",
            "o-1",
            "100",
            "restore-o-1",
        )
        .expect("restored");
    assert_eq!(landed, 0, "the wallet still holds it: nothing landed again");
    let held: Vec<(String, u128)> = holdings
        .attributions()
        .into_iter()
        .flat_map(|(_, held)| held)
        .map(|h| (h.order, h.amount))
        .collect();
    assert_eq!(
        held,
        [("o-1".to_owned(), 100)],
        "attributed at the log's figure, once"
    );
}
