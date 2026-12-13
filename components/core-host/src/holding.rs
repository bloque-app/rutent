//! The operator's holding accounts, as the core host gives them to Core (`T-030-01`'s ports; `T-020-26`, `T-020-33`,
//! `T-020-46`): the register of holding accounts from the settings, each account at a public node opened again from the
//! register's node, provider and asset as the host starts (`Holdings::reopen_account`, the holding register's asset of
//! `F-020`'s notes), its wallet asked through the platform in a statement the operator signs.

use std::cell::RefCell;
use std::collections::BTreeMap;

use rutent_contracts::core_internal::{Entry, Receipt, What};
use rutent_contracts::module_interface::PlatformRefusal;
use rutent_contracts::provider_role::{HandOnStart, Operation, StartRefusal};
use rutent_contracts::router_api::PolicyBounds;
use rutent_contracts::state_machine::SegmentPlan;
use rutent_core_orch::segments::{Landed, Landings};
use rutent_core_orch::snapshot::Clock;
use rutent_core_orch::stuck::{
    HandOnStartAsk, Held, LiveEntry, LogRead, OperatorSigns, RefusalClass, ReserveReads,
    ReserveStartError, ReserveStarted, ReserveStarts, Show, ShowStart, Wallets, Withdrawals,
};
use rutent_prov::catalogue::{Catalogue, HoldingSource, canonical_address};
use rutent_prov::holding::wallet::{HandedOnStart, Holdings, Operator, StartError, WalletError};
use rutent_prov::module::platform::{Platform, World};
use rutent_prov::reserve::start::{Asked, ask as ask_reserve};

use crate::platform::Running;
use crate::stores::CoreLog;
use rutent_contracts::router_api::Id;

/// The log, as the mover reads it: the log's own handle, so every read is of the log as it stands then.
pub struct LogHandle(pub std::rc::Rc<RefCell<CoreLog>>);

impl LogRead for LogHandle {
    fn entries(&self) -> Vec<Entry> {
        self.0
            .borrow()
            .entries()
            .iter()
            .map(|(_, entry)| entry.clone())
            .collect()
    }
}

/// The operator's holding accounts, asked through the platform's wallets for a hand-on's withdrawal: the operator's
/// statement signed with the operator's key and shown to the mover before the wallet is handed it.
pub struct HeldWallets<'a, 'b> {
    /// The host's holding accounts.
    pub holdings: &'a RefCell<Holdings>,
    /// The platform, shared with the mover's other calls.
    pub running: &'a RefCell<Running<'b>>,
    /// The operator's key, its own copy.
    pub key: crate::keys::Operator,
    /// The bounds the statement is made in.
    pub bounds: &'a PolicyBounds,
    /// The operator's maker.
    pub maker: rutent_contracts::router_api::Id,
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// What the log holds for each order at each node (`Segments::resting_totals`).
    pub resting: BTreeMap<(String, String), rutent_contracts::router_api::Amount>,
}

impl Withdrawals for HeldWallets<'_, '_> {
    fn holder(&self, node: &str) -> Option<String> {
        self.holdings
            .borrow()
            .account(node)
            .map(|account| account.provider().to_owned())
    }

    fn withdraw(
        &mut self,
        route: &[SegmentPlan],
        order: &str,
        amount: &str,
        asked: &mut Show<'_>,
    ) -> Result<HandedOnStart, StartError> {
        let made_at =
            self.clock
                .now()
                .timestamp()
                .ok_or(StartError::Wallet(WalletError::NotAnswered(
                    PlatformRefusal::Unavailable,
                )))?;
        let mut running = self.running.borrow_mut();
        let operator = OperatorSigns::new(&mut self.key, self.bounds, self.maker.clone(), made_at);
        Wallets {
            holdings: &mut self.holdings.borrow_mut(),
            platform: &mut *running.platform,
            operator: &operator,
            resting: &self.resting,
        }
        .withdraw(route, order, amount, asked)
    }
}

/// The operator's holding accounts, as the segments land the value that settles at their nodes (`T-020-33`).
pub struct Landing<'a, W: World, O: Operator> {
    /// The host's holding accounts.
    pub holdings: &'a mut Holdings,
    /// The platform.
    pub platform: &'a mut Platform<W>,
    /// The operator, whose key signs.
    pub operator: &'a O,
}

impl<W: World, O: Operator> Landings for Landing<'_, W, O> {
    fn holds(&self, node: &str) -> bool {
        self.holdings.account(node).is_some()
    }

    fn land(
        &mut self,
        node: &str,
        asset: &str,
        order: &str,
        amount: &rutent_contracts::router_api::Amount,
    ) -> Landed {
        answered(self.holdings.land(
            self.platform,
            self.operator,
            node,
            asset,
            order,
            amount.as_str(),
        ))
    }

    fn release(
        &mut self,
        node: &str,
        asset: &str,
        order: &str,
        amount: &rutent_contracts::router_api::Amount,
    ) -> Landed {
        answered(self.holdings.release(
            self.platform,
            self.operator,
            node,
            asset,
            order,
            amount.as_str(),
        ))
    }

    fn restarted(&self, node: &str) -> bool {
        self.holdings.restarted(self.platform, node)
    }

    fn restore(
        &mut self,
        node: &str,
        asset: &str,
        order: &str,
        amount: &rutent_contracts::router_api::Amount,
    ) -> Landed {
        if self
            .holdings
            .account(node)
            .is_none_or(|account| account.asset() != asset)
        {
            return Landed::Unconfirmed;
        }
        // A module that runs no process now, one a restarted platform holds until the operator confirms it among
        // others, was asked nothing: it is asked again once it runs.
        let Some(transaction) = self
            .holdings
            .restore_transaction(self.platform, node, order)
        else {
            return Landed::NotNow;
        };
        answered(
            self.holdings
                .restore(
                    self.platform,
                    self.operator,
                    node,
                    order,
                    amount.as_str(),
                    transaction.as_str(),
                )
                .map(|_| ()),
        )
    }
}

/// What the wallet's answer to a landing or a release says to Core: only a refusal that moved nothing is asked again.
fn answered(result: Result<(), WalletError>) -> Landed {
    match result {
        Ok(()) => Landed::Placed,
        Err(WalletError::NotAnswered(
            PlatformRefusal::Unavailable | PlatformRefusal::StatementKeyUnavailable,
        )) => Landed::NotNow,
        Err(_) => Landed::Unconfirmed,
    }
}

/// The reserves the operator asks to start a hand-on, over the platform (`REQ-ORD-16`, design note 8.4.4): the operator's
/// statement signed with the operator's key and shown to the mover before the reserve is handed it, and the reserve's
/// answer held to the question by the contract's check, with its record verified under the key its advertisement lists
/// for statements, in force when the question is asked.
pub struct HeldReserves<'a, 'b> {
    /// The platform, shared with the mover's other calls.
    pub running: &'a RefCell<Running<'b>>,
    /// The operator's key, its own copy.
    pub key: crate::keys::Operator,
    /// The bounds the statement is made in.
    pub bounds: &'a PolicyBounds,
    /// The operator's maker.
    pub maker: rutent_contracts::router_api::Id,
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// The catalogue, whose advertisements say which key a reserve's statements are signed with.
    pub catalogue: &'a Catalogue,
}

impl ReserveStarts for HeldReserves<'_, '_> {
    fn handles(&self, provider: &str) -> bool {
        rutent_prov::reserve::start::handles(self.running.borrow().platform, provider)
    }

    fn ask(
        &mut self,
        ask: &HandOnStartAsk,
        shown: &mut ShowStart<'_>,
    ) -> Result<ReserveStarted, ReserveStartError> {
        let now = self.clock.now();
        let Some(made_at) = now.timestamp() else {
            return Err(ReserveStartError::NothingPassedOut(
                PlatformRefusal::Unavailable,
            ));
        };
        let question = OperatorSigns::new(&mut self.key, self.bounds, self.maker.clone(), made_at)
            .statement(Operation::HandOnStart(HandOnStart {
                transaction: ask.transaction.as_str().to_owned(),
                provider: ask.provider.as_str().to_owned(),
                node: ask.node.as_str().to_owned(),
                asset: ask.asset.clone(),
                amount: ask.amount.amount().as_str().to_owned(),
                from_order: ask.from_order.as_str().to_owned(),
                into: ask.into.as_str().to_owned(),
                to_order: ask.to_order.as_str().to_owned(),
                first_segment: ask.first_segment.clone(),
                account: ask.account.clone(),
            }));
        // The reserve is handed nothing the caller wasn't shown first: a question its records didn't attribute, or the
        // log refused, goes nowhere.
        let bytes = serde_json::to_vec(&question).map_err(|_| ReserveStartError::NotShown)?;
        if !shown(&ask.transaction, &bytes) {
            return Err(ReserveStartError::NotShown);
        }
        let at = now.floor();
        let verifies = |received: &[u8]| self.catalogue.verify_statement(received, at).is_ok();
        let mut running = self.running.borrow_mut();
        match ask_reserve(&mut *running.platform, &question, &verifies) {
            Asked::Started(started) => Ok(ReserveStarted {
                reserve: started.reserve,
                node: started.node,
                asset: started.asset,
                amount: started.amount,
                from_order: started.from_order,
                into: started.into,
                to_order: started.to_order,
                reference: started.reference,
                transaction: started.transaction,
                answer: started.answer,
            }),
            Asked::Refused { class, answer } => Err(ReserveStartError::Refused {
                class: refusal_class(&class),
                answer,
            }),
            Asked::Unknown { answer } if answer.is_empty() => Err(ReserveStartError::NoAnswer),
            Asked::Unknown { answer } => Err(ReserveStartError::Mismatch { answer }),
            Asked::Platform(why) => Err(ReserveStartError::NothingPassedOut(why)),
        }
    }
}

/// A reserve's refusal as the mover knows it. The four classes of this question are each its own. The classes every
/// refusal has say it is not now, since the question moves nothing and no start rests on a refusal: all are `Failed`,
/// and none is asked again but through a new decision.
fn refusal_class(refusal: &StartRefusal) -> RefusalClass {
    match refusal {
        StartRefusal::NotHeld(_) => RefusalClass::NotHeld,
        StartRefusal::AnotherAmount(_) => RefusalClass::AnotherAmount,
        StartRefusal::AlreadyStarted(_) => RefusalClass::AlreadyStarted,
        StartRefusal::NotNow(_)
        | StartRefusal::LiftsAtKnownTime(_)
        | StartRefusal::WaitsOnPerson(_)
        | StartRefusal::Final(_) => RefusalClass::NotNow,
    }
}

/// The log's entries with their receipts, read as the log stands then.
pub trait Entries {
    /// Every entry, in the log's order.
    fn entries(&self) -> Vec<(Receipt, Entry)>;
}

impl Entries for LogHandle {
    fn entries(&self) -> Vec<(Receipt, Entry)> {
        self.0.borrow().entries().to_vec()
    }
}

/// What the reserve arm of a hand-on reads beyond Core's segments (design note 8.3.3): the log as it stands, the
/// operator's wallet register and the catalogue's holding entries, and each reserve's accepted declaration. Nothing of
/// it asks an account what it holds.
pub struct ReserveBooks<'a, L: Entries = LogHandle> {
    /// The log, as it stands each time it is read.
    pub log: L,
    /// The operator's holding accounts, the wallet register.
    pub holdings: &'a RefCell<Holdings>,
    /// The catalogue: the holding entries and the accepted advertisements.
    pub catalogue: &'a Catalogue,
    /// The segments whose landing is in any state at all, taken from Core's segments before the mover runs.
    pub landings: std::collections::BTreeSet<(String, String)>,
}

impl<L: Entries> ReserveBooks<'_, L> {
    /// Where the log kept the value of segment `into` of `order`: the holder named on the public movement Core checked
    /// for that segment, the last one the log holds.
    fn logged(&self, order: &Id, into: &Id) -> Option<Held> {
        self.log
            .entries()
            .iter()
            .rev()
            .find_map(|(_, entry)| match entry {
                Entry::Verified(v) => match &v.what {
                    What::Evidence {
                        order: o,
                        segment,
                        movement: Some(movement),
                        ..
                    } if o == order && segment == into => movement.held.as_deref().cloned(),
                    _ => None,
                },
                Entry::Stated(_) => None,
            })
    }
}

impl<L: Entries> ReserveReads for ReserveBooks<'_, L> {
    fn history(&self) -> Vec<(Receipt, Entry)> {
        self.log.entries()
    }

    fn wallet_holder(&self, node: &str) -> Option<String> {
        self.holdings
            .borrow()
            .account(node)
            .map(|account| account.provider().to_owned())
    }

    fn catalogue_holding_is_operator(&self, node: &str) -> bool {
        self.catalogue
            .nodes()
            .holding(node)
            .is_some_and(|account| matches!(account.source, HoldingSource::Operator))
    }

    fn kept_holder(&self, order: &Id, into: &Id) -> Option<Held> {
        self.logged(order, into)
    }

    fn landing_known(&self, order: &Id, into: &Id) -> bool {
        self.landings
            .contains(&(order.as_str().to_owned(), into.as_str().to_owned()))
    }

    fn live_entry(&self, node: &str) -> Option<LiveEntry> {
        let account = self.catalogue.nodes().holding(node)?;
        match (&account.source, &account.address) {
            (HoldingSource::Reserve { owner, asset, .. }, Some(address)) => Some(LiveEntry {
                owner: owner.clone(),
                address: address.clone(),
                asset: asset.clone(),
            }),
            _ => None,
        }
    }

    fn declared(&self, provider: &str, node: &str) -> Option<(String, String)> {
        let ad = self.catalogue.accepted_advertisement(provider)?;
        let declared = ad
            .statement
            .offers
            .reserve
            .as_ref()?
            .declaration
            .holding_accounts
            .as_ref()?;
        declared
            .iter()
            .find(|d| d.node == node)
            .map(|d| (canonical_address(&d.address), d.asset.clone()))
    }

    fn address_elsewhere(&self, address: &str, provider: &str) -> bool {
        let address = canonical_address(address);
        let declared_by_another = self
            .catalogue
            .accepted_advertisements()
            .filter(|(other, _)| *other != provider)
            .any(|(_, ad)| {
                ad.statement
                    .offers
                    .reserve
                    .as_ref()
                    .and_then(|r| r.declaration.holding_accounts.as_ref())
                    .is_some_and(|list| {
                        list.iter()
                            .any(|d| canonical_address(&d.address) == address)
                    })
            });
        // A holding-account entry of the register that isn't this reserve's own.
        let in_another_entry = self.catalogue.nodes().holders().any(|(_, account)| {
            account.address.as_deref() == Some(address.as_str())
                && !matches!(&account.source, HoldingSource::Reserve { owner, .. } if owner == provider)
        });
        declared_by_another || in_another_entry
    }

    fn logged_held(&self, order: &Id, into: &Id) -> Option<Held> {
        self.logged(order, into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoEntries;

    impl Entries for NoEntries {
        fn entries(&self) -> Vec<(Receipt, Entry)> {
            Vec::new()
        }
    }

    fn id(text: &str) -> Id {
        Id::new(text).expect("an id")
    }

    const ADDRESS: &str = "0x52908400098527886e0f7030069857d2e4169ee7";

    fn catalogue_with_an_operator_entry() -> Catalogue {
        let mut catalogue = Catalogue::new();
        catalogue.add_public_node("polygon").expect("public");
        catalogue
            .publish_operator_module("operator-wallet")
            .expect("the operator's module");
        catalogue
            .register_public_holding("polygon", "operator-wallet", ADDRESS)
            .expect("the operator's entry");
        catalogue
    }

    /// What the reserve arm reads of the books: the operator's own entry is the operator's (G5), it is nobody's reserve
    /// entry (G6), its address is taken by another than a reserve (G13), the log holds no holder for a segment it
    /// kept none for (G5, G14), and a landing is known only for the segments `Segments` named (G5).
    // verifies: REQ-ORD-40, REQ-CAT-23
    #[test]
    fn the_books_name_the_operators_entry_the_address_taken_and_a_landing_known() {
        let catalogue = catalogue_with_an_operator_entry();
        let holdings = RefCell::new(Holdings::default());
        let books = ReserveBooks {
            log: NoEntries,
            holdings: &holdings,
            catalogue: &catalogue,
            landings: std::iter::once(("ord-1".to_owned(), "seg-1".to_owned())).collect(),
        };
        assert!(books.catalogue_holding_is_operator("polygon"));
        assert!(!books.catalogue_holding_is_operator("elsewhere"));
        assert_eq!(books.live_entry("polygon"), None, "no reserve owns it");
        assert_eq!(books.wallet_holder("polygon"), None);
        assert!(books.address_elsewhere(ADDRESS, "a-reserve"));
        assert!(
            !books.address_elsewhere("0x0000000000000000000000000000000000000001", "a-reserve")
        );
        assert_eq!(books.declared("a-reserve", "polygon"), None);
        assert_eq!(books.kept_holder(&id("ord-1"), &id("seg-1")), None);
        assert_eq!(books.logged_held(&id("ord-1"), &id("seg-1")), None);
        assert!(books.history().is_empty());
        assert!(books.landing_known(&id("ord-1"), &id("seg-1")));
        assert!(!books.landing_known(&id("ord-1"), &id("seg-2")));
    }

    /// The reserve's refusal as the mover knows it: its own four classes, and every other class is `NotNow`.
    // verifies: REQ-ORD-40
    #[test]
    fn a_refusal_is_the_movers_class_and_any_other_is_not_now() {
        use rutent_contracts::provider_role::NoDetail;
        let none = || NoDetail {};
        assert_eq!(
            refusal_class(&StartRefusal::NotHeld(none())),
            RefusalClass::NotHeld
        );
        assert_eq!(
            refusal_class(&StartRefusal::AnotherAmount(none())),
            RefusalClass::AnotherAmount
        );
        assert_eq!(
            refusal_class(&StartRefusal::AlreadyStarted(none())),
            RefusalClass::AlreadyStarted
        );
        for other in [
            StartRefusal::NotNow(none()),
            StartRefusal::WaitsOnPerson(none()),
            StartRefusal::Final(none()),
        ] {
            assert_eq!(refusal_class(&other), RefusalClass::NotNow, "{other:?}");
        }
    }
}
