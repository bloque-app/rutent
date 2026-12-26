//! The confirmation depth of an EVM reader: the floor each pinned chain is held to, and the one reading of a depth.
//!
//! This file has no dependency, and one copy: the reader host (its configuration check and the EVM reader's own
//! argument) and `rutent-standalone` (which checks a network list at `make`, and links no crate of rutent's) each
//! include it, so a list, the host and the reader can't disagree about a floor or about what a depth is.

/// The chains the deployment pins a floor for: a chain id, and the fewest blocks an EVM reader on it may be given. Base
/// (8453) makes a block about every 0.2 s and Polygon (137) about every 2 s, so each floor is about 40 s. A production
/// EVM chain with no entry here is refused until one is chosen; the test deployment's chain is none of these.
pub const CONFIRMATION_FLOORS: [(&str, u32); 2] = [("8453", 200), ("137", 20)];

/// The floor for `chain_id`, if one is pinned.
pub fn floor_of(chain_id: &str) -> Option<u32> {
    CONFIRMATION_FLOORS
        .iter()
        .find(|(c, _)| *c == chain_id)
        .map(|&(_, floor)| floor)
}

/// A depth as written: ASCII digits only, no sign, no leading zero, no space, a whole number of blocks that fits a `u32`
/// and is at least one. Any other spelling is none, so every reader of a depth refuses what another would.
pub fn parse_depth(text: &str) -> Option<u32> {
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// The depth an EVM reader's arguments give: the number after the first `--confirmations` (the `=N` spelling is none,
/// and the reader refuses it). `None` if there is none or it isn't a depth ([`parse_depth`]).
pub fn depth_in(args: &[String]) -> Option<u32> {
    let at = args.iter().position(|a| a == "--confirmations")?;
    parse_depth(args.get(at + 1)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    // verifies: REQ-ORD-39, DEC-13
    #[test]
    fn one_reading_of_a_depth_for_the_list_the_host_and_the_reader() {
        for (text, depth) in [
            ("1", Some(1)),
            ("200", Some(200)),
            ("4294967295", Some(u32::MAX)),
        ] {
            assert_eq!(parse_depth(text), depth, "{text}");
        }
        for text in [
            "",
            "0",
            "+200",
            "0200",
            " 200",
            "200 ",
            "-1",
            "2e2",
            "200.0",
            "4294967296",
            "٢٠٠",
            "２００",
        ] {
            assert_eq!(parse_depth(text), None, "{text:?}");
        }
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(depth_in(&args(&["--confirmations", "200"])), Some(200));
        assert_eq!(depth_in(&args(&["--confirmations=200"])), None);
        assert_eq!(depth_in(&args(&["--confirmations", "+200"])), None);
        assert_eq!(depth_in(&args(&["--confirmations"])), None);
        // The first one is the reader's.
        assert_eq!(
            depth_in(&args(&["--confirmations", "7", "--confirmations", "200"])),
            Some(7)
        );
        assert_eq!(floor_of("8453"), Some(200));
        assert_eq!(floor_of("137"), Some(20));
        assert_eq!(floor_of("10"), None);
    }
}
