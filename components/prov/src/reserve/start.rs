//! The hand-on start question, put to a reserve through the platform (`REQ-ORD-16`, `REQ-ORD-40`, `REQ-ORD-43`).
//!
//! The reserve that holds a stuck order's value at a node is asked, once, to start a linked order's route from that
//! value. It answers with its own signed [`ReserveRecord`], which is its word that it holds the value for the stuck
//! order and now starts a route for the linked one, or it refuses. The question moves no value out of the reserve's
//! books, so a refusal starts nothing, and it is never a dry run.
//!
//! This file owns the platform's side: whether the reserve's release lists the kind ([`handles`]), the question put
//! through [`Platform::handle`], and what the answer is read as. The caller supplies everything that needs the
//! operator's own records: the statement, already made and shown (the caller refuses to pass a statement on that its
//! own records didn't attribute), and a check that a signed statement verifies as the catalogue verifies it, under the
//! reserve's statements key in force at the question's time and the protocol versions the flight began under.
//!
//! - The answer is read as **started** only when the contract's pure check finds nothing
//!   ([`check_hand_on_start_answer`]), and the answer and the record in it each verify.
//! - A refusal the reserve gave is **refused**, with its class, when the answer is the reserve's own and under the
//!   question's transaction.
//! - Anything else the module answered is **unknown**: a mismatch, an answer that doesn't verify, an unreadable one,
//!   a record in another unit. It carries the answer, so the log can keep it.
//! - A platform refusal is reported as it came. Whether it proves that nothing was passed out is the caller's.

use rutent_contracts::module_interface::OperationKind;
use rutent_contracts::provider_role::{
    HandOnStartOutcome, HandOnStartResult, Operation, ResultBody, StartRefusal, Statement,
    check_hand_on_start_answer,
};

use crate::module::platform::{Platform, World};
use crate::module::types::{Handled, PlatformRefusal};

/// What the reserve answered, `started`: its own record of the start, kept as the signed bytes it answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The reserve that answered.
    pub reserve: String,
    /// The node.
    pub node: String,
    /// The asset.
    pub asset: String,
    /// The amount, in the asset's unit at the node.
    pub amount: u128,
    /// The stuck order.
    pub from_order: String,
    /// The transaction of the operation that brought the value to the node.
    pub into: String,
    /// The linked order.
    pub to_order: String,
    /// The reserve's own reference of the start: one reference starts one route.
    pub reference: String,
    /// The transaction the question was asked under.
    pub transaction: String,
    /// The reserve's signed answer, as received, whole.
    pub answer: Vec<u8>,
}

/// What came back from asking a reserve to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The reserve started the route from the value: its record, which verifies and answers the question.
    Started(Started),
    /// The reserve refused, attributed and under the question's transaction: nothing started.
    Refused {
        /// Why.
        class: StartRefusal,
        /// The signed answer.
        answer: Vec<u8>,
    },
    /// The reserve answered, and what it answered is no start and no refusal of this question: it differs from the
    /// question, or it, or the record in it, doesn't verify, or it can't be read.
    Unknown {
        /// The signed answer, where the platform gave one that can be kept.
        answer: Vec<u8>,
    },
    /// The platform refused to run the question, or ended it with no answer.
    Platform(PlatformRefusal),
}

/// Whether the reserve's release in force lists `hand_on_start` in the kinds it handles. A reserve whose release doesn't
/// is never asked (`REQ-ORD-16`).
pub fn handles<W: World>(platform: &Platform<W>, provider: &str) -> bool {
    platform.handles(provider, OperationKind::HandOnStart)
}

/// Puts `question`, the operator's signed hand-on start statement, to its reserve through `platform`, and reads the
/// answer. `verifies` says whether a signed statement, given as received, verifies as the catalogue verifies it: under
/// the key the reserve's advertisement lists for statements, in force when the question was asked, in the deployment
/// and the protocol version the question's flight began under.
///
/// Nothing but the question is handed to the module, and it moves no value.
pub fn ask<W: World>(
    platform: &mut Platform<W>,
    question: &Statement<Operation>,
    verifies: &dyn Fn(&[u8]) -> bool,
) -> Asked {
    let Operation::HandOnStart(asked) = &question.statement else {
        return Asked::Platform(PlatformRefusal::NotHandled);
    };
    let signed = match platform.handle(&asked.provider, question) {
        Handled::Answered(result) => *result,
        Handled::Refused(why) => return Asked::Platform(why),
    };
    read(question, &signed, verifies)
}

/// What `signed`, the module's answer to `question`, is read as: the part of [`ask`] that needs no platform.
pub fn read(
    question: &Statement<Operation>,
    signed: &Statement<ResultBody>,
    verifies: &dyn Fn(&[u8]) -> bool,
) -> Asked {
    let Ok(answer) = serde_json::to_vec(signed) else {
        return Asked::Unknown { answer: Vec::new() };
    };
    let ResultBody::HandOnStart(HandOnStartResult { outcome, .. }) = &signed.statement else {
        return Asked::Unknown { answer };
    };
    if check_hand_on_start_answer(question, signed).is_err() || !verifies(&answer) {
        return Asked::Unknown { answer };
    }
    match outcome {
        HandOnStartOutcome::Refused(refused) => Asked::Refused {
            class: refused.refusal.clone(),
            answer,
        },
        HandOnStartOutcome::Started(started) => {
            let record = &started.record;
            let verified = serde_json::to_vec(record.as_ref()).is_ok_and(|bytes| verifies(&bytes));
            let units = record.statement.amount.parse::<u128>();
            match (verified, units) {
                (true, Ok(amount)) => Asked::Started(Started {
                    reserve: record.maker.clone(),
                    node: record.statement.node.clone(),
                    asset: record.statement.asset.clone(),
                    amount,
                    from_order: record.statement.from_order.clone(),
                    into: record.statement.into.clone(),
                    to_order: record.statement.to_order.clone(),
                    reference: record.statement.reference.clone(),
                    transaction: record.statement.transaction.clone(),
                    answer,
                }),
                _ => Asked::Unknown { answer },
            }
        }
    }
}
