//! Kreivo's reader (`T-031-02`, `DEC-28`): the Substrate network's reader service. See the manifest for its licence.
//!
//! It is built in parts, each in its own module:
//! - [`pins`]: the chain specs it trusts, pinned by SHA-256, and the age check on their checkpoint.

pub mod link;
pub mod pins;
pub mod platform;
pub mod state;
