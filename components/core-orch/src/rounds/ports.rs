//! What the rounds reach outside Core's own records: the operator's key, the providers' modules, and a source of
//! fresh identifiers. The assembly gives each; the tests give fakes.

use rutent_contracts::provider_role::PublicKey;
use rutent_contracts::router_api::Id;

/// The deployment's operator key, which signs what Core states itself: each question it asks a provider and each
/// recorded decision (router-api's `RecordedDecision`). Core holds no private key; the assembly holds this.
pub trait OperatorKey {
    /// The public half: the deployment's `operator_key`.
    fn key(&self) -> PublicKey;

    /// Signs `input`, provider-role's signing input of a statement Core makes (`signing_input`), and answers the
    /// 64-byte Ed25519 signature, or `None` where it can't sign now. Nothing is asked or recorded unsigned.
    fn sign(&mut self, input: &[u8]) -> Option<[u8; 64]>;

    /// The HMAC-SHA-256 of `input` under the key kept for the commitments to a destination's owner alone (`REQ-ORD-24`,
    /// `REQ-AUD-6`), never the operator's or any other purpose's: its name and version, and the 32 bytes of the mac;
    /// `None` where the key can't be read now. The default has no such key, so no commitment is made and an order that
    /// needs one waits. It sits on this trait because the host holds both keys and Core reaches them through one handle.
    fn owner_mac(&mut self, input: &[u8]) -> Option<OwnerMac> {
        let _ = input;
        None
    }
}

/// A mac made under the key kept for the commitments to a destination's owner ([`OperatorKey::owner_mac`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerMac {
    /// The key's name in the key store.
    pub key_id: String,
    /// The key's version.
    pub version: u64,
    /// The HMAC-SHA-256.
    pub mac: [u8; 32],
}

/// The providers' modules, as Core asks them one question each. The assembly hands the question to the platform
/// (`Platform::handle`) and the answer's bytes back.
pub trait Providers {
    /// Hands `question`, a provider-role operation in its envelope signed with the operator key, exactly as signed,
    /// to `provider`, and answers what came back, as received: `None` where nothing did.
    fn ask(&mut self, provider: &Id, question: &[u8]) -> Option<Vec<u8>>;

    /// Hands `provider`, the holding account of a public node, Core's reading of a movement into it, which Core read
    /// from the node's network through the network's reader (`T-020-60` (6)): `text` under the provider's own state
    /// key `key`, which the deployment keeps among the account's statement, for the account's module to read when
    /// Core asks it whether a reversed segment's credit came back (the plain wallet's `wallet.credit`). Whether the
    /// deployment kept it. A deployment that keeps none (the default) is never asked such a question: the reversal
    /// stays owed, failing closed.
    fn keep_reading(&mut self, provider: &Id, key: &str, text: &str) -> bool {
        let _ = (provider, key, text);
        false
    }
}

/// A source of identifiers no one can read anything from: each transaction a question is asked under, and each
/// request, snapshot and charge id the rounds write. An identifier carries no order reference and no count a
/// provider could line up with another question's (`REQ-CAT-5`); the assembly draws them at random.
pub trait Fresh {
    /// An identifier never drawn before.
    fn id(&mut self) -> Id;
}
