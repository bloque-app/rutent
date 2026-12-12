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

/// The production [`Transport`]: one HTTP/1.0 `GET` per connection, over TLS to the store's address, or plain to a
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
            "GET {} HTTP/1.0\r\nHost: {host}\r\nAccept: application/json\r\nConnection: close\r\n",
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

/// The client configuration for a peer pinned by the SHA-256 of its certificate (`THR-79`): the peer is verified if it
/// presents exactly that certificate and proves it holds its key, and by nothing else. No root is consulted and the
/// name is not judged, since the pin is the identity. Like [`client_config`], it resumes no session and sends no
/// early data.
pub(crate) fn pinned_config(pin: [u8; 32]) -> Result<Arc<ClientConfig>, &'static str> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| "no TLS version is available")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { pin, provider }))
        .with_no_client_auth();
    config.resumption = Resumption::disabled();
    config.enable_early_data = false;
    Ok(Arc::new(config))
}

/// Accepts one certificate: the one whose SHA-256 is `pin`. The handshake's signature is still checked against that
/// certificate's key, so a peer that only knows the certificate, not its key, is not verified.
#[derive(Debug)]
struct Pinned {
    pin: [u8; 32],
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use sha2::{Digest, Sha256};
        let hash: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        // Every byte is compared, whichever differs first.
        let same = hash
            .iter()
            .zip(&self.pin)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
        if same {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the certificate is not the one pinned".to_owned(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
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
    /// The answer has a transfer encoding, which a request in HTTP/1.0 never asks for.
    Encoded,
    /// The answer ended before its declared length, or without a clean end and with no declared length.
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

/// Where the head ends, and the body's declared length if any.
fn split(answer: &[u8]) -> Option<(usize, Option<usize>)> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = std::str::from_utf8(&answer[..end]).ok()?;
    let length = head.split("\r\n").skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    Some((end, length))
}

/// Whether `answer` holds its whole body, by its declared length.
fn complete(answer: &[u8]) -> bool {
    matches!(split(answer), Some((end, Some(length))) if answer.len() >= end + length)
}

/// The status, headers and body of an HTTP/1.x answer. A chunked body is refused: an HTTP/1.0 request gets none.
/// A body with no declared length stands only if the connection was `closed` cleanly, since otherwise it may be cut
/// short.
fn parse(answer: &[u8], closed: bool) -> Result<Answer, AnswerError> {
    let malformed = || AnswerError::Malformed;
    let (end, length) = split(answer).ok_or_else(malformed)?;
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
        .filter(|s| (100..=599).contains(s))
        .ok_or_else(malformed)?;
    let chunked = head.split("\r\n").skip(1).any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && !value.trim().eq_ignore_ascii_case("identity")
        })
    });
    if chunked {
        return Err(AnswerError::Encoded);
    }
    let headers = head
        .split("\r\n")
        .skip(1)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    let body = &answer[end..];
    let body = match length {
        Some(length) if body.len() < length => return Err(AnswerError::CutShort),
        Some(length) => &body[..length],
        None if closed => body,
        None => return Err(AnswerError::CutShort),
    };
    Ok(Answer {
        status,
        headers,
        body: body.to_vec(),
    })
}
