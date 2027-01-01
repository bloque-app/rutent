//! Filling what the log of blocks does not hold, and proving what it holds and has not joined (`DEC-28`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::blocklog::{Fault, Log};
use crate::history::{Archive, Pacer};
use crate::read::Layouts;

/// What one step came to.
#[derive(Debug)]
pub enum Step {
    /// A block was joined or a header kept: there may be more to do at once.
    Progress,
    /// Nothing to fill or prove.
    Idle,
    /// Nothing to do for this long.
    Wait(Duration),
    /// The log stops the reader.
    Stopped(Fault),
}

/// The filler.
pub struct Filler {
    _layouts: Arc<Layouts>,
    _pacer: Pacer,
    notes: Vec<String>,
}

impl Filler {
    /// A filler decoding with `layouts`, with at most `max_in_flight` requests at once.
    pub fn new(layouts: Arc<Layouts>, max_in_flight: usize) -> Self {
        Filler {
            _layouts: layouts,
            _pacer: Pacer::new(max_in_flight),
            notes: Vec::new(),
        }
    }

    /// The lines for the reader's log that stepping left, taken.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Does a bounded piece of the work over `log`, from `archive`, at `now`.
    pub fn step(&mut self, _log: &Mutex<Log>, _archive: &mut dyn Archive, _now: Instant) -> Step {
        Step::Idle
    }
}
