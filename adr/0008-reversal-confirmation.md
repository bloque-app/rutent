---
status: Accepted (Pablo, 2026-11-06, decision-form item `reversal-confirmation-source`); amended 2026-12-15 (the publisher clause and the origin reserve's own word, as the spec and the code have them)
decision_item: reversal-confirmation-source
supersedes: adopts suggestions/ADR-007-reversal-confirmation.md
---

# ADR-0008: Who confirms a reversal

## Context

`REQ-ORD-3` requires a reversal to count as complete only on a statement from a party other than the provider
that failed the segment. `suggestions/ADR-007` proposes the origin node's own reserve as that party, since it is
the party that sees the arrival first-hand and asking it adds no new party to the system.

## Options considered

1. **Public-record reading.** Only works where a public record exists; needs a host-side reader (this is what
   `CMP-EVIDENCE`, ADR-0007, already provides for public nodes) — not available at a private node.
2. **Customer confirmation.** Slow, and the customer has a stake in the answer.
3. **The failed provider's own statement.** Excluded outright by `REQ-ORD-3`'s own text.
4. **The origin node's own reserve's signed statement**, naming the segment's transaction, amount and asset only
   — never a general sufficiency claim, which would make it a balance check under `REQ-CAT-4` instead.

## Decision

Option 4. The statement must speak only to that specific credit's arrival, never to sufficiency in general.
Recorded as "the reserve's word," graded per ADR-0007's scale (typically grade 3 or 4, depending on whether the
reserve itself operates on a public or private node) — not elevated to a fact rutent independently verifies.

## Consequences

- A failed *withdrawal* (the very first segment) has no reversal to confirm by this mechanism — `REQ-ORD-40`
  already handles that case by cancelling the order outright, with no downstream effect.
- **Unresolved by this ADR, carried forward as an open design point**: a node with several reserves, where value
  returns to a *different* reserve than the one that saw it leave, has no settlement path yet. Flagged in
  `suggestions/README.md`'s own gap list; not blocking this ADR's adoption, since the common case (single reserve
  per node) is fully covered, but should become its own decision-form item before a multi-reserve node is ever
  admitted to the catalogue.
- This mechanism catches *forgery* (a false statement from a party that would need to lie outright), not
  *falsehood* (two colluding parties agreeing on a false statement) — the same caveat ADR-0007 and ADR-0009 both
  carry; it is not re-derived independently each time, but it is real in all three places.

## Amendment: the publisher, and the origin reserve's own word (2026-12-15)

Recorded after the compliance review of 14 Dec 2026 (finding F2), checked against the code at `m4` `2af2f52f`. It
corrects how this ADR restates `REQ-ORD-3`; option 4 stays the decision.

- **The Context's restatement is short.** `REQ-ORD-3` (`SPEC.md:229`) requires a statement from a party other than
  the provider that failed **and its publisher**. The publisher clause is part of the rule.
- **Option 3 is not excluded outright.** Where the failed provider is itself the reserve at the node the value comes
  back to, its own statement counts, **labelled as its word** (`SPEC.md:229`, second sentence). Inside a private node,
  its publisher's word counts, labelled as the publisher's.
- **What the code does** (`components/core-orch/src/reversal/judge.rs`), which follows the spec:
  - the failed provider's own statement is refused unless it is the origin reserve (`:218-221`,
    `FailedProvidersOwn`), and any maker but the origin reserve completes nothing (`:222-224`,
    `NotTheOriginReserve`);
  - an origin reserve with the same publisher as the failed provider is refused (`:233-239`, `SamePublisher`), and so
    is a maker the catalogue names no publisher for (`:229-231`, `NoPublisher`);
  - the confirmation must name the reversed segment (`AnotherSegment`), its asset (`AnotherAsset`) and its full amount
    (`NotInFull`) (`:260-270`);
  - what counts is labelled the reserve's word (`Word::Reserves`, `:240`). The origin reserve's word about its own
    segment is graded a statement; its signed confirmation of another provider's reversal is graded signed by its
    maker (`:272-276`);
  - inside a private node, the failed provider's own answer counts only where its publisher holds the node and the log
    binds it as that publisher's, labelled `Word::Publishers` and graded a statement (`:350-366`).
