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

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use rustls::{ServerConnection, StreamOwned};

pub use tls::{LOGIN_PREFIX, TlsRefused, TransportTls, login_of};

use crate::CoreHost;
use http::{Request, Unread, read_request, write_answer};

/// The most connections the transport serves at once; one more is closed unread.
pub const MAX_CONNECTIONS: usize = 64;

/// How long a handshake and its request may take, before the transport closes the connection.
pub const HANDSHAKE: Duration = Duration::from_secs(10);

/// How long a caller waits for Core's answer before it is told Core is unavailable.
pub const ANSWER: Duration = Duration::from_secs(60);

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
        let listener = TcpListener::bind(listen)?;
        let address = listener.local_addr()?;
        let stopping = Arc::new(AtomicBool::new(false));
        let (asks, asked) = mpsc::channel();
        let stop = Arc::clone(&stopping);
        let accepting = std::thread::spawn(move || accept(&listener, &tls, &asks, &stop));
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

fn accept(listener: &TcpListener, tls: &TransportTls, asks: &Sender<Asked>, stopping: &AtomicBool) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        if stopping.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            open.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (config, asks, open) = (Arc::clone(&tls.config), asks.clone(), Arc::clone(&open));
        std::thread::spawn(move || {
            connection(stream, config, &asks);
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// One connection: its handshake, which authenticates the caller, then its one request, handed to Core.
fn connection(mut tcp: TcpStream, config: Arc<rustls::ServerConfig>, asks: &Sender<Asked>) {
    let _ = tcp.set_read_timeout(Some(HANDSHAKE));
    let _ = tcp.set_write_timeout(Some(HANDSHAKE));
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
    let (status, body) = match read_request(&mut stream) {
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
                    .recv_timeout(ANSWER)
                    .unwrap_or_else(|_| (503, refusal("core did not answer in time")))
            }
        }
    };
    let _ = write_answer(&mut stream, status, &body);
    stream.conn.send_close_notify();
    let _ = std::io::Write::flush(&mut stream);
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
