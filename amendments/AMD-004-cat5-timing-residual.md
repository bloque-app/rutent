# AMD-004: the timing link between one customer's questions is accepted for v0

| Field | Value |
|---|---|
| id | `AMD-004` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | the "Accepted under earlier rulings" table (a new row, limit of `THR-47`) and its introduction |
| status | applied (recorded after the fact). Refined the same day by `AMD-008`. |
| source | Decision-form item `cat5-timing-residual`, answered by the owner on 2026-11-18; applied in commit `19ded70b` (SPEC.md 0.4.2) |

## Before

Introduction: "Each was ruled on its own item, and the lead confirmed them together under R119."

No row for `THR-47`.

## After

Introduction: "Each was ruled on its own item, and the lead confirmed them together under R119. The last row was
accepted by the owner on the decision form on 2026-11-18."

> | Limit of `THR-47` | `cat5-timing-residual` | In v0, the timing of one customer's questions can link them across providers, though each is its own transaction (`REQ-CAT-5`): jitter of a few hundred milliseconds won't break a link between asks seconds apart at v0's volume. Revisited when volume gives cover |

## Why

`REQ-CAT-5` gives each provider question its own transaction, so a provider can't see that a rival was asked. The
threat re-check (`T-025-04`) found that the timing of the questions still links them. The owner accepted that residual
for v0 rather than add jitter that wouldn't break the link at v0's volume.
