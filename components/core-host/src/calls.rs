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
//! The calls, their bodies, answers, errors and permissions are the `operator-transport` contract's
//! (`contracts/operator-transport/`); `tests/operator_transport.rs` fails when this dispatch and that catalogue differ.
//! The table below is the same list in prose.
//!
//! | Call | Body beside `role` | Core's entry point |
//! |---|---|---|
//! | `set_setting` | `setting`, an `OperatorSetting` | `Settings::set` (`T-020-49`) |
//! | `promote`, `roll_back` | `provider`, `version` | `Segments::promote`, `Segments::roll_back` (`T-020-49`) |
//! | `change_release` | `provider`, `change`: one of `accept` (`version`, `statement_key`), `withdraw`, `revoke`, `declare_exploited`, `mark_stale` (`version`), `confirm` (`versions`) | `Segments::change_release` (`T-020-49`) |
//! | `decide_stuck` | `order`, `resolution`, `evidence` | `stuck::decide_stuck` (`T-020-61`) |
//! | `move_stuck` | `order`, `carries_out`, the decide step's decision | `stuck::move_stuck` (`T-020-61`) |
//! | `report_stuck_outcome` | `order`, `carries_out`, `outcome` (`done` or `failed`), `statement` (base64 of a provider's signed statement) | `stuck::report_stuck_outcome` (`T-030-18`) |
//! | `confirm_stuck_outcome`, `decline_stuck_outcome` | `order`, `carries_out`, `report`: `outcome`, `version`, `evidence` (the receipt the report named); `statement` (base64, the caller's own) | `stuck::confirm_stuck_outcome`, `stuck::decline_stuck_outcome` (`T-030-18`) |
//! | `confirm_segment_outcome` | `order`, `segment`, `report`: `outcome`, `version`, `evidence`; `statement` (base64, the caller's own) | `schedule::confirm_reported_outcome` (`AC-6`): another actor than the mover and than the segment's provider, under `ConfirmOutcome` for the caller's own login; done only on the provider's kept answer graded through `CMP-EVIDENCE`; `statement` may be the report's own, the provider's kept answer, for a done only, and then only at grade 1 with the movement into the registered holding account in force of the node the route pays into (else `not_done`: `NoRegisteredAccountToHoldItTo` before any grading or reader question, `Ungraded`, which there can also mean the value went to another address or the account changed since, `NotTheProvidersOwn` or `NotToTheRegisteredAccount`, each named in the call's log line too); once |
//! | `decline_segment_outcome` | as `confirm_segment_outcome` | `schedule::decline_reported_outcome`: another actor than the reporter and than the segment's provider, under `DeclineOutcome`; it settles and frees nothing |
//! | `erase_statement` | `commitment`, `reason` | `erasure::erase_statement` (`T-020-42`) |
//! | `grant_permission`, `revoke_permission` | `permission`, `grantee`, `scope` | policy's `grant_permission`, `revoke_permission` (`T-021-14`) |
//! | `read_trail` | `permission`, where the read rests on one | `trail::hand_trail` (`T-020-55`) |
//! | `list_public_network`, `delist_public_network` | `network`, a `PublicNetwork`: with its listing to list, without to delist | `closing::readers::listing::change_public_network` (`T-020-60`, `T-030-07`) |
//! | `takeover` | `copy` | `takeover::take_over` (`T-031-11`): the providers' state journal taken over on this host's copy, under the operator's own `takeover` permission, recorded before the term's frame is appended |
//! | `release_held` | `order` | `restored::release_held` (`T-030-06`): an order held since the state machine's restore, fed and carried on once released |
//! | `read_advertised_versions` | nothing | policy's `check_read` of `advertised_versions`, then the catalogue (`T-030-08`) |

use std::collections::BTreeSet;

use base64::Engine as _;
use rutent_contracts::core_internal::calls::{AppendFailure, GeneralEntry, Log as _, Reads as _};
use rutent_contracts::core_internal::{
    Actor, Decided, Entry, OperatorSetting, Outcome, PermissionChange, Reads, Receipt, Resolution,
    Role, TimeSource, Token, VerifiedEntry, VerifiedKind, What, When,
};
use rutent_contracts::module_interface::{Digest, DigestAlgorithm, DigestValue};
use rutent_contracts::provider_role::PublicKey;
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_core_audit::measures::trail::{Handed, TrailRequest, hand_trail};
use rutent_core_orch::erasure::{Erasure, erase_statement};
use rutent_core_orch::restored::{Release, release_held};
use rutent_core_orch::rounds::Fresh as _;
use rutent_core_orch::schedule::{
    NotConfirmed, ReportNamed, confirm_reported_outcome, decline_reported_outcome, report_warning,
};
use rutent_core_orch::segments::Promotion;
use rutent_core_orch::segments::lifecycle::{Judged, ReleaseAsked, ReleaseChange};
use rutent_core_orch::segments::roll_back::RollBackAsked;
use rutent_core_orch::settings::{SettingAsked, Targets};
use rutent_core_orch::snapshot::Clock as _;
use rutent_core_orch::stuck::{
    ConfirmedReport, Moved, Resolved, confirm_stuck_outcome, decide_stuck, decline_stuck_outcome,
    move_stuck, report_stuck_outcome,
};
use rutent_core_orch::takeover::{Takeover, take_over};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::CoreHost;
use crate::platform::Running;
use crate::ports::{Due, Erasing};
use crate::transport::refusal;

/// An answer: its status and JSON body.
pub type Answered = (u16, Vec<u8>);

/// The revocation list in force, as the log last recorded it (`T-030-03`, the milestone reviewer's ruling of
/// 2026-12-03): the digest of the list's file, the logins it revokes, and the receipt of its `revocations` entry.
/// Each change of the file's digest is recorded before a call is answered, naming the logins added and removed and the
/// list it follows, so every revocation and every un-revoke leaves its own trace in the log. A revoked login's first
/// refused call under each list in force is recorded too, under a fresh id citing that list; its later refusals under
/// the same list are counted in memory and not recorded, so a revoked login whose certificate is still valid can't
/// grow the log (M1 of the review agent's report on `T-030-03`, the engineer's ruling of 2026-12-03). The log grows
/// only with the list's changes, which come through the deployment's reviewed path, and a restart re-arms nothing: the
/// pairs already recorded are rebuilt from the log. The file changes only through the deployment's reviewed path, never by hand on a host; who
/// revoked is not attributed (a decided `revoke_login` is a later row).
#[derive(Debug, Clone, Default)]
pub(crate) struct Revocations {
    digest: Option<String>,
    logins: BTreeSet<String>,
    receipt: Option<Receipt>,
    /// Each (login, place of the list's `revocations` entry) a `revoked_call` was recorded for.
    refused: BTreeSet<(String, u64)>,
    /// The refusals counted and not recorded, since the host started: a revoked login's calls after its first under
    /// the list in force (for `T-033-02`'s signals).
    unrecorded: u64,
}

impl Revocations {
    /// The list the log holds: its last `revocations` entry, the logins its entries add and remove, in order, and each
    /// (login, list) a refusal was recorded for.
    pub(crate) fn recorded(entries: &[(Receipt, Entry)]) -> Self {
        let mut held = Revocations::default();
        for (receipt, entry) in entries {
            if let Entry::Verified(VerifiedEntry {
                what:
                    What::RevokedCall {
                        login, revocations, ..
                    },
                ..
            }) = entry
            {
                held.refused
                    .insert((login.as_str().to_owned(), u64::from(revocations.index)));
            }
            if let Entry::Verified(VerifiedEntry {
                what:
                    What::Revocations {
                        digest,
                        added,
                        removed,
                        ..
                    },
                ..
            }) = entry
            {
                for login in added {
                    held.logins.insert(login.as_str().to_owned());
                }
                for login in removed {
                    held.logins.remove(login.as_str());
                }
                held.digest = Some(digest.value.as_str().to_owned());
                held.receipt = Some(receipt.clone());
            }
        }
        held
    }
}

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

/// The outcome a report states of a move that was unknown: it moved, or it did not. "Unknown" is no outcome to report.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum ReportedOutcome {
    Done,
    Failed,
}

impl From<ReportedOutcome> for Resolved {
    fn from(outcome: ReportedOutcome) -> Self {
        match outcome {
            ReportedOutcome::Done => Resolved::Done,
            ReportedOutcome::Failed => Resolved::Failed,
        }
    }
}

/// A report of a stuck move's outcome (`T-030-18`): the statement is the standard base64 of a provider's signed
/// statement. The core host never reads it; Core's mover does.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportStuckOutcome {
    order: Id,
    carries_out: Decided,
    outcome: ReportedOutcome,
    statement: String,
}

/// The report a confirmation or a decline names, as its caller read it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedReport {
    outcome: ReportedOutcome,
    version: u64,
    evidence: Receipt,
}

/// A confirmation or a decline of a stuck move's reported outcome (`T-030-18`), on its caller's own statement.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettleStuckOutcome {
    order: Id,
    carries_out: Decided,
    report: NamedReport,
    statement: String,
}

/// The confirmation or the decline of the outcome a stuck segment's mover reported (`AC-6`): the report it names, as its caller read
/// it, and the caller's own statement, standard base64.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmSegmentOutcome {
    order: Id,
    segment: Id,
    report: NamedReport,
    statement: String,
}

/// What a step of settling an unknown move did, as the transport answers it.
fn moved_json(moved: &Moved) -> Value {
    match moved {
        Moved::NotPermitted(answer) => json!({ "not_permitted": format!("{answer:?}") }),
        Moved::AwaitsConfirmation { report } => {
            json!({ "awaits_confirmation": { "report": report } })
        }
        Moved::Declined { report } => json!({ "declined": { "report": report } }),
        Moved::CarriedOut {
            effect,
            resolved,
            result,
        } => json!({ "carried_out": {
            "effect": effect, "resolved": format!("{resolved:?}"), "result": result,
        }}),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseHeld {
    order: Id,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TakeOver {
    copy: Id,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadAdvertisedVersions {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeNetwork {
    network: rutent_contracts::core_internal::PublicNetwork,
}

/// A listing's or delisting's body as it came, its role still in it: read from its bytes, so a key named twice is
/// seen ([`CoreHost::change_network`]).
#[derive(Deserialize)]
struct RawChangeNetwork {
    #[serde(rename = "network")]
    _network: rutent_contracts::core_internal::PublicNetwork,
}

/// Core's entry point for an answer to a segment's report.
type Decide = fn(
    &mut dyn rutent_core_orch::schedule::Ports,
    &Id,
    &Id,
    &Actor,
    ReportNamed<'_>,
    &[u8],
) -> Result<Moved, NotConfirmed>;

/// The log line of a confirmation or a decline of a stuck segment's reported outcome, `call`: who answered (the login the certificate
/// named), which report (its version), of which segment of which order, and what it came to (`AC-6`).
fn confirmation_line(
    call: &str,
    login: &str,
    order: &Id,
    segment: &Id,
    version: u64,
    came_to: &Value,
    warning: Option<&str>,
) -> String {
    let warning = warning.map_or_else(String::new, |w| format!(" (warning: {w})"));
    format!(
        "rutent-core-host: {call} by {login}: report version {version} of segment {} of order {}: {came_to}{warning}",
        segment.as_str(),
        order.as_str()
    )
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
        if self.revocations_in_force().is_err() {
            self.watch_storage();
            return (
                503,
                refusal("the revocation list can't be read or recorded"),
            );
        }
        if self.revocations.logins.contains(login) {
            let recorded = self.record_revoked_call(login, call);
            self.watch_storage();
            return match recorded {
                Ok(()) => (403, refusal("the login is revoked")),
                Err(_) => (503, refusal("the refusal can't be recorded")),
            };
        }
        let raw = body;
        let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(body) else {
            return malformed("the body is not a JSON object");
        };
        // Intake's calls (`T-030-15`): the `intake` contract's bodies, which name no role. The caller acts in the
        // customer's role, which the register must list for its login.
        if crate::intake::CALLS.contains(&call) {
            let caller = match self.caller(login, Role::Customer) {
                Ok(caller) => caller,
                Err(why) => return (403, refusal(why)),
            };
            let answered = self.intake_call(&caller, call, Value::Object(body));
            self.fed();
            self.watch_storage();
            return answered;
        }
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
            "report_stuck_outcome" => self.report_stuck_outcome(&caller, body),
            "confirm_stuck_outcome" => self.settle_stuck_outcome(&caller, body, true),
            "decline_stuck_outcome" => self.settle_stuck_outcome(&caller, body, false),
            "confirm_segment_outcome" => self.answer_segment_report(login, &caller, body, true),
            "decline_segment_outcome" => self.answer_segment_report(login, &caller, body, false),
            "erase_statement" => self.erase_statement(&caller, body),
            "release_held" => self.release_held(&caller, body),
            "takeover" => self.takeover(&caller, body),
            "grant_permission" => self.permission(&caller, body, true),
            "revoke_permission" => self.permission(&caller, body, false),
            "read_trail" => self.read_trail(&caller, body),
            "read_advertised_versions" => self.read_advertised_versions(&caller, body),
            "list_public_network" => self.change_network(
                &caller,
                body,
                raw,
                rutent_contracts::core_internal::CatalogueChange::ListPublicNetwork,
            ),
            "delist_public_network" => self.change_network(
                &caller,
                body,
                raw,
                rutent_contracts::core_internal::CatalogueChange::DelistPublicNetwork,
            ),
            crate::transport::ADMIT_RELEASE => Ok(self.admit_release(&caller, body)),
            "grant" => Ok(self.grant_provider(&caller, body)),
            "advertise" => Ok(self.advertise_provider(&caller, body)),
            _ => Err((404, refusal("no such call"))),
        };
        self.fed();
        self.watch_storage();
        answered.unwrap_or_else(|refused| refused)
    }

    /// Reads the revocation list, and where its digest isn't the one the log holds, records the change: the list's
    /// digest and the logins it adds and removes. `Err` where the list can't be read, names a login that isn't an
    /// identifier, or the change can't be recorded: every call is then refused.
    pub(crate) fn revocations_in_force(&mut self) -> Result<(), AppendFailure> {
        let unreadable = || AppendFailure::Unavailable;
        let bytes = std::fs::read(&self.revoked).map_err(|_| unreadable())?;
        let digest = rutent_prov::module::wire::sha256(&bytes);
        if self.revocations.digest.as_deref() == Some(digest.as_str()) {
            return Ok(());
        }
        let listed: Vec<String> = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
        let listed: BTreeSet<String> = listed.into_iter().collect();
        let ids = |logins: &mut dyn Iterator<Item = &String>| {
            logins
                .map(|l| Id::new(l.as_str()).ok_or_else(unreadable))
                .collect::<Result<Vec<Id>, _>>()
        };
        let added = ids(&mut listed.difference(&self.revocations.logins))?;
        let removed = ids(&mut self.revocations.logins.difference(&listed))?;
        let what = What::Revocations {
            digest: Digest {
                algorithm: DigestAlgorithm::Sha256,
                value: DigestValue::new(digest.clone()).ok_or_else(unreadable)?,
            },
            follows: self.revocations.receipt.clone(),
            added,
            removed,
        };
        let receipt = self.record(what)?;
        self.revocations.digest = Some(digest);
        self.revocations.logins = listed;
        self.revocations.receipt = Some(receipt);
        Ok(())
    }

    /// Records the transport's refusal of `call` for the revoked `login`, citing the list in force: the login's first
    /// under that list. A later one under the same list is counted and not recorded.
    fn record_revoked_call(&mut self, login: &str, call: &str) -> Result<(), AppendFailure> {
        let unrecordable = || AppendFailure::Unavailable;
        let revocations = self.revocations.receipt.clone().ok_or_else(unrecordable)?;
        let pair = (login.to_owned(), u64::from(revocations.index));
        if self.revocations.refused.contains(&pair) {
            self.revocations.unrecorded += 1;
            return Ok(());
        }
        let what = What::RevokedCall {
            refusal: rutent_core_orch::rounds::Fresh::id(&mut self.fresh),
            login: Id::new(login).ok_or_else(unrecordable)?,
            asked: Token::new(call).ok_or_else(unrecordable)?,
            revocations,
        };
        self.record(what)?;
        self.revocations.refused.insert(pair);
        Ok(())
    }

    /// How many calls the transport refused for a revoked login and didn't record, since the host started: each login's
    /// refusals after its first under the list in force (a signal for `T-033-02`).
    pub fn revoked_calls_unrecorded(&self) -> u64 {
        self.revocations.unrecorded
    }

    /// Appends one of the core host's own records, by Core, on Core's clock, observed.
    fn record(&mut self, what: What) -> Result<Receipt, AppendFailure> {
        let at = self
            .clock
            .now()
            .timestamp()
            .ok_or(AppendFailure::Unavailable)?;
        let entry = Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: self.core.clone(),
            what,
            when: When {
                at,
                source: TimeSource::CoreClock,
            },
            outcome: Outcome::Observed {},
        });
        entry.check().map_err(AppendFailure::Refused)?;
        let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
        self.general.append(&entry)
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
                reversals: Some(&mut self.reversals),
                mover: Some(&mut self.mover),
                readers: Some(&mut self.readers),
                tick_period_ms: Some(self.tick.period_ms),
                price_validity_seconds: Some(self.prices.validity_seconds()),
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
        self.module_in_force(provider.as_str());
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
        self.module_in_force(provider.as_str());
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
        let mut releases = crate::releases::Accepting {
            judged: Judged {
                platform: &mut self.platform,
                judge: &self.catalogue,
            },
            accepted: None,
        };
        let changed = self.segments.change_release(
            &mut self.general,
            &mut decisions,
            &mut releases,
            &self.clock,
            &mut self.fresh,
            &mut self.reversals,
            &mut self.mover,
            &mut self.arrivals,
            &ReleaseAsked {
                provider: &provider,
                change,
                caller,
                core: &self.core,
            },
        );
        if let Some(artefact) = releases.accepted.take() {
            self.release_accepted(&artefact);
        }
        self.module_in_force(provider.as_str());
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

    /// The report of an unknown move's outcome (`T-030-18`): Core's entry point decides it by policy, and a permitted
    /// one settles nothing until another actor confirms it.
    fn report_stuck_outcome(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let ReportStuckOutcome {
            order,
            carries_out,
            outcome,
            statement,
        } = fields(body)?;
        let Ok(statement) = base64::engine::general_purpose::STANDARD.decode(statement) else {
            return Err(malformed("the statement is not standard base64"));
        };
        let reported = report_stuck_outcome(
            &mut Due(self),
            &order,
            &carries_out,
            caller,
            outcome.into(),
            &statement,
        );
        Ok(reported.map_or_else(|e| not_done(&e), |m| done(&moved_json(&m))))
    }

    /// The confirmation (`confirm`) or the decline of the report of an unknown move's outcome (`T-030-18`): Core's
    /// entry point decides it by policy, under the actors' parties and logins; this carries the call and nothing more.
    fn settle_stuck_outcome(
        &mut self,
        caller: &Actor,
        body: Value,
        confirm: bool,
    ) -> Result<Answered, Answered> {
        let SettleStuckOutcome {
            order,
            carries_out,
            report,
            statement,
        } = fields(body)?;
        let Ok(statement) = base64::engine::general_purpose::STANDARD.decode(statement) else {
            return Err(malformed("the statement is not standard base64"));
        };
        let named = ConfirmedReport {
            outcome: report.outcome.into(),
            version: report.version,
            evidence: &report.evidence,
        };
        let settled = if confirm {
            confirm_stuck_outcome(
                &mut Due(self),
                &order,
                &carries_out,
                caller,
                named,
                &statement,
            )
        } else {
            decline_stuck_outcome(
                &mut Due(self),
                &order,
                &carries_out,
                caller,
                named,
                &statement,
            )
        };
        Ok(settled.map_or_else(|e| not_done(&e), |m| done(&moved_json(&m))))
    }

    /// The confirmation (`confirm`) or the decline of the outcome a stuck segment's mover reported (`AC-6`): Core's
    /// entry point decides it, by the caller's own login and the `confirm_outcome` or `decline_outcome` policy; this
    /// carries the call, and logs who answered which report.
    fn answer_segment_report(
        &mut self,
        login: &str,
        caller: &Actor,
        body: Value,
        confirm: bool,
    ) -> Result<Answered, Answered> {
        let ConfirmSegmentOutcome {
            order,
            segment,
            report,
            statement,
        } = fields(body)?;
        let Ok(statement) = base64::engine::general_purpose::STANDARD.decode(statement) else {
            return Err(malformed("the statement is not standard base64"));
        };
        let named = ReportNamed {
            outcome: report.outcome.into(),
            version: report.version,
            evidence: &report.evidence,
        };
        // Read before the answer, which ends what is held of the segment where it is taken.
        let warning = report_warning(&mut Due(self), &order, &segment, &report.evidence);
        let (call, decide): (_, Decide) = if confirm {
            ("confirm_segment_outcome", confirm_reported_outcome)
        } else {
            ("decline_segment_outcome", decline_reported_outcome)
        };
        let decided = decide(&mut Due(self), &order, &segment, caller, named, &statement);
        let answered = match &decided {
            Ok(moved) => moved_json(moved),
            Err(why) => json!({ "not_done": format!("{why:?}") }),
        };
        eprintln!(
            "{}",
            confirmation_line(
                call,
                login,
                &order,
                &segment,
                report.version,
                &answered,
                warning
            )
        );
        Ok(decided.map_or_else(|e| not_done(&e), |m| done(&moved_json(&m))))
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

    /// Releases an order held since the state machine's restore (`T-030-06`): decided by policy as the caller's act, the
    /// deployment operator's permission alone; once its result is `done`, intake lets the order run and its inputs are
    /// fed from the log.
    fn release_held(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let ReleaseHeld { order } = fields(body)?;
        let holds = self.intake.restored_holds().clone();
        let mut decisions = self.policy.clone();
        let released = release_held(
            &mut self.general,
            &mut decisions,
            &self.clock,
            &mut self.fresh,
            &holds,
            &Release {
                order: &order,
                caller,
                core: &self.core,
            },
        );
        Ok(match released {
            Ok(released) => {
                self.intake.release_restored(&order);
                self.feed_released(order.as_str());
                done(&json!({
                    "decision": released.decision,
                    "effect": released.effect,
                    "result": released.result,
                }))
            }
            Err(why) => not_done(&why),
        })
    }

    /// Takes the providers' state journal over on this host's copy (`T-031-11`): decided by policy as the caller's own
    /// act, the deployment operator's `takeover` permission alone; the effect is in the log before the journal's term
    /// frame is appended, and the frame names the caller. A refusal, by policy or by the journal, is recorded too.
    fn takeover(&mut self, caller: &Actor, body: Value) -> Result<Answered, Answered> {
        let TakeOver { copy } = fields(body)?;
        // Policy decides first, so no one without the permission learns whether a journal exists or what its copy is
        // called, and what a permitted caller is refused for is recorded: the effect's `failed` result.
        let state = self.state.clone();
        let (old_term, mine) = state
            .as_ref()
            .map_or((1, None), |s| (s.term(), Some(s.copy.clone())));
        let mut decisions = self.policy.clone();
        let mut take = |by: &str| match (&state, &mine) {
            (None, _) => Err("the settings name no state journal".to_owned()),
            (Some(_), Some(mine)) if mine != copy.as_str() => {
                Err("the copy is not this host's".to_owned())
            }
            (Some(state), _) => state.take_over(by).map_err(|e| format!("{e:?}")),
        };
        let took = take_over(
            &mut self.general,
            &mut decisions,
            &self.clock,
            &mut self.fresh,
            &Takeover {
                copy: &copy,
                old_term,
                caller,
                core: &self.core,
            },
            &mut take,
        );
        Ok(match took {
            Ok(took) => done(&json!({
                "decision": took.decision,
                "effect": took.effect,
                "result": took.result,
                "term": took.term,
            })),
            Err(why) => not_done(&why),
        })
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

    /// The protocol version each provider's accepted advertisement is at, and when it was made, for the operator's
    /// cutover runner (`REQ-PRT-4`, `T-030-08`), with the older versions in force and their cutovers. Policy decides
    /// and records the read first (`check_read`, `Reads::AdvertisedVersions`); nothing of the catalogue is looked at
    /// unless it allowed it.
    fn read_advertised_versions(
        &mut self,
        caller: &Actor,
        body: Value,
    ) -> Result<Answered, Answered> {
        let ReadAdvertisedVersions {} = fields(body)?;
        let check = rutent_contracts::core_internal::ReadCheck {
            request: self.fresh.id(),
            reader: caller.clone(),
            reads: Reads::AdvertisedVersions {},
            permission: None,
            at: self.now()?,
        };
        let mut policy = self.policy.clone();
        let answer = match policy.check_read(&check) {
            Ok(answer) if answer.request == check.request => answer,
            Ok(_) | Err(_) => return Err((503, refusal("the read can't be recorded"))),
        };
        if let rutent_contracts::core_internal::ReadOutcome::Refused { class } = answer.outcome {
            return Ok((
                200,
                serde_json::to_vec(&json!({ "not_done": class })).unwrap_or_default(),
            ));
        }
        self.report_watch.read(check.at.unix_nanos());
        let providers: Vec<Value> = self
            .catalogue
            .accepted_advertisements()
            .map(|(provider, advertisement)| {
                json!({
                    "provider": provider,
                    "protocol_version": advertisement.protocol_version,
                    "made_at": advertisement.made_at,
                })
            })
            .collect();
        let older: Vec<Value> = self
            .catalogue
            .older_versions()
            .into_iter()
            .map(|(version, cutover)| json!({ "version": version, "cutover": cutover }))
            .collect();
        Ok(done(&json!({
            "read": answer.receipt,
            "older_versions": older,
            "providers": providers,
        })))
    }

    /// Lists or delists a public network as the operator asks (`T-030-07`; the engineer's ruling of 2026-12-04): Core's
    /// own command, `change_public_network`, which policy decides under the permissions it already checks, recording the
    /// decision, the effect and its result, and which checks the listed reader before the catalogue lists the network.
    /// The answer gives the effect's receipt and where the network stands: `started`, `not_started` (why is the raise's
    /// in the log) or `not_listed`.
    fn change_network(
        &mut self,
        caller: &Actor,
        body: Value,
        raw: &[u8],
        change: rutent_contracts::core_internal::CatalogueChange,
    ) -> Result<Answered, Answered> {
        use rutent_core_orch::closing::readers::Standing;
        use rutent_core_orch::closing::readers::listing::{
            NetworkAsked, NetworkDesk, change_public_network,
        };
        let ChangeNetwork { network } = fields(body)?;
        // The body as it came, read once more: a JSON object may name one key twice, which the reading above collapses
        // to its last, so a listing that spells one route asset twice is refused here, as it is made, and never taken
        // for either spelling.
        if let Err(why) = serde_json::from_slice::<RawChangeNetwork>(raw) {
            return Err(malformed(&format!("the body is not the call's: {why}")));
        }
        let request = self.fresh.id();
        let mut decisions = self.policy.clone();
        let mut channel = rutent_core_orch::notice::Channel {
            notices: &mut self.notices,
            key: &mut self.notice_key,
            transport: &mut self.outbox,
        };
        let changed = change_public_network(
            &mut self.readers,
            &mut NetworkDesk {
                log: &mut self.general,
                decisions: &mut decisions,
                catalogue: &mut self.catalogue,
                clock: &self.clock,
                fresh: &mut self.fresh,
                operator: &mut channel,
                core: &self.core,
                intake: &self.intake,
                exposures: &self.exposures,
                segments: &self.segments,
            },
            &NetworkAsked {
                change,
                network: &network,
                request: &request,
                caller,
            },
        );
        self.log_link_sources();
        Ok(changed.map_or_else(
            |e| not_done(&e),
            |changed| {
                let standing = match changed.standing {
                    Standing::Started => "started",
                    Standing::NotStarted(_) => "not_started",
                    Standing::NotListed => "not_listed",
                };
                done(&json!({ "effect": changed.effect, "standing": standing }))
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The log line of a confirmation names the login that confirmed and the report's version, with the segment, the
    /// order and what it came to (`AC-6`, requirement 7).
    // verifies: REQ-AUZ-4
    #[test]
    fn the_confirmation_line_names_the_confirmer_and_the_report_version() {
        let line = confirmation_line(
            "confirm_segment_outcome",
            "desk-b-login",
            &Id::new("ord-1").unwrap(),
            &Id::new("seg-2").unwrap(),
            3,
            &json!({ "not_permitted": "no grant" }),
            None,
        );
        assert!(line.contains("desk-b-login"), "{line}");
        assert!(line.contains("report version 3"), "{line}");
        assert!(line.contains("seg-2") && line.contains("ord-1"), "{line}");
        assert!(line.contains("no grant"), "{line}");
    }

    /// A confirmation of a report resting on a refusal says so in its line, in the words the confirmer is told.
    // verifies: REQ-AUZ-4, REQ-ORD-1
    #[test]
    fn the_confirmation_line_says_a_refused_repeat_tells_nothing_of_the_original() {
        let line = confirmation_line(
            "confirm_segment_outcome",
            "desk-b-login",
            &Id::new("ord-1").unwrap(),
            &Id::new("seg-2").unwrap(),
            3,
            &json!({ "carried_out": {} }),
            Some(rutent_core_orch::segments::REFUSED_REPEAT),
        );
        assert!(
            line.contains(
                "the provider refused a repeat: that doesn't say what became of the original"
            ),
            "{line}"
        );
    }
}
