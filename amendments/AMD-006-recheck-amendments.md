# AMD-006: `THR-130` and `THR-57` take the threat re-check's sentences

| Field | Value |
|---|---|
| id | `AMD-006` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `THR-130`, `THR-57` (their ending column) |
| status | applied (recorded after the fact) |
| source | Decision-form item `recheck-amendments`, answered by the owner on 2026-11-18 (the threat re-check `T-025-04`'s amendments); applied in commit `19ded70b` (SPEC.md 0.4.2) |

## Before

`THR-130`, ending: "Mitigated (prevents): `REQ-AUD-14`"

`THR-57`, ending: "Mitigated (bounds): `REQ-MDL-11`, `REQ-CAT-1`"

## After

`THR-130`, ending: "Mitigated (prevents): `REQ-AUD-14`. Checkpoints reveal no size or timing of activity. A party's
receipt names the log's size when it was issued, so that party can learn growth between two receipts (accepted for
v0)."

`THR-57`, ending: "Mitigated (bounds): `REQ-MDL-11`, `REQ-CAT-1`. A name lookup is given up at the deadline; its thread
lives until the resolver returns, at most four per provider."

## Why

The threat re-check (`T-025-04`) found two residuals the endings didn't state: a party's own signed receipts reveal the
log's growth between them, and a name lookup that times out leaves its thread running. The owner accepted both and
asked that each ending say so.
