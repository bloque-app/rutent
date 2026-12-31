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
//!   none may be loopback, link-local or a cloud metadata address ([`NEVER_OPENED`]), whatever the range covers. An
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
use std::net::IpAddr;
use std::num::NonZeroU16;
use std::sync::Arc;

use rutent_contracts::module_interface::{
    AddressBlock, Destination, Digest, Host, Identifier, Parts, SPECIAL_PURPOSE, Scheme,
};

use super::connector::Connector;
use super::layer::{Call, within};
use super::tls::{Dialer, InvalidRoots, TlsConnector};

/// Never reached through an operator-named private destination, whatever range the operator writes: loopback,
/// link-local, and the cloud metadata addresses: 169.254.169.254, and in IPv6 the whole `fd00:ec2::/32` block (more
/// than one address in it serves the instance, credentials included).
pub const NEVER_OPENED: &[(&str, u8)] = &[
    ("0.0.0.0", 8),
    ("127.0.0.0", 8),
    ("169.254.0.0", 16),
    ("169.254.169.254", 32),
    ("::", 128),
    ("::1", 128),
    ("fe80::", 10),
    ("fd00:ec2::", 32),
];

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

    /// Whether a connection to it may land on `address`: inside a range written for it, never in [`NEVER_OPENED`],
    /// and in no special-purpose range other than [`PRIVATE_USE`].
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
        written && !inside(NEVER_OPENED) && (!inside(SPECIAL_PURPOSE) || inside(PRIVATE_USE))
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
