//! A provider's release admitted on the core host (`T-030-16`, part 1): the decided admission over the transport, its
//! early refusals before the body is read, and its trace in the log.
//!
//! These tests stop short of a release the platform admits: that needs a provider granted in the catalogue, which part
//! 2 (the grant's terms) brings, and a release fixture the platform verifies, which part 4 brings. Their release
//! assertion is the contract's own fixture, its digests set to the test's binaries, so its signature no longer
//! verifies and the platform refuses it, or is never called.

mod support;

use std::io::{Read as _, Write as _};

use base64::Engine as _;
use rutent_contracts::core_internal::{
    Action, CatalogueChange, Entry, Outcome, ResultFailure, What,
};
use rutent_core_host::CoreHost;
use serde_json::{Value, json};
use support::{Caller, Deployment, HOST_NAME, Under, https};

/// A deployment whose operator's login holds `change:admit_release`, and whose register lists a provider's login in
/// the operator's role holding it too: the transport lets that one's body through, and policy refuses it.
fn deployment(name: &str) -> Deployment {
    let mut deployment = Deployment::new(name);
    let registers = &mut deployment.settings["registers"];
    registers["actors"]
        .as_array_mut()
        .expect("the actors")
        .push(json!({ "acts": "provider-login", "party": "provider-party", "kind": "person", "roles": ["operator"] }));
    let permissions = registers["permissions"]
        .as_array_mut()
        .expect("the permissions");
    permissions.push(json!({ "acts": "operator-login", "permission": "change:admit_release" }));
    permissions.push(json!({ "acts": "provider-login", "permission": "change:admit_release" }));
    deployment
}

/// The contract's release assertion fixture, its two digests set to `sandboxed`'s and `outside`'s, as bytes.
fn assertion_of(sandboxed: &[u8], outside: &[u8]) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../contracts/module-interface/fixtures/valid/release-assertion-of-a-first-release.json",
    );
    let mut assertion: Value =
        serde_json::from_slice(&std::fs::read(path).expect("the fixture")).expect("JSON");
    let sha = |bytes: &[u8]| rutent_prov::module::wire::sha256(bytes);
    assertion["statement"]["parts"]["sandboxed"]["digest"]["value"] = json!(sha(sandboxed));
    assertion["statement"]["parts"]["outside"]["digest"]["value"] = json!(sha(outside));
    serde_json::to_vec(&assertion).expect("JSON")
}

/// An `admit_release` body: the assertion and both binaries in base64.
fn admission(assertion: &[u8], sandboxed: &[u8], outside: &[u8]) -> Value {
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    json!({
        "role": "operator",
        "assertion": b64(assertion),
        "sandboxed": b64(sandboxed),
        "outside": b64(outside),
    })
}

/// The admissions' entries the log holds, in order: each decision's outcome, each effect, each result's outcome.
fn trace(host: &CoreHost) -> Vec<String> {
    host.log()
        .entries()
        .iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Verified(v) => match &v.what {
                What::Decide { request, .. }
                    if matches!(
                        request.action,
                        Action::ChangeCatalogue {
                            change: CatalogueChange::AdmitRelease,
                            ..
                        }
                    ) =>
                {
                    Some(format!("decide {:?}", v.outcome))
                }
                What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            change: CatalogueChange::AdmitRelease,
                            ..
                        },
                    ..
                } => Some("effect".to_owned()),
                What::Result { .. } => Some(format!("result {:?}", v.outcome)),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// Sends a head naming `admit_release` with a body of `length` bytes, and none of the body: the answer, or `None`.
fn head_only(at: std::net::SocketAddr, root: &[u8], caller: &Caller, length: usize) -> Option<u16> {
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
        rustls::pki_types::ServerName::try_from(HOST_NAME).expect("a name"),
    )
    .expect("a connection");
    let tcp = std::net::TcpStream::connect(at).expect("the transport listens");
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .expect("a timeout");
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    let head = format!(
        "POST /v1/admit_release HTTP/1.1\r\nHost: {HOST_NAME}\r\nContent-Length: {length}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let text = String::from_utf8_lossy(&answer);
    text.split(' ').nth(1)?.parse().ok()
}

/// The host started on `deployment`, its transport admitting as the settings say.
fn serve_admitting<T: Send + 'static>(
    host: &mut CoreHost,
    deployment: &Deployment,
    calls: impl FnOnce(std::net::SocketAddr) -> T + Send + 'static,
) -> T {
    use rutent_core_host::transport::Served;
    let (answer, served) = serve_until_ended_or_stopped(host, deployment, calls);
    assert_eq!(served, Served::Ended);
    answer
}

/// As [`serve_admitting`], and says how the serving ended: a host whose store failed stops, and answers nothing more.
fn serve_until_ended_or_stopped<T: Send + 'static>(
    host: &mut CoreHost,
    deployment: &Deployment,
    calls: impl FnOnce(std::net::SocketAddr) -> T + Send + 'static,
) -> (T, rutent_core_host::transport::Served) {
    use rutent_core_host::transport::{Admission, Limits, Transport, TransportTls, serve};
    let settings = deployment.settings();
    let tls = TransportTls::from_settings(&settings).expect("the transport's TLS");
    let (transport, asked) = Transport::start_admitting(
        settings.transport.listen,
        tls,
        Limits::default(),
        Admission::from_settings(&settings),
    )
    .expect("the transport listens");
    let address = transport.address();
    let caller = std::thread::spawn(move || calls(address));
    let served = serve(host, &asked, || caller.is_finished());
    drop(transport);
    (caller.join().expect("the calls ran"), served)
}

/// The transport's early refusal and policy disagree, and policy's decision wins (the milestone reviewer's L3): a
/// provider's login the register lists for `change:admit_release` passes the transport, which reads its body, and policy
/// refuses it, as another party's than the operator's. The refusal is recorded, no effect follows, nothing is admitted.
// verifies: REQ-AUZ-6, REQ-AUD-1
#[test]
fn refused_admission_admits_nothing_and_is_recorded() {
    let deployment = deployment("release-refused");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let (root, provider) = (
        deployment.root(),
        deployment.caller("provider-login", Under::Accepted),
    );
    let (sandboxed, outside) = (b"sandboxed part".to_vec(), b"outside part".to_vec());
    let answer = serve_admitting(&mut host, &deployment, move |at| {
        let body = admission(&assertion_of(&sandboxed, &outside), &sandboxed, &outside);
        https(at, &root, &provider, "admit_release", &body)
    });
    let (status, body) = answer.expect("answered");
    assert_eq!(status, 200, "the transport let it through: {body}");
    assert!(
        body["not_done"]
            .as_str()
            .is_some_and(|w| w.contains("NotPermitted")),
        "{body}"
    );
    let trace = trace(&host);
    assert_eq!(trace.len(), 1, "{trace:?}");
    assert!(
        trace[0].starts_with("decide Refused"),
        "the refusal recorded: {trace:?}"
    );
}

/// A caller the register lists for no `change:admit_release` is refused at the header, with nothing of the body read:
/// a head announcing a gigabyte is answered at once, and nothing is recorded.
// verifies: REQ-AUZ-1, AC-25
#[test]
fn caller_without_the_permission_to_admit_is_refused_before_any_byte_is_read() {
    let deployment = deployment("release-no-permission");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let (root, staff) = (
        deployment.root(),
        deployment.caller("staff-login", Under::Accepted),
    );
    let status = serve_admitting(&mut host, &deployment, move |at| {
        head_only(at, &root, &staff, 1 << 30)
    });
    assert_eq!(status, Some(403));
    assert_eq!(host.log().entries().len(), before, "nothing recorded");
}

/// An admission whose body is over the release's own cap is refused at the cap, unread, and records nothing.
// verifies: AC-25
#[test]
fn admission_body_over_its_cap_is_refused_at_the_cap() {
    let deployment = deployment("release-cap");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let before = host.log().entries().len();
    let (root, operator) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    // One byte over the test deployment's cap of 4 MiB.
    let status = serve_admitting(&mut host, &deployment, move |at| {
        head_only(at, &root, &operator, 4_194_304 + 1)
    });
    assert_eq!(status, Some(413));
    assert_eq!(host.log().entries().len(), before, "nothing recorded");
}

/// An admission whose binaries are not the ones its signed assertion states admits nothing and records why: policy's
/// decision, the effect, then the result `failed_for digest_mismatch`, the platform never called; and it is not
/// admitted again at the next start.
// verifies: REQ-AUD-1, REQ-MDL-4
#[test]
fn admission_whose_binaries_are_not_the_assertions_admits_nothing_and_records_why() {
    let deployment = deployment("release-mismatch");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let (root, operator) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    let answer = serve_admitting(&mut host, &deployment, move |at| {
        let assertion = assertion_of(b"the stated part", b"outside part");
        let body = admission(&assertion, b"another part", b"outside part");
        https(at, &root, &operator, "admit_release", &body)
    });
    let (_, body) = answer.expect("answered");
    assert_eq!(body["not_done"], "digest_mismatch", "{body}");
    let mismatch = format!(
        "result {:?}",
        Outcome::FailedFor {
            why: ResultFailure::DigestMismatch
        }
    );
    let trace = trace(&host);
    assert_eq!(trace.len(), 3, "{trace:?}");
    assert!(trace[0].starts_with("decide Permitted"), "{trace:?}");
    assert_eq!(trace[1..], ["effect".to_owned(), mismatch], "{trace:?}");
    assert!(host.releases_held().is_empty());
    drop(host);
    let host = CoreHost::start(&deployment.settings()).expect("the host starts again");
    assert!(
        host.releases_held().is_empty(),
        "nothing to admit again, nothing held"
    );
    assert!(
        !deployment.dir.join("host/releases/acme-co").exists(),
        "a mismatched release isn't kept"
    );
}

/// Each admission reaches the log before the platform admits: policy's decision, then the effect, and the result only
/// after the platform answered, here its refusal of an assertion whose signature no longer verifies. The release is
/// kept in the store and its copy all the same, as the platform's evidence.
// verifies: REQ-AUD-1, INV-7
#[test]
fn each_admission_reaches_the_log_before_the_platform_admits() {
    let deployment = deployment("release-order");
    let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
    let (root, operator) = (
        deployment.root(),
        deployment.caller("operator-login", Under::Accepted),
    );
    let (sandboxed, outside) = (b"sandboxed part".to_vec(), b"outside part".to_vec());
    // Made for this deployment, so the platform judges its signature (`T-030-09`: the fixture's own deployment is
    // another's, which the platform refuses for its context first).
    let here = serde_json::to_value(host.deployment()).unwrap();
    let answer = serve_admitting(&mut host, &deployment, move |at| {
        let body = admission(
            &assertion_for(&here, &sandboxed, &outside),
            &sandboxed,
            &outside,
        );
        https(at, &root, &operator, "admit_release", &body)
    });
    let (_, body) = answer.expect("answered");
    assert_eq!(body["not_done"], "refused_by_the_platform", "{body}");
    let refused = format!(
        "result {:?}",
        Outcome::FailedFor {
            why: ResultFailure::RefusedByThePlatform
        }
    );
    let trace = trace(&host);
    assert_eq!(trace.len(), 3, "{trace:?}");
    assert!(trace[0].starts_with("decide Permitted"), "{trace:?}");
    assert_eq!(trace[1..], ["effect".to_owned(), refused], "{trace:?}");
    for root in ["host/releases", "copies/releases"] {
        assert!(
            deployment
                .dir
                .join(root)
                .join("acme-co/1.4.2/assertion")
                .exists(),
            "kept in {root}"
        );
    }
}

/// An admission cut off between its effect and its result is held at the next start, and the operator reads why
/// (`T-033-01`). The cut is made through the log's own store: its sync fails on the admission's effect, so the host
/// stops with the effect on the disk and no result after it. The rule itself is `releases`'s own test
/// (`admission_whose_effect_has_no_result_is_held_at_start`, `src/releases.rs`).
// verifies: NFR-6
#[test]
fn admission_cut_off_after_its_effect_is_held_at_the_next_start_and_the_line_says_why() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let deployment = deployment("release-cut-off");
    let settings = deployment.settings();
    // Once armed, the log's syncs are counted: the admission's decision is the first, its effect the second.
    let armed = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&armed);
    let sync: rutent_core_audit::log::store::Syncer =
        Arc::new(
            move |file: &std::fs::File| match counted.load(Ordering::SeqCst) {
                0 => file.sync_all(),
                2 => {
                    counted.store(3, Ordering::SeqCst);
                    Err(std::io::Error::other("the disk failed the sync"))
                }
                n => {
                    counted.store(n + 1, Ordering::SeqCst);
                    file.sync_all()
                }
            },
        );
    {
        let mut host = CoreHost::start_syncing(&settings, sync).expect("the host starts");
        let (root, operator) = (
            deployment.root(),
            deployment.caller("operator-login", Under::Accepted),
        );
        let (sandboxed, outside) = (b"sandboxed part".to_vec(), b"outside part".to_vec());
        let here = serde_json::to_value(host.deployment()).unwrap();
        armed.store(1, Ordering::SeqCst);
        let (_, served) = serve_until_ended_or_stopped(&mut host, &deployment, move |at| {
            let body = admission(
                &assertion_for(&here, &sandboxed, &outside),
                &sandboxed,
                &outside,
            );
            https(at, &root, &operator, "admit_release", &body)
        });
        assert!(
            matches!(served, rutent_core_host::transport::Served::Stopped(_)),
            "{served:?}"
        );
        assert!(host.stopped().is_some(), "the failed sync stopped the host");
    }
    let host = CoreHost::start(&settings).expect("the host starts again");
    assert_eq!(host.stopped(), None);
    // What the disk holds: the decision and the effect, whose write reached the file, and no result after it.
    let trace = trace(&host);
    assert!(
        trace.last().is_some_and(|last| last == "effect")
            && !trace.iter().any(|t| t.starts_with("result")),
        "{trace:?}"
    );
    let held = host.release_hold_notes();
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(
        held[0].starts_with(
            "the core host holds acme-co's release 1.4.2 until the operator admits it again: "
        ),
        "{held:?}"
    );
    assert!(
        held[0].ends_with("its last admission was cut off before it had a result"),
        "{held:?}"
    );
}

/// The fixture's assertion made for `deployment`: its envelope naming that deployment's name and operator key, under the
/// protocol version in force.
fn assertion_for(deployment: &Value, sandboxed: &[u8], outside: &[u8]) -> Vec<u8> {
    let mut assertion: Value = serde_json::from_slice(&assertion_of(sandboxed, outside)).unwrap();
    assertion["deployment"] = deployment.clone();
    assertion["protocol_version"] = json!(rutent_contracts::provider_role::VERSION);
    serde_json::to_vec(&assertion).unwrap()
}

/// A release assertion is a statement of the deployment it names (`REQ-PRT-1`, `T-030-09`): made for another
/// deployment, the platform refuses it for its context, before its signature or any advertisement is looked at, and the
/// result records it as `failed_for of_another_deployment`, which the answer gives; made for this deployment, the same
/// assertion passes that check and is `failed_for refused_by_the_platform`, for want of a provider the catalogue has
/// granted (the milestone reviewer's rulings of 2026-12-04: a typed reason, never a free-form one).
// verifies: REQ-PRT-1
#[test]
fn release_assertion_made_for_another_deployment_is_refused_for_its_context() {
    // The assertion made for another deployment than the host's, or for its own, each on a host of its own (one
    // version of a provider's release is kept once).
    let admitted = |name: &str, elsewhere: bool| {
        let deployment = deployment(name);
        let mut host = CoreHost::start(&deployment.settings()).expect("the host starts");
        let mut made_for = serde_json::to_value(host.deployment()).unwrap();
        if elsewhere {
            made_for["name"] = json!("rutent-production");
        }
        let (root, operator) = (
            deployment.root(),
            deployment.caller("operator-login", Under::Accepted),
        );
        let (sandboxed, outside) = (b"sandboxed part".to_vec(), b"outside part".to_vec());
        let assertion = assertion_for(&made_for, &sandboxed, &outside);
        let sent = assertion.clone();
        let answer = serve_admitting(&mut host, &deployment, move |at| {
            let body = admission(&sent, &sandboxed, &outside);
            https(at, &root, &operator, "admit_release", &body)
                .expect("answered")
                .1
        });
        let trace = trace(&host);
        assert_eq!(trace.len(), 3, "{trace:?}");
        assert!(trace[0].starts_with("decide Permitted"), "{trace:?}");
        (answer, trace[2].clone(), host, assertion)
    };
    let (now, _) = {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_secs();
        let at = rutent_prov::catalogue::Instant(secs);
        (at, at.rfc3339().expect("a time"))
    };
    let other = admitted("release-elsewhere", true);
    assert_eq!(
        other.0["not_done"], "of_another_deployment",
        "{:?}",
        other.0
    );
    assert_eq!(
        other.1,
        format!(
            "result {:?}",
            Outcome::FailedFor {
                why: ResultFailure::OfAnotherDeployment
            }
        ),
        "recorded with its reason"
    );
    // At its own deployment, past the context's check, it is refused for want of a granted provider. The exact reason
    // is pinned in-process on the same bytes and the same host (the row review of #408, L2), never on the wire: the
    // platform's read takes its context, and the judge's first step, the host's own catalogue's check of the
    // statement, refuses it for no advertisement of its maker then, which the judge answers as
    // `Unverified::Signature`.
    let own = admitted("release-here", false);
    assert_eq!(own.0["not_done"], "refused_by_the_platform", "{:?}", own.0);
    assert_eq!(
        own.1,
        format!(
            "result {:?}",
            Outcome::FailedFor {
                why: ResultFailure::RefusedByThePlatform
            }
        )
    );
    let (host, assertion) = (own.2, own.3);
    let at = now.rfc3339().expect("a time");
    let versions = rutent_contracts::provider_role::ProtocolVersions::only(
        rutent_contracts::provider_role::VERSION,
    );
    assert!(
        rutent_prov::module::admission::read(&assertion, host.deployment(), &versions, &at).is_ok(),
        "its context is this deployment's"
    );
    assert_eq!(
        host.catalogue().verify_statement(&assertion, now),
        Err(rutent_prov::catalogue::StatementRefusal::NoAdvertisementThen)
    );
    // The same bytes, read for another deployment, are refused for their context first.
    let mut elsewhere = host.deployment().clone();
    elsewhere.name = "rutent-production".parse().expect("a name");
    assert!(matches!(
        rutent_prov::module::admission::read(&assertion, &elsewhere, &versions, &at),
        Err(rutent_prov::module::admission::Unverified::WrongContext(_))
    ));
}
