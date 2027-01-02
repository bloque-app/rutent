# AMD-010: how an unknown outcome is settled, and who confirms a stuck segment's

| Field | Value |
|---|---|
| id | `AMD-010` |
| date | 2026-12-14 |
| changes | `REQ-ORD-1`, `REQ-AUZ-4` |
| status | applied |
| source | PR #637 (#634, `7419a09a`) and PR #662 (`2f3b8636`); `contracts/core-internal/CHANGELOG.md:92-104`; `contracts/operator-transport/CHANGELOG.md:3-11`; `contracts/src/core_internal/relations.rs:355-362`; `components/core-orch/src/schedule/jobs.rs:1076-1113`; `components/core-orch/src/stuck/mod.rs:348` |

## Before

> | `REQ-ORD-1` | A segment MUST have one final outcome. "Outcome unknown" MUST be distinct from success and failure, and MUST be left only on stated evidence. A result MUST count only if it is attributable to that segment's provider and matches that transaction. | … |

> | `REQ-AUZ-4` | Resolving a stuck order MUST be an action under policy. It MUST name the evidence relied on, and a single actor MUST NOT both decide the outcome and move value. | … |

## After

> | `REQ-ORD-1` | A segment MUST have one final outcome. "Outcome unknown" MUST be distinct from success and failure, and MUST be left only on stated evidence. A result MUST count only if it is attributable to that segment's provider and matches that transaction. The provider's own answer to the operator's question about that transaction's status MAY settle it as a success, where the answer grades at or above the tuple's floor (`REQ-ORD-39`) and the order isn't stuck; a failure, an answer below the floor, and a stuck order's segment are settled only as `REQ-AUZ-4` says. | … |

> | `REQ-AUZ-4` | Resolving a stuck order MUST be an action under policy. It MUST name the evidence relied on, and a single actor MUST NOT both decide the outcome and move value. An outcome reported for a segment whose outcome is unknown MUST be confirmed by an actor other than the one that moved the value, and other than the segment's provider or anyone acting for its publisher; a reported success MUST be confirmed only on the provider's own statement, graded at or above the tuple's floor (`REQ-ORD-39`). | … |

Verification columns unchanged.

## Why

Two behaviours on `m4` that `SPEC.md` didn't state, each within what it already allows:

- A move whose call went unanswered leaves the segment's outcome unknown. Core asks the provider about the
  transaction's status; where the provider's own answer says done and grades at or above the tuple's evidence floor,
  and the order isn't stuck, Core settles the segment on it, with no person in the loop. Anything else waits for a
  confirmation (#634).
- A stuck segment's outcome is reported by the actor that moved the value and confirmed by another: never the mover,
  never the provider whose word it is, nor anyone of its publisher's party. Before #662 the transport had no call for
  it, so such a report could never settle (`confirm_segment_outcome`).

Both are stricter than or equal to the text before. Neither weakens a MUST or moves a loss, so the amendment is
applied.
