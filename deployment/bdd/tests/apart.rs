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
    for what in ["name", "key"] {
        production.controlled("kill", &["core-host"]);
        production.controlled("take-identity", &[&test_run, what]);
        let refused = production.control("start", &["core-host"]);
        // The supervisor's `log` verb (`T-030-06`'s #394, which this row's branch is rebased on).
        let log = production.controlled("log", &["core-host"]);
        assert!(
            !refused.status.success(),
            "production started with the test deployment's {what}"
        );
        assert!(
            log.contains("AnotherDeployment"),
            "refused as another deployment ({what}): {log}"
        );
        assert!(!production.transport_listens());
        production.controlled("own-identity", &[]);
    }
    production.controlled("start", &["core-host"]);
    let permission = production.grant_the_trail();
    assert!(!production.read_the_trail(&permission).is_empty());
}
