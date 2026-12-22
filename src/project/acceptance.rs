//! Accepted project policy content.
//!
//! The owner accepts the exact text of a project's two policy files with a `strong` factor.
//! The text is stored (not only its hash) so the accepted verdicts can be recomputed after the
//! default branch moves on; the row and its `policy.accept` audit record share one transaction.

use cylinder_core::store::now_ms;
use cylinder_core::{Cause, Store};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{ProjectId, ProjectInputs};
use crate::kernel::{Approval, Kernel, KernelError, Verdict};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS policy_acceptance (
    project TEXT PRIMARY KEY,
    hash TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    policy TEXT,
    manifest TEXT,
    factor TEXT NOT NULL,
    accepted_at INTEGER NOT NULL
)";

/// An accepted content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Accepted {
    /// The project.
    pub project: ProjectId,
    /// The content hash.
    pub hash: String,
    /// The commit the content was read from when accepted.
    pub commit: String,
    /// `.cylinder/policy.toml` as accepted.
    pub policy: Option<String>,
    /// `.cylinder/cylinder.toml` as accepted.
    pub manifest: Option<String>,
    /// The owner factor that approved it.
    pub factor: String,
    /// Unix milliseconds.
    pub accepted_at: i64,
}

impl Accepted {
    /// The accepted content as inputs.
    #[must_use]
    pub fn inputs(&self) -> ProjectInputs {
        ProjectInputs {
            commit: self.commit.clone(),
            policy: self.policy.clone(),
            manifest: self.manifest.clone(),
            stale: None,
        }
    }
}

/// Why an acceptance was refused.
#[derive(Debug, thiserror::Error)]
pub enum AcceptError {
    /// The approval does not carry a `strong` factor.
    #[error(transparent)]
    Approval(#[from] KernelError),
    /// The content does not parse.
    #[error("refusing to accept a malformed policy: {0}")]
    Malformed(String),
    /// The store failed; nothing was accepted.
    #[error(transparent)]
    Store(#[from] cylinder_core::Error),
}

fn has_table(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'policy_acceptance'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(String, Accepted)> {
    let project: String = r.get(0)?;
    Ok((
        project.clone(),
        Accepted {
            project: ProjectId(project),
            hash: r.get(1)?,
            commit: r.get(2)?,
            policy: r.get(3)?,
            manifest: r.get(4)?,
            factor: r.get(5)?,
            accepted_at: r.get(6)?,
        },
    ))
}

const SELECT: &str =
    "SELECT project, hash, commit_id, policy, manifest, factor, accepted_at FROM policy_acceptance";

/// The accepted content of `project`, if any.
///
/// # Errors
///
/// A database error.
pub fn load(store: &Store, project: &ProjectId) -> cylinder_core::Result<Option<Accepted>> {
    store.read(|conn| {
        if !has_table(conn)? {
            return Ok(None);
        }
        Ok(conn
            .query_row(
                // One project may have been accepted under two spellings: the latest counts.
                &format!(
                    "{SELECT} WHERE project = ?1 COLLATE NOCASE ORDER BY accepted_at DESC LIMIT 1"
                ),
                [project.as_str()],
                row,
            )
            .optional()?
            .map(|(_, a)| a))
    })
}

/// Every project with an accepted content, sorted. Rows with an invalid project name are skipped.
///
/// # Errors
///
/// A database error.
pub fn list(store: &Store) -> cylinder_core::Result<Vec<ProjectId>> {
    store.read(|conn| {
        if !has_table(conn)? {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(&format!("{SELECT} ORDER BY project"))?;
        let rows = stmt.query_map([], row)?;
        let mut out = Vec::new();
        for r in rows {
            if let Ok(id) = ProjectId::parse(&r?.0) {
                out.push(id);
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    })
}

/// Accepts `inputs` as `project`'s policy content.
///
/// # Errors
///
/// [`AcceptError::Approval`] without a `strong` factor, [`AcceptError::Malformed`] when the
/// content does not parse, [`AcceptError::Store`] when the row or its audit cannot be written.
pub fn accept(
    store: &Store,
    cause: &Cause,
    project: &ProjectId,
    inputs: &ProjectInputs,
    approval: &Approval,
) -> Result<Accepted, AcceptError> {
    Kernel::check_approval(Verdict::Strong, approval)?;
    let factor = approval
        .factor
        .as_ref()
        .map(|f| f.factor.clone())
        .unwrap_or_default();
    inputs
        .rules(project)
        .map_err(|e| AcceptError::Malformed(e.to_string()))?;
    let accepted = Accepted {
        project: project.clone(),
        hash: inputs.hash(),
        commit: inputs.commit.clone(),
        policy: inputs.policy.clone(),
        manifest: inputs.manifest.clone(),
        factor,
        accepted_at: now_ms(),
    };
    store.write(|tx| {
        tx.conn().execute_batch(TABLE)?;
        let previous: Option<String> = tx
            .conn()
            .query_row(
                "SELECT hash FROM policy_acceptance WHERE project = ?1 COLLATE NOCASE
                 ORDER BY accepted_at DESC LIMIT 1",
                [project.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        tx.conn().execute(
            "DELETE FROM policy_acceptance WHERE project = ?1 COLLATE NOCASE",
            [project.as_str()],
        )?;
        tx.conn().execute(
            "INSERT OR REPLACE INTO policy_acceptance
                 (project, hash, commit_id, policy, manifest, factor, accepted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                project.as_str(),
                accepted.hash,
                accepted.commit,
                accepted.policy,
                accepted.manifest,
                accepted.factor,
                accepted.accepted_at
            ],
        )?;
        tx.audit(
            cause,
            "policy.accept",
            project.as_str(),
            &serde_json::json!({
                "hash": accepted.hash,
                "commit": accepted.commit,
                "factor": accepted.factor,
                "previous_hash": previous,
            }),
        )
    })?;
    Ok(accepted)
}
