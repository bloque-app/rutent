//! The production connector's pin (`THR-79`): for a loopback destination the operator pinned, the one certificate
//! trusted is the one whose SHA-256 the operator named, whatever roots the deployment has, and nothing is sent to a
//! peer that presents another.

#[path = "tls_support/mod.rs"]
mod tls;

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use rcgen::{CertificateParams, KeyPair};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rutent_contracts::module_interface::{Host, Scheme};
use rutent_prov::egress::{ConnectError, Connector, Dial, Dialer, Method, Request, TlsConnector};
use sha2::{Digest, Sha256};
use tls::{Pki, TlsServer};

const NAME: &str = "ledger.acme.example";

/// Dials the server whatever the address asked for: the egress layer's own check of the address is not the subject.
#[derive(Clone)]
struct ToServer(SocketAddr);

impl Dialer for ToServer {
    fn connect(&self, _: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
        TcpStream::connect_timeout(&self.0, timeout)
    }
}

/// A server presenting a fresh self-signed certificate for `NAME`, and the SHA-256 of that certificate.
fn self_signed_server() -> (TlsServer, [u8; 32]) {
    let key = KeyPair::generate().expect("a key");
    let leaf = CertificateParams::new(vec![NAME.to_owned()])
        .expect("parameters")
        .self_signed(&key)
        .expect("a certificate");
    let hash: [u8; 32] = Sha256::digest(leaf.der().as_ref()).into();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let config = std::sync::Arc::new(
        rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], key)
        .expect("a configuration"),
    );
    (TlsServer::serve(config), hash)
}

fn ask(server: &TlsServer, pin: Option<[u8; 32]>, roots: &Pki) -> Result<u16, ConnectError> {
    let connector = TlsConnector::with_dialer(&roots.roots_pem(), ToServer(server.address))
        .expect("a connector")
        .with_timeout(Duration::from_secs(5));
    let host = Host::new(NAME.to_owned()).unwrap();
    let dial = Dial {
        scheme: Scheme::Https,
        name: &host,
        to: "127.0.0.1:18545".parse().unwrap(),
        due: None,
        pin,
    };
    let request = Request::new(Method::Post, "/rpc", Vec::new(), b"{}".to_vec()).unwrap();
    connector.exchange(&dial, &request).map(|r| r.status)
}

// verifies: THR-79
#[test]
fn a_self_signed_certificate_is_trusted_for_a_loopback_destination_when_it_is_the_one_pinned() {
    let (server, hash) = self_signed_server();
    assert_eq!(ask(&server, Some(hash), &Pki::new()), Ok(200));
    assert_eq!(server.requests().len(), 1);
}

// verifies: THR-79
#[test]
fn a_peer_with_another_certificate_than_the_pinned_one_is_not_verified_and_is_sent_nothing() {
    let (server, _) = self_signed_server();
    let (_, pinned) = self_signed_server();
    assert_eq!(
        ask(&server, Some(pinned), &Pki::new()),
        Err(ConnectError::NotVerified)
    );
    assert_eq!(server.bytes_received(), 0, "not a byte of the request");
    assert!(server.requests().is_empty());
}

// verifies: THR-79
#[test]
fn a_certificate_the_roots_would_trust_is_not_trusted_for_a_pin_it_does_not_match() {
    // A leaf for the name, signed by an authority the deployment trusts: valid to the roots, not the pinned one.
    let pki = Pki::new();
    let server = TlsServer::serve(pki.server_for(NAME));
    let (_, pinned) = self_signed_server();
    assert_eq!(
        ask(&server, Some(pinned), &pki),
        Err(ConnectError::NotVerified)
    );
    assert!(server.requests().is_empty());
}

// verifies: THR-79
#[test]
fn without_a_pin_a_self_signed_certificate_is_still_not_trusted() {
    let (server, _) = self_signed_server();
    assert_eq!(
        ask(&server, None, &Pki::new()),
        Err(ConnectError::NotVerified)
    );
}
