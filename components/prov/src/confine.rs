//! The provider's jail, for the reader host (`T-015-04`, `DEC-28`, `REQ-MDL-7`): the one path of `CMP-PROV`'s module
//! runtime that `rutent-reader-host` may name (`tools/boundary-check`'s admitted paths).
//!
//! A reader's process gets the confinement a provider's process gets: [`isolated`] starts it in new user, network,
//! IPC, UTS, mount and PID namespaces with its environment cleared, every inherited descriptor above the standard
//! three closed and its limits set, and the reader calls [`confine`] as [`Role::Provider`] before it reads any input:
//! `no_new_privs`, the empty read-only root, every capability dropped, Landlock with no rule, the `seccomp`
//! allow-list and its address space bounded ([`PROVIDER_ADDRESS_SPACE`]). These are re-exports of
//! [`crate::module::sandbox`]'s items, nothing more: the rest of the module runtime stays out of the host's reach.
//!
//! A light-client reader confines itself as [`Role::LightClient`] instead (`T-031-02` part 5): a provider's
//! confinement, with threads of its own, timed sleeps, and its state directory bound at [`LIGHT_CLIENT_STATE`].

pub use crate::module::sandbox::{
    LIGHT_CLIENT_STATE, LIGHT_CLIENT_TASKS, Limits, PROVIDER_ADDRESS_SPACE, Role, confine, isolated,
};
