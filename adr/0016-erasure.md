---
status: Accepted, records built behaviour (2026-12-15). Written after the fact, from the code at `m4` `2af2f52f`; the decisions it records were made in `T-020-37`, `T-020-42` and `T-021-13`, and the owner's item `erasure-of-cited-evidence`.
decision_item: none of its own (ADR-0005 left erasure unruled; the gap was found when the ADRs were checked against the code)
supersedes: none; settles what ADR-0005's consequences left unruled
---

# ADR-0016: Erasure

## Context

`REQ-AUD-13` requires that erasure never removes or changes the log, reaches only what a reference names outside the
log, and leaves the reference. ADR-0005 left retention and erasure unruled, pointing at `OBL-9`. The plan built it
anyway (`T-020-37`, `PLAN.md:727`; the override, `T-020-42`, `PLAN.md:732`; the permissions, `T-021-10` and
`T-021-13`, `PLAN.md:782` and `:785`).

## Decision (as built)

1. **What can be erased.** A statement the evidence store keeps, outside the log. The log holds only the statement's
   commitment and reference, and those stay. Advertisements are never erased.
2. **A decided action.** `erase_statement` (`components/core-orch/src/erasure.rs:3-19`) runs once, in order: the
   store says whether it would erase; policy decides `erase_statement` (permission `EraseStatement`); the effect is
   appended before anything happens (`INV-7`); the store is asked again; the effect's `done` result is appended; the
   store erases the bytes and their salt; and an `erasure` entry is appended, which the log admits only after that
   `done` result. A refusal at any step before `done` erases nothing.
3. **No undo after `done`.** An erasure interrupted after its `done` result is unsettled, and is finished, never
   reversed (`erasure.rs:20-26`).
4. **Cited evidence is kept by default.** A statement a log entry rests on is not erased. The operator may override
   that through a separate decided erasure that sets `overrides_citations`, which policy permits only to an
   operator's login holding both `EraseStatement` and `EraseOverridingCitations`
   (`erasure.rs:27-33`; `components/core-authz/src/roles/mod.rs`). The citing entries stay unchanged.
5. **The log still checks.** A reopened log accepts a statement's missing bytes only when its history holds a decided
   erasure of that commitment; otherwise it refuses to open (`STATEMENT_GONE_WITHOUT_ITS_ERASURE`,
   `components/core-audit/src/log/mod.rs:96`). A read of an erased statement answers that it was erased.
6. **The call.** Staff erase through the operator transport's `erase_statement` (ADR-0018).

## Consequences

- How long anything is kept, and whether an erasure meets local rules, stay the operator's (`OBL-9`): rutent gives
  the mechanism, not the schedule.
- An erased file's blocks may stay on disk, so the evidence store's volume must be encrypted at rest (`T-030-05`,
  `PLAN.md:1051`).
- Erasing a cited statement leaves entries that cite something no longer readable. That is why it takes the
  operator's second permission and its own decision.
