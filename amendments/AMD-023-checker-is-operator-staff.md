# AMD-023: the appointed checker is the operator's own staff in v0

| Field | Value |
|---|---|
| id | `AMD-023` |
| date | 2026-12-14 |
| changes | the "Accepted under earlier rulings" table (a new row, limit of `THR-129`); `REQ-AUD-9`, `REQ-AUD-10`, `INV-6`, `GUA-3` keep their text |
| status | awaiting a ruling |
| source | Owner's form answer `m4-appointed-checker` of 2026-12-01 (`PLAN.md:103`); `T-033-06` (`PLAN.md:1129`) |

## What the plan does

For v0, Bloque appoints its own compliance staff as the checker (`m4-appointed-checker`). The owner noted it is "an
implementation detail for Bloque, not design nor engineering plan", and `T-033-06` builds the appointment that way.

## Before

`REQ-AUD-9`: "History MUST NOT be rewritable without a checker outside the operator seeing it." `INV-6` and `GUA-3`
say the same; the glossary and §3 define the checker as "outside the operator, appointed by it". The accepted limit of
`THR-129` (R92) covers "a friendly checker".

## After (proposed)

A new row in "Accepted under earlier rulings":

> | Limit of `THR-129` | `m4-appointed-checker` | In v0 the checker is the operator's own compliance staff. `REQ-AUD-9`, `INV-6` and `GUA-3` then hold against everyone at the operator outside that team, not against the operator as a whole. A checker outside the operator is appointed before v1, or before the first provider Bloque doesn't run, whichever comes first |

## Why it waits

The ruling was given as an operating detail, but it narrows a guarantee `SPEC.md` states as a MUST: staff of the
operator are not "outside the operator". Nothing in the code changes either way.

## Recommendation

Accept the row for v0 and name the point at which an outside checker is appointed (before v1, or before the first
provider Bloque doesn't run, whichever is first), so customers and providers reading the appointment know what it
covers.
