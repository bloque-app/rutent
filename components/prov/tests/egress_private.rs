//! Tests of the operator-named private destination: the one way an outside part reaches a private address, opened
//! by the host's operator and never by a declaration.
//!
//! Each rule has a test that fails if the rule is taken out:
//!
//! 1. a declaration that pins a private block is still refused, and its block opens nothing;
//! 2. it opens for one provider's release only, by the identifier and both parts' digests, for one exact host and
//!    port;
//! 3. every address the name resolves to falls inside a range written for it;
//! 4. never loopback, link-local or a listed metadata or platform address, whatever the range;
//! 5. TLS is verified for the configured name, no redirect either way, one resolution per connection;
//! 6. its own roots verify it and nothing else, each way, and missing or empty roots leave it closed;
//! 7. an egress layer has none unless one is opened.
//!
//! No test needs a network. Names resolve from a table; addresses are served by scripted connectors or by real TLS
//! servers on loopback that a mapped dialer stands in for.

#[path = "egress_support/mod.rs"]
mod support;
#[path = "tls_support/mod.rs"]
mod tls;

use std::net::IpAddr;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use rutent_contracts::module_interface::{
    AddressBlock, Declaration, Digest, DigestAlgorithm, DigestValue, Host, Identifier, Parts,
    RuleViolation, Scheme, validate_declaration, validate_record,
};
use rutent_prov::egress::{
    Egress, Endpoint, Method, OpenedDestination, Outcome, PrivateDestination, Refusal, Request,
    TlsConnector,
};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use support::*;

/// The private host the test declaration lists, as destination `book`.
const BOOK: &str = "book.private.example";
/// An address inside the range the operator writes for it.
const INSIDE: &str = "10.20.0.5";

/// The digests of a release's two parts: `seed` makes them differ.
fn program(sandboxed: u8, outside: u8) -> Parts<Digest> {
    let digest = |byte: u8| Digest {
        algorithm: DigestAlgorithm::Sha256,
        value: DigestValue::new(format!("{byte:02x}").repeat(32)).expect("a digest"),
    };
    Parts {
        sandboxed: digest(sandboxed),
        outside: digest(outside),
    }
}

/// `acme`'s declaration with operation `read` reaching `book` (`book.private.example`:443) and `api`, and
/// `book-alt` (the same host on 8443) under operation `read-alt`. Every one is declared `public`: nothing in it
/// names a private address.
fn declaration_with_book(provider: &str) -> Declaration {
    let mut value = serde_json::to_value(declaration()).expect("JSON");
    value["provider"] = json!(provider);
    let outside = &mut value["outside"];
    outside["operations"]
        .as_array_mut()
        .expect("operations")
        .extend([
            json!({ "name": "read", "destinations": ["book", "api"], "secrets": [] }),
            json!({ "name": "read-alt", "destinations": ["book-alt"], "secrets": [] }),
        ]);
    outside["destinations"]
        .as_array_mut()
        .expect("destinations")
        .extend([
            json!({ "name": "book", "scheme": "https", "host": BOOK, "port": 443,
                    "response_cap_bytes": 65536, "addresses": "public" }),
            json!({ "name": "book-alt", "scheme": "https", "host": BOOK, "port": 8443,
                    "response_cap_bytes": 65536, "addresses": "public" }),
        ]);
    let declaration: Declaration = serde_json::from_value(value).expect("a declaration");
    validate_declaration(&declaration).expect("a declaration that pins nothing private");
    declaration
}

/// `read` in flight for `provider`'s release whose parts are `parts`.
fn reading(provider: &str, parts: Option<Parts<Digest>>) -> Flight {
    Flight {
        declaration: declaration_with_book(provider),
        in_flight: name("read"),
        secrets: Vec::new(),
        program: parts,
        ..Flight::payout("tx-private")
    }
}

/// The destination the operator opens: `acme`'s release `program(1, 2)`, `book.private.example`:443, inside
/// `ranges`.
fn opened_for(ranges: &[&str]) -> PrivateDestination {
    PrivateDestination::new(
        Identifier::new(PROVIDER.to_owned()).expect("an id"),
        program(1, 2),
        Host::new(BOOK.to_owned()).expect("a host"),
        NonZeroU16::new(443).expect("a port"),
        ranges
            .iter()
            .map(|r| AddressBlock::new((*r).to_owned()).expect("a block"))
            .collect(),
    )
    .expect("a private destination")
}

fn endpoint(host: &str, port: u16) -> Endpoint {
    Endpoint {
        scheme: Scheme::Https,
        host: host.to_owned(),
        port,
    }
}

fn get(target: &str) -> Request {
    Request::new(Method::Get, target, Vec::new(), Vec::new()).expect("a request")
}

/// Sends `read` to `book` through an egress layer over `resolver`, the public `main` connector and, if given, the
/// private destination over `private`.
fn send_to_book(
    flight: &Flight,
    resolver: &TableResolver,
    main: &ScriptedConnector,
    private: Option<(PrivateDestination, Arc<ScriptedConnector>)>,
) -> Outcome {
    let mut egress = Egress::new(resolver, main);
    if let Some((destination, connector)) = private {
        egress = egress.with_private(OpenedDestination::with_connector(destination, connector));
    }
    let mut log = Vec::new();
    let outcome = egress.send(
        &flight.call(),
        endpoint(BOOK, 443),
        get("/v1/rows"),
        &mut log,
    );
    assert_eq!(log.len(), 1, "one record, whatever the outcome");
    validate_record(&log[0]).expect("a valid record");
    outcome
}

// Rule 1 -------------------------------------------------------------------------------------------------------------

/// A declaration that pins a private block, or loopback, link-local or a metadata address, is refused by
/// `validate_declaration` exactly as before: the operator's exception lives in the host's settings, which the
/// declaration's check never reads. And sent anyway, past that check, with a private destination opened for the very
/// release, host and port, the declared block reaches nothing on its own: the refusal comes from the address check
/// when nothing is opened, and from the operator's ranges when it is.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_declaration_pinning_a_private_block_is_refused_as_before_and_opens_nothing() {
    for block in [
        "10.0.0.0/8",
        "10.20.0.0/16",
        "172.16.0.0/12",
        "192.168.1.0/24",
        "fd00::/8",
        "127.0.0.0/8",
        "169.254.169.254/32",
        "fe80::/10",
    ] {
        let mut value = serde_json::to_value(declaration_with_book(PROVIDER)).expect("JSON");
        value["outside"]["destinations"][3]["addresses"] = json!([block]);
        let pinned: Declaration = serde_json::from_value(value).expect("a declaration");
        let violations = validate_declaration(&pinned).expect_err(block);
        assert!(
            violations.iter().any(|v| matches!(
                v,
                RuleViolation::SpecialPurposeAddressBlock { destination: 3, .. }
            )),
            "{block}: {violations:?}"
        );

        // Past the check: nothing opened, the declared block is refused by the address check.
        let address = block.split('/').next().expect("an address");
        let flight = Flight {
            declaration: pinned,
            ..reading(PROVIDER, Some(program(1, 2)))
        };
        let resolver = TableResolver::default();
        resolver.then(BOOK, &[address]);
        let main = ScriptedConnector::default();
        main.answer(address, ok());
        assert_eq!(
            send_to_book(&flight, &resolver, &main, None),
            Outcome::Refused(Refusal::AddressNotAllowed),
            "{block}"
        );
        assert!(main.dials().is_empty(), "{block}");

        // Opened for another range: the declaration's block adds nothing to it.
        let private = Arc::new(ScriptedConnector::default());
        private.answer(address, ok());
        assert_eq!(
            send_to_book(
                &flight,
                &resolver,
                &main,
                Some((opened_for(&["10.99.0.0/16"]), private.clone()))
            ),
            Outcome::Refused(Refusal::AddressNotAllowed),
            "{block}"
        );
        assert!(private.dials().is_empty(), "{block}");
    }
}

// Rule 2 -------------------------------------------------------------------------------------------------------------

/// It opens for the named provider's release by its identifier and both its parts' digests, for one exact host and
/// port. A call with no program, a release whose sandboxed or outside part differs, another provider that declares
/// the same host and port (as one admitted under the same name with other binaries would be), and the same host on
/// another port are each refused, and the private address receives nothing.
// verifies: REQ-MDL-7, THR-79
#[test]
fn it_opens_only_for_the_named_provider_and_program_and_one_host_and_port() {
    let resolver = TableResolver::default();
    resolver.then(BOOK, &[INSIDE]);
    let main = ScriptedConnector::default();
    main.answer(INSIDE, ok());

    // The control: the named release reaches it, through the private connector alone.
    let private = Arc::new(ScriptedConnector::default());
    private.answer(INSIDE, ok());
    let named = reading(PROVIDER, Some(program(1, 2)));
    let outcome = send_to_book(
        &named,
        &resolver,
        &main,
        Some((opened_for(&["10.20.0.0/24"]), private.clone())),
    );
    assert!(
        matches!(outcome, Outcome::Completed(ref r) if r.status == 200),
        "{outcome:?}"
    );
    assert_eq!(private.dials().len(), 1);
    assert_eq!(private.dials()[0].name, BOOK);
    assert!(main.dials().is_empty(), "the deployment's connector never");

    for (case, flight) in [
        ("no program", reading(PROVIDER, None)),
        (
            "another sandboxed part",
            reading(PROVIDER, Some(program(9, 2))),
        ),
        (
            "another outside part",
            reading(PROVIDER, Some(program(1, 9))),
        ),
        (
            "another provider",
            reading("acme-other", Some(program(1, 2))),
        ),
    ] {
        let private = Arc::new(ScriptedConnector::default());
        private.answer(INSIDE, ok());
        let outcome = send_to_book(
            &flight,
            &resolver,
            &main,
            Some((opened_for(&["10.20.0.0/24"]), private.clone())),
        );
        assert_eq!(
            outcome,
            Outcome::Refused(Refusal::AddressNotAllowed),
            "{case}"
        );
        assert!(private.dials().is_empty(), "{case}");
    }
    assert!(main.dials().is_empty());

    // The same host on another port.
    let private = Arc::new(ScriptedConnector::default());
    private.answer(INSIDE, ok());
    let alt = Flight {
        in_flight: name("read-alt"),
        ..reading(PROVIDER, Some(program(1, 2)))
    };
    let egress = Egress::new(&resolver, &main).with_private(OpenedDestination::with_connector(
        opened_for(&["10.20.0.0/24"]),
        private.clone(),
    ));
    let mut log = Vec::new();
    let outcome = egress.send(&alt.call(), endpoint(BOOK, 8443), get("/"), &mut log);
    assert_eq!(outcome, Outcome::Refused(Refusal::AddressNotAllowed));
    assert!(private.dials().is_empty() && main.dials().is_empty());

    // An inexact host is refused when it is written.
    for bad in [
        "*.private.example",
        "book.private.example.",
        "10.20.0.5",
        "BOOK.private.example",
    ] {
        let made = PrivateDestination::new(
            Identifier::new(PROVIDER.to_owned()).expect("an id"),
            program(1, 2),
            Host::new(bad.to_owned()).expect("a host"),
            NonZeroU16::new(443).expect("a port"),
            vec![AddressBlock::new("10.20.0.0/24".to_owned()).expect("a block")],
        );
        assert!(made.is_err(), "{bad}");
    }
}

// Rule 3 -------------------------------------------------------------------------------------------------------------

/// Every address the name resolves to must fall inside a range the operator wrote for it: another private address,
/// one address of two outside, or a public address is refused; an address inside an IPv4 or an IPv6 range is reached.
/// A destination with no range is refused when it is written.
// verifies: REQ-MDL-7, THR-79
#[test]
fn every_address_it_resolves_to_must_fall_inside_a_range_written_for_it() {
    let ranges = ["10.20.0.0/24", "fd12:3456::/32"];
    for (answer, reached) in [
        (&[INSIDE][..], true),
        (&["fd12:3456::7"][..], true),
        (&[INSIDE, "10.20.0.6"][..], true),
        (&["10.20.1.5"][..], false),
        (&["192.168.0.5"][..], false),
        (&["fd12:3457::7"][..], false),
        (&[INSIDE, "10.30.0.5"][..], false),
        (&["10.30.0.5", INSIDE][..], false),
        (&[API][..], false),
        (&[][..], false),
    ] {
        let resolver = TableResolver::default();
        resolver.then(BOOK, answer);
        let main = ScriptedConnector::default();
        let private = Arc::new(ScriptedConnector::default());
        for address in answer {
            private.answer(address, ok());
            main.answer(address, ok());
        }
        let outcome = send_to_book(
            &reading(PROVIDER, Some(program(1, 2))),
            &resolver,
            &main,
            Some((opened_for(&ranges), private.clone())),
        );
        if reached {
            assert!(
                matches!(outcome, Outcome::Completed(_)),
                "{answer:?}: {outcome:?}"
            );
            assert_eq!(private.dials().len(), 1, "{answer:?}");
        } else {
            assert_eq!(
                outcome,
                Outcome::Refused(Refusal::AddressNotAllowed),
                "{answer:?}"
            );
            assert!(private.dials().is_empty(), "{answer:?}");
        }
        assert!(main.dials().is_empty(), "{answer:?}");
    }

    let none = PrivateDestination::new(
        Identifier::new(PROVIDER.to_owned()).expect("an id"),
        program(1, 2),
        Host::new(BOOK.to_owned()).expect("a host"),
        NonZeroU16::new(443).expect("a port"),
        Vec::new(),
    );
    assert!(none.is_err());
}

// Rule 4 -------------------------------------------------------------------------------------------------------------

/// Loopback, link-local and the listed metadata addresses are never reached, IPv4 or IPv6, even when the operator's
/// range covers them (all of IPv4 and IPv6 here, and each one's own block); nor any other special-purpose range
/// than the private-use ones. A private-use address in the same ranges is the control.
// verifies: REQ-MDL-7, THR-79
#[test]
fn it_never_reaches_loopback_link_local_or_a_metadata_address_whatever_the_range() {
    let never = [
        "127.0.0.1",
        "127.10.0.1",
        "0.0.0.0",
        "169.254.169.254",
        "169.254.10.1",
        "::1",
        "::",
        "fe80::1",
        "fd00:ec2::254",
        // The whole IPv6 metadata block, not its best-known address alone.
        "fd00:ec2::23",
        "fd00:ec2::",
        "fd00:ec2:ffff:ffff:ffff:ffff:ffff:ffff",
        // Other special-purpose ranges stay refused too.
        "100.64.0.1",
        "192.0.2.1",
        "224.0.0.1",
        "255.255.255.255",
        "2001:db8::1",
    ];
    for address in never {
        let own = if address.contains(':') {
            format!("{address}/128")
        } else {
            format!("{address}/32")
        };
        for ranges in [vec!["0.0.0.0/0", "::/0"], vec![own.as_str()]] {
            let destination = opened_for(&ranges);
            let ip: IpAddr = address.parse().expect("an address");
            assert!(!destination.allows(ip), "{address} under {ranges:?}");

            let resolver = TableResolver::default();
            resolver.then(BOOK, &[address]);
            let main = ScriptedConnector::default();
            let private = Arc::new(ScriptedConnector::default());
            private.answer(address, ok());
            assert_eq!(
                send_to_book(
                    &reading(PROVIDER, Some(program(1, 2))),
                    &resolver,
                    &main,
                    Some((destination, private.clone())),
                ),
                Outcome::Refused(Refusal::AddressNotAllowed),
                "{address} under {ranges:?}"
            );
            assert!(private.dials().is_empty(), "{address}");
        }
    }
    // The block written as the operator's own range opens none of it.
    let block = opened_for(&["fd00:ec2::/32"]);
    for address in ["fd00:ec2::254", "fd00:ec2::23", "fd00:ec2:1::1"] {
        assert!(
            !block.allows(address.parse().expect("an address")),
            "{address} under fd00:ec2::/32"
        );
    }
    let everything = opened_for(&["0.0.0.0/0", "::/0"]);
    // Next to the metadata block, the unique local range is still reachable.
    for control in [
        "10.0.0.1",
        "172.16.5.5",
        "192.168.7.7",
        "fd12::1",
        "fd00:ec1::1",
        "fd00:ec3::1",
    ] {
        assert!(
            everything.allows(control.parse().expect("an address")),
            "{control}"
        );
    }
}

/// Each listed metadata and platform address stays unreached whatever a written range says, whether or not its own
/// range is a private-use one, and so does each IPv4 one written inside IPv6.
// verifies: REQ-MDL-7, THR-79
#[test]
fn no_cloud_metadata_address_is_reached_whatever_a_written_range_says() {
    let mut metadata: Vec<String> = [
        "fd00:ec2::254",
        "fd00:ec2::23",
        "fd20:ce::254",
        "fd00:c1::a9fe:a9fe",
        "fd00:a9fe:a9fe::1",
        "fd00:42::42",
    ]
    .map(str::to_owned)
    .to_vec();
    for address in [
        "169.254.169.254",
        "169.254.170.2",
        "169.254.170.23",
        "100.100.100.200",
        "168.63.129.16",
    ] {
        let octets = address
            .parse::<std::net::Ipv4Addr>()
            .expect("an address")
            .octets();
        let high = u16::from_be_bytes([octets[0], octets[1]]);
        let low = u16::from_be_bytes([octets[2], octets[3]]);
        metadata.extend([
            address.to_owned(),
            format!("::ffff:{address}"),
            format!("::{address}"),
            format!("64:ff9b::{high:x}:{low:x}"),
            format!("64:ff9b:1::{high:x}:{low:x}"),
            format!("2002:{high:x}:{low:x}::1"),
        ]);
    }
    for address in &metadata {
        let ip: IpAddr = address.parse().expect("an address");
        for ranges in [
            &["0.0.0.0/0", "::/0"][..],
            &["fc00::/7", "10.0.0.0/8", "::/0", "0.0.0.0/0"],
        ] {
            let destination = opened_for(ranges);
            assert!(!destination.allows(ip), "{address} under {ranges:?}");
            let resolver = TableResolver::default();
            resolver.then(BOOK, &[address]);
            let main = ScriptedConnector::default();
            let private = Arc::new(ScriptedConnector::default());
            private.answer(address, ok());
            assert_eq!(
                send_to_book(
                    &reading(PROVIDER, Some(program(1, 2))),
                    &resolver,
                    &main,
                    Some((destination, private.clone())),
                ),
                Outcome::Refused(Refusal::AddressNotAllowed),
                "{address} under {ranges:?}"
            );
            assert!(private.dials().is_empty(), "{address}");
        }
    }
    // Their neighbours, in the unique local range and the public one, are still reached.
    let everything = opened_for(&["0.0.0.0/0", "::/0"]);
    for control in [
        "fd20:ce::253",
        "fd00:c1::a9fe:a9fd",
        "fd00:a9fe:a9fe::2",
        "fd00:42::43",
        "168.63.129.17",
    ] {
        assert!(
            everything.allows(control.parse().expect("an address")),
            "{control}"
        );
    }
}

// Rule 5 -------------------------------------------------------------------------------------------------------------

/// The peer is verified for the configured full name, over real TLS: a server certified only for the name a CNAME
/// leads to (a balancer's) is refused before it reads a byte of the request, and one certified for the configured
/// name completes, sent `Host` as that name.
// verifies: REQ-MDL-7, THR-79
#[test]
fn tls_is_verified_for_the_configured_name_not_the_name_it_resolves_through() {
    let pki = tls::Pki::new();
    let balancer = tls::TlsServer::serve(pki.server_for("lb-7.balancers.example"));
    let genuine = tls::TlsServer::serve(pki.server_for(BOOK));
    let dialer = tls::MappedDialer::default()
        .with(INSIDE, &balancer)
        .with("10.20.0.6", &genuine);
    let opened = OpenedDestination::over_roots(
        opened_for(&["10.20.0.0/24"]),
        &pki.roots_pem(),
        dialer.clone(),
    )
    .expect("opened over its roots");
    let main = ScriptedConnector::default();
    let flight = reading(PROVIDER, Some(program(1, 2)));

    let resolver = TableResolver::default();
    resolver.then(BOOK, &[INSIDE]).then(BOOK, &["10.20.0.6"]);
    let egress = Egress::new(&resolver, &main).with_private(opened);
    let mut log = Vec::new();
    let outcome = egress.send(
        &flight.call(),
        endpoint(BOOK, 443),
        get("/v1/rows"),
        &mut log,
    );
    assert_eq!(outcome, Outcome::Refused(Refusal::NotVerified));
    assert_eq!(balancer.bytes_received(), 0);

    let outcome = egress.send(
        &flight.call(),
        endpoint(BOOK, 443),
        get("/v1/rows"),
        &mut log,
    );
    assert!(
        matches!(outcome, Outcome::Completed(ref r) if r.status == 200),
        "{outcome:?}"
    );
    let requests = genuine.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].starts_with(&format!("GET /v1/rows HTTP/1.1\r\nHost: {BOOK}\r\n")),
        "{}",
        requests[0]
    );
    assert!(main.dials().is_empty());
}

/// No redirect is followed from it, wherever it leads, even back to itself: the request was sent, so the call is
/// refused after delivery, and nothing more is dialled. Each redirect status is tried.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_redirect_from_it_is_refused_and_not_followed() {
    for status in [301, 302, 303, 307, 308] {
        for location in [
            format!("https://{BOOK}/elsewhere"),
            "/elsewhere".to_owned(),
            "https://api.acme.example/p".to_owned(),
        ] {
            let resolver = TableResolver::default();
            resolver
                .then(BOOK, &[INSIDE])
                .then("api.acme.example", &[API]);
            let main = ScriptedConnector::default();
            main.answer(API, ok());
            let private = Arc::new(ScriptedConnector::default());
            private.answer(INSIDE, redirect(status, &location));
            let outcome = send_to_book(
                &reading(PROVIDER, Some(program(1, 2))),
                &resolver,
                &main,
                Some((opened_for(&["10.20.0.0/24"]), private.clone())),
            );
            assert_eq!(
                outcome,
                Outcome::RefusedAfterDelivery(Refusal::RedirectToUndeclaredDestination),
                "{status} {location}"
            );
            assert_eq!(private.dials().len(), 1, "{status} {location}");
            assert!(main.dials().is_empty(), "{status} {location}");
            assert_eq!(
                resolver.asked(),
                vec![BOOK.to_owned()],
                "{status} {location}"
            );
        }
    }
}

/// It is reached only as a call's first hop: a declared public destination that redirects to it, under an
/// operation that lists both, is refused, and the private name is neither resolved nor dialled.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_redirect_to_it_from_another_destination_is_refused() {
    let resolver = TableResolver::default();
    resolver
        .then("api.acme.example", &[API])
        .then(BOOK, &[INSIDE]);
    let main = ScriptedConnector::default();
    main.answer(API, redirect(307, &format!("https://{BOOK}/v1/rows")));
    let private = Arc::new(ScriptedConnector::default());
    private.answer(INSIDE, ok());
    let egress = Egress::new(&resolver, &main).with_private(OpenedDestination::with_connector(
        opened_for(&["10.20.0.0/24"]),
        private.clone(),
    ));
    let flight = reading(PROVIDER, Some(program(1, 2)));
    let mut log = Vec::new();
    let outcome = egress.send(
        &flight.call(),
        endpoint("api.acme.example", 443),
        get("/start"),
        &mut log,
    );
    assert_eq!(
        outcome,
        Outcome::RefusedAfterDelivery(Refusal::RedirectToUndeclaredDestination)
    );
    assert!(private.dials().is_empty());
    assert_eq!(resolver.asked(), vec!["api.acme.example".to_owned()]);
    validate_record(&log[0]).expect("a valid record");
}

/// The name is resolved once per connection, and the connector is handed the address checked: a second call whose
/// resolution moved outside the range is refused, and the moved address receives nothing.
// verifies: REQ-MDL-7, THR-79
#[test]
fn the_name_is_resolved_once_per_connection() {
    let resolver = TableResolver::default();
    resolver.then(BOOK, &[INSIDE]).then(BOOK, &["10.66.0.1"]);
    let main = ScriptedConnector::default();
    let private = Arc::new(ScriptedConnector::default());
    private.answer(INSIDE, ok()).answer("10.66.0.1", ok());
    let egress = Egress::new(&resolver, &main).with_private(OpenedDestination::with_connector(
        opened_for(&["10.20.0.0/24"]),
        private.clone(),
    ));
    let flight = reading(PROVIDER, Some(program(1, 2)));
    let mut log = Vec::new();
    let first = egress.send(&flight.call(), endpoint(BOOK, 443), get("/"), &mut log);
    assert!(matches!(first, Outcome::Completed(_)), "{first:?}");
    assert_eq!(resolver.asked().len(), 1, "once for the one connection");
    assert_eq!(
        private.dials()[0].to.ip(),
        INSIDE.parse::<IpAddr>().unwrap()
    );

    let second = egress.send(&flight.call(), endpoint(BOOK, 443), get("/"), &mut log);
    assert_eq!(second, Outcome::Refused(Refusal::AddressNotAllowed));
    assert_eq!(
        resolver.asked().len(),
        2,
        "once more for the next connection"
    );
    assert_eq!(
        private.dials().len(),
        1,
        "the moved address received nothing"
    );
}

// Rule 6 -------------------------------------------------------------------------------------------------------------

/// Its own roots verify it and nothing else, each way, over real TLS: the private destination's peer certified by
/// the deployment's authority is refused, and a public destination's peer certified by the private destination's
/// authority is refused. Each control, certified by the authority its connector trusts, completes.
// verifies: REQ-MDL-7, THR-79
#[test]
fn its_own_roots_verify_it_and_no_other_destination_each_way() {
    let deployment = tls::Pki::new();
    let own = tls::Pki::new();
    let book_by_deployment = tls::TlsServer::serve(deployment.server_for(BOOK));
    let book_by_own = tls::TlsServer::serve(own.server_for(BOOK));
    let api_by_own = tls::TlsServer::serve(own.server_for("api.acme.example"));
    let api_by_deployment = tls::TlsServer::serve(deployment.server_for("api.acme.example"));
    let dialer = tls::MappedDialer::default()
        .with(INSIDE, &book_by_deployment)
        .with("10.20.0.6", &book_by_own)
        .with(API, &api_by_own)
        .with("93.184.216.35", &api_by_deployment);
    let main = TlsConnector::with_dialer(&deployment.roots_pem(), dialer.clone())
        .expect("the deployment's connector")
        .with_timeout(Duration::from_secs(5));
    let opened = OpenedDestination::over_roots(
        opened_for(&["10.20.0.0/24"]),
        &own.roots_pem(),
        dialer.clone(),
    )
    .expect("opened over its own roots");
    let resolver = TableResolver::default();
    resolver
        .then(BOOK, &[INSIDE])
        .then(BOOK, &["10.20.0.6"])
        .then("api.acme.example", &[API])
        .then("api.acme.example", &["93.184.216.35"]);
    let egress = Egress::new(&resolver, &main).with_private(opened);
    let flight = reading(PROVIDER, Some(program(1, 2)));
    let mut log = Vec::new();

    // Its peer, certified by the deployment's authority: refused.
    let outcome = egress.send(&flight.call(), endpoint(BOOK, 443), get("/"), &mut log);
    assert_eq!(outcome, Outcome::Refused(Refusal::NotVerified));
    assert_eq!(book_by_deployment.bytes_received(), 0);
    // Its peer, certified by its own: completes.
    let outcome = egress.send(&flight.call(), endpoint(BOOK, 443), get("/"), &mut log);
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");

    // Another destination's peer, certified by the private destination's authority: refused.
    let outcome = egress.send(
        &flight.call(),
        endpoint("api.acme.example", 443),
        get("/"),
        &mut log,
    );
    assert_eq!(outcome, Outcome::Refused(Refusal::NotVerified));
    assert_eq!(api_by_own.bytes_received(), 0);
    // Another destination's peer, certified by the deployment's: completes.
    let outcome = egress.send(
        &flight.call(),
        endpoint("api.acme.example", 443),
        get("/"),
        &mut log,
    );
    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
}

/// Missing, empty or unusable roots leave it closed: no destination is made to open over them, and with none opened
/// the private address is refused, with nothing to fall back to.
// verifies: REQ-MDL-7, THR-79
#[test]
fn empty_or_unusable_roots_leave_it_closed_with_no_fallback() {
    for roots in [
        &b""[..],
        b"\n\n",
        b"# a comment and nothing else\n",
        b"-----BEGIN CERTIFICATE-----\nnot base64\n-----END CERTIFICATE-----\n",
    ] {
        let opened = OpenedDestination::over_roots(
            opened_for(&["10.20.0.0/24"]),
            roots,
            tls::MappedDialer::default(),
        );
        assert!(opened.is_err(), "{:?}", String::from_utf8_lossy(roots));
    }
    let resolver = TableResolver::default();
    resolver.then(BOOK, &[INSIDE]);
    let main = ScriptedConnector::default();
    main.answer(INSIDE, ok());
    assert_eq!(
        send_to_book(
            &reading(PROVIDER, Some(program(1, 2))),
            &resolver,
            &main,
            None
        ),
        Outcome::Refused(Refusal::AddressNotAllowed)
    );
    assert!(main.dials().is_empty());
}

/// The SHA-256 fingerprints of the four public roots the fixture holds, in order: as their publisher lists them.
const FIXTURE_ROOTS: [&str; 4] = [
    "8ecde6884f3d87b1125ba31ac3fcb13d7016de7f57cc904fe1cb97c6ae98196e",
    "1ba5b2aa8c65401a82960118f80bec4f62304d83cec4713a19c39c011ea46db4",
    "18ce6cfe7bf14e60b2e347b8dfe868cb31d02ebb3ada271569f50343b46db3a4",
    "e35d28419ed02025cfa69038cd623962458da5c695fbdea3c22b0bfb25897092",
];

/// The roots fixture holds exactly the four public roots, by fingerprint, and nothing else; a destination opens over
/// it, and a peer certified by any other authority, a generated one here, is refused.
// verifies: REQ-MDL-7, THR-79
#[test]
fn the_roots_fixture_holds_the_four_public_roots_and_verifies_no_other_authority() {
    let pem = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/egress/amazon-root-ca-1-to-4.pem"
    ))
    .expect("the fixture");
    let fingerprints: Vec<String> = CertificateDer::pem_slice_iter(&pem)
        .map(|c| {
            let der = c.expect("a certificate");
            Sha256::digest(der.as_ref())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        })
        .collect();
    assert_eq!(fingerprints, FIXTURE_ROOTS);

    let pki = tls::Pki::new();
    let other = tls::TlsServer::serve(pki.server_for(BOOK));
    let dialer = tls::MappedDialer::default().with(INSIDE, &other);
    let opened = OpenedDestination::over_roots(opened_for(&["10.20.0.0/24"]), &pem, dialer)
        .expect("opened over the fixture");
    let resolver = TableResolver::default();
    resolver.then(BOOK, &[INSIDE]);
    let main = ScriptedConnector::default();
    let egress = Egress::new(&resolver, &main).with_private(opened);
    let mut log = Vec::new();
    let outcome = egress.send(
        &reading(PROVIDER, Some(program(1, 2))).call(),
        endpoint(BOOK, 443),
        get("/"),
        &mut log,
    );
    assert_eq!(outcome, Outcome::Refused(Refusal::NotVerified));
    assert_eq!(other.bytes_received(), 0);
}

// Rule 7 -------------------------------------------------------------------------------------------------------------

/// An egress layer has no private destination unless one is opened: the named release's call to a private address
/// is refused as every special-purpose address is.
// verifies: REQ-MDL-7, THR-79
#[test]
fn an_egress_layer_has_no_private_destination_by_default() {
    let resolver = TableResolver::default();
    resolver.then(BOOK, &[INSIDE]);
    let main = ScriptedConnector::default();
    main.answer(INSIDE, ok());
    assert!(Egress::new(&resolver, &main).private().is_none());
    assert_eq!(
        send_to_book(
            &reading(PROVIDER, Some(program(1, 2))),
            &resolver,
            &main,
            None
        ),
        Outcome::Refused(Refusal::AddressNotAllowed)
    );
    assert!(main.dials().is_empty());
}
