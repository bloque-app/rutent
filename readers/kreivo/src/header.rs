//! The two fields the reader reads from a relay chain's SCALE-encoded block header: its number, and the BABE slot it
//! was made in. The reader reads them itself, so a saved block's age comes from its own bytes, never from a file's
//! time, and a change of the light client's database format fails here rather than passing unread.

/// What the reader reads of a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The block's number.
    pub number: u64,
    /// The slot of its one BABE pre-runtime digest.
    pub slot: u64,
}

/// Reads a whole header, or `None` if the bytes are not one with exactly one BABE pre-runtime digest.
pub fn read(mut bytes: &[u8]) -> Option<Header> {
    take(&mut bytes, 32)?; // the parent's hash
    let number = compact(&mut bytes)?;
    take(&mut bytes, 64)?; // the state root and the extrinsics root
    let items = compact(&mut bytes)?;
    let mut slot = None;
    for _ in 0..items {
        match take(&mut bytes, 1)?[0] {
            // Consensus, seal and pre-runtime: an engine, then its content.
            kind @ 4..=6 => {
                let engine = take(&mut bytes, 4)?;
                let length = usize::try_from(compact(&mut bytes)?).ok()?;
                let content = take(&mut bytes, length)?;
                if kind == 6 && engine == b"BABE" {
                    if slot.is_some() {
                        return None;
                    }
                    slot = Some(babe_slot(content)?);
                }
            }
            // Other.
            0 => {
                let length = usize::try_from(compact(&mut bytes)?).ok()?;
                take(&mut bytes, length)?;
            }
            // The runtime was updated.
            8 => {}
            _ => return None,
        }
    }
    if !bytes.is_empty() {
        return None;
    }
    Some(Header {
        number,
        slot: slot?,
    })
}

/// The slot of a BABE pre-digest: its variant, the authority's index (four bytes), then the slot (eight).
fn babe_slot(content: &[u8]) -> Option<u64> {
    if !matches!(content.first(), Some(1..=3)) {
        return None;
    }
    Some(u64::from_le_bytes(content.get(5..13)?.try_into().ok()?))
}

fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if bytes.len() < n {
        return None;
    }
    let (head, rest) = bytes.split_at(n);
    *bytes = rest;
    Some(head)
}

/// SCALE's compact integer, up to eight bytes.
fn compact(bytes: &mut &[u8]) -> Option<u64> {
    let first = *bytes.first()?;
    let length = match first & 0b11 {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => {
            let n = usize::from(first >> 2) + 4;
            take(bytes, 1)?;
            if n > 8 {
                return None;
            }
            let mut value = [0; 8];
            value[..n].copy_from_slice(take(bytes, n)?);
            return Some(u64::from_le_bytes(value));
        }
    };
    let mut value = [0; 8];
    value[..length].copy_from_slice(take(bytes, length)?);
    Some(u64::from_le_bytes(value) >> 2)
}

/// The bytes of hexadecimal digits with no prefix.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}
