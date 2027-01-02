# Service levels and their alerts

Owned by F-033 (`T-033-02`). This file says what the core host reports about itself, which alert each report feeds,
and what the operator does. **The targets below are drafts:** each says which signal backs it, and the ones that need the load figures of
`T-033-02`'s part 4 (`G-42`) are marked owed. No throughput target is claimed (`NFR-1` is unset, `ASM-1`).

## How the host reports

Once per tick, the host writes `rutent-core-host.prom` (text, the format monitoring tools read) to the directory named
by the `metrics.dir` setting. It writes the whole file to `rutent-core-host.prom.part` and renames it into place, so a
reader sees the old file or the new one, never half of one. The host opens no port and takes no call for this: a read
on the transport would be recorded in the audit log on every scrape.

Left out of the settings, `metrics` writes nothing. A deployment that is watched should name it.

A figure that is not known yet is left out of the file, never written as zero. A tick that has not run has no
`rutent_tick_length_seconds`.

**A file that stops advancing is itself an alert (`MetricsStale`), raised by the operator's monitoring, not by the
host.** A tick that hangs holds the thread that writes the file, so the host cannot report its own hang once the file
is old. Alert when `time() - rutent_metrics_written_unix_seconds` passes three tick periods.

## Alerts the host's file feeds

Each is `rutent_alert_firing{alert="<name>"}`, 1 while it fires and 0 when it does not.

| Alert | Fires when | What to do |
|---|---|---|
| `TickLate` | The last tick ran past its bound (10 periods in the example settings; the setting is required). Clears when a tick runs within it. | Find what the tick waits on. The host's standard error names the late tick. |
| `TicksFailing` | Ticks failed in a row more times than `tick.failures_in_a_row` allows (3 in the example settings, so the 4th failure in a row raises it). Clears when one succeeds. | Read the standard error for the job that stops them. |
| `BackupLate` | No backup of the state machine has completed within its window (15 minutes). | A restore now would lose that much. Find why the backup does not finish. |
| `LogCopyBehind` | The log's copy, or the checkpoints' copy, lags its store. | A write to the copy failed and stays until the host restarts. Restart it when the copy's volume is healthy. |
| `EvidenceCopyBehind` | The evidence store's copy lags its store. | As above. |
| `CutoverReportMissed` | A protocol cutover's report did not arrive when due. | Ask the cutover's runner why. |
| `CheckpointPublicationLate` | A checkpoint the store holds has waited longer than one period of the checkpoint schedule to be published (`OBL-8`). Clears when a tick publishes every one. | Look at the publication point (a file in a tick's place, a volume that is full or unwritable) and the host's standard error; the host hands the checkpoint out again every tick until it is published. |
| `EvidenceFindings` | The evidence store reports a statement missing, an erasure it refused, or one the log had not settled (`REQ-AUD-13`). The outside checker cannot read these. | Read the host's standard error at start: it names each receipt and, for an erasure, why. The findings are taken when the host starts, so the alert clears only on a restart after the cause is fixed. |
| `ReaderUnreadable` | A listed network's reader never started (it failed Core's start-up check, so every route over it is held off), or its last three questions in a row came back unreadable (the reader down or hung, or an RPC pool short of its quorum; three is a launch figure). Each RPC pool's quorum equals its size, so **one endpoint down makes that network unreadable**. Clears when the reader starts, or a question is answered readable. It is Core's view of the answers it received, not the reader host's own count of its pool; no reason label is read. A delisted network leaves the metrics. | Check each endpoint of that network's pool first (the host's own egress log and the endpoint's status), then the reader host and its link. If the reason the reader gives is `log_not_on_chain` or `log_conflict`, nobody restarts the reader or deletes its log: it is escalated for a person's decision. If the reason is `history_unavailable`, `report_not_in_window`, `outside_window` or `block_not_final`, the order is handled by `stuck-order.md`; check the endpoints as above all the same, since a reader on an old finalised head gives these too. For `history_gap_long`, check the history sources named in the reader's settings; see the reader RUNBOOK's Limits. |
| `StateJournalLong` | The providers' state journal holds more records than its bound (20,000, a launch figure to be set from the write latency measured on the test deployment). Every state write re-reads each replica's whole file, so writes slow as the journal grows; compaction is not built. Only where the settings name a journal. | Follow the state-journal runbook ("When `StateJournalLong` fires"): this is a planned action, not an emergency, since writes still succeed, only more slowly. |
| `ContradictoryAnswers` | A provider answered `failed` of a move left unknown and also has a result of it that is `settled`, not accepted, or can't be verified or read back. `rutent_contradictory_answers_total` counts those moves since the host started, so the alert clears only on a restart after each is closed. | Check the movement outside the provider, then follow the stuck-order runbook ("A stuck segment's reported outcome"). No `failed` is reported or confirmed for such a move, and nothing settles it without a second actor. |

The lag of `CheckpointPublicationLate` counts from when this process first saw a checkpoint left unpublished, not from the checkpoint's own age, so a restart resets it; and "oldest" means the oldest of the backlog as the host last held it, so a backlog that empties and fills again starts counting afresh.

The figures behind them: `rutent_tick_length_seconds`, `rutent_tick_bound_seconds`,
`rutent_ticks_failing`, `rutent_backup_age_seconds`, `rutent_log_copy_behind_records`,
`rutent_evidence_copy_behind_records`, `rutent_checkpoints_copy_behind_records`, `rutent_cutover_reports_missed`,
`rutent_evidence_missing_statements`, `rutent_evidence_refused_erasures`, `rutent_evidence_unsettled_erasures`,
`rutent_checkpoints_unpublished`, `rutent_checkpoint_publication_lag_seconds`, `rutent_checkpoint_publication_bound_seconds`,
`rutent_reader_last_answer_readable{network}` and `rutent_reader_unreadable_streak{network}` (gauges; a started network not asked yet has none),
`rutent_reader_last_unreadable_reason{network,reason}` (1 under the reason of the last answer while it is unreadable),
`rutent_state_journal_records` and `rutent_state_journal_records_bound` (only where the settings name a journal),
and `rutent_reader_recheck_attempts_total{network}`, a counter of the times the core host asked a network's reader the
start-up check again (`T-030-17`); it fires no alert.

`TickLate` and `TicksFailing` clear on the next healthy tick, and the file is overwritten each tick, so a monitor that
scrapes less often than the tick period (1 second by default) can miss one. Scrape at least once a period, or read the
host's standard error, which names each signal when it is raised.

**What is drilled for the copies' lag.** The evidence store's copy is drilled through the host's own file
(`an_evidence_copy_that_cannot_be_written_is_in_the_hosts_own_file_until_it_catches_up`): the copy's directory can't be
written, the store goes on, `EvidenceCopyBehind` is in the file on every tick the copy stays broken, and it clears when the
copy takes a change again.

**The log's and the checkpoints' copies are drilled through the host's file too**, with a test seam: `FileStore::open_writing`
takes the line writer as `open_syncing` takes the syncer, and `CoreHost::start_with` hands the host's two copies a writer
that fails (`CopyWriters`). Only a test calls it: the binary starts the host with `CoreHost::start`, the production writer is
the only one it builds, and no setting, verb or environment variable reaches the seam. The drills are
`a_log_copy_whose_write_fails_is_in_the_hosts_own_file_until_a_restart_reads_it_back` and its checkpoints twin: the alert is
in the file on every tick, it stays even once the volume is healthy again (the copy's file is refused until a process reads it
back), and a restart catches the copy up and clears it. A deployment's own drill stays outside-in: make the copy directory
unwritable, or stop the follower.

## Targets (draft)

Each target is the line past which the alert in the table above fires; none is a promise about load. "Backed" means
the host writes the signal today.

| Objective | Target | Backed by | Where the number comes from |
|---|---|---|---|
| A tick finishes | Within `tick.late_after_periods` tick periods (10, so 10 s, in the example settings) | `TickLate`, `rutent_tick_length_seconds` | The `tick.late_after_periods` setting |
| Ticks do not fail in a row | No more than `tick.failures_in_a_row` in a row (3 in the example settings; the alert fires on the 4th) | `TicksFailing` | The `tick.failures_in_a_row` setting |
| A backup of the state machine completes | At least once every 15 minutes | `BackupLate`, `rutent_backup_age_seconds` | The backup window; it is what a restore may lose |
| The log's, the evidence's and the checkpoints' copies hold what their stores hold | 0 records behind, always | `LogCopyBehind`, `EvidenceCopyBehind` | A copy that lags stays behind until a restart, so any lag is a finding |
| A checkpoint is published | Within one period of the checkpoint schedule (`checkpoints.every_seconds`, 3600 s in the test settings) of being due | `CheckpointPublicationLate`, `rutent_checkpoint_publication_lag_seconds` | `OBL-8`: every checkpoint on its schedule |
| A cutover's report arrives | When due | `CutoverReportMissed` | The cutover's own schedule |
| The evidence store has no finding | 0 statements missing, erasures refused or unsettled | `EvidenceFindings` | `REQ-AUD-13` |
| The host's file advances | Within 3 tick periods | `MetricsStale` (the operator's monitoring) | See above |
| The providers' state journal stays within its record bound | At most 20,000 records (launch figure) | `StateJournalLong`, `rutent_state_journal_records`, `rutent_state_journal_records_bound` | `T-031-11`; write latency grows with the count |
| No move is answered both ways by its provider | 0 | `ContradictoryAnswers`, `rutent_contradictory_answers_total` | `INV-4` |
| Each replica is healthy; the cold store stays within its volume | Owed | Not yet reported | Needs the VOS and deployment pieces (`T-030-06`) |
| Each reader has started and answers the questions put to it | Started, and fewer than three unreadable answers in a row | `ReaderUnreadable`, `rutent_reader_last_answer_readable{network}`, `rutent_reader_unreadable_streak{network}` | `LAUNCH-ALARMS` (b); the reader host's own per-pool quorum gauge is post-launch |
| Each reader starts | Owed | Not yet reported | Needs the reader host's own signals |
| Orders move through their states within a time; no stuck order past a value and age; value in flight within each ceiling | Owed | Not yet reported | Needs the order path (`T-030-16`, `T-030-02`) and `OBL-5` |
| Throughput and latency under load | Owed, none claimed | Not yet measured | `G-42`: needs three replicas on separate hosts; `NFR-1` is unset |

## Still to come (the row stays partial)

- Each replica's health and the journal's size; the cold store's share of its volume (`T-030-06`).
- Each reader's start-up and answers.
- Orders by state and age; stuck orders by value and age (`REQ-OPS-2`); value in flight against each ceiling
  (`OBL-5`). These wait on the order path (`T-030-16`, `T-030-02`).
- The load figures, and with them the targets marked owed above.
