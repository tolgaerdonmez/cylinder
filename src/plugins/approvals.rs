//! Which pinned plugins this machine approved, and under which interpreter.
//!
//! The owner config travels between machines and anyone with the owner's rights can edit it,
//! so a pin there does not prove that anyone approved it here. Every install, upgrade and
//! approved sync therefore writes a row in the machine's own cylinder database - in the same
//! transaction as its audit record - and a pinned plugin loads only when its row's tree hash
//! equals its pin's. The row also holds the interpreter pin, which is machine-specific.

use std::collections::BTreeMap;

use cylinder_core::store::now_ms;
use cylinder_core::{Cause, Journal, Store};
use cylinder_plugin_host::Interpreter;
use serde::Serialize;
use serde_json::Value;

use super::trust::{KERNEL, TrustError};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS plugin_approvals (
    name TEXT PRIMARY KEY,
    hash TEXT NOT NULL,
    interpreter TEXT,
    verdict TEXT NOT NULL,
    approved_at INTEGER NOT NULL
)";

/// One plugin's approval on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    /// The plugin.
    pub name: String,
    /// The tree hash that was approved.
    pub hash: String,
    /// The interpreter it was approved with.
    pub interpreter: Option<Interpreter>,
    /// The verdict the approval satisfied.
    pub verdict: String,
    /// When (milliseconds since the epoch).
    pub approved_at: i64,
}

fn db(e: impl std::fmt::Display) -> TrustError {
    TrustError::Io(e.to_string())
}

/// Creates the table if needed.
///
/// # Errors
///
/// A database error.
pub fn ensure(store: &Store) -> Result<(), TrustError> {
    store.raw().execute(TABLE, []).map(|_| ()).map_err(db)
}

/// Every approval on this machine.
///
/// # Errors
///
/// A database error.
pub fn all(store: &Store) -> Result<BTreeMap<String, Approval>, TrustError> {
    ensure(store)?;
    let conn = store.raw();
    let mut stmt = conn
        .prepare("SELECT name, hash, interpreter, verdict, approved_at FROM plugin_approvals")
        .map_err(db)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Approval {
                name: r.get(0)?,
                hash: r.get(1)?,
                interpreter: r
                    .get::<_, Option<String>>(2)?
                    .and_then(|j| serde_json::from_str(&j).ok()),
                verdict: r.get(3)?,
                approved_at: r.get(4)?,
            })
        })
        .map_err(db)?;
    rows.map(|r| r.map(|a| (a.name.clone(), a)).map_err(db))
        .collect()
}

/// The approval of `name`, if any.
///
/// # Errors
///
/// A database error.
pub fn get(store: &Store, name: &str) -> Result<Option<Approval>, TrustError> {
    Ok(all(store)?.remove(name))
}

/// Writes `approval` and its audit record (`action` on the plugin, with `data`) in one
/// transaction.
///
/// # Errors
///
/// A database error; then neither is written.
pub fn record(
    journal: &Journal,
    approval: &Approval,
    action: &str,
    data: &Value,
) -> Result<(), TrustError> {
    ensure(journal.store())?;
    let interpreter = approval
        .interpreter
        .as_ref()
        .map(|i| serde_json::to_string(i).unwrap_or_default());
    journal
        .store()
        .write(|tx| {
            tx.audit(&Cause::new(KERNEL), action, &approval.name, data)?;
            tx.conn().execute(
                "INSERT INTO plugin_approvals (name, hash, interpreter, verdict, approved_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (name) DO UPDATE SET hash = ?2, interpreter = ?3, verdict = ?4,
                 approved_at = ?5",
                rusqlite::params![
                    approval.name,
                    approval.hash,
                    interpreter,
                    approval.verdict,
                    approval.approved_at
                ],
            )?;
            Ok(())
        })
        .map_err(db)
}

/// Deletes `name`'s approval and writes the audit record of the operation that removes it, in
/// one transaction.
///
/// # Errors
///
/// A database error; then neither happens.
pub fn forget(journal: &Journal, name: &str, action: &str, data: &Value) -> Result<(), TrustError> {
    ensure(journal.store())?;
    journal
        .store()
        .write(|tx| {
            tx.audit(&Cause::new(KERNEL), action, name, data)?;
            tx.conn()
                .execute("DELETE FROM plugin_approvals WHERE name = ?1", [name])?;
            Ok(())
        })
        .map_err(db)
}

/// An approval of `hash` for `name` now.
#[must_use]
pub fn approval(
    name: &str,
    hash: &str,
    interpreter: Option<Interpreter>,
    verdict: &str,
) -> Approval {
    Approval {
        name: name.to_owned(),
        hash: hash.to_owned(),
        interpreter,
        verdict: verdict.to_owned(),
        approved_at: now_ms(),
    }
}
