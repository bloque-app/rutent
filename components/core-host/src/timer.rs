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
//! - **A tick that hangs.** A tick's length is known only once it returns, so a tick stuck in a job would raise nothing
//!   by that alone. The running tick's start is kept where another thread reads it ([`Timer::running`], a
//!   [`RunningTick`]): the binary's watchdog ([`watch`]) raises the late signal for a tick still running past its bound,
//!   once, and `T-033-02`'s exporter reads the same (the row reviewer's L1 on #385).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rutent_contracts::router_api::Id;
use rutent_core_orch::schedule::{Cadences, Job, Round};
use rutent_core_orch::segments::Ran;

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
/// the tick's: the check raises it to the operator itself, and reads it again on its own cadence. Nor is a job's
/// outcome for one order or segment (a status question not put, a part the watch couldn't time, a stuck move's report
/// not taken, an executed price unreported): each is that order's, which its own job records and tries again, and the
/// job itself ran; a job that stopped is one that reports why it stopped as a whole.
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

/// The prefix of every grading line the core host writes ([`Grading::line`]): what an operator greps the journal for.
pub const GRADING_PREFIX: &str = "rutent-core-host: grading ";

/// What a grading line is about: a status question's answer (`by=status`), the segment's evidence from its run
/// (`by=evidence`), or the confirmation of a failed segment's reversal (`by=reversal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GradedBy {
    /// Its own provider's answer to Core's status question (#634): what it came to, settled or why not.
    StatusAnswer,
    /// Its result's evidence, graded on its run: why it doesn't settle yet.
    Evidence,
    /// The confirmation Core asked of a failed segment's reversal (`REQ-ORD-3`, `T-020-60` (6)): completed, or why
    /// not, as a reversal back into a held public node waits on its network's record of the movement back.
    Reversal,
}

impl GradedBy {
    /// Its `by=` token.
    pub fn token(self) -> &'static str {
        match self {
            GradedBy::StatusAnswer => "status",
            GradedBy::Evidence => "evidence",
            GradedBy::Reversal => "reversal",
        }
    }
}

/// One segment's grading outcome in a round, as the operator greps it ([`gradings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grading {
    /// The order.
    pub order: String,
    /// The segment.
    pub segment: String,
    /// What was graded.
    pub by: GradedBy,
    /// What it came to, in stable tokens, with the network and route asset its reason names.
    pub outcome: rutent_core_orch::segments::GradingOutcome,
}

impl Grading {
    /// The line the host writes for it, one stable prefix ([`GRADING_PREFIX`]) and `key=value` fields, in this order:
    ///
    /// `rutent-core-host: grading order=<id> segment=<id> network=<id|-> asset=<route asset id|->
    /// by=<status|evidence|reversal> outcome=<settled|waits|below_floor|not_settled|unrecorded> reason=<token>[ why=<token>]`
    ///
    /// `reader_unreadable` names the network whose reader was asked, and ends the line with `why=`, as
    /// [`rutent_core_orch::closing::Unreadable::token`] spells it (`not_listed`, `not_started`, `unreachable`, …).
    /// `network` and `asset` are `-` where the reason names neither. The reasons: `settled`; for `waits`,
    /// `no_spelling` (the network's listing spells no such asset, `network` and `asset` filled in), and for a status
    /// answer or evidence `reader_unreadable`, `no_public_record`, `movement_shared`, `no_source_account`,
    /// `result_unreadable` or `evidence_refused`, for a reversal `reader_unreadable`, `not_returned`, `not_final`, `reading_not_kept`,
    /// `unanswered` or `unasked`; `below_floor`; for `not_settled`, a status answer's `stuck`, `not_settled` or
    /// `not_counted`, a reversal confirmation's reason in snake case
    /// ([`rutent_core_orch::segments::GradingOutcome::of_not_counted`]); `unrecorded`. Every value is an identifier or a
    /// token, with no space, `=` or line break: Core holds a route asset id to an identifier before it looks its
    /// spelling up.
    pub fn line(&self) -> String {
        format!("{GRADING_PREFIX}{}", self.fields())
    }

    /// The line's fields, after its prefix.
    fn fields(&self) -> String {
        let dash = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".to_owned());
        format!(
            "order={} segment={} network={} asset={} by={} outcome={} reason={}{}",
            self.order,
            self.segment,
            dash(&self.outcome.network),
            dash(&self.outcome.asset),
            self.by.token(),
            self.outcome.outcome,
            self.outcome.reason,
            self.outcome
                .why
                .map(|why| format!(" why={why}"))
                .unwrap_or_default()
        )
    }
}

/// The prefix of the line the core host writes for a reversal closed by its part's resolution ([`Closure::line`]).
pub const CLOSURE_PREFIX: &str = "rutent-core-host: reversal closed by resolution, unpaid ";

/// A failed segment's reversal Core closed because its part's stuck resolution moved all the value: it is asked and
/// confirmed no more, and the part's `stuck_resolved` entry in the log is the closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closure {
    /// The order.
    pub order: String,
    /// The failed segment whose reversal was owed.
    pub segment: String,
    /// The `stuck_resolved` entry's place in the log: the log's name and the entry's index.
    pub entry: String,
}

impl Closure {
    /// The line the host writes for it: [`CLOSURE_PREFIX`] and `order=<id> segment=<id> entry=<log>/<index>`.
    pub fn line(&self) -> String {
        format!(
            "{CLOSURE_PREFIX}order={} segment={} entry={}",
            self.order, self.segment, self.entry
        )
    }
}

/// The prefix of the line the core host writes for a hand-on the mover refused because the linked order's ends differ
/// ([`HandOnRefused::line`]).
pub const HAND_ON_REFUSED_PREFIX: &str =
    "rutent-core-host: hand-on refused, the linked order's ends differ ";

/// A hand-on of a stuck part the mover refused before the holding account was asked anything: the linked order does not
/// keep the stuck order's ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOnRefused {
    /// The stuck order.
    pub order: String,
    /// Its part.
    pub part: String,
    /// The linked order.
    pub linked: String,
    /// How its ends differ: [`rutent_core_orch::hand_on::EndsDiffer::token`].
    pub reason: String,
}

impl HandOnRefused {
    /// The line the host writes for it: [`HAND_ON_REFUSED_PREFIX`] and
    /// `order=<id> part=<id> linked=<id> reason=<token>`.
    pub fn line(&self) -> String {
        format!(
            "{HAND_ON_REFUSED_PREFIX}order={} part={} linked={} reason={}",
            self.order, self.part, self.linked, self.reason
        )
    }
}

/// Every hand-on `round` names as refused for its ends.
pub fn hand_on_refusals(round: &Round) -> Vec<HandOnRefused> {
    round
        .runs
        .hand_on_refused
        .iter()
        .map(|refusal| HandOnRefused {
            order: refusal.order.as_str().to_owned(),
            part: refusal.part.as_str().to_owned(),
            linked: refusal.linked.as_str().to_owned(),
            reason: refusal.reason.token().to_owned(),
        })
        .collect()
}

/// Every reversal of `round` closed by its part's resolution, as the schedule's read of the tick names it
/// ([`rutent_core_orch::schedule::ReversalRan::closed_by_resolution`]).
pub fn closures(round: &Round) -> Vec<Closure> {
    let mut found = Vec::new();
    for part in &round.runs.parts {
        for reversal in &part.reversed {
            if let Some(entry) = reversal.closed_by_resolution() {
                found.push(Closure {
                    order: part.order.as_str().to_owned(),
                    segment: reversal.segment.as_str().to_owned(),
                    entry: format!("{}/{}", entry.log.as_str(), u64::from(entry.index)),
                });
            }
        }
    }
    found
}

/// The prefix of the line the core host writes when the route guard refused a part before a segment was handed over
/// ([`Refusal::line`]).
pub const ROUTE_REFUSED_PREFIX: &str =
    "rutent-core-host: ALERT route guard refused a part, nothing handed over ";

/// A part the route guard refused before one of its segments was handed over: Core recorded its refusal as no route
/// right now and hands nothing over, each tick, until the guard passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The order.
    pub order: String,
    /// The part.
    pub part: String,
    /// The place of the segment the guard refused, where the reason names one.
    pub place: Option<usize>,
    /// The typed reason's name, and nothing else of it.
    pub reason: &'static str,
}

impl Refusal {
    /// The line the host writes for it: [`ROUTE_REFUSED_PREFIX`] and `order=<id> part=<id> place=<n> reason=<name>`.
    pub fn line(&self) -> String {
        let place = self.place.map_or_else(|| "-".to_owned(), |p| p.to_string());
        format!(
            "{ROUTE_REFUSED_PREFIX}order={} part={} place={place} reason={}",
            self.order, self.part, self.reason
        )
    }
}

/// Every part of `round` the route guard refused, as the schedule's read of the tick names it
/// ([`rutent_core_orch::schedule::PartRan::ran`]): the reason's name and place, and nothing else of it.
pub fn refusals(round: &Round) -> Vec<Refusal> {
    round
        .runs
        .parts
        .iter()
        .filter_map(|part| match &part.ran {
            Some(Ok(Ran::Refused { refused, .. })) => Some(Refusal {
                order: part.order.as_str().to_owned(),
                part: part.part.as_str().to_owned(),
                place: refused.reason.place(),
                reason: refused.reason.name(),
            }),
            _ => None,
        })
        .collect()
}

/// The prefix of the line the core host writes when an order's destination, confirmed again before its last segment, no
/// longer resolves ([`DestinationRefusal::line`]).
pub const DESTINATION_REFUSED_PREFIX: &str = "rutent-core-host: ALERT destination refused before the last segment, nothing handed over, the order holds ";

/// An order held for want of a destination that resolves (written once per order, whichever of its parts stopped): nothing was handed over, and the value stays where it rests
/// until the customer or the operator acts (`REQ-ORD-24`, `REQ-ORD-43`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationRefusal {
    /// The order.
    pub order: String,
    /// The part.
    pub part: String,
}

impl DestinationRefusal {
    /// The line the host writes for it: [`DESTINATION_REFUSED_PREFIX`] and `order=<id> part=<id>`.
    pub fn line(&self) -> String {
        format!(
            "{DESTINATION_REFUSED_PREFIX}order={} part={}",
            self.order, self.part
        )
    }
}

/// Every part of `round` held back because its order's destination didn't resolve.
pub fn destination_refusals(round: &Round) -> Vec<DestinationRefusal> {
    let mut found: Vec<DestinationRefusal> = Vec::new();
    for part in &round.runs.parts {
        if part.held_back == Some(rutent_core_orch::segments::Confirmation::Refused)
            && !found.iter().any(|f| f.order == part.order.as_str())
        {
            found.push(DestinationRefusal {
                order: part.order.as_str().to_owned(),
                part: part.part.as_str().to_owned(),
            });
        }
    }
    found
}

/// The prefix of the line the core host writes when a segment waits to begin because its provider's releases are held until
/// the operator confirms them ([`ReleaseWait::line`]).
pub const RELEASE_WAIT_PREFIX: &str = "rutent-core-host: waiting ";

/// A segment left unbegun while its provider's releases are held (`confirm_releases`, `T-013-11`): nothing of it is
/// recorded, and it begins on a tick after the operator confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseWait {
    /// The order.
    pub order: String,
    /// The segment.
    pub segment: String,
    /// The provider whose releases are held.
    pub provider: String,
}

impl ReleaseWait {
    /// The line the host writes for it: [`RELEASE_WAIT_PREFIX`] and `order=<id> segment=<id> provider=<id>`, with why.
    pub fn line(&self) -> String {
        format!(
            "{RELEASE_WAIT_PREFIX}order={} segment={} provider={} releases held until the operator confirms them",
            self.order, self.segment, self.provider
        )
    }
}

/// Every segment of `round` waiting for its provider's releases to be confirmed.
pub fn release_waits(round: &Round) -> Vec<ReleaseWait> {
    round
        .runs
        .parts
        .iter()
        .filter_map(|part| {
            let (segment, provider) = part.waiting_on_release.as_ref()?;
            Some(ReleaseWait {
                order: part.order.as_str().to_owned(),
                segment: segment.as_str().to_owned(),
                provider: provider.as_str().to_owned(),
            })
        })
        .collect()
}

/// Every grading outcome of `round`, per segment, where the operator reads it (the engineer's ruling on the status
/// answers' silent waits): each status question's answer that said the move settled, what it came to (settled, or
/// why not), whether the schedule or a part's run asked it; and each segment whose result counted but whose evidence
/// doesn't settle it yet, with its reason (a reader unreadable, an asset its network's listing doesn't spell, no public
/// record); and each failed segment's reversal Core asked a confirmation of, completed or why not (a network listing
/// that spells no such asset, a movement back not read yet). None is an error of the tick's ([`errors`]): each is its
/// segment's, graded again on its own cadence.
pub fn gradings(round: &Round) -> Vec<Grading> {
    let mut found = Vec::new();
    let asked = round
        .statuses
        .iter()
        .chain(round.runs.parts.iter().flat_map(|part| part.asked.iter()));
    for tried in asked {
        if let Some(graded) = &tried.graded {
            found.push(Grading {
                order: tried.unknown.order.as_str().to_owned(),
                segment: tried.unknown.segment.as_str().to_owned(),
                by: GradedBy::StatusAnswer,
                outcome: graded.clone(),
            });
        }
    }
    for part in &round.runs.parts {
        let Some(Ok(rutent_core_orch::segments::Ran::Segments(accounted))) = &part.ran else {
            continue;
        };
        for one in accounted {
            if let rutent_core_orch::segments::SegmentOutcome::AwaitsEvidence(short) = &one.outcome
            {
                found.push(Grading {
                    order: part.order.as_str().to_owned(),
                    segment: one.segment.as_str().to_owned(),
                    by: GradedBy::Evidence,
                    outcome: rutent_core_orch::segments::GradingOutcome::of_short(short),
                });
            }
        }
    }
    for part in &round.runs.parts {
        for reversal in &part.reversed {
            let outcome = if reversal.completed() {
                rutent_core_orch::segments::GradingOutcome::settled()
            } else if let Some(Ok(rutent_core_orch::reversal::Confirmation::NotCompleted {
                why,
                ..
            })) = &reversal.confirmed
            {
                rutent_core_orch::segments::GradingOutcome::of_not_counted(why)
            } else {
                continue;
            };
            found.push(Grading {
                order: part.order.as_str().to_owned(),
                segment: reversal.segment.as_str().to_owned(),
                by: GradedBy::Reversal,
                outcome,
            });
        }
    }
    found
}

/// Segments, each by its order.
type OrderSegments<'a> = Vec<(&'a Id, &'a Id)>;

/// The segments of `round` whose grading lines the timer no longer keeps (finding 4 of #639's clean review): each of an
/// order closed or whose wait ended, each declared stuck in this round, and each whose evidence came to something else
/// than a wait. A settled line is never kept ([`Timer::turn`]). A segment declared stuck may still be graded: what it
/// carried out is graded while its part is stuck, and a later wait is written and kept anew.
fn done_with(round: &Round) -> (Vec<&Id>, OrderSegments<'_>, OrderSegments<'_>) {
    let orders = round.closed.iter().chain(&round.ended).collect();
    let stuck = round
        .watched
        .iter()
        .filter_map(|watched| match &watched.found {
            Ok(rutent_core_orch::stuck::Watch::Stuck(called)) => {
                Some((&called.order, &called.segment))
            }
            _ => None,
        })
        .collect();
    let moved_on = round
        .runs
        .parts
        .iter()
        .filter_map(|part| match &part.ran {
            Some(Ok(rutent_core_orch::segments::Ran::Segments(accounted))) => {
                Some((part, accounted))
            }
            _ => None,
        })
        .flat_map(|(part, accounted)| {
            accounted
                .iter()
                .filter(|one| {
                    !matches!(
                        one.outcome,
                        rutent_core_orch::segments::SegmentOutcome::AwaitsEvidence(_)
                    )
                })
                .map(move |one| (&part.order, &one.segment))
        })
        .collect();
    (orders, stuck, moved_on)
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
    /// The grading outcomes it wrote ([`gradings`]): each segment's whose outcome is new, or changed since the timer
    /// last wrote it, so a wait that repeats each tick is written once per reason.
    pub gradings: Vec<Grading>,
    /// The reversals closed by their resolution it wrote a line for ([`closures`]): each once, never again while its
    /// order is open.
    pub closures: Vec<Closure>,
    /// The parts the route guard refused it wrote a line for ([`refusals`]): each once per reason, never again while
    /// the reason stands.
    pub refusals: Vec<Refusal>,
    /// The hand-ons the mover refused for their ends that it wrote a line for ([`hand_on_refusals`]), one line each.
    pub hand_on_refusals: Vec<HandOnRefused>,
    /// The orders whose destination, confirmed again before their last segment, didn't resolve, that it wrote a line
    /// for ([`destination_refusals`]): each once, while the order holds.
    pub destination_refusals: Vec<DestinationRefusal>,
    /// The segments waiting on their provider's held releases that it wrote a line for ([`release_waits`]): each once,
    /// while it waits.
    pub release_waits: Vec<ReleaseWait>,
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
    running: RunningTick,
    /// The last grading line written for each segment, by what was graded ([`gradings`]): only while the segment may
    /// still be graded, never once it settled or its order closed or ended. One is dropped when its segment is declared
    /// stuck, and kept anew if the segment is graded again.
    told: BTreeMap<(String, String, GradedBy), String>,
    /// The reversals a closure line was written for, by order and segment, while the order is open: written once.
    closed: std::collections::BTreeSet<(String, String)>,
    /// The parts the route guard refused that the host wrote a line for: the order, the part and the reason's name.
    route_refused: std::collections::BTreeSet<(String, String, &'static str)>,
    /// The orders held for a refused destination a line was written for, by order and part, while they hold.
    destination_refused: std::collections::BTreeSet<String>,
    release_waiting: std::collections::BTreeSet<(String, String)>,
    /// The hand-on refusals a line was written for, by order and reason, while the order is open: written once per run
    /// of the host, so the guard inside the hand-on, which refuses again each tick, is not told each time.
    refused: std::collections::BTreeSet<(String, String)>,
}

/// The tick running now, if one is, read from any thread: what tells a tick that hangs (`T-033-02`'s exporter and the
/// binary's watchdog read it). A clone reads the same timer.
#[derive(Debug, Clone)]
pub struct RunningTick {
    /// The instant the timer counts from.
    origin: Instant,
    /// The running tick's start, in milliseconds after `origin` and one more, so that zero is no tick running.
    started: Arc<AtomicU64>,
    /// The start of the last tick the watchdog raised the late signal for, in the same count.
    raised: Arc<AtomicU64>,
    /// The bound a tick is late past.
    bound: Duration,
}

impl RunningTick {
    fn new(bound: Duration) -> Self {
        Self {
            origin: Instant::now(),
            started: Arc::new(AtomicU64::new(0)),
            raised: Arc::new(AtomicU64::new(0)),
            bound,
        }
    }

    fn begin(&self, at: Instant) {
        let millis = u64::try_from(at.saturating_duration_since(self.origin).as_millis())
            .unwrap_or(u64::MAX - 1);
        self.started.store(millis + 1, Ordering::SeqCst);
    }

    fn end(&self) {
        self.started.store(0, Ordering::SeqCst);
    }

    /// How long the tick running now has run at `now`, if one is running.
    pub fn running_for(&self, now: Instant) -> Option<Duration> {
        match self.started.load(Ordering::SeqCst) {
            0 => None,
            started => {
                let at = self.origin + Duration::from_millis(started - 1);
                Some(now.saturating_duration_since(at))
            }
        }
    }

    /// Whether the tick running now has run longer than its bound at `now`.
    pub fn past_bound(&self, now: Instant) -> bool {
        self.running_for(now).is_some_and(|ran| ran > self.bound)
    }

    /// Raises the late signal for the tick running now where it has run past its bound at `now`, once for that tick:
    /// whether it raised it now.
    pub fn signal_if_past_bound(&self, now: Instant) -> bool {
        let started = self.started.load(Ordering::SeqCst);
        if started == 0
            || !self.past_bound(now)
            || self.raised.swap(started, Ordering::SeqCst) == started
        {
            return false;
        }
        eprintln!(
            "rutent-core-host: signal: the tick running now has run {:?}, past its bound of {:?}",
            self.running_for(now).unwrap_or_default(),
            self.bound
        );
        true
    }
}

/// The binary's watchdog: every `every`, raises the late signal for a tick still running past its bound, once for
/// each such tick. It runs as long as the process does.
pub fn watch(running: RunningTick, every: Duration) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(every);
            running.signal_if_past_bound(Instant::now());
        }
    })
}

impl Timer {
    /// The timer `tick` sets; its first tick is due at once.
    pub fn new(tick: &Tick) -> Self {
        let period = Duration::from_millis(tick.period_ms);
        let late_after = period.saturating_mul(tick.late_after_periods);
        Self {
            period,
            late_after,
            running: RunningTick::new(late_after),
            failures_bound: tick.failures_in_a_row,
            next: None,
            ticks: 0,
            failures: 0,
            last: None,
            signals: Signals::default(),
            told: BTreeMap::new(),
            closed: std::collections::BTreeSet::new(),
            route_refused: std::collections::BTreeSet::new(),
            destination_refused: std::collections::BTreeSet::new(),
            release_waiting: std::collections::BTreeSet::new(),
            refused: std::collections::BTreeSet::new(),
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
        self.running.begin(started);
        let round = body();
        self.running.end();
        let ended = Instant::now();
        let length = ended.saturating_duration_since(started);
        self.next = Some((started + self.period).max(ended));
        self.ticks += 1;
        let errors = errors(&round);
        for error in &errors {
            eprintln!("rutent-core-host: tick {}: {error}", self.ticks);
        }
        // Each segment's grading outcome, where it is new or changed: never a silent wait, and no flood of the same one.
        let mut told = Vec::new();
        for graded in gradings(&round) {
            let key = (graded.order.clone(), graded.segment.clone(), graded.by);
            let line = graded.line();
            if self.told.get(&key) != Some(&line) {
                eprintln!("{line}");
                // A settlement is the segment's last grading: nothing of it is kept (finding 4 of #639's review).
                if graded.outcome.outcome == "settled" {
                    let (order, segment) = (&graded.order, &graded.segment);
                    self.told
                        .retain(|(o, s, _), _| !(o == order && s == segment));
                } else {
                    self.told.insert(key, line);
                }
                told.push(graded);
            }
        }
        // A report a second actor is to confirm, resting on a refusal, is written with its warning: a report is taken
        // once, so this is too.
        for report in &round.reported {
            if let (Ok(version), Some(warning)) = (&report.taken, report.warning) {
                eprintln!(
                    "rutent-core-host: report version {version} of segment {} of order {} awaits confirmation (warning: {warning})",
                    report.unknown.segment.as_str(),
                    report.unknown.order.as_str()
                );
            }
        }
        // A reversal closed by its resolution is written once, while its order is open.
        let mut closed = Vec::new();
        for closure in closures(&round) {
            if self
                .closed
                .insert((closure.order.clone(), closure.segment.clone()))
            {
                eprintln!("{}", closure.line());
                closed.push(closure);
            }
        }
        // A part the route guard refused is written once per reason. One that goes through the guard again, or whose
        // order is done, is forgotten, so a later refusal is a new episode and is written. The set is the host's for
        // its run, so a restart writes the lines again.
        let seen = refusals(&round);
        self.route_refused.retain(|(order, part, _)| {
            seen.iter().any(|r| (&r.order, &r.part) == (order, part))
                || !round
                    .runs
                    .parts
                    .iter()
                    .any(|p| p.order.as_str() == order && p.part.as_str() == part)
        });
        let mut route_lines = Vec::new();
        for refusal in seen {
            if self.route_refused.insert((
                refusal.order.clone(),
                refusal.part.clone(),
                refusal.reason,
            )) {
                eprintln!("{}", refusal.line());
                route_lines.push(refusal);
            }
        }
        // An order held for a destination that no longer resolves is written once while it holds; one that no longer
        // holds is forgotten, so a later refusal is written again.
        let held = destination_refusals(&round);
        self.destination_refused
            .retain(|order| held.iter().any(|h| &h.order == order));
        let mut destination_lines = Vec::new();
        for refusal in held {
            if self.destination_refused.insert(refusal.order.clone()) {
                eprintln!("{}", refusal.line());
                destination_lines.push(refusal);
            }
        }
        // A segment waiting for its provider's releases to be confirmed is written once while it waits; one that no
        // longer waits is forgotten, so a later wait is written again.
        let waiting = release_waits(&round);
        self.release_waiting.retain(|(order, segment)| {
            waiting
                .iter()
                .any(|w| &w.order == order && &w.segment == segment)
        });
        let mut release_lines = Vec::new();
        for wait in waiting {
            if self
                .release_waiting
                .insert((wait.order.clone(), wait.segment.clone()))
            {
                eprintln!("{}", wait.line());
                release_lines.push(wait);
            }
        }
        // A hand-on the mover refused for its ends is written once for each refusal it names.
        let mut refused = Vec::new();
        for refusal in hand_on_refusals(&round) {
            if self
                .refused
                .insert((refusal.order.clone(), refusal.reason.clone()))
            {
                eprintln!("{}", refusal.line());
                refused.push(refusal);
            }
        }
        let (orders, stuck, moved_on) = done_with(&round);
        self.route_refused
            .retain(|(order, _, _)| !orders.iter().any(|o| o.as_str() == order));
        self.closed
            .retain(|(order, _)| !orders.iter().any(|o| o.as_str() == order));
        self.refused
            .retain(|(order, _)| !orders.iter().any(|o| o.as_str() == order));
        self.told.retain(|(order, segment, by), _| {
            !orders.iter().any(|o| o.as_str() == order)
                && !stuck
                    .iter()
                    .any(|(o, s)| o.as_str() == order && s.as_str() == segment)
                && !(*by == GradedBy::Evidence
                    && moved_on
                        .iter()
                        .any(|(o, s)| o.as_str() == order && s.as_str() == segment))
        });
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
            gradings: told,
            closures: closed,
            refusals: route_lines,
            hand_on_refusals: refused,
            destination_refusals: destination_lines,
            release_waits: release_lines,
        })
    }

    /// The period.
    pub fn period(&self) -> Duration {
        self.period
    }

    /// The length past which a tick is late.
    pub fn late_after(&self) -> Duration {
        self.late_after
    }

    /// How many ticks have run.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// The last tick, once one has run.
    pub fn last(&self) -> Option<&Ticked> {
        self.last.as_ref()
    }

    /// How many segments' grading lines the timer keeps, to write each again only when it changes: each segment that
    /// may still be graded, by what was graded, and none that settled or whose order closed or ended. A segment declared
    /// stuck is dropped, and counted again if it is graded again.
    pub fn graded_kept(&self) -> usize {
        self.told.len()
    }

    /// The signals raised now.
    pub fn signals(&self) -> &Signals {
        &self.signals
    }

    /// The tick running now, to read from another thread while this timer runs it.
    pub fn running(&self) -> RunningTick {
        self.running.clone()
    }

    /// Whether a tick running now has run longer than its bound at `now`.
    pub fn running_past_bound(&self, now: Instant) -> bool {
        self.running.past_bound(now)
    }
}

/// Answers the calls already queued on `asked`, none waited for, for up to `within`: the gap between two ticks. A flood
/// of calls takes no more than one period of it, so the next tick still starts.
///
/// What this bounds: a call is answered within one tick plus one gap of its arrival, since Core runs on one thread and
/// a call waits for the tick running when it arrives. That meets the answer bound only while a tick stays under it:
/// a tick longer than the answer bound still leaves a call that arrived just after it began unanswered in time. What
/// keeps a tick under the bound is its own cost, not this loop.
fn serve_queued(host: &mut CoreHost, asked: &Receiver<Asked>, within: Duration) {
    let until = Instant::now() + within;
    while Instant::now() < until {
        let Ok(call) = asked.try_recv() else { return };
        let (status, body) = host.answer(&call.login, &call.request.call, &call.request.body);
        call.answer(status, body);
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
            host.publish_metrics(timer, Instant::now());
            // The calls that queued while the tick ran are answered before the next tick may start, even where that
            // tick is already due: a tick that runs past its period is due again the moment it returns, and a loop
            // that went straight on to it would run ticks back to back and serve no call at all.
            serve_queued(host, asked, timer.period());
            // Likewise the backup and the cold sweep, each once if due: under a persistent overrun the branches
            // below are never reached, and they would starve as the calls did. Each is one pass, so the next tick
            // still follows.
            if host.backup_due(Instant::now()) {
                let _ = host.back_up();
            }
            if host.cold_sweep_due(Instant::now()) {
                let _ = host.sweep_cold();
            }
            continue;
        }
        // The state machine's backup, on this thread, between calls (`T-030-06`).
        if host.backup_due(now) {
            // A failure is written by the host; one that stopped it ends the loop below, as a store's does.
            let _ = host.back_up();
            continue;
        }
        if host.cold_sweep_due(now) {
            // A failure is written by the host, and the next sweep is due a period on.
            let _ = host.sweep_cold();
            continue;
        }
        let wait = host.backup_wait(now).min(timer.wait(now));
        match asked.recv_timeout(wait.min(LISTEN)) {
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
