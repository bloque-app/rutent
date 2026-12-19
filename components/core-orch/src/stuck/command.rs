//! The operator's decided commands that resolve a stuck order, as Core's own entry points (`T-020-61`, item 4;
//! `REQ-AUZ-4`, `REQ-AUZ-1`, `AC-6`): the deployment hands a command to Core over the same ports Core's schedule runs on
//! ([`Ports`]), and every step is Core's, through policy.
//!
//! - [`decide_stuck`]: the decide step of an order's stuck part, asked of policy ([`Stuck::decide`](super::Stuck::decide)):
//!   the part is the order's, as Core started it, never the caller's to name.
//! - [`move_stuck`]: the move step, carrying a decided resolution out through the production mover, policy deciding it
//!   and the effect recorded before the platform is asked ([`Stuck::carry_out`](super::Stuck::carry_out)). A hand-on's
//!   withdrawal done this way is handed on, and its linked order run, by Core's own run on its next tick.
//!
//! No single actor both decides the outcome and moves value: that is `Stuck`'s rule and policy's, held here as
//! everywhere.

use rutent_contracts::core_internal::calls::AppendFailure;
use rutent_contracts::core_internal::{Actor, Decided, Decision, Receipt, Resolution};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::router_api::Id;

use super::{
    Carrying, Confirming, Deciding, Declining, Moved, Moving, ResolveError, Resolved, Stated,
};
use crate::schedule::Ports;

/// The decide step of `order`'s stuck part, by `decider`, naming `resolution` and the evidence relied on, asked of policy
/// (`REQ-AUZ-4`). The part is the one of the order, as Core started it, that Core holds stuck: any part of a split order.
///
/// # Errors
///
/// [`ResolveError::NotStuck`] where Core started no such order; otherwise as [`Stuck::decide`](super::Stuck::decide).
pub fn decide_stuck(
    ports: &mut dyn Ports,
    order: &Id,
    decider: &Actor,
    resolution: &Resolution,
    evidence: &[Digest],
) -> Result<Decision, ResolveError> {
    // The part Core holds stuck, of the order as Core started it: any part of a split order, never one the caller names.
    let part = ports
        .intake()
        .started(order)
        .map(crate::intake::Started::parts)
        .unwrap_or_default()
        .into_iter()
        .map(|placed| placed.part)
        .find(|part| ports.stuck().is_stuck(order, part))
        .ok_or(ResolveError::NotStuck)?;
    let history = ports.history();
    let mut decided = Err(ResolveError::Append(AppendFailure::Unavailable));
    ports.with_stuck(&mut |stuck, parts, policy, _| {
        decided = stuck.decide(
            parts,
            policy,
            Deciding {
                order,
                part: &part,
                decider,
                resolution,
                evidence,
            },
            &history,
        );
    });
    ports.fed();
    decided
}

/// The move step of `order`'s stuck part, by `mover`, carrying out `carries_out`, the decide step's decision: policy
/// decides it, and the production mover hands the platform the effect it records (`REQ-AUZ-4`).
///
/// # Errors
///
/// As [`Stuck::carry_out`](super::Stuck::carry_out); [`ResolveError::Append`] where the deployment lent nothing.
pub fn move_stuck(
    ports: &mut dyn Ports,
    order: &Id,
    carries_out: &Decided,
    mover: &Actor,
) -> Result<Moved, ResolveError> {
    let core = ports.actors().core;
    let mut moved = Err(ResolveError::Append(AppendFailure::Unavailable));
    ports.with_mover(&mut |stuck, parts, policy, delivering| {
        moved = stuck.carry_out(
            parts,
            policy,
            delivering,
            Moving {
                order,
                carries_out,
                mover,
                core: &core,
            },
        );
    });
    ports.fed();
    moved
}

/// The report a confirmation or a decline names, as the confirmer or decliner read it: its outcome, its version and the
/// receipt of the evidence it named (`REQ-AUZ-4`): all three must be the current report's, so a mover can't change its
/// word after the other actor committed.
#[derive(Debug, Clone, Copy)]
pub struct ConfirmedReport<'a> {
    /// The outcome the report states.
    pub outcome: Resolved,
    /// Its version.
    pub version: u64,
    /// The receipt of the evidence it named.
    pub evidence: &'a Receipt,
}

/// The part of `order` Core holds stuck, and the effect of the move whose outcome is unknown, for `carries_out`.
fn unknown_move(
    ports: &mut dyn Ports,
    order: &Id,
    carries_out: &Decided,
) -> Result<(Id, Receipt), ResolveError> {
    let part = ports
        .intake()
        .started(order)
        .map(crate::intake::Started::parts)
        .unwrap_or_default()
        .into_iter()
        .map(|placed| placed.part)
        .find(|part| ports.stuck().is_stuck(order, part))
        .ok_or(ResolveError::NotStuck)?;
    let effect = ports
        .stuck()
        .unknown_move_effect(carries_out)
        .ok_or(ResolveError::NoDecision)?;
    Ok((part, effect))
}

/// The statement `bytes` taken through the mover as evidence about the move `effect` of `order`'s `part`: Core parses and
/// verifies it, and the log records it, so the history read after it holds the entry the evidence names.
fn taken(
    ports: &mut dyn Ports,
    order: &Id,
    part: &Id,
    effect: &Receipt,
    bytes: &[u8],
) -> Result<Stated, ResolveError> {
    let core = ports.actors().core;
    let mut taken = Err(ResolveError::Append(AppendFailure::Unavailable));
    ports.with_mover(&mut |_, parts, _, delivering| {
        taken = delivering
            .statement(
                parts,
                &Carrying {
                    order,
                    part,
                    core: &core,
                    again: false,
                },
                effect,
                bytes,
            )
            .map_err(ResolveError::StatementNotTaken);
    });
    taken
}

/// The report of a move's outcome, now known, by `reporter`: `outcome` (done or failed), on `statement`, the bytes of a
/// provider's signed statement about the move. Core alone parses and verifies them through the mover
/// ([`Delivering::statement`](super::Delivering::statement)); the caller never says what they state (`T-030-18`).
/// Policy decides the report, and a permitted one settles nothing until another actor confirms it. The statement is
/// recorded before policy is asked, because the policy's question names its receipt: a refused actor leaves the
/// statement on the log and no report.
///
/// # Errors
///
/// [`ResolveError::StatementNotTaken`] where the statement isn't taken as evidence; otherwise as
/// [`Stuck::known_outcome`](super::Stuck::known_outcome).
pub fn report_stuck_outcome(
    ports: &mut dyn Ports,
    order: &Id,
    carries_out: &Decided,
    reporter: &Actor,
    outcome: Resolved,
    statement: &[u8],
) -> Result<Moved, ResolveError> {
    let (part, effect) = unknown_move(ports, order, carries_out)?;
    let core = ports.actors().core;
    let evidence = taken(ports, order, &part, &effect, statement)?;
    let history = ports.history();
    let mut reported = Err(ResolveError::Append(AppendFailure::Unavailable));
    ports.with_mover(&mut |stuck, parts, policy, _| {
        reported = stuck.known_outcome(
            parts,
            policy,
            Moving {
                order,
                carries_out,
                mover: reporter,
                core: &core,
            },
            outcome,
            &evidence,
            &history,
        )
    });
    ports.fed();
    reported
}

/// The confirmation of the report `report` of a move's outcome, by `confirmer`, on its own `statement` (bytes, as
/// [`report_stuck_outcome`] takes them): only an actor of another party and login than the mover. Policy decides it
/// (`ConfirmOutcome`), and a permitted one settles the move (`T-030-18`). As the report's, the statement is recorded
/// before policy is asked.
///
/// # Errors
///
/// As [`report_stuck_outcome`], and [`Stuck::confirm_outcome`](super::Stuck::confirm_outcome)'s.
pub fn confirm_stuck_outcome(
    ports: &mut dyn Ports,
    order: &Id,
    carries_out: &Decided,
    confirmer: &Actor,
    report: ConfirmedReport<'_>,
    statement: &[u8],
) -> Result<Moved, ResolveError> {
    let (part, effect) = unknown_move(ports, order, carries_out)?;
    let core = ports.actors().core;
    let evidence = taken(ports, order, &part, &effect, statement)?;
    let history = ports.history();
    let mut confirmed = Err(ResolveError::Append(AppendFailure::Unavailable));
    ports.with_mover(&mut |stuck, parts, policy, _| {
        confirmed = stuck.confirm_outcome(
            parts,
            policy,
            Confirming {
                order,
                carries_out,
                confirmer,
                outcome: report.outcome,
                report: report.version,
                reported_with: report.evidence,
                evidence: &evidence,
                core: &core,
            },
            &history,
        )
    });
    ports.fed();
    confirmed
}

/// The decline of the report `report` of a move's outcome, by `decliner`, on its own `statement`: a decline settles
/// nothing and frees nothing, the part stays held, and a new report is admitted in its place (`T-030-18`).
///
/// # Errors
///
/// As [`confirm_stuck_outcome`], with [`Stuck::decline_outcome`](super::Stuck::decline_outcome)'s.
pub fn decline_stuck_outcome(
    ports: &mut dyn Ports,
    order: &Id,
    carries_out: &Decided,
    decliner: &Actor,
    report: ConfirmedReport<'_>,
    statement: &[u8],
) -> Result<Moved, ResolveError> {
    let (part, effect) = unknown_move(ports, order, carries_out)?;
    let evidence = taken(ports, order, &part, &effect, statement)?;
    let history = ports.history();
    let mut declined = Err(ResolveError::Append(AppendFailure::Unavailable));
    ports.with_mover(&mut |stuck, parts, policy, _| {
        declined = stuck.decline_outcome(
            parts,
            policy,
            Declining {
                order,
                carries_out,
                decliner,
                outcome: report.outcome,
                report: report.version,
                reported_with: report.evidence,
                evidence: &evidence,
            },
            &history,
        )
    });
    ports.fed();
    declined
}
