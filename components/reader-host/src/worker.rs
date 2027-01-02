//! One reader's worker: the thread that owns its process, starts it, hands it questions one at a time, makes its
//! egress calls, and restarts it when it crashes, hangs or hits a limit (`T-015-04` parts 2 and 5).
//!
//! Every event reaches the worker on one channel: a question, a frame from the reader's process (read on a thread of
//! its own, bounded), or the process's end. The worker is in one phase at a time:
//!
//! - **starting**: the process runs its start-up checks; every question is unreadable (`checks_not_passed`);
//! - **ready**: the checks passed, and their identity is the configuration's; the next question is handed over;
//! - **asking**: one question is with the reader; the others wait, up to the reader's bound;
//! - **down**: the process ended, hung, hit a limit or failed its checks; every question is unreadable until the host
//!   starts it again.

use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rutent_contracts::module_interface::Identifier;
use rutent_contracts::reader::{
    Answered, NetworkIdentity, ReaderAnswer, ReaderQuestion, TrustRule,
};

use crate::config::{READ_FRAMES, ReaderConfig, WRITE_BYTES, WRITE_FRAMES};
use crate::egress::{Begun, Dialed, ReaderEgress, Relay, Serving};
use crate::host::ReaderState;
use crate::jail;
use crate::keys::{resolve_seal_key, seal_holds, seal_state};
use crate::records::START_UP;
use crate::time::past;
use crate::wire::{
    FromReader, HistoryResult, ReceiveResult, RpcResult, SealResult, ToReader, read_frame,
    write_frame,
};
use rutent_prov::keys::Resolver;

/// The most lines the host keeps of a reader's log.
const LOG_LINES: usize = 256;

/// The longest log line kept, in bytes.
const LOG_LINE: usize = 4096;

/// What the host asks an RPC pool for itself, to hold an EVM reader's reported chain id to the pool's.
const CHAIN_ID: &str = r#"{"jsonrpc":"2.0","id":1,"method":"eth_chainId"}"#;

/// What the worker gives back for a question: the answer's body to sign, or why it is unreadable.
pub(crate) type Reply = Result<ReaderAnswer, &'static str>;

/// Why a question is dropped: its deadline passed, on the host's clock, before the reader was handed it. The host
/// answers it with nothing (`T-015-05`).
pub(crate) const PAST_DEADLINE: &str = "question_past_deadline";

/// What reaches a worker.
pub(crate) enum Event {
    /// A question, and where its reply goes.
    Ask(ReaderQuestion, Sender<Reply>),
    /// A frame from the process of this generation, and its size on the wire.
    Frame(u64, FromReader, usize),
    /// The process of this generation ended its channel, broke it or went over a bound: why.
    Gone(u64, &'static str),
    /// What a light client's connection, opened for the process of this generation, gave: its number, and the bytes
    /// or its end (`T-031-02` part 6).
    Relayed(u64, u64, ReceiveResult),
    /// What an opening the dialing pool took came to, for the reader's call of this number, of this generation: the
    /// answer to the reader is the worker's to send, and the relay is the one the connection will give its bytes to.
    Dialed(u64, u64, Dialed, Relay),
    /// What a history call of the process of this generation came to, for the reader's call of this number.
    History(u64, u64, HistoryResult),
    /// The host is stopping.
    Stop,
}

/// What the host and the worker share about one reader.
#[derive(Debug)]
pub(crate) struct Shared {
    /// Its phase, as the host reports it.
    pub state: Mutex<ReaderState>,
    /// The last lines of its log.
    pub log: Mutex<VecDeque<String>>,
    /// Questions submitted and not yet replied to.
    pub pending: AtomicUsize,
    /// How many times its process was started.
    pub starts: AtomicUsize,
}

impl Shared {
    /// Keeps `line` in the log, cut to [`LOG_LINE`] bytes, and the last [`LOG_LINES`] lines.
    pub(crate) fn push(&self, line: String) {
        let mut line = line;
        if line.len() > LOG_LINE {
            let mut end = LOG_LINE;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
        }
        if let Ok(mut log) = self.log.lock() {
            if log.len() == LOG_LINES {
                log.pop_front();
            }
            log.push_back(line);
        }
    }

    pub(crate) fn new() -> Self {
        Shared {
            state: Mutex::new(ReaderState::Starting),
            log: Mutex::new(VecDeque::new()),
            pending: AtomicUsize::new(0),
            starts: AtomicUsize::new(0),
        }
    }
}

/// The frames of one reader's process waiting for its worker: counted when its output thread reads them, and again
/// when the worker takes them, so a reader that writes faster than the host reads is stopped, never held in memory.
#[derive(Debug, Default)]
pub(crate) struct Gauge {
    frames: AtomicUsize,
    bytes: AtomicUsize,
    /// Why the reader's process is to be stopped, as its output or input thread first found it: the worker reads it on
    /// every turn, ahead of the frames still waiting.
    stopped: Mutex<Option<&'static str>>,
}

impl Gauge {
    /// Counts a frame of `size` bytes in; false if that takes it over `frames` frames or `bytes` bytes.
    fn take(&self, size: usize, frames: usize, bytes: usize) -> bool {
        let n = self.frames.fetch_add(1, Ordering::SeqCst) + 1;
        let b = self.bytes.fetch_add(size, Ordering::SeqCst) + size;
        n <= frames && b <= bytes
    }

    /// Counts a frame of `size` bytes out.
    fn give(&self, size: usize) {
        self.frames.fetch_sub(1, Ordering::SeqCst);
        self.bytes.fetch_sub(size, Ordering::SeqCst);
    }

    /// Marks the process to be stopped for `why`, unless it already is for another reason; gives the reason it is.
    fn stop(&self, why: &'static str) -> &'static str {
        match self.stopped.lock() {
            Ok(mut stopped) => stopped.get_or_insert(why),
            Err(_) => why,
        }
    }

    /// Why the process is to be stopped, if it is.
    fn stopped(&self) -> Option<&'static str> {
        self.stopped.lock().ok().and_then(|s| *s)
    }
}

/// Reads frames from a reader's output and hands them to its worker, until the output ends, a frame breaks the
/// wire or its bound, or the frames waiting reach the gauge's bound: what the reader's output thread runs.
pub(crate) fn forward_frames(
    output: &mut impl Read,
    to: &Sender<Event>,
    generation: u64,
    gauge: &Gauge,
    max_frame: usize,
) {
    let waiting_bytes = max_frame.saturating_mul(4);
    loop {
        let event = match read_frame(output, max_frame) {
            Ok(Some(bytes)) => match serde_json::from_slice::<FromReader>(&bytes) {
                Ok(_) if !gauge.take(bytes.len(), READ_FRAMES, waiting_bytes) => {
                    Event::Gone(generation, gauge.stop("reader_hit_a_limit"))
                }
                Ok(frame) => Event::Frame(generation, frame, bytes.len()),
                Err(_) => Event::Gone(generation, "reader_sent_malformed_frame"),
            },
            Ok(None) => Event::Gone(generation, "reader_crashed"),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                Event::Gone(generation, gauge.stop("reader_hit_a_limit"))
            }
            Err(_) => Event::Gone(generation, "reader_crashed"),
        };
        let last = matches!(event, Event::Gone(..));
        if to.send(event).is_err() || last {
            return;
        }
    }
}

/// The most lines of one process's standard error the host keeps and prints: a reader that panics says why in a few
/// lines, and one that floods its standard error must not flood the host's log.
pub(crate) const STDERR_LINES: usize = 64;

/// What the host reads of one line of a reader's standard error, in bytes: the rest of a longer line is dropped.
pub(crate) const STDERR_LINE: usize = 1024;

/// Reads a reader's standard error to its end: the first [`STDERR_LINES`] lines, each cut to [`STDERR_LINE`] bytes,
/// go to the host's own log and to the reader's, marked with the reader's name; the rest is read and dropped, so the
/// reader never blocks on a full pipe, and said so once.
pub(crate) fn forward_stderr(error: impl Read, shared: &Shared, name: &str) {
    use std::io::{BufRead, BufReader};
    let mut error = BufReader::new(error);
    let mut kept = 0usize;
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        // At most one line's worth, and the rest of the line, if longer, read on and dropped.
        match (&mut error)
            .take(STDERR_LINE as u64)
            .read_until(b'\n', &mut buffer)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if buffer.last() != Some(&b'\n') {
            let mut rest = Vec::new();
            loop {
                rest.clear();
                match (&mut error).take(4096).read_until(b'\n', &mut rest) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if rest.last() == Some(&b'\n') => break,
                    Ok(_) => {}
                }
            }
        }
        kept += 1;
        if kept > STDERR_LINES + 1 {
            continue;
        }
        let text = String::from_utf8_lossy(&buffer);
        let text = text.trim_end_matches(['\n', '\r']);
        let line = if kept == STDERR_LINES + 1 {
            format!("reader {name}: standard error: further lines dropped after {STDERR_LINES}")
        } else {
            format!("reader {name}: standard error: {text}")
        };
        eprintln!("{line}");
        shared.push(line);
    }
}

enum Phase {
    Starting {
        until: Instant,
    },
    Ready,
    Asking {
        /// Boxed: a `movement_of` question carries its matching fields (`T-031-09`).
        question: Box<ReaderQuestion>,
        reply: Sender<Reply>,
        until: Instant,
        tainted: bool,
        agreed: bool,
    },
    /// The host is shutting down and has told the reader to stop: it is served its calls until it exits or `until`.
    Stopping {
        until: Instant,
    },
    Down {
        restart_at: Instant,
        why: &'static str,
    },
}

struct Running {
    child: Child,
    pid: u32,
    /// The frames for the reader, written by a thread of their own, so a reader that stops reading never holds the
    /// worker: a queue of at most [`WRITE_FRAMES`] frames and [`WRITE_BYTES`] bytes.
    writer: SyncSender<Vec<u8>>,
    unwritten: Arc<AtomicUsize>,
    gauge: Arc<Gauge>,
    workdir: PathBuf,
    /// Whether `workdir` is the host's to remove when the process stops: a new one is; a light client's state
    /// directory is never removed.
    own_workdir: bool,
    /// Whether the host has held the process to its jail: before then it is served nothing.
    confined: bool,
    /// The RPC requests asked for in the phase it is in.
    calls: u32,
    /// The light client's connections and sends asked for in the window that started at `window_from`.
    background: u32,
    window_from: Instant,
    /// The history calls asked for in the window that started at `history_from`.
    history: u32,
    history_from: Instant,
}

impl Running {
    /// Stops the process; how it ended, if it had ended (its exit code or the signal that killed it). `grace` is how
    /// long to wait for a process whose output has just closed to be reaped, which is a moment after.
    fn stop(mut self, grace: Duration) -> String {
        let until = Instant::now() + grace;
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status.to_string(),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                _ => break "still running, killed by the host".to_owned(),
            }
        };
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.own_workdir {
            let _ = std::fs::remove_dir_all(&self.workdir);
        }
        status
    }
}

/// What keeps a crash loop from flooding the host's log: the first time a reader is down, each change of reason, and
/// then every [`DOWN_LOG_EVERY`]th repeat, with the count.
#[derive(Default)]
struct DownNotes {
    why: Option<&'static str>,
    repeats: u64,
}

const DOWN_LOG_EVERY: u64 = 10;

impl DownNotes {
    /// The line to log for this down, if any. Name, reason and exit status only: never the reader's own output.
    fn note(
        &mut self,
        name: &str,
        why: &'static str,
        restart_secs: f64,
        status: &str,
    ) -> Option<String> {
        if self.why == Some(why) {
            self.repeats += 1;
        } else {
            self.why = Some(why);
            self.repeats = 1;
        }
        if self.repeats != 1 && !self.repeats.is_multiple_of(DOWN_LOG_EVERY) {
            return None;
        }
        let times = if self.repeats > 1 {
            format!(" ({} times in a row)", self.repeats)
        } else {
            String::new()
        };
        Some(format!(
            "rutent-reader-host: reader {name} is down: {why}{times}; its process: {status}; it starts again in {restart_secs} s"
        ))
    }
}

pub(crate) struct Worker {
    down_notes: DownNotes,
    config: Arc<ReaderConfig>,
    keys: Arc<dyn Resolver + Send + Sync>,
    egress: ReaderEgress,
    shared: Arc<Shared>,
    events: Receiver<Event>,
    sender: Sender<Event>,
    running: Option<Running>,
    generation: u64,
    phase: Phase,
    queue: VecDeque<(ReaderQuestion, Sender<Reply>)>,
}

impl Worker {
    pub(crate) fn new(
        config: Arc<ReaderConfig>,
        keys: Arc<dyn Resolver + Send + Sync>,
        egress: ReaderEgress,
        shared: Arc<Shared>,
        events: Receiver<Event>,
        sender: Sender<Event>,
    ) -> Self {
        Worker {
            down_notes: DownNotes::default(),
            config,
            keys,
            egress,
            shared,
            events,
            sender,
            running: None,
            generation: 0,
            phase: Phase::Down {
                restart_at: Instant::now(),
                why: "checks_not_passed",
            },
            queue: VecDeque::new(),
        }
    }

    fn set_state(&self, state: ReaderState) {
        if let Ok(mut s) = self.shared.state.lock() {
            *s = state;
        }
    }

    fn reply(&self, to: &Sender<Reply>, reply: Reply) {
        self.shared.pending.fetch_sub(1, Ordering::SeqCst);
        let _ = to.send(reply);
    }

    fn log(&self, line: String) {
        self.shared.push(line);
    }

    fn timer(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Starting { until } | Phase::Asking { until, .. } | Phase::Stopping { until } => {
                Some(*until)
            }
            Phase::Down { restart_at, .. } => Some(*restart_at),
            Phase::Ready => None,
        }
    }

    /// Runs until the host stops.
    pub(crate) fn run(mut self) {
        self.start();
        loop {
            // The phase's bound is read on every turn, not only when no event comes: a reader that keeps talking
            // is stopped at its bound as one that is silent is.
            if let Some(why) = self.running.as_ref().and_then(|r| r.gauge.stopped()) {
                self.down(why);
                continue;
            }
            let timer = self.timer();
            if let Some(at) = timer
                && Instant::now() >= at
            {
                self.on_timer();
                continue;
            }
            let event = match timer {
                Some(at) => match self
                    .events
                    .recv_timeout(at.saturating_duration_since(Instant::now()))
                {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => Some(Event::Stop),
                },
                None => Some(self.events.recv().unwrap_or(Event::Stop)),
            };
            match event {
                None => self.on_timer(),
                Some(Event::Stop) => break,
                Some(Event::Ask(question, reply)) => self.on_ask(question, reply),
                // What the process of this generation sent before it was stopped is dropped with it.
                Some(Event::Frame(generation, frame, size))
                    if generation == self.generation && self.running.is_some() =>
                {
                    if let Some(running) = &self.running {
                        running.gauge.give(size);
                    }
                    self.on_frame(frame)
                }
                Some(Event::Gone(generation, why))
                    if generation == self.generation && self.running.is_some() =>
                {
                    self.down(why)
                }
                Some(Event::Relayed(generation, conn, result))
                    if generation == self.generation && self.running.is_some() =>
                {
                    self.on_relayed(conn, result)
                }
                // A reader's opening that settled: answered to the reader that asked; one of a reader that is gone is
                // dropped here, and its connection shut (`Connected`'s drop), the pool having recorded it.
                Some(Event::History(generation, call, result))
                    if generation == self.generation && self.running.is_some() =>
                {
                    self.on_history(call, result);
                }
                Some(Event::Dialed(generation, call, dialed, relay))
                    if generation == self.generation && self.running.is_some() =>
                {
                    let result = self.egress.open_finish(dialed, relay);
                    self.send(&ToReader::Opened { call, result });
                }
                Some(_) => {}
            }
        }
        self.stop_reader();
        while let Ok(event) = self.events.try_recv() {
            if let Event::Ask(_, reply) = event {
                self.reply(&reply, Err("host_stopping"));
            }
        }
    }

    /// Stops the reader at the host's clean shutdown. One that is ready or on a question, and has been held to its
    /// jail, is told to stop and given [`ReaderLimits::stop_within_ms`] to exit, its seal calls served meanwhile, so a
    /// light client can save its state; every other reader, and any that is still there when the time is out, is killed
    /// as it always was.
    fn stop_reader(&mut self) {
        let confined = self.running.as_ref().is_some_and(|r| r.confined);
        if !confined || !matches!(self.phase, Phase::Ready | Phase::Asking { .. }) {
            self.down("host_stopping");
            return;
        }
        let until = Instant::now() + self.config.limits.stop_within();
        let phase = std::mem::replace(&mut self.phase, Phase::Stopping { until });
        if let Phase::Asking { reply, .. } = phase {
            self.reply(&reply, Err("host_stopping"));
        }
        for (_, reply) in std::mem::take(&mut self.queue) {
            self.reply(&reply, Err("host_stopping"));
        }
        self.send(&ToReader::Stop);
        let generation = self.generation;
        while self.running.is_some() {
            if self
                .running
                .as_ref()
                .is_some_and(|r| r.gauge.stopped().is_some())
            {
                break;
            }
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                break;
            };
            match self.events.recv_timeout(left) {
                Ok(Event::Frame(g, frame, size)) if g == generation => {
                    if let Some(running) = &self.running {
                        running.gauge.give(size);
                    }
                    self.on_frame(frame);
                }
                Ok(Event::Relayed(g, conn, result)) if g == generation => {
                    self.on_relayed(conn, result)
                }
                // An opening that settled meanwhile: its slot is free, the connection made for it is shut, and the reader
                // is told how it ended, so it has what it waited for.
                Ok(Event::History(g, call, result)) if g == generation => {
                    self.on_history(call, result)
                }
                Ok(Event::Dialed(g, call, dialed, _)) if g == generation => {
                    let result = self.egress.open_abandon(dialed);
                    self.send(&ToReader::Opened { call, result });
                }
                // It exited, or its output ended.
                Ok(Event::Gone(g, _)) if g == generation => break,
                Ok(Event::Ask(_, reply)) => self.reply(&reply, Err("host_stopping")),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        self.down("host_stopping");
    }

    /// Starts the reader's process, in its jail, and hands it its start frame. A start that fails is a reader down,
    /// started again after its wait.
    fn start(&mut self) {
        self.egress.reset();
        self.generation += 1;
        let generation = self.generation;
        self.shared.starts.fetch_add(1, Ordering::SeqCst);
        // A directory of its own, new, mode 0700: one already there is refused, and left as it is (`T-015-05`). A
        // light client's state directory instead, where it has one, held to the same rules but kept (`T-031-02`).
        let own_workdir = self.config.state_dir.is_none();
        let made = match &self.config.state_dir {
            Some(dir) => jail::state_dir(dir),
            None => jail::workdir(&std::env::temp_dir(), self.config.name.as_str(), generation),
        };
        let workdir = match made {
            Ok(workdir) => workdir,
            Err(e) => {
                self.log(format!(
                    "host: the reader's working directory wasn't made: {e}"
                ));
                self.phase = Phase::Down {
                    restart_at: Instant::now() + self.config.limits.restart_after(),
                    why: "reader_did_not_start",
                };
                self.set_state(ReaderState::Down);
                return;
            }
        };
        let started = jail::command(&self.config, &workdir).and_then(|mut command| command.spawn());
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                // To the host's log as it happens, not only to the reader's own buffer.
                eprintln!("{}", crate::config::did_not_start_line(&self.config, &e));
                self.log(format!("host: the reader didn't start: {e}"));
                if own_workdir {
                    let _ = std::fs::remove_dir_all(&workdir);
                }
                self.phase = Phase::Down {
                    restart_at: Instant::now() + self.config.limits.restart_after(),
                    why: "reader_did_not_start",
                };
                self.set_state(ReaderState::Down);
                return;
            }
        };
        let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            self.phase = Phase::Down {
                restart_at: Instant::now() + self.config.limits.restart_after(),
                why: "reader_did_not_start",
            };
            self.set_state(ReaderState::Down);
            return;
        };
        if let Some(error) = child.stderr.take() {
            let (shared, name) = (self.shared.clone(), self.config.name.as_str().to_owned());
            std::thread::spawn(move || forward_stderr(error, &shared, &name));
        }
        let (sender, gauge) = (self.sender.clone(), Arc::new(Gauge::default()));
        let max = self.config.limits.max_frame as usize;
        let reading = gauge.clone();
        std::thread::spawn(move || forward_frames(&mut stdout, &sender, generation, &reading, max));
        let (writer, frames) = std::sync::mpsc::sync_channel::<Vec<u8>>(WRITE_FRAMES);
        let unwritten = Arc::new(AtomicUsize::new(0));
        let (written, gone, writing) = (unwritten.clone(), self.sender.clone(), gauge.clone());
        std::thread::spawn(move || {
            for frame in frames {
                if write_frame(&mut stdin, &frame).is_err() {
                    let _ = gone.send(Event::Gone(generation, writing.stop("reader_crashed")));
                    return;
                }
                written.fetch_sub(frame.len(), Ordering::SeqCst);
            }
        });
        let pid = child.id();
        self.running = Some(Running {
            child,
            pid,
            writer,
            unwritten,
            gauge,
            workdir,
            own_workdir,
            confined: false,
            calls: 0,
            background: 0,
            window_from: Instant::now(),
            history: 0,
            history_from: Instant::now(),
        });
        self.phase = Phase::Starting {
            until: Instant::now() + self.config.limits.start_within(),
        };
        self.set_state(ReaderState::Starting);
        let start = ToReader::Start {
            reader: self.config.name.clone(),
            network: self.config.network.clone(),
            version: self.config.version.clone(),
            identity: self.config.identity.clone(),
            trust: self.config.trust.clone(),
            light_client: self.config.light_client.clone(),
        };
        self.send(&start);
    }

    /// Hands a frame to the reader's writer. A reader whose frames wait past their bound has stopped reading, and is
    /// stopped; one that can't be written to is gone.
    fn send(&mut self, frame: &ToReader) {
        let queued = match (&self.running, serde_json::to_vec(frame)) {
            (Some(running), Ok(bytes)) => {
                let size = bytes.len();
                if running.unwritten.fetch_add(size, Ordering::SeqCst) + size > WRITE_BYTES {
                    Err("reader_stopped_reading")
                } else {
                    match running.writer.try_send(bytes) {
                        Ok(()) => Ok(()),
                        Err(TrySendError::Full(_)) => Err("reader_stopped_reading"),
                        Err(TrySendError::Disconnected(_)) => Err("reader_crashed"),
                    }
                }
            }
            _ => Err("reader_crashed"),
        };
        if let Err(why) = queued {
            self.down(why);
        }
    }

    /// Stops the process, answers the question it was on and every one waiting as unreadable for `why`, and waits to
    /// start it again.
    fn down(&mut self, why: &'static str) {
        // A reader whose output ended is dying: give it a moment to be reaped, to name how it ended.
        let grace = match why {
            "reader_crashed" | "reader_sent_malformed_frame" => Duration::from_millis(500),
            _ => Duration::ZERO,
        };
        let status = self.running.take().map(|running| running.stop(grace));
        // A host that is stopping is not a reader that failed.
        if why != "host_stopping" {
            let restart = self.config.limits.restart_after().as_secs_f64();
            let status = status.as_deref().unwrap_or("never ran");
            if let Some(line) =
                self.down_notes
                    .note(self.config.name.as_str(), why, restart, status)
            {
                eprintln!("{line}");
                self.log(line);
            }
        }
        self.egress.reset();
        let phase = std::mem::replace(
            &mut self.phase,
            Phase::Down {
                restart_at: Instant::now() + self.config.limits.restart_after(),
                why,
            },
        );
        if let Phase::Asking { reply, .. } = phase {
            self.reply(&reply, Err(why));
        }
        for (_, reply) in std::mem::take(&mut self.queue) {
            self.reply(&reply, Err("reader_restarting"));
        }
        self.set_state(ReaderState::Down);
    }

    fn on_timer(&mut self) {
        match &self.phase {
            Phase::Starting { .. } => self.down("checks_timed_out"),
            Phase::Asking { .. } => self.down("reader_hung"),
            Phase::Down { restart_at, .. } if Instant::now() >= *restart_at => self.start(),
            _ => {}
        }
    }

    fn on_ask(&mut self, question: ReaderQuestion, reply: Sender<Reply>) {
        match &self.phase {
            Phase::Starting { .. } => self.reply(&reply, Err("checks_not_passed")),
            Phase::Down { why, .. } => {
                let why = *why;
                self.reply(&reply, Err(why))
            }
            Phase::Asking { .. } => self.queue.push_back((question, reply)),
            Phase::Stopping { .. } => self.reply(&reply, Err("host_stopping")),
            Phase::Ready => {
                let _ = self.ask(question, reply);
            }
        }
    }

    /// Hands `question` to the reader, or drops it, unasked, if its deadline has passed: whether it was handed over.
    /// A dropped question leaves the phase as it was: the caller takes the next.
    fn ask(&mut self, question: ReaderQuestion, reply: Sender<Reply>) -> bool {
        // A question that waited past its deadline is dropped, never handed over: Core would refuse its answer
        // (`T-015-05`).
        if past(&question.deadline) {
            self.reply(&reply, Err(PAST_DEADLINE));
            return false;
        }
        if let Some(running) = &mut self.running {
            running.calls = 0;
        }
        self.phase = Phase::Asking {
            question: Box::new(question.clone()),
            reply,
            until: Instant::now() + self.config.limits.hang_after(),
            tainted: false,
            agreed: false,
        };
        self.send(&ToReader::Question { question });
        true
    }

    /// Takes the next question waiting, dropping each one past its deadline on the way, in a loop and never by
    /// recursion: however many dead questions wait, the worker's stack holds one frame (`T-015-05`'s review, L2).
    fn next(&mut self) {
        self.phase = Phase::Ready;
        // A reader that is up again starts its crash count over: its next down is news.
        self.down_notes = DownNotes::default();
        self.set_state(ReaderState::Ready);
        while let Some((question, reply)) = self.queue.pop_front() {
            if self.ask(question, reply) {
                return;
            }
        }
    }

    fn serving(&self) -> Serving {
        let (request, until) = match &self.phase {
            Phase::Asking {
                question, until, ..
            } => (question.request.as_str(), Some(*until)),
            Phase::Starting { until } => (START_UP, Some(*until)),
            _ => (START_UP, None),
        };
        Serving {
            request: Identifier::new(request)
                .unwrap_or_else(|| Identifier::new(START_UP).expect("non-empty")),
            until,
        }
    }

    /// Counts one egress call; false once the reader asked for more than its bound. An RPC request counts in the
    /// phase it serves, a question or the start-up checks. A light client's connection or send is its background
    /// traffic, counted in its own window whatever the phase (`T-031-02` part 7), so its peers' traffic never stops a
    /// question at the question's cap, and a quiet stretch between questions never accrues against the next one.
    fn count_call(&mut self, background: bool) -> bool {
        let limits = self.config.limits;
        self.running.as_mut().is_some_and(|r| {
            if !background {
                r.calls += 1;
                return r.calls <= limits.calls_per_question;
            }
            if r.window_from.elapsed() >= limits.background_window() {
                r.window_from = Instant::now();
                r.background = 0;
            }
            r.background += 1;
            r.background <= limits.background_calls_per_window
        })
    }

    /// Counts one history call against its own budget; false once the window's is spent. It is refused, not a limit hit.
    fn count_history(&mut self) -> bool {
        let limits = self.config.limits;
        self.running.as_mut().is_some_and(|r| {
            if r.history_from.elapsed() >= limits.background_window() {
                r.history_from = Instant::now();
                r.history = 0;
            }
            r.history = r.history.saturating_add(1);
            r.history <= limits.history_calls_per_window
        })
    }

    /// Hands the reader what a history call came to. A body that would not fit with what waits to be written is not
    /// queued, so a reader slow to read is refused its history and not stopped for it.
    fn on_history(&mut self, call: u64, result: HistoryResult) {
        self.egress.history_ended();
        let fits = match (&result, &self.running) {
            // The frame holds the body as a JSON string, which grows a JSON body by a fraction of itself.
            (HistoryResult::Answered { body }, Some(running)) => {
                running.unwritten.load(Ordering::SeqCst) + body.len() + body.len() / 4 < WRITE_BYTES
            }
            _ => true,
        };
        let result = if fits {
            result
        } else {
            HistoryResult::Unreadable {
                why: "reader_behind".to_owned(),
            }
        };
        self.send(&ToReader::History { call, result });
    }

    /// For an RPC pool's reader, the chain id the pool itself agrees on, asked by the host, never taken from the
    /// reader's report alone: whether it is the configured one.
    fn pool_names_the_configured_chain(&mut self) -> bool {
        let (TrustRule::RpcPool { endpoints, .. }, NetworkIdentity::ChainId { id }) =
            (&self.config.trust, &self.config.identity)
        else {
            return true;
        };
        let endpoints: Vec<String> = endpoints.iter().map(|e| e.as_str().to_owned()).collect();
        let serving = self.serving();
        let (RpcResult::Agreed { body }, false) = self.egress.rpc(&serving, &endpoints, CHAIN_ID)
        else {
            return false;
        };
        serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["result"].as_str().map(str::to_owned))
            .and_then(|hex| u128::from_str_radix(hex.strip_prefix("0x")?, 16).ok())
            .is_some_and(|n| n.to_string() == id.as_str())
    }

    /// The reader's sealing key, resolved now from the store, given up with an egress call's bound or the phase's end:
    /// `None` if none is configured or the store gives none.
    fn seal_secret(&self) -> Option<rutent_contracts::module_interface::SecretValue> {
        let key = self.config.state_seal_key.as_deref()?;
        let due = self.serving().until.map_or(
            Instant::now() + self.config.limits.egress_give_up_after(),
            |until| until.min(Instant::now() + self.config.limits.egress_give_up_after()),
        );
        resolve_seal_key(&*self.keys, &self.config.name, key, Some(due)).ok()
    }

    /// Hands the reader what one of its connections gave, as it arrived, and counts it out of the connection's window
    /// once it is with the reader's writer. A connection's end is news only if the reader hadn't closed it itself.
    fn on_relayed(&mut self, conn: u64, result: ReceiveResult) {
        match &result {
            ReceiveResult::Bytes { bytes } => {
                let n = bytes.len();
                self.send(&ToReader::Received { conn, result });
                self.egress.relayed(conn, n);
            }
            ReceiveResult::Closed => {
                if self.egress.ended(conn) {
                    self.send(&ToReader::Received { conn, result });
                }
            }
        }
    }

    fn on_frame(&mut self, frame: FromReader) {
        if let FromReader::Log { line } = frame {
            self.log(line);
            return;
        }
        // A reader told to stop may finish what it is doing (its seal calls); an answer or a check it was still busy
        // with is no longer wanted, and is no breach of the wire.
        if matches!(self.phase, Phase::Stopping { .. })
            && matches!(
                frame,
                FromReader::Answer { .. } | FromReader::Checked { .. }
            )
        {
            return;
        }
        // Nothing but its log is taken from a process the host hasn't held to its jail: not a call, not a check, not
        // an answer.
        if let Some(running) = &mut self.running
            && !running.confined
        {
            let light = self.config.light_client.is_some();
            if let Some(why) = jail::check_confined_as(running.pid, light) {
                self.log(format!("host: the reader is not confined: {why}"));
                self.down(why);
                return;
            }
            running.confined = true;
        }
        let counted = match frame {
            FromReader::Rpc { .. } => Some(false),
            // A seal is a call to the key store, about the reader's own state, not a question's.
            FromReader::Open { .. }
            | FromReader::Send { .. }
            | FromReader::Seal { .. }
            | FromReader::CheckSeal { .. } => Some(true),
            _ => None,
        };
        if let Some(background) = counted
            && !self.count_call(background)
        {
            self.log(if background {
                "host: the reader's background traffic went over its budget".to_owned()
            } else {
                "host: the reader asked for more calls than its bound".to_owned()
            });
            self.down("reader_hit_a_limit");
            return;
        }
        match frame {
            FromReader::Log { .. } => {}
            FromReader::Checked { identity } => {
                if matches!(self.phase, Phase::Starting { .. }) {
                    if identity != self.config.identity {
                        self.log("host: start-up checks found another network".to_owned());
                        self.down("checks_failed");
                    } else if !self.pool_names_the_configured_chain() {
                        self.log("host: the pool found another network".to_owned());
                        self.down("checks_failed");
                    } else {
                        self.log("host: start-up checks passed".to_owned());
                        self.next();
                    }
                }
            }
            FromReader::Rpc {
                call,
                endpoints,
                body,
            } => {
                let serving = self.serving();
                let (result, undeclared) = self.egress.rpc(&serving, &endpoints, &body);
                let ok = matches!(result, RpcResult::Agreed { .. });
                if let Phase::Asking {
                    tainted, agreed, ..
                } = &mut self.phase
                {
                    // Only what the quorum agreed on may stand behind an answer; and a reader that asks for a
                    // destination it didn't declare isn't keeping to its list.
                    *tainted |= undeclared || !ok;
                    *agreed |= ok;
                }
                self.send(&ToReader::Rpc { call, result });
            }
            FromReader::Open {
                call,
                protocol,
                host,
                port,
            } => {
                let serving = self.serving();
                let (events, generation) = (self.sender.clone(), self.generation);
                let relay: Relay = Arc::new(move |conn, result| {
                    let _ = events.send(Event::Relayed(generation, conn, result));
                });
                // Every check of the reader's rule and the cap is made here, on this thread; only resolving the name,
                // the public-range check of what it gives and the connection are handed to the dialing pool, so a slow
                // or unreachable peer never stops this loop from handing the reader its frames.
                let done_relay = relay.clone();
                let done_events = self.sender.clone();
                let done: Box<dyn FnOnce(Dialed) + Send> = Box::new(move |dialed| {
                    let _ = done_events.send(Event::Dialed(generation, call, dialed, done_relay));
                });
                if let Begun::Done(result) = self
                    .egress
                    .open_begin(&serving, protocol, &host, port, done)
                {
                    self.send(&ToReader::Opened { call, result });
                }
            }
            FromReader::Send { conn, bytes } => {
                if let Some(result) = self.egress.send(conn, &bytes) {
                    self.send(&ToReader::Received { conn, result });
                }
            }
            FromReader::Close { conn } => self.egress.close(conn),
            FromReader::History {
                call,
                endpoint,
                body,
            } => {
                let refused = if self.count_history() {
                    let (events, generation) = (self.sender.clone(), self.generation);
                    let done = Box::new(move |result| {
                        let _ = events.send(Event::History(generation, call, result));
                    });
                    self.egress.history_begin(&endpoint, &body, done)
                } else {
                    Some(HistoryResult::Unreadable {
                        why: "limit_reached".to_owned(),
                    })
                };
                if let Some(result) = refused {
                    self.send(&ToReader::History { call, result });
                }
            }
            FromReader::Seal { call, digest } => {
                let result = match self.seal_secret() {
                    Some(secret) => match seal_state(
                        &secret,
                        &self.config.statement_key,
                        &self.config.name,
                        &self.config.network,
                        &digest,
                    ) {
                        Ok(seal) => SealResult::Sealed { seal },
                        Err(_) => SealResult::Refused {
                            why: "not_sealed".to_owned(),
                        },
                    },
                    None => SealResult::Refused {
                        why: "no_seal_key".to_owned(),
                    },
                };
                self.send(&ToReader::Sealed { call, result });
            }
            FromReader::CheckSeal { call, digest, seal } => {
                let holds = self.seal_secret().is_some_and(|secret| {
                    seal_holds(
                        &secret,
                        &self.config.statement_key,
                        &self.config.name,
                        &self.config.network,
                        &digest,
                        &seal,
                    )
                });
                self.send(&ToReader::SealChecked { call, holds });
            }
            FromReader::Answer { answer } => {
                let Phase::Asking {
                    question,
                    reply,
                    tainted,
                    agreed,
                    ..
                } = std::mem::replace(&mut self.phase, Phase::Ready)
                else {
                    // An answer to nothing asked: a reader not keeping to the wire.
                    self.down("reader_answered_unasked");
                    return;
                };
                let held = match serde_json::from_value::<ReaderAnswer>(answer) {
                    Ok(body) => holds(&self.config, &question, &body).map(|()| body),
                    Err(_) => Err("answer_breaks_its_shape"),
                };
                // An RPC pool's reader answers of a movement, or of what a transaction did, only from what the pool agreed on in
                // this question.
                let pool = matches!(self.config.trust, TrustRule::RpcPool { .. });
                let reply_value = match held {
                    Ok(body) if tainted && !matches!(body.answer, Answered::Unreadable { .. }) => {
                        Err("trust_rule_not_met")
                    }
                    Ok(body)
                        if pool
                            && !agreed
                            && matches!(
                                body.answer,
                                Answered::MovementStatus { .. }
                                    | Answered::MovementOf { .. }
                                    | Answered::TransactionRead { .. }
                            ) =>
                    {
                        Err("trust_rule_not_met")
                    }
                    other => other,
                };
                self.reply(&reply, reply_value);
                self.next();
            }
        }
    }
}

/// Holds a reader's answer to the question it was asked (`T-015-04` part 3): the request, the network and the question
/// as asked, the reader's configured version, its own shape, and, for its network's rules, the identity and the trust
/// rule its configuration names. The host signs nothing else as the reader's answer.
pub(crate) fn holds(
    config: &ReaderConfig,
    question: &ReaderQuestion,
    body: &ReaderAnswer,
) -> Result<(), &'static str> {
    if body.request != question.request {
        return Err("answer_to_another_request");
    }
    if body.network != question.network {
        return Err("answer_about_another_network");
    }
    if body.asked != question.asked {
        return Err("answer_to_another_question");
    }
    if body.version != config.version {
        return Err("answer_of_another_version");
    }
    if body.check().is_err() {
        return Err("answer_breaks_its_shape");
    }
    if let Answered::NetworkRules { rules } = &body.answer
        && (rules.identity != config.identity || rules.trust != config.trust)
    {
        return Err("rules_not_as_configured");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{STDERR_LINE, STDERR_LINES, forward_stderr};

    // verifies: T-015-04
    #[test]
    fn a_readers_standard_error_goes_to_its_log_a_line_at_a_time_and_capped() {
        let shared = Shared::new();
        let long = "x".repeat(STDERR_LINE * 3);
        let mut input = format!("thread 'main' panicked at src/a.rs:1:2:\nreason\n{long}\n");
        for n in 0..(STDERR_LINES * 2) {
            input.push_str(&format!("noise {n}\n"));
        }
        forward_stderr(input.as_bytes(), &shared, "kreivo");
        let log: Vec<String> = shared.log.lock().unwrap().iter().cloned().collect();
        assert_eq!(
            log[0],
            "reader kreivo: standard error: thread 'main' panicked at src/a.rs:1:2:"
        );
        assert_eq!(log[1], "reader kreivo: standard error: reason");
        // A longer line is cut, and the rest of it is not a line of its own.
        assert!(log[2].len() <= "reader kreivo: standard error: ".len() + STDERR_LINE);
        assert!(log[3].ends_with("noise 0"), "got {:?}", log[3]);
        // At most the cap, and a last line that says the rest was dropped.
        assert_eq!(log.len(), STDERR_LINES + 1);
        assert!(log.last().unwrap().contains("further lines dropped"));
    }

    // verifies: T-015-04
    #[test]
    fn a_readers_standard_error_that_is_not_text_or_has_no_end_of_line_is_still_read() {
        let shared = Shared::new();
        forward_stderr(&b"\xff\xfe broken\nlast words"[..], &shared, "kreivo");
        let log: Vec<String> = shared.log.lock().unwrap().iter().cloned().collect();
        assert_eq!(log.len(), 2, "got {log:?}");
        assert!(log[1].ends_with("last words"));
    }

    // verifies: T-015-04
    #[test]
    fn a_crash_loop_is_logged_first_on_each_change_and_every_tenth_repeat() {
        let mut notes = super::DownNotes::default();
        let mut said = Vec::new();
        for n in 1..=21 {
            if let Some(line) = notes.note("base", "reader_crashed", 5.0, "exit status: 1") {
                said.push((n, line));
            }
        }
        assert_eq!(
            said.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            [1, 10, 20]
        );
        assert!(said[0].1.contains("reader base is down: reader_crashed;"));
        assert!(said[0].1.contains("exit status: 1"));
        assert!(said[1].1.contains("(10 times in a row)"));
        let changed = notes.note(
            "base",
            "checks_timed_out",
            5.0,
            "still running, killed by the host",
        );
        assert!(changed.is_some_and(|l| l.contains("checks_timed_out")));
        // Reaching Ready resets the notes (`Worker::next` replaces them with a default): the same reason is news again.
        notes = super::DownNotes::default();
        assert!(
            notes
                .note("base", "checks_timed_out", 5.0, "exit status: 1")
                .is_some()
        );
    }

    use super::{Event, Gauge, PAST_DEADLINE, Phase, Running, Shared, Worker, forward_frames};
    use crate::config::{
        MAX_PENDING, READ_FRAMES, ReaderConfig, ReaderLimits, WRITE_BYTES, WRITE_FRAMES,
    };
    use crate::egress::{Network, ReaderEgress};
    use crate::records::MemoryRecords;
    use crate::wire::{FromReader, ToReader, write_frame};

    use std::net::{IpAddr, SocketAddr, TcpStream};
    use std::num::NonZeroU16;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use ed25519_dalek::SigningKey;
    use rutent_contracts::module_interface::Host as HostName;
    use rutent_contracts::reader::{
        Answered, Asked, ChainId, NetworkIdentity, ReaderAnswer, ReaderQuestion, Reason, RequestId,
        RpcEndpoint, TrustRule,
    };
    use rutent_contracts::router_api::{Id, Timestamp, Version};
    use rutent_prov::egress::{
        ConnectError, Connector, Dial, Dialer, NameResolver, Request, Response,
    };

    /// A key store that holds nothing: the worker under test seals nothing.
    struct NoKeys;

    impl rutent_prov::keys::Resolver for NoKeys {
        fn resolve(
            &self,
            _provider: &rutent_contracts::module_interface::Identifier,
            _name: &rutent_contracts::module_interface::Name,
        ) -> Result<rutent_contracts::module_interface::SecretValue, rutent_prov::keys::ResolveError>
        {
            Err(rutent_prov::keys::ResolveError::NotFound)
        }
    }

    /// A network that reaches nothing: the worker under test asks it nothing.
    struct Nowhere;

    impl NameResolver for Nowhere {
        fn resolve(&self, _host: &HostName, _port: NonZeroU16) -> Vec<IpAddr> {
            Vec::new()
        }
    }

    impl Connector for Nowhere {
        fn exchange(&self, _dial: &Dial<'_>, _request: &Request) -> Result<Response, ConnectError> {
            Err(ConnectError::Unreachable)
        }
    }

    impl Dialer for Nowhere {
        fn connect(&self, _to: SocketAddr, _timeout: Duration) -> std::io::Result<TcpStream> {
            Err(std::io::Error::other("nowhere"))
        }
    }

    fn question(n: u8, deadline: &str) -> ReaderQuestion {
        let mut bytes = [0x5au8; 16];
        bytes[0] = n;
        ReaderQuestion {
            request: RequestId::from_random(bytes).expect("a request id"),
            reader: Id::new("base").unwrap(),
            network: Id::new("base").unwrap(),
            deadline: Timestamp::new(deadline).unwrap(),
            asked: Asked::MovementStatus {
                movement: Id::new("0xmove").unwrap(),
            },
        }
    }

    /// A worker with a process that never reads: a `sleep` child, and a write queue nobody drains.
    fn worker_with_a_reader_that_never_reads() -> (Worker, std::sync::mpsc::Receiver<Vec<u8>>) {
        let config = Arc::new(ReaderConfig {
            name: Id::new("base").unwrap(),
            network: Id::new("base").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::ChainId {
                id: ChainId::new("8453").unwrap(),
            },
            trust: TrustRule::RpcPool {
                endpoints: vec![RpcEndpoint::new("https://rpc-a.base.example").unwrap()],
                quorum: 1,
            },
            program: "/nonexistent".into(),
            args: Vec::new(),
            statement_key: rutent_conformance::signing::public_key(&SigningKey::from_bytes(
                &[3u8; 32],
            )),
            state_seal_key: None,
            state_dir: None,
            light_client: None,
            limits: ReaderLimits::default(),
        });
        let network = Network {
            resolver: Arc::new(Nowhere),
            connector: Arc::new(Nowhere),
            dialer: Arc::new(Nowhere),
            mapped: Vec::new(),
        };
        let egress =
            ReaderEgress::new(config.clone(), network, Arc::new(MemoryRecords::new())).unwrap();
        let (events, receiver) = std::sync::mpsc::channel();
        let keys: Arc<dyn rutent_prov::keys::Resolver + Send + Sync> = Arc::new(NoKeys);
        let mut worker = Worker::new(
            config,
            keys,
            egress,
            Arc::new(Shared::new()),
            receiver,
            events,
        );
        let child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("a child that never reads");
        let pid = child.id();
        let (writer, queued) = std::sync::mpsc::sync_channel(WRITE_FRAMES);
        worker.running = Some(Running {
            child,
            pid,
            writer,
            unwritten: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            gauge: Arc::new(Gauge::default()),
            workdir: std::env::temp_dir(),
            own_workdir: false,
            confined: true,
            calls: 0,
            background: 0,
            window_from: Instant::now(),
            history: 0,
            history_from: Instant::now(),
        });
        worker.phase = Phase::Ready;
        (worker, queued)
    }

    fn why_down(worker: &Worker) -> Option<&'static str> {
        match &worker.phase {
            Phase::Down { why, .. } => Some(why),
            _ => None,
        }
    }

    // verifies: REQ-MDL-11
    #[test]
    fn a_reader_whose_queue_of_frames_is_full_is_stopped_for_not_reading() {
        // The write side's own bound, with no timing in it: the queue holds `WRITE_FRAMES` frames and nobody takes
        // them, so the next frame finds it full.
        let (mut worker, _queued) = worker_with_a_reader_that_never_reads();
        for _ in 0..WRITE_FRAMES {
            worker.send(&ToReader::Stop);
            assert_eq!(
                why_down(&worker),
                None,
                "within its bound it is not stopped"
            );
        }
        worker.send(&ToReader::Stop);
        assert_eq!(why_down(&worker), Some("reader_stopped_reading"));
    }

    // verifies: REQ-MDL-11
    #[test]
    fn a_burst_of_small_frames_while_the_writer_is_not_yet_draining_does_not_stop_a_reader() {
        // The frame count is not the signal that a reader has stopped reading: the writer thread can be descheduled for
        // a moment while the worker queues what a burst of answers and relayed bytes asks of it. Two hundred small frames
        // wait, nobody taking them, and the reader is not stopped; the bytes bound is the one that stops it (next test).
        let (mut worker, _queued) = worker_with_a_reader_that_never_reads();
        for _ in 0..200 {
            worker.send(&ToReader::Stop);
        }
        assert_eq!(
            why_down(&worker),
            None,
            "a burst is not a reader that doesn't read"
        );
    }

    // verifies: REQ-MDL-11
    #[test]
    fn a_burst_of_large_frames_is_stopped_by_the_bytes_waiting_not_by_their_number() {
        // The memory a reader's queue may hold is the bytes bound, whatever the frames' number: frames of 64 KiB, nobody
        // taking them, are accepted until the bytes waiting would pass `WRITE_BYTES`, well before `WRITE_FRAMES`, and the
        // next one stops the reader.
        let (mut worker, _queued) = worker_with_a_reader_that_never_reads();
        let frame = ToReader::Rpc {
            call: 1,
            result: crate::wire::RpcResult::Agreed {
                body: "x".repeat(64 << 10),
            },
        };
        let size = serde_json::to_vec(&frame).unwrap().len();
        let mut accepted = 0;
        while why_down(&worker).is_none() && accepted < WRITE_FRAMES {
            worker.send(&frame);
            if why_down(&worker).is_none() {
                accepted += 1;
            }
        }
        assert_eq!(why_down(&worker), Some("reader_stopped_reading"));
        assert!(
            accepted < WRITE_FRAMES,
            "stopped by the bytes, not the count"
        );
        assert!(
            accepted * size <= WRITE_BYTES && (accepted + 1) * size > WRITE_BYTES,
            "{accepted} frames of {size} bytes were queued against a bound of {WRITE_BYTES}"
        );
    }

    // verifies: REQ-MDL-11
    #[test]
    fn a_reader_with_more_bytes_waiting_than_its_bound_is_stopped_for_not_reading() {
        // The same bound in bytes: one answer past `WRITE_BYTES` while the reader has read nothing.
        let (mut worker, _queued) = worker_with_a_reader_that_never_reads();
        worker.send(&ToReader::Rpc {
            call: 1,
            result: crate::wire::RpcResult::Agreed {
                body: "x".repeat(WRITE_BYTES),
            },
        });
        assert_eq!(why_down(&worker), Some("reader_stopped_reading"));
    }

    // verifies: REQ-MDL-11
    #[test]
    fn thousands_of_expired_questions_behind_a_slow_one_are_dropped_without_growing_the_workers_stack()
     {
        let config = Arc::new(ReaderConfig {
            name: Id::new("base").unwrap(),
            network: Id::new("base").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            identity: NetworkIdentity::ChainId {
                id: ChainId::new("8453").unwrap(),
            },
            trust: TrustRule::RpcPool {
                endpoints: vec![RpcEndpoint::new("https://rpc-a.base.example").unwrap()],
                quorum: 1,
            },
            program: "/nonexistent".into(),
            args: Vec::new(),
            statement_key: rutent_conformance::signing::public_key(&SigningKey::from_bytes(
                &[3u8; 32],
            )),
            state_seal_key: None,
            state_dir: None,
            light_client: None,
            limits: ReaderLimits {
                pending: MAX_PENDING,
                ..ReaderLimits::default()
            },
        });
        let network = Network {
            resolver: Arc::new(Nowhere),
            connector: Arc::new(Nowhere),
            dialer: Arc::new(Nowhere),
            mapped: Vec::new(),
        };
        let egress =
            ReaderEgress::new(config.clone(), network, Arc::new(MemoryRecords::new())).unwrap();
        let (events, receiver) = std::sync::mpsc::channel();
        let keys: Arc<dyn rutent_prov::keys::Resolver + Send + Sync> = Arc::new(NoKeys);
        let mut worker = Worker::new(
            config,
            keys,
            egress,
            Arc::new(Shared::new()),
            receiver,
            events,
        );

        // The slow question is with the reader; behind it wait as many questions as the bound lets, each of them
        // already past its deadline.
        let slow = question(0, "2099-01-01T00:00:00Z");
        let (slow_reply, slow_replied) = std::sync::mpsc::channel();
        worker.phase = Phase::Asking {
            question: Box::new(slow.clone()),
            reply: slow_reply,
            until: Instant::now() + Duration::from_secs(60),
            tainted: false,
            agreed: false,
        };
        let dead = question(1, "2000-01-01T00:00:00Z");
        let (dead_reply, dead_replied) = std::sync::mpsc::channel();
        let waiting = MAX_PENDING as usize - 1;
        for _ in 0..waiting {
            worker.queue.push_back((dead.clone(), dead_reply.clone()));
        }
        worker.shared.pending.store(waiting + 1, Ordering::SeqCst);

        // The slow one's answer arrives, and the worker takes the next: on a thread whose stack holds a few frames,
        // so one frame per dead question would overflow it and abort the test.
        let answer = serde_json::to_value(ReaderAnswer {
            request: slow.request.clone(),
            network: slow.network.clone(),
            version: Version::new("0.1.0").unwrap(),
            asked: slow.asked.clone(),
            answer: Answered::Unreadable {
                why: Reason::new("slow").unwrap(),
            },
        })
        .unwrap();
        let worker = std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                worker.on_frame(FromReader::Answer { answer });
                worker
            })
            .unwrap()
            .join()
            .expect("the worker's thread ended without overflowing its stack");

        assert!(
            slow_replied.try_recv().unwrap().is_ok(),
            "the slow one answered"
        );
        let dropped: Vec<_> = dead_replied.try_iter().collect();
        assert_eq!(dropped.len(), waiting, "every dead question was replied to");
        assert!(
            dropped
                .iter()
                .all(|r| matches!(r, Err(why) if *why == PAST_DEADLINE))
        );
        assert!(worker.queue.is_empty());
        assert!(matches!(worker.phase, Phase::Ready));
        assert_eq!(worker.shared.pending.load(Ordering::SeqCst), 0);
    }

    // verifies: REQ-MDL-11
    #[test]
    fn reader_whose_frames_wait_past_their_bound_is_stopped() {
        let mut wire = Vec::new();
        let frame = serde_json::to_vec(&FromReader::Log {
            line: "x".repeat(100),
        })
        .unwrap();
        for _ in 0..READ_FRAMES + 10 {
            write_frame(&mut wire, &frame).unwrap();
        }
        // Nobody takes the frames: the worker is busy.
        let (to, from) = std::sync::mpsc::channel();
        let gauge = Gauge::default();
        forward_frames(&mut wire.as_slice(), &to, 7, &gauge, 1 << 20);
        let events: Vec<Event> = from.try_iter().collect();
        assert_eq!(
            events.len(),
            READ_FRAMES + 1,
            "forwarded up to the bound, then stopped"
        );
        assert!(matches!(
            events.last(),
            Some(Event::Gone(7, "reader_hit_a_limit"))
        ));

        // By bytes: four frames' worth of the largest frame.
        let (to, from) = std::sync::mpsc::channel();
        forward_frames(&mut wire.as_slice(), &to, 8, &Gauge::default(), frame.len());
        let events: Vec<Event> = from.try_iter().collect();
        assert_eq!(events.len(), 5);
        assert!(matches!(
            events.last(),
            Some(Event::Gone(8, "reader_hit_a_limit"))
        ));
    }
}
