//! The release binaries as separate processes: each started in a process group of its own, so a signal reaches it and
//! every child it started (the core host's state-machine server and that server's nodes), its pid in `logs/NAME.pid`
//! and its standard output and error appended to `logs/NAME.log`. The supervisor doesn't stay: once a process is ready
//! it exits, and the process runs on.

use std::ffi::OsString;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::run::Run;
use crate::util::{Failed, failed};

/// When a started process is ready.
#[derive(Debug, Clone)]
pub enum Ready {
    /// Once its log holds a line with these words, after it started.
    Says(&'static str),
    /// Once it accepts a connection here.
    Listens(SocketAddr),
}

/// A process the supervisor starts.
#[derive(Debug, Clone)]
pub struct Managed {
    /// Its name.
    pub name: &'static str,
    /// Its executable.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<OsString>,
    /// Variables set in its environment, beside the supervisor's own.
    pub env: Vec<(&'static str, OsString)>,
    /// When it is ready.
    pub ready: Ready,
    /// How long it may take.
    pub within: Duration,
}

/// The pid of process `name`, where it runs: its pid file names a live process that leads its own group.
pub fn running(run: &Run, name: &str) -> Option<u32> {
    let pid: u32 = std::fs::read_to_string(run.pid_file(name))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let id = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: plain integer arguments.
    let alive = unsafe { libc::kill(id, 0) } == 0 && unsafe { libc::getpgid(id) } == id;
    (alive && !zombie(pid)).then_some(pid)
}

/// Whether `pid` has ended and waits to be reaped (Linux; elsewhere, never said): its leader is a zombie and so is
/// every other thread it still has. A process killed outright is a zombie once its leader thread has exited, but its
/// descriptors, a listening socket among them, go only when its last thread does: one still finishing a write on the
/// log, say, so the kernel still completes connections into the listener's backlog (`restart.rs`'s "the core host is
/// down", #427 and #434).
fn zombie(pid: u32) -> bool {
    let state = |path: String| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(')')
                    .map(|(_, rest)| rest.trim_start().chars().next())
            })
            .flatten()
    };
    if state(format!("/proc/{pid}/stat")) != Some('Z') {
        return false;
    }
    let Ok(threads) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return true;
    };
    threads.flatten().all(|thread| {
        let tid = thread.file_name();
        // A thread gone by the time it is read has ended.
        state(format!("/proc/{pid}/task/{}/stat", tid.to_string_lossy())).is_none_or(|s| s == 'Z')
    })
}

/// Ends what is left of the process group process `name` led, where its leader has ended: a process it started that
/// outlived it (a state machine's node holding its store, say) is killed, so the next start finds nothing in its way.
fn sweep(run: &Run, name: &str) -> Result<(), Failed> {
    let Some(pid) = std::fs::read_to_string(run.pid_file(name))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
    else {
        return Ok(());
    };
    end_group(pid)?;
    let _ = std::fs::remove_file(run.pid_file(name));
    Ok(())
}

/// Kills every process left in the group `pid` led, and waits until none is, at most 10 s.
fn end_group(pid: u32) -> Result<(), Failed> {
    let until = Instant::now() + Duration::from_secs(10);
    while group_left(pid) {
        signal_group(pid, libc::SIGKILL);
        if Instant::now() > until {
            return Err(format!(
                "the processes of group {pid} are left after a KILL"
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Starts `managed` and waits until it is ready. Its pid, or why it isn't ready: it ended first (with the tail of its
/// log), or it took too long. Either way, every process of its group is then killed, so nothing it started outlives
/// it; and what a leader that ended earlier left in its group is killed before the start.
pub fn start(run: &Run, managed: &Managed) -> Result<u32, Failed> {
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    if let Some(pid) = running(run, managed.name) {
        return Err(format!("{} runs already, pid {pid}", managed.name));
    }
    sweep(run, managed.name)?;
    let path = run.log(managed.name);
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| failed(path.display(), e))?;
    writeln!(
        log,
        "--- rutent-standalone starts {} at {}",
        managed.name,
        crate::util::rfc3339(crate::util::now())
    )
    .map_err(|e| failed(path.display(), e))?;
    let from = log.metadata().map_err(|e| failed(path.display(), e))?.len();
    let mut child = Command::new(&managed.program)
        .args(&managed.args)
        .envs(managed.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| failed(path.display(), e))?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(|e| failed(managed.program.display(), e))?;
    let pid = child.id();
    crate::util::write(&run.pid_file(managed.name), format!("{pid}\n"))?;
    let until = Instant::now() + managed.within;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let swept = end_group(pid);
            let _ = std::fs::remove_file(run.pid_file(managed.name));
            return Err(format!(
                "{} ended ({status}) before it was ready{}; its log says:\n{}",
                managed.name,
                swept
                    .err()
                    .map(|e| format!(", and {e}"))
                    .unwrap_or_default(),
                tail(&path, from)
            ));
        }
        let ready = match &managed.ready {
            Ready::Says(words) => tail(&path, from).contains(words),
            Ready::Listens(at) => {
                TcpStream::connect_timeout(at, Duration::from_millis(200)).is_ok()
            }
        };
        if ready {
            return Ok(pid);
        }
        if Instant::now() > until {
            signal_group(pid, libc::SIGKILL);
            let _ = child.wait();
            let _ = end_group(pid);
            let _ = std::fs::remove_file(run.pid_file(managed.name));
            return Err(format!(
                "{} was not ready within {:?}; its log says:\n{}",
                managed.name,
                managed.within,
                tail(&path, from)
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What the log at `path` holds from byte `from`, at most its last 8 KiB.
fn tail(path: &std::path::Path, from: u64) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = from.max(len.saturating_sub(8 << 10));
    let mut text = Vec::new();
    let _ = file
        .seek(SeekFrom::Start(start))
        .and_then(|_| file.read_to_end(&mut text));
    String::from_utf8_lossy(&text).into_owned()
}

/// Sends `signal` to the process group `pid` leads.
fn signal_group(pid: u32, signal: libc::c_int) {
    if let Ok(id) = libc::pid_t::try_from(pid) {
        // SAFETY: plain integer arguments; a negative pid names the group.
        unsafe { libc::kill(-id, signal) };
    }
}

/// Whether any process of the group `pid` leads is left.
fn group_left(pid: u32) -> bool {
    match libc::pid_t::try_from(pid) {
        // SAFETY: plain integer arguments.
        Ok(id) => (unsafe { libc::kill(-id, 0) } == 0) && !group_ended(pid),
        Err(_) => false,
    }
}

/// Whether every process left in the group `pid` leads has ended and waits to be reaped (Linux).
fn group_ended(pid: u32) -> bool {
    let members = members(pid);
    !members.is_empty() && members.iter().all(|m| zombie(*m))
}

/// The signal named `name`: `TERM`, `KILL`, `INT`, `HUP`, `STOP` or `CONT`, with or without `SIG`.
pub fn signal(name: &str) -> Result<libc::c_int, Failed> {
    Ok(match name.trim_start_matches("SIG") {
        "TERM" => libc::SIGTERM,
        "KILL" => libc::SIGKILL,
        "INT" => libc::SIGINT,
        "HUP" => libc::SIGHUP,
        "STOP" => libc::SIGSTOP,
        "CONT" => libc::SIGCONT,
        other => return Err(format!("no signal {other}")),
    })
}

/// Sends `signal` to process `name`'s group. For a signal that ends it, waits until every process of the group has
/// ended (a `TERM` not obeyed within 20 s is followed by a `KILL`), and removes the pid file.
pub fn kill(run: &Run, name: &str, signal: libc::c_int) -> Result<(), Failed> {
    let pid = running(run, name).ok_or_else(|| format!("{name} isn't running"))?;
    signal_group(pid, signal);
    if matches!(signal, libc::SIGSTOP | libc::SIGCONT) {
        return Ok(());
    }
    let mut until = Instant::now() + Duration::from_secs(20);
    let mut killed = signal == libc::SIGKILL;
    while group_left(pid) {
        if Instant::now() > until {
            if killed {
                return Err(format!("{name}'s group is left after a KILL"));
            }
            signal_group(pid, libc::SIGKILL);
            killed = true;
            until = Instant::now() + Duration::from_secs(10);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(run.pid_file(name));
    Ok(())
}

/// Sends `signal` to each of `pids`, processes of a group the supervisor started (a VOS replica, a provider's
/// process), and not to the rest of their group. For a signal that ends them, waits until each has ended or waits to be
/// reaped by its parent (a `TERM` not obeyed within 20 s is followed by a `KILL`). `what` names them in a failure.
pub fn signal_each(pids: &[u32], signal: libc::c_int, what: &str) -> Result<(), Failed> {
    let send = |signal: libc::c_int| {
        for pid in pids {
            if let Ok(id) = libc::pid_t::try_from(*pid) {
                // SAFETY: plain integer arguments; a positive pid names the one process.
                unsafe { libc::kill(id, signal) };
            }
        }
    };
    send(signal);
    if matches!(signal, libc::SIGSTOP | libc::SIGCONT) {
        return Ok(());
    }
    let left = || pids.iter().any(|pid| alive(*pid));
    let mut until = Instant::now() + Duration::from_secs(20);
    let mut killed = signal == libc::SIGKILL;
    while left() {
        if Instant::now() > until {
            if killed {
                return Err(format!("{what} is left after a KILL"));
            }
            send(libc::SIGKILL);
            killed = true;
            until = Instant::now() + Duration::from_secs(10);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Whether `pid` runs: it is there and hasn't ended waiting to be reaped.
fn alive(pid: u32) -> bool {
    libc::pid_t::try_from(pid)
        // SAFETY: plain integer arguments.
        .is_ok_and(|id| unsafe { libc::kill(id, 0) } == 0)
        && !zombie(pid)
}

/// Process `pid`'s parent, as `ps` gives it, where it is there.
pub fn parent(pid: u32) -> Option<u32> {
    let out = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Every process of the group `pid` leads, by `ps`.
pub fn members(pid: u32) -> Vec<u32> {
    let Ok(out) = Command::new("ps").args(["-A", "-o", "pid=,pgid="]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let member: u32 = fields.next()?.parse().ok()?;
            let group: u32 = fields.next()?.parse().ok()?;
            (group == pid).then_some(member)
        })
        .collect()
}

/// Process `pid`'s command line, as `ps` gives it, or empty where it has ended.
pub fn command(pid: u32) -> String {
    Command::new("ps")
        .args(["-o", "args=", "-p", &pid.to_string()])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default()
}
