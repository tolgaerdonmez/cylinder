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
            b.grants.push(json!({ "id": "g_broken" }));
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
