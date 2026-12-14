# AMD-022: a reserve that states one credit twice bears the loss

| Field | Value |
|---|---|
| id | `AMD-022` |
| date | 2026-12-14 |
| changes | `REQ-ORD-23` (after `AMD-014`) |
| status | for Wednesday |
| source | `T-020-18`'s review, item 4; `contracts/provider-role/README.md:374-377`; `contracts/src/provider_role/arrival.rs:15-18` |

## What the contract says

Two arrival notices under different references are two signed claims. Neither the contract nor Core can tell them from
two real credits, so each can fund an order: "a reserve that states one credit twice, under two references, has
signed for both, and the loss is that reserve's".

## Before

`REQ-ORD-23` as `AMD-014` leaves it (no sentence on two references).

## After (proposed)

Add to `REQ-ORD-23`: "Reports under two references are two credits: a reserve that reports one credit twice, under
two references, bears the loss."

## Why it waits

It names who bears a loss, which `SPEC.md` doesn't say today.

## Recommendation

Accept. The reserve made both signed statements, and it is the only party that can know they describe one credit;
this matches `REQ-ORD-30` (the origin reserve carries an undone origin) and `REQ-AUD-2` (a statement stays its
maker's).
