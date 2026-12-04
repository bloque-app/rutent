//! The settings `rutent-standalone make` writes are the core host's (`T-030-02`): read by `rutent-core-host`'s own
//! settings type, so a section the core host comes to require fails here, in the change that adds it, and not on the
//! deployment's run after it merges.

use std::path::{Path, PathBuf};
use std::process::Command;

use rutent_core_host::settings::Settings;

/// A fresh, empty directory for one test.
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("rutent-standalone-{name}-{nanos:x}"));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// Runs `make` for a run under `dir` with `flags` past the binaries and the key store's image, which `make` names but
/// starts nothing from; the run's settings, read by the core host's settings type.
fn made(dir: &Path, flags: &[&str]) -> Settings {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("the binaries' directory");
    let run = dir.join("run");
    let out = Command::new(env!("CARGO_BIN_EXE_rutent-standalone"))
        .arg("make")
        .arg(&run)
        .arg("--bin")
        .arg(&bin)
        .args(["--key-store-image", "key-store:0@sha256:00"])
        .args(flags)
        .output()
        .expect("rutent-standalone runs");
    assert!(
        out.status.success(),
        "make: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Settings::read(&run.join("settings.json"))
        .unwrap_or_else(|e| panic!("the core host refuses the settings make wrote: {e:?}"))
}

/// The settings a run on VOS is made with, and those of a run on the purpose-built store, are each read by the core
/// host's settings type: every section it requires is there, and none it doesn't know.
// verifies: REQ-OPS-4
#[test]
fn settings_make_writes_are_read_by_the_core_hosts_settings_type() {
    let dir = scratch("vos");
    let files: Vec<String> = ["serve", "vos", "agent.elf", "stm.elf"]
        .iter()
        .map(|f| {
            let path = dir.join(f);
            std::fs::write(&path, b"").expect("a stand-in file");
            path.to_string_lossy().into_owned()
        })
        .collect();
    let on_vos = made(
        &dir,
        &[
            "--stm-serve",
            &files[0],
            "--vos-bin",
            &files[1],
            "--vos-agent-elf",
            &files[2],
            "--stm-program-elf",
            &files[3],
        ],
    );
    assert_eq!(on_vos.first_start.by, "operator-login");
    std::fs::remove_dir_all(&dir).ok();

    let dir = scratch("purpose-built");
    made(&dir, &["--state-machine", "purpose-built"]);
    std::fs::remove_dir_all(&dir).ok();
}
