# The providers' state journal

What it is (`T-031-11`): each provider's own state, written by its outside part, in an append-only journal beside the
evidence store, with replica copies. A write is acknowledged once the journal's own disk and a majority of the set
hold it: 2 of 3 in production.

## Settings: `platform.state`

- `profile`: `production`, `standalone` or `test`. A production deployment's set holds at least three (the journal and
  two replicas), each on a device of its own: a majority on one disk isn't durable, and the host refuses to start
  otherwise. A set of one is for standalone and test only; the host says so when it starts.
- `journal`: the journal's file. `replicas`: the replicas' files, off the core host's host.
- There is no term setting. The term is the highest in the journal, and only a takeover raises it.

## Takeover (manual; there is no automatic election)

1. Confirm the primary is gone. While it is, state writes are refused, never accepted locally.
2. On the replica that is to be the primary, run the takeover. It refuses a replica that is missing any frame another
   replica holds: take over on the one that holds the highest acknowledged frame.
3. The takeover appends a frame under the next term, naming who ran it, and needs a majority to confirm it. Raise the
   term, never lower it.
4. The old primary rejoins only as a replica. If it is still running, its next write is refused (a replica follows a
   higher term) and it writes nothing more.

Drill: kill the primary; take over; show that no acknowledged write is lost and that the old primary's late write is
refused.

Cost: before each write the journal re-reads each replica's whole file to catch it up and to see a higher term, so a long journal makes writes slower; compaction is not built.

Not built yet: the takeover's own permission and its record in the log; Core's command for it.
