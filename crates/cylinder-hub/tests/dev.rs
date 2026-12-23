//! The development tools against each other.
mod common;

use cylinder_approval::{Constraints, Platform, Presence, Scope, Verb};
use cylinder_hub::dev::box_::{Ask, DevBox};
use cylinder_hub::dev::device::DevDevice;
use cylinder_hub::serve::{Options, start};

#[tokio::test]
async fn dev_box_and_dev_device_loop() {
    let dir = tempfile::tempdir().unwrap();
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let boxes = DevBox::new(&dir.path().join("box"));
    let names = ["mac:macos".to_owned(), "devbox".to_owned()];
    boxes.init(&hub.url(), None, &names, 1000).await.unwrap();

    let offer = boxes.offer(60).await.unwrap();
    let (mut device, offer, words) = DevDevice::claim(
        &dir.path().join("device"),
        &offer.link(),
        "phone",
        Platform::Ios,
        Presence::Biometry,
    )
    .await
    .unwrap();
    let claim = boxes.claimed(&offer).await.unwrap().unwrap();
    assert_eq!(claim.words(), words);
    boxes.confirm(&claim).await.unwrap();
    let roster = device.confirmed(&offer).await.unwrap();
    assert_eq!(roster.devices[0].id, device.id());

    // Agent asks, owner approves on the device, the waiting box applies it.
    let ask = |scenario: &str| Ask {
        scenario: scenario.to_owned(),
        seconds: 600,
        ..Ask::default()
    };
    let id = boxes.request(&ask("parser-fix")).await.unwrap();
    let (state, decided) = tokio::join!(
        boxes.wait(&id),
        device.decide(&id, Verb::Approve, Some("ok for today"))
    );
    let (state, lines) = state.unwrap();
    assert_eq!(state, "approved");
    assert!(lines[0].contains("holding"), "{lines:?}");
    assert!(lines[1].contains("ok for today"), "{lines:?}");
    // The hub answered when the box had it, not when it counted.
    let decided = decided.unwrap().body;
    assert_eq!(decided["state"], "submitted");
    assert!(decided["resolution"]["held"]["left_ms"].is_i64());

    let request = device.request(&id).await.unwrap();
    // A decision is about a request; the id of its grant is a mix-up.
    let mixed_up = device.newest(Some(request.subject.grant.clone())).await;
    assert!(mixed_up.unwrap_err().contains("name its request"));
    assert_eq!(device.newest(Some(id.clone())).await.unwrap(), id);
    let grant = format!("/v1/grants/devbox/{}", request.subject.grant);
    let shown = device.get(&grant).await.unwrap();
    assert_eq!(
        (&shown["state"], &shown["tier"]),
        (&"active".into(), &"strong".into())
    );
    assert_eq!(
        shown["explanation"]["what"],
        request.prompt.explanation.what.as_str()
    );

    assert_eq!(shown["capabilities"][0]["text"], "Change code in acme/lib");

    let end = device.end("devbox", &request.subject.grant);
    let sync = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        boxes.sync_all(false).await.unwrap();
    };
    let (ended, ()) = tokio::join!(end, sync);
    assert_eq!(ended.unwrap().body["state"], "applied");
    assert_eq!(device.get(&grant).await.unwrap()["state"], "ended");

    // Every made-up request can be made, and history seeds a feed.
    for scenario in [
        "read-lib",
        "deploy-key",
        "cluster-admin",
        "workflow",
        "issues",
    ] {
        let id = boxes.request(&ask(scenario)).await.unwrap();
        device.request(&id).await.unwrap();
    }
    boxes.seed(None).await.unwrap();
    let feed = device.get("/v1/activity").await.unwrap();
    let text = feed.to_string();
    assert!(text.contains("rollup") && !text.contains("box.audit_gap"));
}

#[tokio::test]
async fn dev_device_decides_with_a_scope() {
    let dir = tempfile::tempdir().unwrap();
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let boxes = DevBox::new(&dir.path().join("box"));
    let names = ["devbox".to_owned()];
    boxes.init(&hub.url(), None, &names, 0).await.unwrap();
    let offer = boxes.offer(60).await.unwrap();
    let home = dir.path().join("device");
    let (mut device, offer, _) = DevDevice::claim(
        &home,
        &offer.link(),
        "phone",
        Platform::Ios,
        Presence::Biometry,
    )
    .await
    .unwrap();
    let claim = boxes.claimed(&offer).await.unwrap().unwrap();
    boxes.confirm(&claim).await.unwrap();
    device.confirmed(&offer).await.unwrap();

    boxes.grant(None, 1).await.unwrap();
    let parent = device.get("/v1/grants").await.unwrap()["grants"][0].clone();
    let parent_id = parent["id"].as_str().unwrap().to_owned();
    let command = ["git", "push", "origin", "fix"].map(str::to_owned).to_vec();

    // No scope is one run.
    for (scope, stored) in [
        (Some(Scope::Job), "job"),
        (Some(Scope::Once), "once"),
        (None, "once"),
    ] {
        let ask = Ask {
            parent: Some(parent_id.clone()),
            command: command.clone(),
            seconds: 600,
            ..Ask::default()
        };
        let ask = Ask {
            scenario: "parser-fix".to_owned(),
            ..ask
        };
        let id = boxes.request(&ask).await.unwrap();
        let request = device.request(&id).await.unwrap();
        assert_eq!(request.subject.command.as_ref(), Some(&command));
        assert!(request.subject.offers(Scope::Once) && request.subject.offers(Scope::Job));
        let constraints = scope.map(|scope| Constraints {
            scope: Some(scope),
            ..Constraints::default()
        });
        let signed = device
            .sign_decision(&request, Verb::Approve, None, constraints, false)
            .unwrap();
        let (answer, ()) = tokio::join!(device.post_decision(&id, &signed), async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            boxes.sync_all(false).await.unwrap();
        });
        assert_eq!(answer.unwrap().status, 200);
        let path = format!("/v1/grants/devbox/{}", request.subject.grant);
        let shown = device.get(&path).await.unwrap();
        assert_eq!(
            (&shown["state"], &shown["scope"]),
            (&"active".into(), &stored.into())
        );
        assert_eq!(shown["parent_grant"], parent_id.as_str());
        assert_eq!(shown["command"], serde_json::json!(command));
        let life = shown["max_expires_at"].as_i64().unwrap() - shown["issued_at"].as_i64().unwrap();
        assert_eq!(
            life <= request.subject.once_ttl_ms.unwrap(),
            stored == "once"
        );
    }

    // A request that offers no scope refuses one, and stays pending.
    let ask = Ask {
        scenario: "cluster-admin".to_owned(),
        seconds: 600,
        ..Ask::default()
    };
    let id = boxes.request(&ask).await.unwrap();
    let request = device.request(&id).await.unwrap();
    assert!(request.subject.scopes.is_none());
    let job = Constraints {
        scope: Some(Scope::Job),
        ..Constraints::default()
    };
    let signed = device
        .sign_decision(&request, Verb::Approve, None, Some(job), false)
        .unwrap();
    let answer = device.post_decision(&id, &signed).await.unwrap();
    assert!(answer.status >= 400, "{}", answer.body);
    let list = device.get("/v1/requests").await.unwrap();
    assert_eq!(list["requests"][0]["id"], id.as_str());
}

#[tokio::test]
async fn dev_device_approves_in_part() {
    let dir = tempfile::tempdir().unwrap();
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let boxes = DevBox::new(&dir.path().join("box"));
    let names = ["devbox".to_owned()];
    boxes.init(&hub.url(), None, &names, 0).await.unwrap();
    let offer = boxes.offer(60).await.unwrap();
    let (mut device, offer, _) = DevDevice::claim(
        &dir.path().join("device"),
        &offer.link(),
        "phone",
        Platform::Ios,
        Presence::Biometry,
    )
    .await
    .unwrap();
    let claim = boxes.claimed(&offer).await.unwrap().unwrap();
    boxes.confirm(&claim).await.unwrap();
    device.confirmed(&offer).await.unwrap();
    let ask = |scenario: &str| Ask {
        scenario: scenario.to_owned(),
        seconds: 600,
        ..Ask::default()
    };
    let part = |capabilities: &[&str]| {
        Some(Constraints {
            capabilities: Some(capabilities.iter().map(|c| (*c).to_owned()).collect()),
            ..Constraints::default()
        })
    };
    let read = [
        "github:acme/lib#contents=read",
        "github:acme/lib#metadata=read",
    ];

    let id = boxes.request(&ask("release")).await.unwrap();
    let request = device.request(&id).await.unwrap();
    assert_eq!(request.subject.partial.as_ref().unwrap().required.len(), 2);
    // The hub refuses what breaks the rules, and the request waits on.
    for wrong in [
        &read[..1],
        &read[1..],
        &["github:acme/lib#contents=write", read[1]],
    ] {
        let signed = device
            .sign_decision(&request, Verb::Approve, None, part(wrong), false)
            .unwrap();
        let answer = device.post_decision(&id, &signed).await.unwrap();
        assert!(answer.status >= 400, "{wrong:?}: {}", answer.body);
    }
    let signed = device
        .sign_decision(&request, Verb::Approve, None, part(&read), false)
        .unwrap();
    let (answer, ()) = tokio::join!(device.post_decision(&id, &signed), async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        boxes.sync_all(false).await.unwrap();
    });
    assert_eq!(answer.unwrap().status, 200);
    let path = format!("/v1/grants/devbox/{}", request.subject.grant);
    let shown = device.get(&path).await.unwrap();
    assert_eq!(
        (&shown["state"], &shown["mode"]),
        (&"active".into(), &"app-bot".into())
    );
    assert_eq!(shown["repos"], serde_json::json!(["acme/lib"]));
    assert_eq!(shown["capabilities"].as_array().unwrap().len(), 2);
    assert_eq!(shown["refused"].as_array().unwrap().len(), 4);
    assert!(shown["decided_at"].is_i64());

    // One capability: there is nothing to pick.
    let id = boxes.request(&ask("issues")).await.unwrap();
    let request = device.request(&id).await.unwrap();
    assert!(request.subject.partial.is_none());
    let whole = part(&["github:acme/app#issues=write"]);
    let signed = device
        .sign_decision(&request, Verb::Approve, None, whole, false)
        .unwrap();
    let answer = device.post_decision(&id, &signed).await.unwrap();
    assert!(answer.status >= 400, "{}", answer.body);
}

/// A box called `devbox` that holds answers for `hold_ms`, and a paired device.
async fn paired(dir: &std::path::Path, hub: &str, hold_ms: i64) -> (DevBox, DevDevice) {
    let boxes = DevBox::new(&dir.join("box"));
    let names = ["devbox".to_owned()];
    boxes.init(hub, None, &names, hold_ms).await.unwrap();
    let offer = boxes.offer(60).await.unwrap();
    let (mut device, offer, _) = DevDevice::claim(
        &dir.join("device"),
        &offer.link(),
        "phone",
        Platform::Ios,
        Presence::Biometry,
    )
    .await
    .unwrap();
    let claim = boxes.claimed(&offer).await.unwrap().unwrap();
    boxes.confirm(&claim).await.unwrap();
    device.confirmed(&offer).await.unwrap();
    (boxes, device)
}

/// Syncs the box a moment after `call` was made, as `dev box run` does.
async fn synced<T>(boxes: &DevBox, call: impl Future<Output = T>) -> T {
    let (out, ()) = tokio::join!(call, async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        boxes.sync_all(false).await.unwrap();
    });
    out
}

#[tokio::test]
async fn an_answer_is_held_and_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let (boxes, device) = paired(dir.path(), &hub.url(), 2000).await;
    let refused = DevBox::new(&dir.path().join("x"))
        .init(&hub.url(), None, &["x".to_owned()], 500)
        .await;
    assert!(refused.unwrap_err().contains("--hold-ms"));
    let ask = Ask {
        scenario: "parser-fix".to_owned(),
        seconds: 600,
        ..Ask::default()
    };
    let id = boxes.request(&ask).await.unwrap();
    let path = format!("/v1/requests/{id}");
    assert_eq!(device.request(&id).await.unwrap().hold_ms, Some(2000));
    assert!(device.about(&id, None).await.is_err(), "nothing to undo");

    let answer = synced(&boxes, device.decide(&id, Verb::Approve, None)).await;
    let answer = answer.unwrap().body;
    assert!(answer["resolution"]["held"]["left_ms"].as_i64().unwrap() <= 2000);
    let longer = device.about(&id, Some(60_000)).await.unwrap();
    assert_eq!(longer.status, 400, "an approval is not held longer");
    assert!(boxes.decide(None, "denied", "orchestrator").await.is_err());
    let undone = synced(&boxes, device.about(&id, None)).await.unwrap();
    assert_eq!(undone.body["state"], "applied", "{}", undone.body);
    let row = device.get(&path).await.unwrap();
    assert_eq!(row["state"], "pending");
    assert!(row["resolution"].is_null());
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    boxes.sync_all(false).await.unwrap();
    assert_eq!(device.get(&path).await.unwrap()["state"], "pending");
    let feed = device.get("/v1/activity").await.unwrap().to_string();
    assert!(feed.contains("answer taken back"), "{feed}");
    assert!(!feed.contains("box.audit_gap"));

    // A denial can be held longer, and a note follows it.
    synced(&boxes, device.decide(&id, Verb::Deny, None))
        .await
        .unwrap();
    let longer = synced(&boxes, device.about(&id, Some(60_000)))
        .await
        .unwrap();
    assert_eq!(longer.body["state"], "applied", "{}", longer.body);
    let left = device.get(&path).await.unwrap()["resolution"]["held"]["left_ms"].clone();
    assert!(left.as_i64().unwrap() > 30_000, "{left}");
    let noted = device.decide(&id, Verb::Deny, Some("use the reader"));
    let noted = synced(&boxes, noted).await.unwrap().body;
    assert!(noted["resolution"]["held"]["left_ms"].as_i64().unwrap() <= 2000);
    let (state, _) = boxes.wait(&id).await.unwrap();
    assert_eq!(state, "denied");
    let row = device.get(&path).await.unwrap();
    assert_eq!(row["state"], "denied");
    assert_eq!(row["resolution"]["note"], "use the reader");
    let late = device.about(&id, None).await.unwrap();
    assert_eq!(late.status, 409);
    assert_eq!(late.body["error"]["code"], "not_held");
}

#[tokio::test]
async fn an_older_box_has_no_undo() {
    let dir = tempfile::tempdir().unwrap();
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let (boxes, device) = paired(dir.path(), &hub.url(), 0).await;
    let ask = Ask {
        scenario: "issues".to_owned(),
        seconds: 600,
        ..Ask::default()
    };
    let id = boxes.request(&ask).await.unwrap();
    assert!(device.request(&id).await.unwrap().hold_ms.is_none());
    let answer = device.decide(&id, Verb::Approve, None).await.unwrap();
    assert_eq!(answer.body["state"], "submitted");
    let refused = device.about(&id, None).await.unwrap();
    assert_eq!(refused.status, 400, "{}", refused.body);
    boxes.sync_all(false).await.unwrap();
    let row = device.get(&format!("/v1/requests/{id}")).await.unwrap();
    assert_eq!(row["state"], "approved");
}
