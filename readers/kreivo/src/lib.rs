//! Kreivo's reader (`T-031-02`, `DEC-28`): the Substrate network's reader service. See the manifest for its licence.
//!
//! It is built in parts, each in its own module:
//! - [`client`]: the light client, started on the pinned specs with real JSON-RPC limits.
//! - [`startup`]: the checks it makes before it answers: the network's genesis and the metadata it relies on.
//! - [`pins`]: the chain specs it trusts, pinned by SHA-256, and the age check on their checkpoint.

pub mod client;
pub mod link;
pub mod pins;
pub mod platform;
pub mod startup;
pub mod state;
