//! Module admission, runtime and lifecycle (`F-013`), on Wasm components and Wasmtime 48.0.8 (`DEC-27`), from
//! `T-008-02`'s binding (`REQ-MDL-15`, `REQ-MDL-18`, `AC-20`, `REQ-MDL-13`).
//!
//! A module is two components, one per part, written against the WIT world in `wit/binding.wit`, outside the frozen
//! contract (`DEC-4`). Its release assertion names the format [`engine::FORMAT`], `wasm-component`. Nothing in
//! this module imports a part's WASI interface: the component model's own imports are the only route a part has.
//!
//! - [`platform`]: the platform. It admits releases, runs one OS process per provider, and checks everything a
//!   module asks for against its running declaration, attributing each request to the provider whose process it
//!   came from (`DEC-9`).
//! - [`admission`]: reading a release assertion from the bytes it arrived in, and who vouches for it: the
//!   [`ReleaseJudge`](admission::ReleaseJudge), sealed to the catalogue (`REQ-MDL-1`, `THR-4`, `T-010-10`).
//! - [`lifecycle`]: each provider's accepted releases once admitted: the version in force, a release staged beside
//!   it on a share of new segments, the version each segment in flight runs on, the operator's marks and decisions
//!   (`REQ-MDL-4`, `REQ-MDL-5`, `REQ-MDL-19`, `REQ-MDL-20`, ADR-0014).
//! - [`record`]: the platform's carried-out record, kept where a restart doesn't lose it: what it carried out under
//!   each transaction, the segments in flight and the transactions that ended (`INV-8`, `NFR-6`, `T-013-10`).
//! - [`engine`]: the one Wasmtime configuration the compiler and every provider process share: an explicit compile
//!   target, only the WebAssembly features the modules need, fuel for CPU, and the memory limits per part.
//! - [`children`]: the platform's side of its children, the admitting compiler (one fresh process per admission)
//!   and each provider's process.
//! - [`host`]: the world's imports on the process side, each one a request to the platform.
//! - [`limits`]: the bounds on what a module's parts may ask of the platform, per operation and per provider, and
//!   the pure checks the platform makes against them (`REQ-MDL-11`).
//! - [`output`]: the check of a module's output against its schema, patterns and lengths, and what the platform
//!   keeps of a guest's failure (`REQ-MDL-12`).
//! - [`sandbox`]: the operating system's jail for a child, and the frames the platform and a child exchange.
//! - `jail` (only with the `jail-layers` feature, which the package's own tests turn on): the test-only builder that
//!   composes the jail's layers one at a time (`T-025-02`). A shipped build has no such entry point (`GUA-5`).
//! - [`wire`]: the messages in those frames.
//! - [`types`]: what the platform answers with.
//!
//! The two executables, `rutent-wasm-compiler` and `rutent-wasm-provider`, are this package's binaries. The
//! guest packages the tests build their modules from are in `module-guests/`.
//!
//! This module admits modules, so a change to it is on a `DEC-20` path.

pub mod admission;
pub mod cgroup;
pub mod children;
pub mod engine;
pub mod host;
#[cfg(feature = "jail-layers")]
pub mod jail;
mod layers;
pub mod lifecycle;
pub mod limits;
pub mod output;
pub mod platform;
pub mod record;
pub mod sandbox;
pub mod types;
pub mod wire;
