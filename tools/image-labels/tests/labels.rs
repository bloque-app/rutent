//! The labels of an image of the Kreivo reader (`T-031-02`, `REQ-MOD-5`).

use rutent_image_labels::{FORK_LABEL, Refused, SOURCE_LABEL, fork_commit, labels};

const FORK_AT: &str = "67ad6c379d271be27b5cdd841dcf0d321668d30d";
const SOURCE: &str = "0123456789abcdef0123456789abcdef01234567";

fn lock(light: &str, core: &str) -> String {
    format!(
        "[[package]]\nname = \"other\"\nversion = \"1.0.0\"\n\n\
         [[package]]\nname = \"smoldot\"\nversion = \"4.0.0\"\n\
         source = \"git+https://github.com/bloque-app/smoldot?rev={core}#{core}\"\n\n\
         [[package]]\nname = \"smoldot-light\"\nversion = \"2.1.0\"\n\
         source = \"git+https://github.com/bloque-app/smoldot?rev={light}#{light}\"\n"
    )
}

fn manifest(rev: &str) -> String {
    format!(
        "[dependencies]\nsmoldot-light = {{ git = \"https://github.com/bloque-app/smoldot\", rev = \"{rev}\", default-features = false }}\nserde = \"1\"\n"
    )
}

/// An image names this repository's source commit and the fork's commit it links, read from the reader's lock.
// verifies: REQ-MOD-5
#[test]
fn image_is_labelled_with_the_source_commit_and_the_forks_commit() {
    let made = labels(SOURCE, &lock(FORK_AT, FORK_AT), &manifest(FORK_AT)).expect("labels");
    assert_eq!(
        made,
        vec![
            (SOURCE_LABEL, SOURCE.to_owned()),
            (FORK_LABEL, FORK_AT.to_owned())
        ]
    );
}

/// No label is made from a source that isn't a full commit: a branch name or a short hash names nothing fixed.
// verifies: REQ-MOD-5
#[test]
fn a_source_that_is_not_a_full_commit_is_refused() {
    for source in ["main", "0123abc", &SOURCE.to_uppercase(), ""] {
        assert_eq!(
            labels(source, &lock(FORK_AT, FORK_AT), &manifest(FORK_AT)),
            Err(Refused::SourceCommit(source.to_owned())),
            "{source:?}"
        );
    }
}

/// A fork commit the lock doesn't hold for both packages, or that the manifest doesn't pin, labels no image.
// verifies: REQ-MOD-5
#[test]
fn a_fork_commit_the_lock_and_manifest_dont_agree_on_is_refused() {
    let other = "1111111111111111111111111111111111111111";
    assert!(matches!(
        fork_commit(&lock(FORK_AT, other), &manifest(FORK_AT)),
        Err(Refused::Split(..))
    ));
    assert!(matches!(
        fork_commit(&lock(FORK_AT, FORK_AT), &manifest(other)),
        Err(Refused::ManifestDiffers { .. })
    ));
    // A fork pinned by a branch, a package from another source, and a lock with no smoldot at all.
    let branch = lock(FORK_AT, FORK_AT).replace(&format!("rev={FORK_AT}#{FORK_AT}"), "branch=main");
    assert!(matches!(
        fork_commit(&branch, &manifest(FORK_AT)),
        Err(Refused::NotPinned(_))
    ));
    let elsewhere = lock(FORK_AT, FORK_AT).replace("bloque-app/smoldot", "someone/smoldot");
    assert!(matches!(
        fork_commit(&elsewhere, &manifest(FORK_AT)),
        Err(Refused::NotPinned(_))
    ));
    assert!(matches!(
        fork_commit("[[package]]\nname = \"other\"\n", &manifest(FORK_AT)),
        Err(Refused::NotPinned(_))
    ));
}

/// The repository's own reader: its lock holds the fork at one commit, which its manifest pins, so an image of it can
/// be labelled today.
// verifies: REQ-MOD-5
#[test]
fn the_kreivo_readers_lock_and_manifest_name_one_fork_commit() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../readers/kreivo");
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).expect("the reader's lock");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).expect("the reader's manifest");
    let commit = fork_commit(&lock, &manifest).expect("one pinned fork commit");
    assert_eq!(commit.len(), 40);
}
