//! The grants view.
mod common;

use common::{World, grant};
use serde_json::json;

#[tokio::test]
async fn sorted_by_tier_with_counts() {
    let world = World::new().await;
    world
        .sync("mac", |b| {
            b.grants.push(grant("g_1", "word", "active", "a"));
            b.grants.push(grant("g_2", "auto", "active", "b"));
            b.grants.push(grant("g_3", "strong", "ended", "c"));
        })
        .await;
    world
        .sync("devbox", |b| {
            let mut child = grant("g_1", "strong", "active", "d");
            child["parent_grant"] = json!("g_0");
            b.grants.push(child);
        })
        .await;
    let ids = |list: &serde_json::Value| -> Vec<String> {
        let of = |g: &serde_json::Value| {
            format!(
                "{}/{}",
                g["box"].as_str().unwrap(),
                g["id"].as_str().unwrap()
            )
        };
        list["grants"].as_array().unwrap().iter().map(of).collect()
    };
    let list = world.get("/v1/grants").await;
    assert_eq!(ids(&list), ["devbox/g_1", "mac/g_1", "mac/g_2"]);
    assert_eq!(list["counts"], json!({ "auto": 1, "word": 1, "strong": 1 }));
    assert!(list["grants"][1]["explanation"].is_null());
    assert!(list["grants"][1]["reported_at"].is_i64());
    let all = world.get("/v1/grants?state=all&box=mac").await;
    assert_eq!(ids(&all), ["mac/g_3", "mac/g_1", "mac/g_2"]);

    // Pages keep the order across tiers.
    let mut seen = Vec::new();
    let mut target = "/v1/grants?limit=1".to_owned();
    loop {
        let page = world.get(&target).await;
        seen.extend(ids(&page));
        let Some(next) = page["next_before"].as_i64() else {
            break;
        };
        target = format!("/v1/grants?limit=1&before={next}");
    }
    assert_eq!(seen, ids(&list));
}

#[tokio::test]
async fn a_bad_snapshot_is_named_and_changes_nothing() {
    let world = World::new().await;
    let good = grant("g_1", "strong", "active", "a");
    world.sync("mac", |b| b.grants.push(good.clone())).await;
    let before = world.get("/v1/grants").await["grants"][0].clone();

    let with = |path: &str, value: serde_json::Value| {
        let mut bad = good.clone();
        *bad.pointer_mut(path).unwrap() = value;
        bad
    };
    let mut bad = vec![
        with("/state", json!("running")),
        with("/tier", json!("maybe")),
        with("/requester", json!({ "role": "job" })),
        with("/repos", json!([1])),
        with("/created_at", json!("today")),
        with("/explanation", json!({ "what": "no why" })),
        with("/job", json!(7)),
        with("/capabilities/0/labels", json!(null)),
        with("/capabilities/0", json!("github:acme/app#contents=read")),
    ];
    for field in [
        "title",
        "summary",
        "mode",
        "requester",
        "repos",
        "capabilities",
        "created_at",
    ] {
        let mut less = good.clone();
        less.as_object_mut().unwrap().remove(field);
        bad.push(less);
    }
    for field in [
        "capability",
        "verdict",
        "labels",
        "access",
        "severity",
        "text",
    ] {
        let mut less = good.clone();
        less["capabilities"][0]
            .as_object_mut()
            .unwrap()
            .remove(field);
        bad.push(less);
    }
    let count = bad.len();
    let fine = grant("g_2", "deny", "denied", "b");
    let answer = world
        .sync("mac", |b| {
            b.grants = bad;
            b.grants.push(json!("no object"));
            b.grants.push(json!({ "id": "a/b" }));
            b.grants.push(fine);
        })
        .await;
    let refused = answer["refused"].as_array().unwrap();
    assert_eq!(refused.len(), count + 2, "{refused:#?}");
    for r in &refused[..count] {
        assert_eq!(
            (&r["grant"], &r["code"]),
            (&json!("g_1"), &json!("invalid"))
        );
        assert!(r["request"].is_null() && r["retry_after_ms"].is_null());
    }
    assert!(refused[count]["grant"].is_null());

    // What was stored before is untouched, and the good one of the same call is there.
    let all = world.get("/v1/grants?state=all").await;
    let rows = all["grants"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], before);
    assert_eq!(rows[1]["id"], "g_2");
    // Fields that may be null are there even when the box left them out.
    for field in [
        "profile",
        "harness",
        "issued_at",
        "max_expires_at",
        "max_ttl_ms",
        "device",
    ] {
        assert!(before.get(field).is_some(), "{field}");
    }
    assert_eq!(before["children"], json!([]));
}
