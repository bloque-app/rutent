# Moving the execution environment

Owned by F-033 (`T-033-01`). For the operator moving the deployment's processes to other machines, another network
address or another cloud account: the core host, the state machine's replicas, the reader host, the key store. `OBL-6`
binds the operator to keep what each provider requires of it, such as an **approved source address**, in order when it
does (`THR-118`). A move that leaves a provider seeing calls from a place it never approved makes the provider refuse
every call, and each refusal fails a segment of an order that was carried on.

## What the repository holds, and what it does not

- **It holds how to move the state**: the log, the evidence store, the checkpoints and the state machine come back from
  their copies and exports (`operations/runbooks/backup-and-restore.md`), the core host rebuilds from them and carries
  every order on (`operations/runbooks/restart-and-reopen.md`).
- **It does not hold what each provider requires of the operator.** A provider's approved source address, a credential
  bound to an address, a contact for approving a new one, are the provider's and the operator's own, kept in the
  operator's private repository with the other deployment data. `OBL-6`'s entry in `operations/obligations.md` is
  `T-033-05`'s and is not written yet: until it is, the record is the operator's private repository alone.
- **Core has no way to tell a refusal for a changed source address from any other refusal** by a provider. It records
  what the provider said and the segment fails as any failed segment does (`REQ-ORD-11`: the reversal owed, then the
  stuck order's two actors, `operations/runbooks/stuck-order.md`).

## Before the move

1. **List what each provider requires of the operator** from the operator's own record, and which of those depend on
   where the calls come from. A provider with no such requirement is on the list too, with "none" and the date it was
   asked.
2. **Ask each provider to approve the new source** before anything runs from it, and keep the answer. Do not move on a
   promise: a provider that has not approved the new address refuses the move's first call.
3. **Rehearse only the restore, and start no host.** On the new machines, with a fresh directory for the stores,
   run `rutent-core-host restore` and `restore-stm` (`operations/runbooks/backup-and-restore.md`) and stop there. Do
   **not** start a core host from restored copies as a rehearsal: a core host started on the log carries on every
   order the log holds in flight, and with the production providers' modules and credentials it runs the schedule's
   holding check against the real providers from a source they have not approved, beside the live host. The first start
   from restored copies is the move's own (below). A rehearsal that starts a host runs only with simulated providers
   and none of the production credentials or modules, as the standalone deployment does on one host
   (`deployment/standalone/README.md`). A restore alone checks nothing about what the copies hold: the start does
   (`operations/runbooks/backup-and-restore.md`), so a restore-only rehearsal does not show that the log passes its
   checks or that Core reopens on it. Only the rehearsal with simulated providers exercises the start. Nothing that
   holds the state is shared with the production stores.
4. **Check the settings that name an address.** The core host's transport listener, the replicas' hosts, the
   reader host's address (the host setting a listing names: moved by a listing decision, never live,
   `operations/runbooks/reader-host-and-readers.md`), the key store's. Each changes in the settings file, and the core
   host reads them at its start.

## The move

1. **Stop the core host** (`operations/runbooks/restart-and-reopen.md` says how it stops). Take a last export of the state
   machine and wait for the log's and the evidence store's copies to be level (`LogCopyBehind` and `EvidenceCopyBehind`
   clear).
2. **Restore onto the new volumes**: `rutent-core-host restore` and `restore-stm` as in
   `operations/runbooks/backup-and-restore.md`, with the settings that name the new volumes. The old volumes are kept,
   unchanged, until the move is checked. Two core hosts never run on the same stores.
3. **Start the core host on the new environment.** Read what it prints at start
   (`operations/runbooks/restart-and-reopen.md`): the platform's held releases, confirmed with `change_release` and
   `confirm`; each order held after a restore, released only after looking at it.
4. **Start the reader host and read each listed network's start-up check** (`operations/runbooks/reader-host-and-readers.md`).
   A network that does not start waits, and moves nothing.
5. **Watch the first calls from the new source, and the check the schedule already makes.** Core has no operator
   verb that calls a provider without an order. What it asks on its own is the schedule's holding check: each
   account of the register is read once a check, through its provider, by a decided read, and an account whose
   module cannot give its balance is raised to the operator (`HoldingNotRead`), never left silent
   (`components/core-orch/src/schedule/jobs.rs`). After the start, wait for that check and read its readings, or
   its raise, in the log. A deployment with no holding account has no such call: the first orders' own calls are
   the check, so make the first move at a quiet hour and watch it.

## After the move

- Read the log's entries about the first orders to cross: a segment that failed with a provider's refusal in the
  first minutes is a source address not approved. Stop, put the old environment back (its volumes are as they were) and
  go to the provider.
- Record in the operator's private repository the date, the new addresses, and each provider's approval (`T-033-05`
  will point `OBL-6`'s entry at that record).
- Remove the old environment only when a day's orders have closed on the new one.

## Drills

| Drill | Where |
|---|---|
| The state machine restored onto fresh nodes, the core host up on it | `deployment/bdd/tests/backup.rs`, on the deployment |
| A killed core host is started again and rebuilds from the log, its stores and copies unchanged | `deployment/bdd/tests/restart.rs`, on the deployment |
| The log and the checkpoints restored from their copies keep every receipt and the publication point | `deployment/bdd/tests/restore.rs`, on the deployment |

## Not covered here

The providers' own requirements and approvals, which are not in this repository, and a drill of a provider that
refuses a source it does not know: the simulated providers keep no source address. The move of the operator's CA, of
a key or of a certificate is the key rotation runbook, which waits on `m4-operator-ca`.
