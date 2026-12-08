//! A certificate's purpose, as the hosts' verifiers read it (`B-M-PKI-1`): `clientAuth` named in the extended key usage,
//! and nothing less. A leaf with no such extension, one made for a server, and one that doesn't parse are not a client's.

use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};
use rutent_prov::pki::names_client_auth;

fn leaf(purposes: Vec<ExtendedKeyUsagePurpose>) -> Vec<u8> {
    let ca_key = KeyPair::generate().expect("a key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).expect("a CA");
    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(vec!["caller.example".to_owned()]).expect("params");
    params.extended_key_usages = purposes;
    params
        .signed_by(&key, &ca, &ca_key)
        .expect("a leaf")
        .der()
        .to_vec()
}

// verifies: REQ-AUZ-1
#[test]
fn a_certificate_is_a_clients_only_where_it_names_client_auth() {
    assert!(names_client_auth(&leaf(vec![
        ExtendedKeyUsagePurpose::ClientAuth
    ])));
    assert!(names_client_auth(&leaf(vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ])));
    // No extension at all: the web PKI would let it pass, and this doesn't.
    assert!(!names_client_auth(&leaf(vec![])));
    // Made for a server, for signing code, or for any purpose.
    assert!(!names_client_auth(&leaf(vec![
        ExtendedKeyUsagePurpose::ServerAuth
    ])));
    assert!(!names_client_auth(&leaf(vec![
        ExtendedKeyUsagePurpose::CodeSigning
    ])));
    assert!(!names_client_auth(&leaf(vec![
        ExtendedKeyUsagePurpose::Any
    ])));
}

// verifies: REQ-AUZ-1
#[test]
fn what_is_not_a_certificate_is_not_a_clients() {
    let good = leaf(vec![ExtendedKeyUsagePurpose::ClientAuth]);
    assert!(!names_client_auth(&[]));
    assert!(!names_client_auth(b"not a certificate"));
    // Every cut of a good certificate is refused, never a panic.
    for end in 0..good.len() {
        assert!(!names_client_auth(&good[..end]), "cut at {end}");
    }
}
