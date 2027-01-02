//! The router-api contract's tests: its schemas against its fixtures, and its Rust types against its schemas
//! (`DEC-4`, `T-004-01`).

use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::{Registry, Validator};
use rutent_contracts::router_api::{
    Candidate, CatalogueSnapshot, FigureValue, HeldQuote, Id, NonEmpty, Operation, Part,
    PolicyBounds, RecordedDecision, Request, SettlementTimes, StatedTerms, VERSION,
};
use rutent_contracts::rule_switch::without_rule;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The contract's shapes; each has `schemas/<shape>.schema.json` and the `$id` `urn:rutent:router-api:<shape>`.
const SHAPES: [&str; 10] = [
    "common",
    "request",
    "catalogue-snapshot",
    "policy-bounds",
    "operation",
    "candidate",
    "decision-record",
    "stated-terms",
    "settlement-times",
    "held-quote",
];

/// The invalid fixtures that still break a second rule beside the one they name, each with that second rule: read with
/// its own rule switched off, the fixture is refused by this one. The milestone reviewer's Low on fixtures pinned by
/// their first refusal (`T-020-45` (6), `T-020-54`) holds router-api's fixtures to one rule each; these are the ones
/// not yet made to, pinned as they are so the list can only shrink: the test fails when one of them is mended or
/// when another joins. `T-020-54`'s gap, in F-020's notes.
const ALSO_BREAK: [(&str, &str); 14] = [
    (
        "decision-record-batched-payout-naming-an-operation-before-the-last",
        "a batched-payout reason names a deposit at a reserve tuple that pays out in batches",
    ),
    (
        "candidate-with-a-gap-between-operations",
        "each operation of a part takes in what the one before it delivered",
    ),
    (
        "decision-record-void-reason-naming-a-statement-valid-here",
        "a stale, void or voided statement drops its candidate only where no usable answer covers its operation",
    ),
    (
        "decision-record-drop-reason-naming-a-figure-its-candidate-does-not-cite",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-quote-voided-by-a-condition-it-does-not-name",
        "a stale, void or voided statement drops its candidate only where no usable answer covers its operation",
    ),
    (
        "decision-record-quote-voided-by-an-unchanged-amount",
        "a stale, void or voided statement drops its candidate only where no usable answer covers its operation",
    ),
    (
        "decision-record-operation-citing-another-providers-tuple",
        "every operation cites a tuple with its own two ends",
    ),
    (
        "decision-record-operation-citing-a-tuple-with-other-ends",
        "every other figure an operation cites names the operation's own tuple",
    ),
    (
        "decision-record-over-a-ceiling-at-other-decimals",
        "an over-ceiling reason names a ceiling the candidate passes",
    ),
    (
        "decision-record-refused-dry-run-moved-to-the-deposit",
        "every dry run an operation cites is for its amount in",
    ),
    (
        "decision-record-over-a-ceiling-the-bounds-lack",
        "an over-ceiling reason names a ceiling the candidate passes",
    ),
    (
        "decision-record-no-price-naming-an-operation-before-the-last",
        "a no-price reason names an operation whose tuple the snapshot holds no price for, and which cites none",
    ),
    (
        "decision-record-confirmed-by-an-answer-made-before-the-shortlist",
        "the choice round chooses only a candidate whose every operation is confirmed",
    ),
    (
        "decision-record-refining-a-shortlist-taken-after-its-snapshot",
        "a confirming answer is made at or after the shortlist round it refines",
    ),
];

/// The invalid fixtures whose rule can't be switched off, because the check returns where it can't go on (a
/// `let ... else`, a match arm, a rule whose refusal stands for a value the rest needs): read with the rule "off", the
/// fixture is refused by it still, so the fixture is not shown to break that rule alone. Pinned the same way.
const UNSWITCHABLE: [&str; 7] = [
    "held-quote-of-a-record-choosing-nothing",
    "decision-record-naming-a-call-without-its-calls-figure",
    "decision-record-citing-a-calls-figure-and-naming-no-call",
    "catalogue-snapshot-price-for-a-missing-figure",
    "catalogue-snapshot-price-of-a-price",
    "decision-record-stale-reason-naming-a-missing-figure",
    "decision-record-operation-citing-no-tuple",
];

/// Invalid fixtures the schemas accept and the Rust types refuse, each with the refusal it must give. Every other
/// invalid fixture is listed in `SCHEMA_RULES`.
const RUST_RULES: [(&str, &str); 137] = [
    (
        "policy-bounds-naming-an-older-protocol-version-twice",
        "each older protocol version is named once and is not the current one",
    ),
    (
        "policy-bounds-whose-older-protocol-version-is-the-current-one",
        "each older protocol version is named once and is not the current one",
    ),
    (
        "decision-record-batching-deposit-ending-a-kept-candidate",
        "a kept or outranked candidate doesn't end a part on a deposit at a reserve tuple that pays out in batches",
    ),
    (
        "decision-record-batched-payout-at-a-tuple-paying-per-order",
        "a batched-payout reason names a deposit at a reserve tuple that pays out in batches",
    ),
    (
        "decision-record-batched-payout-naming-an-operation-before-the-last",
        "a batched-payout reason names its part's last operation",
    ),
    (
        "decision-record-batched-payout-naming-an-earlier-deposit-at-a-batching-reserve",
        "a batched-payout reason names its part's last operation",
    ),
    (
        "policy-bounds-two-slippage-limits-for-one-tuple",
        "there is at most one slippage limit per tuple",
    ),
    (
        "policy-bounds-operator-fee-above-the-whole",
        "the operator's fee takes at most the whole of what arrives in proportion",
    ),
    (
        "decision-record-without-a-slippage-limit-for-an-exchange-settling-within-three-days",
        "every exchange tuple settling within three days has a slippage limit in the bounds",
    ),
    (
        "settlement-times-settled-before-started",
        "a segment settles at or after it starts",
    ),
    (
        "held-quote-valid-until-before-its-snapshot",
        "a held quote's validity is at or after its record's snapshot",
    ),
    (
        "held-quote-of-a-record-choosing-nothing",
        "a held quote's record chose a candidate",
    ),
    (
        "held-quote-valid-until-past-its-quotes-figures",
        "a held quote's validity is no later than the earliest expiry of the figures its quote cites",
    ),
    (
        "decision-record-naming-an-undeclared-call",
        "every call an operation names is one its provider's module declares",
    ),
    (
        "decision-record-naming-a-call-to-a-provider-off-its-part",
        "every call an operation names is to the provider of another operation of its part",
    ),
    (
        "decision-record-naming-a-call-without-its-calls-figure",
        "an operation cites one calls figure when it names a call, and none otherwise",
    ),
    (
        "decision-record-citing-a-calls-figure-and-naming-no-call",
        "an operation cites one calls figure when it names a call, and none otherwise",
    ),
    (
        "decision-record-naming-calls-of-another-release",
        "an operation's calls come from its own module release's calls figure",
    ),
    (
        "catalogue-snapshot-calls-figure-calling-its-own-provider",
        "a calls figure names no call to its own provider",
    ),
    (
        "catalogue-snapshot-calls-figure-listing-a-callee-twice",
        "a calls figure lists each callee once",
    ),
    (
        "catalogue-snapshot-two-calls-figures-for-one-provider",
        "a snapshot holds at most one calls figure per provider",
    ),
    (
        "operation-naming-a-call-to-its-own-provider",
        "an operation names no call to its own provider",
    ),
    (
        "operation-exchange-across-two-nodes",
        "an exchange stays at one node",
    ),
    (
        "operation-route-within-one-node",
        "a route runs between two different nodes",
    ),
    (
        "operation-route-changing-its-asset",
        "a route keeps its asset",
    ),
    (
        "operation-fee-above-amount-in",
        "an operation's fee is at most its amount in",
    ),
    (
        "operation-fee-in-another-asset",
        "an operation's fee is in its from asset",
    ),
    (
        "candidate-with-a-gap-between-operations",
        "each operation of a part starts where the one before it ended",
    ),
    (
        "candidate-taking-in-more-than-delivered",
        "each operation of a part takes in what the one before it delivered",
    ),
    (
        "candidate-outside-band-naming-no-operation",
        "an outside-band or unconfirmed reason names an operation of its candidate",
    ),
    (
        "candidate-outranked-by-itself",
        "a candidate isn't outranked by itself",
    ),
    (
        "policy-bounds-two-ceilings-for-one-provider-and-asset",
        "there is at most one ceiling per provider or publisher and asset",
    ),
    (
        "catalogue-snapshot-figure-id-twice",
        "figure ids are unique in a snapshot",
    ),
    (
        "catalogue-snapshot-two-exposures-for-one-provider-and-asset",
        "there is at most one exposure per provider and asset",
    ),
    (
        "catalogue-snapshot-price-for-a-missing-figure",
        "a figure names a tuple figure of its snapshot",
    ),
    (
        "catalogue-snapshot-price-of-a-price",
        "a figure names a tuple figure of its snapshot",
    ),
    (
        "catalogue-snapshot-price-from-another-provider",
        "a figure about a tuple is from its tuple's provider and publisher",
    ),
    (
        "catalogue-snapshot-ramp-price-with-a-rate",
        "a price states a rate exactly when its tuple is an exchange's",
    ),
    (
        "catalogue-snapshot-exchange-price-without-a-rate",
        "a price states a rate exactly when its tuple is an exchange's",
    ),
    (
        "catalogue-snapshot-levels-out-of-order",
        "levels' bounds strictly increase",
    ),
    (
        "catalogue-snapshot-quote-by-another-maker",
        "a statement's maker is its figure's provider",
    ),
    (
        "catalogue-snapshot-quote-fee-in-another-asset",
        "a quote's fee is in its tuple's input asset",
    ),
    (
        "catalogue-snapshot-quote-fee-above-amount-in",
        "a quote's fee is at most its amount in",
    ),
    (
        "catalogue-snapshot-dry-run-for-another-kind-of-operation",
        "a dry run answers for its tuple's kind of operation",
    ),
    (
        "catalogue-snapshot-accepted-dry-run-without-validity",
        "a statement figure's validity runs from its making to its valid_until, rounded down",
    ),
    (
        "catalogue-snapshot-refused-dry-run-stating-a-validity",
        "a statement figure's validity runs from its making to its valid_until, rounded down",
    ),
    (
        "catalogue-snapshot-quote-age-unlike-its-making",
        "a statement figure's age runs from its making to the snapshot, rounded up",
    ),
    (
        "catalogue-snapshot-quote-validity-unlike-its-valid-until",
        "a statement figure's validity runs from its making to its valid_until, rounded down",
    ),
    (
        "catalogue-snapshot-quote-made-after-the-snapshot",
        "a statement figure's age runs from its making to the snapshot, rounded up",
    ),
    (
        "catalogue-snapshot-quote-age-rounded-down",
        "a statement figure's age runs from its making to the snapshot, rounded up",
    ),
    (
        "catalogue-snapshot-quote-validity-rounded-up",
        "a statement figure's validity runs from its making to its valid_until, rounded down",
    ),
    (
        "catalogue-snapshot-dry-run-by-another-maker",
        "a statement's maker is its figure's provider",
    ),
    (
        "decision-record-candidate-id-twice",
        "candidate ids are unique in a decision record",
    ),
    (
        "decision-record-chosen-not-a-candidate",
        "the chosen candidate is in the record",
    ),
    (
        "decision-record-chosen-candidate-with-a-drop-reason",
        "every candidate but the chosen one has a drop reason, and the chosen one has none",
    ),
    (
        "decision-record-candidate-without-a-drop-reason",
        "every candidate but the chosen one has a drop reason, and the chosen one has none",
    ),
    (
        "decision-record-part-not-starting-at-the-origin",
        "every part starts at the request's origin",
    ),
    (
        "decision-record-part-not-ending-at-the-destination",
        "every part ends at the request's destination",
    ),
    (
        "decision-record-parts-not-adding-up",
        "a candidate's parts add up to the request's amount",
    ),
    (
        "decision-record-operation-citing-a-missing-figure",
        "every figure an operation names is in the snapshot",
    ),
    (
        "decision-record-stale-reason-naming-a-missing-figure",
        "every figure a drop reason names is in the snapshot",
    ),
    (
        "decision-record-outranked-by-a-missing-candidate",
        "an outranking candidate is in the record",
    ),
    (
        "decision-record-void-reason-naming-a-statement-valid-here",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-chosen-candidate-using-a-void-statement",
        "a kept candidate uses no void statement",
    ),
    (
        "decision-record-stale-reason-naming-a-fresh-figure",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-drop-reason-naming-a-figure-its-candidate-does-not-cite",
        "a drop reason names a figure its candidate cites",
    ),
    (
        "decision-record-ineligible-on-a-yes-judgement",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-dry-run-refused-on-an-accepted-dry-run",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-quote-voided-by-a-condition-it-does-not-name",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-quote-voided-by-an-unchanged-amount",
        "a drop reason's figure supports the drop",
    ),
    (
        "decision-record-unconfirmed-naming-a-confirmed-operation",
        "an unconfirmed reason names an operation the choice round finds unconfirmed",
    ),
    (
        "decision-record-unconfirmed-in-a-shortlist-round",
        "an unconfirmed reason names an operation the choice round finds unconfirmed",
    ),
    (
        "decision-record-choosing-an-unconfirmed-candidate",
        "the choice round chooses only a candidate whose every operation is confirmed",
    ),
    (
        "decision-record-chosen-candidate-using-a-stale-figure",
        "a kept candidate uses no figure past its validity",
    ),
    (
        "decision-record-operation-citing-another-providers-tuple",
        "every operation cites a tuple of its own provider",
    ),
    (
        "decision-record-operation-citing-a-tuple-with-other-ends",
        "every operation cites a tuple with its own two ends",
    ),
    (
        "decision-record-operation-citing-no-tuple",
        "every operation cites one tuple figure",
    ),
    (
        "decision-record-over-a-ceiling-at-other-decimals",
        "every ceiling a drop reason names is in the bounds",
    ),
    (
        "decision-record-refused-dry-run-moved-to-the-deposit",
        "every other figure an operation cites names the operation's own tuple",
    ),
    (
        "decision-record-ineligible-judgement-moved-to-the-withdrawal",
        "every other figure an operation cites names the operation's own tuple",
    ),
    (
        "decision-record-price-of-another-tuple",
        "every other figure an operation cites names the operation's own tuple",
    ),
    (
        "decision-record-chosen-candidate-citing-a-judgement-of-no",
        "a kept candidate cites no refused dry run and no judgement of no",
    ),
    (
        "decision-record-shortlisted-candidate-citing-a-refused-dry-run",
        "a kept candidate cites no refused dry run and no judgement of no",
    ),
    (
        "decision-record-operation-citing-no-price",
        "every operation cites one price, for its own tuple",
    ),
    (
        "decision-record-dry-run-cited-at-another-amount",
        "every dry run an operation cites is for its amount in",
    ),
    (
        "catalogue-snapshot-exposure-under-another-publisher",
        "every provider has one publisher across the snapshot",
    ),
    (
        "catalogue-snapshot-disagreeing-dry-runs",
        "dry-run answers for one tuple and amount agree",
    ),
    (
        "catalogue-snapshot-disagreeing-judgements",
        "eligibility judgements of one subject and class for one tuple agree",
    ),
    (
        "catalogue-snapshot-tuple-listed-twice",
        "a snapshot holds one tuple figure per provider and ends",
    ),
    (
        "catalogue-snapshot-second-price-for-a-tuple",
        "a snapshot holds at most one price per tuple",
    ),
    (
        "catalogue-snapshot-one-relying-providers-judgements-about-two-subjects",
        "all judgements about one relying provider's tuples are about one subject",
    ),
    (
        "catalogue-snapshot-second-verifier-bringing-another-subject-to-a-tuple",
        "all judgements about one relying provider's tuples are about one subject",
    ),
    (
        "catalogue-snapshot-fresh-quote-meeting-a-refused-dry-run",
        "dry-run answers for one tuple and amount agree",
    ),
    (
        "catalogue-snapshot-accepted-dry-run-for-another-amount",
        "an accepted dry run states the amount its figure records",
    ),
    (
        "decision-record-chosen-operation-claiming-a-lower-fee-than-its-quote",
        "the choice round chooses only a candidate whose every operation is confirmed",
    ),
    (
        "decision-record-chosen-operation-claiming-more-than-its-quote-delivers",
        "the choice round chooses only a candidate whose every operation is confirmed",
    ),
    (
        "decision-record-choosing-a-gross-deposit-stated-as-its-answer",
        "the choice round chooses only a candidate whose every operation is confirmed",
    ),
    (
        "decision-record-below-floor-without-a-floor",
        "a below-floor reason names a candidate that leaves the customer less than the floor after the operator's fee",
    ),
    (
        "decision-record-below-floor-for-a-candidate-that-arrives-above-it",
        "a below-floor reason names a candidate that leaves the customer less than the floor after the operator's fee",
    ),
    (
        "decision-record-below-floor-for-a-candidate-the-operator-s-fee-leaves-above-it",
        "a below-floor reason names a candidate that leaves the customer less than the floor after the operator's fee",
    ),
    (
        "decision-record-chosen-candidate-below-the-floor-after-the-operator-s-fee",
        "a kept candidate leaves the customer at least the floor after the operator's fee",
    ),
    (
        "decision-record-no-positive-outcome-for-a-candidate-that-arrives",
        "a no-positive-outcome reason names a candidate with a part that arrives with nothing",
    ),
    (
        "decision-record-over-a-ceiling-it-stays-under",
        "an over-ceiling reason names a ceiling the candidate passes",
    ),
    (
        "decision-record-excluded-without-an-exclusion",
        "an excluded-by-policy reason names a candidate that uses an excluded provider or tuple",
    ),
    (
        "decision-record-outside-band-for-an-operation-within-it",
        "an outside-band reason names an operation outside its tuple's bands or levels",
    ),
    (
        "decision-record-chosen-candidate-below-the-floor",
        "a kept candidate leaves the customer at least the floor after the operator's fee",
    ),
    (
        "decision-record-chosen-candidate-over-a-ceiling",
        "a kept candidate passes no ceiling",
    ),
    (
        "decision-record-chosen-candidate-using-an-excluded-provider",
        "a kept candidate uses no excluded provider or tuple",
    ),
    (
        "decision-record-chosen-candidate-outside-a-band",
        "a kept candidate's every operation is within its tuple's bands and levels",
    ),
    (
        "decision-record-chosen-candidate-over-the-hop-limit",
        "a kept candidate keeps within the part and hop limits",
    ),
    (
        "decision-record-over-a-ceiling-the-bounds-lack",
        "every ceiling a drop reason names is in the bounds",
    ),
    (
        "decision-record-shortlisted-candidate-with-a-part-arriving-with-nothing",
        "a kept candidate arrives with something in every part",
    ),
    (
        "decision-record-chosen-candidate-over-a-ceiling-on-what-it-produces",
        "a kept candidate passes no ceiling",
    ),
    (
        "decision-record-unconfirmed-leaving-its-quote-uncited",
        "every operation cites every usable answer and judgement about its tuple at its amount in",
    ),
    (
        "decision-record-choice-leaving-a-judgement-of-no-uncited",
        "every operation cites every usable answer and judgement about its tuple at its amount in",
    ),
    (
        "decision-record-operation-citing-a-quote-at-another-amount",
        "a fresh quote an operation cites is for its amount in",
    ),
    (
        "decision-record-usable-answers-for-one-amount-disagreeing",
        "usable accepted answers for one tuple and amount agree on their fee and amount out",
    ),
    (
        "decision-record-stale-reason-on-an-operation-a-usable-answer-covers",
        "a stale, void or voided statement drops its candidate only where no usable answer covers its operation",
    ),
    (
        "decision-record-quote-voided-on-an-operation-a-usable-answer-covers",
        "a stale, void or voided statement drops its candidate only where no usable answer covers its operation",
    ),
    (
        "decision-record-quote-voided-citing-a-second-quote-at-another-amount",
        "a fresh quote an operation cites is for its amount in",
    ),
    (
        "decision-record-beyond-levels-naming-an-operation-before-the-last",
        "a beyond-levels reason names its part's last operation, which arrives with nothing",
    ),
    (
        "decision-record-beyond-levels-with-something-out",
        "a beyond-levels reason names its part's last operation, which arrives with nothing",
    ),
    (
        "decision-record-beyond-levels-within-the-levels",
        "a beyond-levels reason names an operation whose net is above its price's last level",
    ),
    (
        "decision-record-no-price-for-a-tuple-the-snapshot-prices",
        "a no-price reason names an operation whose tuple the snapshot holds no price for, and which cites none",
    ),
    (
        "decision-record-no-price-naming-an-operation-before-the-last",
        "a no-price reason names its part's last operation, which states a fee of 0 and arrives with nothing",
    ),
    (
        "decision-record-no-price-stating-a-fee",
        "a no-price reason names its part's last operation, which states a fee of 0 and arrives with nothing",
    ),
    (
        "decision-record-fee-above-amount-stating-a-lower-fee",
        "a fee-above-amount reason names its part's last operation, which states its amount in as its fee and arrives with nothing",
    ),
    (
        "decision-record-fee-above-amount-with-something-out",
        "a fee-above-amount reason names its part's last operation, which states its amount in as its fee and arrives with nothing",
    ),
    (
        "decision-record-fee-above-amount-on-an-operation-a-usable-answer-covers",
        "a fee-above-amount reason names an operation that cites no usable answer at its amount in",
    ),
    (
        "decision-record-nothing-delivered-with-something-out",
        "a nothing-delivered reason names its part's last operation, which arrives with nothing",
    ),
    (
        "decision-record-nothing-delivered-naming-an-operation-before-the-last",
        "a nothing-delivered reason names its part's last operation, which arrives with nothing",
    ),
    (
        "decision-record-nothing-delivered-at-the-destination",
        "a nothing-delivered reason names an operation short of the destination",
    ),
    (
        "candidate-fee-above-amount-naming-no-operation",
        "a fee-above-amount reason names its part's last operation, which states its amount in as its fee and arrives with nothing",
    ),
    (
        "decision-record-confirmed-by-an-answer-made-before-the-shortlist",
        "a confirming answer is made at or after the shortlist round it refines",
    ),
    (
        "decision-record-judgement-of-no-made-before-the-shortlist-left-uncited",
        "every operation cites every usable answer and judgement about its tuple at its amount in",
    ),
    (
        "decision-record-judgement-of-no-between-the-shortlist-and-the-answers-left-uncited",
        "every operation cites every usable answer and judgement about its tuple at its amount in",
    ),
    (
        "decision-record-refining-a-shortlist-taken-after-its-snapshot",
        "a choice round refines a shortlist round taken at or before its own snapshot",
    ),
];

/// Invalid fixtures the schemas reject, each with the exact (instance location, keyword) pairs of the one rule it
/// breaks, without repeats.
const SCHEMA_RULES: [(&str, &[(&str, &str)]); 89] = [
    ("policy-bounds-without-operator-fee", &[("", "required")]),
    ("policy-bounds-without-slippage-limits", &[("", "required")]),
    (
        "policy-bounds-slippage-limit-beyond-ten-thousand-bps",
        &[("/slippage_limits/0/max_bps", "maximum")],
    ),
    (
        "decision-record-ranking-net-of-the-operator-s-fee",
        &[("/statement/ranking", "enum")],
    ),
    ("stated-terms-without-stated-at", &[("", "required")]),
    ("stated-terms-without-a-tuple", &[("", "required")]),
    (
        "settlement-times-without-declared-seconds",
        &[("", "required")],
    ),
    ("held-quote-without-validity", &[("", "required")]),
    (
        "catalogue-snapshot-calls-figure-asking-for-a-holding-balance",
        &[("/figures/37/value/calls/0/kinds/1", "not")],
    ),
    (
        "operation-naming-a-call-for-a-holding-balance",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-a-status-question",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-an-inner-segments-query",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-a-hand-on-start",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-a-pay-in-instructions-request",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-a-pay-in-confirmation",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-an-observation",
        &[("/calls/0/kind", "not")],
    ),
    (
        "operation-naming-a-call-for-an-information-answer",
        &[("/calls/0/kind", "not")],
    ),
    (
        "catalogue-snapshot-calls-figure-asking-for-a-hold",
        &[("/figures/37/value/calls/0/kinds/1", "not")],
    ),
    (
        "catalogue-snapshot-calls-figure-from-the-operator",
        &[("/figures/37/origin/kind", "const")],
    ),
    (
        "catalogue-snapshot-calls-figure-with-validity",
        &[("/figures/37", "not")],
    ),
    (
        "catalogue-snapshot-calls-figure-calling-no-kind",
        &[("/figures/37/value/calls/0/kinds", "minItems")],
    ),
    (
        "catalogue-snapshot-calls-figure-of-an-unknown-kind-of-call",
        &[("/figures/37/value/calls/0/kinds/0", "enum")],
    ),
    (
        "catalogue-snapshot-calls-figure-listing-a-kind-twice",
        &[("/figures/37/value/calls/0/kinds", "uniqueItems")],
    ),
    (
        "operation-naming-an-empty-list-of-calls",
        &[("/calls", "minItems")],
    ),
    (
        "operation-naming-a-call-twice",
        &[("/calls", "uniqueItems")],
    ),
    (
        "operation-naming-a-call-of-an-unknown-kind",
        &[("/calls/0/kind", "enum")],
    ),
    (
        "operation-naming-a-call-without-its-kind",
        &[("/calls/0", "required")],
    ),
    (
        "operation-citing-a-figure-twice",
        &[("/figures", "uniqueItems")],
    ),
    (
        "candidate-dropped-for-an-unknown-reason",
        &[("/dropped/reason", "enum")],
    ),
    ("candidate-dropped-null", &[("/dropped", "type")]),
    (
        "candidate-no-price-naming-no-operation",
        &[("/dropped", "required")],
    ),
    (
        "candidate-over-a-ceiling-of-no-scope",
        &[("/dropped", "required")],
    ),
    (
        "candidate-part-without-operations",
        &[("/parts/0/operations", "minItems")],
    ),
    (
        "candidate-with-an-untyped-operation",
        &[("/parts/0/operations/1", "required")],
    ),
    ("candidate-without-parts", &[("/parts", "minItems")]),
    (
        "catalogue-snapshot-age-beyond-a-safe-integer",
        &[("/figures/0/age_seconds", "maximum")],
    ),
    (
        "catalogue-snapshot-age-negative",
        &[("/figures/0/age_seconds", "minimum")],
    ),
    (
        "catalogue-snapshot-dry-run-of-an-unknown-outcome",
        &[("/figures/15/value/result/statement/outcome/status", "enum")],
    ),
    (
        "catalogue-snapshot-eligibility-figure-without-validity",
        &[("/figures/17", "required")],
    ),
    (
        "catalogue-snapshot-exposure-from-a-provider",
        &[("/figures/14/origin/kind", "const")],
    ),
    (
        "catalogue-snapshot-figure-of-an-unknown-kind",
        &[("/figures/1/value/kind", "enum")],
    ),
    (
        "catalogue-snapshot-figure-validity-null",
        &[("/figures/0/valid_for_seconds", "type")],
    ),
    (
        "catalogue-snapshot-figure-without-age",
        &[("/figures/0", "required")],
    ),
    (
        "catalogue-snapshot-figure-without-origin",
        &[("/figures/0", "required")],
    ),
    (
        "catalogue-snapshot-fresh-quote-of-a-refusal",
        &[("/figures/6/value/quote/statement/outcome/status", "const")],
    ),
    (
        "catalogue-snapshot-levels-empty",
        &[("/figures/9/value/rate/levels", "minItems")],
    ),
    (
        "catalogue-snapshot-origin-without-module-version",
        &[("/figures/0/origin", "required")],
    ),
    (
        "catalogue-snapshot-origin-without-publisher",
        &[("/figures/0/origin", "required")],
    ),
    (
        "catalogue-snapshot-quote-figure-without-validity",
        &[("/figures/6", "required")],
    ),
    (
        "catalogue-snapshot-quote-of-another-shape",
        &[("/figures/6/value/quote/shape", "const")],
    ),
    (
        "catalogue-snapshot-quote-slippage-beyond-ten-thousand-bps",
        &[(
            "/figures/6/value/quote/statement/outcome/slippage/max_bps",
            "maximum",
        )],
    ),
    (
        "catalogue-snapshot-quote-voided-by-an-unknown-condition",
        &[(
            "/figures/6/value/quote/statement/outcome/voided_by/0",
            "enum",
        )],
    ),
    (
        "catalogue-snapshot-quote-voided-by-nothing",
        &[(
            "/figures/6/value/quote/statement/outcome/voided_by",
            "minItems",
        )],
    ),
    (
        "catalogue-snapshot-quote-voided-twice-by-one-condition",
        &[(
            "/figures/6/value/quote/statement/outcome/voided_by",
            "uniqueItems",
        )],
    ),
    (
        "catalogue-snapshot-quote-with-a-rate-but-no-slippage",
        &[("/figures/6/value/quote/statement/outcome", "required")],
    ),
    (
        "catalogue-snapshot-quote-without-direction",
        &[("/figures/6/value/quote/statement/outcome", "required")],
    ),
    (
        "catalogue-snapshot-quote-without-envelope",
        &[
            ("/figures/6/value/quote", "additionalProperties"),
            ("/figures/6/value/quote", "required"),
        ],
    ),
    (
        "catalogue-snapshot-quote-without-settlement-time",
        &[("/figures/6/value/quote/statement/outcome", "required")],
    ),
    (
        "catalogue-snapshot-quote-without-signature",
        &[("/figures/6/value/quote", "required")],
    ),
    (
        "catalogue-snapshot-quote-without-valid-until",
        &[("/figures/6/value/quote/statement/outcome", "required")],
    ),
    (
        "catalogue-snapshot-quote-without-void-conditions",
        &[("/figures/6/value/quote/statement/outcome", "required")],
    ),
    (
        "catalogue-snapshot-rate-as-a-bare-number",
        &[
            ("/figures/5/value/rate/rate", "not"),
            ("/figures/5/value/rate/rate", "type"),
        ],
    ),
    (
        "catalogue-snapshot-taken-at-second-sixty",
        &[("/taken_at", "pattern")],
    ),
    (
        "catalogue-snapshot-tuple-from-the-operator",
        &[("/figures/0/origin/kind", "const")],
    ),
    ("catalogue-snapshot-without-taken-at", &[("", "required")]),
    (
        "decision-record-chosen-null",
        &[("/statement/chosen", "type")],
    ),
    ("decision-record-of-another-shape", &[("/shape", "const")]),
    (
        "decision-record-shortlist-round-choosing",
        &[("/statement", "not")],
    ),
    ("decision-record-without-envelope", &[("", "required")]),
    (
        "decision-record-without-router-version",
        &[("/statement", "required")],
    ),
    (
        "decision-record-without-snapshot",
        &[("/statement", "required")],
    ),
    (
        "operation-amount-with-a-fraction",
        &[("/amount_in", "pattern")],
    ),
    ("operation-citing-no-figure", &[("/figures", "minItems")]),
    ("operation-fee-as-a-bare-amount", &[("/fee", "type")]),
    ("operation-of-an-unknown-kind", &[("/kind", "enum")]),
    (
        "operation-with-an-extra-field",
        &[("", "unevaluatedProperties")],
    ),
    (
        "operation-withdrawal-into-an-outer-node",
        &[("/to/node", "type")],
    ),
    (
        "policy-bounds-excluding-a-provider-twice",
        &[("/excluded_providers", "uniqueItems")],
    ),
    ("policy-bounds-with-no-hops", &[("/max_hops", "minimum")]),
    ("policy-bounds-without-ceilings", &[("", "required")]),
    ("policy-bounds-without-deployment", &[("", "required")]),
    (
        "policy-bounds-without-protocol-version",
        &[("", "required")],
    ),
    ("request-amount-zero", &[("/amount", "pattern")]),
    (
        "request-choice-round-refining-nothing",
        &[("/round", "required")],
    ),
    ("request-floor-null", &[("/floor", "type")]),
    (
        "request-objective-as-a-bare-string",
        &[("/objective", "type")],
    ),
    (
        "request-of-an-unknown-objective",
        &[("/objective/kind", "enum")],
    ),
    ("request-without-objective", &[("", "required")]),
    ("request-without-round", &[("", "required")]),
];

/// Invalid fixtures the Rust types accept on purpose, each with its reason. Empty: every rule the schemas state
/// is also held by a Rust field type or a `check` that deserialising runs (`DEC-4`).
const ACCEPTED_BY_RUST_ON_PURPOSE: [&str; 0] = [];

/// The shapes whose invalid fixtures are made, not copied: each is a valid fixture of its shape with a patch,
/// `fixtures/patches/<name>.json`, so the one rule it breaks is the patch. The others are small and hand-written.
const PATCHED_SHAPES: [&str; 2] = ["catalogue-snapshot", "decision-record"];

/// Set to rewrite each patched invalid fixture from its base and patch, where it differs, instead of comparing.
const WRITE_FIXTURES: &str = "RUTENT_WRITE_FIXTURES";

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn contract_dir() -> PathBuf {
    contracts_dir().join("router-api")
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn schema(shape: &str) -> Value {
    read_json(
        &contract_dir()
            .join("schemas")
            .join(format!("{shape}.schema.json")),
    )
}

fn urn(shape: &str) -> String {
    format!("urn:rutent:router-api:{shape}")
}

/// Every schema of another contract's directory, by `$id`.
fn schemas_of(contract: &str) -> Vec<(String, Value)> {
    let dir = contracts_dir().join(contract).join("schemas");
    let mut out: Vec<(String, Value)> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".schema.json"))
        .map(|p| {
            let schema = read_json(&p);
            let id = schema["$id"]
                .as_str()
                .expect("schema has an $id")
                .to_owned();
            (id, schema)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// A validator for one shape, with this contract's schemas and those it refers to registered by `$id`, so
/// every `$ref` resolves offline.
fn validator(shape: &str) -> Validator {
    let mut registry = Registry::new();
    let others = schemas_of("provider-role").into_iter();
    for (id, s) in others.chain(SHAPES.iter().map(|s| (urn(s), schema(s)))) {
        registry = registry
            .add(id.clone(), s)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    let registry = registry.prepare().expect("registry");
    jsonschema::options()
        .offline()
        .with_registry(&registry)
        .build(&schema(shape))
        .unwrap_or_else(|e| panic!("{shape}: {e}"))
}

/// The shape a fixture belongs to: the longest shape its file name starts with, followed by `-`.
fn shape_of(name: &str) -> &'static str {
    SHAPES
        .iter()
        .filter(|s| name.starts_with(&format!("{s}-")))
        .max_by_key(|s| s.len())
        .unwrap_or_else(|| panic!("{name} names no shape"))
}

/// Every fixture of a kind, as (file stem, JSON), sorted by name.
fn fixtures(kind: &str) -> Vec<(String, Value)> {
    let dir = contract_dir().join("fixtures").join(kind);
    let mut out: Vec<(String, Value)> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, read_json(&p))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn fixture(kind: &str, name: &str) -> Value {
    read_json(
        &contract_dir()
            .join("fixtures")
            .join(kind)
            .join(format!("{name}.json")),
    )
}

fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> Result<Value, String> {
    let typed: T = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

/// The fixture deserialised into its Rust type, its statement shape checked, and serialised back.
fn through_rust(shape: &str, value: &Value) -> Result<Value, String> {
    match shape {
        "request" => round_trip::<Request>(value),
        "catalogue-snapshot" => round_trip::<CatalogueSnapshot>(value),
        "policy-bounds" => round_trip::<PolicyBounds>(value),
        "operation" => round_trip::<Operation>(value),
        "candidate" => round_trip::<Candidate>(value),
        "stated-terms" => round_trip::<StatedTerms>(value),
        "settlement-times" => round_trip::<SettlementTimes>(value),
        "held-quote" => round_trip::<HeldQuote>(value),
        "decision-record" => {
            let record: RecordedDecision =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            record.check_shape().map_err(|e| format!("{e:?}"))?;
            serde_json::to_value(&record).map_err(|e| e.to_string())
        }
        other => Err(format!("no Rust type for {other}")),
    }
}

/// The schema errors for an instance, as sorted (instance location, keyword) pairs without repeats.
fn schema_errors(validator: &Validator, instance: &Value) -> Vec<(String, String)> {
    let mut errors: Vec<(String, String)> = validator
        .iter_errors(instance)
        .map(|e| {
            (
                e.instance_path().as_str().to_owned(),
                e.kind().keyword().to_owned(),
            )
        })
        .collect();
    errors.sort();
    errors.dedup();
    errors
}

/// Asserts that the schemas and the Rust types both reject an invalid fixture.
fn assert_rejected_by_both(name: &str) {
    let shape = shape_of(name);
    let value = fixture("invalid", name);
    assert!(
        !validator(shape).is_valid(&value),
        "{name} should be rejected by the {shape} schema"
    );
    assert!(
        through_rust(shape, &value).is_err(),
        "{name} should be refused by the Rust types"
    );
}

fn valid_record(name: &str) -> RecordedDecision {
    let value = fixture("valid", name);
    assert!(validator("decision-record").is_valid(&value), "{name}");
    serde_json::from_value(value).unwrap_or_else(|e| panic!("{name}: {e}"))
}

// verifies: REQ-QTE-4
#[test]
fn figure_without_age_or_origin_is_invalid() {
    assert_rejected_by_both("catalogue-snapshot-figure-without-age");
    assert_rejected_by_both("catalogue-snapshot-figure-without-origin");
}

// verifies: REQ-QTE-16
#[test]
fn split_of_one_part_is_valid() {
    let record = valid_record("decision-record-split-of-one-part");
    assert_eq!(record.statement.chosen().unwrap().parts.len(), 1);
}

// verifies: REQ-QTE-16
#[test]
fn split_of_three_parts_is_valid() {
    let record = valid_record("decision-record-split-of-three-parts");
    assert_eq!(record.statement.chosen().unwrap().parts.len(), 3);
}

// verifies: REQ-ORD-37
#[test]
fn route_with_an_untyped_operation_is_invalid() {
    assert_rejected_by_both("candidate-with-an-untyped-operation");
}

// verifies: REQ-PRT-5
#[test]
fn operation_of_an_unknown_kind_is_refused() {
    assert_rejected_by_both("operation-of-an-unknown-kind");
}

// verifies: REQ-QTE-9
#[test]
fn policy_bounds_without_a_slippage_limit_for_a_tuple_settling_within_three_days_are_invalid() {
    let name =
        "decision-record-without-a-slippage-limit-for-an-exchange-settling-within-three-days";
    let value = fixture("invalid", name);
    let refusal = through_rust("decision-record", &value).unwrap_err();
    assert!(
        refusal.contains("every exchange tuple settling within three days has a slippage limit"),
        "{refusal}"
    );
    // The same bounds and snapshot, checked apart: the bounds pass their own check and fail against the
    // snapshot, whose exchange `exchange-a` declares settling within three days.
    let record = valid_record("decision-record-split-of-one-part").statement;
    let mut bounds = record.bounds.clone();
    bounds.slippage_limits.clear();
    assert!(bounds.check().is_ok());
    assert!(bounds.check_against(&record.snapshot).is_err());
    assert!(record.bounds.check_against(&record.snapshot).is_ok());
}

// verifies: REQ-ORD-27
#[test]
fn the_floor_is_judged_on_what_the_operators_fee_leaves_the_customer() {
    // Kept exactly at the floor after a capped fee: 248,250,500 arrives, the fee is min(ceil(248,250.5), 200,000).
    let at =
        valid_record("decision-record-kept-at-the-floor-after-a-capped-operator-s-fee").statement;
    assert!(at.check().is_ok());
    // One unit more of floor, and the kept candidate is refused.
    let mut above = at.clone();
    above.request.floor = Some(rutent_contracts::router_api::Amount::new("248050501").unwrap());
    assert!(above.check().is_err());
    for (name, rule) in [
        (
            "decision-record-chosen-candidate-below-the-floor-after-the-operator-s-fee",
            "a kept candidate leaves the customer at least the floor after the operator's fee",
        ),
        (
            "decision-record-below-floor-for-a-candidate-that-arrives-above-it",
            "a below-floor reason names a candidate that leaves the customer less than the floor",
        ),
        (
            "decision-record-below-floor-for-a-candidate-the-operator-s-fee-leaves-above-it",
            "a below-floor reason names a candidate that leaves the customer less than the floor",
        ),
    ] {
        let refusal = through_rust("decision-record", &fixture("invalid", name)).unwrap_err();
        assert!(refusal.contains(rule), "{name}: {refusal}");
    }
}

// verifies: REQ-QTE-15
#[test]
fn held_quote_without_a_validity_is_invalid() {
    assert_rejected_by_both("held-quote-without-validity");
}

/// A provider-role statement fixture, for the rules that read one into this contract's types.
fn provider_statement<T: DeserializeOwned>(kind: &str, name: &str) -> T {
    let path = contracts_dir()
        .join("provider-role/fixtures")
        .join(kind)
        .join(format!("{name}.json"));
    serde_json::from_value(read_json(&path)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A provider's signed terms bind from the later of their `made_at` and Core's `received_at`, never `made_at` alone,
/// and only a tuple's own provider's, with a slippage regime exactly where it sets a rate, are taken (round 3 of
/// `T-020-01`, item q).
// verifies: REQ-QTE-6, REQ-QTE-5
#[test]
fn stated_terms_bind_from_the_later_of_their_making_and_their_receipt() {
    use rutent_contracts::provider_role::{Statement, TupleTerms};
    use rutent_contracts::router_api::Timestamp;
    let signed: Statement<TupleTerms> =
        provider_statement("valid", "terms-of-an-exchange-with-its-slippage-regime");
    let at = |t: &str| Timestamp::new(t).unwrap();
    // Received after it was made: it binds from its receipt.
    let late = StatedTerms::from_statement(&signed, &at("2026-11-06T16:00:00Z")).unwrap();
    assert_eq!(late.stated_at, at("2026-11-06T16:00:00Z"));
    assert_eq!(late.tuple.provider.as_str(), "fx-desk");
    assert_eq!(
        late.fee.maximum.as_ref().map(|m| m.as_str()),
        Some("500000")
    );
    assert!(late.slippage.is_some());
    // Received before the time it names: it binds from its making.
    let early = StatedTerms::from_statement(&signed, &at("2026-11-06T15:00:00Z")).unwrap();
    assert_eq!(early.stated_at, at("2026-11-06T15:04:05Z"));
    let theirs: Statement<TupleTerms> =
        provider_statement("invalid", "terms-made-by-another-party");
    assert_eq!(
        StatedTerms::from_statement(&theirs, &at("2026-11-06T16:00:00Z")).map(|_| ()),
        Err(rutent_contracts::router_api::Violation(
            "stated terms are their tuple's provider's own, with a slippage regime exactly where the tuple sets a rate"
        ))
    );
}

/// A reserve's hold names its held quote's record by the id and digest the log names it by, holds its chosen
/// candidate, is made by the reserve each part starts at, and is valid no
/// later than the figures its candidate cites; Core holds the quote no longer than the hold (round 3 of `T-020-01`,
/// item q).
// verifies: REQ-QTE-15, REQ-QTE-4
#[test]
fn a_hold_is_its_reserves_for_the_chosen_candidate_within_its_figures() {
    use rutent_contracts::provider_role::{Hold, Statement};
    use rutent_contracts::router_api::{Timestamp, Violation};
    let held: HeldQuote =
        serde_json::from_value(fixture("valid", "held-quote-of-a-choice-round")).unwrap();
    // The log names the held quote's record dr-0004, by its digest.
    let record = Id::new("dr-0004").unwrap();
    let digest: rutent_contracts::module_interface::Digest = serde_json::from_value(
        serde_json::json!({"algorithm": "sha-256", "value": "ab".repeat(32)}),
    )
    .unwrap();
    let check = |held: &HeldQuote, hold: &Statement<Hold>| held.check_hold(hold, &record, &digest);
    let hold: Statement<Hold> = provider_statement("valid", "hold-for-an-order");
    assert_eq!(check(&held, &hold), Ok(()));
    // Another record's `c1`, at the same reserve and within its validity, isn't this quote's hold.
    let elsewhere: Statement<Hold> =
        provider_statement("valid", "hold-of-another-records-candidate-of-the-same-id");
    assert_eq!(elsewhere.statement.candidate, hold.statement.candidate);
    assert_eq!(
        check(&held, &elsewhere),
        Err(Violation(
            "a hold names its held quote's decision record, by the id and digest the log names it by"
        ))
    );
    let mut other_digest = hold.clone();
    other_digest.statement.record.digest.value = "cd".repeat(32);
    assert!(check(&held, &other_digest).is_err());
    let mut another = hold.clone();
    another.statement.candidate = "c2".to_owned();
    assert_eq!(
        check(&held, &another),
        Err(Violation("a hold holds its record's chosen candidate"))
    );
    let mut by_another = hold.clone();
    by_another.maker = "reserve-wallet".to_owned();
    assert_eq!(
        check(&held, &by_another),
        Err(Violation(
            "a hold is made by the reserve that starts each part of its candidate"
        ))
    );
    let mut too_long = hold.clone();
    too_long.statement.valid_until = "2026-11-06T15:01:56Z".to_owned();
    assert_eq!(
        check(&held, &too_long),
        Err(Violation(
            "a hold's validity is no later than the earliest expiry of the figures its candidate cites"
        ))
    );
    let mut shorter = hold.clone();
    shorter.statement.valid_until = "2026-11-06T15:01:00Z".to_owned();
    assert_eq!(
        check(&held, &shorter),
        Err(Violation(
            "a held quote is held no longer than its hold's validity"
        ))
    );
    let mut core_shorter = held.clone();
    core_shorter.valid_until = Timestamp::new("2026-11-06T15:01:00Z").unwrap();
    assert_eq!(check(&core_shorter, &shorter), Ok(()));
}

// verifies: REQ-QTE-6
#[test]
fn stated_terms_without_the_time_they_were_stated_are_invalid() {
    assert_rejected_by_both("stated-terms-without-stated-at");
}

// verifies: REQ-QTE-3
#[test]
fn settlement_time_pair_without_its_declared_time_is_invalid() {
    assert_rejected_by_both("settlement-times-without-declared-seconds");
}

// verifies: REQ-QTE-1, REQ-QTE-4, REQ-QTE-16, REQ-AUD-4, REQ-ORD-37, DEC-4, DEC-8
#[test]
fn every_valid_fixture_validates_and_every_invalid_one_is_rejected() {
    let valid = fixtures("valid");
    let invalid = fixtures("invalid");
    assert!(!valid.is_empty() && !invalid.is_empty(), "fixtures missing");

    let mut failures = Vec::new();
    for (name, value) in &valid {
        let shape = shape_of(name);
        if let Err(e) = validator(shape).validate(value) {
            failures.push(format!("{name} should validate as {shape}: {e}"));
        }
        match through_rust(shape, value) {
            Ok(back) if &back == value => {}
            Ok(back) => failures.push(format!("{name} changes through Rust: {back}")),
            Err(e) => failures.push(format!("{name} doesn't deserialise: {e}")),
        }
    }
    for (name, value) in &invalid {
        let shape = shape_of(name);
        let errors = schema_errors(&validator(shape), value);
        let schema_rule = SCHEMA_RULES.iter().find(|(n, _)| n == name);
        let rust_rule = RUST_RULES.iter().find(|(n, _)| n == name);
        match (schema_rule, rust_rule) {
            (Some((_, expected)), None) => {
                let mut expected: Vec<(String, String)> = expected
                    .iter()
                    .map(|(at, keyword)| ((*at).to_owned(), (*keyword).to_owned()))
                    .collect();
                expected.sort();
                if errors != expected {
                    failures.push(format!(
                        "{name}: schema errors {errors:?}, expected {expected:?}"
                    ));
                }
            }
            (None, Some((_, refusal))) => {
                if !errors.is_empty() {
                    failures.push(format!(
                        "{name} breaks a Rust rule, so the schema should accept it: {errors:?}"
                    ));
                }
                match through_rust(shape, value) {
                    Err(e) if e.contains(refusal) => {}
                    Err(e) => failures.push(format!("{name} refused for another reason: {e}")),
                    Ok(_) => failures.push(format!("{name} accepted by Rust")),
                }
            }
            _ => failures.push(format!(
                "{name} must name its rule exactly once in this test"
            )),
        }
    }
    let listed = SCHEMA_RULES
        .iter()
        .map(|(n, _)| *n)
        .chain(RUST_RULES.iter().map(|(n, _)| *n));
    for name in listed {
        if !invalid.iter().any(|(n, _)| n == name) {
            failures.push(format!("missing invalid fixture {name}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// verifies: DEC-4
#[test]
fn every_invalid_fixture_is_rejected_by_the_rust_types_too() {
    let accepted: Vec<String> = fixtures("invalid")
        .into_iter()
        .filter(|(name, value)| {
            through_rust(shape_of(name), value).is_ok()
                && !ACCEPTED_BY_RUST_ON_PURPOSE.contains(&name.as_str())
        })
        .map(|(name, _)| name)
        .collect();
    assert!(accepted.is_empty(), "Rust accepts: {}", accepted.join(", "));
}

/// The review's Low on fixtures pinned by their first refusal, as `core-internal`'s test holds it (`T-020-54`, the
/// milestone reviewer's check of `T-020-45`): each invalid fixture only the Rust types refuse breaks the one rule it
/// names, so read with that rule switched off it is accepted; a fixture that broke two rules would be refused still,
/// by the other. The fixtures in `ALSO_BREAK` and `UNSWITCHABLE` are pinned as they are, so a mended one leaves its
/// list and a new one can't join silently.
// verifies: DEC-4
#[test]
fn each_router_api_invalid_fixture_breaks_only_the_rule_it_names() {
    let mut failures = Vec::new();
    for list in [
        ALSO_BREAK.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        UNSWITCHABLE.to_vec(),
    ] {
        for name in list {
            if !RUST_RULES.iter().any(|(n, _)| *n == name) {
                failures.push(format!("{name} is pinned but is no Rust-read fixture"));
            }
        }
    }
    for name in UNSWITCHABLE {
        if ALSO_BREAK.iter().any(|(n, _)| *n == name) {
            failures.push(format!("{name} is pinned in both lists"));
        }
    }
    for (name, rule) in RUST_RULES {
        let shape = shape_of(name);
        let value = fixture("invalid", name);
        match through_rust(shape, &value) {
            Err(e) if e.contains(rule) => {}
            other => failures.push(format!("{name}: {other:?}, not refused by its rule")),
        }
        let off = without_rule(rule, || through_rust(shape, &value));
        let second = ALSO_BREAK.iter().find(|(n, _)| *n == name).map(|(_, r)| *r);
        match (off, second) {
            (Ok(_), None) if !UNSWITCHABLE.contains(&name) => {}
            (Ok(_), None) => failures.push(format!(
                "{name} is pinned as unswitchable and can be switched: unpin it"
            )),
            (Ok(_), Some(_)) => failures.push(format!(
                "{name} breaks only its own rule now: unpin it from ALSO_BREAK"
            )),
            (Err(e), Some(other)) if e.contains(other) => {}
            (Err(e), Some(other)) => failures.push(format!(
                "{name}: it pins {other:?} as its second rule, and is refused for {e}"
            )),
            (Err(e), None) if UNSWITCHABLE.contains(&name) && e.contains(rule) => {}
            (Err(e), None) if e.contains(rule) => failures.push(format!(
                "{name}: its rule can't be switched off: pin it in UNSWITCHABLE: {e}"
            )),
            (Err(e), None) => {
                failures.push(format!("{name} breaks another rule than its own: {e}"))
            }
        }
    }
    // The switch is the test's alone: off the closure, every rule is back.
    let (name, rule) = RUST_RULES[0];
    assert!(
        through_rust(shape_of(name), &fixture("invalid", name)).is_err_and(|e| e.contains(rule))
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// verifies: REQ-QTE-4
#[test]
fn a_quote_past_its_validity_is_not_within_it() {
    let record = valid_record("decision-record-split-of-one-part");
    let figure = |id: &str| {
        record
            .statement
            .snapshot
            .figures
            .iter()
            .find(|f| f.figure_id.as_str() == id)
            .unwrap()
    };
    assert!(figure("f-ex-a-quote").is_within_validity());
    assert!(!figure("f-ex-a-quote-old").is_within_validity());
    assert!(figure("f-w").is_within_validity());
    assert!(matches!(
        figure("f-ex-a-quote").value,
        FigureValue::FreshQuote { .. }
    ));
}

// verifies: REQ-AUD-4, DEC-4
#[test]
fn a_record_built_in_rust_is_checked_whole() {
    let mut record = valid_record("decision-record-split-of-one-part").statement;
    assert_eq!(record.check(), Ok(()));

    let mut deep = record.clone();
    let mut parts: Vec<Part> = deep.candidates[1].parts.to_vec();
    let mut operations: Vec<Operation> = parts[0].operations.to_vec();
    operations[2].fee.asset = "USDT".to_owned();
    parts[0].operations = NonEmpty::new(operations).unwrap();
    deep.candidates[1].parts = NonEmpty::new(parts).unwrap();
    assert!(
        deep.check().is_err(),
        "an operation deep in a candidate is checked"
    );

    record.snapshot.figures[1].figure_id = Id::new("f-w").unwrap();
    assert!(record.check().is_err(), "the snapshot is checked");
}

/// The index a JSON Pointer token names in an array of `len` items, or the position after the last one (`-`)
/// when `append` is allowed (RFC 6901, RFC 6902).
fn array_index(token: &str, len: usize, append: bool) -> Result<usize, String> {
    if append && token == "-" {
        return Ok(len);
    }
    match token.parse::<usize>() {
        Ok(at) if at.to_string() == token && (at < len || (append && at == len)) => Ok(at),
        _ => Err(format!("{token} is not an index of an array of {len}")),
    }
}

/// Applies an RFC 6902 patch of `add`, `remove` and `replace` operations, in order, to `doc`.
fn apply_patch(doc: &mut Value, patch: &Value) -> Result<(), String> {
    let operations = patch
        .as_array()
        .filter(|ops| !ops.is_empty())
        .ok_or("a patch is a non-empty array of operations")?;
    for (i, operation) in operations.iter().enumerate() {
        let fail = |why: String| format!("operation {i}: {why}");
        let fields = operation
            .as_object()
            .ok_or_else(|| fail("not an object".into()))?;
        let kind = fields.get("op").and_then(Value::as_str).unwrap_or("");
        let path = fields.get("path").and_then(Value::as_str).unwrap_or("");
        let expected: &[&str] = match kind {
            "add" | "replace" => &["op", "path", "value"],
            "remove" => &["op", "path"],
            _ => return Err(fail(format!("unsupported op {kind:?}"))),
        };
        if fields.len() != expected.len() || !expected.iter().all(|k| fields.contains_key(*k)) {
            return Err(fail(format!("{kind} takes exactly {expected:?}")));
        }
        let (parent, token) = path
            .rsplit_once('/')
            .ok_or_else(|| fail(format!("{path:?} names no member")))?;
        let token = token.replace("~1", "/").replace("~0", "~");
        let value = fields.get("value").cloned();
        let target = doc
            .pointer_mut(parent)
            .ok_or_else(|| fail(format!("nothing at {parent:?}")))?;
        match (kind, target) {
            ("add", Value::Object(map)) => {
                map.insert(token, value.unwrap());
            }
            ("add", Value::Array(items)) => {
                let at = array_index(&token, items.len(), true).map_err(fail)?;
                items.insert(at, value.unwrap());
            }
            ("remove", Value::Object(map)) => {
                map.remove(&token)
                    .ok_or_else(|| fail(format!("no member at {path}")))?;
            }
            ("remove", Value::Array(items)) => {
                let at = array_index(&token, items.len(), false).map_err(fail)?;
                items.remove(at);
            }
            ("replace", Value::Object(map)) => {
                let slot = map
                    .get_mut(&token)
                    .ok_or_else(|| fail(format!("no member at {path}")))?;
                *slot = value.unwrap();
            }
            ("replace", Value::Array(items)) => {
                let at = array_index(&token, items.len(), false).map_err(fail)?;
                items[at] = value.unwrap();
            }
            _ => {
                return Err(fail(format!(
                    "{parent:?} is neither an object nor an array"
                )));
            }
        }
    }
    Ok(())
}

// verifies: DEC-4
#[test]
fn every_patched_invalid_fixture_is_its_valid_base_with_its_patch() {
    let write = std::env::var_os(WRITE_FIXTURES).is_some();
    let patches = fixtures("patches");
    let invalid = fixtures("invalid");
    assert!(patches.len() >= 100, "only {} patches found", patches.len());

    let mut failures = Vec::new();
    for (name, _) in &invalid {
        if PATCHED_SHAPES.contains(&shape_of(name)) && !patches.iter().any(|(n, _)| n == name) {
            failures.push(format!(
                "{name} has no patch: make it from a valid fixture of its shape and a patch"
            ));
        }
    }
    for (name, source) in &patches {
        let fields = source.as_object();
        let base = source["base"].as_str();
        let (Some(fields), Some(base)) = (fields, base) else {
            failures.push(format!("{name}: a patch file is {{\"base\", \"patch\"}}"));
            continue;
        };
        if fields.len() != 2 || !fields.contains_key("patch") {
            failures.push(format!("{name}: a patch file is {{\"base\", \"patch\"}}"));
            continue;
        }
        if !PATCHED_SHAPES.contains(&shape_of(name)) || shape_of(base) != shape_of(name) {
            failures.push(format!(
                "{name}: patched from {base}, which is not a valid fixture of its shape"
            ));
            continue;
        }
        let base_path = contract_dir()
            .join("fixtures/valid")
            .join(format!("{base}.json"));
        if !base_path.is_file() {
            failures.push(format!("{name}: its base {base} is not a valid fixture"));
            continue;
        }
        let base_value = read_json(&base_path);
        let mut made = base_value.clone();
        if let Err(e) = apply_patch(&mut made, &source["patch"]) {
            failures.push(format!("{name}: {e}"));
            continue;
        }
        if made == base_value {
            failures.push(format!("{name}: its patch changes nothing"));
        }
        let committed = invalid.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        if write {
            if committed != Some(&made) {
                let text = serde_json::to_string_pretty(&made).unwrap() + "\n";
                let path = contract_dir()
                    .join("fixtures/invalid")
                    .join(format!("{name}.json"));
                fs::write(&path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            }
            continue;
        }
        match committed {
            None => failures.push(format!("{name}: a patch for no invalid fixture")),
            Some(committed) if committed != &made => failures.push(format!(
                "{name} is not {base} with its patch; run with {WRITE_FIXTURES}=1 to remake it"
            )),
            Some(_) => {}
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// verifies: DEC-4
#[test]
fn version_matches_the_changelog() {
    let changelog = fs::read_to_string(contract_dir().join("CHANGELOG.md")).unwrap();
    let heading = changelog
        .lines()
        .find_map(|l| l.strip_prefix("## "))
        .expect("the changelog has no version heading");
    assert_eq!(heading.trim(), VERSION);
}

// verifies: DEC-4
#[test]
fn every_schema_names_draft_2020_12_and_its_urn() {
    for shape in SHAPES {
        let s = schema(shape);
        assert_eq!(
            s["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{shape}"
        );
        assert_eq!(s["$id"], urn(shape).as_str(), "{shape}");
    }
}

/// A candidate whose part would end on a deposit at a reserve tuple that pays out in batches is dropped with a reason
/// of its own, `batched_payout`, naming that deposit, the part's last operation; the snapshot carries the tuple's
/// declaration, so a reader recomputes the reason from the record alone. Naming an operation before the last, or a
/// tuple that pays per order, is refused (`REQ-AUD-4`, `REQ-ORD-33`, item `shared-movement-reading`, `T-020-39`).
// verifies: REQ-AUD-4
#[test]
fn candidate_dropped_for_a_batched_payout_names_its_reason() {
    use rutent_contracts::provider_role::Payouts;
    use rutent_contracts::router_api::DropReason;
    let name = "decision-record-shortlist-dropping-a-route-ending-at-a-batching-reserve";
    let value = fixture("valid", name);
    assert!(validator("decision-record").is_valid(&value), "{name}");
    assert_eq!(
        through_rust("decision-record", &value).unwrap(),
        value,
        "{name}"
    );
    let record = valid_record(name).statement;
    let dropped = record
        .candidates()
        .iter()
        .find_map(|c| c.dropped.clone())
        .expect("a dropped candidate");
    assert_eq!(
        dropped,
        DropReason::BatchedPayout {
            part: 0,
            operation: 3
        }
    );
    // The snapshot carries the deposit tuple's declaration, provider-role's `payouts`.
    let batched = record.snapshot.figures.iter().find_map(|f| match &f.value {
        FigureValue::ReserveTuple { tuple } if f.figure_id.as_str() == "f-dep-b" => {
            Some(tuple.payouts())
        }
        _ => None,
    });
    assert_eq!(batched, Some(Payouts::Batched));
    // The record's half: the deposit's tuple pays out in batches. The candidate's half: the reason names its part's
    // last operation, even where an earlier one is itself a deposit at a batching reserve, which the record's half
    // would let through (the review of `27b0f6b9`).
    for (name, rule) in [
        (
            "decision-record-batched-payout-at-a-tuple-paying-per-order",
            "a batched-payout reason names a deposit at a reserve tuple that pays out in batches",
        ),
        (
            "decision-record-batched-payout-naming-an-operation-before-the-last",
            "a batched-payout reason names its part's last operation",
        ),
        (
            "decision-record-batched-payout-naming-an-earlier-deposit-at-a-batching-reserve",
            "a batched-payout reason names its part's last operation",
        ),
        // The record's other side: a candidate that ends there isn't kept or outranked at all.
        (
            "decision-record-batching-deposit-ending-a-kept-candidate",
            "a kept or outranked candidate doesn't end a part on a deposit at a reserve tuple that pays out in batches",
        ),
    ] {
        let invalid = fixture("invalid", name);
        assert!(
            validator("decision-record").is_valid(&invalid),
            "{name} breaks a rule only Rust states"
        );
        let refused = through_rust("decision-record", &invalid);
        assert!(
            refused.as_ref().is_err_and(|e| e.contains(rule)),
            "{name}: {refused:?}"
        );
    }
}

/// The bounds name the protocol versions in force, each older one with the date from which a statement under it is void,
/// and the router judges the snapshot's statements by them (`REQ-PRT-4`, `T-020-54`).
// verifies: REQ-PRT-4
#[test]
fn bounds_name_the_protocol_versions_in_force_and_their_cutovers() {
    let bounds: PolicyBounds = serde_json::from_value(fixture(
        "valid",
        "policy-bounds-with-an-older-protocol-version-in-force",
    ))
    .expect("reads");
    let versions = bounds.protocol_versions();
    assert_eq!(versions.current(), "2.0.1");
    assert_eq!(versions.in_force("2.0.1", "2027-01-01T00:00:00Z"), Ok(()));
    assert_eq!(versions.in_force("2.0.0", "2026-11-30T23:59:59Z"), Ok(()));
    assert!(versions.in_force("2.0.0", "2026-12-01T00:00:00Z").is_err());
    assert!(versions.in_force("1.9.0", "2026-11-01T00:00:00Z").is_err());
    let plain: PolicyBounds =
        serde_json::from_value(fixture("valid", "policy-bounds-without-splitting")).unwrap();
    assert!(plain.protocol_versions().older().is_empty());
}
