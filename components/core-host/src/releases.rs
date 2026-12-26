//! A provider's release admitted on the core host, and the store that keeps it for the next start (`T-030-16`, part 1;
//! the engineer's rulings of 2026-12-03, `agents/builder-b/RULING-T-030-16.md`).
//!
//! **The admission is a decided command** (`admit_release`, on the transport): the operator's login carries the
//! provider's signed release assertion and the two binaries it states. In order:
//!
//! 1. policy decides it, as a catalogue change of its own (`CatalogueChange::AdmitRelease`, the permission
//!    `change:admit_release`), and its decision is recorded, permitted or refused: a refused admission admits nothing;
//! 2. each binary's digest is held to the one the signed assertion states;
//! 3. the release is kept in the store, with its copy;
//! 4. the effect is appended;
//! 5. on a mismatch, the result `failed_for digest_mismatch` at once, the platform never called; otherwise the platform
//!    admits it (`Platform::admit`, which judges the provider's signed assertion against its accepted advertisement)
//!    and the result is `done`, or `failed_for refused_by_the_platform`, or `failed_for of_another_deployment` where the
//!    signed assertion is a statement of another deployment (`REQ-PRT-1`, `T-030-09`).
//!
//! Admission accepts nothing beyond the platform's own automatic acceptance: a release that needs the operator's
//! acceptance waits for it (`change_release`'s `accept`, `REQ-MDL-3`). Publishing stays the provider's.
//!
//! **At start**, before Core takes a call, every release whose admission's effect has a `done` result is admitted
//! again from the store, in the order the log holds them, so the platform's record puts each back where it stood. A
//! release the log holds withdrawn, revoked or declared exploited is kept as evidence and never compiled again
//! (`THR-85`). An admission whose effect has no result (a crash between them), a stored release that is missing, or
//! one whose binaries are no longer the ones its assertion states, is held: it needs a new permitted admission.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use rutent_contracts::core_internal::calls::{
    AppendFailure, Decisions as _, GeneralEntry, Log as _,
};
use rutent_contracts::core_internal::{
    Action, Actor, CatalogueChange, DecisionRequest, Entry, Outcome, Receipt, ResultFailure,
    TimeSource, VerifiedEntry, VerifiedKind, What, When,
};
use rutent_contracts::module_interface::{Parts, ReleaseAssertion};
use rutent_contracts::provider_role::ContextMismatch;
use rutent_contracts::provider_role::Statement;
use rutent_contracts::router_api::Id;
use rutent_core_orch::rounds::Fresh as _;
use rutent_core_orch::snapshot::Clock as _;
use rutent_prov::module::admission::Unverified;
use rutent_prov::module::types::Admitted;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::CoreHost;
use crate::calls::Answered;
use crate::transport::refusal;

/// What a store keeps of one release: its signed assertion, as the bytes it arrived in, and its two binaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The assertion's bytes.
    pub assertion: Vec<u8>,
    /// The binaries.
    pub binaries: Parts<Vec<u8>>,
}

/// The release store on the host's volume, with its copy: each release under its provider and version, written once.
#[derive(Debug, Clone)]
pub struct ReleaseStore {
    dir: PathBuf,
    copy: PathBuf,
}

const FILES: [&str; 3] = ["assertion", "sandboxed", "outside"];

fn name_of(text: &str) -> io::Result<&str> {
    // A provider's and a version's identifiers name a directory: nothing that walks out of the store.
    if text.is_empty() || text.starts_with('.') || text.contains(['/', '\\']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a name in the store",
        ));
    }
    Ok(text)
}

impl ReleaseStore {
    /// The store at `dir`, its copy at `copy`, each made where it is missing.
    ///
    /// # Errors
    ///
    /// Where either can't be made.
    pub fn open(dir: &Path, copy: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        std::fs::create_dir_all(copy)?;
        Ok(ReleaseStore {
            dir: dir.to_path_buf(),
            copy: copy.to_path_buf(),
        })
    }

    fn place(root: &Path, provider: &str, version: &str) -> io::Result<PathBuf> {
        Ok(root.join(name_of(provider)?).join(name_of(version)?))
    }

    /// Keeps `kept` as `provider`'s release `version`, in the store and then its copy, each file written whole and
    /// synced. The same
    /// bytes again are kept already; other bytes under the same version are refused: a changed release is another
    /// admission, under another version.
    ///
    /// # Errors
    ///
    /// Where a file can't be written or synced, or other bytes are kept under the version.
    pub fn keep(&self, provider: &str, version: &str, kept: &Kept) -> io::Result<()> {
        let bytes = [
            &kept.assertion,
            &kept.binaries.sandboxed,
            &kept.binaries.outside,
        ];
        for root in [&self.dir, &self.copy] {
            let place = Self::place(root, provider, version)?;
            std::fs::create_dir_all(&place)?;
            for (name, bytes) in FILES.iter().zip(bytes) {
                let path = place.join(name);
                match std::fs::read(&path) {
                    Ok(there) if &there == bytes => continue,
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "another release is kept under this version",
                        ));
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                // Written whole under a temporary name, synced, then renamed into place and the directory synced: a
                // crash leaves the file there whole or not at all, never short.
                let temporary = place.join(format!(".{name}.writing"));
                let mut file = std::fs::File::create(&temporary)?;
                file.write_all(bytes)?;
                file.sync_all()?;
                std::fs::rename(&temporary, &path)?;
                std::fs::File::open(&place)?.sync_all()?;
            }
        }
        Ok(())
    }

    /// `provider`'s release `version` as the store keeps it, or `None` where it is missing.
    pub fn read(&self, provider: &str, version: &str) -> Option<Kept> {
        let place = Self::place(&self.dir, provider, version).ok()?;
        let read = |name: &str| std::fs::read(place.join(name)).ok();
        Some(Kept {
            assertion: read("assertion")?,
            binaries: Parts {
                sandboxed: read("sandboxed")?,
                outside: read("outside")?,
            },
        })
    }
}

/// The SHA-256 digest of `bytes`, in lower-case hexadecimal.
fn sha256(bytes: &[u8]) -> String {
    rutent_prov::module::wire::sha256(bytes)
}

/// Whether `kept`'s binaries are the ones its signed assertion states, by digest; `None` where the assertion doesn't
/// read as one.
fn binaries_are_the_assertions(kept: &Kept) -> Option<bool> {
    let assertion: Statement<ReleaseAssertion> = serde_json::from_slice(&kept.assertion).ok()?;
    let parts = &assertion.statement.parts;
    Some(
        parts.sandboxed.digest.value.as_str() == sha256(&kept.binaries.sandboxed)
            && parts.outside.digest.value.as_str() == sha256(&kept.binaries.outside),
    )
}

/// The provider and version a release's signed assertion declares; `None` where it doesn't read as one.
fn declared(assertion: &[u8]) -> Option<(Id, Id)> {
    let assertion: Statement<ReleaseAssertion> = serde_json::from_slice(assertion).ok()?;
    let declaration = &assertion.statement.declaration;
    Some((
        Id::new(declaration.provider.as_str())?,
        Id::new(declaration.version.as_str())?,
    ))
}

/// The admission's action: the change, the provider and the version, and nothing else.
fn admission(provider: &Id, version: &Id) -> Action {
    Action::ChangeCatalogue {
        change: CatalogueChange::AdmitRelease,
        provider: provider.clone(),
        version: Some(version.clone()),
        tuple: None,
        class: None,
        advertising_keys: Vec::new(),
        statement_key: None,
        setting: None,
        versions: Vec::new(),
        public_network: None,
    }
}

/// The body of `admit_release`, beside its `role`: the assertion and the binaries, each in standard base64.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmitRelease {
    assertion: String,
    sandboxed: String,
    outside: String,
}

/// The releases a log holds admitted, in its order, and those it holds no further: each admission's provider and
/// version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admissions {
    /// Admitted: the release's last admission ended `done`, in the log's order of those admissions, and the release was
    /// never withdrawn, revoked or declared exploited.
    pub admitted: Vec<(Id, Id)>,
    /// Held: the release's last admission has an effect with no result. Each needs a new permitted admission.
    pub held: Vec<(Id, Id)>,
}

/// Why the start held a release (`T-033-01`): each needs a new permitted admission, and each is a different thing to
/// look at, so each is named apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// Its last admission was cut off: it has an effect with no result. Nothing is wrong with its bytes.
    Interrupted,
    /// Its stored bytes are missing, or are not the assertion's.
    Bytes,
    /// The platform no longer takes it (its provider's advertisement is no longer accepted, say).
    NotTaken,
}

impl Held {
    /// The line the operator reads at start for `provider`'s `version` held for this reason.
    pub fn note(self, provider: &str, version: &str) -> String {
        let why = match self {
            Held::Interrupted => "its last admission was cut off before it had a result",
            Held::Bytes => {
                "its stored bytes are missing or are not the assertion's: look at the host's volume first"
            }
            Held::NotTaken => "the platform no longer takes it",
        };
        format!(
            "the core host holds {provider}'s release {version} until the operator admits it again: {why}"
        )
    }
}

/// How an admission the log holds ended, for the release it names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Settled {
    Done,
    Held,
}

/// Whether `outcome`, a result's, says the change didn't take place.
fn failed(outcome: Option<Outcome>) -> bool {
    matches!(
        outcome,
        Some(Outcome::Failed {} | Outcome::FailedFor { .. })
    )
}

/// The admissions `entries` hold (see [`Admissions`]).
///
/// Each release settles on its last admission that took place or may have: one ended `done` admits it, one whose
/// effect has no result holds it, and one that failed (a digest mismatch, the platform's refusal) leaves it as it
/// was. A release the log holds withdrawn, revoked or declared exploited is never admitted again, whatever its
/// admissions: Core counts such a change as taken once its effect is recorded, so only a result that says it failed
/// leaves the release in force.
pub fn admissions(entries: &[(Receipt, Entry)]) -> Admissions {
    let verified = || {
        entries.iter().filter_map(|(receipt, entry)| match entry {
            Entry::Verified(v) => Some((receipt, v)),
            Entry::Stated(_) => None,
        })
    };
    let result_of = |effect: &Receipt| {
        verified().find_map(|(_, v)| match &v.what {
            What::Result { effect: of } if of == effect => Some(v.outcome),
            _ => None,
        })
    };
    // Each release's last admission, in the order those admissions were made.
    let mut last: Vec<((Id, Id), Settled)> = Vec::new();
    let mut ended: Vec<(Id, Id)> = Vec::new();
    for (receipt, v) in verified() {
        let What::Effect {
            action:
                Action::ChangeCatalogue {
                    change,
                    provider,
                    version: Some(version),
                    ..
                },
            ..
        } = &v.what
        else {
            continue;
        };
        let release = (provider.clone(), version.clone());
        match change {
            CatalogueChange::AdmitRelease => {
                let settled = match result_of(receipt) {
                    Some(Outcome::Done {}) => Settled::Done,
                    None => Settled::Held,
                    Some(_) => continue,
                };
                last.retain(|(r, _)| r != &release);
                last.push((release, settled));
            }
            CatalogueChange::WithdrawRelease
            | CatalogueChange::RevokeRelease
            | CatalogueChange::DeclareExploited
                if !failed(result_of(receipt)) =>
            {
                ended.push(release);
            }
            _ => {}
        }
    }
    last.retain(|(release, _)| !ended.contains(release));
    let of = |kind: Settled| {
        last.iter()
            .filter(|(_, k)| *k == kind)
            .map(|(release, _)| release.clone())
            .collect()
    };
    Admissions {
        admitted: of(Settled::Done),
        held: of(Settled::Held),
    }
}

impl CoreHost {
    /// Appends one of the core host's records about a release, by Core, on Core's clock.
    fn record_release(&mut self, what: What, outcome: Outcome) -> Result<Receipt, AppendFailure> {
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
            outcome,
        });
        entry.check().map_err(AppendFailure::Refused)?;
        let entry = GeneralEntry::try_from(entry).map_err(AppendFailure::Refused)?;
        self.general.append(&entry)
    }

    /// Admits the release `body` carries, by `caller`, as the module's documentation gives.
    pub(crate) fn admit_release(&mut self, caller: &Actor, body: Value) -> Answered {
        let not_done = |why: &str| {
            (
                200,
                serde_json::to_vec(&json!({ "not_done": why })).unwrap_or_default(),
            )
        };
        let Ok(AdmitRelease {
            assertion,
            sandboxed,
            outside,
        }) = serde_json::from_value(body)
        else {
            return (400, refusal("the body is not the call's"));
        };
        let decode = |text: &str| base64::engine::general_purpose::STANDARD.decode(text);
        let (Ok(assertion), Ok(sandboxed), Ok(outside)) =
            (decode(&assertion), decode(&sandboxed), decode(&outside))
        else {
            return (
                400,
                refusal("the assertion and binaries are standard base64"),
            );
        };
        let Some((provider, version)) = declared(&assertion) else {
            return (400, refusal("the assertion is not a release assertion"));
        };
        let kept = Kept {
            assertion,
            binaries: Parts { sandboxed, outside },
        };
        // 1. Policy decides, and its decision records the attempt.
        let action = admission(&provider, &version);
        let Some(at) = self.clock.now().timestamp() else {
            return not_done("Core's clock can't be read");
        };
        let request = DecisionRequest {
            request: self.fresh.id(),
            caller: caller.clone(),
            action: action.clone(),
            at,
        };
        let decision = match self.policy.clone().decide(&request) {
            Ok(decision) => decision,
            Err(e) => return not_done(&format!("{e:?}")),
        };
        let Some(permit) = decision.permit() else {
            return not_done(&format!("NotPermitted({:?})", decision.outcome));
        };
        // 2. The binaries held to the signed assertion, before anything else is kept or appended.
        let matches = binaries_are_the_assertions(&kept) == Some(true);
        // 3. Kept, with its copy, where it is the assertion's.
        if matches
            && let Err(e) = self
                .release_store
                .keep(provider.as_str(), version.as_str(), &kept)
        {
            return not_done(&format!("the release can't be kept: {e}"));
        }
        // 4. The effect.
        let effect = match self.record_release(
            What::Effect {
                action,
                decision: permit,
            },
            Outcome::ToTakeEffect {},
        ) {
            Ok(effect) => effect,
            Err(e) => return not_done(&format!("{e:?}")),
        };
        // 5. The platform admits it, or not, and the result.
        let mut admitted = None;
        let outcome = if matches {
            let at = self.clock.now().floor();
            match self
                .platform
                .admit(&kept.assertion, &kept.binaries, &mut self.catalogue, at)
            {
                Admitted::Artefact(artefact) => {
                    admitted = Some(artefact);
                    Outcome::Done {}
                }
                // A statement of another deployment, void here: its own reason in the log (`REQ-PRT-1`, `T-030-09`).
                Admitted::Unverified(Unverified::WrongContext(ContextMismatch::Deployment {
                    ..
                })) => Outcome::FailedFor {
                    why: ResultFailure::OfAnotherDeployment,
                },
                _ => Outcome::FailedFor {
                    why: ResultFailure::RefusedByThePlatform,
                },
            }
        } else {
            Outcome::FailedFor {
                why: ResultFailure::DigestMismatch,
            }
        };
        let result = match self.record_release(
            What::Result {
                effect: effect.clone(),
            },
            outcome,
        ) {
            Ok(result) => result,
            Err(e) => return not_done(&format!("{e:?}")),
        };
        // Accepted at once where only an automatic acceptance was required: its module is in force (gap C).
        if let Some(artefact) = admitted {
            self.release_accepted(&artefact);
        }
        match outcome {
            Outcome::Done {} => (
                200,
                serde_json::to_vec(&json!({ "done": {
                    "provider": provider, "version": version, "effect": effect, "result": result,
                }}))
                .unwrap_or_default(),
            ),
            Outcome::FailedFor { why } => not_done(
                serde_json::to_value(why)
                    .ok()
                    .and_then(|w| w.as_str().map(str::to_owned))
                    .as_deref()
                    .unwrap_or("failed"),
            ),
            _ => not_done("failed"),
        }
    }

    /// Admits again, from the store and in the log's order, every release the log holds admitted, as the module's
    /// documentation gives: the releases held, each needing a new permitted admission.
    pub(crate) fn readmit(&mut self) -> Vec<(Id, Id, Held)> {
        let Admissions { admitted, held } = admissions(self.log.borrow().entries());
        let mut held: Vec<(Id, Id, Held)> = held
            .into_iter()
            .map(|(provider, version)| (provider, version, Held::Interrupted))
            .collect();
        let at = self.clock.now().floor();
        for (provider, version) in admitted {
            let Some(kept) = self
                .release_store
                .read(provider.as_str(), version.as_str())
                .filter(|kept| binaries_are_the_assertions(kept) == Some(true))
            else {
                held.push((provider, version, Held::Bytes));
                continue;
            };
            // A release the platform no longer takes (its provider's advertisement no longer accepted, say) is held
            // too, for the operator to see.
            let readmitted =
                self.platform
                    .admit(&kept.assertion, &kept.binaries, &mut self.catalogue, at);
            match readmitted {
                Admitted::Artefact(artefact) => self.release_accepted(&artefact),
                _ => held.push((provider, version, Held::NotTaken)),
            }
        }
        held
    }

    /// Records a release the platform accepted (`T-030-16`, part 4a, gap C): Core's releases take it (the calls its
    /// module declares, which a route names), and its provider's module version in force is the catalogue's to name
    /// in each of its tuples' figures ([`CoreHost::module_in_force`]). A release still waiting for its acceptance is
    /// recorded by neither until it is accepted.
    pub(crate) fn release_accepted(
        &mut self,
        artefact: &rutent_contracts::module_interface::AdmissionArtefact,
    ) {
        if artefact.acceptance.accepted.is_none() {
            return;
        }
        let _ = self.releases.record(artefact);
        self.module_in_force(artefact.declaration().provider.as_str());
    }

    /// Sets `provider`'s module version in the catalogue to the one the platform holds in force (`T-030-16`, part 4a,
    /// gap C). A tuple whose provider the catalogue names no module version for is left out of every snapshot, so
    /// before this nothing on the core host was routable or priced. It is set after every change of a provider's
    /// releases on the core host: an admission done, a re-admission at start, an acceptance, a promotion, a roll-back
    /// and any other lifecycle change. Where the platform holds none in force, the catalogue keeps the version it last
    /// named: an operation can't reach a module that isn't running, as the platform refuses it.
    pub(crate) fn module_in_force(&mut self, provider: &str) {
        if let Some(version) = self
            .platform
            .active_version(provider)
            .and_then(rutent_contracts::router_api::Version::new)
        {
            self.catalogue.set_module_version(provider, version);
        }
    }

    /// The releases held at the last start: each needs a new permitted admission (`T-030-16`).
    pub fn releases_held(&self) -> Vec<(Id, Id)> {
        self.releases_held
            .iter()
            .map(|(provider, version, _)| (provider.clone(), version.clone()))
            .collect()
    }

    /// What the operator reads at start for each release [`CoreHost::releases_held`] names, one line each (`T-033-01`):
    /// the restart runbook's way of finding out which releases to admit again.
    pub fn release_hold_notes(&self) -> Vec<String> {
        self.releases_held
            .iter()
            .map(|(provider, version, why)| why.note(provider.as_str(), version.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Admissions, Held, admissions};
    use rutent_contracts::core_internal::{Entry, Receipt};
    use rutent_contracts::router_api::Id;
    use serde_json::{Value, json};

    // verifies: NFR-6
    #[test]
    fn each_reason_a_release_is_held_is_named_apart_for_the_operator() {
        let notes: Vec<String> = [Held::Interrupted, Held::Bytes, Held::NotTaken]
            .map(|why| why.note("provider-a", "1.0.0"))
            .to_vec();
        for note in &notes {
            assert!(
                note.starts_with(
                    "the core host holds provider-a's release 1.0.0 until the operator admits it again: "
                ),
                "{note}"
            );
        }
        assert!(notes[0].ends_with("its last admission was cut off before it had a result"));
        assert!(notes[1].contains("stored bytes are missing"));
        assert!(notes[2].ends_with("the platform no longer takes it"));
        // A crash must not read as tampering: only the bytes' line points at the volume.
        assert!(!notes[0].contains("volume") && !notes[2].contains("volume"));
    }

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/core-internal/fixtures/valid")
            .join(format!("{name}.json"));
        serde_json::from_slice(&std::fs::read(path).expect("the fixture")).expect("JSON")
    }

    fn receipt(index: u64) -> Receipt {
        serde_json::from_value(json!({
            "log": "log-main",
            "index": index,
            "entry": { "algorithm": "sha-256", "value": format!("{index:064x}") },
        }))
        .expect("a receipt")
    }

    /// An effect of `change` on `version` at `index`.
    fn effect(index: u64, change: &str, version: &str) -> (Receipt, Entry) {
        let mut entry = fixture("verified-entry-of-an-effect");
        entry["what"]["action"] = json!({
            "kind": "change_catalogue", "change": change, "provider": "acme-co", "version": version,
        });
        (
            receipt(index),
            serde_json::from_value(entry).expect("an effect"),
        )
    }

    /// A result at `index` of the effect at `of`, with `outcome`.
    fn result(index: u64, of: u64, outcome: Value) -> (Receipt, Entry) {
        let mut entry = fixture("verified-entry-of-a-result-unanswered");
        entry["what"]["effect"] = serde_json::to_value(receipt(of)).expect("JSON");
        entry["outcome"] = outcome;
        (
            receipt(index),
            serde_json::from_value(entry).expect("a result"),
        )
    }

    fn release(version: &str) -> (Id, Id) {
        (Id::new("acme-co").unwrap(), Id::new(version).unwrap())
    }

    /// Only an admission whose effect has a `done` result is admitted again at start, in the log's order. One whose
    /// effect has no result, a crash between them, is held: it needs a new permitted admission (the engineer's ruling of
    /// 2026-12-03). One that failed, for a digest mismatch or the platform's refusal, is neither. A release withdrawn,
    /// revoked or declared exploited after its admission is never admitted again.
    // verifies: NFR-6, INV-7
    #[test]
    fn admission_whose_effect_has_no_result_is_held_at_start() {
        let done = json!({ "status": "done" });
        let entries = vec![
            effect(0, "admit_release", "1.0.0"),
            result(1, 0, done.clone()),
            effect(2, "admit_release", "1.1.0"),
            // 1.1.0's effect has no result: a crash between them.
            effect(3, "admit_release", "1.2.0"),
            result(
                4,
                3,
                json!({ "status": "failed_for", "why": "digest_mismatch" }),
            ),
            effect(5, "admit_release", "1.3.0"),
            result(6, 5, done.clone()),
            effect(7, "admit_release", "1.4.0"),
            result(8, 7, done.clone()),
            // 1.3.0 withdrawn and 1.4.0 declared exploited after their admissions.
            effect(9, "withdraw_release", "1.3.0"),
            result(10, 9, done.clone()),
            effect(11, "declare_exploited", "1.4.0"),
            result(12, 11, done),
        ];
        assert_eq!(
            admissions(&entries),
            Admissions {
                admitted: vec![release("1.0.0")],
                held: vec![release("1.1.0")],
            }
        );
    }

    /// Core counts a withdrawal, a revocation or a declaration of an exploit as taken once its effect is recorded: one
    /// whose effect has no result (a crash between them) ends the release, and is never admitted again. Only a result
    /// that says it failed leaves the release in force (the row review of #392, M1).
    // verifies: NFR-6, INV-7
    #[test]
    fn release_ended_by_an_effect_with_no_result_is_not_admitted_again() {
        let done = json!({ "status": "done" });
        let entries = vec![
            effect(0, "admit_release", "1.0.0"),
            result(1, 0, done.clone()),
            effect(2, "admit_release", "1.1.0"),
            result(3, 2, done.clone()),
            effect(4, "admit_release", "1.2.0"),
            result(5, 4, done.clone()),
            // 1.0.0's exploit declared, with no result; 1.1.0 revoked, with no result; 1.2.0's withdrawal failed.
            effect(6, "declare_exploited", "1.0.0"),
            effect(7, "revoke_release", "1.1.0"),
            effect(8, "withdraw_release", "1.2.0"),
            result(9, 8, json!({ "status": "failed" })),
        ];
        assert_eq!(
            admissions(&entries),
            Admissions {
                admitted: vec![release("1.2.0")],
                held: vec![],
            }
        );
    }

    /// Each release settles on its last admission that took place or may have (the row review of #392, L1): held, then
    /// admitted by a new permitted admission, it is admitted and no longer held; admitted twice, it is admitted once,
    /// in the place of its last admission; and an admission that failed leaves it as it was.
    // verifies: NFR-6
    #[test]
    fn release_settles_on_its_last_admission() {
        let done = json!({ "status": "done" });
        let mismatch = json!({ "status": "failed_for", "why": "digest_mismatch" });
        let entries = vec![
            // 1.0.0 held, then admitted.
            effect(0, "admit_release", "1.0.0"),
            effect(1, "admit_release", "1.0.0"),
            result(2, 1, done.clone()),
            // 1.1.0 admitted, then 1.0.0 again.
            effect(3, "admit_release", "1.1.0"),
            result(4, 3, done.clone()),
            effect(5, "admit_release", "1.0.0"),
            result(6, 5, done.clone()),
            // 1.2.0 admitted, then an admission of it that failed; 1.3.0 held, then one that failed.
            effect(7, "admit_release", "1.2.0"),
            result(8, 7, done),
            effect(9, "admit_release", "1.2.0"),
            result(10, 9, mismatch.clone()),
            effect(11, "admit_release", "1.3.0"),
            effect(12, "admit_release", "1.3.0"),
            result(13, 12, mismatch),
        ];
        assert_eq!(
            admissions(&entries),
            Admissions {
                admitted: vec![release("1.1.0"), release("1.0.0"), release("1.2.0")],
                held: vec![release("1.3.0")],
            }
        );
    }
}

/// The platform's releases as Core's lifecycle changes them, keeping the release an acceptance accepted (`T-030-16`,
/// part 4a, gap C): Core's `Judged` hands the platform's accepted artefact back to no one, and the core host records
/// it ([`CoreHost::release_accepted`]). Every other change is `Judged`'s own.
pub(crate) struct Accepting<'a> {
    /// The platform and its judge.
    pub judged: rutent_core_orch::segments::lifecycle::Judged<'a, crate::platform::ProductionWorld>,
    /// The release the acceptance accepted, once it did.
    pub accepted: Option<rutent_contracts::module_interface::AdmissionArtefact>,
}

mod accepting {
    use std::collections::BTreeSet;

    use rutent_contracts::core_internal::Effect;
    use rutent_contracts::module_interface::Digest;
    use rutent_contracts::router_api::Id;
    use rutent_core_orch::segments::lifecycle::{Releases, Waiting};
    use rutent_prov::catalogue::Instant;
    use rutent_prov::module::lifecycle::{LifecycleRefusal, Mark};

    use super::Accepting;

    impl Releases for Accepting<'_> {
        fn waiting(&self, provider: &Id) -> Option<Waiting> {
            self.judged.waiting(provider)
        }
        fn held(&self, provider: &Id) -> Option<BTreeSet<String>> {
            self.judged.held(provider)
        }
        fn accept(
            &mut self,
            _effect: &Effect,
            provider: &Id,
            digest: &Digest,
            by: &Id,
            at: Instant,
        ) -> Result<(), LifecycleRefusal> {
            let accepted = self
                .judged
                .platform
                .accept(
                    provider.as_str(),
                    digest,
                    by.as_str(),
                    self.judged.judge,
                    at,
                )
                .ok_or(LifecycleRefusal::NoSuchVersion)?;
            self.accepted = Some(accepted);
            Ok(())
        }
        fn withdraw(
            &mut self,
            effect: &Effect,
            provider: &Id,
            digest: &Digest,
            by: &Id,
            at: Instant,
        ) -> Result<(), LifecycleRefusal> {
            self.judged.withdraw(effect, provider, digest, by, at)
        }
        fn revoke(
            &mut self,
            effect: &Effect,
            provider: &Id,
            version: &Id,
            by: &Id,
            at: Instant,
        ) -> Result<Option<String>, LifecycleRefusal> {
            self.judged.revoke(effect, provider, version, by, at)
        }
        fn declare_exploited(
            &mut self,
            effect: &Effect,
            provider: &Id,
            version: &Id,
            by: &Id,
            at: Instant,
        ) -> Result<Option<String>, LifecycleRefusal> {
            self.judged
                .declare_exploited(effect, provider, version, by, at)
        }
        fn mark_stale(
            &mut self,
            effect: &Effect,
            provider: &Id,
            version: &Id,
            by: &Id,
            at: Instant,
        ) -> Result<usize, LifecycleRefusal> {
            self.judged.mark_stale(effect, provider, version, by, at)
        }
        fn staged(&self, provider: &Id) -> Option<String> {
            self.judged.staged(provider)
        }
        fn mark(&self, provider: &Id, version: &Id) -> Option<Mark> {
            self.judged.mark(provider, version)
        }
        fn is_marked_stale(&self, provider: &Id, version: &Id) -> bool {
            self.judged.is_marked_stale(provider, version)
        }
        fn in_force_after(&self, provider: &Id, version: &Id) -> bool {
            self.judged.in_force_after(provider, version)
        }
        fn in_force(&self, provider: &Id) -> Option<String> {
            self.judged.in_force(provider)
        }
        fn is_accepted(&self, provider: &Id, version: &Id) -> bool {
            self.judged.is_accepted(provider, version)
        }
        fn roll_back(
            &mut self,
            effect: &Effect,
            provider: &Id,
            by: &Id,
            at: Instant,
        ) -> Result<String, LifecycleRefusal> {
            self.judged.roll_back(effect, provider, by, at)
        }
        fn confirm(
            &mut self,
            effect: &Effect,
            provider: &Id,
            by: &Id,
            at: Instant,
        ) -> Result<(), LifecycleRefusal> {
            self.judged.confirm(effect, provider, by, at)
        }
    }
}
