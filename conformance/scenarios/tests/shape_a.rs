//! Shape A's conformance scenarios (`bloque-app/rutent#627`, section 8.5, lane A4): a stuck part's value handed on to a
//! linked order out of a reserve's own books, by the reserve's start record (`hand_on_start`), at a private node and at a
//! public node whose holding account is a reserve's own.
//!
//! Lanes A2, A3 and A5 have merged, so this file is no longer behind a feature. What the lanes' own tests and this
//! lane's real-path tests now hold is not repeated here (each is named in the PR body); what remains in this file is a
//! scenario whose body is not written yet, each `#[ignore]`d with what it waits for, or a scenario that needs product
//! code (marked `needs product code`). A scenario is removed from this file when its real-path test lands elsewhere.
//!
//! Two worlds. **Private**: one reserve at its own private ledger, which withdraws into `N` and fails its final
//! deposit (the single-reserve case). **Reserve-owned public**: a public node `N` whose holding account the operator's
//! register names as reserve `Q`'s own, which `Q` declares; a ramp `P` settles into `N`, paying `Q`'s address; a second
//! reserve `R` has a tuple from `N`, admitted only in the rule-off of the routing rule; an operator-held public node
//! `M` sits beside it with its plain wallet. The scenario kit has no reserve-owned public node today (`World::of`
//! builds one publisher per provider and no register of reserve-owned accounts), which is what the bodies below wait
//! for. The note's Next case (two providers of one publisher at one private node) is recorded as a gap in the F-020
//! notes, as #628's review asks.
//!
//! Each scenario names, in its comment, the note's guard or condition it holds.

/// The marker body of a scenario whose steps are not written yet: states which lanes it waited on, all merged now.
fn red(lanes: &str, steps: &str) -> ! {
    panic!("not written: lanes {lanes} merged; steps to write: {steps}")
}

/// The whole path: question, one `hand_on_start`, the reserve's record, done, `handed_on`, `route_chosen`, `ReserveStart`, and the linked order's first segment by the reserve handed over.
///
/// World: private. Holds: G1-G12. Turns green with: A2+A3.
// verifies: REQ-ORD-40, REQ-ORD-43
#[test]
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
fn operators_hand_on_from_a_reserve_at_its_private_node_starts_the_linked_route_on_the_reserves_record()
 {
    red(
        "A2+A3",
        "The whole path: question, one `hand_on_start`, the reserve's record, done, `handed_on`, `route_chosen`, `ReserveStart`, and the linked order's first segment by the reserve handed over.",
    )
}

/// Real engine, `by = Q`: the reserve's party deciding, its desk moving, one actor deciding and moving, the customer deciding, and its party confirming an unknown outcome are each refused with nothing handed over. The permitted pair is done once. (In assembly_stuck.rs when it is filled in.)
///
/// World: private. Holds: two-party rule (G3, G6, G8). Turns green with: A2+A3.
// verifies: REQ-ORD-40
#[test]
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A3+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
fn only_the_owner_moves_value_from_its_reserve_owned_holding_account() {
    red(
        "A2+A5",
        "Shape A by `Q` done and by `R` refused; Shape B deliver by `Q` done and by `R` refused. Each refusal before the question, log unchanged.",
    )
}

/// The move is done for the log's amount, with the read unanswered and then over-reported.
///
/// World: reserve-owned public. Holds: S3. Turns green with: A2+A5.
// verifies: REQ-AUD-15, INV-1
#[test]
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
fn a_reserve_owned_entry_dropped_or_reassigned_while_value_rests_lets_no_other_provider_move_it() {
    red(
        "A2+A5",
        "Entry dropped, then reassigned to `R`, then switched to a wallet, while value rests at `N`: Shape A by `R`, Shape B by `R` and the wallet arm each refused and raised, before and after a restart. With the entry restored, `Q` alone is done.",
    )
}

/// The reader's `to` is another address, or there is no public movement: Shape A and Shape B by `Q` are refused before the question.
///
/// World: reserve-owned public. Holds: F1, G14, closing's comparison, rule 6 (checked address). Turns green with: A2+A5.
// verifies: REQ-AUD-15, INV-1
#[test]
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
fn refused_then_started_on_the_same_linked_order_rebuilds_from_the_bound_answer() {
    red(
        "A2+A3",
        "Across a restart, one start is written, from effect 2's answer.",
    )
}

/// Live entry `Reserve { Q }` and no `held`: Shape A by `Q` and by `P`, Shape B by `Q` and by `P` (tied by Brought), and `P`'s out-segment at the gate are each refused before the question, log unchanged. `held_not_kept` was raised at the settlement.
///
/// World: reserve-owned public. Holds: R2-2, rule 7 (absent permits nothing), QA10. Turns green with: A2+A5.
// verifies: REQ-CAT-23, INV-1
#[test]
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A5) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2) have merged; the body is not written (#658)"]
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
#[ignore = "open: the lanes it waited on (A2+A3) have merged; the body is not written (#658)"]
fn reserve_hand_on_is_not_taken_back_after_the_reserves_start() {
    red(
        "A2+A3",
        "Once `Q`'s `started` answer is in the log, `hand_on_taken_back` of `L` is refused by Core and by the widened row.",
    )
}

/// M3 (E-L4) and rule 7: value rests at a reserve-owned node for a stuck order that waits for an arm, and the operator's
/// register then drops the entry, reassigns it or moves it. `reserve_holding_changed_under_resting_value` is raised
/// once a spell, at the tick, with no segment trying to leave.
///
/// Needs product code: the gate raises `kept_not_live` only when a segment tries to start (A5's stated limit).
///
/// World: reserve-owned public. Holds: rule 7 (E-L4, M3). Turns green with: a tick-time raise (product code).
// verifies: REQ-CAT-23
#[test]
#[ignore = "needs product code: no tick-time raise when the register changes under resting value (M3, #653)"]
fn a_register_change_under_resting_value_is_raised_at_the_tick_with_no_segment_trying_to_leave() {
    red(
        "A5 (and a tick-time raise)",
        "Value rests at `N` under `Q`; the register drops, reassigns or moves the entry; one tick: a `reserve_holding` raise, once a spell, no segment having tried.",
    )
}

/// A refused reserve registration (its node not public, its owner not a provider, its address held) is shown to the
/// operator once, not once per listing and again after every restart: `reserve_registrations_refused` holds one entry
/// for it however often the owner's advertisement is listed or reopened.
///
/// Needs product code: `reserve_refused` is appended on every listing and reopen and never cleared. The refusal itself
/// is held by `a_reserve_entry_the_catalogue_refuses_is_returned_with_its_node_and_reason_and_registers_nothing`
/// (`components/core-host/src/grants.rs`).
///
/// World: reserve-owned public. Holds: L1, N1 of #646's review. Turns green with: a deduped accessor (product code).
// verifies: REQ-CAT-23
#[test]
#[ignore = "needs product code: reserve_refused is appended on every listing and reopen (N1, #654)"]
fn a_refused_reserve_registration_is_listed_once_across_listings_and_reopens() {
    red(
        "A5 (and a deduped accessor)",
        "List the owner's advertisement twice and reopen: `reserve_registrations_refused` holds the one entry.",
    )
}

/// A balance read under `Word::Reserve` is compared as a reserve's only where the node is a reserve's own account.
///
/// Needs product code: `core-audit`'s `judge` takes the reading's word at its face (N3 of #646's review). Core is the
/// only writer of a reading, and `only_a_reserves_own_account_is_read_under_the_reserves_word` (core-orch's job tests)
/// holds that writer to it; the cross-check at the comparison is not written.
///
/// World: reserve-owned public. Holds: N3. Turns green with: a cross-check at the comparison (product code).
// verifies: REQ-AUD-15
#[test]
#[ignore = "needs product code: the comparison trusts the reading's word (N3, #655)"]
fn a_reserve_word_at_a_node_that_is_not_a_reserves_own_account_does_not_suppress_over() {
    red(
        "A5 (and a cross-check)",
        "A reading under `Word::Reserve` at an operator-held node, balance over what is held: raised `Over`.",
    )
}

/// The audit's verdict, covers or short, for a reserve-owned account, through the real job: value rests at a reserve's
/// own node, the job reads the owner's balance, and the verdict is covers where the balance covers what rests and short
/// where it doesn't.
///
/// Open: the job's reading under the reserve's word is held by
/// `only_a_reserves_own_account_is_read_under_the_reserves_word` (core-orch's job tests) and the verdict by
/// `core-audit`'s own tests, but no test holds the two together; the job fixture there rests no value in `Segments`.
///
/// World: reserve-owned public. Holds: S4 at the job. Turns green with: a job fixture that rests value (#656).
// verifies: REQ-AUD-15
#[test]
#[ignore = "open: the job-level covers and short verdict for a reserve-owned account (#656)"]
fn a_reserve_owned_account_the_job_reads_is_covered_or_short_by_what_rests_there() {
    red(
        "A5 (and a job fixture that rests value)",
        "Value rests at `N` under `Q`; the job reads `Q`'s balance: covers where it covers, short where it doesn't.",
    )
}

/// Once #628's delivery path is in, the wallet arm of a delivery refuses under a kept reserve holder, as the wallet arm
/// of a hand-on does.
///
/// Open: #628 is not in m4.
///
/// World: reserve-owned public. Holds: rule 1 over #628's path. Turns green with: #628 and its guard (#657).
// verifies: REQ-ORD-40
#[test]
#[ignore = "open: #628's delivery path holds no kept-holder guard yet (#657)"]
fn the_wallet_arm_of_a_delivery_refuses_under_a_kept_reserve_holder() {
    red(
        "#628",
        "A part stuck at a reserve-owned node with a kept reserve holder: the delivery by Core's wallet moves nothing.",
    )
}
