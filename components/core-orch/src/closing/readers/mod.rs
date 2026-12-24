//! Core's adapter for each public network's reader service (`T-020-60`, `DEC-28`, ADR-0007 as amended).
//!
//! [`PublicRecords`] stays Core's seam (`REQ-MOD-3`), and Core implements it itself, here: a
//! [`Pass`] over [`Readers`] asks each listed network's reader, run by a reader host apart from Core, over an mTLS client
//! of Core's own ([`ReaderTls`]), under the operator's CA, on `rustls` with its `ring` provider. The deployment hands Core
//! its certificate and key, the operator's CA, the addresses its host settings hold, and its clock, when it builds
//! the adapter ([`Readers::new`], [`Readers::with_host`]): never a reader, and never a `PublicRecords` of its own.
//! Everything else is Core's (the review of `T-020-60`'s round 1, M1): the listings, read from the log
//! ([`listings_of`]); the start-up check when Core opens or reopens ([`Readers::start`], which `schedule::reopen`
//! runs), when a listing or delisting is decided and carried out ([`listing::change_public_network`]) and when the
//! deployment moves a host ([`Readers::move_host`]); the catalogue's public list of networks; the raise; and each pass,
//! which Core's own grading and reversals build from the adapter ([`super::Public::of`]).
//!
//! 1. **Checked before it is read.** The host's certificate is held to the operator's CA and to the subject name the
//!    listing names, never to a pinned leaf, so a rotated leaf under the same CA and name needs no listing change. The
//!    listing's `ca` must name the CA the deployment handed Core, by its SHA-256 digest, and that CA must be one by its
//!    basic constraints ([`tls::is_ca`]): a leaf's digest put in the listing, or a leaf handed as the CA, fails closed.
//!    Each answer's signature is verified against the reader's statement key in the listing, since transport identity
//!    alone is not authorisation, and the answer is then held to the question Core sent and to the listing's key and
//!    version ([`check_reader_answer`]), and to its deadline on Core's own clock, read when the answer reaches Core,
//!    never the host's. An answer arriving exactly at its deadline is taken. A failed check is [`Unreadable`].
//! 2. **Why no sequencer** (ADR-0007 as amended). Only Core asks, and a reader's answer reaches `CMP-STM`'s replicas only
//!    through the `evidence` entry Core records of it. Core draws each question's request id at random from its own
//!    source ([`RandomSource`], the system's secure random through `ring` by default, [`SystemRandom`]), never a counter
//!    and never Core's seeded identifiers: [`RequestId::from_random`] is the one way this crate makes a request id, which a
//!    scan of its source holds. The deadline is Core's.
//! 3. **The start-up check** ([`Readers::start`]). When Core opens or reopens, and when a `list_public_network` is
//!    decided, Core asks each listed reader `network_rules` and holds the answer to the listing: the network's identity,
//!    its rules, the reader's version (held by [`check_reader_answer`]) and its trust rule. A network whose reader is
//!    unreachable or fails the check does not start ([`Standing::NotStarted`]): it is not on the catalogue's public list,
//!    nothing is routed to it, and its segments read as unreadable. Core's other networks run on.
//! 4. **One answer per pass** ([`Pass`]). A pass is one grading of a part's results, or one round of `tick`. Within it the
//!    adapter asks each question once and keeps its answer, and the pass's answers go with it: Core keeps no copy of any
//!    network.
//! 5. **Unreadable.** Each of `PublicRecords`' three calls answers the reader's answer or [`Unreadable`]; closing takes
//!    `Unreadable` as "doesn't settle yet".

pub mod listing;
pub mod raise;
pub mod tls;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use rutent_contracts::core_internal::calls::AppendFailure;
use rutent_contracts::core_internal::{
    Action, CatalogueChange, Entry, MovementReader, NetworkListing, Outcome, PublicNetwork,
    Receipt, VerifiedEntry, What,
};
use rutent_contracts::module_interface::DigestAlgorithm;
use rutent_contracts::provider_role::{Deployment, NoDetail, ProtocolVersions, Statement};
use rutent_contracts::reader::{
    Answered, Asked, Expected, Finality, NetworkIdentity, ReaderAnswer, ReaderMismatch,
    ReaderQuestion, Reason, ReorgRule, RequestId, Standing as Stood, check_pairing,
    check_reader_answer,
};
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_evidence::{MovementId, NetworkRules, Status};
use rutent_prov::catalogue::Catalogue;

use super::{Matching, Moved, PublicRecords};
use crate::segments::RaiseDesk;
use crate::snapshot::{Clock, Reading};

pub use raise::Raised;
pub use tls::{Intermediates, ReaderTls, TlsRefusal, is_ca};

/// How long, on Core's clock, Core waits for an answer: its deadline is the time it asked plus this. It also bounds the
/// whole of one exchange on the operating system's clock, connection, handshake, question and answer together, so a
/// host that trickles its answer a byte at a time holds Core's run no longer than this (the review of round 1, L4).
pub const ANSWER_WINDOW: Duration = Duration::from_secs(30);

/// The largest answer Core reads, in bytes.
pub const MAX_ANSWER: usize = 1 << 20;

/// How many questions put Core keeps a note of, the last ones ([`Readers::put`]).
const NOTED: usize = 4096;

/// Why a public record can't be read now: unreadable, which settles nothing and grades nothing down (ADR-0007 as
/// amended).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// No listing in force names the network: it was never listed, or a decided delisting took it off. Core reads no
    /// record of a network without a reader, so a segment on it settles nothing, on its provider's word or otherwise
    /// (the review of round 1, M2).
    NotListed,
    /// The network's reader didn't pass its start-up check, or wasn't checked yet: why is its standing's
    /// ([`Readers::standing`]).
    NotStarted,
    /// The listing's host setting holds no address the deployment gave Core.
    NoHost,
    /// The listing names another CA than the operator's CA the deployment handed Core, or a digest of another kind.
    OtherCa,
    /// The host couldn't be reached, or the link's handshake failed: its certificate isn't the operator's CA's for the
    /// listed subject name, or it took none of Core's.
    Unreachable,
    /// The host gave no answer: an empty frame, or none at all.
    NoAnswer,
    /// The answer isn't a reader's signed answer.
    Malformed,
    /// Its signature doesn't verify under the reader's listed statement key.
    NotSigned,
    /// It fails [`check_reader_answer`]: it answers another question, request, network, movement or transaction, names
    /// another key, version or deployment, or came past its deadline on Core's clock.
    Refused(Vec<ReaderMismatch>),
    /// The reader said it can't stand behind an answer.
    Reader(Reason),
    /// The answer, though signed and held to the question, doesn't read as Core reads it (a movement's figures the
    /// evidence checker can't hold).
    Unstated,
    /// Several of the network's movements match the segment's `movement_of` equally, so the reader tied none
    /// (`T-031-09`): the segment settles nothing on any of them and waits, and Core raises it once
    /// (`AmbiguousMovement`). The candidates are the reader's, at most its contract's number.
    Ambiguous(rutent_contracts::reader::Ambiguous),
    /// The reader tied a movement whose id isn't its network's one canonical spelling (`T-031-09`; the review agent's
    /// review of `T-031-03`, M1): another spelling of one movement would be a second movement to the log, so Core takes
    /// no evidence from it, whatever the reader holds.
    NotCanonical,
}

impl Unreadable {
    /// Why, as one stable token the operator greps in the grading line (`why=`).
    pub fn token(&self) -> &'static str {
        match self {
            Unreadable::NotListed => "not_listed",
            Unreadable::NotStarted => "not_started",
            Unreadable::NoHost => "no_host",
            Unreadable::OtherCa => "other_ca",
            Unreadable::Unreachable => "unreachable",
            Unreadable::NoAnswer => "no_answer",
            Unreadable::Malformed => "malformed",
            Unreadable::NotSigned => "not_signed",
            Unreadable::Refused(_) => "refused",
            Unreadable::Reader(_) => "reader_cant_stand_behind",
            Unreadable::Unstated => "unstated",
            Unreadable::Ambiguous(_) => "ambiguous",
            Unreadable::NotCanonical => "not_canonical",
        }
    }
}

/// Why a listed network did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotStarted {
    /// Its listing breaks the reader contract's rules: its identity and trust rule unpaired, a trust rule that
    /// doesn't hold (`T-020-59`'s review: every path that takes a listing holds it to them), or an asset's spelling its
    /// kind of reader can't take (`NetworkListing::check_spellings`).
    ListingBreaksItsRules,
    /// Its reader's `network_rules` couldn't be read.
    Unread(Unreadable),
    /// Its reader answered another network identity than the listing's.
    OtherIdentity,
    /// Its reader answered another trust rule than the listing's.
    OtherTrust,
    /// Not checked since it was listed, or since Core opened.
    Unchecked,
    /// Its listing's trust rule is a light client's, and the operator set `confirmations` on its public node
    /// (`T-031-02` part 8, `F-020`'s gap on `confirmations`): its finality is its relay chain's, which no count of
    /// confirmations stands for, so a setting that says otherwise is refused before its reader is asked anything.
    ConfirmationsOnALightClient,
    /// Its listing's trust rule is an RPC pool's, and its reader declared another finality than the `confirmations`
    /// the operator set on its public node (`T-031-03` part 2): that setting is the reader's finality depth, so a reader
    /// that would answer final at another depth doesn't start.
    OtherDepth,
}

/// Whether a reader's coming up, or being replaced by a right one, can change why its network did not start: not a
/// listing that breaks its rules, a `confirmations` the listing's trust rule contradicts, or a host the deployment gave
/// no address or another CA than its own (`T-030-17`).
fn can_pass_by_waiting(why: &NotStarted) -> bool {
    !matches!(
        why,
        NotStarted::ListingBreaksItsRules
            | NotStarted::ConfirmationsOnALightClient
            | NotStarted::Unread(Unreadable::NoHost | Unreadable::OtherCa)
    )
}

/// Where a network stands with Core's adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// No listing names it: Core reads no record of it.
    NotListed,
    /// Listed, and its reader passed the start-up check: it is read.
    Started,
    /// Listed, and its reader failed the start-up check, or wasn't checked: it doesn't start, and reads as
    /// unreadable.
    NotStarted(NotStarted),
}

/// Core's random source, which each request id is drawn from (`DEC-28`'s condition (b)).
pub trait RandomSource {
    /// Fills `bytes` from the source; `false` where it can't.
    fn fill(&self, bytes: &mut [u8]) -> bool;
}

/// The system's secure random, through `ring`, as `rustls`' provider holds it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRandom;

impl RandomSource for SystemRandom {
    fn fill(&self, bytes: &mut [u8]) -> bool {
        rustls::crypto::ring::default_provider()
            .secure_random
            .fill(bytes)
            .is_ok()
    }
}

/// One question Core put to a reader: its request id, the network and what it asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Put {
    /// The request id Core drew for it.
    pub request: RequestId,
    /// The network asked about.
    pub network: String,
    /// What was asked.
    pub asked: Asked,
}

/// Each listed network's reader, as Core reaches it: the deployment's TLS for the link, the addresses its host settings
/// hold, the listings Core's log holds and where each network stands.
pub struct Readers {
    tls: ReaderTls,
    hosts: BTreeMap<String, SocketAddr>,
    deployment: Deployment,
    versions: ProtocolVersions,
    listed: BTreeMap<String, NetworkListing>,
    standing: BTreeMap<String, NotStarted>,
    /// The operator's `confirmations` on each public node that has them, as Core's settings hold them.
    confirmations: BTreeMap<String, u64>,
    /// The depth each network read through an RPC pool declared at its last passed start-up check (`T-031-03` part 2):
    /// what a live `confirmations` on a started network is held to.
    declared: BTreeMap<String, u64>,
    random: Box<dyn RandomSource>,
    clock: Box<dyn Clock>,
    put: RefCell<VecDeque<Put>>,
    raised: Raised,
    /// Each network the re-check is trying again: how many attempts it has made in this spell, and when the next is due,
    /// in whole seconds of Core's clock ([`Readers::recheck`]).
    retry: BTreeMap<String, (u32, u64)>,
    /// Networks whose reader passed while the log still says it didn't start, and whose raise of it the log has not
    /// taken yet (`T-030-17b`): held off every route until it does.
    pending_started: BTreeSet<String>,
    /// The local address each recent link to a reader host left from, for the deployment to record (`T-030-07` (2)),
    /// at most [`LINK_SOURCES`].
    sources: RefCell<VecDeque<SocketAddr>>,
    /// How many questions in a row Core's last ones to each network's reader came back unreadable, reset to 0 by any
    /// readable one, for the host's metrics (`LAUNCH-ALARMS` (b)). A network never asked has no entry.
    streaks: RefCell<BTreeMap<String, u32>>,
    /// What Core's last asking of each started reader's rules came to: when one was answered, in whole seconds of Core's
    /// clock, and how the last came out (`READER-HEAD-METRIC`).
    heads: RefCell<BTreeMap<String, HeadProbe>>,
}

/// How long a started reader's last good answer to the rules may stand, in seconds, before Core says its head is not
/// known to be moving: the reader answers the rules only while its verified finalised head has advanced within
/// five minutes, and Core asks again on every tick.
pub const HEAD_FRESH_FOR: u64 = 300;

/// What one asking of a started reader's rules came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadAsk {
    /// The rules came back: the reader's finalised head is moving.
    Answered,
    /// The reader said it can't stand behind an answer: its head is not known to be moving (its reason is a label to
    /// read, so none is branched on).
    Refused,
    /// No answer reached Core: the host, the link or the answer failed.
    Unanswered,
}

/// What Core knows of a started reader's asking: when it last had the rules, and how the last asking came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadProbe {
    /// Whole seconds of Core's clock at the last answer, if there was one.
    pub answered_at: Option<u64>,
    /// How the last asking came out.
    pub last: HeadAsk,
}

/// Whether a started reader is known to be reading the chain's head (`READER-HEAD-METRIC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadSignal {
    /// The reader answered its rules within [`HEAD_FRESH_FOR`], and it gives them only while its head is moving.
    Fresh,
    /// Core has not asked yet since the host started: zero questions say nothing of the head.
    Unprobed,
    /// The last asking was refused by the reader: its head is not moving (or never was read).
    Refused,
    /// The last asking got no answer.
    Unanswered,
    /// The last asking answered, but more than [`HEAD_FRESH_FOR`] ago: the asking has stopped.
    Overdue,
}

impl HeadSignal {
    /// The reason label the metrics give where a reader is not readable for this.
    pub const fn label(self) -> &'static str {
        match self {
            HeadSignal::Fresh => "head_fresh",
            HeadSignal::Unprobed => "head_unprobed",
            HeadSignal::Refused => "head_not_advancing",
            HeadSignal::Unanswered => "head_unanswered",
            HeadSignal::Overdue => "head_probe_overdue",
        }
    }

    /// What Core's asking says at `now` (whole seconds of Core's clock).
    pub fn of(probe: Option<HeadProbe>, now: u64) -> Self {
        let Some(probe) = probe else {
            return HeadSignal::Unprobed;
        };
        match (probe.last, probe.answered_at) {
            (HeadAsk::Refused, _) => HeadSignal::Refused,
            (HeadAsk::Unanswered, _) => HeadSignal::Unanswered,
            (HeadAsk::Answered, Some(at)) if now.saturating_sub(at) <= HEAD_FRESH_FOR => {
                HeadSignal::Fresh
            }
            (HeadAsk::Answered, _) => HeadSignal::Overdue,
        }
    }
}

/// What Core knows of one listed network's reader for the host's metrics (`LAUNCH-ALARMS` (b)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaderSignal {
    /// Whether the reader passed Core's start-up check. One that did not (it never started, or a re-check has not
    /// started it yet) is held off every route, whatever the questions say.
    pub started: bool,
    /// How many of the last questions put to it in a row were unreadable: 0 once one was readable. Always 0 for a
    /// reader that has not started, which is asked nothing.
    pub streak: u32,
    /// Whether it is known to be reading the chain's head (`READER-HEAD-METRIC`): readable needs this too, so a reader
    /// that was never asked reads 0, never 1.
    pub head: HeadSignal,
}

/// How long the re-check waits after a network's first failed attempt, in seconds; each failure after doubles the wait
/// up to [`RECHECK_AT_MOST`] (`T-030-17`).
pub const RECHECK_FIRST: u64 = 5;

/// The longest the re-check waits between two attempts at one network, in seconds: a network whose reader never comes up
/// is asked at most once in it, however often the schedule ticks (`T-030-17`).
pub const RECHECK_AT_MOST: u64 = 900;

/// One attempt of the re-check at a network whose reader hadn't passed (`T-030-17`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rechecked {
    /// The network.
    pub network: String,
    /// How many attempts the re-check has made at it in this spell, this one counted.
    pub attempt: u32,
    /// Whether its reader passed, and the network is listed now.
    pub started: bool,
    /// Why it did not, where it did not.
    pub why: Option<NotStarted>,
}

/// How many links' local addresses [`Readers`] keeps until they are taken ([`Readers::take_link_sources`]).
pub const LINK_SOURCES: usize = 64;

impl core::fmt::Debug for Readers {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Readers")
            .field("hosts", &self.hosts)
            .field("listed", &self.listed.keys().collect::<Vec<_>>())
            .field("standing", &self.standing)
            .finish_non_exhaustive()
    }
}

impl Readers {
    /// Core's adapter, over the link's TLS the deployment handed it, for `deployment` under `versions`, at Core's
    /// `clock`, drawing request ids from the system's secure random. No network is listed yet, and no host is set.
    pub fn new(
        tls: ReaderTls,
        deployment: Deployment,
        versions: ProtocolVersions,
        clock: Box<dyn Clock>,
    ) -> Self {
        Readers {
            tls,
            hosts: BTreeMap::new(),
            deployment,
            versions,
            listed: BTreeMap::new(),
            standing: BTreeMap::new(),
            confirmations: BTreeMap::new(),
            declared: BTreeMap::new(),
            random: Box::new(SystemRandom),
            clock,
            put: RefCell::new(VecDeque::new()),
            sources: RefCell::new(VecDeque::new()),
            streaks: RefCell::new(BTreeMap::new()),
            heads: RefCell::new(BTreeMap::new()),
            raised: Raised::default(),
            retry: BTreeMap::new(),
            pending_started: BTreeSet::new(),
        }
    }

    /// The same, the deployment's host setting `setting` holding `address`: where the reader host a listing names by
    /// it is. The address stays the deployment's, so a host moved needs no listing change. Each listed network that
    /// names the setting is unchecked again until Core's next start-up check ([`Readers::move_host`] moves a host and
    /// checks at once).
    #[must_use]
    pub fn with_host(mut self, setting: &str, address: SocketAddr) -> Self {
        self.put_host(setting, address);
        self
    }

    /// [`Readers::with_host`] in place: the host setting `setting` now holds `address`, and each listed network that names
    /// it and has no standing yet is unchecked until Core's next start-up check. Nothing is checked here, and a network
    /// already raised as not started stays so until a check passes; [`Readers::move_host`] moves a host and checks at
    /// once. A reader host that comes up at the address its setting already names is this.
    pub fn put_host(&mut self, setting: &str, address: SocketAddr) {
        self.hosts.insert(setting.to_owned(), address);
        for (network, listing) in &self.listed {
            if listing.endpoint.host_setting.as_str() == setting {
                self.standing
                    .entry(network.clone())
                    .or_insert(NotStarted::Unchecked);
            }
        }
    }

    /// The same, drawing request ids from `random`: a test hook, never in a deployment's build (the review of round 1,
    /// L5), so a deployment can't replace Core's random source (`DEC-28`'s condition (b)).
    #[cfg(any(test, feature = "reader-test-hooks"))]
    #[must_use]
    pub fn drawing_from(mut self, random: Box<dyn RandomSource>) -> Self {
        self.random = random;
        self
    }

    /// The host setting `setting` now holds `address`, with no check: a test hook, never in a deployment's build. A
    /// deployment moves a host through [`Readers::move_host`], which checks each listed reader there.
    #[cfg(any(test, feature = "reader-test-hooks"))]
    pub fn set_host(&mut self, setting: &str, address: SocketAddr) {
        self.hosts.insert(setting.to_owned(), address);
    }

    /// The protocol versions in force, which each answer is held to.
    pub fn set_versions(&mut self, versions: ProtocolVersions) {
        self.versions = versions;
    }

    /// The link's TLS.
    pub fn tls(&self) -> &ReaderTls {
        &self.tls
    }

    /// Takes a decided listing of `network`'s reader in, in place of any earlier one, unchecked: a test hook, never in
    /// a deployment's build, where Core takes each listing from its log ([`Readers::start`],
    /// [`listing::change_public_network`]).
    #[cfg(any(test, feature = "reader-test-hooks"))]
    pub fn list(&mut self, network: &PublicNetwork) {
        self.take(network);
    }

    /// Takes a decided listing of `network`'s reader in, in place of any earlier one: unchecked until Core's start-up
    /// check. A delisting (a public network with no listing) takes it off.
    fn take(&mut self, network: &PublicNetwork) {
        let name = network.network.as_str().to_owned();
        match &network.listing {
            Some(listing) => {
                self.streaks.borrow_mut().remove(&name);
                self.listed.insert(name.clone(), listing.clone());
                let holds = check_pairing(&listing.identity, &listing.trust).is_ok()
                    && listing.trust.check().is_ok()
                    && listing.check_spellings().is_ok();
                self.standing.insert(
                    name,
                    if holds {
                        NotStarted::Unchecked
                    } else {
                        NotStarted::ListingBreaksItsRules
                    },
                );
            }
            None => {
                self.listed.remove(&name);
                self.standing.remove(&name);
                self.streaks.borrow_mut().remove(&name);
            }
        }
    }

    /// The operator's `confirmations` on `network`'s public node, as Core's settings hold them, or none: what Core's
    /// next start-up check holds a light client's listing to ([`NotStarted::ConfirmationsOnALightClient`]).
    pub fn set_confirmations(&mut self, network: &str, confirmations: Option<u64>) {
        match confirmations {
            Some(count) => self.confirmations.insert(network.to_owned(), count),
            None => self.confirmations.remove(network),
        };
    }

    /// Whether a listing in force names `network`'s reader a light client.
    pub fn lists_a_light_client(&self, network: &str) -> bool {
        self.listed.get(network).is_some_and(|listing| {
            matches!(
                listing.trust,
                rutent_contracts::reader::TrustRule::LightClient(_)
            )
        })
    }

    /// The depth `network`'s started reader declared, where it is read through an RPC pool and that depth isn't
    /// `confirmations`: a live `confirmations` it then refuses, as the reader would answer final at its own depth until
    /// the next start-up check, which would then hold the network off every route (`T-031-03` part 2). Nothing for a
    /// network that hasn't started, which Core's next start-up check holds to the setting.
    pub fn runs_at_another_depth(&self, network: &str, confirmations: u64) -> Option<u64> {
        if !self.listed.contains_key(network) || self.standing.contains_key(network) {
            return None;
        }
        self.declared
            .get(network)
            .copied()
            .filter(|depth| *depth != confirmations)
    }

    /// The listings in force, by network.
    pub fn listed(&self) -> &BTreeMap<String, NetworkListing> {
        &self.listed
    }

    /// Where `network` stands.
    pub fn standing(&self, network: &str) -> Standing {
        if !self.listed.contains_key(network) {
            return Standing::NotListed;
        }
        match self.standing.get(network) {
            None => Standing::Started,
            Some(why) => Standing::NotStarted(why.clone()),
        }
    }

    /// The local addresses Core's recent links to a reader host left from, oldest first, taken: the address and port
    /// of Core's own socket, which a reader host that sees Core's own address names in turn (`T-030-07` (2), L8).
    pub fn take_link_sources(&self) -> Vec<SocketAddr> {
        self.sources.borrow_mut().drain(..).collect()
    }

    /// The networks whose reader passed its start-up check, in name order.
    pub fn started(&self) -> Vec<&str> {
        self.listed
            .keys()
            .filter(|n| !self.standing.contains_key(*n))
            .map(String::as_str)
            .collect()
    }

    /// The start-up check of `network`'s reader at `clock`, Core's own check with the clock a test hands it: a test
    /// hook, never in a deployment's build.
    #[cfg(any(test, feature = "reader-test-hooks"))]
    pub fn check_at(&mut self, network: &str, clock: &dyn Clock) -> Standing {
        self.check_with(network, clock)
    }

    /// The start-up check of `network`'s reader, at Core's clock: its `network_rules` answer, checked as every answer
    /// is, held to the listing's identity and trust rule. The network starts where it passes; otherwise it doesn't, and
    /// why is its standing. Nothing for a network no listing names.
    fn check(&mut self, network: &str) -> Standing {
        let clock = std::mem::replace(&mut self.clock, Box::new(crate::snapshot::SystemClock));
        let standing = self.check_with(network, &*clock);
        self.clock = clock;
        standing
    }

    fn check_with(&mut self, network: &str, clock: &dyn Clock) -> Standing {
        let Some(listing) = self.listed.get(network) else {
            return Standing::NotListed;
        };
        if self.standing.get(network) == Some(&NotStarted::ListingBreaksItsRules) {
            return self.standing(network);
        }
        if matches!(
            listing.trust,
            rutent_contracts::reader::TrustRule::LightClient(_)
        ) && self.confirmations.contains_key(network)
        {
            self.standing
                .insert(network.to_owned(), NotStarted::ConfirmationsOnALightClient);
            return self.standing(network);
        }
        let answered = self.ask_listed(network, listing, Asked::NetworkRules(NoDetail {}), clock);
        let mut declared = None;
        let outcome = match answered {
            Err(why) => Some(NotStarted::Unread(why)),
            Ok(Answered::NetworkRules { rules }) => {
                if let (
                    rutent_contracts::reader::TrustRule::RpcPool { .. },
                    Finality::Confirmations { count },
                ) = (&listing.trust, &rules.finality)
                {
                    declared = Some(u64::from(count.get()));
                }
                if rules.identity != listing.identity {
                    Some(NotStarted::OtherIdentity)
                } else if rules.trust != listing.trust {
                    Some(NotStarted::OtherTrust)
                } else if self.declares_another_depth(network, &listing.trust, &rules.finality) {
                    Some(NotStarted::OtherDepth)
                } else {
                    None
                }
            }
            Ok(_) => Some(NotStarted::Unread(Unreadable::Malformed)),
        };
        match (&outcome, declared) {
            (None, Some(depth)) => {
                self.declared.insert(network.to_owned(), depth);
            }
            _ => {
                self.declared.remove(network);
            }
        }
        match outcome {
            Some(why) => self.standing.insert(network.to_owned(), why),
            None => self.standing.remove(network),
        };
        self.standing(network)
    }

    /// Whether `network`'s reader, read through an RPC pool, declares a finality other than the `confirmations` the
    /// operator set on its public node (`T-031-03` part 2). Nothing to hold it to where none are set.
    fn declares_another_depth(
        &self,
        network: &str,
        trust: &rutent_contracts::reader::TrustRule,
        finality: &Finality,
    ) -> bool {
        let Some(count) = self.confirmations.get(network) else {
            return false;
        };
        matches!(trust, rutent_contracts::reader::TrustRule::RpcPool { .. })
            && !matches!(finality, Finality::Confirmations { count: depth } if u64::from(depth.get()) == *count)
    }

    /// Core's start-up check (`T-020-60` (2), (7)), as it runs when Core opens or reopens (`schedule::reopen`) and
    /// whenever a host moves: every listing `history` holds in force taken in, in place of what the adapter held, and
    /// one it no longer holds taken off; each listed reader asked `network_rules` and held to its listing; each network
    /// on the catalogue's public list where its reader passed, held off every route where it didn't, and off the list
    /// where no listing names it any more; and each network that didn't start raised to the operator, once in its spell,
    /// citing its listing ([`Raised`]). The networks that didn't start, with why. Core's other networks run on.
    ///
    /// # Errors
    ///
    /// The first raise the log refused or couldn't take now: that network stays out of its spell, so the next check
    /// raises it again. Every network is still checked and put on or off the list.
    pub fn start(
        &mut self,
        history: &[(Receipt, Entry)],
        catalogue: &mut Catalogue,
        mut desk: RaiseDesk<'_>,
    ) -> Result<Vec<(String, NotStarted)>, AppendFailure> {
        let in_force = listings_of(history);
        let gone: Vec<String> = self
            .listed
            .keys()
            .filter(|n| !in_force.iter().any(|l| l.network.as_str() == n.as_str()))
            .cloned()
            .collect();
        for network in gone {
            self.listed.remove(&network);
            self.standing.remove(&network);
            self.streaks.borrow_mut().remove(&network);
            self.pending_started.remove(&network);
            catalogue.drop_public_network(&network);
        }
        let mut not_started = BTreeMap::new();
        for network in &in_force {
            self.take(network);
            let name = network.network.as_str();
            let started = match self.check(name) {
                Standing::NotStarted(why) => {
                    not_started.insert(name.to_owned(), why);
                    self.pending_started.remove(name);
                    false
                }
                _ => true,
            };
            // A reader that passes where the log still says it didn't start is listed only once the log says it did
            // (`T-030-17b`); where it can't now, the network stays off every route and the next re-check says so.
            let announced = !started || self.announce_started(name, history, desk.lent()).is_ok();
            let _ = catalogue.list_public_network(
                name,
                network.listing.is_some(),
                started && announced,
            );
        }
        let names: Vec<String> = self.listed.keys().cloned().collect();
        self.raised
            .raise(&names, &not_started, history, desk)
            .map(|_| not_started.into_iter().collect())
    }

    /// The re-check of the start-up check (`T-030-17`): each listed network whose reader failed it, or wasn't checked,
    /// asked once more at `now` (whole seconds of Core's clock) if its wait has passed, and put on the catalogue's public
    /// list where its reader now passes. It only checks: a listing decision is never changed, nor a host moved, and a
    /// network that started is never asked again. A network whose reader fails waits twice as long for the next
    /// attempt, from [`RECHECK_FIRST`] seconds to at most [`RECHECK_AT_MOST`], so one that never comes up is asked
    /// at most once in that. One network is asked in a call, the one waiting longest, so a tick carries one reader
    /// check at most. A network whose listing breaks its rules, or whose setting contradicts it, or that names a
    /// host the deployment gave no address, or another CA, is left alone: waiting changes none of them. The spell of
    /// a network that passed ends, so a later failure raises it again ([`Raised`]); one still failing is not raised
    /// again.
    ///
    /// A network not checked yet ([`NotStarted::Unchecked`]) is asked on the first call, not after a first wait. The
    /// attempts made are answered whether or not the log took a raise, which is answered beside them: the first raise the
    /// log refused or couldn't take now, as [`Readers::start`], whose network stays out of its spell so the next attempt
    /// raises it again.
    pub fn recheck(
        &mut self,
        now: u64,
        history: &[(Receipt, Entry)],
        catalogue: &mut Catalogue,
        mut desk: RaiseDesk<'_>,
    ) -> (Vec<Rechecked>, Result<(), AppendFailure>) {
        let mut tried = Vec::new();
        let mut due: Vec<String> = self
            .standing
            .iter()
            .filter(|(network, why)| {
                self.listed.contains_key(network.as_str())
                    && can_pass_by_waiting(why)
                    // Due once its wait has passed, or where the clock went back past the longest wait: it fails
                    // closed, asking more, never less.
                    && self.retry.get(network.as_str()).is_none_or(|(_, next)| {
                        now >= *next || now < next.saturating_sub(RECHECK_AT_MOST)
                    })
            })
            .map(|(network, _)| network.clone())
            .collect();
        // A network whose reader passed and whose raise of it the log has not taken is asked again too, on the same waits:
        // it is listed only after its reader passes once more and the log has the record, and it never starves another.
        for network in &self.pending_started {
            let waiting = self
                .retry
                .get(network.as_str())
                .is_none_or(|(_, next)| now >= *next || now < next.saturating_sub(RECHECK_AT_MOST));
            if waiting && self.listed.contains_key(network.as_str()) && !due.contains(network) {
                due.push(network.clone());
            }
        }
        // One network in a call: each check can wait out a connect and an answer window, and the schedule runs this inside
        // its tick, whose bound a serial run of them could pass. The network waiting longest goes first (one never
        // asked, before any), so a network never starves another.
        due.sort_by_key(|network| self.retry.get(network).map_or(0, |(_, next)| *next));
        due.truncate(1);
        let mut announce_failed = Ok(());
        for network in due {
            let attempts = self.retry.get(&network).map_or(0, |(n, _)| *n) + 1;
            let passed = matches!(self.check(&network), Standing::Started);
            let why = match self.standing(&network) {
                Standing::NotStarted(why) => Some(why),
                _ => None,
            };
            let mut said = passed;
            if passed {
                // The log is told it started before the network is listed again, where it says it did not.
                match self.announce_started(&network, history, desk.lent()) {
                    Ok(()) => {
                        let _ = catalogue.list_public_network(&network, true, true);
                    }
                    Err(failure) => {
                        said = false;
                        announce_failed = Err(failure);
                    }
                }
            } else {
                self.pending_started.remove(&network);
            }
            if said {
                self.retry.remove(&network);
            } else {
                let wait = RECHECK_FIRST
                    .saturating_mul(1 << attempts.saturating_sub(1).min(16))
                    .min(RECHECK_AT_MOST);
                self.retry
                    .insert(network.clone(), (attempts, now.saturating_add(wait)));
            }
            tried.push(Rechecked {
                network,
                attempt: attempts,
                started: said,
                why,
            });
        }
        if tried.is_empty() {
            return (tried, Ok(()));
        }
        let names: Vec<String> = self.listed.keys().cloned().collect();
        let not_started: BTreeMap<String, NotStarted> = names
            .iter()
            .filter_map(|n| match self.standing(n) {
                Standing::NotStarted(why) => Some((n.clone(), why)),
                _ => None,
            })
            .collect();
        let raised = self
            .raised
            .raise(&names, &not_started, history, desk)
            .map(|_| ());
        (tried, announce_failed.and(raised))
    }

    /// Tells the operator `network`'s reader started, where the log's last raise about it says it didn't, or where an
    /// earlier try could not be taken (`T-030-17b`). Nothing to tell, nothing appended.
    fn announce_started(
        &mut self,
        network: &str,
        history: &[(Receipt, Entry)],
        desk: RaiseDesk<'_>,
    ) -> Result<(), AppendFailure> {
        if !self.pending_started.contains(network) && !Raised::says_not_started(history, network) {
            return Ok(());
        }
        match Raised::started(history, network, desk) {
            Ok(_) => {
                self.pending_started.remove(network);
                Ok(())
            }
            Err(failure) => {
                self.pending_started.insert(network.to_owned());
                Err(failure)
            }
        }
    }

    /// The deployment moved its host setting `setting` to `address`: Core checks each listed reader again there, as on
    /// opening ([`Readers::start`]), so a network started at the old address starts at the new one only on its
    /// reader's passing.
    ///
    /// # Errors
    ///
    /// As [`Readers::start`].
    pub fn move_host(
        &mut self,
        setting: &str,
        address: SocketAddr,
        history: &[(Receipt, Entry)],
        catalogue: &mut Catalogue,
        desk: RaiseDesk<'_>,
    ) -> Result<Vec<(String, NotStarted)>, AppendFailure> {
        self.put_host(setting, address);
        self.start(history, catalogue, desk)
    }

    /// Whether `network` is raised to the operator as not started, in the spell now running.
    pub fn is_raised(&self, network: &str) -> bool {
        self.raised.is_raised(network)
    }

    /// The questions Core put, the last few thousand, in the order put.
    pub fn put(&self) -> Vec<Put> {
        self.put.borrow().iter().cloned().collect()
    }

    /// A pass over the readers at Core's clock: each question asked once within it, its answer kept until the pass
    /// ends, when the pass is dropped. Core's grading and reversals each build theirs ([`super::Public::of`]).
    pub fn pass(&self) -> Pass<'_> {
        Pass {
            readers: self,
            kept: RefCell::new(BTreeMap::new()),
        }
    }

    /// Whether `network`'s listing names it by a chain id: an EVM network, whose movement ids take one canonical
    /// spelling ([`is_canonical_evm_movement`]).
    pub fn listed_by_chain_id(&self, network: &str) -> bool {
        self.listed
            .get(network)
            .is_some_and(|listing| matches!(listing.identity, NetworkIdentity::ChainId { .. }))
    }

    /// The reader that reads `network`, as its listing names it, and its version: what an `evidence` entry names.
    pub fn reader_of(&self, network: &str) -> Option<MovementReader> {
        self.listed.get(network).map(|listing| MovementReader {
            reader: listing.endpoint.reader.clone(),
            version: listing.version.clone(),
        })
    }

    /// A request id drawn from Core's random source: never a counter, and never all zero in its top half, which
    /// [`RequestId::from_random`] refuses (the source draws again).
    fn draw(&self) -> Option<RequestId> {
        for _ in 0..4 {
            let mut bytes = [0u8; 16];
            if !self.random.fill(&mut bytes) {
                return None;
            }
            if let Some(id) = RequestId::from_random(bytes) {
                return Some(id);
            }
        }
        None
    }

    /// Asks `network`'s reader `asked` once, whatever its standing, at `clock`: a test hook, never in a deployment's
    /// build (the review of round 1, L5). A pass asks only a started network's reader ([`Pass`]).
    ///
    /// # Errors
    ///
    /// Where no listing names `network`, or as [`Unreadable`] names.
    #[cfg(any(test, feature = "reader-test-hooks"))]
    pub fn question(
        &self,
        network: &str,
        asked: Asked,
        clock: &dyn Clock,
    ) -> Result<Answered, Unreadable> {
        let listing = self.listed.get(network).ok_or(Unreadable::NotListed)?;
        self.ask_listed(network, listing, asked, clock)
    }

    /// Asks `network`'s reader `asked` at Core's clock, where its reader started: unreadable otherwise, a network no
    /// listing names included.
    fn ask(&self, network: &str, asked: Asked) -> Result<Answered, Unreadable> {
        let clock = &*self.clock;
        let listing = self.listed.get(network).ok_or(Unreadable::NotListed)?;
        if self.standing.contains_key(network) {
            return Err(Unreadable::NotStarted);
        }
        let result = self.ask_listed(network, listing, asked, clock);
        let mut streaks = self.streaks.borrow_mut();
        let streak = streaks.entry(network.to_owned()).or_insert(0);
        *streak = if result.is_ok() {
            0
        } else {
            streak.saturating_add(1)
        };
        result
    }

    /// Asks each started reader its rules, as the reader's word that its finalised head is moving
    /// (`READER-HEAD-METRIC`): the question the start-up check asks, with no new one on the wire. What comes of it is
    /// what the metrics say of the head. Nothing here lists, unlists or raises anything: a reader that stands still is
    /// told on the metrics, and a restart or the re-check is what moves a network's standing.
    pub fn probe_heads(&self) {
        let now = self.clock.now().seconds;
        for network in self.listed.keys() {
            if self.standing.contains_key(network) {
                continue;
            }
            let result = self.ask(network, Asked::NetworkRules(NoDetail {}));
            let mut heads = self.heads.borrow_mut();
            let held = heads.get(network).copied();
            let (answered_at, last) = match result {
                Ok(_) => (Some(now), HeadAsk::Answered),
                Err(Unreadable::Reader(_)) => (held.and_then(|h| h.answered_at), HeadAsk::Refused),
                Err(_) => (held.and_then(|h| h.answered_at), HeadAsk::Unanswered),
            };
            heads.insert(network.clone(), HeadProbe { answered_at, last });
        }
    }

    /// What Core knows of each listed network's reader for the metrics: a reader that has not started is `started:
    /// false` (held off every route, so it is asked nothing); one that has is there once it has been asked, with the
    /// run of unreadable answers it ended on. A network no listing names has no entry. Each RPC pool's quorum equals
    /// its size, so one endpoint down turns its network's answers unreadable.
    pub fn reader_signals(&self) -> BTreeMap<String, ReaderSignal> {
        let streaks = self.streaks.borrow();
        let heads = self.heads.borrow();
        let now = self.clock.now().seconds;
        self.listed
            .keys()
            .filter_map(|network| {
                let signal = if self.standing.contains_key(network) {
                    ReaderSignal {
                        started: false,
                        streak: 0,
                        head: HeadSignal::Unprobed,
                    }
                } else {
                    let head = HeadSignal::of(heads.get(network).copied(), now);
                    ReaderSignal {
                        started: true,
                        // A reader asked only by the head probe is there from its first asking.
                        streak: match streaks.get(network) {
                            Some(streak) => *streak,
                            None if heads.contains_key(network) => 0,
                            None => return None,
                        },
                        head,
                    }
                };
                Some((network.clone(), signal))
            })
            .collect()
    }

    fn ask_listed(
        &self,
        network: &str,
        listing: &NetworkListing,
        asked: Asked,
        clock: &dyn Clock,
    ) -> Result<Answered, Unreadable> {
        let address = *self
            .hosts
            .get(listing.endpoint.host_setting.as_str())
            .ok_or(Unreadable::NoHost)?;
        if listing.reader.ca.algorithm != DigestAlgorithm::Sha256
            || listing.reader.ca.value.as_str() != self.tls.ca_sha256()
        {
            return Err(Unreadable::OtherCa);
        }
        let request = self.draw().ok_or(Unreadable::NoAnswer)?;
        let asked_at = clock.now();
        let question = ReaderQuestion {
            request: request.clone(),
            reader: listing.endpoint.reader.clone(),
            network: Id::new(network).ok_or(Unreadable::Malformed)?,
            deadline: later(asked_at, ANSWER_WINDOW).ok_or(Unreadable::Malformed)?,
            asked,
        };
        {
            let mut put = self.put.borrow_mut();
            if put.len() == NOTED {
                put.pop_front();
            }
            put.push_back(Put {
                request,
                network: network.to_owned(),
                asked: question.asked.clone(),
            });
        }
        let bytes = serde_json::to_vec(&question).map_err(|_| Unreadable::Malformed)?;
        let answer = self.exchange(address, listing, &bytes)?;
        // Core's own clock when the answer reached it: the deadline is held to it, never to the host's.
        let arrived = clock.now().timestamp().ok_or(Unreadable::Malformed)?;
        if answer.is_empty() {
            return Err(Unreadable::NoAnswer);
        }
        let statement: Statement<ReaderAnswer> =
            serde_json::from_slice(&answer).map_err(|_| Unreadable::Malformed)?;
        rutent_prov::catalogue::verify_envelope(
            &listing.reader.statement_key,
            &statement.signature.value,
            &answer,
        )
        .map_err(|_| Unreadable::NotSigned)?;
        let expected = Expected {
            deployment: &self.deployment,
            versions: &self.versions,
            key: &listing.reader.statement_key,
            version: &listing.version,
        };
        check_reader_answer(&question, &statement, &expected, &arrived)
            .map_err(Unreadable::Refused)?;
        match statement.statement.answer {
            Answered::Unreadable { why } => Err(Unreadable::Reader(why)),
            answered => Ok(answered),
        }
    }

    /// One question over the mTLS link to `address`, the host held to the operator's CA and the listed subject name:
    /// the answer's bytes, empty where the host had nothing to sign. The whole exchange is bounded by
    /// [`ANSWER_WINDOW`] on the operating system's clock.
    fn exchange(
        &self,
        address: SocketAddr,
        listing: &NetworkListing,
        question: &[u8],
    ) -> Result<Vec<u8>, Unreadable> {
        let name = ServerName::try_from(listing.reader.subject_name.as_str().to_owned())
            .map_err(|_| Unreadable::Unreachable)?;
        let until = Instant::now() + ANSWER_WINDOW;
        let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(10))
            .map_err(|_| Unreadable::Unreachable)?;
        if let Ok(local) = tcp.local_addr() {
            let mut sources = self.sources.borrow_mut();
            if sources.len() == LINK_SOURCES {
                sources.pop_front();
            }
            sources.push_back(local);
        }
        let connection = ClientConnection::new(Arc::clone(&self.tls.client), name)
            .map_err(|_| Unreadable::Unreachable)?;
        let mut stream = StreamOwned::new(connection, Bounded { tcp, until });
        write_frame(&mut stream, question).map_err(|_| Unreadable::Unreachable)?;
        match read_frame(&mut stream) {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) => Ok(Vec::new()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(Unreadable::Malformed),
            Err(_) => Err(Unreadable::Unreachable),
        }
    }
}

/// A connection bounded as a whole: each read and write waits only for what is left until `until`, and none starts
/// past it, so a peer that trickles bytes can't stretch one exchange past its bound (the review of round 1, L4).
struct Bounded {
    tcp: TcpStream,
    until: Instant,
}

impl Bounded {
    fn left(&self) -> io::Result<Duration> {
        self.until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "the exchange's bound passed"))
    }
}

impl io::Read for Bounded {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let left = self.left()?;
        self.tcp.set_read_timeout(Some(left))?;
        io::Read::read(&mut self.tcp, bytes)
    }
}

impl io::Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let left = self.left()?;
        self.tcp.set_write_timeout(Some(left))?;
        io::Write::write(&mut self.tcp, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::Write::flush(&mut self.tcp)
    }
}

/// The time `window` after `at`, as a timestamp.
fn later(at: Reading, window: Duration) -> Option<Timestamp> {
    Reading {
        seconds: at.seconds.checked_add(window.as_secs())?,
        nanos: at.nanos,
    }
    .timestamp()
}

/// The link's frame: its length as four little-endian bytes, then its bytes (the reader host's `link`).
fn write_frame(out: &mut impl io::Write, bytes: &[u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame too long"))?;
    out.write_all(&length.to_le_bytes())?;
    out.write_all(bytes)?;
    out.flush()
}

/// One frame of at most [`MAX_ANSWER`] bytes, or `None` at the end of the stream; a longer one is refused from its
/// length alone.
fn read_frame(input: &mut impl io::Read) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0u8; 4];
    match input.read_exact(&mut length) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_ANSWER {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
    }
    let mut bytes = vec![0u8; length];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

/// One pass over the readers (`T-020-60` (3)): each question asked once, its answer kept until the pass is dropped.
pub struct Pass<'a> {
    readers: &'a Readers,
    kept: RefCell<BTreeMap<(String, String), Result<Answered, Unreadable>>>,
}

impl Pass<'_> {
    fn answer(&self, network: &str, asked: Asked) -> Result<Answered, Unreadable> {
        let key = (
            network.to_owned(),
            serde_json::to_string(&asked).unwrap_or_default(),
        );
        if let Some(kept) = self.kept.borrow().get(&key) {
            return kept.clone();
        }
        let answered = self.readers.ask(network, asked);
        self.kept.borrow_mut().insert(key, answered.clone());
        answered
    }

    /// The adapter this pass reads through.
    pub fn readers(&self) -> &Readers {
        self.readers
    }
}

/// The evidence checker's rules, from a reader's.
fn rules_of(finality: &Finality, reorg: &ReorgRule) -> NetworkRules {
    NetworkRules {
        finality: match finality {
            Finality::Instant(_) => rutent_evidence::Finality::Instant,
            Finality::Confirmations { count } => {
                rutent_evidence::Finality::Confirmations(count.get())
            }
            Finality::Checkpoint(_) => rutent_evidence::Finality::Checkpoint,
        },
        reorg: match reorg {
            ReorgRule::Never(_) => rutent_evidence::ReorgRule::Never,
            ReorgRule::DepthBound { depth } => rutent_evidence::ReorgRule::DepthBound(depth.get()),
            ReorgRule::UntilFinal(_) => rutent_evidence::ReorgRule::UntilFinal,
        },
    }
}

fn movement_of(m: &rutent_contracts::reader::Movement) -> rutent_evidence::Movement {
    rutent_evidence::Movement {
        destination: m.destination.as_str().to_owned(),
        asset: m.asset.as_str().to_owned(),
        amount: m.amount.as_str().to_owned(),
    }
}

/// Each listed network, as its reader answers it in this pass: a network no listing names is unreadable, never "no
/// record" (the review of round 1, M2, reversing the round's departure), so nothing on it settles.
impl PublicRecords for Pass<'_> {
    fn rules(&self, network: &str) -> Result<Option<NetworkRules>, Unreadable> {
        match self.answer(network, Asked::NetworkRules(NoDetail {}))? {
            Answered::NetworkRules { rules } => Ok(Some(rules_of(&rules.finality, &rules.reorg))),
            _ => Err(Unreadable::Malformed),
        }
    }

    fn status(&self, network: &str, id: &MovementId) -> Result<Status, Unreadable> {
        let movement = Id::new(id.as_str()).ok_or(Unreadable::Unstated)?;
        match self.answer(network, Asked::MovementStatus { movement })? {
            Answered::MovementStatus { standing } => Ok(match standing {
                Stood::Unknown(_) => Status::Unknown,
                Stood::Pending(m) => Status::Pending(movement_of(&m)),
                Stood::Final(m) => Status::Final(movement_of(&m)),
                Stood::ReorgedOut(_) => Status::ReorgedOut,
            }),
            _ => Err(Unreadable::Malformed),
        }
    }

    fn movement(&self, network: &str, matching: &Matching) -> Result<Option<Moved>, Unreadable> {
        let read_by = self
            .readers
            .reader_of(network)
            .ok_or(Unreadable::NotListed)?;
        // A question no reader can match by (no reported transaction and not both addresses) isn't asked: the segment
        // has no public match (`T-031-09`).
        let Some(asked) = matching.asked() else {
            return Ok(None);
        };
        match self.answer(network, asked)? {
            Answered::MovementOf {
                movement: None,
                ambiguous: None,
            } => Ok(None),
            Answered::MovementOf {
                movement: None,
                ambiguous: Some(candidates),
            } => Err(Unreadable::Ambiguous(candidates)),
            Answered::MovementOf {
                movement: Some(tied),
                ambiguous: None,
            } => {
                if self.readers.listed_by_chain_id(network)
                    && !is_canonical_evm_movement(tied.id.as_str())
                {
                    return Err(Unreadable::NotCanonical);
                }
                Ok(Some(Moved {
                    id: MovementId::new(tied.id.as_str()).ok_or(Unreadable::Unstated)?,
                    destination: tied.destination.as_str().to_owned(),
                    read_by,
                }))
            }
            _ => Err(Unreadable::Malformed),
        }
    }

    /// The spelling the network's listing in force names, whatever its reader's standing: a listing is Core's own,
    /// from its log, never the reader's word.
    fn spelling(&self, network: &str, asset: &str) -> Result<Option<Id>, Unreadable> {
        let listing = self
            .readers
            .listed
            .get(network)
            .ok_or(Unreadable::NotListed)?;
        Ok(listing.spelling_of(asset).cloned())
    }
}

/// Whether `id` is an EVM movement's one canonical spelling (`T-031-03`, `T-031-09`): the transaction's hash as `0x`
/// and 64 lower-case hexadecimal characters, `:`, then the transfer's position among its transaction's own logs in
/// decimal with no leading zeros.
pub fn is_canonical_evm_movement(id: &str) -> bool {
    let Some((hash, index)) = id.split_once(':') else {
        return false;
    };
    let Some(hex) = hash.strip_prefix("0x") else {
        return false;
    };
    hex.len() == 64
        && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && !index.is_empty()
        && index.bytes().all(|b| b.is_ascii_digit())
        && (index == "0" || !index.starts_with('0'))
        && index.parse::<u64>().is_ok()
}

/// Every public network the log lists now, in the order first listed: each decided `list_public_network` carried out,
/// a later one of the same network taking its place, and a later `delist_public_network` carried out taking it off.
/// What a reopened Core lists its readers from (`T-020-60` (7)).
pub fn listings_of(history: &[(Receipt, Entry)]) -> Vec<PublicNetwork> {
    let done: Vec<&Receipt> = history
        .iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(VerifiedEntry {
                what: What::Result { effect },
                outcome: Outcome::Done {},
                ..
            }) => Some(effect),
            _ => None,
        })
        .collect();
    let mut listed: Vec<PublicNetwork> = Vec::new();
    for (receipt, entry) in history {
        let Entry::Verified(VerifiedEntry {
            what:
                What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            change,
                            public_network: Some(network),
                            ..
                        },
                    ..
                },
            ..
        }) = entry
        else {
            continue;
        };
        if !done.contains(&receipt) {
            continue;
        }
        let at = listed.iter().position(|n| n.network == network.network);
        match (change, at) {
            (CatalogueChange::ListPublicNetwork, Some(at)) => listed[at] = (**network).clone(),
            (CatalogueChange::ListPublicNetwork, None) => listed.push((**network).clone()),
            (CatalogueChange::DelistPublicNetwork, Some(at)) => {
                listed.remove(at);
            }
            _ => {}
        }
    }
    listed
}

/// Why a delisting of `network` is refused (#343's review, L7; #346's review, L3): a network no listing names has
/// nothing to delist, and a network anything of Core's is at (`in_use`, [`listing::in_use`]: value resting there, a
/// segment not final, a reversal owed, an open or quoted order whose route names it) keeps its standing while it is, as
/// a node does under `T-020-66`'s unlist rule. Only a caller policy permitted is told either (`T-020-68`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelistRefused {
    /// No listing in force names it.
    NeverListed,
    /// Something of Core's is at it: value resting there, a segment not final, a reversal owed, or an open or quoted
    /// order whose route names it.
    InUse,
}

/// Whether `network` may be delisted now, given the listings in force and whether anything of Core's is at it.
///
/// # Errors
///
/// As [`DelistRefused`] names.
pub fn may_delist(
    listed: &[PublicNetwork],
    network: &str,
    in_use: bool,
) -> Result<(), DelistRefused> {
    if !listed.iter().any(|n| n.network.as_str() == network) {
        return Err(DelistRefused::NeverListed);
    }
    if in_use {
        return Err(DelistRefused::InUse);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Every `.rs` file under `dir`.
    fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("the source tree") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// A host that trickles a frame a byte at a time can't hold one exchange past its bound: each read waits only for
    /// what is left of it (the review of round 1, L4).
    // verifies: REQ-MDL-11
    #[test]
    fn exchange_with_a_host_that_trickles_its_answer_ends_at_its_bound() {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = listener.local_addr().expect("its address");
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().expect("Core's connection");
            // A frame of a thousand bytes, announced, then a byte every 100 ms: 100 s in all, unbounded per read.
            let _ = peer.write_all(&1000u32.to_le_bytes());
            for _ in 0..1000 {
                if peer.write_all(&[0]).is_err() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
        let tcp = std::net::TcpStream::connect(address).expect("connected");
        let started = std::time::Instant::now();
        let mut bounded = super::Bounded {
            tcp,
            until: started + std::time::Duration::from_millis(700),
        };
        let read = super::read_frame(&mut bounded);
        let took = started.elapsed();
        assert!(read.is_err(), "the frame never completes inside the bound");
        assert!(
            took < std::time::Duration::from_secs(3),
            "the exchange ends at its bound, not per byte: {took:?}"
        );
        drop(bounded);
        let _ = server.join();
    }

    // verifies: DEC-28
    #[test]
    fn core_makes_a_request_id_only_from_its_random_source() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        // Every way to make a request id other than from random bytes (#343's review, L5; the check of T-020-59): its
        // checked constructor, its conversion from text, and its deserialisation on its own.
        let banned = [
            ["RequestId", "::new("].concat(),
            ["RequestId", "::try_from("].concat(),
            ["RequestId", "::deserialize("].concat(),
            ["::<Request", "Id>("].concat(),
            [": Request", "Id = serde"].concat(),
        ];
        let mut drawn = 0;
        for file in files {
            let text = std::fs::read_to_string(&file).expect("a source file");
            for ban in &banned {
                assert!(
                    !text.contains(ban.as_str()),
                    "{} makes a request id by `{ban}`",
                    file.display()
                );
            }
            drawn += text
                .matches(["RequestId", "::from_random("].concat().as_str())
                .count();
        }
        assert_eq!(
            drawn, 1,
            "one draw, from Core's random source, makes every request id"
        );
    }
}
