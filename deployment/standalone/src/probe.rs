//! The probe of the reader host's link (`T-030-07` (2)): a TLS handshake to its port from outside Core, presenting no
//! certificate, a caller's under another root (`stranger`), or the operator's caller certificate under the run's CA
//! (`operator`), none of them Core's. The reader host answers Core's link alone, so each is refused. Core's own link
//! certificate (`core`) is the probe's control: the host accepts it. It prints `refused` where the handshake or the
//! first read fails, and `accepted` where the host waits for a question.

use std::io::Read as _;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};

use crate::make::{CALLERS, READER_SUBJECT};
use crate::run::Run;
use crate::util::{Failed, failed};

/// The reader host's answer to a handshake by `who`: `refused` or `accepted`.
///
/// # Errors
///
/// Where `who` names no prober, the run's files can't be read, or the port can't be reached at all.
pub fn reader_link_handshake(run: &Run, who: &str) -> Result<&'static str, Failed> {
    let plan = run.plan()?;
    let mut roots = rustls::RootCertStore::empty();
    for anchor in CertificateDer::pem_file_iter(run.path("ca/root.pem"))
        .map_err(|e| failed("the run's root", e))?
    {
        roots
            .add(anchor.map_err(|e| failed("the run's root", e))?)
            .map_err(|e| failed("the run's root", e))?;
    }
    let builder = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| failed("TLS", e))?
    .with_root_certificates(roots);
    let client = |chain: &str, key: &str| -> Result<rustls::ClientConfig, Failed> {
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(run.path(chain))
            .map_err(|e| failed(chain, e))?
            .collect::<Result<_, _>>()
            .map_err(|e| failed(chain, e))?;
        let key = PrivateKeyDer::from_pem_file(run.path(key)).map_err(|e| failed(key, e))?;
        builder
            .clone()
            .with_client_auth_cert(chain, key)
            .map_err(|e| failed("a client certificate", e))
    };
    let config = match who {
        "none" => builder.with_no_client_auth(),
        "stranger" => client("callers/stranger.pem", "callers/stranger.key.pem")?,
        "operator" => {
            let login = CALLERS[0].1;
            client(
                &format!("callers/{login}.pem"),
                &format!("callers/{login}.key.pem"),
            )?
        }
        "core" => client("certs/core.pem", "secrets/core.key.pem")?,
        other => {
            return Err(format!(
                "no prober {other}: none, stranger, operator or core"
            ));
        }
    };
    let name = ServerName::try_from(READER_SUBJECT).map_err(|e| failed(READER_SUBJECT, e))?;
    let mut connection =
        rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| failed("TLS", e))?;
    let mut tcp = TcpStream::connect_timeout(&run.reader(&plan), Duration::from_secs(5))
        .map_err(|e| failed("the reader host's port", e))?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| failed("the reader host's port", e))?;
    if connection.complete_io(&mut tcp).is_err() {
        return Ok("refused");
    }
    // Past the client's side of the handshake, a host that refused the client says so on the next read.
    let mut byte = [0u8; 1];
    let mut stream = rustls::Stream::new(&mut connection, &mut tcp);
    Ok(match stream.read(&mut byte) {
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            "accepted"
        }
        _ => "refused",
    })
}
