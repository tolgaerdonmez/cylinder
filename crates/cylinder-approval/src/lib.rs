//! The signed objects of `cylinder-approval/1` and the checks that decide whether an approval
//! counts. No I/O, no clock and no state: callers pass the time and what they hold.
//!
//! - [`Signed`] is the wire form. [`Domain::signing_bytes`] is the only place that builds the
//!   bytes a signature covers, and a body reaches a caller only as [`Verified`], after its
//!   signature was checked over the exact bytes that were parsed.
//! - [`check_decision`], [`check_command`], [`check_decision_command`], [`accept_roster`],
//!   [`verify_request`], [`check_sync`] and [`check_box_pairing`] refuse with a typed
//!   [`Refusal`].
//! - [`pairing`] has the offer link, the claim and the six words; [`hubauth`] the signature of an
//!   API call; [`sync`] the body of a box's sync call.
//!
//! Field names and encodings follow `contract.md` of the `OpenSpec` change `remote-approval`.
//! `vectors/v1` holds the test vectors other implementations build on.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]
// These checks decide whether an approval counts, over bytes a stranger sent: nothing here may
// panic, wrap around or fall into a default arm that nobody chose.
#![cfg_attr(
    not(test),
    warn(
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::wildcard_enum_match_arm
    )
)]

mod check;
mod command;
mod decision;
pub mod hubauth;
mod json_text;
mod keys;
pub mod pairing;
pub mod partial;
mod refusal;
mod request;
mod roster;
mod signed;
#[cfg(feature = "soft")]
pub mod soft;
mod strict;
pub mod sync;

pub use check::{
    AcceptedCommand, AcceptedDecision, CommandContext, DecisionContext, SignedBy, accept_roster,
    check_box_pairing, check_command, check_decision, check_decision_command, check_sync,
    verify_request,
};
pub use command::{Command, CommandKind, HOLD_COMMAND_MS, MAX_COMMAND_LIFETIME_MS};
pub use decision::{
    Constraints, Decision, MAX_NOTE_CHARS, MIN_TTL_CONSTRAINT_MS, OWNER_DEVICE, Scope, Verb,
};
pub use json_text::JsonText;
pub use keys::{PublicKey, Signer, b64_decode, b64_encode, device_id, group_fingerprint};
pub use partial::Partial;
pub use refusal::Refusal;
pub use request::{
    Access, Capability, Explanation, HOLD_MS, Kind, MAX_COMMAND_ARGS, MAX_COMMAND_CHARS,
    MAX_WHAT_CHARS, MAX_WHY_CHARS, Observed, ObservedVia, Prompt, Request, Requester, Risk,
    RiskLevel, Role, Severity, Subject, Tier, Verdict, WordsOf, validate_command,
};
pub use roster::{BoxKind, Device, Hub, KeyRole, Platform, Presence, Roster, RosterBox};
pub use signed::{Body, Domain, Signed, Verified, digest};

/// The version of every signed body (`v`).
pub const VERSION: u64 = 1;

/// How far two clocks may be apart: ten minutes.
pub const SKEW_MS: i64 = 600_000;
