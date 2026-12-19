//! The snapshot the router reads (`T-012-03`): every tuple the catalogue may route through, each with its age and
//! origin, and a list of what was left out and why.

use rutent_contracts::provider_role::{Advertisement, EvidenceGrade};
use rutent_contracts::router_api::{
    CatalogueSnapshot, Figure, FigureValue, Id, Origin, Timestamp, Version, Violation,
};

use super::grant::{Endpoint, Instant, TupleKey, tuples_of};
use super::tuples::{TupleRefusal, check_tuple};
use super::{Catalogue, Unusable};

/// Why a tuple isn't in the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeftOutReason {
    /// Its shape breaks its role's contract (`REQ-CAT-21`).
    Malformed(TupleRefusal),
    /// The grant or the operator's bound keeps it off routes (`REQ-CAT-1`, `REQ-CAT-2`).
    Unusable(Unusable),
    /// No admitted module version is recorded for its provider.
    NoAdmittedModule,
    /// An inner node on it is neither on the operator's public list nor declared private (`REQ-CAT-22`).
    NodeNotListed(String),
    /// An inner node on it has no holding account (`REQ-CAT-23`).
    NoHoldingAccount(String),
    /// An inner node on it starts the tuple, and that node's holding account is a reserve's own: only the owner's
    /// tuples take value out of it (`REQ-CAT-23`, F-020 Shape A).
    NotTheHoldersTuple {
        /// The node.
        node: String,
        /// The reserve provider that owns its holding account.
        owner: String,
    },
    /// An inner node on it is held by a reserve's own account, and the owner's accepted advertisement doesn't declare
    /// that exact `(node, address, asset)` now: the register alone never makes the entry (`REQ-CAT-6`, `REQ-CAT-23`).
    ReserveHoldingNotDeclared {
        /// The node.
        node: String,
        /// The reserve provider the register names.
        owner: String,
    },
    /// An inner node on it is held by a reserve's own account, and another provider's accepted advertisement declares
    /// the same address: the address is the owner's alone (`REQ-CAT-23`, F7).
    ReserveAddressDeclaredByAnother {
        /// The node.
        node: String,
        /// The reserve provider the register names.
        owner: String,
        /// The other provider that declares the address.
        other: String,
    },
    /// The operator has set no evidence floor for the tuple (`REQ-ORD-39`).
    NoEvidenceFloor,
    /// The provider's declared evidence grade is below the tuple's floor, or it declares none (`REQ-ORD-39`).
    BelowEvidenceFloor {
        /// The floor: the weakest grade allowed.
        floor: EvidenceGrade,
        /// What the provider declares.
        declared: Option<EvidenceGrade>,
    },
    /// Its advertisement was made under an older protocol version whose cutover has passed: no tuple of it is routed from
    /// the date (`REQ-PRT-4`, `T-020-67`).
    PastCutover(String),
    /// A network on it is listed, but its reader didn't pass Core's start-up check: it doesn't start, and nothing is
    /// routed to it (`DEC-28`, `REQ-CAT-22`, `T-020-60`).
    NetworkNotStarted(String),
    /// A network on it is on no list: no decided listing names its reader service, or a decided delisting took it off.
    /// Nothing is routed over a network Core reads no record of (`REQ-CAT-22`, `DEC-28`, `T-020-60`'s round 1, M2).
    NetworkNotListed(String),
    /// It is a deposit into a private rail from a node that is no public node: no public movement into the rail could be
    /// tied to it, so a part ending in it could never close, and the route guard would refuse it tick after tick
    /// (`REQ-ORD-33`, [`Catalogue::deposit_could_close`]).
    NotClosable {
        /// Where the deposit leaves from.
        from: String,
        /// The private rail it goes into.
        into: String,
    },
    /// A name in it can't be written into the router's snapshot.
    NotRepresentable(&'static str),
}

/// A tuple kept out of the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// Its provider.
    pub provider: String,
    /// The tuple.
    pub tuple: TupleKey,
    /// Why.
    pub reason: LeftOutReason,
}

/// A snapshot and what stayed out of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotBuild {
    /// What the router reads.
    pub snapshot: CatalogueSnapshot,
    /// Every advertised tuple that didn't make it, in provider and advertisement order.
    pub left_out: Vec<LeftOut>,
}

/// Why no snapshot could be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotError {
    /// The snapshot's identifier isn't an identifier.
    BadId,
    /// The time can't be written as a timestamp.
    TimeOutOfRange,
    /// The result breaks a rule of the router-api contract: a bug in the catalogue, never silent.
    Contract(Violation),
}

impl Catalogue {
    /// The snapshot the router reads, at `at` (whole seconds since the epoch; the caller's own clock).
    ///
    /// A tuple is in it when its provider has a grant in force covering it and the operator hasn't restricted it,
    /// a module version is recorded, every inner node on it is on the public list or declared private and has a
    /// holding account, and its provider's declared evidence grade meets the operator's floor for the tuple.
    /// Everything else is in [`SnapshotBuild::left_out`] with its reason. Each figure's age counts from its
    /// advertisement's `made_at`, and it states no validity: an advertisement holds until replaced.
    pub fn snapshot(&self, id: &str, at: Instant) -> Result<SnapshotBuild, SnapshotError> {
        let snapshot_id = Id::new(id).ok_or(SnapshotError::BadId)?;
        let taken_at = timestamp_of(at).ok_or(SnapshotError::TimeOutOfRange)?;
        let mut figures = Vec::new();
        let mut left_out = Vec::new();
        for (provider, joined) in &self.joined {
            let ad = &joined.advertisement;
            let age = at.0.saturating_sub(joined.made_at.0);
            for (tuple, value) in values_of(ad) {
                let verdict = self.admit(provider, &tuple, at).and_then(|()| {
                    origin_of(
                        provider,
                        &ad.publisher,
                        &ad.version,
                        self.modules.get(provider),
                    )
                });
                match verdict {
                    Ok(origin) => figures.push(Figure {
                        figure_id: Id::new(format!("fig-{:04}", figures.len() + 1))
                            .expect("an identifier"),
                        origin,
                        age_seconds: age.try_into().map_err(|_| SnapshotError::TimeOutOfRange)?,
                        valid_for_seconds: None,
                        value,
                    }),
                    Err(reason) => left_out.push(LeftOut {
                        provider: provider.clone(),
                        tuple,
                        reason,
                    }),
                }
            }
        }
        let snapshot = CatalogueSnapshot {
            snapshot_id,
            taken_at,
            figures,
        };
        snapshot.check().map_err(SnapshotError::Contract)?;
        Ok(SnapshotBuild { snapshot, left_out })
    }

    /// The register's reserve-owned entry holds only while the owner's accepted advertisement declares exactly its
    /// `(node, address, asset)`, and no other provider's declares its address (`REQ-CAT-6`, F7). Addresses are compared
    /// in canonical form.
    pub(super) fn check_reserve_entry(
        &self,
        node: &str,
        owner: &str,
        asset: &str,
        address: Option<&str>,
    ) -> Result<(), LeftOutReason> {
        let address = address.map(super::canonical_address).unwrap_or_default();
        let declared_by =
            |provider: &str| -> Vec<&rutent_contracts::provider_role::DeclaredHoldingAccount> {
                self.joined
                    .get(provider)
                    .and_then(|j| j.advertisement.offers.reserve.as_ref())
                    .and_then(|r| r.declaration.holding_accounts.as_ref())
                    .map(|list| list.iter().collect())
                    .unwrap_or_default()
            };
        let matches = declared_by(owner).into_iter().any(|d| {
            d.node == node && d.asset == asset && super::canonical_address(&d.address) == address
        });
        if !matches {
            return Err(LeftOutReason::ReserveHoldingNotDeclared {
                node: node.to_owned(),
                owner: owner.to_owned(),
            });
        }
        if let Some(other) = self.joined.keys().find(|p| {
            p.as_str() != owner
                && declared_by(p)
                    .into_iter()
                    .any(|d| super::canonical_address(&d.address) == address)
        }) {
            return Err(LeftOutReason::ReserveAddressDeclaredByAnother {
                node: node.to_owned(),
                owner: owner.to_owned(),
                other: other.clone(),
            });
        }
        Ok(())
    }

    fn admit(&self, provider: &str, tuple: &TupleKey, at: Instant) -> Result<(), LeftOutReason> {
        check_tuple(tuple).map_err(LeftOutReason::Malformed)?;
        if let (Some(joined), Some(versions), Some(now)) = (
            self.joined.get(provider),
            self.protocol_versions(),
            at.rfc3339(),
        ) && versions.in_force(&joined.protocol_version, &now).is_err()
        {
            return Err(LeftOutReason::PastCutover(joined.protocol_version.clone()));
        }
        self.usable(provider, tuple, at)
            .map_err(LeftOutReason::Unusable)?;
        if !self.modules.contains_key(provider) {
            return Err(LeftOutReason::NoAdmittedModule);
        }
        let publisher = self
            .publishers
            .publisher_of_provider(provider)
            .unwrap_or_default();
        for end in [&tuple.origin, &tuple.destination] {
            // Every outer end is on one list or the other (`REQ-CAT-22`): a public network whose reader passed Core's
            // start-up check, or a rail a publisher declares private, read from its publisher's record and never from a
            // reader. A public network listed that didn't start, and one no listing names (never listed, or delisted),
            // is routed over by no tuple.
            if let Endpoint::Outer(network) = end {
                let network = network.as_str();
                if self.nodes.is_withheld_network(network) {
                    return Err(LeftOutReason::NetworkNotStarted(network.to_owned()));
                }
                if !self.nodes.is_started_network(network)
                    && self.publishers.publisher_of_node(network).is_none()
                {
                    return Err(LeftOutReason::NetworkNotListed(network.to_owned()));
                }
            }
            if let Endpoint::Inner(node) = end {
                // A public inner node is read at the network of its own name (the evidence of a segment at it is its
                // public record), so it is held to the reader lists the way an outer end is (`REQ-CAT-22`, one rule):
                // a route over a public node no started reader serves would only wait on a reader that isn't there.
                if self.nodes.is_public(node) {
                    if self.nodes.is_withheld_network(node) {
                        return Err(LeftOutReason::NetworkNotStarted(node.clone()));
                    }
                    if !self.nodes.is_started_network(node) {
                        return Err(LeftOutReason::NetworkNotListed(node.clone()));
                    }
                }
                // A private node is its declaring publisher's: another publisher's provider can't use it.
                let listed = self.nodes.is_public(node)
                    || self.publishers.publisher_of_node(node) == Some(publisher);
                if !listed {
                    return Err(LeftOutReason::NodeNotListed(node.clone()));
                }
                let Some(account) = self.nodes.holding(node) else {
                    return Err(LeftOutReason::NoHoldingAccount(node.clone()));
                };
                if let super::HoldingSource::Reserve { owner, asset, .. } = &account.source {
                    self.check_reserve_entry(node, owner, asset, account.address.as_deref())?;
                }
                // Tuples into a reserve-owned node stay, of any provider; only the owner's take value out of it.
                if let super::HoldingSource::Reserve { owner, .. } = &account.source
                    && owner != provider
                    && matches!(&tuple.origin, Endpoint::Inner(from) if from == node)
                {
                    return Err(LeftOutReason::NotTheHoldersTuple {
                        node: node.clone(),
                        owner: owner.clone(),
                    });
                }
            }
        }
        // A deposit that nothing could close is no route (`REQ-ORD-33`): it never reaches the router, so no ranking can pick it.
        // Only an inner origin to an outer destination is a deposit. An outer origin to an outer destination isn't a route
        // at all (`REQ-ORD-16`): no tuple admits it, so nothing of that shape reaches here to be judged.
        if matches!(
            (&tuple.origin, &tuple.destination),
            (Endpoint::Inner(_), Endpoint::Outer(_))
        ) && !self.deposit_could_close(&tuple.origin, &tuple.destination)
        {
            let name = |end: &Endpoint| match end {
                Endpoint::Inner(node) | Endpoint::Outer(node) => node.clone(),
            };
            return Err(LeftOutReason::NotClosable {
                from: name(&tuple.origin),
                into: name(&tuple.destination),
            });
        }
        let floor = *self
            .floors
            .get(tuple)
            .ok_or(LeftOutReason::NoEvidenceFloor)?;
        let declared = self
            .joined
            .get(provider)
            .and_then(|j| j.advertisement.declarations.evidence.as_ref())
            .map(|e| e.grade);
        if declared.is_none_or(|grade| grade > floor) {
            return Err(LeftOutReason::BelowEvidenceFloor { floor, declared });
        }
        Ok(())
    }
}

fn origin_of(
    provider: &str,
    publisher: &str,
    provider_version: &str,
    module_version: Option<&Version>,
) -> Result<Origin, LeftOutReason> {
    let bad = LeftOutReason::NotRepresentable;
    Ok(Origin::Provider {
        provider: Id::new(provider).ok_or(bad("a provider is an identifier"))?,
        publisher: Id::new(publisher).ok_or(bad("a publisher is an identifier"))?,
        provider_version: Version::new(provider_version)
            .ok_or(bad("a provider version is a version"))?,
        module_version: module_version
            .cloned()
            .ok_or(LeftOutReason::NoAdmittedModule)?,
    })
}

/// Every tuple of an advertisement with the figure value that carries it, in the order reserve, exchange, ramp.
fn values_of(ad: &Advertisement) -> Vec<(TupleKey, FigureValue)> {
    let mut values = Vec::new();
    if let Some(reserve) = &ad.offers.reserve {
        values.extend(
            reserve
                .tuples
                .iter()
                .map(|t| FigureValue::ReserveTuple { tuple: t.clone() }),
        );
    }
    if let Some(exchange) = &ad.offers.exchange {
        values.extend(
            exchange
                .tuples
                .iter()
                .map(|t| FigureValue::ExchangeTuple { tuple: t.clone() }),
        );
    }
    if let Some(ramp) = &ad.offers.ramp {
        values.extend(
            ramp.tuples
                .iter()
                .map(|t| FigureValue::RampTuple { tuple: t.clone() }),
        );
    }
    let keys = tuples_of(ad);
    assert_eq!(keys.len(), values.len(), "one figure value per tuple");
    keys.into_iter().zip(values).collect()
}

/// An instant as an RFC 3339 UTC timestamp.
fn timestamp_of(at: Instant) -> Option<Timestamp> {
    Timestamp::new(at.rfc3339()?)
}
