//! The labels an image that links `smoldot-light` carries (`T-031-02`, `REQ-MOD-5`): the source commit of this
//! repository it was built from, and the commit of the `bloque-app/smoldot` fork it links. The owner's ruling
//! `smoldot-licence` allows the Kreivo reader to link the fork, a copyleft crate with the Classpath exception, on the
//! condition that whoever receives the image can find both sources; a label naming the two commits is how.
//!
//! The fork's commit is read from the reader's own lock, and held to the manifest's pin and to the two crates of the
//! fork the lock holds (`smoldot` and `smoldot-light`), so an image can't be labelled with a commit it doesn't link.

/// The fork's repository, as the reader's lock names it.
pub const FORK: &str = "https://github.com/bloque-app/smoldot";

/// The label naming this repository's source commit (the Open Container Initiative's own).
pub const SOURCE_LABEL: &str = "org.opencontainers.image.revision";

/// The label naming the fork's commit.
pub const FORK_LABEL: &str = "org.rutent.smoldot-fork.revision";

/// Why the labels couldn't be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The source commit isn't a full 40-digit hexadecimal commit.
    SourceCommit(String),
    /// The lock holds no package of the fork's named so, or one not from the fork at a pinned commit.
    NotPinned(String),
    /// The lock's fork packages are at different commits.
    Split(String, String),
    /// The manifest pins another commit than the lock holds, or none.
    ManifestDiffers {
        /// The commit the manifest pins, if it pins one.
        manifest: Option<String>,
        /// The commit the lock holds.
        lock: String,
    },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::SourceCommit(c) => write!(f, "{c:?} is not a full source commit"),
            Refused::NotPinned(name) => write!(
                f,
                "the lock holds no `{name}` from {FORK} at a pinned commit"
            ),
            Refused::Split(a, b) => write!(f, "the fork's packages are at {a} and {b}"),
            Refused::ManifestDiffers { manifest, lock } => write!(
                f,
                "the manifest pins {manifest:?} for the fork, the lock holds {lock}"
            ),
        }
    }
}

fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The commit a lock holds package `name` of the fork at: its `source` must be the fork's, with the same commit named
/// as the `rev` and as the resolved one.
fn locked(lock: &str, name: &str) -> Result<String, Refused> {
    let not = || Refused::NotPinned(name.to_owned());
    let wanted = format!("name = \"{name}\"");
    let block = lock
        .split("[[package]]")
        .find(|block| block.lines().any(|l| l.trim() == wanted))
        .ok_or_else(not)?;
    let source = block
        .lines()
        .find_map(|l| l.trim().strip_prefix("source = \""))
        .and_then(|l| l.strip_suffix('"'))
        .ok_or_else(not)?;
    let rest = source
        .strip_prefix("git+")
        .and_then(|s| s.strip_prefix(FORK))
        .and_then(|s| s.strip_prefix("?rev="))
        .ok_or_else(not)?;
    let (rev, resolved) = rest.split_once('#').ok_or_else(not)?;
    if rev != resolved || !is_commit(resolved) {
        return Err(not());
    }
    Ok(resolved.to_owned())
}

/// The commit of the fork `lock` links, the commit `manifest` pins it at.
///
/// # Errors
///
/// [`Refused`]: the lock holds the fork's two packages at no pinned commit, or at two, or the manifest pins another.
pub fn fork_commit(lock: &str, manifest: &str) -> Result<String, Refused> {
    let light = locked(lock, "smoldot-light")?;
    let core = locked(lock, "smoldot")?;
    if light != core {
        return Err(Refused::Split(light, core));
    }
    let pinned = manifest
        .lines()
        .filter(|l| l.trim_start().starts_with("smoldot-light") && l.contains(FORK))
        .find_map(|l| {
            let after = l.split("rev = \"").nth(1)?;
            Some(after.split('"').next()?.to_owned())
        });
    if pinned.as_deref() != Some(light.as_str()) {
        return Err(Refused::ManifestDiffers {
            manifest: pinned,
            lock: light,
        });
    }
    Ok(light)
}

/// The labels of an image built from `source` (this repository's commit) that links the fork `lock` and `manifest` name.
///
/// # Errors
///
/// [`Refused`]: `source` is no full commit, or the fork's commit can't be read from the lock and held to the manifest.
pub fn labels(
    source: &str,
    lock: &str,
    manifest: &str,
) -> Result<Vec<(&'static str, String)>, Refused> {
    if !is_commit(source) {
        return Err(Refused::SourceCommit(source.to_owned()));
    }
    let fork = fork_commit(lock, manifest)?;
    Ok(vec![(SOURCE_LABEL, source.to_owned()), (FORK_LABEL, fork)])
}
