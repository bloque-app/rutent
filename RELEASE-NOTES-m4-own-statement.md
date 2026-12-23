# Release notes: the m4-own-statement line

## What the line is

The line is commit `318191bb746dddeef27e2c80c36f150df22ae27b` plus four changes, in this order:

- #718: confirming a stuck segment's `done` checks the evidence floor of the segment's tuple.
- #719: a stuck segment's `done` may be confirmed on the moving provider's own statement, at grade 1: a public record, whose movement reached the registered holding account of the node the route pays the segment into.
- #720: the documentation of that confirmation and of its recovery.
- #722: the documentation's correction: an older Core does not refuse a log holding an own-statement confirmation, and the wait for a schedule tick before such a confirmation.

The line carries nothing else. Outside the conformance tests and the notes, each change is the same as its merge into m4.

This line is a release line only. It is never merged back; m4 stays the main line.

## What to know before running it

- **On this line, a confirmed failure doesn't end the segment on the platform.** Core records the segment as failed, but the platform still holds it in flight. That is the base's own behaviour. A later line ends the segment on the platform.
- **An older Core (one without the own-statement confirmation) does not refuse a log holding such a confirmation; never start one on it.**
- After any start of Core, wait for one completed schedule tick before confirming a done on the moving provider's own statement. A confirmation that Core handles before it has taken the provider's kept answer again is refused and settles nothing. If it is refused with `ReportersOwnParty`: stop and escalate; don't retry.
- Before registering another holding account for a node, check that no movement into that node is unsettled: no segment handed in and not settled, and no confirmation pending. Core doesn't check this (`operations/runbooks/stuck-order.md`).

## How the move between Cores is tested

The `upgrade-across` workflow runs `conformance/upgrade/run.sh`. It writes logs with Core at one revision and opens them with Core at another, in separate processes, through Core's own file store. The revisions are the base, this line's head and m4's head. `conformance/upgrade/upgrade_probe.rs` lists the cases and the probe's limits.
