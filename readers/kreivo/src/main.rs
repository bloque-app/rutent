//! Kreivo's reader (`T-031-02`): the binary the reader host spawns. It speaks the host's wire on its standard input and
//! output and reaches the network only through the host ([`rutent_reader_kreivo::serve`]).

use std::time::{SystemTime, UNIX_EPOCH};

use rutent_reader_kreivo::client::LightNode;
use rutent_reader_kreivo::pins::{KREIVO_SPEC, KUSAMA_SPEC};
use rutent_reader_kreivo::platform::HostPlatform;
use rutent_reader_kreivo::serve::serve;

fn main() -> std::process::ExitCode {
    // The jail, from inside, before anything is read (`T-031-02` part 5): a light client's own role, with threads and
    // timed sleeps, and its state directory, which is its working directory, bound at `/state`. The host serves a
    // reader that hasn't done this nothing, so a reader that can't confine itself stops here, with the reason.
    if let Err(e) = rutent_reader_host::jail::confine_light_client() {
        eprintln!("the reader could not confine itself: {e}");
        return std::process::ExitCode::from(5);
    }
    // An unreadable clock is `None`, which the reader refuses on: never a stand-in time that passes the age check.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok());
    let served = serve(std::io::stdin(), std::io::stdout(), now, |link, start| {
        let platform = HostPlatform::new(
            link,
            env!("CARGO_PKG_NAME").to_owned(),
            start.version.to_string(),
        );
        // No saved state yet: the light client starts from the pinned checkpoint (a later row saves peers).
        LightNode::start(platform, KUSAMA_SPEC, KREIVO_SPEC, "")
    });
    match served {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("the reader stopped: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
