//! The light client's platform: smoldot-light's [`PlatformRef`] over the reader host's streaming relay (`T-031-02`
//! parts 5 and 6).
//!
//! The reader's process has no socket and no route out, so none of what smoldot's own platform does (open TCP
//! connections, resolve names) is possible here. Every connection is the host's to open ([`Link::open`]), by the rule
//! of protocol and port the listing declares and under its cap on connections; the reader sees a byte stream and
//! nothing of the address behind it. Only TCP peers are used (the network's p2p ports): smoldot encrypts those itself.
//! A WebSocket peer needs TLS, which this reader doesn't carry, so it is declared unsupported and smoldot never tries
//! one.
//!
//! What it does itself, with the threads and sleeps the jail's reader role allows: timers (`smol`'s) and a small pool
//! of threads that run the light client's tasks.

use std::borrow::Cow;
use std::fmt;
use std::future::Future;
use std::io;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, UNIX_EPOCH};

use futures_util::future::{self, FutureExt as _};
use futures_util::io::{AsyncRead, AsyncWrite};
use rutent_reader_host::config::Protocol;
use smoldot_light::platform::{
    Address, ConnectionType, LogLevel, MultiStreamAddress, MultiStreamWebRtcConnection,
    PlatformRef, SubstreamDirection, with_buffers,
};

use crate::link::{Conn, Link};

/// How many threads run the light client's tasks.
pub const THREADS: usize = 2;

/// The platform: the link to the host, and the executor of the light client's tasks. Cloning it shares them.
#[derive(Clone)]
pub struct HostPlatform(Arc<Inner>);

struct Inner {
    link: Arc<Link>,
    client_name: String,
    client_version: String,
    executor: Arc<smol::Executor<'static>>,
    shutdown: event_listener::Event,
    /// Set once the light client says it started a chain from a saved database.
    from_database: AtomicBool,
}

impl HostPlatform {
    /// A platform over `link`, with its executor threads started.
    ///
    /// # Panics
    ///
    /// Panics if a thread can't be started: a reader that can't run its light client has nothing to serve.
    pub fn new(link: Arc<Link>, client_name: String, client_version: String) -> Self {
        let executor = Arc::new(smol::Executor::new());
        let shutdown = event_listener::Event::new();
        for n in 0..THREADS {
            let on_shutdown = shutdown.listen();
            let executor = executor.clone();
            std::thread::Builder::new()
                .name(format!("kreivo-light-{n}"))
                .spawn(move || smol::block_on(executor.run(on_shutdown)))
                .expect("a thread for the light client");
        }
        HostPlatform(Arc::new(Inner {
            link,
            client_name,
            client_version,
            executor,
            shutdown,
            from_database: AtomicBool::new(false),
        }))
    }

    /// Whether the light client has said that it started a chain from a saved database. smoldot-light drops a database
    /// it can't decode without an error and starts from the chain spec, and its log line is the only place it says
    /// which it did.
    pub fn started_from_database(&self) -> bool {
        self.0.from_database.load(Ordering::SeqCst)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.shutdown.notify(usize::MAX);
    }
}

/// A connection the host relays: bytes in through [`Conn`], bytes out through the link.
pub struct HostSocket {
    link: Arc<Link>,
    id: u64,
    conn: Arc<Conn>,
}

impl HostSocket {
    /// The socket of connection `id`, as the link opened it.
    pub fn new(link: Arc<Link>, id: u64, conn: Arc<Conn>) -> Self {
        HostSocket { link, id, conn }
    }
}

impl AsyncRead for HostSocket {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        self.conn.poll_read(cx, buf).map(Ok)
    }
}

impl AsyncWrite for HostSocket {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.conn.is_closed() {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Poll::Ready(self.link.write(self.id, buf).map(|()| buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.link.close(self.id);
        Poll::Ready(Ok(()))
    }
}

impl Drop for HostSocket {
    fn drop(&mut self) {
        self.link.close(self.id);
    }
}

type Connecting = future::BoxFuture<'static, Result<HostSocket, io::Error>>;

/// A stream of the light client: a connection, buffered the way smoldot reads and writes it.
#[pin_project::pin_project]
pub struct Stream(#[pin] with_buffers::WithBuffers<Connecting, HostSocket, Instant>);

/// Whether a line of the light client is, whole, the one that says a relay chain was started from a saved database:
/// `Chain initialization complete for <chain>. Name: <name>. Genesis hash: <hash>. Database starting at: <hash>
/// (#<number>)`, from `smoldot`. Anything else, a line in other words or another shape included, says nothing, and the
/// reader then holds the compiled checkpoint to its own age. The tests with the real light client hold the pinned
/// revision to this line.
fn says_database_root(target: &str, message: &str) -> bool {
    target == "smoldot"
        && message
            .strip_prefix("Chain initialization complete for ")
            .and_then(|rest| rest.rsplit_once(". Database starting at: "))
            .and_then(|(_, root)| root.split_once(" (#"))
            .is_some_and(|(hash, number)| {
                hash.starts_with("0x")
                    && !hash.contains(' ')
                    && number
                        .strip_suffix(')')
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
}

impl PlatformRef for HostPlatform {
    type Delay = future::Map<smol::Timer, fn(Instant)>;
    type Instant = Instant;
    type MultiStream = std::convert::Infallible;
    type Stream = Stream;
    type StreamConnectFuture = future::Ready<Self::Stream>;
    type MultiStreamConnectFuture = future::Pending<MultiStreamWebRtcConnection<Self::MultiStream>>;
    type ReadWriteAccess<'a> = with_buffers::ReadWriteAccess<'a, Instant>;
    type StreamUpdateFuture<'a> = future::BoxFuture<'a, ()>;
    type StreamErrorRef<'a> = &'a io::Error;
    type NextSubstreamFuture<'a> = future::Pending<Option<(Self::Stream, SubstreamDirection)>>;

    fn now_from_unix_epoch(&self) -> Duration {
        UNIX_EPOCH.elapsed().unwrap_or_default()
    }

    fn now(&self) -> Self::Instant {
        Instant::now()
    }

    fn fill_random_bytes(&self, buffer: &mut [u8]) {
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), buffer);
    }

    fn sleep(&self, duration: Duration) -> Self::Delay {
        smol::Timer::after(duration).map(|_| ())
    }

    fn sleep_until(&self, when: Self::Instant) -> Self::Delay {
        smol::Timer::at(when).map(|_| ())
    }

    fn spawn_task(&self, _task_name: Cow<str>, task: impl Future<Output = ()> + Send + 'static) {
        // The executor's threads run while any task holds the platform, as smoldot's own platform has it.
        let keep_alive = self.clone();
        self.0
            .executor
            .spawn(
                AssertUnwindSafe(async move {
                    task.await;
                    drop(keep_alive);
                })
                .catch_unwind(),
            )
            .detach();
    }

    fn log<'a>(
        &self,
        log_level: LogLevel,
        log_target: &'a str,
        message: &'a str,
        key_values: impl Iterator<Item = (&'a str, &'a dyn fmt::Display)>,
    ) {
        // Said once per chain, as the chain is added (`started_from_database`).
        if says_database_root(log_target, message) {
            self.0.from_database.store(true, Ordering::SeqCst);
        }
        // Errors and warnings only: the host's log of this reader is not for a light client's chatter.
        let level = match log_level {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            _ => return,
        };
        let mut line = format!("{level} {log_target}: {message}");
        for (n, (key, value)) in key_values.enumerate() {
            line.push_str(if n == 0 { "; " } else { ", " });
            line.push_str(&format!("{key}={value}"));
        }
        line.truncate(line.floor_char_boundary(1024));
        self.0.link.log(line);
    }

    fn client_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.0.client_name)
    }

    fn client_version(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.0.client_version)
    }

    fn supports_connection_type(&self, connection_type: ConnectionType) -> bool {
        matches!(
            connection_type,
            ConnectionType::TcpIpv4 | ConnectionType::TcpIpv6 | ConnectionType::TcpDns
        )
    }

    fn connect_stream(&self, address: Address) -> Self::StreamConnectFuture {
        let (host, port) = match address {
            Address::TcpDns { hostname, port } => (hostname.to_string(), port),
            Address::TcpIp { ip, port } => (ip.to_string(), port),
            // Never asked for: `supports_connection_type` says no to the rest.
            _ => unreachable!(),
        };
        let link = self.0.link.clone();
        let connecting: Connecting = Box::pin(async move {
            let (id, conn) = link
                .open(Protocol::P2p, host, port)
                .await
                .map_err(|why| io::Error::new(io::ErrorKind::ConnectionRefused, why))?;
            Ok(HostSocket::new(link, id, conn))
        });
        future::ready(Stream(with_buffers::WithBuffers::new(connecting)))
    }

    fn connect_multistream(&self, _address: MultiStreamAddress) -> Self::MultiStreamConnectFuture {
        // Never asked for: no multi-stream connection type is supported.
        unreachable!()
    }

    fn open_out_substream(&self, connection: &mut Self::MultiStream) {
        match *connection {}
    }

    fn next_substream(&self, connection: &mut Self::MultiStream) -> Self::NextSubstreamFuture<'_> {
        match *connection {}
    }

    fn read_write_access<'a>(
        &self,
        stream: Pin<&'a mut Self::Stream>,
    ) -> Result<Self::ReadWriteAccess<'a>, &'a io::Error> {
        stream.project().0.read_write_access(Instant::now())
    }

    fn wait_read_write_again<'a>(
        &self,
        stream: Pin<&'a mut Self::Stream>,
    ) -> Self::StreamUpdateFuture<'a> {
        Box::pin(stream.project().0.wait_read_write_again(|when| async move {
            smol::Timer::at(when).await;
        }))
    }
}
