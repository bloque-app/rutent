# AMD-007: from whom the operator recovers a stuck order's loss is open

| Field | Value |
|---|---|
| id | `AMD-007` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `REQ-CPL-12`, `THR-91`, the stated limit of `THR-91` |
| status | applied (recorded after the fact). The question it leaves open is ruling `false-judgement-recovery`, still unanswered. |
| source | Review of PR #243 (the owner's answers of 2026-11-18), round 1, finding 4; applied in commit `0f042a52` |

## Before

The text `AMD-003` applied:

> `REQ-CPL-12`: "… Where the false judgement leaves an order stuck, `REQ-ORD-28` governs: the operator bears the loss, then recovers it under contract from the party whose judgement was false, which the records name."

`THR-91`, cost column: "… or the operator where it leaves an order stuck, recovering it from the judgement's maker
(`REQ-ORD-28`)".

Limit of `THR-91`: "… where it leaves an order stuck, the operator bears it and recovers it from the judgement's maker
(`REQ-ORD-28`)."

## After

> `REQ-CPL-12`: "… Where the false judgement leaves an order stuck, `REQ-ORD-28` governs: the operator bears the loss, then recovers it under contract (`OBL-2`), the records naming the judgement's maker and the provider that relied on it. From whom it recovers is open (ruling `false-judgement-recovery`)."

`THR-91`, cost column: "… or the operator where it leaves an order stuck, which bears it, then recovers it under
contract (`REQ-ORD-28`)".

Limit of `THR-91`: "… where it leaves an order stuck, the operator bears it, then recovers it under contract
(`REQ-ORD-28`)."

## Why

The owner's answer said the operator bears the loss; it didn't say from whom the operator recovers it, the judgement's
maker or the provider that relied on it. `AMD-003` had named the maker. The review took that out and left the question
open open for the owner's ruling, so `SPEC.md` claims no more than the ruling.
