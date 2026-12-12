//! The loopback destinations the operator names in the host settings (`THR-79` stays whole).
//!
//! A module's declaration reaches one only by its name: `{"loopback": "<name>"}`. What the name stands for is the
//! operator's alone: the one port on `127.0.0.1` the egress layer dials, and the SHA-256 of the certificate the
//! service there presents, which is the only thing trusted for it. A declaration holds neither, so it can neither
//! choose a port nor an address, and a name the operator didn't give reaches nothing.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The SHA-256 of a certificate's DER encoding.
pub type CertificateHash = [u8; 32];

/// What one loopback name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loopback {
    /// The one port on `127.0.0.1` that is dialled.
    pub port: u16,
    /// The hash of the one certificate trusted for it.
    pub pin: CertificateHash,
}

impl Loopback {
    /// The address that is dialled: `127.0.0.1` and the operator's port, never one a declaration says.
    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port)
    }
}

/// The loopback destinations the operator named: none unless the host settings name one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loopbacks(HashMap<String, Loopback>);

impl Loopbacks {
    /// These, with `name` standing for `port` on `127.0.0.1` and the certificate whose hash is `pin`.
    pub fn with(mut self, name: &str, port: u16, pin: CertificateHash) -> Self {
        self.0.insert(name.to_owned(), Loopback { port, pin });
        self
    }

    /// What `name` stands for, if the operator named it.
    pub fn get(&self, name: &str) -> Option<&Loopback> {
        self.0.get(name)
    }
}
