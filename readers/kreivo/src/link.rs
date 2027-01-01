//! The reader's one channel to the reader host (`rutent_reader_host::wire`), shared by every thread of the reader.
//!
//! The reader has no network of its own: every connection its light client makes is the host's to open, under the
//! host's rule by protocol and port and its cap on connections. A connection is a stream both ways: a send is
//! written and waits for nothing, and what the peer gives arrives as `Received` frames, which [`Link::handle`] puts in
//! the connection's own buffer and wakes whoever waits to read it.
//!
//! One thread reads the host's frames ([`Link::dispatch`]) and hands each to [`Link::handle`]; anything may write
//! ([`Link::send`]), one frame at a time.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::history::{Archive, Call, Reply};
use futures_channel::oneshot;
use rutent_contracts::reader::ReaderQuestion;
use rutent_reader_host::config::Protocol;
use rutent_reader_host::wire::{
    FromReader, HistoryResult, OpenResult, ReceiveResult, SealResult, ToReader, read_frame,
    write_frame,
};
use serde_json::Value;

/// The most bytes of a connection's inbound buffer: a peer that outpaces the light client is closed on, so the buffer
/// stays bounded.
pub const MAX_BUFFERED: usize = 8 << 20;

/// The most bytes of one `Send` frame. Longer writes are split.
pub const MAX_SEND: usize = 64 << 10;

/// The longest frame the host may send the reader.
const MAX_FRAME: usize = 1 << 24;

/// One open connection's inbound side.
#[derive(Debug, Default)]
pub struct Conn {
    inner: Mutex<ConnInner>,
}

#[derive(Debug, Default)]
struct ConnInner {
    buffer: VecDeque<u8>,
    closed: bool,
    waker: Option<Waker>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A thread that panicked while holding a lock can't make the state it guards worse than the panic did: carry on.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Conn {
    /// Reads what has arrived, up to `out.len()`; `Pending` until something has, `Ready(0)` once the connection is
    /// closed and drained.
    pub fn poll_read(&self, cx: &mut Context<'_>, out: &mut [u8]) -> Poll<usize> {
        let mut inner = lock(&self.inner);
        if inner.buffer.is_empty() {
            if inner.closed {
                return Poll::Ready(0);
            }
            inner.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let n = out.len().min(inner.buffer.len());
        for (slot, byte) in out.iter_mut().zip(inner.buffer.drain(..n)) {
            *slot = byte;
        }
        Poll::Ready(n)
    }

    /// Whether the connection is gone: the peer ended it, a send on it failed, or it outpaced its buffer.
    pub fn is_closed(&self) -> bool {
        lock(&self.inner).closed
    }

    fn push(&self, bytes: &[u8]) {
        let mut inner = lock(&self.inner);
        if inner.closed {
            return;
        }
        if inner.buffer.len() + bytes.len() > MAX_BUFFERED {
            // A peer faster than the reader can read: end the connection rather than grow without bound.
            inner.closed = true;
            inner.buffer.clear();
        } else {
            inner.buffer.extend(bytes);
        }
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
    }

    fn close(&self) {
        let mut inner = lock(&self.inner);
        inner.closed = true;
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
    }
}

type Output = Box<dyn Write + Send>;

/// What opening a connection comes to: its number and inbound side, or the host's reason for refusing.
pub type Opened = Result<(u64, Arc<Conn>), String>;

/// The reader's side of the wire.
pub struct Link {
    output: Mutex<Output>,
    next_call: AtomicU64,
    shared: Mutex<Shared>,
    /// Set once the host asks the reader to stop.
    stopping: AtomicBool,
}

#[derive(Default)]
struct Shared {
    opens: HashMap<u64, oneshot::Sender<Opened>>,
    seals: HashMap<u64, oneshot::Sender<Result<String, String>>>,
    checks: HashMap<u64, oneshot::Sender<bool>>,
    conns: HashMap<u64, Arc<Conn>>,
    history: HashMap<u64, oneshot::Sender<Result<String, String>>>,
    /// Set once the host's end of the wire is gone: nothing more is waited for.
    closed: bool,
}

impl Link {
    /// A link writing to `output`.
    pub fn new(output: impl Write + Send + 'static) -> Arc<Self> {
        Arc::new(Link {
            output: Mutex::new(Box::new(output)),
            next_call: AtomicU64::new(1),
            shared: Mutex::new(Shared::default()),
            stopping: AtomicBool::new(false),
        })
    }

    /// Whether the host has asked the reader to stop: it saves and exits, with the wire still open.
    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// Writes one frame. An error is the host's end of the wire gone: the reader has nothing left to serve.
    pub fn send(&self, frame: &FromReader) -> io::Result<()> {
        let bytes = serde_json::to_vec(frame).map_err(io::Error::other)?;
        write_frame(&mut *lock(&self.output), &bytes)
    }

    fn call(&self) -> u64 {
        self.next_call.fetch_add(1, Ordering::Relaxed)
    }

    /// Writes a line for the host's log of this reader. A failed write is ignored: logging is not worth stopping for.
    pub fn log(&self, line: impl Into<String>) {
        let _ = self.send(&FromReader::Log { line: line.into() });
    }

    /// Asks the host to open a connection. It resolves to the connection's number and its inbound side, or the host's
    /// reason for refusing.
    pub fn open(
        &self,
        protocol: Protocol,
        host: String,
        port: u16,
    ) -> impl std::future::Future<Output = Opened> + Send + use<> {
        let call = self.call();
        let (tx, rx) = oneshot::channel();
        lock(&self.shared).opens.insert(call, tx);
        let sent = self.send(&FromReader::Open {
            call,
            protocol,
            host,
            port,
        });
        if sent.is_err() {
            lock(&self.shared).opens.remove(&call);
        }
        async move {
            sent.map_err(|e| e.to_string())?;
            rx.await.unwrap_or_else(|_| Err("link_closed".to_owned()))
        }
    }

    /// Writes bytes on connection `conn`, in frames of at most [`MAX_SEND`].
    pub fn write(&self, conn: u64, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(MAX_SEND) {
            self.send(&FromReader::Send {
                conn,
                bytes: chunk.to_vec(),
            })?;
        }
        Ok(())
    }

    /// Closes connection `conn`: the host closes it, and nothing more arrives on it.
    pub fn close(&self, conn: u64) {
        // The lock is let go before the host is written to: a write that waits on the host must not hold what the
        // thread reading the host's frames needs.
        let removed = lock(&self.shared).conns.remove(&conn);
        if let Some(c) = removed {
            c.close();
            let _ = self.send(&FromReader::Close { conn });
        }
    }

    /// Asks the host to seal the saved state whose SHA-256 digest is `digest` (lower-case hex).
    pub fn seal(
        &self,
        digest: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> + Send + use<> {
        let call = self.call();
        let (tx, rx) = oneshot::channel();
        lock(&self.shared).seals.insert(call, tx);
        let sent = self.send(&FromReader::Seal {
            call,
            digest: digest.to_owned(),
        });
        if sent.is_err() {
            lock(&self.shared).seals.remove(&call);
        }
        async move {
            sent.map_err(|e| e.to_string())?;
            rx.await.unwrap_or_else(|_| Err("link_closed".to_owned()))
        }
    }

    /// Asks the host whether `seal` is its seal of the state whose digest is `digest`.
    pub fn check_seal(
        &self,
        digest: &str,
        seal: &str,
    ) -> impl std::future::Future<Output = bool> + Send + use<> {
        let call = self.call();
        let (tx, rx) = oneshot::channel();
        lock(&self.shared).checks.insert(call, tx);
        let sent = self.send(&FromReader::CheckSeal {
            call,
            digest: digest.to_owned(),
            seal: seal.to_owned(),
        });
        if sent.is_err() {
            lock(&self.shared).checks.remove(&call);
        }
        async move { sent.is_ok() && rx.await.unwrap_or(false) }
    }

    /// Asks the host to post `body` to the history source `endpoint`. It resolves to the answer's body, or why there
    /// is none.
    pub fn history(
        &self,
        endpoint: &str,
        body: String,
    ) -> impl std::future::Future<Output = Result<String, String>> + Send + use<> {
        let call = self.call();
        let (tx, rx) = oneshot::channel();
        {
            let mut shared = lock(&self.shared);
            if !shared.closed {
                shared.history.insert(call, tx);
            }
        }
        let sent = self.send(&FromReader::History {
            call,
            endpoint: endpoint.to_owned(),
            body,
        });
        if sent.is_err() {
            lock(&self.shared).history.remove(&call);
        }
        async move {
            sent.map_err(|e| e.to_string())?;
            rx.await.unwrap_or_else(|_| Err("link_closed".to_owned()))
        }
    }

    /// Whether the host's end of the wire is gone.
    pub fn closed(&self) -> bool {
        lock(&self.shared).closed
    }

    /// Takes one frame from the host. A question goes to `questions`; everything else completes what waits for it.
    pub fn handle(&self, frame: ToReader, questions: &Sender<ReaderQuestion>) {
        let mut shared = lock(&self.shared);
        match frame {
            ToReader::Question { question } => {
                let _ = questions.send(question);
            }
            ToReader::Opened { call, result } => {
                // A connection the host opened for a call the reader no longer waits for (it has none, or it gave the
                // opening up) holds a slot of the host's cap for as long as the reader lives: it is closed.
                let leaked = match (shared.opens.remove(&call), result) {
                    (None, OpenResult::Open { conn }) => Some(conn),
                    (None, OpenResult::Refused { .. }) => None,
                    (Some(waiting), OpenResult::Open { conn }) => {
                        let c = Arc::new(Conn::default());
                        shared.conns.insert(conn, c.clone());
                        match waiting.send(Ok((conn, c))) {
                            Ok(()) => None,
                            Err(_) => {
                                shared.conns.remove(&conn);
                                Some(conn)
                            }
                        }
                    }
                    (Some(waiting), OpenResult::Refused { why }) => {
                        let _ = waiting.send(Err(why));
                        None
                    }
                };
                if let Some(conn) = leaked {
                    drop(shared);
                    let _ = self.send(&FromReader::Close { conn });
                }
            }
            ToReader::Sealed { call, result } => {
                if let Some(waiting) = shared.seals.remove(&call) {
                    let _ = waiting.send(match result {
                        SealResult::Sealed { seal } => Ok(seal),
                        SealResult::Refused { why } => Err(why),
                    });
                }
            }
            ToReader::SealChecked { call, holds } => {
                if let Some(waiting) = shared.checks.remove(&call) {
                    let _ = waiting.send(holds);
                }
            }
            ToReader::Received { conn, result } => match result {
                ReceiveResult::Bytes { bytes } => {
                    if let Some(c) = shared.conns.get(&conn) {
                        c.push(&bytes);
                        // A peer that outpaced its buffer is closed: tell the host too.
                        if c.is_closed() {
                            shared.conns.remove(&conn);
                            drop(shared);
                            let _ = self.send(&FromReader::Close { conn });
                        }
                    }
                }
                ReceiveResult::Closed => {
                    if let Some(c) = shared.conns.remove(&conn) {
                        c.close();
                    }
                }
            },
            ToReader::History { call, result } => {
                if let Some(waiting) = shared.history.remove(&call) {
                    let _ = waiting.send(match result {
                        HistoryResult::Answered { body } => Ok(body),
                        HistoryResult::Unreadable { why } => Err(why),
                    });
                }
            }
            // A second Start is not on this wire: ignore it.
            ToReader::Start { .. } | ToReader::Rpc { .. } => {}
            // The host's clean shutdown (`T-031-02`): the serving loop saves the state and exits, while the host holds
            // the wire open.
            ToReader::Stop => self.stopping.store(true, Ordering::Release),
        }
    }

    /// The host's end of the wire is gone: every connection is, and nothing that waits for the host will be answered.
    pub fn shut(&self) {
        let mut shared = lock(&self.shared);
        for (_, c) in shared.conns.drain() {
            c.close();
        }
        shared.opens.clear();
        shared.seals.clear();
        shared.checks.clear();
        shared.history.clear();
        shared.closed = true;
    }

    /// Reads the host's frames until its end of the wire closes or breaks, handing each to [`Link::handle`].
    pub fn dispatch(&self, mut input: impl Read, questions: &Sender<ReaderQuestion>) {
        while let Ok(Some(bytes)) = read_frame(&mut input, MAX_FRAME) {
            match serde_json::from_slice::<ToReader>(&bytes) {
                Ok(frame) => self.handle(frame, questions),
                Err(_) => break,
            }
        }
        self.shut();
    }
}

/// The longest the reader waits for the host to answer a history call, which the host gives up on well before.
const HISTORY_ANSWER: std::time::Duration = std::time::Duration::from_secs(60);

/// A light client's history sources, asked through the host over the link.
pub struct LinkArchive {
    link: Arc<Link>,
    endpoints: Vec<String>,
    current: usize,
    flying: Vec<Flying>,
}

/// A history call the host has not answered.
struct Flying {
    id: usize,
    begun: Instant,
    answer: Pin<Box<dyn Future<Output = Result<String, String>> + Send>>,
}

impl LinkArchive {
    /// The sources the trust rule names, as it writes them, asked over `link`.
    pub fn new(link: Arc<Link>, endpoints: Vec<String>) -> Self {
        LinkArchive {
            link,
            endpoints,
            current: 0,
            flying: Vec::new(),
        }
    }
}

/// The result of a JSON-RPC answer's body.
fn result_of(body: &str) -> Result<Value, String> {
    let mut value: Value =
        serde_json::from_str(body).map_err(|_| "the answer is not JSON".to_owned())?;
    match value.get_mut("result") {
        Some(result) => Ok(result.take()),
        None => Err("the source answered with no result".to_owned()),
    }
}

impl Archive for LinkArchive {
    fn send(&mut self, id: usize, call: &Call) {
        let Some(endpoint) = self.endpoints.get(self.current) else {
            return;
        };
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": call.method,
            "params": call.params,
        });
        self.flying.push(Flying {
            id,
            begun: Instant::now(),
            answer: Box::pin(self.link.history(endpoint, body.to_string())),
        });
    }

    fn next(&mut self) -> Option<(usize, Reply)> {
        // The first is the one sent longest ago: its time runs out first.
        let left = HISTORY_ANSWER.saturating_sub(self.flying.first()?.begun.elapsed());
        let flying = &mut self.flying;
        let answered = futures_lite::future::poll_fn(|context| {
            for (at, call) in flying.iter_mut().enumerate() {
                if let Poll::Ready(answer) = call.answer.as_mut().poll(context) {
                    return Poll::Ready((at, answer));
                }
            }
            Poll::Pending
        });
        let (at, answer) =
            futures_lite::future::block_on(futures_lite::future::or(answered, async {
                smol::Timer::after(left).await;
                (0, Err("no answer in time".to_owned()))
            }));
        let call = self.flying.remove(at);
        Some((
            call.id,
            Reply {
                result: answer.and_then(|body| result_of(&body)),
                took: call.begun.elapsed(),
                at: Instant::now(),
            },
        ))
    }

    fn sources(&self) -> usize {
        self.endpoints.len().max(1)
    }

    fn distrust(&mut self) {
        self.current = (self.current + 1) % self.endpoints.len().max(1);
    }
}

/// The most frames the reader keeps between reading the host's wire and acting on it: a loose bound, far above what
/// [`QUEUE_BYTES`] of the smallest frame the host sends would hold, so that the bytes are what stops a reader and a burst
/// of small frames is not mistaken for one that has stopped acting on them.
pub const QUEUE_FRAMES: usize = 1 << 20;

/// The most bytes of frames the reader keeps between reading the host's wire and acting on it, counted in the frames'
/// own bytes as they came (the host's JSON, a byte of a connection's data being about 3.6 of them). A running reader
/// holds at most this much of it beside what its light client holds, against the 12.5 GiB the host's task cap leaves
/// the readers together (`task_bytes`): 64 MiB is a small part of it, and about 18 MiB of a peer's own bytes.
pub const QUEUE_BYTES: usize = 64 << 20;

/// The exit status of a reader whose queue of the host's frames overflowed, or whose wire broke.
pub const EXIT_QUEUE_FULL: i32 = 6;

/// How often, at most, the reader says on its standard error that its queue is more than half full.
const HALF_FULL_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Says `line` on the standard error, and goes on if it can't: a reader whose standard error is closed or broken must
/// still do what it was about to do (`eprintln!` panics there).
fn say(line: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

/// The bound of the queue between the reader's two threads on the host's wire, and what the reader does when it is
/// passed, or when the wire breaks (a frame longer than the reader reads, or one it cannot read): [`Queue::default`]
/// says why on its standard error and exits with [`EXIT_QUEUE_FULL`]. The end of the wire is a clean end, not a fault.
/// A frame is never dropped: the host counts on every one it sent, and a reader that lost one would answer from a wire
/// that is not the host's.
#[derive(Clone)]
pub struct Queue {
    /// The most frames waiting.
    pub frames: usize,
    /// The most bytes waiting.
    pub bytes: usize,
    /// What happens when either is passed, or the wire breaks, given why.
    pub on_fault: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Default for Queue {
    fn default() -> Self {
        Queue {
            frames: QUEUE_FRAMES,
            bytes: QUEUE_BYTES,
            on_fault: Arc::new(|why| {
                say(&format!(
                    "the reader cannot go on with the host's wire: {why}; exiting"
                ));
                std::process::exit(EXIT_QUEUE_FULL);
            }),
        }
    }
}

/// Reads the host's wire on its own thread from the first instant, and acts on it on another: a thread that only reads
/// can't be stopped by anything the reader does with a frame (a lock, a write to the host, the light client's work), so
/// the host's own queue of frames for the reader (at most `WRITE_FRAMES`, bounded on purpose) never fills because the
/// reader is busy. What it reads waits in `queue`; past either bound the reader exits (see [`Queue`]).
pub fn spawn_dispatch(
    link: Arc<Link>,
    mut input: impl Read + Send + 'static,
    questions: Sender<ReaderQuestion>,
    queue: Queue,
) -> io::Result<[JoinHandle<()>; 2]> {
    // Unbounded in itself: what bounds it is the bytes waiting, counted below as each frame is added, and the frames
    // waiting, a count far above what [`QUEUE_BYTES`] of the smallest frame the host sends would hold.
    let (to_handler, frames): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = std::sync::mpsc::channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let waiting_frames = Arc::new(AtomicUsize::new(0));
    let (counted, counted_frames) = (waiting.clone(), waiting_frames.clone());
    let on_fault = queue.on_fault.clone();
    let drain = std::thread::Builder::new()
        .name("reader-drain".to_owned())
        .spawn(move || {
            let mut said = None::<std::time::Instant>;
            loop {
                let bytes = match read_frame(&mut input, MAX_FRAME) {
                    Ok(Some(bytes)) => bytes,
                    // The wire ended (or the host is gone mid-frame): dropping the sender ends the handler once what
                    // waits is done.
                    Ok(None) => return,
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                        (queue.on_fault)(&format!("a frame longer than {MAX_FRAME} bytes"));
                        return;
                    }
                    Err(_) => return,
                };
                let size = bytes.len();
                let held = counted.fetch_add(size, Ordering::SeqCst) + size;
                let frames_held = counted_frames.fetch_add(1, Ordering::SeqCst) + 1;
                if held > queue.bytes {
                    (queue.on_fault)(&format!("more than {} bytes waiting", queue.bytes));
                    return;
                }
                if frames_held > queue.frames {
                    (queue.on_fault)(&format!("more than {} frames waiting", queue.frames));
                    return;
                }
                if to_handler.send(bytes).is_err() {
                    return;
                }
                // How close the reader runs, said on the standard error (never through the link: a write to the host can
                // wait, and this thread never does).
                if (held > queue.bytes / 2 || frames_held > queue.frames / 2)
                    && said.is_none_or(|at| at.elapsed() >= HALF_FULL_EVERY)
                {
                    said = Some(std::time::Instant::now());
                    say(&format!(
                        "the reader's queue of the host's frames is over half full: {frames_held} frames, {held} bytes"
                    ));
                }
            }
        })?;
    let handler = std::thread::Builder::new()
        .name("reader-link".to_owned())
        .spawn(move || {
            for bytes in frames {
                waiting.fetch_sub(bytes.len(), Ordering::SeqCst);
                waiting_frames.fetch_sub(1, Ordering::SeqCst);
                match serde_json::from_slice::<ToReader>(&bytes) {
                    Ok(frame) => link.handle(frame, &questions),
                    Err(_) => {
                        on_fault("a frame of the host's that the reader cannot read");
                        break;
                    }
                }
            }
            link.shut();
        })?;
    Ok([drain, handler])
}
