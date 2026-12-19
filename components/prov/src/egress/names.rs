//! A test profile's name override for the egress layer (`T-030-02`, the engineer's ruling of 2026-12-07): a declared
//! name that resolves to a stand-in address the egress layer's checks pass as public, which the dialer connects to the
//! address it stands for. The stand-in is never dialled itself, since the dialer is built from the same map.
//!
//! This is a power only a test profile is given ([`crate::profile`]): a host reads it from its configuration, hands the
//! profile its [`Power`](crate::profile::Power) before anything opens, and a production host refuses it at start. The
//! egress layer's own checks still run on the stand-in as on any address: the declared addresses, the TLS check for
//! the declared host against the roots (the run's own CA among them where the configuration adds it: that CA is then
//! trusted for every destination of the host, not only a mapped one). Names are exact:
//! no wildcard, no suffix, no empty name.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::num::NonZeroU16;
use std::time::Duration;

use rutent_contracts::module_interface::Host;

use super::resolve::NameResolver;
use super::tls::{Dialer, DirectDialer};

/// The names a test profile maps, each to the address its connection goes to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameMap {
    /// Each exact name, the stand-in address it resolves to, and where that address is dialled.
    entries: Vec<(String, IpAddr, SocketAddr)>,
}

/// Why a name map was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameMapRefused(pub String);

impl core::fmt::Display for NameMapRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for NameMapRefused {}

/// The first three octets of the stand-in addresses a mapped name resolves to, one address of this /24 for each name.
///
/// A public range is used because the egress layer refuses every documentation range (`203.0.113.0/24` among them) as
/// special-purpose, even for a destination declared `public`, so a stand-in in one would never be connected. It is a
/// test profile's alone: a host without a mapped name has an empty map, and its resolver and dialer pass every name
/// and address through. A stand-in is never dialled itself, since the resolver and the dialer come from one map: the
/// dialer takes it to the address it stands for, and refuses an address of this range that no name maps.
const STANDIN: [u8; 3] = [93, 184, 230];

/// The most names one map holds: each takes one stand-in address of the /24.
const MAX_NAMES: usize = 250;

impl NameMap {
    /// The map of `names`, each an exact host name and where its connection is dialled.
    ///
    /// # Errors
    ///
    /// A name that is empty, holds a wildcard or a character a host name has no use for, begins or ends with a dot
    /// (a bare suffix), or is not lower case; or more names than a map holds.
    pub fn new(
        names: impl IntoIterator<Item = (String, SocketAddr)>,
    ) -> Result<Self, NameMapRefused> {
        let mut entries: Vec<(String, IpAddr, SocketAddr)> = Vec::new();
        for (name, to) in names {
            check_name(&name)?;
            // A mapped name leads only to this machine: a test profile's power is a stand-in on loopback, never a way to
            // reach another host by a name a declaration calls public.
            if !to.ip().is_loopback() {
                return Err(NameMapRefused(format!(
                    "{name} is mapped to {to}, which is not a loopback address"
                )));
            }
            if entries.iter().any(|(n, _, _)| *n == name) {
                return Err(NameMapRefused(format!("{name} is mapped twice")));
            }
            let number = u8::try_from(entries.len() + 1)
                .ok()
                .filter(|n| usize::from(*n) <= MAX_NAMES)
                .ok_or_else(|| NameMapRefused("more names than a map holds".to_owned()))?;
            entries.push((
                name,
                IpAddr::V4(Ipv4Addr::new(STANDIN[0], STANDIN[1], STANDIN[2], number)),
                to,
            ));
        }
        Ok(NameMap { entries })
    }

    /// Whether it maps nothing.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Each name and the address its connection is dialled, as a profile's start line names them.
    pub fn mapped(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|(name, _, to)| format!("{name} -> {to}"))
            .collect()
    }

    /// `inner`, answering a mapped name with its stand-in address and every other name as `inner` does.
    pub fn resolver<R>(&self, inner: R) -> MappedNames<R> {
        MappedNames {
            inner,
            entries: self
                .entries
                .iter()
                .map(|(name, standin, _)| (name.clone(), *standin))
                .collect(),
        }
    }

    /// A dialer that connects each stand-in address to the address it stands for and every other address directly.
    pub fn dialer(&self) -> MappedDialer {
        MappedDialer {
            entries: self
                .entries
                .iter()
                .map(|(_, standin, to)| (*standin, *to))
                .collect(),
        }
    }
}

/// Whether `ip` is in the stand-ins' range.
fn is_standin(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4.octets()[..3] == STANDIN)
}

fn check_name(name: &str) -> Result<(), NameMapRefused> {
    let refused = |why: &str| Err(NameMapRefused(format!("the name {name:?} {why}")));
    if name.is_empty() {
        return refused("is empty");
    }
    if name.starts_with('.') || name.ends_with('.') {
        return refused("is a bare suffix");
    }
    if name.contains('*') {
        return refused("holds a wildcard");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return refused("is not an exact lower-case host name");
    }
    Ok(())
}

/// A resolver answering a mapped name with its stand-in address and every other name through `R`.
#[derive(Debug, Clone)]
pub struct MappedNames<R> {
    inner: R,
    entries: Vec<(String, IpAddr)>,
}

impl<R: NameResolver> NameResolver for MappedNames<R> {
    fn resolve(&self, host: &Host, port: NonZeroU16) -> Vec<IpAddr> {
        match self
            .entries
            .iter()
            .find(|(name, _)| name.as_str() == host.as_str())
        {
            Some((_, standin)) => vec![*standin],
            None => self.inner.resolve(host, port),
        }
    }

    fn resolve_for(
        &self,
        lookup: &super::resolve::Lookup<'_>,
    ) -> Result<Vec<IpAddr>, super::resolve::LookupRefused> {
        match self
            .entries
            .iter()
            .find(|(name, _)| name.as_str() == lookup.host.as_str())
        {
            Some((_, standin)) => Ok(vec![*standin]),
            None => self.inner.resolve_for(lookup),
        }
    }
}

/// A dialer connecting each stand-in address to the address it stands for, and every other address as [`DirectDialer`]
/// does. The egress layer has held the address to the destination's declared addresses before it asks.
#[derive(Debug, Clone, Default)]
pub struct MappedDialer {
    entries: Vec<(IpAddr, SocketAddr)>,
}

impl MappedDialer {
    /// Where a connection to `to` goes: the address a stand-in stands for, `to` itself otherwise, and an error for an
    /// address of the stand-ins' range that no name maps, which nothing resolved to. Only where a name is mapped: a
    /// production host's map is empty, and the range is a real one it may dial.
    fn target(&self, to: SocketAddr) -> std::io::Result<SocketAddr> {
        match self.entries.iter().find(|(standin, _)| *standin == to.ip()) {
            Some((_, real)) => Ok(*real),
            None if !self.entries.is_empty() && is_standin(to.ip()) => Err(std::io::Error::new(
                std::io::ErrorKind::AddrNotAvailable,
                "an address of the name override's stand-in range that no name maps",
            )),
            None => Ok(to),
        }
    }
}

impl Dialer for MappedDialer {
    fn connect(&self, to: SocketAddr, timeout: Duration) -> std::io::Result<TcpStream> {
        DirectDialer.connect(self.target(to)?, timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn host(name: &str) -> Host {
        Host::new(name).expect("a host")
    }

    struct Nowhere;

    impl NameResolver for Nowhere {
        fn resolve(&self, _: &Host, _: NonZeroU16) -> Vec<IpAddr> {
            vec![IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1))]
        }
    }

    fn map(names: &[(&str, &str)]) -> Result<NameMap, NameMapRefused> {
        NameMap::new(
            names
                .iter()
                .map(|(n, a)| ((*n).to_owned(), a.parse().expect("an address"))),
        )
    }

    // verifies: DEC-28, NFR-6
    #[test]
    fn a_mapped_name_resolves_to_its_stand_in_and_no_other_name_does() {
        let names = map(&[("a.chain.example", "127.0.0.1:9001")]).unwrap();
        let resolver = names.resolver(Nowhere);
        let port = NonZeroU16::new(443).unwrap();
        assert_eq!(
            resolver.resolve(&host("a.chain.example"), port),
            vec![IpAddr::V4(Ipv4Addr::new(93, 184, 230, 1))]
        );
        assert_eq!(
            resolver.resolve(&host("b.chain.example"), port),
            vec![IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1))],
            "another name goes through the real resolver"
        );
        assert_eq!(names.mapped(), vec!["a.chain.example -> 127.0.0.1:9001"]);
    }

    // verifies: DEC-28, NFR-6
    #[test]
    fn a_name_is_mapped_only_to_loopback() {
        for to in ["10.0.0.5:9001", "93.184.216.34:443", "203.0.113.9:9001"] {
            let refused = map(&[("a.chain.example", to)]).unwrap_err().to_string();
            assert!(
                refused.contains("loopback") && refused.contains(to),
                "{to}: {refused}"
            );
        }
        assert!(map(&[("a.chain.example", "127.0.0.1:9001")]).is_ok());
        assert!(map(&[("a.chain.example", "[::1]:9001")]).is_ok());
    }

    // verifies: DEC-28, NFR-6
    #[test]
    fn a_wildcard_an_empty_name_a_bare_suffix_and_a_repeat_are_refused() {
        for bad in [
            "",
            "*",
            "*.chain.example",
            ".chain.example",
            "chain.example.",
            "A.example",
            "a b",
        ] {
            assert!(map(&[(bad, "127.0.0.1:1")]).is_err(), "{bad:?} is taken");
        }
        assert!(
            map(&[("a.example", "127.0.0.1:1"), ("a.example", "127.0.0.1:2")]).is_err(),
            "a name mapped twice"
        );
    }

    // verifies: DEC-28, NFR-6
    #[test]
    fn an_address_of_the_stand_in_range_that_no_name_maps_is_refused_only_where_a_name_is_mapped() {
        let unmapped: SocketAddr = "93.184.230.200:443".parse().unwrap();
        let mapped = map(&[("a.chain.example", "127.0.0.1:9")]).unwrap();
        let err = mapped.dialer().target(unmapped).expect_err("refused");
        assert_eq!(err.kind(), std::io::ErrorKind::AddrNotAvailable);
        // A production host's map is empty: the range is a real one, and its address goes where it names.
        assert_eq!(
            NameMap::default().dialer().target(unmapped).unwrap(),
            unmapped
        );
        // And an address outside the range is never touched, mapped or not.
        let elsewhere: SocketAddr = "93.184.216.36:443".parse().unwrap();
        assert_eq!(mapped.dialer().target(elsewhere).unwrap(), elsewhere);
    }

    // verifies: DEC-28
    #[test]
    fn the_dialer_connects_a_stand_in_to_what_it_stands_for_and_nothing_else_is_mapped() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let names = map(&[(
            "a.chain.example",
            &listener.local_addr().unwrap().to_string(),
        )])
        .unwrap();
        let dialer = names.dialer();
        let standin: SocketAddr = "93.184.230.1:443".parse().unwrap();
        let stream = dialer
            .connect(standin, Duration::from_secs(2))
            .expect("the stand-in reaches the listener");
        assert_eq!(stream.peer_addr().unwrap(), listener.local_addr().unwrap());
    }
}
