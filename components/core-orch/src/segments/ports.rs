//! What the segments reach outside Core's own records: the module platform, the credential proxy's records of use,
//! and the grading of a settled segment's evidence. The assembly gives each; the tests give fakes, or the platform
//! itself with simulated providers.
//!
//! **The platform is carried out on an effect only.** [`Modules::carry_out`] and [`Modules::promote`] take the
//! [`Effect`] they carry out, whose entry the log admitted only on a permit, so `CMP-CORE-AUTHZ`'s scan of Core's
//! entry points holds them to a decision (`REQ-AUZ-1`). Neither is named after a platform method the scan watches,
//! and the one implementation for [`Platform`] passes its effect on to nothing: holding it is the rule.

use rutent_contracts::core_internal::calls::{AppendFailure, Log, Operator};
use rutent_contracts::core_internal::{
    About, Action, Actor, Effect, Entry, Outcome, Receipt, Resolution, RouteEnd, TimeSource,
    VerifiedEntry, VerifiedKind, What, When,
};
use rutent_contracts::module_interface::{Identifier, PlatformRefusal};
use rutent_contracts::provider_role::{EvidenceGrade, Operation, Statement};
use rutent_contracts::router_api::{
    DecisionRecord, FeeFormula, Id, Operation as RouterOperation, PositiveAmount, Timestamp,
};
use rutent_prov::catalogue::Instant;
use rutent_prov::module::lifecycle::{LifecycleRefusal, SegmentRecord};
use rutent_prov::module::platform::{Platform, World};
use rutent_prov::module::types::{Events, Handled};
use rutent_prov::proxy::{CredentialProxy, Resolver, RouteNotNamed, Use};

use rutent_evidence::{Refusal as EvidenceRefusal, Unmatched};

use crate::rounds::Fresh;
use crate::snapshot::Clock;

/// What a provider's module gave back for one operation Core carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answered {
    /// The result, as the platform passed it on: the bytes Core judges, keeps and logs.
    Bytes(Vec<u8>),
    /// The platform refused it. `OutcomeUnknown` once the module passed something out; any other refusal, before.
    Refused(PlatformRefusal),
}

/// The module platform, as the segments use it (`T-013-06`, `T-014-04`).
pub trait Modules {
    /// Whether `provider`'s releases are held out of force until the operator confirms them, after an unclean end
    /// (`Platform::awaiting_confirmation`, `T-013-11`): the platform's own unconfirmed set, which refuses to begin
    /// any segment of it. Core asks before a segment is handed over, never after a refusal. The default answers that
    /// nothing is held, for a platform with no such state.
    fn releases_held(&self, provider: &Id) -> bool {
        let _ = provider;
        false
    }

    /// Begins the segment of `transaction` at `provider`, answering the version it runs on
    /// (`Platform::begin_segment`).
    fn begin_segment(
        &mut self,
        provider: &Id,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal>;

    /// Names, in `transaction`, the calls the operation at `at` of `record`'s chosen candidate makes, against
    /// `segment` (`RouteCalls::name_segment`, `REQ-MDL-21`).
    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed>;

    /// Hands `operation`, the operation `effect` permits, to `provider`'s module (`Platform::handle`).
    fn carry_out(
        &mut self,
        effect: &Effect,
        provider: &Id,
        operation: &Statement<Operation>,
    ) -> Answered;

    /// Asks `provider`'s module where the segment of `about` stands, as `effect` (the permitted `ask_status`) lets,
    /// under `asking`, the fresh transaction of Core's own question (`REQ-ORD-1`, `T-020-27`). The answer is the
    /// provider's own statement about `about`'s transaction, kept as such and moving nothing (`INV-4`). The
    /// default answers that the module handles no such query, so nothing comes back and a late status is never
    /// taken from a platform that can't ask for one; the production platform answers it ([`Platform::status`],
    /// `T-013-11`), whose question Core holds the answer to with `check_status_answer`, since the platform checks the
    /// answer's shape, transaction and signer and not its `about` (`T-020-47`).
    fn status(
        &mut self,
        effect: &Effect,
        provider: &Id,
        asking: &Id,
        about: &Statement<Operation>,
    ) -> Answered {
        let _ = (effect, provider, asking, about);
        Answered::Refused(PlatformRefusal::NotHandled)
    }

    /// The longest an operation may take on this platform: the bound an answer is judged within from its question's time
    /// (`T-020-67`). The platform's own default unless the deployment's differs.
    fn operation_deadline(&self) -> std::time::Duration {
        rutent_prov::module::platform::OPERATION_DEADLINE
    }

    /// Hands the module of `provider` `question`, the operator's question of its record of a private node, in its
    /// envelope signed with the operator key, as `effect` (the permitted `read_node_record`) lets (`REQ-ORD-41`,
    /// `REQ-AUZ-1`, `T-020-58`). The question moves nothing; Core holds the answer to it with
    /// `closing::publishers::taken`. The default answers that the module handles no such question, so no record comes
    /// back and the node's books say nothing; the production platform answers it ([`Platform::handle`]).
    fn ask_for_record(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        let _ = (effect, provider, question);
        Answered::Refused(PlatformRefusal::NotHandled)
    }

    /// Hands the module of `provider` `question`, the operator's question of a holding account's balance, in its envelope
    /// signed with the operator key, as `effect` (the permitted `read_holding_balance`) lets (`REQ-AUD-15`, `REQ-AUZ-1`,
    /// `T-020-63`). The question moves nothing; Core takes the answer only as the balance of the account asked about
    /// (`schedule`'s holding check). The default answers that the module handles no such question, so no balance comes
    /// back and the account is raised as not read; the production platform answers it ([`Platform::handle`]).
    fn ask_for_balance(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        let _ = (effect, provider, question);
        Answered::Refused(PlatformRefusal::NotHandled)
    }

    /// Carries out again the operation of `transaction`, which `provider`'s platform handed over and got no answer to, as
    /// `effect` (the permitted `repeat_operation`) lets (`REQ-CAT-10`, `AC-5`, `T-020-63`). It may be that move's first
    /// carrying-out, so the platform takes it only on an effect. The provider's answer stays with the platform as a late
    /// answer until Core has kept it. The default answers that the module handles no such repeat; the production platform
    /// answers it ([`Platform::repeat_operation`]).
    fn repeat_operation(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        let _ = (effect, provider, transaction);
        Answered::Refused(PlatformRefusal::NotHandled)
    }

    /// Whether [`Modules::repeat_operation`] would run the module for `transaction` now, asked before a repeat is
    /// decided: it runs nothing and writes nothing. The default answers no, as its default repeat handles none; the
    /// production platform answers it ([`Platform::would_repeat`]).
    fn would_repeat(&mut self, provider: &Id, transaction: &Id) -> bool {
        let _ = (provider, transaction);
        false
    }

    /// Hands over the answer the platform recorded for `provider`'s operation of `transaction`, as `effect` (the permitted
    /// `read_recorded_answer`) lets (`INV-8`, `NFR-6`, `T-020-61` item 10): where Core recorded the move's effect and lost
    /// its answer in a stop, at a provider that declares neither a status query nor a safe repeat. Nothing is handed
    /// over again and nothing moves. The default answers that the platform holds no such record, so the segment waits for
    /// the stuck check; the production platform answers it ([`Platform::recorded_answer`]).
    fn recorded_answer(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        let _ = (effect, provider, transaction);
        Answered::Refused(PlatformRefusal::NotHandled)
    }

    /// What the platform saw since it was last asked (`Platform::take_events`).
    fn take_events(&mut self) -> Events;

    /// Ends the segment of `transaction`, handing over its record (`Platform::end_segment`).
    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord>;

    /// Ends `transaction`'s route: no call is named in it any more (`RouteCalls::end`).
    fn end_calls(&mut self, transaction: &Identifier);

    /// The provider's staged version, if one is (`Lifecycle::staged`).
    fn staged(&self, provider: &Id) -> Option<String>;

    /// Puts the provider's staged release in force, by `by` at `at`, as `effect` permits (`Platform::promote`).
    fn promote(
        &mut self,
        effect: &Effect,
        provider: &Id,
        by: &Id,
        at: Instant,
    ) -> Result<String, LifecycleRefusal>;
}

/// What differed between an operation Core was about to carry out and the effect that permits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Difference {
    /// The effect's action isn't one that carries an operation out.
    NotAnActionThatCarriesOut {
        /// The action's kind, as the log names it.
        action: String,
    },
    /// The provider the operation is handed to isn't the one the action names.
    Provider {
        /// The provider the action names.
        permitted: String,
        /// The provider the call gave.
        given: String,
    },
    /// The provider the operation itself names isn't the one the action names.
    OperationsProvider {
        /// The provider the action names.
        permitted: String,
        /// The provider the operation names.
        named: String,
    },
    /// The operation is of a kind the action doesn't permit.
    Kind {
        /// The kinds the action permits.
        permitted: String,
        /// The kind the operation is of.
        named: String,
    },
    /// The operation's transaction isn't the one the action names.
    Transaction {
        /// The transaction the action names.
        permitted: String,
        /// The transaction the operation names.
        named: String,
    },
    /// The operation's amount isn't the one the action names.
    Amount {
        /// The amount the action names.
        permitted: String,
        /// The amount the operation names.
        named: String,
    },
    /// The action names no transaction or amount: it was recorded before it named them, so it permits no operation to
    /// be carried out.
    NamesNoOperation,
}

impl core::fmt::Display for Difference {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Difference::NotAnActionThatCarriesOut { action } => {
                write!(f, "the effect's action, {action}, carries no operation out")
            }
            Difference::Provider { permitted, given } => {
                write!(
                    f,
                    "provider: the effect permits {permitted}, the call gave {given}"
                )
            }
            Difference::OperationsProvider { permitted, named } => {
                write!(
                    f,
                    "provider: the effect permits {permitted}, the operation names {named}"
                )
            }
            Difference::Kind { permitted, named } => {
                write!(
                    f,
                    "kind: the effect permits {permitted}, the operation is a {named}"
                )
            }
            Difference::Amount { permitted, named } => {
                write!(
                    f,
                    "amount: the effect permits {permitted}, the operation names {named}"
                )
            }
            Difference::NamesNoOperation => {
                write!(
                    f,
                    "the effect's action names no transaction or amount, so it permits no operation"
                )
            }
            Difference::Transaction { permitted, named } => {
                write!(
                    f,
                    "transaction: the effect permits {permitted}, the operation names {named}"
                )
            }
        }
    }
}

/// An operation that isn't the one its effect permits, with the order and segment the effect names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTheOneItPermits {
    /// The order the effect's action names.
    pub order: Option<Id>,
    /// The segment the effect's action names, where it names one.
    pub segment: Option<Id>,
    /// What differed.
    pub differs: Difference,
}

/// What an action that carries an operation out permits, and the provider, transaction and amount it names.
struct Permits {
    order: Option<Id>,
    segment: Option<Id>,
    provider: Id,
    kinds: &'static [&'static str],
    /// How the action names the operation's transaction (and amount).
    naming: Naming,
}

/// How an action names the operation's transaction and amount.
enum Naming {
    /// A move's or a reversal's action names them, or, recorded before it did, names none and permits none.
    Optionally {
        transaction: Option<Id>,
        amount: Option<PositiveAmount>,
    },
    /// The action names the transaction, and no amount.
    Transaction(Id),
}

/// What `action` permits a call to carry out, or `None` for an action that carries no operation out. A segment's move
/// is one of the four kinds that move value, under the transaction and for the amount its action names; a reversal's is
/// the reversal, the same; a stuck order's delivery is a deposit at the provider and under the transaction its decide
/// step named (`REQ-AUZ-4`); a private node's record is read by the inner segments query, and a holding balance by the
/// holding balance question, each under the transaction its action names. A hand-on's own moves don't pass through here.
fn permits(action: &Action) -> Option<Permits> {
    match action {
        Action::MoveValue {
            order,
            segment,
            provider,
            transaction,
            amount,
            ..
        } => Some(Permits {
            order: Some(order.clone()),
            segment: Some(segment.clone()),
            provider: provider.clone(),
            kinds: &["withdrawal", "deposit", "transfer", "conversion"],
            naming: Naming::Optionally {
                transaction: transaction.clone(),
                amount: amount.clone(),
            },
        }),
        Action::AskReversal {
            order,
            segment,
            provider,
            transaction,
            amount,
        } => Some(Permits {
            order: Some(order.clone()),
            segment: Some(segment.clone()),
            provider: provider.clone(),
            kinds: &["reversal"],
            naming: Naming::Optionally {
                transaction: transaction.clone(),
                amount: amount.clone(),
            },
        }),
        Action::ResolveStuck {
            order,
            resolution: Resolution::Deliver { by, .. },
            transaction,
            ..
        } => Some(Permits {
            order: Some(order.clone()),
            segment: None,
            provider: by.clone(),
            kinds: &["deposit"],
            naming: Naming::Transaction(transaction.clone()),
        }),
        Action::ReadNodeRecord {
            order,
            segment,
            provider,
            transaction,
            ..
        } => Some(Permits {
            order: Some(order.clone()),
            segment: Some(segment.clone()),
            provider: provider.clone(),
            kinds: &["inner_segments_query"],
            naming: Naming::Transaction(transaction.clone()),
        }),
        Action::ReadHoldingBalance {
            provider,
            transaction,
            ..
        } => Some(Permits {
            order: None,
            segment: None,
            provider: provider.clone(),
            kinds: &["holding_balance"],
            naming: Naming::Transaction(transaction.clone()),
        }),
        _ => None,
    }
}

/// The kind an action is logged as, for a line that names it.
fn action_kind(action: &Action) -> String {
    serde_json::to_value(action)
        .ok()
        .and_then(|v| v["kind"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "an action".to_owned())
}

/// Whether `operation`, to be handed to `provider`, is the one `effect` permits, and what differs where it isn't: the
/// provider (the call's and the operation's own), the operation's kind, and its transaction and amount where the
/// action names them. An effect whose action carries no operation out permits none (`INV-7`, `REQ-AUZ-1`).
///
/// What the permit pins is the provider, the kind, the transaction and the amount, and no more: not the operation's
/// destination account, asset, node or session. A call that reads (a private node's record, a holding balance) pins
/// its provider, kind and transaction, not the `node`, `about` or `asset` it asks of; the late status question pins
/// the provider and transaction, and the platform answers it from its own record of that transaction. So "names the
/// operation" is not "pins the whole statement".
pub fn not_permitted(
    effect: &Effect,
    provider: &Id,
    operation: &Statement<Operation>,
) -> Option<NotTheOneItPermits> {
    let Some(permitted) = permits(&effect.action) else {
        let named = |field: &str| {
            serde_json::to_value(&effect.action)
                .ok()
                .and_then(|v| v[field].as_str().map(str::to_owned))
                .and_then(Id::new)
        };
        return Some(NotTheOneItPermits {
            order: named("order"),
            segment: named("segment"),
            differs: Difference::NotAnActionThatCarriesOut {
                action: action_kind(&effect.action),
            },
        });
    };
    let found = |differs| {
        Some(NotTheOneItPermits {
            order: permitted.order.clone(),
            segment: permitted.segment.clone(),
            differs,
        })
    };
    if provider != &permitted.provider {
        return found(Difference::Provider {
            permitted: permitted.provider.as_str().to_owned(),
            given: provider.as_str().to_owned(),
        });
    }
    let sent = serde_json::to_value(&operation.statement).unwrap_or(serde_json::Value::Null);
    let text = |field: &str| sent[field].as_str().unwrap_or_default().to_owned();
    let (kind, named, transaction, amount) = (
        text("kind"),
        text("provider"),
        text("transaction"),
        text("amount"),
    );
    if !permitted.kinds.contains(&kind.as_str()) {
        return found(Difference::Kind {
            permitted: permitted.kinds.join(" or "),
            named: kind,
        });
    }
    if named != permitted.provider.as_str() {
        return found(Difference::OperationsProvider {
            permitted: permitted.provider.as_str().to_owned(),
            named,
        });
    }
    let (wanted, wanted_amount) = match &permitted.naming {
        Naming::Transaction(transaction) => (transaction.clone(), None),
        Naming::Optionally {
            transaction: Some(transaction),
            amount: Some(amount),
        } => (transaction.clone(), Some(amount.clone())),
        // Recorded before the action named its operation: it permits none to be carried out.
        Naming::Optionally { .. } => return found(Difference::NamesNoOperation),
    };
    if transaction != wanted.as_str() {
        return found(Difference::Transaction {
            permitted: wanted.as_str().to_owned(),
            named: transaction,
        });
    }
    // Both amounts as one `PositiveAmount`, compared as values: the operation's text must itself be one, so a text no
    // permit could name (zero, a leading zero, a sign) differs as well.
    if let Some(wanted) = wanted_amount
        && PositiveAmount::new(amount.as_str()).as_ref() != Some(&wanted)
    {
        return found(Difference::Amount {
            permitted: wanted.amount().as_str().to_owned(),
            named: amount,
        });
    }
    None
}

/// The three questions that name only a provider and a transaction: Core's late status question, a repeat of a
/// segment's own operation, and the read of the answer the platform recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// The late status question (`ask_status`), under its own fresh transaction.
    Status,
    /// A repeat of the segment's own operation (`repeat_operation`).
    Repeat,
    /// The read of the recorded answer (`read_recorded_answer`).
    Recorded,
}

/// Whether the question `asks`, put to `provider` under `transaction`, is the one `effect` permits, and what differs
/// where it isn't (`INV-7`).
pub fn not_permitted_asking(
    effect: &Effect,
    provider: &Id,
    transaction: &Id,
    asks: Asks,
) -> Option<NotTheOneItPermits> {
    let (order, segment, permitted_provider, permitted_transaction) = match (&effect.action, asks) {
        (
            Action::AskStatus {
                order,
                segment,
                provider,
                transaction,
            },
            Asks::Status,
        )
        | (
            Action::RepeatOperation {
                order,
                segment,
                provider,
                transaction,
            },
            Asks::Repeat,
        )
        | (
            Action::ReadRecordedAnswer {
                order,
                segment,
                provider,
                transaction,
            },
            Asks::Recorded,
        ) => (order, segment, provider, transaction),
        (action, _) => {
            let named = |field: &str| {
                serde_json::to_value(action)
                    .ok()
                    .and_then(|v| v[field].as_str().map(str::to_owned))
                    .and_then(Id::new)
            };
            return Some(NotTheOneItPermits {
                order: named("order"),
                segment: named("segment"),
                differs: Difference::NotAnActionThatCarriesOut {
                    action: action_kind(action),
                },
            });
        }
    };
    let found = |differs| {
        Some(NotTheOneItPermits {
            order: Some(order.clone()),
            segment: Some(segment.clone()),
            differs,
        })
    };
    if provider != permitted_provider {
        return found(Difference::Provider {
            permitted: permitted_provider.as_str().to_owned(),
            given: provider.as_str().to_owned(),
        });
    }
    if transaction != permitted_transaction {
        return found(Difference::Transaction {
            permitted: permitted_transaction.as_str().to_owned(),
            named: transaction.as_str().to_owned(),
        });
    }
    None
}

/// Answers the refusal that says nothing moved where `found` says the call isn't the one its effect permits, and
/// otherwise asks the platform through `then`, which is never called for a call that differs.
///
/// The parameter is `then`, not `handle`: the authorisation scan reads a function parameter named `handle` as a
/// carrier (`Handled` is what a module's call answers), and a closure here that is only a continuation is not one.
pub(crate) fn unless_not_permitted(
    found: Option<NotTheOneItPermits>,
    then: impl FnOnce() -> Answered,
) -> Answered {
    if found.is_some() {
        return Answered::Refused(PlatformRefusal::NotPermitted);
    }
    then()
}

/// Hands `operation` over through `handle` only where `effect` permits it, and answers a refusal that says nothing
/// moved where it doesn't, with the platform never asked (`INV-7`): the check is before the platform, so a caller that
/// passes another operation under a valid effect has nothing sent. Nothing is recorded here; the host writes the line
/// that names what differed.
pub(crate) fn carry_out_permitted(
    effect: &Effect,
    provider: &Id,
    operation: &Statement<Operation>,
    handle: impl FnOnce(&Id, &Statement<Operation>) -> Handled,
) -> Answered {
    unless_not_permitted(not_permitted(effect, provider, operation), || {
        match handle(provider, operation) {
            // The module answered, so it may have moved value: an answer that can't be kept is no answer, and its
            // outcome is unknown, never a refusal that would say nothing moved.
            Handled::Answered(result) => match serde_json::to_vec(&*result) {
                Ok(bytes) => Answered::Bytes(bytes),
                Err(_) => Answered::Refused(PlatformRefusal::OutcomeUnknown),
            },
            Handled::Refused(refusal) => Answered::Refused(refusal),
        }
    })
}

impl<W: World> Modules for Platform<W> {
    fn releases_held(&self, provider: &Id) -> bool {
        self.awaiting_confirmation(provider.as_str()).is_some()
    }

    fn operation_deadline(&self) -> std::time::Duration {
        Platform::deadline(self)
    }

    fn begin_segment(
        &mut self,
        provider: &Id,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal> {
        Platform::begin_segment(self, provider.as_str(), transaction)
    }

    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed> {
        self.routes.name_segment(transaction, record, at, segment)
    }

    fn carry_out(
        &mut self,
        effect: &Effect,
        provider: &Id,
        operation: &Statement<Operation>,
    ) -> Answered {
        carry_out_permitted(effect, provider, operation, |provider, operation| {
            Platform::handle(self, provider.as_str(), operation)
        })
    }

    fn status(
        &mut self,
        effect: &Effect,
        provider: &Id,
        asking: &Id,
        about: &Statement<Operation>,
    ) -> Answered {
        let found = not_permitted_asking(effect, provider, asking, Asks::Status);
        unless_not_permitted(found, || {
            let Some(asking) = Identifier::new(asking.as_str()) else {
                return Answered::Refused(PlatformRefusal::NotHandled);
            };
            match Platform::status(self, provider.as_str(), &asking, about) {
                Handled::Answered(result) => serde_json::to_vec(&*result).map_or(
                    Answered::Refused(PlatformRefusal::OutcomeUnknown),
                    Answered::Bytes,
                ),
                Handled::Refused(refusal) => Answered::Refused(refusal),
            }
        })
    }

    fn ask_for_record(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        let found = not_permitted(effect, provider, question);
        unless_not_permitted(found, || {
            match Platform::handle(self, provider.as_str(), question) {
                Handled::Answered(result) => serde_json::to_vec(&*result).map_or(
                    Answered::Refused(PlatformRefusal::OutcomeUnknown),
                    Answered::Bytes,
                ),
                Handled::Refused(refusal) => Answered::Refused(refusal),
            }
        })
    }

    fn ask_for_balance(
        &mut self,
        effect: &Effect,
        provider: &Id,
        question: &Statement<Operation>,
    ) -> Answered {
        let found = not_permitted(effect, provider, question);
        unless_not_permitted(found, || {
            match Platform::handle(self, provider.as_str(), question) {
                Handled::Answered(result) => serde_json::to_vec(&*result).map_or(
                    Answered::Refused(PlatformRefusal::OutcomeUnknown),
                    Answered::Bytes,
                ),
                Handled::Refused(refusal) => Answered::Refused(refusal),
            }
        })
    }

    fn repeat_operation(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        let found = not_permitted_asking(effect, provider, transaction, Asks::Repeat);
        unless_not_permitted(found, || {
            match Platform::repeat_operation(self, provider.as_str(), transaction.as_str()) {
                Handled::Answered(result) => serde_json::to_vec(&*result).map_or(
                    Answered::Refused(PlatformRefusal::OutcomeUnknown),
                    Answered::Bytes,
                ),
                Handled::Refused(refusal) => Answered::Refused(refusal),
            }
        })
    }

    fn would_repeat(&mut self, provider: &Id, transaction: &Id) -> bool {
        Platform::would_repeat(self, provider.as_str(), transaction.as_str())
    }

    fn recorded_answer(&mut self, effect: &Effect, provider: &Id, transaction: &Id) -> Answered {
        let found = not_permitted_asking(effect, provider, transaction, Asks::Recorded);
        unless_not_permitted(found, || {
            match Platform::recorded_answer(self, provider.as_str(), transaction.as_str()) {
                Handled::Answered(result) => serde_json::to_vec(&*result).map_or(
                    Answered::Refused(PlatformRefusal::OutcomeUnknown),
                    Answered::Bytes,
                ),
                Handled::Refused(refusal) => Answered::Refused(refusal),
            }
        })
    }

    fn take_events(&mut self) -> Events {
        Platform::take_events(self)
    }

    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord> {
        Platform::end_segment(self, transaction.as_str())
    }

    fn end_calls(&mut self, transaction: &Identifier) {
        self.routes.end(transaction);
    }

    fn staged(&self, provider: &Id) -> Option<String> {
        self.lifecycle()
            .staged(provider.as_str())
            .map(str::to_owned)
    }

    fn promote(
        &mut self,
        effect: &Effect,
        provider: &Id,
        by: &Id,
        at: Instant,
    ) -> Result<String, LifecycleRefusal> {
        let _permitted = effect;
        Platform::promote(self, provider.as_str(), by.as_str(), at)
    }
}

/// The credential proxy's records of use, each with its transaction (`REQ-MDL-6`).
pub trait Uses {
    /// The records of every use since they were last taken, oldest first (`CredentialProxy::take_uses`).
    fn take_uses(&mut self) -> Vec<Use>;
}

impl<R: Resolver> Uses for CredentialProxy<R> {
    fn take_uses(&mut self) -> Vec<Use> {
        CredentialProxy::take_uses(self)
    }
}

/// No proxy: a world that resolves nothing through one, as the simulated providers' does, records no use.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProxy;

impl Uses for NoProxy {
    fn take_uses(&mut self) -> Vec<Use> {
        Vec::new()
    }
}

/// A settled segment whose evidence is to be graded: what `segment_settled` cites, and everything the grading reads
/// of the segment and its part.
#[derive(Debug, Clone, Copy)]
pub struct ToGrade<'a> {
    /// The id the evidence takes, which `segment_settled` cites.
    pub evidence: &'a Id,
    /// The order.
    pub order: &'a Id,
    /// The part.
    pub part: &'a Id,
    /// The segment.
    pub segment: &'a Id,
    /// The segment's provider, whose result it is.
    pub provider: &'a Id,
    /// The transaction the segment ran under.
    pub transaction: &'a Id,
    /// The receipt of the result's stated entry.
    pub result: &'a Receipt,
    /// The result's bytes, as received: a result that counted (`judge`).
    pub bytes: &'a [u8],
    /// The part's operations, as the router chose them, in the route's order.
    pub operations: &'a [RouterOperation],
    /// The operator's fee formula the route was chosen under (`REQ-QTE-2`).
    pub operator_fee: &'a FeeFormula,
    /// The segment's place in the part.
    pub place: usize,
    /// The id of each of the part's segments, in the route's order.
    pub segments: &'a [Id],
    /// What the route ends at: its one destination (`DEC-13`).
    pub end: &'a RouteEnd,
    /// What the result says the segment gave out at its destination, its charge within it where its tuple reports
    /// gross.
    pub amount_out: &'a str,
    /// What arrives by the segment, net of its charge: what the network moves out of a final deposit, and what the
    /// operator's fee is figured on, as the quote figures it. The `amount_out` under `net`; under `gross`, that less the
    /// charge, as `judge` counts it.
    pub arrives: &'a str,
    /// Core, which writes the entry.
    pub core: &'a Actor,
    /// The operator, to whom the operator's fee is attributed.
    pub operator: &'a Actor,
    /// When, by Core's clock.
    pub at: &'a Timestamp,
    /// The statements the grading asked to have kept ([`Grading::statements`]), appended before it grades, with the
    /// receipt of each.
    pub kept: &'a [Kept],
    /// The transactions of the reversals Core carried out for the order: a private node's record that lists one is
    /// the order's own (`REQ-ORD-41`).
    pub reversals: &'a [Id],
}

/// A statement a grading read and cites: kept and appended, about its order and, where it names one, its node, before
/// the evidence that cites it is built (`T-020-32`). A receipt isn't known before the log gives it, so the grading
/// asks, the segments append, and the grading cites what came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToKeep {
    /// What the grading finds the statement by in [`ToGrade::kept`].
    pub key: String,
    /// The statement's bytes, as its maker signed them.
    pub bytes: Vec<u8>,
    /// What it is about: its order, and a private node's record its node alone.
    pub about: About,
}

/// A statement the grading asked to have kept, and the receipt of its entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The key it was asked under.
    pub key: String,
    /// Its entry's receipt.
    pub receipt: Receipt,
}

/// Why a segment's evidence doesn't settle it yet. The segment stays in flight, held, and is graded again on the
/// next run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Short {
    /// A part's final deposit has no final public record of its movement to the route's destination, or, at a
    /// private rail, none of the movement into the private node: a statement alone closes no order (`REQ-ORD-33`).
    NoPublicRecord(Option<Unmatched>),
    /// The final deposit's public movement already evidences another order's segment: one movement evidences one
    /// segment (`REQ-ORD-38`), so it closes neither a second time.
    MovementShared,
    /// A part's final deposit into a private rail, from a node with no holding account in force: Core knows no sender
    /// to hold a movement to, so it closes on none until there is one (`REQ-ORD-33`, `REQ-CAT-23`).
    NoSourceAccount,
    /// The result can't be read for its settlement and evidence.
    Unreadable,
    /// `CMP-EVIDENCE` refused the outcome's evidence: a claim above the provider's declared grade, or one movement or
    /// receipt backing two pieces.
    Refused(EvidenceRefusal),
    /// The network's reader service is unreadable now (`T-020-60`, ADR-0007 as amended): Core reads nothing it can
    /// settle on, so the segment doesn't settle yet. It appends no `evidence` entry, isn't graded down to its
    /// provider's word, and its movement isn't counted as not found; the next pass asks again, and the stuck watch
    /// times a segment that stays unreadable (`INV-3`, `REQ-ORD-29`).
    ReaderUnreadable {
        /// The network whose reader was asked.
        network: String,
        /// Why it can't be read.
        why: crate::closing::Unreadable,
    },
    /// The listing of the network the segment's public movement is on names no spelling of the route asset Core would
    /// match it by (the network listing's `assets`): Core asks the network's reader nothing, never a guess at the
    /// token and never a provider's word for it, so nothing is graded and the segment waits, its reason told to the
    /// operator, until a later listing of the network spells the asset.
    NoSpelling {
        /// The network: a listed network's name, an identifier.
        network: String,
        /// The route's asset id that has no spelling there: held to an identifier before the spelling is looked up, so
        /// it holds no space, `=` or line break.
        asset: String,
    },
}

/// What grading answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Graded {
    /// The segment settles on `cites`, the id of the first `evidence` entry among `entries`, which are appended in
    /// order, each once, before `segment_settled` (graded evidence, saying whose each is; any replay).
    Settles {
        /// The evidence `segment_settled` cites.
        cites: Id,
        /// The entries to record.
        entries: Vec<Entry>,
    },
    /// It doesn't settle yet.
    Waits(Short),
}

/// The grading of a settled segment's evidence through `CMP-EVIDENCE` (`T-020-09`'s `closing::Evidenced`): it
/// answers the entries the segment's `segment_settled` rests on, or why it doesn't settle yet. It appends nothing
/// itself: the segments append what it answers, each entry once, and grade a segment again only while it waits.
pub trait Grading {
    /// The private nodes' records the grading of `settled` reads, each of a provider of the node's publisher: what the
    /// segments ask for, decided and taken as an effect each (`read_node_record`, `REQ-ORD-41`, `T-020-58`), each time
    /// the segment is graded, so what the grading reads is what the providers state now. None unless a grading says
    /// otherwise.
    fn records_wanted(&mut self, settled: &ToGrade<'_>) -> Vec<RecordWanted> {
        let _ = settled;
        Vec::new()
    }

    /// What came back of a record `wanted`: the question as put and the answer as received, or `None` where nothing
    /// came back. Whether the answer was taken as a record: where it wasn't, the read is tried again when the segment is
    /// graded again (at the retry cadence, and no more than [`MAX_RECORD_TRIES`](super::MAX_RECORD_TRIES) times,
    /// `T-020-67`), and a read that came to nothing changes nothing the grading holds. `received` is Core's time when the
    /// answer came: the time it is judged at, as far as the question's own deadline allows.
    fn record_read(
        &mut self,
        order: &Id,
        wanted: &RecordWanted,
        answer: Option<(&Statement<Operation>, &[u8])>,
        received: &Timestamp,
    ) -> bool {
        let _ = (order, wanted, answer, received);
        true
    }

    /// The statements the grading reads and will cite, for the segments to keep and append before they grade
    /// `settled`, each once however often it is tried; their receipts come back in [`ToGrade::kept`]. None unless a
    /// grading says otherwise.
    fn statements(&mut self, settled: &ToGrade<'_>) -> Vec<ToKeep> {
        let _ = settled;
        Vec::new()
    }

    /// Grades the evidence of `settled`.
    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded;

    /// Whether a part ending in `deposit` could close at all: whether its destination has a public record this
    /// grading reads, or is a rail declared private, which closes on the movement into it (`REQ-ORD-33`). A part
    /// that couldn't isn't routed. Every grading can, unless it says otherwise.
    fn can_close(&self, deposit: &RouterOperation) -> bool {
        let _ = deposit;
        true
    }

    /// The receipts of the entries `Graded::Settles` answered for `settled`, in the order it answered them, once the
    /// segments appended them: what a grading that raises a difference to cite one of its entries needs (`T-020-22`).
    /// Called again, with the same receipts, where the segment's settling is run again.
    fn recorded(&mut self, settled: &ToGrade<'_>, receipts: &[Receipt]) {
        let _ = (settled, receipts);
    }

    /// The stuck watch declared `segment` of `order`: it has waited past its time (`REQ-ORD-29`). A grading that holds
    /// something to raise only once a segment has waited that long raises it at its next [`Grading::raise`].
    fn overdue(&mut self, order: &Id, segment: &Id) {
        let _ = (order, segment);
    }

    /// Raises to the operator what the grading found that it raises, and records each raise: a difference and nothing
    /// that can move value (`REQ-ORD-9`, ADR-0009). Called on every run of a part, so a raise whose record the log
    /// couldn't take is recorded when it can, and none is raised twice.
    ///
    /// # Errors
    ///
    /// If the log refused or couldn't take a raise's entry; the raise made is kept and its entry appended as built on
    /// the next call.
    fn raise(&mut self, desk: RaiseDesk<'_>) -> Result<(), AppendFailure> {
        let _ = desk;
        Ok(())
    }
}

/// A record of a private node the grading reads: asked of `provider`, one of its publisher's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordWanted {
    /// The private node.
    pub node: String,
    /// The provider asked.
    pub provider: String,
    /// The transactions the question is about: the order's own segments that passed the node, at least one.
    pub about: Vec<String>,
}

/// What a grading reaches to raise a difference: the log, Core's clock, a source of fresh identifiers, the
/// operator's channel and Core's actor, who records the raise.
pub struct RaiseDesk<'a> {
    /// The log, through orchestration's handle.
    pub log: &'a mut dyn Log,
    /// Core's clock.
    pub clock: &'a dyn Clock,
    /// Fresh identifiers, for each raise.
    pub fresh: &'a mut dyn Fresh,
    /// The operator's channel.
    pub operator: &'a mut dyn Operator,
    /// Core's actor, who records the raise.
    pub core: &'a Actor,
}

impl RaiseDesk<'_> {
    /// The same desk lent again for one more use, the first ended.
    pub fn lent(&mut self) -> RaiseDesk<'_> {
        RaiseDesk {
            log: &mut *self.log,
            clock: self.clock,
            fresh: &mut *self.fresh,
            operator: &mut *self.operator,
            core: self.core,
        }
    }
}

/// A stand-in that settles a segment on the provider's result alone, graded as its statement (grade 4), resting on
/// the result's stated entry, and never a part's final deposit, which waits: a statement alone closes no order
/// (`REQ-ORD-33`), and the log refuses one that does (`final-deposit-closes-on-a-public-record`). An order closes
/// only under `closing::Evidenced`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProvidersWord;

impl Grading for ProvidersWord {
    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        // A part's final deposit closes only on a public record and its reserve's statement: never on a word.
        if crate::closing::is_final_deposit(settled) {
            return Graded::Waits(Short::NoPublicRecord(None));
        }
        let entry = Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: settled.core.clone(),
            what: What::Evidence {
                evidence: settled.evidence.clone(),
                order: settled.order.clone(),
                segment: settled.segment.clone(),
                grade: EvidenceGrade::Statement,
                whose: settled.provider.clone(),
                rests_on: vec![settled.result.clone()],
                // A segment's settlement on its provider's word: the label of a private node's publisher counts only for a
                // reversal's evidence (`reversal-rests-on-its-evidence`), so a settlement carries none.
                publisher: None,
                movement: None,
            },
            when: When {
                at: settled.at.clone(),
                source: TimeSource::CoreClock,
            },
            outcome: Outcome::Observed {},
        });
        Graded::Settles {
            cites: settled.evidence.clone(),
            entries: vec![entry],
        }
    }
}

#[cfg(test)]
mod permit {
    use std::cell::Cell;

    use serde_json::{Value, json};

    use super::*;

    fn effect(action: Value) -> Effect {
        let mut effect: Value = serde_json::from_str(include_str!(
            "../../../../contracts/core-internal/fixtures/valid/effect-moving-value-on-a-permit.json"
        ))
        .expect("an effect fixture");
        effect["action"] = action;
        serde_json::from_value(effect).expect("an effect")
    }

    /// The fixture's own action: it moves value at `bridge-pay`, for segment `seg-2` of order `ord-17`.
    fn moves_value() -> Effect {
        effect(serde_json::from_str::<Value>(include_str!(
            "../../../../contracts/core-internal/fixtures/valid/effect-moving-value-on-a-permit.json"
        ))
        .expect("an effect fixture")["action"]
            .clone())
    }

    /// `effect` with its action naming the operation: the `transaction` and the `amount`.
    fn naming(effect: Effect, transaction: &str, amount: &str) -> Effect {
        let mut value = serde_json::to_value(&effect).expect("an effect");
        value["action"]["transaction"] = transaction.into();
        value["action"]["amount"] = amount.into();
        serde_json::from_value(value).expect("an effect naming its operation")
    }

    fn asks_reversal() -> Effect {
        effect(json!({
            "kind": "ask_reversal", "order": "ord-17", "segment": "seg-2", "provider": "bridge-pay",
        }))
    }

    fn resolves_stuck() -> Effect {
        let mut stuck: Value = serde_json::from_str(include_str!(
            "../../../../contracts/core-internal/fixtures/valid/effect-resolving-a-stuck-order.json"
        ))
        .expect("an effect fixture");
        let action = stuck["action"].take();
        effect(action)
    }

    /// An operation from the provider-role fixtures, with `changes` set on its statement.
    fn operation(fixture: &str, changes: Value) -> Statement<Operation> {
        let mut operation: Value = serde_json::from_str(fixture).expect("an operation fixture");
        for (key, value) in changes.as_object().expect("changes") {
            operation["statement"][key] = value.clone();
        }
        serde_json::from_value(operation).expect("an operation")
    }

    const TRANSFER: &str = include_str!(
        "../../../../contracts/provider-role/fixtures/valid/operation-transfer-between-two-nodes.json"
    );
    const REVERSAL: &str = include_str!(
        "../../../../contracts/provider-role/fixtures/valid/operation-reversal-of-a-failed-transfer.json"
    );
    const DEPOSIT: &str = include_str!(
        "../../../../contracts/provider-role/fixtures/valid/operation-deposit-as-a-dry-run.json"
    );

    fn id(text: &str) -> Id {
        Id::new(text).expect("an id")
    }

    fn differs(
        effect: &Effect,
        provider: &str,
        operation: &Statement<Operation>,
    ) -> Option<Difference> {
        not_permitted(effect, &id(provider), operation).map(|n| n.differs)
    }

    /// The operation a permitted move carries is the one the effect permits: sent.
    // verifies: INV-7
    #[test]
    fn the_operation_an_effect_permits_is_sent() {
        let transfer = operation(TRANSFER, json!({}));
        let moves = naming(moves_value(), "tx-003", "1000000");
        assert_eq!(differs(&moves, "bridge-pay", &transfer), None);
        let reversal = operation(REVERSAL, json!({}));
        let asks = naming(asks_reversal(), "tx-014", "1000000");
        assert_eq!(differs(&asks, "bridge-pay", &reversal), None);
        let deposit = operation(
            DEPOSIT,
            json!({ "provider": "bank-co", "transaction": "tx-e21" }),
        );
        assert_eq!(differs(&resolves_stuck(), "bank-co", &deposit), None);
    }

    /// Another provider under a valid effect: the call's, or the one the operation itself names.
    // verifies: INV-7
    #[test]
    fn an_operation_for_another_provider_than_the_effect_names_is_not_permitted() {
        let transfer = operation(TRANSFER, json!({}));
        assert_eq!(
            differs(&moves_value(), "another-pay", &transfer),
            Some(Difference::Provider {
                permitted: "bridge-pay".into(),
                given: "another-pay".into(),
            })
        );
        let named_elsewhere = operation(TRANSFER, json!({ "provider": "another-pay" }));
        assert_eq!(
            differs(&moves_value(), "bridge-pay", &named_elsewhere),
            Some(Difference::OperationsProvider {
                permitted: "bridge-pay".into(),
                named: "another-pay".into(),
            })
        );
    }

    /// Another kind under a valid effect: a reversal under a move of value, and a move of value under a reversal.
    // verifies: INV-7
    #[test]
    fn an_operation_of_another_kind_than_the_effect_permits_is_not_permitted() {
        let reversal = operation(REVERSAL, json!({}));
        assert!(matches!(
            differs(&moves_value(), "bridge-pay", &reversal),
            Some(Difference::Kind { named, .. }) if named == "reversal"
        ));
        let transfer = operation(TRANSFER, json!({}));
        assert!(matches!(
            differs(&asks_reversal(), "bridge-pay", &transfer),
            Some(Difference::Kind { named, .. }) if named == "transfer"
        ));
        // A stuck order's delivery is a deposit, and nothing else.
        let deposit_as_transfer = operation(
            TRANSFER,
            json!({ "provider": "bank-co", "transaction": "tx-e21" }),
        );
        assert!(matches!(
            differs(&resolves_stuck(), "bank-co", &deposit_as_transfer),
            Some(Difference::Kind { .. })
        ));
    }

    /// Another transaction under a valid effect, where the effect names one: a stuck order's delivery goes under the
    /// transaction its decide step named.
    // verifies: INV-7
    #[test]
    fn an_operation_under_another_transaction_than_the_effect_names_is_not_permitted() {
        let deposit = operation(
            DEPOSIT,
            json!({ "provider": "bank-co", "transaction": "tx-other" }),
        );
        assert_eq!(
            differs(&resolves_stuck(), "bank-co", &deposit),
            Some(Difference::Transaction {
                permitted: "tx-e21".into(),
                named: "tx-other".into(),
            })
        );
    }

    /// An effect whose action carries no operation out permits none, however it was permitted.
    // verifies: INV-7
    #[test]
    fn an_effect_whose_action_carries_no_operation_out_permits_none() {
        let asks_status = effect(json!({
            "kind": "ask_status", "order": "ord-17", "segment": "seg-2", "provider": "bridge-pay",
            "transaction": "tx-ask-1",
        }));
        let transfer = operation(TRANSFER, json!({}));
        assert!(matches!(
            differs(&asks_status, "bridge-pay", &transfer),
            Some(Difference::NotAnActionThatCarriesOut { action }) if action == "ask_status"
        ));
    }

    /// What the effect names reaches the refusal: the order, and the segment where it names one.
    // verifies: INV-7
    #[test]
    fn a_refusal_names_the_order_and_the_segment_of_the_effect() {
        let reversal = operation(REVERSAL, json!({}));
        let found =
            not_permitted(&moves_value(), &id("bridge-pay"), &reversal).expect("it differs");
        assert_eq!(found.order, Some(id("ord-17")));
        assert_eq!(found.segment, Some(id("seg-2")));
        let deposit = operation(
            DEPOSIT,
            json!({ "provider": "bank-co", "transaction": "tx-x" }),
        );
        let found = not_permitted(&resolves_stuck(), &id("bank-co"), &deposit).expect("it differs");
        assert_eq!(found.order, Some(id("ord-21")));
        assert_eq!(found.segment, None);
    }

    /// A call that differs from its effect asks the platform nothing and answers a refusal that says nothing moved; one
    /// that matches is handed over.
    // verifies: INV-7
    #[test]
    fn nothing_is_handed_to_the_platform_for_an_operation_its_effect_does_not_permit() {
        let moves = naming(moves_value(), "tx-003", "1000000");
        let asked = Cell::new(0);
        let handle = |_: &Id, _: &Statement<Operation>| {
            asked.set(asked.get() + 1);
            Handled::Refused(PlatformRefusal::Unavailable)
        };
        let reversal = operation(REVERSAL, json!({}));
        let answered = carry_out_permitted(&moves, &id("bridge-pay"), &reversal, handle);
        assert_eq!(answered, Answered::Refused(PlatformRefusal::NotPermitted));
        assert_eq!(asked.get(), 0, "the platform was never called");
        let transfer = operation(TRANSFER, json!({}));
        let answered = carry_out_permitted(&moves, &id("bridge-pay"), &transfer, handle);
        assert_eq!(asked.get(), 1, "the permitted operation is handed over");
        assert_eq!(answered, Answered::Refused(PlatformRefusal::Unavailable));
    }

    /// The same provider and kind but another transaction under a valid effect, for a move and for a reversal: the
    /// permit names the operation's transaction, so it is refused.
    // verifies: INV-7
    #[test]
    fn an_operation_of_the_same_kind_under_another_transaction_is_not_permitted() {
        let transfer = operation(TRANSFER, json!({ "transaction": "tx-other" }));
        let moves = naming(moves_value(), "tx-003", "1000000");
        assert_eq!(
            differs(&moves, "bridge-pay", &transfer),
            Some(Difference::Transaction {
                permitted: "tx-003".into(),
                named: "tx-other".into(),
            })
        );
        let reversal = operation(REVERSAL, json!({ "transaction": "tx-other" }));
        let asks = naming(asks_reversal(), "tx-014", "1000000");
        assert_eq!(
            differs(&asks, "bridge-pay", &reversal),
            Some(Difference::Transaction {
                permitted: "tx-014".into(),
                named: "tx-other".into(),
            })
        );
    }

    /// The same transaction but another amount: refused the same way.
    // verifies: INV-7
    #[test]
    fn an_operation_of_the_same_transaction_for_another_amount_is_not_permitted() {
        let transfer = operation(TRANSFER, json!({ "amount": "9000000" }));
        let moves = naming(moves_value(), "tx-003", "1000000");
        assert_eq!(
            differs(&moves, "bridge-pay", &transfer),
            Some(Difference::Amount {
                permitted: "1000000".into(),
                named: "9000000".into(),
            })
        );
        let reversal = operation(REVERSAL, json!({ "amount": "9000000" }));
        let asks = naming(asks_reversal(), "tx-014", "1000000");
        assert_eq!(
            differs(&asks, "bridge-pay", &reversal),
            Some(Difference::Amount {
                permitted: "1000000".into(),
                named: "9000000".into(),
            })
        );
    }

    /// An action recorded before it named its operation permits none to be carried out.
    // verifies: INV-7
    #[test]
    fn an_action_that_names_no_operation_permits_none() {
        let transfer = operation(TRANSFER, json!({}));
        assert_eq!(
            differs(&moves_value(), "bridge-pay", &transfer),
            Some(Difference::NamesNoOperation)
        );
        let reversal = operation(REVERSAL, json!({}));
        assert_eq!(
            differs(&asks_reversal(), "bridge-pay", &reversal),
            Some(Difference::NamesNoOperation)
        );
    }

    fn asking(kind: &str, transaction: &str) -> Effect {
        effect(json!({
            "kind": kind, "order": "ord-17", "segment": "seg-2", "provider": "bridge-pay",
            "transaction": transaction,
        }))
    }

    /// The other questions Core puts under an effect: a status, a repeat and a read of the recorded answer are held to
    /// the provider and the transaction their action names.
    // verifies: INV-7
    #[test]
    fn a_status_a_repeat_and_a_read_of_the_recorded_answer_are_held_to_their_effect() {
        for (kind, asks) in [
            ("ask_status", Asks::Status),
            ("repeat_operation", Asks::Repeat),
            ("read_recorded_answer", Asks::Recorded),
        ] {
            let permitting = asking(kind, "tx-ask-1");
            let found = |provider: &str, transaction: &str, effect: &Effect| {
                not_permitted_asking(effect, &id(provider), &id(transaction), asks)
                    .map(|n| n.differs)
            };
            assert_eq!(found("bridge-pay", "tx-ask-1", &permitting), None, "{kind}");
            assert_eq!(
                found("another-pay", "tx-ask-1", &permitting),
                Some(Difference::Provider {
                    permitted: "bridge-pay".into(),
                    given: "another-pay".into(),
                }),
                "{kind}"
            );
            assert_eq!(
                found("bridge-pay", "tx-other", &permitting),
                Some(Difference::Transaction {
                    permitted: "tx-ask-1".into(),
                    named: "tx-other".into(),
                }),
                "{kind}"
            );
            // Another action's effect permits none of these.
            assert!(
                matches!(
                    found("bridge-pay", "tx-ask-1", &moves_value()),
                    Some(Difference::NotAnActionThatCarriesOut { .. })
                ),
                "{kind}"
            );
        }
    }

    /// The questions that put an operation of Core's own to a provider's module, a private node's record and a holding
    /// balance, are held to their effect as a move is: provider, kind and transaction.
    // verifies: INV-7
    #[test]
    fn a_read_of_a_nodes_record_and_of_a_holding_balance_are_held_to_their_effect() {
        let record = effect(json!({
            "kind": "read_node_record", "order": "ord-17", "segment": "seg-2", "node": "acme-ledger",
            "provider": "acme-internal-rail", "transaction": "tx-inner-1", "about": ["tx-003"],
            "by": "grading",
        }));
        let question = operation(
            include_str!(
                "../../../../contracts/provider-role/fixtures/valid/operation-inner-segments-query.json"
            ),
            json!({}),
        );
        assert_eq!(differs(&record, "acme-internal-rail", &question), None);
        let other = operation(
            include_str!(
                "../../../../contracts/provider-role/fixtures/valid/operation-inner-segments-query.json"
            ),
            json!({ "transaction": "tx-other" }),
        );
        assert!(matches!(
            differs(&record, "acme-internal-rail", &other),
            Some(Difference::Transaction { .. })
        ));
        let balance = effect(json!({
            "kind": "read_holding_balance", "node": "polygon", "provider": "plain-wallet-polygon",
            "asset": "USDC", "transaction": "tx-hold-1",
        }));
        let holding = operation(
            include_str!(
                "../../../../contracts/provider-role/fixtures/valid/operation-holding-balance.json"
            ),
            json!({}),
        );
        assert_eq!(differs(&balance, "plain-wallet-polygon", &holding), None);
        // Another kind under the balance's effect.
        assert!(matches!(
            differs(&balance, "plain-wallet-polygon", &question),
            Some(Difference::Kind { .. }) | Some(Difference::Provider { .. })
        ));
        let moved = operation(TRANSFER, json!({ "provider": "plain-wallet-polygon" }));
        assert!(matches!(
            differs(&balance, "plain-wallet-polygon", &moved),
            Some(Difference::Kind { .. })
        ));
    }

    /// A call that differs asks the platform nothing, for every call that takes an effect.
    // verifies: INV-7
    #[test]
    fn nothing_is_asked_of_the_platform_for_a_call_that_differs_from_its_effect() {
        let asked = Cell::new(0);
        let handle = || {
            asked.set(asked.get() + 1);
            Answered::Refused(PlatformRefusal::Unavailable)
        };
        let differing = not_permitted_asking(
            &asking("repeat_operation", "tx-ask-1"),
            &id("bridge-pay"),
            &id("tx-other"),
            Asks::Repeat,
        );
        assert!(differing.is_some(), "it differs");
        assert_eq!(
            unless_not_permitted(differing, handle),
            Answered::Refused(PlatformRefusal::NotPermitted)
        );
        assert_eq!(asked.get(), 0, "the platform was never asked");
        assert_eq!(
            unless_not_permitted(None, handle),
            Answered::Refused(PlatformRefusal::Unavailable)
        );
        assert_eq!(asked.get(), 1);
    }
}
