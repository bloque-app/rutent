# A stuck order

Owned by F-033 (`T-033-01`). For the operator when an order is stuck. The operator resolves a stuck order and bears it
(`OBL-2`, `REQ-ORD-28`); how it recovers from a provider is contract, outside this runbook. What the platform adds is
that resolving takes **two actors**, so that no one person decides an outcome and also moves the value (`REQ-AUZ-4`,
ADR-0011).

## Before anything: the two actors must exist

The operator's own staff and agents must include two actors whose chains of accountable parties meet **nowhere below
the operator**: two desks directly under the operator's party, not two logins of one person, not a bot and its desk, not
two desks under one division of the operator's. Each must hold the permission for one step in the deployment's register:
`decide_stuck` for the decider, `move_stuck` for the mover. **Without them no stuck order can be resolved.** Check this
when the register is set up, not when an order is stuck: the first stuck order is the wrong day to find out.

Both steps must be stated in the operator's role, by actors that are the operator's by the register.

## How an order becomes stuck

- **No route left.** A recalculation leaves the part no route (`REQ-ORD-28`). Nothing is rolled back: no reversal is
  asked, no hold released, nothing handed over, and the value resting at the node is held there and counted against the
  ceilings in flight.
- **Over time.** A segment carried out with no final outcome is timed from when it was carried out. Past twice the p99
  of its tuple's latest settlements (or twice its advertised time until the tuple has enough of them) the part is
  declared stuck and the operator is warned (`REQ-ORD-29`).
- **A dispute over a reversal.** A part in a dispute over who carries a reversal is stuck as any is.
- A stuck part is never handed over again and never recalculated: it waits for the operator.

**The by-value-and-age view (`REQ-OPS-2`) is not built yet.** `operations/slos.md` lists it under "Still to come",
the metrics carry no stuck figure, and no transport call lists stuck orders. Today the only route is the log: the
operator learns of a stuck part from its warning and its declaration, read with `read_trail`, and takes the order id
from there.

### A stuck deposit into a private rail

A part's final deposit into a private rail closes only on the movement into the rail: one transfer of the asset and exact
amount, from the holding account in force of the node the value leaves, in the transaction the provider reported.
Resolving such a part too early could pay the same value twice. Take these in order.

1. **The deposit can still settle on its own.** The part stays declared stuck, and Core still grades its waiting deposit.
   Check **both** causes, whatever Core has raised:
   - **No source account in force** (`no_source_account`). Is there a holding account in force at the node the value
     leaves?
   - **No matching transfer** (`no_matching_transfer`). Look up the reported transaction on the network: does it hold a
     transfer of the asset and exact amount from that account? Several such transfers are raised as
     `ambiguous_movement`.

   Put the cause right where it is yours to, and let Core grade the deposit again. When it settles, the part completes
   and there is nothing to decide.

   The raise naming the cause (`rail_deposit_not_tied`) may be missing: after a restart that spans the segment's whole
   time, where the reader answers that it can't read the transaction, or where the cause was first found after the part
   was already declared stuck (the stuck watch tells once). You then get the stuck alert without the rail's own reason.
   The core host's grading lines for the segment say what it waited on.
2. **Nobody decides or moves anything while the reported transaction may still land, or has landed.** The value may
   already be in the rail, and the provider may still pay it out. Core refuses a decision while the deposit has no final
   outcome (`ValueInMotion`); do not look for a way round it.
3. **Only when it is shown that the value did not enter the rail** does the part go to "Resolving it, in two steps".
   Core takes no decision until the deposit has a final outcome, so it gets one first, by "A stuck segment's reported
   outcome: `confirm_segment_outcome`".
   - **Nobody confirms `failed` because Core raised `no_matching_transfer` or `no_source_account`, or because the reader
     sees nothing.** None of those shows that the value did not enter the rail. A wrong `failed` is what would pay twice.
   - A `failed` takes **both**: the provider's own final word that it received nothing and will not pay out, **and** the
     reported transaction looked up on the network (it failed, or holds no such transfer). If either is missing,
     escalate.
   - That call takes only a segment whose outcome is unknown. A deposit the provider answered, which waits for its
     evidence, is not one: Core reports nothing to confirm, so escalate.

## Resolving it, in two steps

1. **The decider decides** (`decide_stuck`, body `order`, `resolution`, `evidence`). It names where the value goes
   (the order's destination, or back to its origin; both are read from Core's records, never from the caller), the
   provider that moves it, and the **evidence** it relied on, by the commitments the evidence store answered when it
   kept each: at least one, each once, at least one about the order itself. A decision that names no such evidence is
   refused unrecorded.
2. **The mover moves** (`move_stuck`, body `order`, `carries_out`, the decision). A different actor, of a different
   accountable party. Only this step's permit backs the `resolve_stuck` effect. It moves the whole of what the part still
   holds, through a provider of the part, under a transaction of its own that the decision named.

A part is resolved once all its value moved. Each decision is spent by the move that carried it out, whatever the move's
outcome.

**A reversal still owed when the part is resolved.** When a resolution moves all of a stuck part's value (a hand-on that
delivered it, for example, to the order's destination or back to its origin), Core records the part's `stuck_resolved`
and, from that entry alone, closes the part's owed reversals as "closed by resolution, unpaid". A resolution that moved
only part of the value writes no `stuck_resolved` and closes nothing. After the closure Core owes, asks and confirms no
reversal for the part, sends no status question to its provider, and refuses a late confirmation, naming the order, the
part and that entry; a late statement is kept in the log and completes nothing. Core writes no `reversal_completed` for
it. The reversal is closed in Core, not paid: the provider's debt still shows in the catalogue's list.

What the operator reads: the core host's journal, on the schedule's next step on that reversal, one line, `rutent-core-host:
reversal closed by resolution, unpaid order=<id> segment=<id> entry=<log>/<index>`, where `entry` is the place of the
part's `stuck_resolved` in the log (read it with `read_trail`). The core host writes the line once per run of the
host: it keeps what it has written in memory only, so the line comes again after a restart of the host (and may come
once more when the order closes). A repeat is not a new closure: it is the same entry. Nothing else shows the closure:
the customer's notices and the trail carry no separate record of it. Changing this rule is a `core-internal` contract change, under review.

### Handing a stuck part's value on to a linked order keeps the stuck order's ends

A resolution that hands the part's value on (`resolve_stuck` with a `hand_on` resolution) opens a linked order that the
**customer** accepted, as the customer's own acceptance. The operator never chooses where the money goes: the linked
order must keep the stuck order's **ends**, as the log holds them: the destination (its reserve and node), the account at
it (the beneficiary's) and the asset delivered, compared as exact ids (a difference of case is a difference). They are
the ends **in force** for the part: where the customer has since given a later authorisation for it, those are the
ones the linked order must keep. The linked order's own authorisation is read, the one its acceptance names and which
belongs to the linked order itself.

The linked order's authorisation is also held to what AMD-011 says of the acceptance: it was given by the stuck order's
requester, as its customer; it covers the stuck part alone (an authorisation naming no part covers the linked order's one
part); and it names no origin account of its own, the value starting at the holding account where it rests. The
linked order's floor is the customer's choice and is not held.

The production mover refuses a linked order that ends elsewhere, or that is not so bound, before the holding account is
asked anything, and the hand-on refuses it before anything is recorded.

- **In the mover** the move ends `Failed`, the part stays held and nothing is withdrawn. The log holds the decision,
  the move's effect and its `Failed` result, and not the reason. The reason is in the core host's journal, on its next
  tick: one line, `rutent-core-host: hand-on refused, the linked order's ends differ order=<id> part=<id> linked=<id>
  reason=<token>`. The token is one of `destination`, `beneficiary_account`, `to_asset`, `no_authorisation` (the log
  holds no authorisation to compare), `given_by`, `parts` or `origin_account`. The host writes a line once per run of
  the host for each order and reason, and holds that in memory only: a refusal not yet written when the host stops is
  not written after a restart, and the mover's refusal is always in the log's `Failed` result.
- **In the hand-on itself** (the guard that runs once the move is done, which the customer's later destination can trip:
  the move was done while the linked order kept the ends, and the customer then moved them) the reason is typed
  (`EndsDiffer`, the same words) and nothing is recorded. The schedule meets the refusal again each tick, so the same
  journal line is written for it, once per run of the host for each order and reason, not each tick. The line comes
  again after a restart of the host, and a second refusal of the same order for the same reason (another linked order,
  say) is not written again while the host runs. The tick's own read of the hand-on keeps the reason as text only.

What the rule does not hold: the other inputs the linked order's kept statement carries (a beneficiary's name, say),
which the log keeps only as a salted commitment. The deposit's account is always the held destination's: Core sets
`beneficiary.address` from the authorisation, over any input of that name, and carries every other kept input on
as it was kept.

To send the value to other ends the customer changes the destination of the stuck order's own part through its own
path (new terms, which the customer accepts), not through the operator's hand-on.

## What refuses, and what it means

The refusals are the control working; do not look for a way round one.

- **The mover is the decider's**: the same login, another login of the decider's party, a login stating another party,
  a bot whose party acts for the decider's, or a person of the operator's party that the decider's chain reaches. Refused
  at the move, its refusal recorded. The mover is on another desk.
- **The decider or the mover is the holder's.** The provider holding the value never decides, and a decider whose chain
  reaches the holder's, or meets it below the operator, is refused.
- **Either is the order's customer's**, directly or along a chain (a holding company counts as the customer).
- **The mover is a provider the log does not tie to the order** (its origin reserve, a provider of a segment on the
  route, or the holder of a holding account its value rested at). A decision whose mover the log ties to nothing is
  refused.
- **Nothing is decided or moved while value is in motion.** A segment handed over with no final outcome holds the part
  back; one move of a part at a time, and a move is finished only by its own mover.
- A caller that is not the operator, or whose login the revocation list names, reaches nothing.

## A move whose outcome is unknown

The part stays held: nothing more is decided or moved for it. The settling of an unknown move is also on two actors'
word: its mover reports the outcome and another actor, of another party and login, confirms the report or declines it on
its own evidence. A decline settles nothing and frees nothing; a new report is admitted only after it.

Three transport calls carry these steps (`components/core-host/src/calls.rs`). Each statement travels as standard base64
of a provider's signed statement; Core parses and verifies it and records it, and the caller never says what it states.

1. **Report.** The mover calls `report_stuck_outcome` with `order`, `carries_out` (the decide step's decision), `outcome`
   (`done` or `failed`) and `statement`, the provider's own signed word about the move. A permitted report answers
   `awaits_confirmation` with its `report` version. It settles nothing: the part stays held.
2. **Confirm or decline.** An actor of another party and another login than the mover takes the report's `version` from the
   mover's answer, and reads its `outcome` and the receipt of the evidence it names (`evidence`) from the audit trail
   (`read_trail`), in the entry whose `call` is `report_outcome`, under its `request`. It then calls
   `confirm_stuck_outcome` or `decline_stuck_outcome` with the same `order` and `carries_out`, that `report` (`outcome`,
   `version`, `evidence`) and a `statement` of its own, which is not the one the report rests on and not from the
   report's own party. A confirmation settles the move and frees or resolves the part as the outcome says. A decline
   settles nothing and frees nothing; a new report is then admitted, and the declined one is not.

Each answers with the refusal's reason when Core does not take it: a statement that is not taken as evidence, a report
already standing, one actor doing both, or an actor holding no permission (`MoveStuck` to report, `ConfirmOutcome` or
`DeclineOutcome` to answer). The transport checks no permission of its own: policy does.

**What a refused call leaves on the log.** Core takes the statement as evidence before the engine is asked about the
actor, because the engine's question names the evidence's receipt. A call the engine refuses (or one by an actor who is
not the mover) therefore still leaves the provider's statement on the log, and no report, confirmation or decline. A
statement that is not taken (not a statement, not the provider's, outside the order) leaves nothing.

### A stuck segment's reported outcome: `confirm_segment_outcome`

When Core declares a part stuck, its schedule reports the outcome of a stuck segment's move, from the provider's answer it
kept, to the segment's mover (`AC-6`). That report settles nothing until another actor confirms it. The call that does it
is `confirm_segment_outcome` (`components/core-host/src/calls.rs`, contract `operator-transport` 3.0.0).

- **A report that rests on a refusal.** A provider's refusal of a move left unknown settles nothing and reads as
  unknown: an answer doesn't say which run of the operation made it, and a provider may refuse only a repeat.
  - A refusal that lifts at a known time files no report: the move stays unknown.
  - A final refusal is reported as failed, so that a move that was really refused can be closed, only while no settled
    or failed answer is kept, and no result of the move's provider that Core doesn't accept. Core writes, with the report and again with its confirmation: `the provider refused a
    repeat: that doesn't say what became of the original`. Before confirming such a report, check what became of the
    original; where the value may have moved, **stop and escalate**.
- **A failed report is never confirmed while the move's own provider says it settled**, whatever the report rests on:
  confirming it answers `not_done`: `its provider has since answered: decline this report`. Decline it with
  `decline_segment_outcome`: the body of `confirm_segment_outcome`, naming the same report, on another maker's
  statement, by a login permitted `DeclineOutcome` that is neither the mover nor the segment's provider. The `done` is
  then reported by itself.
- **A result Core doesn't accept stands against a failed report too.** Any result of the move's own provider about the
  move's transaction does, unless it says plainly `failed`, `refused` or `unknown`: a settled one that fails a check
  (amounts, fee asset, remainder, quote and slippage), one whose body can't be read, and one kept earlier that can no
  longer be verified or read back. It settles nothing. No
  `failed` is reported, and confirming one answers `not_done` with its own reason, naming the check, for example `its
  provider says it settled, but on terms Core doesn't accept: its fee is in another asset than the one taken in`. A
  statement named by a confirmation or a decline counts here as one the provider sent.
- **A move its provider answered both `failed` and `settled`.** No `failed` is reported, whichever was kept first, and
  the status answer settles nothing by itself: the move waits for a second actor. The report's line, the confirmation's
  and the decline's say `its provider also said failed: check the movement outside the provider`. Check where the value
  is before confirming. The metric `rutent_contradictory_answers_total` and the alert `ContradictoryAnswers` count
  these moves (`operations/slos.md`). A `failed` report made before the `settled` arrived still stands: decline it.
- **Moves with no way out today.** A move whose value did not move, and which its provider answered both `failed` and
  `settled`, or settled on terms Core doesn't accept: no `failed` is reported or confirmed for it, and there is no
  movement a `done` should rest on. One settled only on terms Core doesn't accept has no way out where the value did
  move either, until its provider sends a result that counts: a `done` is reported only on such a result. **Stop and
  escalate.** Nobody declines or confirms to gain time. Declining a report that rests on a final refusal doesn't get it
  made again: the same refusal is the same kept statement, and a final refusal ends the repeats. A move refused with a
  refusal that lifts at a known time, by a provider with no safe retry and no status query, has no way out either: Core
  can't ask again, so it stays unknown, with no report. **Stop and escalate.**
- **Who may call it.** An operator login, listed in the register of actors, that holds `ConfirmOutcome` for that login.
  The confirmer is another actor than the mover (another party and another login) and than the segment's provider (not
  the provider's module, and not an actor of the party that publishes it).
- **The body**, beside `role`: `order`; `segment` (the segment whose move's outcome is unknown); `report` (`outcome`,
  `done` or `failed`; `version`; `evidence`, the receipt of the statement the report rests on), read from the schedule's
  report in the audit trail as for `confirm_stuck_outcome`; and `statement`, the confirmer's own, in standard base64:
  another statement than the report's, by another party than the report's. It carries no `carries_out`.
- **The answer** is the one of `confirm_stuck_outcome`: `carried_out` once the segment is settled, `not_permitted`
  where policy refuses, `not_done` with the reason otherwise.
- **Failed** takes the path it always took: the segment ends failed, its value still held, and the part can be decided.
  **Done** settles the segment only on the provider's kept settled answer, graded through `CMP-EVIDENCE`: an answer
  that does not grade yet, or grades below the evidence floor on the segment's tuple, settles nothing (`Ungraded`): no confirmation, result or settlement is recorded (the statements
  the grading read stay in the log, as any grading keeps them) and the report stands, to be confirmed again once it
  grades.
- **Done after a key was retired.** The statement a `done` report names is judged at the confirmation as it was for the
  report: with the key as it was, where the log verified it as the provider's when it took it. A key the provider has
  retired since holds no confirmation back. A statement the confirmer hands in is judged with today's keys.
- **Done on the provider's own statement, after a key was retired.** Here the handed-in statement is the report's own,
  so once the provider has retired the key it signed with, it is refused (`NotEvidence(Unattributable)`). Ask the
  provider for its answer again, so it signs with the key it lists today, and hand that one in. Without it, or another
  maker's statement, the move stays open: nothing else closes it.
- **Done on the provider's own statement.** The confirmer's `statement` may be the report's own evidence, the moving
  provider's settled answer, for a done only (`REQ-AUZ-4`). It settles the segment only where the provider declares a
  public record, the answer grades at grade 1 on the network's record, and the movement went to the registered holding
  account in force of the node the route pays into. The registered side of that comparison comes from the register,
  never from the reader; the destination it is compared with is the movement's as the reader reported it.
  - After a start of Core this needs no completed tick: the confirmation holds the kept answer its report names itself.
    If it is refused with `ReportersOwnParty`: **stop and escalate**; don't retry.

  What the answer can be:
  - `NoRegisteredAccountToHoldItTo`: the segment pays into no node with a registered account that has an address (a
    final deposit, a node taken off the public list, a node with no account in force, an account with no address).
    Refused before any reader is asked. Listing the node again also opens it to new orders, so it is a decided change,
    never a quick fix to get one confirmation through.
  - `Ungraded`: nothing ties the movement at grade 1. On the provider's own statement this can **also** mean the value
    went to another address, or that the node's account was registered anew since the value moved, since Core asks the
    reader for the transfer into the account in force.
  - `NotToTheRegisteredAccount`: a movement was tied, and its destination isn't the registered account in force.
  - In each case no evidence entry, no confirmation, no permit and no result is recorded (reads and questions asked may
    be on the log), policy is asked nothing, and the report stands.
  - **Before retrying** after `Ungraded` or `NotToTheRegisteredAccount`: look up the reported transaction on the
    network and compare its destination with the node's registered account, the whole address (all 40 hex digits on an
    EVM network), never a prefix or suffix. If they differ, **stop and escalate**: don't retry, and don't register an
    account to make it pass.
  - **Recovery** where the account was registered anew after the value reached the old one:
    - Confirm on another maker's statement, where one exists.
    - Otherwise, **stop and escalate**. Nobody registers the old address again.
  - **No intake pause.** Core has no node-level control that stops new orders into a node while the node stays listed.
    Taking the node off the public list, or its network off the list of networks, blocks the confirmation itself
    (`NoRegisteredAccountToHoldItTo`, or grading stopping short), and an order already accepted can still be handed into
    the node. Taking the providers that pay into the node out of the catalogue is a coarser lever: it stops new
    hand-overs to them, but would likely also block the confirmation where one of them is the moving provider. A
    node-level pause of intake is a possible future change.
  - **Before registering another holding account for a node:** check that no movement into that node is unsettled: no
    segment handed in and not settled, and no confirmation pending. If there is one, wait. Core doesn't check this for
    you.
  - The check compares addresses only: it does not detect a new holder registered at the same address.
  - A confirmation on the provider's own statement, once recorded, stays on the log.
    An older Core (one without the own-statement confirmation) does open a log holding such a confirmation, because opening a log doesn't run the admission rules over the entries already on it; starting one on it is forbidden.
    The control of #721's upgrade test (CI run 51255721908, head `f903fa382d910c8f05b7ae15201ab553d57d566c`) recorded Core `318191bb`
    opening such a log with the same state, asking no status question and moving no value over six ticks, keeping the
    segment settled once, and refusing a second confirmation (`Resolve(NotUnknown)`).
- **The report's statement not held**: a `done` answers `ReportStatementNotHeld`, with why, where the statement the
  report names can't be held as evidence now, and nothing is confirmed. `Append`: the log didn't take an entry; confirm
  again once it takes entries. Any other reason (`Unattributable`, say: it doesn't verify, and the log didn't verify it
  when it took it): **stop and escalate**. `ReportStatementNotKept`: Core keeps no statement of the move under the
  receipt named; read the report again and name its evidence. `ReportMoveNotUnknown`: the move is not one whose
  outcome is unknown. Either one still answering on the report's own evidence: **stop and escalate**.
- **Refused**: the same actor as the mover (`SameParty`, `SameLogin`) or the segment's provider
  (`ConfirmerIsProvider`), on the provider's own statement too; no grant (`not_permitted`); a version or evidence other than the report's now standing
  (`NotTheReport`); a segment whose outcome is not unknown, which a settled one is (`NotUnknown`); an order Core did not
  start (`NotStarted`); a statement that is not taken as evidence. A report is confirmed once: a second confirmation
  settles nothing.
- **The log line.** Each call prints one line on the host's standard error, naming the login that confirmed, the report's
  version, the segment and the order, and what it came to.

## Drills

| Drill | Where |
|---|---|
| One actor attempting both steps is refused, in each of the ways above; a person on another desk moves it | `components/core-authz/src/stuck/tests.rs`: `one_actor_attempting_both_decide_and_move_is_refused` |
| A stuck order is resolved through the production mover on the real engine's permits for both steps; a mover reaching the decider's chain, one holding no permission to move, and the holder's desk each get nothing | `conformance/scenarios/tests/assembly_stuck.rs`: `stuck_order_of_the_assembled_core_is_resolved_through_the_mover_and_the_real_engine` |
| An unknown move's report stands and frees nothing; a second report is refused while it does; a confirmation resting on the reporter's own party is refused and the part stays held; a statement that is no statement is no evidence | the same file: `unknown_move_is_held_after_a_report_and_is_never_freed_by_its_own_party_through_core`, `second_report_is_refused_while_one_stands_through_core` |
| Each of the three calls is dispatched by its name and takes its body; an order Core did not start has no stuck part; a statement that is not standard base64, an extra or missing field or an outcome of `unknown` is refused as malformed; a login the register does not list reaches none | `components/core-host/tests/stuck_calls.rs` |
| A stuck segment's reported outcome is confirmed by another actor, failed or done, once, on the exact report, never by the mover or the provider, and only under the grant | `conformance/scenarios/tests/simulated_faults.rs`: `confirmation_by_the_mover_or_the_segments_provider_is_refused`, `confirmation_without_the_confirm_outcome_grant_is_refused`, `confirmation_of_another_version_or_evidence_than_the_reports_is_refused`, `a_done_report_settles_only_on_the_providers_answer_graded_through_cmp_evidence`, `a_report_is_settled_once_and_a_second_confirmation_settles_nothing`, `a_failed_report_is_confirmed_exactly_as_before`; the call itself in `components/core-host/tests/stuck_calls.rs` |
| An unknown move across two parties (a reserve, an exchange, a second reserve, three publishers): the mover's report rests on the reserve's statement, another actor's confirmation on the exchange's settles the move, a decline holds the part and the declined report is not admitted again | `conformance/scenarios/tests/assembly_stuck_parties.rs`: `report_then_confirm_on_another_partys_statement_settles_the_move_through_core`, `report_then_decline_on_another_partys_statement_holds_the_part_through_core` |
| The two commands are Core's entry points: an order Core did not start has no stuck part, the decider never moves its own decision, a permitted move is carried out once | `conformance/scenarios/tests/assembly_stuck.rs`: `stuck_command_is_a_core_entry_point` |
| An operator's hand-on is refused before the wallet is asked where the linked order ends at another account, another destination or another asset; the same ends keep; the customer's own new destination is unchanged | `conformance/scenarios/tests/stuck_hand_on.rs`: `hand_on_to_a_linked_order_ending_at_another_account_is_refused_before_the_wallet_is_asked` (and its destination, asset, node and case twins), `the_linked_orders_ends_are_held_to_the_stuck_orders_one_refusal_each`, `the_linked_authorisation_is_bound_to_the_linked_order`, `hand_on_to_the_ends_the_customer_moved_away_from_is_refused` and `hand_on_to_the_ends_the_customer_moved_to_is_carried_out`, `the_linked_authorisation_is_the_requesters_for_the_stuck_part_alone_with_no_origin_account_of_its_own`, `the_hand_on_itself_refuses_ends_that_differ_and_records_nothing`; the journal line in `components/core-host/tests/timer.rs`: `a_hand_on_refused_for_its_ends_is_written_with_the_reason`; `the_reserve_arm_refuses_a_linked_order_ending_elsewhere_before_the_reserve_is_asked`; `conformance/scenarios/tests/hand_on.rs`: `customers_new_destination_is_taken_from_where_the_value_sits` |
| A reversal owed when the part is resolved is closed by its `stuck_resolved`, and only by it: no ask, status question or confirmation after it, a late statement kept and refused, the same closure after a restart, no `reversal_completed`, and a part with no `stuck_resolved` keeps its owed reversal; what the real resolve step writes is what the reversals read; the host's journal line names the entry | `components/core-orch/tests/reversal.rs`: `an_owed_reversal_is_closed_by_a_resolution_that_moved_all_the_value`, `no_provider_status_question_goes_out_after_the_closure`; `components/core-orch/src/stuck/mod.rs`: `what_resolve_writes_is_what_the_reversals_read_as_the_closure`; `components/core-host/tests/timer.rs`: `a_reversal_closed_by_its_resolution_is_written_once_with_the_entry_that_closed_it` |

The drills run against the assembled Core, not the deployment: the standalone deployment runs no stuck order until
`T-030-02`'s order paths. The PLAN's drill name for the two actors whose chains meet nowhere below the operator is
covered by the first two.

## Not covered here

Provider recovery (contract) and a stuck order's notice to its customer.
