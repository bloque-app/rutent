//! The notices channel's transport in the core host (`T-030-01`'s ports, `F-023`): each sealed notice Core sends is
//! appended, with its receiver, to an outbox file, one JSON line each, synced before the transport says it took it.
//! Delivery from there to each receiver is the operator's (`T-030-03` carries the operator's own channel). A notice
//! the outbox can't take is answered as not taken, and Core keeps it for its retry (`Notices::retry`).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

use rutent_core_orch::notice::{Receiver, Transport};
use serde::Serialize;

/// The outbox.
#[derive(Debug)]
pub struct Outbox {
    file: File,
}

#[derive(Serialize)]
struct Line<'a> {
    to: &'a Receiver,
    notice: &'a str,
}

impl Outbox {
    /// The outbox at `path`, created where there is none, appended to.
    ///
    /// # Errors
    ///
    /// Where the file can't be opened.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self { file })
    }
}

impl Transport for Outbox {
    fn send(&mut self, to: &Receiver, notice: &[u8]) -> bool {
        let Ok(notice) = std::str::from_utf8(notice) else {
            return false;
        };
        let Ok(mut line) = serde_json::to_vec(&Line { to, notice }) else {
            return false;
        };
        line.push(b'\n');
        self.file.write_all(&line).is_ok() && self.file.sync_data().is_ok()
    }
}
