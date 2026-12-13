//! Kreivo's reader (`T-031-02`): the binary the reader host spawns. It speaks the host's wire on its standard input and
//! output and reaches the network only through the host ([`rutent_reader_kreivo::serve`]).

use std::time::{SystemTime, UNIX_EPOCH};

use rutent_reader_kreivo::client::LightNode;
use rutent_reader_kreivo::pins::{KREIVO_SPEC, KUSAMA_SPEC};
use rutent_reader_kreivo::platform::HostPlatform;
use rutent_reader_kreivo::serve::{Settings, saved_state, serve};

/// Says `line` on the standard error, and goes on if it can't: with it closed, `eprintln!` panics, and the reader's exit
/// status is not for a closed standard error to change.
fn say(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

fn main() -> std::process::ExitCode {
    // The jail, from inside, before anything is read: the clock, the state directory and the host's wire all come
    // after it. A light client's own role (`T-031-02` part 5, finding A-M2). Elsewhere the isolation was applied
    // before the program started, and this does nothing.
    if let Err(e) = rutent_reader_host::jail::confine_light_client() {
        say(&format!("the reader is not confined: {e}"));
        return std::process::ExitCode::from(5);
    }
    // An unreadable clock is `None`, which the reader refuses on: never a stand-in time that passes the age check.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok());
    // The reader's working directory is its own state directory (the host makes it and confines the reader to it).
    let state_dir = std::path::PathBuf::from(".");
    let settings = Settings {
        state_dir: Some(state_dir.clone()),
        head_gate: true,
        ..Settings::new(now)
    };
    let served = serve(
        std::io::stdin(),
        std::io::stdout(),
        &settings,
        |link, start| {
            let saved = saved_state(&link, &state_dir);
            let platform = HostPlatform::new(
                link,
                env!("CARGO_PKG_NAME").to_owned(),
                start.version.to_string(),
            );
            // Only peers and the runtime hint are ever saved and trusted, so the client takes the saved state as a start it
            // can't take as finality.
            LightNode::start(platform, KUSAMA_SPEC, KREIVO_SPEC, &saved)
        },
    );
    match served {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            say(&format!("the reader stopped: {e}"));
            std::process::ExitCode::FAILURE
        }
    }
}
