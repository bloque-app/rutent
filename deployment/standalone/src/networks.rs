//! A deployment's network list (`T-030-11`, `REQ-CAT-22`, `DEC-28`, `REQ-PRT-1`): the public networks it lists at its first
//! start, by a decided `list_public_network` for each, from `deployment/networks/<deployment>.json`.
//!
//! The file names each network by its public identity alone (a chain id or a genesis hash), its reader (name and version),
//! its trust rule and, where its rule has them, its confirmations. It holds no operator endpoint, account or address: those
//! are `rutent-internal`'s. The production file is a template where a value isn't public yet: it writes `TBD` for it, which
//! [`List::parse`] accepts there and [`List::resolved`] refuses, so `up` never lists a network from a template.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// What a value a template hasn't got yet is written as.
pub const TBD: &str = "TBD";

/// The TEST-ONLY simulated reader of a local fork of Kreivo: [`SIMULATED`].
pub const SIM_KREIVO_READER: &str = "sim-kreivo-reader";
/// What the simulated reader of Kreivo is, which its source, its list entry and a run's record of it all say.
pub const SIMULATED: &str = "simulated: trusts one local node, checks no proofs";

/// The reader programs a list may name: the EVM reader (`T-031-03`), Kreivo's light client (`T-031-02`), the test run's
/// sim reader (`T-030-02`) and [`SIM_KREIVO_READER`].
pub const PROGRAMS: [&str; 4] = [
    "evm-reader",
    "kreivo-reader",
    "sim-reader",
    SIM_KREIVO_READER,
];

/// Whether `endpoint` is an RPC pool endpoint the reader contract takes: `https`, a host with a dot that is no IP literal
/// (decimal or hexadecimal, v4 or v6), an optional port, and no user, key, path, query or fragment.
fn endpoint_ok(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty() || rest.contains(['@', '?', '#', '/', '[', ']', ' ']) {
        return false;
    }
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    // A port is digits in 1 to 65535, with no leading zero.
    if port.is_some_and(|p| {
        p.is_empty()
            || p.starts_with('0')
            || !p.bytes().all(|b| b.is_ascii_digit())
            || p.parse::<u32>().map_or(true, |n| n > 65_535)
    }) {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let literal = labels.iter().all(|l| {
        !l.is_empty()
            && (l.bytes().all(|b| b.is_ascii_digit())
                || l.strip_prefix("0x")
                    .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())))
    });
    labels.len() >= 2 && labels.iter().all(|l| !l.is_empty()) && !literal
}

/// A deployment's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// Which deployment: `test` or `production`.
    pub deployment: String,
    /// The networks it lists.
    pub networks: Vec<Network>,
    /// The networks the list means to name once a reader exists for each: ignored by `up`, counted by a test.
    #[serde(default)]
    pub deferred: Vec<Deferred>,
}

/// A network the list holds back, with why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deferred {
    /// Its name.
    pub network: String,
    /// Why it isn't listed yet.
    pub reason: String,
}

/// One network on the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// Its name, which the listing and the reader's configuration use.
    pub network: String,
    /// Its identity, which its reader checks before it answers.
    pub identity: Identity,
    /// Its reader.
    pub reader: Reader,
    /// How the reader stands behind what it answers.
    pub trust: Trust,
    /// Confirmations before a movement is final, where the rule has them (an RPC pool's reader).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmations: Option<u32>,
    /// How the network spells each route asset on chain, by the route asset's id: what the listing Core makes at the
    /// first start names as its `assets`, so its reader can match a movement (`T-031-09`). Held to the rules Core's
    /// `list_public_network` holds a listing's to (`check_spellings`): an EVM network's spelling is its token's
    /// lower-case `0x` address, a Substrate network's its asset number in decimal; each route asset is an identifier,
    /// named once, and no two share a spelling. Optional: a network with none is listed without, and grades nothing.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "spellings_named_once"
    )]
    pub assets: BTreeMap<String, String>,
}

/// Reads a network's spellings, refusing a route asset named twice, which a map would silently collapse to its last:
/// as Core's `list_public_network` refuses it.
fn spellings_named_once<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Spellings;

    impl<'de> serde::de::Visitor<'de> for Spellings {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of route asset ids to the network's spellings")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut spellings = BTreeMap::new();
            while let Some((asset, spelling)) = map.next_entry::<String, String>()? {
                if spellings.insert(asset, spelling).is_some() {
                    return Err(serde::de::Error::custom(
                        "a listing spells each route asset once",
                    ));
                }
            }
            Ok(spellings)
        }
    }

    deserializer.deserialize_map(Spellings)
}

/// Whether `text` is an identifier as Core takes a route asset id: 1 to 128 of `A-Z a-z 0-9 . _ : -`, starting with a
/// letter or digit.
fn is_identifier(text: &str) -> bool {
    let b = text.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// Holds `network`'s spellings to the rules Core's `list_public_network` holds a listing's to (`T-031-09`, the clean
/// review of #639): each route asset an identifier; each spelling one the network's kind of reader takes, by its
/// identity (a chain id's EVM reader takes a token's `0x` and 40 lower-case hexadecimal characters, a genesis hash's
/// Substrate reader an unsigned 128-bit asset number in decimal, no sign and no leading zero); no two alike.
fn check_spellings(network: &Network) -> Result<(), &'static str> {
    let evm = |s: &str| {
        s.strip_prefix("0x").is_some_and(|hex| {
            hex.len() == 40 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    };
    let substrate = |s: &str| {
        !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s == "0" || !s.starts_with('0'))
            && s.parse::<u128>().is_ok()
    };
    let mut seen = BTreeSet::new();
    for (asset, spelling) in &network.assets {
        if !is_identifier(asset) {
            return Err("a route asset it spells is an identifier");
        }
        let takes = match network.identity {
            Identity::ChainId { .. } => evm(spelling),
            Identity::GenesisHash { .. } => substrate(spelling),
        };
        if !takes {
            return Err(
                "a listed network spells each asset as its reader takes it: an EVM network's as a lower-case 0x token address of 40 hexadecimal characters, a Substrate network's as its asset number in decimal",
            );
        }
        if !seen.insert(spelling.as_str()) {
            return Err("a listed network spells no two assets alike");
        }
    }
    Ok(())
}

/// A network's identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Identity {
    /// An EVM network, by its chain id: decimal digits, no leading zero.
    ChainId {
        /// The chain id.
        id: String,
    },
    /// A Substrate network, by its genesis hash: `0x` and 64 lower-case hexadecimal characters.
    GenesisHash {
        /// The hash.
        hash: String,
    },
}

/// A network's reader.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reader {
    /// Its name: the reader host's configuration and the key store name it. One network's reader, so no two networks share
    /// one (the reader host refuses a reader named twice).
    pub name: String,
    /// The reader program it runs, from the closed set [`PROGRAMS`]: several readers may run one program.
    pub program: String,
    /// Its version.
    pub version: String,
    /// What the program is, where the list must say it: [`SIMULATED`] for [`SIM_KREIVO_READER`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// How a reader stands behind its answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trust {
    /// A light client, which checks the network's genesis itself: it names no endpoint here.
    LightClient,
    /// A pool of RPC endpoints, of which at least `quorum` agree.
    RpcPool {
        /// How many must agree: at least two, and no more than the pool holds.
        quorum: u32,
        /// The `https` endpoints, at least two.
        endpoints: Vec<String>,
    },
}

/// Why a list is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(why.into()))
}

impl List {
    /// The list the file `base` holds, with the file `overlay`'s networks written over it where one is given.
    ///
    /// # Errors
    ///
    /// A file that can't be read, or a list or overlay that breaks a rule.
    pub fn load(
        base: &std::path::Path,
        overlay: Option<&std::path::Path>,
    ) -> Result<List, Refused> {
        let read = |path: &std::path::Path| {
            std::fs::read_to_string(path).map_err(|e| Refused(format!("{}: {e}", path.display())))
        };
        let list =
            List::parse(&read(base)?).map_err(|e| Refused(format!("{}: {e}", base.display())))?;
        match overlay {
            None => Ok(list),
            Some(path) => {
                let over = List::parse(&read(path)?)
                    .map_err(|e| Refused(format!("{}: {e}", path.display())))?;
                list.overlaid(&over)
            }
        }
    }

    /// The list `text` holds, checked: its shape, and every rule of a network's entry. A template's `TBD` is accepted in a
    /// `production` list alone, where a value isn't public yet.
    ///
    /// # Errors
    ///
    /// The first rule a list breaks.
    pub fn parse(text: &str) -> Result<List, Refused> {
        let list: List = serde_json::from_str(text).map_err(|e| Refused(e.to_string()))?;
        list.check()?;
        Ok(list)
    }

    fn check(&self) -> Result<(), Refused> {
        if !matches!(self.deployment.as_str(), "test" | "production") {
            return refuse(format!(
                "the deployment is `test` or `production`, not `{}`",
                self.deployment
            ));
        }
        let template = self.deployment == "production";
        let mut names = BTreeSet::new();
        let mut readers = BTreeSet::new();
        let mut identities = BTreeSet::new();
        for network in &self.networks {
            if network.network.is_empty() || !names.insert(network.network.as_str()) {
                return refuse(format!(
                    "the network `{}` is empty or named twice",
                    network.network
                ));
            }
            let at = |what: &str| format!("network {}: {what}", network.network);
            match &network.identity {
                Identity::ChainId { id } => {
                    let tbd = template && id == TBD;
                    let digits = !id.is_empty()
                        && id.bytes().all(|b| b.is_ascii_digit())
                        && !id.starts_with('0');
                    if !tbd && !digits {
                        return refuse(at("a chain id is decimal digits with no leading zero"));
                    }
                    if !tbd && !identities.insert(format!("chain:{id}")) {
                        return refuse(at("its chain id is on the list twice"));
                    }
                }
                Identity::GenesisHash { hash } => {
                    let well_formed = hash.len() == 66
                        && hash.starts_with("0x")
                        && hash[2..]
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                    if !(template && hash == TBD) && !well_formed {
                        return refuse(at(
                            "a genesis hash is 0x and 64 lower-case hexadecimal characters",
                        ));
                    }
                    if hash != TBD && !identities.insert(format!("genesis:{hash}")) {
                        return refuse(at("its genesis hash is on the list twice"));
                    }
                }
            }
            if network.reader.name.is_empty() || network.reader.version.is_empty() {
                return refuse(at("its reader names no name or version"));
            }
            check_spellings(network).map_err(|why| Refused(at(why)))?;
            if !PROGRAMS.contains(&network.reader.program.as_str()) {
                return refuse(at(&format!(
                    "its reader runs `{}`, which is none of {PROGRAMS:?}",
                    network.reader.program
                )));
            }
            // A simulated reader is a test list's alone: a production list never names a `sim-...` program.
            if network.reader.program.starts_with("sim-") && self.deployment != "test" {
                return refuse(at(&format!(
                    "its reader runs `{}`, which only a `test` list may name",
                    network.reader.program
                )));
            }
            if network.reader.program == SIM_KREIVO_READER
                && network.reader.note.as_deref() != Some(SIMULATED)
            {
                return refuse(at(&format!(
                    "a list naming `{SIM_KREIVO_READER}` says so in its reader's note: `{SIMULATED}`"
                )));
            }
            if !readers.insert(network.reader.name.as_str()) {
                return refuse(at(
                    "its reader is named as another network's: each network has a reader of its own",
                ));
            }
            match (&network.trust, &network.identity) {
                (Trust::LightClient, Identity::ChainId { .. }) => {
                    return refuse(at(
                        "an EVM network is read from an RPC pool, not a light client",
                    ));
                }
                (Trust::RpcPool { .. }, Identity::GenesisHash { .. }) => {
                    return refuse(at(
                        "a network named by genesis hash is read by a light client",
                    ));
                }
                (Trust::LightClient, _) => {
                    if network.confirmations.is_some() {
                        return refuse(at("a light client has no confirmations"));
                    }
                }
                (Trust::RpcPool { quorum, endpoints }, _) => {
                    if endpoints.len() < 2 {
                        return refuse(at("an RPC pool has at least two endpoints"));
                    }
                    if *quorum < 2 || usize::try_from(*quorum).is_ok_and(|q| q > endpoints.len()) {
                        return refuse(at(
                            "an RPC pool's quorum is at least two and within its endpoints",
                        ));
                    }
                    // Quorum is agreed per call, not per question (`A-M3`): a pool's quorum is its size, so every
                    // endpoint must agree.
                    if usize::try_from(*quorum).is_ok_and(|q| q != endpoints.len()) {
                        return refuse(at(
                            "an RPC pool's quorum is its size: every endpoint must agree",
                        ));
                    }
                    let mut seen = BTreeSet::new();
                    for endpoint in endpoints {
                        let tbd = template && endpoint == TBD;
                        if !tbd && !endpoint_ok(endpoint) {
                            return refuse(at(
                                "every RPC endpoint is an https host with a dot, no IP literal, and no user, key, path, query or fragment",
                            ));
                        }
                        if !tbd && !seen.insert(endpoint.to_ascii_lowercase()) {
                            return refuse(at("an RPC endpoint is named twice"));
                        }
                    }
                    if network.confirmations == Some(0) {
                        return refuse(at("an RPC pool's confirmations are at least one"));
                    }
                    // The EVM reader exits 2 without `--confirmations`, which `make` builds from this value: a production
                    // list names one for each pool, so no production reader starts and restarts for ever. A test list may
                    // leave it to the reader's own default.
                    if self.deployment == "production" && network.confirmations.is_none() {
                        return refuse(at(
                            "a production RPC pool names its confirmations: its reader exits without them",
                        ));
                    }
                    // And the reader host's floor for its chain, which it holds the reader to at start: a list giving Base 5
                    // is refused here, and a chain with no floor is refused until one is chosen. The same constants.
                    if self.deployment == "production"
                        && let Identity::ChainId { id } = &network.identity
                        && id != TBD
                    {
                        match (crate::confirmations::floor_of(id), network.confirmations) {
                            (None, _) => {
                                return refuse(at(&format!(
                                    "a production EVM chain needs a confirmation floor and chain {id} has no floor yet"
                                )));
                            }
                            (Some(floor), Some(depth)) if depth < floor => {
                                return refuse(at(&format!(
                                    "chain {id} is read at {floor} confirmations or more (the floor), not {depth}"
                                )));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        let mut deferred = BTreeSet::new();
        for held in &self.deferred {
            if held.network.is_empty()
                || held.reason.is_empty()
                || names.contains(held.network.as_str())
                || !deferred.insert(held.network.as_str())
            {
                return refuse(format!(
                    "the deferred network `{}` is empty, unexplained, or also listed",
                    held.network
                ));
            }
        }
        Ok(())
    }

    /// The list, once it holds no `TBD`: the one `up` lists from. A template names what is missing.
    ///
    /// # Errors
    ///
    /// The networks that still hold a value to be written.
    pub fn resolved(&self) -> Result<&List, Refused> {
        let open: Vec<&str> = self
            .networks
            .iter()
            .filter(|n| {
                matches!(&n.identity, Identity::ChainId { id } if id == TBD)
                    || matches!(&n.identity, Identity::GenesisHash { hash } if hash == TBD)
                    || matches!(&n.trust, Trust::RpcPool { endpoints, .. } if endpoints.iter().any(|e| e == TBD))
            })
            .map(|n| n.network.as_str())
            .collect();
        if open.is_empty() {
            Ok(self)
        } else {
            refuse(format!(
                "the {} list is a template: {} hold a value still to be written (`rutent-internal` holds them)",
                self.deployment,
                open.join(", ")
            ))
        }
    }

    /// This list with `overlay`'s networks written over it by name: what a template holds as `TBD` is filled from a file
    /// `rutent-internal` keeps (a chain id, the endpoints, the confirmations), which the loader reads at `make` by path. An
    /// overlay network is one the list names, of the same deployment and the same reader; its identity, trust and
    /// confirmations replace the list's, and the result is checked as any list is.
    ///
    /// # Errors
    ///
    /// An overlay of another deployment, one that names a network the list doesn't, or that changes its reader; or a result
    /// that breaks a rule of a list.
    pub fn overlaid(&self, overlay: &List) -> Result<List, Refused> {
        if overlay.deployment != self.deployment {
            return refuse("the overlay is of another deployment than the list");
        }
        if !overlay.deferred.is_empty() {
            return refuse("an overlay holds no deferred networks");
        }
        let mut merged = self.clone();
        for over in &overlay.networks {
            let Some(base) = merged
                .networks
                .iter_mut()
                .find(|n| n.network == over.network)
            else {
                return refuse(format!(
                    "the overlay names {}, which the list doesn't",
                    over.network
                ));
            };
            if base.reader != over.reader {
                return refuse(format!(
                    "the overlay changes {}'s reader, which it can't",
                    over.network
                ));
            }
            // The overlay fills what the template holds as TBD. Where the template pins a value (a chain id, a genesis
            // hash), the overlay's must equal it: an overlay is no way to change which chain a network reads.
            let pinned = match &base.identity {
                Identity::ChainId { id } => id != TBD,
                Identity::GenesisHash { hash } => hash != TBD,
            };
            if pinned && base.identity != over.identity {
                return refuse(format!(
                    "the overlay changes {}'s identity, which the template pins",
                    over.network
                ));
            }
            base.identity = over.identity.clone();
            base.trust = over.trust.clone();
            base.confirmations = over.confirmations;
            // A spelling the overlay names (a token address `rutent-internal` keeps) is written over the list's.
            base.assets.extend(over.assets.clone());
        }
        merged.check()?;
        Ok(merged)
    }

    /// The identities and names `other` shares with this list: none, for the test list and production's.
    pub fn shared_with(&self, other: &List) -> Vec<String> {
        let keys = |list: &List| -> BTreeSet<String> {
            list.networks
                .iter()
                .flat_map(|n| {
                    let identity = match &n.identity {
                        Identity::ChainId { id } => format!("chain:{id}"),
                        Identity::GenesisHash { hash } => format!("genesis:{hash}"),
                    };
                    [format!("name:{}", n.network), identity]
                })
                .filter(|k| !k.ends_with(TBD))
                .collect()
        };
        keys(self).intersection(&keys(other)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENESIS: &str = "0x0000000000000000000000000000000000000000000000000000000000000001";

    fn evm(trust: &str, extra: &str) -> String {
        format!(
            r#"{{"deployment":"test","networks":[{{"network":"n","identity":{{"kind":"chain_id","id":"137"}},
            "reader":{{"name":"r","program":"evm-reader","version":"0.1.0"}},"trust":{trust}{extra}}}]}}"#
        )
    }

    // verifies: REQ-CAT-22, DEC-28
    #[test]
    fn well_formed_lists_load_and_a_light_client_needs_a_genesis_and_an_rpc_pool_a_chain_id() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}"#;
        assert!(List::parse(&evm(pool, r#","confirmations":3"#)).is_ok());
        let light = format!(
            r#"{{"deployment":"test","networks":[{{"network":"k","identity":{{"kind":"genesis_hash","hash":"{GENESIS}"}},
            "reader":{{"name":"r","program":"evm-reader","version":"0.1.0"}},"trust":{{"rule":"light_client"}}}}]}}"#
        );
        assert!(List::parse(&light).is_ok());
        // The wrong rule for the identity.
        assert!(List::parse(&evm(r#"{"rule":"light_client"}"#, "")).is_err());
        assert!(List::parse(&light.replace(r#"{"rule":"light_client"}"#, pool)).is_err());
    }

    // verifies: REQ-CAT-22
    #[test]
    fn rpc_pool_needs_two_https_endpoints_and_a_quorum_within_them_and_a_light_client_no_confirmations()
     {
        let pool = |q: u32, endpoints: &str| {
            format!(r#"{{"rule":"rpc_pool","quorum":{q},"endpoints":{endpoints}}}"#)
        };
        for (trust, why) in [
            (pool(2, r#"["https://a.example"]"#), "one endpoint"),
            (
                pool(1, r#"["https://a.example","https://b.example"]"#),
                "a quorum of one",
            ),
            (
                pool(3, r#"["https://a.example","https://b.example"]"#),
                "a quorum past the pool",
            ),
            (
                pool(
                    2,
                    r#"["https://a.example","https://b.example","https://c.example"]"#,
                ),
                "a quorum short of the pool",
            ),
            (
                pool(2, r#"["http://a.example","https://b.example"]"#),
                "plain http",
            ),
            (
                pool(2, r#"["https://a.example","https://a.example"]"#),
                "one endpoint twice",
            ),
        ] {
            assert!(List::parse(&evm(&trust, "")).is_err(), "{why}");
        }
        let light = format!(
            r#"{{"deployment":"test","networks":[{{"network":"k","identity":{{"kind":"genesis_hash","hash":"{GENESIS}"}},
            "reader":{{"name":"r","program":"evm-reader","version":"0.1.0"}},"trust":{{"rule":"light_client"}},"confirmations":2}}]}}"#
        );
        assert!(List::parse(&light).is_err());
    }

    // verifies: REQ-CAT-22
    #[test]
    fn identity_is_well_formed_and_each_network_and_identity_is_on_the_list_once() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}"#;
        for bad in ["0137", "13x", ""] {
            let text = evm(pool, "").replace("\"137\"", &format!("\"{bad}\""));
            assert!(List::parse(&text).is_err(), "chain id {bad:?}");
        }
        let twice = evm(pool, "").replace(
            r#"}]}"#,
            &format!(
                r#"}},{{"network":"m","identity":{{"kind":"chain_id","id":"137"}},"reader":{{"name":"r","program":"evm-reader","version":"0.1.0"}},"trust":{pool}}}]}}"#
            ),
        );
        assert!(List::parse(&twice).is_err(), "one chain id twice");
        let same_name = twice.replace(r#""network":"m""#, r#""network":"n""#).replace("\"id\":\"137\"},\"reader\":{\"name\":\"r\",\"version\":\"0.1.0\"},\"trust\":{\"rule\":\"rpc_pool\",\"quorum\":2,\"endpoints\":[\"https://a.example\",\"https://b.example\"]}}]}", "\"id\":\"138\"},\"reader\":{\"name\":\"r\",\"version\":\"0.1.0\"},\"trust\":{\"rule\":\"rpc_pool\",\"quorum\":2,\"endpoints\":[\"https://a.example\",\"https://b.example\"]}}]}");
        assert!(List::parse(&same_name).is_err(), "one name twice");
    }

    /// A network's spellings are held to the rules Core's `list_public_network` holds a listing's to, as the list is read
    /// (the clean review of #639): an EVM network's spelling is a lower-case `0x` token address, a Substrate network's an
    /// asset number in decimal, each route asset an identifier named once, no two spelled alike.
    // verifies: REQ-CAT-22, DEC-28
    #[test]
    fn a_networks_spellings_are_held_to_the_listings_rules_as_the_list_is_read() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}"#;
        let token = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let spelled = |assets: &str| evm(pool, &format!(r#","assets":{assets}"#));
        let list = List::parse(&spelled(&format!(r#"{{"USDC":"{token}"}}"#))).expect("spelled");
        assert_eq!(list.networks[0].assets["USDC"], token);
        assert!(
            List::parse(&evm(pool, "")).expect("none").networks[0]
                .assets
                .is_empty()
        );
        let other = "0x1111111111111111111111111111111111111111";
        for (assets, why) in [
            (
                format!(r#"{{"USDC":"{token}","USDC":"{other}"}}"#),
                "one route asset twice",
            ),
            (
                format!(r#"{{"USDC":"{token}","USDT":"{token}"}}"#),
                "two alike",
            ),
            (
                format!(
                    r#"{{"USDC":"{}"}}"#,
                    token.to_uppercase().replace("0X", "0x")
                ),
                "upper case",
            ),
            (
                r#"{"USDC":"1337"}"#.to_owned(),
                "a number on an EVM network",
            ),
            (
                format!(r#"{{"US DC":"{token}"}}"#),
                "a route asset no identifier",
            ),
            (
                format!(
                    r#"{{"USDC
reason=settled":"{token}"}}"#
                ),
                "a route asset with a line break",
            ),
            (
                format!(r#"{{"USDC":{token:?}, "COP":7}}"#),
                "a spelling no string",
            ),
        ] {
            assert!(List::parse(&spelled(&assets)).is_err(), "{why}");
        }
        let light = |assets: &str| {
            format!(
                r#"{{"deployment":"test","networks":[{{"network":"k","identity":{{"kind":"genesis_hash","hash":"{GENESIS}"}},
                "reader":{{"name":"r","program":"evm-reader","version":"0.1.0"}},"trust":{{"rule":"light_client"}},"assets":{assets}}}]}}"#
            )
        };
        assert!(List::parse(&light(r#"{"USDC":"1337","COP":"0"}"#)).is_ok());
        for bad in [
            format!(r#"{{"USDC":"{token}"}}"#),
            r#"{"USDC":"01337"}"#.to_owned(),
        ] {
            assert!(List::parse(&light(&bad)).is_err(), "{bad}");
        }
    }

    // verifies: REQ-PRT-1
    #[test]
    fn the_checked_in_lists_load_and_the_test_list_and_productions_share_nothing() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../networks");
        let test = List::parse(&std::fs::read_to_string(dir.join("test.json")).unwrap()).unwrap();
        let production =
            List::parse(&std::fs::read_to_string(dir.join("production.json")).unwrap()).unwrap();
        assert_eq!(
            (test.deployment.as_str(), production.deployment.as_str()),
            ("test", "production")
        );
        assert_eq!(test.shared_with(&production), Vec::<String>::new());
        // The test list lists what the test deployment's paths need and is resolved; production's is a template.
        assert!(test.resolved().is_ok());
        let open = production.resolved().unwrap_err().0;
        assert!(open.contains("evm-a") && open.contains("evm-b"), "{open}");
        assert!(!open.contains("kreivo"), "{open}");
        // Kreivo's reader is named in the test list as deferred, and ignored by the listing.
        assert_eq!(test.deferred.len(), 2);
        assert!(
            test.networks
                .iter()
                .all(|n| n.network != test.deferred[0].network)
        );
    }

    // verifies: REQ-PRT-1
    #[test]
    fn an_overlay_fills_a_template_by_name_and_changes_nothing_else() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../networks");
        let production =
            List::parse(&std::fs::read_to_string(dir.join("production.json")).unwrap()).unwrap();
        let overlay = List::parse(
            r#"{"deployment":"production","networks":[
            {"network":"evm-a","identity":{"kind":"chain_id","id":"8453"},"reader":{"name":"evm-reader-a","program":"evm-reader","version":"0.1.0"},
             "trust":{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]},"confirmations":200},
            {"network":"evm-b","identity":{"kind":"chain_id","id":"137"},"reader":{"name":"evm-reader-b","program":"evm-reader","version":"0.1.0"},
             "trust":{"rule":"rpc_pool","quorum":2,"endpoints":["https://c.example","https://d.example"]},"confirmations":20}]}"#,
        )
        .unwrap();
        let filled = production.overlaid(&overlay).unwrap();
        assert!(filled.resolved().is_ok(), "{:?}", filled.resolved());
        assert_eq!(filled.networks.len(), production.networks.len());
        // Another deployment's overlay, a network the list doesn't name, and another reader are refused.
        let mut other = overlay.clone();
        other.deployment = "test".to_owned();
        assert!(production.overlaid(&other).is_err());
        let mut unknown = overlay.clone();
        unknown.networks[0].network = "evm-c".to_owned();
        assert!(production.overlaid(&unknown).is_err());
        let mut reader = overlay.clone();
        reader.networks[0].reader.name = "another-reader".to_owned();
        assert!(production.overlaid(&reader).is_err());
        // A value the template pins is no overlay's to change: evm-a is pinned to Base (8453), and an overlay that gives it
        // Polygon's 137 is refused, naming the network (night review of #569, Medium). Equal to the pin is fine.
        let template_a = production
            .networks
            .iter()
            .find(|n| n.network == "evm-a")
            .unwrap();
        assert!(
            matches!(&template_a.identity, Identity::ChainId { id } if id == "8453"),
            "the production template must pin evm-a to Base"
        );
        let mut moved = overlay.clone();
        let a = moved
            .networks
            .iter_mut()
            .find(|n| n.network == "evm-a")
            .unwrap();
        a.identity = Identity::ChainId {
            id: "137".to_owned(),
        };
        let b = moved
            .networks
            .iter_mut()
            .find(|n| n.network == "evm-b")
            .unwrap();
        b.identity = Identity::ChainId {
            id: "138".to_owned(),
        };
        let refused = production.overlaid(&moved).unwrap_err().0;
        assert!(
            refused.contains("evm-a") && refused.contains("pins"),
            "{refused}"
        );
        // Two networks given one chain id by the overlay are refused as any list is.
        let mut twice = overlay;
        twice.networks[1].identity = twice.networks[0].identity.clone();
        assert!(production.overlaid(&twice).is_err());
    }

    // verifies: REQ-CAT-22, DEC-28
    #[test]
    fn a_reader_serves_one_network_and_runs_a_program_from_the_closed_set() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}"#;
        // Two networks sharing one reader name: the reader host refuses a reader named twice.
        let twice = evm(pool, "").replace(
            r#"}]}"#,
            &format!(
                r#"}},{{"network":"m","identity":{{"kind":"chain_id","id":"138"}},"reader":{{"name":"r","program":"evm-reader","version":"0.1.0"}},"trust":{pool}}}]}}"#
            ),
        );
        let refused = List::parse(&twice).unwrap_err().0;
        assert!(
            refused.contains("reader is named as another network's"),
            "{refused}"
        );
        // Apart, they are fine: the same program, two names.
        let apart = twice.replacen(r#""name":"r""#, r#""name":"r2""#, 1);
        assert!(
            List::parse(&apart).is_ok(),
            "two readers of one program, named apart"
        );
        // The simulated reader: a test list may name it, a production list may not.
        let sim = evm(pool, "").replace(r#""program":"evm-reader""#, r#""program":"sim-reader""#);
        assert!(
            List::parse(&sim).is_ok(),
            "a test list may name the simulated reader"
        );
        let production_sim = sim.replace(r#""deployment":"test""#, r#""deployment":"production""#);
        let refused = List::parse(&production_sim).unwrap_err().0;
        assert!(refused.contains("only a `test` list"), "{refused}");
        // Nor any other program named `sim-...`: a production list never names the simulated reader of Kreivo, however
        // well formed its entry.
        let kreivo = format!(
            r#"{{"deployment":"test","networks":[{{"network":"k","identity":{{"kind":"genesis_hash","hash":"0x{}"}},"reader":{{"name":"r","program":"sim-kreivo-reader","version":"0.1.0","note":"simulated: trusts one local node, checks no proofs"}},"trust":{{"rule":"light_client"}}}}]}}"#,
            "c7".repeat(32)
        );
        let production_kreivo =
            kreivo.replace(r#""deployment":"test""#, r#""deployment":"production""#);
        let refused = List::parse(&production_kreivo).map(|_| ()).unwrap_err().0;
        assert!(refused.contains("only a `test` list"), "{refused}");
        // A test list may name it, saying what it is.
        assert!(List::parse(&kreivo).is_ok(), "{:?}", List::parse(&kreivo));
        let unsaid = kreivo.replace(
            r#","note":"simulated: trusts one local node, checks no proofs""#,
            "",
        );
        assert!(List::parse(&unsaid).is_err(), "a list says what it is");
        // A program outside the set.
        assert!(
            List::parse(
                &evm(pool, "").replace(r#""program":"evm-reader""#, r#""program":"anything""#)
            )
            .is_err()
        );
    }

    // verifies: REQ-CAT-22
    #[test]
    fn rpc_endpoints_are_what_the_reader_contract_takes_and_confirmations_are_at_least_one() {
        let pool = |a: &str| {
            format!(r#"{{"rule":"rpc_pool","quorum":2,"endpoints":["{a}","https://b.example"]}}"#)
        };
        for good in [
            "https://a.example",
            "https://rpc.a.example:8545",
            "https://A.Example",
        ] {
            assert!(List::parse(&evm(&pool(good), "")).is_ok(), "{good}");
        }
        for bad in [
            "https://user@a.example",
            "https://a.example/v1/KEY",
            "https://a.example/",
            "https://a.example?key=1",
            "https://a.example#x",
            "https://127.0.0.1",
            "https://0x7f.0x0.0x0.0x1",
            "https://localhost",
            "https://[::1]",
            "https://a.example:",
            "https://a.example:99999",
            "https://a.example:0",
            "https://a.example:080",
            "https://a..example",
            "http://a.example",
        ] {
            assert!(List::parse(&evm(&pool(bad), "")).is_err(), "{bad}");
        }
        // One host in two spellings is named twice.
        assert!(List::parse(&evm(&pool("https://B.example"), "")).is_err());
        let ok = pool("https://a.example");
        assert!(List::parse(&evm(&ok, r#","confirmations":0"#)).is_err());
        assert!(List::parse(&evm(&ok, r#","confirmations":1"#)).is_ok());
    }

    // verifies: REQ-PRT-1
    #[test]
    fn template_values_are_accepted_in_a_production_list_alone() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["TBD","TBD"]}"#;
        let text = evm(pool, r#","confirmations":20"#).replace("\"137\"", "\"TBD\"");
        assert!(List::parse(&text).is_err(), "a test list holds no TBD");
        assert!(List::parse(&text.replace("\"test\"", "\"production\"")).is_ok());
    }

    // verifies: REQ-PRT-1
    #[test]
    fn a_production_pool_names_its_confirmations_and_the_shipped_list_names_each_chains_depth() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["TBD","TBD"]}"#;
        let production = |extra: &str| evm(pool, extra).replace("\"test\"", "\"production\"");
        // The reader exits 2 without a depth, so a production RPC pool names one, naming the network when it doesn't.
        let missing = List::parse(&production("")).unwrap_err().0;
        assert!(
            missing.contains("network n") && missing.contains("confirmations"),
            "{missing}"
        );
        let zero = List::parse(&production(r#","confirmations":0"#))
            .unwrap_err()
            .0;
        assert!(zero.contains("network n"), "{zero}");
        assert!(List::parse(&production(r#","confirmations":20"#)).is_ok());
        // A test list keeps today's behaviour: the reader's own default applies and the list need not name one.
        let ok = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}"#;
        assert!(List::parse(&evm(ok, "")).is_ok());

        // The shipped production list: Base at 200 blocks and Polygon at 20 (each about 40 s), and Kreivo deferred.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../networks");
        let shipped =
            List::parse(&std::fs::read_to_string(dir.join("production.json")).unwrap()).unwrap();
        let depth = |name: &str| {
            shipped
                .networks
                .iter()
                .find(|n| n.network == name)
                .and_then(|n| n.confirmations)
        };
        assert_eq!(depth("evm-a"), Some(200));
        assert_eq!(depth("evm-b"), Some(20));
        assert!(shipped.networks.iter().all(|n| n.network != "kreivo"));
        assert!(
            shipped
                .deferred
                .iter()
                .any(|d| d.network == "kreivo" && d.reason.contains("deferred"))
        );
        // An overlay that leaves a depth out is refused, as any list is.
        let overlay = r#"{"deployment":"production","networks":[
            {"network":"evm-a","identity":{"kind":"chain_id","id":"8453"},"reader":{"name":"evm-reader-a","program":"evm-reader","version":"0.1.0"},
             "trust":{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}},
            {"network":"evm-b","identity":{"kind":"chain_id","id":"137"},"reader":{"name":"evm-reader-b","program":"evm-reader","version":"0.1.0"},
             "trust":{"rule":"rpc_pool","quorum":2,"endpoints":["https://c.example","https://d.example"]},"confirmations":20}]}"#;
        assert!(List::parse(overlay).is_err(), "evm-a names no depth");
    }

    // verifies: REQ-PRT-1
    #[test]
    fn a_production_pool_is_held_to_its_chains_floor_and_a_chain_with_none_is_refused() {
        let pool = r#"{"rule":"rpc_pool","quorum":2,"endpoints":["https://a.example","https://b.example"]}"#;
        let production = |chain: &str, depth: u32| {
            evm(pool, &format!(r#","confirmations":{depth}"#))
                .replace("\"test\"", "\"production\"")
                .replace("\"137\"", &format!("\"{chain}\""))
        };
        // Base below 200 and Polygon below 20 are refused, naming the network, as the reader host refuses them at start.
        for (chain, below, at) in [("8453", 199, 200), ("137", 19, 20)] {
            let refused = List::parse(&production(chain, below)).unwrap_err().0;
            assert!(
                refused.contains("network n") && refused.contains("floor"),
                "{chain}: {refused}"
            );
            assert!(List::parse(&production(chain, at)).is_ok(), "{chain}");
            assert!(List::parse(&production(chain, at + 1)).is_ok(), "{chain}");
        }
        assert!(List::parse(&production("8453", 5)).is_err());
        // A production EVM chain with no floor is refused until one is chosen.
        let none = List::parse(&production("10", 500)).unwrap_err().0;
        assert!(
            none.contains("network n") && none.contains("no floor"),
            "{none}"
        );
        // A test list keeps today's behaviour: any chain, any depth of at least one.
        assert!(
            List::parse(&evm(pool, r#","confirmations":2"#).replace("\"137\"", "\"8453\"")).is_ok()
        );
        assert!(
            List::parse(&evm(pool, r#","confirmations":2"#).replace("\"137\"", "\"10\"")).is_ok()
        );
    }
}
