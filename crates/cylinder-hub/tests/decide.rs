//! Decisions and commands on their way to a box.
mod common;

use std::path::Path;
use std::time::Duration;

use common::{World, code, grant, refusal, resolution, result};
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
