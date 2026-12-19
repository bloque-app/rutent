//! The prices the core host quotes from (`T-030-16`, part 3): the `price_refresh` job's cadence is never shorter than a
//! price's validity window (`prices.validity_seconds`), so each tuple appends at most one answer a window and the log
//! can't grow without bound (the engineer's ruling of 2026-12-03). The host refuses a shorter cadence as a live setting
//! and at start.
//!
//! What a refresh prices, and from which answers, is Core's (`rutent_core_orch::rounds::prices`, its own tests). The
//! core host's run of it against a provider's admitted module lands with the end-to-end order (part 4), which brings the
//! stand-in release.

mod support;

use rutent_core_host::{CoreHost, StartRefused};
use serde_json::{Value, json};
use support::Deployment;

/// The operator's `cadence` setting for `job`, as the operator's login sends it.
fn cadence(job: &str, seconds: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "role": "operator",
        "setting": { "setting": "cadence", "job": job, "seconds": seconds },
    }))
    .expect("JSON")
}

fn answered(host: &mut CoreHost, body: &[u8]) -> Value {
    let (status, body) = host.answer("operator-login", "set_setting", body);
    assert_eq!(status, 200);
    serde_json::from_slice(&body).expect("a JSON answer")
}

/// `deployment`'s settings with a price's validity window of `seconds`, read from a file of their own.
fn with_window(deployment: &Deployment, seconds: u64) -> rutent_core_host::Settings {
    let mut settings = deployment.settings.clone();
    settings["prices"] = json!({ "validity_seconds": seconds });
    let path = deployment.dir.join(format!("window-{seconds}.json"));
    std::fs::write(&path, settings.to_string()).expect("the settings file");
    rutent_core_host::Settings::read(&path).expect("the settings read")
}

/// A live `price_refresh` cadence shorter than the window is refused, one as long is taken, and the host starts again
/// on the log that holds it; at start, a cadence the log or the default holds that is shorter than the window refuses
/// the start.
// verifies: REQ-AUD-1
#[test]
fn price_refresh_cadence_shorter_than_an_answers_validity_is_refused() {
    let mut deployment = Deployment::new("price-cadence");
    deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the register's permissions")
        .push(json!({ "acts": "operator-login", "permission": "setting:cadence" }));
    let settings = with_window(&deployment, 600);
    {
        let mut host = CoreHost::start(&settings).expect("the host starts");
        let refused = answered(&mut host, &cadence("price_refresh", 599));
        let why = refused["not_done"].as_str().expect("refused");
        assert!(
            why.contains("NotTaken") && why.contains("shorter than a price's validity window"),
            "{why}"
        );
        assert!(answered(&mut host, &cadence("price_refresh", 600))["done"].is_object());
    }
    CoreHost::start(&settings).expect("the host starts again on the cadence it took");
    // A window longer than the cadence the log holds refuses the start.
    match CoreHost::start(&with_window(&deployment, 601)) {
        Err(StartRefused::PriceRefresh {
            cadence_seconds: 600,
            validity_seconds: 601,
        }) => {}
        other => panic!("{:?}", other.map(|_| ())),
    }
    // As does one longer than the job's default hour, where the log holds no cadence for it.
    let fresh = Deployment::new("price-cadence-default");
    match CoreHost::start(&with_window(&fresh, 3_601)) {
        Err(StartRefused::PriceRefresh {
            cadence_seconds: 3_600,
            validity_seconds: 3_601,
        }) => {}
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert!(
        CoreHost::start(&with_window(&fresh, 3_600)).is_ok(),
        "a window as long as the default cadence starts"
    );
}
