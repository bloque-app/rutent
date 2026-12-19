//! A segment a reopened Core holds unread (`REQ-ORD-29`, `INV-3`, public issue #706).
//!
//! A segment handed over whose record, operation or start effect's logged time a reopening can't read back is held as
//! acted on: never handed over again (`SegmentsError::AlreadyActed`), and counted in the value in flight at the value it
//! states. It has no flight, so the stuck watch, which times a flight from its start, has nothing to time it by. Holding
//! it must not be silent, so:
//!
//! - **The stuck watch covers it** ([`Segments::unread_since`]): from its start effect's logged time where that reads,
//!   so a restart still doesn't reset the clock; where even that time can't be read there is no start to time it from,
//!   and the reopening's own clock is never taken for one, so the watch declares the part stuck at once.
//! - **The operator is told at the reopening** ([`Segments::raise_unread`]): one raise per unread segment, once (a later
//!   reopening finds the delivered raise in the log and raises nothing more), delivered
//!   where the channel takes it and recorded, naming the order, the part, the segment and why it couldn't be read.
//!
//! Neither retries, sweeps, rolls back nor hands anything over: the segment stays held as it was, and what the log
//! holds and how it reads are as before.

use rutent_contracts::core_internal::calls::{AppendFailure, Delivery, GeneralEntry, Log};
use rutent_contracts::core_internal::{
    Actor, Difference, Entry, Outcome, Raise, SegmentNotRead, TimeSource, VerifiedEntry,
    VerifiedKind, Violation, What, When,
};

use super::*;

/// A segment held unread: what the reopening kept of it, besides the exposure it holds.
#[derive(Debug, Clone)]
pub(super) struct Unread {
    /// The receipt of its start effect.
    pub(super) effect: Receipt,
    /// Why it couldn't be read back.
    pub(super) why: SegmentNotRead,
    /// When its start effect was logged, where that reads: what the stuck watch times it from. `None` where it doesn't.
    pub(super) since: Option<Reading>,
    /// Whether the log says its value moved on (settled, or a reversal completed): nothing is then held at its provider
    /// to time. Fixed at the reopening, from the inputs it read: a segment that settles or reverses after it is still
    /// timed from here, because the unread map isn't updated (the stuck watch skips a part that has ended).
    pub(super) moved_on: bool,
}

/// Whether the history holds a `segment_not_read` raise of `segment` of `order` that reached the operator. A raise
/// recorded as not delivered (`Failed`) doesn't count, nor does a raise of another kind.
fn raised_in(history: &[(Receipt, Entry)], order: &str, segment: &str) -> bool {
    history.iter().any(|(_, entry)| {
        matches!(
            entry,
            Entry::Verified(VerifiedEntry {
                what: What::Raise {
                    raise: Raise {
                        difference: Difference::SegmentNotRead { order: o, segment: s, .. },
                        ..
                    },
                },
                outcome: Outcome::Done {},
                ..
            }) if o.as_str() == order && s.as_str() == segment
        )
    })
}

/// Whether the inputs `inputs` say the value of `segment` of `order` moved on: it settled, or its reversal completed.
pub(super) fn moved_on(inputs: &[RecordedInput], order: &Id, segment: &Id) -> bool {
    inputs.iter().any(|i| {
        i.subject.order.as_str() == order.as_str()
            && i.subject
                .segment
                .as_ref()
                .is_some_and(|s| s.as_str() == segment.as_str())
            && matches!(
                i.observed,
                Observed::SegmentSettled { .. } | Observed::ReversalCompleted { .. }
            )
    })
}

impl Segments {
    /// How the stuck watch times `segment` of `order`, where a reopened Core holds it unread and its value is still held
    /// at its provider: `Some(Some(since))` from its start effect's logged time, `Some(None)` where that time can't be
    /// read either, so there is no start to time it from and it is declared stuck at once (never from the reopening's
    /// clock). `None` for a segment that isn't held unread, or that the log says moved on or a recalculation retired.
    pub fn unread_since(&self, order: &Id, segment: &Id) -> Option<Option<Reading>> {
        let unread = self
            .unread
            .get(&(order.as_str().to_owned(), segment.as_str().to_owned()))?;
        if unread.moved_on || self.retired(order, segment) {
            return None;
        }
        Some(unread.since)
    }

    /// Raises to the operator each segment the reopening holds unread, once: a delivered notice (where the channel takes
    /// it) naming its order, part and segment and why it couldn't be read back, recorded in the log citing the segment's
    /// start effect. A segment `history` already holds a delivered (`Done`) raise of is not raised again at a later
    /// reopening, as `UnlistedNetwork` isn't (`closing/public_end.rs`); a raise recorded as not delivered (`Failed`) is
    /// raised again. Advisory: it moves nothing and changes no state (ADR-0009). Each is tried even where an earlier one
    /// couldn't be recorded: the notice is delivered before it is recorded, and the stuck watch declares the part stuck
    /// whatever became of the record.
    ///
    /// # Errors
    ///
    /// The first append the log refused or couldn't take now.
    pub fn raise_unread(
        &self,
        desk: RaiseDesk<'_>,
        history: &[(Receipt, Entry)],
    ) -> Result<Vec<Receipt>, AppendFailure> {
        let RaiseDesk {
            log,
            clock,
            fresh,
            operator,
            core,
        } = desk;
        let mut first = Ok(());
        let mut appended = Vec::new();
        for ((order, segment), unread) in &self.unread {
            if unread.moved_on
                || self.retired_by_name(order, segment)
                || raised_in(history, order, segment)
            {
                continue;
            }
            let raised = (|| {
                let (Some(order), Some(segment)) = (Id::new(order), Id::new(segment)) else {
                    eprintln!(
                        "rutent-core: no notice sent for an unread segment: its order or segment is not an id"
                    );
                    return Err(AppendFailure::Refused(Violation("an order is an id")));
                };
                let part = self
                    .orders
                    .get(order.as_str())
                    .and_then(|t| {
                        t.order.parts.iter().find(|p| {
                            p.segments
                                .iter()
                                .any(|s| s.segment_id.as_str() == segment.as_str())
                        })
                    })
                    .and_then(|p| Id::new(p.part_id.as_str()))
                    .ok_or_else(|| {
                        // No part to name, so no notice can be sent for this segment; the stuck watch still times it.
                        eprintln!(
                            "rutent-core: no notice sent for unread segment {segment} of order {order}: its part is not one Core follows"
                        );
                        AppendFailure::Refused(Violation(
                            "an unread segment is in a part of an order Core follows",
                        ))
                    })?;
                let at = clock
                    .now()
                    .timestamp()
                    .ok_or(AppendFailure::Refused(Violation(
                        "Core's clock reads a time a timestamp can hold",
                    )))?;
                let raise = Raise {
                    raise: fresh.id(),
                    difference: rutent_contracts::core_internal::Difference::SegmentNotRead {
                        order,
                        part,
                        segment,
                        why: unread.why,
                    },
                    cites: vec![unread.effect.clone()],
                    at,
                };
                raise.check().map_err(AppendFailure::Refused)?;
                let delivered = matches!(operator.raise(&raise), Delivery::Delivered);
                let outcome = if delivered {
                    Outcome::Done {}
                } else {
                    Outcome::Failed {}
                };
                append(log, &built(core, &raise, outcome)?)
            })();
            match raised {
                Ok(receipt) => appended.push(receipt),
                Err(failure) => {
                    if first.is_ok() {
                        first = Err(failure);
                    }
                }
            }
        }
        first.map(|()| appended)
    }

    /// Whether a recalculation retired `segment` of `order`, by their names.
    fn retired_by_name(&self, order: &str, segment: &str) -> bool {
        match (Id::new(order), Id::new(segment)) {
            (Some(order), Some(segment)) => self.retired(&order, &segment),
            _ => false,
        }
    }
}

fn built(core: &Actor, raise: &Raise, outcome: Outcome) -> Result<GeneralEntry, AppendFailure> {
    let entry = Entry::Verified(VerifiedEntry {
        kind: VerifiedKind::Verified,
        who: core.clone(),
        what: What::Raise {
            raise: raise.clone(),
        },
        when: When {
            at: raise.at.clone(),
            source: TimeSource::CoreClock,
        },
        outcome,
    });
    entry.check().map_err(AppendFailure::Refused)?;
    GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)
}

/// Appends the raise's entry, tried again while the log can't take it now (`INV-8`).
fn append(log: &mut dyn Log, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
    let mut last = AppendFailure::Unavailable;
    for _ in 0..APPEND_TRIES {
        match log.append(entry) {
            Ok(receipt) => return Ok(receipt),
            Err(AppendFailure::Unavailable) => last = AppendFailure::Unavailable,
            Err(refused) => return Err(refused),
        }
    }
    Err(last)
}
