//! Takes decisions and commands: the place where a device's answer counts.
//!
//! Everything here treats what it is given as a stranger's. A decision is checked against the
//! roster and the request this box stored, and only then applied; the grant, its request and the
//! audit record with the signed decision change in one transaction, which fails when the request
//! was closed meanwhile. The caller holds [`store::lock`], so neither the roster nor another
//! decision can come between the check and the change.
//!
//! What is refused changes nothing, is audited once as `approval.refused`, and is reported to the
//! hub.

use cylinder_approval::sync::CommandState;
use cylinder_approval::{
    AcceptedDecision, CommandContext, DecisionContext, PublicKey, Refusal, Signed, SignedBy, Verb,
    check_command, check_decision,
};
use cylinder_core::{Cause, Tx};
use rusqlite::{OptionalExtension as _, params};
use serde_json::json;

use super::request::clean;
use super::store::{self, Me};
use super::{DEVICE_FACTOR, OWNER_KEY_FACTOR, PLUGIN};
use crate::app::App;
use crate::fsutil;
use crate::grant::{self, DecidedBy, Denial, Ending, State, approve};
use crate::host::Host;
use crate::output::{CyError, CyResult};

/// Why something was refused: a stable code and a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// [`Refusal::code`], or `grant` for a command about a grant this box does not have.
    pub code: &'static str,
    /// For people.
    pub message: String,
}

impl From<Refusal> for Refused {
    fn from(refusal: Refusal) -> Self {
        Self {
            code: refusal.code(),
            message: refusal.to_string(),
        }
    }
}

/// What became of a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It counted.
    Applied {
        /// The grant.
        grant: String,
        /// Yes or no.
        verb: Verb,
    },
    /// This very decision was applied before.
    Known,
    /// It did not count.
    Refused(Refused),
}

/// What kind of object was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    Decision,
    Command,
    Roster,
}

impl What {
    fn as_str(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Command => "command",
            Self::Roster => "roster",
        }
    }
}

/// An object that was refused.
#[derive(Debug, Clone, Copy)]
pub(super) struct Object<'a> {
    pub what: What,
    pub signed: &'a Signed,
    /// The request or command it is about.
    pub about: &'a str,
    /// Its grant, if known.
    pub grant: Option<&'a str>,
}

/// Text of someone unknown, for an audit record.
fn quoted(text: &str) -> String {
    clean(text).chars().take(80).collect()
}

/// Records a refusal: one audit record and one row per refused object, however often the hub
/// hands it over.
pub(super) fn refuse(
    tx: &Tx<'_>,
    me: &Me,
    object: &Object<'_>,
    refused: &Refused,
    now: i64,
) -> cylinder_core::Result<()> {
    store::create_tables(tx)?;
    let Object {
        what,
        signed,
        about,
        grant,
    } = *object;
    let subject = quoted(about);
    let digest = store::object_digest(signed);
    // Whose key it claims to be: a roster device, or an unknown one by its fingerprint.
    let device = me.roster.signer(&signed.key).map(|(d, _)| d);
    let key = PublicKey::parse(&signed.key)
        .map_or_else(|_| "unreadable".to_owned(), |key| key.fingerprint());
    let new = tx.conn().execute(
        "INSERT OR IGNORE INTO approval_refusals (digest, kind, subject, code, message, device, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            digest,
            what.as_str(),
            subject,
            refused.code,
            refused.message,
            device.map(|d| &d.id),
            now
        ],
    )?;
    if new == 0 {
        tx.conn().execute(
            "UPDATE approval_refusals SET sent = 0 WHERE digest = ?1",
            [&digest],
        )?;
    } else {
        tx.audit(
            &Cause::new(PLUGIN),
            "approval.refused",
            &subject,
            &json!({
                "kind": what.as_str(),
                "request": (what == What::Decision).then_some(&subject),
                "command": (what == What::Command).then_some(&subject),
                "grant": grant,
                "reason": refused.code,
                "message": refused.message,
                "device": device.map(|d| &d.id),
                "key_fingerprint": key,
            }),
        )?;
    }
    if what == What::Decision {
        tx.conn().execute(
            "UPDATE approval_requests SET resolution_sent = 0 WHERE id = ?1",
            [&subject],
        )?;
    }
    Ok(())
}

/// Checks a signed decision and applies it. `about` is the request it is said to be for; the
/// signed body has to name the same one.
///
/// The caller holds [`store::lock`].
///
/// # Errors
///
/// A database or file error. A decision that does not count is an [`Outcome::Refused`].
pub(super) fn decision(app: &App, me: &Me, about: &str, signed: &Signed) -> CyResult<Outcome> {
    let journal = app.journal()?;
    let now = app.clock.now_ms();
    let row = journal.store().read(|conn| {
        if store::has_tables(conn)? {
            Ok(store::request(conn, about)?)
        } else {
            Ok(None)
        }
    })?;
    let refuse_as = |refused: Refused| -> CyResult<Outcome> {
        let object = Object {
            what: What::Decision,
            signed,
            about,
            grant: row.as_ref().map(|r| r.grant_id.as_str()),
        };
        journal
            .store()
            .write(|tx| refuse(tx, me, &object, &refused, now))?;
        Ok(Outcome::Refused(refused))
    };
    let Some(row) = &row else {
        return refuse_as(Refused {
            code: Refusal::Request.code(),
            message: "this box has no such request".to_owned(),
        });
    };
    if row.decision.as_ref() == Some(signed) {
        // The hub did not hear the result: say it again.
        journal.store().write(|tx| {
            tx.conn().execute(
                "UPDATE approval_requests SET resolution_sent = 0 WHERE id = ?1",
                [&row.id],
            )?;
            Ok(())
        })?;
        return Ok(Outcome::Known);
    }
    let request = match row.open(&me.public()) {
        Ok(request) => request,
        Err(refusal) => return refuse_as(refusal.into()),
    };
    let context = DecisionContext {
        box_name: &me.name,
        roster: &me.roster,
        request: &request,
        pending: row.state == "pending",
        now,
    };
    let accepted = match check_decision(signed, &context) {
        Ok(accepted) => accepted,
        Err(refusal) => return refuse_as(refusal.into()),
    };
    let verb = accepted.decision.decision;
    match commit(app, &row.id, &row.grant_id, accepted) {
        Ok(()) => Ok(Outcome::Applied {
            grant: row.grant_id.clone(),
            verb,
        }),
        // The grant was decided or ran out of time since the check.
        Err(e) if e.code == "approval.not_pending" => refuse_as(Refusal::Decided.into()),
        Err(e) if e.code == "approval.expired" => refuse_as(Refusal::Expired.into()),
        Err(e) => Err(e),
    }
}

/// Moves the grant. Closing the request happens in the same transaction, in
/// [`super::on_resolution`].
fn commit(app: &App, request: &str, grant: &str, accepted: AcceptedDecision) -> CyResult<()> {
    let AcceptedDecision { decision, by } = accepted;
    let (factor, decided_by, device) = match by {
        SignedBy::Device { id, .. } => (DEVICE_FACTOR, DecidedBy::Device, Some(id)),
        SignedBy::OwnerKey => (OWNER_KEY_FACTOR, DecidedBy::OwnerKey, None),
    };
    let audit = json!({ "request": request, "decision": decision.signed() });
    match decision.decision {
        Verb::Approve => approve::apply_factor(
            app,
            grant,
            approve::Applied {
                factor: factor.to_owned(),
                decided_by,
                device,
                max_ttl_ms: decision.max_ttl_ms(),
                note: decision.note.clone(),
                audit,
            },
        ),
        Verb::Deny => grant::deny_with(
            app,
            grant,
            Denial {
                by: decided_by,
                device,
                note: decision.note.clone(),
                audit,
            },
        ),
    }
    .map(|_| ())
}

/// [`decision`] for a decision made on this machine, under the lock.
///
/// # Errors
///
/// `approval.refused` when it does not count, or as [`decision`].
pub fn decide(app: &App, request: &str, signed: &Signed) -> CyResult<()> {
    let _lock = store::lock(app)?;
    let me = Me::load(app)?.ok_or_else(|| {
        CyError::new("approval.off", "this box has no roster").hint("run `cy approvals init`")
    })?;
    match decision(app, &me, request, signed)? {
        Outcome::Applied { .. } | Outcome::Known => Ok(()),
        Outcome::Refused(r) if r.code == "decided" => {
            Err(CyError::new("approval.not_pending", r.message))
        }
        Outcome::Refused(r) if r.code == "expired" => Err(CyError::new(
            "approval.expired",
            "the request was not approved in time",
        )
        .hint("request it again")),
        Outcome::Refused(r) => Err(CyError::new("approval.refused", r.message)),
    }
}

/// The id a command gives itself, before anything about it was checked: only to say which one
/// was refused.
fn claimed_id(signed: &Signed) -> String {
    signed
        .body_bytes()
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|body| Some(body.get("id")?.as_str()?.to_owned()))
        .unwrap_or_default()
}

/// Checks a signed command and applies it: ends the grant and every grant made from it. Returns
/// `None` when it could not be finished now; the hub then hands it over again.
///
/// Ending only takes access away and can be repeated, so a crash between ending and remembering
/// the command does no harm: the command comes again and finds the grant over.
///
/// The caller holds the command lock.
///
/// # Errors
///
/// A database error or a host that does not start. A command that does not count is a
/// [`CommandState`].
pub(super) async fn command(app: &App, me: &Me, signed: &Signed) -> CyResult<Option<CommandState>> {
    let journal = app.journal()?;
    let now = app.clock.now_ms();
    let context = CommandContext {
        box_name: &me.name,
        roster: &me.roster,
        now,
    };
    let known = |id: &str| -> cylinder_core::Result<bool> {
        journal.store().read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM approval_commands WHERE id = ?1",
                    [id],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false))
        })
    };
    let refuse_as = |id: &str, refused: Refused| -> CyResult<_> {
        let state = if refused.code == "expired" {
            CommandState::Expired
        } else {
            CommandState::Refused
        };
        let object = Object {
            what: What::Command,
            signed,
            about: id,
            grant: None,
        };
        journal
            .store()
            .write(|tx| refuse(tx, me, &object, &refused, now))?;
        Ok(Some(state))
    };
    let mut lookup = Ok(false);
    let checked = check_command(signed, &context, |id| {
        lookup = known(id);
        // Not knowing counts as handled: nothing is applied then.
        !matches!(lookup, Ok(false))
    });
    lookup?;
    let accepted = match checked {
        Ok(accepted) => accepted,
        Err(Refusal::Replayed) => {
            // Handled before: tell the hub the result again.
            journal.store().write(|tx| {
                tx.conn().execute(
                    "UPDATE approval_commands SET sent = 0 WHERE id = ?1",
                    [claimed_id(signed)],
                )?;
                Ok(())
            })?;
            return Ok(Some(CommandState::AlreadyEnded));
        }
        Err(refusal) => return refuse_as(&claimed_id(signed), refusal.into()),
    };
    let grant = accepted.command.grant.clone();
    let id = accepted.command.id.clone();
    if let Err(e) = grant::get(&journal, &grant) {
        if e.code != "grant.not_found" {
            return Err(e);
        }
        return refuse_as(
            &id,
            Refused {
                code: "grant",
                message: "this box has no such grant".to_owned(),
            },
        );
    }
    let Some(ended) = end_family(app, &grant, &accepted.device, signed).await? else {
        return Ok(None);
    };
    let state = if ended {
        CommandState::Applied
    } else {
        CommandState::AlreadyEnded
    };
    let name = serde_json::to_value(state).map_err(CyError::internal)?;
    journal.store().write(|tx| {
        tx.conn().execute(
            "INSERT OR IGNORE INTO approval_commands (id, body, sig, key, state, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                accepted.command.bytes(),
                signed.sig,
                signed.key,
                name.as_str(),
                now
            ],
        )?;
        Ok(())
    })?;
    Ok(Some(state))
}

/// Ends `grant` and every grant made from it, the parent first so that it can make no new one.
/// `Some(true)` when anything was live, `None` when something could not be ended now.
async fn end_family(
    app: &App,
    grant: &str,
    device: &str,
    signed: &Signed,
) -> CyResult<Option<bool>> {
    let host = Host::start(app).await?;
    let mut queue = vec![grant.to_owned()];
    let mut seen = Vec::new();
    let mut ended = false;
    let mut complete = true;
    while let Some(id) = queue.pop() {
        if seen.contains(&id) {
            continue;
        }
        let ending = Ending {
            reason: if id == grant {
                "ended by the owner from a device"
            } else {
                "its parent grant was ended by the owner from a device"
            },
            by: DecidedBy::Device,
            device: Some(device),
            audit: json!({ "command": signed }),
        };
        match grant::end_with(app, &host, &id, &ending).await {
            Ok(report) => ended |= report.json["ended"] == true,
            Err(e) => {
                crate::output::errln(&format!("cy: grant {id} is not ended yet: {}", e.message));
                complete = false;
            }
        }
        let children = grant::list(&*host.journal()?)?
            .into_iter()
            .filter(|g| g.request.parent.as_deref() == Some(id.as_str()))
            .filter(|g| matches!(g.state, State::Pending | State::Approved | State::Active));
        queue.extend(children.map(|g| g.id));
        seen.push(id);
    }
    host.stop().await;
    Ok(complete.then_some(ended))
}

/// One process at a time applies commands; `None` while another one does. Ending a grant may talk
/// to GitHub, so this is not [`store::lock`]: a decision must not wait for it.
pub(super) fn command_lock(app: &App) -> CyResult<Option<std::fs::File>> {
    fsutil::try_lock(&app.state_dir.join("approval-commands.lock")).map_err(CyError::internal)
}
