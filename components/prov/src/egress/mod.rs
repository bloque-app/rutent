//! The outside part's egress (`F-014`, `REQ-MDL-7`, `REQ-MDL-8`, ADR-0004).
//!
//! This is the credential proxy's egress, a `DEC-20` path: a change here reaches `main` only with the owner's
//! click.
//!
//! An outside part reaches only what its running declaration lists for the operation in flight. [`Egress`] makes
//! every check on each connection of an outbound call, the first and each redirect:
//!
//! - **The destination.** The scheme, the exact host and the port must be a destination the operation in flight
//!   lists. A redirect is followed only to one; plain `http` never is, since the contract's [`Scheme`] has no
//!   plain variant.
//! - **The address (`B-17`).** The host is resolved once per connection, through a [`NameResolver`]. Every
//!   address it gives must lie within the destination's declared addresses, and the [`Connector`] is handed the
//!   checked address, never the name to resolve again. A name re-resolved to an undeclared address between two
//!   calls, or between two hops of one, is refused, and that address receives nothing. No declared destination
//!   reaches a private address; the one exception is the host operator's own, an operator-named private
//!   destination ([`PrivateDestination`]), written in the host's settings and never in a declaration.
//! - **TLS (`B-18`).** The connector verifies the peer for the declared host. A failed check is refused, never
//!   retried on another address and never downgraded.
//! - **The record (`REQ-MDL-8`).** Every call leaves one [`OutboundCallRecord`] in a [`CallLog`], refused calls
//!   included, naming the transaction, the provider, the module version, the operation, the secrets resolved
//!   for it, and each hop's destination and connected address.
//!
//! [`Connector`] is the seam the TLS client satisfies; [`TlsConnector`] is the production one, rustls over
//! `T-014-02`'s client configuration and handshake (`T-014-05`).
//!
//! [`Scheme`]: rutent_contracts::module_interface::Scheme
//! [`OutboundCallRecord`]: rutent_contracts::module_interface::OutboundCallRecord

mod connector;
mod layer;
mod names;
mod private;
mod resolve;
mod tls;

/// How long a wait on a clock that does not follow wall time lasts before the clock is read again (`T-014-06`), so
/// that a step of it is seen: the same 2 ms the platform polls with.
pub(crate) const STEPPED_SLICE: std::time::Duration = std::time::Duration::from_millis(2);

pub use connector::{
    CREDENTIALS, ConnectError, Connector, Dial, Header, InvalidRequest, Method, Request, Response,
};
pub use layer::{
    Call, CallLog, Egress, Endpoint, MAX_HOPS, MAX_RESPONSE_BYTES, Outcome, Refusal, kept_headers,
};
pub use names::{MappedDialer, MappedNames, NameMap, NameMapRefused};
pub use private::{
    CLOUD_METADATA, InvalidPrivateDestination, NEVER_OPENED, OpenedDestination, PRIVATE_USE,
    PrivateDestination, metadata_address_covered_by, overlaps_nat64_prefix,
};
pub use resolve::{
    Lookup, LookupRefused, MAX_LOOKUPS_IN_FLIGHT, NameResolver, SystemResolver, ThreadedResolver,
};
pub use tls::{
    DEFAULT_MAX_ANSWER, DEFAULT_TIMEOUT, Dialer, DirectDialer, InvalidRoots, TlsConnector,
};
