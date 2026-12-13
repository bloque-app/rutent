//! Shape A's conformance scenarios (`bloque-app/rutent#627`, section 8.5, lane A4): a stuck part's value handed on to a
//! linked order out of a reserve's own books, by the reserve's start record (`hand_on_start`), at a private node and at a
//! public node whose holding account is a reserve's own.
//!
//! **Red on purpose.** The tests are written against the note's names and frozen shapes (`HeldAt`, `HandOnStart`,
//! `ReserveStarts`), which exist only once lanes A2 (start record, guards), A3 (transport call) and A5 (reserve-owned
//! holding account) have merged. Until then the file is behind the `shape-a` feature (off by default, so the crate
//! builds and CI stays green) and each test is `#[ignore]`d with the lane or lanes that turn it green. This lane merges
//! last: its merge removes the feature and the `#[ignore]`s.
//!
//! Two worlds. **Private**: one reserve at its own private ledger, which withdraws into `N` and fails its final
//! deposit (the single-reserve case). **Reserve-owned public**: a public node `N` whose holding account the operator's
//! register names as reserve `Q`'s own, which `Q` declares; a ramp `P` settles into `N`, paying `Q`'s address; a second
//! reserve `R` has a tuple from `N`, admitted only in the rule-off of the routing rule; an operator-held public node
//! `M` sits beside it with its plain wallet. The note asks for the Next case in a world of two providers of one
//! publisher at one private node. The kit has no such world today (`World::of` builds one publisher per provider), so
//! that case is recorded as a gap in the F-020 notes, as #628's review asks.
//!
//! Each scenario names, in its comment, the note's guard or condition it holds. Scenario tests end with
//! `core.admitted(...)`.
#![cfg(feature = "shape-a")]

/// The red-marker body: states which lanes the scenario waits for. Replaced by the scenario's steps when the lanes land.
fn red(lanes: &str, steps: &str) -> ! {
    panic!("red until {lanes} merge: {steps}")
}

/// The whole path: question, one `hand_on_start`, the reserve's record, done, `handed_on`, `route_chosen`, `ReserveStart`, and the linked order's first segment by the reserve handed over.
///
/// World: private. Holds: G1-G12. Turns green with: A2+A3.
// verifies: REQ-ORD-40, REQ-ORD-43
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn operators_hand_on_from_a_reserve_at_its_private_node_starts_the_linked_route_on_the_reserves_record()
 {
    red(
        "A2+A3",
        "The whole path: question, one `hand_on_start`, the reserve's record, done, `handed_on`, `route_chosen`, `ReserveStart`, and the linked order's first segment by the reserve handed over.",
    )
}

/// The arm's sole operation is `hand_on_start`: no holding-balance read is made.
///
/// World: private. Holds: S3 (section 8.2.5). Turns green with: A2+A3.
// verifies: INV-1
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn reserve_hand_on_reads_no_holding_balance() {
    red(
        "A2+A3",
        "The arm's sole operation is `hand_on_start`: no holding-balance read is made.",
    )
}

/// Real engine, `by = Q`: the reserve's party deciding, its desk moving, one actor deciding and moving, the customer deciding, and its party confirming an unknown outcome are each refused with nothing handed over. The permitted pair is done once. (In assembly_stuck.rs when it is filled in.)
///
/// World: private. Holds: two-party rule (G3, G6, G8). Turns green with: A2+A3.
// verifies: REQ-ORD-40
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn reserve_hand_on_keeps_the_two_party_rule() {
    red(
        "A2+A3",
        "Real engine, `by = Q`: the reserve's party deciding, its desk moving, one actor deciding and moving, the customer deciding, and its party confirming an unknown outcome are each refused with nothing handed over. The permitted pair is done once. (In assembly_stuck.rs when it is filled in.)",
    )
}

/// First hand-on `Unknown`; a second hand-on by `Q` to `L2`, a Shape B deliver by `Q` and a wallet hand-on are each refused at decide time, before and after `Stuck::reopened`.
///
/// World: private. Holds: idle (section 8.3.2). Turns green with: A2+A3.
// verifies: REQ-ORD-40, INV-5
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn a_reserve_hand_on_left_unknown_keeps_any_second_resolution_from_moving_the_value_even_after_a_restart()
 {
    red(
        "A2+A3",
        "First hand-on `Unknown`; a second hand-on by `Q` to `L2`, a Shape B deliver by `Q` and a wallet hand-on are each refused at decide time, before and after `Stuck::reopened`.",
    )
}

/// A cut at each row of section 8.2.6: `Q` is asked once, and there is one `ReserveStart`.
///
/// World: private. Holds: section 8.2.6, G11. Turns green with: A2+A3.
// verifies: REQ-ORD-40
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn reserve_hand_on_is_carried_out_once_across_a_restart() {
    red(
        "A2+A3",
        "A cut at each row of section 8.2.6: `Q` is asked once, and there is one `ReserveStart`.",
    )
}

/// An attributed refusal gives `Failed` and a new decision may follow. Silence or a mismatched record gives `Unknown` and the part held.
///
/// World: private. Holds: verdict table 8.3.4. Turns green with: A2+A3.
// verifies: REQ-ORD-40
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn a_reserves_refusal_or_silence_frees_nothing_it_shouldnt() {
    red(
        "A2+A3",
        "An attributed refusal gives `Failed` and a new decision may follow. Silence or a mismatched record gives `Unknown` and the part held.",
    )
}

/// A wallet-register holder, a catalogue `Operator` source, or a landing owed, unconfirmed or placed: refused before the question. Node `M` takes the wallet's hand-on only.
///
/// World: reserve-owned public. Holds: G5 (F8). Turns green with: A2+A5.
// verifies: REQ-CAT-23
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn reserve_hand_on_at_an_operator_held_public_node_is_refused_before_the_question() {
    red(
        "A2+A5",
        "A wallet-register holder, a catalogue `Operator` source, or a landing owed, unconfirmed or placed: refused before the question. Node `M` takes the wallet's hand-on only.",
    )
}

/// A public node with no holding entry, another publisher's private node, or a reserve-owned node by a non-owner.
///
/// World: reserve-owned public. Holds: G6(a), G6(b). Turns green with: A2+A5.
// verifies: REQ-CAT-23
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn reserve_hand_on_at_a_node_of_neither_kind_is_refused_before_the_question() {
    red(
        "A2+A5",
        "A public node with no holding entry, another publisher's private node, or a reserve-owned node by a non-owner.",
    )
}

/// The whole path at the reserve-owned public node, by `Q`: done, `ReserveStart` with `account` set.
///
/// World: reserve-owned public. Holds: G6(b), G13, G14, F10. Turns green with: A2+A3+A5.
// verifies: REQ-CAT-23, REQ-AUD-15
#[test]
#[ignore = "red until lane A2+A3+A5 merges"]
fn operators_hand_on_from_a_reserve_owned_public_holding_account_starts_the_linked_route_on_its_owners_record()
 {
    red(
        "A2+A3+A5",
        "The whole path at the reserve-owned public node, by `Q`: done, `ReserveStart` with `account` set.",
    )
}

/// Shape A by `Q` done and by `R` refused; Shape B deliver by `Q` done and by `R` refused. Each refusal before the question, log unchanged.
///
/// World: reserve-owned public. Holds: G6(b), S2, rule 6. Turns green with: A2+A5.
// verifies: REQ-CAT-23, INV-1
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn only_the_owner_moves_value_from_its_reserve_owned_holding_account() {
    red(
        "A2+A5",
        "Shape A by `Q` done and by `R` refused; Shape B deliver by `Q` done and by `R` refused. Each refusal before the question, log unchanged.",
    )
}

/// A decided hand-on naming a wallet at `N` asks nothing and writes nothing: `holder(N)` is none.
///
/// World: reserve-owned public. Holds: S2, rule 1. Turns green with: A5.
// verifies: REQ-CAT-23
#[test]
#[ignore = "red until lane A5 merges"]
fn wallet_hand_on_from_a_reserve_owned_holding_account_is_refused() {
    red(
        "A5",
        "A decided hand-on naming a wallet at `N` asks nothing and writes nothing: `holder(N)` is none.",
    )
}

/// The snapshot holds `P`'s tuple into `N` and `Q`'s out of it, never `R`'s out of it.
///
/// World: reserve-owned public. Holds: S2, rule 5 (NotTheHoldersTuple). Turns green with: A5.
// verifies: REQ-CAT-23
#[test]
#[ignore = "red until lane A5 merges"]
fn routing_out_of_a_reserve_owned_node_admits_only_its_owners_tuples() {
    red(
        "A5",
        "The snapshot holds `P`'s tuple into `N` and `Q`'s out of it, never `R`'s out of it.",
    )
}

/// Section 8.1a.2 items (a) to (e).
///
/// World: reserve-owned public. Holds: S1, rule 3, G13 (F7); 8.1a.2 (a)-(e). Turns green with: A5.
// verifies: REQ-CAT-23, REQ-CAT-17
#[test]
#[ignore = "red until lane A5 merges"]
fn reserve_owned_holding_account_comes_only_from_the_operators_register() {
    red("A5", "Section 8.1a.2 items (a) to (e).")
}

/// The move is done for the log's amount, with the read unanswered and then over-reported.
///
/// World: reserve-owned public. Holds: S3. Turns green with: A2+A5.
// verifies: REQ-AUD-15, INV-1
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn an_unanswered_or_larger_holding_read_neither_blocks_nor_widens_a_move_from_a_reserve_owned_account()
 {
    red(
        "A2+A5",
        "The move is done for the log's amount, with the read unanswered and then over-reported.",
    )
}

/// `holding_not_read` is raised, no zero is recorded, and a new order routes through `N`.
///
/// World: reserve-owned public. Holds: S4, rule 5 (not read is not zero). Turns green with: A5.
// verifies: REQ-CAT-23
#[test]
#[ignore = "red until lane A5 merges"]
fn reserve_owned_node_stays_routable_when_its_holding_read_is_unanswered() {
    red(
        "A5",
        "`holding_not_read` is raised, no zero is recorded, and a new order routes through `N`.",
    )
}

/// `holding_balance` goes to `Q`'s module under `Q`'s id. A covering balance raises nothing, a short one raises.
///
/// World: reserve-owned public. Holds: S4, rule 5 (covers, not equals). Turns green with: A5.
// verifies: REQ-CAT-23, REQ-AUD-15
#[test]
#[ignore = "red until lane A5 merges"]
fn reserve_owned_holding_read_is_asked_of_its_owner_and_checked_to_cover() {
    red(
        "A5",
        "`holding_balance` goes to `Q`'s module under `Q`'s id. A covering balance raises nothing, a short one raises.",
    )
}

/// Entry dropped, then reassigned to `R`, then switched to a wallet, while value rests at `N`: Shape A by `R`, Shape B by `R` and the wallet arm each refused and raised, before and after a restart. With the entry restored, `Q` alone is done.
///
/// World: reserve-owned public. Holds: F2, rule 7, G6(b). Turns green with: A2+A5.
// verifies: REQ-CAT-23, INV-1
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn a_reserve_owned_entry_dropped_or_reassigned_while_value_rests_lets_no_other_provider_move_it() {
    red(
        "A2+A5",
        "Entry dropped, then reassigned to `R`, then switched to a wallet, while value rests at `N`: Shape A by `R`, Shape B by `R` and the wallet arm each refused and raised, before and after a restart. With the entry restored, `Q` alone is done.",
    )
}

/// A route through `N` with `R`'s segment out of it, chosen while `N` was operator-held, is refused at the gate once value rests there under `Q`; nothing handed over.
///
/// World: reserve-owned public. Holds: F3, rule 8. Turns green with: A5.
// verifies: REQ-CAT-23, REQ-ORD-16
#[test]
#[ignore = "red until lane A5 merges"]
fn a_route_chosen_before_the_register_switch_is_refused_at_its_out_segment() {
    red(
        "A5",
        "A route through `N` with `R`'s segment out of it, chosen while `N` was operator-held, is refused at the gate once value rests there under `Q`; nothing handed over.",
    )
}

/// The reader's `to` is another address, or there is no public movement: Shape A and Shape B by `Q` are refused before the question.
///
/// World: reserve-owned public. Holds: F1, G14, closing's comparison, rule 6 (checked address). Turns green with: A2+A5.
// verifies: REQ-AUD-15, INV-1
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn reserve_hand_on_whose_into_segment_closed_elsewhere_fails() {
    red(
        "A2+A5",
        "The reader's `to` is another address, or there is no public movement: Shape A and Shape B by `Q` are refused before the question.",
    )
}

/// Across a restart, one start is written, from effect 2's answer.
///
/// World: reserve-owned public. Holds: F4, rebuild bound by transaction. Turns green with: A2+A3.
// verifies: REQ-ORD-40
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn refused_then_started_on_the_same_linked_order_rebuilds_from_the_bound_answer() {
    red(
        "A2+A3",
        "Across a restart, one start is written, from effect 2's answer.",
    )
}

/// At node `M` (operator-held), into-segments with a statement grade and with a public record, each with no `held`: the next segment out of `M` is handed over as on `m4`, and nothing is raised by rule 7 or rule 8.
///
/// World: reserve-owned public. Holds: C1, rules 7 and 8 scope. Turns green with: A5.
// verifies: REQ-CAT-23
#[test]
#[ignore = "red until lane A5 merges"]
fn routing_out_of_an_operator_held_node_is_unchanged_with_no_kept_holder() {
    red(
        "A5",
        "At node `M` (operator-held), into-segments with a statement grade and with a public record, each with no `held`: the next segment out of `M` is handed over as on `m4`, and nothing is raised by rule 7 or rule 8.",
    )
}

/// Live entry `Reserve { Q }` and no `held`: Shape A by `Q` and by `P`, Shape B by `Q` and by `P` (tied by Brought), and `P`'s out-segment at the gate are each refused before the question, log unchanged. `held_not_kept` was raised at the settlement.
///
/// World: reserve-owned public. Holds: R2-2, rule 7 (absent permits nothing), QA10. Turns green with: A2+A5.
// verifies: REQ-CAT-23, INV-1
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn a_settled_into_segment_with_no_kept_holder_lets_no_reserve_move_the_value() {
    red(
        "A2+A5",
        "Live entry `Reserve { Q }` and no `held`: Shape A by `Q` and by `P`, Shape B by `Q` and by `P` (tied by Brought), and `P`'s out-segment at the gate are each refused before the question, log unchanged. `held_not_kept` was raised at the settlement.",
    )
}

/// The start's `publisher` is `Q`'s publisher, not the public node's `None`.
///
/// World: reserve-owned public. Holds: F10, G6(b). Turns green with: A2+A5.
// verifies: REQ-AUD-15
#[test]
#[ignore = "red until lane A2+A5 merges"]
fn reserve_start_at_a_reserve_owned_node_is_labelled_with_the_owners_publisher() {
    red(
        "A2+A5",
        "The start's `publisher` is `Q`'s publisher, not the public node's `None`.",
    )
}

/// A reversal back into `N` confirmed by the ramp's word stays owed and held. Confirmed by the public read at the kept address, or by `Q`, it counts.
///
/// World: reserve-owned public. Holds: F9, rule 9. Turns green with: A5.
// verifies: REQ-CAT-23, REQ-ORD-43
#[test]
#[ignore = "red until lane A5 merges"]
fn reversal_back_into_a_reserve_owned_node_is_confirmed_only_by_its_public_read_or_its_owner() {
    red(
        "A5",
        "A reversal back into `N` confirmed by the ramp's word stays owed and held. Confirmed by the public read at the kept address, or by `Q`, it counts.",
    )
}

/// The linked route's first segment is run by another provider than `by`.
///
/// World: private. Holds: G8. Turns green with: A2.
// verifies: REQ-ORD-40
#[test]
#[ignore = "red until lane A2 merges"]
fn reserve_hand_on_whose_first_segment_is_another_providers_is_refused_before_the_question() {
    red(
        "A2",
        "The linked route's first segment is run by another provider than `by`.",
    )
}

/// Once `Q`'s `started` answer is in the log, `hand_on_taken_back` of `L` is refused by Core and by the widened row.
///
/// World: private. Holds: section 8.3.5, QA6 (take-back). Turns green with: A2+A3.
// verifies: REQ-ORD-40
#[test]
#[ignore = "red until lane A2+A3 merges"]
fn reserve_hand_on_is_not_taken_back_after_the_reserves_start() {
    red(
        "A2+A3",
        "Once `Q`'s `started` answer is in the log, `hand_on_taken_back` of `L` is refused by Core and by the widened row.",
    )
}
