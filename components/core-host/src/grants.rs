//! A provider joining the catalogue on the core host (`T-030-16`, part 2; the engineer's rulings of 2026-12-04, items 5
//! and 6): its advertisement received, and its grant, with the grant's terms kept for the next start.
//!
//! - **`advertise`.** A provider's signed advertisement, as the bytes it was made in, handed to Core's own entry point
//!   (`settings::listing::advertise`): kept in the evidence store, stated in the log as its maker's claim, and listed in
//!   the catalogue where the log's key register accepted that very statement. It is the provider's word, not a
//!   decision: the log attributes it by its signature, whoever relays it.
//! - **`grant`.** The operator's grant of a provider, decided by policy tuple by tuple as Core's own command decides it
//!   (`settings::grant::grant`, `CatalogueChange::Grant`), trusting the advertisement's key and granting the tuples it
//!   offers (a verifier's classes, where it offers no reserve). Its terms (the party, the expiry, the categories and the
//!   reversal capacity, which `core-internal`'s `change_catalogue` doesn't carry) are first kept as the operator's
//!   statement of shape `grant-terms`, appended as a stated entry about nothing.
//! - **On reopen** the catalogue's rebuild is handed back each provider's terms, read from its latest kept `grant-terms`
//!   statement and held to the log's commitment (`CoreHost::reopen_core`). Terms that are altered or missing don't let
//!   the host start: the evidence store refuses altered bytes as it opens, and the log refuses itself where a verified
//!   statement isn't kept. Were either to pass, the rebuild, handed no terms, would skip the grant, and the provider
//!   would come back ungranted, failing closed.

use base64::Engine as _;
use rutent_contracts::core_internal::{Actor, GRANT_TERMS_SHAPE, GrantTerms};
use rutent_contracts::provider_role::{
    Advertisement, Signature, SignatureScheme, Statement, signing_input,
};
use rutent_core_orch::rounds::OperatorKey as _;
use rutent_core_orch::settings::grant::{GrantAsked, Granted, grant};
use rutent_core_orch::settings::listing::{Advertised, Advertising, advertise};
use rutent_core_orch::snapshot::Clock as _;
use rutent_prov::catalogue::{Bond, Instant, ReversalCapacity};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::CoreHost;
use crate::calls::Answered;
use crate::transport::refusal;

/// The body of `grant`, beside its `role`: the provider's signed advertisement, in standard base64 of the bytes it was
/// made in, and the grant's terms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantCall {
    advertisement: String,
    terms: GrantTerms,
}

/// The body of `advertise`, beside its `role`: the provider's signed advertisement, as for `grant`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdvertiseCall {
    advertisement: String,
}

fn done(value: Value) -> Answered {
    (
        200,
        serde_json::to_vec(&json!({ "done": value })).unwrap_or_default(),
    )
}

fn not_done(why: &str) -> Answered {
    (
        200,
        serde_json::to_vec(&json!({ "not_done": why })).unwrap_or_default(),
    )
}

/// The catalogue's instant of a timestamp, in whole seconds.
fn instant(at: &rutent_contracts::router_api::Timestamp) -> Instant {
    Instant(u64::try_from(at.unix_nanos().div_euclid(1_000_000_000)).unwrap_or(0))
}

/// The platform's terms of a grant, from the operator's stated ones, granted by `granted_by` at `granted_at`: Core sets
/// the grant's id and tuples from the log. `None` where the stated capacity isn't one the platform takes.
pub fn platform_terms(
    terms: &GrantTerms,
    granted_by: &str,
    granted_at: Instant,
) -> Option<rutent_prov::catalogue::GrantTerms> {
    let capacity = &terms.reversal_capacity;
    let reversal_capacity = ReversalCapacity::check(
        Bond {
            asset: capacity.bond.asset.as_str().to_owned(),
            amount: capacity.bond.amount.get(),
            held_by: capacity.bond.held_by.as_str().to_owned(),
        },
        capacity.ceiling.get(),
        capacity.checked_by.as_str(),
        instant(&capacity.checked_at),
    )
    .ok()?;
    Some(rutent_prov::catalogue::GrantTerms {
        id: format!("grant-{}", terms.provider.as_str()),
        provider: terms.provider.as_str().to_owned(),
        party: terms.party.as_str().to_owned(),
        granted_by: granted_by.to_owned(),
        granted_at,
        expires_at: instant(&terms.expires_at),
        categories: terms.categories.clone(),
        tuples: Vec::new(),
        reversal_capacity,
    })
}

impl CoreHost {
    /// Hands an advertisement Core listed, as the bytes it was made in, to the platform's world (`T-030-16`, part 4a, gap
    /// B): the credential proxy finds a provider's statement keys in its accepted advertisement, and retires a provider
    /// it has none for, so before this no operation reached a module on the core host. A refusal is kept, by its maker
    /// ([`CoreHost::advertisements_refused`]), and answered.
    pub(crate) fn hand_to_world(&mut self, bytes: &[u8]) -> Result<(), String> {
        let ad = serde_json::from_slice::<Statement<Advertisement>>(bytes)
            .map_err(|e| format!("not an advertisement: {e}"))?;
        let maker = ad.maker.clone();
        self.platform.world.advertise(ad).map_err(|refusal| {
            let why = format!("{refusal:?}");
            self.advertisements_refused.push((maker, why.clone()));
            why
        })
    }

    /// Each listed advertisement the platform's world refused, by its maker, with why.
    pub fn advertisements_refused(&self) -> &[(String, String)] {
        &self.advertisements_refused
    }

    /// Signs `body` as the operator's statement of shape `shape`, made now: the envelope Core's rounds sign their
    /// questions in.
    fn operator_statement<T: serde::Serialize>(&mut self, shape: &str, body: T) -> Option<Vec<u8>> {
        let made_at = self.clock.now().timestamp()?;
        let mut statement = Statement {
            deployment: self.bounds.deployment.clone(),
            protocol_version: self.bounds.protocol_version.as_str().to_owned(),
            shape: shape.to_owned(),
            maker: self.operator.acts.as_str().to_owned(),
            made_at: made_at.as_str().to_owned(),
            signature: Signature {
                scheme: SignatureScheme::Ed25519,
                key: self.signer.key(),
                value: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 64]),
            },
            statement: body,
        };
        let unsigned = serde_json::to_vec(&statement).ok()?;
        let input = signing_input(&unsigned).ok()?;
        statement.signature.value =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.signer.sign(&input)?);
        serde_json::to_vec(&statement).ok()
    }

    /// Grants the provider `body` names, by `caller`, as the module's documentation gives.
    pub(crate) fn grant_provider(&mut self, caller: &Actor, body: Value) -> Answered {
        let Ok(GrantCall {
            advertisement,
            terms,
        }) = serde_json::from_value(body)
        else {
            return (400, refusal("the body is not the call's"));
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(advertisement) else {
            return (400, refusal("the advertisement is standard base64"));
        };
        let Ok(ad) = serde_json::from_slice::<Statement<Advertisement>>(&bytes) else {
            return (
                400,
                refusal("the advertisement is not a provider's advertisement"),
            );
        };
        if ad.statement.provider != terms.provider.as_str() {
            return (
                400,
                refusal("the terms name another provider than the advertisement"),
            );
        }
        let Some(now) = self.clock.now().timestamp() else {
            return not_done("Core's clock can't be read");
        };
        let Some(platform_terms) = platform_terms(&terms, caller.acts.as_str(), instant(&now))
        else {
            return (
                400,
                refusal("the reversal capacity is not one the platform takes"),
            );
        };
        // The terms, kept first as the operator's statement, so a Core that reopens holds them.
        let Some(statement) = self.operator_statement(GRANT_TERMS_SHAPE, &terms) else {
            return not_done("the terms can't be signed");
        };
        let operator = self.operator.clone();
        let stated = match self
            .keep_statement(&statement)
            .and_then(|commitment| self.state_kept(&statement, &commitment, &operator))
        {
            Ok(receipt) => receipt,
            Err(e) => return not_done(&format!("the terms can't be kept: {e:?}")),
        };
        // A verifier advertises classes, not tuples: its grant names a class, one for each.
        let classes = ad
            .statement
            .offers
            .verifier
            .as_ref()
            .filter(|_| ad.statement.offers.reserve.is_none())
            .map(|v| v.classes.clone())
            .unwrap_or_default();
        let granting: Vec<Granted> = rutent_prov::catalogue::tuples_of(&ad.statement)
            .into_iter()
            .map(|tuple| Granted::Tuple {
                id: crate::host::tuple_id(terms.provider.as_str(), &tuple),
                tuple,
            })
            .chain(
                classes
                    .iter()
                    .filter_map(|c| rutent_contracts::router_api::Id::new(c.as_str()))
                    .map(Granted::Class),
            )
            .collect();
        let mut decisions = self.policy.clone();
        let core = self.core.clone();
        let granted = grant(
            &mut self.general,
            &mut decisions,
            &mut self.catalogue,
            &self.clock,
            &mut self.fresh,
            &GrantAsked {
                provider: &terms.provider,
                advertising_key: &ad.signature.key,
                granting: &granting,
                terms: &platform_terms,
                caller,
                core: &core,
            },
        );
        match granted {
            Ok(effects) => done(json!({ "terms": stated, "effects": effects })),
            Err(e) => not_done(&format!("{e:?}")),
        }
    }

    /// Receives the advertisement `body` carries, as the module's documentation gives.
    pub(crate) fn advertise_provider(&mut self, body: Value) -> Answered {
        let Ok(AdvertiseCall { advertisement }) = serde_json::from_value(body) else {
            return (400, refusal("the body is not the call's"));
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(advertisement) else {
            return (400, refusal("the advertisement is standard base64"));
        };
        let Some(received_at) = self.clock.now().timestamp() else {
            return not_done("Core's clock can't be read");
        };
        let log = std::rc::Rc::clone(&self.log);
        let history = move || log.borrow().entries().to_vec();
        let register = std::rc::Rc::clone(&self.log);
        let accepted = move |maker: &str| {
            register
                .borrow()
                .accepted_advertisement(maker)
                .map(|a| a.commitment)
        };
        // The advertisement listed, handed to the platform's world once Core is done with it (gap B).
        let mut listed: Option<Vec<u8>> = None;
        let mut joined = |_: &mut rutent_prov::catalogue::Catalogue, bytes: &[u8]| {
            listed = Some(bytes.to_vec());
        };
        let advertised = advertise(
            &bytes,
            &mut self.catalogue,
            &mut Advertising {
                log: &mut self.general,
                history: &history,
                evidence: &mut self.keeper,
                received_at,
                accepted: &accepted,
                joined: &mut joined,
            },
        );
        let world = listed.map(|bytes| self.hand_to_world(&bytes));
        match advertised {
            Ok(Advertised::Listed(receipt)) => match world {
                Some(Err(why)) => done(json!({ "listed": receipt, "platform_refused": why })),
                _ => done(json!({ "listed": receipt })),
            },
            Ok(Advertised::NotAccepted(receipt)) => not_done(&format!(
                "not accepted by the log's key register, stated at {receipt:?}"
            )),
            Err(e) => not_done(&format!("{e:?}")),
        }
    }
}
