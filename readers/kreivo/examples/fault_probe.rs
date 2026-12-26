//! The reader's serving loop on its standard input and output, as the binary runs it but without the jail, for the test
//! of what it does when its wire breaks (`tests/fault.rs`): test code only, never shipped.

use rutent_reader_kreivo::client::LightNode;
use rutent_reader_kreivo::serve::{Settings, serve};

fn main() -> std::process::ExitCode {
    let _ = serve(
        std::io::stdin(),
        std::io::stdout(),
        &Settings::new(None),
        |_, _| -> Result<LightNode, String> { Err("the probe starts no light client".to_owned()) },
    );
    std::process::ExitCode::SUCCESS
}
