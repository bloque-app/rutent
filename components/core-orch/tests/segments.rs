//! The segments' rules the simulated providers can't show (`T-020-08`): a route across three providers whose
//! withdrawal names a cross-module call, which no simulated provider's nodes admit and no simulated release declares,
//! and a segment record's move mapped to the log's item.

mod snapshot_support;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::Path;

use ed25519_dalek::{Signer, SigningKey};
use rutent_contracts::core_internal::calls::{
    AppendFailure, Decisions, Evidence, Fetched, GeneralEntry, Kept, Log,
};
use rutent_contracts::core_internal::{
    Actor, ActorKind, Answer, Decision, DecisionRequest, Destination, Effect, Entry, Outcome,
    ReadCheck, Receipt, Role, RouteEnd, What,
};
use rutent_contracts::module_interface::{
    CallRefusalReason, Declaration, Identifier, OperationKind, PlatformRefusal,
};
use rutent_contracts::provider_role::{Denomination, Operation, OuterNode, PublicKey, Statement};
use rutent_contracts::router_api::{DecisionRecord, Id, Timestamp};
use rutent_core_orch::rounds::{Fresh, Issued, OperatorKey};
use rutent_core_orch::segments::{
    Answered, Graded, Grading, Live, Modules, NoProxy, Parts, ProvidersWord, Ran, RecordWanted,
    SegmentOutcome, Segments, Short, ToGrade,
};
use rutent_core_orch::snapshot::{Clock, Exposures, Reading, RouteRefusal};
use rutent_prov::catalogue::{Catalogue, Instant};
use rutent_prov::module::lifecycle::{LifecycleRefusal, Move, MoveReason, SegmentRecord};
use rutent_prov::module::types::Events;
use rutent_prov::proxy::{CallAsked, RouteCalls, RouteNotNamed, judge_call};
use serde_json::{Value, json};

fn id(text: &str) -> Id {
    Id::new(text).unwrap()
}

fn read(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts")
        .join(path);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

struct TestClock(Cell<Reading>);

impl Clock for TestClock {
    fn now(&self) -> Reading {
        self.0.get()
    }
}

struct TestKey(SigningKey);

impl OperatorKey for TestKey {
    fn key(&self) -> PublicKey {
        PublicKey::new(base64url(self.0.verifying_key().as_bytes())).unwrap()
    }

    fn sign(&mut self, input: &[u8]) -> Option<[u8; 64]> {
        Some(self.0.sign(input).to_bytes())
    }
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

#[derive(Default)]
struct Ids(u64);

impl Fresh for Ids {
    fn id(&mut self) -> Id {
        self.0 += 1;
        id(&format!("id-{:04}", self.0))
    }
}

fn receipt(index: usize) -> Receipt {
    serde_json::from_value(json!({
        "log": "log-1",
        "index": index,
        "entry": { "algorithm": "sha-256", "value": format!("{index:064x}") },
    }))
    .unwrap()
}

/// The log's entries, and whether it refuses the result entry of a read of a private node's record.
#[derive(Default)]
struct KeptLog(Vec<Entry>, bool);

impl Log for KeptLog {
    fn append(&mut self, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
        if self.1
            && let Entry::Verified(v) = entry.entry()
            && let What::Result { effect } = &v.what
            && self.0.iter().enumerate().any(|(i, e)| {
                matches!(e, Entry::Verified(v) if matches!(&v.what, What::Effect {
                    action: rutent_contracts::core_internal::Action::ReadNodeRecord { .. }, ..
                })) && format!("{:?}", receipt(i)) == format!("{effect:?}")
            })
        {
            return Err(AppendFailure::Unavailable);
        }
        self.0.push(entry.entry().clone());
        Ok(receipt(self.0.len() - 1))
    }
}

#[derive(Default)]
struct Store(usize);

impl Evidence for Store {
    fn keep(&mut self, _: &[u8]) -> Result<Kept, AppendFailure> {
        self.0 += 1;
        Ok(Kept {
            commitment: serde_json::from_value(
                json!({ "algorithm": "sha-256", "value": format!("{:064x}", self.0) }),
            )
            .unwrap(),
            restates: None,
        })
    }

    fn fetch(&mut self, _: &ReadCheck) -> Result<Fetched, AppendFailure> {
        Ok(Fetched::Erased)
    }
}

/// Policy that permits every move, its entry at a receipt of its own.
struct Permitting(usize);

impl Decisions for Permitting {
    fn decide(&mut self, request: &DecisionRequest) -> Result<Decision, AppendFailure> {
        self.0 += 1;
        Ok(Decision {
            request: request.request.clone(),
            decision: id(&format!("dec-{}", self.0)),
            outcome: Answer::Permit {},
            receipt: receipt(10_000 + self.0),
        })
    }
}

/// The platform's routes and lifecycle, as Core uses them; each module refuses before it passes anything out.
struct Fake {
    routes: RouteCalls,
    declaration: Declaration,
    /// For each operation handed over: its transaction, and the route check of three calls its provider might make.
    judged: Vec<(String, [Option<CallRefusalReason>; 3])>,
    staged: Option<String>,
    promoted: Vec<(String, String)>,
    /// Each segment ends on 1.1.0, moved there from 1.0.0 when 1.0.0 was marked stale.
    moved: bool,
    /// The bytes the platform hands back for each operation, where set, in place of a refusal.
    answer: Option<Vec<u8>>,
    /// A withdrawal is answered as succeeded, signed by its provider, as the route's record states it.
    settles_the_withdrawal: bool,
    /// Core's clock, which the run reads: the answer's time moves it where `answers_at` says.
    clock: std::rc::Rc<TestClock>,
    /// Where Core's clock stands when the platform hands the answer back, in seconds, where set.
    answers_at: Option<u64>,
    /// The protocol version the settled answer is made under, where it isn't the current one.
    answers_under: Option<String>,
    /// The platform hands back nothing, and the operation ended with its outcome unknown.
    unknown: bool,
    /// How many questions of a private node's record were put, and whether the first is refused.
    record_questions: usize,
    /// The log refuses the result entry of a read of a private node's record.
    refuse_read_results: bool,
    /// How far Core's clock moves between one run of the part and the next, in seconds.
    step_between_runs: u64,
    /// How many operations were handed over.
    carried: usize,
    /// The platform refuses every operation handed over as not the one its effect permits.
    not_permitted: bool,
    /// The payer instruction the settled withdrawal's result carries, where set (provider-role 5.0.0).
    payer_instruction: Option<Value>,
    /// The settled withdrawal's payer instruction is changed after its reserve signed the result.
    swaps_the_payer_instruction: bool,
    /// The settled withdrawal's result, as the platform handed it back.
    handed_back: Option<Vec<u8>>,
    /// The outcome the withdrawal's signed result states, where it isn't `succeeded`.
    withdrawal_outcome: Option<Value>,
}

impl Modules for Fake {
    fn begin_segment(&mut self, _: &Id, _: &Identifier) -> Result<String, PlatformRefusal> {
        Ok("1.0.0".into())
    }

    fn name_calls(
        &mut self,
        transaction: &Identifier,
        record: &DecisionRecord,
        at: (usize, usize),
        segment: &Identifier,
    ) -> Result<usize, RouteNotNamed> {
        self.routes.name_segment(transaction, record, at, segment)
    }

    fn carry_out(
        &mut self,
        _: &Effect,
        provider: &Id,
        operation: &Statement<Operation>,
    ) -> Answered {
        self.carried += 1;
        if self.not_permitted {
            return Answered::Refused(PlatformRefusal::NotPermitted);
        }
        let transaction = serde_json::to_value(&operation.statement).unwrap()["transaction"]
            .as_str()
            .unwrap()
            .to_owned();
        let judged = |callee: &str, kind: OperationKind| {
            judge_call(
                &self.declaration,
                &self.routes,
                &CallAsked {
                    caller: provider.as_str(),
                    transaction: &transaction,
                    callee,
                    kind,
                    claimed: Some(kind),
                    in_flight: true,
                },
            )
            .refusal
        };
        let judged = [
            judged("exchange-a", OperationKind::Conversion),
            judged("exchange-a", OperationKind::Withdrawal),
            judged("reserve-wallet", OperationKind::Deposit),
        ];
        let withdrawal =
            serde_json::to_value(&operation.statement).unwrap()["kind"] == "withdrawal";
        self.judged.push((transaction.clone(), judged));
        if self.settles_the_withdrawal && withdrawal {
            let outcome = json!({
                "status": "succeeded", "amount_in": "100000000", "amount_out": "99900000",
                "fee": { "asset": "COP", "amount": "100000" },
                "evidence": [{ "grade": 3, "reference": "reserve-bank-co:book-1", "by": "reserve-bank-co" }],
            });
            let outcome = self.withdrawal_outcome.clone().unwrap_or(outcome);
            let mut body =
                json!({ "kind": "withdrawal", "transaction": transaction, "outcome": outcome });
            if let Some(instruction) = &self.payer_instruction {
                body["payer_instruction"] = instruction.clone();
            }
            let mut envelope = snapshot_support::envelope(
                &snapshot_support::deployment(),
                rutent_contracts::provider_role::RESULT_SHAPE,
                "reserve-bank-co",
                1_794_200_000,
                body,
            );
            if let Some(version) = &self.answers_under {
                envelope["protocol_version"] = version.as_str().into();
            }
            if let Some(at) = self.answers_at {
                self.clock.0.set(Reading::at(at));
            }
            let mut signed = snapshot_support::sign(
                envelope,
                &snapshot_support::statements_key("reserve-bank-co", 1),
            );
            if self.swaps_the_payer_instruction {
                let mut swapped: Value = serde_json::from_slice(&signed).unwrap();
                swapped["statement"]["payer_instruction"]["value"] =
                    "made-up-key-of-someone-else".into();
                signed = serde_json::to_vec(&swapped).unwrap();
            }
            self.handed_back = Some(signed.clone());
            return Answered::Bytes(signed);
        }
        if self.unknown {
            return Answered::Refused(PlatformRefusal::OutcomeUnknown);
        }
        match &self.answer {
            Some(bytes) => Answered::Bytes(bytes.clone()),
            None => Answered::Refused(PlatformRefusal::Unavailable),
        }
    }

    fn ask_for_record(&mut self, _: &Effect, _: &Id, _: &Statement<Operation>) -> Answered {
        self.record_questions += 1;
        // The first is refused; the next come back.
        if self.record_questions == 1 {
            Answered::Refused(PlatformRefusal::Unavailable)
        } else {
            Answered::Bytes(b"{}".to_vec())
        }
    }

    fn take_events(&mut self) -> Events {
        Events::default()
    }

    fn end_segment(&mut self, transaction: &Identifier) -> Option<SegmentRecord> {
        self.moved.then(|| SegmentRecord {
            transaction: transaction.as_str().to_owned(),
            provider: "reserve-bank-co".into(),
            began_on: "1.0.0".into(),
            runs_on: "1.1.0".into(),
            moves: vec![Move {
                from: "1.0.0".into(),
                to: "1.1.0".into(),
                reason: MoveReason::Stale,
                at: Instant(1_794_200_000),
            }],
        })
    }

    fn end_calls(&mut self, transaction: &Identifier) {
        self.routes.end(transaction);
    }

    fn staged(&self, _: &Id) -> Option<String> {
        self.staged.clone()
    }

    fn promote(
        &mut self,
        _: &Effect,
        provider: &Id,
        by: &Id,
        _: Instant,
    ) -> Result<String, LifecycleRefusal> {
        let staged = self.staged.take().ok_or(LifecycleRefusal::NotStaged)?;
        self.promoted
            .push((provider.as_str().to_owned(), by.as_str().to_owned()));
        Ok(staged)
    }
}

fn fake() -> Fake {
    let mut artefact = read(
        "module-interface/fixtures/valid/admission-artefact-of-a-first-release-freshly-accepted.json",
    );
    let declaration = &mut artefact["assertion"]["statement"]["declaration"];
    declaration["provider"] = "reserve-bank-co".into();
    declaration["outside"]["calls"] = json!([
        { "callee": "exchange-a", "kinds": ["conversion", "withdrawal"] },
        { "callee": "reserve-wallet", "kinds": ["deposit"] },
    ]);
    Fake {
        routes: RouteCalls::default(),
        declaration: serde_json::from_value(declaration.clone()).unwrap(),
        judged: Vec::new(),
        staged: None,
        promoted: Vec::new(),
        moved: false,
        answer: None,
        settles_the_withdrawal: false,
        clock: std::rc::Rc::new(TestClock(Cell::new(Reading::at(1_794_200_000)))),
        answers_at: None,
        answers_under: None,
        unknown: false,
        record_questions: 0,
        refuse_read_results: false,
        step_between_runs: 0,
        carried: 0,
        not_permitted: false,
        payer_instruction: None,
        swaps_the_payer_instruction: false,
        handed_back: None,
        withdrawal_outcome: None,
    }
}

/// A catalogue in which the route's withdrawal may run (`T-020-09`): its reserve joined, declaring the grade of its
/// evidence, its tuple's floor set, and its private node `ledger-in` with a holding account. The rest of the route's
/// providers aren't in it, since no segment after the withdrawal is handed over here.
fn admitting() -> Catalogue {
    admitting_held(Held::Private)
}

const HELD_ADDRESS: &str = "0x00000000000000000000000000000000000a11ce";

/// How `ledger-in`, the node the route's value rests at, is held.
#[derive(Clone, Copy)]
enum Held {
    /// A private node of its publisher's, as the route was built for.
    Private,
    /// A public node held by the operator's wallet at `HELD_ADDRESS`.
    Operator,
    /// A public node nothing holds yet: the test registers its account after the providers have joined.
    Public,
    /// A public node held by `reserve-bank-co`'s own account at `HELD_ADDRESS`, its advertisement declaring it or not.
    Reserve { declared: bool },
}

/// [`admitting`], with `ledger-in` held as `held`.
fn admitting_held(held: Held) -> Catalogue {
    use rutent_contracts::provider_role::EvidenceGrade;
    use rutent_prov::catalogue::tuples_of;
    let mut ad = snapshot_support::reserve("reserve-bank-co", "bank-co");
    let mut value = serde_json::to_value(&ad).unwrap();
    value["offers"]["reserve"]["tuples"] = json!([{
        "origin": { "network": "co-ach" }, "destination": "ledger-in", "asset": "COP",
        "decimals": { "origin": 2, "destination": 2 },
        "terms": { "bands": [{ "min": "1", "max": "1000000000000" }], "reporting": "gross", "required_inputs": [] },
    }]);
    value["private_nodes"] = json!(if matches!(held, Held::Private) {
        vec!["ledger-in"]
    } else {
        vec![]
    });
    if matches!(held, Held::Reserve { declared: true }) {
        value["offers"]["reserve"]["declaration"]["holding_accounts"] =
            json!([{ "node": "ledger-in", "address": HELD_ADDRESS, "asset": "COP" }]);
    }
    ad = serde_json::from_value(value).unwrap();
    let mut catalogue = Catalogue::new();
    catalogue.set_context(
        snapshot_support::deployment(),
        rutent_contracts::provider_role::VERSION,
    );
    catalogue
        .grant(snapshot_support::grant("g-0", &ad, 5_000_000_000))
        .unwrap();
    catalogue
        .trust_advertising_key(
            "g-0",
            snapshot_support::public_key(&snapshot_support::advertising_key("reserve-bank-co")),
        )
        .unwrap();
    let keys = snapshot_support::keys_of(
        "reserve-bank-co",
        &[&snapshot_support::statements_key("reserve-bank-co", 1)],
    );
    catalogue
        .join(
            &snapshot_support::advertisement_bytes(&ad, keys, snapshot_support::JOINED_AT),
            Instant(snapshot_support::JOINED_AT),
        )
        .unwrap();
    for key in tuples_of(&ad) {
        catalogue.set_evidence_floor(key, EvidenceGrade::Statement);
    }
    match held {
        Held::Private => catalogue
            .register_private_holding("ledger-in", "bank-co", "holding")
            .unwrap(),
        Held::Operator => {
            catalogue.add_public_node("ledger-in").unwrap();
            catalogue.publish_operator_module("wallet-module").unwrap();
            catalogue
                .register_public_holding("ledger-in", "wallet-module", HELD_ADDRESS)
                .unwrap();
        }
        Held::Public => catalogue.add_public_node("ledger-in").unwrap(),
        Held::Reserve { .. } => {
            catalogue.add_public_node("ledger-in").unwrap();
            catalogue
                .register_reserve_holding("ledger-in", "reserve-bank-co", HELD_ADDRESS, "COP")
                .unwrap();
        }
    }
    catalogue
}

/// `admitting()`, with the route's final reserve, `reserve-wallet`, joined too: its deposit from `ledger-in` to
/// `polygon`, declaring `payouts` as given (`None` for no declaration), at the same publisher as the first reserve.
fn admitting_with_wallet(payouts: Option<&str>) -> Catalogue {
    admitting_with_wallet_held(payouts, Held::Private)
}

/// [`admitting_with_wallet`], with `ledger-in` held as `held`.
fn admitting_with_wallet_held(payouts: Option<&str>, held: Held) -> Catalogue {
    use rutent_contracts::provider_role::EvidenceGrade;
    use rutent_prov::catalogue::tuples_of;
    let ad = snapshot_support::reserve("reserve-wallet", "bank-co");
    let mut value = serde_json::to_value(&ad).unwrap();
    let mut tuple = json!({
        "origin": "ledger-in", "destination": { "network": "polygon" }, "asset": "USDC",
        "decimals": { "origin": 6, "destination": 6 },
        "terms": { "bands": [{ "min": "1", "max": "1000000000000" }], "reporting": "gross", "required_inputs": [] },
    });
    if let Some(payouts) = payouts {
        tuple["payouts"] = payouts.into();
    }
    value["offers"]["reserve"]["tuples"] = json!([tuple]);
    value["private_nodes"] = json!(if matches!(held, Held::Private) {
        vec!["ledger-in"]
    } else {
        vec![]
    });
    let ad: rutent_contracts::provider_role::Advertisement = serde_json::from_value(value).unwrap();
    let mut catalogue = admitting_held(held);
    catalogue
        .grant(snapshot_support::grant("g-1", &ad, 5_000_000_000))
        .unwrap();
    catalogue
        .trust_advertising_key(
            "g-1",
            snapshot_support::public_key(&snapshot_support::advertising_key("reserve-wallet")),
        )
        .unwrap();
    let keys = snapshot_support::keys_of(
        "reserve-wallet",
        &[&snapshot_support::statements_key("reserve-wallet", 1)],
    );
    catalogue
        .join(
            &snapshot_support::advertisement_bytes(&ad, keys, snapshot_support::JOINED_AT),
            Instant(snapshot_support::JOINED_AT),
        )
        .unwrap();
    for key in tuples_of(&ad) {
        catalogue.set_evidence_floor(key, EvidenceGrade::Statement);
    }
    catalogue
}

/// `catalogue` with `exchange-a` joined, its exchange at `ledger-in` allowed to be routed through.
fn with_the_exchange(catalogue: Catalogue) -> Catalogue {
    with_the_exchange_owning(catalogue, false)
}

/// [`with_the_exchange`], `exchange-a` owning the account at `ledger-in` as a reserve where `owns`: its advertisement
/// declares it and the register names it, over a public node of `Held::Public`.
fn with_the_exchange_owning(catalogue: Catalogue, owns: bool) -> Catalogue {
    with_the_exchange_as(catalogue, owns, owns, true)
}

/// [`with_the_exchange_owning`] in its parts: `exchange-a`'s advertisement declares the account at `ledger-in` where
/// `declares`, the register names it as `exchange-a`'s where `registers`, and its exchange is given an evidence floor
/// (so admitted) where `floor`.
fn with_the_exchange_as(
    mut catalogue: Catalogue,
    declares: bool,
    registers: bool,
    floor: bool,
) -> Catalogue {
    use rutent_contracts::provider_role::EvidenceGrade;
    use rutent_prov::catalogue::{Category, Endpoint, TupleKey};
    let mut ad = snapshot_support::reserve("exchange-a", "exchange-co");
    if declares {
        let mut value = serde_json::to_value(&ad).unwrap();
        value["offers"]["reserve"]["declaration"]["holding_accounts"] =
            json!([{ "node": "ledger-in", "address": HELD_ADDRESS, "asset": "COP" }]);
        ad = serde_json::from_value(value).unwrap();
    }
    catalogue
        .grant(snapshot_support::grant("g-2", &ad, 5_000_000_000))
        .unwrap();
    catalogue
        .trust_advertising_key(
            "g-2",
            snapshot_support::public_key(&snapshot_support::advertising_key("exchange-a")),
        )
        .unwrap();
    let keys = snapshot_support::keys_of(
        "exchange-a",
        &[&snapshot_support::statements_key("exchange-a", 1)],
    );
    catalogue
        .join(
            &snapshot_support::advertisement_bytes(&ad, keys, snapshot_support::JOINED_AT),
            Instant(snapshot_support::JOINED_AT),
        )
        .unwrap();
    if floor {
        catalogue.set_evidence_floor(
            TupleKey {
                category: Category::Exchange,
                origin: Endpoint::Inner("ledger-in".into()),
                destination: Endpoint::Inner("ledger-in".into()),
                asset: "COP".into(),
                to_asset: Some("USDC".into()),
            },
            EvidenceGrade::Statement,
        );
    }
    if registers {
        catalogue
            .register_reserve_holding("ledger-in", "exchange-a", HELD_ADDRESS, "COP")
            .unwrap();
    }
    catalogue
}

fn core() -> Actor {
    Actor {
        party: id("rutent"),
        acts: id("rutent-core"),
        role: Role::Core,
        kind: ActorKind::Component,
    }
}

fn operator() -> Actor {
    Actor {
        party: id("operator"),
        acts: id("ops-lead"),
        role: Role::Operator,
        kind: ActorKind::Person,
    }
}

/// The router-api fixture's route, withdrawal, exchange and deposit, its withdrawal naming a call to the exchange
/// for the conversion, from a calls figure of its release.
fn record_naming_a_call() -> DecisionRecord {
    let mut envelope = read("router-api/fixtures/valid/decision-record-split-of-one-part.json");
    let record = &mut envelope["statement"];
    let origin = record["snapshot"]["figures"][0]["origin"].clone();
    record["snapshot"]["figures"].as_array_mut().unwrap().push(json!({
        "figure_id": "f-w-calls",
        "origin": origin,
        "age_seconds": 0,
        "value": { "kind": "calls", "calls": [{ "callee": "exchange-a", "kinds": ["conversion"] }] },
    }));
    let chosen = record["chosen"].as_str().unwrap().to_owned();
    let candidate = record["candidates"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["candidate_id"] == chosen.as_str())
        .unwrap();
    let withdrawal = &mut candidate["parts"][0]["operations"][0];
    assert_eq!(withdrawal["kind"], "withdrawal");
    withdrawal["figures"]
        .as_array_mut()
        .unwrap()
        .push("f-w-calls".into());
    withdrawal["calls"] = json!([{ "callee": "exchange-a", "kind": "conversion" }]);
    serde_json::from_value(record.clone()).expect("the record names its calls")
}

/// Runs the record's first part over `modules`, with a log, a store and policy permitting every move.
fn run(modules: &mut Fake) -> (Ran, KeptLog) {
    run_over(modules, admitting())
}

/// [`run`] over `catalogue`.
fn run_over(modules: &mut Fake, catalogue: Catalogue) -> (Ran, KeptLog) {
    let (mut ran, log) = run_over_each(modules, vec![catalogue]);
    (ran.remove(0), log)
}

/// The part run once over each catalogue in turn, by one `Segments`, one log and one store: Core run again after the
/// catalogue changed.
fn run_over_each(modules: &mut Fake, catalogues: Vec<Catalogue>) -> (Vec<Ran>, KeptLog) {
    run_over_each_with(modules, catalogues, &mut ProvidersWord, &mut Permitting(0))
}

/// [`run_over_each`] under `grading` and `policy`.
fn run_over_each_with(
    modules: &mut Fake,
    catalogues: Vec<Catalogue>,
    grading: &mut dyn Grading,
    policy: &mut dyn Decisions,
) -> (Vec<Ran>, KeptLog) {
    let (ran, _, log) = run_over_each_probed(modules, catalogues, grading, policy);
    (ran, log)
}

/// [`run_over_each_with`], and after each run whether the part reads as refused by its guard (`guard_refused`).
fn run_over_each_probed(
    modules: &mut Fake,
    catalogues: Vec<Catalogue>,
    grading: &mut dyn Grading,
    policy: &mut dyn Decisions,
) -> (Vec<Ran>, Vec<bool>, KeptLog) {
    let (ran, refused, _, log) = run_series(modules, catalogues, grading, policy);
    (ran, refused, log)
}

/// [`run_over_each_probed`], and after each run how many segments hold a transaction kept for their move's next try.
fn run_series(
    modules: &mut Fake,
    catalogues: Vec<Catalogue>,
    grading: &mut dyn Grading,
    policy: &mut dyn Decisions,
) -> (Vec<Ran>, Vec<bool>, Vec<usize>, KeptLog) {
    let (ran, refused, kept, log, _) = run_series_keeping(modules, catalogues, grading, policy);
    (ran, refused, kept, log)
}

/// [`run_series`], and the segments as the runs left them.
fn run_series_keeping(
    modules: &mut Fake,
    catalogues: Vec<Catalogue>,
    grading: &mut dyn Grading,
    policy: &mut dyn Decisions,
) -> (Vec<Ran>, Vec<bool>, Vec<usize>, KeptLog, Segments) {
    let record = record_naming_a_call();
    let clock = std::rc::Rc::clone(&modules.clock);
    let modules_step = modules.step_between_runs;
    let mut log = KeptLog(Vec::new(), modules.refuse_read_results);
    let mut store = Store::default();
    let mut key = TestKey(SigningKey::from_bytes(&[7; 32]));
    let mut ids = Ids::default();
    let issued = Issued::new();
    let mut exposures = Exposures::new();
    let mut segments = Segments::new();
    let (order, part, auth, origin) = (id("ord-1"), id("p1"), id("auth-1"), id("reserve-bank-co"));
    let plan = [id("p1-s1"), id("p1-s2"), id("p1-s3")];
    let end = RouteEnd {
        destination: Destination {
            reserve: id("reserve-wallet"),
            node: OuterNode {
                network: "polygon".into(),
            },
            account: id("acct-2"),
        },
        to_asset: Denomination {
            id: "USDC".into(),
            decimals: 6,
        },
        delivers: rutent_contracts::router_api::Amount::new("1").unwrap(),
    };
    let (caller, core_actor, operator_actor) = (core(), core(), operator());
    let session = id("session-1");
    let inputs = BTreeMap::new();
    let live = Live {
        order: &order,
        part: &part,
        segments: &plan,
        record: &record,
        at: 0,
        authorisation: &auth,
        origin_reserve: &origin,
        route: &end,
        caller: &caller,
        core: &core_actor,
        operator: &operator_actor,
        session: Some(&session),
        inputs: &inputs,
        floor: None,
        record_entry: None,
    };
    let mut ran = Vec::new();
    let mut refused = Vec::new();
    let mut kept = Vec::new();
    for catalogue in &catalogues {
        let mut parts = Parts {
            clock: &*clock,
            catalogue,
            log: &mut log,
            evidence: &mut store,
            decisions: &mut *policy,
            modules: &mut *modules,
            uses: &mut NoProxy,
            grading: &mut *grading,
            operator_key: &mut key,
            fresh: &mut ids,
            issued: &issued,
            exposures: &mut exposures,
            channel: &mut rutent_core_orch::notice::Unbuilt,
        };
        ran.push(segments.run_part(&mut parts, &live).unwrap());
        refused.push(segments.guard_refused(&order, &part));
        kept.push(segments.kept_move_transactions());
        let now = clock.0.get();
        clock.0.set(Reading::at(now.seconds + modules_step));
    }
    (ran, refused, kept, log, segments)
}

/// The part run over `run_over`, its first segment left with no outcome known, then a later statement about it judged over
/// `late_over` with the clock at `lands_at`: Core's late answer, after the catalogue changed.
fn run_then_late(
    modules: &mut Fake,
    run_over: Catalogue,
    late_over: Catalogue,
    late: impl FnOnce(&Fake) -> Vec<u8>,
    lands_at: u64,
) -> Result<rutent_core_orch::segments::Late, rutent_core_orch::segments::LateRefused> {
    run_then_lates(
        modules,
        run_over,
        late_over,
        vec![(false, Box::new(late))],
        lands_at,
    )
    .0
    .remove(0)
    .map(|late| late.expect("judged as a later statement"))
}

/// A later statement a test makes, from what the fake modules hold.
type MakeLate<'a> = Box<dyn FnOnce(&Fake) -> Vec<u8> + 'a>;

/// What a later statement came to: what Core's judging of it as a later statement said (`Some`), or, for one the
/// platform handed over (`None`), only that the segments took it as the reserve's word.
type LateJudged =
    Result<Option<rutent_core_orch::segments::Late>, rutent_core_orch::segments::LateRefused>;

/// [`run_then_late`], with each of `lates` judged in turn: what each came to, and the segments after the last. One
/// marked `true` is a late answer the platform handed over, taken as `Segments::late_payer_instruction` takes it; the
/// others are later statements, judged by `Segments::late_statement`.
fn run_then_lates(
    modules: &mut Fake,
    run_over: Catalogue,
    late_over: Catalogue,
    lates: Vec<(bool, MakeLate<'_>)>,
    lands_at: u64,
) -> (Vec<LateJudged>, Segments) {
    let record = record_naming_a_call();
    let clock = std::rc::Rc::clone(&modules.clock);
    let mut log = KeptLog(Vec::new(), modules.refuse_read_results);
    let mut store = Store::default();
    let mut policy = Permitting(0);
    let mut key = TestKey(SigningKey::from_bytes(&[7; 32]));
    let mut ids = Ids::default();
    let issued = Issued::new();
    let mut exposures = Exposures::new();
    let mut segments = Segments::new();
    let (order, part, auth, origin) = (id("ord-1"), id("p1"), id("auth-1"), id("reserve-bank-co"));
    let plan = [id("p1-s1"), id("p1-s2"), id("p1-s3")];
    let end = RouteEnd {
        destination: Destination {
            reserve: id("reserve-wallet"),
            node: OuterNode {
                network: "polygon".into(),
            },
            account: id("acct-2"),
        },
        to_asset: Denomination {
            id: "USDC".into(),
            decimals: 6,
        },
        delivers: rutent_contracts::router_api::Amount::new("1").unwrap(),
    };
    let (caller, core_actor, operator_actor) = (core(), core(), operator());
    let session = id("session-1");
    let inputs = BTreeMap::new();
    let live = Live {
        order: &order,
        part: &part,
        segments: &plan,
        record: &record,
        at: 0,
        authorisation: &auth,
        origin_reserve: &origin,
        route: &end,
        caller: &caller,
        core: &core_actor,
        operator: &operator_actor,
        session: Some(&session),
        inputs: &inputs,
        floor: None,
        record_entry: None,
    };
    {
        let catalogue = &run_over;
        let mut parts = Parts {
            clock: &*clock,
            catalogue,
            log: &mut log,
            evidence: &mut store,
            decisions: &mut policy,
            modules: &mut *modules,
            uses: &mut NoProxy,
            grading: &mut ProvidersWord,
            operator_key: &mut key,
            fresh: &mut ids,
            issued: &issued,
            exposures: &mut exposures,
            channel: &mut rutent_core_orch::notice::Unbuilt,
        };
        segments.run_part(&mut parts, &live).unwrap();
    }
    clock.0.set(Reading::at(lands_at));
    let mut judged = Vec::new();
    for (handed, late) in lates {
        let late = late(modules);
        let mut parts = Parts {
            clock: &*clock,
            catalogue: &late_over,
            log: &mut log,
            evidence: &mut store,
            decisions: &mut policy,
            modules: &mut *modules,
            uses: &mut NoProxy,
            grading: &mut ProvidersWord,
            operator_key: &mut key,
            fresh: &mut ids,
            issued: &issued,
            exposures: &mut exposures,
            channel: &mut rutent_core_orch::notice::Unbuilt,
        };
        judged.push(if handed {
            if segments.late_payer_instruction(&mut parts, &live, &plan[0], &late) {
                Ok(None)
            } else {
                Err(rutent_core_orch::segments::LateRefused::NotCounted)
            }
        } else {
            segments
                .late_statement(&mut parts, &live, &plan[0], &late)
                .map(Some)
        });
    }
    (judged, segments)
}

/// The live withdrawal names its call to the exchange's conversion and no other: the route check lets that one
/// through and refuses another kind to the same callee, and a call to another provider, while the segment is live;
/// once it has ended, it names none. The exchange's segment, whose operation names no call, names none.
// verifies: REQ-MDL-21, REQ-MDL-9
#[test]
fn call_the_live_segment_doesnt_name_is_refused() {
    let mut modules = fake();
    let (ran, log) = run(&mut modules);
    let Ran::Segments(done) = &ran else {
        panic!("{ran:?}");
    };
    assert!(matches!(done[0].outcome, SegmentOutcome::NotHandedOver(_)));
    let (transaction, judged) = &modules.judged[0];
    assert_eq!(
        judged[0], None,
        "the call the live segment names passes the route check"
    );
    assert_eq!(
        judged[1],
        Some(CallRefusalReason::NotNamedByRoute),
        "another kind is refused"
    );
    assert_eq!(
        judged[2],
        Some(CallRefusalReason::NotNamedByRoute),
        "another callee is refused"
    );
    assert!(
        modules
            .routes
            .naming(
                transaction,
                "reserve-bank-co",
                "exchange-a",
                OperationKind::Conversion
            )
            .is_none(),
        "the segment ended, and its calls with it"
    );
    // The effect was recorded before the operation was handed over, and its one result says it failed: the platform
    // refused it before its module passed anything out.
    let kinds: Vec<_> = log
        .0
        .iter()
        .filter_map(|e| match e {
            Entry::Verified(v) => Some((&v.what, &v.outcome)),
            Entry::Stated(_) => None,
        })
        .filter(|(w, _)| matches!(w, What::Effect { .. } | What::Result { .. }))
        .map(|(w, o)| (matches!(w, What::Effect { .. }), *o))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (true, Outcome::ToTakeEffect {}),
            (false, Outcome::Failed {})
        ]
    );
}

/// An operation the platform refused as not the one its effect permits moved nothing: the segment fails, as for any
/// refusal that proves nothing passed out, and the effect's one result says so.
// verifies: INV-7
#[test]
fn an_operation_refused_as_not_permitted_fails_the_segment() {
    let mut modules = fake();
    modules.not_permitted = true;
    let (ran, log) = run(&mut modules);
    let Ran::Segments(done) = &ran else {
        panic!("{ran:?}");
    };
    assert!(matches!(done[0].outcome, SegmentOutcome::NotHandedOver(_)));
    let kinds: Vec<_> = log
        .0
        .iter()
        .filter_map(|e| match e {
            Entry::Verified(v) => Some((&v.what, &v.outcome)),
            Entry::Stated(_) => None,
        })
        .filter(|(w, _)| matches!(w, What::Effect { .. } | What::Result { .. }))
        .map(|(w, o)| (matches!(w, What::Effect { .. }), *o))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (true, Outcome::ToTakeEffect {}),
            (false, Outcome::Failed {})
        ]
    );
}

/// Core never hands the operation over again under the effect it was refused on: running the part again after the
/// refusal carries out nothing more.
// verifies: INV-7, INV-8
#[test]
fn an_operation_refused_as_not_permitted_is_never_retried_under_the_same_effect() {
    let mut modules = fake();
    modules.not_permitted = true;
    let (_, log) = run_over_each(&mut modules, vec![admitting(), admitting()]);
    assert_eq!(modules.carried, 1, "handed over once, and never again");
    let effects = log
        .0
        .iter()
        .filter(|e| matches!(e, Entry::Verified(v) if matches!(v.what, What::Effect { .. })))
        .count();
    assert_eq!(effects, 1, "no second effect was recorded to retry under");
}

/// The record of a segment that moved, from a version marked stale to the one in force, reaches the log when the
/// segment ends, with its move.
// verifies: REQ-MDL-5
#[test]
fn segment_record_reaches_the_log_with_each_move_when_it_ends() {
    let mut modules = fake();
    modules.moved = true;
    let (_, log) = run(&mut modules);
    let records: Vec<_> = log
        .0
        .iter()
        .filter_map(|e| match e {
            Entry::Verified(v) => match &v.what {
                What::HandOver {
                    item:
                        rutent_contracts::core_internal::HandedOver::SegmentRecord {
                            began_on,
                            runs_on,
                            moves,
                            ..
                        },
                    ..
                } => Some((began_on.clone(), runs_on.clone(), moves.clone())),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect();
    assert_eq!(records.len(), 1, "the withdrawal's segment ended");
    let (began_on, runs_on, moves) = &records[0];
    assert_eq!((began_on.as_str(), runs_on.as_str()), ("1.0.0", "1.1.0"));
    assert_eq!(
        moves,
        &vec![rutent_contracts::core_internal::Move {
            from: id("1.0.0"),
            to: id("1.1.0"),
            reason: rutent_contracts::core_internal::MoveReason::Stale,
            at: Timestamp::new(Instant(1_794_200_000).rfc3339().unwrap()).unwrap(),
        }]
    );
}

/// The stated entries the log holds claimed by `maker`, each with who it says relayed it.
fn relays_of(log: &KeptLog, maker: &str) -> Vec<Option<Actor>> {
    log.0
        .iter()
        .filter_map(|entry| match entry {
            Entry::Stated(stated) if stated.attribution.maker().acts == id(maker) => {
                Some(stated.relayed_by.clone())
            }
            _ => None,
        })
        .collect()
}

/// A result of `maker`'s, signed by its statements key.
fn result_of(maker: &str) -> Vec<u8> {
    let body = json!({
        "kind": "withdrawal",
        "transaction": "tx-carried",
        "outcome": { "status": "refused", "refusal": { "class": "final" } },
    });
    snapshot_support::sign(
        snapshot_support::envelope(
            &snapshot_support::deployment(),
            rutent_contracts::provider_role::RESULT_SHAPE,
            maker,
            1_794_200_000,
            body,
        ),
        &snapshot_support::statements_key(maker, 1),
    )
}

/// The segment's provider hands back a result another provider signed: the entry is that maker's, unverified, and
/// names the provider the platform asked as its relay; the provider's own result names none.
// verifies: REQ-AUD-2
#[test]
fn segment_result_restated_by_a_relay_is_recorded_naming_the_relay() {
    let mut modules = fake();
    modules.answer = Some(result_of("exchange-a"));
    let (_, log) = run(&mut modules);
    let [relayed] = relays_of(&log, "exchange-a").try_into().unwrap();
    assert_eq!(
        relayed.expect("the relay is named").acts,
        id("reserve-bank-co")
    );

    let mut modules = fake();
    modules.answer = Some(result_of("reserve-bank-co"));
    let (_, log) = run(&mut modules);
    assert_eq!(relays_of(&log, "reserve-bank-co"), vec![None]);
}

/// The part's final deposit is at `reserve-wallet`, which declares `batched` payouts: one movement may pay several
/// orders, and a movement evidences one order's close, so the part could never close. The route guard refuses it at
/// the part's first segment, naming the deposit's place, and nothing is recorded as handed over or moved.
// verifies: REQ-ORD-33
#[test]
fn route_chosen_to_end_on_a_reserve_that_batches_payouts_is_refused_before_anything_is_handed_over()
{
    let mut modules = fake();
    let (ran, log) = run_over(&mut modules, admitting_with_wallet(Some("batched")));
    let Ran::Refused { refused, .. } = &ran else {
        panic!("{ran:?}");
    };
    assert_eq!(refused.reason, RouteRefusal::BatchedPayout(2));
    assert!(modules.judged.is_empty(), "no segment was handed over");
    assert!(
        log.0.iter().all(|e| !matches!(
            e,
            Entry::Verified(v) if matches!(v.what, What::Effect { .. })
        )),
        "no effect was recorded"
    );
}

/// The same route over a reserve that declares `per_order`, or nothing, is handed over as before.
// verifies: REQ-ORD-33
#[test]
fn route_ending_on_a_reserve_that_pays_per_order_is_handed_over() {
    for payouts in [Some("per_order"), None] {
        let mut modules = fake();
        let (ran, _) = run_over(&mut modules, admitting_with_wallet(payouts));
        assert!(
            matches!(ran, Ran::Segments(_)),
            "{payouts:?} is routed through: {ran:?}"
        );
    }
}

/// The part's withdrawal settled while its reserve paid per order. The reserve then re-advertises its deposit as
/// `batched`, and the next run, at the next segment (the exchange, not yet handed over), is refused before it:
/// `closable` reads the deposit at every segment not yet in flight, so only a part whose own deposit is already handed
/// over escapes the guard.
// verifies: REQ-ORD-33
#[test]
fn reserve_that_turns_batched_mid_route_is_refused_at_the_next_segment() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    // First run: the exchange isn't listed yet, so the part stops there, its withdrawal settled.
    let before = admitting_with_wallet(Some("per_order"));
    let after = with_the_exchange(admitting_with_wallet(Some("batched")));
    let (ran, _) = run_over_each(&mut modules, vec![before, after]);
    let Ran::Refused { refused, .. } = &ran[0] else {
        panic!("{:?}", ran[0]);
    };
    assert_eq!(refused.reason, RouteRefusal::ProviderNotListed(1));
    let Ran::Refused { refused, .. } = &ran[1] else {
        panic!("{:?}", ran[1]);
    };
    assert_eq!(refused.reason, RouteRefusal::BatchedPayout(2));
    assert_eq!(
        modules.judged.len(),
        1,
        "only the withdrawal was handed over"
    );
}

/// A part the guard refused is read as refused only while the guard refuses it: the withdrawal settled, the exchange
/// not listed, then listed, the part runs on and no longer reads as failed (`guard_refused`), so no recalculation is
/// read into a part that later ran. The refusal stays in the log as history. After the pass the part ran: the
/// withdrawal is settled and the next segment was tried, so what stops it now is the platform's answer on that segment
/// (the kit's fake has none), never the guard; and a run after it is no more refused.
// verifies: REQ-ORD-22
#[test]
fn part_refused_by_the_guard_and_then_admitted_no_longer_reads_as_refused() {
    use rutent_core_orch::segments::SegmentOutcome;
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let refusing = admitting_with_wallet(Some("per_order"));
    let admitting = with_the_exchange(admitting_with_wallet(Some("per_order")));
    let (ran, refused, log) = run_over_each_probed(
        &mut modules,
        vec![refusing, admitting.clone(), admitting],
        &mut ProvidersWord,
        &mut Permitting(0),
    );
    assert!(matches!(ran[0], Ran::Refused { .. }), "{:?}", ran[0]);
    let Ran::Segments(second) = &ran[1] else {
        panic!("{:?}", ran[1]);
    };
    // The part ran on after the pass: its withdrawal settled, and the exchange's segment was tried and the platform did
    // not take it (the fake has no answer for it): the guard did not stop it.
    assert!(
        matches!(second[0].outcome, SegmentOutcome::Settled { .. }),
        "{:?}",
        second[0]
    );
    assert!(
        matches!(second[1].outcome, SegmentOutcome::NotHandedOver(_)),
        "{:?}",
        second[1]
    );
    assert!(matches!(ran[2], Ran::Segments(_)), "{:?}", ran[2]);
    assert_eq!(
        refused,
        vec![true, false, false],
        "refused while refused, not after, and not again"
    );
    assert_eq!(
        order_refusals(&log),
        1,
        "the refusal stays as history, once"
    );
}

/// How many `order_refusal` entries the log holds.
fn order_refusals(log: &KeptLog) -> usize {
    log.0
        .iter()
        .filter(|e| matches!(e, Entry::Verified(v) if matches!(v.what, What::OrderRefusal { .. })))
        .count()
}

/// A grading that reads one private node's record at each grading of a segment and holds the segment for the first two
/// (so it is graded three times), taking an answer as a record where one came back.
struct ReadsTwiceOver {
    graded: usize,
    reads: Vec<bool>,
}

impl Grading for ReadsTwiceOver {
    fn records_wanted(&mut self, _: &ToGrade<'_>) -> Vec<RecordWanted> {
        vec![RecordWanted {
            node: "ledger-in".into(),
            provider: "reserve-bank-co".into(),
            about: vec!["tx-about".into()],
        }]
    }

    fn record_read(
        &mut self,
        _: &Id,
        _: &RecordWanted,
        answer: Option<(&Statement<Operation>, &[u8])>,
        _: &rutent_contracts::router_api::Timestamp,
    ) -> bool {
        self.reads.push(answer.is_some());
        answer.is_some()
    }

    fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
        self.graded += 1;
        if self.graded <= 2 {
            return Graded::Waits(Short::Unreadable);
        }
        ProvidersWord.grade(settled)
    }
}

/// Policy that refuses a read of a private node's record, counting how often it was asked, and permits everything else.
struct RefusingReads {
    permits: Permitting,
    asked: usize,
}

impl Decisions for RefusingReads {
    fn decide(&mut self, request: &DecisionRequest) -> Result<Decision, AppendFailure> {
        if matches!(
            request.action,
            rutent_contracts::core_internal::Action::ReadNodeRecord { .. }
        ) {
            self.asked += 1;
            return Ok(Decision {
                request: request.request.clone(),
                decision: id(&format!("refused-{}", self.asked)),
                outcome: Answer::Refuse {
                    class: rutent_contracts::core_internal::RefusalClass::NotPermitted,
                },
                receipt: receipt(20_000 + self.asked),
            });
        }
        self.permits.decide(request)
    }
}

/// A read of a private node's record that came to nothing is tried again when its segment is graded again once the retry
/// cadence has passed (an hour: the runs here are an hour apart), and one that was taken is not; a read policy refused is not asked again either (`REQ-ORD-41`, `T-020-58`, the review's M1).
// verifies: REQ-ORD-41
#[test]
fn a_read_that_failed_is_tried_again_and_one_taken_or_refused_is_not() {
    // The first question gets no answer, the second is taken: asked twice over three gradings, and no third time.
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.step_between_runs = 3600;
    let mut grading = ReadsTwiceOver {
        graded: 0,
        reads: Vec::new(),
    };
    run_over_each_with(
        &mut modules,
        vec![admitting(), admitting(), admitting()],
        &mut grading,
        &mut Permitting(0),
    );
    assert!(grading.graded >= 3, "the segment was graded again");
    assert_eq!(modules.record_questions, 2, "retried once, then taken");
    assert_eq!(grading.reads, [false, true]);

    // Refused by policy: decided once, never asked, never decided again.
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.step_between_runs = 3600;
    let mut grading = ReadsTwiceOver {
        graded: 0,
        reads: Vec::new(),
    };
    let mut policy = RefusingReads {
        permits: Permitting(0),
        asked: 0,
    };
    run_over_each_with(
        &mut modules,
        vec![admitting(), admitting(), admitting()],
        &mut grading,
        &mut policy,
    );
    assert!(grading.graded >= 3);
    assert_eq!(modules.record_questions, 0, "nothing was asked");
    assert_eq!(policy.asked, 1, "decided once");

    // A log that can't take the result of a read: the answer, though it came back, is not used (`T-020-58`, L4), and the
    // read is tried again next time.
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.step_between_runs = 3600;
    modules.refuse_read_results = true;
    let mut grading = ReadsTwiceOver {
        graded: 0,
        reads: Vec::new(),
    };
    run_over_each_with(
        &mut modules,
        vec![admitting(), admitting(), admitting()],
        &mut grading,
        &mut Permitting(0),
    );
    assert!(modules.record_questions >= 2, "asked again each time");
    assert!(
        grading.reads.iter().all(|taken| !taken),
        "an answer is used only once its result is in the log: {:?}",
        grading.reads
    );
}

/// A grading that reads one private node's record at each grading, takes no answer as a record, and holds the segment.
struct NeverTakes;

impl Grading for NeverTakes {
    fn records_wanted(&mut self, _: &ToGrade<'_>) -> Vec<RecordWanted> {
        vec![RecordWanted {
            node: "ledger-in".into(),
            provider: "reserve-bank-co".into(),
            about: vec!["tx-about".into()],
        }]
    }

    fn record_read(
        &mut self,
        _: &Id,
        _: &RecordWanted,
        _: Option<(&Statement<Operation>, &[u8])>,
        _: &rutent_contracts::router_api::Timestamp,
    ) -> bool {
        false
    }

    fn grade(&mut self, _: &ToGrade<'_>) -> Graded {
        Graded::Waits(Short::Unreadable)
    }
}

/// Over how many gradings, `step` seconds apart, a read that is never taken is put.
fn questions_over(gradings: usize, step: u64) -> usize {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.step_between_runs = step;
    run_over_each_with(
        &mut modules,
        (0..gradings).map(|_| admitting()).collect(),
        &mut NeverTakes,
        &mut Permitting(0),
    );
    modules.record_questions
}

/// A read whose answer Core didn't take is asked again on the retry cadence, not at every grading: a segment graded ten
/// times within the hour puts it once, and one graded ten times an hour apart puts it ten times (`REQ-ORD-41`, `NFR-5`,
/// `T-020-67`).
// verifies: REQ-ORD-41, NFR-5
#[test]
fn a_read_not_taken_is_asked_again_on_the_retry_cadence_and_not_at_every_grading() {
    assert_eq!(questions_over(10, 0), 1, "within the hour: asked once");
    assert_eq!(questions_over(10, 60), 1, "ten minutes on: still once");
    assert_eq!(questions_over(10, 3600), 10, "an hour apart: each time");
}

/// A read whose answer Core never takes is asked no more than the cap, however long the segment waits (`REQ-ORD-41`,
/// `NFR-5`, `T-020-67`).
// verifies: REQ-ORD-41, NFR-5
#[test]
fn a_read_not_taken_is_asked_no_more_than_the_cap_however_long_the_segment_waits() {
    let cap = rutent_core_orch::segments::MAX_RECORD_TRIES as usize;
    assert_eq!(questions_over(cap + 10, 3600), cap);
}

/// How many withdrawals the log records as done: a result that counted.
fn done_results(log: &KeptLog) -> usize {
    log.0
        .iter()
        .filter(|entry| {
            matches!(entry, Entry::Verified(v)
                if matches!(v.what, What::Result { .. }) && v.outcome == rutent_contracts::core_internal::Outcome::Done {})
        })
        .count()
}

/// A segment begun before a cutover resolves the same whether its answer lands before or after the date, and one begun
/// at or after it takes no statement under the old version (`REQ-PRT-2`, `REQ-PRT-4`, `T-020-54`): the withdrawal begins
/// at 1 794 200 000 under 3.0.0 in force until 100 seconds later, and its answer lands at the platform's hand-back, the
/// clock then where the case says. The result judge reads the version recorded when the segment began.
// verifies: REQ-PRT-2, REQ-PRT-4
#[test]
fn result_of_a_segment_begun_before_a_cutover_counts_whenever_it_lands() {
    let results = |cutover: u64, lands: u64| {
        let mut modules = fake();
        modules.settles_the_withdrawal = true;
        modules.answers_under = Some("3.0.0".into());
        modules.answers_at = Some(lands);
        let mut catalogue = admitting();
        catalogue.set_cutover("3.0.0", &Instant(cutover).rfc3339().unwrap());
        let (_, log) = run_over(&mut modules, catalogue);
        done_results(&log)
    };
    // Begun at 1 794 200 000, the date at 1 794 200 100: the answer lands before it, at it and long after.
    for lands in [1_794_200_050, 1_794_200_100, 1_794_209_999] {
        assert!(results(1_794_200_100, lands) > 0, "landing at {lands}");
    }
    // The date was already past when the segment began: the old version's answer counts for nothing, wherever it lands.
    for lands in [1_794_200_000, 1_794_209_999] {
        assert_eq!(results(1_794_199_000, lands), 0, "landing at {lands}");
    }
}

/// A later answer to a segment whose outcome is unknown is taken by the version the segment began under, not by the
/// cutovers as they stand when it lands (`REQ-PRT-2`, `T-020-54`): begun before the date, the old version's answer is
/// taken after it, and the date moved to before the segment began since changes nothing; a segment begun after the date
/// takes no old-version answer.
// verifies: REQ-PRT-2, REQ-PRT-4
#[test]
fn late_answer_of_a_segment_begun_before_a_cutover_is_taken_whatever_the_cutovers_say_since() {
    let late_for = |began_cutover: u64, now_cutover: u64, lands: u64| {
        let mut modules = fake();
        // The platform hands back no answer: the outcome of the withdrawal is not known.
        modules.unknown = true;
        let mut run_catalogue = admitting();
        run_catalogue.set_cutover("3.0.0", &Instant(began_cutover).rfc3339().unwrap());
        let mut late_catalogue = admitting();
        late_catalogue.set_cutover("3.0.0", &Instant(now_cutover).rfc3339().unwrap());
        run_then_late(
            &mut modules,
            run_catalogue,
            late_catalogue,
            |modules| {
                // The provider's own answer, under 3.0.0, to the withdrawal it was handed.
                let transaction = modules.judged[0].0.clone();
                let outcome = json!({
                    "status": "succeeded", "amount_in": "100000000", "amount_out": "99900000",
                    "fee": { "asset": "COP", "amount": "100000" },
                    "evidence": [{ "grade": 3, "reference": "reserve-bank-co:book-1", "by": "reserve-bank-co" }],
                });
                let body =
                    json!({ "kind": "withdrawal", "transaction": transaction, "outcome": outcome });
                let mut envelope = snapshot_support::envelope(
                    &snapshot_support::deployment(),
                    rutent_contracts::provider_role::RESULT_SHAPE,
                    "reserve-bank-co",
                    1_794_200_000,
                    body,
                );
                envelope["protocol_version"] = "3.0.0".into();
                snapshot_support::sign(
                    envelope,
                    &snapshot_support::statements_key("reserve-bank-co", 1),
                )
            },
            lands,
        )
    };
    // Begun at 1 794 200 000 with the date at 1 794 200 100; it lands after, and the date has since moved before the
    // beginning: taken.
    assert!(late_for(1_794_200_100, 1_794_200_100, 1_794_200_500).is_ok());
    assert!(late_for(1_794_200_100, 1_794_199_000, 1_794_200_500).is_ok());
    // Begun after the date: refused, wherever it lands and whatever the cutover says since.
    assert!(late_for(1_794_199_000, 1_794_200_100, 1_794_200_500).is_err());
    assert!(late_for(1_794_199_000, 1_794_999_999, 1_794_200_500).is_err());
}

/// The `reserve_holding` raises the log holds, by why.
fn reserve_raises(log: &KeptLog) -> Vec<rutent_contracts::core_internal::ReserveHolding> {
    log.0
        .iter()
        .filter_map(|e| match e {
            Entry::Verified(v) => match &v.what {
                What::Raise { raise } => match &raise.difference {
                    rutent_contracts::core_internal::Difference::ReserveHolding { why, .. } => {
                        Some(*why)
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The gate's wiring (rule 7, QA10): the withdrawal settles into a node a reserve owns, its evidence a statement alone,
/// so no holder is kept. The next segment, out of the node, is not handed over: the route is refused there, and the
/// operator is told once, in the log, however often the part is run again. An operator-held node, the same route over it,
/// is handed on as before (C1).
// verifies: REQ-CAT-23, REQ-ORD-33
#[test]
fn a_segment_out_of_a_reserve_owned_node_with_no_kept_holder_is_not_handed_over_and_raised_once() {
    use rutent_contracts::core_internal::ReserveHolding;
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let reserve = with_the_exchange(admitting_with_wallet_held(
        None,
        Held::Reserve { declared: true },
    ));
    let (ran, log) = run_over_each(&mut modules, vec![reserve.clone(), reserve]);
    for ran in &ran {
        let Ran::Refused { refused, .. } = ran else {
            panic!("{ran:?}");
        };
        assert_eq!(refused.reason, RouteRefusal::NoHoldingAccount(1));
    }
    assert_eq!(
        modules.judged.len(),
        1,
        "only the withdrawal was handed over"
    );
    assert_eq!(
        reserve_raises(&log),
        vec![ReserveHolding::HeldNotKept],
        "told once, however often it is run"
    );
    // The same route over an operator-held node: nothing refused, nothing raised.
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let (ran, log) = run_over(
        &mut modules,
        with_the_exchange(admitting_with_wallet_held(None, Held::Operator)),
    );
    assert!(matches!(ran, Ran::Segments(_)), "{ran:?}");
    assert!(reserve_raises(&log).is_empty());
}

/// B1 at the part's run: the value settled into a node held by the operator's wallet, and the operator then moved the
/// node into the reserve register at that address, which its owner never declares. The segment out of it is not handed
/// over, and no reserve is ever told it holds value it doesn't have.
// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn a_node_re_declared_as_a_reserves_at_an_address_it_never_declares_lets_no_segment_leave() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let before = admitting_with_wallet_held(None, Held::Operator);
    let after = with_the_exchange(admitting_with_wallet_held(
        None,
        Held::Reserve { declared: false },
    ));
    let (ran, _) = run_over_each(&mut modules, vec![before, after]);
    let Ran::Refused { refused, .. } = &ran[1] else {
        panic!("{:?}", ran[1]);
    };
    assert_eq!(refused.reason, RouteRefusal::NoHoldingAccount(1));
    assert_eq!(
        modules.judged.len(),
        1,
        "only the withdrawal was handed over"
    );
}

/// B1 end to end (the review's N2, owed to A4): the grading WRITES `held`, so the gate has a kept holder to read, unlike
/// `ProvidersWord` alone. The operator-held node `ledger-in` is re-declared as `exchange-a`'s own account at the same
/// address, which `exchange-a`'s advertisement never declares. Two histories: (a) the value settled into the node while
/// the operator held it (an operator's holder kept), the register switched, and the part run again; (b) the holder the
/// raw register entry would have been written as (the reserve) after the switch. In both the exchange's segment out of
/// the node is not handed over, the route is refused at the gate, and the operator is told once by a `kept_not_live`
/// raise citing the evidence that kept the holder.
// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn an_operator_held_node_re_declared_as_a_reserves_at_an_address_it_never_declares_lets_no_segment_leave_with_held_written()
 {
    use rutent_contracts::core_internal::ReserveHolding;
    let operator_held = |floor: bool| {
        with_the_exchange_as(
            admitting_with_wallet_held(None, Held::Operator),
            false,
            false,
            floor,
        )
    };
    let re_declared = || {
        with_the_exchange_as(
            admitting_with_wallet_held(None, Held::Public),
            false,
            true,
            true,
        )
    };
    let operator_holder = json!({ "kind": "operator", "reference": "wallet-module" });
    for (case, leg, holder, catalogues) in [
        (
            "an operator's holder kept while the operator held the node",
            1,
            operator_holder,
            vec![operator_held(false), re_declared()],
        ),
        (
            "the reserve as holder, as the raw register entry would have written it",
            0,
            reserve_holder("exchange-a", "exchange-co"),
            vec![re_declared()],
        ),
    ] {
        let mut modules = fake();
        modules.settles_the_withdrawal = true;
        let (ran, _, log) = run_over_each_probed(
            &mut modules,
            catalogues,
            &mut KeepsHolder { holder },
            &mut Permitting(0),
        );
        let Some(Ran::Refused { refused, .. }) = ran.last() else {
            panic!("{case}: {ran:?}");
        };
        assert_eq!(
            refused.reason,
            RouteRefusal::NoHoldingAccount(leg),
            "{case}"
        );
        assert_eq!(
            modules.judged.len(),
            leg,
            "{case}: nothing is handed over past the leg refused"
        );
        // A holder kept by a graded segment is raised once, citing its evidence; where the refusal is at the first leg,
        // no segment kept one and none is raised.
        let raised = reserve_raises_citing(&log);
        if leg == 0 {
            assert!(raised.is_empty(), "{case}: {raised:?}");
        } else {
            assert_eq!(
                raised,
                vec![(
                    ReserveHolding::KeptNotLive,
                    vec![receipt(evidence_index(&log, "p1-s1"))]
                )],
                "{case}: raised once, citing the evidence that kept the holder"
            );
        }
    }
}

/// A grading that settles each segment as `ProvidersWord` does, and keeps `holder` as the holder of `ledger-in` on the
/// public record it claims for it, as Core's own comparison would write it: the log then holds what a segment into a
/// held node keeps (F1).
struct KeepsHolder {
    holder: Value,
}

impl Grading for KeepsHolder {
    fn grade(&mut self, settled: &rutent_core_orch::segments::ToGrade<'_>) -> Graded {
        let Graded::Settles { cites, entries } = ProvidersWord.grade(settled) else {
            return Graded::Waits(rutent_core_orch::segments::Short::NoPublicRecord(None));
        };
        let entries = entries
            .into_iter()
            .map(|entry| {
                let mut value = serde_json::to_value(&entry).unwrap();
                value["what"]["movement"] = json!({
                    "network": "ledger-in", "id": format!("mv-{}", settled.segment.as_str()),
                    "read_by": { "reader": "sim-reader", "version": "0.1.0" },
                    "held": { "node": "ledger-in", "address": HELD_ADDRESS, "holder": self.holder },
                });
                serde_json::from_value(value).expect("an evidence entry keeping a holder")
            })
            .collect();
        Graded::Settles { cites, entries }
    }
}

fn reserve_holder(owner: &str, publisher: &str) -> Value {
    json!({ "kind": "reserve", "owner": owner, "publisher": publisher })
}

/// The receipt index of the evidence entry the log holds for `segment`.
fn evidence_index(log: &KeptLog, segment: &str) -> usize {
    log.0
        .iter()
        .position(|e| {
            matches!(e, Entry::Verified(v)
                if matches!(&v.what, What::Evidence { segment: s, .. } if s.as_str() == segment))
        })
        .expect("the segment's evidence")
}

/// The `reserve_holding` raises the log holds, with the receipts each cites.
fn reserve_raises_citing(
    log: &KeptLog,
) -> Vec<(
    rutent_contracts::core_internal::ReserveHolding,
    Vec<Receipt>,
)> {
    log.0
        .iter()
        .filter_map(|e| match e {
            Entry::Verified(v) => match &v.what {
                What::Raise { raise } => match &raise.difference {
                    rutent_contracts::core_internal::Difference::ReserveHolding { why, .. } => {
                        Some((*why, raise.cites.clone()))
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Rule 8, through `reserve_gate` on the part's run: the withdrawal settles into a node a reserve owns and keeps that
/// reserve as holder (a public record at the registered address). A segment out of the node by another provider is
/// refused, the `reserve_holding` raise is appended citing the evidence that kept the holder, and nothing is handed
/// over.
// verifies: REQ-CAT-23, REQ-ORD-33
#[test]
fn a_non_owners_segment_out_of_a_reserve_owned_node_is_refused_cites_the_kept_evidence_and_hands_nothing_over()
 {
    use rutent_contracts::core_internal::ReserveHolding;
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let catalogue = with_the_exchange(admitting_with_wallet_held(
        None,
        Held::Reserve { declared: true },
    ));
    let (ran, _, log) = run_over_each_probed(
        &mut modules,
        vec![catalogue],
        &mut KeepsHolder {
            holder: reserve_holder("reserve-bank-co", "bank-co"),
        },
        &mut Permitting(0),
    );
    let Ran::Refused { refused, .. } = &ran[0] else {
        panic!("{:?}", ran[0]);
    };
    assert_eq!(refused.reason, RouteRefusal::NoHoldingAccount(1));
    assert_eq!(
        modules.judged.len(),
        1,
        "nothing was handed over past the withdrawal"
    );
    assert_eq!(
        reserve_raises_citing(&log),
        vec![(
            ReserveHolding::OutByAnother,
            vec![receipt(evidence_index(&log, "p1-s1"))]
        )],
        "raised once, citing the evidence that kept the holder"
    );
}

/// The same node, the exchange its owner: its segment out of the node goes ahead, handed to the platform, and nothing is
/// raised.
// verifies: REQ-CAT-23, REQ-ORD-33
#[test]
fn the_owners_segment_out_of_a_reserve_owned_node_is_handed_over() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let catalogue = with_the_exchange_owning(admitting_with_wallet_held(None, Held::Public), true);
    let (ran, _, log) = run_over_each_probed(
        &mut modules,
        vec![catalogue],
        &mut KeepsHolder {
            holder: reserve_holder("exchange-a", "exchange-co"),
        },
        &mut Permitting(0),
    );
    let Ran::Segments(done) = &ran[0] else {
        panic!("{:?}", ran[0]);
    };
    assert!(
        matches!(done[1].outcome, SegmentOutcome::NotHandedOver(_)),
        "the owner's segment was tried, and the fake platform took none: {:?}",
        done[1]
    );
    assert_eq!(
        modules.judged.len(),
        2,
        "the exchange's segment was handed over"
    );
    assert!(reserve_raises(&log).is_empty());
}

/// C1: over a node the operator's wallet holds, with no holder kept by the withdrawal's evidence, the segment out is
/// handed over as it was, and nothing is raised.
// verifies: REQ-CAT-23
#[test]
fn routing_out_of_an_operator_held_node_is_unchanged_with_no_kept_holder() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let catalogue = with_the_exchange(admitting_with_wallet_held(None, Held::Operator));
    let (ran, log) = run_over(&mut modules, catalogue);
    let Ran::Segments(done) = &ran else {
        panic!("{ran:?}");
    };
    assert!(
        matches!(done[1].outcome, SegmentOutcome::NotHandedOver(_)),
        "{:?}",
        done[1]
    );
    assert_eq!(modules.judged.len(), 2);
    assert!(reserve_raises(&log).is_empty());
}

/// B1, the owner's own segment (N1): the exchange owns the account at `ledger-in`, and its withdrawal-side segment settles
/// into it keeping the exchange as holder. Then the node's register entry stays at the same address while the
/// exchange's declaration of it is gone. The exchange's own segment out, `p1-s2`, is refused and not handed over, and
/// the operator is told by a `kept_not_live` raise citing the evidence that kept the holder. The runs are one part
/// over two catalogues: the declared account with the exchange not yet given its floor (the gate passes the owner and
/// the segment waits on the floor), then the same entry with the declaration gone. The control, the declared account
/// handing the owner's segment over, is `the_owners_segment_out_of_a_reserve_owned_node_is_handed_over`. The gate runs before the catalogue's own admission, which would refuse an entry
/// not in force by itself and leave the gate's `in_force` unread: the raise is what the test holds to it.
// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn the_owners_own_segment_out_of_a_node_whose_declaration_is_gone_is_refused_and_raised() {
    use rutent_contracts::core_internal::ReserveHolding;
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let public = || admitting_with_wallet_held(None, Held::Public);
    let waiting = with_the_exchange_as(public(), true, true, false);
    let gone = with_the_exchange_as(public(), false, true, true);
    let (ran, _, log) = run_over_each_probed(
        &mut modules,
        vec![waiting, gone],
        &mut KeepsHolder {
            holder: reserve_holder("exchange-a", "exchange-co"),
        },
        &mut Permitting(0),
    );
    let Ran::Refused { refused, .. } = &ran[0] else {
        panic!("{:?}", ran[0]);
    };
    assert_eq!(
        refused.reason,
        RouteRefusal::BelowEvidenceFloor(1),
        "the owner passed the gate and waits on its floor: {refused:?}"
    );
    let Ran::Refused { refused, .. } = &ran[1] else {
        panic!("{:?}", ran[1]);
    };
    assert_eq!(refused.reason, RouteRefusal::NoHoldingAccount(1));
    assert_eq!(
        modules.judged.len(),
        1,
        "the owner's segment was not handed over while the declaration is gone"
    );
    assert_eq!(
        reserve_raises_citing(&log),
        vec![(
            ReserveHolding::KeptNotLive,
            vec![receipt(evidence_index(&log, "p1-s1"))]
        )],
        "raised once, by the gate, citing the evidence that kept the holder"
    );
}

/// QA10 at the settlement (L-a): the raise of a segment that settled into a reserve's node with no holder kept is
/// appended as it settles, before the segment's `segment_settled` input, whatever the next segment goes on to do; it
/// does not wait for one to try to leave (the gate raises the same finding then, and dedups against this one).
// verifies: REQ-CAT-23
#[test]
fn the_raise_for_a_segment_settled_into_a_reserve_node_is_made_at_its_settlement() {
    use rutent_contracts::core_internal::ReserveHolding;
    use rutent_contracts::state_machine::Observed;
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    let catalogue = with_the_exchange(admitting_with_wallet_held(
        None,
        Held::Reserve { declared: true },
    ));
    let (_, log) = run_over(&mut modules, catalogue);
    let at = |pick: &dyn Fn(&What) -> bool| {
        log.0
            .iter()
            .position(|e| matches!(e, Entry::Verified(v) if pick(&v.what)))
    };
    let raised = at(&|w| {
        matches!(w, What::Raise { raise } if matches!(
        raise.difference,
        rutent_contracts::core_internal::Difference::ReserveHolding {
            why: ReserveHolding::HeldNotKept, ..
        }))
    })
    .expect("the raise");
    let settled = at(&|w| {
        matches!(w, What::Input { input } if matches!(input.observed, Observed::SegmentSettled { .. }))
    })
    .expect("the settled input");
    assert!(
        raised < settled,
        "the raise ({raised}) comes as the segment settles, before its settled input ({settled})"
    );
    assert_eq!(reserve_raises(&log), vec![ReserveHolding::HeldNotKept]);
}

/// Policy that refuses the first moves it is asked and permits the rest, recording the segment and transaction each move
/// it was asked about names.
struct RefusesMoves {
    refuse: usize,
    permits: Permitting,
    asked: std::rc::Rc<std::cell::RefCell<Vec<(String, String)>>>,
}

impl Decisions for RefusesMoves {
    fn decide(&mut self, request: &DecisionRequest) -> Result<Decision, AppendFailure> {
        if let rutent_contracts::core_internal::Action::MoveValue {
            segment,
            transaction: Some(transaction),
            ..
        } = &request.action
        {
            self.asked
                .borrow_mut()
                .push((segment.as_str().to_owned(), transaction.as_str().to_owned()));
            if self.refuse > 0 {
                self.refuse -= 1;
                return Ok(Decision {
                    request: request.request.clone(),
                    decision: id(&format!("refused-move-{}", self.refuse)),
                    outcome: Answer::Refuse {
                        class: rutent_contracts::core_internal::RefusalClass::NotPermitted,
                    },
                    receipt: receipt(30_000 + self.refuse),
                });
            }
        }
        self.permits.decide(request)
    }
}

/// A move policy refuses is asked again on a later run, and every try names the one transaction: a segment whose move is
/// refused over and over claims one transaction, not one a try; the permitted move goes under it, and nothing is kept once
/// its effect is built; and the next segment's is another.
// verifies: INV-7, REQ-AUZ-1
#[test]
fn a_refused_move_keeps_its_transaction_for_the_next_try_and_the_next_segment_draws_its_own() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.step_between_runs = 3600;
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut policy = RefusesMoves {
        refuse: 3,
        permits: Permitting(0),
        asked: std::rc::Rc::clone(&asked),
    };
    let (_, _, kept, log) = run_series(
        &mut modules,
        (0..9)
            .map(|_| with_the_exchange(admitting_with_wallet(Some("per_order"))))
            .collect(),
        &mut ProvidersWord,
        &mut policy,
    );
    let asked = asked.borrow();
    let first: Vec<&str> = asked
        .iter()
        .filter(|(segment, _)| segment == "p1-s1")
        .map(|(_, transaction)| transaction.as_str())
        .collect();
    assert_eq!(
        first.len(),
        4,
        "three refusals, then the permit, are four asks of the first segment: {asked:?}"
    );
    assert!(
        first.iter().all(|t| t == &first[0]),
        "every try of one segment's move names one transaction: {first:?}"
    );
    // While it is refused the segment holds its transaction; once the permitted move's effect is built, nothing is kept.
    assert_eq!(&kept[..3], &[1, 1, 1], "kept across the refusals: {kept:?}");
    assert_eq!(
        kept[3], 0,
        "nothing is kept once the effect is built: {kept:?}"
    );
    // The permitted try's transaction is the one its effect carries.
    let carried: Vec<String> = log
        .0
        .iter()
        .filter_map(|e| match e {
            Entry::Verified(v) => match &v.what {
                What::Effect {
                    action:
                        rutent_contracts::core_internal::Action::MoveValue {
                            segment,
                            transaction: Some(t),
                            ..
                        },
                    ..
                } if segment.as_str() == "p1-s1" => Some(t.as_str().to_owned()),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect();
    assert_eq!(
        carried,
        [first[3]],
        "the effect carries the permitted try's transaction"
    );
    let others: Vec<&str> = asked
        .iter()
        .filter(|(segment, _)| segment != "p1-s1")
        .map(|(_, transaction)| transaction.as_str())
        .collect();
    assert!(
        !others.is_empty(),
        "a later segment's move was asked: {asked:?}"
    );
    assert!(
        others.iter().all(|t| *t != first[0]),
        "another segment's move never names it: {asked:?}"
    );
}

/// A made-up per-order key, valid until long after the withdrawal's result is made.
fn payer_key() -> Value {
    json!({ "kind": "key", "value": "made-up-per-order-key-0001", "valid_until": "2099-01-01T00:00:00Z" })
}

/// The withdrawal's result, signed by its reserve, says its outcome is unknown, waiting on the payer, and carries a payer
/// instruction: once the result counts as the reserve's own, the segments hold it for the order's caller, for the part,
/// exactly as signed (its canonical form, which the reserve's signature covers, is the one held). A result whose
/// instruction was swapped after the reserve signed it fails the signature check, so it counts for nothing and nothing
/// of it is held (provider-role 5.0.0).
// verifies: REQ-ORD-40, REQ-PRT-1
#[test]
fn a_withdrawals_signed_payer_instruction_is_held_for_the_caller_as_signed() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.withdrawal_outcome = Some(json!({ "status": "unknown" }));
    modules.payer_instruction = Some(payer_key());
    let (ran, _, _, _, mut segments) = run_series_keeping(
        &mut modules,
        vec![admitting_with_wallet(Some("per_order"))],
        &mut ProvidersWord,
        &mut Permitting(0),
    );
    let Ran::Segments(done) = &ran[0] else {
        panic!("{:?}", ran[0]);
    };
    assert!(
        matches!(done[0].outcome, SegmentOutcome::Unknown(_)),
        "{:?}",
        done[0]
    );
    let held = segments.payer_instructions(&id("ord-1"));
    assert_eq!(held.len(), 1, "{ran:?}");
    assert_eq!(held[0].0, 0, "the first part's");
    let signed = modules.handed_back.as_deref().unwrap();
    let as_signed = rutent_contracts::provider_role::canonicalize(
        rutent_contracts::provider_role::member(signed, &["statement", "payer_instruction"])
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        rutent_contracts::provider_role::to_canonical(&held[0].1).unwrap(),
        as_signed
    );
    assert!(segments.payer_instructions(&id("ord-2")).is_empty());

    let mut swapped = fake();
    swapped.settles_the_withdrawal = true;
    swapped.withdrawal_outcome = Some(json!({ "status": "unknown" }));
    swapped.payer_instruction = Some(payer_key());
    swapped.swaps_the_payer_instruction = true;
    let (ran, _, _, _, mut segments) = run_series_keeping(
        &mut swapped,
        vec![admitting_with_wallet(Some("per_order"))],
        &mut ProvidersWord,
        &mut Permitting(0),
    );
    let Ran::Segments(ran) = &ran[0] else {
        panic!("{:?}", ran[0]);
    };
    assert!(
        matches!(
            ran[0].outcome,
            SegmentOutcome::NoResult(rutent_core_orch::segments::NotCounted::Unattributable)
        ),
        "{:?}",
        ran[0]
    );
    assert!(segments.payer_instructions(&id("ord-1")).is_empty());
}

/// A withdrawal whose signed result says it ended hands the payer nothing more: one that succeeded (the payer paid) and
/// one that failed (the part is cancelled, `REQ-ORD-40`) each carry an instruction, and neither is held, nor is anything
/// left behind for the order (provider-role 5.0.0). The statement stays the reserve's evidence in the log.
// verifies: REQ-ORD-40, REQ-CPL-11
#[test]
fn a_withdrawal_that_ended_hands_the_payer_no_instruction() {
    for (outcome, ended) in [
        (None, "succeeded"),
        (
            Some(json!({
                "status": "failed",
                "evidence": [{ "grade": 3, "reference": "reserve-bank-co:book-1", "by": "reserve-bank-co" }],
            })),
            "failed",
        ),
    ] {
        let mut modules = fake();
        modules.settles_the_withdrawal = true;
        modules.withdrawal_outcome = outcome;
        modules.payer_instruction = Some(payer_key());
        let (ran, _, _, _, mut segments) = run_series_keeping(
            &mut modules,
            vec![admitting_with_wallet(Some("per_order"))],
            &mut ProvidersWord,
            &mut Permitting(0),
        );
        assert!(
            modules.handed_back.is_some(),
            "{ended}: the reserve answered"
        );
        // Settled, the part goes on to the exchange, which the catalogue doesn't list, so the guard stops it there;
        // failed, the part is cancelled.
        match ended {
            "succeeded" => assert!(matches!(ran[0], Ran::Refused { .. }), "{:?}", ran[0]),
            _ => assert!(
                matches!(&ran[0], Ran::Segments(done)
                    if matches!(done[0].outcome, SegmentOutcome::WithdrawalCancelled)),
                "{:?}",
                ran[0]
            ),
        }
        assert!(
            segments.payer_instructions(&id("ord-1")).is_empty(),
            "{ended}: no instruction is told"
        );
        assert_eq!(
            segments.held_payer_instructions(),
            0,
            "{ended}: none left behind"
        );
    }
}

/// A withdrawal's result with no payer instruction leaves the segments holding none for the order: absent means what
/// it meant before provider-role 5.0.0.
// verifies: REQ-ORD-40, REQ-PRT-2
#[test]
fn a_withdrawal_result_without_a_payer_instruction_holds_none() {
    let mut modules = fake();
    modules.settles_the_withdrawal = true;
    modules.withdrawal_outcome = Some(json!({ "status": "unknown" }));
    let (_, _, _, _, mut segments) = run_series_keeping(
        &mut modules,
        vec![admitting_with_wallet(Some("per_order"))],
        &mut ProvidersWord,
        &mut Permitting(0),
    );
    assert!(segments.payer_instructions(&id("ord-1")).is_empty());
}

/// The withdrawal's reserve's later statement about it, signed by the reserve: `outcome`, carrying `instruction` where
/// given.
fn late_withdrawal(modules: &Fake, outcome: Value, instruction: Option<Value>) -> Vec<u8> {
    late_withdrawal_made(modules, outcome, instruction, 1_794_200_000)
}

/// [`late_withdrawal`], made at `made_at`, in seconds.
fn late_withdrawal_made(
    modules: &Fake,
    outcome: Value,
    instruction: Option<Value>,
    made_at: u64,
) -> Vec<u8> {
    let transaction = modules.judged[0].0.clone();
    let mut body = json!({ "kind": "withdrawal", "transaction": transaction, "outcome": outcome });
    if let Some(instruction) = instruction {
        body["payer_instruction"] = instruction;
    }
    let envelope = snapshot_support::envelope(
        &snapshot_support::deployment(),
        rutent_contracts::provider_role::RESULT_SHAPE,
        "reserve-bank-co",
        made_at,
        body,
    );
    snapshot_support::sign(
        envelope,
        &snapshot_support::statements_key("reserve-bank-co", 1),
    )
}

/// The withdrawal's outcome is unknown, the platform handing back no answer; the reserve's later statement, signed,
/// still waiting on the payer, carries the instruction: once it counts as the reserve's word the segments hold it, as
/// signed. A later one that says the withdrawal failed retires it: nothing is held for the order after it, and the
/// statements stay the reserve's evidence (provider-role 5.0.0).
// verifies: REQ-ORD-1, REQ-ORD-40, REQ-PRT-1
#[test]
fn a_late_statement_hands_the_payer_its_instruction_and_a_final_one_retires_it() {
    let mut modules = fake();
    modules.unknown = true;
    let (judged, mut segments) = run_then_lates(
        &mut modules,
        admitting(),
        admitting(),
        vec![(
            false,
            Box::new(|m: &Fake| {
                late_withdrawal(m, json!({ "status": "unknown" }), Some(payer_key()))
            }),
        )],
        1_794_200_500,
    );
    assert!(judged[0].is_ok(), "{judged:?}");
    let held = segments.payer_instructions(&id("ord-1"));
    assert_eq!(held.len(), 1, "{judged:?}");
    assert_eq!(
        serde_json::to_value(&held[0].1).unwrap(),
        payer_key(),
        "held as signed"
    );

    let mut modules = fake();
    modules.unknown = true;
    let failed = json!({
        "status": "failed",
        "evidence": [{ "grade": 3, "reference": "reserve-bank-co:book-1", "by": "reserve-bank-co" }],
    });
    let (judged, mut segments) = run_then_lates(
        &mut modules,
        admitting(),
        admitting(),
        vec![
            (
                false,
                Box::new(|m: &Fake| {
                    late_withdrawal(m, json!({ "status": "unknown" }), Some(payer_key()))
                }),
            ),
            (
                false,
                Box::new(move |m: &Fake| late_withdrawal(m, failed, Some(payer_key()))),
            ),
        ],
        1_794_200_500,
    );
    assert!(judged.iter().all(Result::is_ok), "{judged:?}");
    assert!(segments.payer_instructions(&id("ord-1")).is_empty());
    assert_eq!(segments.held_payer_instructions(), 0);
}

/// A made-up per-order reference, `n`, for the ordering tests.
fn payer_reference(n: u32) -> Value {
    payer_reference_until(n, "2099-01-01T00:00:00Z")
}

/// [`payer_reference`], valid until `valid_until`.
fn payer_reference_until(n: u32, valid_until: &str) -> Value {
    json!({ "kind": "reference", "value": format!("made-up-reference-{n}"), "valid_until": valid_until })
}

/// One later word of the withdrawal's reserve, for [`held_after_words`]: made at `at`, in seconds; saying `outcome`;
/// carrying `instruction`, where given; handed over by the platform as a late answer where `handed`.
struct Word {
    at: u64,
    outcome: Value,
    instruction: Option<Value>,
    handed: bool,
}

/// A word still waiting on the payer, carrying `instruction`.
fn pending(at: u64, instruction: Value) -> Word {
    Word {
        at,
        outcome: json!({ "status": "unknown" }),
        instruction: Some(instruction),
        handed: false,
    }
}

/// A word saying the withdrawal ended, as `outcome` says.
fn ended(at: u64, outcome: Value) -> Word {
    Word {
        at,
        outcome,
        instruction: None,
        handed: false,
    }
}

/// The withdrawal's outcome saying it failed.
fn withdrawal_failed() -> Value {
    json!({
        "status": "failed",
        "evidence": [{ "grade": 3, "reference": "reserve-bank-co:book-1", "by": "reserve-bank-co" }],
    })
}

/// The withdrawal's outcome saying it succeeded, in the asset its route moves.
fn withdrawal_succeeded() -> Value {
    let record = record_naming_a_call();
    let asset = record.chosen().expect("chosen").parts[0].operations[0]
        .from
        .asset
        .id
        .clone();
    json!({
        "status": "succeeded", "amount_in": "100000000", "amount_out": "99900000",
        "fee": { "asset": asset, "amount": "100000" },
        "evidence": [{ "grade": 3, "reference": "reserve-bank-co:book-1", "by": "reserve-bank-co" }],
    })
}

/// The withdrawal's outcome saying it was refused for good (one refused until a known time retires it the same way).
fn withdrawal_refused() -> Value {
    json!({ "status": "refused", "refusal": { "class": "final" } })
}

/// What the segments hold for the order after the withdrawal's reserve's later `words`, in the order given, its first
/// result never handed back (outcome unknown).
fn held_after_words(
    words: Vec<Word>,
) -> Vec<(usize, rutent_contracts::provider_role::PayerInstruction)> {
    let mut modules = fake();
    modules.unknown = true;
    let lates: Vec<(bool, MakeLate<'_>)> = words
        .into_iter()
        .map(|word| {
            let handed = word.handed;
            let make: MakeLate<'_> = Box::new(move |m: &Fake| {
                late_withdrawal_made(m, word.outcome, word.instruction, word.at)
            });
            (handed, make)
        })
        .collect();
    let (judged, mut segments) =
        run_then_lates(&mut modules, admitting(), admitting(), lates, 1_794_200_500);
    assert!(judged.iter().all(Result::is_ok), "{judged:?}");
    segments.payer_instructions(&id("ord-1"))
}

/// What the segments hold for the order after the withdrawal's reserve's later statements, each still waiting on the
/// payer and carrying a reference, made at the times given, in the order given.
fn held_after(
    made: &[(u64, u32)],
) -> Vec<(usize, rutent_contracts::provider_role::PayerInstruction)> {
    held_after_words(
        made.iter()
            .map(|&(at, n)| pending(at, payer_reference(n)))
            .collect(),
    )
}

/// A held instruction is never replaced by one its reserve made earlier: the statement made later is the reserve's
/// latest word, whichever order they arrive in (provider-role 5.0.0). A newer one replaces an older one.
// verifies: REQ-ORD-40, REQ-PRT-1
#[test]
fn a_held_payer_instruction_is_never_replaced_by_an_older_one() {
    let newer_then_older = held_after(&[(1_794_200_200, 1), (1_794_200_100, 2)]);
    assert_eq!(newer_then_older.len(), 1);
    assert_eq!(
        serde_json::to_value(&newer_then_older[0].1).unwrap(),
        payer_reference(1),
        "the newer one stays"
    );
    let older_then_newer = held_after(&[(1_794_200_100, 1), (1_794_200_200, 2)]);
    assert_eq!(
        serde_json::to_value(&older_then_newer[0].1).unwrap(),
        payer_reference(2),
        "a newer one replaces it"
    );
}

/// Two instructions made at the same time and valid until the same time: the one held first stays, so only a statement
/// made strictly later, or at the same time and valid until later, replaces what the payer was told. Deterministic, as a
/// reopened Core reads them in the log's order too.
// verifies: REQ-ORD-40, REQ-PRT-1
#[test]
fn of_two_payer_instructions_made_at_the_same_time_the_first_held_stays() {
    let held = held_after(&[(1_794_200_100, 1), (1_794_200_100, 2)]);
    assert_eq!(held.len(), 1);
    assert_eq!(
        serde_json::to_value(&held[0].1).unwrap(),
        payer_reference(1)
    );
}

/// Once the withdrawal's own reserve says it ended (succeeded, failed, or refused, for good or until a known time), its
/// instruction is retired for good: a pending word that arrives after it, however old, never brings it back, whether a
/// later statement or a late answer the platform hands over. A success Core doesn't settle on (a later statement moves
/// nothing by itself, as one below the evidence floor doesn't) retires it all the same.
// verifies: REQ-ORD-40, REQ-ORD-1, REQ-CPL-11
#[test]
fn a_final_word_retires_the_payer_instruction_for_good() {
    for (name, outcome) in [
        ("succeeded", withdrawal_succeeded()),
        ("failed", withdrawal_failed()),
        ("refused", withdrawal_refused()),
    ] {
        for handed in [false, true] {
            let mut older = pending(1_794_200_100, payer_reference(1));
            older.handed = handed;
            let held = held_after_words(vec![ended(1_794_200_200, outcome.clone()), older]);
            assert!(
                held.is_empty(),
                "{name}, then an older pending (handed: {handed}): {held:?}"
            );
        }
    }
}

/// The same older pending bytes handed over twice, once before and once after the word that ended the withdrawal:
/// the second never brings the instruction back.
// verifies: REQ-ORD-40, REQ-ORD-1
#[test]
fn the_same_pending_bytes_again_after_the_withdrawal_ended_bring_nothing_back() {
    let held = held_after_words(vec![
        pending(1_794_200_100, payer_reference(1)),
        ended(1_794_200_200, withdrawal_failed()),
        pending(1_794_200_100, payer_reference(1)),
    ]);
    assert!(held.is_empty(), "{held:?}");
    // Guard: pending, then ended, retires it.
    let held = held_after_words(vec![
        pending(1_794_200_100, payer_reference(1)),
        ended(1_794_200_200, withdrawal_succeeded()),
    ]);
    assert!(held.is_empty(), "{held:?}");
}

/// Two instructions made at the same time: the one valid until later replaces the other, whichever arrives first; an
/// older one valid until later never does. No clock is read, so a reopened Core rules the same.
// verifies: REQ-ORD-40, REQ-PRT-1
#[test]
fn of_two_made_at_the_same_time_the_one_valid_until_later_is_held() {
    let shorter = payer_reference_until(1, "2099-01-01T00:00:00Z");
    let longer = payer_reference_until(2, "2100-01-01T00:00:00Z");
    for words in [
        vec![
            pending(1_794_200_100, shorter.clone()),
            pending(1_794_200_100, longer.clone()),
        ],
        vec![
            pending(1_794_200_100, longer.clone()),
            pending(1_794_200_100, shorter.clone()),
        ],
    ] {
        let held = held_after_words(words);
        assert_eq!(held.len(), 1);
        assert_eq!(
            serde_json::to_value(&held[0].1).unwrap(),
            longer,
            "the longer one"
        );
    }
    let held = held_after_words(vec![
        pending(1_794_200_200, shorter.clone()),
        pending(1_794_200_100, longer.clone()),
    ]);
    assert_eq!(
        serde_json::to_value(&held[0].1).unwrap(),
        shorter,
        "an older one valid until later doesn't replace it"
    );
}

/// What a later statement of the withdrawal's reserve saying `outcome` is taken to say of the move left unknown.
fn says_of_a_late(outcome: Value) -> rutent_core_orch::segments::Says {
    let mut modules = fake();
    modules.unknown = true;
    let (judged, segments) = run_then_lates(
        &mut modules,
        admitting(),
        admitting(),
        vec![(
            false,
            Box::new(move |m: &Fake| late_withdrawal(m, outcome, None)),
        )],
        1_794_200_500,
    );
    assert!(
        segments.unknown_move(&id("ord-1"), &id("p1-s1")).is_some(),
        "a late statement closes nothing"
    );
    judged[0]
        .as_ref()
        .expect("taken")
        .as_ref()
        .expect("judged as a later statement")
        .says
}

/// An answer doesn't say which run made it, and a provider may refuse only the repeat: a refusal that lifts at a known
/// time says nothing of what became of the move, so it reads as unknown, never failed.
// verifies: REQ-ORD-1, INV-4
#[test]
fn a_refusal_that_lifts_says_nothing_of_a_move_left_unknown() {
    let refused = json!({
        "status": "refused",
        "refusal": { "class": "lifts_at_known_time", "lifts_at": "2099-01-01T00:00:00Z" },
    });
    assert_eq!(
        says_of_a_late(refused),
        rutent_core_orch::segments::Says::Unknown
    );
}

/// The same of a final refusal.
// verifies: REQ-ORD-1, INV-4
#[test]
fn a_final_refusal_says_nothing_of_a_move_left_unknown() {
    assert_eq!(
        says_of_a_late(withdrawal_refused()),
        rutent_core_orch::segments::Says::Unknown
    );
}

/// A `failed` result is the provider's word on the operation, and reads as failed, as before.
// verifies: REQ-ORD-1
#[test]
fn a_failed_answer_still_reads_as_failed_for_a_move_left_unknown() {
    assert_eq!(
        says_of_a_late(withdrawal_failed()),
        rutent_core_orch::segments::Says::Failed
    );
}
