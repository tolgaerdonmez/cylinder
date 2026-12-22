//! The approval operations of `cy-priv`: what jobs may do about grants they asked for, the two
//! halves of a sync with the hub, and turning remote approvals on.
//!
//! `cy-priv` never opens a connection to the hub and never waits for one. It signs what the
//! unprivileged `cy` carries ([`super::carry`]) and checks everything that comes back.

use cylinder_approval::{PublicKey, Signed, accept_roster, b64_decode};
use serde_json::{Value, json};

use super::request::WaitOn;
use super::server;
use crate::app::App;
use crate::approval::{self, Scope, owner, refusal_error, store, sync};
use crate::grant::{self, Caller, Grant};
use crate::output::{CyError, CyResult, EXIT_USAGE, Report};

/// What a box answers to say that agents on it cannot act as cylinder.
pub const SEPARATED: &str = "cylinder-user";

/// Checks that grant `id` was asked for by the job that holds `parent`. A grant that does not
/// exist gets the same answer, so a job learns nothing about anyone else's.
///
/// # Errors
///
/// `priv.lease`, or a database error.
pub fn asked_by(app: &App, id: &str, parent: &Grant) -> CyResult<()> {
    match grant::get(&*app.journal()?, id) {
        Ok(child) if child.request.parent.as_deref() == Some(&parent.id) => Ok(()),
        Err(e) if e.code != "grant.not_found" => Err(e),
        _ => Err(CyError::new(
            "priv.lease",
            format!("grant `{id}` was not asked for by the job that holds this lease"),
        )),
    }
}

/// A job's request for a grant of its own; `parent` is the grant whose lease it presented.
///
/// # Errors
///
/// `grant.inactive` or `grant.expired` when the parent is over; else always
/// `grant.request.unavailable`: what a job may ask for is not settled yet.
pub fn request(app: &App, parent: &Grant) -> CyResult<Report> {
    grant::live(&*app.journal()?, parent, app.clock.now_ms())?;
    Err(CyError::new(
        "grant.request.unavailable",
        "a job cannot ask for more access on this box yet",
    )
    .hint("say in your result what you need and why; an orchestrator can request it"))
}

/// Whose view of the box the caller may carry to the hub.
///
/// # Errors
///
/// `priv.role` for a caller who is neither an orchestrator nor the syncer, `priv.lease` for a
/// wrong lease, and `priv.job_sync` for a job: a hub answers with the decisions of the whole box.
pub fn scope(app: &App, caller: &Caller, op: &str, job: Option<(&str, &str)>) -> CyResult<Scope> {
    if let Some((parent, lease)) = job {
        server::leased(app, parent, lease)?;
        return Err(CyError::new(
            "priv.job_sync",
            "a job does not talk to the hub; the box fetches its answers",
        ));
    }
    if !app.config.privileged.is_syncer(caller.user.as_deref()) {
        server::orchestrator(app, caller, op)?;
    }
    Ok(Scope::All)
}

/// A signed sync body with the hub's addresses, or `null` when there is nothing to call for.
///
/// # Errors
///
/// A roster or key that does not count, or a database error.
pub fn sync_out(app: &App, scope: &Scope, wait: Option<&WaitOn>, retry: bool) -> CyResult<Value> {
    if !approval::enabled(app)? {
        return Ok(Value::Null);
    }
    if retry {
        sync::retry_hub(app)?;
    }
    let out = approval::sync_out(app, scope, wait.map(|w| (w.request.as_str(), w.seconds)))?;
    serde_json::to_value(out).map_err(CyError::internal)
}

/// Takes the hub's answer to `sent`; without one the hub is left alone for a while.
///
/// # Errors
///
/// `sent` is not this box's, the answer is not one, or a database error.
pub async fn sync_in(app: &App, sent: &Signed, answer: Option<&str>) -> CyResult<Report> {
    let Some(answer) = answer else {
        sync::hub_failed(app)?;
        return Ok(Report::ok(json!({ "reached": false }), ""));
    };
    let answer = b64_decode(answer).map_err(|_| {
        CyError::new("priv.bad_request", "`answer` is not base64url").exit(EXIT_USAGE)
    })?;
    let done = approval::sync_in(app, sent, &answer).await;
    if done
        .as_ref()
        .is_err_and(|e| e.code == "approval.hub_answer")
    {
        sync::hub_failed(app)?;
    }
    Ok(Report::ok(
        serde_json::to_value(done?).map_err(CyError::internal)?,
        "",
    ))
}

/// The owner-signed action `approvals`: makes this box's approval key if there is none, stores
/// `roster`, and answers with the public key and whether agents here are kept apart from
/// cylinder. The roster has to be signed by the owner key in the root-owned config, whatever the
/// request around it says, and has to name this box with this key.
///
/// # Errors
///
/// `approval.refused` for a roster that does not count, or a file or database error; nothing is
/// stored then but the key.
pub fn enable(app: &App, box_name: &str, roster: Option<&Signed>) -> CyResult<Report> {
    let key = PublicKey::Ed25519(store::ensure_key(app)?.verifying_key());
    if let Some(signed) = roster {
        let new =
            accept_roster(signed, &store::trusted_owner(app)?, None).map_err(refusal_error)?;
        if new
            .box_with_key(&key.to_string())
            .is_none_or(|b| b.name != box_name)
        {
            return Err(CyError::new(
                "approval.box",
                format!("the roster does not list box `{box_name}` with this box's key"),
            ));
        }
        // The same roster again is fine: the owner's machine may not have heard the first answer.
        if store::roster(app)?.is_none_or(|held| held.signed() != signed) {
            store::install_roster(app, signed)?;
        }
    }
    let version = store::roster(app)?.map(|r| r.version);
    Ok(Report::ok(
        json!({
            "box": box_name,
            "key": key,
            "kind": owner::this_kind(),
            "separation": app.is_privileged().then_some(SEPARATED),
            "roster_version": version,
        }),
        match version {
            Some(v) => format!("box `{box_name}` holds roster version {v}"),
            None => format!("box `{box_name}` has an approval key and no roster"),
        },
    ))
}
