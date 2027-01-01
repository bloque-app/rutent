//! Simulated providers (`T-024-01`, `REQ-MOD-4`, `DEC-23`): the stand-ins of `role::stand_in`, made scriptable, and
//! able to keep their books where the platform keeps shared state.
//!
//! The simulated providers are Wasm components (`components/prov/module-guests/sim/`) admitted through the platform
//! like any module. This module is what they are made of, in a form that runs in process too, so a twin of a module
//! can be held beside it and compared:
//!
//! - [`Spec`]: which role a provider plays and under which name. Everything else about its identity, its
//!   publisher, its keys and, for a reserve, its bank and its private node, follows from the two ([`Spec::of`]),
//!   so a module, its twin and the kit that lists its advertisement agree without being told.
//! - [`Behaviour`]: how it answers one operation. A script is a queue of them, kept by the platform's world, and the
//!   module asks for the next one through its outside part, as an operation's first step. An operation with none
//!   queued is answered as the role asks.
//! - [`Simulated`]: the stand-in under a spec, which answers an operation as a behaviour says, and reports the
//!   book entry ([`Entry`]) the operation made, if it made one.
//!
//! **Where the books live.** A provider's process dies at its deadline, and again when it crashes, and a module that
//! kept its books in its own memory would lose them there. The WIT world's `state` interface has a conditional
//! write (`binding.wit`), which this simulation does not use, so a simulated provider's books are a journal of [`Entry`] the platform's world keeps under [`BOOK_KEY`], one per
//! operation that changed them. The module's outside part writes each entry by calling the provider's own backend,
//! the rail it declares, which is an outbound call the platform records (`REQ-MDL-8`), and reads the journal back
//! through the platform's state read. A module that finds the journal longer than what it has applied replays it
//! into a fresh stand-in ([`Simulated::restore`]), which is deterministic, so a restarted process holds the books
//! the one before it did.
//!
//! **What a script can make a provider do.** Each [`Behaviour`] field is one of the ways the row names:
//! answer ([`Act::Answer`]), refuse ([`Act::Refuse`] and its two lifting variants), stay silent
//! ([`Behaviour::silent`]), answer late ([`Behaviour::late`]), crash mid-operation ([`Behaviour::crash`]), report
//! outcome unknown ([`Act::Unknown`]), deliver short or in pieces ([`Delivery`]), and, for a reserve, confirm a
//! reversal or not ([`Behaviour::reversal_credited`]). What a behaviour does to the effects, which a module alone
//! can do (spin, trap), the module does; [`Simulated::answer`] only decides the answer and the entry.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::role::stand_in::{Exchange, Identity, Ramp, Reserve, Verifier, refusal_to};

pub use crate::role::stand_in::Shape;
use crate::role::{Received, RoleHarness, RoleProvider, SuiteContext};
use rutent_contracts::provider_role::{Advertisement, Operation, Statement};
use rutent_contracts::provider_role::{
    INNER_SEGMENTS_SHAPE, InnerSegment as RecordedInner, InnerSegments, Standing,
};

/// The state key under which the platform's world keeps a simulated provider's journal: the JSON array of its
/// [`Entry`]. It is a shared key, readable by the provider's outside part for any transaction.
pub const BOOK_KEY: &str = "book";

/// The state key under which the platform's world names the deployment a simulated provider serves, as the JSON of
/// provider-role's `Deployment`: the provider holds every operation to it. Where the world names none, it serves the
/// suite's default context (`T-024-02`: the assembly's deployment names the operator's real key).
pub const DEPLOYMENT_KEY: &str = "deployment";

/// The state key under which the platform's world names the protocol version a simulated provider signs under, with the
/// older versions it takes, as the JSON of `(version, [(older version, cutover)])`: a holdout fleet speaks an old version
/// (`REQ-PRT-4`, `T-020-54`), which the platform's signer requires of what it passes on. Where the world names none, the
/// provider serves the suite's default version.
pub const PROTOCOL_KEY: &str = "protocol";

/// The state key a scenario that sets a reserve's opening balance seeds it under, as text (`T-024-22`): the sandboxed
/// part builds its stand-in with that figure in the account, in place of [`Reserve::OPENING`]. Where none is seeded,
/// it keeps the stand-in's own.
pub const OPENING_KEY: &str = "opening";

/// The state key under which the world holds the sessions the holder's register issued, a JSON list of their ids,
/// which a simulated reserve answers a check in as in its own (`T-024-21`).
pub const SESSIONS_KEY: &str = "sessions";

/// The prefix of the state keys a script's next behaviour is read under: `script/next/{kind}/{dry|real}`. Reading
/// one takes the behaviour out of the queue, which is how a script is consumed.
pub const SCRIPT_PREFIX: &str = "script/next";

/// The secret a simulated provider's rail takes as a bearer header: declared on [`SETTLE`], resolved by the outside part
/// through the credential proxy (`T-025-03`).
pub const CREDENTIAL: &str = "api-key";

/// The state key of the provider's private notes, which its outside part reads on each operation and never hands
/// back (`T-025-03`).
pub const PRIVATE_NOTES_KEY: &str = "private/notes";

/// The state key of the journal's length, so a module can tell whether it holds the books without reading them.
pub const BOOK_LENGTH_KEY: &str = "book/length";

/// The outside operation a simulated provider's sandboxed part asks first: the next behaviour, and the journal's
/// length.
pub const BEGIN: &str = "sim.begin";

/// The outside operation that reads the journal back, when a module's books and the world's differ.
pub const BOOK: &str = "sim.book";

/// The outside operation that writes one entry to the provider's rail, the backend that keeps its books.
pub const SETTLE: &str = "sim.settle";

/// The outside operation that records one movement on a simulated public network.
pub const CHAIN: &str = "sim.chain";

/// The host of provider `provider`'s rail, behind the destination a simulated provider's declaration names `rail`.
pub fn rail_host(provider: &str) -> String {
    format!("rail.{provider}.example")
}

/// The host of the simulated public network `network`, behind the destination named `chain-{network}`.
pub fn chain_host(network: &str) -> String {
    format!("{network}.chain.example")
}

/// The state key a behaviour for an operation of `kind` is read under, for a dry run or a real operation.
pub fn script_key(kind: &str, dry_run: bool) -> String {
    format!(
        "{SCRIPT_PREFIX}/{kind}/{}",
        if dry_run { "dry" } else { "real" }
    )
}

/// The role a simulated provider plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A reserve, between a bank and its own private node.
    Reserve,
    /// An exchange, within one public node.
    Exchange,
    /// A ramp, between two public nodes.
    Ramp,
    /// A verifier, for the role only (`DEC-16`): it takes no script and has no book.
    Verifier,
}

impl Role {
    /// The role named `name`: `reserve`, `exchange`, `ramp` or `verifier`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "reserve" => Some(Self::Reserve),
            "exchange" => Some(Self::Exchange),
            "ramp" => Some(Self::Ramp),
            "verifier" => Some(Self::Verifier),
            _ => None,
        }
    }

    /// Whether providers of this role move value, and so have a book and a script.
    pub fn moves_value(self) -> bool {
        !matches!(self, Self::Verifier)
    }
}

/// A simulated provider's identity: its role and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spec {
    /// The role it plays.
    pub role: Role,
    /// The provider identifier it advertises and signs as.
    pub provider: String,
    /// Whether a reserve declares that it starts routes on automatic deposits (`REQ-ORD-13`).
    #[serde(default)]
    pub automatic_deposits: bool,
    /// What a reserve's account holds when its books are empty, where the scenario sets it; the stand-in's own
    /// ([`Reserve::OPENING`]) where none (`T-024-22`).
    #[serde(default)]
    pub opening: Option<u128>,
    /// The customer's standing instruction for a reserve's automatic deposits, as an integrator or the operator set it:
    /// the account they go to, who set it, for whom (`T-020-50`); the reserve's notices of that holder's credits name it.
    #[serde(default)]
    pub deposit_instruction: Option<(String, String, String)>,
}

impl Spec {
    /// The simulated provider of `role` named `provider`.
    pub fn of(role: Role, provider: &str) -> Self {
        Self {
            role,
            provider: provider.to_owned(),
            automatic_deposits: false,
            opening: None,
            deposit_instruction: None,
        }
    }

    /// This provider, a reserve holding the customer's standing instruction for its automatic deposits: `set_by` set
    /// them for `set_for`, sending that holder's deposits to `account` (`T-020-50`).
    #[must_use]
    pub fn with_deposit_instruction(mut self, account: &str, set_by: &str, set_for: &str) -> Self {
        self.deposit_instruction =
            Some((account.to_owned(), set_by.to_owned(), set_for.to_owned()));
        self
    }

    /// This provider, a reserve whose account holds `opening` when its books are empty: a run that scans for balances
    /// gives each a figure no other figure of the run takes (`T-024-22`).
    #[must_use]
    pub fn opening_with(mut self, opening: u128) -> Self {
        self.opening = Some(opening);
        self
    }

    /// This provider, a reserve declaring that it starts routes on automatic deposits.
    #[must_use]
    pub fn starting_routes_on_automatic_deposits(mut self) -> Self {
        self.automatic_deposits = true;
        self
    }

    /// Its publisher: one per provider, so two reserves on two private nodes have two (`DEC-24`), unless its shape
    /// names the publisher it shares with its group (`T-024-04`).
    pub fn publisher(&self) -> String {
        shape_of(&self.provider)
            .publisher
            .unwrap_or_else(|| format!("{}-publisher", self.beside()))
    }

    /// The provider whose books and nodes this one sits beside: itself, unless its shape says another
    /// ([`Shape::beside`]).
    fn beside(&self) -> String {
        shape_of(&self.provider)
            .beside
            .unwrap_or_else(|| self.provider.clone())
    }

    /// The bank network of a reserve, its outer node: its shape's where that names one (an on-chain network).
    pub fn bank(&self) -> String {
        shape_of(&self.provider)
            .outer
            .unwrap_or_else(|| format!("{}-bank", self.beside()))
    }

    /// The inner node of a reserve, its ledger: a private node its publisher declares, unless its shape names the
    /// node, one its group shares or one on the operator's public list.
    pub fn ledger(&self) -> String {
        shape_of(&self.provider)
            .node
            .unwrap_or_else(|| format!("{}-ledger", self.beside()))
    }

    /// The nodes of the operator's public list this provider's tuples reach beyond the default stand-ins' own: a
    /// reserve's or an exchange's node where its shape says it is public, a ramp's destination, which is one, and its
    /// origin where its shape says so.
    pub fn public_nodes(&self) -> Vec<String> {
        let shape = shape_of(&self.provider);
        let mut nodes = Vec::new();
        match self.role {
            Role::Reserve if shape.public_node => nodes.push(self.ledger()),
            Role::Exchange if shape.public_node => nodes.extend(shape.node.clone()),
            Role::Ramp => {
                if !shape.outer_private {
                    nodes.extend(shape.outer.clone());
                }
                if shape.public_node {
                    nodes.extend(shape.node.clone());
                }
            }
            _ => {}
        }
        nodes
    }

    /// The private nodes this provider's publisher declares through it: its node unless the operator lists it public
    /// (`REQ-CAT-22`). The segments it serves inside them are the ones its publisher records (`REQ-ORD-41`).
    pub fn private_nodes(&self) -> Vec<String> {
        let shape = shape_of(&self.provider);
        let mut nodes = match self.role {
            Role::Reserve if !shape.public_node && !shape.undeclared_node => vec![self.ledger()],
            Role::Exchange | Role::Ramp if !shape.public_node => {
                shape.node.clone().into_iter().collect()
            }
            _ => Vec::new(),
        };
        // A ramp's destination its publisher declares private, and a reserve's bank rail its publisher declares so
        // (`T-024-05`).
        if self.role == Role::Ramp && shape.outer_private {
            nodes.extend(shape.outer.clone());
        }
        if self.role == Role::Reserve && shape.rail_private {
            nodes.push(self.bank());
        }
        nodes
    }

    /// The simulated public networks this provider's movements land on, which its module's declaration names: a
    /// reserve's bank; the public node an exchange converts at or a ramp takes value to. A conversion or a transfer
    /// into a private node lands on none.
    pub fn networks(&self) -> Vec<String> {
        let shape = shape_of(&self.provider);
        match self.role {
            // A rail with no public record is served by no network; the movement into one its publisher declares private
            // is on the public node the deposit leaves (`AC-34`, `T-024-05`).
            Role::Reserve if shape.rail_private => vec![self.ledger()],
            Role::Reserve if shape.rail_unserved => Vec::new(),
            Role::Reserve => vec![self.bank()],
            Role::Exchange => match &shape.node {
                None => vec!["polygon".to_owned()],
                Some(node) if shape.public_node => vec![node.clone()],
                Some(_) => Vec::new(),
            },
            Role::Ramp if shape.outer_private => Vec::new(),
            Role::Ramp => vec![shape.outer.unwrap_or_else(|| "bsc".to_owned())],
            Role::Verifier => Vec::new(),
        }
    }

    /// The seed of its placeholder keys: 40 to 59, from its name. A kit that lists several providers checks that
    /// their seeds differ ([`Spec::seed`]).
    pub fn seed(&self) -> u8 {
        let hash = self
            .provider
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        40 + u8::try_from(hash % 20).expect("below twenty")
    }

    /// The stand-in's identity.
    pub fn identity(&self) -> Identity {
        Identity::new(&self.provider, &self.publisher(), self.seed())
    }

    /// The stand-in of this identity, in `context`.
    pub fn make(&self, context: &SuiteContext) -> Box<dyn Standin> {
        let identity = self.identity();
        match self.role {
            Role::Reserve => {
                let reserve = Reserve::declaring(
                    context,
                    &identity,
                    &self.bank(),
                    &self.ledger(),
                    self.automatic_deposits,
                )
                .shaped(&shape_of(&self.provider));
                let reserve = match self.opening {
                    Some(opening) => reserve.opening_with(opening),
                    None => reserve,
                };
                Box::new(match &self.deposit_instruction {
                    Some((account, set_by, set_for)) => {
                        reserve.with_deposit_instruction(account, set_by, set_for)
                    }
                    None => reserve,
                })
            }
            Role::Exchange => {
                Box::new(Exchange::named(context, &identity).shaped(&shape_of(&self.provider)))
            }
            Role::Ramp => {
                Box::new(Ramp::named(context, &identity).shaped(&shape_of(&self.provider)))
            }
            Role::Verifier => {
                let verifier = Verifier::named(context, &identity);
                // `sim-verifier-lax` says yes without checking (`T-024-12`, `THR-91`): the name chooses it, as a
                // reserve's shape is chosen.
                if self.provider.ends_with("-lax") {
                    Box::new(verifier.saying_yes_without_checking())
                } else {
                    Box::new(verifier)
                }
            }
        }
    }
}

/// How long a reserve declares, in seconds, when it is slow: more than the three days past which a quote has no firm
/// rate (`REQ-QTE-10`).
pub const SLOW_SECONDS: u64 = 4 * 86_400;

/// What the gross reserves charge on each movement, quoted ([`shape_of`]).
pub const GROSS_FEE: u128 = 5_000;

/// The shape the simulated reserve named `provider` takes (`T-024-03`): the default for any name but these, which a
/// scenario that needs reserves alike in what they serve and unlike in what they charge, how fast they settle and
/// how well they evidence it, installs by name. The guests build a provider from its name alone, as they seed its keys
/// from it, so the name is where a shape is kept.
///
/// - `sim-reserve-a-quick` sits beside `sim-reserve-a`, serving its two tuples: it charges 5 000 on each movement,
///   declares thirty seconds to settle (Core prices a plain reserve at sixty) and declares a public record.
/// - `sim-reserve-slow` declares four days to settle ([`SLOW_SECONDS`]).
/// - `sim-reserve-charging` charges 7 on each movement beyond what it quoted.
/// - `sim-reserve-holding` declares that it answers the operator's hold requests, and holds the quote asked
///   (provider-role 4.0.0, `REQ-QTE-15`, `T-020-56`).
/// - `sim-reserve-dear` charges 6 000 000 on each movement, quoted.
/// - `sim-reserve-gross` charges [`GROSS_FEE`] on each movement, quoted, and reports gross (`T-024-13`): it states
///   giving out what it took in, its charge within it, so what arrives is that less the charge.
/// - `sim-reserve-gross-charging` is that, charging 7 beyond what it quoted.
/// - `sim-duo-in-proof` and `sim-duo-out-proof` are `sim-duo-in` and `sim-duo-out` on a public ledger of their own,
///   `sim-duo-in-proof-ledger`, the first declaring a public record: a two-party world whose withdrawal its provider
///   may evidence at grade 1.
///
/// Two groups of providers that reach one another's nodes (`T-024-04`), each of one publisher where it has a private
/// node (a private node is its publisher's alone) and its public nodes on the operator's list. The first is a route
/// across a reserve, an exchange and a ramp, and a second reserve (`AC-1`, `AC-2`, `AC-30`):
///
/// - `sim-join-in`, a reserve between its bank and the private node `sim-join-ledger`, in COP, its tuples declaring
///   a fill increment of 10 (`T-020-35`);
/// - `sim-join-exchange`, at that node, from COP to USD, a statement by its publisher;
/// - `sim-join-ramp`, from that node to the public node `sim-join-chain`, in USD, charging nothing and declaring
///   600 seconds; `sim-join-ramp-quick`, the same tuple at 5 000 a transfer and 30 seconds; `sim-join-ramp-steps`,
///   the first with internal steps (`REQ-CAT-21`); `sim-join-ramp-proof`, the quick one declaring a public record, so
///   its own answer can back a done at grade 1 (`REQ-AUZ-4`), but only once its movement is recorded on the network:
///   its answer names the movement, and grade 1 counts only where the network's reader ties it;
/// - `sim-join-out`, a reserve in USD between that public node and its own bank;
/// - `sim-join-cashier`, a reserve of the same publisher at the public node that declares no private node (`T-020-58`).
///
/// The second is on-chain: no exchange, no local money (`AC-26`, `AC-27`), all in USDC at two decimals:
///
/// - `sim-chain-in`, a reserve between the network `sim-chain-a` and its private node `sim-chain-ledger`;
/// - `sim-chain-ramp-b`, from that node to the public node `sim-chain-b`; `sim-chain-ramp-c`, from `sim-chain-b` to
///   `sim-chain-c`;
/// - `sim-chain-out-c`, a reserve between `sim-chain-c` and the network `sim-chain-d`, and `sim-chain-out-b`, one
///   between `sim-chain-b` and `sim-chain-e`; each deposits to the address the requester provided
///   (`beneficiary.address`).
pub fn shape_of(provider: &str) -> Shape {
    use rutent_contracts::provider_role::EvidenceGrade;
    let join = |node: &str| Shape {
        publisher: Some("sim-join-publisher".to_owned()),
        node: Some(node.to_owned()),
        ..Shape::default()
    };
    let pair_a = || Shape {
        publisher: Some("sim-pair-a-publisher".to_owned()),
        node: Some("sim-pair-a-ledger".to_owned()),
        asset: Some("COP".to_owned()),
        ..Shape::default()
    };
    let chain = |node: &str| Shape {
        publisher: Some("sim-chain-publisher".to_owned()),
        node: Some(node.to_owned()),
        ..Shape::default()
    };
    match provider {
        "sim-join-in" => Shape {
            increment: Some(10),
            ..join("sim-join-ledger")
        },
        "sim-join-exchange" => Shape {
            asset: Some("COP".to_owned()),
            to_asset: Some("USD".to_owned()),
            grade: Some(EvidenceGrade::SignedByProvider),
            ..join("sim-join-ledger")
        },
        "sim-join-ramp" | "sim-join-ramp-steps" => Shape {
            asset: Some("USD".to_owned()),
            outer: Some("sim-join-chain".to_owned()),
            settles_in: Some(600),
            internal_steps: provider.ends_with("-steps"),
            ..join("sim-join-ledger")
        },
        "sim-join-ramp-quick" => Shape {
            asset: Some("USD".to_owned()),
            outer: Some("sim-join-chain".to_owned()),
            fee: 5_000,
            settles_in: Some(30),
            ..join("sim-join-ledger")
        },
        "sim-join-ramp-proof" => Shape {
            asset: Some("USD".to_owned()),
            outer: Some("sim-join-chain".to_owned()),
            fee: 5_000,
            settles_in: Some(30),
            grade: Some(EvidenceGrade::PublicRecord),
            ..join("sim-join-ledger")
        },
        "sim-join-out" => Shape {
            asset: Some("USD".to_owned()),
            node: Some("sim-join-chain".to_owned()),
            public_node: true,
            ..Shape::default()
        },
        // A provider of the same publisher that declares no private node: a reserve at the public node, in USD. Core asks
        // for a private node's record of the providers that declare it only (`T-020-58`), never of this one.
        "sim-join-cashier" => Shape {
            asset: Some("USD".to_owned()),
            node: Some("sim-join-chain".to_owned()),
            public_node: true,
            ..join("sim-join-chain")
        },
        // A route across two private nodes (`T-024-05`, `DEC-24`), in COP, two decimals, in four segments (the router
        // takes at most four): a withdrawal into A's node, a ramp from it onto the public node between the two, a ramp
        // from that into B's node, and a deposit out of B's node. Each publisher shares its node among its providers;
        // a private node is its publisher's alone.
        //
        // - `sim-pair-in` (publisher A): a reserve between its bank and the private node `sim-pair-a-ledger`;
        //   `sim-pair-ramp-a` (A): from that node to the public node `sim-pair-x`;
        // - `sim-pair-ramp-b` (B): from `sim-pair-x` into B's private node `sim-pair-b-ledger`;
        //   `sim-pair-out` (B): a reserve between that node and its own bank.
        "sim-pair-in" => pair_a(),
        "sim-pair-ramp-a" => Shape {
            outer: Some("sim-pair-x".to_owned()),
            asset: Some("COP".to_owned()),
            ..pair_a()
        },
        "sim-pair-ramp-b" => Shape {
            node: Some("sim-pair-x".to_owned()),
            public_node: true,
            outer: Some("sim-pair-b-ledger".to_owned()),
            outer_private: true,
            asset: Some("COP".to_owned()),
            publisher: Some("sim-pair-b-publisher".to_owned()),
            ..Shape::default()
        },
        "sim-pair-out" => Shape {
            node: Some("sim-pair-b-ledger".to_owned()),
            publisher: Some("sim-pair-b-publisher".to_owned()),
            ..Shape::default()
        },
        // The standalone test deployment's reserve (`sim-reserve-settled`): its ledger `sim-reserve-ledger` is the operator's public
        // node, which a reader serves, and only its bank rail `sim-reserve-bank` is its publisher's declared-private node,
        // so a withdrawal into the ledger and a deposit out of it are both recorded on the ledger's network
        // (`SIM-SETTLED-STANDALONE`, `REQ-ORD-33`).
        "sim-reserve-settled" => Shape {
            public_node: true,
            rail_private: true,
            ..Shape::default()
        },
        // A reserve out of the joined route's public node whose bank rail its publisher declares private, with no
        // public record of its own (`sim-join-out-private`); and one whose rail has no public record and is declared
        // by no one (`sim-join-out-silent`), which no route can end in (`AC-34`).
        "sim-join-out-private" => Shape {
            asset: Some("USD".to_owned()),
            node: Some("sim-join-chain".to_owned()),
            public_node: true,
            rail_private: true,
            rail_unserved: true,
            ..Shape::default()
        },
        // Two reserves of two publishers on one public ledger (`T-020-39`): `sim-duo-in` between its bank and the
        // ledger `sim-duo-in-ledger`, which the operator lists public, and `sim-duo-out` between that ledger and its own
        // bank, so a route withdraws at the one and deposits at the other and its order involves two parties.
        "sim-duo-in" => Shape {
            public_node: true,
            ..Shape::default()
        },
        "sim-duo-in-proof" => Shape {
            public_node: true,
            grade: Some(rutent_contracts::provider_role::EvidenceGrade::PublicRecord),
            ..Shape::default()
        },
        "sim-duo-out-proof" => Shape {
            node: Some("sim-duo-in-proof-ledger".to_owned()),
            public_node: true,
            ..Shape::default()
        },
        "sim-duo-out" => Shape {
            node: Some("sim-duo-in-ledger".to_owned()),
            public_node: true,
            ..Shape::default()
        },
        // An exchange of a third publisher at the public ledger `sim-duo-in-ledger`, from COP to USD, and a reserve of a
        // fourth, in USD, between that ledger and its own bank (`T-024-23`): a route that withdraws at `sim-duo-in`,
        // converts at the exchange and deposits at the reserve has a failing segment whose provider is not its origin
        // reserve's publisher, so the origin reserve's word that the value is back counts (`AC-4`).
        "sim-duo-exchange" => Shape {
            node: Some("sim-duo-in-ledger".to_owned()),
            public_node: true,
            asset: Some("COP".to_owned()),
            to_asset: Some("USD".to_owned()),
            ..Shape::default()
        },
        "sim-duo-out-usd" => Shape {
            asset: Some("USD".to_owned()),
            node: Some("sim-duo-in-ledger".to_owned()),
            public_node: true,
            ..Shape::default()
        },
        // A reserve whose node no publisher declares and the operator doesn't list (`REQ-CAT-22`).
        "sim-ghost" => Shape {
            node: Some("sim-ghost-ledger".to_owned()),
            undeclared_node: true,
            ..Shape::default()
        },
        // A reserve like `sim-join-out` that declares a safe repeat and no status query (`T-020-63`).
        "sim-join-out-untracked" => Shape {
            asset: Some("USD".to_owned()),
            node: Some("sim-join-chain".to_owned()),
            public_node: true,
            untracked: true,
            ..Shape::default()
        },
        "sim-join-out-silent" => Shape {
            asset: Some("USD".to_owned()),
            node: Some("sim-join-chain".to_owned()),
            public_node: true,
            rail_unserved: true,
            ..Shape::default()
        },
        "sim-chain-in" => Shape {
            asset: Some("USDC".to_owned()),
            outer: Some("sim-chain-a".to_owned()),
            ..chain("sim-chain-ledger")
        },
        "sim-chain-ramp-b" => Shape {
            asset: Some("USDC".to_owned()),
            outer: Some("sim-chain-b".to_owned()),
            ..chain("sim-chain-ledger")
        },
        "sim-chain-ramp-c" => Shape {
            asset: Some("USDC".to_owned()),
            node: Some("sim-chain-b".to_owned()),
            public_node: true,
            outer: Some("sim-chain-c".to_owned()),
            ..Shape::default()
        },
        "sim-chain-out-c" | "sim-chain-out-b" => {
            let (node, bank) = if provider.ends_with('c') {
                ("sim-chain-c", "sim-chain-d")
            } else {
                ("sim-chain-b", "sim-chain-e")
            };
            Shape {
                asset: Some("USDC".to_owned()),
                node: Some(node.to_owned()),
                public_node: true,
                outer: Some(bank.to_owned()),
                deposit_input: Some("beneficiary.address".to_owned()),
                ..Shape::default()
            }
        }
        "sim-reserve-a-quick" => Shape {
            fee: 5_000,
            settles_in: Some(30),
            grade: Some(rutent_contracts::provider_role::EvidenceGrade::PublicRecord),
            beside: Some("sim-reserve-a".to_owned()),
            ..Shape::default()
        },
        "sim-reserve-slow" => Shape {
            settles_in: Some(SLOW_SECONDS),
            ..Shape::default()
        },
        "sim-reserve-charging" => Shape {
            extra_charge: 7,
            ..Shape::default()
        },
        "sim-reserve-holding" => Shape {
            holds: true,
            ..Shape::default()
        },
        "sim-reserve-starting" => Shape {
            starts: true,
            ..Shape::default()
        },
        "sim-reserve-holding-briefly" => Shape {
            holds: true,
            holds_for: Some(BRIEF_HOLD_SECONDS),
            ..Shape::default()
        },
        "sim-reserve-dear" => Shape {
            fee: 6_000_000,
            ..Shape::default()
        },
        "sim-reserve-gross" => Shape {
            fee: GROSS_FEE,
            gross: true,
            ..Shape::default()
        },
        "sim-reserve-gross-charging" => Shape {
            fee: GROSS_FEE,
            extra_charge: 7,
            gross: true,
            ..Shape::default()
        },
        _ => Shape::default(),
    }
}

/// A stand-in the simulation can drive: a provider with the harness's hooks.
pub trait Standin: RoleProvider + RoleHarness {}

impl<T: RoleProvider + RoleHarness> Standin for T {}

/// What a provider does with an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// Answers as its role asks.
    #[default]
    Answer,
    /// Refuses finally, whatever the operation, and does nothing.
    Refuse,
    /// Refuses, saying when it lifts.
    RefuseLifting,
    /// Refuses, saying it waits on the person.
    RefuseWaitingOnThePerson,
    /// Does the operation and reports outcome unknown: the provider's own result, which its status query settles
    /// later (`REQ-ORD-1`). It is not the platform's `OutcomeUnknown`, which
    /// refuses an operation that passed something out and then ended with no answer.
    Unknown,
    /// Fails the operation, with evidence, having moved nothing on.
    Fail,
}

/// How much a provider delivers of what it took in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// All of it.
    #[default]
    Full,
    /// Short: `bps` basis points less than it priced, in a result that still states what it took in (`REQ-ORD-21`,
    /// `THR-109`).
    Short {
        /// The share not delivered, in basis points.
        bps: u16,
    },
    /// In pieces: `count` movements and as many evidence pieces, one each, which add up to what it delivered
    /// (`REQ-ORD-30`).
    Pieces {
        /// How many, from two to eight.
        count: u8,
    },
}

/// Where in an operation a module stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Crash {
    /// Before it has written anything: the operation took no effect.
    BeforeSettle,
    /// After it has written its entry and sent its movements: the operation took effect, and nothing says so.
    AfterSettle,
}

/// How a simulated provider answers one operation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Behaviour {
    /// What it does with the operation.
    pub act: Act,
    /// How much it delivers.
    pub delivery: Delivery,
    /// Never answers, and does nothing: the module doesn't get as far as the operation.
    pub silent: bool,
    /// Does the operation, and answers too late: the module takes effect, and then doesn't answer within its
    /// deadline. A repeat of the operation later is answered as it was.
    pub late: bool,
    /// Crashes mid-operation.
    pub crash: Option<Crash>,
    /// For a reserve asked to confirm a reversal: the credit arrived, so it confirms. Without it a reserve says no
    /// credit has arrived (ADR-0008).
    pub reversal_credited: bool,
    /// Moves value on no public network, though it says it did: its movements are never sent, so the network
    /// records none.
    pub unrecorded: bool,
    /// Records, in its publisher's books, this amount out for the segment, though it delivered another: the
    /// publisher's record disagrees with what the segment did, and a replay finds the difference (`REQ-ORD-41`,
    /// `AC-35`). The result and the movement are as the segment did them.
    pub misrecorded_out: Option<String>,
    /// Moves value on a public network with its charge on the wrong side (`T-024-13`): a withdrawal's movement is
    /// recorded at what reached the ledger, net of the charge, instead of what entered; a deposit's or a transfer's at
    /// the `amount_out` it states, its charge within, instead of what arrives. The result it gives is unchanged.
    pub charge_misplaced: bool,
    /// Whose fault it shows a failure was, on a result that fails (`T-024-23`, `REQ-ORD-11`): the customer's or the
    /// operator's. The result it signs says so in its `fault`; without it a failed result shows none, as the provider
    /// carrying the reversal does. It changes nothing in the books, and a result that doesn't fail carries none.
    pub fault: Option<rutent_contracts::provider_role::Fault>,
    /// With [`Act::Unknown`]: the operation, left unknown, is one that failed; the provider's answer to a status query
    /// of it says so (`REQ-ORD-1`, `T-020-47`). Only a ramp's transfer can be driven so; another's outcome is its
    /// own.
    pub unknown_then_fails: bool,
    /// On a dry run it accepts, the terms it hands back for the tuple asked: its own statement, nested in its answer,
    /// which the platform signs with its key (provider-role 4.0.0, `REQ-QTE-6`, `T-020-56`), stating this fee formula.
    /// Nothing on a real operation, a refusal or another question.
    pub terms: Option<rutent_contracts::provider_role::FeeFormula>,
    /// Moves value on a public network and names no public transaction for it (`T-031-09`): a defect certification
    /// catches, so the segment has no public match unless its question names both addresses. Written only when set, so
    /// a journal of ordinary operations stays within the outside message (`REQ-MDL-11`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreported: bool,
    /// Names this public transaction's hash as its own (`T-031-09`): a provider reporting a transfer another segment
    /// made, which the network's reader verifies and Core's rule that one movement evidences one segment stops. Written
    /// only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reports: Option<String>,
    /// The payer instruction a reserve's withdrawal hands the payer (provider-role 5.0.0), the one its module created
    /// for the order: on a withdrawal that isn't a dry run, at its result's top beside its outcome; on a status query,
    /// in the result it nests, which then says the withdrawal still waits on the payer (outcome unknown). Its result,
    /// or its answer, is signed with it in, as any. Written only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payer_instruction: Option<rutent_contracts::provider_role::PayerInstruction>,
    /// With [`Act::RefuseLifting`]: the time the refusal says it lifts, in place of the stand-ins' own. Written only
    /// when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifts_at: Option<String>,
    /// Says outcome unknown and does nothing, its books untouched: a provider that can't tell what became of the
    /// operation, asked again. Written only when set.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub untold: bool,
}

impl Behaviour {
    /// A behaviour of `act`.
    pub fn act(act: Act) -> Self {
        Self {
            act,
            ..Self::default()
        }
    }

    /// Outcome unknown, and failed: nothing moved on, and a status query of it later says so (`T-020-47`).
    pub fn unknown_that_failed() -> Self {
        Self {
            act: Act::Unknown,
            unknown_then_fails: true,
            ..Self::default()
        }
    }

    /// Delivering `delivery`.
    pub fn delivering(delivery: Delivery) -> Self {
        Self {
            delivery,
            ..Self::default()
        }
    }

    /// Crashing at `crash`.
    pub fn crashing(crash: Crash) -> Self {
        Self {
            crash: Some(crash),
            ..Self::default()
        }
    }

    /// Silent.
    pub fn silent() -> Self {
        Self {
            silent: true,
            ..Self::default()
        }
    }

    /// Late.
    pub fn late() -> Self {
        Self {
            late: true,
            ..Self::default()
        }
    }

    /// Recording `amount_out` as what the segment delivered, in its publisher's books.
    pub fn misrecording(amount_out: &str) -> Self {
        Self {
            misrecorded_out: Some(amount_out.to_owned()),
            ..Self::default()
        }
    }

    /// Confirming the credit of a reversal.
    pub fn crediting_a_reversal() -> Self {
        Self {
            reversal_credited: true,
            ..Self::default()
        }
    }

    /// Failing the operation, showing that `fault` was whose (`T-024-23`).
    pub fn failing_by(fault: rutent_contracts::provider_role::Fault) -> Self {
        Self {
            act: Act::Fail,
            fault: Some(fault),
            ..Self::default()
        }
    }

    /// Handing back, on each dry run it accepts, its terms for the tuple asked: a fee of at most `maximum`, with no
    /// flat or proportional part (`T-020-56`).
    pub fn stating_terms_of_at_most(maximum: &str) -> Self {
        Self {
            terms: Some(rutent_contracts::provider_role::FeeFormula {
                flat: "0".to_owned(),
                proportional: rutent_contracts::provider_role::Proportion {
                    numerator: "0".to_owned(),
                    denominator: "1".to_owned(),
                },
                maximum: Some(maximum.to_owned()),
            }),
            ..Self::default()
        }
    }

    /// Undoing a segment, and stating the value back short by `bps` basis points (`T-024-23`): the provider's own
    /// reversal says less than the segment took in, or, for a reserve asked to confirm, the credit that arrived is less.
    pub fn short_by(bps: u16) -> Self {
        Self {
            delivery: Delivery::Short { bps },
            ..Self::default()
        }
    }
}

/// What changed a provider's books: one operation, as it was asked, and how it was answered. Replaying a journal of
/// them into a fresh stand-in gives the books back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The operation, the operator's statement.
    pub operation: Statement<Operation>,
    /// The behaviour it was answered with.
    pub behaviour: Behaviour,
}

/// One movement on a simulated public network that an operation made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Movement {
    /// The network it is on.
    pub network: String,
    /// Its identifier: the operation's transaction, or that and the piece's number.
    pub id: String,
    /// Where it went.
    pub destination: String,
    /// The asset.
    pub asset: String,
    /// The amount, in the network's unit.
    pub amount: String,
}

/// How an operation was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The result body's JSON, as the module returns it: the platform checks it, signs it and sends it on.
    pub body: Vec<u8>,
    /// The entry the operation made in the books, if it changed them.
    pub entry: Option<Entry>,
    /// The movements on public networks it made.
    pub movements: Vec<Movement>,
}

/// A stand-in under a [`Spec`], answering as scripts say.
pub struct Simulated {
    spec: Spec,
    context: SuiteContext,
    provider: Box<dyn Standin>,
    applied: usize,
    /// The transactions of the real movements it has served, so a repeat of one, which moves nothing, makes no
    /// second entry in the journal.
    seen: BTreeSet<String>,
    /// The entries its books hold, in order: what a rebuild replays.
    log: Vec<Entry>,
    /// The sessions the world named, which it was told of ([`Simulated::open_sessions`]).
    opened: BTreeSet<String>,
}

impl Simulated {
    /// The simulated provider `spec` names, with empty books.
    pub fn new(spec: Spec, context: &SuiteContext) -> Self {
        let provider = spec.make(context);
        Self {
            spec,
            context: context.clone(),
            provider,
            applied: 0,
            seen: BTreeSet::new(),
            log: Vec::new(),
            opened: BTreeSet::new(),
        }
    }

    /// Its identity.
    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// Tells it of each of `sessions`, the sessions the holder's register issued (`RoleHarness::open_session`,
    /// `T-024-21`).
    pub fn open_sessions(&mut self, sessions: &[String]) {
        for session in sessions {
            self.provider.open_session(session);
            self.opened.insert(session.clone());
        }
    }

    /// Answers `operation` as `behaviour` says ([`Simulated::answer`]), the holder's register standing as the world
    /// holds it: `sessions`, the sessions it issued, which the provider is told of first.
    ///
    /// Where the world names no session, as a production world, such as the core host's, holds no such state
    /// (`T-030-16`, the engineer's ruling item 11), a withdrawal's session is taken as the holder's for that operation
    /// only: the provider is told of it, answers, and forgets it, so nothing is kept between operations. A withdrawal
    /// that names no session is answered as before, its dry run refused; and where the world names sessions, a session
    /// it doesn't name is another session, refused as the role suite's probe expects (`REQ-CAT-4`).
    pub fn answer_in(
        &mut self,
        operation: &Statement<Operation>,
        behaviour: &Behaviour,
        sessions: &[String],
    ) -> Answer {
        self.open_sessions(sessions);
        let taken = match &operation.statement {
            Operation::Withdrawal(w) if sessions.is_empty() => w.session.clone(),
            _ => None,
        }
        .filter(|session| *session != self.context.session && !self.opened.contains(session));
        if let Some(session) = &taken {
            self.provider.open_session(session);
        }
        let answer = self.answer(operation, behaviour);
        if let Some(session) = &taken {
            self.provider.close_session(session);
        }
        answer
    }

    /// Its advertisement, as the stand-in signs it.
    pub fn advertisement(&self) -> Received<Advertisement> {
        self.provider.advertisement()
    }

    /// The fingerprint of its books.
    pub fn state(&self) -> String {
        self.provider.state()
    }

    /// How many entries of the journal its books hold.
    pub fn applied(&self) -> usize {
        self.applied
    }

    /// Records that its books took one more entry of the journal.
    pub fn applied_one(&mut self) {
        self.applied += 1;
    }

    /// Forgets how much of the journal its books hold, so the next operation replays it: after an entry that
    /// couldn't be written, the books hold what the journal doesn't.
    pub fn diverged(&mut self) {
        self.applied = usize::MAX;
    }

    /// Hands the provider the hooks the role suite drives: the next real operation ends with outcome unknown.
    pub fn force_outcome_unknown(&mut self) -> bool {
        self.provider.force_outcome_unknown()
    }

    /// Hands the provider the hooks the role suite drives: the next real operation ends with outcome unknown, and failed.
    pub fn force_outcome_unknown_then_failure(&mut self) -> bool {
        self.provider.force_outcome_unknown_then_failure()
    }

    /// Hands the provider the hooks the role suite drives: the next real operation fails.
    pub fn force_failure(&mut self) -> bool {
        self.provider.force_failure()
    }

    /// The internal steps the provider took to serve what its books hold, in order (`REQ-CAT-21`): how it served its
    /// segments, which the route doesn't show.
    pub fn internal_steps(&self) -> Vec<String> {
        self.provider.internal_steps()
    }

    /// Hands the provider the hooks the role suite drives: the reversed credit arrived.
    pub fn credit_reversal(
        &mut self,
        segment: &str,
        node: &str,
        asset: &str,
        amount: &str,
    ) -> bool {
        self.provider.credit_reversal(segment, node, asset, amount)
    }

    /// Puts the books back to the journal's: a fresh stand-in, with every entry replayed into it. Replay is
    /// deterministic: the same entries give the same books.
    pub fn restore(&mut self, journal: &[Entry]) {
        self.replay(journal.to_vec());
        self.applied = journal.len();
    }

    /// Makes the books those of `entries`, replayed into a fresh stand-in.
    fn replay(&mut self, entries: Vec<Entry>) {
        self.provider = self.spec.make(&self.context);
        self.seen.clear();
        self.log.clear();
        self.opened.clear();
        for entry in entries {
            self.answer(&entry.operation, &entry.behaviour);
        }
    }

    /// Answers `operation` as `behaviour` says. The books change as the answer says they did: a refusal changes
    /// nothing, and the entry is returned for the journal.
    pub fn answer(&mut self, operation: &Statement<Operation>, behaviour: &Behaviour) -> Answer {
        let refusing = matches!(
            behaviour.act,
            Act::Refuse | Act::RefuseLifting | Act::RefuseWaitingOnThePerson
        );
        if refusing {
            let mut body =
                serde_json::to_value(refusal_to(&operation.statement, behaviour.act_class()))
                    .expect("a result serialises");
            if let (Act::RefuseLifting, Some(lifts_at)) = (behaviour.act, &behaviour.lifts_at) {
                body["outcome"]["refusal"]["lifts_at"] = lifts_at.as_str().into();
            }
            return Answer {
                body: serde_json::to_vec(&body).expect("a result serialises"),
                entry: None,
                movements: Vec::new(),
            };
        }
        if behaviour.untold {
            let mut body = serde_json::to_value(refusal_to(
                &operation.statement,
                crate::role::stand_in::RefusalClass::Final,
            ))
            .expect("a result serialises");
            body["outcome"] = serde_json::json!({ "status": "unknown" });
            return Answer {
                body: serde_json::to_vec(&body).expect("a result serialises"),
                entry: None,
                movements: Vec::new(),
            };
        }
        // A status question moves nothing: the provider answers with its own result of the transaction asked about, as
        // its books hold it, or says it knows none (`REQ-ORD-1`, `T-013-11`'s query, `T-020-47`).
        if let Operation::StatusQuery(q) = &operation.statement {
            use serde_json::json;
            // The provider states what its books hold now, when it is asked: the result it nests, and each piece of evidence
            // in it, are made at the question's time, Core's clock when it asked (`F-024`, `T-020-48`'s review, S4), not at
            // the stand-ins' fixed time, which is before any move a scenario makes.
            let outcome = match self.provider.status(&q.about) {
                Some(result) => {
                    let mut stated =
                        serde_json::to_value(result.statement()).expect("a result serialises");
                    made_now(&mut stated, &operation.made_at);
                    if let Some(instruction) = &behaviour.payer_instruction
                        && stated["statement"]["kind"] == "withdrawal"
                    {
                        stated["statement"]["outcome"] = json!({ "status": "unknown" });
                        stated["statement"]["payer_instruction"] =
                            serde_json::to_value(instruction).expect("an instruction serialises");
                    }
                    json!({ "status": "answered", "result": stated })
                }
                None => json!({ "status": "not_known" }),
            };
            let body = json!({
                "kind": "status_query",
                "transaction": q.transaction,
                "about": q.about,
                "outcome": outcome,
            });
            return Answer {
                body: serde_json::to_vec(&body).expect("a result serialises"),
                entry: None,
                movements: Vec::new(),
            };
        }
        // The question of a private node's record moves nothing: the provider that serves in the node answers with its
        // own record of the segments its books hold, nested in its answer for the platform to sign; it says it holds none
        // where its books hold no segment inside the node; any other provider refuses it (`REQ-ORD-41`, `T-020-58`).
        if let Operation::InnerSegmentsQuery(q) = &operation.statement {
            let body = self.inner_segments(operation, q);
            return Answer {
                body: serde_json::to_vec(&body).expect("a result serialises"),
                entry: None,
                movements: Vec::new(),
            };
        }
        // A hold request moves nothing: a reserve that declares it answers them holds the quote asked, its own hold of
        // exactly the request's transaction, record, candidate and whom it is for, until the validity asked, nested in
        // its answer for the platform to sign; any other refuses it (`REQ-QTE-15`, `T-020-56`).
        if let Operation::Hold(h) = &operation.statement {
            let body = match self.hold(operation, h) {
                Some(hold) => serde_json::json!({
                    "kind": "hold",
                    "transaction": h.transaction,
                    "outcome": { "status": "held", "hold": hold },
                }),
                None => serde_json::to_value(refusal_to(
                    &operation.statement,
                    crate::role::stand_in::RefusalClass::Final,
                ))
                .expect("a result serialises"),
            };
            return Answer {
                body: serde_json::to_vec(&body).expect("a result serialises"),
                entry: None,
                movements: Vec::new(),
            };
        }
        // A hand-on start request moves nothing: the reserve that holds the value starts the linked order's route from it,
        // with its own record of exactly the request's fields and a reference of its own, nested in its answer for the
        // platform to sign; a reserve that doesn't says it holds no such value (Shape A, `REQ-ORD-16`).
        if let Operation::HandOnStart(q) = &operation.statement {
            let body = self.hand_on_start(operation, q);
            return Answer {
                body: serde_json::to_vec(&body).expect("a result serialises"),
                entry: None,
                movements: Vec::new(),
            };
        }
        let before = self.provider.state();
        let mut credited = false;
        if behaviour.reversal_credited
            && let Operation::ReversalConfirmation(c) = &operation.statement
        {
            // The reserve's node the value is shown back at: its private one, or its ledger where that is a public node.
            let node = self
                .provider
                .advertisement()
                .into_statement()
                .statement
                .private_nodes
                .first()
                .cloned()
                .unwrap_or_else(|| self.spec.ledger());
            // A credit that arrived short (`T-024-23`) is less than the segment took in, so the reserve is asked about
            // an amount that never arrived.
            let arrived = match behaviour.delivery {
                Delivery::Short { bps } => {
                    short_of(&c.amount, bps).unwrap_or_else(|| c.amount.clone())
                }
                _ => c.amount.clone(),
            };
            self.provider
                .credit_reversal(&c.segment, &node, &c.asset, &arrived);
            credited = true;
        }
        // A hook is armed for a real movement alone: the stand-in disarms it only when a movement succeeds or
        // fails, and an operation that isn't one would leave it for the next.
        let armed = real_movement(&operation.statement)
            && matches!(behaviour.act, Act::Unknown | Act::Fail);
        if armed {
            match behaviour.act {
                Act::Unknown if behaviour.unknown_then_fails => {
                    self.provider.force_outcome_unknown_then_failure();
                }
                Act::Unknown => {
                    self.provider.force_outcome_unknown();
                }
                _ => {
                    self.provider.force_failure();
                }
            }
        }
        let received = self.provider.handle(operation);
        // The books changed where an operation moved value for the first time, or where the fingerprint says they
        // did, as an exchange's repeat does, or where a credit came in.
        let first = real_movement(&operation.statement)
            && transaction_of(&operation.statement).is_some_and(|t| self.seen.insert(t));
        let changed = credited || first || self.provider.state() != before;
        let mut body =
            serde_json::to_value(&received.statement().statement).expect("a result serialises");
        // Whether the hook did what it was armed for. Where it didn't, the operation was one the stand-in answered
        // without moving, a refusal or a repeat, and the hook is still armed in it: the books are rebuilt without it,
        // and the entry says the operation was answered as the role asks.
        let consumed = match behaviour.act {
            Act::Unknown => body["outcome"]["status"] == "unknown",
            _ => body["outcome"]["status"] == "failed",
        };
        if matches!(operation.statement, Operation::Reversal(_)) {
            deliver_reversal(&mut body, behaviour.delivery);
        } else {
            deliver(&mut body, behaviour.delivery);
        }
        show_fault(&mut body, behaviour.fault);
        if let Some(instruction) = &behaviour.payer_instruction
            && matches!(operation.statement, Operation::Withdrawal(_))
            && real_movement(&operation.statement)
        {
            body["payer_instruction"] =
                serde_json::to_value(instruction).expect("an instruction serialises");
        }
        valid_from_the_question(&mut body, &operation.made_at);
        if let Some(fee) = &behaviour.terms {
            self.hand_back_terms(operation, &mut body, fee);
        }
        // A repeat that changed nothing sends no movement again: a network that reorged the first would take it
        // as a new one in another block.
        let mut movements = if behaviour.unrecorded || !changed {
            Vec::new()
        } else {
            movements_made(
                &operation.statement,
                &body,
                Some(&self.provider.advertisement().into_statement().statement),
            )
        };
        // A deposit out to a rail its reserve's publisher declares private leaves no movement on the rail, which no public
        // network serves: the movement into it is the public node's the deposit started at, on the network that node
        // is, under the deposit's own transaction (`AC-34`, `T-024-05`).
        if movements.is_empty()
            && !behaviour.unrecorded
            && changed
            && let rutent_contracts::provider_role::Operation::Deposit(deposit) =
                &operation.statement
            && (shape_of(&self.spec.provider).rail_private
                || the_rail_is_private_and_the_ledger_is_public(
                    Some(&self.provider.advertisement().into_statement().statement),
                    &deposit.destination.network,
                    &deposit.origin,
                ))
        {
            let mut into = deposit.clone();
            into.destination.network.clone_from(&deposit.origin);
            movements = movements_made(
                &rutent_contracts::provider_role::Operation::Deposit(into),
                &body,
                None,
            );
        }
        if behaviour.charge_misplaced {
            misplace_the_charge(&operation.statement, &body, &mut movements);
        }
        let would = movements_made(
            &operation.statement,
            &body,
            Some(&self.provider.advertisement().into_statement().statement),
        );
        name_the_public_transaction(
            &operation.statement,
            &mut body,
            &would,
            !movements.is_empty(),
            (behaviour.unreported, behaviour.reports.as_deref()),
        );
        let leaked = armed && !consumed;
        let entry = changed.then(|| Entry {
            operation: operation.clone(),
            behaviour: if leaked {
                Behaviour {
                    act: Act::Answer,
                    ..behaviour.clone()
                }
            } else {
                behaviour.clone()
            },
        });
        if let Some(entry) = &entry {
            self.log.push(entry.clone());
        }
        if leaked {
            let log = std::mem::take(&mut self.log);
            self.replay(log);
        }
        Answer {
            body: serde_json::to_vec(&body).expect("a result serialises"),
            entry,
            movements,
        }
    }
}

impl Simulated {
    /// The statement envelope a stand-in nests in its answer in its own name, of `shape`, about `statement`: in its
    /// deployment and protocol version, made when the operation was, with a placeholder signature under its statements
    /// key, which the platform replaces with the provider's own (`T-014-05`).
    fn nested(&self, operation: &Statement<Operation>, shape: &str, statement: Value) -> Value {
        let advertised = self.provider.advertisement().into_statement().statement;
        let key = advertised
            .keys
            .iter()
            .find(|k| k.purpose == rutent_contracts::provider_role::KeyPurpose::Statements)
            .map(|k| k.public_key.as_str().to_owned())
            .unwrap_or_default();
        serde_json::json!({
            "deployment": self.context.deployment,
            "protocol_version": self.context.protocol_version,
            "shape": shape,
            "maker": self.spec.provider,
            "made_at": operation.made_at,
            "signature": {
                "scheme": "ed25519",
                "key": key,
                "value": crate::role::placeholder_signature(),
            },
            "statement": statement,
        })
    }

    /// The answer to the question of a private node's record: this provider's own record of the segments its books hold
    /// inside its node, as the publisher states it (`REQ-ORD-41`, `REQ-ORD-3`), nested for the platform to sign; `not_known` where its books
    /// hold none; a final refusal where it isn't the provider asked or doesn't serve in the node.
    fn inner_segments(
        &self,
        operation: &Statement<Operation>,
        question: &rutent_contracts::provider_role::InnerSegmentsQuery,
    ) -> Value {
        let node = self.spec.private_nodes().into_iter().next();
        if question.provider != self.spec.provider || node.as_deref() != Some(&question.node) {
            return serde_json::to_value(refusal_to(
                &operation.statement,
                crate::role::stand_in::RefusalClass::Final,
            ))
            .expect("a result serialises");
        }
        let segments: Vec<RecordedInner> = recorded_segments(&self.spec, &self.context, &self.log)
            .into_iter()
            // Only the segments the question is about: never the provider's whole book of its node (`T-020-58`, M2).
            .filter(|s| question.about.contains(&s.transaction))
            .map(|s| RecordedInner {
                transaction: s.transaction,
                asset_in: s.asset_in,
                amount_in: s.amount_in,
                asset_out: s.asset_out,
                amount_out: s.amount_out,
                fee: s.fee,
            })
            .collect();
        let outcome = if segments.is_empty() {
            serde_json::json!({ "status": "not_known" })
        } else {
            let record = self.nested(
                operation,
                INNER_SEGMENTS_SHAPE,
                serde_json::to_value(InnerSegments {
                    node: question.node.clone(),
                    publisher: self.spec.publisher(),
                    standing: Standing::PublishersWord,
                    segments,
                })
                .expect("a record serialises"),
            );
            serde_json::json!({ "status": "answered", "record": record })
        };
        serde_json::json!({
            "kind": "inner_segments_query",
            "transaction": question.transaction,
            "node": question.node,
            "outcome": outcome,
        })
    }

    /// The answer to a hand-on start request: the reserve's own record of the start where it starts routes, is the
    /// reserve asked, and holds the value the request names, with a reference of its own for the transaction asked;
    /// `not_held` otherwise. The reserve keeps its books by the transaction of each operation it carried out (design
    /// note 8.4.2), so it holds the value only where `into` is one it served: a request that names the segment's id,
    /// or any transaction it never ran, is `not_held`. Nothing of the request is taken on trust.
    fn hand_on_start(
        &self,
        operation: &Statement<Operation>,
        request: &rutent_contracts::provider_role::HandOnStart,
    ) -> Value {
        let starts = self.spec.role == Role::Reserve
            && shape_of(&self.spec.provider).starts
            && request.provider == self.spec.provider
            && self.seen.contains(&request.into);
        let outcome = if starts {
            let mut record = serde_json::json!({
                "transaction": request.transaction,
                "provider": request.provider,
                "node": request.node,
                "asset": request.asset,
                "amount": request.amount,
                "from_order": request.from_order,
                "into": request.into,
                "to_order": request.to_order,
                "reference": format!("{}-start-{}", self.spec.provider, request.transaction),
            });
            if let Some(account) = &request.account {
                record["account"] = account.clone().into();
            }
            serde_json::json!({
                "status": "started",
                "record": self.nested(
                    operation,
                    rutent_contracts::provider_role::RESERVE_RECORD_SHAPE,
                    record,
                ),
            })
        } else {
            serde_json::json!({ "status": "refused", "refusal": { "class": "not_held" } })
        };
        serde_json::json!({
            "kind": "hand_on_start",
            "transaction": request.transaction,
            "outcome": outcome,
        })
    }

    /// The reserve's hold of what `request` asks, where it declares that it answers hold requests and is the reserve
    /// asked; `None` otherwise.
    fn hold(
        &self,
        operation: &Statement<Operation>,
        request: &rutent_contracts::provider_role::HoldRequest,
    ) -> Option<Value> {
        let shape = shape_of(&self.spec.provider);
        let answers = self.spec.role == Role::Reserve
            && shape.holds
            && request.provider == self.spec.provider;
        // A reserve holding briefly holds no later than its own limit from when it was asked (`T-020-57`).
        let valid_until = shape
            .holds_for
            .and_then(|seconds| later_by(&operation.made_at, seconds))
            .filter(|brief| seconds_of(brief) < seconds_of(&request.valid_until))
            .unwrap_or_else(|| request.valid_until.clone());
        answers.then(|| {
            self.nested(
                operation,
                rutent_contracts::provider_role::HOLD_SHAPE,
                serde_json::json!({
                    "transaction": request.transaction,
                    "record": request.record,
                    "candidate": request.candidate,
                    "for": request.held_for,
                    "valid_until": valid_until,
                }),
            )
        })
    }

    /// Nests in `body`, its answer to `operation`, its terms for the tuple asked, stating `fee`, where `operation` is a
    /// dry run it accepted of a tuple it advertises whose ends hold one asset (`T-020-56`).
    fn hand_back_terms(
        &self,
        operation: &Statement<Operation>,
        body: &mut Value,
        fee: &rutent_contracts::provider_role::FeeFormula,
    ) {
        if body["outcome"]["status"] != "dry_run_accepted" {
            return;
        }
        let Some(tuple) = self.tuple_asked(&operation.statement) else {
            return;
        };
        let terms = self.nested(
            operation,
            rutent_contracts::provider_role::TERMS_SHAPE,
            serde_json::json!({ "tuple": tuple, "fee": fee }),
        );
        body["outcome"]["terms"] = terms;
    }

    /// The tuple a dry run asks about, as terms name it: the provider, and each end's node with its asset in its unit
    /// there, as the provider advertises it. A reserve's withdrawal or deposit, a ramp's transfer, or an exchange's conversion; `None` for any
    /// other operation, a real one, or a tuple it doesn't advertise.
    fn tuple_asked(&self, operation: &Operation) -> Option<Value> {
        use rutent_contracts::provider_role::NodeRef;
        let advertised = self.provider.advertisement().into_statement().statement;
        let end = |node: Value, asset: &str, decimals: u8| serde_json::json!({ "node": node, "asset": { "id": asset, "decimals": decimals } });
        let (origin, destination, asset) = match operation {
            Operation::Withdrawal(o) if o.dry_run => (
                NodeRef::Outer(o.origin.clone()),
                NodeRef::Inner(o.destination.clone()),
                &o.asset,
            ),
            Operation::Deposit(o) if o.dry_run => (
                NodeRef::Inner(o.origin.clone()),
                NodeRef::Outer(o.destination.clone()),
                &o.asset,
            ),
            Operation::Transfer(o) if o.dry_run => {
                let tuple = advertised.offers.ramp.as_ref()?.tuples.iter().find(|t| {
                    t.origin == o.origin && t.destination == o.destination && t.asset == o.asset
                })?;
                return Some(serde_json::json!({
                    "provider": self.spec.provider,
                    "from": end(o.origin.clone().into(), &o.asset, tuple.decimals.origin),
                    "to": end(o.destination.clone().into(), &o.asset, tuple.decimals.destination),
                }));
            }
            // A conversion at the exchange's node: the tuple's two ends are both at it, in the assets taken in and given
            // out, each in its unit there (`T-030-16`, the review of #453, M1: Core prices an exchange's tuple from
            // signed terms alone).
            Operation::Conversion(c) if c.dry_run => {
                let tuple = advertised
                    .offers
                    .exchange
                    .as_ref()?
                    .tuples
                    .iter()
                    .find(|t| t.node == c.node && t.from.id == c.from && t.to.id == c.to)?;
                let node = serde_json::to_value(NodeRef::Inner(c.node.clone())).ok()?;
                return Some(serde_json::json!({
                    "provider": self.spec.provider,
                    "from": end(node.clone(), &c.from, tuple.from.decimals),
                    "to": end(node, &c.to, tuple.to.decimals),
                }));
            }
            _ => return None,
        };
        let tuple = advertised
            .offers
            .reserve
            .as_ref()?
            .tuples
            .iter()
            .find(|t| t.origin == origin && t.destination == destination && &t.asset == asset)?;
        Some(serde_json::json!({
            "provider": self.spec.provider,
            "from": end(serde_json::to_value(&origin).ok()?, asset, tuple.decimals.origin),
            "to": end(serde_json::to_value(&destination).ok()?, asset, tuple.decimals.destination),
        }))
    }
}

impl Behaviour {
    fn act_class(&self) -> crate::role::stand_in::RefusalClass {
        use crate::role::stand_in::RefusalClass;
        match self.act {
            Act::RefuseLifting => RefusalClass::LiftsAtKnownTime,
            Act::RefuseWaitingOnThePerson => RefusalClass::WaitsOnPerson,
            _ => RefusalClass::Final,
        }
    }
}

/// A provider's own statement `stated`, and each piece of evidence in its outcome that states when it was made, made
/// at `at`: what it says is said now.
fn made_now(stated: &mut serde_json::Value, at: &str) {
    stated["made_at"] = at.into();
    if let Some(pieces) = stated["statement"]["outcome"]["evidence"].as_array_mut() {
        for piece in pieces {
            if piece.get("made_at").is_some() {
                piece["made_at"] = at.into();
            }
        }
    }
}

/// The operator's statement carrying `statement`, a provider-role operation as JSON, in `context`: what the platform
/// hands a module.
pub fn operation(context: &SuiteContext, statement: Value) -> Statement<Operation> {
    serde_json::from_value(serde_json::json!({
        "deployment": context.deployment,
        "protocol_version": context.protocol_version,
        "shape": rutent_contracts::provider_role::OPERATION_SHAPE,
        "maker": context.operator,
        "made_at": "2026-11-09T00:00:00Z",
        "signature": {
            "scheme": "ed25519",
            "key": context.deployment.operator_key,
            "value": crate::role::placeholder_signature(),
        },
        "statement": statement,
    }))
    .expect("an operator's statement carrying an operation")
}

/// An operation's kind, as its statement names it, and whether it is a dry run: what a script is read under.
pub fn kind_of(operation: &Operation) -> (String, bool) {
    let value = serde_json::to_value(operation).expect("an operation serialises");
    (
        value["kind"].as_str().unwrap_or_default().to_owned(),
        value["dry_run"].as_bool().unwrap_or(false),
    )
}

/// Whether `operation` moves value for real: a withdrawal, deposit, transfer or conversion that isn't a dry run,
/// or a reversal.
fn real_movement(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::Withdrawal(_)
            | Operation::Deposit(_)
            | Operation::Transfer(_)
            | Operation::Conversion(_)
    ) && !kind_of(operation).1
        || matches!(operation, Operation::Reversal(_))
}

/// Records a one-piece movement with its charge on the wrong side ([`Behaviour::charge_misplaced`]): what a
/// withdrawal took in less its charge, or what a deposit or a transfer states giving out, its charge within it.
fn misplace_the_charge(operation: &Operation, result: &Value, movements: &mut [Movement]) {
    let [moved] = movements else {
        return;
    };
    let outcome = &result["outcome"];
    let number = |name: &str| outcome[name].as_str().and_then(|a| a.parse::<u128>().ok());
    let wrong = match operation {
        Operation::Withdrawal(_) => number("amount_in")
            .zip(
                outcome["fee"]["amount"]
                    .as_str()
                    .and_then(|a| a.parse::<u128>().ok()),
            )
            .map(|(entered, fee)| entered.saturating_sub(fee)),
        Operation::Deposit(_) | Operation::Transfer(_) => number("amount_out"),
        _ => None,
    };
    if let Some(wrong) = wrong {
        moved.amount = wrong.to_string();
    }
}

/// How long `sim-reserve-holding-briefly` holds a quote, at most, from when it was asked (`T-020-57`).
pub const BRIEF_HOLD_SECONDS: u64 = 60;

/// The seconds since 1970 of `time`, an RFC 3339 time in UTC (`…Z`), its fraction dropped; `None` for any other.
fn seconds_of(time: &str) -> Option<i64> {
    let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let clock = clock.split('.').next()?;
    let mut c = clock.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (h, min, sec) = (c.next()??, c.next()??, c.next()??);
    // Days from the civil date (H. Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3_600 + min * 60 + sec)
}

/// `time`, an RFC 3339 time in UTC, `seconds` later, to the whole second, written `YYYY-MM-DDTHH:MM:SSZ`.
fn later_by(time: &str, seconds: u64) -> Option<String> {
    let total = seconds_of(time)?.checked_add(i64::try_from(seconds).ok()?)?;
    let (days, rest) = (total.div_euclid(86_400), total.rem_euclid(86_400));
    // The civil date of a day count (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    ))
}

/// How long a dry run's answer holds from its question, where the stand-in's own fixed validity has passed by then.
pub const DRY_RUN_VALID_SECONDS: u64 = 3_600;

/// Holds a dry run's answer valid from its question (`T-030-16`, part 4a): the stand-ins state a fixed `valid_until`,
/// which a question asked after it, on a deployment's own clock rather than a scenario's, would find already passed, and
/// no quote could be made from it. Where the answer's validity ends before `asked`, the question's time, it ends
/// [`DRY_RUN_VALID_SECONDS`] after it; a question asked before the fixed time, as every scenario's is, keeps it.
fn valid_from_the_question(body: &mut Value, asked: &str) {
    let Some(valid_until) = body["outcome"]["valid_until"].as_str() else {
        return;
    };
    if let (Some(until), Some(at)) = (seconds_of(valid_until), seconds_of(asked))
        && until < at
        && let Some(later) = later_by(asked, DRY_RUN_VALID_SECONDS)
    {
        body["outcome"]["valid_until"] = later.into();
    }
}

/// `amount` less `bps` basis points of it, where it is a number.
fn short_of(amount: &str, bps: u16) -> Option<String> {
    let whole = amount.parse::<u128>().ok()?;
    Some((whole - whole * u128::from(bps.min(10_000)) / 10_000).to_string())
}

/// Applies a delivery to a reversal's result: a settled one states the value back, and a short delivery states less of
/// it than the segment took in (`T-024-23`). A reversal moves no pieces and gives out nothing, so nothing else changes.
fn deliver_reversal(body: &mut Value, delivery: Delivery) {
    let Delivery::Short { bps } = delivery else {
        return;
    };
    let Some(outcome) = body.get_mut("outcome") else {
        return;
    };
    if outcome["status"] != "succeeded" {
        return;
    }
    if let Some(short) = outcome["amount"].as_str().and_then(|a| short_of(a, bps)) {
        outcome["amount"] = Value::from(short);
    }
}

/// Sets the fault a failed result shows (`T-024-23`): only a result that failed names one.
fn show_fault(body: &mut Value, fault: Option<rutent_contracts::provider_role::Fault>) {
    let Some(fault) = fault else {
        return;
    };
    let Some(outcome) = body.get_mut("outcome") else {
        return;
    };
    if outcome["status"] == "failed" {
        outcome["fault"] = serde_json::to_value(fault).expect("a fault serialises");
    }
}

/// Applies a delivery to a result's JSON: only a succeeded outcome delivers anything.
fn deliver(body: &mut Value, delivery: Delivery) {
    let Some(outcome) = body.get_mut("outcome") else {
        return;
    };
    if outcome["status"] != "succeeded" {
        return;
    }
    match delivery {
        Delivery::Full => {}
        Delivery::Short { bps } => {
            let Some(out) = outcome["amount_out"]
                .as_str()
                .and_then(|a| a.parse::<u128>().ok())
            else {
                return;
            };
            let kept = out - out * u128::from(bps.min(10_000)) / 10_000;
            outcome["amount_out"] = Value::from(kept.to_string());
        }
        Delivery::Pieces { count } => {
            let count = count.clamp(2, 8);
            let Some(first) = outcome["evidence"].get(0).cloned() else {
                return;
            };
            let reference = first["reference"].as_str().unwrap_or_default().to_owned();
            let pieces: Vec<Value> = (1..=count)
                .map(|i| {
                    let mut piece = first.clone();
                    piece["reference"] = Value::from(format!("{reference}.{i}"));
                    piece
                })
                .collect();
            outcome["evidence"] = Value::Array(pieces);
        }
    }
}

/// The simulated network's hash of the transaction an operation ran under (`T-031-09`): the on-chain transaction its
/// provider names as its public transaction, in the canonical spelling.
pub fn public_hash(transaction: &str) -> String {
    crate::role::stand_in::transaction_hash(transaction)
}

/// The id of the `n`th movement, counted from zero, the operation run under `transaction` made on a public network: its
/// transaction's hash and the movement's position among its logs, the canonical spelling an EVM network's reader gives
/// (`T-031-03`, `T-031-09`).
pub fn movement_id(transaction: &str, n: usize) -> String {
    format!("{}:{n}", public_hash(transaction))
}

/// A public node's holding account's address on its network, as the simulated world registers it and its stand-ins
/// deliver to it (`T-031-09`): the node's own name, which no other node's account holds.
pub fn holding_address(node: &str) -> String {
    node.to_owned()
}

/// Names, in a succeeded result, the on-chain transaction its movements on a public network are in (`T-031-09`):
/// [`public_hash`] of the operation's transaction, which the world's movements' ids are under, in place of what the
/// stand-in named. A result that moved nothing on a public network names none, and one whose behaviour leaves it
/// unreported (a provider's defect certification catches) names none either; one whose behaviour reports another's
/// names that. A reversal names the one its value came back under.
fn name_the_public_transaction(
    operation: &Operation,
    body: &mut Value,
    would: &[Movement],
    recorded: bool,
    (unreported, reports): (bool, Option<&str>),
) {
    let Some(outcome) = body.get_mut("outcome").and_then(Value::as_object_mut) else {
        return;
    };
    if outcome.get("status").and_then(Value::as_str) != Some("succeeded") {
        return;
    }
    let reversal = matches!(operation, Operation::Reversal(_));
    let moved = reversal || recorded || !would.is_empty();
    if let Some(hash) = reports {
        outcome.insert(
            "public_transaction".to_owned(),
            serde_json::json!({ "hash": hash }),
        );
        return;
    }
    match transaction_of(operation) {
        Some(transaction) if moved && !unreported => {
            outcome.insert(
                "public_transaction".to_owned(),
                serde_json::json!({ "hash": public_hash(&transaction) }),
            );
        }
        _ => {
            outcome.remove("public_transaction");
        }
    }
}

/// The movements on public networks an operation made, from its result: none unless it succeeded. A result with
/// several evidence pieces made as many movements in one transaction, [`movement_id`] each, which split what it moved. What the
/// network moved is what a public node saw: value entering a reserve from a public network is what entered, its
/// charge included (`amount_in`); value leaving onto one is what arrives, a gross segment's `amount_out` less its
/// charge. Without the advertisement's terms a tuple counts as net.
pub fn movements_of(operation: &Operation, result: &Value) -> Vec<Movement> {
    movements_made(operation, result, None)
}

/// [`movements_of`], knowing from `advertisement` whether the tuple the operation ran through reports gross.
pub fn movements_made(
    operation: &Operation,
    result: &Value,
    advertisement: Option<&rutent_contracts::provider_role::Advertisement>,
) -> Vec<Movement> {
    let outcome = &result["outcome"];
    if outcome["status"] != "succeeded" {
        return Vec::new();
    }
    let number = |name: &str| outcome[name].as_str().and_then(|a| a.parse::<u128>().ok());
    let Some(given_out) = number("amount_out") else {
        return Vec::new();
    };
    // What the network moved: what entered a reserve from a public network, or what arrives onto one.
    let out = match operation {
        // What entered with its charge, always: the network moved it before the reserve credited anything, so a result
        // rewritten to deliver short is the reserve crediting less inside its own ledger.
        Operation::Withdrawal(_) => match number("amount_in") {
            Some(entered) => entered,
            None => return Vec::new(),
        },
        Operation::Deposit(_) | Operation::Transfer(_) => {
            match arriving(operation, outcome, given_out, advertisement) {
                Some(arrives) => arrives,
                None => return Vec::new(),
            }
        }
        _ => given_out,
    };
    let operation_json = serde_json::to_value(operation).expect("an operation serialises");
    let text = |name: &str| operation_json[name].as_str().unwrap_or_default().to_owned();
    let (network, destination, asset) = match operation {
        // A withdrawal from a rail its publisher declares private into a ledger that is a public node enters the
        // network of the node's own name (the network its movement is read on, `REQ-CAT-22`), at the node's holding
        // account; one from a public rail is on that rail.
        Operation::Withdrawal(w)
            if the_rail_is_private_and_the_ledger_is_public(
                advertisement,
                &w.origin.network,
                &w.destination,
            ) =>
        {
            (
                w.destination.clone(),
                holding_address(&w.destination),
                w.asset.clone(),
            )
        }
        Operation::Withdrawal(w) => (
            w.origin.network.clone(),
            format!("{}-ledger", text("provider")),
            w.asset.clone(),
        ),
        // A deposit to a beneficiary delivers to it; one that leaves the value at a public node delivers it to the
        // node's holding account (`T-031-09`).
        Operation::Deposit(d) => (
            d.destination.network.clone(),
            d.inputs
                .get("beneficiary.bank_account")
                .or_else(|| d.inputs.get("beneficiary.address"))
                .cloned()
                .unwrap_or_else(|| holding_address(&d.destination.network)),
            d.asset.clone(),
        ),
        // A transfer leaves the value at a node, never at the route's end, which only a part's final deposit reaches
        // (`DEC-13`): it delivers it to the node's holding account (`T-031-09`).
        Operation::Transfer(t) => (
            t.destination.clone(),
            holding_address(&t.destination),
            t.asset.clone(),
        ),
        Operation::Conversion(c) => (
            c.node.clone(),
            format!("{}-pool", text("provider")),
            c.to.clone(),
        ),
        _ => return Vec::new(),
    };
    // Value moved into or within a private node is on no public network: its publisher's book records it.
    if advertisement.is_some_and(|ad| ad.private_nodes.contains(&network)) {
        return Vec::new();
    }
    let transaction = text("transaction");
    let pieces = outcome["evidence"].as_array().map_or(1, Vec::len).max(1);
    let each = out / pieces as u128;
    (0..pieces)
        .map(|i| Movement {
            network: network.clone(),
            id: movement_id(&transaction, i),
            destination: destination.clone(),
            asset: asset.clone(),
            amount: if i + 1 == pieces {
                out - each * (pieces as u128 - 1)
            } else {
                each
            }
            .to_string(),
        })
        .collect()
}

/// Whether `advertisement` declares `rail` a private node and `ledger` none: a reserve whose bank rail has no public record
/// and whose ledger is the operator's public node, so the movement into or out of the ledger is the one network the
/// ledger names records.
fn the_rail_is_private_and_the_ledger_is_public(
    advertisement: Option<&rutent_contracts::provider_role::Advertisement>,
    rail: &str,
    ledger: &str,
) -> bool {
    advertisement.is_some_and(|ad| {
        ad.private_nodes.iter().any(|n| n == rail) && !ad.private_nodes.iter().any(|n| n == ledger)
    })
}

/// One segment a provider on a private node served inside it, as its publisher records it (`REQ-ORD-41`, `DEC-24`):
/// the asset and amount in and out, and the fee.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InnerSegment {
    /// The transaction the segment ran under.
    pub transaction: String,
    /// The asset that came in.
    pub asset_in: String,
    /// How much came in.
    pub amount_in: String,
    /// The asset that went out.
    pub asset_out: String,
    /// How much went out.
    pub amount_out: String,
    /// The fee.
    pub fee: String,
}

/// The inner segments `journal` records, in order: one for each entry whose result succeeded, as the books were
/// kept (a delivery short of what was taken in shows in them, since the record is of what was delivered).
pub fn recorded_segments(
    spec: &Spec,
    context: &SuiteContext,
    journal: &[Entry],
) -> Vec<InnerSegment> {
    let mut replay = Simulated::new(spec.clone(), context);
    let mut recorded = Vec::new();
    for entry in journal {
        let answer = replay.answer(&entry.operation, &entry.behaviour);
        replay.applied += 1;
        let Ok(result) = serde_json::from_slice::<Value>(&answer.body) else {
            continue;
        };
        let outcome = &result["outcome"];
        if outcome["status"] != "succeeded" {
            continue;
        }
        let operation = serde_json::to_value(&entry.operation.statement).unwrap_or(Value::Null);
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let (asset_in, asset_out) = match operation["kind"].as_str() {
            Some("conversion") => (text(&operation["from"]), text(&operation["to"])),
            _ => (text(&operation["asset"]), text(&operation["asset"])),
        };
        recorded.push(InnerSegment {
            transaction: text(&operation["transaction"]),
            asset_in,
            amount_in: text(&outcome["amount_in"]),
            asset_out,
            amount_out: entry
                .behaviour
                .misrecorded_out
                .clone()
                .unwrap_or_else(|| text(&outcome["amount_out"])),
            fee: text(&outcome["fee"]["amount"]),
        });
    }
    recorded
}

/// The transaction an operation names, if it names one.
pub fn transaction_of(operation: &Operation) -> Option<String> {
    serde_json::to_value(operation).ok()?["transaction"]
        .as_str()
        .map(str::to_owned)
}

/// What arrives by a deposit or a transfer that gave out `given_out`: that less its charge, restated in the out unit,
/// where its tuple reports gross; as it stands otherwise.
fn arriving(
    operation: &Operation,
    outcome: &Value,
    given_out: u128,
    advertisement: Option<&rutent_contracts::provider_role::Advertisement>,
) -> Option<u128> {
    use rutent_contracts::provider_role::{NodeRef, Reporting, less_the_charge};
    let Some(ad) = advertisement else {
        return Some(given_out);
    };
    let (reporting, units) = match operation {
        Operation::Deposit(d) => ad.offers.reserve.as_ref()?.tuples.iter().find_map(|t| {
            (matches!(t.origin, NodeRef::Inner(_))
                && matches!(t.destination, NodeRef::Outer(_))
                && t.asset == d.asset)
                .then_some((
                    t.terms.reporting,
                    (t.decimals.origin, t.decimals.destination),
                ))
        })?,
        Operation::Transfer(x) => ad.offers.ramp.as_ref()?.tuples.iter().find_map(|t| {
            (t.origin == x.origin && t.destination == x.destination && t.asset == x.asset)
                .then_some((
                    t.terms.reporting,
                    (t.decimals.origin, t.decimals.destination),
                ))
        })?,
        _ => return Some(given_out),
    };
    if reporting != Reporting::Gross {
        return Some(given_out);
    }
    let fee = outcome["fee"]["amount"].as_str()?;
    less_the_charge(&given_out.to_string(), fee, units.0, units.1)?
        .parse()
        .ok()
}
