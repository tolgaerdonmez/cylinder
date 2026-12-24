//! `cy axi`: an agent-ergonomic interface to cylinder, following the axi conventions
//! (<https://axi.md>), as a protocol plugin.
//!
//! Every command reads cylinder's state by running `cy --json ...` and prints TOON on stdout.
//! Exit codes: 0 for results (a pending approval included), 1 for errors, 2 for usage errors.
//! Nothing prompts except `setup hooks`, and that only in the foreground of a terminal.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

mod cli;
mod commands;
mod cy;
pub mod node;
mod setup;
mod text;
mod time;
pub mod toon;

pub use cli::{Ctx, Vars, run};
pub use text::skill_text;

/// The plugin manifest, `cylinder-plugin.toml`.
pub const MANIFEST: &str = include_str!("../cylinder-plugin.toml");

/// The MIT notice of the TOON reference encoder the port in [`toon`] comes from.
pub const TOON_LICENSE: &str = include_str!("../LICENSE-toon");
