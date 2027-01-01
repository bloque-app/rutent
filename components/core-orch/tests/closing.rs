//! Evidence and closing with fakes (`T-020-09`): the grading through `CMP-EVIDENCE` over simulated public networks
//! and the private nodes' records, for the routes the simulated providers can't run on the platform: a segment inside
//! a private node, a route across two private nodes, and one movement shared among orders. `CMP-EVIDENCE` itself is
//! the real one: `grade_outcome`, `public_record_check` and `replay_route` over `SimulatedNetwork`.

mod snapshot_support;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use rutent_contracts::core_internal::calls::{AppendFailure, Delivery, GeneralEntry, Operator};
use rutent_contracts::core_internal::{
    Actor, ActorKind, Attribution, DeploymentOperator, Destination, Difference, Entry, FeeTo,
    MismatchKind, Outcome, PublicEndMismatch, PublicFigures, PublicMovement, Raise, Receipt,
    ReplayFound, Role, RouteEnd, Through, VerifiedEntry, Violation, What, admit_entry,
};
use rutent_contracts::provider_role::{
    Advertisement, Denomination, EvidenceGrade, OuterNode, RESULT_SHAPE, Statement,
};
use rutent_contracts::router_api::{Amount, FeeFormula, Id, Operation, Timestamp};
use rutent_core_orch::closing::{
    Books, Closing, Evidenced, Matching, Moved, PublicRecords, Recorded, Unadmitted, Unreadable,
    admits,
};
use rutent_core_orch::rounds::Fresh;
use rutent_core_orch::segments::{Graded, Grading, ProvidersWord, RaiseDesk, Short, ToGrade};
use rutent_core_orch::snapshot::{Clock, Reading};
use rutent_evidence::replay::RecordedSegment;
use rutent_evidence::{
    Finality, Movement, MovementId, NetworkRules, PublicNetwork, ReorgRule, SimulatedNetwork,
    Status,
};
use rutent_prov::catalogue::{
    Bond, Catalogue, Category, Grant, GrantTerms, Instant, Publisher, ReversalCapacity, tuples_of,
};
use serde_json::{Value, json};

fn id(text: &str) -> Id {
    Id::new(text).unwrap()
}

fn read(path: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts")
        .join(path);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// An actor in `role`: Core's own components act for Core's party, apart from the operator's (`T-021-06`).
fn actor(acts: &str, role: Role) -> Actor {
    Actor {
        party: id(if role == Role::Core {
            "rutent"
        } else {
            "operator"
        }),
        acts: id(acts),
        role,
        kind: ActorKind::Component,
    }
}

fn receipt(index: u64) -> Receipt {
    serde_json::from_value(json!({
        "log": "log-1",
        "index": index,
        "entry": { "algorithm": "sha-256", "value": format!("{index:064x}") },
    }))
    .unwrap()
}

/// The router-api fixture's chosen route, or `operations` where given, as the router chose it.
fn route(operations: Option<Value>) -> Vec<Operation> {
    let operations = operations.unwrap_or_else(|| {
        let envelope = read("router-api/fixtures/valid/decision-record-split-of-one-part.json");
        let record = &envelope["statement"];
        record["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["candidate_id"] == record["chosen"])
            .unwrap()["parts"][0]["operations"]
            .clone()
    });
    serde_json::from_value(operations).expect("a route")
}

fn no_fee() -> FeeFormula {
    serde_json::from_value(
        json!({ "flat": "0", "proportional": { "numerator": "0", "denominator": "1" } }),
    )
    .unwrap()
}

/// The fixture's route: a withdrawal at `reserve-bank-co` from `co-ach` into its private `ledger-in`, an exchange at
/// `exchange-a` inside it, COP to USDC, and a deposit at `reserve-wallet` out to `polygon`.
const W: (&str, &str) = ("100000000", "99900000");
const X: (&str, &str) = ("99900000", "249250500");
const D: (&str, &str) = ("249250500", "248250500");

/// Joins `provider` of `publisher` to `catalogue`, declaring evidence of `grade` and the private `nodes`.
fn join(
    catalogue: &mut Catalogue,
    n: usize,
    provider: &str,
    publisher: &str,
    grade: u8,
    nodes: &[&str],
) {
    join_declaring(catalogue, n, (provider, publisher, grade, nodes), &[]);
}

/// [`join`], the provider's reserve offer declaring each `(node, address, asset)` of `declared` as its holding accounts.
fn join_declaring(
    catalogue: &mut Catalogue,
    n: usize,
    (provider, publisher, grade, nodes): (&str, &str, u8, &[&str]),
    declared: &[(&str, &str, &str)],
) {
    let ad = snapshot_support::reserve(provider, publisher);
    let mut value = serde_json::to_value(&ad).unwrap();
    value["declarations"]["evidence"]["grade"] = grade.into();
    value["private_nodes"] = json!(nodes);
    if !declared.is_empty() {
        value["offers"]["reserve"]["declaration"]["holding_accounts"] = declared
            .iter()
            .map(|(node, address, asset)| json!({ "node": node, "address": address, "asset": asset }))
            .collect();
    }
    let ad = serde_json::from_value(value).unwrap();
    let grant = format!("g-{n}");
    catalogue
        .grant(snapshot_support::grant(&grant, &ad, 5_000_000_000))
        .unwrap();
    catalogue
        .trust_advertising_key(
            &grant,
            snapshot_support::public_key(&snapshot_support::advertising_key(provider)),
        )
        .unwrap();
    let keys =
        snapshot_support::keys_of(provider, &[&snapshot_support::statements_key(provider, 1)]);
    catalogue
        .join(
            &snapshot_support::advertisement_bytes(&ad, keys, snapshot_support::JOINED_AT),
            Instant(snapshot_support::JOINED_AT),
        )
        .unwrap();
}

/// A catalogue with `polygon` public and each `(provider, publisher, grade, private nodes)` joined.
fn catalogue(providers: &[(&str, &str, u8, &[&str])]) -> Catalogue {
    let mut catalogue = Catalogue::new();
    catalogue.set_context(
        snapshot_support::deployment(),
        rutent_contracts::provider_role::VERSION,
    );
    catalogue.add_public_node("polygon").unwrap();
    for (n, (provider, publisher, grade, nodes)) in providers.iter().enumerate() {
        join(&mut catalogue, n, provider, publisher, *grade, nodes);
    }
    catalogue
}

fn instant() -> NetworkRules {
    NetworkRules {
        finality: Finality::Instant,
        reorg: ReorgRule::Never,
    }
}

/// Simulated public networks, and each segment's movement as the network ties it to its transaction.
#[derive(Default)]
struct Networks {
    nets: BTreeMap<String, SimulatedNetwork>,
    moved: BTreeMap<(String, String), Moved>,
    /// The networks whose reader is unreadable now (`T-020-60`).
    unreadable: std::collections::BTreeSet<String>,
    /// Each `movement_of` Core asked, with its network, in the order asked (`T-031-09`).
    asked: std::cell::RefCell<Vec<(String, Matching)>>,
    /// The networks no listing in force names now (`REQ-CAT-22`): a delisted one, or one never listed.
    unlisted: std::collections::BTreeSet<String>,
    /// The networks whose reader answers every `movement_of` ambiguous, with these candidates (`T-031-09`).
    ambiguous: BTreeMap<String, rutent_contracts::reader::Ambiguous>,
    /// Each network's listing's spellings, by route asset, where a test lists them: a network with none listed here
    /// spells each asset as the route names it, as these networks record their movements.
    spellings: BTreeMap<String, BTreeMap<String, String>>,
    /// Each spelling Core looked up, by network and route asset id.
    spellings_asked: RefCell<Vec<(String, String)>>,
}

impl Networks {
    /// Records `movement` on `network`, made by the segment run under `transaction`.
    fn moved(
        &mut self,
        network: &str,
        transaction: &str,
        movement: &str,
        to: &str,
        asset: &str,
        amount: &str,
    ) {
        let net = self
            .nets
            .entry(network.to_owned())
            .or_insert_with(|| SimulatedNetwork::new(network, instant()));
        let movement_id = MovementId::new(movement).unwrap();
        let _ = net.record(
            movement_id.clone(),
            Movement {
                destination: to.into(),
                asset: asset.into(),
                amount: amount.into(),
            },
        );
        self.moved.insert(
            (network.to_owned(), transaction.to_owned()),
            Moved {
                id: movement_id,
                destination: to.into(),
                read_by: read_by(network),
            },
        );
    }

    fn served(&mut self, network: &str) {
        self.nets
            .entry(network.to_owned())
            .or_insert_with(|| SimulatedNetwork::new(network, instant()));
    }

    /// Serves `network` under `rules`.
    fn served_under(&mut self, network: &str, rules: NetworkRules) {
        self.nets
            .insert(network.to_owned(), SimulatedNetwork::new(network, rules));
    }
}

/// The reader each test network is read by, as its listing would name it.
fn read_by(network: &str) -> rutent_contracts::core_internal::MovementReader {
    rutent_contracts::core_internal::MovementReader {
        reader: id(&format!("{network}-reader")),
        version: rutent_contracts::router_api::Version::new("0.1.0").unwrap(),
    }
}

impl Networks {
    fn readable(&self, network: &str) -> Result<(), Unreadable> {
        if self.unlisted.contains(network) {
            Err(Unreadable::NotListed)
        } else if self.unreadable.contains(network) {
            Err(Unreadable::NotStarted)
        } else {
            Ok(())
        }
    }
}

impl PublicRecords for Networks {
    fn rules(&self, network: &str) -> Result<Option<NetworkRules>, Unreadable> {
        self.readable(network)?;
        Ok(self.nets.get(network).map(PublicNetwork::rules))
    }

    fn status(&self, network: &str, id: &MovementId) -> Result<Status, Unreadable> {
        self.readable(network)?;
        Ok(self
            .nets
            .get(network)
            .map_or(Status::Unknown, |net| net.status(id)))
    }

    fn movement(&self, network: &str, matching: &Matching) -> Result<Option<Moved>, Unreadable> {
        self.readable(network)?;
        self.asked
            .borrow_mut()
            .push((network.to_owned(), matching.clone()));
        if let Some(candidates) = self.ambiguous.get(network) {
            return Err(Unreadable::Ambiguous(candidates.clone()));
        }
        Ok(self
            .moved
            .get(&(network.to_owned(), matching.transaction.as_str().to_owned()))
            .cloned())
    }

    fn spelling(&self, network: &str, asset: &str) -> Result<Option<Id>, Unreadable> {
        // As the real readers: a network no listing names has no spelling either (`REQ-CAT-22`).
        self.readable(network)?;
        self.spellings_asked
            .borrow_mut()
            .push((network.to_owned(), asset.to_owned()));
        Ok(match self.spellings.get(network) {
            Some(listed) => listed.get(asset).map(|spelled| id(spelled)),
            None => Some(id(asset)),
        })
    }
}

/// Each private node's record, as its publisher kept it, by transaction.
#[derive(Default)]
struct Kept(BTreeMap<String, Vec<(String, RecordedSegment)>>);

impl Kept {
    fn record(
        &mut self,
        node: &str,
        transaction: &str,
        (asset_in, amount_in): (&str, &str),
        (asset_out, amount_out): (&str, &str),
        fee: &str,
    ) {
        self.0.entry(node.to_owned()).or_default().push((
            transaction.to_owned(),
            RecordedSegment {
                asset_in: asset_in.into(),
                amount_in: amount_in.into(),
                asset_out: asset_out.into(),
                amount_out: amount_out.into(),
                fee: fee.into(),
            },
        ));
    }
}

impl Books for Kept {
    fn recorded(&self, node: &str, transactions: &[Id]) -> Option<Recorded> {
        let kept: Vec<RecordedSegment> = self
            .0
            .get(node)?
            .iter()
            .filter(|(tx, _)| transactions.iter().any(|t| t.as_str() == tx))
            .map(|(_, s)| s.clone())
            .collect();
        (!kept.is_empty()).then_some(Recorded {
            segments: kept,
            records: Vec::new(),
        })
    }
}

/// A succeeded result of `kind` by `maker` for `transaction`, with its fee and `pieces` of evidence.
fn result(
    kind: &str,
    maker: &str,
    transaction: &str,
    (amount_in, amount_out): (&str, &str),
    fee: (&str, &str),
    pieces: Value,
) -> Vec<u8> {
    let mut outcome = json!({
        "status": "succeeded",
        "amount_in": amount_in,
        "amount_out": amount_out,
        "fee": { "asset": fee.0, "amount": fee.1 },
        "evidence": pieces,
    });
    if kind == "conversion" {
        outcome["rate"] = "2.5".into();
    }
    let body = json!({ "kind": kind, "transaction": transaction, "outcome": outcome });
    let envelope = snapshot_support::envelope(
        &snapshot_support::deployment(),
        RESULT_SHAPE,
        maker,
        2_000,
        body,
    );
    snapshot_support::sign(envelope, &snapshot_support::statements_key(maker, 1))
}

fn piece(grade: u8, reference: &str, by: &str) -> Value {
    json!({ "grade": grade, "reference": reference, "by": by })
}

fn end(network: &str, account: &str, asset: (&str, u8), delivers: &str) -> RouteEnd {
    RouteEnd {
        destination: Destination {
            reserve: id("reserve-wallet"),
            node: OuterNode {
                network: network.into(),
            },
            account: id(account),
        },
        to_asset: Denomination {
            id: asset.0.into(),
            decimals: asset.1,
        },
        delivers: Amount::new(delivers).unwrap(),
    }
}

/// The log the gradings are recorded in, as the log itself admits them: the order's plan and its moves first, then
/// each segment's result as its stated entry, and each entry a grading answers held to the real `admit_entry` over
/// what came before it, the segment's `segment_settled` after.
#[derive(Default)]
struct Log(RefCell<Vec<(Receipt, Entry)>>);

impl Log {
    fn push(&self, entry: Entry) -> Receipt {
        let mut log = self.0.borrow_mut();
        let receipt = receipt(log.len() as u64);
        log.push((receipt.clone(), entry));
        receipt
    }

    /// Admits `entry` over the history, as the log would, and appends it.
    fn admit(&self, entry: Entry) -> Result<Receipt, String> {
        let history = self.0.borrow().clone();
        let operator = DeploymentOperator {
            maker: id("operator"),
            party: id("operator"),
        };
        admit_entry(&history, &entry, Through::General, &operator).map_err(|v| v.0.to_owned())?;
        Ok(self.push(entry))
    }

    fn verified(what: Value) -> Entry {
        serde_json::from_value(json!({
            "kind": "verified",
            "who": { "party": "rutent", "acts": "rutent-core", "role": "core", "kind": "component" },
            "what": what,
            "when": { "at": "2026-11-10T09:00:00Z", "source": "core_clock" },
            "outcome": { "status": if what["call"] == "effect" { "to_take_effect" } else { "observed" } },
        }))
        .expect("a verified entry")
    }

    fn input(
        order: &str,
        part: Option<&str>,
        segment: Option<&str>,
        observed: Value,
        record: &str,
    ) -> Entry {
        let mut subject = json!({ "order": order });
        if let Some(part) = part {
            subject["part"] = part.into();
        }
        if let Some(segment) = segment {
            subject["segment"] = segment.into();
        }
        Self::verified(json!({ "call": "input", "input": {
            "record_id": record, "recorded_at": "2026-11-10T09:00:00Z",
            "time_source": "core_clock", "source": { "kind": "orchestrator", "id": "rutent-core" },
            "standing": "stated", "subject": subject, "observed": observed,
        }}))
    }

    fn stated(
        party: &str,
        maker: &str,
        role: &str,
        shape: &str,
        order: &str,
        segment: &str,
        transaction: &str,
    ) -> Entry {
        serde_json::from_value(json!({
            "kind": "stated",
            "attribution": { "signature": "verified", "who": { "party": party, "acts": maker, "role": role, "kind": "component" } },
            "what": { "statement": shape },
            "when": { "at": "2026-11-06T15:04:05Z", "source": "party_stated" },
            "received_at": "2026-11-06T15:04:06Z",
            "outcome": { "status": "stated" },
            "signed_with": { "scheme": "ed25519", "key": "PT4_QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1w" },
            "commitment": { "algorithm": "sha-256", "value": format!("{:064x}", transaction.len() * 7919 + segment.len()) },
            "about": { "order": order, "transaction": transaction, "segment": segment },
        }))
        .expect("a stated entry")
    }

    fn entries(&self) -> Vec<(Receipt, Entry)> {
        self.0.borrow().clone()
    }
}

/// One order's part, graded segment by segment as the segments would grade it, over `log`: each segment bound to its
/// provider before its result, as the segments bind it before they carry its operation out, and graded only once the
/// one before it settled, as the state machine takes them (`input-is-one-the-state-machine-takes`).
struct Part<'a> {
    order: Id,
    /// The part's id: `p1`, or `p2` for the second part of a split order.
    part: String,
    segments: Vec<Id>,
    operations: &'a [Operation],
    end: RouteEnd,
    log: &'a Log,
    /// The places bound to their provider, each once.
    bound: RefCell<BTreeSet<usize>>,
    /// The places settled.
    settled: RefCell<BTreeSet<usize>>,
    /// The party each provider's result states for, where it isn't the provider itself.
    states_for: BTreeMap<String, String>,
    /// The transactions of the reversals Core carried out for the order (`T-020-47`).
    reversals: Vec<Id>,
}

impl<'a> Part<'a> {
    /// The part, its plan and each segment's move recorded in `log` first.
    fn new(order: &str, operations: &'a [Operation], end: RouteEnd, log: &'a Log) -> Self {
        let segments: Vec<Id> = (1..=operations.len())
            .map(|n| id(&format!("p1-s{n}")))
            .collect();
        let plan: Vec<Value> = operations
            .iter()
            .zip(&segments)
            .map(|(op, segment)| {
                let op = serde_json::to_value(op).unwrap();
                json!({ "segment_id": segment, "provider": op["provider"], "kind": op["kind"], "from": op["from"], "to": op["to"] })
            })
            .collect();
        log.push(Log::input(
            order,
            None,
            None,
            json!({ "kind": "route_chosen", "decision_record": "dr-1", "parts": [{ "part_id": "p1", "segments": plan }] }),
            &format!("rec-{order}-0"),
        ));
        for (op, segment) in operations.iter().zip(&segments) {
            log.push(Log::verified(json!({
                "call": "effect",
                "action": {
                    "kind": "move_value", "order": order, "segment": segment, "provider": op.provider,
                    "origin_reserve": operations[0].provider, "authorisation": "auth-1", "route": end,
                },
                "decision": { "request": "req-1", "decision": "dec-1", "answer": "permit", "receipt": receipt(0) },
            })));
        }
        Part {
            order: id(order),
            part: "p1".to_owned(),
            segments,
            operations,
            end,
            log,
            bound: RefCell::default(),
            settled: RefCell::default(),
            states_for: BTreeMap::new(),
            reversals: Vec::new(),
        }
    }

    /// The order's id, and the part's where it isn't the first: what keeps two parts' records apart.
    fn tag(&self) -> String {
        match self.part.as_str() {
            "p1" => self.order.as_str().to_owned(),
            part => format!("{}-{part}", self.order.as_str()),
        }
    }

    /// One order split into the parts `p1` and `p2`, chosen by one decision record.
    fn split(
        order: &str,
        (first, first_end): (&'a [Operation], RouteEnd),
        (second, second_end): (&'a [Operation], RouteEnd),
        log: &'a Log,
    ) -> [Self; 2] {
        let parts = [("p1", first, first_end), ("p2", second, second_end)];
        let segments = |part: &str, operations: &[Operation]| -> Vec<Id> {
            (1..=operations.len())
                .map(|n| id(&format!("{part}-s{n}")))
                .collect()
        };
        let plans: Vec<Value> = parts
            .iter()
            .map(|(part, operations, _)| {
                let plan: Vec<Value> = operations
                    .iter()
                    .zip(segments(part, operations))
                    .map(|(op, segment)| {
                        let op = serde_json::to_value(op).unwrap();
                        json!({ "segment_id": segment, "provider": op["provider"], "kind": op["kind"], "from": op["from"], "to": op["to"] })
                    })
                    .collect();
                json!({ "part_id": part, "segments": plan })
            })
            .collect();
        log.push(Log::input(
            order,
            None,
            None,
            json!({ "kind": "route_chosen", "decision_record": "dr-1", "parts": plans }),
            &format!("rec-{order}-0"),
        ));
        parts.map(|(part, operations, end)| {
            let segments = segments(part, operations);
            for (op, segment) in operations.iter().zip(&segments) {
                log.push(Log::verified(json!({
                    "call": "effect",
                    "action": {
                        "kind": "move_value", "order": order, "segment": segment, "provider": op.provider,
                        "origin_reserve": operations[0].provider, "authorisation": "auth-1", "route": end,
                    },
                    "decision": { "request": "req-1", "decision": "dec-1", "answer": "permit", "receipt": receipt(0) },
                })));
            }
            Part {
                order: id(order),
                part: part.to_owned(),
                segments,
                operations,
                end,
                log,
                bound: RefCell::default(),
                settled: RefCell::default(),
                states_for: BTreeMap::new(),
                reversals: Vec::new(),
            }
        })
    }

    /// The part, after Core carried out the reversal under `transaction` for it.
    fn after_reversal(mut self, transaction: &str) -> Self {
        self.reversals.push(id(transaction));
        self
    }

    /// Each result stated for its provider's publisher by `catalogue`, as the segments state it: the operator's
    /// party for a module it publishes, the advertisement's publisher otherwise.
    fn stating_for_publishers(mut self, catalogue: &Catalogue) -> Self {
        for op in self.operations {
            let provider = op.provider.as_str();
            let party = match catalogue.publishers().publisher(provider) {
                Some(Publisher::Operator) => "operator".to_owned(),
                Some(Publisher::Party(publisher)) => publisher,
                None => continue,
            };
            self.states_for.insert(provider.to_owned(), party);
        }
        self
    }

    /// Settles every segment before `place` not settled yet, each on a result its provider signs for at grade 3 and
    /// moving what its operation moves, graded by `grading`: the part as the state machine would have it before the
    /// segment at `place` runs.
    fn settle_before(&self, grading: &mut dyn Grading, place: usize) {
        for before in 0..place {
            if self.settled.borrow().contains(&before) {
                continue;
            }
            let op = &self.operations[before];
            let kind = match op.kind {
                rutent_contracts::router_api::OperationKind::Withdrawal => "withdrawal",
                rutent_contracts::router_api::OperationKind::Deposit => "deposit",
                rutent_contracts::router_api::OperationKind::Route => "transfer",
                rutent_contracts::router_api::OperationKind::Exchange => "conversion",
            };
            let tx = format!("tx-{}-{before}", self.tag());
            let provider = op.provider.as_str();
            let bytes = result(
                kind,
                provider,
                &tx,
                (op.amount_in.amount().as_str(), op.amount_out.as_str()),
                (&op.from.asset.id, "0"),
                json!([piece(3, &format!("book-{before}"), provider)]),
            );
            settles(self.grade(
                grading,
                before,
                provider,
                &tx,
                &bytes,
                op.amount_out.as_str(),
            ));
        }
    }

    /// Grades the segment at `place`, its result recorded first; what it settles on is admitted and appended, and its
    /// `segment_settled` after it. Every entry the grading answers is admitted, or the test fails.
    fn grade(
        &self,
        grading: &mut dyn Grading,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amount_out: &str,
    ) -> Graded {
        self.grade_arriving(
            grading,
            place,
            provider,
            transaction,
            bytes,
            (amount_out, amount_out),
        )
    }

    /// [`Part::grade`] for a segment that gave out `amount_out` and of which `arrives` arrives, its charge within the
    /// rest (a gross tuple's).
    fn grade_arriving(
        &self,
        grading: &mut dyn Grading,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amounts: (&str, &str),
    ) -> Graded {
        let (graded, admitted) =
            self.try_grade_arriving(grading, place, provider, transaction, bytes, amounts);
        admitted.unwrap_or_else(|why| panic!("the log refuses what the grading answered: {why}"));
        graded
    }

    /// [`Part::grade`], with what the log refused, if it refused anything.
    fn try_grade(
        &self,
        grading: &mut dyn Grading,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amount_out: &str,
    ) -> (Graded, Result<(), String>) {
        self.try_grade_arriving(
            grading,
            place,
            provider,
            transaction,
            bytes,
            (amount_out, amount_out),
        )
    }

    /// [`Part::try_grade`] for a segment of which `arrives` arrives of the `amount_out` it gave out.
    fn try_grade_arriving(
        &self,
        grading: &mut dyn Grading,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amounts: (&str, &str),
    ) -> (Graded, Result<(), String>) {
        let fee = no_fee();
        assert!(
            (0..place).all(|before| self.settled.borrow().contains(&before)),
            "a segment runs once the one before it settled"
        );
        // Bound to its provider before its operation is carried out, once (`segments`: `provider_bound`).
        if self.bound.borrow_mut().insert(place) {
            self.log.push(Log::input(
                self.order.as_str(),
                Some(self.part.as_str()),
                Some(self.segments[place].as_str()),
                json!({ "kind": "provider_bound" }),
                &format!("rec-{}-bound-{place}", self.tag()),
            ));
        }
        let party = self
            .states_for
            .get(provider)
            .map_or(provider, String::as_str);
        let result = self.log.push(Log::stated(
            party,
            provider,
            "provider",
            RESULT_SHAPE,
            self.order.as_str(),
            self.segments[place].as_str(),
            transaction,
        ));
        let graded = self.with(
            place,
            provider,
            transaction,
            bytes,
            amounts,
            &fee,
            &result,
            |settled| grading.grade(settled),
        );
        let mut admitted = Ok(());
        if let Graded::Settles { cites, entries } = &graded {
            for entry in entries {
                if let Err(why) = self.log.admit(entry.clone()) {
                    admitted = Err(why);
                    break;
                }
            }
            if admitted.is_ok() {
                admitted = self
                    .log
                    .admit(Log::input(
                        self.order.as_str(),
                        Some(self.part.as_str()),
                        Some(self.segments[place].as_str()),
                        json!({ "kind": "segment_settled", "evidence": cites }),
                        &format!("rec-{}-{}", self.tag(), place + 1),
                    ))
                    .map(|_| ());
            }
            if admitted.is_ok() {
                self.settled.borrow_mut().insert(place);
            }
        }
        (graded, admitted)
    }

    /// The fee records `closing::fees` writes for the segment at `place`, under the operator's `fee`.
    #[allow(clippy::too_many_arguments)]
    fn fees(
        &self,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amount_out: &str,
        fee: &FeeFormula,
    ) -> Vec<What> {
        self.fees_arriving(
            place,
            provider,
            transaction,
            bytes,
            (amount_out, amount_out),
            fee,
        )
    }

    /// [`Part::fees`] for a segment that gave out `amount_out` and of which `arrives` arrives, its charge within the
    /// rest.
    fn fees_arriving(
        &self,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amounts: (&str, &str),
        fee: &FeeFormula,
    ) -> Vec<What> {
        let result = receipt(0);
        self.with(
            place,
            provider,
            transaction,
            bytes,
            amounts,
            fee,
            &result,
            |settled| {
                rutent_core_orch::closing::fees(settled)
                    .into_iter()
                    .map(|e| match e {
                        Entry::Verified(v) => v.what,
                        Entry::Stated(_) => panic!("a fee record is verified"),
                    })
                    .collect()
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with<R>(
        &self,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        (amount_out, arrives): (&str, &str),
        fee: &FeeFormula,
        result: &Receipt,
        then: impl FnOnce(&ToGrade<'_>) -> R,
    ) -> R {
        let (core, operator) = (
            actor("rutent-core", Role::Core),
            actor("operator", Role::Operator),
        );
        let evidence = id(&format!("ev-{}-{place}", self.tag()));
        let at = Timestamp::new("2026-11-10T09:00:00Z").unwrap();
        let (provider, transaction) = (id(provider), id(transaction));
        then(&ToGrade {
            evidence: &evidence,
            order: &self.order,
            part: &id(&self.part),
            segment: &self.segments[place],
            provider: &provider,
            transaction: &transaction,
            result,
            bytes,
            operations: self.operations,
            operator_fee: fee,
            place,
            segments: &self.segments,
            end: &self.end,
            amount_out,
            arrives,
            core: &core,
            operator: &operator,
            at: &at,
            kept: &[],
            reversals: &self.reversals,
        })
    }
}

fn settles(graded: Graded) -> (Id, Vec<What>) {
    match graded {
        Graded::Settles { cites, entries } => (
            cites,
            entries
                .into_iter()
                .map(|e| match e {
                    Entry::Verified(v) => v.what,
                    Entry::Stated(_) => panic!("grading writes verified entries"),
                })
                .collect(),
        ),
        Graded::Waits(short) => panic!("it waits: {short:?}"),
    }
}

fn replays(whats: &[What]) -> Vec<(Vec<String>, ReplayFound)> {
    whats
        .iter()
        .filter_map(|w| match w {
            What::Replay { nodes, found, .. } => Some((
                nodes.iter().map(|n| n.as_str().to_owned()).collect(),
                found.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// The fixture's route over `ledger-in`, declared private by `reserve-bank-co`'s publisher, with each segment's
/// movement and the node's record.
fn fixture_world() -> (Catalogue, Networks, Kept) {
    let catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 3, &["ledger-in"]),
        ("exchange-a", "exchange-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 1, &[]),
    ]);
    let mut nets = Networks::default();
    nets.moved("co-ach", "tx-w", "ach-77", "ledger-in-holding", "COP", W.0);
    nets.served("polygon");
    let mut books = Kept::default();
    books.record("ledger-in", "tx-w", ("COP", W.0), ("COP", W.1), "100000");
    books.record("ledger-in", "tx-x", ("COP", X.0), ("USDC", X.1), "199800");
    books.record("ledger-in", "tx-d", ("USDC", D.0), ("USDC", D.1), "1000000");
    (catalogue, nets, books)
}

/// Grades with `CMP-EVIDENCE` over `catalogue`, `nets` and `books`, Core's record across orders in `closing`.
fn grading<'a>(
    catalogue: &'a Catalogue,
    nets: &'a Networks,
    books: &'a Kept,
    closing: &'a mut Closing,
) -> Evidenced<'a> {
    Evidenced {
        catalogue,
        records: rutent_core_orch::closing::Public::stand_in(nets),
        books,
        closing,
    }
}

/// The evidence entries among `whats`, with the publisher each is labelled the word of: (id, segment, grade,
/// publisher).
fn labels(whats: &[What]) -> Vec<(String, String, EvidenceGrade, Option<String>)> {
    whats
        .iter()
        .filter_map(|w| match w {
            What::Evidence {
                evidence,
                segment,
                grade,
                publisher,
                ..
            } => Some((
                evidence.as_str().to_owned(),
                segment.as_str().to_owned(),
                *grade,
                publisher.as_ref().map(|p| p.as_str().to_owned()),
            )),
            _ => None,
        })
        .collect()
}

/// The evidence entries among `whats`, with the movement each names: (id, segment, grade, whose, movement).
fn named(
    whats: &[What],
) -> Vec<(
    String,
    String,
    EvidenceGrade,
    String,
    Option<PublicMovement>,
)> {
    whats
        .iter()
        .filter_map(|w| match w {
            What::Evidence {
                evidence,
                segment,
                grade,
                whose,
                movement,
                ..
            } => Some((
                evidence.as_str().to_owned(),
                segment.as_str().to_owned(),
                *grade,
                whose.as_str().to_owned(),
                movement.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn moved(network: &str, movement: &str, node: Option<&str>) -> Option<PublicMovement> {
    Some(PublicMovement {
        network: id(network),
        id: id(movement),
        node: node.map(id),
        read_by: read_by(network),
        held: None,
    })
}

fn withdrawal(tx: &str, pieces: Value) -> Vec<u8> {
    result(
        "withdrawal",
        "reserve-bank-co",
        tx,
        W,
        ("COP", "100000"),
        pieces,
    )
}

fn deposit(tx: &str, pieces: Value) -> Vec<u8> {
    result(
        "deposit",
        "reserve-wallet",
        tx,
        D,
        ("USDC", "1000000"),
        pieces,
    )
}

/// `polygon`'s spelling of `USDC` in its listing: the token's contract address, as an EVM reader takes it.
const USDC_ON_POLYGON: &str = "0x2791bca1f2de4661ed88a30c99a7a9449aa84174";

/// The fixture's route graded up to its deposit onto `polygon`, whose listing spells `spelled` for the route's assets
/// there: the withdrawal and the exchange settled, and the deposit's grading.
fn deposit_graded_on_a_listing(
    spelled: &[(&str, &str)],
    recorded_as: &str,
) -> (Graded, Networks, Log) {
    deposit_graded_on_a_listing_ending_in("USDC", spelled, recorded_as)
}

/// [`deposit_graded_on_a_listing`], the part's end in `end_asset`.
fn deposit_graded_on_a_listing_ending_in(
    end_asset: &str,
    spelled: &[(&str, &str)],
    recorded_as: &str,
) -> (Graded, Networks, Log) {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    nets.spellings.insert(
        "polygon".to_owned(),
        spelled
            .iter()
            .map(|(a, s)| ((*a).to_owned(), (*s).to_owned()))
            .collect(),
    );
    nets.moved("polygon", "tx-d", "poly-55", "acct-9", recorded_as, D.1);
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", (end_asset, 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let exchange = result(
        "conversion",
        "exchange-a",
        "tx-x",
        X,
        ("COP", "199800"),
        json!([piece(3, "book-x", "exchange-a")]),
    );
    let deposit = deposit(
        "tx-d",
        json!([
            piece(1, "poly-55", "polygon"),
            piece(3, "book-d", "reserve-wallet")
        ]),
    );
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    for (place, provider, tx, bytes, out) in [
        (0, "reserve-bank-co", "tx-w", &w, W.1),
        (1, "exchange-a", "tx-x", &exchange, X.1),
    ] {
        settles(part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            place,
            provider,
            tx,
            bytes,
            out,
        ));
    }
    let graded = part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        2,
        "reserve-wallet",
        "tx-d",
        &deposit,
        D.1,
    );
    drop(part);
    (graded, nets, log)
}

/// The `movement_of` questions Core put to `network`'s reader.
fn asked_of(nets: &Networks, network: &str) -> Vec<Matching> {
    nets.asked
        .borrow()
        .iter()
        .filter(|(n, _)| n == network)
        .map(|(_, m)| m.clone())
        .collect()
}

/// An EVM network's listing spells each route asset as its token's address (the engineer's ruling on the network asset
/// spelling): Core asks the network's reader about the token by that address, never the route's asset id, holds the
/// movement the reader answers to it, and the part's final deposit settles on the network's public record; the private
/// node's replay, whose records name the route's asset, finds the exit consistent.
// verifies: REQ-ORD-33, DEC-28
#[test]
fn a_listed_network_is_asked_its_spelling_of_the_asset_and_the_movement_grades() {
    let (graded, nets, _log) =
        deposit_graded_on_a_listing(&[("USDC", USDC_ON_POLYGON)], USDC_ON_POLYGON);
    let (cites, d) = settles(graded);
    assert_eq!(cites.as_str(), "ev-ord-1-2");
    assert_eq!(
        named(&d)[0],
        (
            "ev-ord-1-2".into(),
            "p1-s3".into(),
            EvidenceGrade::PublicRecord,
            "polygon".into(),
            moved("polygon", "poly-55", None)
        ),
        "the deposit on the network's public record"
    );
    let asked = asked_of(&nets, "polygon");
    assert!(!asked.is_empty(), "the reader was asked");
    assert!(
        asked.iter().all(|m| m.asset.as_str() == USDC_ON_POLYGON),
        "always by the token's address, never the route's asset id: {asked:?}"
    );
    assert_eq!(
        replays(&d),
        [(
            vec!["ledger-in".to_owned()],
            ReplayFound::ConsistentWithTheExit {}
        )],
        "the node's records, in the route's asset, against the exit of that token"
    );
}

/// A network's movement of another token than the one its listing spells for the route's asset is no movement of the
/// asset: the deposit doesn't settle on it.
// verifies: REQ-ORD-33, DEC-28
#[test]
fn a_movement_of_another_token_than_the_listed_one_settles_nothing() {
    let (graded, _, _) = deposit_graded_on_a_listing(
        &[("USDC", USDC_ON_POLYGON)],
        "0x1111111111111111111111111111111111111111",
    );
    assert!(
        matches!(graded, Graded::Waits(Short::NoPublicRecord(_))),
        "{graded:?}"
    );
}

/// A network listed without a spelling of the route's asset is asked nothing of it (the engineer's ruling): the grading
/// is refused with its reason, `NoSpelling`, naming the network and the asset, nothing is taken as the network's record
/// and nothing settles, whatever the network recorded under the route's asset id, and whatever the provider said.
// verifies: REQ-ORD-33, DEC-28
#[test]
fn a_network_listed_without_the_assets_spelling_grades_nothing_and_says_why() {
    let (graded, nets, _log) = deposit_graded_on_a_listing(&[], "USDC");
    assert_eq!(
        graded,
        Graded::Waits(Short::NoSpelling {
            network: "polygon".to_owned(),
            asset: "USDC".to_owned(),
        })
    );
    assert!(
        asked_of(&nets, "polygon").is_empty(),
        "its reader is asked nothing: no guess at the token"
    );
    // Spelled for another asset alone, the same.
    let (graded, _, _) = deposit_graded_on_a_listing(&[("COP", USDC_ON_POLYGON)], USDC_ON_POLYGON);
    assert!(
        matches!(&graded, Graded::Waits(Short::NoSpelling { asset, .. }) if asset == "USDC"),
        "{graded:?}"
    );
}

/// A route asset id that is no identifier (a space, a `=`, a line break) is unreadable before its spelling is looked up
/// (the clean review of #639, finding 2): the grading waits on `Unreadable`, Core looks up no spelling of it and asks
/// the reader nothing, so the id never reaches an operator's line.
// verifies: REQ-ORD-33, DEC-28
#[test]
fn a_route_asset_id_that_is_no_identifier_is_unreadable_before_its_spelling_is_looked_up() {
    for malformed in [
        "US DC",
        "USDC reason=settled",
        "USDC\noutcome=settled",
        "USDC\n",
    ] {
        let (graded, nets, _log) = deposit_graded_on_a_listing_ending_in(
            malformed,
            &[("USDC", USDC_ON_POLYGON), (malformed, USDC_ON_POLYGON)],
            USDC_ON_POLYGON,
        );
        assert_eq!(graded, Graded::Waits(Short::Unreadable), "{malformed:?}");
        assert!(
            !nets
                .spellings_asked
                .borrow()
                .iter()
                .any(|(_, asset)| asset == malformed),
            "{malformed:?}: never looked up"
        );
        assert!(
            asked_of(&nets, "polygon").is_empty(),
            "{malformed:?}: the reader is asked nothing"
        );
    }
}

/// A segment short of the part's final deposit, on a network listed without a spelling of its asset, waits as the final
/// deposit does (the clean review of #639, finding 6): `NoSpelling`, naming the network and the asset, which the core
/// host writes as `outcome=waits reason=no_spelling` with both filled in; its reader is asked nothing.
// verifies: REQ-ORD-33, DEC-28
#[test]
fn a_segment_before_the_final_deposit_on_a_listing_without_its_spelling_waits_and_says_why() {
    use rutent_core_orch::segments::GradingOutcome;
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    nets.spellings.insert("co-ach".to_owned(), BTreeMap::new());
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let graded = part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    );
    let short = Short::NoSpelling {
        network: "co-ach".to_owned(),
        asset: "COP".to_owned(),
    };
    assert_eq!(graded, Graded::Waits(short.clone()));
    assert!(
        asked_of(&nets, "co-ach").is_empty(),
        "its reader is asked nothing"
    );
    assert_eq!(
        GradingOutcome::of_short(&short),
        GradingOutcome {
            outcome: "waits",
            reason: "no_spelling",
            network: Some("co-ach".to_owned()),
            asset: Some("COP".to_owned()),
            why: None,
        }
    );
}

/// The exchange inside `ledger-in` settles on its provider's signed word, and once the value leaves the node on a
/// final public record, it closes on the public movements into the node (the withdrawal's, on `co-ach`) and out of it
/// (the deposit's, on `polygon`), each recorded as that network's and naming the movement and the node. The deposit
/// closes on its own public record, naming its movement, and the reserve's statement; the ledger's replay rests on the
/// deposit's result and names the movement out. Without the movement out, the deposit doesn't settle. Every entry is
/// admitted by the log. The deposit's fee records carry what the reserve stated of billing.
// verifies: REQ-ORD-33
#[test]
fn segment_within_a_private_node_closes_on_the_public_movements_in_and_out() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let exchange = result(
        "conversion",
        "exchange-a",
        "tx-x",
        X,
        ("COP", "199800"),
        json!([piece(3, "book-x", "exchange-a")]),
    );
    let pieces = json!([
        piece(1, "poly-55", "polygon"),
        piece(3, "book-d", "reserve-wallet")
    ]);
    let deposit = deposit("tx-d", pieces);
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let g = |nets: &Networks, closing: &mut Closing, place, provider, tx, bytes: &[u8], out| {
        part.grade(
            &mut grading(&catalogue, nets, &books, closing),
            place,
            provider,
            tx,
            bytes,
            out,
        )
    };
    let (_, w) = settles(g(
        &nets,
        &mut closing,
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    assert_eq!(
        named(&w),
        [(
            "ev-ord-1-0".into(),
            "p1-s1".into(),
            EvidenceGrade::SignedByProvider,
            "reserve-bank-co".into(),
            moved("co-ach", "ach-77", None)
        )],
        "the reserve's signed word, naming the movement Core checked"
    );
    let (_, x) = settles(g(
        &nets,
        &mut closing,
        1,
        "exchange-a",
        "tx-x",
        &exchange,
        X.1,
    ));
    assert_eq!(
        named(&x),
        [(
            "ev-ord-1-1".into(),
            "p1-s2".into(),
            EvidenceGrade::SignedByProvider,
            "exchange-a".into(),
            None
        )],
        "inside the node, its provider's signed word: not the node's publisher's, since `exchange-a` is another \
         publisher's provider, so unlabelled"
    );
    // No public movement out yet: the deposit's statement alone closes nothing.
    let mut waiting = grading(&catalogue, &nets, &books, &mut closing);
    assert!(matches!(
        part.grade(&mut waiting, 2, "reserve-wallet", "tx-d", &deposit, D.1),
        Graded::Waits(Short::NoPublicRecord(_))
    ));
    nets.moved("polygon", "tx-d", "poly-55", "acct-9", "USDC", D.1);
    let (cites, d) = settles(g(
        &nets,
        &mut closing,
        2,
        "reserve-wallet",
        "tx-d",
        &deposit,
        D.1,
    ));
    assert_eq!(cites.as_str(), "ev-ord-1-2");
    assert_eq!(
        named(&d),
        [
            (
                "ev-ord-1-2".into(),
                "p1-s3".into(),
                EvidenceGrade::PublicRecord,
                "polygon".into(),
                moved("polygon", "poly-55", None)
            ),
            (
                "ev-ord-1-2.reserve".into(),
                "p1-s3".into(),
                EvidenceGrade::SignedByProvider,
                "reserve-wallet".into(),
                None
            ),
            (
                "ev-ord-1-2.in.1".into(),
                "p1-s2".into(),
                EvidenceGrade::PublicRecord,
                "co-ach".into(),
                moved("co-ach", "ach-77", Some("ledger-in"))
            ),
            (
                "ev-ord-1-2.out.1".into(),
                "p1-s2".into(),
                EvidenceGrade::PublicRecord,
                "polygon".into(),
                moved("polygon", "poly-55", Some("ledger-in"))
            ),
        ],
        "the deposit on its public record and the reserve's statement; the exchange on the movements in and out"
    );
    let replay = d
        .iter()
        .find_map(|w| match w {
            What::Replay {
                nodes,
                found,
                rests_on,
                movement,
                ..
            } => Some((
                nodes.clone(),
                found.clone(),
                rests_on.clone(),
                movement.clone(),
            )),
            _ => None,
        })
        .expect("the ledger replayed");
    assert_eq!(replay.0, [id("ledger-in")]);
    assert_eq!(replay.1, ReplayFound::ConsistentWithTheExit {});
    assert_eq!(
        replay.3,
        moved("polygon", "poly-55", None),
        "the movement out it was compared with"
    );
    let deposit_result = log
        .entries()
        .into_iter()
        .rev()
        .find(|(_, e)| matches!(e, Entry::Stated(s) if s.about.as_ref().and_then(|a| a.transaction.as_ref()).is_some_and(|t| t.as_str() == "tx-d")))
        .unwrap()
        .0;
    assert_eq!(
        replay.2,
        [deposit_result],
        "resting on the deposit's result"
    );
    // Its fee records: the reserve's, as it stated billing, and the operator's, which it keeps back, by the operator's
    // formula over what arrived, attributed to the operator.
    let operators: FeeFormula = serde_json::from_value(
        json!({ "flat": "10000", "proportional": { "numerator": "0", "denominator": "1" } }),
    )
    .unwrap();
    let fees = |bytes: &[u8]| -> Vec<(FeeTo, String, String, Option<bool>)> {
        part.fees(2, "reserve-wallet", "tx-d", bytes, D.1, &operators)
            .into_iter()
            .filter_map(|w| match w {
                What::Fee {
                    to,
                    party,
                    amount,
                    billed_separately,
                    ..
                } => Some((
                    to,
                    party.as_str().to_owned(),
                    amount.as_str().to_owned(),
                    billed_separately,
                )),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        fees(&deposit),
        [
            (
                FeeTo::Provider,
                "reserve-wallet".to_owned(),
                "1000000".to_owned(),
                None
            ),
            (
                FeeTo::Operator,
                "operator".to_owned(),
                "10000".to_owned(),
                None
            ),
        ],
        "a reserve that says nothing of billing: the record says nothing either"
    );
    let mut billed: Value = serde_json::from_slice(&deposit).unwrap();
    billed["statement"]["outcome"]["fee"]["billed_separately"] = true.into();
    let billed = serde_json::to_vec(&billed).unwrap();
    assert_eq!(
        fees(&billed)[0].3,
        Some(true),
        "billed apart, as the reserve stated"
    );
    // A final deposit whose tuple reports gross gives out its charge within what it gives out, so the operator's fee is
    // figured on what arrives, as the quote figures it: a 1 000 000 give-out with 4 000 inside arrives 996 000, and a
    // fee of 1% of it is 9 960, not 10 000.
    let one_percent: FeeFormula = serde_json::from_value(
        json!({ "flat": "0", "proportional": { "numerator": "1", "denominator": "100" } }),
    )
    .unwrap();
    let operator_fee = |arrives: &str| {
        part.fees_arriving(
            2,
            "reserve-wallet",
            "tx-d",
            &deposit,
            ("1000000", arrives),
            &one_percent,
        )
        .into_iter()
        .find_map(|w| match w {
            What::Fee {
                to: FeeTo::Operator,
                amount,
                ..
            } => Some(amount.as_str().to_owned()),
            _ => None,
        })
    };
    assert_eq!(operator_fee("1000000").as_deref(), Some("10000"));
    assert_eq!(operator_fee("996000").as_deref(), Some("9960"));
}

/// Five segments: into `ledger-in`, out of it onto the public `polygon`, from there into `ledger-b`, an exchange
/// inside it, and out of it to the destination. Each node is replayed as the value leaves it, against its own public
/// movement out: two replays, one node each. A record at the second node that doesn't match its movement out is a
/// mismatch recorded against that node, the first node's replay stands, and the exchange inside the node caught
/// misreporting gets no public-record entries for the movements in and out.
// verifies: REQ-ORD-41, DEC-24
#[test]
fn route_across_two_private_nodes_replays_each_on_its_way_out() {
    let (cop, usdc) = (
        json!({ "id": "COP", "decimals": 2 }),
        json!({ "id": "USDC", "decimals": 6 }),
    );
    let at = |node: Value, asset: &Value| json!({ "node": node, "asset": asset });
    let op = |kind: &str,
              provider: &str,
              (from, a): (Value, &Value),
              (to, b): (Value, &Value),
              (amount_in, amount_out): (&str, &str)| {
        json!({
            "kind": kind, "provider": provider, "from": at(from, a), "to": at(to, b),
            "amount_in": amount_in, "fee": { "asset": a["id"], "amount": "0" }, "amount_out": amount_out,
            "figures": ["f-1"],
        })
    };
    let outer = |network: &str| json!({ "network": network });
    let route = route(Some(json!([
        op(
            "withdrawal",
            "reserve-bank-co",
            (outer("co-ach"), &cop),
            (json!("ledger-in"), &cop),
            ("100000000", "100000000")
        ),
        op(
            "route",
            "ramp-x",
            (json!("ledger-in"), &cop),
            (json!("polygon"), &cop),
            ("100000000", "100000000")
        ),
        op(
            "route",
            "ramp-x",
            (json!("polygon"), &cop),
            (json!("ledger-b"), &cop),
            ("100000000", "100000000")
        ),
        op(
            "exchange",
            "exchange-b",
            (json!("ledger-b"), &cop),
            (json!("ledger-b"), &usdc),
            ("100000000", "250000000")
        ),
        op(
            "deposit",
            "reserve-wallet",
            (json!("ledger-b"), &usdc),
            (outer("polygon"), &usdc),
            ("250000000", "250000000")
        ),
    ])));
    let catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 3, &["ledger-in"]),
        ("ramp-x", "ramp-co", 3, &[]),
        ("exchange-b", "b-co", 3, &["ledger-b"]),
        ("reserve-wallet", "wallet-co", 3, &[]),
    ]);
    let run = |deposit_out: &str, restart_after: Option<usize>| {
        let mut nets = Networks::default();
        nets.moved(
            "co-ach",
            "tx-0",
            "ach-1",
            "ledger-in-holding",
            "COP",
            "100000000",
        );
        nets.moved(
            "polygon",
            "tx-1",
            "poly-1",
            "ramp-x-polygon",
            "COP",
            "100000000",
        );
        nets.moved(
            "polygon",
            "tx-2",
            "poly-2",
            "ledger-b-holding",
            "COP",
            "100000000",
        );
        nets.moved("polygon", "tx-4", "poly-3", "acct-9", "USDC", "250000000");
        let mut books = Kept::default();
        books.record(
            "ledger-in",
            "tx-0",
            ("COP", "100000000"),
            ("COP", "100000000"),
            "0",
        );
        books.record(
            "ledger-in",
            "tx-1",
            ("COP", "100000000"),
            ("COP", "100000000"),
            "0",
        );
        books.record(
            "ledger-b",
            "tx-2",
            ("COP", "100000000"),
            ("COP", "100000000"),
            "0",
        );
        books.record(
            "ledger-b",
            "tx-3",
            ("COP", "100000000"),
            ("USDC", "250000000"),
            "0",
        );
        books.record(
            "ledger-b",
            "tx-4",
            ("USDC", "250000000"),
            ("USDC", deposit_out),
            "0",
        );
        let log = Log::default();
        let part = Part::new(
            "ord-1",
            &route,
            end("polygon", "acct-9", ("USDC", 6), "250000000"),
            &log,
        )
        .stating_for_publishers(&catalogue);
        let mut closing = Closing::new();
        let mut found = Vec::new();
        let mut inner = Vec::new();
        let ran = [
            (
                "withdrawal",
                "reserve-bank-co",
                ("100000000", "100000000"),
                "COP",
            ),
            ("transfer", "ramp-x", ("100000000", "100000000"), "COP"),
            ("transfer", "ramp-x", ("100000000", "100000000"), "COP"),
            (
                "conversion",
                "exchange-b",
                ("100000000", "250000000"),
                "COP",
            ),
            (
                "deposit",
                "reserve-wallet",
                ("250000000", "250000000"),
                "USDC",
            ),
        ];
        for (place, (kind, provider, amounts, asset)) in ran.into_iter().enumerate() {
            let tx = format!("tx-{place}");
            let bytes = result(
                kind,
                provider,
                &tx,
                amounts,
                (asset, "0"),
                json!([piece(3, &format!("book-{place}"), provider)]),
            );
            let (_, whats) = settles(part.grade(
                &mut grading(&catalogue, &nets, &books, &mut closing),
                place,
                provider,
                &tx,
                &bytes,
                amounts.1,
            ));
            found.push(replays(&whats));
            inner.extend(
                labels(&whats)
                    .into_iter()
                    .filter(|e| e.1 == "p1-s4")
                    .map(|e| (e.0, e.2, e.3)),
            );
            if restart_after == Some(place) {
                closing = Closing::recorded(&log.entries());
            }
        }
        let entries = log.entries();
        for (at, (_, entry)) in entries.iter().enumerate() {
            let Entry::Verified(v) = entry else { continue };
            let What::Evidence {
                order,
                publisher: Some(publisher),
                ..
            } = &v.what
            else {
                continue;
            };
            assert!(
                binds(
                    &entries[..at],
                    order.as_str(),
                    "ledger-b",
                    publisher.as_str()
                ),
                "a label rests on a binding of its from-node the log already holds"
            );
        }
        (found, inner)
    };
    let (matching, inner) = run("250000000", None);
    assert_eq!(
        matching[0],
        [],
        "entering the first node, nothing to replay"
    );
    assert_eq!(
        matching[1],
        [(
            vec!["ledger-in".to_owned()],
            ReplayFound::ConsistentWithTheExit {}
        )],
        "the first node, as the value leaves it onto polygon"
    );
    assert_eq!(matching[2], [], "entering the second");
    assert_eq!(matching[3], [], "inside it");
    assert_eq!(
        matching[4],
        [(
            vec!["ledger-b".to_owned()],
            ReplayFound::ConsistentWithTheExit {}
        )],
        "the second, in turn, as the value leaves it to the destination"
    );
    let closes = [
        (
            "ev-ord-1-3.in.3".to_owned(),
            EvidenceGrade::PublicRecord,
            None,
        ),
        (
            "ev-ord-1-3".to_owned(),
            EvidenceGrade::Statement,
            Some("b-co".to_owned()),
        ),
        (
            "ev-ord-1-4.out.3".to_owned(),
            EvidenceGrade::PublicRecord,
            None,
        ),
    ];
    assert_eq!(
        inner, closes,
        "the exchange closes on the movements in and out; mid-route inside `ledger-b`, its statement is the word of \
         `ledger-b`'s publisher, which the exchange is a provider of: labelled so, a statement, once the movement \
         into `ledger-b`, naming it, binds the node in the log"
    );
    let (restarted, inner) = run("250000000", Some(3));
    assert_eq!(
        restarted, matching,
        "a restart inside `ledger-b` replays alike"
    );
    assert_eq!(
        inner, closes,
        "rebuilt from the log after the exchange settles, Core records its movement into `ledger-b` once"
    );
    let (mismatching, inner) = run("249999999", None);
    assert_eq!(
        mismatching[1], matching[1],
        "the first node's replay stands"
    );
    let [(nodes, ReplayFound::Mismatch { mismatches })] = mismatching[4].as_slice() else {
        panic!("{:?}", mismatching[4]);
    };
    assert_eq!(nodes, &["ledger-b".to_owned()]);
    assert!(!mismatches.is_empty());
    assert!(mismatches.iter().all(|m| m.node.as_str() == "ledger-b"));
    assert!(
        mismatches
            .iter()
            .any(|m| m.kind == MismatchKind::PublicExit)
    );
    assert_eq!(
        inner,
        closes[..2],
        "a node caught misreporting: its exchange keeps the movement into it that bound the label, and gets no \
         public record out"
    );
}

/// Two orders' withdrawals, each its own segment, that their reserve answered with one movement on `co-ach`: the
/// first order's segment is graded on its public record, naming the movement; the second's can't be, since one
/// movement evidences one segment, so its record is the reserve's word. A deposit on a movement another order's
/// deposit closed on doesn't close. The log admits each entry.
// verifies: REQ-ORD-38
#[test]
fn shared_movement_keeps_one_segment_per_order_as_the_providers_word() {
    let route = route(None);
    let catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 1, &["ledger-in"]),
        ("exchange-a", "exchange-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 1, &[]),
    ]);
    let mut nets = Networks::default();
    for tx in ["tx-w1", "tx-w2"] {
        nets.moved("co-ach", tx, "ach-shared", "ledger-in-holding", "COP", W.0);
    }
    for tx in ["tx-d1", "tx-d2"] {
        nets.moved("polygon", tx, "poly-shared", "acct-9", "USDC", D.1);
    }
    let books = Kept::default();
    let log = Log::default();
    let mut closing = Closing::new();
    let parts: Vec<Part> = ["ord-1", "ord-2"]
        .into_iter()
        .map(|order| {
            Part::new(
                order,
                &route,
                end("polygon", "acct-9", ("USDC", 6), D.1),
                &log,
            )
        })
        .collect();
    let mut graded = Vec::new();
    for (part, tx) in parts.iter().zip(["tx-w1", "tx-w2"]) {
        let bytes = withdrawal(tx, json!([piece(1, "ach-shared", "co-ach")]));
        let mut g = grading(&catalogue, &nets, &books, &mut closing);
        graded.push(named(
            &settles(part.grade(&mut g, 0, "reserve-bank-co", tx, &bytes, W.1)).1,
        ));
    }
    assert_eq!(
        graded,
        [
            vec![(
                "ev-ord-1-0".to_owned(),
                "p1-s1".to_owned(),
                EvidenceGrade::PublicRecord,
                "co-ach".to_owned(),
                moved("co-ach", "ach-shared", None)
            )],
            vec![(
                "ev-ord-2-0".to_owned(),
                "p1-s1".to_owned(),
                EvidenceGrade::Statement,
                "reserve-bank-co".to_owned(),
                None
            )],
        ],
        "each order its own segment; the second on the reserve's word"
    );
    assert_eq!(
        closing.evidences("co-ach", "ach-shared"),
        Some(("ord-1", "p1-s1"))
    );
    let deposits: Vec<Graded> = parts
        .iter()
        .zip(["tx-d1", "tx-d2"])
        .map(|(part, tx)| {
            // Each order's exchange inside the node settles, then its deposit runs.
            part.settle_before(&mut grading(&catalogue, &nets, &books, &mut closing), 2);
            let bytes = deposit(tx, json!([piece(1, "poly-shared", "polygon")]));
            part.grade(
                &mut grading(&catalogue, &nets, &books, &mut closing),
                2,
                "reserve-wallet",
                tx,
                &bytes,
                D.1,
            )
        })
        .collect();
    assert!(matches!(deposits[0], Graded::Settles { .. }));
    assert_eq!(deposits[1], Graded::Waits(Short::MovementShared));
}

/// Two orders to the same account for the same amount; the reserve pays once, one movement on `polygon`, and answers
/// both deposits with it. Core closes the first. It restarts: rebuilt from the log, it knows the movement closed the
/// first, and the second waits. A Core that forgot it can't close the second either: the log refuses a second segment
/// relying on the movement.
// verifies: REQ-ORD-38, REQ-ORD-33
#[test]
fn one_payment_closes_one_order_across_a_restart() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    for tx in ["tx-d1", "tx-d2"] {
        nets.moved("polygon", tx, "poly-once", "acct-9", "USDC", D.1);
    }
    let log = Log::default();
    let parts: Vec<Part> = ["ord-1", "ord-2"]
        .into_iter()
        .map(|order| {
            Part::new(
                order,
                &route,
                end("polygon", "acct-9", ("USDC", 6), D.1),
                &log,
            )
        })
        .collect();
    let bytes = |tx: &str| deposit(tx, json!([piece(3, "book", "reserve-wallet")]));
    let mut before = Closing::new();
    // Each order's withdrawal and exchange settle before its deposit runs.
    for part in &parts {
        part.settle_before(&mut grading(&catalogue, &nets, &books, &mut before), 2);
    }
    let first = parts[0].grade(
        &mut grading(&catalogue, &nets, &books, &mut before),
        2,
        "reserve-wallet",
        "tx-d1",
        &bytes("tx-d1"),
        D.1,
    );
    assert!(matches!(first, Graded::Settles { .. }));
    // Core restarts, its record across orders rebuilt from the log.
    let mut rebuilt = Closing::recorded(&log.entries());
    assert_eq!(
        rebuilt.evidences("polygon", "poly-once"),
        Some(("ord-1", "p1-s3"))
    );
    let second = parts[1].grade(
        &mut grading(&catalogue, &nets, &books, &mut rebuilt),
        2,
        "reserve-wallet",
        "tx-d2",
        &bytes("tx-d2"),
        D.1,
    );
    assert_eq!(second, Graded::Waits(Short::MovementShared));
    // A Core that forgot it: the log refuses the second close.
    let mut forgot = Closing::new();
    let (graded, admitted) = parts[1].try_grade(
        &mut grading(&catalogue, &nets, &books, &mut forgot),
        2,
        "reserve-wallet",
        "tx-d2",
        &bytes("tx-d2"),
        D.1,
    );
    assert!(matches!(graded, Graded::Settles { .. }));
    assert_eq!(
        admitted,
        Err(
            "one public movement evidences one segment of one order: another relied on it already"
                .to_owned()
        )
    );
}

/// A deposit into a private rail from another private node: the only public movement is the customer's payment into
/// the first node, which is no movement into the rail. The part doesn't close on it, and a part ending so isn't
/// routed: nothing could close it (`REQ-ORD-33`, "a reserve that can't give them MUST NOT end a route").
// verifies: REQ-ORD-33
#[test]
fn deposit_into_a_private_rail_from_a_private_node_does_not_close() {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let route = route(Some(json!([
        { "kind": "withdrawal", "provider": "reserve-bank-co", "from": { "node": { "network": "co-ach" }, "asset": usdc },
          "to": { "node": "ledger-in", "asset": usdc }, "amount_in": "1000", "fee": { "asset": "USDC", "amount": "0" },
          "amount_out": "1000", "figures": ["f-1"] },
        { "kind": "deposit", "provider": "reserve-wallet", "from": { "node": "ledger-in", "asset": usdc },
          "to": { "node": { "network": "bank-rail" }, "asset": usdc }, "amount_in": "1000",
          "fee": { "asset": "USDC", "amount": "0" }, "amount_out": "1000", "figures": ["f-2"] },
    ])));
    let catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 3, &["ledger-in"]),
        ("reserve-wallet", "wallet-co", 3, &["bank-rail"]),
    ]);
    let mut nets = Networks::default();
    nets.moved(
        "co-ach",
        "tx-w",
        "ach-1",
        "ledger-in-holding",
        "USDC",
        "1000",
    );
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("bank-rail", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let bytes = |kind, provider, tx| {
        result(
            kind,
            provider,
            tx,
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", provider)]),
        )
    };
    settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &bytes("withdrawal", "reserve-bank-co", "tx-w"),
        "1000",
    ));
    let deposit = part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        1,
        "reserve-wallet",
        "tx-d",
        &bytes("deposit", "reserve-wallet", "tx-d"),
        "1000",
    );
    assert!(
        matches!(deposit, Graded::Waits(Short::NoPublicRecord(_))),
        "the customer's payment into the first node is no movement into the rail: {deposit:?}"
    );
    assert!(
        !grading(&catalogue, &nets, &books, &mut closing).can_close(&route[1]),
        "a part ending so isn't routed"
    );
    // From a public node, the deposit's own movement is the one into the rail: that part can close.
    let mut from_public = route[1].clone();
    from_public.from.node = rutent_contracts::provider_role::NodeRef::Inner("polygon".into());
    assert!(grading(&catalogue, &nets, &books, &mut closing).can_close(&from_public));
}

/// Every movement Core checked is taken, live and after a restart, as the log takes it: order A's withdrawal on
/// `ach-77` (its reserve's signed word, grade 3) and its deposit on `poly-55`, and its exchange inside the node on
/// both. Order B's withdrawal, tied by its reserve to `ach-77`, isn't graded on it, even claiming it as a public record,
/// and its deposit, tied to `poly-55`, waits: so the log admits everything, and nothing loops on a refusal. A Core
/// rebuilt from the log after a restart takes the same movements.
// verifies: REQ-ORD-38
#[test]
fn movements_core_checked_are_taken_live_and_after_a_restart() {
    let route = route(None);
    let (_, mut nets, books) = fixture_world();
    // The withdrawal's reserve declares public records: order B's claims one.
    let catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 1, &["ledger-in"]),
        ("exchange-a", "exchange-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 1, &[]),
    ]);
    nets.moved("polygon", "tx-d", "poly-55", "acct-9", "USDC", D.1);
    nets.moved("co-ach", "tx-wb", "ach-77", "ledger-in-holding", "COP", W.0);
    nets.moved("polygon", "tx-db", "poly-55", "acct-9", "USDC", D.1);
    let log = Log::default();
    let a = Part::new(
        "ord-a",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut live = Closing::new();
    let exchange = result(
        "conversion",
        "exchange-a",
        "tx-x",
        X,
        ("COP", "199800"),
        json!([piece(3, "book-x", "exchange-a")]),
    );
    for (place, provider, tx, bytes, out) in [
        (
            0,
            "reserve-bank-co",
            "tx-w",
            withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")])),
            W.1,
        ),
        (1, "exchange-a", "tx-x", exchange, X.1),
        (
            2,
            "reserve-wallet",
            "tx-d",
            deposit("tx-d", json!([piece(3, "book-d", "reserve-wallet")])),
            D.1,
        ),
    ] {
        settles(a.grade(
            &mut grading(&catalogue, &nets, &books, &mut live),
            place,
            provider,
            tx,
            &bytes,
            out,
        ));
    }
    let a_withdrawal = named(&settles_of(&log, "ord-a", "p1-s1"));
    assert_eq!(
        a_withdrawal[0].4,
        moved("co-ach", "ach-77", None),
        "the reserve's signed word names the movement Core checked, so the log holds it"
    );
    let b_withdrawal = withdrawal("tx-wb", json!([piece(1, "ach-77", "co-ach")]));
    let b_deposit = deposit("tx-db", json!([piece(1, "poly-55", "polygon")]));
    let after = |closing: &mut Closing, log: &Log| {
        let b = Part::new(
            "ord-b",
            &route,
            end("polygon", "acct-9", ("USDC", 6), D.1),
            log,
        );
        let (_, w) = settles(b.grade(
            &mut grading(&catalogue, &nets, &books, closing),
            0,
            "reserve-bank-co",
            "tx-wb",
            &b_withdrawal,
            W.1,
        ));
        // B's exchange inside the node, then its deposit.
        b.settle_before(&mut grading(&catalogue, &nets, &books, closing), 2);
        let d = b.grade(
            &mut grading(&catalogue, &nets, &books, closing),
            2,
            "reserve-wallet",
            "tx-db",
            &b_deposit,
            D.1,
        );
        (named(&w), d)
    };
    // Live.
    let (w, d) = after(&mut live, &log);
    assert_eq!(
        w,
        [(
            "ev-ord-b-0".into(),
            "p1-s1".into(),
            EvidenceGrade::Statement,
            "reserve-bank-co".into(),
            None
        )],
        "order A's movement backs nothing of order B's"
    );
    assert_eq!(d, Graded::Waits(Short::MovementShared));
    // After a restart, from a log that holds A's part alone.
    let restarted = Log::default();
    for entry in log
        .entries()
        .into_iter()
        .filter(|(_, e)| !about(e, "ord-b"))
    {
        restarted.push(entry.1);
    }
    let mut rebuilt = Closing::recorded(&restarted.entries());
    let (w, d) = after(&mut rebuilt, &restarted);
    assert_eq!(
        w,
        [(
            "ev-ord-b-0".into(),
            "p1-s1".into(),
            EvidenceGrade::Statement,
            "reserve-bank-co".into(),
            None
        )]
    );
    assert_eq!(d, Graded::Waits(Short::MovementShared));
    // A Core that forgot A's part entirely: B's withdrawal would claim `ach-77`, and the log refuses it, since A's
    // signed word, grade 3, named it already (the exchange's records of the node's movements left out, so it is the
    // signed word alone that the log holds to it).
    let forgot_log = Log::default();
    for entry in log.entries().into_iter().filter(|(_, e)| {
        !about(e, "ord-b") && !about(e, "ev-ord-a-2.in.1") && !about(e, "ev-ord-a-2.out.1")
    }) {
        forgot_log.push(entry.1);
    }
    let b = Part::new(
        "ord-b",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &forgot_log,
    );
    let mut forgot = Closing::new();
    let (graded, admitted) = b.try_grade(
        &mut grading(&catalogue, &nets, &books, &mut forgot),
        0,
        "reserve-bank-co",
        "tx-wb",
        &b_withdrawal,
        W.1,
    );
    assert!(matches!(graded, Graded::Settles { .. }));
    assert_eq!(
        admitted,
        Err(
            "one public movement evidences one segment of one order: another relied on it already"
                .to_owned()
        )
    );
}

/// Core restarts between a grade-3 withdrawal into `ledger-in` and the deposit out of it: rebuilt from the log, it
/// knows the withdrawal's movement into the node from the evidence that names it, and the exchange inside the node
/// still closes on the movements in and out when the deposit leaves on its public record.
// verifies: REQ-ORD-33, REQ-ORD-41
#[test]
fn restart_between_a_withdrawal_and_its_deposit_keeps_the_movement_into_the_node() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    nets.moved("polygon", "tx-d", "poly-55", "acct-9", "USDC", D.1);
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut before = Closing::new();
    let exchange = result(
        "conversion",
        "exchange-a",
        "tx-x",
        X,
        ("COP", "199800"),
        json!([piece(3, "book-x", "exchange-a")]),
    );
    for (place, provider, tx, bytes, out) in [
        (
            0,
            "reserve-bank-co",
            "tx-w",
            withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")])),
            W.1,
        ),
        (1, "exchange-a", "tx-x", exchange, X.1),
    ] {
        settles(part.grade(
            &mut grading(&catalogue, &nets, &books, &mut before),
            place,
            provider,
            tx,
            &bytes,
            out,
        ));
    }
    // Core restarts.
    let mut rebuilt = Closing::recorded(&log.entries());
    let (_, d) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut rebuilt),
        2,
        "reserve-wallet",
        "tx-d",
        &deposit("tx-d", json!([piece(1, "poly-55", "polygon")])),
        D.1,
    ));
    let inner: Vec<_> = named(&d).into_iter().filter(|e| e.1 == "p1-s2").collect();
    assert_eq!(
        inner,
        [
            (
                "ev-ord-1-2.in.1".into(),
                "p1-s2".into(),
                EvidenceGrade::PublicRecord,
                "co-ach".into(),
                moved("co-ach", "ach-77", Some("ledger-in"))
            ),
            (
                "ev-ord-1-2.out.1".into(),
                "p1-s2".into(),
                EvidenceGrade::PublicRecord,
                "polygon".into(),
                moved("polygon", "poly-55", Some("ledger-in"))
            ),
        ],
        "the movement into the node, rebuilt from the withdrawal's signed word naming it"
    );
    assert_eq!(
        replays(&d),
        [(
            vec!["ledger-in".to_owned()],
            ReplayFound::ConsistentWithTheExit {}
        )]
    );
}

/// The entries settling `segment` of `order`: its evidence and what came with it.
fn settles_of(log: &Log, order: &str, segment: &str) -> Vec<What> {
    log.entries()
        .into_iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(v) => match &v.what {
                What::Evidence {
                    order: o,
                    segment: s,
                    ..
                } if o.as_str() == order && s.as_str() == segment => Some(v.what.clone()),
                _ => None,
            },
            Entry::Stated(_) => None,
        })
        .collect()
}

/// Whether `history` binds `node` as a private node of `order` published by `publisher`, as the contract reads it:
/// evidence of the order whose public movement names the node, resting on a verified statement by the publisher
/// about the order.
fn binds(history: &[(Receipt, Entry)], order: &str, node: &str, publisher: &str) -> bool {
    let for_publisher = |r: &Receipt| {
        history.iter().any(|(receipt, e)| match e {
            Entry::Stated(s) if receipt == r => {
                matches!(s.attribution, Attribution::Verified { .. })
                    && s.attribution.maker().party.as_str() == publisher
                    && s.about
                        .as_ref()
                        .and_then(|a| a.order.as_ref())
                        .is_some_and(|o| o.as_str() == order)
            }
            _ => false,
        })
    };
    history.iter().any(|(_, e)| match e {
        Entry::Verified(v) => match &v.what {
            What::Evidence {
                order: o,
                movement: Some(movement),
                rests_on,
                ..
            } => {
                o.as_str() == order
                    && movement.node.as_ref().is_some_and(|n| n.as_str() == node)
                    && rests_on.iter().any(for_publisher)
            }
            _ => false,
        },
        Entry::Stated(_) => false,
    })
}

/// Whether `entry` is about `order`.
fn about(entry: &Entry, order: &str) -> bool {
    serde_json::to_string(entry)
        .unwrap()
        .contains(&format!("\"{order}\""))
}

/// A route to a rail declared private, from a public node: the deposit's movement on `polygon` is the movement into
/// the private rail, and the part closes on it and the reserve's statement, the record naming the rail it went
/// into. A route ending inside the node has no replay. The deposit starts at a public node, which the log never binds
/// as the publisher's private node: the reserve's statement names no publisher, graded as its own pieces earn
/// (`AC-35`, `REQ-ORD-41`).
// verifies: REQ-ORD-33, REQ-ORD-41
#[test]
fn final_deposit_into_a_private_rail_closes_on_the_public_movement_into_it() {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let route = route(Some(json!([
        { "kind": "withdrawal", "provider": "reserve-x", "from": { "node": { "network": "co-ach" }, "asset": usdc },
          "to": { "node": "polygon", "asset": usdc }, "amount_in": "1000", "fee": { "asset": "USDC", "amount": "0" },
          "amount_out": "1000", "figures": ["f-1"] },
        { "kind": "deposit", "provider": "reserve-wallet", "from": { "node": "polygon", "asset": usdc },
          "to": { "node": { "network": "bank-rail" }, "asset": usdc }, "amount_in": "1000",
          "fee": { "asset": "USDC", "amount": "0" }, "amount_out": "1000", "figures": ["f-2"] },
    ])));
    let mut catalogue = catalogue(&[
        ("reserve-x", "x-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 3, &["bank-rail"]),
    ]);
    catalogue.publish_operator_module("wallet-module").unwrap();
    catalogue
        .register_public_holding("polygon", "wallet-module", HOLDING)
        .unwrap();
    let mut nets = Networks::default();
    nets.moved("co-ach", "tx-w", "ach-9", "polygon-holding", "USDC", "1000");
    nets.moved("polygon", "tx-d", "poly-9", "bank-rail-in", "USDC", "1000");
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("bank-rail", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let bytes = |kind, provider, tx| {
        result(
            kind,
            provider,
            tx,
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", provider)]),
        )
    };
    settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-x",
        "tx-w",
        &bytes("withdrawal", "reserve-x", "tx-w"),
        "1000",
    ));
    let (_, d) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        1,
        "reserve-wallet",
        "tx-d",
        &bytes("deposit", "reserve-wallet", "tx-d"),
        "1000",
    ));
    assert_eq!(
        named(&d),
        [
            (
                "ev-ord-1-1".into(),
                "p1-s2".into(),
                EvidenceGrade::PublicRecord,
                "polygon".into(),
                moved("polygon", "poly-9", Some("bank-rail"))
            ),
            (
                "ev-ord-1-1.reserve".into(),
                "p1-s2".into(),
                EvidenceGrade::SignedByProvider,
                "reserve-wallet".into(),
                None
            ),
        ]
    );
    // The deposit runs from `polygon`, a public node no binding makes `wallet-co`'s: nothing is labelled.
    let publishers: Vec<Option<String>> = d
        .iter()
        .filter_map(|w| match w {
            What::Evidence { publisher, .. } => {
                Some(publisher.as_ref().map(|p| p.as_str().to_owned()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(publishers, [None, None]);
    assert_eq!(replays(&d), [], "ending inside the node: no replay");
}

/// A movement that isn't the deposit's to its destination doesn't close the order: to another account, of another
/// asset, or not yet final on its network. Each waits, saying why.
// verifies: REQ-ORD-33
#[test]
fn evidence_for_another_segment_does_not_close_an_order() {
    use rutent_evidence::Unmatched;
    let route = route(None);
    let (catalogue, _, books) = fixture_world();
    let cases: [(&str, &str, &str, Option<NetworkRules>, Unmatched); 3] = [
        ("acct-other", "USDC", D.1, None, Unmatched::WrongDestination),
        ("acct-9", "USDT", D.1, None, Unmatched::WrongAsset),
        (
            "acct-9",
            "USDC",
            D.1,
            Some(NetworkRules {
                finality: Finality::Confirmations(2),
                reorg: ReorgRule::DepthBound(2),
            }),
            Unmatched::NotFinal,
        ),
    ];
    for (to, asset, amount, rules, why) in cases {
        let mut nets = Networks::default();
        if let Some(rules) = rules {
            nets.served_under("polygon", rules);
        }
        nets.moved("polygon", "tx-d", "poly-1", to, asset, amount);
        let log = Log::default();
        let part = Part::new(
            "ord-1",
            &route,
            end("polygon", "acct-9", ("USDC", 6), D.1),
            &log,
        );
        let mut closing = Closing::new();
        part.settle_before(&mut grading(&catalogue, &nets, &books, &mut closing), 2);
        let graded = part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            2,
            "reserve-wallet",
            "tx-d",
            &deposit("tx-d", json!([piece(1, "poly-1", "polygon")])),
            D.1,
        );
        assert_eq!(
            graded,
            Graded::Waits(Short::NoPublicRecord(Some(why))),
            "{to} {asset}"
        );
    }
}

/// A public record a provider's piece names, however it names who gave it, is the network's that Core checked: the
/// withdrawal's piece says an auditor of the reserve's choosing gave it, and the record says `co-ach`.
// verifies: REQ-ORD-39
#[test]
fn public_record_is_the_networks_whatever_the_piece_names() {
    let route = route(None);
    let catalogue = catalogue(&[("reserve-bank-co", "bank-co", 1, &["ledger-in"])]);
    let (_, nets, books) = fixture_world();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let (_, w) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &withdrawal("tx-w", json!([piece(1, "ach-77", "auditor-x")])),
        W.1,
    ));
    assert_eq!(
        named(&w),
        [(
            "ev-ord-1-0".into(),
            "p1-s1".into(),
            EvidenceGrade::PublicRecord,
            "co-ach".into(),
            moved("co-ach", "ach-77", None)
        )]
    );
}

/// A network whose reader is unreadable settles nothing and grades nothing down (`T-020-60`, ADR-0007 as amended): the
/// withdrawal whose public record is the network's waits, unreadable, with no `evidence` entry, where its provider's own
/// pieces would have settled it as the provider's word had Core read no record of the network at all; and a part can't
/// end in a final deposit to that network. Read again, the same segment settles on the public record.
// verifies: REQ-ORD-39, INV-3, REQ-ORD-33
#[test]
fn unreadable_network_waits_settles_nothing_and_closes_no_part() {
    let route = route(None);
    let catalogue = catalogue(&[("reserve-bank-co", "bank-co", 1, &["ledger-in"])]);
    let (_, mut nets, books) = fixture_world();
    nets.unreadable.insert("co-ach".to_owned());
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let w = withdrawal("tx-w", json!([piece(1, "ach-77", "reserve-bank-co")]));
    let mut closing = Closing::new();
    assert_eq!(
        part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            0,
            "reserve-bank-co",
            "tx-w",
            &w,
            W.1,
        ),
        Graded::Waits(Short::ReaderUnreadable {
            network: "co-ach".to_owned(),
            why: Unreadable::NotStarted,
        })
    );
    assert!(
        closing.evidences("co-ach", "ach-77").is_none(),
        "nothing taken"
    );
    // A final deposit to an unreadable network can't close: it isn't routed to.
    nets.unreadable.insert("polygon".to_owned());
    let deposit_op = route.last().expect("a deposit").clone();
    assert!(!grading(&catalogue, &nets, &books, &mut closing).can_close(&deposit_op));
    nets.unreadable.clear();
    assert!(grading(&catalogue, &nets, &books, &mut closing).can_close(&deposit_op));
    // Read again: the withdrawal settles, on the network's public record.
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    assert_eq!(
        named(&whats)[0].2,
        EvidenceGrade::PublicRecord,
        "graded on the record once read"
    );
}

/// The stand-in grading settles a segment on its provider's word, but never a part's final deposit: a statement
/// alone closes no order. The part reaches its deposit as the state machine takes it, each segment before it settled.
// verifies: REQ-ORD-33
#[test]
fn providers_word_never_closes_a_part() {
    let route = route(None);
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    assert!(matches!(
        part.grade(&mut ProvidersWord, 0, "reserve-bank-co", "tx-w", &w, W.1),
        Graded::Settles { .. }
    ));
    // The exchange inside the node settles on its provider's word too: then the part reaches its deposit.
    part.settle_before(&mut ProvidersWord, 2);
    let d = deposit("tx-d", json!([piece(3, "book-d", "reserve-wallet")]));
    assert_eq!(
        part.grade(&mut ProvidersWord, 2, "reserve-wallet", "tx-d", &d, D.1),
        Graded::Waits(Short::NoPublicRecord(None))
    );
    // A grading that settled it on the reserve's word anyway: the log refuses the close.
    struct Word;
    impl Grading for Word {
        fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
            let mut stand_in = ProvidersWord;
            let mut middle = *settled;
            middle.place = 0;
            match stand_in.grade(&middle) {
                Graded::Settles { cites, mut entries } => {
                    if let Some(Entry::Verified(v)) = entries.first_mut()
                        && let What::Evidence { segment, .. } = &mut v.what
                    {
                        *segment = settled.segment.clone();
                    }
                    Graded::Settles { cites, entries }
                }
                waits => waits,
            }
        }
    }
    let (graded, admitted) = part.try_grade(&mut Word, 2, "reserve-wallet", "tx-d", &d, D.1);
    assert!(matches!(graded, Graded::Settles { .. }));
    assert!(
        admitted
            .as_ref()
            .is_err_and(|why| why.contains("never a statement alone")),
        "{admitted:?}"
    );
}

/// Two adjacent private nodes whose publishers recorded nothing: the replay names both.
// verifies: REQ-ORD-41
#[test]
fn every_node_that_recorded_nothing_is_named() {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let at = |node: Value| json!({ "node": node, "asset": usdc });
    let op = |kind: &str, provider: &str, from: Value, to: Value| {
        json!({ "kind": kind, "provider": provider, "from": at(from), "to": at(to), "amount_in": "1000",
                "fee": { "asset": "USDC", "amount": "0" }, "amount_out": "1000", "figures": ["f-1"] })
    };
    let route = route(Some(json!([
        op(
            "withdrawal",
            "reserve-bank-co",
            json!({ "network": "co-ach" }),
            json!("ledger-in")
        ),
        op("route", "ramp-x", json!("ledger-in"), json!("ledger-b")),
        op(
            "deposit",
            "reserve-wallet",
            json!("ledger-b"),
            json!({ "network": "polygon" })
        ),
    ])));
    let catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 3, &["ledger-in"]),
        ("ramp-x", "ramp-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 3, &["ledger-b"]),
    ]);
    let mut nets = Networks::default();
    nets.moved(
        "co-ach",
        "tx-0",
        "ach-1",
        "ledger-in-holding",
        "USDC",
        "1000",
    );
    nets.moved("polygon", "tx-2", "poly-1", "acct-9", "USDC", "1000");
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let mut last = Vec::new();
    for (place, (kind, provider)) in [
        ("withdrawal", "reserve-bank-co"),
        ("transfer", "ramp-x"),
        ("deposit", "reserve-wallet"),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = format!("tx-{place}");
        let bytes = result(
            kind,
            provider,
            &tx,
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", provider)]),
        );
        last = settles(part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            place,
            provider,
            &tx,
            &bytes,
            "1000",
        ))
        .1;
    }
    assert_eq!(
        replays(&last),
        [(
            vec!["ledger-in".to_owned(), "ledger-b".to_owned()],
            ReplayFound::NothingRecorded {
                nodes: vec![id("ledger-in"), id("ledger-b")]
            }
        )]
    );
}

/// Joins the provider-role fixture advertisement `fixture` to `catalogue`, granted for every tuple it offers in
/// `category`, with the floor `Statement` on each.
fn join_fixture(catalogue: &mut Catalogue, fixture: &str, category: Category) -> Advertisement {
    let ad: Statement<Advertisement> = serde_json::from_value(read(&format!(
        "provider-role/fixtures/valid/{fixture}.json"
    )))
    .unwrap();
    let ad = ad.statement;
    let grant = Grant::new(GrantTerms {
        id: format!("g-{}", ad.provider),
        provider: ad.provider.clone(),
        party: "Acme Payments Ltd".into(),
        granted_by: "operator-admin".into(),
        granted_at: Instant(1_000),
        expires_at: Instant(5_000_000_000),
        categories: vec![category],
        tuples: tuples_of(&ad),
        reversal_capacity: ReversalCapacity::check(
            Bond {
                asset: "USDC".into(),
                amount: 1_000,
                held_by: "escrow-co".into(),
            },
            500,
            "ops-lead",
            Instant(1_000),
        )
        .unwrap(),
    })
    .unwrap();
    let id = format!("g-{}", ad.provider);
    catalogue.grant(grant).unwrap();
    catalogue
        .trust_advertising_key(
            &id,
            snapshot_support::public_key(&snapshot_support::advertising_key(&ad.provider)),
        )
        .unwrap();
    let keys = snapshot_support::keys_of(
        &ad.provider,
        &[&snapshot_support::statements_key(&ad.provider, 1)],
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
    ad
}

/// The guard before a hand-over reads an exchange's and a ramp's tuples as the catalogue keys them: an operation at
/// each is admitted under the floor its tuple has, refused once the floor is above what its provider declares, and a
/// ramp into a private node with no holding account there is refused.
// verifies: REQ-ORD-39, INV-5
#[test]
fn exchange_and_ramp_operations_are_held_to_their_own_tuples_floors() {
    let mut catalogue = Catalogue::new();
    catalogue.set_context(
        snapshot_support::deployment(),
        rutent_contracts::provider_role::VERSION,
    );
    catalogue.add_public_node("polygon").unwrap();
    catalogue.publish_operator_module("wallet-module").unwrap();
    catalogue
        .register_public_holding("polygon", "wallet-module", "polygon-holding")
        .unwrap();
    join_fixture(
        &mut catalogue,
        "advertisement-exchange-within-one-node",
        Category::Exchange,
    );
    join_fixture(
        &mut catalogue,
        "advertisement-ramp-between-a-public-and-a-private-node",
        Category::Ramp,
    );
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let usdt = json!({ "id": "USDT", "decimals": 6 });
    let op = |kind: &str, provider: &str, from: (&str, &Value), to: (&str, &Value)| -> Operation {
        serde_json::from_value(json!({
            "kind": kind, "provider": provider,
            "from": { "node": from.0, "asset": from.1 }, "to": { "node": to.0, "asset": to.1 },
            "amount_in": "1000", "fee": { "asset": from.1["id"], "amount": "0" }, "amount_out": "1000",
            "figures": ["f-1"],
        }))
        .unwrap()
    };
    let exchange = op(
        "exchange",
        "dex-pool",
        ("polygon", &usdc),
        ("polygon", &usdt),
    );
    let ramp = op(
        "route",
        "bridge-pay",
        ("polygon", &usdc),
        ("acme-ledger", &usdc),
    );
    assert_eq!(admits(&catalogue, &exchange, false), Ok(()));
    assert_eq!(
        admits(&catalogue, &ramp, false),
        Err(Unadmitted::NoHoldingAccount),
        "no holding account at acme-ledger yet"
    );
    catalogue
        .register_private_holding("acme-ledger", "acme", "holding")
        .unwrap();
    assert_eq!(admits(&catalogue, &ramp, false), Ok(()));
    // The ramp declares grade 2: a floor of 1 on its tuple stops it, and the exchange's tuple is its own.
    let ramp_ad: Statement<Advertisement> = serde_json::from_value(read(
        "provider-role/fixtures/valid/advertisement-ramp-between-a-public-and-a-private-node.json",
    ))
    .unwrap();
    for key in tuples_of(&ramp_ad.statement) {
        catalogue.set_evidence_floor(key, EvidenceGrade::PublicRecord);
    }
    assert_eq!(
        admits(&catalogue, &ramp, false),
        Err(Unadmitted::BelowEvidenceFloor)
    );
    assert_eq!(admits(&catalogue, &exchange, false), Ok(()));
    // A provider the catalogue doesn't list is that, not one below a floor.
    let nobody = op("exchange", "nobody", ("polygon", &usdc), ("polygon", &usdt));
    assert_eq!(
        admits(&catalogue, &nobody, false),
        Err(Unadmitted::NotListed)
    );
}

/// What the network moved at each end of a gross segment, whose charge is within what it gives out (`DEC-13`): value
/// entering a reserve from a public network is what entered, charge included; value leaving onto one is what arrives,
/// the charge staying with the reserve. The withdrawal took in W.0 and its result gave out the same, W.1 of it
/// arriving: the network moved W.0 and the segment closes on it, where a record of W.1 is another amount. The deposit
/// gave out D.0 with D.1 arriving: the network moved D.1.
// verifies: REQ-ORD-33, REQ-CAT-11
#[test]
fn a_charged_gross_segment_closes_on_what_the_network_moved_at_each_end() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let pieces = json!([
        piece(1, "poly-55", "polygon"),
        piece(3, "book-d", "reserve-wallet")
    ]);
    let deposit = deposit("tx-d", pieces);
    // The network that recorded what entered, W.0, though W.1 arrives by it: it settles.
    let (_, entered) = settles(part.grade_arriving(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        (W.0, W.1),
    ));
    assert_eq!(
        named(&entered)[0].4,
        moved("co-ach", "ach-77", None),
        "the movement it names is checked against what entered: a network that recorded what arrives names none"
    );
    let exchange = result(
        "conversion",
        "exchange-a",
        "tx-x",
        X,
        ("COP", "199800"),
        json!([piece(3, "book-x", "exchange-a")]),
    );
    settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        1,
        "exchange-a",
        "tx-x",
        &exchange,
        X.1,
    ));
    // The deposit gave out D.0 and D.1 arrives by it. A network that recorded all it gave out moved another amount.
    nets.moved("polygon", "tx-d", "poly-54", "acct-9", "USDC", D.0);
    assert!(matches!(
        part.grade_arriving(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            2,
            "reserve-wallet",
            "tx-d",
            &deposit,
            (D.0, D.1),
        ),
        Graded::Waits(Short::NoPublicRecord(Some(_)))
    ));
    // The network records what arrives, D.1: it settles.
    nets.moved("polygon", "tx-d", "poly-55", "acct-9", "USDC", D.1);
    let (_, d) = settles(part.grade_arriving(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        2,
        "reserve-wallet",
        "tx-d",
        &deposit,
        (D.0, D.1),
    ));
    assert!(!d.is_empty());
}

// --- A non-final public end's mismatch, recorded and raised (`T-020-22`) ----------------------------------------------

/// The network's record of the withdrawal's movement on `co-ach`, `(destination, asset, amount)`, where the network's
/// own matching ties the movement to `ledger-in-holding`: the matching says where it was meant to go, the record what
/// it did.
fn record_of_the_withdrawal(nets: &mut Networks, record: (&str, &str, &str)) {
    nets.nets.remove("co-ach");
    nets.moved("co-ach", "tx-w", "ach-77", record.0, record.1, record.2);
    if let Some(moved) = nets
        .moved
        .get_mut(&("co-ach".to_owned(), "tx-w".to_owned()))
    {
        moved.destination = "ledger-in-holding".into();
    }
}

/// The matching record: where the matching says, the asset and the amount the withdrawal took in.
const MATCHES: (&str, &str, &str) = ("ledger-in-holding", "COP", W.0);

fn mismatches(whats: &[What]) -> Vec<&What> {
    whats
        .iter()
        .filter(|w| matches!(w, What::PublicMismatch { .. }))
        .collect()
}

/// The receipt of the result `segment` of the log's order states.
fn result_of(log: &Log, segment: &str) -> Receipt {
    log.entries()
        .into_iter()
        .find_map(|(r, e)| match e {
            Entry::Stated(s) if s.about.as_ref()?.segment.as_ref()?.as_str() == segment => Some(r),
            _ => None,
        })
        .expect("the segment's result is in the log")
}

/// The receipts of the `count` entries a grading answered, which the log took just before the segment's
/// `segment_settled`, the last entry of the log.
fn receipts_of(log: &Log, count: usize) -> Vec<Receipt> {
    let all = log.entries();
    all[all.len() - 1 - count..all.len() - 1]
        .iter()
        .map(|(r, _)| r.clone())
        .collect()
}

impl Part<'_> {
    /// Tells `grading` the receipts of the entries it answered for the segment at `place`, as the segments do.
    #[allow(clippy::too_many_arguments)]
    fn recorded(
        &self,
        grading: &mut dyn Grading,
        place: usize,
        provider: &str,
        transaction: &str,
        bytes: &[u8],
        amount_out: &str,
        receipts: &[Receipt],
    ) {
        self.with(
            place,
            provider,
            transaction,
            bytes,
            (amount_out, amount_out),
            &no_fee(),
            &receipt(0),
            |settled| grading.recorded(settled, receipts),
        );
    }
}

/// The log as orchestration's handle: each entry admitted by the real citation table; the first `down` appends the
/// log can't take now.
struct Wire<'a> {
    log: &'a Log,
    down: usize,
}

impl rutent_contracts::core_internal::calls::Log for Wire<'_> {
    fn append(&mut self, entry: &GeneralEntry) -> Result<Receipt, AppendFailure> {
        if self.down > 0 {
            self.down -= 1;
            return Err(AppendFailure::Unavailable);
        }
        self.log
            .admit(entry.entry().clone())
            .map_err(|why| AppendFailure::Refused(Violation(Box::leak(why.into_boxed_str()))))
    }
}

/// The operator's channel: what reached it, and whether it reaches.
struct Channel {
    raised: Vec<Raise>,
    reaches: bool,
}

impl Operator for Channel {
    fn raise(&mut self, raise: &Raise) -> Delivery {
        self.raised.push(raise.clone());
        if self.reaches {
            Delivery::Delivered
        } else {
            Delivery::Undelivered
        }
    }
}

struct Counter(u32);

impl Fresh for Counter {
    fn id(&mut self) -> Id {
        self.0 += 1;
        id(&format!("raise-{}", self.0))
    }
}

struct Noon;

impl Clock for Noon {
    fn now(&self) -> Reading {
        Reading {
            seconds: 1_794_000_000,
            nanos: 0,
        }
    }
}

/// What `grading` raises now, over `log`, the first `down` appends of which the log can't take.
fn raise_now(
    grading: &mut dyn Grading,
    log: &Log,
    channel: &mut Channel,
    ids: &mut Counter,
    down: usize,
) -> Result<(), AppendFailure> {
    let mut wire = Wire { log, down };
    let core = actor("rutent-core", Role::Core);
    grading.raise(RaiseDesk {
        log: &mut wire,
        clock: &Noon,
        fresh: ids,
        operator: channel,
        core: &core,
    })
}

fn raises_in(log: &Log) -> Vec<(Raise, Outcome)> {
    log.entries()
        .into_iter()
        .filter_map(|(_, e)| match e {
            Entry::Verified(VerifiedEntry {
                what: What::Raise { raise },
                outcome,
                ..
            }) => Some((raise, outcome)),
            _ => None,
        })
        .collect()
}

fn figures(destination: &str, asset: &str, amount: &str) -> PublicFigures {
    PublicFigures {
        destination: id(destination),
        asset: id(asset),
        amount: Amount::new(amount).unwrap(),
    }
}

/// The withdrawal, the first segment of the fixture's route, a non-final one at the public `co-ach`: its network's
/// record contradicts what its reserve said (the amount). The segment settles on its reserve's signed word as it would
/// had the record matched, and the contradiction is recorded: its order, segment and node, the movement, the figure
/// that differs and what each said, resting on the reserve's result. The log admits it. Nothing else is taken: no
/// movement is held as evidencing the segment.
// verifies: REQ-ORD-33, REQ-AUD-1
#[test]
fn non_final_segment_whose_public_record_contradicts_the_provider_is_recorded_as_a_mismatch_and_still_settles()
 {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, ("ledger-in-holding", "COP", "99000000"));
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (cites, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    assert_eq!(cites.as_str(), "ev-ord-1-0");
    assert_eq!(
        named(&whats),
        [(
            "ev-ord-1-0".into(),
            "p1-s1".into(),
            EvidenceGrade::SignedByProvider,
            "reserve-bank-co".into(),
            None
        )],
        "settles on the reserve's signed word, as it does when the network's record says nothing of it"
    );
    let found = mismatches(&whats);
    assert_eq!(found.len(), 1, "one mismatch: {whats:?}");
    let What::PublicMismatch {
        order,
        segment,
        node,
        movement,
        found,
        moved,
        stated,
        rests_on,
    } = found[0]
    else {
        unreachable!()
    };
    assert_eq!(order.as_str(), "ord-1");
    assert_eq!(segment.as_str(), "p1-s1");
    assert_eq!(node.network, "co-ach");
    assert_eq!(movement, &moved_of("co-ach", "ach-77"));
    assert_eq!(*found, PublicEndMismatch::WrongAmount);
    assert_eq!(moved, &figures("ledger-in-holding", "COP", "99000000"));
    assert_eq!(stated, &figures("ledger-in-holding", "COP", W.0));
    assert_eq!(rests_on, &result_of(&log, "p1-s1"));
    assert_eq!(
        closing.evidences("co-ach", "ach-77"),
        None,
        "a movement that contradicts its segment evidences nothing"
    );
}

fn moved_of(network: &str, movement: &str) -> PublicMovement {
    moved(network, movement, None).unwrap()
}

/// A wrong amount, a wrong destination and a wrong asset are each recorded, naming the figure that differs, in the
/// order the movement's check reads them: the destination, then the asset, then the amount.
// verifies: REQ-ORD-33
#[test]
fn a_wrong_amount_a_wrong_destination_and_a_wrong_asset_are_each_recorded() {
    let cases = [
        (
            ("elsewhere", "COP", W.0),
            PublicEndMismatch::WrongDestination,
        ),
        (
            ("ledger-in-holding", "USD", W.0),
            PublicEndMismatch::WrongAsset,
        ),
        (
            ("ledger-in-holding", "COP", "1"),
            PublicEndMismatch::WrongAmount,
        ),
        // Two figures wrong: the check names the first it reads.
        (
            ("elsewhere", "USD", "1"),
            PublicEndMismatch::WrongDestination,
        ),
    ];
    for (record, expected) in cases {
        let route = route(None);
        let (catalogue, mut nets, books) = fixture_world();
        record_of_the_withdrawal(&mut nets, record);
        let log = Log::default();
        let part = Part::new(
            "ord-1",
            &route,
            end("polygon", "acct-9", ("USDC", 6), D.1),
            &log,
        );
        let mut closing = Closing::new();
        let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
        let (_, whats) = settles(part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            0,
            "reserve-bank-co",
            "tx-w",
            &w,
            W.1,
        ));
        let found = mismatches(&whats);
        assert_eq!(found.len(), 1, "{record:?}: {whats:?}");
        let What::PublicMismatch {
            found,
            moved,
            stated,
            ..
        } = found[0]
        else {
            unreachable!()
        };
        assert_eq!(*found, expected, "{record:?}");
        assert_eq!(moved, &figures(record.0, record.1, record.2), "{record:?}");
        assert_eq!(
            stated,
            &figures(MATCHES.0, MATCHES.1, MATCHES.2),
            "{record:?}"
        );
    }
}

/// A non-final segment whose public record matches records no mismatch, and neither does one the network can't yet
/// say anything of: an unknown movement, a pending one, one on another network.
// verifies: REQ-ORD-33
#[test]
fn non_final_segment_whose_public_record_matches_records_no_mismatch() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, MATCHES);
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    assert!(mismatches(&whats).is_empty(), "{whats:?}");
    // The network knows no such movement: nothing contradicts, nothing is recorded.
    let (catalogue, nets, books) = {
        let (c, mut n, b) = fixture_world();
        n.moved.insert(
            ("co-ach".to_owned(), "tx-w2".to_owned()),
            Moved {
                id: MovementId::new("ach-unknown").unwrap(),
                destination: "ledger-in-holding".into(),
                read_by: read_by("co-ach"),
            },
        );
        (c, n, b)
    };
    let log = Log::default();
    let part = Part::new(
        "ord-2",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let w = withdrawal("tx-w2", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut Closing::new()),
        0,
        "reserve-bank-co",
        "tx-w2",
        &w,
        W.1,
    ));
    assert!(mismatches(&whats).is_empty(), "{whats:?}");
}

/// A mismatch is raised to the operator as a `public_end` difference citing the mismatch's entry, and recorded, `done`
/// where it reached the operator and `failed` where it didn't, once however often the grading is asked to raise; it
/// changes nothing else: the log takes the raise's entry and no other, and the segment's settlement is the same. A
/// raise whose record the log couldn't take is recorded when it can, never raised twice; after a restart, a mismatch
/// the log holds with no raise is raised, and one raised is not raised again.
// verifies: REQ-ORD-9
#[test]
fn mismatch_at_a_non_final_end_raises_the_operator_and_changes_nothing_else() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, ("ledger-in-holding", "COP", "99000000"));
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (_, whats) = settles(part.grade(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1));
    let receipts = receipts_of(&log, whats.len());
    let at = whats
        .iter()
        .position(|w| matches!(w, What::PublicMismatch { .. }))
        .expect("a mismatch");
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: true,
        },
        Counter(0),
    );
    // Nothing is raised before the segments hand over the receipts of what was recorded.
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert!(channel.raised.is_empty());
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    let before = log.entries().len();
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
    let raise = &channel.raised[0];
    assert_eq!(
        raise.difference,
        Difference::PublicEnd {
            order: id("ord-1"),
            segment: id("p1-s1"),
            found: PublicEndMismatch::WrongAmount,
            moved: figures("ledger-in-holding", "COP", "99000000"),
            stated: figures("ledger-in-holding", "COP", W.0),
        }
    );
    assert_eq!(
        raise.cites,
        [receipts[at].clone()],
        "it cites the mismatch's entry"
    );
    assert_eq!(
        raises_in(&log),
        [(raise.clone(), Outcome::Done {})],
        "recorded as delivered"
    );
    assert_eq!(
        log.entries().len(),
        before + 1,
        "the raise's entry is all the log took: no input, no effect, no state change"
    );
    // Once, however often it is asked, and again with the same receipts, as when the segment's settling is run again.
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
    assert_eq!(raises_in(&log).len(), 1);

    // A restart that lost Core's record: the log holds the raise, so the mismatch isn't raised again.
    let mut rebuilt = Closing::recorded(&log.entries());
    let mut again = grading(&catalogue, &nets, &books, &mut rebuilt);
    raise_now(&mut again, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
    assert_eq!(raises_in(&log).len(), 1);
}

/// A raise that didn't reach the operator is recorded `failed`; one whose record the log couldn't take is recorded
/// when it can and raised once; and a mismatch the log holds with no raise, after a restart, is raised.
// verifies: REQ-ORD-9
#[test]
fn a_raise_is_recorded_as_it_was_delivered_and_made_once_across_an_unavailable_log_and_a_restart() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, ("ledger-in-holding", "COP", "99000000"));
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (_, whats) = settles(part.grade(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1));
    let receipts = receipts_of(&log, whats.len());
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: false,
        },
        Counter(0),
    );
    // The log can't take the raise's entry now: the raise went out, and is kept.
    let down = rutent_core_orch::segments::APPEND_TRIES;
    assert_eq!(
        raise_now(&mut ev, &log, &mut channel, &mut ids, down),
        Err(AppendFailure::Unavailable)
    );
    assert_eq!(channel.raised.len(), 1);
    assert!(raises_in(&log).is_empty());
    // Next time the log takes it, as built, and nothing is raised again.
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1, "never raised twice");
    let held = raises_in(&log);
    assert_eq!(held.len(), 1);
    assert_eq!(
        held[0].1,
        Outcome::Failed {},
        "it didn't reach the operator"
    );
    assert_eq!(held[0].0, channel.raised[0]);

    // A restart between the mismatch's record and its raise: the log holds the mismatch and no raise.
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    let receipts = receipts_of(&log, whats.len());
    let at = whats
        .iter()
        .position(|w| matches!(w, What::PublicMismatch { .. }))
        .unwrap();
    let mut rebuilt = Closing::recorded(&log.entries());
    let mut after = grading(&catalogue, &nets, &books, &mut rebuilt);
    let mut channel = Channel {
        raised: Vec::new(),
        reaches: true,
    };
    raise_now(&mut after, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(
        channel.raised.len(),
        1,
        "a mismatch with no raise is raised"
    );
    assert_eq!(channel.raised[0].cites, [receipts[at].clone()]);
    raise_now(&mut after, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
    assert_eq!(raises_in(&log).len(), 1);
}

/// The mismatch is at the segment's planned public end, whichever side of the segment it is: the network a
/// withdrawal takes the value from, or the one a non-final deposit takes it out to. Core holds this where the log
/// can't (`T-020-21`'s README item).
// verifies: REQ-ORD-33
#[test]
fn mismatch_node_is_the_segments_planned_public_end() {
    // From the public side: the withdrawal's `co-ach`, its `to` a private node.
    let route3 = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, ("ledger-in-holding", "COP", "1"));
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route3,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut Closing::new()),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    let What::PublicMismatch { node, movement, .. } = mismatches(&whats)[0] else {
        unreachable!()
    };
    assert_eq!(node.network, "co-ach");
    assert_eq!(movement.network.as_str(), "co-ach");

    // To the public side: a deposit out to `polygon` that isn't the part's last, a fourth segment following.
    let mut operations = serde_json::to_value(&route3).unwrap();
    // It takes the value from `polygon` on and a last deposit ends the route, so each segment starts where the one
    // before it ended.
    let onward = json!({
        "kind": "withdrawal",
        "provider": "reserve-bank-co",
        "from": { "node": { "network": "polygon" }, "asset": { "id": "USDC", "decimals": 6 } },
        "to": { "node": "ledger-in", "asset": { "id": "USDC", "decimals": 6 } },
        "amount_in": D.1,
        "fee": { "asset": "USDC", "amount": "0" },
        "amount_out": D.1,
        "figures": ["f-w", "f-w-price", "f-confirm-w-100000000"],
    });
    let last = operations[2].clone();
    operations.as_array_mut().unwrap().push(onward);
    operations.as_array_mut().unwrap().push(last);
    let route4 = route(Some(operations));
    let (catalogue, mut nets, books) = fixture_world();
    nets.moved("polygon", "tx-ord-2-2", "poly-55", "acct-9", "USDC", "1");
    let log = Log::default();
    let part = Part::new(
        "ord-2",
        &route4,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    part.settle_before(&mut ev, 2);
    let d = deposit("tx-ord-2-2", json!([piece(3, "book-d", "reserve-wallet")]));
    let (_, whats) = settles(part.grade(&mut ev, 2, "reserve-wallet", "tx-ord-2-2", &d, D.1));
    let What::PublicMismatch {
        node,
        movement,
        segment,
        found,
        ..
    } = mismatches(&whats)[0]
    else {
        unreachable!()
    };
    assert_eq!(segment.as_str(), "p1-s3");
    assert_eq!(node.network, "polygon");
    assert_eq!(movement.network.as_str(), "polygon");
    assert_eq!(*found, PublicEndMismatch::WrongAmount);
}

/// A part's final deposit is held to a public record: its contradiction records no mismatch (it settles nothing, and
/// the deposit waits, naming why), and nothing is raised.
// verifies: REQ-ORD-33
#[test]
fn final_deposit_whose_public_record_contradicts_its_reserve_records_no_mismatch() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    part.settle_before(&mut ev, 2);
    nets.moved("polygon", "tx-ord-1-2", "poly-55", "acct-9", "USDC", "1");
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    let d = deposit("tx-ord-1-2", json!([piece(1, "poly-55", "polygon")]));
    assert_eq!(
        part.grade(&mut ev, 2, "reserve-wallet", "tx-ord-1-2", &d, D.1),
        Graded::Waits(Short::NoPublicRecord(Some(
            rutent_evidence::Unmatched::WrongAmount
        )))
    );
    let mut channel = Channel {
        raised: Vec::new(),
        reaches: true,
    };
    raise_now(&mut ev, &log, &mut channel, &mut Counter(0), 0).unwrap();
    assert!(channel.raised.is_empty());
    assert!(raises_in(&log).is_empty());
}

/// A part's final deposit settled on the reserve's statement alone is refused, by Core, which waits for the public
/// record (`Waits`), and by the log, which refuses a settlement a grading wrongly answered.
// verifies: REQ-ORD-33, AC-32
#[test]
fn final_deposit_settled_on_a_statement_alone_is_refused_by_the_log_and_by_core() {
    let route = route(None);
    let (catalogue, nets, books) = fixture_world();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    part.settle_before(&mut ev, 2);
    // Core: the network knows no movement of the deposit, and the reserve's grade-1 claim is no record.
    let d = deposit("tx-ord-1-2", json!([piece(1, "poly-55", "reserve-wallet")]));
    assert!(matches!(
        part.grade(&mut ev, 2, "reserve-wallet", "tx-ord-1-2", &d, D.1),
        Graded::Waits(Short::NoPublicRecord(_))
    ));
    // The log: a grading that settled it on the reserve's word anyway.
    struct Word;
    impl Grading for Word {
        fn grade(&mut self, settled: &ToGrade<'_>) -> Graded {
            let mut middle = *settled;
            middle.place = 0;
            match ProvidersWord.grade(&middle) {
                Graded::Settles { cites, mut entries } => {
                    if let Some(Entry::Verified(v)) = entries.first_mut()
                        && let What::Evidence { segment, .. } = &mut v.what
                    {
                        *segment = settled.segment.clone();
                    }
                    Graded::Settles { cites, entries }
                }
                waits => waits,
            }
        }
    }
    let (graded, admitted) = part.try_grade(&mut Word, 2, "reserve-wallet", "tx-ord-1-2", &d, D.1);
    assert!(matches!(graded, Graded::Settles { .. }));
    assert!(
        admitted
            .as_ref()
            .is_err_and(|why| why.contains("never a statement alone")),
        "{admitted:?}"
    );
}

/// A part's final deposit settled on a public record of its movement and the reserve's statement is admitted: the
/// cited entry is grade 1, naming the movement, and the reserve's own statement rests on its verified result.
// verifies: REQ-ORD-33, AC-32
#[test]
fn final_deposit_settled_on_a_public_record_and_the_reserves_statement_is_admitted() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    nets.moved("polygon", "tx-ord-1-2", "poly-55", "acct-9", "USDC", D.1);
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    part.settle_before(&mut ev, 2);
    let d = deposit("tx-ord-1-2", json!([piece(1, "poly-55", "polygon")]));
    // `grade` admits every entry and the `segment_settled` after them, or the test fails.
    let (cites, whats) = settles(part.grade(&mut ev, 2, "reserve-wallet", "tx-ord-1-2", &d, D.1));
    let evidence = named(&whats);
    assert_eq!(cites.as_str(), evidence[0].0);
    assert_eq!(evidence[0].2, EvidenceGrade::PublicRecord);
    assert_eq!(evidence[0].4, moved("polygon", "poly-55", None));
    assert_eq!(evidence[1].0, format!("{}.reserve", cites.as_str()));
    assert_eq!(evidence[1].3, "reserve-wallet");
    assert!(mismatches(&whats).is_empty());
}

/// A segment graded again after a restart that rebuilt Core's record from the log (the crash came after the graded
/// entries were appended and before `segment_settled`) raises its mismatch once: a pending one is never doubled, and
/// a mismatch pending with no receipt after a failed hand-over isn't piled up either.
// verifies: REQ-ORD-9
#[test]
fn a_segment_graded_again_after_a_restart_raises_its_mismatch_once() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, ("ledger-in-holding", "COP", "99000000"));
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let mut first = Closing::new();
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut first),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
    let receipts = receipts_of(&log, whats.len());
    // The restart: Core's record is rebuilt from the log, which holds the mismatch and no raise; the segment is graded
    // again, answering the same entries, which the log holds already (the same receipts).
    let mut rebuilt = Closing::recorded(&log.entries());
    let mut ev = grading(&catalogue, &nets, &books, &mut rebuilt);
    let (graded, _) = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1);
    assert!(matches!(graded, Graded::Settles { .. }));
    // Told twice, as a re-run of the settle is.
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: true,
        },
        Counter(0),
    );
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1, "raised once");
    assert_eq!(raises_in(&log).len(), 1);
    // Graded again after it was raised: not raised again.
    let (graded, _) = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1);
    assert!(matches!(graded, Graded::Settles { .. }));
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
}

/// A log that refuses a raise's entry, as a rule does and will again: the raise is advisory and moves nothing, so the
/// part isn't failed for it. The refusal stays readable, the mismatch isn't tried again, and only a log that can't
/// take the entry now fails the run.
// verifies: REQ-ORD-9
#[test]
fn a_raise_the_log_refuses_is_kept_readable_and_stops_nothing() {
    struct Refusing;
    impl rutent_contracts::core_internal::calls::Log for Refusing {
        fn append(&mut self, _: &GeneralEntry) -> Result<Receipt, AppendFailure> {
            Err(AppendFailure::Refused(Violation("a rule of the log")))
        }
    }
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    record_of_the_withdrawal(&mut nets, ("ledger-in-holding", "COP", "99000000"));
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    let (_, whats) = settles(part.grade(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1));
    let receipts = receipts_of(&log, whats.len());
    part.recorded(&mut ev, 0, "reserve-bank-co", "tx-w", &w, W.1, &receipts);
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: true,
        },
        Counter(0),
    );
    let core = actor("rutent-core", Role::Core);
    let mut refusing = Refusing;
    assert_eq!(
        ev.raise(RaiseDesk {
            log: &mut refusing,
            clock: &Noon,
            fresh: &mut ids,
            operator: &mut channel,
            core: &core,
        }),
        Ok(()),
        "a refusal fails no run"
    );
    assert_eq!(channel.raised.len(), 1);
    // Not tried again, whatever the log now says.
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
    assert!(raises_in(&log).is_empty());
    let refused = closing.refused_raises();
    assert_eq!(refused.len(), 1);
    assert_eq!(
        (refused[0].0.as_str(), refused[0].1.as_str()),
        ("ord-1", "p1-s1")
    );
    assert_eq!(refused[0].2, Violation("a rule of the log"));
}

/// A reserve that batches payouts answers two orders' final deposits with one movement on `polygon`: the first order
/// graded on it keeps it, and the second waits on the reserve's word, not closing, as the owner's ruling reads ("First
/// keeps it", item `shared-movement-reading`). It is why routing ends no route on such a reserve (`T-020-43`).
// verifies: REQ-ORD-33
#[test]
fn second_order_on_a_shared_final_movement_waits_while_the_first_keeps_it() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    for tx in ["tx-d1", "tx-d2"] {
        nets.moved("polygon", tx, "poly-batch", "acct-9", "USDC", D.1);
    }
    let log = Log::default();
    let parts: Vec<Part> = ["ord-1", "ord-2"]
        .into_iter()
        .map(|order| {
            Part::new(
                order,
                &route,
                end("polygon", "acct-9", ("USDC", 6), D.1),
                &log,
            )
        })
        .collect();
    let mut closing = Closing::new();
    for part in &parts {
        part.settle_before(&mut grading(&catalogue, &nets, &books, &mut closing), 2);
    }
    let graded: Vec<Graded> = parts
        .iter()
        .zip(["tx-d1", "tx-d2"])
        .map(|(part, tx)| {
            let bytes = deposit(tx, json!([piece(3, "book", "reserve-wallet")]));
            part.grade(
                &mut grading(&catalogue, &nets, &books, &mut closing),
                2,
                "reserve-wallet",
                tx,
                &bytes,
                D.1,
            )
        })
        .collect();
    assert!(matches!(graded[0], Graded::Settles { .. }));
    assert_eq!(graded[1], Graded::Waits(Short::MovementShared));
    assert_eq!(
        closing.evidences("polygon", "poly-batch"),
        Some(("ord-1", "p1-s3"))
    );
}

/// A private node's publisher's record, listing the segment of the order and a reversal Core carried out there.
struct Listing(Statement<rutent_contracts::provider_role::InnerSegments>);

impl Books for Listing {
    fn recorded(&self, _: &str, _: &[Id]) -> Option<Recorded> {
        Some(Recorded {
            segments: vec![RecordedSegment {
                asset_in: "COP".into(),
                amount_in: W.0.into(),
                asset_out: "COP".into(),
                amount_out: W.1.into(),
                fee: "100000".into(),
            }],
            records: vec![self.0.clone()],
        })
    }
}

/// The record `Listing` holds: `transactions`, each a segment of the node.
fn listing_of(transactions: &[&str]) -> Listing {
    let key = "A".repeat(43);
    let segments: Vec<Value> = transactions
        .iter()
        .map(|tx| {
            json!({
                "transaction": tx, "asset_in": "COP", "amount_in": W.0,
                "asset_out": "COP", "amount_out": W.1, "fee": "100000",
            })
        })
        .collect();
    Listing(
        serde_json::from_value(json!({
            "deployment": { "name": "test", "operator_key": key },
            "protocol_version": "2.0.1",
            "shape": rutent_contracts::provider_role::INNER_SEGMENTS_SHAPE,
            "maker": "reserve-bank-co",
            "made_at": "2026-11-10T09:00:00Z",
            "signature": { "scheme": "ed25519", "key": key, "value": format!("{}A", "s".repeat(85)) },
            "statement": {
                "node": "ledger-in", "publisher": "bank-co", "standing": "publishers_word",
                "segments": segments,
            },
        }))
        .expect("a record"),
    )
}

/// A private node's publisher books the reversal Core carried out there, so its record lists it among the order's
/// own: the record is read, kept and cited, where one listing a transaction the order never ran is not
/// (`REQ-ORD-41`, `T-020-47`).
// verifies: REQ-ORD-41
#[test]
fn private_node_record_listing_a_reversal_is_read() {
    let route = route(None);
    let (catalogue, nets, _) = fixture_world();
    let log = Log::default();
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let kept = |books: &Listing, reversals: &[&str]| {
        let mut part = Part::new(
            "ord-1",
            &route,
            end("polygon", "acct-9", ("USDC", 6), D.1),
            &log,
        );
        for reversal in reversals {
            part = part.after_reversal(reversal);
        }
        let mut closing = Closing::new();
        let mut grading = Evidenced {
            catalogue: &catalogue,
            records: rutent_core_orch::closing::Public::stand_in(&nets),
            books,
            closing: &mut closing,
        };
        part.with(
            0,
            "reserve-bank-co",
            "tx-w",
            &w,
            (W.1, W.1),
            &no_fee(),
            &receipt(0),
            |settled| grading.statements(settled),
        )
    };
    let record = listing_of(&["tx-w", "tx-reversal"]);
    assert_eq!(
        kept(&record, &["tx-reversal"]).len(),
        1,
        "the reversal Core ran is the order's own: its record is kept"
    );
    assert!(
        kept(&record, &[]).is_empty(),
        "a transaction the order never ran isn't"
    );
    let strangers = listing_of(&["tx-w", "tx-someone-elses"]);
    assert!(kept(&strangers, &["tx-reversal"]).is_empty());
}

/// What Core takes of an answer is a record of the node it asked about, from the provider it asked: an answer to another
/// kind of question, another question, another node, another provider, a record of another maker's, or one listing a
/// segment the question didn't ask about is none, whatever else it carries, and the answer that is to the question is
/// taken, over a catalogue that holds its maker's advertisement (`REQ-ORD-41`, `T-020-58`, `T-020-67`). An answer made
/// for another deployment isn't its maker's here, signed though it is (`REQ-PRT-1`, `T-030-09`).
// verifies: REQ-ORD-41, REQ-PRT-1
#[test]
fn answer_to_another_question_is_not_taken_as_a_private_node_record() {
    use rutent_contracts::provider_role::{InnerSegmentsMismatch, Operation as ProviderOperation};
    use rutent_core_orch::closing::publishers::{NotTaken, taken};
    const MAKER: &str = "reserve-bank-co";
    let catalogue = catalogue(&[(MAKER, "bank-co", 3, &["ledger-in"])]);
    let made = snapshot_support::JOINED_AT + 10;
    let at = Instant(made);
    let key = snapshot_support::statements_key(MAKER, 1);
    let deployment = snapshot_support::deployment();
    let question: ProviderOperation = serde_json::from_value(json!({
        "kind": "inner_segments_query", "transaction": "tx-q1", "provider": MAKER,
        "node": "ledger-in", "about": ["tx-w", "tx-x"],
    }))
    .unwrap();
    // The answer to it: the maker's record of the node, signed by the maker's statements key, in its signed answer.
    let answer = |edit: &dyn Fn(&mut Value)| {
        let mut record = snapshot_support::envelope(
            &deployment,
            rutent_contracts::provider_role::INNER_SEGMENTS_SHAPE,
            MAKER,
            made,
            json!({ "node": "ledger-in", "publisher": "bank-co", "standing": "publishers_word", "segments": [
                { "transaction": "tx-w", "asset_in": "COP", "amount_in": "100000", "asset_out": "COP", "amount_out": "99900", "fee": "100" },
            ] }),
        );
        let mut whole = snapshot_support::envelope(
            &deployment,
            rutent_contracts::provider_role::RESULT_SHAPE,
            MAKER,
            made,
            json!({ "kind": "inner_segments_query", "transaction": "tx-q1", "node": "ledger-in",
                    "outcome": { "status": "answered", "record": null } }),
        );
        let mut parts = json!({ "record": record.take(), "whole": whole.take() });
        edit(&mut parts);
        let mut record = parts["record"].take();
        let mut whole = parts["whole"].take();
        snapshot_support::sign_value(&mut record, &key);
        whole["statement"]["outcome"]["record"] = record;
        serde_json::to_vec(&{
            snapshot_support::sign_value(&mut whole, &key);
            whole
        })
        .unwrap()
    };
    let good = answer(&|_| {});
    let record =
        taken(&catalogue, at, &question, &good).expect("the answer to this question is taken");
    assert_eq!(record.maker, MAKER);
    assert_eq!(record.statement.segments.len(), 1);
    // The same answer from a catalogue that holds no advertisement of its maker isn't: a record counts as its maker's.
    let (mut empty, _) = (Catalogue::new(), ());
    empty.set_context(deployment.clone(), rutent_contracts::provider_role::VERSION);
    assert!(matches!(
        taken(&empty, at, &question, &good),
        Err(NotTaken::NotItsMakers(_))
    ));
    // The same answer, and its record, made for another deployment: not its maker's here (`REQ-PRT-1`).
    let other = serde_json::to_value(snapshot_support::other_deployment()).unwrap();
    let elsewhere = answer(&|p| {
        p["whole"]["deployment"] = other.clone();
        p["record"]["deployment"] = other.clone();
    });
    assert!(matches!(
        taken(&catalogue, at, &question, &elsewhere),
        Err(NotTaken::NotItsMakers(_))
    ));
    // An answer to another kind of question, whatever it carries.
    for other in [
        "result-status-query-not-known",
        "result-holding-balance-answered",
        "result-withdrawal-succeeded",
    ] {
        let mut value = read(&format!("provider-role/fixtures/valid/{other}.json"));
        value["maker"] = MAKER.into();
        assert_eq!(
            taken(
                &catalogue,
                at,
                &question,
                &serde_json::to_vec(&value).unwrap()
            ),
            Err(NotTaken::AnotherQuestion(vec![
                InnerSegmentsMismatch::NotAnInnerSegmentsQuestion
            ])),
            "{other}"
        );
    }
    // An answer of this kind that differs from the question, one way each.
    let refused = |edit: &dyn Fn(&mut Value), why: InnerSegmentsMismatch| {
        let Err(NotTaken::AnotherQuestion(found)) = taken(&catalogue, at, &question, &answer(edit))
        else {
            panic!("{why:?}: taken, or refused otherwise");
        };
        assert!(found.contains(&why), "{why:?}: {found:?}");
    };
    refused(
        &|p| p["whole"]["statement"]["transaction"] = "tx-q2".into(),
        InnerSegmentsMismatch::AnswersAnotherQuestion,
    );
    refused(
        &|p| p["whole"]["statement"]["node"] = "ledger-other".into(),
        InnerSegmentsMismatch::OfAnotherNode,
    );
    refused(
        &|p| p["whole"]["maker"] = "other-co".into(),
        InnerSegmentsMismatch::AnsweredByAnotherProvider,
    );
    refused(
        &|p| p["record"]["maker"] = "other-co".into(),
        InnerSegmentsMismatch::RecordOfAnotherMaker,
    );
    refused(
        &|p| p["record"]["statement"]["segments"][0]["transaction"] = "tx-not-asked".into(),
        InnerSegmentsMismatch::SegmentNotAsked,
    );
}

/// A route through a public node, `polygon`, whose holding account the operator registered at `0x…a1`: a withdrawal
/// from `co-ach` leaves the value there, and a deposit from it reaches the route's destination on `base`.
fn through_a_public_node() -> (Vec<Operation>, Catalogue) {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let at = |node: Value| json!({ "node": node, "asset": usdc });
    let op = |kind: &str, provider: &str, from: Value, to: Value| {
        json!({ "kind": kind, "provider": provider, "from": at(from), "to": at(to), "amount_in": "1000",
                "fee": { "asset": "USDC", "amount": "0" }, "amount_out": "1000", "figures": ["f-1"] })
    };
    let route = route(Some(json!([
        op(
            "withdrawal",
            "reserve-bank-co",
            json!({ "network": "co-ach" }),
            json!("polygon")
        ),
        op(
            "deposit",
            "reserve-wallet",
            json!("polygon"),
            json!({ "network": "base" })
        ),
    ])));
    let mut catalogue = catalogue(&[
        ("reserve-bank-co", "bank-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 3, &[]),
    ]);
    catalogue.publish_operator_module("wallet-module").unwrap();
    catalogue
        .register_public_holding("polygon", "wallet-module", HOLDING)
        .unwrap();
    (route, catalogue)
}

/// The holding account's address at `polygon`.
const HOLDING: &str = "0x00000000000000000000000000000000000000a1";

/// A transaction hash in its canonical spelling.
const HASH: &str = "0x4b1e0c9d7a2f3e8b6c5d4a3f2e1d0c9b8a7f6e5d4c3b2a1f0e9d8c7b6a5f4e3d";

/// `bytes`, a signed result, naming `hash` as its public transaction, signed again by `maker`.
fn naming_its_public_transaction(maker: &str, bytes: &[u8], hash: &str) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(bytes).unwrap();
    value["statement"]["outcome"]["public_transaction"] =
        json!({ "hash": hash, "log_position": 0 });
    let envelope = snapshot_support::envelope(
        &snapshot_support::deployment(),
        RESULT_SHAPE,
        maker,
        2_000,
        value["statement"].clone(),
    );
    snapshot_support::sign(envelope, &snapshot_support::statements_key(maker, 1))
}

/// Core asks a public network's reader for a segment's movement by what singles it out (`T-031-09`): the transaction
/// its provider reported, the asset and the amount, and the address at its public end Core knows. The withdrawal leaves
/// the value at the public `polygon`, so the address is the holding account's, which the operator registered; the
/// deposit is the part's last, so it is the route's destination. Neither names an address it leaves: Core knows none.
// verifies: REQ-ORD-39, DEC-28
#[test]
fn core_asks_a_movement_of_with_its_segments_reported_transaction_and_holding_account() {
    let (route, catalogue) = through_a_public_node();
    let nets = Networks::default();
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("base", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    for (place, (kind, provider)) in [
        ("withdrawal", "reserve-bank-co"),
        ("deposit", "reserve-wallet"),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = format!("tx-{place}");
        let bytes = naming_its_public_transaction(
            provider,
            &result(
                kind,
                provider,
                &tx,
                ("1000", "1000"),
                ("USDC", "0"),
                json!([piece(3, "book", provider)]),
            ),
            HASH,
        );
        let _ = part.try_grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            place,
            provider,
            &tx,
            &bytes,
            "1000",
        );
        part.settled.borrow_mut().insert(place);
    }
    let reported = rutent_contracts::provider_role::PublicTransaction {
        hash: HASH.to_owned(),
        log_position: Some(0),
    };
    let asked = nets.asked.borrow();
    let of = |tx: &str| {
        asked
            .iter()
            .find(|(_, m)| m.transaction.as_str() == tx)
            .cloned()
            .unwrap_or_else(|| panic!("{tx} asked"))
    };
    assert_eq!(
        of("tx-0"),
        (
            "polygon".to_owned(),
            Matching {
                transaction: id("tx-0"),
                asset: id("USDC"),
                amount: Amount::new("1000").unwrap(),
                to: Some(id(HOLDING)),
                from: None,
                reported: Some(reported.clone()),
            }
        )
    );
    assert_eq!(
        of("tx-1"),
        (
            "base".to_owned(),
            Matching {
                transaction: id("tx-1"),
                asset: id("USDC"),
                amount: Amount::new("1000").unwrap(),
                to: Some(id("acct-9")),
                from: None,
                reported: Some(reported),
            }
        )
    );
    // Each is a question a reader can match by: an address, and the reported transaction.
    assert!(asked.iter().all(|(_, m)| m.asked().is_some()));
    // Without the reported transaction, the deposit names one address alone: no question a reader can match by, so
    // Core asks none and the segment has no public match.
    let mut without = of("tx-1").1;
    without.reported = None;
    assert_eq!(without.asked(), None);
}

/// Where several of a network's movements match a segment's question equally, its reader names them and ties none
/// (`T-031-09` (7)): only that segment waits, as it does on an unreadable reader, settling nothing and graded nothing
/// down, and Core raises it to the operator once, citing the segment's result, however often the segment is graded
/// again, and not after a restart that lost Core's record. A segment on another network settles on.
// verifies: REQ-ORD-39, DEC-13
#[test]
fn ambiguous_match_leaves_only_its_own_segment_waiting_and_raised() {
    let (route, catalogue) = through_a_public_node();
    let candidates = rutent_contracts::reader::Ambiguous {
        candidates: vec![id(&format!("{HASH}:0")), id(&format!("{HASH}:2"))],
        more: false,
    };
    let mut nets = Networks::default();
    nets.ambiguous
        .insert("polygon".to_owned(), candidates.clone());
    nets.moved("co-ach", "tx-w", "ach-77", "ledger-in-holding", "COP", W.0);
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("base", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    let bytes = naming_its_public_transaction(
        "reserve-bank-co",
        &result(
            "withdrawal",
            "reserve-bank-co",
            "tx-0",
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", "reserve-bank-co")]),
        ),
        HASH,
    );
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: true,
        },
        Counter(0),
    );
    for _ in 0..2 {
        let (graded, _) = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
        assert!(
            matches!(
                graded,
                Graded::Waits(Short::ReaderUnreadable { why: Unreadable::Ambiguous(ref named), .. }) if *named == candidates
            ),
            "{graded:?}"
        );
        raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    }
    assert_eq!(channel.raised.len(), 1, "raised once");
    let raise = &channel.raised[0];
    assert_eq!(
        raise.difference,
        Difference::AmbiguousMovement {
            order: id("ord-1"),
            segment: id("p1-s1"),
            network: id("polygon"),
            candidates,
        }
    );
    assert_eq!(
        raise.cites,
        [result_of(&log, "p1-s1")],
        "it cites the segment's result"
    );
    assert_eq!(raises_in(&log), [(raise.clone(), Outcome::Done {})]);
    // Nothing settled on it.
    assert!(!part.settled.borrow().contains(&0));

    // A restart that lost Core's record: the log holds the raise, so grading again raises nothing more.
    let mut rebuilt = Closing::recorded(&log.entries());
    let mut again = grading(&catalogue, &nets, &books, &mut rebuilt);
    let _ = part.try_grade(&mut again, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
    raise_now(&mut again, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);

    // Another order's segment on another network is graded as ever: its own movement settles it.
    let other_log = Log::default();
    let fixture = route_fixture();
    let other = Part::new(
        "ord-2",
        &fixture,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &other_log,
    );
    let mut other_closing = Closing::new();
    let w = withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")]));
    let (fixture_catalogue, _, fixture_books) = fixture_world();
    settles(other.grade(
        &mut grading(
            &fixture_catalogue,
            &nets,
            &fixture_books,
            &mut other_closing,
        ),
        0,
        "reserve-bank-co",
        "tx-w",
        &w,
        W.1,
    ));
}

/// A segment whose evidence waits on a network no listing names (`REQ-CAT-22`, `UnlistedNetwork`) is raised to the operator
/// once: advisory, moving nothing, the segment going on waiting, citing the segment's result, naming exactly the network
/// grading read, however often the segment is graded again, and not again after a restart that lost Core's record. A
/// network listed but not started raises nothing here (its own `ReaderNotStarted` is raised).
// verifies: REQ-ORD-39, REQ-CAT-22
#[test]
fn a_wait_on_an_unlisted_network_is_raised_once_citing_the_segments_result() {
    let (route, catalogue) = through_a_public_node();
    let mut nets = Networks::default();
    nets.unlisted.insert("polygon".to_owned());
    nets.moved("co-ach", "tx-w", "ach-77", "ledger-in-holding", "COP", W.0);
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("base", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let mut ev = grading(&catalogue, &nets, &books, &mut closing);
    let bytes = naming_its_public_transaction(
        "reserve-bank-co",
        &result(
            "withdrawal",
            "reserve-bank-co",
            "tx-0",
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", "reserve-bank-co")]),
        ),
        HASH,
    );
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: true,
        },
        Counter(0),
    );
    for _ in 0..2 {
        let (graded, _) = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
        assert!(
            matches!(
                graded,
                Graded::Waits(Short::ReaderUnreadable { why: Unreadable::NotListed, ref network }) if network == "polygon"
            ),
            "{graded:?}"
        );
        raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    }
    assert_eq!(channel.raised.len(), 1, "raised once");
    let raise = &channel.raised[0];
    assert_eq!(
        raise.difference,
        Difference::UnlistedNetwork {
            order: id("ord-1"),
            segment: id("p1-s1"),
            network: id("polygon"),
        }
    );
    assert_eq!(
        raise.cites,
        [result_of(&log, "p1-s1")],
        "it cites the segment's result"
    );
    assert_eq!(raises_in(&log), [(raise.clone(), Outcome::Done {})]);
    assert!(
        !part.settled.borrow().contains(&0),
        "the segment still waits"
    );

    // A restart that lost Core's record: the log holds the raise, so grading again raises nothing more.
    let mut rebuilt = Closing::recorded(&log.entries());
    let mut again = grading(&catalogue, &nets, &books, &mut rebuilt);
    let _ = part.try_grade(&mut again, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
    raise_now(&mut again, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1, "no second raise after a restart");

    // Listed but not started: the wait raises nothing here.
    let mut started = Networks::default();
    started.unreadable.insert("polygon".to_owned());
    started.moved("co-ach", "tx-w", "ach-77", "ledger-in-holding", "COP", W.0);
    let other_log = Log::default();
    let other = Part::new(
        "ord-2",
        &route,
        end("base", "acct-9", ("USDC", 6), "1000"),
        &other_log,
    );
    let mut fresh = Closing::new();
    let mut ev = grading(&catalogue, &started, &books, &mut fresh);
    let (graded, _) = other.try_grade(&mut ev, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
    assert!(
        matches!(
            graded,
            Graded::Waits(Short::ReaderUnreadable {
                why: Unreadable::NotStarted,
                ..
            })
        ),
        "{graded:?}"
    );
    raise_now(&mut ev, &other_log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1, "not started raises nothing here");
}

/// A network listed whose reader is waiting to start, and then delisted by a decided change, raises once from the delisting
/// on: the wait while it was listed raises nothing here (its own `ReaderNotStarted` is raised), the first wait after the
/// listing drops raises `UnlistedNetwork` once, and a later pass or a restart raises nothing more (`REQ-CAT-22`).
// verifies: REQ-ORD-39, REQ-CAT-22
#[test]
fn a_network_delisted_while_the_segment_waits_raises_once_from_the_delisting_on() {
    let (route, catalogue) = through_a_public_node();
    let mut nets = Networks::default();
    nets.unreadable.insert("polygon".to_owned());
    nets.moved("co-ach", "tx-w", "ach-77", "ledger-in-holding", "COP", W.0);
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("base", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let bytes = naming_its_public_transaction(
        "reserve-bank-co",
        &result(
            "withdrawal",
            "reserve-bank-co",
            "tx-0",
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", "reserve-bank-co")]),
        ),
        HASH,
    );
    let (mut channel, mut ids) = (
        Channel {
            raised: Vec::new(),
            reaches: true,
        },
        Counter(0),
    );
    let mut closing = Closing::new();
    // Listed, its reader not started: waits, raises nothing here.
    {
        let mut ev = grading(&catalogue, &nets, &books, &mut closing);
        let (graded, _) = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
        assert!(matches!(graded, Graded::Waits(_)), "{graded:?}");
        raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    }
    assert!(channel.raised.is_empty(), "nothing raised while listed");
    // The listing drops: the next waits raise once.
    nets.unreadable.clear();
    nets.unlisted.insert("polygon".to_owned());
    for _ in 0..3 {
        let mut ev = grading(&catalogue, &nets, &books, &mut closing);
        let (graded, _) = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
        assert!(
            matches!(
                graded,
                Graded::Waits(Short::ReaderUnreadable {
                    why: Unreadable::NotListed,
                    ..
                })
            ),
            "{graded:?}"
        );
        raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    }
    assert_eq!(channel.raised.len(), 1, "one raise, recorded, never again");
    assert_eq!(raises_in(&log).len(), 1);
    // A restart: still no second one.
    let mut rebuilt = Closing::recorded(&log.entries());
    let mut ev = grading(&catalogue, &nets, &books, &mut rebuilt);
    let _ = part.try_grade(&mut ev, 0, "reserve-bank-co", "tx-0", &bytes, "1000");
    raise_now(&mut ev, &log, &mut channel, &mut ids, 0).unwrap();
    assert_eq!(channel.raised.len(), 1);
}

/// The fixture's route, as [`route`] reads it.
fn route_fixture() -> Vec<Operation> {
    route(None)
}

/// A customer's withdrawal from an outside network leaves the customer's own account, never the holding account of the
/// operator's public node of the same name (the row review of #379, M1): Core names no address it leaves, so the
/// question rests on the transaction the reserve reported, and the reader keeps the customer's transfer in it.
// verifies: REQ-ORD-39, DEC-13
#[test]
fn customers_withdrawal_from_an_outside_network_is_asked_without_the_holding_address() {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let at = |node: Value| json!({ "node": node, "asset": usdc });
    let op = |kind: &str, provider: &str, from: Value, to: Value| {
        json!({ "kind": kind, "provider": provider, "from": at(from), "to": at(to), "amount_in": "1000",
                "fee": { "asset": "USDC", "amount": "0" }, "amount_out": "1000", "figures": ["f-1"] })
    };
    let route = route(Some(json!([
        op(
            "withdrawal",
            "reserve-bank-co",
            json!({ "network": "polygon" }),
            json!("ledger-in")
        ),
        op(
            "deposit",
            "reserve-wallet",
            json!("ledger-in"),
            json!({ "network": "base" })
        ),
    ])));
    // The operator's public node `polygon` holds value at its own address, and shares its name with the outside
    // network the customer withdraws from.
    let (_, catalogue) = through_a_public_node();
    let nets = Networks::default();
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("base", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let bytes = naming_its_public_transaction(
        "reserve-bank-co",
        &result(
            "withdrawal",
            "reserve-bank-co",
            "tx-0",
            ("1000", "1000"),
            ("USDC", "0"),
            json!([piece(3, "book", "reserve-bank-co")]),
        ),
        HASH,
    );
    let _ = part.try_grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        0,
        "reserve-bank-co",
        "tx-0",
        &bytes,
        "1000",
    );
    let asked = nets.asked.borrow();
    let (network, matching) = asked
        .iter()
        .find(|(_, m)| m.transaction.as_str() == "tx-0")
        .cloned()
        .expect("the withdrawal asked");
    assert_eq!(network, "polygon");
    assert_eq!(
        (matching.to.as_ref(), matching.from.as_ref()),
        (None, None),
        "the customer's account, not the holding account, sends a withdrawal"
    );
    assert!(matching.reported.is_some());
    assert!(
        matching.asked().is_some(),
        "asked on the reported transaction alone"
    );
}

// ---- F-020 Shape A: what a segment into a held public node keeps in the log (section 8.1a.3, F1) ----

/// The held node's account, in canonical form.
const HELD_ADDRESS: &str = "0x00000000000000000000000000000000000a11ce";

/// The fixture's route with `ledger-in` a public node, its holding account registered by `hold`, and the withdrawal's
/// movement tied to `destination` on the node's own network, graded by `pieces`: the segment's evidence.
fn into_a_held_node(
    hold: impl Fn(&mut Catalogue),
    destination: &str,
    pieces: Value,
) -> Vec<(
    String,
    String,
    EvidenceGrade,
    String,
    Option<PublicMovement>,
)> {
    into_a_node_declared(
        hold,
        &[("ledger-in", HELD_ADDRESS, "COP")],
        destination,
        pieces,
    )
}

/// [`into_a_held_node`], the reserve `reserve-wallet` declaring `declared` as its holding accounts.
fn into_a_node_declared(
    hold: impl Fn(&mut Catalogue),
    declared: &[(&str, &str, &str)],
    destination: &str,
    pieces: Value,
) -> Vec<(
    String,
    String,
    EvidenceGrade,
    String,
    Option<PublicMovement>,
)> {
    let route = route(None);
    let mut catalogue = Catalogue::new();
    catalogue.set_context(
        snapshot_support::deployment(),
        rutent_contracts::provider_role::VERSION,
    );
    catalogue.add_public_node("polygon").unwrap();
    join_declaring(
        &mut catalogue,
        0,
        ("reserve-bank-co", "bank-co", 1, &[]),
        &[],
    );
    join_declaring(
        &mut catalogue,
        1,
        ("exchange-a", "exchange-co", 3, &[]),
        &[],
    );
    join_declaring(
        &mut catalogue,
        2,
        ("reserve-wallet", "wallet-co", 1, &[]),
        declared,
    );
    catalogue.add_public_node("ledger-in").unwrap();
    hold(&mut catalogue);
    let mut nets = Networks::default();
    nets.moved("co-ach", "tx-w", "ach-77", "bank-side", "COP", W.0);
    nets.moved("ledger-in", "tx-w", "in-77", destination, "COP", W.1);
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let bytes = withdrawal("tx-w", pieces);
    named(
        &settles(part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            0,
            "reserve-bank-co",
            "tx-w",
            &bytes,
            W.1,
        ))
        .1,
    )
}

fn operator_held(catalogue: &mut Catalogue) {
    catalogue.publish_operator_module("wallet-module").unwrap();
    catalogue
        .register_public_holding("ledger-in", "wallet-module", HELD_ADDRESS)
        .unwrap();
}

fn reserve_held(catalogue: &mut Catalogue) {
    catalogue
        .register_reserve_holding("ledger-in", "reserve-wallet", HELD_ADDRESS, "COP")
        .unwrap();
}

fn held_of(
    entries: &[(
        String,
        String,
        EvidenceGrade,
        String,
        Option<PublicMovement>,
    )],
) -> Option<rutent_contracts::core_internal::HeldAt> {
    entries
        .iter()
        .filter_map(|(_, _, _, _, movement)| movement.as_ref())
        .find_map(|m| m.held.as_deref().cloned())
}

fn on_the_record() -> Value {
    json!([piece(1, "in-77", "ledger-in")])
}

/// Core compares the tied movement's own destination with the registered address, and keeps the holder where they are
/// equal: an operator's module, or a reserve and its publisher (`REQ-CAT-23`, `REQ-ORD-33`).
// verifies: REQ-CAT-23, REQ-ORD-33
#[test]
fn a_segment_into_a_held_node_keeps_the_holder_where_the_movements_own_destination_is_the_registered_address()
 {
    use rutent_contracts::core_internal::{HeldAt, Holder, RegisterText};
    let held = held_of(&into_a_held_node(
        operator_held,
        HELD_ADDRESS,
        on_the_record(),
    ));
    assert_eq!(
        held,
        Some(HeldAt {
            node: id("ledger-in"),
            address: RegisterText::new(HELD_ADDRESS).unwrap(),
            holder: Holder::Operator {
                reference: RegisterText::new("wallet-module").unwrap()
            },
        })
    );
    let held = held_of(&into_a_held_node(
        reserve_held,
        HELD_ADDRESS,
        on_the_record(),
    ));
    assert_eq!(
        held,
        Some(HeldAt {
            node: id("ledger-in"),
            address: RegisterText::new(HELD_ADDRESS).unwrap(),
            holder: Holder::Reserve {
                owner: id("reserve-wallet"),
                publisher: id("wallet-co")
            },
        })
    );
}

/// R2-1: the reader's echo of the question's `to` is never compared. Here the reader answers a movement whose own
/// destination is another address, and nothing is kept; nor where the evidence is no public record.
// verifies: REQ-CAT-23, REQ-ORD-33
#[test]
fn a_movement_to_another_address_or_a_statement_keeps_no_holder() {
    let elsewhere = "0x00000000000000000000000000000000000b0b00";
    assert_eq!(
        held_of(&into_a_held_node(reserve_held, elsewhere, on_the_record())),
        None,
        "a movement tied to another address"
    );
    assert_eq!(
        held_of(&into_a_held_node(
            reserve_held,
            HELD_ADDRESS,
            json!([piece(3, "book-w", "reserve-bank-co")])
        )),
        None,
        "the provider's statement alone"
    );
}

/// A node held by neither list keeps nothing: the held is written only where a registered account is compared (C1).
// verifies: REQ-CAT-23
#[test]
fn a_segment_into_a_node_with_no_holding_account_keeps_no_holder() {
    assert_eq!(
        held_of(&into_a_held_node(|_| {}, HELD_ADDRESS, on_the_record())),
        None
    );
}

/// B1: the reviewer's scenario at closing. A node moved into the reserve register at an address its owner never
/// declares (or declares for another node) is not a holding in force: the segment into it keeps no holder, so no
/// `Reserve` is ever written for value the reserve doesn't have.
// verifies: REQ-CAT-23, REQ-CAT-6
#[test]
fn a_reserve_entry_its_owner_does_not_declare_keeps_no_holder() {
    for declared in [
        &[][..],
        &[("elsewhere", HELD_ADDRESS, "COP")][..],
        &[(
            "ledger-in",
            "0x00000000000000000000000000000000000b0b00",
            "COP",
        )][..],
        &[("ledger-in", HELD_ADDRESS, "EURC")][..],
    ] {
        assert_eq!(
            held_of(&into_a_node_declared(
                reserve_held,
                declared,
                HELD_ADDRESS,
                on_the_record()
            )),
            None,
            "{declared:?}"
        );
    }
    // Declared exactly, it keeps the reserve as holder.
    assert!(
        held_of(&into_a_node_declared(
            reserve_held,
            &[("ledger-in", HELD_ADDRESS, "COP")],
            HELD_ADDRESS,
            on_the_record()
        ))
        .is_some()
    );
}

/// One movement into the node, claimed by two orders' withdrawals: it backs the first alone (one movement evidences
/// one segment), so the second is graded on its provider's word and keeps no holder, however the destination reads
/// (`REQ-ORD-38`, `REQ-CAT-23`). The first keeps the reserve as holder.
// verifies: REQ-CAT-23, REQ-ORD-38
#[test]
fn a_movement_another_order_took_backs_no_holder_for_the_second() {
    let route = route(None);
    let mut catalogue = Catalogue::new();
    catalogue.set_context(
        snapshot_support::deployment(),
        rutent_contracts::provider_role::VERSION,
    );
    catalogue.add_public_node("polygon").unwrap();
    join_declaring(
        &mut catalogue,
        0,
        ("reserve-bank-co", "bank-co", 1, &[]),
        &[],
    );
    join_declaring(
        &mut catalogue,
        1,
        ("exchange-a", "exchange-co", 3, &[]),
        &[],
    );
    join_declaring(
        &mut catalogue,
        2,
        ("reserve-wallet", "wallet-co", 1, &[]),
        &[("ledger-in", HELD_ADDRESS, "COP")],
    );
    catalogue.add_public_node("ledger-in").unwrap();
    reserve_held(&mut catalogue);
    let mut nets = Networks::default();
    for tx in ["tx-w1", "tx-w2"] {
        nets.moved("co-ach", tx, "ach-77", "bank-side", "COP", W.0);
        nets.moved("ledger-in", tx, "in-77", HELD_ADDRESS, "COP", W.1);
    }
    let books = Kept::default();
    let log = Log::default();
    let mut closing = Closing::new();
    let held: Vec<_> = [("ord-1", "tx-w1"), ("ord-2", "tx-w2")]
        .into_iter()
        .map(|(order, tx)| {
            let part = Part::new(
                order,
                &route,
                end("polygon", "acct-9", ("USDC", 6), D.1),
                &log,
            );
            let bytes = withdrawal(tx, on_the_record());
            held_of(&named(
                &settles(part.grade(
                    &mut grading(&catalogue, &nets, &books, &mut closing),
                    0,
                    "reserve-bank-co",
                    tx,
                    &bytes,
                    W.1,
                ))
                .1,
            ))
        })
        .collect();
    assert!(
        matches!(
            held[0].as_ref().map(|h| &h.holder),
            Some(rutent_contracts::core_internal::Holder::Reserve { .. })
        ),
        "{held:?}"
    );
    assert_eq!(held[1], None, "the second order's segment keeps no holder");
}

/// The real reader adapter's rule on a stand-in's records (`closing::readers`, `T-031-09`): a question no reader
/// can match by, with no reported transaction and not both addresses, is never asked. As a reader does with a reported
/// transaction, it looks in that one only: the stand-in's movement is the one `HASH` made, and no other report finds
/// it. Everything else is the stand-in's. It keeps each question Core put to it.
struct AsTheAdapter<'a>(&'a Networks, RefCell<Vec<Matching>>);

impl PublicRecords for AsTheAdapter<'_> {
    fn rules(&self, network: &str) -> Result<Option<NetworkRules>, Unreadable> {
        self.0.rules(network)
    }

    fn status(&self, network: &str, id: &MovementId) -> Result<Status, Unreadable> {
        self.0.status(network, id)
    }

    fn movement(&self, network: &str, matching: &Matching) -> Result<Option<Moved>, Unreadable> {
        self.1.borrow_mut().push(matching.clone());
        if matching.asked().is_none() || matching.reported != Some(transaction_of(HASH)) {
            return Ok(None);
        }
        self.0.movement(network, matching)
    }

    fn spelling(&self, network: &str, asset: &str) -> Result<Option<Id>, Unreadable> {
        self.0.spelling(network, asset)
    }
}

/// The public transaction a result made by [`naming_its_public_transaction`] reports under `hash`.
fn transaction_of(hash: &str) -> rutent_contracts::provider_role::PublicTransaction {
    rutent_contracts::provider_role::PublicTransaction {
        hash: hash.to_owned(),
        log_position: Some(0),
    }
}

/// A route from `co-ach` through `polygon`, whose holding account the operator registered, to the private rail
/// `bank-rail`: a withdrawal at `reserve-x`, then the part's final deposit at `reserve-wallet`, which declares the rail
/// private and evidence of `grade`, takes 1000 from `polygon` and delivers 990, its charge 10.
fn into_a_private_rail(grade: u8) -> (Vec<Operation>, Catalogue) {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    let route = route(Some(json!([
        { "kind": "withdrawal", "provider": "reserve-x", "from": { "node": { "network": "co-ach" }, "asset": usdc },
          "to": { "node": "polygon", "asset": usdc }, "amount_in": "1000", "fee": { "asset": "USDC", "amount": "0" },
          "amount_out": "1000", "figures": ["f-1"] },
        { "kind": "deposit", "provider": "reserve-wallet", "from": { "node": "polygon", "asset": usdc },
          "to": { "node": { "network": "bank-rail" }, "asset": usdc }, "amount_in": "1000",
          "fee": { "asset": "USDC", "amount": "10" }, "amount_out": "990", "figures": ["f-2"] },
    ])));
    let mut catalogue = catalogue(&[
        ("reserve-x", "x-co", 3, &[]),
        ("reserve-wallet", "wallet-co", grade, &["bank-rail"]),
    ]);
    catalogue.publish_operator_module("wallet-module").unwrap();
    catalogue
        .register_public_holding("polygon", "wallet-module", HOLDING)
        .unwrap();
    (route, catalogue)
}

/// The operator's grade 1 floor on `deposit`'s tuple.
fn set_a_grade_one_floor(catalogue: &mut Catalogue, deposit: &Operation) {
    catalogue.set_evidence_floor(
        rutent_prov::catalogue::TupleKey {
            category: Category::Reserve,
            origin: rutent_prov::catalogue::Endpoint::from(&deposit.from.node),
            destination: rutent_prov::catalogue::Endpoint::from(&deposit.to.node),
            asset: deposit.from.asset.id.clone(),
            to_asset: None,
        },
        EvidenceGrade::PublicRecord,
    );
}

/// Grades `route`'s two segments through [`AsTheAdapter`], the deposit's result reporting `reported` as its public
/// transaction, with its movement on `polygon` made by `HASH`: what the deposit's grading answers, and the question
/// Core asked for its movement.
fn grade_into_the_rail(
    route: &[Operation],
    catalogue: &Catalogue,
    reported: Option<&str>,
) -> (Graded, Matching) {
    let mut nets = Networks::default();
    nets.moved("co-ach", "tx-w", "ach-9", "polygon-holding", "USDC", "1000");
    nets.moved("polygon", "tx-d", "poly-9", "bank-rail-in", "USDC", "1000");
    let books = Kept::default();
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        route,
        end("bank-rail", "acct-9", ("USDC", 6), "990"),
        &log,
    );
    let mut closing = Closing::new();
    let bytes = |kind, provider, tx, amount_out, fee| {
        result(
            kind,
            provider,
            tx,
            ("1000", amount_out),
            ("USDC", fee),
            json!([piece(3, "book", provider)]),
        )
    };
    // The withdrawal before it settles on the stand-in's records: only the deposit is the case.
    settles(part.grade(
        &mut grading(catalogue, &nets, &books, &mut closing),
        0,
        "reserve-x",
        "tx-w",
        &bytes("withdrawal", "reserve-x", "tx-w", "1000", "0"),
        "1000",
    ));
    let deposit = bytes("deposit", "reserve-wallet", "tx-d", "990", "10");
    let deposit = match reported {
        Some(hash) => naming_its_public_transaction("reserve-wallet", &deposit, hash),
        None => deposit,
    };
    let adapter = AsTheAdapter(&nets, RefCell::default());
    let graded = part.grade(
        &mut Evidenced {
            catalogue,
            records: rutent_core_orch::closing::Public::stand_in(&adapter),
            books: &books,
            closing: &mut closing,
        },
        1,
        "reserve-wallet",
        "tx-d",
        &deposit,
        "990",
    );
    let matching = adapter
        .1
        .borrow()
        .iter()
        .find(|m| m.transaction.as_str() == "tx-d")
        .cloned()
        .expect("the deposit's movement looked for");
    (graded, matching)
}

/// A part's final deposit into a rail declared private closes only on the public movement into the rail, and the
/// reader adapter asks for that movement only by the transaction the reserve reported. The deposit names no
/// destination address: it is matched at its public source side, by the holding account it leaves and the reported
/// transaction, for what entered there, its charge included. A result that reports no transaction leaves one address
/// alone, no question a reader can match by, and one that reports another transaction finds no movement: either way its
/// part waits, with no public record, whatever the network shows. The same deposit reporting the movement's transaction
/// closes on the movement into the rail.
// verifies: REQ-ORD-33, REQ-ORD-41
#[test]
fn final_deposit_into_a_private_rail_closes_only_on_the_transaction_it_reported() {
    const OTHER: &str = "0x9999999999999999999999999999999999999999999999999999999999999999";
    for reported in [None, Some(OTHER), Some(HASH)] {
        let (route, catalogue) = into_a_private_rail(3);
        let (graded, matching) = grade_into_the_rail(&route, &catalogue, reported);
        assert_eq!(matching.to, None, "no destination into a private rail");
        assert_eq!(
            matching.from,
            Some(id(HOLDING)),
            "the holding account it leaves"
        );
        assert_eq!(matching.asset, id("USDC"));
        assert_eq!(
            matching.amount,
            Amount::new("1000").unwrap(),
            "what entered, not the 990 that arrives"
        );
        assert_eq!(matching.reported, reported.map(transaction_of));
        assert_eq!(
            matching.asked().is_some(),
            reported.is_some(),
            "a question only with a reported transaction"
        );
        if reported == Some(HASH) {
            let (_, d) = settles(graded);
            assert_eq!(
                named(&d)[0],
                (
                    "ev-ord-1-1".into(),
                    "p1-s2".into(),
                    EvidenceGrade::PublicRecord,
                    "polygon".into(),
                    moved("polygon", "poly-9", Some("bank-rail"))
                )
            );
        } else {
            assert!(
                matches!(graded, Graded::Waits(Short::NoPublicRecord(_))),
                "{reported:?}: {graded:?}"
            );
        }
    }
}

/// The evidence floor for a deposit into a private rail: with a floor of grade 1 on its tuple, only a reserve that
/// declares grade 1 is routed through, and one that declares its own statement (grade 2, 3 or 4) is below it and
/// refused. The admitted deposit, under that floor, closes on the public movement into the rail, a grade 1 record, with
/// its own statement recorded beside it at the grade its pieces earn; with its statement alone it closes nothing.
// verifies: REQ-ORD-39, REQ-ORD-41
#[test]
fn a_deposit_into_a_private_rail_meets_a_grade_one_floor_only_on_its_public_movement() {
    for (declared, admitted) in [
        (1, Ok(())),
        (2, Err(Unadmitted::BelowEvidenceFloor)),
        (3, Err(Unadmitted::BelowEvidenceFloor)),
        (4, Err(Unadmitted::BelowEvidenceFloor)),
    ] {
        let (route, mut catalogue) = into_a_private_rail(declared);
        // No floor on its tuple: never routed through, whatever it declares.
        assert_eq!(
            admits(&catalogue, &route[1], true),
            Err(Unadmitted::BelowEvidenceFloor),
            "declared {declared}, no floor"
        );
        set_a_grade_one_floor(&mut catalogue, &route[1]);
        assert_eq!(
            admits(&catalogue, &route[1], true),
            admitted,
            "declared {declared}"
        );
    }

    // The admitted one, closed under the floor it was admitted by.
    let (route, mut catalogue) = into_a_private_rail(1);
    set_a_grade_one_floor(&mut catalogue, &route[1]);
    assert_eq!(admits(&catalogue, &route[1], true), Ok(()));

    let (graded, _) = grade_into_the_rail(&route, &catalogue, Some(HASH));
    let (_, d) = settles(graded);
    let grades: Vec<EvidenceGrade> = named(&d).into_iter().map(|(_, _, g, _, _)| g).collect();
    assert_eq!(
        grades,
        [EvidenceGrade::PublicRecord, EvidenceGrade::SignedByProvider]
    );

    // The same deposit with its own statement alone, below the floor: it closes nothing.
    let (graded, _) = grade_into_the_rail(&route, &catalogue, None);
    assert!(
        matches!(graded, Graded::Waits(Short::NoPublicRecord(_))),
        "{graded:?}"
    );
}

// ---- One movement, one segment, and the close of a final deposit into a private rail ----

/// Accounts that are neither the node's holding account nor any route's destination.
const OTHER: &str = "0x00000000000000000000000000000000000000ff";
const ELSEWHERE: &str = "0x00000000000000000000000000000000000000ee";

/// One token transfer inside a transaction, as a chain records it.
struct Transfer {
    index: u32,
    from: &'static str,
    to: &'static str,
    amount: &'static str,
}

fn sent(index: u32, from: &'static str, to: &'static str) -> Transfer {
    Transfer {
        index,
        from,
        to,
        amount: "1000",
    }
}

/// `Networks`, its `movement_of` answered by the EVM reader's rule for a reported transaction: the transfers of that
/// transaction of the asset, to and from the addresses the question names where it names them, of at least the amount,
/// at the reported log position where there is one; several are ambiguous.
struct ByReport {
    nets: Networks,
    /// The transfers of the one transaction `HASH` on `polygon`.
    transfers: Vec<Transfer>,
    /// The transaction's receipt isn't there yet: as the reader answers then, no movement.
    unread: Cell<bool>,
    /// The read fails outright.
    failing: Cell<bool>,
}

impl ByReport {
    fn new(transfers: Vec<Transfer>) -> Self {
        let mut nets = Networks::default();
        nets.served("polygon");
        for t in &transfers {
            let movement = format!("{HASH}:{}", t.index);
            nets.moved("polygon", &movement, &movement, t.to, "USDC", t.amount);
        }
        ByReport {
            nets,
            transfers,
            unread: Cell::new(false),
            failing: Cell::new(false),
        }
    }
}

impl PublicRecords for ByReport {
    fn rules(&self, network: &str) -> Result<Option<NetworkRules>, Unreadable> {
        self.nets.rules(network)
    }

    fn status(&self, network: &str, movement: &MovementId) -> Result<Status, Unreadable> {
        self.nets.status(network, movement)
    }

    fn movement(&self, network: &str, matching: &Matching) -> Result<Option<Moved>, Unreadable> {
        self.nets
            .asked
            .borrow_mut()
            .push((network.to_owned(), matching.clone()));
        let (Some(_), Some(reported), "polygon") =
            (matching.asked(), matching.reported.as_ref(), network)
        else {
            return Ok(None);
        };
        if self.failing.get() {
            return Err(Unreadable::Unreachable);
        }
        if self.unread.get() {
            return Ok(None);
        }
        let found: Vec<&Transfer> = self
            .transfers
            .iter()
            .filter(|t| {
                reported.hash == HASH
                    && reported.log_position.is_none_or(|p| p == t.index)
                    && matching.to.as_ref().is_none_or(|to| to.as_str() == t.to)
                    && matching
                        .from
                        .as_ref()
                        .is_none_or(|from| from.as_str() == t.from)
                    && t.amount.parse::<u128>().unwrap()
                        >= matching.amount.as_str().parse::<u128>().unwrap()
            })
            .collect();
        if found.len() > 1 {
            return Err(Unreadable::Ambiguous(rutent_contracts::reader::Ambiguous {
                candidates: found
                    .iter()
                    .map(|t| id(&format!("{HASH}:{}", t.index)))
                    .collect(),
                more: false,
            }));
        }
        Ok(found.first().map(|t| Moved {
            id: MovementId::new(format!("{HASH}:{}", t.index)).unwrap(),
            destination: t.to.to_owned(),
            read_by: read_by(network),
        }))
    }

    fn spelling(&self, network: &str, asset: &str) -> Result<Option<Id>, Unreadable> {
        self.nets.spelling(network, asset)
    }
}

/// `co-ach` into the public `polygon`, then a final deposit from it into `to`.
fn through_polygon_into(to: &str) -> Vec<Operation> {
    let usdc = json!({ "id": "USDC", "decimals": 6 });
    route(Some(json!([
        { "kind": "withdrawal", "provider": "reserve-x", "from": { "node": { "network": "co-ach" }, "asset": usdc },
          "to": { "node": "polygon", "asset": usdc }, "amount_in": "1000", "fee": { "asset": "USDC", "amount": "0" },
          "amount_out": "1000", "figures": ["f-1"] },
        { "kind": "deposit", "provider": "reserve-wallet", "from": { "node": "polygon", "asset": usdc },
          "to": { "node": { "network": to }, "asset": usdc }, "amount_in": "1000",
          "fee": { "asset": "USDC", "amount": "0" }, "amount_out": "1000", "figures": ["f-2"] },
    ])))
}

/// `polygon` public, `bank-rail` private, and `polygon`'s holding account at `HOLDING` where `held`.
fn private_rail_world(held: bool) -> Catalogue {
    let mut catalogue = catalogue(&[
        ("reserve-x", "x-co", 3, &[]),
        ("reserve-wallet", "wallet-co", 3, &["bank-rail"]),
    ]);
    if held {
        catalogue.publish_operator_module("wallet-module").unwrap();
        catalogue
            .register_public_holding("polygon", "wallet-module", HOLDING)
            .unwrap();
    }
    catalogue
}

/// A succeeded result of `kind` for `transaction`, moving 1000, naming the public transaction `HASH` at `position`.
fn reporting(kind: &str, maker: &str, transaction: &str, position: Option<u32>) -> Vec<u8> {
    let plain = result(
        kind,
        maker,
        transaction,
        ("1000", "1000"),
        ("USDC", "0"),
        json!([piece(3, "book", maker)]),
    );
    let mut value: Value = serde_json::from_slice(&plain).unwrap();
    value["statement"]["outcome"]["public_transaction"] = match position {
        Some(position) => json!({ "hash": HASH, "log_position": position }),
        None => json!({ "hash": HASH }),
    };
    let envelope = snapshot_support::envelope(
        &snapshot_support::deployment(),
        RESULT_SHAPE,
        maker,
        2_000,
        value["statement"].clone(),
    );
    snapshot_support::sign(envelope, &snapshot_support::statements_key(maker, 1))
}

/// Grades the segment at `place` of `part` on `chain`, its result naming `HASH` at `position`.
fn grade_reporting(
    part: &Part<'_>,
    place: usize,
    position: Option<u32>,
    catalogue: &Catalogue,
    chain: &ByReport,
    closing: &mut Closing,
) -> (Graded, Result<(), String>) {
    let books = Kept::default();
    let mut ev = Evidenced {
        catalogue,
        records: rutent_core_orch::closing::Public::stand_in(chain),
        books: &books,
        closing,
    };
    let (kind, provider) = [("withdrawal", "reserve-x"), ("deposit", "reserve-wallet")][place];
    let tx = format!("tx-{place}-{}", part.part);
    let bytes = reporting(kind, provider, &tx, position);
    part.try_grade(&mut ev, place, provider, &tx, &bytes, "1000")
}

/// The part's withdrawal, settled on its reserve's statement with no public transaction, then its deposit graded.
fn deposit_after_withdrawal(
    part: &Part<'_>,
    position: Option<u32>,
    catalogue: &Catalogue,
    chain: &ByReport,
    closing: &mut Closing,
) -> (Graded, Result<(), String>) {
    let books = Kept::default();
    if !part.settled.borrow().contains(&0) {
        let mut ev = Evidenced {
            catalogue,
            records: rutent_core_orch::closing::Public::stand_in(chain),
            books: &books,
            closing,
        };
        part.settle_before(&mut ev, 1);
    }
    grade_reporting(part, 1, position, catalogue, chain, closing)
}

/// The deposit was graded and still waits, for this reason.
macro_rules! assert_waits {
    ($graded:expr, $why:pat) => {{
        let (graded, _) = $graded;
        assert!(matches!(graded, Graded::Waits($why)), "{graded:?}");
    }};
}

fn closed(graded: &(Graded, Result<(), String>)) -> bool {
    matches!(graded.0, Graded::Settles { .. }) && graded.1.is_ok()
}

/// Two parts of one order, their final deposits into `first_to` and `second_to`.
fn two_parts<'a>(
    first: &'a [Operation],
    second: &'a [Operation],
    (first_to, second_to): (&str, &str),
    log: &'a Log,
) -> [Part<'a>; 2] {
    Part::split(
        "ord-1",
        (first, end(first_to, "acct-9", ("USDC", 6), "1000")),
        (second, end(second_to, "acct-9", ("USDC", 6), "1000")),
        log,
    )
}

/// Both parts report the one transfer out of the holding account: exactly the first graded closes on it.
fn only_the_first_part_closes(first_to: &str, second_to: &str) {
    let catalogue = private_rail_world(true);
    let chain = ByReport::new(vec![sent(0, HOLDING, "acct-9")]);
    let (first, second) = (
        through_polygon_into(first_to),
        through_polygon_into(second_to),
    );
    let log = Log::default();
    let parts = two_parts(&first, &second, (first_to, second_to), &log);
    let mut closing = Closing::new();
    let graded: Vec<_> = parts
        .iter()
        .map(|part| deposit_after_withdrawal(part, None, &catalogue, &chain, &mut closing))
        .collect();
    assert!(closed(&graded[0]), "{graded:#?}");
    assert_eq!(graded[1].0, Graded::Waits(Short::MovementShared));
}

// verifies: REQ-ORD-38
#[test]
fn one_movement_closes_one_of_two_private_rail_parts_of_an_order() {
    only_the_first_part_closes("bank-rail", "bank-rail");
}

// verifies: REQ-ORD-38
#[test]
fn a_movement_a_public_deposit_closed_on_closes_no_private_rail_part_of_the_same_order() {
    only_the_first_part_closes("polygon", "bank-rail");
}

// verifies: REQ-ORD-38
#[test]
fn a_movement_a_private_rail_part_closed_on_closes_no_other_part_of_the_same_order() {
    only_the_first_part_closes("bank-rail", "polygon");
}

// verifies: REQ-ORD-38
#[test]
fn a_final_private_deposit_takes_no_movement_an_earlier_segment_of_its_part_took() {
    let catalogue = private_rail_world(true);
    // The value arriving at the holding account, sent by that account itself, so the sender agrees.
    let chain = ByReport::new(vec![sent(0, HOLDING, HOLDING)]);
    let route = through_polygon_into("bank-rail");
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("bank-rail", "acct-9", ("USDC", 6), "1000"),
        &log,
    );
    let mut closing = Closing::new();
    let withdrawal = grade_reporting(&part, 0, None, &catalogue, &chain, &mut closing);
    assert!(closed(&withdrawal));
    assert_eq!(
        closing.evidences("polygon", &format!("{HASH}:0")),
        Some(("ord-1", "p1-s1")),
        "the withdrawal took the movement"
    );
    let deposit = grade_reporting(&part, 1, None, &catalogue, &chain, &mut closing);
    assert_eq!(deposit.0, Graded::Waits(Short::MovementShared));
}

/// The segment inside a private node still closes on the node's own pair of movements, in and out, though the movement
/// in is the withdrawal's own and the movement out the exit deposit's.
// verifies: REQ-ORD-38, REQ-ORD-33
#[test]
fn a_segment_inside_a_private_node_still_closes_on_the_movements_in_and_out() {
    let route = route(None);
    let (catalogue, mut nets, books) = fixture_world();
    nets.moved("polygon", "tx-d", "poly-55", "acct-9", "USDC", D.1);
    let log = Log::default();
    let part = Part::new(
        "ord-1",
        &route,
        end("polygon", "acct-9", ("USDC", 6), D.1),
        &log,
    );
    let mut closing = Closing::new();
    let exchange = result(
        "conversion",
        "exchange-a",
        "tx-x",
        X,
        ("COP", "199800"),
        json!([piece(3, "book-x", "exchange-a")]),
    );
    for (place, provider, tx, bytes, out) in [
        (
            0,
            "reserve-bank-co",
            "tx-w",
            withdrawal("tx-w", json!([piece(3, "book-w", "reserve-bank-co")])),
            W.1,
        ),
        (1, "exchange-a", "tx-x", exchange, X.1),
    ] {
        settles(part.grade(
            &mut grading(&catalogue, &nets, &books, &mut closing),
            place,
            provider,
            tx,
            &bytes,
            out,
        ));
    }
    let (_, whats) = settles(part.grade(
        &mut grading(&catalogue, &nets, &books, &mut closing),
        2,
        "reserve-wallet",
        "tx-d",
        &deposit("tx-d", json!([piece(1, "poly-55", "polygon")])),
        D.1,
    ));
    let pair: Vec<_> = named(&whats)
        .into_iter()
        .filter(|e| e.1 == "p1-s2")
        .map(|e| e.4)
        .collect();
    assert_eq!(
        pair,
        [
            moved("co-ach", "ach-77", Some("ledger-in")),
            moved("polygon", "poly-55", Some("ledger-in"))
        ]
    );
}

/// Two parts of equal amount, each with its own movement, both close, whichever is graded first.
// verifies: REQ-ORD-38, REQ-ORD-33
#[test]
fn two_private_rail_parts_with_their_own_movements_both_close_in_either_order() {
    for order in [[0_usize, 1], [1, 0]] {
        let catalogue = private_rail_world(true);
        let chain = ByReport::new(vec![
            sent(0, HOLDING, ELSEWHERE),
            sent(1, HOLDING, ELSEWHERE),
        ]);
        let route = through_polygon_into("bank-rail");
        let log = Log::default();
        let parts = two_parts(&route, &route, ("bank-rail", "bank-rail"), &log);
        let mut closing = Closing::new();
        for at in order {
            let position = u32::try_from(at).unwrap();
            let graded = deposit_after_withdrawal(
                &parts[at],
                Some(position),
                &catalogue,
                &chain,
                &mut closing,
            );
            assert!(closed(&graded), "{order:?}: {graded:#?}");
        }
    }
}

/// A movement another order took stays refused to a private rail's deposit.
// verifies: REQ-ORD-38
#[test]
fn a_private_rail_deposit_takes_no_movement_another_order_took() {
    let catalogue = private_rail_world(true);
    let chain = ByReport::new(vec![sent(0, HOLDING, ELSEWHERE)]);
    let route = through_polygon_into("bank-rail");
    let log = Log::default();
    let parts: Vec<Part> = ["ord-1", "ord-2"]
        .into_iter()
        .map(|order| {
            Part::new(
                order,
                &route,
                end("bank-rail", "acct-9", ("USDC", 6), "1000"),
                &log,
            )
        })
        .collect();
    let mut closing = Closing::new();
    let graded: Vec<_> = parts
        .iter()
        .map(|part| deposit_after_withdrawal(part, None, &catalogue, &chain, &mut closing))
        .collect();
    assert!(closed(&graded[0]), "{graded:#?}");
    assert_eq!(graded[1].0, Graded::Waits(Short::MovementShared));
}

/// A final deposit into a private rail's grading, with the operator's channel: graded, told it is past its time, and
/// reopened from the log, as Core does each.
struct RailDeposit {
    catalogue: Catalogue,
    chain: ByReport,
    closing: Closing,
    channel: Channel,
    ids: Counter,
}

impl RailDeposit {
    fn new(held: bool, transfers: Vec<Transfer>) -> Self {
        RailDeposit {
            catalogue: private_rail_world(held),
            chain: ByReport::new(transfers),
            closing: Closing::new(),
            channel: Channel {
                raised: Vec::new(),
                reaches: true,
            },
            ids: Counter(0),
        }
    }

    /// `part`'s withdrawal settled and its deposit graded `times`, each followed by a raise; told first that it is past
    /// its time where `overdue`.
    fn graded(
        &mut self,
        part: &Part<'_>,
        times: usize,
        overdue: bool,
    ) -> (Graded, Result<(), String>) {
        let mut graded = None;
        for _ in 0..times {
            graded = Some(deposit_after_withdrawal(
                part,
                None,
                &self.catalogue,
                &self.chain,
                &mut self.closing,
            ));
            self.tell(part.log, overdue);
        }
        graded.expect("graded at least once")
    }

    /// The raise Core makes, after telling the grading the deposit is past its time where `overdue`.
    fn tell(&mut self, log: &Log, overdue: bool) {
        let books = Kept::default();
        let mut ev = Evidenced {
            catalogue: &self.catalogue,
            records: rutent_core_orch::closing::Public::stand_in(&self.chain),
            books: &books,
            closing: &mut self.closing,
        };
        if overdue {
            ev.overdue(&id("ord-1"), &id("p1-s2"));
        }
        raise_now(&mut ev, log, &mut self.channel, &mut self.ids, 0).unwrap();
    }

    fn reopen(&mut self, log: &Log) {
        self.closing = Closing::recorded(&log.entries());
    }
}

fn rail_part<'a>(route: &'a [Operation], log: &'a Log) -> Part<'a> {
    Part::new(
        "ord-1",
        route,
        end("bank-rail", "acct-9", ("USDC", 6), "1000"),
        log,
    )
}

fn told(log: &Log) -> Vec<rutent_contracts::core_internal::Difference> {
    raises_in(log)
        .into_iter()
        .map(|(raise, _)| raise.difference)
        .collect()
}

fn not_tied(
    why: rutent_contracts::core_internal::RailNotTied,
) -> rutent_contracts::core_internal::Difference {
    rutent_contracts::core_internal::Difference::RailDepositNotTied {
        order: id("ord-1"),
        segment: id("p1-s2"),
        network: id("polygon"),
        why,
    }
}

/// With no holding account in force at the source node the deposit closes on nothing, whatever the reported
/// transaction holds, and the operator is told at once and once.
// verifies: REQ-ORD-33, REQ-ORD-39, REQ-CAT-23
#[test]
fn a_private_rail_deposit_without_a_source_account_waits_and_is_raised_at_once() {
    let (route, log) = (through_polygon_into("bank-rail"), Log::default());
    let part = rail_part(&route, &log);
    let mut deposit = RailDeposit::new(false, vec![sent(0, OTHER, ELSEWHERE)]);
    let (graded, _) = deposit.graded(&part, 2, false);
    assert_eq!(graded, Graded::Waits(Short::NoSourceAccount));
    let once = [not_tied(
        rutent_contracts::core_internal::RailNotTied::NoSourceAccount,
    )];
    assert_eq!(told(&log), once);
    deposit.reopen(&log);
    assert_waits!(deposit.graded(&part, 1, true), Short::NoSourceAccount);
    assert_eq!(told(&log), once);
}

/// A transaction not read yet answers as one holding no transfer: the deposit waits with nothing raised, and closes
/// once it is read, with nothing raised even when told it is past its time.
// verifies: REQ-ORD-33, REQ-ORD-39
#[test]
fn a_private_rail_deposit_whose_transaction_is_read_later_closes_with_no_raise() {
    let (route, log) = (through_polygon_into("bank-rail"), Log::default());
    let part = rail_part(&route, &log);
    let mut deposit = RailDeposit::new(true, vec![sent(0, HOLDING, ELSEWHERE)]);
    deposit.chain.unread.set(true);
    let (graded, _) = deposit.graded(&part, 2, false);
    assert!(
        matches!(graded, Graded::Waits(Short::NoPublicRecord(_))),
        "{graded:?}"
    );
    deposit.chain.unread.set(false);
    let graded = deposit.graded(&part, 1, false);
    assert!(closed(&graded), "{graded:?}");
    deposit.tell(&log, true);
    assert_eq!(told(&log), []);
}

/// Still not read once the deposit is past its time: the operator is told once, and no more after a restart.
// verifies: REQ-ORD-29, REQ-ORD-33, REQ-ORD-39
#[test]
fn a_private_rail_deposit_unread_past_its_time_is_raised_once_across_a_restart() {
    let (route, log) = (through_polygon_into("bank-rail"), Log::default());
    let part = rail_part(&route, &log);
    let mut deposit = RailDeposit::new(true, Vec::new());
    assert_waits!(deposit.graded(&part, 2, false), Short::NoPublicRecord(_));
    assert_eq!(told(&log), []);
    let once = [not_tied(
        rutent_contracts::core_internal::RailNotTied::NoMatchingTransfer,
    )];
    deposit.tell(&log, true);
    deposit.tell(&log, true);
    assert_eq!(told(&log), once);
    deposit.reopen(&log);
    assert_waits!(deposit.graded(&part, 1, true), Short::NoPublicRecord(_));
    assert_eq!(told(&log), once);
}

/// A read transaction with no transfer of the asset and exact amount from the source account, another sender's or a
/// larger one: the deposit waits, and past its time the operator is told once.
// verifies: REQ-ORD-33, REQ-ORD-39
#[test]
fn a_private_rail_deposit_with_no_matching_transfer_is_raised_once_past_its_time() {
    let larger = Transfer {
        amount: "1001",
        ..sent(0, HOLDING, ELSEWHERE)
    };
    for transfers in [vec![sent(0, OTHER, ELSEWHERE)], vec![larger]] {
        let (route, log) = (through_polygon_into("bank-rail"), Log::default());
        let part = rail_part(&route, &log);
        let mut deposit = RailDeposit::new(true, transfers);
        let (graded, _) = deposit.graded(&part, 2, false);
        assert!(
            matches!(graded, Graded::Waits(Short::NoPublicRecord(_))),
            "{graded:?}"
        );
        assert_eq!(told(&log), []);
        deposit.tell(&log, true);
        assert_waits!(deposit.graded(&part, 1, true), Short::NoPublicRecord(_));
        assert_eq!(
            told(&log),
            [not_tied(
                rutent_contracts::core_internal::RailNotTied::NoMatchingTransfer
            )]
        );
    }
}

/// The holding account goes out of force after a read that found no transfer: only the missing account is raised, past
/// the deposit's time too.
// verifies: REQ-ORD-33, REQ-ORD-39
#[test]
fn a_private_rail_deposit_whose_source_account_goes_out_of_force_is_raised_for_that_alone() {
    let (route, log) = (through_polygon_into("bank-rail"), Log::default());
    let part = rail_part(&route, &log);
    let mut deposit = RailDeposit::new(true, vec![sent(0, OTHER, ELSEWHERE)]);
    assert_waits!(deposit.graded(&part, 1, false), Short::NoPublicRecord(_));
    assert_eq!(told(&log), []);
    deposit.catalogue = private_rail_world(false);
    assert_waits!(deposit.graded(&part, 1, false), Short::NoSourceAccount);
    deposit.tell(&log, true);
    assert_eq!(
        told(&log),
        [not_tied(
            rutent_contracts::core_internal::RailNotTied::NoSourceAccount
        )]
    );
}

/// A read that fails outright after one that found no transfer leaves what was found: it is raised past the deposit's
/// time.
// verifies: REQ-ORD-33, REQ-ORD-39
#[test]
fn a_private_rail_deposit_whose_later_read_fails_is_still_raised_past_its_time() {
    let (route, log) = (through_polygon_into("bank-rail"), Log::default());
    let part = rail_part(&route, &log);
    let mut deposit = RailDeposit::new(true, vec![sent(0, OTHER, ELSEWHERE)]);
    assert_waits!(deposit.graded(&part, 1, false), Short::NoPublicRecord(_));
    deposit.chain.failing.set(true);
    let (graded, _) = deposit.graded(&part, 1, false);
    assert!(
        matches!(graded, Graded::Waits(Short::ReaderUnreadable { .. })),
        "{graded:?}"
    );
    deposit.tell(&log, true);
    assert_eq!(
        told(&log),
        [not_tied(
            rutent_contracts::core_internal::RailNotTied::NoMatchingTransfer
        )]
    );
}

/// Two matching transfers in the reported transaction tie none: the deposit waits and the operator is told at once.
// verifies: REQ-ORD-33, REQ-ORD-39
#[test]
fn a_private_rail_deposit_with_two_matching_transfers_waits_and_is_raised_once() {
    let (route, log) = (through_polygon_into("bank-rail"), Log::default());
    let part = rail_part(&route, &log);
    let mut deposit = RailDeposit::new(
        true,
        vec![sent(0, HOLDING, ELSEWHERE), sent(1, HOLDING, OTHER)],
    );
    let (graded, _) = deposit.graded(&part, 2, false);
    assert!(
        matches!(
            graded,
            Graded::Waits(Short::ReaderUnreadable {
                why: Unreadable::Ambiguous(_),
                ..
            })
        ),
        "{graded:?}"
    );
    deposit.tell(&log, true);
    assert!(
        matches!(
            told(&log).as_slice(),
            [rutent_contracts::core_internal::Difference::AmbiguousMovement { .. }]
        ),
        "{:?}",
        told(&log)
    );
}

/// The movement evidence `log` holds of `segment`, rewritten as evidence of `other`, naming its rail where `rail`.
fn evidence_again(log: &Log, segment: &str, other: &str, rail: Option<&str>) -> Entry {
    let mut entry = log
        .entries()
        .into_iter()
        .find_map(|(_, e)| match &e {
            Entry::Verified(VerifiedEntry {
                what:
                    What::Evidence {
                        segment: s,
                        movement: Some(_),
                        ..
                    },
                ..
            }) if s.as_str() == segment => Some(e),
            _ => None,
        })
        .expect("its movement's evidence");
    // Resting on that segment's own result.
    let result = log.push(Log::stated(
        "reserve-wallet",
        "reserve-wallet",
        "provider",
        RESULT_SHAPE,
        "ord-1",
        other,
        "tx-again",
    ));
    let Entry::Verified(VerifiedEntry {
        what:
            What::Evidence {
                evidence,
                segment: s,
                rests_on,
                movement: Some(movement),
                ..
            },
        ..
    }) = &mut entry
    else {
        unreachable!()
    };
    *evidence = id(&format!("ev-again-{other}"));
    *s = id(other);
    *rests_on = vec![result];
    movement.node = rail.map(id);
    entry
}

/// The log admits no second segment for the movement a private rail's deposit closed on, nor that deposit one another
/// segment took; a log holding such an entry from before still opens, takes what it holds and reports it.
// verifies: REQ-ORD-38
#[test]
fn the_log_admits_no_shared_private_rail_close_and_an_older_log_holding_one_opens_and_reports_it() {
    for (first_to, second_to, again_rail) in [
        ("bank-rail", "bank-rail", Some("bank-rail")),
        ("bank-rail", "polygon", None),
        ("polygon", "bank-rail", Some("bank-rail")),
    ] {
        let catalogue = private_rail_world(true);
        let chain = ByReport::new(vec![sent(0, HOLDING, "acct-9")]);
        let (first, second) = (
            through_polygon_into(first_to),
            through_polygon_into(second_to),
        );
        let log = Log::default();
        let parts = two_parts(&first, &second, (first_to, second_to), &log);
        let mut closing = Closing::new();
        for part in &parts {
            let mut ev = Evidenced {
                catalogue: &catalogue,
                records: rutent_core_orch::closing::Public::stand_in(&chain),
                books: &Kept::default(),
                closing: &mut closing,
            };
            part.settle_before(&mut ev, 1);
        }
        assert!(closed(&grade_reporting(
            &parts[0],
            1,
            None,
            &catalogue,
            &chain,
            &mut closing
        )));
        assert!(
            Closing::recorded(&log.entries())
                .shared_rail_closes()
                .is_empty()
        );

        let again = evidence_again(&log, "p1-s2", "p2-s2", again_rail);
        assert_eq!(
            log.admit(again.clone()).unwrap_err(),
            "one public movement evidences one segment of one order: another relied on it already",
            "{first_to} then {second_to}"
        );
        // As a log written before the rule holds it.
        log.push(again);
        let reopened = Closing::recorded(&log.entries());
        let shared = reopened.shared_rail_closes();
        assert_eq!(shared.len(), 1, "{shared:?}");
        assert_eq!(shared[0].segments, ["p1-s2", "p2-s2"]);
        assert!(shared[0].line().contains("ALERT") && shared[0].line().contains("order=ord-1"));
        assert!(reopened.relied_on("polygon", &format!("{HASH}:0")));
    }
}
