# AMD-015: a reserve that pays deposits out in batches can't end a route

| Field | Value |
|---|---|
| id | `AMD-015` |
| date | 2026-12-14 |
| changes | `REQ-ORD-33` |
| status | applied |
| source | Item `shared-movement-reading`, `T-020-39` and `T-020-43`; `contracts/provider-role/CHANGELOG.md:165-171`; `components/router/src/judge.rs:5-7` (`batched_payout`) |

## Before

> | `REQ-ORD-33` | An order MUST close at its final deposit on a public record of the movement, plus the reserve's signed statement for its own book, tying to that segment. A reserve that can't give them MUST NOT end a route. … A rail with no public record of its own MUST be declared as a private node, and a final deposit there closes on the public movement into that node, plus the reserve's signed statement. | … |

## After

> | `REQ-ORD-33` | An order MUST close at its final deposit on a public record of the movement, plus the reserve's signed statement for its own book, tying to that segment. A reserve that can't give them MUST NOT end a route. For a segment within a private node, the public movements into and out of that node are enough. The record MUST say whose evidence it is. Each part of a split order closes this way, and the order closes under `REQ-ORD-42`. A rail with no public record of its own MUST be declared as a private node, and a final deposit there closes on the public movement into that node, plus the reserve's signed statement. A deposit tuple MUST say whether it pays out per order or in batches, read as per order where it says nothing; a reserve paying out in batches can't tie one movement to one order's final deposit, so it MUST NOT end a route. | `PS-90`, `PS-138`, `THR-36`, `THR-107`, `PS-148`, `PS-150`, `PS-151` | Test: a statement alone doesn't close an order; evidence for another segment doesn't either; a reserve declaring no such evidence isn't routed to. |

## Why

`REQ-ORD-38` lets a provider share one movement among several orders inside its module. At a final deposit that can't
work: the order closes on a public movement tying to its own segment. Since provider-role 4.0.0 a deposit tuple
declares `payouts` (`per_order` or `batched`), and the router drops a route ending at a batching reserve. This follows
from the existing "can't give them MUST NOT end a route", so it is applied.
