//! The intake contract's shapes, each mirroring its schema under `contracts/intake/schemas/`.

use alloc::{boxed::Box, collections::BTreeMap, string::String, vec::Vec};

use serde::{Deserialize, Deserializer, Serialize};

use super::Violation;
use crate::module_interface::Digest;
use crate::provider_role::{Fee, OuterNode, PayerInstruction, Reporting, SafeInteger};
use crate::router_api::{
    Amount, Endpoint, FeeFormula, Id, Objective, PositiveAmount, Timestamp, TupleKey,
};

/// Deserialises an optional field that, when present, holds a value: `null` is refused, as the schemas refuse it.
fn some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// The refusal of a list or a map written present and empty: the schemas leave an empty one out, so an explicit empty
/// one is not one of its forms.
pub const PRESENT_AND_EMPTY: &str = "a list or map present on the wire is not empty";

/// Deserialises a list the schemas require non-empty where present, refusing `null` and `[]`. Used with
/// `#[serde(default)]`, so an absent field is the empty list.
fn non_empty_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let items = Vec::<T>::deserialize(deserializer)?;
    if items.is_empty() {
        return Err(serde::de::Error::custom(PRESENT_AND_EMPTY));
    }
    Ok(items)
}

/// Deserialises a map the schemas require non-empty where present, refusing `null` and `{}`. Used with
/// `#[serde(default)]`, so an absent field is the empty map.
fn non_empty_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    let map = BTreeMap::<String, String>::deserialize(deserializer)?;
    if map.is_empty() {
        return Err(serde::de::Error::custom(PRESENT_AND_EMPTY));
    }
    Ok(map)
}

/// Refuses `rule`, unless a contract test switched it off on this thread (`T-020-45`): so the test sees each invalid
/// fixture break the one rule it names.
fn broke(rule: &'static str) -> Result<(), Violation> {
    if crate::rule_switch::switched_off(rule) {
        Ok(())
    } else {
        Err(Violation(rule))
    }
}

/// The most characters an input's name has.
pub const INPUT_NAME_MOST: usize = 128;

/// The most characters an input's value has.
pub const INPUT_VALUE_MOST: usize = 1024;

/// Whether `name` is an input's name, as provider-role's operations name one: lower-case words of `a-z`, `0-9` and
/// `_`, each starting with a letter, joined by `.`, up to [`INPUT_NAME_MOST`] characters (`payer.bank_account`).
pub fn is_input_name(name: &str) -> bool {
    name.len() <= INPUT_NAME_MOST
        && name.split('.').all(|word| {
            word.bytes().next().is_some_and(|c| c.is_ascii_lowercase())
                && word
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        })
}

/// Whether `value` is an input's value: 1 to [`INPUT_VALUE_MOST`] characters.
pub fn is_input_value(value: &str) -> bool {
    (1..=INPUT_VALUE_MOST).contains(&value.chars().count())
}

/// The most a count of seconds is: 2^53 - 1, so it survives a reader that holds numbers as IEEE doubles (provider-role's
/// `safe_integer`).
pub const SECONDS_MOST: u64 = 9_007_199_254_740_991;

/// An order request, as the caller files it with `open` (`REQ-ORD-19`, `REQ-OPS-5`). It names no caller: the transport
/// takes the caller from its certificate, and holds the key under the party it acts for. Schema:
/// `urn:rutent:intake:open-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct OpenRequest {
    /// The caller's own idempotency key, required: one order per key, under the party the caller acts for
    /// (`REQ-ORD-19`). Core never draws one for the caller.
    pub key: Id,
    /// The order's three parties.
    pub parties: Parties,
    /// The reserve the value leaves from, where the holder's account is.
    pub origin_reserve: Id,
    /// The user's session at the origin reserve, opened through policy: the reserve's yes is asked in it.
    pub session: Id,
    /// Where the value arrives.
    pub destination: Destination,
    /// The route asked for.
    pub route: RouteAsked,
    /// The inputs the order carries for tuples that require them, by name; absent where it carries none.
    #[serde(
        default,
        deserialize_with = "non_empty_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub inputs: BTreeMap<String, String>,
    /// The judgements the route's tuples need of a person; absent where it names none.
    #[serde(
        default,
        deserialize_with = "non_empty_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub needs: Vec<Need>,
}

/// The refusal of an input whose name or value breaks its grammar.
pub const INPUT_RULE: &str = "an input is named by lower-case words joined by `.`, up to 128 characters, and carries 1 to 1024 characters";

impl OpenRequest {
    /// Checks the rules of an order request the schema states too: each input's name and value hold to their grammar
    /// ([`is_input_name`], [`is_input_value`]).
    pub fn check(&self) -> Result<(), Violation> {
        if self
            .inputs
            .iter()
            .any(|(name, value)| !is_input_name(name) || !is_input_value(value))
        {
            broke(INPUT_RULE)?;
        }
        Ok(())
    }
}

/// An order's three parties, recorded apart (`REQ-ORD-17`). Schema: `urn:rutent:intake:common#/$defs/parties`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parties {
    /// The requester: the party the caller acts for.
    pub requester: Id,
    /// The beneficiary.
    pub beneficiary: Id,
    /// Where the beneficiary is a settlement account whose holder pays several payees from its book: the reserve that
    /// holds it. Absent where the beneficiary is the payee.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub settlement_account_at: Option<Id>,
    /// The payer.
    pub payer: Id,
}

/// Where an order's value arrives (`REQ-ORD-24`, `REQ-ORD-35`). Schema: `urn:rutent:intake:common#/$defs/destination`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    /// The reserve: the provider of the route's last deposit.
    pub reserve: Id,
    /// The outer node it deposits to (provider-role's).
    pub node: OuterNode,
    /// The account or address at the reserve, by reference: the requester's own, where it gives one.
    pub account: Id,
}

/// The route asked for, in router-api's terms. Core sets its request id and its round itself, for each round. Schema:
/// `urn:rutent:intake:common#/$defs/route_asked`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteAsked {
    /// Where the value starts.
    pub from: Endpoint,
    /// Where it must arrive: the destination's node and the asset delivered.
    pub to: Endpoint,
    /// What leaves `from`, in its unit.
    pub amount: PositiveAmount,
    /// What the router optimises for (`REQ-QTE-11`).
    pub objective: Objective,
    /// The least the customer accepts at `to`, in its unit (`REQ-ORD-27`); absent where it sets none.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub floor: Option<Amount>,
}

/// A judgement a route's tuple needs of a person: the contract's own shape. Schema:
/// `urn:rutent:intake:common#/$defs/need`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Need {
    /// The relying provider's tuple (router-api's).
    pub tuple: TupleKey,
    /// The person, by reference.
    pub person: Id,
    /// The verifier the provider's rules name.
    pub verifier: Id,
    /// The person's subject reference, the relying provider's: an identifier, as provider-role's judgement names its
    /// subject.
    pub subject: Id,
    /// The class judged: an identifier, as provider-role's judgement names its class.
    pub class: Id,
}

/// A `quote` call: show a quote for the order `open` gave. A repeat may route again and show a new quote; it opens no
/// order. Schema: `urn:rutent:intake:quote-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteRequest {
    /// The order, as `open` told it.
    pub order: Id,
}

/// An `accept` call: the customer's acceptance of the quote shown. A repeat after a lost answer records nothing more
/// and starts the order once. Schema: `urn:rutent:intake:accept-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptRequest {
    /// The order, as `open` told it.
    pub order: Id,
    /// The digest of the quote shown, as told: what is accepted.
    pub quote: Digest,
    /// The destination's new owner, where the order waits on its confirmation (`owner_changed`); absent otherwise.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub owner: Option<Id>,
    /// The transaction of a reserve's hold of the quote shown, which the acceptance redeems (`REQ-QTE-15`); absent
    /// where it names none.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub hold: Option<Id>,
}

/// A `told` call: what became of the order filed under a key, for a caller that lost its answer. Schema:
/// `urn:rutent:intake:told-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToldRequest {
    /// The key the order was filed under, by the party the caller acts for.
    pub key: Id,
}

/// Why an order can't proceed, as the stable class its caller is told (`REQ-ORD-18`): what it asks of them, and never a
/// provider's own text. The contract's own copy of Core's closed list. Schema:
/// `urn:rutent:intake:common#/$defs/refusal_class`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalClass {
    /// No route exists for this amount: another amount may have one.
    NoRouteForAmount,
    /// No route exists right now: the same request may have one later.
    NoRouteRightNow,
    /// The destination isn't resolved yet (`REQ-ORD-24`).
    DestinationNotYetResolved,
    /// The destination was resolved, and refused.
    DestinationRefused,
    /// Policy refused it.
    RefusedByPolicy,
    /// The caller's accountable party is past its bound.
    OverBound,
    /// The request breaks this deployment's rules for one.
    MalformedRequest,
    /// The destination's owner changed since it was resolved: the order waits for the customer (`REQ-ORD-24`).
    DestinationOwnerChanged,
    /// An input the decision rests on couldn't be read, so nothing is decided on it (`REQ-AUZ-5`). The same request
    /// may get an answer once it is read.
    MissingInput,
}

/// How a figure is shown to the customer (`REQ-QTE-7`, `REQ-QTE-10`). Schema:
/// `urn:rutent:intake:common#/$defs/shown_as`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownAs {
    /// A quote, before execution: not a promise.
    Quote,
    /// A quote with no firm rate, for a route with a segment over three calendar days, naming it.
    QuoteWithoutFirmRate,
    /// The price executed.
    Price,
}

/// Why an order waits. Schema: `urn:rutent:intake:told#/$defs/wait`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    /// Its destination isn't resolved yet: accept again later.
    DestinationNotYetResolved,
    /// Its destination's owner changed since it was asked for: the customer confirms the new owner, then accepts anew
    /// (`REQ-ORD-24`).
    OwnerChanged,
    /// Its destination, confirmed again right before the last segment would move value, didn't resolve: nothing moved,
    /// and the value rests where it is. The order is the customer's to act on: another destination, or a hand-on
    /// (`REQ-ORD-24`, `REQ-ORD-43`).
    DestinationRefused,
    /// Policy couldn't decide its authorisation: nothing moves on it (`REQ-AUZ-5`).
    PolicyNotKnown,
}

/// The quote shown to the customer: the route Core offers, built from the router's record, and nothing a provider
/// wrote (`REQ-ORD-10`, `REQ-ORD-18`). Schema: `urn:rutent:intake:common#/$defs/quote`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Quote {
    /// The order.
    pub order: Id,
    /// The choice round's decision record, by id, that chose the route.
    pub decision_record: Id,
    /// The chosen candidate.
    pub candidate: Id,
    /// Where the value starts.
    pub from: Endpoint,
    /// Where it arrives.
    pub to: Endpoint,
    /// What leaves `from`, in its unit.
    pub amount: PositiveAmount,
    /// What arrives at `to`, in its unit, before the operator's fee: the price's `arrives`.
    pub delivers: Amount,
    /// How it is shown: its price's `shown_as`.
    pub shown_as: ShownAs,
    /// What is shown of its price, line by line.
    pub price: Price,
}

/// The refusal of a quote shown otherwise than its price is.
pub const SHOWN_AS_ITS_PRICE: &str = "a quote is shown as its price is";

/// The refusal of a quote delivering other than its price says arrives.
pub const DELIVERS_WHAT_ARRIVES: &str = "a quote delivers what its price says arrives";

/// The refusal of a count of seconds past [`SECONDS_MOST`].
pub const SECONDS_RULE: &str = "a count of seconds is at most 2^53 - 1";

impl Quote {
    /// Checks the rules of a quote: those the schema can't state (it is shown as its price is, and delivers what its
    /// price says arrives), and the one it states too (a count of seconds is at most [`SECONDS_MOST`]).
    pub fn check(&self) -> Result<(), Violation> {
        if self.shown_as != self.price.shown_as {
            broke(SHOWN_AS_ITS_PRICE)?;
        }
        if self.delivers != self.price.arrives {
            broke(DELIVERS_WHAT_ARRIVES)?;
        }
        self.price.check()
    }
}

/// What the customer is shown of a route's price, line by line (`REQ-QTE-2`, `REQ-QTE-9`, `REQ-QTE-10`). Every
/// difference between what the providers' terms deliver (`providers_out`) and what the customer receives (`shown_out`)
/// is a line of its own: each charge a provider reports within what it gives out (`within`), then the operator's own
/// fee by its formula (`operator_fee`). `difference` is their sum. Schema: `urn:rutent:intake:common#/$defs/price`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    /// How it is shown.
    pub shown_as: ShownAs,
    /// What leaves the origin, in its unit.
    pub amount_in: Amount,
    /// Each segment, in order, part after part.
    pub segments: Vec<SegmentPrice>,
    /// What the providers' terms deliver at the destination, as they state it, in its unit.
    pub providers_out: Amount,
    /// Each charge a part's last segment reports within what it gives out, taken off `providers_out`.
    pub within: Vec<ReportedWithin>,
    /// What arrives at the destination: `providers_out` less every charge in `within`.
    pub arrives: Amount,
    /// The operator's own fee, by its formula, on what arrives, shown apart.
    pub operator_fee: OperatorFee,
    /// What the customer receives: `arrives` less the operator's fee.
    pub shown_out: Amount,
    /// `providers_out` less `shown_out`: the charges in `within` and the operator's fee, and nothing else.
    pub difference: Amount,
    /// The segments over three days, which leave the route no firm rate; empty where it has one.
    pub no_firm_rate: Vec<SlowSegment>,
}

impl Price {
    /// Checks the rule of a price the schema states too: each declared time is at most [`SECONDS_MOST`] seconds.
    pub fn check(&self) -> Result<(), Violation> {
        let seconds = self
            .segments
            .iter()
            .map(|s| s.declared_seconds)
            .chain(self.no_firm_rate.iter().map(|s| s.declared_seconds));
        if seconds.flatten().any(|s| s > SECONDS_MOST) {
            broke(SECONDS_RULE)?;
        }
        Ok(())
    }
}

/// One segment of the route shown. Schema: `urn:rutent:intake:common#/$defs/segment_price`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SegmentPrice {
    /// The part, by index.
    pub part: u32,
    /// The segment within the part, by index.
    pub operation: u32,
    /// The provider.
    pub provider: Id,
    /// Where it starts.
    pub from: Endpoint,
    /// Where it ends.
    pub to: Endpoint,
    /// What it takes in.
    pub amount_in: Amount,
    /// Its provider's fee, in the asset it takes in (provider-role's).
    pub fee: Fee,
    /// What it gives out, as its provider states it.
    pub amount_out: Amount,
    /// Whether its tuple reports what it gives out gross or net of its charge (provider-role's).
    pub reporting: Reporting,
    /// Its declared settlement time, in seconds from its start; absent where no figure it cites declares one.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub declared_seconds: Option<u64>,
    /// What its provider is held to from its start (`REQ-QTE-9`).
    pub held_to: HeldTo,
}

/// What a segment's provider is held to from the segment's start (`REQ-QTE-9`). Schema:
/// `urn:rutent:intake:common#/$defs/held_to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HeldTo {
    /// It settles within three days: its fee is committed from its start, and where it sets a rate, the rate moves
    /// against the customer by at most `rate_bps`.
    Committed {
        /// The largest move of its rate against the customer, in basis points; absent for a segment that sets no
        /// rate.
        #[serde(
            default,
            deserialize_with = "some",
            skip_serializing_if = "Option::is_none"
        )]
        rate_bps: Option<u16>,
        /// The operator's slippage limit for its tuple; absent for a segment that sets no rate.
        #[serde(
            default,
            deserialize_with = "some",
            skip_serializing_if = "Option::is_none"
        )]
        operator_limit_bps: Option<u16>,
    },
    /// It settles over three days, so it is free of those bounds.
    Free {},
}

/// A charge a segment reports within what it gives out, taken off what is shown as arriving. Schema:
/// `urn:rutent:intake:common#/$defs/reported_within`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedWithin {
    /// The part, by index.
    pub part: u32,
    /// The segment within the part, by index.
    pub operation: u32,
    /// The provider.
    pub provider: Id,
    /// The charge, in the destination's unit.
    pub charge: Amount,
}

/// The operator's own fee, by its formula, shown apart (`REQ-QTE-2`). Schema:
/// `urn:rutent:intake:common#/$defs/operator_fee`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorFee {
    /// The formula (router-api's).
    pub formula: FeeFormula,
    /// What it comes to on what arrives, in the destination's unit.
    pub amount: Amount,
}

/// A segment over three days, named (`REQ-QTE-10`). Schema: `urn:rutent:intake:common#/$defs/slow_segment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlowSegment {
    /// The part, by index.
    pub part: u32,
    /// The segment within the part, by index.
    pub operation: u32,
    /// The provider.
    pub provider: Id,
    /// Its tuple figure in the record's snapshot, by id.
    pub tuple: Id,
    /// Its declared settlement time, in seconds; absent where nothing declares one, which counts as over.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub declared_seconds: Option<u64>,
}

/// Where an order stands, as its caller is told. Schema: `urn:rutent:intake:told#/$defs/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Status {
    /// Opened; no quote shown yet.
    OutcomeToCome {},
    /// A quote is shown, to accept or decline.
    Quoted {
        /// The quote.
        quote: Box<Quote>,
        /// Its digest, Core's: what an acceptance names, as told.
        digest: Digest,
        /// Until when it is valid, where anything bounds it (`REQ-QTE-15`); absent otherwise.
        #[serde(
            default,
            deserialize_with = "some",
            skip_serializing_if = "Option::is_none"
        )]
        valid_until: Option<Timestamp>,
        /// What the payer would be asked to do, part by part, where a part's reserve's signed yes carries a payer
        /// instruction (provider-role 5.0.0): each as the reserve signed it, never rebuilt, and not part of the quote
        /// or its digest. Absent where none does, never present and empty.
        #[serde(
            default,
            deserialize_with = "non_empty_list",
            skip_serializing_if = "Vec::is_empty"
        )]
        payer_instructions: Vec<PartPayerInstruction>,
    },
    /// It waits.
    Waiting {
        /// Why.
        wait: Wait,
    },
    /// It can't proceed, for this class.
    CantProceed {
        /// The class.
        class: RefusalClass,
    },
    /// Accepted and started.
    Accepted {
        /// The acceptance's id.
        acceptance: Id,
        /// What the payer is to do, part by part, where a part's withdrawal's signed result carries a payer instruction
        /// (provider-role 5.0.0): each as the reserve signed it, never rebuilt. Absent where none does, never present
        /// and empty.
        #[serde(
            default,
            deserialize_with = "non_empty_list",
            skip_serializing_if = "Vec::is_empty"
        )]
        payer_instructions: Vec<PartPayerInstruction>,
    },
    /// Delivered: the value reached the destination. Added in 2.1.0.
    Delivered {
        /// The evidence the arrival rests on: the id the log's record of the last settlement cites.
        evidence: Id,
        /// When the log recorded it.
        at: Timestamp,
    },
    /// Stuck: Core's operators have it to settle (`REQ-ORD-6`). Added in 2.1.0.
    Stuck {
        /// Why it is stuck.
        class: StuckClass,
        /// How the operators settled it, once they have; absent while it is stuck.
        #[serde(
            default,
            deserialize_with = "some",
            skip_serializing_if = "Option::is_none"
        )]
        resolution: Option<Resolution>,
        /// The linked orders a part's value was handed on to, where the order is stuck still in another part or was
        /// settled to its origin (#635); a hand-on taken back names none. Absent where none was, never present and
        /// empty.
        #[serde(
            default,
            deserialize_with = "non_empty_list",
            skip_serializing_if = "Vec::is_empty"
        )]
        linked_orders: Vec<Id>,
    },
    /// Handed on: its stuck value went on to linked orders the customer accepted (`REQ-ORD-43`, #635), which carry it
    /// from there, each followed by its own `told`. So a customer whose answer to `accept_linked` was lost still finds
    /// the order its value went to, once the operators handed it on.
    HandedOn {
        /// The linked orders, at least one; a hand-on taken back names none.
        #[serde(deserialize_with = "non_empty_list")]
        linked_orders: Vec<Id>,
    },
}

/// A payer instruction one part's reserve signed, for the caller to hand the payer (provider-role 5.0.0): where the
/// part's withdrawal's payment method has the payer act, what the module created for that order, as the reserve's signed
/// statement carries it. Core takes it from the statement, checked, and hands it on unchanged: it never rebuilds it and
/// never reads `value`. It never carries the payer's or the payee's own key, name or account. Schema:
/// `urn:rutent:intake:told#/$defs/part_payer_instruction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartPayerInstruction {
    /// The part, by index, as the quote's segments name it.
    pub part: u32,
    /// The instruction, as the part's reserve signed it.
    pub instruction: PayerInstruction,
}

/// Why an order is stuck: intake's own copy of Core's two reasons, in the same spelling. Schema:
/// `urn:rutent:intake:told#/$defs/stuck_class`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StuckClass {
    /// It took longer than its provider's time allows.
    OverTime,
    /// A party disputes it.
    Dispute,
}

/// Where the operators settled a stuck order's value: back to the origin. Settled on to the destination, the order
/// completes and is told `delivered`, so that is no resolution of a stuck order. Schema:
/// `urn:rutent:intake:told#/$defs/settled_to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettledTo {
    /// Back to the origin.
    Origin,
}

/// How a stuck order was settled. Schema: `urn:rutent:intake:told#/$defs/resolution`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    /// Where the value went.
    pub to: SettledTo,
    /// The evidence the settlement rests on.
    pub evidence: Id,
    /// When the log recorded it.
    pub at: Timestamp,
}

/// What a caller is told about its request: refused with no order, or an order that exists and where it stands
/// (`REQ-ORD-19`). The answer of `open`, `quote`, `accept` and `told` where Core has something to tell. Schema:
/// `urn:rutent:intake:told`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    remote = "Self",
    tag = "told",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Told {
    /// Refused: no order exists.
    Refused {
        /// The class.
        class: RefusalClass,
    },
    /// An order exists.
    Exists {
        /// The order.
        order: Id,
        /// Where it stands.
        status: Status,
    },
}

/// The refusal of a told order whose quote is another order's.
pub const QUOTE_OF_THE_ORDER: &str = "a quote told of an order is that order's";

impl Told {
    /// Checks the rule of what is told the schema can't state: a quote told of an order is that order's.
    pub fn check(&self) -> Result<(), Violation> {
        if let Told::Exists {
            order,
            status: Status::Quoted { quote, .. },
        } = self
            && &quote.order != order
        {
            broke(QUOTE_OF_THE_ORDER)?;
        }
        Ok(())
    }
}

/// Why a call answered nothing to tell: the transport's answer where Core was reached and told nothing of the order.
/// Nothing after the failing step was recorded. Schema: `urn:rutent:intake:not-told`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "not_told", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotTold {
    /// Another body under a key the caller's party used: it opens nothing and records nothing (`REQ-ORD-19`).
    Conflicting {
        /// The order the key opened, where it opened one.
        #[serde(
            default,
            deserialize_with = "some",
            skip_serializing_if = "Option::is_none"
        )]
        order: Option<Id>,
    },
    /// No order of that id, or under that key, that the caller may see.
    NoSuchOrder {},
    /// The caller isn't acting for the requester the body names, in the customer's role: it makes no request.
    NotTheRequester {},
    /// Policy refused the caller the order's status: no more is said, neither the order's state nor a class. What the
    /// call did stands.
    ReadRefused {},
    /// An acceptance under way is carried on only by the actor whose authorisation policy permitted.
    OtherActor {},
    /// Policy refused the caller, of this class; the order stands as it was.
    Refused {
        /// The class.
        class: RefusalClass,
    },
    /// The acceptance names no quote shown for the order, or one since replaced.
    NotTheQuoteShown {},
    /// The order isn't at the step the call needs.
    NotNow {},
    /// The route offered can't be run: no reserve's yes to cite, or a part Core can't run.
    Unofferable {},
    /// The hold the acceptance names isn't redeemed: nothing was recorded for the acceptance, and the order stands as
    /// it was, quoted (`REQ-QTE-15`).
    HoldNotRedeemed {},
    /// The log or policy couldn't answer now: send the same call again.
    Unavailable {},
}

/// An `open_session` call: open, through policy, the session an order names, at the reserve that holds the account
/// (`REQ-CAT-3`). It names no caller: the transport takes the caller from its certificate. Schema:
/// `urn:rutent:intake:open-session-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenSessionRequest {
    /// The caller's id for the session: what its orders' `session` names.
    pub session: Id,
    /// The account the session speaks for.
    pub account: Id,
    /// The party that holds the account, where it isn't the caller's own: a delegate opens on its holder's account.
    /// Absent where the caller's party holds it.
    #[serde(
        default,
        deserialize_with = "some",
        skip_serializing_if = "Option::is_none"
    )]
    pub holder: Option<Id>,
    /// The latest the session may end.
    pub until: Timestamp,
}

/// Why policy opened no session, as a stable class (`REQ-AUZ-1`, `REQ-AUZ-5`): the contract's own copy of policy's
/// closed list of refusal classes, with `not_known` of its own. Schema:
/// `urn:rutent:intake:session-told#/$defs/session_refusal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRefusal {
    /// The actor's role or permissions don't allow it (`REQ-AUZ-2`, `REQ-AUZ-6`, `REQ-AUZ-7`).
    NotPermitted,
    /// An input the decision needs is missing (`REQ-AUZ-5`).
    MissingInput,
    /// It isn't inside the authorisation it names (`REQ-AUZ-3`).
    OutsideAuthorisation,
    /// The accountable party is past its bound (`REQ-OPS-1`, `REQ-AUZ-8`, `REQ-CPL-5`).
    OverBound,
    /// The actor acts for no identified accountable party (`REQ-AUZ-8`).
    NoAccountableParty,
    /// The same accountable party would both decide a stuck order's outcome and move its value (`REQ-AUZ-4`).
    SameActor,
    /// Policy couldn't decide, so no session opened (`REQ-AUZ-5`).
    NotKnown,
}

/// What an `open_session` caller is told: the session opened, until when, or refused, with policy's class. Schema:
/// `urn:rutent:intake:session-told`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionTold {
    /// Opened.
    Opened {
        /// The session, as the request named it.
        session: Id,
        /// When it ends, by Core's clock: never later than the request's `until`.
        expires_at: Timestamp,
    },
    /// Refused: no session opened.
    Refused {
        /// Why, as policy's class.
        why: SessionRefusal,
    },
}

/// An `accept_linked` call (#635): the customer hands the value of a stuck part of its order on to a linked order, from
/// the holding account where the value rests. It names no caller, and no amount: Core takes the amount from its own
/// record of the value resting there, and a body naming one is refused. Its floor is required. Schema:
/// `urn:rutent:intake:accept-linked-request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct AcceptLinkedRequest {
    /// The original order, the caller's own, whose stuck part's value is handed on.
    pub from: Id,
    /// The provider of the holding account where the part's value rests.
    pub holder: Id,
    /// The caller's open session.
    pub session: Id,
    /// The linked route asked for, from where the value rests.
    pub route: LinkedRouteAsked,
    /// The inputs the linked route's tuples need, by name; absent where it carries none.
    #[serde(
        default,
        deserialize_with = "non_empty_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub inputs: BTreeMap<String, String>,
    /// The least the customer takes at `route.to`, in its unit (`REQ-ORD-27`): required on this call.
    pub floor: PositiveAmount,
}

impl AcceptLinkedRequest {
    /// Checks the rules the schema states too: each input's name and value hold to their grammar.
    pub fn check(&self) -> Result<(), Violation> {
        if self
            .inputs
            .iter()
            .any(|(name, value)| !is_input_name(name) || !is_input_value(value))
        {
            broke(INPUT_RULE)?;
        }
        Ok(())
    }
}

/// The linked route asked for, in router-api's terms, with no amount: Core sets its request id, its round and its
/// amount, the value resting where it starts. Schema: `urn:rutent:intake:accept-linked-request#/$defs/linked_route`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedRouteAsked {
    /// Where the value rests: the holding account's inner node and the asset there.
    pub from: Endpoint,
    /// Where it must arrive: the original order's destination node and to asset.
    pub to: Endpoint,
    /// What the router optimises for (`REQ-QTE-11`).
    pub objective: Objective,
}

/// Where the log holds an entry: the log, the entry's place in it from 0, and the SHA-256 digest of its canonical JSON.
/// Schema: `urn:rutent:intake:linked-told#/$defs/receipt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogReceipt {
    /// The log.
    pub log: Id,
    /// The entry's place, from 0.
    pub index: SafeInteger,
    /// The entry's digest.
    pub entry: Digest,
}

/// What `accept_linked` is told (#635). Schema: `urn:rutent:intake:linked-told`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "linked", rename_all = "snake_case", deny_unknown_fields)]
pub enum LinkedTold {
    /// The linked order was accepted: routed, shown and accepted in the caller's name. Nothing moved: it starts once
    /// the operators hand the stuck part's value on to it.
    Accepted {
        /// The linked order.
        order: Id,
        /// The caller's acceptance of it.
        acceptance: Id,
        /// The digest of the quote shown for it, which the acceptance names.
        quote: Digest,
        /// Where the log holds the acceptance.
        receipt: LogReceipt,
    },
    /// The stuck part already has its linked order, which is named: one per stuck part. Nothing was recorded.
    AlreadyLinked {
        /// The linked order the part has.
        order: Id,
    },
    /// No linked order was accepted, for this reason.
    Refused {
        /// Why.
        why: LinkedRefusal,
    },
}

/// Why `accept_linked` accepted no linked order. Schema: `urn:rutent:intake:linked-told#/$defs/linked_refusal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkedRefusal {
    /// The caller isn't the original order's requester, in the customer's role, or there is no such order it may see.
    NotTheRequester,
    /// The session isn't one policy opened for the requester, still open.
    SessionNotOpen,
    /// No part of the order stands stuck with its value at the named holder's account.
    NotStuckThere,
    /// More than one part of the order stands stuck at that holder, and the call names none.
    SeveralStuckThere,
    /// The route doesn't start where the stuck value rests.
    NotFromWhereItRests,
    /// The route doesn't end at the original order's destination node and to asset.
    ElsewhereThanItsEnd,
    /// No route from where the value rests is offered.
    NoRoute,
    /// The route offered isn't one part starting at an inner node, or its starting provider's yes isn't held.
    Unofferable,
    /// Policy didn't permit the authorisation the acceptance names.
    NotAuthorised,
    /// The log, policy or the register of linked routes couldn't answer now: send the same call again.
    Unavailable,
}

macro_rules! checked_serde {
    ($($name:ident),*) => {$(
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                $name::serialize(self, serializer)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                use serde::de::Error as _;
                let value = $name::deserialize(deserializer)?;
                value.check().map_err(D::Error::custom)?;
                Ok(value)
            }
        }
    )*};
}

checked_serde!(OpenRequest, AcceptLinkedRequest, Quote, Told);
