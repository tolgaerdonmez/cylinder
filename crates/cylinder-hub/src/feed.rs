//! The activity feed: boxes' audit records with a level, routine ones rolled up per box and hour.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};
use serde_json::{Map, Value, json};

use crate::auth::{Call, client};
use crate::error::{ApiError, ApiResult};
use crate::serve::Shared;
use crate::store::{KEEP_MS, Tx};

const HOUR_MS: i64 = 3_600_000;

/// One audit record as a box hands it in.
#[derive(Debug, Clone, Copy)]
pub struct Record<'a> {
    /// Its number in the box's log.
    pub seq: i64,
    /// When it was written, by the box's clock.
    pub at: i64,
    /// What happened.
    pub action: &'a str,
    /// What it happened to; for grant records the grant id.
    pub subject: &'a str,
    /// The record's data.
    pub data: &'a Value,
    /// The hash of the record before it.
    pub prev_hash: &'a str,
    /// Its own hash.
    pub hash: &'a str,
}

/// How much an event matters to the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The owner was asked, or someone acted as the owner.
    Attention,
    /// Worth a look in the feed.
    Notable,
    /// Only counted by default.
    Routine,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Attention => "attention",
            Self::Notable => "notable",
            Self::Routine => "routine",
        }
    }
}

/// One row of the feed before it has a number.
#[derive(Debug, Default)]
struct Entry {
    at: i64,
    action: String,
    grant: Option<String>,
    request: Option<String>,
    tier: Option<String>,
    decided_by: Option<String>,
    device: Option<String>,
    job: Option<String>,
    profile: Option<String>,
    requester: Option<String>,
    title: String,
    detail: Option<String>,
}

fn text(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| value.get(k).and_then(Value::as_str))
        .map(str::to_owned)
}

/// Whether a person acted as the owner.
fn by_owner(decided_by: Option<&str>) -> bool {
    matches!(
        decided_by,
        Some("device" | "owner-key" | "local-presence" | "local-passphrase")
    )
}

fn level(entry: &Entry) -> Level {
    let decided_by = entry.decided_by.as_deref();
    let job = entry.requester.as_deref() == Some("job");
    match entry.action.as_str() {
        "grant.pending"
        | "approval.refused"
        | "approval.waiting"
        | "command.refused"
        | "policy.accept"
        | "k8s.role.mint"
        | "ssh-keys.register"
        | "priv.signed"
        | "approval.passphrase.set"
        | "approval.passphrase.wrong" => Level::Attention,
        a if ["device.", "box.", "roster."]
            .iter()
            .any(|p| a.starts_with(p)) =>
        {
            Level::Attention
        }
        "grant.approved" if entry.tier.as_deref() == Some("strong") || by_owner(decided_by) => {
            Level::Attention
        }
        "grant.approved" if job || decided_by != Some("policy") => Level::Notable,
        "grant.denied" if matches!(decided_by, Some("policy" | "plugin" | "orchestrator")) => {
            Level::Notable
        }
        "grant.denied" => Level::Attention,
        "grant.ended" if by_owner(decided_by) => Level::Attention,
        "grant.failed" | "grant.issue_failed" | "k8s.view.refused" | "k8s.role.refused"
        | "approval.undone" => Level::Notable,
        _ => Level::Routine,
    }
}

/// Who decided, from the record itself or, for older records without `decided_by`, from the
/// factor, the quote and the verdict.
fn decided_by(action: &str, data: &Value, tier: Option<&str>) -> Option<String> {
    if let Some(by) = text(data, &["decided_by"]) {
        return Some(by);
    }
    let by = match action {
        "grant.approved" => match text(data, &["factor"]).as_deref() {
            Some("macos-presence") => "local-presence",
            Some("tty-passphrase") => "local-passphrase",
            None if text(data, &["quote"]).is_some() => "quote",
            None if tier == Some("auto") => "policy",
            _ => return None,
        },
        "grant.denied" => "policy",
        "grant.expired" => "system",
        _ => return None,
    };
    Some(by.to_owned())
}

/// How many refused capabilities an entry names before it counts the rest.
const NAMED: usize = 4;

/// What a partial approval left out, in words; `None` when it left out nothing.
fn refused(data: &Value) -> Option<String> {
    let names: Vec<&str> = data
        .get("refused")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let first = names[..names.len().min(NAMED)].join(", ");
    match names.len().saturating_sub(NAMED) {
        _ if names.is_empty() => None,
        0 => Some(format!("refused {first}")),
        more => Some(format!("refused {first} and {more} more")),
    }
}

/// What an approval covers, in words, when it has a scope.
fn covers(scope: &str, job: Option<&str>) -> Option<String> {
    match scope {
        "once" => Some("for one run".to_owned()),
        "job" => Some(format!("until {} ends", job.unwrap_or("the job"))),
        _ => None,
    }
}

fn title(action: &str, what: Option<&str>, subject: &str) -> String {
    let who = what.unwrap_or(subject);
    match action {
        "approval.waiting" => return format!("{who} waits for the owner"),
        "approval.held" => return format!("{who}: answer held"),
        "approval.undone" => return format!("{who}: answer taken back"),
        _ => {}
    }
    match (action.strip_prefix("grant."), what) {
        (Some("pending"), Some(what)) => format!("{what} requested"),
        // By a plugin; the detail says which, and for what.
        (Some("access.issued"), Some(what)) => format!("{what}: access handed out"),
        (Some(verb), Some(what)) => format!("{what} {verb}"),
        (Some(verb), None) => format!("grant {subject} {verb}"),
        (None, _) if subject.is_empty() => action.to_owned(),
        (None, _) => format!("{action}: {subject}"),
    }
}

/// Builds the entry of one record, with the grouping keys of the grant it is about.
fn entry(conn: &Connection, name: &str, record: &Record<'_>) -> ApiResult<Entry> {
    let data = record.data;
    let grant = record
        .subject
        .starts_with("g_")
        .then(|| record.subject.to_owned())
        .or_else(|| text(data, &["grant"]));
    let about = match &grant {
        Some(id) => crate::grants::snapshot(conn, name, id)?.unwrap_or(Value::Null),
        None => Value::Null,
    };
    let grant_event = record.action.starts_with("grant.");
    let tier = text(data, &["tier", "verdict"]).or_else(|| text(&about, &["tier"]));
    let mut decided = decided_by(record.action, data, tier.as_deref());
    if decided.is_none() && record.action == "grant.approved" {
        decided = text(&about, &["decided_by"]);
    }
    let request = text(data, &["request"]).filter(|r| r.starts_with("ar_"));
    let request = match (request, &grant) {
        (Some(id), _) => Some(id),
        (None, Some(grant)) if grant_event => conn
            .prepare_cached(
                "SELECT id FROM requests
                 WHERE box = ?1 AND json_extract(body, '$.subject.grant') = ?2",
            )?
            .query_row([name, grant], |r| r.get(0))
            .optional()?,
        _ => None,
    };
    let mut what = text(&about, &["title"]).or_else(|| text(data, &["title", "what", "kind"]));
    if what.is_none()
        && matches!(record.action, "approval.held" | "approval.undone")
        && let Some(id) = &request
    {
        what = conn
            .prepare_cached("SELECT title FROM requests WHERE id = ?1 AND box = ?2")?
            .query_row([id, name], |r| r.get(0))
            .optional()?;
    }
    let device = text(data, &["device"]);
    let device_name: Option<String> = match &device {
        Some(id) => conn
            .prepare_cached("SELECT name FROM devices WHERE id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?,
        None => None,
    };
    let more = text(
        data,
        &["note", "detail", "where", "message", "error", "reason"],
    );
    let job = text(&about, &["job"])
        .or_else(|| text(data, &["job"]))
        .or_else(|| grant_event.then(|| text(data, &["subject"])).flatten());
    let covers = (record.action == "grant.approved")
        .then(|| text(data, &["scope"]).or_else(|| text(&about, &["scope"])))
        .flatten()
        .and_then(|scope| covers(&scope, job.as_deref()));
    let mut title = title(record.action, what.as_deref(), record.subject);
    let refused = (record.action == "grant.approved")
        .then(|| refused(data))
        .flatten();
    if refused.is_some() {
        title = format!("{title} in part");
    }
    if let Some(covers) = &covers {
        title = format!("{title} {covers}");
    }
    let by = device_name.map(|name| format!("by {name}"));
    let more = match (refused, more) {
        (Some(refused), Some(more)) => Some(format!("{refused}; {more}")),
        (refused, more) => refused.or(more),
    };
    let detail = match (by, more) {
        (Some(by), Some(more)) => Some(format!("{by}: {more}")),
        (by, more) => by.or(more),
    };
    Ok(Entry {
        at: record.at,
        action: record.action.to_owned(),
        title,
        detail,
        device,
        profile: text(&about, &["profile"]).or_else(|| text(data, &["profile"])),
        requester: text(&about, &["requester"]).or_else(|| text(data, &["requester"])),
        grant,
        request,
        tier,
        decided_by: decided,
        job,
    })
}

fn insert(tx: &Tx<'_>, name: &str, entry: &Entry, record: Option<&Record<'_>>) -> ApiResult<i64> {
    let level = level(entry);
    let seq = tx.next_seq()?;
    tx.conn
        .prepare_cached(
            "INSERT INTO activity (seq, box, audit_seq, hash, at, action, level, grant_id, request,
                                   tier, decided_by, device, job, profile, requester, title, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )?
        .execute(params![
            seq,
            name,
            record.map(|r| r.seq),
            record.map(|r| r.hash),
            entry.at,
            entry.action,
            level.as_str(),
            entry.grant,
            entry.request,
            entry.tier,
            entry.decided_by,
            entry.device,
            entry.job,
            entry.profile,
            entry.requester,
            entry.title,
            entry.detail,
        ])?;
    if level != Level::Routine {
        tx.event_at(
            seq,
            "activity",
            Some(name),
            &seq.to_string(),
            level.as_str(),
        )?;
    }
    Ok(seq)
}

/// Adds an `attention` entry the hub itself noticed.
///
/// # Errors
///
/// A database error.
pub fn note(tx: &Tx<'_>, name: &str, action: &str, title: &str, detail: &str) -> ApiResult<()> {
    let entry = Entry {
        at: tx.now,
        action: action.to_owned(),
        title: title.to_owned(),
        detail: Some(detail.to_owned()),
        ..Entry::default()
    };
    insert(tx, name, &entry, None)?;
    Ok(())
}

/// Takes the audit records of a box: known ones are skipped, a break in the chain is noted.
/// Returns the number of the last record the hub holds.
///
/// # Errors
///
/// A database error.
pub fn intake(tx: &Tx<'_>, name: &str, records: &[Record<'_>]) -> ApiResult<Option<i64>> {
    let mut held: Option<(i64, String)> = tx
        .conn
        .query_row(
            "SELECT audit_seq, audit_hash FROM boxes WHERE name = ?1",
            [name],
            |r| Ok(r.get::<_, Option<i64>>(0)?.zip(r.get(1)?)),
        )
        .optional()?
        .flatten();
    let mut routine = None;
    for record in records {
        if let Some((seq, hash)) = &held {
            let next = record.seq == seq + 1 && record.prev_hash == hash;
            if !next {
                if record.seq <= *seq && known(tx.conn, name, record, (*seq, hash))? {
                    continue;
                }
                let detail = format!(
                    "record {} does not follow record {seq}, the last one the hub holds",
                    record.seq
                );
                note(
                    tx,
                    name,
                    "box.audit_gap",
                    &format!("audit records of {name} are missing or changed"),
                    &detail,
                )?;
            }
        }
        if record.at >= tx.now - KEEP_MS {
            let entry = entry(tx.conn, name, record)?;
            let seq = insert(tx, name, &entry, Some(record))?;
            if level(&entry) == Level::Routine {
                routine = Some(seq);
            }
        }
        held = Some((record.seq, record.hash.to_owned()));
    }
    // Routine records are announced once per call, so a busy box does not flood the stream.
    if let Some(seq) = routine {
        tx.event_at(seq, "activity", Some(name), &seq.to_string(), "routine")?;
    }
    if let Some((seq, hash)) = &held {
        tx.conn.execute(
            "UPDATE boxes SET audit_seq = ?2, audit_hash = ?3 WHERE name = ?1",
            params![name, seq, hash],
        )?;
    }
    Ok(held.map(|h| h.0))
}

/// Whether an older record is one the hub took before. One it no longer holds counts as known;
/// one with another hash means the box's log was replaced.
fn known(conn: &Connection, name: &str, record: &Record<'_>, held: (i64, &str)) -> ApiResult<bool> {
    if record.seq == held.0 {
        return Ok(record.hash == held.1);
    }
    let hashes: Vec<String> = conn
        .prepare_cached("SELECT hash FROM activity WHERE box = ?1 AND audit_seq = ?2")?
        .query_map(params![name, record.seq], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(hashes.is_empty() || hashes.iter().any(|h| h == record.hash))
}

/// The filters every feed query shares, as SQL over `?1` to `?5`.
const FILTER: &str = "(?1 IS NULL OR box = ?1) AND (?2 IS NULL OR job = ?2)
    AND (?3 IS NULL OR profile = ?3) AND (?4 IS NULL OR at >= ?4) AND (?5 IS NULL OR at < ?5)";

fn item(r: &Row<'_>) -> rusqlite::Result<(i64, Value)> {
    let seq = r.get(0)?;
    let s = |i: usize| r.get::<_, Option<String>>(i);
    Ok((
        seq,
        json!({
            "seq": seq, "type": "event", "box": s(1)?, "at": r.get::<_, i64>(2)?,
            "action": s(3)?, "level": s(4)?, "grant": s(5)?, "request": s(6)?, "tier": s(7)?,
            "decided_by": s(8)?, "device": s(9)?, "job": s(10)?, "profile": s(11)?,
            "requester": s(12)?, "title": s(13)?, "detail": s(14)?,
        }),
    ))
}

/// `GET /v1/activity`.
///
/// # Errors
///
/// An authentication error or a bad parameter.
pub async fn activity(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    let levels = match call.query("level").unwrap_or("notable") {
        "attention" => "level = 'attention'",
        "notable" => "level IN ('attention', 'notable')",
        "routine" => "1",
        _ => {
            return Err(ApiError::invalid(
                "`level` is `attention`, `notable` or `routine`",
            ));
        }
    };
    let rollups = call.query("level").is_none_or(|l| l == "notable");
    let limit = call.limit()?;
    let before = call.number("before")?.unwrap_or(i64::MAX);
    let (name, job, profile) = (call.query("box"), call.query("job"), call.query("profile"));
    // What fell out of the 90 days is not listed, even before it is deleted.
    let oldest = hub.now() - KEEP_MS;
    let from = Some(call.number("from")?.unwrap_or(oldest).max(oldest));
    let to = call.number("to")?;
    let filter: [&dyn ToSql; 5] = [&name, &job, &profile, &from, &to];

    let answer = hub.store.read(|conn| {
        let take = limit + 1;
        let page: [&dyn ToSql; 2] = [&before, &take];
        let mut items: Vec<(i64, Value)> = conn
            .prepare_cached(&format!(
                "SELECT seq, box, at, action, level, grant_id, request, tier, decided_by, device,
                        job, profile, requester, title, detail
                 FROM activity WHERE {FILTER} AND {levels} AND seq < ?6
                 ORDER BY seq DESC LIMIT ?7"
            ))?
            .query_map([&filter[..], &page[..]].concat().as_slice(), item)?
            .collect::<Result<_, _>>()?;
        if rollups {
            items.extend(rollup(conn, &filter, &page)?);
        }
        items.sort_by_key(|(seq, _)| std::cmp::Reverse(*seq));
        let size = usize::try_from(limit).unwrap_or(usize::MAX);
        let more = items.len() > size;
        items.truncate(size);
        let next = items.last().filter(|_| more).map(|(seq, _)| *seq);
        let items: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
        Ok(json!({ "items": items, "next_before": next }))
    })?;
    Ok(Json(answer))
}

/// One item per box and hour with routine events, numbered by its newest event.
fn rollup(
    conn: &Connection,
    filter: &[&dyn ToSql; 5],
    page: &[&dyn ToSql; 2],
) -> ApiResult<Vec<(i64, Value)>> {
    let hours: Vec<(String, i64, i64, i64)> = conn
        .prepare_cached(&format!(
            "SELECT box, at / {HOUR_MS} AS hour, MAX(seq) AS newest, COUNT(*) FROM activity
             WHERE {FILTER} AND level = 'routine'
             GROUP BY box, hour HAVING newest < ?6 ORDER BY newest DESC LIMIT ?7"
        ))?
        .query_map([&filter[..], &page[..]].concat().as_slice(), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut groups_of = conn.prepare_cached(&format!(
        "SELECT action, decided_by, profile, COUNT(*) AS n FROM activity
         WHERE {FILTER} AND level = 'routine' AND box = ?6 AND at / {HOUR_MS} = ?7
         GROUP BY action, decided_by, profile ORDER BY n DESC, action"
    ))?;
    let mut out = Vec::new();
    for (name, hour, seq, count) in hours {
        let of: [&dyn ToSql; 2] = [&name, &hour];
        let groups: Vec<Value> = groups_of
            .query_map([&filter[..], &of[..]].concat().as_slice(), |r| {
                Ok(json!({
                    "action": r.get::<_, String>(0)?, "decided_by": r.get::<_, Option<String>>(1)?,
                    "profile": r.get::<_, Option<String>>(2)?, "count": r.get::<_, i64>(3)?,
                }))
            })?
            .collect::<Result<_, _>>()?;
        let plural = if count == 1 { "" } else { "s" };
        out.push((
            seq,
            json!({
                "seq": seq, "type": "rollup", "level": "routine", "from": hour * HOUR_MS,
                "to": (hour + 1) * HOUR_MS, "box": name, "count": count,
                "title": format!("{count} routine event{plural}"), "groups": groups,
            }),
        ));
    }
    Ok(out)
}

/// Time, box, action, tier and decider of an event that counts.
type Counted = (i64, String, String, Option<String>, Option<String>);

/// `GET /v1/activity/stats`.
///
/// # Errors
///
/// An authentication error or a bad parameter.
pub async fn stats(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    let days = call.number("days")?.unwrap_or(14).clamp(1, 90);
    let zone = jiff::tz::TimeZone::system();
    let day = |ms: i64| {
        jiff::Timestamp::from_millisecond(ms)
            .map(|t| t.to_zoned(zone.clone()).date())
            .map_err(|_| ApiError::invalid("a time out of range"))
    };
    let first = day(hub.now())?
        .checked_sub(jiff::Span::new().days(days - 1))
        .map_err(|_| ApiError::invalid("`days` is out of range"))?;
    let since = first
        .to_zoned(zone.clone())
        .map_err(|_| ApiError::invalid("`days` is out of range"))?
        .timestamp()
        .as_millisecond();
    let rows: Vec<Counted> = hub.store.read(|conn| {
        Ok(conn
            .prepare_cached(
                "SELECT at, box, action, tier, decided_by FROM activity
                     WHERE at >= ?1 AND (?2 IS NULL OR box = ?2)
                       AND action IN ('grant.approved', 'grant.denied', 'grant.pending',
                                      'grant.ended')",
            )?
            .query_map(params![since, call.query("box")], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?)
    })?;
    let mut out: BTreeMap<(std::cmp::Reverse<jiff::civil::Date>, String), Map<String, Value>> =
        BTreeMap::new();
    for (at, name, action, tier, decided_by) in rows {
        let key = match (action.as_str(), tier.as_deref()) {
            ("grant.approved", Some(tier @ ("auto" | "word" | "strong"))) => tier,
            ("grant.denied", _) => "denied",
            ("grant.pending", _) => "asked",
            ("grant.ended", _) if by_owner(decided_by.as_deref()) => "ended_by_owner",
            _ => continue,
        };
        let date = day(at)?;
        let row = out
            .entry((std::cmp::Reverse(date), name.clone()))
            .or_insert_with(|| {
                let mut row = Map::new();
                row.insert("day".into(), json!(date.to_string()));
                row.insert("box".into(), json!(name));
                for key in [
                    "auto",
                    "word",
                    "strong",
                    "denied",
                    "asked",
                    "ended_by_owner",
                ] {
                    row.insert(key.into(), json!(0));
                }
                row
            });
        let n = row.get(key).and_then(Value::as_i64).unwrap_or(0);
        row.insert(key.into(), json!(n + 1));
    }
    let days: Vec<_> = out.into_values().collect();
    Ok(Json(json!({ "days": days })))
}
