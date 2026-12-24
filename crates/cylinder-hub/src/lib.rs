//! The hub of cylinder's remote approvals (`cylinder-hub/1`).
//!
//! It carries signed requests, decisions, commands and rosters between boxes and the apps, and
//! keeps a view of what boxes reported. It decides nothing: it holds no key that can approve, it
//! never reads cylinder's state, and a box checks everything it gets from here.
//!
//! [`serve::start`] runs it in the current process (tests do); `cy-hub serve` is the program.
//! [`dev`] plays a box and a device with software keys.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

mod api_box;
mod api_client;
pub mod apns;
mod auth;
pub mod dev;
mod error;
mod events;
mod feed;
mod grants;
mod hook;
pub mod local;
mod push;
pub mod serve;
mod store;

pub use error::{ApiError, ApiResult};

/// `bytes` random bytes in hex.
///
/// # Errors
///
/// The system gives no random bytes.
pub(crate) fn random_hex(bytes: usize) -> ApiResult<String> {
    use std::fmt::Write as _;
    let mut buffer = vec![0; bytes];
    getrandom::fill(&mut buffer)
        .map_err(|e| ApiError::new(500, "internal", format!("no random bytes: {e}")))?;
    Ok(buffer.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    }))
}
