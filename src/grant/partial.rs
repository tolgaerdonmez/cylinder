//! Approving a grant in part (`partial-grant`): what the approver leaves out is refused.
//!
//! From the approval on, a grant's record holds only what was allowed ([`narrow`]), so nothing
//! that reads it can give more. The refused capabilities are kept beside it: to say so
//! ([`told`]), to mint tokens that differ per repository (`crate::cache`), and so that no rule gives
//! a job at once what was refused to it ([`hold`]).

use std::fmt::Write as _;

use cylinder_approval::partial;
use cylinder_core::Journal;
use serde_json::Value;

use super::{Grant, Request, Scope, State};
use crate::github::{Installation, Mode, of_account, permissions};
use crate::host::Host;
use crate::kernel::{Capability, Decision, Verdict};
use crate::output::{CyError, CyResult};
use crate::workspace::sh_quote;

/// What an approver picks: for how long, and which capabilities.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    /// For a job's request; none is `once`.
    pub scope: Option<Scope>,
    /// The capabilities that are allowed; none is all of them.
    pub only: Option<Vec<String>>,
}

impl From<Option<Scope>> for Choice {
    fn from(scope: Option<Scope>) -> Self {
        Self { scope, only: None }
    }
}

/// What a new request offers to pick from, stored with it and part of what is signed.
pub(super) enum Offer {
    /// The capabilities that come along with others.
    Partial(Vec<String>),
    /// All or nothing, and why when there would be something to pick.
    Whole(Option<CyError>),
}

/// Works out the [`Offer`] of a request for `request`. A partial approval that leaves out GitHub
/// access is issued with the App's own tokens, so it is offered only when the App can mint them.
pub(super) async fn offer(host: &Host, request: &Request) -> Offer {
    let Some(partial) = partial::offer(&request.capabilities) else {
        return Offer::Whole(None);
    };
    let capabilities = request.parsed();
    if capabilities.iter().any(|c| c.provider() == "github") {
        let able = match host.github() {
            Ok(github) => github.can_mint(&request.repos, &capabilities).await,
            Err(e) => Err(e),
        };
        if let Err(why) = able {
            return Offer::Whole(Some(why));
        }
    }
    Offer::Partial(partial.required)
}

fn constraints(why: String) -> CyError {
    CyError::new("approval.constraints", why)
}

/// The capabilities an approval of `grant` allows, checked against what it asked for; `None` for
/// all of them. `named` must hold what comes along with the picked ones.
///
/// # Errors
///
/// `approval.constraints` for a list the request does not take.
pub(super) fn chosen(grant: &Grant, named: Option<&[String]>) -> CyResult<Option<Vec<String>>> {
    let Some(named) = named else {
        return Ok(None);
    };
    let Some(required) = &grant.partial else {
        return Err(constraints(format!(
            "grant `{}` can only be approved as a whole: it asks for one thing, or this box's App \
             could not give a part of it",
            grant.id
        ))
        .hint(format!(
            "approve or deny it as a whole; `cy grant show {}` lists what it asks for",
            grant.id
        )));
    };
    let all = &grant.request.capabilities;
    partial::check(all, required, named).map_err(|why| {
        constraints(format!("grant `{}`: {why}", grant.id)).hint(format!(
            "name capabilities exactly as the request has them: {}",
            all.join(", ")
        ))
    })?;
    Ok(all
        .iter()
        .any(|c| !named.contains(c))
        .then(|| named.to_vec()))
}

/// [`chosen`] for capabilities a person named: what comes along with them is added.
///
/// # Errors
///
/// As [`chosen`].
pub fn picked(grant: &Grant, only: Option<&[String]>) -> CyResult<Option<Vec<String>>> {
    let completed = only.map(|only| partial::complete(&grant.request.capabilities, only));
    chosen(grant, completed.as_deref())
}

/// What `grant` asks for and `allowed` does not have.
#[must_use]
pub fn left_out(grant: &Grant, allowed: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in &grant.request.capabilities {
        if !allowed.contains(c) && !out.contains(c) {
            out.push(c.clone());
        }
    }
    out
}

fn parsed(capabilities: &[String]) -> impl Iterator<Item = Capability> {
    capabilities
        .iter()
        .filter_map(|c| Capability::parse(c).ok())
}

/// Leaves only `allowed` in `request`: its capabilities, the repositories they name and the
/// variables of the allowed secrets. GitHub cannot narrow a user token, so a grant that lost
/// GitHub access is minted for as the App.
fn narrow(request: &mut Request, allowed: &[String]) {
    let lost_github = request
        .capabilities
        .iter()
        .any(|c| c.starts_with("github:") && !allowed.contains(c));
    request.capabilities.retain(|c| allowed.contains(c));
    let left: Vec<Capability> = request.parsed();
    let names = |provider: &str, resource: &str| {
        left.iter()
            .any(|c| c.provider() == provider && c.resource().eq_ignore_ascii_case(resource))
    };
    if lost_github {
        request.mode = Mode::AppBot;
        request.repos.retain(|r| names("github", r));
    }
    request.secret_env.retain(|_, key| {
        left.iter()
            .any(|c| c.provider() == "secret" && crate::delivery::same_key(c.resource(), key))
    });
}

/// Checks what an approval of `grant` allows, leaves only that in `request`, and returns what was
/// refused.
///
/// # Errors
///
/// As [`chosen`].
pub(super) fn cut(
    grant: &Grant,
    request: &mut Request,
    allowed: Option<&[String]>,
) -> CyResult<Vec<String>> {
    let Some(allowed) = chosen(grant, allowed)? else {
        return Ok(Vec::new());
    };
    narrow(request, &allowed);
    Ok(left_out(grant, &allowed))
}

/// Whether the tokens of `grant` are the App's and differ per repository.
#[must_use]
pub fn per_repository(grant: &Grant) -> bool {
    !grant.refused.is_empty() && grant.request.mode == Mode::AppBot
}

/// Checks, before a grant that was approved in part is issued, that the App can give what is
/// left. The user token never stands in for it: it would reach what was refused.
///
/// # Errors
///
/// `github.permission_missing`.
pub(super) fn can_issue(grant: &Grant, installation: &Installation) -> CyResult<()> {
    if !per_repository(grant) {
        return Ok(());
    }
    installation.allows(&permissions(&of_account(
        &grant.request.parsed(),
        &installation.account,
    )))
}

/// `e` as the reason why a grant that was approved in part is not issued (`grant.partial.app`);
/// others keep theirs.
pub(super) fn cannot_issue(grant: &Grant, e: CyError) -> CyError {
    if !per_repository(grant) {
        return e;
    }
    let mut out = CyError::new(
        "grant.partial.app",
        format!(
            "grant `{}` was approved in part, which needs tokens of this box's App, and there are \
             none for it: {}. It was not issued with the user token, which would reach what was \
             refused",
            grant.id, e.message
        ),
    );
    out.hint = e.hint;
    out
}

/// Whether `asked` is `refused` or more of the same: the same permission at the same or a higher
/// level, on the same resource or on the whole account it belongs to.
fn reaches(asked: &Capability, refused: &Capability) -> bool {
    let same_place = asked.resource().eq_ignore_ascii_case(refused.resource())
        || (!asked.resource().contains('/')
            && asked.resource().eq_ignore_ascii_case(refused.account()));
    let split = |access: &str| {
        let (name, level) = access.split_once('=').unwrap_or(("", access));
        (name.to_owned(), level.to_owned())
    };
    let ((name, level), (refused_name, refused_level)) =
        (split(asked.access()), split(refused.access()));
    asked.provider() == refused.provider()
        && same_place
        && name == refused_name
        && (level == refused_level || refused_level == "read")
}

/// What approvers refused to the job of `parent`, in its own grant and in what it asked for since,
/// each with the verdict of that request.
pub(super) fn refused_to(journal: &Journal, parent: &str) -> CyResult<Vec<(Capability, Verdict)>> {
    let rows: Vec<(String, String)> = journal.store().read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT refused, verdict FROM grants
             WHERE refused IS NOT NULL
               AND (id = ?1 OR json_extract(request, '$.parent') = ?1)",
        )?;
        let rows = stmt.query_map([parent], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })?;
    let mut out = Vec::new();
    for (refused, verdict) in rows {
        let refused: Vec<String> = serde_json::from_str(&refused).map_err(CyError::internal)?;
        let verdict = serde_json::from_value(Value::String(verdict)).map_err(CyError::internal)?;
        out.extend(parsed(&refused).map(|c| (c, verdict)));
    }
    Ok(out)
}

/// Holds a decision about something that was refused to this job before at the level of that
/// refusal, whatever the rules say: the approver can change his mind, a rule cannot do it for him.
pub(super) fn hold(decision: &mut Decision, refused: &[(Capability, Verdict)]) {
    let Some(asked) = decision
        .capability
        .as_deref()
        .and_then(|c| Capability::parse(c).ok())
    else {
        return;
    };
    for (_, verdict) in refused.iter().filter(|(r, _)| reaches(&asked, r)) {
        decision.verdict = decision.verdict.stricter(*verdict);
    }
}

/// The capabilities a token for `grant` is made of. An extension serves its repositories instead
/// of the job's own grant, so one that was approved in part carries what the job has there anyway.
///
/// # Errors
///
/// A database error.
pub fn of_token(journal: &Journal, grant: &Grant) -> CyResult<Vec<Capability>> {
    let mut out = grant.request.parsed();
    if let Some(parent) = &grant.request.parent
        && grant.scope == Some(Scope::Job)
        && per_repository(grant)
    {
        out.extend(super::get(journal, parent)?.request.parsed());
    }
    Ok(out)
}

/// The box's own answer to "what was refused": for the text of a grant that is approved or
/// active. How to ask again is [`ask_again`].
pub(super) fn told(grant: &Grant) -> Option<String> {
    (!grant.refused.is_empty()).then(|| {
        format!(
            "approved in part\n  allowed: {}\n  refused: {}",
            grant.request.capabilities.join(", "),
            grant.refused.join(", ")
        )
    })
}

/// How the requester asks again for what was refused; `None` for a grant that is over or whole.
pub(super) fn ask_again(grant: &Grant) -> Option<String> {
    if grant.refused.is_empty() || !matches!(grant.state, State::Approved | State::Active) {
        return None;
    }
    let mut repos: Vec<String> = parsed(&grant.refused)
        .filter(|c| c.provider() == "github" && c.resource().contains('/'))
        .map(|c| c.resource().to_owned())
        .collect();
    repos.sort();
    repos.dedup();
    let word = super::scope::shell_word;
    let mut call = format!(
        "cy grant {} --profile {}",
        word(&grant.subject),
        word(&grant.profile)
    );
    for repo in &repos {
        let _ = write!(call, " --repo {}", word(repo));
    }
    let _ = write!(
        call,
        " --what {} --why {}",
        sh_quote("<what you will do with it>"),
        sh_quote("<why the task cannot be done without it>")
    );
    Some(format!(
        "do without what was refused if you can; if the task cannot be done without it, ask again \
         with a better reason: {call}"
    ))
}

/// Whether `cy approve --only` works on `grant`.
pub(super) fn can_pick(grant: &Grant) -> bool {
    grant.state == State::Pending && grant.partial.is_some()
}

/// The error for a token that nothing allowed is left for.
pub(crate) fn no_token(grant: &Grant, what: &str) -> CyError {
    CyError::new(
        "cache.no_permission",
        format!(
            "grant `{}` was approved in part and allows nothing for {what}",
            grant.id
        ),
    )
    .hint(format!(
        "`cy grant show {}` lists what was refused",
        grant.id
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(s: &str) -> Capability {
        Capability::parse(s).unwrap()
    }

    #[test]
    fn more_of_the_same_is_the_same() {
        let write = cap("github:acme/app#issues=write");
        let read = cap("github:acme/app#issues=read");
        assert!(reaches(&write, &write));
        assert!(reaches(&write, &read), "more than what was refused");
        assert!(!reaches(&read, &write), "less than what was refused");
        assert!(
            reaches(&cap("github:Acme#issues=write"), &write),
            "the whole account"
        );
        assert!(!reaches(&cap("github:acme/lib#issues=write"), &write));
        assert!(!reaches(&cap("github:acme/app#contents=write"), &write));
        let key = cap("secret:acme/ops/agent/key#read");
        assert!(reaches(&key, &key));
        assert!(!reaches(&cap("secret:acme/ops/agent/other#read"), &key));
    }
}
