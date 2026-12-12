//! Where an accepted order stands at its end, read from the log (`T-030-15b`; intake 2.1.0).
//!
//! The told stream used to stop at `accepted`. [`standing`] follows an accepted order to its end from what the log
//! holds of it: the inputs it recorded for the order and the state Core follows the order in. It reads no state of its
//! own, so a Core that reopened tells the same.
//!
//! - **Delivered** where the order is complete: the evidence of the last settlement the log recorded for it (a segment
//!   settled, or a stuck part the operators resolved to the destination), and when the log recorded it.
//! - **Stuck** where the order is stuck: the reason of the last stuck declaration the log recorded for it.
//! - **Stuck, settled** where the operators resolved a stuck order back to its origin: the same class, with where the
//!   value went, the evidence and when.
//!
//! Anything else, or an order whose log holds no such input, is left as it was told: `accepted`.

use rutent_contracts::core_internal::{Entry, Receipt, What};
use rutent_contracts::intake::{Resolution, SettledTo, Status, StuckClass};
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_contracts::state_machine::{Observed, OrderState, ResolvedTo, StuckReason};

/// The status an accepted `order` stands at, in `state` (the state Core follows it in), as `history` records it, or
/// `None` where it is still told as accepted.
pub fn standing(order: &Id, state: OrderState, history: &[(Receipt, Entry)]) -> Option<Status> {
    let mut delivery: Option<(Id, Timestamp)> = None;
    let mut declared: Option<StuckReason> = None;
    let mut to_origin: Option<(Id, Timestamp)> = None;
    for (_, entry) in history {
        let Entry::Verified(verified) = entry else {
            continue;
        };
        let What::Input { input } = &verified.what else {
            continue;
        };
        if input.subject.order.as_str() != order.as_str() {
            continue;
        }
        let at = || Timestamp::new(input.recorded_at.as_str());
        let evidence_id =
            |evidence: &rutent_contracts::state_machine::Id| Id::new(evidence.as_str());
        match &input.observed {
            Observed::SegmentSettled { evidence } => {
                delivery = Some((evidence_id(evidence)?, at()?));
            }
            Observed::StuckDeclared { reason } => {
                declared = Some(*reason);
                to_origin = None;
            }
            Observed::StuckResolved {
                to: ResolvedTo::Destination,
                evidence,
            } => {
                delivery = Some((evidence_id(evidence)?, at()?));
            }
            Observed::StuckResolved {
                to: ResolvedTo::Origin,
                evidence,
            } => {
                to_origin = Some((evidence_id(evidence)?, at()?));
            }
            _ => {}
        }
    }
    let class = |reason: StuckReason| match reason {
        StuckReason::OverTime => StuckClass::OverTime,
        StuckReason::Dispute => StuckClass::Dispute,
    };
    match state {
        OrderState::Complete => delivery.map(|(evidence, at)| Status::Delivered { evidence, at }),
        OrderState::Stuck => declared.map(|reason| Status::Stuck {
            class: class(reason),
            resolution: None,
        }),
        OrderState::EndedWithoutCompleting | OrderState::Failed => {
            let (evidence, at) = to_origin?;
            Some(Status::Stuck {
                class: class(declared?),
                resolution: Some(Resolution {
                    to: SettledTo::Origin,
                    evidence,
                    at,
                }),
            })
        }
        _ => None,
    }
}
