# Halting publishing and upgrades in an incident

Owned by F-033 (`T-033-01`). For the operator when an incident means no new release should reach the platform and no
staged one should go in force (`REQ-OPS-3`).

## What there is

**A halt is a call, and it needs no restart** (`T-030-19`). Three catalogue changes let a release reach the platform or
go into force, each a permission of its own (`REQ-AUZ-6`): `change:accept_module`, `change:admit_release` and
`change:promote`. From a permitted `halt` on, Core refuses all three, each with a `not_done` answer, and nothing else
stops: orders in flight, reads, stuck-order calls, `roll_back`, `withdraw`, `revoke` and `declare_exploited` all go on.

The halt is the log's. It is a recorded decision, so it names who halted and when, it survives a restart with nothing else
to store, and a log the host can't read counts as halted.

Both calls are of the operator transport and take only `{"role": "operator"}`:

| Call | Permission | Who |
|---|---|---|
| `halt` | `change:halt` | One person, whose login the register lists for it |
| `lift_halt` | `change:lift_halt` | Two actors of different desks: the first proposes, the second confirms |

The deployment's register lists `change:halt` for the logins that may halt, and `change:lift_halt` for those that may lift.
Give `change:lift_halt` to at least two logins on different desks, or no halt can be lifted.

## Halting

1. Call `halt` as a login that holds `change:halt`. The answer is `done` with the decision's receipt. Nothing restarts.
2. Check: a release's `admit_release` and `promote` now answer `not_done`, and the metrics file says
   `rutent_publishing_halted 1` (alert `PublishingHalted`, `slos.md`).
   An answer of `not_done` with class `not_permitted` to an admission, an acceptance or a promotion while
   `rutent_publishing_halted` is 1 **is the halt**, not a missing permission in the register: the halt refuses with the
   same class a missing permission does.

Halting again while halted is allowed, and cancels a pending proposal to lift.

## What is already staged

A release staged beside the one in force stays staged. For each:

- `roll_back` (`provider`, `version`) takes the staged version out, leaving the one in force where it is.
- `change_release` with `withdraw` (`version`) takes back a release still waiting for its acceptance.
- If a version in force is the problem, `change_release` with `revoke` or `declare_exploited` (`REQ-MDL-20`).

## Ending the halt

Lifting takes **two actors whose chains meet nowhere below the operator**: two desks directly under it, not two logins of
one desk (`REQ-AUZ-4`, the rule a stuck order's two steps are held to). The halter may be either of the two, never both.

1. The first actor calls `lift_halt`. It is recorded as a proposal, and the metrics file says `rutent_halt_lift_proposed 1`
   (alert `HaltLiftProposed`).
2. The second actor, on another desk, calls `lift_halt` **within 15 minutes** (as long as a session lasts). It ends the
   halt: releases are admitted and promoted again, and nothing else changes; the releases staged meanwhile are the
   operator's to promote or roll back as before.

After the 15 minutes the proposal is gone: `rutent_halt_lift_proposed` goes back to 0 and the halt stands. A confirmation after them is itself a new proposal, and a new `halt` cancels a pending proposal: propose again.
The same actor calling `lift_halt` twice is refused as the same actor. A `lift_halt` when nothing is halted is refused.

## Drills

| Drill | Where |
|---|---|
| A halt with no restart: admission and promotion refused, roll-back still works, a tick runs | `components/core-host/tests/halt.rs`: `a_halt_with_no_restart_refuses_admission_and_promotion_and_leaves_the_rest_open` |
| The halter alone cannot lift, two desks can | the same file: `the_halter_alone_cannot_lift_and_two_actors_of_different_desks_can` |
| A halt and a pending lift survive a restart | the same file: `a_halt_survives_a_restart_and_a_pending_lift_survives_it_too` |
| Halt and lift are permissions of their own | the same file: `a_halt_and_its_lift_are_permissions_of_their_own` |
| Orders and reads go on during a halt, and the alerts | the same file: `orders_and_reads_go_on_during_a_halt_and_the_host_says_it_is_halted` |
| The rules at the engine: what a halt stops, the log's state, two accountable actors, expiry | `components/core-authz/src/halt.rs` (tests) |

The drills run the real core host in process on a deployment's settings, not the deployed one. The older drill that
removed the three permissions from the register and restarted is still true of a deployment whose register lacks them
(`components/core-host/tests/joined.rs`: `halted_deployment_admits_and_promotes_nothing_and_keeps_what_is_in_force`), and
remains a way to stop publishing for good: it is a settings change, not a decision in the log.

## Not covered here

The halt of a provider's own publishing on its side: this stops only what reaches the platform. A halt of value moving
(that is a provider's grant, not a release). An expired proposal is read from the recorded time of the proposal against
the next request's, so no separate record is written for it. An order carried through to settlement during a halt is not
drilled: the drill shows orders accepted and served, not settled.

