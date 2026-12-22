//! keychain-default: owner-only actions confirmed by the owner's presence (Touch ID or the
//! account password) on a Mac whose Keychain root holds the owner key. The prompt sits behind
//! the `Presence` seam, so these tests answer it with a fake and no dialog appears; the binary
//! runs with `CYLINDER_NO_TTY`, where no prompt is ever shown.

mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use cylinder::grant::{self, State};
use cylinder::presence::{Fixed, PresenceError};
use support::Env;

/// A strong-pending grant on a box whose marker says the Keychain holds the owner key. Only the
/// marker decides the factor, so no keychain is needed (and this runs on Linux too).
fn presence_box() -> (Env, String) {
    let env = Env::new();
    std::fs::write(
        env.config.join("cylinder.toml"),
        std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap()
            + "\n[profiles.deployer]\ncapabilities = [\"deploy:web#run\"]\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "deployer"], 3);
    assert_eq!(v["needs"], "strong");
    let root = env.state.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let marker = root.join("keychain.json");
    std::fs::write(
        &marker,
        serde_json::json!({
            "version": 2,
            "keychain": null,
            "service": "cylinder",
            "account": env.state.display().to_string(),
            "owner_signing": true,
        })
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
    (env, v["grant"].as_str().unwrap().to_owned())
}

#[test]
fn the_marker_picks_the_factor() {
    let env = Env::new();
    assert!(!grant::approve::uses_presence(&env.app()).unwrap());
    let (env, _) = presence_box();
    assert!(grant::approve::uses_presence(&env.app()).unwrap());
}

#[test]
fn a_confirmed_prompt_approves_with_the_presence_factor() {
    let (env, g) = presence_box();
    let fake = Arc::new(Fixed::confirm());
    let app = env.app().with_presence(fake.clone());
    let r = grant::approve::approve_strong(&app, &g).unwrap();
    assert_eq!(r.json["state"], "approved");
    let asked = fake.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].starts_with(&format!("approve grant {g}: ")),
        "{asked:?}"
    );
    let journal = app.journal().unwrap();
    let got = grant::get(&journal, &g).unwrap();
    assert_eq!(got.factor.as_deref(), Some(grant::approve::PRESENCE_FACTOR));
    assert!(env.audit().iter().any(|a| a["action"] == "grant.approved"
        && a["subject"] == g.as_str()
        && a["data"]["factor"] == "macos-presence"));
    // Approved once: a second call refuses before any prompt.
    let e = grant::approve::approve_strong(&app, &g).unwrap_err();
    assert_eq!(e.code, "approval.not_pending");
    assert_eq!(fake.asked().len(), 1);
}

#[test]
fn a_declined_prompt_leaves_the_grant_pending() {
    let (env, g) = presence_box();
    let app = env
        .app()
        .with_presence(Arc::new(Fixed::new(Err(PresenceError::Declined(
            "cancelled".to_owned(),
        )))));
    let e = grant::approve::approve_strong(&app, &g).unwrap_err();
    assert_eq!(e.code, "approval.not_confirmed");
    let journal = app.journal().unwrap();
    assert_eq!(grant::get(&journal, &g).unwrap().state, State::Pending);
}

#[test]
fn no_prompt_means_pending_with_a_presence_hint() {
    let (env, g) = presence_box();
    let app = env
        .app()
        .with_presence(Arc::new(Fixed::new(Err(PresenceError::Unavailable(
            "no GUI session".to_owned(),
        )))));
    let r = grant::approve::approve_strong(&app, &g).unwrap();
    assert_eq!(r.json["state"], "pending");
    assert_eq!(r.json["reason"], "no presence prompt");
    let journal = app.journal().unwrap();
    assert_eq!(grant::get(&journal, &g).unwrap().state, State::Pending);

    // The binary: CYLINDER_NO_TTY shows no prompt, exit 3, and the hint names Touch ID rather
    // than a terminal passphrase.
    let out = env.cy().args(["approve", &g]).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", support::show(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Touch ID"), "{text}");
    assert!(!text.contains("at a terminal"), "{text}");
    let (status, v, _) = env.json(&["approve", &g]);
    assert_eq!(status, Some(3));
    assert_eq!(v["reason"], "no presence prompt");
}

#[test]
fn the_owner_decides_a_word_grant_too() {
    let (env, _) = presence_box();
    let g = env.grant(&["w2", "--repo", "acme/app", "--repo", "acme/lib"], 3);
    assert_eq!(g["needs"], "word");
    let g = g["grant"].as_str().unwrap();
    let app = env.app().with_presence(Arc::new(Fixed::confirm()));
    let r = grant::approve::approve_strong(&app, g).unwrap();
    assert_eq!(r.json["state"], "approved");
    assert_eq!(r.json["decided_by"], "local-presence");
    // The first decision counts.
    let (_, e, _) = env.json(&["approve", g, "--reason", "mine"]);
    assert_eq!(e["error"]["code"], "approval.not_pending");
}

#[test]
fn a_reason_is_not_enough_for_strong() {
    let (env, g) = presence_box();
    let (status, _, _) = env.json(&["approve", &g, "--reason", "yes"]);
    assert_eq!(status, Some(3));
}
