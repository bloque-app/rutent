//! The providers' statements Core holds that the log has not taken yet, written before a provider's keys change.
//!
//! The log attributes a statement when it takes it, by the keys listed then. So a statement still waiting for the log
//! goes in before a change that retires a key: an advertisement that drops it, a release revoked or accepted again with
//! another key, a protocol cutover.

use std::borrow::Cow;

use rutent_contracts::core_internal::calls::{AppendFailure, GeneralEntry, Log};
use rutent_contracts::core_internal::{Attribution, Entry, Receipt, Violation};
use rutent_contracts::router_api::Id;

use crate::arrival::Arrivals;
use crate::reversal::Reversals;
use crate::segments::Segments;
use crate::stuck::Mover;

/// A statement built and not taken yet: its entry, and where its receipt is kept once the log takes it.
pub(crate) type Unwritten<'a> = (Cow<'a, GeneralEntry>, &'a mut Option<Receipt>);

/// The statement `entry`, kept with where its receipt goes; `None` for one the general handle doesn't take.
pub(crate) fn held<'a>(entry: &Entry, receipt: &'a mut Option<Receipt>) -> Option<Unwritten<'a>> {
    let entry = GeneralEntry::try_from(entry.clone()).ok()?;
    Some((Cow::Owned(entry), receipt))
}

/// Who makes the statement of `entry`, and when Core received it.
fn claimed(entry: &GeneralEntry) -> Option<(&Id, i128)> {
    let Entry::Stated(stated) = entry.entry() else {
        return None;
    };
    let Attribution::Unverified { claimed_by } = &stated.attribution else {
        return None;
    };
    Some((&claimed_by.acts, stated.received_at.unix_nanos()))
}

/// Writes every statement of `maker`'s still waiting for the log, or of every maker's where none is named, the oldest
/// received first. Answers why for each one the log refused for good: it stays where it was, and the rest go on.
///
/// # Errors
///
/// As the log couldn't take one now: nothing after it is tried, and what is left goes in on a later call.
pub fn write(
    maker: Option<&str>,
    segments: &mut Segments,
    reversals: &mut Reversals,
    mover: &mut Mover,
    arrivals: &mut Arrivals,
    log: &mut dyn Log,
) -> Result<Vec<Violation>, AppendFailure> {
    let mut held: Vec<(i128, Unwritten<'_>)> = segments
        .unwritten()
        .chain(reversals.unwritten())
        .chain(mover.unwritten())
        .chain(arrivals.unwritten())
        .filter(|(_, receipt)| receipt.is_none())
        .filter_map(|(entry, receipt)| {
            let (by, received) = claimed(&entry)?;
            maker
                .is_none_or(|maker| by.as_str() == maker)
                .then_some(received)
                .map(|received| (received, (entry, receipt)))
        })
        .collect();
    held.sort_by_key(|(received, _)| *received);
    let mut refused = Vec::new();
    for (_, (entry, receipt)) in held {
        match crate::segments::append_general(log, &entry) {
            Ok(taken) => *receipt = Some(taken),
            Err(AppendFailure::Refused(why)) => refused.push(why),
            Err(unavailable) => return Err(unavailable),
        }
    }
    Ok(refused)
}
