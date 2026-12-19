# Backup and restore

Owned by F-033 (`T-033-01`). For the operator when a core host's volume, or its state machine, is lost. It covers the
state machine (`T-030-06`) and the log, the evidence store and the checkpoints from their copies (`T-030-05`). What
lives off the core host's machine (the copies' own volume, the publication point, the exports) is placed by
`T-030-12`; this runbook says what each must hold, not where it is.

## What is kept, and how far behind it may be

| What | Kept as | At most how far behind |
|---|---|---|
| The state machine | A halted export, `stm-<ms>.json` in `backup.dir`, taken by the core host between calls. Never deleted by the host. | 15 minutes (`m4-backup-window`). The window is fixed: settings that name a longer one are refused at start-up. |
| The log | A copy file (the setting `log.copy`), each record written to the store, then to the copy. | Nothing is acknowledged ahead of its own store; the copy may lag it (see below). |
| The checkpoints | A copy file (the setting `checkpoints.copy`), and the publication point. | As the log's copy. |
| The evidence store | A copy directory (the setting `evidence.copy`) that takes each statement and each erasure, so it never keeps what the store erased. | As the log's copy. |

**Signals** (`operations/slos.md`): `BackupLate` fires when no export has completed within 15 minutes: a restore then
loses more than the window. `LogCopyBehind`, `EvidenceCopyBehind` and the checkpoints' copy's figure fire when a copy
lags: a write to a copy file that failed stays failed until the core host restarts. Restart it once the copy's volume is
healthy, and do not take a restore from that copy until the signal has cleared.

## Restoring after the host's volume is lost

Everything here is done with the core host stopped. The host refuses to start on an empty store beside a full copy:
that is the guard, and it is why nothing here is done by hand to the stores.

1. **Stop the core host** and make sure no other one runs on the same stores.
2. **The log, the evidence store and the checkpoints:** `rutent-core-host restore SETTINGS`. It writes the three stores
   back from their copies, and refuses a store that holds anything ("not lost"): it never writes over one. It checks
   nothing about what the copies hold. The start does.
3. **The state machine:** `rutent-core-host restore-stm SETTINGS [BACKUP]`, the latest export by default, or a named
   `stm-<ms>.json`. The old directory is moved aside, never removed. A restore cut off anywhere leaves a marker that
   says it is importing, and the host refuses to start on it: run it again.
4. **Start the core host.** Before it takes a call, in this order, it runs the log's own checks as it opens, then the
   checkpointer's over the log, then reopens Core on the log. An order the log names that the restored state machine
   lacks (acknowledged inside the window after the export) is **held**, and a fresh hold id is recorded in the log.
5. **Release each held order** only after looking at it: `release_held`, a decided action the register permits to the
   deployment operator's login alone. Core records the effect and its result, and the order's inputs are fed from the
   first. A release cut off between its effect and its result leaves the order held: ask again, and a new decision,
   effect and result are recorded.

A host that is refused at step 4 starts nothing: its transport never listens. Read the refusal, do not clear it.

## Operator case 1: the copies lag differently

The three copies lag independently, so a restore can be taken from copies of different ages. What the start does
depends on which one is behind (proved by `copies_that_lag_differently_fail_closed_when_the_log_is_behind_and_catch_up_when_the_checkpoints_are`):

- **The log's copy is behind the checkpoints already issued over it** (it lacks its last record or more, and the
  checkpoints' copy holds a checkpoint over them). The restore succeeds, since it checks nothing, and the **start is
  refused**: the log's history no longer holds against every checkpoint already issued for it. This is the right
  answer for entries that are lost: nothing chooses between the log and the checkpoints. The operator does not edit
  either copy, and does not delete the checkpoints to make the start pass. They look for a fuller copy of the log (a
  snapshot of the copies' volume, from before the lag began),
  lose the volume again, put that copy where the setting `log.copy` names, and
  run steps 2 to 4 again. If no fuller copy exists, the records are lost; that is a decision for the owner and the
  appointed checker, taken knowing the checkpoints already published over them, not one the operator takes alone.
- **The checkpoints' copy is behind the log.** Not a hole: the host starts, the checkpointer issues again the
  checkpoints the copy lacks, to the same bytes, and the publication point is as it was, since a file there with the same bytes is a no-op. Nothing to do but start.
- **The evidence copy is behind** the log (a statement the log names is missing from the shelf). The restore does not
  repair it, and the start reports a missing statement as a finding (`EvidenceFindings`,
  `rutent_evidence_missing_statements`, `operations/slos.md`). Look for the statement at its source. This case is not
  drilled yet.

## Operator case 2: another file at a tick's place at the publication point

Publication writes each checkpoint, and its opening, to the tick's place, whole, synced and renamed, and never
overwrites: a file already there with the same bytes is a no-op, one with other bytes is refused. So if another file
sits at a tick's place (a stray write, a restore from another deployment, a tool that put a file there), **every tick
stops at that checkpoint**: nothing from it on is published or acknowledged, each tick returns the error, and `TicksFailing` fires once they fail
in a row past their bound (proved by `another_file_at_a_ticks_place_stops_publication_from_that_tick_until_the_operator_removes_it`).

What to do:

1. Read the host's standard error: it names the tick and the file.
2. **Look at the file before removing it.** It is a second word for that tick. If it is a published checkpoint of this
   log, the log or its restore went wrong: do not remove it, and take case 1's route. If it is a stray file, keep a
   copy of it for the record and remove it.
3. The next tick publishes every checkpoint from that tick on, in tick order, each with its opening, and acknowledges
   them. Nothing is restarted.

## Drills

Each runs in CI; a drill that is not run on the deployment says so.

| Drill | Where |
|---|---|
| The state machine restored onto fresh nodes, the core host up on it | `deployment/bdd/tests/backup.rs`, on the deployment |
| The log and the checkpoints restored from their copies keep every receipt and the publication point | `deployment/bdd/tests/restore.rs`, on the deployment |
| A tampered log copy restores, and the host refuses to start and never listens | `deployment/bdd/tests/restore.rs`, on the deployment |
| The copies lag differently | `components/core-host/tests/storage.rs`, against the core host only: no verb of the supervisor drops the last record of a copy yet, and a drop on a running deployment can miss the checkpoint's cover |
| Another file at a tick's place | `components/core-host/tests/storage.rs`, against the core host only |
| A copy that lags while the host runs: the signal fires, a restart clears it | Outside in, on `T-030-02`'s deployment run, with no verb of Core's: stop the follower that holds the copy's volume, or block its port, and read `LogCopyBehind` or `EvidenceCopyBehind` fire; make the volume healthy again, restart the core host and read the alert clear (the run id goes in `F-030`'s notes once that run has it) |
| Orders held after a restore, and their release | `components/core-orch/tests/restored.rs` and `components/core-host/tests/backup.rs`; on the deployment with `T-030-02`'s order paths |

## Not covered here

Restart of the core host, a replica and the reader host; reopening; a stuck order; a reader that did not start;
a cutover; an incident's halt. They are the rest of `T-033-01`, each in its own runbook under
`operations/runbooks/`. Key and certificate rotation is `operations/runbooks/operator-ca-and-key-rotation.md`. Moving the execution environment, which uses this restore, is
`operations/runbooks/moving-the-execution-environment.md`. Provisioning a new spare replica (a new key in the space) is a step of the
replica runbook.
