//! The transport's TLS (`T-030-03`, `AC-25`): `rustls` with its `ring` provider, as the reader link's, TLS 1.2 or 1.3,
//! no session resumption and no early data.
//!
//! - **The caller's certificate** is mandatory, and must chain to the operator's root through one of the accepted
//!   intermediates the settings list by fingerprint (`m4-operator-ca`): the presented intermediates the list doesn't
//!   name are dropped before the chain is built, so a certificate under a withdrawn intermediate, even one the root
//!   signed, fails its handshake; a leaf the root signed itself, with no intermediate, fails too. Nothing is read from
//!   a connection whose handshake failed, so no call of it reaches an entry point.
//! - **It names one login**: exactly one URI subject alternative name `urn:rutent:login:<login>` ([`LOGIN_PREFIX`]).
//!   A certificate naming none, or two, fails its handshake. The login is who calls, and nothing more (`REQ-AUZ-1`):
//!   the transport maps it to the deployment's register of actors, and Core's policy decides every action.
//! - **The host's certificate** is the one the operator's CA issued it, read at start.

use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{NoServerSessionStorage, WebPkiClientVerifier};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, RootCertStore, ServerConfig,
    SignatureScheme,
};
use rutent_core_orch::closing::readers::Intermediates;

/// The prefix of the URI subject alternative name that names a caller's login.
pub const LOGIN_PREFIX: &str = "urn:rutent:login:";

/// Why the transport's TLS wasn't built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsRefused(pub &'static str);

impl core::fmt::Display for TlsRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)
    }
}

/// The transport's TLS: the server configuration.
#[derive(Clone)]
pub struct TransportTls {
    pub(crate) config: Arc<ServerConfig>,
}

impl core::fmt::Debug for TransportTls {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("TransportTls")
    }
}

impl TransportTls {
    /// The transport's TLS the settings name: the operator's root and its accepted intermediates, the host's chain,
    /// and its key, held to the secrets' mode check.
    ///
    /// # Errors
    ///
    /// Where a file can't be read, or [`TransportTls::new`] refuses what it holds.
    pub fn from_settings(settings: &crate::Settings) -> Result<Self, String> {
        let read = |path: &std::path::Path| {
            std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
        };
        let key =
            crate::keys::read_secret(&settings.transport.key).map_err(|e| format!("{e:?}"))?;
        let intermediates = Intermediates::new(&settings.operator_ca.intermediates)
            .map_err(|e| format!("the accepted intermediates: {e:?}"))?;
        Self::new(
            &read(&settings.operator_ca.root)?,
            &intermediates,
            &read(&settings.transport.chain)?,
            &key,
        )
        .map_err(|e| e.to_string())
    }

    /// The transport's TLS from PEM: `root`, the operator's root, the one anchor; `intermediates`, the accepted ones;
    /// `chain`, the host's certificate and its intermediate; `key`, its private key.
    ///
    /// # Errors
    ///
    /// Where a certificate or the key isn't PEM, the root isn't one certificate, or the chain and key aren't a pair.
    pub fn new(
        root: &[u8],
        intermediates: &Intermediates,
        chain: &[u8],
        key: &[u8],
    ) -> Result<Self, TlsRefused> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut anchors = CertificateDer::pem_slice_iter(root);
        let anchor = anchors
            .next()
            .and_then(Result::ok)
            .ok_or(TlsRefused("the operator's root is not one PEM certificate"))?;
        if anchors.next().is_some() {
            return Err(TlsRefused("the operator's root is not one PEM certificate"));
        }
        if !rutent_core_orch::closing::readers::is_ca(anchor.as_ref()) {
            return Err(TlsRefused("the operator's root is not a CA"));
        }
        let mut roots = RootCertStore::empty();
        roots
            .add(anchor)
            .map_err(|_| TlsRefused("the operator's root is not usable"))?;
        let inner = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|_| TlsRefused("no verifier for the callers' certificates"))?;
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain)
            .collect::<Result<_, _>>()
            .map_err(|_| TlsRefused("the host's certificate chain is not PEM"))?;
        if chain.is_empty() {
            return Err(TlsRefused(
                "the host's certificate file holds no certificate",
            ));
        }
        let key = PrivateKeyDer::from_pem_slice(key)
            .map_err(|_| TlsRefused("the host's key is not PEM"))?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| TlsRefused("no TLS version is available"))?
            .with_client_cert_verifier(Arc::new(ThroughListed {
                inner,
                listed: intermediates.clone(),
            }))
            .with_single_cert(chain, key)
            .map_err(|_| TlsRefused("the host's certificate and key don't make a pair"))?;
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.max_early_data_size = 0;
        config.send_tls13_tickets = 0;
        Ok(TransportTls {
            config: Arc::new(config),
        })
    }
}

/// The login a caller's certificate (DER) names: its one URI subject alternative name under [`LOGIN_PREFIX`]. `None`
/// where it names none, or more than one, or the certificate doesn't parse.
pub fn login_of(certificate: &[u8]) -> Option<String> {
    let der = CertificateDer::from(certificate);
    let leaf = webpki::EndEntityCert::try_from(&der).ok()?;
    let mut logins = leaf
        .valid_uri_names()
        .filter_map(|uri| uri.strip_prefix(LOGIN_PREFIX))
        .filter(|login| !login.is_empty());
    let login = logins.next()?.to_owned();
    if logins.next().is_some() {
        return None;
    }
    Some(login)
}

/// A caller's certificate, as the transport takes it: chained to the operator's root through a listed intermediate
/// by the web PKI's rules, and naming one login.
#[derive(Debug)]
struct ThroughListed {
    inner: Arc<dyn ClientCertVerifier>,
    listed: Intermediates,
}

impl ClientCertVerifier for ThroughListed {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.inner.root_hint_subjects()
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let refused = |e| rustls::Error::InvalidCertificate(e);
        let listed = self.listed.listed(intermediates);
        if listed.is_empty() {
            return Err(refused(CertificateError::UnknownIssuer));
        }
        // A leaf the root signed itself chains through no intermediate, listed or not.
        if self.inner.verify_client_cert(end_entity, &[], now).is_ok() {
            return Err(refused(CertificateError::UnknownIssuer));
        }
        self.inner.verify_client_cert(end_entity, &listed, now)?;
        if login_of(end_entity.as_ref()).is_none() {
            return Err(refused(CertificateError::NotValidForName));
        }
        // The web PKI checks the purpose only where the certificate names one: a caller's leaf names clientAuth
        // (`B-M-PKI-1`).
        if !rutent_prov::pki::names_client_auth(end_entity.as_ref()) {
            return Err(refused(CertificateError::InvalidPurpose));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::{LOGIN_PREFIX, login_of};

    fn naming(uris: &[&str]) -> Vec<u8> {
        let key = rcgen::KeyPair::generate().expect("a key");
        let mut params = rcgen::CertificateParams::new(vec!["caller".to_owned()]).expect("params");
        for uri in uris {
            params.subject_alt_names.push(rcgen::SanType::URI(
                rcgen::Ia5String::try_from(*uri).expect("a URI"),
            ));
        }
        params
            .self_signed(&key)
            .expect("a certificate")
            .der()
            .to_vec()
    }

    /// A certificate names its caller's login in one URI under the prefix: none, an empty one, or two is no login.
    // verifies: REQ-AUZ-1
    #[test]
    fn a_certificate_names_one_login_or_none() {
        let one = format!("{LOGIN_PREFIX}operator-login");
        let other = format!("{LOGIN_PREFIX}staff-login");
        assert_eq!(
            login_of(&naming(&[&one, "https://elsewhere.example"])),
            Some("operator-login".to_owned())
        );
        assert_eq!(login_of(&naming(&[])), None);
        assert_eq!(login_of(&naming(&[LOGIN_PREFIX])), None);
        assert_eq!(login_of(&naming(&[&one, &other])), None);
        assert_eq!(login_of(b"not a certificate"), None);
    }
}
