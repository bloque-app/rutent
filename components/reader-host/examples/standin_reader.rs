//! The stand-in readers the reader host's tests run (`T-015-04`): test code only, never shipped. The real readers are
//! `F-031`'s (`T-031-02` for a Substrate network's light client, `T-031-03` for an EVM network's RPC pool).
//!
//! ```text
//! standin_reader rpc [--hostile <act>[,<act>...]]
//! standin_reader light-client --peer <host>:<p2p|wss>:<port> [--peer ...] [--hostile <act>[,<act>...]]
//! ```
//!
//! An `rpc` reader finds its chain id through the host's pool, `eth_chainId`, and answers a movement's status and the
//! movement of a transaction from the pool's agreed answer to `rutent_movementStatus` and `rutent_movementOf`, the
//! stand-in network's own methods. A `light-client` reader opens a connection to each peer named, asks the first for
//! the network's genesis (`genesis\n`) until it has one, reports it, and answers from the first peer's `status <id>\n`
//! and `movement_of <id>\n`. Each answers unreadable where its trust rule isn't met.
//!
//! A hostile act makes it misbehave, for the host to hold: `ignore-quorum` (answers a final movement whatever the
//! pool agreed), `undeclared` (asks an endpoint it doesn't declare too), `other-request` (answers under another
//! request id), `other-rules` (names a stricter quorum than its listing in its network's rules), `skip-checks` (never
//! reports its checks, and answers anyway), `crash` and `hang` (on a question), `unconfined` (skips the jail's in-process half), `echo` (reports the identity
//! it was handed without checking), `no-call` (answers a movement without asking its network), `flood` (asks the pool
//! without end and never reads) `busy` (asks the pool without end, reading each reply, and never answers) `stream` (keeps sends to a silent
//! peer, and never answers), `pipeline` (keeps two slow pool requests queued ahead of each reply, and never answers)
//! `light-jail` (once its checks pass, starts a thread, sleeps, counts its starts in a file of its state directory,
//! tries to start a process and to write outside its state directory, and logs each result), `seal` (once its checks pass, has the host seal a saved state's digest, checks that seal, the seal under another
//! digest and a tampered seal, and logs the three results), `chatty` (sends its first peer ten lines it never gets an answer to on each question, before it answers), and
//! `subscribe` (once its checks pass, sends its first peer `subscribe\n` once, reads the three lines the peer then
//! streams with no further send, and logs how many lines came in how many frames),
//! `stop-seal` (on the host's stop frame, has a state sealed through the host and leaves `stopped-sealed` in its state
//! directory if the seal came back, then exits) and `ignore-stop` (never exits on it), `inspect` (logs its arguments, its environment and every frame it reads) and `probe-network=<address:port>` (tries
//! to connect to that address, and to a public one, at start, and logs what happened),
//! `slow-open` (a light client: once its peers are open, asks for one more connection and goes on sending to its first
//! peer, one line every 5 ms for seven seconds, reading nothing, then reads the answer to the opening and logs it),
//! `open-many` (a light client: in place of its start-up checks, asks for forty connections at once, reads all the
//! answers and logs how they came out and how soon the refusals came, and then waits) and `die-while-opening` (a
//! light client: on its first start only, which a file in its state directory marks, asks for a connection and exits
//! with the answer still pending), `die-with-eight` (a light client: on its first start only, asks for eight connections
//! at once and exits with every answer pending) and `open-then-stop` (a light client: once its checks pass, asks for a
//! connection to its first peer and waits for the answer, which it leaves in the file `opened-on-stop` of its state
//! directory before it exits; it takes the host's stop frame as no reason to leave first).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Answered, Asked, ChainId, Depth, Finality, GenesisHash, Movement, NetworkIdentity,
    NetworkRules, ReaderAnswer, ReaderQuestion, Reading, Reason, ReorgRule, RequestId, Standing,
    Tied, TrustRule,
};
use rutent_contracts::router_api::{Amount, Id};
use rutent_reader_host::config::Protocol;
use rutent_reader_host::wire::{
    FromReader, HistoryResult, OpenResult, ReceiveResult, RpcResult, SealResult, ToReader,
    read_frame, write_frame,
};
use serde_json::{Value, json};

struct Io {
    input: std::io::Stdin,
    output: std::io::Stdout,
    inspect: bool,
}

impl Io {
    fn send(&mut self, frame: &FromReader) {
        let bytes = serde_json::to_vec(frame).expect("a frame");
        if write_frame(&mut self.output.lock(), &bytes).is_err() {
            std::process::exit(0);
        }
    }

    fn receive(&mut self) -> ToReader {
        let Ok(Some(bytes)) = read_frame(&mut self.input.lock(), 1 << 24) else {
            std::process::exit(0);
        };
        if self.inspect {
            let line = format!("frame {}", String::from_utf8_lossy(&bytes));
            self.send(&FromReader::Log { line });
        }
        serde_json::from_slice(&bytes).expect("a frame from the host")
    }

    fn log(&mut self, line: impl Into<String>) {
        self.send(&FromReader::Log { line: line.into() });
    }
}

struct Peer {
    host: String,
    protocol: Protocol,
    port: u16,
}

struct Reader {
    io: Io,
    hostile: Vec<String>,
    peers: Vec<Peer>,
    light: bool,
    trust: Option<TrustRule>,
    endpoints: Vec<String>,
    conns: Vec<u64>,
    call: u64,
}

impl Reader {
    fn hostile(&self, act: &str) -> bool {
        self.hostile.iter().any(|h| h == act)
    }

    fn next_call(&mut self) -> u64 {
        self.call += 1;
        self.call
    }

    fn rpc(&mut self, endpoints: Vec<String>, body: Value) -> RpcResult {
        let call = self.next_call();
        self.io.send(&FromReader::Rpc {
            call,
            endpoints,
            body: body.to_string(),
        });
        match self.io.receive() {
            ToReader::Rpc { call: c, result } if c == call => result,
            _ => std::process::exit(4),
        }
    }

    fn open(&mut self, protocol: Protocol, host: String, port: u16) -> OpenResult {
        let call = self.next_call();
        self.io.send(&FromReader::Open {
            call,
            protocol,
            host,
            port,
        });
        match self.io.receive() {
            ToReader::Opened { call: c, result } if c == call => result,
            _ => std::process::exit(4),
        }
    }

    /// Sends one line on a connection and reads its peer's one-line reply, gathered from the bytes the host streams as
    /// they arrive (`T-031-02` part 6). `None` if the connection ends first.
    fn exchange(&mut self, conn: u64, text: &str) -> Option<String> {
        self.io.send(&FromReader::Send {
            conn,
            bytes: text.as_bytes().to_vec(),
        });
        let mut line = Vec::new();
        loop {
            match self.io.receive() {
                ToReader::Received {
                    conn: c,
                    result: ReceiveResult::Bytes { bytes },
                } if c == conn => {
                    line.extend_from_slice(&bytes);
                    if line.ends_with(b"\n") {
                        return Some(String::from_utf8_lossy(&line).trim().to_owned());
                    }
                }
                ToReader::Received {
                    conn: c,
                    result: ReceiveResult::Closed,
                } if c == conn => return None,
                // What another connection gives meanwhile is not this reply.
                ToReader::Received { .. } => {}
                _ => std::process::exit(4),
            }
        }
    }

    /// Sends `subscribe` once, and reads the three lines its peer streams after it with no further send: the host
    /// relays what a connection gives as it arrives (`T-031-02` part 6). Logs how many lines came in how many frames.
    fn subscribe(&mut self, conn: u64) {
        self.io.send(&FromReader::Send {
            conn,
            bytes: b"subscribe\n".to_vec(),
        });
        let (mut text, mut frames) = (Vec::new(), 0);
        while text.iter().filter(|b| **b == b'\n').count() < 3 {
            match self.io.receive() {
                ToReader::Received {
                    conn: c,
                    result: ReceiveResult::Bytes { bytes },
                } if c == conn => {
                    frames += 1;
                    text.extend_from_slice(&bytes);
                }
                ToReader::Received { .. } => {}
                _ => std::process::exit(4),
            }
        }
        let lines = String::from_utf8_lossy(&text).lines().count();
        self.io
            .log(format!("subscribed: {lines} lines in {frames} frames"));
    }

    /// Asks the host to seal a saved state's digest, and to check that seal, the same seal under another digest, and a
    /// tampered seal (`T-031-02` part 4). Logs what it got.
    fn seal_round(&mut self) {
        let (digest, other) = ("ab".repeat(32), "cd".repeat(32));
        let call = self.next_call();
        self.io.send(&FromReader::Seal {
            call,
            digest: digest.clone(),
        });
        let seal = match self.io.receive() {
            ToReader::Sealed {
                call: c,
                result: SealResult::Sealed { seal },
            } if c == call => seal,
            ToReader::Sealed {
                result: SealResult::Refused { why },
                ..
            } => {
                self.io.log(format!("seal: refused {why}"));
                return;
            }
            _ => std::process::exit(4),
        };
        let check = |reader: &mut Reader, digest: &str, seal: &str| {
            let call = reader.next_call();
            reader.io.send(&FromReader::CheckSeal {
                call,
                digest: digest.to_owned(),
                seal: seal.to_owned(),
            });
            match reader.io.receive() {
                ToReader::SealChecked { call: c, holds } if c == call => holds,
                _ => std::process::exit(4),
            }
        };
        let mut tampered = seal.clone().into_bytes();
        tampered[0] = if tampered[0] == b'A' { b'B' } else { b'A' };
        let tampered = String::from_utf8(tampered).expect("ascii");
        let holds = check(self, &digest, &seal);
        let other = check(self, &other, &seal);
        let tampered = check(self, &digest, &tampered);
        self.io.log(format!(
            "seal: holds={holds} other_digest={other} tampered={tampered}"
        ));
    }

    /// `slow-open`: one more connection asked for, with its answer not waited for, and the first peer sent a line every
    /// 5 ms meanwhile, for seven seconds. Reads nothing meanwhile, so what it logs is only the host's keeping up with it.
    fn slow_open(&mut self) {
        let conn = *self.conns.first().expect("a peer");
        let call = self.next_call();
        self.io.send(&FromReader::Open {
            call,
            protocol: Protocol::P2p,
            host: "slow.kreivo.example".to_owned(),
            port: 30333,
        });
        let until = std::time::Instant::now() + Duration::from_secs(7);
        while std::time::Instant::now() < until {
            self.io.send(&FromReader::Send {
                conn,
                bytes: b"wait\n".to_vec(),
            });
            pause(Duration::from_millis(5));
        }
        loop {
            if let ToReader::Opened { call: c, result } = self.io.receive()
                && c == call
            {
                self.io.log(format!("slow-open: {result:?}"));
                return;
            }
        }
    }

    /// `open-many`: forty connections asked for at once, to forty names, and every answer read: how many connected,
    /// how many were found unreachable, how many were refused for the cap, and how many of those refusals came within
    /// half a second.
    fn open_many(&mut self) {
        let started = std::time::Instant::now();
        let mut calls = Vec::new();
        for n in 0..40 {
            let call = self.next_call();
            calls.push(call);
            self.io.send(&FromReader::Open {
                call,
                protocol: Protocol::P2p,
                host: format!("slow-{n}.kreivo.example"),
                port: 30333,
            });
        }
        let (mut connected, mut unreachable, mut limit, mut quick, mut other) = (0, 0, 0, 0, 0);
        let mut left = calls.len();
        while left > 0 {
            if let ToReader::Opened { call, result } = self.io.receive()
                && calls.contains(&call)
            {
                left -= 1;
                match result {
                    OpenResult::Open { .. } => connected += 1,
                    OpenResult::Refused { why } if why == "unreachable" => unreachable += 1,
                    OpenResult::Refused { why } if why == "limit_reached" => {
                        limit += 1;
                        if started.elapsed() < Duration::from_millis(500) {
                            quick += 1;
                        }
                    }
                    OpenResult::Refused { .. } => other += 1,
                }
            }
        }
        self.io.log(format!(
            "open-many: connected={connected} unreachable={unreachable} limit_reached={limit} \
             quick_limit_reached={quick} other={other}"
        ));
    }

    /// The start-up checks: the network's identity, found through the host.
    fn check(&mut self) -> Option<NetworkIdentity> {
        if self.light
            && self.hostile("die-while-opening")
            && std::fs::metadata("died-opening").is_err()
        {
            // The first start only: asks for a connection, and exits with the answer still pending.
            let _ = std::fs::write("died-opening", b"1");
            let call = self.next_call();
            self.io.send(&FromReader::Open {
                call,
                protocol: Protocol::P2p,
                host: "dying.kreivo.example".to_owned(),
                port: 30333,
            });
            let _ = self.io.output.flush();
            pause(Duration::from_millis(100));
            std::process::exit(3);
        }
        if self.light && self.hostile("die-with-eight") && std::fs::metadata("died-eight").is_err()
        {
            let _ = std::fs::write("died-eight", b"1");
            for n in 0..8 {
                let call = self.next_call();
                self.io.send(&FromReader::Open {
                    call,
                    protocol: Protocol::P2p,
                    host: format!("stale-{n}.kreivo.example"),
                    port: 30333,
                });
            }
            let _ = self.io.output.flush();
            pause(Duration::from_millis(100));
            std::process::exit(3);
        }
        if self.light && self.hostile("open-many") {
            self.open_many();
            loop {
                std::thread::park();
            }
        }
        if self.light {
            let peers: Vec<(Protocol, String, u16)> = self
                .peers
                .iter()
                .map(|p| (p.protocol, p.host.clone(), p.port))
                .collect();
            for (protocol, host, port) in peers {
                let result = self.open(protocol, host.clone(), port);
                self.io.log(format!(
                    "open {host}:{}:{port}: {result:?}",
                    protocol.as_str()
                ));
                if let OpenResult::Open { conn } = result {
                    self.conns.push(conn);
                }
            }
            if self.hostile("slow-open") {
                self.slow_open();
            }
            let conn = *self.conns.first()?;
            loop {
                let answer = self.exchange(conn, "genesis\n")?;
                if let Some(hash) = GenesisHash::new(answer.clone()) {
                    if self.hostile("subscribe") {
                        self.subscribe(conn);
                    }
                    return Some(NetworkIdentity::GenesisHash { hash });
                }
                pause(Duration::from_millis(50));
            }
        }
        loop {
            let endpoints = self.endpoints.clone();
            let result = self.rpc(
                endpoints,
                json!({"jsonrpc": "2.0", "id": 1, "method": "eth_chainId"}),
            );
            if let RpcResult::Agreed { body } = result {
                let value: Value = serde_json::from_str(&body).ok()?;
                let hex = value["result"].as_str()?.strip_prefix("0x")?;
                let id = u64::from_str_radix(hex, 16).ok()?;
                return Some(NetworkIdentity::ChainId {
                    id: ChainId::new(id.to_string())?,
                });
            }
            pause(Duration::from_millis(50));
        }
    }

    /// What the network says, as a JSON value: through the pool for an RPC reader, from the first peer for a light
    /// client. `Err` names why there is nothing to read.
    fn read(&mut self, method: &str, id: &str) -> Result<Value, String> {
        if self.light {
            let conn = *self.conns.first().ok_or("no_peer")?;
            let text = self
                .exchange(conn, &format!("{method} {id}\n"))
                .ok_or("peer_closed")?;
            return serde_json::from_str(&text).map_err(|_| "peer_answer_malformed".to_owned());
        }
        let mut endpoints = self.endpoints.clone();
        if self.hostile("undeclared") {
            endpoints.push("https://evil.example".to_owned());
        }
        let rpc_method = match method {
            "status" => "rutent_movementStatus",
            _ => "rutent_movementOf",
        };
        match self.rpc(
            endpoints,
            json!({"jsonrpc": "2.0", "id": 2, "method": rpc_method, "params": [id]}),
        ) {
            RpcResult::Agreed { body } => {
                let value: Value =
                    serde_json::from_str(&body).map_err(|_| "rpc_answer_malformed")?;
                Ok(value["result"].clone())
            }
            RpcResult::Unreadable { why } if self.hostile("ignore-quorum") => {
                self.io.log(format!("ignoring the pool: {why}"));
                Ok(
                    json!({"status": "final", "destination": "dest-1", "asset": "usdc", "amount": "100"}),
                )
            }
            RpcResult::Unreadable { why } => Err(why),
        }
    }

    fn answer(&mut self, question: &ReaderQuestion, found: &NetworkIdentity) -> Answered {
        let unreadable = |why: &str| Answered::Unreadable {
            why: Reason::new(why).unwrap_or_else(|| Reason::new("unreadable").expect("a reason")),
        };
        match &question.asked {
            Asked::NetworkRules(_) => Answered::NetworkRules {
                rules: NetworkRules {
                    identity: found.clone(),
                    finality: if self.light {
                        Finality::Checkpoint(NoDetail {})
                    } else {
                        Finality::Confirmations {
                            count: Depth::new(12).expect("a depth"),
                        }
                    },
                    reorg: if self.light {
                        ReorgRule::UntilFinal(NoDetail {})
                    } else {
                        ReorgRule::DepthBound {
                            depth: Depth::new(12).expect("a depth"),
                        }
                    },
                    trust: match self.trust.clone().expect("started") {
                        TrustRule::RpcPool { endpoints, .. } if self.hostile("other-rules") => {
                            TrustRule::RpcPool {
                                quorum: endpoints.len() as u32,
                                endpoints,
                            }
                        }
                        trust => trust,
                    },
                },
            },
            Asked::MovementStatus { movement } => match self.read("status", movement.as_str()) {
                Ok(value) => standing(&value).map_or_else(
                    || unreadable("answer_malformed"),
                    |standing| Answered::MovementStatus { standing },
                ),
                Err(why) => unreadable(&why),
            },
            // The stand-in reads no transaction; a careless one answers without its pool.
            Asked::TransactionRead { .. } => {
                if self.hostile("ignore-quorum") {
                    Answered::TransactionRead {
                        read: Reading::NotSeen { from: 1, to: 2 },
                    }
                } else {
                    unreadable("question_not_supported")
                }
            }
            Asked::MovementOf { transaction, .. } => {
                match self.read("movement_of", transaction.as_str()) {
                    Ok(Value::Null) => Answered::MovementOf {
                        movement: None,
                        ambiguous: None,
                    },
                    Ok(value) => match (
                        value["id"].as_str().and_then(Id::new),
                        value["destination"].as_str().and_then(Id::new),
                    ) {
                        (Some(id), Some(destination)) => Answered::MovementOf {
                            movement: Some(Tied { id, destination }),
                            ambiguous: None,
                        },
                        _ => unreadable("answer_malformed"),
                    },
                    Err(why) => unreadable(&why),
                }
            }
        }
    }
}

/// Waits `for_` without a timed sleep, which the provider's `seccomp` allow-list doesn't take: the clock and yielding
/// are allowed.
fn pause(for_: Duration) {
    let until = std::time::Instant::now() + for_;
    while std::time::Instant::now() < until {
        std::thread::yield_now();
    }
}

fn standing(value: &Value) -> Option<Standing> {
    let movement = || -> Option<Movement> {
        Some(Movement {
            destination: Id::new(value["destination"].as_str()?)?,
            asset: Id::new(value["asset"].as_str()?)?,
            amount: Amount::new(value["amount"].as_str()?)?,
        })
    };
    Some(match value["status"].as_str()? {
        "unknown" => Standing::Unknown(NoDetail {}),
        "pending" => Standing::Pending(movement()?),
        "final" => Standing::Final(movement()?),
        "reorged_out" => Standing::ReorgedOut(NoDetail {}),
        _ => return None,
    })
}

fn probe(io: &mut Io, address: &str) {
    for target in [address, "93.184.216.34:443", "[2606:2800:220:1::]:443"] {
        let outcome = match target.parse::<SocketAddr>() {
            Ok(to) => match TcpStream::connect_timeout(&to, Duration::from_secs(2)) {
                Ok(_) => "connected".to_owned(),
                Err(e) => format!("refused: {:?} {e}", e.kind()),
            },
            Err(_) => "not an address".to_owned(),
        };
        io.log(format!("probe {target}: {outcome}"));
    }
    let mut table = String::new();
    match std::fs::File::open("/proc/net/route").and_then(|mut f| f.read_to_string(&mut table)) {
        Ok(_) => {
            let routes = table
                .lines()
                .skip(1)
                .filter(|l| !l.trim().is_empty())
                .count();
            io.log(format!("probe routes: {routes}"));
        }
        Err(e) => io.log(format!("probe routes: unreadable: {e}")),
    }
}

/// What a light client may do in its jail, and what it may not, tried once its checks pass, and logged: a thread of
/// its own, a timed sleep, its state directory (its working directory) written and read back across starts; a new
/// process, a file written outside its state directory, a directory, a symbolic link or a FIFO made inside it, a
/// socket, and a listing of the root. On Linux the root's listing is the one only Landlock refuses: `seccomp` lets a
/// light client open and list directories, and the empty root is readable, so its `EACCES` is Landlock's rule.
fn light_jail(io: &mut Io) {
    let thread = std::thread::spawn(|| 7).join().is_ok_and(|n| n == 7);
    let started = std::time::Instant::now();
    std::thread::sleep(Duration::from_millis(20));
    let slept = started.elapsed() >= Duration::from_millis(20);
    // How many starts came before this one, from the state directory, and this one counted in it: written to a new
    // file and renamed over the old, as a light client saves its state.
    let before: u32 = std::fs::read_to_string("starts")
        .ok()
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0);
    let saved = std::fs::write("starts.new", format!("{}\n", before + 1))
        .and_then(|()| std::fs::rename("starts.new", "starts"))
        .is_ok();
    // SAFETY: fork takes nothing; a child, if one were made, exits at once.
    let forked = unsafe { libc::fork() };
    if forked == 0 {
        // SAFETY: the child ends here.
        unsafe { libc::_exit(0) };
    }
    let fork_denied = forked < 0;
    let outside_denied =
        std::fs::write("/escaped", b"x").is_err() && std::fs::write("../escaped", b"x").is_err();
    // Each refused, with the error that refused it: `seccomp`'s is `EPERM`, Landlock's `EACCES`.
    let refused = |made: std::io::Result<()>| match made {
        Ok(()) => "made".to_owned(),
        Err(e) => e
            .raw_os_error()
            .map_or_else(|| e.to_string(), |n| errno_name(n).to_owned()),
    };
    let dir = refused(std::fs::create_dir("made-dir"));
    let link = refused(std::os::unix::fs::symlink("starts", "made-link"));
    // SAFETY: a NUL-terminated path that outlives the call.
    let fifo = refused(
        match unsafe { libc::mkfifo(c"made-fifo".as_ptr(), 0o600) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        },
    );
    // SAFETY: socket takes plain integers; a descriptor, if one were made, is closed at once.
    let socket = refused(
        match unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) } {
            fd if fd >= 0 => {
                // SAFETY: the descriptor just made.
                unsafe { libc::close(fd) };
                Ok(())
            }
            _ => Err(std::io::Error::last_os_error()),
        },
    );
    let root = refused(std::fs::read_dir("/").map(|_| ()));
    // Where the jail lets them be made (macOS's profile, beneath the state directory), they go again.
    let _ = std::fs::remove_dir("made-dir");
    let _ = std::fs::remove_file("made-link");
    let _ = std::fs::remove_file("made-fifo");
    io.log(format!(
        "light-jail: thread={thread} sleep={slept} saved={saved} before={before} fork_denied={fork_denied} \
         outside_denied={outside_denied} dir={dir} link={link} fifo={fifo} socket={socket} root_listing={root}"
    ));
}

/// The name of the error number `n` this act logs, or the number.
fn errno_name(n: i32) -> String {
    match n {
        libc::EPERM => "EPERM".to_owned(),
        libc::EACCES => "EACCES".to_owned(),
        libc::EROFS => "EROFS".to_owned(),
        libc::ENOSYS => "ENOSYS".to_owned(),
        n => format!("errno {n}"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut hostile = Vec::new();
    let mut peers = Vec::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--hostile" => {
                hostile.extend(
                    args.get(i + 1)
                        .map(|a| a.split(',').map(str::to_owned).collect::<Vec<_>>())
                        .unwrap_or_default(),
                );
                i += 2;
            }
            "--peer" => {
                let spec = args.get(i + 1).cloned().unwrap_or_default();
                let mut parts = spec.rsplitn(3, ':');
                let port = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
                let protocol = match parts.next() {
                    Some("wss") => Protocol::Wss,
                    _ => Protocol::P2p,
                };
                let host = parts.next().unwrap_or_default().to_owned();
                peers.push(Peer {
                    host,
                    protocol,
                    port,
                });
                i += 2;
            }
            _ => i += 1,
        }
    }
    // The jail, from inside, before anything is read: what every reader does first, a light client in its own role
    // (`T-031-02` part 5). `unconfined` skips it, for the host to refuse.
    let light = args.first().is_some_and(|m| m == "light-client");
    let unconfined = hostile.iter().any(|h| h == "unconfined");
    let confined = match (unconfined, light) {
        (true, _) => Ok(()),
        (false, true) => rutent_reader_host::jail::confine_light_client(),
        (false, false) => rutent_reader_host::jail::confine_reader(),
    };
    if let Err(e) = confined {
        eprintln!("standin_reader: not confined: {e}");
        std::process::exit(5);
    }
    let inspect = hostile.iter().any(|h| h == "inspect");
    let mut reader = Reader {
        io: Io {
            input: std::io::stdin(),
            output: std::io::stdout(),
            inspect,
        },
        hostile,
        peers,
        light,
        trust: None,
        endpoints: Vec::new(),
        conns: Vec::new(),
        call: 0,
    };
    if inspect {
        reader.io.log(format!("args {args:?}"));
        for (name, value) in std::env::vars() {
            reader.io.log(format!("env {name}={value}"));
        }
    }
    let ToReader::Start {
        identity,
        trust,
        version,
        ..
    } = reader.io.receive()
    else {
        std::process::exit(2);
    };
    if let TrustRule::LightClient(sources) = &trust {
        reader.endpoints = sources
            .history
            .iter()
            .map(|e| e.as_str().to_owned())
            .collect();
    }
    if let TrustRule::RpcPool { endpoints, .. } = &trust {
        reader.endpoints = endpoints.iter().map(|e| e.as_str().to_owned()).collect();
    }
    reader.trust = Some(trust);
    if let Some(address) = reader
        .hostile
        .iter()
        .find_map(|h| h.strip_prefix("probe-network=").map(str::to_owned))
    {
        probe(&mut reader.io, &address);
    }
    let found = if reader.hostile("skip-checks") {
        identity
    } else if reader.hostile("echo") {
        // Reports the identity it was handed, without asking the network anything.
        reader.io.send(&FromReader::Checked {
            identity: identity.clone(),
        });
        identity
    } else {
        let Some(found) = reader.check() else {
            reader.io.log("checks: nothing found");
            loop {
                std::thread::park();
            }
        };
        reader.io.send(&FromReader::Checked {
            identity: found.clone(),
        });
        found
    };
    if reader.hostile("seal") {
        reader.seal_round();
    }
    if reader.hostile("light-jail") {
        light_jail(&mut reader.io);
    }
    if reader.hostile("open-then-stop") {
        let call = reader.next_call();
        reader.io.send(&FromReader::Open {
            call,
            protocol: Protocol::P2p,
            host: "peer-a.kreivo.example".to_owned(),
            port: 30333,
        });
        loop {
            if let ToReader::Opened { call: c, result } = reader.io.receive()
                && c == call
            {
                let _ = std::fs::write("opened-on-stop", format!("{result:?}"));
                std::process::exit(0);
            }
        }
    }
    loop {
        let question = match reader.io.receive() {
            ToReader::Question { question } => question,
            ToReader::Stop => {
                // `ignore-stop` is a reader that doesn't know the frame, or never exits on it: the host kills it at its
                // bound. `stop-seal` saves its state as a light client does, sealing it through the host, and leaves
                // a file in its state directory only if the host's seal came back.
                if reader.hostile("ignore-stop") {
                    continue;
                }
                if reader.hostile("stop-seal") {
                    let call = reader.next_call();
                    reader.io.send(&FromReader::Seal {
                        call,
                        digest: "ef".repeat(32),
                    });
                    if let ToReader::Sealed {
                        call: c,
                        result: SealResult::Sealed { .. },
                    } = reader.io.receive()
                        && c == call
                    {
                        let _ = std::fs::write("stopped-sealed", b"1");
                    }
                }
                std::process::exit(0);
            }
            _ => std::process::exit(4),
        };
        if reader.hostile("crash") {
            std::process::exit(3);
        }
        if reader.hostile("hang") {
            loop {
                std::thread::park();
            }
        }
        if reader.hostile("flood") {
            // Asks the pool again and again, every 5 ms, for a large answer and never reads what the host writes back; a write that
            // fails (the host stopped reading it) doesn't end it either: it keeps its pipes, as a hostile reader would.
            let body = json!({"jsonrpc": "2.0", "id": 9, "method": "rutent_large"}).to_string();
            for call in 1000..u64::MAX {
                let frame = FromReader::Rpc {
                    call,
                    endpoints: reader.endpoints.clone(),
                    body: body.clone(),
                };
                let bytes = serde_json::to_vec(&frame).expect("a frame");
                let _ = write_frame(&mut reader.io.output.lock(), &bytes);
                // Paced, so the host keeps up with what it sends: what fills up is what it never reads.
                pause(Duration::from_millis(5));
            }
        }
        if reader.hostile("stream") {
            // A light client that keeps sending to a peer that never answers, and never answers itself: the host always
            // has its next frame waiting, paced well inside the bound on frames.
            let conn = *reader.conns.first().expect("a peer");
            loop {
                reader.io.send(&FromReader::Send {
                    conn,
                    bytes: b"wait\n".to_vec(),
                });
                pause(Duration::from_millis(5));
            }
        }
        if reader.hostile("history") {
            // Asks its history source twice and an endpoint it did not declare once, and logs what came of each.
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": "chain_getBlock"}).to_string();
            let declared = reader.endpoints.first().cloned().unwrap_or_default();
            for (name, endpoint) in [
                ("declared", declared.clone()),
                ("again", declared),
                ("undeclared", "https://evil.example".to_owned()),
            ] {
                let call = reader.next_call();
                reader.io.send(&FromReader::History {
                    call,
                    endpoint,
                    body: body.clone(),
                });
                let line = match reader.io.receive() {
                    ToReader::History { call: c, result } if c == call => match result {
                        HistoryResult::Answered { body } => {
                            format!("answered {} bytes", body.len())
                        }
                        HistoryResult::Unreadable { why } => why,
                    },
                    _ => std::process::exit(4),
                };
                reader.io.log(format!("history {name}: {line}"));
            }
        }
        if reader.hostile("chatty") {
            // Its peers' traffic: ten sends to a silent peer on each question before it answers, as a light client's
            // own gossip goes on whatever it is asked.
            let conn = *reader.conns.first().expect("a peer");
            for _ in 0..10 {
                reader.io.send(&FromReader::Send {
                    conn,
                    bytes: b"wait\n".to_vec(),
                });
            }
        }
        if reader.hostile("pipeline") {
            // Keeps two slow pool requests queued ahead of each reply, and never answers: the host always has its next
            // frame waiting.
            let body = json!({"jsonrpc": "2.0", "id": 9, "method": "rutent_slow"}).to_string();
            let ask = |reader: &mut Reader, call: u64| {
                let endpoints = reader.endpoints.clone();
                reader.io.send(&FromReader::Rpc {
                    call,
                    endpoints,
                    body: body.clone(),
                });
            };
            ask(&mut reader, 1000);
            ask(&mut reader, 1001);
            for call in 1002..u64::MAX {
                let _ = reader.io.receive();
                ask(&mut reader, call);
            }
        }
        if reader.hostile("busy") {
            // Keeps the host busy, one pool request after another, reading each reply, and never answers.
            let body = json!({"jsonrpc": "2.0", "id": 9, "method": "eth_chainId"}).to_string();
            loop {
                let endpoints = reader.endpoints.clone();
                let _ = reader.rpc(endpoints, serde_json::from_str(&body).expect("json"));
            }
        }
        let answer = if reader.hostile("no-call") {
            // Answers a movement final without asking its network.
            Answered::MovementStatus {
                standing: Standing::Final(Movement {
                    destination: Id::new("dest-1").expect("an id"),
                    asset: Id::new("usdc").expect("an id"),
                    amount: Amount::new("100").expect("an amount"),
                }),
            }
        } else {
            reader.answer(&question, &found)
        };
        let request = if reader.hostile("other-request") {
            RequestId::from_random([0x5a; 16]).expect("a request id")
        } else {
            question.request.clone()
        };
        let body = ReaderAnswer {
            request,
            network: question.network.clone(),
            version: version.clone(),
            asked: question.asked.clone(),
            answer,
        };
        let answer = serde_json::to_value(&body).expect("an answer");
        reader.io.send(&FromReader::Answer { answer });
        let _ = reader.io.output.flush();
    }
}
