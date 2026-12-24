//! The box sync (design, "The box sync"): build a signed body, let a carrier carry it, take the
//! answer in the order roster, decisions, commands about decisions, other commands,
//! acknowledgements.
//!
//! A sync that takes a device's answer into hold stays until that answer counts ([`stay`]): it
//! waits at the hub for the owner to take it back, and applies it when he does not. So the
//! take-back finds somebody who listens, also on a box that only syncs from a timer.
//!
//! Nothing here can lose anything: what the hub did not acknowledge is handed over again by the
//! next sync. What was acknowledged is read from the signed body that was sent, not from what the
//! box knows by then, so a change made during a call is not taken for delivered.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use cylinder_approval::sync::{
    Audit, AuditRecord, CommandResult, CommandState, MAX_WAIT_SECONDS, RefusedRequest, Resolution,
    SyncAnswer, SyncBody, SyncScope, Wait,
};
use cylinder_approval::{JsonText, PublicKey, Refusal, Signed, Verb, Verified};
use cylinder_core::{Cause, Journal, Tx};
use futures::future::BoxFuture;
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::apply::{self, Object, Outcome, What};
use super::carrier::{Call, Carrier, Http, HubError, Method, TOTAL, WAIT_EXTRA};
use super::hold::{self, Taken};
use super::store::{self, Me};
use super::{refusal_error, request};
use crate::app::App;
use crate::clock::{DAY, MINUTE};
use crate::fsutil;
use crate::grant::{self, Grant, State};
use crate::output::{CyError, CyResult};

/// The most audit records in one call.
const MAX_RECORDS: usize = 500;
/// Audit text in one call, well under what the hub takes.
const MAX_RECORD_BYTES: usize = 4 * 1024 * 1024;
/// The most requests, resolutions and command results in one call.
const MAX_ITEMS: usize = 50;
/// The most decisions and commands taken from one answer.
const MAX_DELIVERIES: usize = 200;
/// The first sync starts at most this far back, and older requests are not handed over.
const HISTORY: i64 = 7 * DAY;
/// How long a hub that did not answer is left alone.
const BREAKER: i64 = 5 * MINUTE;
/// A sync stays for answers that count within this time.
const STAY: Duration = Duration::from_secs(10);
/// A sync that stays ends after this time, whatever comes in. The hub gives the sync of its own
/// box thirty seconds.
const STAY_AT_MOST: Duration = Duration::from_secs(20);
/// The least time between two calls while nothing happens: a hub from before 1.14 does not wait.
const PAUSE: Duration = Duration::from_secs(1);

/// Whose view of the box a sync body holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Everything: for orchestrators and the sync service.
    All,
    /// Only the requests made from this grant: for the job that holds it.
    Job(String),
}

/// What a carrier takes to the hub: `signed` goes to `POST /v1/box/sync`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncOut {
    /// The hub's addresses, in the order to try them.
    pub urls: Vec<String>,
    /// The signed body.
    pub signed: Signed,
    /// How long the hub may hold the call.
    pub wait_s: u32,
    /// What became of answers whose time was over: the body says it already.
    #[serde(default)]
    pub settled: SyncReport,
}

/// What a sync did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    /// Whether the hub answered.
    pub reached: bool,
    /// Whether nobody answered there, as when the owner's Mac sleeps. A hub that refused the call
    /// or answered nonsense is a fault, not away.
    pub away: bool,
    /// Why it did not, or what it refused.
    pub hub_error: Option<String>,
    /// The version of a newer roster that was taken.
    pub roster: Option<u64>,
    /// Grants a decision approved.
    pub approved: Vec<String>,
    /// Grants a decision denied.
    pub denied: Vec<String>,
    /// Refused decisions, commands and rosters, with the reason.
    pub refused: Vec<String>,
    /// Commands that were handled.
    pub commands: usize,
    /// Answers this sync took that do not count yet: they can be taken back.
    #[serde(default)]
    pub held: Vec<Holding>,
    /// Requests whose answer is not held any more: it counts, was refused or was taken back.
    #[serde(default)]
    pub over: Vec<String>,
    /// Requests and grant snapshots the hub did not take, with why. Nothing changes at this box.
    pub undelivered: Vec<String>,
    /// Audit records the hub has now taken.
    pub records: usize,
    /// Whether there is more to hand over.
    pub more: bool,
}

/// An answer that is held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holding {
    /// The request.
    pub request: String,
    /// What is left of the hold.
    pub left_ms: i64,
}

impl SyncReport {
    /// Whether the hub should hear what became of what it handed over.
    #[must_use]
    pub fn has_news(&self) -> bool {
        self.commands > 0
            || !(self.held.is_empty() && self.over.is_empty())
            || !(self.approved.is_empty() && self.denied.is_empty() && self.refused.is_empty())
    }

    /// Adds what became of a decision about `request`.
    fn add(&mut self, request: &str, outcome: Outcome) {
        match outcome {
            Outcome::Applied { grant, verb } => match verb {
                Verb::Approve => self.approved.push(grant),
                Verb::Deny => self.denied.push(grant),
            },
            Outcome::Held | Outcome::Known => {}
            Outcome::Refused(r) => self.refused.push(format!(
                "decision for {}: {}",
                request::clean(request),
                r.code
            )),
        }
    }

    /// Adds what a later sync did.
    pub fn merge(&mut self, other: Self) {
        self.reached = other.reached;
        self.away = other.away;
        self.hub_error = other.hub_error.or(self.hub_error.take());
        self.roster = other.roster.or(self.roster);
        self.approved.extend(other.approved);
        self.denied.extend(other.denied);
        self.refused.extend(other.refused);
        self.undelivered.extend(other.undelivered);
        let again =
            |id: &String| other.over.contains(id) || other.held.iter().any(|h| h.request == *id);
        self.held.retain(|h| !again(&h.request));
        self.held.extend(other.held);
        self.over.extend(other.over);
        self.commands += other.commands;
        self.records += other.records;
        self.more = other.more;
    }
}

// Out

/// This box's ways to the hub: its own one first, then the roster's.
pub(crate) fn hub_urls(app: &App, me: &Me) -> CyResult<Vec<String>> {
    let mut urls: Vec<String> = store::read_meta(app, store::HUB_LOCAL)?
        .into_iter()
        .collect();
    urls.extend(me.roster.hub.urls.iter().cloned());
    Ok(urls)
}

/// Remembers that the hub did not answer: calls that can wait are skipped for five minutes.
///
/// # Errors
///
/// A database error.
pub fn hub_failed(app: &App) -> CyResult<()> {
    let until = (app.clock.now_ms() + BREAKER).to_string();
    app.journal()?
        .store()
        .write(|tx| Ok(store::set_meta(tx, store::HUB_DOWN_UNTIL, Some(&until))?))?;
    Ok(())
}

/// Forgets that the hub was away: for a sync someone asked for.
///
/// # Errors
///
/// A database error.
pub fn retry_hub(app: &App) -> CyResult<()> {
    app.journal()?
        .store()
        .write(|tx| Ok(store::set_meta(tx, store::HUB_DOWN_UNTIL, None)?))?;
    Ok(())
}

fn hub_is_down(conn: &Connection, now: i64) -> rusqlite::Result<bool> {
    // A clock that was set back must not keep the hub away for longer than the breaker.
    Ok(store::meta_number(conn, store::HUB_DOWN_UNTIL)?
        .is_some_and(|until| now < until && until <= now + BREAKER))
}

/// Whether a call should be left out: the hub was away just now and no request waits.
fn can_wait(conn: &Connection, now: i64) -> rusqlite::Result<bool> {
    Ok(hub_is_down(conn, now)? && !has_open_request(conn)?)
}

fn has_open_request(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM approval_requests WHERE state = 'pending')",
        [],
        |r| r.get(0),
    )
}

/// The last audit record the hub has; on a box that never synced, the last one that is too old to
/// hand over.
fn audit_after(conn: &Connection, now: i64) -> rusqlite::Result<i64> {
    if let Some(seq) = store::meta_number(conn, store::AUDIT_ACKED)? {
        return Ok(seq);
    }
    conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM audit WHERE at < ?1",
        [now - HISTORY],
        |r| r.get(0),
    )
}

fn audit_records(conn: &Connection, after: i64) -> cylinder_core::Result<Vec<AuditRecord>> {
    let mut stmt = conn.prepare(
        "SELECT seq, at, plugin, action, subject, data, prev_hash, hash FROM audit
         WHERE seq > ?1 ORDER BY seq LIMIT ?2",
    )?;
    let mut rows = stmt.query(params![after, i64::try_from(MAX_RECORDS).unwrap_or(500)])?;
    let mut out = Vec::new();
    let mut size = 0;
    while let Some(r) = rows.next()? {
        let data: String = r.get(5)?;
        size += data.len();
        if size > MAX_RECORD_BYTES && !out.is_empty() {
            break;
        }
        out.push(AuditRecord {
            seq: r.get(0)?,
            at: r.get(1)?,
            plugin: r.get(2)?,
            action: r.get(3)?,
            subject: r.get(4)?,
            data: JsonText::new(data).map_err(super::failed)?,
            prev_hash: r.get(6)?,
            hash: r.get(7)?,
        });
    }
    Ok(out)
}

/// The grants the records are about, by their own id or by their journal fiber.
fn touched(conn: &Connection, records: &[AuditRecord]) -> rusqlite::Result<BTreeSet<String>> {
    let mut by_fiber = conn.prepare("SELECT id FROM grants WHERE fiber_id = ?1")?;
    let mut exists = conn.prepare("SELECT 1 FROM grants WHERE id = ?1")?;
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for r in records {
        let data: Value = serde_json::from_str(r.data.as_str()).unwrap_or_default();
        let named = data["grant"].as_str().map(str::to_owned);
        for id in named.into_iter().chain([r.subject.clone()]) {
            if !seen.insert(id.clone()) {
                continue;
            }
            if exists.exists([&id])? {
                out.insert(id);
            } else if let Some(grant) = by_fiber.query_row([&id], |r| r.get(0)).optional()? {
                out.insert(grant);
            }
        }
    }
    Ok(out)
}

fn children(conn: &Connection, grant: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT id FROM grants WHERE json_extract(request, '$.parent') = ?1 ORDER BY created_at, id",
    )?
    .query_map([grant], |r| r.get(0))?
    .collect()
}

/// A grant as `GET /v1/grants` lists it (contract 5.3), with every field a box knows.
fn snapshot(journal: &Journal, grant: &Grant, children: &[String]) -> Value {
    let active = grant.state == State::Active;
    let idle_expires_at = grant
        .fiber_id
        .as_ref()
        .filter(|_| active)
        .and_then(|f| journal.fiber(f).ok()?.expires_at);
    let plugin = crate::plugins::guards::refusal(&grant.guards)
        .filter(|_| grant.decided_by.as_deref() == Some("plugin"))
        .map(|n| n.plugin.as_str());
    json!({
        "id": grant.id,
        "state": grant.state,
        "tier": grant.verdict,
        "title": request::title(grant),
        "explanation": grant.explanation,
        "summary": grant.summary,
        "job": grant.subject,
        "profile": grant.profile,
        "repos": grant.request.repos,
        "mode": grant.request.mode.to_string(),
        "harness": grant.request.harness,
        "requester": grant.requester,
        "parent_grant": grant.request.parent,
        "children": children,
        // Said as `policy` with the plugin's name: a hub from before 1.12 knows no plugin and
        // would refuse the grant. A newer one shows `plugin`.
        "decided_by": plugin.map_or(grant.decided_by.as_deref(), |_| Some("policy")),
        "plugin": plugin,
        "device": grant.device,
        "capabilities": request::capabilities(grant, &grant.request.capabilities),
        "refused": request::capabilities(grant, &grant.refused),
        "created_at": grant.created_at,
        "decided_at": grant.decision_at(),
        "issued_at": grant.issued_at,
        "last_used_at": grant.last_used_at,
        "idle_expires_at": idle_expires_at,
        "max_expires_at": grant.max_expires_at,
        "max_ttl_ms": grant.request.max_ttl_ms,
        "scope": grant.scope,
        "command": grant.command,
    })
}

struct Handover {
    requests: Vec<Signed>,
    resolutions: Vec<Resolution>,
    commands: Vec<CommandResult>,
    audit: Audit,
    grants: BTreeSet<String>,
}

/// SQL over `approval_requests r` for the requests in `scope`; `?1` is the scope's grant.
const IN_SCOPE: &str = "(?1 IS NULL OR EXISTS (SELECT 1 FROM grants g WHERE g.id = r.grant_id
                         AND json_extract(g.request, '$.parent') = ?1))";

fn hand_over(
    conn: &Connection,
    key: &PublicKey,
    scope: &Scope,
    now: i64,
) -> cylinder_core::Result<Handover> {
    let job = match scope {
        Scope::All => None,
        Scope::Job(grant) => Some(grant.as_str()),
    };
    // Open requests go along every time: a hub that lost its folder gets them back.
    let new = store::requests(
        conn,
        &format!(
            "WHERE ((r.sent = 0 AND r.created_at > ?2) OR r.state = 'pending') AND {IN_SCOPE}
             AND (r.hub_refusal IS NULL OR r.retry_at <= ?3)
             ORDER BY r.sent, r.state = 'pending' DESC, r.created_at LIMIT {MAX_ITEMS}"
        ),
        &[&job, &(now - HISTORY), &now],
    )?;
    // The hub must know a request before it hears how it ended.
    let offered: BTreeSet<&str> = new.iter().map(|r| r.id.as_str()).collect();
    let mut resolutions = Vec::new();
    for row in store::requests(
        conn,
        &format!(
            "WHERE (r.resolution_sent = 0 OR (r.state = 'pending' AND r.held_until IS NOT NULL))
             AND r.created_at > ?2 AND {IN_SCOPE}
             ORDER BY r.created_at DESC LIMIT {}",
            2 * MAX_ITEMS
        ),
        &[&job, &(now - HISTORY)],
    )? {
        if (row.sent || offered.contains(row.id.as_str()))
            && let Some(resolution) = store::resolution(conn, &row)?
        {
            resolutions.push(resolution);
        }
    }
    let requests = new.iter().map(|r| r.signed(key)).collect();
    if job.is_some() {
        // A job hears and says nothing about anyone else.
        return Ok(Handover {
            requests,
            resolutions,
            commands: own_command_results(conn, job)?,
            audit: Audit::default(),
            grants: BTreeSet::new(),
        });
    }
    let after = audit_after(conn, now)?;
    let records = audit_records(conn, after)?;
    let grants = touched(conn, &records)?;
    Ok(Handover {
        requests,
        resolutions,
        commands: command_results(conn)?,
        audit: Audit { after, records },
        grants,
    })
}

/// Results of commands the hub has not heard: of those that counted, and of refused ones that
/// are not a stranger's copy of one that counted.
fn command_results(conn: &Connection) -> cylinder_core::Result<Vec<CommandResult>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, state, at, message FROM approval_commands WHERE sent = 0
         UNION ALL
         SELECT subject, CASE code WHEN 'expired' THEN 'expired' ELSE 'refused' END, at, message
         FROM approval_refusals
         WHERE kind = 'command' AND sent = 0 AND subject LIKE 'cm\\_%' ESCAPE '\\'
           AND subject NOT IN (SELECT id FROM approval_commands)
         LIMIT {MAX_ITEMS}"
    ))?;
    let rows = stmt.query_map([], command_result)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn command_result(r: &rusqlite::Row<'_>) -> rusqlite::Result<CommandResult> {
    Ok(CommandResult {
        id: r.get(0)?,
        state: serde_json::from_value(json!(r.get::<_, String>(1)?))
            .unwrap_or(CommandState::Refused),
        at: r.get(2)?,
        message: r.get(3)?,
    })
}

/// Of those, the results of commands about the answers to the requests of `job`.
fn own_command_results(
    conn: &Connection,
    job: Option<&str>,
) -> cylinder_core::Result<Vec<CommandResult>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT c.id, c.state, c.at, c.message FROM approval_commands c
         JOIN approval_requests r ON r.id = c.request
         WHERE c.sent = 0 AND {IN_SCOPE} LIMIT {MAX_ITEMS}"
    ))?;
    let rows = stmt.query_map([job], command_result)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Builds and signs what this box has to tell the hub. `wait` is a request and the seconds the
/// hub may hold the call until it is decided. `None` on a box without a roster, and while the hub
/// is known to be away and no request waits.
///
/// # Errors
///
/// A roster or key that does not count, or a database error.
pub fn sync_out(app: &App, scope: &Scope, wait: Option<(&str, u32)>) -> CyResult<Option<SyncOut>> {
    let Some(me) = Me::load(app)? else {
        return Ok(None);
    };
    let settled = settled(app, scope)?;
    grant::sweep(app)?;
    let journal = app.journal()?;
    if let (Scope::Job(parent), Some((request, _))) = (scope, wait) {
        let mine = journal.store().read(|conn| {
            Ok(store::has_tables(conn)?
                && !store::requests(
                    conn,
                    &format!("WHERE {IN_SCOPE} AND r.id = ?2"),
                    &[&Some(parent), &request],
                )?
                .is_empty())
        })?;
        if !mine {
            return Err(CyError::new(
                "approval.scope",
                "a job can wait only for its own requests",
            ));
        }
    }
    let now = app.clock.now_ms();
    let key = me.public();
    let found = journal.store().read(|conn| {
        if !store::has_tables(conn)? || (wait.is_none() && can_wait(conn, now)?) {
            return Ok(None);
        }
        hand_over(conn, &key, scope, now).map(Some)
    })?;
    let Some(found) = found else {
        return Ok(None);
    };
    let grants = found
        .grants
        .iter()
        .map(|id| {
            let children = journal.store().read(|conn| Ok(children(conn, id)?))?;
            Ok(snapshot(&journal, &grant::get(&journal, id)?, &children))
        })
        .collect::<CyResult<Vec<_>>>()?;
    let held = match wait {
        None => None,
        Some((request, _)) => journal
            .store()
            .read(|conn| Ok(store::request(conn, request)?))?
            .and_then(|row| row.held),
    };
    // While an answer is held, the hub answers for a take-back, and not later than it counts.
    let wait = wait.map(|(request, seconds)| Wait {
        request: request.to_owned(),
        seconds: held
            .as_ref()
            .and_then(|h| u32::try_from(h.left_ms(now).div_euclid(1000) + 1).ok())
            .unwrap_or(MAX_WAIT_SECONDS)
            .min(seconds)
            .min(MAX_WAIT_SECONDS),
        holding: held.as_ref().map(|h| h.digest.clone()),
    });
    let wait_s = wait.as_ref().map_or(0, |w| w.seconds);
    let body = SyncBody {
        v: cylinder_approval::VERSION,
        box_name: me.name.clone(),
        time: now,
        nonce: fsutil::random_hex(16),
        roster_version: me.roster.version,
        requests: found.requests,
        resolutions: found.resolutions,
        grants,
        audit: found.audit,
        commands: found.commands,
        wait,
        // A job carries the answer, and may not learn what anyone else asked for.
        scope: matches!(scope, Scope::Job(_)).then_some(SyncScope::Requests),
    };
    let signed = Signed::seal(&body, &me.key).map_err(refusal_error)?;
    Ok(Some(SyncOut {
        urls: hub_urls(app, &me)?,
        signed: signed.signed().clone(),
        wait_s,
        settled,
    }))
}

/// Applies the answers whose time is over and says so, to a job only about its own requests.
fn settled(app: &App, scope: &Scope) -> CyResult<SyncReport> {
    let mut report = SyncReport::default();
    for (request, outcome) in hold::settle(app)? {
        let theirs = match scope {
            Scope::All => true,
            Scope::Job(parent) => !app
                .journal()?
                .store()
                .read(|conn| {
                    let filter = format!("WHERE {IN_SCOPE} AND r.id = ?2");
                    Ok(store::requests(conn, &filter, &[&Some(parent), &request])?)
                })?
                .is_empty(),
        };
        if theirs {
            report.add(&request, outcome);
            report.over.push(request);
        }
    }
    Ok(report)
}

// In

/// Takes the hub's answer to `sent`, the body [`sync_out`] signed. Nothing in the answer is
/// trusted: a roster has to be the owner's and newer, and decisions and commands are checked
/// against the roster held then. An answer that was held and whose time is over counts before
/// anything in this answer is looked at: a take-back that comes with it is too late.
///
/// # Errors
///
/// `sent` is not this box's, the answer is not one, or a database error.
pub async fn sync_in(app: &App, sent: &Signed, answer: &[u8]) -> CyResult<SyncReport> {
    let off = || CyError::new("approval.off", "this box has no roster");
    let mut me = Me::load(app)?.ok_or_else(off)?;
    let body: Verified<SyncBody> = sent.open(&me.public()).map_err(refusal_error)?;
    let answer: SyncAnswer = serde_json::from_slice(answer).map_err(|e| {
        CyError::new(
            "approval.hub_answer",
            format!("the hub's answer is malformed: {e}"),
        )
    })?;
    let (about_decisions, others): (Vec<&Signed>, Vec<&Signed>) = answer
        .commands
        .iter()
        .partition(|c| apply::is_about_a_decision(c));
    let mut report = SyncReport {
        reached: true,
        ..SyncReport::default()
    };
    let mut trouble = None;
    let mut held = BTreeSet::new();
    {
        let _lock = store::lock(app)?;
        // Approvals may have been turned off meanwhile: then the answer must not bring them back.
        Me::load(app)?.ok_or_else(off)?;
        if let Some(signed) = &answer.roster {
            report.roster = take_roster(app, &me, signed, &mut report.refused)?;
        }
        // Read again under the lock: this roster is the one decisions are checked against.
        me = Me::load(app)?.ok_or_else(off)?;
        // A job that carried this hears only about its own requests, which its body names.
        let named = body.scope.is_some().then(|| named(&body));
        match hold::settle_locked(app) {
            Ok(done) => {
                for (request, outcome) in done {
                    if named.as_ref().is_none_or(|n| n.contains(&request)) {
                        report.add(&request, outcome);
                        report.over.push(request);
                    }
                }
            }
            Err(e) => trouble = Some(e),
        }
        for delivery in answer.decisions.iter().take(MAX_DELIVERIES) {
            match apply::decision(app, &me, &delivery.request, &delivery.signed) {
                Ok(outcome) => {
                    if outcome == Outcome::Held {
                        held.insert(delivery.request.clone());
                    }
                    report.add(&delivery.request, outcome);
                }
                // One that cannot be handled now must not hold up the others.
                Err(e) => trouble = Some(e),
            }
        }
        for signed in about_decisions.iter().take(MAX_DELIVERIES) {
            match hold::command(app, &me, signed) {
                Ok(taken) => {
                    report.commands += 1;
                    match taken {
                        Taken::Undone(request) => {
                            held.remove(&request);
                            report.over.push(request);
                        }
                        Taken::HeldLonger(request) => {
                            held.insert(request);
                        }
                        Taken::Nothing => {}
                    }
                }
                Err(e) => trouble = Some(e),
            }
        }
        report.held = still_held(app, &held)?;
    }
    if !others.is_empty()
        && let Some(_lock) = apply::command_lock(app)?
    {
        for signed in others.iter().take(MAX_DELIVERIES) {
            match apply::command(app, &me, signed).await {
                Ok(Some(_)) => report.commands += 1,
                Ok(None) => {}
                Err(e) => trouble = Some(e),
            }
        }
    }
    acknowledge(app, &body, &answer, &mut report)?;
    trouble.map_or(Ok(report), Err)
}

/// The requests a body hands over, by their own word: this box signed it.
fn named(body: &SyncBody) -> BTreeSet<String> {
    let requests = body
        .requests
        .iter()
        .filter_map(|s| serde_json::from_slice::<Value>(&s.body_bytes().ok()?).ok())
        .filter_map(|b| Some(b["id"].as_str()?.to_owned()));
    let told = body.resolutions.iter().map(|r| r.request.clone());
    let waited = body.wait.iter().map(|w| w.request.clone());
    requests.chain(told).chain(waited).collect()
}

/// Those of `requests` whose answer is held now, with what is left.
fn still_held(app: &App, requests: &BTreeSet<String>) -> CyResult<Vec<Holding>> {
    let now = app.clock.now_ms();
    let mut out = Vec::new();
    for id in requests {
        let row = app
            .journal()?
            .store()
            .read(|conn| Ok(store::request(conn, id)?))?;
        if let Some(held) = row.and_then(|r| r.held) {
            out.push(Holding {
                request: id.clone(),
                left_ms: held.left_ms(now),
            });
        }
    }
    Ok(out)
}

fn take_roster(
    app: &App,
    me: &Me,
    signed: &Signed,
    refused: &mut Vec<String>,
) -> CyResult<Option<u64>> {
    let refusal = match store::take_roster(app, signed)? {
        Ok(new) => return Ok(Some(new.version)),
        // The one this box holds already, or another call was faster.
        Err(Refusal::Stale { held, offered }) if held == offered => return Ok(None),
        Err(refusal) => refusal,
    };
    refused.push(format!("roster: {}", refusal.code()));
    let object = Object {
        what: What::Roster,
        signed,
        about: "roster",
        grant: None,
    };
    let now = app.clock.now_ms();
    app.journal()?
        .store()
        .write(|tx| apply::refuse(tx, me, &object, &refusal.into(), now))?;
    Ok(None)
}

/// Remembers that the hub did not take a request: it is offered again only when the hub names a
/// time for it (it is full for now), and not before. Anything else is final and goes into the audit
/// log once, so that the owner sees it. The request stays open at this box either way.
fn not_taken(
    tx: &Tx<'_>,
    refused: &RefusedRequest,
    now: i64,
    report: &mut SyncReport,
) -> cylinder_core::Result<()> {
    let text = |s: &str| request::clean(s).chars().take(200).collect::<String>();
    let why = format!("{} ({})", text(&refused.message), text(&refused.code));
    let retry_at = refused
        .retry_after_ms
        .map(|ms| now + ms.clamp(1000, 60 * MINUTE));
    let Some(id) = &refused.request else {
        return Ok(());
    };
    let changed = tx.conn().execute(
        "UPDATE approval_requests SET hub_refusal = ?2, retry_at = ?3 WHERE id = ?1",
        params![id, why, retry_at],
    )?;
    if changed == 0 {
        return Ok(());
    }
    report.undelivered.push(format!("request {id}: {why}"));
    if retry_at.is_none() {
        let grant: String = tx.conn().query_row(
            "SELECT grant_id FROM approval_requests WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        tx.audit(
            &Cause::new(super::PLUGIN),
            "approval.refused",
            id,
            &json!({
                "kind": "request", "request": id, "grant": grant,
                "reason": text(&refused.code), "message": format!("the hub did not take it: {why}"),
            }),
        )?;
    }
    Ok(())
}

/// Keeps which of the snapshots in `sent` the hub did not take, and forgets what it said about the
/// others before. A snapshot is sent again when its grant changes.
fn snapshots_taken(
    tx: &Tx<'_>,
    sent: &SyncBody,
    refused: &[RefusedRequest],
    now: i64,
    report: &mut SyncReport,
) -> cylinder_core::Result<()> {
    let text = |s: &str| request::clean(s).chars().take(200).collect::<String>();
    for id in sent.grants.iter().filter_map(|g| g["id"].as_str()) {
        tx.conn().execute(
            "DELETE FROM approval_refusals WHERE kind = 'grant' AND subject = ?1",
            [id],
        )?;
        let Some(why) = refused.iter().find(|r| r.grant.as_deref() == Some(id)) else {
            continue;
        };
        let (code, message) = (text(&why.code), text(&why.message));
        tx.conn().execute(
            "INSERT INTO approval_refusals (digest, kind, subject, code, message, at, sent)
             VALUES (?1, 'grant', ?2, ?3, ?4, ?5, 1)",
            params![format!("grant:{id}"), id, code, message, now],
        )?;
        report
            .undelivered
            .push(format!("grant {id}: {message} ({code})"));
    }
    Ok(())
}

/// Records what the hub has, as far as `sent` really held it and it is still true.
fn acknowledge(
    app: &App,
    sent: &SyncBody,
    answer: &SyncAnswer,
    report: &mut SyncReport,
) -> CyResult<()> {
    let acked = &answer.acked;
    let sent_ids: BTreeSet<String> = sent
        .requests
        .iter()
        .filter_map(|s| serde_json::from_slice::<Value>(&s.body_bytes().ok()?).ok())
        .filter_map(|b| Some(b["id"].as_str()?.to_owned()))
        .collect();
    let now = app.clock.now_ms();
    let (records, more) = app.journal()?.store().write(|tx| {
        let conn = tx.conn();
        for id in acked.requests.iter().filter(|id| sent_ids.contains(*id)) {
            conn.execute(
                "UPDATE approval_requests SET sent = 1, hub_refusal = NULL, retry_at = NULL
                 WHERE id = ?1",
                [id],
            )?;
        }
        for refused in &answer.refused {
            if refused
                .request
                .as_ref()
                .is_some_and(|id| sent_ids.contains(id))
            {
                not_taken(tx, refused, now, report)?;
            }
        }
        snapshots_taken(tx, sent, &answer.refused, now, report)?;
        for told in &sent.resolutions {
            if !acked.resolutions.contains(&told.request) {
                continue;
            }
            // The request may have changed while the call was on its way.
            if let Some(row) = store::request(conn, &told.request)?
                && row.sent
                && store::resolution(conn, &row)?.as_ref() == Some(told)
            {
                conn.execute(
                    "UPDATE approval_requests SET resolution_sent = 1 WHERE id = ?1",
                    [&told.request],
                )?;
            }
        }
        for told in &sent.commands {
            if acked.commands.contains(&told.id) {
                conn.execute(
                    "UPDATE approval_commands SET sent = 1 WHERE id = ?1",
                    [&told.id],
                )?;
                conn.execute(
                    "UPDATE approval_refusals SET sent = 1 WHERE kind = 'command' AND subject = ?1",
                    [&told.id],
                )?;
            }
        }
        let before = audit_after(conn, now)?;
        let last = sent.audit.records.last().map_or(before, |r| r.seq);
        // Never past what was handed over, whatever the hub says, and never back.
        let after = acked.audit_seq.min(last).max(before);
        if !sent.audit.records.is_empty() {
            store::set_meta(tx, store::AUDIT_ACKED, Some(&after.to_string()))?;
        }
        store::set_meta(tx, store::HUB_DOWN_UNTIL, None)?;
        let more: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM audit WHERE seq > ?1)",
            [after],
            |r| r.get(0),
        )?;
        Ok((after - before, more && after > before))
    })?;
    report.records = usize::try_from(records).unwrap_or(0);
    report.more = more;
    Ok(())
}

// Together

/// One sync over the built-in carrier: out, carry, in, and [`stay`] when it took an answer into
/// hold. A hub that does not answer is not an error: [`SyncReport::reached`] is `false` then, and
/// calls that can wait are skipped for five minutes.
///
/// # Errors
///
/// This box's own state: a roster or key that does not count, or a database error.
pub async fn sync(app: &App, wait: Option<(&str, u32)>) -> CyResult<SyncReport> {
    let Some(me) = Me::load(app)? else {
        return Ok(SyncReport::default());
    };
    let carrier = Http::new(&hub_urls(app, &me)?);
    sync_with(app, &carrier, wait).await
}

/// [`sync`] over another carrier.
///
/// # Errors
///
/// As [`sync`].
pub async fn sync_with(
    app: &App,
    carrier: &dyn Carrier,
    wait: Option<(&str, u32)>,
) -> CyResult<SyncReport> {
    let mut report = exchange(app, carrier, wait).await?;
    stay(&mut report, |wait| {
        Box::pin(async move {
            let wait = wait
                .as_ref()
                .map(|(request, seconds)| (request.as_str(), *seconds));
            once(app, carrier, wait, TOTAL).await
        })
    })
    .await?;
    Ok(report)
}

/// What one call brought.
#[derive(Debug, Default)]
pub(crate) struct Heard {
    /// What it did.
    pub report: SyncReport,
    /// Whether the hub should hear what became of what it handed over. What the body of this very
    /// call said ([`SyncOut::settled`]) is told already.
    pub news: bool,
}

impl Heard {
    /// Puts what was settled before the call beside what the call brought.
    pub(crate) fn new(settled: SyncReport, brought: SyncReport) -> Self {
        let news = brought.reached && brought.has_news();
        let mut report = settled;
        report.merge(brought);
        Self { report, news }
    }
}

/// Stays with the hub until the answers in `report` count or were taken back, as far as that takes
/// no longer than [`STAY`]. `call` makes one call; with a request and seconds the hub holds it for
/// that request.
///
/// The box applies an answer itself, in the first call after its time is over. It needs no hub for
/// that: when the hub is away, this waits here.
pub(crate) async fn stay<'a>(
    report: &mut SyncReport,
    call: impl Fn(Option<(String, u32)>) -> BoxFuture<'a, CyResult<Option<Heard>>>,
) -> CyResult<()> {
    let started = Instant::now();
    let ends = |held: &[Holding]| -> Vec<(String, Instant)> {
        let now = Instant::now();
        let left = |h: &Holding| Duration::from_millis(u64::try_from(h.left_ms).unwrap_or(0));
        held.iter()
            .map(|h| (h.request.clone(), now + left(h)))
            .collect()
    };
    let mut held = ends(&report.held);
    while started.elapsed() < STAY_AT_MOST {
        let turn = Instant::now();
        let Some((request, end)) = held.iter().min_by_key(|(_, end)| *end).cloned() else {
            break;
        };
        let left = end.saturating_duration_since(turn);
        if left > STAY {
            break;
        }
        let seconds = u32::try_from(left.as_millis().div_ceil(1000)).unwrap_or(1);
        let wait = Some((request.clone(), seconds.max(1)));
        let Some(Heard {
            report: mut seen,
            news,
        }) = call(wait).await?
        else {
            break;
        };
        let over = seen.over.contains(&request);
        if !news && !over {
            // Nothing came, or nobody answered. The next call finds the answer counted.
            let now = Instant::now();
            let until = if seen.reached {
                end.min(turn + PAUSE)
            } else {
                end
            };
            tokio::time::sleep(until.saturating_duration_since(now)).await;
        }
        if (news || (!over && Instant::now() >= end))
            && let Some(told) = call(None).await?
        {
            seen.merge(told.report);
        }
        held.retain(|(id, end)| !seen.over.contains(id) && *end > Instant::now());
        for (id, end) in ends(&seen.held) {
            held.retain(|(other, _)| *other != id);
            held.push((id, end));
        }
        report.merge(seen);
    }
    report
        .held
        .retain(|h| held.iter().any(|(id, _)| *id == h.request));
    Ok(())
}

/// One sync without staying: a call, and a second one when the hub should hear what became of what
/// it handed over.
///
/// # Errors
///
/// As [`sync`].
pub async fn exchange(
    app: &App,
    carrier: &dyn Carrier,
    wait: Option<(&str, u32)>,
) -> CyResult<SyncReport> {
    let budget = TOTAL;
    let started = Instant::now();
    let mut report = SyncReport::default();
    if wait.is_none() {
        match publish_pending(app, carrier, budget).await? {
            Ok(()) => {}
            Err(HubError::Away(why)) => {
                hub_failed(app)?;
                report.away = true;
                report.hub_error = Some(HubError::Away(why).to_string());
                return Ok(report);
            }
            // The sync may work all the same; say what is wrong with the roster.
            Err(e) => report.hub_error = Some(e.to_string()),
        }
    }
    let left = budget.saturating_sub(started.elapsed());
    let Some(first) = once(app, carrier, wait, left).await? else {
        return Ok(report);
    };
    report.merge(first.report);
    // Tell the hub at once what became of what it handed over: a device may be waiting.
    if first.news {
        let left = if wait.is_some() {
            budget
        } else {
            budget.saturating_sub(started.elapsed())
        };
        if let Some(second) = once(app, carrier, None, left).await? {
            report.merge(second.report);
        }
    }
    Ok(report)
}

/// `None` when there is nothing to call for.
async fn once(
    app: &App,
    carrier: &dyn Carrier,
    wait: Option<(&str, u32)>,
    left: Duration,
) -> CyResult<Option<Heard>> {
    let Some(out) = sync_out(app, &Scope::All, wait)? else {
        return Ok(None);
    };
    let failed = |away: bool, why: String| -> CyResult<SyncReport> {
        hub_failed(app)?;
        Ok(SyncReport {
            away,
            hub_error: Some(why),
            ..SyncReport::default()
        })
    };
    let within = if wait.is_some() {
        Duration::from_secs(u64::from(out.wait_s)) + WAIT_EXTRA
    } else {
        left
    };
    let brought = match carrier.call(sync_call(&out.signed, within)?).await {
        Ok(answer) => match sync_in(app, &out.signed, &answer).await {
            Err(e) if e.code == "approval.hub_answer" => failed(false, e.message),
            other => other,
        },
        Err(e) => {
            if matches!(&e, HubError::Refused { code, .. } if code == "unauthenticated") {
                store::publish_again(app)?;
            }
            failed(matches!(e, HubError::Away(_)), e.to_string())
        }
    }?;
    Ok(Some(Heard::new(out.settled, brought)))
}

/// The HTTP call that hands `signed` to the hub.
///
/// # Errors
///
/// The body cannot be written as JSON.
pub fn sync_call(signed: &Signed, within: Duration) -> CyResult<Call> {
    Ok(Call {
        method: Method::Post,
        path: "/v1/box/sync".to_owned(),
        body: serde_json::to_vec(signed).map_err(CyError::internal)?,
        within,
    })
}

/// Publishes a roster signed on this machine that the hub does not have yet, unless the call can
/// wait.
async fn publish_pending(
    app: &App,
    carrier: &dyn Carrier,
    within: Duration,
) -> CyResult<Result<(), HubError>> {
    let now = app.clock.now_ms();
    let needed = match app.existing_journal()? {
        None => false,
        Some(journal) => journal.store().read(|conn| {
            Ok(store::has_tables(conn)?
                && store::meta(conn, store::UNPUBLISHED)?.is_some()
                && !can_wait(conn, now)?)
        })?,
    };
    if needed {
        publish(app, carrier, within).await
    } else {
        Ok(Ok(()))
    }
}

/// Publishes this box's roster to the hub.
///
/// # Errors
///
/// The hub's answer (inner), or this box's own state.
pub(super) async fn publish(
    app: &App,
    carrier: &dyn Carrier,
    within: Duration,
) -> CyResult<Result<(), HubError>> {
    let Some(roster) = store::roster(app)? else {
        return Ok(Ok(()));
    };
    let call = Call {
        method: Method::Put,
        path: "/v1/box/roster".to_owned(),
        body: serde_json::to_vec(roster.signed()).map_err(CyError::internal)?,
        within,
    };
    if let Err(e) = carrier.call(call).await {
        return Ok(Err(e));
    }
    let version = i64::try_from(roster.version).unwrap_or(i64::MAX);
    app.journal()?.store().write(|tx| {
        // A newer one may have been signed meanwhile.
        if store::meta_number(tx.conn(), store::UNPUBLISHED)?.is_none_or(|v| v <= version) {
            store::set_meta(tx, store::UNPUBLISHED, None)?;
        }
        Ok(())
    })?;
    Ok(Ok(()))
}

/// The open requests and the grant snapshots the hub did not take, with why.
///
/// # Errors
///
/// A database error.
pub fn undelivered(app: &App) -> CyResult<Vec<String>> {
    Ok(app.journal()?.store().read(|conn| {
        if !store::has_tables(conn)? {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT 'request ' || id || ': ' || hub_refusal, created_at FROM approval_requests
             WHERE state = 'pending' AND hub_refusal IS NOT NULL
             UNION ALL
             SELECT 'grant ' || subject || ': ' || message || ' (' || code || ')', at
             FROM approval_refusals WHERE kind = 'grant'
             ORDER BY 2",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })?)
}

/// The sync after another command. It never fails that command and does nothing on a box without
/// a roster. With `urgent` (the command changed a grant) an open request makes it call even a hub
/// that was away; otherwise that hub is left alone, and nothing is called for without news.
pub async fn after(app: &App, urgent: bool) {
    if super::usable(app).is_none() {
        return;
    }
    let now = app.clock.now_ms();
    let needed = app.journal().and_then(|journal| {
        Ok(journal.store().read(|conn| {
            if !store::has_tables(conn)? {
                return Ok(false);
            }
            if urgent {
                return Ok(true);
            }
            let after = audit_after(conn, now)?;
            let news: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM audit WHERE seq > ?1)
                     OR EXISTS (SELECT 1 FROM approval_requests
                                WHERE state = 'pending' OR (resolution_sent = 0 AND created_at > ?2))
                     OR EXISTS (SELECT 1 FROM approval_commands WHERE sent = 0)",
                [after, now - HISTORY],
                |r| r.get(0),
            )?;
            Ok(news && !hub_is_down(conn, now)?)
        })?)
    });
    let done = match needed {
        Ok(false) => return,
        Ok(true) => sync(app, None).await,
        Err(e) => Err(e),
    };
    match done {
        Ok(report) => {
            for what in &report.undelivered {
                crate::output::errln(&format!("cy: the hub did not take {what}"));
            }
        }
        Err(e) => crate::output::errln(&format!("cy: approvals did not sync: {}", e.message)),
    }
}

/// The real [`grant::wait::Syncer`]. The trait is synchronous and called inside the runtime, so
/// each sync runs on a runtime of its own on another thread.
#[derive(Debug)]
pub struct HubSync<'a>(pub &'a App);

impl grant::wait::Syncer for HubSync<'_> {
    fn sync(&self, wait_on: Option<(&str, u32)>) -> CyResult<bool> {
        // Without a request there is nothing the hub could answer.
        if wait_on.is_none() {
            return Ok(false);
        }
        on_a_thread(sync(self.0, wait_on)).map(|report| report.reached)
    }
}

/// Runs `work` on a runtime of its own on another thread: for synchronous code called inside the
/// runtime.
pub(crate) fn on_a_thread<T: Send>(work: impl Future<Output = CyResult<T>> + Send) -> CyResult<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(CyError::internal)?
                    .block_on(work)
            })
            .join()
            .map_err(|_| CyError::internal("the sync thread failed"))?
    })
}
