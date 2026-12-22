//! What boxes hand in.
mod common;

use std::time::{Duration, Instant};

use common::{World, box_key, code, wait};
use cylinder_approval::Verb;
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::sync::SyncScope;
use serde_json::json;

#[tokio::test]
async fn a_request_is_listed_and_announced() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    let list = world.get("/v1/requests?include=signed").await;
    let row = &list["requests"][0];
    assert_eq!(row["id"], request.id.as_str());
    assert_eq!(row["signed"], json!(request.signed()));
    assert_eq!(
        (&row["state"], &row["severity"]),
        (&json!("pending"), &json!("high"))
    );
    assert_eq!(row["decidable"], true);
    assert!(row["requester"].get("observed").is_none());
    let tablet = world
        .call(&world.tablet, "GET", "/v1/requests", vec![])
        .await;
    assert_eq!(tablet.body["requests"][0]["decidable"], false);
    assert!(tablet.body["requests"][0].get("signed").is_none());

    let before = world.get("/v1/summary").await["seq"].clone();
    world
        .sync("devbox", |b| b.requests.push(request.signed().clone()))
        .await;
    assert_eq!(
        world.get("/v1/summary").await["seq"],
        before,
        "twice is once"
    );
}

#[tokio::test]
async fn an_unknown_box_is_refused() {
    let world = World::new().await;
    let request = world.request("devbox", "word", common::HOUR);
    let mut body = world.body("devbox");
    body.requests.push(request.signed().clone());
    let refused = world.send_as(&body, &ed25519_from_seed(&[9; 32])).await;
    assert_eq!((refused.status, code(&refused)), (401, "unauthenticated"));
    // A box on the roster may not speak for another one.
    let refused = world.send_as(&body, &box_key("mac")).await;
    assert_eq!(refused.status, 401);
    let list = world.get("/v1/requests?state=all").await;
    assert_eq!(list["requests"], json!([]));

    let answer = world.send(&body).await;
    assert_eq!(answer.status, 200);
    assert_eq!(code(&world.send(&body).await), "replayed");
    // Nor hand in another box's request.
    let other = world.request("devbox", "word", common::HOUR);
    let answer = world
        .sync("mac", |b| b.requests.push(other.signed().clone()))
        .await;
    assert_eq!(answer["refused"][0]["request"], other.id.as_str());
    assert_eq!(answer["acked"]["requests"], json!([]));
}

#[tokio::test]
async fn a_waiting_sync_returns_on_a_decision() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    let started = Instant::now();
    let waiting = world.sync("devbox", |b| b.wait = Some(wait(&request.id, 20)));
    let deciding = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        world.decide(&world.phone, &request, Verb::Approve).await
    };
    let (answer, decided) = tokio::join!(waiting, deciding);
    assert_eq!(decided.body["state"], "submitted");
    assert_eq!(answer["decisions"][0]["request"], request.id.as_str());
    let took = started.elapsed();
    assert!(took > Duration::from_millis(250) && took < Duration::from_secs(5));

    let other = world.asked("devbox", "strong").await;
    let started = Instant::now();
    let answer = world
        .sync("devbox", |b| b.wait = Some(wait(&other.id, 1)))
        .await;
    assert!(started.elapsed() >= Duration::from_millis(950));
    assert_eq!(
        answer["roster"]["key"],
        json!(world.hub.hub.roster().unwrap().owner_key)
    );
}

#[tokio::test]
async fn the_51st_request_is_refused() {
    let world = World::new().await;
    let requests: Vec<_> = (0..51)
        .map(|_| world.request("devbox", "word", common::HOUR))
        .collect();
    let answer = world
        .sync("devbox", |b| {
            b.requests = requests.iter().map(|r| r.signed().clone()).collect();
        })
        .await;
    assert_eq!(answer["acked"]["requests"].as_array().unwrap().len(), 50);
    assert_eq!(answer["refused"][0]["code"], "rate_limited");
    assert_eq!(answer["refused"][0]["request"], requests[50].id.as_str());
    let first = world.get("/v1/requests?limit=30").await;
    let next = first["next_before"].as_i64().unwrap();
    let second = world
        .get(&format!("/v1/requests?limit=30&before={next}"))
        .await;
    assert_eq!(second["requests"].as_array().unwrap().len(), 20);
    assert!(second["next_before"].is_null());
    world.asked("mac", "word").await;
}

#[tokio::test]
async fn a_scoped_sync_gets_only_its_own_decision() {
    let world = World::new().await;
    let own = world.asked("devbox", "strong").await;
    let other = world.asked("devbox", "strong").await;
    for request in [&own, &other] {
        let answer = world.decide(&world.phone, request, Verb::Approve).await;
        assert_eq!(answer.body["state"], "submitted");
    }
    world
        .sync("devbox", |b| {
            b.grants.push(common::grant("g_1", "auto", "active", "a"));
        })
        .await;
    let (_, command, _) = world.end("devbox", "g_1").await;

    let named = json!([own.id]);
    let ids = |answer: &serde_json::Value| -> serde_json::Value {
        let list = answer["decisions"].as_array().unwrap();
        list.iter().map(|d| d["request"].clone()).collect()
    };
    let waiting = world
        .sync("devbox", |b| {
            b.scope = Some(SyncScope::Requests);
            b.wait = Some(wait(&own.id, 5));
        })
        .await;
    let handed = world
        .sync("devbox", |b| {
            b.scope = Some(SyncScope::Requests);
            b.requests.push(own.signed().clone());
        })
        .await;
    for answer in [&waiting, &handed] {
        assert_eq!(ids(answer), named);
        assert_eq!(answer["commands"], json!([]));
        assert!(answer["roster"].is_object());
        assert!(!answer.to_string().contains(&other.id));
    }
    let nothing = world
        .sync("devbox", |b| b.scope = Some(SyncScope::Requests))
        .await;
    assert_eq!(ids(&nothing), json!([]));

    let full = world.sync("devbox", |_| {}).await;
    assert_eq!(ids(&full), json!([own.id, other.id]));
    assert_eq!(full["commands"], json!([command]));
}
