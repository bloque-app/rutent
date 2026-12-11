//! The reader's queue of the host's frames: its bytes are the bound, and the number of frames is not.

use std::io::{Cursor, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::task::noop_waker;
use rutent_reader_host::config::Protocol;
use rutent_reader_host::wire::{OpenResult, ReceiveResult, ToReader, write_frame};
use rutent_reader_kreivo::link::{Link, QUEUE_BYTES, Queue, spawn_dispatch};

/// A host wire that stops taking what the reader writes, while it is shut.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl Gate {
    fn shut(&self) {
        *self.0.0.lock().unwrap() = true;
    }
    fn open(&self) {
        *self.0.0.lock().unwrap() = false;
        self.0.1.notify_all();
    }
}

impl Write for Gate {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut shut = self.0.0.lock().unwrap();
        while *shut {
            shut = self.0.1.wait(shut).unwrap();
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A wire whose frames are fed to it, and which ends when the feed is dropped.
struct Feed(mpsc::Receiver<Vec<u8>>, Cursor<Vec<u8>>);

impl Read for Feed {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.1.read(out)?;
            if n > 0 {
                return Ok(n);
            }
            match self.0.recv() {
                Ok(more) => self.1 = Cursor::new(more),
                Err(_) => return Ok(0),
            }
        }
    }
}

fn framed(frame: &ToReader) -> Vec<u8> {
    let mut out = Vec::new();
    write_frame(&mut out, &serde_json::to_vec(frame).unwrap()).unwrap();
    out
}

fn received(conn: u64, data: usize) -> Vec<u8> {
    framed(&ToReader::Received {
        conn,
        result: ReceiveResult::Bytes {
            bytes: vec![200u8; data],
        },
    })
}

type Stalled = (
    mpsc::Sender<Vec<u8>>,
    Arc<Mutex<Vec<String>>>,
    Gate,
    [std::thread::JoinHandle<()>; 2],
);

/// A reader whose thread acting on the host's frames is stopped: it holds a connection that the host's bytes overran,
/// and the write that closes it waits on a host that takes nothing. What the host sends from here waits in the queue.
/// Gives the feed, the faults the queue reported (it does not exit), the gate, and the threads.
fn stalled() -> Stalled {
    let gate = Gate::default();
    let link = Link::new(gate.clone());
    let (questions, _asked) = mpsc::channel();
    let (feed, wire) = mpsc::channel::<Vec<u8>>();
    let faults = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = faults.clone();
    let queue = Queue {
        on_fault: Arc::new(move |why| seen.lock().unwrap().push(why.to_owned())),
        ..Queue::default()
    };
    let threads = spawn_dispatch(
        link.clone(),
        Feed(wire, Cursor::new(Vec::new())),
        questions,
        queue,
    )
    .unwrap();
    // A connection is open on the link.
    let mut opening = Box::pin(link.open(Protocol::P2p, "peer".to_owned(), 30333));
    let waker = noop_waker();
    let mut cx = std::task::Context::from_waker(&waker);
    assert!(std::future::Future::poll(opening.as_mut(), &mut cx).is_pending());
    feed.send(framed(&ToReader::Opened {
        call: 1,
        result: OpenResult::Open { conn: 7 },
    }))
    .unwrap();
    futures_lite::future::block_on(opening).expect("the connection opens");
    // The host stops taking what the reader writes, and sends the connection more than the reader buffers of it: the
    // reader closes it, and that write waits.
    gate.shut();
    for _ in 0..3 {
        feed.send(received(7, 3 << 20)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(500));
    (feed, faults, gate, threads)
}

fn finish(feed: mpsc::Sender<Vec<u8>>, gate: Gate, threads: [std::thread::JoinHandle<()>; 2]) {
    gate.open();
    drop(feed);
    for thread in threads {
        thread.join().unwrap();
    }
}

fn wait_for_fault(faults: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    let until = Instant::now() + Duration::from_secs(20);
    while faults.lock().unwrap().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    faults.lock().unwrap().clone()
}

// verifies: DEC-28
#[test]
fn many_small_frames_waiting_under_the_bytes_bound_are_no_reason_to_exit() {
    // The memory the queue may hold is its bytes bound: thousands of small frames, far past what a count of a thousand
    // would hold, are a burst, not a fault.
    let (feed, faults, gate, threads) = stalled();
    let small = received(99, 16);
    let mut burst = Vec::new();
    for _ in 0..20_000 {
        burst.extend_from_slice(&small);
    }
    assert!(burst.len() < QUEUE_BYTES / 10);
    feed.send(burst).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        faults.lock().unwrap().clone(),
        Vec::<String>::new(),
        "20000 small frames waiting is within the bound"
    );
    finish(feed, gate, threads);
}

// verifies: DEC-28
#[test]
fn frames_of_the_largest_size_waiting_past_the_bytes_bound_are_a_fault_by_bytes() {
    // A reader that takes nothing it is sent, and a host that sends frames of the largest size: the bytes bound, which
    // counts the frame being added, is passed by the fifth, long before any count of frames.
    let (feed, faults, gate, threads) = stalled();
    for _ in 0..5 {
        feed.send(received(99, 4_100_000)).unwrap();
    }
    let said = wait_for_fault(&faults);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("bytes waiting"), "{said:?}");
    finish(feed, gate, threads);
}
