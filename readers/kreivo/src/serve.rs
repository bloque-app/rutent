//! The reader's serving loop (`T-031-02` part 7): what the binary does on the host's wire, over any input and output
//! so it is tested without a process.
//!
//! The host's first frame is `Start`. The reader then checks, before it answers anything: that its pinned specs are
//! the ones compiled in and not stale, that it is told to read Kreivo by a light client, and (through [`Node`]) that
//! the chain its client reached has Kreivo's genesis and the pinned metadata. Passing, it tells the host the identity
//! it found ([`FromReader::Checked`]); failing, it logs why and stays up **refusing**: every question is answered
//! unreadable with the failed check's label, which settles nothing and grades nothing down (ADR-0007 as amended).
//!
//! Once checked it answers `network_rules`, and `movement_status` and `movement_of` from the finalised blocks it reads
//! ([`crate::read`]); what it can't stand behind it answers unreadable, with a label, never a guess.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Answered, Asked, Finality, GenesisHash, NetworkIdentity, NetworkRules, ReaderAnswer,
    ReaderQuestion, Reason, ReorgRule, TrustRule,
};
use rutent_reader_host::wire::{FromReader, ToReader, read_frame};

use crate::events::Layout;
use crate::link::{Link, Queue, spawn_dispatch};
use crate::pins::{self, METADATA, PINS};
use crate::read::{BUDGET, Chain, HeadState, IDLE_READ_TIME, WINDOW};
use crate::startup::{self, Expected, Node, Refusal};
use crate::state::{self, Sealer};

/// The longest frame the host may send before the reader's link takes over.
const MAX_FIRST_FRAME: usize = 1 << 20;

/// The spec file whose pin names Kreivo's genesis.
const KREIVO_FILE: &str = "kreivo-light.json";

/// How often the reader saves its peers and runtime hint while it serves.
pub const SAVE_EVERY: Duration = Duration::from_secs(3600);

/// How often the reader reads new finalised blocks while idle: about every block or two (six seconds a block), for the
/// 1 s an idle refresh may run, so what it reads outpaces the chain at a light client's pace of a few blocks a second.
pub const REFRESH_EVERY: Duration = Duration::from_secs(8);

/// What the reader is run with, beyond what the host tells it.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The clock in seconds since the epoch, `None` if it couldn't be read.
    pub now: Option<i64>,
    /// Where the saved state lives (the reader's own directory, `state.rs`); `None` saves nothing.
    pub state_dir: Option<PathBuf>,
    /// How often the state is saved while serving.
    pub save_every: Duration,
    /// How often the window of finalised blocks is brought up to date while no question is asked, so a long pause never
    /// leaves it further behind than one refresh reads.
    pub refresh_every: Duration,
    /// Whether the reader answers the network's rules only while its verified finalised head is moving
    /// ([`crate::read::HEAD_FRESH_FOR`]): refused `head_unverified` or `head_stale` otherwise. The binary turns it on.
    pub head_gate: bool,
}

impl Settings {
    /// Settings with the given clock, no saved state and the usual interval.
    pub fn new(now: Option<i64>) -> Self {
        Settings {
            now,
            state_dir: None,
            save_every: SAVE_EVERY,
            refresh_every: REFRESH_EVERY,
            head_gate: false,
        }
    }
}

/// The host's sealing of a state's digest, asked over the link.
pub struct LinkSealer(pub Arc<Link>);

impl Sealer for LinkSealer {
    fn seal(&self, digest: &str) -> Result<String, String> {
        futures_lite::future::block_on(self.0.seal(digest))
    }
    fn check(&self, digest: &str, seal: &str) -> bool {
        futures_lite::future::block_on(self.0.check_seal(digest, seal))
    }
}

/// The saved state in `dir`, as the light client takes it at start: what is there if the host's seal holds and it is of
/// Kreivo's genesis, else empty (the client then starts from the pinned checkpoint), with the reason logged. It never
/// trusts a saved state that the host did not seal.
pub fn saved_state(link: &Arc<Link>, dir: &Path) -> String {
    let genesis = pins::parse(PINS).ok().and_then(|all| {
        pins::pin_of(&all, KREIVO_FILE)
            .ok()
            .map(|p| p.genesis_hash.clone())
    });
    let Some(genesis) = genesis else {
        return String::new();
    };
    match state::load(dir, &genesis, &LinkSealer(link.clone())) {
        Ok(content) => content,
        Err(discard) => {
            link.log(format!("no saved state used: {}", discard.label()));
            String::new()
        }
    }
}

/// What the host told the reader at the start.
pub struct Start {
    /// The reader's name on the host.
    pub reader: rutent_contracts::router_api::Id,
    /// The network it reads.
    pub network: rutent_contracts::router_api::Id,
    /// Its version.
    pub version: rutent_contracts::router_api::Version,
    /// The identity the host expects.
    pub identity: NetworkIdentity,
    /// The trust rule the host expects.
    pub trust: TrustRule,
}

fn reason(label: &str) -> Reason {
    Reason::new(label).expect("a label is a valid reason")
}

/// The first failed check's label, and the line for the host's log.
fn refusal_of(refusal: &Refusal) -> (&'static str, String) {
    let label = match refusal {
        Refusal::WrongGenesis { .. } => "wrong_network",
        Refusal::WrongMetadata { .. } => "wrong_metadata",
        Refusal::Unchecked(_) => "check_failed",
    };
    (label, refusal.to_string())
}

/// The checks that need no node: the host's start against what the reader is. `now` is seconds since the epoch, or
/// `None` where the clock couldn't be read.
fn precheck(start: &Start, now: Option<i64>) -> Result<Expected, (&'static str, String)> {
    let pins = pins::parse(PINS).map_err(|e| ("pins_invalid", e.to_string()))?;
    pins::verify_compiled_in().map_err(|e| ("pins_invalid", e.to_string()))?;
    // A clock that can't be read is a refusal, never a pass: the checkpoint's age can't be told without it.
    let now = now.ok_or((
        "clock_unreadable",
        "the system clock could not be read".to_owned(),
    ))?;
    pins::check_age(&pins, now).map_err(|e| match e {
        pins::PinError::ClockBeforeCheckpoint { .. } => ("clock_wrong", e.to_string()),
        other => ("pins_stale", other.to_string()),
    })?;
    if !matches!(start.trust, TrustRule::LightClient(_)) {
        return Err((
            "wrong_trust_rule",
            "the host's trust rule for this reader is not a light client".to_owned(),
        ));
    }
    let pin = pins::pin_of(&pins, KREIVO_FILE).map_err(|e| ("pins_invalid", e.to_string()))?;
    match &start.identity {
        NetworkIdentity::GenesisHash { hash } if hash.as_str() == pin.genesis_hash => {}
        _ => {
            return Err((
                "wrong_network",
                "the host's network identity is not Kreivo's genesis".to_owned(),
            ));
        }
    }
    let metadata = pins::parse_metadata(METADATA).map_err(|e| ("pins_invalid", e.to_string()))?;
    Ok(Expected::pinned(pin, &metadata))
}

/// The network's rules, as this reader states them: Kreivo by its genesis, final once a later checkpoint (GRANDPA's)
/// covers a movement, never undone once final, read by a light client.
fn rules(genesis: GenesisHash) -> NetworkRules {
    NetworkRules {
        identity: NetworkIdentity::GenesisHash { hash: genesis },
        finality: Finality::Checkpoint(NoDetail {}),
        reorg: ReorgRule::UntilFinal(NoDetail {}),
        trust: TrustRule::LightClient(NoDetail {}),
    }
}

/// The answer to `question` while the reader is `ready` (checked) or refusing for `why`.
fn answer_to(
    start: &Start,
    question: &ReaderQuestion,
    standing: &Result<GenesisHash, &'static str>,
    head_refusal: Option<&'static str>,
    movement: impl FnOnce(&Asked) -> Answered,
) -> ReaderAnswer {
    let answer = match (standing, &question.asked) {
        (Err(why), _) => Answered::Unreadable { why: reason(why) },
        (Ok(_), Asked::NetworkRules(_)) if head_refusal.is_some() => Answered::Unreadable {
            why: reason(head_refusal.unwrap_or("head_unverified")),
        },
        (Ok(genesis), Asked::NetworkRules(_)) => Answered::NetworkRules {
            rules: rules(genesis.clone()),
        },
        (Ok(_), asked) => movement(asked),
    };
    ReaderAnswer {
        request: question.request.clone(),
        network: start.network.clone(),
        version: start.version.clone(),
        asked: question.asked.clone(),
        answer,
    }
}

/// Serves the host on `input` and `output`. `boot` starts the light client (or a fake) once the host's start is in and
/// the link is being read; `settings` carry the clock and where the state is saved. Returns when the host's end of the
/// wire is gone, or at once with an error if the first frame is not a `Start`.
pub fn serve<N: Node>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    settings: &Settings,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    serve_inner(
        input,
        output,
        settings,
        |expected| expected,
        Queue::default(),
        boot,
    )
}

/// [`serve`] with what the reader expects of its node adjusted first: for tests only (the `test-hooks` feature).
#[cfg(feature = "test-hooks")]
pub fn serve_expecting<N: Node>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    settings: &Settings,
    adjust: impl FnOnce(Expected) -> Expected,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    serve_inner(input, output, settings, adjust, Queue::default(), boot)
}

/// [`serve`] with the bound of its queue of the host's frames, and what happens past it, chosen: for tests only (the
/// `test-hooks` feature).
#[cfg(feature = "test-hooks")]
pub fn serve_queued<N: Node>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    settings: &Settings,
    queue: Queue,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    serve_inner(input, output, settings, |expected| expected, queue, boot)
}

/// The serving loop, with what the reader expects of its node adjusted first. [`serve`] never adjusts it; only
/// `serve_expecting`, behind the `test-hooks` feature the binary never enables, does, for tests whose fake node has
/// no bytes of the real metadata to match the pin.
fn serve_inner<N: Node>(
    mut input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    settings: &Settings,
    adjust: impl FnOnce(Expected) -> Expected,
    queue: Queue,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    let first = read_frame(&mut input, MAX_FIRST_FRAME)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no start frame"))?;
    let start = match serde_json::from_slice::<ToReader>(&first).map_err(io::Error::other)? {
        ToReader::Start {
            reader,
            network,
            version,
            identity,
            trust,
            ..
        } => Start {
            reader,
            network,
            version,
            identity,
            trust,
        },
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the first frame is not a start",
            ));
        }
    };
    let link = Link::new(output);
    // Unbounded, and bounded in fact: the host hands the reader no question before it has sent `Checked`, and then one
    // at a time (`worker.rs`, "ready"), so at most one is ever queued here.
    let (questions, asked) = mpsc::channel::<ReaderQuestion>();
    // Read the host from now on: the light client's start-up checks need its frames.
    let reading = spawn_dispatch(link.clone(), input, questions, queue)?;

    let mut node = None;
    let mut chain = None;
    let standing = match precheck(&start, settings.now) {
        Err((label, line)) => {
            link.log(line);
            Err(label)
        }
        Ok(expected) => match boot(link.clone(), &start).map(|up| (up, adjust(expected))) {
            Err(why) => {
                link.log(format!("the light client did not start: {why}"));
                Err("client_failed")
            }
            Ok((mut up, expected)) => match startup::check_metadata(&mut up, &expected) {
                // The layout is built from the bytes that passed the pin, and from nothing else; one that can't be built
                // is a refusal, like any other check that fails.
                Ok(metadata) => match Layout::from_metadata(&metadata, &expected.metadata_sha256) {
                    Err(e) => {
                        link.log(format!("the pinned metadata can't be decoded: {e}"));
                        Err("layout_failed")
                    }
                    // Without the pinned runtime version no block can be told to be of the runtime the layout reads: a
                    // refusal, like any other check that fails.
                    Ok(layout) => match expected.pinned.as_ref().map(|p| p.spec_version) {
                        None => {
                            link.log("no pinned runtime version to read blocks of".to_owned());
                            Err("pins_invalid")
                        }
                        Some(spec_version) => {
                            chain = Some(Chain::new(layout, spec_version, WINDOW, BUDGET));
                            node = Some(up);
                            let genesis = GenesisHash::new(expected.genesis_hash.clone())
                                .expect("a pinned genesis is canonical");
                            link.send(&FromReader::Checked {
                                identity: NetworkIdentity::GenesisHash {
                                    hash: genesis.clone(),
                                },
                            })?;
                            Ok(genesis)
                        }
                    },
                },
                Err(refusal) => {
                    let (label, line) = refusal_of(&refusal);
                    link.log(line);
                    Err(label)
                }
            },
        },
    };

    let mut last_head: Option<(Option<u64>, &'static str)> = None;
    let mut next_save = Instant::now() + settings.save_every;
    let mut next_refresh = Instant::now() + settings.refresh_every;
    loop {
        let wait = next_save
            .min(next_refresh)
            .saturating_duration_since(Instant::now());
        match asked.recv_timeout(wait) {
            Ok(question) => {
                // The rules are the reader's word that it is reading the chain: said only while its finalised head
                // moves (`READER-HEAD-METRIC`). Core asks it of a started reader on every tick.
                let head_refusal = match (settings.head_gate, &question.asked) {
                    (true, Asked::NetworkRules(_)) if standing.is_ok() => {
                        match (chain.as_mut(), node.as_mut()) {
                            (Some(chain), Some(node)) => {
                                if let Err(why) = chain.refresh_within(node, IDLE_READ_TIME) {
                                    link.log(format!(
                                        "the finalised head could not be read: {why}"
                                    ));
                                }
                                say_head(&link, chain, &mut last_head)
                            }
                            _ => Some("head_unverified"),
                        }
                    }
                    _ => None,
                };
                let reply = answer_to(&start, &question, &standing, head_refusal, |asked| {
                    match (chain.as_mut(), node.as_mut()) {
                        (Some(chain), Some(node)) => {
                            let answered = chain.answer(node, asked);
                            for line in chain.take_log() {
                                link.log(line);
                            }
                            answered.unwrap_or_else(|line| {
                                link.log(line);
                                Answered::Unreadable {
                                    why: reason("blocks_unreadable"),
                                }
                            })
                        }
                        _ => Answered::Unreadable {
                            why: reason("blocks_unreadable"),
                        },
                    }
                });
                let body = serde_json::to_value(&reply).map_err(io::Error::other)?;
                link.send(&FromReader::Answer { answer: body })?;
            }
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() >= next_refresh {
                    if let (Some(chain), Some(node)) = (chain.as_mut(), node.as_mut()) {
                        if let Err(why) = chain.refresh_within(node, IDLE_READ_TIME) {
                            link.log(format!("the finalised blocks could not be read: {why}"));
                        }
                        if settings.head_gate {
                            say_head(&link, chain, &mut last_head);
                        }
                        for line in chain.take_log() {
                            link.log(line);
                        }
                    }
                    next_refresh = Instant::now() + settings.refresh_every;
                }
                if Instant::now() >= next_save {
                    save(&link, node.as_mut(), settings, &standing);
                    next_save = Instant::now() + settings.save_every;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // No save here: the host's end of the wire is closed, and only the host can seal a state. A save on a clean
    // shutdown needs a stop frame from the host that leaves the wire open until the reader exits; until the host has
    // one, the peers lost are those of at most the last interval.
    drop(node);
    for thread in reading {
        let _ = thread.join();
    }
    Ok(())
}

/// Says the verified finalised head's height and age on the reader's log (the host forwards it: the reader has no other
/// way out, and no listener), whenever its state or height changed, and gives the refusal its state calls for.
fn say_head(
    link: &Arc<Link>,
    chain: &Chain,
    last: &mut Option<(Option<u64>, &'static str)>,
) -> Option<&'static str> {
    let now = Instant::now();
    let state = chain.head_state(now);
    let height = chain.verified_head().map(|(n, _)| n);
    let label = match state {
        HeadState::Fresh => "fresh",
        HeadState::Stale => "stale",
        HeadState::NeverAdvanced => "never_advanced",
        HeadState::Unverified => "unverified",
    };
    if *last != Some((height, label)) {
        let age = chain
            .head_age(now)
            .map_or_else(|| "none".to_owned(), |a| a.as_secs().to_string());
        let height = height.map_or_else(|| "none".to_owned(), |h| h.to_string());
        link.log(format!(
            "finalised head: height {height}, age {age}s since it last advanced, {label}"
        ));
        *last = Some((chain.verified_head().map(|(n, _)| n), label));
    }
    state.refusal()
}

/// Saves the peers and runtime hint, sealed by the host, if the reader is checked and has a directory for them. A
/// failure is logged and is nothing worse than losing the peers for one start.
fn save<N: Node>(
    link: &Arc<Link>,
    node: Option<&mut N>,
    settings: &Settings,
    standing: &Result<GenesisHash, &'static str>,
) {
    let (Some(node), Some(dir), Ok(genesis)) = (node, settings.state_dir.as_deref(), standing)
    else {
        return;
    };
    let database = match node.database() {
        Ok(database) => database,
        Err(why) => {
            link.log(format!("the state was not saved: {why}"));
            return;
        }
    };
    if let Err(e) = state::save(dir, &database, genesis.as_str(), &LinkSealer(link.clone())) {
        link.log(format!("the state was not saved: {e:?}"));
    }
}
