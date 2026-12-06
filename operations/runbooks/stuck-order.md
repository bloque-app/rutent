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

**The transport does not carry these steps yet.** Its calls for a stuck order are `decide_stuck` and `move_stuck`
alone (`components/core-host/src/calls.rs`): reporting and confirming an unknown outcome are in Core's entry points and
policy, with permissions in the register (`ConfirmOutcome`, `DeclineOutcome`), but no call reaches them over the
transport. Until one does, a move that comes back unknown cannot be settled by the operator through the transport. This
runbook cannot give steps for it, and the gap is raised with the engineer; this line changes when a row exists.

## Drills

| Drill | Where |
|---|---|
| One actor attempting both steps is refused, in each of the ways above; a person on another desk moves it | `components/core-authz/src/stuck/tests.rs`: `one_actor_attempting_both_decide_and_move_is_refused` |
| A stuck order is resolved through the production mover on the real engine's permits for both steps; a mover reaching the decider's chain, one holding no permission to move, and the holder's desk each get nothing | `conformance/scenarios/tests/assembly_stuck.rs`: `stuck_order_of_the_assembled_core_is_resolved_through_the_mover_and_the_real_engine` |
| The two commands are Core's entry points: an order Core did not start has no stuck part, the decider never moves its own decision, a permitted move is carried out once | the same file: `stuck_command_is_a_core_entry_point` |

The drills run against the assembled Core, not the deployment: the standalone deployment runs no stuck order until
`T-030-02`'s order paths. The PLAN's drill name for the two actors whose chains meet nowhere below the operator is
covered by the first two.

## Not covered here

Provider recovery (contract), the settling of an unknown move (above), and a stuck order's notice to its customer.
