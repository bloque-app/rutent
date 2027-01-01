//! Reading finalised blocks and answering movement questions from them (`T-031-02` part 8): the walk over the light
//! client's finalised blocks, the bounded window of decoded transfers it keeps, and the two questions it answers.
//!
//! Only **finalised** blocks are read: the walk starts at the client's finalised head and goes back by parent hashes,
//! and a block's transfers are kept by its hash, so a finalised block is decoded once. The window is the last
//! [`WINDOW`] blocks. Every block read is also appended to the log on disk ([`crate::blocklog`]), which answers for
//! it after it leaves the window and after a restart. A block in neither is unread, and the reader says so rather
//! than answering "no movement" about it:
//! - `movement_status` of a block ahead of all that is held is `block_not_final` (unreadable): the reader reads
//!   nothing it is not sure of, so it does not say "pending" or "unknown" of a block it has not read; of one below all
//!   that is kept it is `outside_window`, and of one missing above that `history_unavailable`.
//! - `movement_of` with a reported transaction that no block held has is `history_unavailable` (unreadable) where
//!   blocks are missing, and `report_not_in_window` where none is; never "no movement". With no report, the fallback's
//!   contract is itself a bounded window, so no match is "no movement", and it searches the window alone.
//!
//! A window is filled [`BUDGET`] blocks at a time, from the head down, and is never holed: a block the client can't
//! give ends the walk, and what was read down to it is kept. Until it is full, a fallback search that finds nothing is
//! `window_filling` (unreadable), as it can't speak for a whole window; nor can it call a match unique.
//!
//! Spellings are refused here, before matching ([`crate::movement`]): an asset that is not a plain decimal number, an
//! address that is not in SS58's canonical spelling for prefix 2, a transaction hash that is not `0x` and 64 lower-case
//! hexadecimal characters.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{Answered, Asked, Movement, Reason, Standing};
use rutent_contracts::router_api::Id;

use crate::address;
use crate::blocklog::{Fault, Log, Logged, Mark};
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
/// read is kept for the next question. An idle refresh ([`IDLE_READ_TIME`]) and the hourly save
/// (`client::DATABASE_TIMEOUT`) may run just ahead of a question, so the three together stay under it.
pub const READ_TIME: Duration = Duration::from_secs(4);

/// The longest an idle refresh (`serve`'s timer) runs: a question that arrives meanwhile waits for it, so it is short.
pub const IDLE_READ_TIME: Duration = Duration::from_secs(1);

/// What the walk takes of one block.
struct Taken {
    number: u64,
    parent: String,
    transfers: Vec<Transfer>,
    /// Whether it was read from the node, and not from the log.
    fetched: bool,
}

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

/// The layouts the reader decodes with, each of a runtime `spec_version`.
pub struct Layouts(Vec<(u32, Layout)>);

impl Layouts {
    /// The layout of runtime `spec_version`.
    pub fn new(spec_version: u32, layout: Layout) -> Self {
        Layouts(vec![(spec_version, layout)])
    }

    /// Adds another runtime's layout.
    pub fn and(mut self, spec_version: u32, layout: Layout) -> Self {
        self.0.push((spec_version, layout));
        self
    }

    /// The layout of runtime `spec_version`, if it is one of these.
    pub fn of(&self, spec_version: u32) -> Option<&Layout> {
        self.0
            .iter()
            .find(|(spec, _)| *spec == spec_version)
            .map(|(_, layout)| layout)
    }
}

/// The decoded window of finalised blocks. The top run reaches the finalised head the last refresh started from, and is
/// extended downwards until it is a full window; when the head runs ahead faster than a refresh reads, the blocks just
/// read form a new top run beside the old window, which they are extended down to meet and then join, so nothing read
/// is thrown away.
pub struct Chain {
    layouts: Arc<Layouts>,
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
    /// The log of the blocks read, on disk.
    blocks: Option<Log>,
    /// The label the log stopped the reader with, and the line that says so.
    stopped: Option<(&'static str, String)>,
    /// The log's top as last sealed, kept for the next save while no log is open.
    carried: Option<Mark>,
    /// Lines for the log that the last answer left.
    log: Vec<String>,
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
            layouts: Arc::new(Layouts::new(spec_version, layout)),
            spec_version,
            window: window.max(1),
            budget: budget.max(1),
            time: READ_TIME,
            segments: Vec::new(),
            by_hash: HashMap::new(),
            head: None,
            blocks: None,
            stopped: None,
            carried: None,
            log: Vec::new(),
        }
    }

    /// The same window with another bound on one refresh's time.
    pub fn with_time(mut self, time: Duration) -> Self {
        self.time = time;
        self
    }

    /// The same window over `log`: every block read is appended to it, and one it holds is taken from it, never read
    /// again.
    pub fn with_log(mut self, log: Log) -> Self {
        self.blocks = Some(log);
        self
    }

    /// The same window, decoding the runtime before the pinned one too.
    pub fn with_previous(self, _layout: Layout, _spec_version: u32) -> Self {
        self
    }

    /// The layouts it decodes with.
    pub fn layouts(&self) -> Arc<Layouts> {
        self.layouts.clone()
    }

    /// The same window, calling a gap long once it is open past `limit`.
    pub fn with_gap_long(self, _limit: Duration) -> Self {
        self
    }

    /// The log, shared with whoever fills it.
    pub fn shared_log(&self) -> Option<Arc<std::sync::Mutex<Log>>> {
        None
    }

    /// Keeps `mark` for the next save while no log is open.
    pub fn carry(&mut self, mark: Option<Mark>) {
        self.carried = mark;
    }

    /// The log's top for the host to seal.
    pub fn mark(&self) -> Option<Mark> {
        match &self.blocks {
            Some(log) => log.mark(),
            None => self.carried.clone(),
        }
    }

    /// Stops the reader with `label`: from now every question is answered unreadable with it, and no block is read.
    pub fn stop(&mut self, label: &'static str, why: &str) {
        let line = format!(
            "{label}: {why}; the reader answers nothing until a person has decided what to do"
        );
        self.log.push(line.clone());
        self.stopped = Some((label, line));
    }

    /// The label the reader is stopped with and the line that says so, if it is.
    pub fn stopped(&self) -> Option<(&'static str, &str)> {
        self.stopped
            .as_ref()
            .map(|(label, line)| (*label, line.as_str()))
    }

    /// Takes a fault of the log: one that stops the reader marks its directory too.
    fn faulted(&mut self, fault: &Fault) {
        let Some(label) = fault.label() else {
            self.log.push(format!("block log: {fault}"));
            return;
        };
        if let Some(Err(e)) = self
            .blocks
            .as_ref()
            .map(|log| Log::stop(log.directory(), fault))
        {
            self.log
                .push(format!("block log: the stop was not marked: {e}"));
        }
        self.stop(label, &fault.to_string());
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

    /// Whether the log holds, joined, the block of this hash, which is block `number` if that is known.
    fn logged(&self, hash: &str, number: Option<u64>) -> bool {
        self.blocks.as_ref().is_some_and(|log| {
            log.number_of(hash, number)
                .is_some_and(|number| log.is_joined(number))
        })
    }

    /// The block at `hash`, which must be block `expected` if that is known: from the log if it holds it joined, else read
    /// from the node, decoded and appended to the log, which compares it with a record it holds.
    fn take(
        &mut self,
        node: &mut impl Node,
        hash: &str,
        expected: Option<u64>,
    ) -> Result<Taken, String> {
        // A block's parent is the one below it: a client that hands back anything else is not read.
        let chained = |number: u64| match expected {
            Some(n) if n != number => Err("the client's blocks are not a chain".to_owned()),
            _ => Ok(()),
        };
        let held = self.blocks.as_ref().map(|log| {
            log.number_of(hash, expected)
                .map_or(Ok(None), |number| log.answerable(number))
        });
        match held {
            Some(Ok(Some(held))) => {
                chained(held.number)?;
                return Ok(Taken {
                    number: held.number,
                    parent: held.parent,
                    transfers: held.transfers,
                    fetched: false,
                });
            }
            Some(Err(fault)) => {
                self.faulted(&fault);
                return Err(format!("the block log: {fault}"));
            }
            _ => {}
        }
        // The layout is the pinned runtime's: a block of another runtime (an upgrade while the reader runs) is not
        // decoded with it, and ends the walk like any block the reader can't read.
        let spec = node.spec_version(hash)?;
        if spec != self.spec_version {
            return Err(format!(
                "a block of runtime spec_version {spec}, not the pinned {}",
                self.spec_version
            ));
        }
        let block: Block = node.block(hash)?;
        chained(block.number)?;
        let layout = self
            .layouts
            .of(spec)
            .ok_or_else(|| format!("no layout of runtime spec_version {spec}"))?;
        let decoded = layout
            .decode(block.number, &block.events, &block.extrinsics)
            .map_err(|e| format!("block {}: {e}", block.number))?;
        let time_ms = self
            .layout
            .time(&block.now, &block.extrinsics)
            .map_err(|e| format!("block {}: {e}", block.number))?;
        let kept = Logged {
            number: block.number,
            hash: hash.to_owned(),
            parent: block.parent,
            spec_version: spec,
            extrinsics: decoded.extrinsics,
            transfers: decoded.transfers,
            time_ms,
        };
        // A block that can't be kept is not read: the walk ends at it, and the next refresh reads it again.
        if let Some(Err(fault)) = self.blocks.as_mut().map(|log| log.append(&kept)) {
            if fault.label().is_none() {
                return Err(format!("block {} not kept: {fault}", kept.number));
            }
            self.faulted(&fault);
            return Err(fault.to_string());
        }
        if let Some(log) = self.blocks.as_mut() {
            self.log.extend(log.take_notes());
        }
        Ok(Taken {
            number: kept.number,
            parent: kept.parent,
            transfers: kept.transfers,
            fetched: true,
        })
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
        if self.stopped.is_some() {
            return Ok(());
        }
        node.bound(Some(until));
        let done = self.refresh_until(node, until);
        node.bound(None);
        // Once a refresh, whatever it came to.
        if let Some(Err(why)) = self.blocks.as_mut().map(Log::sync) {
            self.log.push(format!("block log: not synced: {why}"));
        }
        done
    }

    fn refresh_until(&mut self, node: &mut impl Node, until: Instant) -> Result<(), String> {
        let mut left = self.budget;
        let mut hash = node.finalized_head()?;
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
            if left == 0 && !self.logged(&hash, expected) {
                break;
            }
            if Instant::now() >= until {
                self.log
                    .push("the finalised blocks were read only in part: out of time".to_owned());
                break;
            }
            match self.take(node, &hash, expected) {
                Ok(block) => {
                    left -= u64::from(block.fetched);
                    fresh.push((block.number, hash, block.transfers));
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
            && Instant::now() < until
            && !self.is_full()
            && let Some(top) = self.segments.first()
            && let (Some(next), Some(lowest)) = (top.below.clone(), top.bottom())
            && (left > 0 || self.logged(&next, lowest.checked_sub(1)))
        {
            match self.take(node, &next, lowest.checked_sub(1)) {
                Ok(block) => {
                    left -= u64::from(block.fetched);
                    self.by_hash.insert(next.clone(), block.number);
                    if let Some(top) = self.segments.first_mut() {
                        top.below = (block.number > 0).then(|| block.parent.clone());
                        top.blocks.insert(block.number, (next, block.transfers));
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
        let refreshed = self.refresh(node);
        if let Some((label, _)) = self.stopped {
            return Ok(unreadable(label));
        }
        refreshed.map_err(|why| format!("the finalised blocks could not be read: {why}"))?;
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
                let transfers = match reported {
                    // A report is answered from every block held that has its transaction, however old.
                    Some(r) => match match self.of_transaction(&r.hash) {
                        Ok(held) => held,
                        Err(why) => return Ok(unreadable(why)),
                    } {
                        Some(transfers) => transfers,
                        // No block held has it. Where blocks are missing, it may be in one of them; where none is, it is
                        // not in what the reader holds.
                        None if self.has_gap() => return Ok(unreadable("history_unavailable")),
                        None => return Ok(unreadable("report_not_in_window")),
                    },
                    None => self.transfers(),
                };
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
                // One match is unique only among the blocks read: a second, identical one could lie in a part not yet
                // read. A search that names no transaction is settled, by "none" or by one, only over a full window.
                let settled = matches!(
                    answered,
                    Answered::MovementOf {
                        ambiguous: None,
                        ..
                    }
                );
                match reported {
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

    /// Whether a block that should be held is not: the head is not reached, or there is a gap below it.
    fn has_gap(&self) -> bool {
        !self.is_current()
            || self.segments.len() > 1
            || self.blocks.as_ref().is_some_and(Log::has_gap)
    }

    /// The transfers of the transaction `hash` in the blocks held, in the log or the window; `None` if no block held
    /// has it. `Err` is the label where the log couldn't be read: nothing is said then.
    fn of_transaction(&mut self, hash: &str) -> Result<Option<Vec<Transfer>>, &'static str> {
        match self.blocks.as_ref().map(|log| log.transaction(hash)) {
            Some(Ok(Some(transfers))) => return Ok(Some(transfers)),
            Some(Err(fault)) => return Err(self.unread(&fault)),
            _ => {}
        }
        let mut transfers = self.transfers();
        transfers.retain(|t| t.transaction == hash);
        Ok((!transfers.is_empty()).then_some(transfers))
    }

    /// Takes a fault met while answering, and gives the label to answer with.
    fn unread(&mut self, fault: &Fault) -> &'static str {
        self.faulted(fault);
        fault.label().unwrap_or("history_unavailable")
    }

    /// Where the movement with this id stands: final if a block held has it, unknown if its block is held and has no
    /// such movement.
    fn status(&mut self, movement: &Id) -> Answered {
        let Some((number, _, _)) = parse_id(movement.as_str()) else {
            return unreadable("non_canonical_spelling");
        };
        let logged = match self.blocks.as_ref().map(|log| log.answerable(number)) {
            Some(Ok(held)) => held,
            Some(Err(fault)) => return unreadable(self.unread(&fault)),
            None => None,
        };
        let held = self
            .segments
            .iter()
            .find_map(|segment| segment.blocks.get(&number))
            .map(|(_, transfers)| transfers)
            .or(logged.as_ref().map(|block| &block.transfers));
        let Some(held) = held else {
            let top = self
                .segments
                .first()
                .and_then(Segment::top)
                .max(self.blocks.as_ref().and_then(Log::highest));
            // Below all that is held, and where no file is held back, is outside what is kept.
            let bottom = match &self.blocks {
                Some(log) if log.holds_back() => None,
                Some(log) => log.floor(),
                None => self.segments.last().and_then(Segment::bottom),
            };
            return unreadable(match (top, bottom) {
                (Some(top), _) if number > top => "block_not_final",
                (_, Some(bottom)) if number < bottom => "outside_window",
                _ => "history_unavailable",
            });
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
