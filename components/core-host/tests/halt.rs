//! The live halt of publishing and upgrades on the core host (`T-030-19`): one person halts with a permission of their
//! own and nothing restarts; a halt stops a release's admission and promotion and nothing else; lifting takes two
//! accountable actors, the halter never alone; and the halt is the log's, so a restart keeps it.

mod rig;
mod support;

use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::Deployment;

/// A deployment whose operator has two desks, each with a person who holds the halt and its lift, beside the operator's
/// own login that holds the release changes. The desks act for the operator's party and for no one else, so neither
/// reaches the other.
fn deployment(name: &str) -> (Deployment, CoreHost) {
    let mut deployment = rig::deployment(name);
    {
        let registers = &mut deployment.settings["registers"];
        let actors = registers["actors"].as_array_mut().expect("the actors");
        for desk in ["desk-a", "desk-b"] {
            actors.push(json!({
                "acts": format!("{desk}-login"), "party": desk, "kind": "person", "roles": ["operator"],
            }));
            actors.push(json!({
                "acts": desk, "party": "operator-party", "kind": "component", "roles": ["operator"],
            }));
        }
        let permissions = registers["permissions"]
            .as_array_mut()
            .expect("the permissions");
        for acts in ["desk-a-login", "desk-b-login"] {
            for permission in ["change:halt", "change:lift_halt"] {
                permissions.push(json!({ "acts": acts, "permission": permission }));
            }
        }
        for permission in ["change:promote", "change:roll_back"] {
            permissions.push(json!({ "acts": "operator-login", "permission": permission }));
        }
    }
    deployment.settings["platform"]["staging"] =
        json!({ "staged": { "share_percent": 10, "window_seconds": 0, "minimum_operations": 0 } });
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    rig::joined_and_admitted(&deployment, &mut host);
    (deployment, host)
}

fn halt_call(host: &mut CoreHost, login: &str, call: &str) -> Value {
    rig::call(host, login, call, &json!({ "role": "operator" }))
}

fn done(answer: &Value) -> bool {
    answer["done"].is_object()
}

fn not_done(answer: &Value) -> bool {
    answer["not_done"].is_string()
}

fn of_version(host: &mut CoreHost, call: &str, version: &str) -> Value {
    rig::call(
        host,
        "operator-login",
        call,
        &json!({ "role": "operator", "provider": rig::PROVIDER, "version": version }),
    )
}

// verifies: REQ-OPS-3
#[test]
fn a_halt_with_no_restart_refuses_admission_and_promotion_and_leaves_the_rest_open() {
    let (deployment, mut host) = deployment("halt-live");
    let staged = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(
        done(&staged),
        "before the halt a release is admitted: {staged}"
    );
    let halted = halt_call(&mut host, "desk-a-login", "halt");
    assert!(done(&halted), "{halted}");
    let admitted = rig::admit(&mut host, &deployment, "1.2.0", false);
    assert!(not_done(&admitted), "no release is admitted: {admitted}");
    let promoted = of_version(&mut host, "promote", "1.1.0");
    assert!(not_done(&promoted), "no release is promoted: {promoted}");
    assert_eq!(rig::in_force(&host).as_deref(), Some("1.0.0"));
    // What the incident needs stays: the staged release rolled back.
    let rolled = of_version(&mut host, "roll_back", "1.1.0");
    assert!(done(&rolled), "{rolled}");
    // And the host goes on: a tick runs through.
    let _ = host.tick();
}

// verifies: REQ-OPS-3, REQ-AUZ-4
#[test]
fn the_halter_alone_cannot_lift_and_two_actors_of_different_desks_can() {
    let (deployment, mut host) = deployment("halt-lift");
    assert!(done(&halt_call(&mut host, "desk-a-login", "halt")));
    // The halter proposes the lift and then tries to confirm it: one actor, refused.
    assert!(
        done(&halt_call(&mut host, "desk-a-login", "lift_halt")),
        "proposed"
    );
    let again = halt_call(&mut host, "desk-a-login", "lift_halt");
    assert!(not_done(&again), "the halter alone is refused: {again}");
    let admitted = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(not_done(&admitted), "still halted: {admitted}");
    // Another desk confirms: the halt ends and a release is admitted again.
    let lifted = halt_call(&mut host, "desk-b-login", "lift_halt");
    assert!(done(&lifted), "{lifted}");
    let admitted = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(done(&admitted), "admitted again: {admitted}");
    // Nothing is left to lift.
    let nothing = halt_call(&mut host, "desk-b-login", "lift_halt");
    assert!(not_done(&nothing), "{nothing}");
}

// verifies: REQ-OPS-3, NFR-6
#[test]
fn a_halt_survives_a_restart_and_a_pending_lift_survives_it_too() {
    let (deployment, host) = deployment("halt-restart");
    let mut host = host;
    assert!(done(&halt_call(&mut host, "desk-a-login", "halt")));
    assert!(done(&halt_call(&mut host, "desk-a-login", "lift_halt")));
    drop(host);
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    let admitted = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(
        not_done(&admitted),
        "still halted after the restart: {admitted}"
    );
    // The proposal made before the restart stands: the second actor lifts.
    let lifted = halt_call(&mut host, "desk-b-login", "lift_halt");
    assert!(done(&lifted), "{lifted}");
    let admitted = rig::admit(&mut host, &deployment, "1.1.0", false);
    assert!(done(&admitted), "{admitted}");
}

// verifies: REQ-AUZ-6
#[test]
fn a_halt_and_its_lift_are_permissions_of_their_own() {
    let (_deployment, mut host) = deployment("halt-permissions");
    // The operator's own login holds neither: it halts nothing.
    let refused = halt_call(&mut host, "operator-login", "halt");
    assert!(not_done(&refused), "{refused}");
    assert!(done(&halt_call(&mut host, "desk-a-login", "halt")));
    let refused = halt_call(&mut host, "operator-login", "lift_halt");
    assert!(not_done(&refused), "{refused}");
}

/// The amount the rig's orders move: within the reserve's bands and its opening balance.
const AMOUNT: &str = "100000";

// verifies: REQ-OPS-3, NFR-6
#[test]
fn orders_and_reads_go_on_during_a_halt_and_the_host_says_it_is_halted() {
    let (deployment, mut host) = deployment("halt-orders");
    let before = rig::quote_order(&deployment, &mut host, "order-before", "session-1", AMOUNT);
    let accepted = rig::accept_order(&deployment, &mut host, &before);
    assert_eq!(
        accepted.1["status"]["status"].as_str(),
        Some("accepted"),
        "{accepted:?}"
    );
    assert!(done(&halt_call(&mut host, "desk-a-login", "halt")));
    // An order accepted before the halt is still served, a new one is quoted and accepted during it, and a tick runs.
    let during = rig::quote_order(&deployment, &mut host, "order-during", "session-2", AMOUNT);
    let accepted = rig::accept_order(&deployment, &mut host, &during);
    assert_eq!(
        accepted.1["status"]["status"].as_str(),
        Some("accepted"),
        "{accepted:?}"
    );
    let _ = host.tick();
    // The host's own file says so, and the halt's lift proposal too.
    let timer = rutent_core_host::timer::Timer::new(&deployment.settings().tick);
    let seen = host.metrics_snapshot(&timer, std::time::Instant::now());
    assert!(seen.halted && !seen.lift_proposed);
    assert!(seen.firing().iter().any(|a| a.name == "PublishingHalted"));
    assert!(done(&halt_call(&mut host, "desk-a-login", "lift_halt")));
    let seen = host.metrics_snapshot(&timer, std::time::Instant::now());
    assert!(seen.halted && seen.lift_proposed);
    assert!(seen.firing().iter().any(|a| a.name == "HaltLiftProposed"));
    assert!(done(&halt_call(&mut host, "desk-b-login", "lift_halt")));
    let seen = host.metrics_snapshot(&timer, std::time::Instant::now());
    assert!(!seen.halted && !seen.lift_proposed);
    assert!(seen.firing().iter().all(|a| a.name != "PublishingHalted"));
}
