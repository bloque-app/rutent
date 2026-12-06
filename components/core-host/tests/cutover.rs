//! The operator's read of the protocol versions providers advertise, for the cutover runner (`REQ-PRT-4`, `T-030-08`):
//! policy decides and records it, and the catalogue answers it with the older versions in force the operator's
//! setting put there.

mod support;

use rutent_contracts::core_internal::{Entry, Outcome, Reads, What};
use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::Deployment;

/// A call over the transport's entry point by the operator's login, answered as JSON.
fn call(host: &mut CoreHost, call: &str, body: &Value) -> Value {
    let (status, answer) = host.answer("operator-login", call, body.to_string().as_bytes());
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
    serde_json::from_slice(&answer).expect("JSON")
}

/// Each read of the advertised versions the log holds, with its outcome.
fn reads(host: &CoreHost) -> Vec<Outcome> {
    host.log()
        .entries()
        .iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(v) => match &v.what {
                What::CheckRead { check } if check.reads == (Reads::AdvertisedVersions {}) => {
                    Some(v.outcome)
                }
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// The operator's read of the advertised versions rests on its login's permission, and is recorded either way: refused
/// without it, before anything of the catalogue is answered. With it, the read answers the older versions in force,
/// as the operator's cutover setting put them in the catalogue, and the providers whose advertisement the catalogue
/// accepted, none on this deployment.
// verifies: REQ-PRT-4
#[test]
fn operators_read_of_the_advertised_versions_rests_on_its_permission_and_names_the_cutovers() {
    let mut deployment = Deployment::new("cutover-read");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let read = json!({ "role": "operator" });
    let refused = call(&mut host, "read_advertised_versions", &read);
    assert_eq!(refused["not_done"], "not_permitted", "{refused}");
    assert!(refused.get("done").is_none());
    assert_eq!(reads(&host).len(), 1, "the refusal is recorded");
    drop(host);

    let permissions = deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the permissions");
    permissions.push(json!({ "acts": "operator-login", "permission": "read_advertised_versions" }));
    permissions.push(json!({ "acts": "operator-login", "permission": "setting:cutover" }));
    let mut host = CoreHost::start(&deployment.settings()).expect("the second start");
    let set = call(
        &mut host,
        "set_setting",
        &json!({
            "role": "operator",
            "setting": { "setting": "cutover", "version": "4.0.0", "cutover": "2099-01-01T00:00:00Z" },
        }),
    );
    assert!(set["done"].is_object(), "{set}");
    let answered = call(&mut host, "read_advertised_versions", &read);
    let done = &answered["done"];
    assert_eq!(
        done["older_versions"],
        json!([{ "version": "4.0.0", "cutover": "2099-01-01T00:00:00Z" }]),
        "{answered}"
    );
    assert_eq!(done["providers"], json!([]), "{answered}");
    assert!(done["read"].is_object(), "the read's receipt: {answered}");
    assert!(matches!(
        reads(&host).as_slice(),
        [Outcome::Refused { .. }, Outcome::Permitted {}]
    ));
}

/// The runner's daily report is watched (`T-030-08`, the milestone reviewer's Q5 ruling): while an older version is in
/// force, a day and an hour without a report raises a signal, once, kept until the next report clears it; past the
/// date, the one report owed after it is watched for too, and none after that.
// verifies: REQ-PRT-4
#[test]
fn missed_daily_cutover_report_raises_a_signal_until_the_next_report() {
    use rutent_core_host::cutover::{MISSED_AFTER, ReportWatch};
    const HOUR: i128 = 3_600 * 1_000_000_000;
    let t0: i128 = 4_102_444_800 * 1_000_000_000; // 2100-01-01T00:00:00Z
    let older = vec![("4.0.0".to_owned(), "2100-01-11T00:00:00Z".to_owned())];
    let date = t0 + 240 * HOUR;
    let mut watch = ReportWatch::opened(&[]);
    // The cutover seen first now: the wait begins now.
    assert!(watch.check(&older, t0).is_empty());
    assert!(watch.check(&older, t0 + 24 * HOUR).is_empty());
    watch.read(t0 + 24 * HOUR);
    assert!(watch.check(&older, t0 + 48 * HOUR).is_empty());
    // A day and an hour after the last report: raised once, and held.
    let late = t0 + 24 * HOUR + MISSED_AFTER + 1;
    let raised = watch.check(&older, late);
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert_eq!(raised[0].since, t0 + 24 * HOUR);
    assert!(watch.check(&older, late + HOUR).is_empty(), "raised once");
    assert_eq!(watch.missed().len(), 1);
    // The next report clears it.
    watch.read(late + 2 * HOUR);
    assert!(watch.missed().is_empty());
    assert!(watch.check(&older, late + 3 * HOUR).is_empty());
    // The last report before the date: the one owed after it is still watched for.
    watch.read(date - HOUR);
    assert_eq!(watch.check(&older, date - HOUR + MISSED_AFTER + 1).len(), 1);
    // Reported once after the date: nothing is owed any more.
    watch.read(date + 2 * HOUR);
    assert!(watch.check(&older, date + 30 * 24 * HOUR).is_empty());
    assert!(watch.missed().is_empty());
}
