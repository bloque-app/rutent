//! Core's schedule on a timer (`T-030-04`, `T-020-48`): the core host is the one caller of [`CoreHost::tick`] in
//! production, and nothing outside it calls Core's schedule.
//!
//! - **Cadence.** The timer fires every period, a setting ([`crate::settings::Tick`], [`PERIOD`] in the example file).
//!   Each job keeps its own cadence, the operator's decided setting (`T-020-49`): a tick runs what is due by Core's
//!   clock and records, so the period bounds only how late a due job can start. A period of zero, or longer than the
//!   shortest cadence above zero of Core's jobs, is refused at start-up ([`check`]); a cadence of zero is every tick,
//!   which no period is longer than. A live cadence shorter than the period is refused as it is set (the milestone
//!   reviewer's ruling on `T-030-04`), so a setting taken live never keeps the next restart from starting.
//! - **One at a time.** The timer runs on the thread that holds Core, between the calls the transport hands it
//!   ([`serve`]), so two ticks never run at once, nor a tick and a call. A tick that runs past its period delays the
//!   next, which then runs once, at once: the timer keeps one next time, never a count of the ticks it missed, so
//!   there is no burst.
//! - **Missed ticks.** Ticks missed while the host was down are not replayed one by one. The first tick runs as
//!   [`serve`] starts, after Core reopened on its log (`T-030-01`), and Core's reopened schedule runs every job once on
//!   it: a restart forgets when each job last ran, so each overdue job runs once (`T-020-63`).
//! - **Late ticks.** A tick that runs longer than its bound ([`LATE_AFTER_PERIODS`] periods in the example file) raises
//!   a signal, until a tick runs within it. A tick's errors (a job that reported why it stopped) are logged and the next
//!   tick runs; failures in a row past their bound ([`FAILURES_IN_A_ROW`] in the example file) raise a signal, until a
//!   tick succeeds. Nothing stops the timer but the host's own stop. The signals are kept for `T-033-02` to export
//!   ([`Timer::signals`], [`Timer::last`]) and written to the standard error once, when each is raised.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rutent_core_orch::schedule::{Cadences, Job, Round};

use crate::CoreHost;
use crate::settings::Tick;
use crate::transport::{Asked, Served};

/// How often the timer fires in the example file: every second.
pub const PERIOD: Duration = Duration::from_secs(1);

/// How many periods a tick may run, in the example file, before it raises a signal.
pub const LATE_AFTER_PERIODS: u32 = 10;

/// How many ticks may fail in a row, in the example file, before the next failure raises a signal.
pub const FAILURES_IN_A_ROW: u32 = 3;

/// The longest the thread that holds Core waits for a call before it looks at the timer and the host again.
const LISTEN: Duration = Duration::from_millis(50);

/// Why the timer's settings are refused at start-up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickRefused {
    /// A period of zero.
    ZeroPeriod,
    /// A bound of zero periods: every tick would be late.
    ZeroLateBound,
    /// A period longer than the shortest cadence above zero of Core's jobs, which would start that job late on every
    /// run.
    LongerThanCadence {
        /// The period, in milliseconds.
        period_ms: u64,
        /// The job with the shortest cadence above zero.
        job: &'static str,
        /// Its cadence, in seconds.
        cadence_seconds: u64,
    },
}

/// The shortest cadence above zero of Core's jobs, and its job: what the timer's period may not be longer than. A
/// cadence of zero is every tick, which no period is longer than.
pub fn shortest_cadence(cadences: &Cadences) -> Option<(Job, u64)> {
    Job::ALL
        .into_iter()
        .map(|job| (job, cadences.of(job)))
        .filter(|(_, seconds)| *seconds > 0)
        .min_by_key(|(_, seconds)| *seconds)
}

/// Holds the timer's settings to Core's cadences.
///
/// # Errors
///
/// A period of zero or longer than the shortest cadence above zero of Core's jobs, or a bound of zero periods.
pub fn check(tick: &Tick, cadences: &Cadences) -> Result<(), TickRefused> {
    if tick.period_ms == 0 {
        return Err(TickRefused::ZeroPeriod);
    }
    if tick.late_after_periods == 0 {
        return Err(TickRefused::ZeroLateBound);
    }
    match shortest_cadence(cadences) {
        Some((job, seconds)) if u128::from(seconds) * 1000 < u128::from(tick.period_ms) => {
            Err(TickRefused::LongerThanCadence {
                period_ms: tick.period_ms,
                job: job.name(),
                cadence_seconds: seconds,
            })
        }
        _ => Ok(()),
    }
}

/// What the jobs of `round` reported as why they stopped: a tick's errors. A holding account not read is no error of
/// the tick's: the check raises it to the operator itself, and reads it again on its own cadence.
pub fn errors(round: &Round) -> Vec<String> {
    let mut errors = Vec::new();
    for late in &round.late {
        if let Err(why) = &late.kept {
            errors.push(format!(
                "late_answers: the answer of {} segment {} wasn't kept: {why}",
                late.order, late.segment
            ));
        }
    }
    for (job, outcome) in [
        (Job::WritePairs, &round.pairs),
        (Job::Notify, &round.notified),
        (Job::Checkpoints, &round.checkpoints),
    ] {
        if let Some(Err(why)) = outcome {
            errors.push(format!("{}: {why}", job.name()));
        }
    }
    errors
}

/// One tick, as the timer saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticked {
    /// When it started.
    pub started: Instant,
    /// How late it started after it was due; zero for the first tick, which is due at once.
    pub lag: Duration,
    /// How long it ran.
    pub length: Duration,
    /// Its errors ([`errors`]).
    pub errors: Vec<String>,
}

/// The timer's signals (`T-033-02` exports them).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signals {
    /// The length of the last tick, where it ran longer than its bound; cleared by a tick that runs within it.
    pub late: Option<Duration>,
    /// How many ticks have failed in a row, where they are past their bound; cleared by a tick that succeeds.
    pub failing: Option<u32>,
}

/// The timer that runs Core's schedule.
#[derive(Debug, Clone)]
pub struct Timer {
    period: Duration,
    late_after: Duration,
    failures_bound: u32,
    /// When the next tick is due; `None` until the first, which is due at once.
    next: Option<Instant>,
    ticks: u64,
    failures: u32,
    last: Option<Ticked>,
    signals: Signals,
}

impl Timer {
    /// The timer `tick` sets; its first tick is due at once.
    pub fn new(tick: &Tick) -> Self {
        let period = Duration::from_millis(tick.period_ms);
        Self {
            period,
            late_after: period.saturating_mul(tick.late_after_periods),
            failures_bound: tick.failures_in_a_row,
            next: None,
            ticks: 0,
            failures: 0,
            last: None,
            signals: Signals::default(),
        }
    }

    /// Whether a tick is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    /// How long from `now` until the next tick is due.
    pub fn wait(&self, now: Instant) -> Duration {
        self.next
            .map_or(Duration::ZERO, |next| next.saturating_duration_since(now))
    }

    /// Runs one tick through `body`, and keeps what it came to. The next is due a period after this one started, or
    /// at once if this one ran past that, and once whatever it ran past.
    pub fn turn(&mut self, body: impl FnOnce() -> Round) -> &Ticked {
        let started = Instant::now();
        let lag = self
            .next
            .map_or(Duration::ZERO, |due| started.saturating_duration_since(due));
        let round = body();
        let ended = Instant::now();
        let length = ended.saturating_duration_since(started);
        self.next = Some((started + self.period).max(ended));
        self.ticks += 1;
        let errors = errors(&round);
        for error in &errors {
            eprintln!("rutent-core-host: tick {}: {error}", self.ticks);
        }
        if length > self.late_after {
            if self.signals.late.is_none() {
                eprintln!(
                    "rutent-core-host: signal: tick {} ran {length:?}, past its bound of {:?}",
                    self.ticks, self.late_after
                );
            }
            self.signals.late = Some(length);
        } else {
            self.signals.late = None;
        }
        if errors.is_empty() {
            self.failures = 0;
            self.signals.failing = None;
        } else {
            self.failures = self.failures.saturating_add(1);
            if self.failures > self.failures_bound {
                if self.signals.failing.is_none() {
                    eprintln!(
                        "rutent-core-host: signal: {} ticks failed in a row, past their bound of {}",
                        self.failures, self.failures_bound
                    );
                }
                self.signals.failing = Some(self.failures);
            }
        }
        self.last.insert(Ticked {
            started,
            lag,
            length,
            errors,
        })
    }

    /// The period.
    pub fn period(&self) -> Duration {
        self.period
    }

    /// How many ticks have run.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// The last tick, once one has run.
    pub fn last(&self) -> Option<&Ticked> {
        self.last.as_ref()
    }

    /// The signals raised now.
    pub fn signals(&self) -> &Signals {
        &self.signals
    }
}

/// Answers each call `asked` hands over and runs Core's schedule on `timer`, on the thread that holds `host`, one at a
/// time, until `until` says so, the transport stops, or the host stops. The first tick runs at once.
pub fn serve(
    host: &mut CoreHost,
    asked: &Receiver<Asked>,
    timer: &mut Timer,
    until: impl Fn() -> bool,
) -> Served {
    serve_with(host, asked, timer, until, CoreHost::tick)
}

/// [`serve`], each tick's body `tick`: [`CoreHost::tick`] in production, and in a test that holds a tick long.
pub fn serve_with(
    host: &mut CoreHost,
    asked: &Receiver<Asked>,
    timer: &mut Timer,
    until: impl Fn() -> bool,
    mut tick: impl FnMut(&mut CoreHost) -> Round,
) -> Served {
    loop {
        if let Some(why) = host.stopped() {
            return Served::Stopped(why.to_owned());
        }
        if until() {
            return Served::Ended;
        }
        let now = Instant::now();
        if timer.due(now) {
            timer.turn(|| tick(host));
            continue;
        }
        match asked.recv_timeout(timer.wait(now).min(LISTEN)) {
            Ok(call) => {
                let (status, body) =
                    host.answer(&call.login, &call.request.call, &call.request.body);
                call.answer(status, body);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Served::Ended,
        }
    }
}
