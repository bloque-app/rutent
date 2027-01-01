//! An operator-named private destination: the one way an outside part reaches an address in a private range.
//!
//! The egress layer refuses every special-purpose address, private ranges included, for every destination a
//! declaration lists, and `validate_declaration` refuses a declaration that pins a block over one. Neither changes
//! here. What this adds is the host operator's own exception, written in the host's settings and never in a
//! declaration, and narrow in every way it can be:
//!
//! - **One destination.** One exact host name and one port, over HTTPS, for one provider ([`PrivateDestination`]).
//!   An egress layer holds at most one.
//! - **Tied to the program, not only the name.** It opens for the provider's identifier together with the digests
//!   the platform computed of both parts of the running release ([`Call::program`]). Another provider admitted under
//!   the same name runs other binaries, so it doesn't inherit it, and neither does a later release of the same
//!   provider until the operator names its digests.
//! - **Its own ranges.** Every address the name resolves to must fall inside a range the operator wrote for it, and
//!   none may be loopback or link-local ([`NEVER_OPENED`]) or one of the listed metadata and platform addresses
//!   ([`CLOUD_METADATA`]), whatever the range covers; the host's settings refuse a range that covers a listed one. An
//!   address in any other special-purpose range stays refused too: only the private-use ranges ([`PRIVATE_USE`]) and
//!   globally routable addresses can be reached.
//! - **Its own roots.** The connection is verified only against the roots file the operator names for it
//!   ([`OpenedDestination::over_roots`]), for the configured name, never the name it resolves through. No other
//!   destination is verified against that file, and that destination is verified against no other: missing or empty
//!   roots leave it closed. No built-in root store enters the build, so there is nothing to fall back to.
//! - **No redirect.** A redirect from it is refused and not followed, and a redirect from another destination to
//!   it is refused: it is reached only as the first hop of a call.
//! - **Resolved once per connection,** as every destination is: the connector dials the address checked here.
//!
//! [`Call::program`]: super::Call::program

use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::num::NonZeroU16;
use std::sync::Arc;

use rutent_contracts::module_interface::{
    AddressBlock, Destination, Digest, Host, Identifier, Parts, SPECIAL_PURPOSE, Scheme,
};

use super::connector::Connector;
use super::layer::{Call, within};
use super::tls::{Dialer, InvalidRoots, TlsConnector};

/// Never reached through an operator-named private destination, whatever range the operator writes: loopback and
/// link-local, beside the listed metadata and platform addresses ([`CLOUD_METADATA`]).
pub const NEVER_OPENED: &[(&str, u8)] = &[
    ("0.0.0.0", 8),
    ("127.0.0.0", 8),
    ("169.254.0.0", 16),
    ("::", 128),
    ("::1", 128),
    ("fe80::", 10),
];

/// The listed cloud metadata and platform addresses, which serve an instance's metadata, credentials or platform
/// services: never reached through an operator-named private destination, and a range written for one that covers any
/// of them refuses the host's settings ([`metadata_address_covered_by`]). The list holds these addresses and no claim
/// about others. Each is from its provider's public documentation. Each IPv4 one is held in its IPv4-in-IPv6 forms
/// too (`metadata_ranges`).
pub const CLOUD_METADATA: &[(&str, u8)] = &[
    // Amazon EC2 (and Google, Azure and Oracle), IPv4:
    // https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/instancedata-data-retrieval.html
    ("169.254.169.254", 32),
    // Amazon ECS task credentials:
    // https://docs.aws.amazon.com/AmazonECS/latest/developerguide/task-iam-roles.html
    ("169.254.170.2", 32),
    // Amazon EKS Pod Identity: https://docs.aws.amazon.com/eks/latest/userguide/pod-id-agent-setup.html
    ("169.254.170.23", 32),
    // Amazon in IPv6, `fd00:ec2::254` (the EC2 page above) and `fd00:ec2::23` (the EKS page above) among them: the
    // whole block, since more than one address in it serves the instance.
    ("fd00:ec2::", 32),
    // Google Compute Engine, IPv6:
    // https://docs.cloud.google.com/compute/docs/metadata/querying-metadata
    ("fd20:ce::254", 128),
    // Oracle Cloud, IPv6: https://docs.oracle.com/en-us/iaas/Content/Compute/Tasks/gettingmetadata.htm
    ("fd00:c1::a9fe:a9fe", 128),
    // Alibaba Cloud: https://www.alibabacloud.com/help/en/ecs/user-guide/view-instance-metadata
    ("100.100.100.200", 32),
    // Akamai Cloud (Linode), IPv6: https://techdocs.akamai.com/cloud-computing/docs/metadata-service-api
    ("fd00:a9fe:a9fe::1", 128),
    // Scaleway, IPv6, as Scaleway's own SDK reaches it:
    // https://github.com/scaleway/scaleway-sdk-go/blob/master/api/instance/v1/instance_metadata_sdk.go
    ("fd00:42::42", 128),
    // Scaleway, IPv4, from the same file of Scaleway's SDK.
    ("169.254.42.42", 32),
    // Azure's platform address: https://learn.microsoft.com/en-us/azure/virtual-network/what-is-ip-address-168-63-129-16
    // It is a public address, in no special-purpose range, so this list is the only thing here that stops a written
    // range from reaching it.
    ("168.63.129.16", 32),
];

/// The NAT64 prefixes, the well-known one (RFC 6052) and the local-use one (RFC 8215). A connect to an address in
/// either is refused, so a written range that overlaps one could never work there: it refuses the host's settings
/// ([`overlaps_nat64_prefix`]), whatever layout the embedded address takes.
const NAT64_PREFIXES: &[(&str, u8)] = &[("64:ff9b::", 96), ("64:ff9b:1::", 48)];

/// Whether `block` and the range `address/len` share any address.
fn overlaps(block: &AddressBlock, address: IpAddr, len: u8) -> bool {
    let (start, block_len) = block.parts();
    within(start, address, len) || within(address, start, block_len)
}

/// Whether `block` overlaps a NAT64 prefix (`64:ff9b::/96` or `64:ff9b:1::/48`), in whole or in part.
pub fn overlaps_nat64_prefix(block: &AddressBlock) -> bool {
    NAT64_PREFIXES.iter().any(|(prefix, len)| {
        prefix
            .parse::<IpAddr>()
            .is_ok_and(|prefix| overlaps(block, prefix, *len))
    })
}

/// [`CLOUD_METADATA`] as ranges, each IPv4 address with the IPv6 addresses that embed it: IPv4-mapped,
/// IPv4-compatible, the well-known and local-use NAT64 prefixes, and 6to4.
fn metadata_ranges() -> impl Iterator<Item = (IpAddr, u8)> {
    CLOUD_METADATA
        .iter()
        .filter_map(|(address, len)| Some((address.parse::<IpAddr>().ok()?, *len)))
        .flat_map(|(address, len)| {
            let mut ranges = vec![(address, len)];
            if let IpAddr::V4(v4) = address {
                let v4 = u128::from(u32::from(v4));
                for (embedded, len) in [
                    ((0xffff_u128 << 32) | v4, 128),
                    (v4, 128),
                    ((0x0064_ff9b_u128 << 96) | v4, 128),
                    ((0x0064_ff9b_0001_u128 << 80) | v4, 128),
                    ((0x2002_u128 << 112) | (v4 << 80), 48),
                ] {
                    ranges.push((IpAddr::V6(Ipv6Addr::from(embedded)), len));
                }
            }
            ranges
        })
}

/// A listed address `block` covers, in whole or in part, if it covers any ([`CLOUD_METADATA`]).
pub fn metadata_address_covered_by(block: &AddressBlock) -> Option<IpAddr> {
    metadata_ranges()
        .find(|(metadata, metadata_len)| overlaps(block, *metadata, *metadata_len))
        .map(|(metadata, _)| metadata)
}

/// The special-purpose ranges an operator-named private destination may reach, inside the ranges the operator
/// writes: the private-use ranges (RFC 1918 and the IPv6 unique local range, RFC 4193). Every other special-purpose
/// range stays refused.
pub const PRIVATE_USE: &[(&str, u8)] = &[
    ("10.0.0.0", 8),
    ("172.16.0.0", 12),
    ("192.168.0.0", 16),
    ("fc00::", 7),
];

/// Why a [`PrivateDestination`] wasn't made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidPrivateDestination {
    /// The host isn't one exact DNS name: lower-case letters, digits, `-` and `.`, two labels at least, no
    /// wildcard, no IP literal, no trailing dot.
    NotAnExactName,
    /// No range was written: a destination with none would reach no address, and is refused rather than kept.
    NoRange,
}

impl fmt::Display for InvalidPrivateDestination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InvalidPrivateDestination::NotAnExactName => {
                "a private destination's host is one exact DNS name, with no wildcard and no IP literal"
            }
            InvalidPrivateDestination::NoRange => {
                "a private destination names at least one address range"
            }
        })
    }
}

impl core::error::Error for InvalidPrivateDestination {}

/// One operator-named private destination: one exact host and port over HTTPS, for one provider's release, by
/// its identifier and the digests of both its parts, reaching only addresses inside the ranges written here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateDestination {
    provider: Identifier,
    program: Parts<Digest>,
    host: Host,
    port: NonZeroU16,
    ranges: Vec<AddressBlock>,
}

impl PrivateDestination {
    /// The destination `host`:`port` for `provider`'s release whose parts' digests are `program`, reaching addresses
    /// inside `ranges` only.
    ///
    /// # Errors
    ///
    /// Where `host` isn't one exact DNS name, or `ranges` is empty.
    pub fn new(
        provider: Identifier,
        program: Parts<Digest>,
        host: Host,
        port: NonZeroU16,
        ranges: Vec<AddressBlock>,
    ) -> Result<Self, InvalidPrivateDestination> {
        if !exact_name(host.as_str()) {
            return Err(InvalidPrivateDestination::NotAnExactName);
        }
        if ranges.is_empty() {
            return Err(InvalidPrivateDestination::NoRange);
        }
        Ok(PrivateDestination {
            provider,
            program,
            host,
            port,
            ranges,
        })
    }

    /// The provider it opens for.
    pub fn provider(&self) -> &Identifier {
        &self.provider
    }

    /// The host name.
    pub fn host(&self) -> &Host {
        &self.host
    }

    /// The port.
    pub fn port(&self) -> NonZeroU16 {
        self.port
    }

    /// Whether it is `destination` for `call`: the provider's identifier and both parts' digests of the running
    /// release, and the declared destination's scheme, exact host and port. A call that names no program never is.
    pub(super) fn serves(&self, call: &Call<'_>, destination: &Destination) -> bool {
        call.program == Some(&self.program)
            && call.declaration.provider == self.provider
            && destination.scheme == Scheme::Https
            && destination.host == self.host
            && destination.port == self.port
    }

    /// Whether a connection to it may land on `address`: inside a range written for it, never in [`NEVER_OPENED`] nor
    /// a listed address ([`CLOUD_METADATA`]), and in no special-purpose range other than [`PRIVATE_USE`].
    pub fn allows(&self, address: IpAddr) -> bool {
        let inside = |set: &[(&str, u8)]| {
            set.iter().any(|(range, len)| {
                range
                    .parse::<IpAddr>()
                    .is_ok_and(|range| within(address, range, *len))
            })
        };
        let written = self.ranges.iter().any(|block| {
            let (ip, len) = block.parts();
            within(address, ip, len)
        });
        let metadata = metadata_ranges().any(|(range, len)| within(address, range, len));
        written
            && !inside(NEVER_OPENED)
            && !metadata
            && (!inside(SPECIAL_PURPOSE) || inside(PRIVATE_USE))
    }
}

/// Whether `host` is one exact DNS name: lower-case labels of letters, digits and `-`, none empty, none starting
/// or ending with `-`, at least two, and not all digits at the end (so never an IPv4 literal).
fn exact_name(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let label = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(label)
        && labels
            .last()
            .is_some_and(|tld| !tld.bytes().all(|b| b.is_ascii_digit()))
}

/// An operator-named private destination and the connector that alone reaches it: one verifying only against the
/// destination's own roots.
#[derive(Clone)]
pub struct OpenedDestination {
    pub(super) destination: PrivateDestination,
    pub(super) connector: Arc<dyn Connector + Send + Sync>,
}

impl fmt::Debug for OpenedDestination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenedDestination")
            .field("destination", &self.destination)
            .finish_non_exhaustive()
    }
}

impl OpenedDestination {
    /// `destination`, reached over TLS verified only against the certificate authorities in `roots_pem`, the roots
    /// file the operator names for it and for nothing else, with its connections opened through `dialer`.
    ///
    /// # Errors
    ///
    /// Where `roots_pem` holds no usable certificate, an empty file among them: the destination doesn't open, and
    /// nothing falls back to another store.
    pub fn over_roots<D: Dialer + Send + Sync + 'static>(
        destination: PrivateDestination,
        roots_pem: &[u8],
        dialer: D,
    ) -> Result<Self, InvalidRoots> {
        let connector = TlsConnector::with_dialer(roots_pem, dialer)?;
        Ok(OpenedDestination::with_connector(destination, connector))
    }

    /// `destination`, reached through `connector` alone. Production opens one with [`OpenedDestination::over_roots`].
    pub fn with_connector(
        destination: PrivateDestination,
        connector: impl Connector + Send + Sync + 'static,
    ) -> Self {
        OpenedDestination {
            destination,
            connector: Arc::new(connector),
        }
    }

    /// The destination.
    pub fn destination(&self) -> &PrivateDestination {
        &self.destination
    }
}

#[cfg(test)]
mod tests {
    use super::exact_name;

    // verifies: REQ-MDL-7, THR-79
    #[test]
    fn an_exact_name_has_no_wildcard_no_literal_and_no_trailing_dot() {
        for good in ["ledger.example", "a-b.c1.example", "x.y.z.example"] {
            assert!(exact_name(good), "{good}");
        }
        for bad in [
            "",
            "example",
            "*.example",
            "ledger.example.",
            "Ledger.example",
            "10.0.0.1",
            "-a.example",
            "a..example",
            "a_b.example",
            "[fd00::1]",
        ] {
            assert!(!exact_name(bad), "{bad}");
        }
    }
}
