---
status: Accepted, records built behaviour (2026-12-15). Written after the fact, from the code and tests at `m4` `2af2f52f`; the rule it records is `REQ-AUD-6` as `SPEC.md` 0.4.2 has it (`AMD-002`, owner's item `holding-balance-evidence`), scanned by `T-024-20`.
decision_item: holding-balance-evidence
supersedes: none
---

# ADR-0020: A holding account's balance, kept as evidence outside the log

## Context

`REQ-AUD-6` forbids balances in records and logs, and allows one exception: a holding account's balance, read to
check it (`REQ-AUD-15`), may be kept only as evidence held outside the log. No ADR said where. The holding check reads
each balance every hour by default (`Job::HoldingCheck`, `components/core-orch/src/schedule/mod.rs`).

## Decision (as built)

1. **The read is a decided effect.** Core reads a balance like any action policy decides: the effect is recorded
   before the module is asked, and its result after. The result entry records only how the read came out, never the
   figure (`components/core-orch/src/segments/balances.rs:1-11`, `:140-160`).
2. **Only a direction enters the log.** The comparison records whether the account is short or over, never by how
   much (`components/core-audit/src/compare/holding.rs:75-76`). The reading itself is used for the tick and not
   logged (`components/core-orch/src/schedule/mod.rs:289-293`).
3. **The evidence store is the one place a reading is kept.** The full simulated run's scan finds each holding
   account's balance on the evidence store's shelf and on no other surface: not the host's journal, not Core's log,
   not the platform's records, not the state machine's files (`T-024-20`, `PLAN.md:877`;
   `conformance/scenarios/tests/secrets_scan.rs:284-345`, `:420-430`).

## Consequences

- An erasure of the kept statement (ADR-0016) removes the figure and keeps the log's commitment to it.
- The scan covers the assembled Core in the scenario suite and, by `T-024-20`'s VOS half, the replicas' files. It
  doesn't trace which write in the production core host puts the reading on the shelf, and no scan of a
  production deployment's stores is cited here.
