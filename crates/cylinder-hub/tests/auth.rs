//! Who may call.
mod common;

use common::{Keys, World, code};
use cylinder_approval::Verb;

#[tokio::test]
async fn a_removed_device_is_revoked() {
    let world = World::new().await;
    let request = world.asked("devbox", "word").await;
    let submitted = world.decide(&world.tablet, &request, Verb::Approve).await;
    assert_eq!(submitted.body["state"], "submitted");

    let mut roster = world.first_roster(2);
    roster.devices.pop();
    world.publish(&roster).await.ok().unwrap();
    let refused = world
        .call(&world.tablet, "GET", "/v1/requests", vec![])
        .await;
    assert_eq!((refused.status, code(&refused)), (403, "device_revoked"));
    // Its decision is not passed on any more, and the request can be decided again.
    let answer = world.sync("devbox", |_| {}).await;
    assert_eq!(answer["decisions"].as_array().unwrap().len(), 0);
    let list = world.get("/v1/requests").await;
    assert_eq!(list["requests"][0]["state"], "pending");

    let stranger = Keys::new(40);
    let refused = world.call(&stranger, "GET", "/v1/requests", vec![]).await;
    assert_eq!((refused.status, code(&refused)), (401, "unauthenticated"));
    let none = world
        .api
        .call("GET", "/v1/requests", &[], vec![])
        .await
        .unwrap();
    assert_eq!((none.status, code(&none)), (401, "unauthenticated"));
}

#[tokio::test]
async fn a_device_can_leave() {
    let world = World::new().await;
    let left = world
        .call(&world.tablet, "DELETE", "/v1/devices/self", vec![])
        .await;
    assert_eq!(left.status, 204);
    let refused = world
        .call(&world.tablet, "GET", "/v1/devices", vec![])
        .await;
    assert_eq!(code(&refused), "device_revoked");
    let devices = world.get("/v1/devices").await;
    assert_eq!(devices["devices"].as_array().unwrap().len(), 1);
    assert_eq!(devices["devices"][0]["self"], true);
}

#[tokio::test]
async fn a_nonce_works_once() {
    let world = World::new().await;
    let send = |headers: Vec<(&'static str, String)>, target: &'static str| {
        let api = world.api.clone();
        async move { api.call("GET", target, &headers, vec![]).await.unwrap() }
    };
    let headers = world.headers(&world.phone, "GET", "/v1/grants", b"", None);
    assert_eq!(send(headers.clone(), "/v1/grants").await.status, 200);
    let again = send(headers.clone(), "/v1/grants").await;
    assert_eq!((again.status, code(&again)), (401, "replayed"));
    let other = send(headers, "/v1/devices").await;
    assert_eq!(code(&other), "bad_signature");

    // The summary may be repeated until the time it names, any other call may not.
    let until = Some(world.now() + 30 * 60_000);
    let summary = world.headers(&world.phone, "GET", "/v1/summary", b"", until);
    let grants = world.headers(&world.phone, "GET", "/v1/grants", b"", until);
    for _ in 0..2 {
        assert_eq!(send(summary.clone(), "/v1/summary").await.status, 200);
    }
    assert_eq!(send(grants.clone(), "/v1/grants").await.status, 200);
    assert_eq!(code(&send(grants, "/v1/grants").await), "replayed");
    world.advance(20 * 60_000);
    assert_eq!(send(summary.clone(), "/v1/summary").await.status, 200);
    world.advance(11 * 60_000);
    assert_eq!(code(&send(summary, "/v1/summary").await), "clock_skew");
}

#[tokio::test]
async fn a_large_body_is_refused() {
    let world = World::new().await;
    let refused = world
        .call(&world.phone, "POST", "/v1/commands", vec![b'x'; 70_000])
        .await;
    assert_eq!((refused.status, code(&refused)), (400, "invalid"));
}
