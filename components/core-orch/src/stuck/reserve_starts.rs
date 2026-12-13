//! The port the mover reaches a reserve through to start a hand-on (design note 8.4.4, Shape A): the types and the trait
//! lane A2 defines for the mover's reserve arm, restated here, in shape and text, so the platform's implementation (the
//! transport call's, lane A3) builds against them. The two lanes' definitions are the same; whichever merges second
//! keeps one.

use rutent_contracts::module_interface::PlatformRefusal;
use rutent_contracts::router_api::{Id, PositiveAmount};

/// What the caller is shown the operator's signed `hand_on_start` question through, before the reserve is handed it:
/// the transaction it is asked under, and the statement's signed bytes. The call answers whether the question was
/// recorded attributed; `false` means the reserve must not be handed it.
///
/// (Until the transport call lands, the statement is carried as the bytes the operator signed; the frozen trait of the
/// design note shows a typed statement, and takes its type from the transport call's operation.)
pub type ShowStart<'a> = dyn FnMut(&Id, &[u8]) -> bool + 'a;

/// What the reserve is asked: where each field comes from is Core's records, never the caller (design note 8.4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOnStartAsk {
    /// The transaction the question is asked under, drawn by Core once for the flight.
    pub transaction: Id,
    /// The reserve asked, which holds the value.
    pub provider: Id,
    /// The inner node the value rests at.
    pub node: Id,
    /// The asset.
    pub asset: String,
    /// The amount, all of what the part holds.
    pub amount: PositiveAmount,
    /// The stuck order whose value is handed on.
    pub from_order: Id,
    /// The segment of that order that brought the value to the node.
    pub into: Id,
    /// The linked order the value goes on to.
    pub to_order: Id,
    /// The linked order's first segment.
    pub first_segment: String,
    /// At a public node whose holding account is the reserve's own, that account's address.
    pub account: Option<String>,
}

/// What the reserve answered, `started`: its own record of the start, kept as the signed bytes it answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveStarted {
    /// The reserve that answered.
    pub reserve: String,
    /// The node.
    pub node: String,
    /// The asset.
    pub asset: String,
    /// The amount, in the asset's unit.
    pub amount: u128,
    /// The stuck order.
    pub from_order: String,
    /// The segment that brought the value.
    pub into: String,
    /// The linked order.
    pub to_order: String,
    /// The reserve's own reference of the start.
    pub reference: String,
    /// The transaction the question was asked under.
    pub transaction: String,
    /// The reserve's signed answer, as received.
    pub answer: Vec<u8>,
}

/// Why a refusal was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalClass {
    /// The reserve doesn't hold the value.
    NotHeld,
    /// It holds another amount.
    AnotherAmount,
    /// It started a route on this value already.
    AlreadyStarted,
    /// Not now.
    NotNow,
}

/// What came back other than `started`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReserveStartError {
    /// The question was never shown, so nothing was handed over.
    NotShown,
    /// The platform refused in a way that may prove nothing passed out ([`nothing_passed_out`] decides).
    NothingPassedOut(PlatformRefusal),
    /// The reserve answered `refused`, attributed, under the question's transaction, made by itself.
    Refused {
        /// Why.
        class: RefusalClass,
        /// The signed answer.
        answer: Vec<u8>,
    },
    /// An answer that doesn't match the question.
    Mismatch {
        /// The signed answer.
        answer: Vec<u8>,
    },
    /// No answer.
    NoAnswer,
}

/// The port the mover reaches a reserve through (design note 8.4.4): the platform's implementation is the transport
/// call's; the mover's tests run against a fake.
pub trait ReserveStarts {
    /// Whether `provider`'s admitted release lists `hand_on_start` in `handles` (G10).
    fn handles(&self, provider: &str) -> bool;

    /// Asks the reserve once: `shown` is called with the operator's signed statement before the reserve is handed
    /// anything, and a `false` answer means it isn't handed over (`ReserveStartError::NotShown`).
    fn ask(
        &mut self,
        ask: &HandOnStartAsk,
        shown: &mut ShowStart<'_>,
    ) -> Result<ReserveStarted, ReserveStartError>;
}
