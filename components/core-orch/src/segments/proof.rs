//! A reserve's signed failure of the withdrawal Core waits on, taken (`T-030-21`, `REQ-ORD-40`, `REQ-ORD-20`).
//!
//! The first segment is the reserve's withdrawal: before the reserve proves it, no value has moved. A reserve that
//! answers Core's status question with its own signed failure, naming the transaction asked about, cancels it: the part
//! ends cancelled and no later segment is handed over, exactly as a withdrawal's failed result ends it. Only a first
//! segment that is a withdrawal, handed over and waiting for its proof ([`Segments::awaiting_withdrawal_proof`]) is
//! cancelled this way; any other segment, and any part with more moved, is the stuck check's.

use rutent_contracts::core_internal::Outcome;
use rutent_contracts::router_api::Id;
use rutent_contracts::state_machine::Observed;

use super::{Live, Parts, SegmentOutcome, Segments, SegmentsError};

impl Segments {
    /// Cancels the withdrawal `segment` of `live`'s order on its reserve's signed failure: its effect's failed result,
    /// the part's `cancelled` input, its exposure released, its outcome final. Each step is built once and appended
    /// until the log takes it.
    ///
    /// # Errors
    ///
    /// [`SegmentsError::Plan`] where the segment isn't a first withdrawal waiting for its proof; the log's refusal
    /// otherwise, in which case the same call again carries on from where it stopped.
    pub fn cancel_withdrawal(
        &mut self,
        parts: &mut Parts<'_>,
        live: &Live<'_>,
        segment: &Id,
    ) -> Result<SegmentOutcome, SegmentsError> {
        let at = (live.order.as_str().to_owned(), segment.as_str().to_owned());
        if self
            .awaiting_withdrawal_proof(live.order, segment)
            .is_none()
        {
            return Err(SegmentsError::Plan(
                "only a first withdrawal waiting for its proof is cancelled on its reserve's failure",
            ));
        }
        // A part the stuck check declared stuck, or one resolved, is the operator's: a failure the reserve signs after
        // that cancels nothing, and the order stays for its decision (`REQ-ORD-28`, `T-020-11`).
        if self.stuck(live.order, live.part) || self.ended_by_resolution(live.order, live.part) {
            return Err(SegmentsError::Plan(
                "a stuck or resolved part is not cancelled on its reserve's failure",
            ));
        }
        self.end(parts, live, &at)?;
        self.result(parts, live, &at, Outcome::Failed {})?;
        self.input(
            parts,
            live,
            &at,
            "cancelled",
            None,
            Observed::WithdrawalCancelled {},
        )?;
        parts.exposures.release(live.order, segment);
        let outcome = SegmentOutcome::WithdrawalCancelled;
        self.finish(&at, &outcome)?;
        Ok(outcome)
    }
}
