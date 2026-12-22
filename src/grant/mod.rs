//! Grants (L-1, L-2, L-4, L-7, L-11): requests, decisions, pending approval records, issuing,
//! sliding lifetimes, ending and lifecycle-driven cleanup.
//!
//! A grant's request record lives in the `grants` table through its whole life
//! (`pending → approved → active → ended | expired`, or `denied`, or `failed`). While it is
//! active it is also a durable journal fiber whose effects are the grant's resources, so ending,
//! expiry and rollback all dispose it through the journal, from any process.

use std::fmt::Write as _;
pub mod approve;

use std::collections::{BTreeMap, BTreeSet};

use cylinder_core::journal::DisposeReport;
use cylinder_core::{Cause, Journal, Name};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::App;
use crate::clock::rfc3339;
use crate::fsutil;
use crate::github::{Installation, Mode};
use crate::host::Host;
use crate::kernel::{Capability, Kernel, Requester, Verdict};
use crate::output::{CyError, CyResult, Outcome, Report};
use crate::policy;
use crate::workspace::{self, GrantFiles, NoPayload, Spec};

/// Audit attribution for grant operations.
pub const KERNEL: &str = "kernel";

/// A grant's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Waiting for an approval.
    Pending,
    /// Approved; `cy grant resume` issues it.
    Approved,
    /// Issued.
    Active,
    /// Refused by policy or by the owner.
    Denied,
    /// Its pending lifetime or its grant lifetime ran out.
    Expired,
    /// Ended.
    Ended,
    /// Issuing failed and was rolled back.
    Failed,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Active => "active",
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Ended => "ended",
            Self::Failed => "failed",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "pending" => Self::Pending,
            "approved" => Self::Approved,
            "active" => Self::Active,
            "denied" => Self::Denied,
            "expired" => Self::Expired,
            "ended" => Self::Ended,
            _ => Self::Failed,
        }
    }
}

/// The request part of a grant record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Canonical capabilities.
    pub capabilities: Vec<String>,
    /// `owner/name` repositories.
    pub repos: Vec<String>,
    /// The agent harness.
    pub harness: String,
    /// The box.
    #[serde(rename = "box")]
    pub box_name: String,
    /// How credentials are minted.
    pub mode: Mode,
    /// Sliding idle lifetime.
    pub idle_ttl_ms: i64,
    /// Maximum lifetime.
    pub max_ttl_ms: i64,
    /// The grant of the job that asked, for job escalations.
    pub parent: Option<String>,
    /// Installations per owner, filled when issued.
    #[serde(default)]
    pub installations: BTreeMap<String, Installation>,
    /// Secret keys `cy run` hands over as variables: name → `<owner>/<repo>/<file>/<key>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secret_env: BTreeMap<String, String>,
}

/// What GitHub calls under a grant may target: its repositories and the accounts its
/// capabilities name.
#[derive(Debug, Clone, Copy)]
pub struct Targets<'a> {
    /// Canonical capabilities.
    pub capabilities: &'a [String],
    /// `owner/name` repositories.
    pub repos: &'a [String],
}

impl Targets<'_> {
    /// The owners of the repositories and GitHub capabilities.
    #[must_use]
    pub fn owners(&self) -> BTreeSet<String> {
        let mut owners = BTreeSet::new();
        let capabilities = parse_capabilities(self.capabilities);
        let candidates = self
            .repos
            .iter()
            .filter_map(|r| r.split_once('/').map(|(o, _)| o.to_owned()))
            .chain(
                capabilities
                    .iter()
                    .filter(|c| c.provider() == "github")
                    .map(|c| c.account().to_owned()),
            );
        for owner in candidates {
            if !owners
                .iter()
                .any(|o: &String| o.eq_ignore_ascii_case(&owner))
            {
                owners.insert(owner);
            }
        }
        owners
    }

    /// Whether `owner/name` is one of the grant's repositories (case-insensitive, like GitHub).
    #[must_use]
    pub fn covers(&self, repo: &str) -> bool {
        self.repos.iter().any(|r| r.eq_ignore_ascii_case(repo))
    }
}

fn parse_capabilities(capabilities: &[String]) -> Vec<Capability> {
    capabilities
        .iter()
        .filter_map(|c| Capability::parse(c).ok())
        .collect()
}

impl Request {
    /// What GitHub calls under this request may target.
    #[must_use]
    pub fn targets(&self) -> Targets<'_> {
        Targets {
            capabilities: &self.capabilities,
            repos: &self.repos,
        }
    }

    /// See [`Targets::owners`].
    #[must_use]
    pub fn owners(&self) -> BTreeSet<String> {
        self.targets().owners()
    }

    /// See [`Targets::covers`].
    #[must_use]
    pub fn covers(&self, repo: &str) -> bool {
        self.targets().covers(repo)
    }

    /// The parsed capabilities.
    #[must_use]
    pub fn parsed(&self) -> Vec<Capability> {
        parse_capabilities(&self.capabilities)
    }
}

/// A grant record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// `g_…`.
    pub id: String,
    /// The job.
    pub subject: String,
    /// The profile it was requested with.
    pub profile: String,
    /// Who asked.
    pub requester: Requester,
    /// Its state.
    pub state: State,
    /// What was asked.
    pub request: Request,
    /// The verdict.
    pub verdict: Verdict,
    /// cylinder's summary of the request (shown in approvals).
    pub summary: String,
    /// The `word` code.
    pub code: Option<String>,
    /// The owner's relayed quote.
    pub quote: Option<String>,
    /// The `strong` factor.
    pub factor: Option<String>,
    /// Why issuing failed.
    pub error: Option<String>,
    /// The journal fiber while active.
    pub fiber_id: Option<String>,
    /// sha256 of the job's lease.
    pub lease_hash: Option<String>,
    /// Created (unix ms).
    pub created_at: i64,
    /// Approval deadline for pending requests.
    pub pending_until: Option<i64>,
    /// Issued.
    pub issued_at: Option<i64>,
    /// Never alive past this.
    pub max_expires_at: Option<i64>,
    /// Last mint or privileged call.
    pub last_used_at: Option<i64>,
    /// Whether a `cy run --end-on-exit` holds it.
    pub end_on_exit: bool,
}

const COLUMNS: &str = "id, subject, profile, requester, state, request, verdict, summary, code, \
                       quote, factor, error, fiber_id, lease_hash, created_at, pending_until, \
                       issued_at, max_expires_at, last_used_at, end_on_exit";

fn row(r: &Row<'_>) -> rusqlite::Result<(Grant, String)> {
    let request: String = r.get(5)?;
    let verdict: String = r.get(6)?;
    let requester: String = r.get(3)?;
    let state: String = r.get(4)?;
    Ok((
        Grant {
            id: r.get(0)?,
            subject: r.get(1)?,
            profile: r.get(2)?,
            requester: if requester == "job" {
                Requester::Job
            } else {
                Requester::Orchestrator
            },
            state: State::parse(&state),
            request: Request {
                capabilities: Vec::new(),
                repos: Vec::new(),
                harness: String::new(),
                box_name: String::new(),
                mode: Mode::User,
                idle_ttl_ms: 0,
                max_ttl_ms: 0,
                parent: None,
                installations: BTreeMap::new(),
                secret_env: BTreeMap::new(),
            },
            verdict: serde_json::from_value(Value::String(verdict)).unwrap_or(Verdict::Deny),
            summary: r.get(7)?,
            code: r.get(8)?,
            quote: r.get(9)?,
            factor: r.get(10)?,
            error: r.get(11)?,
            fiber_id: r.get(12)?,
            lease_hash: r.get(13)?,
            created_at: r.get(14)?,
            pending_until: r.get(15)?,
            issued_at: r.get(16)?,
            max_expires_at: r.get(17)?,
            last_used_at: r.get(18)?,
            end_on_exit: r.get::<_, i64>(19)? != 0,
        },
        request,
    ))
}

fn not_found(id: &str) -> CyError {
    CyError::new("grant.not_found", format!("no grant `{id}`"))
        .hint("list grants with `cy grant list`")
}

/// Loads a grant.
///
/// # Errors
///
/// `grant.not_found` or a database error.
pub fn get(journal: &Journal, id: &str) -> CyResult<Grant> {
    let found = journal.store().read(|conn| {
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM grants WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?)
    })?;
    let (mut grant, request) = found.ok_or_else(|| not_found(id))?;
    grant.request = serde_json::from_str(&request)
        .map_err(|e| CyError::new("grant.corrupt", format!("grant `{id}` request: {e}")))?;
    Ok(grant)
}

/// Every grant, newest first.
///
/// # Errors
///
/// A database error.
pub fn list(journal: &Journal) -> CyResult<Vec<Grant>> {
    let rows = journal.store().read(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM grants ORDER BY created_at DESC, id"
        ))?;
        let rows = stmt.query_map([], row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })?;
    rows.into_iter()
        .map(|(mut g, request)| {
            g.request = serde_json::from_str(&request).map_err(|e| {
                CyError::new("grant.corrupt", format!("grant `{}` request: {e}", g.id))
            })?;
            Ok(g)
        })
        .collect()
}

fn validate_repo(repo: &str) -> CyResult<String> {
    let bad = || {
        CyError::new(
            "grant.bad_repo",
            format!("`{repo}` is not an owner/name repository"),
        )
        .exit(crate::output::EXIT_USAGE)
    };
    let (owner, name) = repo.split_once('/').ok_or_else(bad)?;
    let owner_ok = !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let name_ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if owner_ok && name_ok {
        Ok(format!("{owner}/{name}"))
    } else {
        Err(bad())
    }
}

/// A new grant request from the command line.
#[derive(Debug, Clone, Default)]
pub struct NewGrant {
    /// The job.
    pub subject: String,
    /// The profile.
    pub profile: String,
    /// Repositories.
    pub repos: Vec<String>,
    /// The harness (else the profile's, else `agent`).
    pub harness: Option<String>,
    /// Overrides the maximum lifetime.
    pub max_ttl: Option<String>,
    /// Overrides the mode.
    pub mode: Option<Mode>,
    /// Who asks; default [`requester_from_env`].
    pub requester: Option<(Requester, Option<String>)>,
}

/// The role of whoever runs this process: a job when it runs inside a grant's workspace
/// environment, else the orchestrator. On macOS this is cooperative only (K-4). Under `cy-priv`
/// the environment is not read: the op's role check already decided (orchestrator).
#[must_use]
pub fn requester_from_env() -> (Requester, Option<String>) {
    if crate::privileged::active().is_some() {
        return (Requester::Orchestrator, None);
    }
    match std::env::var("CYLINDER_GRANT") {
        Ok(g) if !g.is_empty() => (Requester::Job, Some(g)),
        _ => (Requester::Orchestrator, None),
    }
}

fn summary(subject: &str, request: &Request, reason: Option<&str>) -> String {
    let mut s = format!(
        "grant for `{subject}` on box `{}` ({} mode): {}",
        request.box_name,
        request.mode,
        request.capabilities.join(", ")
    );
    if let Some(reason) = reason {
        let _ = write!(s, "; escalated: {reason}");
    }
    s
}

/// The separation warning every macOS grant result carries (K-4).
#[must_use]
pub fn separation_warning() -> Option<&'static str> {
    cfg!(target_os = "macos").then_some(
        "separation: none - on macOS agents run as the same user as cylinder, so tiers, role \
         checks and audit are advisory",
    )
}

/// The structured result of a grant operation.
#[must_use]
pub fn result(app: &App, grant: &Grant) -> Report {
    let outcome = match grant.state {
        State::Pending | State::Approved => Outcome::Pending,
        State::Denied => Outcome::Denied,
        State::Failed => Outcome::Problems,
        _ => Outcome::Ok,
    };
    let needs = match (grant.state, grant.verdict) {
        (State::Pending, Verdict::Word) => Some("word"),
        (State::Pending, Verdict::Strong) => Some("strong"),
        (State::Approved, _) => Some("resume"),
        _ => None,
    };
    let workspace = (grant.state == State::Active).then(|| app.workspace_dir(&grant.id));
    let expires_at = grant
        .fiber_id
        .as_ref()
        .filter(|_| grant.state == State::Active)
        .and_then(|f| app.journal().ok()?.fiber(f).ok()?.expires_at);
    let warnings: Vec<&str> = separation_warning().into_iter().collect();
    let json = json!({
        "grant": grant.id,
        "state": grant.state,
        "subject": grant.subject,
        "profile": grant.profile,
        "requester": grant.requester,
        "verdict": grant.verdict,
        "capabilities": grant.request.capabilities,
        "repos": grant.request.repos,
        "mode": grant.request.mode.to_string(),
        "box": grant.request.box_name,
        "harness": grant.request.harness,
        "summary": grant.summary,
        "needs": needs,
        "code": if grant.state == State::Pending { grant.code.clone() } else { None },
        "pending_until": grant.pending_until.map(rfc3339),
        "workspace": workspace,
        "env": workspace.as_ref().map(|w| w.join("env")),
        "expires_at": expires_at.map(rfc3339),
        "max_expires_at": grant.max_expires_at.map(rfc3339),
        "error": grant.error,
        "warnings": warnings,
    });
    let mut text = format!(
        "grant {}: {}\n{}",
        grant.id,
        grant.state.as_str(),
        grant.summary
    );
    match needs {
        Some("word") => {
            let _ = write!(
                text,
                "\nneeds the owner's word: relay the summary and code {}; then \
             `cy approve {} --quote \"<their words>\"` and `cy grant resume {}`",
                grant.code.as_deref().unwrap_or("?"),
                grant.id,
                grant.id
            );
        }
        Some("strong") => {
            let _ = write!(
                text,
                "\nneeds an owner factor: the owner runs `cy approve {}` at a terminal; then `cy grant resume {}`",
                grant.id, grant.id
            );
        }
        Some("resume") => {
            let _ = write!(text, "\napproved: run `cy grant resume {}`", grant.id);
        }
        _ => {}
    }
    if let Some(w) = &workspace {
        let _ = write!(
            text,
            "\nworkspace: {}  (source {}/env)",
            w.display(),
            w.display()
        );
    }
    if let Some(e) = expires_at {
        let _ = write!(text, "\nexpires: {}", rfc3339(e));
    }
    if let Some(e) = &grant.error {
        let _ = write!(text, "\nerror: {e}");
    }
    for w in &warnings {
        let _ = write!(text, "\nwarning: {w}");
    }
    Report::with(outcome, json, text)
}

fn word_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 6];
    getrandom::fill(&mut bytes).expect("operating system randomness");
    bytes
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()]))
        .collect()
}

fn expand(profile: &crate::config::Profile, repos: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for template in &profile.capabilities {
        if template.contains("{repo}") {
            for repo in repos {
                out.push(template.replace("{repo}", repo));
            }
        } else {
            out.push(template.clone());
        }
    }
    out.dedup();
    out
}

/// Requests a grant: decides it and, when `auto`, issues it.
///
/// # Errors
///
/// A bad request (unknown profile, bad repository or subject) or a failure while issuing.
#[allow(clippy::too_many_lines)] // one linear flow: validate, decide, record, issue
pub async fn request(app: &App, new: NewGrant) -> CyResult<Report> {
    let usage = |code, msg: String| CyError::new(code, msg).exit(crate::output::EXIT_USAGE);
    Name::new(&new.subject).map_err(|e| usage("grant.bad_subject", format!("subject: {e}")))?;
    let profile = app.config.profile(&new.profile).ok_or_else(|| {
        usage("grant.unknown_profile", format!("no profile `{}`", new.profile))
            .hint("define it under [profiles.<name>] in cylinder.toml, or use github-worker / github-reader")
    })?;
    let mut repos = new
        .repos
        .iter()
        .map(|r| validate_repo(r))
        .collect::<CyResult<Vec<_>>>()?;
    repos.sort();
    repos.dedup();
    let harness = new
        .harness
        .clone()
        .or_else(|| profile.harness.clone())
        .unwrap_or_else(|| "agent".to_owned());
    Name::new(&harness).map_err(|e| usage("grant.bad_harness", format!("harness: {e}")))?;
    let duration = |v: Option<&String>, default: i64| -> CyResult<i64> {
        v.map_or(Ok(default), |s| {
            crate::clock::parse_duration(s).map_err(|e| usage("grant.bad_duration", e))
        })
    };
    let policy_max = app.config.max_ttl()?;
    let idle_ttl = duration(profile.idle_ttl.as_ref(), app.config.idle_ttl()?)?;
    let max_ttl = duration(
        new.max_ttl.as_ref().or(profile.max_ttl.as_ref()),
        policy_max,
    )?;
    let box_name = app.box_name()?;
    let mode = new.mode.unwrap_or(app.github_config()?.mode);
    let (requester, parent) = new.requester.clone().unwrap_or_else(requester_from_env);
    let capabilities = expand(&profile, &repos);
    if capabilities.is_empty() {
        return Err(
            usage("grant.empty", "the request names no capability".to_owned())
                .hint("profiles with `{repo}` templates need --repo"),
        );
    }
    let journal = app.journal()?;
    let host = Host::start(app).await?;
    let kernel = Kernel::new(
        app.config.kernel.clone(),
        policy::layers(requester, &app.config.policy),
    );
    let mut verdict = Verdict::Auto;
    let mut canonical = Vec::new();
    let mut denial = None;
    for c in &capabilities {
        let d = kernel.decide(&host.ctx(), c).await;
        if d.verdict == Verdict::Deny && denial.is_none() {
            denial = Some(
                d.reason
                    .clone()
                    .unwrap_or_else(|| format!("`{c}` is denied")),
            );
        }
        verdict = verdict.stricter(d.verdict);
        canonical.push(d.capability.unwrap_or_else(|| c.clone()));
    }
    if let Err(e) = crate::delivery::check_env(&profile.secret_env, &canonical) {
        host.stop().await;
        return Err(usage(
            "grant.bad_secret_env",
            format!("profile `{}`: {e}", new.profile),
        ));
    }
    let parsed: Vec<Capability> = canonical
        .iter()
        .filter_map(|c| Capability::parse(c).ok())
        .collect();
    verdict = verdict.stricter(policy::grant_floor(&parsed, max_ttl, policy_max));
    let reason = policy::grant_floor_reason(&parsed, max_ttl, policy_max);
    let request = Request {
        capabilities: canonical,
        repos,
        harness,
        box_name,
        mode,
        idle_ttl_ms: idle_ttl,
        max_ttl_ms: max_ttl,
        parent,
        installations: BTreeMap::new(),
        secret_env: profile.secret_env.clone(),
    };
    let now = app.clock.now_ms();
    let id = format!("g_{}", fsutil::random_hex(8));
    let state = match verdict {
        Verdict::Deny => State::Denied,
        Verdict::Auto => State::Approved,
        Verdict::Word | Verdict::Strong => State::Pending,
    };
    let code = (verdict == Verdict::Word).then(word_code);
    let summary = summary(&new.subject, &request, reason.as_deref());
    let pending_until =
        (state == State::Pending).then(|| now + app.config.pending_ttl().unwrap_or(0));
    let text = serde_json::to_string(&request).map_err(CyError::internal)?;
    journal.store().write(|tx| {
        tx.conn().execute(
            "INSERT INTO grants (id, subject, profile, requester, state, request, verdict, summary,
                                 code, error, created_at, decided_at, pending_until)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                new.subject,
                new.profile,
                requester.to_string(),
                state.as_str(),
                text,
                verdict.to_string(),
                summary,
                code,
                denial,
                now,
                (state != State::Pending).then_some(now),
                pending_until
            ],
        )?;
        let action = match state {
            State::Denied => "grant.denied",
            State::Pending => "grant.pending",
            _ => "grant.approved",
        };
        tx.audit(
            &Cause::new(KERNEL),
            action,
            &id,
            &json!({
                "subject": new.subject,
                "requester": requester,
                "verdict": verdict,
                "summary": summary,
                "code": code,
                "reason": denial,
            }),
        )
    })?;
    let grant = get(&journal, &id)?;
    if grant.state == State::Approved {
        let grant = issue(app, &host, grant).await?;
        host.stop().await;
        return Ok(result(app, &grant));
    }
    host.stop().await;
    Ok(result(app, &grant))
}

/// `cy grant resume`: issues an approved grant; active grants are returned as they are.
///
/// # Errors
///
/// A grant that is not approved or active, or a failure while issuing.
pub async fn resume(app: &App, id: &str) -> CyResult<Report> {
    let journal = app.journal()?;
    let grant = get(&journal, id)?;
    match grant.state {
        State::Approved => {
            let host = Host::start(app).await?;
            let grant = issue(app, &host, grant).await?;
            host.stop().await;
            Ok(result(app, &grant))
        }
        State::Active | State::Pending => Ok(result(app, &grant)),
        other => Err(CyError::new(
            "grant.not_resumable",
            format!("grant `{id}` is {}", other.as_str()),
        )),
    }
}

fn spec(app: &App, grant: &Grant) -> CyResult<Spec> {
    let (name, email) = app.config.identity()?;
    let cfg = app.github_config()?;
    Ok(Spec {
        grant: grant.id.clone(),
        job: grant.subject.clone(),
        harness: grant.request.harness.clone(),
        box_name: grant.request.box_name.clone(),
        name,
        email,
        signing_key: app.config.identity.signing_key.clone(),
        git_url: cfg.git_url(),
        git_host: cfg.git_host(),
    })
}

fn fail(journal: &Journal, id: &str, error: &CyError) -> CyResult<()> {
    journal.store().write(|tx| {
        tx.conn().execute(
            "UPDATE grants SET state = 'failed', error = ?1 WHERE id = ?2",
            params![error.message, id],
        )?;
        tx.audit(
            &Cause::new(KERNEL),
            "grant.failed",
            id,
            &json!({ "code": error.code, "error": error.message }),
        )
    })?;
    Ok(())
}

async fn issue(app: &App, host: &Host, grant: Grant) -> CyResult<Grant> {
    let journal = host.journal()?;
    match issue_inner(app, host, &grant).await {
        Ok(()) => get(&journal, &grant.id),
        Err(e) => {
            fail(&journal, &grant.id, &e)?;
            Err(e)
        }
    }
}

async fn issue_inner(app: &App, host: &Host, grant: &Grant) -> CyResult<()> {
    let cause = Cause::new(KERNEL);
    let spec = spec(app, grant)?;
    // Check every repository's coverage, then resolve any remaining organization owners.
    // Grants without GitHub capabilities or repositories need no GitHub App.
    let mut installations = BTreeMap::new();
    let owners = grant.request.owners();
    if !owners.is_empty() {
        let github = host.github()?;
        for repo in &grant.request.repos {
            let (owner, name) = repo.split_once('/').unwrap_or_default();
            let inst = github.installation_for(owner, name).await?;
            installations.insert(owner.to_owned(), inst);
        }
        for owner in owners {
            if !installations.keys().any(|o| o.eq_ignore_ascii_case(&owner)) {
                let inst = github.installation_for_org(&owner).await?;
                installations.insert(owner, inst);
            }
        }
        if grant.request.mode == Mode::User {
            github.user_token(&cause).await?;
        }
    }
    let now = app.clock.now_ms();
    let max_expires = now + grant.request.max_ttl_ms;
    let expires = (now + grant.request.idle_ttl_ms).min(max_expires);
    let journal = &host.journal()?;
    let fiber = journal.open_fiber(
        &cause,
        "grant",
        &json!({
            "grant": grant.id,
            "subject": grant.subject,
            "box": grant.request.box_name,
            "mode": grant.request.mode.to_string(),
        }),
        Some(expires),
    )?;
    let lease = fsutil::random_hex(32);
    let built = (|| -> CyResult<()> {
        let intent = journal.intent::<GrantFiles>(
            &cause,
            &fiber,
            "workspace and token cache",
            &NoPayload {},
        )?;
        let created = workspace::create(app, &spec, &lease);
        journal.commit::<GrantFiles>(&cause, intent, &NoPayload {})?;
        created.map(|_| ())
    })();
    if let Err(e) = built {
        let _ = journal.dispose_fiber(&cause, &fiber).await;
        return Err(e);
    }
    let mut request = grant.request.clone();
    request.installations = installations;
    let text = serde_json::to_string(&request).map_err(CyError::internal)?;
    let lease_hash = fsutil::hex(&<sha2::Sha256 as sha2::Digest>::digest(lease.as_bytes()));
    journal
        .store()
        .write(|tx| {
            let n = tx.conn().execute(
                "UPDATE grants SET state = 'active', request = ?1, fiber_id = ?2, lease_hash = ?3,
                               issued_at = ?4, max_expires_at = ?5, last_used_at = ?4, error = NULL
             WHERE id = ?6 AND state = 'approved'",
                params![text, fiber, lease_hash, now, max_expires, grant.id],
            )?;
            if n == 0 {
                return Err(cylinder_core::Error::Journal(format!(
                    "grant `{}` changed while it was being issued",
                    grant.id
                )));
            }
            tx.audit(
                &cause,
                "grant.issued",
                &grant.id,
                &json!({ "fiber": fiber, "expires_at": expires, "max_expires_at": max_expires }),
            )
        })
        .map_err(|e| CyError::new("grant.issue", e.to_string()))?;
    Ok(())
}

/// Whether an active grant is alive at `now`: its fiber is active and not past its expiry.
///
/// # Errors
///
/// `grant.inactive` or `grant.expired`.
pub fn live(journal: &Journal, grant: &Grant, now: i64) -> CyResult<()> {
    let inactive = || {
        CyError::new(
            "grant.inactive",
            format!("grant `{}` is {}", grant.id, grant.state.as_str()),
        )
    };
    if grant.state != State::Active {
        return Err(inactive());
    }
    let fiber_id = grant.fiber_id.as_deref().ok_or_else(inactive)?;
    if journal.fiber_state(fiber_id)?.as_deref() != Some("active") {
        return Err(inactive());
    }
    let fiber = journal.fiber(fiber_id)?;
    if fiber.expires_at.is_some_and(|e| e <= now) {
        return Err(CyError::new(
            "grant.expired",
            format!(
                "grant `{}` expired at {}",
                grant.id,
                rfc3339(fiber.expires_at.unwrap_or(now))
            ),
        )
        .hint("request a new grant"));
    }
    Ok(())
}

/// Slides an active grant's expiry after a mint or privileged call at `now`: `idle_ttl` from
/// now, never past its maximum.
///
/// # Errors
///
/// A database error.
pub fn slide(journal: &Journal, grant: &Grant, now: i64) -> CyResult<i64> {
    let fiber_id = grant.fiber_id.as_deref().ok_or_else(|| {
        CyError::new(
            "grant.inactive",
            format!("grant `{}` is not active", grant.id),
        )
    })?;
    let max = grant.max_expires_at.unwrap_or(i64::MAX);
    let expires = (now + grant.request.idle_ttl_ms).min(max);
    let cause = Cause::new(KERNEL);
    journal.set_expiry(&cause, fiber_id, Some(expires))?;
    journal.store().write(|tx| {
        tx.conn().execute(
            "UPDATE grants SET last_used_at = ?1 WHERE id = ?2",
            params![now, grant.id],
        )?;
        Ok(())
    })?;
    Ok(expires)
}

/// The SHAs pushed under a grant.
///
/// # Errors
///
/// A database error.
pub fn pushes(journal: &Journal, id: &str) -> CyResult<Vec<Value>> {
    Ok(journal.store().read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT local_ref, local_sha, remote_ref FROM pushes WHERE grant_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok(json!({
                "local_ref": r.get::<_, String>(0)?,
                "sha": r.get::<_, String>(1)?,
                "remote_ref": r.get::<_, String>(2)?,
            }))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })?)
}

/// Records `<local ref> <local sha> <remote ref> <remote sha>` lines from a `pre-push` hook.
///
/// # Errors
///
/// An inactive grant or a database error.
pub fn record_pushes(journal: &Journal, grant: &Grant, input: &str, now: i64) -> CyResult<usize> {
    let mut n = 0;
    journal.store().write(|tx| {
        for line in input.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() != 4 || parts[1].bytes().all(|b| b == b'0') {
                continue;
            }
            tx.conn().execute(
                "INSERT INTO pushes (grant_id, local_ref, local_sha, remote_ref, at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![grant.id, parts[0], parts[1], parts[2], now],
            )?;
            n += 1;
        }
        Ok(())
    })?;
    Ok(n)
}

/// Ends a grant: disposes its fiber (revoke, wipe) and records the pushed SHAs in audit.
/// Ending a grant that is already over succeeds without doing anything.
///
/// # Errors
///
/// `grant.not_found`, or a disposal that could not finish (it is retried by `cy gc`).
pub async fn end(app: &App, host: &Host, id: &str, reason: &str) -> CyResult<Report> {
    let journal = host.journal()?;
    let grant = get(&journal, id)?;
    let cause = Cause::new(KERNEL);
    match grant.state {
        State::Ended | State::Expired | State::Denied | State::Failed => {
            return Ok(Report::ok(
                json!({ "grant": id, "state": grant.state, "ended": false }),
                format!("grant {id} is already {}", grant.state.as_str()),
            ));
        }
        State::Pending | State::Approved => {
            journal.store().write(|tx| {
                tx.conn().execute(
                    "UPDATE grants SET state = 'ended', ended_at = ?1 WHERE id = ?2",
                    params![app.clock.now_ms(), id],
                )?;
                tx.audit(
                    &cause,
                    "grant.ended",
                    id,
                    &json!({ "reason": reason, "issued": false }),
                )
            })?;
            return Ok(Report::ok(
                json!({ "grant": id, "state": "ended", "ended": true }),
                format!("grant {id} withdrawn before it was issued"),
            ));
        }
        State::Active => {}
    }
    let fiber = grant.fiber_id.clone().unwrap_or_default();
    let report = journal.dispose_fiber(&cause, &fiber).await?;
    finish_end(app, &journal, &grant, &report, reason)
}

fn finish_end(
    app: &App,
    journal: &Journal,
    grant: &Grant,
    report: &DisposeReport,
    reason: &str,
) -> CyResult<Report> {
    if !report.complete {
        return Err(CyError::new(
            "grant.end_incomplete",
            format!(
                "grant `{}` could not be fully undone ({} failed, {} missing compensators, {} busy)",
                grant.id,
                report.failed,
                report.missing.len(),
                u8::from(report.busy)
            ),
        )
        .hint("run `cy doctor`; `cy gc` retries"));
    }
    let pushed = pushes(journal, &grant.id)?;
    journal.store().write(|tx| {
        tx.conn().execute(
            "UPDATE grants SET state = 'ended', ended_at = ?1 WHERE id = ?2 AND state = 'active'",
            params![app.clock.now_ms(), grant.id],
        )?;
        tx.audit(
            &Cause::new(KERNEL),
            "grant.ended",
            &grant.id,
            &json!({ "reason": reason, "pushed": pushed, "disposed": report.disposed }),
        )
    })?;
    Ok(Report::ok(
        json!({ "grant": grant.id, "state": "ended", "ended": true, "pushed": pushed, "disposed": report.disposed }),
        format!(
            "grant {} ended: {} resource(s) undone, {} push(es) recorded",
            grant.id,
            report.disposed,
            pushed.len()
        ),
    ))
}

/// What [`maintain`] did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Maintenance {
    /// Grants ended because their `cy run` wrapper is gone.
    pub reaped: Vec<String>,
    /// Grants marked expired because their fiber was disposed by expiry.
    pub expired: Vec<String>,
    /// The journal's garbage collection.
    pub gc: cylinder_core::journal::GcReport,
}

/// The lifecycle backstop run by `cy gc` and every non-hot command: ends grants whose
/// `cy run --end-on-exit` wrapper died (its lock is free), garbage-collects the journal (expiry,
/// crashed intents, interrupted disposals) and marks grants whose fiber is gone. No timer.
///
/// # Errors
///
/// A database error.
pub async fn maintain(app: &App, host: &Host) -> CyResult<Maintenance> {
    let journal = host.journal()?;
    let mut out = Maintenance::default();
    for grant in list(&journal)? {
        if grant.state != State::Active || !grant.end_on_exit {
            continue;
        }
        // Probe the existing lock read only: never create it or touch its directory's mode
        // (on a privileged box jobs open it through the group). A missing lock has no holder.
        let free = match fsutil::try_lock_existing(&app.run_dir(&grant.id).join("lock")) {
            Ok(lock) => lock.is_some(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => return Err(CyError::internal(e)),
        };
        if free
            && end(
                app,
                host,
                &grant.id,
                "cy run wrapper exited without ending the grant",
            )
            .await
            .is_ok()
        {
            out.reaped.push(grant.id.clone());
        }
    }
    out.gc = journal.gc(&Cause::new(KERNEL)).await?;
    for grant in list(&journal)? {
        if grant.state != State::Active {
            continue;
        }
        let gone = match grant.fiber_id.as_deref() {
            Some(f) => journal.fiber_state(f)?.as_deref() == Some("disposed"),
            None => true,
        };
        if gone {
            journal.store().write(|tx| {
                tx.conn().execute(
                    "UPDATE grants SET state = 'expired', ended_at = ?1 WHERE id = ?2 AND state = 'active'",
                    params![app.clock.now_ms(), grant.id],
                )?;
                tx.audit(&Cause::new(KERNEL), "grant.expired", &grant.id, &json!({}))
            })?;
            out.expired.push(grant.id.clone());
        }
    }
    Ok(out)
}

/// Marks a grant as held by a `cy run --end-on-exit` wrapper.
///
/// # Errors
///
/// A database error.
pub fn mark_end_on_exit(journal: &Journal, id: &str) -> CyResult<()> {
    journal.store().write(|tx| {
        tx.conn()
            .execute("UPDATE grants SET end_on_exit = 1 WHERE id = ?1", [id])?;
        Ok(())
    })?;
    Ok(())
}

/// Lists grants as a report.
///
/// # Errors
///
/// A database error.
pub fn list_report(app: &App) -> CyResult<Report> {
    let Some(journal) = app.existing_journal()? else {
        return Ok(Report::ok(json!({ "grants": [] }), "no grants"));
    };
    let grants = list(&journal)?;
    let items: Vec<Value> = grants
        .iter()
        .map(|g| {
            json!({
                "grant": g.id, "state": g.state, "subject": g.subject, "verdict": g.verdict,
                "repos": g.request.repos, "created_at": rfc3339(g.created_at),
            })
        })
        .collect();
    let text = if grants.is_empty() {
        "no grants".to_owned()
    } else {
        grants
            .iter()
            .map(|g| {
                format!(
                    "{}  {:<8}  {:<7}  {}  {}",
                    g.id,
                    g.state.as_str(),
                    g.verdict.to_string(),
                    g.subject,
                    g.request.repos.join(",")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(Report::ok(json!({ "grants": items }), text))
}

#[cfg(test)]
mod tests {
    use super::Request;
    use serde_json::json;

    #[test]
    fn owners_include_github_organizations_and_deduplicate_case() {
        let request: Request = serde_json::from_value(json!({
            "capabilities": ["github:ACME#organization-self-hosted-runners=write", "github:other#members=read", "secret:hidden/repo/agent/key#read", "k8s:cluster#view"],
            "repos": ["acme/app", "Acme/lib"],
            "harness": "agent", "box": "mac", "mode": "app-bot",
            "idle_ttl_ms": 1000, "max_ttl_ms": 1000, "parent": null,
        })).unwrap();
        assert_eq!(
            request.owners().into_iter().collect::<Vec<_>>(),
            ["acme", "other"]
        );
        assert!(!request.covers("acme/ungranted"));
    }
}
