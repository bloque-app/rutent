//! Decoding a finalised block's transfers (`T-031-02` part 8): the block's `System.Events` and its extrinsics, read
//! with the pinned metadata, give the [`Transfer`]s the matching rules ([`crate::movement`]) work over.
//!
//! What it reads is exactly `Assets.Transferred { asset_id, from, to, amount }`, `Assets.Issued { asset_id, owner,
//! amount }` (a mint: no sender) and `Assets.Burned { asset_id, owner, balance }` (a burn: no destination, and the
//! answer names the burned account), found by name in the metadata that
//! start-up pinned by hash, so the decoding can only ever run on the metadata it was written against. An asset is a
//! local one (`Here(n)`, spelled `n`); an asset of any other location has no spelling here and its transfers are not
//! read, so they never match a question about a local asset. A transfer's transaction is its extrinsic's hash,
//! `blake2b-256` of the extrinsic's bytes as the block body carries them, length prefix included.
//!
//! Events outside any extrinsic, in a block's initialization or finalization or at the index just past its last
//! extrinsic, are not read. A transfer a runtime hook makes after the inherents carries the index of the first ordinary
//! extrinsic, and is read as that extrinsic's.
//!
//! **An extrinsic's outcome does not decide a transfer.** It is kept beside the extrinsic; a `Transferred` event is taken as a transfer that happened. In FRAME a
//! call's storage writes, its events among them, are made in a transaction layer that a dispatch error rolls back,
//! so an extrinsic that failed leaves no `Transferred`; this is the reading the reader rests on, and it is to be
//! confirmed with the Kreivo runtime developers (the question is on the alerts) before `T-031-02` closes. It is a
//! tripwire: a `System.ExtrinsicFailed` event beside a transfer of the same extrinsic would show it wrong, and the
//! block is then refused whole ([`Error::Events`]), never read. So is a block in which any extrinsic has no outcome
//! event, or more than one, and one whose time (`Timestamp.Now`) is not what its body's one bare `Timestamp.set`
//! states ([`Layout::time`]).
//!
//! The position of a transfer is its event's index among **all** the events of its extrinsic (the contract's "own
//! logs"); its movement id is the block's number, its extrinsic's index and its event's index among all the block's
//! events ([`crate::movement::movement_id`]).

use blake2_rfc::blake2b::blake2b;
use frame_metadata::{RuntimeMetadata, RuntimeMetadataPrefixed};
use std::collections::BTreeSet;

use parity_scale_codec::{Compact, Decode};
use rutent_contracts::router_api::{Amount, Id};
use scale_info::{PortableRegistry, TypeDef, TypeDefPrimitive};
use scale_value::{Composite, Primitive, Value, ValueDef};

use crate::address;
use crate::blocklog::{Class, Extrinsic, ExtrinsicKind};
use crate::movement::{Kind, Transfer, movement_id};
use crate::pins::sha256_hex;

/// Why a block's events could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The metadata is not one this decoding is written for.
    Metadata(String),
    /// The events (or the block) are not what the metadata says they are.
    Events(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Metadata(why) => write!(f, "the metadata is not readable for transfers: {why}"),
            Error::Events(why) => write!(f, "the block's events are not readable: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// What is read of one block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// Its extrinsics that are kept.
    pub extrinsics: Vec<Extrinsic>,
    /// Its transfers, in the network's order.
    pub transfers: Vec<Transfer>,
}

/// A version byte: its two high bits are the extrinsic's type, its low six the format's version.
const BARE_V4: u8 = 0x04;
const BARE_V5: u8 = 0x05;
const SIGNED_V4: u8 = 0x84;
const GENERAL_V5: u8 = 0x45;

/// The kind of the extrinsic as the body carries it (its length first), and whether its version byte is a known one.
fn kind_of(extrinsic: &[u8]) -> (ExtrinsicKind, bool) {
    let mut rest = extrinsic;
    let version = Compact::<u32>::decode(&mut rest)
        .ok()
        .and_then(|_| rest.first().copied());
    match version {
        Some(SIGNED_V4) => (ExtrinsicKind::Signed, true),
        Some(GENERAL_V5) => (ExtrinsicKind::General, true),
        Some(BARE_V4 | BARE_V5) => (ExtrinsicKind::Other, true),
        _ => (ExtrinsicKind::Other, false),
    }
}

/// Where transfers sit in the pinned metadata.
pub struct Layout {
    registry: PortableRegistry,
    /// The type of `System.Events`: a sequence of event records.
    events: u32,
    /// The pallet's and the call's index of `Timestamp.set`, as a call begins with them.
    set_time: (u8, u8),
}

impl Layout {
    /// Reads the layout out of the metadata's raw bytes (what `state_getMetadata` gives): version 14, with a `System`
    /// pallet whose `Events` storage names the event records' type, an `Assets` pallet whose events include
    /// `Transferred` with the four fields read here, and a `Timestamp` pallet whose `Now` storage is a plain `u64` and
    /// whose `set` call takes one compact `u64`.
    ///
    /// The bytes must be the pinned metadata: `pinned_sha256` (lower-case hex, `specs/METADATA`) is checked first, so
    /// the layout is only ever read from the metadata the decoding was written against.
    pub fn from_metadata(bytes: &[u8], pinned_sha256: &str) -> Result<Self, Error> {
        let bad = |why: &str| Error::Metadata(why.to_owned());
        if sha256_hex(bytes) != pinned_sha256 {
            return Err(bad("not the pinned metadata"));
        }
        let prefixed = RuntimeMetadataPrefixed::decode(&mut &bytes[..])
            .map_err(|e| Error::Metadata(format!("{e}")))?;
        let RuntimeMetadata::V14(metadata) = prefixed.1 else {
            return Err(bad("not version 14"));
        };
        let system = metadata
            .pallets
            .iter()
            .find(|p| p.name == "System")
            .ok_or_else(|| bad("no System pallet"))?;
        let events = system
            .storage
            .as_ref()
            .and_then(|s| s.entries.iter().find(|e| e.name == "Events"))
            .ok_or_else(|| bad("no System.Events storage"))?;
        let frame_metadata::v14::StorageEntryType::Plain(ty) = &events.ty else {
            return Err(bad("System.Events is not a plain value"));
        };
        let events = ty.id;
        let assets = metadata
            .pallets
            .iter()
            .find(|p| p.name == "Assets")
            .and_then(|p| p.event.as_ref())
            .ok_or_else(|| bad("no Assets events"))?;
        let TypeDef::Variant(variants) = &metadata
            .types
            .resolve(assets.ty.id)
            .ok_or_else(|| bad("Assets events type missing"))?
            .type_def
        else {
            return Err(bad("Assets events are not a variant"));
        };
        for (name, expected) in [
            ("Transferred", &["asset_id", "from", "to", "amount"][..]),
            ("Issued", &["asset_id", "owner", "amount"][..]),
            ("Burned", &["asset_id", "owner", "balance"][..]),
        ] {
            let variant = variants
                .variants
                .iter()
                .find(|v| v.name == name)
                .ok_or_else(|| Error::Metadata(format!("no Assets.{name}")))?;
            let names: Vec<_> = variant
                .fields
                .iter()
                .map(|f| f.name.as_deref().unwrap_or(""))
                .collect();
            if names != expected {
                return Err(Error::Metadata(format!(
                    "Assets.{name} has fields {names:?}"
                )));
            }
        }
        let timestamp = metadata
            .pallets
            .iter()
            .find(|p| p.name == "Timestamp")
            .ok_or_else(|| bad("no Timestamp pallet"))?;
        let now = timestamp
            .storage
            .as_ref()
            .and_then(|s| s.entries.iter().find(|e| e.name == "Now"))
            .ok_or_else(|| bad("no Timestamp.Now storage"))?;
        let is_u64 = |id: u32| {
            matches!(
                metadata.types.resolve(id).map(|t| &t.type_def),
                Some(TypeDef::Primitive(TypeDefPrimitive::U64))
            )
        };
        if !matches!(&now.ty, frame_metadata::v14::StorageEntryType::Plain(ty) if is_u64(ty.id)) {
            return Err(bad("Timestamp.Now is not a plain u64"));
        }
        let calls = timestamp.calls.as_ref().and_then(|c| {
            match &metadata.types.resolve(c.ty.id)?.type_def {
                TypeDef::Variant(calls) => calls.variants.iter().find(|v| v.name == "set"),
                _ => None,
            }
        });
        let set = calls.ok_or_else(|| bad("no Timestamp.set call"))?;
        let compact_u64 = |id: u32| {
            matches!(
                metadata.types.resolve(id).map(|t| &t.type_def),
                Some(TypeDef::Compact(inner)) if is_u64(inner.type_param.id)
            )
        };
        if !matches!(set.fields.as_slice(), [now] if compact_u64(now.ty.id)) {
            return Err(bad("Timestamp.set does not take one compact u64"));
        }
        let set_time = (timestamp.index, set.index);
        Ok(Layout {
            registry: metadata.types,
            events,
            set_time,
        })
    }

    /// The transfers of a finalised block: `events` is the raw value of `System.Events` at that block, `extrinsics` the
    /// block body's extrinsics as it carries them (each its own bytes). They come in the network's order.
    pub fn transfers(
        &self,
        block: u64,
        events: &[u8],
        extrinsics: &[Vec<u8>],
    ) -> Result<Vec<Transfer>, Error> {
        self.decode(block, events, extrinsics)
            .map(|decoded| decoded.transfers)
    }

    /// The block's time, in milliseconds since 1970: `now` is the raw value of `Timestamp.Now` at the block, which the
    /// one bare `Timestamp.set` of its body must state too.
    pub fn time(&self, now: &[u8], extrinsics: &[Vec<u8>]) -> Result<u64, Error> {
        let bad = |why: &str| Err(Error::Events(why.to_owned()));
        let now = milliseconds(now)?;
        let mut set = extrinsics.iter().filter_map(|e| self.time_set_by(e));
        match (set.next(), set.next()) {
            (Some(Some(stated)), None) if stated == now => Ok(now),
            (Some(Some(_)), None) => bad("the block's time is not the one its body sets"),
            (Some(None), None) => bad("a Timestamp.set that does not read"),
            (None, _) => bad("no Timestamp.set in the block's body"),
            _ => bad("more than one Timestamp.set in the block's body"),
        }
    }

    /// `None` if `extrinsic` is not a bare call of `Timestamp.set`; `Some(None)` if it is one that does not read whole.
    fn time_set_by(&self, extrinsic: &[u8]) -> Option<Option<u64>> {
        let mut rest = extrinsic;
        let Compact(length) = Compact::<u32>::decode(&mut rest).ok()?;
        let [BARE_V4 | BARE_V5, pallet, call, argument @ ..] = rest else {
            return None;
        };
        if (*pallet, *call) != self.set_time {
            return None;
        }
        let whole = usize::try_from(length).is_ok_and(|length| length == rest.len());
        let mut argument = argument;
        let now = Compact::<u64>::decode(&mut argument)
            .ok()
            .map(|Compact(now)| now)
            .filter(|_| whole && argument.is_empty());
        Some(now)
    }

    /// The error of a `System.ExtrinsicFailed` event, encoded.
    fn dispatch_error(&self, event: &Value<u32>) -> Result<Vec<u8>, Error> {
        let bad = || Error::Events("a failure without its error".to_owned());
        let ValueDef::Variant(pallet) = &event.value else {
            return Err(bad());
        };
        let Composite::Unnamed(inner) = &pallet.values else {
            return Err(bad());
        };
        let Some(ValueDef::Variant(failed)) = inner.first().map(|v| &v.value) else {
            return Err(bad());
        };
        let Composite::Named(fields) = &failed.values else {
            return Err(bad());
        };
        let (_, error) = fields
            .iter()
            .find(|(name, _)| name == "dispatch_error")
            .ok_or_else(bad)?;
        let mut out = Vec::new();
        scale_value::scale::encode_as_type(error, error.context, &self.registry, &mut out)
            .map_err(|e| Error::Events(format!("{e}")))?;
        Ok(out)
    }

    /// Whether the events alone say the block's record holds nothing of its body: every extrinsic up to the last with
    /// an outcome succeeded, once, and is of the mandatory class, and none moved an asset. Where they don't say so, or
    /// don't read, the body is needed.
    pub fn needs_no_body(&self, events: &[u8]) -> bool {
        let mut cursor = events;
        let Ok(records) =
            scale_value::scale::decode_as_type(&mut cursor, self.events, &self.registry)
        else {
            return false;
        };
        let ValueDef::Composite(Composite::Unnamed(records)) = records.value else {
            return false;
        };
        let mut named = BTreeSet::new();
        let mut done = BTreeSet::new();
        let mut succeeded = BTreeSet::new();
        for record in &records {
            let Some(ValueDef::Variant(phase)) = field(record, "phase").map(|p| &p.value) else {
                return false;
            };
            if phase.name != "ApplyExtrinsic" {
                continue;
            }
            let (Some(extrinsic), Some(event)) =
                (first_u128(&phase.values), field(record, "event"))
            else {
                return false;
            };
            named.insert(extrinsic);
            if is_system_event(event, "ExtrinsicSuccess") {
                // A second outcome of an extrinsic: the decoding, with the body, refuses the block.
                if !succeeded.insert(extrinsic) {
                    return false;
                }
                if class_of(event) == Class::Mandatory {
                    done.insert(extrinsic);
                }
            }
            if is_system_event(event, "ExtrinsicFailed") || asset_event_of(event).is_some() {
                return false;
            }
        }
        let count = named.len() as u128;
        count > 0 && named.last() == Some(&(count - 1)) && done == named
    }

    /// Whether the events say the block installed a runtime: a `System.CodeUpdated`. Events that don't read say
    /// nothing.
    pub fn installs_runtime(&self, events: &[u8]) -> bool {
        let mut cursor = events;
        let Ok(records) =
            scale_value::scale::decode_as_type(&mut cursor, self.events, &self.registry)
        else {
            return false;
        };
        let ValueDef::Composite(Composite::Unnamed(records)) = records.value else {
            return false;
        };
        records
            .iter()
            .filter_map(|record| field(record, "event"))
            .any(|event| is_system_event(event, "CodeUpdated"))
    }

    /// [`transfers`](Self::transfers), with the block's kept extrinsics and their outcomes.
    pub fn decode(
        &self,
        block: u64,
        events: &[u8],
        extrinsics: &[Vec<u8>],
    ) -> Result<Decoded, Error> {
        let bad = |why: String| Error::Events(why);
        let mut cursor = events;
        let records = scale_value::scale::decode_as_type(&mut cursor, self.events, &self.registry)
            .map_err(|e| bad(format!("{e}")))?;
        if !cursor.is_empty() {
            return Err(bad("bytes left after the events".to_owned()));
        }
        let ValueDef::Composite(Composite::Unnamed(records)) = records.value else {
            return Err(bad("the events are not a sequence".to_owned()));
        };
        let mut seen_in_extrinsic: Vec<u32> = vec![0; extrinsics.len()];
        // The error of each extrinsic that failed, as the runtime encodes it.
        let mut failed: Vec<Option<Vec<u8>>> = vec![None; extrinsics.len()];
        let mut classes: Vec<Class> = vec![Class::Unseen; extrinsics.len()];
        // How many outcomes each extrinsic has.
        let mut outcomes: Vec<u32> = vec![0; extrinsics.len()];
        // Whether an extrinsic has an `Assets` transfer, of an asset spelled here or not.
        let mut moves: Vec<bool> = vec![false; extrinsics.len()];
        let mut out: Vec<(u32, Transfer)> = Vec::new();
        for (index, record) in records.iter().enumerate() {
            let index = u32::try_from(index).map_err(|_| bad("too many events".to_owned()))?;
            let phase =
                field(record, "phase").ok_or_else(|| bad("an event without a phase".to_owned()))?;
            let ValueDef::Variant(phase) = &phase.value else {
                return Err(bad("a phase is not a variant".to_owned()));
            };
            if phase.name != "ApplyExtrinsic" {
                continue;
            }
            let extrinsic = first_u128(&phase.values)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| bad("an extrinsic phase without its index".to_owned()))?;
            // The index equal to the number of extrinsics is what comes after them all: no extrinsic's. Every extrinsic
            // leaves an outcome and what comes after them none, so an outcome there says the body is short of one.
            if extrinsic as usize == extrinsics.len() {
                let outcome = field(record, "event").is_some_and(|event| {
                    is_system_event(event, "ExtrinsicSuccess")
                        || is_system_event(event, "ExtrinsicFailed")
                });
                if outcome {
                    return Err(bad(
                        "the outcome of an extrinsic the block does not have".to_owned()
                    ));
                }
                continue;
            }
            let slot = seen_in_extrinsic
                .get_mut(extrinsic as usize)
                .ok_or_else(
                    || bad("an event of an extrinsic the block does not have".to_owned()),
                )?;
            let position = *slot;
            *slot += 1;
            let event = field(record, "event")
                .ok_or_else(|| bad("a record without its event".to_owned()))?;
            if is_system_event(event, "ExtrinsicFailed") {
                failed[extrinsic as usize] = Some(self.dispatch_error(event)?);
                classes[extrinsic as usize] = class_of(event);
                outcomes[extrinsic as usize] += 1;
            }
            if is_system_event(event, "ExtrinsicSuccess") {
                classes[extrinsic as usize] = class_of(event);
                outcomes[extrinsic as usize] += 1;
            }
            let Some((kind, fields)) = asset_event_of(event) else {
                continue;
            };
            moves[extrinsic as usize] = true;
            if let Some(transfer) = transfer_of(
                kind,
                fields,
                block,
                extrinsic,
                index,
                position,
                &extrinsics[extrinsic as usize],
            )? {
                out.push((extrinsic, transfer));
            }
        }
        // Every applied extrinsic leaves exactly one outcome: otherwise these are not its block's events, or not all of
        // them, and neither its class nor how it ended is known.
        if outcomes.iter().any(|&n| n != 1) {
            return Err(bad("an extrinsic without exactly one outcome".to_owned()));
        }
        // The assumption the reader rests on (see the module's notes): a failed extrinsic leaves no transfer. A
        // transfer beside its own extrinsic's failure means the assumption is wrong, and the block is refused whole.
        if out
            .iter()
            .any(|(extrinsic, _)| failed[*extrinsic as usize].is_some())
        {
            return Err(bad(
                "a transfer in an extrinsic that failed: the reader's reading of failures is wrong"
                    .to_owned(),
            ));
        }
        Ok(Decoded {
            extrinsics: extrinsics
                .iter()
                .zip(failed)
                .zip(classes.into_iter().zip(moves))
                .zip(0u32..)
                .filter_map(|(((bytes, error), (class, moves)), index)| {
                    let (kind, known) = kind_of(bytes);
                    (class != Class::Mandatory || moves || !known).then(|| Extrinsic {
                        index,
                        hash: transaction_hash(bytes),
                        kind,
                        class,
                        error,
                    })
                })
                .collect(),
            transfers: out.into_iter().map(|(_, transfer)| transfer).collect(),
        })
    }
}

/// The milliseconds the raw value of `Timestamp.Now` holds.
pub fn milliseconds(now: &[u8]) -> Result<u64, Error> {
    <[u8; 8]>::try_from(now)
        .map(u64::from_le_bytes)
        .map_err(|_| Error::Events("the block's time is not eight bytes".to_owned()))
}

/// The named field of a composite value.
fn field<'a, T>(value: &'a Value<T>, name: &str) -> Option<&'a Value<T>> {
    match &value.value {
        ValueDef::Composite(Composite::Named(fields)) => {
            fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
        }
        _ => None,
    }
}

fn first_u128<T>(values: &Composite<T>) -> Option<u128> {
    match values {
        Composite::Unnamed(v) => match &v.first()?.value {
            ValueDef::Primitive(Primitive::U128(n)) => Some(*n),
            _ => None,
        },
        Composite::Named(_) => None,
    }
}

fn u128_of<T>(value: &Value<T>) -> Option<u128> {
    match &value.value {
        ValueDef::Primitive(Primitive::U128(n)) => Some(*n),
        _ => None,
    }
}

/// Whether the runtime event is the named event of the `System` pallet.
fn is_system_event<T>(event: &Value<T>, name: &str) -> bool {
    let ValueDef::Variant(pallet) = &event.value else {
        return false;
    };
    if pallet.name != "System" {
        return false;
    }
    let Composite::Unnamed(inner) = &pallet.values else {
        return false;
    };
    matches!(inner.first().map(|v| &v.value), Some(ValueDef::Variant(v)) if v.name == name)
}

/// The dispatch class a `System` outcome event states in its `dispatch_info`.
fn class_of<T>(event: &Value<T>) -> Class {
    let ValueDef::Variant(pallet) = &event.value else {
        return Class::Unseen;
    };
    let Composite::Unnamed(inner) = &pallet.values else {
        return Class::Unseen;
    };
    let Some(ValueDef::Variant(outcome)) = inner.first().map(|v| &v.value) else {
        return Class::Unseen;
    };
    let class = match &outcome.values {
        Composite::Named(fields) => fields
            .iter()
            .find(|(name, _)| name == "dispatch_info")
            .and_then(|(_, info)| field(info, "class")),
        Composite::Unnamed(_) => None,
    };
    match class.map(|c| &c.value) {
        Some(ValueDef::Variant(class)) => match class.name.as_str() {
            "Normal" => Class::Normal,
            "Operational" => Class::Operational,
            "Mandatory" => Class::Mandatory,
            _ => Class::Unseen,
        },
        _ => Class::Unseen,
    }
}

/// The kind and fields of an `Assets.Transferred`, `Issued` or `Burned` event, if the runtime event is one.
fn asset_event_of<T>(event: &Value<T>) -> Option<(Kind, &Composite<T>)> {
    let ValueDef::Variant(pallet) = &event.value else {
        return None;
    };
    if pallet.name != "Assets" {
        return None;
    }
    let Composite::Unnamed(inner) = &pallet.values else {
        return None;
    };
    let ValueDef::Variant(variant) = &inner.first()?.value else {
        return None;
    };
    let kind = match variant.name.as_str() {
        "Transferred" => Kind::Transferred,
        "Issued" => Kind::Issued,
        "Burned" => Kind::Burned,
        _ => return None,
    };
    Some((kind, &variant.values))
}

/// The 32 bytes of an account id value (a composite of one composite of bytes, or of bytes).
fn account_of<T>(value: &Value<T>) -> Option<[u8; 32]> {
    let ValueDef::Composite(Composite::Unnamed(items)) = &value.value else {
        return None;
    };
    if let [inner] = items.as_slice() {
        return account_of(inner);
    }
    let bytes: Option<Vec<u8>> = items
        .iter()
        .map(|b| u128_of(b).and_then(|n| u8::try_from(n).ok()))
        .collect();
    bytes?.try_into().ok()
}

/// An asset's spelling: `n` for the local asset `Here(n)`; `None` for a location that is not a local asset.
fn asset_of<T>(value: &Value<T>) -> Result<Option<Id>, Error> {
    let ValueDef::Variant(location) = &value.value else {
        return Err(Error::Events("an asset id is not a location".to_owned()));
    };
    if location.name != "Here" {
        return Ok(None);
    }
    first_u128(&location.values)
        .and_then(|n| Id::new(n.to_string()))
        .map(Some)
        .ok_or_else(|| Error::Events("a local asset without its number".to_owned()))
}

/// The movement an `Assets.Transferred`, `Issued` or `Burned` event is, `None` only for an asset that is not a local
/// one (its location has no spelling here); any other field that can't be read is an error, never a silent skip.
fn transfer_of<T>(
    kind: Kind,
    fields: &Composite<T>,
    block: u64,
    extrinsic: u32,
    event: u32,
    position: u32,
    bytes: &[u8],
) -> Result<Option<Transfer>, Error> {
    let bad = |why: &str| Error::Events(why.to_owned());
    let Composite::Named(fields) = fields else {
        return Err(bad("an asset event's fields are not named"));
    };
    let get = |name: &str| {
        fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
            .ok_or_else(|| bad("an asset event lacks a field"))
    };
    let Some(asset) = asset_of(get("asset_id")?)? else {
        return Ok(None);
    };
    let account = |name: &str| {
        account_of(get(name)?)
            .map(|a| address::encode(&a))
            .and_then(Id::new)
            .ok_or_else(|| bad("an account is not an account id"))
    };
    let (from, to, amount) = match kind {
        Kind::Transferred => (Some(account("from")?), Some(account("to")?), "amount"),
        Kind::Issued => (None, Some(account("owner")?), "amount"),
        Kind::Burned => (Some(account("owner")?), None, "balance"),
    };
    Ok(Some(Transfer {
        kind,
        id: movement_id(block, extrinsic, event).ok_or_else(|| bad("a movement id"))?,
        transaction: transaction_hash(bytes),
        position,
        asset,
        amount: u128_of(get(amount)?)
            .and_then(|n| Amount::new(n.to_string()))
            .ok_or_else(|| bad("an amount is not an amount"))?,
        from,
        to,
    }))
}

/// An extrinsic's hash: `0x` and the lower-case hex of `blake2b-256` over its bytes as the block body carries them.
pub fn transaction_hash(extrinsic: &[u8]) -> String {
    let digest = blake2b(32, &[], extrinsic);
    let mut text = String::from("0x");
    for byte in digest.as_bytes() {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    //! The branches of `asset_of` and `transfer_of` that a SCALE-decoded event can't reach through the metadata's own
    //! types (the registry types the fields, so a decode that succeeds yields readable fields): tested over values built
    //! by hand, since the decoding is defensive about what the metadata promises.

    use super::*;

    fn num(n: u128) -> Value<()> {
        Value::u128(n)
    }

    fn account(byte: u8) -> Value<()> {
        // An account id: a composite of one composite of 32 bytes, as the registry decodes `AccountId32`.
        Value::unnamed_composite([Value::unnamed_composite((0..32).map(|_| num(byte.into())))])
    }

    fn here(n: u128) -> Value<()> {
        Value::unnamed_variant("Here", [num(n)])
    }

    fn fields(
        asset: Value<()>,
        from: Value<()>,
        to: Value<()>,
        amount: Value<()>,
    ) -> Composite<()> {
        Composite::named([
            ("asset_id", asset),
            ("from", from),
            ("to", to),
            ("amount", amount),
        ])
    }

    fn read(c: &Composite<()>) -> Result<Option<Transfer>, Error> {
        transfer_of(Kind::Transferred, c, 7, 1, 2, 0, b"extrinsic")
    }

    // verifies: DEC-28
    #[test]
    fn an_asset_is_a_local_number_or_another_location_and_nothing_else() {
        assert_eq!(asset_of(&here(101)).unwrap().unwrap().as_str(), "101");
        let sibling = Value::unnamed_variant("Sibling", [num(1)]);
        assert_eq!(asset_of(&sibling), Ok(None));
        assert!(matches!(asset_of(&num(5)), Err(Error::Events(_))));
        let numberless = Value::unnamed_variant("Here", []);
        assert!(matches!(asset_of(&numberless), Err(Error::Events(_))));
        let wrong = Value::unnamed_variant("Here", [Value::bool(true)]);
        assert!(matches!(asset_of(&wrong), Err(Error::Events(_))));
    }

    // verifies: DEC-28
    #[test]
    fn a_local_transfer_with_a_field_that_is_not_what_it_should_be_is_an_error() {
        let good = fields(here(101), account(1), account(2), num(500));
        assert!(read(&good).unwrap().is_some());
        // A foreign asset is skipped, whatever else the event holds.
        let foreign = fields(
            Value::unnamed_variant("Sibling", [num(1)]),
            num(0),
            num(0),
            num(0),
        );
        assert_eq!(read(&foreign), Ok(None));
        // Local assets: every other field must be readable.
        let bad_amount = fields(here(101), account(1), account(2), Value::bool(true));
        assert!(matches!(read(&bad_amount), Err(Error::Events(_))));
        let bad_from = fields(here(101), num(1), account(2), num(500));
        assert!(matches!(read(&bad_from), Err(Error::Events(_))));
        let short_to = fields(
            here(101),
            account(1),
            Value::unnamed_composite([Value::unnamed_composite([num(1)])]),
            num(500),
        );
        assert!(matches!(read(&short_to), Err(Error::Events(_))));
        let missing = Composite::named([("asset_id", here(101)), ("from", account(1))]);
        assert!(matches!(read(&missing), Err(Error::Events(_))));
        let unnamed = Composite::unnamed([here(101)]);
        assert!(matches!(read(&unnamed), Err(Error::Events(_))));
    }
}
