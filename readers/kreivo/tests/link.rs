//! The reader's side of the host's wire, on an in-memory wire: what the light client's connections do over it.

use std::io::Write;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use futures_util::io::{AsyncReadExt, AsyncWriteExt};
use futures_util::task::noop_waker;
use rutent_contracts::reader::ReaderQuestion;
use rutent_reader_host::config::Protocol;
use rutent_reader_host::wire::{FromReader, OpenResult, ReceiveResult, ToReader};
use rutent_reader_kreivo::link::{Link, MAX_SEND};
use rutent_reader_kreivo::platform::HostSocket;

/// A wire's writing end that keeps what was written.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Written {
    /// The frames written so far.
    fn frames(&self) -> Vec<FromReader> {
        let bytes = self.0.lock().unwrap().clone();
        let mut frames = Vec::new();
        let mut rest = &bytes[..];
        while rest.len() >= 4 {
            let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
            frames.push(serde_json::from_slice(&rest[4..4 + n]).expect("a frame"));
            rest = &rest[4 + n..];
        }
        frames
    }
}

fn setup() -> (Arc<Link>, Written, mpsc::Sender<ReaderQuestion>) {
    let written = Written::default();
    let (tx, _rx) = mpsc::channel();
    (Link::new(written.clone()), written, tx)
}

/// Polls `future` once.
fn poll_once<F: std::future::Future + Unpin>(future: &mut F) -> Poll<F::Output> {
    let waker = noop_waker();
    std::pin::Pin::new(future).poll(&mut Context::from_waker(&waker))
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn a_connection_streams_both_ways_over_the_wire() {
    let (link, written, questions) = setup();
    let mut opening = Box::pin(link.open(Protocol::P2p, "peer.example".to_owned(), 30333));
    assert!(poll_once(&mut opening).is_pending());
    assert_eq!(
        written.frames(),
        vec![FromReader::Open {
            call: 1,
            protocol: Protocol::P2p,
            host: "peer.example".to_owned(),
            port: 30333
        }]
    );
    link.handle(
        ToReader::Opened {
            call: 1,
            result: OpenResult::Open { conn: 7 },
        },
        &questions,
    );
    let Poll::Ready(Ok((id, conn))) = poll_once(&mut opening) else {
        panic!("opened")
    };
    assert_eq!(id, 7);
    let mut socket = HostSocket::new(link.clone(), id, conn);
    // What the peer gives arrives in order, in as many frames as it came, and is read as one stream.
    for part in [&b"hel"[..], &b"lo "[..], &b"world"[..]] {
        link.handle(
            ToReader::Received {
                conn: 7,
                result: ReceiveResult::Bytes {
                    bytes: part.to_vec(),
                },
            },
            &questions,
        );
    }
    let mut got = [0u8; 11];
    futures_lite::future::block_on(socket.read_exact(&mut got)).unwrap();
    assert_eq!(&got, b"hello world");
    // A write is one send and waits for nothing; a long one is split.
    futures_lite::future::block_on(socket.write_all(&vec![1u8; MAX_SEND + 5])).unwrap();
    let sends: Vec<usize> = written
        .frames()
        .iter()
        .filter_map(|f| match f {
            FromReader::Send { conn: 7, bytes } => Some(bytes.len()),
            _ => None,
        })
        .collect();
    assert_eq!(sends, vec![MAX_SEND, 5]);
    // The peer ends it: what was buffered is still read, then the stream ends, and a write fails.
    link.handle(
        ToReader::Received {
            conn: 7,
            result: ReceiveResult::Bytes {
                bytes: b"bye".to_vec(),
            },
        },
        &questions,
    );
    link.handle(
        ToReader::Received {
            conn: 7,
            result: ReceiveResult::Closed,
        },
        &questions,
    );
    let mut rest = Vec::new();
    futures_lite::future::block_on(socket.read_to_end(&mut rest)).unwrap();
    assert_eq!(rest, b"bye");
    assert!(futures_lite::future::block_on(socket.write_all(b"x")).is_err());
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn a_refused_open_says_why_and_a_gone_wire_ends_what_waits() {
    let (link, _written, questions) = setup();
    let mut opening = Box::pin(link.open(Protocol::P2p, "peer.example".to_owned(), 1));
    assert!(poll_once(&mut opening).is_pending());
    link.handle(
        ToReader::Opened {
            call: 1,
            result: OpenResult::Refused {
                why: "limit_reached".to_owned(),
            },
        },
        &questions,
    );
    assert!(matches!(poll_once(&mut opening), Poll::Ready(Err(why)) if why == "limit_reached"));
    // The host's end goes: a seal that waits is answered no.
    let mut sealing = Box::pin(link.seal(&"0".repeat(64)));
    assert!(poll_once(&mut sealing).is_pending());
    link.shut();
    assert!(matches!(poll_once(&mut sealing), Poll::Ready(Err(_))));
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn a_peer_that_outpaces_the_reader_is_closed_on() {
    let (link, written, questions) = setup();
    let mut opening = Box::pin(link.open(Protocol::P2p, "peer.example".to_owned(), 1));
    let _ = poll_once(&mut opening);
    link.handle(
        ToReader::Opened {
            call: 1,
            result: OpenResult::Open { conn: 3 },
        },
        &questions,
    );
    let Poll::Ready(Ok((_, conn))) = poll_once(&mut opening) else {
        panic!("opened")
    };
    let chunk = vec![0u8; 1 << 20];
    for _ in 0..9 {
        link.handle(
            ToReader::Received {
                conn: 3,
                result: ReceiveResult::Bytes {
                    bytes: chunk.clone(),
                },
            },
            &questions,
        );
    }
    assert!(conn.is_closed());
    assert!(written.frames().contains(&FromReader::Close { conn: 3 }));
}

// verifies: DEC-28, REQ-MDL-7
#[test]
fn a_connection_the_reader_no_longer_waits_for_is_closed_on_the_host() {
    // An answer to an opening the reader has no call for (or whose future it dropped) holds a slot of the host's cap
    // for as long as the reader lives: the reader closes it.
    let (link, written, questions) = setup();
    link.handle(
        ToReader::Opened {
            call: 41,
            result: OpenResult::Open { conn: 9 },
        },
        &questions,
    );
    assert_eq!(written.frames(), vec![FromReader::Close { conn: 9 }]);

    let opening = link.open(Protocol::P2p, "peer.example".to_owned(), 30333);
    drop(opening);
    link.handle(
        ToReader::Opened {
            call: 1,
            result: OpenResult::Open { conn: 10 },
        },
        &questions,
    );
    assert_eq!(
        written.frames().last(),
        Some(&FromReader::Close { conn: 10 }),
        "the opening was given up before it was answered"
    );
}
