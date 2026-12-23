//! Tells devices about requests while their app is closed (contract 5.3, "Push target").
//!
//! One table says which device wants pushes, a second what became of the push about each request.
//! What to send follows from these and the requests alone, so taking in a request does nothing for
//! it: it cannot fail or wait because of a push, and a restart forgets none.
//!
//! | `pushes.state` | Means | Next |
//! |---|---|---|
//! | `alert` | the device has to hear of the request | `shown`, or `done` when it ended before |
//! | `shown` | Apple took the alert | `over` when the request ends |
//! | `over` | the app has to take the notification away | `done` |
//! | `done` | nothing more to send | |

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use cylinder_approval::Roster;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::apns::{Apns, Environment, Outcome, Push};
use crate::auth::{Call, client};
use crate::error::{ApiError, ApiResult};
use crate::serve::{Hub, Shared};
use crate::store::{DAY_MS, Tx};

/// The pauses before another try, in seconds. After the last one the push is given up; the request
/// waits in the app as ever.
const PAUSES_S: [i64; 6] = [2, 10, 30, 120, 600, 1800];
/// Apple asks for this pause after an error on its side.
const SLOW_S: i64 = 15 * 60;
/// How many pushes may be under way at once.
const AT_ONCE: usize = 16;
/// Apple's tokens have 64 characters today, and it says not to count on that.
const MAX_TOKEN: usize = 512;
const MAX_TOPIC: usize = 155;

// Registration

#[derive(Debug, Deserialize)]
struct Target {
    kind: String,
    token: String,
    topic: String,
    environment: Environment,
}

impl Target {
    /// The token gets into an address and the topic into a header, so nothing else may be in them.
    fn check(&self) -> ApiResult<()> {
        if self.kind != "apns" {
            return Err(ApiError::invalid("`kind` is `apns`"));
        }
        let is_hex = self.token.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_hex || !(2..=MAX_TOKEN).contains(&self.token.len()) {
            return Err(ApiError::invalid("`token` is the device token in hex"));
        }
        let is_name = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
        if !self.topic.bytes().all(is_name) || !(1..=MAX_TOPIC).contains(&self.topic.len()) {
            return Err(ApiError::invalid("`topic` is the app's bundle id"));
        }
        Ok(())
    }
}

fn unavailable(message: impl Into<String>) -> ApiError {
    ApiError::new(501, "push_unavailable", message)
}

fn sender(hub: &Hub) -> ApiResult<&Apns> {
    hub.apns
        .as_ref()
        .ok_or_else(|| unavailable("this hub has no push key"))
}

/// `PUT /v1/devices/self/push`: replaces the device's one push target.
///
/// # Errors
///
/// An authentication error, `invalid`, or `push_unavailable` when this hub cannot push to it.
pub async fn register(State(hub): State<Shared>, call: Call) -> ApiResult<StatusCode> {
    let me = client(&hub, &call)?;
    let apns = sender(&hub)?;
    let mut target: Target = call.json()?;
    target.check()?;
    target.token.make_ascii_lowercase();
    if !apns.serves(target.environment) {
        let name = target.environment.name();
        return Err(unavailable(format!("this hub has no push key for {name}")));
    }
    hub.write(|tx| keep(tx, &me.id, &target))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/devices/self/push`.
///
/// # Errors
///
/// An authentication error, or `push_unavailable` on a hub without a key.
pub async fn unregister(State(hub): State<Shared>, call: Call) -> ApiResult<StatusCode> {
    let me = client(&hub, &call)?;
    sender(&hub)?;
    hub.write(|tx| forget(tx, &me.id))?;
    Ok(StatusCode::NO_CONTENT)
}

fn keep(tx: &Tx<'_>, device: &str, target: &Target) -> ApiResult<()> {
    let environment = target.environment.name();
    let held: Option<(bool, i64, Option<String>)> = tx
        .conn
        .query_row(
            "SELECT token = ?2 AND topic = ?3 AND environment = ?4, since, refused
             FROM push_targets WHERE device = ?1",
            params![device, target.token, target.topic, environment],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match &held {
        // An app registers at every connection.
        Some((true, _, None)) => return Ok(()),
        // Taking it again would tell the app that pushes come. Tomorrow the owner may have
        // repaired what Apple did not like.
        Some((true, since, Some(why))) if tx.now - since < DAY_MS => {
            return Err(unavailable(format!(
                "Apple refused this registration: {why}"
            )));
        }
        _ => {}
    }
    // The same app, paired again as another device: one phone gets one push.
    let before: Vec<String> = tx
        .conn
        .prepare("SELECT device FROM push_targets WHERE token = ?1 AND device != ?2")?
        .query_map([&target.token, device], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for other in before {
        forget(tx, &other)?;
    }
    if !matches!(held, Some((_, _, None))) {
        // The app that registers is open and shows what waits already.
        tx.conn.execute(
            "INSERT OR REPLACE INTO pushes (request, device, state, tries, next_at)
             SELECT id, ?1, 'done', 0, 0 FROM requests WHERE state IN ('pending', 'submitted')",
            [device],
        )?;
    }
    tx.conn.execute(
        "INSERT OR REPLACE INTO push_targets (device, token, topic, environment, since, refused)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
        params![device, target.token, target.topic, environment, tx.now],
    )?;
    Ok(())
}

fn forget(tx: &Tx<'_>, device: &str) -> ApiResult<()> {
    tx.conn
        .execute("DELETE FROM push_targets WHERE device = ?1", [device])?;
    tx.conn
        .execute("DELETE FROM pushes WHERE device = ?1", [device])?;
    Ok(())
}

/// Drops the push targets of devices that were removed or left.
///
/// # Errors
///
/// A database error.
pub fn forget_gone(tx: &Tx<'_>) -> ApiResult<()> {
    for table in ["push_targets", "pushes"] {
        tx.conn.execute(
            &format!(
                "DELETE FROM {table} WHERE device NOT IN
                 (SELECT id FROM devices WHERE active AND NOT left_self)"
            ),
            [],
        )?;
    }
    Ok(())
}

// Sending

/// One push that is due.
#[derive(Debug)]
struct Job {
    request: String,
    device: String,
    is_alert: bool,
    tries: i64,
    token: String,
    topic: String,
    environment: Environment,
    seq: i64,
    state: String,
    expires_at: i64,
}

impl Job {
    fn name(&self) -> (String, String) {
        (self.request.clone(), self.device.clone())
    }

    /// The fixed text and the id, and nothing about the request (contract 5.3).
    fn payload(&self) -> Value {
        let mut about = json!({ "v": 1, "topic": "request", "id": self.request, "seq": self.seq });
        if self.is_alert {
            return json!({
                "aps": { "alert": { "title": "cylinder", "body": "A request is waiting" },
                         "mutable-content": 1, "sound": "default",
                         "thread-id": "cylinder-requests", "category": "cylinder.request" },
                "cy": about,
            });
        }
        about["state"] = json!(self.state);
        json!({ "aps": { "content-available": 1 }, "cy": about })
    }

    async fn send(self, hub: Shared) -> (Self, Outcome) {
        let payload = self.payload();
        let push = Push {
            token: &self.token,
            topic: &self.topic,
            environment: self.environment,
            is_alert: self.is_alert,
            collapse_id: &self.request,
            // Apple keeps one push per app for a device that is away. The word that a request is
            // over must not take the place of an alert about another one that still waits.
            expires_s: if self.is_alert {
                self.expires_at / 1000
            } else {
                0
            },
            payload: &payload,
        };
        let outcome = match &hub.apns {
            Some(apns) => apns.send(&push, hub.now()).await,
            None => Outcome::KeyRefused("no key"),
        };
        (self, outcome)
    }
}

/// Sends what is due, for as long as the hub runs.
pub async fn run(hub: Shared) {
    let mut changes = hub.subscribe();
    let mut under_way = JoinSet::new();
    let mut busy = HashSet::new();
    // After a restart Apple gets another chance: the key may be a new one.
    if let Err(e) = hub.write(|tx| {
        tx.conn.execute(
            "UPDATE push_targets SET refused = NULL WHERE refused IS NOT NULL",
            [],
        )?;
        Ok(())
    }) {
        eprintln!("cy-hub: push: {e}");
    }
    loop {
        changes.borrow_and_update();
        let (jobs, next) = hub
            .write(|tx| {
                if let Some(roster) = hub.maybe_roster() {
                    plan(tx, &roster)?;
                }
                due(tx, &busy)
            })
            .unwrap_or_default();
        for job in jobs {
            busy.insert(job.name());
            under_way.spawn(job.send(hub.clone()));
        }
        let pause = next.map_or(60_000, |at| at - hub.now()).clamp(50, 60_000);
        let pause = Duration::from_millis(u64::try_from(pause).unwrap_or(1000));
        tokio::select! {
            _ = changes.changed() => {}
            Some(ended) = under_way.join_next() => match ended {
                Ok((job, outcome)) => {
                    busy.remove(&job.name());
                    // Without this the push would go out again, so it stays marked as busy.
                    if let Err(e) = hub.write(|tx| settle(tx, &job, &outcome)) {
                        eprintln!("cy-hub: push: {e}");
                        busy.insert(job.name());
                    }
                }
                Err(e) => eprintln!("cy-hub: push: {e}"),
            },
            () = tokio::time::sleep(pause) => {}
        }
    }
}

/// Brings `pushes` in step with the requests, the targets and what the roster lets devices decide.
fn plan(tx: &Tx<'_>, roster: &Roster) -> ApiResult<()> {
    let new: Vec<(String, String, String)> = tx
        .conn
        .prepare_cached(
            "SELECT r.id, r.tier, t.device FROM requests r JOIN push_targets t ON t.refused IS NULL
             WHERE r.state = 'pending' AND NOT EXISTS
                 (SELECT 1 FROM pushes p WHERE p.request = r.id AND p.device = t.device)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (request, tier, device) in new {
        let tier = serde_json::from_value(json!(tier)).ok();
        let may = tier.is_some_and(|t| roster.device(&device).is_some_and(|d| d.may_decide(t)));
        tx.conn
            .prepare_cached(
                "INSERT INTO pushes (request, device, state, tries, next_at)
                 VALUES (?1, ?2, ?3, 0, ?4)",
            )?
            .execute(params![
                request,
                device,
                if may { "alert" } else { "done" },
                tx.now
            ])?;
    }
    tx.conn
        .prepare_cached(
            "UPDATE pushes SET state = 'done' WHERE state = 'alert' AND request IN
             (SELECT id FROM requests WHERE state NOT IN ('pending', 'submitted'))",
        )?
        .execute([])?;
    // The device that decided it has taken its own notification away.
    tx.conn
        .prepare_cached(
            "UPDATE pushes SET tries = 0, next_at = ?1, state = CASE
                 WHEN device = (SELECT json_extract(resolution, '$.device') FROM requests
                                WHERE id = request) THEN 'done' ELSE 'over' END
             WHERE state = 'shown' AND request IN
             (SELECT id FROM requests WHERE state NOT IN ('pending', 'submitted'))",
        )?
        .execute([tx.now])?;
    Ok(())
}

/// The pushes to send now, and when to look again.
fn due(tx: &Tx<'_>, busy: &HashSet<(String, String)>) -> ApiResult<(Vec<Job>, Option<i64>)> {
    let mut jobs = Vec::new();
    let mut statement = tx.conn.prepare_cached(
        "SELECT p.request, p.device, p.state = 'alert', p.tries, t.token, t.topic, t.environment,
                r.seq, r.state, r.expires_at, p.next_at
         FROM pushes p JOIN push_targets t ON t.device = p.device
         JOIN requests r ON r.id = p.request
         WHERE t.refused IS NULL
             AND (p.state = 'over' OR (p.state = 'alert' AND r.state = 'pending'))
         ORDER BY p.next_at",
    )?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let next_at: i64 = r.get(10)?;
        if next_at > tx.now {
            return Ok((jobs, Some(next_at)));
        }
        let job = Job {
            request: r.get(0)?,
            device: r.get(1)?,
            is_alert: r.get(2)?,
            tries: r.get(3)?,
            token: r.get(4)?,
            topic: r.get(5)?,
            environment: serde_json::from_value(json!(r.get::<_, String>(6)?))?,
            seq: r.get(7)?,
            state: r.get(8)?,
            expires_at: r.get(9)?,
        };
        if busy.contains(&job.name()) {
            continue;
        }
        // The end of one that is under way looks again.
        if busy.len() + jobs.len() >= AT_ONCE {
            break;
        }
        jobs.push(job);
    }
    Ok((jobs, None))
}

/// Records what became of a push.
fn settle(tx: &Tx<'_>, job: &Job, outcome: &Outcome) -> ApiResult<()> {
    // The request may have ended meanwhile: `plan` made that `done`, and an alert that Apple took
    // still has to be taken away.
    let set = |state: &str| {
        tx.conn.execute(
            "UPDATE pushes SET state = ?3 WHERE request = ?1 AND device = ?2",
            [job.request.as_str(), job.device.as_str(), state],
        )
    };
    match outcome {
        Outcome::Sent => {
            set(if job.is_alert { "shown" } else { "done" })?;
        }
        Outcome::KeyRefused(_) | Outcome::Refused(_) => {
            set("done")?;
        }
        Outcome::Later { is_slow, .. } => {
            let pause = usize::try_from(job.tries)
                .ok()
                .and_then(|n| PAUSES_S.get(n));
            let Some(pause) = pause else {
                set("done")?;
                return Ok(());
            };
            let pause = if *is_slow { SLOW_S.max(*pause) } else { *pause };
            tx.conn.execute(
                "UPDATE pushes SET tries = tries + 1, next_at = ?3
                 WHERE request = ?1 AND device = ?2 AND state IN ('alert', 'over')",
                params![job.request, job.device, tx.now + pause * 1000],
            )?;
        }
        // Only the registration that was used: the app may have sent a new one since.
        Outcome::Gone(at) => {
            let is_same = tx.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM push_targets
                 WHERE device = ?1 AND token = ?2 AND (?3 IS NULL OR since <= ?3))",
                params![job.device, job.token, at],
                |r| r.get(0),
            )?;
            if is_same {
                forget(tx, &job.device)?;
            } else {
                set("done")?;
            }
        }
        Outcome::WrongTarget(why) => {
            set("done")?;
            let changed = tx.conn.execute(
                "UPDATE push_targets SET refused = ?3, since = ?4 WHERE device = ?1 AND token = ?2",
                params![job.device, job.token, why, tx.now],
            )?;
            if changed > 0 {
                tx.conn
                    .execute("DELETE FROM pushes WHERE device = ?1", [&job.device])?;
            }
        }
    }
    Ok(())
}
