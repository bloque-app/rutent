//! An acceptance retried after a lost answer starts the order once, on the deployment (`T-030-02`, step 3d; `T-030-01`'s
//! test of that name, which waited for a quote shown): the customer's acceptance is carried out and its answer lost,
//! the same acceptance sent again, twice, is told the order accepted as before, and the trail holds nothing more
//! about the order for it.
//!
//! It runs after `sim_order` and before `stores_scan`, on the reserve `sim_join` left in force. Fails without a run
//! made with `--sim-guests`.

use std::time::{Duration, Instant};

use rutent_deployment_bdd::Deployment;

// verifies: REQ-ORD-19, AC-23
#[test]
fn acceptance_retried_after_a_lost_answer_starts_the_order_once() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve-settled");
    reserve.ready();
    let (key, order, digest) = reserve.quoted("client-order-retry", "session-retry", "100000");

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

    // The answer is lost; the customer sends the same acceptance again, twice.
    for _ in 0..2 {
        let again = reserve.accept_order(&order, &digest);
        assert_eq!(again, first, "told the same");
    }
    // The order now settles on its own (its movements are recorded on the ledger's network and read there, so the
    // trail gains a settlement's entries while this test runs): a retry's own mark is what it may add, which is an
    // acceptance again, or a second start of the order. Those are counted; the kinds Core's schedule adds as the order
    // settles are no part of the retry.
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

    // A retried acceptance must not move value twice. Once the order has settled (delivered), the trail holds, for each
    // of its segments, exactly one value-moving effect, and the order exactly one acceptance and one `order_opened`.
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        let told = reserve.customer("told", &serde_json::json!({ "key": key }));
        if told.1["status"]["status"] == "delivered" {
            break;
        }
        assert!(
            Instant::now() < until,
            "the order did not settle in 90 s: {told:?}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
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
