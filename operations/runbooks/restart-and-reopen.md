# Restarting the core host, and what its reopening does

Owned by F-033 (`T-033-01`). For the operator when the core host is stopped, killed or fails and is started again.
A restart is routine: the host rebuilds its state from the log and its stores, and carries every order on. This runbook
says what it does on the way, what the operator reads when it comes up, and what is left for them to do.

The restore after a lost volume is another runbook (`operations/runbooks/backup-and-restore.md`); a restart leaves the
log, its copy, the evidence store and its copy byte for byte as they were.

## Stopping it

- **The host exits only between calls**, so a stop never cuts a call in half. A host that has failed a write or a sync
  of one of its stores exits too, at once, for its supervisor to start it again on what the disk holds. Do not clear
  anything first.
- **Killing it outright is safe.** The supervisor clears nothing, and the next start rebuilds from the log
  (`core_host_restarted_rebuilds_its_state_from_the_log_and_leaves_the_log_and_its_copies_unchanged`, on the
  deployment).
- **After a kill, the platform's releases are held until the operator confirms them.** A start after a kill does not
  put a provider's releases back in force by itself: the start prints the `the platform holds <provider>'s releases
  [...] until the operator confirms them` line (below) and each release waits for `change_release` with `confirm`.
  Read that line after every kill and confirm each release, or the provider's module is not in force.
- A copy file that failed a write stays failed until the host restarts: that is what the `LogCopyBehind` and
  `EvidenceCopyBehind` alerts ask for. Restart it once the copy's volume is healthy, and read the alert clear.
- A change to `operator_ca.intermediates` (a withdrawn intermediate) is in force from the next start: restart at once.

## Going back to an earlier build

A lifting refusal the platform keeps writes `ask_after` to its record, and a build from before that field can't open a
record that holds it. Until one is written, going back is possible. Before going back, count the lines that hold it in the
file the settings name as `platform.record`:

```
grep -c '"ask_after":' <platform.record>
```

`0` means none does. **Any other number: nobody goes back without the reviewer's word.** A later line in the record
doesn't take an earlier one out of the file, so the count is of the whole file.

## What a start does, in order

1. Opens the log's store and its copy, the checkpoint store and its copy, and the evidence store and its copy. A copy
   that cannot be opened refuses the start, because the operator is watching then. A copy holding what its store
   doesn't refuses it too: the store lost what it answered, or the copy isn't the store's. Nothing chooses between
   them; that is the restore's case, not the restart's.
2. Runs the log's own checks as it opens, then the checkpointer's over the log. A start refused here never listens.
3. Reattaches the state machine to its cluster and feeds it the log again. A replica that is down is started again on
   its own data; a cluster whose majority runs carries on with the rest.
4. Reopens Core on the log: every order the log holds carries on where it stood, none moves value twice, and an order
   the restored state machine lacks is held (the restore runbook, step 5).
5. **Admits again every release the log holds admitted, from the host's release store, in the order they were
   accepted.** Each stands where it stood: the later version in force, and the one before it there to fall back to. A
   release withdrawn, or declared exploited, is not admitted again; a promoted release stays in force and a rolled-back
   one leaves the one in force.
6. Opens the transport and listens.

## What to read when it comes up

On the host's standard error, once, at start:

| Line | What it means | What to do |
|---|---|---|
| `the platform holds <provider>'s releases [...] until the operator confirms them` | The platform's own record has releases waiting for the operator's confirmation. | Confirm each with `change_release` and `confirm` (permission `change:confirm_releases`, `T-013-11`), as at first. |
| `the core host holds <provider>'s release <version> until the operator admits it again: <why>` | The re-admission could not put that release back. Its provider's module is **not** in force. The `<why>` names one of three things, below. | See below. |
| `the core host started for <deployment>, its log at <n> entries` | The start succeeded and Core has reopened. | Compare `<n>` with the entries before the stop. |
| `rutent-core-host: signal: the evidence store reports ...` and the lines under it | The evidence store's findings (`REQ-AUD-13`), printed after the started line. | Read each line; `operations/slos.md` says what each is. |
| `the transport listens on <address>` | The host takes calls. | None. Without this line, nothing listens: look for the refusal above it. |

A start that prints no `the transport listens on` line was refused. Read the line before it, and do not retry in a loop:
a refusal that is about the stores is not cured by starting again.

### A release the host holds

The host never admits a release on bytes that are not the assertion's, and it names why it holds one:

- **`its last admission was cut off before it had a result`.** The admission's effect is in the log with no result: the
  host stopped between the two. Nothing is wrong with the bytes; this is what a crash in the middle of an admission
  leaves. Admit it again.
- **`its stored bytes are missing or are not the assertion's: look at the host's volume first`.** The release store on
  the volume lacks the release or holds other bytes than the assertion names (`stored_release_whose_bytes_changed_is_held_at_start`).
  Changed bytes on the host's volume are a finding in themselves: someone or something wrote there. Find out which
  before admitting anything again.
- **`the platform no longer takes it`.** The platform refused the stored release at start, because its provider's
  advertisement is no longer accepted, say. Look at the provider's standing first; admitting it again will be refused
  until that is put right.

Once satisfied, **admit it again** through the same decided command that admitted it the first time (`admit_release`),
with the assertion and the binaries, by the operator login that has the permission. Nothing admits it by itself: an
admission takes effect only on a permitted decision. A release that needs acceptance still needs it.

## Drills

| Drill | Where |
|---|---|
| A killed core host is started again and rebuilds from the log, its stores and copies unchanged | `deployment/bdd/tests/restart.rs`, on the deployment |
| A replica killed alone leaves the core host on the other two, and a restart runs it again on its own data | `deployment/bdd/tests/kills.rs`, on the deployment |
| A restarted host admits again every accepted release in the order accepted | `components/core-host/tests/joined.rs`: `restarted_core_host_admits_again_every_accepted_release_in_the_order_accepted` |
| A withdrawn, or an exploited, release is not admitted again | the same file: `a_withdrawn_release_is_not_readmitted_after_a_restart`, `release_declared_exploited_is_not_admitted_again_at_start` |
| An older accepted version re-admitted is not in force; a promoted release stays in force; a rolled-back one leaves the one in force | the same file |
| A stored release whose bytes changed is held, and named to the operator at start; each reason a release is held reads apart | the same file: `stored_release_whose_bytes_changed_is_held_at_start`; `components/core-host/src/releases.rs`: `each_reason_a_release_is_held_is_named_apart_for_the_operator`. An admission cut off between its effect and its result is held at the next start, and the line says so: `components/core-host/tests/releases.rs`: `admission_cut_off_after_its_effect_is_held_at_the_next_start_and_the_line_says_why` (the log's sync fails on the effect, so the host stops with no result after it) |

The release drills run against the core host; the release store is not yet exercised on the deployment, which runs no
admitted release until `T-030-02`'s order paths.

## Not covered here

Replacing a replica and provisioning a new spare, restarting the reader host, a stuck order, a reader that did not
start, key rotation, a cutover, an incident's halt, and moving the execution environment: the rest of `T-033-01`.
