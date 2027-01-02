//! The register of public nodes' holding accounts that a reserve owns (`REQ-CAT-23`, F-020 Shape A, section 8.1a): a
//! list of its own in the deployment's reviewed settings, which no reader of the operator's `holding_accounts` ever sees.

mod support;

use rutent_core_host::host::StartRefused;
use rutent_core_host::policy::Registers;
use rutent_core_host::{CoreHost, Settings};
use serde_json::json;
use support::Deployment;

const ADDRESS: &str = "0x52908400098527886e0f7030069857d2e4169ee7";
const OTHER: &str = "0x00000000000000000000000000000000000000aa";

fn reserve_entry(node: &str, address: &str) -> serde_json::Value {
    json!({ "node": node, "reserve": "polygon-wallet-reserve", "address": address, "asset": "USDC", "decimals": 6 })
}

fn operator_entry(node: &str, address: &str) -> serde_json::Value {
    json!({ "node": node, "provider": "operator-wallet", "address": address, "asset": "USDC", "decimals": 6 })
}

fn registers(deployment: &Deployment) -> Result<Registers, String> {
    let settings: Settings = deployment.settings();
    Registers::from_settings(
        &settings.registers,
        &settings.actors.operator.party,
        &settings.actors.core.party,
    )
    .map_err(|e| e.0)
}

/// With the list absent, the settings read as they did: no reserve-owned entry.
// verifies: REQ-CAT-23
#[test]
fn the_reserve_register_is_optional_and_empty_by_default() {
    let deployment = Deployment::new("reserve-register-absent");
    let registers = registers(&deployment).expect("the registers");
    assert!(registers.reserve_holding_accounts.is_empty());
}

/// The entry is a register of its own: the three readers of `holding_accounts` never see it, and neither does the
/// holding check's public accounts. A unit over what each reads.
// verifies: REQ-CAT-23
#[test]
fn a_reserve_owned_entry_is_never_in_the_operators_holding_accounts() {
    let mut deployment = Deployment::new("reserve-register-apart");
    deployment.settings["registers"]["holding_accounts"] = json!([operator_entry("base", OTHER)]);
    deployment.settings["registers"]["reserve_holding_accounts"] =
        json!([reserve_entry("polygon", ADDRESS)]);
    let registers = registers(&deployment).expect("the registers");
    assert!(registers.holding_accounts.contains_key("base"));
    assert!(
        !registers.holding_accounts.contains_key("polygon"),
        "`Holdings::reopen_account`, `publish_operator_module` and `Source::HoldingAccount` read this list"
    );
    let entry = registers
        .reserve_holding_accounts
        .get("polygon")
        .expect("the entry");
    assert_eq!(entry.reserve, "polygon-wallet-reserve");
    assert_eq!(entry.address, ADDRESS);
    // The host starts on it.
    CoreHost::start(&deployment.settings()).expect("the host starts");
}

/// A node or an address named across the two registers, a non-canonical address and a node named twice are refused at
/// start-up, whole.
// verifies: REQ-CAT-23
#[test]
fn the_two_registers_may_not_share_a_node_or_an_address_and_the_address_is_canonical() {
    let refused = |reserve: serde_json::Value, operator: serde_json::Value, needle: &str| {
        let mut deployment = Deployment::new("reserve-register-refused");
        deployment.settings["registers"]["holding_accounts"] = operator;
        deployment.settings["registers"]["reserve_holding_accounts"] = reserve;
        match CoreHost::start(&deployment.settings()) {
            Err(StartRefused::Registers(why)) => {
                assert!(why.0.contains(needle), "{needle}: {why:?}")
            }
            other => panic!("{needle}: not refused: {:?}", other.err()),
        }
    };
    // One node in both.
    refused(
        json!([reserve_entry("polygon", ADDRESS)]),
        json!([operator_entry("polygon", OTHER)]),
        "both registers",
    );
    // One address in both.
    refused(
        json!([reserve_entry("polygon", ADDRESS)]),
        json!([operator_entry("base", ADDRESS)]),
        "name one address",
    );
    // One address for two reserve entries.
    refused(
        json!([
            reserve_entry("polygon", ADDRESS),
            reserve_entry("base", ADDRESS)
        ]),
        json!([]),
        "name one address",
    );
    // One node twice.
    refused(
        json!([
            reserve_entry("polygon", ADDRESS),
            reserve_entry("polygon", OTHER)
        ]),
        json!([]),
        "registered twice",
    );
    // Not canonical.
    for address in [
        "",
        " 0x52908400098527886e0f7030069857d2e4169ee7",
        "0x52908400098527886E0F7030069857D2E4169EE7",
    ] {
        refused(
            json!([reserve_entry("polygon", address)]),
            json!([]),
            "canonical form",
        );
    }
}
