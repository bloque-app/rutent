# AMD-011: the customer's acceptance of a linked order for a stuck part

| Field | Value |
|---|---|
| id | `AMD-011` |
| date | 2026-12-14 |
| changes | `REQ-ORD-43` |
| status | applied |
| source | PR #641 (`e18c3909`, #635); `contracts/intake/CHANGELOG.md:4-19`; `components/core-orch/src/intake/linked.rs:1-33`, `:478-497`, `:515-528` |

## Before

> | `REQ-ORD-43` | A failed final deposit MUST NOT roll the order back. It is met first by recalculation to the same destination (`REQ-ORD-22`). With no such route left, the order MUST wait for the customer, who MAY choose another route from the node where the value sits, to another destination; or the value MAY be handed on to a new order that starts from that node's holding account as its origin reserve. The operator MAY process a stuck order the same way, under `REQ-AUZ-4`. Another destination, or a new order, MUST be accepted by the customer (`REQ-ORD-34`, `REQ-AUZ-3`). Both orders' records MUST point to each other. | … |

## After

> | `REQ-ORD-43` | A failed final deposit MUST NOT roll the order back. It is met first by recalculation to the same destination (`REQ-ORD-22`). With no such route left, the order MUST wait for the customer, who MAY choose another route from the node where the value sits, to another destination; or the value MAY be handed on to a new order that starts from that node's holding account as its origin reserve. The operator MAY process a stuck order the same way, under `REQ-AUZ-4`. Another destination, or a new order, MUST be accepted by the customer (`REQ-ORD-34`, `REQ-AUZ-3`). Both orders' records MUST point to each other. For a stuck order, only its requester MAY accept the new order, in its own session, under a floor it sets and naming no amount: the amount is the value rutent's records show resting at that holding account, the route ends at the original destination and to asset, and each stuck part is handed on to one new order at most. Once handed on, the original order's state MUST name the new order to its customer (`REQ-ORD-20`). | … |

Verification column unchanged.

## Why

`REQ-ORD-43` says a new order needs the customer's acceptance; it didn't say how the customer gives it for a stuck
order. On `m4` the customer's `accept_linked` call does it: the caller must be the original requester in an open
session; the floor is required; the amount comes from Core's own record of the value resting there, and a body naming
one is refused; the route ends where the original did; one linked order per stuck part, held by the log across a
restart; and the told status `handed_on` names the linked orders. All of it is within the existing text and protects
the customer more, so it is applied.
