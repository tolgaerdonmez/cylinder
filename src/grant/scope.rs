//! The scope of what a running job asked for (`grant-scope`): one run, or until the job ends.
//!
//! - **`once`**: [`check_run`] and [`start_run`] let one `cy run` start, [`may_mint`] gives tokens
//!   only while that run holds the grant's run lock, and the run ends the grant. That there is one
//!   run and when it ends is checked; which command runs is recorded, not checked: whoever holds
//!   the lease runs what it likes.
//! - **`job`**: the grant extends the job's own. [`covering`] finds it when the job's lease asks
//!   for a token; the parent's record never changes.
//!
//! Where no scope is given it is `once`.

pub use cylinder_approval::Scope;
use cylinder_approval::{Refusal, validate_command};
use cylinder_core::{Cause, Journal};
use rusqlite::params;
use serde_json::{Value, json};

use super::{Grant, KERNEL, State, child, live};
use crate::app::App;
use crate::fsutil;
use crate::github::Mode;
use crate::kernel::Capability;
use crate::output::{CyError, CyResult, EXIT_USAGE};
use crate::workspace::sh_quote;

/// The scope stored as `name`. A name this version does not know is the narrow one.
pub(super) fn parse(name: &str) -> Scope {
    if name == Scope::Job.as_str() {
        Scope::Job
    } else {
        Scope::Once
    }
}

/// The scope an approval gives `grant`: the one it names, else `once` for a child grant. Only a
/// child grant has a scope.
///
/// # Errors
///
/// `approval.constraints` for a scope on a grant that is not a job's request.
pub fn chosen(grant: &Grant, named: Option<Scope>) -> CyResult<Option<Scope>> {
    match (&grant.request.parent, named) {
        (Some(_), named) => Ok(Some(named.unwrap_or(Scope::Once))),
        (None, None) => Ok(None),
        (None, Some(_)) => Err(CyError::new(
            "approval.constraints",
            format!(
                "grant `{}` was not asked for by a running job, so it has no scope to choose",
                grant.id
            ),
        )),
    }
}

/// Checks the command a job names; empty is none.
///
/// # Errors
///
/// `grant.command_invalid`. A command is never rewritten.
pub fn named_command(
    command: Vec<String>,
    parent: Option<&String>,
) -> CyResult<Option<Vec<String>>> {
    if command.is_empty() {
        return Ok(None);
    }
    let invalid = |why: String| CyError::new("grant.command_invalid", why).exit(EXIT_USAGE);
    if parent.is_none() {
        return Err(invalid(
            "only a request from inside a grant names a command".to_owned(),
        )
        .hint("request the grant without `-- <command>`, then use `cy run --grant <id> -- <command>`"));
    }
    match validate_command(&command) {
        Ok(()) => Ok(Some(command)),
        Err(Refusal::Malformed(why)) => Err(invalid(why)
            .hint("name a short command, or ask without one and say in --what what you will run")),
        Err(other) => Err(invalid(other.to_string())),
    }
}

/// What `cy run --grant` starts: `given`, or the command a `once` grant was asked for with.
/// Changes nothing.
///
/// # Errors
///
/// `grant.once.used`, `run.command_differs`, or `run.no_command` when there is none.
pub fn check_run(grant: &Grant, given: &[String]) -> CyResult<Vec<String>> {
    if grant.scope == Some(Scope::Once) {
        unused(grant)?;
        if let Some(named) = &grant.command {
            if !given.is_empty() && given != named {
                return Err(CyError::new(
                    "run.command_differs",
                    format!(
                        "grant `{}` was asked for to run `{}`, not this; its one run is not used",
                        grant.id,
                        shell(named)
                    ),
                )
                .hint(format!("run `cy run --grant {}`", grant.id)));
            }
            return Ok(named.clone());
        }
    }
    if given.is_empty() {
        return Err(CyError::new("run.no_command", "nothing to run")
            .exit(EXIT_USAGE)
            .hint("name the command after `--`"));
    }
    Ok(given.to_vec())
}

/// Refuses a `once` grant whose run has started.
///
/// # Errors
///
/// `grant.once.used`.
pub fn unused(grant: &Grant) -> CyResult<()> {
    if grant.scope == Some(Scope::Once) && grant.run_started_at.is_some() {
        return Err(used(&grant.id));
    }
    Ok(())
}

fn used(id: &str) -> CyError {
    CyError::new(
        "grant.once.used",
        format!("grant `{id}` was for one run, and that run has started"),
    )
    .hint("ask for a new grant")
}

/// Uses the one run of a `once` grant: from here on no other run can start, and the grant ends
/// with this one. Does nothing for other grants. The caller holds the grant's run lock, and
/// `command` is what [`check_run`] returned.
///
/// # Errors
///
/// `grant.once.used`, or a database error.
pub fn start_run(journal: &Journal, grant: &Grant, command: &[String], now: i64) -> CyResult<()> {
    if grant.scope != Some(Scope::Once) {
        return Ok(());
    }
    let first = journal.store().write(|tx| {
        let n = tx.conn().execute(
            "UPDATE grants SET run_started_at = ?1, end_on_exit = 1
             WHERE id = ?2 AND state = 'active' AND run_started_at IS NULL",
            params![now, grant.id],
        )?;
        if n == 1 {
            tx.audit(
                &Cause::new(KERNEL),
                "grant.run.started",
                &grant.id,
                &json!({
                    "scope": Scope::Once,
                    "command": recorded(command),
                    "named": grant.command.is_some(),
                    "parent": grant.request.parent,
                }),
            )?;
        }
        Ok(n == 1)
    })?;
    if first { Ok(()) } else { Err(used(&grant.id)) }
}

/// A command as the audit log keeps it: whole when it is within the limits of a named one, else
/// its beginning and how much is left out.
fn recorded(command: &[String]) -> Value {
    if validate_command(command).is_ok() {
        return json!(command);
    }
    let text = crate::kernel::prompt::one_line(&command.join(" "));
    let head: String = text.chars().take(200).collect();
    json!({ "begins": head, "arguments": command.len(), "characters": text.chars().count() })
}

/// Whether tokens and secrets may be given out under `grant` now: always, except that a `once`
/// grant gives them only while its run lives.
///
/// # Errors
///
/// `grant.once.not_running`, or the run lock cannot be read.
pub fn may_mint(app: &App, grant: &Grant) -> CyResult<()> {
    if grant.scope != Some(Scope::Once) {
        return Ok(());
    }
    let running = grant.run_started_at.is_some()
        && fsutil::is_locked(&app.run_dir(&grant.id).join("lock")).map_err(CyError::internal)?;
    if running {
        return Ok(());
    }
    Err(CyError::new(
        "grant.once.not_running",
        format!(
            "grant `{}` is for one run and gives out tokens only while it runs",
            grant.id
        ),
    )
    .hint(format!("run `{}`", run_line(grant))))
}

/// The grant that serves a call made with the lease of `grant`: the newest live extension (a
/// child with scope `job`) that covers `repo`, else `grant` itself, which may not cover it either.
/// A call that names only an `owner` goes to an extension only when `grant` has nothing there.
///
/// # Errors
///
/// A database error.
pub fn covering(
    journal: &Journal,
    grant: &Grant,
    owner: &str,
    repo: Option<&str>,
    now: i64,
) -> CyResult<Grant> {
    let has_owner = |g: &Grant| {
        let owners = g.request.owners();
        owners.iter().any(|o| o.eq_ignore_ascii_case(owner))
    };
    let covers = |g: &Grant| match repo {
        Some(repo) => g.request.covers(repo),
        None => has_owner(g),
    };
    if repo.is_none() && has_owner(grant) {
        return Ok(grant.clone());
    }
    for extension in child::extensions(journal, &grant.id)? {
        if covers(&extension) && live(journal, &extension, now).is_ok() {
            return Ok(extension);
        }
    }
    Ok(grant.clone())
}

/// What a token minted under a grant is made of.
#[derive(Debug, Clone, Default)]
pub struct Source {
    /// The capabilities; for a repository of the grant, those on it count.
    pub capabilities: Vec<Capability>,
    /// The other live extensions among them, `(grant, fiber)`: the token ends with each of them.
    pub others: Vec<(String, String)>,
}

/// The [`Source`] for tokens of `grant`. An extension serves its repositories instead of the job's
/// own grant, so its tokens carry what the job has there anyway: by its own grant and by its other
/// live extensions. Every other grant has its own capabilities only.
///
/// # Errors
///
/// A database error.
pub fn source(journal: &Journal, grant: &Grant, now: i64) -> CyResult<Source> {
    let mut out = Source {
        capabilities: grant.request.parsed(),
        others: Vec::new(),
    };
    let (Some(parent), Some(Scope::Job)) = (&grant.request.parent, grant.scope) else {
        return Ok(out);
    };
    // What a `user` grant asks for may be more than the App has, and GitHub then refuses the whole
    // token. After a partial approval the App was checked to have it.
    let own = super::get(journal, parent)?;
    if own.request.mode == Mode::AppBot || super::partial::per_repository(grant) {
        out.capabilities.extend(own.request.parsed());
    }
    for other in child::extensions(journal, parent)? {
        if other.id == grant.id
            || other.request.mode != Mode::AppBot
            || live(journal, &other, now).is_err()
        {
            continue;
        }
        let shared = |r: &String| other.request.covers(r);
        if !grant.request.repos.iter().any(shared) {
            continue;
        }
        out.capabilities.extend(other.request.parsed());
        out.others
            .push((other.id, other.fiber_id.unwrap_or_default()));
    }
    out.others.sort();
    Ok(out)
}

/// How to use an issued grant that has a scope; `None` for others.
pub(super) fn help(grant: &Grant) -> Option<String> {
    if !matches!(grant.state, State::Approved | State::Active) {
        return None;
    }
    match grant.scope? {
        Scope::Once if grant.run_started_at.is_some() => Some("its one run has started".to_owned()),
        Scope::Once => Some(format!(
            "for one run: `{}`; it has tokens only while it runs and ends with it",
            run_line(grant)
        )),
        Scope::Job => {
            let repos = &grant.request.repos;
            let runs = format!(
                "`{}`, as often as you need",
                run_line(grant).replace(" -- <command>", "") + " -- <command>"
            );
            if grant.offered().is_empty() {
                let reach = if repos.is_empty() {
                    "it".to_owned()
                } else {
                    repos.join(", ")
                };
                return Some(format!(
                    "until the job ends: git and gh in the job's own workspace now reach {reach}; \
                     nothing else to do"
                ));
            }
            Some(if repos.is_empty() {
                format!("until the job ends: {runs}")
            } else {
                format!(
                    "until the job ends: git and gh in the job's own workspace now reach {}; for \
                     the rest: {runs}",
                    repos.join(", ")
                )
            })
        }
    }
}

/// The `cy run` that uses a `once` grant.
fn run_line(grant: &Grant) -> String {
    let command = if grant.command.is_some() {
        ""
    } else {
        " -- <command>"
    };
    format!("cy run --grant {}{command}", grant.id)
}

/// A command as one would type it.
#[must_use]
pub fn shell(command: &[String]) -> String {
    let words: Vec<String> = command.iter().map(|a| shell_word(a)).collect();
    words.join(" ")
}

/// `s` as one shell word, quoted only where it has to be.
pub(super) fn shell_word(s: &str) -> String {
    let plain = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b));
    if plain { s.to_owned() } else { sh_quote(s) }
}
