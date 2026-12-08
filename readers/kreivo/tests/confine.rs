//! The reader binary confines itself before it reads anything (`T-031-02`, finding A-M2).

/// The real binary, started outside the host's jail on Linux: it must refuse first, saying it is not confined, and
/// read nothing from its standard input. Before the fix it never asked for confinement, so it went on to read the
/// host's wire and its saved state with the host's file system in view. (The host's own check, that a confined
/// reader holds to the jail, is covered by the host's tests; this one holds the reader to asking.)
// verifies: DEC-28
#[cfg(target_os = "linux")]
#[test]
fn the_reader_refuses_to_start_unconfined_before_it_reads_anything() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let dir = std::env::temp_dir().join(format!("kreivo-confine-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rutent-reader-kreivo"))
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the reader binary starts");
    // A byte on the wire: a reader that reads before confining would take it.
    let _ = child.stdin.as_mut().unwrap().write_all(b"\0\0\0\x01x");
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not confined"),
        "it says it is not confined, got: {stderr}"
    );
    assert_eq!(
        out.status.code(),
        Some(5),
        "and exits with the confinement code"
    );
    assert!(out.stdout.is_empty(), "and writes nothing to the host");
}
