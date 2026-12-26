//! The link to Core (`T-015-04` part 1, `DEC-28`): mTLS under the operator's CA, on rustls with its ring provider.

mod common;

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rutent_reader_host::link::{Link, LinkLimits, LinkTls, read_answer, write_question};

const HOST_NAME: &str = "readers.operator.example";
const CORE_NAME: &str = "core.operator.example";

/// A certificate authority, and the leaves it issues: the operator's root, and two intermediates under it that issue
/// the leaves (`m4-operator-ca`, `T-030-23`). Intermediate 0 is the one the host lists; 1 is another the root signed,
/// which the list does not name.
struct Authority {
    certificate: Certificate,
    key: KeyPair,
    intermediates: Vec<(Certificate, KeyPair)>,
}

struct Leaf {
    chain: Vec<CertificateDer<'static>>,
    chain_pem: String,
    key_der: Vec<u8>,
    key_pem: String,
}

impl Authority {
    fn new() -> Self {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let certificate = params.self_signed(&key).unwrap();
        let intermediates = (0..2)
            .map(|_| {
                let issuing = KeyPair::generate().unwrap();
                let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
                params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
                let issued = params.signed_by(&issuing, &certificate, &key).unwrap();
                (issued, issuing)
            })
            .collect();
        Authority {
            certificate,
            key,
            intermediates,
        }
    }

    fn pem(&self) -> String {
        self.certificate.pem()
    }

    /// The fingerprint the host's list names intermediate `which` by: the SHA-256 digest of its certificate (DER), in
    /// lower-case hexadecimal.
    fn fingerprint(&self, which: usize) -> String {
        rutent_reader_host::link::fingerprint_of(self.intermediates[which].0.der().as_ref())
    }

    /// The list the host accepts: intermediate 0 alone.
    fn listed(&self) -> Vec<String> {
        vec![self.fingerprint(0)]
    }

    /// A leaf under intermediate 0, presented with it.
    fn issue(&self, name: &str, purpose: ExtendedKeyUsagePurpose) -> Leaf {
        self.issue_for(name, vec![purpose])
    }

    /// A leaf with the purposes given: none is a certificate with no extended key usage at all.
    fn issue_for(&self, name: &str, purposes: Vec<ExtendedKeyUsagePurpose>) -> Leaf {
        self.issue_under_for(0, name, purposes)
    }

    /// A leaf under intermediate `which`, presented with it.
    fn issue_under(&self, which: usize, name: &str, purpose: ExtendedKeyUsagePurpose) -> Leaf {
        self.issue_under_for(which, name, vec![purpose])
    }

    fn issue_under_for(
        &self,
        which: usize,
        name: &str,
        purposes: Vec<ExtendedKeyUsagePurpose>,
    ) -> Leaf {
        let (intermediate, intermediate_key) = &self.intermediates[which];
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
        params.extended_key_usages = purposes;
        let leaf = params
            .signed_by(&key, intermediate, intermediate_key)
            .unwrap();
        Leaf {
            chain: vec![leaf.der().clone(), intermediate.der().clone()],
            chain_pem: leaf.pem() + &intermediate.pem(),
            key_der: key.serialize_der(),
            key_pem: key.serialize_pem(),
        }
    }

    /// A leaf the root signed itself, with no intermediate: chains to the anchor, through none.
    fn issue_from_root(&self, name: &str, purpose: ExtendedKeyUsagePurpose) -> Leaf {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
        params.extended_key_usages = vec![purpose];
        let leaf = params
            .signed_by(&key, &self.certificate, &self.key)
            .unwrap();
        Leaf {
            chain: vec![leaf.der().clone()],
            chain_pem: leaf.pem(),
            key_der: key.serialize_der(),
            key_pem: key.serialize_pem(),
        }
    }
}

/// Core's side of the link: the operator's CA as its one anchor, the listed subject name, and a client certificate
/// or none.
fn client(operator: &Authority, certificate: Option<&Leaf>) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(operator.certificate.der().clone()).unwrap();
    let builder =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
    Arc::new(match certificate {
        Some(leaf) => builder
            .with_client_auth_cert(
                leaf.chain.clone(),
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf.key_der.clone())),
            )
            .unwrap(),
        None => builder.with_no_client_auth(),
    })
}

/// Asks one question over the link, holding the host to `name`: the answer's bytes, or why there are none.
fn over_link(
    config: Arc<ClientConfig>,
    at: SocketAddr,
    name: &str,
    question: &[u8],
) -> io::Result<Vec<u8>> {
    let tcp = TcpStream::connect_timeout(&at, Duration::from_secs(5))?;
    tcp.set_read_timeout(Some(Duration::from_secs(30)))?;
    let connection = ClientConnection::new(config, ServerName::try_from(name.to_owned()).unwrap())
        .map_err(io::Error::other)?;
    let mut stream = StreamOwned::new(connection, tcp);
    write_question(&mut stream, question)?;
    match read_answer(&mut stream)? {
        Some(answer) if !answer.is_empty() => Ok(answer),
        _ => Err(io::Error::other("no answer")),
    }
}

fn serve(operator: &Authority, host_leaf: &Leaf, rig: Rig) -> Link {
    let tls = LinkTls::new(
        operator.pem().as_bytes(),
        host_leaf.chain_pem.as_bytes(),
        host_leaf.key_pem.as_bytes(),
        CORE_NAME,
        &operator.listed(),
    )
    .unwrap();
    Link::serve(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        tls,
        Arc::new(rig.host),
    )
    .unwrap()
}

// verifies: DEC-28
#[test]
fn reader_host_takes_a_connection_only_from_a_client_certificate_the_operators_ca_issued() {
    let operator = Authority::new();
    let stranger = Authority::new();
    let reader = rpc_reader("base", &[]);
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&reader.name, Duration::from_secs(30)));
    let link = serve(
        &operator,
        &operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth),
        rig,
    );

    let question = question("base", "base", status_of("0xmove"));
    let bytes = serde_json::to_vec(&question).unwrap();
    let ask_as = |certificate: Option<&Leaf>| {
        over_link(
            client(&operator, certificate),
            link.address(),
            HOST_NAME,
            &bytes,
        )
    };

    // Core's certificate, from the operator's CA: answered, and the answer holds.
    let core = operator.issue(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    let answer = ask_as(Some(&core)).expect("Core is answered");
    let statement = as_core_reads(&answer, &question, &reader);
    assert!(unreadable(&statement.statement).is_none(), "{statement:?}");

    // No certificate; one another CA issued under Core's name; one the operator's CA issued for someone else.
    assert!(ask_as(None).is_err(), "no client certificate");
    let forged = stranger.issue(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    assert!(
        ask_as(Some(&forged)).is_err(),
        "Core's name from another CA"
    );
    let other = operator.issue("desk.operator.example", ExtendedKeyUsagePurpose::ClientAuth);
    assert!(
        ask_as(Some(&other)).is_err(),
        "the operator's CA, not for Core"
    );

    // Core is still answered after them.
    assert!(ask_as(Some(&core)).is_ok());
}

// verifies: DEC-28
#[test]
fn core_holds_the_host_to_the_operators_ca_and_the_listed_name_and_takes_a_rotated_leaf() {
    let operator = Authority::new();
    let reader = rpc_reader("base", &[]);
    let core = operator.issue(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    let question = serde_json::to_vec(&question("base", "base", network_rules())).unwrap();

    for _rotation in 0..2 {
        // Each start presents a new leaf, under the same CA and name: Core's configuration is the same.
        let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
        assert!(rig.host.wait_ready(&reader.name, Duration::from_secs(30)));
        let link = serve(
            &operator,
            &operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth),
            rig,
        );
        assert!(
            over_link(
                client(&operator, Some(&core)),
                link.address(),
                HOST_NAME,
                &question
            )
            .is_ok()
        );
        // A name the listing doesn't name is refused by Core.
        assert!(
            over_link(
                client(&operator, Some(&core)),
                link.address(),
                "other.operator.example",
                &question
            )
            .is_err()
        );
    }

    // A host whose leaf another CA issued, under the listed name, is refused by Core.
    let stranger = Authority::new();
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    let link = serve(
        &operator,
        &stranger.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth),
        rig,
    );
    assert!(
        over_link(
            client(&operator, Some(&core)),
            link.address(),
            HOST_NAME,
            &question
        )
        .is_err()
    );
}

// verifies: DEC-28
#[test]
fn link_closes_a_handshake_past_its_deadline_and_keeps_room_for_core() {
    use std::io::Read;
    let operator = Authority::new();
    let reader = rpc_reader("base", &[]);
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&reader.name, Duration::from_secs(30)));
    let leaf = operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let tls = LinkTls::new(
        operator.pem().as_bytes(),
        leaf.chain_pem.as_bytes(),
        leaf.key_pem.as_bytes(),
        CORE_NAME,
        &operator.listed(),
    )
    .unwrap();
    // Two at once in their handshake from one source address, of eight in all.
    let limits = LinkLimits {
        handshake: Duration::from_millis(1_000),
        handshaking: 8,
        handshaking_per_source: 2,
        ..LinkLimits::default()
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Link::serve_with(listener, tls, Arc::new(rig.host), limits).unwrap();

    // Peers that never authenticate, from one address: two are held, each no longer than the handshake's deadline, and
    // a third, past that address's share, is closed at once.
    let connect = || {
        let tcp = TcpStream::connect(link.address()).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp
    };
    let (mut first, mut second) = (connect(), connect());
    std::thread::sleep(Duration::from_millis(100));
    let mut third = connect();
    let closed = |tcp: &mut TcpStream| {
        let started = std::time::Instant::now();
        let mut byte = [0u8; 1];
        let ended = match tcp.read(&mut byte) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => !matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ),
        };
        (ended, started.elapsed())
    };
    let (ended, took) = closed(&mut third);
    assert!(
        ended && took < Duration::from_millis(300),
        "the third is closed at once: {took:?}"
    );
    for tcp in [&mut first, &mut second] {
        let (ended, took) = closed(tcp);
        assert!(
            ended && took < Duration::from_millis(2_500),
            "closed at the handshake's deadline: {took:?}"
        );
    }

    // Core is answered once they are gone.
    std::thread::sleep(Duration::from_millis(100));
    let core = operator.issue(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    let question = serde_json::to_vec(&question("base", "base", network_rules())).unwrap();
    assert!(
        over_link(
            client(&operator, Some(&core)),
            link.address(),
            HOST_NAME,
            &question
        )
        .is_ok()
    );
}

// verifies: DEC-28
#[test]
fn hosts_own_server_certificate_presented_as_a_client_is_refused() {
    let operator = Authority::new();
    let reader = rpc_reader("base", &[]);
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&reader.name, Duration::from_secs(30)));
    let host_leaf = operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let link = serve(&operator, &host_leaf, rig);
    let question = serde_json::to_vec(&question("base", "base", network_rules())).unwrap();
    let ask_as = |certificate: &Leaf| {
        over_link(
            client(&operator, Some(certificate)),
            link.address(),
            HOST_NAME,
            &question,
        )
    };

    // The host's own leaf, chain and key, from the operator's CA, presented back to it as a client: refused.
    assert!(
        ask_as(&host_leaf).is_err(),
        "the host's own server certificate is no client"
    );
    // A server certificate under Core's own name from the operator's CA: refused for its purpose alone.
    let core_named_server = operator.issue(CORE_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    assert!(
        ask_as(&core_named_server).is_err(),
        "a server certificate is no client, even under Core's name"
    );
    // A certificate with no purpose at all under Core's name, which the web PKI alone would let through as a client's
    // (`B-M-PKI-1`): refused, so a leaf a PKI role issued for any purpose is never Core.
    let core_named_for_nothing = operator.issue_for(CORE_NAME, vec![]);
    assert!(
        ask_as(&core_named_for_nothing).is_err(),
        "a certificate with no clientAuth purpose is no client, even under Core's name"
    );
    // Core's client certificate is answered beside them.
    let core = operator.issue(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    assert!(ask_as(&core).is_ok());
}

// verifies: DEC-28
#[test]
fn link_keeps_a_handshake_slot_for_core_that_peers_from_other_sources_cant_fill() {
    use std::io::Read;
    let operator = Authority::new();
    let reader = rpc_reader("base", &[]);
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&reader.name, Duration::from_secs(30)));
    let leaf = operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let tls = LinkTls::new(
        operator.pem().as_bytes(),
        leaf.chain_pem.as_bytes(),
        leaf.key_pem.as_bytes(),
        CORE_NAME,
        &operator.listed(),
    )
    .unwrap();
    // One handshake at a time overall and from one source, and one slot kept for Core.
    let limits = LinkLimits {
        handshake: Duration::from_secs(5),
        handshaking: 1,
        handshaking_per_source: 1,
        reserved_for_core: 1,
        ..LinkLimits::default()
    };
    let link = Link::serve_with(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        tls,
        Arc::new(rig.host),
        limits,
    )
    .unwrap();
    let core = operator.issue(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    let question = serde_json::to_vec(&question("base", "base", network_rules())).unwrap();
    let ask = || {
        over_link(
            client(&operator, Some(&core)),
            link.address(),
            HOST_NAME,
            &question,
        )
    };

    // Before Core has authenticated, a peer that never does holds the one slot, and Core is closed at once.
    let held = TcpStream::connect(link.address()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        ask().is_err(),
        "no slot is kept for a source not yet Core's"
    );
    drop(held);
    std::thread::sleep(Duration::from_millis(200));

    // Core authenticates once: its source is remembered.
    assert!(ask().is_ok());

    // A peer holds the one slot again; Core takes the slot kept for it, and is answered.
    let mut held = TcpStream::connect(link.address()).unwrap();
    held.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(ask().is_ok(), "Core is answered past the bounds");
    // The kept slot was given back: Core is answered again while the peer still holds its slot.
    assert!(ask().is_ok());
    // And the peer is still held, not closed for Core's sake.
    let mut byte = [0u8; 1];
    held.set_nonblocking(true).unwrap();
    assert!(matches!(held.read(&mut byte), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
}

/// Core's client certificate is taken through a listed intermediate only (`m4-operator-ca`, `T-030-23`): a leaf under the
/// listed one is answered; one under another intermediate the operator's root also signed, which the list does not name,
/// fails its handshake (a withdrawn intermediate reaches no reader host); and so does a leaf the root signed itself,
/// through none. Core is answered after them.
// verifies: DEC-28, AC-25
#[test]
fn core_certificate_is_taken_through_a_listed_intermediate_and_a_withdrawn_one_is_refused() {
    let operator = Authority::new();
    let reader = rpc_reader("base", &[]);
    let rig = Rig::start(vec![reader.clone()], honest_pool(), &[]);
    assert!(rig.host.wait_ready(&reader.name, Duration::from_secs(30)));
    let link = serve(
        &operator,
        &operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth),
        rig,
    );
    let bytes = serde_json::to_vec(&question("base", "base", status_of("0xmove"))).unwrap();
    let ask_as = |leaf: &Leaf| {
        over_link(
            client(&operator, Some(leaf)),
            link.address(),
            HOST_NAME,
            &bytes,
        )
    };

    let listed = operator.issue_under(0, CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    assert!(
        ask_as(&listed).is_ok(),
        "a leaf under the listed intermediate"
    );
    let withdrawn = operator.issue_under(1, CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    assert!(
        ask_as(&withdrawn).is_err(),
        "the root signed it, but its intermediate is not on the list"
    );
    let from_root = operator.issue_from_root(CORE_NAME, ExtendedKeyUsagePurpose::ClientAuth);
    assert!(
        ask_as(&from_root).is_err(),
        "the root signed it itself, through no intermediate"
    );
    assert!(ask_as(&listed).is_ok(), "Core is answered after them");
}

/// A host that lists no intermediate does not start, and a list with one that is no fingerprint does not either
/// (`T-030-23`): it would accept no chain, which is never what it means.
// verifies: DEC-28
#[test]
fn host_that_lists_no_intermediate_does_not_start() {
    let operator = Authority::new();
    let host_leaf = operator.issue(HOST_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let tls = |list: &[String]| {
        LinkTls::new(
            operator.pem().as_bytes(),
            host_leaf.chain_pem.as_bytes(),
            host_leaf.key_pem.as_bytes(),
            CORE_NAME,
            list,
        )
    };
    assert!(tls(&operator.listed()).is_ok());
    assert!(tls(&[]).is_err(), "no intermediate listed");
    assert!(tls(&["not a fingerprint".to_owned()]).is_err());
    assert!(
        tls(&[operator.fingerprint(0).to_uppercase()]).is_err(),
        "the fingerprint is lower-case hexadecimal"
    );
    // The host's own configuration is held to the same: an empty list is refused at its check.
    let mut config = host_config(vec![rpc_reader("base", &[])]);
    assert!(config.check().is_ok());
    config.operator_ca_intermediates.clear();
    assert!(config.check().is_err());
}
