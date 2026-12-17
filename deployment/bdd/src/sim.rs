//! A simulated provider joined to the deployment from outside (`T-030-02`): the run's supervisor joins it through
//! `rutent-standalone join-provider` from the manifest `make --sim-guests` wrote for it, as any provider joins
//! (`PROV-ADMIT` (3)): its statements signed with its own advertising key, granted, its advertisement taken, its
//! release admitted and accepted, all through the transport as the operator. Here are the customer's calls on it
//! (sessions, orders, quotes) and the operator's confirmation of its releases after a kill.
//!
//! The harness never holds a provider's key: the manifest names the key's file under the run's secrets, which the
//! supervisor reads.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::Deployment;

/// The customer's and the beneficiary's parties and accounts, as `make` registers them.
const CUSTOMER_PARTY: &str = "customer-party";
const BENEFICIARY_PARTY: &str = "beneficiary-party";
const CUSTOMER_ACCOUNT: &str = "acct-1";
const BENEFICIARY_ACCOUNT: &str = "dest-acct";
/// The launch stub (`D-M1`): its provider, as `module-guests/launch-stub` names it.
pub const LAUNCH_STUB: &str = "launch-stub";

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

/// What `join-provider` printed, one JSON line a step as Core carried it out, by step: each step's answer, and the
/// evidence floors' answers in order under `floors`.
pub fn steps(printed: &str) -> Value {
    let mut by_step = serde_json::Map::new();
    for line in printed.lines().filter(|l| !l.trim().is_empty()) {
        let line: Value =
            serde_json::from_str(line).unwrap_or_else(|e| panic!("join-provider said {line}: {e}"));
        let step = line["step"].as_str().expect("a step").to_owned();
        if step == "floors" {
            by_step
                .entry(step)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .expect("the floors")
                .push(line["answer"].clone());
        } else {
            by_step.insert(step, line["answer"].clone());
        }
    }
    Value::Object(by_step)
}

/// One simulated provider, as `harness.json` names it, able to join the deployment.
#[derive(Debug)]
pub struct Sim<'a> {
    deployment: &'a Deployment,
    /// The provider's identifier, such as `sim-reserve`.
    pub provider: String,
    /// Its manifest, as `make --sim-guests` wrote it.
    manifest: PathBuf,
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
        Sim {
            deployment: self,
            provider: provider.to_owned(),
            manifest: PathBuf::from(named["manifest"].as_str().expect("a manifest")),
            statement_key: named["statement_key"].as_str().expect("a key").to_owned(),
        }
    }
}

impl Sim<'_> {
    /// Its private ledger node's name's bank, the network its reserve's money moves on.
    pub fn bank(&self) -> String {
        format!("{}-bank", self.provider)
    }

    /// Its manifest, as `make --sim-guests` wrote it.
    pub fn manifest(&self) -> &std::path::Path {
        &self.manifest
    }

    /// Joined by the operator through `rutent-standalone join-provider RUN MANIFEST` (`PROV-ADMIT` (2)): granted, its
    /// advertisement taken, the evidence floor its declared grade meets set on each of its tuples, its release 1.0.0
    /// admitted and accepted. What Core answered each step, by step (`grant`, `advertise`, `floors` (each floor's, in
    /// order), `admit`, `accept`).
    pub fn join(&self) -> Value {
        self.join_with(&[])
    }

    /// [`Sim::join`] from step `from` on (`--from`): the finish of a join that stopped part-way.
    pub fn join_from(&self, from: &str) -> Value {
        self.join_with(&["--from", from])
    }

    fn join_with(&self, flags: &[&str]) -> Value {
        let manifest = self.manifest.to_str().expect("a manifest's path");
        let mut args = vec![manifest];
        args.extend_from_slice(flags);
        steps(&self.deployment.controlled("join-provider", &args))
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
        // The operator's wallet at the ledger is held the same way until it is confirmed.
        self.operator(
            "change_release",
            &json!({ "role": "operator", "provider": "sim-operator-wallet", "change": {
                "confirm": { "versions": ["1.0.0"] },
            } }),
        );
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

    /// The operator's call `call` with `body`: the answer's body, which must have been answered.
    fn operator(&self, call: &str, body: &Value) -> Value {
        let (status, answer) = self
            .deployment
            .https(Some("operator"), call, body)
            .unwrap_or_else(|| panic!("{call}: the transport answered nothing"));
        assert_eq!(status, 200, "{call}: {answer}");
        answer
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
