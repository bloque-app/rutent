//! A loopback destination (`THR-79` stays whole): a service on the host's own loopback address that the OPERATOR
//! names in the host settings (a name, one port and the SHA-256 of the certificate it presents), and that a module's
//! declaration may reach only BY THAT NAME, never as an address. The egress layer dials that one port, under TLS,
//! and trusts nothing but the pinned certificate. Everything else stays `https` or `wss` to a public address.

#[path = "egress_support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;

use rutent_contracts::module_interface::{Declaration, Scheme, validate_declaration};
use rutent_prov::egress::{
    ConnectError, Connector, Dial, Egress, Endpoint, Loopbacks, Outcome, Refusal, Request, Response,
};
use serde_json::json;
use support::*;

/// The certificate hash a server on `address` presents, and the hash the operator pinned in these tests.
const PINNED: [u8; 32] = [7; 32];
const OTHER: [u8; 32] = [9; 32];
/// The port the operator named for `ledger`.
const LEDGER_PORT: u16 = 18545;

/// A connector over servers it knows by address, each presenting a certificate hash. Like a TLS client with a pin
/// it sends nothing unless the dial carries a pin and the server's certificate is that one.
#[derive(Default)]
struct Pinning {
    servers: HashMap<SocketAddr, [u8; 32]>,
    dials: Mutex<Vec<(SocketAddr, Option<[u8; 32]>)>>,
    served: Mutex<Vec<SocketAddr>>,
}

impl Pinning {
    fn with(mut self, address: &str, presents: [u8; 32]) -> Self {
        self.servers.insert(address.parse().unwrap(), presents);
        self
    }
    fn dials(&self) -> Vec<(SocketAddr, Option<[u8; 32]>)> {
        self.dials.lock().unwrap().clone()
    }
    fn served(&self) -> Vec<SocketAddr> {
        self.served.lock().unwrap().clone()
    }
}

impl Connector for Pinning {
    fn exchange(&self, dial: &Dial<'_>, _: &Request) -> Result<Response, ConnectError> {
        self.dials.lock().unwrap().push((dial.to, dial.pin));
        let Some(presented) = self.servers.get(&dial.to) else {
            return Err(ConnectError::Unreachable);
        };
        // A loopback server is trusted by its pin alone: no pin, or another certificate, is not verified.
        if dial.pin != Some(*presented) {
            return Err(ConnectError::NotVerified);
        }
        self.served.lock().unwrap().push(dial.to);
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: b"{}".to_vec(),
        })
    }
}

/// `acme` with a fourth destination, `ledger`, that reaches the loopback destination `named` (the declaration's
/// own spelling of it), on `host` and `port`; operation `payout` may use it.
fn with_ledger(addresses: serde_json::Value, host: &str, port: u16) -> Declaration {
    let mut value = serde_json::to_value(declaration()).unwrap();
    let outside = &mut value["outside"];
    outside["destinations"].as_array_mut().unwrap().push(json!({
        "name": "ledger", "scheme": "https", "host": host, "port": port,
        "response_cap_bytes": 1048576, "addresses": addresses,
    }));
    outside["operations"][0]["destinations"]
        .as_array_mut()
        .unwrap()
        .push(json!("ledger"));
    serde_json::from_value(value).expect("a declaration")
}

fn flight(declaration: Declaration) -> Flight {
    Flight {
        declaration,
        ..Flight::payout("tx-1")
    }
}

fn ledger(host: &str, port: u16) -> Endpoint {
    Endpoint {
        scheme: Scheme::Https,
        host: host.to_owned(),
        port,
    }
}

fn operator() -> Loopbacks {
    Loopbacks::default().with("ledger", LEDGER_PORT, PINNED)
}

// verifies: THR-79, REQ-MDL-7
#[test]
fn the_named_loopback_destination_is_served_at_the_operators_port_and_under_its_pin() {
    // The declaration says 443; the port that is dialled is the operator's, and the name is not resolved.
    let declaration = with_ledger(json!({ "loopback": "ledger" }), "ledger.acme.example", 443);
    validate_declaration(&declaration).expect("a declaration that names a loopback destination");
    let resolver = TableResolver::default();
    let connector = Pinning::default().with(&format!("127.0.0.1:{LEDGER_PORT}"), PINNED);
    let egress = Egress::new(&resolver, &connector).with_loopbacks(operator());
    let flight = flight(declaration);
    let mut log = Vec::new();

    let outcome = egress.send(
        &flight.call(),
        ledger("ledger.acme.example", 443),
        post("/rpc"),
        &mut log,
    );

    assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
    assert_eq!(
        connector.dials(),
        [(
            format!("127.0.0.1:{LEDGER_PORT}").parse().unwrap(),
            Some(PINNED)
        )]
    );
    assert!(
        resolver.asked().is_empty(),
        "a loopback name is never resolved"
    );
}

// verifies: THR-79, REQ-MDL-7
#[test]
fn a_loopback_destination_the_operator_did_not_name_is_refused_and_nothing_is_dialled() {
    let declaration = with_ledger(json!({ "loopback": "ledger" }), "ledger.acme.example", 443);
    let resolver = TableResolver::default();
    let connector = Pinning::default().with(&format!("127.0.0.1:{LEDGER_PORT}"), PINNED);
    // The operator named `vault` only, and a port other than the one the declaration could ask for.
    let egress = Egress::new(&resolver, &connector).with_loopbacks(Loopbacks::default().with(
        "vault",
        LEDGER_PORT,
        PINNED,
    ));
    let flight = flight(declaration);
    let mut log = Vec::new();

    let outcome = egress.send(
        &flight.call(),
        ledger("ledger.acme.example", 443),
        post("/rpc"),
        &mut log,
    );

    assert_eq!(outcome, Outcome::Refused(Refusal::AddressNotAllowed));
    assert!(connector.dials().is_empty(), "nothing is dialled for it");
    assert!(connector.served().is_empty());
}

// verifies: THR-79, REQ-MDL-7
#[test]
fn a_loopback_peer_that_presents_another_certificate_is_not_verified_and_gets_nothing() {
    let declaration = with_ledger(json!({ "loopback": "ledger" }), "ledger.acme.example", 443);
    let resolver = TableResolver::default();
    let connector = Pinning::default().with(&format!("127.0.0.1:{LEDGER_PORT}"), OTHER);
    let egress = Egress::new(&resolver, &connector).with_loopbacks(operator());
    let flight = flight(declaration);
    let mut log = Vec::new();

    let outcome = egress.send(
        &flight.call(),
        ledger("ledger.acme.example", 443),
        post("/rpc"),
        &mut log,
    );

    assert_eq!(outcome, Outcome::Refused(Refusal::NotVerified));
    assert!(
        connector.served().is_empty(),
        "the other certificate was sent nothing"
    );
}

// verifies: THR-79
#[test]
fn a_module_that_names_the_loopback_address_itself_is_refused_even_when_the_operator_named_that_port()
 {
    // As an address block: the contract refuses it. As a host name: the address it resolves to is loopback, which
    // `public` never allows, whatever the operator's table holds.
    let block = with_ledger(json!(["127.0.0.0/8"]), "ledger.acme.example", LEDGER_PORT);
    assert!(
        validate_declaration(&block).is_err(),
        "a block over loopback is refused at admission"
    );

    let literal = with_ledger(json!("public"), "127.0.0.1", LEDGER_PORT);
    let resolver = TableResolver::default();
    resolver.then("127.0.0.1", &["127.0.0.1"]);
    let connector = Pinning::default().with(&format!("127.0.0.1:{LEDGER_PORT}"), PINNED);
    let egress = Egress::new(&resolver, &connector).with_loopbacks(operator());
    let flight = flight(literal);
    let mut log = Vec::new();

    let outcome = egress.send(
        &flight.call(),
        ledger("127.0.0.1", LEDGER_PORT),
        post("/rpc"),
        &mut log,
    );

    assert_eq!(outcome, Outcome::Refused(Refusal::AddressNotAllowed));
    assert!(connector.dials().is_empty());
}

// verifies: THR-79
#[test]
fn a_loopback_reference_that_is_an_address_is_refused_at_admission() {
    for spelled in ["127.0.0.1", "::1", "127.0.0.1:18545", "localhost"] {
        let declaration = with_ledger(json!({ "loopback": spelled }), "ledger.acme.example", 443);
        assert!(
            validate_declaration(&declaration).is_err(),
            "{spelled} is an address, not an operator's name"
        );
    }
}
