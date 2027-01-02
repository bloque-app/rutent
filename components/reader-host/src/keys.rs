//! The answers' signing (`T-015-04` part 3, `REQ-MDL-6` applied to readers): the host signs each answer with the
//! reader's statement key, which it resolves by name when it signs and never hands to the reader's process.
//!
//! The private half is resolved as the platform resolves a provider's (`T-014-01`'s [`Resolver`], through
//! [`rutent_prov::keys`]): from the keys of a vault bucket, keyed by the reader as a provider is keyed, by the text of
//! the reader's listed public key, at the moment of signing, so a rotated key is used from the next answer on and the
//! host keeps no copy. The production store is OpenBao or Vault, reached through [`rutent_prov::keys::StatementKeys`],
//! which resolves a role's statement keys and nothing else of its bucket. The deployment's operator key is never
//! resolved as a reader's. The private half is held as the base64url text, unpadded, of its 32-byte Ed25519 seed, and
//! refused unless its public half is the reader's listed key, so a store holding another key can't sign in the
//! reader's name. It is used for one answer and dropped.

use std::time::Instant;

use ed25519_dalek::{Signer, SigningKey, Verifier};
use rutent_contracts::module_interface::{Identifier, Name, SecretValue};
use rutent_contracts::provider_role::{
    Deployment, PublicKey, Signature, SignatureScheme, Statement, signing_input,
};
use rutent_contracts::reader::{ANSWER_SHAPE, ReaderAnswer};
use rutent_contracts::router_api::{Id, ProtocolVersion};
use rutent_prov::keys::Resolver;

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The private half of `reader`'s statement key `listed`, from `keys`, as the platform resolves a provider's: under the
/// reader's name, by the public key's text, given up at `due`. The deployment's operator key is never resolved.
pub fn resolve_key(
    keys: &dyn Resolver,
    reader: &Id,
    listed: &PublicKey,
    deployment: &Deployment,
    due: Option<Instant>,
) -> Result<SecretValue, SigningError> {
    if listed == &deployment.operator_key {
        return Err(SigningError::OperatorKey);
    }
    let (Some(provider), Some(name)) =
        (Identifier::new(reader.as_str()), Name::new(listed.as_str()))
    else {
        return Err(SigningError::NoKey);
    };
    keys.resolve_until(&provider, &name, due)
        .map_err(|_| SigningError::NoKey)
}

/// What a saved state's seal is made over, before the reader, its network and the state's digest: so a seal made
/// for one purpose, reader or network is no seal for another (`T-031-02` part 4). Version 2 is the state that holds
/// the relay chain's finalised chain information: no seal of an earlier format holds for it.
pub const STATE_SEAL_DOMAIN: &str = "rutent-reader-saved-state-v2";

/// The private half of `reader`'s sealing key, named `key` in its configuration, from `keys`, under the reader's name,
/// given up at `due`.
pub fn resolve_seal_key(
    keys: &dyn Resolver,
    reader: &Id,
    key: &str,
    due: Option<Instant>,
) -> Result<SecretValue, SigningError> {
    let (Some(provider), Some(name)) = (Identifier::new(reader.as_str()), Name::new(key)) else {
        return Err(SigningError::NoKey);
    };
    keys.resolve_until(&provider, &name, due)
        .map_err(|_| SigningError::NoKey)
}

/// Whether `digest` is a state's digest as the wire carries it: the lowercase hex of 32 bytes.
pub fn is_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn seal_input(reader: &Id, network: &Id, digest: &str) -> Vec<u8> {
    [STATE_SEAL_DOMAIN, reader.as_str(), network.as_str(), digest]
        .join("\0")
        .into_bytes()
}

/// The sealing key `secret` holds, refused if it is the reader's statement key: a key signs one kind of thing.
fn seal_key(secret: &SecretValue, statement_key: &PublicKey) -> Result<SigningKey, SigningError> {
    let key =
        SigningKey::from_bytes(&decode_seed(secret.as_str()).ok_or(SigningError::MalformedKey)?);
    if key.verifying_key().to_bytes() == statement_key.bytes() {
        return Err(SigningError::KeyAcrossPurposes);
    }
    Ok(key)
}

/// Seals the saved state whose digest is `digest` for `reader` of `network` with `secret`, the reader's sealing key:
/// the base64url text of an Ed25519 signature over [`STATE_SEAL_DOMAIN`], the reader, the network and the digest. The
/// key is dropped when it returns, and never reaches the reader.
pub fn seal_state(
    secret: &SecretValue,
    statement_key: &PublicKey,
    reader: &Id,
    network: &Id,
    digest: &str,
) -> Result<String, SigningError> {
    if !is_digest(digest) {
        return Err(SigningError::NoSigningInput);
    }
    let key = seal_key(secret, statement_key)?;
    Ok(base64url(
        &key.sign(&seal_input(reader, network, digest)).to_bytes(),
    ))
}

/// Whether `seal` is [`seal_state`]'s seal of `digest`, for `reader` of `network`, under `secret`.
pub fn seal_holds(
    secret: &SecretValue,
    statement_key: &PublicKey,
    reader: &Id,
    network: &Id,
    digest: &str,
    seal: &str,
) -> bool {
    let (true, Ok(key), Some(bytes)) = (
        is_digest(digest),
        seal_key(secret, statement_key),
        decode64(seal),
    ) else {
        return false;
    };
    let Ok(bytes) = <[u8; 64]>::try_from(bytes) else {
        return false;
    };
    key.verifying_key()
        .verify(
            &seal_input(reader, network, digest),
            &ed25519_dalek::Signature::from_bytes(&bytes),
        )
        .is_ok()
}

/// Why an answer wasn't signed. No variant carries the key (`THR-50`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningError {
    /// The store gave no key by that name for the reader: none held, refused, or unreachable.
    NoKey,
    /// The listed key is the deployment's operator key, which is never resolved as a reader's.
    OperatorKey,
    /// The key resolved isn't the base64url text of a 32-byte seed.
    MalformedKey,
    /// The key resolved isn't the private half of the reader's listed statement key.
    NotTheListedKey,
    /// The answer has no signing input, or doesn't serialise; or a state's digest isn't one.
    NoSigningInput,
    /// The sealing key resolved is the reader's statement key.
    KeyAcrossPurposes,
}

/// The envelope an answer is signed in: the deployment and protocol version it names, the reader as its maker, and
/// the reader's listed key.
#[derive(Debug, Clone, Copy)]
pub struct Envelope<'a> {
    /// Core's deployment.
    pub deployment: &'a Deployment,
    /// The protocol version.
    pub protocol_version: &'a ProtocolVersion,
    /// The reader, the answer's maker.
    pub maker: &'a Id,
    /// The reader's listed statement key.
    pub key: &'a PublicKey,
    /// When the host made the statement, by its wall clock: never read for the deadline.
    pub made_at: &'a str,
}

/// Signs `answer` in `envelope` with `secret`, the private half of the reader's listed key, and gives the statement's
/// bytes: the reader's answer as Core reads it. The key is dropped when it returns.
pub fn sign_answer(
    envelope: &Envelope<'_>,
    answer: ReaderAnswer,
    secret: &SecretValue,
) -> Result<Vec<u8>, SigningError> {
    let seed = decode_seed(secret.as_str()).ok_or(SigningError::MalformedKey)?;
    let key = SigningKey::from_bytes(&seed);
    if key.verifying_key().to_bytes() != envelope.key.bytes() {
        return Err(SigningError::NotTheListedKey);
    }
    let mut statement = Statement {
        deployment: envelope.deployment.clone(),
        protocol_version: envelope.protocol_version.as_str().to_owned(),
        shape: ANSWER_SHAPE.to_owned(),
        maker: envelope.maker.as_str().to_owned(),
        made_at: envelope.made_at.to_owned(),
        signature: Signature {
            scheme: SignatureScheme::Ed25519,
            key: envelope.key.clone(),
            value: String::new(),
        },
        statement: answer,
    };
    let unsigned = serde_json::to_vec(&statement).map_err(|_| SigningError::NoSigningInput)?;
    let input = signing_input(&unsigned).map_err(|_| SigningError::NoSigningInput)?;
    statement.signature.value = base64url(&key.sign(&input).to_bytes());
    serde_json::to_vec(&statement).map_err(|_| SigningError::NoSigningInput)
}

/// The base64url text of bytes, unpadded.
fn base64url(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(BASE64URL[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// The 32 bytes of a seed written as base64url text, unpadded, in its one canonical spelling.
fn decode_seed(text: &str) -> Option<[u8; 32]> {
    if text.len() != 43 {
        return None;
    }
    decode64(text)?.try_into().ok()
}

/// The bytes of base64url text, unpadded, in its one canonical spelling: the bits left over at its end are zero.
fn decode64(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut bits = 0u32;
    let mut count = 0u32;
    let mut out = Vec::with_capacity(text.len() * 3 / 4 + 1);
    for c in text.bytes() {
        let value = BASE64URL.iter().position(|b| *b == c)? as u32;
        bits = bits << 6 | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    // The bits past the last whole byte must be zero, so the text has one spelling.
    if bits != 0 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    // verifies: DEC-28
    #[test]
    fn a_saved_states_seal_is_made_over_the_second_formats_domain() {
        assert_eq!(super::STATE_SEAL_DOMAIN, "rutent-reader-saved-state-v2");
    }

    use super::{base64url, decode_seed};

    // verifies: REQ-MDL-6
    #[test]
    fn statement_key_seed_reads_back_in_its_one_spelling() {
        let seed: [u8; 32] = core::array::from_fn(|i| i as u8 * 7);
        let text = base64url(&seed);
        assert_eq!(decode_seed(&text), Some(seed));
        // The same bytes with a trailing bit set: another spelling, refused.
        let mut other = text.clone().into_bytes();
        let last = super::BASE64URL
            .iter()
            .position(|b| *b == other[42])
            .unwrap();
        other[42] = super::BASE64URL[(last & !3) | 1];
        assert_eq!(decode_seed(core::str::from_utf8(&other).unwrap()), None);
        assert_eq!(decode_seed(&text[..42]), None);
    }

    // verifies: REQ-MDL-6, DEC-28
    #[test]
    fn answer_is_signed_only_with_the_readers_listed_key() {
        use super::{Envelope, SigningError, sign_answer};
        use ed25519_dalek::SigningKey;
        use rutent_contracts::module_interface::SecretValue;
        use rutent_contracts::provider_role::{Deployment, NoDetail, PublicKey};
        use rutent_contracts::reader::{Answered, Asked, ReaderAnswer, Reason, RequestId};
        use rutent_contracts::router_api::{Id, ProtocolVersion, Version};

        let listed = SigningKey::from_bytes(&[3u8; 32]);
        let public = PublicKey::new(base64url(&listed.verifying_key().to_bytes())).unwrap();
        let deployment = Deployment {
            name: "rutent-test".to_owned(),
            operator_key: public.clone(),
        };
        let (maker, version) = (
            Id::new("base").unwrap(),
            ProtocolVersion::new("4.0.0").unwrap(),
        );
        let envelope = Envelope {
            deployment: &deployment,
            protocol_version: &version,
            maker: &maker,
            key: &public,
            made_at: "2026-11-27T10:00:00Z",
        };
        let answer = ReaderAnswer {
            request: RequestId::from_random([9; 16]).unwrap(),
            network: Id::new("base").unwrap(),
            version: Version::new("0.1.0").unwrap(),
            asked: Asked::NetworkRules(NoDetail {}),
            answer: Answered::Unreadable {
                why: Reason::new("checks_not_passed").unwrap(),
            },
        };
        let secret = |key: &SigningKey| SecretValue::new(base64url(&key.to_bytes())).unwrap();
        assert!(sign_answer(&envelope, answer.clone(), &secret(&listed)).is_ok());
        let other = SigningKey::from_bytes(&[4u8; 32]);
        assert_eq!(
            sign_answer(&envelope, answer.clone(), &secret(&other)),
            Err(SigningError::NotTheListedKey)
        );
        assert_eq!(
            sign_answer(&envelope, answer, &SecretValue::new("not-a-seed").unwrap()),
            Err(SigningError::MalformedKey)
        );
    }
}
