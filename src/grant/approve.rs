//! Approvals (P-8, P-9). `word` is the orchestrator's level: it approves in its own name, with a
//! reason that is recorded and shown. `strong` is the owner's, and needs an owner
//! factor: the owner's presence at a macOS prompt (Touch ID or the account password) on a Mac
//! whose Keychain root holds the owner key, else the owner's passphrase read from `/dev/tty`. The
//! factor decides a `word` request too; the first decision wins.
//!
//! No reason ever approves `strong`, and nothing claims that the owner agreed when he did not:
//! what an orchestrator approves is recorded as decided by `orchestrator`.

use std::fmt::Write as _;
use std::io::{BufRead as _, Write as _};

use rusqlite::params;
use serde_json::{Value, json};

use super::{
    Choice, DecidedBy, Hold, Scope, State, audit_decision, clean_note, decide_pending, get,
    not_held, not_pending, object, partial, reason_missing, result, scope, summary,
};
use crate::app::App;
use crate::kernel::{Approval, FactorRecord, Kernel, Requester, Verdict};
use crate::output::{CyError, CyResult, EXIT_PENDING, Outcome, Report};
use crate::presence::{PresenceError, reason_text};
use crate::redact::Secret;

/// The factor recorded for a passphrase typed at a terminal.
pub const PASSPHRASE_FACTOR: &str = "tty-passphrase";
/// The factor recorded for the owner's presence at a macOS prompt.
pub const PRESENCE_FACTOR: &str = "macos-presence";

/// What the approver brings.
pub enum Evidence {
    /// Why an orchestrator approves it in its own name.
    Reason(String),
    /// A verified owner factor.
    Factor(FactorRecord),
}

/// The terminal of whoever runs this, unless `CYLINDER_NO_TTY` forbids it. `cy-priv` reads no
/// environment; it only ever finds the owner's terminal or none.
#[must_use]
pub fn terminal() -> Option<std::fs::File> {
    if crate::privileged::active().is_none() && std::env::var_os("CYLINDER_NO_TTY").is_some() {
        return None;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()
}

/// Reads a passphrase from the controlling terminal with echo off. `None` when there is no
/// terminal (or `CYLINDER_NO_TTY` is set, which only ever makes `cy` stricter).
///
/// # Errors
///
/// A terminal error after the terminal was opened.
pub fn read_tty_passphrase(prompt: &str) -> CyResult<Option<Secret>> {
    let Some(tty) = terminal() else {
        return Ok(None);
    };
    let Ok(saved) = rustix::termios::tcgetattr(&tty) else {
        return Ok(None);
    };
    let mut quiet = saved.clone();
    quiet.local_modes.remove(rustix::termios::LocalModes::ECHO);
    rustix::termios::tcsetattr(&tty, rustix::termios::OptionalActions::Flush, &quiet)
        .map_err(CyError::internal)?;
    let mut writer = &tty;
    let _ = write!(writer, "{prompt}");
    let _ = writer.flush();
    let mut line = String::new();
    let read = std::io::BufReader::new(&tty).read_line(&mut line);
    let _ = rustix::termios::tcsetattr(&tty, rustix::termios::OptionalActions::Flush, &saved);
    let _ = writeln!(writer);
    read.map_err(CyError::internal)?;
    let value = Secret::new(line.trim_end_matches(['\n', '\r']).to_owned());
    line.clear();
    Ok(Some(value))
}

/// Verifies `passphrase` against the root store's hash (see [`crate::tries`]) and returns the
/// factor record.
///
/// # Errors
///
/// `approval.wrong_passphrase`, or a refused or missing hash file.
pub fn passphrase_factor(app: &App, passphrase: &Secret) -> CyResult<FactorRecord> {
    if crate::tries::passphrase_matches(app, passphrase)? {
        Ok(FactorRecord {
            factor: PASSPHRASE_FACTOR.to_owned(),
            verified_at: app.clock.now_ms(),
        })
    } else {
        Err(CyError::new(
            "approval.wrong_passphrase",
            "the passphrase is wrong",
        ))
    }
}

/// What asking the owner for a `strong` factor gave.
pub enum OwnerAnswer {
    /// The verified factor.
    Factor(FactorRecord),
    /// A passphrase box with no terminal to read it from.
    NoTerminal,
    /// A presence box where no prompt could be shown, and why.
    NoPresence(String),
}

impl OwnerAnswer {
    /// What the owner must do, for a pending report: `passphrase` is the passphrase box's text.
    #[must_use]
    pub fn hint(&self, passphrase: &str) -> String {
        match self {
            Self::NoPresence(why) => format!(
                "it needs the owner at this Mac to confirm with Touch ID or the account password \
                 ({why})"
            ),
            _ => passphrase.to_owned(),
        }
    }
}

/// Whether this box confirms owner-only actions with the owner's presence: its Keychain root
/// holds the owner signing key. `cy-priv` and every other box use the passphrase.
///
/// # Errors
///
/// A malformed Keychain marker.
pub fn uses_presence(app: &App) -> CyResult<bool> {
    if app.is_privileged() {
        return Ok(false);
    }
    crate::secrets::root::owner_in_keychain(&app.state_dir).map_err(crate::boxes::secret_error)
}

/// Asks the owner for a `strong` factor: the presence prompt with `reason` on a presence box,
/// else the passphrase at the terminal.
///
/// # Errors
///
/// A wrong passphrase, the owner declined the prompt (`approval.not_confirmed`), or a
/// terminal or marker error.
pub fn owner_factor(app: &App, reason: &str) -> CyResult<OwnerAnswer> {
    if uses_presence(app)? {
        return match app.presence.confirm(reason) {
            Ok(()) => Ok(OwnerAnswer::Factor(FactorRecord {
                factor: PRESENCE_FACTOR.to_owned(),
                verified_at: app.clock.now_ms(),
            })),
            Err(PresenceError::Declined(why)) => Err(CyError::new(
                "approval.not_confirmed",
                format!("the owner did not confirm ({why})"),
            )),
            Err(PresenceError::Unavailable(why)) => Ok(OwnerAnswer::NoPresence(why)),
        };
    }
    match read_tty_passphrase(&format!("{reason}\ncylinder owner passphrase: "))? {
        Some(passphrase) => passphrase_factor(app, &passphrase).map(OwnerAnswer::Factor),
        None => Ok(OwnerAnswer::NoTerminal),
    }
}

/// What an approval with `scope` covers, to follow the grant's id.
#[must_use]
pub fn covers(scope: Option<Scope>) -> &'static str {
    match scope {
        Some(Scope::Once) => " for one run",
        Some(Scope::Job) => " until the job ends",
        None => "",
    }
}

/// What the prompt for a decision about a grant says: cylinder's summary, then the requester's
/// words, marked as such.
fn decision_reason(verb: &str, g: &super::Grant, choice: &Choice) -> String {
    let part = choice.only.as_ref().map_or_else(String::new, |only| {
        format!(
            " only in part: allow {}; refuse {}; it was asked for as",
            reason_text(&only.join(", "), 400),
            reason_text(&partial::left_out(g, only).join(", "), 400)
        )
    });
    let mut reason = format!(
        "{verb} grant {}{}{part}: {}",
        g.id,
        covers(choice.scope),
        reason_text(&g.summary, 300)
    );
    for o in &g.plugins {
        let allowed = choice
            .only
            .as_ref()
            .is_none_or(|only| only.contains(&o.capability));
        if allowed && g.request.capabilities.contains(&o.capability) {
            let _ = write!(reason, "; {}", reason_text(&o.words, 200));
        }
    }
    if let Some(command) = &g.command {
        let _ = write!(
            reason,
            "; requester names the command: {}",
            reason_text(&scope::shell(command), 200)
        );
    }
    if let Some(explanation) = &g.explanation {
        let _ = write!(reason, "; {explanation}");
    }
    reason
}

/// The owner key and the open request of `g`, when this machine can sign a decision about it: its
/// Keychain root holds the owner key and the grant has a request. The owner is asked first.
fn signed_here(
    app: &App,
    g: &super::Grant,
    verb: &str,
    choice: &Choice,
) -> CyResult<Option<SignHere>> {
    if g.state != State::Pending || !uses_presence(app)? {
        return Ok(None);
    }
    let Some(request) = crate::approval::open_request(app, &g.id)? else {
        return Ok(None);
    };
    // Read the key first: no prompt for something that cannot be signed.
    let key = crate::secrets::root::owner_signing_key(&app.state_dir)
        .map_err(crate::boxes::secret_error)?;
    match app.presence.confirm(&decision_reason(verb, g, choice)) {
        Ok(()) => Ok(Some(SignHere::Yes(Box::new(key), request))),
        Err(PresenceError::Declined(why)) => Err(CyError::new(
            "approval.not_confirmed",
            format!("the owner did not confirm ({why})"),
        )),
        Err(PresenceError::Unavailable(why)) => Ok(Some(SignHere::NoPresence(why))),
    }
}

enum SignHere {
    /// The owner confirmed: sign a decision about this request.
    Yes(Box<ed25519_dalek::SigningKey>, String),
    /// No prompt could be shown, and why.
    NoPresence(String),
}

/// `cy deny <id>`: on a machine that holds the owner key, a decision signed after the owner
/// confirmed it; elsewhere, or where no prompt can be shown, the orchestrator's denial with `note`
/// as its reason.
///
/// # Errors
///
/// `approval.job` when a job denies, `approval.reason_missing`, a grant that is not pending, a
/// note that is too long, or the owner declined the prompt.
pub fn deny_here(app: &App, id: &str, note: Option<&str>) -> CyResult<Report> {
    if super::requester_from_env().0 == Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot deny grants"));
    }
    super::sweep(app)?;
    let note = clean_note(note)?;
    let g = get(&*app.journal()?, id)?;
    not_held(app, id)?;
    let Some(SignHere::Yes(key, request)) = signed_here(app, &g, "deny", &Choice::default())?
    else {
        return super::deny(app, id, DecidedBy::Orchestrator, note.as_deref());
    };
    crate::approval::owner::decide(
        app,
        &key,
        &request,
        cylinder_approval::Verb::Deny,
        &Choice::default(),
        note.as_deref(),
    )?;
    let mut report = result(app, &get(&*app.journal()?, id)?);
    report.outcome = Outcome::Ok;
    Ok(report)
}

/// `cy approve <id>` without a reason: the owner decides. On a machine that holds the owner key,
/// a grant with an approval request (`word` or `strong`) is approved by a decision signed after the owner
/// confirmed it. Else a pending grant is approved with an owner factor. It stays pending
/// (exit 3) when nobody can confirm here.
///
/// # Errors
///
/// A grant that is not pending, a job approving, a wrong passphrase, or the owner declined the prompt.
pub fn approve_strong(app: &App, id: &str) -> CyResult<Report> {
    approve_here(app, id, Choice::default())
}

/// Asks at the owner's terminal for how long a job gets what it asks for (`only` some of it, when
/// that was picked); one run without a terminal.
///
/// # Errors
///
/// A terminal error after the terminal was opened.
pub fn ask_scope(g: &super::Grant, only: Option<&[String]>) -> CyResult<Scope> {
    let Some(tty) = terminal() else {
        return Ok(Scope::Once);
    };
    let mut writer = &tty;
    let _ = write!(
        writer,
        "{}\napprove for one run, or until the job ends? [once/job, default once] ",
        decision_reason(
            "approve",
            g,
            &Choice {
                scope: None,
                only: only.map(<[_]>::to_vec),
            }
        )
    );
    let _ = writer.flush();
    let mut line = String::new();
    std::io::BufReader::new(&tty)
        .read_line(&mut line)
        .map_err(CyError::internal)?;
    // Anything but the wide answer is the narrow one.
    Ok(scope::parse(line.trim()))
}

/// [`approve_strong`] with what the owner picked: the scope for a job's request, and the
/// capabilities (what comes along with them is added). Without a scope the owner is asked at the
/// terminal; without a terminal it is `once`.
///
/// # Errors
///
/// As [`approve_strong`], and `approval.constraints` for a scope on another grant
/// or for capabilities the request does not let one pick.
pub fn approve_here(app: &App, id: &str, choice: Choice) -> CyResult<Report> {
    if super::requester_from_env().0 == Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot approve grants"));
    }
    super::sweep(app)?;
    let g = get(&*app.journal()?, id)?;
    let needs = g.verdict;
    let pending = |reason: &str, text: String| {
        Report::with(
            Outcome::Pending,
            json!({ "grant": id, "state": "pending", "needs": needs, "reason": reason }),
            text,
        )
    };
    let no_presence = |why: &str| {
        pending(
            "no presence prompt",
            format!(
                "grant {id} stays pending: without a reason, a `{needs}` approval needs the owner at \
                 this Mac to confirm with Touch ID or the account password ({why}){}",
                or_orchestrator(id, needs)
            ),
        )
    };
    let Choice { mut scope, only } = choice;
    scope::chosen(&g, scope)?;
    // On a grant that was decided meanwhile, say that instead.
    if g.state != State::Pending {
        return Err(not_pending(&g));
    }
    not_held(app, id)?;
    let only = partial::picked(&g, only.as_deref())?;
    if g.request.parent.is_some() && scope.is_none() {
        scope = Some(ask_scope(&g, only.as_deref())?);
    }
    let choice = Choice { scope, only };
    match signed_here(app, &g, "approve", &choice)? {
        Some(SignHere::Yes(key, request)) => {
            crate::approval::owner::decide(
                app,
                &key,
                &request,
                cylinder_approval::Verb::Approve,
                &choice,
                None,
            )?;
            return Ok(result(app, &get(&*app.journal()?, id)?));
        }
        Some(SignHere::NoPresence(why)) => return Ok(no_presence(&why)),
        None => {}
    }
    match owner_factor(app, &decision_reason("approve", &g, &choice))? {
        OwnerAnswer::Factor(factor) => approve_with(app, id, &Evidence::Factor(factor), choice),
        OwnerAnswer::NoTerminal => Ok(pending("no terminal", no_terminal(id, needs))),
        OwnerAnswer::NoPresence(why) => Ok(no_presence(&why)),
    }
}

/// What to add to a pending report when an orchestrator may decide too.
fn or_orchestrator(id: &str, needs: Verdict) -> String {
    if needs == Verdict::Word {
        format!("; an orchestrator approves it with `cy approve {id} --reason \"<why>\"`")
    } else {
        String::new()
    }
}

/// The text of a grant that stays pending because no terminal can ask the owner.
#[must_use]
pub fn no_terminal(id: &str, needs: Verdict) -> String {
    format!(
        "grant {id} stays pending: {} needs the owner at a terminal{}",
        if needs == Verdict::Word {
            "without a reason, a `word` approval"
        } else {
            "a `strong` approval"
        },
        or_orchestrator(id, needs)
    )
}

/// Approves a pending grant with `evidence`.
///
/// # Errors
///
/// A job approving, a grant that is not pending, an expired request, an empty or too long
/// reason, or missing or wrong evidence for the verdict.
pub fn approve(app: &App, id: &str, evidence: &Evidence) -> CyResult<Report> {
    approve_with(app, id, evidence, Choice::default())
}

/// [`approve`] with what the approver picked. No scope is `once` for a job's request; what comes
/// along with the picked capabilities is added.
///
/// # Errors
///
/// As [`approve`], and `approval.constraints` for a scope on a grant that is no job's request or
/// for capabilities the request does not let one pick.
pub fn approve_with(app: &App, id: &str, evidence: &Evidence, choice: Choice) -> CyResult<Report> {
    if super::requester_from_env().0 == Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot approve grants"));
    }
    let g = get(&*app.journal()?, id)?;
    let Choice { scope, only } = choice;
    let only = if g.state == State::Pending {
        partial::picked(&g, only.as_deref())?
    } else {
        None
    };
    match evidence {
        Evidence::Reason(reason) => commit(
            app,
            id,
            Some(reason),
            Applied {
                factor: String::new(),
                decided_by: DecidedBy::Orchestrator,
                device: None,
                max_ttl_ms: None,
                scope,
                only,
                note: None,
                held: None,
                audit: Value::Null,
            },
        ),
        Evidence::Factor(factor) => apply_factor(
            app,
            id,
            Applied {
                factor: factor.factor.clone(),
                decided_by: if factor.factor == PRESENCE_FACTOR {
                    DecidedBy::LocalPresence
                } else {
                    DecidedBy::LocalPassphrase
                },
                device: None,
                max_ttl_ms: None,
                scope,
                only,
                note: None,
                held: None,
                audit: Value::Null,
            },
        ),
    }
}

/// An owner factor that was verified, and what the owner decided with it.
#[derive(Debug, Clone)]
pub struct Applied {
    /// The factor, such as `approver-device`.
    pub factor: String,
    /// Who decided.
    pub decided_by: DecidedBy,
    /// The approver device, for a device's decision.
    pub device: Option<String>,
    /// Shortens the grant's maximum lifetime.
    pub max_ttl_ms: Option<i64>,
    /// What the approval covers; none is `once` for a job's request.
    pub scope: Option<Scope>,
    /// The capabilities that are allowed, with what comes along; none is all of them.
    pub only: Option<Vec<String>>,
    /// The owner's note to the requester, one line of at most 200 characters.
    pub note: Option<String>,
    /// The hold that ended, for a device's decision this box held.
    pub held: Option<Hold>,
    /// More fields for the audit record (an object), such as the signed decision.
    pub audit: Value,
}

/// Approves a pending grant with an owner factor the caller has verified, whoever runs this
/// process: a signed decision counts even when a waiting job fetched it.
///
/// # Errors
///
/// A grant that is not pending, an expired request, a lifetime that is not shorter, or a scope on
/// a grant that is not a job's request.
pub fn apply_factor(app: &App, id: &str, applied: Applied) -> CyResult<Report> {
    commit(app, id, None, applied)
}

/// The one approve transaction: checks `reason` (else the factor in `applied`) against the grant
/// as it is now and moves it to `approved`.
#[expect(
    clippy::too_many_lines,
    reason = "one transaction: check, narrow, store, audit"
)]
fn commit(app: &App, id: &str, reason: Option<&str>, applied: Applied) -> CyResult<Report> {
    let Applied {
        factor,
        decided_by,
        device,
        max_ttl_ms,
        scope,
        only,
        note,
        held,
        audit,
    } = applied;
    let factor = reason.is_none().then_some(factor);
    let note = clean_note(reason.or(note.as_deref()))?;
    let approved_ttl = app.config.approved_ttl()?;
    let once_ttl = app.config.once_ttl()?;
    let grant = decide_pending(app, id, held.as_ref(), |tx, grant, now| {
        let approval = Approval {
            factor: factor.clone().map(|factor| FactorRecord {
                factor,
                verified_at: now,
            }),
            reason: reason.and(note.clone()),
        };
        if reason.is_some() && note.is_none() {
            return Ok(Err(reason_missing("approve", id)));
        }
        if let Err(e) = Kernel::check_approval(grant.verdict, &approval) {
            return Ok(Err(CyError::new("approval.insufficient", e.to_string())
                .exit(EXIT_PENDING)
                .hint(format!(
                    "only the owner approves this: on a paired device, or with `cy approve {id}`"
                ))));
        }
        let mut request = grant.request.clone();
        if let Some(max) = max_ttl_ms {
            if max <= 0 || max > request.max_ttl_ms {
                return Ok(Err(CyError::new(
                    "approval.constraints",
                    format!("an approval can only shorten the lifetime of grant `{id}`"),
                )));
            }
            request.max_ttl_ms = max;
        }
        let scope = match scope::chosen(grant, scope) {
            Ok(scope) => scope,
            Err(e) => return Ok(Err(e)),
        };
        if scope == Some(Scope::Once) {
            request.max_ttl_ms = request.max_ttl_ms.min(once_ttl);
        }
        // The verdict stays: the approver decided at the level the whole request needed.
        let refused = match partial::cut(grant, &mut request, only.as_deref()) {
            Ok(refused) => refused,
            Err(e) => return Ok(Err(e)),
        };
        let mut data = object(audit);
        let told = if refused.is_empty() {
            grant.summary.clone()
        } else {
            data["capabilities"] = json!(request.capabilities);
            data["refused"] = json!(refused);
            data["mode"] = json!(request.mode.to_string());
            summary(&grant.subject, &request, None)
        };
        let request = match serde_json::to_string(&request) {
            Ok(text) => text,
            Err(e) => return Ok(Err(CyError::internal(e))),
        };
        tx.conn().execute(
            "UPDATE grants SET state = 'approved', factor = ?1, decided_at = ?2,
                               decided_by = ?3, device = ?4, note = ?5, request = ?6,
                               approved_until = ?7, scope = ?8, refused = ?9, summary = ?10
             WHERE id = ?11",
            params![
                factor,
                now,
                decided_by.as_str(),
                device,
                note,
                request,
                now + approved_ttl,
                scope.map(Scope::as_str),
                (!refused.is_empty()).then(|| json!(refused).to_string()),
                told,
                id
            ],
        )?;
        data["subject"] = json!(grant.subject);
        data["profile"] = json!(grant.profile);
        data["requester"] = json!(grant.requester);
        data["verdict"] = json!(grant.verdict);
        data["summary"] = json!(told);
        data["factor"] = json!(factor);
        data["device"] = json!(device);
        data[if reason.is_some() { "reason" } else { "note" }] = json!(note);
        data["max_ttl_ms"] = json!(max_ttl_ms);
        data["scope"] = json!(scope);
        audit_decision(tx, "grant.approved", id, decided_by, data)?;
        Ok(Ok(()))
    })?;
    Ok(result(app, &grant))
}
