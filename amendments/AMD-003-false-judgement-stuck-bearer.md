# AMD-003: the operator bears a stuck order's loss from a false judgement

| Field | Value |
|---|---|
| id | `AMD-003` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `REQ-ORD-28`, `REQ-CPL-12`, `THR-91`, the stated limit of `THR-91` |
| status | applied (recorded after the fact). Refined the same day by `AMD-007`. |
| source | Decision-form item `false-judgement-stuck-bearer`, answered by the owner on 2026-11-18; applied in commit `19ded70b` (SPEC.md 0.4.2) |

## Before

> | `REQ-ORD-28` | With no route left, an order MUST become stuck. The operator resolves and bears it, and its processing MUST be recorded (`REQ-AUZ-4`). In normal conditions an order MUST NOT be rolled back: a failed segment is met by recalculation. | … |

> | `REQ-CPL-12` | The loss from a false judgement by a verifier or reserve MUST fall on the provider that relied on it. Records MUST show whose judgement it was and who relied on it, so that provider can recover under contract, which is outside this document. | `PS-156`, `THR-91` | Inspection: no path charges that loss to the operator or a customer; test: the record names the judgement's maker and the provider relying on it. |

`THR-91`, cost column: "Provider, and the people it should have stopped. The provider that relied on it carries the
loss (`REQ-CPL-12`)".

Limit of `THR-91`: "A verifier or reserve can state something false. The provider that relied on it carries that loss
(`REQ-CPL-12`)."

## After

> | `REQ-ORD-28` | With no route left, an order MUST become stuck. The operator resolves and bears it, whatever left it stuck, a false judgement included (`REQ-CPL-12`), and its processing MUST be recorded (`REQ-AUZ-4`). In normal conditions an order MUST NOT be rolled back: a failed segment is met by recalculation. | … |

> | `REQ-CPL-12` | The loss from a false judgement by a verifier or reserve MUST fall on the provider that relied on it. Records MUST show whose judgement it was and who relied on it, so that provider can recover under contract, which is outside this document. Where the false judgement leaves an order stuck, `REQ-ORD-28` governs: the operator bears the loss, then recovers it under contract from the party whose judgement was false, which the records name. | `PS-156`, `THR-91` | Inspection: no path charges that loss to a customer, nor to the operator except on a stuck order (`REQ-ORD-28`); test: the record names the judgement's maker and the provider relying on it. |

`THR-91`, cost column: "… The provider that relied on it carries the loss (`REQ-CPL-12`), or the operator where it
leaves an order stuck, recovering it from the judgement's maker (`REQ-ORD-28`)".

Limit of `THR-91`: "… The provider that relied on it carries that loss (`REQ-CPL-12`); where it leaves an order stuck,
the operator bears it and recovers it from the judgement's maker (`REQ-ORD-28`)."

## Why

`REQ-CPL-12` put a false judgement's loss on the provider that relied on it, and `REQ-ORD-28` put every stuck order on
the operator. Where a false judgement leaves an order stuck, the two disagreed. The owner ruled that the stuck-order
rule wins: the operator bears the loss, then recovers it under contract.

**This is the rule** (finding F4 of the phase-compliance review of 14 Dec 2026). ADR-0012:60-61 still says the loss
falls "on the relying provider, not the operator"; that ADR text is stale, and package A2 brings it in line with
`SPEC.md`. Verifiers and judgements are deferred to v1 (`DEC-16`), so no code yet charges a verifier's false judgement.
