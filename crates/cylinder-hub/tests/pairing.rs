//! Pairing through the hub, which never sees the secret.
mod common;

use common::{Keys, World, box_key, code, listed, number};
use cylinder_approval::pairing::{
    BoxPairing, Claim, NewDevice, Offer, PairingAction, RejectReason, Secret,
};
use cylinder_approval::{Platform, Presence, Signed, Signer, Tier};
use cylinder_hub::dev::Answer;
use serde_json::json;

fn offer(world: &World) -> Offer {
    Offer {
        id: format!("pr_{}", number()),
        secret: Secret([7; 32]),
        owner: common::owner().public_key().fingerprint(),
        expires_at: world.now() + 300_000,
        hub: world.hub.url(),
    }
}

async fn act(world: &World, name: &str, offer: &Offer, action: PairingAction) -> Answer {
    let body = BoxPairing {
        v: 1,
        box_name: name.to_owned(),
        time: world.now(),
        nonce: format!("{:032x}", number()),
        pairing: offer.id.clone(),
        action,
        expires_at: (action == PairingAction::Open).then_some(offer.expires_at),
        wait_s: (action == PairingAction::Poll).then_some(0),
        reason: (action == PairingAction::Reject).then_some(RejectReason::Declined),
    };
    let signed = Signed::seal(&body, &box_key(name)).unwrap();
    let bytes = serde_json::to_vec(signed.signed()).unwrap();
    let target = format!("/v1/box/pairings/{}", offer.id);
    world.api.call("POST", &target, &[], bytes).await.unwrap()
}

async fn claim(world: &World, offer: &Offer, keys: &Keys) -> (Vec<u8>, Answer) {
    let device = NewDevice {
        name: "new phone".to_owned(),
        platform: Platform::Ios,
        model: None,
        kem_key: None,
        presence: Presence::Biometry,
    };
    let claim = Claim::new(offer, device, &keys.0, &keys.1).unwrap();
    let body = serde_json::to_vec_pretty(&claim).unwrap();
    let target = format!("/v1/pair/{}/claim", offer.id);
    let answer = world.api.call("POST", &target, &[], body.clone()).await;
    (body, answer.unwrap())
}

#[tokio::test]
async fn one_claim_per_offer() {
    let world = World::new().await;
    let offer = offer(&world);
    let (first, second) = (Keys::new(20), Keys::new(22));
    let (_, early) = claim(&world, &offer, &first).await;
    assert_eq!(early.status, 404);
    let open = act(&world, "mac", &offer, PairingAction::Open).await;
    assert_eq!(open.body["state"], "open");
    let twice = act(&world, "mac", &offer, PairingAction::Open).await;
    assert_eq!((twice.status, code(&twice)), (409, "already_decided"));

    let (body, claimed) = claim(&world, &offer, &first).await;
    assert_eq!(
        claimed.body,
        json!({ "device_id": first.id(), "state": "claimed" })
    );
    let (_, late) = claim(&world, &offer, &second).await;
    assert_eq!((late.status, code(&late)), (409, "already_decided"));

    // The box gets the claim byte for byte, another box gets nothing.
    let polled = act(&world, "mac", &offer, PairingAction::Poll).await;
    assert_eq!(polled.body["state"], "claimed");
    assert!(polled.text.contains(std::str::from_utf8(&body).unwrap()));
    let other = act(&world, "devbox", &offer, PairingAction::Poll).await;
    assert_eq!(other.status, 404);

    let target = format!("/v1/pair/{}", offer.id);
    let waiting = world.call(&first, "GET", &target, vec![]).await;
    assert_eq!(waiting.body["state"], "claimed");
    let foreign = world.call(&second, "GET", &target, vec![]).await;
    assert_eq!(code(&foreign), "unauthenticated");

    // Only a roster with the claimed keys confirms.
    let mut roster = world.first_roster(2);
    roster
        .devices
        .push(listed("new phone", &first, &[Tier::Word]));
    let target = format!("{target}?wait=20");
    let (confirmed, published) = tokio::join!(
        world.call(&first, "GET", &target, vec![]),
        world.publish(&roster)
    );
    assert_eq!(published.status, 200);
    assert_eq!(confirmed.body["state"], "confirmed");
    assert_eq!(confirmed.body["owner_key"], json!(roster.owner_key));
    assert_eq!(
        world
            .call(&first, "GET", "/v1/summary", vec![])
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn a_rejected_or_late_claim_is_told_so() {
    let world = World::new().await;
    let keys = Keys::new(20);
    let first = offer(&world);
    act(&world, "mac", &first, PairingAction::Open).await;
    claim(&world, &first, &keys).await;
    act(&world, "mac", &first, PairingAction::Reject).await;
    let target = format!("/v1/pair/{}", first.id);
    let told = world.call(&keys, "GET", &target, vec![]).await;
    assert_eq!(told.body["state"], "rejected");
    let (_, again) = claim(&world, &first, &Keys::new(22)).await;
    assert_eq!((again.status, code(&again)), (403, "pairing_rejected"));

    let second = offer(&world);
    act(&world, "mac", &second, PairingAction::Open).await;
    world.advance(301_000);
    let (_, late) = claim(&world, &second, &keys).await;
    assert_eq!((late.status, code(&late)), (410, "expired"));
}
