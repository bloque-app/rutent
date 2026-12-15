//! Core's own answers fail closed, and the deployment is asked only what is its own (`T-020-55`).

use super::*;
use crate::parties::Scope;
use crate::roles::NO_USER_WITHDRAWAL;
use crate::roles::Permission;
use rutent_contracts::core_internal::{ActorKind, Role, ShowingNamed};

fn id(text: &str) -> Id {
    Id::new(text).expect("an identifier")
}

fn digest(byte: char) -> Digest {
    serde_json::from_value(serde_json::json!({
        "algorithm": "sha-256",
        "value": byte.to_string().repeat(64),
    }))
    .expect("a digest")
}

/// A log that holds nothing, or can't be read.
#[derive(Clone)]
struct Log(Option<Vec<(Receipt, Entry)>>);

impl LogEntries for Log {
    fn read<T>(&mut self, read: impl FnOnce(&[(Receipt, Entry)]) -> T) -> Result<T, ReadFailure> {
        self.0.as_deref().map(read).ok_or(ReadFailure::Unavailable)
    }
}

/// A key register that accepted nothing, or one that accepted `bank-co`'s advertisement under `commitment`, or one that
/// can't be read.
#[derive(Clone)]
enum Store {
    Accepted(Option<Digest>),
    Unreadable,
}

/// The test's readable register that accepted nothing.
#[allow(non_snake_case)]
fn Store(readable: bool) -> Store {
    if readable {
        Store::Accepted(None)
    } else {
        Store::Unreadable
    }
}

impl AcceptedAdvertisements for Store {
    fn accepted(&mut self, provider: &Id) -> Result<Option<AcceptedAdvertisement>, ReadFailure> {
        match self {
            Store::Unreadable => Err(ReadFailure::Unavailable),
            Store::Accepted(None) => Ok(None),
            Store::Accepted(Some(commitment)) => {
                Ok(
                    (provider.as_str() == "bank-co").then(|| AcceptedAdvertisement {
                        commitment: commitment.clone(),
                        declaration: Some(ReserveDeclaration {
                            can_require_user_initiated_withdrawal: false,
                            starts_routes_on_automatic_deposits: true,
                            maker: "bank-co".to_owned(),
                            declared_in_version: "1.0.0".to_owned(),
                            answers_hold_requests: None,
                            holding_accounts: None,
                        }),
                    }),
                )
            }
        }
    }
}

/// A deployment that says yes to whatever it is asked, and keeps what it was asked.
#[derive(Clone, Default)]
struct YesToAll(Rc<RefCell<Vec<Source>>>);

impl DeploymentRegisters for YesToAll {
    fn registered(&mut self, asked: &Registered<'_>) -> Reply<Said> {
        self.0.borrow_mut().push(asked.source().clone());
        Reply::Given(Said::Yes)
    }
}

/// Every source of Core's own, each once.
fn cores() -> Vec<Source> {
    vec![
        Source::Requester(id("ord-1")),
        Source::OrderOrigin(id("ord-1")),
        Source::OrderParties(id("ord-1")),
        Source::SegmentOrder(id("seg-1")),
        Source::SegmentProvider {
            order: id("ord-1"),
            segment: id("seg-1"),
        },
        Source::Statement(digest('a')),
        Source::Showing {
            order: id("ord-1"),
            segment: id("seg-1"),
            showing: ShowingNamed {
                transaction: id("tx-1"),
                commitment: digest('b'),
            },
            decided_at: Timestamp::new("2026-01-01T00:00:00Z").expect("a time"),
        },
        Source::RefusedUnmoved {
            order: id("ord-1"),
            decided_at: Timestamp::new("2026-01-01T00:00:00Z").expect("a time"),
        },
        Source::Declarations(id("bank-co")),
        Source::Kept(digest('c')),
        Source::KeptAbout(digest('d')),
    ]
}

/// Every source of the deployment's, each once.
fn deployments() -> Vec<Source> {
    vec![
        Source::ActsFor {
            acts: id("user-1"),
            party: id("cust-1"),
            kind: ActorKind::Person,
            role: Role::Customer,
        },
        Source::AgentScope {
            party: id("cust-1"),
            scope: Scope::CheckRead,
        },
        Source::Permissions {
            party: id("operator"),
            permission: Permission::ReadOrderState,
        },
        Source::Account(id("acct-1")),
        Source::Holder {
            account: id("acct-1"),
            holder: id("cust-1"),
        },
        Source::Reaches {
            from: id("user-1"),
            to: id("cust-1"),
        },
        Source::MeetsBelowOperator {
            from: id("user-1"),
            with: id("user-2"),
        },
        Source::OfOperator,
        Source::Verifier(id("verifier")),
        Source::Provider(id("bank-co")),
        Source::Consent {
            person: id("person-1"),
            consent: digest('e'),
        },
        Source::HoldingAccount {
            node: "ledger-in".to_owned(),
        },
    ]
}

fn need(from: Source) -> Need {
    Need {
        input: id("cust-1"),
        from,
    }
}

/// The deployment answers every source of its own, as it is, and never one of Core's: a deployment saying yes to
/// everything moves none of Core's answers, which an empty log and store leave as no or nothing, never yes.
// verifies: REQ-AUZ-5
#[test]
fn the_deployment_is_asked_only_its_own_registers() {
    let asked = YesToAll::default();
    let mut sources = CoreSources::new(Log(Some(Vec::new())), Store(true), asked.clone());
    for source in cores() {
        assert!(!is_the_deployments(&source), "{source:?}");
        let answer = sources.supply(&need(source.clone()));
        assert!(
            matches!(answer, Reply::Missing | Reply::Given(Said::No)),
            "{source:?}: {answer:?}"
        );
    }
    assert!(asked.0.borrow().is_empty(), "{:?}", asked.0.borrow());
    for source in deployments() {
        assert!(is_the_deployments(&source), "{source:?}");
        assert_eq!(sources.supply(&need(source)), Reply::Given(Said::Yes));
    }
    assert_eq!(*asked.0.borrow(), deployments());
    assert_eq!(sources.order_record(&id("ord-1")), Reply::Missing);
    // A reserve the log's key register accepted no advertisement of declares nothing, whatever is asked of it.
    assert_eq!(
        sources.supply(&Need {
            input: id(NO_USER_WITHDRAWAL),
            from: Source::Declarations(id("bank-co")),
        }),
        Reply::Missing
    );
}

/// A log or a store that can't be read leaves each of Core's answers not known, never yes; an order register held
/// elsewhere at the moment does too.
// verifies: REQ-AUZ-5
#[test]
fn an_unreadable_log_or_store_gives_not_known() {
    let mut blind = CoreSources::new(Log(None), Store(true), YesToAll::default());
    for source in cores() {
        assert_eq!(
            blind.supply(&need(source.clone())),
            Reply::Unreachable,
            "{source:?}"
        );
    }
    assert_eq!(blind.order_record(&id("ord-1")), Reply::Unreachable);

    // A key register that can't be read leaves the declarations not known.
    let mut unregistered =
        CoreSources::new(Log(Some(Vec::new())), Store(false), YesToAll::default());
    assert_eq!(
        unregistered.supply(&need(Source::Declarations(id("bank-co")))),
        Reply::Unreachable
    );
    // An advertisement the register accepted, whose stated entry the log doesn't hold, declares nothing.
    let mut unlogged = CoreSources::new(
        Log(Some(Vec::new())),
        Store::Accepted(Some(digest('f'))),
        YesToAll::default(),
    );
    assert_eq!(
        unlogged.supply(&Need {
            input: id(NO_USER_WITHDRAWAL),
            from: Source::Declarations(id("bank-co")),
        }),
        Reply::Missing
    );

    let sources = CoreSources::new(Log(Some(Vec::new())), Store(true), YesToAll::default());
    let opened = sources.opened_orders();
    let parties = Parties {
        requester: id("cust-1"),
        beneficiary: id("cust-1"),
        settlement_account_at: None,
        payer: id("cust-1"),
    };
    opened.opened(&id("ord-1"), &parties, &id("bank-co"));
    let mut sources = sources;
    assert_eq!(
        sources.supply(&need(Source::Requester(id("ord-1")))),
        Reply::Given(Said::Yes)
    );
    {
        let _held = opened.0.borrow_mut();
        assert_eq!(
            sources.supply(&need(Source::Requester(id("ord-1")))),
            Reply::Unreachable
        );
        assert_eq!(sources.order_record(&id("ord-1")), Reply::Unreachable);
    }
    opened.withdrawn(&id("ord-1"));
    assert_eq!(
        sources.supply(&need(Source::Requester(id("ord-1")))),
        Reply::Missing
    );
}

/// The stated entry under `commitment`, attributed to `who` as verified, or only claimed by it.
fn stated(index: u64, commitment: &Digest, who: &str, verified: bool) -> (Receipt, Entry) {
    let maker = serde_json::json!({"party": who, "acts": format!("{who}-signer"), "role": "provider", "kind": "component"});
    let attribution = if verified {
        serde_json::json!({"signature": "verified", "who": maker})
    } else {
        serde_json::json!({"signature": "unverified", "claimed_by": maker})
    };
    let entry: Entry = serde_json::from_value(serde_json::json!({
        "kind": "stated",
        "attribution": attribution,
        "what": {"statement": "urn:rutent:provider-role:result"},
        "when": {"at": "2026-01-01T00:00:00Z", "source": "party_stated"},
        "received_at": "2026-01-01T00:00:01Z",
        "outcome": {"status": "stated"},
        "signed_with": {"scheme": "ed25519", "key": "PT4_QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1w"},
        "commitment": commitment,
    }))
    .expect("a stated entry");
    let receipt: Receipt = serde_json::from_value(serde_json::json!({
        "log": "log-1",
        "index": index,
        "entry": {"algorithm": "sha-256", "value": format!("{index:064x}")},
    }))
    .expect("a receipt");
    (receipt, entry)
}

/// `Statement` names only a verified entry's maker, never an unverified one's claim (`T-020-49`, the milestone
/// reviewer's check of `T-020-55`): a statement whose only entry is unverified has no maker Core vouches for, so its
/// claimed maker is a missing input, not a yes; where a verified entry names the commitment too, its maker is the one
/// answered, whichever came first.
// verifies: REQ-AUD-5
#[test]
fn statement_answer_names_only_a_verified_entrys_maker() {
    let ask = |entries: Vec<(Receipt, Entry)>, party: &str| {
        let mut sources = CoreSources::new(Log(Some(entries)), Store(true), YesToAll::default());
        sources.supply(&Need {
            input: id(party),
            from: Source::Statement(digest('a')),
        })
    };
    let claimed = vec![stated(0, &digest('a'), "forger-co", false)];
    assert_eq!(ask(claimed.clone(), "forger-co"), Reply::Missing);
    let both = vec![
        stated(0, &digest('a'), "forger-co", false),
        stated(1, &digest('a'), "bank-co", true),
    ];
    assert_eq!(ask(both.clone(), "forger-co"), Reply::Given(Said::No));
    assert_eq!(ask(both, "bank-co"), Reply::Given(Said::Yes));
    assert_eq!(
        ask(vec![stated(0, &digest('a'), "bank-co", true)], "bank-co"),
        Reply::Given(Said::Yes)
    );
}

/// Every answer about an order reads its record in one precedence (`T-020-49`, the milestone reviewer's check of
/// `T-020-55`): the filing's hand-over, then `order_opened`, then the acceptance. Where an order's hand-over and the log's
/// acceptance name different parties, its requester and its parties are answered from the same record, the hand-over's.
// verifies: REQ-AUZ-5
#[test]
fn order_parties_read_the_one_precedence() {
    let accepted: Entry = serde_json::from_str(include_str!(
        "../../../../contracts/core-internal/fixtures/valid/verified-entry-of-an-acceptance-given-on-a-deposit.json"
    ))
    .expect("an acceptance");
    let receipt: Receipt = serde_json::from_value(serde_json::json!({
        "log": "log-1", "index": 0, "entry": {"algorithm": "sha-256", "value": "0".repeat(64)},
    }))
    .expect("a receipt");
    let sources = CoreSources::new(
        Log(Some(vec![(receipt, accepted)])),
        Store(true),
        YesToAll::default(),
    );
    let order = id("ord-23");
    let mut sources = sources;
    let ask = |sources: &mut CoreSources<Log, Store, YesToAll>, from: Source, who: &str| {
        sources.supply(&Need {
            input: id(who),
            from,
        })
    };
    assert_eq!(
        ask(&mut sources, Source::OrderParties(order.clone()), "cust-4"),
        Reply::Given(Said::Yes)
    );
    let handed = Parties {
        requester: id("cust-9"),
        beneficiary: id("cust-9"),
        settlement_account_at: None,
        payer: id("cust-9"),
    };
    sources
        .opened_orders()
        .opened(&order, &handed, &id("bank-co"));
    for from in [
        Source::Requester(order.clone()),
        Source::OrderParties(order.clone()),
    ] {
        assert_eq!(
            ask(&mut sources, from.clone(), "cust-9"),
            Reply::Given(Said::Yes),
            "{from:?}"
        );
        assert_eq!(
            ask(&mut sources, from.clone(), "cust-4"),
            Reply::Given(Said::No),
            "{from:?}"
        );
    }
}

/// What the log holds of an order Core may end for want of a route is read from the log alone (`REQ-ORD-12`, `REQ-ORD-4`,
/// `REQ-ORD-1`): the answer is yes only where an `order_refusal` of the order is logged, its first older than the wait
/// at the time the end is decided, and no `move_value` effect of the order was ever logged, answered or not. Each
/// condition missing in turn is a no, and a log that can't be read is not known.
// verifies: REQ-ORD-12, REQ-ORD-1
#[test]
fn an_order_refused_and_unmoved_past_its_wait_is_read_from_the_log_alone() {
    use rutent_contracts::core_internal::{
        Actor, OrderRefusalClass, Outcome, TimeSource, VerifiedEntry, VerifiedKind, When,
    };
    let at =
        |minutes: u32| Timestamp::new(format!("2026-01-01T00:{minutes:02}:00Z")).expect("a time");
    let core: Actor = serde_json::from_value(serde_json::json!({
        "acts": "core-1", "party": "operator", "kind": "component", "role": "core"
    }))
    .expect("an actor");
    let receipt = |index: u64| -> Receipt {
        serde_json::from_value(serde_json::json!({
            "log": "log-1", "index": index,
            "entry": {"algorithm": "sha-256", "value": "0".repeat(64)},
        }))
        .expect("a receipt")
    };
    let entry = |what: What, minutes: u32| {
        Entry::Verified(VerifiedEntry {
            kind: VerifiedKind::Verified,
            who: core.clone(),
            what,
            when: When {
                at: at(minutes),
                source: TimeSource::CoreClock,
            },
            outcome: Outcome::Observed {},
        })
    };
    let refused = |order: &str, minutes: u32| {
        entry(
            What::OrderRefusal {
                request: id("req-1"),
                order: Some(id(order)),
                class: OrderRefusalClass::NoRouteRightNow,
            },
            minutes,
        )
    };
    let moved = |order: &str| {
        let text = include_str!(
            "../../../../contracts/core-internal/fixtures/valid/effect-moving-value-on-a-permit.json"
        )
        .replace("ord-17", order);
        let effect: rutent_contracts::core_internal::Effect =
            serde_json::from_str(&text).expect("an effect");
        entry(
            What::Effect {
                action: effect.action,
                decision: effect.decision,
            },
            0,
        )
    };
    let answer = |held: Vec<Entry>, decided: u32| {
        let entries = held
            .into_iter()
            .enumerate()
            .map(|(i, e)| (receipt(i as u64), e))
            .collect();
        CoreSources::new(Log(Some(entries)), Store(true), YesToAll::default()).supply(&need(
            Source::RefusedUnmoved {
                order: id("ord-1"),
                decided_at: at(decided),
            },
        ))
    };
    let yes = Reply::Given(Said::Yes);
    let no = Reply::Given(Said::No);
    // Everything shown: refused, unmoved, fifteen minutes on.
    assert_eq!(answer(vec![refused("ord-1", 0)], 15), yes);
    // No refusal of the order, or of another's alone.
    assert_eq!(answer(vec![], 59), no);
    assert_eq!(answer(vec![refused("ord-2", 0)], 59), no);
    // Inside the wait.
    assert_eq!(answer(vec![refused("ord-1", 0)], 14), no);
    // A later refusal restarts nothing.
    assert_eq!(
        answer(vec![refused("ord-1", 0), refused("ord-1", 10)], 15),
        yes
    );
    // A move of value logged, answered or not, forbids it, whenever it was logged; another order's doesn't.
    assert_eq!(answer(vec![moved("ord-1"), refused("ord-1", 0)], 59), no);
    assert_eq!(answer(vec![refused("ord-1", 0), moved("ord-1")], 59), no);
    // The withdrawal answered, its result logged after it: a done withdrawal is as moved as an unanswered one.
    assert_eq!(
        answer(
            vec![
                moved("ord-1"),
                entry(What::Result { effect: receipt(0) }, 0),
                refused("ord-1", 0)
            ],
            59
        ),
        no
    );
    assert_eq!(answer(vec![moved("ord-2"), refused("ord-1", 0)], 59), yes);
    // A log that can't be read is not known.
    let mut blind = CoreSources::new(Log(None), Store(true), YesToAll::default());
    assert_eq!(
        blind.supply(&need(Source::RefusedUnmoved {
            order: id("ord-1"),
            decided_at: at(59),
        })),
        Reply::Unreachable
    );
}
