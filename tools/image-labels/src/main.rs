//! `rutent-image-labels <source commit>`: prints, one `label=value` a line, the labels an image of the Kreivo reader
//! carries (see the library). Run from the repository's root; exits 1, printing why, where the labels can't be made.

use std::process::ExitCode;

use rutent_image_labels::labels;

fn main() -> ExitCode {
    let Some(source) = std::env::args().nth(1) else {
        eprintln!("usage: rutent-image-labels <source commit>");
        return ExitCode::from(2);
    };
    let read = |path: &str| std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    let made = read("readers/kreivo/Cargo.lock").and_then(|lock| {
        let manifest = read("readers/kreivo/Cargo.toml")?;
        labels(&source, &lock, &manifest).map_err(|e| e.to_string())
    });
    match made {
        Ok(labels) => {
            for (label, value) in labels {
                println!("{label}={value}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
