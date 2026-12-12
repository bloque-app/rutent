//! The served state machine's server, stopped (`T-030-02`, the row reviewer's M1 on #389): a core host that ends, on a
//! refused start or a stop, must leave nothing its server started, or the next start finds the nodes' stores locked.
//! The servers here are shell scripts that speak the wire's first answer and start a child of their own, as
//! `rutent-stm-vos-serve` starts its nodes.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rutent_core_host::machine::{self, SERVER_STOPS_WITHIN};
use rutent_core_host::settings::StateMachine;

/// A directory of the test's own, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("rutent-machine-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the test's directory");
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A server script in `dir`: it starts a child (`sleep`), writes the child's pid and its own, answers the open, and
/// then runs `rest`.
fn script(dir: &Path, rest: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join("server.sh");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nsleep 600 &\nchild=$!\necho \"$child\" > \"$1/child\"\necho \"$$\" > \"$1/server\"\n\
             read -r first\necho '{{\"answer\":\"done\"}}'\n{rest}\n"
        ),
    )
    .expect("the script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("its mode");
    path
}

fn pid(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name))
        .expect("a pid")
        .trim()
        .to_owned()
}

/// Whether process `pid` is alive and not waiting to be reaped.
fn alive(pid: &str) -> bool {
    let signalled = std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let state = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    signalled && !state.starts_with('Z')
}

/// Waits until process `pid` is gone, at most `within`.
fn gone_within(pid: &str, within: Duration) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !alive(pid)
}

fn served(program: &Path, dir: &Path) -> Box<dyn machine::Machine> {
    machine::open(&StateMachine::Served {
        program: program.to_path_buf(),
        args: vec![dir.to_string_lossy().into_owned()],
    })
    .unwrap_or_else(|e| panic!("the server opened no host: {e:?}"))
}

/// A served state machine dropped closes its server's input: the server, as `rutent-stm-vos-serve` does on the end of
/// its input, stops what it started and ends, and nothing of it is left. A server that doesn't end on its input's end
/// is killed once [`SERVER_STOPS_WITHIN`] has passed.
// verifies: NFR-6
#[test]
fn dropped_served_state_machine_stops_its_server_and_leaves_nothing_it_started() {
    // The server stops its child at the end of its input, as the host server stops its nodes.
    let dir = Dir::new("graceful");
    let program = script(&dir.0, "while read -r line; do :; done\nkill \"$child\"");
    let machine = served(&program, &dir.0);
    let (child, server) = (pid(&dir.0, "child"), pid(&dir.0, "server"));
    assert!(alive(&child) && alive(&server));
    let dropped = Instant::now();
    drop(machine);
    assert!(
        dropped.elapsed() < SERVER_STOPS_WITHIN,
        "the server ended on its input's end, not on a kill"
    );
    assert!(
        gone_within(&server, Duration::from_secs(5)),
        "the server ended"
    );
    assert!(
        gone_within(&child, Duration::from_secs(5)),
        "what the server started ended with it"
    );

    // A server that ignores the end of its input is killed past the bound.
    let dir = Dir::new("stuck");
    let program = script(&dir.0, "trap '' TERM\nwhile :; do sleep 1; done");
    let machine = served(&program, &dir.0);
    let (child, server) = (pid(&dir.0, "child"), pid(&dir.0, "server"));
    drop(machine);
    assert!(
        gone_within(&server, Duration::from_secs(5)),
        "the server was killed"
    );
    let _ = std::process::Command::new("kill").arg(&child).status();
}
