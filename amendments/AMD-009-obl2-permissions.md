# AMD-009: each of `OBL-2`'s two actors holds both steps' permissions

| Field | Value |
|---|---|
| id | `AMD-009` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `OBL-2` |
| status | applied (recorded after the fact) |
| source | Review of PR #243, round 1, finding 10; applied in commit `0f042a52` |

## Before

The text `AMD-005` applied:

> `OBL-2`: "… Its own staff and agents MUST include two actors whose chains of accountable parties meet nowhere below the operator, since actors whose chains meet there count as one (`REQ-AUZ-4`, `REQ-AUZ-8`); without them, no stuck order can be resolved."

## After

> `OBL-2`: "… Its own staff and agents MUST include two actors whose chains of accountable parties meet nowhere below the operator, each holding the permissions for a stuck order's two steps, since actors whose chains meet there count as one (`REQ-AUZ-4`, ADR-0011); without them, no stuck order can be resolved."

## Why

Two separate actors aren't enough if only one of them holds the permission to decide and only the other the
permission to move: then each stuck order needs that exact pair. Each actor holds both, so either can take either step
while the other takes the other. The comparison of chains is ADR-0011's, not `REQ-AUZ-8`'s, so the citation changed.
