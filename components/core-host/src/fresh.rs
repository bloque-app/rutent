//! Fresh identifiers from the operating system (`REQ-CAT-5`; `T-025-05`'s finding L1).
//!
//! Each identifier Core draws (a question's transaction, a request, a snapshot, a charge) is 128 bits from the operating
//! system's generator, written as hex. Nothing is seeded and nothing is counted: no identifier lets a provider recover
//! another, or tell how many lie between two. The scenarios' seeded source is replayable by design and never reaches
//! the core host (`tools/boundary-check`).

use rutent_contracts::router_api::Id;
use rutent_core_orch::rounds::Fresh;

/// The bits of randomness in each identifier.
pub const BITS: usize = 128;

/// Identifiers drawn from the operating system's generator.
#[derive(Debug, Default)]
pub struct OsFresh {
    _private: (),
}

impl OsFresh {
    /// A source over the operating system's generator.
    pub fn new() -> Self {
        Self::default()
    }

    /// The next identifier, or `None` where the generator gave nothing.
    pub fn draw(&mut self) -> Option<Id> {
        let mut bytes = [0u8; BITS / 8];
        getrandom::fill(&mut bytes).ok()?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Id::new(format!("id-{hex}"))
    }
}

impl Fresh for OsFresh {
    /// An identifier never drawn before, but by a chance of one in 2^64 among 2^64 draws.
    ///
    /// # Panics
    ///
    /// Where the operating system's generator fails: no identifier is ever made any other way.
    fn id(&mut self) -> Id {
        self.draw()
            .expect("the operating system's random generator answers")
    }
}
