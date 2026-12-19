//! A linked order's acceptance, Core's own (`T-020-61`, item 10; the review of #355, H2; `REQ-ORD-43`, `REQ-ORD-34`,
//! `REQ-ORD-32`, `REQ-ORD-10`).
//!
//! A linked order starts at an inner node, where an earlier order's value rests, which no request through intake does:
//! intake routes from where a customer's money is, withdraws from the origin reserve and asks its yes. The customer's
//! acceptance of a linked order is the customer's own, given in its session, on a quote shown for it, and it rests on
//! the yes of the provider that starts its route. [`accept_linked`] does it over the deployment's [`Ports`]:
//!
//! - **Routed** from the node with the rounds Core runs for every order, so the router's record is in the log, signed
//!   with the operator's key, the route a continuation of the original order's (`follows`), which asks no reserve's yes.
//! - **Planned**: one part, each segment under its part's identifier and place (`hand_on::linked_segment_id`), so a Core
//!   that reopens derives the plan again from the log.
//! - **The customer's inputs logged**: the operator's statement of them, kept in the evidence store, its commitment in
//!   the log (`ORDER_INPUTS_SHAPE`, as intake keeps an order's, `REQ-AUD-6`). Core's run reads them back when it starts
//!   the linked order, so a route whose tuples need more than the destination's account runs with them.
//! - **Shown and accepted**: the quote's `shown` entry, and the customer's `acceptance` on the starting provider's yes,
//!   its answer to the dry run the rounds asked it.
//! - **Authorised under the customer's own floor**, asked first: policy is asked for the authorisation the acceptance
//!   will name, given by the customer, with the floor the customer set, to the original order's destination and to
//!   asset, before Core routes, keeps, shows or accepts anything. Where policy permits none, Core records nothing of
//!   the order, so no acceptance stands for a reopened Core to rebuild a linked route from (the review of #641, M1).
//!
//! - **Kept**: the route it was accepted on goes into Core's own register of linked routes ([`Ports::with_linked`]),
//!   which the mover holds a hand-on's route to; the deployment writes nothing there (`T-020-68`).
//!
//! It starts nothing: the order's `route_chosen` is the hand-on's, recorded by Core's run once the value is handed on.
//!
//! **The customer's call** ([`accept_linked_call`], #635) is how the transport reaches it: the caller the transport
//! authenticated must be the original order's requester, in an open session of the requester's; the order must have
//! exactly one part Core declared stuck with its value resting at the named holder's account; the linked route's
//! amount is that value, from Core's records, and its floor the customer's, required; and each stuck part is handed on
//! to one linked order at most, which the log holds, so a reopened Core refuses a second as the running one does.

use std::collections::BTreeMap;

use rutent_contracts::core_internal::{
    AcceptanceBasis, Actor, Attribution, Authorisation, Entry, ORDER_INPUTS_SHAPE, OrderInputs,
    OrderRefusalClass, PartYes, Parties, Receipt, Role, ShownAs, What,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::NodeRef;
use rutent_contracts::router_api::{Endpoint, Id, Objective, PositiveAmount, Request};
use rutent_contracts::state_machine::{self as stm, PartPlan, SegmentPlan};
use rutent_router::RouteFinder;

use super::record;
use crate::rounds::{self, History, Offer, Presence, Routing};
use crate::schedule::Ports;
use crate::stuck::AcceptedRoute;

/// A linked order the customer accepts: the value of `from`, resting at the node its route starts at, in the account
/// of `holder`, handed on to the route from the node.
#[derive(Debug, Clone)]
pub struct LinkedOrder {
    /// The order whose value is handed on.
    pub from: Id,
    /// The provider of the holding account at the node, where the order's value rests.
    pub holder: Id,
    /// The customer, the original order's requester, who accepts.
    pub customer: Actor,
    /// The customer's open session.
    pub session: Id,
    /// The route from the node, as the customer asks it.
    pub route: Request,
    /// The inputs the route's tuples need, the customer's.
    pub inputs: BTreeMap<String, String>,
    /// The least the customer will take at the destination, in the to asset's unit, if it sets one.
    pub floor: Option<PositiveAmount>,
}

/// What accepting a linked order recorded.
#[derive(Debug, Clone)]
pub struct AcceptedLinked {
    /// The linked order.
    pub order: Id,
    /// The customer's acceptance of it.
    pub acceptance: Id,
    /// The authorisation the acceptance names, as policy permitted it.
    pub authorisation: Id,
    /// The quote's shown entry.
    pub shown: Receipt,
    /// The digest of the quote shown, which the acceptance names.
    pub quote: Digest,
    /// The starting reserve's stated yes.
    pub yes: Receipt,
    /// The acceptance's entry.
    pub entry: Receipt,
    /// The commitment the customer's inputs are kept under, where it gave any.
    pub inputs: Option<Digest>,
    /// The route it was accepted on, as the mover holds a hand-on to it.
    pub route: AcceptedRoute,
}

/// Why a linked order wasn't accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkedError {
    /// The order handed on isn't one Core started.
    NotStarted,
    /// The rounds offered no route from the node.
    NoRoute(String),
    /// The route isn't one part starting at an inner node.
    NotLinked,
    /// The starting provider's yes isn't in the log.
    NoYes,
    /// The log holds no acceptance of the order handed on, to take its parties from.
    NoParties,
    /// Policy didn't permit the authorisation the acceptance names.
    NotAuthorised,
    /// Something couldn't be drawn, signed, kept or appended.
    Unrecorded(&'static str),
}

/// The customer `linked.customer` accepts a linked order (see the module's docs).
///
/// # Errors
///
/// As [`LinkedError`] says.
pub fn accept_linked(
    ports: &mut dyn Ports,
    linked: &LinkedOrder,
) -> Result<AcceptedLinked, LinkedError> {
    // Core keeps the accepted route in its own register, so a deployment that lends none accepts nothing: asked before
    // anything is routed, shown or appended (the review of #359).
    let mut lent = false;
    ports.with_linked(&mut |_| lent = true);
    if !lent {
        return Err(LinkedError::Unrecorded("the register of linked routes"));
    }
    let started = ports
        .intake()
        .started(&linked.from)
        .cloned()
        .ok_or(LinkedError::NotStarted)?;
    let actors = ports.actors();
    let bounds = ports.bounds();
    // The view ends with this block: the calls below take their own (bloque-app/rutent#699).
    let parties = {
        let history = ports.history();
        parties_of(&history, &linked.from)
    }
    .ok_or(LinkedError::NoParties)?;
    // The linked order's identifiers, drawn before anything is asked or recorded, so policy is asked for the
    // authorisation the acceptance will name before Core records anything of the order (the review of #641, M1).
    let mut drawn = None;
    ports.with_recalculations(&mut |_, parts, _| {
        drawn = super::draw_order(&mut *parts.fresh);
    });
    let order = drawn.ok_or(LinkedError::Unrecorded("a fresh order identifier"))?;
    let acceptance = ports.fresh();
    let authorisation = ports.fresh();
    let clock_now = record::now(ports.clock()).map_err(|_| LinkedError::Unrecorded("a time"))?;
    // The authorisation the acceptance names, given by the customer under its own floor, to the original order's end:
    // asked first. Where policy permits none, nothing of Core's is recorded (no route, inputs, quote or acceptance),
    // so the log holds no acceptance a reopened Core would rebuild a linked route from, and a later call for the part
    // is asked again rather than told of a linked order that never starts. Policy records its own decision, as it
    // records every one.
    let asked = Authorisation {
        authorisation: authorisation.clone(),
        order: order.clone(),
        origin_reserve: linked.holder.clone(),
        origin_account: None,
        destination: started.route.destination.clone(),
        to_asset: started.route.to_asset.clone(),
        floor: linked.floor.clone(),
        parts: None,
        given_by: linked.customer.clone(),
        at: clock_now,
    };
    // Policy reads a customer's authorisation against the order's requester, from the order's record: the log holds
    // none of the linked order yet, so its record is handed over first, as a filing hands over an order it opened,
    // and withdrawn as soon as policy answered. Once the acceptance is in the log, the log is the record.
    let record = super::OrderRecord {
        order: order.clone(),
        request: Id::new(linked.route.request_id.as_str())
            .ok_or(LinkedError::Unrecorded("a request identifier"))?,
        parties: parties.clone(),
        origin_reserve: linked.holder.clone(),
    };
    let mut permitted = false;
    ports.with_authorisations(&mut |authorisations, filed| {
        filed.opened(&record);
        permitted = authorisations
            .authorise(&asked)
            .ok()
            .is_some_and(|decision| decision.permit().is_some());
        filed.withdrawn(&record.order);
    });
    ports.fed();
    if !permitted {
        return Err(LinkedError::NotAuthorised);
    }
    // The route continues the original order's, from where its value rests: a recalculation's request, which the rounds
    // ask no reserve's yes for, as the value is already in a holding account's book.
    let mut route = linked.route.clone();
    route.follows = Some(started.record.request.request_id.clone());
    let mut done: Result<Planned, LinkedError> =
        Err(LinkedError::Unrecorded("the rounds weren't lent"));
    ports.with_recalculations(&mut |_, parts, prices| {
        done = (|| {
            let order = order.clone();
            let routing_order = rounds::Order {
                order: order.clone(),
                caller: linked.customer.clone(),
                origin_reserve: linked.holder.clone(),
                presence: Presence::User {
                    session: linked.session.clone(),
                },
                inputs: linked.inputs.clone(),
                needs: Vec::new(),
            };
            let mut round = rounds::Parts {
                catalogue: &mut *parts.catalogue,
                clock: parts.clock,
                exposures: &*parts.exposures,
                releases: parts.releases,
                log: &mut *parts.log,
                evidence: &mut *parts.evidence,
                charges: &mut *parts.charges,
                persons: &mut *parts.persons,
                providers: &mut *parts.providers,
                operator_key: &mut *parts.operator_key,
                fresh: &mut *parts.fresh,
                issued: &mut *parts.issued,
            };
            let routed = rounds::route::<RouteFinder>(
                &mut round,
                Routing {
                    request: &route,
                    bounds: &bounds,
                    prices,
                    order: &routing_order,
                    core: &actors.core,
                    operator: &actors.operator,
                },
                &mut History::new(),
            )
            .map_err(|why| LinkedError::NoRoute(format!("{why:?}")))?;
            let Offer::Offered { candidate, .. } = &routed.offer else {
                return Err(LinkedError::NoRoute("no route offered".to_owned()));
            };
            let chosen = routed
                .choices
                .last()
                .ok_or(LinkedError::NoRoute("no choice".to_owned()))?;
            let candidate = chosen
                .record
                .candidates()
                .iter()
                .find(|c| &c.candidate_id == candidate)
                .cloned()
                .ok_or(LinkedError::NoRoute(
                    "the offer names no candidate".to_owned(),
                ))?;
            let [only] = candidate.parts.as_slice() else {
                return Err(LinkedError::NotLinked);
            };
            let first = only.operations.first();
            let NodeRef::Inner(_) = &first.from.node else {
                return Err(LinkedError::NotLinked);
            };
            let part_id = stm::Id::new(parts.fresh.id().as_str())
                .ok_or(LinkedError::Unrecorded("a part identifier"))?;
            let mut segments = Vec::new();
            for (place, operation) in only.operations.iter().enumerate() {
                segments.push(SegmentPlan {
                    segment_id: crate::hand_on::linked_segment_id(&part_id, place)
                        .ok_or(LinkedError::Unrecorded("a segment identifier"))?,
                    provider: stm::Id::new(operation.provider.as_str())
                        .ok_or(LinkedError::Unrecorded("a provider identifier"))?,
                    kind: operation.kind,
                    from: operation.from.clone(),
                    to: operation.to.clone(),
                });
            }
            let asked = routed
                .sent
                .iter()
                .find(|s| {
                    s.provider == first.provider
                        && s.tuple.from == first.from
                        && s.tuple.to == first.to
                })
                .and_then(|s| s.transaction.clone())
                .ok_or(LinkedError::NoYes)?;
            // The customer's inputs, the operator's statement of them, kept: the log holds the commitment alone.
            let inputs = if linked.inputs.is_empty() {
                None
            } else {
                let made_at =
                    record::now(parts.clock).map_err(|_| LinkedError::Unrecorded("a time"))?;
                let bytes = rounds::sign_statement(
                    &mut *parts.operator_key,
                    &bounds,
                    ORDER_INPUTS_SHAPE,
                    &actors.operator.acts,
                    &made_at,
                    OrderInputs {
                        order: order.clone(),
                        inputs: linked.inputs.clone(),
                        needs: Vec::new(),
                    },
                )
                .map_err(|_| LinkedError::Unrecorded("the inputs signed"))?;
                let stated = crate::segments::stated_entry(
                    &mut *parts.evidence,
                    &made_at,
                    &bytes,
                    actors.operator.clone(),
                    &actors.operator,
                    None,
                )
                .map_err(|_| LinkedError::Unrecorded("the inputs kept"))?;
                let Entry::Stated(entry) = &stated else {
                    return Err(LinkedError::Unrecorded("the inputs stated"));
                };
                let commitment = entry.commitment.clone();
                record::append_entry(&mut *parts.log, &stated)
                    .map_err(|_| LinkedError::Unrecorded("the inputs appended"))?;
                Some(commitment)
            };
            Ok(Planned {
                order,
                record: chosen.record.record_id().clone(),
                starting: first.provider.clone(),
                asked,
                part: part_id.clone(),
                plan: vec![PartPlan { part_id, segments }],
                inputs,
            })
        })();
    });
    ports.fed();
    let planned = done?;
    let history = ports.history();
    // The starting reserve's yes: its answer to the dry run Core asked it, a verified statement about the linked order
    // under the transaction Core asked it under.
    let yes = history
        .iter()
        .find_map(|(receipt, entry)| match entry {
            Entry::Stated(s)
                if matches!(&s.attribution, Attribution::Verified { who } if who.acts == planned.starting)
                    && s.about.as_ref().is_some_and(|a| {
                        a.order.as_ref() == Some(&planned.order)
                            && a.transaction.as_ref() == Some(&planned.asked)
                    }) =>
            {
                Some(receipt.clone())
            }
            _ => None,
        })
        .ok_or(LinkedError::NoYes)?;
    let shown = shown_digest(&planned.order, &linked.route)
        .ok_or(LinkedError::Unrecorded("the quote's digest"))?;
    let mut appended: Result<(Receipt, Receipt), LinkedError> =
        Err(LinkedError::Unrecorded("the intake weren't lent"));
    ports.with_recalculations(&mut |_, parts, _| {
        appended = (|| {
            let shown_entry = record::append(
                &mut *parts.log,
                parts.clock,
                &actors.core,
                What::Shown {
                    order: planned.order.clone(),
                    shown: shown.clone(),
                    shown_as: ShownAs::Quote,
                    awaiting: None,
                },
            )
            .map_err(|_| LinkedError::Unrecorded("the shown entry"))?;
            let entry = record::append(
                &mut *parts.log,
                parts.clock,
                &linked.customer,
                What::Acceptance {
                    acceptance: acceptance.clone(),
                    order: planned.order.clone(),
                    request: Id::new(linked.route.request_id.as_str())
                        .ok_or(LinkedError::Unrecorded("a request identifier"))?,
                    quote: shown.clone(),
                    authorisation: authorisation.clone(),
                    basis: AcceptanceBasis::Given,
                    parties: parties.clone(),
                    origin_reserve: planned.starting.clone(),
                    yeses: vec![PartYes {
                        part: Id::new(planned.part.as_str())
                            .ok_or(LinkedError::Unrecorded("a part identifier"))?,
                        origin_reserve: planned.starting.clone(),
                        reserve_yes: yes.clone(),
                    }],
                    session: Some(linked.session.clone()),
                    held: None,
                },
            )
            .map_err(|_| LinkedError::Unrecorded("the acceptance"))?;
            Ok((shown_entry, entry))
        })();
    });
    ports.fed();
    let (shown_entry, entry) = appended?;
    // Core keeps the route the order was accepted on in its own register of linked routes, which the mover holds a
    // hand-on's route to (`T-020-68`, the check of `T-020-60`'s Low-Medium 2): no deployment writes it there. That the
    // register is lent was asked first; were it withdrawn since, the acceptance stands in the log and a reopened Core
    // rebuilds the route from it (`Linked::reopened`).
    let route = AcceptedRoute {
        order: planned.order.clone(),
        decision_record: planned.record,
        acceptance: acceptance.clone(),
        plan: planned.plan,
    };
    let mut kept = false;
    ports.with_linked(&mut |linked| {
        linked.keep_route(route.clone());
        kept = true;
    });
    if !kept {
        return Err(LinkedError::Unrecorded("the register of linked routes"));
    }
    Ok(AcceptedLinked {
        order: planned.order,
        acceptance,
        authorisation,
        shown: shown_entry,
        quote: shown,
        yes,
        entry,
        inputs: planned.inputs,
        route,
    })
}

/// The customer's `accept_linked` call, as the transport hands it to Core (#635): the stuck order whose value is handed
/// on, the holding account it rests at, the customer's session, where the linked route starts and ends and what it
/// optimises for, the customer's inputs and its floor. It names neither the caller, whom the transport authenticated,
/// nor an amount: the amount is the value resting at the holder for the part, from Core's own records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedCall {
    /// The original order, whose stuck part's value is handed on.
    pub from: Id,
    /// The provider of the holding account where the part's value rests.
    pub holder: Id,
    /// The customer's open session.
    pub session: Id,
    /// Where the linked route starts: where the value rests, as Core's records hold it.
    pub start: Endpoint,
    /// Where it ends: the original order's destination node and to asset.
    pub to: Endpoint,
    /// What the router optimises for.
    pub objective: Objective,
    /// The inputs the route's tuples need, the customer's.
    pub inputs: BTreeMap<String, String>,
    /// The least the customer takes at the destination, in the to asset's unit: required on this call.
    pub floor: PositiveAmount,
}

/// Why the customer's `accept_linked` call opened no linked order. Nothing is recorded for any but
/// [`LinkedCallError::Linked`], which is [`accept_linked`]'s own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkedCallError {
    /// The caller isn't the original order's requester, acting in the customer's role, or Core holds no acceptance of
    /// the order to read its requester from: the same answer for both, so an order's existence isn't told to another.
    NotTheRequester,
    /// The session isn't one policy opened for the requester, still open by Core's clock.
    SessionNotOpen,
    /// Policy's session register is unread: send the same call again.
    SessionsUnread,
    /// The stuck part already has its linked order: one hand-on per stuck part, before or after a reopen.
    AlreadyLinked {
        /// The linked order the part has.
        order: Id,
    },
    /// No part of the order stands stuck with its value at the named holder's account.
    NotStuckThere,
    /// More than one part of the order stands stuck at that holder: the call names no part, so none is chosen.
    SeveralStuckThere,
    /// The route doesn't start where the part's value rests.
    NotFromWhereItRests,
    /// The route doesn't end at the original order's destination node and to asset.
    ElsewhereThanItsEnd,
    /// Core's own acceptance refused it.
    Linked(LinkedError),
}

/// The customer's `accept_linked` call (#635), Core's entry point for it: who calls, in which session, and for which
/// stuck part, held to Core's own records before [`accept_linked`] routes, shows, accepts and keeps the route. In order:
///
/// 1. **The register lent**: a deployment that lends none accepts nothing, asked first (as [`accept_linked`] asks it).
/// 2. **The requester**: `caller`, the actor the transport authenticated, acts in the customer's role for the party
///    the log's acceptance of `from` names as its requester. The body names no caller.
/// 3. **The session**: one policy opened for that requester, still open by Core's clock.
/// 4. **One hand-on per stuck part**: the linked route's request id is derived from the original order and its part
///    ([`linked_request`]), and the log's acceptance of a linked order under it, intake never opened, refuses another
///    ([`LinkedCallError::AlreadyLinked`], naming it). The log holds it, so a reopened Core refuses the same.
/// 5. **Stuck at the holder**: exactly one part of `from` that Core declared stuck and holds unresolved, whose value
///    rests, by Core's own records of its settled segments, at an inner node whose registered holding account is
///    `holder`'s.
/// 6. **The route**: it starts where the value rests and ends at the original order's destination node and to asset.
///    Its amount is the value resting there, Core's, never the caller's; its floor the customer's, required.
///
/// It starts nothing: the order's `route_chosen` is the hand-on's (`decide_stuck`, `move_stuck`).
///
/// # Errors
///
/// As [`LinkedCallError`] says.
pub fn accept_linked_call(
    ports: &mut dyn Ports,
    sessions: &mut dyn super::SessionRegister,
    caller: &Actor,
    call: &LinkedCall,
) -> Result<AcceptedLinked, LinkedCallError> {
    let mut lent = false;
    ports.with_linked(&mut |_| lent = true);
    if !lent {
        return Err(LinkedCallError::Linked(LinkedError::Unrecorded(
            "the register of linked routes",
        )));
    }
    let history = ports.history();
    let entries: Vec<Entry> = history.iter().map(|(_, e)| e.clone()).collect();
    let requester = crate::hand_on::requester_of(&entries, &call.from)
        .cloned()
        .ok_or(LinkedCallError::NotTheRequester)?;
    if caller.role != Role::Customer || caller.party != requester {
        return Err(LinkedCallError::NotTheRequester);
    }
    let now = record::now(ports.clock())
        .map_err(|_| LinkedCallError::Linked(LinkedError::Unrecorded("a time")))?;
    match super::session_refusal(sessions, &call.session, &requester, &now) {
        None => {}
        Some(OrderRefusalClass::MissingInput) => return Err(LinkedCallError::SessionsUnread),
        Some(_) => return Err(LinkedCallError::SessionNotOpen),
    }
    let (part, at, amount) = stuck_at(&*ports, &call.from, &call.holder)?;
    let request = linked_request(&call.from, &part).ok_or(LinkedCallError::Linked(
        LinkedError::Unrecorded("a request identifier"),
    ))?;
    if let Some(order) = linked_under(&history, &request) {
        return Err(LinkedCallError::AlreadyLinked { order });
    }
    // The view ends here: `accept_linked` below takes its own (bloque-app/rutent#699).
    drop(history);
    if call.start != at {
        return Err(LinkedCallError::NotFromWhereItRests);
    }
    let started = ports
        .intake()
        .started(&call.from)
        .cloned()
        .ok_or(LinkedCallError::Linked(LinkedError::NotStarted))?;
    if call.to != started.record.request.to {
        return Err(LinkedCallError::ElsewhereThanItsEnd);
    }
    let route: Request = serde_json::from_value(serde_json::json!({
        "request_id": request,
        "round": { "kind": "shortlist" },
        "from": at,
        "to": call.to,
        "amount": amount,
        "objective": call.objective,
        "floor": call.floor,
    }))
    .map_err(|_| LinkedCallError::Linked(LinkedError::Unrecorded("the route request")))?;
    accept_linked(
        ports,
        &LinkedOrder {
            from: call.from.clone(),
            holder: call.holder.clone(),
            customer: caller.clone(),
            session: call.session.clone(),
            route,
            inputs: call.inputs.clone(),
            floor: Some(call.floor.clone()),
        },
    )
    .map_err(LinkedCallError::Linked)
}

/// The one part of `order` Core declared stuck and holds unresolved whose value rests, by Core's own records of its
/// settled segments, at an inner node whose registered holding account is `holder`'s: the part, where its value rests
/// and how much of it.
fn stuck_at(
    ports: &dyn Ports,
    order: &Id,
    holder: &Id,
) -> Result<(Id, Endpoint, PositiveAmount), LinkedCallError> {
    let accounts = ports.public_accounts();
    let held_by = |node: &str| {
        accounts
            .iter()
            .find(|a| a.node == node)
            .map(|a| a.provider.as_str())
    };
    let segments = ports.segments();
    let mut found = Vec::new();
    for part in segments
        .order(order)
        .map(|o| o.parts.as_slice())
        .unwrap_or_default()
    {
        let Some(part) = Id::new(part.part_id.as_str()) else {
            continue;
        };
        if !ports.stuck().is_stuck(order, &part) {
            continue;
        }
        let Some((at, amount)) = crate::hand_on::resting(segments, order, &part) else {
            continue;
        };
        let NodeRef::Inner(node) = &at.node else {
            continue;
        };
        if held_by(node.as_str()) == Some(holder.as_str()) {
            found.push((part, at, amount));
        }
    }
    the_one_stuck_there(found)
}

/// The one part `found` stuck with its value at the holder: none is [`LinkedCallError::NotStuckThere`], and more than
/// one [`LinkedCallError::SeveralStuckThere`], refused rather than one of them picked, since the call names no part
/// (#642).
fn the_one_stuck_there<T>(mut found: Vec<T>) -> Result<T, LinkedCallError> {
    match found.len() {
        0 => Err(LinkedCallError::NotStuckThere),
        1 => Ok(found.remove(0)),
        _ => Err(LinkedCallError::SeveralStuckThere),
    }
}

/// The request id of the linked route for `part` of `order`: `linked-` and the SHA-256, in hexadecimal, of the two's
/// canonical JSON. The same for every call about the part, so the log's acceptance under it names the part's one
/// linked order.
pub fn linked_request(order: &Id, part: &Id) -> Option<Id> {
    let canonical = rutent_contracts::provider_role::to_canonical(&serde_json::json!({
        "linked_from": order,
        "part": part,
    }))
    .ok()?;
    Id::new(format!(
        "linked-{}",
        rutent_prov::module::wire::sha256(&canonical)
    ))
}

/// The linked order the log holds accepted under `request`: an acceptance under it of an order intake never opened.
fn linked_under(history: &[(Receipt, Entry)], request: &Id) -> Option<Id> {
    let opened = |order: &Id| {
        history.iter().any(|(_, e)| {
            matches!(e, Entry::Verified(v) if matches!(&v.what, What::OrderOpened { order: o, .. } if o == order))
        })
    };
    history.iter().find_map(|(_, e)| match e {
        Entry::Verified(v) => match &v.what {
            What::Acceptance {
                order, request: r, ..
            } if r == request && !opened(order) => Some(order.clone()),
            _ => None,
        },
        Entry::Stated(_) => None,
    })
}

/// What the rounds planned for a linked order, before it is shown.
struct Planned {
    order: Id,
    record: Id,
    starting: Id,
    asked: Id,
    part: stm::Id,
    plan: Vec<PartPlan>,
    inputs: Option<Digest>,
}

/// The parties of `order`'s acceptance, as the log holds them: the original customer, kept as the linked order's
/// requester (`REQ-ORD-13`).
fn parties_of(history: &[(Receipt, Entry)], order: &Id) -> Option<Parties> {
    history.iter().find_map(|(_, e)| match e {
        Entry::Verified(v) => match &v.what {
            What::Acceptance {
                order: o, parties, ..
            } if o == order => Some(parties.clone()),
            _ => None,
        },
        Entry::Stated(_) => None,
    })
}

/// The digest of the quote shown for a linked order: its order and its route request, canonical.
fn shown_digest(order: &Id, route: &Request) -> Option<Digest> {
    let canonical = rutent_contracts::provider_role::to_canonical(&serde_json::json!({
        "order": order,
        "request": route,
    }))
    .ok()?;
    serde_json::from_value(serde_json::json!({
        "algorithm": "sha-256",
        "value": rutent_prov::module::wire::sha256(&canonical),
    }))
    .ok()
}

/// The customer's inputs for the linked `order`, as Core kept them at its acceptance: the operator's statement of them,
/// read back through `kept` from the evidence store. Empty where none were given or none read back.
pub fn linked_inputs(
    history: &[(Receipt, Entry)],
    kept: &mut dyn FnMut(&Digest) -> Option<Vec<u8>>,
    order: &Id,
) -> BTreeMap<String, String> {
    history
        .iter()
        .filter_map(|(_, e)| match e {
            Entry::Stated(s) if s.what.statement.as_str() == ORDER_INPUTS_SHAPE => {
                Some(s.commitment.clone())
            }
            _ => None,
        })
        .filter_map(|commitment| kept(&commitment))
        .filter_map(|bytes| {
            serde_json::from_slice::<rutent_contracts::provider_role::Statement<OrderInputs>>(
                &bytes,
            )
            .ok()
        })
        .find(|s| s.shape == ORDER_INPUTS_SHAPE && &s.statement.order == order)
        .map(|s| s.statement.inputs)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{LinkedCallError, the_one_stuck_there};

    /// Two parts of one order stuck with their value at the same holder's account: the call names no part, so it is
    /// refused `several_stuck_there`, never handed to one of them (the review of #641, L3; naming the part is #642).
    /// One is taken; none is `not_stuck_there`.
    // verifies: REQ-ORD-43
    #[test]
    fn accept_linked_call_with_several_parts_stuck_at_the_holder_is_refused() {
        assert_eq!(
            the_one_stuck_there(vec!["p1", "p2"]),
            Err(LinkedCallError::SeveralStuckThere)
        );
        assert_eq!(the_one_stuck_there(vec!["p2"]), Ok("p2"));
        assert_eq!(
            the_one_stuck_there(Vec::<&str>::new()),
            Err(LinkedCallError::NotStuckThere)
        );
    }
}
