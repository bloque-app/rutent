//! The chain specs the reader trusts, and how old their checkpoints may be (`T-031-02` parts 1 and 4).
//!
//! The specs are vendored in `specs/` and compiled in. `specs/PINS` names each one's SHA-256, the time its
//! checkpoint (a `lightSyncState`) was made, and its genesis hash. The reader checks each spec against its pin before
//! it hands it to the light client, so a spec that was changed without a reviewed change to `PINS` is never used. A
//! checkpoint of [`KUSAMA_UNBONDING_SECONDS`] (seven days) or more is refused at start by [`check_age`], unless the
//! reader has a saved relay root of its own that passes the load rule (`state.rs`), and a release needs one under seven
//! days. A bump of the pin is a reviewed commit, never something the reader does by itself.

use sha2::{Digest, Sha256};

use crate::header;

/// Kusama's unbonding period, in seconds: seven days. A checkpoint at least this old is one a validator that has since
/// unbonded could have signed a false chain from (the long-range case), so no checkpoint of that age is trusted.
pub const KUSAMA_UNBONDING_SECONDS: i64 = 7 * 86_400;

/// The oldest a pinned checkpoint may be, in seconds (`T-031-02` part 4): strictly under [`KUSAMA_UNBONDING_SECONDS`],
/// so a checkpoint exactly that old is refused and one a second younger starts. It was thirty days, which let a start
/// past the unbonding period through.
pub const MAX_CHECKPOINT_AGE_SECONDS: i64 = KUSAMA_UNBONDING_SECONDS - 1;

/// How long after the compiled relay checkpoint's time a saved relay root is still started from (`state.rs`): 28
/// days. A seal shows that the host sealed a digest its reader sent, not that the reader was honest, so a compromised
/// reader could have a false root sealed. A saved root lives at most until the next release's checkpoint (the state
/// records the checkpoint it descends from, and a binary with another one does not use it), and at most these 28 days.
/// The first of the two holds only as far as its reader recorded the checkpoint it ran with: the record is the sealing
/// reader's own word.
pub const ANCHOR_BOUND_SECONDS: i64 = 28 * 86_400;

/// The oldest the compiled checkpoint may be for a saved root to be used: strictly under [`ANCHOR_BOUND_SECONDS`].
pub const MAX_ANCHOR_AGE_SECONDS: i64 = ANCHOR_BOUND_SECONDS - 1;

/// The relay chain's slot, in seconds: what turns a block's BABE slot into its time.
pub const RELAY_SLOT_SECONDS: i64 = 6;

/// The spec file of the relay chain, the one with a checkpoint.
pub const RELAY_FILE: &str = "kusama-light.json";

/// The pins file, as committed.
pub const PINS: &str = include_str!("../specs/PINS");
/// Kreivo's chain spec (the parachain; it has no checkpoint of its own).
pub const KREIVO_SPEC: &str = include_str!("../specs/kreivo-light.json");
/// Kusama's chain spec, the relay chain, with the checkpoint the light client starts from.
pub const KUSAMA_SPEC: &str = include_str!("../specs/kusama-light.json");

/// The metadata pin: `specs/METADATA`.
pub const METADATA: &str = include_str!("../specs/METADATA");

/// The runtime metadata the decoding relies on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataPin {
    /// The SHA-256 of the raw `state_getMetadata` bytes, lower-case hex.
    pub sha256: String,
    /// Their length in bytes.
    pub length: usize,
    /// The runtime's `spec_version` when the pin was taken.
    pub spec_version: u32,
    /// The runtime's `transaction_version` when the pin was taken.
    pub transaction_version: u32,
}

/// Reads the metadata pin: one line, `<sha256> <length> <spec_version> <transaction_version>`, blank lines and `#`
/// lines ignored.
pub fn parse_metadata(text: &str) -> Result<MetadataPin, PinError> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let line = lines
        .next()
        .ok_or_else(|| PinError::Malformed(String::new()))?;
    if lines.next().is_some() {
        return Err(PinError::Malformed("more than one metadata pin".to_owned()));
    }
    let bad = || PinError::Malformed(line.to_owned());
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [sha256, length, spec, transaction] = fields[..] else {
        return Err(bad());
    };
    let hex = sha256.len() == 64
        && sha256
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    if !hex {
        return Err(bad());
    }
    Ok(MetadataPin {
        sha256: sha256.to_owned(),
        length: length.parse().map_err(|_| bad())?,
        spec_version: spec.parse().map_err(|_| bad())?,
        transaction_version: transaction.parse().map_err(|_| bad())?,
    })
}

/// One line of the pins file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// The spec's file name in `specs/`.
    pub file: String,
    /// The spec's SHA-256, in lower-case hex.
    pub sha256: String,
    /// When its checkpoint was made, as seconds since the Unix epoch; `None` for a spec with no checkpoint.
    pub checkpoint_at: Option<i64>,
    /// The genesis hash its chain has, `0x` and 64 lower-case hex characters.
    pub genesis_hash: String,
}

/// Why the pins can't be trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinError {
    /// A line of the pins file isn't four fields, or a field isn't what it should be.
    Malformed(String),
    /// No line names this file.
    Missing(String),
    /// The spec's SHA-256 is not the one its pin names.
    HashMismatch {
        /// The file.
        file: String,
    },
    /// The clock is before the checkpoint was made: a clock that is wrong, so the age can't be told.
    ClockBeforeCheckpoint {
        /// The file.
        file: String,
    },
    /// The checkpoint is older than the bound allows.
    Stale {
        /// The file.
        file: String,
        /// How old it is, in whole days.
        days: i64,
    },
}

impl std::fmt::Display for PinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PinError::Malformed(line) => write!(f, "a malformed line in the pins file: {line}"),
            PinError::Missing(file) => write!(f, "no pin names {file}"),
            PinError::HashMismatch { file } => write!(f, "{file} is not the spec its pin names"),
            PinError::ClockBeforeCheckpoint { file } => {
                write!(f, "the clock is before the checkpoint of {file} was made")
            }
            PinError::Stale { file, days } => write!(
                f,
                "the checkpoint of {file} is {days} days old; it must be under {} days",
                KUSAMA_UNBONDING_SECONDS / 86_400
            ),
        }
    }
}

impl std::error::Error for PinError {}

/// Reads a pins file: blank lines and lines starting with `#` are ignored, every other line is
/// `<file> <sha256> <checkpoint time or -> <genesis hash>`.
pub fn parse(text: &str) -> Result<Vec<Pin>, PinError> {
    let mut pins = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || PinError::Malformed(line.to_owned());
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [file, sha256, at, genesis] = fields[..] else {
            return Err(bad());
        };
        let hex = |t: &str, n: usize| {
            t.len() == n && t.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !hex(sha256, 64) || !genesis.starts_with("0x") || !hex(&genesis[2..], 64) {
            return Err(bad());
        }
        let checkpoint_at = match at {
            "-" => None,
            t => Some(rfc3339_seconds(t).ok_or_else(bad)?),
        };
        pins.push(Pin {
            file: file.to_owned(),
            sha256: sha256.to_owned(),
            checkpoint_at,
            genesis_hash: genesis.to_owned(),
        });
    }
    Ok(pins)
}

/// Seconds since the Unix epoch of a UTC time written `YYYY-MM-DDTHH:MM:SSZ`.
pub fn rfc3339_seconds(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

/// The compiled relay checkpoint: what a saved relay root is held to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    /// The relay chain's genesis hash, `0x` and 64 lower-case hex characters.
    pub genesis_hash: String,
    /// The checkpoint's block number.
    pub number: u64,
    /// The checkpoint's block hash, `0x` and 64 lower-case hex characters.
    pub hash: String,
    /// The BABE slot of the checkpoint's block.
    pub slot: u64,
    /// The checkpoint's time in `specs/PINS`, in seconds since the Unix epoch.
    pub at: i64,
}

/// Reads the compiled relay checkpoint.
pub fn relay_anchor() -> Result<Anchor, PinError> {
    let pins = parse(PINS)?;
    let pin = pin_of(&pins, RELAY_FILE)?;
    let bad = || PinError::Malformed("the relay checkpoint".to_owned());
    let spec: serde_json::Value = serde_json::from_str(KUSAMA_SPEC).map_err(|_| bad())?;
    let bytes = spec["lightSyncState"]["finalizedBlockHeader"]
        .as_str()
        .and_then(|h| h.strip_prefix("0x"))
        .and_then(header::unhex)
        .ok_or_else(bad)?;
    let header = header::read(&bytes).ok_or_else(bad)?;
    let digest = blake2_rfc::blake2b::blake2b(32, &[], &bytes);
    let hash = digest.as_bytes().iter().map(|b| format!("{b:02x}"));
    Ok(Anchor {
        genesis_hash: pin.genesis_hash.clone(),
        number: header.number,
        hash: format!("0x{}", hash.collect::<String>()),
        slot: header.slot,
        at: pin.checkpoint_at.ok_or_else(bad)?,
    })
}

/// The pin for `file`.
pub fn pin_of<'a>(pins: &'a [Pin], file: &str) -> Result<&'a Pin, PinError> {
    pins.iter()
        .find(|p| p.file == file)
        .ok_or_else(|| PinError::Missing(file.to_owned()))
}

/// The lower-case hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Checks `spec` against its pin.
pub fn verify(pins: &[Pin], file: &str, spec: &str) -> Result<(), PinError> {
    let pin = pin_of(pins, file)?;
    if sha256_hex(spec.as_bytes()) == pin.sha256 {
        Ok(())
    } else {
        Err(PinError::HashMismatch {
            file: file.to_owned(),
        })
    }
}

/// Fails once a pinned checkpoint is older than [`MAX_CHECKPOINT_AGE_SECONDS`] at `now` (seconds since the Unix
/// epoch). A spec with no checkpoint has no age. The reader runs it at start, and CI for a release, against the
/// committed pins.
pub fn check_age(pins: &[Pin], now: i64) -> Result<(), PinError> {
    for pin in pins {
        if let Some(at) = pin.checkpoint_at {
            if now < at {
                return Err(PinError::ClockBeforeCheckpoint {
                    file: pin.file.clone(),
                });
            }
            if now - at > MAX_CHECKPOINT_AGE_SECONDS {
                return Err(PinError::Stale {
                    file: pin.file.clone(),
                    days: (now - at).div_euclid(86_400),
                });
            }
        }
    }
    Ok(())
}

/// Checks the compiled-in specs against the committed pins: what the reader does first.
pub fn verify_compiled_in() -> Result<(), PinError> {
    let pins = parse(PINS)?;
    verify(&pins, "kreivo-light.json", KREIVO_SPEC)?;
    verify(&pins, "kusama-light.json", KUSAMA_SPEC)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    // verifies: DEC-28
    #[test]
    fn a_clock_before_the_checkpoint_is_an_error_not_a_pass() {
        let pins = parse(PINS).expect("the committed pins parse");
        let made = pin_of(&pins, "kusama-light.json")
            .unwrap()
            .checkpoint_at
            .expect("a checkpoint");
        assert_eq!(
            check_age(&pins, made - 1),
            Err(PinError::ClockBeforeCheckpoint {
                file: "kusama-light.json".to_owned()
            })
        );
        assert!(check_age(&pins, 0).is_err());
    }

    // verifies: DEC-28
    #[test]
    fn chain_spec_check_fails_once_the_pinned_checkpoint_is_seven_days_old() {
        let pins = parse(PINS).expect("the committed pins parse");
        let made = pin_of(&pins, "kusama-light.json")
            .unwrap()
            .checkpoint_at
            .expect("a checkpoint");
        // Six days on, it still passes; eight days on, it fails, naming the file.
        assert_eq!(check_age(&pins, made + 6 * DAY), Ok(()));
        assert_eq!(
            check_age(&pins, made + 8 * DAY),
            Err(PinError::Stale {
                file: "kusama-light.json".to_owned(),
                days: 8
            })
        );
        // A spec with no checkpoint has no age.
        let only_parachain: Vec<Pin> = pins
            .iter()
            .filter(|p| p.checkpoint_at.is_none())
            .cloned()
            .collect();
        assert_eq!(check_age(&only_parachain, made + 1000 * DAY), Ok(()));
    }

    // verifies: DEC-28
    #[test]
    fn a_checkpoint_exactly_seven_days_old_is_refused_and_one_second_under_starts() {
        // Seven days is Kusama's unbonding: a checkpoint that old could be a long-range one, so the gate is strictly
        // under it, to the second.
        let pins = parse(PINS).expect("the committed pins parse");
        let made = pin_of(&pins, "kusama-light.json")
            .unwrap()
            .checkpoint_at
            .expect("a checkpoint");
        let seven_days = 7 * DAY;
        assert_eq!(check_age(&pins, made + seven_days - 1), Ok(()));
        assert!(
            matches!(
                check_age(&pins, made + seven_days),
                Err(PinError::Stale { .. })
            ),
            "a checkpoint exactly seven days old must be refused"
        );
    }

    // verifies: DEC-28
    #[test]
    fn the_pinned_relay_checkpoint_is_the_block_the_two_sources_agreed_on() {
        // The checkpoint's finalised header hashes to the block the two sources agreed on, and the pin dates it.
        let pins = parse(PINS).expect("the committed pins parse");
        let pin = pin_of(&pins, "kusama-light.json").unwrap();
        assert_eq!(pin.checkpoint_at, rfc3339_seconds("2026-12-31T01:00:26Z"));
        let spec: serde_json::Value = serde_json::from_str(KUSAMA_SPEC).unwrap();
        let header = spec["lightSyncState"]["finalizedBlockHeader"]
            .as_str()
            .and_then(|h| h.strip_prefix("0x"))
            .expect("a finalised header, 0x-prefixed");
        let bytes: Vec<u8> = (0..header.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&header[i..i + 2], 16).unwrap())
            .collect();
        let hash = blake2_rfc::blake2b::blake2b(32, &[], &bytes);
        let hash: String = hash.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hash,
            "f4520d8e96ee423eb349ffcd695028d8645a5bad5e74f544fe36e93fbe9f39aa"
        );
    }

    /// The release gate: the committed checkpoint is within the bound on the clock today. It runs only where CI asks
    /// for it (a release into `main`), so an aged checkpoint turns no other run red; the fix is a reviewed bump of
    /// `specs/`.
    // verifies: DEC-28
    #[test]
    #[ignore = "the release gate: CI runs it for a release"]
    fn the_pinned_checkpoint_is_within_its_bound_today() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        check_age(&parse(PINS).unwrap(), now)
            .expect("refresh the pinned checkpoint in a reviewed commit");
    }

    // verifies: DEC-28
    #[test]
    fn the_compiled_in_specs_are_the_pinned_ones() {
        verify_compiled_in().expect("specs match their pins");
        let pins = parse(PINS).unwrap();
        assert_eq!(
            verify(&pins, "kreivo-light.json", "{}"),
            Err(PinError::HashMismatch {
                file: "kreivo-light.json".to_owned()
            })
        );
        assert_eq!(
            verify(&pins, "other.json", ""),
            Err(PinError::Missing("other.json".to_owned()))
        );
    }

    // verifies: DEC-28
    #[test]
    fn times_and_malformed_lines_are_read_strictly() {
        assert_eq!(rfc3339_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_seconds("2026-12-03T19:45:05Z"), Some(1_796_327_105));
        assert_eq!(rfc3339_seconds("2026-12-03 19:45:05"), None);
        assert!(matches!(parse("a b c"), Err(PinError::Malformed(_))));
    }
}
