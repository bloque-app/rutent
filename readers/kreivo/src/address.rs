//! Addresses in their one canonical spelling (`T-031-02` part 5): an account is an SS58 string with Kreivo's prefix and
//! nothing else, so one account is never two ids to whatever keys by it. An address Core names in another prefix, or
//! with a bad checksum, is not Kreivo's and has no spelling here.

use blake2_rfc::blake2b::Blake2b;

/// Kreivo's SS58 prefix: `ss58Format` in the pinned chain spec `specs/kreivo-light.json`, 2 (Kusama's). A test holds
/// the two together.
pub const PREFIX: u8 = 2;

const CONTEXT: &[u8] = b"SS58PRE";

fn checksum(body: &[u8]) -> [u8; 2] {
    let mut hasher = Blake2b::new(64);
    hasher.update(CONTEXT);
    hasher.update(body);
    let digest = hasher.finalize();
    [digest.as_bytes()[0], digest.as_bytes()[1]]
}

/// The canonical address of a 32-byte account.
pub fn encode(account: &[u8; 32]) -> String {
    let mut body = Vec::with_capacity(35);
    body.push(PREFIX);
    body.extend_from_slice(account);
    let sum = checksum(&body);
    body.extend_from_slice(&sum);
    bs58::encode(body).into_string()
}

/// The 32-byte account an address in Kreivo's prefix names, or `None` if the text is not one: another prefix, another
/// length, a bad checksum, or not base-58.
pub fn decode(address: &str) -> Option<[u8; 32]> {
    let bytes = bs58::decode(address).into_vec().ok()?;
    let [prefix, account @ .., c0, c1] = bytes.as_slice() else {
        return None;
    };
    let account: [u8; 32] = account.try_into().ok()?;
    let body = &bytes[..33];
    (*prefix == PREFIX && checksum(body) == [*c0, *c1]).then_some(account)
}

/// The address in its canonical spelling, or `None` if it is not an address of Kreivo's.
pub fn canonical(address: &str) -> Option<String> {
    decode(address).map(|account| encode(&account))
}
