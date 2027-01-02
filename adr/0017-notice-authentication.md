---
status: Accepted, records built behaviour (2026-12-15). Written after the fact, from the code at `m4` `2af2f52f`; the decisions it records were made in `F-023`'s task rows `T-023-01` to `T-023-03`.
decision_item: none of its own (found missing when the ADRs were checked against the code; no ADR decided this mechanism)
supersedes: none
---

# ADR-0017: How notices are authenticated

## Context

`REQ-ORD-20` requires a notice on every change of an order's state, authenticated for its receiver, safe to receive
repeated or out of order, and the receiver able to ask for the current state (`THR-103`). The SAD's §3 states the
contract but no ADR said how. `T-023-01` to `T-023-03` built it (`PLAN.md:826-828`).

## Decision (as built)

1. **A signature, not a shared secret.** A sealed notice is `{"notice": …, "signature": …}`. The signature is
   Ed25519, by the deployment's notice key, over a domain tag followed by the RFC 8785 canonical form of the notice
   (`components/core-orch/src/notice/wire.rs:1-10`). The domain tag means a notice's signature never verifies as a
   provider's statement.
2. **Addressed.** What is signed names the deployment, the receiver (its party and the role it receives in), and what
   the notice is about. A notice taken by anyone else, or at another deployment, fails its check (`Inbox::take`).
3. **Safe to repeat and reorder.** Each order's notices carry a sequence counted from 1 in log order. The receiver
   keeps the latest and takes only a later one, and a gap shows as missing (`components/core-orch/src/notice/`).
4. **Current state on request.** The receiver can ask for an order's current state. Policy decides the read and it is
   recorded either way; an allowed reader gets the order's latest change, sealed for it and marked as current.
5. **Delivery.** At least once, retried up to a bound counted from a ledger, so a restart gives no fresh bound. Each
   notice delivered or abandoned is summarised once in the log (`notice_summary`). The operator's warning path has a
   heartbeat of its own, and silence on it is noticed on a second path (`REQ-ORD-7`)
   (`components/core-orch/src/notice/mod.rs:59-80`).

## Consequences

- A receiver needs the deployment's notice public key to check a notice. Publishing it is the operator's.
- A notice says nothing a receiver can't also pull: the current-state read is the source of truth, and the notice is
  the prompt to read it (`INTEGRATORS.md`).
