//! Order intake on the transport (`T-030-15`): the core host as shipped, its transport on loopback, each caller's
//! certificate naming its login, each call's body the `intake` contract's.
//!
//! No provider joins the deployment here, so every test here stops short of a quote. The two named tests that need one
//! run at Core's intake level, in `core-orch`'s `tests/intake.rs`, and against the deployment in `T-030-02`; an order
//! quoted and accepted on the core host, on a provider's admitted release, is `tests/joined.rs`'s (`T-030-16`, 11a).

mod support;

use rutent_contracts::core_internal::calls::Sessions as _;
use rutent_contracts::core_internal::{
    Actor, ActorKind, Entry, Role, SessionOutcome, SessionRequest, What,
};
use rutent_contracts::router_api::Id;
use rutent_core_host::{CoreHost, Settings};
use rutent_core_orch::snapshot::{Clock as _, Reading, SystemClock};
use serde_json::{Value, json};
use support::{Caller, Deployment, Under, entries_of, https, serve_calls};

fn id(text: &str) -> Id {
    Id::new(text).expect("an identifier")
}

/// A deployment whose register lists two customers' logins, a person and an agent of one party and a person of
/// another, and the accounts their sessions and orders name.
fn deployment(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    let registers = &mut deployment.settings["registers"];
    let actors = registers["actors"].as_array_mut().expect("the actors");
    actors.extend([
        json!({ "acts": "customer-login", "party": "customer-party", "kind": "person", "roles": ["customer"] }),
        json!({ "acts": "customer-agent", "party": "customer-party", "kind": "agent", "roles": ["customer"] }),
        json!({ "acts": "other-login", "party": "other-party", "kind": "person", "roles": ["customer"] }),
    ]);
    // The agent's party lets it read its orders' status.
    registers["scopes"] = json!([
        { "party": "customer-party", "agent": "customer-agent", "scope": "check_read" },
    ]);
    registers["accounts"] = json!({
        "acct-1": "customer-party",
        "acct-2": "other-party",
        "dest-acct": "beneficiary-party",
    });
    deployment
}

/// The customer's person, its agent, and the other party's person, as the register lists them.
fn customer(acts: &str) -> Actor {
    let (party, kind) = match acts {
        "customer-login" => ("customer-party", ActorKind::Person),
        "customer-agent" => ("customer-party", ActorKind::Agent),
        _ => ("other-party", ActorKind::Person),
    };
    Actor {
        party: id(party),
        acts: id(acts),
        role: Role::Customer,
        kind,
    }
}

/// Opens, through policy, `actor`'s session `session` on `account`, for ten minutes (policy bounds a session to fifteen).
fn open_session(host: &mut CoreHost, actor: &Actor, account: &str, session: &str) {
    let now = SystemClock.now();
    let until = Reading {
        seconds: now.seconds + 600,
        ..now
    };
    let answer = host
        .policy()
        .open_session(&SessionRequest {
            request: id(session),
            account: id(account),
            holder: actor.party.clone(),
            requester: actor.clone(),
            until: until.timestamp().expect("a time"),
            at: now.timestamp().expect("a time"),
        })
        .expect("policy answered");
    assert!(
        matches!(answer.outcome, SessionOutcome::Opened { .. }),
        "{answer:?}"
    );
}

/// An open request under `key`, by `party`'s requester, in `session`: 1 000 USDC units from `polygon`'s outer node to
/// the destination's account there.
fn open(key: &str, party: &str, session: &str) -> Value {
    let endpoint =
        json!({ "node": { "network": "polygon" }, "asset": { "id": "USDC", "decimals": 6 } });
    json!({
        "key": key,
        "parties": { "requester": party, "beneficiary": "beneficiary-party", "payer": party },
        "origin_reserve": "polygon-wallet-reserve",
        "session": session,
        "destination": {
            "reserve": "polygon-wallet-reserve",
            "node": { "network": "polygon" },
            "account": "dest-acct",
        },
        "route": {
            "from": endpoint,
            "to": endpoint,
            "amount": "1000",
            "objective": { "kind": "lowest_total_cost" },
        },
    })
}

/// The order an answer tells, where it tells one.
fn order_of(answer: &Option<(u16, Value)>) -> Option<String> {
    let (status, body) = answer.as_ref()?;
    (*status == 200 && body["told"] == "exists")
        .then(|| body["order"].as_str().map(str::to_owned))?
}

/// The orders the log holds opened, by the caller each was opened by.
fn opened(host: &CoreHost) -> Vec<(String, String)> {
    host.log()
        .entries()
        .iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                What::OrderOpened { order, caller, .. } => {
                    Some((order.as_str().to_owned(), caller.acts.as_str().to_owned()))
                }
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// The entries the log holds but the read checks, which a caller's every status read appends (`REQ-AUZ-7`).
fn recorded(host: &CoreHost) -> usize {
    host.log().entries().len() - entries_of(host, "check_read")
}

/// A started host, the customer's session open, the settings, and the callers' certificates and the root.
struct Started {
    host: CoreHost,
    settings: Settings,
    root: Vec<u8>,
    person: Caller,
}

fn started(deployment: &Deployment) -> Started {
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    open_session(
        &mut host,
        &customer("customer-login"),
        "acct-1",
        "session-1",
    );
    Started {
        host,
        settings,
        root: deployment.root(),
        person: deployment.caller("customer-login", Under::Accepted),
    }
}

/// Sends `body` to `call` and drops the connection without reading the answer, as a caller whose answer is lost does.
fn lost(at: std::net::SocketAddr, root: &[u8], caller: &Caller, call: &str, body: &Value) {
    use std::io::Write as _;
    // The transport's client reads the answer; this caller doesn't: it writes the request on a connection of its own
    // and closes it.
    let mut roots = rustls::RootCertStore::empty();
    for anchor in rustls::pki_types::pem::PemObject::pem_slice_iter(root) {
        roots.add(anchor.expect("PEM")).expect("the root");
    }
    let chain: Vec<rustls::pki_types::CertificateDer<'static>> =
        rustls::pki_types::pem::PemObject::pem_file_iter(&caller.chain)
            .expect("the chain")
            .collect::<Result<_, _>>()
            .expect("PEM");
    let key: rustls::pki_types::PrivateKeyDer<'static> =
        rustls::pki_types::pem::PemObject::from_pem_file(&caller.key).expect("the key");
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("TLS versions")
    .with_root_certificates(roots)
    .with_client_auth_cert(chain, key)
    .expect("a certificate and its key");
    let conn = rustls::ClientConnection::new(
        std::sync::Arc::new(config),
        rustls::pki_types::ServerName::try_from(support::HOST_NAME).expect("a name"),
    )
    .expect("a connection");
    let tcp = std::net::TcpStream::connect(at).expect("the transport listens");
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    let body = serde_json::to_vec(body).expect("JSON");
    stream
        .write_all(&rutent_core_host::transport::http::request(call, &body))
        .expect("sent");
    stream.flush().expect("sent");
    // Long enough for the transport to read it whole before the connection closes.
    std::thread::sleep(std::time::Duration::from_millis(300));
}

/// The open's answer is lost, and the caller, timed out, sends the same body again under the same key: it is told the
/// first order, and no second opens.
// verifies: REQ-ORD-19, AC-23, THR-105
#[test]
fn retry_after_a_timeout_gets_back_the_first_order_not_a_second() {
    let deployment = deployment("intake-timeout");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let answers = serve_calls(&mut host, &settings, move |at| {
        let body = open("client-order-1", "customer-party", "session-1");
        lost(at, &root, &person, "open", &body);
        let again = https(at, &root, &person, "open", &body);
        let told = https(
            at,
            &root,
            &person,
            "told",
            &json!({ "key": "client-order-1" }),
        );
        (again, told)
    });
    let (again, told) = answers;
    let opened = opened(&host);
    assert_eq!(opened.len(), 1, "one order: {opened:?}");
    assert_eq!(
        order_of(&again).as_deref(),
        Some(opened[0].0.as_str()),
        "{again:?}"
    );
    assert_eq!(
        order_of(&told).as_deref(),
        Some(opened[0].0.as_str()),
        "{told:?}"
    );
    assert_eq!(
        again.expect("answered").1["status"]["status"],
        "outcome_to_come"
    );
}

/// The open's answer is lost and the core host restarts before the caller sends the same body again: the restarted
/// host, which reopened Core from its log, tells it the first order, and opens no second.
// verifies: REQ-ORD-19, AC-23, NFR-6
#[test]
fn retry_after_the_core_host_restarts_gets_back_the_first_order() {
    let deployment = deployment("intake-restart");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let body = open("client-order-1", "customer-party", "session-1");
    {
        let (root, person, body) = (root.clone(), person.clone(), body.clone());
        serve_calls(&mut host, &settings, move |at| {
            lost(at, &root, &person, "open", &body)
        });
    }
    let first = opened(&host);
    assert_eq!(first.len(), 1);
    drop(host);

    let mut host = CoreHost::start(&settings).expect("the host starts again");
    let again = serve_calls(&mut host, &settings, move |at| {
        https(at, &root, &person, "open", &body)
    });
    assert_eq!(
        order_of(&again).as_deref(),
        Some(first[0].0.as_str()),
        "{again:?}"
    );
    assert_eq!(opened(&host), first, "no second order");
}

/// Another body under a used key is `conflicting`, naming the order the key opened, and records nothing.
// verifies: REQ-ORD-19
#[test]
fn different_body_under_a_used_key_is_refused_with_nothing_recorded() {
    let deployment = deployment("intake-conflict");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let (first, before, other) = serve_calls(&mut host, &settings, move |at| {
        let first = https(
            at,
            &root,
            &person,
            "open",
            &open("client-order-1", "customer-party", "session-1"),
        );
        let mut other = open("client-order-1", "customer-party", "session-1");
        other["route"]["amount"] = json!("2000");
        let before = https(
            at,
            &root,
            &person,
            "told",
            &json!({ "key": "client-order-1" }),
        );
        let refused = https(at, &root, &person, "open", &other);
        (first, before, refused)
    });
    let order = order_of(&first).expect("an order");
    assert_eq!(order_of(&before).as_deref(), Some(order.as_str()));
    let (status, body) = other.expect("answered");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body, json!({ "not_told": "conflicting", "order": order }));
    assert_eq!(opened(&host).len(), 1);
    assert_eq!(
        entries_of(&host, "order_refusal"),
        0,
        "nothing recorded for it"
    );
}

/// A request repeated after a reopen with the same fields but its needs is another request: the operator's kept
/// statement holds the order's needs, so the restarted host refuses it as `conflicting`, recording nothing.
// verifies: REQ-ORD-19, NFR-6
#[test]
fn body_differing_only_in_its_needs_is_refused_after_a_reopen() {
    let deployment = deployment("intake-needs");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let mut with_needs = open("client-order-1", "customer-party", "session-1");
    with_needs["needs"] = json!([{
        "tuple": {
            "provider": "polygon-wallet-reserve",
            "from": { "node": { "network": "polygon" }, "asset": { "id": "USDC", "decimals": 6 } },
            "to": { "node": "polygon", "asset": { "id": "USDC", "decimals": 6 } },
        },
        "person": "person-1",
        "verifier": "id-check",
        "subject": "subject-1",
        "class": "kyc.natural_person",
    }]);
    let first = {
        let (root, person, body) = (root.clone(), person.clone(), with_needs.clone());
        serve_calls(&mut host, &settings, move |at| {
            https(at, &root, &person, "open", &body)
        })
    };
    let order = order_of(&first).expect("an order");
    drop(host);

    let mut host = CoreHost::start(&settings).expect("the host starts again");
    let before = recorded(&host);
    let answers = serve_calls(&mut host, &settings, move |at| {
        let mut bare = with_needs.clone();
        bare.as_object_mut().expect("an object").remove("needs");
        let refused = https(at, &root, &person, "open", &bare);
        let repeated = https(at, &root, &person, "open", &with_needs);
        (refused, repeated)
    });
    let (refused, repeated) = answers;
    assert_eq!(
        refused.expect("answered").1,
        json!({ "not_told": "conflicting", "order": order })
    );
    assert_eq!(
        order_of(&repeated).as_deref(),
        Some(order.as_str()),
        "the same body is the first order"
    );
    assert_eq!(recorded(&host), before, "nothing recorded");
}

/// The key is held under the party the caller acts for: another party's caller sending the same key opens its own
/// order and is never told the first; the first party's agent repeating its person's request gets the first order.
// verifies: REQ-ORD-19, REQ-OPS-5
#[test]
fn same_key_from_another_caller_opens_its_own_order() {
    let deployment = deployment("intake-scoped");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    open_session(&mut host, &customer("other-login"), "acct-2", "session-2");
    let agent = deployment.caller("customer-agent", Under::Accepted);
    let other = deployment.caller("other-login", Under::Accepted);
    let answers = serve_calls(&mut host, &settings, move |at| {
        let mine = https(
            at,
            &root,
            &person,
            "open",
            &open("client-order-1", "customer-party", "session-1"),
        );
        let my_agents = https(
            at,
            &root,
            &agent,
            "open",
            &open("client-order-1", "customer-party", "session-1"),
        );
        let theirs = https(
            at,
            &root,
            &other,
            "open",
            &open("client-order-1", "other-party", "session-2"),
        );
        let told_them = https(
            at,
            &root,
            &other,
            "told",
            &json!({ "key": "client-order-1" }),
        );
        (mine, my_agents, theirs, told_them)
    });
    let (mine, my_agents, theirs, told_them) = answers;
    let (mine, theirs) = (
        order_of(&mine).expect("an order"),
        order_of(&theirs).expect("its own"),
    );
    assert_ne!(mine, theirs, "its own order");
    assert_eq!(
        order_of(&my_agents).as_deref(),
        Some(mine.as_str()),
        "a party's actors share its keys"
    );
    assert_eq!(
        order_of(&told_them).as_deref(),
        Some(theirs.as_str()),
        "never told the first"
    );
    assert_eq!(opened(&host).len(), 2);
}

/// An open with no key is malformed: refused before Core takes it, with nothing recorded, and Core draws no key.
// verifies: REQ-ORD-19
#[test]
fn open_without_a_key_is_refused_with_nothing_recorded() {
    let deployment = deployment("intake-no-key");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let before = recorded(&host);
    let answer = serve_calls(&mut host, &settings, move |at| {
        let mut body = open("client-order-1", "customer-party", "session-1");
        body.as_object_mut().expect("an object").remove("key");
        https(at, &root, &person, "open", &body)
    });
    assert_eq!(answer.map(|(s, _)| s), Some(400));
    assert_eq!(recorded(&host), before, "nothing recorded");
    assert!(opened(&host).is_empty());
}

/// An open whose key is outside provider-role's identifier grammar, too long or of characters it doesn't take, is
/// malformed: refused with nothing recorded.
// verifies: REQ-ORD-19
#[test]
fn open_with_a_key_outside_the_identifier_grammar_is_refused_with_nothing_recorded() {
    let deployment = deployment("intake-bad-key");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let before = recorded(&host);
    let answers = serve_calls(&mut host, &settings, move |at| {
        ["k".repeat(129), "has a space".to_owned(), String::new()]
            .into_iter()
            .map(|key| {
                let mut body = open("x", "customer-party", "session-1");
                body["key"] = json!(key);
                https(at, &root, &person, "open", &body).map(|(s, _)| s)
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(answers, vec![Some(400); 3]);
    assert_eq!(recorded(&host), before, "nothing recorded");
    assert!(opened(&host).is_empty());
}

/// The caller is the certificate's: a body naming a caller is malformed, and an order opened is recorded as opened by
/// the certificate's login; a body naming another party as its requester opens no order for that party.
// verifies: REQ-OPS-5, REQ-AUZ-1
#[test]
fn intakes_calls_over_the_transport_take_the_caller_from_its_certificate_never_the_body() {
    let deployment = deployment("intake-caller");
    let Started {
        mut host,
        settings,
        root,
        person,
    } = started(&deployment);
    let answers = serve_calls(&mut host, &settings, move |at| {
        let mut naming = open("client-order-1", "customer-party", "session-1");
        naming["caller"] = json!({
            "party": "other-party", "acts": "other-login", "role": "customer", "kind": "person",
        });
        let named = https(at, &root, &person, "open", &naming);
        let theirs = https(
            at,
            &root,
            &person,
            "open",
            &open("client-order-2", "other-party", "session-1"),
        );
        let mine = https(
            at,
            &root,
            &person,
            "open",
            &open("client-order-3", "customer-party", "session-1"),
        );
        (named, theirs, mine)
    });
    let (named, theirs, mine) = answers;
    assert_eq!(named.map(|(s, _)| s), Some(400), "a body names no caller");
    assert_eq!(
        order_of(&theirs),
        None,
        "no order for a party the caller doesn't act for: {theirs:?}"
    );
    let mine = order_of(&mine).expect("an order");
    assert_eq!(
        opened(&host),
        vec![(mine, "customer-login".to_owned())],
        "opened by the certificate's login"
    );
}

/// A session request for `account`, ten minutes long (policy bounds a session to fifteen), under `session`: the body of `open_session`.
fn session_on(session: &str, account: &str) -> Value {
    let now = SystemClock.now();
    let until = Reading {
        seconds: now.seconds + 600,
        ..now
    };
    json!({ "session": session, "account": account, "until": until.timestamp().expect("a time") })
}

/// A caller opens its session over the transport, through policy, and files an order in it (the engineer's ruling of
/// 2026-12-03: the SDK files an order end to end from the contract's first release).
// verifies: REQ-OPS-5, REQ-ORD-32
#[test]
fn caller_opens_a_session_over_the_transport_and_files_an_order_in_it() {
    let deployment = deployment("intake-session");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    let (root, person) = (
        deployment.root(),
        deployment.caller("customer-login", Under::Accepted),
    );
    let answers = serve_calls(&mut host, &settings, move |at| {
        let opened = https(
            at,
            &root,
            &person,
            "open_session",
            &session_on("session-9", "acct-1"),
        );
        let filed = https(
            at,
            &root,
            &person,
            "open",
            &open("client-order-1", "customer-party", "session-9"),
        );
        (opened, filed)
    });
    let (session, filed) = answers;
    let (status, body) = session.expect("answered");
    assert_eq!(
        (status, body["answer"].as_str()),
        (200, Some("opened")),
        "{body}"
    );
    assert_eq!(body["session"], "session-9");
    assert!(
        order_of(&filed).is_some(),
        "an order in the session: {filed:?}"
    );
    assert_eq!(opened(&host).len(), 1);
}

/// A session policy refuses opens nothing: the caller asks for one on an account its party doesn't hold, is told the
/// refusal's class, and an order naming that session is refused.
// verifies: REQ-AUZ-1, REQ-ORD-32
#[test]
fn session_policy_refuses_over_the_transport_opens_nothing() {
    let deployment = deployment("intake-session-refused");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    let (root, person) = (
        deployment.root(),
        deployment.caller("customer-login", Under::Accepted),
    );
    let answers = serve_calls(&mut host, &settings, move |at| {
        // `acct-2` is the other party's.
        let refused = https(
            at,
            &root,
            &person,
            "open_session",
            &session_on("session-9", "acct-2"),
        );
        let filed = https(
            at,
            &root,
            &person,
            "open",
            &open("client-order-1", "customer-party", "session-9"),
        );
        (refused, filed)
    });
    let (refused, filed) = answers;
    let (status, body) = refused.expect("answered");
    assert_eq!(
        (status, body["answer"].as_str()),
        (200, Some("refused")),
        "{body}"
    );
    assert!(body["why"].is_string(), "{body}");
    assert_eq!(order_of(&filed), None, "no session, so no order: {filed:?}");
    assert!(opened(&host).is_empty());
}

/// A session speaks for its holder alone: another party's caller naming the first caller's session opens no order,
/// and the first caller files its own in it.
// verifies: REQ-ORD-32, REQ-AUZ-1
#[test]
fn second_caller_cannot_file_an_order_in_the_first_callers_session() {
    let deployment = deployment("intake-session-theirs");
    let settings = deployment.settings();
    let mut host = CoreHost::start(&settings).expect("the host starts");
    let (root, person, other) = (
        deployment.root(),
        deployment.caller("customer-login", Under::Accepted),
        deployment.caller("other-login", Under::Accepted),
    );
    let answers = serve_calls(&mut host, &settings, move |at| {
        let opened = https(
            at,
            &root,
            &person,
            "open_session",
            &session_on("session-9", "acct-1"),
        );
        let theirs = https(
            at,
            &root,
            &other,
            "open",
            &open("their-order", "other-party", "session-9"),
        );
        let mine = https(
            at,
            &root,
            &person,
            "open",
            &open("my-order", "customer-party", "session-9"),
        );
        (opened, theirs, mine)
    });
    let (opened_session, theirs, mine) = answers;
    assert_eq!(opened_session.expect("answered").1["answer"], "opened");
    assert_eq!(
        order_of(&theirs),
        None,
        "not the other caller's session: {theirs:?}"
    );
    let mine = order_of(&mine).expect("its own order");
    assert_eq!(opened(&host), vec![(mine, "customer-login".to_owned())]);
}
