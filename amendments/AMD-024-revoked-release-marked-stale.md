# AMD-024: a revoked release's segments move once the operator marks it stale

| Field | Value |
|---|---|
| id | `AMD-024` |
| date | 2026-12-21 |
| changes | `REQ-MDL-20` |
| status | held |
| source | The pull request `prov: mark_stale moves segments off a revoked release (red first)` into `m4`. What it changes, at `origin/m4` `43de33f0`: `components/prov/src/module/lifecycle.rs:986-1028` (`Lifecycle::mark_stale`, which refuses any marked version at `:1002-1004`) and `components/core-orch/src/segments/lifecycle.rs:626-672` (`standing_of`, any mark read as done at `:646`). The new code is `Lifecycle::mark_stale`, `Lifecycle::is_marked_stale` and `Lifecycle::in_force_after` in the first file, and `standing_of` with `standing_of_no_stale_mark` in the second, at this pull request's head |

## What the code does

The operator may mark a revoked version stale. Every segment in flight on it then moves to the version in force, and
each move is recorded in the segment's record, as with any stale mark (`REQ-MDL-19`, `REQ-MDL-5`). The version keeps
its revoked mark, so it takes no new segment and is never put back in force. A version declared actively exploited is
still never marked stale, and its segments are refused, not moved. A version is marked stale once: a second stale mark
is refused, whether or not the version was revoked. A stale mark is still refused while a release is staged
(ADR-0014, `THR-16`) and where nothing newer is in force. It never moves segments back to an older version: revoking the
version in force puts the older one before it back, and the revoked version's stale mark is then refused
(`OlderInForce`), since the version in force was first placed before it (`REQ-MDL-4`). Versions are ordered by when
each was first placed, staged or put in force, which is the order they were accepted in: a release is placed only as it
is accepted, and the platform's record holds that order. So a release rolled back from its staging, or staged and not
started again after a restart, was never in force but still has its segments moved to a release placed after it. When
Core reopens and finds a stale mark's result missing, it reads a revoked version that was never marked stale as it
reads an unmarked one, by the same function the platform refuses by, so it never records such a mark `done` unless the
platform holds it. An untaken stale mark of a version declared exploited it records `failed`.

## Before

> | `REQ-MDL-20` | A segment in flight on a revoked version MUST finish on it, unless that version is declared actively exploited. | `PS-86` | Test both cases. |

## After (proposed)

> | `REQ-MDL-20` | A segment in flight on a revoked version MUST finish on it, unless that version is declared actively exploited, or the operator marks it stale, in which case it moves as `REQ-MDL-19` and `REQ-MDL-5` say and the version stays revoked. | `PS-86` | Test all three cases. |

## Why it waits

It weakens a MUST: `REQ-MDL-20` asks that a segment on a revoked version finish on it, with only the exploited case
excepted. This adds a second exception.

## Recommendation

Accept. Read together, `REQ-MDL-19` (a segment whose version is marked stale runs on the newest version available) and
`REQ-MDL-20` left no way to move a segment off a revoked version. The platform refused any stale mark of a revoked
version, so its segments stayed on a release that no longer runs: its process gone, or its release never admitted
again after a restart. The exception is taken only by the operator, under the stale mark's own permission
(`REQ-MDL-5`). It moves a segment only to the version in force, which was accepted and placed after the
revoked one, never back to an older version (`REQ-MDL-4`) and never past a staging (`THR-16`). The exploited case is
unchanged.

Until this is ruled, `SPEC.md` keeps `REQ-MDL-20` as it was, and the code that lets the operator take the mark stands
on this held amendment, as `AMD-021`'s did.
