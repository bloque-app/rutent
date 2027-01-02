//! The file-backed, read-only state store (`T-032-05` (d)): a read stays in its own provider's directory, through any
//! key, any identifier and any entry planted in the directory.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use rutent_contracts::module_interface::StateReadRefusal;
use rutent_prov::proxy::{FileState, StateSettings, StateStore as _, escape};

fn root(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rutent-state-files-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a root");
    dir
}

fn store(dir: &Path, max_file_bytes: u64) -> FileState {
    FileState::open(&StateSettings {
        dir: dir.to_path_buf(),
        max_file_bytes,
    })
    .expect("the store opens")
}

fn seed(dir: &Path, provider: &str, key: &str, bytes: &[u8]) -> PathBuf {
    let provider_dir = dir.join(escape(provider));
    fs::create_dir_all(&provider_dir).expect("a provider directory");
    let file = provider_dir.join(escape(key));
    fs::write(&file, bytes).expect("a state file");
    file
}

// verifies: DEC-18
#[test]
fn escaping_leaves_no_path_syntax_and_maps_one_to_one() {
    assert_eq!(escape("script/next/x"), "script%2Fnext%2Fx");
    assert_eq!(escape("a%2Fb"), "a%252Fb", "a percent sign is escaped too");
    assert_ne!(escape("a/b"), escape("a%2Fb"));
    assert_eq!(escape("plain-name_1.0"), "plain-name_1.0");
    let hostile = escape("../../etc/passwd\0\n");
    assert!(
        !hostile.contains('/') && !hostile.contains('\0'),
        "{hostile}"
    );
}

// verifies: DEC-18
#[test]
fn a_seeded_key_is_read_back_and_a_missing_one_finds_nothing() {
    let dir = root("read");
    seed(
        &dir,
        "sim-reserve",
        "script/next/withdrawal/real",
        b"{\"silent\":true}",
    );
    let mut state = store(&dir, 1024);
    assert_eq!(
        state
            .read("sim-reserve", "script/next/withdrawal/real")
            .as_deref(),
        Some("{\"silent\":true}")
    );
    assert_eq!(state.read("sim-reserve", "script/next/deposit/real"), None);
    assert_eq!(state.read("no-such-provider", "script/next/x"), None);
    assert_eq!(state.refusal(), None, "a missing entry is no refusal");
}

// verifies: DEC-18
#[test]
fn one_provider_never_reads_another_providers_files() {
    let dir = root("apart");
    seed(&dir, "provider-y", "secret-script", b"y's");
    seed(&dir, "provider-x", "own", b"x's");
    let mut state = store(&dir, 1024);
    assert_eq!(state.read("provider-x", "secret-script"), None);
    assert_eq!(state.read("provider-y", "own"), None);
    // Nor through an identifier or a key that spells a path to the other's directory.
    assert_eq!(
        state.read("provider-x/../provider-y", "secret-script"),
        None
    );
    assert_eq!(
        state.read("provider-x", "../provider-y/secret-script"),
        None
    );
    assert_eq!(state.read("provider-x", "/provider-y/secret-script"), None);
    assert_eq!(state.read("provider-x", "own").as_deref(), Some("x's"));
}

// verifies: DEC-18
#[test]
fn keys_that_climb_name_nothing_and_the_empty_key_and_dots_are_refused() {
    let dir = root("climb");
    fs::write(dir.join("outside"), "outside the provider's directory").expect("a file");
    seed(&dir, "p", "k", b"v");
    let mut state = store(&dir, 1024);
    for key in [
        "../outside",
        "..",
        ".",
        "",
        "a/../../outside",
        "%2E%2E%2Foutside",
        "k\0",
    ] {
        assert_eq!(state.read("p", key), None, "{key:?}");
    }
    for key in ["..", ".", ""] {
        assert_eq!(state.read("p", key), None);
        assert_eq!(state.refusal(), Some(StateReadRefusal::NotAName), "{key:?}");
    }
    assert_eq!(state.read("p", "k").as_deref(), Some("v"));
    for provider in ["", ".", ".."] {
        assert_eq!(state.read(provider, "k"), None, "{provider:?}");
    }
}

// verifies: DEC-18
#[test]
fn a_symlink_planted_in_the_directory_is_refused_not_followed() {
    let dir = root("symlink");
    let target = dir.join("elsewhere");
    fs::write(&target, "not this provider's").expect("a file");
    seed(&dir, "p", "k", b"v");
    symlink(&target, dir.join("p").join(escape("planted"))).expect("a symlink");
    // A directory symlink too: the file's own name leads out through it.
    let outside = dir.join("outside-dir");
    fs::create_dir_all(&outside).expect("a directory");
    fs::write(outside.join("k"), "x").expect("a file");
    symlink(&outside, dir.join(escape("q"))).expect("a directory symlink");
    let mut state = store(&dir, 1024);
    assert_eq!(state.read("p", "planted"), None);
    assert_eq!(
        state.read("q", "k"),
        None,
        "a provider directory that is a symlink"
    );
    assert_eq!(state.read("p", "planted"), None);
    assert_eq!(state.refusal(), Some(StateReadRefusal::Symlink));
    assert_eq!(state.read("q", "k"), None);
    assert_eq!(state.refusal(), Some(StateReadRefusal::Unreadable));
    assert_eq!(state.read("p", "k").as_deref(), Some("v"));
}

// verifies: DEC-18
#[test]
fn only_a_regular_file_within_the_cap_and_in_utf8_is_answered_and_never_truncated() {
    let dir = root("bounds");
    seed(&dir, "p", "exact", &[b'a'; 8]);
    seed(&dir, "p", "over", &[b'a'; 9]);
    seed(&dir, "p", "binary", &[0xff, 0xfe, 0x00]);
    fs::create_dir_all(dir.join("p").join(escape("a-directory"))).expect("a directory");
    let fifo = dir.join("p").join(escape("a-fifo"));
    let c = std::ffi::CString::new(fifo.to_str().expect("text")).expect("a path");
    // SAFETY: `c` is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "a fifo");
    let mut state = store(&dir, 8);
    assert_eq!(state.read("p", "exact").as_deref(), Some("aaaaaaaa"));
    assert_eq!(
        state.read("p", "over"),
        None,
        "past the cap: nothing, not a truncation"
    );
    assert_eq!(state.read("p", "binary"), None);
    assert_eq!(state.read("p", "a-directory"), None);
    assert_eq!(
        state.read("p", "a-fifo"),
        None,
        "a fifo neither blocks nor answers"
    );
    for (key, expected) in [
        ("over", StateReadRefusal::PastSizeCap),
        ("binary", StateReadRefusal::NotText),
        ("a-directory", StateReadRefusal::NotARegularFile),
        ("a-fifo", StateReadRefusal::NotARegularFile),
    ] {
        assert_eq!(state.read("p", key), None);
        assert_eq!(state.refusal(), Some(expected), "{key}");
        assert_eq!(state.refusal(), None, "taken once: the store keeps no list");
    }
    // A later read that is answered carries no refusal of the earlier one.
    assert_eq!(state.read("p", "over"), None);
    assert_eq!(state.read("p", "exact").as_deref(), Some("aaaaaaaa"));
    assert_eq!(state.refusal(), None);
}

// verifies: DEC-18
#[test]
fn the_root_is_refused_where_it_is_a_symlink_or_not_a_directory() {
    let dir = root("root");
    let real = dir.join("real");
    fs::create_dir_all(&real).expect("a directory");
    symlink(&real, dir.join("link")).expect("a symlink");
    fs::write(dir.join("file"), "x").expect("a file");
    for bad in [dir.join("link"), dir.join("file"), dir.join("missing")] {
        let opened = FileState::open(&StateSettings {
            dir: bad.clone(),
            max_file_bytes: 8,
        });
        assert!(opened.is_err(), "{}", bad.display());
    }
    assert!(
        FileState::open(&StateSettings {
            dir: real,
            max_file_bytes: 8
        })
        .is_ok(),
        "a plain directory opens"
    );
}

// verifies: DEC-18
#[test]
fn a_store_named_by_no_setting_is_no_state_at_all() {
    let mut none: Option<FileState> = None;
    assert_eq!(none.read("p", "k"), None);
}
