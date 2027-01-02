//! The simulated providers' manifests (`PROV-ADMIT` (3)): what each states, releases and is granted, as the harness's
//! `sim.rs` states it, written by `make --sim-guests` beside each provider's advertising key, so that the run joins them
//! through `join-provider` as it joins any provider ([`crate::provider`]), never through a path of the harness's own.

use std::path::Path;

use serde_json::{Value, json};

use crate::make::LAUNCH_STUB;
use crate::util::now;

/// The outside operations of the simulated providers, by name, and the operation kinds their sandboxed part handles:
/// what a declaration names (`rutent_conformance::sim`).
const BEGIN: &str = "sim.begin";
const BOOK: &str = "sim.book";
const SETTLE: &str = "sim.settle";
const CHAIN: &str = "sim.chain";
const CREDENTIAL: &str = "api-key";
const KINDS: [&str; 12] = [
    "withdrawal",
    "deposit",
    "transfer",
    "conversion",
    "balance_verification",
    "judgement",
    "reversal",
    "reversal_confirmation",
    "status_query",
    "hold",
    "inner_segments_query",
    "hand_on_start",
];
/// The module interface's version a declaration names.
const INTERFACE_VERSION: &str = "7.0.0";
/// The release every simulated provider joins with.
pub const VERSION: &str = "1.0.0";
/// The launch stub's one outside operation and that operation's one destination (`D-M1`), as `module-guests/launch-stub`
/// names them.
const LAUNCH_FETCH: &str = "fetch";

/// One simulated provider, as `make` names it.
struct Sim<'a> {
    provider: &'a str,
    publisher: &'a str,
    node: &'a str,
    role: &'static str,
    statement_key: &'a str,
}

impl Sim<'_> {
    fn bank(&self) -> String {
        format!("{}-bank", self.provider)
    }

    fn tuple(&self, origin: Value, destination: Value, input: &str) -> Value {
        json!({
            "origin": origin,
            "destination": destination,
            "asset": "COP",
            "decimals": { "origin": 2, "destination": 2 },
            "terms": {
                "bands": [{ "min": "100", "max": "100000000" }],
                "reporting": "net",
                "required_inputs": [input],
            },
        })
    }

    fn offers(&self) -> Value {
        if self.role == "exchange" {
            return json!({ "exchange": { "tuples": [{
                "node": self.node,
                "from": { "id": "COP", "decimals": 2 },
                "to": { "id": "USD", "decimals": 2 },
                "terms": {
                    "bands": [{ "min": "1000000", "max": "100000000000" }],
                    "reporting": "gross",
                    "required_inputs": [],
                },
            }] } });
        }
        json!({ "reserve": {
            "tuples": [
                self.tuple(json!({ "network": self.bank() }), json!(self.node), "payer.bank_account"),
                self.tuple(json!(self.node), json!({ "network": self.bank() }), "beneficiary.bank_account"),
            ],
            "declaration": {
                "can_require_user_initiated_withdrawal": true,
                "starts_routes_on_automatic_deposits": false,
                "maker": self.provider,
                "declared_in_version": "0.1.0",
            },
        } })
    }

    fn declarations(&self) -> (Value, Value) {
        if self.role == "exchange" {
            return (
                json!({
                    "tracking": ["identifier"],
                    "evidence": { "grade": 3, "availability": "unbounded" },
                    "safe_retry": false,
                }),
                json!([self.node]),
            );
        }
        (
            json!({
                "tracking": ["identifier", "status_query"],
                "evidence": { "grade": 3, "availability": { "seconds": 2_592_000 } },
                "safe_retry": true,
            }),
            // The reserve's ledger is the operator's public wallet node (a fixture of registers alone: no wallet module, no reader
            // for it, so it proves quoting and the guard, not settlement) (`make::register_sim_providers`), not its publisher's
            // private one; only its bank side, the rail its orders close INTO, is a declared-private node, so the
            // private-rail rule (`REQ-ORD-33`: a deposit into it closes only from a public node) is still exercised.
            if crate::make::SIM_PRIVATE_LEDGER_PROVIDERS.contains(&self.provider) {
                json!([self.node, self.bank()])
            } else {
                json!([self.bank()])
            },
        )
    }

    fn advertisement(&self) -> Value {
        let (declarations, private_nodes) = self.declarations();
        json!({
            "provider": self.provider,
            "publisher": self.publisher,
            "version": "0.1.0",
            "keys": [{ "scheme": "ed25519", "public_key": self.statement_key, "purpose": "statements" }],
            "offers": self.offers(),
            "declarations": declarations,
            "private_nodes": private_nodes,
        })
    }

    fn declaration(&self) -> Value {
        if self.provider == LAUNCH_STUB {
            let mut handles: Vec<&str> = KINDS.to_vec();
            handles.push("holding_balance");
            return json!({
                "provider": self.provider,
                "version": VERSION,
                "interface": INTERFACE_VERSION,
                "sandboxed": { "handles": handles },
                "outside": {
                    "operations": [{ "name": LAUNCH_FETCH, "destinations": ["origin"], "secrets": [] }],
                    "destinations": [{
                        "name": "origin", "scheme": "https", "host": crate::make::LAUNCH_ORIGIN_HOST, "port": 443,
                        "response_cap_bytes": 4096, "addresses": "public",
                    }],
                    "secrets": [],
                    "calls": [],
                    "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
                    "statement_key": self.statement_key,
                },
            });
        }
        let mut destinations = vec![json!({
            "name": "rail", "scheme": "https", "host": format!("rail.{}.example", self.provider),
            "port": 443, "response_cap_bytes": 1048576, "addresses": "public",
        })];
        let mut operations = vec![
            json!({ "name": BEGIN, "destinations": [], "secrets": [] }),
            json!({ "name": BOOK, "destinations": [], "secrets": [] }),
            json!({ "name": SETTLE, "destinations": ["rail"], "secrets": [CREDENTIAL] }),
        ];
        if self.role == "reserve" {
            // The network a reserve's movements are recorded on: its ledger's, which the operator lists public and a reader
            // serves (`REQ-ORD-33`).
            let chain = format!("chain-{}", self.node);
            destinations.push(json!({
                "name": chain, "scheme": "https", "host": crate::make::sim_chain_name(self.node),
                "port": 443, "response_cap_bytes": 1048576, "addresses": "public",
            }));
            operations.push(json!({ "name": CHAIN, "destinations": [chain], "secrets": [] }));
        }
        json!({
            "provider": self.provider,
            "version": VERSION,
            "interface": INTERFACE_VERSION,
            "sandboxed": { "handles": KINDS },
            "outside": {
                "operations": operations,
                "destinations": destinations,
                "secrets": [CREDENTIAL],
                "calls": [],
                "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
                "statement_key": self.statement_key,
            },
        })
    }

    fn terms(&self) -> Value {
        json!({
            "provider": self.provider,
            "party": format!("{}-party", self.provider),
            "expires_at": "2099-01-01T00:00:00Z",
            "categories": [self.role],
            "reversal_capacity": {
                "bond": { "asset": "COP", "amount": 1_000_000, "held_by": "escrow-holder" },
                "ceiling": 500_000,
                "checked_by": "operator-login",
                "checked_at": crate::util::rfc3339(now()),
            },
        })
    }

    /// The evidence floor its declared grade meets, on each of its tuples as the router keys them.
    fn evidence_floors(&self) -> Value {
        let end = |node: Value| json!({ "node": node, "asset": { "id": "COP", "decimals": 2 } });
        let tuples = if self.role == "exchange" {
            vec![json!({
                "provider": self.provider,
                "from": end(json!(self.node)),
                "to": { "node": self.node, "asset": { "id": "USD", "decimals": 2 } },
            })]
        } else {
            let bank = json!({ "network": self.bank() });
            vec![
                json!({ "provider": self.provider, "from": end(bank.clone()), "to": end(json!(self.node)) }),
                json!({ "provider": self.provider, "from": end(json!(self.node)), "to": end(bank) }),
            ]
        };
        Value::Array(
            tuples
                .into_iter()
                .map(|tuple| json!({ "tuple": tuple, "grade": 3 }))
                .collect(),
        )
    }

    fn parts(&self, guests: &Path) -> Value {
        let (sandboxed, outside) = if self.provider == LAUNCH_STUB {
            (
                "launch-stub-sandboxed.wasm".to_owned(),
                "launch-stub-outside.wasm".to_owned(),
            )
        } else {
            (
                format!("sim-{}-sandboxed.wasm", self.role),
                "sim-outside.wasm".to_owned(),
            )
        };
        json!({ "sandboxed": guests.join(sandboxed), "outside": guests.join(outside) })
    }
}

/// The manifest of simulated provider `provider` (its publisher, its ledger node and its statement key's public half),
/// its binaries in `guests` and its advertising key's seed at `key`.
pub fn manifest(
    (provider, publisher, node): (&str, &str, &str),
    statement_key: &str,
    guests: &Path,
    key: &Path,
) -> Value {
    let sim = Sim {
        provider,
        publisher,
        node,
        role: if provider.contains("exchange") {
            "exchange"
        } else {
            "reserve"
        },
        statement_key,
    };
    json!({
        "provider": provider,
        "advertising_key": key,
        "advertisement": sim.advertisement(),
        "declaration": sim.declaration(),
        "parts": sim.parts(guests),
        "terms": sim.terms(),
        "evidence_floors": sim.evidence_floors(),
    })
}
