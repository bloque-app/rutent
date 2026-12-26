//! A caller's side of the transport: the client the staff's command line (`rutent-core-call`) speaks through, on the
//! same requests an agent sends as plain HTTPS (`REQ-OPS-5`). It holds the core host's certificate to the operator's
//! root and the host's name, and presents the caller's own certificate, which names its login.

use std::io::Write as _;
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use super::http::{read_answer, request};
use super::tls::TlsRefused;

/// A caller of the transport.
#[derive(Clone)]
pub struct Client {
    config: Arc<ClientConfig>,
}

impl core::fmt::Debug for Client {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Client")
    }
}

impl Client {
    /// A caller from PEM: `root`, the operator's root; `chain`, the caller's certificate and its intermediate; `key`,
    /// its private key.
    ///
    /// # Errors
    ///
    /// Where one isn't PEM, or the chain and key aren't a pair.
    pub fn new(root: &[u8], chain: &[u8], key: &[u8]) -> Result<Self, TlsRefused> {
        let mut roots = RootCertStore::empty();
        for anchor in CertificateDer::pem_slice_iter(root) {
            let anchor = anchor.map_err(|_| TlsRefused("the operator's root is not PEM"))?;
            roots
                .add(anchor)
                .map_err(|_| TlsRefused("the operator's root is not usable"))?;
        }
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain)
            .collect::<Result<_, _>>()
            .map_err(|_| TlsRefused("the caller's certificate chain is not PEM"))?;
        let key = PrivateKeyDer::from_pem_slice(key)
            .map_err(|_| TlsRefused("the caller's key is not PEM"))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| TlsRefused("no TLS version is available"))?
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, key)
            .map_err(|_| TlsRefused("the caller's certificate and key don't make a pair"))?;
        config.resumption = rustls::client::Resumption::disabled();
        Ok(Client {
            config: Arc::new(config),
        })
    }

    /// Calls `call` with `body` on the core host at `address`, whose certificate names `host`: the answer's status and
    /// JSON body.
    ///
    /// # Errors
    ///
    /// Where the connection, its handshake or the exchange fails: a caller the transport doesn't authenticate is
    /// answered nothing.
    pub fn call(
        &self,
        address: SocketAddr,
        host: &str,
        call: &str,
        body: &[u8],
    ) -> std::io::Result<(u16, Vec<u8>)> {
        let invalid = |e: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_owned());
        let name = ServerName::try_from(host.to_owned()).map_err(|_| invalid("not a host name"))?;
        let conn = ClientConnection::new(Arc::clone(&self.config), name)
            .map_err(|e| invalid(&e.to_string()))?;
        let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(10))?;
        tcp.set_read_timeout(Some(Duration::from_secs(90)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut stream = StreamOwned::new(conn, tcp);
        stream.write_all(&request(call, body))?;
        stream.flush()?;
        read_answer(&mut stream)
    }
}
