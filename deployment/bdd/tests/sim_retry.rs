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
    // What the trail holds about the order, by the kind of entry. Each call is decided by policy and the decision is
    // recorded, so a retry adds its own `decide` entry; what it must not add is anything else (an effect, an
    // acceptance): the order is started once.
    let about = |deployment: &Deployment| {
        let mut kinds = std::collections::BTreeMap::<String, usize>::new();
        for entry in deployment.read_the_trail(&permission) {
            if entry["entry"].to_string().contains(&order) {
                *kinds
                    .entry(entry["entry"]["what"]["call"].to_string())
                    .or_default() += 1;
            }
        }
        kinds
    };
    let recorded = about(&deployment);
    assert!(
        recorded.keys().any(|kind| kind != "\"decide\""),
        "the trail holds no more than decisions about the order: {recorded:?}"
    );

    // The answer is lost; the customer sends the same acceptance again, twice.
    for _ in 0..2 {
        let again = reserve.accept_order(&order, &digest);
        assert_eq!(again, first, "told the same");
    }
    let mut after = about(&deployment);
    let mut before = recorded.clone();
    before.remove("\"decide\"");
    after.remove("\"decide\"");
    assert_eq!(
        after,
        before,
        "a retried acceptance recorded more than its decision about the order: {recorded:?} then {:?}",
        about(&deployment)
    );
}
