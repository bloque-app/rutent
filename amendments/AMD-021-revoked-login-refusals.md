# AMD-021: a revoked login's repeated refusals are counted, not recorded

| Field | Value |
|---|---|
| id | `AMD-021` |
| date | 2026-12-14 |
| changes | `REQ-AUD-1` |
| status | awaiting a ruling |
| source | `T-030-03` (#382), decided on 2026-12-03 in its review: record a revoked login's first refusal, count the rest; `contracts/core-internal/CHANGELOG.md:134-146`; `components/core-host/src/calls.rs:486-510` |

## What the code does

The core host's transport refuses a call from a login on its revocation list. It records the refusal
(`revoked_call`) the first time under each list in force; later refusals of the same login under the same list are
counted (`revoked_calls_unrecorded`, a signal for the operator's metrics) and not written to the log, so a revoked login
whose certificate is still valid can't grow the log.

## Before

> | `REQ-AUD-1` | Who, what, when and outcome MUST be recorded for every action named in `PS-21`, for every manual action, and for refusals and requests that went unanswered. The source of "when" MUST be stated. What is published about the trail is `REQ-AUD-14`. | `PS-21` | Test: each action leaves its record; fault injection (`NFR-5`). |

## After (proposed)

> | `REQ-AUD-1` | Who, what, when and outcome MUST be recorded for every action named in `PS-21`, for every manual action, and for refusals and requests that went unanswered. A call refused because its caller's login is revoked MUST be recorded the first time under each revocation list; its repeats under the same list MAY only be counted. The source of "when" MUST be stated. What is published about the trail is `REQ-AUD-14`. | `PS-21` | Test: each action leaves its record; fault injection (`NFR-5`); a revoked login's repeated calls leave one record and a count. |

## Why it waits

It weakens a MUST: `REQ-AUD-1` asks that every refusal be recorded.

## Recommendation

Accept. A revoked login is already outside policy, its first refusal is on the log, and recording every retry would
let a stolen, still-valid certificate grow the log without bound. Keep the count in the operator's signals.
