//! Publishing rosters.
mod common;

use common::{World, code, listed, owner};
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::{Signed, Signer, Tier};
use cylinder_hub::serve::{Options, start};

#[tokio::test]
async fn a_foreign_roster_is_refused() {
    let world = World::new().await;
    let foreign = ed25519_from_seed(&[9; 32]);
    let mut roster = world.first_roster(5);
    roster.owner_key = foreign.public_key();
    let refused = world
        .publish_signed(Signed::seal(&roster, &foreign).unwrap().signed())
        .await;
    assert_eq!((refused.status, code(&refused)), (401, "bad_signature"));
    let older = world.publish(&world.first_roster(1)).await;
    assert_eq!(older.status, 200, "the same roster again changes nothing");
    let mut other = world.first_roster(1);
    other.issued_at = 2;
    assert_eq!(code(&world.publish(&other).await), "invalid");

    let kept = world.get("/v1/roster").await;
    let first = Signed::seal(&world.first_roster(1), &owner()).unwrap();
    assert_eq!(kept["roster"]["body_b64"], first.signed().body_b64);
    assert_eq!(kept["boxes"][1]["name"], "devbox");
    assert_eq!(kept["boxes"][1]["fresh"], false);
    assert!(kept["boxes"][1]["summary"].is_null());
}

#[tokio::test]
async fn the_pin_and_the_roster_survive_a_restart() {
    let world = World::new().await;
    let World { hub, dir, .. } = world;
    drop(hub);
    let mut options = Options::new(&dir.path().join("hub"));
    options.owner_key = Some(ed25519_from_seed(&[9; 32]).public_key());
    assert!(start(options.clone()).await.is_err(), "another owner key");
    options.owner_key = Some(owner().public_key());
    let hub = start(options).await.unwrap();
    assert_eq!(hub.hub.roster().unwrap().version, 1);
}

#[tokio::test]
async fn a_changed_roster_shows_in_the_feed() {
    let world = World::new().await;
    let mut roster = world.first_roster(2);
    roster.devices.pop();
    let new = common::Keys::new(20);
    roster.devices.push(listed("new", &new, &[Tier::Word]));
    world.publish(&roster).await.ok().unwrap();
    let feed = world.get("/v1/activity?level=attention").await;
    let actions: Vec<_> = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["device.added", "device.removed", "roster.published"]
    );
}
