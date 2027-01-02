//! The deployment's private keys (`T-030-05` (2)): the operator's, which signs what Core states; the log's, which signs
//! parties' receipts; the checkpointer's, which signs the checkpoints (R-KEY says a deployment may give it a key of its
//! own, and this one does); and the notices'. Each is resolved by name from the key store when the host starts,
//! through `T-014-01`'s resolver over a vault bucket's keys ([`StatementKeys`]), under the deployment's name, as the
//! reader host resolves a reader's. A key's value in the store is its Ed25519 seed of 32 bytes, in unpadded base64url.
//!
//! The four must differ: a key that signed for two purposes would let a statement of one pass as the other's
//! (`KEY_ACROSS_PURPOSES`'s rule, which the checkpointer and the receipts' issuer also hold for the operator's key).
//!
//! The host holds each key for as long as it runs, so a key rotated in the store is used from the next start.

use std::path::Path;

use ed25519_dalek::{Signer as _, SigningKey};
use rutent_contracts::module_interface::{Identifier, Name};
use rutent_contracts::provider_role::PublicKey;
use rutent_core_orch::notice::NoticeKey;
use rutent_core_orch::rounds::OperatorKey;
use rutent_prov::keys::{Resolver as _, StatementKeys};
use zeroize::Zeroizing;

use crate::settings;

/// The deployment's four keys, resolved from the key store.
pub struct Resolved {
    /// The operator's.
    pub operator: SigningKey,
    /// The log's, which signs parties' receipts.
    pub receipts: SigningKey,
    /// The checkpointer's.
    pub checkpoints: SigningKey,
    /// The notices'.
    pub notices: SigningKey,
    /// The key kept for the commitments to a destination's owner alone (`REQ-ORD-24`, `REQ-AUD-6`): 32 random bytes,
    /// never another purpose's key, read once as the host starts (the host holds no store token afterwards). Where the
    /// store holds none, can't be read or holds something else, Core makes no commitment: a customer's order that needs
    /// one waits (not yet) until the host restarts with the key ([`destination_owner_alert`] says so at start).
    pub destination_owner: OwnerKey,
}

impl Resolved {
    /// The public halves, in the order operator, receipts, checkpoints, notices.
    pub fn publics(&self) -> [PublicKey; 4] {
        [
            public_key(&self.operator),
            public_key(&self.receipts),
            public_key(&self.checkpoints),
            public_key(&self.notices),
        ]
    }

    /// Whether two of the four are one key.
    pub fn any_shared(&self) -> bool {
        let publics = self.publics();
        publics
            .iter()
            .enumerate()
            .any(|(i, a)| publics[i + 1..].contains(a))
    }
}

/// Resolves the deployment `deployment`'s four keys by the names `keys` gives, from the key store `keys` names, with
/// the token in its token file.
///
/// # Errors
///
/// Where the token file can't be read or others may read it, the store's settings are refused, a key isn't found or
/// can't be read from the store, or a value isn't an Ed25519 seed in unpadded base64url. No error carries a value.
pub fn resolve(keys: &settings::Keys, deployment: &str) -> Result<Resolved, KeyRefused> {
    let token = read_secret(&keys.token)?;
    let token = std::str::from_utf8(&token)
        .map_err(|_| KeyRefused("the key store's token isn't text".to_owned()))?
        .trim_end_matches(['\n', '\r'])
        .to_owned();
    let store = StatementKeys::new(&keys.store, token)
        .map_err(|e| KeyRefused(format!("the key store: {e:?}")))?;
    let owner = Identifier::new(deployment)
        .ok_or_else(|| KeyRefused(format!("{deployment} isn't an identifier")))?;
    let one = |name: &str| -> Result<SigningKey, KeyRefused> {
        let refused = |why: String| KeyRefused(format!("the key {name}: {why}"));
        let named = Name::new(name).ok_or_else(|| refused("isn't a name".to_owned()))?;
        let value = store
            .resolve(&owner, &named)
            .map_err(|e| refused(format!("{e:?}")))?;
        let seed = seed_of(value.as_str())
            .ok_or_else(|| refused("isn't an Ed25519 seed in unpadded base64url".to_owned()))?;
        Ok(SigningKey::from_bytes(&seed))
    };
    // The key of the commitments to a destination's owner is of its own: a missing or unreadable one is not a reason for the
    // host not to start. It is read once, here (the host holds no store token afterwards): absent or unreadable, the orders
    // that need it wait until the host restarts with the key, and the host says so as it starts (`destination_owner_alert`).
    let destination_owner =
        owner_key_of(Name::new(DESTINATION_OWNER_KEY).map(|named| store.resolve(&owner, &named)));
    Ok(Resolved {
        operator: one(&keys.operator)?,
        receipts: one(&keys.receipts)?,
        checkpoints: one(&keys.checkpoints)?,
        notices: one(&keys.notices)?,
        destination_owner,
    })
}

/// The key kept for the commitments to a destination's owner as the host found it at start: held, or why it isn't. No
/// variant carries a value from the store.
#[derive(Clone)]
pub enum OwnerKey {
    /// 32 random bytes.
    Held(Zeroizing<[u8; 32]>),
    /// The store holds no such key.
    Absent,
    /// The store couldn't be asked, or refused.
    Unreadable,
    /// The store answered with something that isn't 32 bytes in unpadded base64url.
    Malformed,
}

impl OwnerKey {
    /// The key, where it is held.
    pub fn held(&self) -> Option<Zeroizing<[u8; 32]>> {
        match self {
            OwnerKey::Held(key) => Some(key.clone()),
            _ => None,
        }
    }
}

/// What the store answered for the key of the commitments to a destination's owner, told apart without its value: no key
/// in the store, a store that couldn't answer, or a value that isn't a key.
fn owner_key_of(
    answered: Option<
        Result<rutent_contracts::module_interface::SecretValue, rutent_prov::keys::ResolveError>,
    >,
) -> OwnerKey {
    use rutent_prov::keys::ResolveError;
    match answered {
        None => OwnerKey::Unreadable,
        Some(Err(ResolveError::NotFound)) => OwnerKey::Absent,
        Some(Err(_)) => OwnerKey::Unreadable,
        Some(Ok(value)) => seed_of(value.as_str()).map_or(OwnerKey::Malformed, OwnerKey::Held),
    }
}

/// The line the host writes as it starts where the key of the commitments to a destination's owner isn't held, and none
/// where it is: the host keeps running, and a customer's order that needs the key waits (not yet) until the host restarts
/// with it. Never a value of the store (`REQ-ORD-24`, readiness row A12).
pub fn destination_owner_alert(key: &OwnerKey) -> Option<String> {
    let why = match key {
        OwnerKey::Held(_) => return None,
        OwnerKey::Absent => "is not in the key store",
        OwnerKey::Unreadable => "could not be read from the key store",
        OwnerKey::Malformed => "is in the key store but is not 32 bytes in unpadded base64url",
    };
    Some(format!(
        "rutent-core-host: ALERT the key {DESTINATION_OWNER_KEY} {why}: customer orders wait before their last segment until the host restarts with it"
    ))
}

/// The name of the key kept for the commitments to a destination's owner, in the key store under the deployment's name,
/// beside the others (`REQ-ORD-24`): its value is 32 random bytes in unpadded base64url, as a seed's.
pub const DESTINATION_OWNER_KEY: &str = "destination-owner-mac";

/// The version of that key a mac is made at: the store's resolver answers a key's current value, so a rotation is a new
/// version here.
pub const DESTINATION_OWNER_KEY_VERSION: u64 = 1;

/// The HMAC-SHA-256 of `message` under `key` (RFC 2104), by the `hmac` crate.
pub fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    use hmac::{Hmac, Mac as _};
    let mut mac = <Hmac<sha2::Sha256> as hmac::Mac>::new_from_slice(key)
        .expect("HMAC takes a key of any length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// The 32 bytes of `text`, where it is their one unpadded base64url text.
fn seed_of(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    if text.len() != 43 {
        return None;
    }
    let bytes = Zeroizing::new(rutent_core_audit::log::kept::from_base64url(text)?);
    let seed = Zeroizing::new(<[u8; 32]>::try_from(bytes.as_slice()).ok()?);
    // Only the canonical text: unused low bits set would be a second text for the same seed.
    (rutent_core_audit::log::kept::base64url(seed.as_slice()) == text).then_some(seed)
}

/// Why a key, or a secret's file, was refused. It never carries a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRefused(pub String);

/// A secret's file at `path`, a key's or a vault token's, read only where its owner alone may read or write it, and
/// zeroised when dropped.
///
/// # Errors
///
/// Where the file can't be read, or is readable or writable by its group or by others.
pub fn read_secret(path: &Path) -> Result<Zeroizing<Vec<u8>>, KeyRefused> {
    let refused = |why: &str| KeyRefused(format!("{}: {why}", path.display()));
    let meta = std::fs::metadata(path).map_err(|e| refused(&e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(refused("is readable or writable by its group or by others"));
        }
    }
    let _ = meta;
    Ok(Zeroizing::new(
        std::fs::read(path).map_err(|e| refused(&e.to_string()))?,
    ))
}

/// The public half of `key`, as the contracts write a key.
pub fn public_key(key: &SigningKey) -> PublicKey {
    PublicKey::new(rutent_core_audit::log::kept::base64url(
        key.verifying_key().as_bytes(),
    ))
    .expect("an Ed25519 key's 32 bytes in base64url are a public key")
}

/// The operator's key, as Core's rounds, segments and stuck orders sign with it, and, beside it and never as it, the key
/// kept for the commitments to a destination's owner.
#[derive(Clone)]
pub struct Operator(SigningKey, Option<Zeroizing<[u8; 32]>>);

impl Operator {
    /// The operator's key `key`, and no key for the commitments to a destination's owner.
    pub fn new(key: SigningKey) -> Self {
        Self(key, None)
    }

    /// The same, with `owner_key` kept for the commitments to a destination's owner alone.
    #[must_use]
    pub fn with_owner_key(mut self, owner_key: Option<Zeroizing<[u8; 32]>>) -> Self {
        self.1 = owner_key;
        self
    }
}

impl OperatorKey for Operator {
    fn owner_mac(&mut self, input: &[u8]) -> Option<rutent_core_orch::rounds::OwnerMac> {
        let key = self.1.as_ref()?;
        Some(rutent_core_orch::rounds::OwnerMac {
            key_id: DESTINATION_OWNER_KEY.to_owned(),
            version: DESTINATION_OWNER_KEY_VERSION,
            mac: hmac_sha256(key, input),
        })
    }

    fn key(&self) -> PublicKey {
        public_key(&self.0)
    }

    fn sign(&mut self, input: &[u8]) -> Option<[u8; 64]> {
        Some(self.0.sign(input).to_bytes())
    }
}

/// The key the notices are signed with.
pub struct Notices(SigningKey);

impl Notices {
    /// The notices' key `key`.
    pub fn new(key: SigningKey) -> Self {
        Self(key)
    }

    /// Its public half, which a receiver checks a notice against.
    pub fn public(&self) -> PublicKey {
        public_key(&self.0)
    }
}

impl NoticeKey for Notices {
    fn sign(&mut self, input: &[u8]) -> Option<[u8; 64]> {
        Some(self.0.sign(input).to_bytes())
    }
}

#[cfg(test)]
mod owner_mac {
    use super::*;

    /// HMAC-SHA-256 over "Hi There" under 32 bytes of 0x0b, against the value Python's `hmac` gives (an implementation
    /// that isn't ours): the standard construction, not an approximation of it.
    // verifies: REQ-ORD-24, REQ-AUD-6
    #[test]
    fn the_mac_is_the_standard_hmac_sha_256() {
        let key = [0x0b_u8; 32];
        let mac = hmac_sha256(&key, b"Hi There");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "198a607eb44bfbc69903a0f1cf2bbdc5ba0aa3f3d9ae3c1c7a3b1696a0b68cf7"
        );
    }

    /// The input of a commitment keeps the order and the owner apart, so the macs of ("ab", "c") and ("a", "bc") differ;
    /// and another key makes another mac.
    // verifies: REQ-ORD-24, REQ-AUD-6
    #[test]
    fn macs_of_inputs_that_differ_only_in_where_the_order_ends_differ() {
        let key = [7_u8; 32];
        let input = |order: &str, owner: &str| {
            rutent_core_orch::intake::owner_mac_input(
                &rutent_contracts::router_api::Id::new(order).unwrap(),
                &rutent_contracts::router_api::Id::new(owner).unwrap(),
            )
        };
        assert_ne!(
            hmac_sha256(&key, &input("ab", "c")),
            hmac_sha256(&key, &input("a", "bc"))
        );
        assert_ne!(
            hmac_sha256(&key, &input("a", "b")),
            hmac_sha256(&[8_u8; 32], &input("a", "b"))
        );
    }

    /// Where the host finds the key of the commitments to a destination's owner is told apart without its value, and
    /// the start line is written for each way it isn't held and not when it is.
    // verifies: REQ-ORD-24, REQ-OPS-1
    #[test]
    fn the_start_line_is_written_when_the_key_is_absent_unreadable_or_malformed_and_not_when_held()
    {
        use rutent_prov::keys::ResolveError;
        let value = |text: &str| {
            rutent_contracts::module_interface::SecretValue::new(text.to_owned()).expect("a value")
        };
        let seed = rutent_core_audit::log::kept::base64url(&[9_u8; 32]);
        let found = owner_key_of(Some(Ok(value(&seed))));
        assert!(matches!(found, OwnerKey::Held(_)));
        assert_eq!(destination_owner_alert(&found), None);
        for (answered, expected) in [
            (Some(Err(ResolveError::NotFound)), "is not in the key store"),
            (
                Some(Err(ResolveError::Denied)),
                "could not be read from the key store",
            ),
            (None, "could not be read from the key store"),
            (
                Some(Ok(value("not a key"))),
                "is in the key store but is not 32 bytes",
            ),
        ] {
            let line = destination_owner_alert(&owner_key_of(answered)).expect("a line");
            assert!(line.contains(expected), "{line}");
            assert!(line.contains("ALERT") && line.contains(DESTINATION_OWNER_KEY));
            assert!(!line.contains("not a key"), "no value in the line");
        }
    }
}
