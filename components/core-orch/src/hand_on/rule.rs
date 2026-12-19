//! The hand-on's rules, as pure functions over the order Core follows, so each can be held to its invariant by a
//! test of its own (`REQ-ORD-43`, `REQ-ORD-40`, `REQ-ORD-13`, `INV-4`, `INV-10`).

use rutent_contracts::core_internal::{
    AcceptanceBasis, Actor, Authorisation, Entry, Outcome, PartYes, Role, What,
};
use rutent_contracts::provider_role::NodeRef;
use rutent_contracts::router_api::{Amount, Id};
use rutent_contracts::state_machine::{self as stm, OrderState, SegmentPlan, SegmentState};
use rutent_prov::holding::wallet::WithdrawalRecord;

/// Why Core refuses to resolve a part waiting for the customer, before anything is asked or recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Core follows no such order, or the order has no such part.
    Unknown,
    /// The part doesn't wait for the customer: only a part a failed final deposit left with no route to its
    /// destination waits, after recalculation to that destination came first (`REQ-ORD-43`); a stuck part is the
    /// operator's, under `REQ-AUZ-4`.
    NotWaiting(OrderState),
    /// The part waits, but not at a final deposit that failed: only the customer's choice there changes the
    /// destination or the to asset (`INV-10`).
    NoFailedDeposit,
    /// The new terms aren't the order's customer's: only the customer sets new terms (`REQ-AUZ-3`, `INV-10`).
    NotTheCustomer,
    /// The new terms are for another order than the one in force.
    OtherOrder,
    /// The new terms are given under the id of the terms in force: an id names one authorisation.
    SameId,
    /// The new terms name nothing new: no destination, to asset or floor of their own. A restatement isn't the
    /// customer's choice, and goes to policy as any restatement does.
    NothingNew,
    /// The new terms change the origin reserve or the origin account: the value was withdrawn already, and its
    /// origin stays the payer's (the coordinator's default, on the owner's form).
    ChangesOrigin,
    /// The new terms cover a part that doesn't wait for the customer, or every part while one doesn't: a split
    /// order's other part goes on under its own terms (`T-021-04`).
    CoversAPartThatGoesOn(Id),
    /// The new terms speak for no part of the order.
    NotItsAuthorisation,
    /// The new route keeps the part's destination: that is a recalculation, not the customer's choice
    /// (`keeps_destination`).
    KeepsDestination,
    /// The new route starts anywhere but where the part's value sits (`INV-4`).
    StartsAwayFromTheValue,
}

/// Why a holding account's record doesn't prove a handed-on route's start (`REQ-ORD-40`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unproven {
    /// The record is another provider's than the route's starting reserve: the holding account's own record is the
    /// proof, and no one else's.
    NotTheStartingReserves,
    /// The record is of another node than the one the route starts at.
    AnotherNode,
    /// The record is of another asset than the route starts in.
    AnotherAsset,
    /// The record is of another order's value than the order handed on.
    AnotherOrdersValue,
    /// The record withdrew another amount than the part held: the handed-on route moves all of it.
    AnotherAmount,
    /// The record names no reference of the holding account's own.
    NoReference,
    /// The record proved another linked order's start already: one record proves one start.
    ReferenceSpent,
    /// A start built from another record, or another statement of it, is kept for this linked order: a retry passes
    /// what the start was built from, or is refused.
    AnotherStart,
    /// The linked order's start is proven already, by another record or another statement of it: the log holds one
    /// start per linked order, and a retry passes the very record and statement that proved it.
    AlreadyStarted,
}

/// Whether `part`'s value sits where a failed final deposit left it: the part's last segment is a deposit that
/// failed, from the node the part remembers in `deposit_failed_at` (`REQ-ORD-43`).
pub fn after_failed_final_deposit(part: &stm::Part) -> bool {
    part.deposit_failed_at.is_some()
        && part.segments.last().is_some_and(|s| {
            s.kind == stm::OperationKind::Deposit && s.state == SegmentState::FailedReversalOwed
        })
}

/// The parts `authorisation` speaks for in `order`: those it names, or every part where it names none.
fn covered<'a>(order: &'a stm::Order, authorisation: &Authorisation) -> Vec<&'a stm::Part> {
    order
        .parts
        .iter()
        .filter(|p| {
            authorisation
                .parts
                .as_ref()
                .is_none_or(|named| named.iter().any(|n| n.as_str() == p.part_id.as_str()))
        })
        .collect()
}

/// Whether `new` may go to policy as the customer's new terms for `order`, whose terms in force are `current` and
/// whose customer is `requester` (the gate `T-021-04` hands to orchestration: policy holds who gives new terms,
/// not when).
///
/// - `new` is for the same order, under an id of its own, given by the order's customer acting as such;
/// - it names something new (destination, to asset or floor) and keeps the origin reserve;
/// - every part it speaks for, and at least one, is in the order and waits for the customer; one naming no part
///   speaks for every part, so every part must wait;
/// - where it changes the destination or the to asset, each of those parts waits at a final deposit that failed
///   (`INV-10`); a new floor alone may resolve any wait (`T-021-04`'s default, `REQ-ORD-27`).
pub fn new_terms(
    order: &stm::Order,
    current: &Authorisation,
    new: &Authorisation,
    requester: &Id,
) -> Result<(), Refused> {
    if new.order != current.order || new.order.as_str() != order.order_id.as_str() {
        return Err(Refused::OtherOrder);
    }
    // The stated role is a narrowing pre-gate, held again here as a rule of the terms; policy decides the terms after
    // it, in `authorise` (`T-020-62`).
    if new.given_by.role != Role::Customer || new.given_by.party != *requester {
        return Err(Refused::NotTheCustomer);
    }
    if new.authorisation == current.authorisation {
        return Err(Refused::SameId);
    }
    if new.origin_reserve != current.origin_reserve || new.origin_account != current.origin_account
    {
        return Err(Refused::ChangesOrigin);
    }
    let moves_ends = new.destination != current.destination || new.to_asset != current.to_asset;
    if !moves_ends && new.floor == current.floor {
        return Err(Refused::NothingNew);
    }
    if let Some(named) = &new.parts
        && let Some(missing) = named
            .iter()
            .find(|n| !order.parts.iter().any(|p| p.part_id.as_str() == n.as_str()))
    {
        return Err(Refused::CoversAPartThatGoesOn(missing.clone()));
    }
    let parts = covered(order, new);
    if parts.is_empty() {
        return Err(Refused::NotItsAuthorisation);
    }
    for part in parts {
        if part.state != OrderState::WaitingForCustomer {
            return Err(Refused::CoversAPartThatGoesOn(
                Id::new(part.part_id.as_str()).ok_or(Refused::Unknown)?,
            ));
        }
        if moves_ends && !after_failed_final_deposit(part) {
            return Err(Refused::NoFailedDeposit);
        }
    }
    Ok(())
}

/// Whether `plan` is the customer's new route for `part`, as the state machine would take it as a
/// `destination_changed` (`REQ-ORD-43`, `INV-4`, `INV-10`): the part waits for the customer at a final deposit that
/// failed; the route ends at another destination than the part's (one that keeps it is a recalculation); and it
/// starts where the value sits, in the same unit. Whether the route ends where the customer's new authorisation
/// names is [`check_route`](crate::recalc::check_route)'s, against that authorisation.
pub fn destination_change(part: &stm::Part, plan: &[SegmentPlan]) -> Result<(), Refused> {
    if part.state != OrderState::WaitingForCustomer {
        return Err(Refused::NotWaiting(part.state));
    }
    if !after_failed_final_deposit(part) {
        return Err(Refused::NoFailedDeposit);
    }
    if !stm::destination_change_applies(part, plan) {
        return Err(Refused::KeepsDestination);
    }
    if !stm::recalculation_starts_where_value_sits(part, plan) {
        return Err(Refused::StartsAwayFromTheValue);
    }
    Ok(())
}

/// The requester the log holds for `order`: the parties of its first acceptance in `recorded`, the log's entries.
pub fn requester_of<'a>(
    recorded: impl IntoIterator<Item = &'a Entry>,
    order: &Id,
) -> Option<&'a Id> {
    recorded.into_iter().find_map(|entry| match entry {
        Entry::Verified(v) => match &v.what {
            What::Acceptance {
                order: o, parties, ..
            } if o == order => Some(&parties.requester),
            _ => None,
        },
        Entry::Stated(_) => None,
    })
}

/// What the log holds of an acceptance: its order, its requester, the authorisation it accepts, on what basis, who
/// gave it, and the yes each part rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepted<'a> {
    /// The order accepted.
    pub order: &'a Id,
    /// Its requester.
    pub requester: &'a Id,
    /// The authorisation it accepts.
    pub authorisation: &'a Id,
    /// The request the order was opened under (`REQ-ORD-19`).
    pub request: &'a Id,
    /// Given by a person, or an automatic deposit's.
    pub basis: AcceptanceBasis,
    /// Who the log holds as having given it.
    pub who: &'a Actor,
    /// Each part's yes, in order.
    pub yeses: &'a [PartYes],
}

impl Accepted<'_> {
    /// Whether it is the customer's own: given, by the order's requester or one acting for it as its party, as
    /// the log holds it (`REQ-ORD-34`, `REQ-ORD-43`).
    pub fn customers_own(&self) -> bool {
        self.basis == AcceptanceBasis::Given
            && self.who.role == Role::Customer
            && self.who.party == *self.requester
    }
}

/// The authorisation the log holds in force for `part` of `order`, as `Stuck::follow`, policy's register and the
/// log read it (`T-021-04`): the first permitted `authorise` covering the part, then each later one its customer
/// gave (role `customer`, the acceptance's requester as its party). With it, whether a later one of the customer's
/// replaced the first, and its place in `recorded`.
pub fn in_force<'a>(
    recorded: impl IntoIterator<Item = &'a Entry> + Clone,
    order: &Id,
    part: &str,
) -> Option<InForce<'a>> {
    let requester = requester_of(recorded.clone(), order);
    let mut current: Option<InForce<'a>> = None;
    for (at, entry) in recorded.into_iter().enumerate() {
        let Entry::Verified(v) = entry else { continue };
        if !matches!(v.outcome, Outcome::Permitted {}) {
            continue;
        }
        let What::Authorise {
            authorisation: a, ..
        } = &v.what
        else {
            continue;
        };
        let covers = a
            .parts
            .as_ref()
            .is_none_or(|ps| ps.iter().any(|p| p.as_str() == part));
        let by_the_customer =
            a.given_by.role == Role::Customer && requester == Some(&a.given_by.party);
        if &a.order == order && covers && (current.is_none() || by_the_customer) {
            current = Some(InForce {
                authorisation: a,
                replaced: current.is_some(),
                at,
            });
        }
    }
    current
}

/// An authorisation in force for a part, as the log holds it ([`in_force`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InForce<'a> {
    /// The authorisation.
    pub authorisation: &'a Authorisation,
    /// Whether it is a later one of the customer's, replacing the first.
    pub replaced: bool,
    /// Its place in the entries it was read from.
    pub at: usize,
}

/// The place in `recorded` of the last input that made `part` of `order` wait for the customer or stuck: a
/// `no_route`, a `waiting_at_floor` or a `stuck_declared` about the part.
pub fn waited_from(recorded: &[Entry], order: &Id, part: &str) -> Option<usize> {
    recorded.iter().rposition(|entry| match entry {
        Entry::Verified(v) => match &v.what {
            What::Input { input } => {
                input.subject.order.as_str() == order.as_str()
                    && input.subject.part.as_ref().map(|p| p.as_str()) == Some(part)
                    && matches!(
                        input.observed,
                        stm::Observed::NoRoute { .. }
                            | stm::Observed::WaitingAtFloor {}
                            | stm::Observed::StuckDeclared { .. }
                    )
            }
            _ => false,
        },
        Entry::Stated(_) => false,
    })
}

/// The customer's fresh terms for `part` of `order`, as the log holds them: in force for the part, a later one of
/// the customer's replacing the first, and permitted after the part began to wait (`REQ-AUZ-3`). The terms the part
/// waited under, or any others, are no answer.
pub fn fresh_terms<'a>(recorded: &'a [Entry], order: &Id, part: &str) -> Option<&'a Authorisation> {
    let held = in_force(recorded, order, part)?;
    let waited = waited_from(recorded, order, part)?;
    (held.replaced && held.at > waited).then_some(held.authorisation)
}

/// The acceptance `acceptance` in `recorded`, the log's entries.
pub fn acceptance_of<'a>(
    recorded: impl IntoIterator<Item = &'a Entry>,
    acceptance: &Id,
) -> Option<Accepted<'a>> {
    recorded.into_iter().find_map(|entry| match entry {
        Entry::Verified(v) => match &v.what {
            What::Acceptance {
                acceptance: a,
                order,
                parties,
                authorisation,
                basis,
                yeses,
                request,
                ..
            } if a == acceptance => Some(Accepted {
                order,
                requester: &parties.requester,
                authorisation,
                request,
                basis: *basis,
                who: &v.who,
                yeses,
            }),
            _ => None,
        },
        Entry::Stated(_) => None,
    })
}

/// Whether `record`, a holding account's own record of a withdrawal, proves the start of a route handed on from
/// `from` (`REQ-ORD-40`, `INV-5`): made by `reserve`, the linked order's starting reserve, the holding account's
/// provider; at the inner node the route's first segment starts from, in its asset; of `from`'s value; and of
/// `amount`, all the part held. At a private node the record is its publisher's word (`REQ-ORD-40`), and Core
/// holds it to the same fields.
pub fn proves_start(
    record: &WithdrawalRecord,
    reserve: &Id,
    first: &SegmentPlan,
    from: &Id,
    amount: &Amount,
) -> Result<(), Unproven> {
    if record.by != reserve.as_str() {
        return Err(Unproven::NotTheStartingReserves);
    }
    match &first.from.node {
        NodeRef::Inner(node) if *node == record.node => {}
        _ => return Err(Unproven::AnotherNode),
    }
    if record.asset != first.from.asset.id {
        return Err(Unproven::AnotherAsset);
    }
    if record.order != from.as_str() {
        return Err(Unproven::AnotherOrdersValue);
    }
    if amount.as_str().parse::<u128>().ok() != Some(record.amount) {
        return Err(Unproven::AnotherAmount);
    }
    if record.reference.is_empty() {
        return Err(Unproven::NoReference);
    }
    Ok(())
}

/// Where a linked order's ends differ from the stuck order's, which the operator's hand-on keeps (`INV-10`,
/// `REQ-ORD-43`): the operator never chooses where the money goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndsDiffer {
    /// The log holds no authorisation in force for the stuck part, or none of the linked order's under the id its
    /// acceptance names: its ends can't be held to the stuck order's.
    NoAuthorisation,
    /// The destination's reserve or node differs.
    Destination,
    /// The account at the destination, the beneficiary's (`beneficiary.address`), differs.
    BeneficiaryAccount,
    /// The asset delivered differs.
    ToAsset,
    /// The linked order's authorisation was not given by the stuck order's requester, as its customer.
    GivenBy,
    /// The linked order's authorisation covers parts other than exactly the stuck part handed on.
    Parts,
    /// The linked order's authorisation names an origin account: Core names none for a handed-on order, whose value
    /// starts at the holding account where it rests.
    OriginAccount,
}

impl EndsDiffer {
    /// The word the journal writes for it.
    pub fn token(self) -> &'static str {
        match self {
            EndsDiffer::NoAuthorisation => "no_authorisation",
            EndsDiffer::Destination => "destination",
            EndsDiffer::BeneficiaryAccount => "beneficiary_account",
            EndsDiffer::ToAsset => "to_asset",
            EndsDiffer::GivenBy => "given_by",
            EndsDiffer::Parts => "parts",
            EndsDiffer::OriginAccount => "origin_account",
        }
    }
}

/// Holds the linked order's ends to the stuck order's, as the log holds them: the authorisation in force for `part` of
/// `order` against the permitted authorisation `linked_authorisation`, which the linked order's acceptance names, and
/// which must be the linked order `linked`'s own (`INV-10`, `REQ-ORD-43`).
pub fn linked_keeps_ends<'a>(
    recorded: impl IntoIterator<Item = &'a Entry> + Clone,
    order: &Id,
    part: &Id,
    linked: &Id,
    linked_authorisation: &Id,
) -> Result<(), EndsDiffer> {
    let stuck =
        in_force(recorded.clone(), order, part.as_str()).ok_or(EndsDiffer::NoAuthorisation)?;
    // The linked order's own: the permitted `authorise` its acceptance names, never one the caller gives, and one of
    // the linked order itself: an id that names another order's authorisation (the stuck order's own, say) holds no
    // ends of the linked order's.
    let linked = recorded
        .clone()
        .into_iter()
        .find_map(|entry| match entry {
            Entry::Verified(v) if matches!(v.outcome, Outcome::Permitted {}) => match &v.what {
                What::Authorise {
                    authorisation: a, ..
                } if a.authorisation == *linked_authorisation && a.order == *linked => Some(a),
                _ => None,
            },
            _ => None,
        })
        .ok_or(EndsDiffer::NoAuthorisation)?;
    // AMD-011: only the stuck order's requester accepts the new order, as its customer; the authorisation covers the
    // stuck part alone (none named covers the linked order's one part); and it names no origin account of its own: the
    // value starts at the holding account where it rests.
    if linked.given_by.role != Role::Customer
        || requester_of(recorded, order) != Some(&linked.given_by.party)
    {
        return Err(EndsDiffer::GivenBy);
    }
    if let Some(covered) = &linked.parts
        && !matches!(covered.as_slice(), [only] if only == part)
    {
        return Err(EndsDiffer::Parts);
    }
    if linked.origin_account.is_some() {
        return Err(EndsDiffer::OriginAccount);
    }
    let (kept, new) = (&stuck.authorisation.destination, &linked.destination);
    if kept.reserve != new.reserve || kept.node != new.node {
        return Err(EndsDiffer::Destination);
    }
    if kept.account != new.account {
        return Err(EndsDiffer::BeneficiaryAccount);
    }
    if stuck.authorisation.to_asset != linked.to_asset {
        return Err(EndsDiffer::ToAsset);
    }
    Ok(())
}
