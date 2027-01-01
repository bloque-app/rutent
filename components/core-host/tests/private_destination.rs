//! The operator-named private destination in the host's settings: none by default, opened only over its own roots
//! file, closed when that file is missing or empty (never falling back to the deployment's egress roots), and refused
//! at start when its settings are malformed.

mod support;

use rutent_contracts::provider_role::{Deployment as Named, PublicKey, VERSION};
use rutent_core_host::host::StartRefused;
use rutent_core_host::platform::private_destination;
use rutent_core_host::settings::Kind;
use rutent_core_host::{CoreHost, Settings, platform};
use rutent_prov::module::types::Envelope;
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

/// Starts the host on a fresh deployment whose private destination is a well-formed one changed by `change`: why it
/// refused to start, or nothing where it started.
fn start_refusal(change: impl FnOnce(&mut Value)) -> Option<String> {
    let mut deployment = Deployment::new("private-start");
    let mut setting = destination(&deployment.dir.join("ca.pem"));
    change(&mut setting);
    deployment.settings["platform"]["private_destination"] = setting;
    match CoreHost::start(&deployment.settings()) {
        Ok(_) => None,
        Err(StartRefused::Platform(why)) => Some(why.0),
        Err(e) => panic!("refused for another reason: {e}"),
    }
}

// verifies: REQ-MDL-7, REQ-OPS-4
#[test]
fn malformed_private_destination_settings_refuse_the_host_start() {
    assert_eq!(start_refusal(|_| {}), None, "the control starts");
    for (field, value) in [
        ("host", json!("*.private.example")),
        ("port", json!(0)),
        ("ranges", json!([])),
        ("ranges", json!(["10.20.0.1/33"])),
        ("provider", json!("")),
    ] {
        let why = start_refusal(|setting| setting[field] = value.clone());
        assert!(
            why.as_deref()
                .is_some_and(|w| w.contains("the private destination")),
            "{field} {value}: {why:?}"
        );
    }
}

// verifies: REQ-MDL-7, THR-79, REQ-OPS-4
#[test]
fn a_range_covering_a_cloud_metadata_address_refuses_the_host_start() {
    assert_eq!(
        start_refusal(|setting| setting["ranges"] = json!(["10.20.0.0/24", "fd12:3456::/32"])),
        None,
        "the control starts"
    );
    for ranges in [
        json!(["0.0.0.0/0"]),
        json!(["::/0"]),
        json!(["10.20.0.0/24", "fc00::/7"]),
        json!(["fd00::/8"]),
        json!(["fd00:ec2::23/128"]),
        json!(["fd20:ce::/64"]),
        json!(["fd00:c1::a9fe:a9fe/128"]),
        json!(["169.254.169.254/32"]),
        json!(["169.254.170.0/24"]),
        json!(["100.64.0.0/10"]),
        // It covers the IPv4-mapped and IPv4-compatible forms.
        json!(["::/64"]),
        json!(["2002:a9fe:a9fe::/48"]),
    ] {
        let why = start_refusal(|setting| setting["ranges"] = ranges.clone());
        assert!(
            why.as_deref()
                .is_some_and(|w| w.contains("covers a listed address")),
            "{ranges}: {why:?}"
        );
    }
}

/// A destination whose ranges are `block` alone refuses the host start, as covering a listed address.
fn assert_covering_refused(block: &str) {
    let why = start_refusal(|setting| setting["ranges"] = json!([block]));
    assert!(
        why.as_deref()
            .is_some_and(|w| w.contains("covers a listed address")),
        "{block}: {why:?}"
    );
}

// Neither block covers the IPv4 address, nor any other form of it.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_a_nat64_form_of_a_listed_address_refuses_the_host_start() {
    assert_covering_refused("64:ff9b::a9fe:a9fe/128");
    assert_covering_refused("64:ff9b:1::a9fe:a9fe/128");
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_the_ecs_task_credentials_address_refuses_the_host_start() {
    assert_covering_refused("169.254.170.2/32");
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_the_eks_pod_identity_address_refuses_the_host_start() {
    assert_covering_refused("169.254.170.23/32");
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_the_akamai_metadata_address_refuses_the_host_start() {
    assert_covering_refused("fd00:a9fe:a9fe::1/128");
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_the_scaleway_metadata_address_refuses_the_host_start() {
    assert_covering_refused("fd00:42::42/128");
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_the_azure_platform_address_refuses_the_host_start() {
    assert_covering_refused("168.63.129.16/32");
}

// Each of the first two covers no listed address in any form held, and connect refuses both prefixes whole.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_overlapping_a_nat64_prefix_refuses_the_host_start() {
    for block in [
        "64:ff9b::808:808/128",
        "64:ff9b:1:a9fe:a9:fe00::/128",
        "64:ff9b:1:abcd::/64",
    ] {
        let why = start_refusal(|setting| setting["ranges"] = json!([block]));
        assert!(
            why.as_deref()
                .is_some_and(|w| w.contains("a range overlaps a NAT64 prefix")),
            "{block}: {why:?}"
        );
    }
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_covering_only_the_scaleway_ipv4_metadata_address_refuses_the_host_start() {
    assert_covering_refused("169.254.42.42/32");
}

// An IPv4-mapped address is no block at all, so a range written as one is refused before it is compared.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_range_written_as_an_ipv4_mapped_address_refuses_the_host_start() {
    let why = start_refusal(|setting| setting["ranges"] = json!(["::ffff:169.254.169.254/128"]));
    assert!(
        why.as_deref()
            .is_some_and(|w| w.contains("a range is not a block")),
        "{why:?}"
    );
}

// verifies: REQ-MDL-7, THR-79
#[test]
fn the_production_world_holds_the_private_destination_the_settings_name() {
    let mut deployment = Deployment::new("private-world");
    let envelope = Envelope {
        deployment: Named {
            name: "private-world".to_owned(),
            operator_key: PublicKey::new(deployment.public("operator")).expect("a key"),
        },
        protocol_version: VERSION.to_owned(),
    };
    let world = |settings: &Settings| {
        platform::world(&settings.platform, Kind::Development, &envelope).expect("the world")
    };
    assert!(world(&deployment.settings()).private().is_none());

    let roots = deployment.dir.join("ca.pem");
    deployment.settings["platform"]["private_destination"] = destination(&roots);
    let built = world(&deployment.settings());
    let opened = built.private().expect("installed in the world");
    assert_eq!(opened.destination().host().as_str(), "book.private.example");
    assert_eq!(opened.destination().provider().as_str(), "acme");
}
