//! A reserve-owned holding account's register entry reaches the catalogue as its owner's advertisement is listed
//! (`REQ-CAT-23`, F-020 Shape A): the path the register's entry takes at run time, live and after a restart.

mod rig;
mod support;

use rutent_core_host::CoreHost;
use rutent_prov::catalogue::HoldingSource;
use serde_json::json;

const NODE: &str = "sim-reserve-wallet-node";
const ADDRESS: &str = "0x52908400098527886e0f7030069857d2e4169ee7";

/// The reserve's own entry is registered when its advertisement is listed, as the owner's, and again after a restart.
/// Nothing is refused, and no wallet is lent over it: the operator's register stays empty of it.
// verifies: REQ-CAT-23
#[test]
fn a_reserve_owned_entry_is_registered_as_its_owners_advertisement_is_listed_and_after_a_restart() {
    let mut deployment = rig::deployment("reserve-listed");
    deployment.settings["registers"]["reserve_holding_accounts"] = json!([{
        "node": NODE, "reserve": rig::PROVIDER, "address": ADDRESS, "asset": "USDC", "decimals": 6
    }]);
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    assert!(
        host.catalogue().nodes().holding(NODE).is_none(),
        "no owner has joined: nothing is registered"
    );
    rig::join(&deployment, &mut host);
    let owned = |host: &CoreHost| match host.catalogue().nodes().holding(NODE) {
        Some(account) => matches!(
            &account.source,
            HoldingSource::Reserve { owner, .. } if owner == rig::PROVIDER
        ),
        None => false,
    };
    assert!(owned(&host), "registered on its owner's listing");
    assert!(host.reserve_registrations_refused().is_empty());
    drop(host);
    let host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    assert!(owned(&host), "registered again after a restart");
    assert!(host.reserve_registrations_refused().is_empty());
}
