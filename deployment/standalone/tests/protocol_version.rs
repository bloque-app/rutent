//! The protocol version a run writes is the provider-role contract's (`REQ-PRT-1`). The reader host answers under the
//! version its settings name, and Core takes an answer under its own alone: under another, every listed network's
//! reader fails Core's start-up check, and each start of the core host appends a raise to the log for it.

// verifies: REQ-PRT-1
#[test]
fn run_writes_the_provider_role_contracts_protocol_version() {
    let changelog = include_str!("../../../contracts/provider-role/CHANGELOG.md");
    let version = changelog
        .lines()
        .find_map(|line| line.strip_prefix("## "))
        .and_then(|heading| heading.split_whitespace().next())
        .expect("the contract's version heads its changelog");
    assert_eq!(rutent_standalone::make::PROTOCOL_VERSION, version);
}
