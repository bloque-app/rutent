//! Licence record check (REQ-MOD-5, T-001-04).
//!
//! The check reads every `Cargo.lock` in the repository (the root one, and each one anywhere below it, as listed by
//! `git ls-files --cached --others --exclude-standard`: the set git would ship, so an ignored build artefact is not read), the record `licences/RECORD` and the root manifest's
//! workspace members as text. It fails on a locked external package that the record does not list at its locked
//! version, and on one whose recorded decision is still `pending`; each violation names the lockfile it came from.
//! In the root lock a package is external unless it is a workspace member without a `source`, so a path
//! dependency from outside the workspace is checked like any registry package. An experiment's lock is checked
//! the same way against the members of the workspace beside it plus the root workspace's. One record serves
//! all the locks: a package locked at the same name and version in several of them needs one line, and a name
//! at several versions needs one line per version. Lines marked `not-adopted` never fail the check. The
//! record's format is explained in its own header.
//!
//! Beyond the record, the check holds each copyleft or source-available permission to the lockfiles it names
//! (`@holds` lines), refuses any such licence in a lock outside [`COPYLEFT_ROOTS`] whatever the record says, and
//! reads each artifact rutent builds from `cargo metadata` ([`check_artifacts`], T-001-06).

mod artifact;
mod json;
mod spdx;

pub use artifact::{
    ArtifactInput, ArtifactReason, ArtifactViolation, check_artifacts, check_artifacts_with,
};
pub use spdx::is_permissive;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Why a locked dependency fails the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The record has no line for this name at this locked version.
    Unrecorded,
    /// The record has a line for it, with its decision still pending.
    Pending,
    /// A package outside the permissive licence set is locked in a lock the record's permission does not name.
    NotHeld,
    /// A package outside the permissive licence set is locked in a lock that may never hold one, whatever the
    /// record says: the root lock, or any lock outside [`COPYLEFT_ROOTS`].
    RefusedLock,
    /// A permitted package outside the permissive licence set has no `@holds` line naming its lockfiles. The
    /// violation names `licences/RECORD` as its lockfile.
    HoldsNothing,
    /// A `@holds` line names a lock that may never hold such a package. The violation names that lock.
    HoldsRefused,
}

/// One locked dependency that fails the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The lockfile the package is locked in, as a path relative to the repository root.
    pub lockfile: String,
    /// The package name, as `Cargo.lock` gives it.
    pub package: String,
    /// The locked version.
    pub version: String,
    /// Why it fails.
    pub reason: Reason,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.reason {
            Reason::Unrecorded => write!(
                f,
                "{}: {} {}: not in licences/RECORD at this version",
                self.lockfile, self.package, self.version
            ),
            Reason::Pending => write!(
                f,
                "{}: {} {}: decision pending",
                self.lockfile, self.package, self.version
            ),
            Reason::NotHeld => write!(
                f,
                "{}: {} {}: not a permissive licence, and the record's permission does not name this lockfile",
                self.lockfile, self.package, self.version
            ),
            Reason::RefusedLock => write!(
                f,
                "{}: {} {}: not a permissive licence, and this lockfile may hold only permissive packages",
                self.lockfile, self.package, self.version
            ),
            Reason::HoldsNothing => write!(
                f,
                "{}: {} {}: permitted outside the permissive licences but no `@holds` line names its lockfiles",
                self.lockfile, self.package, self.version
            ),
            Reason::HoldsRefused => write!(
                f,
                "{}: {} {}: a `@holds` line names this lockfile, which may hold only permissive packages",
                self.lockfile, self.package, self.version
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Pending,
    Permitted,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) licence: String,
    decision: Decision,
}

/// A `@holds` line: the lockfiles a package outside the permissive set may be locked in.
#[derive(Debug)]
struct Holds {
    name: String,
    version: String,
    lockfiles: Vec<String>,
}

/// An `@artifact` line: an artifact rutent builds, in one lock, with its licence.
#[derive(Debug)]
pub(crate) struct ArtifactLine {
    pub(crate) lockfile: String,
    pub(crate) name: String,
    pub(crate) licence: String,
}

/// An `@exception` line: the core crates an artifact of one lock may hold beside a non-permissive package.
#[derive(Debug)]
pub(crate) struct Exception {
    pub(crate) lockfile: String,
    pub(crate) artifact: String,
    pub(crate) core_crates: Vec<String>,
}

/// The parsed record.
#[derive(Debug, Default)]
pub(crate) struct Record {
    pub(crate) entries: Vec<Entry>,
    holds: Vec<Holds>,
    pub(crate) artifacts: Vec<ArtifactLine>,
    /// The crates of rutent's own core (`@core` lines).
    pub(crate) cores: Vec<String>,
    /// The root-workspace crates that are not core (`@noncore` lines).
    pub(crate) noncores: Vec<String>,
    pub(crate) exceptions: Vec<Exception>,
}

/// The lockfile trees that may hold a package outside the permissive set, when a `@holds` line names the lock: the
/// VOS program and its client, the experiment's VOS adapter, and Kreivo's reader (`T-031-02`, which links
/// `smoldot-light`: item `smoldot-licence`). Every other lock, the root one included, refuses
/// such a package whatever the record says. Every crate of rutent's own core stays MIT; a crate that must inherit a
/// copyleft or source-available licence is its own separately licensed crate behind the runtime-host seam.
pub const COPYLEFT_ROOTS: [&str; 3] = [
    "components/stm/vos-program/",
    "experiments/2026-11-06-runtime-host/vos-adapter/",
    "readers/kreivo/",
];

/// Whether a lock may never hold a package outside the permissive set.
fn refuses_copyleft(lockfile: &str) -> bool {
    !COPYLEFT_ROOTS.iter().any(|r| lockfile.starts_with(r))
}

/// A package as `Cargo.lock` locks it.
#[derive(Debug)]
struct Locked {
    name: String,
    version: String,
    has_source: bool,
}

/// A workspace member, as its own manifest declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The `[package]` name.
    pub name: String,
    /// The `[package]` version, resolved from `[workspace.package]` when inherited.
    pub version: String,
}

/// One lockfile to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockFile {
    /// The path relative to the repository root, with `/` separators. Violations name it.
    pub path: String,
    /// The file's text.
    pub text: String,
    /// The workspace members that may appear in this lock without a `source`. A package without a `source` that
    /// is not one of them is checked like any registry package.
    pub members: Vec<Member>,
}

/// Checks the record text against the root lockfile text, given the workspace members.
///
/// Returns the failing dependencies, or an error if any text is malformed. A malformed text is an
/// error, never a silent pass.
pub fn check(lock: &str, record: &str, members: &[Member]) -> Result<Vec<Violation>, String> {
    check_locks(
        &[LockFile {
            path: "Cargo.lock".to_string(),
            text: lock.to_string(),
            members: members.to_vec(),
        }],
        record,
    )
}

/// Checks the record text against every given lockfile, in order.
///
/// Returns the failing dependencies, each naming its lockfile, or an error if any text is malformed.
pub fn check_locks(locks: &[LockFile], record: &str) -> Result<Vec<Violation>, String> {
    let record = parse_record(record)?;
    let mut found = Vec::new();
    check_holds(&record, &mut found)?;
    for lock in locks {
        check_one(lock, &record, &mut found)?;
    }
    Ok(found)
}

/// Each permitted package outside the permissive set names the lockfiles it holds in, and none of them refuses it.
fn check_holds(record: &Record, found: &mut Vec<Violation>) -> Result<(), String> {
    for h in &record.holds {
        let known = record
            .entries
            .iter()
            .any(|e| e.name == h.name && e.version == h.version);
        if !known {
            return Err(format!(
                "licences/RECORD: `@holds` for {} {} has no package line",
                h.name, h.version
            ));
        }
        for lockfile in h.lockfiles.iter().filter(|l| refuses_copyleft(l)) {
            found.push(Violation {
                lockfile: lockfile.clone(),
                package: h.name.clone(),
                version: h.version.clone(),
                reason: Reason::HoldsRefused,
            });
        }
    }
    for e in &record.entries {
        if e.decision == Decision::Permitted
            && e.version != "not-adopted"
            && !is_permissive(&e.licence)
            && !record
                .holds
                .iter()
                .any(|h| h.name == e.name && h.version == e.version)
        {
            found.push(Violation {
                lockfile: "licences/RECORD".to_string(),
                package: e.name.clone(),
                version: e.version.clone(),
                reason: Reason::HoldsNothing,
            });
        }
    }
    Ok(())
}

fn check_one(lock: &LockFile, record: &Record, found: &mut Vec<Violation>) -> Result<(), String> {
    let entries = &record.entries;
    let locked = parse_lock(&lock.text).map_err(|e| format!("{}: {e}", lock.path))?;
    for pkg in locked {
        let is_member = !pkg.has_source
            && lock
                .members
                .iter()
                .any(|m| m.name == pkg.name && m.version == pkg.version);
        if is_member {
            continue;
        }
        let entry = entries
            .iter()
            .find(|e| e.name == pkg.name && e.version == pkg.version);
        match entry {
            None => found.push(Violation {
                lockfile: lock.path.clone(),
                package: pkg.name,
                version: pkg.version,
                reason: Reason::Unrecorded,
            }),
            Some(e) if e.decision == Decision::Pending => found.push(Violation {
                lockfile: lock.path.clone(),
                package: pkg.name,
                version: pkg.version,
                reason: Reason::Pending,
            }),
            Some(e) => {
                if is_permissive(&e.licence) {
                    continue;
                }
                let held = record.holds.iter().any(|h| {
                    h.name == e.name && h.version == e.version && h.lockfiles.contains(&lock.path)
                });
                let reason = if refuses_copyleft(&lock.path) {
                    Reason::RefusedLock
                } else if held {
                    continue;
                } else {
                    Reason::NotHeld
                };
                found.push(Violation {
                    lockfile: lock.path.clone(),
                    package: pkg.name,
                    version: pkg.version,
                    reason,
                });
            }
        }
    }
    Ok(())
}

/// The paths of every `Cargo.lock` of the repository at `root`, except the root's own, relative to `root`,
/// sorted: the set git would ship, which is what `git ls-files --cached --others --exclude-standard` lists, so a
/// lock in a new place is read, and a lock that `.gitignore` ignores (a build artefact) is not.
///
/// The check fails closed: it is an error if git cannot be run, if a listed lock is a symbolic link, or if the
/// listing holds a nested git repository (git lists it as a directory, and its locks would otherwise go unread), or
/// if the index holds a submodule (mode 160000), which `git ls-files --stage` shows.
pub fn find_all_locks(root: &Path) -> Result<Vec<String>, String> {
    let out = std::process::Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run git to list the repository's locks: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files failed in {}: {}",
            root.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let listing =
        String::from_utf8(out.stdout).map_err(|_| "git ls-files is not UTF-8".to_string())?;
    reject_gitlinks(root)?;
    let mut all = Vec::new();
    for path in listing.split('\0').filter(|p| !p.is_empty()) {
        if path.ends_with('/') {
            return Err(format!(
                "{path} is a nested git repository; the licence check cannot read its locks"
            ));
        }
        if path.rsplit('/').next() != Some("Cargo.lock") || path == "Cargo.lock" {
            continue;
        }
        let meta = fs::symlink_metadata(root.join(path))
            .map_err(|e| format!("cannot read {path}: {e}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{path} is a symbolic link; the licence check reads real files only"
            ));
        }
        all.push(path.to_string());
    }
    all.sort();
    all.dedup();
    Ok(all)
}

/// Fails if the index holds a gitlink (mode 160000, a submodule): its locks are in another repository, and the
/// listing shows it as a plain path, so they would go unread.
fn reject_gitlinks(root: &Path) -> Result<(), String> {
    let out = std::process::Command::new("git")
        .args(["ls-files", "-z", "--stage"])
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run git to list the repository's index: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files --stage failed in {}: {}",
            root.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text =
        String::from_utf8(out.stdout).map_err(|_| "git ls-files is not UTF-8".to_string())?;
    for entry in text.split('\0').filter(|e| !e.is_empty()) {
        if let Some((meta, path)) = entry.split_once('\t')
            && meta.split(' ').next() == Some("160000")
        {
            return Err(format!(
                "{path} is a git submodule; the licence check cannot read its locks"
            ));
        }
    }
    Ok(())
}

/// The paths of every `Cargo.lock` under `dir`, relative to `root`, sorted. A directory named `target` or `.git` is
/// not entered. A symbolic link that is a `Cargo.lock` or a directory is an error, since the check would otherwise
/// pass over it silently. A missing `dir` has none.
pub fn find_locks(root: &Path, dir: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let start = root.join(dir);
    if start.is_dir() {
        walk(&start, &mut found)?;
    }
    let mut rel: Vec<String> = found
        .iter()
        .map(|p| {
            let tail = p.strip_prefix(root).unwrap_or(p);
            let parts: Vec<_> = tail.iter().map(|c| c.to_string_lossy()).collect();
            parts.join("/")
        })
        .collect();
    rel.sort();
    Ok(rel)
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    let read = |e: std::io::Error| format!("cannot read {}: {e}", dir.display());
    for entry in fs::read_dir(dir).map_err(read)? {
        let entry = entry.map_err(read)?;
        let kind = entry.file_type().map_err(read)?;
        let path = entry.path();
        let is_target = entry.file_name() == "target" || entry.file_name() == ".git";
        if kind.is_symlink() {
            if is_target && path.is_dir() {
                continue;
            }
            if entry.file_name() == "Cargo.lock" || path.is_dir() {
                return Err(format!(
                    "{} is a symbolic link; the licence check reads real files and directories only",
                    path.display()
                ));
            }
        } else if kind.is_dir() {
            if !is_target {
                walk(&path, found)?;
            }
        } else if kind.is_file() && entry.file_name() == "Cargo.lock" {
            found.push(path);
        }
    }
    Ok(())
}

/// Every package in a lockfile, with whether it has a `source`.
fn parse_lock(lock: &str) -> Result<Vec<Locked>, String> {
    let mut packages = Vec::new();
    let mut block: Option<(Option<String>, Option<String>, bool)> = None;
    for (n, raw) in lock.lines().enumerate() {
        let line = raw.trim();
        if line == "[[package]]" {
            flush(&mut block, &mut packages, n)?;
            block = Some((None, None, false));
        } else if line.starts_with('[') {
            flush(&mut block, &mut packages, n)?;
        } else if let Some(cur) = block.as_mut() {
            if let Some(v) = quoted(line, "name") {
                cur.0 = Some(v);
            } else if let Some(v) = quoted(line, "version") {
                cur.1 = Some(v);
            } else if quoted(line, "source").is_some() {
                cur.2 = true;
            }
        }
    }
    flush(&mut block, &mut packages, lock.lines().count())?;
    Ok(packages)
}

fn flush(
    block: &mut Option<(Option<String>, Option<String>, bool)>,
    packages: &mut Vec<Locked>,
    line: usize,
) -> Result<(), String> {
    if let Some((name, version, has_source)) = block.take() {
        let (Some(name), Some(version)) = (name, version) else {
            return Err(format!(
                "Cargo.lock: [[package]] before line {} has no name or version",
                line + 1
            ));
        };
        packages.push(Locked {
            name,
            version,
            has_source,
        });
    }
    Ok(())
}

/// The value of `key = "value"`, if the line is that key.
fn quoted(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim();
    let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.to_string())
}

/// The lines of the record. Each package line is `name version licence... decision reference`; the lines that
/// start with `@` are directives (`@holds`, `@artifact`, `@core`, `@exception`, explained in the record's header).
/// A second line for the same name and version is an error: the decision it would give is ambiguous.
fn parse_record(record: &str) -> Result<Record, String> {
    let mut out = Record::default();
    for (n, raw) in record.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields[0].starts_with('@') {
            directive(&fields, n + 1, &mut out)?;
            continue;
        }
        if fields.len() < 5 {
            return Err(format!(
                "licences/RECORD line {}: expected name, version, licence, decision and reference",
                n + 1
            ));
        }
        let decision = match fields[fields.len() - 2] {
            "pending" => Decision::Pending,
            "permitted" => Decision::Permitted,
            other => {
                return Err(format!(
                    "licences/RECORD line {}: unknown decision `{other}`",
                    n + 1
                ));
            }
        };
        let name = fields[0];
        let version = fields[1];
        if out
            .entries
            .iter()
            .any(|e| e.name == name && e.version == version)
        {
            return Err(format!(
                "licences/RECORD line {}: duplicate line for {name} {version}",
                n + 1
            ));
        }
        out.entries.push(Entry {
            name: name.to_string(),
            version: version.to_string(),
            licence: fields[2..fields.len() - 2].join(" "),
            decision,
        });
    }
    Ok(out)
}

/// One `@` line of the record.
fn directive(fields: &[&str], line: usize, out: &mut Record) -> Result<(), String> {
    let bad = |what: &str| format!("licences/RECORD line {line}: {what}");
    let list = |s: &str| -> Vec<String> { s.split(',').map(str::to_string).collect() };
    match (fields[0], fields.len()) {
        ("@holds", 4) => {
            if out
                .holds
                .iter()
                .any(|h| h.name == fields[1] && h.version == fields[2])
            {
                return Err(bad(&format!(
                    "duplicate `@holds` for {} {}",
                    fields[1], fields[2]
                )));
            }
            out.holds.push(Holds {
                name: fields[1].to_string(),
                version: fields[2].to_string(),
                lockfiles: list(fields[3]),
            });
        }
        ("@holds", _) => {
            return Err(bad(
                "`@holds` takes a name, a version and comma-separated lockfiles",
            ));
        }
        ("@artifact", n) if n >= 4 => {
            if out
                .artifacts
                .iter()
                .any(|a| a.lockfile == fields[1] && a.name == fields[2])
            {
                return Err(bad(&format!(
                    "duplicate `@artifact` for {} in {}",
                    fields[2], fields[1]
                )));
            }
            out.artifacts.push(ArtifactLine {
                lockfile: fields[1].to_string(),
                name: fields[2].to_string(),
                licence: fields[3..].join(" "),
            });
        }
        ("@artifact", _) => {
            return Err(bad("`@artifact` takes a lockfile, a name and a licence"));
        }
        ("@core", 2) => out.cores.push(fields[1].to_string()),
        ("@core", _) => return Err(bad("`@core` takes one crate name")),
        ("@noncore", n) if n >= 3 => out.noncores.push(fields[1].to_string()),
        ("@noncore", _) => return Err(bad("`@noncore` takes a crate name and a reason")),
        ("@exception", 5) => out.exceptions.push(Exception {
            lockfile: fields[2].to_string(),
            artifact: fields[3].to_string(),
            core_crates: list(fields[4]),
        }),
        ("@exception", _) => {
            return Err(bad(
                "`@exception` takes a reference, a lockfile, an artifact and comma-separated core crates",
            ));
        }
        (other, _) => return Err(bad(&format!("unknown directive `{other}`"))),
    }
    Ok(())
}

/// The workspace member paths listed in a root manifest's `[workspace]` `members` array.
///
/// Only two plain forms are read: `members = [` on its own line, then one double-quoted path per line, then `]`;
/// or the whole array on one line, `members = ["a", "b"]`.
/// A glob, a comment on a member line, or any other form is an error, so no member is silently missed.
pub fn member_paths(root_manifest: &str) -> Result<Vec<String>, String> {
    let mut in_workspace = false;
    let mut collecting = false;
    let mut found_members = false;
    let mut paths = Vec::new();
    for raw in root_manifest.lines() {
        let line = raw.trim();
        if collecting {
            if line == "]" {
                collecting = false;
                found_members = true;
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let item = line.strip_suffix(',').unwrap_or(line).trim_end();
            paths.push(plain_member(item)?);
        } else if line.starts_with('[') {
            in_workspace = line == "[workspace]";
        } else if in_workspace && line.starts_with("members") {
            if let Some(inline) = inline_members(line) {
                for item in inline.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                    paths.push(plain_member(item)?);
                }
                found_members = true;
                continue;
            }
            if !quoted_array_start(line) {
                return Err(format!(
                    "Cargo.toml: unsupported `members` syntax `{line}`; use `members = [` on its own line"
                ));
            }
            collecting = true;
        }
    }
    if collecting {
        return Err("Cargo.toml: the `members` array is not closed".to_string());
    }
    if !found_members {
        return Err("Cargo.toml: no `members` array under [workspace]".to_string());
    }
    Ok(paths)
}

/// The paths of the packages a workspace owns, relative to its manifest's directory, from that manifest's text.
///
/// A manifest with a `[package]` owns it (path `.`), and a `[workspace]` with a `members` array owns those
/// paths too (see [`member_paths`]). A manifest with neither a `[workspace]` nor a `[package]` is an error, and
/// so is a `[workspace]` with neither a `[package]` nor a `members` array, so a lock is never matched to nothing.
pub fn workspace_member_paths(manifest: &str) -> Result<Vec<String>, String> {
    let has = |header: &str| manifest.lines().any(|l| l.trim() == header);
    let (workspace, package) = (has("[workspace]"), has("[package]"));
    if !workspace && !package {
        return Err("Cargo.toml: neither a [workspace] nor a [package]".to_string());
    }
    let has_members = manifest.lines().any(|l| l.trim().starts_with("members"));
    let mut paths = if workspace && (!package || has_members) {
        member_paths(manifest)?
    } else {
        Vec::new()
    };
    if package {
        paths.push(".".to_string());
    }
    Ok(paths)
}

/// The text between the brackets of a one-line `members = ["a", "b"]`, when the line is that form.
fn inline_members(line: &str) -> Option<&str> {
    line.strip_prefix("members")?
        .trim_start()
        .strip_prefix('=')?
        .trim()
        .strip_prefix('[')?
        .strip_suffix(']')
}

/// A member path from its double-quoted item, or an error for any other form.
fn plain_member(item: &str) -> Result<String, String> {
    item.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .filter(|p| !p.is_empty() && !p.contains(['"', '\\', '*', '#', '[', ']', ',']))
        .map(str::to_string)
        .ok_or_else(|| {
            format!("Cargo.toml: unsupported workspace member `{item}`; list plain paths only")
        })
}

/// Whether a `members` line opens the plain array form, `members = [`.
fn quoted_array_start(line: &str) -> bool {
    line.strip_prefix("members")
        .map(str::trim_start)
        .and_then(|s| s.strip_prefix('='))
        .map(str::trim)
        == Some("[")
}

/// The `name` and `version` of a workspace member, from its manifest text.
///
/// The version may be inherited (`version.workspace = true`), in which case `root_manifest`'s
/// `[workspace.package]` supplies it. Any other form of `name` or `version` is an error, and so is a
/// missing field, so a member is never read with a guessed identity.
pub fn package_identity(manifest: &str, root_manifest: &str) -> Result<Member, String> {
    let mut section = "";
    let mut name: Option<&str> = None;
    let mut version: Option<&str> = None;
    let mut inherits = false;
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if section != "[package]" || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = key_value(line) else {
            continue;
        };
        match key {
            "name" => {
                if name.is_some() {
                    return Err("Cargo.toml: more than one `name` in [package]".to_string());
                }
                name = Some(plain_string(value).ok_or("Cargo.toml: `name` is not a plain string")?);
            }
            "version" => {
                if version.is_some() {
                    return Err("Cargo.toml: more than one `version` in [package]".to_string());
                }
                version =
                    Some(plain_string(value).ok_or("Cargo.toml: `version` is not a plain string")?);
            }
            "version.workspace" if value == "true" => inherits = true,
            k if k == "name" || k.starts_with("name.") || k.starts_with("version") => {
                return Err(format!("Cargo.toml: unsupported `{k}` in [package]"));
            }
            _ => {}
        }
    }
    let name = name
        .filter(|n| !n.is_empty())
        .ok_or("Cargo.toml: no plain `name` in [package]")?;
    let version = match (version, inherits) {
        (Some(_), true) => {
            return Err("Cargo.toml: `version` is both set and inherited".to_string());
        }
        (Some(v), false) => v.to_string(),
        (None, true) => workspace_version(root_manifest)?,
        (None, false) => return Err("Cargo.toml: no `version` in [package]".to_string()),
    };
    Ok(Member {
        name: name.to_string(),
        version,
    })
}

/// The version under the root manifest's `[workspace.package]`, which members may inherit.
fn workspace_version(root_manifest: &str) -> Result<String, String> {
    let mut section = "";
    for raw in root_manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if section == "[workspace.package]"
            && let Some(("version", value)) = key_value(line)
        {
            return plain_string(value)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    "Cargo.toml: [workspace.package] `version` is not a plain string".to_string()
                });
        }
    }
    Err("Cargo.toml: a member inherits `version`, but [workspace.package] has none".to_string())
}

/// A `key = value` line, with both sides trimmed.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

/// The inside of a double-quoted TOML string, when the value is exactly one.
fn plain_string(value: &str) -> Option<&str> {
    value.strip_prefix('"')?.strip_suffix('"')
}
