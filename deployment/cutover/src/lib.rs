//! The protocol cutover runner (`T-030-08`; `REQ-PRT-2`, `REQ-PRT-4`): what it reads and what it reports, apart from
//! the command line that calls Core's transport (`src/main.rs`).
//!
//! - **A change says whether it may be ignored.** [`check_entry`] reads a protocol version's entry in its changelog
//!   and refuses it unless each of its changes says `Ignorable: yes` or `Ignorable: no`, and none that adds a
//!   protection says yes: the contract guard's own rule ([`rutent_contract_guard::check_ignorable`]), on the guard's
//!   own split of an entry into its changes ([`rutent_contract_guard::bullets`]), never a copy (the milestone
//!   reviewer's ruling of 2026-12-04).
//! - **Every provider not yet at the new version.** [`Report::of`] reads the core host's answer to the operator's
//!   `read_advertised_versions` and names each provider whose accepted advertisement is under another version than
//!   the new one, with the older versions in force and their cutovers. The runner's `report` is a one-shot run on the
//!   deployment's daily timer, from the day the cutover is set until its date and once after it; the core host
//!   signals a day missed.

use serde_json::Value;

/// Reads `changelog`'s entry for `version`, the text under its `## VERSION` heading, and holds each change it lists to
/// the guard's rule. `Ok` is how many changes it lists.
///
/// # Errors
///
/// Each reason it is refused: no entry for the version, an entry that lists no change, or each change that doesn't
/// say whether a party may ignore it, or says yes while it adds a protection.
pub fn check_entry(changelog: &str, version: &str) -> Result<usize, Vec<String>> {
    let heading = format!("## {version}");
    let mut lines = changelog.lines();
    if !lines.any(|line| line.trim_end() == heading) {
        return Err(vec![format!("the changelog has no entry for {version}")]);
    }
    let body: Vec<String> = lines
        .take_while(|line| !line.starts_with("## "))
        .map(str::to_owned)
        .collect();
    let changes = rutent_contract_guard::bullets(&body);
    if changes.is_empty() {
        return Err(vec![format!("{version}'s entry lists no change")]);
    }
    let refused: Vec<String> = changes
        .iter()
        .filter_map(|change| rutent_contract_guard::check_ignorable(change).err())
        .collect();
    if refused.is_empty() {
        Ok(changes.len())
    } else {
        Err(refused)
    }
}

/// A provider whose accepted advertisement is under another protocol version than the new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holdout {
    /// The provider.
    pub provider: String,
    /// The protocol version its accepted advertisement is under.
    pub protocol_version: String,
    /// When its advertisement was made, as it says.
    pub made_at: String,
}

/// What the runner reports: every provider not yet at the new version, of how many, and the older versions in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The new protocol version.
    pub new: String,
    /// The providers whose accepted advertisement the core host answered.
    pub providers: usize,
    /// Each one not yet at the new version.
    pub holdouts: Vec<Holdout>,
    /// The older versions in force, each with its cutover date.
    pub older: Vec<(String, String)>,
}

impl Report {
    /// The report of `done`, the `done` value of the core host's answer to `read_advertised_versions`, against the new
    /// version `new`.
    ///
    /// # Errors
    ///
    /// Where the answer isn't one: no list of providers, or of older versions, or a provider without its fields.
    pub fn of(done: &Value, new: &str) -> Result<Report, String> {
        let field = |entry: &Value, name: &str| {
            entry[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("the answer's entry has no {name}: {entry}"))
        };
        let providers = done["providers"]
            .as_array()
            .ok_or_else(|| format!("the answer lists no providers: {done}"))?;
        let mut holdouts = Vec::new();
        for entry in providers {
            let protocol_version = field(entry, "protocol_version")?;
            if protocol_version != new {
                holdouts.push(Holdout {
                    provider: field(entry, "provider")?,
                    protocol_version,
                    made_at: field(entry, "made_at")?,
                });
            }
        }
        let older = done["older_versions"]
            .as_array()
            .ok_or_else(|| format!("the answer lists no older versions: {done}"))?
            .iter()
            .map(|entry| Ok((field(entry, "version")?, field(entry, "cutover")?)))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Report {
            new: new.to_owned(),
            providers: providers.len(),
            holdouts,
            older,
        })
    }

    /// The report as the runner writes it: a line of counts, a line for each older version in force, then a line for
    /// each provider not yet at the new version.
    pub fn render(&self) -> String {
        let mut out = format!(
            "cutover report: {} of {} providers not at {}\n",
            self.holdouts.len(),
            self.providers,
            self.new
        );
        for (version, cutover) in &self.older {
            out.push_str(&format!("in force: {version} until {cutover}\n"));
        }
        for holdout in &self.holdouts {
            out.push_str(&format!(
                "holdout: {} advertises {} (made {}), not {}\n",
                holdout.provider, holdout.protocol_version, holdout.made_at, self.new
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHANGELOG: &str = "# provider-role changelog\n\n## 5.0.0\n- Breaking: a field. Ignorable: no. (T-1)\n  - a \
                             detail.\n- An optional note. Ignorable: yes. (T-2)\n\n## 4.0.0\n- A change saying \
                             nothing. (T-3)\n";

    /// The runner refuses a change whose entry doesn't say whether a party may ignore it (`REQ-PRT-2`, the row's
    /// test): 4.0.0's change says neither, so its entry is refused; 5.0.0's two changes each say, so it passes; and
    /// one that adds a protection but says a party may ignore it is refused, by the guard's own rule. An entry the
    /// changelog doesn't hold, or one listing no change, is refused too.
    // verifies: REQ-PRT-2
    #[test]
    fn cutover_runner_refuses_a_change_whose_entry_does_not_say_whether_it_may_be_ignored() {
        assert_eq!(check_entry(CHANGELOG, "5.0.0"), Ok(2));
        let refused = check_entry(CHANGELOG, "4.0.0").unwrap_err();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("Ignorable"), "{refused:?}");
        let protection = "## 6.0.0\n- Adds a protection: a check. Ignorable: yes. (T-4)\n";
        let refused = check_entry(protection, "6.0.0").unwrap_err();
        assert!(refused[0].contains("adds a protection"), "{refused:?}");
        assert!(check_entry(CHANGELOG, "9.9.9").is_err(), "no entry");
        assert!(
            check_entry("## 7.0.0\n\n## 6.0.0\n", "7.0.0").is_err(),
            "no change"
        );
    }

    /// The runner reports every provider not yet at the new version (`REQ-PRT-4`, the row's test): of three providers
    /// the core host answered, the two whose accepted advertisement is under another version are named, each with
    /// its version and when it was made, and the older version in force with its cutover.
    // verifies: REQ-PRT-4
    #[test]
    fn cutover_runner_reports_every_provider_not_yet_at_the_new_version() {
        let done = json!({
            "read": {},
            "older_versions": [{ "version": "4.0.0", "cutover": "2027-01-01T00:00:00Z" }],
            "providers": [
                { "provider": "acme-co", "protocol_version": "4.0.0", "made_at": "2026-11-01T00:00:00Z" },
                { "provider": "beta-co", "protocol_version": "5.0.0", "made_at": "2026-12-01T00:00:00Z" },
                { "provider": "gamma-co", "protocol_version": "3.0.0", "made_at": "2026-10-01T00:00:00Z" },
            ],
        });
        let report = Report::of(&done, "5.0.0").unwrap();
        assert_eq!(report.providers, 3);
        let named: Vec<&str> = report
            .holdouts
            .iter()
            .map(|h| h.provider.as_str())
            .collect();
        assert_eq!(named, ["acme-co", "gamma-co"]);
        assert_eq!(
            report.older,
            [("4.0.0".to_owned(), "2027-01-01T00:00:00Z".to_owned())]
        );
        let written = report.render();
        assert!(written.starts_with("cutover report: 2 of 3 providers not at 5.0.0\n"));
        assert!(written.contains("holdout: acme-co advertises 4.0.0"));
        assert!(!written.contains("beta-co"));
        assert!(Report::of(&json!({}), "5.0.0").is_err(), "not an answer");
    }
}
