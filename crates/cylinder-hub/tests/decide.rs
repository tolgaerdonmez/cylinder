//! Decisions and commands on their way to a box.
mod common;

use std::path::Path;
use std::time::Duration;

use common::{HOLD, World, code, counted, grant, held, refusal, resolution, result, undone, wait};
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::sync::{CommandState, DecidedBy, ResolutionState};
use cylinder_approval::{Decision, Request, Signed, Signer, Verb, Verified};
use cylinder_hub::serve::{Local, Options};
use serde_json::{Value, json};

/// A `cy` that only notes how it was called; the test then syncs in its place.
fn stub(options: &mut Options, dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("cy");
    let calls = dir.join("calls");
    std::fs::write(
        &program,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\n", calls.display()),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    options.local = Some(Local {
        name: "mac".to_owned(),
        program,
    });
    options.confirm_wait = Duration::from_secs(20);
}

async fn started(dir: &Path, times: usize) {
    for _ in 0..500 {
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        if calls.lines().count() >= times {
            assert!(calls.lines().all(|l| l == "approvals sync"));
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the local sync was not started {times} time(s)");
}

async fn with_stub() -> (World, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let world = World::with(|o| stub(o, dir.path())).await;
    started(dir.path(), 1).await;
    (world, dir)
}

#[tokio::test]
async fn a_silent_boxes_request_expires() {
    let world = World::new().await;
    let request = world.request("devbox", "strong", 700);
    world
        .sync("devbox", |b| b.requests.push(request.signed().clone()))
        .await;
    let seq = world.get("/v1/summary").await["seq"].as_i64().unwrap();
    // Nobody calls: the hub's own clock ends it and wakes who waits.
    let woken = world.get(&format!("/v1/summary?since={seq}&wait=20")).await;
    assert_eq!(woken["pending"], 0);
    let list = world.get("/v1/requests?state=resolved").await;
    assert_eq!(list["requests"][0]["state"], "expired");
    assert_eq!(list["requests"][0]["resolution"]["decided_by"], "system");
    let late = world.decide(&world.phone, &request, Verb::Approve).await;
    assert_eq!((late.status, code(&late)), (410, "expired"));
}

#[tokio::test]
async fn a_local_decision_triggers_the_local_sync() {
    let (world, dir) = with_stub().await;
    let request = world.asked("mac", "strong").await;
    let syncing = async {
        started(dir.path(), 2).await;
        let answer = world.sync("mac", |_| {}).await;
        assert_eq!(answer["decisions"][0]["request"], request.id.as_str());
        let mut done = resolution(
            &request.id,
            ResolutionState::Approved,
            DecidedBy::Device,
            world.now(),
        );
        done.device = Some(world.phone.id());
        world.sync("mac", |b| b.resolutions.push(done)).await;
    };
    let (answer, ()) = tokio::join!(world.decide(&world.phone, &request, Verb::Approve), syncing);
    assert_eq!(answer.body["state"], "approved");
    let resolution = &answer.body["resolution"];
    assert_eq!(resolution["confirmed_by_box"], true);
    assert_eq!(resolution["device_name"], "phone");
    assert!(resolution["signed"]["sig"].is_string());
}

#[tokio::test]
async fn a_remote_decision_is_submitted_then_approved() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    let body = world.decision(&world.phone, &request, Verb::Approve, Some("ok"));
    let signed = Signed::seal(&body, &world.phone.1).unwrap();
    let first = world.post(&world.phone, &request.id, signed.signed()).await;
    assert_eq!(
        (first.status, &first.body["state"]),
        (200, &json!("submitted"))
    );
    assert_eq!(world.get("/v1/summary").await["pending"], 0);
    let again = world.post(&world.phone, &request.id, signed.signed()).await;
    assert_eq!(again.body, first.body, "the same decision, the same answer");

    // It is handed out until the box says what became of it.
    for _ in 0..2 {
        let answer = world.sync("devbox", |_| {}).await;
        assert_eq!(answer["decisions"][0]["signed"], json!(signed.signed()));
    }
    let mut done = resolution(
        &request.id,
        ResolutionState::Approved,
        DecidedBy::Device,
        world.now(),
    );
    done.device = Some(world.phone.id());
    done.note = Some("ok".to_owned());
    let answer = world.sync("devbox", |b| b.resolutions.push(done)).await;
    assert_eq!(answer["decisions"], json!([]));
    let row = world.get(&format!("/v1/requests/{}", request.id)).await;
    assert_eq!(row["state"], "approved");
    assert_eq!(row["resolution"]["note"], "ok");
    assert_eq!(row["resolution"]["signed"], json!(signed.signed()));
}

#[tokio::test]
async fn already_decided_names_who() {
    let world = World::new().await;
    let request = world.asked("devbox", "word").await;
    world
        .decide(&world.tablet, &request, Verb::Approve)
        .await
        .ok()
        .unwrap();
    let late = world.decide(&world.phone, &request, Verb::Deny).await;
    assert_eq!((late.status, code(&late)), (409, "already_decided"));
    let who = &late.body["request"]["resolution"];
    assert_eq!(
        (&who["device_name"], &who["decision"]),
        (&json!("tablet"), &json!("approve"))
    );

    let quoted = world.asked("devbox", "word").await;
    let done = resolution(
        &quoted.id,
        ResolutionState::Denied,
        DecidedBy::OwnerKey,
        world.now(),
    );
    world.sync("devbox", |b| b.resolutions.push(done)).await;
    let late = world.decide(&world.phone, &quoted, Verb::Approve).await;
    assert_eq!(code(&late), "already_decided");
    let who = &late.body["request"]["resolution"];
    assert_eq!(
        (&who["decided_by"], &who["signed"]),
        (&json!("owner-key"), &Value::Null)
    );
}

#[tokio::test]
async fn an_owner_key_decision_carries_its_signature() {
    let world = World::new().await;
    let owned = |request: &Verified<Request>, verb| {
        let mut body = world.decision(&world.phone, request, verb, None);
        body.device = "owner".to_owned();
        body
    };
    let seal =
        |body: &Decision, key: &dyn Signer| Signed::seal(body, key).unwrap().signed().clone();
    let request = world.asked("devbox", "strong").await;
    let other = world.asked("devbox", "strong").await;
    let good = owned(&request, Verb::Approve);
    let mut digest = good.clone();
    digest.request_digest = other.digest();
    let foreign = ed25519_from_seed(&[9; 32]);
    let mut claimed = seal(&good, &foreign);
    claimed.key = common::owner().public_key().to_string();

    let report = |id: &str, signed| {
        let mut done = resolution(
            id,
            ResolutionState::Approved,
            DecidedBy::OwnerKey,
            world.now(),
        );
        done.signed = signed;
        done
    };
    let bad = [
        Some(seal(&good, &foreign)),
        Some(claimed),
        Some(seal(&owned(&other, Verb::Approve), &common::owner())),
        Some(seal(&digest, &common::owner())),
        Some(seal(&owned(&request, Verb::Deny), &common::owner())),
        None,
    ];
    let shown = async |signed: Option<Signed>| {
        let report = report(&request.id, signed);
        world.sync("devbox", |b| b.resolutions.push(report)).await;
        let row = world.get(&format!("/v1/requests/{}", request.id)).await;
        assert_eq!(row["state"], "approved");
        row["resolution"]["signed"].clone()
    };
    for (i, signed) in bad.into_iter().enumerate() {
        assert_eq!(shown(signed).await, Value::Null, "case {i}");
    }
    let right = seal(&good, &common::owner());
    assert_eq!(shown(Some(right.clone())).await, json!(right));
}

#[tokio::test]
async fn every_wrong_decision_has_its_code() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    let (phone, tablet) = (&world.phone, &world.tablet);
    let good = world.decision(phone, &request, Verb::Approve, None);

    let auth_key = Signed::seal(&good, &phone.0).unwrap();
    let answer = world.post(phone, &request.id, auth_key.signed()).await;
    assert_eq!((answer.status, code(&answer)), (403, "presence_required"));

    let answer = world.decide(tablet, &request, Verb::Approve).await;
    assert_eq!((answer.status, code(&answer)), (403, "tier_not_allowed"));

    let mut other = good.clone();
    other.request_digest = format!("sha256:{}", "0".repeat(64));
    let other = Signed::seal(&other, &phone.1).unwrap();
    let answer = world.post(phone, &request.id, other.signed()).await;
    assert_eq!((answer.status, code(&answer)), (409, "digest_mismatch"));

    let mut early = good.clone();
    early.decided_at -= 11 * 60_000;
    let early = Signed::seal(&early, &phone.1).unwrap();
    let answer = world.post(phone, &request.id, early.signed()).await;
    assert_eq!((answer.status, code(&answer)), (401, "clock_skew"));

    let sealed = Signed::seal(&good, &phone.1).unwrap();
    let mut forged = sealed.signed().clone();
    forged.sig = auth_key.signed().sig.clone();
    let answer = world.post(phone, &request.id, &forged).await;
    assert_eq!((answer.status, code(&answer)), (401, "bad_signature"));

    // A device may not post what another one signed, nor what the owner key signed.
    let answer = world.post(tablet, &request.id, sealed.signed()).await;
    assert_eq!((answer.status, code(&answer)), (400, "invalid"));
    let mut owners = good.clone();
    owners.device = "owner".to_owned();
    let owners = Signed::seal(&owners, &common::owner()).unwrap();
    let answer = world.post(phone, &request.id, owners.signed()).await;
    assert_eq!((answer.status, code(&answer)), (400, "invalid"));

    let answer = world.post(phone, "ar_none", sealed.signed()).await;
    assert_eq!((answer.status, code(&answer)), (404, "not_found"));
    let row = world.get(&format!("/v1/requests/{}", request.id)).await;
    assert_eq!(row["state"], "pending");
}

#[tokio::test]
async fn a_refusal_is_shown() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    world.decide(&world.phone, &request, Verb::Approve).await;
    let refused = refusal(&request.id, world.now(), &world.phone.id());
    let answer = world
        .sync("devbox", |b| b.resolutions.push(refused.clone()))
        .await;
    assert_eq!(answer["decisions"], json!([]));
    let row = world.get(&format!("/v1/requests/{}", request.id)).await;
    assert_eq!(
        (&row["state"], &row["resolution"]),
        (&json!("pending"), &Value::Null)
    );
    assert_eq!(row["last_refusal"]["message"], "too short");

    // The box may repeat its report; a decision made since then stays.
    world.decide(&world.phone, &request, Verb::Deny).await;
    let answer = world.sync("devbox", |b| b.resolutions.push(refused)).await;
    assert_eq!(answer["decisions"][0]["request"], request.id.as_str());
}

#[tokio::test]
async fn a_local_command_is_applied() {
    let (world, dir) = with_stub().await;
    world
        .sync("mac", |b| {
            b.grants.push(grant("g_1", "auto", "active", "a"));
        })
        .await;
    let syncing = async {
        started(dir.path(), 2).await;
        let answer = world.sync("mac", |_| {}).await;
        let signed: Signed = serde_json::from_value(answer["commands"][0].clone()).unwrap();
        let body: Value = serde_json::from_slice(&signed.body_bytes().unwrap()).unwrap();
        let id = body["id"].as_str().unwrap();
        let done = result(id, CommandState::Applied, world.now());
        world.sync("mac", |b| b.commands.push(done)).await;
    };
    let ((_, _, answer), ()) = tokio::join!(world.end("mac", "g_1"), syncing);
    assert_eq!(answer.body["state"], "applied");
    assert_eq!(world.get("/v1/grants/mac/g_1").await["state"], "ended");
}

#[tokio::test]
async fn a_remote_command_is_queued_then_applied() {
    let world = World::new().await;
    world
        .sync("devbox", |b| {
            b.grants.push(grant("g_1", "strong", "active", "a"));
        })
        .await;
    let (id, signed, answer) = world.end("devbox", "g_1").await;
    assert_eq!(answer.body["state"], "queued");
    assert_eq!(world.get("/v1/grants").await["grants"][0]["ending"], true);
    let bytes = serde_json::to_vec(&signed).unwrap();
    let again = world
        .call(&world.phone, "POST", "/v1/commands", bytes)
        .await;
    assert_eq!(again.body["state"], "queued");

    let answer = world.sync("devbox", |_| {}).await;
    assert_eq!(answer["commands"][0], json!(signed));
    let done = result(&id, CommandState::Applied, world.now());
    let answer = world.sync("devbox", |b| b.commands.push(done)).await;
    assert_eq!(answer["commands"], json!([]));
    let state = world.get(&format!("/v1/commands/{id}")).await;
    assert_eq!(state["state"], "applied");
    let ended = world.get("/v1/grants/devbox/g_1").await;
    assert_eq!(
        (&ended["state"], &ended["ending"]),
        (&json!("ended"), &json!(false))
    );

    let (_, _, unknown) = world.end("devbox", "g_none").await;
    assert_eq!((unknown.status, code(&unknown)), (404, "not_found"));
}

#[tokio::test]
async fn a_command_nobody_fetches_expires() {
    let world = World::new().await;
    world
        .sync("devbox", |b| {
            b.grants.push(grant("g_1", "word", "active", "a"));
        })
        .await;
    let (id, _, _) = world.end("devbox", "g_1").await;
    world.advance(61_000);
    let state = world.get(&format!("/v1/commands/{id}")).await;
    assert_eq!(state["state"], "expired");
    let grant = world.get("/v1/grants/devbox/g_1").await;
    assert_eq!(
        (&grant["state"], &grant["ending"]),
        (&json!("active"), &json!(false))
    );
}

/// The request as the phone sees it.
async fn shown(world: &World, request: &Verified<Request>) -> Value {
    world.get(&format!("/v1/requests/{}", request.id)).await
}

/// The phone answers, and the box takes the answer into hold.
async fn answered(world: &World, request: &Verified<Request>, verb: Verb) -> Verified<Decision> {
    let decision = world.signed(&world.phone, request, verb, None);
    let answer = world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    assert_eq!(answer.body["state"], "submitted", "{}", answer.body);
    let report = held(world, &decision, HOLD);
    world.sync("devbox", |b| b.resolutions.push(report)).await;
    decision
}

#[tokio::test]
async fn a_held_decision_is_submitted_with_time_left() {
    let (world, dir) = with_stub().await;
    assert_eq!(world.get("/v1/info").await["features"]["undo"], true);
    let request = world.asked_holding("mac", "strong").await;
    let decision = world.signed(&world.phone, &request, Verb::Approve, None);
    let started_at = std::time::Instant::now();
    let syncing = async {
        started(dir.path(), 2).await;
        let answer = world.sync("mac", |_| {}).await;
        assert_eq!(answer["decisions"][0]["signed"], json!(decision.signed()));
        let report = held(&world, &decision, HOLD);
        world.sync("mac", |b| b.resolutions.push(report)).await;
    };
    let posting = world.post(&world.phone, &request.id, decision.signed());
    let (answer, ()) = tokio::join!(posting, syncing);
    assert!(started_at.elapsed() < Duration::from_secs(5), "not the end");
    assert_eq!(answer.body["state"], "submitted");
    let resolution = &answer.body["resolution"];
    assert_eq!(resolution["confirmed_by_box"], false);
    assert_eq!(resolution["signed"], json!(decision.signed()));
    let left = resolution["held"]["left_ms"].as_i64().unwrap();
    assert!((1..=HOLD).contains(&left), "{left}");

    // The box says so in every call while it holds; that is no news.
    let before = world.get("/v1/summary").await["seq"].clone();
    let again = held(&world, &decision, left);
    world.sync("mac", |b| b.resolutions.push(again)).await;
    assert_eq!(world.get("/v1/summary").await["seq"], before);
    world.advance(HOLD);
    let late = shown(&world, &request).await;
    assert_eq!(late["resolution"]["held"]["left_ms"], 0);
    let done = counted(&world, &decision);
    world.sync("mac", |b| b.resolutions.push(done)).await;
    let done = shown(&world, &request).await;
    assert_eq!(done["state"], "approved");
    assert_eq!(done["resolution"]["held"], Value::Null);
    assert_eq!(done["resolution"]["signed"], json!(decision.signed()));
}

#[tokio::test]
async fn an_undo_goes_through_the_hub() {
    let (world, dir) = with_stub().await;
    let request = world.asked_holding("mac", "strong").await;
    let decision = world.signed(&world.phone, &request, Verb::Approve, None);
    let posting = world.post(&world.phone, &request.id, decision.signed());
    let report = held(&world, &decision, HOLD);
    let (_, _) = tokio::join!(posting, async {
        started(dir.path(), 2).await;
        world.sync("mac", |b| b.resolutions.push(report)).await
    });
    let since = world.get("/v1/summary").await["seq"].as_i64().unwrap();
    let taking_back = world.about(&world.phone, &decision, None);
    let syncing = async {
        started(dir.path(), 3).await;
        // Nothing changes before the box says so.
        assert_eq!(shown(&world, &request).await["state"], "submitted");
        let answer = world.sync("mac", |_| {}).await;
        let signed: Signed = serde_json::from_value(answer["commands"][0].clone()).unwrap();
        let body: Value = serde_json::from_slice(&signed.body_bytes().unwrap()).unwrap();
        assert_eq!(body["decision"], decision.digest().as_str());
        let done = result(
            body["id"].as_str().unwrap(),
            CommandState::Applied,
            world.now(),
        );
        let report = undone(&world, &decision);
        world
            .sync("mac", |b| {
                b.resolutions.push(report);
                b.commands.push(done);
            })
            .await
    };
    let ((_, _, answer), after) = tokio::join!(taking_back, syncing);
    assert_eq!(answer.body["state"], "applied", "{}", answer.body);
    assert_eq!(after["decisions"], json!([]));
    assert_eq!(after["commands"], json!([]));
    let row = shown(&world, &request).await;
    assert_eq!(
        (&row["state"], &row["resolution"], &row["last_refusal"]),
        (&json!("pending"), &Value::Null, &Value::Null)
    );
    assert_eq!(row["signed"], json!(request.signed()));
    let now = world.get(&format!("/v1/summary?since={since}")).await;
    assert!(now["seq"].as_i64().unwrap() > since && now["pending"] == 1);

    // Posted again, it is not taken again.
    let again = world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    assert_eq!(
        (again.status, &again.body["state"]),
        (200, &json!("pending"))
    );
    assert_eq!(world.sync("mac", |_| {}).await["decisions"], json!([]));
    // Whoever may decide the request may decide it now, and the answer is a new one.
    world.advance(1);
    let new = world.signed(&world.phone, &request, Verb::Approve, None);
    assert_ne!(new.digest(), decision.digest());
    let (_, answer) = tokio::join!(world.post(&world.phone, &request.id, new.signed()), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let answer = world.sync("mac", |_| {}).await;
        let report = held(&world, &new, HOLD);
        world.sync("mac", |b| b.resolutions.push(report)).await;
        answer
    });
    assert_eq!(answer["decisions"][0]["signed"], json!(new.signed()));
}

#[tokio::test]
async fn an_undo_waits_with_its_decision() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = world.signed(&world.phone, &request, Verb::Approve, None);
    world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    let (id, command, answer) = world.about(&world.phone, &decision, None).await;
    assert_eq!(answer.body["state"], "queued", "{}", answer.body);
    let bytes = serde_json::to_vec(&command).unwrap();
    let again = world
        .call(&world.phone, "POST", "/v1/commands", bytes)
        .await;
    assert_eq!(again.body, answer.body, "the same command, the same answer");
    let row = shown(&world, &request).await;
    assert_eq!(row["state"], "submitted");
    assert_eq!(row["resolution"]["held"], Value::Null);

    // Both lie there until the box comes, and arrive in one answer.
    world.advance(50 * 60_000);
    let answer = world.sync("devbox", |_| {}).await;
    assert_eq!(answer["decisions"][0]["signed"], json!(decision.signed()));
    assert_eq!(answer["commands"], json!([command]));
    let (report, done) = (
        undone(&world, &decision),
        result(&id, CommandState::Applied, world.now()),
    );
    world
        .sync("devbox", |b| {
            b.resolutions.push(report);
            b.commands.push(done);
        })
        .await;
    assert_eq!(shown(&world, &request).await["state"], "pending");
    let state = world.get(&format!("/v1/commands/{id}")).await;
    assert_eq!(state["state"], "applied");
}

#[tokio::test]
async fn an_undo_of_a_final_request_is_not_held() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let never = world.signed(&world.phone, &request, Verb::Deny, None);
    let (_, _, early) = world.about(&world.phone, &never, None).await;
    assert_eq!((early.status, code(&early)), (409, "not_held"));
    assert_eq!(early.body["request"]["state"], "pending");

    let decision = answered(&world, &request, Verb::Approve).await;
    let (_, _, other) = world.about(&world.phone, &never, None).await;
    assert_eq!((other.status, code(&other)), (409, "not_held"));
    // An approval is not held longer, and only who may decide the request may take it back.
    let (_, _, longer) = world.about(&world.phone, &decision, Some(60_000)).await;
    assert_eq!((longer.status, code(&longer)), (400, "invalid"));
    let (_, _, theirs) = world.about(&world.tablet, &decision, None).await;
    assert_eq!((theirs.status, code(&theirs)), (403, "tier_not_allowed"));

    let done = counted(&world, &decision);
    world.sync("devbox", |b| b.resolutions.push(done)).await;
    let (_, _, late) = world.about(&world.phone, &decision, None).await;
    assert_eq!((late.status, code(&late)), (409, "not_held"));
    let row = &late.body["request"];
    assert_eq!(row["state"], "approved");
    assert_eq!(row["resolution"]["device_name"], "phone");
    assert!(row["signed"]["sig"].is_string());

    let mut unknown = decision.clone().into_body();
    unknown.request = "ar_none".to_owned();
    let unknown = Signed::seal(&unknown, &world.phone.1).unwrap();
    let (_, _, answer) = world.about(&world.phone, &unknown, None).await;
    assert_eq!((answer.status, code(&answer)), (404, "not_found"));
    assert_eq!(world.sync("devbox", |_| {}).await["commands"], json!([]));
}

#[tokio::test]
async fn an_undo_for_a_box_that_does_not_hold_is_invalid() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    let decision = world.signed(&world.phone, &request, Verb::Approve, None);
    world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    for ms in [None, Some(60_000)] {
        let (_, _, answer) = world.about(&world.phone, &decision, ms).await;
        assert_eq!((answer.status, code(&answer)), (400, "invalid"));
    }
    assert_eq!(world.sync("devbox", |_| {}).await["commands"], json!([]));
}

#[tokio::test]
async fn an_undo_leaves_the_grant_alone() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &request, Verb::Deny).await;
    let (id, _, _) = world.about(&world.phone, &decision, Some(60_000)).await;
    // The grant goes live by another way before the command is reported.
    let live = grant(&request.subject.grant, "strong", "active", "a");
    world.sync("devbox", |b| b.grants.push(live)).await;
    let path = format!("/v1/grants/devbox/{}", request.subject.grant);
    assert_eq!(world.get(&path).await["ending"], false);
    let done = result(&id, CommandState::Applied, world.now());
    world.sync("devbox", |b| b.commands.push(done)).await;
    assert_eq!(world.get(&path).await["state"], "active");
}

#[tokio::test]
async fn a_second_device_gets_already_decided() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "word").await;
    let first = answered(&world, &request, Verb::Deny).await;
    for verb in [Verb::Approve, Verb::Deny] {
        let late = world.decide(&world.tablet, &request, verb).await;
        assert_eq!((late.status, code(&late)), (409, "already_decided"));
    }
    // The same device cannot turn a no into a yes either.
    let late = world.decide(&world.phone, &request, Verb::Approve).await;
    assert_eq!((late.status, code(&late)), (409, "already_decided"));
    let who = &late.body["request"]["resolution"];
    assert_eq!(who["device_name"], "phone");
    assert!(who["held"]["left_ms"].is_i64());
    let answer = world.sync("devbox", |_| {}).await;
    assert_eq!(answer["decisions"][0]["signed"], json!(first.signed()));

    let request = world.asked_holding("devbox", "word").await;
    answered(&world, &request, Verb::Approve).await;
    let late = world.decide(&world.phone, &request, Verb::Deny).await;
    assert_eq!((late.status, code(&late)), (409, "already_decided"));
}

#[tokio::test]
async fn a_note_replaces_a_waiting_or_held_denial() {
    let world = World::new().await;
    let waiting = world.asked_holding("devbox", "word").await;
    let first = world.signed(&world.phone, &waiting, Verb::Deny, None);
    world.post(&world.phone, &waiting.id, first.signed()).await;
    let held_one = world.asked_holding("devbox", "word").await;
    let held_first = answered(&world, &held_one, Verb::Deny).await;
    // The deadline does not cut the note off, once the box holds the denial.
    let short = world.holding("devbox", "word", 60_000);
    world
        .sync("devbox", |b| b.requests.push(short.signed().clone()))
        .await;
    let short_first = answered(&world, &short, Verb::Deny).await;
    for (request, first, late) in [
        (&waiting, &first, 1),
        (&held_one, &held_first, 1),
        (&short, &short_first, 61_000),
    ] {
        world.advance(late);
        let noted = world.signed(&world.phone, request, Verb::Deny, Some("use the reader"));
        let answer = world.post(&world.phone, &request.id, noted.signed()).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let resolution = &answer.body["resolution"];
        assert_eq!(resolution["note"], "use the reader");
        // The box does not hold this one yet, and still says that it holds the first.
        assert_eq!(resolution["held"], Value::Null);
        let old = held(&world, first, 3000);
        let answer = world.sync("devbox", |b| b.resolutions.push(old)).await;
        let handed = answer["decisions"].as_array().unwrap();
        let of = |d: &&Value| d["request"] == request.id.as_str();
        assert_eq!(
            handed.iter().find(of).unwrap()["signed"],
            json!(noted.signed())
        );
        // The first one, posted again, neither drops the note nor is taken.
        let again = world.post(&world.phone, &request.id, first.signed()).await;
        assert_eq!(code(&again), "already_decided");
        let (_, _, undo) = world.about(&world.phone, first, None).await;
        assert_eq!(code(&undo), "not_held");
        let new = held(&world, &noted, HOLD);
        world.sync("devbox", |b| b.resolutions.push(new)).await;
        let row = shown(&world, request).await;
        assert!(row["resolution"]["held"]["left_ms"].as_i64().unwrap() > 3000);
        let done = counted(&world, &noted);
        world.sync("devbox", |b| b.resolutions.push(done)).await;
        let row = shown(&world, request).await;
        assert_eq!(row["state"], "denied");
        assert_eq!(row["resolution"]["signed"], json!(noted.signed()));
    }
}

#[tokio::test]
async fn a_note_that_came_too_late_is_already_decided() {
    let (world, dir) = with_stub().await;
    let request = world.asked_holding("mac", "word").await;
    let first = world.signed(&world.phone, &request, Verb::Deny, None);
    let report = held(&world, &first, HOLD);
    let (_, _) = tokio::join!(
        world.post(&world.phone, &request.id, first.signed()),
        async {
            started(dir.path(), 2).await;
            world.sync("mac", |b| b.resolutions.push(report)).await
        }
    );
    world.advance(1);
    let noted = world.signed(&world.phone, &request, Verb::Deny, Some("too late"));
    let done = counted(&world, &first);
    let (answer, _) = tokio::join!(
        world.post(&world.phone, &request.id, noted.signed()),
        async {
            started(dir.path(), 3).await;
            world.sync("mac", |b| b.resolutions.push(done)).await
        }
    );
    assert_eq!((answer.status, code(&answer)), (409, "already_decided"));
    let row = &answer.body["request"];
    assert_eq!(row["state"], "denied");
    // The hub does not show the note, nor a signature for it, as what counted.
    assert_eq!(row["resolution"]["note"], Value::Null);
    assert_eq!(row["resolution"]["signed"], Value::Null);
    let again = world.post(&world.phone, &request.id, noted.signed()).await;
    assert_eq!(code(&again), "already_decided");
}

#[tokio::test]
async fn a_device_that_leaves_does_not_reopen_what_is_held() {
    let world = World::new().await;
    let kept = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &kept, Verb::Approve).await;
    let waiting = world.asked_holding("devbox", "strong").await;
    let other = world.signed(&world.phone, &waiting, Verb::Approve, None);
    world.post(&world.phone, &waiting.id, other.signed()).await;
    let (_, command, _) = world.about(&world.phone, &decision, None).await;
    let left = world
        .call(&world.phone, "DELETE", "/v1/devices/self", vec![])
        .await;
    assert_eq!(left.status, 204);
    let list = world
        .call(&world.tablet, "GET", "/v1/requests", vec![])
        .await;
    let state = |id: &str| {
        let list = list.body["requests"].as_array().unwrap();
        list.iter().find(|r| r["id"] == id).unwrap()["state"].clone()
    };
    assert_eq!(state(&kept.id), "submitted");
    assert_eq!(state(&waiting.id), "pending");
    // The take-back still goes out: it can only stop something.
    let answer = world.sync("devbox", |_| {}).await;
    assert_eq!(answer["commands"], json!([command]));
}

#[tokio::test]
async fn late_and_repeated_reports_change_nothing() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &request, Verb::Approve).await;
    let still = held(&world, &decision, HOLD);
    let back = undone(&world, &decision);
    let report = async |r: &cylinder_approval::sync::Resolution| {
        let r = r.clone();
        world.sync("devbox", |b| b.resolutions.push(r)).await
    };
    report(&back).await;
    // A call from before the take-back arrives after it.
    report(&still).await;
    let row = shown(&world, &request).await;
    assert_eq!(
        (&row["state"], &row["resolution"]),
        (&json!("pending"), &Value::Null)
    );
    // The take-back of the old answer does not drop the new one.
    world.advance(1);
    let new = answered(&world, &request, Verb::Approve).await;
    report(&back).await;
    report(&still).await;
    let row = shown(&world, &request).await;
    assert_eq!(row["state"], "submitted");
    assert_eq!(row["resolution"]["signed"], json!(new.signed()));
    let late = held(&world, &new, HOLD);
    report(&counted(&world, &new)).await;
    report(&late).await;
    report(&undone(&world, &new)).await;
    assert_eq!(shown(&world, &request).await["state"], "approved");
}

#[tokio::test]
async fn a_box_that_refuses_a_held_answer_reopens_the_request() {
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    answered(&world, &request, Verb::Approve).await;
    // Its device was removed meanwhile, say.
    let refused = refusal(&request.id, world.now(), &world.phone.id());
    world.sync("devbox", |b| b.resolutions.push(refused)).await;
    let row = shown(&world, &request).await;
    assert_eq!(
        (&row["state"], &row["resolution"]),
        (&json!("pending"), &Value::Null)
    );
    assert_eq!(row["last_refusal"]["message"], "too short");
    assert_eq!(world.sync("devbox", |_| {}).await["decisions"], json!([]));
    // It is open to a new answer, and its deadline counts again.
    world.advance(2 * common::HOUR);
    assert_eq!(shown(&world, &request).await["state"], "expired");
}

#[tokio::test]
async fn a_box_waits_for_a_command_only_while_it_waits() {
    // The state of a command never opens a request: only the box's own word does.
    let world = World::new().await;
    let request = world.asked_holding("devbox", "strong").await;
    let decision = answered(&world, &request, Verb::Approve).await;
    let (id, _, _) = world.about(&world.phone, &decision, None).await;
    let late = result(&id, CommandState::Expired, world.now());
    world.sync("devbox", |b| b.commands.push(late)).await;
    assert_eq!(shown(&world, &request).await["state"], "submitted");
    let waiting = world
        .sync("devbox", |b| {
            b.wait = Some(wait(&request.id, 1));
            b.wait.as_mut().unwrap().holding = Some(decision.digest());
        })
        .await;
    assert_eq!(waiting["commands"], json!([]));
}
