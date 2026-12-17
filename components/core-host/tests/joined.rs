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
/// enter the snapshot under that version. Admitted but not yet accepted, they stay out, for want of a module in force
/// (before part 4a, they stayed out for good: nothing on the core host named a module version, nor held a private
/// node's account). In, the refresh asks none of them: the withdrawal needs the holder's session and the deposit an
/// order's inputs, so each is priced at an order's quote alone
/// (`private_rail_order_is_quoted_and_accepted_through_intake_on_the_core_host`).
// verifies: REQ-MDL-3, REQ-CAT-23, REQ-QTE-1
#[test]
fn accepted_release_puts_its_providers_tuples_in_the_snapshot() {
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
    assert_eq!(rig::in_snapshot(&host).len(), 2, "both tuples are in");
    let round = host.tick();
    assert!(round.did(Job::PriceRefresh));
    assert!(
        round.prices.is_empty(),
        "the refresh asks none of the reserve's tuples: {:?}",
        round.prices
    );
}

/// The reserve's listed advertisement reaches the platform's world, which takes it, and an operation Core sends its
/// module, the dry runs an order's quote asks, reaches the module and comes back answered: the platform resolved the
/// advertisement's statement key and signed with it, and passed the answer on, and the order is quoted from it. So it
/// does after a restart, where the advertisement the log accepted is listed again and handed to the world before any
/// release is admitted again. Before part 4a, the world held no advertisement, the proxy retired the provider and
/// nothing came back.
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
    let answered = |host: &mut CoreHost, key: &str, session: &str| {
        let before = rig::results_of(host, rig::PROVIDER).len();
        let quoted = rig::quote_order(&deployment, host, key, session, AMOUNT);
        assert_eq!(quoted.opened.0, 200, "{:?}", quoted.opened);
        assert!(
            rig::results_of(host, rig::PROVIDER).len() > before,
            "the module answered nothing: {:?}",
            quoted.quoted
        );
        quoted.digest().is_some()
    };
    assert!(
        answered(&mut host, "client-order-1", "session-1"),
        "not quoted"
    );
    let mut host = restarted(&deployment, host);
    assert!(host.advertisements_refused().is_empty());
    assert!(
        answered(&mut host, "client-order-2", "session-2"),
        "not quoted after a restart"
    );
}

/// The amount the rig's orders move, in COP units: within the reserve's bands and its opening balance.
const AMOUNT: &str = "100000";

/// An order on the reserve's private rail, from its bank's network back to it through its ledger, is quoted and
/// accepted through intake's calls on the transport, on the core host's own log. No price stands for either tuple (the
/// refresh asks neither): Core prices the withdrawal from the reserve's signed dry run in the order's own session, and
/// the deposit from its dry run with the order's own inputs, both asked before the shortlist, and asks each again after
/// it. The log admits every entry as it is appended, and the core host reopens on it and tells the order accepted.
// verifies: REQ-OPS-4, REQ-QTE-1
#[test]
fn private_rail_order_is_quoted_and_accepted_through_intake_on_the_core_host() {
    let (deployment, mut host) = started("joined-order");
    rig::joined_and_admitted(&deployment, &mut host);
    let round = host.tick();
    assert!(
        round.prices.is_empty(),
        "no standing price: {:?}",
        round.prices
    );
    let quoted = rig::quote_order(
        &deployment,
        &mut host,
        "client-order-1",
        "session-1",
        AMOUNT,
    );
    assert_eq!(
        (quoted.session.0, quoted.session.1["answer"].as_str()),
        (200, Some("opened")),
        "{:?}",
        quoted.session
    );
    assert_eq!(
        (quoted.opened.0, quoted.opened.1["told"].as_str()),
        (200, Some("exists")),
        "{:?}",
        quoted.opened
    );
    assert_eq!(quoted.quoted.0, 200, "{:?}", quoted.quoted);
    let digest = quoted
        .digest()
        .unwrap_or_else(|| panic!("not quoted: {}", quoted.quoted.1));
    assert!(digest.is_object(), "{digest}");
    let quote = &quoted.quoted.1["status"]["quote"];
    assert_eq!(quote["order"], quoted.order(), "{quote}");
    // Each of the two dry runs asked twice, to price and to confirm, under a transaction of its own, each answered and
    // signed by the reserve's module and appended about the order.
    let answers = rig::results_of(&host, rig::PROVIDER);
    assert_eq!(
        answers.len(),
        4,
        "the withdrawal and the deposit, priced then confirmed: {answers:?}"
    );
    assert!(
        answers.iter().all(|a| a["about"]["order"] == quoted.order()
            && a["attribution"]["signature"] == "verified"),
        "{answers:?}"
    );
    let mut transactions: Vec<&str> = answers
        .iter()
        .filter_map(|a| a["about"]["transaction"].as_str())
        .collect();
    transactions.sort_unstable();
    transactions.dedup();
    assert_eq!(transactions.len(), 4, "each under its own transaction");
    let accepted = rig::accept_order(&deployment, &mut host, &quoted);
    assert_eq!(accepted.0, 200, "{:?}", accepted);
    assert_eq!(
        (
            accepted.1["told"].as_str(),
            accepted.1["status"]["status"].as_str()
        ),
        (Some("exists"), Some("accepted")),
        "{}",
        accepted.1
    );
    assert!(
        accepted.1["status"]["acceptance"].is_string(),
        "{}",
        accepted.1
    );
    let order = quoted.order().to_owned();
    let mut host = restarted(&deployment, host);
    let told = {
        let settings = deployment.settings();
        let (root, customer) = (
            deployment.root(),
            deployment.caller(rig::CUSTOMER, support::Under::Accepted),
        );
        support::serve_calls(&mut host, &settings, move |at| {
            support::https(
                at,
                &root,
                &customer,
                "told",
                &json!({ "key": "client-order-1" }),
            )
        })
        .expect("answered")
    };
    assert_eq!(told.1["order"], order.as_str(), "{}", told.1);
    assert_eq!(told.1["status"]["status"], "accepted", "{}", told.1);
}

/// The router never quotes a route the guard can't close, and the guard never passes it (`REQ-ORD-33`): the shape that was
/// the simulated reserve's own, a private rail (the bank side) reached by a deposit from a private ledger that is no public
/// node, is left out of the snapshot before any ranking (`NotClosable`) and so never quoted; the one rule both ask
/// ([`Catalogue::deposit_could_close`], which the guard's `closing::closes` calls) says no for it, and yes once the ledger is
/// the operator's public wallet node, which is the reserve's shape now.
// verifies: REQ-ORD-33, REQ-ORD-18
#[test]
fn a_deposit_into_a_private_rail_from_a_node_that_is_not_public_is_neither_quoted_nor_passed() {
    use rutent_prov::catalogue::Endpoint;
    let deposit = (
        Endpoint::Inner(rig::LEDGER.to_owned()),
        Endpoint::Outer(rig::BANK.to_owned()),
    );
    let snapshot = |host: &CoreHost| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a time")
            .as_secs();
        host.catalogue()
            .snapshot("closable-check", rutent_prov::catalogue::Instant(now))
            .expect("a snapshot")
    };
    // The private ledger: the router's half, and the guard's.
    let deployment = rig::deployment_with_private_ledger("joined-unclosable");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    rig::joined_and_admitted_with_private_ledger(&deployment, &mut host);
    assert!(
        snapshot(&host).left_out.iter().any(|left| matches!(
            &left.reason,
            rutent_prov::catalogue::LeftOutReason::NotClosable { from, into }
                if from == rig::LEDGER && into == rig::BANK
        )),
        "the unclosable deposit is left out of the snapshot"
    );
    assert!(
        !host.catalogue().deposit_could_close(&deposit.0, &deposit.1),
        "the rule the guard asks says no"
    );
    let quoted = rig::quote_order(
        &deployment,
        &mut host,
        "client-order-3",
        "session-3",
        AMOUNT,
    );
    assert!(
        quoted.digest().is_none(),
        "an unclosable route is no route, never a quote: {}",
        quoted.quoted.1
    );
    assert_eq!(
        quoted.quoted.1["status"]["class"], "no_route_right_now",
        "{}",
        quoted.quoted.1
    );
    // The reserve's shape now: the ledger the operator's public wallet node, and the same deposit closes.
    let (deployment, mut host) = started("joined-closable");
    rig::joined_and_admitted(&deployment, &mut host);
    assert!(
        host.catalogue().deposit_could_close(&deposit.0, &deposit.1),
        "from a public node, into the private rail, it can close"
    );
    assert!(
        snapshot(&host).left_out.iter().all(|left| !matches!(
            left.reason,
            rutent_prov::catalogue::LeftOutReason::NotClosable { .. }
        )),
        "nothing is left out as unclosable"
    );
}

/// The private rail's order, accepted, is not refused by the route guard, on any tick, before a restart or after it: its
/// closing deposit leaves the operator's public wallet node into the private rail, which can close (`REQ-ORD-33`). This is the
/// known defect ROUTER-QUOTES-UNCLOSABLE fixed: the same order, on a private ledger the deposit leaves, was quoted and then
/// refused tick after tick as `no_public_record` at place 1 (and told it can't proceed), and is now never quoted
/// ([`a_deposit_into_a_private_rail_from_a_node_that_is_not_public_is_neither_quoted_nor_passed`]).
// verifies: REQ-ORD-33, REQ-ORD-18
#[test]
fn private_rail_order_on_a_closable_route_is_not_refused_by_the_guard_before_or_after_a_restart() {
    let (deployment, mut host) = started("joined-order-refused");
    rig::joined_and_admitted(&deployment, &mut host);
    let quoted = rig::quote_order(
        &deployment,
        &mut host,
        "client-order-2",
        "session-2",
        AMOUNT,
    );
    assert!(quoted.digest().is_some(), "quoted: {}", quoted.quoted.1);
    let accepted = rig::accept_order(&deployment, &mut host, &quoted);
    assert_eq!(accepted.1["status"]["status"], "accepted", "{}", accepted.1);
    // Each tick: the guard's refusals, and whether the order's part moved (a segment accounted), which a guard pass is.
    let ticks = |host: &mut CoreHost| -> (Vec<String>, bool) {
        let mut refused = Vec::new();
        let mut moved = false;
        for _ in 0..2 {
            let round = host.tick();
            refused.extend(
                rutent_core_host::timer::refusals(&round)
                    .iter()
                    .map(|r| format!("{} {:?}", r.reason, r.place)),
            );
            moved |= round
                .runs
                .parts
                .iter()
                .any(|part| format!("{:?}", part.ran).contains("Accounted"));
        }
        (refused, moved)
    };
    let (refused, moved) = ticks(&mut host);
    assert!(refused.is_empty(), "no refusal on any tick: {refused:?}");
    assert!(moved, "the guard passed and the part's segment moved");
    let mut host = restarted(&deployment, host);
    let (refused, moved) = ticks(&mut host);
    assert!(refused.is_empty(), "and none after a restart: {refused:?}");
    assert!(moved, "and the part is run again after it");
    let told = {
        let settings = deployment.settings();
        let (root, customer) = (
            deployment.root(),
            deployment.caller(rig::CUSTOMER, support::Under::Accepted),
        );
        support::serve_calls(&mut host, &settings, move |at| {
            support::https(
                at,
                &root,
                &customer,
                "told",
                &json!({ "key": "client-order-2" }),
            )
        })
        .expect("answered")
    };
    assert_eq!(
        told.1["status"]["status"].as_str(),
        Some("accepted"),
        "told accepted, as it is: {}",
        told.1
    );
}

/// The reserve's ledger is the operator's public wallet node, so what the withdrawal lands there goes through the operator's
/// wallet module: published by the operator, admitted on its own release and accepted, running on the platform
/// (`REQ-CAT-23`, `T-016-04`). Without it `Holdings::register` and a landing are refused, and the order could never go past
/// the withdrawal.
// verifies: REQ-CAT-23
#[test]
fn the_operators_wallet_for_the_ledger_is_published_admitted_and_running_once_the_reserve_has_joined()
 {
    let (deployment, mut host) = started("joined-wallet");
    rig::joined_and_admitted(&deployment, &mut host);
    assert!(
        host.catalogue()
            .publishers()
            .operator_modules()
            .contains(&rig::OPERATOR_WALLET),
        "the operator publishes the wallet"
    );
    assert_eq!(
        host.module_runs(rig::OPERATOR_WALLET).as_deref(),
        Some("1.0.0"),
        "the wallet runs"
    );
    let host = restarted(&deployment, host);
    assert_eq!(
        host.module_runs(rig::OPERATOR_WALLET).as_deref(),
        Some("1.0.0"),
        "and runs again after a restart"
    );
}

/// The exchange joins beside the reserve, its release admitted and accepted as the reserve's is. Its conversion needs
/// neither a session nor an input, so the core host's own refresh asks it, under a transaction of its own and about no
/// order; the module's signed answer is appended about that transaction alone, admitted by the core host's real log
/// (an order-free answer to its own transaction's order-free question), and prices the tuple. The reserve's tuples are
/// not asked. The core host reopens on the log that holds the answer.
// verifies: REQ-QTE-1
#[test]
fn refresh_prices_a_tuple_from_an_admitted_release_on_the_core_hosts_log() {
    let (deployment, mut host) = started("joined-refresh");
    rig::joined_and_admitted(&deployment, &mut host);
    rig::EXCHANGE_JOINER.joined_and_admitted(&deployment, &mut host);
    let round = host.tick();
    assert!(round.did(Job::PriceRefresh));
    assert_eq!(
        round
            .prices
            .iter()
            .map(|r| r.tuple.provider.as_str())
            .collect::<Vec<_>>(),
        [rig::EXCHANGE],
        "the exchange's conversion alone is asked: {:?}",
        round.prices
    );
    let receipt = round.prices[0]
        .outcome
        .clone()
        .unwrap_or_else(|why| panic!("not priced: {why:?}"));
    let answer = {
        let log = host.log();
        let (_, entry) = log
            .entries()
            .iter()
            .find(|(r, _)| *r == receipt)
            .expect("the answer is in the log");
        serde_json::to_value(entry).expect("JSON")
    };
    assert_eq!(answer["kind"], "stated", "{answer}");
    assert_eq!(answer["attribution"]["signature"], "verified", "{answer}");
    assert_eq!(
        answer["attribution"]["who"]["acts"],
        rig::EXCHANGE,
        "{answer}"
    );
    assert!(answer["about"]["transaction"].is_string(), "{answer}");
    assert!(
        answer["about"]["order"].is_null(),
        "about no order: {answer}"
    );
    let host = restarted(&deployment, host);
    assert!(
        host.log().entries().iter().any(|(r, _)| *r == receipt),
        "the reopened log holds the answer"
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
    // And the operator is told at start, by name (`T-033-01`'s restart runbook says where to read it).
    assert_eq!(host.release_hold_notes().len(), 1);
    assert!(
        host.release_hold_notes()[0].starts_with(&format!(
            "the core host holds {}'s release 1.0.0 until the operator admits it again: its stored bytes are missing",
            rig::PROVIDER
        )),
        "{:?}",
        host.release_hold_notes()
    );
    assert_eq!(rig::in_force(&host), None, "{:?}", rig::in_snapshot(&host));
}

/// A deployment whose upgrades are staged, the staged release promotable at once (no window, no minimum of answers),
/// and the core host started on it with the reserve joined and its first release admitted.
fn staged(name: &str) -> (Deployment, CoreHost) {
    let mut deployment = rig::deployment(name);
    deployment.settings["platform"]["staging"] =
        json!({ "staged": { "share_percent": 10, "window_seconds": 0, "minimum_operations": 0 } });
    for permission in ["change:promote", "change:roll_back"] {
        deployment.settings["registers"]["permissions"]
            .as_array_mut()
            .expect("the permissions")
            .push(json!({ "acts": "operator-login", "permission": permission }));
    }
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    rig::joined_and_admitted(&deployment, &mut host);
    (deployment, host)
}

/// The operator's call of `version` of the reserve's release, by `call` (`promote` or `roll_back`).
fn of_version(host: &mut CoreHost, call: &str, version: &str) -> Value {
    rig::call(
        host,
        "operator-login",
        call,
        &json!({ "role": "operator", "provider": rig::PROVIDER, "version": version }),
    )
}

/// A release staged beside the one in force, then promoted, stays in force across a restart: the log holds a done
/// promotion, which the catalogue's rebuild once refused (the review of #454, M1: the core host could not start), and
/// the platform's record, admitted again at start, names the promoted version in the catalogue.
// verifies: NFR-6, REQ-MDL-19
#[test]
fn promoted_release_stays_in_force_across_a_restart() {
    let (deployment, mut host) = staged("joined-promoted");
    let staged = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(staged["done"].is_object(), "{staged}");
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.0.0"),
        "staged beside it"
    );
    let promoted = of_version(&mut host, "promote", "1.1.0");
    assert!(promoted["done"].is_object(), "{promoted}");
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

/// A staged release rolled back leaves the one in force where it was across a restart, as a promotion does.
// verifies: NFR-6, REQ-MDL-19
#[test]
fn rolled_back_release_leaves_the_one_in_force_across_a_restart() {
    let (deployment, mut host) = staged("joined-rolled-back");
    let staged = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(staged["done"].is_object(), "{staged}");
    let rolled = of_version(&mut host, "roll_back", "1.1.0");
    assert!(rolled["done"].is_object(), "{rolled}");
    let host = restarted(&deployment, host);
    assert!(
        host.releases_held().is_empty(),
        "{:?}",
        host.releases_held()
    );
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.0.0"),
        "{:?}",
        rig::in_snapshot(&host)
    );
}

/// An incident's halt of publishing and upgrades (`REQ-OPS-3`, `T-033-01`'s halt runbook): the settings with the
/// operator's `change:admit_release`, `change:accept_module` and `change:promote` taken out of the register, and the
/// core host started again on them. What was in force stays in force across the restart (re-admission asks no
/// permission), a new release is refused at its admission, the staged one can't be promoted, and the operator's
/// withdrawal and revocation, which the incident needs, still work.
// verifies: REQ-OPS-3
#[test]
fn halted_deployment_admits_and_promotes_nothing_and_keeps_what_is_in_force() {
    let (mut deployment, mut host) = staged("joined-halted");
    let staged = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(staged["done"].is_object(), "{staged}");
    drop(host);
    let halted = [
        "change:admit_release",
        "change:accept_module",
        "change:promote",
    ];
    deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the permissions")
        .retain(|held| !halted.contains(&held["permission"].as_str().unwrap_or_default()));
    let mut host = CoreHost::start(&deployment.settings()).expect("the halted host starts");
    assert_eq!(
        rig::in_force(&host).as_deref(),
        Some("1.0.0"),
        "{:?}",
        rig::in_snapshot(&host)
    );
    let admitted = rig::admit(&mut host, &deployment, "1.2.0", false);
    assert!(not_done(&admitted), "no release is admitted: {admitted}");
    let promoted = of_version(&mut host, "promote", "1.1.0");
    assert!(not_done(&promoted), "no release is promoted: {promoted}");
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
    // What the incident needs stays: the staged release rolled back.
    let rolled = of_version(&mut host, "roll_back", "1.1.0");
    assert!(rolled["done"].is_object(), "{rolled}");
}
