//! The operator-named private destination in the host's settings: none by default, opened only over its own roots
//! file, closed when that file is missing or empty (never falling back to the deployment's egress roots), and refused
//! at start when its settings are malformed.

mod support;

use rutent_core_host::Settings;
use rutent_core_host::platform::private_destination;
use serde_json::{Value, json};
use support::Deployment;

/// A private destination's settings, verified against `roots`.
fn destination(roots: &std::path::Path) -> Value {
    let digest = |byte: &str| json!({ "algorithm": "sha-256", "value": byte.repeat(32) });
    json!({
        "provider": "acme",
        "program": { "sandboxed": digest("01"), "outside": digest("02") },
        "host": "book.private.example",
        "port": 443,
        "ranges": ["10.20.0.0/24"],
        "roots": roots,
    })
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_host_has_no_private_destination_unless_its_settings_name_one() {
    let deployment = Deployment::new("private-none");
    let settings = deployment.settings();
    assert_eq!(settings.platform.private_destination, None);
    assert!(
        private_destination(&settings.platform)
            .expect("no settings, nothing refused")
            .is_none()
    );
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn it_opens_over_its_own_roots_file() {
    let mut deployment = Deployment::new("private-open");
    let roots = deployment.dir.join("private-roots.pem");
    std::fs::copy(deployment.dir.join("ca.pem"), &roots).expect("its roots");
    deployment.settings["platform"]["private_destination"] = destination(&roots);
    let settings = deployment.settings();
    let opened = private_destination(&settings.platform)
        .expect("well formed")
        .expect("opened");
    assert_eq!(opened.destination().host().as_str(), "book.private.example");
    assert_eq!(opened.destination().provider().as_str(), "acme");
}

/// A missing, empty or certificate-less roots file leaves it closed, while the deployment's own egress roots are a
/// usable file: nothing falls back to them, or to any other store.
// verifies: REQ-MDL-7, THR-79
#[test]
fn missing_or_empty_roots_leave_it_closed_and_never_fall_back() {
    let mut deployment = Deployment::new("private-closed");
    let empty = deployment.dir.join("empty.pem");
    std::fs::write(&empty, "").expect("an empty file");
    let comment = deployment.dir.join("comment.pem");
    std::fs::write(&comment, "# no certificate here\n").expect("a file of no certificate");
    for roots in [deployment.dir.join("missing.pem"), empty, comment] {
        deployment.settings["platform"]["private_destination"] = destination(&roots);
        let settings = deployment.settings();
        assert!(
            std::fs::read(&settings.platform.egress_roots).is_ok_and(|r| !r.is_empty()),
            "the deployment's roots are there to fall back to"
        );
        assert!(
            private_destination(&settings.platform)
                .expect("well formed")
                .is_none(),
            "{}",
            roots.display()
        );
    }
}

// verifies: REQ-MDL-7, REQ-OPS-4
#[test]
fn malformed_private_destination_settings_are_refused() {
    let mut deployment = Deployment::new("private-malformed");
    let roots = deployment.dir.join("ca.pem");
    for (field, value) in [
        ("host", json!("*.private.example")),
        ("host", json!("")),
        ("port", json!(0)),
        ("ranges", json!([])),
        ("ranges", json!(["10.20.0.1/33"])),
        ("provider", json!("")),
    ] {
        let mut setting = destination(&roots);
        setting[field] = value.clone();
        deployment.settings["platform"]["private_destination"] = setting;
        let settings = deployment.settings();
        assert!(
            private_destination(&settings.platform).is_err(),
            "{field} {value}"
        );
    }
    // A field the host doesn't read is refused when the settings are read.
    let mut setting = destination(&roots);
    setting["wildcard"] = json!(true);
    deployment.settings["platform"]["private_destination"] = setting;
    let path = deployment.dir.join("settings.json");
    std::fs::write(&path, deployment.settings.to_string()).expect("the settings file");
    assert!(Settings::read(&path).is_err());
}
