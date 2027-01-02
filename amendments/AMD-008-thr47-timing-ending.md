# AMD-008: `THR-47`'s ending names the timing link; the limit covers one provider too

| Field | Value |
|---|---|
| id | `AMD-008` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `THR-47` (its ending), the accepted limit of `THR-47` |
| status | applied (recorded after the fact) |
| source | Review of PR #243, round 1, finding 5; applied in commit `0f042a52` |

## Before

`THR-47`, ending: "Mitigated (prevents): `REQ-CAT-5`"

Limit of `THR-47` (as `AMD-004` added it): "In v0, the timing of one customer's questions can link them across
providers, though each is its own transaction (`REQ-CAT-5`): …"

## After

`THR-47`, ending: "Mitigated (prevents): `REQ-CAT-5`. The timing of one customer's asks can still link them (accepted
for v0, `cat5-timing-residual`)."

Limit of `THR-47`: "In v0, the timing of one customer's questions can link them, at one provider or across colluding
ones, though each is its own transaction (`REQ-CAT-5`): …"

## Why

The threat's ending still claimed "prevents" while the accepted limit said the link survives. The ending now points to
the limit. The limit also named only links "across providers", while the same timing lets one provider link its own
questions.
