//! The deployment's private keys (`T-030-01`'s ports): the operator's, which signs what Core states; the log's own,
//! which signs its checkpoints; and the notices'. Each is an Ed25519 seed of 32 bytes in a file of its own that only
//! its owner may read, named by the settings. `T-030-05` resolves them by name from the key store instead; until then a
//! file stands for the key store's delivery.
//!
//! The three must differ: a key that signed for two purposes would let a statement of one pass as the other's
//! (`KEY_ACROSS_PURPOSES`'s rule, which the checkpointer holds for the operator's key itself).

use std::path::Path;

use ed25519_dalek::{Signer as _, SigningKey};
use rutent_contracts::provider_role::PublicKey;
use rutent_core_orch::notice::NoticeKey;
use rutent_core_orch::rounds::OperatorKey;
use zeroize::Zeroizing;

/// Why a key file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRefused(pub String);

/// The key in the file at `path`: exactly 32 bytes, readable by its owner alone.
///
/// # Errors
///
/// Where the file can't be read, is readable by its group or by others, or doesn't hold 32 bytes.
pub fn read_key(path: &Path) -> Result<SigningKey, KeyRefused> {
    let refused = |why: &str| KeyRefused(format!("{}: {why}", path.display()));
    let bytes = read_secret(path)?;
    let seed = Zeroizing::new(
        <[u8; 32]>::try_from(bytes.as_slice())
            .map_err(|_| refused("doesn't hold an Ed25519 seed of 32 bytes"))?,
    );
    Ok(SigningKey::from_bytes(&seed))
}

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
