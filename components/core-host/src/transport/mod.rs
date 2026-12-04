//! Core's one contract over an authenticated transport (`T-030-03`, `REQ-OPS-5`, `AC-25`): `core-internal`'s commands
//! and reads, as JSON over HTTPS with client certificates.
//!
//! **Authenticate first.** A connection's handshake holds the caller's certificate to the operator's root through an
//! accepted intermediate ([`tls`]); one that fails it is closed, and nothing is read from it. Only then is a request
//! read, and handed, with the login the certificate names, to the one thread that holds Core ([`serve`]), where the
//! core host maps the login to its actor and refuses a revoked one before any entry point ([`crate::calls`]). So an
//! unauthenticated call never reaches an entry point: an anonymous trail read appends nothing to the log, and can't
//! grow it. The transport authorises nothing: Core's policy decides every action.
//!
//! **One caller at a time.** Each connection runs on its own thread up to its request; Core takes the calls one by one,
//! on the thread that holds it, in the order they came, as it takes its schedule's.
//!
//! **One contract for humans and agents** (`REQ-OPS-5`): an agent calls it as plain HTTPS ([`http`]), and the staff's
//! command-line client, `rutent-core-call`, speaks the same requests through [`client`].

pub mod client;
pub mod http;
pub mod tls;

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustls::{ServerConnection, StreamOwned};

pub use tls::{LOGIN_PREFIX, TlsRefused, TransportTls, login_of};

use crate::CoreHost;
use http::{MAX_BODY, Request, Unread, read_body, read_head, write_answer};

/// The most connections the transport serves at once; one more is closed unread.
pub const MAX_CONNECTIONS: usize = 64;

/// How long a handshake and its request may take, together, from the connection's accept: a deadline, not a bound on
/// each read, so a peer that trickles its bytes holds its slot no longer than this. Writing the answer has as long
/// again.
pub const HANDSHAKE: Duration = Duration::from_secs(10);

/// How long a caller waits for Core's answer before it is told Core is unavailable. Such a 503 says nothing either
/// way: the call is still in Core's queue and may be carried out, so a caller reads the trail before it sends it again.
pub const ANSWER: Duration = Duration::from_secs(60);

/// The transport's bounds on its connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// [`MAX_CONNECTIONS`] by default.
    pub connections: usize,
    /// [`HANDSHAKE`] by default.
    pub handshake: Duration,
    /// [`ANSWER`] by default.
    pub answer: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            connections: MAX_CONNECTIONS,
            handshake: HANDSHAKE,
            answer: ANSWER,
        }
    }
}

/// A connection's socket held to one deadline: before each read and write its timeout is set to what is left, and
/// once the deadline has passed every read and write fails, however slowly the peer sends.
struct Deadlined {
    tcp: TcpStream,
    deadline: Instant,
}

impl Deadlined {
    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "past the connection's deadline",
            ))
        } else {
            Ok(left)
        }
    }
}

impl Read for Deadlined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.left()?))?;
        self.tcp.read(buf)
    }
}

impl Write for Deadlined {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.left()?))?;
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// The call that admits a provider's release (`T-030-16`): the one call whose body may be larger than [`MAX_BODY`].
pub const ADMIT_RELEASE: &str = "admit_release";

/// What the transport holds an admission's call to before it reads a byte of its body (`T-030-16`, the engineer's
/// ruling (a)): the logins the deployment's register lists for the permission `change:admit_release`, the register
/// policy reads, so a caller without it is refused at the header with nothing read. This is an early refusal alone,
/// never a second policy: Core's policy still decides every admission, and may refuse one this lets through. The body
/// is read under its own hard cap, failing at the cap, within its own read deadline, one admission at a time.
///
/// The logins are read from the settings once, as the host starts. A login granted `change:admit_release` later, by
/// `grant_permission`, is refused here until the host starts again: this fails closed. One whose permission is revoked
/// later is let through here, and Core's policy refuses it once its body is read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Admission {
    /// The logins the register lists for `change:admit_release`.
    pub admitters: std::collections::BTreeSet<String>,
    /// The largest admission body, in bytes.
    pub cap: usize,
    /// How long an admission's body may take to read, counted from when its head has been read (the handshake and the
    /// head stay under the connection's deadline from the accept).
    pub read: Duration,
}

impl Admission {
    /// The admission's bounds the settings name: the logins the register lists for `change:admit_release`, and the
    /// releases' body cap and read deadline.
    pub fn from_settings(settings: &crate::Settings) -> Self {
        Admission {
            admitters: settings
                .registers
                .permissions
                .iter()
                .filter(|held| held.permission == "change:admit_release")
                .map(|held| held.acts.clone())
                .collect(),
            cap: settings.releases.max_admission_bytes,
            read: Duration::from_secs(settings.releases.admission_read_seconds),
        }
    }
}

/// A call the transport authenticated, for Core to answer.
#[derive(Debug)]
pub struct Asked {
    /// The login the caller's certificate names.
    pub login: String,
    /// The request.
    pub request: Request,
    reply: SyncSender<(u16, Vec<u8>)>,
}

impl Asked {
    /// Answers the call: its status and its JSON body.
    pub fn answer(self, status: u16, body: Vec<u8>) {
        let _ = self.reply.send((status, body));
    }
}

/// The transport, listening; it stops when dropped.
#[derive(Debug)]
pub struct Transport {
    address: SocketAddr,
    stopping: Arc<AtomicBool>,
    accepting: Option<JoinHandle<()>>,
}

impl Transport {
    /// Listens on `listen` with `tls`, and answers the calls it authenticates through the receiver it hands back.
    ///
    /// # Errors
    ///
    /// Where it can't listen there.
    pub fn start(
        listen: SocketAddr,
        tls: TransportTls,
    ) -> std::io::Result<(Transport, Receiver<Asked>)> {
        Self::start_with(listen, tls, Limits::default())
    }

    /// [`Transport::start`], with `limits` in place of the defaults.
    ///
    /// # Errors
    ///
    /// Where it can't listen there.
    pub fn start_with(
        listen: SocketAddr,
        tls: TransportTls,
        limits: Limits,
    ) -> std::io::Result<(Transport, Receiver<Asked>)> {
        Self::start_admitting(listen, tls, limits, Admission::default())
    }

    /// [`Transport::start_with`], an admission's call held to `admission` (`T-030-16`). With the default, no login may
    /// admit, and every admission is refused at its header.
    ///
    /// # Errors
    ///
    /// Where it can't listen there.
    pub fn start_admitting(
        listen: SocketAddr,
        tls: TransportTls,
        limits: Limits,
        admission: Admission,
    ) -> std::io::Result<(Transport, Receiver<Asked>)> {
        let listener = TcpListener::bind(listen)?;
        let address = listener.local_addr()?;
        let stopping = Arc::new(AtomicBool::new(false));
        let (asks, asked) = mpsc::channel();
        let stop = Arc::clone(&stopping);
        let admission = Arc::new(admission);
        let accepting = std::thread::spawn(move || {
            accept(&listener, &tls, &asks, &stop, limits, &admission);
        });
        Ok((
            Transport {
                address,
                stopping,
                accepting: Some(accepting),
            },
            asked,
        ))
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the listener so it reads the flag.
        let _ = TcpStream::connect(self.address);
        if let Some(accepting) = self.accepting.take() {
            let _ = accepting.join();
        }
    }
}

fn accept(
    listener: &TcpListener,
    tls: &TransportTls,
    asks: &Sender<Asked>,
    stopping: &AtomicBool,
    limits: Limits,
    admission: &Arc<Admission>,
) {
    let open = Arc::new(AtomicUsize::new(0));
    // One admission at a time, across every connection.
    let admitting = Arc::new(AtomicBool::new(false));
    for stream in listener.incoming() {
        if stopping.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        if open.fetch_add(1, Ordering::SeqCst) >= limits.connections {
            open.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (config, asks, open) = (Arc::clone(&tls.config), asks.clone(), Arc::clone(&open));
        let (admission, admitting) = (Arc::clone(admission), Arc::clone(&admitting));
        std::thread::spawn(move || {
            connection(stream, config, &asks, limits, &admission, &admitting);
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// One connection: its handshake, which authenticates the caller, then its one request, handed to Core. The handshake
/// and the request share one deadline from the accept (M1 of #382's review): a peer that trickles its bytes is closed
/// when it passes, and its slot freed.
fn connection(
    tcp: TcpStream,
    config: Arc<rustls::ServerConfig>,
    asks: &Sender<Asked>,
    limits: Limits,
    admission: &Admission,
    admitting: &AtomicBool,
) {
    let mut tcp = Deadlined {
        tcp,
        deadline: Instant::now() + limits.handshake,
    };
    let Ok(mut conn) = ServerConnection::new(config) else {
        return;
    };
    while conn.is_handshaking() {
        if conn.complete_io(&mut tcp).is_err() {
            // The caller's certificate was refused, or the handshake failed: nothing is read from it.
            return;
        }
    }
    // The verifier took the certificate only where it names one login.
    let Some(login) = conn
        .peer_certificates()
        .and_then(|chain| chain.first())
        .and_then(|leaf| login_of(leaf.as_ref()))
    else {
        return;
    };
    let mut stream = StreamOwned::new(conn, tcp);
    let mut holds_the_admission = false;
    let read = read_head(&mut stream).and_then(|head| {
        let cap = if head.call == ADMIT_RELEASE {
            // Held to the register before a byte of the body is read: an early refusal alone, policy decides after.
            if !admission.admitters.contains(&login) {
                return Err(Unread(
                    403,
                    "the login holds no permission to admit a release",
                ));
            }
            if admitting.swap(true, Ordering::SeqCst) {
                return Err(Unread(503, "another admission is in flight"));
            }
            holds_the_admission = true;
            stream.sock.deadline = stream.sock.deadline.max(Instant::now() + admission.read);
            admission.cap
        } else {
            MAX_BODY
        };
        let body = read_body(&mut stream, &head, cap)?;
        Ok(Request {
            call: head.call,
            body,
        })
    });
    let (status, body) = match read {
        Err(Unread(status, why)) => (status, refusal(why)),
        Ok(request) => {
            let (reply, answer) = mpsc::sync_channel(1);
            let asked = Asked {
                login,
                request,
                reply,
            };
            if asks.send(asked).is_err() {
                (503, refusal("core is not taking calls"))
            } else {
                answer
                    .recv_timeout(limits.answer)
                    .unwrap_or_else(|_| (503, refusal("core did not answer in time")))
            }
        }
    };
    // Writing the answer has a deadline of its own, as long as the handshake's.
    stream.sock.deadline = Instant::now() + limits.handshake;
    let _ = write_answer(&mut stream, status, &body);
    stream.conn.send_close_notify();
    let _ = Write::flush(&mut stream);
    if holds_the_admission {
        admitting.store(false, Ordering::SeqCst);
    }
}

/// A refusal's body: `{"refused": why}`.
pub fn refusal(why: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({ "refused": why })).unwrap_or_default()
}

/// How [`serve`] ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Served {
    /// `until` said so, or the transport stopped.
    Ended,
    /// The core host stopped: a store's write or sync failed (R-FSYNC). Why.
    Stopped(String),
}

/// Answers each call `asked` hands over, on the thread that holds `host`, one at a time and in order, until `until`
/// says so, the transport stops, or the host stops.
pub fn serve(host: &mut CoreHost, asked: &Receiver<Asked>, until: impl Fn() -> bool) -> Served {
    loop {
        if let Some(why) = host.stopped() {
            return Served::Stopped(why.to_owned());
        }
        if until() {
            return Served::Ended;
        }
        match asked.recv_timeout(Duration::from_millis(50)) {
            Ok(call) => {
                let (status, body) =
                    host.answer(&call.login, &call.request.call, &call.request.body);
                call.answer(status, body);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Served::Ended,
        }
    }
}
