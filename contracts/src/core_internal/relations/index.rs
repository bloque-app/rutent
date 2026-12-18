//! The index the log keeps beside its history, for the rows that would otherwise walk the whole history for each
//! entry they weigh (`REQ-OPS-1`, `T-020-69`, the milestone reviewer's check of `T-020-68`).
//!
//! It holds two things, each keyed so a row reads one key:
//!
//! - **The record ids the log's inputs name**, which the end and dispute rows' `once` reads: a decision is the request
//!   of one input, so an input whose record id an earlier input already names rests on no decision of its own.
//! - **Where each order's latest decision, effect or input sits**, which the end row's `latest` reads (R-STALE-END):
//!   an end is recorded in the same decided step as its permit, with nothing of the order decided, carried out or
//!   observed between.
//!
//! [`admit_entry`](super::admit_entry) builds one from the history it is handed, in one walk. The log keeps its own,
//! taking each entry into it as it takes the entry into its history ([`HistoryIndex::take`]), and hands it to
//! [`admit_indexed`](super::admit_indexed), so an admission reads the index and never walks the history for it.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{History, input, transactions_named, verified};
use crate::core_internal::types::{Action, Entry, Permit, Receipt, What};

/// What the log keeps beside its history, as the rows read it. [`HistoryIndex`] is the one built from a history; a log
/// may keep its own, which must answer as [`HistoryIndex::of`] its history would.
pub trait Index {
    /// How many entries of the history it indexes: the history's length, or it is no index of that history.
    fn len(&self) -> usize;

    /// Whether it indexes no entry.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether an input of the history names `record` as its record id.
    fn input_named(&self, record: &str) -> bool;

    /// Where in the history, from 0, the latest decision, effect or input of `order` sits ([`order_of`]), or `None`
    /// where it holds none.
    fn latest_of_order(&self, order: &str) -> Option<usize>;

    /// Where in the history the effects on `permit` sit, in its order; `None` where this index doesn't say, and a row
    /// walks the history. The three below answer likewise: an index that answers them must answer as
    /// [`HistoryIndex::of`] its history would, or at least name every entry the row could weigh.
    fn effects_on_permit(&self, _permit: &Permit) -> Option<Places> {
        None
    }

    /// Where the results of the effect at `effect` sit.
    fn results_of(&self, _effect: &Receipt) -> Option<Places> {
        None
    }

    /// Where the entries that name `transaction` sit: a stated entry's `about`, or a verified entry's transactions.
    fn naming_transaction(&self, _transaction: &str) -> Option<Places> {
        None
    }

    /// Where the entries that begin, carry out or end an erasure sit: an `erasure`, an `erase_statement` effect, and
    /// the results of one.
    fn erasing(&self) -> Option<Places> {
        None
    }
}

/// The index of a history: built from one in one walk ([`HistoryIndex::of`]), or kept entry by entry as a log takes
/// each into its history ([`HistoryIndex::take`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryIndex {
    /// The record ids the history's inputs name.
    named: BTreeSet<String>,
    /// Each order's latest decision, effect or input, by its place in the history.
    latest: BTreeMap<String, usize>,
    /// How many entries it indexes.
    len: usize,
    /// Where the effects on each permit sit, by the permit as it is written.
    on_permit: BTreeMap<String, Places>,
    /// Where the results of each effect sit, by the effect's place.
    results: BTreeMap<u64, Places>,
    /// Where the entries naming each transaction sit.
    naming: BTreeMap<String, Places>,
    /// Where the erasure entries, the erase effects and their results sit.
    erasing: Places,
    /// Where the erase effects sit.
    erase_effects: BTreeSet<usize>,
}

/// Positions in the history, in its order, shared and not copied: the index hands one to each admission as a pointer, and
/// appends to its own in place, since no admission holds it by then.
pub type Places = Arc<Vec<usize>>;

trait MakePush {
    fn make_push(&mut self, at: usize);
}

impl MakePush for Places {
    fn make_push(&mut self, at: usize) {
        Arc::make_mut(self).push(at);
    }
}

fn permit_key(permit: &Permit) -> Option<String> {
    serde_json::to_string(permit).ok()
}

impl HistoryIndex {
    /// The index of `history`.
    pub fn of(history: &History) -> Self {
        let mut index = HistoryIndex::default();
        for (_, entry) in history {
            index.take(entry);
        }
        index
    }

    /// Takes `entry`, the history's next, at the place after every entry it indexes.
    pub fn take(&mut self, entry: &Entry) {
        let at = self.len;
        self.len += 1;
        if let Some(i) = verified(entry).and_then(input) {
            self.named.insert(i.record_id.as_str().to_string());
        }
        if let Some(order) = order_of(entry) {
            self.latest.insert(order.to_string(), at);
        }
        match entry {
            Entry::Stated(s) => {
                if let Some(transaction) = s.about.as_ref().and_then(|a| a.transaction.as_ref()) {
                    self.naming
                        .entry(transaction.as_str().to_string())
                        .or_default()
                        .make_push(at);
                }
            }
            Entry::Verified(v) => {
                for transaction in transactions_named(v) {
                    let places = self.naming.entry(transaction.to_string()).or_default();
                    if places.last() != Some(&at) {
                        places.make_push(at);
                    }
                }
                match &v.what {
                    What::Effect { action, decision } => {
                        if let Some(key) = permit_key(decision) {
                            self.on_permit.entry(key).or_default().make_push(at);
                        }
                        if matches!(action, Action::EraseStatement { .. }) {
                            self.erase_effects.insert(at);
                            self.erasing.make_push(at);
                        }
                    }
                    What::Result { effect } => {
                        let of = u64::from(effect.index);
                        self.results.entry(of).or_default().make_push(at);
                        if usize::try_from(of).is_ok_and(|of| self.erase_effects.contains(&of)) {
                            self.erasing.make_push(at);
                        }
                    }
                    What::Erasure { .. } => self.erasing.make_push(at),
                    _ => {}
                }
            }
        }
    }
}

impl Index for HistoryIndex {
    fn len(&self) -> usize {
        self.len
    }

    fn input_named(&self, record: &str) -> bool {
        self.named.contains(record)
    }

    fn latest_of_order(&self, order: &str) -> Option<usize> {
        self.latest.get(order).copied()
    }

    fn effects_on_permit(&self, permit: &Permit) -> Option<Places> {
        let key = permit_key(permit)?;
        Some(self.on_permit.get(&key).cloned().unwrap_or_default())
    }

    fn results_of(&self, effect: &Receipt) -> Option<Places> {
        Some(
            self.results
                .get(&u64::from(effect.index))
                .cloned()
                .unwrap_or_default(),
        )
    }

    fn naming_transaction(&self, transaction: &str) -> Option<Places> {
        Some(self.naming.get(transaction).cloned().unwrap_or_default())
    }

    fn erasing(&self) -> Option<Places> {
        Some(Arc::clone(&self.erasing))
    }
}

/// The order `entry` is a decision, an effect or an input of, where it is one: policy's `decide` of an action that
/// names an order, an `authorise` of one, a stuck order's `stuck_decide` or `stuck_move`, an `effect` of an action
/// that names one, or a state-machine `input` about one. Anything else of an order (a result, a stated entry, a
/// record of orchestration's) follows one of these, or changes nothing an end rests on.
pub fn order_of(entry: &Entry) -> Option<&str> {
    let v = verified(entry)?;
    match &v.what {
        What::Decide { request, .. } => action_order(&request.action),
        What::Effect { action, .. } => action_order(action),
        What::Authorise { authorisation, .. } => Some(authorisation.order.as_str()),
        What::StuckDecide { request, .. } => Some(request.order.as_str()),
        What::StuckMove { request, .. } => Some(request.order.as_str()),
        What::Input { input } => Some(input.subject.order.as_str()),
        _ => None,
    }
}

/// The order `action` names, where it names one.
fn action_order(action: &Action) -> Option<&str> {
    match action {
        Action::MoveValue { order, .. }
        | Action::PostRoute { order, .. }
        | Action::AskReversal { order, .. }
        | Action::RefileArrival { order, .. }
        | Action::AskStatus { order, .. }
        | Action::ReadNodeRecord { order, .. }
        | Action::RepeatOperation { order, .. }
        | Action::ReadRecordedAnswer { order, .. }
        | Action::EndOrder { order }
        | Action::DisputeFault { order, .. }
        | Action::AcceptFault { order, .. }
        | Action::ResolveStuck { order, .. }
        | Action::ReleaseHeld { order, .. } => Some(order.as_str()),
        Action::ChangeCatalogue { .. }
        | Action::ReadHoldingBalance { .. }
        | Action::EraseStatement { .. }
        | Action::Takeover { .. } => None,
    }
}
