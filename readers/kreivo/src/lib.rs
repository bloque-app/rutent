//! Kreivo's reader (`T-031-02`, `DEC-28`): the Substrate network's reader service. See the manifest for its licence.
//!
//! It is built in parts, each in its own module:
//! - [`client`]: the light client, started on the pinned specs with real JSON-RPC limits.
//! - [`startup`]: the checks it makes before it answers: the network's genesis and the metadata it relies on.
//! - [`movement`]: which movement a `movement_of` question names, over the finalised transfers read.
//! - [`serve`]: the serving loop on the host's wire: start-up checks, then answers.
//! - [`address`]: addresses in their one canonical spelling.
//! - [`pins`]: the chain specs it trusts, pinned by SHA-256, and the age check on their checkpoint.

pub mod address;
pub mod client;
pub mod events;
pub mod link;
pub mod movement;
pub mod pins;
pub mod platform;
pub mod read;
pub mod serve;
pub mod startup;
pub mod state;
