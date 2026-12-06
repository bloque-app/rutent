//! Reading finalised blocks and answering movement questions from them (`T-031-02` part 8): the walk over the light
//! client's finalised blocks, the bounded window of decoded transfers it keeps, and the two questions it answers.
//!
//! Only **finalised** blocks are read: the walk starts at the client's finalised head and goes back by parent hashes,
//! and a block's transfers are kept by its hash, so a finalised block is decoded once. The window is the last
//! [`WINDOW`] blocks: a light client can't give a block it no longer tracks, so what lies before the window is not
//! readable, and the reader says so rather than answering "no movement" about it:
//! - `movement_status` of a block ahead of the finalised head is `block_not_final` (unreadable): the reader reads
//!   nothing it is not sure of, so it does not say "pending" or "unknown" of a block it has not read; of one before the
//!   window it is `outside_window`.
//! - `movement_of` with a reported transaction that no transfer in the window carries is `report_not_in_window`
//!   (unreadable), never "no movement": the transaction may be older than the window, and a report that is called
//!   false because the reader's memory is short would grade a provider down for nothing. With no report, the
//!   fallback's contract is itself a bounded window, so no match is "no movement".
//!
//! Spellings are refused here, before matching ([`crate::movement`]): an asset that is not a plain decimal number, an
//! address that is not in SS58's canonical spelling for prefix 2, a transaction hash that is not `0x` and 64 lower-case
//! hexadecimal characters.

use std::collections::{BTreeMap, HashMap};

use rutent_contracts::provider_role::NoDetail;
use rutent_contracts::reader::{Answered, Asked, Movement, Reason, Standing};
use rutent_contracts::router_api::Id;

use crate::address;
use crate::events::Layout;
use crate::movement::{Ask, Transfer, movement_of};
use crate::startup::Node;

/// How many of the latest finalised blocks the reader keeps decoded and answers from.
pub const WINDOW: u64 = 300;

/// The decoded window of finalised blocks.
pub struct Chain {
    layout: Layout,
    window: u64,
    /// The transfers of each block in the window, by number, with the hash they were read at.
    blocks: BTreeMap<u64, (String, Vec<Transfer>)>,
    /// The number of a block in the window, by hash.
    by_hash: HashMap<String, u64>,
}

fn unreadable(label: &str) -> Answered {
    Answered::Unreadable {
        why: Reason::new(label).expect("a label is a valid reason"),
    }
}

impl Chain {
    /// An empty window of `window` blocks over the layout of the pinned metadata.
    pub fn new(layout: Layout, window: u64) -> Self {
        Self {
            layout,
            window: window.max(1),
            blocks: BTreeMap::new(),
            by_hash: HashMap::new(),
        }
    }

    /// Brings the window up to the client's finalised head: reads the blocks it has not read, back from the head until
    /// it meets one it has or the window is full, and drops what has left the window. Fails, leaving the window as it
    /// was, if the client can't give a block or one can't be decoded.
    pub fn refresh(&mut self, node: &mut impl Node) -> Result<(), String> {
        let mut hash = node.finalized_head()?;
        let mut fresh: Vec<(u64, String, Vec<Transfer>)> = Vec::new();
        let mut expected_number: Option<u64> = None;
        while (fresh.len() as u64) < self.window && !self.by_hash.contains_key(&hash) {
            let block = node.block(&hash)?;
            // A block's parent is the one below it: a client that hands back anything else is not read.
            if expected_number.is_some_and(|n| n != block.number) {
                return Err("the client's blocks are not a chain".to_owned());
            }
            let transfers = self
                .layout
                .transfers(block.number, &block.events, &block.extrinsics)
                .map_err(|e| format!("block {}: {e}", block.number))?;
            let number = block.number;
            fresh.push((number, hash, transfers));
            if number == 0 {
                break;
            }
            expected_number = Some(number - 1);
            hash = block.parent;
        }
        for (number, hash, transfers) in fresh {
            self.by_hash.insert(hash.clone(), number);
            self.blocks.insert(number, (hash, transfers));
        }
        if let Some(&top) = self.blocks.keys().next_back() {
            let floor = (top + 1).saturating_sub(self.window);
            let dropped: Vec<u64> = self.blocks.range(..floor).map(|(n, _)| *n).collect();
            for n in dropped {
                if let Some((hash, _)) = self.blocks.remove(&n) {
                    self.by_hash.remove(&hash);
                }
            }
        }
        Ok(())
    }

    /// The window's transfers, in the network's order.
    fn transfers(&self) -> Vec<Transfer> {
        self.blocks
            .values()
            .flat_map(|(_, transfers)| transfers.iter().cloned())
            .collect()
    }

    /// The answer to a movement question, after refreshing the window. Unreadable, with a label, where the question is
    /// not in a canonical spelling or what it asks lies outside the window. `Err` is the line for the log where the
    /// window can't be brought up to date: the caller answers `blocks_unreadable`.
    pub fn answer(&mut self, node: &mut impl Node, asked: &Asked) -> Result<Answered, String> {
        if asked.check().is_err() {
            return Ok(unreadable("invalid_question"));
        }
        self.refresh(node)
            .map_err(|why| format!("the finalised blocks could not be read: {why}"))?;
        Ok(match asked {
            Asked::MovementStatus { movement } => self.status(movement),
            Asked::MovementOf {
                asset,
                amount,
                to,
                from,
                reported,
                ..
            } => {
                let canonical_asset = asset.as_str().parse::<u128>().map(|n| n.to_string());
                let canonical = |a: &Option<Id>| {
                    a.as_ref().is_none_or(|a| {
                        address::canonical(a.as_str()).as_deref() == Some(a.as_str())
                    })
                };
                if canonical_asset.as_deref() != Ok(asset.as_str())
                    || !canonical(to)
                    || !canonical(from)
                    || reported.as_ref().is_some_and(|r| !r.is_canonical())
                {
                    return Ok(unreadable("non_canonical_spelling"));
                }
                let transfers = self.transfers();
                let answered = movement_of(
                    &Ask {
                        asset,
                        amount,
                        to: to.as_ref(),
                        from: from.as_ref(),
                        reported: reported.as_ref(),
                    },
                    &transfers,
                );
                let none = matches!(
                    answered,
                    Answered::MovementOf {
                        movement: None,
                        ambiguous: None
                    }
                );
                match reported {
                    Some(r) if none && !transfers.iter().any(|t| t.transaction == r.hash) => {
                        unreadable("report_not_in_window")
                    }
                    _ => answered,
                }
            }
            Asked::NetworkRules(_) => unreadable("not_a_movement_question"),
        })
    }

    /// Where the movement with this id stands: final if the window holds it, unknown if the block is in the window and
    /// has no such movement.
    fn status(&self, movement: &Id) -> Answered {
        let Some((number, _, _)) = parse_id(movement.as_str()) else {
            return unreadable("non_canonical_spelling");
        };
        let (Some(&top), Some(&bottom)) =
            (self.blocks.keys().next_back(), self.blocks.keys().next())
        else {
            return unreadable("outside_window");
        };
        if number > top {
            return unreadable("block_not_final");
        }
        if number < bottom {
            return unreadable("outside_window");
        }
        let found = self
            .blocks
            .get(&number)
            .and_then(|(_, ts)| ts.iter().find(|t| t.id == *movement));
        let standing = match found {
            None => Standing::Unknown(NoDetail {}),
            Some(t) => match t.destination() {
                Some(destination) => Standing::Final(Movement {
                    destination: destination.clone(),
                    asset: t.asset.clone(),
                    amount: t.amount.clone(),
                }),
                None => return unreadable("movement_without_address"),
            },
        };
        Answered::MovementStatus { standing }
    }
}

/// A movement id's parts, only if the id is in its one canonical spelling ([`crate::movement::movement_id`]).
fn parse_id(id: &str) -> Option<(u64, u32, u32)> {
    let mut parts = id.split('-');
    let block = parts.next()?.parse::<u64>().ok()?;
    let extrinsic = parts.next()?.parse::<u32>().ok()?;
    let event = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || format!("{block}-{extrinsic}-{event}") != id {
        return None;
    }
    Some((block, extrinsic, event))
}
