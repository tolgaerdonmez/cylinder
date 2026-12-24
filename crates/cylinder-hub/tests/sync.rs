//! What boxes hand in.
mod common;

use std::time::{Duration, Instant};

use common::{HOLD, World, box_key, code, held, undone, wait};
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::sync::{DecidedBy, ResolutionState, SyncScope, Wait};
use cylinder_approval::{Decision, Request, Verb, Verified};
use serde_json::{Value, json};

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

/// The phone approves, and the box takes the answer into hold.
async fn answered(world: &World, request: &Verified<Request>) -> Verified<Decision> {
    let decision = world.signed(&world.phone, request, Verb::Approve, None);
    world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    let report = held(world, &decision, HOLD);
    world
        .sync(&request.box_name, |b| b.resolutions.push(report))
        .await;
    decision
}

fn staying(decision: &Verified<Decision>, seconds: u32) -> Wait {
    Wait {
        holding: Some(decision.digest()),
        ..wait(&decision.request, seconds)
    }
}

#[tokio::test]
async fn the_hub_does_not_expire_a_held_request() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let sent = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &request).await;
    let late = world.signed(&world.phone, &sent, Verb::Approve, None);
    world.post(&world.phone, &sent.id, late.signed()).await;
    world.advance(2 * common::HOUR);
    let state = async |id: &str| world.get(&format!("/v1/requests/{id}")).await["state"].clone();
    assert_eq!(state(&request.id).await, "submitted");
    assert_eq!(state(&sent.id).await, "expired", "its box never took it");
    // The hub called it expired a moment before it heard that the box took the answer in time.
    let (first, second) = (held(&world, &late, HOLD), undone(&world, &decision));
    world
        .sync("devbox", |b| {
            b.resolutions.push(first);
            b.resolutions.push(second);
        })
        .await;
    assert_eq!(state(&sent.id).await, "submitted");
    // Taken back after its deadline, it waits again and runs out.
    assert_eq!(state(&request.id).await, "expired");

    // A box that says that it expired is believed over an older call of the same box.
    let done = common::resolution(
        &sent.id,
        ResolutionState::Expired,
        DecidedBy::System,
        world.now(),
    );
    world.sync("devbox", |b| b.resolutions.push(done)).await;
    let old = held(&world, &late, HOLD);
    world.sync("devbox", |b| b.resolutions.push(old)).await;
    assert_eq!(state(&sent.id).await, "expired");
}

#[tokio::test]
async fn a_box_that_left_the_roster_holds_nothing_open() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    answered(&world, &request).await;
    let mut roster = world.first_roster(2);
    roster.boxes.retain(|b| b.name != "devbox");
    world.publish(&roster).await.ok().unwrap();
    world.advance(2 * common::HOUR);
    let row = world.get(&format!("/v1/requests/{}", request.id)).await;
    assert_eq!(row["state"], "expired");
}

#[tokio::test]
async fn a_pending_report_without_held_changes_nothing() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &request).await;
    let path = format!("/v1/requests/{}", request.id);
    let before = world.get("/v1/summary").await["seq"].clone();
    let mut bare = held(&world, &decision, HOLD);
    bare.held = None;
    world.sync("devbox", |b| b.resolutions.push(bare)).await;
    let row = world.get(&path).await;
    assert_eq!(row["state"], "submitted");
    assert!(row["resolution"]["held"].is_object());
    assert_eq!(world.get("/v1/summary").await["seq"], before);
}

#[tokio::test]
async fn a_hub_that_lost_its_folder_learns_what_is_held() {
    let world = World::new().await;
    // The request comes again with the report; the decision itself was in the lost folder.
    let request = world.holding("devbox", "strong", common::HOUR);
    let decision = world.signed(&world.phone, &request, Verb::Deny, Some("no"));
    let report = held(&world, &decision, HOLD);
    world
        .sync("devbox", |b| {
            b.requests.push(request.signed().clone());
            b.resolutions.push(report);
        })
        .await;
    let path = format!("/v1/requests/{}", request.id);
    let row = world.get(&path).await;
    assert_eq!(row["state"], "submitted");
    let resolution = &row["resolution"];
    assert_eq!(
        (&resolution["decision"], &resolution["device_name"]),
        (&json!("deny"), &json!("phone"))
    );
    assert!(resolution["held"]["left_ms"].as_i64().unwrap() > 0);
    assert_eq!(resolution["signed"], Value::Null);
    let late = world.decide(&world.tablet, &request, Verb::Approve).await;
    assert!(late.status >= 400);
    let late = world.decide(&world.phone, &request, Verb::Approve).await;
    assert_eq!(code(&late), "already_decided");
    // It can be taken back all the same.
    let (_, command, answer) = world.about(&world.phone, &decision, None).await;
    assert_eq!(answer.body["state"], "queued", "{}", answer.body);
    let answer = world.sync("devbox", |_| {}).await;
    assert_eq!(answer["commands"], json!([command]));
    let report = undone(&world, &decision);
    world.sync("devbox", |b| b.resolutions.push(report)).await;
    assert_eq!(world.get(&path).await["state"], "pending");
}

#[tokio::test]
async fn a_waiting_box_gets_the_undo_at_once() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &request).await;
    // Without news it waits its time, although the decision lies there.
    let started = Instant::now();
    let answer = world
        .sync("devbox", |b| b.wait = Some(staying(&decision, 1)))
        .await;
    assert!(started.elapsed() >= Duration::from_millis(950));
    assert_eq!(answer["commands"], json!([]));

    for scope in [None, Some(SyncScope::Requests)] {
        let started = Instant::now();
        let waiting = world.sync("devbox", |b| {
            b.wait = Some(staying(&decision, 20));
            b.scope = scope;
        });
        let (answer, (id, command, _)) = tokio::join!(waiting, async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            world.about(&world.phone, &decision, None).await
        });
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(answer["commands"], json!([command]), "{scope:?}");
        let refused = common::result(
            &id,
            cylinder_approval::sync::CommandState::Refused,
            world.now(),
        );
        world.sync("devbox", |b| b.commands.push(refused)).await;
    }
}

#[tokio::test]
async fn a_waiting_box_gets_a_replaced_denial_and_a_closed_request() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "word").await;
    let first = world.signed(&world.phone, &request, Verb::Deny, None);
    world.post(&world.phone, &request.id, first.signed()).await;
    let report = held(&world, &first, HOLD);
    world.sync("devbox", |b| b.resolutions.push(report)).await;
    world.advance(1);
    let noted = world.signed(&world.phone, &request, Verb::Deny, Some("the note"));
    let started = Instant::now();
    let waiting = world.sync("devbox", |b| b.wait = Some(staying(&first, 20)));
    let (answer, _) = tokio::join!(waiting, async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        world.post(&world.phone, &request.id, noted.signed()).await
    });
    assert_eq!(answer["decisions"][0]["signed"], json!(noted.signed()));

    let waiting = world.sync("devbox", |b| b.wait = Some(staying(&noted, 20)));
    let done = common::counted(&world, &noted);
    let (answer, _) = tokio::join!(waiting, async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        world.sync("devbox", |b| b.resolutions.push(done)).await
    });
    assert_eq!(answer["decisions"], json!([]));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn the_next_answer_does_not_wait_for_the_one_that_is_held() {
    let world = World::new().await;
    let first = world.asked_holding("devbox", "strong").await;
    let second = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &first).await;
    // A job hears nothing about the other request, and waits on.
    let started = Instant::now();
    let job = world.sync("devbox", |b| {
        b.wait = Some(staying(&decision, 1));
        b.scope = Some(SyncScope::Requests);
    });
    let whole = world.sync("devbox", |b| b.wait = Some(staying(&decision, 20)));
    let deciding = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        world.decide(&world.phone, &second, Verb::Approve).await
    };
    let (job, whole, _) = tokio::join!(job, whole, deciding);
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(950) && took < Duration::from_secs(5));
    assert!(!job.to_string().contains(&second.id));
    let handed = whole["decisions"].as_array().unwrap();
    assert!(handed.iter().any(|d| d["request"] == second.id.as_str()));

    // Once the box holds that one too, there is nothing to hurry for.
    let body = &handed.iter().find(|d| d["request"] == second.id.as_str());
    let signed = serde_json::from_value(body.unwrap()["signed"].clone()).unwrap();
    let other: Verified<Decision> = cylinder_approval::Signed::open(
        &signed,
        &cylinder_approval::PublicKey::parse(&signed.key).unwrap(),
    )
    .unwrap();
    let report = held(&world, &other, HOLD);
    let started = Instant::now();
    world
        .sync("devbox", |b| {
            b.resolutions.push(report);
            b.wait = Some(staying(&decision, 1));
        })
        .await;
    assert!(started.elapsed() >= Duration::from_millis(950));
}

#[tokio::test]
async fn a_scoped_answer_holds_only_its_own_undo() {
    let world = World::new().await;
    let own = world.asked_holding("devbox", "strong").await;
    let other = world.asked_holding("devbox", "strong").await;
    let (mine, theirs) = (answered(&world, &own).await, answered(&world, &other).await);
    world
        .sync("devbox", |b| {
            b.grants.push(common::grant("g_1", "auto", "active", "a"));
        })
        .await;
    world.end("devbox", "g_1").await;
    world.about(&world.phone, &theirs, None).await;
    let (_, undo, _) = world.about(&world.phone, &mine, None).await;
    let scoped = world
        .sync("devbox", |b| {
            b.scope = Some(SyncScope::Requests);
            b.wait = Some(staying(&mine, 5));
        })
        .await;
    assert_eq!(scoped["commands"], json!([undo]));
    assert!(!scoped.to_string().contains(&other.id));
    let nothing = world
        .sync("devbox", |b| b.scope = Some(SyncScope::Requests))
        .await;
    assert_eq!(nothing["commands"], json!([]));
    let full = world.sync("devbox", |_| {}).await;
    assert_eq!(full["commands"].as_array().unwrap().len(), 3);
}
