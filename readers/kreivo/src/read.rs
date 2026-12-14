//! Reading finalised blocks and answering movement questions from them (`T-031-02` part 8): the walk over the light
//! client's finalised blocks, the bounded window of decoded transfers it keeps, and the two questions it answers.
//!
//! Only **finalised** blocks are read: the walk starts at the client's finalised head and goes back by parent hashes,
//! and a block's transfers are kept by its hash, so a finalised block is decoded once. The window is the last
//! [`WINDOW`] blocks: a light client can't give a block it no longer tracks, so what lies before the window is not
//! readable, and the reader says so rather than answering "no movement" about it:
//! - `movement_status` of a block ahead of the finalised head is `block_not_final` (unreadable): the reader reads
//!   nothing it is not sure of, so it does not say "pending" or "unknown" of a block it has not read; of one before the
//!   window it is `outside_window`.
//! - `movement_of` with a reported transaction that no transfer in the window carries is `report_not_in_window`
//!   (unreadable), never "no movement": the transaction may be older than the window, and a report that is called
//!   false because the reader's memory is short would grade a provider down for nothing. With no report, the
//!   fallback's contract is itself a bounded window, so no match is "no movement".
//!
//! A window is filled [`BUDGET`] blocks at a time, from the head down, and is never holed: a block the client can't
//! give ends the walk, and what was read down to it is kept. Until it is full, a fallback search that finds nothing is
//! `window_filling` (unreadable), as it can't speak for a whole window; nor can it call a match unique.
//!
//! Spellings are refused here, before matching ([`crate::movement`]): an asset that is not a plain decimal number, an
//! address that is not in SS58's canonical spelling for prefix 2, a transaction hash that is not `0x` and 64 lower-case
//! hexadecimal characters.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{Answered, Asked, Movement, Reason, Standing};
use rutent_contracts::router_api::Id;

use crate::address;
use crate::events::Layout;
use crate::movement::{Ask, Transfer, movement_of};
use crate::startup::{Block, Node};

/// How many of the latest finalised blocks the reader keeps decoded and answers from. Under the 256 blocks of state a
/// default full node keeps, which the events of an older block are read from.
pub const WINDOW: u64 = 200;

/// The most blocks one refresh reads: a window not yet filled is filled over several questions, and one question never
/// waits on the whole of it.
pub const BUDGET: u64 = 50;

/// The longest one refresh runs: under the host's hang limit (10 s by default, after which it kills a reader that has
/// not answered), so a cold first question is answered, from what could be read, and not left to be killed. What was
/// read is kept for the next question. An idle refresh ([`IDLE_READ_TIME`]) may run just ahead of a question, so the two
/// together stay under it.
pub const READ_TIME: Duration = Duration::from_secs(4);

/// The longest an idle refresh (`serve`'s timer) runs: a question that arrives meanwhile waits for it, so it is short.
pub const IDLE_READ_TIME: Duration = Duration::from_secs(1);

/// A run of finalised blocks with none missing, and the hash of the one just below it.
struct Segment {
    /// The transfers of each block, by number, with the hash they were read at.
    blocks: BTreeMap<u64, (String, Vec<Transfer>)>,
    /// The hash of the block just below the lowest held, `None` once the run reaches the first block.
    below: Option<String>,
}

impl Segment {
    fn top(&self) -> Option<u64> {
        self.blocks.keys().next_back().copied()
    }
    fn bottom(&self) -> Option<u64> {
        self.blocks.keys().next().copied()
    }
}

/// The decoded window of finalised blocks. The top run reaches the finalised head the last refresh started from, and is
/// extended downwards until it is a full window; when the head runs ahead faster than a refresh reads, the blocks just
/// read form a new top run beside the old window, which they are extended down to meet and then join, so nothing read
/// is thrown away.
pub struct Chain {
    layout: Layout,
    /// The runtime `spec_version` the layout is of: a block of another runtime is never decoded with it.
    spec_version: u32,
    window: u64,
    budget: u64,
    /// How long one refresh may run.
    time: Duration,
    /// The runs of blocks, the top one first, with gaps of blocks not yet read between them.
    segments: Vec<Segment>,
    /// The number of a block held, by hash.
    by_hash: HashMap<String, u64>,
    /// The finalised head the last refresh started from.
    head: Option<String>,
    /// Lines for the log that the last answer left.
    log: Vec<String>,
    /// The finalised head the light client has given, by number and hash: the first it gave, and the highest since.
    /// Only a head that moved past the first counts as the chain advancing (`READER-HEAD-METRIC`).
    first_head: Option<u64>,
    verified: Option<(u64, String)>,
    /// When the verified head last moved up.
    advanced_at: Option<Instant>,
}

/// How long a verified finalised head may stand still before the reader says it is not reading the chain, in seconds.
pub const HEAD_FRESH_FOR: Duration = Duration::from_secs(300);

/// Whether the reader's verified finalised head is moving (`READER-HEAD-METRIC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadState {
    /// No finalised head has been read: the client has given none.
    Unverified,
    /// A head was read, and has never moved past the first one given: a client still at its checkpoint.
    NeverAdvanced,
    /// The head last moved more than [`HEAD_FRESH_FOR`] ago.
    Stale,
    /// The head moved within [`HEAD_FRESH_FOR`].
    Fresh,
}

impl HeadState {
    /// The label a refusal gives for a head that is not fresh; `None` for a fresh one.
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            HeadState::Fresh => None,
            HeadState::Unverified => Some("head_unverified"),
            HeadState::NeverAdvanced => Some("head_unverified"),
            HeadState::Stale => Some("head_stale"),
        }
    }
}

fn unreadable(label: &str) -> Answered {
    Answered::Unreadable {
        why: Reason::new(label).expect("a label is a valid reason"),
    }
}

impl Chain {
    /// An empty window of `window` blocks over the layout of the pinned metadata (of runtime `spec_version`), filled `budget` blocks at a time.
    pub fn new(layout: Layout, spec_version: u32, window: u64, budget: u64) -> Self {
        Self {
            layout,
            spec_version,
            window: window.max(1),
            budget: budget.max(1),
            time: READ_TIME,
            segments: Vec::new(),
            by_hash: HashMap::new(),
            head: None,
            log: Vec::new(),
            first_head: None,
            verified: None,
            advanced_at: None,
        }
    }

    /// Notes the finalised head the client gave: `number` at `hash`, seen at `at`. The first one given is where the
    /// reader started, and moves nothing; a higher one is the chain advancing, and starts the head's age again.
    pub fn note_head(&mut self, number: u64, hash: &str, at: Instant) {
        match &self.verified {
            None => {
                self.first_head = Some(number);
                self.verified = Some((number, hash.to_owned()));
            }
            Some((held, _)) if number > *held => {
                self.verified = Some((number, hash.to_owned()));
                self.advanced_at = Some(at);
            }
            Some(_) => {}
        }
    }

    /// The verified finalised head: its number and hash.
    pub fn verified_head(&self) -> Option<(u64, &str)> {
        self.verified.as_ref().map(|(n, h)| (*n, h.as_str()))
    }

    /// How long ago, at `now`, the verified head last moved up; `None` if it never has.
    pub fn head_age(&self, now: Instant) -> Option<Duration> {
        self.advanced_at.map(|at| now.saturating_duration_since(at))
    }

    /// Whether the verified head is moving, at `now`.
    pub fn head_state(&self, now: Instant) -> HeadState {
        match (&self.verified, self.head_age(now)) {
            (None, _) => HeadState::Unverified,
            (Some(_), None) => HeadState::NeverAdvanced,
            (Some(_), Some(age)) if age > HEAD_FRESH_FOR => HeadState::Stale,
            (Some(_), Some(_)) => HeadState::Fresh,
        }
    }

    /// The same window with another bound on one refresh's time.
    pub fn with_time(mut self, time: Duration) -> Self {
        self.time = time;
        self
    }

    /// The lines for the log that answering left, taken.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Whether the window holds all it is meant to: a full window, or the chain from its first block.
    pub fn is_full(&self) -> bool {
        self.segments.first().is_some_and(|top| {
            top.blocks.len() as u64 >= self.window || top.blocks.contains_key(&0)
        })
    }

    /// One block read at `hash`, which must be block `expected` if that is known, with its transfers decoded.
    fn read(
        &self,
        node: &mut impl Node,
        hash: &str,
        expected: Option<u64>,
    ) -> Result<(Block, Vec<Transfer>), String> {
        // The layout is the pinned runtime's: a block of another runtime (an upgrade while the reader runs) is not
        // decoded with it, and ends the walk like any block the reader can't read.
        let spec = node.spec_version(hash)?;
        if spec != self.spec_version {
            return Err(format!(
                "a block of runtime spec_version {spec}, not the pinned {}",
                self.spec_version
            ));
        }
        let block = node.block(hash)?;
        // A block's parent is the one below it: a client that hands back anything else is not read.
        if expected.is_some_and(|n| n != block.number) {
            return Err("the client's blocks are not a chain".to_owned());
        }
        let transfers = self
            .layout
            .transfers(block.number, &block.events, &block.extrinsics)
            .map_err(|e| format!("block {}: {e}", block.number))?;
        Ok((block, transfers))
    }

    /// Whether the window reaches the finalised head the last refresh started from: a window that stops below it, as
    /// when the client could not give the head's block, is old, and says nothing of what moved since.
    pub fn is_current(&self) -> bool {
        self.head
            .as_ref()
            .is_some_and(|head| self.by_hash.contains_key(head))
    }

    /// Brings the window up to the client's finalised head: reads the blocks it has not read, back from the head until
    /// it meets one it has, then goes on below the lowest it holds until the window is full, reading at most
    /// [`BUDGET`] blocks in all, and drops what has left the window. A block the client can't give, or one that can't
    /// be decoded, ends the walk, and what was read down to it is kept: the window then holds fewer blocks, never a
    /// hole. Fails only where nothing could be read and the window holds nothing.
    ///
    /// The whole refresh, the node's calls included, ends within `READ_TIME`: what is not read by then is read by the
    /// next one.
    pub fn refresh(&mut self, node: &mut impl Node) -> Result<(), String> {
        self.refresh_within(node, self.time)
    }

    /// [`refresh`](Self::refresh) with its own bound on time.
    pub fn refresh_within(&mut self, node: &mut impl Node, time: Duration) -> Result<(), String> {
        let until = Instant::now() + time;
        node.bound(Some(until));
        let done = self.refresh_until(node, until);
        node.bound(None);
        done
    }

    fn refresh_until(&mut self, node: &mut impl Node, until: Instant) -> Result<(), String> {
        let mut left = self.budget;
        let mut hash = node.finalized_head()?;
        let hash0 = hash.clone();
        self.head = Some(hash.clone());
        let mut fresh: Vec<(u64, String, Vec<Transfer>)> = Vec::new();
        let mut expected: Option<u64> = None;
        let mut below: Option<String> = None;
        let mut joined = false;
        let mut stopped: Option<String> = None;
        // From the head down to the highest block already held.
        while (fresh.len() as u64) < self.window {
            if self.by_hash.contains_key(&hash) {
                joined = true;
                break;
            }
            if left == 0 {
                break;
            }
            if Instant::now() >= until {
                self.log
                    .push("the finalised blocks were read only in part: out of time".to_owned());
                break;
            }
            match self.read(node, &hash, expected) {
                Ok((block, transfers)) => {
                    left -= 1;
                    fresh.push((block.number, hash, transfers));
                    if block.number == 0 {
                        below = None;
                        break;
                    }
                    expected = Some(block.number - 1);
                    hash = block.parent;
                    below = Some(hash.clone());
                }
                Err(why) => {
                    stopped = Some(why);
                    break;
                }
            }
        }
        if stopped.is_some() && fresh.is_empty() && self.segments.is_empty() {
            return Err(stopped.unwrap_or_default());
        }
        if !fresh.is_empty() {
            for (number, hash, _) in &fresh {
                self.by_hash.insert(hash.clone(), *number);
            }
            let blocks = fresh
                .into_iter()
                .map(|(number, hash, transfers)| (number, (hash, transfers)));
            match self.segments.first_mut() {
                // The walk met the top of the highest run held: the blocks read are that run's new top.
                Some(top) if joined => top.blocks.extend(blocks),
                // It did not: they are a run of their own, above a gap.
                _ => self.segments.insert(
                    0,
                    Segment {
                        blocks: blocks.collect(),
                        below,
                    },
                ),
            }
            self.join_runs();
        }
        // Extend the top run downwards, until it is a full window or meets the run below it.
        while stopped.is_none()
            && left > 0
            && Instant::now() < until
            && !self.is_full()
            && let Some(top) = self.segments.first()
            && let (Some(next), Some(lowest)) = (top.below.clone(), top.bottom())
        {
            match self.read(node, &next, lowest.checked_sub(1)) {
                Ok((block, transfers)) => {
                    left -= 1;
                    self.by_hash.insert(next.clone(), block.number);
                    if let Some(top) = self.segments.first_mut() {
                        top.below = (block.number > 0).then(|| block.parent.clone());
                        top.blocks.insert(block.number, (next, transfers));
                    }
                    self.join_runs();
                }
                Err(why) => stopped = Some(why),
            }
        }
        if let Some(why) = stopped {
            self.log.push(format!(
                "the finalised blocks were read only in part: {why}"
            ));
        }
        self.prune();
        if let Some(number) = self.by_hash.get(&hash0).copied() {
            self.note_head(number, &hash0, Instant::now());
        }
        Ok(())
    }

    /// Joins the top run to the one below it once the block just below the top run is held: the two are then one run.
    fn join_runs(&mut self) {
        while self.segments.len() > 1 {
            let met = self.segments[0]
                .below
                .as_ref()
                .is_some_and(|below| self.by_hash.contains_key(below));
            if !met {
                break;
            }
            let lower = self.segments.remove(1);
            let top = &mut self.segments[0];
            top.blocks.extend(lower.blocks);
            top.below = lower.below;
        }
    }

    /// Drops what has left the window: every block more than `window` below the top, and the runs left empty.
    fn prune(&mut self) {
        let Some(top) = self.segments.first().and_then(Segment::top) else {
            return;
        };
        let floor = (top + 1).saturating_sub(self.window);
        for segment in &mut self.segments {
            let dropped: Vec<u64> = segment.blocks.range(..floor).map(|(n, _)| *n).collect();
            for n in dropped {
                if let Some((hash, _)) = segment.blocks.remove(&n) {
                    self.by_hash.remove(&hash);
                    segment.below = Some(hash);
                }
            }
        }
        self.segments.retain(|segment| !segment.blocks.is_empty());
    }

    /// The window's transfers, in the network's order.
    fn transfers(&self) -> Vec<Transfer> {
        self.segments
            .iter()
            .rev()
            .flat_map(|segment| segment.blocks.values())
            .flat_map(|(_, transfers)| transfers.iter().cloned())
            .collect()
    }

    /// The answer to a movement question, after refreshing the window. Unreadable, with a label, where the question is
    /// not in a canonical spelling or what it asks lies outside the window (a spelling is checked before any block is
    /// read). `Err` is the line for the log where nothing could be read: the caller answers `blocks_unreadable`.
    pub fn answer(&mut self, node: &mut impl Node, asked: &Asked) -> Result<Answered, String> {
        if asked.check().is_err() {
            return Ok(unreadable("invalid_question"));
        }
        match asked {
            Asked::MovementStatus { movement } => {
                if parse_id(movement.as_str()).is_none() {
                    return Ok(unreadable("non_canonical_spelling"));
                }
            }
            Asked::MovementOf {
                asset,
                to,
                from,
                reported,
                ..
            } => {
                let canonical_asset = asset.as_str().parse::<u128>().map(|n| n.to_string());
                let canonical = |a: &Option<Id>| {
                    a.as_ref().is_none_or(|a| {
                        address::canonical(a.as_str()).as_deref() == Some(a.as_str())
                    })
                };
                if canonical_asset.as_deref() != Ok(asset.as_str())
                    || !canonical(to)
                    || !canonical(from)
                    || reported.as_ref().is_some_and(|r| !r.is_canonical())
                {
                    return Ok(unreadable("non_canonical_spelling"));
                }
            }
            Asked::NetworkRules(_) => return Ok(unreadable("not_a_movement_question")),
        }
        self.refresh(node)
            .map_err(|why| format!("the finalised blocks could not be read: {why}"))?;
        Ok(match asked {
            Asked::MovementStatus { movement } => self.status(movement),
            Asked::MovementOf {
                asset,
                amount,
                to,
                from,
                reported,
                ..
            } => {
                let transfers = self.transfers();
                let answered = movement_of(
                    &Ask {
                        asset,
                        amount,
                        to: to.as_ref(),
                        from: from.as_ref(),
                        reported: reported.as_ref(),
                    },
                    &transfers,
                );
                let none = matches!(
                    answered,
                    Answered::MovementOf {
                        movement: None,
                        ambiguous: None
                    }
                );
                // One match is unique only among the blocks read: a second, identical one could lie in a part not yet
                // read. A search that names no transaction is settled, by "none" or by one, only over a full window.
                let settled = none
                    || matches!(
                        answered,
                        Answered::MovementOf {
                            movement: Some(_),
                            ..
                        }
                    );
                match reported {
                    Some(r) if none && !transfers.iter().any(|t| t.transaction == r.hash) => {
                        unreadable("report_not_in_window")
                    }
                    // The fallback speaks for a whole window: one still filling can't say "no movement" nor that a match is
                    // the only one.
                    None if settled && !self.is_full() => unreadable("window_filling"),
                    // Nor can a window that stops below the head.
                    None if settled && !self.is_current() => unreadable("window_behind"),
                    _ => answered,
                }
            }
            Asked::NetworkRules(_) => unreadable("not_a_movement_question"),
        })
    }

    /// Where the movement with this id stands: final if the window holds it, unknown if the block is in the window and
    /// has no such movement.
    fn status(&self, movement: &Id) -> Answered {
        let Some((number, _, _)) = parse_id(movement.as_str()) else {
            return unreadable("non_canonical_spelling");
        };
        let (Some(top), Some(bottom)) = (
            self.segments.first().and_then(Segment::top),
            self.segments.last().and_then(Segment::bottom),
        ) else {
            return unreadable("outside_window");
        };
        if number > top {
            return unreadable("block_not_final");
        }
        if number < bottom {
            return unreadable("outside_window");
        }
        let Some((_, held)) = self
            .segments
            .iter()
            .find_map(|segment| segment.blocks.get(&number))
        else {
            // Between the runs: a block the reader has yet to read, which it can't call unknown.
            return unreadable("window_filling");
        };
        let found = held.iter().find(|t| t.id == *movement);
        let standing = match found {
            None => Standing::Unknown(NoDetail {}),
            Some(t) => match t.destination() {
                Some(destination) => Standing::Final(Movement {
                    destination: destination.clone(),
                    asset: t.asset.clone(),
                    amount: t.amount.clone(),
                }),
                None => return unreadable("movement_without_address"),
            },
        };
        Answered::MovementStatus { standing }
    }
}

/// A movement id's parts, only if the id is in its one canonical spelling ([`crate::movement::movement_id`]).
fn parse_id(id: &str) -> Option<(u64, u32, u32)> {
    let mut parts = id.split('-');
    let block = parts.next()?.parse::<u64>().ok()?;
    let extrinsic = parts.next()?.parse::<u32>().ok()?;
    let event = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || format!("{block}-{extrinsic}-{event}") != id {
        return None;
    }
    Some((block, extrinsic, event))
}
