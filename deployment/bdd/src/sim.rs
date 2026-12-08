//! A simulated provider joined to the deployment from outside (`T-030-02`): the statements the provider makes, signed
//! with its own advertising key, and the operator's calls that grant it, take its advertisement, admit its release and
//! accept it, all over the transport. It is the harness's counterpart of `core-host`'s `rig` (`joined.rs`), and as the
//! rest of the harness it links no crate of rutent's: the signing input is RFC 8785's canonical form, which for the
//! statements' ASCII names and integer numbers is `serde_json`'s compact text with its members in order.
//!
//! The seeds are read from the file the run names (`harness.json`'s `sim_providers.seeds`, under the run's secrets),
//! never from `harness.json` itself.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};

use crate::{Deployment, base64, sha256};

/// The outside operations of the simulated providers, by name, and the operation kinds their sandboxed part handles:
/// what a declaration names (`rutent_conformance::sim`).
const BEGIN: &str = "sim.begin";
const BOOK: &str = "sim.book";
const SETTLE: &str = "sim.settle";
const CHAIN: &str = "sim.chain";
const CREDENTIAL: &str = "api-key";
const KINDS: [&str; 11] = [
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
];

/// The deployment's protocol version and the shapes the statements carry, as the contracts name them.
const ADVERTISEMENT_SHAPE: &str = "urn:rutent:provider-role:advertisement";
const RELEASE_ASSERTION_SHAPE: &str = "urn:rutent:module-interface:release-assertion";
/// The customer's and the beneficiary's parties and accounts, as `make` registers them.
const CUSTOMER_PARTY: &str = "customer-party";
const BENEFICIARY_PARTY: &str = "beneficiary-party";
const CUSTOMER_ACCOUNT: &str = "acct-1";
const BENEFICIARY_ACCOUNT: &str = "dest-acct";
/// The module interface's version a declaration names.
const INTERFACE_VERSION: &str = "7.0.0";
/// The launch stub (`D-M1`): its provider, its one outside operation, and that operation's one destination, as
/// `module-guests/launch-stub` names them.
pub const LAUNCH_STUB: &str = "launch-stub";
const LAUNCH_FETCH: &str = "fetch";
const LAUNCH_ORIGIN_HOST: &str = "origin.launch-stub.example";

/// `bytes` in unpadded base64url, as the contracts write a key and a signature.
fn base64url(bytes: &[u8]) -> String {
    base64(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

fn from_base64url(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => panic!("not base64url: {text}"),
        };
        bits = (bits << 6) | u32::from(v);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push(((bits >> held) & 0xff) as u8);
        }
    }
    out
}

/// A time `ahead` seconds from now, as the contracts write one: `YYYY-MM-DDTHH:MM:SSZ`.
fn now_and(ahead: u64) -> String {
    civil(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock")
            .as_secs()
            + ahead,
    )
}

/// The second `seconds` after 1970-01-01T00:00:00Z, as the contracts write one.
fn civil(seconds: u64) -> String {
    let (days, rest) = (
        i64::try_from(seconds / 86_400).expect("days"),
        seconds % 86_400,
    );
    // The civil date of day `days` since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// `statement`, a JSON envelope, signed with `key`: its signature names `key`'s public half, and its value is `key`'s
/// signature over the canonical form of the statement without that value.
fn sign(statement: &mut Value, key: &Ed25519KeyPair) {
    statement["signature"] = json!({
        "scheme": "ed25519",
        "key": base64url(key.public_key().as_ref()),
    });
    // `serde_json`'s objects keep their members in name order, and write no space: the canonical form of these
    // statements, whose names are ASCII and whose numbers are integers.
    let input = serde_json::to_vec(statement).expect("JSON");
    statement["signature"]["value"] = json!(base64url(key.sign(&input).as_ref()));
}

/// One simulated provider, as `harness.json` names it, able to join the deployment.
#[derive(Debug)]
pub struct Sim<'a> {
    deployment: &'a Deployment,
    /// The provider's identifier, such as `sim-reserve`.
    pub provider: String,
    publisher: String,
    node: String,
    role: &'static str,
    guests: PathBuf,
    advertising: Ed25519KeyPair,
    /// The public half of its statement key, which its declaration names.
    pub statement_key: String,
}

impl Deployment {
    /// The simulated provider `provider` of this run (`make --sim-guests`). Panics where the run lets none join.
    pub fn sim(&self, provider: &str) -> Sim<'_> {
        let sim = self.file.get("sim_providers").unwrap_or_else(|| {
            panic!("the run lets no simulated provider join: make it with --sim-guests")
        });
        let named = &sim["providers"][provider];
        assert!(named.is_object(), "no simulated provider {provider}");
        let seeds_path = sim["seeds"].as_str().expect("the seeds' file");
        let seeds: Value = serde_json::from_slice(
            &std::fs::read(seeds_path).unwrap_or_else(|e| panic!("{seeds_path}: {e}")),
        )
        .expect("JSON");
        let seed = from_base64url(seeds[provider]["advertising"].as_str().expect("a seed"));
        Sim {
            deployment: self,
            provider: provider.to_owned(),
            publisher: named["publisher"].as_str().expect("a publisher").to_owned(),
            node: named["node"].as_str().expect("a node").to_owned(),
            role: if provider.contains("exchange") {
                "exchange"
            } else {
                "reserve"
            },
            guests: PathBuf::from(sim["guests"].as_str().expect("the guests' directory")),
            advertising: Ed25519KeyPair::from_seed_unchecked(&seed).expect("a seed of 32 bytes"),
            statement_key: named["statement_key"].as_str().expect("a key").to_owned(),
        }
    }
}

impl Sim<'_> {
    /// Its private ledger node's name's bank, the network its reserve's money moves on.
    pub fn bank(&self) -> String {
        format!("{}-bank", self.provider)
    }

    fn deployment_identity(&self) -> Value {
        self.deployment.file["deployment"].clone()
    }

    fn protocol_version(&self) -> Value {
        self.deployment.file["protocol_version"].clone()
    }

    /// One of its tuples: its terms, as the simulated reserve's own advertisement states them.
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

    /// What it offers, as the simulated provider of its name states it.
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

    /// What it declares, and the private nodes its publisher declares.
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
            json!([self.node, self.bank()]),
        )
    }

    /// Its advertisement, made `ahead` seconds from now and signed with its advertising key: its tuples, its statement
    /// key beside its advertising key, and its private nodes.
    pub fn advertisement(&self, ahead: u64) -> Vec<u8> {
        let (declarations, private_nodes) = self.declarations();
        let mut ad = json!({
            "deployment": self.deployment_identity(),
            "protocol_version": self.protocol_version(),
            "shape": ADVERTISEMENT_SHAPE,
            "maker": self.provider,
            "made_at": now_and(ahead),
            "signature": {},
            "statement": {
                "provider": self.provider,
                "publisher": self.publisher,
                "version": "0.1.0",
                "keys": [
                    { "scheme": "ed25519", "public_key": base64url(self.advertising.public_key().as_ref()),
                      "purpose": "advertising" },
                    { "scheme": "ed25519", "public_key": self.statement_key, "purpose": "statements" },
                ],
                "offers": self.offers(),
                "declarations": declarations,
                "private_nodes": private_nodes,
            },
        });
        sign(&mut ad, &self.advertising);
        serde_json::to_vec(&ad).expect("JSON")
    }

    /// The grant's terms, as the operator states them.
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
                "checked_at": now_and(0),
            },
        })
    }

    /// Its two binaries, as the simulated providers' build made them.
    fn binaries(&self) -> (Vec<u8>, Vec<u8>) {
        if self.provider == LAUNCH_STUB {
            return (
                std::fs::read(self.guests.join("launch-stub-sandboxed.wasm"))
                    .expect("the launch stub's sandboxed part"),
                std::fs::read(self.guests.join("launch-stub-outside.wasm"))
                    .expect("the launch stub's outside part"),
            );
        }
        (
            std::fs::read(
                self.guests
                    .join(format!("sim-{}-sandboxed.wasm", self.role)),
            )
            .expect("the simulated provider's sandboxed part"),
            std::fs::read(self.guests.join("sim-outside.wasm"))
                .expect("the simulated providers' outside part"),
        )
    }

    /// The declaration of its module at `version`: the outside operations it calls, its rail, its bank's network as a
    /// destination (the reserve's), and its statement key.
    fn declaration(&self, version: &str) -> Value {
        if self.provider == LAUNCH_STUB {
            return self.launch_declaration(version);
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
            let chain = format!("chain-{}", self.bank());
            destinations.push(json!({
                "name": chain, "scheme": "https", "host": format!("{}.chain.example", self.bank()),
                "port": 443, "response_cap_bytes": 1048576, "addresses": "public",
            }));
            operations.push(json!({ "name": CHAIN, "destinations": [chain], "secrets": [] }));
        }
        json!({
            "provider": self.provider,
            "version": version,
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

    /// The launch stub's declaration at `version` (`D-M1`): the reserve stand-in's operations and the holding account's
    /// question, one outside operation with one destination under a response cap, no secret, no state.
    fn launch_declaration(&self, version: &str) -> Value {
        let mut handles: Vec<&str> = KINDS.to_vec();
        handles.push("holding_balance");
        json!({
            "provider": self.provider,
            "version": version,
            "interface": INTERFACE_VERSION,
            "sandboxed": { "handles": handles },
            "outside": {
                "operations": [{ "name": LAUNCH_FETCH, "destinations": ["origin"], "secrets": [] }],
                "destinations": [{
                    "name": "origin", "scheme": "https", "host": LAUNCH_ORIGIN_HOST, "port": 443,
                    "response_cap_bytes": 4096, "addresses": "public",
                }],
                "secrets": [],
                "calls": [],
                "sensitive_response_headers": [], "state": { "max_keys": 0, "max_bytes": 0 },
                "statement_key": self.statement_key,
            },
        })
    }

    /// The body of `admit_release` for its release at `version`, by the operator: the assertion is made four seconds
    /// ahead, as a release is verified against the advertisement its provider had when it was made.
    pub fn admission(&self, version: &str) -> Value {
        let (sandboxed, outside) = self.binaries();
        let part = |bytes: &[u8]| json!({ "format": "wasm-component", "digest": { "algorithm": "sha-256", "value": sha256(bytes) } });
        let mut assertion = json!({
            "deployment": self.deployment_identity(),
            "protocol_version": self.protocol_version(),
            "shape": RELEASE_ASSERTION_SHAPE,
            "maker": self.provider,
            "made_at": now_and(4),
            "signature": {},
            "statement": {
                "declaration": self.declaration(version),
                "parts": { "sandboxed": part(&sandboxed), "outside": part(&outside) },
            },
        });
        sign(&mut assertion, &self.advertising);
        json!({
            "role": "operator",
            "assertion": base64(&serde_json::to_vec(&assertion).expect("JSON")),
            "sandboxed": base64(&sandboxed),
            "outside": base64(&outside),
        })
    }

    /// The customer's session `session` on its account, valid for ten minutes (policy bounds a session to fifteen): the
    /// body of intake's `open_session`.
    pub fn session(&self, session: &str) -> Value {
        json!({ "session": session, "account": CUSTOMER_ACCOUNT, "until": now_and(600) })
    }

    /// The customer's order under `key`, in `session`, on the reserve's private rail: `amount` COP units from its bank's
    /// network to the same network, withdrawn into its ledger and deposited back out, with the inputs both its tuples
    /// require. The body of intake's `open`.
    pub fn order(&self, key: &str, session: &str, amount: &str) -> Value {
        let endpoint =
            json!({ "node": { "network": self.bank() }, "asset": { "id": "COP", "decimals": 2 } });
        json!({
            "key": key,
            "parties": { "requester": CUSTOMER_PARTY, "beneficiary": BENEFICIARY_PARTY, "payer": CUSTOMER_PARTY },
            "origin_reserve": self.provider,
            "session": session,
            "destination": {
                "reserve": self.provider, "node": { "network": self.bank() }, "account": BENEFICIARY_ACCOUNT,
            },
            "route": {
                "from": endpoint, "to": endpoint, "amount": amount,
                "objective": { "kind": "lowest_total_cost" },
            },
            "inputs": { "payer.bank_account": CUSTOMER_ACCOUNT, "beneficiary.bank_account": BENEFICIARY_ACCOUNT },
        })
    }

    /// The reserve ready to quote: its releases confirmed where the platform holds them, as it does after the core host
    /// was killed (`T-013-11`). A confirmation of nothing held is refused and no matter, so the answer isn't checked
    /// here: a refusal of a real confirmation shows only as a later "not quoted".
    pub fn ready(&self) {
        self.confirm(&["1.0.0"]);
    }

    /// The customer's order under `key` in `session`, opened and quoted: the key it was quoted under (`key`, or the key of
    /// the retry that was), the order and the quote's digest. The module the
    /// confirmation starts answers on the core host's own ticks, so an order told no route right now is tried again as a
    /// new one, each under a key of its own, for half a minute.
    pub fn quoted(&self, key: &str, session: &str, amount: &str) -> (String, String, Value) {
        let opened = self.customer("open_session", &self.session(session));
        assert_eq!(
            (opened.0, opened.1["answer"].as_str()),
            (200, Some("opened")),
            "{opened:?}"
        );
        let until = Instant::now() + Duration::from_secs(30);
        for tries in 1.. {
            let key = if tries == 1 {
                key.to_owned()
            } else {
                format!("{key}-{tries}")
            };
            let opened = self.customer("open", &self.order(&key, session, amount));
            assert_eq!(
                (opened.0, opened.1["told"].as_str()),
                (200, Some("exists")),
                "{opened:?}"
            );
            let order = opened.1["order"].as_str().expect("an order").to_owned();
            let quoted = self.customer("quote", &json!({ "order": order }));
            assert_eq!(quoted.0, 200, "{quoted:?}");
            if quoted.1["status"]["status"] == "quoted" {
                return (key, order, quoted.1["status"]["digest"].clone());
            }
            assert!(
                Instant::now() < until,
                "not quoted after {tries} orders: {quoted:?}"
            );
            std::thread::sleep(Duration::from_secs(5));
        }
        unreachable!("the loop returns or fails")
    }

    /// The customer accepts `order`'s quote `digest`: the status and the answer's body.
    pub fn accept_order(&self, order: &str, digest: &Value) -> (u16, Value) {
        self.customer("accept", &json!({ "order": order, "quote": digest }))
    }

    /// The customer's call `call` with `body`: the status and the answer's body.
    pub fn customer(&self, call: &str, body: &Value) -> (u16, Value) {
        self.deployment
            .https(Some("customer"), call, body)
            .unwrap_or_else(|| panic!("{call}: the transport answered nothing"))
    }

    /// Its tuples, as the router keys them.
    pub fn tuples(&self) -> Vec<Value> {
        let end = |node: Value| json!({ "node": node, "asset": { "id": "COP", "decimals": 2 } });
        if self.role == "exchange" {
            return vec![json!({
                "provider": self.provider,
                "from": end(json!(self.node)),
                "to": { "node": self.node, "asset": { "id": "USD", "decimals": 2 } },
            })];
        }
        let bank = json!({ "network": self.bank() });
        vec![
            json!({ "provider": self.provider, "from": end(bank.clone()), "to": end(json!(self.node)) }),
            json!({ "provider": self.provider, "from": end(json!(self.node)), "to": end(bank) }),
        ]
    }

    /// The operator's call `call` with `body`: the answer's body, which must have been answered.
    fn operator(&self, call: &str, body: &Value) -> Value {
        let (status, answer) = self
            .deployment
            .https(Some("operator"), call, body)
            .unwrap_or_else(|| panic!("{call}: the transport answered nothing"));
        assert_eq!(status, 200, "{call}: {answer}");
        answer
    }

    /// Granted and its advertisement taken, by the operator, then the evidence floor its declared grade meets set on
    /// each of its tuples: the grant's answer and the advertisement's.
    pub fn join(&self) -> (Value, Value) {
        // A provider's first advertisement is accepted only made after its grant's effect, which is dated at the next
        // whole second: the one it sends is made three seconds ahead, within the log's skew of its receipt.
        let first = base64(&self.advertisement(0));
        let fresh = base64(&self.advertisement(3));
        let grant = self.operator(
            "grant",
            &json!({ "role": "operator", "advertisement": first, "terms": self.terms() }),
        );
        std::thread::sleep(Duration::from_millis(1_100));
        let advertised = self.operator(
            "advertise",
            &json!({ "role": "operator", "advertisement": fresh }),
        );
        for tuple in self.tuples() {
            let floor = self.operator(
                "set_setting",
                &json!({ "role": "operator", "setting": {
                    "setting": "evidence_floor", "tuple": tuple, "grade": 3,
                } }),
            );
            assert!(floor["done"].is_object(), "the evidence floor: {floor}");
        }
        (grant, advertised)
    }

    /// Its release at `version` admitted by the operator: the answer.
    pub fn admit(&self, version: &str) -> Value {
        self.operator("admit_release", &self.admission(version))
    }

    /// Its releases at `versions` confirmed by the operator, as the platform holds them after the core host was killed
    /// (`T-013-11`): the answer.
    pub fn confirm(&self, versions: &[&str]) -> Value {
        self.operator(
            "change_release",
            &json!({ "role": "operator", "provider": self.provider, "change": {
                "confirm": { "versions": versions },
            } }),
        )
    }

    /// Its waiting release at `version` accepted by the operator: the answer.
    pub fn accept(&self, version: &str) -> Value {
        self.operator(
            "change_release",
            &json!({ "role": "operator", "provider": self.provider, "change": {
                "accept": { "version": version, "statement_key": self.statement_key },
            } }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::civil;

    // verifies: REQ-OPS-4
    #[test]
    fn a_second_is_written_as_its_utc_date_and_time() {
        assert_eq!(civil(0), "1970-01-01T00:00:00Z");
        assert_eq!(civil(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(civil(1_785_000_000), "2026-07-25T17:20:00Z");
        assert_eq!(civil(4_070_908_799), "2098-12-31T23:59:59Z");
    }
}
