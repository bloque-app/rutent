//! An acceptance retried after a lost answer starts the order once, on the deployment (`T-030-02`, step 3d; `T-030-01`'s
//! test of that name, which waited for a quote shown): the customer's acceptance is carried out and its answer lost,
//! the same acceptance sent again is told of the same order, and the trail holds nothing more about the order for it.
//!
//! The order settles on its own, so what a retry is told depends on when it arrives: the same acceptance, or a later
//! status of the same order (delivered, with its evidence and when), and never a refusal, another order or another
//! acceptance. Both are covered on purpose, not by speed: two retries while the reader host is down, when nothing can
//! read the settlement, and two once the order is told delivered.
//!
//! It runs after `sim_order` and before `stores_scan`, on the reserve `sim_join` left in force. Fails without a run
//! made with `--sim-guests`.

use std::io::Write as _;
use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;

/// The reader host, ended: the order's settlement is read through it, so no order is delivered until it is back.
/// Dropped on a failure too, so the later tests find it running.
struct ReaderDown<'a>(&'a Deployment);

impl<'a> ReaderDown<'a> {
    fn new(deployment: &'a Deployment) -> Self {
        deployment.controlled("kill", &["reader-host"]);
        ReaderDown(deployment)
    }
}

impl Drop for ReaderDown<'_> {
    fn drop(&mut self) {
        let restarted = self.0.control("restart", &["reader-host"]);
        if !std::thread::panicking() {
            assert!(restarted.status.success(), "{restarted:?}");
        }
    }
}

/// Which case ran, written past the test harness's capture, so that a passing run shows it.
fn ran(case: &str) {
    writeln!(std::io::stderr(), "sim_retry: {case}").expect("standard error");
}

// verifies: REQ-ORD-19, AC-23
#[test]
fn acceptance_retried_after_a_lost_answer_starts_the_order_once() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve-settled");
    reserve.ready();
    let (key, order, digest) = reserve.quoted("client-order-retry", "session-retry", "100000");

    // Nothing can be delivered from here until the reader host is back.
    let reader_down = ReaderDown::new(&deployment);
    let first = reserve.accept_order(&order, &digest);
    assert_eq!(first.1["status"]["status"], "accepted", "{first:?}");
    let permission = deployment.grant_the_trail();
    // What the trail holds about the order, by the kind of entry. Two kinds grow with no call about the order: the
    // trail's own reads (`check_read`, one for each time this test reads it) and policy's decisions (`decide`), and a
    // third waits on Core's own ticks: the hold of a started order whose route cannot close yet. What a retry must not
    // add is anything else, an acceptance or a charge among it: the order is started once.
    // Core's hold, counted apart: the schedule may record it once more, and no more than once.
    const HELD: &str = "hold: order_refusal no_route_right_now";
    let about = |deployment: &Deployment| {
        let mut kinds = std::collections::BTreeMap::<String, usize>::new();
        for entry in deployment.read_the_trail(&permission) {
            // Core's own schedule holds a started order whose route cannot close now, an unchecked or unreadable network
            // among the reasons, and records that once (`no_route_right_now`, `segments`): it is waiting, not the retry.
            if !entry["entry"].to_string().contains(&order) {
                continue;
            }
            let held = entry["entry"]["what"]["call"] == "order_refusal"
                && entry["entry"]["what"]["class"] == "no_route_right_now";
            let kind = if held {
                HELD.to_owned()
            } else {
                entry["entry"]["what"]["call"].to_string()
            };
            *kinds.entry(kind).or_default() += 1;
        }
        kinds
    };
    let recorded = about(&deployment);
    assert!(
        recorded.contains_key("\"acceptance\""),
        "the trail holds no acceptance of the order: {recorded:?}"
    );

    // A retry's own mark is what it may add to the trail, which is an acceptance again, or a second start of the order.
    // Those are counted; the kinds Core's schedule adds as the order settles are no part of the retry.
    let retries_added_nothing = || {
        let after = about(&deployment);
        for kind in ["\"acceptance\"", "\"order_opened\"", "\"route_chosen\""] {
            assert_eq!(
                after.get(kind),
                recorded.get(kind),
                "a retried acceptance recorded another {kind} of the order: {recorded:?} then {after:?}"
            );
        }
        let held_before = recorded.get(HELD).copied().unwrap_or(0);
        let held_after = after.get(HELD).copied().unwrap_or(0);
        assert!(
            held_after <= held_before + 1,
            "more than one hold recorded for the order: {held_before} then {held_after}"
        );
    };
    let told = || reserve.customer("told", &serde_json::json!({ "key": key }));

    // The answer is lost; the customer sends the same acceptance again, twice, before the order is delivered: told the
    // same acceptance.
    for _ in 0..2 {
        let again = reserve.accept_order(&order, &digest);
        assert_eq!(again, first, "told the same");
    }
    let still = told();
    assert_eq!(still.1["status"]["status"], "accepted", "{still:?}");
    retries_added_nothing();
    ran("retried before delivery: told the same acceptance");

    // The reader host back, the order settles on its own.
    drop(reader_down);
    let until = Instant::now() + Duration::from_secs(90);
    let delivered = loop {
        let now = told();
        if now.1["status"]["status"] == "delivered" {
            break now;
        }
        assert!(
            Instant::now() < until,
            "the order did not settle in 90 s: {now:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    };
    assert_eq!(delivered.1["order"], order.as_str(), "{delivered:?}");
    assert!(
        delivered.1["status"]["evidence"].is_string() && delivered.1["status"]["at"].is_string(),
        "delivered with its evidence and when: {delivered:?}"
    );

    // The same acceptance again, twice, after delivery: told the later status of the same order, as `told` tells it.
    for _ in 0..2 {
        let again = reserve.accept_order(&order, &digest);
        assert_eq!(again, delivered, "told the order's later status");
    }
    retries_added_nothing();
    ran("retried after delivery: told the order delivered");

    // A retried acceptance must not move value twice. The order has settled (delivered), so the trail holds, for each
    // of its segments, exactly one value-moving effect, and the order exactly one acceptance and one `order_opened`.
    let mut effects = std::collections::BTreeMap::<String, usize>::new();
    let (mut acceptances, mut opened) = (0, 0);
    for entry in deployment.read_the_trail(&permission) {
        let what = &entry["entry"]["what"];
        match what["call"].as_str() {
            Some("effect")
                if what["action"]["kind"] == "move_value"
                    && what["action"]["order"] == order.as_str() =>
            {
                *effects
                    .entry(what["action"]["segment"].to_string())
                    .or_default() += 1;
            }
            Some("acceptance") if entry["entry"].to_string().contains(&order) => acceptances += 1,
            Some("order_opened") if entry["entry"].to_string().contains(&order) => opened += 1,
            _ => {}
        }
    }
    assert!(
        !effects.is_empty(),
        "a delivered order has a value-moving effect for each segment"
    );
    assert!(
        effects.values().all(|n| *n == 1),
        "a retried acceptance moved value twice: {effects:?}"
    );
    assert_eq!(
        (acceptances, opened),
        (1, 1),
        "one acceptance and one order_opened: {acceptances}, {opened}"
    );
}
