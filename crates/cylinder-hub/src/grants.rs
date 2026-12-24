//! The grants view: snapshots boxes handed in, across all boxes. A report, not a source of truth.

use axum::Json;
use axum::extract::{Path, State};
use cylinder_approval::sync::DecidedBy;
use cylinder_approval::{Capability, Explanation, Role, Scope, Verdict, validate_command};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{Call, client};
use crate::error::{ApiError, ApiResult};
use crate::serve::Shared;
use crate::store::{Tx, sweep};

/// Page keys at or above this are "tier rank and number", below it a plain `seq`.
const RANK: i64 = 1 << 48;

const RANK_SQL: &str = "CASE tier WHEN 'strong' THEN 3 WHEN 'word' THEN 2 ELSE 1 END";

/// Every field of a snapshot the apps rely on, with its type. A field that may be `null` may also
/// be missing. Unknown fields are passed on as they are.
#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    id: String,
    state: GrantState,
    tier: Verdict,
    title: String,
    summary: String,
    mode: String,
    requester: Role,
    repos: Vec<String>,
    capabilities: Vec<Capability>,
    created_at: i64,
    explanation: Option<Explanation>,
    job: Option<String>,
    profile: Option<String>,
    harness: Option<String>,
    parent_grant: Option<String>,
    /// What the approval of a job's request covers.
    scope: Option<Scope>,
    /// What a partial approval left out, in the shape of `capabilities`; an older box does not say.
    refused: Option<Vec<Capability>>,
    decided_at: Option<i64>,
    /// The command a job named: the agent's words.
    command: Option<Vec<String>>,
    /// The hub works them out when the box does not say.
    children: Option<Vec<String>>,
    decided_by: Option<DecidedBy>,
    /// The installed plugin whose guard refused it, since 1.12.
    plugin: Option<String>,
    device: Option<String>,
    issued_at: Option<i64>,
    last_used_at: Option<i64>,
    idle_expires_at: Option<i64>,
    max_expires_at: Option<i64>,
    max_ttl_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum GrantState {
    Pending,
    Approved,
    Active,
    Ended,
    Expired,
    Denied,
    Failed,
}

/// Checks a snapshot and returns it with every field present in the right shape, because one row
/// the apps cannot read makes the whole list unreadable for them.
fn checked(snapshot: &Value) -> ApiResult<Value> {
    let bad = |e: serde_json::Error| ApiError::invalid(format!("the grant: {e}"));
    let mut fields = snapshot
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::invalid("the grant is not a JSON object"))?;
    let mut read = Snapshot::deserialize(snapshot).map_err(bad)?;
    if read.plugin.is_some() && read.decided_by == Some(DecidedBy::Policy) {
        // The box says it so that a hub from before 1.12 takes the snapshot too.
        read.decided_by = Some(DecidedBy::Plugin);
    }
    if !read
        .id
        .strip_prefix("g_")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(ApiError::invalid("the grant: `id` is not a grant id"));
    }
    if let Some(command) = &read.command {
        validate_command(command).map_err(|e| ApiError::invalid(format!("the grant: {e}")))?;
    }
    if let Value::Object(known) = serde_json::to_value(&read)? {
        fields.extend(known);
    }
    Ok(Value::Object(fields))
}

/// Stores a snapshot. Handing in the same one again changes nothing but the report time.
///
/// # Errors
///
/// `invalid` for a snapshot the apps could not read, or a database error. What was stored
/// before stays.
pub fn store(tx: &Tx<'_>, name: &str, snapshot: &Value) -> ApiResult<()> {
    let snapshot = checked(snapshot)?;
    let text = |key: &str| snapshot.get(key).and_then(Value::as_str);
    let (id, state, tier) = (text("id"), text("state"), text("tier"));
    let body = snapshot.to_string();
    let same: Option<bool> = tx
        .conn
        .query_row(
            "SELECT body = ?3 AND state = ?4 FROM grants WHERE box = ?1 AND id = ?2",
            params![name, id, body, state],
            |r| r.get(0),
        )
        .optional()?;
    if same == Some(true) {
        tx.conn.execute(
            "UPDATE grants SET reported_at = ?3 WHERE box = ?1 AND id = ?2",
            params![name, id, tx.now],
        )?;
        return Ok(());
    }
    let seq = tx.event(
        "grant",
        Some(name),
        id.unwrap_or_default(),
        state.unwrap_or_default(),
    )?;
    tx.conn.execute(
        "INSERT INTO grants (box, id, seq, state, tier, parent, max_expires_at, body, reported_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (box, id) DO UPDATE SET seq = excluded.seq, state = excluded.state,
             tier = excluded.tier, parent = excluded.parent,
             max_expires_at = excluded.max_expires_at, body = excluded.body,
             reported_at = excluded.reported_at",
        params![
            name,
            id,
            seq,
            state,
            tier,
            text("parent_grant"),
            snapshot.get("max_expires_at").and_then(Value::as_i64),
            body,
            tx.now
        ],
    )?;
    Ok(())
}

/// Moves an active grant to `state` (its command was applied, or its time is over). Returns
/// whether it was active.
///
/// # Errors
///
/// A database error.
pub fn set_state(tx: &Tx<'_>, name: &str, id: &str, state: &str) -> ApiResult<bool> {
    let changed = tx.conn.execute(
        "UPDATE grants SET state = ?3 WHERE box = ?1 AND id = ?2 AND state = 'active'",
        params![name, id, state],
    )?;
    if changed > 0 {
        touch(tx, name, id)?;
    }
    Ok(changed > 0)
}

/// Announces that a known grant looks different now (its `ending` changed).
///
/// # Errors
///
/// A database error.
pub fn touch(tx: &Tx<'_>, name: &str, id: &str) -> ApiResult<()> {
    let state: Option<String> = tx
        .conn
        .query_row(
            "SELECT state FROM grants WHERE box = ?1 AND id = ?2",
            [name, id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(state) = state {
        let seq = tx.event("grant", Some(name), id, &state)?;
        tx.conn.execute(
            "UPDATE grants SET seq = ?3 WHERE box = ?1 AND id = ?2",
            params![name, id, seq],
        )?;
    }
    Ok(())
}

/// The snapshot body of a grant, for the feed's grouping keys.
///
/// # Errors
///
/// A database error.
pub fn snapshot(conn: &Connection, name: &str, id: &str) -> ApiResult<Option<Value>> {
    let body: Option<String> = conn
        .prepare_cached("SELECT body FROM grants WHERE box = ?1 AND id = ?2")?
        .query_row([name, id], |r| r.get(0))
        .optional()?;
    Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
}

/// How many active grants each tier has, of one box or of all.
///
/// # Errors
///
/// A database error.
pub fn counts(conn: &Connection, name: Option<&str>) -> ApiResult<Value> {
    let mut out = json!({ "auto": 0, "word": 0, "strong": 0 });
    let mut rows = conn.prepare_cached(
        "SELECT tier, COUNT(*) FROM grants
         WHERE state = 'active' AND (?1 IS NULL OR box = ?1) GROUP BY tier",
    )?;
    for row in rows.query_map([name], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (tier, n) = row?;
        out[tier] = json!(n);
    }
    Ok(out)
}

const COLUMNS: &str = "box, id, seq, state, tier, body, reported_at,
    EXISTS (SELECT 1 FROM commands c WHERE c.box = grants.box AND c.grant_id = grants.id
            AND c.state = 'queued' AND c.request IS NULL)";

type Stored = (String, String, i64, String, String, String, i64, bool);

fn stored(r: &Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

fn view(conn: &Connection, row: Stored) -> ApiResult<Value> {
    let (name, id, seq, state, tier, body, reported_at, ending) = row;
    let mut out: Value = serde_json::from_str(&body)?;
    let children: Vec<String> = conn
        .prepare_cached("SELECT id FROM grants WHERE box = ?1 AND parent = ?2 ORDER BY seq")?
        .query_map([&name, &id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if !children.is_empty() || !out.get("children").is_some_and(Value::is_array) {
        out["children"] = json!(children);
    }
    out["ending"] = json!(ending && state == "active");
    out["box"] = json!(name);
    out["id"] = json!(id);
    out["seq"] = json!(seq);
    out["state"] = json!(state);
    out["tier"] = json!(tier);
    out["reported_at"] = json!(reported_at);
    Ok(out)
}

/// `GET /v1/grants`.
///
/// # Errors
///
/// An authentication error or a bad parameter.
pub async fn list(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    let active = match call.query("state").unwrap_or("active") {
        "active" => true,
        "all" => false,
        _ => return Err(ApiError::invalid("`state` is `active` or `all`")),
    };
    let tier = call.query("tier");
    if tier.is_some_and(|t| !matches!(t, "auto" | "word" | "strong")) {
        return Err(ApiError::invalid("`tier` is `auto`, `word` or `strong`"));
    }
    let limit = call.limit()?;
    // The list is sorted by tier first, so a page key carries the tier's rank with the number.
    let before = call.number("before")?.unwrap_or(i64::MAX);
    let (rank, seq) = if before == i64::MAX || before < RANK {
        (i64::MAX, before)
    } else {
        (before / RANK, before % RANK)
    };
    hub.write(sweep)?;
    let page = hub.store.read(|conn| {
        let sql = format!(
            "SELECT {COLUMNS} FROM grants
             WHERE (?1 = 0 OR state = 'active') AND (?2 IS NULL OR box = ?2)
               AND (?3 IS NULL OR tier = ?3)
               AND (CASE WHEN ?4 = {max} THEN seq < ?5
                    ELSE {RANK_SQL} < ?4 OR ({RANK_SQL} = ?4 AND seq < ?5) END)
             ORDER BY {RANK_SQL} DESC, seq DESC LIMIT ?6",
            max = i64::MAX
        );
        let mut rows: Vec<Stored> = conn
            .prepare_cached(&sql)?
            .query_map(
                params![active, call.query("box"), tier, rank, seq, limit + 1],
                stored,
            )?
            .collect::<Result<_, _>>()?;
        let more = i64::try_from(rows.len()).unwrap_or(0) > limit;
        if more {
            rows.pop();
        }
        let next = rows.last().filter(|_| more).map(|r| {
            let rank = match r.4.as_str() {
                "strong" => 3,
                "word" => 2,
                _ => 1,
            };
            rank * RANK + r.2
        });
        let grants = rows
            .into_iter()
            .map(|r| view(conn, r))
            .collect::<ApiResult<Vec<_>>>()?;
        Ok(json!({
            "grants": grants, "counts": counts(conn, call.query("box"))?, "next_before": next,
        }))
    })?;
    Ok(Json(page))
}

/// `GET /v1/grants/{box}/{grant}`.
///
/// # Errors
///
/// An authentication error or `not_found`.
pub async fn detail(
    State(hub): State<Shared>,
    Path((name, id)): Path<(String, String)>,
    call: Call,
) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    hub.write(sweep)?;
    let grant = hub.store.read(|conn| {
        let row = conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM grants WHERE box = ?1 AND id = ?2"),
                [&name, &id],
                stored,
            )
            .optional()?
            .ok_or_else(|| ApiError::not_found("no such grant"))?;
        view(conn, row)
    })?;
    Ok(Json(grant))
}
