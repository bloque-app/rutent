//! `tick` on a timer (`T-030-04`): the core host started on its settings, Core's schedule run by the host's own timer
//! in the serving loop the binary runs, with no outside caller.

mod support;

use std::cell::{Cell, RefCell};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rutent_core_host::timer::{self, TickRefused, Timer};
use rutent_core_host::transport::{Asked, Served};
use rutent_core_host::{CoreHost, StartRefused};
use rutent_core_orch::schedule::{Job, Round};
use serde_json::{Value, json};
use support::Deployment;

/// A deployment whose timer fires every `period_ms`, a tick late past `late_after_periods` periods, and failures past
/// `failures_in_a_row` in a row a signal.
fn deployment(
    name: &str,
    period_ms: u64,
    late_after_periods: u32,
    failures_in_a_row: u32,
) -> Deployment {
    let mut deployment = Deployment::new(name);
    deployment.settings["tick"] = json!({
        "period_ms": period_ms,
        "late_after_periods": late_after_periods,
        "failures_in_a_row": failures_in_a_row,
    });
    // The checkpoints start ahead: the rig's first one is in the past, so every tick would issue and hand out each hour
    // since, and take seconds, which is the checkpointer's to answer for, not the timer's.
    deployment.settings["checkpoints"]["first"] = json!("2099-01-01T00:00:00Z");
    deployment
}

/// The host started on `deployment`'s settings, and its timer.
fn started(deployment: &Deployment) -> (CoreHost, Timer) {
    let settings = deployment.settings();
    let host = CoreHost::start(&settings).expect("the host starts");
    (host, Timer::new(&settings.tick))
}

/// Runs the serving loop with no caller, each tick's body `tick`, until `until` says so. The sender is held so the loop
/// waits for calls rather than ending.
fn serve(
    host: &mut CoreHost,
    timer: &mut Timer,
    until: impl Fn() -> bool,
    tick: impl FnMut(&mut CoreHost) -> Round,
) {
    let (_calls, asked) = mpsc::channel::<Asked>();
    let served = timer::serve_with(host, &asked, timer, until, tick);
    assert_eq!(served, Served::Ended);
}

/// The host started on `deployment`'s settings, with its timer's first tick run. That tick, after the reopening, runs
/// every job once, which on this rig takes seconds (it is the start-up's, which `ticks missed while the host was down
/// run once after start up` holds); the tests of the period, the overrun and the late tick time the ticks after it.
fn warmed(deployment: &Deployment) -> (CoreHost, Timer) {
    let (mut host, mut timer) = started(deployment);
    let ticks = Cell::new(0);
    serve(
        &mut host,
        &mut timer,
        || ticks.get() >= 1,
        |host| {
            ticks.set(ticks.get() + 1);
            host.tick()
        },
    );
    (host, timer)
}

/// Each tick's start and end, as the tick's body saw them.
type Spans = RefCell<Vec<(Instant, Instant)>>;

/// The host's own tick, its start and end kept in `spans`, held `extra` before it runs.
fn timed<'a>(spans: &'a Spans, extra: Duration) -> impl FnMut(&mut CoreHost) -> Round + 'a {
    move |host| {
        let start = Instant::now();
        std::thread::sleep(extra);
        let round = host.tick();
        spans.borrow_mut().push((start, Instant::now()));
        round
    }
}

/// The lengths of the ticks `spans` holds, for a failure's message.
fn lengths(spans: &[(Instant, Instant)]) -> Vec<Duration> {
    spans
        .iter()
        .map(|(start, end)| end.duration_since(*start))
        .collect()
}

// verifies: REQ-AUD-14, REQ-AUD-15
#[test]
fn core_host_calls_tick_at_its_period_with_no_outside_caller() {
    const PERIOD: Duration = Duration::from_millis(50);
    let deployment = deployment("timer-period", 50, 10, 3);
    let (mut host, mut timer) = warmed(&deployment);
    let spans = Spans::default();
    let began = Instant::now();
    let run_for = Duration::from_millis(600);
    serve(
        &mut host,
        &mut timer,
        || began.elapsed() >= run_for,
        timed(&spans, Duration::ZERO),
    );
    let spans = spans.into_inner();
    // One each period, never sooner, and as many as the time allows, give or take a slow machine's scheduling.
    for pair in spans.windows(2) {
        assert!(
            pair[1].0.duration_since(pair[0].0) >= PERIOD,
            "{:?}",
            lengths(&spans)
        );
    }
    let most = (run_for.as_millis() / PERIOD.as_millis()) as usize + 1;
    assert!(
        (5..=most).contains(&spans.len()),
        "{} ticks in {run_for:?}: {:?}",
        spans.len(),
        lengths(&spans)
    );
    assert_eq!(
        timer.ticks(),
        spans.len() as u64 + 1,
        "and the warming tick"
    );
    assert!(timer.last().is_some_and(|last| last.errors.is_empty()));
}

// verifies: INV-8
#[test]
fn tick_that_overruns_its_period_delays_the_next_and_two_never_run_at_once() {
    const LONG: Duration = Duration::from_millis(120);
    let deployment = deployment("timer-overrun", 50, 10, 3);
    let (mut host, mut timer) = warmed(&deployment);
    let spans = Spans::default();
    let running = Cell::new(false);
    let began = Instant::now();
    let run_for = Duration::from_millis(700);
    let mut long = timed(&spans, LONG);
    serve(
        &mut host,
        &mut timer,
        || began.elapsed() >= run_for,
        |host| {
            assert!(!running.replace(true), "a tick began while another ran");
            let round = long(host);
            running.set(false);
            round
        },
    );
    drop(long);
    let elapsed = began.elapsed();
    let spans = spans.into_inner();
    for pair in spans.windows(2) {
        let (_, ended) = pair[0];
        let (next, _) = pair[1];
        // Never at once: the next starts only after the last ended, and then at once, not a period later.
        assert!(next >= ended, "{:?}", lengths(&spans));
        assert!(
            next.duration_since(ended) < Duration::from_millis(25),
            "{:?}",
            lengths(&spans)
        );
    }
    // No burst: one tick per tick's length, not one for each period the long ticks ran past.
    let most = (elapsed.as_millis() / LONG.as_millis()) as usize + 1;
    assert!(
        spans.len() >= 2 && spans.len() <= most,
        "{} ticks in {elapsed:?}: {:?}",
        spans.len(),
        lengths(&spans)
    );
}

// verifies: REQ-AUD-14, NFR-6
#[test]
fn ticks_missed_while_the_host_was_down_run_once_after_start_up() {
    let deployment = deployment("timer-missed", 50, 10, 3);
    drop(warmed(&deployment));
    // The host is down for a while, past many periods.
    std::thread::sleep(Duration::from_millis(300));
    let (mut host, mut timer) = started(&deployment);
    let rounds = RefCell::new(Vec::new());
    let began = Instant::now();
    serve(
        &mut host,
        &mut timer,
        || rounds.borrow().len() >= 2,
        |host| {
            let start = Instant::now();
            let round = host.tick();
            rounds.borrow_mut().push((start, round.clone()));
            round
        },
    );
    let rounds = rounds.into_inner();
    let (first_at, first) = &rounds[0];
    assert!(
        first_at.duration_since(began) < Duration::from_millis(50),
        "the first tick runs at once, after the reopening"
    );
    assert_eq!(
        timer.ticks(),
        2,
        "one tick, then the next: none for the ticks missed"
    );
    // Each job overdue runs once on that tick: none twice, none for each tick missed.
    for job in Job::ALL {
        assert_eq!(
            first.ran.iter().filter(|ran| **ran == job).count(),
            1,
            "{job:?}"
        );
    }
    // And the next tick runs what its own cadence makes due, not the hourly checks again.
    let (_, second) = &rounds[1];
    assert!(second.did(Job::Run));
    assert!(!second.did(Job::HoldingCheck) && !second.did(Job::PublishersRecords));
}

// verifies: REQ-AUD-15
#[test]
fn period_longer_than_the_shortest_jobs_cadence_is_refused_at_start_up() {
    // The shortest cadence above zero is the holding check's hour by default; most jobs run on every tick.
    let refused = |period_ms: u64, late_after_periods: u32| {
        let deployment = deployment("timer-refused", period_ms, late_after_periods, 3);
        CoreHost::start(&deployment.settings()).map(|_| ())
    };
    match refused(3_600_001, 10) {
        Err(StartRefused::Tick(TickRefused::LongerThanCadence {
            period_ms: 3_600_001,
            job: "holding_check",
            cadence_seconds: 3600,
        })) => {}
        other => panic!("{other:?}"),
    }
    assert!(
        refused(3_600_000, 10).is_ok(),
        "a period as long as the cadence starts"
    );
    assert!(matches!(
        refused(0, 10),
        Err(StartRefused::Tick(TickRefused::ZeroPeriod))
    ));
    assert!(matches!(
        refused(1000, 0),
        Err(StartRefused::Tick(TickRefused::ZeroLateBound))
    ));
}

// verifies: REQ-AUD-15
#[test]
fn tick_past_its_bound_raises_a_signal() {
    // A bound of two periods of 100 ms: a tick held a second is past it.
    let deployment = deployment("timer-late", 100, 2, 3);
    let (mut host, mut timer) = warmed(&deployment);
    // The running tick, read from another thread as the binary's watchdog and `T-033-02`'s exporter read it: a tick
    // that hangs is seen while it runs, not only once it returns (the row reviewer's L1 on #385).
    let running = timer.running();
    assert_eq!(running.running_for(Instant::now()), None, "no tick runs");
    let watcher = {
        let running = running.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(30);
            while Instant::now() < until {
                if running.past_bound(Instant::now()) {
                    let raised = running.signal_if_past_bound(Instant::now());
                    let again = running.signal_if_past_bound(Instant::now());
                    return Some((raised, again));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        })
    };
    let ticks = Cell::new(0);
    let seen_while_running = Cell::new(false);
    let mut tick = |host: &mut CoreHost| {
        ticks.set(ticks.get() + 1);
        if ticks.get() == 2 {
            std::thread::sleep(Duration::from_secs(1));
            seen_while_running.set(running.past_bound(Instant::now()));
        }
        host.tick()
    };
    serve(&mut host, &mut timer, || ticks.get() >= 1, &mut tick);
    assert_eq!(
        timer.signals().late,
        None,
        "a tick within its bound: {:?}",
        timer.last()
    );
    serve(&mut host, &mut timer, || ticks.get() >= 2, &mut tick);
    assert!(
        seen_while_running.get(),
        "the running tick read past its bound"
    );
    assert_eq!(
        watcher.join().expect("the watcher"),
        Some((true, false)),
        "another thread raised the signal for the running tick, once"
    );
    assert!(!timer.running_past_bound(Instant::now()), "and it ended");
    let late = timer
        .signals()
        .late
        .expect("the long tick raised its signal");
    assert!(late > Duration::from_millis(200), "{late:?}");
    assert_eq!(timer.last().map(|last| last.length), Some(late));
    // The timer runs on, and a tick within its bound clears the signal.
    serve(&mut host, &mut timer, || ticks.get() >= 3, &mut tick);
    assert_eq!(timer.signals().late, None);
}

// verifies: REQ-AUD-15
#[test]
fn ticks_failing_in_a_row_past_their_bound_raise_a_signal() {
    // The host's own tick, its round given a job's error for the first four ticks: three in a row are within the bound,
    // the fourth is past it.
    let deployment = deployment("timer-failing", 20, 10, 3);
    let (mut host, mut timer) = started(&deployment);
    let ticks = Cell::new(0);
    let mut tick = |host: &mut CoreHost| {
        ticks.set(ticks.get() + 1);
        let mut round = host.tick();
        if ticks.get() <= 4 {
            round.notified = Some(Err("the outbox refused the notice".to_owned()));
        }
        round
    };
    serve(&mut host, &mut timer, || ticks.get() >= 3, &mut tick);
    assert_eq!(
        timer.last().map(|last| last.errors.clone()),
        Some(vec!["notify: the outbox refused the notice".to_owned()]),
        "the error is the tick's, and the next tick ran"
    );
    assert_eq!(
        timer.signals().failing,
        None,
        "three in a row are within the bound"
    );
    serve(&mut host, &mut timer, || ticks.get() >= 4, &mut tick);
    assert_eq!(timer.signals().failing, Some(4));
    // Nothing stops the timer but the host's own stop: it runs on, and a tick that succeeds clears the signal.
    serve(&mut host, &mut timer, || ticks.get() >= 5, &mut tick);
    assert_eq!(timer.signals().failing, None);
    assert!(host.stopped().is_none());
}

/// The operator's `cadence` setting for `job`, as the operator's login sends it.
fn cadence(job: &str, seconds: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "role": "operator",
        "setting": { "setting": "cadence", "job": job, "seconds": seconds },
    }))
    .expect("JSON")
}

fn answered(host: &mut CoreHost, body: &[u8]) -> Value {
    let (status, body) = host.answer("operator-login", "set_setting", body);
    assert_eq!(status, 200);
    serde_json::from_slice(&body).expect("a JSON answer")
}

// verifies: REQ-AUD-15, NFR-6
#[test]
fn a_live_cadence_shorter_than_the_running_period_is_refused_and_the_host_still_starts_after_a_restart()
 {
    // A period of ten seconds, and the operator's login permitted to set a cadence.
    let mut deployment = deployment("timer-live-cadence", 10_000, 10, 3);
    deployment.settings["registers"]["permissions"]
        .as_array_mut()
        .expect("the register's permissions")
        .push(json!({ "acts": "operator-login", "permission": "setting:cadence" }));
    let settings = deployment.settings();
    {
        let mut host = CoreHost::start(&settings).expect("the host starts");
        let refused = answered(&mut host, &cadence("holding_check", 5));
        let why = refused["not_done"].as_str().expect("refused");
        assert!(
            why.contains("NotTaken") && why.contains("shorter than the timer's period"),
            "{why}"
        );
        // As long as the period, and every tick, are taken.
        assert!(answered(&mut host, &cadence("holding_check", 10))["done"].is_object());
        assert!(answered(&mut host, &cadence("notify", 0))["done"].is_object());
    }
    // The host starts again on the same settings: the log holds no cadence its period is longer than.
    let host = CoreHost::start(&settings).expect("the host starts after a restart");
    drop(host);
    // And the start-up check reads the cadences the log holds: a period longer than the ten seconds taken is refused.
    let mut longer = deployment.settings.clone();
    longer["tick"]["period_ms"] = json!(10_001);
    let path = deployment.dir.join("longer.json");
    std::fs::write(&path, longer.to_string()).expect("the settings file");
    let longer = rutent_core_host::Settings::read(&path).expect("the settings read");
    match CoreHost::start(&longer) {
        Err(StartRefused::Tick(TickRefused::LongerThanCadence {
            job: "holding_check",
            cadence_seconds: 10,
            ..
        })) => {}
        other => panic!("{:?}", other.map(|_| ())),
    }
}

/// A status question's answer for `segment` of `order` that came to `settled`, graded as `graded`.
fn status_tried(
    order: &str,
    segment: &str,
    graded: Option<(
        Result<rutent_contracts::core_internal::Receipt, String>,
        rutent_core_orch::segments::GradingOutcome,
    )>,
) -> rutent_core_orch::schedule::StatusTried {
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let (settled, graded) = graded.unzip();
    rutent_core_orch::schedule::StatusTried {
        unknown: rutent_core_orch::schedule::Unknown {
            order: id(order),
            segment: id(segment),
            provider: "reserve-wallet".to_owned(),
        },
        asked: Err("the question as the test puts it".to_owned()),
        kept: None,
        status: None,
        settled,
        graded,
    }
}

/// A status answer that settled nothing, for `why`.
fn unsettled(
    why: &rutent_core_orch::segments::AnswerUnsettled,
) -> Option<(
    Result<rutent_contracts::core_internal::Receipt, String>,
    rutent_core_orch::segments::GradingOutcome,
)> {
    Some((
        Err(format!("{why:?}")),
        rutent_core_orch::segments::GradingOutcome::of_answer(why),
    ))
}

/// Every grading outcome is written where the operator reads it, as one greppable line (the engineer's ruling on the
/// status answers' silent waits; the operator's ruling on #639): the prefix `rutent-core-host: grading ` and `key=value`
/// fields, `network` and `asset` filled in where the reason names them, as for a wait on an asset the network's listing
/// doesn't spell, by a status answer or by the evidence of a run. A wait that repeats each tick is written once, and
/// again only when its reason changes; an answer that said nothing of a settlement writes nothing.
// verifies: REQ-ORD-1, REQ-OPS-1
#[test]
fn grading_outcomes_are_written_as_greppable_lines_once_per_reason() {
    use rutent_core_host::timer::GRADING_PREFIX;
    use rutent_core_orch::closing::Unreadable;
    use rutent_core_orch::segments::{AnswerUnsettled, Short};
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let no_spelling = Short::NoSpelling {
        network: "base".to_owned(),
        asset: "usdc".to_owned(),
    };
    let waits = AnswerUnsettled::Waits(no_spelling.clone());
    // A part's run whose segment's evidence waits on the same missing spelling.
    let run = rutent_core_orch::schedule::PartRan {
        order: id("ord-4"),
        part: id("p1"),
        carried_on: Vec::new(),
        ran: Some(Ok(rutent_core_orch::segments::Ran::Segments(vec![
            rutent_core_orch::segments::Accounted {
                segment: id("p1-s3"),
                transaction: None,
                effect: None,
                outcome: rutent_core_orch::segments::SegmentOutcome::AwaitsEvidence(no_spelling),
            },
        ]))),
        recalculated: None,
        no_route: None,
        asked: Vec::new(),
        reversed: Vec::new(),
        held_back: None,
        waiting_on_release: None,
    };
    let round = |statuses, parts| {
        let mut round = Round {
            statuses,
            ..Round::default()
        };
        round.runs.parts = parts;
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let first = timer
        .turn(|| {
            round(
                vec![
                    status_tried("ord-1", "p1-s2", unsettled(&waits)),
                    status_tried("ord-2", "p1-s1", unsettled(&AnswerUnsettled::BelowFloor)),
                    status_tried("ord-3", "p1-s1", None),
                ],
                vec![run.clone()],
            )
        })
        .clone();
    let lines: Vec<String> = first.gradings.iter().map(|g| g.line()).collect();
    assert_eq!(
        lines,
        [
            "rutent-core-host: grading order=ord-1 segment=p1-s2 network=base asset=usdc by=status outcome=waits reason=no_spelling",
            "rutent-core-host: grading order=ord-2 segment=p1-s1 network=- asset=- by=status outcome=below_floor reason=below_floor",
            "rutent-core-host: grading order=ord-4 segment=p1-s3 network=base asset=usdc by=evidence outcome=waits reason=no_spelling",
        ]
    );
    assert!(lines.iter().all(|l| l.starts_with(GRADING_PREFIX)));
    assert!(first.errors.is_empty(), "no error of the tick's");
    // The same again: nothing new is written.
    let again = timer
        .turn(|| {
            round(
                vec![
                    status_tried("ord-1", "p1-s2", unsettled(&waits)),
                    status_tried("ord-2", "p1-s1", unsettled(&AnswerUnsettled::BelowFloor)),
                ],
                vec![run.clone()],
            )
        })
        .clone();
    assert!(again.gradings.is_empty(), "{:?}", again.gradings);
    // Its reason changed: written again.
    let unreadable = AnswerUnsettled::Waits(Short::ReaderUnreadable {
        network: "evm-a".to_owned(),
        why: Unreadable::NotStarted,
    });
    let changed = timer
        .turn(|| {
            round(
                vec![status_tried("ord-1", "p1-s2", unsettled(&unreadable))],
                Vec::new(),
            )
        })
        .clone();
    assert_eq!(
        changed
            .gradings
            .iter()
            .map(|g| g.line())
            .collect::<Vec<_>>(),
        [
            "rutent-core-host: grading order=ord-1 segment=p1-s2 network=evm-a asset=- by=status outcome=waits reason=reader_unreadable why=not_started"
        ]
    );
    // Each other outcome's tokens.
    let line = |why: &AnswerUnsettled| {
        rutent_core_host::timer::gradings(&round(
            vec![status_tried("ord-9", "p1-s1", unsettled(why))],
            Vec::new(),
        ))[0]
            .line()
    };
    assert!(line(&AnswerUnsettled::NotSettled).ends_with("outcome=not_settled reason=not_settled"));
    assert!(line(&AnswerUnsettled::Stuck).ends_with("outcome=not_settled reason=stuck"));
}

/// A failed segment's reversal Core asked a confirmation of is graded on the same greppable line (the clean review of
/// #639, finding 1): `by=reversal`, a network listing that spells no such asset as `outcome=waits reason=no_spelling`
/// with the network and asset filled in, once per reason. And the timer keeps a segment's last line only while the
/// segment may still be graded (finding 4): a settlement is written and nothing of the segment is kept, and an order
/// whose wait ended takes every line kept of it along.
// verifies: REQ-ORD-3, REQ-OPS-1
#[test]
fn reversal_gradings_are_written_on_the_grading_line_and_finished_segments_are_not_kept() {
    use rutent_core_orch::reversal::{Confirmation, NotCounted, ReversalError};
    use rutent_core_orch::segments::{AnswerUnsettled, GradingOutcome, Short};
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let reversal = |segment: &str, why: NotCounted| rutent_core_orch::schedule::ReversalRan {
        segment: id(segment),
        owed: Err(ReversalError::NotOwed),
        asked: None,
        carried_on: None,
        confirmed: Some(Ok(Confirmation::NotCompleted {
            statement: None,
            why,
        })),
    };
    let part = |order: &str, reversed| rutent_core_orch::schedule::PartRan {
        order: id(order),
        part: id("p1"),
        carried_on: Vec::new(),
        ran: None,
        recalculated: None,
        no_route: None,
        asked: Vec::new(),
        reversed,
        held_back: None,
        waiting_on_release: None,
    };
    let no_spelling = || NotCounted::NoSpelling {
        network: "kreivo".to_owned(),
        asset: "USDC".to_owned(),
    };
    let receipt: rutent_contracts::core_internal::Receipt =
        serde_json::from_value(serde_json::json!({
            "log": "log-1",
            "index": 7,
            "entry": { "algorithm": "sha-256", "value": "ab".repeat(32) },
        }))
        .expect("a receipt");
    let waits = AnswerUnsettled::Waits(Short::Unreadable);
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let round = |statuses, parts, ended| {
        let mut round = Round {
            statuses,
            ended,
            ..Round::default()
        };
        round.runs.parts = parts;
        round
    };
    let first = timer
        .turn(|| {
            round(
                vec![
                    status_tried("ord-1", "p1-s1", unsettled(&waits)),
                    status_tried("ord-2", "p1-s1", unsettled(&waits)),
                ],
                vec![part("ord-3", vec![reversal("p1-s1", no_spelling())])],
                Vec::new(),
            )
        })
        .clone();
    assert_eq!(
        first.gradings.iter().map(|g| g.line()).collect::<Vec<_>>(),
        [
            "rutent-core-host: grading order=ord-1 segment=p1-s1 network=- asset=- by=status outcome=waits reason=result_unreadable",
            "rutent-core-host: grading order=ord-2 segment=p1-s1 network=- asset=- by=status outcome=waits reason=result_unreadable",
            "rutent-core-host: grading order=ord-3 segment=p1-s1 network=kreivo asset=USDC by=reversal outcome=waits reason=no_spelling",
        ]
    );
    assert_eq!(timer.graded_kept(), 3);
    // The same reversal's wait again: nothing new. Its reason changed: written again.
    let again = timer
        .turn(|| {
            round(
                Vec::new(),
                vec![part("ord-3", vec![reversal("p1-s1", no_spelling())])],
                Vec::new(),
            )
        })
        .clone();
    assert!(again.gradings.is_empty(), "{:?}", again.gradings);
    let changed = timer
        .turn(|| {
            round(
                Vec::new(),
                vec![part(
                    "ord-3",
                    vec![reversal("p1-s1", NotCounted::NotReturned)],
                )],
                Vec::new(),
            )
        })
        .clone();
    assert_eq!(
        changed
            .gradings
            .iter()
            .map(|g| g.line())
            .collect::<Vec<_>>(),
        [
            "rutent-core-host: grading order=ord-3 segment=p1-s1 network=- asset=- by=reversal outcome=waits reason=not_returned"
        ]
    );
    // ord-1's segment settles on its status answer: the line is written, and nothing of the segment is kept. ord-2's
    // wait for its customer ends: nothing of it is kept either.
    let settled = timer
        .turn(|| {
            round(
                vec![status_tried(
                    "ord-1",
                    "p1-s1",
                    Some((Ok(receipt.clone()), GradingOutcome::settled())),
                )],
                Vec::new(),
                vec![id("ord-2")],
            )
        })
        .clone();
    assert_eq!(
        settled
            .gradings
            .iter()
            .map(|g| g.line())
            .collect::<Vec<_>>(),
        [
            "rutent-core-host: grading order=ord-1 segment=p1-s1 network=- asset=- by=status outcome=settled reason=settled"
        ]
    );
    assert_eq!(
        timer.graded_kept(),
        1,
        "only ord-3's reversal, still waiting"
    );
}

/// A failed segment's reversal Core closed because its part's stuck resolution moved all the value is written on its
/// own greppable line, "closed by resolution, unpaid", naming the order, the segment and the `stuck_resolved` entry's
/// place in the log (log name and index). It is written once, not each tick while the order stays open, it writes no
/// grading line, and a reversal that is merely not owed writes no closure line.
// verifies: REQ-ORD-3, REQ-OPS-1
#[test]
fn a_reversal_closed_by_its_resolution_is_written_once_with_the_entry_that_closed_it() {
    use rutent_core_orch::reversal::ReversalError;
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let receipt: rutent_contracts::core_internal::Receipt =
        serde_json::from_value(serde_json::json!({
            "log": "log-1",
            "index": 7,
            "entry": { "algorithm": "sha-256", "value": "ab".repeat(32) },
        }))
        .expect("a receipt");
    let ran = |segment: &str, owed| rutent_core_orch::schedule::ReversalRan {
        segment: id(segment),
        owed,
        asked: None,
        carried_on: None,
        confirmed: None,
    };
    let closed = |segment: &str| {
        ran(
            segment,
            Err(ReversalError::ClosedByResolution {
                order: id("ord-3"),
                part: id("p1"),
                entry: receipt.clone(),
            }),
        )
    };
    let part = |reversed| rutent_core_orch::schedule::PartRan {
        order: id("ord-3"),
        part: id("p1"),
        carried_on: Vec::new(),
        ran: None,
        recalculated: None,
        no_route: None,
        asked: Vec::new(),
        reversed,
        held_back: None,
        waiting_on_release: None,
    };
    let round = |reversed| {
        let mut round = Round::default();
        round.runs.parts = vec![part(reversed)];
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let first = timer
        .turn(|| {
            round(vec![
                closed("p1-s2"),
                ran("p1-s3", Err(ReversalError::NotOwed)),
            ])
        })
        .clone();
    assert_eq!(
        first.closures.iter().map(|c| c.line()).collect::<Vec<_>>(),
        [
            "rutent-core-host: reversal closed by resolution, unpaid order=ord-3 segment=p1-s2 entry=log-1/7"
        ]
    );
    assert!(first.gradings.is_empty(), "{:?}", first.gradings);
    assert!(first.errors.is_empty());
    let again = timer.turn(|| round(vec![closed("p1-s2")])).clone();
    assert!(again.closures.is_empty(), "{:?}", again.closures);
}

/// A hand-on the mover refused because the linked order's ends differ is written on its own greppable line, naming the
/// stuck order, its part, the linked order and the reason, once for each refusal the mover names; the tick that has none
/// writes none.
// verifies: REQ-ORD-43, REQ-OPS-1
#[test]
fn a_hand_on_refused_for_its_ends_is_written_with_the_reason() {
    use rutent_core_orch::hand_on::EndsDiffer;
    use rutent_core_orch::stuck::HandOnRefusal;
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let refusal = |linked: &str, reason| HandOnRefusal {
        order: id("ord-3"),
        part: id("p1"),
        linked: id(linked),
        reason,
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let first = timer
        .turn(|| {
            let mut round = Round::default();
            round.runs.hand_on_refused = vec![
                refusal("ord-4", EndsDiffer::BeneficiaryAccount),
                refusal("ord-5", EndsDiffer::Parts),
            ];
            round
        })
        .clone();
    assert_eq!(
        first
            .hand_on_refusals
            .iter()
            .map(|r| r.line())
            .collect::<Vec<_>>(),
        [
            "rutent-core-host: hand-on refused, the linked order's ends differ order=ord-3 part=p1 linked=ord-4 reason=beneficiary_account",
            "rutent-core-host: hand-on refused, the linked order's ends differ order=ord-3 part=p1 linked=ord-5 reason=parts",
        ]
    );
    let again = timer.turn(Round::default).clone();
    assert!(again.hand_on_refusals.is_empty());
}

/// The same refusal is written once per run of the host for an order and a reason, however often the schedule meets
/// it again: the guard inside the hand-on refuses each tick until the customer's destination is back, and the journal
/// is not told each time. Another reason for the order is another line.
// verifies: REQ-ORD-43, REQ-OPS-1
#[test]
fn a_hand_on_refused_again_for_the_same_order_and_reason_is_written_once() {
    use rutent_core_orch::hand_on::EndsDiffer;
    use rutent_core_orch::stuck::HandOnRefusal;
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let round = |refusals: Vec<(&str, EndsDiffer)>| {
        let mut round = Round::default();
        round.runs.hand_on_refused = refusals
            .into_iter()
            .map(|(linked, reason)| HandOnRefusal {
                order: id("ord-3"),
                part: id("p1"),
                linked: id(linked),
                reason,
            })
            .collect();
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let first = timer
        .turn(|| round(vec![("ord-4", EndsDiffer::BeneficiaryAccount)]))
        .clone();
    assert_eq!(first.hand_on_refusals.len(), 1);
    let again = timer
        .turn(|| round(vec![("ord-4", EndsDiffer::BeneficiaryAccount)]))
        .clone();
    assert!(
        again.hand_on_refusals.is_empty(),
        "{:?}",
        again.hand_on_refusals
    );
    let other = timer
        .turn(|| round(vec![("ord-4", EndsDiffer::Destination)]))
        .clone();
    assert_eq!(
        other.hand_on_refusals.len(),
        1,
        "another reason, another line"
    );
}

/// The route guard's refusal of a part's segment is written, once per reason: the order, the part, the place and the
/// typed reason's name, so whoever runs the system can tell which check fired. A second tick with the same reason
/// writes nothing more; another reason, a new line; and a part that goes through and is refused again is written again.
// verifies: REQ-ORD-39, REQ-ORD-33
#[test]
fn a_part_the_route_guard_refused_is_written_once_per_reason_with_its_place() {
    use rutent_contracts::core_internal::OrderRefusalClass;
    use rutent_core_orch::schedule::PartRan;
    use rutent_core_orch::segments::Ran;
    use rutent_core_orch::snapshot::{RouteRefusal, RouteRefused};
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let receipt: rutent_contracts::core_internal::Receipt =
        serde_json::from_value(serde_json::json!({
            "log": "log-1",
            "index": 9,
            "entry": { "algorithm": "sha-256", "value": "cd".repeat(32) },
        }))
        .expect("a receipt");
    let refused = |reason| {
        Ok(Ran::Refused {
            refused: RouteRefused {
                reason,
                class: OrderRefusalClass::NoRouteRightNow,
            },
            receipt: receipt.clone(),
        })
    };
    let round = |order: &str, ran| {
        let mut round = Round::default();
        round.runs.parts = vec![PartRan {
            order: id(order),
            part: id("p1"),
            carried_on: Vec::new(),
            ran: Some(ran),
            recalculated: None,
            no_route: None,
            asked: Vec::new(),
            reversed: Vec::new(),
            held_back: None,
            waiting_on_release: None,
        }];
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let lines =
        |ticked: &timer::Ticked| ticked.refusals.iter().map(|r| r.line()).collect::<Vec<_>>();
    let first = timer
        .turn(|| round("ord-3", refused(RouteRefusal::NoPublicRecord(2))))
        .clone();
    assert_eq!(
        lines(&first),
        [
            "rutent-core-host: ALERT route guard refused a part, nothing handed over order=ord-3 part=p1 place=2 reason=no_public_record"
        ]
    );
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    // The same reason on the next tick: nothing more.
    let again = timer
        .turn(|| round("ord-3", refused(RouteRefusal::NoPublicRecord(2))))
        .clone();
    assert!(lines(&again).is_empty(), "{:?}", lines(&again));
    // Another reason is a new line.
    let other = timer
        .turn(|| round("ord-3", refused(RouteRefusal::NoHoldingAccount(1))))
        .clone();
    assert_eq!(
        lines(&other),
        [
            "rutent-core-host: ALERT route guard refused a part, nothing handed over order=ord-3 part=p1 place=1 reason=no_holding_account"
        ]
    );
    // The part's run passes the guard (a tick with no refusal), and the same reason again is a new episode.
    let passes = timer
        .turn(|| round("ord-3", Ok(Ran::Segments(Vec::new()))))
        .clone();
    assert!(lines(&passes).is_empty());
    let back = timer
        .turn(|| round("ord-3", refused(RouteRefusal::NoHoldingAccount(1))))
        .clone();
    assert_eq!(lines(&back).len(), 1, "{:?}", lines(&back));
    // Another order's part is its own.
    let elsewhere = timer
        .turn(|| round("ord-4", refused(RouteRefusal::NoHoldingAccount(1))))
        .clone();
    assert_eq!(lines(&elsewhere).len(), 1);
    assert!(lines(&elsewhere)[0].contains("order=ord-4"));
}

/// A part refused, its order then closed, and the same part refused again for the same reason: the close forgot the
/// first refusal, so the second is a new line. And a malformed operation's line carries its name and place and none
/// of what the violation says.
// verifies: REQ-ORD-39, REQ-ORD-33
#[test]
fn a_refusal_after_the_order_closed_is_written_again_and_a_malformed_one_carries_no_payload() {
    use rutent_contracts::core_internal::OrderRefusalClass;
    use rutent_contracts::router_api::Violation;
    use rutent_core_orch::schedule::PartRan;
    use rutent_core_orch::segments::Ran;
    use rutent_core_orch::snapshot::{RouteRefusal, RouteRefused};
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let receipt: rutent_contracts::core_internal::Receipt =
        serde_json::from_value(serde_json::json!({
            "log": "log-1",
            "index": 9,
            "entry": { "algorithm": "sha-256", "value": "cd".repeat(32) },
        }))
        .expect("a receipt");
    // The part is refused on every tick; `closed` says whether its order is closed in that tick's round.
    let round = |closed: bool, reason: RouteRefusal| {
        let mut round = Round::default();
        round.runs.parts = vec![PartRan {
            order: id("ord-5"),
            part: id("p1"),
            carried_on: Vec::new(),
            ran: Some(Ok(Ran::Refused {
                refused: RouteRefused {
                    reason,
                    class: OrderRefusalClass::NoRouteRightNow,
                },
                receipt: receipt.clone(),
            })),
            recalculated: None,
            no_route: None,
            asked: Vec::new(),
            reversed: Vec::new(),
            held_back: None,
            waiting_on_release: None,
        }];
        if closed {
            round.closed = vec![id("ord-5")];
        }
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let lines =
        |ticked: &timer::Ticked| ticked.refusals.iter().map(|r| r.line()).collect::<Vec<_>>();
    let malformed = || RouteRefusal::Malformed(2, Violation("the account 4417 holds 90 units"));
    let first = timer.turn(|| round(false, malformed())).clone();
    assert_eq!(
        lines(&first),
        [
            "rutent-core-host: ALERT route guard refused a part, nothing handed over order=ord-5 part=p1 place=2 reason=malformed"
        ]
    );
    assert!(!lines(&first)[0].contains("4417"));
    // The tick in which the order closes: the same refusal, already written, and then the close forgets it.
    let closing = timer.turn(|| round(true, malformed())).clone();
    assert!(lines(&closing).is_empty(), "{:?}", lines(&closing));
    // The same part and reason after the close: a new line.
    let after = timer.turn(|| round(false, malformed())).clone();
    assert_eq!(lines(&after), lines(&first));
}

/// An order whose destination, confirmed again before its last segment, no longer resolves is shown to whoever runs the
/// system: one line, with the order and the part, the first tick it holds and not again while it holds; a destination
/// that merely changed owner or isn't resolved yet is a wait the customer is told of, and writes none.
// verifies: REQ-ORD-24, REQ-OPS-1
#[test]
fn an_order_held_for_a_refused_destination_is_written_once() {
    use rutent_core_orch::schedule::PartRan;
    use rutent_core_orch::segments::Confirmation;
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let round = |order: &str, held_back| {
        let mut round = Round::default();
        round.runs.parts = vec![PartRan {
            order: id(order),
            part: id("p1"),
            carried_on: Vec::new(),
            ran: None,
            recalculated: None,
            no_route: None,
            asked: Vec::new(),
            reversed: Vec::new(),
            held_back,
            waiting_on_release: None,
        }];
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let lines = |ticked: &timer::Ticked| {
        ticked
            .destination_refusals
            .iter()
            .map(|r| r.line())
            .collect::<Vec<_>>()
    };
    // A wait is no refusal: another owner and not resolved yet write nothing.
    for wait in [Confirmation::OwnerChanged, Confirmation::NotYet] {
        let ticked = timer.turn(|| round("ord-3", Some(wait))).clone();
        assert!(lines(&ticked).is_empty(), "{wait:?}");
    }
    let first = timer
        .turn(|| round("ord-3", Some(Confirmation::Refused)))
        .clone();
    assert_eq!(
        lines(&first),
        [
            "rutent-core-host: ALERT destination refused before the last segment, nothing handed over, the order holds order=ord-3 part=p1"
        ]
    );
    // It holds on the next tick: nothing more.
    let again = timer
        .turn(|| round("ord-3", Some(Confirmation::Refused)))
        .clone();
    assert!(lines(&again).is_empty(), "{:?}", lines(&again));
    // Another part of the same order, held for the same destination, is the same order: no second line.
    let two_parts = timer
        .turn(|| {
            let mut both = round("ord-3", Some(Confirmation::Refused));
            let mut second = both.runs.parts[0].clone();
            second.part = id("p2");
            both.runs.parts.push(second);
            both
        })
        .clone();
    assert!(lines(&two_parts).is_empty(), "{:?}", lines(&two_parts));
    // A first sight of two parts of one order held is one line, not two.
    let fresh = timer
        .turn(|| {
            let mut both = round("ord-5", Some(Confirmation::Refused));
            let mut second = both.runs.parts[0].clone();
            second.part = id("p2");
            both.runs.parts.push(second);
            both
        })
        .clone();
    assert_eq!(lines(&fresh).len(), 1, "{:?}", lines(&fresh));
    // Another order's is its own.
    let elsewhere = timer
        .turn(|| round("ord-4", Some(Confirmation::Refused)))
        .clone();
    assert_eq!(lines(&elsewhere).len(), 1);
}

/// A segment left unbegun for its provider's held releases is shown to whoever runs the system: one line naming the
/// order, the segment and the provider, the first tick it waits and not again while it waits; once it no longer waits
/// the line is forgotten, so a later wait is written again.
// verifies: NFR-6, REQ-OPS-1
#[test]
fn a_segment_waiting_on_held_releases_is_written_once() {
    use rutent_core_orch::schedule::PartRan;
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let round = |waiting: bool| {
        let mut round = Round::default();
        round.runs.parts = vec![PartRan {
            order: id("ord-4"),
            part: id("p1"),
            carried_on: Vec::new(),
            ran: None,
            recalculated: None,
            no_route: None,
            asked: Vec::new(),
            reversed: Vec::new(),
            held_back: None,
            waiting_on_release: waiting.then(|| (id("seg-1"), id("reserve-a"))),
        }];
        round
    };
    let mut timer = Timer::new(&rutent_core_host::settings::Tick {
        period_ms: 1000,
        late_after_periods: 10,
        failures_in_a_row: 3,
    });
    let lines = |ticked: &timer::Ticked| {
        ticked
            .release_waits
            .iter()
            .map(|w| w.line())
            .collect::<Vec<_>>()
    };
    let first = timer.turn(|| round(true)).clone();
    assert_eq!(
        lines(&first),
        [
            "rutent-core-host: waiting order=ord-4 segment=seg-1 provider=reserve-a releases held until the operator confirms them"
        ]
    );
    let again = timer.turn(|| round(true)).clone();
    assert!(lines(&again).is_empty(), "{:?}", lines(&again));
    let begun = timer.turn(|| round(false)).clone();
    assert!(lines(&begun).is_empty());
    let later = timer.turn(|| round(true)).clone();
    assert_eq!(lines(&later), lines(&first));
}

/// Ticks that each overrun the period never leave the thread that holds Core to the calls queued behind them: a tick
/// runs past its period, so the next is due the moment it returns, and a loop that runs the due tick before it looks at
/// the transport serves no call at all. A call queued while ticks run long is answered in the gap between two of them
/// (`ANSWER`, the transport's bound, is the longest a caller waits).
// verifies: REQ-AUD-14
#[test]
fn call_queued_behind_ticks_that_overrun_the_period_is_answered_between_them() {
    use rutent_core_host::transport::{Transport, TransportTls};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use support::Under;

    const PERIOD: Duration = Duration::from_millis(50);
    const TICK: Duration = Duration::from_millis(200);
    let deployment = deployment("timer-calls-between-ticks", 50, 10, 3);
    let (mut host, mut timer) = warmed(&deployment);
    let settings = deployment.settings();
    let tls = TransportTls::from_settings(&settings).expect("the transport's TLS");
    let (transport, asked) =
        Transport::start(settings.transport.listen, tls).expect("the transport listens");
    let address = transport.address();
    let root = deployment.root();
    let caller = deployment.caller("operator-login", Under::Accepted);
    let answered = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&answered);
    // Queued while the first tick of the loop runs.
    let calling = std::thread::spawn(move || {
        std::thread::sleep(PERIOD);
        let answer = support::https(
            address,
            &root,
            &caller,
            "read_trail",
            &json!({ "role": "operator", "permission": null }),
        );
        seen.store(answer.is_some(), Ordering::SeqCst);
    });
    let spans = Spans::default();
    let began = Instant::now();
    let served = timer::serve_with(
        &mut host,
        &asked,
        &mut timer,
        || answered.load(Ordering::SeqCst) || began.elapsed() >= Duration::from_secs(5),
        timed(&spans, TICK),
    );
    assert_eq!(served, Served::Ended);
    let ticks = spans.into_inner();
    assert!(
        ticks
            .iter()
            .all(|(start, end)| end.duration_since(*start) >= TICK),
        "every tick overran the period: {:?}",
        lengths(&ticks)
    );
    assert!(
        answered.load(Ordering::SeqCst),
        "the call was answered between ticks, not after {} of them ran back to back",
        ticks.len()
    );
    drop(transport);
    let _ = calling.join();
}

/// Ticks that each overrun the period never leave a due backup waiting behind them: the next tick is due the moment a
/// tick returns, so without a backup between ticks the loop's own backup branch is never reached. With a backup period
/// shorter than a tick, each tick must start with more backup files under the directory than the one before it.
// verifies: REQ-AUD-14
#[test]
fn backup_due_while_ticks_overrun_the_period_runs_between_the_ticks() {
    const TICK: Duration = Duration::from_millis(200);
    let mut deployment = deployment("timer-backup-between-ticks", 50, 10, 3);
    let backups = deployment.dir.join("backups");
    deployment.settings["backup"] = json!({ "dir": backups, "period_ms": 100 });
    let (mut host, mut timer) = warmed(&deployment);
    let files_at_start = RefCell::new(Vec::<usize>::new());
    let spans = Spans::default();
    let mut held = timed(&spans, Duration::ZERO);
    serve(
        &mut host,
        &mut timer,
        || files_at_start.borrow().len() >= 4,
        |host| {
            files_at_start
                .borrow_mut()
                .push(rutent_core_host::backup::backups(&backups).len());
            // Held past the period by spinning on the clock, not by waiting on a sleep.
            let began = Instant::now();
            while began.elapsed() < TICK {
                std::hint::spin_loop();
            }
            held(host)
        },
    );
    let seen = files_at_start.into_inner();
    assert!(
        seen.windows(2).all(|pair| pair[1] > pair[0]),
        "a backup was due after every tick (its period is shorter than a tick) and none ran between them: the backup files at each tick's start were {seen:?}"
    );
}

/// A call already waiting when the serving loop starts, as a confirmation sent while the host was starting would be, is
/// answered only after the loop's first tick has returned: [`timer::serve_with`] runs the first tick before it looks at
/// the transport, on the same thread. That first tick is the one in which Core, reopened on its log, takes again what
/// it kept; so a call queued before it is answered by a Core that has. The call here is any operator call: the core
/// host's test deployment runs no stuck order (`stuck_calls.rs`), so this holds the order of the tick and the answer,
/// not a confirmation's outcome, which `simulated_faults.rs` holds through Core's own reopening.
// verifies: REQ-AUD-14, REQ-AUZ-4
#[test]
fn call_queued_before_the_loop_starts_is_answered_only_after_the_first_tick_returns() {
    use rutent_core_host::transport::{Transport, TransportTls};
    use std::sync::{Arc, Mutex};

    use support::Under;

    /// Long enough that an answer given before the tick returned would come well before its end.
    const HELD: Duration = Duration::from_millis(300);
    let deployment = deployment("timer-call-before-first-tick", 50, 10, 3);
    let (mut host, mut timer) = started(&deployment);
    let settings = deployment.settings();
    let tls = TransportTls::from_settings(&settings).expect("the transport's TLS");
    let (transport, from_transport) =
        Transport::start(settings.transport.listen, tls).expect("the transport listens");
    let address = transport.address();
    let root = deployment.root();
    let caller = deployment.caller("operator-login", Under::Accepted);
    let answered_at = Arc::new(Mutex::new(None::<(Instant, bool)>));
    let seen = Arc::clone(&answered_at);
    let calling = std::thread::spawn(move || {
        let answer = support::https(
            address,
            &root,
            &caller,
            "read_trail",
            &json!({ "role": "operator", "permission": null }),
        );
        *seen.lock().expect("the answer's time") = Some((Instant::now(), answer.is_some()));
    });
    // The call is taken off the transport before the loop starts, and handed to the loop's own queue: it is waiting
    // there, unanswered, when the loop begins.
    let call = from_transport
        .recv_timeout(Duration::from_secs(10))
        .expect("the call reached the transport");
    let (queue, asked) = mpsc::channel::<Asked>();
    queue.send(call).expect("queued");
    let first_tick_returned = Cell::new(None::<Instant>);
    let began = Instant::now();
    let served = timer::serve_with(
        &mut host,
        &asked,
        &mut timer,
        || {
            answered_at.lock().expect("the answer's time").is_some()
                || began.elapsed() >= Duration::from_secs(60)
        },
        |host| {
            std::thread::sleep(HELD);
            let round = host.tick();
            if first_tick_returned.get().is_none() {
                first_tick_returned.set(Some(Instant::now()));
            }
            round
        },
    );
    assert_eq!(served, Served::Ended);
    let _ = calling.join();
    let (at, ok) = answered_at
        .lock()
        .expect("the answer's time")
        .expect("the call was answered");
    assert!(ok, "the call had an answer");
    let returned = first_tick_returned.get().expect("the first tick ran");
    assert!(
        at >= returned,
        "the call was answered {:?} before the first tick returned",
        returned.duration_since(at)
    );
    drop(queue);
    drop(transport);
}

/// What the core host writes as a tick's errors is read from four fields of the round alone (`timer::errors`): the
/// late answers' `kept`, `pairs`, `notified` and `checkpoints`. A round in which none holds an `Err`, as the tick of
/// a stuck move whose kept answer Core couldn't take again leaves it (`simulated_faults.rs`,
/// `own_statement_kept_answer_not_taken_again_after_its_key_is_retired_*`), gives no error: a clean tick doesn't prove
/// the kept answer was taken again. The same round with one late answer not kept gives one.
// verifies: REQ-AUD-14
#[test]
fn a_round_with_no_err_in_what_the_errors_read_gives_no_tick_error() {
    use rutent_core_orch::schedule::LateTaken;
    let id = |text: &str| rutent_contracts::router_api::Id::new(text).expect("an id");
    let receipt: rutent_contracts::core_internal::Receipt = serde_json::from_value(json!({
        "log": "log-1",
        "index": 7,
        "entry": { "algorithm": "sha-256", "value": "ab".repeat(32) },
    }))
    .expect("a receipt");
    let clean = Round {
        late: vec![LateTaken {
            order: id("ord-1"),
            segment: id("p1-s1"),
            kept: Ok(receipt),
        }],
        pairs: Some(Ok(0)),
        notified: Some(Ok(0)),
        checkpoints: Some(Ok(0)),
        ..Round::default()
    };
    assert_eq!(timer::errors(&clean), Vec::<String>::new());
    assert_eq!(timer::errors(&Round::default()), Vec::<String>::new());
    let mut one_not_kept = clean.clone();
    one_not_kept.late.push(LateTaken {
        order: id("ord-2"),
        segment: id("p1-s1"),
        kept: Err("the log is down".to_owned()),
    });
    assert_eq!(timer::errors(&one_not_kept).len(), 1);
}
