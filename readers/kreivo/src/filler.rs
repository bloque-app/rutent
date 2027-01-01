//! Filling what the log of blocks does not hold, and proving what it holds and has not joined (`DEC-28`).
//!
//! Nothing here asks more of an archive source than to give blocks: each header is checked against a hash already
//! proven, each body against its header's extrinsics root, and `System.Events` and `System.LastRuntimeUpgrade` against
//! its state root. The work starts below the highest joined block whose block below is not, and goes down:
//!
//! - where the block below is held, it is read again **newest first**, following parent hashes, and compared with its
//!   record, which joins it;
//! - where it is missing, **pass 1** keeps the headers' hashes and roots going down in a file until it meets a held
//!   block or the floor, and **pass 2** then reads the blocks oldest first, against those roots.
//!
//! A block of runtime upgrade is decoded with the runtime that ran it (its `LastRuntimeUpgrade`), and its record holds
//! the runtime of the code after it (the child's).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use parity_scale_codec::{Compact, Decode, Encode};
use serde_json::{Value, json};
use smoldot::header::{extrinsics_root, hash_from_scale_encoded_header};
use smoldot::trie::proof_decode::{Config, decode_and_verify_proof};

use crate::blocklog::{Fault, GapMark, Log, Logged};
use crate::client::TIME_KEY;
use crate::events::milliseconds;
use crate::history::{Archive, BODY_MAX, Call, HEADER_MAX, MAX_IN_FLIGHT, PROOF_MAX, Pacer};
use crate::read::Layouts;

mod gap;
use gap::{Entry, GapFile};

/// `System.Events`.
pub const EVENTS_KEY: &str = "0x26aa394eea5630e07c48ae0c9558cef780d41e5e16056765bc8461851072c9d7";
/// `System.LastRuntimeUpgrade`.
pub const UPGRADE_KEY: &str = "0x26aa394eea5630e07c48ae0c9558cef7f9cce9c888469bb1a0dceaa129672ef8";

/// The blocks a step reads for each request that may be in flight. The calls of each kind are made together, so the
/// requests in flight run dry only between kinds.
const STRETCH: usize = 8;

/// The first wait after every source has failed on a block, and the longest.
const BACKOFF: Duration = Duration::from_secs(60);
const BACKOFF_MAX: Duration = Duration::from_secs(600);

/// The most boundary blocks whose headers are kept, so one is not asked twice.
const KNOWN: usize = 64;

/// What one step came to.
#[derive(Debug)]
pub enum Step {
    /// A block was joined, a header kept or a source turned from: there may be more to do at once.
    Progress,
    /// Nothing to fill or prove.
    Idle,
    /// Nothing to do for this long.
    Wait(Duration),
    /// The log stops the reader.
    Stopped(Fault),
}

/// A header proven to be the block of its hash.
#[derive(Debug, Clone)]
struct Header {
    number: u64,
    hash: String,
    parent: String,
    state_root: [u8; 32],
    extrinsics_root: [u8; 32],
}

/// The values of a block's state the reader proves.
#[derive(Debug, Clone)]
struct Proven {
    events: Vec<u8>,
    /// The runtime that ran the block.
    upgrade: u32,
    /// The raw value of `Timestamp.Now`.
    now: Vec<u8>,
}

/// A block of a pass, ready to be taken.
struct Read {
    header: Header,
    proven: Arc<Proven>,
    /// The runtime of the code after the block: what its child ran.
    after: u32,
}

/// A block that couldn't be filled. Its header is proven, and so is its parent, so the reading goes on below it; it is
/// asked for again later.
struct Skipped {
    header: Header,
    /// The runtime that ran it.
    upgrade: u32,
    failed: u32,
    until: Instant,
}

/// Why a step could not go on.
enum Failure {
    /// The source gave nothing that holds up: another is tried, and after all of them, later.
    Source(String),
    /// The reader can't read this block, whatever the source says.
    Unreadable(String),
    /// The log stops the reader.
    Fault(Fault),
    /// A wait: nothing failed.
    Wait,
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Failure::Fault(fault)
    }
}

/// Why a call has no result.
enum Unanswered {
    /// Nothing was sent, or the host asked for a wait: no fault of the source.
    Wait,
    /// The source, or the way to it, failed.
    Failed(String),
}

impl From<Unanswered> for Failure {
    fn from(unanswered: Unanswered) -> Self {
        match unanswered {
            Unanswered::Wait => Failure::Wait,
            Unanswered::Failed(why) => Failure::Source(why),
        }
    }
}

/// `reply` as `check` reads it.
fn checked<T>(
    reply: Result<Value, Unanswered>,
    check: impl FnOnce(&Value) -> Result<T, String>,
) -> Result<T, Failure> {
    check(&reply?).map_err(source)
}

/// The most blocks a step reads, and the child of the highest: what [`Checked`] holds.
const CHECKED: usize = MAX_IN_FLIGHT * STRETCH + 1;

/// The headers and proofs already checked, by block hash: what a wait must not lose. A pause can come before a step
/// has all it needs, so the next one goes on from these instead of asking for them again. The oldest give way.
#[derive(Default)]
struct Checked {
    blocks: HashMap<String, (Option<Header>, Option<Arc<Proven>>)>,
    order: VecDeque<String>,
}

impl Checked {
    fn header(&self, hash: &str) -> Option<Header> {
        self.blocks.get(hash)?.0.clone()
    }

    fn proof(&self, hash: &str) -> Option<Arc<Proven>> {
        self.blocks.get(hash)?.1.clone()
    }

    fn entry(&mut self, hash: &str) -> &mut (Option<Header>, Option<Arc<Proven>>) {
        if !self.blocks.contains_key(hash) {
            if self.order.len() >= CHECKED
                && let Some(oldest) = self.order.pop_front()
            {
                self.blocks.remove(&oldest);
            }
            self.order.push_back(hash.to_owned());
        }
        self.blocks.entry(hash.to_owned()).or_default()
    }
}

/// The filler.
pub struct Filler {
    layouts: Arc<Layouts>,
    pacer: Pacer,
    notes: Vec<String>,
    /// The failures in a row below each block, and when to try again.
    backoff: HashMap<u64, (u32, Instant)>,
    /// The headers and runtimes of blocks at the edges of what was read.
    known: HashMap<u64, (Header, Option<u32>)>,
    /// The blocks that couldn't be filled, by number.
    skipped: BTreeMap<u64, Skipped>,
    checked: Checked,
    gap: Option<GapFile>,
    /// How far each headers file may be believed, by its top: sealed at the start, or written by this process.
    marks: BTreeMap<u64, GapMark>,
    /// The latest time known: the step's, or when the last answer arrived.
    clock: Option<Instant>,
}

fn lock(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(|e| e.into_inner())
}

fn source(why: impl Into<String>) -> Failure {
    Failure::Source(why.into())
}

impl Filler {
    /// A filler decoding with `layouts`, with at most `max_in_flight` requests at once.
    pub fn new(layouts: Arc<Layouts>, max_in_flight: usize) -> Self {
        Filler {
            layouts,
            pacer: Pacer::new(max_in_flight),
            notes: Vec::new(),
            backoff: HashMap::new(),
            known: HashMap::new(),
            skipped: BTreeMap::new(),
            checked: Checked::default(),
            gap: None,
            marks: BTreeMap::new(),
            clock: None,
        }
    }

    /// The requests that may be in flight now.
    pub fn in_flight(&self) -> usize {
        self.pacer.limit()
    }

    /// The lines for the reader's log that stepping left, taken.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Does a bounded piece of the work over `log`, from `archive`, at `now`.
    pub fn step(&mut self, log: &Mutex<Log>, archive: &mut dyn Archive, now: Instant) -> Step {
        self.clock = Some(now);
        let (frontier, waiting) = {
            let log = lock(log);
            if let Some(fault) = log.failed() {
                return Step::Stopped(fault.clone());
            }
            // Where there is work below: below a joined block, and below one that couldn't be filled.
            let mut tops = log.frontiers();
            let floor = log.floor().unwrap_or(0);
            tops.extend(
                self.skipped
                    .keys()
                    .copied()
                    .filter(|&n| n > floor && !log.is_joined(n - 1)),
            );
            tops.sort_unstable();
            tops.dedup();
            let ready = tops
                .iter()
                .rev()
                .find(|n| {
                    self.backoff.get(n).is_none_or(|(_, until)| *until <= now)
                        && !self.pending(n.saturating_sub(1), now)
                })
                .copied();
            let waiting = tops
                .iter()
                .filter_map(|n| {
                    let backed = self.backoff.get(n).map(|(_, until)| *until);
                    let skipped = self.skipped.get(&n.saturating_sub(1)).map(|s| s.until);
                    backed.max(skipped)
                })
                .map(|until| until.saturating_duration_since(now))
                .min();
            (ready, waiting)
        };
        let Some(top) = frontier else {
            return waiting.map_or(Step::Idle, Step::Wait);
        };
        if let Some(left) = self.pacer.paused(now) {
            return Step::Wait(left);
        }
        let done = self.below(log, archive, now, top);
        if let Err(e) = lock(log).sync() {
            self.notes.push(format!("block log: not synced: {e}"));
        }
        match done {
            Ok(()) => {
                self.backoff.remove(&top);
                Step::Progress
            }
            Err(Failure::Wait) => {
                let clock = self.clock.unwrap_or(now);
                self.pacer.paused(clock).map_or(Step::Progress, Step::Wait)
            }
            Err(Failure::Fault(fault)) if fault.label().is_some() => {
                let mut log = lock(log);
                if let Err(e) = Log::stop(log.directory(), &fault) {
                    self.notes
                        .push(format!("block log: the stop was not marked: {e}"));
                }
                log.fail(fault.clone());
                Step::Stopped(fault)
            }
            Err(failure) => {
                let (why, sources) = match failure {
                    Failure::Source(why) => {
                        archive.distrust();
                        (why, archive.sources().max(1))
                    }
                    Failure::Unreadable(why) => (why, 1),
                    Failure::Fault(fault) => (fault.to_string(), 1),
                    // Taken above.
                    Failure::Wait => return Step::Progress,
                };
                let failed = self.backoff.get(&top).map_or(0, |(n, _)| *n) + 1;
                self.backoff.insert(
                    top,
                    (failed, retry_at(self.clock.unwrap_or(now), failed, sources)),
                );
                self.notes
                    .push(format!("history below block {top} not read: {why}"));
                Step::Progress
            }
        }
    }

    /// Whether block `number` couldn't be filled and is not to be asked for yet.
    fn pending(&self, number: u64, now: Instant) -> bool {
        self.skipped.get(&number).is_some_and(|s| s.until > now)
    }

    /// Reads below block `top`, which is joined, or couldn't be filled, and whose block below is not joined.
    fn below(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        now: Instant,
        top: u64,
    ) -> Result<(), Failure> {
        let (directory, held, top_hash) = {
            let log = lock(log);
            if let Some(mark) = log.gap_mark() {
                self.marks.entry(mark.top).or_insert(mark);
            }
            (
                log.directory().to_path_buf(),
                log.hash_of(top - 1).is_some(),
                log.hash_of(top)
                    .or_else(|| self.skipped.get(&top).map(|s| s.header.hash.clone())),
            )
        };
        // A gap file of this block is gone on with even once pass 2 has made its blocks held.
        if self.gap.as_ref().is_none_or(|gap| gap.top() != top) {
            self.gap = GapFile::open(&directory, top, self.marks.get(&top), top_hash.as_deref())
                .map_err(|e| Failure::Unreadable(format!("the headers file: {e}")))?;
        }
        if self.gap.is_none() {
            if held {
                return self.verify(log, archive, now, top);
            }
            let header = self.header_of(log, archive, top)?;
            self.gap = Some(
                GapFile::create(&directory, &Entry::of(&header))
                    .map_err(|e| Failure::Unreadable(format!("the headers file: {e}")))?,
            );
        }
        self.keep_mark(log);
        if self.pass_one(log, archive)? {
            self.pass_two(log, archive, now)?;
        }
        Ok(())
    }

    /// Puts the headers file in use under the next seal.
    fn keep_mark(&mut self, log: &Mutex<Log>) {
        if let Some(gap) = &self.gap {
            let mark = gap.mark();
            self.marks.insert(mark.top, mark.clone());
            lock(log).set_gap(Some(mark));
        }
    }

    /// Removes the file of a gap that is filled; the seal goes on covering another, if there is one.
    fn gap_done(&mut self, log: &Mutex<Log>) -> Result<(), Failure> {
        let Some(gap) = self.gap.take() else {
            return Ok(());
        };
        self.marks.remove(&gap.top());
        lock(log).set_gap(self.marks.values().next_back().cloned());
        gap.remove()
            .map_err(|e| Failure::Unreadable(format!("the headers file: {e}")))
    }

    /// The header of held block `number`, proven by the hash its record holds.
    fn header_of(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        number: u64,
    ) -> Result<Header, Failure> {
        let held = lock(log).hash_of(number);
        if held.is_none()
            && let Some(skipped) = self.skipped.get(&number)
        {
            return Ok(skipped.header.clone());
        }
        let hash =
            held.ok_or_else(|| Failure::Unreadable(format!("block {number} is not held")))?;
        if let Some((header, _)) = self.known.get(&number)
            && header.hash == hash
        {
            return Ok(header.clone());
        }
        if let Some(header) = self.checked.header(&hash) {
            return Ok(header);
        }
        let header = checked(
            self.ask(archive, &[header_call(&hash)]).remove(0),
            |value| checked_header(value, number, &hash),
        )?;
        self.know(header.clone(), None);
        Ok(header)
    }

    fn know(&mut self, header: Header, upgrade: Option<u32>) {
        if self.known.len() >= KNOWN {
            self.known.clear();
        }
        self.known.insert(header.number, (header, upgrade));
    }

    /// The runtime that ran block `header`, from what is known or a proof of it.
    fn upgrade_of(&mut self, archive: &mut dyn Archive, header: &Header) -> Result<u32, Failure> {
        if let Some(skipped) = self.skipped.get(&header.number)
            && skipped.header.hash == header.hash
        {
            return Ok(skipped.upgrade);
        }
        if let Some((known, Some(upgrade))) = self.known.get(&header.number)
            && known.hash == header.hash
        {
            return Ok(*upgrade);
        }
        let proven = match self.checked.proof(&header.hash) {
            Some(proven) => proven,
            None => {
                let proven = Arc::new(checked(
                    self.ask(archive, &[proof_call(&header.hash)]).remove(0),
                    |value| checked_proof(value, &header.state_root),
                )?);
                self.checked.entry(&header.hash).1 = Some(proven.clone());
                proven
            }
        };
        self.know(header.clone(), Some(proven.upgrade));
        Ok(proven.upgrade)
    }

    /// Makes `calls`, as many in flight at any time as the pace allows, and gives their results in the calls' order.
    /// Once the pace asks for a wait, nothing more is sent.
    fn ask(&mut self, archive: &mut dyn Archive, calls: &[Call]) -> Vec<Result<Value, Unanswered>> {
        let mut out: Vec<Option<Result<Value, Unanswered>>> = calls.iter().map(|_| None).collect();
        let (mut sent, mut flying) = (0, 0);
        loop {
            while flying < self.pacer.limit()
                && self.clock.is_none_or(|at| self.pacer.paused(at).is_none())
                && let Some(call) = calls.get(sent)
            {
                archive.send(sent, call);
                sent += 1;
                flying += 1;
            }
            let Some((id, reply)) = archive.next() else {
                break;
            };
            flying -= 1;
            self.clock = self.clock.max(Some(reply.at));
            let result = match reply.result {
                Ok(value) => {
                    self.pacer.record(reply.took, reply.at);
                    Ok(value)
                }
                // The host's own refusals for now.
                Err(why) if why == "limit_reached" || why == "reader_behind" => {
                    self.pacer.wait(reply.at);
                    Err(Unanswered::Wait)
                }
                Err(why) => {
                    self.pacer.failed(reply.took, reply.at);
                    Err(Unanswered::Failed(why))
                }
            };
            if let Some(slot) = out.get_mut(id) {
                *slot = Some(result);
            }
        }
        out.into_iter()
            .enumerate()
            .map(|(i, result)| {
                result.unwrap_or_else(|| {
                    Err(if i < sent {
                        Unanswered::Failed("no reply".to_owned())
                    } else {
                        Unanswered::Wait
                    })
                })
            })
            .collect()
    }

    /// The blocks one step reads: enough that the calls of each kind keep the ones in flight sliding.
    fn stretch(&self) -> usize {
        self.pacer.limit() * STRETCH
    }

    /// Reads the held blocks below `top` again, newest first, a stretch of them: each by the parent hash of
    /// the one above, and compared with its record.
    fn verify(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        now: Instant,
        top: u64,
    ) -> Result<(), Failure> {
        let above = self.header_of(log, archive, top)?;
        let mut after = self.upgrade_of(archive, &above)?;
        let numbers: Vec<(u64, String)> = {
            let log = lock(log);
            let floor = log.floor().unwrap_or(0);
            (floor..top)
                .rev()
                .take(self.stretch())
                .map_while(|n| {
                    (!log.is_joined(n))
                        .then(|| log.hash_of(n))
                        .flatten()
                        .map(|hash| (n, hash))
                })
                .collect()
        };
        // The hashes held are the chain's only if each is the parent of the one above.
        // Each is looked up once: keeping an answer may let go of one that was here.
        let kept: Vec<_> = numbers
            .iter()
            .map(|(_, hash)| (self.checked.header(hash), self.checked.proof(hash)))
            .collect();
        let calls: Vec<Call> = numbers
            .iter()
            .zip(&kept)
            .flat_map(|((_, hash), (header, proof))| {
                [
                    header.is_none().then(|| header_call(hash)),
                    proof.is_none().then(|| proof_call(hash)),
                ]
            })
            .flatten()
            .collect();
        let mut replies = self.ask(archive, &calls).into_iter();
        // Every reply is checked and kept, whatever a block above it lacks.
        let mut answers = Vec::new();
        for ((number, hash), (header, proof)) in numbers.iter().zip(kept) {
            let header = match header {
                Some(header) => Ok(header),
                None => {
                    let reply = replies.next().unwrap_or(Err(Unanswered::Wait));
                    checked(reply, |v| checked_header(v, *number, hash))
                }
            };
            if let Ok(header) = &header {
                self.checked.entry(hash).0 = Some(header.clone());
            }
            let proof = match proof {
                Some(proof) => Ok(proof),
                None => {
                    let reply = replies.next().unwrap_or(Err(Unanswered::Wait));
                    // A proof is checked against the header's root: without the header it waits for the next step.
                    match &header {
                        Ok(header) => {
                            checked(reply, |v| checked_proof(v, &header.state_root)).map(Arc::new)
                        }
                        Err(_) => Err(Failure::Wait),
                    }
                }
            };
            if let Ok(proof) = &proof {
                self.checked.entry(hash).1 = Some(proof.clone());
            }
            answers.push((header, proof));
        }
        let mut parent = above.parent;
        let mut read = Vec::new();
        let mut broke = None;
        for ((number, hash), (header, proof)) in numbers.iter().zip(answers) {
            if *hash != parent {
                broke = Some(Failure::Fault(Fault::NotOnChain(*number)));
                break;
            }
            let (header, proven) = match header.and_then(|h| Ok((h, proof?))) {
                Ok(both) => both,
                Err(failure) => {
                    broke = Some(failure);
                    break;
                }
            };
            parent = header.parent.clone();
            let upgrade = proven.upgrade;
            read.push(Read {
                header,
                proven,
                after,
            });
            after = upgrade;
        }
        self.take(log, archive, now, &read)?;
        if let Some(lowest) = read.last() {
            self.know(lowest.header.clone(), Some(lowest.proven.upgrade));
        }
        broke.map_or(Ok(()), Err)
    }

    /// Takes `read` into the log, in their order, up to the first that can't be: with the body of each that needs it.
    fn take(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        now: Instant,
        read: &[Read],
    ) -> Result<(), Failure> {
        let needed: Vec<bool> = read
            .iter()
            .map(|block| {
                self.layouts
                    .of(block.proven.upgrade)
                    .is_some_and(|layout| !layout.needs_no_body(&block.proven.events))
            })
            .collect();
        let calls: Vec<Call> = read
            .iter()
            .zip(&needed)
            .filter(|(_, needed)| **needed)
            .map(|(block, _)| body_call(&block.header.hash))
            .collect();
        let mut bodies = self.ask(archive, &calls).into_iter();
        let (mut distrust, mut waits) = (false, false);
        for (block, needed) in read.iter().zip(needed) {
            let body = needed.then(|| {
                let reply = bodies
                    .next()
                    .unwrap_or_else(|| Err(Unanswered::Failed("no reply".to_owned())));
                checked(reply, |v| checked_body(v, &block.header.extrinsics_root))
            });
            let number = block.header.number;
            let (why, sources) = match self.take_one(log, archive, block, body) {
                Ok(()) => {
                    self.skipped.remove(&number);
                    continue;
                }
                Err(Failure::Source(why)) => {
                    distrust = true;
                    (why, archive.sources().max(1))
                }
                Err(Failure::Unreadable(why)) => (why, 1),
                Err(Failure::Wait) => {
                    waits = true;
                    break;
                }
                Err(fault) => return Err(fault),
            };
            let failed = self.skipped.get(&number).map_or(0, |s| s.failed) + 1;
            self.skipped.insert(
                number,
                Skipped {
                    header: block.header.clone(),
                    upgrade: block.proven.upgrade,
                    failed,
                    until: retry_at(self.clock.unwrap_or(now), failed, sources),
                },
            );
            self.notes.push(format!(
                "history: block {number} not filled, the reading goes on below it: {why}"
            ));
        }
        if distrust {
            archive.distrust();
        }
        if waits { Err(Failure::Wait) } else { Ok(()) }
    }

    /// Takes one block into the log, with its body where it needs one.
    fn take_one(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        block: &Read,
        body: Option<Result<Vec<Vec<u8>>, Failure>>,
    ) -> Result<(), Failure> {
        let body = body.transpose()?;
        let kept = self.decode(block, body.as_deref().unwrap_or(&[]), body.is_some())?;
        let appended = lock(log).append_read(&kept, self.installs(block));
        match appended {
            Ok(()) => Ok(()),
            Err(Fault::Conflict(_)) => self.differs(log, archive, block, body),
            Err(fault) => Err(fault.into()),
        }
    }

    /// Whether the block installed a runtime: its child ran another one, or its events say so.
    fn installs(&self, block: &Read) -> bool {
        block.after != block.proven.upgrade
            || self
                .layouts
                .of(block.proven.upgrade)
                .is_some_and(|layout| layout.installs_runtime(&block.proven.events))
    }

    /// A block that reads another way than its record: never a conflict before its body is read.
    fn differs(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        block: &Read,
        body: Option<Vec<Vec<u8>>>,
    ) -> Result<(), Failure> {
        if body.is_some() {
            return Err(Fault::Conflict(block.header.number).into());
        }
        let body = checked(
            self.ask(archive, &[body_call(&block.header.hash)])
                .remove(0),
            |v| checked_body(v, &block.header.extrinsics_root),
        )?;
        let kept = self.decode(block, &body, true)?;
        Ok(lock(log).append_read(&kept, self.installs(block))?)
    }

    /// The record of `block` as the runtime that ran it reads it; `body` is empty where `with_body` is not, and the
    /// events say nothing of the block is in it.
    fn decode(&self, block: &Read, body: &[Vec<u8>], with_body: bool) -> Result<Logged, Failure> {
        let number = block.header.number;
        let spec = block.proven.upgrade;
        let layout = self.layouts.of(spec).ok_or_else(|| {
            Failure::Unreadable(format!(
                "block {number}: no layout of runtime spec_version {spec}"
            ))
        })?;
        let (extrinsics, transfers) = if with_body {
            let decoded = layout
                .decode(number, &block.proven.events, body)
                .map_err(|e| Failure::Unreadable(format!("block {number}: {e}")))?;
            (decoded.extrinsics, decoded.transfers)
        } else {
            (Vec::new(), Vec::new())
        };
        // The time is the proven one; what the body sets is held to it only where the body was fetched.
        let time_ms = if with_body {
            layout.time(&block.proven.now, body)
        } else {
            milliseconds(&block.proven.now)
        }
        .map_err(|e| Failure::Unreadable(format!("block {number}: {e}")))?;
        Ok(Logged {
            number,
            hash: block.header.hash.clone(),
            parent: block.header.parent.clone(),
            spec_version: block.after,
            extrinsics,
            transfers,
            time_ms,
        })
    }

    /// Goes on down from the lowest header the file holds, by a stretch. `true` once it meets a held
    /// block or the floor.
    fn pass_one(&mut self, log: &Mutex<Log>, archive: &mut dyn Archive) -> Result<bool, Failure> {
        let Some(lowest) = self.gap.as_ref().map(|gap| gap.lowest().clone()) else {
            return Ok(false);
        };
        let numbers: Vec<u64> = {
            let log = lock(log);
            let floor = log.floor().unwrap_or(0);
            let Some(next) = lowest.number.checked_sub(1).filter(|n| *n >= floor) else {
                return Ok(true);
            };
            if let Some(held) = log.hash_of(next) {
                if held != lowest.parent_hash() {
                    return Err(Fault::NotOnChain(next).into());
                }
                return Ok(true);
            }
            (floor..=next)
                .rev()
                .take(self.stretch())
                .take_while(|n| log.hash_of(*n).is_none())
                .collect()
        };
        let by_number = Call {
            method: "chain_getBlockHash",
            params: json!([numbers]),
        };
        let hashes = checked(self.ask(archive, &[by_number]).remove(0), |value| {
            hashes_of(value, numbers.len())
        })?;
        let calls: Vec<Call> = hashes.iter().map(|h| header_call(h)).collect();
        let replies = self.ask(archive, &calls);
        let mut parent = lowest.parent_hash();
        let mut kept = Vec::new();
        let mut broke = None;
        for ((number, hash), reply) in numbers.iter().zip(&hashes).zip(replies) {
            // The chain from above, never the hash by number, is what a header is kept by.
            let header = match checked(reply, |v| checked_header(v, *number, &parent)) {
                Ok(header) if *hash == parent => header,
                Ok(_) => {
                    broke = Some(source(format!("block {number} has another hash by number")));
                    break;
                }
                Err(failure) => {
                    broke = Some(failure);
                    break;
                }
            };
            parent = header.parent.clone();
            kept.push(Entry::of(&header));
        }
        if let Some(gap) = self.gap.as_mut() {
            gap.append(&kept)
                .map_err(|e| Failure::Unreadable(format!("the headers file: {e}")))?;
        }
        self.keep_mark(log);
        broke.map_or(Ok(false), Err)
    }

    /// Reads the file's blocks not yet joined, oldest first, a stretch of them, each with its child for the
    /// runtime of the code after it.
    fn pass_two(
        &mut self,
        log: &Mutex<Log>,
        archive: &mut dyn Archive,
        now: Instant,
    ) -> Result<(), Failure> {
        let Some(gap) = self.gap.as_ref() else {
            return Ok(());
        };
        let entries = gap.entries();
        // From the lowest up; the first entry is the joined block the file began at.
        let mut todo: Vec<Entry> = {
            let log = lock(log);
            entries[1..]
                .iter()
                .rev()
                .skip_while(|e| log.is_joined(e.number) || self.pending(e.number, now))
                .take(self.stretch())
                .cloned()
                .collect()
        };
        let Some(highest) = todo.last().map(|e| e.number) else {
            return self.gap_done(log);
        };
        let child =
            entries[entries.len() - 1 - (highest + 1 - gap.lowest().number) as usize].clone();
        todo.push(child);
        let headers: Vec<Header> = todo.iter().map(Entry::header).collect();
        let (gap_top, gap_bottom) = (gap.top(), gap.lowest().number);
        // The joined block the file began at may be known from the pass that ended at it.
        let child = &headers[headers.len() - 1];
        let known = self
            .known
            .get(&child.number)
            .filter(|(known, _)| child.number == gap_top && known.hash == child.hash)
            .and_then(|(_, upgrade)| *upgrade);
        let wanted = headers.len() - usize::from(known.is_some());
        // Each is looked up once: keeping an answer may let go of one that was here.
        let kept: Vec<_> = headers[..wanted]
            .iter()
            .map(|h| self.checked.proof(&h.hash))
            .collect();
        let calls: Vec<Call> = headers[..wanted]
            .iter()
            .zip(&kept)
            .filter(|(_, proof)| proof.is_none())
            .map(|(h, _)| proof_call(&h.hash))
            .collect();
        let mut replies = self.ask(archive, &calls).into_iter();
        let mut proofs: Vec<Arc<Proven>> = Vec::new();
        let mut broke = None;
        // Every proof that came is checked and kept; those in order are read.
        for (header, proof) in headers[..wanted].iter().zip(kept) {
            let proof = match proof {
                Some(proof) => Ok(proof),
                None => {
                    let reply = replies.next().unwrap_or(Err(Unanswered::Wait));
                    checked(reply, |v| checked_proof(v, &header.state_root)).map(Arc::new)
                }
            };
            match proof {
                Ok(proof) => {
                    self.checked.entry(&header.hash).1 = Some(proof.clone());
                    if broke.is_none() {
                        proofs.push(proof);
                    }
                }
                Err(failure) => {
                    broke.get_or_insert(failure);
                }
            }
        }
        let mut read = Vec::new();
        for (index, proven) in proofs.iter().enumerate().take(headers.len() - 1) {
            let after = match proofs.get(index + 1) {
                Some(child) => Some(child.upgrade),
                None => known.filter(|_| index + 2 == headers.len()),
            };
            let Some(after) = after else {
                break;
            };
            read.push(Read {
                header: headers[index].clone(),
                proven: proven.clone(),
                after,
            });
        }
        if let Some(lowest) = read.first()
            && lowest.header.number == gap_bottom
        {
            self.know(lowest.header.clone(), Some(lowest.proven.upgrade));
        }
        self.take(log, archive, now, &read)?;
        if let Some(broke) = broke {
            return Err(broke);
        }
        if self
            .gap
            .as_ref()
            .is_some_and(|gap| lock(log).is_joined(gap.top() - 1))
        {
            self.gap_done(log)?;
        }
        Ok(())
    }
}

/// When what failed `failed` times in a row is tried again: at once while there is another source to try, then later and
/// later.
fn retry_at(now: Instant, failed: u32, sources: usize) -> Instant {
    match (failed as usize).checked_sub(sources) {
        Some(over) => now + BACKOFF.saturating_mul(1 << over.min(8)).min(BACKOFF_MAX),
        None => now,
    }
}

fn header_call(hash: &str) -> Call {
    Call {
        method: "chain_getHeader",
        params: json!([hash]),
    }
}

fn proof_call(hash: &str) -> Call {
    Call {
        method: "state_getReadProof",
        params: json!([[EVENTS_KEY, UPGRADE_KEY, TIME_KEY], hash]),
    }
}

fn body_call(hash: &str) -> Call {
    Call {
        method: "chain_getBlock",
        params: json!([hash]),
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("0x");
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The bytes of a `0x` hexadecimal string of at most `most` bytes.
fn bytes_of(value: &Value, most: usize) -> Result<Vec<u8>, String> {
    let text = value
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .ok_or("not hexadecimal")?;
    if text.len() > most.saturating_mul(2) {
        return Err("an answer over its size limit".to_owned());
    }
    if text.len() % 2 != 0 {
        return Err("not hexadecimal".to_owned());
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|p| u8::from_str_radix(p, 16).ok())
                .ok_or_else(|| "not hexadecimal".to_owned())
        })
        .collect()
}

fn hash_of(value: &Value) -> Result<[u8; 32], String> {
    bytes_of(value, 32)?
        .try_into()
        .map_err(|_| "not a hash".to_owned())
}

fn hashes_of(value: &Value, expected: usize) -> Result<Vec<String>, String> {
    let list = value
        .as_array()
        .filter(|l| l.len() == expected)
        .ok_or("not the hashes asked for")?;
    list.iter().map(|v| hash_of(v).map(|h| hex(&h))).collect()
}

/// The header an answer gives, if it is block `number` and hashes to `hash`.
fn checked_header(value: &Value, number: u64, hash: &str) -> Result<Header, String> {
    let parent = hash_of(&value["parentHash"])?;
    let state_root = hash_of(&value["stateRoot"])?;
    let extrinsics_root = hash_of(&value["extrinsicsRoot"])?;
    let found = value["number"]
        .as_str()
        .and_then(|n| u64::from_str_radix(n.strip_prefix("0x")?, 16).ok())
        .ok_or("a header without a number")?;
    if found != number {
        return Err(format!("the header is not block {number}"));
    }
    let logs = value["digest"]["logs"]
        .as_array()
        .ok_or("a header without a digest")?;
    let mut scale = parent.to_vec();
    Compact(u32::try_from(number).map_err(|_| "a block number too large")?).encode_to(&mut scale);
    scale.extend(state_root);
    scale.extend(extrinsics_root);
    Compact(u32::try_from(logs.len()).map_err(|_| "too many logs")?).encode_to(&mut scale);
    for log in logs {
        scale.extend(bytes_of(log, HEADER_MAX)?);
        if scale.len() > HEADER_MAX {
            return Err("an answer over its size limit".to_owned());
        }
    }
    if hex(&hash_from_scale_encoded_header(&scale)) != hash {
        return Err(format!("the header of block {number} has another hash"));
    }
    Ok(Header {
        number,
        hash: hash.to_owned(),
        parent: hex(&parent),
        state_root,
        extrinsics_root,
    })
}

/// The events, runtime and time an answer proves under `state_root`. A proof that does not reach them, or proves there are
/// none, is no proof.
fn checked_proof(value: &Value, state_root: &[u8; 32]) -> Result<Proven, String> {
    let nodes = value["proof"].as_array().ok_or("no proof")?;
    let mut total = 0;
    let mut decoded = Vec::with_capacity(nodes.len().min(1024));
    for node in nodes {
        let node = bytes_of(node, PROOF_MAX)?;
        total += node.len();
        if total > PROOF_MAX {
            return Err("an answer over its size limit".to_owned());
        }
        decoded.push(node);
    }
    let proof = decode_and_verify_proof(Config {
        proof: decoded.encode(),
    })
    .map_err(|e| format!("the proof does not read: {e}"))?;
    let value_of = |key: &str| {
        let key = bytes_of(&json!(key), 64)?;
        match proof.storage_value(state_root, &key) {
            Ok(Some((value, _))) => Ok(value.to_vec()),
            Ok(None) => Err("the proof says a value is not there".to_owned()),
            Err(_) => Err("the proof does not reach a value".to_owned()),
        }
    };
    let events = value_of(EVENTS_KEY)?;
    let upgrade = value_of(UPGRADE_KEY)?;
    let upgrade = Compact::<u32>::decode(&mut &upgrade[..])
        .map_err(|_| "the runtime's version does not read")?
        .0;
    let now = value_of(TIME_KEY)?;
    Ok(Proven {
        events,
        upgrade,
        now,
    })
}

/// The extrinsics an answer gives, if they have the header's root.
fn checked_body(value: &Value, root: &[u8; 32]) -> Result<Vec<Vec<u8>>, String> {
    let list = value["block"]["extrinsics"]
        .as_array()
        .ok_or("no such block")?;
    let mut total = 0;
    let mut out = Vec::with_capacity(list.len().min(1024));
    for extrinsic in list {
        let bytes = bytes_of(extrinsic, BODY_MAX)?;
        total += bytes.len();
        if total > BODY_MAX {
            return Err("an answer over its size limit".to_owned());
        }
        out.push(bytes);
    }
    if extrinsics_root(&out) != *root {
        return Err("the body is not the header's".to_owned());
    }
    Ok(out)
}
