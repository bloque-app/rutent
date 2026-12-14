# AMD-012: a public movement is tied to its segment by its transaction; an ambiguous match settles nothing

| Field | Value |
|---|---|
| id | `AMD-012` |
| date | 2026-12-14 |
| changes | `REQ-ORD-39` |
| status | applied |
| source | `T-031-09` (decided on 2026-12-02 and 2026-12-03: a provider names the on-chain transaction, since a shared address can't single out a transfer); `contracts/provider-role/CHANGELOG.md:32-53`; `contracts/reader/CHANGELOG.md:6-29`; `contracts/core-internal/CHANGELOG.md:126-133`; `components/core-orch/src/closing/public_end.rs:261`, `:349` (`Difference::AmbiguousMovement`) |

## Before

> | `REQ-ORD-39` | Every segment's outcome MUST carry the best evidence its provider can give, and that evidence MUST be graded, declared and recorded. The operator MUST set a floor per tuple, and a provider below it MUST NOT be routed through. A statement alone MUST be recorded as a statement, not as proof. | … |

## After

> | `REQ-ORD-39` | Every segment's outcome MUST carry the best evidence its provider can give, and that evidence MUST be graded, declared and recorded. The operator MUST set a floor per tuple, and a provider below it MUST NOT be routed through. A statement alone MUST be recorded as a statement, not as proof. A provider whose segment brings value to a route's destination or to a holding account on a public network, a reversal included, MUST name that movement's own transaction on the network. A public movement MUST be tied to a segment by that transaction, or by both the addresses it leaves and reaches, never by a shared address alone; where several movements match equally, none is tied, the segment settles on none of them, and the operator MUST be raised. | … |

Verification column unchanged.

## Why

At a public node every order shares one holding address that anyone can send to, so an address never singles out a
segment's transfer. Since provider-role 5.0.0, a succeeded movement, conversion or reversal names its on-chain
transaction (`public_transaction`), and a provider that doesn't fails certification. The network's reader verifies
that transaction itself, so the provider's word on it proves nothing. Where a reader finds several equal matches it
answers `Ambiguous` (two to eight candidates), and Core raises `ambiguous_movement` once per segment and settles
nothing. This narrows how evidence is read and weakens nothing, so it is applied.
