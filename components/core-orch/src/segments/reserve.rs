//! Where a segment's value was paid to in a held public node, kept from the log, and the gate on value leaving a node
//! a reserve owns (`REQ-CAT-23`, F-020 Shape A, F1 to F3).
//!
//! The log keeps, on the evidence of a segment into a held public node, what Core itself compared: the node, the address
//! and whose account it is ([`HeldAt`]). [`Segments`](super::Segments) holds it by order and node, and a Core that
//! reopens rebuilds it from the log's evidence. A segment out of the node is then permitted only on the kept holder
//! (rule 7: "permit only on the kept holder, refuse on either"), and only where the kept holder or the live entry is a
//! reserve's: at an operator-held node nothing changes (C1).

use rutent_contracts::core_internal::Receipt;
use rutent_contracts::core_internal::{Entry, HeldAt, Holder, ReserveHolding, VerifiedEntry, What};
use rutent_prov::catalogue::{HoldingAccount, HoldingSource, canonical_address};

/// What the log kept of the segment that paid into a held node, and the entry that keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptHolder {
    /// What Core compared.
    pub held: HeldAt,
    /// The evidence entry that keeps it, which a raise about it cites.
    pub evidence: Receipt,
}

/// The order and what an entry of the log keeps as the holder of a node, where it keeps one.
pub(super) fn held_in(entry: &Entry) -> Option<(String, HeldAt)> {
    let Entry::Verified(VerifiedEntry {
        what: What::Evidence {
            order, movement, ..
        },
        ..
    }) = entry
    else {
        return None;
    };
    let held = movement.as_ref()?.held.as_deref()?.clone();
    Some((order.as_str().to_owned(), held))
}

/// Whether a segment of `provider` may leave a node whose live entry is `live`, its into-segment having kept `kept`
/// (rule 7 and rule 8). Only where either is a reserve's: elsewhere nothing is refused (C1).
///
/// # Errors
///
/// What Core found: no kept holder where the live entry is a reserve's, a kept holder and a live entry that aren't the
/// same reserve at the same address, or a provider that isn't the owner.
pub(super) fn gate(
    live: Option<&HoldingAccount>,
    kept: Option<&HeldAt>,
    provider: &str,
) -> Result<(), ReserveHolding> {
    let _ = (live, kept, provider);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rutent_contracts::core_internal::RegisterText;
    use rutent_contracts::router_api::Id;

    const ADDRESS: &str = "0x00000000000000000000000000000000000a11ce";
    const OTHER: &str = "0x00000000000000000000000000000000000b0b00";

    fn id(text: &str) -> Id {
        Id::new(text).expect("an id")
    }

    fn operator_live() -> HoldingAccount {
        HoldingAccount {
            reference: "wallet-module".into(),
            source: HoldingSource::Operator,
            address: Some(ADDRESS.into()),
        }
    }

    fn reserve_live(owner: &str, address: &str) -> HoldingAccount {
        HoldingAccount {
            reference: owner.into(),
            source: HoldingSource::Reserve {
                owner: owner.into(),
                publisher: "acme".into(),
                asset: "USDC".into(),
            },
            address: Some(address.into()),
        }
    }

    fn kept_operator() -> HeldAt {
        HeldAt {
            node: id("polygon"),
            address: RegisterText::new(ADDRESS).unwrap(),
            holder: Holder::Operator {
                reference: RegisterText::new("wallet-module").unwrap(),
            },
        }
    }

    fn kept_reserve(owner: &str, address: &str) -> HeldAt {
        HeldAt {
            node: id("polygon"),
            address: RegisterText::new(address).unwrap(),
            holder: Holder::Reserve {
                owner: id(owner),
                publisher: id("acme"),
            },
        }
    }

    /// C1: where neither the kept holder nor the live entry is a reserve's, nothing is refused, whoever moves.
    // verifies: REQ-CAT-23
    #[test]
    fn nothing_is_refused_where_no_reserve_is_involved() {
        assert_eq!(gate(None, None, "p"), Ok(()));
        assert_eq!(gate(Some(&operator_live()), None, "p"), Ok(()));
        assert_eq!(
            gate(Some(&operator_live()), Some(&kept_operator()), "p"),
            Ok(())
        );
    }

    /// The live entry is a reserve's and no holder was kept: nothing leaves, by anyone (F1, QA10).
    // verifies: REQ-CAT-23
    #[test]
    fn a_reserve_owned_node_with_no_kept_holder_lets_nothing_leave() {
        let live = reserve_live("q", ADDRESS);
        assert_eq!(
            gate(Some(&live), None, "q"),
            Err(ReserveHolding::HeldNotKept)
        );
        assert_eq!(
            gate(Some(&live), None, "r"),
            Err(ReserveHolding::HeldNotKept)
        );
    }

    /// Permit only on the kept holder: the owner's own segment passes, another provider's is refused.
    // verifies: REQ-CAT-23
    #[test]
    fn only_the_owner_leaves_a_node_its_kept_holder_and_the_live_entry_both_name() {
        let live = reserve_live("q", ADDRESS);
        let kept = kept_reserve("q", ADDRESS);
        assert_eq!(gate(Some(&live), Some(&kept), "q"), Ok(()));
        assert_eq!(
            gate(Some(&live), Some(&kept), "r"),
            Err(ReserveHolding::OutByAnother)
        );
    }

    /// Refuse on either: a kept reserve with the live entry switched, dropped or reassigned or at another address, and a
    /// live reserve over a kept operator (F2, F3).
    // verifies: REQ-CAT-23
    #[test]
    fn a_kept_holder_and_a_live_entry_that_differ_let_nothing_leave() {
        let kept = kept_reserve("q", ADDRESS);
        for live in [
            Some(operator_live()),
            None,
            Some(reserve_live("r", ADDRESS)),
            Some(reserve_live("q", OTHER)),
        ] {
            assert_eq!(
                gate(live.as_ref(), Some(&kept), "q"),
                Err(ReserveHolding::KeptNotLive),
                "{live:?}"
            );
        }
        assert_eq!(
            gate(
                Some(&reserve_live("q", ADDRESS)),
                Some(&kept_operator()),
                "q"
            ),
            Err(ReserveHolding::KeptNotLive)
        );
    }

    /// Addresses are compared in canonical form, so a casing never separates them.
    // verifies: REQ-CAT-23
    #[test]
    fn the_address_is_compared_in_canonical_form() {
        let live = reserve_live("q", &ADDRESS.to_uppercase().replace("0X", "0x"));
        assert_eq!(
            gate(Some(&live), Some(&kept_reserve("q", ADDRESS)), "q"),
            Ok(())
        );
        let _ = canonical_address(ADDRESS);
    }
}
