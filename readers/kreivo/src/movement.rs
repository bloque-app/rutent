//! Which movement a `movement_of` question names (`T-031-02` part 5, `T-031-09`): the matching rules, over the
//! transfers the reader has read from **finalised** blocks. Reading and decoding them is a later row's; this module
//! only decides, so the rules are tested without a node.
//!
//! Spellings are the caller's to hold: it hands in only canonical transaction hashes and addresses
//! ([`crate::address`]), and refuses a question or a report in another spelling before it asks this module. A
//! non-canonical spelling is refused, never answered "no movement": it would read as a transfer that never happened.
//!
//! The caller hands over only transfers of finalised blocks, in the network's order (block, extrinsic, event): a
//! transfer that is not final is never in the list, so no answer here can rest on one.
//!
//! The rules, as the question's contract states them:
//! - With a **reported** transaction, the segment's movement is looked for in that transaction alone: the transfers of
//!   it whose asset is the one asked, whose amount is at least the one asked, and whose addresses are the ones the
//!   question names. If the report names a log position, only the transfer at that position counts. One match is the
//!   movement, several are ambiguous, none is no movement. A report that does not verify never falls back to the
//!   address search: the provider said which transaction, and a stranger's transfer is not that one.
//! - With **no** report, the one transfer of the asset and the exact amount from the one address to the other in the
//!   list. One is the movement, several are ambiguous, none is no movement.
//!
//! A burn has no destination, so its answer names the burned account as `destination`. That reads like a delivery to
//! that account if Core names no `to`, so **Core names `to` for a delivery** and a burn is only ever tied to a
//! question that names the account it left (`from`) and no `to`: a `to` that Core names never matches a burn.

use rutent_contracts::provider_role::PublicTransaction;
use rutent_contracts::reader::{Ambiguous, Answered, MOST_CANDIDATES, Reason, Tied};
use rutent_contracts::router_api::{Amount, Id};

/// What kind of asset event a [`Transfer`] was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `Assets.Transferred`: value moved from one account to another.
    Transferred,
    /// `Assets.Issued`: value minted to an account; it has no sender.
    Issued,
    /// `Assets.Burned`: value burned from an account; it has no destination.
    Burned,
}

/// A movement read from a finalised block: a transfer, a mint or a burn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    /// What kind of event it was.
    pub kind: Kind,
    /// The movement's id on the network, in its one canonical spelling ([`movement_id`]).
    pub id: Id,
    /// The hash of the extrinsic it happened in, `0x` and 64 lower-case hexadecimal characters.
    pub transaction: String,
    /// The event's position among **all** the events of that extrinsic, transfers or not, counted from zero: the
    /// contract's "own logs" (`PublicTransaction::log_position`). Not its place among the extrinsic's transfers: an
    /// event of another kind ahead of it still counts.
    pub position: u32,
    /// The asset, by its id on the network.
    pub asset: Id,
    /// The amount, in the asset's unit on the network.
    pub amount: Amount,
    /// The address it left; none for a mint.
    pub from: Option<Id>,
    /// The address it reached; none for a burn.
    pub to: Option<Id>,
}

impl Transfer {
    /// Where the value went, as an answer names it: the address it reached, or for a burn the account it was burned
    /// from, since value that is burned reaches none.
    pub fn destination(&self) -> Option<&Id> {
        self.to.as_ref().or(self.from.as_ref())
    }
}

/// The one canonical spelling of a movement's id: its finalised block's number, its extrinsic's index in the block and
/// the event's index in the block, in decimal, joined by dashes. One spelling, so one movement is never two ids.
pub fn movement_id(block: u64, extrinsic: u32, event: u32) -> Option<Id> {
    Id::new(format!("{block}-{extrinsic}-{event}"))
}

/// What a `movement_of` question asks.
#[derive(Debug, Clone, Copy)]
pub struct Ask<'a> {
    /// The asset.
    pub asset: &'a Id,
    /// The amount: the least a reported transfer carries, exactly what a transfer found by the search carries.
    pub amount: &'a Amount,
    /// The address the movement reaches, where Core names it.
    pub to: Option<&'a Id>,
    /// The address the movement leaves, where Core names it.
    pub from: Option<&'a Id>,
    /// The transaction the provider reported, where it did.
    pub reported: Option<&'a PublicTransaction>,
}

/// The answer to a `movement_of` question over `transfers`.
pub fn movement_of(ask: &Ask<'_>, transfers: &[Transfer]) -> Answered {
    let addresses_agree = |t: &Transfer| {
        ask.to.is_none_or(|to| t.to.as_ref() == Some(to))
            && ask.from.is_none_or(|from| t.from.as_ref() == Some(from))
    };
    let matches: Vec<&Transfer> = match ask.reported {
        Some(reported) => transfers
            .iter()
            .filter(|t| t.transaction == reported.hash)
            .filter(|t| reported.log_position.is_none_or(|p| p == t.position))
            .filter(|t| t.asset == *ask.asset && t.amount >= *ask.amount && addresses_agree(t))
            .collect(),
        None => {
            // Without a report the question must name both addresses (`Asked::check`): refuse to search on one.
            let (Some(to), Some(from)) = (ask.to, ask.from) else {
                // An invalid question (`Asked::check` refuses it first): never "no movement", which the contract
                // reads as a transfer that did not happen.
                return Answered::Unreadable {
                    why: Reason::new("invalid_question").expect("a label is a valid reason"),
                };
            };
            transfers
                .iter()
                .filter(|t| {
                    t.asset == *ask.asset
                        && t.amount == *ask.amount
                        && t.to.as_ref() == Some(to)
                        && t.from.as_ref() == Some(from)
                })
                .collect()
        }
    };
    match matches.as_slice() {
        [] => none(),
        [one] => match one.destination() {
            Some(destination) => Answered::MovementOf {
                movement: Some(Tied {
                    id: one.id.clone(),
                    destination: destination.clone(),
                }),
                ambiguous: None,
            },
            // A movement with neither address can't be built from an event; one built by hand is unreadable, not a
            // panic and not "no movement".
            None => Answered::Unreadable {
                why: Reason::new("movement_without_address").expect("a label is a valid reason"),
            },
        },
        many => Answered::MovementOf {
            movement: None,
            ambiguous: Some(Ambiguous {
                candidates: many
                    .iter()
                    .take(MOST_CANDIDATES)
                    .map(|t| t.id.clone())
                    .collect(),
                more: many.len() > MOST_CANDIDATES,
            }),
        },
    }
}

fn none() -> Answered {
    Answered::MovementOf {
        movement: None,
        ambiguous: None,
    }
}
