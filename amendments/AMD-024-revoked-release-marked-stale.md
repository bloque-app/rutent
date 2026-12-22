# AMD-024: a revoked release's segments move once the operator marks it stale

| Field | Value |
|---|---|
| id | `AMD-024` |
| date | 2026-12-21 |
| changes | `REQ-MDL-20` |
| status | applied |
| source | The pull request `prov: mark_stale moves segments off a revoked release (red first)` into `m4`; `components/prov/src/module/lifecycle.rs:543` (`Lifecycle::is_marked_stale`), `:1005-1054` (`Lifecycle::mark_stale`) |

## What the code does

The operator may mark a revoked version stale. Every segment in flight on it then moves to the version in force, each
move recorded in the segment's record, as any stale mark moves segments (`REQ-MDL-19`, `REQ-MDL-5`). The version keeps
its revoked mark, so it takes no new segment and is never put back in force. A version declared actively exploited is
still never marked stale, and its segments are refused, not moved. A version is marked stale once: a second stale mark
is refused, whether or not the version was revoked. A stale mark is still refused while a release is staged
(ADR-0014, `THR-16`) and where nothing newer is in force.

## Before

> | `REQ-MDL-20` | A segment in flight on a revoked version MUST finish on it, unless that version is declared actively exploited. | `PS-86` | Test both cases. |

## After

> | `REQ-MDL-20` | A segment in flight on a revoked version MUST finish on it, unless that version is declared actively exploited, or the operator marks it stale, in which case it moves as `REQ-MDL-19` and `REQ-MDL-5` say and the version stays revoked. | `PS-86` | Test all three cases. |

## Why

Read together, `REQ-MDL-19` (a segment whose version is marked stale runs on the newest version available) and
`REQ-MDL-20` (a segment on a revoked version finishes on it) left no way to move a segment off a revoked version. The
platform refused any stale mark of a revoked version, so its segments stayed on a release that no longer runs. A
release that won't run again (its process gone, or never admitted again after a restart) could then never carry those
segments on. The change lets the operator move them, using the stale mark's own permission (`REQ-MDL-5`). The move
still goes only to the version in force, which was accepted, and never past a staging (`THR-16`). The exploited case is
unchanged.

It narrows a MUST by one case that only the operator's decision can trigger. This repository's rule
(`amendments/README.md`) sends a narrowed MUST to a ruling, so a reviewer may move this amendment to `held`, and the
code change would wait with it.
