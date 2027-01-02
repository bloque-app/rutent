//! The deployment's stores after a full run hold no credential or key (`T-030-10` (3), `R-SCAN`, `THR-79`, `REQ-AUD-6`):
//! `T-025-03`'s scan, on the standalone deployment. The values it seeks are the run's own secrets, the ones `make`
//! wrote under `secrets/` (the leaves' private keys, the key store's tokens, the deployment's key seeds and the
//! readers' seeds), each in the forms a record writes a value: as it is, decoded where it is base64 or PEM, in hex and
//! in both base64 alphabets. It searches every other file of the run: the core host's volume (the log, the evidence
//! store, the checkpoints), their copies, the publication point, the state machine's cluster, and each process's
//! standard output and error, which stands for the proxy's use records and the logs. `secrets/` is where the keys
//! live and `callers/` holds each caller's own key, so neither is searched.
//!
//! It runs last (`stores_scan` sorts after every other test file here), once the other files' tests have driven the
//! deployment: a scan that sees nothing could be a scan that can't see, so it also finds a value planted in a scratch
//! file in each form, and refuses a surface with nothing in it. Fails without the run up.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rutent_deployment_bdd::{Deployment, base64};

/// A value shorter than this can't be told from chance.
const MIN_LEN: usize = 8;

/// A secret and where the run wrote it.
struct Canary {
    name: String,
    value: Vec<u8>,
}

/// `text` decoded from base64, either alphabet, padded or not; `None` where it is neither.
fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut bits = 0u32;
    let mut held = 0u32;
    let mut out = Vec::new();
    for c in text
        .bytes()
        .filter(|c| !c.is_ascii_whitespace() && *c != b'=')
    {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push(u8::try_from((bits >> held) & 0xff).ok()?);
        }
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `bytes`, as a record writes them: as they are, in hex, and in standard base64 and base64url, padded or not.
fn forms(bytes: &[u8]) -> Vec<Vec<u8>> {
    let std = base64(bytes);
    let url = std.replace('+', "-").replace('/', "_");
    let mut forms = vec![
        bytes.to_vec(),
        hex(bytes).into_bytes(),
        hex(bytes).to_uppercase().into_bytes(),
    ];
    for text in [std, url] {
        forms.push(text.trim_end_matches('=').as_bytes().to_vec());
        forms.push(text.into_bytes());
    }
    forms.sort();
    forms.dedup();
    forms
}

/// Every string value in `json`.
fn strings(json: &serde_json::Value, out: &mut Vec<String>) {
    match json {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        serde_json::Value::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// The run's secrets, each by the file it was written in.
fn canaries(run: &Path) -> Vec<Canary> {
    let mut found = Vec::new();
    let mut add = |name: &str, value: &[u8]| {
        if value.len() >= MIN_LEN {
            found.push(Canary {
                name: name.to_owned(),
                value: value.to_vec(),
            });
        }
    };
    for dir in ["secrets", "callers"] {
        let Ok(entries) = fs::read_dir(run.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = format!("{dir}/{}", entry.file_name().to_string_lossy());
            let Ok(bytes) = fs::read(&path) else { continue };
            let text = String::from_utf8_lossy(&bytes);
            // A caller's chain and login are no secret, and its names may be in the logs: its private key alone is.
            if dir == "callers" && !text.contains("PRIVATE KEY-----") {
                continue;
            }
            if text.contains("PRIVATE KEY-----") {
                let body: String = text
                    .lines()
                    .filter(|l| !l.starts_with("-----"))
                    .collect::<Vec<_>>()
                    .concat();
                add(&name, body.as_bytes());
                if let Some(der) = from_base64(&body) {
                    add(&name, &der);
                }
            } else if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                let mut values = Vec::new();
                strings(&json, &mut values);
                for value in values {
                    add(&name, value.as_bytes());
                    if let Some(raw) = from_base64(&value) {
                        add(&name, &raw);
                    }
                }
            } else {
                let value = text.trim();
                add(&name, value.as_bytes());
                if let Some(raw) = from_base64(value) {
                    add(&name, &raw);
                }
            }
        }
    }
    found
}

/// Every file under `dir`, skipping the directories named in `skip` at its top level.
fn files(dir: &Path, skip: &[&str]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if next == dir && skip.iter().any(|s| entry.file_name() == **s) {
                continue;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(t) if t.is_file() => found.push(path),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// What the scan sought and where it looked.
struct Scan {
    /// Each form's bytes, with the canary it came from, by first byte.
    by_first: BTreeMap<u8, Vec<(usize, Vec<u8>)>>,
    names: Vec<String>,
    longest: usize,
}

impl Scan {
    fn new(canaries: &[Canary]) -> Scan {
        assert!(!canaries.is_empty(), "a scan with no value to seek");
        let mut by_first: BTreeMap<u8, Vec<(usize, Vec<u8>)>> = BTreeMap::new();
        let mut longest = 0;
        for (i, canary) in canaries.iter().enumerate() {
            for form in forms(&canary.value) {
                longest = longest.max(form.len());
                by_first.entry(form[0]).or_default().push((i, form));
            }
        }
        Scan {
            by_first,
            names: canaries.iter().map(|c| c.name.clone()).collect(),
            longest,
        }
    }

    /// The secrets (by file) found in `bytes`.
    fn find(&self, bytes: &[u8]) -> Vec<&str> {
        let mut hits = Vec::new();
        for (at, byte) in bytes.iter().enumerate() {
            if let Some(candidates) = self.by_first.get(byte) {
                for (i, form) in candidates {
                    if bytes[at..].starts_with(form) && !hits.contains(&self.names[*i].as_str()) {
                        hits.push(self.names[*i].as_str());
                    }
                }
            }
        }
        hits
    }

    /// The hits in each of `paths`, reading each in windows that overlap by the longest form.
    fn find_in(&self, paths: &[PathBuf]) -> (Vec<String>, u64) {
        use std::io::Read;
        const WINDOW: usize = 8 << 20;
        let (mut hits, mut bytes_read) = (Vec::new(), 0u64);
        for path in paths {
            let Ok(mut file) = fs::File::open(path) else {
                continue;
            };
            let mut held: Vec<u8> = Vec::new();
            let mut buffer = vec![0u8; WINDOW];
            loop {
                let n = file.read(&mut buffer).unwrap_or(0);
                if n == 0 {
                    break;
                }
                bytes_read += n as u64;
                held.extend_from_slice(&buffer[..n]);
                for name in self.find(&held) {
                    hits.push(format!("{} holds {name}", path.display()));
                }
                let keep = self.longest.min(held.len());
                held.drain(..held.len() - keep);
            }
        }
        (hits, bytes_read)
    }
}

/// A scratch directory of this test's own.
fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rutent-stores-scan-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

// verifies: THR-79, REQ-AUD-6
#[test]
fn deployments_stores_after_a_full_run_hold_no_credential_or_key() {
    let deployment = Deployment::from_env();
    deployment.up();
    let run = deployment.run().to_path_buf();
    let secrets = canaries(&run);
    let kinds: Vec<&str> = secrets.iter().map(|c| c.name.as_str()).collect();
    for expected in [
        "secrets/seeds.json",
        "secrets/key-store.token",
        "secrets/reader-host.token",
        "secrets/transport.key.pem",
        "secrets/core.key.pem",
    ] {
        assert!(
            kinds.contains(&expected),
            "the scan seeks no value from {expected}: {kinds:?}"
        );
    }
    let scan = Scan::new(&secrets);

    // The scan can see: each form of a secret is found in a scratch file, and a file without one is clean.
    let control = scratch("control");
    let sample = &secrets[0];
    for (i, form) in forms(&sample.value).iter().enumerate() {
        let mut bytes = b"padding before, ".to_vec();
        bytes.extend_from_slice(form);
        bytes.extend_from_slice(b", padding after");
        fs::write(control.join(format!("planted-{i}")), bytes).expect("a planted file");
    }
    fs::write(control.join("clean"), b"nothing of any secret's here").expect("a clean file");
    let planted = files(&control, &[]);
    let (hits, _) = scan.find_in(&planted);
    assert_eq!(
        hits.len(),
        forms(&sample.value).len(),
        "the scan missed a form of a planted value: {hits:?}"
    );
    assert!(
        hits.iter().all(|h| !h.contains("clean")),
        "a clean file was a hit: {hits:?}"
    );
    let _ = fs::remove_dir_all(&control);

    // The surfaces: the volumes and the logs each hold something, so there is something to say the scan saw.
    for surface in ["host", "copies", "stm", "logs"] {
        let held = files(&run.join(surface), &[]);
        assert!(
            held.iter()
                .any(|f| fs::metadata(f).map(|m| m.len() > 0).unwrap_or(false)),
            "the run's {surface}/ holds nothing: the scan would see nothing there"
        );
    }
    let searched = files(&run, &["secrets", "callers"]);
    let (hits, bytes) = scan.find_in(&searched);
    println!(
        "T-030-10: scanned {} files, {bytes} bytes, for {} secrets in each form; hits: {}",
        searched.len(),
        secrets.len(),
        hits.len()
    );
    assert!(
        hits.is_empty(),
        "the deployment's stores hold a credential or key: {}",
        hits.join("; ")
    );
}
