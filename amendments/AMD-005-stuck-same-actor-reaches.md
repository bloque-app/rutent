# AMD-005: two actors whose chains meet nowhere below the operator

| Field | Value |
|---|---|
| id | `AMD-005` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `OBL-2` |
| status | applied (recorded after the fact). Refined the same day by `AMD-009`. |
| source | Decision-form item `stuck-same-actor-reaches`, answered by the owner on 2026-11-18; applied in commit `19ded70b` (SPEC.md 0.4.2) |

## Before

> | `OBL-2` | The operator MUST resolve stuck orders and bear them. How it recovers from a provider is contract, outside this document. | `PS-93` |

## After

> | `OBL-2` | The operator MUST resolve stuck orders and bear them. How it recovers from a provider is contract, outside this document. Its own staff and agents MUST include two actors whose chains of accountable parties meet nowhere below the operator, since actors whose chains meet there count as one (`REQ-AUZ-4`, `REQ-AUZ-8`); without them, no stuck order can be resolved. | `PS-93` |

## Why

`REQ-AUZ-4` says one actor can't both decide a stuck order's outcome and move the value. The policy compares actors by
their chains of accountable parties (`components/core-authz/src/stuck/mod.rs:448`), so two logins under one manager
count as one. The operator therefore has to staff two actors whose chains are separate, or no stuck order can ever be
resolved. The owner made that an operator obligation.
