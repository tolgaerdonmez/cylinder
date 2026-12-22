//! The event stream and the summary.
mod common;

use std::time::{Duration, Instant};

use common::{World, grant};
use cylinder_hub::serve::{Clock, Options, start};
use serde_json::{Value, json};

/// Reads the stream until `count` events arrived after the ping that opens it.
async fn read(world: &World, since: Option<i64>, count: usize) -> Vec<Value> {
    let mut headers = world.headers(&world.phone, "GET", "/v1/events", b"", None);
    if let Some(since) = since {
        headers.push(("Last-Event-ID", since.to_string()));
    }
    let mut response = world
        .api
        .open("GET", "/v1/events", &headers, vec![])
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let mut text = String::new();
    let mut out = Vec::new();
    let mut first = true;
    while first || out.len() < count {
        let chunk = tokio::time::timeout(Duration::from_secs(10), response.chunk())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        text.push_str(std::str::from_utf8(&chunk).unwrap());
        while let Some((event, rest)) = text.split_once("\n\n") {
            let field = |name: &str| {
                event
                    .lines()
                    .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
                    .map(str::to_owned)
            };
            let mut data: Value = serde_json::from_str(&field("data").unwrap()).unwrap();
            data["event"] = json!(field("event"));
            if data["event"] == "change" {
                assert_eq!(field("id").unwrap(), data["seq"].to_string());
            }
            if first {
                assert_eq!(data["event"], "ping", "the stream opens with a ping");
                first = false;
            } else {
                out.push(data);
            }
            text = rest.to_owned();
        }
    }
    out
}

fn numbers(events: &[Value]) -> Vec<i64> {
    events.iter().map(|e| e["seq"].as_i64().unwrap()).collect()
}

#[tokio::test]
async fn a_stream_opens_with_a_ping() {
    let world = World::new().await;
    let started = Instant::now();
    let seq = world.get("/v1/summary").await["seq"].as_i64().unwrap();
    // Nothing to resume, something to resume, and a reset: the ping comes first each time.
    for (since, count) in [(None, 0), (Some(seq - 1), 1), (Some(1), 1)] {
        read(&world, since, count).await;
    }
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn resume_has_no_gap_and_no_repeat() {
    let world = World::new().await;
    let start = world.get("/v1/summary").await["seq"].as_i64().unwrap();
    let live = async {
        let events = read(&world, None, 2).await;
        assert_eq!(events[1]["topic"], "request");
        assert_eq!(
            (&events[1]["box"], &events[1]["state"]),
            (&json!("devbox"), &json!("pending"))
        );
        events
    };
    let make = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        world.asked("devbox", "word").await;
    };
    let (seen, ()) = tokio::join!(live, make);
    let last = numbers(&seen)[1];
    for _ in 0..3 {
        world.asked("devbox", "word").await;
    }
    let rest = read(&world, Some(last), 3).await;
    let all = read(&world, Some(start), 5).await;
    let joined: Vec<i64> = numbers(&seen).into_iter().chain(numbers(&rest)).collect();
    assert_eq!(numbers(&all), joined);
    assert!(joined.windows(2).all(|w| w[0] < w[1]));

    // A number from another database: reload.
    let foreign = read(&world, Some(last + 1000), 1).await;
    assert_eq!(foreign[0]["event"], "reset");
}

#[tokio::test]
async fn a_new_database_asks_an_old_client_to_reload() {
    let world = World::new().await;
    let start = world.now();
    for old in [0, 900, start - common::DAY] {
        let events = read(&world, Some(old), 1).await;
        assert_eq!(events[0]["event"], "reset", "{old}");
    }
    let seq = world.get("/v1/summary").await["seq"].as_i64().unwrap();
    assert!((seq - start).abs() < common::HOUR && seq < 1 << 48);
}

#[tokio::test]
async fn events_older_than_a_week_ask_for_a_reload() {
    let world = World::new().await;
    let first = world.get("/v1/summary").await["seq"].as_i64().unwrap() - 1;
    let World {
        hub, dir, phone, ..
    } = world;
    drop(hub);
    let world = World::bare(dir, |o| {
        o.clock = Clock::new(|| common::real_now() + 8 * common::DAY);
    })
    .await;
    world.advance(8 * common::DAY);
    assert_eq!(phone.id(), world.phone.id());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let reset = read(&world, Some(first), 1).await;
    assert_eq!(reset[0]["event"], "reset");
}

#[tokio::test]
async fn a_stream_ends_when_its_device_is_removed() {
    let world = World::new().await;
    let headers = world.headers(&world.phone, "GET", "/v1/events", b"", None);
    let mut stream = world
        .api
        .open("GET", "/v1/events", &headers, vec![])
        .await
        .unwrap();
    let mut roster = world.first_roster(2);
    roster.devices.remove(0);
    world.publish(&roster).await.ok().unwrap();
    let end = async { while stream.chunk().await.unwrap().is_some() {} };
    tokio::time::timeout(Duration::from_secs(5), end)
        .await
        .unwrap();
}

#[tokio::test]
async fn summary_counts_and_waits() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    world.asked("mac", "word").await;
    world
        .sync("mac", |b| {
            b.grants.push(grant("g_1", "auto", "active", "a"));
        })
        .await;
    let summary = world.get("/v1/summary").await;
    assert_eq!(summary["pending"], 2);
    assert_eq!(
        summary["pending_by_tier"],
        json!({ "word": 1, "strong": 1 })
    );
    assert_eq!(
        summary["active_grants"],
        json!({ "auto": 1, "word": 0, "strong": 0 })
    );
    assert_eq!(summary["next_expiry_at"], request.expires_at);
    assert_eq!(summary["roster_version"], 1);

    let seq = summary["seq"].as_i64().unwrap();
    let started = Instant::now();
    let target = format!("/v1/summary?since={seq}&wait=20");
    let waiting = world.get(&target);
    let change = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        world.asked("mac", "word").await;
    };
    let (woken, ()) = tokio::join!(waiting, change);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(woken["seq"].as_i64().unwrap() > seq);
    let seq = woken["seq"].as_i64().unwrap();
    let same = world.get(&format!("/v1/summary?since={seq}&wait=1")).await;
    assert_eq!(same["seq"], seq);
}

#[tokio::test]
async fn starting_twice_keeps_the_counter() {
    let world = World::new().await;
    world.asked("devbox", "word").await;
    let seq = world.get("/v1/summary").await["seq"].clone();
    let World { hub, dir, .. } = world;
    drop(hub);
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let again = hub.hub.store_seq().unwrap();
    assert_eq!(json!(again), seq);
}
