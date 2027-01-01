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
    /// When it arrived.
    pub at: Instant,
}

/// A source of old blocks.
pub trait Archive {
    /// Starts a call, whose reply [`Archive::next`] gives under `id`.
    fn send(&mut self, id: usize, call: &Call);
    /// The next reply of the calls in flight, whichever comes first, waiting for it. `None` with none in flight.
    fn next(&mut self) -> Option<(usize, Reply)>;
    /// Makes the calls, all at once, and gives the replies there are, in the calls' order.
    fn request(&mut self, calls: &[Call]) -> Vec<Reply> {
        for (id, call) in calls.iter().enumerate() {
            self.send(id, call);
        }
        let mut replies = vec![None; calls.len()];
        while let Some((id, reply)) = self.next() {
            if let Some(slot) = replies.get_mut(id) {
                *slot = Some(reply);
            }
        }
        replies.into_iter().flatten().collect()
    }
    /// How many sources there are to turn to.
    fn sources(&self) -> usize {
        1
    }
    /// Turns to another source.
    fn distrust(&mut self) {}
}

/// An answer slower than this counts towards dropping to one request at a time.
const SLOW: Duration = Duration::from_secs(1);
/// An answer faster than this counts towards allowing one more.
const FAST: Duration = Duration::from_millis(500);
/// Slow answers in a row that drop the requests in flight to one.
const SLOW_IN_A_ROW: u32 = 5;
/// Fast answers for each request more in flight.
const FAST_PER_STEP: u32 = 20;
/// How long the source is left alone once it is slow.
const PAUSE: Duration = Duration::from_secs(30);

/// How many requests are in flight. Other readers share an archive source, so slow answers drop it to one at a time,
/// with a pause, and it climbs back one step at a time.
#[derive(Debug, Clone)]
pub struct Pacer {
    max: usize,
    limit: usize,
    slow: u32,
    fast: u32,
    paused_until: Option<Instant>,
}

impl Pacer {
    /// At most `max` in flight, [`MAX_IN_FLIGHT`] at most.
    pub fn new(max: usize) -> Self {
        let max = max.clamp(1, MAX_IN_FLIGHT);
        Pacer {
            max,
            limit: max,
            slow: 0,
            fast: 0,
            paused_until: None,
        }
    }

    /// The requests that may be in flight now.
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Sends nothing for [`PAUSE`] from `now`: the host or a slow source asks for a wait.
    pub fn wait(&mut self, now: Instant) {
        self.paused_until = self.paused_until.max(Some(now + PAUSE));
    }

    /// Takes the time one good answer took, the answer having come at `now`.
    pub fn record(&mut self, took: Duration, now: Instant) {
        if took > SLOW {
            self.fast = 0;
            self.slow += 1;
            if self.slow >= SLOW_IN_A_ROW {
                self.slow = 0;
                self.limit = 1;
                self.wait(now);
            }
            return;
        }
        self.slow = 0;
        if took >= FAST {
            self.fast = 0;
            return;
        }
        self.fast += 1;
        if self.fast >= FAST_PER_STEP {
            self.fast = 0;
            self.limit = (self.limit + 1).min(self.max);
        }
    }

    /// Takes the time a call that failed took. One that ran slow, as a timeout does, counts as a slow answer; a fast
    /// refusal counts neither way.
    pub fn failed(&mut self, took: Duration, now: Instant) {
        if took > SLOW {
            self.record(took, now);
        }
    }

    /// How much longer the source is left alone.
    pub fn paused(&self, now: Instant) -> Option<Duration> {
        self.paused_until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }
}
