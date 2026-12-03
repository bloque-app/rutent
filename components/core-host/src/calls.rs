//! The calls the transport hands Core (`T-030-03`): `core-internal`'s commands and reads, each a `POST /v1/<call>` whose
//! JSON body names the role its caller acts in and the call's own fields. The body never names the caller: the
//! transport takes it from the certificate.
//!
//! **Before any entry point**, in order: a stopped host answers nothing (503); a login the revocation list names
//! reaches nothing (403), and a list that can't be read refuses every call (503); the login is mapped to the one actor
//! the deployment's register of actors lists under it, in the role the body names, which the register must list for
//! it (403). That is authentication, who calls and nothing more (`REQ-AUZ-1`): Core's own parts never call over the
//! transport, so the `core` role is refused here too.
//!
//! **Then Core's own entry point**, which asks policy for every action (`AC-25`): each answer is 200, `{"done": ...}`
//! where the entry point carried the call out, and `{"not_done": why}` where it didn't, policy's refusal among them.
//!
//! | Call | Body beside `role` | Core's entry point |
//! |---|---|---|
//! | `set_setting` | `setting`, an `OperatorSetting` | `Settings::set` (`T-020-49`) |
//! | `promote`, `roll_back` | `provider`, `version` | `Segments::promote`, `Segments::roll_back` (`T-020-49`) |
//! | `change_release` | `provider`, `change`: one of `accept` (`version`, `statement_key`), `withdraw`, `revoke`, `declare_exploited`, `mark_stale` (`version`), `confirm` (`versions`) | `Segments::change_release` (`T-020-49`) |
//! | `decide_stuck` | `order`, `resolution`, `evidence` | `stuck::decide_stuck` (`T-020-61`) |
//! | `move_stuck` | `order`, `carries_out`, the decide step's decision | `stuck::move_stuck` (`T-020-61`) |
//! | `erase_statement` | `commitment`, `reason` | `erasure::erase_statement` (`T-020-42`) |
//! | `grant_permission`, `revoke_permission` | `permission`, `grantee`, `scope` | policy's `grant_permission`, `revoke_permission` (`T-021-14`) |
//! | `read_trail` | `permission`, where the read rests on one | `trail::hand_trail` (`T-020-55`) |

use rutent_contracts::core_internal::calls::{AppendFailure, Reads as _};
use rutent_contracts::core_internal::{
    Actor, Decided, OperatorSetting, PermissionChange, Reads, Resolution, Role, Token,
};
use rutent_contracts::module_interface::Digest;
use rutent_contracts::provider_role::PublicKey;
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_core_audit::measures::trail::{Handed, TrailRequest, hand_trail};
use rutent_core_orch::erasure::{Erasure, erase_statement};
use rutent_core_orch::rounds::Fresh as _;
use rutent_core_orch::segments::Promotion;
use rutent_core_orch::segments::lifecycle::{Judged, ReleaseAsked, ReleaseChange};
use rutent_core_orch::segments::roll_back::RollBackAsked;
use rutent_core_orch::settings::{SettingAsked, Targets};
use rutent_core_orch::snapshot::Clock as _;
use rutent_core_orch::stuck::{decide_stuck, move_stuck};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::CoreHost;
use crate::platform::Running;
use crate::ports::{Due, Erasing};
use crate::transport::refusal;

/// An answer: its status and JSON body.
pub type Answered = (u16, Vec<u8>);

fn done(value: &impl serde::Serialize) -> Answered {
    (
        200,
        serde_json::to_vec(&json!({ "done": value })).unwrap_or_default(),
    )
}

fn not_done(why: &impl std::fmt::Debug) -> Answered {
    (
        200,
        serde_json::to_vec(&json!({ "not_done": format!("{why:?}") })).unwrap_or_default(),
    )
}

fn malformed(why: &str) -> Answered {
    (400, refusal(why))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSetting {
    setting: OperatorSetting,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OfVersion {
    provider: Id,
    version: Id,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Accept {
        version: Id,
        statement_key: PublicKey,
    },
    Withdraw {
        version: Id,
    },
    Revoke {
        version: Id,
    },
    DeclareExploited {
        version: Id,
    },
    MarkStale {
        version: Id,
    },
    Confirm {
        versions: Vec<Id>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeRelease {
    provider: Id,
    change: Change,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideStuck {
    order: Id,
    resolution: Resolution,
    evidence: Vec<Digest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveStuck {
    order: Id,
    carries_out: Decided,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EraseStatement {
    commitment: Digest,
    reason: Token,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Permission {
    permission: Id,
    grantee: Actor,
    scope: Reads,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadTrail {
    permission: Option<Id>,
}

/// The call's own fields, the role taken out.
fn fields<T: DeserializeOwned>(body: Value) -> Result<T, Answered> {
    serde_json::from_value(body).map_err(|_| malformed("the body is not the call's"))
}

impl CoreHost {
    /// Answers the call `call` with `body`, by the caller whose certificate names `login`, as the module's
    /// documentation gives: refused before any entry point where the host stopped, the login is revoked, or the
    /// register doesn't list it in the role the body names; otherwise Core's entry point's answer.
    pub fn answer(&mut self, login: &str, call: &str, body: &[u8]) -> Answered {
        self.watch_storage();
        if self.stopped.is_some() {
            return (503, refusal("the core host stopped"));
        }
        match self.revoked(login) {
            Err(()) => return (503, refusal("the revocation list can't be read")),
            Ok(true) => return (403, refusal("the login is revoked")),
            Ok(false) => {}
        }
        let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(body) else {
            return malformed("the body is not a JSON object");
        };
        let Some(Ok(role)) = body.remove("role").map(serde_json::from_value::<Role>) else {
            return malformed("the body names no role the caller acts in");
        };
        let caller = match self.caller(login, role) {
            Ok(caller) => caller,
            Err(why) => return (403, refusal(why)),
        };
        let body = Value::Object(body);
        let answered = match call {
            "set_setting" => self.set_setting(&caller, body),
            "promote" => self.promote(&caller, body),
            "roll_back" => self.roll_back(&caller, body),
            "change_release" => self.change_release(&caller, body),
            "decide_stuck" => self.decide_stuck(&caller, body),
            "move_stuck" => self.move_stuck(&caller, body),
            "erase_statement" => self.erase_statement(&caller, body),
            "grant_permission" => self.permission(&caller, body, true),
            "revoke_permission" => self.permission(&caller, body, false),
            "read_trail" => self.read_trail(&caller, body),
            _ => Err((404, refusal("no such call"))),
        };
        self.fed();
        self.watch_storage();
        answered.unwrap_or_else(|refused| refused)
    }

    /// Whether the revocation list names `login`; `Err` where the list can't be read.
    fn revoked(&self, login: &str) -> Result<bool, ()> {
        let text = std::fs::read(&self.revoked).map_err(|_| ())?;
        let revoked: Vec<String> = serde_json::from_slice(&text).map_err(|_| ())?;
        Ok(revoked.iter().any(|r| r == login))
    }

    /// The actor the register of actors lists under `login`, acting in `role`.
    fn caller(&self, login: &str, role: Role) -> Result<Actor, &'static str> {
        if role == Role::Core {
            return Err("Core's own parts never call over the transport");
        }
        let registers = self.deployed.registers.borrow();
        let (party, kind) = registers
            .actors
            .get(login)
            .ok_or("the login is not in the register of actors")?;
        if !registers
            .roles
            .get(login)
            .is_some_and(|roles| roles.contains(&role))
        {
            return Err("the register doesn't list the login in that role");
        }
        Ok(Actor {
            party: Id::new(party.as_str()).ok_or("the login's party is not an identifier")?,
            acts: Id::new(login).ok_or("the login is not an identifier")?,
            role,
            kind: *kind,
        })
    }

    fn now(&self) -> Result<Timestamp, Answered> {
        self.clock
            .now()
            .timestamp()
            .ok_or_else(|| not_done(&AppendFailure::Unavailable))
    }

    fn set_setting(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let SetSetting { setting } = fields(body)?;
        let mut decisions = self.policy.clone();
        let set = self.settings.set(
            &mut self.general,
            &mut decisions,
            &self.clock,
            &mut self.fresh,
            &mut Targets {
                segments: Some(&mut self.segments),
                catalogue: Some(&mut self.catalogue),
                cadences: Some(self.schedule.cadences_mut()),
                arrivals: Some(&mut self.arrivals),
                platform: Some(&mut self.platform),
                reversals: Some(&mut self.reversals),
                readers: Some(&mut self.readers),
            },
            &SettingAsked {
                setting: &setting,
                caller,
                core: &self.core,
            },
        );
        self.bounds = self.settings.bounds(&self.base_bounds);
        Ok(set.map_or_else(
            |e| not_done(&e),
            |effect| done(&json!({ "effect": effect })),
        ))
    }

    fn promote(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let OfVersion { provider, version } = fields(body)?;
        let mut decisions = self.policy.clone();
        let promoted = self.segments.promote(
            &mut self.general,
            &mut decisions,
            &mut Running {
                platform: &mut self.platform,
            },
            &self.clock,
            &mut self.fresh,
            &Promotion {
                provider: &provider,
                version: &version,
                caller,
                core: &self.core,
            },
        );
        Ok(promoted.map_or_else(|e| not_done(&e), |v| done(&json!({ "version": v }))))
    }

    fn roll_back(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let OfVersion { provider, version } = fields(body)?;
        let mut decisions = self.policy.clone();
        let rolled = self.segments.roll_back(
            &mut self.general,
            &mut decisions,
            &mut self.platform,
            &self.clock,
            &mut self.fresh,
            &RollBackAsked {
                provider: &provider,
                version: &version,
                caller,
                core: &self.core,
            },
        );
        Ok(rolled.map_or_else(|e| not_done(&e), |v| done(&json!({ "version": v }))))
    }

    fn change_release(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let ChangeRelease { provider, change } = fields(body)?;
        let change = match &change {
            Change::Accept {
                version,
                statement_key,
            } => ReleaseChange::Accept {
                version,
                statement_key,
            },
            Change::Withdraw { version } => ReleaseChange::Withdraw { version },
            Change::Revoke { version } => ReleaseChange::Revoke { version },
            Change::DeclareExploited { version } => ReleaseChange::DeclareExploited { version },
            Change::MarkStale { version } => ReleaseChange::MarkStale { version },
            Change::Confirm { versions } => ReleaseChange::Confirm { versions },
        };
        let mut decisions = self.policy.clone();
        let changed = self.segments.change_release(
            &mut self.general,
            &mut decisions,
            &mut Judged {
                platform: &mut self.platform,
                judge: &self.catalogue,
            },
            &self.clock,
            &mut self.fresh,
            &ReleaseAsked {
                provider: &provider,
                change,
                caller,
                core: &self.core,
            },
        );
        Ok(changed.map_or_else(|e| not_done(&e), |c| done(&format!("{c:?}"))))
    }

    fn decide_stuck(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let DecideStuck {
            order,
            resolution,
            evidence,
        } = fields(body)?;
        let decided = decide_stuck(&mut Due(self), &order, caller, &resolution, &evidence);
        Ok(decided.map_or_else(|e| not_done(&e), |d| done(&d)))
    }

    fn move_stuck(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let MoveStuck { order, carries_out } = fields(body)?;
        let moved = move_stuck(&mut Due(self), &order, &carries_out, caller);
        Ok(moved.map_or_else(|e| not_done(&e), |m| done(&format!("{m:?}"))))
    }

    fn erase_statement(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let EraseStatement { commitment, reason } = fields(body)?;
        let mut decisions = self.policy.clone();
        let erased = erase_statement(
            &mut self.general,
            &mut decisions,
            &mut Erasing(&self.bound),
            &self.clock,
            &mut self.fresh,
            &Erasure {
                commitment: &commitment,
                reason: &reason,
                caller,
                core: &self.core,
            },
        );
        Ok(erased.map_or_else(
            |e| not_done(&e),
            |e| {
                done(&json!({
                    "effect": e.effect, "result": e.result, "entry": e.entry,
                }))
            },
        ))
    }

    fn permission(
        &mut self,
        caller: &Actor,
        body: Value,
        grant: bool,
    ) -> Result<Answered, Answered> {
        let Permission {
            permission,
            grantee,
            scope,
        } = fields(body)?;
        let change = PermissionChange {
            request: self.fresh.id(),
            permission,
            grantee,
            scope,
            by: caller.clone(),
            at: self.now()?,
        };
        let mut policy = self.policy.clone();
        let decision = if grant {
            policy.grant_permission(&change)
        } else {
            policy.revoke_permission(&change)
        };
        Ok(match decision {
            Ok(decision) if decision.permit().is_some() => done(&decision),
            Ok(decision) => not_done(&decision.outcome),
            Err(e) => not_done(&e),
        })
    }

    fn read_trail(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let ReadTrail { permission } = fields(body)?;
        let asked = TrailRequest {
            request: self.fresh.id(),
            reader: caller.clone(),
            permission,
            at: self.now()?,
        };
        let mut policy = self.policy.clone();
        let log = std::rc::Rc::clone(&self.log);
        Ok(
            match hand_trail(&mut policy, &asked, || log.borrow().entries().to_vec()) {
                Handed::Trail(trail) => {
                    let entries: Vec<Value> = trail
                        .entries
                        .iter()
                        .map(|(receipt, entry)| json!({ "receipt": receipt, "entry": entry }))
                        .collect();
                    done(&json!({ "read": trail.read, "entries": entries }))
                }
                // The same for every reader not handed the trail, whatever the reason.
                Handed::Withheld => (
                    200,
                    serde_json::to_vec(&json!({ "withheld": {} })).unwrap_or_default(),
                ),
            },
        )
    }
}
