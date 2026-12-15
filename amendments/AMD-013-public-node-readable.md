# AMD-013: a public node is routed through only while its movements can be read

| Field | Value |
|---|---|
| id | `AMD-013` |
| date | 2026-12-14 |
| changes | `REQ-CAT-22` |
| status | applied |
| source | Owner's form answer `reader-registration-path` of 2026-11-26 (`PLAN.md:88`); `T-030-17` (`813d06cf`) and `T-030-17b` (`66dc7329`); `contracts/core-internal/CHANGELOG.md:25-33`; `components/core-orch/src/closing/readers/raise.rs:147-181` (`Difference::ReaderStarted`) |

## Before

> | `REQ-CAT-22` | A provider MUST declare and publish its private nodes in the catalogue. The operator MUST publish a shared list of public nodes, so the two can be told apart. | `PS-148` | Inspection; test: every node on a route is on one list or the other. |

## After

> | `REQ-CAT-22` | A provider MUST declare and publish its private nodes in the catalogue. The operator MUST publish a shared list of public nodes, so the two can be told apart. A public node MUST be on that list only once rutent has checked that it can read the node's network; one that fails the check MUST be on no route until a later check passes, and its return MUST be recorded before it is used. | `PS-148` | Inspection; test: every node on a route is on one list or the other. |

## Why

A public node's evidence comes from reading its network (`REQ-ORD-33`, `REQ-ORD-39`). The owner ruled that a network
whose reader isn't there, or can't be reached, can't be listed. On `m4` Core checks each listed network's reader at
start-up, re-checks one that failed on a doubling wait, and writes a `reader_started` raise, citing the listing,
before the network goes back on the public list. This records an owner ruling the code follows and weakens nothing,
so it is applied.
