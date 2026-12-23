//! The grants view.
mod common;

use common::{Log, World, grant};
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

#[tokio::test]
async fn a_partial_grant_names_what_was_refused() {
    let world = World::new().await;
    let mut partial = grant("g_1", "strong", "active", "fix-123");
    let mut left_out = partial["capabilities"][0].clone();
    left_out["capability"] = json!("github:acme/lib#issues=write");
    partial["refused"] = json!([left_out]);
    partial["decided_at"] = json!(world.now());
    let old = grant("g_2", "word", "active", "fix-124");
    let mut broken = partial.clone();
    broken["refused"] = json!(["github:acme/lib#issues=write"]);
    let mut log = Log::default();
    let at = world.now();
    let many: Vec<String> = (0..6)
        .map(|i| format!("secret:acme/ops/agent/k{i}#read"))
        .collect();
    let records = [
        ("g_1", json!(["github:acme/lib#issues=write"]), json!("no issues")),
        ("g_2", json!(many), json!(null)),
    ]
    .map(|(id, refused, note)| {
        let data = json!({ "verdict": "strong", "decided_by": "owner-key", "refused": refused, "note": note });
        log.add(at, "grant.approved", id, &data)
    });
    let answer = world
        .sync("devbox", |b| {
            b.grants = vec![partial.clone(), old, broken];
            b.audit.records = records.to_vec();
        })
        .await;
    assert_eq!(answer["refused"].as_array().unwrap().len(), 1);

    let get = async |id: &str| world.get(&format!("/v1/grants/devbox/{id}")).await;
    let shown = get("g_1").await;
    assert_eq!(shown["refused"], partial["refused"]);
    assert_eq!(shown["decided_at"], partial["decided_at"]);
    // A box from before 1.11 does not say.
    let shown = get("g_2").await;
    for field in ["refused", "decided_at"] {
        assert_eq!(shown.get(field), Some(&json!(null)), "{field}");
    }

    let feed = world.get("/v1/activity?box=devbox").await;
    let details: Vec<&str> = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| {
            i["title"]
                .as_str()
                .is_some_and(|t| t.ends_with("approved in part"))
        })
        .map(|i| i["detail"].as_str().unwrap())
        .collect();
    assert_eq!(details.len(), 2, "{feed}");
    assert!(details.contains(&"refused github:acme/lib#issues=write; no issues"));
    assert!(
        details.iter().any(|d| d.ends_with("k3#read and 2 more")),
        "{details:?}"
    );
}

#[tokio::test]
async fn a_grant_reports_its_scope() {
    let world = World::new().await;
    let mut once = grant("g_1", "strong", "active", "fix-123");
    once["parent_grant"] = json!("g_0");
    once["scope"] = json!("once");
    once["command"] = json!(["git", "push", "origin", "fix"]);
    let mut job = grant("g_2", "strong", "active", "fix-123");
    job["parent_grant"] = json!("g_0");
    job["scope"] = json!("job");
    let mut log = Log::default();
    let at = world.now();
    let records = [("g_1", "once"), ("g_2", "job")].map(|(id, scope)| {
        let data = json!({ "verdict": "strong", "decided_by": "owner-key", "scope": scope });
        log.add(at, "grant.approved", id, &data)
    });
    let mut unknown = once.clone();
    unknown["scope"] = json!("week");
    let mut broken = once.clone();
    broken["command"] = json!(["git", "push\nrm"]);
    let answer = world
        .sync("devbox", |b| {
            b.grants = vec![once.clone(), job];
            b.grants.push(grant("g_0", "word", "active", "fix-123"));
            b.grants.extend([unknown, broken]);
            b.audit.records = records.to_vec();
        })
        .await;
    assert_eq!(answer["refused"].as_array().unwrap().len(), 2);

    let get = async |id: &str| world.get(&format!("/v1/grants/devbox/{id}")).await;
    let shown = get("g_1").await;
    assert_eq!(
        (&shown["scope"], &shown["command"]),
        (&once["scope"], &once["command"])
    );
    let shown = get("g_2").await;
    assert_eq!(shown["scope"], "job");
    assert_eq!(shown.get("command"), Some(&json!(null)));
    let parent = get("g_0").await;
    assert_eq!(parent.get("scope"), Some(&json!(null)));
    assert_eq!(parent["children"], json!(["g_1", "g_2"]));

    let feed = world.get("/v1/activity?box=devbox").await;
    let items = feed["items"].as_array().unwrap();
    for words in ["approved for one run", "approved until fix-123 ends"] {
        let of = |field: &str| {
            let has = |i: &&serde_json::Value| i[field].as_str().is_some_and(|t| t.contains(words));
            items.iter().filter(has).count()
        };
        // The title says it, and nothing says it twice.
        assert_eq!((of("title"), of("detail")), (1, 0), "{words}: {feed}");
    }
}

/// A box says `policy` and names the plugin beside it, which a hub from before 1.12 takes as well.
#[tokio::test]
async fn a_refusal_by_a_plugin_names_it() {
    let world = World::new().await;
    let mut refused = grant("g_1", "deny", "denied", "fix-123");
    refused["decided_by"] = json!("policy");
    refused["plugin"] = json!("office-hours");
    let mut by_rule = grant("g_2", "deny", "denied", "fix-124");
    by_rule["decided_by"] = json!("policy");
    let reason = "refused by plugin office-hours: \"no writes after 22:00\"";
    let data = json!({
        "verdict": "deny", "decided_by": "plugin", "plugin": "office-hours", "reason": reason,
    });
    let record = Log::default().add(world.now(), "grant.denied", "g_1", &data);
    let answer = world
        .sync("devbox", |b| {
            b.grants = vec![refused.clone(), by_rule];
            b.audit.records.push(record);
        })
        .await;
    assert_eq!(answer["refused"], json!([]));
    let shown = world.get("/v1/grants/devbox/g_1").await;
    assert_eq!(shown["decided_by"], "plugin");
    assert_eq!(shown["plugin"], "office-hours");
    let shown = world.get("/v1/grants/devbox/g_2").await;
    assert_eq!(shown["decided_by"], "policy");
    assert_eq!(shown.get("plugin"), Some(&json!(null)));

    let feed = world.get("/v1/activity?box=devbox").await;
    let item = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["grant"] == "g_1")
        .unwrap();
    assert_eq!(item["decided_by"], "plugin");
    assert_eq!(item["level"], "notable");
    assert_eq!(item["detail"], reason);
}

/// The apps learn whose words a capability has, and see when a run got something.
#[tokio::test]
async fn a_capability_of_a_plugin_stays_marked() {
    let world = World::new().await;
    let text = "Plugin tailscale: Join your tailnet as a device with the tag agent-ci";
    let mut held = grant("g_1", "strong", "active", "fix-123");
    held["capabilities"] = json!([{
        "capability": "tailscale:agent-ci#join", "verdict": "strong", "labels": [],
        "access": "write", "severity": "high", "text": text,
        "plugin": { "name": "tailscale", "version": "1.0.0" },
    }]);
    let detail = "the plugin tailscale 1.0.0 handed out `tailscale:agent-ci#join`";
    let data = json!({
        "detail": detail, "capability": "tailscale:agent-ci#join", "plugin": "tailscale",
        "variables": ["TS_AUTHKEY"], "run": "r_1",
    });
    let record = Log::default().add(world.now(), "grant.access.issued", "g_1", &data);
    let own = grant("g_2", "auto", "active", "fix-124");
    world
        .sync("devbox", |b| {
            b.grants = vec![held.clone(), own];
            b.audit.records.push(record);
        })
        .await;
    let shown = world.get("/v1/grants/devbox/g_1").await;
    assert_eq!(shown["capabilities"], held["capabilities"]);
    assert_eq!(shown["plugin"], json!(null), "no plugin refused it");
    let shown = world.get("/v1/grants/devbox/g_2").await;
    assert_eq!(shown["capabilities"][0].get("plugin"), None);
    let feed = world.get("/v1/activity?level=routine&box=devbox").await;
    let items = feed["items"].as_array().unwrap();
    let item = items.iter().find(|i| i["action"] == "grant.access.issued");
    let item = item.unwrap();
    assert_eq!(item["level"], "routine");
    assert_eq!(item["detail"], detail);
    let title = item["title"].as_str().unwrap();
    assert!(title.ends_with(": access handed out"), "{title}");
}

#[tokio::test]
async fn a_kubeconfig_refused_by_a_plugin_is_notable() {
    let world = World::new().await;
    let reason = "refused by plugin office-hours: \"not at night\"";
    let data = json!({
        "role": "view", "capability": "k8s:acme-data#view", "verdict": "deny",
        "decided_by": "plugin", "plugin": "office-hours", "reason": reason,
    });
    let record = Log::default().add(world.now(), "k8s.view.refused", "acme-data", &data);
    world.sync("devbox", |b| b.audit.records.push(record)).await;
    let feed = world.get("/v1/activity?box=devbox").await;
    let item = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["action"] == "k8s.view.refused")
        .unwrap();
    assert_eq!(item["level"], "notable");
    assert_eq!(item["decided_by"], "plugin");
    assert_eq!(item["detail"], reason);
}
