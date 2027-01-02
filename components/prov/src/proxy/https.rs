//! The credential proxy's production transport (`T-014-02`): HTTPS with the store's certificate verified, and plain
//! HTTP only to a loopback address, for a development server.
//!
//! Every request carries the store token, so it must never cross a network in clear text (`DEC-9`, ADR-0004). TLS
//! is rustls, a pure-Rust implementation, over ring's primitives; no OpenSSL. It trusts no built-in roots: the
//! deployment names the certificate authorities its store's certificate chains to, since the store is the
//! operator's own.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::Resumption;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use rutent_contracts::module_interface::{Host, Identifier};

use super::settings::{RoleSettings, StoreAddress, StoreScheme};
use super::transport::{Request, Response, Transport, TransportError};
use crate::egress::{
    Lookup, LookupRefused, NameResolver, STEPPED_SLICE, SystemResolver, ThreadedResolver,
};
use crate::module::platform::{Monotonic, OperationClock};

/// The default for each of connecting, sending and reading.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// The default largest answer read, head and body: far above a KV version 2 read of one secret.
pub const DEFAULT_MAX_ANSWER: usize = 1 << 20;

/// The production [`Transport`]: one HTTP/1.1 `GET` per connection (`Connection: close`), over TLS to the store's address, or plain to a
/// loopback address for development. It never follows a redirect: the redirect's status comes back to the
/// resolver.
#[derive(Clone)]
pub struct HttpsTransport {
    host: String,
    port: u16,
    tls: Option<(ServerName<'static>, Arc<ClientConfig>)>,
    timeout: Duration,
    max_answer: usize,
    /// Resolves the store's host, each lookup given up at the deadline of the operation it serves and the lookups
    /// in flight capped, as the egress layer's are (`REQ-MDL-11`).
    names: Arc<dyn NameResolver + Send + Sync>,
    /// Whether `names` is still the default, which follows this transport's clock when it is set.
    default_names: bool,
    /// The clock the deadline and each exchange's timeout are read on (`T-014-06`): [`Monotonic`], the operating
    /// system's, unless a test sets another.
    clock: Arc<dyn OperationClock>,
}

impl core::fmt::Debug for HttpsTransport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HttpsTransport")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls.is_some())
            .field("timeout", &self.timeout)
            .field("max_answer", &self.max_answer)
            .finish()
    }
}

impl HttpsTransport {
    /// A transport to `address`. For HTTPS, `ca_pem` holds the PEM certificates of the authorities the store's
    /// certificate must chain to, and is required. Plain HTTP is allowed only to an address that is literally a
    /// loopback one (`127.0.0.0/8` or `::1`), never to a host name, so it is refused here, before anything is
    /// resolved or sent.
    pub fn new(address: &StoreAddress, ca_pem: Option<&[u8]>) -> Result<Self, TransportError> {
        let tls = match address.scheme {
            StoreScheme::Http => {
                let loopback = address
                    .host
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback());
                if !loopback {
                    return Err(TransportError::new(
                        "plain HTTP is allowed only to a loopback address",
                    ));
                }
                None
            }
            StoreScheme::Https => {
                let pem = ca_pem.ok_or(TransportError::new(
                    "HTTPS needs the deployment's CA certificates",
                ))?;
                let config = client_config(pem).map_err(TransportError::new)?;
                let name = ServerName::try_from(address.host.as_str())
                    .map_err(|_| TransportError::new("the store's host is not a valid TLS name"))?
                    .to_owned();
                Some((name, config))
            }
        };
        if address.port == 0 {
            return Err(TransportError::new("the store's port is 0"));
        }
        Ok(HttpsTransport {
            host: address.host.clone(),
            port: address.port,
            tls,
            timeout: DEFAULT_TIMEOUT,
            max_answer: DEFAULT_MAX_ANSWER,
            names: Arc::new(ThreadedResolver::new(SystemResolver)),
            default_names: true,
            clock: Arc::new(Monotonic),
        })
    }

    /// The transport to `role`'s store, as the deployment's settings describe it: its address, and for HTTPS the
    /// CA certificates read from its `ca_file`, which HTTPS requires.
    pub fn for_role(role: &RoleSettings) -> Result<Self, TransportError> {
        let ca = match &role.ca_file {
            Some(path) => Some(
                std::fs::read(path)
                    .map_err(|_| TransportError::new("the role's CA file could not be read"))?,
            ),
            None => None,
        };
        HttpsTransport::new(&role.store, ca.as_deref())
    }

    /// The same transport, with `timeout` for each of connecting, sending and reading.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The same transport, resolving the store's host with `names`; by default the operating system's resolver
    /// behind a [`ThreadedResolver`], so a lookup is given up at the deadline.
    pub fn with_resolver(mut self, names: impl NameResolver + Send + Sync + 'static) -> Self {
        self.names = Arc::new(names);
        self.default_names = false;
        self
    }

    /// The same transport, reading the time on `clock` (`T-014-06`): the deadline it is given is a time on that
    /// clock, and so is each exchange's timeout. The default resolver follows it; one set by
    /// [`HttpsTransport::with_resolver`] is the caller's to put on the same clock. By default the clock is the
    /// operating system's, and nothing in production sets another.
    pub fn with_clock(mut self, clock: Arc<dyn OperationClock>) -> Self {
        if self.default_names {
            self.names = Arc::new(ThreadedResolver::new(SystemResolver).with_clock(clock.clone()));
        }
        self.clock = clock;
        self
    }

    /// The same transport, refusing an answer, head and body, longer than `bytes`.
    pub fn with_max_body(mut self, bytes: usize) -> Self {
        self.max_answer = bytes;
        self
    }

    fn connect(&self, due: Option<Instant>) -> Result<Bounded, TransportError> {
        let (Some(host), Some(port), Some(store)) = (
            Host::new(self.host.clone()),
            NonZeroU16::new(self.port),
            Identifier::new(format!("rutent:store:{}", self.host)),
        ) else {
            return Err(TransportError::new("the store's host did not resolve"));
        };
        // The store's lookups are capped as one provider's are, under the store's own name.
        let addresses: Vec<SocketAddr> = self
            .names
            .resolve_for(&Lookup {
                host: &host,
                port,
                provider: &store,
                due,
            })
            .map_err(|refused| match refused {
                LookupRefused::DeadlinePassed => {
                    TransportError::new("the store's host did not resolve before the deadline")
                }
                LookupRefused::TooManyInFlight => {
                    TransportError::new("too many lookups of the store's host are in flight")
                }
            })?
            .into_iter()
            .map(|ip| SocketAddr::new(ip, self.port))
            .collect();
        if addresses.is_empty() {
            return Err(TransportError::new("the store's host did not resolve"));
        }
        if self.tls.is_none() && !addresses.iter().all(|a| a.ip().is_loopback()) {
            return Err(TransportError::new(
                "plain HTTP is allowed only to a loopback address",
            ));
        }
        let stream = addresses
            .iter()
            .find_map(|a| {
                TcpStream::connect_timeout(a, left(&*self.clock, self.timeout, due)?).ok()
            })
            .ok_or(TransportError::new("could not connect to the store"))?;
        Ok(Bounded::new(
            stream,
            self.timeout,
            due,
            Arc::clone(&self.clock),
        ))
    }

    /// The request's bytes. A path or header that could break the request's framing is refused.
    fn head(&self, request: &Request) -> Result<Vec<u8>, TransportError> {
        let clean = |text: &str| !text.bytes().any(|b| b.is_ascii_control() || b == b' ');
        if !request.path().starts_with('/') || !clean(request.path()) {
            return Err(TransportError::new("the request path is not sendable"));
        }
        let host = match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]:{}", self.port),
            _ => format!("{}:{}", self.host, self.port),
        };
        let mut head = format!(
            "GET {} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nConnection: close\r\n",
            request.path()
        );
        for header in request.headers() {
            let value_clean = !header
                .value()
                .bytes()
                .any(|b| b.is_ascii_control() && b != b'\t');
            if !clean(header.name()) || header.name().contains(':') || !value_clean {
                return Err(TransportError::new("a request header is not sendable"));
            }
            head.push_str(header.name());
            head.push_str(": ");
            head.push_str(header.value());
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        Ok(head.into_bytes())
    }
}

impl Transport for HttpsTransport {
    fn get(&self, request: &Request) -> Result<Response, TransportError> {
        self.get_until(request, None)
    }

    fn get_until(
        &self,
        request: &Request,
        due: Option<Instant>,
    ) -> Result<Response, TransportError> {
        let head = self.head(request)?;
        let tcp = self.connect(due)?;
        let answer = match &self.tls {
            None => {
                let mut tcp = tcp;
                exchange(&mut tcp, &head, self.max_answer)
            }
            Some((name, config)) => {
                // The handshake, and so the certificate check, finishes before a byte of the request is written.
                let mut stream = handshake(config, name.clone(), tcp).map_err(|()| {
                    TransportError::new("the TLS handshake or certificate check failed")
                })?;
                exchange(&mut stream, &head, self.max_answer)
            }
        };
        let answer = answer.map_err(|e| match e {
            AnswerError::TooLarge => TransportError::new("the store's answer is too large"),
            AnswerError::Io(kind) => io_error(kind),
            AnswerError::Malformed => TransportError::new("the store's answer is not HTTP"),
            AnswerError::Encoded => {
                TransportError::new("the store's answer has a transfer encoding")
            }
            AnswerError::CutShort => TransportError::new("the store's answer was cut short"),
        })?;
        Ok(Response {
            status: answer.status,
            body: answer.body,
        })
    }
}

/// The TLS client configuration the credential proxy's transport and the egress connector share (`T-014-02`,
/// `T-014-05`): rustls over ring's primitives, TLS 1.2 or 1.3 and nothing lower, the certificate authorities in
/// `roots_pem` and no built-in root, no client certificate, no session resumption, so nothing of one connection
/// is reused for another name or address, and no TLS 1.3 early data, which can be replayed and is sent before the
/// peer is verified.
pub(crate) fn client_config(roots_pem: &[u8]) -> Result<Arc<ClientConfig>, &'static str> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(roots_pem) {
        let certificate = certificate.map_err(|_| "the CA certificates are not PEM")?;
        roots
            .add(certificate)
            .map_err(|_| "a CA certificate is not usable")?;
    }
    if roots.is_empty() {
        return Err("the CA file holds no certificate");
    }
    let mut config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| "no TLS version is available")?
            .with_root_certificates(roots)
            .with_no_client_auth();
    config.resumption = Resumption::disabled();
    config.enable_early_data = false;
    Ok(Arc::new(config))
}

/// Starts TLS over `tcp` and finishes the handshake as `name`: SNI `name`, and the peer's certificate chain
/// verified against `config`'s roots and for `name`. Nothing is written but the handshake's own records, so a peer
/// that fails the check receives no byte of a request. Any failure, a timeout included, is `Err`.
pub(crate) fn handshake<S: Read + Write>(
    config: &Arc<ClientConfig>,
    name: ServerName<'static>,
    tcp: S,
) -> Result<StreamOwned<ClientConnection, S>, ()> {
    let connection = ClientConnection::new(Arc::clone(config), name).map_err(|_| ())?;
    let mut stream = StreamOwned::new(connection, tcp);
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut stream.sock).map_err(|_| ())?;
    }
    Ok(stream)
}

/// What is left of `step` before `due` on `clock`: the step itself with no deadline, and `None` once the deadline
/// has passed.
pub(crate) fn left(
    clock: &dyn OperationClock,
    step: Duration,
    due: Option<Instant>,
) -> Option<Duration> {
    let left = match due {
        Some(due) => step.min(due.saturating_duration_since(clock.now())),
        None => step,
    };
    (!left.is_zero()).then_some(left)
}

/// A TCP connection whose every read and write, the TLS handshake's included, ends at one deadline on the
/// operation's clock (`REQ-MDL-11`, `T-014-06`): `now + step`, set once when the exchange begins, or `due` if that
/// is sooner. A peer that sends a byte now and then is still cut off at it. Once it has passed, every read and
/// write fails as timed out, wherever the exchange is.
///
/// On the operating system's clock a read or write waits on the socket for what is left, a single wait, as it
/// always did. On a clock that does not follow wall time the socket's timeout is only the slice it waits in
/// ([`STEPPED_SLICE`]): the clock is read between slices, so a step of it is seen.
pub(crate) struct Bounded {
    tcp: TcpStream,
    clock: Arc<dyn OperationClock>,
    end: Instant,
}

impl Bounded {
    /// `tcp`, bounded by `step` from now and by `due`, on `clock`.
    pub(crate) fn new(
        tcp: TcpStream,
        step: Duration,
        due: Option<Instant>,
        clock: Arc<dyn OperationClock>,
    ) -> Self {
        let end = clock.now() + step;
        let end = due.map_or(end, |due| due.min(end));
        Bounded { tcp, clock, end }
    }

    /// Runs `attempt` with the socket and the time it may wait, again after each slice that ended with the
    /// deadline not yet reached.
    fn within<T>(
        &mut self,
        mut attempt: impl FnMut(&mut TcpStream, Duration) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let wall = self.clock.follows_wall_time();
        loop {
            let left = self.end.saturating_duration_since(self.clock.now());
            if left.is_zero() {
                return Err(std::io::Error::from(ErrorKind::TimedOut));
            }
            let slice = if wall { left } else { left.min(STEPPED_SLICE) };
            match attempt(&mut self.tcp, slice) {
                Err(e)
                    if !wall && matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                }
                outcome => return outcome,
            }
        }
    }
}

impl Read for Bounded {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.within(|tcp, slice| {
            tcp.set_read_timeout(Some(slice))?;
            tcp.read(buf)
        })
    }
}

impl Write for Bounded {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.within(|tcp, slice| {
            tcp.set_write_timeout(Some(slice))?;
            tcp.write(buf)
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// One HTTP/1.x answer: its status, its headers as received, and its body.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

/// Why no answer was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnswerError {
    /// The answer, head and body, was longer than allowed.
    TooLarge,
    /// The connection failed.
    Io(ErrorKind),
    /// The answer isn't HTTP/1.x.
    Malformed,
    /// The answer has a transfer coding other than `chunked` alone.
    Encoded,
    /// The answer ended before its framing says it does: short of its `Content-Length`, before its last chunk, or, with
    /// neither, without a clean end.
    CutShort,
}

/// Writes `request` and reads the whole answer, to the connection's end or the declared length, refusing one
/// longer than `max` bytes.
pub(crate) fn exchange<S: Read + Write>(
    stream: &mut S,
    request: &[u8],
    max: usize,
) -> Result<Answer, AnswerError> {
    let io = |e: std::io::Error| AnswerError::Io(e.kind());
    stream.write_all(request).map_err(io)?;
    stream.flush().map_err(io)?;
    let mut answer = Vec::new();
    let mut chunk = [0u8; 8192];
    // Whether the peer ended the answer cleanly: TLS's close_notify, or the end of a plain connection.
    let mut closed = false;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                closed = true;
                break;
            }
            Ok(n) => {
                answer.extend_from_slice(&chunk[..n]);
                if answer.len() > max {
                    return Err(AnswerError::TooLarge);
                }
                if complete(&answer) {
                    break;
                }
            }
            // A peer that ends the connection without TLS's close_notify: the answer stands only if it is
            // complete by its declared length.
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(io(e)),
        }
    }
    parse(&answer, closed)
}

fn io_error(kind: ErrorKind) -> TransportError {
    match kind {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => TransportError::new("the store timed out"),
        ErrorKind::InvalidData => {
            TransportError::new("the TLS handshake or certificate check failed")
        }
        _ => TransportError::new("the connection to the store failed"),
    }
}

/// How an answer's body is framed, from its head (rutent#629). HTTP/1.1 frames a body by one `Content-Length`, or
/// by the `chunked` transfer coding; one with neither runs to the connection's end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// One valid `Content-Length`: the body is exactly this many bytes.
    Length(usize),
    /// `Transfer-Encoding: chunked`, alone: the body ends at its last (zero-sized) chunk.
    Chunked,
    /// Neither: the body is what comes before the connection's end, and stands only if that end was clean.
    Unframed,
}

/// Where the head ends, and how the body is framed. `Err` where the framing itself can't be trusted: `Content-Length`
/// and `Transfer-Encoding` together (RFC 9112 §6.3: a message that could be read two ways is refused, never guessed
/// at), more than one `Content-Length` (even equal ones), one that isn't digits alone or doesn't fit, a transfer
/// coding other than `chunked` alone, or more than one `Transfer-Encoding`. `None` while the head isn't whole.
fn split(answer: &[u8]) -> Option<Result<(usize, Framing), AnswerError>> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let Ok(head) = std::str::from_utf8(&answer[..end]) else {
        return Some(Err(AnswerError::Malformed));
    };
    Some(framing(head).map(|f| (end, f)))
}

fn framing(head: &str) -> Result<Framing, AnswerError> {
    let mut lengths = Vec::new();
    let mut codings = Vec::new();
    for line in head.split("\r\n").skip(1).filter(|l| !l.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return Err(AnswerError::Malformed);
        };
        // A space before the colon makes the field ambiguous to readers that differ (RFC 9112 §5.1): refused.
        if name != name.trim_end() || name.is_empty() {
            return Err(AnswerError::Malformed);
        }
        if name.eq_ignore_ascii_case("content-length") {
            lengths.push(value.trim());
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            codings.push(value.trim());
        }
    }
    match (lengths.as_slice(), codings.as_slice()) {
        ([], []) => Ok(Framing::Unframed),
        ([length], []) => {
            if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
                return Err(AnswerError::Malformed);
            }
            length
                .parse::<usize>()
                .map(Framing::Length)
                .map_err(|_| AnswerError::Malformed)
        }
        ([], [coding]) if coding.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
        ([], _) => Err(AnswerError::Encoded),
        _ => Err(AnswerError::Malformed),
    }
}

/// The most hex digits a chunk's size may have: 15 fit a `u64` with room, so a longer one is an overflow, refused
/// before it is parsed.
const MAX_CHUNK_SIZE_DIGITS: usize = 15;

/// The body a chunked `data` decodes to (RFC 9112 §7.1), or `Err`: `CutShort` where `data` ends before the last chunk
/// and the empty line after its trailers, `Malformed` where a size isn't hex, overflows, or a chunk isn't followed by
/// exactly CRLF. Chunk extensions and trailer fields are read past and dropped. Bytes after the final empty line are
/// ignored (the connection is closed after one exchange, so nothing can follow).
fn dechunk(data: &[u8]) -> Result<Vec<u8>, AnswerError> {
    let cut = AnswerError::CutShort;
    let malformed = AnswerError::Malformed;
    let mut body = Vec::new();
    let mut at = 0usize;
    loop {
        let line_end = data[at..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or(cut)?
            + at;
        let line = &data[at..line_end];
        let size_text = match line.iter().position(|&b| b == b';') {
            Some(i) => &line[..i],
            None => line,
        };
        let size_text = std::str::from_utf8(size_text).map_err(|_| malformed)?;
        let size_text = size_text.trim_end_matches([' ', '\t']);
        if size_text.is_empty()
            || size_text.len() > MAX_CHUNK_SIZE_DIGITS
            || !size_text.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(malformed);
        }
        let size = u64::from_str_radix(size_text, 16).map_err(|_| malformed)?;
        let size = usize::try_from(size).map_err(|_| malformed)?;
        at = line_end + 2;
        if size == 0 {
            // The trailer section: fields, each ending in CRLF, then an empty line.
            loop {
                let end = data[at..]
                    .windows(2)
                    .position(|w| w == b"\r\n")
                    .ok_or(cut)?
                    + at;
                if end == at {
                    return Ok(body);
                }
                if !data[at..end].contains(&b':') {
                    return Err(malformed);
                }
                at = end + 2;
            }
        }
        let data_end = at.checked_add(size).ok_or(malformed)?;
        if data.len() < data_end {
            return Err(cut);
        }
        body.extend_from_slice(&data[at..data_end]);
        match data.get(data_end..data_end + 2) {
            Some(b"\r\n") => at = data_end + 2,
            Some(_) => return Err(malformed),
            None if data.len() == data_end + 1 && data[data_end] != b'\r' => return Err(malformed),
            None => return Err(cut),
        }
    }
}

/// Whether `answer` holds its whole body, by its framing: read on only while it may not.
fn complete(answer: &[u8]) -> bool {
    match split(answer) {
        Some(Ok((end, Framing::Length(length)))) => answer.len() - end >= length,
        Some(Ok((end, Framing::Chunked))) => dechunk(&answer[end..]).is_ok(),
        // A framing that can't be trusted is refused by `parse`: nothing more needs reading.
        Some(Err(_)) => true,
        _ => false,
    }
}

/// The status, headers and body of an HTTP/1.x answer (rutent#629). The body counts only if it is framed by one valid
/// `Content-Length` and whole, or chunked and whole to its last chunk, or unframed and the connection was `closed`
/// cleanly (TLS's `close_notify`); anything else may have been cut short and is refused. An interim `1xx` is refused:
/// no request asks for one.
fn parse(answer: &[u8], closed: bool) -> Result<Answer, AnswerError> {
    let malformed = || AnswerError::Malformed;
    let Some(split) = split(answer) else {
        // The head never ended: a cut if anything came, and not HTTP if the peer closed cleanly on a partial head.
        return Err(if answer.is_empty() || !closed {
            AnswerError::CutShort
        } else {
            malformed()
        });
    };
    let (end, framing) = split?;
    let head = std::str::from_utf8(&answer[..end]).map_err(|_| malformed())?;
    let status_line = head.split("\r\n").next().ok_or_else(malformed)?;
    let mut parts = status_line.splitn(3, ' ');
    let (version, status) = (parts.next(), parts.next());
    if !version.is_some_and(|v| v == "HTTP/1.0" || v == "HTTP/1.1") {
        return Err(malformed());
    }
    let status = status
        .filter(|s| s.len() == 3)
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|s| (200..=599).contains(s))
        .ok_or_else(malformed)?;
    let headers = head
        .split("\r\n")
        .skip(1)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    let rest = &answer[end..];
    let body = match framing {
        Framing::Length(length) if rest.len() < length => return Err(AnswerError::CutShort),
        Framing::Length(length) => rest[..length].to_vec(),
        Framing::Chunked => dechunk(rest)?,
        Framing::Unframed if closed => rest.to_vec(),
        Framing::Unframed => return Err(AnswerError::CutShort),
    };
    Ok(Answer {
        status,
        headers,
        body,
    })
}
