//! cylinder: scoped keys, secrets and permissions for AI agents.
//!
//! Built on the generic `cylinder-core` runtime. This crate holds the thin kernel - the rules no
//! plugin can bypass - and cylinder's first-party plugins and commands: grants, policy tiers, the
//! `github-app` plugin, workspaces, the token cache and the `cy` command line.

pub mod app;
pub mod cache;
pub mod cli;
pub mod clock;
pub mod commands;
pub mod config;
pub mod fsutil;
pub mod github;
pub mod grant;
pub mod host;
pub mod kernel;
pub mod output;
pub mod policy;
pub mod redact;
pub mod rootstore;
pub mod state;
pub mod workspace;
