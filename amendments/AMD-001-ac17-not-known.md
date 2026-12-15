# AMD-001: an unreachable verifier gives "not known"

| Field | Value |
|---|---|
| id | `AMD-001` |
| date | 2026-12-14, recording an edit of 2026-11-23 |
| changes | `AC-17` |
| status | applied (recorded after the fact) |
| source | Decision-form item `spec-ac17-not-known`, answered by the owner on 2026-11-18; applied in commit `19ded70b` (SPEC.md 0.4.2) |

## Before

> | `AC-17` | Given an unreachable verifier, then the decision is a refusal, and no value moves. | `REQ-AUZ-5` |

## After

> | `AC-17` | Given an unreachable verifier, then the decision is "not known", and no value moves. | `REQ-AUZ-5` |

## Why

`REQ-AUZ-5` already said an unreachable verifier or policy service gives "not known". `AC-17` said "a refusal", so the
acceptance test asked for something the requirement didn't. The owner chose the requirement's wording. The scenario
test was renamed to match (`conformance/scenarios/tests/authz_scenarios.rs`,
`unreachable_verifier_gives_not_known_and_nothing_moves`).

Part of the change that made `SPEC.md` version 0.4.2. The front matter's `status` and `updated` lines changed with it.
