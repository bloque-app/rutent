//! The takeover of the providers' state journal (`T-031-11`, the milestone reviewer's ruling of 2026-12-07): decided
//! by policy as the operator's act, recorded before the journal's frame is appended, a refusal recorded too, and a
//! journal that refuses ends the effect in a `failed` result.

use std::cell::RefCell;
use std::rc::Rc;

use rutent_contracts::core_internal::calls::{AppendFailure, Decisions, GeneralEntry, Log};
use rutent_contracts::core_internal::{
    Action, Actor, ActorKind, Answer, Decision, DecisionRequest, DeploymentOperator, Entry,
    Receipt, Role, Through, Violation, admit_entry,
};
use rutent_contracts::router_api::Id;
use rutent_core_orch::rounds::Fresh;
use rutent_core_orch::snapshot::{Clock, Reading};
use rutent_core_orch::takeover::{NotTookOver, Takeover, take_over};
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

fn taking<'a>(copy: &'a Id, caller: &'a Actor, core: &'a Actor) -> Takeover<'a> {
    Takeover {
        copy,
        old_term: 1,
        caller,
        core,
    }
}

/// A takeover without the permission records the refused decision alone: no effect, and the journal's frame is never
/// asked for.
// verifies: NFR-6, INV-8, REQ-AUZ-1
#[test]
fn a_takeover_policy_refuses_is_recorded_and_the_journal_is_untouched() {
    let (log, mut general) = world();
    let (mut refusing, asked) = policy(&log, false);
    let copy = id("copy-east");
    let mut appended = Vec::new();
    let refused = take_over(
        &mut general,
        &mut refusing,
        &Now,
        &mut Ids(0),
        &taking(&copy, &operator(), &core()),
        &mut |by| {
            appended.push(by.to_owned());
            Ok(2)
        },
    );
    assert!(matches!(
        *refused.unwrap_err(),
        NotTookOver::NotPermitted(_)
    ));
    assert_eq!(log.calls(), ["decide"], "the refusal is in the log");
    assert!(appended.is_empty(), "the journal was not asked");
    assert_eq!(asked.borrow().len(), 1);
}

/// A permitted takeover is the decision (naming the copy and both terms, as the operator's own act), the effect, and
/// the `done` result in that order, and the journal's frame is appended between the effect and the result: the log
/// never lacks a takeover the journal holds.
// verifies: NFR-6, INV-8, REQ-AUZ-1
#[test]
fn a_permitted_takeover_is_recorded_before_the_frame_is_appended() {
    let (log, mut general) = world();
    let (mut permitting, asked) = policy(&log, true);
    let copy = id("copy-east");
    let seen = Rc::clone(&log);
    let mut at_append = Vec::new();
    let took = take_over(
        &mut general,
        &mut permitting,
        &Now,
        &mut Ids(10),
        &taking(&copy, &operator(), &core()),
        &mut |by| {
            // When the frame is appended, the log holds the decision and the effect, and not yet the result.
            at_append = seen.calls();
            assert_eq!(by, "ops-lead", "the frame names who ran it");
            Ok(2)
        },
    )
    .unwrap();
    assert_eq!(at_append, ["decide", "effect"]);
    assert_eq!(took.term, 2);
    assert_eq!(
        asked.borrow()[0].action,
        Action::Takeover {
            copy: copy.clone(),
            old_term: 1,
            new_term: 2,
        }
    );
    assert_eq!(asked.borrow()[0].caller, operator());
    assert_eq!(
        log.what(),
        [
            ("decide".to_owned(), "permitted".to_owned()),
            ("effect".to_owned(), "to_take_effect".to_owned()),
            ("result".to_owned(), "done".to_owned()),
        ]
    );
}

/// A takeover the journal refuses (this copy lacks a frame a replica holds) ends in a `failed` result, after the
/// effect, and the error says why: refused takeovers are recorded too.
// verifies: NFR-6, INV-8, REQ-AUZ-1
#[test]
fn a_takeover_the_journal_refuses_ends_in_a_failed_result() {
    let (log, mut general) = world();
    let (mut permitting, _) = policy(&log, true);
    let copy = id("copy-east");
    let refused = take_over(
        &mut general,
        &mut permitting,
        &Now,
        &mut Ids(20),
        &taking(&copy, &operator(), &core()),
        &mut |_| Err("Behind(0)".to_owned()),
    );
    match *refused.unwrap_err() {
        NotTookOver::Refused { why, .. } => assert_eq!(why, "Behind(0)"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        log.what(),
        [
            ("decide".to_owned(), "permitted".to_owned()),
            ("effect".to_owned(), "to_take_effect".to_owned()),
            ("result".to_owned(), "failed".to_owned()),
        ]
    );
}
