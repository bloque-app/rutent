//! The core host's metrics and the alerts on them (`T-033-02`, part 1).
//!
//! The host keeps every signal the SLOs need, each raised once and held until it clears: the timer's late and failing
//! ticks, a late backup, the copies' lag, the cutover reports missed. This module reads them into one [`Snapshot`] of
//! plain numbers, writes that as text in the exposition format monitoring tools read ([`Snapshot::render`]), and says
//! which alerts are firing ([`Snapshot::firing`]).
//!
//! The text leaves the host as a file, written whole and then renamed into place once per tick ([`write()`]), to a
//! directory the settings name. The host opens no port and takes no new call for it: a read on the transport would be
//! recorded in the audit log on every scrape. A reader never sees half a file.
//!
//! A figure that isn't known yet (no tick has run, no backup has completed) is left out, never written as zero: a
//! zero would read as "healthy".

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::time::Duration;

use rutent_core_orch::closing::readers::ReaderSignal;

use crate::stores::Behind;

/// The file the metrics are written to, in the settings' directory.
pub const FILE: &str = "rutent-core-host.prom";

/// How many unreadable answers in a row from a started reader fire `ReaderUnreadable`. One is a question the reader
/// could not answer; three in a row is the reader, or its pool, being down. A launch figure, to be set from what the
/// test deployment shows. (No branch on a reason label: the contract says none decides on one.)
pub const READER_UNREADABLE_STREAK: u32 = 3;

/// The most records the providers' state journal may hold before `StateJournalLong` fires. Every write re-reads each
/// replica's whole file, so a write's cost grows with the record count, and compaction is not built. A launch figure,
/// not a measured one: it keeps the file a replica re-reads on each write to tens of megabytes at the records' usual
/// size, and the figure is to be set from the write latency measured on the test deployment (`T-030-12`).
pub const STATE_JOURNAL_RECORDS_BOUND: usize = 20_000;

/// What the host reads of its signals at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The length of the last tick, once one has run.
    pub tick_length: Option<Duration>,
    /// The bound a tick is late past.
    pub tick_bound: Duration,
    /// The last tick ran past its bound: its length. Cleared by a tick that runs within it.
    pub tick_late: Option<Duration>,
    /// Ticks failed in a row, past their bound. Cleared by a tick that succeeds.
    pub ticks_failing: Option<u32>,
    /// How long since the last backup completed, once one has.
    pub backup_age: Option<Duration>,
    /// No backup has completed within its window.
    pub backup_late: bool,
    /// How far each store's copy is behind its store.
    pub behind: Behind,
    /// Checkpoints the store holds that the last tick didn't publish (`OBL-8`).
    pub checkpoints_unpublished: usize,
    /// How long the oldest unpublished checkpoint has waited, 0 when none does; known once a tick has tried to publish.
    pub checkpoint_lag: Option<Duration>,
    /// The length of time past which an unpublished checkpoint is late: one period of the schedule.
    pub checkpoint_bound: Duration,
    /// Cutover reports the host waits for and hasn't had.
    pub cutover_reports_missed: usize,
    /// The providers' processes run in no cgroup of their own (`P-M1`): only a development or a test deployment's
    /// settings may say so.
    pub providers_unbounded: bool,
    /// The host runs under the test profile (`B-M-PROF-1`): its test-only powers are on. Only a development or a test
    /// deployment may; a monitor alarms on it for any deployment that is meant to be production.
    pub test_profile: bool,
    /// How many times the readers' re-check asked each network's reader again since the host started (`T-030-17`).
    pub reader_recheck_attempts: std::collections::BTreeMap<String, u64>,
    /// The evidence store's own findings, taken when it was bound to the log, which the outside checker can't read
    /// (`REQ-AUD-13`): statements of stated entries whose bytes are gone with no erasure.
    pub evidence_missing: usize,
    /// Erasures the log decided that the store refused.
    pub evidence_refused_erasures: usize,
    /// Erasures carried out that the log hadn't settled.
    pub evidence_unsettled_erasures: usize,
    /// What Core knows of each listed network's reader: whether it started, and how many of the last questions to it
    /// in a row were unreadable. A network started and not asked yet is left out.
    pub reader_signals: std::collections::BTreeMap<String, ReaderSignal>,
    /// Moves left unknown, since the host started, of which the provider said `failed` and also has a result that is
    /// `settled`, not accepted, or can't be verified or read back.
    pub contradictory_answers: usize,
    /// How many records the providers' state journal holds, where the settings name one.
    pub state_journal_records: Option<usize>,
    /// When the snapshot was taken, in seconds since the epoch. A monitor alerts on a file that stops advancing: a tick
    /// that hangs holds the thread that writes it.
    pub written_at: u64,
}

/// An alert on the metrics: its name, and what it says to the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alert {
    /// The name the monitoring tool shows.
    pub name: &'static str,
    /// What happened and what to look at, in one sentence.
    pub says: &'static str,
}

/// Every alert, in the order `operations/slos.md` lists them.
pub const ALERTS: [Alert; 11] = [
    Alert {
        name: "TickLate",
        says: "The last tick ran longer than its bound: check what the tick is waiting on.",
    },
    Alert {
        name: "TicksFailing",
        says: "Ticks failed several times in a row: read the host's standard error for the job that stops them.",
    },
    Alert {
        name: "BackupLate",
        says: "No backup of the state machine has completed within its window: the next restore may lose that much.",
    },
    Alert {
        name: "LogCopyBehind",
        says: "A copy of the log lags its store: a write to the copy failed and stays until the host restarts.",
    },
    Alert {
        name: "EvidenceCopyBehind",
        says: "A copy of the evidence store lags its store, as above.",
    },
    Alert {
        name: "CutoverReportMissed",
        says: "A protocol cutover's report didn't arrive when due: ask the cutover's runner why.",
    },
    Alert {
        name: "CheckpointPublicationLate",
        says: "A checkpoint has waited longer than one period of the schedule to be published: look at the publication point and the host's standard error (`OBL-8`).",
    },
    Alert {
        name: "EvidenceFindings",
        says: "The evidence store reports a statement missing, an erasure it refused, or one the log hadn't settled: read the host's standard error at start for which.",
    },
    Alert {
        name: "ReaderUnreadable",
        says: "A network's reader never started, or its last questions in a row came back unreadable: with each RPC pool's quorum equal to its size, one endpoint down stops that network, so check every endpoint of its pool first.",
    },
    Alert {
        name: "StateJournalLong",
        says: "The providers' state journal holds more records than its bound: every state write re-reads each replica's whole file, so writes slow as it grows (see the state-journal runbook).",
    },
    Alert {
        name: "ContradictoryAnswers",
        says: "A provider answered failed of one move and also has a result of it that is settled, not accepted, or can't be verified or read back: check the movement outside the provider before anything is confirmed (see the stuck-order runbook).",
    },
];

impl Snapshot {
    /// The alerts firing now.
    pub fn firing(&self) -> Vec<Alert> {
        let on = [
            self.tick_late.is_some(),
            self.ticks_failing.is_some(),
            self.backup_late,
            self.behind.log > 0 || self.behind.checkpoints > 0,
            self.behind.evidence > 0,
            self.cutover_reports_missed > 0,
            self.checkpoint_lag
                .is_some_and(|lag| lag > self.checkpoint_bound),
            self.evidence_missing
                + self.evidence_refused_erasures
                + self.evidence_unsettled_erasures
                > 0,
            self.reader_signals
                .values()
                .any(|r| !r.started || r.streak >= READER_UNREADABLE_STREAK),
            self.state_journal_records
                .is_some_and(|records| records > STATE_JOURNAL_RECORDS_BOUND),
            self.contradictory_answers > 0,
        ];
        ALERTS
            .iter()
            .zip(on)
            .filter_map(|(alert, on)| on.then_some(*alert))
            .collect()
    }

    /// The metrics as text: one `# HELP` and `# TYPE` line and one sample for each figure that is known, then one
    /// `rutent_alert_firing` sample for each alert, 1 where it fires and 0 where it doesn't.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut gauge = |name: &str, help: &str, value: Option<f64>| {
            if let Some(value) = value {
                let _ = writeln!(out, "# HELP {name} {help}");
                let _ = writeln!(out, "# TYPE {name} gauge");
                let _ = writeln!(out, "{name} {value}");
            }
        };
        let secs = |d: Duration| Some(d.as_secs_f64());
        gauge(
            "rutent_tick_length_seconds",
            "How long the last tick ran.",
            self.tick_length.and_then(secs),
        );
        gauge(
            "rutent_tick_bound_seconds",
            "The length past which a tick is late.",
            secs(self.tick_bound),
        );
        gauge(
            "rutent_ticks_failing",
            "Ticks failed in a row, once past their bound; absent when not.",
            self.ticks_failing.map(f64::from),
        );
        gauge(
            "rutent_backup_age_seconds",
            "How long since the last backup completed; absent until one has.",
            self.backup_age.and_then(secs),
        );
        gauge(
            "rutent_checkpoint_publication_lag_seconds",
            "How long the oldest unpublished checkpoint has waited, 0 when none does; absent until a tick has tried.",
            self.checkpoint_lag.and_then(secs),
        );
        gauge(
            "rutent_checkpoint_publication_bound_seconds",
            "The length of time past which an unpublished checkpoint is late: one period of the schedule.",
            secs(self.checkpoint_bound),
        );
        gauge(
            "rutent_metrics_written_unix_seconds",
            "When this file was written; a monitor alerts when it stops advancing.",
            Some(self.written_at as f64),
        );
        gauge(
            "rutent_providers_unbounded",
            "1 where the providers' processes run in no cgroup of their own, which only a development or test deployment may.",
            Some(f64::from(u8::from(self.providers_unbounded))),
        );
        gauge(
            "rutent_test_profile",
            "1 where the host runs under the test profile, whose test-only powers are on: alarm on it in any production deployment.",
            Some(f64::from(u8::from(self.test_profile))),
        );
        for (name, help, value) in [
            (
                "rutent_log_copy_behind_records",
                "Records of the log its copy isn't known to hold.",
                self.behind.log,
            ),
            (
                "rutent_evidence_copy_behind_records",
                "Statements and erasures its copy isn't known to hold.",
                self.behind.evidence,
            ),
            (
                "rutent_checkpoints_copy_behind_records",
                "Checkpoint records its copy isn't known to hold.",
                self.behind.checkpoints,
            ),
            (
                "rutent_checkpoints_unpublished",
                "Checkpoints the last tick didn't publish.",
                self.checkpoints_unpublished,
            ),
            (
                "rutent_evidence_missing_statements",
                "Statements of stated entries whose bytes are gone with no erasure.",
                self.evidence_missing,
            ),
            (
                "rutent_evidence_refused_erasures",
                "Erasures the log decided that the store refused.",
                self.evidence_refused_erasures,
            ),
            (
                "rutent_evidence_unsettled_erasures",
                "Erasures carried out that the log hadn't settled.",
                self.evidence_unsettled_erasures,
            ),
            (
                "rutent_cutover_reports_missed",
                "Cutover reports the host waits for and hasn't had.",
                self.cutover_reports_missed,
            ),
        ] {
            gauge(name, help, Some(value as f64));
        }
        if let Some(records) = self.state_journal_records {
            gauge(
                "rutent_state_journal_records",
                "Records the providers' state journal holds.",
                Some(records as f64),
            );
            gauge(
                "rutent_state_journal_records_bound",
                "The records the state journal may hold before StateJournalLong fires.",
                Some(STATE_JOURNAL_RECORDS_BOUND as f64),
            );
        }
        let _ = writeln!(
            out,
            "# HELP rutent_contradictory_answers_total Moves left unknown, since the host started, whose provider answered failed and also has a result that is settled, not accepted, or can't be verified or read back."
        );
        let _ = writeln!(out, "# TYPE rutent_contradictory_answers_total counter");
        let _ = writeln!(
            out,
            "rutent_contradictory_answers_total {}",
            self.contradictory_answers
        );
        if !self.reader_signals.is_empty() {
            let _ = writeln!(
                out,
                "# HELP rutent_reader_last_answer_readable 1 where the network's reader started and its last question was answered readable, 0 where it was unreadable or the reader never started."
            );
            let _ = writeln!(out, "# TYPE rutent_reader_last_answer_readable gauge");
            for (network, reader) in &self.reader_signals {
                let _ = writeln!(
                    out,
                    "rutent_reader_last_answer_readable{{network=\"{network}\"}} {}",
                    u8::from(reader.started && reader.streak == 0)
                );
            }
            let _ = writeln!(
                out,
                "# HELP rutent_reader_unreadable_streak How many of the last questions to the network's reader in a row were unreadable."
            );
            let _ = writeln!(out, "# TYPE rutent_reader_unreadable_streak gauge");
            for (network, reader) in &self.reader_signals {
                let _ = writeln!(
                    out,
                    "rutent_reader_unreadable_streak{{network=\"{network}\"}} {}",
                    reader.streak
                );
            }
            let _ = writeln!(
                out,
                "# HELP rutent_reader_last_unreadable_reason 1 under the reason of the network's last answer while it was unreadable."
            );
            let _ = writeln!(out, "# TYPE rutent_reader_last_unreadable_reason gauge");
            for (network, reader) in &self.reader_signals {
                if let Some(reason) = &reader.last_unreadable {
                    let _ = writeln!(
                        out,
                        "rutent_reader_last_unreadable_reason{{network=\"{network}\",reason=\"{reason}\"}} 1"
                    );
                }
            }
        }
        if !self.reader_recheck_attempts.is_empty() {
            let _ = writeln!(
                out,
                "# HELP rutent_reader_recheck_attempts_total Times a network's reader was asked the start-up check again since the host started."
            );
            let _ = writeln!(out, "# TYPE rutent_reader_recheck_attempts_total counter");
            for (network, attempts) in &self.reader_recheck_attempts {
                let _ = writeln!(
                    out,
                    "rutent_reader_recheck_attempts_total{{network=\"{network}\"}} {attempts}"
                );
            }
        }
        let _ = writeln!(
            out,
            "# HELP rutent_alert_firing 1 where the alert fires now."
        );
        let _ = writeln!(out, "# TYPE rutent_alert_firing gauge");
        let firing = self.firing();
        for alert in ALERTS {
            let on = u8::from(firing.contains(&alert));
            let _ = writeln!(out, "rutent_alert_firing{{alert=\"{}\"}} {on}", alert.name);
        }
        out
    }
}

/// Writes the metrics to [`FILE`] in `dir`: the whole text to a file of its own, then renamed over the old one, so a
/// reader sees the old text or the new and never a part of either.
pub fn write(dir: &Path, snapshot: &Snapshot) -> io::Result<()> {
    let temp = dir.join(format!("{FILE}.part"));
    std::fs::write(&temp, snapshot.render())?;
    std::fs::rename(&temp, dir.join(FILE))
}
