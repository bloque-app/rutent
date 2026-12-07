//! A test profile's powers on the provider host (`T-030-02`): the egress name override and the extra CA are given only
//! to a host whose settings say `profile: test`, a production host refuses them at start before it opens anything, a
//! name is exact under either profile, and an unknown profile is no profile.

mod support;

use rutent_core_host::host::StartRefused;
use rutent_core_host::{CoreHost, Settings};
use serde_json::json;
use support::Deployment;

fn refused_with(deployment: &Deployment) -> String {
    match CoreHost::start(&deployment.settings()) {
        Err(StartRefused::Platform(refused)) => refused.0,
        other => panic!("started, or refused otherwise: {:?}", other.err()),
    }
}

// verifies: DEC-28, NFR-6
#[test]
fn production_host_given_a_name_override_or_an_extra_ca_refuses_to_start_before_it_opens_anything()
{
    let mut deployment = Deployment::new("profile-production");
    deployment.settings["platform"]["egress_names"] =
        json!({ "a.chain.example": "127.0.0.1:9001" });
    let why = refused_with(&deployment);
    assert!(
        why.contains("egress_names") && why.contains("a.chain.example -> 127.0.0.1:9001"),
        "{why}"
    );
    deployment.settings["platform"]["egress_names"] = json!({});
    deployment.settings["platform"]["extra_ca"] = json!(deployment.dir.join("ca.pem"));
    let why = refused_with(&deployment);
    assert!(why.contains("extra_ca"), "{why}");
    assert!(
        !deployment.dir.join("host/log.jsonl").exists(),
        "nothing was opened"
    );
}

// verifies: DEC-28, NFR-6
#[test]
fn test_profile_admits_them_and_names_each_in_its_sim_line() {
    let mut deployment = Deployment::new("profile-test");
    deployment.settings["platform"]["profile"] = json!("test");
    deployment.settings["platform"]["egress_names"] =
        json!({ "a.chain.example": "127.0.0.1:9001" });
    deployment.settings["platform"]["extra_ca"] = json!(deployment.dir.join("ca.pem"));
    let settings = deployment.settings();
    CoreHost::start(&settings).expect("a test profile starts with them");
    let line = settings
        .platform
        .profile
        .sim_line("rutent-core-host", &settings.platform.powers())
        .expect("a line");
    assert!(
        line.contains("SIM")
            && line.contains("egress_names a.chain.example -> 127.0.0.1:9001")
            && line.contains("extra_ca"),
        "{line}"
    );
}

// verifies: DEC-28, NFR-6
#[test]
fn a_name_is_exact_under_a_test_profile_too() {
    for bad in ["*", "*.chain.example", ".chain.example", ""] {
        let mut deployment = Deployment::new("profile-names");
        deployment.settings["platform"]["profile"] = json!("test");
        deployment.settings["platform"]["egress_names"] = json!({ bad: "127.0.0.1:9001" });
        let why = refused_with(&deployment);
        assert!(why.contains("the name"), "{bad:?}: {why}");
    }
}

// verifies: DEC-28
#[test]
fn an_unknown_profile_is_refused_at_read_and_never_falls_back_to_test() {
    let mut deployment = Deployment::new("profile-unknown");
    deployment.settings["platform"]["profile"] = json!("staging");
    let path = deployment.dir.join("settings.json");
    std::fs::write(&path, deployment.settings.to_string()).expect("the settings file");
    assert!(Settings::read(&path).is_err());
}

// verifies: DEC-28
#[test]
fn the_extra_ca_is_read_after_the_roots_and_an_unreadable_one_refuses_the_start() {
    let mut deployment = Deployment::new("profile-extra-ca");
    deployment.settings["platform"]["profile"] = json!("test");
    let extra = deployment.dir.join("extra-ca.pem");
    std::fs::write(&extra, "-----EXTRA-----\n").expect("the extra CA");
    deployment.settings["platform"]["extra_ca"] = json!(extra);
    let roots = std::fs::read(deployment.dir.join("ca.pem")).expect("the roots");
    let settings = deployment.settings();
    let trusted = rutent_core_host::platform::egress_roots(&settings.platform).expect("both read");
    assert!(trusted.starts_with(&roots), "the roots come first");
    assert!(
        String::from_utf8_lossy(&trusted).ends_with("-----EXTRA-----\n"),
        "the extra CA after them"
    );
    deployment.settings["platform"]["extra_ca"] = json!(deployment.dir.join("missing.pem"));
    let why = refused_with(&deployment);
    assert!(why.contains("missing.pem"), "{why}");
}
