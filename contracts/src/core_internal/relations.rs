//! The citation table: every relation an entry must hold to earlier entries of the log, each with the `SPEC.md` ids
//! that demand it, and the one engine, [`admit_entry`], that reads it.
//!
//! A row names what in the citing entry points back ([`Relation::cites`]), what kind of earlier entry must answer it
//! ([`Relation::answers`]), and the fields that must match. An `exists` row is refused when no earlier entry answers
//! it; a `none other` row when one does. `contracts/core-internal/README.md` lists the same table, and
//! `tests/core-internal.rs` holds an admitted and a refused case for every row and every matched field.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::Violation;
use super::standing::{decided_part, holder_of_the_order, resting_node, standing};
use super::types::*;
use crate::provider_role::EvidenceGrade;
use crate::router_api::Id;
use crate::state_machine::Observed;

mod closing;
mod index;
pub use closing::{CLOSING_RELATIONS, closes_into_a_rail};
pub use index::{HistoryIndex, Index, Places, order_of};

/// Whether a row asks for an earlier entry that answers it, or for none that does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantifier {
    /// Some earlier entry must answer each citation.
    Exists,
    /// No earlier entry, other than the citing entry itself retried, may answer it.
    NoneOther,
}

/// One citation an entry makes under a row: the receipt it names, where it names one, and which of its citations it
/// is (an index into a list, such as a statement among several).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cite {
    /// The receipt cited, where the citation is by receipt; `None` where the answering entry is found by its fields.
    pub receipt: Option<Receipt>,
    /// Which citation of the entry this is.
    pub index: usize,
    /// Where the log's index says every entry that could answer it sits, where it can say, in the history's order: the
    /// rows that find the answering entry by its fields read only these, and walk the history only where this is `None`.
    pub within: Option<Places>,
}

/// How an earlier entry answers a citation: the relation table's own answer, not policy's [`Answer`](super::Answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// It isn't the kind of entry, or doesn't carry the key, the row asks for.
    NotTarget,
    /// It is, but the row's field at this index doesn't match.
    Mismatch(usize),
    /// It answers the citation.
    Holds,
}

/// The log's history: each entry it holds with its receipt, in order.
pub type History = [(Receipt, Entry)];

/// The citations an entry makes under a row, given the history: a verified entry's, or, for a row of
/// [`STATED_RELATIONS`], a stated entry's.
pub type Cites<C = VerifiedCiting> = fn(&C, &History) -> Vec<Cite>;

/// How `target`, an earlier entry, answers a citation `entry` makes, given the whole history.
pub type Answers<C = VerifiedCiting> = fn(&C, &Cite, &Entry, &History) -> Match;

/// The deployment's operator, as the log knows it: the maker it signs its own statements as
/// ([`StatementKeys::operator`](super::calls::StatementKeys::operator)), and the accountable party it is, which that
/// maker states for ([`StatementKeys::publisher`](super::calls::StatementKeys::publisher)). The two differ: a
/// deployment's operator may sign as `conformance-operator` and be the party `operator`, and a row reads each where
/// it means it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeploymentOperator {
    /// The maker the deployment's operator signs its statements as: a statement's `acts`.
    pub maker: Id,
    /// The operator's accountable party: the `party` its people act for.
    pub party: Id,
}

/// A verified entry as the rows of [`RELATIONS`] read it: with the deployment's operator, by the maker it signs its
/// own statements as, so a row can tell the operator's own statements from a module's it publishes, and by its
/// party, so a row can tell the operator's people from anyone stating the operator's role; and with what the log's
/// index answers about it, so a row reads that and doesn't walk the history for it. It reads as the entry itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCiting {
    /// The verified entry.
    pub entry: VerifiedEntry,
    /// The deployment's operator.
    pub operator: DeploymentOperator,
    /// What the log's index answers about the entry ([`Index`]), read once for it before any row.
    pub index: IndexRead,
}

/// What the log's [`Index`] answers about an entry it is asked to admit: read once for it, before any row, so no row
/// walks the history for it (`REQ-OPS-1`, `T-020-69`). Only an input is asked about; any other entry reads as the
/// default, nothing named and no order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexRead {
    /// Whether an input already in the log names the record id this input carries: the end and dispute rows' `once`.
    pub record_named: bool,
    /// Where in the history the latest decision, effect or input of this input's order sits ([`order_of`]): the end
    /// row's `latest`.
    pub latest_of_order: Option<usize>,
    /// For an effect: where the effects on the same permit sit, where the index can say (`permit-backs-one-effect`).
    pub on_permit: Option<Places>,
    /// For a `ask_status` effect: where the entries that name its transaction sit, where the index can say
    /// (`status-is-asked-under-a-fresh-transaction`).
    pub naming_transaction: Option<Places>,
    /// For a result: where the results of the same effect sit, where the index can say (`effect-has-one-result`).
    pub of_effect: Option<Places>,
    /// For an entry that rests on statements: where the entries that begin, carry out or end an erasure sit, where the
    /// index can say (`nothing-cites-an-erased-statement`).
    pub erasing: Option<Places>,
}

impl IndexRead {
    /// What `index` answers about `entry`: for an input, whether its record id is named, and where its order's
    /// latest decision, effect or input sits; for anything else, nothing.
    fn of(index: &dyn Index, entry: &VerifiedEntry) -> Self {
        let mut read = match input(entry) {
            Some(i) => IndexRead {
                record_named: index.input_named(i.record_id.as_str()),
                latest_of_order: index.latest_of_order(i.subject.order.as_str()),
                ..IndexRead::default()
            },
            None => IndexRead::default(),
        };
        match &entry.what {
            What::Effect { action, decision } => {
                read.on_permit = index.effects_on_permit(decision);
                if let Action::AskStatus { transaction, .. } = action {
                    read.naming_transaction = index.naming_transaction(transaction.as_str());
                }
            }
            What::Result { effect } => read.of_effect = index.results_of(effect),
            _ => {}
        }
        if rests_on_statements(entry) {
            read.erasing = index.erasing();
        }
        read
    }
}

impl core::ops::Deref for VerifiedCiting {
    type Target = VerifiedEntry;

    fn deref(&self) -> &VerifiedEntry {
        &self.entry
    }
}

/// One row of the citation table, over the citing entries of kind `C`: verified entries ([`RELATIONS`]) or stated
/// ones ([`STATED_RELATIONS`]).
pub struct Relation<C: 'static = VerifiedCiting> {
    /// The row's name, which its fixtures are named after.
    pub name: &'static str,
    /// The `SPEC.md` ids that demand the relation.
    pub spec: &'static [&'static str],
    /// Exists or none other.
    pub quantifier: Quantifier,
    /// The refusal when no earlier entry answers (exists) or one does (none other).
    pub refusal: &'static str,
    /// The fields that must match, each with the refusal when the answering entry is found but that field differs.
    pub fields: &'static [(&'static str, &'static str)],
    /// The citations `entry` makes under this row, given the history; none where the row doesn't apply to it.
    pub cites: Cites<C>,
    /// How `target`, an earlier entry, answers `cite` made by `entry`, given the whole history.
    pub answers: Answers<C>,
}

fn verified(entry: &Entry) -> Option<&VerifiedEntry> {
    match entry {
        Entry::Verified(v) => Some(v),
        Entry::Stated(_) => None,
    }
}

fn permitted(entry: &Entry) -> Option<&VerifiedEntry> {
    verified(entry).filter(|v| v.outcome == (Outcome::Permitted {}))
}

fn stated(entry: &Entry) -> Option<&StatedEntry> {
    match entry {
        Entry::Stated(s) => Some(s),
        Entry::Verified(_) => None,
    }
}

/// `Holds` where `target` and every field hold, the first failing field's `Mismatch` where only fields fail.
fn judge(target: bool, fields: &[bool]) -> Match {
    if !target {
        return Match::NotTarget;
    }
    match fields.iter().position(|ok| !ok) {
        Some(i) => Match::Mismatch(i),
        None => Match::Holds,
    }
}

fn by_receipt(receipt: &Receipt, index: usize) -> Cite {
    Cite {
        receipt: Some(receipt.clone()),
        index,
        within: None,
    }
}

fn by_fields(index: usize) -> Vec<Cite> {
    by_fields_in(index, None)
}

/// [`by_fields`], where the log's index names the entries that could answer (`within`).
fn by_fields_in(index: usize, within: Option<Places>) -> Vec<Cite> {
    alloc::vec![Cite {
        receipt: None,
        index,
        within,
    }]
}

fn none() -> Vec<Cite> {
    Vec::new()
}

/// The requester of `order` as its first acceptance in `history` records it.
fn requester_of<'a>(order: &str, history: &'a [(Receipt, Entry)]) -> Option<&'a Id> {
    history.iter().find_map(|(_, e)| match &verified(e)?.what {
        What::Acceptance {
            order: o, parties, ..
        } if o.as_str() == order => Some(&parties.requester),
        _ => None,
    })
}

/// The citing entry's effect action, if it records an effect.
fn effect_action(entry: &VerifiedEntry) -> Option<(&Action, &Permit)> {
    match &entry.what {
        What::Effect { action, decision } => Some((action, decision)),
        _ => None,
    }
}

/// The commitment the effect at `receipt` in `history` erases, where it is an `erase_statement` effect.
fn erased_by<'a>(
    receipt: &Receipt,
    history: &'a History,
) -> Option<&'a crate::module_interface::Digest> {
    history.iter().find_map(|(r, e)| match &verified(e)?.what {
        What::Effect {
            action: Action::EraseStatement { commitment, .. },
            ..
        } if r == receipt => Some(commitment),
        _ => None,
    })
}

/// The commitment `entry` erases: an `erasure` entry's, or an `erase_statement` decision's or effect's.
fn erasing(entry: &VerifiedEntry) -> Option<&crate::module_interface::Digest> {
    match &entry.what {
        What::Erasure { evidence } => Some(evidence),
        What::Effect {
            action: Action::EraseStatement { commitment, .. },
            ..
        } => Some(commitment),
        What::Decide { request, .. } => match &request.action {
            Action::EraseStatement { commitment, .. } => Some(commitment),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the erasure `entry` decides, carries out or records rests on a permitting decision whose action sets
/// `overrides_citations` (`erasure-of-cited-evidence`, `T-020-39`): a decision's own action; an effect's permitting
/// decision, by its permit's receipt, never the effect's own word; and an erasure record's, through the erase effect
/// of its commitment that this log holds done.
fn overrides_citations(entry: &VerifiedEntry, history: &History) -> bool {
    let sets = |action: &Action| {
        matches!(
            action,
            Action::EraseStatement {
                overrides_citations: true,
                ..
            }
        )
    };
    let decided = |permit: &Permit| {
        entry_at(permit.receipt(), history)
            .and_then(permitted)
            .is_some_and(
                |d| matches!(&d.what, What::Decide { request, .. } if sets(&request.action)),
            )
    };
    match &entry.what {
        What::Decide { request, .. } => sets(&request.action),
        What::Effect {
            action: Action::EraseStatement { .. },
            decision,
        } => decided(decision),
        What::Erasure { evidence } => history.iter().any(|(_, e)| {
            verified(e).is_some_and(|effect| {
                matches!(&effect.what, What::Effect {
                    action: Action::EraseStatement { commitment, .. },
                    decision,
                } if commitment == evidence && decided(decision) && result_done(effect, history))
            })
        }),
        _ => false,
    }
}

/// Whether `entry` is one that can rest on a statement: anything but the erasure's own path (its decision, effect
/// and record) and a read of a statement or a permission over one, which rest on nothing they name.
fn rests_on_statements(entry: &VerifiedEntry) -> bool {
    !matches!(
        &entry.what,
        What::Erasure { .. }
            | What::CheckRead { .. }
            | What::GrantPermission { .. }
            | What::RevokePermission { .. }
            | What::Result { .. }
            | What::Effect {
                action: Action::EraseStatement { .. },
                ..
            }
    ) && !matches!(&entry.what, What::Decide { request, .. }
        if matches!(request.action, Action::EraseStatement { .. }))
}

/// Whether `value` holds `needle` anywhere.
fn holds_value(value: &serde_json::Value, needle: &serde_json::Value) -> bool {
    value == needle
        || match value {
            serde_json::Value::Array(items) => items.iter().any(|v| holds_value(v, needle)),
            serde_json::Value::Object(map) => map.values().any(|v| holds_value(v, needle)),
            _ => false,
        }
}

/// Whether `entry` cites the statement kept under `commitment`: the receipt of a stated entry of `history` naming
/// it, or the commitment itself, anywhere in what it records.
fn cites_statement(
    entry: &VerifiedEntry,
    commitment: &crate::module_interface::Digest,
    history: &History,
) -> bool {
    let Ok(what) = serde_json::to_value(&entry.what) else {
        return false;
    };
    let mut needles: Vec<serde_json::Value> = history
        .iter()
        .filter(|(_, e)| stated(e).is_some_and(|s| &s.commitment == commitment))
        .filter_map(|(r, _)| serde_json::to_value(r).ok())
        .collect();
    needles.extend(serde_json::to_value(commitment).ok());
    needles.iter().any(|n| holds_value(&what, n))
}

/// The provider of `segment` of `order`: the one this log's `move_value` effect for it names.
fn segment_provider<'a>(order: &Id, segment: &Id, history: &'a History) -> Option<&'a Id> {
    history
        .iter()
        .find_map(|(_, e)| match effect_action(verified(e)?)? {
            (
                Action::MoveValue {
                    order: o,
                    segment: s,
                    provider,
                    ..
                },
                _,
            ) if o == order && s == segment => Some(provider),
            _ => None,
        })
}

/// Whether the `move_value` effect of `segment` of `order` has no final outcome in `history`: a result `done` or `failed`,
/// or a permitted confirmation of its outcome ([`settled`]).
fn move_without_outcome(order: &Id, segment: &Id, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        verified(e)
            .and_then(effect_action)
            .is_some_and(|(action, _)| {
                matches!(action, Action::MoveValue { order: o, segment: s, .. } if o == order && s == segment)
            })
            && !settled(e, history)
    })
}

/// Whether `settled`, an earlier input, settles the move of the `move_value` effect at `effect` on its own provider's
/// answer to Core's status question (`unknown-outcome-settles-on-its-confirmation`, #634), in this order in the log:
/// the move's `unanswered` result; then Core's `ask_status` of its segment, to its provider; then a verified result
/// that provider made about the order and segment, and the question's `done` result; then, from the evidence resting on
/// that result, `settled` itself: a `segment_settled` of the move's order and segment, of a part this log holds no
/// `stuck_declared` of. Grading that answer against the tuple's floor is `CMP-EVIDENCE`'s, before the settlement; the
/// log holds a commitment to the answer's bytes, not the bytes. One pass over the history before `settled`.
fn settled_on_its_status_answer(effect: &Receipt, settled: &Entry, history: &History) -> bool {
    let Some(i) = verified(settled).and_then(input) else {
        return false;
    };
    let Observed::SegmentSettled { evidence } = &i.observed else {
        return false;
    };
    // `settled` is the history's own entry, so where it stands is where it was appended.
    let Some(at) = history.iter().position(|(_, x)| core::ptr::eq(x, settled)) else {
        return false;
    };
    let before = &history[..at];
    let Some((order, segment, provider)) = before.iter().find_map(|(r, e)| {
        match effect_action(verified(e).filter(|_| r == effect)?)? {
            (
                Action::MoveValue {
                    order,
                    segment,
                    provider,
                    ..
                },
                _,
            ) => Some((order, segment, provider)),
            _ => None,
        }
    }) else {
        return false;
    };
    if i.subject.order.as_str() != order.as_str()
        || i.subject.segment.as_ref().map(|s| s.as_str()) != Some(segment.as_str())
    {
        return false;
    }
    let declared_stuck = history.iter().any(|(_, e)| {
        verified(e).and_then(input).is_some_and(|d| {
            matches!(d.observed, Observed::StuckDeclared { .. })
                && d.subject.order == i.subject.order
                && d.subject.part == i.subject.part
        })
    });
    if declared_stuck {
        return false;
    }
    // Read in the log's order: each step counts only after the one before it.
    let mut unanswered = false;
    let mut asked: Vec<&Receipt> = Vec::new();
    let mut answered = false;
    let mut answers: Vec<&Receipt> = Vec::new();
    let mut rests_on: Vec<&Receipt> = Vec::new();
    for (r, e) in before {
        match e {
            Entry::Verified(v) => match &v.what {
                What::Result { effect: of }
                    if of == effect && v.outcome == (Outcome::Unanswered {}) =>
                {
                    unanswered = true;
                }
                What::Result { effect: of }
                    if v.outcome == (Outcome::Done {}) && asked.contains(&of) =>
                {
                    answered = true;
                }
                What::Evidence {
                    evidence: id,
                    order: o,
                    segment: s,
                    rests_on: on,
                    ..
                } if answered && id.as_str() == evidence.as_str() && o == order && s == segment => {
                    rests_on.extend(on.iter());
                }
                _ if unanswered
                    && effect_action(v).is_some_and(|(action, _)| {
                        matches!(action, Action::AskStatus { order: o, segment: s, provider: p, .. }
                            if o == order && s == segment && p == provider)
                    }) =>
                {
                    asked.push(r);
                }
                _ => {}
            },
            Entry::Stated(s)
                if !asked.is_empty()
                    && matches!(s.attribution, Attribution::Verified { .. })
                    && s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE
                    && maker_provider(s) == provider
                    && s.about.as_ref().is_some_and(|a| {
                        a.order.as_ref() == Some(order) && a.segment.as_ref() == Some(segment)
                    }) =>
            {
                answers.push(r);
            }
            Entry::Stated(_) => {}
        }
    }
    answered && rests_on.iter().any(|on| answers.contains(on))
}

/// Whether `history` holds an `ask_reversal` effect of `segment` of `order` with no final result: its outcome unknown, so
/// it is resolved under its own transaction, never asked again (`T-020-61`, the review of #355's round 2, H1).
fn reversal_ask_without_outcome(order: &Id, segment: &Id, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        verified(e)
            .and_then(effect_action)
            .is_some_and(|(action, _)| {
                matches!(action, Action::AskReversal { order: o, segment: s, .. } if o == order && s == segment)
            })
            && !settled(e, history)
    })
}

/// Whether `transaction` is one Core's own question about `segment` of `order` names: a stated `operation` about that order
/// and segment under it. A repeat names the segment's own transaction, never another segment's (`T-020-63`).
fn is_segments_transaction(order: &Id, segment: &Id, transaction: &Id, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        stated(e).is_some_and(|s| {
            s.what.statement.as_str() == crate::provider_role::OPERATION_SHAPE
                && s.about.as_ref().is_some_and(|a| {
                    a.order.as_ref() == Some(order)
                        && a.segment.as_ref() == Some(segment)
                        && a.transaction.as_ref() == Some(transaction)
                })
        })
    })
}

/// The citing entry's recorded input, if it records one.
fn input(entry: &VerifiedEntry) -> Option<&crate::state_machine::RecordedInput> {
    match &entry.what {
        What::Input { input } => Some(input),
        _ => None,
    }
}

/// The input's own order.
fn input_order(entry: &VerifiedEntry) -> &str {
    input(entry).map_or("", |i| i.subject.order.as_str())
}

/// The provider, operator or module a stated entry names as making it: the actor whose key signs, attributed or
/// claimed. Every row comparing a statement's maker reads this, never the party it states for, which a sibling under
/// the same publisher shares.
fn maker_provider(statement: &StatedEntry) -> &Id {
    &statement.attribution.maker().acts
}

/// The transaction of the hold whose stated entry is at `held`: the one its entry is about, the hold's own id.
fn hold_transaction<'a>(held: &Receipt, history: &'a History) -> Option<&'a Id> {
    history.iter().find_map(|(r, e)| {
        let s = stated(e).filter(|_| r == held)?;
        (s.what.statement.as_str() == crate::provider_role::HOLD_SHAPE)
            .then(|| s.about.as_ref()?.transaction.as_ref())
            .flatten()
    })
}

/// The session a customer's acceptance of fault at `act` was asked in, and when it was decided: where the entry at
/// that receipt is a `decide` of `accept_fault`.
fn fault_session<'a>(
    act: &Receipt,
    history: &'a History,
) -> Option<(&'a Id, &'a crate::router_api::Timestamp)> {
    history.iter().find_map(|(r, e)| {
        let v = verified(e).filter(|_| r == act)?;
        match &v.what {
            What::Decide {
                request:
                    DecisionRequest {
                        action:
                            Action::AcceptFault {
                                session: Some(session),
                                ..
                            },
                        ..
                    },
                ..
            } => Some((session, &v.when.at)),
            _ => None,
        }
    })
}

/// When `segment` of `order` started, by this log: the time of the first `move_value` effect on it (`REQ-QTE-6`).
fn segment_started<'a>(
    order: &Id,
    segment: &Id,
    history: &'a History,
) -> Option<&'a crate::router_api::Timestamp> {
    history.iter().find_map(|(_, e)| {
        let v = verified(e)?;
        match &v.what {
            What::Effect {
                action:
                    Action::MoveValue {
                        order: o,
                        segment: s,
                        ..
                    },
                ..
            } if o == order && s == segment => Some(&v.when.at),
            _ => None,
        }
    })
}

/// The order `transaction` belongs to, and the segment, where it names one: those the first stated entry naming it
/// under an order names (see `transaction-belongs-to-one-order`). [`attribute`](super::attribute) reads it too, for a
/// publisher's record of a node's segments about an order (`T-020-36`).
pub(super) fn binding_of<'a>(
    transaction: &Id,
    history: &'a History,
) -> Option<(&'a Id, Option<&'a Id>)> {
    history.iter().find_map(|(_, e)| {
        let s = stated(e)?;
        let (order, t) = order_transaction(s)?;
        (t == transaction).then(|| (order, segment_of(s)))
    })
}

/// The segment a stated entry is about, where it names one.
fn segment_of(statement: &StatedEntry) -> Option<&Id> {
    statement.about.as_ref()?.segment.as_ref()
}

/// Whether `statement` is about what the entry citing it is about: the order its `about` names is `order`, the
/// segment it names is `segment` where the citing entry names one, and the transaction it names belongs to `order`
/// and, where the citing entry names a segment, to that segment. A statement about nothing is citable on its body;
/// the log verifies none whose body names a transaction ([`attribute`](super::attribute)).
fn about_agrees(
    statement: &StatedEntry,
    order: Option<&Id>,
    segment: Option<&Id>,
    history: &History,
) -> bool {
    let Some(about) = &statement.about else {
        return true;
    };
    about.order.as_ref().is_none_or(|o| Some(o) == order)
        && about
            .segment
            .as_ref()
            .is_none_or(|s| segment.is_none_or(|c| c == s))
        && about
            .transaction
            .as_ref()
            .is_none_or(|t| match binding_of(t, history) {
                Some((o, s)) => Some(o) == order && segment.is_none_or(|c| s == Some(c)),
                None => order.is_none() && segment.is_none(),
            })
}

/// A stated entry made by `party`, about what its citing entry is about: its signature verified, `party` the actor
/// whose key signs it ([`maker_provider`]), and its `about` the citing entry's ([`about_agrees`]). An unverified
/// statement is attributed to no one (`REQ-AUD-2`).
fn statement_by(
    target: &Entry,
    party: &Id,
    order: Option<&Id>,
    segment: Option<&Id>,
    history: &History,
) -> Match {
    match stated(target) {
        Some(s) => judge(
            true,
            &[
                matches!(s.attribution, Attribution::Verified { .. }),
                maker_provider(s) == party,
                about_agrees(s, order, segment, history),
            ],
        ),
        None => Match::NotTarget,
    }
}

/// The stated entry a report of a pair cites: a verified `result` (provider-role's shape, not a hold, terms, notice
/// or judgement), made by the report's party, about the pair's order and the report's own segment, naming it, through
/// a transaction first bound to that segment ([`about_the_segment`]). A statement about nothing backs no report
/// (`T-020-38`'s review): [`about_agrees`] would take it on its body, which the log holds only by commitment.
fn report_statement(target: &Entry, order: &Id, report: &Report, history: &History) -> Match {
    match stated(target) {
        Some(s) => judge(
            true,
            &[
                matches!(s.attribution, Attribution::Verified { .. }),
                s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE,
                maker_provider(s) == &report.party,
                s.about
                    .as_ref()
                    .is_some_and(|a| a.segment.as_ref() == Some(&report.segment))
                    && about_the_segment(s, order, &report.segment, history),
            ],
        ),
        None => Match::NotTarget,
    }
}

/// A stated entry about what its citing entry is about ([`about_agrees`]).
fn statement_about(
    target: &Entry,
    order: Option<&Id>,
    segment: Option<&Id>,
    history: &History,
) -> Match {
    match stated(target) {
        Some(s) => judge(true, &[about_agrees(s, order, segment, history)]),
        None => Match::NotTarget,
    }
}

/// The citation table, in the order the engine reads it. `contracts/core-internal/README.md` lists it.
pub static RELATIONS: [Relation; 132] = [
    Relation {
        name: "effect-permits-a-decided-action",
        spec: &["REQ-AUZ-1"],
        quantifier: Quantifier::Exists,
        refusal: "an effect's permit names a permitted decide entry of this log",
        fields: &[
            (
                "request",
                "an effect's permit names its decide entry's request",
            ),
            (
                "decision",
                "an effect's permit names its decide entry's decision",
            ),
            (
                "action",
                "an effect's action is the one its decide entry decided",
            ),
        ],
        cites: |e, _| match effect_action(e) {
            Some((Action::ResolveStuck { .. }, _)) | None => none(),
            Some((_, permit)) => alloc::vec![by_receipt(permit.receipt(), 0)],
        },
        answers: |e, _, t, _| {
            let (Some((action, permit)), Some(t)) = (effect_action(e), permitted(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Decide { request, decision } => judge(
                    true,
                    &[
                        &request.request == permit.request(),
                        decision == permit.decision(),
                        &request.action == action,
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "stuck-effect-permits-a-stuck-move",
        spec: &["REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck order's effect names a permitted stuck move of this log, never a decide",
        fields: &[
            (
                "request",
                "a stuck order's effect names its stuck move's request",
            ),
            (
                "decision",
                "a stuck order's effect names its stuck move's decision",
            ),
            (
                "order",
                "a stuck order's effect is for its stuck move's order",
            ),
            (
                "carries_out",
                "a stuck order's effect carries out its stuck move's decide step",
            ),
        ],
        cites: |e, _| match effect_action(e) {
            Some((Action::ResolveStuck { .. }, permit)) => {
                alloc::vec![by_receipt(permit.receipt(), 0)]
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                Some((
                    Action::ResolveStuck {
                        order, carries_out, ..
                    },
                    permit,
                )),
                Some(t),
            ) = (effect_action(e), permitted(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::StuckMove { request, decision } => judge(
                    true,
                    &[
                        &request.request == permit.request(),
                        decision == permit.decision(),
                        &request.order == order,
                        &request.carries_out == carries_out,
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "permit-backs-one-effect",
        spec: &["INV-8"],
        quantifier: Quantifier::NoneOther,
        refusal: "a permit backs one effect only",
        fields: &[],
        cites: |e, _| {
            effect_action(e).map_or_else(none, |_| by_fields_in(0, e.index.on_permit.clone()))
        },
        answers: |e, _, t, _| {
            let (Some((_, permit)), Some(t)) = (effect_action(e), verified(t)) else {
                return Match::NotTarget;
            };
            judge(
                t != &e.entry
                    && matches!(&t.what, What::Effect { decision, .. } if decision == permit),
                &[],
            )
        },
    },
    Relation {
        name: "decision-is-for-its-caller",
        spec: &["REQ-AUZ-1"],
        quantifier: Quantifier::Exists,
        refusal: "a decision is recorded for its request's caller: its actor is the caller",
        fields: &[],
        // None to point to: policy answers a decision for the caller its request names, so an entry recording it as
        // another actor's is refused, and no decision for one actor is read as another's.
        cites: |e, _| match &e.what {
            What::Decide { request, .. } if e.who != request.caller => by_fields(0),
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "handed-on-route-starts-on-its-holding-record",
        spec: &["REQ-ORD-40", "REQ-ORD-43", "INV-5"],
        quantifier: Quantifier::Exists,
        refusal: "a route handed on starts on its holding account's record of the withdrawal in this log",
        fields: &[
            (
                "holder",
                "a route handed on starts on the record of the holding account its order's hand-on named",
            ),
            (
                "node",
                "a route handed on starts its first move from the node its holding record names",
            ),
            (
                "provider",
                "a route handed on's first move is run by the provider its own plan names for it",
            ),
        ],
        // A route handed on has no withdrawal of its own: the holding account's record proves its start, so its
        // first move rests on it. The record is the holding account's that the hand-on named (an operator's
        // `resolve_stuck` hand-on's `by`; for the customer's, the linked route's first provider, which holds the
        // value), at the node the first segment moves from, and the move is run by the provider the linked route's
        // own plan names, which needn't be the holding account: a plain wallet holds and runs no segment (`T-020-33`,
        // the owner's form `hand-on-wallet-holder`; `T-020-36`'s item 4).
        cites: |e, h| match effect_action(e) {
            Some((Action::MoveValue { order, segment, .. }, _))
                if handed_on_from_of(order.as_str(), h).is_some()
                    && first_segment_of(order.as_str(), segment.as_str(), h) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some((
                Action::MoveValue {
                    order,
                    segment,
                    provider,
                    ..
                },
                _,
            )) = effect_action(e)
            else {
                return Match::NotTarget;
            };
            match verified(t).map(|t| &t.what) {
                Some(What::HoldingWithdrawal {
                    order: o,
                    handed_on_from,
                    holder,
                    node,
                    ..
                }) => {
                    // The first segment as the linked route's own plan names it.
                    let plan = h.iter().find_map(|(_, x)| {
                        verified(x)
                            .and_then(input)
                            .filter(|i| i.subject.order.as_str() == order.as_str())
                            .and_then(|i| planned(i, segment.as_str()))
                    });
                    // The node's holding account, as the hand-on names it: the operator's, a stuck order's
                    // `resolve_stuck` hand-on onto this order, names it as its `by`; the customer's, after a failed
                    // final deposit, starts the linked route at its own first segment's provider, which holds the
                    // value there (`hand_on/`'s two bases).
                    let operators: Vec<&Id> = h
                        .iter()
                        .filter_map(|(_, x)| match verified(x).and_then(effect_action) {
                            Some((
                                Action::ResolveStuck {
                                    order: from,
                                    resolution:
                                        Resolution::HandOn {
                                            by, linked_order, ..
                                        },
                                    ..
                                },
                                _,
                            )) if from == handed_on_from && linked_order == order => Some(by),
                            _ => None,
                        })
                        .collect();
                    let named = if operators.is_empty() {
                        plan.is_some_and(|s| s.provider.as_str() == holder.as_str())
                    } else {
                        operators.contains(&holder)
                    };
                    judge(
                        o == order
                            && handed_on_from_of(order.as_str(), h)
                                == Some(handed_on_from.as_str()),
                        &[
                            named,
                            plan.is_some_and(|s| {
                                matches!(&s.from.node, crate::provider_role::NodeRef::Inner(n)
                                    if n.as_str() == node.as_str())
                            }),
                            plan.is_some_and(|s| s.provider.as_str() == provider.as_str()),
                        ],
                    )
                }
                // A reserve start proves the start where the value rests in the reserve's own books: the reserve is
                // the one the operator's hand-on named, the move starts from the node it names, and the move is run
                // by the reserve itself, which is also the provider the linked route's own plan names for it: one
                // party's word covers the start and the first move (`REQ-ORD-40`, `INV-5`).
                Some(What::ReserveStart {
                    order: o,
                    handed_on_from,
                    reserve,
                    node,
                    ..
                }) => {
                    let plan = h.iter().find_map(|(_, x)| {
                        verified(x)
                            .and_then(input)
                            .filter(|i| i.subject.order.as_str() == order.as_str())
                            .and_then(|i| planned(i, segment.as_str()))
                    });
                    let named = h.iter().any(|(_, x)| {
                        matches!(
                            verified(x).and_then(effect_action),
                            Some((
                                Action::ResolveStuck {
                                    order: from,
                                    resolution: Resolution::HandOn { by, linked_order, .. },
                                    ..
                                },
                                _,
                            )) if from == handed_on_from && linked_order == order && by == reserve
                        )
                    });
                    judge(
                        o == order
                            && handed_on_from_of(order.as_str(), h)
                                == Some(handed_on_from.as_str()),
                        &[
                            named,
                            plan.is_some_and(|s| {
                                matches!(&s.from.node, crate::provider_role::NodeRef::Inner(n)
                                    if n.as_str() == node.as_str())
                            }),
                            reserve == provider
                                && plan.is_some_and(|s| s.provider.as_str() == provider.as_str()),
                        ],
                    )
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "move-rests-on-its-authorisation",
        spec: &["REQ-AUZ-3"],
        quantifier: Quantifier::Exists,
        refusal: "a value-moving effect rests on a permitted authorisation of this log",
        fields: &[
            (
                "order",
                "a value-moving effect's authorisation is of its order",
            ),
            (
                "destination",
                "a value-moving effect's route ends at its authorisation's destination",
            ),
            (
                "to_asset",
                "a value-moving effect's route delivers its authorisation's to asset",
            ),
            (
                "floor",
                "a value-moving effect's route delivers at least its authorisation's floor",
            ),
            (
                "part",
                "a value-moving effect's authorisation covers the part its segment is of",
            ),
            (
                "in_force",
                "a value-moving effect's authorisation is in force for its part: its terms are those its part's latest setting authorisation set",
            ),
        ],
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        // Destinations change per part, so an authorisation may cover only some parts, and a replacement replaces
        // the earlier one for the parts it names alone (`T-021-04`).
        answers: |e, _, t, h| {
            let (
                Some((
                    Action::MoveValue {
                        order,
                        segment,
                        authorisation,
                        route,
                        ..
                    },
                    _,
                )),
                Some(v),
            ) = (effect_action(e), permitted(t))
            else {
                return Match::NotTarget;
            };
            match &v.what {
                What::Authorise {
                    authorisation: a, ..
                } => {
                    let part = part_of_segment(order.as_str(), segment.as_str(), h);
                    // In force: the terms of the part's latest authorisation that set them; a restatement by
                    // anyone but the customer sets nothing (`only-the-customer-sets-new-terms`).
                    let replaced = part.is_some_and(|p| {
                        in_force(order.as_str(), Some(p), h)
                            .is_some_and(|current| terms(current) != terms(a))
                    });
                    judge(
                        &a.authorisation == authorisation,
                        &[
                            &a.order == order,
                            a.destination == route.destination,
                            a.to_asset == route.to_asset,
                            a.floor
                                .as_ref()
                                .is_none_or(|f| &route.delivers >= f.amount()),
                            // An unplanned segment is `move-segment-is-in-its-orders-plan`'s.
                            part.is_none_or(|p| covers_part(a, p)),
                            !replaced,
                        ],
                    )
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "only-the-customer-sets-new-terms",
        spec: &["REQ-AUZ-3", "REQ-ORD-34", "INV-10"],
        quantifier: Quantifier::NoneOther,
        refusal: "an authorisation with terms other than those in force is the customer's: anyone else's restates them",
        fields: &[],
        // Two engines may each read the same terms in force and permit one authorisation each; whichever comes
        // last, an operator's restatement can't bring the old destination back (`T-021-04`'s review). The first
        // authorisation of a part sets its terms, whoever gives it (`REQ-AUZ-9`).
        cites: |e, _| match (&e.what, &e.outcome) {
            (What::Authorise { .. }, Outcome::Permitted {}) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (
                What::Authorise {
                    authorisation: a, ..
                },
                Some(What::Authorise {
                    authorisation: t_a, ..
                }),
            ) = (&e.what, permitted(t).map(|v| &v.what))
            else {
                return Match::NotTarget;
            };
            if by_the_customer(a, h) {
                return Match::NotTarget;
            }
            judge(
                covered_parts(a, h).into_iter().any(|p| {
                    in_force(a.order.as_str(), p, h).is_some_and(|current| {
                        core::ptr::eq(current, t_a) && terms(current) != terms(a)
                    })
                }),
                &[],
            )
        },
    },
    Relation {
        name: "only-the-payer-moves-the-origin-account",
        spec: &["REQ-AUZ-3", "REQ-AUZ-4", "REQ-ORD-17"],
        quantifier: Quantifier::Exists,
        refusal: "a part's origin account is set by its first authorisation, and moved only by the order's payer",
        fields: &[],
        // A delivery back to the origin is a refund of the payer's value, so neither the requester nor the operator
        // redirects it (the owner's form default). None to point to: the authorisation is refused where it names
        // another origin account than the one in force for a part it covers, and isn't the payer's.
        cites: |e, h| match (&e.what, &e.outcome) {
            (
                What::Authorise {
                    authorisation: a, ..
                },
                Outcome::Permitted {},
            ) if !by_the_payer(a, h)
                && covered_parts(a, h).into_iter().any(|p| {
                    origin_account_in_force(a.order.as_str(), p, h)
                        .is_some_and(|current| current != a.origin_account.as_ref())
                }) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "owner-change-rests-on-its-destination-check",
        spec: &["REQ-ORD-24"],
        quantifier: Quantifier::Exists,
        refusal: "an order waiting on a new owner rests on a destination check of this log that found one",
        fields: &[],
        cites: |e, _| match &e.what {
            What::OrderRefusal {
                order: Some(_),
                class: OrderRefusalClass::DestinationOwnerChanged,
                ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::OrderRefusal {
                    order: Some(order), ..
                },
                Some(What::DestinationCheck {
                    order: o, outcome, ..
                }),
            ) => judge(
                o == order && *outcome == DestinationOutcome::OwnerChanged,
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "move-rests-on-its-orders-acceptance",
        spec: &["REQ-ORD-34"],
        quantifier: Quantifier::Exists,
        refusal: "a value-moving effect rests on an acceptance of its order in this log",
        fields: &[
            (
                "authorisation",
                "a value-moving effect's acceptance names its authorisation",
            ),
            (
                "part",
                "a value-moving effect's acceptance has a yes for the part its segment is of",
            ),
        ],
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (
                Some((
                    Action::MoveValue {
                        order,
                        segment,
                        authorisation,
                        ..
                    },
                    _,
                )),
                Some(t),
            ) = (effect_action(e), verified(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Acceptance {
                    order: o,
                    authorisation: a,
                    basis,
                    yeses,
                    ..
                } => {
                    // A given acceptance has a yes per part it accepts; an automatic deposit's has none, for the
                    // order's one part. A part's first move is `first-move-rests-on-its-parts-yes`'s, and an
                    // unplanned segment `move-segment-is-in-its-orders-plan`'s.
                    let part = part_of_segment(order.as_str(), segment.as_str(), h);
                    let first = first_segment_part(e, h).is_some();
                    let covered = first
                        || basis.on_a_deposit()
                        || part.is_none_or(|p| yeses.iter().any(|y| y.part.as_str() == p));
                    judge(o == order, &[a == authorisation, covered])
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "automatic-deposit-rests-on-its-arrival",
        spec: &["REQ-ORD-15", "REQ-ORD-32"],
        quantifier: Quantifier::Exists,
        refusal: "an acceptance on an automatic deposit rests on an arrival of its order in this log",
        fields: &[
            (
                "reserve",
                "an automatic deposit's arrival is at the acceptance's origin reserve",
            ),
            (
                "requester",
                "an automatic deposit's arrival names the acceptance's requester as the holder, where it names one",
            ),
            (
                "destination",
                "an automatic deposit's arrival names the destination of the acceptance's authorisation, where it names one",
            ),
            (
                "set_for",
                "an automatic deposit's destination was set for the acceptance's requester",
            ),
        ],
        // An automatic deposit's acceptance, and one its customer gave on the deposit for a route with no firm rate
        // (`given_on_deposit`, `REQ-QTE-10`, `T-020-39`): each rests on the deposit, in place of a yes.
        cites: |e, _| match &e.what {
            What::Acceptance { basis, .. } if basis.on_a_deposit() => by_fields(0),
            _ => none(),
        },
        // `T-020-50`: the arrival's holder is the order's requester, and a destination its notice names is the one the
        // order's authorisation is for, set for that requester. The log reads no notice's body, so this holds Core's
        // own arrival entry to the order; Core checks the entry against the kept notice before it builds it.
        answers: |e, _, t, h| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::Acceptance {
                    order,
                    origin_reserve,
                    authorisation,
                    parties,
                    ..
                },
                Some(What::Arrival {
                    reserve,
                    order: Some(arrived_for),
                    holder,
                    destination,
                    ..
                }),
            ) => judge(
                arrived_for == order,
                &[
                    reserve == origin_reserve,
                    holder.as_ref().is_none_or(|h| h == &parties.requester),
                    destination.as_ref().is_none_or(|d| {
                        h.iter().any(|(_, e)| match permitted(e).map(|v| &v.what) {
                            Some(What::Authorise {
                                authorisation: a, ..
                            }) => {
                                &a.authorisation == authorisation
                                    && a.destination.reserve.as_str() == d.reserve
                                    && a.destination.node == d.node
                                    && a.destination.account.as_str() == d.account
                                    && a.to_asset == d.asset
                            }
                            _ => false,
                        })
                    }),
                    destination
                        .as_ref()
                        .is_none_or(|d| d.set_for == parties.requester.as_str()),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "split-deposit-arrival-names-its-part",
        spec: &["REQ-ORD-15", "REQ-ORD-42"],
        quantifier: Quantifier::Exists,
        refusal: "a split route of an order accepted on an automatic deposit rests on an arrival naming each part",
        fields: &[],
        // An automatic deposit's order of more than one part: each part's value arrived, and its arrival says which
        // part it is for. One of one part needs none.
        cites: |e, h| match input(e).map(|i| (i, &i.observed)) {
            Some((i, Observed::RouteChosen { parts, .. }))
                if parts.len() > 1 && deposited(i.subject.order.as_str(), h) =>
            {
                (0..parts.len()).flat_map(by_fields).collect()
            }
            _ => none(),
        },
        answers: |e, c, t, _| {
            let (Some(i), Some(What::Arrival { order, part, .. })) =
                (input(e), verified(t).map(|t| &t.what))
            else {
                return Match::NotTarget;
            };
            let Observed::RouteChosen { parts, .. } = &i.observed else {
                return Match::NotTarget;
            };
            judge(
                order
                    .as_ref()
                    .is_some_and(|o| o.as_str() == i.subject.order.as_str())
                    && parts.get(c.index).is_some_and(|p| {
                        part.as_ref()
                            .is_some_and(|q| q.as_str() == p.part_id.as_str())
                    }),
                &[],
            )
        },
    },
    Relation {
        name: "order-holds-one-acceptance-basis",
        spec: &["REQ-ORD-32", "REQ-ORD-34"],
        quantifier: Quantifier::NoneOther,
        refusal: "an order is accepted on one basis: given, or an automatic deposit, never both",
        fields: &[],
        cites: |e, _| match &e.what {
            What::Acceptance { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::Acceptance { order, basis, .. },
                Some(What::Acceptance {
                    order: o, basis: b, ..
                }),
            ) => judge(o == order && b != basis, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "first-move-rests-on-its-parts-yes",
        spec: &["REQ-ORD-32"],
        quantifier: Quantifier::Exists,
        refusal: "a part's first move rests on an acceptance of its order naming that part's yes",
        fields: &[
            (
                "origin_reserve",
                "a part's first move is from the origin reserve its part's yes names",
            ),
            (
                "provider",
                "a part's first move, its withdrawal, is made by its origin reserve",
            ),
        ],
        cites: |e, h| match first_segment_part(e, h) {
            Some(_) => by_fields(0),
            None => none(),
        },
        answers: |e, _, t, h| {
            let (
                Some((
                    Action::MoveValue {
                        order,
                        origin_reserve,
                        provider,
                        ..
                    },
                    _,
                )),
                Some(part),
                Some(t),
            ) = (effect_action(e), first_segment_part(e, h), verified(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                // An automatic deposit's order moves on no yes (`REQ-ORD-32`), nor one its customer accepted on the
                // deposit (`REQ-QTE-10`): from its origin reserve, which holds the deposit.
                What::Acceptance {
                    order: o, basis, ..
                } if o == order && basis.on_a_deposit() => {
                    judge(true, &[true, provider == origin_reserve])
                }
                What::Acceptance {
                    order: o,
                    basis: AcceptanceBasis::Given,
                    yeses,
                    ..
                } if o == order => match yeses.iter().find(|y| y.part.as_str() == part) {
                    Some(yes) => judge(
                        true,
                        &[
                            &yes.origin_reserve == origin_reserve,
                            provider == origin_reserve,
                        ],
                    ),
                    None => Match::NotTarget,
                },
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "stuck-effect-moves-the-decided-resolution",
        spec: &["REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck order's effect carries out a permitted decide step of this log",
        fields: &[
            (
                "order",
                "a stuck order's effect is for its decide step's order",
            ),
            (
                "resolution",
                "a stuck order's effect moves exactly the resolution its decide step named",
            ),
            (
                "transaction",
                "a stuck order's effect goes under the transaction its decide step named",
            ),
        ],
        cites: |e, _| match effect_action(e) {
            Some((Action::ResolveStuck { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                Some((
                    Action::ResolveStuck {
                        order,
                        carries_out,
                        resolution,
                        transaction,
                    },
                    _,
                )),
                Some(t),
            ) = (effect_action(e), permitted(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::StuckDecide {
                    request, decision, ..
                } => judge(
                    request.request == carries_out.request && decision == &carries_out.decision,
                    &[
                        &request.order == order,
                        &request.resolution == resolution,
                        &request.transaction == transaction,
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "stuck-resolution-transaction-is-its-own",
        spec: &["REQ-AUZ-4", "REQ-ORD-38"],
        quantifier: Quantifier::NoneOther,
        refusal: "a stuck resolution's transaction is its own: no other resolution, statement, move, yes or deposit notice uses it",
        fields: &[],
        // Its outcome's evidence binds through it, so a transaction another entry of the log already uses would let
        // that entry's statements settle this resolution. Its own decide step and effect, and either retried, aside,
        // and, after its decision, its own question and the answers to it.
        cites: |e, _| match resolution_transaction(e) {
            Some(_) => by_fields(0),
            None => none(),
        },
        answers: |e, _, t, h| {
            let Some((_, transaction, decided)) = resolution_transaction(e) else {
                return Match::NotTarget;
            };
            let uses = match t {
                // A statement naming it: any, before the resolution's own decision, which then takes over another
                // question's transaction; after it, only the resolution's own, Core's question and the answers to it,
                // never one binding it to a segment (a move's).
                Entry::Stated(s) => s.about.as_ref().is_some_and(|a| {
                    a.transaction.as_ref() == Some(transaction)
                        && (position(t, h) < decided_at(decided, h)
                            || a.segment.is_some()
                            || !(s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE
                                || (s.what.statement.as_str()
                                    == crate::provider_role::OPERATION_SHAPE
                                    && maker_provider(s) == &e.operator.maker)))
                }),
                Entry::Verified(v) => match &v.what {
                    What::Acceptance { yeses, .. } => yeses.iter().any(|y| {
                        entry_at(&y.reserve_yes, h)
                            .and_then(stated)
                            .and_then(|s| s.about.as_ref())
                            .and_then(|a| a.transaction.as_ref())
                            == Some(transaction)
                    }),
                    What::Arrival { .. } => deposit_of(&v.what, h) == Some(transaction),
                    _ => resolution_transaction(v)
                        .is_some_and(|(_, other, by)| other == transaction && by != decided),
                },
            };
            judge(uses, &[])
        },
    },
    Relation {
        name: "stuck-resolution-transaction-is-unbound-or-its-orders",
        spec: &["REQ-AUZ-4", "REQ-ORD-38"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck resolution's transaction is unbound, or bound at order level to its own order",
        fields: &[],
        // None to point to: the first statement naming the transaction (`binding_of`), where there is one, names
        // this order and no segment.
        cites: |e, h| match resolution_transaction(e) {
            Some((order, transaction, _)) => match binding_of(transaction, h) {
                Some(bound) if bound != (order, None) => by_fields(0),
                _ => none(),
            },
            None => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "hand-on-rests-on-the-linked-orders-acceptance",
        spec: &["REQ-ORD-13", "REQ-ORD-43"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck order's value is handed on only to an order accepted in this log",
        fields: &[(
            "requester",
            "a linked order keeps the requester of the order handed on",
        )],
        cites: |e, _| match effect_action(e) {
            Some((
                Action::ResolveStuck {
                    resolution: Resolution::HandOn { .. },
                    ..
                },
                _,
            )) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (
                Some((
                    Action::ResolveStuck {
                        order,
                        resolution: Resolution::HandOn { linked_order, .. },
                        ..
                    },
                    _,
                )),
                Some(t),
            ) = (effect_action(e), verified(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Acceptance {
                    order: o, parties, ..
                } => judge(
                    o == linked_order,
                    &[requester_of(order.as_str(), h) == Some(&parties.requester)],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "result-ends-an-effect",
        spec: &["REQ-ORD-1", "INV-7"],
        quantifier: Quantifier::Exists,
        refusal: "a result ends an effect entry of this log",
        fields: &[],
        cites: |e, _| match &e.what {
            What::Result { effect } => alloc::vec![by_receipt(effect, 0)],
            _ => none(),
        },
        answers: |_, _, t, _| {
            judge(
                verified(t).is_some_and(|t| matches!(t.what, What::Effect { .. })),
                &[],
            )
        },
    },
    Relation {
        name: "effect-has-one-result",
        spec: &["REQ-ORD-1", "INV-7"],
        quantifier: Quantifier::NoneOther,
        refusal: "an effect has one result",
        fields: &[],
        cites: |e, _| match &e.what {
            What::Result { .. } => by_fields_in(0, e.index.of_effect.clone()),
            _ => none(),
        },
        // One exception: a move whose outcome was unknown, `unanswered`, takes one final result, which settles only
        // on its outcome's confirmation (`unknown-outcome-settles-on-its-confirmation`).
        answers: |e, _, t, _| {
            let (What::Result { effect }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            let settles = t.outcome == (Outcome::Unanswered {})
                && matches!(e.outcome, Outcome::Done {} | Outcome::Failed {});
            judge(
                t != &e.entry
                    && !settles
                    && matches!(&t.what, What::Result { effect: other } if other == effect),
                &[],
            )
        },
    },
    Relation {
        name: "unknown-outcome-settles-on-its-confirmation",
        spec: &["REQ-AUZ-4", "REQ-ORD-1"],
        quantifier: Quantifier::Exists,
        refusal: "a move whose outcome was unknown settles only on a permitted confirmation of its outcome in this log",
        fields: &[(
            "outcome",
            "a move whose outcome was unknown settles on the outcome its confirmation names",
        )],
        // Its first result `unanswered`, its final one follows policy's permitted confirmation, on two actors'
        // word (`outcome-confirmation-rests-on-its-move`). Or, for a `move_value` of a part not declared stuck, a
        // final `done` follows, in the log's order, Core's `ask_status` of the segment, its provider's result about
        // the segment and the question's `done`, then the segment's `segment_settled` on evidence resting on that
        // result (#634): Core took its own question's graded answer as the settlement.
        cites: |e, h| match (&e.what, &e.outcome) {
            (What::Result { effect }, Outcome::Done {} | Outcome::Failed {})
                if h.iter().any(|(_, x)| {
                    verified(x).is_some_and(|r| {
                        matches!(&r.what, What::Result { effect: other } if other == effect)
                            && r.outcome == (Outcome::Unanswered {})
                    })
                }) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, h| {
            let What::Result { effect } = &e.what else {
                return Match::NotTarget;
            };
            if verified(t).and_then(input).is_some() {
                return judge(
                    settled_on_its_status_answer(effect, t, h),
                    &[e.outcome == (Outcome::Done {})],
                );
            }
            let Some(t) = permitted(t) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::ConfirmOutcome { request, .. } => judge(
                    &request.effect == effect,
                    &[match request.outcome {
                        MoveOutcome::Done => e.outcome == (Outcome::Done {}),
                        MoveOutcome::Failed => e.outcome == (Outcome::Failed {}),
                    }],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "outcome-report-rests-on-its-move",
        spec: &["REQ-AUZ-4", "REQ-ORD-1", "ADR-0011"],
        quantifier: Quantifier::Exists,
        refusal: "an outcome's report is of a move of this log whose outcome is unknown",
        fields: &[
            (
                "unknown",
                "an outcome is reported only where its move's result is unanswered",
            ),
            (
                "open",
                "an outcome is reported only while its move is unsettled: no final result and no confirmation",
            ),
            (
                "mover",
                "a move's outcome is reported by its own mover: a move_value's decided-for actor or its accountable party, a stuck resolution's mover",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReportOutcome { request, .. } => alloc::vec![by_receipt(&request.effect, 0)],
            _ => none(),
        },
        answers: |e, _, entry, h| {
            let (What::ReportOutcome { request, .. }, Some(t)) = (&e.what, verified(entry)) else {
                return Match::NotTarget;
            };
            let Some((order, _)) = moved_part(t, h) else {
                return Match::NotTarget;
            };
            judge(
                order == &request.order,
                &[
                    unanswered(entry, h),
                    !settled(entry, h),
                    moved_by(t, &request.reporter, h),
                ],
            )
        },
    },
    Relation {
        name: "one-report-per-effect",
        spec: &["REQ-AUZ-4", "ADR-0011"],
        quantifier: Quantifier::NoneOther,
        refusal: "a move's outcome is reported once: no other permitted report of its effect that stands",
        fields: &[],
        // An identical retry aside, a second report, of the same outcome or the other, is refused while the first
        // stands: the confirmer confirms the one report there is. A report its confirmer declined stands no more, so
        // a new report of the effect replaces it (`outcome-decline-rests-on-its-report`).
        cites: |e, _| match &e.what {
            What::ReportOutcome { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, permitted(t).map(|t| &t.what)) {
            (
                What::ReportOutcome { request, .. },
                Some(
                    other @ What::ReportOutcome {
                        request: earlier, ..
                    },
                ),
            ) => judge(
                earlier.effect == request.effect
                    && other != &e.what
                    && !receipt_of(t, h).is_some_and(|r| declined(r, None, h)),
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "outcome-confirmation-rests-on-its-move",
        spec: &["REQ-AUZ-4", "REQ-ORD-1", "ADR-0011"],
        quantifier: Quantifier::Exists,
        refusal: "an outcome's confirmation is of a move of this log whose outcome is unknown",
        fields: &[(
            "unknown",
            "an outcome is confirmed only where its move's result is unanswered",
        )],
        cites: |e, _| match &e.what {
            What::ConfirmOutcome { request, .. } => alloc::vec![by_receipt(&request.effect, 0)],
            _ => none(),
        },
        answers: |e, _, entry, h| {
            let (What::ConfirmOutcome { request, .. }, Some(t)) = (&e.what, verified(entry)) else {
                return Match::NotTarget;
            };
            let Some((order, _)) = moved_part(t, h) else {
                return Match::NotTarget;
            };
            judge(order == &request.order, &[unanswered(entry, h)])
        },
    },
    Relation {
        name: "outcome-confirmation-rests-on-its-report",
        spec: &["REQ-AUZ-4", "ADR-0011"],
        quantifier: Quantifier::Exists,
        refusal: "an outcome's confirmation cites its mover's permitted report of the same move and outcome",
        fields: &[
            (
                "party",
                "an outcome is confirmed by another accountable party than its reporter's",
            ),
            (
                "login",
                "an outcome is confirmed by another login than its reporter's",
            ),
            (
                "evidence",
                "an outcome's confirmation cites another statement than its report, by another maker, or a segment's done cites its report's own: the moving provider's verified result about that segment, confirmed by neither that provider nor its statement's party, nor the operator's party where the operator publishes it",
            ),
            ("declined", "a declined report is confirmed by nothing"),
        ],
        // Two actors' word: the report is the mover's own decision, the confirmation another actor's, and each rests
        // on its own statement, made by a different maker; or, for a segment's move confirmed done, both rest on the
        // moving provider's own result about the segment, which Core grades at grade 1 to the registered account before
        // it asks (`REQ-AUZ-4`). The log can't read the grade or the register; it holds what it can: a `move_value`'s
        // done, its provider's verified result about that segment. A stuck resolution is confirmed on another maker's
        // statement only. A report its confirmer declined stands no more.
        cites: |e, _| match &e.what {
            What::ConfirmOutcome { request, .. } => alloc::vec![by_receipt(&request.report, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (What::ConfirmOutcome { request, .. }, Some(t)) = (&e.what, permitted(t)) else {
                return Match::NotTarget;
            };
            let What::ReportOutcome {
                request: report, ..
            } = &t.what
            else {
                return Match::NotTarget;
            };
            let makers = (
                entry_at(&report.evidence, h).and_then(stated),
                entry_at(&request.confirmed_with, h).and_then(stated),
            );
            judge(
                report.effect == request.effect
                    && report.order == request.order
                    && report.outcome == request.outcome,
                &[
                    request.confirmer.party != report.reporter.party,
                    request.confirmer.acts != report.reporter.acts,
                    (report.evidence != request.confirmed_with
                        && match makers {
                            (Some(a), Some(b)) => {
                                a != b && a.attribution.maker().party != b.attribution.maker().party
                            }
                            _ => false,
                        })
                        || on_the_moving_providers_own_result(
                            request,
                            report,
                            makers.1,
                            &e.operator.party,
                            h,
                        ),
                    !declined(&request.report, None, h),
                ],
            )
        },
    },
    Relation {
        name: "outcome-confirmation-cites-verified-evidence",
        spec: &["REQ-AUZ-4", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "an outcome's report, its confirmation and its decline each cite a stated entry of this log",
        fields: &[
            (
                "verified",
                "an outcome's report, its confirmation and its decline each cite a verified statement",
            ),
            (
                "result",
                "an outcome's evidence is a provider's result, not a question or another shape",
            ),
            (
                "maker",
                "an outcome's evidence is not the deployment operator's own statement, and a stuck resolution's report rests on the moving provider's own: the deliverer's, or the holding account's for a hand-on",
            ),
            (
                "about",
                "an outcome's evidence is about its move's own order and part: a move_value's own segment, a stuck resolution's own transaction, a hand-on's linked order through the holding account's own transaction",
            ),
            ("after", "an outcome's evidence follows its move in the log"),
            (
                "made",
                "an outcome's evidence was made no earlier than its move",
            ),
            (
                "party",
                "an outcome's evidence is made by a party its order involves: a provider on any of its routes, a holder of a holding account its value rested at, or a publisher of a node it crossed",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReportOutcome { request, .. } => alloc::vec![by_receipt(&request.evidence, 0)],
            What::ConfirmOutcome { request, .. } => {
                alloc::vec![by_receipt(&request.confirmed_with, 0)]
            }
            What::DeclineOutcome { request, .. } => {
                alloc::vec![by_receipt(&request.declined_with, 0)]
            }
            _ => none(),
        },
        answers: |e, _, t, h| {
            let effect = match &e.what {
                What::ReportOutcome { request, .. } => &request.effect,
                What::ConfirmOutcome { request, .. } => &request.effect,
                What::DeclineOutcome { request, .. } => &request.effect,
                _ => return Match::NotTarget,
            };
            let Some(s) = stated(t) else {
                return Match::NotTarget;
            };
            let moved = entry_at(effect, h);
            let about = moved.and_then(verified).is_some_and(|m| {
                evidence_about(
                    &Evidence {
                        statement: s,
                        effect,
                        operator: &e.operator.maker,
                    },
                    m,
                    h,
                )
            });
            // Evidence older than the move can't say what the move came to: neither one appended before it, nor one its
            // maker made before it, appended after.
            let after = match (moved.and_then(|m| position(m, h)), position(t, h)) {
                (Some(m), Some(at)) => at > m,
                _ => false,
            };
            let made = moved
                .and_then(verified)
                .is_some_and(|m| s.when.at.unix_nanos() >= m.when.at.unix_nanos());
            // Made by a party the moved order involves, never an outside provider's word (`confirmer-evidence-party`,
            // `T-020-39`).
            let party = moved
                .and_then(verified)
                .and_then(|m| moved_part(m, h))
                .is_some_and(|(order, _)| party_to_the_order(s, order, h));
            judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    // What a provider answered, never Core's own question re-appended, nor the operator's word.
                    s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE,
                    maker_provider(s) != &e.operator.maker && holders_own(e, moved, s),
                    about,
                    after,
                    made,
                    party,
                ],
            )
        },
    },
    Relation {
        name: "one-confirmation-per-effect",
        spec: &["REQ-AUZ-4", "REQ-ORD-1"],
        quantifier: Quantifier::NoneOther,
        refusal: "a move's outcome is confirmed once: no other permitted confirmation of its effect",
        fields: &[],
        // An identical retry aside, a second confirmation, of the same outcome or the other, is refused: the first
        // settled the move.
        cites: |e, _| match &e.what {
            What::ConfirmOutcome { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, permitted(t).map(|t| &t.what)) {
            (
                What::ConfirmOutcome { request, .. },
                Some(
                    other @ What::ConfirmOutcome {
                        request: earlier, ..
                    },
                ),
            ) => judge(earlier.effect == request.effect && other != &e.what, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "outcome-decline-rests-on-its-report",
        spec: &["REQ-AUZ-4", "ADR-0011"],
        quantifier: Quantifier::Exists,
        refusal: "an outcome's decline cites its mover's permitted report of the same move",
        fields: &[
            (
                "party",
                "an outcome's report is declined by another accountable party than its reporter's",
            ),
            (
                "login",
                "an outcome's report is declined by another login than its reporter's",
            ),
            (
                "evidence",
                "an outcome's decline cites another statement than its report, by another maker",
            ),
            (
                "open",
                "a report is declined only while its move is unsettled and the report stands: no final result, no confirmation, no other decline of it",
            ),
        ],
        // The confirmer's word against the mover's, as a confirmation is: another party and login, on another
        // maker's statement. A declined report settles nothing and frees nothing; a mover can't withdraw its own,
        // which would let one actor swap its word after the fact (`THR-70`).
        cites: |e, _| match &e.what {
            What::DeclineOutcome { request, .. } => alloc::vec![by_receipt(&request.report, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (What::DeclineOutcome { request, .. }, Some(t)) = (&e.what, permitted(t)) else {
                return Match::NotTarget;
            };
            let What::ReportOutcome {
                request: report, ..
            } = &t.what
            else {
                return Match::NotTarget;
            };
            let makers = (
                entry_at(&report.evidence, h).and_then(stated),
                entry_at(&request.declined_with, h).and_then(stated),
            );
            let open = entry_at(&request.effect, h).is_some_and(|m| !settled(m, h))
                && !declined(&request.report, Some(&e.what), h);
            judge(
                report.effect == request.effect && report.order == request.order,
                &[
                    request.decliner.party != report.reporter.party,
                    request.decliner.acts != report.reporter.acts,
                    report.evidence != request.declined_with
                        && match makers {
                            (Some(a), Some(b)) => {
                                a != b && a.attribution.maker().party != b.attribution.maker().party
                            }
                            _ => false,
                        },
                    open,
                ],
            )
        },
    },
    Relation {
        name: "stuck-move-carries-out-its-decide-step",
        spec: &["REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck move carries out a permitted decide step of this log",
        fields: &[
            ("order", "a stuck move is for its decide step's order"),
            (
                "mover",
                "a stuck order's value is moved by another accountable party than the one that decided",
            ),
            (
                "login",
                "a stuck order's value is moved by another login than the one that decided",
            ),
        ],
        cites: |e, _| match &e.what {
            What::StuckMove { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::StuckMove { request: mv, .. }, Some(t)) = (&e.what, permitted(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::StuckDecide {
                    request, decision, ..
                } => judge(
                    request.request == mv.carries_out.request
                        && decision == &mv.carries_out.decision,
                    &[
                        request.order == mv.order,
                        request.decider.party != mv.mover.party,
                        request.decider.acts != mv.mover.acts,
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "stuck-decision-is-of-a-stuck-order",
        spec: &["REQ-ORD-28", "REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck order's decision is of an order this log has an input for",
        fields: &[(
            "observed",
            "a stuck order's decision follows the order's input declaring it stuck or leaving it no route",
        )],
        cites: |e, _| match &e.what {
            What::StuckDecide { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::StuckDecide { request, .. }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            match input(t) {
                Some(i) => judge(
                    i.subject.order.as_str() == request.order.as_str(),
                    &[matches!(
                        i.observed,
                        Observed::StuckDeclared { .. } | Observed::NoRoute { .. }
                    )],
                ),
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "only-a-declared-stuck-part-is-resolved",
        spec: &["REQ-ORD-28", "REQ-AUZ-4", "REQ-ORD-43"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck resolution is of a part this log declared stuck or left no route",
        fields: &[
            (
                "stuck",
                "a stuck resolution is of a part that stands stuck: a no-route that left it waiting for the customer is the customer's",
            ),
            (
                "unresolved",
                "a stuck part is resolved once: its resolution's move is done",
            ),
        ],
        // Its decision, its move and its effect, each for the part the decision names; the part's latest
        // declaration or no-route is the target, and the part must stand stuck after it, unresolved (`standing`).
        cites: |e, _| match &e.what {
            What::StuckDecide { .. } | What::StuckMove { .. } => by_fields(0),
            What::Effect {
                action: Action::ResolveStuck { .. },
                ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (order, part) = match &e.what {
                What::StuckDecide { request, .. } => {
                    (request.order.as_str(), Some(request.part.as_str()))
                }
                What::StuckMove { request, .. } => (
                    request.order.as_str(),
                    decided_part(request.order.as_str(), &request.carries_out, h),
                ),
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            order, carries_out, ..
                        },
                    ..
                } => (order.as_str(), decided_part(order.as_str(), carries_out, h)),
                _ => return Match::NotTarget,
            };
            let (Some(part), Some(i), Some(at)) =
                (part, verified(t).and_then(input), position(t, h))
            else {
                return Match::NotTarget;
            };
            let declares = |i: &crate::state_machine::RecordedInput| {
                i.subject.order.as_str() == order
                    && i.subject.part.as_ref().is_some_and(|p| p.as_str() == part)
                    && matches!(
                        i.observed,
                        Observed::StuckDeclared { .. } | Observed::NoRoute { .. }
                    )
            };
            if !declares(i)
                || h[at + 1..]
                    .iter()
                    .any(|(_, later)| verified(later).and_then(input).is_some_and(declares))
            {
                return Match::NotTarget;
            }
            // A part whose plan this log doesn't hold stands where its declaration says: stuck if declared so,
            // unplaced after a no-route the published rule can't read without it.
            let (stuck, resolved) = match standing(order, part, h) {
                Some(s) => (
                    s.part.state == crate::state_machine::OrderState::Stuck,
                    s.resolved,
                ),
                // Without a plan, a declaration counts only for a part the order's acceptance names.
                None => (
                    matches!(i.observed, Observed::StuckDeclared { .. })
                        && accepted_part(order, part, h),
                    false,
                ),
            };
            judge(true, &[stuck, !resolved])
        },
    },
    Relation {
        name: "delivery-goes-to-the-parts-ends",
        spec: &["REQ-AUZ-4", "REQ-AUZ-3", "INV-10"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck part's delivery rests on the authorisation in force for the part",
        fields: &[(
            "to",
            "a stuck part's delivery goes to the part's authorised destination, whole, or back to its origin",
        )],
        // Checked where the value is decided and where it is moved, not only once it arrived (`stuck_resolved`).
        cites: |e, _| match &e.what {
            What::StuckDecide { request, .. }
                if matches!(request.resolution, Resolution::Deliver { .. }) =>
            {
                by_fields(0)
            }
            What::Effect {
                action:
                    Action::ResolveStuck {
                        resolution: Resolution::Deliver { .. },
                        ..
                    },
                ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (order, part, resolution) = match &e.what {
                What::StuckDecide { request, .. } => (
                    request.order.as_str(),
                    Some(request.part.as_str()),
                    &request.resolution,
                ),
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            order,
                            carries_out,
                            resolution,
                            ..
                        },
                    ..
                } => (
                    order.as_str(),
                    decided_part(order.as_str(), carries_out, h),
                    resolution,
                ),
                _ => return Match::NotTarget,
            };
            let (
                Some(part),
                Some(What::Authorise {
                    authorisation: a, ..
                }),
            ) = (part, permitted(t).map(|v| &v.what))
            else {
                return Match::NotTarget;
            };
            judge(
                in_force(order, Some(part), h).is_some_and(|current| core::ptr::eq(current, a)),
                &[resolved_to(order, part, resolution, h).is_some()],
            )
        },
    },
    Relation {
        name: "stuck-decide-held-at-is-a-held-node",
        spec: &["REQ-AUZ-4", "REQ-CAT-23"],
        quantifier: Quantifier::Exists,
        refusal: "a decide step's held_at names an inner node a segment starts or ends at on a route this log gave the order",
        fields: &[
            (
                "at",
                "a decide step's held_at is the inner node its stuck part's value rests at",
            ),
            (
                "by",
                "a decide step names held_at only where nothing else this log holds ties its mover to the order",
            ),
        ],
        // Policy records where the deployment's register of holding accounts placed a mover the log ties to nothing
        // of the order (`T-021-16`): the node must be the one the stuck part's value rests at (`resting_node`, as
        // `T-020-40`'s party reads a holding account's holder), not any node of its routes, and the field never a
        // second basis for a mover the log already ties.
        cites: |e, _| match &e.what {
            What::StuckDecide {
                held_at: Some(_), ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let What::StuckDecide {
                request,
                held_at: Some(node),
                ..
            } = &e.what
            else {
                return Match::NotTarget;
            };
            let Some(i) = verified(t)
                .and_then(input)
                .filter(|i| i.subject.order.as_str() == request.order.as_str())
            else {
                return Match::NotTarget;
            };
            let by = match &request.resolution {
                Resolution::Deliver { by, .. } | Resolution::HandOn { by, .. } => by,
            };
            judge(
                // A node a segment starts from counts as one it ends at: the value of a part no segment of has
                // settled rests at its route's first node, which `resting_node` names (`T-020-55`).
                route_segments(&i.observed).iter().any(|s| {
                    [&s.from.node, &s.to.node].into_iter().any(|end| {
                        matches!(end, crate::provider_role::NodeRef::Inner(n) if n == node.as_str())
                    })
                }),
                &[
                    resting_node(request.order.as_str(), request.part.as_str(), h).as_deref()
                        == Some(node.as_str()),
                    !holder_of_the_order(&request.order, by, h),
                ],
            )
        },
    },
    Relation {
        name: "stuck-resolved-follows-a-done-resolution",
        spec: &["REQ-AUZ-4", "REQ-ORD-28"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck part is resolved on a result of this log's resolution of that part",
        fields: &[
            (
                "done",
                "a stuck part is resolved once its resolution's move is done",
            ),
            (
                "to",
                "a stuck part is resolved where its decision sent the value: the order's destination or its origin",
            ),
        ],
        // The target is a result of a `resolve_stuck` effect whose decision names the part. A `stuck_resolved`
        // follows a `deliver` to where it sent the value; a stuck part's `handed_on` follows a `hand_on` to its
        // linked order (a waiting part's is the customer's, and needs none).
        cites: |e, h| match input(e) {
            Some(i) if matches!(i.observed, Observed::StuckResolved { .. }) => by_fields(0),
            Some(i)
                if matches!(i.observed, Observed::HandedOn { .. })
                    && i.subject.part.as_ref().is_some_and(|p| {
                        standing(i.subject.order.as_str(), p.as_str(), h).is_some_and(|s| {
                            s.part.state == crate::state_machine::OrderState::Stuck
                        })
                    }) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some(i) = input(e) else {
                return Match::NotTarget;
            };
            let Some(part) = i.subject.part.as_ref() else {
                return Match::NotTarget;
            };
            let order = i.subject.order.as_str();
            let Some(result) = verified(t) else {
                return Match::NotTarget;
            };
            let What::Result { effect } = &result.what else {
                return Match::NotTarget;
            };
            let resolution = h.iter().find_map(|(r, x)| match &verified(x)?.what {
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            order: o,
                            carries_out,
                            resolution,
                            ..
                        },
                    ..
                } if r == effect
                    && o.as_str() == order
                    && decided_part(order, carries_out, h) == Some(part.as_str()) =>
                {
                    Some(resolution)
                }
                _ => None,
            });
            let Some(resolution) = resolution else {
                return Match::NotTarget;
            };
            let to = match (&i.observed, resolution) {
                (Observed::StuckResolved { to, .. }, _) => {
                    resolved_to(order, part.as_str(), resolution, h) == Some(*to)
                }
                (
                    Observed::HandedOn { linked_order, .. },
                    Resolution::HandOn {
                        linked_order: to, ..
                    },
                ) => to.as_str() == linked_order.as_str(),
                _ => false,
            };
            judge(true, &[result.outcome == (Outcome::Done {}), to])
        },
    },
    Relation {
        name: "stuck-resolved-cites-its-parts-evidence",
        spec: &["REQ-AUZ-4", "REQ-ORD-39"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck resolution cites an evidence entry of this log: a part's evidence with the id it cites",
        fields: &[
            ("order", "a stuck resolution's evidence is of its own order"),
            ("part", "a stuck resolution's evidence is of its own part"),
        ],
        // The evidence a `stuck_resolved` cites is a `part_evidence` of its order and part, appended before it
        // (`T-020-20` writes it; `T-020-30` requires it). A bare id, or a segment's evidence under it, is none.
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::StuckResolved { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let Some(i) = input(e) else {
                return Match::NotTarget;
            };
            let Observed::StuckResolved { evidence, .. } = &i.observed else {
                return Match::NotTarget;
            };
            match verified(t).map(|t| &t.what) {
                Some(What::PartEvidence {
                    evidence: cited,
                    order,
                    part,
                    ..
                }) => judge(
                    cited.as_str() == evidence.as_str(),
                    &[
                        order.as_str() == i.subject.order.as_str(),
                        i.subject.part.as_ref().map(|p| p.as_str()) == Some(part.as_str()),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "input-cites-its-decision-record",
        spec: &["REQ-AUD-4"],
        quantifier: Quantifier::Exists,
        refusal: "a recorded input's decision record is an entry of this log",
        fields: &[(
            "order",
            "a recorded input's decision record is of its order",
        )],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(
                Observed::RouteChosen { .. }
                | Observed::RouteRecalculated { .. }
                | Observed::DestinationChanged { .. }
                | Observed::NoRoute { .. },
            ) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (Some(i), Some(t)) = (input(e), verified(t)) else {
                return Match::NotTarget;
            };
            let cited = match &i.observed {
                Observed::RouteChosen {
                    decision_record, ..
                }
                | Observed::RouteRecalculated {
                    decision_record, ..
                }
                | Observed::DestinationChanged {
                    decision_record, ..
                }
                | Observed::NoRoute { decision_record } => decision_record.as_str(),
                _ => return Match::NotTarget,
            };
            match &t.what {
                What::DecisionRecord {
                    decision_record,
                    order,
                    ..
                } => judge(
                    decision_record.as_str() == cited,
                    &[order.as_str() == input_order(e)],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "hand-on-links-an-unopened-order",
        spec: &["REQ-ORD-43", "REQ-ORD-13"],
        quantifier: Quantifier::Exists,
        refusal: "a hand-on links an order not yet opened nor handed on to: its own route, handed on from it, opens it",
        fields: &[],
        // None to point to: a `handed_on` whose linked order already has a route is refused, so the value handed
        // on never joins an order opened on its own; nor one to an order a hand-on taken back closed; nor one to an
        // order another part or order already handed on to: one hand-on per linked order.
        cites: |e, h| match input(e) {
            Some(
                i @ crate::state_machine::RecordedInput {
                    observed: Observed::HandedOn { linked_order, .. },
                    ..
                },
            ) if opened(linked_order.as_str(), h)
                || taken_back(linked_order.as_str(), h)
                || handed_on_to_by_another(i, linked_order.as_str(), h) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "linked-order-opens-on-its-hand-on",
        spec: &["REQ-ORD-43", "REQ-ORD-13"],
        quantifier: Quantifier::Exists,
        refusal: "an order a hand-on links is opened only by its own route, handed on from the order it links",
        fields: &[],
        // None to point to: a `route_chosen` opening an order an earlier `handed_on` names as its linked order is
        // refused unless it names that order as `handed_on_from`; and one opening an order a hand-on taken back
        // closed is refused for good: the linked order was refused, so it never opens.
        cites: |e, h| match input(e) {
            Some(
                i @ crate::state_machine::RecordedInput {
                    observed: Observed::RouteChosen { handed_on_from, .. },
                    ..
                },
            ) if taken_back(i.subject.order.as_str(), h)
                || (!opened(i.subject.order.as_str(), h)
                    && h.iter().any(|(_, x)| {
                        verified(x).and_then(input).is_some_and(|earlier| {
                            matches!(&earlier.observed, Observed::HandedOn { linked_order, .. }
                            if linked_order.as_str() == i.subject.order.as_str()
                                && handed_on_from.as_ref().map(|f| f.as_str())
                                    != Some(earlier.subject.order.as_str()))
                        })
                    })) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "hand-on-taken-back-rests-on-the-linked-orders-refusal",
        spec: &["REQ-ORD-43", "REQ-ORD-18"],
        quantifier: Quantifier::Exists,
        refusal: "a hand-on is taken back only on the linked order's refusal in this log",
        fields: &[
            (
                "unopened",
                "a hand-on is taken back only while its linked order never opened",
            ),
            (
                "unstarted",
                "a hand-on is taken back only while no reserve has stated that it started the linked order's route: its word ties the value to that order",
            ),
        ],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::HandOnTakenBack { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some(Observed::HandOnTakenBack { linked_order }) = input(e).map(|i| &i.observed)
            else {
                return Match::NotTarget;
            };
            match verified(t).map(|t| &t.what) {
                Some(What::OrderRefusal { order: Some(o), .. }) => judge(
                    o.as_str() == linked_order.as_str(),
                    &[
                        !opened(linked_order.as_str(), h),
                        !reserve_started(linked_order.as_str(), h),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "chosen-route-rests-on-its-orders-acceptance",
        spec: &["REQ-ORD-34"],
        quantifier: Quantifier::Exists,
        refusal: "a chosen route rests on an acceptance of its order in this log",
        fields: &[
            (
                "parts",
                "a chosen route's acceptance names one yes per part, in the plan's order",
            ),
            (
                "origin_reserve",
                "a part's yes is its first segment's provider's: the reserve it withdraws from",
            ),
        ],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::RouteChosen { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let Some(Observed::RouteChosen { parts, .. }) = input(e).map(|i| &i.observed) else {
                return Match::NotTarget;
            };
            match verified(t).map(|t| &t.what) {
                Some(What::Acceptance {
                    order,
                    basis,
                    yeses,
                    ..
                }) => judge(
                    order.as_str() == input_order(e),
                    // A given acceptance names a yes for each part of the plan, in its order, and no other; an
                    // automatic deposit's names none (`REQ-ORD-32`).
                    &[
                        basis.on_a_deposit()
                            || (yeses.len() == parts.len()
                                && yeses
                                    .iter()
                                    .zip(parts)
                                    .all(|(y, p)| y.part.as_str() == p.part_id.as_str())),
                        yeses.iter().zip(parts).all(|(y, p)| {
                            p.segments
                                .first()
                                .is_some_and(|s| s.provider.as_str() == y.origin_reserve.as_str())
                        }),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "changed-destination-rests-on-its-acceptance",
        spec: &["REQ-ORD-43", "REQ-ORD-34"],
        quantifier: Quantifier::Exists,
        refusal: "a changed destination's acceptance is an entry of this log",
        fields: &[(
            "order",
            "a changed destination's acceptance is of its order",
        )],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::DestinationChanged { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let Some(Observed::DestinationChanged { acceptance, .. }) =
                input(e).map(|i| &i.observed)
            else {
                return Match::NotTarget;
            };
            match verified(t).map(|t| &t.what) {
                Some(What::Acceptance {
                    acceptance: a,
                    order,
                    ..
                }) => judge(
                    a.as_str() == acceptance.as_str(),
                    &[order.as_str() == input_order(e)],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "hand-on-input-rests-on-the-linked-orders-acceptance",
        spec: &["REQ-ORD-43", "REQ-ORD-13"],
        quantifier: Quantifier::Exists,
        refusal: "a hand-on's acceptance is an entry of this log",
        fields: &[
            ("order", "a hand-on's acceptance is of the linked order"),
            (
                "requester",
                "a linked order keeps the requester of the order handed on",
            ),
            (
                "given",
                "a hand-on of a part that isn't stuck rests on an acceptance the customer gave",
            ),
        ],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::HandedOn { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some(Observed::HandedOn {
                linked_order,
                acceptance,
            }) = input(e).map(|i| &i.observed)
            else {
                return Match::NotTarget;
            };
            // A stuck part is handed on on the operator's resolution; any other is the customer's own choice, given.
            let stuck = input(e)
                .and_then(|i| i.subject.part.as_ref())
                .and_then(|p| standing(input_order(e), p.as_str(), h))
                .is_some_and(|s| s.part.state == crate::state_machine::OrderState::Stuck);
            match verified(t) {
                Some(
                    v @ VerifiedEntry {
                        what:
                            What::Acceptance {
                                acceptance: a,
                                order,
                                parties,
                                basis,
                                ..
                            },
                        ..
                    },
                ) => judge(
                    a.as_str() == acceptance.as_str(),
                    &[
                        order.as_str() == linked_order.as_str(),
                        requester_of(input_order(e), h) == Some(&parties.requester),
                        stuck
                            || (*basis == AcceptanceBasis::Given
                                && v.who.role == Role::Customer
                                && v.who.party == parties.requester),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "handed-on-route-points-back",
        spec: &["REQ-ORD-43"],
        quantifier: Quantifier::Exists,
        refusal: "a route handed on follows the hand-on of the order it came from in this log",
        fields: &[(
            "linked_order",
            "the order a route was handed on from names it as its linked order",
        )],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::RouteChosen {
                handed_on_from: Some(_),
                ..
            }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let Some(Observed::RouteChosen {
                handed_on_from: Some(from),
                ..
            }) = input(e).map(|i| &i.observed)
            else {
                return Match::NotTarget;
            };
            match verified(t).and_then(input) {
                Some(earlier) => match &earlier.observed {
                    Observed::HandedOn { linked_order, .. } => judge(
                        earlier.subject.order.as_str() == from.as_str(),
                        &[linked_order.as_str() == input_order(e)],
                    ),
                    _ => Match::NotTarget,
                },
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "settlement-rests-on-its-evidence",
        spec: &["REQ-ORD-33", "REQ-ORD-39"],
        quantifier: Quantifier::Exists,
        refusal: "a settled segment's evidence is an entry of this log",
        fields: &[
            ("order", "a settled segment's evidence is of its order"),
            ("segment", "a settled segment's evidence is of its segment"),
        ],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::SegmentSettled { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| evidence_answers(e, t),
    },
    Relation {
        name: "reversal-rests-on-its-evidence",
        spec: &["REQ-ORD-3"],
        quantifier: Quantifier::Exists,
        refusal: "a completed reversal's evidence is an entry of this log",
        fields: &[
            ("order", "a completed reversal's evidence is of its order"),
            (
                "segment",
                "a completed reversal's evidence is of its segment",
            ),
            (
                "whose",
                "a completed reversal's evidence is another party's than the failed provider's, or the reserve's at the segment's from-node labelled its word",
            ),
            (
                "maker",
                "a completed reversal's evidence is the word of the maker of a verified statement it rests on",
            ),
            (
                "reserve",
                "a completed reversal's evidence is the word of the reserve at the segment's from-node",
            ),
            (
                "publisher",
                "a publisher's word inside its private node is labelled with the publisher its statement states for, graded a statement",
            ),
            (
                "private",
                "a publisher's word is labelled only where the log binds the segment's from-node as that publisher's private node",
            ),
        ],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::ReversalCompleted { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| reversal_answers(e, t, h),
    },
    Relation {
        name: "reversal-is-asked-of-its-failed-provider",
        spec: &["REQ-ORD-3", "REQ-ORD-11"],
        quantifier: Quantifier::Exists,
        refusal: "a reversal is asked of the provider that failed a segment owing it",
        fields: &[],
        // None to point to: an `ask_reversal` effect is refused unless its segment owes its reversal and its
        // provider is the one the segment's move went to.
        cites: |e, h| match effect_action(e) {
            Some((
                Action::AskReversal {
                    order,
                    segment,
                    provider,
                    ..
                },
                _,
            )) if !(segment_provider(order, segment, h) == Some(provider)
                && part_of_segment(order.as_str(), segment.as_str(), h)
                    .and_then(|part| standing(order.as_str(), part, h))
                    .is_some_and(|s| s.reversal_owed(segment.as_str()))) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "status-is-asked-of-the-segments-provider",
        spec: &["REQ-ORD-1", "INV-4"],
        quantifier: Quantifier::Exists,
        refusal: "a late status is asked of the provider a segment's move went to",
        fields: &[],
        // None to point to: an `ask_status` effect is refused unless its provider is the one the segment's move
        // went to. Its answer is kept as that provider's statement and moves nothing.
        cites: |e, h| match effect_action(e) {
            Some((
                Action::AskStatus {
                    order,
                    segment,
                    provider,
                    ..
                },
                _,
            )) if segment_provider(order, segment, h) != Some(provider) => by_fields(0),
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "repeat-is-of-an-unsettled-segment-at-its-provider",
        spec: &["REQ-ORD-1", "INV-8"],
        quantifier: Quantifier::Exists,
        refusal: "a segment's operation is carried out again, or its recorded answer read back, only at the provider its move went to, under the transaction its question named, and only while that move, or the ask of its reversal, has no final outcome",
        fields: &[],
        // None to point to: a `repeat_operation` effect is refused unless its provider is the one the segment's move
        // went to, its transaction one Core's question of that segment (`operation`, stated about it) named, and that move has no final result nor a permitted confirmation of its outcome (`T-020-63`). That the
        // provider declares a safe repeat and no status query is its accepted advertisement's, which the log holds by
        // commitment alone: the platform refuses the repeat of a provider that doesn't declare it (`REQ-CAT-10`).
        // A read of the platform's recorded answer to the segment's operation is held to the same: it is of the same
        // move, the same provider and the same transaction, while the move has no final outcome (`T-020-61`, item 10).
        // A failed segment's reversal is resolved the same way (the review of #355's round 2, H1): its ask's own
        // transaction, stated about the segment, repeated or read back while that ask has no final outcome, never asked
        // again under a fresh one (`reversal-is-asked-again-only-after-a-refusal`).
        cites: |e, h| match effect_action(e) {
            Some((
                Action::RepeatOperation {
                    order,
                    segment,
                    provider,
                    transaction,
                }
                | Action::ReadRecordedAnswer {
                    order,
                    segment,
                    provider,
                    transaction,
                },
                _,
            )) if !(segment_provider(order, segment, h) == Some(provider)
                && is_segments_transaction(order, segment, transaction, h)
                && (move_without_outcome(order, segment, h)
                    || reversal_ask_without_outcome(order, segment, h))) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "reversal-is-asked-again-only-after-a-refusal",
        spec: &["REQ-ORD-3", "INV-8"],
        quantifier: Quantifier::NoneOther,
        refusal: "a reversal is asked of its failed provider again only where every earlier ask of it failed, moving nothing",
        fields: &[],
        // Each ask of a reversal goes under a transaction of its own, so a provider can't tell a second ask from a new
        // reversal of the same move: one whose outcome is unknown (no result, or `unanswered`), or one the provider said
        // it carried out (`done`), is resolved by its own transaction, its status asked, its operation repeated or its
        // recorded answer read, never asked again (`T-020-61`, the review of #355's round 2, H1). Only an ask that failed,
        // which moved nothing, may be followed by another. The same effect retried is no other.
        cites: |e, _| match effect_action(e) {
            Some((Action::AskReversal { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (effect_action(e), verified(t).and_then(effect_action)) {
            (
                Some((Action::AskReversal { order, segment, .. }, _)),
                Some((
                    Action::AskReversal {
                        order: o,
                        segment: s,
                        ..
                    },
                    _,
                )),
            ) => judge(o == order && s == segment && !failed(t, h), &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "status-is-asked-under-a-fresh-transaction",
        spec: &["REQ-ORD-1", "REQ-ORD-38"],
        quantifier: Quantifier::NoneOther,
        refusal: "a late status is asked under a fresh transaction: no entry before it names that transaction",
        fields: &[],
        // The transaction an `ask_status` effect names is the one Core asks under (`T-020-36`), so a late status is
        // traced from the log by it: never the segment's own, nor one any entry before it names, a stated entry's
        // `about` or a verified entry's transaction ([`transactions_named`]), but for its own permitting decision, the
        // one at its permit's receipt deciding the same action. The same effect retried is no other.
        cites: |e, _| match effect_action(e) {
            Some((Action::AskStatus { .. }, _)) => {
                by_fields_in(0, e.index.naming_transaction.clone())
            }
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some((action @ Action::AskStatus { transaction, .. }, permit)) = effect_action(e)
            else {
                return Match::NotTarget;
            };
            // Its own permitting decision: the entry at the permit's receipt, deciding this same action. A decision
            // that copies its ids, at another receipt or for another action, is another entry naming the transaction
            // (the re-review of `2b0f32b1`).
            let own_decision = entry_at(permit.receipt(), h);
            let named = match t {
                Entry::Stated(s) => s
                    .about
                    .as_ref()
                    .and_then(|a| a.transaction.as_ref())
                    .is_some_and(|x| x == transaction),
                Entry::Verified(v) => {
                    let own = own_decision.is_some_and(|d| core::ptr::eq(d, t))
                        && matches!(&v.what, What::Decide { request, decision }
                            if decision == permit.decision()
                                && &request.request == permit.request()
                                && &request.action == action);
                    !own && transactions_named(v).contains(&transaction.as_str())
                }
            };
            judge(named, &[])
        },
    },
    Relation {
        name: "reversal-carrier-is-of-a-reversal-owed",
        spec: &["REQ-ORD-11", "REQ-ORD-3"],
        quantifier: Quantifier::Exists,
        refusal: "a reversal's carrier is recorded only for a segment owing its reversal",
        fields: &[],
        // None to point to: the segment failed, the state machine took it, and its reversal isn't complete.
        cites: |e, h| match &e.what {
            What::ReversalCarrier { order, segment, .. }
                if !part_of_segment(order.as_str(), segment.as_str(), h)
                    .and_then(|part| standing(order.as_str(), part, h))
                    .is_some_and(|s| s.reversal_owed(segment.as_str())) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "reversal-carrier-stands-once-the-party-at-fault-carries-it",
        spec: &["REQ-ORD-11"],
        quantifier: Quantifier::NoneOther,
        refusal: "once the party at fault carries a reversal, no other carrier is recorded for it",
        fields: &[],
        // The provider carries a reversal until a showing of another's fault is accepted, so the provider followed by
        // the customer or the operator is the rule; once either stands, nothing replaces it. The same entry again is
        // a retry.
        cites: |e, _| match &e.what {
            What::ReversalCarrier { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::ReversalCarrier { order, segment, .. },
                Some(
                    other @ What::ReversalCarrier {
                        order: o,
                        segment: s,
                        carrier,
                        ..
                    },
                ),
            ) => judge(
                o == order && s == segment && *carrier != Carrier::Provider && other != &e.what,
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "reversal-carrier-rests-on-its-showing",
        spec: &["REQ-ORD-11", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a reversal carried by the party at fault rests on its provider's showing in this log",
        fields: &[
            (
                "verified",
                "a provider's showing of fault is a verified statement",
            ),
            (
                "result",
                "a provider's showing of fault is its result, not a question or another shape",
            ),
            (
                "maker",
                "a provider's showing of fault is the failed segment's provider's own statement",
            ),
            (
                "about",
                "a provider's showing of fault is about its order and segment",
            ),
        ],
        // The showing is the provider's result for the failed segment, whose failure the state machine took (the
        // segment owes its reversal: `reversal-carrier-is-of-a-reversal-owed`). That its `fault` names the carrier
        // can't be read here: the log holds a salted commitment to the result's bytes, not the bytes, so matching the
        // fault behind it belongs to whoever holds the kept bytes (Core on taking the showing, a checker on
        // `Evidence::fetch`).
        cites: |e, _| match &e.what {
            What::ReversalCarrier {
                showing: Some(showing),
                ..
            } => alloc::vec![by_receipt(showing, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, stated(t)) {
            (What::ReversalCarrier { order, segment, .. }, Some(s)) => judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE,
                    segment_provider(order, segment, h) == Some(maker_provider(s)),
                    s.about.as_ref().is_some_and(|a| {
                        a.order.as_ref() == Some(order) && a.segment.as_ref() == Some(segment)
                    }),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "reversal-carrier-rests-on-its-acceptance",
        spec: &["REQ-ORD-11", "REQ-ORD-32", "REQ-AUZ-1"],
        quantifier: Quantifier::Exists,
        refusal: "a reversal carried by the party at fault rests on that party's act of acceptance in this log",
        fields: &[
            (
                "party",
                "an acceptance of fault is the party at fault's own: the requester's party in the customer's role, or the deployment operator's",
            ),
            (
                "action",
                "a customer's acceptance of fault is policy's decision of its accept_fault, not another action",
            ),
            (
                "yes",
                "a customer's acceptance of fault is permitted, about the order and segment",
            ),
            (
                "session",
                "a customer's acceptance of fault is decided in its session, still open",
            ),
            (
                "showing",
                "an acceptance of fault names the showing it accepts, by its transaction and commitment, and comes after it",
            ),
            (
                "decided",
                "an operator's accept_fault command rests on policy's permitted decision of that login's accept_fault, decided before it",
            ),
        ],
        // The act, not a writer's label. The customer's is a decision of policy's on the policy handle, as an order's
        // authorisation is: a `decide` of `accept_fault` (`Action::AcceptFault`), permitted, asked by the order's
        // requester in its open session, about the order and segment, naming the showing by the transaction its
        // result is about and the commitment its stated entry names, decided no earlier than the showing was
        // received and appended after it. No customer signs a statement Core can attribute: the log knows no
        // customer's key (`StatementKeys`), so the decision, which the log holds whole, is what it reads. The
        // operator's is its `accept_fault` command, by the deployment operator's party, appended after the showing,
        // and resting in turn on policy's permitted decision of that same login's `accept_fault`, naming the showing and
        // no session, decided before the command (`T-020-68`, the third security pass's L8): no login of the operator's
        // accepts a fault for it undecided.
        cites: |e, h| match &e.what {
            What::ReversalCarrier {
                accepted_with: Some(act),
                carrier,
                ..
            } => {
                let mut cites = alloc::vec![by_receipt(act, 0)];
                if (*carrier == Carrier::Customer && fault_session(act, h).is_some())
                    || *carrier == Carrier::Operator
                {
                    cites.extend(by_fields(1));
                }
                cites
            }
            _ => none(),
        },
        answers: |e, c, t, h| {
            let What::ReversalCarrier {
                order,
                segment,
                carrier,
                showing,
                accepted_by: Some(by),
                accepted_with: Some(act),
            } = &e.what
            else {
                return Match::NotTarget;
            };
            let requester = requester_of(order.as_str(), h);
            // The showing, and where the log holds it.
            let shown = showing
                .as_ref()
                .and_then(|r| h.iter().position(|(x, _)| x == r).map(|at| (at, &h[at].1)));
            let after_showing = |entry: &Entry| match (shown, position(entry, h)) {
                (Some((at, _)), Some(here)) => here > at,
                _ => false,
            };
            match (c.index, carrier, t) {
                (0, Carrier::Customer, Entry::Verified(v)) => {
                    let What::Decide { request, .. } = &v.what else {
                        return Match::NotTarget;
                    };
                    let accepted = match &request.action {
                        Action::AcceptFault {
                            order: o,
                            segment: s,
                            showing: named,
                            ..
                        } => Some((o, s, named)),
                        _ => None,
                    };
                    // A customer's acceptance is decided in its session: one naming none is no customer's (`T-020-68`,
                    // the review of #359), and the session it names is held open at index 1.
                    let in_a_session = matches!(
                        request.action,
                        Action::AcceptFault {
                            session: Some(_),
                            ..
                        }
                    );
                    judge(
                        true,
                        &[
                            by.role == Role::Customer
                                && requester == Some(&by.party)
                                && &request.caller == by,
                            accepted.is_some(),
                            v.outcome == (Outcome::Permitted {})
                                && accepted.is_some_and(|(o, s, _)| o == order && s == segment),
                            accepted.is_none() || in_a_session,
                            after_showing(t)
                                && shown.and_then(|(_, x)| stated(x)).is_some_and(|showing| {
                                    v.when.at.unix_nanos() >= showing.received_at.unix_nanos()
                                        && accepted.is_some_and(|(_, _, named)| {
                                            named.commitment == showing.commitment
                                                && showing
                                                    .about
                                                    .as_ref()
                                                    .and_then(|a| a.transaction.as_ref())
                                                    == Some(&named.transaction)
                                        })
                                }),
                        ],
                    )
                }
                (0, Carrier::Operator, Entry::Verified(v)) => match &v.what {
                    What::Command {
                        command: OperatorCommand::AcceptFault,
                        order: o,
                        subject,
                    } => judge(
                        o.as_ref() == Some(order) && subject.as_ref() == Some(segment),
                        &[
                            v.who.role == Role::Operator
                                && v.who.party == e.operator.party
                                && &v.who == by,
                            true,
                            true,
                            true,
                            after_showing(t),
                        ],
                    ),
                    _ => Match::NotTarget,
                },
                (1, Carrier::Operator, Entry::Verified(v)) => {
                    let What::Decide { request, .. } = &v.what else {
                        return Match::NotTarget;
                    };
                    let Action::AcceptFault {
                        order: o,
                        segment: s,
                        showing: named,
                        session,
                    } = &request.action
                    else {
                        return Match::NotTarget;
                    };
                    let commanded = h.iter().position(|(r, _)| r == act);
                    judge(
                        o == order && s == segment,
                        &[
                            &request.caller == by && by.role == Role::Operator,
                            true,
                            v.outcome == (Outcome::Permitted {}),
                            session.is_none(),
                            after_showing(t)
                                && shown.and_then(|(_, x)| stated(x)).is_some_and(|showing| {
                                    v.when.at.unix_nanos() >= showing.received_at.unix_nanos()
                                        && named.commitment == showing.commitment
                                        && showing
                                            .about
                                            .as_ref()
                                            .and_then(|a| a.transaction.as_ref())
                                            == Some(&named.transaction)
                                }),
                            matches!((position(t, h), commanded), (Some(here), Some(at)) if here < at),
                        ],
                    )
                }
                (1, Carrier::Customer, _) => {
                    let Some((session, decided_at)) = fault_session(act, h) else {
                        return Match::NotTarget;
                    };
                    match permitted(t).map(|v| &v.what) {
                        Some(What::OpenSession {
                            request,
                            opened: Some(opened),
                        }) => judge(
                            &opened.session == session,
                            &[
                                requester == Some(&request.holder),
                                true,
                                true,
                                opened.expires_at.unix_nanos() >= decided_at.unix_nanos(),
                                true,
                            ],
                        ),
                        _ => Match::NotTarget,
                    }
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "end-requested-rests-on-a-permitted-end",
        spec: &["REQ-ORD-12", "REQ-AUZ-1", "REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "an order ended on request rests on policy's decision of its end_order in this log",
        fields: &[
            (
                "yes",
                "an order ended on request rests on a permitted end_order, not a refused one",
            ),
            (
                "once",
                "an end_order decision is the request of one end, and no other input names it",
            ),
            (
                "latest",
                "an order ends in the same decided step as its permit: nothing of the order decided, carried out or observed between",
            ),
        ],
        // An `end_requested` input is Core's record of the end policy permitted (`Action::EndOrder`), which policy
        // appends on its own handle before Core records the end (`T-020-68`, the third security pass's L10). It is bound
        // to its own decision: the input's record id is the decision's request id, and no earlier input names it, so a
        // permit an end that didn't go ahead left behind is never another end's (the review of #359). And it is bound
        // to it by position (R-STALE-END, `T-020-69`): the permit is the latest decision, effect or input of the order
        // in the log (`order_of`), so a permit left from before the order moved on, which a deployment's own id source
        // could hand back, admits nothing. Both are read from the log's index, not by walking the history.
        cites: |e, _| match ended_on_request(e) {
            Some(_) => by_fields(0),
            None => none(),
        },
        answers: |e, _, t, h| {
            let (Some(order), Some(record)) =
                (ended_on_request(e), input(e).map(|i| i.record_id.as_str()))
            else {
                return Match::NotTarget;
            };
            let Some(v) = verified(t) else {
                return Match::NotTarget;
            };
            match &v.what {
                What::Decide { request, .. } => match &request.action {
                    Action::EndOrder { order: o } => judge(
                        o.as_str() == order && request.request.as_str() == record,
                        &[
                            v.outcome == (Outcome::Permitted {}),
                            !e.index.record_named,
                            e.index
                                .latest_of_order
                                .and_then(|at| h.get(at))
                                .is_some_and(|(_, latest)| core::ptr::eq(latest, t)),
                        ],
                    ),
                    _ => Match::NotTarget,
                },
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "dispute-rests-on-a-permitted-dispute",
        spec: &["REQ-ORD-11", "REQ-AUZ-1", "REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "a part declared stuck in a dispute rests on policy's decision of a dispute_fault about its order in this log",
        fields: &[
            (
                "part",
                "a dispute's decision names a segment of the part declared stuck",
            ),
            (
                "yes",
                "a part declared stuck in a dispute rests on a permitted dispute_fault, not a refused one",
            ),
            (
                "once",
                "a dispute_fault decision is the request of one declaration, and no other input names it",
            ),
        ],
        // A `stuck_declared` input of `dispute` is Core's record of the dispute policy permitted
        // (`Action::DisputeFault`), about a segment of the part it declares stuck, which policy appends on its own handle
        // before Core declares it (`T-020-68`, the third security pass's L10). It is bound to its own decision as an end
        // is: the input's record id is the decision's request id, named by no earlier input (the review of #359), which
        // the log's index answers. It isn't held to position, as an end is: see `F-020`'s notes, `T-020-69`.
        cites: |e, _| match disputed_part(e) {
            Some(_) => by_fields(0),
            None => none(),
        },
        answers: |e, _, t, h| {
            let (Some((order, part)), Some(record)) =
                (disputed_part(e), input(e).map(|i| i.record_id.as_str()))
            else {
                return Match::NotTarget;
            };
            let Some(v) = verified(t) else {
                return Match::NotTarget;
            };
            match &v.what {
                What::Decide { request, .. } => match &request.action {
                    Action::DisputeFault { order: o, segment } => judge(
                        o.as_str() == order && request.request.as_str() == record,
                        &[
                            part_of_segment(order, segment.as_str(), h) == Some(part),
                            v.outcome == (Outcome::Permitted {}),
                            !e.index.record_named,
                        ],
                    ),
                    _ => Match::NotTarget,
                },
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "decision-record-chains-to-its-orders-previous",
        spec: &["REQ-AUD-4"],
        quantifier: Quantifier::Exists,
        refusal: "a decision record's previous is a decision record of this log",
        fields: &[("order", "a decision record's previous is of its order")],
        cites: |e, _| match &e.what {
            What::DecisionRecord {
                previous: Some(previous),
                ..
            } => alloc::vec![by_receipt(previous, 0)],
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::DecisionRecord { order, .. }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::DecisionRecord { order: earlier, .. } => judge(true, &[earlier == order]),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "posted-route-cites-its-decision-record",
        spec: &["REQ-AUD-4"],
        quantifier: Quantifier::Exists,
        refusal: "a posted route's decision record is an entry of this log",
        fields: &[("order", "a posted route's decision record is of its order")],
        cites: |e, _| match &e.what {
            What::Decide { request, .. } if matches!(request.action, Action::PostRoute { .. }) => {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                What::Decide {
                    request:
                        DecisionRequest {
                            action:
                                Action::PostRoute {
                                    order,
                                    decision_record,
                                    ..
                                },
                            ..
                        },
                    ..
                },
                Some(t),
            ) = (&e.what, verified(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::DecisionRecord {
                    record, order: o, ..
                } => judge(record == decision_record, &[o == order]),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "sent-report-is-its-partys-statement",
        spec: &["REQ-ORD-9", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a sent report is a stated entry of this log",
        fields: &[
            ("verified", "a sent report is a verified statement"),
            (
                "result",
                "a sent report is its party's result, not another shape",
            ),
            ("maker", "a sent report is its sending party's statement"),
            (
                "about",
                "a sent report is about its pair's order and its own segment",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReportPair { pair } => alloc::vec![by_receipt(&pair.sent.statement, 0)],
            _ => none(),
        },
        // Each report is read against its own segment (`T-020-38`): the sent one's is the pair's
        // (`ReportPair::check`).
        answers: |e, _, t, h| match &e.what {
            What::ReportPair { pair } => report_statement(t, &pair.order, &pair.sent, h),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "received-report-is-its-partys-statement",
        spec: &["REQ-ORD-9", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a received report is a stated entry of this log",
        fields: &[
            ("verified", "a received report is a verified statement"),
            (
                "result",
                "a received report is its party's result, not another shape",
            ),
            (
                "maker",
                "a received report is its receiving party's statement",
            ),
            (
                "about",
                "a received report is about its pair's order and its own segment",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReportPair { pair } => alloc::vec![by_receipt(&pair.received.statement, 0)],
            _ => none(),
        },
        // The next provider's report of receiving is its own result, about the next segment (`T-020-38`), which
        // `received-report-is-about-the-next-segment` holds to the route.
        answers: |e, _, t, h| match &e.what {
            What::ReportPair { pair } => report_statement(t, &pair.order, &pair.received, h),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "received-report-is-about-the-next-segment",
        spec: &["REQ-ORD-9"],
        quantifier: Quantifier::Exists,
        refusal: "a received report is about a segment of a route of its pair's order this log recorded",
        fields: &[(
            "next",
            "a received report is about the segment its route runs next after the sent report's",
        )],
        // The route is the plan a decision record backs: a `route_chosen` part, a `route_recalculated` or a
        // `destination_changed` (`input-cites-its-decision-record`). The received segment is the one that plan lists
        // right after the sent segment, so a route's last segment has no pair, and a pair spans one plan: a
        // recalculated route's first segment follows no segment of its own plan (a default that fails closed).
        cites: |e, _| match &e.what {
            What::ReportPair { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::ReportPair { pair }, Some(i)) = (&e.what, verified(t).and_then(input))
            else {
                return Match::NotTarget;
            };
            if i.subject.order.as_str() != pair.order.as_str() {
                return Match::NotTarget;
            }
            // Where the plan lists the received segment, whether the segment it lists right before it is the sent one.
            let next = |plan: &[crate::state_machine::SegmentPlan]| {
                let at = plan
                    .iter()
                    .position(|s| s.segment_id.as_str() == pair.received.segment.as_str())?;
                Some(at.checked_sub(1).is_some_and(|before| {
                    plan[before].segment_id.as_str() == pair.sent.segment.as_str()
                }))
            };
            let listed = match &i.observed {
                Observed::RouteChosen { parts, .. } => parts.iter().find_map(|p| next(&p.segments)),
                Observed::RouteRecalculated { segments, .. }
                | Observed::DestinationChanged { segments, .. } => next(segments),
                _ => return Match::NotTarget,
            };
            judge(listed.is_some(), &[listed == Some(true)])
        },
    },
    Relation {
        name: "report-pair-is-by-its-segments-providers",
        spec: &["REQ-ORD-9", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a report is about a segment this log moved value on, for its pair's order",
        fields: &[(
            "provider",
            "a report's party is the provider this log moved its segment's value with",
        )],
        // Each report is its own segment's provider's: the sent one the provider that moved the pair's segment, the
        // received one the provider that moved the next. Read from the `move_value` effect, so a segment never run,
        // a superseded plan's included, has no report.
        cites: |e, _| match &e.what {
            What::ReportPair { .. } => alloc::vec![
                Cite {
                    receipt: None,
                    index: 0,
                    within: None,
                },
                Cite {
                    receipt: None,
                    index: 1,
                    within: None,
                },
            ],
            _ => none(),
        },
        answers: |e, cite, t, _| {
            let What::ReportPair { pair } = &e.what else {
                return Match::NotTarget;
            };
            let report = if cite.index == 0 {
                &pair.sent
            } else {
                &pair.received
            };
            match verified(t).and_then(effect_action) {
                Some((
                    Action::MoveValue {
                        order,
                        segment,
                        provider,
                        ..
                    },
                    _,
                )) if order == &pair.order && segment == &report.segment => {
                    judge(true, &[provider == &report.party])
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "arrival-rests-on-the-reserves-report",
        spec: &["REQ-ORD-23"],
        quantifier: Quantifier::Exists,
        refusal: "an arrival's report is a stated entry of this log",
        fields: &[
            ("verified", "an arrival's report is a verified statement"),
            ("maker", "an arrival's report is its reserve's statement"),
            (
                "about",
                "an arrival's report is about the order it arrived for",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Arrival { report, .. } => alloc::vec![by_receipt(report, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| match &e.what {
            What::Arrival { reserve, order, .. } => {
                statement_by(t, reserve, order.as_ref(), None, h)
            }
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "arrival-names-its-notice",
        spec: &["REQ-ORD-23", "REQ-ORD-14"],
        quantifier: Quantifier::Exists,
        refusal: "an arrival's notice is a stated entry of this log",
        fields: &[
            ("verified", "an arrival's notice is a verified statement"),
            ("maker", "an arrival's notice is its reserve's statement"),
            (
                "transaction",
                "an arrival's notice names the deposit's signed transaction",
            ),
            (
                "notice",
                "an arrival's notice is its reserve's arrival notice, not a hold, an answer or another statement",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Arrival {
                notice: Some(_), ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, stated(t)) {
            (
                What::Arrival {
                    notice: Some(notice),
                    reserve,
                    ..
                },
                Some(s),
            ) => judge(
                &s.commitment == notice,
                &[
                    // An unverified statement is attributed to no one, so the transaction it claims keys nothing.
                    matches!(s.attribution, Attribution::Verified { .. }),
                    maker_provider(s) == reserve,
                    s.about.as_ref().is_some_and(|a| a.transaction.is_some()),
                    // Only provider-role's arrival notice states a deposit: a hold, an arrival answer or a result is
                    // the reserve's and about a transaction too, and would otherwise key a deposit it never stated.
                    // An answer's notices are kept and appended each as its own stated entry, about its credit's
                    // transaction, so a deposit is keyed on a notice, never on the answer that carried it.
                    s.what.statement.as_str() == crate::provider_role::ARRIVAL_NOTICE_SHAPE,
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "one-order-per-deposit",
        spec: &["REQ-ORD-23", "REQ-ORD-14", "INV-8"],
        quantifier: Quantifier::NoneOther,
        refusal: "one deposit opens one order: no other arrival of its deposit names an order",
        fields: &[],
        // Keyed by the deposit's signed transaction, the one its notice names (`deposit_of`), not the notice's salted
        // commitment, which the same bytes kept twice would change: a second order on it, or a second filing with
        // other figures, is refused; the same arrival sent again is a retry.
        cites: |e, _| match &e.what {
            What::Arrival {
                order: Some(_),
                notice: Some(_),
                ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                arrival @ What::Arrival { .. },
                Some(other @ What::Arrival { order: Some(_), .. }),
            ) => judge(
                deposit_of(arrival, h).is_some_and(|d| deposit_of(other, h) == Some(d))
                    && other != &e.what
                    // A deposit whose order's wait ended unaccepted is free for another order (`T-020-45`, `GUA-1`).
                    && !matches!(other, What::Arrival { order: Some(o), .. } if wait_ended(o, h)),
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "arrival-names-its-earlier-arrival",
        spec: &["REQ-ORD-23", "REQ-ORD-14"],
        quantifier: Quantifier::Exists,
        refusal: "an arrival's earlier arrival is an arrival of this log",
        fields: &[
            (
                "reserve",
                "an arrival's earlier arrival is at the same reserve",
            ),
            (
                "deposit",
                "an arrival's earlier arrival is of the same deposit, by the signed transaction its notice names",
            ),
        ],
        // One deposit, filed more than once: each later arrival names the earlier one it holds against an order, so
        // a checker reads one deposit, not several.
        cites: |e, _| match &e.what {
            What::Arrival {
                earlier: Some(earlier),
                ..
            } => alloc::vec![by_receipt(earlier, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                arrival @ What::Arrival { reserve, .. },
                Some(earlier @ What::Arrival { reserve: r, .. }),
            ) => judge(
                true,
                &[
                    r == reserve,
                    deposit_of(arrival, h).is_some_and(|d| deposit_of(earlier, h) == Some(d)),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "refiling-files-an-arrival-anew",
        spec: &["REQ-ORD-23"],
        quantifier: Quantifier::Exists,
        refusal: "a refiling names an arrival of this log",
        fields: &[
            (
                "order",
                "a refiling files the arrival against the order it arrived for",
            ),
            (
                "filer",
                "an arrival is filed anew by the deployment's operator or by the reserve it arrived at",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Refiling { arrival, .. } => alloc::vec![by_receipt(arrival, 0)],
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::Refiling { order, .. }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Arrival {
                    reserve, order: o, ..
                } => judge(
                    true,
                    &[
                        o.as_ref() == Some(order),
                        // The deployment's operator, by the party the log knows it as, not any actor stating the
                        // operator's role; or the arrival's own reserve acting for itself.
                        (e.who.role == Role::Operator && e.who.party == e.operator.party)
                            || (e.who.role == Role::Provider && &e.who.party == reserve),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "refiling-rests-on-policys-permit",
        spec: &["REQ-ORD-23", "REQ-AUZ-1"],
        quantifier: Quantifier::Exists,
        refusal: "a refiling rests on policy's permitted decision of the refiling in this log",
        fields: &[
            (
                "action",
                "a refiling's decision is a decide of refile_arrival naming its arrival, order and filer, not another action",
            ),
            ("yes", "a refiling's decision is permitted"),
            (
                "filer",
                "a refiling's decision was asked by the actor that files it",
            ),
        ],
        // The decision, not a writer's label (`T-020-52`): policy's `decide` of `refile_arrival`, which the log holds
        // whole, permitted, asked by the filer, naming the arrival, the order and the filer the refiling names. That
        // the filer is the deployment's operator or the arrival's reserve is policy's to decide and
        // `refiling-files-an-arrival-anew` holds as well.
        cites: |e, _| match &e.what {
            What::Refiling { decision, .. } => alloc::vec![by_receipt(decision, 0)],
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t)) {
            (What::Refiling { arrival, order, .. }, Some(v)) => match &v.what {
                What::Decide { request, .. } => judge(
                    true,
                    &[
                        matches!(&request.action, Action::RefileArrival { arrival: a, order: o, filer }
                            if a == arrival && o == order && filer == &e.who),
                        v.outcome == (Outcome::Permitted {}),
                        request.caller == e.who,
                    ],
                ),
                _ => Match::NotTarget,
            },
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "evidence-rests-on-statements",
        spec: &["REQ-ORD-39", "REQ-ORD-38", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "graded evidence rests on stated entries of this log",
        fields: &[
            (
                "verified",
                "evidence graded as signed, or as its provider's word, rests on verified statements",
            ),
            (
                "provider",
                "evidence graded as its provider's word rests on its segment's provider's statement",
            ),
            (
                "bound",
                "an unverified statement under evidence names a transaction of its order and segment",
            ),
            (
                "about",
                "graded evidence rests on statements about its order and segment",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Evidence { rests_on, .. } => rests_on
                .iter()
                .enumerate()
                .map(|(i, r)| by_receipt(r, i))
                .collect(),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, stated(t)) {
            (
                What::Evidence {
                    order,
                    segment,
                    grade,
                    ..
                },
                Some(s),
            ) => {
                // Grades 2 and 3 claim a signature, and a bare statement (4) is its provider's word, which an
                // unverified statement is no one's (`REQ-AUD-2`, `REQ-ORD-38`): each rests on a statement the log
                // verified, a bare statement on the segment's provider's. A public record (1) rests on the network,
                // so its statement may be unverified, but like any it is bound to the order and segment through a
                // transaction it names.
                let verified = matches!(s.attribution, Attribution::Verified { .. });
                let word = *grade == EvidenceGrade::Statement;
                let provider = segment_provider(order, segment, h);
                judge(
                    true,
                    &[
                        verified || *grade == EvidenceGrade::PublicRecord,
                        !word || provider == Some(maker_provider(s)),
                        verified
                            || s.about
                                .as_ref()
                                .and_then(|a| a.transaction.as_ref())
                                .and_then(|t| binding_of(t, h))
                                == Some((order, Some(segment))),
                        about_agrees(s, Some(order), Some(segment), h),
                    ],
                )
            }
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "part-evidence-rests-on-statements",
        spec: &["REQ-ORD-39", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a stuck part's evidence rests on stated entries of this log",
        fields: &[
            (
                "verified",
                "a stuck part's evidence graded as signed, or as its maker's word, rests on verified statements",
            ),
            (
                "provider",
                "a stuck part's evidence graded as its maker's word rests on its resolution's moving provider's statement",
            ),
            (
                "about",
                "a stuck part's evidence rests on statements about its own part's resolution: its order and the transaction its resolve_stuck effect names, no segment",
            ),
            (
                "party",
                "a stuck part's evidence rests on statements made by a party its order involves: a provider on any of its routes, a holder of a holding account its value rested at, or a publisher of a node it crossed",
            ),
        ],
        // Its own part's, through the resolution's own transaction, as an outcome's evidence about a stuck
        // resolution is (`about_the_resolution`): a statement about another part's resolution of the order, or about
        // a part with no resolution, evidences nothing here. A bare statement (4) is the word of the provider the
        // decide step named to move the value (`resolution.by`), as a segment's is its provider's.
        cites: |e, _| match &e.what {
            What::PartEvidence { rests_on, .. } => rests_on
                .iter()
                .enumerate()
                .map(|(i, r)| by_receipt(r, i))
                .collect(),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, stated(t)) {
            (
                What::PartEvidence {
                    order, part, grade, ..
                },
                Some(s),
            ) => {
                let resolutions = part_resolutions(order, part, h);
                judge(
                    true,
                    &[
                        matches!(s.attribution, Attribution::Verified { .. })
                            || *grade == EvidenceGrade::PublicRecord,
                        *grade != EvidenceGrade::Statement
                            || resolutions.iter().any(|(_, by)| *by == maker_provider(s)),
                        // A resolution moves the part's value under its own transaction, bound to the order and no
                        // segment (`stuck-resolution-transaction-is-unbound-or-its-orders`).
                        resolutions
                            .iter()
                            .any(|(transaction, _)| about_the_resolution(s, order, transaction, h)),
                        // Never an outside provider's word (`confirmer-evidence-party`, `T-020-39`).
                        party_to_the_order(s, order, h),
                    ],
                )
            }
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "afterwards-rests-on-a-statement",
        spec: &["REQ-ORD-25", "REQ-ORD-31"],
        quantifier: Quantifier::Exists,
        refusal: "what came after an order ended rests on a stated entry of this log",
        fields: &[(
            "about",
            "what came after an order ended rests on a statement about that order",
        )],
        cites: |e, _| match &e.what {
            What::Afterwards { statement, .. } => alloc::vec![by_receipt(statement, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| match &e.what {
            What::Afterwards { order, .. } => statement_about(t, Some(order), None, h),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "reliance-names-its-judges-statement",
        spec: &["REQ-CPL-12"],
        quantifier: Quantifier::Exists,
        refusal: "a reliance names a stated judgement of this log",
        fields: &[
            ("verified", "a reliance's judgement is a verified statement"),
            ("maker", "a reliance's judgement is its judge's statement"),
            (
                "about",
                "a reliance's judgement is about nothing but the order relying on it",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Reliance { judgement, .. } => alloc::vec![by_receipt(judgement, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| match &e.what {
            What::Reliance { judge, order, .. } => statement_by(t, judge, Some(order), None, h),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "measure-cites-entries-of-the-log",
        spec: &["REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a measure record cites entries of this log",
        fields: &[],
        cites: |e, _| match &e.what {
            What::Measure { record } => record
                .cites
                .iter()
                .enumerate()
                .map(|(i, r)| by_receipt(r, i))
                .collect(),
            _ => none(),
        },
        answers: |_, _, _, _| Match::Holds,
    },
    Relation {
        name: "raise-cites-entries-of-the-log",
        spec: &["REQ-ORD-9", "REQ-AUD-15"],
        quantifier: Quantifier::Exists,
        refusal: "a raise cites entries of this log",
        fields: &[],
        cites: |e, _| match &e.what {
            What::Raise { raise } => raise
                .cites
                .iter()
                .enumerate()
                .map(|(i, r)| by_receipt(r, i))
                .collect(),
            _ => none(),
        },
        answers: |_, _, _, _| Match::Holds,
    },
    Relation {
        name: "notice-summary-names-its-raise",
        spec: &["REQ-ORD-7", "REQ-ORD-20"],
        quantifier: Quantifier::Exists,
        refusal: "a raise's notice summary names a raise of this log",
        fields: &[],
        cites: |e, _| match &e.what {
            What::NoticeSummary {
                of: NoticeOf::Raise { .. },
                ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::NoticeSummary {
                    of: NoticeOf::Raise { raise },
                    ..
                },
                Some(What::Raise { raise: raised }),
            ) => judge(&raised.raise == raise, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "one-summary-per-notice",
        spec: &["REQ-ORD-20"],
        quantifier: Quantifier::NoneOther,
        refusal: "a notice is summarised once: no other summary of it to its receiver",
        fields: &[],
        // A restart reads what was delivered or abandoned from these summaries, so a notice has one; the same
        // summary appended again is a retry.
        cites: |e, _| match &e.what {
            What::NoticeSummary { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::NoticeSummary { to, of, .. },
                Some(
                    other @ What::NoticeSummary {
                        to: other_to,
                        of: other_of,
                        ..
                    },
                ),
            ) => judge(to == other_to && of == other_of && other != &e.what, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "no-formula-marks-a-charge-in-another-asset",
        spec: &["REQ-QTE-5"],
        quantifier: Quantifier::Exists,
        refusal: "a charge marked as having no formula is of a segment its order's plan lists",
        fields: &[(
            "asset",
            "a charge is marked as having no formula only in another asset than its segment's own, which its formula counts in",
        )],
        // A formula carries no asset and counts in the segment's `from` asset only, so a charge in that asset is
        // held to its formula and never marked.
        cites: |e, _| match &e.what {
            What::Raise { raise }
                if matches!(
                    raise.difference,
                    Difference::Charge {
                        no_formula: Some(_),
                        ..
                    }
                ) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let What::Raise { raise } = &e.what else {
                return Match::NotTarget;
            };
            let Difference::Charge {
                order,
                segment,
                asset,
                ..
            } = &raise.difference
            else {
                return Match::NotTarget;
            };
            match verified(t)
                .and_then(input)
                .filter(|i| i.subject.order.as_str() == order.as_str())
                .and_then(|i| planned(i, segment.as_str()))
            {
                Some(planned) => judge(true, &[&planned.from.asset != asset]),
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "raise-of-a-pair-not-built-names-a-segment-its-plan-lists",
        spec: &["REQ-ORD-9"],
        quantifier: Quantifier::Exists,
        refusal: "a pair raised as never built is of a segment its order's plan lists",
        fields: &[],
        // The one raise that may cite no receipt (`Raise::check`) is held to the plan instead: the segment it names is
        // one its order's plan lists, so a raise can't name a pair of nothing the log knows.
        cites: |e, _| match &e.what {
            What::Raise { raise }
                if matches!(raise.difference, Difference::PairNotBuilt { .. }) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let What::Raise { raise } = &e.what else {
                return Match::NotTarget;
            };
            let Difference::PairNotBuilt { order, segment, .. } = &raise.difference else {
                return Match::NotTarget;
            };
            match verified(t)
                .and_then(input)
                .filter(|i| i.subject.order.as_str() == order.as_str())
                .and_then(|i| planned(i, segment.as_str()))
            {
                Some(_) => judge(true, &[]),
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "raise-of-a-holding-not-read-cites-its-accounts-check",
        spec: &["REQ-AUD-15"],
        quantifier: Quantifier::Exists,
        refusal: "a holding account raised as not read cites only that account's own check in this log",
        fields: &[
            (
                "account",
                "a holding not read cites a check of its own account",
            ),
            (
                "node",
                "a holding not read cites a check of its account at its node",
            ),
            (
                "provider",
                "a holding not read cites a check of its account's own provider",
            ),
        ],
        // An account whose module didn't give its balance has no check now; the raise may cite none (an account never
        // read has none, `Raise::check`), and cites only the account's own last check where it has one, so a raise can't
        // rest on another account's reading.
        cites: |e, _| match &e.what {
            What::Raise { raise }
                if matches!(raise.difference, Difference::HoldingNotRead { .. }) =>
            {
                raise
                    .cites
                    .iter()
                    .enumerate()
                    .map(|(i, receipt)| by_receipt(receipt, i))
                    .collect()
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::Raise { raise }, Some(v)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            let Difference::HoldingNotRead {
                account,
                node,
                provider,
                ..
            } = &raise.difference
            else {
                return Match::NotTarget;
            };
            let What::HoldingCheck {
                account: checked,
                node: at,
                provider: by,
                ..
            } = &v.what
            else {
                return Match::NotTarget;
            };
            judge(true, &[checked == account, at == node, by == provider])
        },
    },
    Relation {
        name: "raise-of-a-reader-not-started-cites-its-listing",
        spec: &["REQ-CAT-22"],
        quantifier: Quantifier::Exists,
        refusal: "a network raised as not started cites only a listing of that network in this log",
        fields: &[(
            "network",
            "a network not started cites a listing of its own network",
        )],
        // A network whose reader didn't pass Core's start-up check is raised on the listing its reader was held to
        // (`T-020-60` (2)): each receipt it cites is a decided `list_public_network` effect naming that very network, so
        // a raise can't rest on another network's listing or on an entry that lists nothing.
        cites: |e, _| match &e.what {
            What::Raise { raise }
                if matches!(raise.difference, Difference::ReaderNotStarted { .. }) =>
            {
                raise
                    .cites
                    .iter()
                    .enumerate()
                    .map(|(i, receipt)| by_receipt(receipt, i))
                    .collect()
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::Raise { raise }, Some(v)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            let Difference::ReaderNotStarted { network, .. } = &raise.difference else {
                return Match::NotTarget;
            };
            let What::Effect {
                action:
                    Action::ChangeCatalogue {
                        change: CatalogueChange::ListPublicNetwork,
                        public_network: Some(listed),
                        ..
                    },
                ..
            } = &v.what
            else {
                return Match::NotTarget;
            };
            judge(true, &[listed.network == *network])
        },
    },
    Relation {
        name: "raise-of-a-reader-started-cites-its-listing",
        spec: &["REQ-CAT-22"],
        quantifier: Quantifier::Exists,
        refusal: "a network raised as started again cites only a listing of that network in this log",
        fields: &[(
            "network",
            "a network started again cites a listing of its own network",
        )],
        // A network whose reader passed Core's start-up check again is raised on the listing its reader passed against
        // (`T-030-17b`): each receipt it cites is a decided `list_public_network` effect naming that very network, so
        // a raise can't rest on another network's listing or on an entry that lists nothing.
        cites: |e, _| match &e.what {
            What::Raise { raise }
                if matches!(raise.difference, Difference::ReaderStarted { .. }) =>
            {
                raise
                    .cites
                    .iter()
                    .enumerate()
                    .map(|(i, receipt)| by_receipt(receipt, i))
                    .collect()
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::Raise { raise }, Some(v)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            let Difference::ReaderStarted { network, .. } = &raise.difference else {
                return Match::NotTarget;
            };
            let What::Effect {
                action:
                    Action::ChangeCatalogue {
                        change: CatalogueChange::ListPublicNetwork,
                        public_network: Some(listed),
                        ..
                    },
                ..
            } = &v.what
            else {
                return Match::NotTarget;
            };
            judge(true, &[listed.network == *network])
        },
    },
    Relation {
        name: "charge-raise-rests-on-its-result",
        spec: &["REQ-QTE-5", "REQ-AUD-2", "AC-14"],
        quantifier: Quantifier::Exists,
        refusal: "a charge raised against its formula rests on its result's stated entry in this log",
        fields: &[
            ("verified", "a charge's result is a verified statement"),
            (
                "result",
                "a charge's result is its provider's result, not a question or another shape",
            ),
            ("maker", "a charge's result is its provider's own statement"),
            ("about", "a charge's result is about its order and segment"),
            (
                "provider",
                "a charge's provider is its segment's, the one this log's move named",
            ),
        ],
        // A charge above its formula is raised on the provider's own word of what it charged: its verified result
        // about the order and segment, by the provider the segment's `move_value` effect named, not one the raise
        // names alone. That the result's fee is the `charged` the raise names is for whoever holds the kept bytes,
        // the log holding only their salted commitment.
        cites: |e, _| match &e.what {
            What::Raise { raise } => match &raise.difference {
                Difference::Charge { result, .. } => alloc::vec![by_receipt(result, 0)],
                _ => none(),
            },
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (What::Raise { raise }, Some(s)) = (&e.what, stated(t)) else {
                return Match::NotTarget;
            };
            let Difference::Charge {
                order,
                segment,
                provider,
                ..
            } = &raise.difference
            else {
                return Match::NotTarget;
            };
            judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE,
                    maker_provider(s) == provider,
                    s.about.as_ref().is_some_and(|a| {
                        a.order.as_ref() == Some(order) && a.segment.as_ref() == Some(segment)
                    }),
                    segment_provider(order, segment, h) == Some(provider),
                ],
            )
        },
    },
    Relation {
        name: "charge-raise-rests-on-terms-in-force",
        spec: &["REQ-QTE-5", "REQ-QTE-6", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a charge raised against stated terms rests on their stated entry in this log",
        fields: &[
            ("verified", "a charge's terms are a verified statement"),
            (
                "terms",
                "a charge's terms are its provider's signed terms, not a result or another shape",
            ),
            (
                "maker",
                "a charge's terms are its segment's provider's own statement",
            ),
            (
                "in_force",
                "a charge's terms bind from the later of their making and their receipt, no later than its segment's start",
            ),
        ],
        // Terms bind a segment from its start (`REQ-QTE-6`): the first `move_value` effect on it in this log. They
        // bind from the later of their `made_at` and Core's `received_at` (`StatedEntry::binds_from`), so terms dated
        // before the start but received after it never bind it. Terms are about no order and the log holds only a
        // salted commitment to their bytes, so which tuple they are for, that no later terms of that tuple bound
        // before the start, and that the charge is above their formula, are for whoever holds the kept bytes: Core
        // on raising it, and a checker through `Evidence::fetch`. A charge raised against the price its route was
        // priced on, where the provider stated no terms by then, names none.
        cites: |e, _| match &e.what {
            What::Raise { raise } => match &raise.difference {
                Difference::Charge {
                    terms: Some(terms), ..
                } => alloc::vec![by_receipt(terms, 0)],
                _ => none(),
            },
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (What::Raise { raise }, Some(s)) = (&e.what, stated(t)) else {
                return Match::NotTarget;
            };
            let Difference::Charge {
                order,
                segment,
                provider,
                ..
            } = &raise.difference
            else {
                return Match::NotTarget;
            };
            judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == crate::provider_role::TERMS_SHAPE,
                    maker_provider(s) == provider
                        && segment_provider(order, segment, h) == Some(provider),
                    segment_started(order, segment, h)
                        .is_some_and(|start| s.binds_from().unix_nanos() <= start.unix_nanos()),
                ],
            )
        },
    },
    Relation {
        name: "erasure-is-carried-out-on-its-decision",
        spec: &["REQ-AUD-13", "REQ-AUZ-1"],
        quantifier: Quantifier::Exists,
        refusal: "an erasure follows a result of an erase effect of this log for its commitment",
        fields: &[
            (
                "done",
                "an erasure follows its erase effect's done result: the store erases only then",
            ),
            (
                "outcome",
                "an erasure after its erase effect's done result is done: the bytes are gone",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Erasure { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (What::Erasure { evidence }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            let What::Result { effect } = &t.what else {
                return Match::NotTarget;
            };
            let done = t.outcome == (Outcome::Done {});
            judge(
                erased_by(effect, h) == Some(evidence),
                &[done, !done || e.outcome == (Outcome::Done {})],
            )
        },
    },
    Relation {
        name: "erasure-waits-while-anything-rests-on-the-statement",
        spec: &["REQ-AUD-13"],
        quantifier: Quantifier::NoneOther,
        refusal: "no statement is erased while an entry of this log rests on it",
        fields: &[],
        // Refused while cited (the owner's default): its decision, its effect and its record, so the log holds no
        // done erasure the store must refuse, and no erase effect a citation made since its decision would block.
        // The operator's override is a decision of its own (`overrides_citations`, `T-020-39`): where the permitting
        // decision's action sets it, the erasure goes ahead while cited, and the citing entries stay.
        cites: |e, h| match erasing(e) {
            Some(_) if !overrides_citations(e, h) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (erasing(e), verified(t)) {
            (Some(commitment), Some(t)) => judge(
                rests_on_statements(t) && cites_statement(t, commitment, h),
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "nothing-cites-an-erased-statement",
        spec: &["REQ-AUD-13"],
        quantifier: Quantifier::NoneOther,
        refusal: "no entry cites a statement whose erasure has begun or is done",
        fields: &[],
        cites: |e, _| {
            if rests_on_statements(e) {
                by_fields_in(0, e.index.erasing.clone())
            } else {
                none()
            }
        },
        // The store erases on the erase effect's done result, so the statement counts as erased from there, before
        // the erasure entry records it.
        answers: |e, _, t, h| match verified(t).map(|t| (&t.what, &t.outcome)) {
            Some((What::Erasure { evidence }, Outcome::Done {})) => {
                judge(cites_statement(e, evidence, h), &[])
            }
            Some((What::Result { effect }, Outcome::Done {})) => match erased_by(effect, h) {
                Some(commitment) => judge(cites_statement(e, commitment, h), &[]),
                None => Match::NotTarget,
            },
            // Erasure starts with the erase effect: nothing cites the statement between it and its result, unless
            // that result failed and the bytes stay.
            Some((
                What::Effect {
                    action: Action::EraseStatement { commitment, .. },
                    ..
                },
                _,
            )) => judge(
                !verified(t).is_some_and(|t| result_failed(t, h))
                    && cites_statement(e, commitment, h),
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "erasure-names-a-kept-statement",
        spec: &["REQ-AUD-13"],
        quantifier: Quantifier::Exists,
        refusal: "an erasure names a commitment a stated entry of this log holds",
        fields: &[],
        cites: |e, _| match &e.what {
            What::Erasure { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, stated(t)) {
            (What::Erasure { evidence }, Some(s)) => judge(&s.commitment == evidence, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "opened-orders-inputs-are-a-kept-statement",
        spec: &["REQ-AUD-6", "NFR-6"],
        quantifier: Quantifier::Exists,
        refusal: "an opened order's inputs are the operator's statement of them, which this log holds",
        fields: &[
            ("verified", "an order's inputs are a verified statement"),
            (
                "inputs",
                "an order's inputs are core-internal's order-inputs, not a question or another shape",
            ),
            (
                "maker",
                "an order's inputs are the deployment operator's own statement",
            ),
            (
                "about",
                "an order's inputs are appended about nothing: no order, segment or transaction",
            ),
        ],
        // An order's inputs may carry accounts, so the log holds only the salted commitment of the operator's
        // statement of them, kept in the evidence store, which `order_opened` names and a Core that reopens reads back
        // (`REQ-AUD-6`, `T-020-46`). The statement names no transaction, so attribution verifies it only about nothing.
        // That its body names this order, and the inputs the order was opened with, is for whoever holds the kept
        // bytes: Core on reopening, and a checker through `Evidence::fetch`.
        cites: |e, _| match &e.what {
            What::OrderOpened {
                inputs: Some(_), ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, stated(t)) {
            (
                What::OrderOpened {
                    inputs: Some(inputs),
                    ..
                },
                Some(s),
            ) => judge(
                &s.commitment == inputs,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == ORDER_INPUTS_SHAPE,
                    maker_provider(s) == &e.operator.maker,
                    s.about.is_none(),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "filed-orders-inputs-are-a-kept-statement",
        spec: &["REQ-AUD-6", "NFR-6"],
        quantifier: Quantifier::Exists,
        refusal: "a filed order's inputs and objective are the operator's statement of them, which this log holds",
        fields: &[
            (
                "verified",
                "a filed order's inputs are a verified statement",
            ),
            (
                "inputs",
                "a filed order's inputs are core-internal's filing-inputs, not a question or another shape",
            ),
            (
                "maker",
                "a filed order's inputs are the deployment operator's own statement",
            ),
            (
                "about",
                "a filed order's inputs are appended about nothing: no order, segment or transaction",
            ),
        ],
        // A filing's inputs may carry accounts, so the log holds only the salted commitment of the operator's
        // statement of them and the objective, kept in the evidence store, which the `arrival` holding the deposit names
        // and a Core that reopens reads back (`REQ-AUD-6`, `T-020-51`). The statement names no transaction, so attribution verifies it only about nothing.
        // That its body names this order, and the inputs and objective it was filed with, is for whoever holds the kept
        // bytes: Core on reopening, and a checker through `Evidence::fetch`.
        cites: |e, _| match &e.what {
            What::Arrival {
                inputs: Some(_), ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, stated(t)) {
            (
                What::Arrival {
                    inputs: Some(inputs),
                    ..
                },
                Some(s),
            ) => judge(
                &s.commitment == inputs,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == FILING_INPUTS_SHAPE,
                    maker_provider(s) == &e.operator.maker,
                    s.about.is_none(),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "acceptance-is-of-the-quote-shown",
        spec: &["REQ-ORD-34", "REQ-QTE-7"],
        quantifier: Quantifier::Exists,
        refusal: "an acceptance's quote was shown, as this log records",
        fields: &[
            ("order", "an acceptance's quote was shown for its order"),
            (
                "shown_as",
                "an acceptance's quote was shown as a quote, not a price",
            ),
        ],
        // Every acceptance its customer gave, on a deposit too (`REQ-QTE-10`): an automatic deposit is shown nothing.
        cites: |e, _| match &e.what {
            What::Acceptance { basis, .. } if basis.in_a_session() => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::Acceptance { order, quote, .. }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Shown {
                    order: o,
                    shown,
                    shown_as,
                    ..
                } => judge(shown == quote, &[o == order, *shown_as != ShownAs::Price]),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "automatic-deposit-takes-a-firm-quote",
        spec: &["REQ-QTE-10", "REQ-ORD-15"],
        quantifier: Quantifier::NoneOther,
        refusal: "an automatic deposit's acceptance is of no quote shown without a firm rate: a slow route waits for its customer",
        fields: &[],
        // `F-025`'s L7 (`T-020-45`): a route with no firm rate starts only on its customer's acceptance, so an
        // `automatic_deposit` acceptance of a quote the log shows without a firm rate, or awaiting its customer, is
        // refused, whatever orchestration did.
        cites: |e, _| match &e.what {
            What::Acceptance {
                basis: AcceptanceBasis::AutomaticDeposit,
                ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::Acceptance { order, quote, .. }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Shown {
                    order: o,
                    shown,
                    shown_as,
                    awaiting,
                } => judge(
                    o == order
                        && shown == quote
                        && (*shown_as == ShownAs::QuoteWithoutFirmRate || awaiting.is_some()),
                    &[],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "waiting-quote-is-for-its-arrivals-holder",
        spec: &["REQ-AUZ-7", "REQ-QTE-10"],
        quantifier: Quantifier::Exists,
        refusal: "a quote awaiting its customer is of an order filed on an arrival of this log",
        fields: &[(
            "holder",
            "a quote awaiting its customer waits for the holder of the arrival its order was filed on",
        )],
        // R-AWAITING (`T-020-45`): the waiting notice goes to `awaiting.requester`, so it is held to the holder the
        // order's arrival names, and a wrong requester can't send another party the order's notice.
        cites: |e, _| match &e.what {
            What::Shown {
                awaiting: Some(_), ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::Shown {
                    order,
                    awaiting: Some(awaiting),
                    ..
                },
                Some(What::Arrival {
                    order: Some(arrived_for),
                    holder,
                    ..
                }),
            ) => judge(
                arrived_for == order,
                &[holder.as_ref() == Some(&awaiting.requester)],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "wait-ends-a-wait",
        spec: &["REQ-QTE-10", "GUA-1"],
        quantifier: Quantifier::Exists,
        refusal: "a wait's end is of an order this log shows waiting for its customer",
        fields: &[],
        // A `wait_ended` ends a wait the log holds: a quote of its order shown awaiting its customer (`T-020-45`).
        cites: |e, _| match &e.what {
            What::WaitEnded { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::WaitEnded { order, .. },
                Some(What::Shown {
                    order: o,
                    awaiting: Some(_),
                    ..
                }),
            ) => judge(o == order, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "ended-wait-takes-no-acceptance",
        spec: &["REQ-QTE-10", "GUA-1", "INV-8"],
        quantifier: Quantifier::NoneOther,
        refusal: "an order's wait ends once, and only unaccepted: an order whose wait ended takes no acceptance",
        fields: &[],
        // Once a wait ended its deposit may fund another order (`one-order-per-deposit`), so the order it ended takes
        // no acceptance after it, and a wait ends only before any acceptance and only once (`T-020-45`).
        cites: |e, _| match &e.what {
            What::WaitEnded { .. } | What::Acceptance { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let Some(t) = verified(t) else {
                return Match::NotTarget;
            };
            match (&e.what, &t.what) {
                (What::WaitEnded { order, .. }, What::Acceptance { order: o, .. })
                | (What::WaitEnded { order, .. }, What::WaitEnded { order: o, .. })
                | (What::Acceptance { order, .. }, What::WaitEnded { order: o, .. }) => {
                    judge(o == order && t.what != e.what, &[])
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "shortlisted-authority-cites-its-shortlist",
        spec: &["REQ-CPL-2", "REQ-CPL-6", "REQ-CPL-5"],
        quantifier: Quantifier::Exists,
        refusal: "a shortlisted route's authority names a decision record of this log",
        fields: &[
            (
                "order",
                "a shortlisted route's authority is a shortlist of its order",
            ),
            (
                "round",
                "a shortlisted route's authority is a shortlist round",
            ),
            (
                "providers",
                "a shortlisted route's authority names only providers its shortlist shortlisted",
            ),
            (
                "verifiers",
                "a shortlisted route's authority names only verifiers its shortlist's tuples need",
            ),
        ],
        // Only a permitted question cites its shortlist; a refused one asked nothing, and is recorded as refused.
        cites: |e, _| match &e.what {
            What::AskAboutPerson { question }
                if e.outcome == (Outcome::Permitted {})
                    && matches!(question.authority, Authority::ShortlistedRoute { .. }) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::AskAboutPerson { question }, Some(t)) = (&e.what, verified(t)) else {
                return Match::NotTarget;
            };
            let Authority::ShortlistedRoute {
                shortlist,
                providers,
                verifiers,
            } = &question.authority
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::DecisionRecord {
                    record,
                    order,
                    round,
                    shortlisted,
                    verifiers: needed,
                    ..
                } => judge(
                    record == shortlist,
                    &[
                        order == &question.order,
                        *round == RoutingRound::Shortlist,
                        shortlisted
                            .as_ref()
                            .is_some_and(|s| providers.iter().all(|p| s.contains(p))),
                        verifiers.iter().all(|v| needed.contains(v)),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "provider-asked-before-was-asked",
        spec: &["REQ-CPL-5"],
        quantifier: Quantifier::Exists,
        refusal: "each provider a question says was asked before was asked in a permitted question of this log",
        fields: &[(
            "order",
            "a provider asked before was asked about the same order",
        )],
        // Only a permitted question names the providers asked before; a refused one is recorded as refused.
        cites: |e, _| match &e.what {
            What::AskAboutPerson { question } if e.outcome == (Outcome::Permitted {}) => (0
                ..question.asked_before.len())
                .flat_map(by_fields)
                .collect(),
            _ => none(),
        },
        answers: |e, c, t, _| {
            let (What::AskAboutPerson { question }, Some(t)) = (&e.what, permitted(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::AskAboutPerson { question: earlier } => judge(
                    earlier.ask.contains(&question.asked_before[c.index]),
                    &[earlier.order == question.order],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "asked-before-is-complete",
        spec: &["REQ-CPL-5"],
        quantifier: Quantifier::NoneOther,
        refusal: "a question names every provider already asked about its order",
        fields: &[],
        // Only a permitted question is held to the set asked before; a refused one is recorded as refused.
        cites: |e, _| match &e.what {
            What::AskAboutPerson { .. } if e.outcome == (Outcome::Permitted {}) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (What::AskAboutPerson { question }, Some(t)) = (&e.what, permitted(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::AskAboutPerson { question: earlier } => judge(
                    t != &e.entry
                        && earlier.order == question.order
                        && earlier
                            .ask
                            .iter()
                            .any(|p| !question.asked_before.contains(p)),
                    &[],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "revocation-revokes-a-grant",
        spec: &["REQ-AUZ-7"],
        quantifier: Quantifier::Exists,
        refusal: "a revocation names a permission granted in this log",
        fields: &[],
        // Only a permitted revocation revokes; a refused one of a permission never granted is recorded as refused.
        cites: |e, _| match &e.what {
            What::RevokePermission { .. } if e.outcome == (Outcome::Permitted {}) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, permitted(t).map(|t| &t.what)) {
            (
                What::RevokePermission { change, .. },
                Some(What::GrantPermission { change: g, .. }),
            ) => judge(g.permission == change.permission, &[]),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "permitted-read-rests-on-its-grant",
        spec: &["REQ-AUZ-7", "REQ-AUD-12"],
        quantifier: Quantifier::Exists,
        refusal: "a permitted read's permission was granted in this log",
        fields: &[
            (
                "grantee",
                "a permitted read's permission was granted to its reader's party",
            ),
            (
                "scope",
                "a permitted read's permission covers what it reads: the trail covers every order and segment, an order its segments",
            ),
        ],
        cites: |e, _| match &e.what {
            What::CheckRead { check }
                if check.permission.is_some() && e.outcome == (Outcome::Permitted {}) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, permitted(t).map(|t| &t.what)) {
            (What::CheckRead { check }, Some(What::GrantPermission { change, .. })) => judge(
                Some(&change.permission) == check.permission.as_ref(),
                &[
                    change.grantee.party == check.reader.party,
                    covers(&change.scope, &check.reads),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "permitted-read-is-not-revoked",
        spec: &["REQ-AUZ-7"],
        quantifier: Quantifier::NoneOther,
        refusal: "a permitted read's permission is not revoked in this log",
        fields: &[],
        cites: |e, _| match &e.what {
            What::CheckRead { check }
                if check.permission.is_some() && e.outcome == (Outcome::Permitted {}) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, permitted(t).map(|t| &t.what)) {
            (What::CheckRead { check }, Some(What::RevokePermission { change, .. })) => {
                judge(Some(&change.permission) == check.permission.as_ref(), &[])
            }
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "own-evidence-read-is-of-the-readers-statement",
        spec: &["REQ-AUD-5", "REQ-AUZ-7"],
        quantifier: Quantifier::Exists,
        refusal: "a permitted evidence read without a permission is of a statement this log holds",
        fields: &[
            (
                "verified",
                "a permitted evidence read without a permission is of a statement the log verified",
            ),
            (
                "maker",
                "a permitted evidence read without a permission is of a statement its reader made, or the operator's own for an operator of its party",
            ),
        ],
        // A party reads its own evidence without a permission (`REQ-AUD-5`); any other's rests on a permission,
        // whose scope `covers` the read.
        cites: |e, _| match &e.what {
            What::CheckRead {
                check:
                    ReadCheck {
                        reads: Reads::Evidence { .. },
                        permission: None,
                        ..
                    },
            } if e.outcome == (Outcome::Permitted {}) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                What::CheckRead {
                    check:
                        ReadCheck {
                            reader,
                            reads: Reads::Evidence { commitment },
                            ..
                        },
                },
                Some(s),
            ) = (&e.what, stated(t))
            else {
                return Match::NotTarget;
            };
            // The operator's own statements are made as the operator; a person logged in as the operator reads
            // them as its party, which policy's `ActsFor` binds the login to before any read is permitted.
            let operators_own = reader.role == Role::Operator
                && maker_provider(s) == &e.operator.maker
                && s.attribution.maker().party == reader.party;
            judge(
                &s.commitment == commitment,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    maker_provider(s) == &reader.acts || operators_own,
                ],
            )
        },
    },
    Relation {
        name: "customer-read-is-of-its-own-order",
        spec: &["REQ-AUZ-7"],
        quantifier: Quantifier::Exists,
        refusal: "a customer's permitted read is of an order accepted in this log",
        fields: &[
            (
                "party",
                "a customer's permitted read is of an order whose requester, beneficiary or payer it is",
            ),
            (
                "segment",
                "a customer's permitted read of a segment is of a segment its order's plan lists",
            ),
        ],
        cites: |e, _| match (&e.what, read_of_order(e)) {
            (What::CheckRead { check }, Some(_)) if check.reader.role == Role::Customer => {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (What::CheckRead { check }, Some(read)) = (&e.what, read_of_order(e)) else {
                return Match::NotTarget;
            };
            // A segment read names its order; the segment must be that order's, by the plans this log holds.
            let of_its_order = match &check.reads {
                Reads::Segment { order, segment, .. } => {
                    planned_end(order.as_str(), segment.as_str(), h).is_some()
                }
                _ => true,
            };
            match verified(t).map(|t| &t.what) {
                Some(What::Acceptance { order, parties, .. }) => {
                    let party = &check.reader.party;
                    judge(
                        order == read,
                        &[
                            [&parties.requester, &parties.beneficiary, &parties.payer]
                                .contains(&party),
                            of_its_order,
                        ],
                    )
                }
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "provider-read-is-of-its-own-segment",
        spec: &["REQ-AUZ-7"],
        quantifier: Quantifier::Exists,
        refusal: "a provider's permitted read is of a segment this log moved value on",
        fields: &[(
            "provider",
            "a provider's permitted read is of a segment it is the provider of",
        )],
        cites: |e, _| match &e.what {
            What::CheckRead {
                check:
                    ReadCheck {
                        reader,
                        reads: Reads::Segment { .. },
                        ..
                    },
            } if reader.role == Role::Provider && e.outcome == (Outcome::Permitted {}) => {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |e, _, t, _| {
            let What::CheckRead {
                check:
                    ReadCheck {
                        reader,
                        reads:
                            Reads::Segment {
                                order,
                                segment,
                                provider: read_provider,
                            },
                        ..
                    },
            } = &e.what
            else {
                return Match::NotTarget;
            };
            match verified(t).and_then(effect_action) {
                Some((
                    Action::MoveValue {
                        order: o,
                        segment: s,
                        provider,
                        ..
                    },
                    _,
                )) => judge(
                    o == order && s == segment,
                    &[provider == &reader.party && read_provider == &reader.party],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "segment-belongs-to-one-order",
        spec: &["REQ-ORD-38"],
        quantifier: Quantifier::NoneOther,
        refusal: "a segment belongs to one order: no value moved on it under another",
        fields: &[],
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (Some((Action::MoveValue { order, segment, .. }, _)), Some(t)) =
                (effect_action(e), verified(t))
            else {
                return Match::NotTarget;
            };
            match effect_action(t) {
                Some((
                    Action::MoveValue {
                        order: o,
                        segment: s,
                        ..
                    },
                    _,
                )) => judge(s == segment && o != order, &[]),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "route-starts-on-the-withdrawal-proof",
        spec: &["REQ-ORD-40"],
        quantifier: Quantifier::Exists,
        refusal: "a route's later segment moves only once its part's first segment, the withdrawal, has settled in this log",
        fields: &[],
        cites: |e, h| match first_segment_before(e, h) {
            Some(_) => by_fields(0),
            None => none(),
        },
        answers: |e, _, t, h| {
            let (Some(first), Some((Action::MoveValue { order, .. }, _))) =
                (first_segment_before(e, h), effect_action(e))
            else {
                return Match::NotTarget;
            };
            match verified(t).and_then(input) {
                Some(i) => judge(
                    matches!(i.observed, Observed::SegmentSettled { .. })
                        && i.subject.order.as_str() == order.as_str()
                        && i.subject.segment.as_ref().map(|s| s.as_str()) == Some(first),
                    &[],
                ),
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "fee-rests-on-a-settled-segment",
        spec: &["REQ-AUD-11"],
        quantifier: Quantifier::Exists,
        refusal: "a fee is recorded only for a segment settled in this log",
        fields: &[("order", "a fee's settled segment is of its order")],
        cites: |e, _| match &e.what {
            What::Fee { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let What::Fee { order, segment, .. } = &e.what else {
                return Match::NotTarget;
            };
            match verified(t).and_then(input) {
                Some(i) => judge(
                    matches!(i.observed, Observed::SegmentSettled { .. })
                        && i.subject.segment.as_ref().map(|s| s.as_str()) == Some(segment.as_str()),
                    &[i.subject.order.as_str() == order.as_str()],
                ),
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "acceptance-rests-on-the-reserves-yes",
        spec: &["REQ-ORD-32"],
        quantifier: Quantifier::Exists,
        refusal: "an acceptance given rests on its reserve's yes, a stated entry of this log",
        fields: &[
            (
                "verified",
                "an acceptance's reserve's yes is a verified statement",
            ),
            (
                "maker",
                "an acceptance's reserve's yes is its origin reserve's statement",
            ),
            ("order", "an acceptance's reserve's yes is about its order"),
            (
                "transaction",
                "an acceptance's yes names the transaction it was asked under, which the reserve signed",
            ),
        ],
        // Each part's yes is cited on its own, and held to that part's origin reserve.
        cites: |e, _| match &e.what {
            What::Acceptance { yeses, .. } => yeses
                .iter()
                .enumerate()
                .map(|(i, y)| by_receipt(&y.reserve_yes, i))
                .collect(),
            _ => none(),
        },
        answers: |e, c, t, _| {
            let (What::Acceptance { order, yeses, .. }, Some(statement)) = (&e.what, stated(t))
            else {
                return Match::NotTarget;
            };
            let Some(yes) = yeses.get(c.index) else {
                return Match::NotTarget;
            };
            judge(
                true,
                &[
                    matches!(statement.attribution, Attribution::Verified { .. }),
                    maker_provider(statement) == &yes.origin_reserve,
                    statement.about.as_ref().and_then(|a| a.order.as_ref()) == Some(order),
                    statement
                        .about
                        .as_ref()
                        .is_some_and(|a| a.transaction.is_some()),
                ],
            )
        },
    },
    Relation {
        name: "acceptance-is-asked-in-the-users-session",
        spec: &["REQ-ORD-32"],
        quantifier: Quantifier::Exists,
        refusal: "an acceptance given is asked in a session this log opened",
        fields: &[
            ("holder", "an acceptance's session is its requester's"),
            (
                "expires_at",
                "an acceptance's session is still open when it is accepted",
            ),
        ],
        cites: |e, _| match &e.what {
            What::Acceptance {
                session: Some(_), ..
            } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                What::Acceptance {
                    session: Some(session),
                    parties,
                    ..
                },
                Some(t),
            ) = (&e.what, permitted(t))
            else {
                return Match::NotTarget;
            };
            match &t.what {
                What::OpenSession {
                    request,
                    opened: Some(opened),
                } => judge(
                    &opened.session == session,
                    &[
                        request.holder == parties.requester,
                        opened.expires_at.unix_nanos() >= e.when.at.unix_nanos(),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "held-quote-rests-on-the-reserves-hold",
        spec: &["REQ-QTE-15", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "an acceptance redeeming a held quote rests on the reserve's hold in this log",
        fields: &[
            ("verified", "a hold is a verified statement"),
            (
                "hold",
                "a hold is its reserve's signed hold, not a result or another shape",
            ),
            (
                "maker",
                "a hold is made by the reserve that starts each part of the order",
            ),
            (
                "transaction",
                "a hold's entry is about its own transaction, the hold's id, and no order",
            ),
        ],
        // A held quote is redeemed on the reserve's own signed hold, made by the reserve each part starts at, as its
        // order's yes is. Its body names its own transaction, the hold's id, so it is appended about that
        // transaction and no order (attribution binds `about.transaction` to the body's), and the acceptance redeeming
        // it binds it to one order (`hold-is-redeemed-by-one-order`, keyed on that transaction). The log holds only a salted commitment to
        // its bytes, so that its body names this order, or the session this acceptance was given in
        // (provider-role's `check_redemption`), holds the record's chosen candidate and is still valid
        // (router-api's `HeldQuote::check_hold` and `redeem`) are for whoever holds the kept bytes: Core on intake,
        // before it appends the acceptance, and a checker through `Evidence::fetch`.
        cites: |e, _| match &e.what {
            What::Acceptance {
                held: Some(held), ..
            } => alloc::vec![by_receipt(held, 0)],
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                What::Acceptance {
                    origin_reserve,
                    yeses,
                    ..
                },
                Some(s),
            ) = (&e.what, stated(t))
            else {
                return Match::NotTarget;
            };
            let maker = maker_provider(s);
            judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == crate::provider_role::HOLD_SHAPE,
                    origin_reserve == maker && yeses.iter().all(|y| &y.origin_reserve == maker),
                    s.about
                        .as_ref()
                        .is_some_and(|a| a.transaction.is_some() && a.order.is_none()),
                ],
            )
        },
    },
    Relation {
        name: "hold-is-redeemed-by-one-order",
        spec: &["REQ-QTE-15", "THR-127", "REQ-AUD-9"],
        quantifier: Quantifier::NoneOther,
        refusal: "a hold is redeemed for one order: no acceptance of another order redeems it",
        fields: &[],
        // The first acceptance that redeems a hold binds it to its order, as a judgement is bound by its reliance.
        // The same acceptance again is a retry. The row is keyed on the hold's own transaction, the one its stated
        // entry is about, not on its receipt or commitment, as `one-order-per-deposit` keys a deposit on its
        // notice's: a hold kept again under a new commitment and appended as a new entry is the same hold, so the
        // log refuses its redemption by a second order without the evidence store (`REQ-AUD-9`, `THR-127`).
        cites: |e, h| match &e.what {
            What::Acceptance {
                held: Some(held), ..
            } if hold_transaction(held, h).is_some() => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, verified(t).map(|v| &v.what)) {
            (
                What::Acceptance {
                    order,
                    held: Some(held),
                    ..
                },
                Some(What::Acceptance {
                    order: other,
                    held: Some(theirs),
                    ..
                }),
            ) => judge(
                other != order
                    && hold_transaction(theirs, h).is_some()
                    && hold_transaction(theirs, h) == hold_transaction(held, h),
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "move-segment-is-in-its-orders-plan",
        spec: &["REQ-ORD-38", "REQ-ORD-40"],
        quantifier: Quantifier::Exists,
        refusal: "a value-moving effect's segment is in a route of its order this log recorded",
        fields: &[
            (
                "order",
                "a value-moving effect's segment is in a route of its own order",
            ),
            (
                "provider",
                "a value-moving effect is made by the provider its plan names for the segment",
            ),
        ],
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (
                Some((
                    Action::MoveValue {
                        order,
                        segment,
                        provider,
                        ..
                    },
                    _,
                )),
                Some(i),
            ) = (effect_action(e), verified(t).and_then(input))
            else {
                return Match::NotTarget;
            };
            let planned = |plan: &'_ [crate::state_machine::SegmentPlan]| {
                plan.iter()
                    .find(|s| s.segment_id.as_str() == segment.as_str())
                    .map(|s| s.provider.as_str() == provider.as_str())
            };
            let listed = match &i.observed {
                Observed::RouteChosen { parts, .. } => {
                    parts.iter().find_map(|p| planned(&p.segments))
                }
                Observed::RouteRecalculated { segments, .. }
                | Observed::DestinationChanged { segments, .. } => planned(segments),
                _ => return Match::NotTarget,
            };
            judge(
                listed.is_some(),
                &[
                    i.subject.order.as_str() == order.as_str(),
                    listed == Some(true),
                ],
            )
        },
    },
    Relation {
        name: "recalculation-starts-from-evidenced-value",
        spec: &["REQ-ORD-2", "INV-4"],
        quantifier: Quantifier::Exists,
        refusal: "a recalculation starts from its part's latest segment settled in this log, where its value is evidenced",
        fields: &[
            (
                "part",
                "a recalculation starts from a settled segment of its own part",
            ),
            (
                "node",
                "a recalculation starts where its settled segment ended: that segment's end is the new route's start",
            ),
        ],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::RouteRecalculated { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (Some(recalculated), Some(i)) = (input(e), verified(t).and_then(input)) else {
                return Match::NotTarget;
            };
            let Observed::RouteRecalculated { segments, .. } = &recalculated.observed else {
                return Match::NotTarget;
            };
            let order = recalculated.subject.order.as_str();
            // A route handed on whose first move was reversed, on the word of the reserve at its from-node (the
            // holding account, `reserve_at_from`): the value is evidenced back where that move took it from, by the
            // `reversal_completed` this log took, and nowhere else; a reversal owed or refused evidences nothing
            // (`REQ-ORD-2`, `REQ-ORD-43`, `T-020-57`).
            let reversed_back = matches!(i.observed, Observed::ReversalCompleted { .. })
                && i.subject
                    .segment
                    .as_ref()
                    .is_some_and(|s| handed_on_first_move(order, s.as_str(), h));
            let ended = i.subject.segment.as_ref().and_then(|s| {
                if reversed_back {
                    planned_start(order, s.as_str(), h)
                } else {
                    planned_end(order, s.as_str(), h)
                }
            });
            // The part's latest settled segment: its end is where the value is evidenced now. An earlier one's end
            // the value has left.
            let latest = position(t, h).is_some_and(|at| {
                !h[at + 1..].iter().any(|(_, later)| {
                    verified(later).and_then(input).is_some_and(|l| {
                        matches!(l.observed, Observed::SegmentSettled { .. })
                            && l.subject.order == i.subject.order
                            && l.subject.part == i.subject.part
                    })
                })
            });
            judge(
                (matches!(i.observed, Observed::SegmentSettled { .. }) || reversed_back)
                    && i.subject.order.as_str() == order
                    && latest,
                &[
                    i.subject.part.as_ref().map(|p| p.as_str())
                        == recalculated.subject.part.as_ref().map(|p| p.as_str()),
                    ended.is_some() && ended == segments.first().map(|s| &s.from),
                ],
            )
        },
    },
    Relation {
        name: "part-waits-for-value-in-motion",
        spec: &["REQ-ORD-2", "INV-4", "REQ-ORD-27", "REQ-AUZ-4"],
        quantifier: Quantifier::NoneOther,
        refusal: "a part's route restarts, it waits at its floor, is handed on, is resolved, its start is undone or its order ends on request only while none of its value is in motion",
        fields: &[],
        // One predicate (`in_motion`) for every input and decision that would move a part's value from where it
        // sits: a value-moving effect in motion may still deliver, and moving around it moves the same value twice.
        cites: |e, h| match (motion_subject(e, h), ended_on_request(e)) {
            (Some(_), _) | (_, Some(_)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            // An end requested ends the parts that haven't passed their first segment, as the state machine does:
            // none of those may have value in motion. A part past it goes on, and its moves with it.
            if let Some(order) = ended_on_request(e) {
                if verified(t).is_some_and(|v| v.what == e.what) {
                    return Match::NotTarget;
                }
                return if order_parts(order, h)
                    .into_iter()
                    .filter(|part| {
                        standing(order, part, h).is_some_and(|s| {
                            s.part.state == crate::state_machine::OrderState::NotPastFirstSegment
                        })
                    })
                    .any(|part| in_motion(order, part, t, h) == Match::Holds)
                {
                    Match::Holds
                } else {
                    Match::NotTarget
                };
            }
            let Some((order, part)) = motion_subject(e, h) else {
                return Match::NotTarget;
            };
            let Some(v) = verified(t) else {
                return Match::NotTarget;
            };
            // The same effect sent again is a retry; a hand-on's own done resolution is the one it completes.
            if v.what == e.what {
                return Match::NotTarget;
            }
            if let (
                Some(Observed::HandedOn { linked_order, .. }),
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            resolution:
                                Resolution::HandOn {
                                    linked_order: to, ..
                                },
                            ..
                        },
                    ..
                },
            ) = (input(e).map(|i| &i.observed), &v.what)
                && to.as_str() == linked_order.as_str()
                && result_done(v, h)
            {
                return Match::NotTarget;
            }
            in_motion(order, part, t, h)
        },
    },
    Relation {
        name: "retired-segment-takes-no-move",
        spec: &["INV-4", "REQ-ORD-2"],
        quantifier: Quantifier::NoneOther,
        refusal: "a segment a recalculation or a change of destination retired takes no further move",
        fields: &[],
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (Some((Action::MoveValue { order, segment, .. }, _)), Some(i)) =
                (effect_action(e), verified(t).and_then(input))
            else {
                return Match::NotTarget;
            };
            let (Observed::RouteRecalculated { segments, .. }
            | Observed::DestinationChanged { segments, .. }) = &i.observed
            else {
                return Match::NotTarget;
            };
            let (order, segment) = (order.as_str(), segment.as_str());
            let Some(at) = h.iter().position(|(_, e)| e == t) else {
                return Match::NotTarget;
            };
            let before = &h[..at];
            judge(
                i.subject.order.as_str() == order
                    && part_of_segment(order, segment, before)
                        .is_some_and(|p| i.subject.part.as_ref().is_some_and(|q| q.as_str() == p))
                    && !segments.iter().any(|s| s.segment_id.as_str() == segment),
                &[],
            )
        },
    },
    Relation {
        name: "segment-is-moved-once",
        spec: &["INV-4", "INV-8"],
        quantifier: Quantifier::NoneOther,
        refusal: "a segment is moved once: no other move of it stands in this log",
        fields: &[],
        // Another move on the segment stands unless its result failed, so it never moved; the same effect sent
        // again is a retry, not another move.
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (Some((Action::MoveValue { order, segment, .. }, _)), Some(t)) =
                (effect_action(e), verified(t))
            else {
                return Match::NotTarget;
            };
            match effect_action(t) {
                Some((
                    Action::MoveValue {
                        order: o,
                        segment: s,
                        ..
                    },
                    _,
                )) => judge(
                    o == order && s == segment && t.what != e.what && !result_failed(t, h),
                    &[],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "ended-part-takes-no-more",
        spec: &["REQ-STM-6", "REQ-ORD-43", "INV-4"],
        quantifier: Quantifier::NoneOther,
        refusal: "a part that has ended takes no move",
        fields: &[],
        // Handed on, cancelled, ended on request, complete, failed, or resolved while stuck: the part's value is
        // gone or delivered, and nothing moves it again (`standing`). An input on it the state machine refuses
        // (`input-is-one-the-state-machine-takes`).
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some((order, part)) = part_cited(e).and_then(|c| c.resolve(h)) else {
                return Match::NotTarget;
            };
            standing_at(order, part, t, h, |s| s.ended())
        },
    },
    Relation {
        name: "held-part-takes-no-move",
        spec: &["REQ-ORD-27", "REQ-ORD-43", "REQ-ORD-28"],
        quantifier: Quantifier::NoneOther,
        refusal: "no move starts on a part waiting for the customer or stuck",
        fields: &[],
        // The customer's choice resolves a waiting part (a change of destination with its acceptance, a
        // recalculation within a new authorisation, a hand-on), and the operator's, under policy, a stuck one; only
        // then does the part move again (`standing`).
        cites: |e, _| match effect_action(e) {
            Some((Action::MoveValue { .. }, _)) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let Some((order, part)) = part_cited(e).and_then(|c| c.resolve(h)) else {
                return Match::NotTarget;
            };
            standing_at(order, part, t, h, |s| s.held() && !s.resolved)
        },
    },
    Relation {
        name: "waiting-at-floor-rests-on-the-customers-floor",
        spec: &["REQ-ORD-27", "REQ-AUZ-3"],
        quantifier: Quantifier::Exists,
        refusal: "a part waits at its floor only on an authorisation of this log that sets one",
        fields: &[
            (
                "order",
                "a part waits at its floor on its own order's authorisation",
            ),
            (
                "floor",
                "a part waits at its floor only where the customer set one",
            ),
        ],
        // Core judges the floor (REQ-ORD-27); the floor it judges by is the customer's, in its authorisation.
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::WaitingAtFloor {}) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let (Some(i), Some(t)) = (input(e), permitted(t)) else {
                return Match::NotTarget;
            };
            match &t.what {
                What::Authorise {
                    authorisation: a, ..
                } => judge(
                    true,
                    &[
                        a.order.as_str() == i.subject.order.as_str(),
                        a.floor.is_some(),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "order-is-opened-once",
        spec: &["REQ-ORD-19"],
        quantifier: Quantifier::NoneOther,
        refusal: "an order is opened once: no other chosen route of it is in this log",
        fields: &[],
        cites: |e, _| match input(e).map(|i| &i.observed) {
            Some(Observed::RouteChosen { .. }) => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match verified(t) {
            Some(earlier) => match input(earlier) {
                Some(i) => judge(
                    earlier != &e.entry
                        && matches!(i.observed, Observed::RouteChosen { .. })
                        && i.subject.order.as_str() == input_order(e),
                    &[],
                ),
                None => Match::NotTarget,
            },
            None => Match::NotTarget,
        },
    },
    Relation {
        name: "holding-withdrawal-rests-on-its-record",
        spec: &["REQ-ORD-40", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a holding account's withdrawal record is a stated entry of this log",
        fields: &[
            (
                "verified",
                "a holding account's withdrawal record is a verified statement",
            ),
            (
                "result",
                "a holding account's withdrawal record is its provider's result",
            ),
            (
                "maker",
                "a holding account's withdrawal record is its holder's own statement",
            ),
            (
                "order",
                "a holding account's withdrawal record is about the linked order whose route it starts",
            ),
            (
                "transaction",
                "a holding account's withdrawal record names the withdrawal's signed transaction",
            ),
            (
                "publisher",
                "a holding account's record labelled a publisher's word states for that publisher",
            ),
        ],
        cites: |e, _| match &e.what {
            What::HoldingWithdrawal { record, .. } => alloc::vec![by_receipt(record, 0)],
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, stated(t)) {
            (
                What::HoldingWithdrawal {
                    order,
                    holder,
                    publisher,
                    ..
                },
                Some(s),
            ) => judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE,
                    maker_provider(s) == holder,
                    s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(order),
                    s.about.as_ref().is_some_and(|a| a.transaction.is_some()),
                    // At a private node the record is its publisher's word, labelled as such (`REQ-ORD-40`): the
                    // label names the party its maker states for. That the node is private is the catalogue's,
                    // which the log doesn't hold.
                    publisher
                        .as_ref()
                        .is_none_or(|p| &s.attribution.maker().party == p),
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "holding-withdrawal-starts-a-handed-on-route",
        spec: &["REQ-ORD-40", "REQ-ORD-43"],
        quantifier: Quantifier::Exists,
        refusal: "a holding account's withdrawal record starts a route handed on in this log, from the order it names",
        fields: &[(
            "node",
            "a holding account's withdrawal record names the node the route handed on starts at",
        )],
        cites: |e, _| match &e.what {
            What::HoldingWithdrawal { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let What::HoldingWithdrawal {
                order,
                handed_on_from,
                node,
                ..
            } = &e.what
            else {
                return Match::NotTarget;
            };
            match verified(t).and_then(input) {
                Some(i) => match &i.observed {
                    Observed::RouteChosen {
                        handed_on_from: Some(from),
                        parts,
                        ..
                    } => judge(
                        i.subject.order.as_str() == order.as_str()
                            && from.as_str() == handed_on_from.as_str(),
                        &[parts.iter().any(|p| {
                            p.segments.first().is_some_and(|s| {
                                matches!(&s.from.node, crate::provider_role::NodeRef::Inner(n)
                                    if n.as_str() == node.as_str())
                            })
                        })],
                    ),
                    _ => Match::NotTarget,
                },
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "one-start-per-holding-record",
        spec: &["REQ-ORD-40", "INV-5"],
        quantifier: Quantifier::NoneOther,
        refusal: "a holding account's record proves one start: no other withdrawal record is of its transaction",
        fields: &[],
        // Keyed by the withdrawal's signed transaction, the one its record names, not the record's receipt or its
        // salted commitment, which the same record kept again would change; the same entry again is a retry.
        cites: |e, _| match &e.what {
            What::HoldingWithdrawal { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::HoldingWithdrawal { record, .. },
                Some(other @ What::HoldingWithdrawal { record: r, .. }),
            ) => judge(
                record_transaction(record, h).is_some_and(|x| record_transaction(r, h) == Some(x))
                    && other != &e.what,
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "one-start-per-linked-order",
        spec: &["REQ-ORD-40", "INV-5", "INV-4"],
        quantifier: Quantifier::NoneOther,
        refusal: "a handed-on order starts once: no other holding record or reserve start, of another start, starts the same order",
        fields: &[],
        // One start per record is `one-start-per-holding-record`'s; this is one per linked order: another record of
        // another transaction for the same order is a second start. The same record again, or the same entry, is the
        // first row's and a retry's. A record naming no transaction proves no start, so it conflicts with none. A
        // holding record and a reserve start of one linked order, in either order, are two starts, whatever their
        // records.
        cites: |e, _| match &e.what {
            What::HoldingWithdrawal { .. } | What::ReserveStart { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| {
            let (Some(ours), Some(theirs)) = (
                start_of(&e.what, h),
                verified(t).and_then(|t| start_of(&t.what, h)),
            ) else {
                return Match::NotTarget;
            };
            judge(
                ours.order == theirs.order
                    && if ours.is_reserve == theirs.is_reserve {
                        ours.transaction.is_some()
                            && theirs.transaction.is_some()
                            && ours.transaction != theirs.transaction
                    } else {
                        true
                    },
                &[],
            )
        },
    },
    Relation {
        name: "reserve-start-rests-on-its-record",
        spec: &["REQ-ORD-40", "REQ-AUD-2", "INV-5"],
        quantifier: Quantifier::Exists,
        refusal: "a reserve start rests on its reserve's own record, a stated entry of this log",
        fields: &[
            (
                "verified",
                "a reserve's start record is a verified statement",
            ),
            (
                "result",
                "a reserve's start record is its provider's result",
            ),
            (
                "maker",
                "a reserve's start record is made by the reserve the start names",
            ),
            (
                "order",
                "a reserve's start record is about the linked order whose route it starts",
            ),
            (
                "transaction",
                "a reserve's start record names the transaction the operator's question bound to the linked order, after its hand-on's effect and before that effect's result",
            ),
            (
                "publisher",
                "a reserve's start record states for the publisher the start labels it with",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReserveStart { record, .. } => alloc::vec![by_receipt(record, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, stated(t)) {
            (
                What::ReserveStart {
                    order,
                    reserve,
                    effect,
                    publisher,
                    ..
                },
                Some(s),
            ) => judge(
                true,
                &[
                    matches!(s.attribution, Attribution::Verified { .. }),
                    s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE,
                    maker_provider(s) == reserve,
                    s.about.as_ref().and_then(|a| a.order.as_ref()) == Some(order),
                    about_the_linked_order(
                        &Evidence {
                            statement: s,
                            effect,
                            operator: &e.operator.maker,
                        },
                        order,
                        h,
                    ),
                    &s.attribution.maker().party == publisher,
                ],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "reserve-start-follows-its-done-hand-on",
        spec: &["REQ-ORD-43", "REQ-ORD-40", "REQ-AUZ-4"],
        quantifier: Quantifier::Exists,
        refusal: "a reserve start follows a hand-on effect of this log whose result is done",
        fields: &[
            (
                "order",
                "a reserve start's hand-on is of the stuck order the route was handed on from",
            ),
            (
                "by",
                "a reserve start's hand-on is by the reserve the start names",
            ),
            (
                "linked_order",
                "a reserve start's hand-on is to the linked order the start starts",
            ),
            (
                "done",
                "a reserve start's hand-on has a done result, never a failed or unknown one",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReserveStart { effect, .. } => alloc::vec![by_receipt(effect, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| {
            let What::ReserveStart {
                order,
                handed_on_from,
                reserve,
                effect,
                ..
            } = &e.what
            else {
                return Match::NotTarget;
            };
            match verified(t).and_then(effect_action) {
                Some((
                    Action::ResolveStuck {
                        order: from,
                        resolution:
                            Resolution::HandOn {
                                by, linked_order, ..
                            },
                        ..
                    },
                    _,
                )) => judge(
                    true,
                    &[
                        from == handed_on_from,
                        by == reserve,
                        linked_order == order,
                        h.iter().any(|(_, x)| {
                            verified(x).is_some_and(|r| {
                                r.outcome == (Outcome::Done {})
                                    && matches!(&r.what, What::Result { effect: of } if of == effect)
                            })
                        }),
                    ],
                ),
                _ => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "reserve-start-rests-on-its-settled-into-segment",
        spec: &["REQ-ORD-40", "INV-5"],
        quantifier: Quantifier::Exists,
        refusal: "a reserve start rests on a settled segment of the stuck order's part in this log, the one that brought the value to the node",
        fields: &[
            (
                "order",
                "a reserve start's into segment is of the stuck order's part the route was handed on from",
            ),
            (
                "node",
                "a reserve start's into segment went into the node the start names",
            ),
            (
                "later",
                "no later input of the part settled or began a segment after a reserve start's into segment",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReserveStart { into, .. } => alloc::vec![by_receipt(into, 0)],
            _ => none(),
        },
        answers: |e, _, t, h| {
            let What::ReserveStart {
                handed_on_from,
                part,
                node,
                ..
            } = &e.what
            else {
                return Match::NotTarget;
            };
            let Some(settled) = verified(t)
                .and_then(input)
                .filter(|i| matches!(i.observed, Observed::SegmentSettled { .. }))
            else {
                return Match::NotTarget;
            };
            let at = position(t, h);
            let went_into = settled.subject.segment.as_ref().is_some_and(|segment| {
                h.iter().any(|(_, x)| {
                    verified(x)
                        .and_then(input)
                        .filter(|i| i.subject.order == settled.subject.order)
                        .and_then(|i| planned(i, segment.as_str()))
                        .is_some_and(|plan| {
                            matches!(&plan.to.node, crate::provider_role::NodeRef::Inner(n)
                                if n.as_str() == node.as_str())
                        })
                })
            });
            judge(
                true,
                &[
                    settled.subject.order.as_str() == handed_on_from.as_str()
                        && settled.subject.part.as_ref().map(|p| p.as_str()) == Some(part.as_str()),
                    went_into,
                    at.is_some_and(|at| {
                        !h.iter().skip(at + 1).any(|(_, x)| {
                            verified(x).and_then(input).is_some_and(|i| {
                                i.subject.order == settled.subject.order
                                    && i.subject.part == settled.subject.part
                                    && matches!(
                                        i.observed,
                                        Observed::ProviderBound {}
                                            | Observed::SegmentSettled { .. }
                                            | Observed::ReversalCompleted { .. }
                                    )
                            })
                        })
                    }),
                ],
            )
        },
    },
    Relation {
        name: "reserve-start-starts-a-handed-on-route",
        spec: &["REQ-ORD-40", "REQ-ORD-43"],
        quantifier: Quantifier::Exists,
        refusal: "a reserve start starts a route handed on in this log, from the order it names",
        fields: &[
            (
                "node",
                "a reserve start names the node every part of the route handed on starts at",
            ),
            (
                "provider",
                "a reserve start's route handed on starts, in every part, with the reserve's own segment",
            ),
        ],
        cites: |e, _| match &e.what {
            What::ReserveStart { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| {
            let What::ReserveStart {
                order,
                handed_on_from,
                reserve,
                node,
                ..
            } = &e.what
            else {
                return Match::NotTarget;
            };
            match verified(t).and_then(input) {
                Some(i) => match &i.observed {
                    Observed::RouteChosen {
                        handed_on_from: Some(from),
                        parts,
                        ..
                    } => judge(
                        i.subject.order.as_str() == order.as_str()
                            && from.as_str() == handed_on_from.as_str(),
                        &[
                            !parts.is_empty()
                                && parts.iter().all(|p| {
                                    p.segments.first().is_some_and(|s| {
                                    matches!(&s.from.node, crate::provider_role::NodeRef::Inner(n)
                                            if n.as_str() == node.as_str())
                                })
                                }),
                            parts.iter().all(|p| {
                                p.segments
                                    .first()
                                    .is_some_and(|s| s.provider.as_str() == reserve.as_str())
                            }),
                        ],
                    ),
                    _ => Match::NotTarget,
                },
                None => Match::NotTarget,
            }
        },
    },
    Relation {
        name: "one-reserve-start-per-record",
        spec: &["REQ-ORD-40", "INV-5"],
        quantifier: Quantifier::NoneOther,
        refusal: "a reserve's record proves one start: no other reserve start is of its transaction",
        fields: &[],
        // Keyed by the transaction the record names, not the record's receipt, which the same record kept again would
        // change; the same entry again is a retry.
        cites: |e, _| match &e.what {
            What::ReserveStart { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, h| match (&e.what, verified(t).map(|t| &t.what)) {
            (
                What::ReserveStart { record, .. },
                Some(other @ What::ReserveStart { record: r, .. }),
            ) => judge(
                record_transaction(record, h).is_some_and(|x| record_transaction(r, h) == Some(x))
                    && other != &e.what,
                &[],
            ),
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "one-start-per-resting-value",
        spec: &["REQ-ORD-40", "INV-5", "INV-4"],
        quantifier: Quantifier::NoneOther,
        refusal: "a settlement into a node starts at most one linked route: no other reserve start rests on the same into segment",
        fields: &[],
        // Keyed by the settled into segment's receipt: the value that one settlement placed at the node stands for
        // one linked order. The same entry again is a retry.
        cites: |e, _| match &e.what {
            What::ReserveStart { .. } => by_fields(0),
            _ => none(),
        },
        answers: |e, _, t, _| match (&e.what, verified(t).map(|t| &t.what)) {
            (What::ReserveStart { into, .. }, Some(other @ What::ReserveStart { into: i, .. })) => {
                judge(into == i && other != &e.what, &[])
            }
            _ => Match::NotTarget,
        },
    },
    Relation {
        name: "operator-command-is-the-deployment-operators",
        spec: &["REQ-AUD-10", "REQ-AUD-1"],
        quantifier: Quantifier::Exists,
        refusal: "an operator command is the deployment operator's: an operator acting for its party",
        fields: &[],
        // Read by party, as a refiling's filer is: not any actor stating the operator's role, nor anyone of another
        // role. None to point to: the command is refused where its actor isn't the deployment's operator.
        cites: |e, _| match &e.what {
            What::Command { .. }
                if !(e.who.role == Role::Operator && e.who.party == e.operator.party) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "input-not-taken-is-one-refused",
        spec: &["REQ-AUD-1", "REQ-STM-3", "REQ-STM-4"],
        quantifier: Quantifier::Exists,
        refusal: "an input recorded as not taken is one the state machine or the host refuses, for the reason it names",
        fields: &[],
        // The trace of a refused input, which no order reads; one the machine would take, or another reason than
        // its own, would be a false trace.
        cites: |e, h| match &e.what {
            What::InputNotTaken { input, reason }
                if super::standing::not_taken(h, input) != Some(*reason) =>
            {
                by_fields(0)
            }
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
    Relation {
        name: "input-is-one-the-state-machine-takes",
        spec: &["REQ-STM-3", "INV-4", "REQ-AUD-1"],
        quantifier: Quantifier::Exists,
        refusal: "a recorded input is one the state machine takes from where its order stands",
        fields: &[],
        // The log reads each order's inputs through the state machine's published rules (`standing`); one those
        // rules don't take, which `CMP-STM` would answer not applicable, would put the log and the order apart. The
        // differential oracle in `CMP-STM`'s tests holds the two to each other. Last in the table, so every other
        // row's refusal comes first.
        cites: |e, h| match input(e) {
            Some(i) if !super::standing::state_machine_takes(h, i) => by_fields(0),
            _ => none(),
        },
        answers: |_, _, _, _| Match::NotTarget,
    },
];

/// How an evidence entry answers a settled segment's or a completed reversal's citation.
fn evidence_answers(entry: &VerifiedEntry, target: &Entry) -> Match {
    let Some(i) = input(entry) else {
        return Match::NotTarget;
    };
    let cited = match &i.observed {
        Observed::SegmentSettled { evidence } | Observed::ReversalCompleted { evidence } => {
            evidence.as_str()
        }
        _ => return Match::NotTarget,
    };
    match verified(target).map(|t| &t.what) {
        Some(What::Evidence {
            evidence,
            order,
            segment,
            ..
        }) => judge(
            evidence.as_str() == cited,
            &[
                order.as_str() == i.subject.order.as_str(),
                i.subject.segment.as_ref().map(|s| s.as_str()) == Some(segment.as_str()),
            ],
        ),
        _ => Match::NotTarget,
    }
}

/// The order a permitted read of an order or one of its segments is of.
fn read_of_order(entry: &VerifiedEntry) -> Option<&Id> {
    match &entry.what {
        What::CheckRead { check } if entry.outcome == (Outcome::Permitted {}) => match &check.reads
        {
            Reads::Order { order } | Reads::OrderState { order } | Reads::Segment { order, .. } => {
                Some(order)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Where `entry` moves value on the first segment of a part's route, by the `route_chosen` plan `history` holds: the
/// part's id.
fn first_segment_part<'a>(entry: &VerifiedEntry, history: &'a History) -> Option<&'a str> {
    let Some((Action::MoveValue { order, segment, .. }, _)) = effect_action(entry) else {
        return None;
    };
    history.iter().find_map(|(_, e)| {
        let i = verified(e).and_then(input)?;
        let Observed::RouteChosen { parts, .. } = &i.observed else {
            return None;
        };
        if i.subject.order.as_str() != order.as_str() {
            return None;
        }
        parts.iter().find_map(|part| {
            let first = part.segments.first()?.segment_id.as_str();
            (first == segment.as_str()).then_some(part.part_id.as_str())
        })
    })
}

/// Where `entry` moves value on a segment of a part's route, by the `route_chosen` plan `history` holds, and that
/// segment isn't the part's first: the first segment's id.
fn first_segment_before<'a>(entry: &VerifiedEntry, history: &'a History) -> Option<&'a str> {
    let Some((Action::MoveValue { order, segment, .. }, _)) = effect_action(entry) else {
        return None;
    };
    history.iter().find_map(|(_, e)| {
        let i = verified(e).and_then(input)?;
        let Observed::RouteChosen { parts, .. } = &i.observed else {
            return None;
        };
        if i.subject.order.as_str() != order.as_str() {
            return None;
        }
        parts.iter().find_map(|part| {
            let first = part.segments.first()?.segment_id.as_str();
            let later = part
                .segments
                .iter()
                .skip(1)
                .any(|s| s.segment_id.as_str() == segment.as_str());
            later.then_some(first)
        })
    })
}

/// The part `segment` of `order` belongs to, by the plans `history` holds: a `route_chosen` part listing it, or the
/// part a `route_recalculated` or `destination_changed` gave it to.
fn part_of_segment<'a>(order: &str, segment: &str, history: &'a History) -> Option<&'a str> {
    history.iter().find_map(|(_, e)| {
        let i = verified(e).and_then(input)?;
        if i.subject.order.as_str() != order {
            return None;
        }
        match &i.observed {
            Observed::RouteChosen { parts, .. } => parts
                .iter()
                .find(|p| p.segments.iter().any(|s| s.segment_id.as_str() == segment))
                .map(|p| p.part_id.as_str()),
            Observed::RouteRecalculated { segments, .. }
            | Observed::DestinationChanged { segments, .. } => segments
                .iter()
                .any(|s| s.segment_id.as_str() == segment)
                .then(|| i.subject.part.as_ref().map(|p| p.as_str()))
                .flatten(),
            _ => None,
        }
    })
}

/// Where a stuck resolution sends the value of `part` of `order`, by the authorisation in force for the part
/// (`in_force`), whole: its destination (reserve, node and account), or its origin, the in-force origin reserve at
/// the node the part's first segment withdrew from. `None` for a hand-on, or where neither holds. No entry records
/// the origin's account, so a delivery back to the origin isn't held to one: a shape gap, named in the README.
fn resolved_to(
    order: &str,
    part: &str,
    resolution: &Resolution,
    history: &History,
) -> Option<crate::state_machine::ResolvedTo> {
    let Resolution::Deliver { to, .. } = resolution else {
        return None;
    };
    let a = in_force(order, Some(part), history)?;
    if &a.destination == to {
        return Some(crate::state_machine::ResolvedTo::Destination);
    }
    let origin_node = history
        .iter()
        .filter_map(|(_, e)| verified(e).and_then(input))
        .filter(|i| i.subject.order.as_str() == order)
        .find_map(|i| match &i.observed {
            Observed::RouteChosen { parts, .. } => parts
                .iter()
                .find(|p| p.part_id.as_str() == part)
                .and_then(|p| p.segments.first())
                .map(|s| &s.from.node),
            _ => None,
        });
    let from_origin = to.reserve == a.origin_reserve
        && origin_account_in_force(order, Some(part), history).flatten() == Some(&to.account)
        && matches!(origin_node, Some(crate::provider_role::NodeRef::Outer(n)) if n == &to.node);
    from_origin.then_some(crate::state_machine::ResolvedTo::Origin)
}

/// Whether `order` was accepted on an automatic deposit in `history`: the deposit's own acceptance, or its customer's
/// on it (`given_on_deposit`, `T-020-39`).
fn deposited(order: &str, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        matches!(&verified(e).map(|v| &v.what), Some(What::Acceptance {
            order: o,
            basis,
            ..
        }) if o.as_str() == order && basis.on_a_deposit())
    })
}

/// Whether an acceptance of `order` in `history` has a yes for `part`.
fn accepted_part(order: &str, part: &str, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        matches!(&verified(e).map(|v| &v.what), Some(What::Acceptance { order: o, yeses, .. })
            if o.as_str() == order && yeses.iter().any(|y| y.part.as_str() == part))
    })
}

/// The terms an authorisation sets: where the value goes, in what, at least what, and from which origin reserve.
fn terms(
    a: &Authorisation,
) -> (
    &Destination,
    &crate::provider_role::Denomination,
    Option<&crate::router_api::PositiveAmount>,
    &Id,
) {
    (
        &a.destination,
        &a.to_asset,
        a.floor.as_ref(),
        &a.origin_reserve,
    )
}

/// Whether the order's customer gave `a`: its requester, or one acting for it as its party, in the customer's role,
/// as the engine and Core read it.
fn by_the_customer(a: &Authorisation, history: &History) -> bool {
    a.given_by.role == Role::Customer
        && requester_of(a.order.as_str(), history).is_some_and(|r| &a.given_by.party == r)
}

/// Whether the order's payer gave `a`: one acting for the party its acceptance names as payer, in the customer's
/// role. A refund back to the origin is the payer's, so only the payer moves it (`origin_account_in_force`).
fn by_the_payer(a: &Authorisation, history: &History) -> bool {
    a.given_by.role == Role::Customer
        && history.iter().any(|(_, e)| {
            matches!(verified(e).map(|v| &v.what), Some(What::Acceptance { order, parties, .. })
                if order == &a.order && parties.payer == a.given_by.party)
        })
}

/// The origin account in force for `part` of `order` after `history`: the one the first permitted authorisation
/// covering the part names, then each later one the payer gave. Anyone else's names the one in force or is refused
/// (`only-the-payer-moves-the-origin-account`); which accounts the payer holds is policy's register, not the log's.
fn origin_account_in_force<'a>(
    order: &str,
    part: Option<&str>,
    history: &'a History,
) -> Option<Option<&'a Id>> {
    let mut current: Option<Option<&Id>> = None;
    for (_, e) in history {
        let Some(What::Authorise {
            authorisation: a, ..
        }) = permitted(e).map(|v| &v.what)
        else {
            continue;
        };
        let covers = match part {
            Some(p) => covers_part(a, p),
            None => a.parts.is_none(),
        };
        if a.order.as_str() == order && covers && (current.is_none() || by_the_payer(a, history)) {
            current = Some(a.origin_account.as_ref());
        }
    }
    current
}

/// The authorisation whose terms are in force for `part` of `order` after `history` (`None`: one naming no part,
/// for the order as a whole): the first permitted one covering it, then each later one the customer gave. Anyone
/// else's restates the terms in force and sets nothing.
fn in_force<'a>(
    order: &str,
    part: Option<&str>,
    history: &'a History,
) -> Option<&'a Authorisation> {
    let mut current: Option<&Authorisation> = None;
    for (_, e) in history {
        let Some(What::Authorise {
            authorisation: a, ..
        }) = permitted(e).map(|v| &v.what)
        else {
            continue;
        };
        let covers = match part {
            Some(p) => covers_part(a, p),
            None => a.parts.is_none(),
        };
        if a.order.as_str() == order && covers && (current.is_none() || by_the_customer(a, history))
        {
            current = Some(a);
        }
    }
    current
}

/// The parts `a` covers, as far as `history` can name them: those it names, or else every part the order's plans
/// list, or else the order as a whole.
fn covered_parts<'a>(a: &'a Authorisation, history: &'a History) -> Vec<Option<&'a str>> {
    if let Some(parts) = &a.parts {
        return parts.iter().map(|p| Some(p.as_str())).collect();
    }
    let planned: Vec<Option<&str>> = history
        .iter()
        .filter_map(|(_, e)| verified(e).and_then(input))
        .filter(|i| i.subject.order.as_str() == a.order.as_str())
        .find_map(|i| match &i.observed {
            Observed::RouteChosen { parts, .. } => {
                Some(parts.iter().map(|p| Some(p.part_id.as_str())).collect())
            }
            _ => None,
        })
        .unwrap_or_default();
    if planned.is_empty() {
        alloc::vec![None]
    } else {
        planned
    }
}

/// Whether `authorisation` covers `part`: every part where it names none.
fn covers_part(authorisation: &Authorisation, part: &str) -> bool {
    authorisation
        .parts
        .as_ref()
        .is_none_or(|parts| parts.iter().any(|p| p.as_str() == part))
}

/// The permitted confirmation of the outcome of the effect at `effect` in `history`, where one is.
fn confirmation_of<'a>(effect: &Receipt, history: &'a History) -> Option<&'a OutcomeConfirmation> {
    history.iter().find_map(|(_, e)| match &permitted(e)?.what {
        What::ConfirmOutcome { request, .. } if &request.effect == effect => Some(request),
        _ => None,
    })
}

/// Whether `history` holds the end of `order`'s wait for its customer, unaccepted (`T-020-45`).
fn wait_ended(order: &Id, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        matches!(verified(e).map(|v| &v.what), Some(What::WaitEnded { order: o, .. }) if o == order)
    })
}

/// The deposit an arrival is of: the signed transaction its notice names, the notice being its reserve's verified
/// stated entry of `history` under that commitment (`arrival-names-its-notice`, which holds it to provider-role's
/// arrival notice before any arrival citing it is admitted, so the shape isn't read again here).
fn deposit_of<'a>(arrival: &What, history: &'a History) -> Option<&'a Id> {
    let What::Arrival {
        notice: Some(notice),
        reserve,
        ..
    } = arrival
    else {
        return None;
    };
    history.iter().find_map(|(_, e)| {
        let s = stated(e).filter(|s| {
            matches!(s.attribution, Attribution::Verified { .. })
                && &s.commitment == notice
                && maker_provider(s) == reserve
        })?;
        s.about.as_ref()?.transaction.as_ref()
    })
}

/// Where in `history` the permitted `stuck_decide` with `decided`'s request and decision sits, or past its end where
/// none does yet (the decision being admitted).
fn decided_at(decided: (&Id, &Id), history: &History) -> Option<usize> {
    Some(
        history
            .iter()
            .position(|(_, x)| {
                permitted(x).is_some_and(|v| {
                    matches!(&v.what, What::StuckDecide { request, decision, .. }
                        if (&request.request, decision) == decided)
                })
            })
            .unwrap_or(history.len()),
    )
}

/// The transaction a question of Core's names, where `statement` is one: an `operation` its operator, `operator`,
/// made.
fn operator_question<'a>(statement: &'a StatedEntry, operator: &Id) -> Option<&'a Id> {
    (statement.what.statement.as_str() == crate::provider_role::OPERATION_SHAPE
        && maker_provider(statement) == operator)
        .then(|| statement.about.as_ref()?.transaction.as_ref())
        .flatten()
}

/// The transactions a decided action names: a late status's, a holding balance read's (`T-020-63`), a stuck
/// resolution's, and the one an accepted showing of fault is about.
fn action_transactions(action: &Action) -> Option<&str> {
    match action {
        Action::AskStatus { transaction, .. }
        | Action::ReadNodeRecord { transaction, .. }
        | Action::ReadHoldingBalance { transaction, .. }
        | Action::ResolveStuck { transaction, .. } => Some(transaction.as_str()),
        Action::AcceptFault { showing, .. } => Some(showing.transaction.as_str()),
        _ => None,
    }
}

/// Every transaction a verified entry names (`status-is-asked-under-a-fresh-transaction`, `T-020-36`): a decision's
/// or an effect's action ([`action_transactions`]), a stuck resolution's decide step, and a platform event or segment
/// record handed over. No other verified shape names one.
fn transactions_named(entry: &VerifiedEntry) -> Vec<&str> {
    match &entry.what {
        What::Decide { request, .. } => action_transactions(&request.action).into_iter().collect(),
        What::Effect { action, .. } => action_transactions(action).into_iter().collect(),
        What::StuckDecide { request, .. } => alloc::vec![request.transaction.as_str()],
        What::HandOver { item, .. } => alloc::vec![match item {
            HandedOver::OutboundCall { record } => record.transaction.as_str(),
            HandedOver::CrossModuleCall { call } => call.transaction.as_str(),
            HandedOver::SecretLookup { lookup, .. } => lookup.transaction.as_str(),
            HandedOver::StateRead { transaction, .. }
            | HandedOver::Limit { transaction, .. }
            | HandedOver::SecretUse { transaction, .. }
            | HandedOver::OperationUnanswered { transaction, .. }
            | HandedOver::SegmentRecord { transaction, .. } => transaction.as_str(),
        }],
        _ => Vec::new(),
    }
}

/// Whether `transaction` is a stuck resolution's in `history`: a `stuck_decide` names it.
fn resolution_transaction_in(transaction: &Id, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        matches!(verified(e).map(|v| &v.what), Some(What::StuckDecide { request, .. })
            if &request.transaction == transaction)
    })
}

/// The order `order`'s route was handed on from, where its opening `route_chosen` in `history` names one.
fn handed_on_from_of<'a>(order: &str, history: &'a History) -> Option<&'a str> {
    history.iter().find_map(|(_, e)| {
        let i = verified(e).and_then(input)?;
        match &i.observed {
            Observed::RouteChosen {
                handed_on_from: Some(from),
                ..
            } if i.subject.order.as_str() == order => Some(from.as_str()),
            _ => None,
        }
    })
}

/// Whether `segment` is the first segment of a part of `order`'s opening route in `history`.
fn first_segment_of(order: &str, segment: &str, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        verified(e).and_then(input).is_some_and(|i| {
            i.subject.order.as_str() == order
                && matches!(&i.observed, Observed::RouteChosen { parts, .. }
                    if parts.iter().any(|p| p.segments.first().is_some_and(|s| s.segment_id.as_str() == segment)))
        })
    })
}

/// A start a holding record or a reserve start gives a linked order: the order, which of the two kinds it is, and the
/// transaction its record names, where it names one.
struct Start<'a> {
    order: &'a Id,
    /// Whether it is a reserve start, rather than a holding record: the two kinds are two starts.
    is_reserve: bool,
    transaction: Option<&'a Id>,
}

/// The start `what` is, where it is a holding record or a reserve start.
fn start_of<'a>(what: &'a What, history: &'a History) -> Option<Start<'a>> {
    match what {
        What::HoldingWithdrawal { order, record, .. } => Some(Start {
            order,
            is_reserve: false,
            transaction: record_transaction(record, history),
        }),
        What::ReserveStart { order, record, .. } => Some(Start {
            order,
            is_reserve: true,
            transaction: record_transaction(record, history),
        }),
        _ => None,
    }
}

/// Whether a reserve has stated that it started the route of `linked` in `history`: a reserve start of it is kept, or the
/// reserve a hand-on effect onto it names has answered the operator's question about it, a stated result of its own
/// under the transaction that question bound to `linked`, after the effect. Its word then ties the value to `linked`,
/// and no hand-on is taken back (`REQ-ORD-43`).
fn reserve_started(linked: &str, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        matches!(verified(e).map(|v| &v.what), Some(What::ReserveStart { order, .. }) if order.as_str() == linked)
    }) || history.iter().enumerate().any(|(at, (_, e))| {
        let Some((
            Action::ResolveStuck {
                resolution:
                    Resolution::HandOn {
                        by, linked_order, ..
                    },
                ..
            },
            _,
        )) = verified(e).and_then(effect_action)
        else {
            return false;
        };
        linked_order.as_str() == linked
            && history.iter().skip(at + 1).any(|(_, x)| {
                stated(x).is_some_and(|s| {
                    s.what.statement.as_str() == crate::provider_role::RESULT_SHAPE
                        && maker_provider(s) == by
                        && s.about.as_ref().is_some_and(|a| {
                            a.order.as_ref().map(|o| o.as_str()) == Some(linked)
                                && a.segment.is_none()
                                && a.transaction.as_ref().is_some_and(|t| {
                                    binding_of(t, history).is_some_and(|(o, seg)| {
                                        o.as_str() == linked && seg.is_none()
                                    })
                                })
                        })
                })
            })
    })
}

/// The transaction the stated record at `record` names, where it names one.
fn record_transaction<'a>(record: &Receipt, history: &'a History) -> Option<&'a Id> {
    entry_at(record, history)
        .and_then(stated)?
        .about
        .as_ref()?
        .transaction
        .as_ref()
}

/// Whether another part or order than `hand_on`'s already handed on to `linked` in `history`.
fn handed_on_to_by_another(
    hand_on: &crate::state_machine::RecordedInput,
    linked: &str,
    history: &History,
) -> bool {
    history.iter().any(|(_, e)| {
        verified(e).and_then(input).is_some_and(|earlier| {
            matches!(&earlier.observed, Observed::HandedOn { linked_order, .. } if linked_order.as_str() == linked)
                && (earlier.subject.order != hand_on.subject.order
                    || earlier.subject.part != hand_on.subject.part)
        })
    })
}

/// Whether `order` is closed in `history` by a hand-on taken back: a `hand_on_taken_back` names it as the linked
/// order, refused, so it never opens.
fn taken_back(order: &str, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        matches!(verified(e).and_then(input).map(|i| &i.observed),
            Some(Observed::HandOnTakenBack { linked_order }) if linked_order.as_str() == order)
    })
}

/// Whether `order` is opened in `history`: a `route_chosen` of it is recorded.
fn opened(order: &str, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        verified(e).and_then(input).is_some_and(|i| {
            i.subject.order.as_str() == order && matches!(i.observed, Observed::RouteChosen { .. })
        })
    })
}

/// A stuck resolution's order, transaction and decision, where `entry` is one: a `stuck_decide`, or a
/// `resolve_stuck` effect, by the decision it carries out.
fn resolution_transaction(entry: &VerifiedEntry) -> Option<(&Id, &Id, (&Id, &Id))> {
    match &entry.what {
        What::StuckDecide {
            request, decision, ..
        } => Some((
            &request.order,
            &request.transaction,
            (&request.request, decision),
        )),
        What::Effect {
            action:
                Action::ResolveStuck {
                    order,
                    carries_out,
                    transaction,
                    ..
                },
            ..
        } => Some((
            order,
            transaction,
            (&carries_out.request, &carries_out.decision),
        )),
        _ => None,
    }
}

/// Each `resolve_stuck` effect of `order` in `history` whose decide step names `part`: the transaction it goes under
/// and the provider its resolution names to move the value.
fn part_resolutions<'a>(order: &Id, part: &Id, history: &'a History) -> Vec<(&'a Id, &'a Id)> {
    history
        .iter()
        .filter_map(|(_, e)| match verified(e).and_then(effect_action)?.0 {
            Action::ResolveStuck {
                order: o,
                carries_out,
                resolution: Resolution::Deliver { by, .. } | Resolution::HandOn { by, .. },
                transaction,
            } if o == order
                && decided_part(o.as_str(), carries_out, history) == Some(part.as_str()) =>
            {
                Some((transaction, by))
            }
            _ => None,
        })
        .collect()
}

/// The receipt `entry` holds in `history`.
fn receipt_of<'a>(entry: &Entry, history: &'a History) -> Option<&'a Receipt> {
    position(entry, history).map(|at| &history[at].0)
}

/// Whether `history` holds a permitted decline of the report at `report`, other than `but`.
fn declined(report: &Receipt, but: Option<&What>, history: &History) -> bool {
    history.iter().any(|(_, e)| {
        permitted(e).is_some_and(|d| {
            matches!(&d.what, What::DeclineOutcome { request, .. } if &request.report == report)
                && but != Some(&d.what)
        })
    })
}

/// The plan's segment `segment` in `input`, where it is a plan that lists it: a route chosen, recalculated or
/// changed.
fn planned<'a>(
    input: &'a crate::state_machine::RecordedInput,
    segment: &str,
) -> Option<&'a crate::state_machine::SegmentPlan> {
    match &input.observed {
        Observed::RouteChosen { parts, .. } => parts
            .iter()
            .flat_map(|p| p.segments.iter())
            .find(|s| s.segment_id.as_str() == segment),
        Observed::RouteRecalculated { segments, .. }
        | Observed::DestinationChanged { segments, .. } => {
            segments.iter().find(|s| s.segment_id.as_str() == segment)
        }
        _ => None,
    }
}

/// The entry of `history` at `receipt`, where one is.
fn entry_at<'a>(receipt: &Receipt, history: &'a History) -> Option<&'a Entry> {
    history.iter().find(|(r, _)| r == receipt).map(|(_, e)| e)
}

/// Whether the effect `entry` of `history` has an `unanswered` result: its outcome unknown.
fn unanswered(entry: &Entry, history: &History) -> bool {
    position(entry, history).is_some_and(|at| {
        let at = &history[at].0;
        history.iter().any(|(_, x)| {
            verified(x).is_some_and(|r| {
                matches!(&r.what, What::Result { effect } if effect == at)
                    && r.outcome == (Outcome::Unanswered {})
            })
        })
    })
}

/// Whether the effect `entry` of `history` has a `failed` result: it moved nothing.
fn failed(entry: &Entry, history: &History) -> bool {
    position(entry, history).is_some_and(|at| {
        let at = &history[at].0;
        history.iter().any(|(_, x)| {
            verified(x).is_some_and(|r| {
                matches!(&r.what, What::Result { effect } if effect == at)
                    && r.outcome == (Outcome::Failed {})
            })
        })
    })
}

/// Whether the effect `entry` of `history` is settled: it has a final result, `done` or `failed`, or a permitted
/// confirmation of its outcome.
fn settled(entry: &Entry, history: &History) -> bool {
    position(entry, history).is_some_and(|at| {
        let at = &history[at].0;
        confirmation_of(at, history).is_some()
            || history.iter().any(|(_, x)| {
                verified(x).is_some_and(|r| {
                    matches!(&r.what, What::Result { effect } if effect == at)
                        && matches!(r.outcome, Outcome::Done {} | Outcome::Failed {})
                })
            })
    })
}

/// The order a move of value moves, and its part, where the log names it: a `move_value`'s by its segment, a
/// `resolve_stuck`'s by the decide step it carries out.
fn moved_part<'a>(
    effect: &'a VerifiedEntry,
    history: &'a History,
) -> Option<(&'a Id, Option<&'a str>)> {
    match effect_action(effect)?.0 {
        Action::MoveValue { order, segment, .. } => Some((
            order,
            part_of_segment(order.as_str(), segment.as_str(), history),
        )),
        Action::ResolveStuck {
            order, carries_out, ..
        } => Some((order, decided_part(order.as_str(), carries_out, history))),
        _ => None,
    }
}

/// Whether `reporter` is the move `effect`'s own mover: for a `move_value`, the actor its permitted `decide` step
/// was for, or one of that actor's accountable party; for a `resolve_stuck`, its permitted `stuck_move`'s mover.
fn moved_by(effect: &VerifiedEntry, reporter: &Actor, history: &History) -> bool {
    let Some((action, permit)) = effect_action(effect) else {
        return false;
    };
    match action {
        Action::MoveValue { .. } => entry_at(permit.receipt(), history)
            .and_then(permitted)
            .is_some_and(|d| match &d.what {
                What::Decide { request, .. } => {
                    &request.caller == reporter || request.caller.party == reporter.party
                }
                _ => false,
            }),
        Action::ResolveStuck { carries_out, .. } => history.iter().any(|(_, x)| {
            permitted(x).is_some_and(|m| {
                matches!(&m.what, What::StuckMove { request: m, .. }
                    if m.carries_out == *carries_out && &m.mover == reporter)
            })
        }),
        _ => false,
    }
}

/// Whether a confirmation rests on its report's own evidence as a segment's done may (`outcome-confirmation-rests-on-its-report`,
/// `REQ-AUZ-4`): a `done`, citing the very statement the report named, where the effect is a `move_value` of the
/// report's order and the statement is a verified result, made by that move's provider, about that segment. It rests on
/// one maker's word, so the confirmer is neither that provider (`acts`) nor of the party that makes its statement, as
/// Core refuses a confirmer that is the segment's provider or of its publisher's party. A maker the deployment's
/// operator publishes is labelled `operator` on the log (Core's `presenter`), while Core compares the confirmer with
/// the operator's own party (`actors.operator.party`), which may be another: for such a maker the confirmer is not of
/// `operator_party` either. Old logs keep the label; the row reads both. Two smaller differences remain, and in each
/// the stricter side wins, so nothing Core refuses is admitted: with no publisher, the row still refuses the maker's
/// own party (its label is the provider itself), which Core doesn't compare; and the label is fixed when the
/// statement is appended, while Core reads the publisher when it confirms. Core holds the rest before it asks policy:
/// grade 1, the movement into the registered account of the node the route pays into.
fn on_the_moving_providers_own_result(
    request: &OutcomeConfirmation,
    report: &OutcomeReport,
    statement: Option<&StatedEntry>,
    operator_party: &Id,
    history: &History,
) -> bool {
    let Some(statement) = statement else {
        return false;
    };
    let moved = entry_at(&request.effect, history)
        .and_then(verified)
        .and_then(effect_action)
        .map(|(action, _)| action);
    let Some(Action::MoveValue {
        order,
        segment,
        provider,
        ..
    }) = moved
    else {
        return false;
    };
    request.outcome == MoveOutcome::Done
        && request.confirmed_with == report.evidence
        && order == &request.order
        && matches!(statement.attribution, Attribution::Verified { .. })
        && statement.what.statement.as_str() == crate::provider_role::RESULT_SHAPE
        && maker_provider(statement) == provider
        && request.confirmer.acts != *provider
        && request.confirmer.party != statement.attribution.maker().party
        && (statement.attribution.maker().party.as_str() != "operator"
            || request.confirmer.party != *operator_party)
        && about_the_segment(statement, order, segment, history)
}

/// Whether a report of a stuck resolution rests on the moving provider's own statement, the one its resolution's `by`
/// names (`REQ-ORD-1`): the holding account's for a hand-on (`T-020-26`), the deliverer's for a `deliver` (`T-020-30`).
/// A mover could otherwise report the failure of a move on an unrelated maker's word, and have it confirmed on the
/// provider's own, and a new decision would follow (`THR-70`). A confirmation or a decline needs another maker's party
/// than the report's (`outcome-confirmation-rests-on-its-report`), a segment's done on its report's own evidence aside,
/// which that row holds to the moving provider's own result; so it reads no maker beyond the row's own, and neither does
/// a report of a `move_value`.
fn holders_own(citing: &VerifiedEntry, moved: Option<&Entry>, statement: &StatedEntry) -> bool {
    if !matches!(citing.what, What::ReportOutcome { .. }) {
        return true;
    }
    match moved
        .and_then(verified)
        .and_then(effect_action)
        .map(|(a, _)| a)
    {
        // A report rests on the word of the provider the resolution names to move the value: the holding account's
        // for a hand-on (`T-020-26`), the moving provider's for a deliver (`T-020-30`), so no mover reports an
        // outcome on an unrelated maker's word and has it confirmed on the provider's own.
        Some(Action::ResolveStuck {
            resolution: Resolution::HandOn { by, .. } | Resolution::Deliver { by, .. },
            ..
        }) => maker_provider(statement) == by,
        _ => true,
    }
}

/// The orders `order` is joined to by hand-ons in `history`, itself first: the orders it handed value on to and the
/// ones it was handed on from, by the hand-on inputs, the stuck resolutions (their effects, and the decide steps
/// policy permitted), the holding accounts' records and the routes handed on, each way, and theirs in turn
/// (`T-020-39`).
fn linked_orders<'a>(order: &'a str, history: &'a History) -> Vec<&'a str> {
    let mut orders: Vec<&str> = alloc::vec![order];
    // Each pair of orders a hand-on joins, read from what this log recorded.
    let pairs: Vec<(&str, &str)> = history
        .iter()
        .filter_map(|(_, e)| verified(e))
        .flat_map(|v| {
            let mut out: Vec<(&str, &str)> = Vec::new();
            if let Some(i) = input(v) {
                match &i.observed {
                    Observed::HandedOn { linked_order, .. } => {
                        out.push((i.subject.order.as_str(), linked_order.as_str()))
                    }
                    Observed::RouteChosen {
                        handed_on_from: Some(from),
                        ..
                    } => out.push((from.as_str(), i.subject.order.as_str())),
                    _ => {}
                }
            }
            match &v.what {
                What::HoldingWithdrawal {
                    order,
                    handed_on_from,
                    ..
                }
                | What::ReserveStart {
                    order,
                    handed_on_from,
                    ..
                } => out.push((handed_on_from.as_str(), order.as_str())),
                What::Effect {
                    action:
                        Action::ResolveStuck {
                            order,
                            resolution: Resolution::HandOn { linked_order, .. },
                            ..
                        },
                    ..
                } => out.push((order.as_str(), linked_order.as_str())),
                // A decide step joins the orders only where policy permitted it: a refused one decided nothing
                // (the review of `27b0f6b9`).
                What::StuckDecide { request, .. } if v.outcome == (Outcome::Permitted {}) => {
                    if let Resolution::HandOn { linked_order, .. } = &request.resolution {
                        out.push((request.order.as_str(), linked_order.as_str()));
                    }
                }
                _ => {}
            }
            out
        })
        .collect();
    let mut grew = true;
    while grew {
        grew = false;
        for (from, to) in &pairs {
            for (a, b) in [(from, to), (to, from)] {
                if orders.contains(a) && !orders.contains(b) {
                    orders.push(b);
                    grew = true;
                }
            }
        }
    }
    orders
}

/// The segments of a route `observed` gives its order: a chosen route's, a recalculated one's, or one whose destination
/// changed; none for any other input.
pub(crate) fn route_segments(observed: &Observed) -> Vec<&crate::state_machine::SegmentPlan> {
    match observed {
        Observed::RouteChosen { parts, .. } => {
            parts.iter().flat_map(|p| p.segments.iter()).collect()
        }
        Observed::RouteRecalculated { segments, .. }
        | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
        _ => Vec::new(),
    }
}

/// The `held_at` of the permitted decide step of `order` that `carries_out` names, where it records one.
fn held_at_of<'a>(order: &Id, carries_out: &Decided, history: &'a History) -> Option<&'a Id> {
    history
        .iter()
        .filter_map(|(_, e)| permitted(e))
        .find_map(|v| match &v.what {
            What::StuckDecide {
                request,
                decision,
                held_at,
            } if &request.order == order
                && request.request == carries_out.request
                && *decision == carries_out.decision =>
            {
                held_at.as_ref()
            }
            _ => None,
        })
}

/// Whether `statement` is made by a party `order` involves (`confirmer-evidence-party`, `T-020-39`): its maker is a
/// provider of a segment on any route this log gave the order or an order a hand-on joins it to, the first chosen,
/// a recalculated or a changed destination's alike, or the one a move of its went to; or the holder of a holding
/// account its value rested at (the reserve its value arrived at, the holder a route handed on starts from, and a
/// permitted stuck resolution's mover only where it is one of those, or the decide step records where the register of
/// holding accounts placed it, `held_at`, `T-021-16`); or the party it states for is the publisher of a private node one of those
/// routes crossed, as this log binds the node to it (`private_node_of`). An outside provider's word, however
/// verified, is no evidence about the order. No customer signs a statement.
fn party_to_the_order(statement: &StatedEntry, order: &Id, history: &History) -> bool {
    let maker = maker_provider(statement);
    let party = &statement.attribution.maker().party;
    let orders = linked_orders(order.as_str(), history);
    let ours = |o: &Id| orders.contains(&o.as_str());
    let mut nodes: Vec<&str> = Vec::new();
    let involved = history.iter().filter_map(|(_, e)| verified(e)).any(|v| {
        if let Some(i) = input(v).filter(|i| orders.contains(&i.subject.order.as_str())) {
            let plan: Vec<&crate::state_machine::SegmentPlan> = match &i.observed {
                Observed::RouteChosen { parts, .. } => {
                    parts.iter().flat_map(|p| p.segments.iter()).collect()
                }
                Observed::RouteRecalculated { segments, .. }
                | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
                _ => Vec::new(),
            };
            for s in &plan {
                for end in [&s.from.node, &s.to.node] {
                    if let crate::provider_role::NodeRef::Inner(node) = end {
                        nodes.push(node.as_str());
                    }
                }
            }
            if plan.iter().any(|s| s.provider.as_str() == maker.as_str()) {
                return true;
            }
        }
        match &v.what {
            What::Effect {
                action: Action::MoveValue {
                    order: o, provider, ..
                },
                ..
            } => ours(o) && provider == maker,
            // A resolution's mover, and a permitted decide step's (a refused one names no one, the review of
            // `27b0f6b9`), only where it is a holder the order involves by the log's other entries, or the decide step
            // records `held_at` (`T-021-16`, R-MOVER): naming a provider a mover never makes it a party.
            What::Effect {
                action:
                    Action::ResolveStuck {
                        order: o,
                        carries_out,
                        resolution: Resolution::Deliver { by, .. } | Resolution::HandOn { by, .. },
                        ..
                    },
                ..
            } => {
                ours(o)
                    && by == maker
                    && (holder_of_the_order(o, by, history)
                        || held_at_of(o, carries_out, history).is_some())
            }
            What::StuckDecide {
                request, held_at, ..
            } if v.outcome == (Outcome::Permitted {}) => {
                ours(&request.order)
                    && matches!(&request.resolution,
                        Resolution::Deliver { by, .. } | Resolution::HandOn { by, .. } if by == maker
                            && (holder_of_the_order(&request.order, by, history) || held_at.is_some()))
            }
            What::Arrival {
                reserve,
                order: Some(o),
                ..
            } => ours(o) && reserve == maker,
            What::HoldingWithdrawal {
                order: o,
                handed_on_from,
                holder,
                publisher,
                ..
            } => {
                (ours(o) || ours(handed_on_from))
                    && (holder == maker || publisher.as_ref() == Some(party))
            }
            What::ReserveStart {
                order: o,
                handed_on_from,
                reserve,
                publisher,
                ..
            } => (ours(o) || ours(handed_on_from)) && (reserve == maker || publisher == party),
            _ => false,
        }
    });
    involved
        || nodes.iter().any(|node| {
            orders
                .iter()
                .any(|o| private_node_of(o, node, party, history))
        })
}

/// The evidence an outcome's report, confirmation or decline cites, and what it is cited for.
struct Evidence<'a> {
    statement: &'a StatedEntry,
    /// The receipt of the effect whose outcome it speaks of.
    effect: &'a Receipt,
    /// The deployment operator's maker.
    operator: &'a Id,
}

/// Whether `evidence` is about the move `effect` moved: a `move_value`'s segment itself, through that segment's
/// transaction; a stuck resolution's own transaction, the one its decide step named and its effect goes under, a
/// planless part's too; and, for a hand-on, the withdrawal the holding account ran for the linked order, under its own
/// transaction (`T-020-26`).
fn evidence_about(evidence: &Evidence<'_>, effect: &VerifiedEntry, history: &History) -> bool {
    let statement = evidence.statement;
    match effect_action(effect).map(|(a, _)| a) {
        Some(Action::MoveValue { order, segment, .. }) => {
            about_the_segment(statement, order, segment, history)
        }
        Some(Action::ResolveStuck {
            order,
            transaction,
            resolution,
            ..
        }) => {
            about_the_resolution(statement, order, transaction, history)
                // A hand-on is moved by the holding account's own withdrawal for the linked order, under the
                // wallet's own transaction, which the operator's own question, appended after this effect and before
                // its result, bound to the linked order.
                || matches!(resolution, Resolution::HandOn { linked_order, .. }
                    if about_the_linked_order(evidence, linked_order, history))
        }
        _ => false,
    }
}

/// Whether `evidence` is about the linked order a hand-on's decision named, through the transaction of this effect's
/// own withdrawal: the transaction is first bound to that order and to no segment (`binding_of`), by the operator's
/// own `operation` question appended after the effect and before the effect's result. A transaction an earlier
/// effect's question bound is that effect's, so a late answer of a withdrawal the log holds failed is no evidence of
/// another's.
fn about_the_linked_order(evidence: &Evidence<'_>, linked: &Id, history: &History) -> bool {
    let Some(about) = &evidence.statement.about else {
        return false;
    };
    let Some(transaction) = &about.transaction else {
        return false;
    };
    if about.order.as_ref() != Some(linked)
        || about.segment.is_some()
        || binding_of(transaction, history)
            .is_none_or(|(order, segment)| order != linked || segment.is_some())
    {
        return false;
    }
    let Some(effect_at) = history.iter().position(|(r, _)| r == evidence.effect) else {
        return false;
    };
    let result_at = history.iter().position(|(_, x)| {
        verified(x).is_some_and(
            |r| matches!(&r.what, What::Result { effect } if effect == evidence.effect),
        )
    });
    let Some(bound_at) = history.iter().position(|(_, x)| {
        stated(x)
            .and_then(order_transaction)
            .is_some_and(|(_, t)| t == transaction)
    }) else {
        return false;
    };
    let question = stated(&history[bound_at].1).is_some_and(|q| {
        q.what.statement.as_str() == crate::provider_role::OPERATION_SHAPE
            && maker_provider(q) == evidence.operator
    });
    question && bound_at > effect_at && result_at.is_none_or(|r| bound_at < r)
}

/// Whether `statement` is about a stuck resolution of `order` through its own `transaction`: it names the order and
/// that transaction, no segment, and the transaction is first bound to this order and to no segment
/// (`binding_of`).
fn about_the_resolution(
    statement: &StatedEntry,
    order: &Id,
    transaction: &Id,
    history: &History,
) -> bool {
    let Some(about) = &statement.about else {
        return false;
    };
    about.order.as_ref() == Some(order)
        && about.transaction.as_ref() == Some(transaction)
        && about.segment.is_none()
        && binding_of(transaction, history) == Some((order, None))
}

/// Whether `statement` is about `segment` of `order` itself: it names the order and a transaction first bound to that
/// segment of that order (`binding_of`), and, where it names a segment, that one.
fn about_the_segment(statement: &StatedEntry, order: &Id, segment: &Id, history: &History) -> bool {
    let Some(about) = &statement.about else {
        return false;
    };
    about.order.as_ref() == Some(order)
        && about.segment.as_ref().is_none_or(|named| named == segment)
        && about
            .transaction
            .as_ref()
            .and_then(|t| binding_of(t, history))
            .is_some_and(|(o, s)| o == order && s == Some(segment))
}

/// The index of `entry` in `history`: the candidates a row answers are `history`'s own entries.
fn position(entry: &Entry, history: &History) -> Option<usize> {
    history.iter().position(|(_, e)| core::ptr::eq(e, entry))
}

/// What a part row cites a part by: an input about the part, or a move on one of its segments.
enum PartCited<'a> {
    Move(&'a str, &'a str),
}

impl<'a> PartCited<'a> {
    /// The order and part, a move's by the plans `history` holds.
    fn resolve(self, history: &'a History) -> Option<(&'a str, &'a str)> {
        match self {
            PartCited::Move(order, segment) => {
                part_of_segment(order, segment, history).map(|part| (order, part))
            }
        }
    }
}

/// The part `entry` moves value on, where it is a value-moving effect.
fn part_cited(entry: &VerifiedEntry) -> Option<PartCited<'_>> {
    match effect_action(entry) {
        Some((Action::MoveValue { order, segment, .. }, _)) => {
            Some(PartCited::Move(order.as_str(), segment.as_str()))
        }
        _ => None,
    }
}

/// `Holds` where `target` is the entry that put `part` of `order` where it stands, and `stands` accepts it.
fn standing_at(
    order: &str,
    part: &str,
    target: &Entry,
    history: &History,
    stands: impl Fn(&super::standing::Standing) -> bool,
) -> Match {
    let Some(at) = position(target, history) else {
        return Match::NotTarget;
    };
    let candidate = verified(target).is_some_and(|t| {
        input(t).is_some_and(|i| i.subject.order.as_str() == order)
            || matches!(t.what, What::Result { .. })
    });
    if !candidate {
        return Match::NotTarget;
    }
    match standing(order, part, history) {
        Some(s) => judge(s.since == at && stands(&s), &[]),
        None => Match::NotTarget,
    }
}

/// The order and part a `stuck_declared` input of `dispute` declares stuck, where `entry` is one.
fn disputed_part(entry: &VerifiedEntry) -> Option<(&str, &str)> {
    input(entry)
        .filter(|i| {
            matches!(
                i.observed,
                Observed::StuckDeclared {
                    reason: crate::state_machine::StuckReason::Dispute
                }
            )
        })
        .and_then(|i| Some((i.subject.order.as_str(), i.subject.part.as_ref()?.as_str())))
}

/// The order an `end_requested` input ends, where `entry` is one.
fn ended_on_request(entry: &VerifiedEntry) -> Option<&str> {
    input(entry)
        .filter(|i| matches!(i.observed, Observed::EndRequested {}))
        .map(|i| i.subject.order.as_str())
}

/// Every part of `order` its plans in `history` name.
fn order_parts<'a>(order: &str, history: &'a History) -> Vec<&'a str> {
    let mut parts: Vec<&str> = Vec::new();
    for i in history
        .iter()
        .filter_map(|(_, e)| verified(e).and_then(input))
    {
        if i.subject.order.as_str() != order {
            continue;
        }
        if let Observed::RouteChosen { parts: plan, .. } = &i.observed {
            for p in plan {
                if !parts.contains(&p.part_id.as_str()) {
                    parts.push(p.part_id.as_str());
                }
            }
        }
    }
    parts
}

/// The part `entry` would move value from where it sits, where it is one that waits for value in motion: a
/// `route_recalculated`, `destination_changed`, `waiting_at_floor` or `handed_on` of the part, a stuck decision
/// for it, or its resolution's effect.
fn motion_subject<'a>(
    entry: &'a VerifiedEntry,
    history: &'a History,
) -> Option<(&'a str, &'a str)> {
    match &entry.what {
        What::StuckDecide { request, .. } => Some((request.order.as_str(), request.part.as_str())),
        What::Effect {
            action: Action::ResolveStuck {
                order, carries_out, ..
            },
            ..
        } => decided_part(order.as_str(), carries_out, history).map(|p| (order.as_str(), p)),
        _ => {
            let i = input(entry)?;
            let part = i.subject.part.as_ref()?.as_str();
            // A start undone on a part still open fails it, so it waits for value in motion as a restart does.
            let undoes_its_start = matches!(i.observed, Observed::ReversalCompleted { .. })
                && standing(i.subject.order.as_str(), part, history)
                    .is_some_and(|s| crate::state_machine::rules::undoes_an_open_part(&s.part, i));
            (matches!(
                i.observed,
                Observed::RouteRecalculated { .. }
                    | Observed::DestinationChanged { .. }
                    | Observed::WaitingAtFloor {}
                    | Observed::HandedOn { .. }
            ) || undoes_its_start)
                .then_some(())?;
            Some((i.subject.order.as_str(), part))
        }
    }
}

/// Whether `target` moves value of `part` of `order` and is still in motion (`INV-4`, `REQ-ORD-2`): a
/// `move_value` on a segment of the part until its segment settles, is reversed or fails as a deposit; a
/// `resolve_stuck` for the part until its `stuck_resolved` (a delivery) or `handed_on` (a hand-on) is recorded.
/// Either stops with a `failed` result: it never moved. A `done` result alone releases nothing.
fn in_motion(order: &str, part: &str, target: &Entry, history: &History) -> Match {
    let Some(t) = verified(target) else {
        return Match::NotTarget;
    };
    match &t.what {
        What::Effect {
            action: Action::MoveValue {
                order: o, segment, ..
            },
            ..
        } if o.as_str() == order
            && part_of_segment(order, segment.as_str(), history) == Some(part) =>
        {
            let settled = position(target, history)
                .is_some_and(|at| confirmation_of(&history[at].0, history).is_some());
            match standing(order, part, history) {
                // A failed result releases the value only where the segment owes no reversal: a failed exchange's
                // value sits with its provider, disputed, until the reversal completes.
                Some(s) => judge(
                    !s.released(segment.as_str())
                        && !(result_failed(t, history) && !s.reversal_owed(segment.as_str()))
                        && !settled,
                    &[],
                ),
                None => Match::NotTarget,
            }
        }
        What::Effect {
            action:
                Action::ResolveStuck {
                    order: o,
                    carries_out,
                    resolution,
                    ..
                },
            ..
        } if o.as_str() == order && decided_part(order, carries_out, history) == Some(part) => {
            let ended = position(target, history).is_some_and(|at| {
                history[at + 1..].iter().any(|(_, later)| {
                    verified(later).and_then(input).is_some_and(|i| {
                        i.subject.order.as_str() == order
                            && i.subject.part.as_ref().is_some_and(|p| p.as_str() == part)
                            && match resolution {
                                Resolution::Deliver { .. } => {
                                    matches!(i.observed, Observed::StuckResolved { .. })
                                }
                                Resolution::HandOn { .. } => {
                                    matches!(i.observed, Observed::HandedOn { .. })
                                }
                            }
                    })
                })
            });
            let settled = position(target, history)
                .is_some_and(|at| confirmation_of(&history[at].0, history).is_some());
            judge(!ended && !result_failed(t, history) && !settled, &[])
        }
        _ => Match::NotTarget,
    }
}

/// Whether the effect `effect` has a `done` result in `history`.
fn result_done(effect: &VerifiedEntry, history: &History) -> bool {
    let Some((at, _)) = history.iter().find(|(_, e)| verified(e) == Some(effect)) else {
        return false;
    };
    history.iter().any(|(_, e)| {
        verified(e).is_some_and(|r| {
            matches!(&r.what, What::Result { effect } if effect == at)
                && r.outcome == (Outcome::Done {})
        })
    })
}

/// Whether the effect `effect` has a `failed` result in `history`.
fn result_failed(effect: &VerifiedEntry, history: &History) -> bool {
    let Some((at, _)) = history.iter().find(|(_, e)| verified(e) == Some(effect)) else {
        return false;
    };
    history.iter().any(|(_, e)| {
        verified(e).is_some_and(|r| {
            matches!(&r.what, What::Result { effect } if effect == at)
                && r.outcome == (Outcome::Failed {})
        })
    })
}

/// Where `segment` of `order` starts from, by the first plan in `history` that lists it: a `route_chosen`, a
/// `route_recalculated` or a `destination_changed`.
fn planned_start<'a>(
    order: &str,
    segment: &str,
    history: &'a History,
) -> Option<&'a crate::state_machine::Endpoint> {
    history.iter().find_map(|(_, e)| {
        let i = verified(e).and_then(input)?;
        if i.subject.order.as_str() != order {
            return None;
        }
        let plan: alloc::vec::Vec<&crate::state_machine::SegmentPlan> = match &i.observed {
            Observed::RouteChosen { parts, .. } => parts.iter().flat_map(|p| &p.segments).collect(),
            Observed::RouteRecalculated { segments, .. }
            | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
            _ => return None,
        };
        plan.into_iter()
            .find(|s| s.segment_id.as_str() == segment)
            .map(|s| &s.from)
    })
}

/// Whether `segment` of `order` is a route handed on's first move: the order's `route_chosen` names `handed_on_from`,
/// the segment starts at an inner node no segment of the order's plans delivered to, and is no withdrawal, so its
/// value came from the holding account at that node (`REQ-ORD-16`, `REQ-ORD-43`, `T-020-57`).
fn handed_on_first_move(order: &str, segment: &str, history: &History) -> bool {
    let inputs = || {
        history
            .iter()
            .filter_map(|(_, e)| verified(e).and_then(input))
            .filter(|i| i.subject.order.as_str() == order)
    };
    let handed_on = inputs().any(|i| {
        matches!(
            &i.observed,
            Observed::RouteChosen {
                handed_on_from: Some(_),
                ..
            }
        )
    });
    let plans: alloc::vec::Vec<&crate::state_machine::SegmentPlan> = inputs()
        .flat_map(|i| match &i.observed {
            Observed::RouteChosen { parts, .. } => parts
                .iter()
                .flat_map(|p| p.segments.iter())
                .collect::<alloc::vec::Vec<_>>(),
            Observed::RouteRecalculated { segments, .. }
            | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
            _ => alloc::vec::Vec::new(),
        })
        .collect();
    let Some(this) = plans.iter().find(|s| s.segment_id.as_str() == segment) else {
        return false;
    };
    handed_on
        && this.kind != crate::state_machine::OperationKind::Withdrawal
        && matches!(this.from.node, crate::provider_role::NodeRef::Inner(_))
        && !plans
            .iter()
            .any(|s| s.segment_id.as_str() != segment && s.to == this.from)
}

/// Where `segment` of `order` ends, by the first plan in `history` that lists it: a `route_chosen`, a
/// `route_recalculated` or a `destination_changed`.
fn planned_end<'a>(
    order: &str,
    segment: &str,
    history: &'a History,
) -> Option<&'a crate::state_machine::Endpoint> {
    history.iter().find_map(|(_, e)| {
        let i = verified(e).and_then(input)?;
        if i.subject.order.as_str() != order {
            return None;
        }
        let plan: alloc::vec::Vec<&crate::state_machine::SegmentPlan> = match &i.observed {
            Observed::RouteChosen { parts, .. } => parts.iter().flat_map(|p| &p.segments).collect(),
            Observed::RouteRecalculated { segments, .. }
            | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
            _ => return None,
        };
        plan.into_iter()
            .find(|s| s.segment_id.as_str() == segment)
            .map(|s| &s.to)
    })
}

/// Whether a permission's `scope` covers `reads`: the trail covers every order, order state and segment, an order
/// its state and its segments, and anything else only itself.
pub fn covers(scope: &Reads, reads: &Reads) -> bool {
    match (scope, reads) {
        (
            Reads::Trail {},
            Reads::Trail {}
            | Reads::Order { .. }
            | Reads::OrderState { .. }
            | Reads::Segment { .. },
        ) => true,
        (Reads::Order { order }, Reads::Order { order: o })
        | (Reads::Order { order }, Reads::OrderState { order: o })
        | (Reads::Order { order }, Reads::Segment { order: o, .. }) => order == o,
        _ => scope == reads,
    }
}

/// How an evidence entry answers a completed reversal: as [`evidence_answers`], and its `whose` another party's than
/// the failed segment's provider, unless it is the origin reserve's, labelled its word (`REQ-ORD-3`, ADR-0008).
fn reversal_answers(entry: &VerifiedEntry, target: &Entry, history: &History) -> Match {
    let found = evidence_answers(entry, target);
    if found == Match::NotTarget {
        return found;
    }
    let (
        Some(i),
        Some(What::Evidence {
            whose,
            grade,
            rests_on,
            publisher,
            ..
        }),
    ) = (input(entry), verified(target).map(|t| &t.what))
    else {
        return Match::NotTarget;
    };
    // Whose word it is: the maker of a verified statement it rests on, never a name it gives itself.
    let made = rests_on.iter().any(|r| {
        entry_at(r, history).and_then(stated).is_some_and(|s| {
            matches!(s.attribution, Attribution::Verified { .. }) && maker_provider(s) == whose
        })
    });
    // The value is shown back where the segment took it from: the reserve at its from-node says so.
    let reserve = i
        .subject
        .segment
        .as_ref()
        .and_then(|segment| reserve_at_from(i.subject.order.as_str(), segment.as_str(), history))
        .is_some_and(|r| r == whose.as_str());
    let moved = history
        .iter()
        .find_map(|(_, e)| match verified(e).and_then(effect_action) {
            Some((
                Action::MoveValue {
                    order,
                    segment,
                    provider,
                    ..
                },
                _,
            )) if order.as_str() == i.subject.order.as_str()
                && i.subject.segment.as_ref().map(|s| s.as_str()) == Some(segment.as_str()) =>
            {
                Some(provider)
            }
            _ => None,
        });
    // Inside a private node, its publisher's word counts, labelled as such: a statement by `whose` stating for
    // the publisher the label names, graded a statement.
    let labelled = publisher.as_ref().is_some_and(|p| {
        *grade == EvidenceGrade::Statement
            && rests_on.iter().any(|r| {
                entry_at(r, history).and_then(stated).is_some_and(|s| {
                    matches!(s.attribution, Attribution::Verified { .. })
                        && maker_provider(s) == whose
                        && &s.attribution.maker().party == p
                })
            })
    });
    // And only where the log binds the segment's from-node as private, and the publisher as that node's: a replay of
    // the order naming the node, or evidence of the order whose public movement names it, resting on a verified
    // statement stating for the publisher. A label alone binds nothing.
    let bound = publisher.as_ref().is_some_and(|p| {
        i.subject.segment.as_ref().is_some_and(|segment| {
            from_node_of(i.subject.order.as_str(), segment.as_str(), history)
                .is_some_and(|node| private_node_of(i.subject.order.as_str(), node, p, history))
        })
    });
    let labelled = labelled && bound;
    // Where the failed provider is the reserve at the segment's from-node, its own statement counts, labelled its
    // word: at the first node that is the withdrawal's reserve, at a later inner node the one that delivered there,
    // never the order's origin reserve as such (`REQ-ORD-3`'s second sentence).
    let another = moved.is_some_and(|provider| {
        whose != provider || (reserve && *grade == EvidenceGrade::Statement) || labelled
    });
    match found {
        Match::Mismatch(i) => Match::Mismatch(i),
        _ if publisher.is_some() && !bound => Match::Mismatch(6),
        _ if publisher.is_some() && !labelled => Match::Mismatch(5),
        _ if !another => Match::Mismatch(2),
        _ if !made => Match::Mismatch(3),
        _ if !reserve && !labelled => Match::Mismatch(4),
        _ => Match::Holds,
    }
}

/// The inner node `segment` of `order` starts from, by its plans in `history`, where it starts from one.
fn from_node_of<'a>(order: &str, segment: &str, history: &'a History) -> Option<&'a str> {
    history
        .iter()
        .filter_map(|(_, e)| verified(e).and_then(input))
        .filter(|i| i.subject.order.as_str() == order)
        .find_map(|i| {
            let plan: Vec<&crate::state_machine::SegmentPlan> = match &i.observed {
                Observed::RouteChosen { parts, .. } => {
                    parts.iter().flat_map(|p| p.segments.iter()).collect()
                }
                Observed::RouteRecalculated { segments, .. }
                | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
                _ => Vec::new(),
            };
            plan.into_iter()
                .find(|s| s.segment_id.as_str() == segment)
                .and_then(|s| match &s.from.node {
                    crate::provider_role::NodeRef::Inner(node) => Some(node.as_str()),
                    crate::provider_role::NodeRef::Outer(_) => None,
                })
        })
}

/// Whether the log binds `node` as a private node of `order` published by `publisher`: a `replay` of the order
/// naming the node, resting on a verified statement about the order stating for the publisher, or evidence of the
/// order whose public movement names the node, resting on one. A publisher's record of a node's segments binds only
/// the node it names (`T-020-36`).
fn private_node_of(order: &str, node: &str, publisher: &Id, history: &History) -> bool {
    // A verified statement stating for the publisher, about this order: a replay's exit result, or the evidence's
    // own statement, of another order binds nothing here, nor a record of another node's segments.
    let for_publisher = |r: &Receipt| {
        entry_at(r, history).and_then(stated).is_some_and(|s| {
            matches!(s.attribution, Attribution::Verified { .. })
                && &s.attribution.maker().party == publisher
                && s.about
                    .as_ref()
                    .and_then(|a| a.order.as_ref())
                    .is_some_and(|o| o.as_str() == order)
                && (s.what.statement.as_str() != crate::provider_role::INNER_SEGMENTS_SHAPE
                    || s.about
                        .as_ref()
                        .and_then(|a| a.node.as_ref())
                        .is_some_and(|n| n.as_str() == node))
        })
    };
    history
        .iter()
        .any(|(_, e)| match verified(e).map(|v| &v.what) {
            Some(What::Replay {
                order: o,
                nodes,
                rests_on,
                ..
            }) => {
                // Bound by the exit's result, the first receipt, as before the list: what a publisher's records of
                // its nodes bind is `T-020-32`'s.
                o.as_str() == order
                    && nodes.iter().any(|n| n.as_str() == node)
                    && rests_on.first().is_some_and(for_publisher)
            }
            Some(What::Evidence {
                order: o,
                movement: Some(movement),
                rests_on,
                ..
            }) => {
                o.as_str() == order
                    && movement.node.as_ref().is_some_and(|n| n.as_str() == node)
                    && rests_on.iter().any(for_publisher)
            }
            _ => false,
        })
}

/// The reserve at the from-node of `segment` of `order`: the provider of the segment of its plans that delivered
/// value to that node in that asset, or, for a segment no other delivered to (the first withdrawal, from an outer
/// node), its own provider, the origin reserve.
///
/// A route handed on (`route_chosen` names `handed_on_from`) has no withdrawal: it starts from the holding account
/// where the value sits, which counts as its origin reserve (`REQ-ORD-16`, `REQ-ORD-43`). For a segment of it no other
/// delivered to, the reserve at its from-node is the `holder` of the order's verified `holding_withdrawal` at that node,
/// the record that proved its start (`REQ-ORD-40`); with no such record there is none, and nothing is that reserve's
/// word. Never the segment's own provider there: that would take a failed provider's word for its own reversal
/// (`REQ-ORD-3`, `THR-13`; `T-020-57`).
fn reserve_at_from<'a>(order: &str, segment: &str, history: &'a History) -> Option<&'a str> {
    let inputs = || {
        history
            .iter()
            .filter_map(|(_, e)| verified(e).and_then(input))
            .filter(|i| i.subject.order.as_str() == order)
    };
    let plans: Vec<&crate::state_machine::SegmentPlan> = inputs()
        .flat_map(|i| match &i.observed {
            Observed::RouteChosen { parts, .. } => parts
                .iter()
                .flat_map(|p| p.segments.iter())
                .collect::<Vec<_>>(),
            Observed::RouteRecalculated { segments, .. }
            | Observed::DestinationChanged { segments, .. } => segments.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    let this = plans.iter().find(|s| s.segment_id.as_str() == segment)?;
    if let Some(delivered) = plans
        .iter()
        .find(|s| s.segment_id.as_str() != segment && s.to == this.from)
    {
        return Some(delivered.provider.as_str());
    }
    let handed_on = inputs().any(|i| {
        matches!(
            &i.observed,
            Observed::RouteChosen {
                handed_on_from: Some(_),
                ..
            }
        )
    });
    if !handed_on {
        return Some(this.provider.as_str());
    }
    let crate::provider_role::NodeRef::Inner(node) = &this.from.node else {
        return None;
    };
    history
        .iter()
        .find_map(|(_, e)| match verified(e).map(|v| &v.what) {
            Some(What::HoldingWithdrawal {
                order: o,
                holder,
                node: at,
                ..
            }) if o.as_str() == order && at.as_str() == node.as_str() => Some(holder.as_str()),
            Some(What::ReserveStart {
                order: o,
                reserve,
                node: at,
                ..
            }) if o.as_str() == order && at.as_str() == node.as_str() => Some(reserve.as_str()),
            _ => None,
        })
}

/// Which of the log's handles an entry came through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Through {
    /// The general handle, [`calls::Log`](super::calls::Log): orchestration's and the checks'.
    General,
    /// Policy's handle, [`calls::PolicyLog`](super::calls::PolicyLog).
    Policy,
}

/// The transaction a stated entry is about, under the order it is about, where it names both.
fn order_transaction(statement: &StatedEntry) -> Option<(&Id, &Id)> {
    let about = statement.about.as_ref()?;
    Some((about.order.as_ref()?, about.transaction.as_ref()?))
}

/// The shape of the question a stated entry answers, where it is an answer: an `operation` for a provider's
/// `result`, an `arrival-question` for a reserve's `arrival-answer`.
fn question_shape(statement: &StatedEntry) -> Option<&'static str> {
    match statement.what.statement.as_str() {
        crate::provider_role::RESULT_SHAPE => Some(crate::provider_role::OPERATION_SHAPE),
        crate::provider_role::ARRIVAL_ANSWER_SHAPE => {
            Some(crate::provider_role::ARRIVAL_QUESTION_SHAPE)
        }
        _ => None,
    }
}

/// The transaction an answer is about, where it names one: a provider's result or a reserve's arrival answer, each
/// the answer to a question Core asked under it.
fn answered_transaction(statement: &StatedEntry) -> Option<&Id> {
    question_shape(statement).and_then(|_| statement.about.as_ref()?.transaction.as_ref())
}

/// A stated entry as the rows of [`STATED_RELATIONS`] read it: with the maker this deployment's operator signs its
/// own statements as, Core's questions among them, which a question's verified `acts` must be: a module the operator
/// publishes states for the operator's party, but its operation is no question of Core's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatedCiting {
    /// The stated entry.
    pub entry: StatedEntry,
    /// The maker the deployment's operator signs as.
    pub operator: Id,
}

/// The rows a stated entry is held to, read as [`RELATIONS`] are. `contracts/core-internal/README.md` lists them in
/// the same table.
pub static STATED_RELATIONS: [Relation<StatedCiting>; 3] = [
    Relation {
        name: "answer-follows-its-question",
        spec: &["REQ-ORD-32", "REQ-AUD-2"],
        quantifier: Quantifier::Exists,
        refusal: "a provider's answer under a transaction follows the question Core asked under it: a result an operation, an arrival answer an arrival question",
        fields: &[
            ("verified", "a question is a verified statement"),
            (
                "maker",
                "a question is the operator's own statement, signed as the operator",
            ),
            (
                "order",
                "an answer is about the order its question asked for",
            ),
        ],
        cites: |e, _| answered_transaction(&e.entry).map_or_else(none, |_| by_fields(0)),
        answers: |citing, _, t, _| {
            let e = &citing.entry;
            let (Some(transaction), Some(t)) = (answered_transaction(e), stated(t)) else {
                return Match::NotTarget;
            };
            let Some(asked) = t.about.as_ref().filter(|a| {
                Some(t.what.statement.as_str()) == question_shape(e)
                    && a.transaction.as_ref() == Some(transaction)
            }) else {
                return Match::NotTarget;
            };
            let order = e.about.as_ref().and_then(|a| a.order.as_ref());
            judge(
                true,
                &[
                    matches!(t.attribution, Attribution::Verified { .. }),
                    maker_provider(t) == &citing.operator,
                    // A question about an order is answered about that order or none; an `operation` about its
                    // transaction alone (the price refresh's, `T-030-16`, the engineer's ruling item 12) only by a
                    // result about none. An arrival question names its order, always (the row review of #397, Low).
                    match &asked.order {
                        Some(asked) => order.is_none_or(|o| asked == o),
                        None => {
                            order.is_none()
                                && t.what.statement.as_str()
                                    == crate::provider_role::OPERATION_SHAPE
                        }
                    },
                ],
            )
        },
    },
    Relation {
        name: "transaction-belongs-to-one-order",
        spec: &["REQ-ORD-32", "REQ-ORD-38"],
        quantifier: Quantifier::NoneOther,
        refusal: "a transaction belongs to one order and one segment: the first entry that names it fixes them",
        fields: &[],
        cites: |e, _| order_transaction(&e.entry).map_or_else(none, |_| by_fields(0)),
        answers: |citing, _, t, _| {
            let e = &citing.entry;
            let (Some((order, transaction)), Some(t)) = (order_transaction(e), stated(t)) else {
                return Match::NotTarget;
            };
            judge(
                order_transaction(t).is_some_and(|(o, x)| {
                    x == transaction && (o != order || segment_of(t) != segment_of(e))
                }),
                &[],
            )
        },
    },
    Relation {
        name: "one-question-per-resolution-transaction",
        spec: &["REQ-AUZ-4", "REQ-ORD-38"],
        quantifier: Quantifier::NoneOther,
        refusal: "Core asks one question under a stuck resolution's transaction: no other of its questions names it",
        fields: &[],
        // A stuck resolution's outcome rests on the answers to Core's question under its own transaction, so a
        // second question would let a second set of answers settle it. The same question sent again is a retry.
        cites: |e, h| match operator_question(&e.entry, &e.operator) {
            Some(transaction) if resolution_transaction_in(transaction, h) => by_fields(0),
            _ => none(),
        },
        answers: |citing, _, t, _| {
            let (Some(transaction), Some(t)) = (
                operator_question(&citing.entry, &citing.operator),
                stated(t),
            ) else {
                return Match::NotTarget;
            };
            judge(
                operator_question(t, &citing.operator) == Some(transaction) && t != &citing.entry,
                &[],
            )
        },
    },
];

/// Whether the log admits `entry`, given its `history`: each entry it holds with its receipt, in order. The log runs
/// it on every append ([`calls::Log::append`](super::calls::Log::append)), since a permit, a receipt or an id can be
/// built or read from anywhere. It reads [`RELATIONS`] row by row, and refuses on the first row the entry breaks:
///
/// - an `exists` row breaks when no entry of `history` (at the cited receipt, where the citation is by receipt)
///   answers a citation; its refusal names the field that failed on the entry that came closest, or the row's own
///   refusal where none was even the kind asked for;
/// - a `none other` row breaks when an entry of `history`, other than this same entry retried, answers.
///
/// A verified entry is read with `operator`, the deployment's operator by its maker and its party
/// ([`DeploymentOperator`]); a stated entry is held to [`STATED_RELATIONS`] alike, with the operator's maker. Before any row, the
/// entry's handle is held to its kind: a decision kind ([`calls::is_decision`](super::calls::is_decision)) only on
/// the policy path, and any other entry only on the general path, so a decision written by anyone but policy is
/// refused even where its type was got round. Before that, the entry is held to its own shape's rules
/// ([`Entry::check`]): one built in memory field by field, which no deserialisation checked, is refused as one read
/// from the wire would be.
///
/// It builds `history`'s index in one walk ([`HistoryIndex::of`]) and admits over it ([`admit_indexed`]); the log,
/// which keeps its index as it goes, calls [`admit_indexed`] itself.
pub fn admit_entry(
    history: &[(Receipt, Entry)],
    entry: &Entry,
    through: Through,
    operator: &DeploymentOperator,
) -> Result<(), Violation> {
    admit_indexed(
        history,
        &HistoryIndex::of(history),
        entry,
        through,
        operator,
    )
}

/// The refusal to admit over an index of another history: it indexes another number of entries than the history
/// holds.
pub const INDEX_OF_ANOTHER_HISTORY: &str =
    "the log admits over the index of its own history, which indexes every entry of it";

/// [`admit_entry`] over `history` with `index`, the log's index of it ([`Index`]), which the rows read where they
/// would otherwise walk the history for each entry they weigh: the log keeps its index as it takes each entry
/// ([`HistoryIndex::take`]), so an admission reads it and builds nothing (`REQ-OPS-1`, `T-020-69`). An index that
/// indexes another number of entries than `history` holds is of another history, and nothing is admitted over it
/// ([`INDEX_OF_ANOTHER_HISTORY`]). What it answers is the rows' answer, so it must answer as [`HistoryIndex::of`]
/// `history` would.
pub fn admit_indexed(
    history: &[(Receipt, Entry)],
    index: &dyn Index,
    entry: &Entry,
    through: Through,
    operator: &DeploymentOperator,
) -> Result<(), Violation> {
    // An entry built in memory is held to its shape's rules, as one read from the wire is when it deserialises.
    entry.check()?;
    if index.len() != history.len() {
        return Err(Violation(INDEX_OF_ANOTHER_HISTORY));
    }
    let decision = matches!(entry, Entry::Verified(v) if super::calls::is_decision(&v.what));
    match (through, decision) {
        (Through::General, true) => {
            return Err(Violation(super::calls::DECISION_ON_THE_GENERAL_HANDLE));
        }
        (Through::Policy, false) => {
            return Err(Violation(super::calls::RECORD_ON_THE_POLICY_HANDLE));
        }
        _ => {}
    }
    match entry {
        Entry::Verified(entry) => {
            let citing = VerifiedCiting {
                entry: entry.clone(),
                operator: operator.clone(),
                index: IndexRead::of(index, entry),
            };
            admit_under(&RELATIONS, &citing, history)?;
            admit_under(&CLOSING_RELATIONS, &citing, history)
        }
        Entry::Stated(entry) => {
            let citing = StatedCiting {
                entry: entry.clone(),
                operator: operator.maker.clone(),
            };
            admit_under(&STATED_RELATIONS, &citing, history)
        }
    }
}

/// The entries of `history` a citation names: where it names no receipt, those the index says could answer it, or all
/// of them where it says nothing; else the one entry the receipt names. A receipt carries its entry's position, so
/// that entry is read where the position says, one step and not the history's length; only a receipt that doesn't
/// match the entry held there is looked for by a walk, as before.
fn cited<'h>(
    history: &'h [(Receipt, Entry)],
    cite: &'h Cite,
) -> Box<dyn Iterator<Item = &'h (Receipt, Entry)> + 'h> {
    let Some(receipt) = cite.receipt.as_ref() else {
        return match &cite.within {
            Some(within) => {
                weighed(within.len());
                Box::new(within.iter().filter_map(move |at| history.get(*at)))
            }
            None => {
                weighed(history.len());
                Box::new(history.iter())
            }
        };
    };
    let there = usize::try_from(u64::from(receipt.index))
        .ok()
        .and_then(|at| history.get(at))
        .filter(|(r, _)| r == receipt);
    match there {
        Some(found) => {
            weighed(1);
            Box::new(core::iter::once(found))
        }
        None => {
            weighed(history.len());
            Box::new(history.iter().filter(move |(r, _)| r == receipt))
        }
    }
}

/// How many entries admission has weighed as candidates for a citation, in this process, since it began: the walk's
/// length where a row walks the history, the posting list's where the index names the entries, one where a receipt
/// names it. It is a counter for tests, which read it before and after an append and so measure the work admission
/// did, in entries and not in seconds. It is shared by every thread of the process, so a test that reads it runs
/// alone. Only where the target has atomics: elsewhere it counts nothing and reads 0.
#[cfg(target_has_atomic = "ptr")]
static WALKED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(target_has_atomic = "ptr")]
fn weighed(n: usize) {
    WALKED.fetch_add(n, core::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(target_has_atomic = "ptr"))]
fn weighed(_: usize) {}

/// The value of the process-wide count of entries admission has weighed (see `WALKED`).
pub fn entries_weighed() -> usize {
    #[cfg(target_has_atomic = "ptr")]
    return WALKED.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(target_has_atomic = "ptr"))]
    0
}

/// Holds `entry` to every row of `rows` over `history`, refusing on the first it breaks.
fn admit_under<C>(
    rows: &[Relation<C>],
    entry: &C,
    history: &[(Receipt, Entry)],
) -> Result<(), Violation> {
    for row in rows {
        for cite in (row.cites)(entry, history) {
            let candidates =
                cited(history, &cite).map(|(_, e)| (row.answers)(entry, &cite, e, history));
            match row.quantifier {
                Quantifier::Exists => {
                    let mut closest: Option<usize> = None;
                    let mut holds = false;
                    for answer in candidates {
                        match answer {
                            Match::Holds => {
                                holds = true;
                                break;
                            }
                            Match::Mismatch(i) => closest = closest.max(Some(i)),
                            Match::NotTarget => {}
                        }
                    }
                    if !holds {
                        return Err(Violation(closest.map_or(row.refusal, |i| row.fields[i].1)));
                    }
                }
                Quantifier::NoneOther => {
                    let mut candidates = candidates;
                    if candidates.any(|a| a == Match::Holds) {
                        return Err(Violation(row.refusal));
                    }
                }
            }
        }
    }
    Ok(())
}
