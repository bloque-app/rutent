//! Core's side of the reader link's TLS (`T-020-60`, `DEC-28`): the operator's CA as the one trust anchor, held to be a
//! CA, and Core's own client certificate and key, on `rustls` with its `ring` provider (no `aws-lc-rs`, no built-in root
//! store). The host's certificate is held to that CA and to the subject name the listing names, never to a pinned leaf.
//!
//! **Through a listed intermediate** (`m4-operator-ca`, `T-030-03`). Where the operator's CA is an offline root with
//! intermediates that issue online, [`ReaderTls::through`] holds the host's certificate to a chain through one of the
//! [`Intermediates`] the deployment lists by fingerprint, as the core host's transport holds its callers': a host
//! certificate under any other intermediate, even one the root signed, or under the root itself, is refused, so an
//! intermediate withdrawn from the list reaches no reader link.

use std::collections::BTreeSet;
use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};

/// Why Core's side of the reader link wasn't built from what the deployment handed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsRefusal {
    /// The operator's CA isn't one PEM certificate.
    CaUnreadable,
    /// The certificate handed as the operator's CA is no CA: it has no basic constraints naming it one, as a leaf's
    /// certificate has none, so a leaf put in the CA's place fails closed (#343's review, L3; the CA basic-constraints
    /// check).
    NotACa,
    /// Core's certificate chain isn't PEM, or holds no certificate.
    ChainUnreadable,
    /// Core's key isn't PEM.
    KeyUnreadable,
    /// `rustls` refused the anchor, the chain or the key.
    Refused,
    /// An accepted intermediate's fingerprint isn't a SHA-256 digest in lower-case hexadecimal, or none is listed.
    IntermediatesUnreadable,
}

/// The intermediates of the operator's CA a deployment accepts, each by the SHA-256 digest of its certificate (DER),
/// in lower-case hexadecimal (`m4-operator-ca`, `T-030-03`). A chain through any other intermediate is refused, even
/// one the root signed: withdrawing a compromised or rotated-out intermediate is taking it off this list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intermediates(BTreeSet<String>);

impl Intermediates {
    /// The intermediates `fingerprints` name.
    ///
    /// # Errors
    ///
    /// [`TlsRefusal::IntermediatesUnreadable`] where one isn't 64 lower-case hexadecimal digits, or none is given: a
    /// deployment that lists none accepts no chain, which is never what it means.
    pub fn new<S: AsRef<str>>(
        fingerprints: impl IntoIterator<Item = S>,
    ) -> Result<Self, TlsRefusal> {
        let mut listed = BTreeSet::new();
        for fingerprint in fingerprints {
            let fingerprint = fingerprint.as_ref();
            let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
            if fingerprint.len() != 64 || !fingerprint.bytes().all(hex) {
                return Err(TlsRefusal::IntermediatesUnreadable);
            }
            listed.insert(fingerprint.to_owned());
        }
        if listed.is_empty() {
            return Err(TlsRefusal::IntermediatesUnreadable);
        }
        Ok(Intermediates(listed))
    }

    /// Whether `certificate` (DER) is one of the listed intermediates.
    pub fn lists(&self, certificate: &[u8]) -> bool {
        self.0
            .contains(&rutent_prov::module::wire::sha256(certificate))
    }

    /// Those of `presented` this list names, in their order: the only intermediates a chain may be built through.
    pub fn listed<'a>(&self, presented: &[CertificateDer<'a>]) -> Vec<CertificateDer<'a>> {
        presented
            .iter()
            .filter(|c| self.lists(c.as_ref()))
            .cloned()
            .collect()
    }
}

/// The host's certificate, held to a chain from the operator's root through a listed intermediate: the presented
/// intermediates the list doesn't name are dropped before the chain is built, and a leaf that chains to the root with
/// no intermediate at all is refused.
#[derive(Debug)]
struct ThroughListed {
    inner: Arc<WebPkiServerVerifier>,
    listed: Intermediates,
}

impl ServerCertVerifier for ThroughListed {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let listed = self.listed.listed(intermediates);
        let unlisted = || rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer);
        if listed.is_empty() {
            return Err(unlisted());
        }
        // A leaf the root signed itself chains through no intermediate, listed or not.
        if self
            .inner
            .verify_server_cert(end_entity, &[], server_name, ocsp_response, now)
            .is_ok()
        {
            return Err(unlisted());
        }
        self.inner
            .verify_server_cert(end_entity, &listed, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Core's TLS for the reader link: the client configuration, and the SHA-256 digest of the operator's CA it anchors
/// on, which each listing's `ca` must name.
#[derive(Clone)]
pub struct ReaderTls {
    pub(super) client: Arc<ClientConfig>,
    ca_sha256: String,
}

impl core::fmt::Debug for ReaderTls {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ReaderTls")
            .field("ca_sha256", &self.ca_sha256)
            .finish_non_exhaustive()
    }
}

impl ReaderTls {
    /// Core's TLS from what the deployment hands it, as PEM: `ca`, the operator's CA certificate, the one anchor, which
    /// must be a CA by its basic constraints; `chain`, Core's client certificate the CA issued, then any intermediates;
    /// and `key`, its private key.
    ///
    /// # Errors
    ///
    /// Each as [`TlsRefusal`] names it.
    pub fn new(ca: &[u8], chain: &[u8], key: &[u8]) -> Result<Self, TlsRefusal> {
        Self::build(ca, chain, key, None)
    }

    /// [`ReaderTls::new`], with the host's certificate held to a chain from `ca`, the operator's root, through one of
    /// `intermediates` (`m4-operator-ca`, `T-030-03`, `DEC-28`).
    ///
    /// # Errors
    ///
    /// As [`ReaderTls::new`].
    pub fn through(
        ca: &[u8],
        chain: &[u8],
        key: &[u8],
        intermediates: &Intermediates,
    ) -> Result<Self, TlsRefusal> {
        Self::build(ca, chain, key, Some(intermediates))
    }

    fn build(
        ca: &[u8],
        chain: &[u8],
        key: &[u8],
        intermediates: Option<&Intermediates>,
    ) -> Result<Self, TlsRefusal> {
        let mut anchors = CertificateDer::pem_slice_iter(ca);
        let anchor = anchors
            .next()
            .and_then(Result::ok)
            .ok_or(TlsRefusal::CaUnreadable)?;
        if anchors.next().is_some() {
            return Err(TlsRefusal::CaUnreadable);
        }
        if !is_ca(anchor.as_ref()) {
            return Err(TlsRefusal::NotACa);
        }
        let ca_sha256 = rutent_prov::module::wire::sha256(anchor.as_ref());
        let mut roots = RootCertStore::empty();
        roots.add(anchor).map_err(|_| TlsRefusal::Refused)?;
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain)
            .collect::<Result<_, _>>()
            .map_err(|_| TlsRefusal::ChainUnreadable)?;
        if chain.is_empty() {
            return Err(TlsRefusal::ChainUnreadable);
        }
        let key = PrivateKeyDer::from_pem_slice(key).map_err(|_| TlsRefusal::KeyUnreadable)?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|_| TlsRefusal::Refused)?;
        let builder = match intermediates {
            None => builder.with_root_certificates(roots),
            Some(listed) => {
                let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
                    .build()
                    .map_err(|_| TlsRefusal::Refused)?;
                builder
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(ThroughListed {
                        inner,
                        listed: listed.clone(),
                    }))
            }
        };
        let mut client = builder
            .with_client_auth_cert(chain, key)
            .map_err(|_| TlsRefusal::Refused)?;
        client.resumption = rustls::client::Resumption::disabled();
        client.enable_early_data = false;
        Ok(ReaderTls {
            client: Arc::new(client),
            ca_sha256,
        })
    }

    /// The SHA-256 digest of the operator's CA certificate (DER), in lower-case hexadecimal: what a listing's `ca`
    /// must name for Core to ask its reader at all.
    pub fn ca_sha256(&self) -> &str {
        &self.ca_sha256
    }
}

/// Whether the certificate `der` names itself a CA: its basic constraints extension (`2.5.29.19`) is present with
/// `cA` true (RFC 5280 §4.2.1.9). A certificate without the extension, or with `cA` false or absent, is a leaf's.
pub fn is_ca(der: &[u8]) -> bool {
    basic_constraints_ca(der).unwrap_or(false)
}

/// One DER element: its tag, and its contents.
fn element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let length = rest[..count]
            .iter()
            .fold(0usize, |n, &b| (n << 8) | usize::from(b));
        (length, &rest[count..])
    };
    if rest.len() < length {
        return None;
    }
    Some((tag, &rest[..length], &rest[length..]))
}

/// The basic constraints' `cA`, where the certificate states the extension: `Some(false)` where it doesn't, and
/// `None` where the certificate doesn't read as DER.
fn basic_constraints_ca(der: &[u8]) -> Option<bool> {
    const SEQUENCE: u8 = 0x30;
    const EXTENSIONS: u8 = 0xa3;
    const OID: u8 = 0x06;
    const BOOLEAN: u8 = 0x01;
    const OCTETS: u8 = 0x04;
    const BASIC_CONSTRAINTS: [u8; 3] = [0x55, 0x1d, 0x13];
    let (tag, certificate, _) = element(der)?;
    if tag != SEQUENCE {
        return None;
    }
    let (tag, mut tbs, _) = element(certificate)?;
    if tag != SEQUENCE {
        return None;
    }
    while !tbs.is_empty() {
        let (tag, contents, rest) = element(tbs)?;
        tbs = rest;
        if tag != EXTENSIONS {
            continue;
        }
        let (tag, mut extensions, _) = element(contents)?;
        if tag != SEQUENCE {
            return None;
        }
        while !extensions.is_empty() {
            let (tag, extension, rest) = element(extensions)?;
            extensions = rest;
            if tag != SEQUENCE {
                return None;
            }
            let (tag, oid, mut fields) = element(extension)?;
            if tag != OID || oid != BASIC_CONSTRAINTS {
                continue;
            }
            // `critical`, where stated, then the value's octets.
            let (mut tag, mut value, rest) = element(fields)?;
            if tag == BOOLEAN {
                fields = rest;
                (tag, value, _) = element(fields)?;
            }
            if tag != OCTETS {
                return None;
            }
            let (tag, constraints, _) = element(value)?;
            if tag != SEQUENCE {
                return None;
            }
            if constraints.is_empty() {
                return Some(false);
            }
            let (tag, ca, _) = element(constraints)?;
            return Some(tag == BOOLEAN && ca.first().is_some_and(|&b| b != 0));
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::{element, is_ca};

    fn tlv(tag: u8, contents: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if contents.len() < 0x80 {
            out.push(u8::try_from(contents.len()).unwrap());
        } else {
            out.push(0x82);
            out.extend_from_slice(&u16::try_from(contents.len()).unwrap().to_be_bytes());
        }
        out.extend_from_slice(contents);
        out
    }

    /// A certificate's outline: what the parser reads of it, the TBS's fields before the extensions stood in for by
    /// one integer.
    fn certificate(extensions: Option<Vec<u8>>) -> Vec<u8> {
        let mut tbs = tlv(0x02, &[0x01]);
        if let Some(extensions) = extensions {
            tbs.extend(tlv(0xa3, &tlv(0x30, &extensions)));
        }
        let mut body = tlv(0x30, &tbs);
        body.extend(tlv(0x30, &[]));
        tlv(0x30, &body)
    }

    fn basic_constraints(critical: bool, ca: Option<bool>) -> Vec<u8> {
        let mut value = Vec::new();
        if let Some(ca) = ca {
            value.extend(tlv(0x01, &[if ca { 0xff } else { 0x00 }]));
        }
        let mut extension = tlv(0x06, &[0x55, 0x1d, 0x13]);
        if critical {
            extension.extend(tlv(0x01, &[0xff]));
        }
        extension.extend(tlv(0x04, &tlv(0x30, &value)));
        tlv(0x30, &extension)
    }

    // verifies: DEC-28
    #[test]
    fn only_a_certificate_whose_basic_constraints_name_it_a_ca_is_one() {
        assert!(is_ca(&certificate(Some(basic_constraints(
            true,
            Some(true)
        )))));
        assert!(is_ca(&certificate(Some(basic_constraints(
            false,
            Some(true)
        )))));
        assert!(!is_ca(&certificate(Some(basic_constraints(
            true,
            Some(false)
        )))));
        assert!(!is_ca(&certificate(Some(basic_constraints(true, None)))));
        // A leaf's: extensions, none of them basic constraints; or no extensions at all.
        let key_usage = tlv(0x30, &{
            let mut e = tlv(0x06, &[0x55, 0x1d, 0x0f]);
            e.extend(tlv(0x04, &tlv(0x03, &[0x05, 0xa0])));
            e
        });
        assert!(!is_ca(&certificate(Some(key_usage))));
        assert!(!is_ca(&certificate(None)));
        assert!(!is_ca(b"not der"));
        assert!(element(&[0x30, 0x85, 1, 1, 1, 1, 1]).is_none());
    }

    /// A CA named `name`, the root where `under` is none, else an intermediate `under` signed.
    fn ca(
        name: &str,
        under: Option<&(rcgen::Certificate, rcgen::KeyPair)>,
    ) -> (rcgen::Certificate, rcgen::KeyPair) {
        let key = rcgen::KeyPair::generate().expect("a key");
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let certificate = match under {
            None => params.self_signed(&key),
            Some((issuer, issuer_key)) => params.signed_by(&key, issuer, issuer_key),
        }
        .expect("a CA");
        (certificate, key)
    }

    /// The reader host's certificate is held to a chain from the operator's root through a listed intermediate
    /// (`T-030-03`, `DEC-28`): one under an intermediate the list doesn't name, even with a listed one presented beside
    /// it, one the root signed itself, and one presented without its intermediate are each refused.
    // verifies: DEC-28, AC-25
    #[test]
    fn reader_hosts_certificate_chains_to_the_root_through_a_listed_intermediate_or_is_refused() {
        use std::sync::Arc;

        use rustls::client::WebPkiServerVerifier;
        use rustls::client::danger::ServerCertVerifier as _;
        use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

        use super::{Intermediates, ReaderTls, ThroughListed, TlsRefusal};

        let root = ca("operator root", None);
        let accepted = ca("operator intermediate 1", Some(&root));
        let withdrawn = ca("operator intermediate 0", Some(&root));
        let leaf = |issuer: &(rcgen::Certificate, rcgen::KeyPair)| {
            let key = rcgen::KeyPair::generate().expect("a key");
            let certificate = rcgen::CertificateParams::new(vec!["reader-host".to_owned()])
                .expect("params")
                .signed_by(&key, &issuer.0, &issuer.1)
                .expect("a leaf");
            (certificate, key)
        };
        let (current, old, rooted) = (leaf(&accepted), leaf(&withdrawn), leaf(&root));
        let listed = Intermediates::new([rutent_prov::module::wire::sha256(accepted.0.der())])
            .expect("the list");
        let mut roots = rustls::RootCertStore::empty();
        roots.add(root.0.der().clone()).expect("the root");
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = ThroughListed {
            inner: WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .expect("a verifier"),
            listed: listed.clone(),
        };
        let name = ServerName::try_from("reader-host").expect("a name");
        let holds = |leaf: &rcgen::Certificate, presented: &[&rcgen::Certificate]| {
            let presented: Vec<CertificateDer<'_>> =
                presented.iter().map(|c| c.der().clone()).collect();
            verifier
                .verify_server_cert(leaf.der(), &presented, &name, &[], UnixTime::now())
                .is_ok()
        };
        assert!(
            holds(&current.0, &[&accepted.0]),
            "through the listed intermediate"
        );
        assert!(
            !holds(&old.0, &[&withdrawn.0]),
            "under one the list doesn't name"
        );
        assert!(
            !holds(&old.0, &[&withdrawn.0, &accepted.0]),
            "a listed one beside it builds no chain"
        );
        assert!(
            !holds(&rooted.0, &[]),
            "the root's own leaf, through no intermediate"
        );
        assert!(
            !holds(&rooted.0, &[&accepted.0]),
            "the root's own leaf, a listed one beside it"
        );
        assert!(!holds(&current.0, &[]), "without its intermediate");

        // Core's side takes the list, and refuses one that isn't a list of digests.
        let chain = current.0.pem() + &accepted.0.pem();
        assert!(
            ReaderTls::through(
                root.0.pem().as_bytes(),
                chain.as_bytes(),
                current.1.serialize_pem().as_bytes(),
                &listed
            )
            .is_ok()
        );
        assert_eq!(
            Intermediates::new(Vec::<String>::new()),
            Err(TlsRefusal::IntermediatesUnreadable)
        );
        assert_eq!(
            Intermediates::new(["AB".repeat(32)]),
            Err(TlsRefusal::IntermediatesUnreadable),
            "lower-case hexadecimal only"
        );
    }
}
