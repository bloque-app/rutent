//! The production assembly (`T-030-01`, `REQ-OPS-4`): the core host, which wires Core's ports to a real deployment and
//! takes the scenario assembly's role in production.
//!
//! Core's three parts (`CMP-CORE-ORCH`, `CMP-CORE-AUTHZ`, `CMP-CORE-AUDIT`) and the four libraries run in this one
//! process, so the log's two handles stay apart as `F-025` records them (R-HANDLES): the policy engine holds the policy
//! handle, and nothing else does ([`policy::PolicyHandle`]); orchestration holds the general handle alone
//! ([`host::GeneralHandle`]).
//!
//! | Port | What the core host gives | Module |
//! |---|---|---|
//! | the log, the checkpoint store | files, the log's locked while the host runs, each copied as it is written; a failed write or sync stops the host | [`stores`] |
//! | the evidence store | a directory, bound to the log, copied as it is written | [`stores`] |
//! | the checkpoints' publication | a directory, each checkpoint and its opening apart, at least once | [`stores::Publication`] |
//! | parties' receipts | the log's issuer, on the log's own key | [`host`] |
//! | the platform | opened on its file record, the production credential proxy and egress layer, the settings' staging | [`platform`] |
//! | the proxy's records of use | drained by Core into the log with each segment's operation and stuck order's move | [`platform::ProxyUses`] |
//! | the state machine's host | the served VOS host or the purpose-built store, fed every input the log takes | [`machine`] |
//! | the reader adapter | Core's link, on the settings' certificates and hosts | [`host`] |
//! | the notices channel | an outbox file | [`notices`] |
//! | the clock | the system's, one for Core, policy and the log | [`host`] |
//! | policy | `CMP-CORE-AUTHZ`'s engine over Core's sources and the deployment's registers | [`policy`] |
//! | the registers | the settings' registers; filings forwarded to Core's sources; the holding register with each asset | [`policy`], [`holding`] |
//! | fresh identifiers | 128 bits from the operating system | [`fresh`] |
//! | the keys | four, resolved by name from the key store, none another | [`keys`] |
//! | settings | one file, no unknown field; the operator's settings it starts with set through the operator's decided command | [`settings`], [`first_start`] |
//! | Core's schedule | a timer on the thread that holds Core, between callers' calls: one tick at a time, the first at start-up, a long tick or failures in a row a signal | [`timer`] |
//! | a stop | TERM or INT ends the serving loop after the call or tick in flight, and the host drops, so its platform's record ends closed and the next start holds nothing (`CLEAN-STOP`) | [`stop`] |
//! | callers | `core-internal`'s commands and reads, and the `intake` contract's order calls, as JSON over HTTPS, each caller's certificate chained to the operator's root through an accepted intermediate and naming its login; a revoked login reaches nothing | [`transport`], [`calls`], [`intake`] |
//!
//! Nothing test-only reaches this crate, and nothing of ours depends on it (`tools/boundary-check`).

pub mod backup;
pub mod calls;
pub mod cutover;
pub mod first_start;
pub mod fresh;
pub mod grants;
pub mod holding;
#[cfg(test)]
extern crate self as rutent_core_host;
#[cfg(test)]
mod history_reads;
pub mod host;
pub mod intake;
pub mod keys;
pub mod machine;
pub mod metrics;
pub mod notices;
pub mod platform;
pub mod policy;
pub mod ports;
pub mod releases;
pub mod settings;
pub mod state_journal;
pub mod stop;
pub mod stores;
pub mod timer;
pub mod transport;

pub use host::{CoreHost, StartRefused};
pub use settings::Settings;
