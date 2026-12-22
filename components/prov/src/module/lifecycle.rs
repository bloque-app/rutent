//! The lifecycle of each provider's accepted releases (`T-013-06`; `REQ-MDL-4`, `REQ-MDL-5`, `REQ-MDL-14`,
//! `REQ-MDL-19`, `REQ-MDL-20`, `INV-8`, ADR-0014): which version is in force, the release staged beside it, the
//! segments in flight and the version each runs on, the operator's marks on versions, and every decision with its
//! actor. It is pure: it starts and stops no process. The platform asks it which version each operation runs on
//! and which versions must have a process ([`Lifecycle::wanted`]), and makes it so.
//!
//! - **Staging.** With a [`Staging`] policy set, an accepted release of a provider that already has a version in
//!   force is staged beside it, never put in force at once: a share of the segments that begin from then on run
//!   on it, and the rest on the version in force. It is put in force only by the operator's decision,
//!   [`Lifecycle::promote`], and only once both the time window has passed and the staged version has *answered*
//!   the minimum number of operations, so a provider with little traffic stays staged until its minimum is observed
//!   (`PLAN.md` §6.2 risk 7). **What counts** (`T-013-11`, `REQ-MDL-4`): an operation the version's module answered
//!   with a result that says what became of it, done or failed, or answers the question asked (a dry run's quote, a
//!   balance, a judgement). Never one the platform refused after the module ran (a bad or oversized output, a limit,
//!   a stop), and never one the module answered with a refusal of its own or with an outcome unknown or not known:
//!   those are refusals, reported apart in [`Counts::refused`], so a version that refuses everything never reaches
//!   its minimum. An operation refused before it reached a running process counts as neither, and so does a status
//!   question, which asks about an operation already counted. A dry run a staged version answers counts as an answer,
//!   as the form's reading takes it. [`Lifecycle::roll_back`] ends the staging instead, and the version in force stays.
//!   While a release is staged no other is admitted, and no version is marked stale, since a stale mark would move
//!   segments past the staging (`THR-16`).
//! - **Segments.** A segment begins on one version ([`Lifecycle::begin_segment`]) and runs on it until it ends,
//!   whatever is accepted, staged or put in force meanwhile. It moves only to the version in force, which was
//!   accepted, and only when the operator marks its version stale; each move is recorded in the segment's
//!   [`SegmentRecord`] (`REQ-MDL-5`, `REQ-MDL-19`). A segment on a revoked version finishes on it unless the operator
//!   marks that version stale, which moves it as any stale mark does and keeps the version revoked, so segments are
//!   never stranded on a release that no longer runs; one on a version declared actively exploited is refused and not
//!   moved (`REQ-MDL-20`; the stale case is `amendments/AMD-024`, held). A version is marked stale once.
//! - **Transactions.** A segment is known by its transaction, which is identified once: a transaction a segment
//!   holds, or held, never begins another, and an operation naming it at another provider or after its segment
//!   ended is refused (`REQ-MDL-14`, `INV-8`).
//! - **Decisions.** Withdrawing a waiting release, promoting, rolling back, revoking, marking stale and declaring
//!   exploited are each recorded with their actor and the caller's clock ([`Decision`]). Going back to an older
//!   version happens only by one of them, never by publishing (`REQ-MDL-4`). Who may take each is the
//!   authorisation policy's (`REQ-AUZ-6`); the platform records who did.
//!
//! An operation whose transaction no segment began runs on the version in force, as every operation did before
//! segments, and doesn't count towards a staging.
//!
//! This is the platform's admission lifecycle, a `DEC-20` path.

use std::collections::{BTreeMap, BTreeSet};

use rutent_contracts::module_interface::{Identifier, PlatformRefusal};

use crate::catalogue::Instant;

/// The prefix of a per-transaction state key: `transaction/<transaction>/<entry>` is the entry of that transaction
/// alone, readable only while the platform handles one of its operations (`REQ-MDL-10`). Any other key is the
/// provider's shared state.
pub const TRANSACTION_STATE: &str = "transaction/";

/// Whether an operation of `transaction` may read the state entry `key`: a shared entry, or one of its own
/// transaction's. The transaction is the one the platform is handling, never one the module names; an operation
/// that names none (a verifier's judgement) reads no transaction's entry, and nor does one whose identifier holds
/// a `/`, which would make another transaction's entry look like its own (`a` and `a/b`).
pub fn state_readable(key: &str, transaction: &str) -> bool {
    match key.strip_prefix(TRANSACTION_STATE) {
        None => true,
        Some(rest) => {
            !transaction.is_empty()
                && !transaction.contains('/')
                && rest
                    .split_once('/')
                    .is_some_and(|(owner, _)| owner == transaction)
        }
    }
}

/// The share of new segments a staged release takes by default: 10 percent.
pub const DEFAULT_SHARE: u8 = 10;

/// The time window a staged release is observed for by default, in seconds: one day.
pub const DEFAULT_WINDOW: u64 = 86_400;

/// The operations a staged release must have run, by default, before it may be put in force.
pub const DEFAULT_MINIMUM: u64 = 100;

/// The staging every platform starts with (ADR-0014): [`DEFAULT_SHARE`], [`DEFAULT_WINDOW`] and
/// [`DEFAULT_MINIMUM`]. A deployment's settings may change it; no upgrade is put in force at once unless staging is
/// turned off.
pub const DEFAULT_STAGING: Staging = Staging {
    share: DEFAULT_SHARE,
    window: DEFAULT_WINDOW,
    minimum: DEFAULT_MINIMUM,
};

/// How an upgrade is staged (ADR-0014): the share of new segments the staged release takes, and what must be
/// observed of it before it may be put in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Staging {
    share: u8,
    window: u64,
    minimum: u64,
}

impl Staging {
    /// A policy giving the staged release `share` percent of the segments that begin, from 1 to 100, and
    /// requiring, before it is put in force, `window` seconds of the caller's clock since it was staged and
    /// `minimum` operations it answered. `None` for a share outside 1 to 100.
    pub fn new(share: u8, window: u64, minimum: u64) -> Option<Self> {
        (1..=100).contains(&share).then_some(Self {
            share,
            window,
            minimum,
        })
    }

    /// The share, in percent.
    pub fn share(&self) -> u8 {
        self.share
    }

    /// The time window, in seconds.
    pub fn window(&self) -> u64 {
        self.window
    }

    /// The minimum observation volume, in operations answered.
    pub fn minimum(&self) -> u64 {
        self.minimum
    }
}

/// Where an accepted release goes once its process starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// In force: new segments and unsegmented operations run on it.
    InForce,
    /// Staged beside the version in force, on a share of new segments.
    Staged,
}

/// What one version did during a staging.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Segments that began on it.
    pub segments: u64,
    /// Operations it answered: what a staged version is promoted on.
    pub answered: u64,
    /// Operations that reached it and came to no answer: refused by the platform after the module ran, or answered
    /// by the module with a refusal of its own, an outcome unknown or one not known. Never counted towards a
    /// promotion.
    pub refused: u64,
}

impl Counts {
    /// Operations it handled, answered or refused. Not what a promotion reads: that is [`Counts::answered`].
    pub fn handled(&self) -> u64 {
        self.answered + self.refused
    }
}

/// What has been observed of a staged release and of the version in force beside it, since it was staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// The staged version.
    pub staged: String,
    /// The version in force beside it.
    pub in_force: String,
    /// When it was staged, by the caller's clock.
    pub since: Instant,
    /// The policy it was staged under.
    pub policy: Staging,
    /// What the staged version did.
    pub staged_counts: Counts,
    /// What the version in force did meanwhile.
    pub in_force_counts: Counts,
}

/// The operator's mark on a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Takes no new segment; segments in flight on it finish on it, unless the operator marks it stale: they then
    /// move to the version in force, and the mark stays `Revoked` (`REQ-MDL-20`).
    Revoked,
    /// Revoked, and runs nothing more: segments on it are refused (`REQ-MDL-20`).
    Exploited,
    /// Its segments run on the version in force (`REQ-MDL-19`). A revoked version marked stale keeps
    /// [`Mark::Revoked`]; its stale mark is the recorded [`DecisionKind::MarkedStale`] ([`Lifecycle::is_marked_stale`]).
    Stale,
}

/// What a recorded decision did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionKind {
    /// A release waiting for its fresh acceptance was withdrawn.
    Withdrawn,
    /// The staged release was put in force.
    Promoted,
    /// The staged release was rolled back: revoked, the version in force staying.
    RolledBack,
    /// The version was revoked.
    Revoked,
    /// The version was marked stale.
    MarkedStale,
    /// The version was declared actively exploited.
    DeclaredExploited,
    /// The version was put back in force, the one in force having been revoked.
    Reinstated,
    /// The operator confirmed a provider's releases after a restart the record couldn't vouch for (`T-013-11`).
    Confirmed,
}

/// One recorded lifecycle decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The provider.
    pub provider: String,
    /// The version it was about.
    pub version: String,
    /// What it did.
    pub kind: DecisionKind,
    /// Who took it.
    pub by: Identifier,
    /// When, by the caller's clock.
    pub at: Instant,
}

/// Why a segment moved to another version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveReason {
    /// Its version was marked stale (`REQ-MDL-19`).
    Stale,
}

/// One move of a segment from a version to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    /// The version it ran on.
    pub from: String,
    /// The version it runs on from then on, the one in force.
    pub to: String,
    /// Why.
    pub reason: MoveReason,
    /// When, by the caller's clock.
    pub at: Instant,
}

/// The record of one segment: its transaction, its provider, the version it began on, the one it runs on, and
/// every move between them (`REQ-MDL-5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentRecord {
    /// The transaction.
    pub transaction: String,
    /// The provider.
    pub provider: String,
    /// The version it began on.
    pub began_on: String,
    /// The version it runs on.
    pub runs_on: String,
    /// Its moves, in order.
    pub moves: Vec<Move>,
}

/// Why a lifecycle decision was refused. Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleRefusal {
    /// `by` is no identifier.
    NoActor,
    /// The provider has no accepted release of that version.
    NoSuchVersion,
    /// No release of the provider is staged.
    NotStaged,
    /// The staging's time window hasn't passed: it does at `until`, by the caller's clock.
    WindowOpen {
        /// When it does.
        until: Instant,
    },
    /// The staged release has answered fewer operations than the minimum: refusals don't count (`T-013-11`).
    TooFewObserved {
        /// Operations it answered.
        observed: u64,
        /// The minimum.
        minimum: u64,
    },
    /// A release is staged: no version is marked stale until the staging ends (ADR-0014, `THR-16`).
    StagingInProgress,
    /// No version newer than it is in force for its segments to move to.
    NoNewerVersion,
    /// The version in force was first placed, staged or put in force, before it: an older version put back in force,
    /// as revoking the version in force does ([`Lifecycle::in_force_after`]). A stale mark moves segments only to a
    /// version placed after theirs (`REQ-MDL-19`); going back to an older one is a decision of its own (`REQ-MDL-4`).
    OlderInForce,
    /// The version is marked so already: revoked or exploited, for a revocation; exploited, for a declaration of
    /// it; exploited or marked stale before (revoked or not), for a stale mark.
    AlreadyMarked,
    /// The staged version has no live process, so it can't be put in force.
    StagedNotRunning,
    /// The platform couldn't write the decision to its record, so it wasn't taken: a restart would lose it
    /// (`T-013-10`). Nothing changed. Only promoting, rolling back and withdrawing are refused so; a decision that
    /// only restricts what runs is taken all the same ([`LifecycleRefusal::TakenUnrecorded`]).
    Unrecorded,
    /// The platform couldn't write the decision to its record, but the decision only restricts what runs, so it was
    /// taken all the same, in memory: a version declared exploited runs nothing and its process is stopped, a
    /// revoked one takes no new segment, a stale one's segments moved (`T-013-10`, `REQ-MDL-20`). Where it would
    /// have put another version back in force, it didn't: none is in force until the operator decides. It isn't
    /// durable: a restart loses it, so it is taken again once the platform reopens on a record it can write.
    TakenUnrecorded,
}

/// A release staged beside the version in force, as the platform's record holds it (`T-013-11`): since when, under
/// which policy, the share taken so far and what each version did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// The staged version.
    pub version: String,
    /// When it was staged, by the caller's clock.
    pub since: Instant,
    /// The policy it was staged under.
    pub policy: Staging,
    /// Segments that began since it was staged, and how many of them it took.
    pub began: u64,
    /// How many of those it took.
    pub taken: u64,
    /// What the staged version did.
    pub staged_counts: Counts,
    /// What the version in force did meanwhile.
    pub in_force_counts: Counts,
}

/// One provider's releases as the platform's record holds them (`T-013-11`): which were accepted, which version is in
/// force and which is staged, with the staging's counts. The operator's marks are the record's own entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseState {
    /// The versions accepted, each once, in the order they were accepted: the order they were first placed, staged or
    /// put in force ([`Lifecycle::in_force_after`]).
    pub accepted: Vec<String>,
    /// The version in force.
    pub in_force: Option<String>,
    /// Every version put in force, in order.
    pub history: Vec<String>,
    /// The staged release.
    pub staged: Option<Staged>,
}

impl ReleaseState {
    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.accepted.is_empty()
            && self.in_force.is_none()
            && self.history.is_empty()
            && self.staged.is_none()
    }
}

#[derive(Debug, Clone, Default)]
struct Releases {
    /// The versions accepted, each once, in the order they were: the order they were first placed
    /// ([`Lifecycle::started`] places only the newest).
    accepted: Vec<String>,
    in_force: Option<String>,
    /// Every version put in force, in order.
    history: Vec<String>,
    staged: Option<Staged>,
    marks: BTreeMap<String, Mark>,
}

impl Releases {
    /// Whether `later` was first placed, staged or put in force, after `version` was: accepted after it, since a release
    /// is placed only when it is accepted, if at all ([`Lifecycle::started`]). The first placing is what orders them: a
    /// version staged and only later put in force is placed by its staging, and one put back in force, pushed onto
    /// `history` again, is no newer for that. Promoting a staged version or putting one back in force places no
    /// version that wasn't placed before.
    fn placed_after(&self, later: &str, version: &str) -> bool {
        let at = |v: &str| self.accepted.iter().position(|a| a == v);
        matches!((at(later), at(version)), (Some(l), Some(v)) if l > v)
    }

    fn runs(&self, version: &str) -> bool {
        self.in_force.as_deref() == Some(version)
            || self.staged.as_ref().is_some_and(|s| s.version == version)
    }

    /// Takes `version` out of force or out of staging, as revoking it does: where `reinstate` says so, the version
    /// in force before it, if one is unmarked, is put back in force (a recorded decision of its own), and a staging
    /// of it ends. Without `reinstate`, no version is in force once the one in force is taken out.
    fn retire(&mut self, version: &str, reinstate: bool) -> Option<String> {
        if self.staged.as_ref().is_some_and(|s| s.version == version) {
            self.staged = None;
        }
        if self.in_force.as_deref() != Some(version) {
            return None;
        }
        let back = self
            .history
            .iter()
            .rev()
            .find(|v| v.as_str() != version && !self.marks.contains_key(v.as_str()))
            .filter(|_| reinstate)
            .cloned();
        self.in_force.clone_from(&back);
        if let Some(back) = &back {
            self.history.push(back.clone());
        }
        back
    }
}

/// The lifecycle of every provider's releases on one platform. See the module's documentation. It starts with
/// [`DEFAULT_STAGING`].
#[derive(Debug, Clone)]
pub struct Lifecycle {
    policy: Option<Staging>,
    providers: BTreeMap<String, Releases>,
    segments: BTreeMap<String, SegmentRecord>,
    ended: BTreeSet<String>,
    decisions: Vec<Decision>,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self {
            policy: Some(DEFAULT_STAGING),
            providers: BTreeMap::new(),
            segments: BTreeMap::new(),
            ended: BTreeSet::new(),
            decisions: Vec::new(),
        }
    }
}

impl Lifecycle {
    /// Sets how upgrades are staged, [`DEFAULT_STAGING`] at first; `None` puts an accepted release in force once
    /// it starts.
    pub fn set_staging(&mut self, policy: Option<Staging>) {
        self.policy = policy;
    }

    /// How upgrades are staged.
    pub fn staging(&self) -> Option<Staging> {
        self.policy
    }

    /// The provider's releases as they now stand, or `None` for a provider the lifecycle holds nothing of.
    pub fn release_state(&self, provider: &str) -> Option<ReleaseState> {
        let releases = self.providers.get(provider)?;
        Some(ReleaseState {
            accepted: releases.accepted.clone(),
            in_force: releases.in_force.clone(),
            history: releases.history.clone(),
            staged: releases.staged.clone(),
        })
    }

    /// Every provider the lifecycle holds anything of.
    pub fn providers(&self) -> impl Iterator<Item = &str> {
        self.providers.keys().map(String::as_str)
    }

    /// Holds `state` as the provider's releases, as the platform's record says they stood when the platform stopped
    /// (`T-013-11`): the accepted versions, the one in force, the staged one and its counts. The operator's marks are
    /// kept as they are. The processes come when each release is admitted again.
    pub fn restore_release_state(&mut self, provider: &str, state: ReleaseState) {
        let releases = self.providers.entry(provider.to_owned()).or_default();
        releases.accepted = state.accepted;
        releases.in_force = state.in_force;
        releases.history = state.history;
        releases.staged = state.staged;
    }

    /// The provider's release of `version` was accepted. It runs only once [`Lifecycle::started`] says so.
    pub fn accept(&mut self, provider: &str, version: &str) {
        let accepted = &mut self
            .providers
            .entry(provider.to_owned())
            .or_default()
            .accepted;
        if !accepted.iter().any(|a| a == version) {
            accepted.push(version.to_owned());
        }
    }

    /// Where the provider's next accepted release goes once it starts: staged, with a policy set and a version in
    /// force, and in force otherwise.
    pub fn placement(&self, provider: &str) -> Placement {
        let in_force = self
            .providers
            .get(provider)
            .is_some_and(|r| r.in_force.is_some());
        if self.policy.is_some() && in_force {
            Placement::Staged
        } else {
            Placement::InForce
        }
    }

    /// The provider's accepted release of `version` started, at the caller's clock `at`, and goes where
    /// `placement` says. A release that didn't start is never told here, so the version in force stays. Only the newest
    /// accepted release is placed, as it is accepted: one accepted before another goes nowhere, so the order releases
    /// are accepted in is the order they are first placed, which a stale mark reads ([`Lifecycle::in_force_after`]).
    pub fn started(&mut self, provider: &str, version: &str, placement: Placement, at: Instant) {
        let policy = self.policy;
        let releases = self.providers.entry(provider.to_owned()).or_default();
        // A version the operator marked, as a restarted platform reads it back before the release is admitted
        // again, is never put back in force or staged by starting: only a decision does that (`T-013-10`).
        if releases.accepted.last().map(String::as_str) != Some(version)
            || releases.marks.contains_key(version)
        {
            return;
        }
        match (placement, policy) {
            (Placement::Staged, Some(policy)) if releases.in_force.is_some() => {
                releases.staged = Some(Staged {
                    version: version.to_owned(),
                    since: at,
                    policy,
                    began: 0,
                    taken: 0,
                    staged_counts: Counts::default(),
                    in_force_counts: Counts::default(),
                });
            }
            _ => {
                releases.in_force = Some(version.to_owned());
                releases.history.push(version.to_owned());
            }
        }
    }

    /// The version's process could not be started where it was wanted: out of force or staging, with no
    /// replacement, so new segments find none.
    pub fn not_running(&mut self, provider: &str, version: &str) {
        if let Some(releases) = self.providers.get_mut(provider) {
            if releases.in_force.as_deref() == Some(version) {
                releases.in_force = None;
            }
            if releases
                .staged
                .as_ref()
                .is_some_and(|s| s.version == version)
            {
                releases.staged = None;
            }
        }
    }

    /// The provider's version in force.
    pub fn in_force(&self, provider: &str) -> Option<&str> {
        self.providers.get(provider)?.in_force.as_deref()
    }

    /// The provider's staged version.
    pub fn staged(&self, provider: &str) -> Option<&str> {
        self.providers
            .get(provider)?
            .staged
            .as_ref()
            .map(|s| s.version.as_str())
    }

    /// Whether the provider has an accepted release of `version`.
    pub fn is_accepted(&self, provider: &str, version: &str) -> bool {
        self.providers
            .get(provider)
            .is_some_and(|r| r.accepted.iter().any(|a| a == version))
    }

    /// The operator's mark on the provider's `version`.
    pub fn mark(&self, provider: &str, version: &str) -> Option<Mark> {
        self.providers.get(provider)?.marks.get(version).copied()
    }

    /// Whether the provider's version in force was first placed, staged or put in force, after `version` was: what a
    /// stale mark of `version` needs, so its segments never move back to an older version put back in force. The one rule
    /// [`Lifecycle::mark_stale`] refuses by (`LifecycleRefusal::OlderInForce`) and Core reads a stale mark's standing by.
    /// The order is the order of acceptance, which the platform's record holds; a release staged and then rolled back,
    /// or staged and not started again after a restart, was placed when it was staged. False where none is in force.
    pub fn in_force_after(&self, provider: &str, version: &str) -> bool {
        self.providers.get(provider).is_some_and(|releases| {
            releases
                .in_force
                .as_deref()
                .is_some_and(|in_force| releases.placed_after(in_force, version))
        })
    }

    /// Whether the provider's `version` was marked stale: its mark says so, or, for a version revoked before or after
    /// its stale mark, a recorded `MarkedStale` decision does. The decisions are the platform's record's, so this reads
    /// back the same after a restart.
    pub fn is_marked_stale(&self, provider: &str, version: &str) -> bool {
        self.mark(provider, version) == Some(Mark::Stale)
            || self.decisions.iter().any(|d| {
                d.kind == DecisionKind::MarkedStale
                    && d.provider == provider
                    && d.version == version
            })
    }

    /// What has been observed of the provider's staged release.
    pub fn observation(&self, provider: &str) -> Option<Observation> {
        let releases = self.providers.get(provider)?;
        let staged = releases.staged.as_ref()?;
        Some(Observation {
            staged: staged.version.clone(),
            in_force: releases.in_force.clone().unwrap_or_default(),
            since: staged.since,
            policy: staged.policy,
            staged_counts: staged.staged_counts,
            in_force_counts: staged.in_force_counts,
        })
    }

    /// The versions of the provider that must have a process: the one in force, the staged one, and every one a
    /// segment in flight runs on, but never one declared exploited.
    pub fn wanted(&self, provider: &str) -> BTreeSet<String> {
        let Some(releases) = self.providers.get(provider) else {
            return BTreeSet::new();
        };
        releases
            .in_force
            .iter()
            .chain(releases.staged.as_ref().map(|s| &s.version))
            .chain(
                self.segments
                    .values()
                    .filter(|s| s.provider == provider)
                    .map(|s| &s.runs_on),
            )
            .filter(|v| releases.marks.get(v.as_str()) != Some(&Mark::Exploited))
            .cloned()
            .collect()
    }

    /// Begins the segment of `transaction` at the provider, on the version it will run on: the staged one, for its
    /// share of the segments that begin while it is staged, and the one in force otherwise. Refused as
    /// `DuplicateTransaction` for a transaction a segment holds or held, and `Unavailable` where the provider has
    /// no version in force; neither records the transaction.
    ///
    /// The share is taken in order: the `n`th segment to begin while a release is staged runs on it if the staged
    /// version's count, with it, stays within its share of the `n` (`(taken + 1) * 100 <= share * n`), so any
    /// prefix of the segments is split as near the share as whole segments allow.
    pub fn begin_segment(
        &mut self,
        provider: &str,
        transaction: &Identifier,
    ) -> Result<String, PlatformRefusal> {
        let transaction = transaction.as_str();
        if self.ended.contains(transaction) || self.segments.contains_key(transaction) {
            return Err(PlatformRefusal::DuplicateTransaction);
        }
        let releases = self
            .providers
            .get_mut(provider)
            .ok_or(PlatformRefusal::Unavailable)?;
        let in_force = releases
            .in_force
            .clone()
            .ok_or(PlatformRefusal::Unavailable)?;
        let version = match &mut releases.staged {
            Some(staged) => {
                staged.began += 1;
                if (staged.taken + 1) * 100 <= u64::from(staged.policy.share) * staged.began {
                    staged.taken += 1;
                    staged.staged_counts.segments += 1;
                    staged.version.clone()
                } else {
                    staged.in_force_counts.segments += 1;
                    in_force
                }
            }
            None => in_force,
        };
        self.segments.insert(
            transaction.to_owned(),
            SegmentRecord {
                transaction: transaction.to_owned(),
                provider: provider.to_owned(),
                began_on: version.clone(),
                runs_on: version.clone(),
                moves: Vec::new(),
            },
        );
        Ok(version)
    }

    /// The version an operation of `transaction` at the provider runs on: its segment's, if a segment holds it,
    /// and the version in force otherwise. Refused as `DuplicateTransaction` where the segment is another
    /// provider's or has ended, `VersionExploited` where its version was declared exploited, and `Unavailable`
    /// where there is no version to run on.
    pub fn version_for(
        &self,
        provider: &str,
        transaction: Option<&str>,
    ) -> Result<String, PlatformRefusal> {
        if let Some(transaction) = transaction {
            if self.ended.contains(transaction) {
                return Err(PlatformRefusal::DuplicateTransaction);
            }
            if let Some(segment) = self.segments.get(transaction) {
                if segment.provider != provider {
                    return Err(PlatformRefusal::DuplicateTransaction);
                }
                return match self.mark(provider, &segment.runs_on) {
                    Some(Mark::Exploited) => Err(PlatformRefusal::VersionExploited),
                    _ => Ok(segment.runs_on.clone()),
                };
            }
        }
        self.in_force(provider)
            .map(str::to_owned)
            .ok_or(PlatformRefusal::Unavailable)
    }

    /// The provider's `version` handled an operation: counted towards a staging as answered or, where it came to no
    /// answer, as refused. A promotion reads the answers only.
    pub fn observe(&mut self, provider: &str, version: &str, answered: bool) {
        let Some(releases) = self.providers.get_mut(provider) else {
            return;
        };
        let in_force = releases.in_force.as_deref() == Some(version);
        let Some(staged) = &mut releases.staged else {
            return;
        };
        let counts = if staged.version == version {
            &mut staged.staged_counts
        } else if in_force {
            &mut staged.in_force_counts
        } else {
            return;
        };
        if answered {
            counts.answered += 1;
        } else {
            counts.refused += 1;
        }
    }

    /// The segment of `transaction`, in flight.
    pub fn segment(&self, transaction: &str) -> Option<&SegmentRecord> {
        self.segments.get(transaction)
    }

    /// Ends the segment of `transaction` and hands its record over. Its transaction never begins another.
    pub fn end_segment(&mut self, transaction: &str) -> Option<SegmentRecord> {
        let record = self.segments.remove(transaction)?;
        self.ended.insert(transaction.to_owned());
        Some(record)
    }

    /// Every segment in flight.
    pub fn segments(&self) -> impl Iterator<Item = &SegmentRecord> {
        self.segments.values()
    }

    /// Every transaction that ended: its segment ended, or it was spent with none ([`Lifecycle::spend`]).
    pub fn ended(&self) -> impl Iterator<Item = &str> {
        self.ended.iter().map(String::as_str)
    }

    /// Whether `transaction` ended.
    pub fn has_ended(&self, transaction: &str) -> bool {
        self.ended.contains(transaction)
    }

    /// Ends `transaction` whether or not a segment holds it: its segment, if any, is dropped, and it never begins
    /// another nor runs anything more. The platform's record read back on opening, and a carried-out transaction
    /// whose record is freed (`T-013-10`).
    pub fn spend(&mut self, transaction: &str) {
        self.segments.remove(transaction);
        self.ended.insert(transaction.to_owned());
    }

    /// Holds `record` as a segment in flight, as the platform's record says it was when the platform stopped
    /// (`T-013-10`). A transaction that ended stays ended.
    pub fn restore_segment(&mut self, record: SegmentRecord) {
        if !self.ended.contains(&record.transaction) {
            self.segments.insert(record.transaction.clone(), record);
        }
    }

    /// Every mark the operator set: each provider's version and its mark.
    pub fn marks(&self) -> impl Iterator<Item = (&str, &str, Mark)> {
        self.providers.iter().flat_map(|(provider, releases)| {
            releases
                .marks
                .iter()
                .map(move |(version, mark)| (provider.as_str(), version.as_str(), *mark))
        })
    }

    /// Holds `mark` on the provider's `version`, as the platform's record says the operator set it, before or
    /// whether or not that version's release is admitted again (`T-013-10`): a version marked exploited runs
    /// nothing, one revoked takes no new segment, and neither is put in force by starting.
    pub fn restore_mark(&mut self, provider: &str, version: &str, mark: Mark) {
        self.providers
            .entry(provider.to_owned())
            .or_default()
            .marks
            .insert(version.to_owned(), mark);
    }

    /// Holds `decision` as one recorded before the platform restarted (`T-013-10`).
    pub fn restore_decision(&mut self, decision: Decision) {
        self.decisions.push(decision);
    }

    /// Drops the segment of `transaction` that just began, which the platform couldn't record: as if it never
    /// began, its transaction free to begin. What the staging counted of it stays counted.
    pub fn forget_segment(&mut self, transaction: &str) {
        self.segments.remove(transaction);
    }

    /// Every decision recorded, in order.
    pub fn decisions(&self) -> &[Decision] {
        &self.decisions
    }

    fn record(
        &mut self,
        provider: &str,
        version: &str,
        kind: DecisionKind,
        by: Identifier,
        at: Instant,
    ) {
        self.decisions.push(Decision {
            provider: provider.to_owned(),
            version: version.to_owned(),
            kind,
            by,
            at,
        });
    }

    /// Records that `by` confirmed the provider's releases as the record holds them.
    pub fn confirmed(
        &mut self,
        provider: &str,
        by: &str,
        at: Instant,
    ) -> Result<(), LifecycleRefusal> {
        let by = Identifier::new(by).ok_or(LifecycleRefusal::NoActor)?;
        // The version the confirmation is recorded against: the one in force, else the staged one, else the last put in
        // force (the operator may have taken the one in force out before confirming).
        let version = self
            .in_force(provider)
            .or_else(|| self.staged(provider))
            .map(str::to_owned)
            .or_else(|| {
                self.providers
                    .get(provider)
                    .and_then(|releases| releases.history.last().cloned())
            })
            .ok_or(LifecycleRefusal::NoSuchVersion)?;
        self.record(provider, &version, DecisionKind::Confirmed, by, at);
        Ok(())
    }

    /// Records that the provider's release of `version`, waiting for its fresh acceptance, was withdrawn by `by`.
    pub fn withdrawn(
        &mut self,
        provider: &str,
        version: &str,
        by: &str,
        at: Instant,
    ) -> Result<(), LifecycleRefusal> {
        let by = Identifier::new(by).ok_or(LifecycleRefusal::NoActor)?;
        self.record(provider, version, DecisionKind::Withdrawn, by, at);
        Ok(())
    }

    /// Puts the provider's staged release in force, by `by` at the caller's clock `at`, once its window has passed
    /// and it has answered its minimum ([`Counts::answered`]). The staged version.
    pub fn promote(
        &mut self,
        provider: &str,
        by: &str,
        at: Instant,
    ) -> Result<String, LifecycleRefusal> {
        let by = Identifier::new(by).ok_or(LifecycleRefusal::NoActor)?;
        let releases = self
            .providers
            .get_mut(provider)
            .ok_or(LifecycleRefusal::NotStaged)?;
        let staged = releases
            .staged
            .as_ref()
            .ok_or(LifecycleRefusal::NotStaged)?;
        let until = Instant(staged.since.0.saturating_add(staged.policy.window));
        if at.0 < until.0 {
            return Err(LifecycleRefusal::WindowOpen { until });
        }
        // Answered, never refused or left unanswered (`T-013-11`): a version that refuses everything never reaches
        // its minimum.
        let observed = staged.staged_counts.answered;
        if observed < staged.policy.minimum {
            return Err(LifecycleRefusal::TooFewObserved {
                observed,
                minimum: staged.policy.minimum,
            });
        }
        let version = staged.version.clone();
        releases.staged = None;
        releases.in_force = Some(version.clone());
        releases.history.push(version.clone());
        self.record(provider, &version, DecisionKind::Promoted, by, at);
        Ok(version)
    }

    /// Rolls the provider's staged release back, by `by`: it is revoked, so it takes no new segment and those on it
    /// finish on it, and the version in force stays. The staged version.
    pub fn roll_back(
        &mut self,
        provider: &str,
        by: &str,
        at: Instant,
    ) -> Result<String, LifecycleRefusal> {
        let by = Identifier::new(by).ok_or(LifecycleRefusal::NoActor)?;
        let releases = self
            .providers
            .get_mut(provider)
            .ok_or(LifecycleRefusal::NotStaged)?;
        let version = releases
            .staged
            .take()
            .ok_or(LifecycleRefusal::NotStaged)?
            .version;
        releases.marks.insert(version.clone(), Mark::Revoked);
        self.record(provider, &version, DecisionKind::RolledBack, by, at);
        Ok(version)
    }

    /// Revokes the provider's `version`, by `by`: it takes no new segment, and those on it finish on it. Revoking
    /// the staged version ends its staging; revoking the version in force puts the one in force before it back,
    /// if one is unmarked, recorded as `Reinstated`. The version put back in force, if any.
    pub fn revoke(
        &mut self,
        provider: &str,
        version: &str,
        by: &str,
        at: Instant,
    ) -> Result<Option<String>, LifecycleRefusal> {
        self.retire(
            provider,
            version,
            (Mark::Revoked, DecisionKind::Revoked),
            by,
            at,
            true,
        )
    }

    /// [`Lifecycle::revoke`], putting no version back in force: revoking the version in force leaves none in force
    /// until the operator decides. What the platform takes when it can't record a revocation, since putting a
    /// version in force widens what runs (`T-013-10`).
    pub fn revoke_in_place(
        &mut self,
        provider: &str,
        version: &str,
        by: &str,
        at: Instant,
    ) -> Result<(), LifecycleRefusal> {
        self.retire(
            provider,
            version,
            (Mark::Revoked, DecisionKind::Revoked),
            by,
            at,
            false,
        )
        .map(|_| ())
    }

    /// Declares the provider's `version` actively exploited, by `by`: it is revoked, and runs nothing more, so its
    /// segments are refused and not moved (`REQ-MDL-20`), and its process is stopped. A version marked stale or
    /// revoked may still be declared exploited. The version put back in force, if any.
    pub fn declare_exploited(
        &mut self,
        provider: &str,
        version: &str,
        by: &str,
        at: Instant,
    ) -> Result<Option<String>, LifecycleRefusal> {
        self.retire(
            provider,
            version,
            (Mark::Exploited, DecisionKind::DeclaredExploited),
            by,
            at,
            true,
        )
    }

    /// [`Lifecycle::declare_exploited`], putting no version back in force: declaring the version in force
    /// exploited leaves none in force until the operator decides. What the platform takes when it can't record the
    /// declaration: the exploited version stops all the same (`T-013-10`, `REQ-MDL-20`).
    pub fn declare_exploited_in_place(
        &mut self,
        provider: &str,
        version: &str,
        by: &str,
        at: Instant,
    ) -> Result<(), LifecycleRefusal> {
        self.retire(
            provider,
            version,
            (Mark::Exploited, DecisionKind::DeclaredExploited),
            by,
            at,
            false,
        )
        .map(|_| ())
    }

    fn retire(
        &mut self,
        provider: &str,
        version: &str,
        (mark, kind): (Mark, DecisionKind),
        by: &str,
        at: Instant,
        reinstate: bool,
    ) -> Result<Option<String>, LifecycleRefusal> {
        let by = Identifier::new(by).ok_or(LifecycleRefusal::NoActor)?;
        let releases = self
            .providers
            .get_mut(provider)
            .filter(|r| r.accepted.iter().any(|a| a == version))
            .ok_or(LifecycleRefusal::NoSuchVersion)?;
        match (releases.marks.get(version), mark) {
            (Some(Mark::Exploited), _) | (Some(Mark::Revoked), Mark::Revoked) => {
                return Err(LifecycleRefusal::AlreadyMarked);
            }
            _ => {}
        }
        releases.marks.insert(version.to_owned(), mark);
        let back = releases.retire(version, reinstate);
        self.record(provider, version, kind, by.clone(), at);
        if let Some(back) = &back {
            self.record(provider, back, DecisionKind::Reinstated, by, at);
        }
        Ok(back)
    }

    /// Marks the provider's `version` stale, by `by`: every segment in flight on it moves to the version in force,
    /// the newest version available, and the move is recorded in its segment's record (`REQ-MDL-19`). A revoked
    /// version may be marked stale, so its segments aren't stranded on a release that no longer runs: they move, and
    /// its mark stays `Revoked`, so it is never put back in force (`REQ-MDL-20`). Refused, before anything else, for a
    /// version declared exploited and for one marked stale before, revoked or not ([`Lifecycle::is_marked_stale`]);
    /// then while a release is staged (ADR-0014, `THR-16`), for the version in force itself, where none is in force,
    /// and where the version in force was first placed, staged or put in force, before this one (`OlderInForce`,
    /// [`Lifecycle::in_force_after`]): its segments never move back to an older version, as one put back in force by
    /// revoking the version in force would be (`REQ-MDL-4`). How many segments moved.
    pub fn mark_stale(
        &mut self,
        provider: &str,
        version: &str,
        by: &str,
        at: Instant,
    ) -> Result<usize, LifecycleRefusal> {
        let by = Identifier::new(by).ok_or(LifecycleRefusal::NoActor)?;
        let stale_before = self.is_marked_stale(provider, version);
        let newer_in_force = self.in_force_after(provider, version);
        let releases = self
            .providers
            .get_mut(provider)
            .filter(|r| r.accepted.iter().any(|a| a == version))
            .ok_or(LifecycleRefusal::NoSuchVersion)?;
        // A version marked already is answered so before any staging is looked at: taking a stale mark again, as Core
        // does before a provider's releases come back after an unclean end, holds while a newer release is staged
        // (`T-020-65`). `revoke` and `declare_exploited` (`retire`) look at no staging. Only an unmarked version, or a
        // revoked one never marked stale, goes on: for a revoked one the recorded `MarkedStale` decision is what says
        // it was, since its mark stays `Revoked`.
        let mark = releases.marks.get(version).copied();
        if mark == Some(Mark::Exploited) || stale_before {
            return Err(LifecycleRefusal::AlreadyMarked);
        }
        if releases.staged.is_some() {
            return Err(LifecycleRefusal::StagingInProgress);
        }
        let to = match &releases.in_force {
            Some(in_force) if in_force != version => in_force.clone(),
            _ => return Err(LifecycleRefusal::NoNewerVersion),
        };
        if !newer_in_force {
            return Err(LifecycleRefusal::OlderInForce);
        }
        // A revoked version keeps its mark: it takes no new segment and is never put back in force.
        if mark.is_none() {
            releases.marks.insert(version.to_owned(), Mark::Stale);
        }
        let mut moved = 0;
        for segment in self.segments.values_mut() {
            if segment.provider == provider && segment.runs_on == version {
                segment.moves.push(Move {
                    from: version.to_owned(),
                    to: to.clone(),
                    reason: MoveReason::Stale,
                    at,
                });
                segment.runs_on.clone_from(&to);
                moved += 1;
            }
        }
        self.record(provider, version, DecisionKind::MarkedStale, by, at);
        Ok(moved)
    }

    /// Whether the provider's `version` runs: in force or staged.
    pub fn runs(&self, provider: &str, version: &str) -> bool {
        self.providers
            .get(provider)
            .is_some_and(|r| r.runs(version))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DecisionKind, Lifecycle, LifecycleRefusal, Mark, MoveReason, Placement, Staging,
        state_readable,
    };
    use crate::catalogue::Instant;
    use rutent_contracts::module_interface::{Identifier, PlatformRefusal};

    const PROVIDER: &str = "a-provider";
    const OPERATOR: &str = "operator-on-call";
    const AT: Instant = Instant(1_000);

    fn tx(n: usize) -> Identifier {
        Identifier::new(format!("tx-{n}")).expect("an identifier")
    }

    /// `1.0.0` in force with two segments in flight on it, then `1.1.0` put in force beside them, with no staging.
    fn two_in_flight_on_the_older() -> Lifecycle {
        let mut lifecycle = Lifecycle::default();
        lifecycle.set_staging(None);
        lifecycle.accept(PROVIDER, "1.0.0");
        lifecycle.started(PROVIDER, "1.0.0", Placement::InForce, AT);
        for n in 1..=2 {
            assert_eq!(
                lifecycle.begin_segment(PROVIDER, &tx(n)).as_deref(),
                Ok("1.0.0")
            );
        }
        lifecycle.accept(PROVIDER, "1.1.0");
        let placement = lifecycle.placement(PROVIDER);
        lifecycle.started(PROVIDER, "1.1.0", placement, AT);
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.1.0"));
        lifecycle
    }

    /// Where each segment in flight runs, and how many moves its record holds.
    fn where_segments_run(lifecycle: &Lifecycle) -> Vec<(String, usize)> {
        (1..=2)
            .filter_map(|n| lifecycle.segment(tx(n).as_str()))
            .map(|s| (s.runs_on.clone(), s.moves.len()))
            .collect()
    }

    fn marked_stale_decisions(lifecycle: &Lifecycle) -> usize {
        lifecycle
            .decisions()
            .iter()
            .filter(|d| d.kind == DecisionKind::MarkedStale)
            .count()
    }

    /// Segments stranded on a revoked release are moved off it by a stale mark: each moves to the version in force,
    /// each with its move recorded, the decision is recorded, and the version keeps its `Revoked` mark, which the
    /// stale mark neither overwrites nor clears.
    /// The stale mark of a revoked version is `amendments/AMD-024`'s proposed exception to `REQ-MDL-20`, held until it is
    /// ruled, so this test doesn't claim `REQ-MDL-20`'s current text, which says the segment finishes on the revoked version.
    // verifies: REQ-MDL-5, REQ-MDL-19
    #[test]
    fn stale_mark_moves_every_segment_off_a_revoked_version_and_keeps_it_revoked() {
        let mut lifecycle = two_in_flight_on_the_older();
        assert_eq!(lifecycle.revoke(PROVIDER, "1.0.0", OPERATOR, AT), Ok(None));
        let later = Instant(AT.0 + 5);

        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, later),
            Ok(2)
        );

        for n in 1..=2 {
            let segment = lifecycle.segment(tx(n).as_str()).expect("in flight");
            assert_eq!(
                (segment.began_on.as_str(), segment.runs_on.as_str()),
                ("1.0.0", "1.1.0")
            );
            assert_eq!(segment.moves.len(), 1, "one recorded move");
            let moved = &segment.moves[0];
            assert_eq!(
                (
                    moved.from.as_str(),
                    moved.to.as_str(),
                    moved.reason,
                    moved.at
                ),
                ("1.0.0", "1.1.0", MoveReason::Stale, later)
            );
        }
        assert_eq!(lifecycle.mark(PROVIDER, "1.0.0"), Some(Mark::Revoked));
        let last = lifecycle.decisions().last().expect("a decision");
        assert_eq!(
            (last.kind, last.version.as_str(), last.by.as_str(), last.at),
            (DecisionKind::MarkedStale, "1.0.0", OPERATOR, later)
        );
        assert_eq!(marked_stale_decisions(&lifecycle), 1);
        // Nothing runs on it any more, so nothing wants a process for it.
        assert!(!lifecycle.wanted(PROVIDER).contains("1.0.0"));
        assert!(!lifecycle.runs(PROVIDER, "1.0.0"));
    }

    /// A version declared exploited is never marked stale: its segments are refused, not moved (`REQ-MDL-20`). A guard:
    /// green at the red commit, since the exploited refusal stood before the change it accompanies.
    // verifies: REQ-MDL-20
    #[test]
    fn stale_mark_of_an_exploited_version_is_refused_and_moves_nothing() {
        let mut lifecycle = two_in_flight_on_the_older();
        assert_eq!(
            lifecycle.declare_exploited(PROVIDER, "1.0.0", OPERATOR, AT),
            Ok(None)
        );
        let decisions = lifecycle.decisions().len();

        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::AlreadyMarked)
        );

        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.0.0".to_owned(), 0), ("1.0.0".to_owned(), 0)]
        );
        assert_eq!(lifecycle.mark(PROVIDER, "1.0.0"), Some(Mark::Exploited));
        assert_eq!(lifecycle.decisions().len(), decisions, "nothing recorded");
        // Revoked first, then declared exploited: refused the same.
        let mut lifecycle = two_in_flight_on_the_older();
        lifecycle
            .revoke(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("revoked");
        lifecycle
            .declare_exploited(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("declared");
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::AlreadyMarked)
        );
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.0.0".to_owned(), 0), ("1.0.0".to_owned(), 0)]
        );
    }

    /// A version is marked stale once: a second stale mark is refused, whether the first found it unmarked or
    /// revoked, and whether or not it was revoked in between, and moves nothing more.
    // verifies: REQ-MDL-5, REQ-MDL-19
    #[test]
    fn second_stale_mark_is_refused_whether_or_not_the_version_was_revoked() {
        // Unmarked, then stale twice.
        let mut lifecycle = two_in_flight_on_the_older();
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT), Ok(2));
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::AlreadyMarked)
        );
        assert_eq!(marked_stale_decisions(&lifecycle), 1);

        // Revoked, then stale twice.
        let mut lifecycle = two_in_flight_on_the_older();
        lifecycle
            .revoke(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("revoked");
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT), Ok(2));
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::AlreadyMarked)
        );
        assert_eq!(marked_stale_decisions(&lifecycle), 1);
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.1.0".to_owned(), 1), ("1.1.0".to_owned(), 1)],
            "one move each, never a second"
        );

        // Stale, then revoked, which takes the place of the stale mark, then stale again.
        let mut lifecycle = two_in_flight_on_the_older();
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT), Ok(2));
        lifecycle
            .revoke(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("revoked");
        assert_eq!(lifecycle.mark(PROVIDER, "1.0.0"), Some(Mark::Revoked));
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::AlreadyMarked)
        );
        assert_eq!(marked_stale_decisions(&lifecycle), 1);
    }

    /// A revoked version is not marked stale while a release is staged, since the mark would move its segments past
    /// the staging (ADR-0014, `THR-16`), nor where nothing newer is in force; once the staging ends it is.
    // verifies: REQ-MDL-4, REQ-MDL-19, THR-16
    #[test]
    fn stale_mark_of_a_revoked_version_is_refused_while_a_release_is_staged_or_nothing_newer_is_in_force()
     {
        let mut lifecycle = two_in_flight_on_the_older();
        lifecycle
            .revoke(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("revoked");
        lifecycle.set_staging(Some(Staging::new(50, 0, 0).expect("a policy")));
        lifecycle.accept(PROVIDER, "1.2.0");
        lifecycle.started(PROVIDER, "1.2.0", Placement::Staged, AT);
        assert_eq!(lifecycle.staged(PROVIDER), Some("1.2.0"));

        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::StagingInProgress)
        );
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.0.0".to_owned(), 0), ("1.0.0".to_owned(), 0)]
        );
        assert_eq!(lifecycle.mark(PROVIDER, "1.0.0"), Some(Mark::Revoked));
        assert_eq!(marked_stale_decisions(&lifecycle), 0);
        // The version in force is never marked stale.
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT),
            Err(LifecycleRefusal::StagingInProgress)
        );

        // The staging ended, the mark is taken.
        lifecycle
            .roll_back(PROVIDER, OPERATOR, AT)
            .expect("rolled back");
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT),
            Err(LifecycleRefusal::NoNewerVersion)
        );
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT), Ok(2));

        // Nothing in force: no newer version to move to.
        let mut lifecycle = two_in_flight_on_the_older();
        lifecycle
            .revoke(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("revoked");
        lifecycle
            .revoke_in_place(PROVIDER, "1.1.0", OPERATOR, AT)
            .expect("revoked");
        assert_eq!(lifecycle.in_force(PROVIDER), None);
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT),
            Err(LifecycleRefusal::NoNewerVersion)
        );
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.0.0".to_owned(), 0), ("1.0.0".to_owned(), 0)]
        );
    }

    /// `1.0.0` then `1.1.0` put in force, with no staging, and two segments in flight on `1.1.0`.
    fn two_in_flight_on_the_newer() -> Lifecycle {
        let mut lifecycle = Lifecycle::default();
        lifecycle.set_staging(None);
        for version in ["1.0.0", "1.1.0"] {
            lifecycle.accept(PROVIDER, version);
            lifecycle.started(PROVIDER, version, Placement::InForce, AT);
        }
        for n in 1..=2 {
            assert_eq!(
                lifecycle.begin_segment(PROVIDER, &tx(n)).as_deref(),
                Ok("1.1.0")
            );
        }
        lifecycle
    }

    /// A stale mark never moves segments back to an older version: revoking the version in force puts the older one
    /// before it back, and the revoked version's stale mark is then refused, nothing moving, since its segments would
    /// run on a version older than the one they began on (`REQ-MDL-19`'s newest version available; going back is a
    /// decision of its own, `REQ-MDL-4`).
    // verifies: REQ-MDL-4, REQ-MDL-19
    #[test]
    fn stale_mark_never_moves_segments_back_to_an_older_version_put_back_in_force() {
        let mut lifecycle = two_in_flight_on_the_newer();
        assert_eq!(
            lifecycle.revoke(PROVIDER, "1.1.0", OPERATOR, AT),
            Ok(Some("1.0.0".to_owned())),
            "the older version is put back in force"
        );
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.0.0"));

        let refused = lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT);
        assert_eq!(refused, Err(LifecycleRefusal::OlderInForce));

        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.1.0".to_owned(), 0), ("1.1.0".to_owned(), 0)],
            "nothing moves back"
        );
        assert_eq!(marked_stale_decisions(&lifecycle), 0);
        assert_eq!(lifecycle.mark(PROVIDER, "1.1.0"), Some(Mark::Revoked));
    }

    /// With the older versions revoked first, revoking the version in force leaves none in force; once a newer release
    /// is in force, the revoked version's stale mark moves its segments to it.
    // verifies: REQ-MDL-5, REQ-MDL-19
    #[test]
    fn stale_mark_moves_segments_of_a_revoked_version_to_a_newer_one_put_in_force_after_it() {
        let mut lifecycle = two_in_flight_on_the_newer();
        assert_eq!(lifecycle.revoke(PROVIDER, "1.0.0", OPERATOR, AT), Ok(None));
        assert_eq!(lifecycle.revoke(PROVIDER, "1.1.0", OPERATOR, AT), Ok(None));
        assert_eq!(
            lifecycle.in_force(PROVIDER),
            None,
            "nothing unmarked to put back"
        );
        lifecycle.accept(PROVIDER, "1.2.0");
        lifecycle.started(PROVIDER, "1.2.0", Placement::InForce, AT);
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.2.0"));

        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT), Ok(2));

        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.2.0".to_owned(), 1), ("1.2.0".to_owned(), 1)]
        );
        assert_eq!(lifecycle.mark(PROVIDER, "1.1.0"), Some(Mark::Revoked));
    }

    /// `1.0.0` in force and `1.1.0` staged on every new segment, with two segments in flight on the staged release:
    /// a release staged and never in force. Promotion needs no window and no answers.
    fn two_in_flight_on_the_staged() -> Lifecycle {
        let mut lifecycle = Lifecycle::default();
        lifecycle.set_staging(Staging::new(100, 0, 0));
        for version in ["1.0.0", "1.1.0"] {
            lifecycle.accept(PROVIDER, version);
            let placement = lifecycle.placement(PROVIDER);
            lifecycle.started(PROVIDER, version, placement, AT);
        }
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.0.0"));
        assert_eq!(lifecycle.staged(PROVIDER), Some("1.1.0"));
        for n in 1..=2 {
            assert_eq!(
                lifecycle.begin_segment(PROVIDER, &tx(n)).as_deref(),
                Ok("1.1.0")
            );
        }
        lifecycle
    }

    /// Stages `version` and promotes it: first placed by its staging, then put in force.
    fn staged_then_promoted(lifecycle: &mut Lifecycle, version: &str) {
        lifecycle.accept(PROVIDER, version);
        let placement = lifecycle.placement(PROVIDER);
        lifecycle.started(PROVIDER, version, placement, AT);
        assert_eq!(lifecycle.staged(PROVIDER), Some(version));
        assert_eq!(
            lifecycle.promote(PROVIDER, OPERATOR, AT).as_deref(),
            Ok(version)
        );
    }

    /// A release rolled back from its staging was never in force, and its stale mark moves its segments forward all the
    /// same: once a release placed after it is promoted, they move to it. Until then the version in force was placed
    /// before it, and the mark is refused, nothing moving back.
    /// The stale mark of a revoked version is `amendments/AMD-024`'s proposed exception to `REQ-MDL-20`, held until it is
    /// ruled, so this test doesn't claim `REQ-MDL-20`'s current text, which says the segment finishes on the revoked version.
    // verifies: REQ-MDL-5, REQ-MDL-19
    #[test]
    fn stale_mark_moves_segments_of_a_release_rolled_back_from_staging_to_a_newer_one_promoted() {
        let mut lifecycle = two_in_flight_on_the_staged();
        assert_eq!(
            lifecycle.roll_back(PROVIDER, OPERATOR, AT).as_deref(),
            Ok("1.1.0")
        );
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT),
            Err(LifecycleRefusal::OlderInForce),
            "1.0.0 was placed before it"
        );
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.1.0".to_owned(), 0), ("1.1.0".to_owned(), 0)]
        );

        staged_then_promoted(&mut lifecycle, "1.2.0");
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT), Ok(2));
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.2.0".to_owned(), 1), ("1.2.0".to_owned(), 1)]
        );
        assert_eq!(lifecycle.mark(PROVIDER, "1.1.0"), Some(Mark::Revoked));
        assert_eq!(marked_stale_decisions(&lifecycle), 1);
    }

    /// A staged release whose process doesn't start again is out of staging and unmarked, and was never in force; its
    /// stale mark moves its segments forward once a release placed after it is in force, and is refused before that,
    /// the version in force having been placed before it.
    // verifies: REQ-MDL-4, REQ-MDL-19
    #[test]
    fn stale_mark_moves_segments_of_a_staged_release_that_did_not_start_again_to_a_newer_one() {
        let mut lifecycle = two_in_flight_on_the_staged();
        lifecycle.not_running(PROVIDER, "1.1.0");
        assert_eq!(lifecycle.staged(PROVIDER), None);
        assert_eq!(lifecycle.mark(PROVIDER, "1.1.0"), None);
        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT),
            Err(LifecycleRefusal::OlderInForce),
            "1.0.0 was placed before it"
        );
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.1.0".to_owned(), 0), ("1.1.0".to_owned(), 0)]
        );

        lifecycle.set_staging(None);
        lifecycle.accept(PROVIDER, "1.2.0");
        lifecycle.started(PROVIDER, "1.2.0", Placement::InForce, AT);
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.2.0"));
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.1.0", OPERATOR, AT), Ok(2));
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.2.0".to_owned(), 1), ("1.2.0".to_owned(), 1)]
        );
        assert_eq!(lifecycle.mark(PROVIDER, "1.1.0"), Some(Mark::Stale));
    }

    /// `[u, v, u]` with `u` first staged and only later put in force: `1.1.0` staged then promoted, `1.2.0` staged then
    /// promoted with two segments on it, and revoking `1.2.0` puts `1.1.0` back in force. `1.1.0` was placed first, by its
    /// staging, so `1.2.0`'s stale mark is refused and nothing moves back.
    // verifies: REQ-MDL-4, REQ-MDL-19
    #[test]
    fn stale_mark_never_moves_segments_back_to_a_version_first_staged_and_put_back_in_force() {
        let mut lifecycle = Lifecycle::default();
        lifecycle.set_staging(Staging::new(100, 0, 0));
        lifecycle.accept(PROVIDER, "1.0.0");
        lifecycle.started(PROVIDER, "1.0.0", Placement::InForce, AT);
        staged_then_promoted(&mut lifecycle, "1.1.0");
        staged_then_promoted(&mut lifecycle, "1.2.0");
        for n in 1..=2 {
            assert_eq!(
                lifecycle.begin_segment(PROVIDER, &tx(n)).as_deref(),
                Ok("1.2.0")
            );
        }
        assert_eq!(
            lifecycle.revoke(PROVIDER, "1.2.0", OPERATOR, AT),
            Ok(Some("1.1.0".to_owned()))
        );

        assert_eq!(
            lifecycle.mark_stale(PROVIDER, "1.2.0", OPERATOR, AT),
            Err(LifecycleRefusal::OlderInForce)
        );
        assert_eq!(
            where_segments_run(&lifecycle),
            [("1.2.0".to_owned(), 0), ("1.2.0".to_owned(), 0)],
            "nothing moves back"
        );
        assert_eq!(marked_stale_decisions(&lifecycle), 0);
    }

    /// A release is placed only as the newest accepted: one accepted before another and started after it is placed
    /// nowhere. So the order releases are accepted in is the order they are first staged or put in force, the order a
    /// stale mark reads ([`Lifecycle::in_force_after`]).
    // verifies: REQ-MDL-4
    #[test]
    fn release_started_after_a_newer_one_was_accepted_is_placed_nowhere() {
        let mut lifecycle = Lifecycle::default();
        lifecycle.set_staging(None);
        lifecycle.accept(PROVIDER, "1.0.0");
        lifecycle.started(PROVIDER, "1.0.0", Placement::InForce, AT);
        lifecycle.accept(PROVIDER, "1.1.0");
        lifecycle.accept(PROVIDER, "1.2.0");
        lifecycle.started(PROVIDER, "1.1.0", Placement::InForce, AT);
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.0.0"));
        assert!(!lifecycle.runs(PROVIDER, "1.1.0"));
        lifecycle.started(PROVIDER, "1.2.0", Placement::InForce, AT);
        assert_eq!(lifecycle.in_force(PROVIDER), Some("1.2.0"));
        assert!(!lifecycle.in_force_after(PROVIDER, "1.2.0"));
    }

    /// A revoked version marked stale is never put back in force, by a revocation of the version in force or by its
    /// release starting again, and no new segment begins on it.
    /// The stale mark of a revoked version is `amendments/AMD-024`'s proposed exception to `REQ-MDL-20`, held until it is
    /// ruled, so this test doesn't claim `REQ-MDL-20`'s current text, which says the segment finishes on the revoked version.
    // verifies: REQ-MDL-4
    #[test]
    fn revoked_version_marked_stale_is_never_reinstated_and_takes_no_new_segment() {
        let mut lifecycle = two_in_flight_on_the_older();
        lifecycle
            .revoke(PROVIDER, "1.0.0", OPERATOR, AT)
            .expect("revoked");
        assert_eq!(lifecycle.mark_stale(PROVIDER, "1.0.0", OPERATOR, AT), Ok(2));

        // Revoking the version in force puts nothing back: the version before it is marked.
        assert_eq!(lifecycle.revoke(PROVIDER, "1.1.0", OPERATOR, AT), Ok(None));
        assert_eq!(lifecycle.in_force(PROVIDER), None);
        assert!(
            !lifecycle
                .decisions()
                .iter()
                .any(|d| d.kind == DecisionKind::Reinstated),
            "nothing reinstated"
        );
        // Its release starting again, as a restarted platform admits it, puts it nowhere.
        lifecycle.started(PROVIDER, "1.0.0", Placement::InForce, AT);
        assert_eq!(lifecycle.in_force(PROVIDER), None);
        assert!(!lifecycle.runs(PROVIDER, "1.0.0"));
        assert_eq!(
            lifecycle.begin_segment(PROVIDER, &tx(3)),
            Err(PlatformRefusal::Unavailable)
        );

        // With a newer one in force, new segments begin on it, never on the revoked one.
        lifecycle.accept(PROVIDER, "1.2.0");
        lifecycle.started(PROVIDER, "1.2.0", Placement::InForce, AT);
        assert_eq!(
            lifecycle.begin_segment(PROVIDER, &tx(4)).as_deref(),
            Ok("1.2.0")
        );
        assert_eq!(lifecycle.mark(PROVIDER, "1.0.0"), Some(Mark::Revoked));
        assert!(!lifecycle.wanted(PROVIDER).contains("1.0.0"));
    }

    /// A transaction reads the shared entries and its own, and never another transaction's, however the key is
    /// spelled.
    // verifies: REQ-MDL-10, REQ-MDL-14
    #[test]
    fn a_transaction_reads_shared_state_and_its_own_only() {
        assert!(state_readable("rates", "tx-1"));
        assert!(state_readable("transaction/tx-1/nonce", "tx-1"));
        assert!(!state_readable("transaction/tx-2/nonce", "tx-1"));
        assert!(
            !state_readable("transaction/tx-1", "tx-1"),
            "no entry named"
        );
        assert!(!state_readable("transaction/tx-1x/nonce", "tx-1"));
        assert!(!state_readable("transaction//nonce", ""), "no transaction");
        assert!(!state_readable("transaction/tx-1/nonce", ""));
        // A transaction holding a slash owns no entry, so `transaction/a/b/x` is only ever `a`'s entry `b/x`.
        assert!(!state_readable("transaction/a/b/x", "a/b"));
        assert!(!state_readable("transaction/a/b/", "a/b"));
        assert!(state_readable("transaction/a/b/x", "a"));
    }
}
