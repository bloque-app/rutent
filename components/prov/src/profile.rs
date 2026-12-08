//! The profile a host runs under, and the powers only a test profile is given (`T-030-02`, the engineer's ruling of
//! 2026-12-07): ONE setting, and ONE start-time refusal list, defined here and checked by every host that has such a
//! power (the reader host's `sim_dial`, the provider host's egress name override, an extra CA).
//!
//! A host's configuration carries `profile`, absent meaning [`Profile::Production`]. A host builds its list of
//! [`Power`]s from the rest of its configuration and calls [`Profile::admit`] before it opens anything: production
//! refuses every power that maps anything, naming each, and a test profile admits them. A host that runs under a test
//! profile with powers prints [`Profile::sim_line`] at start, which names every address or name mapped, exactly (no
//! wildcard is a power: an address or name is a string a host compares for equality).

use serde::{Deserialize, Serialize};

/// What a host is: production, or a test run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// A production deployment: no power below is given, and a configuration that asks for one is refused at start.
    #[default]
    Production,
    /// A test run (a CI deployment, a developer's): the powers are admitted, and the host says so at start.
    Test,
}

/// A power only a test profile is given: what it is, and every exact address or name it maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Power {
    /// The power's name, as the host's configuration spells it (`sim_dial`, `egress_names`, `extra_ca`).
    pub name: &'static str,
    /// Each exact address or name it maps. A power that maps nothing is no power.
    pub mapped: Vec<String>,
}

/// Why a production host refused to start: each power its configuration asked for, with what it maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRefused(pub Vec<(&'static str, Vec<String>)>);

impl core::fmt::Display for ProfileRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("the production profile refuses")?;
        for (name, mapped) in &self.0 {
            write!(f, " {name} ({})", mapped.join(", "))?;
        }
        Ok(())
    }
}

impl core::error::Error for ProfileRefused {}

impl Profile {
    /// Whether this profile admits `powers`: a test profile does, and production refuses each that maps anything.
    ///
    /// # Errors
    ///
    /// [`ProfileRefused`], naming every power asked and what it maps.
    pub fn admit(&self, powers: &[Power]) -> Result<(), ProfileRefused> {
        if *self == Profile::Test {
            return Ok(());
        }
        let asked: Vec<_> = powers
            .iter()
            .filter(|p| !p.mapped.is_empty())
            .map(|p| (p.name, p.mapped.clone()))
            .collect();
        if asked.is_empty() {
            Ok(())
        } else {
            Err(ProfileRefused(asked))
        }
    }

    /// The line a host prints at start where a test profile gave it powers, naming every address or name mapped; none
    /// where there are none, and none under production (which refused them).
    pub fn sim_line(&self, host: &str, powers: &[Power]) -> Option<String> {
        if *self != Profile::Test {
            return None;
        }
        let mapped: Vec<String> = powers
            .iter()
            .flat_map(|p| p.mapped.iter().map(|m| format!("{} {m}", p.name)))
            .collect();
        (!mapped.is_empty())
            .then(|| format!("{host}: SIM profile test, maps {}", mapped.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dial() -> Power {
        Power {
            name: "sim_dial",
            mapped: vec!["203.0.113.7:30333".into()],
        }
    }

    // verifies: DEC-28, NFR-6
    #[test]
    fn production_is_the_default_and_refuses_every_power_that_maps_something() {
        assert_eq!(Profile::default(), Profile::Production);
        let none = Power {
            name: "egress_names",
            mapped: Vec::new(),
        };
        assert_eq!(
            Profile::Production.admit(std::slice::from_ref(&none)),
            Ok(())
        );
        let refused = Profile::Production.admit(&[dial(), none]).unwrap_err();
        assert_eq!(refused.0, [("sim_dial", vec!["203.0.113.7:30333".into()])]);
        assert!(refused.to_string().contains("203.0.113.7:30333"));
        assert_eq!(Profile::Production.sim_line("host", &[dial()]), None);
    }

    // verifies: DEC-28, NFR-6
    #[test]
    fn a_test_profile_admits_them_and_names_every_address_in_its_sim_line() {
        assert_eq!(Profile::Test.admit(&[dial()]), Ok(()));
        let line = Profile::Test
            .sim_line("rutent-reader-host", &[dial()])
            .unwrap();
        assert!(
            line.contains("SIM") && line.contains("sim_dial 203.0.113.7:30333"),
            "{line}"
        );
        assert_eq!(Profile::Test.sim_line("rutent-reader-host", &[]), None);
    }

    // verifies: DEC-28
    #[test]
    fn the_profile_reads_as_snake_case_and_an_absent_one_is_production() {
        assert_eq!(
            serde_json::from_str::<Profile>("\"test\"").unwrap(),
            Profile::Test
        );
        assert!(serde_json::from_str::<Profile>("\"Test\"").is_err());
    }
}
