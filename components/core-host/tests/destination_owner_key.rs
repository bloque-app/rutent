//! The key of the commitments to a destination's owner, at the core host's start (`REQ-ORD-24`, readiness row A12): the host
//! reads it once from the key store as it starts and runs without it, and says so. No silent start.

mod support;

use rutent_core_host::CoreHost;
use support::{Deployment, KeyStore};

/// The host started over a key store that answers for the key of the commitments to a destination's owner in each way it
/// can: no key, a store that fails, a value that isn't a key, and a key. The line is written for the first three and not
/// for the last, the host runs in each, and no line carries a value.
// verifies: REQ-ORD-24, REQ-OPS-1
#[test]
fn the_host_says_at_start_when_the_key_of_the_owner_commitments_is_not_held_and_not_when_it_is() {
    for (state, expected) in [
        ("absent", Some("is not in the key store")),
        ("unreadable", Some("could not be read from the key store")),
        ("malformed", Some("is in the key store but is not 32 bytes")),
        ("held", None),
    ] {
        let name = format!("owner-key-{state}");
        let deployment = Deployment::new(&name);
        let path = KeyStore::path(&name, "destination-owner-mac");
        match state {
            "unreadable" => {
                deployment.keys.failing.lock().unwrap().insert(path);
            }
            "malformed" => deployment
                .keys
                .set(&name, "destination-owner-mac", "not a key at all"),
            "held" => deployment
                .keys
                .set(&name, "destination-owner-mac", &support::fresh_seed()),
            _ => {}
        }
        let host = CoreHost::start(&deployment.settings()).expect("the host runs without the key");
        let lines = host.start_alerts();
        match expected {
            Some(why) => {
                assert_eq!(lines.len(), 1, "{state}: {lines:?}");
                assert!(
                    lines[0].contains("ALERT") && lines[0].contains(why),
                    "{state}: {}",
                    lines[0]
                );
                assert!(
                    !lines[0].contains("not a key at all"),
                    "no value in the line"
                );
            }
            None => assert!(lines.is_empty(), "{state}: {lines:?}"),
        }
    }
}
