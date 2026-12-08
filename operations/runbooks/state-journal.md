# The providers' state journal

What it is (`T-031-11`): each provider's own state, written by its outside part, in an append-only journal beside the
evidence store, with replica copies. A write is acknowledged once the journal's own disk and a majority of the set
hold it: 2 of 3 in production.

## Settings: `platform.state`

- `profile`: `production`, `standalone` or `test`. A production deployment's set holds at least three (the journal and
  two replicas), each on a device of its own: a majority on one disk isn't durable, and the host refuses to start
  otherwise. A set of one is for standalone and test only; the host says so when it starts.
- `copy`: the name of this host's copy of the journal (an identifier), which a takeover names and the log records.
- `journal`: the journal's file. `replicas`: the replicas' files, off the core host's host.
- There is no term setting. The term is the highest in the journal, and only a takeover raises it.

## Takeover (manual; there is no automatic election)

1. Confirm the primary is gone. While it is, state writes are refused, never accepted locally.
2. On the replica that is to be the primary, call `takeover` with its `copy` name. Only a login of the deployment
   operator the register lists for the `takeover` permission may; no other grant implies it, and the decision is one
   person's own act. It refuses a copy that is missing any frame another replica holds: take over on the one that holds
   the highest acknowledged frame.
3. The log holds the decision (who, when, the copy, the old and the new term; a refusal too) and the effect before the
   journal appends a frame under the next term, naming who ran it, which a majority must confirm; the effect's result
   is `done`, or `failed` where the journal refused. Raise the term, never lower it.
4. The old primary rejoins only as a replica. If it is still running, its next write is refused (a replica follows a
   higher term) and it writes nothing more. **This holds only once each replica is on a host of its own.** The tests
   show it over in-memory stores. Over files, the store takes an exclusive lock on its file, so a new primary can't
   open a file the old one still holds: on one host the takeover waits for the old process to exit, and fencing never
   comes into play. Whether that lock holds across hosts depends on how a replica's file is reached (a network mount
   may not honour it, and then two writers could append to one file). That is an open question for the second host
   (`T-034-01r` R-1), to be settled, with a test over files and the old primary alive, before a second host is
   switched on. Production launches on one host.

Drill: kill the primary; take over; show that no acknowledged write is lost and that the old primary's late write is
refused. Until replicas run on their own hosts, the drill shows the first half only: with the old process killed, its
lock is released and the takeover opens the files.

Cost: before each write the journal re-reads each replica's whole file to catch it up and to see a higher term, so a long journal makes writes slower; compaction is not built.

A set of one (standalone or test) is written to the platform's record when the platform opens (`state_set`); it is in that record only, not in the Core log, and the start also prints a notice.
