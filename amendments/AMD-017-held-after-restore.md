# AMD-017: orders a restored state lacks are held for the operator

| Field | Value |
|---|---|
| id | `AMD-017` |
| date | 2026-12-14 |
| changes | `REQ-OPS-3` |
| status | applied |
| source | `T-030-06` (3), decided on 2026-12-04: orders a restore lost are held, not dropped or run on a guess; the owner's rulings `m4-backup-window` (`PLAN.md:99`); `contracts/core-internal/CHANGELOG.md:147-154`; `components/core-orch/src/restored.rs:1-11`, `:86` |

## Before

> | `REQ-OPS-3` | Publishing and upgrades MUST be able to be halted during an incident, and the execution environment MUST be replaceable without losing orders in flight (`NFR-6`). | `PS-20`, `THR-84` | Simulation test: replace it mid-order. |

## After

> | `REQ-OPS-3` | Publishing and upgrades MUST be able to be halted during an incident, and the execution environment MUST be replaceable without losing orders in flight (`NFR-6`). After a restore from backup, an order the log holds that the restored state lacks MUST be held, the hold recorded, and carry on only after a permitted operator action that names that hold. | `PS-20`, `THR-84` | Simulation test: replace it mid-order. |

## Why

A restore from backup loses what the state machine took after the backup; the owner accepted up to 15 minutes of it
(`m4-backup-window`, a deployment figure that stays in `operations/`, not here). The log still holds those orders. Core
writes `order_held` for each and acts on none until the deployment operator's `release_held`, after which it feeds the
order's inputs from the log. So no order in flight is lost, and none moves on a state Core can't read. This records
behaviour within `NFR-6` and weakens nothing, so it is applied.
