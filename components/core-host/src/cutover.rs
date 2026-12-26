//! The cutover runner's daily report, watched (`REQ-PRT-4`, `T-030-08`; the milestone reviewer's Q5 ruling of
//! 2026-12-04).
//!
//! The runner's `report` is a one-shot run on the deployment's daily timer (`T-030-12` writes it), from the day an older
//! protocol version's cutover is set until its date, and once after it. Each run reads the advertised versions through
//! the transport, a read policy records ([`rutent_contracts::core_internal::Reads::AdvertisedVersions`]), so the log
//! holds when each ran. A timer that stops or a run that fails stops the reports, and nothing else would say so: the
//! core host watches for it. For each older version in force whose date no report has passed yet, it measures from
//! the last report, or from when the cutover was set where none came later, and raises a signal once
//! [`MISSED_AFTER`] has gone by: a day and an hour's grace. It writes the signal to its standard error once, when
//! raised, and keeps it for `T-033-02` to export ([`ReportWatch::missed`]), until the next report clears it.

use std::collections::BTreeMap;

use rutent_contracts::core_internal::{
    Action, Entry, OperatorSetting, Outcome, Reads, Receipt, What,
};
use rutent_contracts::router_api::Timestamp;

/// How long the core host waits for the next report, in nanoseconds: a day and an hour's grace.
pub const MISSED_AFTER: i128 = 25 * 3_600 * 1_000_000_000;

/// A report the runner owes and hasn't made: an older version's cutover, and when the wait began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missed {
    /// The older protocol version.
    pub version: String,
    /// Its cutover date, as the operator set it.
    pub cutover: String,
    /// The last report, or when the cutover was set where none came later, in nanoseconds since the epoch.
    pub since: i128,
}

/// What the core host knows of the reports: the last one, and when each cutover was set.
#[derive(Debug, Default)]
pub struct ReportWatch {
    last: Option<i128>,
    set: BTreeMap<String, (String, i128)>,
    raised: BTreeMap<String, Missed>,
}

impl ReportWatch {
    /// The watch as the log holds it at the core host's start: the last permitted read of the advertised versions, and
    /// the time of the last setting of each cutover. A cutover the log doesn't show is taken as set at the first check.
    pub fn opened(history: &[(Receipt, Entry)]) -> Self {
        let mut watch = ReportWatch::default();
        let mut effects: BTreeMap<String, i128> = BTreeMap::new();
        for (_, entry) in history {
            let Entry::Verified(v) = entry else { continue };
            match &v.what {
                What::CheckRead { check }
                    if check.reads == (Reads::AdvertisedVersions {})
                        && v.outcome == (Outcome::Permitted {}) =>
                {
                    watch.last = Some(v.when.at.unix_nanos());
                }
                What::Effect {
                    action:
                        Action::ChangeCatalogue {
                            setting: Some(setting),
                            ..
                        },
                    ..
                } => {
                    if let OperatorSetting::Cutover { version, .. } = &**setting {
                        effects.insert(version.as_str().to_owned(), v.when.at.unix_nanos());
                    }
                }
                _ => {}
            }
        }
        watch.set = effects
            .into_iter()
            .map(|(version, at)| (version, (String::new(), at)))
            .collect();
        watch
    }

    /// A report the runner made at `at`: every signal raised clears.
    pub fn read(&mut self, at: i128) {
        self.last = Some(self.last.map_or(at, |last| last.max(at)));
        self.raised.clear();
    }

    /// The reports missed at `now`, for `older`, each older protocol version in force with its cutover date. A cutover
    /// the watch hasn't seen at this date was set now, and its wait begins now. Returns each one newly missed, to be
    /// written once; [`ReportWatch::missed`] holds them all until a report.
    pub fn check(&mut self, older: &[(String, String)], now: i128) -> Vec<Missed> {
        let mut new = Vec::new();
        for (version, cutover) in older {
            let set_at = match self.set.get(version) {
                Some((seen, at)) if seen == cutover || seen.is_empty() => *at,
                _ => now,
            };
            self.set.insert(version.clone(), (cutover.clone(), set_at));
            let Some(date) = nanos(cutover) else { continue };
            let since = self.last.map_or(set_at, |last| last.max(set_at));
            if since < date && now - since > MISSED_AFTER {
                if !self.raised.contains_key(version) {
                    let missed = Missed {
                        version: version.clone(),
                        cutover: cutover.clone(),
                        since,
                    };
                    self.raised.insert(version.clone(), missed.clone());
                    new.push(missed);
                }
            } else {
                self.raised.remove(version);
            }
        }
        self.raised
            .retain(|version, _| older.iter().any(|(v, _)| v == version));
        new
    }

    /// The signals raised now, for `T-033-02` to export.
    pub fn missed(&self) -> Vec<Missed> {
        self.raised.values().cloned().collect()
    }
}

/// An RFC 3339 UTC time in the contract's form, in nanoseconds since the epoch.
fn nanos(time: &str) -> Option<i128> {
    serde_json::from_value::<Timestamp>(serde_json::Value::String(time.to_owned()))
        .ok()
        .map(|t| t.unix_nanos())
}
