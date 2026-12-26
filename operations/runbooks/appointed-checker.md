# The appointed checker

Owned by F-033 (`T-033-06`). For the operator, and for the checker the operator appoints (`REQ-AUD-10`, `OBL-4`,
`THR-100`): who checks the log against the checkpoints, what it keeps, how it runs the check each period, and what the
operator does with a finding. The checker for v0 is **Bloque's own compliance staff, named here by role**
(`m4-appointed-checker`: an implementation detail of the operator's); the people are in the operator's private
repository, never here.

## What is built, and what is not

- **Built:** the means. `audit-check` (`components/core-audit/src/bin/audit-check.rs`, `M3`) checks the log's history
  against the checkpoints a checker holds, reading three files and its arguments and nothing else (no environment, no
  network, no key it signs with). The publication point writes each checkpoint and its opening where the checker reaches
  them (`T-030-05`).
- **Not built:** the appointment's record. The plan is a new kind of log entry that names the checker's role and the log
  keys it checks under, written by the core host at start from its settings when it differs from the last one recorded,
  and published at the publication point (`REQ-AUD-10`: recorded, and named to customers and providers). Until it
  is, **nothing in the log or at the publication point says who the checker is**: the appointment is the operator's own
  record, and the release record (`T-034-02`, not started) names the checker by role.

## What the checker keeps

The checker keeps its own copies, apart from the operator, of what it received, as it received it and when:

1. **Each checkpoint**, from the publication point's `checkpoints/<tick>.json`.
2. **Each opening**, from `openings/<tick>.json`. The openings are kept apart at the publication point because a
   published salt lets anyone holding a root test a checkpoint against it (`THR-130`): the checker alone is to be given
   the reach to them (the hosted publication point is `T-030-12`'s, the operator's infrastructure in its private
   repository; nothing in this repository enforces it).
3. **The log's public key** the checkpoints are checked under, and the log's name and the schedule (`checkpoints.first`,
   `checkpoints.every_seconds` of the core host's settings).
4. **The history**: a copy of the log, one record to a line, taken from the log's copy off the core host (the setting
   `log.copy`), never from the host's own store.

The publication point is write-once: a file there with the same bytes is a no-op, one with other bytes is refused, so a
tick has one word (`operations/runbooks/backup-and-restore.md`, operator case 2). A checker that keeps its own copy as
it received it can tell if what is published later differs.

## The check, each period

Once a period of the checkpoint schedule, the checker runs, over its own copies:

```text
audit-check --history FILE --checkpoints FILE --openings FILE
            --key PUBLIC_KEY --log NAME --first TIME --every SECONDS (--through TICK | --now TIME)
            [--from TICK] [--evidence DIR --deployment NAME --operator-key PUBLIC_KEY]
```

`--checkpoints` and `--openings` are the checker's copies, a checkpoint or an opening to a line. `--now` makes the last
tick owed the last whose period has ended; `--from` is the tick the checker's watch began at. `--evidence` is the
operator's evidence store's directory, read and never written: with it each `verified` entry is held to the statement
kept behind it; **without it the output says so**, and a clean run is not taken for more than it checked.

Exit status: **0**, the history holds against every checkpoint, none is missing; **1**, it found something, each finding
on its own line; **2**, it could not run (a file it could not read, an argument missing). A 2 is not a clean run.

**A missing checkpoint or a missing opening is a finding** (`F-022`'s notes), not a gap to wait on: a tick whose period
has ended and whose checkpoint the checker does not hold is reported at the next run. That is how a checkpoint the
operator withheld, or failed to publish, shows (`OBL-8`).

## When there is a finding

- **A checkpoint or opening missing for a tick:** look at the publication point and at `CheckpointPublicationLate`
  (`operations/slos.md`): a file in a tick's place that is not the checkpoint stops every later publication
  (`operations/runbooks/backup-and-restore.md`, operator case 2), and the host's standard error names it. Do not edit a
  checkpoint; the point is write-once, and a second word for a tick is refused.
- **The history does not hold against a checkpoint:** the log was rewritten, or the checker's history is not the log's
  copy. Check the copy against the log (`LogCopyBehind`), then stop and go to the owner: this is the finding the checker
  exists for (`THR-100`, `REQ-AUD-9`), and the operator does not repair it.
- **`NotBorneOut`, `StatementLost`, `MarkWithoutItsErasure`, `MarkedYetFiled`** (with `--evidence`): a verified entry
  its kept statement does not bear out, or an erasure the log did not decide. The statement's erasure is decided by the
  `erase_statement` call; an erased entry prints apart as `erased:` and is not a finding.

## Drills

| Drill | Where |
|---|---|
| The checker's tool runs from the history, the checkpoints and the openings alone: clean for the honest history, the finding named for a rewritten one, neither for what it cannot read | `components/core-audit/tests/checkpoints.rs`: `checkers_tool_runs_from_the_history_and_checkpoints_alone` |
| The appointed checker runs `audit-check` on the checkpoints the deployment publishes, and a checkpoint withheld from it shows as missing at its next run | on the deployment: not run yet, its own pull request (`T-033-06`), which builds `audit-check` in the deployment's workflow |

## Not covered here

The appointment's record and a customer's reading of it, which wait on the appointment's log entry (a `core-internal`
change, `DEC-20`); the release record's line for the checker (`T-034-02`); who the people are (the operator's private
repository); and a checker outside rutent's crates that holds only the log (R-DOMAIN and R-REPEAT stay accepted as
recorded, `F-022`'s notes, `F-025`).
