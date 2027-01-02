//! `sim-kreivo-reader`: **simulated: trusts one local node, checks no proofs**. A TEST-ONLY stand-in for Kreivo's
//! reader, for a run against a local fork of Kreivo, which a light client can't follow. An example of this package,
//! never a shipped binary, image, package or release.
//!
//! It serves as the real reader does ([`rutent_reader_kreivo::serve`]): the same start-up checks of the pinned
//! genesis and metadata, the same reading of finalised blocks and movements, the same parsing of what the node says
//! ([`rutent_reader_kreivo::client`]). In place of a light client it asks ONE node over JSON-RPC (HTTP, a connection
//! for each question), through the reader host's `Open` frame, and believes what that node says. It has no chain spec
//! to start from, so the age of the relay chain's checkpoint doesn't apply to it.
//!
//! What keeps it to its run:
//! - It takes no argument and reads no setting: the one address it asks for is [`NODE_HOST`]:[`NODE_PORT`], in
//!   TEST-NET-3 (RFC 5737), which routes nowhere. Only a reader host under the `test` profile maps it (`sim_dial`),
//!   and only to a loopback address; a production host refuses the mapping, and without it the address.
//! - A local fork carries Kreivo's own genesis hash, so the genesis can't tell them apart. The program's name, its
//!   hash, and the listing and statement key made for the run do: no other deployment's Core takes its answers.
//! - It is listed as `light_client` only because a network named by its genesis hash is listed no other way. Nothing
//!   it answers is evidence of anything beyond the run it answers in, and a run that used it reports only "order
//!   completed with a simulated Kreivo reader".

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rutent_reader_host::config::Protocol;
use rutent_reader_kreivo::client::{
    CALL_TIMEOUT, answer, block_through, finalized_head_through, genesis_hash_through,
    metadata_through, request, spec_version_through,
};
use rutent_reader_kreivo::link::Link;
use rutent_reader_kreivo::pins::{self, PINS};
use rutent_reader_kreivo::serve::{Settings, serve};
use rutent_reader_kreivo::startup::{Block, Node};
use serde_json::Value;

/// What this program is, said wherever it is named.
pub const LABEL: &str = "simulated: trusts one local node, checks no proofs";

/// The one host it asks to be connected to: an address that routes nowhere, which a `test` reader host's `sim_dial`
/// maps to the run's fork on loopback.
pub const NODE_HOST: &str = "203.0.113.9";

/// The one port it asks for.
pub const NODE_PORT: u16 = 8000;

/// The longest response it reads: the metadata, the largest, is under 1 MiB as the node writes it.
pub const MAX_RESPONSE: usize = 4 << 20;

/// The body of an HTTP response of status 200, once `bytes` hold all of it: `None` while more is to come. `ended` says
/// the node closed the connection.
pub fn http_body(bytes: &[u8], ended: bool) -> Result<Option<Vec<u8>>, String> {
    let short = || {
        if ended {
            Err("the node's response ended early".to_owned())
        } else {
            Ok(None)
        }
    };
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return short();
    };
    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or_default();
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(format!("the node answered `{status}`"));
    }
    let header = |name: &str| {
        head.split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim().to_owned())
    };
    let mut rest = &bytes[end + 4..];
    if header("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        let mut body = Vec::new();
        loop {
            let Some(line) = rest.windows(2).position(|w| w == b"\r\n") else {
                return short();
            };
            let size = std::str::from_utf8(&rest[..line])
                .ok()
                .and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok())
                .filter(|n| *n <= MAX_RESPONSE)
                .ok_or("a chunk without a size")?;
            rest = &rest[line + 2..];
            if size == 0 {
                return Ok(Some(body));
            }
            if rest.len() < size + 2 {
                return short();
            }
            body.extend_from_slice(&rest[..size]);
            rest = &rest[size + 2..];
        }
    }
    match header("content-length").and_then(|v| v.parse::<usize>().ok()) {
        Some(length) if rest.len() >= length => Ok(Some(rest[..length].to_vec())),
        Some(_) => short(),
        None if ended => Ok(Some(rest.to_vec())),
        None => Ok(None),
    }
}

/// The one node, reached over the host's wire.
pub struct SimNode {
    link: Arc<Link>,
    next: u64,
    until: Option<Instant>,
}

impl SimNode {
    /// The node behind `link`'s host.
    pub fn new(link: Arc<Link>) -> Self {
        SimNode {
            link,
            next: 0,
            until: None,
        }
    }

    /// Asks one question on a connection of its own.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let limit: Duration = match self.until {
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(format!("{method}: out of time"));
                }
                left.min(CALL_TIMEOUT)
            }
            None => CALL_TIMEOUT,
        };
        self.next += 1;
        let id = self.next;
        let body = request(id, method, params);
        let message = format!(
            "POST / HTTP/1.1\r\nHost: {NODE_HOST}:{NODE_PORT}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let link = self.link.clone();
        let mut opened = None;
        let response = smol::block_on(smol::future::or(
            exchange(&link, message.as_bytes(), &mut opened),
            async {
                smol::Timer::after(limit).await;
                Err("no answer in time".to_owned())
            },
        ));
        if let Some(conn) = opened {
            link.close(conn);
        }
        let response = response.map_err(|e| format!("{method}: {e}"))?;
        let text = String::from_utf8(response).map_err(|_| format!("{method}: not UTF-8"))?;
        answer(&text, id)
            .ok_or_else(|| format!("{method}: not the answer to the question"))?
            .map_err(|e| format!("{method}: {e}"))
    }
}

/// Sends `message` on a new connection to the node and reads its response's body. `opened` is left holding the
/// connection's number, for the caller to close however this ends.
async fn exchange(
    link: &Arc<Link>,
    message: &[u8],
    opened: &mut Option<u64>,
) -> Result<Vec<u8>, String> {
    let (conn, inbound) = link
        .open(Protocol::P2p, NODE_HOST.to_owned(), NODE_PORT)
        .await?;
    *opened = Some(conn);
    link.write(conn, message).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 << 10];
    loop {
        let n = std::future::poll_fn(|cx| inbound.poll_read(cx, &mut chunk)).await;
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(body) = http_body(&bytes, n == 0)? {
            return Ok(body);
        }
        if bytes.len() > MAX_RESPONSE {
            return Err("the node's response is too long".to_owned());
        }
    }
}

impl Node for SimNode {
    fn genesis_hash(&mut self) -> Result<String, String> {
        genesis_hash_through(&mut |method, params| self.call(method, params))
    }

    fn metadata(&mut self) -> Result<Vec<u8>, String> {
        metadata_through(&mut |method, params| self.call(method, params))
    }

    fn finalized_head(&mut self) -> Result<String, String> {
        finalized_head_through(&mut |method, params| self.call(method, params))
    }

    fn bound(&mut self, until: Option<Instant>) {
        self.until = until;
    }

    fn spec_version(&mut self, hash: &str) -> Result<u32, String> {
        spec_version_through(&mut |method, params| self.call(method, params), hash)
    }

    fn block(&mut self, hash: &str) -> Result<Block, String> {
        block_through(&mut |method, params| self.call(method, params), hash)
    }

    fn database(&mut self) -> Result<String, String> {
        // Nothing to save: it keeps no peers and no state between starts.
        Err("a simulated node has no database".to_owned())
    }
}

/// The settings it serves under. The shared start-up checks hold the pinned checkpoint's age to the clock they are
/// given; this program starts from no checkpoint, so it gives them the checkpoint's own moment. It saves no state.
pub fn settings() -> Settings {
    let checkpoint = pins::parse(PINS)
        .ok()
        .and_then(|all| all.iter().filter_map(|p| p.checkpoint_at).max());
    Settings::new(checkpoint)
}

fn say(line: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

fn main() -> std::process::ExitCode {
    if std::env::args_os().len() > 1 {
        say("sim-kreivo-reader takes no argument: it reaches its run's fork and nothing else");
        return std::process::ExitCode::from(2);
    }
    if let Err(e) = rutent_reader_host::jail::confine_light_client() {
        say(&format!("the reader is not confined: {e}"));
        return std::process::ExitCode::from(5);
    }
    let served = serve(
        std::io::stdin(),
        std::io::stdout(),
        &settings(),
        |link, _| {
            link.log(format!("sim-kreivo-reader, {LABEL}"));
            Ok(SimNode::new(link))
        },
    );
    match served {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            say(&format!("the reader stopped: {e}"));
            std::process::ExitCode::FAILURE
        }
    }
}
