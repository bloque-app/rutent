//! What a certificate's purpose says (`B-M-PKI-1`). A copy of `rutent_prov::pki`: the reader host may name only the
//! provider system's admitted paths (`tools/boundary-check`), so it carries its own reading of the one extension, and the
//! two are kept the same by hand.
//!
//! The web PKI checks a leaf's extended key usage only where the certificate has one: a leaf with no such extension
//! passes as a client's and as a server's alike. The hosts' verifiers, which name a caller by one SAN, therefore hold a
//! caller's leaf to the `clientAuth` purpose themselves, so a certificate that Vault's PKI issued for a server, or for
//! no purpose, never passes as a login or as Core.
//!
//! The reading is of the one extension, on the DER the handshake carried, and nothing else about the certificate: its
//! chain, its names and its validity are the verifier's own.

/// `id-ce-extKeyUsage`, 2.5.29.37.
const EXTENDED_KEY_USAGE: [u8; 3] = [0x55, 0x1D, 0x25];

/// `id-kp-clientAuth`, 1.3.6.1.5.5.7.3.2.
const CLIENT_AUTH: [u8; 8] = [0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x02];

/// One DER element: its tag, its content, and what follows it. `None` for a length that overruns the input or that is
/// longer than four octets.
fn element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let octets = usize::from(first & 0x7F);
        if octets == 0 || octets > 4 || rest.len() < octets {
            return None;
        }
        let (length, rest) = rest.split_at(octets);
        (
            length
                .iter()
                .fold(0usize, |n, b| (n << 8) | usize::from(*b)),
            rest,
        )
    };
    (rest.len() >= length).then(|| {
        let (content, after) = rest.split_at(length);
        (tag, content, after)
    })
}

/// Whether the certificate `der` has the extended key usage extension and names `clientAuth` in it. A certificate with
/// no such extension, or one that doesn't parse, doesn't: it is not a client's.
pub fn names_client_auth(der: &[u8]) -> bool {
    read_client_auth(der).unwrap_or(false)
}

fn read_client_auth(der: &[u8]) -> Option<bool> {
    let (tag, certificate, _) = element(der)?;
    if tag != 0x30 {
        return None;
    }
    let (tag, tbs, _) = element(certificate)?;
    if tag != 0x30 {
        return None;
    }
    // The optional version, then the serial number, the signature algorithm, the issuer, the validity, the subject and
    // the public key.
    let (tag, _, after_version) = element(tbs)?;
    let mut rest = if tag == 0xA0 { after_version } else { tbs };
    for _ in 0..6 {
        rest = element(rest)?.2;
    }
    // The optional unique identifiers (tags 1 and 2), then the extensions (tag 3).
    let mut extensions = None;
    while !rest.is_empty() {
        let (tag, content, after) = element(rest)?;
        if tag == 0xA3 {
            extensions = Some(content);
        }
        rest = after;
    }
    let (tag, mut list, _) = element(extensions?)?;
    if tag != 0x30 {
        return None;
    }
    while !list.is_empty() {
        let (tag, extension, after) = element(list)?;
        list = after;
        if tag != 0x30 {
            return None;
        }
        let (tag, id, rest) = element(extension)?;
        if tag != 0x06 || id != EXTENDED_KEY_USAGE {
            continue;
        }
        // The criticality is optional; the value is an octet string holding the sequence of purposes.
        let (tag, value, after) = element(rest)?;
        let (tag, value) = if tag == 0x01 {
            let (tag, value, _) = element(after)?;
            (tag, value)
        } else {
            (tag, value)
        };
        if tag != 0x04 {
            return None;
        }
        let (tag, mut purposes, _) = element(value)?;
        if tag != 0x30 {
            return None;
        }
        while !purposes.is_empty() {
            let (tag, purpose, after) = element(purposes)?;
            if tag == 0x06 && purpose == CLIENT_AUTH {
                return Some(true);
            }
            purposes = after;
        }
        return Some(false);
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::names_client_auth;
    use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};

    fn leaf(purposes: Vec<ExtendedKeyUsagePurpose>) -> Vec<u8> {
        let ca_key = KeyPair::generate().expect("a key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).expect("a CA");
        let key = KeyPair::generate().expect("a key");
        let mut params = CertificateParams::new(vec!["core.example".to_owned()]).expect("params");
        params.extended_key_usages = purposes;
        params
            .signed_by(&key, &ca, &ca_key)
            .expect("a leaf")
            .der()
            .to_vec()
    }

    /// The reader host's copy reads what `rutent_prov::pki` reads: `clientAuth` named, and nothing less; and no cut of a
    /// good certificate is a client's (kept in step with `components/prov/tests/pki.rs`).
    // verifies: REQ-AUZ-1
    #[test]
    fn the_copy_names_a_client_only_where_the_certificate_does() {
        let good = leaf(vec![ExtendedKeyUsagePurpose::ClientAuth]);
        assert!(names_client_auth(&good));
        assert!(names_client_auth(&leaf(vec![
            ExtendedKeyUsagePurpose::ServerAuth,
            ExtendedKeyUsagePurpose::ClientAuth,
        ])));
        assert!(!names_client_auth(&leaf(vec![])));
        assert!(!names_client_auth(&leaf(vec![
            ExtendedKeyUsagePurpose::ServerAuth
        ])));
        assert!(!names_client_auth(&leaf(vec![
            ExtendedKeyUsagePurpose::Any
        ])));
        assert!(!names_client_auth(b"not a certificate"));
        for end in 0..good.len() {
            assert!(!names_client_auth(&good[..end]), "cut at {end}");
        }
    }
}
