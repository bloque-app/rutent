# Amendments to `SPEC.md`

A ruling reaches `SPEC.md` only through an amendment: the method this project follows (Narthex, the specification
method named in `PLAN.md`) never edits the specification directly, but writes each change down first. Each amendment is a file here, written before the edit it asks for, so it can be reviewed and ruled
before it is applied. `SPEC.md`'s front matter lists every amendment and its status.

Until v0.5.0-draft, `SPEC.md` was edited in place (v0.4.2, 23 Nov 2026) with no amendment file. `AMD-001` to
`AMD-009` record those edits after the fact, so the trail is complete (a gap the project's review of 14 Dec 2026 found:
the specification had changed with no amendment to show for it).

## Format

One file per amendment, `AMD-NNN-<short-name>.md`, with these fields:

| Field | What it holds |
|---|---|
| `id` | `AMD-NNN`, numbered from 001. Stable forever and never reused, as every identifier in `SPEC.md` is. |
| `date` | When the amendment was written. For one recorded after the fact, also the date of the edit it records. |
| `changes` | The `SPEC.md` identifiers it changes (`REQ-*`, `INV-*`, `AC-*`, `THR-*`, `OBL-*`, rows of a table by name). |
| `status` | `applied`, `applied (recorded after the fact)`, `held` (waits for the owner and lead to rule), `withdrawn`, or `superseded by AMD-NNN`. |
| `source` | The ruling, pull request or commit it comes from, and the code or contract it records, cited as `path:line` at the commit named. |
| Before | The text of each changed row as it stood, verbatim. |
| After | The text proposed or applied, verbatim. |
| Why | What the change records or decides, in plain words. |

What may be applied without a ruling: text that only records what the code and contracts at `m4` already do and
contradicts nothing in `SPEC.md`. What waits for a ruling (`held`): a design choice, anything that weakens a
MUST, and anything that changes who bears a loss. Each one's `Why` says what it decides.

## Codes used here

Task codes (`T-020-18`), features (`F-020`), plan decisions (`DEC-10`) and milestones (`M4`) are defined in
`PLAN.md`. Names in backticks such as `m4-backup-window` are the ids of the owner's rulings, each stated in
`PLAN.md` §1 where the plan uses it. `#634` is a pull request in this repository.

## Index

Status as of `SPEC.md` v0.5.0-draft. Code citations are at `origin/m4` `236b0003`.

| Id | Title | Changes | Status |
|---|---|---|---|
| [`AMD-001`](AMD-001-ac17-not-known.md) | An unreachable verifier gives "not known" | `AC-17` | applied (recorded after the fact) |
| [`AMD-002`](AMD-002-holding-balance-evidence.md) | A holding account's balance kept only as evidence outside the log | `REQ-AUD-6` | applied (recorded after the fact) |
| [`AMD-003`](AMD-003-false-judgement-stuck-bearer.md) | The operator bears a stuck order's loss from a false judgement | `REQ-ORD-28`, `REQ-CPL-12`, `THR-91`, limit of `THR-91` | applied (recorded after the fact) |
| [`AMD-004`](AMD-004-cat5-timing-residual.md) | The timing link between one customer's questions is accepted for v0 | accepted-limits table (limit of `THR-47`) | applied (recorded after the fact) |
| [`AMD-005`](AMD-005-stuck-same-actor-reaches.md) | Two actors whose chains meet nowhere below the operator | `OBL-2` | applied (recorded after the fact) |
| [`AMD-006`](AMD-006-recheck-amendments.md) | `THR-130` and `THR-57` take the threat re-check's sentences | `THR-130`, `THR-57` | applied (recorded after the fact) |
| [`AMD-007`](AMD-007-false-judgement-recovery-open.md) | From whom the operator recovers a stuck order's loss is open | `REQ-CPL-12`, `THR-91`, limit of `THR-91` | applied (recorded after the fact) |
| [`AMD-008`](AMD-008-thr47-timing-ending.md) | `THR-47`'s ending names the timing link; the limit covers one provider too | `THR-47`, limit of `THR-47` | applied (recorded after the fact) |
| [`AMD-009`](AMD-009-obl2-permissions.md) | Each of `OBL-2`'s two actors holds both steps' permissions | `OBL-2` | applied (recorded after the fact) |
| [`AMD-010`](AMD-010-stuck-segment-outcome.md) | How an unknown outcome is settled, and who confirms a stuck segment's | `REQ-ORD-1`, `REQ-AUZ-4` | applied |
| [`AMD-011`](AMD-011-linked-order-acceptance.md) | The customer's acceptance of a linked order for a stuck part | `REQ-ORD-43` | applied |
| [`AMD-012`](AMD-012-public-transaction-evidence.md) | A public movement is tied to its segment by its transaction; an ambiguous match settles nothing | `REQ-ORD-39` | applied |
| [`AMD-013`](AMD-013-public-node-readable.md) | A public node is routed through only while its movements can be read | `REQ-CAT-22` | applied |
| [`AMD-014`](AMD-014-arrival-notices.md) | Arrival notices: one reference per credit, and the automatic deposit's destination | `REQ-ORD-23`, `REQ-ORD-13` | applied |
| [`AMD-015`](AMD-015-batched-payouts.md) | A reserve that pays deposits out in batches can't end a route | `REQ-ORD-33` | applied |
| [`AMD-016`](AMD-016-outbound-answer-record.md) | An outbound call's record names what the destination answered | `REQ-MDL-8`, `REQ-MDL-11` | applied |
| [`AMD-017`](AMD-017-held-after-restore.md) | Orders a restored state lacks are held for the operator | `REQ-OPS-3` | applied |
| [`AMD-018`](AMD-018-shared-credential-proxy.md) | The shared credential proxy in v0 | accepted-limits table, `THR-79` (`REQ-MDL-6`, `REQ-MDL-9` unchanged, binding before any outside provider) | held |
| [`AMD-019`](AMD-019-reserve-owned-holding.md) | Holding accounts a reserve owns at a public node | `REQ-CAT-23`, `REQ-AUD-15`, `REQ-ORD-40`, `INV-1`, `AC-39` | held |
| [`AMD-020`](AMD-020-reversal-closed-by-resolution.md) | A stuck resolution closes the part's owed reversals, unpaid | `REQ-CAT-7` | held |
| [`AMD-021`](AMD-021-revoked-login-refusals.md) | A revoked login's repeated refusals are counted, not recorded | `REQ-AUD-1` | held |
| [`AMD-022`](AMD-022-arrival-stated-twice.md) | A reserve that states one credit twice bears the loss | `REQ-ORD-23` | held |
| [`AMD-023`](AMD-023-checker-is-operator-staff.md) | The appointed checker is the operator's own staff in v0 | accepted-limits table (`REQ-AUD-9`, `REQ-AUD-10`, `INV-6`, `GUA-3` unchanged) | held |
| [`AMD-024`](AMD-024-revoked-release-marked-stale.md) | A revoked release's segments move once the operator marks it stale | `REQ-MDL-20` | held |
| [`AMD-025`](AMD-025-pay-ins-pauses-information-observation.md) | Pauses, information requests, observation of outer nodes, and pay-ins a withdrawal spends once | `REQ-CAT-24`, `REQ-CAT-25`, `REQ-CAT-26`, `REQ-ORD-44`, `REQ-ORD-45`, `REQ-ORD-46` (new); `REQ-ORD-40` | applied |

## Behaviours checked that need no amendment

Each M4 behaviour below was read in the contracts' changelogs and the code at `236b0003`, and an existing
requirement already says what it does. No text changes; the mechanism belongs to the architecture document (`ARCHITECTURE.md`) and the ADRs.

| Behaviour | Where it is | Requirement that covers it |
|---|---|---|
| The operator transport and its contract: every operator call over the core host's transport, authenticated by client certificate, each decided by Core's policy under its own permission | `contracts/operator-transport/CHANGELOG.md:24-39`; `components/core-host/src/calls.rs` | `REQ-AUZ-1` (authentication says who, policy decides), `REQ-AUZ-6` (separate permissions, each recorded), `REQ-AUD-1` |
| The intake contract: the integrator's surface, versioned on its own, with an idempotency key and a told stream to the order's end | `contracts/intake/CHANGELOG.md:40-61`, `:26-38` | `REQ-OPS-5`, `REQ-ORD-19`, `REQ-ORD-20` (receiver can ask the current state), `REQ-ORD-6` |
| A takeover of the providers' state journal, and a release admitted, each a decided operator action under its own permission | `contracts/operator-transport/CHANGELOG.md:17-22`; `contracts/core-internal/CHANGELOG.md:62-69`, `:164-172` | `REQ-AUZ-1`, `REQ-AUZ-6`, `REQ-MDL-4` |
| A status question answered by the version in force when the transaction's own is stale or revoked, refused when it is declared exploited | PR #626 (`a59e4ab5`) | `REQ-MDL-19`, `REQ-MDL-20` |
| A sessionless tuple with no price in force is asked at the quote, and a lapsed price is no price | PR #652 (`413ee565`) | `REQ-QTE-4` |
| A statement under an older protocol version is taken only until its cutover date | `contracts/provider-role/CHANGELOG.md:111-119` | `REQ-PRT-1`, `REQ-PRT-4`, `THR-64` |
| A refusal of a revoked login is recorded (the first one per list) | `components/core-host/src/calls.rs:486-510` | `REQ-AUD-1`, except the later refusals: `AMD-021` |
| The log stamps a stated entry's received time from its own clock | `contracts/core-internal/CHANGELOG.md:204-205` | `REQ-AUD-1` ("the source of 'when' MUST be stated"), `THR-3` |
| A private node's record asked of its publisher's provider, under a transaction of its own, about named transactions only | `contracts/provider-role/CHANGELOG.md:71-93` | `REQ-ORD-41` |
| A reserve declares whether it answers hold requests, and is asked for a hold only then | `contracts/provider-role/CHANGELOG.md:100-109` | `REQ-QTE-15` |
| A compliance condition is each provider's own (deposit into a ledger unchecked, withdrawal checked), with no rule in rutent | `PLAN.md:104` (`comp-direction-rule`, `comp-provider-gate`) | `REQ-CPL-6`, `REQ-ORD-32`; the owner ruled no `SPEC.md` rule |
