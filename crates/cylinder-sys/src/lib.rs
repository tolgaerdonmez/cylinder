//! The FFI cylinder needs on macOS, kept in one small crate so the rest of the workspace can
//! forbid `unsafe`:
//!
//! - [`spawn`]: `posix_spawn` with `POSIX_SPAWN_START_SUSPENDED`, a clean environment and only
//!   the file descriptors asked for;
//! - [`codesign`]: the code signature of a file on disk or of a running process (cdhash, flags,
//!   entitlements), read with Security.framework;
//! - [`keychain`]: one generic-password item in a file-based keychain whose ACL trusts only the
//!   calling program's cdhash;
//! - [`presence`]: the owner's presence, confirmed at a `LocalAuthentication` prompt (Touch ID or
//!   the account password).
//!
//! On other platforms the crate is empty.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

#[cfg(target_os = "macos")]
mod cf;
#[cfg(target_os = "macos")]
pub mod codesign;
#[cfg(target_os = "macos")]
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod presence;
#[cfg(target_os = "macos")]
pub mod spawn;
