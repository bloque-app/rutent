# A protocol cutover

Owned by F-033 (`T-033-01`). For the operator moving the deployment from one protocol version to the next
(`REQ-PRT-2`, `REQ-PRT-4`). The tool is `rutent-cutover` (`deployment/cutover/`), built beside the supervisor; it
reaches Core only through `rutent-core-call`, as the operator's login, so policy decides each call and the log
records it.

## What a cutover is

The catalogue holds the protocol versions in force: the new one, and each older one with its **cutover date**. Until
the date a provider's statements under the older version still count. From the date on, a statement under it is void.
The platform and the catalogue take their versions from this one setting, so they cannot differ.

A segment that began under the older version is resolved by the version it began under, whenever its answer lands,
even after the date (drill 2). A segment that begins after the date is not.

## Before the date is set

1. **The new version's changelog entry says, for each change, whether a party may ignore it** (`Ignorable: yes` or
   `Ignorable: no`; none that adds a protection says yes). Check it:
   `rutent-cutover check CHANGELOG VERSION`. It is the contract guard's own rule, not a copy of it. An entry that
   lists no change, or is missing, is refused. `set` runs this check itself and sets nothing if it fails.
2. The deployment's operator login must hold `setting:cutover` and `read_advertised_versions` in the register; the
   standalone deployment's does.

## Setting it

```
rutent-cutover set CHANGELOG --to NEW --from OLD --cutover DATE \
  --core-call BIN --root ROOT --chain CHAIN --key KEY --host NAME --at ADDRESS
```

`DATE` is RFC 3339 UTC. It checks `NEW`'s entry, then sets `OLD`'s cutover through `set_setting`: `OLD` stays in force
until `DATE`, and `NEW` is current. Exit 0 is done; 1 is refused or not carried out (the message says which, and
nothing was set); 2 is a usage error. Pick a date far enough out for every provider to publish under `NEW`: the report
below tells you who has not.

## Until the date: the daily report

```
rutent-cutover report --to NEW  --core-call BIN --root ROOT ...
```

It writes a line of counts (`cutover report: N of M providers not at NEW`), a line `in force: OLD until DATE` for each
older version, and a `holdout:` line for each provider whose accepted advertisement is under another version, with
when it was made. Chase each holdout with its publisher before the date.

Run it **daily from the day the cutover is set until the date, and once after it.** The deployment's timer for it is
`T-030-12`'s; **until that exists, the operator runs it by hand**. Each run is a read the log records, which is how
the core host knows it ran.

**The report missed.** If no report has run for 25 hours (a day and an hour's grace) since the last one, or since the cutover was set
where none came later, and no report has run after the date, the core
host writes a line to its standard error once, and `rutent_cutover_reports_missed` is above zero (the
`CutoverReportMissed` signal of `operations/slos.md`) until the next report. It rises after the date too, until the one report the date calls for. Look at why the timer or the run stopped,
fix it, and run `report` once: the signal clears.

## At the date

Run `report` once after it. A holdout still named now has its statements void from the date for any segment that begins
after it (drill 2). A segment that began before the date is still resolved by the version it began under. Whether a
date already set can be moved is not drilled, so this runbook gives no step for it: decide on the date before it is set.

## Drills

| Drill | Where |
|---|---|
| The runner sets a cutover and reports on the running deployment; an entry that says nothing is refused with nothing set, and the next report still names the cutover | `deployment/bdd/tests/cutover.rs`: `cutover_runner_sets_the_cutover_and_reports_on_the_deployment` (needs `RUTENT_STANDALONE`, a deployment that is up) |
| A provider on the older version: its advertisement is taken before the date and survives a reopen; its answer landing after the date for a segment begun before it is taken; a statement for a segment begun after it is void | `conformance/scenarios/tests/protocol_cutover.rs`: `old_version_provider_survives_its_cutover_and_a_reopen_by_the_version_its_segment_began_under`, `statement_about_an_order_by_a_provider_whose_segment_began_after_the_cutover_is_void_under_the_old_version_end_to_end`, `status_answer_of_a_holdouts_late_deposit_is_taken_after_the_cutover_for_a_segment_begun_before_it` |
| The read of the advertised versions rests on its permission and names the cutovers; a missed daily report raises the signal until the next | `components/core-host/tests/cutover.rs`: `operators_read_of_the_advertised_versions_rests_on_its_permission_and_names_the_cutovers`, `missed_daily_cutover_report_raises_a_signal_until_the_next_report` |

The first runs against the deployment. The deployment's catalogue lists no provider's advertisement until `T-030-16`'s
grants do, so its report names no holdout; the second and third rows are where a holdout is drilled, in process.

## Not covered here

The protocol change's own release (contract versioning is the guard's), a provider's move to the new version (the
publisher's), and the cutover of a deployment's protocol version in its settings (`protocol_version`), which a new
build of the supervisor carries.
