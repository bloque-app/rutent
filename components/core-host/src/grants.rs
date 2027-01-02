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
//!   reversal capacity, which `core-internal`'s `change_catalogue` doesn't carry) are kept as the operator's statement
//!   of shape `grant-terms`, appended as a stated entry about nothing, once policy permitted the grant and its effects
//!   are in the log: a caller policy refuses signs and keeps nothing (the row review of #395, H1).
//! - **On reopen** the catalogue's rebuild is handed back each grant's terms: the operator's verified `grant-terms`
//!   statement that follows its effects, held to the log's commitment, by provider and effect time
//!   (`CoreHost::reopen_core`), so each grant reopens on its own terms (M1). Terms that are altered or missing don't let
//!   the host start: the evidence store refuses altered bytes as it opens, and the log refuses itself where a verified
//!   statement isn't kept. Were either to pass, the rebuild, handed no terms, would skip the grant, and the provider
//!   would come back ungranted, failing closed.

use base64::Engine as _;
use rutent_contracts::core_internal::{
    Actor, GRANT_TERMS_SHAPE, GrantTerms, Receipt, ReversalCapacityTerms,
};
use rutent_contracts::provider_role::{
    Advertisement, Category, Signature, SignatureScheme, Statement, signing_input,
};
use rutent_contracts::router_api::{Id, Timestamp};
use rutent_core_orch::rounds::OperatorKey as _;
use rutent_core_orch::settings::grant::{GrantAsked, Granted, grant};
use rutent_core_orch::settings::listing::{Advertised, Advertising, advertise};
use rutent_core_orch::snapshot::Clock as _;
use rutent_prov::catalogue::{Bond, Instant, ReversalCapacity};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::CoreHost;
use crate::calls::Answered;

/// The most `advertise` calls one login may make in [`ADVERTISE_WINDOW`] (`C-M2`): each keeps up to a mebibyte in the
/// evidence store and costs an fsync on Core's one thread.
pub const ADVERTISE_PER_WINDOW: usize = 10;

/// The window [`ADVERTISE_PER_WINDOW`] is counted in.
pub const ADVERTISE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
use crate::transport::refusal;

/// The body of `grant`, beside its `role`: the provider's signed advertisement, in standard base64 of the bytes it was
/// made in, and the grant's terms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantCall {
    advertisement: String,
    terms: AskedTerms,
}

/// A grant's terms as the operator asks for them: `core-internal`'s `grant-terms` but the grant's effects, which are
/// Core's, named once the grant is made.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskedTerms {
    provider: Id,
    party: Id,
    expires_at: Timestamp,
    categories: Vec<Category>,
    reversal_capacity: ReversalCapacityTerms,
}

impl AskedTerms {
    /// The terms, for `effects`, held to what the operator states of a grant before it is made (`check_terms`).
    fn for_effects(self, effects: Vec<Receipt>) -> Option<GrantTerms> {
        let terms = GrantTerms {
            provider: self.provider,
            party: self.party,
            expires_at: self.expires_at,
            categories: self.categories,
            reversal_capacity: self.reversal_capacity,
            effects,
        };
        terms.check_terms().ok().map(|()| terms)
    }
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
pub(crate) fn instant(at: &rutent_contracts::router_api::Timestamp) -> Instant {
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

/// Registers, in `catalogue`, the account the register names at each private node the advertisement `bytes` declares
/// (`T-030-16`, part 4a): the way its publisher gave the operator to the node's holding account (`REQ-CAT-23`). The
/// catalogue takes a private node's account only once an advertisement of its publisher declares the node, so the
/// register's accounts are set as each advertisement is listed, live or reopened, never at start alone: before this, no
/// tuple on a private node entered a snapshot on the core host (it was left out for want of a holding account). An
/// account the catalogue refuses, another publisher's node among them, is left unregistered: its tuples stay out.
///
/// A reserve-owned entry the catalogue refuses (its address held already, its node not public, its owner not a provider)
/// is left out, which fails closed, and is returned with the reason for the operator to read
/// ([`CoreHost::reserve_registrations_refused`]).
pub(crate) fn hold_private_nodes(
    catalogue: &mut rutent_prov::catalogue::Catalogue,
    registers: &crate::policy::Registers,
    bytes: &[u8],
) -> Vec<(String, String)> {
    let mut refused = Vec::new();
    let Ok(ad) = serde_json::from_slice::<Statement<Advertisement>>(bytes) else {
        return refused;
    };
    for node in &ad.statement.private_nodes {
        if let Some(account) = registers.publisher_accounts.get(node) {
            let _ = catalogue.register_private_holding(
                &account.node,
                &account.publisher,
                &account.module,
            );
        }
    }
    // The reserve-owned entries the register names for this provider, once it has joined (the catalogue refuses an
    // owner that isn't a provider). Each is the operator's alone; the advertisement only has to declare it, and the
    // snapshot leaves the entry out where it doesn't (`REQ-CAT-6`, `REQ-CAT-23`).
    for account in registers.reserve_holding_accounts.values() {
        if account.reserve == ad.statement.provider
            && let Err(why) = catalogue.register_reserve_holding(
                &account.node,
                &account.reserve,
                &account.address,
                &account.asset,
            )
        {
            refused.push((account.node.clone(), format!("{why:?}")));
        }
    }
    refused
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

    /// Each reserve-owned register entry the catalogue refused as its owner's advertisement was listed, by its node, with
    /// why. The node isn't routable for want of the entry, so this is how the operator learns it (L1).
    #[must_use]
    pub fn reserve_registrations_refused(&self) -> Vec<(String, String)> {
        self.reserve_refused.borrow().clone()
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
        // Held to the rules on what the operator states before anything is granted; the effects are named after.
        let Some(mut terms) = terms.for_effects(Vec::new()) else {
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
        let effects = match granted {
            Ok(effects) if !effects.is_empty() => effects,
            Ok(_) => return not_done("nothing was granted"),
            Err(e) => return not_done(&format!("{e:?}")),
        };
        // The terms name the grant they are for, its effects, so a Core that reopens hands them to this grant alone
        // (the review of part 2, M1).
        terms.effects = effects.clone();
        // The terms, kept as the operator's statement only once policy permitted the grant and its effects are in the
        // log (the row review of #395, H1): a caller policy refused signs and keeps nothing, and a Core that reopens
        // hands these terms to the grant whose effects they name, and to no other (`CoreHost::reopen_core`).
        let Some(statement) = self.operator_statement(GRANT_TERMS_SHAPE, &terms) else {
            return not_done(
                "granted, but the terms can't be signed: after a restart the grant reopens ungranted, until the operator grants it again",
            );
        };
        let operator = self.operator.clone();
        match self
            .keep_statement(&statement)
            .and_then(|commitment| self.state_kept(&statement, &commitment, &operator))
        {
            Ok(stated) => done(json!({ "terms": stated, "effects": effects })),
            Err(e) => not_done(&format!(
                "granted, but the terms can't be kept ({e:?}): after a restart the grant reopens ungranted, until the operator grants it again"
            )),
        }
    }

    /// Receives the advertisement `body` carries, as the module's documentation gives.
    ///
    /// Held, before a byte of the body is read or anything kept (`C-M2`, the security review's pass 1): to the operator's
    /// role, to the permission to grant (`Change(Grant)`), which the register must list for the caller's login, and to
    /// [`ADVERTISE_PER_WINDOW`] calls in [`ADVERTISE_WINDOW`] for each login. Each call keeps up to a mebibyte in the
    /// evidence store and appends a permanent entry before the advertisement is checked, so no registered login, a
    /// customer's included, may drive it, and none without bound.
    pub(crate) fn advertise_provider(&mut self, caller: &Actor, body: Value) -> Answered {
        if caller.role != rutent_contracts::core_internal::Role::Operator {
            return (403, refusal("advertising is the operator's"));
        }
        let holds_it =
            self.deployed
                .registers
                .borrow()
                .permissions
                .iter()
                .any(|(acts, permission)| {
                    acts == caller.acts.as_str()
                        && *permission
                            == rutent_core_authz::roles::Permission::Change(
                                rutent_contracts::core_internal::CatalogueChange::Grant,
                            )
                });
        if !holds_it {
            return (
                403,
                refusal("the login holds no permission to advertise (change:grant)"),
            );
        }
        let now = std::time::Instant::now();
        let recent = self
            .advertised
            .entry(caller.acts.as_str().to_owned())
            .or_default();
        while recent
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= ADVERTISE_WINDOW)
        {
            recent.pop_front();
        }
        if recent.len() >= ADVERTISE_PER_WINDOW {
            return (
                429,
                refusal("too many advertisements: wait and send it again"),
            );
        }
        recent.push_back(now);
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
        let history = move || log.borrow().view();
        let register = std::rc::Rc::clone(&self.log);
        let accepted = move |maker: &str| {
            register
                .borrow()
                .accepted_advertisement(maker)
                .map(|a| a.commitment)
        };
        // The advertisement listed: the register's accounts at its private nodes set, and the advertisement handed to
        // the platform's world once Core is done with it (gap B).
        let registers = std::rc::Rc::clone(&self.deployed.registers);
        let reserve_refused = std::rc::Rc::clone(&self.reserve_refused);
        let mut listed: Option<Vec<u8>> = None;
        let mut joined = |catalogue: &mut rutent_prov::catalogue::Catalogue, bytes: &[u8]| {
            let refused = hold_private_nodes(catalogue, &registers.borrow(), bytes);
            reserve_refused.borrow_mut().extend(refused);
            listed = Some(bytes.to_vec());
        };
        let segments = &mut self.segments;
        let reversals = &mut self.reversals;
        let mover = &mut self.mover;
        let arrivals = &mut self.arrivals;
        let mut pending =
            |maker: &str, log: &mut dyn rutent_contracts::core_internal::calls::Log| {
                let refused = rutent_core_orch::pending::write(
                    Some(maker),
                    segments,
                    reversals,
                    mover,
                    arrivals,
                    log,
                )?;
                for why in refused {
                    eprintln!(
                        "rutent: a statement of {maker} waiting for the log is refused for good: {why:?}"
                    );
                }
                Ok(())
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
                pending: &mut pending,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ReserveHoldingAccount;

    fn listed_advertisement() -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../contracts/provider-role/fixtures/valid/advertisement-ramp-between-a-public-and-a-private-node.json",
        ))
        .expect("the contract's fixture")
    }

    fn entry(node: &str, reserve: &str) -> ReserveHoldingAccount {
        ReserveHoldingAccount {
            node: node.to_owned(),
            reserve: reserve.to_owned(),
            address: "0x00000000000000000000000000000000000a11ce".to_owned(),
            asset: "USDC".to_owned(),
            decimals: 6,
        }
    }

    /// L1, the refusal path (owed to A4): a reserve-owned register entry the catalogue refuses is left out and returned
    /// with its node and the reason, for the advertisement of the provider it names only. Here the owner has not joined
    /// the catalogue, so it is not a provider there; an entry naming another provider is not this listing's to register,
    /// refuse or return.
    // verifies: REQ-CAT-23
    #[test]
    fn a_reserve_entry_the_catalogue_refuses_is_returned_with_its_node_and_reason_and_registers_nothing()
     {
        let mut registers = crate::policy::Registers::default();
        registers
            .reserve_holding_accounts
            .insert("polygon".to_owned(), entry("polygon", "bridge-pay"));
        registers
            .reserve_holding_accounts
            .insert("base".to_owned(), entry("base", "someone-else"));
        let mut catalogue = rutent_prov::catalogue::Catalogue::new();
        let refused = hold_private_nodes(&mut catalogue, &registers, &listed_advertisement());
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].0, "polygon");
        assert!(
            refused[0].1.contains("NotAProvider"),
            "the reason is the catalogue's: {}",
            refused[0].1
        );
        assert!(catalogue.nodes().holding("polygon").is_none());
        assert!(catalogue.nodes().holding("base").is_none());
    }
}
