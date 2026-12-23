//! The calls of the apps (contract 5.3).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use cylinder_approval::pairing::Claim;
use cylinder_approval::{
    AcceptedCommand, Body, CommandContext, Decision, DecisionContext, PublicKey, Refusal, Request,
    Roster, SKEW_MS, Signed, SignedBy, Verified, check_command, check_decision,
    check_decision_command,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};

use crate::auth::{self, Call, client, refused};
use crate::error::{ApiError, ApiResult};
use crate::grants;
use crate::serve::{Hub, MAX_BODY, MAX_PAGE, MAX_WAIT_S, Shared, owner_key};
use crate::store::{Tx, decision_digest, sweep, was_undone};

/// A box counts as fresh this long after its last call.
const FRESH_MS: i64 = 180_000;
/// The longest a pairing call waits.
const MAX_PAIR_WAIT_S: i64 = 60;

/// `GET /v1/info`, the one call without authentication besides the claim.
///
/// # Errors
///
/// A database error.
pub async fn info(State(hub): State<Shared>) -> ApiResult<Json<Value>> {
    let owner = hub.store.read(owner_key)?;
    Ok(Json(json!({
        "protocols": ["cylinder-hub/1"], "approval": ["cylinder-approval/1"],
        "hub_id": hub.id, "owner_key_fingerprint": owner.map(|k| k.fingerprint()),
        "time_ms": hub.now(),
        "features": { "events": true, "push": false, "scope": true, "partial": true,
                      "undo": true },
        "limits": { "max_body_bytes": MAX_BODY, "max_wait_s": MAX_WAIT_S, "max_page": MAX_PAGE,
                    "max_skew_ms": SKEW_MS },
    })))
}

// Requests

const COLUMNS: &str = "r.id, r.seq, r.box, r.state, r.signed, r.body, r.resolution, r.last_refusal,
    d.signed, d.device, r.held_decision, r.held_until";
const TABLES: &str = "requests r LEFT JOIN decisions d ON d.request = r.id";

struct Stored {
    id: String,
    seq: i64,
    name: String,
    state: String,
    signed: String,
    body: String,
    resolution: Option<String>,
    last_refusal: Option<String>,
    decision: Option<String>,
    decision_device: Option<String>,
    held_decision: Option<String>,
    held_until: Option<i64>,
}

impl Stored {
    /// The digest of the decision that waits for the box or is held by it. A hub that lost its
    /// database knows a held one only from the box's report.
    fn answer(&self) -> ApiResult<Option<String>> {
        if self.state != "submitted" {
            return Ok(None);
        }
        match &self.decision {
            Some(signed) => decision_digest(signed).map(Some),
            None => Ok(self.held_decision.clone()),
        }
    }

    /// When the decision that is shown counts, while the box holds it. `None` while a second
    /// denial is on its way to a box that still holds the first.
    fn held_until(&self) -> ApiResult<Option<i64>> {
        let held = self.held_decision.is_some() && self.held_decision == self.answer()?;
        Ok(self.held_until.filter(|_| held))
    }

    /// Whether `posted` may take the place of the denial that waits for the box or is held by it.
    fn is_followed_by(&self, posted: &Signed) -> ApiResult<bool> {
        let (Some(stored), true) = (&self.decision, self.state == "submitted") else {
            return Ok(false);
        };
        let stored: Signed = serde_json::from_str(stored)?;
        let read = |signed: &Signed| Decision::parse(&signed.body_bytes().ok()?).ok();
        Ok(read(posted)
            .zip(read(&stored))
            .is_some_and(|(new, old)| new.follows(&old)))
    }
}

fn stored(r: &Row<'_>) -> rusqlite::Result<Stored> {
    Ok(Stored {
        id: r.get(0)?,
        seq: r.get(1)?,
        name: r.get(2)?,
        state: r.get(3)?,
        signed: r.get(4)?,
        body: r.get(5)?,
        resolution: r.get(6)?,
        last_refusal: r.get(7)?,
        decision: r.get(8)?,
        decision_device: r.get(9)?,
        held_decision: r.get(10)?,
        held_until: r.get(11)?,
    })
}

fn find(conn: &Connection, id: &str) -> ApiResult<Stored> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM {TABLES} WHERE r.id = ?1"),
        [id],
        stored,
    )
    .optional()?
    .ok_or_else(|| ApiError::not_found("no such request"))
}

fn device_name(conn: &Connection, id: &str) -> ApiResult<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT name FROM devices WHERE id = ?1")?
        .query_row([id], |r| r.get(0))
        .optional()?)
}

/// A request as `device` sees it at `now`. `signed` adds the signed bytes of the request and its
/// decision.
fn view(
    conn: &Connection,
    roster: &Roster,
    device: &str,
    row: &Stored,
    signed: bool,
    now: i64,
) -> ApiResult<Value> {
    let body: Value = serde_json::from_str(&row.body)?;
    let of = |key: &str| body.get(key).cloned().unwrap_or(Value::Null);
    let decidable = roster
        .device(device)
        .is_some_and(|d| serde_json::from_value(of("tier")).is_ok_and(|tier| d.may_decide(tier)));
    let mut requester = of("requester");
    if let Some(fields) = requester.as_object_mut() {
        fields.remove("observed");
    }
    let mut resolution: Option<Value> = parsed(row.resolution.as_deref())?;
    if let Some(r) = &mut resolution {
        let by = r.get("device").and_then(Value::as_str).map(str::to_owned);
        r["device_name"] = json!(
            by.as_deref()
                .map(|d| device_name(conn, d))
                .transpose()?
                .flatten()
        );
        r["held"] = json!(
            row.held_until()?
                .map(|until| json!({ "left_ms": (until - now).max(0) }))
        );
        if signed {
            let whose = by.as_deref().unwrap_or("owner");
            let mine = matches!(
                r.get("decided_by").and_then(Value::as_str),
                Some("device" | "owner-key")
            ) && row.decision_device.as_deref() == Some(whose);
            r["signed"] = if mine {
                json!(parsed(row.decision.as_deref())?)
            } else {
                Value::Null
            };
        }
    }
    let mut out = json!({
        "id": row.id, "seq": row.seq, "box": row.name, "kind": of("kind"), "tier": of("tier"),
        "severity": body.pointer("/prompt/severity"), "title": of("title"),
        "requester": requester, "state": row.state, "created_at": of("created_at"),
        "expires_at": of("expires_at"), "decidable": decidable, "resolution": resolution,
        "last_refusal": parsed(row.last_refusal.as_deref())?,
    });
    if signed {
        out["signed"] = serde_json::from_str(&row.signed)?;
    }
    Ok(out)
}

fn parsed(text: Option<&str>) -> ApiResult<Option<Value>> {
    Ok(text.map(serde_json::from_str).transpose()?)
}

/// `GET /v1/requests`.
///
/// # Errors
///
/// An authentication error or a bad parameter.
pub async fn requests(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    let device = client(&hub, &call)?;
    // A submitted request is still open: its box has not confirmed the decision yet.
    let states = match call.query("state").unwrap_or("pending") {
        "pending" => "r.state IN ('pending', 'submitted')",
        "resolved" => "r.state NOT IN ('pending', 'submitted')",
        "all" => "1",
        _ => {
            return Err(ApiError::invalid(
                "`state` is `pending`, `resolved` or `all`",
            ));
        }
    };
    let signed = match call.query("include") {
        None => false,
        Some("signed") => true,
        Some(_) => return Err(ApiError::invalid("`include` is `signed`")),
    };
    let limit = call.limit()?;
    let before = call.number("before")?.unwrap_or(i64::MAX);
    let roster = hub.roster()?;
    hub.write(sweep)?;
    let page = hub.store.read(|conn| {
        let mut rows: Vec<Stored> = conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM {TABLES}
                 WHERE {states} AND (?1 IS NULL OR r.box = ?1) AND r.seq < ?2
                 ORDER BY r.seq DESC LIMIT ?3"
            ))?
            .query_map(params![call.query("box"), before, limit + 1], stored)?
            .collect::<Result<_, _>>()?;
        let more = i64::try_from(rows.len()).unwrap_or(0) > limit;
        if more {
            rows.pop();
        }
        let next = rows.last().filter(|_| more).map(|r| r.seq);
        let list = rows
            .iter()
            .map(|r| view(conn, &roster, &device.id, r, signed, hub.now()))
            .collect::<ApiResult<Vec<_>>>()?;
        Ok(json!({ "requests": list, "next_before": next }))
    })?;
    Ok(Json(page))
}

fn detail(hub: &Hub, roster: &Roster, device: &str, id: &str) -> ApiResult<Value> {
    hub.store
        .read(|conn| view(conn, roster, device, &find(conn, id)?, true, hub.now()))
}

/// `GET /v1/requests/{id}`.
///
/// # Errors
///
/// An authentication error or `not_found`.
pub async fn request(
    State(hub): State<Shared>,
    Path(id): Path<String>,
    call: Call,
) -> ApiResult<Json<Value>> {
    let device = client(&hub, &call)?;
    hub.write(sweep)?;
    Ok(Json(detail(&hub, &*hub.roster()?, &device.id, &id)?))
}

/// The error for a request that was decided before, with the request as it stands.
fn decided(hub: &Hub, roster: &Roster, device: &str, id: &str) -> ApiError {
    let request = match detail(hub, roster, device, id) {
        Ok(request) => request,
        Err(e) => return e,
    };
    let of = |key: &str| request.pointer(key).and_then(Value::as_str);
    let who = of("/resolution/device_name")
        .or_else(|| of("/resolution/decided_by"))
        .unwrap_or("someone");
    let what = match of("/state") {
        Some("submitted") => "decided".to_owned(),
        state => state.unwrap_or("decided").to_owned(),
    };
    let ago = request
        .pointer("/resolution/at")
        .and_then(Value::as_i64)
        .map_or(0, |at| (hub.now() - at).max(0) / 1000);
    let mut error = ApiError::new(
        409,
        "already_decided",
        format!("{what} by {who} {ago} s ago"),
    );
    error.request = Some(request);
    error
}

/// `POST /v1/requests/{id}/decision`: checks a decision the way the box will and keeps it for the
/// box. The hub applies nothing. A denial of the same device may take the place of its earlier one
/// that is not final yet: that is how a note follows a denial.
///
/// # Errors
///
/// The errors of the contract's decision table.
pub async fn decide(
    State(hub): State<Shared>,
    Path(id): Path<String>,
    call: Call,
) -> ApiResult<Json<Value>> {
    let device = client(&hub, &call)?;
    let posted: Signed = call.json()?;
    let roster = hub.roster()?;
    hub.write(sweep)?;
    let row = hub.store.read(|conn| find(conn, &id))?;
    if let Some(kept) = &row.decision
        && serde_json::from_str::<Signed>(kept)? == posted
    {
        return Ok(Json(detail(&hub, &roster, &device.id, &id)?));
    }
    let digest = posted.body_bytes().map(|b| cylinder_approval::digest(&b));
    let digest = digest.map_err(|r| refused(&r))?;
    if hub.store.read(|conn| was_undone(conn, &id, &digest))? {
        return Ok(Json(detail(&hub, &roster, &device.id, &id)?));
    }
    let request = stored_request(&row.signed)?;
    let follows = row.is_followed_by(&posted)?;
    let now = hub.now();
    let checked = check_decision(
        &posted,
        &DecisionContext {
            box_name: &row.name,
            roster: &roster,
            request: &request,
            pending: follows || matches!(row.state.as_str(), "pending" | "expired"),
            // The request was answered in time: its deadline does not cut the note off.
            now: if follows {
                now.min(request.expires_at - 1)
            } else {
                now
            },
        },
    );
    let accepted = match checked {
        Err(Refusal::Decided) => return Err(decided(&hub, &roster, &device.id, &id)),
        other => other.map_err(|r| refused(&r))?,
    };
    match &accepted.by {
        SignedBy::Device { id, .. } if *id == device.id => {}
        _ => {
            return Err(ApiError::invalid(
                "a device posts its own decisions, not another signer's",
            ));
        }
    }
    if row.state == "expired" {
        return Err(refused(&Refusal::Expired));
    }
    let taken = hub.write(|tx| {
        // What the box holds stays noted until it says that it holds the new one.
        let changed = tx.conn.execute(
            "UPDATE requests SET state = 'submitted'
             WHERE id = ?1 AND (state = 'pending' OR (?2 AND state = 'submitted'
                 AND ?3 = (SELECT signed FROM decisions WHERE request = ?1)))",
            params![id, follows, row.decision],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let seq = tx.event("request", Some(&row.name), &id, "submitted")?;
        let resolution = json!({
            "decision": accepted.decision.decision, "decided_by": "device", "device": device.id,
            "at": accepted.decision.decided_at, "note": accepted.decision.note,
            "confirmed_by_box": false,
        });
        tx.conn.execute(
            "UPDATE requests SET seq = ?2, resolution = ?3 WHERE id = ?1",
            params![id, seq, resolution.to_string()],
        )?;
        tx.conn.execute(
            "INSERT OR REPLACE INTO decisions (request, device, signed, at)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, device.id, serde_json::to_string(&posted)?, now],
        )?;
        tx.conn.execute(
            "UPDATE devices SET last_decision_at = ?2 WHERE id = ?1",
            params![device.id, now],
        )?;
        Ok(true)
    })?;
    if !taken {
        return Err(decided(&hub, &roster, &device.id, &id));
    }
    hub.wake_box(&row.name);
    hub.wait_for(hub.options.confirm_wait, || {
        let row = hub.store.read(|conn| find(conn, &id))?;
        let taken = row.state != "submitted" || row.held_until()?.is_some();
        Ok(taken.then_some(()))
    })
    .await?;
    let row = hub.store.read(|conn| find(conn, &id))?;
    let open = matches!(row.state.as_str(), "pending" | "submitted");
    if follows && !open && row.decision != Some(serde_json::to_string(&posted)?) {
        // The first denial was final before the box got this one.
        return Err(decided(&hub, &roster, &device.id, &id));
    }
    Ok(Json(detail(&hub, &roster, &device.id, &id)?))
}

/// A request the hub took earlier.
fn stored_request(signed: &str) -> ApiResult<Verified<Request>> {
    opened(signed)
}

/// A body the hub took earlier, read back under the key it was checked with then.
fn opened<T: Body>(signed: &str) -> ApiResult<Verified<T>> {
    let signed: Signed = serde_json::from_str(signed)?;
    PublicKey::parse(&signed.key)
        .and_then(|key| signed.open(&key))
        .map_err(|r| refused(&r))
}

// Commands

fn command_view(conn: &Connection, id: &str) -> ApiResult<Value> {
    conn.query_row(
        "SELECT state, at, message FROM commands WHERE id = ?1",
        [id],
        |r| {
            Ok(json!({
                "id": id, "state": r.get::<_, String>(0)?, "at": r.get::<_, i64>(1)?,
                "message": r.get::<_, Option<String>>(2)?,
            }))
        },
    )
    .optional()?
    .ok_or_else(|| ApiError::not_found("no such command"))
}

/// `POST /v1/commands`: keeps a signed command for its box.
///
/// # Errors
///
/// An authentication error, a command that does not check, `not_found` for an unknown grant or
/// request, or `not_held` for a decision that is not on its way or held any more.
pub async fn command(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    let device = client(&hub, &call)?;
    let posted: Signed = call.json()?;
    let roster = hub.roster()?;
    let name = posted
        .body_bytes()
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|b| b.get("box").and_then(Value::as_str).map(str::to_owned))
        .ok_or_else(|| ApiError::invalid("the command names no box"))?;
    let now = hub.now();
    let context = CommandContext {
        box_name: &name,
        roster: &roster,
        now,
    };
    // Nothing is known about earlier commands here; a repeated id is looked at below.
    let checked = check_command(&posted, &context, |_| false);
    let repeated: Option<String> = hub.store.read(|conn| {
        Ok(conn
            .query_row(
                "SELECT id FROM commands WHERE signed = ?1",
                [serde_json::to_string(&posted)?],
                |r| r.get(0),
            )
            .optional()?)
    })?;
    if let Some(id) = repeated {
        hub.write(sweep)?;
        return Ok(Json(hub.store.read(|conn| command_view(conn, &id))?));
    }
    let accepted = checked.map_err(|r| match r {
        Refusal::Time => ApiError::invalid("a command lives at most 24 hours"),
        other => refused(&other),
    })?;
    if accepted.device != device.id {
        return Err(ApiError::invalid("a device posts its own commands"));
    }
    let body = &accepted.command;
    hub.write(sweep)?;
    hub.write(|tx| {
        let grant = match &body.grant {
            Some(grant) => {
                let known: bool = tx.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM grants WHERE box = ?1 AND id = ?2)",
                    [&name, grant],
                    |r| r.get(0),
                )?;
                if !known {
                    return Err(ApiError::not_found("no such grant"));
                }
                grant.clone()
            }
            None => about_a_decision(tx, &roster, &accepted)?,
        };
        let new = tx.conn.execute(
            "INSERT OR IGNORE INTO commands (id, box, grant_id, device, signed, state, at,
                                             expires_at, request)
             VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8)",
            params![
                body.id,
                name,
                grant,
                device.id,
                serde_json::to_string(&posted)?,
                now,
                body.expires_at,
                body.request,
            ],
        )?;
        if new == 0 {
            return Err(refused(&Refusal::Replayed));
        }
        tx.event("command", Some(&name), &body.id, "queued")?;
        if body.grant.is_some() {
            grants::touch(tx, &name, &grant)?;
        }
        Ok(())
    })?;
    hub.wake_box(&name);
    let state = hub
        .wait_for(hub.options.confirm_wait, || {
            let view = hub.store.read(|conn| command_view(conn, &body.id))?;
            Ok((view["state"] != "queued").then_some(view))
        })
        .await?;
    match state {
        Some(view) => Ok(Json(view)),
        None => Ok(Json(hub.store.read(|conn| command_view(conn, &body.id))?)),
    }
}

/// Checks a `decision.undo` or `decision.hold` against the request and the decision the hub has.
/// It changes neither: the request waits again only when its box says so. Returns the grant that
/// was asked for.
fn about_a_decision(tx: &Tx<'_>, roster: &Roster, accepted: &AcceptedCommand) -> ApiResult<String> {
    let unknown = || ApiError::not_found("no such request");
    let command = &accepted.command;
    let (about, digest) = command.about_decision().ok_or_else(unknown)?;
    let row = find(tx.conn, about)?;
    if row.name != command.box_name {
        return Err(unknown());
    }
    let request = stored_request(&row.signed)?;
    if request.hold_ms.is_none() {
        return Err(ApiError::invalid(
            "the box of this request does not hold decisions: they count at once",
        ));
    }
    // Who may, before what is there. A decision known only from the box's report is not here to
    // look at; the box checks the command against it.
    check_decision_command(accepted, roster, &request, None).map_err(|r| refused(&r))?;
    if row.answer()?.as_deref() != Some(digest) {
        let mut error = ApiError::new(
            409,
            "not_held",
            "no such answer waits for the box or is held by it",
        );
        error.request = Some(view(tx.conn, roster, &accepted.device, &row, true, tx.now)?);
        return Err(error);
    }
    if let Some(decision) = &row.decision {
        let decision: Verified<Decision> = opened(decision)?;
        check_decision_command(accepted, roster, &request, Some(&decision))
            .map_err(|r| refused(&r))?;
    }
    Ok(request.subject.grant.clone())
}

/// `GET /v1/commands/{id}`.
///
/// # Errors
///
/// An authentication error or `not_found`.
pub async fn command_state(
    State(hub): State<Shared>,
    Path(id): Path<String>,
    call: Call,
) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    hub.write(sweep)?;
    Ok(Json(hub.store.read(|conn| command_view(conn, &id))?))
}

// Roster and devices

/// `GET /v1/roster`.
///
/// # Errors
///
/// An authentication error.
pub async fn roster(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    let roster = hub.roster()?;
    let now = hub.now();
    hub.write(sweep)?;
    let boxes = hub.store.read(|conn| {
        roster
            .boxes
            .iter()
            .map(|b| {
                let (seen, pending, active): (Option<i64>, i64, i64) = conn.query_row(
                    "SELECT (SELECT last_seen_at FROM boxes WHERE name = ?1),
                            (SELECT COUNT(*) FROM requests WHERE box = ?1 AND state = 'pending'),
                            (SELECT COUNT(*) FROM grants WHERE box = ?1 AND state = 'active')",
                    [&b.name],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                Ok(json!({
                    "name": b.name, "kind": b.kind, "enforced": b.enforced,
                    "key_fingerprint": b.key.fingerprint(), "last_seen_at": seen,
                    "pending": pending, "active_grants": active,
                    "fresh": seen.is_some_and(|at| now - at < FRESH_MS), "summary": null,
                }))
            })
            .collect::<ApiResult<Vec<_>>>()
    })?;
    Ok(Json(json!({ "roster": roster.signed(), "boxes": boxes })))
}

/// `GET /v1/devices`.
///
/// # Errors
///
/// An authentication error.
pub async fn devices(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    let me = client(&hub, &call)?;
    let roster = hub.roster()?;
    let list = hub.store.read(|conn| {
        let mut out = Vec::new();
        for d in &roster.devices {
            let (seen, decision, left): (Option<i64>, Option<i64>, bool) = conn.query_row(
                "SELECT last_seen_at, last_decision_at, left_self FROM devices WHERE id = ?1",
                [&d.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            if left {
                continue;
            }
            out.push(json!({
                "id": d.id, "name": d.name, "platform": d.platform, "self": d.id == me.id,
                "key_fingerprint": d.auth_key.fingerprint(), "presence": d.presence,
                "tiers": d.tiers, "added_at": d.added_at, "last_seen_at": seen,
                "last_decision_at": decision,
            }));
        }
        Ok(out)
    })?;
    Ok(Json(json!({ "devices": list })))
}

/// `DELETE /v1/devices/self`.
///
/// # Errors
///
/// An authentication error.
pub async fn leave(State(hub): State<Shared>, call: Call) -> ApiResult<StatusCode> {
    let me = client(&hub, &call)?;
    hub.write(|tx| {
        tx.conn
            .execute("UPDATE devices SET left_self = 1 WHERE id = ?1", [&me.id])?;
        withdraw_work(tx, &me.id)?;
        tx.wake();
        Ok(())
    })?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops passing on what a device that is gone had handed in. A decision its box holds is the
/// box's to end, and a take-back still goes out: it can only stop something.
///
/// # Errors
///
/// A database error.
pub fn withdraw_work(tx: &Tx<'_>, device: &str) -> ApiResult<()> {
    let open: Vec<(String, String)> = tx
        .conn
        .prepare(
            "SELECT r.id, r.box FROM requests r JOIN decisions d ON d.request = r.id
             WHERE d.device = ?1 AND r.state = 'submitted' AND r.held_until IS NULL",
        )?
        .query_map([device], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, name) in open {
        let seq = tx.event("request", Some(&name), &id, "pending")?;
        tx.conn.execute(
            "UPDATE requests SET state = 'pending', resolution = NULL, seq = ?2 WHERE id = ?1",
            params![id, seq],
        )?;
        tx.conn
            .execute("DELETE FROM decisions WHERE request = ?1", [&id])?;
    }
    let queued: Vec<(String, String, String)> = tx
        .conn
        .prepare(
            "SELECT id, box, grant_id FROM commands
             WHERE device = ?1 AND state = 'queued' AND request IS NULL",
        )?
        .query_map([device], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (id, name, grant) in queued {
        tx.conn.execute(
            "UPDATE commands SET state = 'refused', at = ?2, message = 'its device was removed'
             WHERE id = ?1",
            params![id, tx.now],
        )?;
        tx.event("command", Some(&name), &id, "refused")?;
        grants::touch(tx, &name, &grant)?;
    }
    Ok(())
}

/// `PUT` and `DELETE /v1/devices/self/push`: reserved.
///
/// # Errors
///
/// Always: an authentication error or `push_unavailable`.
pub async fn push(State(hub): State<Shared>, call: Call) -> ApiResult<StatusCode> {
    client(&hub, &call)?;
    Err(ApiError::new(
        501,
        "push_unavailable",
        "this hub has no push sender yet",
    ))
}

// Pairing

struct Pairing {
    state: String,
    device: Option<String>,
    auth_key: Option<String>,
    claim: Option<String>,
}

fn find_pairing(conn: &Connection, id: &str) -> ApiResult<Pairing> {
    conn.query_row(
        "SELECT state, device, auth_key, claim FROM pairings WHERE id = ?1",
        [id],
        |r| {
            Ok(Pairing {
                state: r.get(0)?,
                device: r.get(1)?,
                auth_key: r.get(2)?,
                claim: r.get(3)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| ApiError::not_found("no such pairing"))
}

/// `POST /v1/pair/{id}/claim`: the one claim an offer takes. The hub checks the proofs of
/// possession; only the owner's machine knows the secret and can check the rest.
///
/// # Errors
///
/// `not_found`, `expired`, `pairing_rejected`, `already_decided` for a second claim, or what is
/// wrong with this one.
pub async fn claim(
    State(hub): State<Shared>,
    Path(id): Path<String>,
    call: Call,
) -> ApiResult<Json<Value>> {
    hub.write(sweep)?;
    hub.store.read(|conn| find_pairing(conn, &id))?;
    let claim = Claim::parse(&call.body).map_err(|r| refused(&r))?;
    claim.check_signatures(&id).map_err(|e| match e {
        cylinder_approval::pairing::ClaimRefusal::Malformed(r) => refused(&r),
        _ => ApiError::bad_signature(e.to_string()),
    })?;
    let device = claim.device_id();
    let text = String::from_utf8_lossy(&call.body).into_owned();
    hub.write(|tx| {
        let found = find_pairing(tx.conn, &id)?;
        match found.state.as_str() {
            "open" => {}
            "claimed" if found.claim.as_ref() == Some(&text) => return Ok(()),
            "expired" => return Err(ApiError::new(410, "expired", "the pairing offer ran out")),
            "rejected" => {
                return Err(ApiError::new(
                    403,
                    "pairing_rejected",
                    "the owner said no on the Mac",
                ));
            }
            _ => {
                return Err(ApiError::new(
                    409,
                    "already_decided",
                    "another device claimed this offer",
                ));
            }
        }
        tx.conn.execute(
            "UPDATE pairings SET state = 'claimed', claim = ?2, device = ?3, auth_key = ?4,
                                 decide_key = ?5 WHERE id = ?1",
            params![
                id,
                text,
                device,
                claim.auth_key.to_string(),
                claim.decide_key.to_string()
            ],
        )?;
        tx.wake();
        Ok(())
    })?;
    Ok(Json(json!({ "device_id": device, "state": "claimed" })))
}

/// `GET /v1/pair/{id}`, for the device that claimed it.
///
/// # Errors
///
/// `not_found`, or an authentication error for any other caller.
pub async fn pairing(
    State(hub): State<Shared>,
    Path(id): Path<String>,
    call: Call,
) -> ApiResult<Json<Value>> {
    let found = hub.store.read(|conn| find_pairing(conn, &id))?;
    let (Some(device), Some(key)) = (&found.device, &found.auth_key) else {
        return Err(ApiError::unauthenticated("nobody claimed this pairing yet"));
    };
    auth::claimant(&hub, &call, device, key)?;
    let wait = call.number("wait")?.unwrap_or(0).clamp(0, MAX_PAIR_WAIT_S);
    hub.write(sweep)?;
    hub.wait(wait, || {
        let state = hub.store.read(|conn| Ok(find_pairing(conn, &id)?.state))?;
        Ok((state != "claimed").then_some(()))
    })
    .await?;
    let state = hub.store.read(|conn| Ok(find_pairing(conn, &id)?.state))?;
    let mut out = json!({ "state": state, "device_id": device });
    if state == "confirmed" {
        let roster = hub.roster()?;
        out["owner_key"] = json!(roster.owner_key);
        out["roster"] = json!(roster.signed());
    }
    Ok(Json(out))
}
