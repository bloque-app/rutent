//! What the reader does when its wire to the host breaks and it can't even say so: its standard error is closed.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// verifies: DEC-28
#[test]
fn a_reader_whose_standard_error_is_gone_still_exits_6_on_a_frame_it_cannot_read() {
    // A frame longer than the reader reads is its fault path: it says why on standard error and exits 6. With nowhere
    // to say it, it exits 6 all the same; it is not left running with the host's wire unread.
    let mut child = Command::new(env!("CARGO_BIN_EXE_rutent-reader-kreivo"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the reader starts");
    drop(child.stderr.take());
    let mut input = child.stdin.take().expect("its input");
    // A length of 2 GiB, which no frame may have.
    let _ = input.write_all(&(0x8000_0000u32).to_le_bytes());
    let _ = input.flush();
    let until = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("its status") {
            break Some(status);
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        status.and_then(|s| s.code()),
        Some(6),
        "it exited 6 within ten seconds"
    );
}
