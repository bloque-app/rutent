//! The intake contract: Core's order intake on the core host's transport, the surface an integrator's SDK pins to
//! (`DEC-4`, `T-030-15`).
//!
//! An integrator opens a session and files an order and follows it through five calls, each a JSON body sent as
//! `POST /v1/<call>` on the core host's authenticated transport (`T-030-03`): `open_session`, `open`, `quote`,
//! `accept` and `told`. The contract is versioned
//! on its own, from 1.0.0, so Core's internal contract can change without moving an integrator: it names none of
//! Core's internal types or URNs, only provider-role's, router-api's and module-interface's. Its artefacts are the
//! JSON Schemas under `contracts/intake/schemas/`; `contracts/intake/README.md` lists every rule and where it is
//! enforced.
//!
//! # The requests
//!
//! No body names its caller: the transport takes the caller from its certificate, and holds every key under the party
//! the caller acts for.
//!
//! - [`OpenSessionRequest`] opens, through policy, the session an order names: its id, the account, the account's
//!   holder where it isn't the caller's party, and the latest it may end. It is told [`SessionTold`]: opened until a
//!   time, or refused with policy's class ([`SessionRefusal`]).
//! - [`OpenRequest`] files an order under the caller's own idempotency key, which is required: its parties, origin
//!   reserve, session, destination, the route asked for ([`RouteAsked`]), and any inputs and needs ([`Need`]). The
//!   same body again under the same key opens nothing and is told the first order; another body under it is refused
//!   ([`NotTold::Conflicting`]), with nothing recorded (`REQ-ORD-19`).
//! - [`QuoteRequest`] shows a quote for the order `open` gave.
//! - [`AcceptRequest`] accepts the quote shown, by its digest, with the destination's new owner where the order waits
//!   on it and a reserve's hold where the acceptance redeems one (`REQ-QTE-15`).
//! - [`ToldRequest`] asks what became of the order filed under a key, for a caller that lost its answer.
//! - [`AcceptLinkedRequest`] (#635) hands the value of a stuck part of the caller's own order on to a linked order, from
//!   the holding account where it rests, in the caller's open session, under the caller's floor, which is required. It
//!   names no amount: Core takes the value resting there from its own records. It is told a [`LinkedTold`].
//!
//! # The answers
//!
//! Each order call answers a [`Told`] (refused with no order, or an order and its [`Status`]) or a [`NotTold`] (why nothing
//! is told). The two are told apart by their tag, `told` or `not_told`. A quote shown is a [`Quote`] with its
//! [`Price`], line by line.
//!
//! # Rust is as strict as the schemas
//!
//! Every identifier, amount, time and digest is a checked newtype, optional fields refuse `null`, a list or map present
//! is never empty, every struct refuses unknown fields, and deserialising an [`OpenRequest`], a [`Quote`] or a [`Told`]
//! runs its `check`, which also enforces the rules JSON Schema can't state.

mod types;

pub use types::*;

/// The contract's version: the first `## ` heading of `contracts/intake/CHANGELOG.md`.
pub const VERSION: &str = "4.0.0";

/// A rule of the contract that a value breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation(pub &'static str);

impl core::fmt::Display for Violation {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)
    }
}

impl core::error::Error for Violation {}
