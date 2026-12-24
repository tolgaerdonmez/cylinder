//! A device's answer that is held (contract 1.14): it was taken and does not count yet, so that it
//! can be taken back.
//!
//! The signed decision is stored beside its request with the time it counts. Nothing else changes:
//! the request and the grant stay `pending`, so there is nothing to restore when it is taken back
//! ([`command`]). Nobody else can decide meanwhile. When the box's clock passes the end, whichever
//! `cy` looks next checks the decision once more and applies it ([`settle`]); no hub, device or app
//! is needed for that, and nothing in memory is lost when a process dies.
//!
//! A decision that was taken back never counts again. Its digest stays in `approval_commands`: the
//! hub hands a decision over until it heard what became of it, and a job that carries the hub's
//! answers can keep an old one.

use cylinder_approval::sync::Undone;
use cylinder_approval::{
    AcceptedCommand, Body as _, CommandKind, Decision, DecisionContext, Refusal, Signed,
    check_decision, check_decision_command,
};
use cylinder_core::Cause;
use serde_json::json;

use super::PLUGIN;
use super::apply::{
    Checked, Object, Outcome, Refused, What, checked, commit, refuse, refuse_command,
};
use super::store::{self, Holding, Me, Stored};
use crate::app::App;
use crate::grant;
use crate::output::CyResult;

/// The held denial that `signed` may take the place of: the same device's, and an earlier one. What
/// the body says is a claim until [`check_decision`], which covers the same bytes.
pub(super) fn replaced<'a>(row: &'a Stored, signed: &Signed) -> Option<&'a Holding> {
    let held = row.held.as_ref()?;
    let new = Decision::parse(&signed.body_bytes().ok()?).ok()?;
    new.follows(&held.decision().ok()?).then_some(held)
}

/// Whether the decision with this digest is held for `row`, was taken back, or was held until the
/// same device's next denial took its place. Then there is nothing to do but to say so again.
pub(super) fn knows(app: &App, row: &Stored, digest: &str) -> CyResult<bool> {
    if row.held.as_ref().is_some_and(|h| h.digest == digest) {
        return Ok(true);
    }
    Ok(app.journal()?.store().read(|conn| {
        Ok(
            store::was_undone(conn, &row.id, digest)?
                || store::was_replaced(conn, &row.id, digest)?,
        )
    })?)
}

/// Holds an accepted decision of `device` for `ms`. `false` when the request was closed meanwhile.
pub(super) fn take(
    app: &App,
    row: &Stored,
    signed: &Signed,
    device: &str,
    ms: i64,
    replaces: Option<&Holding>,
) -> CyResult<bool> {
    let now = app.clock.now_ms();
    let until = now.saturating_add(ms);
    Ok(app.journal()?.store().write(|tx| {
        let old = replaces.map(|h| h.digest.as_str());
        if !store::hold(tx, &row.id, signed, (now, until), old)? {
            return Ok(false);
        }
        tx.audit(
            &Cause::new(PLUGIN),
            "approval.held",
            &row.grant_id,
            &json!({
                "request": row.id,
                "grant": row.grant_id,
                "device": device,
                "until": until,
                "decision": signed,
                "replaces": replaces.map(|h| &h.digest),
            }),
        )?;
        Ok(true)
    })?)
}

/// Applies the held decisions whose time is over. Every command that reports or decides grants
/// passes here first ([`grant::sweep`]). When another process holds the lock, or this one does
/// already, nothing happens: the next look does it. Returns what [`settle_locked`] does.
///
/// # Errors
///
/// A database or file error.
pub(super) fn settle(app: &App) -> CyResult<Vec<(String, Outcome)>> {
    let Some(journal) = app.existing_journal()? else {
        return Ok(Vec::new());
    };
    // The usual case takes no lock.
    let now = app.clock.now_ms();
    let over = journal.store().read(|conn| store::over(conn, now))?;
    if over.is_empty() {
        return Ok(Vec::new());
    }
    match store::try_lock(app)? {
        Some(_lock) => settle_locked(app),
        None => Ok(Vec::new()),
    }
}

/// [`settle`] for a caller that holds [`store::lock`]. Returns the requests and what became of
/// their decisions. One that cannot be handled now does not hold up the others.
pub(super) fn settle_locked(app: &App) -> CyResult<Vec<(String, Outcome)>> {
    let now = app.clock.now_ms();
    let over = app.journal()?.store().read(|conn| store::over(conn, now))?;
    if over.is_empty() {
        return Ok(Vec::new());
    }
    let me = super::usable(app);
    let mut trouble = None;
    let mut done = Vec::new();
    for row in &over {
        let Some(held) = &row.held else { continue };
        let outcome = match &me {
            Some(me) => finish(app, me, row, held, now),
            None => give_up(app, row),
        };
        match outcome {
            Ok(outcome) => done.push((row.id.clone(), outcome)),
            Err(e) => trouble = Some(e),
        }
    }
    trouble.map_or(Ok(done), Err)
}

/// Ends the hold of `row`: checks the decision once more, against the roster held now, and applies
/// it. Its deadline is not looked at again, because only an answer that came in time is held. One
/// that does not count any more is refused, and its request waits again.
fn finish(app: &App, me: &Me, row: &Stored, held: &Holding, now: i64) -> CyResult<Outcome> {
    let refuse_as = |refused: Refused| -> CyResult<Outcome> {
        let object = Object {
            what: What::Decision,
            signed: &held.signed,
            about: &row.id,
            grant: Some(&row.grant_id),
        };
        app.journal()?.store().write(|tx| {
            store::drop_held(tx, &row.id, None)?;
            refuse(tx, me, &object, &refused, now)
        })?;
        Ok(Outcome::Refused(refused))
    };
    let checked = row.open(&me.public()).and_then(|request| {
        let context = DecisionContext {
            box_name: &me.name,
            roster: &me.roster,
            request: &request,
            pending: true,
            now: held.at.min(request.expires_at - 1),
        };
        check_decision(&held.signed, &context)
    });
    let accepted = match checked {
        Ok(accepted) => accepted,
        Err(refusal) => return refuse_as(refusal.into()),
    };
    let ended = grant::Hold {
        decision: held.digest.clone(),
        // Whoever looks first, however late: it counts from the end of the hold.
        until: held.until.min(now),
    };
    match commit(app, row, accepted, Some(ended))? {
        Ok(applied) => Ok(applied),
        // Withdrawn or decided by somebody else since it was read.
        Err(refusal) => refuse_as(refusal.into()),
    }
}

/// Drops a held decision on a box that lost its roster: nobody can say any more whose it is. The
/// grant waits for whoever decides at this box.
fn give_up(app: &App, row: &Stored) -> CyResult<Outcome> {
    let refused = Refused {
        code: "roster",
        message: "this box holds no roster that counts any more".to_owned(),
    };
    app.journal()?.store().write(|tx| {
        store::drop_held(tx, &row.id, None)?;
        tx.audit(
            &Cause::new(PLUGIN),
            "approval.refused",
            &row.id,
            &json!({
                "kind": "decision", "request": row.id, "grant": row.grant_id,
                "reason": refused.code, "message": refused.message,
            }),
        )
    })?;
    Ok(Outcome::Refused(refused))
}

/// What a command about a decision did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Taken {
    /// The answer to this request was taken back, and it waits again.
    Undone(String),
    /// The denial of this request is held longer.
    HeldLonger(String),
    /// It was looked at and changed nothing.
    Nothing,
}

/// Checks a `decision.undo` or `decision.hold` and applies it. The caller holds [`store::lock`],
/// has settled what was over ([`settle_locked`]) and has taken the decisions of the same answer: so
/// a decision and its take-back in one answer leave the request waiting, and a take-back that is
/// too late finds the decision applied.
///
/// # Errors
///
/// A database error. A command that does not count is recorded for the hub like one that does.
pub(super) fn command(app: &App, me: &Me, signed: &Signed) -> CyResult<Taken> {
    let Checked::New(accepted) = checked(app, me, signed)? else {
        return Ok(Taken::Nothing);
    };
    let Some((about, digest)) = accepted.command.about_decision() else {
        return Ok(Taken::Nothing);
    };
    let (row, undone) = app.journal()?.store().read(|conn| {
        Ok((
            store::request(conn, about)?,
            store::was_undone(conn, about, digest)?,
        ))
    })?;
    let Some(row) = row else {
        let refused = Refused {
            code: Refusal::Request.code(),
            message: "this box has no such request".to_owned(),
        };
        refuse_command(app, me, signed, &accepted.command.id, &refused)?;
        return Ok(Taken::Nothing);
    };
    let checked = row.open(&me.public()).and_then(|request| {
        let held = row.held.as_ref().map(Holding::opened).transpose()?;
        check_decision_command(&accepted, &me.roster, &request, held.as_ref())
    });
    if let Err(refusal) = checked {
        let refused = match refusal {
            Refusal::Digest => nothing_held(),
            other => other.into(),
        };
        return changed_nothing(app, &row, &accepted, Some(&refused));
    }
    if undone {
        return changed_nothing(app, &row, &accepted, Some(&nothing_held()));
    }
    if row.state != "pending" {
        let counted = row.decision.as_ref().and_then(|d| d.body_bytes().ok());
        let too_late = counted.is_some_and(|b| cylinder_approval::digest(&b) == digest);
        let refused = (!too_late).then(nothing_held);
        return changed_nothing(app, &row, &accepted, refused.as_ref());
    }
    match (
        accepted.command.command,
        &row.held,
        accepted.command.hold_ms,
    ) {
        (CommandKind::DecisionHold, Some(held), Some(ms)) => {
            hold_longer(app, &row, held, ms, &accepted)
        }
        (CommandKind::DecisionUndo, ..) => undo(app, &row, digest, &accepted),
        _ => changed_nothing(app, &row, &accepted, Some(&nothing_held())),
    }
}

fn nothing_held() -> Refused {
    Refused {
        code: "not_held",
        message: "this box holds no such answer".to_owned(),
    }
}

/// Remembers a command that changed nothing: it was refused, or the answer it is about was final.
fn changed_nothing(
    app: &App,
    row: &Stored,
    accepted: &AcceptedCommand,
    refused: Option<&Refused>,
) -> CyResult<Taken> {
    let now = app.clock.now_ms();
    let id = &accepted.command.id;
    let (state, code) = refused.map_or(("expired", "expired"), |r| ("refused", r.code));
    let message = refused.map(|r| r.message.as_str());
    app.journal()?.store().write(|tx| {
        store::conclude(tx, accepted, (state, message), None, now)?;
        tx.audit(
            &Cause::new(PLUGIN),
            "approval.refused",
            id,
            &json!({
                "kind": "command",
                "command": id,
                "request": row.id,
                "grant": row.grant_id,
                "reason": code,
                "message": message.unwrap_or("the answer was final already"),
                "device": accepted.device,
            }),
        )
    })?;
    Ok(Taken::Nothing)
}

/// Moves the end of a held denial, never forward.
fn hold_longer(
    app: &App,
    row: &Stored,
    held: &Holding,
    ms: i64,
    accepted: &AcceptedCommand,
) -> CyResult<Taken> {
    let until = held.until.max(held.at.saturating_add(ms));
    let now = app.clock.now_ms();
    app.journal()?.store().write(|tx| {
        store::hold_until(tx, &row.id, until)?;
        store::conclude(tx, accepted, ("applied", None), None, now)
    })?;
    Ok(Taken::HeldLonger(row.id.clone()))
}

/// Takes the decision `digest` back. It may not have come yet, when whoever carries the hub's
/// answers left it out. Then it is taken back before it arrives, and never counts.
fn undo(app: &App, row: &Stored, digest: &str, accepted: &AcceptedCommand) -> CyResult<Taken> {
    let undone = Undone {
        decision: digest.to_owned(),
        device: accepted.device.clone(),
        at: app.clock.now_ms(),
    };
    let verb = row
        .held
        .as_ref()
        .and_then(|h| Some(h.decision().ok()?.decision));
    app.journal()?.store().write(|tx| {
        store::drop_held(tx, &row.id, Some(&undone))?;
        store::conclude(tx, accepted, ("applied", None), Some(digest), undone.at)?;
        tx.audit(
            &Cause::new(PLUGIN),
            "approval.undone",
            &row.grant_id,
            &json!({
                "request": row.id,
                "grant": row.grant_id,
                "device": undone.device,
                "decided_by": "device",
                "decision": digest,
                "verb": verb,
                "command": accepted.command.signed(),
            }),
        )
    })?;
    Ok(Taken::Undone(row.id.clone()))
}
