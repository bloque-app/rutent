//! An EVM network's reader (`T-031-03`, `DEC-28`, item `reader-answer-trust`): a reader service the reader host runs as a
//! child process, reading its network through a preset pool of RPC endpoints of which at least the quorum must agree.
//!
//! ```text
//! rutent-evm-reader --confirmations <n>
//! ```
//!
//! It names no network and no endpoint: the host's `Start` frame gives it the network's identity (its chain id) and its
//! trust rule (the pool and its quorum), and its one argument gives the network's finality depth, which the operator
//! sets as the public node's `confirmations` and Core holds the reader's declared rules to at start-up. The host makes
//! every call: it sends each JSON-RPC body to every endpoint of the pool and hands the reader a body only where at least
//! the quorum agree on the fields this reader reads, each in its canonical form, whatever else each node's client adds
//! or leaves out (`T-031-10`). The body holds those fields alone: a chain id, block number or transaction count as a
//! quantity; a receipt's status, block number and hash, and each log's address, topics and data in their order; and a
//! log's address, topics, data, transaction hash and `removed` from `eth_getLogs` ([`rutent_reader_host::wire`]). So a
//! question the pool doesn't agree on is unreadable, and the host refuses anything else the reader would answer to it.
//!
//! # Its start-up checks
//!
//! Before it reports its checks, and so before it answers anything:
//!
//! - its depth is given, and at least one block;
//! - its pool names no `wss` endpoint (part 1, `F-015`'s gap 3): the egress layer refuses `wss`, so such an endpoint
//!   would never answer and the quorum would shrink unseen. A listing with one fails its start-up check instead: the
//!   reader never reports its checks, so every question to it, Core's start-up check's included, is unreadable;
//! - the pool agrees on `eth_chainId`, which it reports as the identity it found, for the host to hold to the listing.
//!
//! # This network's rules (`DEC-13`)
//!
//! - **Finality.** A movement is final once its block is `n` blocks deep counting its own, `n` being the depth: the pool
//!   agrees there is a block at height `b + n - 1`, where `b` is the movement's block, and agrees again, after that,
//!   on the same receipt, in the same block. Before that it is pending.
//! - **Reorgs.** A movement can be undone to that depth, and not beyond it.
//! - **A movement** is one ERC-20 `Transfer` log of a successful transaction, by `<transaction hash>:<log index>`, the
//!   log's index among its own transaction's logs (not the block-wide `logIndex`, which changes when a reorg re-includes
//!   the transaction in another block), in decimal. Its destination is the transfer's recipient, its asset the token's contract,
//!   both as lowercase `0x` addresses, and its amount the transferred value in the token's base unit, in decimal.
//!   Its id has one spelling, the hash in lowercase hex, and any other spelling of it is unknown to this reader, never
//!   read as the movement it spells (the review agent's review of `T-031-03`, M1). Anything else is unknown to this
//!   reader. A movement it saw in this run and the pool then no longer has is reorged
//!   out; one it never saw is unknown.
//! - **Matching** a movement to a segment (`T-031-09`). A holding account at a public node is one wallet every order
//!   resting there shares, and anyone can send to it, so its address alone never singles out a segment's transfer.
//!   - By the transaction the segment's provider reported, where `movement_of` names one: the reader reads that
//!     transaction's receipt (`eth_getTransactionReceipt`) and takes, among its own logs, the transfers of the asset to
//!     the address the question says the movement reaches and from the one it leaves, where it names them, of at least
//!     the amount; only the one at the reported log position, where there is one. A dust or stand-in transfer can't
//!     match a hash it isn't.
//!   - Otherwise, the fallback, where the question names both addresses: the transfers of the asset from the sender
//!     to the recipient of exactly the amount in the last [`FALLBACK_WINDOW`] blocks (`eth_getLogs`, filtered by the
//!     token's contract and the two addresses' topics), each named by its transaction's own log index.
//!   - One is the movement; none is `movement: None`; several are the segment's alone to wait on: the answer is
//!     `ambiguous`, naming at most `MOST_CANDIDATES` of them and whether there are more. Depth stays `movement_status`'s.

use std::collections::BTreeSet;
use std::io::{Stdin, Stdout};
use std::process::ExitCode;

use rutent_contracts::provider_role::{NoDetail, PublicTransaction};
use rutent_contracts::reader::{
    Ambiguous, Answered, Asked, ChainId, Depth, Finality, MOST_CANDIDATES, Movement,
    NetworkIdentity, NetworkRules, ReaderAnswer, ReaderQuestion, Reason, ReorgRule, Standing, Tied,
    TrustRule,
};
use rutent_contracts::router_api::{Amount, Id, Version};
use rutent_reader_host::wire::{FromReader, RpcResult, ToReader, read_frame, write_frame};
use serde_json::{Value, json};

/// The topic of an ERC-20 `Transfer(address,address,uint256)` log: the Keccak-256 of that signature.
const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// How many blocks back from the head the fallback looks for a segment's transfer (`T-031-09` (6)): a bounded window,
/// so a question with no reported transaction asks the pool a bounded range of logs.
const FALLBACK_WINDOW: u64 = 10_000;

/// The longest frame the reader takes from the host: an agreed receipt or block, with room.
const MAX_FRAME: usize = 1 << 24;

fn main() -> ExitCode {
    // The jail, from inside, before anything is read: what every reader does first.
    if let Err(e) = rutent_reader_host::jail::confine_reader() {
        eprintln!("rutent-evm-reader: not confined: {e}");
        return ExitCode::from(5);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut wire = Wire {
        input: std::io::stdin(),
        output: std::io::stdout(),
    };
    let Some(ToReader::Start {
        identity,
        trust,
        version,
        ..
    }) = wire.receive()
    else {
        return ExitCode::from(2);
    };
    let depth = match depth_of(&args) {
        Ok(depth) => depth,
        Err(why) => return wire.refuse(why),
    };
    let endpoints = match pool_of(&trust) {
        Ok(endpoints) => endpoints,
        Err(why) => return wire.refuse(why),
    };
    let mut reader = Reader {
        wire,
        endpoints,
        trust,
        depth,
        version,
        call: 0,
        seen: BTreeSet::new(),
    };
    let Some(found) = reader.chain_id() else {
        // The host takes a reader that doesn't report its checks as down, and starts it again.
        return reader.wire.refuse("the pool doesn't agree on its chain id");
    };
    if found != identity {
        reader
            .wire
            .log("the pool's chain id is not the listing's: the host holds it");
    }
    reader.wire.send(&FromReader::Checked {
        identity: found.clone(),
    });
    loop {
        match reader.wire.receive() {
            Some(ToReader::Question { question }) => {
                let answer = reader.answer(&question, &found);
                let body = ReaderAnswer {
                    request: question.request.clone(),
                    network: question.network.clone(),
                    version: reader.version.clone(),
                    asked: question.asked.clone(),
                    answer,
                };
                match serde_json::to_value(&body) {
                    Ok(answer) => reader.wire.send(&FromReader::Answer { answer }),
                    Err(_) => return ExitCode::from(4),
                }
            }
            // The host is shutting down: nothing here is kept between starts.
            None | Some(ToReader::Stop) => return ExitCode::SUCCESS,
            // Anything else here is the host's answer to a call no longer waited on: not the wire.
            Some(_) => return ExitCode::from(4),
        }
    }
}

/// The depth, from `--confirmations <n>`: at least one block.
fn depth_of(args: &[String]) -> Result<Depth, &'static str> {
    // The reading the host's floor and `make`'s list check share (`confirmations.rs`): no other spelling is a depth.
    if !args.iter().any(|a| a == "--confirmations") {
        return Err("no --confirmations: the network's depth is the operator's to give");
    }
    rutent_reader_host::confirmations::depth_in(args)
        .and_then(Depth::new)
        .ok_or("--confirmations is a whole number of blocks, at least one")
}

/// The pool's endpoints, as the trust rule writes them: refused if the rule isn't a pool, or if it names a `wss`
/// endpoint (part 1).
fn pool_of(trust: &TrustRule) -> Result<Vec<String>, &'static str> {
    let TrustRule::RpcPool { endpoints, .. } = trust else {
        return Err("an EVM network is read through a pool of RPC endpoints");
    };
    if endpoints.iter().any(|e| e.as_str().starts_with("wss://")) {
        return Err(
            "the pool names a wss endpoint, which never answers: the listing names https endpoints only",
        );
    }
    Ok(endpoints.iter().map(|e| e.as_str().to_owned()).collect())
}

struct Wire {
    input: Stdin,
    output: Stdout,
}

impl Wire {
    fn send(&mut self, frame: &FromReader) {
        let Ok(bytes) = serde_json::to_vec(frame) else {
            std::process::exit(4);
        };
        if write_frame(&mut self.output.lock(), &bytes).is_err() {
            // The host is gone.
            std::process::exit(0);
        }
    }

    /// The host's next frame, or `None` at the end of the stream. A frame that isn't one ends the reader.
    fn receive(&mut self) -> Option<ToReader> {
        let bytes = read_frame(&mut self.input.lock(), MAX_FRAME).ok()??;
        match serde_json::from_slice(&bytes) {
            Ok(frame) => Some(frame),
            Err(_) => std::process::exit(4),
        }
    }

    fn log(&mut self, line: &str) {
        self.send(&FromReader::Log {
            line: line.to_owned(),
        });
    }

    /// A start-up check failed: says why in the host's log of the reader, and ends without reporting its checks, so
    /// every question to it is unreadable.
    fn refuse(&mut self, why: &str) -> ExitCode {
        self.log(&format!("start-up check failed: {why}"));
        ExitCode::from(2)
    }
}

struct Reader {
    wire: Wire,
    endpoints: Vec<String>,
    trust: TrustRule,
    depth: Depth,
    version: Version,
    call: u64,
    /// The movements it answered pending or final in this run: one the pool then no longer has is reorged out.
    seen: BTreeSet<String>,
}

/// Why there is nothing to read, as a label: the host's, where the pool gave nothing to read.
struct Unread(String);

fn unread(why: &str) -> Unread {
    Unread(why.to_owned())
}

impl Reader {
    /// One JSON-RPC call through the host's pool: the `result` the quorum agreed on, `null` included.
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, Unread> {
        self.call += 1;
        let call = self.call;
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        self.wire.send(&FromReader::Rpc {
            call,
            endpoints: self.endpoints.clone(),
            body: body.to_string(),
        });
        let result = match self.wire.receive() {
            Some(ToReader::Rpc { call: c, result }) if c == call => result,
            _ => std::process::exit(4),
        };
        match result {
            RpcResult::Agreed { body } => {
                let value: Value =
                    serde_json::from_str(&body).map_err(|_| unread("rpc_answer_malformed"))?;
                if value.get("error").is_some() {
                    return Err(unread("rpc_error"));
                }
                value
                    .get("result")
                    .cloned()
                    .ok_or_else(|| unread("rpc_answer_malformed"))
            }
            RpcResult::Unreadable { why } => Err(Unread(why)),
        }
    }

    /// The chain id the pool agrees on.
    fn chain_id(&mut self) -> Option<NetworkIdentity> {
        let value = self.rpc("eth_chainId", json!([])).ok()?;
        let id = quantity(value.as_str()?)?;
        Some(NetworkIdentity::ChainId {
            id: ChainId::new(id.to_string())?,
        })
    }

    fn answer(&mut self, question: &ReaderQuestion, found: &NetworkIdentity) -> Answered {
        let unreadable = |Unread(why): Unread| Answered::Unreadable {
            why: Reason::new(why).unwrap_or_else(|| Reason::new("unreadable").expect("a reason")),
        };
        match &question.asked {
            Asked::NetworkRules(_) => Answered::NetworkRules {
                rules: NetworkRules {
                    identity: found.clone(),
                    finality: Finality::Confirmations { count: self.depth },
                    reorg: ReorgRule::DepthBound { depth: self.depth },
                    trust: self.trust.clone(),
                },
            },
            Asked::MovementStatus { movement } => match self.standing(movement) {
                Ok(standing) => Answered::MovementStatus { standing },
                Err(why) => unreadable(why),
            },
            Asked::MovementOf {
                asset,
                amount,
                to,
                from,
                reported,
                ..
            } => match self.movement_of(
                asset,
                amount,
                (to.as_ref(), from.as_ref()),
                reported.as_ref(),
            ) {
                Ok(Found::Tied(movement)) => Answered::MovementOf {
                    movement,
                    ambiguous: None,
                },
                Ok(Found::Ambiguous(ambiguous)) => Answered::MovementOf {
                    movement: None,
                    ambiguous: Some(ambiguous),
                },
                Err(why) => unreadable(why),
            },
            Asked::TransactionRead { .. } => unreadable(unread("question_not_supported")),
        }
    }

    /// The movement a segment's question ties (`T-031-09`): by the transaction its provider reported, or, with none,
    /// by the fallback. One is tied, none is none, several are named.
    fn movement_of(
        &mut self,
        asset: &Id,
        amount: &Amount,
        (to, from): (Option<&Id>, Option<&Id>),
        reported: Option<&PublicTransaction>,
    ) -> Result<Found, Unread> {
        let addressed = |id: Option<&Id>| id.map(|id| address(id.as_str()));
        let (Some(asset), to, from) = (address(asset.as_str()), addressed(to), addressed(from))
        else {
            return self.on_its_network(Found::Tied(None));
        };
        // An address that isn't one is matched by nothing.
        if to.as_ref().is_some_and(Option::is_none) || from.as_ref().is_some_and(Option::is_none) {
            return self.on_its_network(Found::Tied(None));
        }
        let (to, from) = (to.flatten(), from.flatten());
        let mut found: Vec<(String, Transfer)> = Vec::new();
        match reported {
            Some(reported) => {
                if movement_id(&format!("{}:0", reported.hash)).is_none() {
                    return self.on_its_network(Found::Tied(None));
                }
                let receipt = self.rpc("eth_getTransactionReceipt", json!([reported.hash]))?;
                for (index, transfer) in transfers_in(&receipt) {
                    if reported.log_position.is_some_and(|p| u64::from(p) != index) {
                        continue;
                    }
                    if transfer.asset == asset
                        && to.as_ref().is_none_or(|to| *to == transfer.to)
                        && from.as_ref().is_none_or(|from| *from == transfer.from)
                        && at_least(&transfer.amount, amount.as_str())
                    {
                        found.push((format!("{}:{index}", reported.hash), transfer));
                    }
                }
            }
            None => {
                let (Some(to), Some(from)) = (to, from) else {
                    return self.on_its_network(Found::Tied(None));
                };
                let head = self.rpc("eth_blockNumber", json!([]))?;
                let head = head
                    .as_str()
                    .and_then(quantity)
                    .ok_or_else(|| unread("rpc_answer_malformed"))?;
                let logs = self.rpc(
                    "eth_getLogs",
                    json!([{
                        "address": asset,
                        "topics": [TRANSFER, topic_of(&from), topic_of(&to)],
                        "fromBlock": format!("{:#x}", head.saturating_sub(FALLBACK_WINDOW)),
                        "toBlock": format!("{head:#x}"),
                    }]),
                )?;
                let mut hashes: Vec<String> = Vec::new();
                for log in logs.as_array().into_iter().flatten() {
                    if log["removed"].as_bool() == Some(true)
                        || log["data"].as_str().and_then(decimal).as_deref()
                            != Some(amount.as_str())
                    {
                        continue;
                    }
                    if let Some(hash) = log["transactionHash"].as_str()
                        && !hashes.iter().any(|h| h == hash)
                    {
                        hashes.push(hash.to_owned());
                    }
                }
                // Each transfer named by its transaction's own log index, read from its receipt.
                for hash in hashes {
                    let Some((hash, _)) = movement_id(&format!("{hash}:0")) else {
                        continue;
                    };
                    let receipt = self.rpc("eth_getTransactionReceipt", json!([hash]))?;
                    for (index, transfer) in transfers_in(&receipt) {
                        if transfer.asset == asset
                            && transfer.to == to
                            && transfer.from == from
                            && transfer.amount == amount.as_str()
                        {
                            found.push((format!("{hash}:{index}"), transfer));
                        }
                    }
                }
            }
        }
        Ok(match found.len() {
            0 => Found::Tied(None),
            1 => {
                let (id, transfer) = found.remove(0);
                Found::Tied(Some(Tied {
                    id: Id::new(id).ok_or_else(|| unread("rpc_answer_malformed"))?,
                    destination: Id::new(transfer.to)
                        .ok_or_else(|| unread("rpc_answer_malformed"))?,
                }))
            }
            n => Found::Ambiguous(Ambiguous {
                candidates: found
                    .into_iter()
                    .take(MOST_CANDIDATES)
                    .map(|(id, _)| Id::new(id).ok_or_else(|| unread("rpc_answer_malformed")))
                    .collect::<Result<_, _>>()?,
                more: n > MOST_CANDIDATES,
            }),
        })
    }

    /// `answer`, where the question's own spelling settles it and nothing on the network is read for it: the host takes a
    /// movement's answer only on a call the pool agreed on in the question, so the reader asks the pool its chain id,
    /// the network the answer is about, and answers on that.
    fn on_its_network<T>(&mut self, answer: T) -> Result<T, Unread> {
        self.rpc("eth_chainId", json!([]))?;
        Ok(answer)
    }

    /// Where `movement` stands, by this network's rules.
    fn standing(&mut self, movement: &Id) -> Result<Standing, Unread> {
        let Some((hash, index)) = movement_id(movement.as_str()) else {
            return self.on_its_network(Standing::Unknown(NoDetail {}));
        };
        let receipt = self.rpc("eth_getTransactionReceipt", json!([hash]))?;
        let Some(read) = transfer_in(&receipt, index) else {
            return Ok(self.gone(movement));
        };
        let Some(deep) = read.block.checked_add(u64::from(self.depth.get()) - 1) else {
            return Err(unread("block_out_of_range"));
        };
        let count = self.rpc(
            "eth_getBlockTransactionCountByNumber",
            json!([format!("{deep:#x}")]),
        )?;
        if count.is_null() {
            self.seen.insert(movement.as_str().to_owned());
            return Ok(Standing::Pending(read.movement));
        }
        // The block is deep enough on the pool; the movement must still be in the same block.
        let again = self.rpc("eth_getTransactionReceipt", json!([hash]))?;
        if again != receipt {
            return Err(unread("movement_moved_while_read"));
        }
        self.seen.insert(movement.as_str().to_owned());
        Ok(Standing::Final(read.movement))
    }

    /// A movement the pool doesn't have: reorged out if this run saw it, unknown if it never did.
    fn gone(&mut self, movement: &Id) -> Standing {
        if self.seen.remove(movement.as_str()) {
            Standing::ReorgedOut(NoDetail {})
        } else {
            Standing::Unknown(NoDetail {})
        }
    }
}

/// What a `movement_of` question finds: a movement or none, or several equal candidates.
enum Found {
    Tied(Option<Tied>),
    Ambiguous(Ambiguous),
}

/// One ERC-20 transfer, as a log of a receipt states it: its sender, recipient and token as lowercase `0x` addresses,
/// and its amount in decimal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Transfer {
    from: String,
    to: String,
    asset: String,
    amount: String,
}

/// The ERC-20 transfers among a successful transaction's own logs, each with its index among them: none for no receipt
/// or a failed transaction, and a log removed by a reorg, or one that isn't a transfer with exactly three topics, is
/// none of them.
fn transfers_in(receipt: &Value) -> Vec<(u64, Transfer)> {
    if receipt.is_null() || receipt["status"].as_str() != Some("0x1") {
        return Vec::new();
    }
    receipt["logs"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, log)| Some((u64::try_from(index).ok()?, transfer_of(log)?)))
        .collect()
}

/// The ERC-20 transfer `log` states, or `None`.
fn transfer_of(log: &Value) -> Option<Transfer> {
    if log["removed"].as_bool() == Some(true) {
        return None;
    }
    let topics = log["topics"].as_array()?;
    let [topic, from, to] = topics.as_slice() else {
        return None;
    };
    if !topic.as_str()?.eq_ignore_ascii_case(TRANSFER) {
        return None;
    }
    Some(Transfer {
        from: address_of_topic(from.as_str()?)?,
        to: address_of_topic(to.as_str()?)?,
        asset: address(log["address"].as_str()?)?,
        amount: decimal(log["data"].as_str()?)?,
    })
}

/// Whether the decimal `amount` is at least `least`, both with no leading zeros.
fn at_least(amount: &str, least: &str) -> bool {
    (amount.len(), amount) >= (least.len(), least)
}

/// An address as a 32-byte topic: twelve zero bytes, then the address.
fn topic_of(address: &str) -> String {
    format!("0x{:0>64}", address.trim_start_matches("0x"))
}

/// A transfer read from a receipt: the movement, and the block it is in.
#[derive(Debug, PartialEq, Eq)]
struct Read {
    movement: Movement,
    block: u64,
}

/// The ERC-20 transfer that is log `index` of a successful transaction's own logs, or `None`: no receipt, a failed
/// transaction, no such log, a log removed by a reorg, or a log that isn't a transfer.
fn transfer_in(receipt: &Value, index: u64) -> Option<Read> {
    if receipt.is_null() || receipt["status"].as_str() != Some("0x1") {
        return None;
    }
    let block = quantity(receipt["blockNumber"].as_str()?)?;
    let log = receipt["logs"]
        .as_array()?
        .get(usize::try_from(index).ok()?)?;
    let transfer = transfer_of(log)?;
    Some(Read {
        movement: Movement {
            destination: Id::new(transfer.to)?,
            asset: Id::new(transfer.asset)?,
            amount: Amount::new(transfer.amount)?,
        },
        block,
    })
}

/// A movement's id in its one canonical spelling, `0x<64 lowercase hex>:<log index>`, with no leading zeros in the
/// index: the transaction hash and the index. Any other spelling is no movement of this reader's, so it answers it
/// unknown rather than reading it as the movement it spells: Core keys a movement by its id, and two spellings of one
/// transfer would prove two segments (the review agent's review of `T-031-03`, M1).
fn movement_id(text: &str) -> Option<(String, u64)> {
    let (hash, index) = text.split_once(':')?;
    let hex = hash.strip_prefix("0x")?;
    if hex.len() != 64 || !hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    if index.is_empty()
        || !index.bytes().all(|c| c.is_ascii_digit())
        || (index.len() > 1 && index.starts_with('0'))
    {
        return None;
    }
    Some((hash.to_owned(), index.parse().ok()?))
}

/// A JSON-RPC quantity, `0x` and hex digits, as a number.
fn quantity(text: &str) -> Option<u64> {
    let hex = text.strip_prefix("0x")?;
    if hex.is_empty() || hex.len() > 16 {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// A 20-byte address, as lowercase `0x` text.
fn address(text: &str) -> Option<String> {
    let hex = text.strip_prefix("0x")?;
    (hex.len() == 40 && hex.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("0x{}", hex.to_ascii_lowercase()))
}

/// The address in a 32-byte topic: its last 20 bytes, the first 12 zero.
fn address_of_topic(text: &str) -> Option<String> {
    let hex = text.strip_prefix("0x")?;
    if hex.len() != 64 || !hex[..24].bytes().all(|c| c == b'0') {
        return None;
    }
    address(&format!("0x{}", &hex[24..]))
}

/// A 32-byte word, as `0x` and 64 hex digits, in decimal.
fn decimal(text: &str) -> Option<String> {
    let hex = text.strip_prefix("0x")?;
    if hex.len() != 64 {
        return None;
    }
    // Base 10^9 limbs, least significant first: 256 bits is at most 78 digits.
    let mut limbs: Vec<u64> = vec![0];
    for c in hex.bytes() {
        let digit = u64::from((c as char).to_digit(16)?);
        let mut carry = digit;
        for limb in &mut limbs {
            let v = *limb * 16 + carry;
            *limb = v % 1_000_000_000;
            carry = v / 1_000_000_000;
        }
        if carry > 0 {
            limbs.push(carry);
        }
    }
    let mut text = limbs.last().map(u64::to_string).unwrap_or_default();
    for limb in limbs.iter().rev().skip(1) {
        text.push_str(&format!("{limb:09}"));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(n: &str) -> String {
        format!("0x{n:0>64}")
    }

    // verifies: DEC-13
    #[test]
    fn reads_a_word_in_decimal() {
        assert_eq!(decimal(&word("0")).as_deref(), Some("0"));
        assert_eq!(decimal(&word("f4240")).as_deref(), Some("1000000"));
        assert_eq!(
            decimal(&format!("0x{}", "f".repeat(64))).as_deref(),
            Some("115792089237316195423570985008687907853269984665640564039457584007913129639935")
        );
        assert_eq!(decimal("0x01"), None);
    }

    // verifies: DEC-13
    #[test]
    fn reads_a_movement_id() {
        let hash = format!("0x{}", "ab".repeat(32));
        assert_eq!(movement_id(&format!("{hash}:7")), Some((hash.clone(), 7)));
        // Only its canonical spelling: upper-case hex, an upper-case prefix or a leading zero is no movement.
        assert_eq!(movement_id(&format!("0x{}:7", "AB".repeat(32))), None);
        assert_eq!(movement_id(&format!("0x{}:7", "Ab".repeat(32))), None);
        assert_eq!(movement_id(&format!("0X{}:7", "ab".repeat(32))), None);
        assert_eq!(movement_id(&format!("{hash}:07")), None);
        assert_eq!(movement_id(&format!("{hash}:")), None);
        assert_eq!(movement_id("0x12:1"), None);
    }

    // verifies: DEC-13
    #[test]
    fn reads_only_a_successful_transfer() {
        let token = format!("0x{}", "C".repeat(40));
        let to = word(&"9".repeat(40));
        let receipt = |status: &str, topic: &str| {
            json!({
                "status": status,
                "blockNumber": "0x10",
                "logs": [{
                    "address": token,
                    "logIndex": "0x3",
                    "removed": false,
                    "topics": [topic, word("1"), to],
                    "data": word("64"),
                }],
            })
        };
        // The transaction's first log, whatever its index in the block.
        let read = transfer_in(&receipt("0x1", TRANSFER), 0).expect("a transfer");
        assert_eq!(read.block, 16);
        assert_eq!(
            read.movement.destination.as_str(),
            format!("0x{}", "9".repeat(40))
        );
        assert_eq!(read.movement.asset.as_str(), token.to_ascii_lowercase());
        assert_eq!(read.movement.amount.as_str(), "100");
        assert_eq!(transfer_in(&receipt("0x0", TRANSFER), 0), None);
        assert_eq!(transfer_in(&receipt("0x1", &word("1")), 0), None);
        assert_eq!(transfer_in(&receipt("0x1", TRANSFER), 3), None);
        assert_eq!(transfer_in(&Value::Null, 0), None);
    }

    // verifies: DEC-28
    #[test]
    fn refuses_a_wss_endpoint_and_a_missing_depth() {
        let pool = |endpoints: &[&str]| TrustRule::RpcPool {
            endpoints: endpoints
                .iter()
                .map(|e| rutent_contracts::reader::RpcEndpoint::new(*e).expect("an endpoint"))
                .collect(),
            quorum: 2,
        };
        assert!(pool_of(&pool(&["https://a.example", "https://b.example"])).is_ok());
        assert!(pool_of(&pool(&["https://a.example", "wss://b.example"])).is_err());
        assert!(depth_of(&[]).is_err());
        assert!(depth_of(&["--confirmations".into(), "0".into()]).is_err());
        assert_eq!(
            depth_of(&["--confirmations".into(), "12".into()]).map(Depth::get),
            Ok(12)
        );
    }
}
