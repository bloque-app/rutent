//! The operator's settings, each set through policy and rebuilt from the log (`T-020-49`, finding 4's slippage and
//! public-node settings and `M2`'s item 6 of `M3`'s milestone review of 2026-11-24).
//!
//! **One command.** [`Settings::set`] is the operator's command for every setting core-internal names
//! ([`OperatorSetting`]): the fee formula, a tuple's slippage limit and evidence floor, a public node's settings, a
//! provider's and a publisher's ceiling on value in flight, a scheduled job's cadence (a provider's own status cadence
//! among them), a protocol version's cutover date and the deposit wait. It asks policy for core-internal's `set_setting`
//! change (`T-020-45`), which `core-authz` holds to a permission of its own for each kind, by the deployment operator's
//! login (`T-021-15`); on a permit it appends the effect before it applies the setting and its result after. Nothing is
//! applied on a refusal; a permitted deposit wait above [`DEPOSIT_WAIT_CEILING_SECONDS`] takes no effect.
//!
//! **The log is the record.** A reopened Core rebuilds every setting from the `set_setting` effects the log holds whose
//! result isn't `failed`, in the log's order, the later of two for one thing standing ([`Settings::reopened`]); nothing
//! else holds a setting across a restart. An effect with no result was applied when it was set, so it stands after the
//! restart as before, and [`Settings::reopen`] appends its missing `done` result.
//!
//! **Who reads them.** The router's bounds are the deployment's own (its hop and part limits, its policy version, its
//! exclusions) overlaid with the operator's fee, slippage limits and ceilings ([`Settings::bounds`]); the catalogue takes
//! each evidence floor and each public node the operator lists, or takes off its public list ([`Settings::apply`]); the schedule takes each cadence
//! ([`Settings::apply`]); arrivals take the deposit wait, and [`crate::arrival::Arrivals::reopened`] rebuilds it from the
//! log too. The values stay the deployment's to choose; the per-network evidence rules (finality, reorgs) are `F-031`'s
//! under `DEC-13`, and a public node's `confirmations` reach Core here ([`Settings::public_node`]) for the network's
//! reader to apply (see `F-020`'s notes for `T-020-49`'s gap on it).

pub mod grant;
pub mod listing;

use std::collections::BTreeMap;

use rutent_contracts::core_internal::calls::{AppendFailure, Decisions, Log};
use rutent_contracts::core_internal::{
    Action, Actor, Answer, CatalogueChange, Count, DecisionRequest, Effect, Entry, OperatorSetting,
    Outcome, REVERSAL_RETRIES_JOB, Receipt, STATUS_ASKS_JOB, VerifiedEntry, What,
};
use rutent_contracts::provider_role::{EvidenceGrade, NodeRef};
use rutent_contracts::router_api::{
    FeeFormula, PolicyBounds, ProviderCeiling, PublisherCeiling, SlippageLimit, Timestamp, TupleKey,
};
use rutent_prov::catalogue::{Catalogue, Category, Endpoint, TupleKey as CatalogueTuple};

use crate::arrival::Arrivals;
use crate::rounds::Fresh;
use crate::schedule::{Cadences, Job};
use crate::segments::journal;
use crate::segments::lifecycle::Journal;
use crate::snapshot::Clock;

/// The longest a deposit's wait for its customer may be set to: thirty days (`T-020-51`'s deposit wait, bounded by
/// `T-020-49`). A longer wait would hold an automatic deposit out of every other order for longer than a reserve's
/// customer could be expected to answer; the operator sets anything up to it.
pub const DEPOSIT_WAIT_CEILING_SECONDS: u64 = 30 * 86_400;

/// A public node's settings, as the operator set them last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicNode {
    /// Whether the operator lists it public.
    pub listed: bool,
    /// The confirmations a movement at it waits for before Core takes it as final, where the operator set them.
    pub confirmations: Option<u64>,
}

/// The operator's settings, as the log's decided changes set them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    fee: Option<FeeFormula>,
    slippage: Vec<SlippageLimit>,
    floors: Vec<(TupleKey, EvidenceGrade)>,
    public_nodes: BTreeMap<String, PublicNode>,
    provider_ceilings: Vec<ProviderCeiling>,
    publisher_ceilings: Vec<PublisherCeiling>,
    cadences: BTreeMap<String, u64>,
    status_cadences: BTreeMap<String, u64>,
    cutovers: BTreeMap<String, Timestamp>,
    deposit_wait: Option<Count>,
}

/// A setting to set, asked by `caller`.
#[derive(Debug, Clone, Copy)]
pub struct SettingAsked<'a> {
    /// The setting and its value.
    pub setting: &'a OperatorSetting,
    /// Who asks: an operator's login, which policy decides.
    pub caller: &'a Actor,
    /// Core, which writes the effect and its result.
    pub core: &'a Actor,
}

/// Why a setting wasn't set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingRefused {
    /// A deposit wait above [`DEPOSIT_WAIT_CEILING_SECONDS`]: policy is asked first (its decision records the attempt),
    /// and, permitted, no effect is recorded.
    AboveCeiling {
        /// The ceiling, in whole seconds.
        ceiling: u64,
    },
    /// Policy didn't permit it: no effect was recorded, and nothing changed.
    NotPermitted(Answer),
    /// Permitted and recorded, but its target refused it (the catalogue won't list a node a provider declared private):
    /// its result is `failed` and the setting isn't the operator's.
    NotTaken(String),
    /// Permitted, but the node it unlists has value of an order Core follows resting at it, or a segment in flight from
    /// or to it, or there was no record of the segments to tell: an unlist would change how they are graded, and let a
    /// publisher claim the node as its own private one (`T-020-65`). No effect was recorded.
    Rests {
        /// The node.
        node: String,
    },
    /// The log refused or failed an append: before the effect's receipt nothing changed; after it, the setting is in
    /// force now, and a reopened Core holds it too and completes its result ([`Settings::reopen`]).
    Append(AppendFailure),
}

impl From<AppendFailure> for SettingRefused {
    fn from(failure: AppendFailure) -> Self {
        SettingRefused::Append(failure)
    }
}

/// What a setting is applied to beyond the settings' own record: the catalogue (evidence floors, public nodes), Core's
/// schedule (cadences) and arrivals (the deposit wait). Each is optional, for a caller that holds only some of them. The
/// segments, read only, are what an unlist is held to: with none, no node is unlisted (it fails closed).
#[derive(Default)]
pub struct Targets<'a> {
    /// Core's segments: whether value rests at a node, or a segment in flight moves value from or to it, read; and how
    /// often a node-record read Core didn't take is asked again, the operator's `publishers_records` cadence, set
    /// (`T-020-67`; the review of #356's round 2, M1).
    pub segments: Option<&'a mut crate::segments::Segments>,
    /// Core's catalogue.
    pub catalogue: Option<&'a mut Catalogue>,
    /// Core's schedule's cadences.
    pub cadences: Option<&'a mut Cadences>,
    /// Arrivals and their waits.
    pub arrivals: Option<&'a mut Arrivals>,
    /// The module platform, which admits a release assertion by the protocol versions in force (`REQ-PRT-4`,
    /// `T-020-54`).
    pub platform: Option<&'a mut dyn Cutovers>,
    /// Core's reversals: how often a reversal is asked again (`reversal_retries`, `T-020-61`).
    pub reversals: Option<&'a mut crate::reversal::Reversals>,
    /// Core's reader adapter: a public node's `confirmations`, which its start-up check holds a light client's
    /// listing to, and which a live setting may not give a light client's network (`T-031-02` part 8). Left out, as
    /// `Targets::default()` leaves it, a live `confirmations` on a light client's network is not refused here, only at
    /// the next reopening's start-up check: a caller applying live settings passes it.
    pub readers: Option<&'a mut crate::closing::Readers>,
    /// The period, in milliseconds, at which the deployment's timer runs Core's schedule (`T-030-04`): a live cadence of
    /// a job above zero and shorter than it is refused, since the deployment refuses to start on such a cadence and a
    /// live setting must never keep the next restart from starting (the milestone reviewer's ruling on `T-030-04`).
    /// Left out, as `Targets::default()` leaves it, no cadence is refused here: a caller applying live settings passes
    /// it.
    pub tick_period_ms: Option<u64>,
    /// The deployment's validity window for a price, in seconds (`T-030-16`): a live `price_refresh` cadence shorter than
    /// it is refused, so each tuple appends at most one answer a window and the log can't grow without bound (the
    /// engineer's ruling of 2026-12-03), and since the deployment refuses to start on such a cadence. Left out, as
    /// `Targets::default()` leaves it, none is refused here: a caller applying live settings passes it.
    pub price_validity_seconds: Option<u64>,
}

/// What takes an older protocol version's cutover date: the module platform's admission of a release assertion.
pub trait Cutovers {
    /// Puts the older protocol version `version` in force until `cutover`.
    fn set_cutover(&mut self, version: &str, cutover: &str);
}

impl<W: rutent_prov::module::platform::World> Cutovers
    for rutent_prov::module::platform::Platform<W>
{
    fn set_cutover(&mut self, version: &str, cutover: &str) {
        rutent_prov::module::platform::Platform::set_cutover(self, version, cutover);
    }
}

/// The catalogue's key for the router's tuple: an exchange where both ends are one node in two assets, a reserve where
/// an end is an outer node, and a ramp where both ends are inner nodes of one asset.
pub fn catalogue_tuple(tuple: &TupleKey) -> CatalogueTuple {
    let (from, to) = (&tuple.from, &tuple.to);
    let category = if from.node == to.node && from.asset.id != to.asset.id {
        Category::Exchange
    } else if matches!(from.node, NodeRef::Outer(_)) || matches!(to.node, NodeRef::Outer(_)) {
        Category::Reserve
    } else {
        Category::Ramp
    };
    CatalogueTuple {
        category,
        origin: Endpoint::from(&from.node),
        destination: Endpoint::from(&to.node),
        asset: from.asset.id.clone(),
        to_asset: (category == Category::Exchange).then(|| to.asset.id.clone()),
    }
}

impl Settings {
    /// None set: the deployment's own bounds, the catalogue's and the schedule's defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// The settings rebuilt from `history`, the log's own entries, as a Core that reopens reads them: each `set_setting`
    /// effect whose result isn't `failed`, in the log's order. An effect with no result was applied when it was set (the
    /// result is appended after the setting takes effect), so it stands after a restart as it stood before
    /// ([`Settings::reopen`] appends its missing result; M2 of #337's review). A deposit wait above its ceiling, which no
    /// command sets, is never taken.
    pub fn reopened(history: &[(Receipt, Entry)]) -> Self {
        let failed: std::collections::BTreeSet<String> = history
            .iter()
            .filter_map(|(_, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what: What::Result { effect },
                    outcome: Outcome::Failed {},
                    ..
                }) => Some(receipt_key(effect)),
                _ => None,
            })
            .collect();
        let mut settings = Settings::new();
        for (receipt, entry) in history {
            if let Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ChangeCatalogue {
                                change: CatalogueChange::SetSetting,
                                setting: Some(setting),
                                ..
                            },
                        ..
                    },
                ..
            }) = entry
                && !failed.contains(&receipt_key(receipt))
                && !above_ceiling(setting)
            {
                settings.take(setting);
            }
        }
        settings
    }

    /// The cutovers the log holds, folded once in log order ([`CutoverTimeline`]), so what each segment began under is read
    /// from it without folding the log's settings again for each segment (`T-020-67`, the milestone reviewer's check of
    /// `T-020-54`).
    pub fn cutover_timeline(history: &[(Receipt, Entry)]) -> CutoverTimeline {
        let mut failed_at: BTreeMap<String, usize> = BTreeMap::new();
        for (at, (_, entry)) in history.iter().enumerate() {
            if let Entry::Verified(VerifiedEntry {
                what: What::Result { effect },
                outcome: Outcome::Failed {},
                ..
            }) = entry
            {
                failed_at.entry(receipt_key(effect)).or_insert(at);
            }
        }
        let mut steps = Vec::new();
        for (at, (receipt, entry)) in history.iter().enumerate() {
            if let Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ChangeCatalogue {
                                change: CatalogueChange::SetSetting,
                                setting: Some(setting),
                                ..
                            },
                        ..
                    },
                ..
            }) = entry
                && let OperatorSetting::Cutover { version, cutover } = &**setting
            {
                steps.push(CutoverStep {
                    at,
                    version: version.as_str().to_owned(),
                    cutover: cutover.as_str().to_owned(),
                    failed_at: failed_at.get(&receipt_key(receipt)).copied(),
                });
            }
        }
        CutoverTimeline { steps }
    }

    /// The settings rebuilt from Core's log, with the result of each `set_setting` effect the log holds none of
    /// completed, by `core`, from what its target answers now (`T-020-66`, the milestone reviewer's Low): the setting is
    /// applied to `targets` again, `done` where they take it and `failed` where they refuse it (the catalogue won't list
    /// a node a provider declared private), so a reopened Core holds what a Core that ran on would, never a listing the
    /// catalogue refused as the operator's (M2 of #337's review completed every one `done`). Then the settings are
    /// rebuilt from the completed log, as [`Settings::reopened`] reads it.
    ///
    /// # Errors
    ///
    /// The log's, appending a missing result; the settings are rebuilt from what it took whatever it answers.
    pub fn reopen(
        log: &mut dyn Journal,
        clock: &dyn Clock,
        core: &Actor,
        targets: &mut Targets<'_>,
    ) -> (Self, Result<usize, AppendFailure>) {
        let history = log.history();
        let resulted: std::collections::BTreeSet<String> = history
            .iter()
            .filter_map(|(_, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what: What::Result { effect },
                    ..
                }) => Some(receipt_key(effect)),
                _ => None,
            })
            .collect();
        let unfinished: Vec<(Receipt, OperatorSetting)> = history
            .iter()
            .filter_map(|(receipt, entry)| match entry {
                Entry::Verified(VerifiedEntry {
                    what:
                        What::Effect {
                            action:
                                Action::ChangeCatalogue {
                                    change: CatalogueChange::SetSetting,
                                    setting: Some(setting),
                                    ..
                                },
                            ..
                        },
                    ..
                }) if !resulted.contains(&receipt_key(receipt)) => {
                    Some((receipt.clone(), (**setting).clone()))
                }
                _ => None,
            })
            .collect();
        let completed = (|| {
            for (effect, setting) in &unfinished {
                let outcome = match apply_one(setting, targets) {
                    Ok(()) if !above_ceiling(setting) => Outcome::Done {},
                    _ => Outcome::Failed {},
                };
                journal::append(
                    log,
                    journal::verified(
                        core,
                        What::Result {
                            effect: effect.clone(),
                        },
                        &now(clock)?,
                        outcome,
                    ),
                )?;
            }
            Ok(unfinished.len())
        })();
        (Settings::reopened(&log.history()), completed)
    }

    /// Sets `asked.setting`, as policy decides, by the decision's caller: Core asks the decision itself, records the
    /// effect before it applies the setting, to these settings and to `targets`, and records its result after. The
    /// effect's receipt.
    ///
    /// # Errors
    ///
    /// A deposit wait above its ceiling, refused before policy is asked; a refusal of policy's; the log's.
    pub fn set(
        &mut self,
        log: &mut dyn Log,
        decisions: &mut dyn Decisions,
        clock: &dyn Clock,
        fresh: &mut dyn Fresh,
        targets: &mut Targets<'_>,
        asked: &SettingAsked<'_>,
    ) -> Result<Receipt, SettingRefused> {
        // A setting about a provider names it; one about the whole deployment names the operator's party, whose login
        // asks.
        let provider = asked
            .setting
            .provider()
            .cloned()
            .unwrap_or_else(|| asked.caller.party.clone());
        let action = Action::ChangeCatalogue {
            change: CatalogueChange::SetSetting,
            provider,
            version: None,
            tuple: None,
            class: None,
            advertising_keys: Vec::new(),
            statement_key: None,
            setting: Some(Box::new(asked.setting.clone())),
            versions: Vec::new(),
            public_network: None,
        };
        let at = now(clock)?;
        let request = DecisionRequest {
            request: fresh.id(),
            caller: asked.caller.clone(),
            action: action.clone(),
            at: at.clone(),
        };
        let decision = decisions.decide(&request)?;
        let Some(permit) = decision.permit() else {
            return Err(SettingRefused::NotPermitted(decision.outcome));
        };
        // Policy first, so a refused caller's attempt is recorded whatever it asked (L4 of #337's review); a permitted
        // deposit wait above its ceiling takes no effect.
        if above_ceiling(asked.setting) {
            return Err(SettingRefused::AboveCeiling {
                ceiling: DEPOSIT_WAIT_CEILING_SECONDS,
            });
        }
        // A node is unlisted only while nothing of Core's rests at it or moves through it (`T-020-65`, the rule in
        // `F-020`'s notes): an unlist would regrade a segment in flight there as non-public and let a publisher claim
        // the node as private, so it is refused while either could matter, and where the segments can't be read.
        if let OperatorSetting::PublicNode {
            node,
            listed: false,
            ..
        } = asked.setting
            && targets
                .segments
                .as_deref()
                .is_none_or(|segments| segments.touches_node(&node.network))
        {
            return Err(SettingRefused::Rests {
                node: node.network.clone(),
            });
        }
        let receipt = journal::append(
            log,
            journal::verified(
                asked.core,
                What::Effect {
                    action: action.clone(),
                    decision: permit.clone(),
                },
                &now(clock)?,
                Outcome::ToTakeEffect {},
            ),
        )?;
        let effect = Effect {
            action,
            decision: permit,
            receipt,
        };
        let applied = self.apply_effect(&effect, targets);
        journal::append(
            log,
            journal::verified(
                asked.core,
                What::Result {
                    effect: effect.receipt.clone(),
                },
                &now(clock)?,
                match applied {
                    Ok(()) => Outcome::Done {},
                    Err(_) => Outcome::Failed {},
                },
            ),
        )?;
        applied.map_err(SettingRefused::NotTaken)?;
        Ok(effect.receipt)
    }

    /// Applies the setting `effect` permits, to these settings and to `targets`; anything but a `set_setting` sets
    /// nothing.
    fn apply_effect(&mut self, effect: &Effect, targets: &mut Targets<'_>) -> Result<(), String> {
        let Action::ChangeCatalogue {
            change: CatalogueChange::SetSetting,
            setting: Some(setting),
            ..
        } = &effect.action
        else {
            return Ok(());
        };
        // Applied first: a setting its target refuses is no setting of the operator's, and its result is `failed`.
        apply_one(setting, targets)?;
        self.take(setting);
        Ok(())
    }

    /// Takes `setting` into these settings, in place of any earlier one for the same thing.
    fn take(&mut self, setting: &OperatorSetting) {
        match setting {
            OperatorSetting::OperatorFee { formula } => self.fee = Some(formula.clone()),
            OperatorSetting::SlippageLimit { limit } => {
                self.slippage.retain(|l| l.tuple != limit.tuple);
                self.slippage.push(limit.clone());
            }
            OperatorSetting::EvidenceFloor { tuple, grade } => {
                self.floors.retain(|(t, _)| t != tuple);
                self.floors.push((tuple.clone(), *grade));
            }
            OperatorSetting::PublicNode {
                node,
                listed,
                confirmations,
            } => {
                self.public_nodes.insert(
                    node.network.clone(),
                    PublicNode {
                        listed: *listed,
                        confirmations: confirmations.map(Count::get),
                    },
                );
            }
            OperatorSetting::ProviderCeiling { ceiling } => {
                self.provider_ceilings
                    .retain(|c| !(c.provider == ceiling.provider && c.asset == ceiling.asset));
                self.provider_ceilings.push(ceiling.clone());
            }
            OperatorSetting::PublisherCeiling { ceiling } => {
                self.publisher_ceilings
                    .retain(|c| !(c.publisher == ceiling.publisher && c.asset == ceiling.asset));
                self.publisher_ceilings.push(ceiling.clone());
            }
            OperatorSetting::Cadence {
                job,
                seconds,
                provider,
            } => match provider {
                Some(provider) => {
                    self.status_cadences
                        .insert(provider.as_str().to_owned(), seconds.get());
                }
                None => {
                    self.cadences.insert(job.as_str().to_owned(), seconds.get());
                }
            },
            OperatorSetting::Cutover { version, cutover } => {
                self.cutovers
                    .insert(version.as_str().to_owned(), cutover.clone());
            }
            OperatorSetting::DepositWait { seconds } => self.deposit_wait = Some(*seconds),
        }
    }

    /// Applies every setting held to `targets`, as a reopened Core does once its parts are put together again.
    pub fn apply(&self, targets: &mut Targets<'_>) {
        for (tuple, grade) in &self.floors {
            let _ = apply_one(
                &OperatorSetting::EvidenceFloor {
                    tuple: tuple.clone(),
                    grade: *grade,
                },
                targets,
            );
        }
        for (node, set) in &self.public_nodes {
            if let Some(catalogue) = targets.catalogue.as_deref_mut() {
                let _ = list(catalogue, node, set.listed);
            }
        }
        if let Some(cadences) = targets.cadences.as_deref_mut() {
            for (job, seconds) in &self.cadences {
                if let Some(job) = Job::named(job) {
                    cadences.set(job, *seconds);
                }
            }
            for (provider, seconds) in &self.status_cadences {
                cadences.set_status_of(provider, *seconds);
            }
        }
        if let Some(segments) = targets.segments.as_deref_mut()
            && let Some(seconds) = self.cadences.get(Job::PublishersRecords.name())
        {
            segments.set_record_retry_seconds(*seconds);
        }
        if let Some(catalogue) = targets.catalogue.as_deref_mut() {
            for (version, cutover) in &self.cutovers {
                catalogue.set_cutover(version, cutover.as_str());
            }
        }
        if let Some(platform) = targets.platform.as_deref_mut() {
            for (version, cutover) in &self.cutovers {
                platform.set_cutover(version, cutover.as_str());
            }
        }
        if let (Some(arrivals), Some(seconds)) =
            (targets.arrivals.as_deref_mut(), self.deposit_wait)
        {
            arrivals.set_deposit_wait(seconds);
        }
        if let (Some(reversals), Some(seconds)) = (
            targets.reversals.as_deref_mut(),
            self.reversal_retry_seconds(),
        ) {
            reversals.set_retry_seconds(seconds);
        }
    }

    /// How often a reversal is asked again, where the operator set it (`reversal_retries`, `T-020-61`): `None` leaves
    /// Core's own default ([`crate::reversal::DEFAULT_REVERSAL_RETRY_SECONDS`]).
    pub fn reversal_retry_seconds(&self) -> Option<u64> {
        self.cadences.get(REVERSAL_RETRIES_JOB).copied()
    }

    /// The router's bounds: the deployment's own, `base`, with the operator's fee, slippage limits and ceilings in
    /// place of its, each setting standing for its tuple, provider and asset, or publisher and asset.
    pub fn bounds(&self, base: &PolicyBounds) -> PolicyBounds {
        let mut bounds = base.clone();
        // The older protocol versions in force, each with the operator's cutover date: the router judges the snapshot's
        // statements by them (`REQ-PRT-4`, `T-020-54`). A cutover set for the current version is no older version.
        for (version, cutover) in &self.cutovers {
            if version == bounds.protocol_version.as_str() {
                continue;
            }
            if let Some(known) = bounds
                .older_protocol_versions
                .iter_mut()
                .find(|o| o.version.as_str() == version)
            {
                known.cutover = cutover.clone();
            } else if let Some(older) = rutent_contracts::router_api::ProtocolVersion::new(version)
            {
                bounds.older_protocol_versions.push(
                    rutent_contracts::router_api::OlderProtocolVersion {
                        version: older,
                        cutover: cutover.clone(),
                    },
                );
            }
        }
        if let Some(fee) = &self.fee {
            bounds.operator_fee = fee.clone();
        }
        for limit in &self.slippage {
            bounds.slippage_limits.retain(|l| l.tuple != limit.tuple);
            bounds.slippage_limits.push(limit.clone());
        }
        for ceiling in &self.provider_ceilings {
            bounds
                .provider_ceilings
                .retain(|c| !(c.provider == ceiling.provider && c.asset == ceiling.asset));
            bounds.provider_ceilings.push(ceiling.clone());
        }
        for ceiling in &self.publisher_ceilings {
            bounds
                .publisher_ceilings
                .retain(|c| !(c.publisher == ceiling.publisher && c.asset == ceiling.asset));
            bounds.publisher_ceilings.push(ceiling.clone());
        }
        bounds
    }

    /// The evidence floor the operator set on `tuple`, if any.
    pub fn evidence_floor(&self, tuple: &TupleKey) -> Option<EvidenceGrade> {
        self.floors
            .iter()
            .find(|(t, _)| t == tuple)
            .map(|(_, grade)| *grade)
    }

    /// The operator's settings of the public node `node`, if it set any.
    pub fn public_node(&self, node: &str) -> Option<PublicNode> {
        self.public_nodes.get(node).copied()
    }

    /// Each public node's `confirmations`, by network, as the operator set them last, and none for a node without.
    pub fn confirmations(&self) -> impl Iterator<Item = (&str, Option<u64>)> {
        self.public_nodes
            .iter()
            .map(|(network, node)| (network.as_str(), node.confirmations))
    }

    /// The cadence the operator set for the job named `job`, in whole seconds, if any.
    pub fn cadence(&self, job: &str) -> Option<u64> {
        self.cadences.get(job).copied()
    }

    /// The status cadence the operator set for `provider`, in whole seconds, if any.
    pub fn status_cadence(&self, provider: &str) -> Option<u64> {
        self.status_cadences.get(provider).copied()
    }

    /// The protocol versions in force under these settings: `current`, and each older one until the cutover the operator
    /// set (`REQ-PRT-4`). Built from the log up to a segment's start, it is what the segment began under.
    pub fn protocol_versions(
        &self,
        current: &str,
    ) -> rutent_contracts::provider_role::ProtocolVersions {
        self.cutovers.iter().fold(
            rutent_contracts::provider_role::ProtocolVersions::only(current),
            |versions, (version, cutover)| versions.with_older(version.as_str(), cutover.as_str()),
        )
    }

    /// Puts only the operator's public-node listings into `targets`' catalogue: each node listed or taken off as the
    /// operator set it. A reopened Core does it before it lists its providers again, so an advertisement is judged by the
    /// public list it was judged by live: a private claim of a node the operator listed stays refused (`REQ-CAT-23`,
    /// `T-020-49`).
    pub fn apply_listings(&self, targets: &mut Targets<'_>) {
        if let Some(catalogue) = targets.catalogue.as_deref_mut() {
            for (node, set) in &self.public_nodes {
                let _ = list(catalogue, node, set.listed);
            }
        }
    }

    /// Puts only the cutovers into `targets`' catalogue and platform, as a reopened Core must before it lists its
    /// providers again or judges what its log holds: an advertisement or a result taken before its cutover is read by it
    /// still (`REQ-PRT-4`, `T-020-54`).
    pub fn apply_cutovers(&self, targets: &mut Targets<'_>) {
        for (version, cutover) in &self.cutovers {
            if let Some(catalogue) = targets.catalogue.as_deref_mut() {
                catalogue.set_cutover(version, cutover.as_str());
            }
            if let Some(platform) = targets.platform.as_deref_mut() {
                platform.set_cutover(version, cutover.as_str());
            }
        }
    }

    /// The cutover date the operator set for the older protocol version `version`, if any (the catalogue holds it, `T-020-54`).
    pub fn cutover(&self, version: &str) -> Option<&Timestamp> {
        self.cutovers.get(version)
    }

    /// The deposit wait the operator set, if it did.
    pub fn deposit_wait(&self) -> Option<Count> {
        self.deposit_wait
    }
}

/// Applies one setting to `targets`: an evidence floor, a listed public node and a protocol version's cutover to the
/// catalogue, a cadence to the
/// schedule, the deposit wait to arrivals. The bounds and a node's confirmations are read from the settings.
fn apply_one(setting: &OperatorSetting, targets: &mut Targets<'_>) -> Result<(), String> {
    match setting {
        OperatorSetting::EvidenceFloor { tuple, grade } => {
            if let Some(catalogue) = targets.catalogue.as_deref_mut() {
                catalogue.set_evidence_floor(catalogue_tuple(tuple), *grade);
            }
        }
        OperatorSetting::PublicNode {
            node,
            listed,
            confirmations,
        } => {
            // A light client's network is final on its relay chain's finality, which no count stands for: refused
            // before anything changes, so the setting's result is `failed` and it isn't the operator's.
            if let Some(readers) = targets.readers.as_deref_mut() {
                if confirmations.is_some() && readers.lists_a_light_client(&node.network) {
                    return Err(format!(
                        "{} is read by a light client, final on its relay chain: it takes no confirmations",
                        node.network
                    ));
                }
                // A network read through an RPC pool is final at the depth its running reader declared, which the
                // reader host's configuration sets: another count, taken live, would leave the reader answering final
                // at its own depth until the next start-up check, which then holds the network off every route. Refused
                // before anything changes (`T-031-03` part 2); the depth changes with the reader host's configuration.
                if let Some(depth) = confirmations
                    .and_then(|count| readers.runs_at_another_depth(&node.network, count.get()))
                {
                    return Err(format!(
                        "{} is read through an RPC pool whose running reader is final at {depth} confirmations: change its depth in the reader host's configuration first",
                        node.network
                    ));
                }
                readers.set_confirmations(&node.network, confirmations.map(Count::get));
            }
            if let Some(catalogue) = targets.catalogue.as_deref_mut() {
                list(catalogue, &node.network, *listed)?;
            }
        }
        OperatorSetting::Cadence {
            job,
            seconds,
            provider,
        } => {
            // How often a reversal is asked again is the reversals' own cadence, no job on the schedule (`T-020-61`).
            if job.as_str() == REVERSAL_RETRIES_JOB && provider.is_none() {
                if let Some(reversals) = targets.reversals.as_deref_mut() {
                    reversals.set_retry_seconds(seconds.get());
                }
                return Ok(());
            }
            // A job's cadence above zero and shorter than the timer's period is refused before anything changes: the
            // deployment would refuse to start on it (`T-030-04`). Zero is every tick, which no period is longer than.
            if provider.is_none()
                && let Some(named) = Job::named(job.as_str())
                && let Some(period_ms) = targets.tick_period_ms
                && seconds.get() > 0
                && u128::from(seconds.get()) * 1000 < u128::from(period_ms)
            {
                return Err(format!(
                    "the {} cadence of {} s is shorter than the timer's period of {period_ms} ms: lower the period in the core host's settings first",
                    named.name(),
                    seconds.get()
                ));
            }
            // The price refresh's cadence is never shorter than a price's validity window (`T-030-16`).
            if provider.is_none()
                && Job::named(job.as_str()) == Some(Job::PriceRefresh)
                && let Some(window) = targets.price_validity_seconds
                && seconds.get() < window
            {
                return Err(format!(
                    "the price_refresh cadence of {} s is shorter than a price's validity window of {window} s",
                    seconds.get()
                ));
            }
            if let Some(cadences) = targets.cadences.as_deref_mut() {
                match provider {
                    Some(provider) if job.as_str() == STATUS_ASKS_JOB => {
                        cadences.set_status_of(provider.as_str(), seconds.get());
                    }
                    Some(_) => {}
                    None => {
                        if let Some(job) = Job::named(job.as_str()) {
                            cadences.set(job, seconds.get());
                        }
                    }
                }
            }
            // The segments ask a node-record read again on the publishers' records' cadence (`T-020-67`).
            if provider.is_none()
                && Job::named(job.as_str()) == Some(Job::PublishersRecords)
                && let Some(segments) = targets.segments.as_deref_mut()
            {
                segments.set_record_retry_seconds(seconds.get());
            }
        }
        OperatorSetting::DepositWait { seconds } => {
            if let Some(arrivals) = targets.arrivals.as_deref_mut() {
                arrivals.set_deposit_wait(*seconds);
            }
        }
        // The older version is in force in the catalogue until the date, and a statement under it is void from then
        // on (`REQ-PRT-4`, `THR-64`).
        OperatorSetting::Cutover { version, cutover } => {
            if let Some(catalogue) = targets.catalogue.as_deref_mut() {
                catalogue.set_cutover(version.as_str(), cutover.as_str());
            }
            if let Some(platform) = targets.platform.as_deref_mut() {
                platform.set_cutover(version.as_str(), cutover.as_str());
            }
        }
        OperatorSetting::OperatorFee { .. }
        | OperatorSetting::SlippageLimit { .. }
        | OperatorSetting::ProviderCeiling { .. }
        | OperatorSetting::PublisherCeiling { .. } => {}
    }
    Ok(())
}

/// Puts `node` on the catalogue's public list, or takes it off, as the operator's setting says. Until `T-020-59`'s
/// listing change replaces it, unlisting is this setting's.
fn list(catalogue: &mut Catalogue, node: &str, listed: bool) -> Result<(), String> {
    if listed {
        catalogue
            .add_public_node(node)
            .map_err(|e| format!("the catalogue refuses to list {node} public: {e:?}"))
    } else {
        catalogue.remove_public_node(node);
        Ok(())
    }
}

/// Whether `setting` is a deposit wait above its ceiling, which no command sets and no reopening takes.
fn above_ceiling(setting: &OperatorSetting) -> bool {
    matches!(setting, OperatorSetting::DepositWait { seconds } if seconds.get() > DEPOSIT_WAIT_CEILING_SECONDS)
}

fn receipt_key(receipt: &Receipt) -> String {
    serde_json::to_string(receipt).unwrap_or_default()
}

/// Core's clock, as a timestamp.
fn now(clock: &dyn Clock) -> Result<Timestamp, AppendFailure> {
    clock
        .now()
        .timestamp()
        .ok_or(AppendFailure::Refused(journal::NO_TIME))
}

/// One cutover setting the log holds: where its effect is, and where its result says `failed`, if it does.
#[derive(Debug, Clone)]
struct CutoverStep {
    at: usize,
    version: String,
    cutover: String,
    failed_at: Option<usize>,
}

/// The cutovers the log holds, in log order: what a segment whose start effect is at an index began under is what stood
/// before it ([`CutoverTimeline::versions_at`]), the same as folding `Settings::reopened` over the log up to that index.
#[derive(Debug, Clone, Default)]
pub struct CutoverTimeline {
    steps: Vec<CutoverStep>,
}

impl CutoverTimeline {
    /// The protocol versions in force as the log stood before the entry at `start`: `current`, and each older one until the
    /// cutover set then (a later setting of one version standing, one whose result was `failed` before `start` not).
    pub fn versions_at(
        &self,
        start: usize,
        current: &str,
    ) -> rutent_contracts::provider_role::ProtocolVersions {
        let mut standing: BTreeMap<&str, &str> = BTreeMap::new();
        for step in self.steps.iter().take_while(|step| step.at < start) {
            if step.failed_at.is_none_or(|failed| failed >= start) {
                standing.insert(&step.version, &step.cutover);
            }
        }
        standing.into_iter().fold(
            rutent_contracts::provider_role::ProtocolVersions::only(current),
            |versions, (version, cutover)| versions.with_older(version, cutover),
        )
    }
}
