//! Evidence and closing: each segment's evidence graded through `CMP-EVIDENCE` and recorded.
//!
//! Declared by `T-020-01`; `T-020-09` owns it, and only its owning row edits it (`PLAN.md` §4.4).
//!
//! [`Evidenced`] is the grading the segments call once a result counts ([`Grading`]). It answers the entries a
//! segment's `segment_settled` rests on, or why it doesn't settle yet; the segments append them, each once.
//!
//! - **Graded through `CMP-EVIDENCE`** (`REQ-ORD-39`, `DEC-13`). The result's pieces are graded by
//!   [`grade_outcome`] against the grade its provider declared. A claim of grade 1 or 2 is backed only by the check
//!   of the segment's own public movement, the one its network ties to the segment's transaction
//!   ([`PublicRecords::movement`]); an unbacked claim is a statement. The `evidence` entry says the grade and whose
//!   it is: for a public record, the network Core checked, whatever the piece names, and the `movement`; otherwise
//!   the provider, whose word or signature it is. A segment's movement is held to the route's one destination only
//!   at a final deposit (`DEC-13`); elsewhere the destination the network's matching gives is taken as the
//!   segment's, so that tie rests on each network's matching (`F-031`). The amount compared is what the provider
//!   says the segment gave out; whether a network shows a movement gross or net of a fee is that network's
//!   matching too (`F-031`).
//! - **A part closes at its final deposit** on a final public record of the deposit's movement to the route's one
//!   destination (its account, its to asset, what the deposit gave out), checked by [`public_record_check`], plus the
//!   reserve's signed statement, its result, which `judge` verified (provider-role's README: the result's envelope
//!   is the reserve's "signed statement for its own book"). Two `evidence` entries say whose each is: the network's,
//!   which `segment_settled` cites and which names the movement, and the reserve's, at the grade its own pieces earn.
//!   Without the public record the deposit doesn't settle: a statement alone closes no order (`REQ-ORD-33`), and the
//!   log refuses one that does (`final-deposit-closes-on-a-public-record`). A deposit to a rail declared private
//!   closes on the public movement into the private node instead, the movement naming the node, plus the reserve's
//!   statement, and records no replay (`REQ-ORD-41`). A final deposit to a reserve whose destination Core can read
//!   no public record of, and which no publisher declares private, isn't routed to ([`Grading::can_close`]).
//! - **Within a private node** (`REQ-ORD-33`). A segment whose two ends are private settles on its provider's
//!   evidence (private nodes rest on grades 3 and 4 by necessity, ADR-0007); where the value leaves the private nodes
//!   on a final public record and the node's replay is consistent with it, each such segment is recorded as closing
//!   on the public movements into and out of the node, an `evidence` entry for each, whose the network's, naming the
//!   movement and the node. A node the replay caught disagreeing gets none.
//! - **Replay on the way out** (`REQ-ORD-41`, `DEC-24`). Where a segment takes the value from a private node onto a
//!   public one, the private nodes it passed through since it last left a public node are replayed by
//!   [`replay_route`], each publisher's record of the segments inside its node ([`Books`]) in route order, against
//!   the public movement out and the outcome the provider stated, and a `replay` entry records what was found: a
//!   match as consistency with the exit, never proof, each mismatch with its node, or every node that recorded
//!   nothing; it rests on the exit's result and names the movement out.
//!   On a route through two private nodes with a public node between them, each is replayed in turn, as the value
//!   leaves it; two adjacent ones are replayed together, as one passes the value to the other. A mismatch is
//!   recorded and stops nothing: replay detects, it doesn't prove (`THR-131`).
//! - **A private rail's close** (`REQ-ORD-33`, `REQ-CAT-23`). The movement into a private rail is tied only where the
//!   node the value leaves has a holding account in force, which the question names as the sender, and the reported
//!   transaction holds exactly one transfer of the asset and amount from it; otherwise the deposit waits. The operator is
//!   told at once of a missing holding account or of several transfers, and of none once the stuck watch finds the
//!   segment past its time, since an EVM reader answers a transaction it has not read yet as one holding none. A read
//!   that fails holds and releases nothing. It rests on the transaction the provider reported.
//! - **One movement, one segment** (`REQ-ORD-38`). Each public record names its movement, so the log refuses a second
//!   segment relying on one (`movement-evidences-one-segment`), and [`Closing`], which keeps across orders which
//!   segment each movement evidences, is rebuilt from the log after a restart ([`Closing::recorded`]). The movement a
//!   final deposit closes on into a private rail evidences that segment alone, whatever else its order holds. A movement
//!   already evidencing another order's segment backs nothing for a second: that segment is graded on its other
//!   evidence, so it is recorded as its provider's word unless that grades higher, and a final deposit on it doesn't
//!   close. Each order keeps its own segment.
//! - **Value rests only in a holding account** (`INV-5`) and **no provider below the floor** (`REQ-ORD-39`):
//!   [`admits`], which the segments call before handing a segment over, holds it to the catalogue as it stands.
//! - **A fee record per settled segment** (`REQ-AUD-11`): [`fees`], attributed to its provider and, on a part's final
//!   deposit, to the operator, whose fee that provider keeps back, carrying what the provider stated of billing it
//!   separately, and nothing where it said nothing. Nothing here or in the log sums them: no balance.

use std::collections::BTreeMap;

mod price;
mod public_end;
pub mod publishers;
pub mod readers;

pub use price::{PriceDesk, Reported, RouteRun, Unreported, report_logged_price, report_price};
pub use readers::{Pass, Readers, Unreadable};

/// The public records Core's grading and reversals read (the review of `T-020-60`'s round 1, M1): Core's own pass over
/// its adapter for each listed network's reader ([`Public::of`]), built by Core from the [`Readers`] it holds, so no
/// deployment hands Core a `PublicRecords` of its own. With the `reader-test-hooks` feature alone, which only the
/// tests enable, a stand-in's records are read in its place (`Public::stand_in`).
pub struct Public<'a>(PublicIs<'a>);

enum PublicIs<'a> {
    Pass(Pass<'a>),
    #[cfg(any(test, feature = "reader-test-hooks"))]
    Stand(&'a dyn PublicRecords),
}

impl<'a> Public<'a> {
    /// One pass over Core's `readers`, at Core's clock: each question asked once in it, its answers dropped with it
    /// (`T-020-60` (3)).
    pub fn of(readers: &'a Readers) -> Self {
        Public(PublicIs::Pass(readers.pass()))
    }

    /// A stand-in's records in place of Core's readers: a test hook, never in a deployment's build.
    #[cfg(any(test, feature = "reader-test-hooks"))]
    pub fn stand_in(records: &'a dyn PublicRecords) -> Self {
        Public(PublicIs::Stand(records))
    }

    fn records(&self) -> &dyn PublicRecords {
        match &self.0 {
            PublicIs::Pass(pass) => pass,
            #[cfg(any(test, feature = "reader-test-hooks"))]
            PublicIs::Stand(records) => *records,
        }
    }
}

impl PublicRecords for Public<'_> {
    fn rules(&self, network: &str) -> Result<Option<NetworkRules>, Unreadable> {
        self.records().rules(network)
    }

    fn status(&self, network: &str, id: &MovementId) -> Result<Status, Unreadable> {
        self.records().status(network, id)
    }

    fn movement(&self, network: &str, matching: &Matching) -> Result<Option<Moved>, Unreadable> {
        self.records().movement(network, matching)
    }

    fn spelling(&self, network: &str, asset: &str) -> Result<Option<Id>, Unreadable> {
        self.records().spelling(network, asset)
    }
}

use rutent_contracts::core_internal::calls::AppendFailure;
use rutent_contracts::core_internal::{
    About, Actor, Entry, FeeTo, MismatchKind, MovementReader, Outcome, PublicMovement, RailNotTied,
    Receipt, ReplayFound, ReplayMismatch, TimeSource, VerifiedEntry, VerifiedKind, What, When,
    closes_into_a_rail,
};
use rutent_contracts::provider_role::{
    ConversionOutcome, Denomination, EvidenceGrade, EvidencePiece, InnerSegments, NodeRef,
    Operation as ProviderOperation, Payouts, PublicTransaction, ReserveMovementOutcome, ResultBody,
    Statement, TransferOutcome,
};
use rutent_contracts::router_api::{Amount, Id, Operation, OperationKind, Timestamp};
use rutent_evidence::replay::{
    Mismatch, NodeRecord, PublicExit, RecordedSegment, Replay, RouteEnd, Stated, Unreplayable,
    replay_route,
};
use rutent_evidence::{
    Check, Claim, Expected, GradeExt, MovementId, NetworkRules, PublicNetwork, Status, Unmatched,
    grade_outcome, public_record_check, verify_movement,
};
use rutent_prov::catalogue::{Catalogue, Category, Endpoint, Instant, TupleKey};

use crate::segments::{Graded, Grading, RaiseDesk, RecordWanted, Short, ToGrade, ToKeep};
use crate::snapshot::RouteRefusal;

/// A segment's movement on a public network, as that network ties it to the segment's transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// The movement's identifier on its network.
    pub id: MovementId,
    /// Where it went, as the network records it.
    pub destination: String,
    /// The reader that read it, and its version, as the network's listing names them (`REQ-AUD-4`, `T-020-60`): what
    /// every entry naming the movement names.
    pub read_by: MovementReader,
}

/// What Core matches a segment's movement by on a public network (`T-031-09`, `DEC-13`): the reader contract's
/// `movement_of` question, less its network. A holding account at a public node is shared by every order that rests
/// there, so its address alone never singles out a segment's movement: the reader verifies the transaction the provider
/// reported, or, where none was, finds the one transfer of the asset and exact amount between both addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matching {
    /// The segment's transaction, Core's own.
    pub transaction: Id,
    /// The asset, by its id on the network.
    pub asset: Id,
    /// The amount the segment moved there.
    pub amount: Amount,
    /// The address the movement reaches, where Core knows it: the route's destination at a part's final deposit, or
    /// the holding account's where the segment leaves value at a public node. A final deposit into a private rail
    /// names none: it is matched at its public source side.
    pub to: Option<Id>,
    /// The address it leaves, where Core knows it: the holding account's where the segment takes value from one.
    pub from: Option<Id>,
    /// The on-chain transaction the segment's provider reported, as its result names it.
    pub reported: Option<PublicTransaction>,
}

impl Matching {
    /// The question a reader is asked, where it is one a reader can match by: a reported transaction, or both
    /// addresses (`Asked::check`). `None` otherwise, and the segment has no public match. Core names every address it
    /// knows, so a question with neither, a withdrawal from a customer's account, rests on the reported transaction
    /// alone: a residual until reserves register their receiving addresses (the milestone reviewer, 2026-12-03).
    pub fn asked(&self) -> Option<rutent_contracts::reader::Asked> {
        let asked = rutent_contracts::reader::Asked::MovementOf {
            transaction: self.transaction.clone(),
            asset: self.asset.clone(),
            amount: self.amount.clone(),
            to: self.to.clone(),
            from: self.from.clone(),
            reported: self.reported.clone(),
        };
        asked.check().ok().map(|()| asked)
    }
}

/// The public networks Core reads, and how each ties a movement to a segment: each network's finality, reorg rule and
/// movement-to-segment matching are its own task when it joins the catalogue (`DEC-13`, `F-031`). Core holds a
/// final deposit's movement to the route's one destination whatever the matching says.
///
/// What Core records of a movement, and what "one movement, one segment" compares, is the network's label and the
/// movement's id as given here, so an implementation gives one label per chain, whatever node names it, and one
/// canonical spelling of each movement's id (a transaction hash in one case, with or without its prefix, never both):
/// two spellings of one movement would be two movements to the log (`movement-evidences-one-segment`).
///
/// It stays Core's seam (`REQ-MOD-3`, `DEC-28`), and Core implements it itself: its adapter for each listed network's
/// reader service, read one pass at a time ([`readers::Pass`]). Each call answers the reader's answer or
/// [`Unreadable`], which settles nothing and grades nothing down.
pub trait PublicRecords {
    /// The finality and reorg rules of the public network named `network`; `None` for one Core reads no record of
    /// (no listing names it).
    ///
    /// # Errors
    ///
    /// Where its reader is unreadable now.
    fn rules(&self, network: &str) -> Result<Option<NetworkRules>, Unreadable>;

    /// What `network` knows of the movement `id` now. Read-only.
    ///
    /// # Errors
    ///
    /// Where its reader is unreadable now.
    fn status(&self, network: &str, id: &MovementId) -> Result<Status, Unreadable>;

    /// The movement on `network` that the segment `matching` describes made, matched as [`Matching`] says (`T-031-09`);
    /// `None` where the network ties none to it, or where `matching` names nothing a reader can match by.
    ///
    /// # Errors
    ///
    /// Where its reader is unreadable now, where several movements match equally ([`Unreadable::Ambiguous`]), or where
    /// the movement tied isn't its network's canonical spelling ([`Unreadable::NotCanonical`]).
    fn movement(&self, network: &str, matching: &Matching) -> Result<Option<Moved>, Unreadable>;

    /// How `network` spells the route asset `asset` on chain, as the network's listing in force names it (its
    /// `assets`): what Core asks the network's reader about, and what it holds the movement the reader answers to. `None`
    /// where the listing names no spelling of it: Core asks the reader nothing of that asset, never a guess at its
    /// spelling, and grades nothing on the network.
    ///
    /// # Errors
    ///
    /// Where no listing in force names the network ([`Unreadable::NotListed`]).
    fn spelling(&self, network: &str, asset: &str) -> Result<Option<Id>, Unreadable>;
}

/// One public network, as `CMP-EVIDENCE` reads it, through [`PublicRecords`]: its rules, and where each movement the
/// grading checks stands, each read before the check, so an unreadable reader stops the grading before anything is
/// checked.
struct Network {
    name: String,
    rules: NetworkRules,
    statuses: BTreeMap<MovementId, Status>,
}

impl PublicNetwork for Network {
    fn network(&self) -> &str {
        &self.name
    }

    fn rules(&self) -> NetworkRules {
        self.rules
    }

    fn status(&self, id: &MovementId) -> Status {
        self.statuses.get(id).cloned().unwrap_or(Status::Unknown)
    }
}

/// `net`, each movement of the token the network spells `spelled` read as the route's asset `asset`: what a replay of
/// private nodes' records, which name the route's asset, holds the network's exit to. Any other token's movement is
/// read under a name no route asset can take (its spelling behind a `~`, which no identifier holds), so it is still
/// another asset than the route's, even where a route asset's id is itself another token's spelling on the network, as
/// a Substrate asset number can be (the clean review of #639, finding 5).
fn in_route_terms(mut net: Network, spelled: &str, asset: &str) -> Network {
    for status in net.statuses.values_mut() {
        if let Status::Pending(movement) | Status::Final(movement) = status {
            movement.asset = if movement.asset == spelled {
                asset.to_owned()
            } else {
                format!("~{}", movement.asset)
            };
        }
    }
    net
}

/// The [`Short`] a reader's `why` makes of a read of `network`.
fn unread(network: &str) -> impl Fn(Unreadable) -> Short + '_ {
    move |why| Short::ReaderUnreadable {
        network: network.to_owned(),
        why,
    }
}

/// `name`, as its records stand for the movements `ids`: `None` for a network Core reads no record of.
fn network_of(
    records: &dyn PublicRecords,
    name: &str,
    ids: &[&MovementId],
) -> Result<Option<Network>, Short> {
    let Some(rules) = records.rules(name).map_err(unread(name))? else {
        return Ok(None);
    };
    let mut statuses = BTreeMap::new();
    for id in ids {
        let status = records.status(name, id).map_err(unread(name))?;
        statuses.insert((*id).clone(), status);
    }
    Ok(Some(Network {
        name: name.to_owned(),
        rules,
        statuses,
    }))
}

/// What a private node's publisher recorded of the segments inside it, as the assembly reads it from the publishers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// The segments, as `CMP-EVIDENCE`'s [`RecordedSegment`] states each, in the order asked.
    pub segments: Vec<RecordedSegment>,
    /// The publisher's signed `inner-segments` records those segments were read from, whole, one for each provider of
    /// the node that recorded any of them (`T-020-32`): what closing appends as a stated entry and cites.
    pub records: Vec<Statement<InnerSegments>>,
}

/// The private nodes' publishers' records of the segments inside their nodes (`REQ-ORD-41`): provider-role's
/// `inner-segments` statement, whole, so closing can append it (`T-020-32`) and `CMP-EVIDENCE`'s [`RecordedSegment`]
/// is what the replay reads of it. The assembly reads it from each publisher.
pub trait Books {
    /// What the publisher of private node `node` recorded of the segments inside it that ran under `transactions`,
    /// in the order they ran; `None` where it recorded nothing.
    fn recorded(&self, node: &str, transactions: &[Id]) -> Option<Recorded>;

    /// Hands the books what `provider`, a provider of `node`'s publisher, answered when Core asked it for its record of
    /// the node for `order`'s segments, taken as one ([`publishers::taken`]). Each answer covers one order's
    /// transactions, so the books keep a record for each provider, node and order, whole as the provider signed it (what
    /// closing cites), the last for each: one order's read never drops another's, and a segment that waits keeps the
    /// record it took (`T-020-58`, the review's M3). Books rebuild from the next asking after a restart. Books that are
    /// given nothing (a fixed listing) ignore it.
    fn took(&self, provider: &str, node: &str, order: &str, record: Statement<InnerSegments>) {
        let _ = (provider, node, order, record);
    }

    /// Drops what the books hold for `order` at `node`: its segments there have settled and their records have been
    /// kept and cited, so a later grading needs none of them (it reads again what it needs), and a grading's scan covers
    /// the orders still in flight and no others (`T-020-58`, the review's L-e).
    fn forget(&self, order: &str, node: &str) {
        let _ = (order, node);
    }
}

/// What grading kept of one settled segment, for the segments after it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    transaction: Id,
    result: Receipt,
    /// Its own public movement, where a final public record of it evidences it: the network, the movement and the
    /// reader that read it.
    movement: Option<(String, MovementId, MovementReader)>,
}

/// A segment that took a public movement: its order and segment, and whether it took it as a private node's
/// movement in or out, which each segment inside the node takes alike, of its one order (`REQ-ORD-33`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Taker {
    order: String,
    segment: String,
    node: bool,
    /// The taker closed a final deposit into a private rail on it: it is that segment's alone.
    rail: bool,
}

/// A movement the log admitted before one movement evidenced one segment: a final deposit closed on it into a private
/// rail and another segment of the same order names it too. Core opens on such a log, takes what it holds, and reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedRailClose {
    /// The order.
    pub order: String,
    /// The network.
    pub network: String,
    /// The movement's id on it.
    pub movement: String,
    /// The segments whose evidence names it.
    pub segments: Vec<String>,
}

impl SharedRailClose {
    /// The line the host writes for it as it reopens.
    pub fn line(&self) -> String {
        format!(
            "rutent-core: ALERT reopened with a movement that closed a final deposit into a private rail and evidences another segment too, admitted before one movement evidenced one segment: order={} network={} movement={} segments={}",
            self.order,
            self.network,
            self.movement,
            self.segments.join(",")
        )
    }
}

/// Core's record of the evidence it relied on, across orders: every public movement Core checked and which segments
/// took it, and what each settled segment's grading found. It takes a movement exactly as the log does
/// (`movement-evidences-one-segment`): a segment of another order never takes one taken, and one of the same order
/// only as a node's movement in or out, and never the movement a final deposit closed on into a private rail, which is
/// that segment's alone. The production assembly keeps it as durably as `Segments` (`F-030`); after a
/// restart [`Closing::recorded`] rebuilds it from the log, which names every movement Core checked.
#[derive(Debug, Clone, Default)]
pub struct Closing {
    relied: BTreeMap<(String, String), Vec<Taker>>,
    seen: BTreeMap<(String, String), Seen>,
    /// The mismatches at non-final public ends found and not raised and recorded yet (`T-020-22`).
    unraised: public_end::Unraised,
}

impl Closing {
    /// Nothing relied on yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Core's record rebuilt from the log's `history`, as after a restart: every movement an `evidence` entry names,
    /// with the segment that took it, and each settled segment's transaction, result and own movement, read from the
    /// evidence `segment_settled` cites and the result's stated entry it rests on.
    pub fn recorded(history: &[(Receipt, Entry)]) -> Self {
        let mut closing = Self::new();
        closing.unraised = public_end::Unraised::rebuilt(history);
        let verified = |e: &Entry| match e {
            Entry::Verified(v) => Some(v.what.clone()),
            Entry::Stated(_) => None,
        };
        let cited: Vec<String> = history
            .iter()
            .filter_map(|(_, e)| match verified(e)? {
                What::Input { input } => match input.observed {
                    rutent_contracts::state_machine::Observed::SegmentSettled { evidence } => {
                        Some(evidence.as_str().to_owned())
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        for (_, entry) in history {
            let Some(What::Evidence {
                evidence,
                order,
                segment,
                rests_on,
                movement,
                ..
            }) = verified(entry)
            else {
                continue;
            };
            let key = (order.as_str().to_owned(), segment.as_str().to_owned());
            if let Some(m) = &movement {
                let rail = closes_into_a_rail(history, m, &order, &segment);
                closing.take(
                    m.network.as_str(),
                    m.id.as_str(),
                    &key,
                    m.node.is_some(),
                    rail,
                );
            }
            let own = movement.filter(|m| m.node.is_none());
            if !cited.contains(&evidence.as_str().to_owned()) {
                continue;
            }
            let transaction = rests_on.iter().find_map(|r| {
                history.iter().find_map(|(receipt, e)| match e {
                    Entry::Stated(s) if receipt == r => s.about.as_ref()?.transaction.clone(),
                    _ => None,
                })
            });
            if let (Some(transaction), Some(result)) = (transaction, rests_on.first()) {
                closing.seen.insert(
                    key,
                    Seen {
                        transaction,
                        result: result.clone(),
                        movement: own.and_then(|m| {
                            Some((
                                m.network.as_str().to_owned(),
                                MovementId::new(m.id.as_str())?,
                                m.read_by,
                            ))
                        }),
                    },
                );
            }
        }
        closing
    }

    /// The movements this record holds as both a private rail's close and another segment's evidence: none unless the
    /// log it was rebuilt from admitted one before the rule.
    pub fn shared_rail_closes(&self) -> Vec<SharedRailClose> {
        let mut shared = Vec::new();
        for ((network, movement), takers) in &self.relied {
            for rail in takers.iter().filter(|t| t.rail) {
                let mut segments: Vec<String> = takers
                    .iter()
                    .filter(|t| t.order == rail.order)
                    .map(|t| t.segment.clone())
                    .collect();
                segments.sort();
                segments.dedup();
                let found = SharedRailClose {
                    order: rail.order.clone(),
                    network: network.clone(),
                    movement: movement.clone(),
                    segments,
                };
                if found.segments.len() > 1 && !shared.contains(&found) {
                    shared.push(found);
                }
            }
        }
        shared
    }

    /// The raises of a non-final public end's mismatch the log refused, each with its order, segment and why: a refusal
    /// is deterministic and the raise advisory, so the part runs on and the refusal stays readable here
    /// (`T-020-22`).
    pub fn refused_raises(&self) -> &[(Id, Id, rutent_contracts::core_internal::Violation)] {
        self.unraised.refused()
    }

    /// The order and segment that first took the public movement `movement` on `network`, if one did.
    pub fn evidences(&self, network: &str, movement: &str) -> Option<(&str, &str)> {
        self.relied
            .get(&(network.to_owned(), movement.to_owned()))
            .and_then(|takers| takers.first())
            .map(|t| (t.order.as_str(), t.segment.as_str()))
    }

    /// Whether any segment's evidence relies on the movement `movement` on `network` already: a movement one segment
    /// took is no one else's, a reversal's movement back included (`T-020-60` (6), the review of round 1, L3).
    pub fn relied_on(&self, network: &str, movement: &str) -> bool {
        self.relied
            .get(&(network.to_owned(), movement.to_owned()))
            .is_some_and(|takers| !takers.is_empty())
    }

    /// Whether the segment `key` may take the movement as its own, or, where `rail`, as the one its final deposit closes
    /// on into a private rail: no other order took it; for a rail's close, no other segment of its order did either; and
    /// otherwise each other segment of its order that did took it as a node's movement in or out.
    fn free_for(&self, network: &str, movement: &str, key: &(String, String), rail: bool) -> bool {
        self.relied
            .get(&(network.to_owned(), movement.to_owned()))
            .is_none_or(|takers| {
                takers.iter().all(|t| {
                    t.order == key.0 && (t.segment == key.1 || (!rail && !t.rail && t.node))
                })
            })
    }

    /// Whether the segment `key` took the movement already, as a node's movement in or out.
    fn took_in_node(&self, network: &str, movement: &str, key: &(String, String)) -> bool {
        self.relied
            .get(&(network.to_owned(), movement.to_owned()))
            .is_some_and(|takers| {
                takers
                    .iter()
                    .any(|t| t.node && t.order == key.0 && t.segment == key.1)
            })
    }

    fn take(
        &mut self,
        network: &str,
        movement: &str,
        key: &(String, String),
        node: bool,
        rail: bool,
    ) {
        let takers = self
            .relied
            .entry((network.to_owned(), movement.to_owned()))
            .or_default();
        let taker = Taker {
            order: key.0.clone(),
            segment: key.1.clone(),
            node,
            rail,
        };
        if !takers.contains(&taker) {
            takers.push(taker);
        }
    }
}

/// The grading through `CMP-EVIDENCE`, for the segments to call ([`Grading`]): the catalogue the providers'
/// declarations and the nodes are read from, the public networks, the private nodes' records, and Core's record
/// across orders.
pub struct Evidenced<'a> {
    /// The catalogue: each provider's declared grade, which nodes are private and which public.
    pub catalogue: &'a Catalogue,
    /// The public networks, as Core's own pass over its readers reads them ([`Public::of`]).
    pub records: Public<'a>,
    /// The private nodes' records.
    pub books: &'a dyn Books,
    /// Core's record across orders.
    pub closing: &'a mut Closing,
}

/// Why an operation isn't routed through, before its segment is handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unadmitted {
    /// Its provider declares evidence below the floor on its tuple, or declares none, or its tuple has no floor
    /// (`REQ-ORD-39`).
    BelowEvidenceFloor,
    /// It leaves the value at an inner node with no holding account (`INV-5`).
    NoHoldingAccount,
    /// The catalogue lists no such provider.
    NotListed,
    /// It is a part's final deposit to a destination with no public record Core reads, which no publisher declares a
    /// private rail: nothing could close the part (`REQ-ORD-33`).
    NoPublicRecord,
    /// It is a part's final deposit at a reserve tuple that declares `batched` payouts, which no order's close can
    /// rest on alone (`REQ-ORD-33`, `T-020-43`).
    BatchedPayout,
}

impl Unadmitted {
    /// The route guard's refusal, for the operation at `place`.
    pub fn at(self, place: usize) -> RouteRefusal {
        match self {
            Unadmitted::BelowEvidenceFloor => RouteRefusal::BelowEvidenceFloor(place),
            Unadmitted::NoHoldingAccount => RouteRefusal::NoHoldingAccount(place),
            Unadmitted::NotListed => RouteRefusal::ProviderNotListed(place),
            Unadmitted::NoPublicRecord => RouteRefusal::NoPublicRecord(place),
            Unadmitted::BatchedPayout => RouteRefusal::BatchedPayout(place),
        }
    }
}

/// Whether `deposit` is at a reserve tuple that declares `batched` payouts in its provider's accepted advertisement:
/// one movement may pay several orders' deposits, and a movement evidences one order's close, so a part ending
/// here could never close (`REQ-ORD-33`, `T-020-43`). A reserve that declares nothing pays per order, and so does
/// a deposit whose provider or tuple the catalogue doesn't hold, which is refused on other grounds (`admits`).
pub fn pays_in_batches(catalogue: &Catalogue, deposit: &Operation) -> bool {
    deposit.kind == OperationKind::Deposit
        && catalogue
            .accepted_advertisement(deposit.provider.as_str())
            .and_then(|ad| ad.statement.offers.reserve.as_ref())
            .is_some_and(|reserve| {
                reserve.tuples.iter().any(|t| {
                    t.origin == deposit.from.node
                        && t.destination == deposit.to.node
                        && t.asset == deposit.from.asset.id
                        && t.payouts() == Payouts::Batched
                })
            })
}

/// Whether `operation` may be routed through now, by the catalogue as it stands: the catalogue lists its provider,
/// which declares evidence at or above the floor the operator set on its tuple (`REQ-ORD-39`), and, where it isn't the
/// part's `last`, the inner node it leaves the value at has a holding account (`INV-5`, `REQ-CAT-23`). The snapshot a
/// route is chosen from leaves such providers and nodes out; this holds a segment to a floor raised, or a catalogue
/// changed, since.
pub fn admits(catalogue: &Catalogue, operation: &Operation, last: bool) -> Result<(), Unadmitted> {
    let Some(declarations) = catalogue.declared_by(operation.provider.as_str()) else {
        return Err(Unadmitted::NotListed);
    };
    let floor = catalogue.evidence_floor(&tuple_of(operation));
    let declared = declarations.evidence.as_ref().map(|e| e.grade);
    match (floor, declared) {
        (Some(floor), Some(declared)) if !floor.is_stronger_than(declared) => {}
        _ => return Err(Unadmitted::BelowEvidenceFloor),
    }
    if !last
        && let NodeRef::Inner(node) = &operation.to.node
        && catalogue.holding_in_force(node).is_none()
    {
        return Err(Unadmitted::NoHoldingAccount);
    }
    Ok(())
}

/// The catalogue's key for the tuple `operation` runs through.
pub(crate) fn tuple_of(operation: &Operation) -> TupleKey {
    let category = match operation.kind {
        OperationKind::Withdrawal | OperationKind::Deposit => Category::Reserve,
        OperationKind::Exchange => Category::Exchange,
        OperationKind::Route => Category::Ramp,
    };
    TupleKey {
        category,
        origin: Endpoint::from(&operation.from.node),
        destination: Endpoint::from(&operation.to.node),
        asset: operation.from.asset.id.clone(),
        to_asset: (category == Category::Exchange).then(|| operation.to.asset.id.clone()),
    }
}

/// The fee records of a settled segment (`REQ-AUD-11`): the fee its result states, attributed to its provider, and,
/// on a part's final deposit, the operator's fee, which that provider keeps back, by the operator's formula over what
/// arrived. A formula may charge zero, and the record says so. Each carries what its provider stated of billing it
/// separately, and nothing where it said nothing; the operator's is the provider's to keep back, never billed apart.
/// Each is the segment's own: none sums another, and nothing keeps a balance. A result that can't be read for its fee
/// gives no provider's record.
pub fn fees(settled: &ToGrade<'_>) -> Vec<Entry> {
    let Some(operation) = operation_of(settled) else {
        return Vec::new();
    };
    let mut fees = Vec::new();
    let entry = |to: FeeTo, party: &Id, amount: Amount, asset: Denomination, billed| {
        verified(
            settled.core,
            What::Fee {
                order: settled.order.clone(),
                segment: settled.segment.clone(),
                to,
                party: party.clone(),
                amount,
                asset,
                billed_separately: billed,
            },
            settled,
        )
    };
    if let Some(settlement) = settlement_of(settled.bytes)
        && settlement.fee_asset == operation.from.asset.id
        && let Some(amount) = Amount::new(settlement.fee)
    {
        fees.push(entry(
            FeeTo::Provider,
            settled.provider,
            amount,
            operation.from.asset.clone(),
            settlement.billed_separately,
        ));
    }
    if is_final_deposit(settled)
        && let Some(arrived) = Amount::new(settled.arrives.to_owned())
        && let Some(amount) = rutent_router::quote::operator_fee(settled.operator_fee, &arrived)
    {
        fees.push(entry(
            FeeTo::Operator,
            &settled.operator.acts,
            amount,
            operation.to.asset.clone(),
            None,
        ));
    }
    fees
}

impl Grading for Evidenced<'_> {
    /// Each provider of each private node this segment's closing reads, whose record the segments ask for through the
    /// platform, decided as an effect each (`REQ-ORD-41`, `T-020-58`). The nodes are Core's: the ones the route it runs
    /// passes. The deployment carries the question and chooses nothing.
    fn records_wanted(&mut self, settled: &ToGrade<'_>) -> Vec<RecordWanted> {
        self.nodes_read(settled)
            .into_iter()
            .flat_map(|(node, about)| {
                publishers::serving(self.catalogue, &node)
                    .into_iter()
                    .map(move |provider| RecordWanted {
                        node: node.clone(),
                        provider,
                        about: about.clone(),
                    })
            })
            .collect()
    }

    /// Takes what a provider answered as a record of its node, or as nothing, and hands the books the result.
    fn record_read(
        &mut self,
        order: &Id,
        wanted: &RecordWanted,
        answer: Option<(&Statement<ProviderOperation>, &[u8])>,
        received: &Timestamp,
    ) -> bool {
        // Judged at the time Core got the answer, which its clock gave, already held by the segments to the platform's
        // configured deadline after the question was made: an answer is the provider's up to then, and one a little later than
        // its question is not dated too far ahead of it (`T-020-67`). A read that came to nothing leaves what the books hold of
        // the provider as it was (a record taken earlier stays), and is tried again.
        let record = answer.and_then(|(question, bytes)| {
            let at = Instant(u64::try_from(received.unix_nanos() / 1_000_000_000).ok()?);
            publishers::taken(self.catalogue, at, &question.statement, bytes).ok()
        });
        match record {
            Some(record) => {
                self.books
                    .took(&wanted.provider, &wanted.node, order.as_str(), record);
                true
            }
            None => false,
        }
    }

    fn statements(&mut self, settled: &ToGrade<'_>) -> Vec<ToKeep> {
        self.to_keep(settled)
    }

    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        match self.graded(settled) {
            Ok(graded) => graded,
            Err(short) => {
                // The one place a wait on a network no listing names is seen, whichever read of the segment's evidence
                // met it (the spelling, the movement, the network's rules and status, the exit's): the operator is told
                // once, advisory, and the segment goes on waiting (`REQ-CAT-22`, `UnlistedNetwork`).
                if let Short::ReaderUnreadable {
                    network,
                    why: Unreadable::NotListed,
                } = &short
                    && let Ok(network) = id(network)
                {
                    self.closing.unraised.unlisted(
                        (settled.order.clone(), settled.segment.clone()),
                        network,
                        settled.result.clone(),
                    );
                }
                Graded::Waits(short)
            }
        }
    }

    fn overdue(&mut self, order: &Id, segment: &Id) {
        self.closing.unraised.overdue(order, segment);
    }

    fn can_close(&self, deposit: &Operation) -> bool {
        closes(self.catalogue, &self.records, deposit)
    }

    fn recorded(&mut self, settled: &ToGrade<'_>, receipts: &[Receipt]) {
        // Settled, and the records it cites kept in the log: the books need none of this order's at the nodes it read.
        for (node, _) in self.nodes_read(settled) {
            self.books.forget(settled.order.as_str(), &node);
        }
        self.closing
            .unraised
            .bind(settled.order, settled.segment, receipts);
    }

    fn raise(&mut self, desk: RaiseDesk<'_>) -> Result<(), AppendFailure> {
        self.closing.unraised.raise(desk)
    }
}

/// A settled segment's settlement, as its result states it.
struct Settlement {
    /// What the segment took in, its charge included: what entered a reserve from a public network.
    amount_in: String,
    fee: String,
    fee_asset: String,
    billed_separately: Option<bool>,
    pieces: Vec<EvidencePiece>,
    /// The on-chain transaction at the segment's public end, as its provider reported it (`T-031-09`).
    public_transaction: Option<PublicTransaction>,
}

fn settlement_of(bytes: &[u8]) -> Option<Settlement> {
    let result: Statement<ResultBody> = serde_json::from_slice(bytes).ok()?;
    let (amount_in, fee, pieces, public_transaction) = match result.statement {
        ResultBody::Withdrawal(r) | ResultBody::Deposit(r) => match r.outcome {
            ReserveMovementOutcome::Succeeded(s) => {
                (s.amount_in, s.fee, s.evidence, s.public_transaction)
            }
            _ => return None,
        },
        ResultBody::Transfer(r) => match r.outcome {
            TransferOutcome::Succeeded(s) => (s.amount_in, s.fee, s.evidence, s.public_transaction),
            _ => return None,
        },
        ResultBody::Conversion(r) => match r.outcome {
            ConversionOutcome::Succeeded(s) => {
                (s.amount_in, s.fee, s.evidence, s.public_transaction)
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(Settlement {
        amount_in,
        fee: fee.amount,
        fee_asset: fee.asset,
        billed_separately: fee.billed_separately,
        pieces,
        public_transaction,
    })
}

fn operation_of<'a>(settled: &ToGrade<'a>) -> Option<&'a Operation> {
    settled.operations.get(settled.place)
}

/// Whether the segment is its part's last, a deposit: where the part closes.
pub fn is_final_deposit(settled: &ToGrade<'_>) -> bool {
    let ops = settled.operations;
    settled.place + 1 == ops.len()
        && ops
            .get(settled.place)
            .is_some_and(|op| op.kind == OperationKind::Deposit)
}

fn verified(core: &Actor, what: What, settled: &ToGrade<'_>) -> Entry {
    Entry::Verified(VerifiedEntry {
        kind: VerifiedKind::Verified,
        who: core.clone(),
        what,
        when: When {
            at: settled.at.clone(),
            source: TimeSource::CoreClock,
        },
        outcome: Outcome::Observed {},
    })
}

fn node_name(node: &NodeRef) -> &str {
    match node {
        NodeRef::Inner(id) => id,
        NodeRef::Outer(outer) => &outer.network,
    }
}

fn id(text: &str) -> Result<Id, Short> {
    Id::new(text).ok_or(Short::Unreadable)
}

fn public_movement(
    network: &str,
    movement: &MovementId,
    node: Option<&str>,
    read_by: &MovementReader,
) -> Result<PublicMovement, Short> {
    Ok(PublicMovement {
        network: id(network)?,
        id: id(movement.as_str())?,
        node: node.map(id).transpose()?,
        read_by: read_by.clone(),
        held: None,
    })
}

/// The segment's own public movement, checked: its network, its id, the check `CMP-EVIDENCE` made, and the reader that
/// read it.
type Checked = (String, MovementId, Check, MovementReader);

/// A non-final segment's public record that contradicts what its provider said, as far as it could be read: what is
/// recorded of it, each part `None` where it can't be written as the log's shape.
struct Contradicted {
    found: rutent_contracts::core_internal::PublicEndMismatch,
    /// The segment's planned public end on the movement's network.
    node: Option<rutent_contracts::provider_role::OuterNode>,
    network: String,
    movement: MovementId,
    /// The reader that read it.
    read_by: MovementReader,
    /// What the network moved.
    moved: Option<rutent_contracts::core_internal::PublicFigures>,
    /// What the provider said it moved.
    stated: Option<rutent_contracts::core_internal::PublicFigures>,
}

/// Whether a part ending in `deposit` could close at all (`REQ-ORD-33`): the one rule the router's snapshot keeps its
/// deposits by ([`Catalogue::deposit_could_close`]) and the route guard refuses by, so what is quoted is never what the guard
/// refuses. A deposit into a private rail closes on the public movement into it, which only a deposit from a public node
/// makes; a deposit to a network closes on that network's public record, which Core reads only where its reader is listed
/// and readable (`records`, the readers' state the guard runs against). An inner node is no destination.
pub(crate) fn closes(
    catalogue: &Catalogue,
    records: &dyn PublicRecords,
    deposit: &Operation,
) -> bool {
    let (from, to) = (
        rutent_prov::catalogue::Endpoint::from(&deposit.from.node),
        rutent_prov::catalogue::Endpoint::from(&deposit.to.node),
    );
    if !catalogue.deposit_could_close(&from, &to) {
        return false;
    }
    match &deposit.to.node {
        NodeRef::Outer(outer) if !is_private(catalogue, &deposit.to.node) => {
            matches!(records.rules(&outer.network), Ok(Some(_)))
        }
        NodeRef::Outer(_) => true,
        NodeRef::Inner(_) => false,
    }
}

/// Whether `node` is declared private by its publisher (`REQ-ORD-33`, `REQ-CAT-22`): the catalogue's own test, the one
/// [`Catalogue::deposit_could_close`] is built on.
fn is_private(catalogue: &Catalogue, node: &NodeRef) -> bool {
    catalogue.is_private_node(node_name(node))
}

/// Whether `node` is public (the catalogue's own test, [`Catalogue::is_public_end`]).
fn is_public(catalogue: &Catalogue, node: &NodeRef) -> bool {
    catalogue.is_public_end(&rutent_prov::catalogue::Endpoint::from(node))
}

impl Evidenced<'_> {
    /// Whether `node` is declared private by its publisher: an inner node, or a rail with no public record of its
    /// own (`REQ-ORD-33`, `REQ-CAT-22`).
    fn private(&self, node: &NodeRef) -> bool {
        is_private(self.catalogue, node)
    }

    /// Whether `node` is public: an outer node no publisher declares private, or an inner node on the operator's
    /// public list.
    fn public(&self, node: &NodeRef) -> bool {
        is_public(self.catalogue, node)
    }

    /// The holder of the inner node a segment paid into, where Core itself compared the tied movement's own destination
    /// with the node's registered address, both in canonical form, and they are equal (`REQ-CAT-23`, F1). `None` for
    /// a node with no registered account, a publisher's, no movement tied, or a destination that is another address.
    fn held_at(
        &self,
        node: &NodeRef,
        tied_to: Option<&str>,
    ) -> Result<Option<rutent_contracts::core_internal::HeldAt>, Short> {
        use rutent_contracts::core_internal::{HeldAt, Holder, RegisterText};
        use rutent_prov::catalogue::{HoldingSource, canonical_address};
        let NodeRef::Inner(node) = node else {
            return Ok(None);
        };
        let Some(account) = self.catalogue.holding_in_force(node) else {
            return Ok(None);
        };
        let (Some(registered), Some(tied)) = (account.address.as_deref(), tied_to) else {
            return Ok(None);
        };
        let registered = canonical_address(registered);
        if canonical_address(tied) != registered {
            return Ok(None);
        }
        let holder = match &account.source {
            HoldingSource::Operator => Holder::Operator {
                reference: RegisterText::new(account.reference.clone()).ok_or(Short::Unreadable)?,
            },
            HoldingSource::Reserve {
                owner, publisher, ..
            } => Holder::Reserve {
                owner: id(owner)?,
                publisher: id(publisher)?,
            },
            HoldingSource::Publisher(_) => return Ok(None),
        };
        Ok(Some(HeldAt {
            node: id(node)?,
            address: RegisterText::new(registered).ok_or(Short::Unreadable)?,
            holder,
        }))
    }

    /// What the segment's movement at its public end `side` is matched by (`T-031-09`): the asset, as the network's
    /// listing spells it ([`PublicRecords::spelling`]), and the amount Core holds it to, the addresses there it knows, and the transaction its provider reported. Value leaving onto the
    /// public node (`leaves`) reaches the route's destination at a part's final deposit (`to_destination`), or the
    /// node's holding account; value taken from one leaves its holding account. Only an inner node has one: value from
    /// an outside node leaves a customer's account, and Core names no address for it.
    fn matching(
        &self,
        settled: &ToGrade<'_>,
        settlement: &Settlement,
        (side, leaves, to_destination): (&rutent_contracts::router_api::Endpoint, bool, bool),
    ) -> Result<Matching, Short> {
        // A holding account is an inner node's, the operator's (`REQ-CAT-23`): an outside node, though it may share its
        // network's name with a public node, is a customer's account, whose address Core doesn't know (the row review
        // of #379, M1).
        let holding = || match &side.node {
            NodeRef::Inner(node) => self
                .catalogue
                .holding_in_force(node)
                .and_then(|account| account.address.as_deref())
                .and_then(Id::new),
            NodeRef::Outer(_) => None,
        };
        let (asset, amount) = if to_destination {
            (settled.end.to_asset.id.as_str(), settled.arrives)
        } else if leaves {
            (side.asset.id.as_str(), settled.arrives)
        } else {
            (side.asset.id.as_str(), settlement.amount_in.as_str())
        };
        // The reader is asked about the asset as the network spells it, as the network's listing in force names it:
        // the route's asset id is Core's own name for it, which no reader matches a token by. A listing that spells
        // no such asset grades nothing here, never a guess and never a provider's word for the token. The route's asset
        // id is held to an identifier first, as before the spelling: a malformed one is unreadable, never looked up and
        // never written into an operator's line ([`Short::NoSpelling`]).
        let asset = id(asset)?;
        let network = node_name(&side.node);
        let asset = match self.records.spelling(network, asset.as_str()) {
            Ok(Some(spelled)) => spelled,
            Ok(None) => {
                return Err(Short::NoSpelling {
                    network: network.to_owned(),
                    asset: asset.as_str().to_owned(),
                });
            }
            Err(why) => {
                return Err(Short::ReaderUnreadable {
                    network: network.to_owned(),
                    why,
                });
            }
        };
        Ok(Matching {
            transaction: settled.transaction.clone(),
            asset,
            amount: Amount::new(amount.to_owned()).ok_or(Short::Unreadable)?,
            to: if to_destination {
                Id::new(settled.end.destination.account.as_str())
            } else if leaves {
                holding()
            } else {
                None
            },
            from: if leaves { None } else { holding() },
            reported: settlement.public_transaction.clone(),
        })
    }

    fn graded(&mut self, settled: &ToGrade<'_>) -> Result<Graded, Short> {
        let operations = settled.operations;
        let operation = operations.get(settled.place).ok_or(Short::Unreadable)?;
        let settlement = settlement_of(settled.bytes).ok_or(Short::Unreadable)?;
        let last = is_final_deposit(settled);
        // A part's final deposit to a rail declared private (`REQ-ORD-33`).
        let into_private_rail = last && self.private(&operation.to.node);
        let key = (
            settled.order.as_str().to_owned(),
            settled.segment.as_str().to_owned(),
        );

        // The segment's own public movement: at its public end, where it has one, its destination's first. Only a
        // final deposit out to its destination is held to the route's one destination (`DEC-13`); elsewhere the
        // destination the network's matching gives is the segment's (`F-031`).
        let leaves = self.public(&operation.to.node);
        let side = if leaves {
            Some(&operation.to)
        } else if self.public(&operation.from.node) {
            Some(&operation.from)
        } else {
            None
        };
        let to_destination = last && !into_private_rail;
        let mut why = None;
        let mut movement: Option<Checked> = None;
        // Where the tied movement itself went, as the network records it: the one thing the node's holder is compared by
        // (F1). Never the question's `to`, and never what the reader echoes of it.
        let mut tied_to: Option<String> = None;
        // What a non-final segment's public record contradicts of what its provider said (`T-020-22`).
        let mut contradicted: Option<Contradicted> = None;
        if let Some(side) = side {
            let network = node_name(&side.node).to_owned();
            let matching = self.matching(settled, &settlement, (side, leaves, to_destination))?;
            // A final deposit into a private rail closes only on a transfer from the source node's holding account:
            // with none in force Core knows no sender, asks no question and closes on nothing.
            if into_private_rail && matching.from.is_none() {
                // What an earlier read held is for a transfer from an account no longer in force: one reason is told.
                self.closing
                    .unraised
                    .release(settled.order, settled.segment);
                self.closing.unraised.rail(
                    (settled.order.clone(), settled.segment.clone()),
                    id(&network)?,
                    RailNotTied::NoSourceAccount,
                    settled.result.clone(),
                );
                return Err(Short::NoSourceAccount);
            }
            let moved = match self.records.movement(&network, &matching) {
                Ok(moved) => moved,
                Err(Unreadable::Ambiguous(candidates)) => {
                    // Only this segment waits, and the operator is told once (`T-031-09` (7)).
                    self.closing
                        .unraised
                        .release(settled.order, settled.segment);
                    self.closing.unraised.ambiguous(
                        (settled.order.clone(), settled.segment.clone()),
                        id(&network)?,
                        candidates.clone(),
                        settled.result.clone(),
                    );
                    return Err(Short::ReaderUnreadable {
                        network: network.clone(),
                        why: Unreadable::Ambiguous(candidates),
                    });
                }
                Err(why) => {
                    return Err(Short::ReaderUnreadable {
                        network: network.clone(),
                        why,
                    });
                }
            };
            let ids: Vec<&MovementId> = moved.iter().map(|m| &m.id).collect();
            match (network_of(&self.records, &network, &ids)?, moved) {
                (Some(net), Some(moved)) => {
                    let expected = Expected {
                        network: network.clone(),
                        destination: if to_destination {
                            settled.end.destination.account.as_str().to_owned()
                        } else {
                            moved.destination.clone()
                        },
                        // The asset as the network spells it, as the reader was asked about it: what the movement
                        // the reader answers names.
                        asset: matching.asset.as_str().to_owned(),
                        // What the network moved at this end: onto a public node, what arrives by the segment, its
                        // charge staying with the reserve; from one, what entered, the charge included.
                        amount: if leaves {
                            settled.arrives.to_owned()
                        } else {
                            settlement.amount_in.clone()
                        },
                    };
                    why = verify_movement(&net, &moved.id, &expected).err();
                    // A part's final deposit is held to a public record, so its contradiction settles nothing and
                    // is no mismatch; any other segment settles on its provider's word, and the contradiction is
                    // recorded and raised.
                    if !last
                        && let Some(found) = public_end::found(why)
                        && let Status::Final(record) = net.status(&moved.id)
                    {
                        contradicted = Some(Contradicted {
                            found,
                            node: public_end::planned_end(operation, &network),
                            network: network.clone(),
                            movement: moved.id.clone(),
                            read_by: moved.read_by.clone(),
                            moved: public_end::network_figures(&record),
                            stated: public_end::stated_figures(&expected),
                        });
                    }
                    let check = public_record_check(&net, &moved.id, &expected);
                    if check.movement().is_some() {
                        tied_to = Some(moved.destination.clone());
                        movement = Some((network, moved.id, check, moved.read_by));
                    }
                }
                (None, _) => why = Some(Unmatched::WrongNetwork),
                (Some(_), None) => why = Some(Unmatched::UnknownMovement),
            }
        }
        // One movement evidences one segment: one another segment took backs nothing here.
        let shared = movement.as_ref().is_some_and(|(network, id, _, _)| {
            !self
                .closing
                .free_for(network, id.as_str(), &key, into_private_rail)
        });
        if shared {
            movement = None;
            tied_to = None;
        }
        // No transfer of the asset and exact amount from the source account read in the reported transaction. An EVM
        // reader answers the same of a transaction it has not read yet, so nothing is raised now: it is held, and the
        // operator is told once the stuck watch finds the segment past its time. Several are the reader's ambiguous
        // answer, raised above.
        if into_private_rail && let Some(side) = side {
            let unmatched = movement.is_none()
                && !shared
                && matches!(
                    why,
                    Some(
                        Unmatched::UnknownMovement | Unmatched::WrongAsset | Unmatched::WrongAmount
                    )
                );
            if unmatched {
                self.closing.unraised.hold(
                    (settled.order.clone(), settled.segment.clone()),
                    id(node_name(&side.node))?,
                    settled.result.clone(),
                );
            } else {
                self.closing
                    .unraised
                    .release(settled.order, settled.segment);
            }
        }

        // The pieces, graded: a claim of grade 1 or 2 is backed only by the check of this movement, on the piece
        // that names it.
        let mut backing = movement
            .as_ref()
            .map(|(_, id, check, _)| (id.clone(), check.clone()));
        let claims: Vec<Claim> = settlement
            .pieces
            .iter()
            .map(|piece| {
                let check = match &backing {
                    Some((id, _)) if piece.grade.is_proof() && piece.reference == id.as_str() => {
                        backing.take().map(|(_, check)| check)
                    }
                    _ => None,
                };
                Claim {
                    piece: piece.clone(),
                    check: check.unwrap_or_else(Check::unchecked),
                }
            })
            .collect();
        let declared = self
            .catalogue
            .declared_by(settled.provider.as_str())
            .and_then(|d| d.evidence.as_ref())
            .map_or(EvidenceGrade::Statement, |e| e.grade);
        let graded =
            grade_outcome(settled.provider.as_str(), declared, claims).map_err(Short::Refused)?;
        // A public record is the network's that Core checked, never whoever the piece names; anything else is the
        // provider's own word or signature.
        let relies = graded.grade == EvidenceGrade::PublicRecord && movement.is_some();
        let evidence = |evidence: Id,
                        segment: &Id,
                        grade,
                        whose: Id,
                        rests_on: Receipt,
                        movement: Option<PublicMovement>,
                        publisher: Option<Id>| {
            verified(
                settled.core,
                What::Evidence {
                    evidence,
                    order: settled.order.clone(),
                    segment: segment.clone(),
                    grade,
                    whose,
                    rests_on: vec![rests_on],
                    movement,
                    publisher,
                },
                settled,
            )
        };

        // Whose word a segment inside a private node rests on: the node's publisher's, where the statement relied
        // on is by that publisher, through a provider of its (`REQ-ORD-3`). Labelled only where the log binds the
        // segment's from-node as that publisher's private node: inside the node the run's public movement entered,
        // the segment's own record of that movement, naming the node and resting on its statement, written first. A
        // part's final deposit into a rail declared private starts at a public node, which nothing binds so: it,
        // and anything else, is labelled with no publisher.
        let publishers = self.catalogue.publishers();
        let theirs = publishers.publisher_of_provider(settled.provider.as_str());
        let declares = |node: &NodeRef| {
            self.private(node) && publishers.publisher_of_node(node_name(node)) == theirs
        };
        let entered = &operations[self.run_start(operations, settled.place)]
            .to
            .node;
        let moved_in = (!last
            && self.private(&operation.from.node)
            && self.private(&operation.to.node)
            && node_name(entered) == node_name(&operation.from.node))
        .then(|| self.movement_into(settled, operations))
        .flatten();
        let bound = moved_in.is_some() && declares(&operation.from.node);
        let label = match theirs {
            Some(publisher) if bound => Some(id(publisher)?),
            _ => None,
        };
        let mut node_takes = Vec::new();

        let mut entries = Vec::new();
        let cites = settled.evidence.clone();
        if last {
            // The part closes here: on the public record and the reserve's signed statement, or, at a private rail,
            // on the public movement into the private node and the reserve's statement (`REQ-ORD-33`).
            let closing = if into_private_rail {
                // Only the deposit's own movement, from a public node, is the movement into the rail: a payment into
                // an earlier private node is no movement into this one.
                if shared {
                    return Err(Short::MovementShared);
                }
                let own = movement
                    .as_ref()
                    .filter(|_| self.public(&operation.from.node))
                    .ok_or(Short::NoPublicRecord(why))?;
                public_movement(&own.0, &own.1, Some(node_name(&operation.to.node)), &own.3)?
            } else if shared {
                return Err(Short::MovementShared);
            } else {
                let (network, id_, _, by) = movement.as_ref().ok_or(Short::NoPublicRecord(why))?;
                public_movement(network, id_, None, by)?
            };
            entries.push(evidence(
                cites.clone(),
                settled.segment,
                EvidenceGrade::PublicRecord,
                closing.network.clone(),
                settled.result.clone(),
                Some(closing),
                None,
            ));
            // The reserve's own statement, at the grade its own pieces earn: never the network's record it named.
            let own = graded
                .pieces
                .iter()
                .filter(|p| p.piece.by == settled.provider.as_str())
                .map(|p| p.effective)
                .min()
                .unwrap_or(EvidenceGrade::Statement)
                .max(EvidenceGrade::SignedByProvider);
            entries.push(evidence(
                id(&format!("{}.reserve", cites.as_str()))?,
                settled.segment,
                own,
                settled.provider.clone(),
                settled.result.clone(),
                None,
                None,
            ));
        } else {
            // Every movement Core checked is named, whatever the grade, so the log holds what Core took; a public
            // record is the network's, anything else its provider's.
            let mut named = movement
                .as_ref()
                .map(|(network, id_, _, by)| public_movement(network, id_, None, by))
                .transpose()?;
            // A public record tied to this segment alone, into a held public node, keeps what Core compared: the node,
            // the address, and whose account it is (F1). Anything less keeps nothing.
            if relies && let Some(named) = named.as_mut() {
                named.held = self
                    .held_at(&operation.to.node, tied_to.as_deref())?
                    .map(Box::new);
            }
            let whose = match (&movement, relies) {
                (Some((network, _, _, _)), true) => id(network)?,
                _ => settled.provider.clone(),
            };
            // Labelled, the movement into the node comes first, naming it: the log's binding of the node the label
            // relies on. The segment takes it now as the node's movement in, which its exit doesn't record again.
            if let (Some(_), Some((network, moved, by))) = (&label, &moved_in) {
                entries.push(evidence(
                    id(&format!("{}.in.{}", cites.as_str(), settled.place))?,
                    settled.segment,
                    EvidenceGrade::PublicRecord,
                    id(network)?,
                    settled.result.clone(),
                    Some(public_movement(
                        network,
                        moved,
                        Some(node_name(&operation.from.node)),
                        by,
                    )?),
                    None,
                ));
                node_takes.push((network.clone(), moved.as_str().to_owned(), key.clone()));
            }
            // Inside a private node, a statement its publisher made, through it or a provider of its, is that
            // publisher's word (`REQ-ORD-3`): labelled so, graded a statement.
            let grade = if label.is_some() {
                EvidenceGrade::Statement
            } else {
                graded.grade
            };
            entries.push(evidence(
                cites.clone(),
                settled.segment,
                grade,
                whose,
                settled.result.clone(),
                named,
                label.clone(),
            ));
        }

        // Value entering a private node from a public one: its publisher's record of the node, appended by the
        // segments before this grading, binds the node in the log, in an evidence naming the node whose movement is
        // the one into it (`REQ-ORD-3`, `REQ-ORD-41`, `T-020-32`). The failed segment inside the node never reaches
        // here, so the node is bound when the value enters it. Without a record the log can verify, or without that
        // movement, the node stays unbound.
        if !last && self.public(&operation.from.node) && self.private(&operation.to.node) {
            let node = node_name(&operation.to.node);
            if let (Some((network, moved, _, by)), Some(record)) = (
                movement.as_ref(),
                self.kept(settled, &format!("enter:{node}")),
            ) {
                entries.push(verified(
                    settled.core,
                    What::Evidence {
                        evidence: id(&format!("{}.node", cites.as_str()))?,
                        order: settled.order.clone(),
                        segment: settled.segment.clone(),
                        grade: EvidenceGrade::PublicRecord,
                        whose: id(network)?,
                        rests_on: vec![settled.result.clone(), record.clone()],
                        movement: Some(public_movement(network, moved, Some(node), by)?),
                        publisher: None,
                    },
                    settled,
                ));
                node_takes.push((network.clone(), moved.as_str().to_owned(), key.clone()));
            }
        }

        // Value leaving private nodes onto a public one: replay them, and, where the replay is consistent with the
        // movement out, close the segments inside them on the public movements in and out (`REQ-ORD-41`,
        // `REQ-ORD-33`).
        let exits = self.private(&operation.from.node)
            && !self.private(&operation.to.node)
            && side.is_some();
        if exits {
            let (replay, consistent) = self.replayed(settled, operations, movement.as_ref())?;
            entries.extend(replay);
            if let (true, Some((out, out_id, _, out_by)), Some((into, into_id, into_by))) = (
                consistent,
                movement.as_ref(),
                self.movement_into(settled, operations),
            ) {
                let start = self.run_start(operations, settled.place);
                for (place, op) in operations
                    .iter()
                    .enumerate()
                    .take(settled.place)
                    .skip(start)
                {
                    if !(self.private(&op.from.node) && self.private(&op.to.node)) {
                        continue;
                    }
                    let segment = &settled.segments[place];
                    let Some(seen) = self.seen(settled, segment) else {
                        continue;
                    };
                    let result = seen.result.clone();
                    let node = node_name(&op.from.node);
                    let inner = (
                        settled.order.as_str().to_owned(),
                        segment.as_str().to_owned(),
                    );
                    for (end, network, moved, by) in [
                        ("in", &into, &into_id, &into_by),
                        ("out", out, out_id, out_by),
                    ] {
                        // Recorded once: a segment whose label it bound took the movement in when it settled.
                        if end == "in" && self.closing.took_in_node(network, moved.as_str(), &inner)
                        {
                            continue;
                        }
                        node_takes.push((
                            network.clone(),
                            moved.as_str().to_owned(),
                            inner.clone(),
                        ));
                        entries.push(evidence(
                            id(&format!("{}.{end}.{place}", cites.as_str()))?,
                            segment,
                            EvidenceGrade::PublicRecord,
                            id(network)?,
                            result.clone(),
                            Some(public_movement(network, moved, Some(node), by)?),
                            None,
                        ));
                    }
                }
            }
        }

        // A non-final segment's public record that contradicts its provider: recorded as a mismatch, resting on the
        // provider's result, and raised once the segments have appended it (`REQ-ORD-33`). The segment settles on
        // the grade it earned above, as it would had the network said nothing.
        let mismatch = match contradicted {
            Some(c) => {
                let (Some(node), Some(moved), Some(stated)) = (c.node, c.moved, c.stated) else {
                    return Err(Short::Unreadable);
                };
                entries.push(verified(
                    settled.core,
                    What::PublicMismatch {
                        order: settled.order.clone(),
                        segment: settled.segment.clone(),
                        node,
                        movement: public_movement(&c.network, &c.movement, None, &c.read_by)?,
                        found: c.found,
                        moved: moved.clone(),
                        stated: stated.clone(),
                        rests_on: settled.result.clone(),
                    },
                    settled,
                ));
                Some(((c.found, moved, stated), entries.len() - 1))
            }
            None => None,
        };

        // What it took, kept only now that it settles: every movement its records name, as the log takes them.
        if let Some((network, movement, _, _)) = &movement {
            self.closing.take(
                network,
                movement.as_str(),
                &key,
                into_private_rail,
                into_private_rail,
            );
        }
        for (network, movement, inner) in &node_takes {
            self.closing.take(network, movement, inner, true, false);
        }
        if let Some((figures, index)) = mismatch {
            self.closing.unraised.expect(
                (settled.order.clone(), settled.segment.clone()),
                figures,
                index,
            );
        }
        self.closing.seen.insert(
            key,
            Seen {
                transaction: settled.transaction.clone(),
                result: settled.result.clone(),
                movement: movement.map(|(n, id, _, by)| (n, id, by)),
            },
        );
        Ok(Graded::Settles { cites, entries })
    }

    fn seen(&self, settled: &ToGrade<'_>, segment: &Id) -> Option<&Seen> {
        self.closing.seen.get(&(
            settled.order.as_str().to_owned(),
            segment.as_str().to_owned(),
        ))
    }

    /// Where the run of private nodes the segment at `place` is in began: the place of the first segment that took
    /// the value from a node no publisher declares private, walking back while each segment starts at a private one.
    fn run_start(&self, operations: &[Operation], place: usize) -> usize {
        let mut start = place;
        while start > 0 && self.private(&operations[start].from.node) {
            start -= 1;
        }
        start
    }

    /// The public movement that brought the value into the private nodes the segment leaves: that of the segment
    /// which took it from a public node into a private one, where a final public record evidences it.
    fn movement_into(
        &self,
        settled: &ToGrade<'_>,
        operations: &[Operation],
    ) -> Option<(String, MovementId, MovementReader)> {
        let start = self.run_start(operations, settled.place);
        let entering = &operations[start];
        if start == settled.place
            || !(self.public(&entering.from.node) && self.private(&entering.to.node))
        {
            return None;
        }
        self.seen(settled, &settled.segments[start])?
            .movement
            .clone()
    }

    /// The receipt of the statement kept under `key` for the grading of `settled`, if it was kept.
    fn kept<'s>(&self, settled: &'s ToGrade<'_>, key: &str) -> Option<&'s Receipt> {
        settled
            .kept
            .iter()
            .find(|k| k.key == key)
            .map(|k| &k.receipt)
    }

    /// The private nodes the value is in at `settled`'s segment, in route order, each once, and the transactions that
    /// ran at each.
    fn run_nodes(&self, settled: &ToGrade<'_>, operations: &[Operation]) -> Vec<(String, Vec<Id>)> {
        let start = self.run_start(operations, settled.place);
        let mut nodes: Vec<(String, Vec<Id>)> = Vec::new();
        for (place, op) in operations
            .iter()
            .enumerate()
            .take(settled.place + 1)
            .skip(start)
        {
            let transaction = if place == settled.place {
                Some(settled.transaction.clone())
            } else {
                self.seen(settled, &settled.segments[place])
                    .map(|s| s.transaction.clone())
            };
            for end in [&op.from.node, &op.to.node] {
                if !self.private(end) {
                    continue;
                }
                let name = node_name(end).to_owned();
                if nodes.last().is_none_or(|(n, _)| *n != name) {
                    nodes.push((name, Vec::new()));
                }
                if let (Some((_, txs)), Some(tx)) = (nodes.last_mut(), &transaction)
                    && !txs.contains(tx)
                {
                    txs.push(tx.clone());
                }
            }
        }
        nodes
    }

    /// The private nodes this segment's closing reads the books of: the node a public segment enters, and the nodes
    /// the value leaves for a public one, which the route Core runs names (`REQ-ORD-41`).
    fn nodes_read(&self, settled: &ToGrade<'_>) -> Vec<(String, Vec<String>)> {
        let operations = settled.operations;
        let Some(operation) = operations.get(settled.place) else {
            return Vec::new();
        };
        let mut nodes = Vec::new();
        if !is_final_deposit(settled)
            && self.public(&operation.from.node)
            && self.private(&operation.to.node)
        {
            nodes.push((
                node_name(&operation.to.node).to_owned(),
                vec![settled.transaction.as_str().to_owned()],
            ));
        }
        if self.private(&operation.from.node)
            && !self.private(&operation.to.node)
            && self.public(&operation.to.node)
        {
            for (node, transactions) in self.run_nodes(settled, operations) {
                if !nodes.iter().any(|(n, _)| *n == node) {
                    nodes.push((
                        node,
                        transactions.iter().map(|t| t.as_str().to_owned()).collect(),
                    ));
                }
            }
        }
        nodes
    }

    /// The statements `settled`'s grading will cite, for the segments to append first (`T-020-32`): at a segment that
    /// takes the value into a private node, its publisher's record of the node, which binds it; at one that takes it
    /// out onto a public node, the record of each node replayed. Each is the whole signed `inner-segments` record of
    /// the provider that ran the segment (the exit's own where it served the node, else the first), made of the
    /// operations of this order alone: a record that lists a segment of another order, or one this order didn't run
    /// (a book that spans orders; a reversal Core carried out for the order is the order's own, `T-020-47`), the log would not verify about this order, so it is not appended, and what it
    /// would have bound stays unbound (fail closed). It is about its order and node only.
    fn to_keep(&self, settled: &ToGrade<'_>) -> Vec<ToKeep> {
        let operations = settled.operations;
        let Some(operation) = operations.get(settled.place) else {
            return Vec::new();
        };
        let ours: Vec<&Id> = self
            .closing
            .seen
            .iter()
            .filter(|((order, _), _)| order == settled.order.as_str())
            .map(|(_, seen)| &seen.transaction)
            .chain(std::iter::once(settled.transaction))
            .chain(settled.reversals)
            .collect();
        let choose = |node: &str, transactions: &[Id], must: Option<&Id>| -> Option<ToKeep> {
            let read = self.books.recorded(node, transactions)?;
            let ofs = |r: &&Statement<InnerSegments>| {
                r.statement.node == node
                    && r.statement
                        .segments
                        .iter()
                        .all(|s| ours.iter().any(|t| t.as_str() == s.transaction))
                    && must.is_none_or(|t| {
                        r.statement
                            .segments
                            .iter()
                            .any(|s| s.transaction == t.as_str())
                    })
            };
            let ok: Vec<&Statement<InnerSegments>> = read.records.iter().filter(ofs).collect();
            let record = ok
                .iter()
                .find(|r| r.maker == settled.provider.as_str())
                .or(ok.first())?;
            Some(ToKeep {
                key: String::new(),
                bytes: serde_json::to_vec(record).ok()?,
                about: About {
                    order: Some(settled.order.clone()),
                    segment: None,
                    transaction: None,
                    node: Id::new(node),
                },
            })
        };
        let mut keep = Vec::new();
        if !is_final_deposit(settled)
            && self.public(&operation.from.node)
            && self.private(&operation.to.node)
        {
            let node = node_name(&operation.to.node);
            let tx = [settled.transaction.clone()];
            if let Some(mut one) = choose(node, &tx, Some(settled.transaction)) {
                one.key = format!("enter:{node}");
                keep.push(one);
            }
        }
        if self.private(&operation.from.node)
            && !self.private(&operation.to.node)
            && self.public(&operation.to.node)
        {
            for (node, transactions) in self.run_nodes(settled, operations) {
                if let Some(mut one) = choose(&node, &transactions, None) {
                    one.key = format!("replay:{node}");
                    keep.push(one);
                }
            }
        }
        keep
    }

    /// The `replay` entry for the private nodes the value leaves at this segment, if it records one, and whether it
    /// found the records consistent with the movement out.
    fn replayed(
        &self,
        settled: &ToGrade<'_>,
        operations: &[Operation],
        movement: Option<&Checked>,
    ) -> Result<(Option<Entry>, bool), Short> {
        let nodes = self.run_nodes(settled, operations);
        let Some((last_node, _)) = nodes.last() else {
            return Ok((None, false));
        };
        let last_node = last_node.clone();
        let names = nodes
            .iter()
            .map(|(n, _)| id(n))
            .collect::<Result<Vec<_>, _>>()?;
        let operation = &operations[settled.place];
        let network = node_name(&operation.to.node).to_owned();
        let mut records = Vec::new();
        let mut silent = Vec::new();
        let mut cited: Vec<Receipt> = Vec::new();
        for (node, transactions) in &nodes {
            match self.books.recorded(node, transactions) {
                Some(read) if !read.segments.is_empty() => {
                    // Each node's record that the replay read, cited where it was kept (`REQ-AUD-9`, `T-020-32`).
                    cited.extend(self.kept(settled, &format!("replay:{node}")).cloned());
                    records.push(NodeRecord {
                        node: node.clone(),
                        segments: read.segments,
                    });
                }
                _ => silent.push(id(node)?),
            }
        }
        // The value leaves the private nodes onto `operation.to`'s network, matched as grading matches a movement there
        // (`T-031-09`).
        let settlement = settlement_of(settled.bytes).ok_or(Short::Unreadable)?;
        let into_private_rail = is_final_deposit(settled) && self.private(&operation.to.node);
        let matching = self.matching(
            settled,
            &settlement,
            (
                &operation.to,
                true,
                is_final_deposit(settled) && !into_private_rail,
            ),
        )?;
        let moved = self
            .records
            .movement(&network, &matching)
            .map_err(unread(&network))?;
        let exit_movement = match (movement, &moved) {
            (Some((n, id_, _, by)), _) => Some(public_movement(n, id_, None, by)?),
            (None, Some(moved)) => {
                Some(public_movement(&network, &moved.id, None, &moved.read_by)?)
            }
            (None, None) => None,
        };
        let found = if !silent.is_empty() {
            Some(ReplayFound::NothingRecorded { nodes: silent })
        } else {
            let exit_id = movement
                .map(|(_, id, _, _)| id)
                .or(moved.as_ref().map(|m| &m.id));
            let ids: Vec<&MovementId> = exit_id.into_iter().collect();
            match (network_of(&self.records, &network, &ids)?, moved) {
                (Some(net), Some(moved)) => {
                    // The private nodes' records name the route's asset, as the stated outcome does; the network's
                    // movement names the token as the network spells it, the spelling the reader was asked about. The
                    // replay reads the network's movement of that one token as the route's asset, so it holds the exit
                    // to the records in one naming, and a movement of any other token still mismatches.
                    let net = in_route_terms(
                        net,
                        matching.asset.as_str(),
                        operation.to.asset.id.as_str(),
                    );
                    let exit = PublicExit {
                        movement: movement.map_or(moved.id, |(_, id, _, _)| id.clone()),
                        network: network.clone(),
                        destination: if is_final_deposit(settled) {
                            settled.end.destination.account.as_str().to_owned()
                        } else {
                            moved.destination
                        },
                        stated: Stated {
                            asset: operation.to.asset.id.clone(),
                            // Value leaving onto a public node: what arrives, the charge staying with the reserve.
                            amount: settled.arrives.to_owned(),
                        },
                    };
                    found_of(
                        replay_route(&records, &RouteEnd::Public(exit), &net),
                        &last_node,
                    )?
                }
                // No public movement out to compare with: the exit itself is the mismatch.
                _ => Some(ReplayFound::Mismatch {
                    mismatches: vec![ReplayMismatch {
                        node: id(&last_node)?,
                        kind: MismatchKind::PublicExit,
                    }],
                }),
            }
        };
        // A replay that ran no check (the route ends inside the node) records none.
        let Some(found) = found else {
            return Ok((None, false));
        };
        let consistent = found == ReplayFound::ConsistentWithTheExit {};
        Ok((
            Some(verified(
                settled.core,
                What::Replay {
                    order: settled.order.clone(),
                    segment: settled.segment.clone(),
                    nodes: names,
                    found,
                    // The exit's result, then the record of each node it read that the log can verify, one per node.
                    rests_on: std::iter::once(settled.result.clone())
                        .chain(cited)
                        .collect(),
                    movement: exit_movement,
                },
                settled,
            )),
            consistent,
        ))
    }
}

/// What `CMP-EVIDENCE`'s replay found, as the log records it: each mismatch once, against its node, the exit's and
/// the stated outcome's against the last node; `None` where it ran no check, which records none.
fn found_of(replay: Replay, last: &str) -> Result<Option<ReplayFound>, Short> {
    Ok(Some(match replay {
        Replay::Consistent(_) => ReplayFound::ConsistentWithTheExit {},
        Replay::PublishersWord => return Ok(None),
        Replay::Unreplayable(Unreplayable::NothingRecorded(node)) => ReplayFound::NothingRecorded {
            nodes: vec![id(&node)?],
        },
        Replay::Unreplayable(Unreplayable::NoNodes) => ReplayFound::NothingRecorded {
            nodes: vec![id(last)?],
        },
        Replay::Mismatch(found) => {
            let mut mismatches: Vec<ReplayMismatch> = Vec::new();
            for m in found {
                let (node, kind) = match m {
                    Mismatch::Malformed { node, .. } | Mismatch::NoSegments { node } => {
                        (node, MismatchKind::Malformed)
                    }
                    Mismatch::BrokenChain { node, .. } => (node, MismatchKind::BrokenChain),
                    Mismatch::FeeMismatch { node, .. } => (node, MismatchKind::FeeMismatch),
                    Mismatch::HandoffBroken { from, .. } => (from, MismatchKind::HandoffBroken),
                    Mismatch::PublicExit(_) => (last.to_owned(), MismatchKind::PublicExit),
                    Mismatch::StatedOutcome { .. } => {
                        (last.to_owned(), MismatchKind::StatedOutcome)
                    }
                };
                let mismatch = ReplayMismatch {
                    node: id(&node)?,
                    kind,
                };
                if !mismatches.contains(&mismatch) {
                    mismatches.push(mismatch);
                }
            }
            ReplayFound::Mismatch { mismatches }
        }
    }))
}
