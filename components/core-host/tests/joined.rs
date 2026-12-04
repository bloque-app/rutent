//! A provider's module joined on the core host (`T-030-16`, part 4a): the simulated reserve granted and advertised over
//! the transport, its release admitted and accepted through the host's own calls, and what that puts in force: its
//! module version in the catalogue, its advertisement in the platform's world, and its releases admitted again at the
//! next start. The release is a fixture loaded by path, and every statement is made and signed in the test (`rig`): no
//! crate of the conformance suites is a dependency of the core host.
//!
//! Where a module version is "in force" here, it is the one the catalogue's snapshot names in each of the reserve's
//! figures: the version Core routes and quotes by.

mod rig;
mod support;

use rutent_core_host::CoreHost;
use rutent_core_orch::rounds::prices::NotRefreshed;
use rutent_core_orch::schedule::Job;
use serde_json::{Value, json};
use support::Deployment;

/// A deployment the reserve can join, and the core host started on it.
fn started(name: &str) -> (Deployment, CoreHost) {
    let deployment = rig::deployment(name);
    let host = CoreHost::start(&deployment.settings()).expect("the host starts");
    (deployment, host)
}

/// The core host started again on the same deployment, as after a restart.
fn restarted(deployment: &Deployment, host: CoreHost) -> CoreHost {
    drop(host);
    CoreHost::start(&deployment.settings()).expect("the host starts again")
}

/// Whether every one of the reserve's tuples is left out of the snapshot for want of an admitted module.
fn no_module(host: &CoreHost) -> bool {
    let seen = rig::in_snapshot(host);
    !seen.is_empty()
        && seen
            .iter()
            .all(|s| s.as_ref().err().map(String::as_str) == Some("NoAdmittedModule"))
}

/// Whether `answer` is a call's `not_done`.
fn not_done(answer: &Value) -> bool {
    answer["not_done"].is_string()
}

/// After the reserve's first release is admitted and then accepted, its module version is the catalogue's: its tuples
/// enter the snapshot under that version, and the next refresh asks them for a price. Admitted but not yet accepted,
/// they stay out, for want of a module in force (before part 4a, they stayed out for good: nothing on the core host
/// named a module version, nor held a private node's account).
// verifies: REQ-MDL-3, REQ-CAT-23, REQ-QTE-1
#[test]
fn accepted_release_puts_its_providers_tuples_in_the_snapshot_the_refresh_asks() {
    let (deployment, mut host) = started("joined-version");
    rig::join(&deployment, &mut host);
    let admitted = rig::admit(&mut host, &deployment, "1.0.0", false);
    assert!(admitted["done"].is_object(), "{admitted}");
    assert!(no_module(&host), "waiting: {:?}", rig::in_snapshot(&host));
    let accepted = rig::accept(&mut host, "1.0.0");
    assert!(accepted["done"].is_string(), "{accepted}");
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.0.0"),
        "{:?}",
        rig::in_snapshot(&host)
    );
    let round = host.tick();
    assert!(round.did(Job::PriceRefresh));
    assert_eq!(
        round.prices.len(),
        1,
        "the deposit tuple, whose dry run takes no session, is asked: {:?}",
        round.prices
    );
    assert_eq!(round.prices[0].tuple.provider.as_str(), rig::PROVIDER);
}

/// The reserve's listed advertisement reaches the platform's world, which takes it, and an operation Core sends its
/// module, the refresh's dry run, reaches the module and comes back answered: the platform resolved the advertisement's
/// statement key and signed with it, and passed the answer on. So it does after a restart, where the advertisement the
/// log accepted is listed again and handed to the world before any release is admitted again. Before part 4a, the world
/// held no advertisement, the proxy retired the provider and nothing came back.
// verifies: REQ-MDL-12, NFR-6
#[test]
fn listed_advertisement_reaches_the_platforms_world_and_an_operation_reaches_the_module() {
    let (deployment, mut host) = started("joined-world");
    rig::joined_and_admitted(&deployment, &mut host);
    assert!(
        host.advertisements_refused().is_empty(),
        "{:?}",
        host.advertisements_refused()
    );
    let answered = |host: &mut CoreHost| {
        let round = host.tick();
        assert!(round.did(Job::PriceRefresh));
        assert!(!round.prices.is_empty(), "nothing asked");
        round
            .prices
            .iter()
            .all(|r| !matches!(r.outcome, Err(NotRefreshed::Silent)))
    };
    assert!(answered(&mut host), "the module answered nothing");
    let mut host = restarted(&deployment, host);
    assert!(host.advertisements_refused().is_empty());
    assert!(
        answered(&mut host),
        "the module answered nothing after a restart"
    );
}

/// Every release the log holds accepted is admitted again at the next start, in the order the log accepted them, and
/// each stands where it stood: the later one in force, and the one before it there to fall back to. A release the log
/// holds admitted that the platform no longer takes would be held; none is.
// verifies: NFR-6, REQ-MDL-20
#[test]
fn restarted_core_host_admits_again_every_accepted_release_in_the_order_accepted() {
    let (deployment, mut host) = started("joined-order-accepted");
    rig::joined_and_admitted(&deployment, &mut host);
    // A release that changes nothing but its version is accepted at once, and in force at once.
    let upgraded = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(upgraded["done"].is_object(), "{upgraded}");
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.1.0"));
    let mut host = restarted(&deployment, host);
    assert!(
        host.releases_held().is_empty(),
        "{:?}",
        host.releases_held()
    );
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.1.0"),
        "{:?}",
        rig::in_snapshot(&host)
    );
    // 1.0.0 stands where it stood, the version before the one in force: revoking 1.1.0 puts it back in force.
    let revoked = rig::change(&mut host, json!({ "revoke": { "version": "1.1.0" } }));
    assert!(revoked["done"].is_string(), "{revoked}");
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
}

/// A release withdrawn while it waited for its acceptance is not admitted again at the next start: it waits for no
/// acceptance there, so none can put it in force, and the release before it stays in force.
// verifies: NFR-6, INV-7
#[test]
fn a_withdrawn_release_is_not_readmitted_after_a_restart() {
    let (deployment, mut host) = started("joined-withdrawn");
    rig::joined_and_admitted(&deployment, &mut host);
    // A widening release needs a fresh acceptance: it waits.
    let widened = rig::admit(&mut host, &deployment, "1.1.0", true);
    assert!(widened["done"].is_object(), "{widened}");
    let withdrawn = rig::change(&mut host, json!({ "withdraw": { "version": "1.1.0" } }));
    assert!(withdrawn["done"].is_string(), "{withdrawn}");
    let mut host = restarted(&deployment, host);
    assert!(
        host.releases_held().is_empty(),
        "{:?}",
        host.releases_held()
    );
    let accepted = rig::accept(&mut host, "1.1.0");
    assert!(
        not_done(&accepted),
        "the withdrawn release waits again: {accepted}"
    );
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
}

/// A release declared exploited is not admitted again at the next start, nor compiled again: the log's declaration
/// holds it as evidence, nothing is held for it, and the release put back in force when it was declared stays in force.
// verifies: NFR-6, THR-85, REQ-MDL-20
#[test]
fn release_declared_exploited_is_not_admitted_again_at_start() {
    let (deployment, mut host) = started("joined-exploited");
    rig::joined_and_admitted(&deployment, &mut host);
    let upgraded = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(upgraded["done"].is_object(), "{upgraded}");
    let declared = rig::change(
        &mut host,
        json!({ "declare_exploited": { "version": "1.1.0" } }),
    );
    assert!(declared["done"].is_string(), "{declared}");
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
    let host = restarted(&deployment, host);
    assert!(
        host.releases_held().is_empty(),
        "admitted again, and held: {:?}",
        host.releases_held()
    );
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.0.0"),
        "{:?}",
        rig::in_snapshot(&host)
    );
}

/// An older accepted release admitted again at start comes back as the platform's record holds it, not in force: the
/// newer one the record holds in force stays in force, and the catalogue names it, never the store's last word.
// verifies: NFR-6, REQ-MDL-4
#[test]
fn older_accepted_version_re_admitted_at_start_is_not_in_force() {
    let (deployment, mut host) = started("joined-older");
    rig::joined_and_admitted(&deployment, &mut host);
    let upgraded = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(upgraded["done"].is_object(), "{upgraded}");
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.1.0"));
    let host = restarted(&deployment, host);
    assert!(
        host.releases_held().is_empty(),
        "{:?}",
        host.releases_held()
    );
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.1.0"),
        "{:?}",
        rig::in_snapshot(&host)
    );
}

/// An admission takes effect only on policy's permitted decision: the operator's staff, listed in the operator's role
/// but holding no `change:admit_release`, is refused, and nothing is kept, admitted or in force; the operator's login,
/// which holds it, admits the same release.
// verifies: REQ-AUZ-6, REQ-MDL-1
#[test]
fn admission_takes_effect_only_on_a_permitted_decision() {
    let (deployment, mut host) = started("joined-permitted");
    rig::join(&deployment, &mut host);
    let refused = rig::call(
        &mut host,
        "staff-login",
        "admit_release",
        &rig::admission(&deployment, "1.0.0", false),
    );
    assert!(
        refused["not_done"]
            .as_str()
            .is_some_and(|w| w.contains("NotPermitted")),
        "{refused}"
    );
    assert!(
        !deployment
            .dir
            .join("host/releases")
            .join(rig::PROVIDER)
            .exists(),
        "nothing kept"
    );
    assert!(not_done(&rig::accept(&mut host, "1.0.0")), "nothing waits");
    assert!(no_module(&host));
    let admitted = rig::admit(&mut host, &deployment, "1.0.0", false);
    assert!(admitted["done"].is_object(), "{admitted}");
    assert!(rig::accept(&mut host, "1.0.0")["done"].is_string());
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
}

/// Admission alone starts no release that needs the operator's acceptance: a first release, admitted, waits, and its
/// provider's tuples stay out of the snapshot, so nothing asks its module, until it is accepted.
// verifies: REQ-MDL-3
#[test]
fn admission_alone_starts_no_release_that_needs_an_acceptance() {
    let (deployment, mut host) = started("joined-waits");
    rig::join(&deployment, &mut host);
    let admitted = rig::admit(&mut host, &deployment, "1.0.0", false);
    assert!(admitted["done"].is_object(), "{admitted}");
    assert!(no_module(&host), "{:?}", rig::in_snapshot(&host));
    let round = host.tick();
    assert!(round.did(Job::PriceRefresh));
    assert!(round.prices.is_empty(), "asked: {:?}", round.prices);
    assert!(rig::accept(&mut host, "1.0.0")["done"].is_string());
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
}

/// A changed release is admitted only through a new permitted admission, under a version of its own: other bytes under
/// a version the store keeps are refused, admitting nothing, and the release in force stays; the same change as a new
/// version is admitted, and, widening, waits for its acceptance.
// verifies: REQ-MDL-3, INV-7
#[test]
fn changed_release_is_admitted_only_through_a_new_permitted_admission() {
    let (deployment, mut host) = started("joined-changed");
    rig::joined_and_admitted(&deployment, &mut host);
    let changed = rig::admit(&mut host, &deployment, "1.0.0", true);
    assert!(
        changed["not_done"]
            .as_str()
            .is_some_and(|w| w.contains("can't be kept")),
        "{changed}"
    );
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
    let renewed = rig::admit(&mut host, &deployment, "1.1.0", true);
    assert!(renewed["done"].is_object(), "{renewed}");
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.0.0"),
        "a widening release waits"
    );
    assert!(rig::accept(&mut host, "1.1.0")["done"].is_string());
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.1.0"));
}

/// A stored release whose bytes changed on the host's volume is held at the next start, never admitted on them: its
/// provider's module isn't in force, and the release needs a new permitted admission.
// verifies: NFR-6, INV-7
#[test]
fn stored_release_whose_bytes_changed_is_held_at_start() {
    let (deployment, mut host) = started("joined-tampered");
    rig::joined_and_admitted(&deployment, &mut host);
    drop(host);
    let stored = deployment
        .dir
        .join("host/releases")
        .join(rig::PROVIDER)
        .join("1.0.0/sandboxed");
    let mut bytes = std::fs::read(&stored).expect("the stored part");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&stored, bytes).expect("changed");
    let host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    assert_eq!(
        host.releases_held()
            .iter()
            .map(|(p, v)| (p.as_str(), v.as_str()))
            .collect::<Vec<_>>(),
        [(rig::PROVIDER, "1.0.0")]
    );
    assert_eq!(rig::in_force(&host), None, "{:?}", rig::in_snapshot(&host));
}
