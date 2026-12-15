# AMD-014: arrival notices: one reference per credit, and the automatic deposit's destination

| Field | Value |
|---|---|
| id | `AMD-014` |
| date | 2026-12-14 |
| changes | `REQ-ORD-23`, `REQ-ORD-13` |
| status | applied. The loss when a reserve states one credit twice is `AMD-022`, awaiting a ruling. |
| source | `T-020-18`, `T-020-50`; `contracts/provider-role/CHANGELOG.md:125-133` and the arrival entries of 4.0.0; `contracts/provider-role/README.md:363-377`; `contracts/src/core_internal/relations.rs:3603-3606` (`one-order-per-deposit`) |

## Before

> | `REQ-ORD-23` | An arrival that differs from the amount an open order states MUST NOT settle its first segment by itself. The reserve's report of it MUST be recorded, and the operator or an authorised reserve MAY file it anew. Once no order is open, it is `REQ-ORD-14`. | … |

> | `REQ-ORD-13` | Every order MUST be initiated by a user. A reserve that has declared it (`REQ-CAT-6`) MAY start a route on an automatic deposit, authorising the withdrawal with no user present, and it or the operator fills out the details. An order the operator hands on under `REQ-ORD-43` MUST keep the original customer as requester, and record the operator as acting under `REQ-AUZ-4`. | … |

## After

> | `REQ-ORD-23` | An arrival that differs from the amount an open order states MUST NOT settle its first segment by itself. The reserve's report of it MUST be recorded, and the operator or an authorised reserve MAY file it anew. Once no order is open, it is `REQ-ORD-14`. A reserve MUST report each credit under one reference of its own that stays the same in every report of that credit, and each report MUST be attributable to the reserve (`REQ-AUD-2`). Two reports under one reference with different figures MUST be refused, and one credit MUST fund at most one order at a time. | … |

> | `REQ-ORD-13` | Every order MUST be initiated by a user. A reserve that has declared it (`REQ-CAT-6`) MAY start a route on an automatic deposit, authorising the withdrawal with no user present, and it or the operator fills out the details. Where the reserve sets the deposit's destination from its customer's parameters, its report MUST name that destination and who set it for whom; the destination is still resolved under `REQ-ORD-24` and held within the deposit's authorisation (`REQ-AUZ-3`). An order the operator hands on under `REQ-ORD-43` MUST keep the original customer as requester, and record the operator as acting under `REQ-AUZ-4`. | … |

Verification columns unchanged.

## Why

`SPEC.md` asks for the reserve's report of an arrival to be recorded, not what that report is. On `m4` it is a signed
`arrival-notice` whose transaction is the reserve's per-credit reference; two notices of the same maker and reference
are one credit where their figures agree and refused where they don't (`check_one_credit`); and the log admits one
order per deposit. An arrival notice may name where its automatic deposit goes, with who set it for whom, and Core
still resolves it and keeps it inside the authorisation. All of it records existing behaviour within the current text,
so it is applied. The shape of the report (a signed `arrival-notice` whose transaction is the reference) is the
contract's; `SPEC.md` states only what it must achieve.
