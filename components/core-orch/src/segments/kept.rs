//! The transaction a move's refused or failed attempt claimed, kept for the segment's next try (`INV-7`, `REQ-AUZ-1`).
//!
//! A policy that refuses a move, or an attempt that fails before the move's effect is built, is tried again on a later run;
//! each try drew a fresh transaction, so a policy that kept refusing burned one a try. The transaction is kept by order and
//! segment, with the provider it was drawn for, until the effect is built (then it is the flight's). It is reused only for
//! the same order, segment and provider, never another's; it is in memory only, so a Core that reopens draws a fresh one.

use std::collections::BTreeMap;

use rutent_contracts::router_api::Id;

/// What a segment's move kept: the transaction, and the provider it was drawn for.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeptMoves(BTreeMap<(String, String), (Id, Id)>);

impl KeptMoves {
    /// The transaction kept for `order`'s `segment` where it was drawn for `provider`; none for another provider's.
    pub(crate) fn of(&self, order: &str, segment: &str, provider: &Id) -> Option<Id> {
        self.0
            .get(&(order.to_owned(), segment.to_owned()))
            .filter(|(_, kept_for)| kept_for == provider)
            .map(|(transaction, _)| transaction.clone())
    }

    /// Keeps `transaction`, drawn for `provider`, for `order`'s `segment`, in place of any it kept.
    pub(crate) fn keep(&mut self, order: &str, segment: &str, provider: &Id, transaction: &Id) {
        self.0.insert(
            (order.to_owned(), segment.to_owned()),
            (transaction.clone(), provider.clone()),
        );
    }

    /// The move's effect is built: its transaction is the flight's now, and nothing is kept for the segment.
    pub(crate) fn built(&mut self, order: &str, segment: &str) {
        self.0.remove(&(order.to_owned(), segment.to_owned()));
    }

    /// How many segments hold a kept transaction.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> Id {
        Id::new(text).expect("an id")
    }

    /// A transaction kept for a segment is the one its next try names, for the same provider.
    // verifies: INV-7
    #[test]
    fn a_kept_transaction_is_the_segments_next_try_for_the_same_provider() {
        let mut kept = KeptMoves::default();
        kept.keep("ord-1", "p1-s1", &id("bank"), &id("tx-1"));
        assert_eq!(kept.of("ord-1", "p1-s1", &id("bank")), Some(id("tx-1")));
    }

    /// Once the effect is built the transaction is the flight's and nothing is kept: a later try of the segment, or any
    /// other, never gets the old one.
    // verifies: INV-7
    #[test]
    fn nothing_is_kept_once_the_effect_is_built() {
        let mut kept = KeptMoves::default();
        kept.keep("ord-1", "p1-s1", &id("bank"), &id("tx-1"));
        kept.built("ord-1", "p1-s1");
        assert_eq!(kept.of("ord-1", "p1-s1", &id("bank")), None);
        assert_eq!(kept.len(), 0);
    }

    /// Another order with the same segment name gets its own: what one order kept is never another's.
    // verifies: INV-7
    #[test]
    fn another_order_with_the_same_segment_name_has_its_own() {
        let mut kept = KeptMoves::default();
        kept.keep("ord-1", "p1-s1", &id("bank"), &id("tx-1"));
        assert_eq!(kept.of("ord-2", "p1-s1", &id("bank")), None);
        kept.keep("ord-2", "p1-s1", &id("bank"), &id("tx-2"));
        assert_eq!(kept.of("ord-1", "p1-s1", &id("bank")), Some(id("tx-1")));
        assert_eq!(kept.of("ord-2", "p1-s1", &id("bank")), Some(id("tx-2")));
    }

    /// A transaction kept for one provider isn't another's: a segment whose provider changed draws afresh, and what it
    /// keeps then replaces the old.
    // verifies: INV-7
    #[test]
    fn a_provider_change_draws_a_new_transaction() {
        let mut kept = KeptMoves::default();
        kept.keep("ord-1", "p1-s1", &id("bank"), &id("tx-1"));
        assert_eq!(kept.of("ord-1", "p1-s1", &id("other-bank")), None);
        kept.keep("ord-1", "p1-s1", &id("other-bank"), &id("tx-2"));
        assert_eq!(kept.of("ord-1", "p1-s1", &id("bank")), None);
        assert_eq!(
            kept.of("ord-1", "p1-s1", &id("other-bank")),
            Some(id("tx-2"))
        );
        assert_eq!(kept.len(), 1);
    }
}
