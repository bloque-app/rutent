//! The takeover of the providers' state journal (`T-031-11`, the milestone reviewer's ruling of 2026-12-07).
//!
//! A manual operator action that raises the journal's term, so the host whose copy is taken over becomes the primary
//! and the old one is fenced. It is a decided action like releasing a held order: policy decides `takeover` as the
//! caller's own act, which only the deployment operator's login holding that permission is permitted, one login for
//! each takeover and no other grant implying it. The log records, before the journal's frame is appended: the
//! decision (who, when, the copy and both terms), a refusal too, and the permitted action's effect. The journal's
//! frame follows, and the effect's result is `done` where it was appended and `failed` where the journal refused it
//! (the copy lacks a frame a replica holds, or a majority didn't confirm).

use rutent_contracts::core_internal::calls::{AppendFailure, Decisions, Log};
use rutent_contracts::core_internal::{
    Action, Actor, Answer, DecisionRequest, Outcome, Receipt, What,
};
use rutent_contracts::router_api::{Id, Timestamp};

use crate::rounds::Fresh;
use crate::segments::journal::{append_general, verified};
use crate::snapshot::Clock;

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

/// A takeover asked for.
#[derive(Debug, Clone)]
pub struct Takeover<'a> {
    /// The copy taken over: this host's copy of the journal, by the name its settings give it.
    pub copy: &'a Id,
    /// The term the journal holds.
    pub old_term: u64,
    /// Who asks: the operator's login. Policy decides whether it may.
    pub caller: &'a Actor,
    /// Core, whose records the effect and its result are.
    pub core: &'a Actor,
}

/// A takeover decided and carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TookOver {
    /// The permitting decision's receipt.
    pub decision: Receipt,
    /// The effect's receipt, written before the journal's frame.
    pub effect: Receipt,
    /// The effect's `done` result.
    pub result: Receipt,
    /// The term the journal holds now.
    pub term: u64,
}

/// Why nothing was taken over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotTookOver {
    /// Policy didn't permit it: the refused decision is in the log, no effect was recorded, and the journal is
    /// untouched.
    NotPermitted(Answer),
    /// The log refused or failed an append, or the clock gave no time, before the journal was touched.
    Append(AppendFailure),
    /// The journal refused: the effect is in the log with a `failed` result, and the term is unchanged.
    Refused {
        /// The effect's receipt.
        effect: Receipt,
        /// The `failed` result's receipt.
        result: Receipt,
        /// Why, as the journal said it.
        why: String,
    },
}

impl From<AppendFailure> for Box<NotTookOver> {
    fn from(failure: AppendFailure) -> Self {
        Box::new(NotTookOver::Append(failure))
    }
}

/// Takes the journal over, `take` being the journal's own takeover: policy decides first, the effect is recorded, and
/// only then `take` appends the term's frame, so the log never lacks a takeover the journal holds. It is given the
/// permitted caller's login, which the frame names, and answers the new term or why it refused.
///
/// # Errors
///
/// [`NotTookOver`], which names where it stopped.
pub fn take_over(
    log: &mut dyn Log,
    decisions: &mut dyn Decisions,
    clock: &dyn Clock,
    fresh: &mut dyn Fresh,
    takeover: &Takeover<'_>,
    take: &mut dyn FnMut(&str) -> Result<u64, String>,
) -> Result<TookOver, Box<NotTookOver>> {
    let action = Action::Takeover {
        copy: takeover.copy.clone(),
        old_term: takeover.old_term,
        new_term: takeover.old_term + 1,
    };
    let request = DecisionRequest {
        request: fresh.id(),
        caller: takeover.caller.clone(),
        action: action.clone(),
        at: now(clock)?,
    };
    let decision = decisions.decide(&request)?;
    let Some(permit) = decision.permit() else {
        return Err(Box::new(NotTookOver::NotPermitted(decision.outcome)));
    };
    let effect = append_general(
        log,
        &built_with(
            takeover.core,
            What::Effect {
                action,
                decision: permit.clone(),
            },
            &now(clock)?,
            Outcome::ToTakeEffect {},
        )?,
    )?;
    match take(takeover.caller.acts.as_str()) {
        Ok(term) => {
            let result = append_general(
                log,
                &built_with(
                    takeover.core,
                    What::Result {
                        effect: effect.clone(),
                    },
                    &now(clock)?,
                    Outcome::Done {},
                )?,
            )?;
            Ok(TookOver {
                decision: decision.receipt,
                effect,
                result,
                term,
            })
        }
        Err(why) => {
            let result = append_general(
                log,
                &built_with(
                    takeover.core,
                    What::Result {
                        effect: effect.clone(),
                    },
                    &now(clock)?,
                    Outcome::Failed {},
                )?,
            )?;
            Err(Box::new(NotTookOver::Refused {
                effect,
                result,
                why,
            }))
        }
    }
}
