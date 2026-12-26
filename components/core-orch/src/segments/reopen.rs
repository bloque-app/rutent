//! The segments rebuilt from the log when Core reopens (`T-020-46`, finding 3 of `M3`'s milestone review; `NFR-6`,
//! `INV-8`, `REQ-ORD-8`).
//!
//! The log is Core's durable record, so a Core that reopens reads its segments back from it, as `Closing::recorded`,
//! `Holds::recorded` and the proven starts (`HandOn::recover_starts`) already do:
//!
//! - **The orders followed**: every order whose `route_chosen` the log holds, moved by every input recorded about it
//!   since, in order ([`Segments::follow_recorded`]).
//! - **The effects acted on**: every effect the log holds, whatever its action. An effect is acted on only after its
//!   entry is in the log (`INV-7`), so the log names every one a Core acted on, and a reopened Core acts on none of them
//!   again, by a segment or a stuck resolution alike (`INV-8`).
//! - **The transactions**: every transaction the log names ([`Issued::recorded`]), so a fresh one is none of them.
//! - **Each segment handed over**: its `move_value` effect, the transaction and the signed operation of the operator's
//!   question about it (the bytes the evidence store keeps behind the question's commitment), and its outcome as the
//!   inputs recorded about it say. A segment the log settled is settled again on what its provider's result, kept
//!   behind its commitment, gave out, as the judge counted it when the result was received; a failed one is failed.
//!   A segment whose effect the log holds with no final input is one whose operation may have been carried out, its
//!   answer lost with the Core that stopped: it is never carried out again ([`SegmentsError::AlreadyActed`]), it stays
//!   in flight, held, and its value is in motion (`part-waits-for-value-in-motion`) until its outcome is settled the
//!   way an unknown one is. Asking the platform again under its transaction is a later choice (the notes' gaps).
//! - **The value in flight** ([`Exposures`]): every segment in flight held at its provider at the amount its
//!   operation moved, every stuck order marked, so a provider with a segment left unknown still shows its value in
//!   flight and a new order respects the ceilings (`REQ-ORD-8`, `THR-74`).
//! - **The parts resolved**: every part whose `stuck_resolved` the log holds.
//! - **The platform's records of operations that ended with no answer**, by transaction.
//! - **The charges checked** (`Charges::recorded`), each settled segment's charge as its kept result states it, and
//!   the terms the providers stated, so a raise recorded before the reopening is not raised again.
//!
//! - **The values reversals brought back to held nodes** (`T-020-57`, `INV-1`): each linked order's first move out
//!   of a held node whose `reversal_completed` the log holds, what the confirmation its evidence rests on says came
//!   back (read back from the evidence store), never more than the move took in, also once a recalculation retired the
//!   move ([`Segments::rebuild_returns`]). One whose confirmation can't be read back is rebuilt as nothing confirmed:
//!   nothing is landed or restored blind.
//!
//! What a reopened Core doesn't hold, it fails closed on: a segment whose decision record, question or kept bytes it
//! can't read back is never handed over again, and is held in flight where its operation can be read.

use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::{OPERATION_SHAPE, RESULT_SHAPE};
use rutent_contracts::router_api::Operation;
use rutent_contracts::state_machine::SegmentPlan;

use super::unread::{Unread, moved_on};
use super::*;
use rutent_contracts::core_internal::ReadBy;
use rutent_contracts::core_internal::SegmentNotRead;

/// What a Core that reopens reads beside its log (`T-020-46`): the decision records it signed, and the statements the
/// evidence store keeps.
pub trait Reopening {
    /// The decision record `id`, as Core signed it, held to the digest the log names it by: `None` where Core holds
    /// no such record, or the one it holds isn't the one the log names.
    fn record(&self, id: &Id) -> Option<DecisionRecord>;

    /// The bytes the evidence store keeps behind `commitment`, as the log reads them: `None` where it keeps none.
    fn kept(&mut self, commitment: &Digest) -> Option<Vec<u8>>;

    /// The authorisation `authorisation` of `order` with the terms policy's register holds in force for it, read from
    /// the log (`T-020-61`): what a reopened Core's started order runs on. `None` where policy holds it in force no
    /// more (the customer replaced its terms) or holds none: the order then runs on nothing, failing closed. A reading
    /// that answers none rebuilds no order's run.
    fn in_force(
        &mut self,
        order: &Id,
        authorisation: &Id,
    ) -> Option<rutent_contracts::core_internal::Authorisation> {
        let _ = (order, authorisation);
        None
    }
}

/// What a segment rebuilt in flight holds: the route's operation at the amount its signed operation moved, or, where
/// its decision record can't be read back, the value its signed operation states (or the order's own amount) at its
/// provider, so the ceilings still bind (`REQ-ORD-8`, `THR-74`): an unread segment is never held at nothing.
enum Hold {
    Route(Box<Operation>),
    Stated {
        provider: Id,
        asset: rutent_contracts::provider_role::Denomination,
        amount: Amount,
    },
}

/// A segment handed over, as the log names it.
struct Handed<'a> {
    order: &'a Id,
    segment: &'a Id,
    provider: &'a Id,
    effect: Effect,
    /// The log's cutovers, to read what the segment began under.
    timeline: &'a crate::settings::CutoverTimeline,
    at: usize,
}

impl Segments {
    /// The segments rebuilt from `history`, the log's own entries, as a Core that reopens reads them (see the module's
    /// docs), with what is in flight held in `exposures`. `catalogue` judges a settled segment's result again, at the
    /// time it was received.
    pub fn reopened(
        clock: &dyn Clock,
        catalogue: &Catalogue,
        history: &[(Receipt, Entry)],
        reading: &mut dyn Reopening,
        exposures: &mut Exposures,
    ) -> Self {
        let mut segments = Segments::new();
        let inputs: Vec<RecordedInput> = history
            .iter()
            .filter_map(|(_, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what: What::Input { input },
                    ..
                }) => Some(input.clone()),
                _ => None,
            })
            .collect();
        for (at, input) in inputs.iter().enumerate() {
            if matches!(input.observed, Observed::RouteChosen { .. }) {
                segments.follow_recorded(clock, &inputs[at..]);
            }
        }
        segments.note_kept(history.iter().map(|(receipt, entry)| (entry, receipt)));
        segments.transactions = Issued::recorded(history)
            .transactions()
            .map(str::to_owned)
            .collect();
        // The reversals Core carried out for each order: the operator's questions the log holds about an order, whose
        // statement kept behind their commitment is a reversal. A private node's record that lists one is read again
        // after a restart (`REQ-ORD-41`, `T-020-47`).
        for (_, entry) in history {
            let Entry::Stated(stated) = entry else {
                continue;
            };
            let Some(about) = &stated.about else {
                continue;
            };
            let (Some(order), Some(transaction)) = (&about.order, &about.transaction) else {
                continue;
            };
            if stated.what.statement.as_str() != rutent_contracts::provider_role::OPERATION_SHAPE {
                continue;
            }
            let Some(bytes) = reading.kept(&stated.commitment) else {
                continue;
            };
            if let Ok(question) = serde_json::from_slice::<Statement<ProviderOperation>>(&bytes)
                && matches!(question.statement, ProviderOperation::Reversal(_))
            {
                segments.note_reversal_ran(order, transaction);
            }
        }
        // The publishers' records of private nodes the log holds, by what they say: a record read again after the restart,
        // signed afresh, isn't kept a second time (`T-020-58`).
        for (receipt, entry) in history {
            let Entry::Stated(stated) = entry else {
                continue;
            };
            if stated.what.statement.as_str()
                != rutent_contracts::provider_role::INNER_SEGMENTS_SHAPE
            {
                continue;
            }
            let Some(order) = stated.about.as_ref().and_then(|a| a.order.as_ref()) else {
                continue;
            };
            let Some(node) = stated.about.as_ref().and_then(|a| a.node.as_ref()) else {
                continue;
            };
            let Some(bytes) = reading.kept(&stated.commitment) else {
                continue;
            };
            if let Ok(record) = serde_json::from_slice::<
                Statement<rutent_contracts::provider_role::InnerSegments>,
            >(&bytes)
            {
                segments.records_held.push(super::HeldRecord {
                    order: order.as_str().to_owned(),
                    node: node.as_str().to_owned(),
                    maker: record.maker,
                    body: record.statement,
                    receipt: receipt.clone(),
                });
            }
        }
        // The reads of private nodes' records the log holds, each a try for its segment, node and provider: a Core that
        // reopens doesn't ask past the cap (`T-020-67`). It asks again at once, once, as before (`T-020-58`): the books the
        // reads fed, and a record the log couldn't take, were lost with the restart, so no time is kept from the log and
        // the cadence counts from that read. Of the reads of one segment, node and provider, the last one doesn't count
        // where the log holds a record of the node for the order from that provider, since that read is the one that
        // produced it; the other segment's reads still count (`rebuilt_tries`).
        let held: Vec<(String, String, String)> = segments
            .records_held
            .iter()
            .map(|h| (h.order.clone(), h.node.clone(), h.maker.clone()))
            .collect();
        let reads: Vec<(ReadKey, ReadBy)> = history
            .iter()
            .filter_map(|(_, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what:
                        What::Effect {
                            action:
                                Action::ReadNodeRecord {
                                    order,
                                    segment,
                                    node,
                                    provider,
                                    by,
                                    ..
                                },
                            ..
                        },
                    ..
                }) => Some((
                    (
                        order.as_str().to_owned(),
                        segment.as_str().to_owned(),
                        node.as_str().to_owned(),
                        provider.as_str().to_owned(),
                    ),
                    *by,
                )),
                _ => None,
            })
            .collect();
        for (key, count) in rebuilt_tries(&reads, &held) {
            for _ in 0..count {
                segments.note_record_try(key.clone(), 0);
            }
        }
        // The tick's reads too, each a try of the tick's own (the milestone reviewer's check of `T-020-67`, Low 1): a
        // reopened Core doesn't ask on the tick past its cap, and doesn't ask again for a record the tick's read took.
        let (tick_tries, tick_done) = rebuilt_tick_reads(&reads, &held);
        for (key, count) in tick_tries {
            for _ in 0..count {
                segments.note_tick_try(key.clone(), 0);
            }
        }
        // Each with the transactions its last tick read was about, which the record taken covers.
        let about_of = |key: &ReadKey| -> std::collections::BTreeSet<String> {
            history
                .iter()
                .rev()
                .find_map(|(_, entry)| match entry {
                    Entry::Verified(VerifiedEntry {
                        what:
                            What::Effect {
                                action:
                                    Action::ReadNodeRecord {
                                        order,
                                        segment,
                                        node,
                                        provider,
                                        by: ReadBy::Tick,
                                        about,
                                        ..
                                    },
                                ..
                            },
                        ..
                    }) if (
                        order.as_str(),
                        segment.as_str(),
                        node.as_str(),
                        provider.as_str(),
                    ) == (
                        key.0.as_str(),
                        key.1.as_str(),
                        key.2.as_str(),
                        key.3.as_str(),
                    ) =>
                    {
                        Some(about.iter().map(|t| t.as_str().to_owned()).collect())
                    }
                    _ => None,
                })
                .unwrap_or_default()
        };
        for key in tick_done {
            let about = about_of(&key);
            segments.note_tick_done(key, about);
        }
        for input in &inputs {
            if let (Observed::StuckResolved { .. }, Some(part)) =
                (&input.observed, &input.subject.part)
                && let (Some(order), Some(part)) = (
                    Id::new(input.subject.order.as_str()),
                    Id::new(part.as_str()),
                )
            {
                segments.mark_resolved(&order, &part);
            }
        }
        // A stuck move done moved its part's whole value (a delivery or a hand-on's withdrawal is of the whole, by
        // construction): its part holds nothing more, as the Core that ran on marked it once the move was done, before
        // its `stuck_resolved` or its `handed_on` (`T-020-46`, `INV-1`).
        for (receipt, entry) in history {
            let Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ResolveStuck {
                                order, carries_out, ..
                            },
                        ..
                    },
                ..
            }) = entry
            else {
                continue;
            };
            let done = history.iter().any(|(_, e)| {
                matches!(e, Entry::Verified(v)
                    if matches!(&v.what, What::Result { effect } if effect == receipt)
                        && v.outcome == Outcome::Done {})
            });
            let part = history.iter().find_map(|(_, e)| match e {
                Entry::Verified(v) => match &v.what {
                    What::StuckDecide { request, .. } if request.request == carries_out.request => {
                        Some(request.part.clone())
                    }
                    _ => None,
                },
                Entry::Stated(_) => None,
            });
            if let (true, Some(part)) = (done, part) {
                segments.mark_resolved(order, &part);
            }
        }
        // The log's cutovers, folded once: each segment began under what stood before its start effect.
        let timeline = crate::settings::Settings::cutover_timeline(history);
        let mut holds = BTreeMap::new();
        for (receipt, entry) in history {
            let Entry::Verified(verified) = entry else {
                continue;
            };
            match &verified.what {
                What::Effect { action, decision } => {
                    segments.acted.insert(key(receipt));
                    if let Action::MoveValue {
                        order,
                        segment,
                        provider,
                        ..
                    } = action
                    {
                        let handed = Handed {
                            order,
                            segment,
                            provider,
                            effect: effect_of(action.clone(), decision.clone(), receipt.clone()),
                            timeline: &timeline,
                            at: history
                                .iter()
                                .position(|(r, _)| r == receipt)
                                .unwrap_or_default(),
                        };
                        if let Some(held) = segments
                            .rebuild_flight(clock, catalogue, history, &inputs, reading, &handed)
                        {
                            holds.insert(
                                (order.as_str().to_owned(), segment.as_str().to_owned()),
                                held,
                            );
                        }
                    }
                }
                What::HandOver {
                    item: HandedOver::OperationUnanswered { transaction, .. },
                    ..
                } => {
                    segments
                        .unanswered
                        .insert(transaction.as_str().to_owned(), receipt.clone());
                }
                _ => {}
            }
        }
        segments.rebuild_returns(history, &inputs, reading);
        segments.recorded_charges(history);
        // The terms the providers stated, read back from the evidence store, so a charge is held to the formula that
        // bound it as a Core that ran on holds it (`REQ-QTE-6`).
        for (receipt, entry) in history {
            if let Entry::Stated(stated) = entry
                && stated.what.statement.as_str() == rutent_contracts::provider_role::TERMS_SHAPE
                && let Some(bytes) = reading.kept(&stated.commitment)
                && let Ok(terms) = serde_json::from_slice::<
                    Statement<rutent_contracts::provider_role::TupleTerms>,
                >(&bytes)
            {
                let _ = segments.terms.state(stated, receipt, &terms);
            }
        }
        // The guard's refusals the log took, by order and the route's decision record, and each part's waits at its
        // floor: answered again as the log took them, never recorded twice (`INV-8`).
        for (receipt, entry) in history {
            let Entry::Verified(v) = entry else {
                continue;
            };
            match &v.what {
                What::OrderRefusal {
                    request,
                    order: Some(order),
                    class: OrderRefusalClass::NoRouteRightNow,
                } if v.who.role == rutent_contracts::core_internal::Role::Core => {
                    segments
                        .refused_in_log
                        .entry((order.as_str().to_owned(), request.as_str().to_owned()))
                        .or_insert_with(|| receipt.clone());
                }
                // A segment of the order handed over after a refusal: the guard passed, and that refusal is history,
                // not what a later refusal of the order is answered with (a Core that ran on cleared it as it passed).
                What::Effect {
                    action: Action::MoveValue { order, .. },
                    ..
                } => {
                    segments
                        .refused_in_log
                        .retain(|(refused, _), _| refused != order.as_str());
                }
                What::Input { input } if input.observed == (Observed::WaitingAtFloor {}) => {
                    let (Some(part), Ok(general)) =
                        (&input.subject.part, GeneralEntry::try_from(entry.clone()))
                    else {
                        continue;
                    };
                    segments
                        .floor_waits
                        .entry((
                            input.subject.order.as_str().to_owned(),
                            part.as_str().to_owned(),
                        ))
                        .or_default()
                        .push(FloorWait {
                            input: input.clone(),
                            entry: general,
                            receipt: Some(receipt.clone()),
                        });
                }
                _ => {}
            }
        }
        // Which input rests on which judgement, and the reliances written (`REQ-CPL-12`).
        segments.reliances = Reliances::recorded(history);
        segments.measure_what_the_log_lacks(history);
        segments.park_unpaired_on_reopening(history);
        segments.hold_in_flight(exposures, &inputs, &holds);
        segments.unwritten_carry_ons(clock, history);
        // Each move policy was asked to decide, permitted or not, as the log holds the decision.
        for (_, entry) in history {
            if let Entry::Verified(VerifiedEntry {
                what: What::Decide { request, .. },
                ..
            }) = entry
                && let rutent_contracts::core_internal::Action::MoveValue { order, segment, .. } =
                    &request.action
            {
                segments
                    .moves_decided
                    .insert((order.as_str().to_owned(), segment.as_str().to_owned()));
            }
        }
        segments
    }

    /// Each carry-on effect the log holds no result of (a decided status question, repeat or read of the platform's
    /// record, its result refused or never written before Core stopped), kept to be written first on the segment's next
    /// carry-on, never a second effect after it (the review of #356's round 2, its Low 4). What came back was lost with
    /// Core's process, so the result rebuilt is `unanswered`, at the reopening's time, and the segment is left as a
    /// carry-on that got no answer: the stuck check times it.
    fn unwritten_carry_ons(&mut self, clock: &dyn Clock, history: &[(Receipt, Entry)]) {
        let resulted: Vec<&Receipt> = history
            .iter()
            .filter_map(|(_, e)| match e {
                Entry::Verified(VerifiedEntry {
                    what: What::Result { effect },
                    ..
                }) => Some(effect),
                _ => None,
            })
            .collect();
        let Ok(at) = now(clock) else {
            return;
        };
        for (receipt, entry) in history {
            let Entry::Verified(VerifiedEntry {
                what: What::Effect { action, .. },
                ..
            }) = entry
            else {
                continue;
            };
            let (rutent_contracts::core_internal::Action::AskStatus { order, segment, .. }
            | rutent_contracts::core_internal::Action::RepeatOperation {
                order, segment, ..
            }
            | rutent_contracts::core_internal::Action::ReadRecordedAnswer {
                order,
                segment,
                ..
            }) = action
            else {
                continue;
            };
            if resulted.contains(&receipt) {
                continue;
            }
            self.carry_unwritten.insert(
                (order.as_str().to_owned(), segment.as_str().to_owned()),
                UnwrittenCarryOn {
                    effect: receipt.clone(),
                    outcome: Outcome::Unanswered {},
                    at: at.clone(),
                    answer: None,
                },
            );
        }
    }

    /// The values reversals brought back to the held nodes linked orders' first moves left, rebuilt from the log
    /// (`T-020-57`, `INV-1`, `NFR-6`): what [`Segments::note_reversed`] kept when the reversal completed, so a value a
    /// recalculation retired the move of is still landed, restored and released as a Core that ran on would. For each
    /// `reversal_completed` of a move the order's plan put first in its part, out of an inner node, of an order handed
    /// on: the confirmation its evidence rests on, as the evidence store keeps it (a reserve's confirmed credit, or a
    /// publisher's word that the value is back), capped at what the move took in.
    fn rebuild_returns(
        &mut self,
        history: &[(Receipt, Entry)],
        inputs: &[RecordedInput],
        reading: &mut dyn Reopening,
    ) {
        for input in inputs {
            let Observed::ReversalCompleted { evidence } = &input.observed else {
                continue;
            };
            let (Some(order), Some(segment)) = (
                Id::new(input.subject.order.as_str()),
                input
                    .subject
                    .segment
                    .as_ref()
                    .and_then(|s| Id::new(s.as_str())),
            ) else {
                continue;
            };
            let handed_on = self
                .orders
                .get(order.as_str())
                .is_some_and(|t| t.order.handed_on_from.is_some());
            let Some((_, 0, plan)) = plan_of(inputs, &order, &segment) else {
                continue;
            };
            let rutent_contracts::provider_role::NodeRef::Inner(node) = &plan.from.node else {
                continue;
            };
            if !handed_on || plan.kind == stm::OperationKind::Withdrawal {
                continue;
            }
            // What the confirmation says came back, capped at what the move took in; a confirmation or an operation
            // that can't be read back is kept as nothing confirmed, so the order's reading doesn't stand in for it and
            // nothing is landed or restored blind (failing closed).
            let at = (order.as_str().to_owned(), segment.as_str().to_owned());
            let back = confirmed_back(history, reading, evidence.as_str(), &plan.from.asset.id);
            let taken_in = self
                .flights
                .get(&at)
                .and_then(|f| moved_in(&f.statement.statement));
            let amount = match (back, taken_in) {
                (Some(back), Some(taken_in)) if back < taken_in => back,
                (Some(_), Some(taken_in)) => taken_in,
                _ => Amount::zero(),
            };
            self.returned.insert(
                at,
                (
                    node.as_str().to_owned(),
                    plan.from.asset.id.as_str().to_owned(),
                    amount,
                ),
            );
        }
    }

    /// Rebuilds the flight of one segment handed over, from what the log and the evidence store hold of it, and
    /// answers the route's operation at the amount it moved, what it holds in flight. Where its operation can't be read
    /// back, the segment is kept as acted on and never handed over again.
    fn rebuild_flight(
        &mut self,
        clock: &dyn Clock,
        catalogue: &Catalogue,
        history: &[(Receipt, Entry)],
        inputs: &[RecordedInput],
        reading: &mut dyn Reopening,
        handed: &Handed<'_>,
    ) -> Option<Hold> {
        let key_of = (
            handed.order.as_str().to_owned(),
            handed.segment.as_str().to_owned(),
        );
        if self.flights.contains_key(&key_of) {
            return None;
        }
        let (rebuilt, held) =
            match self.read_flight(clock, catalogue, history, inputs, reading, handed) {
                Ok(read) => read,
                Err(why) => {
                    // Held unread: never handed over again, and held in the exposures at the value it states. It is timed
                    // from its start effect's logged time where that reads, and declared stuck at once where it doesn't
                    // (`Segments::unread_since`), and the reopening raises it to the operator (`Segments::raise_unread`).
                    self.unread.insert(
                        key_of,
                        Unread {
                            effect: handed.effect.receipt.clone(),
                            why,
                            since: logged_start(&history[handed.at].1),
                            moved_on: moved_on(inputs, handed.order, handed.segment),
                        },
                    );
                    return stated_value(history, inputs, reading, handed);
                }
            };
        self.flights.insert(key_of.clone(), rebuilt);
        self.payer_instruction_rebuilt(catalogue, history, inputs, reading, handed, &key_of);
        held.map(|operation| Hold::Route(Box::new(operation)))
    }

    /// The payer instruction a part's withdrawal rebuilt in flight, its outcome not final, still hands the payer
    /// (provider-role 5.0.0): taken again from the withdrawal's own results the log names, about its order, segment and
    /// transaction, each read back from the evidence store and judged again, its signature verified, as the judge
    /// counted it when it was received; never from a field kept apart. They are read in the log's order, as a Core that
    /// ran on took them: one carrying an instruction that passes the contract's check takes it, unless it doesn't
    /// replace the one held (`super::replaces`: made later, or at the same time and valid until later, so the log's
    /// order never moves the payer back to an older one). Two kinds of statement change that:
    /// - one saying the withdrawal ended (succeeded, or failed, or refused, for good or until a known time, whatever
    ///   its `made_at`) ends the walk with nothing held and marks the flight as a live Core does, so no later statement
    ///   nor answer brings the instruction back;
    /// - one that can't be read back or whose signature fails (failing closed) marks nothing itself: what it said is
    ///   unknown, so nothing from it on is held (an older one after it may be one a live Core had already replaced),
    ///   and no time is guessed for it (the log's own is not the reserve's). The walk goes on past it all the same,
    ///   looking only for a final word that verifies, which marks the flight as above. Without one, the payer is told
    ///   nothing until the reserve's next answer, which is taken live.
    ///
    /// One whose signature verifies but that the judge doesn't count, held to the withdrawal's reserve, is passed over,
    /// as a live Core passes over it: another maker's statement about the same transaction (a second actor's
    /// confirmation, say, `Segments::late_statement`'s `Says::Nothing`), or the reserve's own that doesn't count.
    fn payer_instruction_rebuilt(
        &mut self,
        catalogue: &Catalogue,
        history: &[(Receipt, Entry)],
        inputs: &[RecordedInput],
        reading: &mut dyn Reopening,
        handed: &Handed<'_>,
        key: &(String, String),
    ) {
        let Some(flight) = self.flights.get(key) else {
            return;
        };
        if flight.place != 0 || flight.ended || flight.outcome.as_ref().is_some_and(is_final) {
            return;
        }
        let (transaction, statement) = (flight.transaction.clone(), flight.statement.clone());
        let Some((record_id, _, plan)) = plan_of(inputs, handed.order, handed.segment) else {
            return;
        };
        let Some(record) = reading.record(&record_id) else {
            return;
        };
        let Some(operation) = operation_of(&record, &plan) else {
            return;
        };
        if operation.kind != rutent_contracts::router_api::OperationKind::Withdrawal {
            return;
        }
        let (Some(cited), Some((part_at, part))) = (
            sign::cited(&record, operation),
            part_of(inputs, handed.order, handed.segment),
        ) else {
            return;
        };
        let units = Units {
            origin_decimals: operation.from.asset.decimals,
            out_decimals: operation.to.asset.decimals,
        };
        /// What a kept statement came to when judged again.
        enum Read {
            /// Counted as the withdrawal's reserve's own word, with its bytes.
            Counted(Box<Counted>, Vec<u8>),
            /// Its signature verifies, but a live Core took it as saying nothing of the instruction.
            Ignored,
            /// Unreadable, or its signature fails.
            Lost,
        }
        let mut held = None;
        let mut ended = false;
        let mut lost = false;
        for (_, entry) in &history[handed.at..] {
            let Entry::Stated(stated) = entry else {
                continue;
            };
            if stated.what.statement.as_str() != RESULT_SHAPE
                || stated.about.as_ref().is_none_or(|a| {
                    a.order.as_ref() != Some(handed.order)
                        || a.segment.as_ref() != Some(handed.segment)
                        || a.transaction.as_ref() != Some(&transaction)
                })
            {
                continue;
            }
            let at = u64::try_from(stated.received_at.unix_nanos() / 1_000_000_000)
                .ok()
                .map(rutent_prov::catalogue::Instant);
            let read = match (reading.kept(&stated.commitment), at) {
                (Some(bytes), Some(at)) => {
                    let began = Began::from_log(
                        &statement.made_at,
                        handed.timeline,
                        handed.at,
                        statement.protocol_version.as_str(),
                        at,
                    );
                    match judge(
                        catalogue,
                        (at, &began),
                        handed.provider,
                        &statement.statement,
                        cited.terms,
                        cited.quoted.as_ref(),
                        units,
                        &bytes,
                    ) {
                        Ok(counted) => Read::Counted(Box::new(counted), bytes),
                        // Its signature verifies, but it isn't a word of the withdrawal's reserve that counts: another
                        // maker's, or the reserve's own that the judge doesn't count. A live Core takes it as saying
                        // nothing of the instruction (`Segments::late_statement`'s `Says::Nothing`, or not counted),
                        // and so does this one.
                        Err(_)
                            if catalogue
                                .verify_statement_under(&bytes, at, &began.versions, began.at)
                                .is_ok() =>
                        {
                            Read::Ignored
                        }
                        Err(_) => Read::Lost,
                    }
                }
                _ => Read::Lost,
            };
            match read {
                Read::Counted(counted, _)
                    if matches!(
                        *counted,
                        Counted::Succeeded { .. }
                            | Counted::Failed
                            | Counted::Refused(Refusal::Final(_) | Refusal::LiftsAtKnownTime(_))
                    ) =>
                {
                    held = None;
                    ended = true;
                    break;
                }
                Read::Ignored => {}
                // Unreadable, or its signature fails: nothing is held from here on, but a later final word that
                // verifies still marks the flight.
                Read::Lost => {
                    held = None;
                    lost = true;
                }
                Read::Counted(..) if lost => {}
                Read::Counted(_, bytes) => {
                    held = super::newer_of(held, super::payer_instruction_made(&bytes));
                }
            }
        }
        if ended && let Some(flight) = self.flights.get_mut(key) {
            flight.payer_instruction_ended = true;
        }
        if let Some((instruction, made_at)) = held {
            self.payer_instructions.insert(
                key.clone(),
                super::HeldPayerInstruction {
                    part_at,
                    part,
                    instruction,
                    made_at,
                },
            );
        }
    }

    fn read_flight(
        &self,
        clock: &dyn Clock,
        catalogue: &Catalogue,
        history: &[(Receipt, Entry)],
        inputs: &[RecordedInput],
        reading: &mut dyn Reopening,
        handed: &Handed<'_>,
    ) -> Result<(InFlight, Option<Operation>), SegmentNotRead> {
        // When its start effect was logged: the stuck watch times a carried segment from here, so a restart doesn't reset
        // its clock (`REQ-ORD-29`). A `move_value` effect is an entry Core stamped itself with its own clock, so this
        // is unreachable for a Core-written log. Were it ever to fail, the flight is not rebuilt on a guessed start
        // (the reopening's own clock would quietly bring the reset back): the segment is held unread, in debug and
        // release alike, as any segment that can't be read back is, held at its provider and counted by the ceilings.
        // A segment held unread is timed by the stuck watch from the logged time where that reads, and declared stuck at
        // once where it doesn't, and the reopening raises it to the operator (`Segments::unread_since`,
        // `Segments::raise_unread`, public issue #706).
        let started = logged_start(&history[handed.at].1).ok_or(SegmentNotRead::StartNotTimed)?;
        let (record_id, place, plan) =
            plan_of(inputs, handed.order, handed.segment).ok_or(SegmentNotRead::PlanNotRead)?;
        let record = reading
            .record(&record_id)
            .ok_or(SegmentNotRead::RecordNotRead)?;
        let operation = operation_of(&record, &plan)
            .ok_or(SegmentNotRead::OperationNotRead)?
            .clone();
        // The operator's question about the segment, the last before its effect: its transaction and signed bytes.
        let (question_receipt, question, transaction) = history[..handed.at]
            .iter()
            .rev()
            .find_map(|(receipt, entry)| match entry {
                Entry::Stated(stated)
                    if stated.what.statement.as_str() == OPERATION_SHAPE
                        && stated.about.as_ref().is_some_and(|a| {
                            a.order.as_ref() == Some(handed.order)
                                && a.segment.as_ref() == Some(handed.segment)
                        }) =>
                {
                    let transaction = stated.about.as_ref()?.transaction.clone()?;
                    Some((receipt.clone(), stated.clone(), transaction))
                }
                _ => None,
            })
            .ok_or(SegmentNotRead::QuestionNotRead)?;
        let bytes = reading
            .kept(&question.commitment)
            .ok_or(SegmentNotRead::StatementNotRead)?;
        let statement: Statement<ProviderOperation> =
            serde_json::from_slice(&bytes).map_err(|_| SegmentNotRead::StatementNotRead)?;
        let caller = history
            .iter()
            .find_map(|(receipt, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what: What::Decide { request, .. },
                    ..
                }) if receipt == handed.effect.decision.receipt() => Some(request.caller.clone()),
                _ => None,
            })
            .unwrap_or_else(|| match &history[handed.at].1 {
                Entry::Verified(v) => v.who.clone(),
                Entry::Stated(_) => unreachable!("an effect is a verified entry"),
            });
        // The question as Core appended it, its maker claimed: the log attributed it on append. Its receipt is the
        // log's, so it is never appended again.
        let mut appended = question;
        appended.attribution = rutent_contracts::core_internal::Attribution::Unverified {
            claimed_by: appended.attribution.maker().clone(),
        };
        let mut steps = BTreeMap::new();
        steps.insert(
            "question",
            Step {
                entry: GeneralEntry::try_from(Entry::Stated(appended))
                    .map_err(|_| SegmentNotRead::EntryNotRead)?,
                receipt: Some(question_receipt),
            },
        );
        steps.insert(
            "effect",
            Step {
                entry: GeneralEntry::try_from(history[handed.at].1.clone())
                    .map_err(|_| SegmentNotRead::EntryNotRead)?,
                receipt: Some(handed.effect.receipt.clone()),
            },
        );
        for (receipt, entry) in &history[handed.at..] {
            if let Entry::Verified(v) = entry
                && let What::Result { effect } = &v.what
                && effect == &handed.effect.receipt
            {
                let name = match v.outcome {
                    Outcome::Done {} => "result: done",
                    Outcome::Failed {} => "result: failed",
                    Outcome::Unanswered {} => "result: unanswered",
                    _ => continue,
                };
                if let Ok(entry) = GeneralEntry::try_from(entry.clone()) {
                    steps.insert(
                        name,
                        Step {
                            entry,
                            receipt: Some(receipt.clone()),
                        },
                    );
                }
            }
        }
        let outcome = outcome_of(
            catalogue,
            history,
            inputs,
            reading,
            (handed, &transaction),
            (&record, &operation, &statement),
        );
        // The provider's answer, where the log holds it and nothing of the segment's grading yet (no evidence and no
        // statement kept for it): the reopened Core goes on from it as a Core that ran on, judging, grading and settling,
        // each step once; the operation is never carried out again. Its `bound` input and the answer's stated entry are
        // the log's, so neither is appended again.
        let answered = match &outcome {
            None => resumed_answer(history, reading, handed, &transaction, &mut steps),
            // Its operation was handed over and came to an outcome the log holds: it was answered, as a Core that ran on
            // holds it, so a late answer, or one to Core's status question, is taken for it after the restart as before
            // (`T-020-61`: seed 117, and `T-020-63`'s gap 1). The answer's bytes went with the Core that stopped; a
            // segment that ended with none (`unanswered`) is held as the platform ended it, with no answer, and one with
            // a final outcome is never taken on again ([`Segments::run_part`] stands it as it is).
            Some(SegmentOutcome::NotHandedOver(_)) => None,
            Some(_) => Some(Answered::Refused(
                rutent_contracts::module_interface::PlatformRefusal::OutcomeUnknown,
            )),
        };
        // Whether the log holds the provider's answer, or evidence, of the segment since its effect: then it is no segment
        // begun with nothing back (item 8), whatever was taken up of it.
        let answer_logged = answered.is_none()
            && outcome.is_none()
            && history[handed.at..].iter().any(|(_, entry)| match entry {
                Entry::Stated(stated) => {
                    stated.what.statement.as_str() == RESULT_SHAPE
                        && stated.about.as_ref().is_some_and(|a| {
                            a.order.as_ref() == Some(handed.order)
                                && a.segment.as_ref() == Some(handed.segment)
                                && a.transaction.as_ref() == Some(&transaction)
                        })
                }
                Entry::Verified(v) => matches!(&v.what,
                    What::Evidence { order, segment, .. }
                        if order == handed.order && segment == handed.segment),
            });
        // The inputs the log took of the segment since its effect, each the segment's own step, so a segment taken on
        // again appends neither a second time (`INV-8`): the provider bound, and its outcome left unknown.
        for (receipt, entry) in &history[handed.at..] {
            let Entry::Verified(VerifiedEntry {
                what: What::Input { input },
                ..
            }) = entry
            else {
                continue;
            };
            if input.subject.order.as_str() != handed.order.as_str()
                || input
                    .subject
                    .segment
                    .as_ref()
                    .is_none_or(|s| s.as_str() != handed.segment.as_str())
            {
                continue;
            }
            let name = match input.observed {
                Observed::ProviderBound {} => "bound",
                Observed::SegmentOutcomeUnknown {} => "unknown",
                _ => continue,
            };
            if let Ok(built) = GeneralEntry::try_from(entry.clone()) {
                steps.entry(name).or_insert(Step {
                    entry: built,
                    receipt: Some(receipt.clone()),
                });
            }
        }
        let judged = match &outcome {
            Some(SegmentOutcome::Settled { .. }) => settled_result(
                catalogue,
                history,
                reading,
                (handed, &transaction),
                (&record, &operation, &statement),
            ),
            _ => None,
        };
        let stated_out = judged.as_ref().and_then(|j| Amount::new(j.4.clone()));
        let charged = match (&outcome, judged) {
            (Some(SegmentOutcome::Settled { .. }), Some(judged)) => {
                let started_at = match &history[handed.at].1 {
                    Entry::Verified(v) => v.when.at.clone(),
                    Entry::Stated(_) => return Err(SegmentNotRead::EntryNotRead),
                };
                charged_of(
                    handed,
                    &started_at,
                    (&record, &operation),
                    (judged.1, judged.2, judged.3),
                )
            }
            _ => None,
        };
        let held = held_at(&operation, &statement.statement);
        let flight = InFlight {
            place,
            transaction,
            provider: handed.provider.clone(),
            caller,
            // What it began under, derived from the log's settings as they stood before its start effect.
            began: Began::from_log(
                &statement.made_at,
                handed.timeline,
                handed.at,
                statement.protocol_version.as_str(),
                clock.now().floor(),
            ),
            statement,
            effect: Some(handed.effect.clone()),
            begun: true,
            carried: true,
            answered,
            // When its start effect was logged, the time the charge above is made at (read first, above).
            started: Some(started),
            unknown: Vec::new(),
            steps,
            evidence: None,
            graded: None,
            graded_on: None,
            kept: None,
            fees: None,
            ended: outcome.as_ref().is_some_and(is_final),
            outcome,
            charged,
            stated_out,
            reported: None,
            begin_refused: None,
            verdict: None,
            drains: Vec::new(),
            record: None,
            late: BTreeMap::new(),
            carries: Vec::new(),
            relies: Vec::new(),
            priced: measured::Priced::of(&operation),
            heard: measured::hear(&record, &operation),
            // The log's `decision_record` entry of the record, which the answers' measure records cite.
            record_entry: history.iter().find_map(|(r, e)| match e {
                Entry::Verified(v) => match &v.what {
                    What::DecisionRecord {
                        decision_record,
                        order,
                        ..
                    } if order == handed.order && decision_record == record.record_id() => {
                        Some(r.clone())
                    }
                    _ => None,
                },
                Entry::Stated(_) => None,
            }),
            reopened: true,
            answer_logged,
            // Carried on before Core stopped, as the log holds it (the review of #355's round 2, its Low): a decided
            // carrying-on of the segment after its move's effect, so it is carried on once across restarts too.
            carried_on: history[handed.at..].iter().any(|(_, e)| match e {
                Entry::Verified(v) => matches!(
                    &v.what,
                    What::Effect {
                        action: rutent_contracts::core_internal::Action::AskStatus { order, segment, .. }
                            | rutent_contracts::core_internal::Action::RepeatOperation { order, segment, .. }
                            | rutent_contracts::core_internal::Action::ReadRecordedAnswer { order, segment, .. },
                        ..
                    } if order == handed.order && segment.as_str() == handed.segment.as_str()
                ),
                Entry::Stated(_) => false,
            }),
            // Rebuilt from the withdrawal's own statements once the flight is in (`payer_instruction_rebuilt`).
            payer_instruction_ended: false,
        };
        Ok((flight, held))
    }

    /// The measure records a restart dropped, kept again for the writer (`REQ-AUD-7`, `T-020-46`): each segment
    /// rebuilt with its ending (settled, failed, refused, its withdrawal cancelled) gives its records again, on the
    /// entries the log holds of it (its effect, the provider's answer, a failed result) and at the time the log
    /// recorded its ending, as does each completed reversal, on its input and the provider's confirmation before it;
    /// then every record the log already holds (the same provider, role, order, segment and measure) is dropped, so
    /// nothing is measured twice, and what a writer cut short is kept.
    fn measure_what_the_log_lacks(&mut self, history: &[(Receipt, Entry)]) {
        let logged: Vec<&rutent_contracts::core_internal::MeasureRecord> = history
            .iter()
            .filter_map(|(_, e)| match e {
                Entry::Verified(v) => match &v.what {
                    What::Measure { record } => Some(record),
                    _ => None,
                },
                Entry::Stated(_) => None,
            })
            .collect();
        let about = |input: &RecordedInput, key: &(String, String)| {
            input.subject.order.as_str() == key.0
                && input
                    .subject
                    .segment
                    .as_ref()
                    .is_some_and(|s| s.as_str() == key.1)
        };
        let keys: Vec<(String, String)> = self.flights.keys().cloned().collect();
        for key in &keys {
            let (Some(order), Some(segment), Some(flight)) =
                (Id::new(&key.0), Id::new(&key.1), self.flights.get(key))
            else {
                continue;
            };
            let (Some(outcome), Some(effect)) = (
                flight.outcome.as_ref(),
                flight.effect.as_ref().map(|e| e.receipt.clone()),
            ) else {
                continue;
            };
            let at = history.iter().rev().find_map(|(_, e)| match e {
                Entry::Verified(v) => match &v.what {
                    What::Input { input }
                        if about(input, key)
                            && matches!(
                                input.observed,
                                Observed::SegmentSettled { .. }
                                    | Observed::SegmentFailed {}
                                    | Observed::WithdrawalCancelled {}
                            ) =>
                    {
                        Some(v.when.at.clone())
                    }
                    _ => None,
                },
                Entry::Stated(_) => None,
            });
            let Some(at) = at else {
                continue;
            };
            let mut cites = vec![effect];
            // As the Core that ran on cites them: the effect, the provider's answer under the segment's transaction
            // as the log took it, and a failed result where the segment failed on one.
            let answer = flight
                .steps
                .get("stated")
                .and_then(|s| s.receipt.clone())
                .or_else(|| {
                    history.iter().rev().find_map(|(r, e)| match e {
                        Entry::Stated(stated)
                            if stated.what.statement.as_str() == RESULT_SHAPE
                                && stated.attribution.maker().acts == flight.provider
                                && stated.about.as_ref().is_some_and(|a| {
                                    a.order.as_ref() == Some(&order)
                                        && a.segment.as_ref() == Some(&segment)
                                        && a.transaction.as_ref() == Some(&flight.transaction)
                                }) =>
                        {
                            Some(r.clone())
                        }
                        _ => None,
                    })
                });
            cites.extend(answer);
            if matches!(outcome, SegmentOutcome::Failed)
                && let Some(receipt) = flight
                    .steps
                    .get("result: failed")
                    .and_then(|s| s.receipt.clone())
            {
                cites.push(receipt);
            }
            let ending = measured::Ending {
                order: &order,
                segment: &segment,
                provider: &flight.provider,
                priced: &flight.priced,
                heard: &flight.heard,
                outcome,
                answers_rest_on: flight.record_entry.clone(),
                cites,
                at,
            };
            self.measuring.ended(&ending);
        }
        for (place, (receipt, entry)) in history.iter().enumerate() {
            let Entry::Verified(v) = entry else {
                continue;
            };
            let What::Input { input } = &v.what else {
                continue;
            };
            let Some(segment) = input.subject.segment.as_ref() else {
                continue;
            };
            if !matches!(input.observed, Observed::ReversalCompleted { .. }) {
                continue;
            }
            let key = (
                input.subject.order.as_str().to_owned(),
                segment.as_str().to_owned(),
            );
            let (Some(order), Some(segment), Some(flight)) =
                (Id::new(&key.0), Id::new(&key.1), self.flights.get(&key))
            else {
                continue;
            };
            let confirmation = history[..place].iter().rev().find_map(|(r, e)| match e {
                Entry::Stated(s)
                    if s.about.as_ref().is_some_and(|a| {
                        a.order.as_ref() == Some(&order) && a.segment.as_ref() == Some(&segment)
                    }) =>
                {
                    Some(r.clone())
                }
                _ => None,
            });
            let cites = confirmation.into_iter().chain([receipt.clone()]).collect();
            let provider = flight.provider.clone();
            self.measuring
                .reversed(&order, &segment, &provider, v.when.at.clone(), cites);
        }
        self.measuring.drop_written(|record| {
            logged.iter().any(|l| {
                l.provider == record.provider
                    && l.role == record.role
                    && l.order == record.order
                    && l.segment == record.segment
                    && l.measure == record.measure
            })
        });
    }

    /// Whether `order`'s `segment` was retired, as the state machine rebuilt from the log has it: a recalculation, a
    /// resume or a destination change replaced it (the part's retired segments, [`Segments::retired`]). A Core that
    /// ran on released its hold then (`retiring`), so a reopened one doesn't hold it again (`REQ-ORD-8`, `T-020-46`).
    fn retired_in_the_log(&self, order: &str, segment: &str) -> bool {
        let (Some(order_id), Some(segment_id)) = (Id::new(order), Id::new(segment)) else {
            return false;
        };
        self.retired(&order_id, &segment_id)
    }

    /// Holds in `exposures` every segment rebuilt in flight, at the amount its operation moved, and marks every stuck
    /// order, as a Core that ran on would hold them (`REQ-ORD-8`): a segment with no final outcome, or one that
    /// failed or was refused, whose value stays held until its reversal or the part's resolution, unless the part was
    /// resolved or the segment reversed.
    fn hold_in_flight(
        &self,
        exposures: &mut Exposures,
        inputs: &[RecordedInput],
        holds: &BTreeMap<(String, String), Hold>,
    ) {
        let reversed = |order: &str, segment: &str| {
            inputs.iter().any(|i| {
                matches!(i.observed, Observed::ReversalCompleted { .. })
                    && i.subject.order.as_str() == order
                    && i.subject
                        .segment
                        .as_ref()
                        .is_some_and(|s| s.as_str() == segment)
            })
        };
        for ((order, segment), flight) in &self.flights {
            let held = match &flight.outcome {
                None
                | Some(
                    SegmentOutcome::Unknown(_)
                    | SegmentOutcome::Failed
                    | SegmentOutcome::Refused(_)
                    | SegmentOutcome::WaitingOnThePerson(_)
                    | SegmentOutcome::NoResult(_)
                    | SegmentOutcome::AwaitsEvidence(_),
                ) => true,
                Some(_) => false,
            };
            let (Some(order_id), Some(segment_id)) = (Id::new(order), Id::new(segment)) else {
                continue;
            };
            let part = self.orders.get(order.as_str()).and_then(|t| {
                t.order
                    .parts
                    .iter()
                    .find(|p| p.segments.iter().any(|s| s.segment_id.as_str() == segment))
                    .and_then(|p| Id::new(p.part_id.as_str()))
            });
            let resolved = part
                .as_ref()
                .is_some_and(|p| self.ended_by_resolution(&order_id, p));
            if !held
                || self.retired_in_the_log(order, segment)
                || resolved
                || reversed(order, segment)
            {
                continue;
            }
            let Some(Hold::Route(held)) = holds.get(&(order.clone(), segment.clone())) else {
                continue;
            };
            let _ = exposures.hold(&order_id, &segment_id, held);
        }
        // A segment handed over whose operation can't be read back is held at the value it states, unless the log
        // says its value moved on: failing closed, the ceiling still counts it.
        for (order, segment) in self.unread.keys() {
            let Some(Hold::Stated {
                provider,
                asset,
                amount,
            }) = holds.get(&(order.clone(), segment.clone()))
            else {
                continue;
            };
            let (Some(order_id), Some(segment_id)) = (Id::new(order), Id::new(segment)) else {
                continue;
            };
            if moved_on(inputs, &order_id, &segment_id) || self.retired_in_the_log(order, segment) {
                continue;
            }
            let _ = exposures.hold_resting(&order_id, &segment_id, provider, asset, amount);
        }
        for tracked in self.orders.values() {
            if tracked
                .order
                .parts
                .iter()
                .any(|p| p.state == OrderState::Stuck && p.resolved_to.is_none())
                && let Some(order) = Id::new(tracked.order.order_id.as_str())
            {
                exposures.mark_stuck(&order);
            }
        }
    }

    /// Whether `segment` of `order` is one a reopened Core holds as acted on, though it couldn't read its operation
    /// back: it is never handed over again (`INV-8`).
    pub(super) fn unread_effect(&self, at: &(String, String)) -> Option<&Receipt> {
        self.unread.get(at).map(|unread| &unread.effect)
    }
}

/// The provider's answer to a segment handed over, where the log holds it and nothing more of the segment than its
/// question, its effect, its `bound` input and that answer: its bytes, kept behind its stated entry's commitment, with the
/// `bound` and `stated` steps the log took put in `steps`. `None` where the log holds anything more of the segment (a
/// result, evidence, a statement kept for its grading), so nothing of it is appended twice: it stays in motion then.
fn resumed_answer(
    history: &[(Receipt, Entry)],
    reading: &mut dyn Reopening,
    handed: &Handed<'_>,
    transaction: &Id,
    steps: &mut BTreeMap<&'static str, Step>,
) -> Option<Answered> {
    let later = &history[handed.at + 1..];
    let about_it = |a: &Option<About>| {
        a.as_ref().is_some_and(|a| {
            a.order.as_ref() == Some(handed.order) && a.segment.as_ref() == Some(handed.segment)
        })
    };
    let mut answer = None;
    let mut bound = None;
    for (receipt, entry) in later {
        match entry {
            Entry::Stated(stated) if about_it(&stated.about) => {
                let is_the_answer = stated.what.statement.as_str() == RESULT_SHAPE
                    && stated.about.as_ref().and_then(|a| a.transaction.as_ref())
                        == Some(transaction)
                    && stated.attribution.maker().acts == *handed.provider;
                if !is_the_answer || answer.is_some() {
                    return None;
                }
                answer = Some((receipt.clone(), stated.clone()));
            }
            Entry::Verified(v) => match &v.what {
                What::Input { input }
                    if input.subject.order.as_str() == handed.order.as_str()
                        && input
                            .subject
                            .segment
                            .as_ref()
                            .is_some_and(|s| s.as_str() == handed.segment.as_str()) =>
                {
                    if !matches!(input.observed, Observed::ProviderBound {}) {
                        return None;
                    }
                    bound = Some((receipt.clone(), entry.clone()));
                }
                What::Result { effect } if effect == &handed.effect.receipt => return None,
                What::Evidence { order, segment, .. }
                    if order == handed.order && segment == handed.segment =>
                {
                    return None;
                }
                _ => {}
            },
            _ => {}
        }
    }
    let (receipt, mut stated) = answer?;
    let bytes = reading.kept(&stated.commitment)?;
    stated.attribution = rutent_contracts::core_internal::Attribution::Unverified {
        claimed_by: stated.attribution.maker().clone(),
    };
    steps.insert(
        "stated",
        Step {
            entry: GeneralEntry::try_from(Entry::Stated(stated)).ok()?,
            receipt: Some(receipt),
        },
    );
    if let Some((receipt, entry)) = bound {
        steps.insert(
            "bound",
            Step {
                entry: GeneralEntry::try_from(entry).ok()?,
                receipt: Some(receipt),
            },
        );
    }
    Some(Answered::Bytes(bytes))
}

/// The value a segment handed over states, for a segment whose decision record can't be read back: its provider and
/// asset as the order's plan names them, and the amount its signed operation (the operator's question, kept behind its
/// commitment) moves, or else the order's own amount as its `order_opened` asks it, where the segment moves the
/// order's own asset. `None` where neither is readable.
fn stated_value(
    history: &[(Receipt, Entry)],
    inputs: &[RecordedInput],
    reading: &mut dyn Reopening,
    handed: &Handed<'_>,
) -> Option<Hold> {
    let (_, _, plan) = plan_of(inputs, handed.order, handed.segment)?;
    let provider = Id::new(plan.provider.as_str())?;
    let asset = plan.from.asset.clone();
    let questioned = history[..handed.at]
        .iter()
        .rev()
        .find_map(|(_, entry)| match entry {
            Entry::Stated(stated)
                if stated.what.statement.as_str() == OPERATION_SHAPE
                    && stated.about.as_ref().is_some_and(|a| {
                        a.order.as_ref() == Some(handed.order)
                            && a.segment.as_ref() == Some(handed.segment)
                    }) =>
            {
                Some(stated.commitment.clone())
            }
            _ => None,
        });
    let moved = questioned
        .and_then(|commitment| reading.kept(&commitment))
        .and_then(|bytes| serde_json::from_slice::<Statement<ProviderOperation>>(&bytes).ok())
        .and_then(|statement| match statement.statement {
            ProviderOperation::Withdrawal(o) => Amount::new(o.amount),
            ProviderOperation::Deposit(o) => Amount::new(o.amount),
            ProviderOperation::Transfer(o) => Amount::new(o.amount),
            ProviderOperation::Conversion(o) => Amount::new(o.amount),
            _ => None,
        });
    let amount = moved.or_else(|| {
        history.iter().find_map(|(_, entry)| match entry {
            Entry::Verified(VerifiedEntry {
                what: What::OrderOpened { order, route, .. },
                ..
            }) if order == handed.order && route.from.asset == asset => {
                Some(route.amount.amount().clone())
            }
            _ => None,
        })
    })?;
    Some(Hold::Stated {
        provider,
        asset,
        amount,
    })
}

/// What came back, by the confirmation the evidence `evidence` rests on, in `asset`: the reserve's confirmed credit, or
/// the publisher's word that the value is back, read back from the evidence store behind its stated entry's commitment.
/// `None` where the log holds no such evidence or the store no such statement, or it is in another asset.
fn confirmed_back(
    history: &[(Receipt, Entry)],
    reading: &mut dyn Reopening,
    evidence: &str,
    asset: &str,
) -> Option<Amount> {
    use rutent_contracts::provider_role::{
        ResultBody as Body, ReversalConfirmationOutcome, ReversalOutcome,
    };
    let rests_on = history.iter().find_map(|(_, e)| match e {
        Entry::Verified(VerifiedEntry {
            what:
                What::Evidence {
                    evidence: e,
                    rests_on,
                    ..
                },
            ..
        }) if e.as_str() == evidence => rests_on.first().cloned(),
        _ => None,
    })?;
    let commitment = history.iter().find_map(|(r, e)| match e {
        Entry::Stated(s) if *r == rests_on => Some(s.commitment.clone()),
        _ => None,
    })?;
    let bytes = reading.kept(&commitment)?;
    let result: Statement<Body> = serde_json::from_slice(&bytes).ok()?;
    let (in_asset, amount) = match &result.statement {
        Body::ReversalConfirmation(answer) => match &answer.outcome {
            ReversalConfirmationOutcome::Confirmed(confirmed) => (
                confirmed.confirmation.statement.asset.clone(),
                confirmed.confirmation.statement.amount.clone(),
            ),
            _ => return None,
        },
        Body::Reversal(answer) => match &answer.outcome {
            ReversalOutcome::Succeeded(back) => (back.asset.clone(), back.amount.clone()),
            _ => return None,
        },
        _ => return None,
    };
    (in_asset == asset).then(|| Amount::new(amount)).flatten()
}

/// What an operation Core signed takes in: Core writes every operation `exact_in`.
fn moved_in(operation: &ProviderOperation) -> Option<Amount> {
    let amount = match operation {
        ProviderOperation::Withdrawal(o) => &o.amount,
        ProviderOperation::Deposit(o) => &o.amount,
        ProviderOperation::Transfer(o) => &o.amount,
        ProviderOperation::Conversion(o) => &o.amount,
        _ => return None,
    };
    Amount::new(amount.clone())
}

/// The decision record, the place in its part and the segment's plan, from the last input of `order` that planned
/// `segment`: its `route_chosen`, or a `route_recalculated` or `destination_changed`.
fn plan_of(inputs: &[RecordedInput], order: &Id, segment: &Id) -> Option<(Id, usize, SegmentPlan)> {
    inputs
        .iter()
        .rev()
        .filter(|i| i.subject.order.as_str() == order.as_str())
        .find_map(|input| {
            let (record, planned): (&stm::Id, Vec<&[SegmentPlan]>) = match &input.observed {
                Observed::RouteChosen {
                    decision_record,
                    parts,
                    ..
                } => (
                    decision_record,
                    parts.iter().map(|p| p.segments.as_slice()).collect(),
                ),
                Observed::RouteRecalculated {
                    decision_record,
                    segments,
                }
                | Observed::DestinationChanged {
                    decision_record,
                    segments,
                    ..
                } => (decision_record, vec![segments.as_slice()]),
                _ => return None,
            };
            planned.into_iter().find_map(|segments| {
                let place = segments
                    .iter()
                    .position(|s| s.segment_id.as_str() == segment.as_str())?;
                Some((Id::new(record.as_str())?, place, segments[place].clone()))
            })
        })
}

/// The part of `order` whose first route holds `segment`: its place in the route chosen, and its id.
fn part_of(inputs: &[RecordedInput], order: &Id, segment: &Id) -> Option<(usize, Id)> {
    inputs
        .iter()
        .filter(|i| i.subject.order.as_str() == order.as_str())
        .find_map(|input| match &input.observed {
            Observed::RouteChosen { parts, .. } => parts.iter().enumerate().find_map(|(at, p)| {
                p.segments
                    .iter()
                    .any(|s| s.segment_id.as_str() == segment.as_str())
                    .then(|| Some((at, Id::new(p.part_id.as_str())?)))
                    .flatten()
            }),
            _ => None,
        })
}

/// The chosen route's operation a segment's plan names: its provider, kind and ends.
fn operation_of<'a>(record: &'a DecisionRecord, plan: &SegmentPlan) -> Option<&'a Operation> {
    record
        .chosen()?
        .parts
        .iter()
        .flat_map(|p| p.operations.iter())
        .find(|o| {
            o.provider.as_str() == plan.provider.as_str()
                && o.kind == plan.kind
                && o.from == plan.from
                && o.to == plan.to
        })
}

/// A rebuilt segment's outcome, as the inputs recorded about it say: settled on what its provider's result gave
/// out, as the judge counted it when the result was received; failed; its withdrawal cancelled; its outcome unknown.
/// `None` where the log holds no final input: it may have been carried out, and is in motion.
fn outcome_of(
    catalogue: &Catalogue,
    history: &[(Receipt, Entry)],
    inputs: &[RecordedInput],
    reading: &mut dyn Reopening,
    (handed, transaction): (&Handed<'_>, &Id),
    (record, operation, statement): (&DecisionRecord, &Operation, &Statement<ProviderOperation>),
) -> Option<SegmentOutcome> {
    let about = |i: &&RecordedInput| {
        i.subject.order.as_str() == handed.order.as_str()
            && i.subject
                .segment
                .as_ref()
                .is_some_and(|s| s.as_str() == handed.segment.as_str())
    };
    let part = |i: &&RecordedInput| {
        i.subject.order.as_str() == handed.order.as_str()
            && i.subject.segment.is_none()
            && matches!(i.observed, Observed::WithdrawalCancelled {})
    };
    if inputs.iter().filter(part).count() > 0
        && inputs
            .iter()
            .filter(about)
            .all(|i| !matches!(i.observed, Observed::SegmentSettled { .. }))
    {
        return Some(SegmentOutcome::WithdrawalCancelled);
    }
    // An effect whose one result is `failed` with no input about its segment's outcome was refused before anything
    // passed out (the platform wouldn't begin it, or refused it): nothing moved, and it is final. The log doesn't say
    // which refusal, so it reads as the platform's refusal to begin.
    let failed_alone = history[handed.at..].iter().any(|(_, entry)| {
        matches!(entry, Entry::Verified(v)
            if matches!(&v.what, What::Result { effect } if effect == &handed.effect.receipt)
                && v.outcome == (Outcome::Failed {}))
    });
    let last = inputs.iter().rev().filter(about).find(|i| {
        matches!(
            i.observed,
            Observed::SegmentSettled { .. }
                | Observed::SegmentFailed {}
                | Observed::SegmentOutcomeUnknown {}
        )
    });
    let Some(last) = last else {
        return failed_alone.then_some(SegmentOutcome::NotHandedOver(PlatformRefusal::Unavailable));
    };
    match &last.observed {
        Observed::SegmentFailed {} => Some(SegmentOutcome::Failed),
        Observed::SegmentOutcomeUnknown {} => {
            let record = history.iter().find_map(|(receipt, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what:
                        What::HandOver {
                            item: HandedOver::OperationUnanswered { transaction: t, .. },
                            ..
                        },
                    ..
                }) if t == transaction => Some(receipt.clone()),
                _ => None,
            });
            Some(SegmentOutcome::Unknown(UnknownBy::Platform {
                refusal: PlatformRefusal::OutcomeUnknown,
                record,
            }))
        }
        Observed::SegmentSettled { evidence } => {
            let amount_out = settled_out(
                catalogue,
                history,
                reading,
                (handed, transaction),
                (record, operation, statement),
            )?;
            Some(SegmentOutcome::Settled {
                amount_out,
                evidence: Id::new(evidence.as_str())?,
            })
        }
        _ => None,
    }
}

/// What a settled segment gave out, net of its charge: its provider's result about its transaction, kept behind its
/// commitment, judged again at the time its stated entry was received, as the judge counted it then.
fn settled_out(
    catalogue: &Catalogue,
    history: &[(Receipt, Entry)],
    reading: &mut dyn Reopening,
    (handed, transaction): (&Handed<'_>, &Id),
    (record, operation, statement): (&DecisionRecord, &Operation, &Statement<ProviderOperation>),
) -> Option<Amount> {
    settled_result(
        catalogue,
        history,
        reading,
        (handed, transaction),
        (record, operation, statement),
    )
    .map(|judged| judged.0)
}

/// What a settled segment's result counted for: what it handed on, what it took in, its charge, and the receipt of
/// its stated entry, judged again at the time that entry was received.
fn settled_result(
    catalogue: &Catalogue,
    history: &[(Receipt, Entry)],
    reading: &mut dyn Reopening,
    (handed, transaction): (&Handed<'_>, &Id),
    (record, operation, statement): (&DecisionRecord, &Operation, &Statement<ProviderOperation>),
) -> Option<(
    Amount,
    String,
    rutent_contracts::provider_role::Fee,
    Receipt,
    String,
)> {
    let cited = sign::cited(record, operation)?;
    let units = Units {
        origin_decimals: operation.from.asset.decimals,
        out_decimals: operation.to.asset.decimals,
    };
    history[handed.at..].iter().find_map(|(receipt, entry)| {
        let Entry::Stated(stated) = entry else {
            return None;
        };
        if stated.what.statement.as_str() != RESULT_SHAPE
            || stated
                .about
                .as_ref()
                .is_none_or(|a| a.transaction.as_ref() != Some(transaction))
        {
            return None;
        }
        let bytes = reading.kept(&stated.commitment)?;
        let at = rutent_prov::catalogue::Instant(
            u64::try_from(stated.received_at.unix_nanos() / 1_000_000_000).ok()?,
        );
        match judge(
            catalogue,
            (
                at,
                &Began::from_log(
                    &statement.made_at,
                    handed.timeline,
                    handed.at,
                    statement.protocol_version.as_str(),
                    at,
                ),
            ),
            handed.provider,
            &statement.statement,
            cited.terms,
            cited.quoted.as_ref(),
            units,
            &bytes,
        ) {
            Ok(Counted::Succeeded {
                handed_on,
                amount_in,
                fee,
                amount_out,
                ..
            }) => Some((
                Amount::new(handed_on)?,
                amount_in,
                fee,
                receipt.clone(),
                amount_out,
            )),
            _ => None,
        }
    })
}

/// When the log took a segment's start effect: its reading on Core's clock, to the nanosecond. `None` for an entry
/// Core didn't stamp itself, or a time before the epoch: neither is a Core-written effect, and the flight is then not
/// rebuilt.
fn logged_start(entry: &Entry) -> Option<Reading> {
    let Entry::Verified(v) = entry else {
        return None;
    };
    let nanos = u128::try_from(v.when.at.unix_nanos()).ok()?;
    Some(Reading {
        seconds: u64::try_from(nanos / 1_000_000_000).ok()?,
        nanos: u32::try_from(nanos % 1_000_000_000).ok()?,
    })
}

/// The charge of a segment rebuilt settled, as the check needs it (`Segments::note_charge`'s): what its result took in
/// and charged, when its `move_value` effect started it, and the formula its route was priced on, so a charge the log
/// holds a raise of is answered `AlreadyRaised` and one it doesn't is checked as a Core that ran on checks it
/// (`T-020-46`). `None` where its charge is in an asset its segment names at neither end.
fn charged_of(
    handed: &Handed<'_>,
    started_at: &Timestamp,
    (record, operation): (&DecisionRecord, &Operation),
    (amount_in, fee, result): (String, rutent_contracts::provider_role::Fee, Receipt),
) -> Option<Charged> {
    let cited = sign::cited(record, operation)?;
    let charged_in = if fee.asset == operation.from.asset.id {
        None
    } else if fee.asset == operation.to.asset.id {
        Some(operation.to.asset.clone())
    } else {
        return None;
    };
    Some(Charged {
        order: handed.order.clone(),
        segment: handed.segment.clone(),
        provider: operation.provider.clone(),
        tuple: rutent_contracts::router_api::TupleKey {
            provider: operation.provider.clone(),
            from: operation.from.clone(),
            to: operation.to.clone(),
        },
        started_at: started_at.clone(),
        amount_in: Amount::new(amount_in)?,
        charged: Amount::new(fee.amount)?,
        charged_in,
        advertised: cited.price?.clone(),
        result,
    })
}

/// A read's key: order, segment, node and provider.
type ReadKey = (String, String, String, String);

/// How many tries each read key (order, segment, node, provider) has in the log: its `read_node_record` effects, less one
/// for the key's last where `held` (order, node, maker) holds the record that read produced. Keyed by segment, so a second
/// segment's reads at the same node and provider count in full (`T-020-67`).
fn rebuilt_tries(
    reads: &[(ReadKey, ReadBy)],
    held: &[(String, String, String)],
) -> BTreeMap<(String, String, String, String), u32> {
    let mut tries: BTreeMap<(String, String, String, String), u32> = BTreeMap::new();
    // Only the grading's reads count toward its tries: the effect says who asked, so the tick's, which ask under the first
    // segment of an order at a node (which the grading may be waiting on too), spend none of them (`T-020-67`).
    for (key, _) in reads.iter().filter(|(_, by)| *by == ReadBy::Grading) {
        *tries.entry(key.clone()).or_default() += 1;
    }
    // The held record forgives the key's last read only where the grading put it: a record a tick's read produced forgives
    // none of the grading's tries (the milestone reviewer's check of `T-020-67`, Low 4).
    for (key, count) in &mut tries {
        let last_by = reads
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, by)| *by);
        if last_by == Some(ReadBy::Grading)
            && held
                .iter()
                .any(|(order, node, maker)| *order == key.0 && *node == key.2 && *maker == key.3)
        {
            *count = count.saturating_sub(1);
        }
    }
    tries.retain(|_, count| *count > 0);
    tries
}

/// The tick's reads the log holds (`by: tick`), counted for each key, and the keys whose last read was the tick's and whose
/// record the log holds for the order, node and provider: what the tick took, which it asks for no more.
fn rebuilt_tick_reads(
    reads: &[(ReadKey, ReadBy)],
    held: &[(String, String, String)],
) -> (BTreeMap<ReadKey, u32>, Vec<ReadKey>) {
    let mut tries: BTreeMap<ReadKey, u32> = BTreeMap::new();
    for (key, _) in reads.iter().filter(|(_, by)| *by == ReadBy::Tick) {
        *tries.entry(key.clone()).or_default() += 1;
    }
    let done = tries
        .keys()
        .filter(|key| {
            reads
                .iter()
                .rev()
                .find(|(k, _)| k == *key)
                .map(|(_, by)| *by)
                == Some(ReadBy::Tick)
                && held.iter().any(|(order, node, maker)| {
                    *order == key.0 && *node == key.2 && *maker == key.3
                })
        })
        .cloned()
        .collect();
    (tries, done)
}

#[cfg(test)]
mod rebuilt_tries_tests {
    use super::{ReadBy, rebuilt_tick_reads, rebuilt_tries};

    /// A reopened Core counts the tick's reads from the log's `by: tick` effects, as its own tries, and takes a record the
    /// tick's last read produced as taken (the milestone reviewer's check of `T-020-67`, Low 1); that record forgives none
    /// of the grading's tries (Low 4).
    // verifies: REQ-ORD-41, NFR-5
    #[test]
    fn tick_reads_are_rebuilt_from_the_log_and_a_tick_taken_record_forgives_no_grading_try() {
        let held = [("o".to_owned(), "n".to_owned(), "p".to_owned())];
        let mut reads: Vec<_> = (0..2).map(|_| (key("s1"), ReadBy::Grading)).collect();
        reads.extend((0..5).map(|_| (key("s1"), ReadBy::Tick)));
        let (tick, done) = rebuilt_tick_reads(&reads, &held);
        assert_eq!(tick.get(&key("s1")), Some(&5));
        assert_eq!(
            done,
            vec![key("s1")],
            "the tick's last read took the record"
        );
        assert_eq!(
            rebuilt_tries(&reads, &held).get(&key("s1")),
            Some(&2),
            "the tick's record forgives none of the grading's two"
        );
        let (_, none) = rebuilt_tick_reads(&reads, &[]);
        assert!(none.is_empty(), "no record held, nothing taken");
    }

    fn key(segment: &str) -> (String, String, String, String) {
        ("o".into(), segment.into(), "n".into(), "p".into())
    }

    /// A record held for the order, node and provider exempts one read of each key, not all of them: a second segment at the
    /// same node doesn't get fresh tries on every restart (`REQ-ORD-41`, `NFR-5`, `T-020-67`).
    // verifies: REQ-ORD-41, NFR-5
    #[test]
    fn restart_exemption_of_a_held_record_is_one_read_of_each_segment_and_not_all_of_a_second() {
        let held = [("o".to_owned(), "n".to_owned(), "p".to_owned())];
        let grading = |segment: &str, n: usize| -> Vec<_> {
            (0..n).map(|_| (key(segment), ReadBy::Grading)).collect()
        };
        let few: Vec<_> = grading("s2", 10)
            .into_iter()
            .chain(grading("s1", 1))
            .collect();
        let tries = rebuilt_tries(&few, &held);
        assert_eq!(
            tries.get(&key("s2")),
            Some(&9),
            "the second segment keeps its tries"
        );
        assert_eq!(
            tries.get(&key("s1")),
            None,
            "the first's one read produced the record"
        );
        assert_eq!(rebuilt_tries(&few, &[]).get(&key("s2")), Some(&10));
    }

    /// The tick's reads, however many, under the waiting segment's own key, leave the grading its full remaining tries
    /// after a restart: only the grading's own reads are counted (`REQ-ORD-41`, `NFR-5`, `T-020-67`).
    // verifies: REQ-ORD-41, NFR-5
    #[test]
    fn restart_after_many_tick_reads_leaves_the_grading_its_tries() {
        let mut reads: Vec<_> = (0..40).map(|_| (key("s1"), ReadBy::Tick)).collect();
        reads.extend((0..3).map(|_| (key("s1"), ReadBy::Grading)));
        assert_eq!(rebuilt_tries(&reads, &[]).get(&key("s1")), Some(&3));
        let only_tick: Vec<_> = (0..40).map(|_| (key("s1"), ReadBy::Tick)).collect();
        assert_eq!(rebuilt_tries(&only_tick, &[]).get(&key("s1")), None);
    }
}

#[cfg(test)]
mod refused_in_log_tests {
    use std::cell::Cell;

    use rutent_contracts::core_internal::{Entry, Receipt};
    use serde_json::{Value, json};

    use super::*;
    use crate::snapshot::Reading;

    struct At(Cell<Reading>);

    impl Clock for At {
        fn now(&self) -> Reading {
            self.0.get()
        }
    }

    /// A Core that reopens reads nothing beside its log: it fails closed on what it cannot read back.
    struct Unread;

    impl Reopening for Unread {
        fn record(&self, _: &Id) -> Option<DecisionRecord> {
            None
        }

        fn kept(&mut self, _: &Digest) -> Option<Vec<u8>> {
            None
        }
    }

    fn receipt(index: usize) -> Receipt {
        serde_json::from_value(json!({
            "log": "log-1",
            "index": index,
            "entry": { "algorithm": "sha-256", "value": format!("{index:064x}") },
        }))
        .expect("a receipt")
    }

    fn fixture() -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/core-internal/fixtures/valid/verified-entry-of-an-effect.json");
        serde_json::from_slice(&std::fs::read(path).expect("the fixture")).expect("JSON")
    }

    /// Core's refusal of `order` for no route right now, under the route's decision record `request`.
    fn refusal(order: &str, request: &str) -> Entry {
        let mut entry = fixture();
        entry["what"] = json!({
            "call": "order_refusal", "request": request, "order": order, "class": "no_route_right_now",
        });
        entry["outcome"] = json!({ "status": "observed" });
        serde_json::from_value(entry).expect("a refusal")
    }

    /// The hand-over of `order`'s segment.
    fn hand_over(order: &str) -> Entry {
        let mut entry = fixture();
        entry["what"]["action"]["order"] = json!(order);
        serde_json::from_value(entry).expect("an effect")
    }

    fn reopened(entries: Vec<Entry>) -> Segments {
        let history: Vec<(Receipt, Entry)> = entries
            .into_iter()
            .enumerate()
            .map(|(at, entry)| (receipt(at), entry))
            .collect();
        let clock = At(Cell::new(Reading::at(1_000)));
        Segments::reopened(
            &clock,
            &Catalogue::new(),
            &history,
            &mut Unread,
            &mut Exposures::new(),
        )
    }

    /// A Core that reopens keeps no transaction for a move's next try (`INV-7`): what a refused move kept lives in memory only,
    /// so the log's hand-over of the order, however many it holds, rebuilds none, and the segment draws a fresh one.
    // verifies: INV-7
    #[test]
    fn a_reopened_core_keeps_no_transaction_for_a_moves_next_try() {
        let segments = reopened(vec![hand_over("ord-17"), refusal("ord-17", "req-a")]);
        assert_eq!(segments.kept_moves.len(), 0);
    }

    /// A refusal the log holds and the order's hand-over after it: the guard passed, so the refusal is history and a Core
    /// that reopens answers no later refusal of the order with it. A refusal after the hand-over, and the refusals of
    /// another order, stay.
    // verifies: NFR-6, INV-8
    #[test]
    fn refusal_before_the_orders_hand_over_is_history_after_a_reopen() {
        let segments = reopened(vec![
            refusal("ord-17", "req-a"),
            refusal("ord-18", "req-b"),
            hand_over("ord-17"),
            refusal("ord-17", "req-c"),
        ]);
        let held: Vec<_> = segments.refused_in_log.keys().cloned().collect();
        assert_eq!(
            held,
            vec![
                ("ord-17".to_owned(), "req-c".to_owned()),
                ("ord-18".to_owned(), "req-b".to_owned()),
            ],
            "the refusal before the hand-over is gone, the one after it and another order's stay"
        );
    }

    fn valid(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/core-internal/fixtures/valid")
            .join(format!("{name}.json"));
        serde_json::from_slice(&std::fs::read(path).expect("the fixture")).expect("JSON")
    }

    /// The log's own entry of the raise Core made about a reserve-owned node.
    fn reserve_raise(order: &str, why: &str) -> Entry {
        let mut raise = valid("raise-of-a-reserve-holding-settled-into-without-a-kept-holder");
        raise["difference"]["order"] = json!(order);
        raise["difference"]["why"] = json!(why);
        let mut entry = fixture();
        entry["what"] = json!({ "call": "raise", "raise": raise });
        entry["outcome"] = json!({ "status": "done" });
        serde_json::from_value(entry).expect("a raise entry")
    }

    /// A Core that reopens on a log that holds a reserve refusal doesn't raise it again: L2.
    // verifies: REQ-CAT-23
    #[test]
    fn a_reserve_refusal_the_log_holds_is_not_raised_again_after_a_reopen() {
        use rutent_contracts::core_internal::ReserveHolding;
        let segments = reopened(vec![
            reserve_raise("ord-17", "held_not_kept"),
            reserve_raise("ord-18", "kept_not_live"),
        ]);
        let held = |order: &str, why| {
            segments
                .reserve_raised
                .contains(&(order.to_owned(), "polygon".to_owned(), why))
        };
        assert!(held("ord-17", ReserveHolding::HeldNotKept));
        assert!(held("ord-18", ReserveHolding::KeptNotLive));
        assert!(!held("ord-17", ReserveHolding::KeptNotLive));
        assert!(!held("ord-19", ReserveHolding::HeldNotKept));
    }

    /// A real reopen, not `note_kept` called by hand: the holder each segment's evidence kept is back, by order, segment
    /// and node, with the entry that keeps it (F1, M1).
    // verifies: REQ-CAT-23
    #[test]
    fn a_reopened_core_has_the_holder_each_segments_evidence_kept() {
        let mut evidence = valid("verified-entry-of-evidence-held-at-a-reserve-owned-node");
        let mut again = evidence.clone();
        evidence["what"]["segment"] = json!("seg-a");
        again["what"]["segment"] = json!("seg-b");
        again["what"]["movement"]["held"]["holder"] =
            json!({ "kind": "operator", "reference": "wallet-module" });
        let to_entry = |v: Value| serde_json::from_value::<Entry>(v).expect("an evidence entry");
        let segments = reopened(vec![to_entry(evidence), to_entry(again)]);
        let kept = |segment| segments.kept_holder("ord-17", "ledger-in", Some(segment));
        assert_eq!(kept("seg-a").map(|k| k.evidence.clone()), Some(receipt(0)));
        assert_eq!(kept("seg-b").map(|k| k.evidence.clone()), Some(receipt(1)));
        assert!(matches!(
            kept("seg-a").map(|k| &k.held.holder),
            Some(rutent_contracts::core_internal::Holder::Reserve { .. })
        ));
        assert!(matches!(
            kept("seg-b").map(|k| &k.held.holder),
            Some(rutent_contracts::core_internal::Holder::Operator { .. })
        ));
        assert!(segments.holds_kept_reserve("ord-17", "ledger-in"));
        // And the gate refuses on what it read back (rule 7: this holds across a restart): the owner's segment goes ahead
        // while the live entry is the kept reserve's, and no other provider's does, nor anyone's once the entry is
        // another reserve's, or is no longer in force.
        use rutent_prov::catalogue::{HoldingAccount, HoldingSource};
        let live = |owner: &str| HoldingAccount {
            reference: owner.to_owned(),
            source: HoldingSource::Reserve {
                owner: owner.to_owned(),
                publisher: "publisher-q".to_owned(),
                asset: "USDC".to_owned(),
            },
            address: Some("0x00000000000000000000000000000000000a11ce".to_owned()),
        };
        let kept = segments
            .kept_holder("ord-17", "ledger-in", Some("seg-a"))
            .map(|k| &k.held);
        use super::reserve::gate;
        use rutent_contracts::core_internal::ReserveHolding;
        assert_eq!(
            gate(Some(&live("reserve-q")), true, kept, "reserve-q"),
            Ok(())
        );
        assert_eq!(
            gate(Some(&live("reserve-q")), true, kept, "another"),
            Err(ReserveHolding::OutByAnother)
        );
        assert_eq!(
            gate(Some(&live("reserve-r")), true, kept, "reserve-r"),
            Err(ReserveHolding::KeptNotLive)
        );
        assert_eq!(
            gate(Some(&live("reserve-q")), false, kept, "reserve-q"),
            Err(ReserveHolding::KeptNotLive)
        );
        let none = segments
            .kept_holder("ord-17", "ledger-in", Some("seg-zzz"))
            .map(|k| &k.held);
        assert_eq!(
            gate(Some(&live("reserve-q")), true, none, "reserve-q"),
            Err(ReserveHolding::HeldNotKept),
            "a segment the log kept no holder for lets nothing leave"
        );
    }

    /// With no hand-over after it, the refusal stands: it is the answer while the guard refuses the same route.
    // verifies: NFR-6, INV-8
    #[test]
    fn refusal_with_no_hand_over_after_it_stands_after_a_reopen() {
        let segments = reopened(vec![refusal("ord-17", "req-a")]);
        assert_eq!(segments.refused_in_log.len(), 1);
    }
}
