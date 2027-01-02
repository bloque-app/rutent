//! The two lists of nodes, and the holding account behind each (`REQ-CAT-22`, `REQ-CAT-23`).

use std::collections::{BTreeMap, BTreeSet};

/// Why a node record is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeError {
    /// The node, or the reference, is blank.
    Blank,
    /// The node is declared private by a provider, so it can't also be on the operator's public list.
    DeclaredPrivate(String),
    /// The node isn't on the operator's public list.
    NotPublic(String),
    /// A public node's holding account is a module the operator publishes, and this one isn't (`T-016-04`): a
    /// provider's module, or one no one has published, is never a node's holding account (`REQ-CAT-23`).
    NotOperatorModule(String),
    /// No provider declares this private node.
    NotDeclaredPrivate(String),
    /// A public network is taken onto the public list only from a decided listing naming its reader service
    /// (`DEC-28`, `T-020-60`), and this names none.
    NoListing(String),
    /// A public node's holding account names its address on the node's network, so the network's reader can tell a
    /// transfer to it or from it (`T-031-09`), and this names none.
    NoAddress(String),
    /// Another public node's holding account already holds this address (`T-031-09`). The catalogue doesn't record a
    /// network's chain, so an address is held once across the public list: a reversible default, to loosen to
    /// (chain, address) once the catalogue records chain ids (the milestone reviewer, 2026-12-03).
    AddressTaken {
        /// The address.
        address: String,
        /// The node whose account holds it.
        node: String,
    },
    /// The reserve named as the owner of a public node's holding account is no provider of this catalogue
    /// (`REQ-CAT-23`, F-020 Shape A).
    NotAProvider(String),
    /// A private node's holding account comes from its publisher, and this isn't the one on record.
    NotItsPublisher {
        /// The node.
        node: String,
        /// The publisher on record.
        recorded: String,
    },
}

/// Who gave the operator its way to a holding account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldingSource {
    /// The operator registered it: a public node's, by default a plain wallet, as a module outside the core.
    Operator,
    /// A private node's publisher gave the operator its interface.
    Publisher(String),
    /// A public node's holding account that a reserve owns, which the operator registered as that reserve's: value
    /// leaves it only by the owner's own tuples, and no wallet module is ever lent for it (`REQ-CAT-23`).
    Reserve {
        /// The reserve provider that owns the account.
        owner: String,
        /// The owner's publisher.
        publisher: String,
        /// The asset the operator's register names for the account, which the owner's declaration must name too.
        asset: String,
    },
}

/// The way to a node's holding account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingAccount {
    /// What the operator interacts with: a registered module, or the publisher's interface to its record.
    pub reference: String,
    /// Who gave it.
    pub source: HoldingSource,
    /// The account's address on its node's network, for a public node's (`T-031-09`): what Core names to the network's
    /// reader as the address a segment's movement reaches or leaves. A private node's has none: its value is its
    /// publisher's word, read by no reader.
    pub address: Option<String>,
}

/// An address in the one spelling the catalogue holds it in (the row review of #379, L1): an EVM address, `0x` and 40
/// hexadecimal characters, in lower case, as a reader answers it, whatever casing (its checksum's) it was given in;
/// any other address as given, since a network that spells its addresses otherwise (Substrate's base58) is case
/// sensitive. So one address, in two casings, is held once, and Core's comparisons with a reader's answer hold.
pub fn canonical_address(address: &str) -> String {
    match address
        .strip_prefix("0x")
        .or_else(|| address.strip_prefix("0X"))
    {
        Some(hex) if hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            format!("0x{}", hex.to_ascii_lowercase())
        }
        _ => address.to_owned(),
    }
}

/// The operator's public nodes and the holding account of every node.
#[derive(Debug, Clone, Default)]
pub struct NodeBook {
    public: BTreeSet<String>,
    holdings: BTreeMap<String, HoldingAccount>,
    /// Each public network a decided listing names (`DEC-28`, `T-020-60`), and whether its reader passed Core's
    /// start-up check: one that didn't is held off every route.
    networks: BTreeMap<String, bool>,
}

impl NodeBook {
    pub(super) fn add_public(&mut self, node: &str, private: bool) -> Result<(), NodeError> {
        if node.trim().is_empty() {
            return Err(NodeError::Blank);
        }
        if private {
            return Err(NodeError::DeclaredPrivate(node.to_owned()));
        }
        self.public.insert(node.to_owned());
        Ok(())
    }

    pub(super) fn hold_public(
        &mut self,
        node: &str,
        reference: &str,
        address: &str,
        operators: bool,
    ) -> Result<(), NodeError> {
        if reference.trim().is_empty() {
            return Err(NodeError::Blank);
        }
        if address.trim().is_empty() {
            return Err(NodeError::NoAddress(node.to_owned()));
        }
        let address = canonical_address(address);
        let address = address.as_str();
        if let Some((holder, _)) = self
            .holdings
            .iter()
            .find(|(other, account)| *other != node && account.address.as_deref() == Some(address))
        {
            return Err(NodeError::AddressTaken {
                address: address.to_owned(),
                node: holder.clone(),
            });
        }
        if !self.public.contains(node) {
            return Err(NodeError::NotPublic(node.to_owned()));
        }
        if !operators {
            return Err(NodeError::NotOperatorModule(reference.to_owned()));
        }
        self.holdings.insert(
            node.to_owned(),
            HoldingAccount {
                reference: reference.to_owned(),
                source: HoldingSource::Operator,
                address: Some(address.to_owned()),
            },
        );
        Ok(())
    }

    /// Registers a public node's holding account as `owner`'s own, an account at `address` on the node's network
    /// (`REQ-CAT-23`). No module is published for it: its `reference` names the owner, and the account is read by
    /// the owner's own module. The address is held once across the list, in any casing (`T-031-09`).
    pub(super) fn hold_reserve(
        &mut self,
        node: &str,
        owner: &str,
        publisher: Option<&str>,
        address: &str,
        asset: &str,
    ) -> Result<(), NodeError> {
        if node.trim().is_empty() || owner.trim().is_empty() || asset.trim().is_empty() {
            return Err(NodeError::Blank);
        }
        if address.trim().is_empty() {
            return Err(NodeError::NoAddress(node.to_owned()));
        }
        let Some(publisher) = publisher else {
            return Err(NodeError::NotAProvider(owner.to_owned()));
        };
        let address = canonical_address(address);
        if let Some((holder, _)) = self.holdings.iter().find(|(other, account)| {
            *other != node && account.address.as_deref() == Some(address.as_str())
        }) {
            return Err(NodeError::AddressTaken {
                address,
                node: holder.clone(),
            });
        }
        if !self.public.contains(node) {
            return Err(NodeError::NotPublic(node.to_owned()));
        }
        self.holdings.insert(
            node.to_owned(),
            HoldingAccount {
                reference: owner.to_owned(),
                source: HoldingSource::Reserve {
                    owner: owner.to_owned(),
                    publisher: publisher.to_owned(),
                    asset: asset.to_owned(),
                },
                address: Some(address),
            },
        );
        Ok(())
    }

    pub(super) fn hold_private(
        &mut self,
        node: &str,
        recorded: Option<&str>,
        publisher: &str,
        reference: &str,
    ) -> Result<(), NodeError> {
        if reference.trim().is_empty() {
            return Err(NodeError::Blank);
        }
        let Some(recorded) = recorded else {
            return Err(NodeError::NotDeclaredPrivate(node.to_owned()));
        };
        if recorded != publisher {
            return Err(NodeError::NotItsPublisher {
                node: node.to_owned(),
                recorded: recorded.to_owned(),
            });
        }
        self.holdings.insert(
            node.to_owned(),
            HoldingAccount {
                reference: reference.to_owned(),
                source: HoldingSource::Publisher(publisher.to_owned()),
                address: None,
            },
        );
        Ok(())
    }

    /// Takes `node` off the operator's public list; whether it was on it. Its holding account stays on record, so value
    /// that rests there is still accounted for (`INV-5`); no account can be registered there again until it is listed.
    pub(super) fn remove_public(&mut self, node: &str) -> bool {
        self.public.remove(node)
    }

    /// Whether `network` is listed by a decision naming its reader service and its reader passed Core's start-up check:
    /// on the public list of networks (`REQ-CAT-22`, `T-020-60`).
    pub fn is_started_network(&self, network: &str) -> bool {
        self.networks.get(network) == Some(&true)
    }

    /// Whether `network` is listed but its reader didn't pass Core's start-up check, or wasn't checked: held off every
    /// route (`T-020-60`).
    pub fn is_withheld_network(&self, network: &str) -> bool {
        self.networks.get(network) == Some(&false)
    }

    /// The public networks whose reader passed Core's start-up check, in name order.
    pub fn public_networks(&self) -> Vec<&str> {
        self.networks
            .iter()
            .filter(|(_, started)| **started)
            .map(|(network, _)| network.as_str())
            .collect()
    }

    /// Whether `network` is on the public list of networks from a listing, started or held off (`T-020-60`).
    pub fn is_listed_network(&self, network: &str) -> bool {
        self.networks.contains_key(network)
    }

    pub(super) fn take_network(&mut self, network: &str, started: bool) {
        self.networks.insert(network.to_owned(), started);
    }

    pub(super) fn drop_network(&mut self, network: &str) -> bool {
        self.networks.remove(network).is_some()
    }

    /// Whether the operator lists the node as public.
    pub fn is_public(&self, node: &str) -> bool {
        self.public.contains(node)
    }

    /// The operator's public nodes, in name order.
    pub fn public(&self) -> Vec<&str> {
        self.public.iter().map(String::as_str).collect()
    }

    /// The way to a node's holding account, if there is one.
    pub fn holding(&self, node: &str) -> Option<&HoldingAccount> {
        self.holdings.get(node)
    }

    /// Every node that has a holding account, with the way to it, in node order: what Core's schedule holds the
    /// deployment's register of holding accounts to (`T-020-63`).
    pub fn holders(&self) -> impl Iterator<Item = (&str, &HoldingAccount)> {
        self.holdings
            .iter()
            .map(|(node, account)| (node.as_str(), account))
    }
}
