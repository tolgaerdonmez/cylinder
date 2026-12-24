//! The cylinder plugin host: protocol and script plugins on a `cylinder-core` runtime.
//!
//! - [`bridge`]: which typed events and services cross the process boundary, and how.
//! - [`host`]: installed plugins as fibers wired from their manifests, started lazily.
//! - [`tree`]: content hashes of plugin trees, checked before plugin code runs.
//! - [`interpreter`]: the program a process plugin runs under, pinned and hardened.
//!
//! Like `cylinder-core`, the host knows nothing about the application built on it: the
//! application supplies its events and services through a [`Bridge`].

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

pub mod bridge;
mod confine;
mod conn;
pub mod error;
pub mod host;
pub mod intern;
pub mod interpreter;
mod script;
pub mod tree;

pub use bridge::{Bridge, Caller, JsonService, json_key};
pub use confine::{INSIDE_VAR, OUTPUT_LIMIT};
pub use conn::LogFn;
pub use error::HostError;
pub use host::{
    Host, HostBuilder, HostOptions, Installed, PluginRef, ScrubFn, SecretsFn, fiber_info,
};
pub use interpreter::Interpreter;
