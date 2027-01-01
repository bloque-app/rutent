//! The light client behind [`crate::startup::Node`] (`T-031-02` part 1): `smoldot-light` started on the pinned specs,
//! with real JSON-RPC limits, asked its start-up questions over JSON-RPC.
//!
//! Kreivo is a parachain, so its heads come from the relay chain: the relay chain (Kusama, with its pinned checkpoint,
//! or the reader's own saved root) is added first, with a JSON-RPC endpoint of its own for its database alone, and
//! Kreivo is added naming it as its only potential relay chain, so it can never be paired with another chain of the
//! same name.

use std::num::NonZero;
use std::time::Duration;

use parity_scale_codec::Decode;
use serde_json::{Value, json};
use smoldot_light::{AddChainConfig, AddChainConfigJsonRpc, ChainId, Client, JsonRpcResponses};

use crate::platform::HostPlatform;
use crate::startup::{Block, Node};

/// The most JSON-RPC requests the client queues for the reader. `aledgent-settle` sets the maximum; the reader asks
/// one question at a time, so a small queue is enough and a flood is refused.
pub const MAX_PENDING_REQUESTS: u32 = 64;

/// The most subscriptions the client allows the reader. The reader follows the chain's finalised head and nothing
/// else.
pub const MAX_SUBSCRIPTIONS: u32 = 8;

/// How long the reader waits for an answer to one question.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the hourly save waits for both chains' exports and the host's seal, together: the serving loop answers no
/// question meanwhile, so it is far less than an ordinary call. The files' writes and syncs come after and are not
/// under this bound. With an idle refresh (1 s) ahead of the save and a question's read (4 s) behind it, that is 8 s of
/// the host's 10 s hang limit, which leaves 2 s for what is not timed.
pub const DATABASE_TIMEOUT: Duration = Duration::from_secs(3);

/// The most bytes of database the reader asks its client for, of each chain: the client trims what it gives to fit,
/// the runtime code first, and the chain information is small.
pub const MAX_DATABASE_BYTES: u64 = 4 << 20;

/// A JSON-RPC 2.0 request.
pub fn request(id: u64, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

/// What a response says of request `id`: `None` if it is not the answer to it (a notification, or another request's
/// answer), else its result or its error's message.
pub fn answer(text: &str, id: u64) -> Option<Result<Value, String>> {
    let value: Value = serde_json::from_str(text).ok()?;
    if value.get("id").and_then(Value::as_u64) != Some(id) {
        return None;
    }
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("an error without a message");
        return Some(Err(message.to_owned()));
    }
    Some(Ok(value.get("result").cloned().unwrap_or(Value::Null)))
}

/// Bytes of a `0x` hexadecimal string, or why it is not one.
pub fn from_hex(text: &str) -> Result<Vec<u8>, String> {
    let digits = text.strip_prefix("0x").ok_or("no 0x prefix")?;
    // Slicing by byte offsets below is only sound on ASCII: a multi-byte character would split.
    if !digits.is_ascii() {
        return Err("not hexadecimal".to_owned());
    }
    if digits.len() % 2 != 0 {
        return Err("an odd number of digits".to_owned());
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| "not hexadecimal".to_owned())
        })
        .collect()
}

/// The storage key of `System.Events`: the two pallet and item names' 128-bit xxHashes, joined.
const EVENTS_KEY: &str = "0x26aa394eea5630e07c48ae0c9558cef780d41e5e16056765bc8461851072c9d7";

/// The storage key of `Timestamp.Now`, made the same way.
const TIME_KEY: &str = "0xf0c365c3cf59d671eb72da0e7a4113c49f1f0515f462cdcf84e0f1d6045dfcbb";

/// The light client, started.
pub struct LightNode {
    client: Client<HostPlatform, ()>,
    chain: ChainId,
    responses: JsonRpcResponses<HostPlatform>,
    relay: ChainId,
    relay_responses: JsonRpcResponses<HostPlatform>,
    /// Whether the relay chain was started from the saved database it was given.
    from_database: bool,
    next: u64,
    /// The instant every call must be answered by, while a bounded read is under way.
    until: Option<std::time::Instant>,
}

impl LightNode {
    /// Starts the light client on the pinned specs. `relay_saved` is a saved relay database that passed the load rule
    /// (`state.rs`), or empty; the client takes it as a root it doesn't check. `saved` is Kreivo's saved peer list and
    /// runtime hint, or empty.
    pub fn start(
        platform: HostPlatform,
        relay_spec: &str,
        kreivo_spec: &str,
        relay_saved: &str,
        saved: &str,
    ) -> Result<Self, String> {
        let said = platform.clone();
        let mut client = Client::new(platform);
        let relay = client
            .add_chain(AddChainConfig {
                user_data: (),
                specification: relay_spec,
                database_content: relay_saved,
                potential_relay_chains: std::iter::empty(),
                json_rpc: AddChainConfigJsonRpc::Enabled {
                    max_pending_requests: NonZero::new(MAX_PENDING_REQUESTS)
                        .expect("a non-zero limit"),
                    max_subscriptions: MAX_SUBSCRIPTIONS,
                },
                statement_protocol_config: None,
            })
            .map_err(|e| format!("the relay chain: {e}"))?;
        // Read before Kreivo is added: only the relay chain's start is asked about.
        let from_database = said.started_from_database();
        let kreivo = client
            .add_chain(AddChainConfig {
                user_data: (),
                specification: kreivo_spec,
                database_content: saved,
                potential_relay_chains: std::iter::once(relay.chain_id),
                json_rpc: AddChainConfigJsonRpc::Enabled {
                    max_pending_requests: NonZero::new(MAX_PENDING_REQUESTS)
                        .expect("a non-zero limit"),
                    max_subscriptions: MAX_SUBSCRIPTIONS,
                },
                statement_protocol_config: None,
            })
            .map_err(|e| format!("kreivo: {e}"))?;
        Ok(Self {
            client,
            from_database,
            chain: kreivo.chain_id,
            responses: kreivo
                .json_rpc_responses
                .ok_or("the client gave no JSON-RPC responses")?,
            relay: relay.chain_id,
            relay_responses: relay
                .json_rpc_responses
                .ok_or("the client gave no JSON-RPC responses for the relay chain")?,
            next: 0,
            until: None,
        })
    }

    /// Asks one question and waits for its answer, up to [`CALL_TIMEOUT`].
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_within(method, params, CALL_TIMEOUT)
    }

    /// [`call`](Self::call) with its own bound.
    fn call_within(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        self.ask_chain(false, method, params, limit)
    }

    /// [`call_within`](Self::call_within) of the relay chain's endpoint (`relay`) or Kreivo's.
    fn ask_chain(
        &mut self,
        relay: bool,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        // Inside a bounded read no call waits past the bound, and none starts after it.
        let limit = match self.until {
            Some(until) => {
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    return Err(format!("{method}: out of time"));
                }
                limit.min(left)
            }
            None => limit,
        };
        self.next += 1;
        let id = self.next;
        let (chain, responses) = if relay {
            (self.relay, &mut self.relay_responses)
        } else {
            (self.chain, &mut self.responses)
        };
        self.client
            .json_rpc_request(request(id, method, params), chain)
            .map_err(|e| format!("{method}: {e}"))?;
        smol::block_on(async {
            let wait = async {
                while let Some(text) = responses.next().await {
                    if let Some(answered) = answer(&text, id) {
                        return answered;
                    }
                }
                Err("the client stopped answering".to_owned())
            };
            let timeout = async {
                smol::Timer::after(limit).await;
                Err(format!("{method}: no answer in time"))
            };
            smol::future::or(wait, timeout).await
        })
    }
}

/// One question to a JSON-RPC node: the method and its parameters, giving the result or why there is none. What
/// [`Node`]'s answers are read from, whichever way the question travels.
pub type Ask<'a> = dyn FnMut(&str, Value) -> Result<Value, String> + 'a;

/// [`Node::genesis_hash`] through `ask`.
pub fn genesis_hash_through(ask: &mut Ask) -> Result<String, String> {
    let hash = ask("chainSpec_v1_genesisHash", json!([]))?;
    hash.as_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "the genesis hash is not a string".to_owned())
}

/// [`Node::metadata`] through `ask`, at the finalised block: the best block can still be dropped.
pub fn metadata_through(ask: &mut Ask) -> Result<Vec<u8>, String> {
    let head = ask("chain_getFinalizedHead", json!([]))?;
    let head = head
        .as_str()
        .ok_or("the finalised head is not a string")?
        .to_owned();
    let metadata = ask("state_getMetadata", json!([head]))?;
    from_hex(metadata.as_str().ok_or("the metadata is not a string")?)
}

/// [`Node::finalized_head`] through `ask`.
pub fn finalized_head_through(ask: &mut Ask) -> Result<String, String> {
    let head = ask("chain_getFinalizedHead", json!([]))?;
    head.as_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "the finalised head is not a string".to_owned())
}

/// [`Node::spec_version`] through `ask`.
pub fn spec_version_through(ask: &mut Ask, hash: &str) -> Result<u32, String> {
    let version = ask("state_getRuntimeVersion", json!([hash]))?;
    version
        .get("specVersion")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| "the runtime version has no spec version".to_owned())
}

/// [`Node::last_runtime_upgrade`] through `ask`.
pub fn last_runtime_upgrade_through(ask: &mut Ask, hash: &str) -> Result<u32, String> {
    let value = ask(
        "state_getStorage",
        json!([crate::filler::UPGRADE_KEY, hash]),
    )?;
    let value = from_hex(
        value
            .as_str()
            .ok_or_else(|| format!("the client has no last runtime upgrade of block {hash}"))?,
    )?;
    parity_scale_codec::Compact::<u32>::decode(&mut &value[..])
        .map(|version| version.0)
        .map_err(|_| "the last runtime upgrade does not read".to_owned())
}

/// [`Node::block`] through `ask`.
pub fn block_through(ask: &mut Ask, hash: &str) -> Result<Block, String> {
    let block = ask("chain_getBlock", json!([hash]))?;
    let block = block
        .get("block")
        .ok_or_else(|| format!("the client has no block {hash}"))?;
    let header = block.get("header").ok_or("a block without a header")?;
    let parent = header
        .get("parentHash")
        .and_then(Value::as_str)
        .ok_or("a header without a parent hash")?
        .to_ascii_lowercase();
    let number = header
        .get("number")
        .and_then(Value::as_str)
        .and_then(|n| u64::from_str_radix(n.strip_prefix("0x")?, 16).ok())
        .ok_or("a header without a number")?;
    let extrinsics = block
        .get("extrinsics")
        .and_then(Value::as_array)
        .ok_or("a block without extrinsics")?
        .iter()
        .map(|e| from_hex(e.as_str().ok_or("an extrinsic is not a string")?))
        .collect::<Result<Vec<_>, _>>()?;
    // `System.Events` and `Timestamp.Now` at that block, in one request, so in one proof. A value that is not given is
    // an error, never an empty block, which would read as "no transfers".
    let read = ask(
        "state_queryStorageAt",
        json!([[EVENTS_KEY, TIME_KEY], hash]),
    )?;
    let read = read
        .get(0)
        .filter(|set| {
            set.get("block")
                .and_then(Value::as_str)
                .is_some_and(|block| block.eq_ignore_ascii_case(hash))
        })
        .and_then(|set| set.get("changes"))
        .and_then(Value::as_array)
        .ok_or_else(|| format!("the client has no state of block {hash}"))?;
    let value = |key: &str, what: &str| {
        let value = read
            .iter()
            .find(|change| {
                change
                    .get(0)
                    .and_then(Value::as_str)
                    .is_some_and(|given| given.eq_ignore_ascii_case(key))
            })
            .and_then(|change| change.get(1))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("the client has no {what} of block {hash}"))?;
        from_hex(value)
    };
    let events = value(EVENTS_KEY, "events")?;
    let now = value(TIME_KEY, "time")?;
    Ok(Block {
        number,
        parent,
        extrinsics,
        events,
        now,
    })
}

impl Node for LightNode {
    fn took_saved_root(&self) -> bool {
        self.from_database
    }

    fn genesis_hash(&mut self) -> Result<String, String> {
        genesis_hash_through(&mut |method, params| self.call(method, params))
    }

    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        metadata_through(&mut |method, params| self.call(method, params))
    }

    fn bound(&mut self, until: Option<std::time::Instant>) {
        self.until = until;
    }

    fn finalized_head(&mut self) -> Result<String, String> {
        finalized_head_through(&mut |method, params| self.call(method, params))
    }

    fn spec_version(&mut self, hash: &str) -> Result<u32, String> {
        spec_version_through(&mut |method, params| self.call(method, params), hash)
    }

    fn last_runtime_upgrade(&mut self, hash: &str) -> Result<u32, String> {
        last_runtime_upgrade_through(&mut |method, params| self.call(method, params), hash)
    }

    fn block(&mut self, hash: &str) -> Result<Block, String> {
        block_through(&mut |method, params| self.call(method, params), hash)
    }

    fn database(&mut self) -> Result<String, String> {
        let database = self.call_within(
            "chainHead_unstable_finalizedDatabase",
            json!([MAX_DATABASE_BYTES]),
            DATABASE_TIMEOUT,
        )?;
        database
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "the database is not a string".to_owned())
    }

    fn relay_database(&mut self) -> Result<String, String> {
        let database = self.ask_chain(
            true,
            "chainHead_unstable_finalizedDatabase",
            json!([MAX_DATABASE_BYTES]),
            DATABASE_TIMEOUT,
        )?;
        database
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "the relay database is not a string".to_owned())
    }
}
