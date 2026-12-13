//! Where a segment's value was paid to in a held public node, kept from the log, and the gate on value leaving a node
//! a reserve owns (`REQ-CAT-23`, F-020 Shape A, F1 to F3).
//!
//! The log keeps, on the evidence of a segment into a held public node, what Core itself compared: the node, the address
//! and whose account it is ([`HeldAt`]). [`Segments`](super::Segments) holds it by order and node, and a Core that
//! reopens rebuilds it from the log's evidence. A segment out of the node is then permitted only on the kept holder
//! (rule 7: "permit only on the kept holder, refuse on either"), and only where the kept holder or the live entry is a
//! reserve's: at an operator-held node nothing changes (C1).

use rutent_contracts::core_internal::calls::Delivery;
use rutent_contracts::core_internal::{
    Difference, Entry, HeldAt, Holder, Outcome, Raise, Receipt, ReserveHolding, TimeSource,
    VerifiedEntry, What, When,
};
use rutent_contracts::provider_role::NodeRef;
use rutent_contracts::router_api::Id;
use rutent_prov::catalogue::{HoldingAccount, HoldingSource, canonical_address};

use super::journal;
use super::{Live, Parts, Segments, SegmentsError};

/// What the log kept of the segment that paid into a held node, and the entry that keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptHolder {
    /// What Core compared.
    pub held: HeldAt,
    /// The evidence entry that keeps it, which a raise about it cites.
    pub evidence: Receipt,
}

/// The order and what an entry of the log keeps as the holder of a node, where it keeps one.
pub(super) fn held_in(entry: &Entry) -> Option<(String, String, HeldAt)> {
    let Entry::Verified(VerifiedEntry {
        what:
            What::Evidence {
                order,
                segment,
                movement,
                ..
            },
        ..
    }) = entry
    else {
        return None;
    };
    let held = movement.as_ref()?.held.as_deref()?.clone();
    Some((order.as_str().to_owned(), segment.as_str().to_owned(), held))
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
    in_force: bool,
    kept: Option<&HeldAt>,
    provider: &str,
) -> Result<(), ReserveHolding> {
    let live_reserve = live.and_then(|account| match &account.source {
        HoldingSource::Reserve {
            owner, publisher, ..
        } => Some((owner.as_str(), publisher.as_str())),
        _ => None,
    });
    let kept_reserve = kept.and_then(|held| match &held.holder {
        Holder::Reserve { owner, publisher } => Some((owner.as_str(), publisher.as_str())),
        Holder::Operator { .. } => None,
    });
    if live_reserve.is_none() && kept_reserve.is_none() {
        return Ok(());
    }
    // A live reserve entry whose declaration no longer holds (dropped, or taken by another provider) is no account in
    // force: nothing leaves it, not even the owner's own segment (B1).
    if live_reserve.is_some() && !in_force {
        return Err(if kept.is_some() {
            ReserveHolding::KeptNotLive
        } else {
            ReserveHolding::HeldNotKept
        });
    }
    let Some(kept) = kept else {
        return Err(ReserveHolding::HeldNotKept);
    };
    let same_address = live
        .and_then(|account| account.address.as_deref())
        .is_some_and(|address| {
            canonical_address(address) == canonical_address(kept.address.as_str())
        });
    match (live_reserve, kept_reserve) {
        (Some(live), Some(kept)) if live == kept && same_address => {
            if provider == kept.0 {
                Ok(())
            } else {
                Err(ReserveHolding::OutByAnother)
            }
        }
        _ => Err(ReserveHolding::KeptNotLive),
    }
}

/// Whether a segment that settled into a node whose live entry is `live`, its evidence keeping `kept`, is one to raise: the
/// live entry is a reserve's and no holder was kept (QA10). Never at an operator's node or one with no entry (C1).
pub(super) fn settled_without_holder(live: Option<&HoldingAccount>, kept: Option<&HeldAt>) -> bool {
    kept.is_none()
        && live.is_some_and(|account| matches!(account.source, HoldingSource::Reserve { .. }))
}

impl Segments {
    /// What the log kept as the holder of `node` for the value of `order`, where the segment `into` that paid into it
    /// kept one (F1, M1): one part never passes on another's record. With no `into` (a route handed on starts where the
    /// stuck order's value rests, whichever part paid it there) the holder is the one every record of the order at the
    /// node agrees on, and none where they differ.
    pub fn kept_holder(&self, order: &str, node: &str, into: Option<&str>) -> Option<&KeptHolder> {
        if let Some(segment) = into {
            return self
                .kept
                .get(&(order.to_owned(), segment.to_owned(), node.to_owned()));
        }
        let mut records = self
            .kept
            .iter()
            .filter(|((o, _, n), _)| o == order && n == node)
            .map(|(_, kept)| kept);
        let first = records.next()?;
        records.all(|k| k.held == first.held).then_some(first)
    }

    /// Whether the value of `order` at `node` was kept as a reserve's: no wallet is lent over it, whatever the register
    /// names there now (F2), since the wallet arm moves value out by a wallet's module and never by a reserve's.
    pub fn holds_kept_reserve(&self, order: &str, node: &str) -> bool {
        self.kept.iter().any(|((o, _, n), kept)| {
            o == order && n == node && matches!(kept.held.holder, Holder::Reserve { .. })
        })
    }

    /// Takes what the log's `entries` keep as holders, and the evidence each segment's entry is: the entries a settling
    /// segment appended, or all the log's, as a Core that reopens reads them.
    pub(super) fn note_kept<'e>(
        &mut self,
        entries: impl Iterator<Item = (&'e Entry, &'e Receipt)>,
    ) {
        for (entry, receipt) in entries {
            // A refusal the log already holds is not raised a second time after a restart (L2).
            if let Entry::Verified(VerifiedEntry {
                what: What::Raise { raise },
                ..
            }) = entry
                && let Difference::ReserveHolding { order, node, why } = &raise.difference
            {
                self.reserve_raised.insert((
                    order.as_str().to_owned(),
                    node.as_str().to_owned(),
                    *why,
                ));
                continue;
            }
            let Entry::Verified(VerifiedEntry {
                what: What::Evidence { order, segment, .. },
                ..
            }) = entry
            else {
                continue;
            };
            self.evidence_of
                .entry((order.as_str().to_owned(), segment.as_str().to_owned()))
                .or_insert_with(|| receipt.clone());
            if let Some((order, segment, held)) = held_in(entry) {
                self.kept.insert(
                    (order, segment, held.node.as_str().to_owned()),
                    KeptHolder {
                        held,
                        evidence: receipt.clone(),
                    },
                );
            }
        }
    }

    /// The evidence a raise about the value of `order` at a node cites where no holder was kept: the evidence of the
    /// segment `into` that paid into the node, or, for a route handed on, which names none, the order's first evidence.
    /// A node a reserve owns holds no value for an order that has no evidence in the log, so there is always one to cite
    /// where there is anything to refuse (E-L4).
    pub(super) fn evidence_to_cite(&self, order: &str, into: Option<&str>) -> Option<Receipt> {
        if let Some(segment) = into
            && let Some(found) = self
                .evidence_of
                .get(&(order.to_owned(), segment.to_owned()))
        {
            return Some(found.clone());
        }
        self.evidence_of
            .iter()
            .find(|((o, _), _)| o == order)
            .map(|(_, receipt)| receipt.clone())
    }

    /// A segment that settled into an inner node a reserve owns, with no holder kept by its evidence, is raised once, citing
    /// that evidence: nothing then leaves the node (the gate), and the operator learns why (QA10).
    ///
    /// # Errors
    ///
    /// The append the raise couldn't make.
    pub(super) fn note_settled_into(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        operation: &rutent_contracts::router_api::Operation,
        segment: &str,
        evidence: Option<&Receipt>,
    ) -> Result<(), SegmentsError> {
        let NodeRef::Inner(node) = &operation.to.node else {
            return Ok(());
        };
        let order = live.order.as_str();
        let kept = self
            .kept_holder(order, node, Some(segment))
            .map(|k| &k.held);
        if !settled_without_holder(parts.catalogue.nodes().holding(node), kept) {
            return Ok(());
        }
        let key = (order.to_owned(), node.clone(), ReserveHolding::HeldNotKept);
        if let Some(cite) = evidence
            && !self.reserve_raised.contains(&key)
        {
            self.raise_reserve(
                parts,
                live,
                order,
                node,
                ReserveHolding::HeldNotKept,
                cite.clone(),
            )?;
            self.reserve_raised.insert(key);
        }
        Ok(())
    }

    /// The gate on a segment's start, beside the route guard (rule 7 and rule 8): a segment that leaves an inner node a
    /// reserve owns, or whose into-segment kept a reserve as holder, goes ahead only for the kept holder's owner, with
    /// the live entry the same. Where it doesn't, nothing is handed over and the operator is told once. An operation
    /// that leaves no such node is never touched (C1).
    ///
    /// # Errors
    ///
    /// The route refusal to answer, and the append the raise couldn't make.
    pub(super) fn reserve_gate(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        place: usize,
        operation: &rutent_contracts::router_api::Operation,
    ) -> Result<Result<(), crate::snapshot::RouteRefusal>, SegmentsError> {
        let NodeRef::Inner(node) = &operation.from.node else {
            return Ok(Ok(()));
        };
        // A route handed on starts where the stuck order's value rests: its into-segment is that order's.
        let origin = self
            .orders
            .get(live.order.as_str())
            .and_then(|t| t.order.handed_on_from.as_ref())
            .map_or_else(
                || live.order.as_str().to_owned(),
                |from| from.as_str().to_owned(),
            );
        // The segment that paid into the node is the one before this one in its part, and it is this order's; a route
        // handed on starts where the stuck order's value rests, whichever part paid it there (M1).
        let into = place
            .checked_sub(1)
            .and_then(|before| live.segments.get(before))
            .map(|before| before.as_str().to_owned());
        let (order, kept) = match &into {
            Some(segment) => (
                live.order.as_str().to_owned(),
                self.kept_holder(live.order.as_str(), node, Some(segment))
                    .cloned(),
            ),
            None => (
                origin.clone(),
                self.kept_holder(&origin, node, None).cloned(),
            ),
        };
        // The register's entry as it stands, and whether it is in force: a reserve's entry with no declaration behind it
        // is read as a reserve's here, and lets nothing leave (B1).
        let account = parts.catalogue.nodes().holding(node);
        let in_force = parts.catalogue.holding_in_force(node).is_some();
        let Err(why) = gate(
            account,
            in_force,
            kept.as_ref().map(|k| &k.held),
            operation.provider.as_str(),
        ) else {
            return Ok(Ok(()));
        };
        let cite = kept
            .map(|k| k.evidence)
            .or_else(|| self.evidence_to_cite(&order, into.as_deref()));
        let key = (order.clone(), node.clone(), why);
        if !self.reserve_raised.contains(&key)
            && let Some(cite) = cite
        {
            self.raise_reserve(parts, live, &order, node, why, cite)?;
            self.reserve_raised.insert(key);
        }
        Ok(Err(crate::closing::Unadmitted::NoHoldingAccount.at(place)))
    }

    fn raise_reserve(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        order: &str,
        node: &str,
        why: ReserveHolding,
        cite: Receipt,
    ) -> Result<(), SegmentsError> {
        let at = parts
            .clock
            .now()
            .timestamp()
            .ok_or(SegmentsError::Plan("Core's clock reads a time"))?;
        let raise = Raise {
            raise: parts.fresh.id(),
            difference: Difference::ReserveHolding {
                order: Id::new(order).ok_or(SegmentsError::Plan("an order is an id"))?,
                node: Id::new(node).ok_or(SegmentsError::Plan("a node is an id"))?,
                why,
            },
            cites: vec![cite],
            at,
        };
        raise
            .check()
            .map_err(rutent_contracts::core_internal::calls::AppendFailure::Refused)?;
        let delivered = matches!(parts.channel.raise(&raise), Delivery::Delivered);
        let entry = Entry::Verified(VerifiedEntry {
            kind: rutent_contracts::core_internal::VerifiedKind::Verified,
            who: live.core.clone(),
            when: When {
                at: raise.at.clone(),
                source: TimeSource::CoreClock,
            },
            what: What::Raise { raise },
            outcome: if delivered {
                Outcome::Done {}
            } else {
                Outcome::Failed {}
            },
        });
        entry
            .check()
            .map_err(rutent_contracts::core_internal::calls::AppendFailure::Refused)?;
        let entry = rutent_contracts::core_internal::calls::GeneralEntry::try_from(entry)
            .map_err(rutent_contracts::core_internal::calls::AppendFailure::Refused)?;
        journal::append_general(parts.log, &entry)?;
        Ok(())
    }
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
        assert_eq!(gate(None, true, None, "p"), Ok(()));
        assert_eq!(gate(Some(&operator_live()), true, None, "p"), Ok(()));
        assert_eq!(
            gate(Some(&operator_live()), true, Some(&kept_operator()), "p"),
            Ok(())
        );
    }

    /// The live entry is a reserve's and no holder was kept: nothing leaves, by anyone (F1, QA10).
    // verifies: REQ-CAT-23
    #[test]
    fn a_reserve_owned_node_with_no_kept_holder_lets_nothing_leave() {
        let live = reserve_live("q", ADDRESS);
        assert_eq!(
            gate(Some(&live), true, None, "q"),
            Err(ReserveHolding::HeldNotKept)
        );
        assert_eq!(
            gate(Some(&live), true, None, "r"),
            Err(ReserveHolding::HeldNotKept)
        );
    }

    /// Permit only on the kept holder: the owner's own segment passes, another provider's is refused.
    // verifies: REQ-CAT-23
    #[test]
    fn only_the_owner_leaves_a_node_its_kept_holder_and_the_live_entry_both_name() {
        let live = reserve_live("q", ADDRESS);
        let kept = kept_reserve("q", ADDRESS);
        assert_eq!(gate(Some(&live), true, Some(&kept), "q"), Ok(()));
        assert_eq!(
            gate(Some(&live), true, Some(&kept), "r"),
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
                gate(live.as_ref(), true, Some(&kept), "q"),
                Err(ReserveHolding::KeptNotLive),
                "{live:?}"
            );
        }
        assert_eq!(
            gate(
                Some(&reserve_live("q", ADDRESS)),
                true,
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
            gate(Some(&live), true, Some(&kept_reserve("q", ADDRESS)), "q"),
            Ok(())
        );
        let _ = canonical_address(ADDRESS);
    }

    fn fixture(name: &str) -> Entry {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/core-internal/fixtures/valid")
            .join(format!("{name}.json"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn receipt(index: u64) -> Receipt {
        serde_json::from_value(serde_json::json!({
            "log": "log-main",
            "index": index,
            "entry": { "algorithm": "sha-256", "value": format!("{index:064x}") },
        }))
        .unwrap()
    }

    /// QA10: a segment that settles into a node whose live entry is a reserve's with no holder kept is raised; an
    /// operator's node, or no entry, never is (C1).
    // verifies: REQ-CAT-23
    #[test]
    fn a_segment_settled_into_a_reserve_node_with_no_kept_holder_is_the_one_to_raise() {
        let live = reserve_live("q", ADDRESS);
        assert!(settled_without_holder(Some(&live), None));
        assert!(!settled_without_holder(
            Some(&live),
            Some(&kept_reserve("q", ADDRESS))
        ));
        assert!(!settled_without_holder(Some(&operator_live()), None));
        assert!(!settled_without_holder(None, None));
    }

    /// The fixture `name`, as the evidence of `segment`.
    fn fixture_at(name: &str, segment: &str) -> Entry {
        let mut value: serde_json::Value = serde_json::to_value(fixture(name)).unwrap();
        value["what"]["segment"] = serde_json::json!(segment);
        serde_json::from_value(value).unwrap()
    }

    /// The kept holder is what the log's evidence entry keeps, taken the same way as a settling segment appends it and
    /// as a Core that reopens reads the log: by order, segment and node, with the entry that keeps it (F1).
    // verifies: REQ-CAT-23
    #[test]
    fn the_kept_holder_is_what_the_logs_evidence_keeps_by_order_segment_and_node() {
        let kept = fixture("verified-entry-of-evidence-held-at-a-reserve-owned-node");
        let mut segments = Segments::new();
        segments.note_kept([(&kept, &receipt(2))].into_iter());
        let found = segments
            .kept_holder("ord-17", "ledger-in", Some("seg-4"))
            .expect("kept");
        assert_eq!(found.evidence, receipt(2));
        assert!(matches!(found.held.holder, Holder::Reserve { .. }));
        // The wallet arm asks this: a kept reserve lends no wallet, whatever the register says now (F2).
        assert!(segments.holds_kept_reserve("ord-17", "ledger-in"));
        assert!(!segments.holds_kept_reserve("ord-17", "elsewhere"));
        assert!(
            segments
                .kept_holder("ord-17", "elsewhere", Some("seg-4"))
                .is_none()
        );
        assert!(
            segments
                .kept_holder("ord-18", "ledger-in", Some("seg-4"))
                .is_none()
        );
    }

    /// M1: one part never passes on another part's record, and a later holder never overwrites an earlier one. Part A's
    /// segment kept a reserve at the node, part B's kept an operator's, a third part's kept nothing.
    // verifies: REQ-CAT-23
    #[test]
    fn a_part_passes_only_on_its_own_into_segments_record_and_no_holder_overwrites_another() {
        let reserve = fixture_at(
            "verified-entry-of-evidence-held-at-a-reserve-owned-node",
            "seg-a",
        );
        let operator = fixture_at(
            "verified-entry-of-evidence-held-at-an-operator-held-node",
            "seg-b",
        );
        let mut segments = Segments::new();
        segments.note_kept([(&reserve, &receipt(1)), (&operator, &receipt(2))].into_iter());
        let of = |into| segments.kept_holder("ord-17", "ledger-in", into);
        assert!(matches!(
            of(Some("seg-a")).map(|k| &k.held.holder),
            Some(Holder::Reserve { .. })
        ));
        assert!(matches!(
            of(Some("seg-b")).map(|k| &k.held.holder),
            Some(Holder::Operator { .. })
        ));
        assert!(
            of(Some("seg-c")).is_none(),
            "a part with no record has none"
        );
        assert!(
            of(None).is_none(),
            "a handed-on start with two parts' records that disagree has none"
        );
        // The earlier reserve is still held as one: the later operator's record never overwrote it (F2).
        assert!(segments.holds_kept_reserve("ord-17", "ledger-in"));
        // Where every record at the node agrees, a handed-on start has that holder.
        let mut agreeing = Segments::new();
        let again = fixture_at(
            "verified-entry-of-evidence-held-at-a-reserve-owned-node",
            "seg-d",
        );
        agreeing.note_kept([(&reserve, &receipt(1)), (&again, &receipt(3))].into_iter());
        assert!(agreeing.kept_holder("ord-17", "ledger-in", None).is_some());
    }

    /// E-L4: a refusal with no holder kept still cites: the evidence of the segment before, or for a route handed on the
    /// order's first, and none only for an order the log holds no evidence of.
    // verifies: REQ-CAT-23
    #[test]
    fn a_refusal_with_no_kept_holder_cites_the_evidence_of_the_order() {
        let first = fixture_at(
            "verified-entry-of-evidence-held-at-a-reserve-owned-node",
            "seg-a",
        );
        let second = fixture_at(
            "verified-entry-of-evidence-held-at-a-reserve-owned-node",
            "seg-b",
        );
        let mut segments = Segments::new();
        segments.note_kept([(&first, &receipt(1)), (&second, &receipt(2))].into_iter());
        assert_eq!(
            segments.evidence_to_cite("ord-17", Some("seg-b")),
            Some(receipt(2))
        );
        assert_eq!(
            segments.evidence_to_cite("ord-17", Some("seg-x")),
            Some(receipt(1)),
            "a segment the log holds nothing of falls back to the order's first"
        );
        assert_eq!(segments.evidence_to_cite("ord-17", None), Some(receipt(1)));
        assert_eq!(segments.evidence_to_cite("ord-99", None), None);
    }

    /// B1: a live reserve entry that is no longer in force (the owner's declaration dropped, or taken by another)
    /// lets nothing leave, with the owner's own segment included, whether or not a holder was kept.
    // verifies: REQ-CAT-23
    #[test]
    fn a_reserve_entry_not_in_force_lets_not_even_its_owner_leave() {
        let live = reserve_live("q", ADDRESS);
        assert_eq!(
            gate(Some(&live), false, None, "q"),
            Err(ReserveHolding::HeldNotKept)
        );
        assert_eq!(
            gate(Some(&live), false, Some(&kept_reserve("q", ADDRESS)), "q"),
            Err(ReserveHolding::KeptNotLive)
        );
        // An operator's entry has no declaration to lose.
        assert_eq!(gate(Some(&operator_live()), false, None, "q"), Ok(()));
    }
}
