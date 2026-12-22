//! cylinder: scoped keys, secrets and permissions for AI agents.
//!
//! Built on the generic `cylinder-core` runtime. This crate holds the thin kernel - the rules no
//! plugin can bypass - and cylinder's first-party plugins and commands: grants, policy tiers, the
//! project policy inputs and their acceptance, sops-encrypted agent secrets, the `github-app`
//! plugin, workspaces, the token cache and the `cy` command line.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

pub mod app;
pub mod approval;
pub mod approvals_cli;
pub mod bind_cli;
pub mod boxes;
pub mod cache;
pub mod cli;
pub mod clock;
pub mod commands;
pub mod config;
pub mod delivery;
pub mod device_cli;
pub mod diff;
pub mod exec;
pub mod fsutil;
pub mod github;
pub mod grant;
pub mod hardening;
pub mod host;
pub mod k8s;
pub mod kernel;
pub mod output;
pub mod plugins;
pub mod policy;
pub mod presence;
pub mod privileged;
pub mod project;
pub mod redact;
pub mod rootstore;
pub mod scope;
pub mod secret_cli;
pub mod secrets;
pub mod sshkeys;
pub mod state;
pub mod tries;
pub mod workspace;
