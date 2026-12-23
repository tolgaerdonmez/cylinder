//! Child grants: what a running job asked for on top of its own grant (the parent).
//!
//! A child is decided by the job rules like any request; what it may be at most is decided here,
//! by [`ends_by`] (how long), [`mode`] (with which kind of token), [`deliverable`] (whether the job
//! could use it here) and [`admit`] (whether it may be asked for at all). It ends with its parent: [`super::end_with`] ends both, and
//! [`super::maintain`] catches what expired.

use cylinder_core::{Cause, Journal};
use rusqlite::{Connection, params};
use serde_json::json;

use super::{Grant, KERNEL, NewGrant, State, get, live, load};
use crate::app::App;
use crate::github::Mode;
use crate::kernel::Capability;
use crate::output::{CyError, CyResult};

/// How many requests of one parent may be pending or approved at a time.
pub const MAX_OPEN: i64 = 3;

/// The reason a grant is ended with when its parent is over.
pub const PARENT_ENDED: &str = "parent ended";

/// The limit of a child grant: the time (unix ms) neither its approval deadline nor its lifetime
/// may pass.
///
/// # Errors
///
/// `grant.request.parent` when the parent is not live at `now`.
pub(super) fn ends_by(journal: &Journal, parent: &str, now: i64) -> CyResult<i64> {
    let over = |e: CyError| match e.code {
        "grant.not_found" | "grant.inactive" | "grant.expired" => parent_over(&e.message),
        _ => e,
    };
    let grant = get(journal, parent).map_err(over)?;
    live(journal, &grant, now).map_err(over)?;
    Ok(grant.max_expires_at.unwrap_or(now))
}

fn parent_over(why: &str) -> CyError {
    CyError::new(
        "grant.request.parent",
        format!("only a job whose own grant is active can have more access: {why}"),
    )
}

/// Whether a job in `parent` may ask now: its grant is active, is not itself a child, and has
/// fewer than [`MAX_OPEN`] open requests. Runs again in the transaction that stores the request,
/// so that requests made at the same time cannot pass together.
pub(super) fn admit(conn: &Connection, parent: &str) -> rusqlite::Result<CyResult<()>> {
    let grant = match load(conn, parent)? {
        Ok(grant) => grant,
        Err(e) if e.code == "grant.not_found" => return Ok(Err(parent_over(&e.message))),
        Err(e) => return Ok(Err(e)),
    };
    if grant.request.parent.is_some() {
        return Ok(Err(CyError::new(
            "grant.request.depth",
            format!("grant `{parent}` was itself asked for by a job and cannot ask for more"),
        )
        .hint(
            "say in your result what you need and why; an orchestrator can request it",
        )));
    }
    if grant.state != State::Active {
        return Ok(Err(parent_over(&format!(
            "grant `{parent}` is {}",
            grant.state.as_str()
        ))));
    }
    let open: i64 = conn.query_row(
        "SELECT count(*) FROM grants
         WHERE json_extract(request, '$.parent') = ?1 AND state IN ('pending', 'approved')",
        [parent],
        |r| r.get(0),
    )?;
    if open >= MAX_OPEN {
        return Ok(Err(CyError::new(
            "grant.request.limit",
            format!("grant `{parent}` already has {open} open requests (at most {MAX_OPEN})"),
        )
        .hint(
            "wait for an answer with `cy grant wait <id>`, or withdraw one with \
             `cy grant end <id>`",
        )));
    }
    Ok(Ok(()))
}

/// How the credentials of a child are minted: as `asked`, else as its parent's and not as this
/// box's default. A `user` token reaches beyond the grant and is not revoked at its end, so a job
/// that was given `app-bot` cannot ask for one, whatever policy says.
///
/// # Errors
///
/// `grant.request.mode`, or a database error.
pub(super) fn mode(journal: &Journal, parent: &str, asked: Option<Mode>) -> CyResult<Mode> {
    let own = get(journal, parent)?.request.mode;
    match asked.unwrap_or(own) {
        Mode::User if own == Mode::AppBot => Err(CyError::new(
            "grant.request.mode",
            format!(
                "grant `{parent}` is in `app-bot` mode, and its job cannot ask for `user` mode: \
                 that token reaches beyond the grant and is not revoked at its end"
            ),
        )
        .hint("ask without `--mode`; if you need `user` mode, an orchestrator can request it")),
        mode => Ok(mode),
    }
}

/// Refuses `secret:` keys where a job could not use them: `cy run` does not deliver secrets through
/// `cy-priv` yet, so the owner would approve something that cannot work, for one run or longer.
///
/// # Errors
///
/// `grant.request.secrets`.
pub(super) fn deliverable(app: &App, capabilities: &[String]) -> CyResult<()> {
    let secret = capabilities
        .iter()
        .find(|c| Capability::parse(c).is_ok_and(|c| c.provider() == "secret"));
    match secret {
        Some(secret) if app.is_privileged() => Err(CyError::new(
            "grant.request.secrets",
            format!(
                "a job cannot ask for `{secret}` on this box: `cy run` cannot deliver secrets \
                 through cy-priv yet"
            ),
        )
        .hint(
            "ask for a profile without `secret:` capabilities, and tell the owner what is missing",
        )),
        _ => Ok(()),
    }
}

/// Audits a refused request, of a job in `parent` or of an orchestrator, and returns why it was
/// refused.
pub(super) fn refuse(
    journal: &Journal,
    parent: Option<&str>,
    new: &NewGrant,
    why: CyError,
) -> CyError {
    let audited = journal.store().write(|tx| {
        tx.audit(
            &Cause::new(KERNEL),
            "grant.request.refused",
            parent.unwrap_or(&new.subject),
            &json!({
                "reason": why.code,
                "message": why.message,
                "requester": if parent.is_some() { "job" } else { "orchestrator" },
                "subject": new.subject,
                "profile": new.profile,
                "repos": new.repos,
            }),
        )
    });
    audited.map_or_else(CyError::from, |()| why)
}

/// The grants made from `parent` that are not over.
pub(super) fn open_children(journal: &Journal, parent: &str) -> CyResult<Vec<String>> {
    Ok(journal.store().read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id FROM grants
             WHERE json_extract(request, '$.parent') = ?1
               AND state IN ('pending', 'approved', 'active')
             ORDER BY created_at, id",
        )?;
        let ids = stmt.query_map(params![parent], |r| r.get(0))?;
        Ok(ids.collect::<Result<_, _>>()?)
    })?)
}

/// The active children of `parent` with scope `job`, the newest approval first.
pub(super) fn extensions(journal: &Journal, parent: &str) -> CyResult<Vec<Grant>> {
    let ids: Vec<String> = journal.store().read(|conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM grants
             WHERE json_extract(request, '$.parent') = ?1 AND state = 'active' AND scope = 'job'
             ORDER BY decided_at DESC, created_at DESC, id",
        )?;
        let ids = stmt.query_map([parent], |r| r.get(0))?;
        Ok(ids.collect::<Result<_, _>>()?)
    })?;
    ids.iter().map(|id| get(journal, id)).collect()
}

/// The grants that are not over although the grant they were made from is.
pub(super) fn orphans(journal: &Journal) -> CyResult<Vec<String>> {
    Ok(journal.store().read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT c.id FROM grants c
             LEFT JOIN grants p ON p.id = json_extract(c.request, '$.parent')
             WHERE c.state IN ('pending', 'approved', 'active')
               AND json_extract(c.request, '$.parent') IS NOT NULL
               AND COALESCE(p.state, '') <> 'active'
             ORDER BY c.created_at, c.id",
        )?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        Ok(ids.collect::<Result<_, _>>()?)
    })?)
}
