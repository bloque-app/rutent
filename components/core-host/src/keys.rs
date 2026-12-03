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
    Ok(Resolved {
        operator: one(&keys.operator)?,
        receipts: one(&keys.receipts)?,
        checkpoints: one(&keys.checkpoints)?,
        notices: one(&keys.notices)?,
    })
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

/// The operator's key, as Core's rounds, segments and stuck orders sign with it.
#[derive(Clone)]
pub struct Operator(SigningKey);

impl Operator {
    /// The operator's key `key`.
    pub fn new(key: SigningKey) -> Self {
        Self(key)
    }
}

impl OperatorKey for Operator {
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
