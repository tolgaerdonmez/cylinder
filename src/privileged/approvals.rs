//! The approval operations of `cy-priv`: what jobs may do about grants they asked for, the two
//! halves of a sync with the hub, and turning remote approvals on.
//!
//! `cy-priv` never opens a connection to the hub and never waits for one. It signs what the
//! unprivileged `cy` carries ([`super::carry`]) and checks everything that comes back.

use cylinder_approval::sync::{SyncBody, SyncScope};
use cylinder_approval::{PublicKey, Signed, accept_roster, b64_decode};
use serde_json::{Value, json};

use super::request::WaitOn;
use super::server;
use crate::app::App;
use crate::approval::{self, Scope, owner, refusal_error, store, sync};
use crate::github::Mode;
use crate::grant::{self, Caller, Grant, NewGrant, Via};
use crate::kernel::Requester;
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

/// A job's request for a grant of its own. `parent` is the grant whose lease it presented: that,
/// the job's name and what the box saw of the caller come from here, never from what the job
/// says. The limits of a child grant are checked and refusals audited where every request is made.
///
/// # Errors
///
/// As [`grant::request`].
pub async fn request(app: &App, caller: &Caller, parent: Grant, asked: Asked) -> CyResult<Report> {
    let new = NewGrant {
        subject: parent.subject,
        profile: asked.profile,
        repos: asked.repos,
        // Left out, it is the harness the job runs under.
        harness: asked.harness.or(Some(parent.request.harness)),
        mode: asked.mode,
        max_ttl: asked.max_ttl,
        what: asked.what,
        why: asked.why,
        command: asked.command,
        requester: Some((Requester::Job, Some(parent.id))),
        caller: Some(Caller {
            via: Via::Lease,
            ..caller.clone()
        }),
    };
    grant::request(app, new).await
}

/// What a job may say about the grant it wants.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The profile.
    pub profile: String,
    /// `owner/name` repositories.
    pub repos: Vec<String>,
    /// The agent harness.
    pub harness: Option<String>,
    /// A maximum lifetime such as `3d`.
    pub max_ttl: Option<String>,
    /// `user` or `app-bot`.
    pub mode: Option<Mode>,
    /// What it wants to do.
    pub what: Option<String>,
    /// Why it needs the access.
    pub why: Option<String>,
    /// The command it says it needs the access for; empty when it names none.
    pub command: Vec<String>,
}

/// Whose view of the box the caller may carry to the hub: a job its own requests, orchestrators
/// and the syncer everything.
///
/// # Errors
///
/// `priv.role` for a caller who is neither an orchestrator nor the syncer and names no job,
/// `priv.lease` for a wrong lease, or a job that is over.
pub fn scope(app: &App, caller: &Caller, op: &str, job: Option<(&str, &str)>) -> CyResult<Scope> {
    if let Some((parent, lease)) = job {
        let grant = server::leased(app, parent, lease)?;
        grant::live(&*app.journal()?, &grant, app.clock.now_ms())?;
        return Ok(Scope::Job(grant.id));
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
    // Only for those who speak for the whole box: the hub's absence is everyone's.
    if retry && *scope == Scope::All {
        sync::retry_hub(app)?;
    }
    let out = approval::sync_out(app, scope, wait.map(|w| (w.request.as_str(), w.seconds)))?;
    serde_json::to_value(out).map_err(CyError::internal)
}

/// Takes the hub's answer to `sent`; without one the hub is left alone for a while. Whoever
/// carried it can only have changed what is checked here, but a job's word about the hub is not
/// taken for the whole box, and it hears only about its own grants.
///
/// # Errors
///
/// `sent` is not this box's, the answer is not one, or a database error.
pub async fn sync_in(
    app: &App,
    scope: &Scope,
    sent: &Signed,
    answer: Option<&str>,
) -> CyResult<Report> {
    let hub_failed = || match scope {
        Scope::All => sync::hub_failed(app),
        Scope::Job(_) => Ok(()),
    };
    if matches!(scope, Scope::Job(_)) {
        // Another body of this box would let a job say that the hub has records it never got.
        let key = store::ensure_key(app)?.verifying_key();
        let body = sent
            .open::<SyncBody>(&PublicKey::Ed25519(key))
            .map_err(refusal_error)?;
        if body.scope != Some(SyncScope::Requests) {
            return Err(CyError::new(
                "approval.scope",
                "a job can hand in only the answer to its own sync",
            ));
        }
    }
    let Some(answer) = answer else {
        hub_failed()?;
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
        hub_failed()?;
    }
    let mut done = done?;
    if let Scope::Job(job) = scope {
        let journal = app.journal()?;
        let own = |id: &String| {
            grant::get(&journal, id).is_ok_and(|g| g.request.parent.as_ref() == Some(job))
        };
        done.approved.retain(own);
        done.denied.retain(own);
    }
    Ok(Report::ok(
        serde_json::to_value(done).map_err(CyError::internal)?,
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
