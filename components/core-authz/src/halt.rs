//! Halting publishing and upgrades, and lifting the halt (`T-030-19`, `REQ-OPS-3`).
//!
//! A halt is a decided [`CatalogueChange::Halt`], one actor under a permission of its own, recorded in the log like any
//! other change. While it stands, Core refuses a release's acceptance, its admission and its promotion
//! ([`CatalogueChange::is_stopped_by_a_halt`]); nothing else stops: orders in flight, reads, stuck-order calls, roll-backs,
//! withdrawals, revocations and a declaration of exploit all go on.
//!
//! # The state is the log's
//!
//! There is no halt switch outside the log. The state is read from the log's permitted halts and lifts ([`stance_in`]),
//! so it survives a restart with nothing else to store, and a log that can't be read refuses what a halt stops and a
//! lift alike: an unreadable state means halted.
//!
//! # Two steps, two actors
//!
//! A halt is lifted in two recorded steps, each a permitted [`CatalogueChange::LiftHalt`]: the first proposes the lift,
//! and a later one by **another accountable actor** ends the halt (`Engine::one_actor`, the rule a stuck order's two
//! steps are held to). The halter may be either of the two, never both, and never alone. A proposal expires after
//! [`LIFT_WINDOW_SECS`], as long as a session lasts: a confirmation after that is itself a new proposal. A new
//! halt while a lift is proposed cancels the proposal, so a lift must be proposed again.
//!
//! The expiry is read from the proposal's recorded time against the confirming request's, so the log alone says whether
//! a proposal had expired: no separate entry is written for it.

use rutent_contracts::core_internal::calls::PolicyLog;
use rutent_contracts::core_internal::{
    Action, Actor, CatalogueChange, Entry, Outcome, RefusalClass, VerifiedEntry, What,
};

use crate::engine::{Engine, Sources};
use crate::stuck::{Check, Receipted};

/// How long a proposal to lift a halt stands, in seconds: as long as a session lasts, so a proposal never waits
/// unbounded for its second actor.
pub const LIFT_WINDOW_SECS: u64 = crate::session::LONGEST_SESSION_SECS;

/// Where publishing and upgrades stand, as the log's permitted halts and lifts leave them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stance {
    /// No halt stands.
    Open,
    /// Halted, with no lift proposed.
    Halted {
        /// The actor that halted.
        by: Actor,
    },
    /// Halted, and a lift proposed that a second actor may confirm until it expires.
    Lifting {
        /// The actor that halted.
        halted_by: Actor,
        /// The actor that proposed the lift.
        proposed_by: Actor,
        /// When it was proposed, in nanoseconds since the epoch, by Core's clock.
        proposed_at: i128,
    },
}

impl Stance {
    /// Whether a halt stands.
    pub fn is_halted(&self) -> bool {
        *self != Stance::Open
    }

    /// The stance as of `now`, in nanoseconds since the epoch: a proposal past its window is no proposal, and the halt
    /// stands as it did before it. The engine reads an expired proposal the same way (`halt_check`), so what the host
    /// reports of the halt is what the engine would decide.
    pub fn at(self, now: i128) -> Stance {
        match self {
            Stance::Lifting {
                halted_by,
                proposed_at,
                ..
            } if expired(proposed_at, now) => Stance::Halted { by: halted_by },
            other => other,
        }
    }
}

/// Whether a proposal made at `proposed_at` has expired by `now`, both in nanoseconds since the epoch.
fn expired(proposed_at: i128, now: i128) -> bool {
    now.saturating_sub(proposed_at) > i128::from(LIFT_WINDOW_SECS) * 1_000_000_000
}

/// The stance the permitted halts and lifts of `entries`, in log order, leave.
pub fn stance_in<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Stance {
    let mut stance = Stance::Open;
    for entry in entries {
        let Entry::Verified(VerifiedEntry {
            what: What::Decide { request, .. },
            outcome: Outcome::Permitted {},
            ..
        }) = entry
        else {
            continue;
        };
        let Action::ChangeCatalogue { change, .. } = &request.action else {
            continue;
        };
        let now = request.at.unix_nanos();
        stance = match (change, stance) {
            (CatalogueChange::Halt, _) => Stance::Halted {
                by: request.caller.clone(),
            },
            // Nothing to lift: a lift of an open state is refused, so a permitted one can't be read here.
            (CatalogueChange::LiftHalt, Stance::Open) => Stance::Open,
            (CatalogueChange::LiftHalt, Stance::Halted { by }) => Stance::Lifting {
                halted_by: by,
                proposed_by: request.caller.clone(),
                proposed_at: now,
            },
            (
                CatalogueChange::LiftHalt,
                Stance::Lifting {
                    halted_by,
                    proposed_at,
                    ..
                },
            ) => {
                if expired(proposed_at, now) {
                    Stance::Lifting {
                        halted_by,
                        proposed_by: request.caller.clone(),
                        proposed_at: now,
                    }
                } else {
                    Stance::Open
                }
            }
            (_, stance) => stance,
        };
    }
    stance
}

impl<L: PolicyLog + Receipted, P, S: Sources> Engine<L, P, S> {
    /// What the halt says of `request`, read from the log: a release's acceptance, admission or promotion is refused
    /// while a halt stands, and so when the log can't be read; a lift is refused where nothing is halted, and its
    /// confirmation where its actor is the proposer's, as one accountable actor. Everything else is clear.
    pub(crate) fn halt_check(
        &mut self,
        request: &rutent_contracts::core_internal::DecisionRequest,
    ) -> Check {
        let Action::ChangeCatalogue { change, .. } = &request.action else {
            return Check::Clear;
        };
        if !(change.is_stopped_by_a_halt() || change.is_about_the_halt()) {
            return Check::Clear;
        }
        let Ok(entries) = self.log.receipted() else {
            return Check::Refuse(RefusalClass::MissingInput);
        };
        let stance = stance_in(entries.iter().map(|(_, entry)| entry));
        match (change, stance) {
            (change, Stance::Open) if change.is_stopped_by_a_halt() => Check::Clear,
            (change, _) if change.is_stopped_by_a_halt() => {
                Check::Refuse(RefusalClass::NotPermitted)
            }
            // A new halt is allowed whatever stands: it cancels a pending proposal.
            (CatalogueChange::Halt, _) => Check::Clear,
            (_, Stance::Open) => Check::Refuse(RefusalClass::NotPermitted),
            (_, Stance::Halted { .. }) => Check::Clear,
            (
                _,
                Stance::Lifting {
                    proposed_by,
                    proposed_at,
                    ..
                },
            ) => {
                if expired(proposed_at, request.at.unix_nanos()) {
                    Check::Clear
                } else {
                    self.one_actor(&request.caller, &proposed_by)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! `T-030-19`'s rules at the engine: the halt's state is the log's, a halt stops the three changes that let a release in
    //! and nothing else, and a lift takes two accountable actors.

    use super::*;
    use crate::engine::{Need, Reply, Said, Source};
    use rutent_contracts::core_internal::calls::PolicyLog;
    use rutent_contracts::core_internal::{
        ActorKind, DecisionRequest, NotKnownCause, Receipt, Role,
    };
    use rutent_contracts::router_api::Id;
    use serde_json::{Value, json};

    use crate::funds::ReadFailure;

    fn id(text: &str) -> Id {
        Id::new(text).unwrap()
    }

    fn actor(party: &str, acts: &str) -> Actor {
        Actor {
            party: id(party),
            acts: id(acts),
            role: Role::Operator,
            kind: ActorKind::Person,
        }
    }

    /// An operator's person on the first desk, one on the second desk, and one in the operator's own party.
    fn alice() -> Actor {
        actor("operator-desk-a", "alice")
    }
    fn bob() -> Actor {
        actor("operator-desk-b", "bob")
    }

    /// A log whose read answers `entries`, or fails where it is set to.
    #[derive(Default)]
    struct Log {
        entries: Vec<(Receipt, Entry)>,
        unreadable: bool,
    }

    impl PolicyLog for Log {
        fn append_decision(
            &mut self,
            _: &rutent_contracts::core_internal::calls::DecisionEntry,
        ) -> Result<Receipt, rutent_contracts::core_internal::calls::AppendFailure> {
            unreachable!("these tests only read")
        }
    }

    impl Receipted for Log {
        fn receipted(&mut self) -> Result<Vec<(Receipt, Entry)>, ReadFailure> {
            if self.unreadable {
                Err(ReadFailure::Unavailable)
            } else {
                Ok(self.entries.clone())
            }
        }
    }

    /// The register of chains: no chain reaches another party's, and two actors' chains meet below the operator only
    /// where `meeting` lists their logins together.
    #[derive(Default)]
    struct Chains {
        meeting: Vec<(Id, Id)>,
    }

    impl Sources for Chains {
        fn supply(&mut self, need: &Need) -> Reply<Said> {
            let yes = |yes: bool| Reply::Given(if yes { Said::Yes } else { Said::No });
            match &need.from {
                Source::Reaches { .. } => yes(false),
                Source::MeetsBelowOperator { from, with } => yes(self
                    .meeting
                    .iter()
                    .any(|(a, b)| (a == from && b == with) || (a == with && b == from))),
                _ => Reply::Missing,
            }
        }
    }

    fn request(caller: &Actor, change: &str, at: &str) -> DecisionRequest {
        let mut action = json!({
            "kind": "change_catalogue",
            "change": change,
            "provider": caller.party.as_str(),
        });
        if matches!(
            change,
            "accept_module"
                | "admit_release"
                | "promote"
                | "roll_back"
                | "withdraw_release"
                | "revoke_release"
                | "declare_exploited"
        ) {
            action["provider"] = json!("bridge-pay");
            action["version"] = json!("2.1.0");
        }
        if change == "accept_module" {
            action["statement_key"] = json!("PT4_QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1w");
        }
        serde_json::from_value(json!({
            "request": format!("req-{change}-{at}"),
            "caller": caller,
            "action": action,
            "at": at,
        }))
        .unwrap()
    }

    /// The log's entry for `request`, permitted.
    fn permitted(index: usize, request: &DecisionRequest) -> (Receipt, Entry) {
        let receipt: Receipt = serde_json::from_value(json!({
            "log": "log-main",
            "index": index,
            "entry": {"algorithm": "sha-256", "value": format!("{index:064x}")},
        }))
        .unwrap();
        let entry: Value = json!({
            "kind": "verified",
            "who": {"party": "rutent", "acts": "policy", "role": "core", "kind": "component"},
            "what": {"call": "decide", "request": request, "decision": format!("dec-{index}")},
            "when": {"at": request.at, "source": "core_clock"},
            "outcome": {"status": "permitted"},
        });
        (receipt, serde_json::from_value(entry).unwrap())
    }

    fn log_of(requests: &[DecisionRequest]) -> Log {
        Log {
            entries: requests
                .iter()
                .enumerate()
                .map(|(i, r)| permitted(i, r))
                .collect(),
            unreadable: false,
        }
    }

    fn check(log: Log, request: &DecisionRequest) -> Check {
        Engine::with_policy(log, (), Chains::default()).halt_check(request)
    }

    const T0: &str = "2026-12-07T09:00:00Z";
    const T1: &str = "2026-12-07T09:05:00Z";
    const LATE: &str = "2026-12-07T10:00:00Z";

    // verifies: REQ-OPS-3
    #[test]
    fn halt_stops_acceptance_admission_and_promotion_and_nothing_else() {
        let halted = || log_of(&[request(&alice(), "halt", T0)]);
        for change in ["accept_module", "admit_release", "promote"] {
            assert_eq!(
                check(halted(), &request(&bob(), change, T1)),
                Check::Refuse(RefusalClass::NotPermitted),
                "{change} is refused while halted"
            );
            assert_eq!(
                check(Log::default(), &request(&bob(), change, T1)),
                Check::Clear,
                "{change} is clear when no halt stands"
            );
        }
        for change in [
            "roll_back",
            "withdraw_release",
            "revoke_release",
            "declare_exploited",
        ] {
            assert_eq!(
                check(halted(), &request(&bob(), change, T1)),
                Check::Clear,
                "{change} stays open during a halt"
            );
        }
    }

    // verifies: REQ-OPS-3
    #[test]
    fn halt_state_is_read_from_the_log_and_an_unreadable_log_is_halted() {
        let reopened = log_of(&[request(&alice(), "halt", T0)]);
        // A new engine over the same log, as after a restart, still finds the halt.
        assert_eq!(
            check(reopened, &request(&bob(), "admit_release", T1)),
            Check::Refuse(RefusalClass::NotPermitted)
        );
        let unreadable = Log {
            unreadable: true,
            ..Log::default()
        };
        assert_eq!(
            check(unreadable, &request(&bob(), "promote", T1)),
            Check::Refuse(RefusalClass::MissingInput)
        );
        let unreadable = Log {
            unreadable: true,
            ..Log::default()
        };
        assert_eq!(
            check(unreadable, &request(&bob(), "lift_halt", T1)),
            Check::Refuse(RefusalClass::MissingInput)
        );
    }

    // verifies: REQ-OPS-3, REQ-AUZ-4
    #[test]
    fn a_lift_takes_two_accountable_actors_and_the_halter_alone_cannot_lift() {
        let halt = request(&alice(), "halt", T0);
        // Nothing to lift while open.
        assert_eq!(
            check(Log::default(), &request(&alice(), "lift_halt", T0)),
            Check::Refuse(RefusalClass::NotPermitted)
        );
        // The first step proposes: clear for anyone who holds the permission.
        assert_eq!(
            check(
                log_of(std::slice::from_ref(&halt)),
                &request(&alice(), "lift_halt", T1)
            ),
            Check::Clear
        );
        // The halter proposing and confirming is one actor: refused as the same actor.
        let proposed = request(&alice(), "lift_halt", T1);
        assert_eq!(
            check(
                log_of(&[halt.clone(), proposed.clone()]),
                &request(&alice(), "lift_halt", T1)
            ),
            Check::Refuse(RefusalClass::SameActor)
        );
        // A second actor of another party confirms.
        assert_eq!(
            check(
                log_of(&[halt.clone(), proposed.clone()]),
                &request(&bob(), "lift_halt", T1)
            ),
            Check::Clear
        );
        // The halter may be the second of the two: bob proposes, alice (the halter) confirms.
        let bob_proposed = request(&bob(), "lift_halt", T1);
        assert_eq!(
            check(
                log_of(&[halt.clone(), bob_proposed]),
                &request(&alice(), "lift_halt", T1)
            ),
            Check::Clear
        );
        // Two logins whose chains meet below the operator are one actor.
        let carol = actor("operator-desk-a", "carol");
        let mut engine = Engine::with_policy(
            log_of(&[halt.clone(), proposed.clone()]),
            (),
            Chains::default(),
        );
        assert_eq!(
            engine.halt_check(&request(&carol, "lift_halt", T1)),
            Check::Refuse(RefusalClass::SameActor),
            "a login on the same party is the same actor"
        );
        let dave = actor("operator-desk-c", "dave");
        let mut engine = Engine::with_policy(
            log_of(&[halt, proposed]),
            (),
            Chains {
                meeting: vec![(id("alice"), id("dave"))],
            },
        );
        assert_eq!(
            engine.halt_check(&request(&dave, "lift_halt", T1)),
            Check::Refuse(RefusalClass::SameActor),
            "chains meeting below the operator are one actor"
        );
    }

    // verifies: REQ-OPS-3
    #[test]
    fn a_lift_by_two_actors_resumes_and_a_stale_proposal_or_a_new_halt_starts_over() {
        let halt = request(&alice(), "halt", T0);
        let proposed = request(&alice(), "lift_halt", T1);
        let lifted = request(&bob(), "lift_halt", T1);
        let after = |requests: &[DecisionRequest]| {
            stance_in(log_of(requests).entries.iter().map(|(_, e)| e))
        };
        assert_eq!(after(&[]), Stance::Open);
        assert!(matches!(
            after(std::slice::from_ref(&halt)),
            Stance::Halted { .. }
        ));
        assert!(matches!(
            after(&[halt.clone(), proposed.clone()]),
            Stance::Lifting { .. }
        ));
        assert_eq!(
            after(&[halt.clone(), proposed.clone(), lifted.clone()]),
            Stance::Open
        );
        // Lifted: a release is admitted again.
        assert_eq!(
            check(
                log_of(&[halt.clone(), proposed.clone(), lifted]),
                &request(&bob(), "admit_release", LATE)
            ),
            Check::Clear
        );
        // A proposal older than the window is no proposal: a confirmation after it proposes again.
        let stale_confirm = request(&bob(), "lift_halt", LATE);
        assert!(matches!(
            after(&[halt.clone(), proposed.clone(), stale_confirm]),
            Stance::Lifting { .. }
        ));
        assert_eq!(
            check(
                log_of(&[halt.clone(), proposed.clone()]),
                &request(&alice(), "lift_halt", LATE)
            ),
            Check::Clear,
            "past the window the same actor may propose again"
        );
        // A new halt cancels a pending proposal: the lift must be proposed again.
        let rehalt = request(&bob(), "halt", T1);
        assert!(matches!(
            after(&[halt, proposed, rehalt]),
            Stance::Halted { .. }
        ));
    }

    // verifies: REQ-OPS-3
    #[test]
    fn a_proposal_past_its_window_is_reported_as_the_halt_standing() {
        let log = log_of(&[
            request(&alice(), "halt", T0),
            request(&alice(), "lift_halt", T1),
        ]);
        let stance = stance_in(log.entries.iter().map(|(_, e)| e));
        let nanos = |at: &str| request(&alice(), "halt", at).at.unix_nanos();
        // Within the window the proposal stands, and the metrics' reading is the engine's.
        assert!(matches!(
            stance.clone().at(nanos("2026-12-07T09:10:00Z")),
            Stance::Lifting { .. }
        ));
        // Past it the halt stands with no proposal, and it was the first actor that halted.
        let late = stance.at(nanos(LATE));
        assert_eq!(late, Stance::Halted { by: alice() });
        assert!(late.is_halted());
    }

    // verifies: REQ-AUZ-5
    #[test]
    fn the_cause_of_an_unreachable_chain_is_not_known_not_a_refusal() {
        struct Unreachable;
        impl Sources for Unreachable {
            fn supply(&mut self, _: &Need) -> Reply<Said> {
                Reply::Unreachable
            }
        }
        let halt = request(&alice(), "halt", T0);
        let proposed = request(&alice(), "lift_halt", T1);
        let mut engine = Engine::with_policy(log_of(&[halt, proposed]), (), Unreachable);
        assert_eq!(
            engine.halt_check(&request(&bob(), "lift_halt", T1)),
            Check::NotKnown(NotKnownCause::VerifierUnreachable)
        );
    }
}
