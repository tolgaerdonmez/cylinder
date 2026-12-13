//! Approvals (P-8, P-9): `word` by a relayed quote that contains the request's code, `strong` by
//! an owner factor: the owner's presence at a macOS prompt (Touch ID or the account password) on
//! a Mac whose Keychain root holds the owner key, else the owner's passphrase read from
//! `/dev/tty`.
//!
//! Against a compromised orchestrator `word` is equivalent to `auto`: whoever relays the quote
//! could invent it. The code only binds a quote to one request.

use std::io::{BufRead as _, Write as _};

use cylinder_core::Cause;
use rusqlite::params;
use serde_json::json;

use super::{KERNEL, State, get, result};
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
    /// The owner's relayed words.
    Quote(String),
    /// A verified owner factor.
    Factor(FactorRecord),
}

/// Reads a passphrase from the controlling terminal with echo off. `None` when there is no
/// terminal (or `CYLINDER_NO_TTY` is set, which only ever makes `cy` stricter).
///
/// # Errors
///
/// A terminal error after the terminal was opened.
pub fn read_tty_passphrase(prompt: &str) -> CyResult<Option<Secret>> {
    // `cy-priv` reads no environment; it only ever finds the owner's terminal or none.
    if crate::privileged::active().is_none() && std::env::var_os("CYLINDER_NO_TTY").is_some() {
        return Ok(None);
    }
    let Ok(tty) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    else {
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

/// Verifies `passphrase` against the root store's hash and returns the factor record.
///
/// # Errors
///
/// `approval.wrong_passphrase`, or a refused or missing hash file.
pub fn passphrase_factor(app: &App, passphrase: &Secret) -> CyResult<FactorRecord> {
    if app.rootstore().verify_passphrase(passphrase)? {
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
    match read_tty_passphrase("cylinder owner passphrase: ")? {
        Some(passphrase) => passphrase_factor(app, &passphrase).map(OwnerAnswer::Factor),
        None => Ok(OwnerAnswer::NoTerminal),
    }
}

/// `cy approve <id>` without a quote: approves a pending `strong` grant with an owner factor,
/// or leaves it pending (exit 3) when nobody can give one here.
///
/// # Errors
///
/// A grant that is not `strong` or not pending, a job approving, a wrong passphrase, or the
/// owner declined the prompt.
pub fn approve_strong(app: &App, id: &str) -> CyResult<Report> {
    if super::requester_from_env().0 == Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot approve grants"));
    }
    let g = get(&*app.journal()?, id)?;
    if g.verdict != Verdict::Strong {
        return Err(CyError::new(
            "approval.quote_missing",
            format!("grant `{id}` needs the owner's word: pass --quote with their answer"),
        ));
    }
    if g.state != State::Pending {
        return Err(CyError::new(
            "approval.not_pending",
            format!("grant `{id}` is {}", g.state.as_str()),
        ));
    }
    let reason = format!("approve grant {id}: {}", reason_text(&g.summary, 300));
    let pending = |reason: &str, text: String| {
        Report::with(
            Outcome::Pending,
            json!({ "grant": id, "state": "pending", "needs": "strong", "reason": reason }),
            text,
        )
    };
    match owner_factor(app, &reason)? {
        OwnerAnswer::Factor(factor) => approve(app, id, &Evidence::Factor(factor)),
        OwnerAnswer::NoTerminal => Ok(pending(
            "no terminal",
            format!("grant {id} stays pending: a `strong` approval needs the owner at a terminal"),
        )),
        OwnerAnswer::NoPresence(why) => Ok(pending(
            "no presence prompt",
            format!(
                "grant {id} stays pending: a `strong` approval needs the owner at this Mac to \
                 confirm with Touch ID or the account password ({why})"
            ),
        )),
    }
}

/// Approves a pending grant with `evidence`.
///
/// # Errors
///
/// A job approving, a grant that is not pending, an expired request, a quote without the code,
/// or missing or wrong evidence for the verdict.
pub fn approve(app: &App, id: &str, evidence: &Evidence) -> CyResult<Report> {
    if super::requester_from_env().0 == Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot approve grants"));
    }
    let journal = app.journal()?;
    let grant = get(&journal, id)?;
    if grant.state != State::Pending {
        return Err(CyError::new(
            "approval.not_pending",
            format!("grant `{id}` is {}", grant.state.as_str()),
        ));
    }
    let now = app.clock.now_ms();
    if grant.pending_until.is_some_and(|u| u <= now) {
        journal.store().write(|tx| {
            tx.conn().execute(
                "UPDATE grants SET state = 'expired', decided_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
            tx.audit(
                &Cause::new(KERNEL),
                "grant.expired",
                id,
                &json!({ "pending": true }),
            )
        })?;
        return Err(CyError::new(
            "approval.expired",
            format!("grant `{id}` was not approved in time"),
        )
        .hint("request it again"));
    }
    let approval = match evidence {
        Evidence::Quote(q) => Approval {
            factor: None,
            quote: Some(q.clone()),
        },
        Evidence::Factor(f) => Approval {
            factor: Some(f.clone()),
            quote: None,
        },
    };
    Kernel::check_approval(grant.verdict, &approval)
        .map_err(|e| CyError::new("approval.insufficient", e.to_string()).exit(EXIT_PENDING))?;
    let (quote, factor) = match (evidence, grant.verdict) {
        (Evidence::Quote(q), Verdict::Word) => {
            let code = grant.code.clone().unwrap_or_default();
            if code.is_empty() || !q.to_ascii_uppercase().contains(&code) {
                return Err(CyError::new(
                    "approval.code_missing",
                    format!(
                        "the quote does not contain this request's code; grant `{id}` stays pending"
                    ),
                )
                .hint("relay the summary and the code to the owner and quote their answer"));
            }
            (Some(q.clone()), None)
        }
        (Evidence::Factor(f), _) => (None, Some(f.factor.clone())),
        (Evidence::Quote(_), _) => {
            return Err(CyError::new(
                "approval.insufficient",
                format!("grant `{id}` needs an owner factor, not a quote"),
            )
            .exit(EXIT_PENDING)
            .hint("the owner runs `cy approve <id>` at a terminal"));
        }
    };
    journal.store().write(|tx| {
        tx.conn().execute(
            "UPDATE grants SET state = 'approved', quote = ?1, factor = ?2, decided_at = ?3
             WHERE id = ?4 AND state = 'pending'",
            params![quote, factor, now, id],
        )?;
        tx.audit(
            &Cause::new(KERNEL),
            "grant.approved",
            id,
            &json!({
                "verdict": grant.verdict,
                "summary": grant.summary,
                "code": grant.code,
                "quote": quote,
                "factor": factor,
            }),
        )
    })?;
    Ok(result(app, &get(&journal, id)?))
}
