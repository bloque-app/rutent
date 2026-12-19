//! Policy in the core host (`T-030-01`'s ports): `CMP-CORE-AUTHZ`'s engine, its fixed rules first, holding the log's one
//! policy handle, every input answered by Core's own sources from the log and the evidence store
//! ([`rutent_core_authz::core_sources::CoreSources`]), beside the deployment's registers, read from the settings, for
//! what is the deployment's alone ([`Deployed`]).
//!
//! **`Source::Kept`** (R-DIGEST's condition, `F-025`): it is Core's to answer, never the deployment's, and
//! `CoreSources` answers it from the log's stated entries through [`LogRead`], the log's own read. A digest no stated
//! entry holds is no yes, so a stuck decision naming it is refused as missing its input, failing closed.
//!
//! **One process** (R-HANDLES, `F-025`): the engine holds the log's policy handle ([`PolicyHandle`]), which isn't
//! `Clone` and is made only here; orchestration holds the general handle alone. Core's three parts stay in this process,
//! so the handles' separation holds as `F-025` records it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use rutent_contracts::core_internal::calls::{
    AppendFailure, Authorisations, Charges, DecisionEntry, Decisions, PersonQuestions, PolicyLog,
    Reads, Sessions, StuckOrders,
};
use rutent_contracts::core_internal::{
    ActorKind, Authorisation, CatalogueChange, Charge, ChargeAnswer, Decision, DecisionRequest,
    Entry, Frozen, PermissionChange, PersonAnswer, PersonQuestion, ReadAnswer, ReadCheck, Receipt,
    RefusalClass, Role, SessionAnswer, SessionRequest, SettingKind,
};
use rutent_contracts::router_api::Id;
use rutent_core_authz::core_sources::{DeploymentRegisters, OpenedOrders, Registered};
use rutent_core_authz::engine::{self as authz, Engine, Input, Need, Reply, Ruling, Said, Source};
use rutent_core_authz::funds::ReadFailure;
use rutent_core_authz::parties::Scope;
use rutent_core_authz::roles::Permission;

use crate::settings;
use crate::stores::CoreLog;

/// The log's policy handle: it appends decisions and reads the log for policy's own registers, and nothing else. Made
/// only by the host, once, for the engine.
pub struct PolicyHandle(Rc<RefCell<CoreLog>>);

impl PolicyHandle {
    /// The one policy handle on `log`.
    pub(crate) fn new(log: &Rc<RefCell<CoreLog>>) -> Self {
        Self(Rc::clone(log))
    }

    /// The log's entries with their receipts, as a view that shares them with the log: nothing is copied
    /// (bloque-app/rutent#699). A read that appends nothing, so it makes no room (`view`, not `frozen`).
    fn entries(&self) -> Result<Frozen<(Receipt, Entry)>, ReadFailure> {
        let log = self.0.try_borrow().map_err(|_| ReadFailure::Unavailable)?;
        Ok(log.view())
    }
}

impl PolicyLog for PolicyHandle {
    fn append_decision(&mut self, entry: &DecisionEntry) -> Result<Receipt, AppendFailure> {
        self.0.borrow_mut().append_decision(entry)
    }
}

/// Policy's read of the log, on policy's handle itself, so the read and the append are one wire (`T-021-04`).
impl rutent_core_authz::funds::Recorded for PolicyHandle {
    fn permitted(&mut self) -> Result<Vec<Authorisation>, ReadFailure> {
        Ok(rutent_core_authz::funds::permitted_in(
            self.entries()?.iter().map(|(_, e)| e),
        ))
    }

    fn charged(&mut self) -> Result<Vec<rutent_core_authz::parties::Counted>, ReadFailure> {
        Ok(rutent_core_authz::parties::charged_in(
            self.entries()?.iter().map(|(_, e)| e),
        ))
    }

    fn part_of(&mut self, order: &Id, segment: &Id) -> Result<Option<Id>, ReadFailure> {
        Ok(rutent_core_authz::funds::part_in(
            self.entries()?.iter().map(|(_, e)| e),
            order,
            segment,
        ))
    }

    fn registered(&mut self) -> Result<rutent_core_authz::session::Registered, ReadFailure> {
        Ok(rutent_core_authz::session::registered_in(
            self.entries()?.iter().map(|(_, e)| e),
        ))
    }
}

/// Policy's read of a stuck order's steps, each entry with its receipt (`T-021-06`).
impl rutent_core_authz::stuck::Receipted for PolicyHandle {
    fn receipted(&mut self) -> Result<Frozen<(Receipt, Entry)>, ReadFailure> {
        let log = self.0.try_borrow().map_err(|_| ReadFailure::Unavailable)?;
        Ok(log.view())
    }
}

/// Core's log, as Core's own sources read it (`T-020-55`): every entry with its receipt, and the key register's
/// accepted advertisements; not known where the log is held mutably elsewhere at the moment.
#[derive(Clone)]
pub struct LogRead(pub(crate) Rc<RefCell<CoreLog>>);

impl rutent_core_authz::core_sources::LogEntries for LogRead {
    fn read<T>(&mut self, read: impl FnOnce(&[(Receipt, Entry)]) -> T) -> Result<T, ReadFailure> {
        let log = self.0.try_borrow().map_err(|_| ReadFailure::Unavailable)?;
        Ok(read(log.entries()))
    }
}

impl rutent_core_authz::core_sources::AcceptedAdvertisements for LogRead {
    fn accepted(
        &mut self,
        provider: &Id,
    ) -> Result<Option<rutent_core_authz::core_sources::AcceptedAdvertisement>, ReadFailure> {
        let log = self.0.try_borrow().map_err(|_| ReadFailure::Unavailable)?;
        Ok(log.accepted_advertisement(provider.as_str()).map(|a| {
            rutent_core_authz::core_sources::AcceptedAdvertisement {
                commitment: a.commitment,
                declaration: a.declaration,
            }
        }))
    }
}

/// Core's own sources, as the core host puts them together.
pub type CoreSources = rutent_core_authz::core_sources::CoreSources<LogRead, LogRead, Deployed>;

/// Why the registers in the settings were refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistersRefused(pub String);

/// The deployment's registers, as the settings give them (`F-020`'s notes, `T-020-55`).
#[derive(Debug, Clone, Default)]
pub struct Registers {
    /// Each actor, by its `acts`: the party it acts for and its kind.
    pub actors: BTreeMap<String, (String, ActorKind)>,
    /// Each actor's roles, by its `acts`.
    pub roles: BTreeMap<String, Vec<Role>>,
    /// Each agent's scope: its party, itself, the call.
    pub scopes: Vec<(String, String, Scope)>,
    /// Each permission an actor holds, by its `acts`.
    pub permissions: Vec<(String, Permission)>,
    /// Each account, by reference, and the party that holds it.
    pub accounts: BTreeMap<String, String>,
    /// The deposits the host has written a line for, because their filing waits on a destination not registered yet:
    /// the reserve, and the arrival's place in the log. Kept for the run of the host, so each is told once.
    pub money_waiting_told: std::collections::BTreeSet<(String, String)>,
    /// The register of holding accounts at public nodes: node, then the provider whose wallet holds it, its asset and
    /// the asset's decimals (`REQ-CAT-23`, `T-020-63`, `T-024-21`).
    pub holding_accounts: BTreeMap<String, settings::HoldingAccount>,
    /// The register of public nodes' holding accounts that a reserve owns, by node, kept apart from `holding_accounts`
    /// and every reader of it (`REQ-CAT-23`, F-020 Shape A).
    pub reserve_holding_accounts: BTreeMap<String, settings::ReserveHoldingAccount>,
    /// The register's private nodes' accounts, by node.
    pub publisher_accounts: BTreeMap<String, rutent_core_orch::schedule::PublisherAccount>,
    /// The operator's party, which `OfOperator` and `MeetsBelowOperator` are asked about.
    pub operator_party: String,
    /// Core's own party: nothing but Core's components acts for it, or for a party that reaches it (`T-021-06`).
    pub core_party: String,
}

impl Registers {
    /// The registers `settings` give, for a deployment whose operator's party is `operator_party` and Core's
    /// `core_party`.
    ///
    /// # Errors
    ///
    /// Where a permission or a scope isn't one the register knows, a node is named twice, or a holding account's address
    /// isn't canonical or is named for two nodes: refused whole, never skipped.
    pub fn from_settings(
        settings: &settings::Registers,
        operator_party: &str,
        core_party: &str,
    ) -> Result<Self, RegistersRefused> {
        let mut registers = Registers {
            operator_party: operator_party.to_owned(),
            core_party: core_party.to_owned(),
            accounts: settings.accounts.clone(),
            ..Registers::default()
        };
        for listed in &settings.actors {
            if registers.actors.contains_key(&listed.acts) {
                return Err(RegistersRefused(format!(
                    "the actor {} is listed twice",
                    listed.acts
                )));
            }
            registers
                .actors
                .insert(listed.acts.clone(), (listed.party.clone(), listed.kind));
            registers
                .roles
                .insert(listed.acts.clone(), listed.roles.clone());
        }
        for held in &settings.permissions {
            registers
                .permissions
                .push((held.acts.clone(), permission(&held.permission)?));
        }
        for scoped in &settings.scopes {
            registers.scopes.push((
                scoped.party.clone(),
                scoped.agent.clone(),
                scope(&scoped.scope)?,
            ));
        }
        for account in &settings.holding_accounts {
            if !is_canonical_address(&account.address) {
                return Err(RegistersRefused(format!(
                    "the holding account at {} names no address in its canonical form: {:?}",
                    account.node, account.address
                )));
            }
            // An address is held once across the public list (`T-031-09`): a second node naming it would get no holding
            // account in the catalogue, so the register is refused here, not left to fail there unseen (the row review
            // of #379, round 2).
            if let Some(taken) = registers
                .holding_accounts
                .values()
                .find(|held| held.address == account.address && held.node != account.node)
            {
                return Err(RegistersRefused(format!(
                    "the holding accounts at {} and {} name one address, {:?}",
                    taken.node, account.node, account.address
                )));
            }
            if registers
                .holding_accounts
                .insert(account.node.clone(), account.clone())
                .is_some()
            {
                return Err(RegistersRefused(format!(
                    "the holding account at {} is registered twice",
                    account.node
                )));
            }
        }
        for account in &settings.reserve_holding_accounts {
            if !is_canonical_address(&account.address) {
                return Err(RegistersRefused(format!(
                    "the reserve's holding account at {} names no address in its canonical form: {:?}",
                    account.node, account.address
                )));
            }
            if registers.holding_accounts.contains_key(&account.node) {
                return Err(RegistersRefused(format!(
                    "the node {} is in both registers of holding accounts",
                    account.node
                )));
            }
            if let Some(taken) = registers
                .holding_accounts
                .values()
                .map(|held| (held.node.as_str(), held.address.as_str()))
                .chain(
                    registers
                        .reserve_holding_accounts
                        .values()
                        .map(|held| (held.node.as_str(), held.address.as_str())),
                )
                .find(|(node, address)| *address == account.address && *node != account.node)
            {
                return Err(RegistersRefused(format!(
                    "the holding accounts at {} and {} name one address, {:?}",
                    taken.0, account.node, account.address
                )));
            }
            if registers
                .reserve_holding_accounts
                .insert(account.node.clone(), account.clone())
                .is_some()
            {
                return Err(RegistersRefused(format!(
                    "the reserve's holding account at {} is registered twice",
                    account.node
                )));
            }
        }
        for account in &settings.publisher_accounts {
            let account = rutent_core_orch::schedule::PublisherAccount {
                node: account.node.clone(),
                publisher: account.publisher.clone(),
                module: account.module.clone(),
                asset: account.asset.clone(),
                decimals: account.decimals,
            };
            if registers
                .publisher_accounts
                .insert(account.node.clone(), account.clone())
                .is_some()
            {
                return Err(RegistersRefused(format!(
                    "the publisher's account at {} is registered twice",
                    account.node
                )));
            }
        }
        Ok(registers)
    }

    /// Everything `start`, a login or a party, reaches along the register's `ActsFor` links: itself, the party it is
    /// listed as acting for, and that party's own in turn, each once (`T-021-06`).
    pub fn chain(&self, start: &str) -> Vec<String> {
        let mut reached = vec![start.to_owned()];
        while let Some((party, _)) = reached.last().and_then(|at| self.actors.get(at)) {
            if reached.contains(party) {
                break;
            }
            reached.push(party.clone());
        }
        reached
    }

    /// Whether `acts` acts for `party` as `kind` in `role`, where the register lists it at all. Nothing but Core's own
    /// components acts for Core's party, or for a party that reaches it.
    pub fn acts_in(&self, acts: &Id, party: &Id, kind: ActorKind, role: Role) -> Option<bool> {
        self.actors.get(acts.as_str()).map(|(p, k)| {
            let reaches_core = self.chain(p).contains(&self.core_party);
            let cores_own = *p == self.core_party && *k == ActorKind::Component;
            p.as_str() == party.as_str()
                && *k == kind
                && (!reaches_core || cores_own)
                && self
                    .roles
                    .get(acts.as_str())
                    .is_some_and(|roles| roles.contains(&role))
        })
    }

    /// Whether `from` reaches the party `to` along its chain.
    pub fn reaches(&self, from: &str, to: &str) -> bool {
        self.chain(from).iter().any(|p| p == to)
    }

    /// Whether the chains of `a` and `b` meet below the operator's party.
    pub fn meet_below_operator(&self, a: &str, b: &str) -> bool {
        let below = |start: &str| -> Vec<String> {
            self.chain(start)
                .into_iter()
                .take_while(|p| *p != self.operator_party)
                .collect()
        };
        let theirs = below(b);
        below(a).iter().any(|p| theirs.contains(p))
    }

    /// Whether `agent` may make the call `scope` for `party`, where its party set it a scope at all.
    pub fn in_scope(&self, party: &str, agent: &str, scope: Scope) -> Option<bool> {
        let set: Vec<Scope> = self
            .scopes
            .iter()
            .filter(|(p, a, _)| p == party && a == agent)
            .map(|(_, _, s)| *s)
            .collect();
        (!set.is_empty()).then(|| set.contains(&scope))
    }
}

/// A catalogue change by its name in the contract (`grant`, `accept_module`, ...).
/// Whether a holding account's `address` is present and in its network's canonical form (`T-031-09`; the milestone
/// reviewer, 2026-12-03): not blank, with no surrounding whitespace, and an EVM address, one starting `0x`, as `0x` and
/// 40 lower-case hexadecimal characters, the one spelling the catalogue holds and a reader answers. A non-`0x` address is
/// taken here as given: its canonical form depends on its network (a Substrate address's SS58 prefix), which
/// `T-031-02` part 8 checks, network-aware.
fn is_canonical_address(address: &str) -> bool {
    if address.is_empty() || address.trim() != address {
        return false;
    }
    match address.get(..2) {
        Some("0x" | "0X") => {
            rutent_prov::catalogue::canonical_address(address) == address
                && address.len() == 42
                && address.starts_with("0x")
        }
        _ => true,
    }
}

fn catalogue_change(name: &str) -> Result<CatalogueChange, RegistersRefused> {
    serde_json::from_value(serde_json::Value::String(name.to_owned()))
        .map_err(|_| RegistersRefused(format!("`{name}` is no catalogue change")))
}

/// One of the operator's settings by its name.
fn setting_kind(name: &str) -> Result<SettingKind, RegistersRefused> {
    Ok(match name {
        "operator_fee" => SettingKind::OperatorFee,
        "slippage_limit" => SettingKind::SlippageLimit,
        "evidence_floor" => SettingKind::EvidenceFloor,
        "public_node" => SettingKind::PublicNode,
        "provider_ceiling" => SettingKind::ProviderCeiling,
        "publisher_ceiling" => SettingKind::PublisherCeiling,
        "cadence" => SettingKind::Cadence,
        "cutover" => SettingKind::Cutover,
        "deposit_wait" => SettingKind::DepositWait,
        other => {
            return Err(RegistersRefused(format!(
                "`{other}` is none of the operator's settings"
            )));
        }
    })
}

/// A permission by its name: plain in snake case, `change:<catalogue change>` or `setting:<setting>`.
///
/// # Errors
///
/// Where the name is no permission's.
pub fn permission(name: &str) -> Result<Permission, RegistersRefused> {
    if let Some(change) = name.strip_prefix("change:") {
        return Ok(Permission::Change(catalogue_change(change)?));
    }
    if let Some(kind) = name.strip_prefix("setting:") {
        return Ok(Permission::Setting(setting_kind(kind)?));
    }
    Ok(match name {
        "post_route" => Permission::PostRoute,
        "carry_onward" => Permission::CarryOnward,
        "act_for_user" => Permission::ActForUser,
        "read_order_state" => Permission::ReadOrderState,
        "read_advertised_versions" => Permission::ReadAdvertisedVersions,
        "decide_stuck" => Permission::DecideStuck,
        "move_stuck" => Permission::MoveStuck,
        "confirm_outcome" => Permission::ConfirmOutcome,
        "ask_reversal" => Permission::AskReversal,
        "ask_status" => Permission::AskStatus,
        "read_node_record" => Permission::ReadNodeRecord,
        "read_holding_balance" => Permission::ReadHoldingBalance,
        "repeat_operation" => Permission::RepeatOperation,
        "end_order" => Permission::EndOrder,
        "dispute_fault" => Permission::DisputeFault,
        "accept_fault" => Permission::AcceptFault,
        "refile_arrival" => Permission::RefileArrival,
        "decline_outcome" => Permission::DeclineOutcome,
        "erase_statement" => Permission::EraseStatement,
        "release_held" => Permission::ReleaseHeld,
        "takeover" => Permission::Takeover,
        "erase_overriding_citations" => Permission::EraseOverridingCitations,
        "grant_read" => Permission::GrantRead,
        "revoke_read" => Permission::RevokeRead,
        other => return Err(RegistersRefused(format!("`{other}` is no permission"))),
    })
}

/// An agent's scope by its name: plain in snake case or `change_catalogue:<catalogue change>`. A charge's scope is
/// no name the register reads: an agent the settings would let charge is refused at start-up instead.
///
/// # Errors
///
/// Where the name is no scope's.
pub fn scope(name: &str) -> Result<Scope, RegistersRefused> {
    if let Some(change) = name.strip_prefix("change_catalogue:") {
        return Ok(Scope::ChangeCatalogue(catalogue_change(change)?));
    }
    Ok(match name {
        "move_value" => Scope::MoveValue,
        "post_route" => Scope::PostRoute,
        "erase_statement" => Scope::EraseStatement,
        "release_held" => Scope::ReleaseHeld,
        "takeover" => Scope::Takeover,
        "erase_overriding_citations" => Scope::EraseOverridingCitations,
        "ask_reversal" => Scope::AskReversal,
        "ask_status" => Scope::AskStatus,
        "read_node_record" => Scope::ReadNodeRecord,
        "read_holding_balance" => Scope::ReadHoldingBalance,
        "repeat_operation" => Scope::RepeatOperation,
        "refile_arrival" => Scope::RefileArrival,
        "accept_fault" => Scope::AcceptFault,
        "end_order" => Scope::EndOrder,
        "dispute_fault" => Scope::DisputeFault,
        "authorise" => Scope::Authorise,
        "decide_stuck" => Scope::DecideStuck,
        "move_stuck" => Scope::MoveStuck,
        "report_outcome" => Scope::ReportOutcome,
        "confirm_outcome" => Scope::ConfirmOutcome,
        "decline_outcome" => Scope::DeclineOutcome,
        "open_session" => Scope::OpenSession,
        "check_read" => Scope::CheckRead,
        "grant_permission" => Scope::GrantPermission,
        "revoke_permission" => Scope::RevokePermission,
        "ask_about_person" => Scope::AskAboutPerson,
        other => return Err(RegistersRefused(format!("`{other}` is no agent's scope"))),
    })
}

fn said(yes: bool) -> Reply<Said> {
    Reply::Given(if yes { Said::Yes } else { Said::No })
}

/// The deployment's registers, as Core's sources ask them (`T-020-55`): only the deployment's own sources reach here.
#[derive(Clone, Default)]
pub struct Deployed {
    pub(crate) registers: Rc<RefCell<Registers>>,
}

impl DeploymentRegisters for Deployed {
    fn registered(&mut self, asked: &Registered<'_>) -> Reply<Said> {
        let input = asked.input();
        let Ok(registers) = self.registers.try_borrow() else {
            return Reply::Unreachable;
        };
        match asked.source() {
            Source::ActsFor {
                acts,
                party,
                kind,
                role,
            } => match registers.acts_in(acts, party, *kind, *role) {
                Some(yes) => said(yes),
                None => Reply::Missing,
            },
            Source::AgentScope { party, scope } => {
                match registers.in_scope(party.as_str(), input.as_str(), *scope) {
                    Some(yes) => said(yes),
                    None => Reply::Missing,
                }
            }
            Source::Permissions { permission, .. } => said(
                registers
                    .permissions
                    .iter()
                    .any(|(a, p)| a == input.as_str() && p == permission),
            ),
            Source::Account(account) => match registers.accounts.get(account.as_str()) {
                Some(holder) => said(holder == input.as_str()),
                None => Reply::Missing,
            },
            // No delegation is registered: a holder names no delegate.
            Source::Holder { .. } => said(false),
            Source::Reaches { from, to } => said(registers.reaches(from.as_str(), to.as_str())),
            Source::MeetsBelowOperator { from, with } => {
                said(registers.meet_below_operator(from.as_str(), with.as_str()))
            }
            Source::OfOperator => {
                said(registers.reaches(input.as_str(), &registers.operator_party))
            }
            Source::HoldingAccount { node } => {
                match registers.holding_accounts.get(node.as_str()) {
                    Some(account) => said(account.provider == input.as_str()),
                    None => Reply::Missing,
                }
            }
            // No verifier, no provider's answer and no register of a person's consents is wired in production yet
            // (`F-053`, `T-021-07`): each is a missing input, so a decision that needs one is refused.
            Source::Verifier(_) | Source::Provider(_) | Source::Consent { .. } => Reply::Missing,
            // Core's own: Core's sources answer them, and never ask here.
            _ => Reply::Missing,
        }
    }
}

/// The deployment's own policy, after the fixed rules: it needs nothing more, and permits what they let through
/// unless an input said no. The operator's own rules are the operator's to write (`REQ-AUZ-1`); until they are, this
/// adds none.
#[derive(Debug, Clone, Copy, Default)]
pub struct FixedRulesOnly;

impl authz::Policy for FixedRulesOnly {
    fn needs(&mut self, _: authz::Asked<'_>) -> Reply<Vec<Need>> {
        Reply::Given(Vec::new())
    }

    fn rule(&mut self, _: authz::Asked<'_>, inputs: &[Input]) -> Reply<Ruling> {
        Reply::Given(if inputs.iter().any(|i| i.said == Said::No) {
            Ruling::Refuse(RefusalClass::NotPermitted)
        } else {
            Ruling::Permit
        })
    }
}

/// The policy engine as the core host builds it.
pub type PolicyEngine = Engine<PolicyHandle, FixedRulesOnly, CoreSources>;

/// Policy, as the other parts reach it: every call forwards to the engine.
#[derive(Clone)]
pub struct PolicySide {
    engine: Rc<RefCell<PolicyEngine>>,
}

impl PolicySide {
    /// Policy over `engine`.
    pub fn new(engine: Rc<RefCell<PolicyEngine>>) -> Self {
        Self { engine }
    }

    /// The engine.
    pub fn engine(&self) -> &Rc<RefCell<PolicyEngine>> {
        &self.engine
    }
}

impl Decisions for PolicySide {
    fn decide(&mut self, request: &DecisionRequest) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().decide(request)
    }
}

impl Sessions for PolicySide {
    fn open_session(&mut self, request: &SessionRequest) -> Result<SessionAnswer, AppendFailure> {
        self.engine.borrow_mut().open_session(request)
    }
}

impl Reads for PolicySide {
    fn check_read(&mut self, check: &ReadCheck) -> Result<ReadAnswer, AppendFailure> {
        self.engine.borrow_mut().check_read(check)
    }

    fn grant_permission(&mut self, change: &PermissionChange) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().grant_permission(change)
    }

    fn revoke_permission(&mut self, change: &PermissionChange) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().revoke_permission(change)
    }
}

impl Authorisations for PolicySide {
    fn authorise(&mut self, a: &Authorisation) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().authorise(a)
    }
}

impl Charges for PolicySide {
    fn charge(&mut self, charge: &Charge) -> Result<ChargeAnswer, AppendFailure> {
        self.engine.borrow_mut().charge(charge)
    }
}

impl StuckOrders for PolicySide {
    fn decide_stuck(
        &mut self,
        request: &rutent_contracts::core_internal::StuckDecide,
    ) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().decide_stuck(request)
    }

    fn move_stuck(
        &mut self,
        request: &rutent_contracts::core_internal::StuckMove,
    ) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().move_stuck(request)
    }

    fn report_outcome(
        &mut self,
        request: &rutent_contracts::core_internal::OutcomeReport,
    ) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().report_outcome(request)
    }

    fn confirm_outcome(
        &mut self,
        request: &rutent_contracts::core_internal::OutcomeConfirmation,
    ) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().confirm_outcome(request)
    }
}

impl rutent_contracts::core_internal::calls::OutcomeDeclines for PolicySide {
    fn decline_outcome(
        &mut self,
        request: &rutent_contracts::core_internal::OutcomeDecline,
    ) -> Result<Decision, AppendFailure> {
        self.engine.borrow_mut().decline_outcome(request)
    }
}

impl PersonQuestions for PolicySide {
    fn ask_about_person(
        &mut self,
        question: &PersonQuestion,
    ) -> Result<PersonAnswer, AppendFailure> {
        self.engine.borrow_mut().ask_about_person(question)
    }
}

/// The records a filing hands over before the log holds its order, forwarded to Core's sources' register of them
/// (`FiledOrders` to `OpenedOrders`, `F-020`'s notes), with policy's read check beside: what intake's desk reads an
/// order's status through.
pub struct StatusReading {
    pub(crate) policy: PolicySide,
    pub(crate) orders: OpenedOrders,
}

impl Reads for StatusReading {
    fn check_read(&mut self, check: &ReadCheck) -> Result<ReadAnswer, AppendFailure> {
        self.policy.check_read(check)
    }

    fn grant_permission(&mut self, change: &PermissionChange) -> Result<Decision, AppendFailure> {
        self.policy.grant_permission(change)
    }

    fn revoke_permission(&mut self, change: &PermissionChange) -> Result<Decision, AppendFailure> {
        self.policy.revoke_permission(change)
    }
}

impl rutent_core_orch::intake::StatusReads for StatusReading {
    fn filed(&mut self, record: &rutent_core_orch::intake::OrderRecord) {
        self.orders
            .opened(&record.order, &record.parties, &record.origin_reserve);
    }

    fn withdrawn(&mut self, order: &Id) {
        self.orders.withdrawn(order);
    }
}

/// Arrivals' port for the orders a filing opens (`FiledOrders`), forwarded to Core's sources' register of them
/// (`OpenedOrders`), so policy reads an order's parties before the log holds it (`F-020`'s notes, `T-020-55`).
pub struct FiledOn(pub(crate) OpenedOrders);

impl rutent_core_orch::arrival::FiledOrders for FiledOn {
    fn opened(&mut self, record: &rutent_core_orch::intake::OrderRecord) {
        self.0
            .opened(&record.order, &record.parties, &record.origin_reserve);
    }

    fn withdrawn(&mut self, order: &Id) {
        self.0.withdrawn(order);
    }
}
