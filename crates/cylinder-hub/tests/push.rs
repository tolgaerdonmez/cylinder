//! Pushes to devices, with a stand-in for Apple.
mod common;

use std::io::BufRead as _;
use std::os::unix::fs::PermissionsExt as _;
use std::time::{Duration, Instant};

use common::{
    DAY, HOLD, HOUR, Keys, World, code, held, listed, refusal, resolution, result, roster, undone,
};
use cylinder_approval::sync::{CommandState, DecidedBy, ResolutionState};
use cylinder_approval::{Tier, Verb};
use cylinder_hub::dev::apns::{Received, Reply, StandIn, TEAM};
use cylinder_hub::dev::{Answer, Api};
use cylinder_hub::serve::start;
use serde_json::{Value, json};

const PUSH: &str = "/v1/devices/self/push";
const PHONE: &str = "ab12cd34";
const TABLET: &str = "ef56";

async fn world() -> (World, StandIn) {
    let dir = tempfile::tempdir().unwrap();
    let apple = StandIn::start(&dir.path().join("apple"), false)
        .await
        .unwrap();
    let config = apple.config();
    let world = World::bare(dir, |o| o.push = Some(config)).await;
    let first = world.first_roster(1);
    world.publish(&first).await.ok().unwrap();
    (world, apple)
}

fn target(token: &str) -> Value {
    json!({ "kind": "apns", "token": token, "topic": "dev.example.approver", "environment": "sandbox" })
}

async fn put(world: &World, keys: &Keys, target: &Value) -> Answer {
    let body = target.to_string().into_bytes();
    world.call(keys, "PUT", PUSH, body).await
}

async fn register(world: &World, keys: &Keys, token: &str) {
    let answer = put(world, keys, &target(token)).await;
    assert_eq!(answer.status, 204, "{}", answer.text);
}

/// Long enough for a push that must not come.
async fn quiet() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

async fn offers_push(world: &World) -> bool {
    let info = world.api.call("GET", "/v1/info", &[], vec![]).await;
    info.unwrap().body["features"]["push"] == true
}

fn tokens(pushes: &[Received]) -> Vec<&str> {
    pushes.iter().map(|p| p.token.as_str()).collect()
}

#[tokio::test]
async fn without_a_key_push_is_501() {
    let world = World::new().await;
    assert!(!offers_push(&world).await);
    for method in ["PUT", "DELETE"] {
        let answer = world.call(&world.phone, method, PUSH, vec![]).await;
        assert_eq!((answer.status, code(&answer)), (501, "push_unavailable"));
    }
}

#[tokio::test]
async fn an_alert_is_what_the_contract_says_and_nothing_of_the_request() {
    let (world, apple) = world().await;
    assert!(offers_push(&world).await);
    register(&world, &world.phone, &PHONE.to_uppercase()).await;
    let request = world.asked("devbox", "strong").await;
    let pushes = apple.wait(1).await.unwrap();
    let push = &pushes[0];
    let seq = world.get("/v1/requests").await["requests"][0]["seq"].clone();
    assert_eq!(
        push.payload,
        json!({
            "aps": { "alert": { "title": "cylinder", "body": "A request is waiting" },
                     "mutable-content": 1, "sound": "default", "thread-id": "cylinder-requests",
                     "category": "cylinder.request" },
            "cy": { "v": 1, "topic": "request", "id": request.id, "seq": seq },
        })
    );
    assert_eq!(push.token, PHONE);
    assert_eq!(push.topic, "dev.example.approver");
    assert_eq!(
        (push.kind.as_str(), push.priority.as_str()),
        ("alert", "10")
    );
    assert_eq!(push.collapse_id, request.id);
    assert_eq!(push.expiration, request.expires_at / 1000);
}

#[tokio::test]
async fn only_devices_that_may_decide_and_once() {
    let (world, apple) = world().await;
    let early = world.asked("devbox", "word").await;
    register(&world, &world.phone, PHONE).await;
    register(&world, &world.tablet, TABLET).await;
    quiet().await;
    assert_eq!(apple.calls(), 0, "{} waited when the app came", early.id);

    let strong = world.asked("devbox", "strong").await;
    assert_eq!(tokens(&apple.wait(1).await.unwrap()), [PHONE]);
    world.asked("devbox", "word").await;
    let mut all = apple.wait(3).await.unwrap().split_off(1);
    all.sort_by(|a, b| a.token.cmp(&b.token));
    assert_eq!(tokens(&all), [PHONE, TABLET]);

    // The box hands it in again, and later refuses a decision, so that it waits once more.
    world
        .sync("devbox", |b| b.requests.push(strong.signed().clone()))
        .await;
    world.decide(&world.phone, &strong, Verb::Approve).await;
    let refused = refusal(&strong.id, world.now(), &world.phone.id());
    world.sync("devbox", |b| b.resolutions.push(refused)).await;
    register(&world, &world.phone, PHONE).await;
    quiet().await;
    assert_eq!(apple.calls(), 3);
}

#[tokio::test]
async fn an_undone_request_does_not_alert_again() {
    let (world, apple) = world().await;
    let info = world.get("/v1/info").await;
    assert_eq!(info["features"]["push"], true);
    assert_eq!(info["features"]["undo"], true);
    register(&world, &world.phone, PHONE).await;
    register(&world, &world.tablet, TABLET).await;

    let request = world.asked_holding("devbox", "word").await;
    apple.wait(2).await.unwrap();

    // The phone decides, the box holds it, then confirms the take-back.
    let decision = world.signed(&world.phone, &request, Verb::Deny, None);
    let posted = world
        .post(&world.phone, &request.id, decision.signed())
        .await;
    assert_eq!(posted.ok().unwrap()["state"], "submitted");
    let report = held(&world, &decision, HOLD);
    world.sync("devbox", |b| b.resolutions.push(report)).await;

    let (cmd_id, _, undo) = world.about(&world.phone, &decision, None).await;
    assert_eq!(undo.ok().unwrap()["state"], "queued");
    let done = result(&cmd_id, CommandState::Applied, world.now());
    let back = undone(&world, &decision);
    world
        .sync("devbox", |b| {
            b.resolutions.push(back);
            b.commands.push(done);
        })
        .await;

    let shown = world.get(&format!("/v1/requests/{}", request.id)).await;
    assert_eq!(shown["state"], "pending");
    quiet().await;
    assert_eq!(apple.calls(), 2);

    // Refreshing push registration (same token, new token, or re-registering after delete)
    // must not trigger a second alert for the same pending request.
    register(&world, &world.phone, PHONE).await;
    quiet().await;
    assert_eq!(apple.calls(), 2);

    let refreshed = "0102aabb";
    register(&world, &world.phone, refreshed).await;
    quiet().await;
    assert_eq!(apple.calls(), 2);

    let deleted = world.call(&world.phone, "DELETE", PUSH, vec![]).await;
    assert_eq!(deleted.status, 204);
    let again = "0304ccdd";
    register(&world, &world.phone, again).await;
    quiet().await;
    assert_eq!(apple.calls(), 2);

    // A new request still alerts both devices using the refreshed token.
    let next = world.asked_holding("devbox", "word").await;
    let mut new = apple.wait(4).await.unwrap().split_off(2);
    new.sort_by(|a, b| a.token.cmp(&b.token));
    assert_eq!(tokens(&new), [again, TABLET]);
    assert!(new.iter().all(|p| p.collapse_id == next.id));
    quiet().await;
    assert_eq!(apple.calls(), 4);
}

#[tokio::test]
async fn a_request_that_ends_elsewhere_is_taken_away() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    register(&world, &world.tablet, TABLET).await;
    let request = world.asked("devbox", "word").await;
    apple.wait(2).await.unwrap();
    world.decide(&world.tablet, &request, Verb::Deny).await;
    let mut report = resolution(
        &request.id,
        ResolutionState::Denied,
        DecidedBy::Device,
        world.now(),
    );
    report.device = Some(world.tablet.id());
    world.sync("devbox", |b| b.resolutions.push(report)).await;
    let pushes = apple.wait(3).await.unwrap();
    quiet().await;
    assert_eq!(apple.calls(), 3, "the tablet decided it and needs no word");
    let push = &pushes[2];
    assert_eq!(
        (push.token.as_str(), push.kind.as_str()),
        (PHONE, "background")
    );
    assert_eq!((push.priority.as_str(), push.expiration), ("5", 0));
    assert_eq!(push.collapse_id, request.id);
    assert_eq!(push.payload["aps"], json!({ "content-available": 1 }));
    assert_eq!(push.payload["cy"]["id"], request.id.as_str());
    assert_eq!(push.payload["cy"]["state"], "denied");
}

#[tokio::test]
async fn an_expired_request_is_taken_away_too() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    world.asked("devbox", "word").await;
    apple.wait(1).await.unwrap();
    world.advance(HOUR + 1000);
    apple.reply(Reply::Status(200, Value::Null));
    world.get("/v1/requests").await;
    apple.wait(2).await.unwrap();
}

#[tokio::test]
async fn nobody_hears_of_a_request_that_is_over() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    apple.refuse(503, "Shutdown");
    let request = world.asked("devbox", "word").await;
    apple.wait(1).await.unwrap();
    let report = resolution(
        &request.id,
        ResolutionState::Withdrawn,
        DecidedBy::Requester,
        world.now(),
    );
    world.sync("devbox", |b| b.resolutions.push(report)).await;
    world.advance(HOUR / 2);
    world.asked("devbox", "strong").await;
    let calls = apple.wait(2).await.unwrap();
    quiet().await;
    assert_eq!(apple.calls(), 2);
    assert!(calls.iter().all(|p| p.collapse_id != request.id));
}

#[tokio::test]
async fn it_tries_again_and_gives_up_after_seven_times() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    apple.refuse(503, "Shutdown");
    let request = world.request("devbox", "strong", 7 * DAY);
    world
        .sync("devbox", |b| b.requests.push(request.signed().clone()))
        .await;
    let begin = Instant::now();
    assert_eq!(apple.wait(2).await.unwrap()[0].collapse_id, request.id);
    let pause = begin.elapsed();
    assert!(
        pause > Duration::from_secs(1) && pause < Duration::from_secs(5),
        "{pause:?}"
    );

    // An error on Apple's side: a long pause each time, and seven tries in all.
    let long = world.request("devbox", "strong", 7 * DAY);
    for _ in 0..8 {
        apple.refuse(500, "InternalServerError");
    }
    world
        .sync("devbox", |b| b.requests.push(long.signed().clone()))
        .await;
    for n in 1..=7 {
        apple.wait(2 + n).await.unwrap();
        quiet().await;
        assert_eq!(apple.calls(), 2 + n, "it waits a while");
        world.advance(HOUR);
        // Any change makes the hub look at its clock.
        let next = world.first_roster(1 + u64::try_from(n).unwrap());
        world.publish(&next).await.ok().unwrap();
    }
    quiet().await;
    assert_eq!(apple.calls(), 9);
    // The request itself waits as ever.
    assert_eq!(world.get("/v1/summary").await["pending"], 2);
    let denied = world.decide(&world.phone, &long, Verb::Deny).await;
    assert_eq!(denied.ok().unwrap()["state"], "submitted");
}

#[tokio::test]
async fn a_silent_apple_holds_nobody_up() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    apple.reply(Reply::Silence);
    let begin = Instant::now();
    let request = world.asked("devbox", "strong").await;
    apple.wait(1).await.unwrap();
    let answer = world.decide(&world.phone, &request, Verb::Approve).await;
    assert_eq!(answer.ok().unwrap()["state"], "submitted");
    let took = begin.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[tokio::test]
async fn what_was_due_goes_out_after_a_restart() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    apple.refuse(503, "Shutdown");
    let request = world.asked("devbox", "strong").await;
    apple.wait(1).await.unwrap();
    let World { hub, dir: _dir, .. } = world;
    let options = hub.hub.options.clone();
    drop(hub);
    let _hub = start(options).await.unwrap();
    assert_eq!(apple.wait(2).await.unwrap()[0].collapse_id, request.id);
}

#[tokio::test]
async fn a_token_that_is_gone_is_dropped() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    // Apple saw it gone before this app registered: that was an earlier installation.
    let old = json!({ "reason": "Unregistered", "timestamp": world.now() - HOUR });
    apple.reply(Reply::Status(410, old));
    world.asked("devbox", "strong").await;
    apple.wait(1).await.unwrap();
    world.asked("devbox", "strong").await;
    assert_eq!(apple.wait(2).await.unwrap().len(), 1);

    let now = json!({ "reason": "Unregistered", "timestamp": world.now() + 1000 });
    apple.reply(Reply::Status(410, now));
    world.asked("devbox", "strong").await;
    apple.wait(3).await.unwrap();
    quiet().await;
    world.asked("devbox", "strong").await;
    quiet().await;
    assert_eq!(apple.calls(), 3);
    assert!(offers_push(&world).await);
    register(&world, &world.phone, PHONE).await;
}

#[tokio::test]
async fn a_registration_apple_refuses_is_refused_by_the_hub_too() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    apple.refuse(400, "BadDeviceToken");
    world.asked("devbox", "strong").await;
    apple.wait(1).await.unwrap();
    quiet().await;
    world.asked("devbox", "strong").await;
    quiet().await;
    assert_eq!(apple.calls(), 1);
    // The app hears it when it registers again, as at every connection.
    let again = put(&world, &world.phone, &target(PHONE)).await;
    assert_eq!((again.status, code(&again)), (501, "push_unavailable"));
    assert!(again.text.contains("BadDeviceToken"));
    register(&world, &world.phone, "0102").await;
    world.asked("devbox", "strong").await;
    assert_eq!(tokens(&apple.wait(2).await.unwrap()), ["0102"]);

    apple.refuse(400, "TopicDisallowed");
    world.asked("devbox", "strong").await;
    apple.wait(3).await.unwrap();
    quiet().await;
    assert_eq!(put(&world, &world.phone, &target("0102")).await.status, 501);
    world.advance(DAY + 1000);
    register(&world, &world.phone, "0102").await;
}

#[tokio::test]
async fn a_refused_key_is_not_offered_until_it_works() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    apple.refuse(403, "InvalidProviderToken");
    world.asked("devbox", "strong").await;
    apple.wait(1).await.unwrap();
    quiet().await;
    assert_eq!(apple.calls(), 1);
    assert!(!offers_push(&world).await);
    world.asked("devbox", "strong").await;
    assert_eq!(apple.wait(2).await.unwrap().len(), 1);
    quiet().await;
    assert!(offers_push(&world).await);
    assert_eq!(apple.provider_tokens(), 1);
}

#[tokio::test]
async fn removed_devices_get_nothing() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    register(&world, &world.tablet, TABLET).await;
    let list = vec![listed("phone", &world.phone, &[Tier::Word, Tier::Strong])];
    world.publish(&roster(2, list)).await.ok().unwrap();
    world.asked("devbox", "word").await;
    assert_eq!(tokens(&apple.wait(1).await.unwrap()), [PHONE]);

    let gone = world.call(&world.phone, "DELETE", PUSH, vec![]).await;
    assert_eq!(gone.status, 204);
    world.asked("devbox", "word").await;
    register(&world, &world.phone, PHONE).await;
    let left = world
        .call(&world.phone, "DELETE", "/v1/devices/self", vec![])
        .await;
    assert_eq!(left.status, 204);
    world.asked("devbox", "word").await;
    quiet().await;
    assert_eq!(apple.calls(), 1);
}

#[tokio::test]
async fn one_phone_that_paired_twice_gets_one_push() {
    let (world, apple) = world().await;
    register(&world, &world.phone, PHONE).await;
    register(&world, &world.tablet, PHONE).await;
    world.asked("devbox", "word").await;
    apple.wait(1).await.unwrap();
    quiet().await;
    assert_eq!(apple.calls(), 1);
}

#[tokio::test]
async fn a_registration_is_checked() {
    let (world, _apple) = world().await;
    let mut production = target(PHONE);
    production["environment"] = json!("production");
    let answer = put(&world, &world.phone, &production).await;
    assert_eq!((answer.status, code(&answer)), (501, "push_unavailable"));
    assert!(answer.text.contains("production"), "{}", answer.text);
    for (field, value) in [
        ("kind", "fcm"),
        ("token", "xyz"),
        ("token", "../../v1"),
        ("token", ""),
        ("topic", "a b"),
        ("topic", "a\nb"),
        ("topic", ""),
        ("environment", "test"),
    ] {
        let mut bad = target(PHONE);
        bad[field] = json!(value);
        let answer = put(&world, &world.phone, &bad).await;
        assert_eq!(
            (answer.status, code(&answer)),
            (400, "invalid"),
            "{field} {value}"
        );
    }
}

#[tokio::test]
async fn a_key_others_can_read_is_not_used_and_the_hub_runs() {
    let dir = tempfile::tempdir().unwrap();
    let apple = StandIn::start(dir.path(), false).await.unwrap();
    let write = |name: &str, text: &str, mode: u32| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    };
    let good = std::fs::read_to_string(apple.key_file()).unwrap();
    for path in [
        write("AuthKey_AAAAAAAAA1.p8", &good, 0o644),
        write("AuthKey_AAAAAAAAA2.p8", &good, 0o640),
        write("AuthKey_AAAAAAAAA3.p8", "not a key", 0o600),
        write("key.p8", &good, 0o600),
        dir.path().join("AuthKey_AAAAAAAAA4.p8"),
    ] {
        let mut config = apple.config();
        config.sandbox = Some(path.clone());
        let world = World::with(|o| o.push = Some(config)).await;
        assert!(!offers_push(&world).await, "{}", path.display());
        world.asked("devbox", "strong").await;
        assert_eq!(world.get("/v1/summary").await["pending"], 1);
    }
    let mut config = apple.config();
    config.sandbox = Some(write("AuthKey_AAAAAAAAA5.p8", &good, 0o600));
    let world = World::with(|o| o.push = Some(config.clone())).await;
    assert!(offers_push(&world).await);
    // The stand-in is for tests on this machine: nobody else gets a token made with the key.
    config.server = Some("https://example.com".to_owned());
    let world = World::with(|o| o.push = Some(config)).await;
    assert!(!offers_push(&world).await);
}

/// The program itself, because its log is what is looked at.
#[tokio::test]
async fn the_log_names_neither_a_request_nor_a_device_token() {
    let (mut world, apple) = world().await;
    let log = world.dir.path().join("log");
    let mut hub = std::process::Command::new(env!("CARGO_BIN_EXE_cy-hub"))
        .args(["serve", "--dev", "--listen", "127.0.0.1:0", "--dir"])
        .arg(world.dir.path().join("second"))
        .args(["--push-team", TEAM, "--push-server", &apple.url()])
        .arg("--push-sandbox-key")
        .arg(apple.key_file())
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut line = String::new();
    // Keep the pipe open: the hub prints a second line in dev mode and panics on a broken pipe.
    let mut stdout = std::io::BufReader::new(hub.stdout.take().unwrap());
    stdout.read_line(&mut line).unwrap();
    world.api = Api::new(line.trim().strip_prefix("cy-hub serves ").unwrap()).unwrap();
    let first = world.first_roster(1);
    world.publish(&first).await.ok().unwrap();
    assert!(offers_push(&world).await);
    register(&world, &world.phone, PHONE).await;

    let mut ids = Vec::new();
    apple.refuse(503, "Shutdown");
    apple.refuse(413, &format!("{PHONE} is too large"));
    apple.refuse(403, "InvalidProviderToken");
    apple.refuse(400, "BadDeviceToken");
    for calls in 1..=4 {
        ids.push(world.asked("devbox", "strong").await.id.clone());
        apple.wait(calls).await.unwrap();
        quiet().await;
    }
    let refused = put(&world, &world.phone, &target(PHONE)).await;
    assert_eq!(refused.status, 501);
    // Nobody listens any more: this error of the HTTP client has the address in it.
    register(&world, &world.phone, "0102aabb").await;
    drop(apple);
    ids.push(world.asked("devbox", "strong").await.id.clone());
    tokio::time::sleep(Duration::from_secs(1)).await;
    hub.kill().unwrap();
    hub.wait().unwrap();

    let log = std::fs::read_to_string(&log).unwrap();
    for word in [
        "push is on",
        "InvalidProviderToken",
        "BadDeviceToken",
        "no connection",
    ] {
        assert!(log.contains(word), "{word}: {log}");
    }
    for word in [
        PHONE,
        "0102aabb",
        "/3/device",
        "dev.example",
        "github-worker",
        "bearer",
    ] {
        assert!(!log.contains(word), "{word}: {log}");
    }
    assert!(ids.iter().all(|id| !log.contains(id.as_str())), "{log}");
}
