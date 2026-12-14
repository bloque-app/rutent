# AMD-002: a holding account's balance kept only as evidence outside the log

| Field | Value |
|---|---|
| id | `AMD-002` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `REQ-AUD-6` |
| status | applied (recorded after the fact) |
| source | Decision-form item `holding-balance-evidence`, answered by the owner on 2026-11-18; applied in commit `19ded70b` (SPEC.md 0.4.2) |

## Before

> | `REQ-AUD-6` | Records and logs MUST hold no secret plaintext and no balance. Identity MUST appear only as a reference. | `PS-30`, `PS-31`, `PS-85` | Test: scan the records from a full simulated run. |

## After

> | `REQ-AUD-6` | Records and logs MUST hold no secret plaintext and no balance. Identity MUST appear only as a reference. A holding account's balance, read to verify it (`REQ-AUD-15`), MAY be kept only as evidence held outside the log, never in the log or a record. | `PS-30`, `PS-31`, `PS-85` | Test: scan the records from a full simulated run. |

## Why

`REQ-AUD-15` asks rutent to verify each holding account's balance, which means reading it; `REQ-AUD-6` forbade any
balance in records and logs. The owner allowed the balance read to be kept as evidence outside the log, never in it.
The code keeps only the direction of a difference in the log, never the figure
(`components/core-audit/src/compare/holding.rs:75`).
