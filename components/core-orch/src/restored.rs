//! Orders held since the state machine's restore (`T-030-06` (3), the milestone reviewer's ruling of 2026-12-04).
//!
//! A restore from a backup loses what the state machine took after the backup. The log still holds it, but Core can't
//! read the state the store lost, so it doesn't act on it: when the core host first starts on a restored store, it
//! compares the log's orders with the store's, and each order the store lacks is held ([`hold`], an `order_held`
//! entry). A held order's inputs are not fed and nothing runs on it (intake's held gate, `T-020-46`), until the
//! operator releases it ([`release_held`]): a decided action that only the deployment operator's login holding
//! `release_held` is permitted, whose effect and `done` result the log records. Then the core host feeds the order's
//! inputs from the log, in order, and the order carries on.
//!
//! The holds in force are read from the log alone ([`holds_in`]), so a Core that reopens holds the same orders.

use std::collections::BTreeMap;

use rutent_contracts::core_internal::calls::{AppendFailure, Decisions, Log};
use rutent_contracts::core_internal::{
    Action, Actor, Answer, DecisionRequest, Entry, Outcome, Receipt, What,
};
use rutent_contracts::router_api::Id;
use rutent_contracts::router_api::Timestamp;

use crate::rounds::Fresh;
use crate::segments::journal::{append_general, verified};
use crate::snapshot::Clock;

/// The holds in force in `history`, the log's own entries: each `order_held` entry's receipt, by its order, unless a
/// `release_held` effect citing it has a `done` result.
pub fn holds_in(history: &[(Receipt, Entry)]) -> BTreeMap<String, Receipt> {
    let verified = || {
        history.iter().filter_map(|(receipt, entry)| match entry {
            Entry::Verified(v) => Some((receipt, v)),
            Entry::Stated(_) => None,
        })
    };
    let mut holds = BTreeMap::new();
    for (receipt, v) in verified() {
        if let What::OrderHeld { order, .. } = &v.what {
            holds.insert(order.as_str().to_owned(), receipt.clone());
        }
    }
    for (effect, v) in verified() {
        let What::Effect {
            action: Action::ReleaseHeld { order, hold },
            ..
        } = &v.what
        else {
            continue;
        };
        let done = verified().any(|(_, w)| {
            matches!(&w.what, What::Result { effect: of } if of == effect)
                && w.outcome == (Outcome::Done {})
        });
        if done && holds.get(order.as_str()) == Some(hold) {
            holds.remove(order.as_str());
        }
    }
    holds
}

fn now(clock: &dyn Clock) -> Result<Timestamp, AppendFailure> {
    clock.now().timestamp().ok_or(AppendFailure::Refused(
        rutent_contracts::core_internal::Violation(
            "Core's clock reads a time a timestamp can hold",
        ),
    ))
}

fn built_with(
    who: &Actor,
    what: What,
    at: &Timestamp,
    outcome: Outcome,
) -> Result<rutent_contracts::core_internal::calls::GeneralEntry, AppendFailure> {
    let entry = verified(who, what, at, outcome);
    entry.check().map_err(AppendFailure::Refused)?;
    rutent_contracts::core_internal::calls::GeneralEntry::try_from(entry)
        .map_err(AppendFailure::Refused)
}

/// Holds `order` for the operator, found missing from the state machine restored by `restore`: the `order_held` entry,
/// written by `core`, observed.
///
/// # Errors
///
/// The log's refusal or failure, or a clock that gives no time.
pub fn hold(
    log: &mut dyn Log,
    core: &Actor,
    clock: &dyn Clock,
    order: &Id,
    restore: &Id,
) -> Result<Receipt, AppendFailure> {
    append_general(
        log,
        &built_with(
            core,
            What::OrderHeld {
                order: order.clone(),
                restore: restore.clone(),
            },
            &now(clock)?,
            Outcome::Observed {},
        )?,
    )
}

/// A release asked for.
#[derive(Debug, Clone)]
pub struct Release<'a> {
    /// The held order.
    pub order: &'a Id,
    /// Who asks: the operator's login. Policy decides whether it may.
    pub caller: &'a Actor,
    /// Core, whose records the effect and its result are.
    pub core: &'a Actor,
}

/// A release decided and recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Released {
    /// The permitting decision's receipt.
    pub decision: Receipt,
    /// The effect's receipt.
    pub effect: Receipt,
    /// The effect's `done` result.
    pub result: Receipt,
}

/// Why nothing was released.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotReleased {
    /// The order isn't held since a restore: nothing was asked or recorded. An order held because its inputs can't be
    /// read back (`T-020-46`) is no such order: no release feeds it.
    NotHeld,
    /// Policy didn't permit it: no effect was recorded, and the order stays held.
    NotPermitted(Answer),
    /// The log refused or failed an append, or the clock gave no time. Before the effect's result, the order stays
    /// held, and the operator asks again.
    Append(AppendFailure),
}

impl From<AppendFailure> for Box<NotReleased> {
    fn from(failure: AppendFailure) -> Self {
        Box::new(NotReleased::Append(failure))
    }
}

/// Releases an order held since the state machine's restore, its hold's receipt read from `holds` ([`holds_in`]):
/// policy decides `release_held` as the caller's own act; on the permit, Core records the effect and then its `done`
/// result. Nothing outside the log carries it out: the core host feeds the order's inputs once this returns.
///
/// # Errors
///
/// [`NotReleased`], which names where it stopped.
pub fn release_held(
    log: &mut dyn Log,
    decisions: &mut dyn Decisions,
    clock: &dyn Clock,
    fresh: &mut dyn Fresh,
    holds: &BTreeMap<String, Receipt>,
    release: &Release<'_>,
) -> Result<Released, Box<NotReleased>> {
    let hold = holds
        .get(release.order.as_str())
        .ok_or_else(|| Box::new(NotReleased::NotHeld))?;
    let action = Action::ReleaseHeld {
        order: release.order.clone(),
        hold: hold.clone(),
    };
    let request = DecisionRequest {
        request: fresh.id(),
        caller: release.caller.clone(),
        action: action.clone(),
        at: now(clock)?,
    };
    let decision = decisions.decide(&request)?;
    let Some(permit) = decision.permit() else {
        return Err(Box::new(NotReleased::NotPermitted(decision.outcome)));
    };
    let effect = append_general(
        log,
        &built_with(
            release.core,
            What::Effect {
                action,
                decision: permit.clone(),
            },
            &now(clock)?,
            Outcome::ToTakeEffect {},
        )?,
    )?;
    let result = append_general(
        log,
        &built_with(
            release.core,
            What::Result {
                effect: effect.clone(),
            },
            &now(clock)?,
            Outcome::Done {},
        )?,
    )?;
    Ok(Released {
        decision: decision.receipt,
        effect,
        result,
    })
}
