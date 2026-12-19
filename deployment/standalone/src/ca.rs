//! The CA made for a run (`m4-operator-ca`'s shape): an offline root, the intermediate the settings accept, and every
//! leaf under that intermediate: the transport's, Core's on the reader link, the reader host's, and each caller's,
//! which names its login in a URI subject alternative name `urn:rutent:login:<login>`.
//!
//! The CA's own keys are never written: once the run is made, nothing more is issued under it.

use crate::util::{Failed, failed, sha256};

/// The prefix of the URI that names a caller's login in its certificate, as the transport reads it.
pub const LOGIN_PREFIX: &str = "urn:rutent:login:";

/// A certificate and its key.
pub struct Issued {
    /// The certificate.
    pub certificate: rcgen::Certificate,
    /// Its key.
    pub key: rcgen::KeyPair,
}

impl Issued {
    /// The SHA-256 digest of its certificate (DER), lower-case hexadecimal: how the settings name an intermediate.
    pub fn fingerprint(&self) -> String {
        sha256(self.certificate.der())
    }

    /// Its key, PEM.
    pub fn key_pem(&self) -> String {
        self.key.serialize_pem()
    }
}

/// A CA named `name`: the root where `under` is none, else an intermediate `under` signed.
pub fn authority(name: &str, under: Option<&Issued>) -> Result<Issued, Failed> {
    let key = rcgen::KeyPair::generate().map_err(|e| failed("a CA's key", e))?;
    let mut params =
        rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| failed("a CA", e))?;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    let certificate = match under {
        None => params.self_signed(&key),
        Some(issuer) => params.signed_by(&key, &issuer.certificate, &issuer.key),
    }
    .map_err(|e| failed(name, e))?;
    Ok(Issued { certificate, key })
}

/// A leaf `issuer` signs, naming the DNS names `dns` and the URIs `uris`, for the one purpose `purpose`: the extended key
/// usage the hosts' verifiers hold it to (`B-M-PKI-1`).
pub fn leaf(
    issuer: &Issued,
    dns: &[&str],
    uris: &[String],
    purpose: rcgen::ExtendedKeyUsagePurpose,
) -> Result<Issued, Failed> {
    let key = rcgen::KeyPair::generate().map_err(|e| failed("a leaf's key", e))?;
    let mut params =
        rcgen::CertificateParams::new(dns.iter().map(|d| (*d).to_owned()).collect::<Vec<_>>())
            .map_err(|e| failed("a leaf", e))?;
    for uri in uris {
        let uri = rcgen::Ia5String::try_from(uri.as_str()).map_err(|e| failed(uri, e))?;
        params.subject_alt_names.push(rcgen::SanType::URI(uri));
    }
    params.extended_key_usages = vec![purpose];
    let certificate = params
        .signed_by(&key, &issuer.certificate, &issuer.key)
        .map_err(|e| failed("a leaf", e))?;
    Ok(Issued { certificate, key })
}

/// The chain a leaf presents, PEM: the leaf, then the intermediate that issued it.
pub fn chain(leaf: &Issued, intermediate: &Issued) -> String {
    leaf.certificate.pem() + &intermediate.certificate.pem()
}

/// A caller's certificate under `intermediate`, naming `login`.
pub fn caller(intermediate: &Issued, login: &str) -> Result<Issued, Failed> {
    leaf(
        intermediate,
        &[],
        &[format!("{LOGIN_PREFIX}{login}")],
        rcgen::ExtendedKeyUsagePurpose::ClientAuth,
    )
}
