//! Grants (L-1, L-2, L-4, L-7, L-11): requests, decisions, pending approval records, issuing,
//! sliding lifetimes, ending and lifecycle-driven cleanup.
//!
//! A grant's request record lives in the `grants` table through its whole life
//! (`pending → approved → active → ended | expired`, or `denied`, or `failed`). While it is
//! active it is also a durable journal fiber whose effects are the grant's resources, so ending,
//! expiry and rollback all dispose it through the journal, from any process.

use std::fmt::Write as _;
pub mod approve;
pub mod child;
pub mod partial;
pub mod scope;
pub mod wait;

use std::collections::{BTreeMap, BTreeSet};

use cylinder_core::journal::DisposeReport;
use cylinder_core::{Cause, Journal, Name, Tx};
use cylinder_plugin_sdk::protocol::{
    GuardExplanation, GuardObserved, GuardRequester, GuardReviewParams,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use self::partial::Choice;
pub use self::scope::{Scope, covering};
use crate::app::App;
use crate::clock::rfc3339;
use crate::fsutil;
use crate::github::{Installation, Mode};
use crate::host::Host;
use crate::kernel::capability::without_git;
use crate::kernel::prompt::{
    Explanation, MAX_WHAT, MAX_WHY, Prompt, StoredPrompt, one_line, quoted,
};
use crate::kernel::{Capability, Requester, Verdict};
use crate::output::{CyError, CyResult, Outcome, Report};
use crate::plugins::guards::{self, Note};
use crate::plugins::kinds::{self, Offered};
use crate::policy;
use crate::scope::Decider;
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

/// Who decided a grant, as the audit log and the approval contract name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecidedBy {
    /// Policy alone (`auto` and `deny`).
    Policy,
    /// The guard of an installed plugin, which can only refuse.
    Plugin,
    /// An orchestrator, in its own name.
    Orchestrator,
    /// An approver device, by a verified signature.
    Device,
    /// The owner key, by a verified signature.
    OwnerKey,
    /// The owner's presence at this box's prompt.
    LocalPresence,
    /// The owner's passphrase at this box's terminal.
    LocalPassphrase,
    /// The requester, who gave up.
    Requester,
    /// Nobody: time ran out.
    System,
}

impl DecidedBy {
    /// The name in the database and the audit log.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Policy => "policy",
            Self::Plugin => "plugin",
            Self::Orchestrator => "orchestrator",
            Self::Device => "device",
            Self::OwnerKey => "owner-key",
            Self::LocalPresence => "local-presence",
            Self::LocalPassphrase => "local-passphrase",
            Self::Requester => "requester",
            Self::System => "system",
        }
    }
}

/// How the box settled a caller's role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// It presented its grant's lease.
    Lease,
    /// It is a listed orchestrator user.
    Orchestrator,
    /// It only claimed the role; advisory.
    Env,
}

impl Via {
    /// The name in the approval contract.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lease => "lease",
            Self::Orchestrator => "orchestrator",
            Self::Env => "env",
        }
    }
}

/// The process that called `cy-priv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// Its user id.
    pub uid: u32,
    /// Its user name, when it has one.
    pub user: Option<String>,
    /// How its role was settled.
    pub via: Via,
}

/// What the box itself saw of a requester (`requester.observed` in the approval contract).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    /// The calling user's id.
    pub uid: u32,
    /// The calling user's name.
    pub user: Option<String>,
    /// How its role was settled.
    pub via: Via,
}

/// What this box can say about `caller`: nothing unless it is separated from its callers, since
/// a `cy` that runs as the agent's own user observes only what the agent tells it.
#[must_use]
pub fn observed(app: &App, caller: Option<&Caller>) -> Option<Observed> {
    let caller = caller.filter(|_| app.is_privileged())?;
    Some(Observed {
        uid: caller.uid,
        user: caller.user.clone(),
        via: caller.via,
    })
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
    /// The owner's relayed words, on a `word` grant approved before orchestrators decided in
    /// their own name.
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
    /// What the requester says it wants and why, when it said both.
    pub explanation: Option<Explanation>,
    /// The approval prompt as JSON (see [`stored_prompt`]).
    pub prompt: Option<String>,
    /// What the decider tells the requester, one line: the owner's note, or an orchestrator's
    /// reason (see `decided_by`).
    pub note: Option<String>,
    /// Who decided it (a [`DecidedBy`] name).
    pub decided_by: Option<String>,
    /// The approver device that decided it.
    pub device: Option<String>,
    /// An approved grant must be issued before this.
    pub approved_until: Option<i64>,
    /// What the approval covers; only a job's request has a scope.
    pub scope: Option<Scope>,
    /// The command the job named: its own words, recorded and not checked.
    pub command: Option<Vec<String>>,
    /// When the one run of a `once` grant started.
    pub run_started_at: Option<i64>,
    /// Decided (unix ms): approved, denied, or out of time.
    pub decided_at: Option<i64>,
    /// Set when it can be approved in part: the capabilities that come along with others.
    pub partial: Option<Vec<String>>,
    /// What the approver left out; `request` holds only the rest.
    pub refused: Vec<String>,
    /// What the guards of installed plugins, and the manifests of plugins with kinds, did to the
    /// request.
    pub guards: Vec<Note>,
    /// The plugins behind its capabilities, as they were when it was decided; also of what was
    /// refused (see [`Grant::offered`]). It stands in a column of its own, so that an older `cy` can
    /// still read the grant.
    pub plugins: Vec<Offered>,
    /// Why it ran out of time, when that was not the clock.
    pub code: Option<String>,
}

impl Grant {
    /// What plugins stand behind of the capabilities it holds.
    #[must_use]
    pub fn offered(&self) -> Vec<&Offered> {
        let held = |o: &&Offered| self.request.capabilities.contains(&o.capability);
        self.plugins.iter().filter(held).collect()
    }

    /// When someone, or policy, approved or denied it; `None` when nobody did.
    #[must_use]
    pub fn decision_at(&self) -> Option<i64> {
        let nobody = [DecidedBy::System, DecidedBy::Requester].map(DecidedBy::as_str);
        self.decided_at.filter(|_| {
            !self
                .decided_by
                .as_deref()
                .is_some_and(|by| nobody.contains(&by))
        })
    }
}

/// The prompt stored with a grant that needed an approval; `None` for other grants and for those
/// made before prompts were stored.
#[must_use]
pub fn stored_prompt(grant: &Grant) -> Option<StoredPrompt> {
    serde_json::from_str(grant.prompt.as_deref()?).ok()
}

const COLUMNS: &str = "id, subject, profile, requester, state, request, verdict, summary, \
                       quote, factor, error, fiber_id, lease_hash, created_at, pending_until, \
                       issued_at, max_expires_at, last_used_at, end_on_exit, explanation, prompt, note, \
                       decided_by, device, approved_until, scope, command, run_started_at, \
                       decided_at, partial, refused, guards, plugins, code";

/// The JSON columns a grant cannot be read without: its request and what was refused.
type Stored = (String, Option<String>);

fn row(r: &Row<'_>) -> rusqlite::Result<(Grant, Stored)> {
    let request: String = r.get(5)?;
    let refused: Option<String> = r.get(30)?;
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
            quote: r.get(8)?,
            factor: r.get(9)?,
            error: r.get(10)?,
            fiber_id: r.get(11)?,
            lease_hash: r.get(12)?,
            created_at: r.get(13)?,
            pending_until: r.get(14)?,
            issued_at: r.get(15)?,
            max_expires_at: r.get(16)?,
            last_used_at: r.get(17)?,
            end_on_exit: r.get::<_, i64>(18)? != 0,
            explanation: r
                .get::<_, Option<String>>(19)?
                .and_then(|e| serde_json::from_str(&e).ok()),
            prompt: r.get(20)?,
            note: r.get(21)?,
            decided_by: r.get(22)?,
            device: r.get(23)?,
            approved_until: r.get(24)?,
            scope: r.get::<_, Option<String>>(25)?.map(|s| scope::parse(&s)),
            command: r
                .get::<_, Option<String>>(26)?
                .and_then(|c| serde_json::from_str(&c).ok()),
            run_started_at: r.get(27)?,
            decided_at: r.get(28)?,
            partial: r
                .get::<_, Option<String>>(29)?
                .and_then(|p| serde_json::from_str(&p).ok()),
            refused: Vec::new(),
            guards: r
                .get::<_, Option<String>>(31)?
                .and_then(|g| serde_json::from_str(&g).ok())
                .unwrap_or_default(),
            // One that cannot be read binds nothing, and then nothing is handed out.
            plugins: r
                .get::<_, Option<String>>(32)?
                .and_then(|p| serde_json::from_str(&p).ok())
                .unwrap_or_default(),
            code: r.get(33)?,
        },
        (request, refused),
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
    journal.store().read(|conn| Ok(load(conn, id)?))?
}

/// [`get`] on a connection, for use inside a transaction.
fn load(conn: &Connection, id: &str) -> rusqlite::Result<CyResult<Grant>> {
    let found = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM grants WHERE id = ?1"),
            [id],
            row,
        )
        .optional()?;
    Ok(found
        .ok_or_else(|| not_found(id))
        .and_then(|(grant, request)| with_request(grant, &request)))
}

fn with_request(mut grant: Grant, (request, refused): &Stored) -> CyResult<Grant> {
    let corrupt = |what: &str, e: serde_json::Error| {
        CyError::new("grant.corrupt", format!("grant `{}` {what}: {e}", grant.id))
    };
    let request = serde_json::from_str(request).map_err(|e| corrupt("request", e))?;
    let refused = refused
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| corrupt("refused", e))?;
    grant.request = request;
    grant.refused = refused.unwrap_or_default();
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
        .map(|(grant, request)| with_request(grant, &request))
        .collect()
}

/// Audits a decision about a grant that was not issued yet, inside the transaction that made it,
/// and closes its approval request: every way out of `pending` and `approved` passes here. The
/// grant's row is already changed.
fn audit_decision(
    tx: &Tx<'_>,
    action: &str,
    id: &str,
    by: DecidedBy,
    mut data: Value,
) -> cylinder_core::Result<()> {
    data["decided_by"] = json!(by);
    let state = match action {
        "grant.approved" => "approved",
        "grant.denied" => "denied",
        "grant.expired" => "expired",
        _ => "withdrawn",
    };
    crate::approval::on_resolution(tx, id, state, by, &data)?;
    tx.audit(&Cause::new(KERNEL), action, id, &data)
}

/// The two ways a grant that was not issued runs out of time: nobody approved it before its
/// deadline, or nobody issued it in time after its approval. `?1` is now and `?2` the approved
/// lifetime, for grants approved before their deadline was stored.
const OVERDUE: &str = "((state = 'pending' AND pending_until <= ?1) OR \
                        (state = 'approved' AND COALESCE(approved_until, decided_at + ?2) <= ?1))";

fn overdue(conn: &Connection, now: i64, ttl: i64) -> cylinder_core::Result<Vec<(String, bool)>> {
    let found = conn
        .prepare(&format!(
            "SELECT id, state = 'pending' FROM grants WHERE {OVERDUE} ORDER BY created_at, id"
        ))?
        .query_map(params![now, ttl], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, bool)>>>()?;
    let mut out = Vec::new();
    for (id, pending) in found {
        // It was answered in time, and the answer is held.
        if !pending || crate::approval::held(conn, &id, now)?.is_none() {
            out.push((id, pending));
        }
    }
    Ok(out)
}

/// Marks a grant that ran out of time before it was issued as expired.
fn expire(tx: &Tx<'_>, id: &str, pending: bool, now: i64) -> cylinder_core::Result<()> {
    expire_with(tx, id, now, json!({ "pending": pending }))
}

fn expire_with(tx: &Tx<'_>, id: &str, now: i64, data: Value) -> cylinder_core::Result<()> {
    tx.conn().execute(
        "UPDATE grants SET state = 'expired', ended_at = ?1,
                           decided_at = COALESCE(decided_at, ?1),
                           decided_by = COALESCE(decided_by, 'system')
         WHERE id = ?2",
        params![now, id],
    )?;
    audit_decision(tx, "grant.expired", id, DecidedBy::System, data)
}

/// Expires every request that names a kind of `plugin` and is not issued yet, unless it was decided
/// for the tree `hash`: another version of a plugin needs a new decision. Returns their ids, and the
/// active grants whose next `cy run` is refused for the same reason.
///
/// # Errors
///
/// A database error.
pub fn plugin_changed(
    journal: &Journal,
    plugin: &str,
    hash: Option<&str>,
    now: i64,
) -> CyResult<(Vec<String>, Vec<String>)> {
    let mut found = (Vec::new(), Vec::new());
    for grant in list(journal)? {
        let stale = |o: &&Offered| o.plugin == plugin && Some(o.hash.as_str()) != hash;
        if !grant.offered().iter().any(stale) {
            continue;
        }
        match grant.state {
            State::Pending | State::Approved => found.0.push(grant.id),
            State::Active => found.1.push(grant.id),
            _ => {}
        }
    }
    let error = format!("the plugin {plugin} is not the version any more that was shown for it");
    journal.store().write(|tx| {
        // One that was decided or issued meanwhile is not in the way: issuing checks it again.
        let mut expired = Vec::new();
        for id in found.0.drain(..) {
            let n = tx.conn().execute(
                "UPDATE grants SET code = ?1, error = ?2
                 WHERE id = ?3 AND state IN ('pending', 'approved')",
                params![kinds::CHANGED, error, id],
            )?;
            if n == 1 {
                expire_with(
                    tx,
                    &id,
                    now,
                    json!({ "code": kinds::CHANGED, "plugin": plugin }),
                )?;
                expired.push(id);
            }
        }
        found.0 = expired;
        Ok(())
    })?;
    Ok(found)
}

/// Applies the answers whose time to be taken back is over, then marks every pending grant whose
/// approval deadline passed and every approved grant that was not issued in time as expired, with
/// one audit record each, and returns their ids. A grant whose answer is held does not expire. Every
/// command that reports or decides grants runs it first; there is no timer.
///
/// # Errors
///
/// A bad `[grants] approved_ttl` or a database error.
pub fn sweep(app: &App) -> CyResult<Vec<String>> {
    let Some(journal) = app.existing_journal()? else {
        return Ok(Vec::new());
    };
    // An answer that was given in time counts before the deadline is looked at.
    crate::approval::settle(app)?;
    let now = app.clock.now_ms();
    let ttl = app.config.approved_ttl()?;
    // The usual case takes no write lock.
    if journal
        .store()
        .read(|conn| overdue(conn, now, ttl))?
        .is_empty()
    {
        return Ok(Vec::new());
    }
    Ok(journal.store().write(|tx| {
        let found = overdue(tx.conn(), now, ttl)?;
        for (id, pending) in &found {
            expire(tx, id, *pending, now)?;
        }
        Ok(found.into_iter().map(|(id, _)| id).collect())
    })?)
}

/// The hold of a device's answer that has ended: the answer counts now, as of the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// The digest of the decision.
    pub decision: String,
    /// When it ended.
    pub until: i64,
}

/// Runs `decide` on the pending grant `id` in one write transaction, so that a grant is decided
/// once. A grant past its deadline is marked expired instead. While a device's answer is held,
/// nobody else decides; `ended` is that answer's own hold, whose deadline was looked at when the
/// answer was taken.
fn decide_pending(
    app: &App,
    id: &str,
    ended: Option<&Hold>,
    decide: impl FnOnce(&Tx<'_>, &Grant, i64) -> cylinder_core::Result<CyResult<()>>,
) -> CyResult<Grant> {
    let journal = app.journal()?;
    let now = app.clock.now_ms();
    let too_late = || {
        CyError::new(
            "approval.expired",
            format!("grant `{id}` was not approved in time"),
        )
        .hint("request it again")
    };
    journal.store().write(|tx| {
        let grant = match load(tx.conn(), id)? {
            Ok(grant) => grant,
            Err(e) => return Ok(Err(e)),
        };
        if grant.state == State::Expired && grant.issued_at.is_none() {
            return Ok(Err(too_late()));
        }
        if grant.state != State::Pending {
            return Ok(Err(not_pending(&grant)));
        }
        match (crate::approval::held(tx.conn(), id, now)?, ended) {
            (Some((digest, _)), Some(hold)) if digest == hold.decision => {
                return decide(tx, &grant, hold.until);
            }
            // Taken back or replaced since it was read.
            (_, Some(_)) => return Ok(Err(not_pending(&grant))),
            (Some((_, held)), None) => return Ok(Err(held)),
            (None, None) => {}
        }
        if grant.pending_until.is_some_and(|u| u <= now) {
            expire(tx, id, true, now)?;
            return Ok(Err(too_late()));
        }
        decide(tx, &grant, now)
    })??;
    get(&journal, id)
}

/// A command error that must undo the transaction it happened in.
#[allow(clippy::needless_pass_by_value)] // used as `map_err(rolled_back)`
fn rolled_back(e: CyError) -> cylinder_core::Error {
    cylinder_core::Error::Journal(e.message)
}

/// Refuses to decide the grant `id` while a device's answer is held for it: before anybody is asked
/// for anything.
fn not_held(app: &App, id: &str) -> CyResult<()> {
    let now = app.clock.now_ms();
    let held = app
        .journal()?
        .store()
        .read(|conn| crate::approval::held(conn, id, now))?;
    held.map_or(Ok(()), |(_, e)| Err(e))
}

fn not_pending(grant: &Grant) -> CyError {
    CyError::new(
        "approval.not_pending",
        format!("grant `{}` is {}", grant.id, grant.state.as_str()),
    )
}

/// A denial and what backs it.
#[derive(Debug, Clone)]
pub struct Denial {
    /// Who denied.
    pub by: DecidedBy,
    /// The approver device, for a device's decision.
    pub device: Option<String>,
    /// The owner's note to the requester, or the orchestrator's reason; kept as one line of at
    /// most 200 characters.
    pub note: Option<String>,
    /// The hold that ended, for a device's decision this box held.
    pub held: Option<Hold>,
    /// More fields for the audit record (an object), such as the signed decision.
    pub audit: Value,
}

/// `cy deny`: refuses a pending grant, with a note the requester sees as `owner says:` or
/// `orchestrator says:`.
///
/// # Errors
///
/// `approval.job` when a job denies on its own, `approval.reason_missing` when an orchestrator
/// gives no reason, or a grant that is not pending.
pub fn deny(app: &App, id: &str, by: DecidedBy, note: Option<&str>) -> CyResult<Report> {
    deny_with(
        app,
        id,
        Denial {
            by,
            device: None,
            note: note.map(str::to_owned),
            held: None,
            audit: Value::Null,
        },
    )
}

/// [`deny`] with the device and the audit data of a verified decision.
///
/// # Errors
///
/// As [`deny`].
pub fn deny_with(app: &App, id: &str, denial: Denial) -> CyResult<Report> {
    let Denial {
        by,
        device,
        note,
        held,
        audit,
    } = denial;
    // A signed decision counts whoever carries it: a waiting job may be the one that fetched it.
    let signed = matches!(by, DecidedBy::Device | DecidedBy::OwnerKey);
    if !signed && requester_from_env().0 == Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot deny grants"));
    }
    let note = clean_note(note.as_deref())?;
    let orchestrator = by == DecidedBy::Orchestrator;
    let grant = decide_pending(app, id, held.as_ref(), |tx, grant, now| {
        if orchestrator && note.is_none() {
            return Ok(Err(reason_missing("deny", id)));
        }
        tx.conn().execute(
            "UPDATE grants SET state = 'denied', decided_at = ?1, decided_by = ?2, device = ?3,
                               note = ?4
             WHERE id = ?5",
            params![now, by.as_str(), device, note, id],
        )?;
        let mut data = object(audit);
        data["by"] = json!(by);
        data["device"] = json!(device);
        data[if orchestrator { "reason" } else { "note" }] = json!(note);
        data["verdict"] = json!(grant.verdict);
        data["summary"] = json!(grant.summary);
        audit_decision(tx, "grant.denied", id, by, data)?;
        Ok(Ok(()))
    })?;
    // For whoever denied, a denied grant is success.
    let mut report = result(app, &grant);
    report.outcome = Outcome::Ok;
    Ok(report)
}

/// `value` when it is a JSON object, else an empty one.
fn object(value: Value) -> Value {
    if value.is_object() { value } else { json!({}) }
}

fn reason_missing(verb: &str, id: &str) -> CyError {
    CyError::new(
        "approval.reason_missing",
        format!("an orchestrator decides in its own name and says why; grant `{id}` stays pending"),
    )
    .exit(crate::output::EXIT_USAGE)
    .hint(format!("run `cy {verb} {id} --reason \"<why>\"`"))
}

/// The longest note or reason, in characters.
const MAX_NOTE: usize = 200;

/// A note or reason as one line; `None` when there is nothing to say.
fn clean_note(note: Option<&str>) -> CyResult<Option<String>> {
    let note = note.map(one_line).filter(|n| !n.is_empty());
    if note.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTE) {
        return Err(CyError::new(
            "approval.note_too_long",
            format!("a note or reason may have at most {MAX_NOTE} characters"),
        )
        .exit(crate::output::EXIT_USAGE));
    }
    Ok(note)
}

/// What the requester said, as one line each: `Ok(None)` unless both parts are there.
fn explain(what: Option<&str>, why: Option<&str>) -> CyResult<Option<Explanation>> {
    let part = |flag: &str, text: Option<&str>, max: usize| {
        let text = text.map(one_line).filter(|t| !t.is_empty());
        let length = text.as_ref().map_or(0, |t| t.chars().count());
        if length > max {
            return Err(CyError::new(
                "grant.explanation_too_long",
                format!(
                    "`{flag}` has {length} characters; at most {max} are shown to whoever decides"
                ),
            )
            .exit(crate::output::EXIT_USAGE)
            .hint("say it shorter; nothing is cut for you"));
        }
        Ok(text)
    };
    let what = part("--what", what, MAX_WHAT)?;
    let why = part("--why", why, MAX_WHY)?;
    Ok(what.zip(why).map(|(what, why)| Explanation { what, why }))
}

/// The refusal of a request someone would have to decide without knowing what it is for. The
/// hint is the call that was made, completed, so that the next try works.
fn unexplained(new: &NewGrant, verdict: Verdict) -> CyError {
    let given = |text: &Option<String>| text.as_deref().map(one_line).filter(|t| !t.is_empty());
    let (what, why) = (given(&new.what), given(&new.why));
    let missing = match (&what, &why) {
        (None, None) => "`--what` and `--why` are missing",
        (None, _) => "`--what` is missing",
        _ => "`--why` is missing",
    };
    let word = scope::shell_word;
    let mut call = format!(
        "cy grant {} --profile {}",
        word(&new.subject),
        word(&new.profile)
    );
    for repo in &new.repos {
        let _ = write!(call, " --repo {}", word(repo));
    }
    let mode = new.mode.map(|m| m.to_string());
    for (flag, value) in [
        ("--harness", &new.harness),
        ("--max-ttl", &new.max_ttl),
        ("--mode", &mode),
    ] {
        if let Some(value) = value {
            let _ = write!(call, " {flag} {}", word(value));
        }
    }
    let example = |given: Option<String>, example: &str| {
        workspace::sh_quote(given.as_deref().unwrap_or(example))
    };
    let _ = write!(
        call,
        " --what {} --why {}",
        example(
            what,
            "Push the parser fix to a branch and open a pull request"
        ),
        example(
            why,
            "The release build fails on empty input and the fix belongs in this repository"
        )
    );
    if !new.command.is_empty() {
        let _ = write!(call, " -- {}", scope::shell(&new.command));
    }
    CyError::new(
        "grant.explanation_missing",
        format!(
            "this grant needs an approval (`{verdict}`), and whoever decides must be able to \
             understand it: {missing}. Nothing was stored"
        ),
    )
    .exit(crate::output::EXIT_USAGE)
    .hint(format!(
        "ask again with both flags, in plain words for a person who has not followed your work.\n    \
         --what: what you will do with the access, in one sentence (at most {MAX_WHAT} characters)\n    \
         --why: why the task needs it and what you have now is not enough (at most {MAX_WHY} \
         characters)\n    \
         for example (put in your own words): {call}"
    ))
}

/// `repo` as the request keeps it: checked, in the case it was given, without a trailing `.git`.
/// Whatever could be another spelling of it is refused.
fn validate_repo(repo: &str) -> CyResult<String> {
    let bad = || {
        CyError::new(
            "grant.bad_repo",
            format!("`{repo}` is not an owner/name repository"),
        )
        .exit(crate::output::EXIT_USAGE)
    };
    let (owner, name) = without_git(repo).split_once('/').ok_or_else(bad)?;
    let owner_ok = !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let name_ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && without_git(name) == name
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
    /// What the requester wants to do, for the owner. Required with `why` unless the grant is
    /// `auto`; kept only when both are given.
    pub what: Option<String>,
    /// Why it needs this access.
    pub why: Option<String>,
    /// The program and arguments a job says it needs the access for; empty for none.
    pub command: Vec<String>,
    /// Who asks; default [`requester_from_env`].
    pub requester: Option<(Requester, Option<String>)>,
    /// The process that called `cy-priv`, for `requester.observed`.
    pub caller: Option<Caller>,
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

/// The id of the approval request made for a grant; `None` on a box without a roster, which has
/// no such table or no row for the grant.
fn request_id(app: &App, grant: &str) -> Option<String> {
    app.journal()
        .ok()?
        .store()
        .read(|conn| {
            let table: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master
                                WHERE type = 'table' AND name = 'approval_requests')",
                [],
                |r| r.get(0),
            )?;
            if !table {
                return Ok(None);
            }
            Ok(conn
                .query_row(
                    "SELECT id FROM approval_requests WHERE grant_id = ?1",
                    [grant],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .ok()?
}

/// `grant` as expired, when its time is up although it still says pending or approved.
fn overdue_now(app: &App, grant: &Grant) -> Option<Grant> {
    if !matches!(grant.state, State::Pending | State::Approved) {
        return None;
    }
    sweep(app).ok()?;
    get(&*app.journal().ok()?, &grant.id)
        .ok()
        .filter(|g| g.state == State::Expired)
}

/// Whose words the grant's note is.
fn decider(grant: &Grant) -> &'static str {
    if grant.decided_by.as_deref() == Some(DecidedBy::Orchestrator.as_str()) {
        "orchestrator"
    } else {
        "owner"
    }
}

/// Appends what must happen next to a grant that is not issued yet.
fn next_step(text: &mut String, grant: &Grant, needs: Option<&str>) {
    match needs {
        Some("word") => {
            let _ = write!(
                text,
                "\nneeds an orchestrator, which decides in its own name: `cy approve {id} --reason \
                 \"<why>\"` or `cy deny {id} --reason \"<why>\"`; the owner may decide it too. Then \
                 `cy grant resume {id}`",
                id = grant.id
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
}

/// The structured result of a grant operation.
#[must_use]
#[allow(clippy::too_many_lines)] // two flat lists: the JSON fields and the lines of the text
pub fn result(app: &App, grant: &Grant) -> Report {
    // Never report a grant as waiting when its time is up, whichever command asks.
    let swept = overdue_now(app, grant);
    let grant = swept.as_ref().unwrap_or(grant);
    let pending = grant.state == State::Pending;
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
    let offered = grant.offered();
    let warnings: Vec<&str> = separation_warning()
        .into_iter()
        .chain((!offered.is_empty() && !app.is_privileged()).then_some(kinds::ADVISORY))
        .collect();
    let mut help = scope::help(grant);
    if let Some(again) = partial::ask_again(grant) {
        help = Some(help.map_or(again.clone(), |h| format!("{h}\n{again}")));
    }
    let refused_by = guards::refusal(&grant.guards)
        .filter(|_| grant.decided_by.as_deref() == Some(DecidedBy::Plugin.as_str()));
    let mut json = json!({
        "grant": grant.id,
        "state": grant.state,
        "subject": grant.subject,
        "profile": grant.profile,
        "requester": grant.requester,
        "verdict": grant.verdict,
        "capabilities": grant.request.capabilities,
        "refused": grant.refused,
        "partial": partial::can_pick(grant),
        "repos": grant.request.repos,
        "mode": grant.request.mode.to_string(),
        "box": grant.request.box_name,
        "harness": grant.request.harness,
        "summary": grant.summary,
        "needs": needs,
        "pending_until": grant.pending_until.map(rfc3339),
        "request": request_id(app, &grant.id),
        "wait": pending.then(|| format!("cy grant wait {}", grant.id)),
        "prompt": stored_prompt(grant),
        "explanation": grant.explanation,
        "decided_by": grant.decided_by,
        "decided_at": grant.decision_at().map(rfc3339),
        "device": grant.device,
        "note": grant.note,
        "scope": grant.scope,
        "command": grant.command,
        "help": help,
        "workspace": workspace,
        "env": workspace.as_ref().map(|w| w.join("env")),
        "expires_at": expires_at.map(rfc3339),
        "max_expires_at": grant.max_expires_at.map(rfc3339),
        "error": grant.error,
        "warnings": warnings,
        "guards": grant.guards,
    });
    json["plugins"] = offered.iter().map(|o| o.told()).collect();
    if let Some(code) = &grant.code
        && grant.state == State::Expired
    {
        json["code"] = json!(code);
    }
    if let Some(note) = refused_by {
        json["code"] = json!(note.code());
        json["plugin"] = json!(note.plugin);
        json["reason"] = json!(note.reason);
    }
    let mut text = format!(
        "grant {}: {}\n{}",
        grant.id,
        grant.state.as_str(),
        grant.summary
    );
    if let Some(told) = partial::told(grant) {
        let _ = write!(text, "\n{told}");
    }
    let usable = matches!(grant.state, State::Approved | State::Active);
    for o in &offered {
        let _ = write!(text, "\n{}\n  {}", o.capability, o.words);
        if usable {
            let _ = write!(text, "\n  {}", o.usage());
            if !o.revocable {
                let _ = write!(text, "; it cannot be taken back");
            }
        }
    }
    if grant.state != State::Denied {
        for line in grant.guards.iter().flat_map(Note::lines) {
            let _ = write!(text, "\n{line}");
        }
    }
    next_step(&mut text, grant, needs);
    if partial::can_pick(grant) {
        let _ = write!(
            text,
            "\nto approve only a part, add `--only <capability>` (repeatable) to `cy approve`"
        );
    }
    if pending {
        let _ = write!(text, "\nto wait for the answer: cy grant wait {}", grant.id);
    }
    if let Some(help) = &help {
        let _ = write!(text, "\n{help}");
    }
    if let Some(note) = &grant.note {
        let _ = write!(text, "\n{} says: {}", decider(grant), quoted(note));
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
    // Agent text comes last, after everything cylinder says itself.
    if let Some(explanation) = grant.explanation.as_ref().filter(|_| pending) {
        if let Some(command) = &grant.command {
            let _ = write!(
                text,
                "\nrequester names the command: {}",
                scope::shell(command)
            );
        }
        let _ = write!(text, "\n{explanation}");
    }
    Report::with(outcome, json, text)
}

/// The capabilities `profile` asks for on `repos`, whose names go in as GitHub compares them: in
/// one case, so that no rule or label sees two spellings of a repository.
fn expand(profile: &crate::config::Profile, repos: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for template in &profile.capabilities {
        if template.contains("{repo}") {
            for repo in repos {
                out.push(template.replace("{repo}", &repo.to_ascii_lowercase()));
            }
        } else {
            out.push(template.clone());
        }
    }
    out.dedup();
    out
}

/// Refuses a repository that none of `capabilities` names: rules decide capabilities, so nobody
/// would decide about it, and the grant would serve it all the same.
fn every_repository_is_asked_for(repos: &[String], capabilities: &[String]) -> CyResult<()> {
    let capabilities = parse_capabilities(capabilities);
    let named = |repo: &&String| {
        capabilities
            .iter()
            .any(|c| c.provider() == "github" && c.resource().eq_ignore_ascii_case(repo))
    };
    match repos.iter().find(|r| !named(r)) {
        None => Ok(()),
        Some(repo) => Err(CyError::new(
            "grant.repo_not_asked_for",
            format!("the profile asks for nothing on `{repo}`, so the grant would not reach it"),
        )
        .exit(crate::output::EXIT_USAGE)
        .hint(
            "leave out that --repo, or use a profile with a `github:{repo}#…` capability such as \
             github-reader",
        )),
    }
}

/// Requests a grant: decides it and, when `auto`, issues it.
///
/// # Errors
///
/// A bad request (unknown profile, bad repository or subject, a repository the profile asks nothing
/// for, an explanation that is too long), `grant.no_provider` or `grant.unknown_access` for a
/// capability nobody on this box gives, `grant.delivers_twice`,
/// `grant.explanation_missing` when it needs an approval, or a failure while issuing.
#[allow(clippy::too_many_lines)] // one linear flow: validate, decide, record, issue
pub async fn request(app: &App, new: NewGrant) -> CyResult<Report> {
    let explanation = explain(new.what.as_deref(), new.why.as_deref())?;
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
    repos.sort_by_key(|r| r.to_ascii_lowercase());
    repos.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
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
    let pending_ttl = app.config.pending_ttl()?;
    let approved_ttl = app.config.approved_ttl()?;
    let policy_max = app.config.max_ttl()?;
    let idle_ttl = duration(profile.idle_ttl.as_ref(), app.config.idle_ttl()?)?;
    let max_ttl = duration(
        new.max_ttl.as_ref().or(profile.max_ttl.as_ref()),
        policy_max,
    )?;
    let box_name = app.box_name()?;
    let mut mode = new.mode.unwrap_or(app.github_config()?.mode);
    let (requester, parent) = new.requester.clone().unwrap_or_else(requester_from_env);
    let command = scope::named_command(new.command.clone(), parent.as_ref())?;
    let capabilities = expand(&profile, &repos);
    if capabilities.is_empty() {
        return Err(
            usage("grant.empty", "the request names no capability".to_owned())
                .hint("profiles with `{repo}` templates need --repo"),
        );
    }
    every_repository_is_asked_for(&repos, &capabilities)?;
    let journal = app.journal()?;
    let mut max_ttl = max_ttl;
    let mut child_ends_by = None;
    if let Some(parent) = &parent {
        sweep(app)?;
        let now = app.clock.now_ms();
        let (ends_by, own_mode) = journal
            .store()
            .read(|conn| Ok(child::admit(conn, parent)?))?
            .and_then(|()| {
                child::deliverable(app, &capabilities)?;
                let ends_by = child::ends_by(&journal, parent, now)?;
                Ok((ends_by, child::mode(&journal, parent, new.mode)?))
            })
            .map_err(|e| child::refuse(&journal, Some(parent), &new, e))?;
        max_ttl = max_ttl.min(ends_by - now);
        child_ends_by = Some(ends_by);
        mode = own_mode;
    }
    let host = Host::start(app).await?;
    let decider = Decider::new(app, &host, requester, &repos, &capabilities, None).await?;
    // Said before anything is decided: nobody could approve what nobody gives.
    let offered = decider.offered(&capabilities).and_then(|offered| {
        kinds::clash(&offered, &profile.secret_env, &capabilities)?;
        Ok(offered)
    });
    let offered = match offered {
        Ok(offered) => offered,
        Err(e) => {
            host.stop().await;
            return Err(child::refuse(&journal, parent.as_deref(), &new, e));
        }
    };
    let refused = match &parent {
        Some(parent) => partial::refused_to(&journal, parent)?,
        None => Vec::new(),
    };
    let mut verdict = Verdict::Auto;
    let mut canonical = Vec::new();
    let mut decisions = Vec::new();
    let mut denial = None;
    for c in &capabilities {
        let mut d = decider.decide(c);
        partial::hold(&mut d, &refused);
        if d.verdict == Verdict::Deny && denial.is_none() {
            denial = Some(
                d.reason
                    .clone()
                    .unwrap_or_else(|| format!("`{c}` is denied")),
            );
        }
        verdict = verdict.stricter(d.verdict);
        canonical.push(d.capability.clone().unwrap_or_else(|| c.clone()));
        decisions.push(d);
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
    // Said before any guard is started: nothing it answers would make up for it.
    let unexplained_at =
        |verdict| matches!(verdict, Verdict::Word | Verdict::Strong) && explanation.is_none();
    if unexplained_at(verdict) {
        host.stop().await;
        return Err(unexplained(&new, verdict));
    }
    let question = GuardReviewParams {
        box_name: box_name.clone(),
        requester: GuardRequester {
            role: requester.to_string(),
            harness: Some(harness.clone()),
            parent_grant: parent.clone(),
            observed: observed(app, new.caller.as_ref()).map(|o| GuardObserved {
                uid: o.uid,
                user: o.user,
                via: o.via.as_str().to_owned(),
            }),
        },
        job: Some(new.subject.clone()),
        profile: Some(new.profile.clone()),
        repos: repos.clone(),
        mode: mode.to_string(),
        idle_ttl_ms: idle_ttl,
        max_ttl_ms: max_ttl,
        scopes: parent.is_some().then(|| {
            [Scope::Once, Scope::Job]
                .map(|s| s.as_str().to_owned())
                .to_vec()
        }),
        command: command.clone(),
        capabilities: Vec::new(),
        requester_says: explanation.as_ref().map(|e| GuardExplanation {
            what: e.what.clone(),
            why: e.why.clone(),
        }),
    };
    let reviewed = match decider.review(app, question, &mut decisions).await {
        Ok(reviewed) => reviewed,
        Err(e) => {
            host.stop().await;
            return Err(e);
        }
    };
    let mut decided_by = DecidedBy::Policy;
    if denial.is_none() && guards::refusal(&reviewed.notes).is_some() {
        denial = Some(guards::refusals(&reviewed.notes));
        decided_by = DecidedBy::Plugin;
    }
    verdict = decisions.iter().fold(verdict, |v, d| v.stricter(d.verdict));
    max_ttl = max_ttl.min(reviewed.max_ttl_ms.unwrap_or(max_ttl));
    // What a rule grants a job at once is as narrow as an approval that names no scope.
    let scope = (verdict == Verdict::Auto && parent.is_some()).then_some(Scope::Once);
    let once_ttl = app.config.once_ttl()?;
    let hold = app.config.hold()?;
    if scope.is_some() {
        max_ttl = max_ttl.min(once_ttl);
    }
    if unexplained_at(verdict) {
        host.stop().await;
        return Err(unexplained(&new, verdict));
    }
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
    let summary = summary(&new.subject, &request, reason.as_deref());
    let pending = state == State::Pending;
    let pending_until = pending.then(|| (now + pending_ttl).min(child_ends_by.unwrap_or(i64::MAX)));
    let approved_until = (state == State::Approved).then(|| now + approved_ttl);
    let prompt = explanation
        .clone()
        .filter(|_| pending)
        .map(|explanation| {
            let prompt = Prompt::new(&decisions, None, None)
                .escalated(verdict, reason.as_deref())
                .guarded(&reviewed.notes);
            serde_json::to_string(&prompt.stored(explanation))
        })
        .transpose()
        .map_err(CyError::internal)?;
    let said = explanation
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(CyError::internal)?;
    let decided_by = (!pending).then_some(decided_by);
    let guards = (!reviewed.notes.is_empty())
        .then(|| serde_json::to_string(&reviewed.notes))
        .transpose()
        .map_err(CyError::internal)?;
    let approvals = if pending {
        crate::approval::usable(app)
    } else {
        None
    };
    if approvals.is_some()
        && let Err(e) = crate::approval::request::check_capabilities(&request.capabilities)
    {
        host.stop().await;
        return Err(e);
    }
    let offer = if pending {
        let along: Vec<String> = offered
            .iter()
            .filter(|o| o.comes_along)
            .map(|o| o.capability.clone())
            .collect();
        partial::offer(&host, &request, &along).await
    } else {
        partial::Offer::Whole(None)
    };
    let (picks, not_offered) = match offer {
        partial::Offer::Partial(required) => (
            Some(serde_json::to_string(&required).map_err(CyError::internal)?),
            None,
        ),
        partial::Offer::Whole(why) => (None, why.map(|e| e.code)),
    };
    let text = serde_json::to_string(&request).map_err(CyError::internal)?;
    let plugins = (!offered.is_empty())
        .then(|| serde_json::to_string(&offered))
        .transpose()
        .map_err(CyError::internal)?;
    let command = command
        .map(|c| serde_json::to_string(&c))
        .transpose()
        .map_err(CyError::internal)?;
    let stored = journal.store().write(|tx| {
        if let Some(parent) = &request.parent
            && let Err(e) = child::admit(tx.conn(), parent)?
        {
            return Ok(Err(e));
        }
        tx.conn().execute(
            "INSERT INTO grants (id, subject, profile, requester, state, request, verdict, summary,
                                 error, created_at, decided_at, pending_until, explanation,
                                 prompt, decided_by, approved_until, scope, command,
                                 partial, guards, plugins)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18, ?19, ?20, ?21)",
            params![
                id,
                new.subject,
                new.profile,
                requester.to_string(),
                state.as_str(),
                text,
                verdict.to_string(),
                summary,
                denial,
                now,
                (!pending).then_some(now),
                pending_until,
                said,
                prompt,
                decided_by.map(DecidedBy::as_str),
                approved_until,
                scope.map(Scope::as_str),
                command,
                picks,
                guards,
                plugins,
            ],
        )?;
        let action = match state {
            State::Denied => "grant.denied",
            State::Pending => "grant.pending",
            _ => "grant.approved",
        };
        let approval = if let Some(me) = &approvals {
            let grant = load(tx.conn(), &id)?.map_err(rolled_back)?;
            stored_prompt(&grant)
                .map(|p| {
                    crate::approval::on_pending(
                        tx,
                        me,
                        &grant,
                        &p,
                        observed(app, new.caller.as_ref()),
                        once_ttl,
                        hold,
                    )
                })
                .transpose()?
        } else {
            None
        };
        tx.audit(
            &Cause::new(KERNEL),
            action,
            &id,
            &json!({
                "request": approval,
                "subject": new.subject,
                "profile": new.profile,
                "requester": requester,
                "verdict": verdict,
                "unread_policies": decider.unread,
                "summary": summary,
                "reason": denial.as_deref().map(one_line),
                "plugin": guards::refusal(&reviewed.notes).map(|n| &n.plugin),
                "guards": reviewed.notes,
                "explanation": explanation,
                "command": new.command,
                "scope": scope,
                "decided_by": decided_by,
                "not_partial": not_offered,
                "plugins": offered.iter().map(|o| json!({
                    "capability": o.capability,
                    "plugin": o.plugin,
                    "version": o.version,
                    "hash": o.hash,
                })).collect::<Vec<_>>(),
            }),
        )?;
        Ok(Ok(()))
    })?;
    if let Err(e) = stored {
        host.stop().await;
        return Err(child::refuse(&journal, request.parent.as_deref(), &new, e));
    }
    let grant = get(&journal, &id)?;
    if grant.state == State::Approved {
        let grant = issue(app, &host, grant).await?;
        host.stop().await;
        return Ok(result(app, &grant));
    }
    host.stop().await;
    Ok(result(app, &grant))
}

/// One process at a time issues approved grants: a waiting agent and a `cy grant resume` would
/// otherwise both build the workspace, and the slower one's cleanup would remove it.
///
/// The system wakes the next holder and drops the lock of a process that dies. Waiting for it
/// blocks, so it happens off the async threads.
async fn issue_lock(app: &App) -> CyResult<std::fs::File> {
    let path = app.state_dir.join("resume.lock");
    tokio::task::spawn_blocking(move || fsutil::lock(&path))
        .await
        .map_err(CyError::internal)?
        .map_err(CyError::internal)
}

/// `cy grant resume`: issues an approved grant; active grants are returned as they are.
///
/// # Errors
///
/// `grant.expired`, a grant that is not approved or active, or a failure while issuing.
pub async fn resume(app: &App, id: &str) -> CyResult<Report> {
    let journal = app.journal()?;
    let _lock = match get(&journal, id)?.state {
        State::Approved => Some(issue_lock(app).await?),
        _ => None,
    };
    sweep(app)?;
    let grant = get(&journal, id)?;
    match grant.state {
        State::Approved => {
            let host = Host::start(app).await?;
            let grant = issue(app, &host, grant).await?;
            host.stop().await;
            Ok(result(app, &grant))
        }
        State::Active | State::Pending => Ok(result(app, &grant)),
        State::Expired => Err(expired(&grant)),
        other => Err(CyError::new(
            "grant.not_resumable",
            format!("grant `{id}` is {}", other.as_str()),
        )),
    }
}

fn expired(grant: &Grant) -> CyError {
    if grant.code.as_deref() == Some(kinds::CHANGED) {
        let why = grant.error.as_deref().unwrap_or("its plugin changed");
        return CyError::new(
            kinds::CHANGED,
            format!("grant `{}` was not issued: {why}", grant.id),
        )
        .hint("request a new grant");
    }
    let why = if grant.issued_at.is_some() {
        "has expired"
    } else if grant.quote.is_some() || grant.factor.is_some() || grant.approved_until.is_some() {
        "was approved but not issued in time"
    } else {
        "was not approved in time"
    };
    CyError::new("grant.expired", format!("grant `{}` {why}", grant.id)).hint("request a new grant")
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

/// Why a grant was not issued, and whether something it was given is still there.
struct NotIssued {
    error: CyError,
    left: bool,
}

impl<E: Into<CyError>> From<E> for NotIssued {
    /// Nothing was given out.
    fn from(error: E) -> Self {
        Self {
            error: error.into(),
            left: false,
        }
    }
}

/// Undoes what `fiber` holds after `error`, which then also says what plugins did not take back.
async fn undo(
    app: &App,
    journal: &Journal,
    cause: &Cause,
    fiber: &str,
    mut error: CyError,
) -> NotIssued {
    let done = dispose(app, journal, cause, fiber).await;
    if let Ok((_, left)) = &done {
        for l in left {
            let _ = write!(error.message, "\n{l}; `cy gc` tries again");
        }
    }
    NotIssued {
        error,
        left: !done.is_ok_and(|(report, _)| report.complete),
    }
}

/// Disposes `fiber` with the take-back steps of the plugins that have something open on it, and
/// returns what they left open.
async fn dispose(
    app: &App,
    journal: &Journal,
    cause: &Cause,
    fiber: &str,
) -> CyResult<(DisposeReport, Vec<kinds::Left>)> {
    let undoing = kinds::Undoing::of(app, journal, fiber).await?;
    let report = journal.dispose_fiber(cause, fiber).await;
    let left = kinds::left(journal, fiber);
    undoing.close().await;
    Ok((report?, left?))
}

/// Records that `grant` was not issued. An approval someone gave is still good until its deadline
/// when nothing was given out under it, so the grant stays `approved`; what policy allowed at
/// once is asked for again just as easily, and fails.
fn not_issued(journal: &Journal, grant: &Grant, why: NotIssued) -> CyResult<CyError> {
    let NotIssued { mut error, left } = why;
    let retry = !left
        && grant
            .decided_by
            .as_deref()
            .is_some_and(|by| by != DecidedBy::Policy.as_str());
    let (state, action) = if retry {
        (State::Approved, "grant.issue_failed")
    } else {
        (State::Failed, "grant.failed")
    };
    let kept = journal.store().write(|tx| {
        // A grant that was ended or expired meanwhile keeps that state.
        let n = tx.conn().execute(
            "UPDATE grants SET state = ?3, error = ?1 WHERE id = ?2 AND state = 'approved'",
            params![error.message, grant.id, state.as_str()],
        )?;
        if n == 1 {
            tx.audit(
                &Cause::new(KERNEL),
                action,
                &grant.id,
                &json!({ "code": error.code, "error": error.message }),
            )?;
        }
        Ok(n == 1)
    })?;
    if kept && retry {
        let until = grant
            .approved_until
            .map_or_else(String::new, |t| format!(" until {}", rfc3339(t)));
        let again = format!(
            "the approval still counts{until}: try again with `cy grant resume {}`",
            grant.id
        );
        error.hint = Some(match error.hint {
            Some(hint) => format!("{hint}; {again}"),
            None => again,
        });
    }
    Ok(error)
}

async fn issue(app: &App, host: &Host, grant: Grant) -> CyResult<Grant> {
    let journal = host.journal()?;
    // Before anything is made: the approval was for the plugins as they were shown.
    if let Err(e) = kinds::bound(app, &grant.offered()) {
        if e.code == kinds::CHANGED {
            for o in grant.offered() {
                plugin_changed(&journal, &o.plugin, None, app.clock.now_ms())?;
            }
            return Err(e);
        }
        return Err(not_issued(&journal, &grant, e.into())?);
    }
    match issue_inner(app, host, &grant).await {
        Ok(()) => get(&journal, &grant.id),
        Err(why) => Err(not_issued(&journal, &grant, why)?),
    }
}

/// Checks that the App covers every repository and account of `grant` and returns where it is
/// installed; in `user` mode also that there is a user token.
async fn installations(
    host: &Host,
    grant: &Grant,
    cause: &Cause,
) -> CyResult<BTreeMap<String, Installation>> {
    let mut found = BTreeMap::new();
    // Grants without GitHub capabilities or repositories need no GitHub App.
    let owners = grant.request.owners();
    if owners.is_empty() {
        return Ok(found);
    }
    let github = host.github()?;
    for repo in &grant.request.repos {
        let (owner, name) = repo.split_once('/').unwrap_or_default();
        let installation = github.installation_for(owner, name).await?;
        partial::can_issue(grant, &installation)?;
        found.insert(owner.to_owned(), installation);
    }
    for owner in owners {
        if !found.keys().any(|o| o.eq_ignore_ascii_case(&owner)) {
            let installation = github.installation_for_org(&owner).await?;
            partial::can_issue(grant, &installation)?;
            found.insert(owner, installation);
        }
    }
    if grant.request.mode == Mode::User {
        github.user_token(cause).await?;
    }
    Ok(found)
}

async fn issue_inner(app: &App, host: &Host, grant: &Grant) -> Result<(), NotIssued> {
    let cause = Cause::new(KERNEL);
    let spec = spec(app, grant)?;
    let installations = installations(host, grant, &cause)
        .await
        .map_err(|e| partial::cannot_issue(grant, e))?;
    let now = app.clock.now_ms();
    let journal = &host.journal()?;
    let mut max_expires = now + grant.request.max_ttl_ms;
    if let Some(parent) = &grant.request.parent {
        max_expires = max_expires.min(child::ends_by(journal, parent, now)?);
    }
    let expires = (now + grant.request.idle_ttl_ms).min(max_expires);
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
    let built = match built {
        // Last of what can fail, so that a plugin is not asked for nothing.
        Ok(()) => kinds::for_grant(app, journal, grant, &fiber, max_expires).await,
        e => e,
    };
    if let Err(e) = built {
        return Err(undo(app, journal, &cause, &fiber, e).await);
    }
    let mut request = grant.request.clone();
    request.installations = installations;
    let text = serde_json::to_string(&request).map_err(CyError::internal)?;
    let lease_hash = fsutil::hex(&<sha2::Sha256 as sha2::Digest>::digest(lease.as_bytes()));
    let activated = journal
        .store()
        .write(|tx| {
            let n = tx.conn().execute(
                "UPDATE grants SET state = 'active', request = ?1, fiber_id = ?2, lease_hash = ?3,
                               issued_at = ?4, max_expires_at = ?5, last_used_at = ?4, error = NULL
             WHERE id = ?6 AND state = 'approved'
               AND (?7 IS NULL OR EXISTS (SELECT 1 FROM grants WHERE id = ?7 AND state = 'active'))",
                params![
                    text,
                    fiber,
                    lease_hash,
                    now,
                    max_expires,
                    grant.id,
                    grant.request.parent
                ],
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
        .map_err(|e| CyError::new("grant.issue", e.to_string()));
    match activated {
        Ok(()) => Ok(()),
        // Withdrawn or expired meanwhile: leave no workspace behind.
        Err(e) => Err(undo(app, journal, &cause, &fiber, e).await),
    }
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
    // A child is never alive without its parent, also before the next command ends it.
    match &grant.request.parent {
        Some(parent) => live(journal, &get(journal, parent)?, now),
        None => Ok(()),
    }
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

/// Why a grant is ended, and by whom when that is not its requester.
#[derive(Debug, Clone)]
pub struct Ending<'a> {
    /// The reason, for the audit record.
    pub reason: &'a str,
    /// Who ends it.
    pub by: DecidedBy,
    /// The approver device, for a device's command.
    pub device: Option<&'a str>,
    /// More fields for the audit record (an object), such as the signed command.
    pub audit: Value,
}

impl Ending<'_> {
    /// `data` with the reason and, unless the requester ends its own grant, who did.
    fn audit(&self, mut data: Value) -> Value {
        data["reason"] = json!(self.reason);
        if self.by != DecidedBy::Requester {
            data["decided_by"] = json!(self.by);
            data["device"] = json!(self.device);
        }
        if let (Some(data), Some(more)) = (data.as_object_mut(), self.audit.as_object()) {
            data.extend(more.clone());
        }
        data
    }
}

/// Ends a grant: disposes its fiber (revoke, wipe) and records the pushed SHAs in audit.
/// Ending a grant that is already over succeeds without doing anything.
///
/// # Errors
///
/// `grant.not_found`, or a disposal that could not finish (it is retried by `cy gc`).
pub async fn end(app: &App, host: &Host, id: &str, reason: &str) -> CyResult<Report> {
    let ending = Ending {
        reason,
        by: DecidedBy::Requester,
        device: None,
        audit: Value::Null,
    };
    end_with(app, host, id, &ending).await
}

/// [`end`] for someone else than the requester, with what backs it. Every grant made from this
/// one ends with it, also when this one was over before; `children` in the report names them.
///
/// # Errors
///
/// As [`end`].
pub async fn end_with(app: &App, host: &Host, id: &str, ending: &Ending<'_>) -> CyResult<Report> {
    let journal = host.journal()?;
    // The parent first, so that nothing new can be made from it. One that cannot be finished now
    // still takes its children with it.
    let ended = end_one(app, host, id, ending).await;
    let below = Ending {
        reason: child::PARENT_ENDED,
        by: ending.by,
        device: ending.device,
        audit: ending.audit.clone(),
    };
    let mut queue = child::open_children(&journal, id)?;
    let mut children = Vec::new();
    let mut failed = None;
    while let Some(next) = queue.pop() {
        if children.contains(&next) {
            continue;
        }
        if let Err(e) = end_one(app, host, &next, &below).await {
            failed.get_or_insert(e);
        }
        // Grants made before the depth was limited may have children too.
        queue.extend(child::open_children(&journal, &next)?);
        children.push(next);
    }
    let mut report = ended?;
    if let Some(e) = failed {
        return Err(e);
    }
    if !children.is_empty() {
        let _ = write!(
            report.text,
            "; {} grant(s) made from it ended too",
            children.len()
        );
        report.json["children"] = json!(children);
    }
    Ok(report)
}

/// Ends one grant and nothing below it.
async fn end_one(app: &App, host: &Host, id: &str, ending: &Ending<'_>) -> CyResult<Report> {
    let journal = host.journal()?;
    let grant = get(&journal, id)?;
    let cause = Cause::new(KERNEL);
    match grant.state {
        State::Ended | State::Expired | State::Denied | State::Failed => {
            return Ok(already_over(&grant));
        }
        State::Pending | State::Approved => {
            let withdrawn = journal.store().write(|tx| {
                let n = tx.conn().execute(
                    "UPDATE grants SET state = 'ended', ended_at = ?1,
                                       decided_by = COALESCE(decided_by, ?3),
                                       device = COALESCE(device, ?4)
                     WHERE id = ?2 AND state IN ('pending', 'approved')",
                    params![app.clock.now_ms(), id, ending.by.as_str(), ending.device],
                )?;
                if n == 0 {
                    return Ok(false);
                }
                audit_decision(
                    tx,
                    "grant.ended",
                    id,
                    ending.by,
                    ending.audit(json!({ "issued": false })),
                )?;
                Ok(true)
            })?;
            if !withdrawn {
                return Err(CyError::new(
                    "grant.changed",
                    format!("grant `{id}` changed while it was being ended"),
                )
                .hint("run the command again"));
            }
            return Ok(Report::ok(
                json!({ "grant": id, "state": "ended", "ended": true }),
                format!("grant {id} withdrawn before it was issued"),
            ));
        }
        State::Active => {}
    }
    let fiber = grant.fiber_id.clone().unwrap_or_default();
    if !grant.plugins.is_empty() {
        // A run that was killed while a plugin was asked is known to be gone: do not wait for it.
        kinds::take_back_dead(app, &journal, &grant).await?;
    }
    let (report, left) = dispose(app, &journal, &cause, &fiber).await?;
    finish_end(app, &journal, &grant, &report, &left, ending)
}

fn already_over(grant: &Grant) -> Report {
    Report::ok(
        json!({ "grant": grant.id, "state": grant.state, "ended": false }),
        format!("grant {} is already {}", grant.id, grant.state.as_str()),
    )
}

fn finish_end(
    app: &App,
    journal: &Journal,
    grant: &Grant,
    report: &DisposeReport,
    left: &[kinds::Left],
    ending: &Ending<'_>,
) -> CyResult<Report> {
    if !report.complete {
        let mut why = format!(
            "grant `{}` could not be fully undone ({} failed, {} refused, {} missing \
             compensators, {} busy)",
            grant.id,
            report.failed,
            report.refused,
            report.missing.len(),
            u8::from(report.busy)
        );
        for l in left {
            let _ = write!(why, "\n{l}");
        }
        return Err(CyError::new("grant.end_incomplete", why).hint(if left.is_empty() {
            "run `cy doctor`; `cy gc` retries"
        } else {
            "`cy gc` tries again; until it succeeds the access may still work, so remove it at the \
             other system if you cannot wait"
        }));
    }
    let pushed = pushes(journal, &grant.id)?;
    let changed = journal.store().write(|tx| {
        let n = tx.conn().execute(
            "UPDATE grants SET state = 'ended', ended_at = ?1 WHERE id = ?2 AND state = 'active'",
            params![app.clock.now_ms(), grant.id],
        )?;
        if n == 1 {
            tx.audit(
                &Cause::new(KERNEL),
                "grant.ended",
                &grant.id,
                &ending.audit(json!({ "pushed": pushed, "disposed": report.disposed })),
            )?;
        }
        Ok(n == 1)
    })?;
    if !changed {
        // Another process finished it first, and recorded how.
        return Ok(already_over(&get(journal, &grant.id)?));
    }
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
    /// Grants marked expired: not approved or not issued in time, or their fiber was disposed by
    /// expiry.
    pub expired: Vec<String>,
    /// Grants ended because the grant they were made from is over.
    pub orphaned: Vec<String>,
    /// How many accesses of plugins were taken back whose run is gone.
    pub taken_back: usize,
    /// Accesses that plugins did not take back; the next command tries again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_taken_back: Vec<kinds::Left>,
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
    let mut out = Maintenance {
        expired: sweep(app)?,
        ..Maintenance::default()
    };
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
    for grant in list(&journal)? {
        if grant.state == State::Active && !grant.plugins.is_empty() {
            let taken = kinds::take_back_dead(app, &journal, &grant).await?;
            out.taken_back += taken.done;
            out.not_taken_back.extend(taken.left);
        }
    }
    if app.config.owner.pinned {
        for fiber in abandoned(&journal, app.clock.now_ms())? {
            let (report, left) = dispose(app, &journal, &Cause::new(KERNEL), &fiber).await?;
            out.taken_back += report.disposed;
            out.not_taken_back.extend(left);
        }
    }
    out.gc = journal.gc(&Cause::new(KERNEL)).await?;
    for fiber in out.gc.fibers.iter().filter(|f| !f.complete) {
        let left = kinds::left(&journal, &fiber.fiber)?;
        out.not_taken_back.extend(left);
    }
    for grant in list(&journal)? {
        if grant.state != State::Active {
            continue;
        }
        let gone = match grant.fiber_id.as_deref() {
            Some(f) => journal.fiber_state(f)?.as_deref() == Some("disposed"),
            None => true,
        };
        if gone {
            let changed = journal.store().write(|tx| {
                let n = tx.conn().execute(
                    "UPDATE grants SET state = 'expired', ended_at = ?1 WHERE id = ?2 AND state = 'active'",
                    params![app.clock.now_ms(), grant.id],
                )?;
                if n == 1 {
                    tx.audit(&Cause::new(KERNEL), "grant.expired", &grant.id, &json!({}))?;
                }
                Ok(n == 1)
            })?;
            if !changed {
                continue; // Ended by another process, which recorded it.
            }
            out.expired.push(grant.id.clone());
        }
    }
    let ending = Ending {
        reason: child::PARENT_ENDED,
        by: DecidedBy::System,
        device: None,
        audit: Value::Null,
    };
    for id in child::orphans(&journal)? {
        // One that cannot be finished now is tried again by the next command.
        if end_with(app, host, &id, &ending).await.is_ok() {
            out.orphaned.push(id);
        }
    }
    Ok(out)
}

/// How long a grant may take to be issued. Its plugins have less.
const ISSUE_TIME: i64 = 15 * crate::clock::MINUTE;

/// The fibers of grants whose issuing was killed after a plugin was asked: no grant has them, and
/// without this what the plugin gave would stay until they expire.
fn abandoned(journal: &Journal, now: i64) -> CyResult<Vec<String>> {
    let fibers: Vec<String> = journal.store().read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT f.id FROM fibers f LEFT JOIN grants g ON g.fiber_id = f.id
             WHERE f.kind = 'grant' AND f.state = 'active' AND g.id IS NULL AND f.created_at < ?1
             ORDER BY f.created_at, f.id",
        )?;
        let ids = stmt.query_map([now - ISSUE_TIME], |r| r.get(0))?;
        Ok(ids.collect::<Result<_, _>>()?)
    })?;
    let mut out = Vec::new();
    for fiber in fibers {
        if !kinds::left(journal, &fiber)?.is_empty() {
            out.push(fiber);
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
    sweep(app)?;
    let grants = list(&journal)?;
    let items: Vec<Value> = grants
        .iter()
        .map(|g| {
            json!({
                "grant": g.id, "state": g.state, "subject": g.subject, "verdict": g.verdict,
                "repos": g.request.repos, "created_at": rfc3339(g.created_at),
                "scope": g.scope, "command": g.command,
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
                    "{}  {:<8}  {:<7}  {}  {}{}",
                    g.id,
                    g.state.as_str(),
                    g.verdict.to_string(),
                    g.subject,
                    g.request.repos.join(","),
                    match g.scope {
                        Some(Scope::Once) => "  (one run)",
                        Some(Scope::Job) => "  (until the job ends)",
                        None => "",
                    }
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
