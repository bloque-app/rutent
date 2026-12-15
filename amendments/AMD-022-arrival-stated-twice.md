# AMD-022: a reserve that states one credit twice bears the loss

| Field | Value |
|---|---|
| id | `AMD-022` |
| date | 2026-12-14 |
| changes | `REQ-ORD-23` (after `AMD-014`) |
| status | awaiting a ruling |
| source | `T-020-18`'s review, item 4; `contracts/provider-role/README.md:374-377`; `contracts/src/provider_role/arrival.rs:15-18` |

## What the contract says

Two arrival notices under different references are two signed claims. Neither the contract nor Core can tell them from
two real credits, so each can fund an order: "a reserve that states one credit twice, under two references, has
signed for both, and the loss is that reserve's".

## Before

> | `REQ-ORD-23` | An arrival that differs from the amount an open order states MUST NOT settle its first segment by itself. The reserve's report of it MUST be recorded, and the operator or an authorised reserve MAY file it anew. Once no order is open, it is `REQ-ORD-14`. A reserve MUST report each credit under one reference of its own that stays the same in every report of that credit, and each report MUST be attributable to the reserve (`REQ-AUD-2`). Two reports under one reference with different figures MUST be refused, and one credit MUST fund at most one order at a time. | `PS-114`, `THR-122` | Test: short, excess and split arrivals against an open order. |

## After (proposed)

> | `REQ-ORD-23` | An arrival that differs from the amount an open order states MUST NOT settle its first segment by itself. The reserve's report of it MUST be recorded, and the operator or an authorised reserve MAY file it anew. Once no order is open, it is `REQ-ORD-14`. A reserve MUST report each credit under one reference of its own that stays the same in every report of that credit, and each report MUST be attributable to the reserve (`REQ-AUD-2`). Two reports under one reference with different figures MUST be refused, and one credit MUST fund at most one order at a time. Reports under two references are two credits: a reserve that reports one credit twice, under two references, bears the loss. | `PS-114`, `THR-122` | Test: short, excess and split arrivals against an open order. |

## Why it waits

It names who bears a loss, which `SPEC.md` doesn't say today.

## Recommendation

Accept. The reserve made both signed statements, and it is the only party that can know they describe one credit;
this matches `REQ-ORD-30` (the origin reserve carries an undone origin) and `REQ-AUD-2` (a statement stays its
maker's).
