//! cylinder: scoped keys, secrets and permissions for AI agents.
//!
//! Built on the generic `cylinder-core` runtime. This crate holds the thin kernel - the rules no
//! plugin can bypass - and the state the `cy` binary opens.

pub mod kernel;
pub mod state;
