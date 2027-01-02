//! A public node whose holding account is a reserve's own (`REQ-CAT-23`, F-020 Shape A, section 8.1a): the catalogue's
//! third holding source, the register that never lends a wallet, and the snapshot's rule that only the owner's tuples
//! start at such a node.

mod common;

use common::*;
use rutent_contracts::provider_role::EvidenceGrade;
use rutent_contracts::router_api::Version;
use rutent_prov::catalogue::{
    Catalogue, Endpoint, HoldingSource, Instant, LeftOutReason, NodeError, tuples_of,
};

const NOW: Instant = Instant(2_000);
const OWNER: &str = "polygon-wallet-reserve";
const OWNER_STATIC: &str = "polygon-wallet-reserve";
const ADDRESS: &str = "0x00000000000000000000000000000000000a11ce";
const ASSET: &str = "USDC";

/// The three `acme` providers over `polygon`, with no holding account registered there yet: the ramp `bridge-pay`
/// (into `polygon`'s neighbour and out of `polygon`), the reserve `polygon-wallet-reserve` (into and out of it) and the
/// exchange `dex-pool` (inside it).
fn catalogue_without_a_holding_at_polygon() -> Catalogue {
    catalogue_declaring(|_, _| {})
}

/// The same, with `edit` run on each advertisement (given its provider) before it joins.
fn catalogue_declaring(
    edit: impl Fn(&str, &mut rutent_contracts::provider_role::Advertisement),
) -> Catalogue {
    let mut catalogue = Catalogue::new();
    catalogue.add_public_node("polygon").unwrap();
    for (i, ad) in [
        ramp_advertisement(),
        reserve_advertisement(),
        exchange_advertisement(),
    ]
    .into_iter()
    .enumerate()
    {
        let mut ad = ad;
        edit(&ad.provider.clone(), &mut ad);
        let ad = &ad;
        let keys = tuples_of(ad);
        catalogue
            .grant(grant(
                &format!("g-{i}"),
                &ad.provider,
                keys.clone(),
                100_000,
            ))
            .unwrap();
        join(&mut catalogue, ad, JOINED_AT).unwrap();
        catalogue.set_module_version(&ad.provider, Version::new("1.0.0").unwrap());
        for key in keys {
            for end in [&key.origin, &key.destination] {
                if let Endpoint::Outer(network) = end {
                    catalogue.list_public_network(network, true, true).unwrap();
                }
            }
            catalogue.set_evidence_floor(key, EvidenceGrade::Statement);
        }
    }
    catalogue
        .register_private_holding("acme-ledger", "acme", "acme-record-interface")
        .unwrap();
    catalogue
}

// verifies: REQ-CAT-23
#[test]
fn a_reserve_owned_entry_is_a_holding_source_of_its_own_carrying_the_entrys_address() {
    let mut catalogue = catalogue_without_a_holding_at_polygon();
    catalogue
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    let account = catalogue.nodes().holding("polygon").unwrap();
    assert_eq!(
        account.source,
        HoldingSource::Reserve {
            owner: OWNER.into(),
            publisher: "acme".into(),
            asset: ASSET.into()
        }
    );
    assert_eq!(account.address.as_deref(), Some(ADDRESS));
}

// verifies: REQ-CAT-23
#[test]
fn a_reserve_owned_entry_is_refused_for_a_node_off_the_list_an_address_held_or_an_owner_not_joined()
{
    let mut catalogue = catalogue_without_a_holding_at_polygon();
    assert_eq!(
        catalogue.register_reserve_holding("ethereum", OWNER, ADDRESS, ASSET),
        Err(NodeError::NotPublic("ethereum".into()))
    );
    assert_eq!(
        catalogue.register_reserve_holding("polygon", "nobody", ADDRESS, ASSET),
        Err(NodeError::NotAProvider("nobody".into()))
    );
    assert_eq!(
        catalogue.register_reserve_holding("polygon", OWNER, " ", ASSET),
        Err(NodeError::NoAddress("polygon".into()))
    );
    catalogue.add_public_node("ethereum").unwrap();
    catalogue
        .register_reserve_holding("ethereum", OWNER, ADDRESS, ASSET)
        .unwrap();
    // One address is held once across the list, in either kind of entry, in any casing.
    assert_eq!(
        catalogue.register_reserve_holding(
            "polygon",
            OWNER,
            &ADDRESS.to_uppercase().replace("0X", "0x"),
            ASSET
        ),
        Err(NodeError::AddressTaken {
            address: ADDRESS.into(),
            node: "ethereum".into()
        })
    );
}

// verifies: REQ-CAT-23
#[test]
fn routing_out_of_a_reserve_owned_node_admits_only_its_owners_tuples() {
    let mut catalogue = catalogue_declaring(declare_for(
        OWNER_STATIC,
        vec![declares("polygon", ADDRESS, ASSET)],
    ));
    catalogue
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    let built = catalogue.snapshot("snap-1", NOW).unwrap();
    let kept: Vec<String> = built
        .snapshot
        .figures
        .iter()
        .filter_map(|f| match &f.origin {
            rutent_contracts::router_api::Origin::Provider { provider, .. } => {
                Some(provider.as_str().to_owned())
            }
            _ => None,
        })
        .collect();
    // Tuples into the node, of any provider, stay: the ramp's into `polygon`'s neighbour is its tuple out of the ramp's
    // own node pair, and the reserve's own tuples, both ways, are the owner's.
    assert!(kept.iter().any(|p| p == OWNER), "{kept:?}");
    // Every other provider's tuple that starts at `polygon` is left out, and says why.
    let out: Vec<(String, LeftOutReason)> = built
        .left_out
        .iter()
        .map(|l| (l.provider.clone(), l.reason.clone()))
        .collect();
    assert!(
        out.iter().any(|(p, r)| p == "bridge-pay"
            && *r
                == LeftOutReason::NotTheHoldersTuple {
                    node: "polygon".into(),
                    owner: OWNER.into()
                }),
        "{out:?}"
    );
    // A tuple is left out for this reason only where it starts at the node: those that end there, of any provider,
    // stay (L7).
    for left in &built.left_out {
        if matches!(left.reason, LeftOutReason::NotTheHoldersTuple { .. }) {
            assert_eq!(
                left.tuple.origin,
                Endpoint::Inner("polygon".into()),
                "{left:?}"
            );
        }
    }
    assert!(
        out.iter().all(|(p, r)| p != OWNER
            && (!matches!(r, LeftOutReason::NotTheHoldersTuple { .. })
                || p == "bridge-pay"
                || p == "dex-pool")),
        "{out:?}"
    );
    // The same node held by the operator keeps them all: the rule is the reserve kind's alone.
    let mut operator_held = catalogue_without_a_holding_at_polygon();
    operator_held
        .publish_operator_module("wallet-module")
        .unwrap();
    operator_held
        .register_public_holding("polygon", "wallet-module", ADDRESS)
        .unwrap();
    assert!(
        operator_held
            .snapshot("snap-2", NOW)
            .unwrap()
            .left_out
            .iter()
            .all(|l| !matches!(l.reason, LeftOutReason::NotTheHoldersTuple { .. }))
    );
}

/// The owner's advertisement declares `(node, address, asset)` among its holding accounts.
fn declares(
    node: &str,
    address: &str,
    asset: &str,
) -> rutent_contracts::provider_role::DeclaredHoldingAccount {
    rutent_contracts::provider_role::DeclaredHoldingAccount {
        node: node.into(),
        address: address.into(),
        asset: asset.into(),
    }
}

fn declare_for(
    provider: &'static str,
    accounts: Vec<rutent_contracts::provider_role::DeclaredHoldingAccount>,
) -> impl Fn(&str, &mut rutent_contracts::provider_role::Advertisement) {
    move |who, ad| {
        if who == provider {
            ad.offers
                .reserve
                .as_mut()
                .expect("a reserve offer")
                .declaration
                .holding_accounts = Some(accounts.clone());
        }
    }
}

fn reasons_at_polygon(catalogue: &Catalogue) -> Vec<LeftOutReason> {
    catalogue
        .snapshot("snap-r", NOW)
        .unwrap()
        .left_out
        .into_iter()
        .map(|l| l.reason)
        .collect()
}

// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn a_reserve_owned_entry_is_taken_only_where_the_owner_declares_its_exact_node_address_and_asset() {
    // Declared exactly (the address in another casing): nothing about the entry is left out.
    let mut ok = catalogue_declaring(declare_for(
        OWNER_STATIC,
        vec![declares(
            "polygon",
            &ADDRESS.to_uppercase().replace("0X", "0x"),
            ASSET,
        )],
    ));
    ok.register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(
        reasons_at_polygon(&ok)
            .iter()
            .all(|r| !matches!(r, LeftOutReason::ReserveHoldingNotDeclared { .. })),
        "{:?}",
        reasons_at_polygon(&ok)
    );
    // No declaration, another node, another address, another asset: the entry is left out, and says so.
    for accounts in [
        vec![],
        vec![declares("ethereum", ADDRESS, ASSET)],
        vec![declares(
            "polygon",
            "0x00000000000000000000000000000000000b0b00",
            ASSET,
        )],
        vec![declares("polygon", ADDRESS, "EURC")],
    ] {
        let mut c = catalogue_declaring(declare_for(OWNER_STATIC, accounts.clone()));
        c.register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
            .unwrap();
        assert!(
            reasons_at_polygon(&c).contains(&LeftOutReason::ReserveHoldingNotDeclared {
                node: "polygon".into(),
                owner: OWNER.into()
            }),
            "{accounts:?}: {:?}",
            reasons_at_polygon(&c)
        );
    }
    // A declaration with no entry is inert: the node has no holding account, and nothing is created from it.
    let inert = catalogue_declaring(declare_for(
        OWNER_STATIC,
        vec![declares("polygon", ADDRESS, ASSET)],
    ));
    assert!(inert.nodes().holding("polygon").is_none());
}

// verifies: REQ-CAT-23
#[test]
fn a_reserve_owned_entry_whose_address_another_provider_declares_is_left_out() {
    // A second provider carries a reserve offer too, and declares the owner's address (on another node).
    let mut c = catalogue_declaring(|who, ad| {
        if who == OWNER {
            ad.offers
                .reserve
                .as_mut()
                .unwrap()
                .declaration
                .holding_accounts = Some(vec![declares("polygon", ADDRESS, ASSET)]);
        } else if who == "dex-pool" {
            let mut reserve = reserve_advertisement().offers.reserve.unwrap();
            reserve.declaration.holding_accounts = Some(vec![declares("ethereum", ADDRESS, ASSET)]);
            reserve.declaration.maker = ad.provider.clone();
            ad.offers.reserve = Some(reserve);
        }
    });
    c.register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(
        reasons_at_polygon(&c).contains(&LeftOutReason::ReserveAddressDeclaredByAnother {
            node: "polygon".into(),
            owner: OWNER.into(),
            other: "dex-pool".into()
        }),
        "{:?}",
        reasons_at_polygon(&c)
    );
    // Without the second declaration, the owner's own passes.
    let mut alone = catalogue_declaring(declare_for(
        OWNER_STATIC,
        vec![declares("polygon", ADDRESS, ASSET)],
    ));
    alone
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(
        reasons_at_polygon(&alone)
            .iter()
            .all(|r| !matches!(r, LeftOutReason::ReserveAddressDeclaredByAnother { .. }))
    );
}

/// B1: a reserve-owned entry is a holding account in force only while the owner's accepted advertisement declares its
/// exact `(node, address, asset)` and no other provider declares its address. Whoever reads the live entry reads it
/// through this: the raw register entry stays, and is never read as in force once the declaration is gone or taken.
// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn a_reserve_owned_entry_is_in_force_only_while_its_declaration_holds() {
    // Declared by its owner alone: in force.
    let mut declared = catalogue_declaring(declare_for(
        OWNER_STATIC,
        vec![declares("polygon", ADDRESS, ASSET)],
    ));
    declared
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(declared.holding_in_force("polygon").is_some());
    // Never declared (the operator moved an operator-held node into the reserve register): registered, not in force.
    let mut undeclared = catalogue_without_a_holding_at_polygon();
    undeclared
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(undeclared.nodes().holding("polygon").is_some());
    assert!(undeclared.holding_in_force("polygon").is_none());
    // Another provider declares the same address (F7): not in force.
    let mut taken = catalogue_declaring(|who, ad| {
        if who == OWNER {
            ad.offers
                .reserve
                .as_mut()
                .unwrap()
                .declaration
                .holding_accounts = Some(vec![declares("polygon", ADDRESS, ASSET)]);
        } else if who == "dex-pool" {
            let mut reserve = reserve_advertisement().offers.reserve.unwrap();
            reserve.declaration.holding_accounts = Some(vec![declares("ethereum", ADDRESS, ASSET)]);
            reserve.declaration.maker = ad.provider.clone();
            ad.offers.reserve = Some(reserve);
        }
    });
    taken
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(taken.holding_in_force("polygon").is_none());
    // An operator's entry is in force as it was, and a node with none has none.
    let mut operator = catalogue_without_a_holding_at_polygon();
    operator.publish_operator_module("wallet-module").unwrap();
    operator
        .register_public_holding("polygon", "wallet-module", ADDRESS)
        .unwrap();
    assert!(operator.holding_in_force("polygon").is_some());
    assert!(operator.holding_in_force("ethereum").is_none());
}

/// B1, the owner's declaration changing under a register entry that stays: replaced by an advertisement that drops the
/// holding account (an empty list), withdrawn (no list at all), then declared again. The raw register entry is the same
/// throughout, and the entry is in force exactly while the accepted advertisement declares it.
// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn a_reserve_owned_entry_leaves_force_when_its_declaration_is_replaced_or_withdrawn_and_returns_when_declared_again()
 {
    use rutent_contracts::provider_role::DeclaredHoldingAccount;
    let mut catalogue = catalogue_declaring(declare_for(
        OWNER_STATIC,
        vec![declares("polygon", ADDRESS, ASSET)],
    ));
    catalogue
        .register_reserve_holding("polygon", OWNER, ADDRESS, ASSET)
        .unwrap();
    assert!(catalogue.holding_in_force("polygon").is_some());
    let rejoin = |catalogue: &mut Catalogue, accounts: Option<Vec<DeclaredHoldingAccount>>| {
        let mut ad = reserve_advertisement();
        ad.offers
            .reserve
            .as_mut()
            .expect("a reserve offer")
            .declaration
            .holding_accounts = accounts;
        join(catalogue, &ad, JOINED_AT).expect("the replacement advertisement is accepted");
    };
    // Replaced by one that drops the holding account.
    rejoin(&mut catalogue, Some(Vec::new()));
    assert!(
        catalogue.nodes().holding("polygon").is_some(),
        "the raw entry stays"
    );
    assert!(catalogue.holding_in_force("polygon").is_none());
    // Withdrawn: no declaration of holding accounts at all.
    rejoin(&mut catalogue, None);
    assert!(catalogue.nodes().holding("polygon").is_some());
    assert!(catalogue.holding_in_force("polygon").is_none());
    // Replaced by one that declares another account: not this one.
    rejoin(
        &mut catalogue,
        Some(vec![declares(
            "polygon",
            "0x00000000000000000000000000000000000b0b0b",
            ASSET,
        )]),
    );
    assert!(catalogue.holding_in_force("polygon").is_none());
    // Declared again, exactly: in force again.
    rejoin(
        &mut catalogue,
        Some(vec![declares("polygon", ADDRESS, ASSET)]),
    );
    assert!(catalogue.holding_in_force("polygon").is_some());
}
