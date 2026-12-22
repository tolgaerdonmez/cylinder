//! Live updates: the event stream and the long poll on the count.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::sse::{Event, Sse};
use futures::Stream;
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::auth::{Call, client, still_paired};
use crate::error::{ApiError, ApiResult};
use crate::serve::{MAX_WAIT_S, Shared};
use crate::store::{self, sweep};

const PING: Duration = Duration::from_secs(20);
const BATCH: i64 = 200;

fn summary_of(conn: &Connection, now: i64) -> ApiResult<Value> {
    let mut tiers = json!({ "word": 0, "strong": 0 });
    let mut pending = 0;
    let mut next: Option<i64> = None;
    let mut rows = conn.prepare_cached(
        "SELECT tier, COUNT(*), MIN(expires_at) FROM requests WHERE state = 'pending'
         GROUP BY tier",
    )?;
    for row in rows.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (tier, n, at) = row?;
        tiers[tier] = json!(n);
        pending += n;
        next = Some(next.map_or(at, |x| x.min(at)));
    }
    Ok(json!({
        "seq": store::seq(conn)?, "pending": pending, "next_expiry_at": next,
        "pending_by_tier": tiers, "active_grants": crate::grants::counts(conn, None)?,
        "roster_version": crate::auth::roster_version(conn)?, "time_ms": now,
    }))
}

/// `GET /v1/summary`.
///
/// # Errors
///
/// An authentication error or a bad parameter.
pub async fn summary(State(hub): State<Shared>, call: Call) -> ApiResult<Json<Value>> {
    client(&hub, &call)?;
    let since = call.number("since")?;
    let wait = call.number("wait")?.unwrap_or(0).clamp(0, MAX_WAIT_S);
    if let (Some(since), true) = (since, wait > 0) {
        hub.wait(wait, || {
            let seq = hub.store.read(store::seq)?;
            // A client ahead of the counter knew an older database: answer at once.
            Ok((seq != since).then_some(()))
        })
        .await?;
    }
    let now = hub.now();
    hub.write(sweep)?;
    Ok(Json(hub.store.read(|conn| summary_of(conn, now))?))
}

struct Feed {
    hub: Shared,
    device: String,
    last: i64,
    changes: watch::Receiver<i64>,
    ping: Instant,
    reset: bool,
    queue: std::collections::VecDeque<Event>,
}

/// `GET /v1/events`.
///
/// # Errors
///
/// An authentication error or a `Last-Event-ID` that is not a number.
pub async fn stream(
    State(hub): State<Shared>,
    call: Call,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let device = client(&hub, &call)?.id;
    let changes = hub.subscribe();
    let (seq, floor) = hub.store.read(|conn| {
        let floor = store::meta(conn, "events_floor")?
            .and_then(|f| f.parse::<i64>().ok())
            .unwrap_or(0);
        Ok((store::seq(conn)?, floor))
    })?;
    let resume = call
        .header("last-event-id")
        .filter(|v| !v.is_empty())
        .map(|v| {
            v.parse::<i64>()
                .map_err(|_| ApiError::invalid("`Last-Event-ID` is a number"))
        })
        .transpose()?;
    let reset = resume.is_some_and(|id| id < floor || id > seq);
    let feed = Feed {
        last: resume.filter(|_| !reset).unwrap_or(seq),
        // Due at once: some clients report a stream as open only at its first byte.
        ping: Instant::now(),
        queue: std::collections::VecDeque::new(),
        hub,
        device,
        changes,
        reset,
    };
    Ok(Sse::new(futures::stream::unfold(feed, next)))
}

async fn next(mut feed: Feed) -> Option<(Result<Event, Infallible>, Feed)> {
    if feed.ping <= Instant::now() {
        feed.ping = Instant::now() + PING;
        return Some((Ok(ping(&feed)), feed));
    }
    if std::mem::take(&mut feed.reset) {
        let event = Event::default()
            .id(feed.last.to_string())
            .event("reset")
            .data(json!({ "seq": feed.last }).to_string());
        return Some((Ok(event), feed));
    }
    loop {
        if let Some(event) = feed.queue.pop_front() {
            return Some((Ok(event), feed));
        }
        feed.changes.borrow_and_update();
        let (last, events) = feed
            .hub
            .store
            .read(|conn| {
                if !still_paired(conn, &feed.device)? {
                    return Err(ApiError::revoked());
                }
                after(conn, feed.last)
            })
            .ok()?;
        if !events.is_empty() {
            feed.last = last;
            feed.queue.extend(events);
            continue;
        }
        tokio::select! {
            changed = feed.changes.changed() => changed.ok()?,
            () = tokio::time::sleep_until(feed.ping) => {
                feed.ping = Instant::now() + PING;
                return Some((Ok(ping(&feed)), feed));
            }
        }
    }
}

fn ping(feed: &Feed) -> Event {
    Event::default()
        .event("ping")
        .data(json!({ "time_ms": feed.hub.now() }).to_string())
}

fn after(conn: &Connection, last: i64) -> ApiResult<(i64, Vec<Event>)> {
    let mut end = last;
    let mut out = Vec::new();
    let mut rows = conn.prepare_cached(
        "SELECT seq, topic, box, id, state FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2",
    )?;
    let mut rows = rows.query([last, BATCH])?;
    while let Some(r) = rows.next()? {
        end = r.get(0)?;
        let data = json!({
            "seq": end, "topic": r.get::<_, String>(1)?, "box": r.get::<_, Option<String>>(2)?,
            "id": r.get::<_, String>(3)?, "state": r.get::<_, String>(4)?,
        });
        out.push(
            Event::default()
                .id(end.to_string())
                .event("change")
                .data(data.to_string()),
        );
    }
    Ok((end, out))
}
