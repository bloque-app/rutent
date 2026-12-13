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
const ADDRESS: &str = "0x00000000000000000000000000000000000a11ce";

/// The three `acme` providers over `polygon`, with no holding account registered there yet: the ramp `bridge-pay`
/// (into `polygon`'s neighbour and out of `polygon`), the reserve `polygon-wallet-reserve` (into and out of it) and the
/// exchange `dex-pool` (inside it).
fn catalogue_without_a_holding_at_polygon() -> Catalogue {
    let mut catalogue = Catalogue::new();
    catalogue.add_public_node("polygon").unwrap();
    for (i, ad) in [
        ramp_advertisement(),
        reserve_advertisement(),
        exchange_advertisement(),
    ]
    .iter()
    .enumerate()
    {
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
        .register_reserve_holding("polygon", OWNER, ADDRESS)
        .unwrap();
    let account = catalogue.nodes().holding("polygon").unwrap();
    assert_eq!(
        account.source,
        HoldingSource::Reserve {
            owner: OWNER.into(),
            publisher: "acme".into()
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
        catalogue.register_reserve_holding("ethereum", OWNER, ADDRESS),
        Err(NodeError::NotPublic("ethereum".into()))
    );
    assert_eq!(
        catalogue.register_reserve_holding("polygon", "nobody", ADDRESS),
        Err(NodeError::NotAProvider("nobody".into()))
    );
    assert_eq!(
        catalogue.register_reserve_holding("polygon", OWNER, " "),
        Err(NodeError::NoAddress("polygon".into()))
    );
    catalogue.add_public_node("ethereum").unwrap();
    catalogue
        .register_reserve_holding("ethereum", OWNER, ADDRESS)
        .unwrap();
    // One address is held once across the list, in either kind of entry, in any casing.
    assert_eq!(
        catalogue.register_reserve_holding(
            "polygon",
            OWNER,
            &ADDRESS.to_uppercase().replace("0X", "0x")
        ),
        Err(NodeError::AddressTaken {
            address: ADDRESS.into(),
            node: "ethereum".into()
        })
    );
}

// verifies: REQ-CAT-23, THR-138
#[test]
fn routing_out_of_a_reserve_owned_node_admits_only_its_owners_tuples() {
    let mut catalogue = catalogue_without_a_holding_at_polygon();
    catalogue
        .register_reserve_holding("polygon", OWNER, ADDRESS)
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
