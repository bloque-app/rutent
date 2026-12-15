# AMD-020: a stuck resolution closes the part's owed reversals, unpaid

| Field | Value |
|---|---|
| id | `AMD-020` |
| date | 2026-12-14 |
| changes | `REQ-CAT-7` |
| status | for Wednesday |
| source | PR #665 (`236b0003`), merged 14 Dec 2026; `components/core-orch/src/reversal/mod.rs:10-24`; `operations/runbooks/stuck-order.md:47-59` |

## What the code does

When an operator's resolution of a stuck part moves all of that part's value (for example a hand-on that delivers it
to the destination or back to the origin), Core writes the part's `stuck_resolved`, and that entry closes every
reversal still owed on the part as "closed by resolution, unpaid". From then on Core owes, asks and confirms nothing
for those reversals, sends the provider no status question, refuses a late confirmation, and keeps a late statement in
the log without completing anything; it never writes `reversal_completed`. The provider's debt still shows in the
catalogue's list. A resolution that moved only part of the value closes nothing.

## Before

> | `REQ-CAT-7` | A grant MUST record that the provider has shown it can pay for its reversals. Going silent MUST NOT discharge a reversal it owes. | `PS-105` | Inspection of the grant; test: silence leaves the reversal owed. |

## After (proposed)

> | `REQ-CAT-7` | A grant MUST record that the provider has shown it can pay for its reversals. Going silent MUST NOT discharge a reversal it owes. Where a stuck order's resolution moves all of a part's value, the reversals owed on that part are closed unpaid: rutent asks and confirms nothing more for them, records a later statement about them without completing them, and still lists each as the provider's debt. | `PS-105` | Inspection of the grant; test: silence leaves the reversal owed; a resolution that moves all of a part's value closes its owed reversals, which stay listed as debts. |

## Why it waits

It changes how a provider's debt is followed once the operator has borne the stuck order (`REQ-ORD-28`): rutent stops
chasing it, and a provider that pays late can't clear the listed debt through rutent, because its statement completes
nothing. Who bears the loss is unchanged (the operator, then recovery under contract, `OBL-2`), but how the debt is
settled with the provider is a design choice. The module note itself says changing the rule is a `core-internal`
contract change under review.

## Recommendation

Accept the closure as built: once the operator has moved all the value, a reversal back to the origin would pay twice
(`THR-76`). Decide on Wednesday what clears the listed debt when a provider does pay later; the suggestion is that the
late statement raises to the operator, who clears the debt by a recorded decision, a small code change after the
ruling.
