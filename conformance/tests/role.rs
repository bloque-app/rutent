//! The role conformance suite against one in-memory stand-in per category (`T-002-03`).

use std::collections::BTreeSet;

use rutent_conformance::role::stand_in::{Exchange, Ramp, Reserve, Verifier};
use std::cell::RefCell;

use rutent_conformance::role::{
    Check, DeferredVerifier, Exercised, Received, Report, RoleHarness, RoleProvider,
    SignatureVerifier, SuiteContext, Verification, WithoutHooks, run_role_suite,
};
use rutent_conformance::sim::operation;
use rutent_contracts::provider_role::{
    Advertisement, NodeRef, Operation, ReserveMovementOutcome, ResultBody, Signature, Statement,
    Withdrawal, signing_input, to_canonical,
};

fn run(provider: &mut dyn RoleHarness) -> Report {
    run_role_suite(provider, &SuiteContext::default(), &DeferredVerifier)
}

/// With no verifier, signatures are deferred, so a stand-in passes but for that one check, and only a verifier
/// that concludes lets it pass whole.
fn assert_passes(name: &str, provider: &dyn Fn() -> Box<dyn RoleHarness>) {
    let report = run(provider().as_mut());
    assert!(
        report.passed_but_for_deferred(),
        "{name} should pass its role suite: findings {:?}; uncovered {:?}",
        report.findings,
        report.uncovered
    );
    assert!(
        report.signatures_deferred > 0,
        "{name}: no signature was handed to the verifier"
    );
    assert_eq!(
        report.deferred,
        BTreeSet::from([Check::SignatureVerifies]),
        "{name}: only signatures are deferred"
    );
    assert!(!report.passed(), "{name}: a deferred check must not pass");
    let concluded = run_role_suite(provider().as_mut(), &SuiteContext::default(), &Accepting);
    assert!(
        concluded.passed(),
        "{name} should pass whole once signatures verify: {:?}",
        concluded.findings
    );
}

// verifies: REQ-CAT-8, REQ-MOD-4
#[test]
fn stand_in_of_each_category_passes_its_role_suite() {
    let context = SuiteContext::default();
    assert_passes("the reserve", &|| Box::new(Reserve::new(&context)));
    assert_passes("the exchange", &|| Box::new(Exchange::new(&context)));
    assert_passes("the ramp", &|| Box::new(Ramp::new(&context)));
    assert_passes("the verifier", &|| Box::new(Verifier::new(&context)));
}

// verifies: REQ-CAT-18
#[test]
fn refusal_lifting_at_a_known_time_is_accepted_where_allowed() {
    let context = SuiteContext::default();
    let report = run(&mut Exchange::new(&context));
    assert!(
        report
            .exercised
            .contains(&Exercised::RefusalLiftingAtKnownTime),
        "the exchange's lifting refusal of a settled reversal was not seen"
    );
    assert!(report.findings.is_empty(), "{:?}", report.findings);
}

// verifies: REQ-CAT-8, ADR-0008
#[test]
fn provider_without_hooks_breaks_nothing_but_is_uncovered() {
    let context = SuiteContext::default();
    let report = run(&mut WithoutHooks(Reserve::new(&context)));
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert!(!report.hooks_used, "no hook took effect without hooks");
    assert!(
        run(&mut Reserve::new(&context)).hooks_used,
        "the reserve's hooks took effect when present"
    );
    let uncovered: BTreeSet<Exercised> = report.uncovered.iter().map(|u| u.answer).collect();
    assert_eq!(
        uncovered,
        BTreeSet::from([
            Exercised::OutcomeUnknown,
            Exercised::StatusQuery,
            Exercised::ReversalConfirmed
        ]),
        "a reserve run without hooks leaves only the provoked answers uncovered"
    );
}

// verifies: REQ-CAT-8, REQ-MOD-4
#[test]
fn certification_takes_a_run_without_hooks_and_a_hooked_one() {
    let context = SuiteContext::default();
    let certify = |provider: &mut dyn RoleHarness| run_role_suite(provider, &context, &Accepting);
    for (name, without, hooked) in [
        (
            "the reserve",
            certify(&mut WithoutHooks(Reserve::new(&context))),
            certify(&mut Reserve::new(&context)),
        ),
        (
            "the exchange",
            certify(&mut WithoutHooks(Exchange::new(&context))),
            certify(&mut Exchange::new(&context)),
        ),
        (
            "the ramp",
            certify(&mut WithoutHooks(Ramp::new(&context))),
            certify(&mut Ramp::new(&context)),
        ),
        (
            "the verifier",
            certify(&mut WithoutHooks(Verifier::new(&context))),
            certify(&mut Verifier::new(&context)),
        ),
    ] {
        assert!(
            without.passed_without_hooks(),
            "{name} without hooks: findings {:?}; uncovered {:?}",
            without.findings,
            without.uncovered
        );
        assert!(hooked.passed(), "{name} with hooks: {:?}", hooked.findings);
    }
    // A hooked run is never the first report, even when it passes.
    assert!(!certify(&mut Reserve::new(&context)).passed_without_hooks());
    // Nor is a run with a deferred check.
    assert!(!run(&mut WithoutHooks(Reserve::new(&context))).passed_without_hooks());
    // A provider that refuses everything leaves uncovered what needs no hook.
    let silent = certify(&mut WithoutHooks(
        Exchange::new(&context).refusing_everything(),
    ));
    assert!(!silent.passed_without_hooks(), "{:?}", silent.uncovered);
    // A broken rule fails it too.
    let broken = certify(&mut WithoutHooks(
        Ramp::new(&context).ignoring_missing_inputs(),
    ));
    assert!(!broken.passed_without_hooks());
}

/// A provider whose segment delivers value onto a public network, at the route's destination or a holding account,
/// names the on-chain transaction there, or it fails certification (`T-031-09`, the milestone reviewer's ruling of
/// 2026-12-03): with no transaction reported, Core can't ask a reader to single out the segment's movement at a holding
/// wallet every order shares, so a missing one is a provider's defect caught before admission, not a segment waiting
/// in production. Both of its runs fail on that rule alone; the reserve that names it passes both.
// verifies: REQ-MDL-1, DEC-13
#[test]
fn a_settlement_at_a_public_end_without_its_transaction_fails_certification() {
    let context = SuiteContext::default();
    let certify = |provider: &mut dyn RoleHarness| run_role_suite(provider, &context, &Accepting);
    let without = certify(&mut WithoutHooks(
        Reserve::new(&context).omitting_its_public_transaction(),
    ));
    let hooked = certify(&mut Reserve::new(&context).omitting_its_public_transaction());
    for (run, report) in [("without hooks", &without), ("hooked", &hooked)] {
        assert!(!report.findings.is_empty(), "{run}: no finding");
        assert!(
            report
                .findings
                .iter()
                .all(|f| f.check == Check::PublicTransactionNamed),
            "{run}: {:?}",
            report.findings
        );
    }
    assert!(!without.passed_without_hooks());
    assert!(!hooked.passed());
    assert!(certify(&mut WithoutHooks(Reserve::new(&context))).passed_without_hooks());
    assert!(certify(&mut Reserve::new(&context)).passed());
}

/// A reversal that brings the value back to a public node reaches that node's holding account, so it names the
/// transaction that did, or its provider fails certification (`T-031-09`, the milestone reviewer's ruling of
/// 2026-12-03): Core confirms the value back through the node's reader, which can't single out a return to a holding
/// wallet every order shares from its address alone. The ramp's hooked run, which owes a reversal, fails on that rule
/// alone; the ramp that names it passes.
// verifies: REQ-MDL-1, DEC-13
#[test]
fn a_reversal_back_to_a_public_node_without_its_transaction_fails_certification() {
    let context = SuiteContext::default();
    let certify = |provider: &mut dyn RoleHarness| run_role_suite(provider, &context, &Accepting);
    let hooked = certify(&mut Ramp::new(&context).omitting_its_public_transaction_on_reversals());
    assert!(!hooked.findings.is_empty(), "no finding");
    assert!(
        hooked
            .findings
            .iter()
            .all(|f| f.check == Check::PublicTransactionNamed && f.detail.contains("reversal")),
        "{:?}",
        hooked.findings
    );
    assert!(!hooked.passed());
    assert!(certify(&mut Ramp::new(&context)).passed());
}

/// A public transaction's hash is in its one canonical spelling, `0x` and 64 lower-case hexadecimal characters, or its
/// provider fails certification (`T-031-09`; the review agent's review of `T-031-03`, M1; the milestone reviewer,
/// 2026-12-03): another spelling of one transaction would be two to whatever keys by it, so a provider's casing slip is
/// caught before admission, not at a live segment.
// verifies: REQ-MDL-1, REQ-ORD-38
#[test]
fn a_public_transaction_in_another_spelling_fails_certification() {
    let context = SuiteContext::default();
    let certify = |provider: &mut dyn RoleHarness| run_role_suite(provider, &context, &Accepting);
    let report = certify(&mut WithoutHooks(
        Reserve::new(&context).spelling_its_public_transaction_in_upper_case(),
    ));
    assert!(!report.findings.is_empty(), "no finding");
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.check == Check::PublicTransactionNamed && f.detail.contains("spelling")),
        "{:?}",
        report.findings
    );
    assert!(!report.passed_without_hooks());
}

// verifies: REQ-CAT-8, REQ-CAT-14
#[test]
fn stand_in_that_refuses_everything_fails_on_coverage_alone() {
    let context = SuiteContext::default();
    let report = run(&mut Exchange::new(&context).refusing_everything());
    assert!(
        report.findings.is_empty(),
        "a provider that only refuses breaks no rule: {:?}",
        report.findings
    );
    assert!(
        !report.passed() && !report.uncovered.is_empty(),
        "a provider that only refuses must not pass"
    );
}

/// A verifier that accepts every signature, standing in for one that concludes.
struct Accepting;

impl SignatureVerifier for Accepting {
    fn verify(&self, _maker: &str, _signature: &Signature, _received: &[u8]) -> Verification {
        Verification::Verified
    }
}

/// A verifier that rejects every signature.
struct Rejecting;

impl SignatureVerifier for Rejecting {
    fn verify(&self, _maker: &str, _signature: &Signature, _received: &[u8]) -> Verification {
        Verification::Failed("rejected".to_owned())
    }
}

// verifies: REQ-CAT-21
#[test]
fn stand_in_that_breaks_its_role_is_flagged() {
    let context = SuiteContext::default();
    let cases: Vec<(&str, Box<dyn RoleHarness>, Check)> = vec![
        (
            "an exchange failing after moving",
            Box::new(Exchange::new(&context).failing_after_moving()),
            Check::ExecutionReported,
        ),
        (
            "a ramp refusing to undo failures",
            Box::new(Ramp::new(&context).refusing_to_undo_failures()),
            Check::ReversalIsTrueUndo,
        ),
        (
            "a reserve confirming without the segment",
            Box::new(Reserve::new(&context).confirming_without_the_segment()),
            Check::ReversalConfirmationMatches,
        ),
        (
            "an exchange ignoring the operation envelope",
            Box::new(Exchange::new(&context).ignoring_the_operation_envelope()),
            Check::RefusesForeignOperations,
        ),
        (
            "a ramp checking the envelope only on dry runs",
            Box::new(Ramp::new(&context).checking_the_envelope_only_on_dry_runs()),
            Check::RefusesForeignOperations,
        ),
        (
            "a reserve skipping the envelope on confirmations",
            Box::new(Reserve::new(&context).skipping_the_envelope_on_confirmations()),
            Check::RefusesForeignOperations,
        ),
        (
            "a ramp checking its repeats before the envelope",
            Box::new(Ramp::new(&context).checking_its_repeats_before_the_envelope()),
            Check::RefusesForeignOperations,
        ),
        (
            "a ramp comparing only the major version",
            Box::new(Ramp::new(&context).comparing_only_the_major_version()),
            Check::RefusesForeignOperations,
        ),
        (
            "a ramp checking the name and its own operator key",
            Box::new(Ramp::new(&context).checking_the_name_and_its_own_operator_key()),
            Check::RefusesForeignOperations,
        ),
        (
            "an exchange failing only once",
            Box::new(Exchange::new(&context).failing_only_once()),
            Check::ExecutionReported,
        ),
        (
            "a verifier checking the envelope on its first class only",
            Box::new(Verifier::new(&context).checking_the_envelope_on_its_first_class_only()),
            Check::RefusesForeignOperations,
        ),
        (
            "a ramp paying less through its status",
            Box::new(Ramp::new(&context).paying_less_through_its_status()),
            Check::QuoteHonoured,
        ),
        (
            "a reserve whose declaration names another maker",
            Box::new(Reserve::new(&context).with_a_declaration_of_another_maker()),
            Check::AdvertisementValid,
        ),
        (
            "a verifier dating its judgement badly",
            Box::new(Verifier::new(&context).dating_its_judgement_badly()),
            Check::EnvelopeWellFormed,
        ),
        (
            "an exchange signing with an unpublished key",
            Box::new(Exchange::new(&context).signing_with_an_unpublished_key()),
            Check::MakerAndKey,
        ),
        (
            "an exchange quoting another amount",
            Box::new(Exchange::new(&context).quoting_another_amount()),
            Check::AnswersItsOperation,
        ),
        (
            "an exchange charging its fee in another asset",
            Box::new(Exchange::new(&context).charging_its_fee_in_another_asset()),
            Check::AnswersItsOperation,
        ),
        (
            "a ramp taking its fee on top of the amount",
            Box::new(Ramp::new(&context).taking_its_fee_on_top_of_the_amount()),
            Check::AnswersItsOperation,
        ),
        (
            "an exchange answering dry runs with outcome unknown",
            Box::new(Exchange::new(&context).answering_dry_runs_with_outcome_unknown()),
            Check::DryRunAnswered,
        ),
        (
            "an exchange whose dry run moves",
            Box::new(Exchange::new(&context).with_a_dry_run_that_moves()),
            Check::DryRunHasNoEffect,
        ),
        (
            "an exchange succeeding without moving",
            Box::new(Exchange::new(&context).succeeding_without_moving()),
            Check::ExecutionReported,
        ),
        (
            "an exchange paying less than it quoted",
            Box::new(Exchange::new(&context).paying_less_than_it_quoted()),
            Check::QuoteHonoured,
        ),
        (
            "a ramp moving again on a repeat",
            Box::new(Ramp::new(&context).moving_again_on_a_repeat()),
            Check::SafeRetry,
        ),
        (
            "a ramp serving outside its tuples and bands",
            Box::new(Ramp::new(&context).serving_outside_its_tuples_and_bands()),
            Check::StaysWithinTuplesAndBands,
        ),
        (
            "a ramp ignoring missing inputs",
            Box::new(Ramp::new(&context).ignoring_missing_inputs()),
            Check::RequiresDeclaredInputs,
        ),
        (
            "a reserve that moves value outside its role",
            Box::new(Reserve::new(&context).moving_value_outside_its_role()),
            Check::StaysWithinRole,
        ),
        (
            "an exchange refusing with a lifting time",
            Box::new(Exchange::new(&context).refusing_with_a_lifting_time()),
            Check::RefusalClass,
        ),
        (
            "a ramp leaving its status unknown",
            Box::new(Ramp::new(&context).leaving_its_status_unknown()),
            Check::OutcomeUnknownDistinct,
        ),
        (
            "a ramp with weaker evidence",
            Box::new(Ramp::new(&context).with_weaker_evidence()),
            Check::EvidenceAtDeclaredGrade,
        ),
        (
            "a reserve omitting its public transaction",
            Box::new(Reserve::new(&context).omitting_its_public_transaction()),
            Check::PublicTransactionNamed,
        ),
        (
            "a reserve spelling its public transaction in upper case",
            Box::new(Reserve::new(&context).spelling_its_public_transaction_in_upper_case()),
            Check::PublicTransactionNamed,
        ),
        (
            "a ramp omitting its public transaction on reversals",
            Box::new(Ramp::new(&context).omitting_its_public_transaction_on_reversals()),
            Check::PublicTransactionNamed,
        ),
        (
            "a reserve ignoring the session",
            Box::new(Reserve::new(&context).ignoring_the_session()),
            Check::BalanceRevealsOnlySufficiency,
        ),
        (
            "a verifier judging another class",
            Box::new(Verifier::new(&context).judging_another_class()),
            Check::JudgementMatchesQuestion,
        ),
        (
            "a ramp reversing without undoing",
            Box::new(Ramp::new(&context).reversing_without_undoing()),
            Check::ReversalIsTrueUndo,
        ),
        (
            "a reserve confirming any credit",
            Box::new(Reserve::new(&context).confirming_any_credit()),
            Check::ReversalConfirmationMatches,
        ),
    ];
    for (name, mut provider, check) in cases {
        let report = run(provider.as_mut());
        assert_eq!(
            report.flagged(),
            BTreeSet::from([check]),
            "{name} should be flagged by exactly {check:?}: {:?}",
            report.findings
        );
    }
    let report = run_role_suite(&mut Exchange::new(&context), &context, &Rejecting);
    assert_eq!(
        report.flagged(),
        BTreeSet::from([Check::SignatureVerifies]),
        "a rejected signature should be flagged by exactly SignatureVerifies: {:?}",
        report.findings
    );
}

// verifies: THR-108, REQ-QTE-5, REQ-CAT-11
#[test]
fn a_fee_on_top_of_the_amount_or_in_another_asset_is_flagged_on_the_quote_and_on_the_execution() {
    let context = SuiteContext::default();
    let cases: Vec<(&str, Box<dyn RoleHarness>, &str)> = vec![
        (
            "a ramp taking its fee on top of the amount",
            Box::new(Ramp::new(&context).taking_its_fee_on_top_of_the_amount()),
            "TookInMoreThanStated",
        ),
        (
            "an exchange charging its fee in another asset",
            Box::new(Exchange::new(&context).charging_its_fee_in_another_asset()),
            "FeeInAnotherAsset",
        ),
    ];
    for (name, mut provider, rule) in cases {
        let report = run(provider.as_mut());
        for answer in [", dry run: ", ", execution: "] {
            assert!(
                report
                    .findings
                    .iter()
                    .any(|f| f.check == Check::AnswersItsOperation
                        && f.detail.contains(answer)
                        && f.detail.ends_with(rule)),
                "{name}: no {rule} finding on the{answer}{:?}",
                report.findings
            );
        }
    }
}

// verifies: REQ-CAT-21, AC-30
#[test]
fn stand_in_with_internal_steps_passes() {
    let context = SuiteContext::default();
    assert_passes("the ramp with internal steps", &|| {
        Box::new(Ramp::new(&context).with_internal_steps())
    });
    let mut ramp = Ramp::new(&context).with_internal_steps();
    run(&mut ramp);
    assert!(
        !ramp.internal_steps().is_empty(),
        "the ramp took no internal steps"
    );
}

/// A provider that sends a stand-in's statements pretty-printed, with their members reversed: other bytes than a
/// re-serialisation of the parsed statement would give, with the same signing input.
struct Reformatting<P>(P);

fn reformat<T: serde::Serialize + serde::de::DeserializeOwned>(sent: &Received<T>) -> Received<T> {
    // Write reversed objects by hand, so the text is neither sorted nor `serde_json`'s own.
    fn write(value: &serde_json::Value, out: &mut String) {
        match value {
            serde_json::Value::Object(map) => {
                out.push_str("{ ");
                for (index, (name, value)) in map.iter().rev().enumerate() {
                    if index > 0 {
                        out.push_str(",\n  ");
                    }
                    out.push_str(&serde_json::to_string(name).expect("json"));
                    out.push_str(" : ");
                    write(value, out);
                }
                out.push_str(" }");
            }
            serde_json::Value::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    write(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let value: serde_json::Value = serde_json::from_slice(sent.bytes()).expect("json");
    let mut text = String::new();
    write(&value, &mut text);
    Received::from_bytes(text.into_bytes()).expect("the reformatted statement reads back")
}

impl<P: RoleProvider> RoleProvider for Reformatting<P> {
    fn advertisement(&self) -> Received<Advertisement> {
        reformat(&self.0.advertisement())
    }

    fn handle(&mut self, operation: &Statement<Operation>) -> Received<ResultBody> {
        reformat(&self.0.handle(operation))
    }

    fn state(&self) -> String {
        self.0.state()
    }

    fn status(&mut self, transaction: &str) -> Option<Received<ResultBody>> {
        self.0.status(transaction).map(|r| reformat(&r))
    }

    // A reserve is asked what arrived (`T-024-18`): the wrapper that stood between the suite and the question left it
    // unasked, which the suite now reports as uncovered, so the answers and the notices pass through, reformatted.
    fn arrival(
        &mut self,
        question: &Statement<rutent_contracts::provider_role::ArrivalQuestion>,
    ) -> Option<Received<rutent_contracts::provider_role::ArrivalAnswer>> {
        self.0.arrival(question).map(|r| reformat(&r))
    }

    fn arrival_notice(
        &mut self,
        reference: &str,
    ) -> Option<Received<rutent_contracts::provider_role::ArrivalNotice>> {
        self.0.arrival_notice(reference).map(|r| reformat(&r))
    }
}

impl<P: RoleHarness> RoleHarness for Reformatting<P> {
    fn credit_arrival(&mut self, credit: &rutent_conformance::role::BankCredit) -> bool {
        self.0.credit_arrival(credit)
    }

    fn force_outcome_unknown(&mut self) -> bool {
        self.0.force_outcome_unknown()
    }

    fn force_failure(&mut self) -> bool {
        self.0.force_failure()
    }

    fn credit_reversal(&mut self, segment: &str, node: &str, asset: &str, amount: &str) -> bool {
        self.0.credit_reversal(segment, node, asset, amount)
    }
}

/// A verifier that keeps every statement it is handed, as received, with the signature's maker.
#[derive(Default)]
struct Recording(RefCell<Vec<(String, Vec<u8>)>>);

impl SignatureVerifier for Recording {
    fn verify(&self, maker: &str, _signature: &Signature, received: &[u8]) -> Verification {
        self.0
            .borrow_mut()
            .push((maker.to_owned(), received.to_vec()));
        Verification::Verified
    }
}

// verifies: REQ-PRT-1, REQ-CAT-8
#[test]
fn verifier_is_given_each_statement_as_received() {
    let context = SuiteContext::default();
    for (name, mut provider) in [
        (
            "the verifier",
            Box::new(Reformatting(Verifier::new(&context))) as Box<dyn RoleHarness>,
        ),
        (
            "the reserve",
            Box::new(Reformatting(Reserve::new(&context))),
        ),
    ] {
        let recording = Recording::default();
        let report = run_role_suite(provider.as_mut(), &context, &recording);
        assert!(report.passed(), "{name}: {:?}", report.findings);
        let handed = recording.0.into_inner();
        assert!(
            !handed.is_empty(),
            "{name}: nothing was handed to the verifier"
        );
        let mut nested = 0;
        for (maker, received) in &handed {
            let text = std::str::from_utf8(received).expect("UTF-8");
            // The bytes are the provider's own, reformatted, never the suite's re-serialisation.
            assert!(text.starts_with("{ "), "{name}: {maker} handed {text:.60}");
            let value: serde_json::Value = serde_json::from_slice(received).expect("json");
            let mut unsigned = value.clone();
            unsigned["signature"]
                .as_object_mut()
                .expect("a signature")
                .remove("value");
            assert_eq!(
                signing_input(received),
                to_canonical(&unsigned),
                "{name}: the signing input of what {maker} sent"
            );
            nested += usize::from(
                value["shape"] != "urn:rutent:provider-role:result"
                    && value["shape"] != "urn:rutent:provider-role:advertisement",
            );
        }
        assert!(
            nested > 0,
            "{name}: no nested statement was handed over as its own text"
        );
    }
}

/// Under protocol 7.0.0 every live withdrawal the suite sends names a funding, fresh for each transaction and the same
/// on a repeat, so a reserve that refuses an unfunded one passes the whole suite, hooked and not; and that reserve
/// refuses, finally and moving nothing, a live withdrawal naming none, while a dry run needs none.
// verifies: REQ-ORD-46
#[test]
fn the_suite_funds_every_live_withdrawal_and_a_strict_reserve_refuses_an_unfunded_one() {
    let context = SuiteContext::default();
    let certify = |provider: &mut dyn RoleHarness| run_role_suite(provider, &context, &Accepting);
    let without = certify(&mut WithoutHooks(
        Reserve::new(&context).refusing_unfunded_withdrawals(),
    ));
    assert!(without.passed_without_hooks(), "{:?}", without.findings);
    let hooked = certify(&mut Reserve::new(&context).refusing_unfunded_withdrawals());
    assert!(hooked.passed(), "{:?}", hooked.findings);

    // The same live withdrawal naming no funding, at the reserve's own advertised tuple, in the holder's session.
    let withdrawal = |reserve: &Reserve, transaction: &str, dry_run: bool| {
        let advertised = reserve.advertisement().into_statement().statement;
        let tuple = advertised
            .offers
            .reserve
            .as_ref()
            .and_then(|offer| {
                offer
                    .tuples
                    .iter()
                    .find(|t| matches!(t.origin, NodeRef::Outer(_)))
            })
            .expect("the stand-in reserve advertises a withdrawal tuple")
            .clone();
        let (NodeRef::Outer(origin), NodeRef::Inner(destination)) =
            (tuple.origin, tuple.destination)
        else {
            unreachable!("a withdrawal tuple runs from an outer node to an inner one")
        };
        let band = &tuple.terms.bands[0];
        operation(
            &context,
            serde_json::to_value(Operation::Withdrawal(Withdrawal {
                transaction: transaction.to_owned(),
                provider: advertised.provider.clone(),
                session: Some(context.session.clone()),
                origin,
                destination,
                asset: tuple.asset.clone(),
                amount: band.min.clone(),
                dry_run,
                inputs: tuple
                    .terms
                    .required_inputs
                    .iter()
                    .map(|name| (name.clone(), format!("conformance-{name}")))
                    .collect(),
                funding: None,
            }))
            .expect("an operation serialises"),
        )
    };
    let refused = |result: &Statement<ResultBody>| {
        matches!(
            &result.statement,
            ResultBody::Withdrawal(r) if matches!(&r.outcome, ReserveMovementOutcome::Refused(_))
        )
    };
    let mut strict = Reserve::new(&context).refusing_unfunded_withdrawals();
    let before = strict.state();
    let answer = strict
        .handle(&withdrawal(&strict, "tx-unfunded", false))
        .into_statement();
    assert!(refused(&answer), "{answer:?}");
    assert_eq!(
        strict.state(),
        before,
        "an unfunded withdrawal moved something"
    );
    let answer = strict
        .handle(&withdrawal(&strict, "tx-dry-run", true))
        .into_statement();
    assert!(!refused(&answer), "a dry run needs no funding: {answer:?}");
    // The default stand-in still carries it out, since Core names no funding until its 7.0.0 change.
    let mut lenient = Reserve::new(&context);
    let answer = lenient
        .handle(&withdrawal(&lenient, "tx-unfunded", false))
        .into_statement();
    assert!(!refused(&answer), "{answer:?}");
}
