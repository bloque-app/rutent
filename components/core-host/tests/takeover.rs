//! The takeover of the providers' state journal over the transport (`T-031-11`, the engineer's rulings of
//! 2026-12-07): Core's own command, `takeover`, decided by policy under the operator's permission of its own, its
//! effect in the log before the journal's term frame, a refusal recorded too.

mod support;

use std::path::PathBuf;

use rutent_contracts::core_internal::{Action, Entry, Outcome, What};
use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::Deployment;

/// The deployment with a state journal (a set of one, standalone), and, if `permitted`, its operator's login holding
/// `takeover`. The journal's file is given back.
fn deployment(name: &str, permitted: bool) -> (Deployment, PathBuf) {
    let mut deployment = Deployment::new(name);
    let journal = std::env::temp_dir().join(format!(
        "rutent-takeover-{}-{name}.journal",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&journal);
    deployment.settings["platform"]["state"] = json!({
        "profile": "standalone",
        "copy": "copy-east",
        "journal": journal.to_string_lossy(),
    });
    if permitted {
        deployment.settings["registers"]["permissions"]
            .as_array_mut()
            .expect("the permissions")
            .push(json!({ "acts": "operator-login", "permission": "takeover" }));
    }
    (deployment, journal)
}

fn call(host: &mut CoreHost, copy: &str) -> Value {
    let body = json!({ "role": "operator", "copy": copy });
    let (status, answer) = host.answer("operator-login", "takeover", body.to_string().as_bytes());
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
    serde_json::from_slice(&answer).expect("JSON")
}

/// What the log holds of takeovers: each decision, effect and result, in order, as `(kind, outcome)`.
fn trail(host: &CoreHost) -> Vec<(&'static str, String)> {
    let log = host.log();
    let entries = log.entries();
    entries
        .iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(v) => match &v.what {
                What::Decide { request, .. }
                    if matches!(request.action, Action::Takeover { .. }) =>
                {
                    Some(("decide", outcome(&v.outcome)))
                }
                What::Effect {
                    action: Action::Takeover { .. },
                    ..
                } => Some(("effect", outcome(&v.outcome))),
                What::Result { effect } => {
                    let of_takeover = entries.iter().any(|(r, f)| {
                        r == effect
                            && matches!(f, Entry::Verified(w) if matches!(
                                &w.what, What::Effect { action: Action::Takeover { .. }, .. }))
                    });
                    of_takeover.then(|| ("result", outcome(&v.outcome)))
                }
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

fn outcome(outcome: &Outcome) -> String {
    serde_json::to_value(outcome).unwrap()["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn frames(journal: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(journal)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Without the permission the takeover is refused and the refused decision is in the log; no effect, and the
/// journal's term is unchanged (no frame appended).
// verifies: REQ-AUZ-1, NFR-6
#[test]
fn a_takeover_without_the_permission_is_refused_and_recorded() {
    let (deployment, journal) = deployment("takeover-refused", false);
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let answer = call(&mut host, "copy-east");
    assert!(answer["not_done"].is_string(), "{answer}");
    assert_eq!(trail(&host), [("decide", "refused".to_owned())]);
    assert!(frames(&journal).is_empty(), "no frame was appended");
    // A refusal for a copy that isn't this host's, or for no journal, would tell a caller without the permission
    // nothing more: the answer is the same.
    let other = call(&mut host, "copy-west");
    assert_eq!(other["not_done"], answer["not_done"]);
    let _ = std::fs::remove_file(&journal);
}

/// With it: the decision and the effect are in the log before the frame, the term is raised by one, the frame names
/// the login, and the result is `done`.
// verifies: REQ-AUZ-1, NFR-6
#[test]
fn a_permitted_takeover_raises_the_term_and_names_the_login() {
    let (deployment, journal) = deployment("takeover-permitted", true);
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let answer = call(&mut host, "copy-east");
    assert_eq!(answer["done"]["term"], 2, "{answer}");
    assert_eq!(
        trail(&host),
        [
            ("decide", "permitted".to_owned()),
            ("effect", "to_take_effect".to_owned()),
            ("result", "done".to_owned()),
        ]
    );
    let written = frames(&journal);
    assert_eq!(written.len(), 1);
    assert!(
        written[0].contains("\"takeover\":\"operator-login\"") && written[0].contains("\"term\":2"),
        "{}",
        written[0]
    );
    let _ = std::fs::remove_file(&journal);
}

/// A permitted caller naming another copy is refused after the decision, and the refusal is recorded: the effect's
/// result is `failed`, and no frame is appended.
// verifies: REQ-AUZ-1, NFR-6
#[test]
fn a_takeover_naming_another_copy_is_recorded_as_failed() {
    let (deployment, journal) = deployment("takeover-wrong-copy", true);
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let answer = call(&mut host, "copy-west");
    assert!(answer["not_done"].is_string(), "{answer}");
    assert_eq!(
        trail(&host),
        [
            ("decide", "permitted".to_owned()),
            ("effect", "to_take_effect".to_owned()),
            ("result", "failed".to_owned()),
        ]
    );
    assert!(frames(&journal).is_empty(), "no frame was appended");
    let _ = std::fs::remove_file(&journal);
}
