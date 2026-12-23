//! The activity feed.
mod common;

use common::{DAY, HOUR, Log, World, grant};
use serde_json::{Value, json};

fn items(list: &Value) -> &Vec<Value> {
    list["items"].as_array().unwrap()
}

#[tokio::test]
async fn a_gap_is_flagged() {
    let world = World::new().await;
    let mut log = Log::default();
    let records: Vec<_> = (0..4)
        .map(|_| log.add(world.now(), "lease.minted", "g_1", &json!({})))
        .collect();
    let send = |of: std::ops::Range<usize>| {
        let records = records[of].to_vec();
        world.sync("devbox", move |b| b.audit.records = records)
    };
    let answer = send(0..2).await;
    assert_eq!(answer["acked"]["audit_seq"], 2);
    // Handing the same in again is neither a gap nor a second event.
    send(0..2).await;
    let before = world.get("/v1/activity?box=devbox").await;
    assert_eq!(items(&before)[0]["count"], 2);
    let answer = send(3..4).await;
    assert_eq!(answer["acked"]["audit_seq"], 4);
    let feed = world.get("/v1/activity?level=attention&box=devbox").await;
    assert_eq!(items(&feed)[0]["action"], "box.audit_gap");
    assert_eq!(items(&feed).len(), 1);

    // A log that starts over is a break too.
    let fresh = Log::default().add(world.now(), "grant.ended", "g_9", &json!({}));
    let answer = world.sync("devbox", |b| b.audit.records.push(fresh)).await;
    assert_eq!(answer["acked"]["audit_seq"], 1);
    let feed = world.get("/v1/activity?level=attention&box=devbox").await;
    assert_eq!(items(&feed).len(), 2);
}

/// An `auto` grant, a `word` grant from before 1.9 and a `strong` one by the phone.
async fn three(world: &World) {
    let mut log = Log::default();
    let at = world.now();
    let phone = world.phone.id();
    let records = vec![
        log.add(
            at,
            "grant.approved",
            "g_1",
            &json!({ "verdict": "auto", "decided_by": "policy" }),
        ),
        log.add(
            at,
            "grant.approved",
            "g_2",
            &json!({ "verdict": "word", "quote": "yes" }),
        ),
        log.add(
            at,
            "grant.approved",
            "g_3",
            &json!({ "verdict": "strong", "decided_by": "device", "device": phone }),
        ),
    ];
    world
        .sync("devbox", |b| {
            b.grants.push(grant("g_1", "auto", "active", "one"));
            b.grants.push(grant("g_2", "word", "active", "two"));
            b.grants.push(grant("g_3", "strong", "active", "three"));
            b.audit.records = records;
        })
        .await;
}

#[tokio::test]
async fn levels() {
    let world = World::new().await;
    three(&world).await;
    let all = world.get("/v1/activity?level=routine&box=devbox").await;
    let levels: Vec<_> = items(&all).iter().map(|i| &i["level"]).collect();
    assert_eq!(levels, ["attention", "notable", "routine"]);
}

#[tokio::test]
async fn events_name_who_decided() {
    let world = World::new().await;
    three(&world).await;
    let all = world.get("/v1/activity?level=routine&box=devbox").await;
    let strong = &items(&all)[0];
    assert_eq!(strong["decided_by"], "device");
    assert_eq!(strong["detail"], "by phone");
    assert_eq!(
        (&strong["job"], &strong["profile"]),
        (&json!("three"), &json!("github-worker"))
    );
    assert_eq!(items(&all)[1]["decided_by"], "quote");
    assert_eq!(items(&all)[2]["decided_by"], "policy");
    let one = world.get("/v1/activity?level=routine&job=two").await;
    assert_eq!(items(&one).len(), 1);
}

#[tokio::test]
async fn an_orchestrators_decisions_are_notable() {
    let world = World::new().await;
    let mut log = Log::default();
    let at = world.now();
    let data = json!({ "verdict": "word", "decided_by": "orchestrator", "reason": "release" });
    let records = ["grant.approved", "grant.denied"].map(|a| log.add(at, a, "g_1", &data));
    world
        .sync("devbox", |b| b.audit.records = records.to_vec())
        .await;
    let feed = world.get("/v1/activity?box=devbox").await;
    for item in &items(&feed)[..2] {
        assert_eq!(item["level"], "notable");
        assert_eq!(item["decided_by"], "orchestrator");
        assert_eq!(item["detail"], "release");
    }
}

#[tokio::test]
async fn a_jobs_own_automatic_grant_is_notable() {
    let world = World::new().await;
    let mut child = grant("g_1", "auto", "active", "one");
    child["requester"] = json!("job");
    let data = json!({ "verdict": "auto", "decided_by": "policy" });
    let record = Log::default().add(world.now(), "grant.approved", "g_1", &data);
    world
        .sync("devbox", |b| {
            b.grants.push(child);
            b.audit.records.push(record);
        })
        .await;
    let feed = world.get("/v1/activity?box=devbox").await;
    assert_eq!(items(&feed)[0]["level"], "notable");
}

/// 200 automatic grants and one approval, all in the same past hour. Returns its start.
async fn busy_hour(world: &World) -> i64 {
    let mut log = Log::default();
    let hour = (world.now() / HOUR - 2) * HOUR;
    let auto = json!({ "verdict": "auto", "decided_by": "policy", "profile": "github-reader" });
    let mut records: Vec<_> = (0..200)
        .map(|i| log.add(hour + i * 1000, "grant.approved", &format!("g_{i}"), &auto))
        .collect();
    let strong = json!({ "verdict": "strong", "decided_by": "owner-key" });
    records.push(log.add(hour + 300_000, "grant.approved", "g_s", &strong));
    world.sync("devbox", |b| b.audit.records = records).await;
    hour
}

#[tokio::test]
async fn routine_events_roll_up() {
    let world = World::new().await;
    let hour = busy_hour(&world).await;
    let feed = world.get("/v1/activity?box=devbox").await;
    let [approval, rollup] = items(&feed).as_slice() else {
        panic!("{feed}");
    };
    assert_eq!(approval["tier"], "strong");
    assert_eq!(
        (&rollup["type"], &rollup["count"]),
        (&json!("rollup"), &json!(200))
    );
    assert_eq!(
        (&rollup["from"], &rollup["to"]),
        (&json!(hour), &json!(hour + HOUR))
    );
    let groups = json!([{ "action": "grant.approved", "decided_by": "policy",
                          "profile": "github-reader", "count": 200 }]);
    assert_eq!(rollup["groups"], groups);
}

#[tokio::test]
async fn a_rollup_opens() {
    let world = World::new().await;
    let hour = busy_hour(&world).await;
    let base = format!(
        "/v1/activity?level=routine&box=devbox&from={hour}&to={}&limit=150",
        hour + HOUR
    );
    let first = world.get(&base).await;
    assert_eq!(items(&first).len(), 150);
    let next = first["next_before"].as_i64().unwrap();
    let second = world.get(&format!("{base}&before={next}")).await;
    assert_eq!(items(&second).len(), 51);
    assert!(second["next_before"].is_null());
    assert!(items(&second).iter().all(|i| i["type"] == "event"));
}

#[tokio::test]
async fn stats_per_day_and_box() {
    let world = World::new().await;
    let mut log = Log::default();
    let at = world.now();
    let by = |tier: &str, by: &str| json!({ "verdict": tier, "decided_by": by });
    let records = vec![
        log.add(at - 3 * DAY, "grant.approved", "g_0", &by("auto", "policy")),
        log.add(at, "grant.approved", "g_1", &by("auto", "policy")),
        log.add(at, "grant.pending", "g_2", &by("word", "")),
        log.add(at, "grant.approved", "g_2", &by("word", "orchestrator")),
        log.add(at, "grant.approved", "g_3", &by("strong", "device")),
        log.add(at, "grant.denied", "g_4", &by("strong", "device")),
        log.add(at, "grant.ended", "g_3", &by("strong", "device")),
        log.add(at, "grant.ended", "g_1", &json!({ "reason": "done" })),
    ];
    world.sync("devbox", |b| b.audit.records = records).await;
    let stats = world.get("/v1/activity/stats?days=14").await;
    let days = stats["days"].as_array().unwrap();
    assert_eq!(days.len(), 2);
    let mut today = days[0].clone();
    today.as_object_mut().unwrap().remove("day");
    let expected = json!({ "box": "devbox", "auto": 1, "word": 1, "strong": 1, "denied": 1,
                           "asked": 1, "ended_by_owner": 1 });
    assert_eq!(today, expected);
    assert_eq!(days[1]["auto"], 1);
    let short = world.get("/v1/activity/stats?days=2&box=devbox").await;
    assert_eq!(short["days"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn waiting_is_attention() {
    let world = World::new().await;
    let data = json!({ "kind": "policy.accept", "what": "the policy of acme/app",
                       "where": "run `cy policy accept` on devbox" });
    let record = Log::default().add(world.now(), "approval.waiting", "acme/app", &data);
    world.sync("devbox", |b| b.audit.records.push(record)).await;
    let feed = world.get("/v1/activity?level=attention&box=devbox").await;
    let item = &items(&feed)[0];
    assert_eq!(item["title"], "the policy of acme/app waits for the owner");
    assert_eq!(item["detail"], "run `cy policy accept` on devbox");
}

#[tokio::test]
async fn old_activity_is_dropped() {
    let world = World::new().await;
    let mut log = Log::default();
    let edge = world.now() - 90 * DAY;
    let records = vec![
        log.add(edge - 1000, "grant.failed", "g_1", &json!({})),
        log.add(edge + 60_000, "grant.failed", "g_2", &json!({})),
    ];
    world.sync("devbox", |b| b.audit.records = records).await;
    let feed = world.get("/v1/activity?box=devbox").await;
    assert_eq!(items(&feed).len(), 1);
    assert_eq!(items(&feed)[0]["grant"], "g_2");
    world.advance(120_000);
    let feed = world.get("/v1/activity?box=devbox").await;
    assert_eq!(items(&feed).len(), 0);
}

#[tokio::test]
async fn a_take_back_is_notable_and_names_the_device() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let mut log = Log::default();
    let (at, phone) = (world.now(), world.phone.id());
    let grant = request.subject.grant.as_str();
    let data = json!({ "request": request.id, "grant": grant, "device": phone });
    let mut undone = data.clone();
    undone["decided_by"] = json!("device");
    let records = vec![
        log.add(at, "approval.held", grant, &data),
        log.add(at, "approval.undone", grant, &undone),
    ];
    world.sync("devbox", |b| b.audit.records = records).await;
    let feed = world.get("/v1/activity?box=devbox").await;
    let [undone, rollup] = items(&feed).as_slice() else {
        panic!("{feed}");
    };
    assert_eq!(undone["level"], "notable");
    assert_eq!(undone["action"], "approval.undone");
    assert_eq!(
        undone["title"],
        "github-worker on acme/lib: answer taken back"
    );
    assert_eq!(undone["detail"], "by phone");
    assert_eq!(undone["decided_by"], "device");
    assert_eq!(undone["request"], request.id.as_str());
    assert_eq!(rollup["type"], "rollup");
    assert!(!feed.to_string().contains("grant.approved"));
    let all = world.get("/v1/activity?level=routine&box=devbox").await;
    let held = &items(&all)[1];
    assert_eq!(
        (&held["action"], &held["level"]),
        (&json!("approval.held"), &json!("routine"))
    );
    assert_eq!(held["title"], "github-worker on acme/lib: answer held");
}
