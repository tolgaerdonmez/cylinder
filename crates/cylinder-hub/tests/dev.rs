//! The development tools against each other.
mod common;

use cylinder_approval::{Platform, Presence, Verb};
use cylinder_hub::dev::box_::{Ask, DevBox};
use cylinder_hub::dev::device::DevDevice;
use cylinder_hub::serve::{Options, start};

#[tokio::test]
async fn dev_box_and_dev_device_loop() {
    let dir = tempfile::tempdir().unwrap();
    let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
    let boxes = DevBox::new(&dir.path().join("box"));
    let names = ["mac:macos".to_owned(), "devbox".to_owned()];
    boxes.init(&hub.url(), None, &names).await.unwrap();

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
    assert!(lines[0].contains("ok for today"), "{lines:?}");
    assert_eq!(decided.unwrap().body["state"], "approved");

    let request = device.request(&id).await.unwrap();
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
