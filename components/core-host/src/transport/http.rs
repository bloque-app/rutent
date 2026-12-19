//! The transport's HTTP: HTTP/1.1, one request per connection, each a `POST /v1/<call>` with a JSON body of at most
//! [`MAX_BODY`] bytes and its `Content-Length`, and each answer the status and a JSON body. Nothing else of HTTP is
//! taken: no chunked body, no other method, no second request on the connection.

use std::io::{self, Read, Write};

/// The largest request head the transport reads, in bytes.
pub const MAX_HEAD: usize = 16 * 1024;

/// The largest request body the transport reads, in bytes.
pub const MAX_BODY: usize = 1024 * 1024;

/// A request, as the transport read it: the call it names and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The call, from the path `/v1/<call>`.
    pub call: String,
    /// The body.
    pub body: Vec<u8>,
}

/// Why a request wasn't read: its answer's status and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread(pub u16, pub &'static str);

impl From<io::Error> for Unread {
    fn from(_: io::Error) -> Self {
        Unread(400, "the request ended before it was whole")
    }
}

/// A request's head, as the transport read it before any byte of its body: the call it names and the body's length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// The call, from the path `/v1/<call>`.
    pub call: String,
    /// The body's length, as `Content-Length` states it.
    pub length: usize,
}

/// Reads one request from `stream`, its body held to [`MAX_BODY`].
///
/// # Errors
///
/// [`Unread`]: the status to answer, and why.
pub fn read_request(stream: &mut impl Read) -> Result<Request, Unread> {
    let head = read_head(stream)?;
    let body = read_body(stream, &head, MAX_BODY)?;
    Ok(Request {
        call: head.call,
        body,
    })
}

/// Reads `head`'s body from `stream`, refusing it unread where its length is over `cap`: the body is never read past
/// the cap.
///
/// # Errors
///
/// [`Unread`]: 413 over the cap, or 400 where the body ends early.
pub fn read_body(stream: &mut impl Read, head: &Head, cap: usize) -> Result<Vec<u8>, Unread> {
    if head.length > cap {
        return Err(Unread(413, "the body is too large"));
    }
    let mut body = vec![0u8; head.length];
    stream.read_exact(&mut body)?;
    Ok(body)
}

/// Reads one request's head from `stream`, and nothing of its body.
///
/// # Errors
///
/// [`Unread`]: the status to answer, and why.
pub fn read_head(stream: &mut impl Read) -> Result<Head, Unread> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(Unread(431, "the request's head is too large"));
        }
        if stream.read(&mut byte)? == 0 {
            return Err(Unread(400, "the request ended before it was whole"));
        }
        head.push(byte[0]);
    }
    let head = std::str::from_utf8(&head).map_err(|_| Unread(400, "the head is not text"))?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let (method, path, version) = (
        request_line.next().unwrap_or_default(),
        request_line.next().unwrap_or_default(),
        request_line.next().unwrap_or_default(),
    );
    if version != "HTTP/1.1" || request_line.next().is_some() {
        return Err(Unread(400, "not an HTTP/1.1 request line"));
    }
    if method != "POST" {
        return Err(Unread(405, "every call is a POST"));
    }
    let call = path
        .strip_prefix("/v1/")
        // A call's name is a token: a lower-case letter, then lower-case letters, digits and `_`, up to 64.
        .filter(|c| {
            c.len() <= 64
                && c.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && c.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .ok_or(Unread(404, "no such call"))?
        .to_owned();
    let mut length = None;
    for line in lines.filter(|l| !l.is_empty()) {
        let (name, value) = line
            .split_once(':')
            .ok_or(Unread(400, "a header is not a name and a value"))?;
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "content-length" => {
                if length.is_some() {
                    return Err(Unread(400, "two content lengths"));
                }
                let n: usize = value
                    .parse()
                    .map_err(|_| Unread(400, "the content length is not a number"))?;
                length = Some(n);
            }
            "transfer-encoding" => return Err(Unread(400, "no transfer encoding is taken")),
            _ => {}
        }
    }
    let length = length.ok_or(Unread(411, "the request has no content length"))?;
    Ok(Head { call, length })
}

/// Writes the answer `status` with `body`, JSON, and closes the exchange.
///
/// # Errors
///
/// The stream's.
pub fn write_answer(stream: &mut impl Write, status: u16, body: &[u8]) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        _ => "Service Unavailable",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

/// Reads an answer from `stream`, as a caller does: its status and body.
///
/// # Errors
///
/// Where the answer isn't one [`write_answer`] writes.
pub fn read_answer(stream: &mut impl Read) -> io::Result<(u16, Vec<u8>)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not the transport's answer");
    let mut all = Vec::new();
    stream.read_to_end(&mut all).or_else(|e| {
        // A peer that closes without its TLS close is still taken where the answer came whole.
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Ok(0)
        } else {
            Err(e)
        }
    })?;
    let end = all
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(bad)?;
    let head = std::str::from_utf8(&all[..end]).map_err(|_| bad())?;
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(bad)?;
    let length: usize = head
        .split("\r\n")
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .ok_or_else(bad)?;
    let body = all.get(end + 4..end + 4 + length).ok_or_else(bad)?.to_vec();
    Ok((status, body))
}

/// The request for `call` with `body`, as a caller writes it.
pub fn request(call: &str, body: &[u8]) -> Vec<u8> {
    let mut request = format!(
        "POST /v1/{call} HTTP/1.1\r\nHost: rutent-core\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(body);
    request
}
