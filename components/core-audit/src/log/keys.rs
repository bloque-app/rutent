//! Whose keys sign statements, as the log reads them to attribute a statement ([`StatementKeys`], `REQ-AUD-2`,
//! `THR-3`, `THR-4`).
//!
//! The catalogue the state machine holds is state orchestration drives, so the log keeps its own register, fed only
//! by what it recorded itself and by the deployment's settings ([`Settings`]: this deployment, its operator and the
//! log's own clock), never by orchestration. A catalogue change counts only once the log holds a `done` result for
//! its effect, as `core-internal` reads it, except a revocation, which counts from its admitted effect until a
//! `failed` result undoes it (`T-020-45`, `F-025`'s L5):
//!
//! - **The operator** signs as [`Settings::operator`] with the deployment's `operator_key`, and states for
//!   [`Settings::operator_party`].
//! - **A provider's grant** is in force from a `change_catalogue` effect of `grant` for one of its tuples to one of
//!   `revoke_grant` for it, each at its effect's time, a grant once it is done and a revocation from its effect. The log admits
//!   such an effect only on an unused permit of a permitting decision policy wrote (`admit_entry`), so orchestration can't grant a provider by
//!   itself; only where its time is within the skew of the log's own [`Clock`], which orchestration never writes
//!   (dated ahead of it, it is refused; behind it, as a retry after the skew is, unavailable); and, for a grant or a
//!   revocation, only where it is dated no earlier than its tuple's last change, so a tuple's changes run in the
//!   log's order and none is backdated behind another.
//! - **A provider's advertisement** is accepted from the bytes the evidence store keeps for a stated entry of the
//!   advertisement's shape, once the log has recorded the entry, and only while the provider's grant is in force at
//!   the entry's `received_at`, which the log stamps at the append (`Register::receives`, `T-022-12`). It is held
//!   to provider-role's rules and the catalogue's rules on keys and publishers, as `F-012` holds them:
//!   - it is this deployment's and protocol version's, of the advertisement's shape, and passes
//!     `validate_statement`, every key it lists a canonical point that isn't of small order;
//!   - it offers a way to follow an outcome, and each private node it declares is on record for no other
//!     publisher; and it names no module the operator publishes;
//!   - it is dated no more than the skew ahead of its `received_at`;
//!   - **first trust is the grant's**: a provider's first advertisement, or one after a grant made since its last
//!     accepted, is signed with an advertising key its latest grant in force names, and every advertising key it
//!     lists is one (`granted_advertising_keys`), and it is made after that grant's effect. Listing a key vouches
//!     for nothing, and no advertisement backdated before its grant rides on it;
//!   - every other one passes `validate_successor` against the one accepted last, and is newer than it;
//!   - it names the publisher the one accepted last named;
//!   - its signature verifies, strictly;
//!   - it lists no `statements` key an accepted advertisement of the provider dropped, and no key with the other
//!     purpose than any accepted advertisement of any provider listed it for.
//!
//!   An advertisement that fails any of these changes nothing.
//! - **A key signs a provider's statements at `made_at`** where a grant of the provider is in force then, and both
//!   the advertisement accepted last and the one in force at `made_at` list it for `statements` (the catalogue's
//!   rule, so a retired key can't sign a statement backdated to before its retirement).
//! - **A statement received after its grant's revocation** is attributed to no one, whatever its `made_at`
//!   (`THR-3`, item `thr3-backdated-after-revocation`): where every grant of the provider in force at `made_at` was
//!   revoked after it and no later than the statement's `received_at` (`Register::revoked_before_receipt`, the
//!   contract's `revoked_before_receipt` over the register), a backdated statement of a revoked key and a genuine
//!   result made before the revocation alike, a revocation at the instant of receipt counting as before it. A
//!   grant made again is a new grant: it attributes only what is made under it. The received time is the log's
//!   stamp at the append, never the writer's (`Register::receives`): its own clock, or a nanosecond after the
//!   maker's latest revocation where that is dated at or ahead of the clock. So a statement the log takes after a
//!   revocation is received after it, whatever time its writer names or the revocation is dated at, inside the skew
//!   too (`THR-3`, item `thr3-skew-window`, `T-022-12`).
//! - **The party a maker states for** is the publisher its advertisement accepted last names, for a provider, and the
//!   operator's party for the operator and for a module the operator publishes: one with a done release the log
//!   held no grant of when the release was done, and no advertisement. `attribute` holds such a module to the
//!   statement keys of its accepted releases (`release_statement_keys`), not to this register. A granted provider's
//!   release done before its advertisement leaves its party unknown until the advertisement is accepted.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rutent_contracts::core_internal::calls::{AppendFailure, StatementKeys};
use rutent_contracts::core_internal::{
    Action, CatalogueChange, Entry, History, OperatorSetting, Outcome, Receipt, SignedWith,
    StatedEntry, VerifiedEntry, Violation, What, granted_advertising_keys,
};
use rutent_contracts::provider_role::{
    ADVERTISEMENT_SHAPE, Advertisement, Deployment, KeyPurpose, PublicKey, Statement, canonicalize,
    validate_statement, validate_successor,
};
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_prov::catalogue::{DEFAULT_CLOCK_SKEW_SECONDS, check_public_key, verify_envelope};

/// The log's own clock, which orchestration never writes: what it reads when it holds a catalogue change's time to
/// the time it is appended at.
pub trait Clock: std::fmt::Debug {
    /// Now, in nanoseconds since 1970-01-01T00:00:00Z.
    fn unix_nanos(&self) -> i128;
}

/// The system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn unix_nanos(&self) -> i128 {
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        i128::try_from(since.as_nanos()).unwrap_or(i128::MAX)
    }
}

/// The refusal of a catalogue change whose effect is dated more than the skew away from the log's clock.
pub const CHANGE_OFF_THE_LOGS_CLOCK: &str = "a catalogue change's effect is dated within the skew of the log's own clock when it is appended";

/// The refusal of a grant or a revocation dated before the last change of its tuple.
pub const CHANGE_BEFORE_ITS_TUPLES_LAST: &str =
    "a tuple's grants and revocations are dated in the order the log records them";

/// The deployment's settings the log reads its keys and its clock from, given when the log is opened: the
/// deployment's, never orchestration's.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The log's name, which every receipt names.
    pub log: Id,
    /// This deployment, which every statement made for it names (`REQ-PRT-1`).
    pub deployment: Deployment,
    /// The provider-role protocol version an advertisement must name.
    pub protocol_version: String,
    /// The maker the operator signs its own statements as, Core's questions among them: a statement's `acts`.
    pub operator: Id,
    /// The operator's party, which the operator states for.
    pub operator_party: Id,
    /// How far ahead of its `received_at` an advertisement may be dated, and how far from the log's clock a
    /// catalogue change's effect, in seconds.
    pub clock_skew_seconds: u64,
    /// The log's own clock.
    pub clock: Rc<dyn Clock>,
}

impl Settings {
    /// The settings of a log named `log` for `deployment`, whose operator signs as `operator` for
    /// `operator_party`, at provider-role's own protocol version and the catalogue's default skew, on the system's
    /// clock.
    pub fn new(log: Id, deployment: Deployment, operator: Id, operator_party: Id) -> Self {
        Settings {
            log,
            deployment,
            protocol_version: rutent_contracts::provider_role::VERSION.to_owned(),
            operator,
            operator_party,
            clock_skew_seconds: DEFAULT_CLOCK_SKEW_SECONDS,
            clock: Rc::new(SystemClock),
        }
    }

    /// These settings, on `clock`.
    pub fn on(mut self, clock: Rc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    fn skew(&self) -> i128 {
        i128::from(self.clock_skew_seconds) * 1_000_000_000
    }

    /// Whether `at` is within the skew of the log's clock: `Ok` where it is, the refusal `ahead` where it is dated
    /// past it, and unavailable where it lies behind it, as a retry after the skew does, which the log can't take
    /// now but which breaks no rule of the entry's.
    fn on_the_clock(&self, at: i128, ahead: &'static str) -> Result<(), AppendFailure> {
        let now = self.clock.unix_nanos();
        if at > now.saturating_add(self.skew()) {
            Err(AppendFailure::Refused(Violation(ahead)))
        } else if at < now.saturating_sub(self.skew()) {
            Err(AppendFailure::Unavailable)
        } else {
            Ok(())
        }
    }
}

/// The RFC 3339 UTC time `nanos` after the epoch, exactly: its fraction of a second to the nanosecond, trailing zeros
/// dropped, and none where it is whole. `None` outside the years 0 to 9999, which a timestamp states.
fn timestamp(nanos: i128) -> Option<Timestamp> {
    let (seconds, fraction) = (
        nanos.div_euclid(1_000_000_000),
        nanos.rem_euclid(1_000_000_000),
    );
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's civil-from-days, on days since 1970-01-01.
    let z = i64::try_from(days).ok()?.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if !(0..=9999).contains(&year) {
        return None;
    }
    let fraction = match fraction {
        0 => String::new(),
        f => format!(".{f:09}").trim_end_matches('0').to_owned(),
    };
    Timestamp::new(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{fraction}Z",
        rest / 3_600,
        rest / 60 % 60,
        rest % 60
    ))
}

/// An advertisement the log accepted.
#[derive(Debug, Clone)]
struct Accepted {
    /// The commitment of the stated entry that brought it (`T-020-55`).
    commitment: rutent_contracts::module_interface::Digest,
    statement: Statement<Advertisement>,
    made_at: i128,
    /// When the log received it.
    accepted_at: i128,
}

impl Accepted {
    fn lists(&self, key: &PublicKey, purpose: KeyPurpose) -> bool {
        self.statement
            .statement
            .keys
            .iter()
            .any(|k| &k.public_key == key && k.purpose == purpose)
    }
}

/// The register the log keeps from its own records.
#[derive(Debug, Clone, Default)]
pub(super) struct Register {
    /// Each provider's accepted advertisements, oldest first.
    ads: BTreeMap<String, Vec<Accepted>>,
    advertising_seen: Vec<PublicKey>,
    statements_seen: Vec<PublicKey>,
    /// Each provider's tuples, each with its grants done and its revocations admitted and not undone (from the
    /// revocation's effect until a `failed` result, `T-020-45`), in the order they were recorded: the
    /// effect's time, whether it granted, and the effect's index in the log, which breaks a tie in time as the
    /// contract does (the later effect in the log wins).
    grants: BTreeMap<String, BTreeMap<String, Vec<Change>>>,
    /// Each provider's tuples, each with the time of its last grant or revocation the log admitted, done or not.
    dated: BTreeMap<String, BTreeMap<String, i128>>,
    /// The modules the operator publishes: each one the log held no grant of when an `accept_module` of it was done.
    released: BTreeSet<String>,
    /// The publisher each private node an accepted advertisement declares is on record for.
    nodes: BTreeMap<String, String>,
    /// The cutovers the operator's permitted `set_setting` effects set, each with its effect's index in the log, its
    /// older protocol version and its date, in the order they were recorded: counted from the effect, undone by a
    /// `failed` result, the later of two for one version standing (`REQ-PRT-4`, `T-020-54`).
    cutovers: Vec<(u64, String, String)>,
}

/// A grant done or a revocation counting: its effect's time, whether it granted, and its effect's index in the log.
type Change = (i128, bool, u64);

/// The change that decides a tuple's grant at `at`: the latest by its effect's time at or before it, the later effect
/// in the log on a tie, as the contract reads it.
fn latest_at(changes: &[Change], at: i128) -> Option<Change> {
    changes
        .iter()
        .filter(|(t, ..)| *t <= at)
        .max_by_key(|(t, _, index)| (*t, *index))
        .copied()
}

fn nanos(text: &str) -> Option<i128> {
    Timestamp::new(text).map(|t| t.unix_nanos())
}

/// The effect at `receipt` in `history`, where it holds one.
fn effect_at<'a>(history: &'a History, receipt: &Receipt) -> Option<&'a VerifiedEntry> {
    history.iter().find_map(|(r, e)| match e {
        Entry::Verified(
            v @ VerifiedEntry {
                what: What::Effect { .. },
                ..
            },
        ) if r == receipt => Some(v),
        _ => None,
    })
}

/// Whether `history` holds a `done` result of the effect at `receipt`.
fn done(history: &History, receipt: &Receipt) -> bool {
    history.iter().any(|(_, e)| {
        matches!(e, Entry::Verified(VerifiedEntry {
            what: What::Result { effect },
            outcome: Outcome::Done {},
            ..
        }) if effect == receipt)
    })
}

/// What a grant or its revocation is of, as the register keys it: its tuple, or a verifier's class in its place
/// (`T-020-30`), kept apart from every tuple's id by a space no identifier holds.
fn granted(tuple: &Option<Id>, class: &Option<Id>) -> Option<String> {
    match (tuple, class) {
        (Some(tuple), None) => Some(tuple.as_str().to_owned()),
        (None, Some(class)) => Some(format!("class {}", class.as_str())),
        _ => None,
    }
}

/// The time of the grant whose advertising keys `granted_advertising_keys` answers for `provider`: the last done
/// `grant` of the provider in `history` naming those keys.
fn granted_at(history: &History, provider: &str, keys: &[PublicKey]) -> Option<i128> {
    history
        .iter()
        .filter(|(receipt, _)| done(history, receipt))
        .filter_map(|(_, e)| match e {
            Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ChangeCatalogue {
                                change: CatalogueChange::Grant,
                                provider: p,
                                advertising_keys,
                                ..
                            },
                        ..
                    },
                when,
                ..
            }) if p.as_str() == provider && advertising_keys.as_slice() == keys => {
                Some(when.at.unix_nanos())
            }
            _ => None,
        })
        .next_back()
}

impl Register {
    /// Takes in an entry the log recorded, given the history before it: a grant's or a revocation's effect, the
    /// `done` result that carries a catalogue change out, or an advertisement, with the bytes the evidence store
    /// keeps for it.
    pub(super) fn record(
        &mut self,
        settings: &Settings,
        history: &History,
        entry: &Entry,
        kept: Option<&[u8]>,
    ) {
        match entry {
            Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ChangeCatalogue {
                                change: CatalogueChange::Grant | CatalogueChange::RevokeGrant,
                                provider,
                                tuple,
                                class,
                                ..
                            },
                        ..
                    },
                when,
                ..
            }) if granted(tuple, class).is_some() => {
                let Some(granted) = granted(tuple, class) else {
                    return;
                };
                let last = self
                    .dated
                    .entry(provider.as_str().to_owned())
                    .or_default()
                    .entry(granted.clone())
                    .or_insert(i128::MIN);
                *last = (*last).max(when.at.unix_nanos());
                // A revocation counts from its admitted effect, not from its result, until a `failed` result
                // undoes it (`T-020-45`, `F-025`'s L5); a grant only once done. The entry's own index is the
                // history's length.
                if matches!(
                    entry,
                    Entry::Verified(VerifiedEntry {
                        what: What::Effect {
                            action: Action::ChangeCatalogue {
                                change: CatalogueChange::RevokeGrant,
                                ..
                            },
                            ..
                        },
                        ..
                    })
                ) {
                    self.grants
                        .entry(provider.as_str().to_owned())
                        .or_default()
                        .entry(granted)
                        .or_default()
                        .push((when.at.unix_nanos(), false, history.len() as u64));
                }
            }
            // A revocation whose result failed is undone: it counts no more.
            Entry::Verified(VerifiedEntry {
                what: What::Result { effect },
                outcome: Outcome::Failed {},
                ..
            }) => {
                // A cutover whose result failed is no cutover.
                self.cutovers
                    .retain(|(index, ..)| *index != effect.index.get());
                let Some(VerifiedEntry {
                    what:
                        What::Effect {
                            action:
                                Action::ChangeCatalogue {
                                    change: CatalogueChange::RevokeGrant,
                                    provider,
                                    tuple,
                                    class,
                                    ..
                                },
                            ..
                        },
                    ..
                }) = effect_at(history, effect)
                else {
                    return;
                };
                if let Some(changes) = granted(tuple, class).and_then(|g| {
                    self.grants
                        .get_mut(provider.as_str())
                        .and_then(|tuples| tuples.get_mut(&g))
                }) {
                    changes.retain(|(_, granted, index)| *granted || *index != effect.index.get());
                }
            }
            Entry::Verified(VerifiedEntry {
                what: What::Result { effect },
                outcome: Outcome::Done {},
                ..
            }) => {
                let Some(VerifiedEntry {
                    what:
                        What::Effect {
                            action:
                                Action::ChangeCatalogue {
                                    change,
                                    provider,
                                    tuple,
                                    class,
                                    ..
                                },
                            ..
                        },
                    when,
                    ..
                }) = effect_at(history, effect)
                else {
                    return;
                };
                match (change, granted(tuple, class)) {
                    // A revocation was counted from its effect already.
                    (CatalogueChange::Grant, Some(granted)) => {
                        self.grants
                            .entry(provider.as_str().to_owned())
                            .or_default()
                            .entry(granted)
                            .or_default()
                            .push((
                                when.at.unix_nanos(),
                                *change == CatalogueChange::Grant,
                                effect.index.get(),
                            ));
                    }
                    // A module is the operator's only where, when its release is done, the log holds no grant of
                    // it: a granted provider's early release leaves its party to its advertisement, and a grant
                    // after an operator module's release changes nothing.
                    (CatalogueChange::AcceptModule, _)
                        if !self.dated.contains_key(provider.as_str()) =>
                    {
                        self.released.insert(provider.as_str().to_owned());
                    }
                    _ => {}
                }
            }
            // An operator's cutover counts from its admitted effect, as a revocation does: a protocol version going out
            // of force voids statements, which fails closed, until a `failed` result undoes it (`T-020-54`).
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
            }) if matches!(**setting, OperatorSetting::Cutover { .. }) => {
                if let OperatorSetting::Cutover { version, cutover } = &**setting {
                    self.cutovers.push((
                        history.len() as u64,
                        version.as_str().to_owned(),
                        cutover.as_str().to_owned(),
                    ));
                }
            }
            Entry::Stated(StatedEntry {
                what,
                received_at,
                commitment,
                ..
            }) if what.statement.as_str() == ADVERTISEMENT_SHAPE => {
                if let Some(bytes) = kept {
                    // A refused advertisement changes nothing.
                    let _ = self.join(settings, history, bytes, received_at, commitment);
                }
            }
            _ => {}
        }
    }

    /// Whether the register takes in `entry`, which the log is about to append: a catalogue change's effect only
    /// where it is dated within the skew of the log's own clock; and a grant's or a revocation's effect only where it
    /// is dated no earlier than its tuple's last change, or its class's for a verifier's grant (`T-020-30`), so a
    /// tuple's changes run in the log's order and on a clock orchestration doesn't hold. Every other entry it takes as
    /// it is. A stated entry's `received_at`, an advertisement's included, is the log's own clock at the append
    /// (`Register::receives`), so it needs no hold here (`T-022-12`).
    pub(super) fn admits(&self, settings: &Settings, entry: &Entry) -> Result<(), AppendFailure> {
        match entry {
            Entry::Verified(VerifiedEntry {
                what:
                    What::Effect {
                        action:
                            Action::ChangeCatalogue {
                                change,
                                provider,
                                tuple,
                                class,
                                ..
                            },
                        ..
                    },
                when,
                ..
            }) => {
                let at = when.at.unix_nanos();
                settings.on_the_clock(at, CHANGE_OFF_THE_LOGS_CLOCK)?;
                // A tuple's, or a verifier's class's in its place, as the write side keys it (`granted`).
                let last = granted(tuple, class)
                    .filter(|_| {
                        matches!(
                            change,
                            CatalogueChange::Grant | CatalogueChange::RevokeGrant
                        )
                    })
                    .and_then(|g| self.dated.get(provider.as_str())?.get(&g));
                match last {
                    Some(t) if *t > at => Err(AppendFailure::Refused(Violation(
                        CHANGE_BEFORE_ITS_TUPLES_LAST,
                    ))),
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }

    /// When the log receives a stated entry its writer says `maker` made, which it is appending now, to the
    /// nanosecond: the time it records in place of the writer's `received_at` (`THR-3`, `T-022-12`). That is its own
    /// clock's reading, except where the register holds a revocation of a grant of `maker` dated at or after it: a
    /// revocation's effect may be dated up to the skew ahead of the clock (`on_the_clock`), and a statement the log
    /// takes after the revocation is received after it, so the stamp is then a nanosecond after the latest one.
    /// Otherwise `revoked_before_receipt` would read the statement as received before a revocation the log already
    /// held, and attribute it. A revocation a `failed` result undid is no longer in the register, and moves nothing.
    /// A time outside the years a timestamp states is unavailable: the log can't say when it received the entry, so
    /// it records nothing.
    pub(super) fn receives(
        &self,
        settings: &Settings,
        maker: &str,
    ) -> Result<Timestamp, AppendFailure> {
        let now = settings.clock.unix_nanos();
        let revoked = self
            .grants
            .get(maker)
            .into_iter()
            .flat_map(|tuples| tuples.values().flatten())
            .filter(|(_, granted, _)| !granted)
            .map(|(at, _, _)| *at)
            .max();
        let at = match revoked {
            Some(at) if at >= now => at.saturating_add(1),
            _ => now,
        };
        timestamp(at).ok_or(AppendFailure::Unavailable)
    }

    /// Whether a grant of `provider` is in force at `at`: for one of its tuples, the last grant or revocation made
    /// at or before `at` granted it, a tie in time going to the later effect in the log.
    fn in_force(&self, provider: &str, at: i128) -> bool {
        self.grants.get(provider).is_some_and(|tuples| {
            tuples
                .values()
                .any(|changes| latest_at(changes, at).is_some_and(|(_, granted, _)| granted))
        })
    }

    /// Whether every grant of `provider` in force at `made_at` was revoked after it and no later than `received`,
    /// the time the log received the statement: core-internal's `revoked_before_receipt` (`THR-3`, `T-020-39`),
    /// read from the register's grants done and revocations admitted (not undone) as the contract reads them from
    /// the history. Each grant, a tuple's or a verifier's class, is in force at `made_at` where its latest change at
    /// or before it, by the effect's time and the later one on a tie, granted; a grant made again after its
    /// revocation is a new grant and holds nothing made before the revocation. False where no grant was in force at `made_at`, which [`Register::in_force`]
    /// refuses apart. A revocation at the instant of receipt counts as before it.
    fn revoked_before_receipt(&self, provider: &str, made_at: i128, received: i128) -> bool {
        let Some(tuples) = self.grants.get(provider) else {
            return false;
        };
        let mut in_force = tuples
            .values()
            .filter(|changes| latest_at(changes, made_at).is_some_and(|(_, granted, _)| granted))
            .peekable();
        in_force.peek().is_some()
            && in_force.all(|changes| {
                changes
                    .iter()
                    .any(|(t, granted, _)| !granted && *t > made_at && *t <= received)
            })
    }

    /// The protocol versions in force: the deployment's own, and each older one the operator's permitted settings put in
    /// force with its cutover date (`REQ-PRT-4`).
    fn protocol_versions(
        &self,
        settings: &Settings,
    ) -> rutent_contracts::provider_role::ProtocolVersions {
        // The later effect for a version stands.
        let mut latest: BTreeMap<&str, &str> = BTreeMap::new();
        for (_, version, cutover) in &self.cutovers {
            latest.insert(version, cutover);
        }
        latest.into_iter().fold(
            rutent_contracts::provider_role::ProtocolVersions::only(
                settings.protocol_version.as_str(),
            ),
            |versions, (version, cutover)| versions.with_older(version, cutover),
        )
    }

    /// Accepts the advertisement `received`, received at `received_at`, or says nothing about why not: a refusal changes
    /// nothing.
    fn join(
        &mut self,
        settings: &Settings,
        history: &History,
        received: &[u8],
        received_at: &rutent_contracts::router_api::Timestamp,
        commitment: &rutent_contracts::module_interface::Digest,
    ) -> Option<()> {
        let at = received_at.unix_nanos();
        let statement: Statement<Advertisement> = serde_json::from_slice(received).ok()?;
        canonicalize(received).ok()?;
        statement.check_shape().ok()?;
        statement
            // Judged at the time the log received it, never the maker's own `made_at`, so a statement can't be dated
            // back past a cutover (provider-role 4.0.0): the versions in force are the deployment's, and each older one
            // with the date the operator's permitted setting gave it.
            .check_context(
                &settings.deployment,
                &self.protocol_versions(settings),
                received_at.as_str(),
            )
            .ok()?;
        validate_statement(&statement).ok()?;
        let ad = &statement.statement;
        let previous = self.ads.get(&ad.provider).and_then(|h| h.last());
        // The catalogue's rules on what an advertisement declares (`REQ-CAT-16`, `REQ-CAT-20`, `REQ-MDL-1`): a way to
        // follow an outcome, each private node its publisher's alone, and no module the operator publishes.
        if ad.declarations.tracking.is_empty()
            || (previous.is_none() && self.released.contains(&ad.provider))
            || ad
                .private_nodes
                .iter()
                .any(|n| self.nodes.get(n).is_some_and(|p| *p != ad.publisher))
        {
            return None;
        }
        let made_at = nanos(&statement.made_at)?;
        if made_at > at.saturating_add(settings.skew()) || !self.in_force(&ad.provider, at) {
            return None;
        }
        for listed in &ad.keys {
            check_public_key(&listed.public_key.bytes()).ok()?;
        }
        // First trust is the provider's latest grant in force, for an advertisement made after it: its first, or
        // one after a grant made since its last was accepted, which is how a provider recovers a lost key.
        let provider = Id::new(ad.provider.as_str())?;
        let granted = granted_advertising_keys(history, &provider);
        let by_grant = granted.contains(&statement.signature.key)
            && granted_at(history, &ad.provider, granted)
                .is_some_and(|t| made_at > t && previous.is_none_or(|p| t > p.accepted_at));
        if previous.is_none() || by_grant {
            let listed = ad
                .keys
                .iter()
                .all(|k| k.purpose != KeyPurpose::Advertising || granted.contains(&k.public_key));
            if !(by_grant && listed) {
                return None;
            }
        }
        if let Some(previous) = previous {
            // `validate_successor` holds it newer than `previous` too. A provider's publisher never changes
            // (the catalogue's `ProviderChangedPublisher`), so the party it states for doesn't either.
            if !by_grant {
                validate_successor(&previous.statement, &statement).ok()?;
            }
            if previous.statement.statement.publisher != ad.publisher || made_at <= previous.made_at
            {
                return None;
            }
        }
        verify_envelope(
            &statement.signature.key,
            &statement.signature.value,
            received,
        )
        .ok()?;
        self.check_key_history(&statement)?;
        for listed in &statement.statement.keys {
            let seen = match listed.purpose {
                KeyPurpose::Advertising => &mut self.advertising_seen,
                KeyPurpose::Statements => &mut self.statements_seen,
            };
            if !seen.contains(&listed.public_key) {
                seen.push(listed.public_key.clone());
            }
        }
        for node in &statement.statement.private_nodes {
            self.nodes
                .insert(node.clone(), statement.statement.publisher.clone());
        }
        let provider = statement.statement.provider.clone();
        self.ads.entry(provider).or_default().push(Accepted {
            commitment: commitment.clone(),
            statement,
            made_at,
            accepted_at: at,
        });
        Some(())
    }

    /// The advertisement of `provider` the register accepted last, with the commitment of the stated entry that brought
    /// it: the one in force, by every rule [`Register::join`] holds an advertisement to (`T-020-55`). None where no grant
    /// of the provider stands: once every grant is revoked, from the revocation's effect until a `failed` result undoes
    /// it, nothing it advertised is trusted, its declarations included (`T-020-49`, the milestone reviewer's check of
    /// `T-020-55`). A grant made again stands again, and its advertisement with it.
    pub(super) fn accepted(
        &self,
        provider: &str,
    ) -> Option<(
        &rutent_contracts::module_interface::Digest,
        &Statement<Advertisement>,
    )> {
        if !self.stands(provider) {
            return None;
        }
        self.ads
            .get(provider)
            .and_then(|h| h.last())
            .map(|a| (&a.commitment, &a.statement))
    }

    /// Whether a grant of `provider` stands now: for one of its tuples, or a verifier's class, its latest grant or
    /// revocation the register holds granted it, a tie in time going to the later effect in the log.
    fn stands(&self, provider: &str) -> bool {
        self.in_force(provider, i128::MAX)
    }

    /// The rules across history: a dropped statements key stays dropped, and a key's purpose holds everywhere.
    fn check_key_history(&self, statement: &Statement<Advertisement>) -> Option<()> {
        let ad = &statement.statement;
        let history = self.ads.get(&ad.provider).map(Vec::as_slice).unwrap_or(&[]);
        if let Some(last) = history.last() {
            let relisted = history
                .iter()
                .flat_map(|a| &a.statement.statement.keys)
                .filter(|old| old.purpose == KeyPurpose::Statements)
                .filter(|old| !last.lists(&old.public_key, KeyPurpose::Statements))
                .any(|old| ad.keys.iter().any(|k| k.public_key == old.public_key));
            if relisted {
                return None;
            }
        }
        let crossed = ad.keys.iter().any(|k| match k.purpose {
            KeyPurpose::Advertising => self.statements_seen.contains(&k.public_key),
            KeyPurpose::Statements => self.advertising_seen.contains(&k.public_key),
        });
        (!crossed).then_some(())
    }
}

/// The register read as [`StatementKeys`], with the settings.
pub(super) struct Keys<'a> {
    pub(super) settings: &'a Settings,
    pub(super) register: &'a Register,
}

impl StatementKeys for Keys<'_> {
    fn deployment(&mut self) -> Result<Deployment, AppendFailure> {
        Ok(self.settings.deployment.clone())
    }

    fn operator(&mut self) -> Result<Id, AppendFailure> {
        Ok(self.settings.operator.clone())
    }

    fn publisher(&mut self, maker: &Id) -> Result<Option<Id>, AppendFailure> {
        let settings = self.settings;
        if maker == &settings.operator {
            return Ok(Some(settings.operator_party.clone()));
        }
        let register = self.register;
        if let Some(accepted) = register.ads.get(maker.as_str()).and_then(|h| h.last()) {
            return Ok(Id::new(accepted.statement.statement.publisher.as_str()));
        }
        // A module the operator publishes: the log holds an accepted release of it, and no advertisement.
        Ok(register
            .released
            .contains(maker.as_str())
            .then(|| settings.operator_party.clone()))
    }

    fn signs_for(
        &mut self,
        maker: &Id,
        key: &SignedWith,
        at: &Timestamp,
        received: &Timestamp,
    ) -> Result<bool, AppendFailure> {
        let settings = self.settings;
        if maker == &settings.operator {
            return Ok(key.key == settings.deployment.operator_key);
        }
        let (at, received) = (at.unix_nanos(), received.unix_nanos());
        // A statement received after the revocation of every grant that would attribute it is attributed to no
        // one, whatever its `made_at` (`THR-3`).
        if self
            .register
            .revoked_before_receipt(maker.as_str(), at, received)
        {
            return Ok(false);
        }
        let Some(history) = self.register.ads.get(maker.as_str()) else {
            return Ok(false);
        };
        let (Some(then), Some(accepted)) =
            (history.iter().rfind(|a| a.made_at <= at), history.last())
        else {
            return Ok(false);
        };
        // Ed25519 is the one scheme, so the key's bytes name it.
        Ok(self.register.in_force(maker.as_str(), at)
            && then.lists(&key.key, KeyPurpose::Statements)
            && accepted.lists(&key.key, KeyPurpose::Statements))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rutent_contracts::core_internal::revoked_before_receipt as contracts_rule;
    use serde_json::Value;
    use std::path::Path;

    /// The contract's attribution fixtures, by name, each with its history renumbered so a receipt's index is its
    /// place in the history, as the log numbers them: a result still names its effect.
    fn fixtures() -> Vec<(String, Value)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/core-internal/fixtures/attribution");
        let mut out: Vec<(String, Value)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|p| {
                let case = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
                (p.file_stem().unwrap().to_string_lossy().into_owned(), case)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn history_of(name: &str, case: &Value) -> Vec<(Receipt, Entry)> {
        let items = case["history"].as_array().cloned().unwrap_or_default();
        let mut places: BTreeMap<u64, usize> = BTreeMap::new();
        for (place, i) in items.iter().enumerate() {
            let index = i["receipt"]["index"].as_u64().unwrap();
            assert!(
                places.insert(index, place).is_none(),
                "{name}: receipt index {index} is not unique"
            );
        }
        items
            .into_iter()
            .enumerate()
            .map(|(place, mut item)| {
                item["receipt"]["index"] = place.into();
                if let Some(effect) = item["entry"]["what"].get_mut("effect") {
                    let at = effect["index"].as_u64().and_then(|i| places.get(&i));
                    let at = at.unwrap_or_else(|| panic!("{name}: a result's effect is not found"));
                    effect["index"] = (*at).into();
                }
                (
                    serde_json::from_value(item["receipt"].clone()).unwrap(),
                    serde_json::from_value(item["entry"].clone()).unwrap(),
                )
            })
            .collect()
    }

    /// `case` with every grant and revocation effect dated at the time of the first one, where it holds two or more:
    /// the changes tie, and the later effect in the log decides each, though the results come last in the opposite order.
    fn at_one_instant(case: &Value) -> Option<Value> {
        let mut case = case.clone();
        let mut first = None;
        let mut changes = 0;
        for item in case["history"].as_array_mut()? {
            let entry = &mut item["entry"];
            if entry["what"]["call"] == "effect"
                && entry["what"]["action"]["kind"] == "change_catalogue"
                && ["grant", "revoke_grant"].contains(&entry["what"]["action"]["change"].as_str()?)
            {
                let at = first.get_or_insert_with(|| entry["when"]["at"].clone());
                entry["when"]["at"] = at.clone();
                changes += 1;
            }
        }
        // The results come last, in the opposite order to their effects, so the order the results arrive in is not
        // the effects' order.
        let items = case["history"].as_array_mut()?;
        let (results, mut rest): (Vec<Value>, Vec<Value>) = std::mem::take(items)
            .into_iter()
            .partition(|i| i["entry"]["what"]["call"] == "result");
        rest.extend(results.into_iter().rev());
        *items = rest;
        (changes >= 2).then_some(case)
    }

    /// The register as the log builds it from `history`, entry by entry.
    fn register_of(case: &Value, history: &[(Receipt, Entry)]) -> Register {
        let settings = Settings::new(
            Id::new("log-main").unwrap(),
            serde_json::from_value(case["deployment"].clone()).unwrap(),
            Id::new("op-login-2").unwrap(),
            Id::new("operator-party").unwrap(),
        );
        let mut register = Register::default();
        for (place, (_, entry)) in history.iter().enumerate() {
            register.record(&settings, &history[..place], entry, None);
        }
        register
    }

    /// The contract's `revoked_before_receipt` and the register's reading of it agree over every attribution
    /// fixture, and over a copy of each with every change effect dated at one instant (so the later effect in the log
    /// decides each tie), at the claim's own times and at the time of each entry in its history, each with five
    /// received times around the making, so the port can't drift from the rule (`THR-3`, the review's Low on the
    /// register). No fixture holds a verifier's class grant, so the classes' reading is compared by no case here. Nor does
    /// the tie-break show here: a tie decides whether a grant is in force at `made_at`, and the rule then asks for a
    /// revocation strictly after `made_at`, which no tied change is, so the rule's answer is the same either way (the
    /// tie-break is held by `changes_at_one_instant_are_ordered_by_their_effects`).
    // verifies: THR-3
    #[test]
    fn contracts_revoked_before_receipt_and_the_register_agree_over_the_attribution_fixtures() {
        let (mut compared, mut revoked) = (0, 0);
        let mut tied = 0;
        let cases = fixtures().into_iter().flat_map(|(name, case)| {
            let copy = at_one_instant(&case).map(|c| (format!("{name} (tied)"), c));
            [Some((name, case)), copy].into_iter().flatten()
        });
        for (name, case) in cases {
            if case["history"].as_array().is_none_or(|h| h.is_empty()) {
                continue;
            }
            tied += usize::from(name.ends_with("(tied)"));
            let claim: StatedEntry = serde_json::from_value(case["claim"].clone()).unwrap();
            let history = history_of(&name, &case);
            let register = register_of(&case, &history);
            let maker = claim.attribution.maker().acts.clone();
            let mut mades = vec![claim.when.at.clone()];
            for (_, entry) in &history {
                if let Entry::Verified(v) = entry {
                    mades.push(v.when.at.clone());
                }
            }
            for made in mades {
                let at = |seconds: i128| {
                    Timestamp::new(rfc3339(made.unix_nanos() + seconds * 1_000_000_000)).unwrap()
                };
                for received in [
                    claim.received_at.clone(),
                    made.clone(),
                    at(1),
                    at(86_400),
                    at(30 * 86_400),
                ] {
                    let theirs = contracts_rule(&history, &maker, &made, &received);
                    let ours = register.revoked_before_receipt(
                        maker.as_str(),
                        made.unix_nanos(),
                        received.unix_nanos(),
                    );
                    assert_eq!(
                        ours,
                        theirs,
                        "{name}, made {}, received {}",
                        made.as_str(),
                        received.as_str()
                    );
                    compared += 1;
                    revoked += usize::from(theirs);
                }
            }
        }
        assert!(tied >= 5, "tied copies: {tied}");
        assert!(compared >= 200, "{compared}");
        assert!(revoked >= 8, "the fixtures revoke: {revoked}");
    }

    /// An RFC 3339 UTC timestamp for `nanos` since the epoch, in whole seconds.
    fn rfc3339(nanos: i128) -> String {
        let secs = (nanos / 1_000_000_000) as i64;
        let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        // Civil date from days since 1970-01-01 (Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            rest / 3600,
            rest % 3600 / 60,
            rest % 60
        )
    }
}
