//! Core's order run (`T-020-61`, #143's first agreed blocker: no v0 behaviour may have the scenario assembly as its only
//! caller): the last job of every tick, [`Job::Run`](super::Job::Run), Core's own body over the same [`Ports`] as every
//! other job.
//!
//! Each tick, in this order:
//!
//! 1. **What each started order runs on, held** ([`resume`]): every order whose `route_chosen` the log holds and intake
//!    holds nothing to run on for (a Core that reopened, an order filed on an automatic deposit, a linked order a hand-on
//!    started) is built from the log as intake's acceptance builds it (`intake::started_on`): the record read back from
//!    the evidence store and held to the log's digest (the review's L6), the authorisation its acceptance names as policy
//!    holds it in force, the order's own origin, session and inputs. A linked order's authorisation is registered with
//!    policy first, as its acceptance names it. An order a reopened Core holds is never given anything to run on
//!    (`T-020-46`, `T-020-52`: the held gate is Core's).
//! 2. **Each started order's parts, run** ([`Segments::run_part`](crate::segments::Segments::run_part)), each on the
//!    route it runs on now: the last recalculated, read from Core's rebuilt `Segments::routes_ran`, else the first. A
//!    segment begun before Core stopped is carried on first ([`Segments::carry_on`](crate::segments::Segments::carry_on),
//!    item 8). A part with work left ([`Segments::work_left`](crate::segments::Segments::work_left)) is run, and each
//!    segment it left unknown is asked where it stands, once, at a provider that declares a status query (`T-020-47`);
//!    the schedule asks again at its cadence. An answer that says the move settled, and grades at or above its tuple's
//!    floor, settles the segment while its part isn't stuck (#634), and the part runs on at the next tick.
//! 3. **Recalculation** (`REQ-ORD-22`: automatic, at the user's cost; `REQ-ORD-4`: bounded): a part with nothing left to
//!    run whose route failed where its value is evidenced is recalculated from there, and the new route runs on the next
//!    tick: one step of a part a tick, so what each step recorded is in the log before the next is taken. A part whose
//!    failed segment owes its reversal isn't recalculated (the review of `T-020-57`), and a route recalculated and not
//!    yet run never is again: Core's run recalculates only a part with nothing left to run whose route failed. Past the bound, or with no route offered, the part is
//!    declared stuck for want of a route (`REQ-ORD-28`), for the operator.
//! 4. **The hand-ons done** (`REQ-ORD-43`, `REQ-ORD-40`): each stuck part whose decided hand-on Core's mover carried out,
//!    its withdrawal from the holding account done on the account's own word, is handed on to its linked order, and the
//!    linked order's start is proven by that word ([`HandOn::hand_on`](crate::hand_on::HandOn::hand_on),
//!    [`HandOn::prove_start`](crate::hand_on::HandOn::prove_start)); the next tick builds what the linked order runs on and
//!    runs it. The withdrawal is the mover's record, or, for a Core that reopened, the log's
//!    ([`crate::hand_on::withdrawn_in_the_log`]).
//!
//! **Fails closed.** A port that can't answer leaves the order's work for the next tick, and the round says why.

use rutent_contracts::core_internal::{
    Action, Actor, Entry, Outcome, Receipt, Resolution, RouteEnd, VerifiedEntry, What,
};
use rutent_contracts::router_api::{DecisionRecord, Id};
use rutent_contracts::state_machine::{Observed, RecordedInput, SegmentState};
use rutent_router::RouteFinder;

use super::jobs::{Jobs, Ports, current_route, record_entry};
use super::{StatusTried, Unknown};
use crate::hand_on::{Basis, HandedOn, Handing, Start};
use crate::intake::{
    Begun, DESTINATION_INPUT, Placed, Started, accepted_authorisation, held_record, started_on,
};
use crate::recalc::{Ask, Recalculation, route_end};
use crate::reversal::{Asked, At, CarriedReversal, Carrier, Confirmation, Owing, ReversalError};
use crate::rounds::{self, Presence};
use crate::segments::{CarriedOn, CarryOn, Confirmation as DestinationConfirmation, Live, Ran};
use crate::stuck::NoRouteLeft;

/// One part of one order, as Core's run took it on a tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartRan {
    /// The order.
    pub order: Id,
    /// The part.
    pub part: Id,
    /// Each segment begun before a restart that the run carried on, and how (item 8).
    pub carried_on: Vec<(Id, CarriedOn)>,
    /// What the part's run came to, where it had work left; `None` where it had none.
    pub ran: Option<Result<Ran, String>>,
    /// The recalculation tried for the part, where nothing of it was left to run and its route failed (`REQ-ORD-22`):
    /// the new route runs on the next tick.
    pub recalculated: Option<Result<Recalculation, String>>,
    /// The part declared stuck for want of a route, where its recalculation left none (`REQ-ORD-28`): the receipt of
    /// its `no_route` input, or why it wasn't recorded.
    pub no_route: Option<Result<Receipt, String>>,
    /// The status questions Core put after the run, about the segments it left unknown (`T-020-47`).
    pub asked: Vec<StatusTried>,
    /// Each failed segment's reversal the run took on this tick (`REQ-ORD-3`, `REQ-ORD-11`, `REQ-ORD-30`).
    pub reversed: Vec<ReversalRan>,
    /// How the destination confirmed before the part's last segment came out, where it wasn't the owner accepted and so
    /// nothing was handed over (`REQ-ORD-24`); `None` where the part wasn't held back.
    pub held_back: Option<DestinationConfirmation>,
    /// The segment, and its provider, the run left unbegun because the provider's releases are held until the operator
    /// confirms them: nothing of it was recorded, and a later run begins it (`T-013-11`); `None` where no segment waited.
    pub waiting_on_release: Option<(Id, Id)>,
}

/// A failed segment's reversal, as Core's run took it on a tick (`T-020-61`, item 10): recorded owed in the catalogue's
/// list, then, in turn, asked of the failed provider while it carries it and confirmed with the origin reserve, or the
/// node's holder, until it completes (`REQ-ORD-3`, `REQ-ORD-11`, `REQ-ORD-30`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReversalRan {
    /// The failed segment.
    pub segment: Id,
    /// The reversal owed, as the catalogue's list keeps it, or why it wasn't recorded.
    pub owed: Result<Owing, ReversalError>,
    /// The failed provider asked to reverse it, where Core asked this tick.
    pub asked: Option<Result<Asked, ReversalError>>,
    /// The last ask's unknown outcome carried on, where Core carried it on this tick: its status asked, its operation
    /// repeated or its recorded answer read, under the ask's own transaction.
    pub carried_on: Option<Result<CarriedReversal, ReversalError>>,
    /// The confirmation asked this tick, where Core asked one.
    pub confirmed: Option<Result<Confirmation, ReversalError>>,
}

impl ReversalRan {
    /// The `stuck_resolved` entry that closed this reversal's part, where Core took no step on it for that: the desk's
    /// read of it, as "closed by resolution, unpaid", naming the entry ([`ReversalRan::closure`]).
    pub fn closed_by_resolution(&self) -> Option<&Receipt> {
        match &self.owed {
            Err(ReversalError::ClosedByResolution { entry, .. }) => Some(entry),
            _ => None,
        }
    }

    /// The desk's words for a reversal closed by its resolution, naming the entry; none where it isn't closed.
    pub fn closure(&self) -> Option<String> {
        self.closed_by_resolution().map(|entry| {
            format!(
                "closed by resolution, unpaid: entry {} of {}",
                u64::from(entry.index),
                entry.log.as_str()
            )
        })
    }

    /// Whether the reversal completed on this step: the failed provider's answer counted, or the confirmation did.
    pub fn completed(&self) -> bool {
        matches!(&self.asked, Some(Ok(asked)) if asked.completed.is_some())
            || matches!(&self.carried_on, Some(Ok(carried)) if carried.completed.is_some())
            || matches!(&self.confirmed, Some(Ok(Confirmation::Completed(_))))
    }
}

/// A hand-on Core's run recorded, or tried to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandedOnRan {
    /// The order handed on.
    pub order: Id,
    /// The linked order.
    pub linked: Id,
    /// The hand-on, its start proven, or why it wasn't.
    pub handed: Result<HandedOn, String>,
}

/// What Core's run did on a tick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runs {
    /// The hand-ons recorded.
    pub handed_on: Vec<HandedOnRan>,
    /// The orders whose run Core built from the log this tick: what each runs on, now held.
    pub started: Vec<Id>,
    /// Each part of each started order, as the run took it.
    pub parts: Vec<PartRan>,
    /// The hand-ons the mover refused since the last tick because the linked order's ends differ.
    pub hand_on_refused: Vec<crate::stuck::HandOnRefusal>,
}

impl Runs {
    /// What the run of `order` came to this tick, each part's in order: what ran, or the first part's error. Empty
    /// where no part of it had work left.
    pub fn ran(&self, order: &Id) -> Result<Vec<Ran>, String> {
        self.parts
            .iter()
            .filter(|p| &p.order == order)
            .filter_map(|p| p.ran.clone())
            .collect()
    }

    /// The hand-on of `order` recorded this tick, where one was.
    pub fn handed_on(&self, order: &Id) -> Option<&Result<HandedOn, String>> {
        self.handed_on
            .iter()
            .find(|h| &h.order == order)
            .map(|h| &h.handed)
    }

    /// The reversals of `order`'s failed segments the run took this tick.
    pub fn reversed(&self, order: &Id) -> Vec<&ReversalRan> {
        self.parts
            .iter()
            .filter(|p| &p.order == order)
            .flat_map(|p| p.reversed.iter())
            .collect()
    }

    /// The recalculation tried for `order` this tick, where one was.
    pub fn recalculated(&self, order: &Id) -> Option<&Result<Recalculation, String>> {
        self.parts
            .iter()
            .filter(|p| &p.order == order)
            .find_map(|p| p.recalculated.as_ref())
    }
}

/// The route a part runs on now.
struct Route {
    record: DecisionRecord,
    segments: Vec<Id>,
    at: usize,
    end: RouteEnd,
}

impl Route {
    fn live<'a>(
        &'a self,
        order: &'a Id,
        part: &'a Id,
        started: &'a Started,
        actors: &'a super::Actors,
        record_entry: Option<&'a Receipt>,
    ) -> Live<'a> {
        Live {
            order,
            part,
            segments: &self.segments,
            record: &self.record,
            at: self.at,
            authorisation: &started.authorisation,
            origin_reserve: &started.origin,
            route: &self.end,
            caller: &actors.core,
            core: &actors.core,
            operator: &actors.operator,
            session: started.session.as_ref(),
            inputs: &started.inputs,
            floor: started.floor.as_ref(),
            record_entry,
        }
    }
}

/// Core's own resume (`T-020-61`, items 1, 2 and 5): what each order the log started runs on, built from the log and
/// held by intake where intake holds nothing for it yet, and the decision record of each route recalculated since, held
/// to the log's digest. An order a reopened Core holds, its inputs unreadable, is given nothing to run on: the held gate
/// is Core's. The deployment calls it once as Core reopens, and each tick runs it first. Answers the orders it built.
pub fn resume(ports: &mut dyn Ports) -> Vec<Id> {
    let history = ports.history();
    let mut built = Vec::new();
    for (_, entry) in &history {
        let Entry::Verified(VerifiedEntry {
            what: What::Input { input },
            ..
        }) = entry
        else {
            continue;
        };
        let Observed::RouteChosen { handed_on_from, .. } = &input.observed else {
            continue;
        };
        let Some(order) = Id::new(input.subject.order.as_str()) else {
            continue;
        };
        if ports.intake().started(&order).is_some() || ports.intake().held(&order) {
            continue;
        }
        let started = match handed_on_from {
            None => started_plain(ports, &history, &order, input),
            Some(from) => Id::new(from.as_str())
                .and_then(|from| started_linked(ports, &history, &order, &from, input)),
        };
        if let Some(started) = started {
            ports.with_intake(&mut |intake| intake.hold_started(&order, started.clone()));
            if ports.intake().started(&order).is_some() {
                built.push(order);
            }
        }
    }
    // The segments follow each started order from its start, as the log took it (`T-020-08`): the only start of an
    // order they act on.
    for order in ports.intake().started_orders() {
        if ports.segments().order(&order).is_some() {
            continue;
        }
        let Some(start) = crate::intake::start_in(&history, &order) else {
            continue;
        };
        ports.with_segments(&mut |segments, parts| {
            let _ = segments.follow(parts.clock, &start);
        });
    }
    // The record of each route recalculated since an order started, read back as its first route's is.
    for order in ports.intake().started_orders() {
        let later: Vec<Id> = ports
            .segments()
            .routes_ran(&order)
            .map(|(_, later)| later.iter().map(|r| r.record.clone()).collect())
            .unwrap_or_default();
        for id in later {
            if ports.intake().decision_record(&id).is_some() {
                continue;
            }
            if let Some(record) = held_record(&history, &mut |c| ports.kept(c), &id) {
                ports.with_intake(&mut |intake| intake.hold_record(record.clone()));
            }
        }
    }
    ports.fed();
    built
}

/// What an order intake opened, or one filed on an automatic deposit, runs on, from the log.
fn started_plain(
    ports: &mut dyn Ports,
    history: &[(Receipt, Entry)],
    order: &Id,
    start: &RecordedInput,
) -> Option<Started> {
    let authorisation = accepted_authorisation(history, order)?;
    let authorised = ports.in_force(order, &authorisation)?;
    let begun = if let Some(request) = ports.intake().request_of(order) {
        Begun {
            origin: request.origin_reserve.clone(),
            session: Some(request.session.clone()),
            inputs: request.inputs.clone(),
            delivers: None,
        }
    } else {
        let filing = ports.arrivals().filing_of(order)?.clone();
        let mut inputs = filing.inputs.clone();
        inputs.insert(
            DESTINATION_INPUT.to_owned(),
            filing.destination.account.as_str().to_owned(),
        );
        Begun {
            origin: authorised.origin_reserve.clone(),
            session: Some(filing.session.clone()),
            inputs,
            // What the route delivers before the operator's fee: the chosen candidate's, as the filing's quote showed it.
            delivers: None,
        }
    };
    let built = started_on(
        history,
        &mut |c| ports.kept(c),
        order,
        start,
        &authorised,
        begun.clone(),
    );
    // A filed order's route delivers what its chosen candidate's parts give out, where no move names it yet.
    built.or_else(|| {
        let Observed::RouteChosen {
            decision_record, ..
        } = &start.observed
        else {
            return None;
        };
        let record = held_record(
            history,
            &mut |c| ports.kept(c),
            &Id::new(decision_record.as_str())?,
        )?;
        let delivers = record
            .chosen()?
            .parts
            .iter()
            .try_fold(rutent_contracts::router_api::Amount::zero(), |sum, part| {
                sum.checked_add(&part.operations.last().amount_out)
            })?;
        started_on(
            history,
            &mut |c| ports.kept(c),
            order,
            start,
            &authorised,
            Begun {
                delivers: Some(delivers),
                ..begun
            },
        )
    })
}

/// What a linked order a hand-on started runs on (`REQ-ORD-43`): its acceptance's authorisation, as policy holds it in
/// force since the customer gave it at the acceptance under its own floor ([`crate::intake::linked::accept_linked`]), the
/// first order's route end, the acceptance's session, and the customer's inputs as Core kept them, with the destination's
/// account as the deposit's input.
fn started_linked(
    ports: &mut dyn Ports,
    history: &[(Receipt, Entry)],
    order: &Id,
    from: &Id,
    start: &RecordedInput,
) -> Option<Started> {
    let (authorisation, session) = history.iter().find_map(|(_, e)| match e {
        Entry::Verified(VerifiedEntry {
            what:
                What::Acceptance {
                    order: o,
                    authorisation,
                    session,
                    ..
                },
            ..
        }) if o == order => Some((authorisation.clone(), session.clone())),
        _ => None,
    })?;
    let original = ports.intake().started(from)?.route.clone();
    let Observed::RouteChosen { parts, .. } = &start.observed else {
        return None;
    };
    let first = Id::new(parts.first()?.segments.first()?.provider.as_str())?;
    // The authorisation the customer gave at its acceptance, under its own floor, as policy holds it in force: Core
    // composes none in the customer's name (the review of #355, H2). With none in force, the linked order never starts.
    let authorised = ports.in_force(order, &authorisation)?;
    // The customer's inputs, as Core kept them at its acceptance, and the destination's account as the deposit's.
    let inputs = held_destination(
        crate::intake::linked::linked_inputs(history, &mut |c| ports.kept(c), order),
        &authorised.destination.account,
    );
    started_on(
        history,
        &mut |c| ports.kept(c),
        order,
        start,
        &authorised,
        Begun {
            origin: first,
            session,
            inputs,
            delivers: Some(original.delivers.clone()),
        },
    )
    .map(|mut started| {
        // The route ends where the first order's does: a linked order delivers to the same destination.
        started.route = original;
        started
    })
}

impl Jobs<'_> {
    /// The run's body for one tick (see the module's docs).
    pub(super) fn run_orders(&mut self) -> Runs {
        let started = resume(self.ports_mut());
        let mut parts = Vec::new();
        for order in self.ports().intake().started_orders() {
            let Some(started) = self.ports().intake().started(&order).cloned() else {
                continue;
            };
            for placed in started.parts() {
                parts.push(self.run_part(&order, &started, &placed));
            }
        }
        // A hand-on recorded now starts its linked order, which the next tick builds and runs.
        let handed_on = self.hand_ons();
        // The hand-ons the mover refused for their ends since the last tick: the host writes them to its journal.
        let hand_on_refused = self.ports().mover().take_refusals();
        Runs {
            handed_on,
            started,
            parts,
            hand_on_refused,
        }
    }

    /// The route `placed` of `order` runs on now: the last recalculated, else the first.
    fn route_now(&mut self, order: &Id, started: &Started, placed: &Placed) -> Option<Route> {
        let recalculated = self
            .ports()
            .segments()
            .routes_ran(order)
            .is_some_and(|(_, later)| later.iter().any(|r| r.part == placed.part));
        if !recalculated {
            return Some(Route {
                record: started.record.clone(),
                segments: placed.segments.clone(),
                at: placed.at,
                end: started.route.clone(),
            });
        }
        let (record, segments) = current_route(self.ports(), order, started, placed)?;
        let authorised = self.ports_mut().in_force(order, &started.authorisation)?;
        let end = route_end(
            record.chosen()?.parts.first(),
            &record.bounds.operator_fee,
            &authorised,
        )?;
        Some(Route {
            record,
            segments,
            at: 0,
            end,
        })
    }

    fn run_part(&mut self, order: &Id, started: &Started, placed: &Placed) -> PartRan {
        let mut ran = PartRan {
            order: order.clone(),
            part: placed.part.clone(),
            carried_on: Vec::new(),
            ran: None,
            recalculated: None,
            no_route: None,
            asked: Vec::new(),
            reversed: Vec::new(),
            held_back: None,
            waiting_on_release: None,
        };
        let Some(route) = self.route_now(order, started, placed) else {
            ran.ran = Some(Err("the route the part runs on now isn't held".to_owned()));
            return ran;
        };
        // A segment begun before Core stopped, carried on (item 8).
        let core = self.ports().actors().core;
        for segment in &route.segments {
            if !self.ports().segments().awaits_answer(order, segment) {
                continue;
            }
            let mut carried = CarriedOn::Failed;
            self.ports_mut().with_segments(&mut |segments, parts| {
                carried = segments.carry_on(
                    parts,
                    &CarryOn {
                        order,
                        segment,
                        core: &core,
                    },
                );
            });
            self.ports_mut().fed();
            ran.carried_on.push((segment.clone(), carried));
        }
        // Each segment that failed owing its reversal on an earlier tick is taken a step on: recorded owed and its provider
        // asked, or its reversal confirmed (item 10). One step a tick, as recalculation is.
        ran.reversed = self.reverse_owed(order, &placed.part, &route);
        // A part runs, or, where nothing of it is left to run and its route failed, is recalculated: one step a tick, so the
        // recalculated route runs on the next (`REQ-ORD-22`).
        if self
            .ports()
            .segments()
            .work_left(order, &placed.part, &route.segments)
        {
            ran.ran = Some(self.run_route(order, started, &placed.part, &route));
            // The part stopped before its last segment because its destination didn't confirm as the owner accepted: nothing
            // was handed over, the customer is told why, and the part's run is its own signal (`PartRan::held_back`),
            // not a run of segments, so what follows is the guard's alone (`REQ-ORD-24`).
            let mut held_back = None;
            self.ports_mut()
                .with_segments(&mut |segments, _| held_back = segments.not_confirmed(order));
            if let Some(why) = held_back {
                self.ports_mut()
                    .with_intake(&mut |intake| intake.destination_not_confirmed(order, why));
                ran.held_back = Some(why);
                ran.ran = None;
            }
            self.ports_mut().with_segments(&mut |segments, _| {
                ran.waiting_on_release = segments.waiting_on_release(order)
            });
            // What the customer is told follows the guard: it can't proceed while the guard refuses the part, and is
            // accepted again once it passes (`REQ-ORD-18`).
            match &ran.ran {
                Some(Ok(Ran::Refused { refused, .. })) => {
                    let class = refused.class;
                    self.ports_mut()
                        .with_intake(&mut |intake| intake.route_refused(order, class));
                    if let Err(why) = self.end_refused(order) {
                        ran.ran = Some(Err(why));
                    }
                }
                Some(Ok(Ran::Segments(_))) => {
                    self.ports_mut()
                        .with_intake(&mut |intake| intake.route_passes(order));
                }
                _ => {}
            }
            ran.asked
                .extend(self.ask_unknown(order, &placed.part, &route.segments));
        } else if !ran.reversed.iter().any(ReversalRan::completed)
            && self.failed(order, &placed.part, &route)
        {
            // A reversal that completed this tick was the part's step: the part is recalculated from its value on the next.
            let recalculated = self.recalculate(order, started, &placed.part);
            match &recalculated {
                Ok(Recalculation::Recalculated(new)) => {
                    let record = new.record.clone();
                    self.ports_mut()
                        .with_intake(&mut |intake| intake.hold_record(record.clone()));
                }
                Ok(
                    outcome @ (Recalculation::NoRouteLeft { .. }
                    | Recalculation::NoRoute { .. }
                    | Recalculation::Rejected { .. }),
                ) => {
                    ran.no_route = Some(self.no_route(order, &placed.part, outcome, &route.record));
                }
                _ => {}
            }
            ran.recalculated = Some(recalculated);
        }
        self.tell_payer_instructions(order);
        ran
    }

    /// What `order`'s withdrawals' signed results ask of the payer, as their reserves signed them and the segments hold
    /// them now, told to the order's caller unchanged (provider-role 5.0.0): after every run of a part and every late
    /// answer taken, so one the segments retired is told no more from the same tick on.
    pub(super) fn tell_payer_instructions(&mut self, order: &Id) {
        let mut instructions = Vec::new();
        self.ports_mut().with_segments(&mut |segments, _| {
            instructions = segments.payer_instructions(order);
        });
        self.ports_mut().with_intake(&mut |intake| {
            intake.payer_instructions(order, instructions.clone());
        });
    }

    /// Runs `route` of `part` through the segments, the one way a part runs.
    fn run_route(
        &mut self,
        order: &Id,
        started: &Started,
        part: &Id,
        route: &Route,
    ) -> Result<Ran, String> {
        let actors = self.ports().actors();
        // The view of the history ends with this block: `confirm_destination` below takes its own, and a second view
        // taken under a live one could not make room (bloque-app/rutent#699).
        let (entry, judgements) = {
            let history = self.ports().history();
            let entry = record_entry(&history, &route.record);
            // The judgements the route's eligibility figures carry, each found in the log (`REQ-CPL-12`): what Core
            // declares the inputs of a segment it hands over rest on, before the segment is handed over.
            let judgements: Vec<_> = route
                .record
                .snapshot
                .figures
                .iter()
                .filter_map(|f| match &f.value {
                    rutent_contracts::router_api::FigureValue::Eligibility {
                        judgement, ..
                    } => {
                        let ports = self.ports_mut();
                        crate::reliance::stated_judgement(
                            &history,
                            &mut |c| ports.kept(c),
                            judgement,
                        )
                        .map(|found| ((**judgement).clone(), found))
                    }
                    _ => None,
                })
                .collect();
            (entry, judgements)
        };
        let live = route.live(order, part, started, &actors, entry.as_ref());
        let mut ran = self.run_lent(&live, &judgements);
        // The part stopped right before its last segment, which moves value, for want of a confirmation of its
        // destination (`REQ-ORD-24`): confirmed now, once, and the part run again with the answer; one that isn't the
        // owner accepted hands nothing over.
        let mut asked = None;
        self.ports_mut()
            .with_segments(&mut |segments, _| asked = segments.asked_to_confirm(order));
        if let Some(segment) = asked {
            let confirmation = self.confirm_destination(order, &segment);
            self.ports_mut()
                .with_segments(&mut |segments, _| segments.confirmed(order, confirmation));
            ran = self.run_lent(&live, &judgements);
        }
        ran
    }

    /// Lends the segments to run the part `live` once.
    fn run_lent(
        &mut self,
        live: &Live<'_>,
        judgements: &[(
            rutent_contracts::provider_role::Statement<rutent_contracts::provider_role::Judgement>,
            crate::reliance::Judgement,
        )],
    ) -> Result<Ran, String> {
        let mut ran = Err("the segments weren't lent".to_owned());
        self.ports_mut().with_segments(&mut |segments, parts| {
            segments.declare_cited(live, &mut |statement| {
                judgements
                    .iter()
                    .find(|(held, _)| held == statement)
                    .map(|(_, found)| found.clone())
            });
            ran = segments
                .run_part(parts, live)
                .map_err(|why| format!("{why:?}"));
        });
        self.ports_mut().fed();
        ran
    }

    /// Confirms the destination of `order` again, right before its last segment moves value (`REQ-ORD-24`): resolved
    /// through the destination register against the owner the customer accepted, and recorded as a `destination_check`
    /// (every time it is the owner accepted, as the check before value moves; where it isn't, once for each outcome, so a
    /// wait that goes on writes no entry a tick). Where intake holds no owner (a Core that reopened), the first
    /// confirmation is the baseline, as acceptance takes it; where the register can't be asked, the order waits.
    fn confirm_destination(&mut self, order: &Id, segment: &Id) -> DestinationConfirmation {
        let mut held = None;
        self.ports_mut()
            .with_intake(&mut |intake| held = intake.accepted_destination(order));
        // An order intake holds no request of (one opened on an automatic deposit, `REQ-ORD-13`, or a linked order,
        // `REQ-ORD-43`) is confirmed against the destination its authorisation names and the beneficiary of its
        // acceptance; there is no order that isn't confirmed (`REQ-ORD-24`).
        let from_intake = held.is_some();
        let history = self.ports().history();
        let (authorised, beneficiary) = if held.is_some() {
            (None, None)
        } else {
            let authorisation = self
                .ports()
                .intake()
                .started(order)
                .map(|started| started.authorisation.clone());
            let authorised = authorisation.and_then(|a| self.ports_mut().in_force(order, &a));
            let beneficiary = history.iter().rev().find_map(|(_, entry)| match entry {
                Entry::Verified(v) => match &v.what {
                    What::Acceptance {
                        order: o, parties, ..
                    } if o.as_str() == order.as_str() => Some(parties.beneficiary.clone()),
                    _ => None,
                },
                Entry::Stated(_) => None,
            });
            (authorised, beneficiary)
        };
        // Where Core can't find the destination to confirm, the order waits: it is never taken for confirmed.
        let Some((destination, accepted)) =
            confirmation_target(held, authorised.as_ref(), beneficiary.as_ref())
        else {
            return DestinationConfirmation::NotYet;
        };
        let last = history.iter().rev().find_map(|(_, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                What::DestinationCheck {
                    order: o, outcome, ..
                } if o.as_str() == order.as_str() => Some(*outcome),
                _ => None,
            },
            Entry::Stated(_) => None,
        });
        // A refusal is final for the confirmation it was: the order holds, the destination isn't resolved again, and only
        // an act of the customer's or the operator's, which records a check of its own, ends the hold.
        if last == Some(rutent_contracts::core_internal::DestinationOutcome::Refused) {
            return DestinationConfirmation::Refused;
        }
        // The commitment to the owner the route was accepted at, as the log holds it (the acceptance's check names no
        // segment): what a Core that reopened, which holds no owner in memory, compares the fresh owner with.
        let logged = history.iter().rev().find_map(|(_, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                What::DestinationCheck {
                    order: o,
                    accepted_owner: Some(committed),
                    segment: None,
                    ..
                } if o.as_str() == order.as_str() => Some(committed.clone()),
                _ => None,
            },
            Entry::Stated(_) => None,
        });
        let reopened = from_intake && accepted.is_none();
        let mut found = None;
        self.ports_mut().with_arrivals(&mut |_, desk| {
            let (confirmation, outcome, owner) = match desk.destinations.resolve(&destination) {
                crate::intake::Resolution::Owner(now) if reopened => {
                    let fresh =
                        crate::intake::owner_commitment(&mut *desk.parts.operator_key, order, &now);
                    compared_with_commitment(&now, fresh.as_ref(), logged.as_ref())
                }
                other => confirmed_as(other, accepted.as_ref()),
            };
            // The check right before the last segment moves value is a record of its own, written every time it is the
            // owner accepted: it names the segment and commits to the owner (`REQ-ORD-24`). Any other outcome is written when
            // it differs from the last the log holds, so a wait that goes on writes nothing a tick.
            let recorded = if confirmation == DestinationConfirmation::Same {
                crate::intake::check_destination(
                    desk,
                    order,
                    &destination,
                    outcome,
                    crate::intake::Committed {
                        // Only a customer's order commits to its owner: a filed or linked order's owner is read from the
                        // log (its acceptance's beneficiary), and the key is not read for it.
                        owner: owner.as_ref().filter(|_| from_intake),
                        segment: Some(segment),
                    },
                )
                .is_ok()
            } else if last != Some(outcome) {
                crate::intake::check_destination(
                    desk,
                    order,
                    &destination,
                    outcome,
                    crate::intake::Committed::default(),
                )
                .is_ok()
            } else {
                true
            };
            // A check the log couldn't take is no confirmation: the part is asked again on the next tick, and the order is
            // held back as one not resolved yet until the log takes it (the log's failure is the host's to report).
            found = Some(if recorded {
                (confirmation, owner)
            } else {
                (DestinationConfirmation::NotYet, None)
            });
        });
        let Some((confirmation, owner)) = found else {
            return DestinationConfirmation::NotYet;
        };
        if let Some(owner) = owner {
            self.ports_mut()
                .with_intake(&mut |intake| intake.accepted_at(order, owner.clone()));
        }
        confirmation
    }

    /// Takes a step on the reversal of each segment of `part` that failed owing it (`REQ-ORD-3`, `REQ-ORD-11`,
    /// `REQ-ORD-30`; `T-020-61`, item 10), one step a tick: recorded owed in the catalogue's list; then, while the failed
    /// provider carries it, the step [`Reversals::next_step`](crate::reversal::Reversals::next_step) names. The provider
    /// is asked once, under one transaction, and again only where every earlier ask failed, moving nothing, on the
    /// retry cadence and up to the cap; an ask whose outcome is unknown is carried on once under its own transaction
    /// (its status, a safe repeat, or the answer the platform recorded), never asked again (the review of #355's round
    /// 2, H1); and the origin reserve, or the node's holder, is asked to confirm on the cadence and up to the cap, past
    /// which the part is the stuck check's. Where the provider can't be asked (no reserve at the node, policy's
    /// refusal), the confirmation is asked on the same tick. A Core that reopens rebuilds all of it from the log. One
    /// the customer or the operator carries, on the provider's showing they accepted, is theirs: Core asks no one. A
    /// stuck part's reversal still runs: the provider carries it while a dispute over its fault stands, and the value it
    /// returns goes back where it came from, which the part's resolution may then cite. A deposit owes none.
    fn reverse_owed(&mut self, order: &Id, part: &Id, route: &Route) -> Vec<ReversalRan> {
        use crate::reversal::ReversalStep;
        let segments = self.ports().segments();
        let owed: Vec<Id> = segments
            .order(order)
            .into_iter()
            .flat_map(|o| o.parts.iter())
            .filter(|p| p.part_id.as_str() == part.as_str())
            .flat_map(|p| p.segments.iter())
            .filter(|s| {
                s.state == SegmentState::FailedReversalOwed
                    && s.kind != rutent_contracts::state_machine::OperationKind::Deposit
            })
            .filter_map(|s| Id::new(s.segment_id.as_str()))
            .filter(|s| self.ports().reversals().completed(order, s).is_none())
            .collect();
        let mut done = Vec::new();
        for segment in owed {
            let history = self.ports().history();
            let bounds = route.record.bounds.clone();
            let mut step = ReversalRan {
                segment: segment.clone(),
                owed: Err(ReversalError::Unknown),
                asked: None,
                carried_on: None,
                confirmed: None,
            };
            self.ports_mut()
                .with_reversal_desk(&mut |reversals, parts, desk| {
                    reversals.follow(order, &history);
                    let at = At {
                        order,
                        part,
                        segment: &segment,
                    };
                    // Recorded owed on the first tick it is seen, its own step; taken on from the tick after.
                    let first = reversals.owing(order, &segment).is_none();
                    step.owed = reversals.owe(parts, at);
                    if first || step.owed.is_err() {
                        return;
                    }
                    let carried_by_provider = reversals
                        .carrier(order, &segment)
                        .is_none_or(|c| matches!(c, Carrier::Provider(_)));
                    if !carried_by_provider {
                        return;
                    }
                    let now = parts.clock.now().timestamp().map_or(0, |t| {
                        u64::try_from(t.unix_nanos() / 1_000_000_000).unwrap_or(0)
                    });
                    let mut moving = crate::reversal::Moving {
                        decisions: &mut *desk.decisions,
                        modules: desk.platform.modules(),
                    };
                    match reversals.next_step(order, &segment, now) {
                        ReversalStep::Ask => {
                            struct Nobody;
                            impl crate::rounds::Providers for Nobody {
                                fn ask(&mut self, _: &Id, _: &[u8]) -> Option<Vec<u8>> {
                                    None
                                }
                            }
                            let mut asking = crate::reversal::Asking {
                                bounds: &bounds,
                                key: &mut *desk.key,
                                providers: &mut Nobody,
                                records: &desk.records,
                                closing: desk.closing,
                            };
                            let before = reversals.asks_sent(order, &segment);
                            let asked = reversals.ask(parts, &mut asking, &mut moving, at);
                            // Asked, its answer the provider's to give: taken on from the next tick. Where the provider
                            // couldn't be asked and nothing went (no reserve at the node, policy's refusal), the
                            // confirmation is asked now.
                            let sent_nothing =
                                asked.is_err() && reversals.asks_sent(order, &segment) == before;
                            step.asked = Some(asked);
                            if !sent_nothing {
                                return;
                            }
                        }
                        ReversalStep::CarryOn => {
                            step.carried_on =
                                Some(reversals.carry_on_reversal(parts, &mut moving, at));
                            return;
                        }
                        ReversalStep::Confirm => {}
                        ReversalStep::Wait => return,
                    }
                    if !reversals.confirm_due(order, &segment, now) {
                        return;
                    }
                    let mut asking = crate::reversal::Asking {
                        bounds: &bounds,
                        key: &mut *desk.key,
                        providers: desk.platform.providers(),
                        records: &desk.records,
                        closing: desk.closing,
                    };
                    step.confirmed = Some(reversals.confirm_reversal(parts, &mut asking, at));
                });
            self.ports_mut().fed();
            done.push(step);
        }
        done
    }

    /// Asks where each of `segments` stands that the run left unknown, once, at a provider that declares a status
    /// query (`REQ-ORD-1`, `T-020-47`); the schedule asks again at its provider's cadence.
    fn ask_unknown(&mut self, order: &Id, part: &Id, segments: &[Id]) -> Vec<StatusTried> {
        let mut asked = Vec::new();
        for segment in segments {
            let Some(moved) = self.ports().segments().unknown_move(order, segment) else {
                continue;
            };
            let unknown = Unknown {
                order: order.clone(),
                segment: segment.clone(),
                provider: moved.provider.as_str().to_owned(),
            };
            // The view ends before `settle_on_answer` below takes its own (bloque-app/rutent#699).
            let tried = {
                let history = self.ports().history();
                let mut tried: Result<Option<crate::reversal::StatusAsked>, String> =
                    Err("the reversals weren't lent".to_owned());
                self.ports_mut()
                    .with_reversals(&mut |reversals, parts, moving| {
                        reversals.follow(order, &history);
                        tried = reversals
                            .ask_unknown_status(
                                parts,
                                moving,
                                At {
                                    order,
                                    part,
                                    segment,
                                },
                            )
                            .map_err(|why| format!("{why:?}"));
                    });
                tried
            };
            self.ports_mut().fed();
            match tried {
                Ok(None) => {}
                Ok(Some(status)) => {
                    // An answer that says the move settled settles it here, where it grades and the part isn't stuck
                    // (#634).
                    let (settled, graded) = status
                        .answer
                        .as_ref()
                        .and_then(|answer| self.settle_on_answer(&unknown, answer))
                        .unzip();
                    asked.push(StatusTried {
                        unknown,
                        asked: Ok(status.effect.clone()),
                        kept: status.answer.clone(),
                        status: Some(status),
                        settled,
                        graded,
                    });
                }
                Err(why) => asked.push(StatusTried {
                    unknown,
                    asked: Err(why),
                    kept: None,
                    status: None,
                    settled: None,
                    graded: None,
                }),
            }
        }
        asked
    }

    /// Whether something of `route` failed where its part may be recalculated from: a segment Core holds ended without
    /// settling, the part refused by its guard, or the state machine's next segment of the part failed or reversed.
    /// A part stuck, waiting for the customer or ended is the operator's or the customer's, never recalculated here.
    fn failed(&self, order: &Id, part: &Id, route: &Route) -> bool {
        let segments = self.ports().segments();
        if segments.stuck(order, part) || segments.waiting(order, part).is_some() {
            return false;
        }
        let Some(followed) = segments.order(order) else {
            return false;
        };
        let Some(stm_part) = followed
            .parts
            .iter()
            .find(|p| p.part_id.as_str() == part.as_str())
        else {
            return false;
        };
        if rutent_contracts::state_machine::rules::is_ended(stm_part.state)
            || matches!(
                stm_part.state,
                rutent_contracts::state_machine::OrderState::Stuck
                    | rutent_contracts::state_machine::OrderState::WaitingForCustomer
            )
        {
            return false;
        }
        segments.guard_refused(order, part)
            || route
                .segments
                .iter()
                .any(|s| segments.ended_unsettled(order, s))
            || stm_part
                .segments
                .iter()
                .find(|s| s.state != SegmentState::Settled)
                .is_some_and(|next| {
                    matches!(
                        next.state,
                        SegmentState::FailedReversalOwed | SegmentState::ReversalComplete
                    )
                })
    }

    /// Recalculates `part` of `order` from where its value is evidenced, at the user's cost, over Core's own rounds
    /// (`REQ-ORD-22`, `REQ-ORD-4`). A part whose failed segment owes its reversal isn't: its value is the reversal's
    /// until it completes (the review of `T-020-57`).
    fn recalculate(
        &mut self,
        order: &Id,
        started: &Started,
        part: &Id,
    ) -> Result<Recalculation, String> {
        // A segment that owes its reversal, not yet complete, holds the part's value in flight: the recalculation is
        // refused here, as the recalculations' own rule refuses it (`recalc::evidenced`), so neither alone carries it.
        let owed = self
            .ports()
            .segments()
            .order(order)
            .into_iter()
            .flat_map(|o| o.parts.iter())
            .filter(|p| p.part_id.as_str() == part.as_str())
            .flat_map(|p| p.segments.iter())
            .find(|s| {
                Id::new(s.segment_id.as_str()).is_some_and(|id| {
                    self.ports().reversals().owing(order, &id).is_some()
                        && self.ports().reversals().completed(order, &id).is_none()
                })
            })
            .map(|s| (s.segment_id.clone(), s.state));
        if let Some((segment, state)) = owed {
            return Ok(Recalculation::NotNow(
                crate::recalc::NotRecalculable::InFlight { segment, state },
            ));
        }
        let authorised = self
            .ports_mut()
            .in_force(order, &started.authorisation)
            .ok_or("policy holds the order's authorisation in force no more")?;
        let session = started.session.clone().ok_or("a user is present")?;
        let actors = self.ports().actors();
        let routed = rounds::Order {
            order: order.clone(),
            caller: actors.core.clone(),
            origin_reserve: started.origin.clone(),
            presence: Presence::User { session },
            inputs: started.inputs.clone(),
            needs: Vec::new(),
        };
        let history = self.ports().history();
        let inputs: Vec<RecordedInput> = history
            .iter()
            .filter_map(|(_, e)| match e {
                Entry::Verified(VerifiedEntry {
                    what: What::Input { input },
                    ..
                }) => Some(input.clone()),
                _ => None,
            })
            .collect();
        let previous = history
            .iter()
            .rev()
            .find(|(_, e)| {
                matches!(e, Entry::Verified(v)
                    if matches!(&v.what, What::DecisionRecord { order: o, .. } if o == order))
            })
            .map(|(receipt, _)| receipt.clone());
        let bounds = self.ports().bounds();
        let objective = started.record.request.objective;
        let follows = started.record.request.request_id.clone();
        let mut done = Err("the recalculations weren't lent".to_owned());
        self.ports_mut()
            .with_recalculations(&mut |recalculations, parts, prices| {
                recalculations.follow_recorded(order, &follows, &inputs);
                done = recalculations
                    .recalculate_chained::<RouteFinder>(
                        parts,
                        Ask {
                            order: &routed,
                            part,
                            authorisation: &authorised,
                            objective: &objective,
                            bounds: &bounds,
                            prices,
                            core: &actors.core,
                            operator: &actors.operator,
                        },
                        previous.clone(),
                    )
                    .map_err(|why| format!("{why:?}"));
            });
        self.ports_mut().fed();
        done
    }

    /// Declares `part` of `order` stuck for want of a route (`REQ-ORD-28`), its recalculation having left none, the value
    /// resting where the last segment that settled put it; Core's record of the order's ends then follows the log.
    fn no_route(
        &mut self,
        order: &Id,
        part: &Id,
        outcome: &Recalculation,
        last: &DecisionRecord,
    ) -> Result<Receipt, String> {
        let core = self.ports().actors().core;
        let mut recorded = Err("the stuck orders weren't lent".to_owned());
        self.ports_mut().with_stuck(&mut |stuck, parts, _, _| {
            recorded = stuck
                .no_route(
                    parts,
                    NoRouteLeft {
                        order,
                        part,
                        outcome,
                        last_record: last.record_id(),
                        core: &core,
                    },
                )
                .map(|recorded| recorded.receipt)
                .map_err(|why| format!("{why:?}"));
        });
        self.ports_mut().fed();
        if recorded.is_ok() {
            let history = self.ports().history();
            self.ports_mut().with_stuck(&mut |stuck, parts, _, _| {
                let _ = stuck.follow(
                    &*parts.segments,
                    history.iter().map(|(_, entry)| entry),
                    order,
                );
            });
        }
        recorded
    }

    /// Ends `order`, as Core, where its route guard refused it, nothing of it ever moved, and the wait is over by the log's
    /// time (`REQ-ORD-12`, `REQ-ORD-4`): no route is recalculated from where no value is evidenced (`REQ-ORD-2`, `INV-4`),
    /// so a part the guard keeps refusing is ended `no_route_right_now`, neither stuck nor raised. The reading is the
    /// contract's ([`rutent_contracts::core_internal::refused_and_unmoved_past_its_wait`]), the one place the wait is
    /// counted; policy rules over the same reading before the end is recorded. Nothing is asked before the wait is over.
    fn end_refused(&mut self, order: &Id) -> Result<(), String> {
        let history = self.ports().history();
        let Some(now) = self.ports().clock().now().timestamp() else {
            return Err("Core's clock reads no time a timestamp can hold".to_owned());
        };
        if !rutent_contracts::core_internal::refused_and_unmoved_past_its_wait(
            order, &now, &history,
        ) {
            return Ok(());
        }
        let core = self.ports().actors().core;
        let mut ended = Err("the reversals weren't lent".to_owned());
        self.ports_mut()
            .with_reversal_desk(&mut |reversals, parts, desk| {
                reversals.follow(order, &history);
                ended = reversals
                    .end(parts, &mut *desk.decisions, order, &core)
                    .map(|_| ())
                    .map_err(|why| format!("ending an order its guard refused: {why:?}"));
            });
        self.ports_mut().fed();
        ended
    }

    /// Declares `part` of `order` stuck where Core can't name the route it runs on now (#316's round-3 L7): its
    /// recalculated route's record isn't held, or its segments aren't that route's. It is never timed on another route;
    /// it is the operator's, on the last route the log names for it.
    pub(super) fn unnamed_route_stuck(
        &mut self,
        order: &Id,
        part: &Id,
    ) -> Result<crate::stuck::Watch, String> {
        let core = self.ports().actors().core;
        let last = self
            .ports()
            .segments()
            .routes_ran(order)
            .and_then(|(first, later)| {
                later
                    .iter()
                    .rev()
                    .find(|r| &r.part == part)
                    .map(|r| r.record.clone())
                    .or_else(|| Some(first.clone()))
            })
            .ok_or("Core follows no route of the order")?;
        let outcome = Recalculation::NoRouteLeft { recalculated: 0 };
        let mut recorded = Err("the stuck orders weren't lent".to_owned());
        self.ports_mut().with_stuck(&mut |stuck, parts, _, _| {
            recorded = stuck
                .no_route(
                    parts,
                    NoRouteLeft {
                        order,
                        part,
                        outcome: &outcome,
                        last_record: &last,
                        core: &core,
                    },
                )
                .map_err(|why| format!("{why:?}"));
        });
        if recorded.is_ok() {
            self.tell_overdue_of(order, &core);
        }
        self.ports_mut().fed();
        match recorded {
            Ok(_) => Err(format!(
                "the route the part runs on now isn't held: declared stuck on {}",
                last.as_str()
            )),
            Err(why) if why.contains("AlreadyStuck") => Ok(crate::stuck::Watch::AlreadyStuck),
            Err(why) => Err(format!(
                "the route the part runs on now isn't held, and it couldn't be declared stuck: {why}"
            )),
        }
    }

    /// Each hand-on done that the log holds no route of its linked order for yet, handed on and its start proven.
    fn hand_ons(&mut self) -> Vec<HandedOnRan> {
        let history = self.ports().history();
        let mut handed = Vec::new();
        for (receipt, entry) in &history {
            let Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ResolveStuck {
                                order,
                                resolution: Resolution::HandOn { linked_order, .. },
                                ..
                            },
                        decision,
                    },
                ..
            }) = entry
            else {
                continue;
            };
            let done = history.iter().any(|(_, e)| {
                matches!(e, Entry::Verified(v)
                    if matches!(&v.what, What::Result { effect } if effect == receipt)
                        && matches!(v.outcome, Outcome::Done {}))
            });
            let proven = history.iter().any(|(_, e)| {
                matches!(e, Entry::Verified(v)
                    if matches!(&v.what, What::HoldingWithdrawal { order: o, .. }
                        | What::ReserveStart { order: o, .. } if o == linked_order))
            });
            if !done || proven {
                continue;
            }
            // The mover who carried the resolution out, as policy's permit names it: the operator who states the
            // linked order's route.
            let Some(mover) = mover_of(&history, decision.receipt()) else {
                continue;
            };
            let done = self.hand_on(order, receipt, &mover, &history);
            handed.push(HandedOnRan {
                order: order.clone(),
                linked: linked_order.clone(),
                handed: done,
            });
        }
        handed
    }

    fn hand_on(
        &mut self,
        order: &Id,
        effect: &Receipt,
        by: &Actor,
        history: &[(Receipt, Entry)],
    ) -> Result<HandedOn, String> {
        let part = self
            .ports()
            .intake()
            .started(order)
            .and_then(Started::first)
            .ok_or("the order handed on started")?
            .part;
        // A hand-on by the reserve that holds the value, with no withdrawal (`ReserveStart`): from the mover's record
        // of it, or, for a Core that reopened, from the log alone.
        if let Some(reserved) = self.reserved_hand_on(effect, history) {
            return self.hand_on_reserved(order, &part, effect, by, history, reserved);
        }
        let in_memory = self.ports().mover().withdrawn(effect).map(|withdrawn| {
            (
                withdrawn.linked.clone(),
                withdrawn.route.clone(),
                withdrawn.start.clone(),
                withdrawn.statement.cloned(),
            )
        });
        let withdrawn = match in_memory {
            Some((linked, route, start, statement)) => Some((
                linked,
                route,
                start,
                statement.ok_or("the withdrawal's answer isn't the log's")?,
            )),
            // A Core that reopened holds no mover's record of the withdrawal: the log's is read (`T-020-46`).
            None => crate::hand_on::withdrawn_in_the_log(
                history,
                &mut |c| self.ports_mut().kept(c),
                effect,
            ),
        };
        let (linked, route, start, statement) =
            withdrawn.ok_or("no withdrawal is done for the hand-on")?;
        let core = self.ports().actors().core;
        let publisher = self
            .ports()
            .catalogue()
            .publishers()
            .publisher_of_node(&start.node)
            .and_then(Id::new);
        self.lent_hand_on(order, &part, &linked, &mut |hand_on, parts| {
            hand_on
                .hand_on(
                    parts,
                    Handing {
                        order,
                        part: &part,
                        linked: &linked,
                        decision_record: &route.decision_record,
                        plan: &route.plan,
                        acceptance: &route.acceptance,
                        basis: Basis::Resolution { effect },
                        recorded: history,
                        by,
                        core: &core,
                    },
                )
                .and_then(|handed| {
                    hand_on
                        .prove_start(
                            parts,
                            Start {
                                linked: &linked,
                                record: &start.record,
                                statement: &statement,
                                core: &core,
                                publisher: publisher.as_ref(),
                            },
                        )
                        .map(|_| handed)
                })
        })
    }

    /// Runs `run` over the hand-on the deployment lends: the hand-on's text for the round, and, where its own guard
    /// refused the linked order for its ends (which the customer's later destination can trip after the move), the
    /// reason named for the host's journal through the mover, once per refusal. The wallet's path and the reserve's
    /// both end here.
    fn lent_hand_on(
        &mut self,
        order: &Id,
        part: &Id,
        linked: &Id,
        run: &mut dyn FnMut(
            &mut crate::hand_on::HandOn,
            &mut crate::hand_on::Parts<'_>,
        ) -> Result<HandedOn, crate::hand_on::HandOnError>,
    ) -> Result<HandedOn, String> {
        let mut done = Err("the hand-ons weren't lent".to_owned());
        let mut late = None;
        self.ports_mut().with_hand_on(&mut |hand_on, parts| {
            done = run(hand_on, parts).map_err(|why| {
                late = ends_that_differ(&why).or(late);
                format!("{why:?}")
            });
        });
        self.ports_mut().fed();
        if let Some(reason) = late {
            self.ports()
                .mover()
                .refuse_hand_on(order, part, linked, reason);
        }
        done
    }
}

/// What a start by the reserve's own record rests on, as the mover kept it or the log rebuilds it.
struct ReservedHandOn {
    linked: Id,
    route: crate::stuck::AcceptedRoute,
    reserve: Id,
    node: Id,
    into: Receipt,
    record: Receipt,
    publisher: Id,
    account: Option<String>,
}

impl Jobs<'_> {
    /// The reserve hand-on `effect` carried out, if it was one and is done.
    fn reserved_hand_on(
        &mut self,
        effect: &Receipt,
        history: &[(Receipt, Entry)],
    ) -> Option<ReservedHandOn> {
        if let Some(r) = self.ports().mover().reserved(effect) {
            return Some(ReservedHandOn {
                linked: r.linked.clone(),
                route: r.route.clone(),
                reserve: r.reserve.clone(),
                node: r.node.clone(),
                into: r.into.clone(),
                record: r.record.clone(),
                publisher: r.publisher.clone(),
                account: r.account.map(str::to_owned),
            });
        }
        // A Core that reopened holds no mover's record: the log's, where it holds no withdrawal for the hand-on.
        if self.ports().mover().withdrawn(effect).is_some() {
            return None;
        }
        let operator = self.ports().actors().operator.acts;
        let rebuilt = crate::hand_on::reserve_started_in_the_log(
            history,
            &operator,
            &mut |c| self.ports_mut().kept(c),
            effect,
        )?;
        // The checks the catalogue makes: a public node's start rests on a holder whose publisher is the reserve's; a
        // private node's, on a node the reserve's own publisher declares for it. Nothing else is rebuilt.
        let catalogue = self.ports().catalogue();
        let consistent = match (&rebuilt.account, &rebuilt.held) {
            (
                Some(_),
                Some(rutent_contracts::core_internal::HeldAt {
                    holder: rutent_contracts::core_internal::Holder::Reserve { publisher, .. },
                    ..
                }),
            ) => {
                catalogue
                    .publishers()
                    .publisher_of_provider(rebuilt.reserve.as_str())
                    == Some(publisher.as_str())
            }
            (Some(_), _) => false,
            (None, _) => {
                crate::stuck::private_to(catalogue, rebuilt.reserve.as_str(), rebuilt.node.as_str())
            }
        };
        if !consistent {
            return None;
        }
        let route = crate::hand_on::accepted_in_the_log(
            history,
            &mut |c| self.ports_mut().kept(c),
            &rebuilt.linked,
        )?;
        Some(ReservedHandOn {
            linked: rebuilt.linked,
            route,
            reserve: rebuilt.reserve,
            node: rebuilt.node,
            into: rebuilt.into,
            record: rebuilt.record,
            publisher: rebuilt.publisher,
            account: rebuilt.account,
        })
    }

    /// Hands the part on to its linked order and proves the start by the reserve's own record.
    fn hand_on_reserved(
        &mut self,
        order: &Id,
        part: &Id,
        effect: &Receipt,
        by: &Actor,
        history: &[(Receipt, Entry)],
        reserved: ReservedHandOn,
    ) -> Result<HandedOn, String> {
        let core = self.ports().actors().core;
        let linked = reserved.linked.clone();
        self.lent_hand_on(order, part, &linked, &mut |hand_on, parts| {
            hand_on.hold_reserve(&reserved.linked);
            hand_on
                .hand_on(
                    parts,
                    Handing {
                        order,
                        part,
                        linked: &reserved.linked,
                        decision_record: &reserved.route.decision_record,
                        plan: &reserved.route.plan,
                        acceptance: &reserved.route.acceptance,
                        basis: Basis::Resolution { effect },
                        recorded: history,
                        by,
                        core: &core,
                    },
                )
                .and_then(|handed| {
                    hand_on
                        .prove_reserve_start(
                            parts,
                            crate::hand_on::ReserveStartProof {
                                linked: &reserved.linked,
                                from: order,
                                part,
                                reserve: &reserved.reserve,
                                node: &reserved.node,
                                into: &reserved.into,
                                effect,
                                record: &reserved.record,
                                publisher: &reserved.publisher,
                                account: reserved.account.as_deref(),
                                core: &core,
                            },
                        )
                        .map(|_| handed)
                })
        })
    }
}

/// The actor whose request policy permitted at `decision`: a move's mover, as its decided request names it (a stuck
/// order's move step, or any decided action's caller).
fn mover_of(history: &[(Receipt, Entry)], decision: &Receipt) -> Option<Actor> {
    history.iter().find_map(|(receipt, entry)| match entry {
        Entry::Verified(VerifiedEntry {
            what: What::StuckMove { request, .. },
            ..
        }) if receipt == decision => Some(request.mover.clone()),
        Entry::Verified(VerifiedEntry {
            what: What::Decide { request, .. },
            ..
        }) if receipt == decision => Some(request.caller.clone()),
        _ => None,
    })
}

/// The ends that differ, where `why` is the hand-on's own refusal of a linked order whose ends are not the stuck order's:
/// what the journal names for it, which the hand-on's text in `HandedOnRan::handed` doesn't carry.
fn ends_that_differ(why: &crate::hand_on::HandOnError) -> Option<crate::hand_on::EndsDiffer> {
    match why {
        crate::hand_on::HandOnError::EndsDiffer(reason) => Some(*reason),
        _ => None,
    }
}

/// `inputs`, the customer's, with the destination's account as the deposit's: the held one, over any input of that name
/// (`beneficiary.address`). Every other input goes on as it was kept.
fn held_destination(
    mut inputs: std::collections::BTreeMap<String, String>,
    account: &Id,
) -> std::collections::BTreeMap<String, String> {
    inputs.insert(DESTINATION_INPUT.to_owned(), account.as_str().to_owned());
    inputs
}

/// What a resolution of the destination comes to, against the owner accepted (`REQ-ORD-24`): the confirmation, how the check
/// records it, and the owner. An owner other than the one accepted is another owner. Where none was accepted that is held,
/// the order waits: a filed or linked order whose acceptance gives no beneficiary is never taken for confirmed.
fn confirmed_as(
    resolution: crate::intake::Resolution,
    accepted: Option<&Id>,
) -> (
    DestinationConfirmation,
    rutent_contracts::core_internal::DestinationOutcome,
    Option<Id>,
) {
    use crate::intake::Resolution;
    use rutent_contracts::core_internal::DestinationOutcome;
    match resolution {
        Resolution::Owner(now) => match accepted {
            Some(owner) if owner != &now => (
                DestinationConfirmation::OwnerChanged,
                DestinationOutcome::OwnerChanged,
                None,
            ),
            Some(_) => (
                DestinationConfirmation::Same,
                DestinationOutcome::Resolved,
                Some(now),
            ),
            // No owner was accepted that is held: nothing to compare with, so the order waits. (An order intake holds a
            // request of whose owner isn't in memory, after a restart, never gets here: it is compared with the log's
            // commitment.)
            None => (
                DestinationConfirmation::NotYet,
                DestinationOutcome::NotYet,
                None,
            ),
        },
        Resolution::NotYet => (
            DestinationConfirmation::NotYet,
            DestinationOutcome::NotYet,
            None,
        ),
        Resolution::Refused => (
            DestinationConfirmation::Refused,
            DestinationOutcome::Refused,
            None,
        ),
    }
}

/// The 32 bytes of a mac written as 64 lowercase hexadecimal digits; `None` for any other text.
fn mac_bytes(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut bytes = [0_u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

/// Whether two macs are the same, taking as long for any pair (no early exit on the first byte that differs).
fn same_bytes(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// What a fresh owner's commitment comes to against the one the acceptance recorded, for a Core that reopened and holds no
/// owner in memory (`REQ-ORD-24`): the same mac is the owner accepted; another mac, or no commitment in the log, is another
/// owner, which the customer confirms; a key that can't be read now, or isn't the one the commitment was made under
/// (its name and version are recorded), can't say, so the order waits as one not resolved yet and is asked again.
fn compared_with_commitment(
    now: &Id,
    fresh: Option<&rutent_contracts::core_internal::OwnerCommitment>,
    logged: Option<&rutent_contracts::core_internal::OwnerCommitment>,
) -> (
    DestinationConfirmation,
    rutent_contracts::core_internal::DestinationOutcome,
    Option<Id>,
) {
    use rutent_contracts::core_internal::DestinationOutcome;
    let not_yet = (
        DestinationConfirmation::NotYet,
        DestinationOutcome::NotYet,
        None,
    );
    let Some(fresh) = fresh else {
        return not_yet;
    };
    let Some(logged) = logged else {
        return (
            DestinationConfirmation::OwnerChanged,
            DestinationOutcome::OwnerChanged,
            None,
        );
    };
    if logged.key_id != fresh.key_id || logged.version != fresh.version {
        return not_yet;
    }
    // Both macs are decoded to their 32 bytes and compared without stopping at the first difference. A fresh one that
    // doesn't decode can't say; a logged one that doesn't is no commitment to the owner accepted, so another owner's.
    let Some(fresh_mac) = mac_bytes(&fresh.mac) else {
        return not_yet;
    };
    let Some(logged_mac) = mac_bytes(&logged.mac) else {
        return (
            DestinationConfirmation::OwnerChanged,
            DestinationOutcome::OwnerChanged,
            None,
        );
    };
    if same_bytes(&logged_mac, &fresh_mac) {
        (
            DestinationConfirmation::Same,
            DestinationOutcome::Resolved,
            Some(now.clone()),
        )
    } else {
        (
            DestinationConfirmation::OwnerChanged,
            DestinationOutcome::OwnerChanged,
            None,
        )
    }
}

/// What an order's destination is confirmed against right before its last segment moves value (`REQ-ORD-24`): the
/// destination and the owner accepted. Intake holds both for an order it opened. An order it holds none of (one opened on
/// an automatic deposit, `REQ-ORD-13`, or a linked order, `REQ-ORD-43`) is confirmed against the destination its
/// authorisation names, and the owner its acceptance's beneficiary is. `None` where Core can't find a destination: the
/// order then waits, and is never taken for confirmed.
fn confirmation_target(
    held: Option<(rutent_contracts::core_internal::Destination, Option<Id>)>,
    authorised: Option<&rutent_contracts::core_internal::Authorisation>,
    beneficiary: Option<&Id>,
) -> Option<(rutent_contracts::core_internal::Destination, Option<Id>)> {
    if held.is_some() {
        return held;
    }
    let destination = authorised?.destination.clone();
    Some((destination, beneficiary.cloned()))
}

#[cfg(test)]
mod held_destination_view {
    use super::*;

    /// The guard inside the hand-on refuses with a typed reason, and the schedule names that reason for the journal: any
    /// other refusal of the hand-on names none.
    // verifies: REQ-ORD-43, INV-10
    #[test]
    fn the_hand_ons_own_refusal_for_its_ends_names_its_reason() {
        use crate::hand_on::{EndsDiffer, HandOnError};
        assert_eq!(
            ends_that_differ(&HandOnError::EndsDiffer(EndsDiffer::Parts)),
            Some(EndsDiffer::Parts)
        );
        assert_eq!(ends_that_differ(&HandOnError::NotTheOperator), None);
    }

    /// A fresh owner's commitment against the acceptance's: the same mac is the owner accepted, another mac or none in the
    /// log is another owner, and a key that can't be read, or isn't the one the commitment was made under, can't say.
    // verifies: REQ-ORD-24
    #[test]
    fn a_fresh_commitment_is_compared_with_the_acceptances() {
        use rutent_contracts::core_internal::{Count, DestinationOutcome, OwnerCommitment};
        let now = Id::new("ann").unwrap();
        let made = |key: &str, version: u64, mac: &str| OwnerCommitment {
            key_id: Id::new(key).unwrap(),
            version: Count::new(version).unwrap(),
            mac: mac.repeat(64),
        };
        let logged = made("k", 1, "a");
        let same = compared_with_commitment(&now, Some(&made("k", 1, "a")), Some(&logged));
        assert_eq!(same.0, DestinationConfirmation::Same);
        assert_eq!(same.2, Some(now.clone()));
        let other = compared_with_commitment(&now, Some(&made("k", 1, "b")), Some(&logged));
        assert_eq!(other.0, DestinationConfirmation::OwnerChanged);
        assert_eq!(other.1, DestinationOutcome::OwnerChanged);
        let none = compared_with_commitment(&now, Some(&made("k", 1, "a")), None);
        assert_eq!(none.0, DestinationConfirmation::OwnerChanged);
        let unreadable = compared_with_commitment(&now, None, Some(&logged));
        assert_eq!(unreadable.0, DestinationConfirmation::NotYet);
        // A logged mac that isn't 64 hexadecimal digits is no commitment to the owner accepted: another owner's.
        let mut garbled = logged.clone();
        garbled.mac = "zz".repeat(32);
        let malformed = compared_with_commitment(&now, Some(&made("k", 1, "a")), Some(&garbled));
        assert_eq!(malformed.0, DestinationConfirmation::OwnerChanged);
        for rotated in [made("k", 2, "a"), made("other", 1, "a")] {
            let cannot = compared_with_commitment(&now, Some(&rotated), Some(&logged));
            assert_eq!(cannot.0, DestinationConfirmation::NotYet, "{rotated:?}");
        }
    }

    /// A resolution is confirmed against the owner accepted: the same goes on, another is another owner. Where none was
    /// accepted that is held, the order waits: a filed or linked order whose acceptance gives no beneficiary is never taken
    /// for confirmed.
    // verifies: REQ-ORD-24
    #[test]
    fn a_resolution_is_confirmed_against_the_owner_accepted_and_none_accepted_waits() {
        use crate::intake::Resolution;
        use rutent_contracts::core_internal::DestinationOutcome;
        let (ann, bob) = (Id::new("ann").unwrap(), Id::new("bob").unwrap());
        let owner = |o: &Id| Resolution::Owner(o.clone());
        let same = confirmed_as(owner(&ann), Some(&ann));
        assert_eq!(same.0, DestinationConfirmation::Same);
        assert_eq!(same.2, Some(ann.clone()));
        let other = confirmed_as(owner(&bob), Some(&ann));
        assert_eq!(other.0, DestinationConfirmation::OwnerChanged);
        assert_eq!(other.1, DestinationOutcome::OwnerChanged);
        for who in [&ann, &bob] {
            let none = confirmed_as(owner(who), None);
            assert_eq!(none.0, DestinationConfirmation::NotYet, "{who:?}");
            assert_eq!(none.1, DestinationOutcome::NotYet);
            assert_eq!(none.2, None);
        }
    }

    /// An order intake holds a request of is confirmed against what intake holds; one it holds none of, against its
    /// authorisation's destination and the beneficiary of its acceptance; one whose destination can't be found, against
    /// nothing.
    // verifies: REQ-ORD-24, REQ-ORD-13, REQ-ORD-43
    #[test]
    fn the_destination_confirmed_is_found_for_every_kind_of_order() {
        let authorised: rutent_contracts::core_internal::Authorisation =
            serde_json::from_str(include_str!(
                "../../../../contracts/core-internal/fixtures/valid/authorisation-of-one-order-given-by-an-agent.json"
            ))
            .expect("an authorisation");
        let theirs = Id::new("party-1").unwrap();
        let held = (
            authorised.destination.clone(),
            Some(Id::new("owner-held").unwrap()),
        );
        // Intake's own wins.
        assert_eq!(
            confirmation_target(Some(held.clone()), Some(&authorised), Some(&theirs)),
            Some(held)
        );
        // A filed or a linked order: its authorisation's destination, its beneficiary the owner.
        assert_eq!(
            confirmation_target(None, Some(&authorised), Some(&theirs)),
            Some((authorised.destination.clone(), Some(theirs.clone())))
        );
        // No destination to be found, whatever else is known: nothing to confirm against.
        assert_eq!(confirmation_target(None, None, Some(&theirs)), None);
    }

    /// The deposit's account is the held destination's, whatever the kept statement named at `beneficiary.address`; the
    /// other inputs the customer stated are carried on unchanged (they are the provider's to read, not Core's to hold).
    // verifies: REQ-ORD-43, INV-10
    #[test]
    fn the_linked_orders_deposit_account_is_the_held_destinations_over_any_kept_input() {
        let kept = std::collections::BTreeMap::from([
            (DESTINATION_INPUT.to_owned(), "0xelsewhere".to_owned()),
            ("beneficiary.name".to_owned(), "Ann".to_owned()),
        ]);
        let held = held_destination(kept, &Id::new("acct-held").unwrap());
        assert_eq!(held[DESTINATION_INPUT], "acct-held");
        assert_eq!(held["beneficiary.name"], "Ann");
        assert_eq!(held.len(), 2);
    }
}

#[cfg(test)]
mod closure_view {
    use super::*;

    fn receipt() -> Receipt {
        serde_json::from_value(serde_json::json!({
            "log": "log-1", "index": 20,
            "entry": { "algorithm": "sha-256", "value": "97fd04849b6430d87c903cfa41845a272e796c4ac0582e12a965a235ac6bb578" },
        }))
        .unwrap()
    }

    fn ran(owed: Result<Owing, ReversalError>) -> ReversalRan {
        ReversalRan {
            segment: Id::new("p1-s2").unwrap(),
            owed,
            asked: None,
            carried_on: None,
            confirmed: None,
        }
    }

    /// The desk's read of a tick shows a reversal whose part was closed by its resolution, and names the entry that
    /// closed it; one that wasn't closed shows nothing of the kind.
    // verifies: REQ-ORD-3
    #[test]
    fn the_desk_read_names_the_entry_that_closed_a_reversal() {
        let closed = ran(Err(ReversalError::ClosedByResolution {
            order: Id::new("ord-1").unwrap(),
            part: Id::new("p1").unwrap(),
            entry: receipt(),
        }));
        assert_eq!(closed.closed_by_resolution(), Some(&receipt()));
        assert_eq!(
            closed.closure().as_deref(),
            Some("closed by resolution, unpaid: entry 20 of log-1")
        );
        let open = ran(Err(ReversalError::NotOwed));
        assert_eq!((open.closed_by_resolution(), open.closure()), (None, None));
    }
}
