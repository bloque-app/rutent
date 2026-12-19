//! Orders held since the state machine's restore, and their release (`T-030-06` (3), the milestone reviewer's ruling
//! of 2026-12-04): a hold is an `order_held` entry; a release is decided by policy as the operator's act, then its
//! effect and its `done` result are recorded; the holds in force are read from the log alone.

use std::cell::RefCell;
use std::rc::Rc;

use rutent_contracts::core_internal::calls::{AppendFailure, Decisions, GeneralEntry, Log};
use rutent_contracts::core_internal::{
    Action, Actor, ActorKind, Answer, Decision, DecisionRequest, DeploymentOperator, Entry,
    Receipt, Role, Through, Violation, admit_entry,
};
use rutent_contracts::router_api::Id;
use rutent_core_orch::restored::{NotReleased, Release, hold, holds_in, release_held};
use rutent_core_orch::rounds::Fresh;
use rutent_core_orch::snapshot::{Clock, Reading};
use serde_json::json;

fn id(text: &str) -> Id {
    Id::new(text).unwrap()
}

fn core() -> Actor {
    Actor {
        party: id("rutent"),
        acts: id("rutent-core"),
        role: Role::Core,
        kind: ActorKind::Component,
    }
}

fn operator() -> Actor {
    Actor {
        party: id("operator"),
        acts: id("ops-lead"),
        role: Role::Operator,
        kind: ActorKind::Person,
    }
}

struct Now;

impl Clock for Now {
    fn now(&self) -> Reading {
        Reading::at(1_794_200_000)
    }
}

struct Ids(u32);

impl Fresh for Ids {
    fn id(&mut self) -> Id {
        self.0 += 1;
        id(&format!("req-{}", self.0))
    }
}

/// The log, each entry admitted by `admit_entry` over what came before it, as the real log does.
#[derive(Default)]
struct Entries(RefCell<Vec<(Receipt, Entry)>>);

impl Entries {
    fn admit(&self, entry: Entry, through: Through) -> Result<Receipt, Violation> {
        let history = self.0.borrow().clone();
        admit_entry(
            &history,
            &entry,
            through,
            &DeploymentOperator {
                maker: id("operator"),
                party: id("operator"),
            },
        )?;
        Ok(self.push(entry))
    }

    fn push(&self, entry: Entry) -> Receipt {
        let mut all = self.0.borrow_mut();
        let receipt: Receipt = serde_json::from_value(json!({
            "log": "log-1",
            "index": all.len(),
            "entry": { "algorithm": "sha-256", "value": format!("{:064x}", all.len() + 1) },
        }))
        .unwrap();
        all.push((receipt.clone(), entry));
        receipt
    }

    fn what(&self) -> Vec<(String, String)> {
        self.0
            .borrow()
            .iter()
            .map(|(_, e)| match e {
                Entry::Verified(v) => (
                    serde_json::to_value(v.what.clone()).unwrap()["call"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    serde_json::to_value(v.outcome).unwrap()["status"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                ),
                Entry::Stated(_) => ("stated".into(), "stated".into()),
            })
            .collect()
    }

    fn calls(&self) -> Vec<String> {
        self.what().into_iter().map(|(c, _)| c).collect()
    }
}

/// Orchestration's handle: every append admitted over the history.
struct General(Rc<Entries>);

impl Log for General {
    fn append(&mut self, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
        self.0
            .admit(entry.entry().clone(), Through::General)
            .map_err(AppendFailure::Refused)
    }
}

/// Policy: permits or refuses, its decision entry in the log on its own handle.
struct Policy {
    log: Rc<Entries>,
    permitting: bool,
    asked: Rc<RefCell<Vec<DecisionRequest>>>,
}

impl Decisions for Policy {
    fn decide(&mut self, request: &DecisionRequest) -> Result<Decision, AppendFailure> {
        self.asked.borrow_mut().push(request.clone());
        let decision = id(&format!("dec-{}", self.asked.borrow().len()));
        let entry: Entry = serde_json::from_value(json!({
            "kind": "verified",
            "who": request.caller,
            "what": { "call": "decide", "request": request, "decision": decision },
            "when": { "at": request.at, "source": "core_clock" },
            "outcome": if self.permitting {
                json!({ "status": "permitted" })
            } else {
                json!({ "status": "refused", "class": "not_permitted" })
            },
        }))
        .unwrap();
        let receipt = self
            .log
            .admit(entry, Through::Policy)
            .map_err(AppendFailure::Refused)?;
        Ok(Decision {
            request: request.request.clone(),
            decision,
            outcome: if self.permitting {
                Answer::Permit {}
            } else {
                serde_json::from_value(json!({ "answer": "refuse", "class": "not_permitted" }))
                    .unwrap()
            },
            receipt,
        })
    }
}

/// The holds in force in the log now.
fn holds(log: &Entries) -> std::collections::BTreeMap<String, Receipt> {
    let entries = log.0.borrow().clone();
    holds_in(&entries)
}

fn world() -> (Rc<Entries>, General) {
    let log = Rc::new(Entries::default());
    let general = General(Rc::clone(&log));
    (log, general)
}

fn policy(log: &Rc<Entries>, permitting: bool) -> (Policy, Rc<RefCell<Vec<DecisionRequest>>>) {
    let asked = Rc::new(RefCell::new(Vec::new()));
    (
        Policy {
            log: Rc::clone(log),
            permitting,
            asked: Rc::clone(&asked),
        },
        asked,
    )
}

/// An order held since a restore is released only on a permitted decision: a refusal records the decision alone, no
/// effect, and the order stays held; the permit is followed by the effect, citing the hold's receipt, and its `done`
/// result, each admitted by the log in that order, and the order is held no more. An order that isn't held is not even
/// asked of policy, and nothing is recorded.
// verifies: NFR-6, INV-8, REQ-AUZ-1
#[test]
fn order_held_since_a_restore_is_released_only_on_a_permitted_decision() {
    let (log, mut general) = world();
    let order = id("ord-41");
    let held = hold(&mut general, &core(), &Now, &order, &id("restore-1")).unwrap();
    assert_eq!(holds_in(&log.0.borrow()).get("ord-41"), Some(&held));

    // Not held: nothing asked.
    let (mut refusing, asked) = policy(&log, false);
    let none = release_held(
        &mut general,
        &mut refusing,
        &Now,
        &mut Ids(0),
        &holds(&log),
        &Release {
            order: &id("ord-42"),
            caller: &operator(),
            core: &core(),
        },
    );
    assert_eq!(none, Err(Box::new(NotReleased::NotHeld)));
    assert!(asked.borrow().is_empty(), "nothing asked of policy");

    // Refused: the decision alone, and the order stays held.
    let refused = release_held(
        &mut general,
        &mut refusing,
        &Now,
        &mut Ids(0),
        &holds(&log),
        &Release {
            order: &order,
            caller: &operator(),
            core: &core(),
        },
    );
    assert!(matches!(
        *refused.unwrap_err(),
        NotReleased::NotPermitted(_)
    ));
    assert_eq!(log.calls(), ["order_held", "decide"]);
    assert_eq!(holds_in(&log.0.borrow()).get("ord-41"), Some(&held));

    // Permitted: the decision, the effect citing the hold, its done result; the order is held no more.
    let (mut permitting, asked) = policy(&log, true);
    let released = release_held(
        &mut general,
        &mut permitting,
        &Now,
        &mut Ids(10),
        &holds(&log),
        &Release {
            order: &order,
            caller: &operator(),
            core: &core(),
        },
    )
    .unwrap();
    assert_eq!(
        asked.borrow()[0].action,
        Action::ReleaseHeld {
            order: order.clone(),
            hold: held.clone(),
        },
        "the decision names the order and the hold's receipt"
    );
    assert_eq!(
        asked.borrow()[0].caller,
        operator(),
        "as the operator's act"
    );
    assert_eq!(
        log.what()[2..],
        [
            ("decide".to_owned(), "permitted".to_owned()),
            ("effect".to_owned(), "to_take_effect".to_owned()),
            ("result".to_owned(), "done".to_owned()),
        ]
    );
    let entries = log.0.borrow();
    assert_eq!(entries[3].0, released.effect);
    assert_eq!(entries[4].0, released.result);
    assert!(holds_in(&entries).is_empty(), "held no more");
}

/// The holds in force are the log's alone: each `order_held` entry not released by a `done` result of a release
/// citing it. A release that names another hold of the order releases nothing, and an order held again after a later
/// restore is a new hold, in force until it is released in turn.
// verifies: NFR-6, INV-8
#[test]
fn holds_since_a_restore_are_read_from_the_log_alone() {
    let (log, mut general) = world();
    let (mut permitting, _) = policy(&log, true);
    let first = hold(&mut general, &core(), &Now, &id("ord-41"), &id("restore-1")).unwrap();
    let other = hold(&mut general, &core(), &Now, &id("ord-43"), &id("restore-1")).unwrap();
    release_held(
        &mut general,
        &mut permitting,
        &Now,
        &mut Ids(0),
        &holds(&log),
        &Release {
            order: &id("ord-41"),
            caller: &operator(),
            core: &core(),
        },
    )
    .unwrap();
    let holds = holds_in(&log.0.borrow());
    assert_eq!(holds.len(), 1);
    assert_eq!(holds.get("ord-43"), Some(&other));
    assert!(!holds.contains_key("ord-41"), "{first:?} released");

    // A later restore finds it missing again: a new hold, in force.
    let again = hold(&mut general, &core(), &Now, &id("ord-41"), &id("restore-2")).unwrap();
    assert_ne!(again, first, "a new entry");
    assert_eq!(holds_in(&log.0.borrow()).get("ord-41"), Some(&again));
}
