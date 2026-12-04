//! The test and production deployments held apart (`REQ-PRT-1`, `T-030-09`): two standalone deployments side by side,
//! the first with the test deployment's identity (`RUTENT_STANDALONE`), the second with production's
//! (`RUTENT_STANDALONE_OTHER`), each with its own name, keys and key store, and each holding the other apart. Run again
//! on production at `T-030-13`. Fails without both runs up.
//!
//! The statement carried between them is a provider's release assertion, the one signed statement naming its
//! deployment that reaches a core host from outside (the milestone reviewer's ruling of 2026-12-04). No provider is
//! granted yet, so at its own deployment the assertion passes the context's check and is refused for want of a
//! granted provider; once `T-030-16`'s grant and release fixture land, that control is an admitted release, and the row
//! is partial until then.

use rutent_deployment_bdd::Deployment;

/// A release assertion made for `made_at`'s deployment is void at `elsewhere`: refused there as another deployment's
/// statement, recorded under its own reason; brought to `made_at` itself, it is no other deployment's, and is refused
/// past that check, for want of a granted provider.
fn made_at_is_void_elsewhere(made_at: &Deployment, elsewhere: &Deployment, version: &str) {
    let statement = made_at.identity();
    let void = elsewhere.bring_a_release(&statement, version);
    assert_eq!(void["not_done"], "of_another_deployment", "{void}");
    let own = made_at.bring_a_release(&statement, version);
    assert_eq!(own["not_done"], "refused_by_the_platform", "{own}");
}

// verifies: REQ-PRT-1
#[test]
fn statement_made_at_the_test_deployment_is_void_at_the_production_deployment() {
    let (test, production) = (Deployment::from_env(), Deployment::other_from_env());
    test.up();
    production.up();
    made_at_is_void_elsewhere(&test, &production, "9.1.0");
}

// verifies: REQ-PRT-1
#[test]
fn statement_made_at_the_production_deployment_is_void_at_the_test_deployment() {
    let (test, production) = (Deployment::from_env(), Deployment::other_from_env());
    test.up();
    production.up();
    made_at_is_void_elsewhere(&production, &test, "9.2.0");
}

/// Production's core host refuses to start as the test deployment it is held apart from: under its name, or with one
/// of its keys written to production's key store; with its own name and keys back, it starts and answers.
// verifies: REQ-PRT-1
#[test]
fn core_host_refuses_another_deployments_identity_or_keys() {
    let (test, production) = (Deployment::from_env(), Deployment::other_from_env());
    test.up();
    production.up();
    let test_run = test.run().to_string_lossy().into_owned();
    let test_name = test.identity()["name"]
        .as_str()
        .expect("the test deployment's name")
        .to_owned();
    // Each case's own refusal, in its own words: the log is appended to, so each reads only what its start wrote (the
    // row review of #408, L1).
    let said = [
        (
            "name",
            format!("the name {test_name} is the deployment's this one is held apart from"),
        ),
        ("key", format!("is {test_name}'s")),
    ];
    // Down once: each refused start leaves it down, so the next case starts from there (the row review of #412, M1).
    production.controlled("kill", &["core-host"]);
    for (what, words) in said {
        production.controlled("take-identity", &[&test_run, what]);
        let before = production.controlled("log", &["core-host"]).len();
        let refused = production.control("start", &["core-host"]);
        let log = production.controlled("log", &["core-host"]);
        let this_start = log.get(before..).unwrap_or_default();
        assert!(
            !refused.status.success(),
            "production started with the test deployment's {what}"
        );
        assert!(
            this_start.contains("AnotherDeployment") && this_start.contains(&words),
            "refused as another deployment for its {what} ({words}): {this_start}"
        );
        if what == "key" {
            assert!(
                this_start.contains("the key "),
                "the key's refusal names the key: {this_start}"
            );
        }
        assert!(!production.transport_listens());
        production.controlled("own-identity", &[]);
    }
    production.controlled("start", &["core-host"]);
    let permission = production.grant_the_trail();
    assert!(!production.read_the_trail(&permission).is_empty());
}
