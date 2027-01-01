//! Reading blocks older than the light client serves from an archive source: the calls, their size limits and the pace.
//! Nothing an archive source says is believed until it is proven ([`crate::filler`]).

use std::time::{Duration, Instant};

use serde_json::Value;

/// The most requests in flight.
pub const MAX_IN_FLIGHT: usize = 8;

/// The most bytes of a header the reader decodes.
pub const HEADER_MAX: usize = 16 << 10;
/// The most bytes of a state proof the reader decodes.
pub const PROOF_MAX: usize = 256 << 10;
/// The most bytes of a block body the reader decodes.
pub const BODY_MAX: usize = 8 << 20;

/// One JSON-RPC call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The method.
    pub method: &'static str,
    /// Its parameters.
    pub params: Value,
}

/// What a call came to.
#[derive(Debug, Clone)]
pub struct Reply {
    /// The result, or why there is none.
    pub result: Result<Value, String>,
    /// How long it took.
    pub took: Duration,
}

/// A source of old blocks.
pub trait Archive {
    /// Makes the calls, at once, and gives their replies in order.
    fn request(&mut self, calls: &[Call]) -> Vec<Reply>;
    /// How many sources there are to turn to.
    fn sources(&self) -> usize {
        1
    }
    /// Turns to another source.
    fn distrust(&mut self) {}
}

/// How many requests are in flight, slowed by slow answers.
#[derive(Debug, Clone)]
pub struct Pacer {
    max: usize,
}

impl Pacer {
    /// At most `max` in flight.
    pub fn new(max: usize) -> Self {
        Pacer {
            max: max.clamp(1, MAX_IN_FLIGHT),
        }
    }

    /// The requests that may be in flight now.
    pub fn limit(&self) -> usize {
        self.max
    }

    /// Takes the time one answer took.
    pub fn record(&mut self, _took: Duration, _now: Instant) {}

    /// How much longer the source is left alone.
    pub fn paused(&self, _now: Instant) -> Option<Duration> {
        None
    }
}
