# Halting publishing and upgrades in an incident

Owned by F-033 (`T-033-01`). For the operator when an incident means no new release should reach the platform and no
staged one should go in force (`REQ-OPS-3`).

## What there is, and what there is not

**There is no halt switch and no halt call.** A release gets in by three catalogue changes, each a permission of its own
(`REQ-AUZ-6`): `change:accept_module`, `change:admit_release` and `change:promote`. The operator's login holds them
by the deployment's register of permissions (`registers.permissions` of the core host's settings). Halting is taking
those three out of the register and starting the core host again.

Do not use `grant_permission` or `revoke_permission` for this: over the transport they grant and revoke a *read* of the
log, for a regulator or a checker, and touch none of the three.

## Halting

1. In the settings, remove the three entries from `registers.permissions` for each login that holds them. Leave
   `change:roll_back`, `change:withdraw_release`, `change:revoke_release` and `change:declare_exploited`: the incident
   is likely to need them, and none of them lets a release in.
2. `rutent-core-host check SETTINGS`. It opens nothing and writes nothing; do not start on settings it refuses.
3. Stop and start the core host on the new settings (the restart runbook). **A restart admits again, from the release
   store, every release already accepted, and asks no permission to do it**, so what is in force stays in force
   (drill below). Only a release held at start, which needs a new permitted admission, cannot be admitted while the
   halt lasts; the start-up lines name it, and that is as intended. The same goes for the releases held after an
   unclean end: they wait on `change_release` with `confirm`, which the halt does not remove, so they can be confirmed
   (`change:confirm_releases` is a permission of its own, and not one of the three).

From the restart on: a new release is refused at its admission, a waiting one cannot be accepted, and a staged one
cannot be promoted. Each refusal is a `not_done` answer.

## What is already staged

A release staged beside the one in force stays staged. For each:

- `roll_back` (`provider`, `version`) takes the staged version out, leaving the one in force where it is.
- `change_release` with `withdraw` (`version`) takes back a release still waiting for its acceptance.
- If a version in force is the problem, `change_release` with `revoke` or `declare_exploited` (`REQ-MDL-20`).

## Ending the halt

Put the three entries back, `check`, restart. Nothing else changes; the releases staged meanwhile are the operator's to
promote or roll back as before.

## Drills

| Drill | Where |
|---|---|
| The settings without the three permissions: the host starts, what is in force stays in force, a new release and a promotion are each refused, a roll-back still works | `components/core-host/tests/joined.rs`: `halted_deployment_admits_and_promotes_nothing_and_keeps_what_is_in_force` |
| A promotion and a roll-back across a restart | the same file: `promoted_release_stays_in_force_across_a_restart`, `rolled_back_release_leaves_the_one_in_force_across_a_restart` |

The drill runs the real core host in process on a deployment's settings, not the deployed one.

## Not covered here

A halt that takes effect without a restart: there is none yet, and a restart of the core host is a pause in everything
it serves. The halt of a provider's own publishing on its side; this stops only what reaches the platform. A halt of
value moving (that is a provider's grant, not a release).
