//! An answer's framing (rutent#629). The platform asks in HTTP/1.1 with `Connection: close`, so an answer's end is known
//! from its frame: one `Content-Length`, or `chunked` to its last chunk. A body counts only when its frame says it is
//! whole; an unframed one still needs the peer's clean close (TLS's `close_notify`). Everything here reads through
//! [`exchange`], the one reader both the egress and the store's transport use, over a scripted connection that ends
//! cleanly or not.

use std::io::{self, ErrorKind, Read, Write};

use crate::proxy::{AnswerError, exchange};

/// A connection that answers `bytes` in pieces of `step`, then ends: cleanly (a read of zero, as after
/// `close_notify`), or not (`UnexpectedEof`, as when TCP ends with no `close_notify`).
struct Scripted {
    bytes: Vec<u8>,
    at: usize,
    step: usize,
    clean: bool,
    sent: Vec<u8>,
}

impl Read for Scripted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.bytes.len() {
            return if self.clean {
                Ok(0)
            } else {
                Err(io::Error::new(ErrorKind::UnexpectedEof, "no close_notify"))
            };
        }
        let n = self.step.min(buf.len()).min(self.bytes.len() - self.at);
        buf[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Write for Scripted {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sent.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const CAP: usize = 1 << 16;

fn read_with(bytes: &[u8], clean: bool, step: usize, cap: usize) -> Result<Vec<u8>, AnswerError> {
    let mut s = Scripted {
        bytes: bytes.to_vec(),
        at: 0,
        step,
        clean,
        sent: Vec::new(),
    };
    exchange(&mut s, b"GET / HTTP/1.1\r\n\r\n", cap).map(|a| a.body)
}

fn read(bytes: &[u8], clean: bool) -> Result<Vec<u8>, AnswerError> {
    read_with(bytes, clean, 7, CAP)
}

const BODY: &str = r#"{"jsonrpc":"2.0","id":1,"result":"0x10"}"#;

fn by_length() -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{BODY}",
        BODY.len()
    )
    .into_bytes()
}

fn chunked() -> Vec<u8> {
    let (a, b) = BODY.split_at(11);
    format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:X};ext=1\r\n{b}\r\n0\r\nX-Trailer: t\r\n\r\n",
        a.len(),
        b.len()
    )
    .into_bytes()
}

fn unframed() -> Vec<u8> {
    format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{BODY}").into_bytes()
}

/// Requirement 1: a body framed by one valid `Content-Length`, or chunked to its last chunk, stands whether or not the
/// peer sent `close_notify`; an unframed body stands only with it.
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_framed_body_stands_without_close_notify_and_an_unframed_one_needs_it() {
    for clean in [true, false] {
        assert_eq!(
            read(&by_length(), clean),
            Ok(BODY.as_bytes().to_vec()),
            "length, clean {clean}"
        );
        assert_eq!(
            read(&chunked(), clean),
            Ok(BODY.as_bytes().to_vec()),
            "chunked, clean {clean}"
        );
    }
    assert_eq!(read(&unframed(), true), Ok(BODY.as_bytes().to_vec()));
    assert_eq!(read(&unframed(), false), Err(AnswerError::CutShort));
}

/// Requirement 5: cut at EVERY byte, with or without `close_notify`, an answer never yields a body other than the
/// whole one. A framed answer cut anywhere before its end is refused; an unframed one cut without `close_notify` is
/// refused. (An unframed one closed cleanly at a cut is indistinguishable from a whole one by design: that is why
/// the platform now asks for a frame.)
// verifies: REQ-MDL-7, THR-79
#[test]
fn a_cut_at_every_boundary_is_never_taken_for_the_whole_body() {
    for (name, whole) in [("length", by_length()), ("chunked", chunked())] {
        for cut in 0..whole.len() {
            for clean in [true, false] {
                let got = read_with(&whole[..cut], clean, 3, CAP);
                assert!(
                    matches!(got, Err(AnswerError::CutShort | AnswerError::Malformed)),
                    "{name} cut at {cut}/{} (clean {clean}): {got:?}",
                    whole.len()
                );
            }
        }
    }
    let whole = unframed();
    for cut in 0..whole.len() {
        let got = read_with(&whole[..cut], false, 3, CAP);
        assert!(
            matches!(got, Err(AnswerError::CutShort)),
            "unframed cut at {cut} without close_notify: {got:?}"
        );
    }
}

/// Requirement 2: a frame that could be read two ways is refused, never guessed at.
// verifies: REQ-MDL-7, THR-79
#[test]
fn conflicting_or_foreign_frames_are_refused() {
    let head = |fields: &str| {
        format!("HTTP/1.1 200 OK\r\n{fields}\r\n\r\n5\r\nhello\r\n0\r\n\r\n").into_bytes()
    };
    let cases = [
        (
            "CL and TE together",
            "Content-Length: 5\r\nTransfer-Encoding: chunked",
            AnswerError::Malformed,
        ),
        (
            "TE and CL together",
            "Transfer-Encoding: chunked\r\nContent-Length: 18",
            AnswerError::Malformed,
        ),
        (
            "two equal CLs",
            "Content-Length: 18\r\nContent-Length: 18",
            AnswerError::Malformed,
        ),
        (
            "two different CLs",
            "Content-Length: 5\r\nContent-Length: 18",
            AnswerError::Malformed,
        ),
        (
            "a CL list",
            "Content-Length: 18, 18",
            AnswerError::Malformed,
        ),
        ("a signed CL", "Content-Length: +18", AnswerError::Malformed),
        ("an empty CL", "Content-Length: ", AnswerError::Malformed),
        (
            "a CL past usize",
            "Content-Length: 99999999999999999999999",
            AnswerError::Malformed,
        ),
        ("gzip", "Transfer-Encoding: gzip", AnswerError::Encoded),
        (
            "gzip then chunked",
            "Transfer-Encoding: gzip, chunked",
            AnswerError::Encoded,
        ),
        (
            "identity",
            "Transfer-Encoding: identity",
            AnswerError::Encoded,
        ),
        (
            "two TE fields",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked",
            AnswerError::Encoded,
        ),
        (
            "space before the colon",
            "Transfer-Encoding : chunked",
            AnswerError::Malformed,
        ),
    ];
    for (name, fields, want) in cases {
        for clean in [true, false] {
            assert_eq!(
                read(&head(fields), clean),
                Err(want),
                "{name}, clean {clean}"
            );
        }
    }
}

/// Requirement 2: a chunk size that is not hex, overflows, or is followed by anything but CRLF after its data is
/// refused.
// verifies: REQ-MDL-7, THR-79
#[test]
fn bad_chunks_and_size_overflow_are_refused() {
    let with = |chunks: &str| {
        format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}").into_bytes()
    };
    let cases = [
        (
            "a size of 16 hex digits",
            "10000000000000000\r\nx\r\n0\r\n\r\n",
        ),
        ("u64::MAX", "ffffffffffffffff\r\nx\r\n0\r\n\r\n"),
        ("a size that isn't hex", "zz\r\nx\r\n0\r\n\r\n"),
        ("an empty size", "\r\nx\r\n0\r\n\r\n"),
        ("a signed size", "+5\r\nhello\r\n0\r\n\r\n"),
        ("data longer than its size", "3\r\nhello\r\n0\r\n\r\n"),
        ("data then LF only", "5\r\nhello\n0\r\n\r\n"),
        (
            "a trailer that isn't a field",
            "5\r\nhello\r\n0\r\nnot a field\r\n\r\n",
        ),
    ];
    for (name, chunks) in cases {
        for clean in [true, false] {
            assert_eq!(
                read(&with(chunks), clean),
                Err(AnswerError::Malformed),
                "{name}, clean {clean}"
            );
        }
    }
}

/// Requirement 3: the cap holds the whole answer as it arrives, head and chunk overhead included, so a body under the
/// cap whose chunking pushes the answer over it is refused, and so is one whose decoded size is over it.
// verifies: REQ-MDL-11, THR-57
#[test]
fn the_cap_holds_the_body_and_the_chunk_overhead() {
    let body = "x".repeat(1000);
    let one = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
        body.len()
    );
    let mut many = String::from("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
    for _ in 0..1000 {
        many.push_str("1;padding-extension-to-grow-the-overhead\r\nx\r\n");
    }
    many.push_str("0\r\n\r\n");
    assert_eq!(
        read_with(one.as_bytes(), true, 64, 2000),
        Ok(body.clone().into_bytes())
    );
    assert_eq!(
        read_with(many.as_bytes(), true, 64, 2000),
        Err(AnswerError::TooLarge)
    );
    assert_eq!(
        read_with(one.as_bytes(), true, 64, 1000),
        Err(AnswerError::TooLarge)
    );
}

/// Requirement 4: an interim `1xx` is refused (no request asks for one: `Expect` is a framing header no request may
/// set), and nothing read after the frame's end is taken as part of the body or as a second answer.
// verifies: REQ-MDL-7, THR-79
#[test]
fn interim_answers_are_refused_and_nothing_follows_the_frame() {
    for status in ["100 Continue", "101 Switching Protocols", "103 Early Hints"] {
        let answer = format!("HTTP/1.1 {status}\r\n\r\n").into_bytes();
        assert_eq!(read(&answer, true), Err(AnswerError::Malformed), "{status}");
        let mut then = answer;
        then.extend_from_slice(&by_length());
        assert_eq!(
            read(&then, true),
            Err(AnswerError::Malformed),
            "{status} then 200"
        );
    }
    let mut smuggled = chunked();
    smuggled.extend_from_slice(&by_length());
    assert_eq!(read(&smuggled, false), Ok(BODY.as_bytes().to_vec()));
    let mut longer = by_length();
    longer.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nno");
    assert_eq!(read(&longer, false), Ok(BODY.as_bytes().to_vec()));
}
