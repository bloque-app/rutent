//! The reader's serving loop (`T-031-02` part 7): what the binary does on the host's wire, over any input and output
//! so it is tested without a process.
//!
//! The host's first frame is `Start`. The reader then checks, before it answers anything: that its pinned specs are
//! the ones compiled in and not stale, that it is told to read Kreivo by a light client, and (through [`Node`]) that
//! the chain its client reached has Kreivo's genesis and the pinned metadata. Passing, it tells the host the identity
//! it found ([`FromReader::Checked`]); failing, it logs why and stays up **refusing**: every question is answered
//! unreadable with the failed check's label, which settles nothing and grades nothing down (ADR-0007 as amended).
//!
//! Once checked it answers `network_rules`. A `movement_status` or `movement_of` question is answered unreadable
//! (`movement_not_read`) until the rows that read and decode finalised transfers land; the answer is honest, never a
//! guess.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::mpsc;

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{
    Answered, Asked, Finality, GenesisHash, NetworkIdentity, NetworkRules, ReaderAnswer,
    ReaderQuestion, Reason, ReorgRule, TrustRule,
};
use rutent_reader_host::wire::{FromReader, ToReader, read_frame};

use crate::link::Link;
use crate::pins::{self, METADATA, PINS};
use crate::startup::{self, Expected, Node, Refusal};

/// The longest frame the host may send before the reader's link takes over.
const MAX_FIRST_FRAME: usize = 1 << 20;

/// The spec file whose pin names Kreivo's genesis.
const KREIVO_FILE: &str = "kreivo-light.json";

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
) -> ReaderAnswer {
    let answer = match (standing, &question.asked) {
        (Err(why), _) => Answered::Unreadable { why: reason(why) },
        (Ok(genesis), Asked::NetworkRules(_)) => Answered::NetworkRules {
            rules: rules(genesis.clone()),
        },
        (Ok(_), _) => Answered::Unreadable {
            why: reason("movement_not_read"),
        },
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
/// the link is being read; `now` is the clock in seconds since the epoch, `None` if it couldn't be read. Returns when
/// the host's end of the wire is gone, or at once with an error if the first frame is not a `Start`.
pub fn serve<N: Node>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    now: Option<i64>,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    serve_inner(input, output, now, |expected| expected, boot)
}

/// [`serve`] with what the reader expects of its node adjusted first: for tests only (the `test-hooks` feature).
#[cfg(feature = "test-hooks")]
pub fn serve_expecting<N: Node>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    now: Option<i64>,
    adjust: impl FnOnce(Expected) -> Expected,
    boot: impl FnOnce(Arc<Link>, &Start) -> Result<N, String>,
) -> io::Result<()> {
    serve_inner(input, output, now, adjust, boot)
}

/// The serving loop, with what the reader expects of its node adjusted first. [`serve`] never adjusts it; only
/// [`serve_expecting`], behind the `test-hooks` feature the binary never enables, does, for tests whose fake node has
/// no bytes of the real metadata to match the pin.
fn serve_inner<N: Node>(
    mut input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    now: Option<i64>,
    adjust: impl FnOnce(Expected) -> Expected,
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
    let reading = {
        let link = link.clone();
        std::thread::Builder::new()
            .name("reader-link".to_owned())
            .spawn(move || link.dispatch(input, &questions))?
    };

    let mut node = None;
    let standing = match precheck(&start, now) {
        Err((label, line)) => {
            link.log(line);
            Err(label)
        }
        Ok(expected) => match boot(link.clone(), &start).map(|up| (up, adjust(expected))) {
            Err(why) => {
                link.log(format!("the light client did not start: {why}"));
                Err("client_failed")
            }
            Ok((mut up, expected)) => match startup::check(&mut up, &expected) {
                Ok(()) => {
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
                Err(refusal) => {
                    let (label, line) = refusal_of(&refusal);
                    link.log(line);
                    Err(label)
                }
            },
        },
    };

    for question in asked {
        let reply = answer_to(&start, &question, &standing);
        let body = serde_json::to_value(&reply).map_err(io::Error::other)?;
        link.send(&FromReader::Answer { answer: body })?;
    }
    drop(node);
    let _ = reading.join();
    Ok(())
}
