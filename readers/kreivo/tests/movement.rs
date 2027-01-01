//! The `movement_of` matching rules (`T-031-02` part 5, `T-031-09`) over fake finalised transfers.

use rutent_contracts::provider_role::PublicTransaction;
use rutent_contracts::reader::{Answered, MOST_CANDIDATES};
use rutent_contracts::router_api::{Amount, Id};
use rutent_reader_kreivo::movement::{Ask, Kind, Transfer, movement_id, movement_of};

fn id(s: &str) -> Id {
    Id::new(s).unwrap()
}
fn amount(s: &str) -> Amount {
    Amount::new(s).unwrap()
}
fn hash(n: u8) -> String {
    format!("0x{}", format!("{n:02x}").repeat(32))
}

fn transfer(event: u32, tx: u8, position: u32, amt: &str, from: &str, to: &str) -> Transfer {
    Transfer {
        kind: Kind::Transferred,
        id: movement_id(100, tx.into(), event).unwrap(),
        transaction: hash(tx),
        position,
        asset: id("100"),
        amount: amount(amt),
        from: Some(id(from)),
        to: Some(id(to)),
    }
}

fn report(tx: u8, position: Option<u32>) -> PublicTransaction {
    PublicTransaction {
        hash: hash(tx),
        log_position: position,
    }
}

fn answer(ask: &Ask<'_>, transfers: &[Transfer]) -> (Option<String>, Option<Vec<String>>, bool) {
    match movement_of(ask, transfers) {
        Answered::MovementOf {
            movement,
            ambiguous,
        } => (
            movement.map(|m| m.id.as_str().to_owned()),
            ambiguous
                .as_ref()
                .map(|a| a.candidates.iter().map(|c| c.as_str().to_owned()).collect()),
            ambiguous.is_some_and(|a| a.more),
        ),
        other => panic!("not a movement_of answer: {other:?}"),
    }
}

// verifies: DEC-28
#[test]
fn a_movement_id_has_one_spelling() {
    assert_eq!(
        movement_id(41816076, 3, 7).unwrap().as_str(),
        "41816076-3-7"
    );
}

// verifies: DEC-28
#[test]
fn a_reported_transaction_ties_its_one_matching_transfer() {
    let ts = [
        transfer(1, 1, 0, "500", "holding", "alice"),
        transfer(2, 2, 0, "500", "holding", "alice"),
    ];
    let (to, from, asset, amt) = (id("alice"), id("holding"), id("100"), amount("500"));
    let r = report(2, None);
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: Some(&from),
        reported: Some(&r),
    };
    assert_eq!(answer(&ask, &ts).0.as_deref(), Some("100-2-2"));
}

// verifies: DEC-28
#[test]
fn a_reported_transfer_may_carry_more_than_asked_but_never_less() {
    let ts = [transfer(1, 1, 0, "600", "holding", "alice")];
    let (asset, r) = (id("100"), report(1, None));
    let (more, exact) = (amount("500"), amount("700"));
    let enough = Ask {
        asset: &asset,
        amount: &more,
        to: None,
        from: None,
        reported: Some(&r),
    };
    assert!(answer(&enough, &ts).0.is_some());
    let too_much = Ask {
        amount: &exact,
        ..enough
    };
    assert_eq!(answer(&too_much, &ts), (None, None, false));
}

// verifies: DEC-28
#[test]
fn a_reported_transaction_that_does_not_verify_never_falls_back_to_the_search() {
    // The stranger's transfer matches the addresses and amount exactly, but the provider named another transaction.
    let ts = [transfer(1, 1, 0, "500", "holding", "alice")];
    let (to, from, asset, amt) = (id("alice"), id("holding"), id("100"), amount("500"));
    let r = report(9, None);
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: Some(&from),
        reported: Some(&r),
    };
    assert_eq!(answer(&ask, &ts), (None, None, false));
}

// verifies: DEC-28
#[test]
fn a_reported_transfer_to_another_address_or_asset_is_not_the_movement() {
    let ts = [transfer(1, 1, 0, "500", "holding", "bob")];
    let (to, asset, amt) = (id("alice"), id("100"), amount("500"));
    let r = report(1, None);
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: None,
        reported: Some(&r),
    };
    assert_eq!(answer(&ask, &ts), (None, None, false));
    let other = id("200");
    let ask = Ask {
        asset: &other,
        amount: &amt,
        to: None,
        from: None,
        reported: Some(&r),
    };
    assert_eq!(answer(&ask, &ts), (None, None, false));
}

// verifies: DEC-28
#[test]
fn a_log_position_picks_one_transfer_of_a_transaction_and_its_absence_leaves_it_ambiguous() {
    let ts = [
        transfer(1, 1, 0, "500", "holding", "alice"),
        transfer(2, 1, 1, "500", "holding", "alice"),
    ];
    let (asset, amt) = (id("100"), amount("500"));
    let at = report(1, Some(1));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: None,
        from: None,
        reported: Some(&at),
    };
    assert_eq!(answer(&ask, &ts).0.as_deref(), Some("100-1-2"));
    let none = report(1, None);
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: None,
        from: None,
        reported: Some(&none),
    };
    assert_eq!(
        answer(&ask, &ts),
        (None, Some(vec!["100-1-1".into(), "100-1-2".into()]), false)
    );
}

// verifies: DEC-28
#[test]
fn without_a_report_the_one_exact_transfer_between_both_addresses_is_the_movement() {
    let ts = [
        transfer(1, 1, 0, "499", "holding", "alice"),
        transfer(2, 2, 0, "500", "holding", "alice"),
        transfer(3, 3, 0, "500", "stranger", "alice"),
    ];
    let (to, from, asset, amt) = (id("alice"), id("holding"), id("100"), amount("500"));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: Some(&from),
        reported: None,
    };
    assert_eq!(answer(&ask, &ts).0.as_deref(), Some("100-2-2"));
}

// verifies: DEC-28
#[test]
fn without_a_report_two_equal_transfers_are_ambiguous_and_none_is_none() {
    let ts = [
        transfer(1, 1, 0, "500", "holding", "alice"),
        transfer(2, 2, 0, "500", "holding", "alice"),
    ];
    let (to, from, asset, amt) = (id("alice"), id("holding"), id("100"), amount("500"));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: Some(&from),
        reported: None,
    };
    assert_eq!(
        answer(&ask, &ts),
        (None, Some(vec!["100-1-1".into(), "100-2-2".into()]), false)
    );
    assert_eq!(answer(&ask, &[]), (None, None, false));
}

// verifies: DEC-28
#[test]
fn without_a_report_one_address_alone_never_searches() {
    let ts = [transfer(1, 1, 0, "500", "holding", "alice")];
    let (to, asset, amt) = (id("alice"), id("100"), amount("500"));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: None,
        reported: None,
    };
    // An invalid question is unreadable, never "no movement".
    assert!(matches!(
        movement_of(&ask, &ts),
        Answered::Unreadable { .. }
    ));
}

// verifies: DEC-28
#[test]
fn an_ambiguous_answer_names_at_most_the_cap_and_says_there_are_more() {
    let ts: Vec<Transfer> = (0..MOST_CANDIDATES as u32 + 3)
        .map(|n| transfer(n, n as u8, 0, "500", "holding", "alice"))
        .collect();
    let (to, from, asset, amt) = (id("alice"), id("holding"), id("100"), amount("500"));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: Some(&to),
        from: Some(&from),
        reported: None,
    };
    let (movement, candidates, more) = answer(&ask, &ts);
    assert_eq!(movement, None);
    assert_eq!(candidates.unwrap().len(), MOST_CANDIDATES);
    assert!(more);
}

// verifies: DEC-28
#[test]
fn a_log_position_counts_every_event_of_the_extrinsic_not_only_its_transfers() {
    // Events 0 to 2 of the extrinsic are not transfers (fees, say); the transfer is its event 3.
    let ts = [transfer(7, 1, 3, "500", "holding", "alice")];
    let (asset, amt) = (id("100"), amount("500"));
    let third = report(1, Some(3));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: None,
        from: None,
        reported: Some(&third),
    };
    assert_eq!(answer(&ask, &ts).0.as_deref(), Some("100-1-7"));
    // Counted among the transfers alone it would be position 0, which is not where the event is.
    let first = report(1, Some(0));
    let ask = Ask {
        reported: Some(&first),
        ..ask
    };
    assert_eq!(answer(&ask, &ts), (None, None, false));
}

// verifies: DEC-28
#[test]
fn a_reported_burn_is_tied_to_the_burned_account_and_a_search_never_finds_a_mint_or_burn() {
    let mut burn = transfer(1, 1, 0, "500", "holding", "unused");
    burn.kind = Kind::Burned;
    burn.to = None;
    let mut mint = transfer(2, 2, 0, "500", "unused", "alice");
    mint.kind = Kind::Issued;
    mint.from = None;
    let ts = [burn, mint];
    let (asset, amt, holding, alice) = (id("100"), amount("500"), id("holding"), id("alice"));
    // Reported: the burn is tied, its destination the account it left.
    let r = report(1, None);
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: None,
        from: Some(&holding),
        reported: Some(&r),
    };
    match movement_of(&ask, &ts) {
        Answered::MovementOf {
            movement: Some(m), ..
        } => {
            assert_eq!(m.id.as_str(), "100-1-1");
            assert_eq!(m.destination.as_str(), "holding");
        }
        other => panic!("{other:?}"),
    }
    // Reported mint, naming only its destination.
    let r = report(2, None);
    let ask = Ask {
        to: Some(&alice),
        from: None,
        reported: Some(&r),
        ..ask
    };
    assert_eq!(answer(&ask, &ts).0.as_deref(), Some("100-2-2"));
    // The search needs both addresses on one transfer: a mint or a burn has only one.
    let ask = Ask {
        to: Some(&alice),
        from: Some(&holding),
        reported: None,
        ..ask
    };
    assert_eq!(answer(&ask, &ts), (None, None, false));
}

// verifies: DEC-28
#[test]
fn a_movement_with_neither_address_is_unreadable_not_a_panic_and_a_named_to_never_matches_a_burn() {
    let mut nowhere = transfer(1, 1, 0, "500", "x", "y");
    nowhere.from = None;
    nowhere.to = None;
    let (asset, amt) = (id("100"), amount("500"));
    let r = report(1, None);
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: None,
        from: None,
        reported: Some(&r),
    };
    assert!(matches!(
        movement_of(&ask, std::slice::from_ref(&nowhere)),
        Answered::Unreadable { .. }
    ));
    // A burn is not a delivery: a question that names a `to` never ties it, whatever account it was burned from.
    let mut burn = transfer(1, 1, 0, "500", "holding", "unused");
    burn.kind = Kind::Burned;
    burn.to = None;
    let holding = id("holding");
    let ask = Ask {
        to: Some(&holding),
        ..ask
    };
    assert_eq!(answer(&ask, &[burn]), (None, None, false));
}

/// The question Core asks for a deposit into a private rail names the asset, the amount, the source account and the
/// reported transaction, and no recipient: one such transfer is the movement, another sender's or a mint is none, and
/// two are ambiguous.
// verifies: REQ-ORD-33, DEC-28
#[test]
fn a_question_naming_only_the_sender_ties_the_one_transfer_from_it() {
    let (asset, amt, source, r) = (id("100"), amount("500"), id("holding"), report(1, None));
    let ask = Ask {
        asset: &asset,
        amount: &amt,
        to: None,
        from: Some(&source),
        reported: Some(&r),
    };
    let one = transfer(1, 1, 0, "500", "holding", "alice");
    let others = transfer(2, 1, 1, "500", "bob", "alice");
    let mint = Transfer {
        kind: Kind::Issued,
        from: None,
        ..transfer(3, 1, 2, "500", "bob", "holding")
    };
    assert_eq!(
        answer(&ask, &[one.clone(), others.clone(), mint.clone()]).0,
        Some("100-1-1".to_owned())
    );
    assert_eq!(answer(&ask, &[others, mint]), (None, None, false));
    let second = transfer(4, 1, 3, "500", "holding", "carol");
    assert_eq!(
        answer(&ask, &[one, second]),
        (
            None,
            Some(vec!["100-1-1".to_owned(), "100-1-4".to_owned()]),
            false
        )
    );
}
