//! Starting the hub and `GET /v1/info`.
mod common;

use std::os::unix::fs::PermissionsExt;

use common::World;
use cylinder_hub::dev::Api;
use cylinder_hub::serve::{Options, start};

#[tokio::test]
async fn info_names_the_scope_and_partial_features() {
    let dir = tempfile::tempdir().unwrap();
    let world = World::bare(dir, |_| {}).await;
    let info = world.api.call("GET", "/v1/info", &[], vec![]).await;
    let features = info.unwrap().body["features"].clone();
    assert_eq!(
        (&features["scope"], &features["partial"]),
        (&true.into(), &true.into())
    );
}

#[tokio::test]
async fn starts_in_an_empty_folder() {
    let world = World::bare(tempfile::tempdir().unwrap(), |_| {}).await;
    let info = world
        .api
        .call("GET", "/v1/info", &[], vec![])
        .await
        .unwrap();
    assert_eq!(info.status, 200);
    assert_eq!(info.body["protocols"][0], "cylinder-hub/1");
    assert_eq!(info.body["features"]["push"], false);
    assert!(info.body["owner_key_fingerprint"].is_null());
    let unknown = world.api.call("GET", "/v2/x", &[], vec![]).await.unwrap();
    assert_eq!((unknown.status, common::code(&unknown)), (404, "not_found"));
    let method = world
        .api
        .call("POST", "/v1/info", &[], vec![])
        .await
        .unwrap();
    assert_eq!((method.status, common::code(&method)), (405, "invalid"));
}

#[tokio::test]
async fn info_over_a_socket() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.sock");
    let mut options = Options::new(&dir.path().join("hub"));
    options.socket = Some(path.clone());
    let hub = start(options.clone()).await.unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mut answers = Vec::new();
    for address in [hub.url(), format!("unix:{}", path.display())] {
        let api = Api::new(&address).unwrap();
        let answer = api.call("GET", "/v1/info", &[], vec![]).await.unwrap();
        answers.push(answer.ok().unwrap()["hub_id"].clone());
    }
    assert_eq!(answers[0], answers[1]);
    assert!(start(options.clone()).await.is_err(), "the socket is taken");
    drop(hub);
    // A socket left behind by a hub that died is replaced.
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    start(options).await.unwrap();
}

#[tokio::test]
async fn refuses_other_addresses_and_cylinders_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = Options::new(&dir.path().join("hub"));
    options.listen = Some("0.0.0.0:0".parse().unwrap());
    assert!(start(options).await.unwrap_err().contains("loopback"));
    std::fs::write(dir.path().join("cylinder.db"), "").unwrap();
    let refused = start(Options::new(dir.path())).await.unwrap_err();
    assert!(refused.contains("cylinder's state"));
}

/// The database a hub made before decisions were held, with a request and a command in it.
#[tokio::test]
async fn an_older_database_gets_the_new_columns() {
    let world = World::new().await;
    let request = world.asked("devbox", "strong").await;
    let World { dir, hub, .. } = world;
    drop(hub);
    let file = dir.path().join("hub/hub.db");
    let old = rusqlite::Connection::open(&file).unwrap();
    old.execute_batch(
        "ALTER TABLE requests DROP COLUMN held_decision;
         ALTER TABLE requests DROP COLUMN held_until;
         ALTER TABLE commands DROP COLUMN request;
         DROP TABLE undone;",
    )
    .unwrap();
    drop(old);
    for _ in 0..2 {
        let hub = start(Options::new(&dir.path().join("hub"))).await.unwrap();
        drop(hub);
    }
    let world = World::bare(dir, |_| {}).await;
    let row = world.get(&format!("/v1/requests/{}", request.id)).await;
    assert_eq!(row["state"], "pending");
}
