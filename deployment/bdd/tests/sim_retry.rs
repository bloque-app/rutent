//! An acceptance retried after a lost answer starts the order once, on the deployment (`T-030-02`, step 3d; `T-030-01`'s
//! test of that name, which waited for a quote shown): the customer's acceptance is carried out and its answer lost,
//! the same acceptance sent again, twice, is told the order accepted as before, and the trail holds nothing more
//! about the order for it.
//!
//! It runs after `sim_order` and before `stores_scan`, on the reserve `sim_join` left in force. Fails without a run
//! made with `--sim-guests`.

use rutent_deployment_bdd::Deployment;

// verifies: REQ-ORD-19, AC-23
#[test]
fn acceptance_retried_after_a_lost_answer_starts_the_order_once() {
    let deployment = Deployment::from_env();
    deployment.up();
    let reserve = deployment.sim("sim-reserve");
    reserve.ready();
    let (_, order, digest) = reserve.quoted("client-order-retry", "session-retry", "100000");

    let first = reserve.accept_order(&order, &digest);
    assert_eq!(first.1["status"]["status"], "accepted", "{first:?}");
    let permission = deployment.grant_the_trail();
    // What the trail holds about the order, by the kind of entry. Two kinds grow with no call about the order: the
    // trail's own reads (`check_read`, one for each time this test reads it) and policy's decisions (`decide`), and a
    // third waits on Core's own ticks: the hold of a started order whose route cannot close yet. What a retry must not
    // add is anything else, an acceptance or a charge among it: the order is started once.
    const OURS: [&str; 2] = ["\"check_read\"", "\"decide\""];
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
    let mut after = about(&deployment);
    let mut before = recorded.clone();
    for kind in OURS {
        before.remove(kind);
        after.remove(kind);
    }
    let held_before = before.remove(HELD).unwrap_or(0);
    let held_after = after.remove(HELD).unwrap_or(0);
    assert!(
        held_after <= held_before + 1,
        "more than one hold recorded for the order: {held_before} then {held_after}"
    );
    // The entries of a kind the order's trail did not hold before the retries, whole, so a failure names what was
    // recorded and why: Core's own schedule writes about an accepted order too (a route guard's refusal, `segments`), and
    // nothing in the counts says which wrote it.
    let added: Vec<serde_json::Value> = deployment
        .read_the_trail(&permission)
        .into_iter()
        .filter(|e| e["entry"].to_string().contains(&order))
        .filter(|e| !recorded.contains_key(&e["entry"]["what"]["call"].to_string()))
        .collect();
    assert_eq!(
        after,
        before,
        "a retried acceptance recorded something more about the order: {recorded:?} then {:?}; the entries of the new kinds: {added:#?}",
        about(&deployment)
    );
}
