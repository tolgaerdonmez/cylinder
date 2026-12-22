//! The box side of remote approvals (`cylinder-approval/1`): this is where a decision counts.
//!
//! A box that holds an owner-signed roster signs one request for every grant that waits for the
//! owner ([`request`]), hands it to the hub, and checks what comes back ([`apply`]): only a
//! decision signed by a roster device or the owner key, over the exact bytes this box stored,
//! changes a grant. The hub and the carrier ([`carrier`]) hold signed bytes and are trusted with
//! nothing.
//!
//! A box without a roster has approvals off: nothing here runs and nothing is stored.
//!
//! The network call is kept apart from the state: [`sync_out`] builds a signed body, a
//! [`carrier::Carrier`] carries it, [`sync_in`] takes the answer. On a `cy-priv` box the first and
//! the last run in the privileged process and the middle one outside it.

pub mod apply;
pub mod carrier;
pub mod compare;
pub mod enable;
mod hold;
pub mod owner;
pub mod request;
pub mod store;
pub mod sync;

use cylinder_approval::{Refusal, Signed};
use cylinder_core::Tx;
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use crate::app::App;
use crate::grant::{DecidedBy, Grant, Observed};
use crate::kernel::prompt::StoredPrompt;
use crate::output::{CyError, CyResult};

pub use sync::{Scope, SyncOut, SyncReport, sync, sync_in, sync_out};

/// Audit attribution for approvals.
pub const PLUGIN: &str = "approvals";

/// The factor recorded for a decision an approver device signed.
pub const DEVICE_FACTOR: &str = "approver-device";
/// The factor recorded for a decision the owner key signed.
pub const OWNER_KEY_FACTOR: &str = "owner-key";

/// Whether this box holds a roster, and so has approvals on.
///
/// # Errors
///
/// A roster file that is there but does not count: it cannot be read, or the owner key this box
/// trusts did not sign it.
pub fn enabled(app: &App) -> CyResult<bool> {
    Ok(store::roster(app)?.is_some())
}

/// This box's key and roster, for a command that must go on either way: `None` when approvals are
/// off. A roster or key that does not count is reported on standard error and turns them off, so
/// that nobody but the owner at this box can decide.
#[must_use]
pub fn usable(app: &App) -> Option<store::Me> {
    store::Me::load(app).unwrap_or_else(|e| {
        crate::output::errln(&format!("cy: remote approvals are off: {}", e.message));
        None
    })
}

fn failed(e: impl std::fmt::Display) -> cylinder_core::Error {
    cylinder_core::Error::Journal(e.to_string())
}

/// Signs and stores the request of a grant that just became pending, inside the transaction that
/// stores the grant. Returns the request's id. `me` is loaded before the transaction ([`usable`]):
/// loading it reads the same database. `once_ttl_ms` and `hold_ms` are `[grants] once_ttl` and
/// `hold`.
///
/// # Errors
///
/// A request that cannot be signed, or a database error; the grant is not stored then either.
pub fn on_pending(
    tx: &Tx<'_>,
    me: &store::Me,
    grant: &Grant,
    prompt: &StoredPrompt,
    observed: Option<Observed>,
    once_ttl_ms: i64,
    hold_ms: i64,
) -> cylinder_core::Result<String> {
    let signed =
        request::build(me, grant, prompt, observed, once_ttl_ms, hold_ms).map_err(failed)?;
    store::insert_request(tx, &grant.id, &signed)?;
    Ok(signed.id.clone())
}

/// Closes the request of a grant that left `pending`, inside the transaction that moved it, with
/// who decided, when and the note as the grant has them. `state` is the request's new state.
///
/// `data` is the grant's audit data. A signed decision in its `decision` field is kept with the
/// request, and then the request must still have been open: a decision that finds it closed fails
/// the whole transaction, so a request is decided once.
///
/// # Errors
///
/// A database error, or a signed decision for a request that is not open.
pub fn on_resolution(
    tx: &Tx<'_>,
    grant_id: &str,
    state: &str,
    decided_by: DecidedBy,
    data: &Value,
) -> cylinder_core::Result<()> {
    if !store::has_tables(tx.conn())? {
        return Ok(());
    }
    let decision: Option<Signed> = data
        .get("decision")
        .and_then(|d| serde_json::from_value(d.clone()).ok());
    let closed = store::close_request(tx, grant_id, state, decided_by.as_str(), decision.as_ref())?;
    if decision.is_some() && !closed {
        return Err(failed(Refusal::Decided));
    }
    Ok(())
}

/// The id of the open request of a grant, on a box with a roster.
///
/// # Errors
///
/// A database error or a roster that does not count.
pub fn open_request(app: &App, grant_id: &str) -> CyResult<Option<String>> {
    if !enabled(app)? {
        return Ok(None);
    }
    Ok(app.journal()?.store().read(|conn| {
        if !store::has_tables(conn)? {
            return Ok(None);
        }
        Ok(conn
            .query_row(
                "SELECT id FROM approval_requests WHERE grant_id = ?1 AND state = 'pending'",
                [grant_id],
                |r| r.get(0),
            )
            .optional()?)
    })?)
}

/// Applies the answers of approver devices whose time to be taken back is over.
///
/// # Errors
///
/// A database or file error.
pub fn settle(app: &App) -> CyResult<()> {
    hold::settle(app).map(|_| ())
}

/// When the answer that is held for a grant counts, for whoever wants to decide it meanwhile:
/// `approval.held`, or `None` when nothing is held. `ended` is the hold a caller is just ending.
///
/// # Errors
///
/// A database error.
pub(crate) fn held(
    conn: &rusqlite::Connection,
    grant_id: &str,
    now: i64,
) -> cylinder_core::Result<Option<(String, CyError)>> {
    Ok(store::held_for(conn, grant_id)?.and_then(|row| {
        let held = row.held?;
        let error = held_error(grant_id, &held, now);
        Some((held.digest, error))
    }))
}

/// Why nobody else decides now.
fn held_error(grant_id: &str, held: &store::Holding, now: i64) -> CyError {
    let seconds = held.left_ms(now).div_euclid(1000) + 1;
    CyError::new(
        "approval.held",
        format!(
            "the owner answered grant `{grant_id}` on a device, and can take it back for another \
             {seconds} s; until then nobody else decides"
        ),
    )
    .hint(format!("look again then: `cy grant show {grant_id}`"))
}

/// Records that an owner action stopped because nobody could confirm it here, so that the owner's
/// feed can say where to go. Only on a box with a roster; never fails the command.
pub fn waiting(app: &App, what: &str, capability: Option<&str>) {
    if usable(app).is_none() {
        return;
    }
    let data =
        json!({ "what": what, "capability": capability, "where": "at a terminal of this box" });
    let written = app.journal().and_then(|journal| {
        Ok(journal.store().write(|tx| {
            tx.audit(
                &cylinder_core::Cause::new(PLUGIN),
                "approval.waiting",
                capability.unwrap_or(what),
                &data,
            )
        })?)
    });
    if let Err(e) = written {
        crate::output::errln(&format!("cy: could not record the waiting action: {e}"));
    }
}

/// A [`Refusal`] as a command error.
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "used as `map_err(refusal_error)`"
)]
pub fn refusal_error(refusal: Refusal) -> CyError {
    CyError::new("approval.refused", refusal.to_string())
}
