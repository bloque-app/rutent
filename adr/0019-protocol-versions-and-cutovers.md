---
status: Accepted, records built behaviour (2026-12-15). Written after the fact, from the code at `m4` `2af2f52f`; the decisions it records were made in the task rows `T-020-54` and `T-030-08`.
decision_item: none of its own (found missing when the ADRs were checked against the code; no ADR decided this mechanism)
supersedes: none
---

# ADR-0019: Protocol versions and cutovers

## Context

`REQ-PRT-2` requires each protocol change to say whether a party may ignore it, never letting one that adds a
protection be ignored, and a segment's resolution not to depend on which side of a migration it lands. `REQ-PRT-4`
requires a protocol bump to force every provider at a stated cutover date (`THR-64`). `M3` built the mechanism
(`T-020-54`, `PLAN.md:747`) and `M4` the runner that carries cutovers out in production (`T-030-08`, `PLAN.md:1054`).

## Decision (as built)

1. **One setting holds the versions in force.** The catalogue serves the current protocol version and each older one
   the operator's decided setting put in force, each with its cutover date
   (`components/prov/src/catalogue/advertisements.rs:139-161`). The platform and the catalogue read their versions
   from that one setting, so they can't differ.
2. **Judged at the segment's beginning.** A provider's statement under an older version is taken only if the
   segment it answers began before that version's cutover. So a segment begun before a cutover resolves by the
   version it began under, whichever side of the date its result lands on, and a segment begun after takes no
   statement under the old version (`advertisements.rs:443-447`). The version is judged at Core's clock, never the
   statement's own time, so a holdout can't date a statement back (`advertisements.rs:486-492`).
3. **Every change says whether it may be ignored.** From version 4.0.0 of a contract, each changelog entry says
   `Ignorable: yes` or `Ignorable: no`, and one that adds a protection must say no. The contract guard enforces it
   (`tools/contract-guard/src/lib.rs:27-29`), and the cutover runner refuses a change whose entry breaks it
   (`deployment/cutover/src/lib.rs:4-6`).
4. **The runner.** `deployment/cutover/` sets a cutover date through the operator's command and reports, daily until
   the date and once after it, every provider whose accepted advertisement isn't at the new version. The core host
   watches for a missed daily report and raises a signal (`components/core-host/src/cutover.rs:1-10`).

## Consequences

- A provider that doesn't move by the date is a holdout: its statements are void from then on, and its tuples leave
  routing.
- Moving a cutover date changes nothing for a segment already begun.
