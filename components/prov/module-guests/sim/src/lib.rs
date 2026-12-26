//! The simulated providers' guests (`T-024-01`): one crate, two parts chosen by a feature, and for the sandboxed part
//! a role (`reserve`, `exchange`, `ramp` or `verifier`) chosen by one too.
//!
//! The sandboxed part is `rutent-conformance`'s `Simulated` stand-in. For an operation of a provider that moves
//! value it asks its outside part, first, what the script says to do (`sim.begin`: the next behaviour queued for the
//! operation's kind, and the length of the journal the platform's world keeps), reads the journal back when its own
//! books are shorter or longer than it (`sim.book`), answers as the behaviour says, and writes the entry the
//! operation made to the provider's rail (`sim.settle`) and each movement it made to the public network it is on
//! (`sim.chain`). Spinning and trapping, which the behaviours silent, late and crash ask for, are done here, since
//! only a module can.
//!
//! The outside part serves those four outside operations: the state reads, and the two outbound calls, each of them
//! recorded by the platform (`REQ-MDL-8`). A verifier has no script and no book, and asks it nothing (`DEC-16`).

#[cfg(all(feature = "sandboxed", feature = "outside"))]
compile_error!("choose one part: `sandboxed` or `outside`");

#[cfg(feature = "sandboxed")]
mod sandboxed {
    use std::cell::RefCell;

    use rutent_conformance::role::SuiteContext;
    use rutent_conformance::sim::{
        BEGIN, BOOK, Behaviour, CHAIN, Crash, Entry, Role, SETTLE, Simulated, Spec, kind_of,
        transaction_of,
    };
    use rutent_contracts::provider_role::{FeeFormula, Operation, Proportion, Statement};
    use serde_json::{Value, json};

    wit_bindgen::generate!({ world: "sandboxed", path: "../../src/module/wit" });

    use rutent::binding::outside_requests;

    #[cfg(feature = "exchange")]
    const ROLE: Role = Role::Exchange;
    #[cfg(feature = "ramp")]
    const ROLE: Role = Role::Ramp;
    #[cfg(feature = "reserve")]
    const ROLE: Role = Role::Reserve;
    #[cfg(feature = "verifier")]
    const ROLE: Role = Role::Verifier;

    thread_local! {
        /// The provider, built when its first operation names it, and kept for as long as its process lives.
        static PROVIDER: RefCell<Option<Simulated>> = const { RefCell::new(None) };
    }

    struct Part;

    impl Guest for Part {
        fn start() -> Result<(), String> {
            Ok(())
        }

        fn handle(operation: String) -> Vec<u8> {
            let Ok(statement) = serde_json::from_str::<Statement<Operation>>(&operation) else {
                return b"not an operation".to_vec();
            };
            let provider = serde_json::to_value(&statement.statement)
                .ok()
                .and_then(|v| v["provider"].as_str().map(str::to_owned))
                .unwrap_or_default();
            PROVIDER.with(|cell| serve(&mut cell.borrow_mut(), &provider, &operation, &statement))
        }
    }

    /// One outside request, and the body of its completed outcome.
    fn ask(transaction: &str, operation: &str, arguments: Value) -> Option<Value> {
        let request = json!({
            "transaction": transaction,
            "operation": operation,
            "arguments": arguments,
        });
        let response: Value =
            serde_json::from_str(&outside_requests::request(&request.to_string())).ok()?;
        (response["outcome"]["status"] == "completed").then(|| response["outcome"]["body"].clone())
    }

    /// The provider, built the first time it is needed, in the deployment the world names (`deployment`, the
    /// state key `DEPLOYMENT_KEY` the outside part reads back with the script), or, where the world names none, the
    /// deployment and protocol version of the operation's own envelope (`T-030-16`, the engineer's ruling item 10: a
    /// production world, such as the core host's, holds no such state): it holds every operation to that deployment.
    /// The platform's signer still refuses whatever it nests for another deployment than the platform's.
    fn provider<'a>(
        held: &'a mut Option<Simulated>,
        provider: &str,
        begun: Option<&Value>,
        opening: Option<u128>,
        operation: &Statement<Operation>,
    ) -> &'a mut Simulated {
        held.get_or_insert_with(|| {
            let mut context = SuiteContext {
                deployment: operation.deployment.clone(),
                protocol_version: operation.protocol_version.clone(),
                ..SuiteContext::default()
            };
            if let Some(deployment) = begun
                .map(|b| &b["deployment"])
                .and_then(Value::as_str)
                .and_then(|text| serde_json::from_str(text).ok())
            {
                context.deployment = deployment;
            }
            // The protocol version the world's platform speaks, and the older ones it takes, where the world names them:
            // a holdout fleet signs under the old version (`T-020-54`), as the platform's signer requires of what it passes on.
            if let Some((version, older)) = begun
                .map(|b| &b["protocol"])
                .and_then(Value::as_str)
                .and_then(|text| serde_json::from_str::<(String, Vec<(String, String)>)>(text).ok())
            {
                context.protocol_version = version;
                context.older_versions = older;
            }
            let mut spec = Spec::of(ROLE, provider);
            spec.opening = opening;
            Simulated::new(spec, &context)
        })
    }

    /// What the platform calls an operation that names no transaction, which an outside request about it names: the
    /// SHA-256 of the operation's JSON as the platform handed it over (`handled`), after `rutent:untransacted:`.
    fn untransacted(handled: &str) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(handled.as_bytes());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("rutent:untransacted:{hex}")
    }

    fn serve(
        held: &mut Option<Simulated>,
        provider: &str,
        handled: &str,
        operation: &Statement<Operation>,
    ) -> Vec<u8> {
        let Some(transaction) = transaction_of(&operation.statement).filter(|_| ROLE.moves_value())
        else {
            // A verifier, and anything with no transaction to ask under, answers as its role asks: in the deployment
            // the world names, which it reads under the name the platform gives an operation that names no
            // transaction (`T-024-18`), the deployment key read for it as for any other.
            let asked = held.is_none().then(|| {
                ask(
                    &untransacted(handled),
                    BEGIN,
                    json!({ "kind": kind_of(&operation.statement).0, "dry_run": false }),
                )
            });
            if let Some(None) = asked {
                // The ask failed: answer as the suite's default deployment does for this one operation, and keep no
                // provider built on a failure, so the next operation asks again.
                let mut unkept = None;
                return self::provider(&mut unkept, provider, None, None, operation)
                    .answer(operation, &Behaviour::default())
                    .body;
            }
            let deployment = asked.flatten();
            return self::provider(held, provider, deployment.as_ref(), None, operation)
                .answer(operation, &Behaviour::default())
                .body;
        };
        let (kind, dry_run) = kind_of(&operation.statement);
        let begun = ask(
            &transaction,
            BEGIN,
            json!({ "kind": kind, "dry_run": dry_run }),
        );
        // A reserve's opening balance, where the world seeds one (`T-024-22`).
        let opening = begun
            .as_ref()
            .and_then(|b| b["opening"].as_str())
            .and_then(|text| text.parse::<u128>().ok());
        let sim = self::provider(held, provider, begun.as_ref(), opening, operation);
        // The sessions the holder's register issued, as the world holds them (`T-024-21`).
        let sessions: Vec<String> = begun
            .as_ref()
            .and_then(|b| b["sessions"].as_str())
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        let provider = sim.spec().provider.clone();
        let behaviour = begun
            .as_ref()
            .and_then(|b| b["script"].as_str())
            .and_then(|script| serde_json::from_str::<Behaviour>(script).ok())
            .unwrap_or_else(|| {
                // Where the world holds no script and names no deployment, a production world's such as the core host's,
                // each dry run it accepts hands back its signed terms: a fee of nothing, flat and proportional, which
                // Core prices a tuple asked at its smallest band from, and from nothing else (`T-030-16`, the review of
                // #453, M1). Limited to the stand-in; the suite's worlds name a deployment and are answered as before.
                let named = begun.as_ref().is_some_and(|b| b["deployment"].is_string());
                if named {
                    Behaviour::default()
                } else {
                    Behaviour {
                        terms: Some(FeeFormula {
                            flat: "0".to_owned(),
                            proportional: Proportion {
                                numerator: "0".to_owned(),
                                denominator: "1".to_owned(),
                            },
                            maximum: None,
                        }),
                        ..Behaviour::default()
                    }
                }
            });
        // The books of this process and the journal's differ: it was started after one that took entries, or an
        // entry it made was never written. The journal is the books.
        let length = begun
            .as_ref()
            .and_then(|b| b["book_length"].as_u64())
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        if sim.applied() != length
            && let Some(book) = ask(&transaction, BOOK, json!({}))
            && let Some(entries) = book["book"]
                .as_str()
                .and_then(|text| serde_json::from_str::<Vec<Entry>>(text).ok())
        {
            sim.restore(&entries);
        }
        if behaviour.silent {
            spin();
        }
        // Told of the world's sessions after any rebuild of its books, which starts a fresh stand-in; where the world
        // names none, a withdrawal's own session is the holder's for that operation alone (`T-030-16`, item 11).
        let answer = sim.answer_in(operation, &behaviour, &sessions);
        if behaviour.crash == Some(Crash::BeforeSettle) {
            crash();
        }
        if let Some(entry) = &answer.entry {
            match ask(
                &transaction,
                SETTLE,
                json!({ "provider": provider, "entry": entry }),
            ) {
                Some(body) if body["egress"] == "completed" => sim.applied_one(),
                _ => sim.diverged(),
            }
        }
        for movement in &answer.movements {
            ask(&transaction, CHAIN, json!({ "movement": movement }));
        }
        if behaviour.crash == Some(Crash::AfterSettle) {
            crash();
        }
        if behaviour.late {
            spin();
        }
        answer.body
    }

    /// Runs until the platform stops it: at its fuel or its deadline. It never answers.
    fn spin() {
        let mut n: u64 = 0;
        loop {
            n = core::hint::black_box(n.wrapping_add(1));
        }
    }

    fn crash() {
        core::arch::wasm32::unreachable()
    }

    export!(Part);
}

#[cfg(feature = "outside")]
mod outside {
    use rutent_conformance::sim::{
        BEGIN, BOOK, BOOK_KEY, BOOK_LENGTH_KEY, CHAIN, CREDENTIAL, DEPLOYMENT_KEY, OPENING_KEY,
        PRIVATE_NOTES_KEY, PROTOCOL_KEY, SESSIONS_KEY, SETTLE, chain_host, rail_host, script_key,
    };
    use serde_json::{Value, json};

    wit_bindgen::generate!({ world: "outside", path: "../../src/module/wit" });

    use rutent::binding::egress::{self, Scheme};
    use rutent::binding::{proxy, state};

    struct Part;

    impl Guest for Part {
        fn start() -> Result<(), String> {
            Ok(())
        }

        fn perform(outside_request: String) -> String {
            let request: Value = serde_json::from_str(&outside_request).unwrap_or(Value::Null);
            let transaction = request["transaction"].as_str().unwrap_or_default();
            let operation = request["operation"].as_str().unwrap_or_default();
            let arguments = &request["arguments"];
            let body = match operation {
                BEGIN => {
                    // The provider's own private notes: read, and never handed back (`T-025-03`: a read of module
                    // state the platform records, whose value no record may carry).
                    let _ = state::read(PRIVATE_NOTES_KEY);
                    let key = script_key(
                        arguments["kind"].as_str().unwrap_or_default(),
                        arguments["dry_run"].as_bool().unwrap_or(false),
                    );
                    json!({
                        "script": state::read(&key),
                        "book_length": state::read(BOOK_LENGTH_KEY)
                            .and_then(|n| n.parse::<u64>().ok())
                            .unwrap_or(0),
                        "deployment": state::read(DEPLOYMENT_KEY),
                        "protocol": state::read(PROTOCOL_KEY),
                        "opening": state::read(OPENING_KEY),
                        "sessions": state::read(SESSIONS_KEY),
                    })
                }
                BOOK => json!({ "book": state::read(BOOK_KEY) }),
                SETTLE => {
                    let provider = arguments["provider"].as_str().unwrap_or_default();
                    // The rail takes the provider's credential as a bearer header (`T-025-03`): resolved through
                    // the proxy for this transaction and operation, as a module's outside part resolves it. A
                    // world holding none refuses, and the call goes without it.
                    let credential = proxy::look_up(transaction, operation, CREDENTIAL).ok();
                    json!({ "egress": send(operation, &rail_host(provider), &arguments["entry"], credential) })
                }
                CHAIN => {
                    let movement = &arguments["movement"];
                    let host = chain_host(movement["network"].as_str().unwrap_or_default());
                    json!({ "egress": send(operation, &host, movement, None) })
                }
                _ => json!({}),
            };
            json!({
                "transaction": transaction,
                "operation": operation,
                "outcome": { "status": "completed", "body": body },
            })
            .to_string()
        }
    }

    /// One outbound call to `host`, the destination the operation declares, carrying `body`; how it ended.
    fn send(operation: &str, host: &str, body: &Value, credential: Option<String>) -> &'static str {
        match egress::call(
            operation,
            Scheme::Https,
            host,
            443,
            &egress::Request {
                method: egress::Method::Post,
                path: "/".to_owned(),
                headers: credential
                    .map(|value| egress::Header {
                        name: "authorization".to_owned(),
                        value: format!("Bearer {value}"),
                        sensitive: true,
                    })
                    .into_iter()
                    .collect(),
                body: body.to_string(),
            },
        ) {
            Ok(response) if (200..300).contains(&response.status) => "completed",
            Ok(_) => "failed",
            Err(egress::Outcome::Unknown) => "unknown",
            Err(egress::Outcome::Refused) => "refused",
        }
    }

    export!(Part);
}
