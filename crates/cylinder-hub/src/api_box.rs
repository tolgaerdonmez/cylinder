//! The calls of the boxes: sync, the roster and pairing offers (design, "The box sync").

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, State};
use cylinder_approval::pairing::{BoxPairingAnswer, PairingAction};
use cylinder_approval::sync::{
    Acked, CommandState, DecidedBy, Held, RefusedRequest, Resolution, ResolutionState, SyncBody,
    SyncScope, Wait,
};
use cylinder_approval::{
    Body as _, Decision, HOLD_COMMAND_MS, JsonText, OWNER_DEVICE, PublicKey, Refusal, Roster,
    Signed, Verb, Verified, accept_roster, check_box_pairing, check_sync, verify_request,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::auth::{Call, refused, take_box_nonce};
use crate::error::{ApiError, ApiResult};
use crate::serve::{Hub, MAX_BODY, Shared, owner_key};
use crate::store::{Tx, decision_digest, set_meta, sweep, was_undone};
use crate::{api_client, feed, grants, hook, push};

/// How many open requests one box may have.
const MAX_PENDING: i64 = 50;
/// A box silent for longer is announced when it is back.
const QUIET_MS: i64 = 180_000;

/// The error for a box's body that does not check.
fn box_refused(refusal: &Refusal) -> ApiError {
    match refusal {
        Refusal::Box => ApiError::unauthenticated("no box with this name and key is on the roster"),
        other => refused(other),
    }
}

/// `POST /v1/box/sync`.
///
/// # Errors
///
/// A body that is not signed by a roster box, or a database error.
pub async fn sync(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    let signed: Signed = call.json()?;
    let roster = hub.roster()?;
    let body = check_sync(&signed, &roster, hub.now()).map_err(|r| box_refused(&r))?;
    let name = body.box_name.clone();
    let taken = hub.write(|tx| {
        sweep(tx)?;
        take_box_nonce(tx, &name, &body.nonce, body.time)?;
        take(tx, &roster, &body)
    })?;
    if let Some(command) = &hub.options.on_pending {
        for input in &taken.arrived {
            hook::run(command, input);
        }
    }
    if let Some(wait) = &body.wait {
        hub.wait(i64::from(wait.seconds), || {
            let over = hub
                .store
                .read(|conn| wait_is_over(conn, &name, wait, body.scope))?;
            Ok(over.then_some(()))
        })
        .await?;
    }
    let mut answer = deliveries(&hub, &body)?;
    answer["acked"] = json!(taken.acked);
    answer["refused"] = json!(taken.refused);
    Ok(Json(answer))
}

/// Whether there is something to answer a box with that waits for a request: the request was
/// closed, or a decision the box does not hold or a command about the request waits.
///
/// A box that holds an answer waits here only to hear of a take-back, and nothing else syncs it
/// meanwhile. So whatever else waits for it ends the wait too: the owner may answer several
/// requests in a row. A job (`scope`) hears of its own request alone.
fn wait_is_over(
    conn: &Connection,
    name: &str,
    wait: &Wait,
    scope: Option<SyncScope>,
) -> ApiResult<bool> {
    let row: Option<(String, Option<String>)> = conn
        .prepare_cached(
            "SELECT r.state, d.signed FROM requests r LEFT JOIN decisions d ON d.request = r.id
             WHERE r.id = ?1 AND r.box = ?2",
        )?
        .query_row([&wait.request, name], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((state, decision)) = row else {
        return Ok(false);
    };
    let new = match (state.as_str(), &wait.holding, decision) {
        ("pending", ..) | ("submitted", Some(_), None) => false,
        ("submitted", Some(holding), Some(decision)) => decision_digest(&decision)? != *holding,
        _ => true,
    };
    let everything = wait.holding.is_some() && scope.is_none();
    let command: bool = conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM commands
                            WHERE box = ?1 AND state = 'queued' AND (?3 OR request = ?2))",
        )?
        .query_row(params![name, wait.request, everything], |r| r.get(0))?;
    if new || command || !everything {
        return Ok(new || command);
    }
    let others: Vec<(String, Option<String>)> = conn
        .prepare_cached(
            "SELECT d.signed, r.held_decision FROM decisions d JOIN requests r ON r.id = d.request
             WHERE r.box = ?1 AND r.state = 'submitted' AND r.id != ?2",
        )?
        .query_map([name, &wait.request], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (signed, held) in others {
        if held != Some(decision_digest(&signed)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What waits for a box: a newer roster, decisions and commands. They are handed out until the
/// box reports what became of them. A scoped body gets only the decisions, and the commands about
/// decisions, for requests it names.
fn deliveries(hub: &Hub, body: &SyncBody) -> ApiResult<Value> {
    let (name, held) = (body.box_name.as_str(), body.roster_version);
    let only: Option<BTreeSet<String>> = body.scope.map(|SyncScope::Requests| {
        let new = body.requests.iter().filter_map(claimed_id);
        let settled = body.resolutions.iter().map(|r| r.request.clone());
        let waited = body.wait.iter().map(|w| w.request.clone());
        new.chain(settled).chain(waited).collect()
    });
    let roster = hub
        .maybe_roster()
        .filter(|r| r.version > held)
        .map(|r| r.signed().clone());
    hub.store.read(|conn| {
        let decisions = conn
            .prepare_cached(
                "SELECT d.request, d.signed FROM decisions d JOIN requests r ON r.id = d.request
                 WHERE r.box = ?1 AND r.state = 'submitted' ORDER BY d.at",
            )?
            .query_map([name], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .filter(|row| match (&only, row) {
                (Some(only), Ok((request, _))) => only.contains(request),
                _ => true,
            })
            .map(|row| {
                let (request, signed) = row?;
                Ok(json!({ "request": request, "signed": serde_json::from_str::<Value>(&signed)? }))
            })
            .collect::<ApiResult<Vec<_>>>()?;
        let commands = conn
            .prepare_cached(
                "SELECT request, signed FROM commands WHERE box = ?1 AND state = 'queued'
                 ORDER BY at, rowid",
            )?
            .query_map([name], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?))
            })?
            .filter(|row| match (&only, row) {
                (Some(only), Ok((request, _))) => {
                    request.as_ref().is_some_and(|r| only.contains(r))
                }
                _ => true,
            })
            .map(|row| Ok(serde_json::from_str(&row?.1)?))
            .collect::<ApiResult<Vec<Value>>>()?;
        Ok(json!({
            "roster": roster, "decisions": decisions, "commands": commands, "time": hub.now(),
        }))
    })
}

struct Taken {
    acked: Acked,
    /// Requests and grants the hub did not take, with why.
    refused: Vec<RefusedRequest>,
    /// Hook inputs of new pending requests.
    arrived: Vec<Value>,
}

fn take(tx: &Tx<'_>, roster: &Roster, body: &SyncBody) -> ApiResult<Taken> {
    let name = body.box_name.as_str();
    let seen: Option<i64> = tx
        .conn
        .query_row(
            "SELECT last_seen_at FROM boxes WHERE name = ?1",
            [name],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    tx.conn.execute(
        "UPDATE boxes SET last_seen_at = ?2 WHERE name = ?1",
        params![name, tx.now],
    )?;
    if seen.is_none_or(|at| tx.now - at > QUIET_MS) {
        tx.event("box", Some(name), name, "fresh")?;
    }

    let mut acked = Acked::default();
    let mut not_taken = Vec::new();
    let mut new = Vec::new();
    for signed in &body.requests {
        match take_request(tx, roster, name, signed) {
            Ok((id, is_new)) => {
                if is_new {
                    new.push(id.clone());
                }
                acked.requests.push(id);
            }
            Err(e) if e.status == 500 => return Err(e),
            Err(e) => not_taken.push(RefusedRequest {
                request: claimed_id(signed),
                grant: None,
                code: e.code.to_owned(),
                message: e.message,
                retry_after_ms: e.retry_after_ms,
            }),
        }
    }
    take_grants(tx, name, &body.grants, &mut not_taken)?;
    let data: Vec<Value> = body
        .audit
        .records
        .iter()
        .map(|r| serde_json::from_str(r.data.as_str()).unwrap_or_default())
        .collect();
    let records: Vec<feed::Record<'_>> = body
        .audit
        .records
        .iter()
        .zip(&data)
        .map(|(r, data)| feed::Record {
            seq: r.seq,
            at: r.at,
            action: &r.action,
            subject: &r.subject,
            data,
            prev_hash: &r.prev_hash,
            hash: &r.hash,
        })
        .collect();
    acked.audit_seq = feed::intake(tx, name, &records)?.unwrap_or(body.audit.after);
    for resolution in &body.resolutions {
        resolve(tx, &roster.owner_key, body, resolution)?;
        acked.resolutions.push(resolution.request.clone());
    }
    for result in &body.commands {
        let state = match result.state {
            CommandState::Applied => "applied",
            CommandState::AlreadyEnded => "already_ended",
            CommandState::Refused => "refused",
            CommandState::Expired => "expired",
        };
        command_result(
            tx,
            name,
            &result.id,
            state,
            result.at,
            result.message.as_deref(),
        )?;
        acked.commands.push(result.id.clone());
    }
    sweep(tx)?;
    let mut arrived = Vec::new();
    for id in new {
        if let Some(input) = hook_input(tx.conn, &id)? {
            arrived.push(input);
        }
    }
    Ok(Taken {
        acked,
        refused: not_taken,
        arrived,
    })
}

/// Stores what the apps can read of the grants; the rest is named in `not_taken`, because a bad
/// snapshot must not keep the box from syncing.
fn take_grants(
    tx: &Tx<'_>,
    name: &str,
    snapshots: &[Value],
    not_taken: &mut Vec<RefusedRequest>,
) -> ApiResult<()> {
    for snapshot in snapshots {
        match grants::store(tx, name, snapshot) {
            Ok(()) => {}
            Err(e) if e.status == 500 => return Err(e),
            Err(e) => not_taken.push(RefusedRequest {
                request: None,
                grant: snapshot
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                code: e.code.to_owned(),
                message: e.message,
                retry_after_ms: None,
            }),
        }
    }
    Ok(())
}

/// The id a refused request gives itself, so the box knows which one was meant.
fn claimed_id(signed: &Signed) -> Option<String> {
    let body: Value = serde_json::from_slice(&signed.body_bytes().ok()?).ok()?;
    Some(body.get("id")?.as_str()?.to_owned())
}

/// Stores a request once. Returns its id and whether it is new.
fn take_request(
    tx: &Tx<'_>,
    roster: &Roster,
    name: &str,
    signed: &Signed,
) -> ApiResult<(String, bool)> {
    if signed.body_b64.len() / 4 * 3 > MAX_BODY {
        return Err(ApiError::invalid(format!(
            "the request is larger than {MAX_BODY} bytes"
        )));
    }
    let request = verify_request(signed, roster).map_err(|r| box_refused(&r))?;
    if request.box_name != name {
        return Err(ApiError::invalid("the request is another box's"));
    }
    let digest = request.digest();
    let held: Option<(String, String)> = tx
        .conn
        .query_row(
            "SELECT box, digest FROM requests WHERE id = ?1",
            [&request.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match held {
        Some((held_box, held_digest)) if held_box == name && held_digest == digest => {
            return Ok((request.id.clone(), false));
        }
        Some(_) => {
            return Err(ApiError::invalid(
                "another request with this id is stored already",
            ));
        }
        None => {}
    }
    let open: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM requests WHERE box = ?1 AND state IN ('pending', 'submitted')",
        [name],
        |r| r.get(0),
    )?;
    if open >= MAX_PENDING {
        let mut e = ApiError::new(
            429,
            "rate_limited",
            format!("{name} already has {open} open requests"),
        );
        e.retry_after_ms = Some(60_000);
        return Err(e);
    }
    let seq = tx.event("request", Some(name), &request.id, "pending")?;
    let body = String::from_utf8_lossy(request.bytes());
    tx.conn.execute(
        "INSERT INTO requests (id, seq, box, kind, tier, title, state, created_at, expires_at,
                               digest, signed, body)
         VALUES (?1, ?2, ?3, 'grant', ?4, ?5, 'pending', ?6, ?7, ?8, ?9, ?10)",
        params![
            request.id,
            seq,
            name,
            json!(request.tier).as_str(),
            request.title,
            request.created_at,
            request.expires_at,
            digest,
            serde_json::to_string(signed)?,
            body
        ],
    )?;
    Ok((request.id.clone(), true))
}

/// What the hook gets: no text an agent wrote.
fn hook_input(conn: &Connection, id: &str) -> ApiResult<Option<Value>> {
    Ok(conn
        .query_row(
            "SELECT box, tier, kind, title FROM requests WHERE id = ?1 AND state = 'pending'",
            [id],
            |r| {
                Ok(json!({
                    "id": id, "box": r.get::<_, String>(0)?, "tier": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?, "title": r.get::<_, String>(3)?,
                    "link": format!("cylinder-approver://request/{id}"),
                }))
            },
        )
        .optional()?)
}

/// A request as the hub has it when its box reports.
struct Known {
    state: String,
    resolution: Option<String>,
    last_refusal: Option<String>,
    digest: String,
    held_decision: Option<String>,
    held_until: Option<i64>,
    /// The signed decision the hub handed out, or would.
    decision: Option<String>,
}

impl Known {
    /// Whether its box said how it ended. The hub's own clock may have called it expired.
    fn is_closed(&self) -> ApiResult<bool> {
        Ok(match self.state.as_str() {
            "pending" | "submitted" => false,
            "expired" => {
                let said: Option<Value> = self
                    .resolution
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?;
                said.is_some_and(|r| r["confirmed_by_box"] == true)
            }
            _ => true,
        })
    }
}

/// Takes what a box says became of a request. The box decides; the hub only records.
fn resolve(tx: &Tx<'_>, owner: &PublicKey, body: &SyncBody, report: &Resolution) -> ApiResult<()> {
    let name = body.box_name.as_str();
    let row: Option<Known> = tx
        .conn
        .query_row(
            "SELECT r.state, r.resolution, r.last_refusal, r.digest, r.held_decision,
                    r.held_until, d.signed
             FROM requests r LEFT JOIN decisions d ON d.request = r.id
             WHERE r.id = ?1 AND r.box = ?2",
            [&report.request, name],
            |r| {
                Ok(Known {
                    state: r.get(0)?,
                    resolution: r.get(1)?,
                    last_refusal: r.get(2)?,
                    digest: r.get(3)?,
                    held_decision: r.get(4)?,
                    held_until: r.get(5)?,
                    decision: r.get(6)?,
                })
            },
        )
        .optional()?;
    // A request the hub no longer holds: nothing to record, and nothing to send again.
    let Some(row) = row else {
        return Ok(());
    };
    let refusal = report
        .refusal
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    if report.state == ResolutionState::Pending {
        return still_open(tx, body, report, &row, refusal.as_deref());
    }
    let Known {
        state,
        resolution,
        last_refusal,
        digest,
        decision: handed,
        ..
    } = row;
    let (new_state, decision, otherwise) = match report.state {
        ResolutionState::Approved => ("approved", Some("approve"), None),
        ResolutionState::Denied => ("denied", Some("deny"), None),
        ResolutionState::Withdrawn => ("withdrawn", None, Some("requester")),
        ResolutionState::Expired | ResolutionState::Pending => ("expired", None, Some("system")),
    };
    let decided_by = match report.decided_by {
        Some(by) => json!(by),
        None => json!(otherwise),
    };
    if report.decided_by == Some(DecidedBy::Device)
        && let Some(handed) = &handed
        && !is_what_counted(handed, report, decision)
    {
        // A second denial that came too late: the first one counted, and is not here any more.
        drop_decision(tx, &report.request)?;
    }
    if let Some(signed) = owner_decision(owner, name, report, &digest) {
        tx.conn.execute(
            "INSERT OR REPLACE INTO decisions (request, device, signed, at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                report.request,
                OWNER_DEVICE,
                serde_json::to_string(signed)?,
                tx.now
            ],
        )?;
    }
    let new = json!({
        "decision": decision, "decided_by": decided_by, "device": report.device,
        "at": report.at, "note": report.note, "confirmed_by_box": true,
    })
    .to_string();
    if state == new_state && resolution.as_ref() == Some(&new) && refusal == last_refusal {
        return Ok(());
    }
    let seq = tx.event("request", Some(name), &report.request, new_state)?;
    tx.conn.execute(
        "UPDATE requests SET state = ?2, seq = ?3, resolution = ?4, last_refusal = ?5,
                             resolved_at = ?6, held_decision = NULL, held_until = NULL
         WHERE id = ?1",
        params![report.request, new_state, seq, new, refusal, tx.now],
    )?;
    Ok(())
}

/// Takes a report about a request that is still open at its box: the box holds an answer, an
/// answer was taken back, or the box refused one. Two calls of one box can arrive in the wrong
/// order, so what is over already changes nothing.
fn still_open(
    tx: &Tx<'_>,
    body: &SyncBody,
    report: &Resolution,
    row: &Known,
    refusal: Option<&str>,
) -> ApiResult<()> {
    let id = report.request.as_str();
    if let Some(undone) = &report.undone {
        tx.conn.execute(
            "INSERT OR IGNORE INTO undone (request, decision) VALUES (?1, ?2)",
            [id, &undone.decision],
        )?;
    }
    let handed = row.decision.as_deref().map(decision_digest).transpose()?;
    // The same refusal again must not touch a newer decision.
    let refused = refusal.is_some() && refusal != row.last_refusal.as_deref();
    if let Some(held) = &report.held {
        // Another decision is on its way to the box: the note after a denial.
        let newer = !refused && handed.as_ref().is_some_and(|d| *d != held.decision);
        if newer || row.is_closed()? || was_undone(tx.conn, id, &held.decision)? {
            return Ok(());
        }
        let refusal = refusal.filter(|_| refused);
        return is_held(tx, body, id, held, row, handed.as_deref(), refusal);
    }
    let answer = handed.or_else(|| row.held_decision.clone());
    let undone = row.state == "submitted"
        && report
            .undone
            .as_ref()
            .is_some_and(|u| answer.as_ref() == Some(&u.decision));
    if !undone && !refused {
        return Ok(());
    }
    let state = if row.state == "submitted" {
        drop_decision(tx, id)?;
        "pending"
    } else {
        &row.state
    };
    let kept = row.resolution.as_ref().filter(|_| state != "pending");
    let seq = tx.event("request", Some(&body.box_name), id, state)?;
    tx.conn.execute(
        "UPDATE requests SET state = ?2, seq = ?3, resolution = ?4,
                             last_refusal = COALESCE(?5, last_refusal),
                             held_decision = NULL, held_until = NULL
         WHERE id = ?1",
        params![id, state, seq, kept, refusal],
    )?;
    Ok(())
}

/// Notes that the box holds `held`. A box says so in every call while it does, so only news is an
/// event.
fn is_held(
    tx: &Tx<'_>,
    body: &SyncBody,
    id: &str,
    held: &Held,
    row: &Known,
    handed: Option<&str>,
    refusal: Option<&str>,
) -> ApiResult<()> {
    // What is left by the box's own clock, so that no clock is compared with another.
    let left = held.until.saturating_sub(body.time);
    let until = tx.now + left.clamp(0, *HOLD_COMMAND_MS.end());
    let submitted = row.state == "submitted";
    let known = submitted
        && row.held_decision.as_ref() == Some(&held.decision)
        && row.held_until.is_some_and(|at| at.abs_diff(until) < 1000);
    if known && refusal.is_none() {
        return Ok(());
    }
    let is_here = handed == Some(held.decision.as_str());
    if handed.is_some() && !is_here {
        drop_decision(tx, id)?;
    }
    let resolution = match &row.resolution {
        Some(resolution) if submitted && is_here => resolution.clone(),
        _ => json!({
            "decision": held.verb, "decided_by": "device", "device": held.device, "at": held.at,
            "note": held.note, "confirmed_by_box": false,
        })
        .to_string(),
    };
    let seq = tx.event("request", Some(&body.box_name), id, "submitted")?;
    tx.conn.execute(
        "UPDATE requests SET state = 'submitted', seq = ?2, resolution = ?3,
                             last_refusal = COALESCE(?4, last_refusal), resolved_at = NULL,
                             held_decision = ?5, held_until = ?6
         WHERE id = ?1",
        params![id, seq, resolution, refusal, held.decision, until],
    )?;
    Ok(())
}

fn drop_decision(tx: &Tx<'_>, request: &str) -> ApiResult<()> {
    tx.conn
        .execute("DELETE FROM decisions WHERE request = ?1", [request])?;
    Ok(())
}

/// Whether `signed` is the decision of a device that a box reports as final. The hub checked it
/// when it took it.
fn is_what_counted(signed: &str, report: &Resolution, verb: Option<&str>) -> bool {
    let read = || {
        let signed: Signed = serde_json::from_str(signed).ok()?;
        Decision::parse(&signed.body_bytes().ok()?).ok()
    };
    read().is_some_and(|d| {
        json!(d.decision).as_str() == verb
            && Some(&d.device) == report.device.as_ref()
            && d.note == report.note
    })
}

/// The signed decision in a report, if the owner key made it for exactly this request and it says
/// what the box reports. Anything else is not kept: the app would show it as the owner's.
fn owner_decision<'a>(
    owner: &PublicKey,
    name: &str,
    report: &'a Resolution,
    digest: &str,
) -> Option<&'a Signed> {
    if report.decided_by != Some(DecidedBy::OwnerKey) {
        return None;
    }
    let signed = report.signed.as_ref()?;
    let decision: Verified<Decision> = signed.open(owner).ok()?;
    let verb = match report.state {
        ResolutionState::Approved => Verb::Approve,
        ResolutionState::Denied => Verb::Deny,
        _ => return None,
    };
    (decision.request == report.request
        && decision.request_digest == digest
        && decision.box_name == name
        && decision.device == OWNER_DEVICE
        && decision.decision == verb)
        .then_some(signed)
}

fn command_result(
    tx: &Tx<'_>,
    name: &str,
    id: &str,
    state: &str,
    at: i64,
    message: Option<&str>,
) -> ApiResult<()> {
    // A box may have applied a command just before the hub's own clock called it expired.
    let about: Option<(String, Option<String>)> = tx
        .conn
        .query_row(
            "UPDATE commands SET state = ?3, at = ?4, message = ?5
             WHERE id = ?1 AND box = ?2 AND state IN ('queued', 'expired') AND state != ?3
             RETURNING grant_id, request",
            params![id, name, state, at, message],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((grant, request)) = about else {
        return Ok(());
    };
    tx.event("command", Some(name), id, state)?;
    if request.is_some() {
        // About a decision: it changes no grant, and what became of the request is reported.
        return Ok(());
    }
    let over = matches!(state, "applied" | "already_ended")
        && grants::set_state(tx, name, &grant, "ended")?;
    if !over {
        grants::touch(tx, name, &grant)?;
    }
    Ok(())
}

// Roster

/// The stored roster, read back under the pinned owner key.
///
/// # Errors
///
/// A database error, or a stored roster that no longer verifies.
pub fn stored_roster(conn: &Connection) -> ApiResult<Option<Verified<Roster>>> {
    let signed: Option<String> = conn
        .query_row("SELECT signed FROM roster WHERE id = 1", [], |r| r.get(0))
        .optional()?;
    let (Some(signed), Some(owner)) = (signed, owner_key(conn)?) else {
        return Ok(None);
    };
    let signed: Signed = serde_json::from_str(&signed)?;
    accept_roster(&signed, &owner, None)
        .map(Some)
        .map_err(|r| refused(&r))
}

/// `PUT /v1/box/roster`. The roster proves itself: it is signed by the owner key, which the hub
/// pins with the first one it takes.
///
/// # Errors
///
/// `bad_signature` for another owner, `invalid` for an older version.
pub async fn put_roster(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    let signed: Signed = call.json()?;
    let pinned = hub.store.read(owner_key)?;
    let mut version = 0;
    hub.replace_roster(|held| {
        if let Some(held) = held.filter(|h| *h.signed() == signed) {
            version = held.version;
            return Ok(None);
        }
        let key = match &pinned {
            Some(key) => key.clone(),
            None => PublicKey::parse(&signed.key).map_err(|r| refused(&r))?,
        };
        let new = accept_roster(&signed, &key, held.map(|h| h.version)).map_err(|r| refused(&r))?;
        version = new.version;
        hub.write(|tx| {
            // Two first rosters at once: the lock let only one in, so look at the pin again.
            if let Some(now) = owner_key(tx.conn)?
                && now != key
            {
                return Err(refused(&Refusal::Owner));
            }
            set_meta(tx.conn, "owner_key", &key.to_string())?;
            publish(
                tx,
                held.map(|h| &**h),
                &new,
                hub.options.local.as_ref().map(|l| l.name.as_str()),
            )
        })?;
        Ok(Some(new))
    })?;
    // Boxes and devices of the new roster can call now.
    hub.write(|tx| {
        tx.wake();
        Ok(())
    })?;
    Ok(Json(json!({ "version": version })))
}

fn publish(
    tx: &Tx<'_>,
    old: Option<&Roster>,
    new: &Verified<Roster>,
    local: Option<&str>,
) -> ApiResult<()> {
    let conn = tx.conn;
    conn.execute(
        "INSERT OR REPLACE INTO roster (id, version, signed, body, at) VALUES (1, ?1, ?2, ?3, ?4)",
        params![
            i64::try_from(new.version).unwrap_or(i64::MAX),
            serde_json::to_string(new.signed())?,
            String::from_utf8_lossy(new.bytes()),
            tx.now
        ],
    )?;
    conn.execute("UPDATE boxes SET active = 0", [])?;
    for b in &new.boxes {
        // A box with a new key is a new box: its audit log starts over.
        conn.execute(
            "INSERT INTO boxes (name, key, active) VALUES (?1, ?2, 1)
             ON CONFLICT (name) DO UPDATE SET active = 1, key = excluded.key,
                 audit_seq = CASE WHEN key = excluded.key THEN audit_seq END,
                 audit_hash = CASE WHEN key = excluded.key THEN audit_hash END",
            params![b.name, b.key.to_string()],
        )?;
    }
    conn.execute("UPDATE devices SET active = 0", [])?;
    for d in &new.devices {
        conn.execute(
            "INSERT INTO devices (id, name, auth_key, active) VALUES (?1, ?2, ?3, 1)
             ON CONFLICT (id) DO UPDATE SET active = 1, name = excluded.name",
            params![d.id, d.name, d.auth_key.to_string()],
        )?;
        let confirmed = conn.execute(
            "UPDATE pairings SET state = 'confirmed'
             WHERE state IN ('claimed', 'expired') AND auth_key = ?1 AND decide_key = ?2",
            [d.auth_key.to_string(), d.decide_key.to_string()],
        )?;
        if confirmed > 0 {
            conn.execute("UPDATE devices SET left_self = 0 WHERE id = ?1", [&d.id])?;
        }
    }
    push::forget_gone(tx)?;
    tx.event("roster", None, &new.version.to_string(), "published")?;
    let Some(at) = local.or_else(|| new.boxes.first().map(|b| b.name.as_str())) else {
        return Ok(());
    };
    note_changes(tx, old, new, at)
}

/// Puts what changed on the roster into the feed, under the box `at` the owner works on.
fn note_changes(tx: &Tx<'_>, old: Option<&Roster>, new: &Roster, at: &str) -> ApiResult<()> {
    let detail = format!("roster version {}", new.version);
    let Some(old) = old else {
        return feed::note(tx, at, "roster.published", "the first roster", &detail);
    };
    let mut noted = false;
    let mut note = |name: &str, action: &str, title: String| {
        noted = true;
        feed::note(tx, name, action, &title, &detail)
    };
    for d in &old.devices {
        if new.device(&d.id).is_none() {
            note(at, "device.removed", format!("device {} removed", d.name))?;
            api_client::withdraw_work(tx, &d.id)?;
        }
    }
    for d in &new.devices {
        match old.device(&d.id) {
            None => note(at, "device.added", format!("device {} added", d.name))?,
            Some(before) if before != d => {
                note(at, "device.changed", format!("device {} changed", d.name))?;
            }
            Some(_) => {}
        }
    }
    for b in &old.boxes {
        if new.box_named(&b.name).is_none() {
            note(&b.name, "box.removed", format!("box {} removed", b.name))?;
        }
    }
    for b in &new.boxes {
        match old.box_named(&b.name) {
            None => note(&b.name, "box.added", format!("box {} added", b.name))?,
            Some(before) if before != b => {
                note(&b.name, "box.changed", format!("box {} changed", b.name))?;
            }
            Some(_) => {}
        }
    }
    if !noted {
        feed::note(tx, at, "roster.changed", "the roster changed", &detail)?;
    }
    Ok(())
}

// Pairing

/// `POST /v1/box/pairings/{id}`: a box opens an offer, waits for its claim or ends it. The hub
/// never sees the offer's secret, and there is no way to confirm here: only a roster does that.
///
/// # Errors
///
/// A body that does not check, `already_decided` for an id that was opened before, `not_found`
/// for a pairing of another box.
pub async fn pairing(
    State(hub): State<Shared>,
    Path(id): Path<String>,
    call: Call,
) -> ApiResult<Json<BoxPairingAnswer>> {
    let signed: Signed = call.json()?;
    let roster = hub.roster()?;
    let body = check_box_pairing(&signed, &roster, &id, hub.now()).map_err(|r| box_refused(&r))?;
    let name = body.box_name.as_str();
    hub.write(|tx| {
        sweep(tx)?;
        take_box_nonce(tx, name, &body.nonce, body.time)?;
        match body.action {
            PairingAction::Open => {
                let new = tx.conn.execute(
                    "INSERT OR IGNORE INTO pairings (id, box, state, expires_at)
                     VALUES (?1, ?2, 'open', ?3)",
                    params![id, name, body.expires_at],
                )?;
                if new == 0 {
                    return Err(ApiError::new(
                        409,
                        "already_decided",
                        "a pairing with this id was opened before",
                    ));
                }
            }
            PairingAction::Poll => {}
            PairingAction::Reject => {
                let reason = json!(body.reason);
                tx.conn.execute(
                    "UPDATE pairings SET state = 'rejected', reason = ?3
                     WHERE id = ?1 AND box = ?2 AND state IN ('open', 'claimed')",
                    params![id, name, reason.as_str()],
                )?;
            }
        }
        // The next expiry may be sooner now, and a device may wait for this answer.
        tx.wake();
        Ok(())
    })?;
    let found = || {
        hub.store.read(|conn| {
            conn.query_row(
                "SELECT state, claim FROM pairings WHERE id = ?1 AND box = ?2",
                [id.as_str(), name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .ok_or_else(|| ApiError::not_found("no such pairing of this box"))
        })
    };
    hub.wait(i64::from(body.wait_s.unwrap_or(0)), || {
        Ok((found()?.0 != "open").then_some(()))
    })
    .await?;
    let (state, claim) = found()?;
    Ok(Json(BoxPairingAnswer {
        state: serde_json::from_value(json!(state))?,
        claim: claim
            .map(JsonText::new)
            .transpose()
            .map_err(|r| refused(&r))?,
        time: hub.now(),
    }))
}
