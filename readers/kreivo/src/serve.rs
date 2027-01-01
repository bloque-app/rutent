//! The reader's serving loop (`T-031-02` part 7): what the binary does on the host's wire, over any input and output
//! so it is tested without a process.
//!
//! The host's first frame is `Start`. The reader then checks, before it answers anything: that its pinned specs are
//! the ones compiled in and not stale, that it is told to read Kreivo by a light client, and (through [`Node`]) that
//! the chain its client reached has Kreivo's genesis and the pinned metadata. Passing, it tells the host the identity
//! it found ([`FromReader::Checked`]); failing, it logs why and stays up **refusing**: every question is answered
//! unreadable with the failed check's label, which settles nothing and grades nothing down (ADR-0007 as amended).
//!
//! Once checked it answers `network_rules`, and `movement_status`, `movement_of` and `transaction_read` from the
//! finalised blocks it reads ([`crate::read`]); what it can't stand behind it answers unreadable, with a label, never a
//! guess.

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

use crate::blocklog::{Log, Mark};
use crate::client::DATABASE_TIMEOUT;
use crate::events::Layout;
use crate::filler::{Filler, Step};
use crate::link::{Link, LinkArchive, Queue, spawn_dispatch};
use crate::pins::{self, METADATA, PINS};
use crate::read::{BUDGET, Chain, IDLE_READ_TIME, WINDOW};
use crate::startup::{self, Expected, Node, Refusal};
use crate::state::{self, Rules, Sealer};

/// The longest frame the host may send before the reader's link takes over.
const MAX_FIRST_FRAME: usize = 1 << 20;

/// The spec file whose pin names Kreivo's genesis.
const KREIVO_FILE: &str = "kreivo-light.json";

/// How often the reader saves its state, and says which relay root it started from, while it serves.
pub const SAVE_EVERY: Duration = Duration::from_secs(3600);

/// How often the reader reads new finalised blocks while idle: about every block (about two seconds each). An idle
/// refresh runs at most 1 s, so reading while idle keeps up with the chain at a light client's pace of two blocks a
/// second or more; waiting 8 s between refreshes, it would take more than four. A question that arrives during an idle
/// refresh waits for it.
pub const REFRESH_EVERY: Duration = Duration::from_secs(2);

/// The longest the serving loop waits before it looks for the host's stop.
const STOP_POLL: Duration = Duration::from_millis(100);

/// How often a reader stopped by its log of blocks says so again.
pub const REMIND_EVERY: Duration = Duration::from_secs(600);

/// The layout of the runtime before the pinned one, for the blocks that runtime ran: the metadata's bytes and the line
/// that pins them, of the form of `specs/METADATA`. A pin file with no such line pins none.
#[derive(Debug, Clone, Copy)]
pub struct Previous<'a> {
    pub pin: &'a str,
    pub metadata: &'a [u8],
}

impl Previous<'static> {
    /// The one compiled in: `specs/METADATA.previous` and `specs/previous-metadata.scale`.
    pub const COMPILED: Self = Self {
        pin: include_str!("../specs/METADATA.previous"),
        metadata: include_bytes!("../specs/previous-metadata.scale"),
    };
}

impl Previous<'_> {
    /// The previous runtime's `spec_version` and its layout, built only from bytes that are the pinned ones; `None`
    /// where no line pins one. `current` is the pinned runtime's `spec_version`.
    fn layout(&self, current: u32) -> Result<Option<(u32, Layout)>, String> {
        let pins = |line: &str| {
            let line = line.trim();
            line.is_empty() || line.starts_with('#')
        };
        if self.pin.lines().all(pins) {
            return Ok(None);
        }
        let pin = pins::parse_metadata(self.pin).map_err(|e| e.to_string())?;
        if pin.spec_version >= current {
            return Err(format!(
                "spec_version {} is not before the pinned {current}",
                pin.spec_version
            ));
        }
        if pin.length != self.metadata.len() {
            return Err("not the pinned length".to_owned());
        }
        let layout =
            Layout::from_metadata(self.metadata, &pin.sha256).map_err(|e| e.to_string())?;
        Ok(Some((pin.spec_version, layout)))
    }
}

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
    /// How often a reader stopped by its log of blocks says so again.
    pub remind_every: Duration,
}

impl Settings {
    /// Settings with the given clock, no saved state and the usual interval.
    pub fn new(now: Option<i64>) -> Self {
        Settings {
            now,
            state_dir: None,
            save_every: SAVE_EVERY,
            refresh_every: REFRESH_EVERY,
            remind_every: REMIND_EVERY,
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

/// [`LinkSealer`] for a save: a seal the host has not given by `until` is given up.
struct SealBy {
    link: Arc<Link>,
    until: Instant,
}

impl Sealer for SealBy {
    fn seal(&self, digest: &str) -> Result<String, String> {
        let left = self.until.saturating_duration_since(Instant::now());
        futures_lite::future::block_on(futures_lite::future::or(self.link.seal(digest), async {
            smol::Timer::after(left).await;
            Err("no seal in time".to_owned())
        }))
    }
    fn check(&self, digest: &str, seal: &str) -> bool {
        LinkSealer(self.link.clone()).check(digest, seal)
    }
}

/// Which relay root the light client starts from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Root {
    /// The checkpoint compiled into the reader.
    #[default]
    Compiled,
    /// The reader's own saved relay state.
    Saved,
}

impl Root {
    /// The root as the log names it.
    pub fn label(&self) -> &'static str {
        match self {
            Root::Compiled => "compiled",
            Root::Saved => "saved",
        }
    }
}

/// What the light client starts with beyond its specs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resume {
    /// The relay chain's saved database, empty when starting from the compiled checkpoint.
    pub relay: String,
    /// Kreivo's saved peers and runtime hint, or empty.
    pub kreivo: String,
    /// Which root the relay chain starts from.
    pub root: Root,
}

/// The saved state in `dir`, as the light client takes it at the clock `now`: what passes the load rule
/// ([`state::load`]), with a line in the log for whatever does not. It never trusts a saved state that the host did not
/// seal.
pub fn saved_state(link: &Arc<Link>, dir: &Path, now: Option<i64>) -> Resume {
    let Ok(rules) = Rules::pinned(now) else {
        return Resume::default();
    };
    match state::load(dir, &rules, &LinkSealer(link.clone())) {
        Ok(resumed) => match resumed.relay {
            Ok(relay) => Resume {
                relay,
                kreivo: resumed.kreivo,
                root: Root::Saved,
            },
            Err(discard) => {
                link.log(format!("saved relay root not used: {}", discard.label()));
                Resume {
                    kreivo: resumed.kreivo,
                    ..Resume::default()
                }
            }
        },
        Err(discard) => {
            link.log(format!("no saved state used: {}", discard.label()));
            Resume::default()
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
    /// What the reader saved, as far as it passed the load rule.
    pub saved: Resume,
    /// The block the host says the log of blocks is to begin at.
    pub read_from_block: Option<u64>,
    /// The most history calls the reader may have in flight, as its light client's rule says.
    pub history_in_flight: Option<u32>,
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
    // A saved root that passed the load rule stands in for a checkpoint that has aged; without one, the compiled
    // checkpoint's age decides.
    if start.saved.root != Root::Saved {
        pins::check_age(&pins, now).map_err(|e| match e {
            pins::PinError::ClockBeforeCheckpoint { .. } => ("clock_wrong", e.to_string()),
            other => ("pins_stale", other.to_string()),
        })?;
    }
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
fn rules(genesis: GenesisHash, trust: &TrustRule) -> NetworkRules {
    NetworkRules {
        identity: NetworkIdentity::GenesisHash { hash: genesis },
        finality: Finality::Checkpoint(NoDetail {}),
        reorg: ReorgRule::UntilFinal(NoDetail {}),
        trust: trust.clone(),
    }
}

/// The answer to `question` while the reader is `ready` (checked) or refusing for `why`.
fn answer_to(
    start: &Start,
    question: &ReaderQuestion,
    standing: &Result<GenesisHash, &'static str>,
    movement: impl FnOnce(&Asked) -> Answered,
) -> ReaderAnswer {
    let answer = match (standing, &question.asked) {
        (Err(why), _) => Answered::Unreadable { why: reason(why) },
        (Ok(genesis), Asked::NetworkRules(_)) => Answered::NetworkRules {
            rules: rules(genesis.clone(), &start.trust),
        },
        (Ok(_), asked) => movement(asked),
    };
    // No reading leaves the reader that its contract refuses: the host would take no answer at all.
    let answer = match answer {
        Answered::TransactionRead { read } if read.check().is_err() => Answered::Unreadable {
            why: reason("reading_refused"),
        },
        answer => answer,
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
        Previous::COMPILED,
        boot,
    )
}

/// [`serve`] with another previous layout than the compiled one: for tests only (the `test-hooks` feature).
#[cfg(feature = "test-hooks")]
pub fn serve_with_previous<N: Node>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    settings: &Settings,
    previous: Previous<'_>,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    serve_inner(
        input,
        output,
        settings,
        |expected| expected,
        Queue::default(),
        previous,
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
    serve_inner(
        input,
        output,
        settings,
        adjust,
        Queue::default(),
        Previous::COMPILED,
        boot,
    )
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
    serve_inner(
        input,
        output,
        settings,
        |expected| expected,
        queue,
        Previous::COMPILED,
        boot,
    )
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
    previous: Previous<'_>,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    let first = read_frame(&mut input, MAX_FIRST_FRAME)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no start frame"))?;
    let mut start = match serde_json::from_slice::<ToReader>(&first).map_err(io::Error::other)? {
        ToReader::Start {
            reader,
            network,
            version,
            identity,
            trust,
            light_client,
        } => Start {
            reader,
            network,
            version,
            identity,
            trust,
            saved: Resume::default(),
            read_from_block: light_client.as_ref().and_then(|rule| rule.read_from_block),
            history_in_flight: light_client.and_then(|rule| rule.history_in_flight),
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
    // Read before the precheck: a saved root that passes stands in for an aged checkpoint.
    if let Some(dir) = settings.state_dir.as_deref() {
        start.saved = saved_state(&link, dir, settings.now);
    }

    let mut node = None;
    let mut chain = None;
    // The anchor's age at the start, and when that was: what the log says of the root, and again with each save.
    let mut anchored: Option<(i64, Instant)> = None;
    let standing = match precheck(&start, settings.now) {
        Err((label, line)) => {
            link.log(line);
            Err(label)
        }
        Ok(expected) => {
            anchored = settings
                .now
                .zip(pins::relay_anchor().ok())
                .map(|(now, anchor)| (now - anchor.at, Instant::now()));
            let booted = boot(link.clone(), &start)
                .map(|up| (up, adjust(expected)))
                .map_err(|why| {
                    link.log(format!("the light client did not start: {why}"));
                    "client_failed"
                });
            // A root the client didn't take (a format it can't read) leaves it on the compiled checkpoint, which
            // then has to pass its own age check.
            let booted = booted.and_then(|(up, expected)| {
                if start.saved.root != Root::Saved || up.took_saved_root() {
                    return Ok((up, expected));
                }
                link.log("the light client did not take the saved relay root".to_owned());
                start.saved = Resume::default();
                match precheck(&start, settings.now) {
                    Ok(_) => Ok((up, expected)),
                    Err((label, line)) => {
                        link.log(line);
                        Err(label)
                    }
                }
            });
            report_root(&link, start.saved.root, anchored);
            match booted {
                Err(label) => Err(label),
                Ok((mut up, expected)) => match startup::check_metadata(&mut up, &expected) {
                    // The layout is built from the bytes that passed the pin, and from nothing else; one that can't be built
                    // is a refusal, like any other check that fails.
                    Ok(metadata) => {
                        match Layout::from_metadata(&metadata, &expected.metadata_sha256) {
                            Err(e) => {
                                link.log(format!("the pinned metadata can't be decoded: {e}"));
                                Err("layout_failed")
                            }
                            // Without the pinned runtime version no block can be told to be of the runtime the layout reads: a
                            // refusal, like any other check that fails.
                            Ok(layout) => match expected.pinned.as_ref().map(|p| p.spec_version) {
                                None => {
                                    link.log(
                                        "no pinned runtime version to read blocks of".to_owned(),
                                    );
                                    Err("pins_invalid")
                                }
                                Some(spec_version) => {
                                    let window = Chain::new(layout, spec_version, WINDOW, BUDGET);
                                    let window = match previous.layout(spec_version) {
                                        Ok(None) => Ok(window),
                                        Ok(Some((spec, layout))) => {
                                            Ok(window.with_previous(layout, spec))
                                        }
                                        Err(why) => {
                                            link.log(format!(
                                                "the previous runtime's pinned metadata can't be used: {why}"
                                            ));
                                            Err("layout_failed")
                                        }
                                    };
                                    // Opened before `Checked`: no question waits on it.
                                    match window.and_then(|window| {
                                        with_block_log(&link, settings, &start, window)
                                    }) {
                                        Err(label) => Err(label),
                                        Ok(opened) => {
                                            chain = Some(opened);
                                            node = Some(up);
                                            let genesis =
                                                GenesisHash::new(expected.genesis_hash.clone())
                                                    .expect("a pinned genesis is canonical");
                                            link.send(&FromReader::Checked {
                                                identity: NetworkIdentity::GenesisHash {
                                                    hash: genesis.clone(),
                                                },
                                            })?;
                                            Ok(genesis)
                                        }
                                    }
                                }
                            },
                        }
                    }
                    Err(refusal) => {
                        let (label, line) = refusal_of(&refusal);
                        link.log(line);
                        Err(label)
                    }
                },
            }
        }
    };

    if let Some(chain) = chain.as_ref() {
        spawn_filler(&link, &start, chain);
    }

    let mut next_save = Instant::now() + settings.save_every;
    let mut next_refresh = Instant::now() + settings.refresh_every;
    let mut next_reminder = Instant::now() + settings.remind_every;
    loop {
        let wait = next_save
            .min(next_refresh)
            .min(next_reminder)
            .saturating_duration_since(Instant::now())
            .min(STOP_POLL);
        if link.stopping() {
            break;
        }
        match asked.recv_timeout(wait) {
            Ok(question) => {
                // A reader its log stopped answers every question unreadable, its network's rules among them.
                let now = match chain.as_ref().and_then(Chain::stopped) {
                    Some((label, _)) => Err(label),
                    None => standing.clone(),
                };
                let reply = answer_to(&start, &question, &now, |asked| {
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
                if Instant::now() >= next_reminder {
                    if let Some((_, line)) = chain.as_ref().and_then(Chain::stopped) {
                        link.log(line.to_owned());
                    }
                    if let Some(line) = chain.as_ref().and_then(Chain::gap_line) {
                        link.log(line);
                    }
                    next_reminder = Instant::now() + settings.remind_every;
                }
                if Instant::now() >= next_refresh {
                    if let (Some(chain), Some(node)) = (chain.as_mut(), node.as_mut()) {
                        if let Err(why) = chain.refresh_within(node, IDLE_READ_TIME) {
                            link.log(format!("the finalised blocks could not be read: {why}"));
                        }
                        for line in chain.take_log() {
                            link.log(line);
                        }
                    }
                    next_refresh = Instant::now() + settings.refresh_every;
                }
                if Instant::now() >= next_save {
                    if standing.is_ok() {
                        report_root(&link, start.saved.root, anchored);
                    }
                    let mark = chain.as_ref().and_then(Chain::mark);
                    save(&link, node.as_mut(), settings, &standing, mark.as_ref());
                    next_save = Instant::now() + settings.save_every;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // On the host's stop the wire is still open, so the state, the log's top with it, is saved and sealed; where the
    // host's end is closed instead, nothing can be sealed, and what is lost is at most the last interval.
    if link.stopping() {
        let mark = chain.as_ref().and_then(Chain::mark);
        save(&link, node.as_mut(), settings, &standing, mark.as_ref());
    }
    drop(node);
    // After a stop the host ends the wire only once the reader has exited, so there is nothing to wait for.
    if !link.stopping() {
        for thread in reading {
            let _ = thread.join();
        }
    }
    Ok(())
}

/// The longest the filler sleeps before it looks at the log again: a gap opens as the walk reads.
const FILLER_POLL: Duration = Duration::from_secs(1);

/// Starts the filler on a thread of its own, where the trust rule names history sources and there is a log to fill:
/// its calls are its own, so an answer never waits on it. It ends with the reader's stop, the wire or a log that stops
/// the reader, which the serving loop takes from the log.
fn spawn_filler(link: &Arc<Link>, start: &Start, chain: &Chain) {
    let TrustRule::LightClient(sources) = &start.trust else {
        return;
    };
    let endpoints: Vec<String> = sources
        .history
        .iter()
        .map(|e| e.as_str().to_owned())
        .collect();
    let (false, Some(log)) = (endpoints.is_empty(), chain.shared_log()) else {
        return;
    };
    let in_flight = start.history_in_flight.unwrap_or(1) as usize;
    let mut filler = Filler::new(chain.layouts(), in_flight);
    let (link, own) = (link.clone(), link.clone());
    let spawned = std::thread::Builder::new()
        .name("reader-filler".to_owned())
        .spawn(move || {
            let mut archive = LinkArchive::new(link.clone(), endpoints);
            while !link.stopping() && !link.closed() {
                let step = filler.step(&log, &mut archive, Instant::now());
                for line in filler.take_notes() {
                    link.log(line);
                }
                match step {
                    Step::Progress => {}
                    Step::Idle => std::thread::sleep(FILLER_POLL),
                    Step::Wait(left) => std::thread::sleep(left.min(FILLER_POLL)),
                    Step::Stopped(_) => return,
                }
            }
        });
    if let Err(e) = spawned {
        own.log(format!("the history is not filled: {e}"));
    }
}

/// The label of a reader whose log of blocks the disk won't give.
const LOG_UNAVAILABLE: &str = "log_unavailable";

/// `chain` over the log of blocks in the reader's directory, stopped where the directory is marked or the log stops it.
/// Where the disk won't give the log, `Err`: the reader doesn't start, and saves nothing over the top it sealed.
fn with_block_log(
    link: &Arc<Link>,
    settings: &Settings,
    start: &Start,
    mut chain: Chain,
) -> Result<Chain, &'static str> {
    let Some(dir) = settings.state_dir.as_deref() else {
        return Ok(chain);
    };
    let mark = Log::exists(dir)
        .then(|| state::log_mark(dir, &LinkSealer(link.clone())))
        .flatten();
    if let Some(label) = Log::stopped(dir) {
        chain.carry(mark);
        chain.stop(label, "the log's directory is marked as stopped");
    } else {
        match Log::open(dir) {
            Ok(mut log) => {
                if !log.trust(mark.as_ref()) && !log.is_empty() {
                    link.log(
                        "block log: found without a seal that holds its top: kept, and answered from only as the \
                         reader reads its blocks from the network again"
                            .to_owned(),
                    );
                }
                for line in log.take_notes() {
                    link.log(line);
                }
                let runs = log.runs();
                link.log(match (runs.first(), runs.last()) {
                    (Some((lowest, _)), Some((_, highest))) => format!(
                        "block log: holds blocks {lowest} to {highest} in {} runs",
                        runs.len()
                    ),
                    _ => "block log: empty".to_owned(),
                });
                match start.read_from_block {
                    Some(number) if log.is_empty() => {
                        if let Err(why) = log.set_floor(number) {
                            link.log(format!("block log: read_from_block not kept: {why}"));
                            return Err(LOG_UNAVAILABLE);
                        }
                    }
                    Some(number) if log.floor() != Some(number) => link.log(format!(
                        "block log: read_from_block {number} is not used: the log holds blocks"
                    )),
                    _ => {}
                }
                chain = chain.with_log(log);
            }
            Err(fault) => match fault.label() {
                Some(label) => {
                    if let Err(e) = Log::stop(dir, &fault) {
                        link.log(format!("block log: the stop was not marked: {e}"));
                    }
                    chain.carry(mark);
                    chain.stop(label, &fault.to_string());
                }
                None => {
                    link.log(format!("{LOG_UNAVAILABLE}: the log of blocks: {fault}"));
                    return Err(LOG_UNAVAILABLE);
                }
            },
        }
    }
    for line in chain.take_log() {
        link.log(line);
    }
    Ok(chain)
}

/// Says which relay root the reader started from, and how old the compiled checkpoint (the anchor) is now.
fn report_root(link: &Arc<Link>, root: Root, anchored: Option<(i64, Instant)>) {
    if let Some((age, since)) = anchored {
        let age = age.saturating_add(i64::try_from(since.elapsed().as_secs()).unwrap_or(i64::MAX));
        link.log(format!("relay root: {}; anchor age {age} s", root.label()));
    }
}

/// Saves both chains' state, sealed by the host, if the reader is checked and has a directory for it. A failure is
/// logged. One before the renames leaves the state saved before, which its own age bounds. Between the two renames it
/// leaves a state beside a seal that isn't its own, discarded on resume. In the directory sync after them, the new
/// files are already in place and the next start reads them, though a power loss may still undo the renames.
///
/// No question is answered meanwhile, so the two exports and the host's seal share one bound, [`DATABASE_TIMEOUT`]:
/// with an idle refresh before and a question's read after, a question stays under the host's hang limit.
fn save<N: Node>(
    link: &Arc<Link>,
    node: Option<&mut N>,
    settings: &Settings,
    standing: &Result<GenesisHash, &'static str>,
    mark: Option<&Mark>,
) {
    let (Some(node), Some(dir), Ok(genesis)) = (node, settings.state_dir.as_deref(), standing)
    else {
        return;
    };
    let until = Instant::now() + DATABASE_TIMEOUT;
    node.bound(Some(until));
    let databases = node
        .relay_database()
        .and_then(|relay| node.database().map(|kreivo| (relay, kreivo)));
    node.bound(None);
    let (relay, kreivo) = match databases {
        Ok(databases) => databases,
        Err(why) => {
            link.log(format!("the state was not saved: {why}"));
            return;
        }
    };
    let Ok(anchor) = pins::relay_anchor() else {
        return;
    };
    if let Err(e) = state::save_marked(
        dir,
        &relay,
        &kreivo,
        &anchor.genesis_hash,
        genesis.as_str(),
        mark,
        &SealBy {
            link: link.clone(),
            until,
        },
    ) {
        link.log(format!("the state was not saved: {e:?}"));
    }
}

#[cfg(test)]
mod tests;
