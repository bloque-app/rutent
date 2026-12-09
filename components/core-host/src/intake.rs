//! Order intake on the transport (`T-030-15`): the session an order is opened in (`open_session`, policy's, the
//! engineer's ruling of 2026-12-03), and Core's intake's `open`, `quote`, `accept` and `told`, as the public
//! `intake` contract shapes them, the surface the SDK pins to. `core-internal`'s majors never move it: its shapes are
//! its own, and this module maps them to Core's and back.
//!
//! - **The caller is the certificate's.** No body names a caller. The transport takes the login from the caller's
//!   certificate and maps it to the actor the register of actors lists, in the customer's role ([`crate::calls`]).
//! - **The key is the caller's, and required.** `open`'s `key` is the request identifier Core's intake keeps
//!   (`REQ-ORD-19`). A body without one, or with one outside provider-role's identifier grammar (128 characters at
//!   most), is malformed: 400, with nothing recorded, and Core never draws one for the caller.
//! - **Scoped per caller.** Intake holds the key under the party the caller acts for, never one a body names alone: a
//!   party's actors share its keys, and another party's same key opens its own order.
//! - **A repeat gets the first order**, after a lost answer, a timeout or a restart; another body under a used key is
//!   `conflicting`, with nothing recorded. A Core that reopened holds a repeat to what the log and the operator's kept
//!   statement of the order's inputs and needs hold.
//!
//! A session policy opens is handed to the catalogue's register of sessions at once, as the start hands it every one
//! policy's register holds: a reserve's balance check is begun only in a session the catalogue holds.
//!
//! Each answer is 200 once Core is reached: the `intake` contract's `told`, or its `not_told` where Core told
//! nothing.

use rutent_contracts::core_internal::calls::Sessions as _;
use rutent_contracts::core_internal::{Actor, SessionOutcome, SessionRequest};
use rutent_contracts::intake::{
    AcceptRequest, NotTold, OpenRequest, OpenSessionRequest, QuoteRequest, SessionRefusal,
    SessionTold, Status, Told as ToldAnswer, ToldRequest,
};
use rutent_contracts::router_api::Id;
use rutent_contracts::router_api::Request;
use rutent_core_orch::intake::{IntakeError, OrderRequest, Told};
use rutent_core_orch::rounds::Need;
use rutent_router::RouteFinder;
use serde_json::Value;

use crate::CoreHost;
use crate::calls::Answered;
use crate::transport::refusal;

/// The calls this module serves.
pub const CALLS: [&str; 5] = ["open_session", "open", "quote", "accept", "told"];

fn malformed() -> Answered {
    (
        400,
        refusal("the body is not the intake contract's request"),
    )
}

/// Core's answer, as the contract shapes it: what the caller is told, or why nothing was.
/// An order told as accepted, followed to its end where the log says it has one (`T-030-15b`): `delivered`, or `stuck`.
fn followed(told: Option<ToldAnswer>, end: impl Fn(&Id) -> Option<Status>) -> Option<ToldAnswer> {
    match told? {
        ToldAnswer::Exists {
            order,
            status: Status::Accepted { acceptance },
        } => {
            let status = end(&order).unwrap_or(Status::Accepted { acceptance });
            Some(ToldAnswer::Exists { order, status })
        }
        other => Some(other),
    }
}

fn answered(told: Result<Told, IntakeError>, end: impl Fn(&Id) -> Option<Status>) -> Answered {
    let body = match told {
        Ok(told) => followed(told_answer(&told), end).map(|t| serde_json::to_vec(&t)),
        Err(error) => Some(serde_json::to_vec(&not_told(error))),
    };
    match body {
        Some(Ok(body)) => (200, body),
        _ => (
            503,
            refusal("Core's answer doesn't fit the intake contract"),
        ),
    }
}

/// Core's [`Told`] as the contract's: the same JSON, but for the fields Core writes as `null` where they are absent,
/// which the contract leaves out.
fn told_answer(told: &Told) -> Option<ToldAnswer> {
    let mut value = serde_json::to_value(told).ok()?;
    strip_nulls(&mut value);
    serde_json::from_value(value).ok()
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

/// Why Core told nothing, as the contract names it.
fn not_told(error: IntakeError) -> NotTold {
    match error {
        IntakeError::Conflicting { order } => NotTold::Conflicting { order },
        IntakeError::NoSuchOrder => NotTold::NoSuchOrder {},
        IntakeError::NotTheRequester => NotTold::NotTheRequester {},
        IntakeError::ReadRefused => NotTold::ReadRefused {},
        IntakeError::OtherActor => NotTold::OtherActor {},
        IntakeError::Refused { class } => match class_of(&class) {
            Some(class) => NotTold::Refused { class },
            None => NotTold::Unavailable {},
        },
        IntakeError::NotTheQuoteShown => NotTold::NotTheQuoteShown {},
        IntakeError::NotNow => NotTold::NotNow {},
        IntakeError::Unofferable => NotTold::Unofferable {},
        IntakeError::Hold(_) => NotTold::HoldNotRedeemed {},
        IntakeError::Routing(_) | IntakeError::Log(_) | IntakeError::Fresh => {
            NotTold::Unavailable {}
        }
    }
}

/// Core's refusal class as the contract's own copy of it: the same name.
fn class_of(
    class: &rutent_contracts::core_internal::OrderRefusalClass,
) -> Option<rutent_contracts::intake::RefusalClass> {
    serde_json::from_value(serde_json::to_value(class).ok()?).ok()
}

/// The contract's open request, as Core's intake takes it, by `caller`: the route's request id is the caller's key
/// and its round a shortlist, Core's to set again for each round, so a repeat is the same request.
fn order_request(open: OpenRequest, caller: &Actor) -> Option<OrderRequest> {
    let mut route = serde_json::json!({
        "request_id": open.key,
        "round": { "kind": "shortlist" },
        "from": open.route.from,
        "to": open.route.to,
        "amount": open.route.amount,
        "objective": open.route.objective,
        "floor": open.route.floor,
    });
    strip_nulls(&mut route);
    let route: Request = serde_json::from_value(route).ok()?;
    let mut parties = serde_json::to_value(&open.parties).ok()?;
    strip_nulls(&mut parties);
    Some(OrderRequest {
        request: open.key,
        caller: caller.clone(),
        parties: serde_json::from_value(parties).ok()?,
        origin_reserve: open.origin_reserve,
        session: open.session,
        destination: serde_json::from_value(serde_json::to_value(&open.destination).ok()?).ok()?,
        route,
        inputs: open.inputs.into_iter().collect(),
        needs: open
            .needs
            .into_iter()
            .map(|need| Need {
                tuple: need.tuple,
                person: need.person,
                verifier: need.verifier,
                subject: need.subject.as_str().to_owned(),
                class: need.class.as_str().to_owned(),
            })
            .collect(),
    })
}

impl CoreHost {
    /// Where an accepted order stands at its end, from the log and the state Core follows it in (`T-030-15b`).
    pub(crate) fn standing(&self, order: &Id) -> Option<Status> {
        let state = self.segments.order(order)?.state;
        let log = self.log.borrow();
        let history = log.entries();
        let mut index = self.told_inputs.borrow_mut();
        index.catch_up(history);
        rutent_core_orch::intake::standing_indexed(order, state, &index, history)
    }

    /// Answers intake's `call` with `body`, by `caller`, a customer's actor the transport authenticated.
    pub(crate) fn intake_call(&mut self, caller: &Actor, call: &str, body: Value) -> Answered {
        match call {
            "open_session" => {
                let Ok(open) = serde_json::from_value::<OpenSessionRequest>(body) else {
                    return malformed();
                };
                self.open_session(caller, open)
            }
            "open" => {
                let Ok(open) = serde_json::from_value::<OpenRequest>(body) else {
                    return malformed();
                };
                let Some(request) = order_request(open, caller) else {
                    return malformed();
                };
                let told = self.with_desk(|intake, desk| intake.open(desk, request));
                answered(told, |order| self.standing(order))
            }
            "quote" => {
                let Ok(QuoteRequest { order }) = serde_json::from_value(body) else {
                    return malformed();
                };
                let told = self
                    .with_desk(|intake, desk| intake.quote::<RouteFinder>(desk, caller, &order));
                answered(told, |order| self.standing(order))
            }
            "accept" => {
                let Ok(AcceptRequest {
                    order,
                    quote,
                    owner,
                    hold,
                }) = serde_json::from_value(body)
                else {
                    return malformed();
                };
                let told = self.with_desk(|intake, desk| {
                    intake.accept_holding(
                        desk,
                        &order,
                        caller,
                        &quote,
                        owner.as_ref(),
                        hold.as_ref(),
                    )
                });
                answered(told, |order| self.standing(order))
            }
            "told" => {
                let Ok(ToldRequest { key }) = serde_json::from_value(body) else {
                    return malformed();
                };
                let told = self
                    .with_desk(|intake, desk| intake.told(desk, caller, &key))
                    .ok_or(IntakeError::NoSuchOrder);
                answered(told, |order| self.standing(order))
            }
            _ => (404, refusal("no such call")),
        }
    }

    /// Opens the session `open` asks for, through policy's own entry point (`T-021-02`): asked by `caller`, the
    /// certificate's, for the holder the body names or else the caller's own party. Policy holds it to the account's
    /// holder or its delegate and bounds it in time; its answer is recorded before it is given.
    fn open_session(&mut self, caller: &Actor, open: OpenSessionRequest) -> Answered {
        let Some(at) = rutent_core_orch::snapshot::Clock::now(&self.clock).timestamp() else {
            return (503, refusal("Core's clock can't be read"));
        };
        let request = SessionRequest {
            request: open.session,
            account: open.account,
            holder: open.holder.unwrap_or_else(|| caller.party.clone()),
            requester: caller.clone(),
            until: open.until,
            at,
        };
        let Ok(answer) = self.policy.clone().open_session(&request) else {
            return (503, refusal("policy couldn't be asked now: send it again"));
        };
        // The session opened is handed to the catalogue's register of sessions, as the start hands it each one policy's
        // register holds (`T-030-16`, part 4a): a reserve's balance check, the withdrawal dry run an order's quote asks
        // in the order's session among them, is begun only in a session the catalogue holds, and refused otherwise.
        if matches!(answer.outcome, SessionOutcome::Opened { .. }) {
            self.policy
                .engine()
                .borrow()
                .register()
                .open_in(&mut self.catalogue);
        }
        let told = match answer.outcome {
            SessionOutcome::Opened {
                session,
                expires_at,
            } => Some(SessionTold::Opened {
                session,
                expires_at,
            }),
            SessionOutcome::Refused { class } => serde_json::to_value(class)
                .ok()
                .and_then(|class| serde_json::from_value::<SessionRefusal>(class).ok())
                .map(|why| SessionTold::Refused { why }),
            SessionOutcome::NotKnown { .. } => Some(SessionTold::Refused {
                why: SessionRefusal::NotKnown,
            }),
        };
        match told.map(|told| serde_json::to_vec(&told)) {
            Some(Ok(body)) => (200, body),
            _ => (
                503,
                refusal("policy's answer doesn't fit the intake contract"),
            ),
        }
    }
}
