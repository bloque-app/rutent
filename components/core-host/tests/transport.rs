//! Core's one contract over an authenticated transport (`T-030-03`): the core host as shipped, its transport listening
//! on loopback under the operator's CA made for the test, each caller on a thread of its own while the host answers
//! on the thread that holds Core.

mod support;

use std::io::{Read as _, Write as _};
use std::net::SocketAddr;
use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rutent_contracts::core_internal::{ActorKind, Entry, Role, What};
use rutent_core_host::transport::{Served, Transport, TransportTls, serve};
use rutent_core_host::{CoreHost, Settings};
use serde_json::{Value, json};
use support::{Caller, Deployment, HOST_NAME, Under};

/// Starts the core host on `settings` and its transport, runs `calls` against the transport's address on a thread of
/// its own while the host answers, and hands back the host, what the calls came to, and how many entries the log held
/// once the host had started, before any call.
fn answered<T: Send + 'static>(
    settings: &Settings,
    calls: impl FnOnce(SocketAddr) -> T + Send + 'static,
) -> (CoreHost, T, usize) {
    let mut host = CoreHost::start(settings).expect("the host starts");
    let started = host.log().entries().len();
    let tls = TransportTls::from_settings(settings).expect("the transport's TLS");
    let (transport, asked) =
        Transport::start(settings.transport.listen, tls).expect("the transport listens");
    let address = transport.address();
    let caller = std::thread::spawn(move || calls(address));
    let served = serve(&mut host, &asked, || caller.is_finished());
    assert_eq!(served, Served::Ended);
    drop(transport);
    (host, caller.join().expect("the calls ran"), started)
}

/// An agent's call, as plain HTTPS: a `POST /v1/<call>` with its JSON body, presenting `caller`'s certificate, or none.
/// The answer's status and JSON body, or `None` where the transport answered nothing.
fn https(
    address: SocketAddr,
    root: &[u8],
    caller: Option<&Caller>,
    call: &str,
    body: &Value,
) -> Option<(u16, Value)> {
    let mut roots = rustls::RootCertStore::empty();
    for anchor in CertificateDer::pem_slice_iter(root) {
        roots.add(anchor.expect("PEM")).expect("the root");
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots);
    let config = match caller {
        None => builder.with_no_client_auth(),
        Some(caller) => {
            let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&caller.chain)
                .expect("the chain")
                .collect::<Result<_, _>>()
                .expect("PEM");
            let key = PrivateKeyDer::from_pem_file(&caller.key).expect("the key");
            builder
                .with_client_auth_cert(chain, key)
                .expect("a certificate and its key")
        }
    };
    let conn = rustls::ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(HOST_NAME).expect("a name"),
    )
    .expect("a connection");
    let tcp = std::net::TcpStream::connect(address).expect("the transport listens");
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .expect("a timeout");
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    let body = serde_json::to_vec(body).expect("JSON");
    let mut request = format!(
        "POST /v1/{call} HTTP/1.1\r\nHost: {HOST_NAME}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(&body);
    stream.write_all(&request).ok()?;
    stream.flush().ok()?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).ok()?;
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&answer[..end]).ok()?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let json = serde_json::from_slice(&answer[end + 4..]).ok()?;
    Some((status, json))
}

/// The reads of the trail the log holds, each by its reader's login and kind.
fn trail_reads(host: &CoreHost) -> Vec<(String, ActorKind)> {
    host.log()
        .entries()
        .iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                What::CheckRead { check } => {
                    Some((check.reader.acts.as_str().to_owned(), check.reader.kind))
                }
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// The operator's fee setting, by the operator's login or another.
fn operator_fee(role: &str) -> Value {
    json!({
        "role": role,
        "setting": {
            "setting": "operator_fee",
            "formula": {
                "flat": "100",
                "proportional": { "numerator": "1", "denominator": "1000" },
                "maximum": "5000",
            },
        },
    })
}

/// The effects the log holds, each by its action's setting where it is one.
fn effects(host: &CoreHost) -> usize {
    host.log()
        .entries()
        .iter()
        .filter(|(_, entry)| {
            matches!(entry, Entry::Verified(v) if matches!(v.what, What::Effect { .. }))
        })
        .count()
}

/// A caller with no certificate, with one from another CA (alone, or beside the accepted intermediate), and with one
/// the root signed itself (alone, or beside the accepted intermediate), are each answered nothing, and the log takes
/// nothing of them.
// verifies: REQ-AUZ-1
#[test]
fn caller_without_a_certificate_from_the_operators_ca_reaches_no_entry_point() {
    let deployment = Deployment::new("transport-no-ca");
    let settings = deployment.settings();
    let stranger = deployment.caller("operator-login", Under::Stranger);
    let rooted = deployment.caller("operator-login", Under::Root);
    // The root's own leaf presented beside the accepted intermediate: it chains through no intermediate.
    let rooted_beside = deployment.caller("operator-login", Under::Root);
    let chain = std::fs::read_to_string(&rooted_beside.chain).expect("the chain")
        + &deployment.ca.accepted.certificate.pem();
    std::fs::write(&rooted_beside.chain, chain).expect("the chain beside");
    // A stranger's leaf presented beside the accepted intermediate: the chain it claims doesn't verify.
    let posing = deployment.caller("operator-login", Under::Stranger);
    let chain = std::fs::read_to_string(&posing.chain).expect("the chain")
        + &deployment.ca.accepted.certificate.pem();
    std::fs::write(&posing.chain, chain).expect("the posing chain");
    let root = deployment.root();
    let (host, answers, before) = answered(&settings, move |at| {
        let body = operator_fee("operator");
        [
            https(at, &root, None, "set_setting", &body),
            https(at, &root, Some(&stranger), "set_setting", &body),
            https(at, &root, Some(&rooted), "set_setting", &body),
            https(at, &root, Some(&posing), "set_setting", &body),
            https(at, &root, Some(&rooted_beside), "set_setting", &body),
        ]
    });
    assert_eq!(
        answers,
        [None, None, None, None, None],
        "nothing answers any of them"
    );
    assert_eq!(host.log().entries().len(), before, "the log took nothing");
    assert_eq!(effects(&host), 0);
}

/// A caller whose certificate the accepted intermediate issued is authenticated as the login it names: Core is
/// reached, and policy's record of the read names that login.
// verifies: AC-25
#[test]
fn caller_whose_certificate_chains_to_the_root_through_the_intermediate_is_authenticated() {
    let deployment = Deployment::new("transport-chain");
    let settings = deployment.settings();
    let caller = deployment.caller("operator-login", Under::Accepted);
    let root = deployment.root();
    let (host, answer, _) = answered(&settings, move |at| {
        https(
            at,
            &root,
            Some(&caller),
            "read_trail",
            &json!({ "role": "operator", "permission": null }),
        )
    });
    let (status, body) = answer.expect("the transport answered");
    assert_eq!(status, 200, "Core answered: {body}");
    assert_eq!(
        trail_reads(&host),
        vec![("operator-login".to_owned(), ActorKind::Person)],
        "the read is recorded, by the login the certificate names"
    );
}

/// A certificate under an intermediate the settings don't list is refused, even though the root signed it, whatever
/// it presents beside it; withdrawing an intermediate is taking it off the list, in force from the next start.
// verifies: AC-25, REQ-AUZ-1
#[test]
fn certificate_under_a_withdrawn_intermediate_reaches_no_entry_point() {
    let mut deployment = Deployment::new("transport-withdrawn");
    // While both are listed, a certificate under either is authenticated.
    deployment.settings["operator_ca"]["intermediates"] = json!([
        deployment.ca.accepted.fingerprint(),
        deployment.ca.withdrawn.fingerprint(),
    ]);
    let settings = deployment.settings();
    let under_old = deployment.caller("operator-login", Under::Withdrawn);
    let root = deployment.root();
    let (host, answer, _) = {
        let (under_old, root) = (under_old.clone(), root.clone());
        answered(&settings, move |at| {
            https(
                at,
                &root,
                Some(&under_old),
                "read_trail",
                &json!({ "role": "operator", "permission": null }),
            )
        })
    };
    assert_eq!(answer.map(|(status, _)| status), Some(200));
    drop(host);

    // Withdrawn: off the list, and the host started again.
    deployment.settings["operator_ca"]["intermediates"] =
        json!([deployment.ca.accepted.fingerprint()]);
    let settings = deployment.settings();
    // The same leaf presented with the accepted intermediate beside its own builds no chain either.
    let mixed = deployment.caller("operator-login", Under::Withdrawn);
    let chain = std::fs::read_to_string(&mixed.chain).expect("the chain")
        + &deployment.ca.accepted.certificate.pem();
    std::fs::write(&mixed.chain, chain).expect("the mixed chain");
    let (host, answers, before) = answered(&settings, move |at| {
        let body = json!({ "role": "operator", "permission": null });
        [
            https(at, &root, Some(&under_old), "read_trail", &body),
            https(at, &root, Some(&mixed), "read_trail", &body),
        ]
    });
    assert_eq!(answers, [None, None]);
    assert_eq!(host.log().entries().len(), before, "the log took nothing");
}

/// A trail read with no certificate, or one from another CA, appends nothing to the log: the transport answers it
/// nothing, before `hand_trail`, whose read check would be recorded. An authenticated one appends its read check.
// verifies: REQ-AUD-12, REQ-AUZ-1
#[test]
fn unauthenticated_trail_read_appends_nothing_to_the_log() {
    let deployment = Deployment::new("transport-trail");
    let settings = deployment.settings();
    let stranger = deployment.caller("operator-login", Under::Stranger);
    let known = deployment.caller("operator-login", Under::Accepted);
    let root = deployment.root();
    let (host, answers, before) = answered(&settings, move |at| {
        let body = json!({ "role": "operator", "permission": null });
        let anonymous = (0..5)
            .map(|_| https(at, &root, None, "read_trail", &body))
            .chain((0..5).map(|_| https(at, &root, Some(&stranger), "read_trail", &body)))
            .collect::<Vec<_>>();
        let after_them = https(at, &root, Some(&known), "read_trail", &body);
        (anonymous, after_them)
    });
    let (anonymous, authenticated) = answers;
    assert!(
        anonymous.iter().all(Option::is_none),
        "nothing answers them"
    );
    assert_eq!(authenticated.map(|(s, _)| s), Some(200));
    assert_eq!(
        trail_reads(&host).len(),
        1,
        "only the authenticated read's check is recorded"
    );
    assert!(
        host.log().entries().len() > before,
        "the authenticated read appended its check"
    );
}

/// A caller the transport authenticated is still asked of policy: the staff's login, which holds no permission to set
/// the operator's fee, is refused, and no effect is recorded.
// verifies: AC-25, REQ-AUZ-1
#[test]
fn caller_the_transport_authenticates_is_still_refused_where_policy_denies() {
    let deployment = Deployment::new("transport-denied");
    let settings = deployment.settings();
    let staff = deployment.caller("staff-login", Under::Accepted);
    let root = deployment.root();
    let (host, answer, _) = answered(&settings, move |at| {
        https(
            at,
            &root,
            Some(&staff),
            "set_setting",
            &operator_fee("operator"),
        )
    });
    let (status, body) = answer.expect("the transport answered");
    assert_eq!(status, 200, "Core was reached");
    let why = body["not_done"].as_str().expect("not done");
    assert!(why.contains("NotPermitted"), "policy refused it: {why}");
    assert_eq!(effects(&host), 0, "no effect was recorded");
}

/// The operator's command over the transport takes effect only on a permitted decision: by the operator's login,
/// which holds the permission, the setting's effect and its result are recorded after the decision; by a login that
/// holds none, nothing; and a login asking in a role the register doesn't list for it doesn't reach Core.
// verifies: REQ-AUZ-6
#[test]
fn operators_command_over_the_transport_takes_effect_only_on_a_permitted_decision() {
    let deployment = Deployment::new("transport-permitted");
    let settings = deployment.settings();
    let operator = deployment.caller("operator-login", Under::Accepted);
    let staff = deployment.caller("staff-login", Under::Accepted);
    // A certificate naming Core's own login, which the register lists in the core role: Core's parts never call over
    // the transport, so it reaches nothing as Core.
    let as_core = deployment.caller("core", Under::Accepted);
    let root = deployment.root();
    let (host, answers, _) = answered(&settings, move |at| {
        [
            https(
                at,
                &root,
                Some(&staff),
                "set_setting",
                &operator_fee("operator"),
            ),
            https(
                at,
                &root,
                Some(&operator),
                "set_setting",
                &operator_fee("regulator"),
            ),
            https(
                at,
                &root,
                Some(&as_core),
                "set_setting",
                &operator_fee("core"),
            ),
            https(
                at,
                &root,
                Some(&operator),
                "set_setting",
                &operator_fee("operator"),
            ),
        ]
    });
    let [denied, not_its_role, core, permitted] = answers.map(|a| a.expect("answered"));
    assert!(denied.1["not_done"].is_string(), "{}", denied.1);
    assert_eq!(not_its_role.0, 403, "{}", not_its_role.1);
    assert_eq!(core.0, 403, "{}", core.1);
    assert_eq!(permitted.0, 200);
    assert!(permitted.1["done"]["effect"].is_object(), "{}", permitted.1);
    assert_eq!(effects(&host), 1, "the permitted command's effect alone");
    // The effect rests on the permitted decision, recorded before it.
    let entries = host.log().entries().to_vec();
    let (at, permit) = entries
        .iter()
        .enumerate()
        .find_map(|(i, (_, e))| match e {
            Entry::Verified(v) => match &v.what {
                What::Effect { decision, .. } => Some((i, decision.clone())),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .expect("the effect");
    let decided = entries[..at].iter().any(|(_, e)| {
        matches!(e, Entry::Verified(v) if matches!(&v.what,
            What::Decide { decision, request } if decision == permit.decision()
                && request.caller.acts.as_str() == "operator-login"
                && request.caller.role == Role::Operator))
    });
    assert!(
        decided,
        "the operator's login's permitted decision comes first"
    );
}

/// The staff's command line and an agent's plain HTTPS call reach the same contract: the same call, the same answer's
/// shape, each recorded by its own login and kind.
// verifies: REQ-OPS-5
#[test]
fn staff_through_the_command_line_and_an_agent_through_the_api_reach_the_same_contract() {
    let deployment = Deployment::new("transport-one-contract");
    let settings = deployment.settings();
    let staff = deployment.caller("staff-login", Under::Accepted);
    let agent = deployment.caller("operator-agent", Under::Accepted);
    let root = deployment.root();
    let root_file = deployment.dir.join("ca.pem");
    let (host, answers, _) = answered(&settings, move |at| {
        let body = json!({ "role": "operator", "permission": null });
        let cli = std::process::Command::new(env!("CARGO_BIN_EXE_rutent-core-call"))
            .args(["--root".as_ref(), root_file.as_os_str()])
            .args(["--chain".as_ref(), staff.chain.as_os_str()])
            .args(["--key".as_ref(), staff.key.as_os_str()])
            .args(["--host", HOST_NAME, "--at", &at.to_string(), "read_trail"])
            .arg(body.to_string())
            .output()
            .expect("the command line ran");
        let api = https(at, &root, Some(&agent), "read_trail", &body);
        (cli, api)
    });
    let (cli, api) = answers;
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let by_cli: Value = serde_json::from_slice(&cli.stdout).expect("the command line's answer");
    let (status, by_api) = api.expect("the agent's answer");
    assert_eq!(status, 200);
    assert_eq!(by_cli, by_api, "one contract, one answer");
    assert_eq!(
        trail_reads(&host),
        vec![
            ("staff-login".to_owned(), ActorKind::Person),
            ("operator-agent".to_owned(), ActorKind::Agent),
        ],
        "each recorded by who acted, a person or an agent"
    );
}

/// A login on the revocation list reaches nothing, from the next call on, whatever its certificate; and a list that
/// can't be read refuses every call.
// verifies: REQ-AUZ-1
#[test]
fn certificate_of_a_revoked_login_reaches_nothing() {
    let deployment = Deployment::new("transport-revoked");
    let settings = deployment.settings();
    let operator = deployment.caller("operator-login", Under::Accepted);
    let root = deployment.root();
    let revoked = deployment.dir.join("revoked.json");
    let (host, answers, _) = answered(&settings, move |at| {
        let body = json!({ "role": "operator", "permission": null });
        let before = https(at, &root, Some(&operator), "read_trail", &body);
        std::fs::write(&revoked, r#"["operator-login"]"#).expect("revoked");
        let after = [
            https(at, &root, Some(&operator), "read_trail", &body),
            https(
                at,
                &root,
                Some(&operator),
                "set_setting",
                &operator_fee("operator"),
            ),
        ];
        std::fs::write(&revoked, "not a list").expect("broken");
        let unreadable = https(at, &root, Some(&operator), "read_trail", &body);
        (before, after, unreadable)
    });
    let (before, after, unreadable) = answers;
    assert_eq!(before.map(|(s, _)| s), Some(200));
    assert_eq!(
        after.map(|a| a.map(|(s, _)| s)),
        [Some(403), Some(403)],
        "refused before any entry point"
    );
    assert_eq!(unreadable.map(|(s, _)| s), Some(503));
    assert_eq!(
        trail_reads(&host).len(),
        1,
        "only the read before the revocation"
    );
    assert_eq!(effects(&host), 0);
}
