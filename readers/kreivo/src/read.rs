//! Reading finalised blocks and answering movement questions from them (`T-031-02` part 8): the walk over the light
//! client's finalised blocks, the bounded window of decoded transfers it keeps, and the three questions it answers.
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
//!   blocks are missing, and `report_not_in_window` where none is; never "no movement". One that a held block has, and
//!   that ties nothing while a block is missing, is `history_unavailable` too. With no report, the fallback's contract
//!   is itself a bounded window, so no match is "no movement", and it searches the window alone.
//! - `transaction_read` is answered from the log. While a block is missing only one that succeeded is `final`: one
//!   that failed, and one the log does not hold, are `history_unavailable`, never `not_seen`.
//!
//! Where one of these is `history_unavailable`, it is `history_gap_long` once the log has lacked blocks for long
//! ([`GAP_LONG`]).
//!
//! A window is filled [`BUDGET`] blocks at a time, from the head down, and is never holed: a block the client can't
//! give ends the walk, and what was read down to it is kept. Until it is full, a fallback search that finds nothing is
//! `window_filling` (unreadable), as it can't speak for a whole window; nor can it call a match unique.
//!
//! Spellings are refused here, before matching ([`crate::movement`]): an asset that is not a plain decimal number, an
//! address that is not in SS58's canonical spelling for prefix 2, a transaction hash that is not `0x` and 64 lower-case
//! hexadecimal characters.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Answered, Asked, ChainHash, DispatchErrorBytes, MOST_TRANSFERS, Movement, Outcome,
    ReadTransfer, Reading, Reason, Standing,
};
use rutent_contracts::router_api::Id;

use crate::address;
use crate::blocklog::{Extrinsic, Fault, Log, Logged, Mark};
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

/// How long the log may lack blocks before the reader calls its history gap long.
pub const GAP_LONG: Duration = Duration::from_secs(3600);

/// The file, in the log's directory, that holds when the gap open now was first seen, in seconds since the epoch.
const GAP_SINCE: &str = "gap.since";

/// What a test has the filler do where it may: between two takings of the log's lock by the thread that answers.
#[cfg(test)]
mod released {
    use std::cell::RefCell;

    thread_local! {
        pub static NEXT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Runs what is set, once.
    pub fn run() {
        if let Some(next) = NEXT.with(|n| n.borrow_mut().take()) {
            next();
        }
    }
}

fn locked(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(|e| e.into_inner())
}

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
    /// The block whose state's runtime was read last, and its `spec_version`.
    last_runtime: Option<(String, u32)>,
    /// The log of the blocks read, on disk.
    blocks: Option<Arc<Mutex<Log>>>,
    /// How long the log may lack blocks before the gap is long, and since when it has, in seconds since the epoch.
    gap_long: Duration,
    gap_since: Option<u64>,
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
            last_runtime: None,
            blocks: None,
            gap_long: GAP_LONG,
            gap_since: None,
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
        self.gap_since = std::fs::read_to_string(log.directory().join(GAP_SINCE))
            .ok()
            .and_then(|s| s.trim().parse().ok());
        self.blocks = Some(Arc::new(Mutex::new(log)));
        self
    }

    /// The same window, decoding the runtime before the pinned one too.
    pub fn with_previous(mut self, layout: Layout, spec_version: u32) -> Self {
        if let Some(layouts) = Arc::get_mut(&mut self.layouts) {
            layouts.0.push((spec_version, layout));
        }
        self
    }

    /// The layouts it decodes with.
    pub fn layouts(&self) -> Arc<Layouts> {
        self.layouts.clone()
    }

    /// The same window, calling a gap long once it is open past `limit`.
    pub fn with_gap_long(mut self, limit: Duration) -> Self {
        self.gap_long = limit;
        self
    }

    /// The log, shared with whoever fills it.
    pub fn shared_log(&self) -> Option<Arc<Mutex<Log>>> {
        self.blocks.clone()
    }

    /// Runs `f` on the log, if one is open.
    fn on_log<R>(&self, f: impl FnOnce(&mut Log) -> R) -> Option<R> {
        let done = self.blocks.as_deref().map(|log| f(&mut locked(log)));
        #[cfg(test)]
        released::run();
        done
    }

    /// Notes since when the log has lacked blocks, and keeps it beside the log.
    fn note_gap(&mut self) {
        let Some((lacks, dir)) = self.on_log(|log| (log.has_gap(), log.directory().to_path_buf()))
        else {
            return;
        };
        let write = |dir: &Path, since: Option<u64>| match since {
            Some(since) => std::fs::write(dir.join(GAP_SINCE), since.to_string()),
            None => std::fs::remove_file(dir.join(GAP_SINCE)),
        };
        match (lacks, self.gap_since) {
            (true, None) => self.gap_since = Some(now()),
            (false, Some(_)) => self.gap_since = None,
            _ => return,
        }
        if let Err(e) = write(&dir, self.gap_since) {
            self.log
                .push(format!("block log: the gap's start not kept: {e}"));
        }
    }

    /// For how long the log has lacked blocks.
    fn gap_age(&self) -> Option<Duration> {
        self.gap_since
            .map(|since| Duration::from_secs(now().saturating_sub(since)))
    }

    /// The label of a question that a block the reader should hold and does not keeps from being answered.
    fn history_label(&self) -> &'static str {
        match self.gap_age() {
            Some(age) if age >= self.gap_long => "history_gap_long",
            _ => "history_unavailable",
        }
    }

    /// The line that says which blocks the history lacks and for how long, while it does.
    pub fn gap_line(&self) -> Option<String> {
        let (lowest, highest) = self.on_log(|log| log.lacking()).flatten()?;
        let age = self.gap_age().unwrap_or_default().as_secs();
        Some(format!(
            "history gap open: blocks {lowest}..{highest}, for {age} s"
        ))
    }

    /// Stops the reader where filling the log found it must.
    fn take_failure(&mut self) {
        if self.stopped.is_none()
            && let Some(fault) = self.on_log(|log| log.failed().cloned()).flatten()
        {
            self.faulted(&fault);
        }
    }

    /// Keeps `mark` for the next save while no log is open.
    pub fn carry(&mut self, mark: Option<Mark>) {
        self.carried = mark;
    }

    /// The log's top for the host to seal.
    pub fn mark(&self) -> Option<Mark> {
        match self.on_log(|log| log.mark()) {
            Some(mark) => mark,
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
        if let Some(Err(e)) = self.on_log(|log| Log::stop(log.directory(), fault)) {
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
        self.on_log(|log| {
            log.number_of(hash, number)
                .is_some_and(|number| log.is_joined(number))
        })
        .unwrap_or(false)
    }

    /// The block at `hash`, which must be block `expected` if that is known: from the log if it holds it joined, else read
    /// from the node, decoded and appended to the log, which compares it with a record it holds.
    /// The `spec_version` of the code in the state of the block `hash`. The last one read is kept: the walk asks for a
    /// block's parent and then for the parent itself.
    fn runtime_after(&mut self, node: &mut impl Node, hash: &str) -> Result<u32, String> {
        if let Some((_, spec)) = self.last_runtime.as_ref().filter(|(at, _)| at == hash) {
            return Ok(*spec);
        }
        let spec = node.spec_version(hash)?;
        self.last_runtime = Some((hash.to_owned(), spec));
        Ok(spec)
    }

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
        let held = self.on_log(|log| {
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
        // A block is decoded with the layout of the runtime that ran it. That is the code in its parent's state, whose
        // `spec_version` the client gives; the record holds the runtime of the code after the block. The two differ at
        // the block that applied an upgrade. A block of a runtime the reader has no layout of is not decoded, and ends
        // the walk like any block it can't read.
        let spec = self.runtime_after(node, hash)?;
        let block: Block = node.block(hash)?;
        chained(block.number)?;
        // The client may not answer for the parent: at the low edge of the window it is a block below the ones it still
        // holds. The block is then, wherever in the walk it is, decoded with the runtime of its own state, which is the
        // one that ran it unless it installed a runtime. One whose events say it did (`System.CodeUpdated`) is not read.
        let ran = match (block.number > 0).then(|| self.runtime_after(node, &block.parent)) {
            Some(Ok(ran)) => ran,
            Some(Err(why)) => {
                // A block that installed a runtime is the one its own state's runtime did not run: it is not kept, and
                // is read again at the next refresh.
                let installs = self
                    .layouts
                    .of(spec)
                    .is_some_and(|layout| layout.installs_runtime(&block.events));
                if installs {
                    return Err(format!(
                        "block {} installed a runtime and the runtime of its parent can't be read ({why}): not kept",
                        block.number
                    ));
                }
                self.log.push(format!(
                    "block {}: the runtime of its parent can't be read ({why}): decoded with its own",
                    block.number
                ));
                spec
            }
            None => spec,
        };
        if self.layouts.of(ran).is_none() {
            return Err(format!(
                "a block of runtime spec_version {ran}, not the pinned {}",
                self.spec_version
            ));
        }
        let layout = self
            .layouts
            .of(ran)
            .ok_or_else(|| format!("no layout of runtime spec_version {ran}"))?;
        let decoded = layout
            .decode(block.number, &block.events, &block.extrinsics)
            .map_err(|e| format!("block {}: {e}", block.number))?;
        if ran != spec {
            self.log.push(format!(
                "block {} applied a runtime upgrade: decoded with the layout of spec_version {ran}, which ran it",
                block.number
            ));
        }
        let time_ms = layout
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
        // The block installed a runtime if another one ran it than its own state holds, or its events say so.
        let installs = ran != spec || layout.installs_runtime(&block.events);
        match self.on_log(|log| log.append_read(&kept, installs)) {
            Some(Err(fault)) if fault.label().is_none() => {
                return Err(format!("block {} not kept: {fault}", kept.number));
            }
            Some(Err(fault)) => {
                self.faulted(&fault);
                return Err(fault.to_string());
            }
            _ => {}
        }
        if let Some(notes) = self.on_log(Log::take_notes) {
            self.log.extend(notes);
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
        self.take_failure();
        if self.stopped.is_some() {
            return Ok(());
        }
        node.bound(Some(until));
        let done = self.refresh_until(node, until);
        node.bound(None);
        // Once a refresh, whatever it came to.
        if let Some(Err(why)) = self.on_log(Log::sync) {
            self.log.push(format!("block log: not synced: {why}"));
        }
        self.note_gap();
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
            // Its hash is of the one spelling the contract takes.
            Asked::TransactionRead { .. } => {}
        }
        let refreshed = self.refresh(node);
        // The filler can find the log in conflict while the refresh runs, and not every answer reads the log after it:
        // taken here, each answer holds as of a moment after its own refresh. This is the one way a question reaches
        // the window or the log: the serving loop calls nothing else, and what answers from them below is private.
        self.take_failure();
        if let Some((label, _)) = self.stopped {
            return Ok(unreadable(label));
        }
        refreshed.map_err(|why| format!("the finalised blocks could not be read: {why}"))?;
        Ok(self.answer_refreshed(asked))
    }

    /// The answer to `asked`, a question whose spelling passed, from what the reader holds now.
    fn answer_refreshed(&mut self, asked: &Asked) -> Answered {
        match asked {
            Asked::MovementStatus { movement } => self.status(movement),
            Asked::MovementOf {
                asset,
                amount,
                to,
                from,
                reported,
                ..
            } => {
                // For a report: whether a block that should be held is not, as of when it was looked for.
                let mut missing = false;
                let transfers = match reported {
                    // A report is answered from every block held that has its transaction, however old.
                    Some(r) => {
                        let held = match self.of_transaction(&r.hash) {
                            Ok((held, lacking)) => {
                                missing = lacking;
                                held
                            }
                            Err(why) => return unreadable(why),
                        };
                        match held {
                            Some(transfers) => transfers,
                            // No block held has it. Where blocks are missing, it may be in one of them; where none is,
                            // it is not in what the reader holds.
                            None if missing => return unreadable(self.history_label()),
                            None => return unreadable("report_not_in_window"),
                        }
                    }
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
                    // A report that ties nothing is not "none" while a block is missing: any extrinsic can be in a
                    // second block, and what it moved there is not known.
                    Some(_)
                        if missing
                            && matches!(answered, Answered::MovementOf { movement: None, .. })
                            && settled =>
                    {
                        unreadable(self.history_label())
                    }
                    _ => answered,
                }
            }
            Asked::NetworkRules(_) => unreadable("not_a_movement_question"),
            Asked::TransactionRead { hash, .. } => self.read_of(hash.as_str()),
        }
    }

    /// What the transaction `hash` did, from the log's record of its block. A hash two extrinsics have is never read;
    /// while a block is missing, one no block held has is not "not seen", and a failure is not final.
    fn read_of(&mut self, hash: &str) -> Answered {
        // One taking of the log: the filler can't close a gap between what was found and what is said to be missing.
        let seen = match self.on_log(|log| log.snapshot(hash)) {
            Some(Ok(seen)) => seen,
            Some(Err(fault)) => return unreadable(self.unread(&fault)),
            // With no log, nothing of an extrinsic is kept.
            None => return unreadable("history_unavailable"),
        };
        let missing = self.window_gap() || seen.has_gap;
        let read = match seen.included.as_slice() {
            [] => match seen.floor.zip(seen.highest) {
                // Told to begin above the highest block held: no block is in the range it would name.
                Some((from, to)) if from > to => return unreadable("read_from_block_not_reached"),
                Some((from, to)) if !missing => Reading::NotSeen { from, to },
                _ => return unreadable(self.history_label()),
            },
            // A block missing may hold the same hash having succeeded.
            [(_, extrinsic)] if extrinsic.error.is_some() && missing => {
                return unreadable(self.history_label());
            }
            [(block, extrinsic)] => match final_reading(block, extrinsic) {
                Ok(read) => read,
                Err(why) => return unreadable(why),
            },
            _ => return unreadable("hash_not_unique"),
        };
        Answered::TransactionRead { read }
    }

    /// Whether the window itself says a block is not held: the head is not reached, or there is a gap below it.
    fn window_gap(&self) -> bool {
        !self.is_current() || self.segments.len() > 1
    }

    /// The transfers of the transaction `hash` in the blocks held, in the log or the window, `None` if no block held
    /// has it; and whether a block that should be held is not, both as of one taking of the log. `Err` is the label
    /// where the log couldn't be read: nothing is said then.
    fn of_transaction(
        &mut self,
        hash: &str,
    ) -> Result<(Option<Vec<Transfer>>, bool), &'static str> {
        let seen = match self.on_log(|log| log.snapshot(hash)) {
            Some(Ok(seen)) => Some(seen),
            Some(Err(fault)) => return Err(self.unread(&fault)),
            None => None,
        };
        let missing = self.window_gap() || seen.as_ref().is_some_and(|seen| seen.has_gap);
        if let Some(transfers) = seen.and_then(|seen| seen.transfers) {
            return Ok((Some(transfers), missing));
        }
        let mut transfers = self.transfers();
        transfers.retain(|t| t.transaction == hash);
        Ok(((!transfers.is_empty()).then_some(transfers), missing))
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
        let logged = match self.on_log(|log| log.sound().and_then(|()| log.answerable(number))) {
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
                .max(self.on_log(|log| log.highest()).flatten());
            // Below all that is held, and where no file is held back, is outside what is kept.
            let bottom = match self.on_log(|log| (!log.holds_back()).then(|| log.floor()).flatten())
            {
                Some(floor) => floor,
                None => self.segments.last().and_then(Segment::bottom),
            };
            return unreadable(match (top, bottom) {
                (Some(top), _) if number > top => "block_not_final",
                (_, Some(bottom)) if number < bottom => "outside_window",
                _ => self.history_label(),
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

/// The reading of `extrinsic`, which is in `block`.
fn final_reading(block: &Logged, extrinsic: &Extrinsic) -> Result<Reading, &'static str> {
    let outcome = match &extrinsic.error {
        None => Outcome::Succeeded(NoDetail {}),
        Some(error) => {
            let text: String = error.iter().map(|b| format!("{b:02x}")).collect();
            Outcome::Failed {
                error: DispatchErrorBytes::new(format!("0x{text}")).ok_or("error_unspelled")?,
            }
        }
    };
    let transfers: Vec<ReadTransfer> = block
        .transfers
        .iter()
        .filter(|t| parse_id(t.id.as_str()).is_some_and(|(_, index, _)| index == extrinsic.index))
        .map(|t| ReadTransfer {
            id: t.id.clone(),
            position: t.position,
            asset: t.asset.clone(),
            amount: t.amount.clone(),
            from: t.from.clone(),
            to: t.to.clone(),
        })
        .collect();
    if transfers.len() > MOST_TRANSFERS {
        return Err("too_many_transfers");
    }
    Ok(Reading::Final {
        block: block.number,
        block_hash: ChainHash::new(block.hash.clone()).ok_or("block_hash_unspelled")?,
        block_time_ms: block.time_ms,
        index: extrinsic.index,
        outcome,
        transfers,
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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

#[cfg(test)]
mod tests;
