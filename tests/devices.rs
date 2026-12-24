//! Setting remote approvals up, and pairing and removing approver devices, against a hub in
//! memory. The owner key and the prompt are fakes; no Keychain, no dialog.

mod approval_support;
mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};

use approval_support::{Phone, TestOwner, World};
use cylinder::approval::carrier::Carrier as _;
use cylinder::approval::owner::{
    self, InitOptions, OffOptions, OwnerKey as _, PairEnd, PairOptions,
};
use cylinder::approval::sync::{sync_call, sync_in, sync_out};
use cylinder::approval::{self, Scope, store};
use cylinder::approvals_cli;
use cylinder::clock::{Clock as _, MINUTE};
use cylinder::device_cli;
use cylinder::grant::{self, DecidedBy, State};
use cylinder_approval::pairing::{Claim, Offer, RejectReason, Secret};
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::{Platform, Presence, Roster, Signer as _, Tier, b64_encode};
use cylinder_hub::dev::apns::StandIn;
use cylinder_hub::serve::{Options, start};
use serde_json::{Value, json};

fn roster(w: &World) -> Roster {
    store::roster(&w.app).unwrap().unwrap().into_body()
}

/// Pairs with a device that answers the link with `claim`, and returns the end and the steps as
/// `--json` prints them.
async fn pair(
    w: &World,
    key: &TestOwner,
    options: &PairOptions,
    mut claim: impl FnMut(&str) -> Option<Claim> + Send + 'static,
) -> (PairEnd, Vec<Value>) {
    let steps: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = steps.clone();
    let screen = key.screen.clone();
    w.hub.with(|s| {
        s.pairing = None;
        s.rejected = None;
        s.on_poll = Some(Box::new(move || {
            let link = seen.lock().unwrap()[0]["link"].as_str().unwrap().to_owned();
            let claim = claim(&link);
            *screen.lock().unwrap() = claim.as_ref().map(|c| c.words().join(" "));
            claim
        }));
    });
    let mut show = |step: &owner::Step| {
        let line = serde_json::to_value(step).unwrap();
        steps.lock().unwrap().push(line);
    };
    let end = owner::pair(
        &w.app,
        key,
        &w.hub,
        options,
        &mut show,
        std::future::pending(),
    )
    .await
    .unwrap();
    let steps = steps.lock().unwrap().clone();
    (end, steps)
}

fn step<'a>(steps: &'a [Value], name: &str) -> &'a Value {
    steps
        .iter()
        .find(|s| s["step"] == name)
        .unwrap_or_else(|| panic!("no step {name}: {steps:?}"))
}

fn phone_claim(n: u8, name: &'static str) -> impl FnMut(&str) -> Option<Claim> + Send + 'static {
    move |link| Some(Phone::new(n).claim(link, name, Platform::Ios, Presence::Biometry))
}

// Setup

#[tokio::test]
async fn init_writes_roster_one() {
    let w = World::plain();
    w.init();
    let held = roster(&w);
    assert_eq!(held.version, 1);
    assert_eq!(held.owner_key, w.owner.public().unwrap());
    assert_eq!(held.hub.urls, ["https://mac.example.ts.net:8443"]);
    assert_eq!(held.devices, []);
    let me = store::Me::load(&w.app).unwrap().unwrap();
    assert_eq!(held.boxes.len(), 1);
    assert_eq!(
        (held.boxes[0].name.as_str(), &held.boxes[0].key),
        ("mac", &me.public())
    );
    assert!(!held.boxes[0].enforced);
    let asked = w.owner.presence.asked();
    assert_eq!(
        asked,
        ["turn on remote approvals with the hub at https://mac.example.ts.net:8443"]
    );
    let key = std::fs::metadata(w.env.state.join("approval.key")).unwrap();
    assert_eq!(key.permissions().mode() & 0o777, 0o600);
    // The hub was not there; the next sync publishes the roster.
    w.sync().await;
    assert_eq!(w.hub.with(|s| s.roster.as_ref().unwrap().version), 1);
    let calls = w.hub.with(|s| s.calls.clone());
    assert_eq!(calls, ["/v1/box/roster", "/v1/box/sync"]);
    // Again with another address: the next version, the same box.
    let options = InitOptions {
        hub_urls: vec!["https://other.example.ts.net".to_owned()],
        local_url: Some("unix:/tmp/hub.sock".to_owned()),
    };
    owner::init(&w.app, &w.owner, &options).unwrap();
    let moved = roster(&w);
    assert_eq!((moved.version, &moved.boxes), (2, &held.boxes));
    assert_eq!(moved.hub.urls, options.hub_urls);
}

#[test]
fn init_needs_the_owner_key() {
    let w = World::plain();
    let (code, v, _) = w.env.json(&[
        "approvals",
        "init",
        "--hub-url",
        "https://mac.example.ts.net",
    ]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "approval.no_owner_key");
    // The owner says no.
    let options = InitOptions {
        hub_urls: vec!["https://mac.example.ts.net".to_owned()],
        local_url: None,
    };
    let e = owner::init(&w.app, &TestOwner::declining(), &options).unwrap_err();
    assert_eq!(e.code, "approval.not_confirmed");
    for file in ["approval.key", "roster.json"] {
        assert!(!w.env.state.join(file).exists(), "{file}");
    }
}

#[test]
fn init_with_a_sealed_owner_key() {
    let w = World::plain();
    let secret = "correct horse battery staple";
    let passphrase = cylinder::secrets::value::Value::new(secret.to_owned());
    std::fs::create_dir_all(&w.env.state).unwrap();
    cylinder::secrets::identity::create_owner_key(&w.env.state, &passphrase).unwrap();
    let file = w.env.dir.path().join("pass");
    std::fs::write(&file, format!("{secret}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let args = [
        "approvals",
        "init",
        "--hub-url",
        "http://127.0.0.1:9",
        "--passphrase-file",
        file.to_str().unwrap(),
    ];
    let (code, v, out) = w.env.json(&args);
    assert_eq!(code, Some(0), "{}", support::show(&out));
    assert_eq!(v["roster_version"], 1);
    assert!(v["note"].as_str().unwrap().contains("next sync"));
    let (code, v, _) = w.env.json(&["device", "list"]);
    assert_eq!((code, v["devices"].as_array().unwrap().len()), (Some(0), 0));
}

#[tokio::test]
async fn status_says_advisory_without_separation() {
    let w = World::plain();
    let off = approvals_cli::status(&w.app).await.unwrap();
    assert_eq!(off.json["enabled"], false);
    // A port nobody listens on.
    let options = InitOptions {
        hub_urls: vec!["http://127.0.0.1:9".to_owned()],
        local_url: None,
    };
    owner::init(&w.app, &w.owner, &options).unwrap();
    let phone = Phone::new(1).entry("phone", Presence::Biometry, &[Tier::Word, Tier::Strong]);
    w.publish(|r| r.devices.push(phone));
    let on = approvals_cli::status(&w.app).await.unwrap();
    for part in [
        "roster: version 2",
        "device phone: ios",
        "box mac:",
        "advisory",
        "hub: http://127.0.0.1:9",
        "devices and remote boxes cannot reach the hub",
        "approvals on this box are advisory",
    ] {
        assert!(on.text.contains(part), "{part}: {}", on.text);
    }
    assert_eq!(on.json["enforced"], false);
    assert_eq!(on.json["reachable_by_others"], false);
}

#[tokio::test]
async fn status_says_whether_the_hub_pushes() {
    let dir = tempfile::tempdir().unwrap();
    let apple = StandIn::start(&dir.path().join("apple"), false)
        .await
        .unwrap();
    for (push, line) in [
        (None, "answers, push is off"),
        (Some(apple.config()), "answers, push is on"),
    ] {
        let is_on = push.is_some();
        let mut options = Options::new(&dir.path().join(format!("hub {is_on}")));
        options.push = push;
        let hub = start(options).await.unwrap();
        let w = World::plain();
        let options = InitOptions {
            hub_urls: vec![hub.url()],
            local_url: None,
        };
        owner::init(&w.app, &w.owner, &options).unwrap();
        let status = approvals_cli::status(&w.app).await.unwrap();
        assert!(status.text.contains(line), "{}", status.text);
        assert_eq!(status.json["hub"][0]["push"], is_on);
    }
}

// Pairing

#[tokio::test]
async fn pair_prints_a_link() {
    let w = World::new();
    let (_, steps) = pair(
        &w,
        &w.owner,
        &PairOptions::default(),
        phone_claim(5, "tablet"),
    )
    .await;
    let offer = &steps[0];
    assert_eq!(offer["step"], "offer");
    let link = offer["link"].as_str().unwrap();
    let parsed = Offer::parse(link).unwrap();
    assert_eq!(offer["id"], parsed.id.as_str());
    assert_eq!(offer["expires_at"], parsed.expires_at);
    assert_eq!(parsed.expires_at, w.clock.now_ms() + 10 * MINUTE);
    assert_eq!(parsed.owner, w.owner.public().unwrap().fingerprint());
    assert_eq!(parsed.hub, "https://mac.example.ts.net:8443");

    // The secret is in the link and nowhere else.
    let secret = b64_encode(&parsed.secret.0);
    let hex = cylinder::fsutil::hex(&parsed.secret.0);
    for body in w.hub.with(|s| s.raw.clone()) {
        let signed: cylinder_approval::Signed = serde_json::from_slice(&body).unwrap();
        let text = String::from_utf8(signed.body_bytes().unwrap()).unwrap();
        assert!(!text.contains(&secret) && !text.contains(&hex));
    }
    for step in &steps[1..] {
        assert!(!step.to_string().contains(&secret), "{step}");
    }
    let audit = format!("{:?}", w.env.audit());
    assert!(!audit.contains(&secret) && !audit.contains(&hex));
    for reason in w.owner.presence.asked() {
        assert!(!reason.contains(&secret));
    }
    for entry in std::fs::read_dir(&w.env.state).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            for needle in [secret.as_bytes(), hex.as_bytes(), &parsed.secret.0[..]] {
                let found = bytes.windows(needle.len()).any(|part| part == needle);
                assert!(!found, "{}", path.display());
            }
        }
    }
    assert!(!cylinder::redact::scrub(link).contains(&secret));
}

#[tokio::test]
async fn an_offer_expires() {
    let w = World::new();
    let before = roster(&w);
    let clock = w.clock.clone();
    let (end, steps) = pair(&w, &w.owner, &PairOptions::default(), move |_| {
        clock.advance(4 * MINUTE);
        None
    })
    .await;
    assert_eq!(end, PairEnd::Expired);
    assert_eq!(steps.last().unwrap()["step"], "expired");
    assert_eq!(roster(&w), before);
    assert_eq!(w.owner.presence.asked().len(), 1, "only init asked");
}

#[tokio::test]
async fn closing_stdin_cancels_the_offer() {
    let w = World::new();
    let before = roster(&w);
    let (closed, on_close) = futures::channel::oneshot::channel();
    let mut closed = Some(closed);
    w.hub.with(|s| {
        s.on_poll = Some(Box::new(move || {
            if let Some(closed) = closed.take() {
                closed.send(()).unwrap();
            }
            None
        }));
    });
    let mut steps = Vec::new();
    let mut show = |step: &owner::Step| steps.push(serde_json::to_value(step).unwrap());
    let end = owner::pair(
        &w.app,
        &w.owner,
        &w.hub,
        &PairOptions::default(),
        &mut show,
        async {
            on_close.await.unwrap();
        },
    )
    .await
    .unwrap();
    assert_eq!(end, PairEnd::Cancelled);
    assert_eq!(steps.len(), 1, "only the offer: {steps:?}");
    assert_eq!(
        w.hub.with(|s| s.rejected),
        Some(RejectReason::Cancelled),
        "nobody can claim it any more"
    );
    assert_eq!(roster(&w), before);
}

#[tokio::test]
async fn a_device_is_paired() {
    let w = World::new();
    let new = Phone::new(5);
    let options = PairOptions::default();
    let (end, steps) = pair(&w, &w.owner, &options, phone_claim(5, "tablet")).await;
    assert_eq!(
        end,
        PairEnd::Paired {
            name: "tablet".to_owned(),
            note: None
        }
    );
    let held = roster(&w);
    assert_eq!(held.version, 3);
    let device = held.device(&new.id()).unwrap();
    assert_eq!(device.name, "tablet");
    assert_eq!(device.tiers, [Tier::Word, Tier::Strong]);
    assert_eq!(device.presence, Presence::Biometry);
    assert_eq!(held.devices.len(), 2);
    // The hub has the roster: that is how the device hears that it was confirmed.
    assert_eq!(w.hub.with(|s| s.roster.as_ref().unwrap().version), 3);

    let claimed = step(&steps, "claimed");
    assert_eq!(claimed["words"], json!([]), "the words are on the device");
    assert_eq!(claimed["device_id"], new.id().as_str());
    assert_eq!(claimed["platform"], "ios");
    assert_eq!(claimed["presence"], "biometry");
    assert!(claimed["replaces"].is_null());
    let confirmed = step(&steps, "confirmed");
    assert_eq!(confirmed["roster_version"], 3);
    assert_eq!(confirmed["device_id"], new.id().as_str());

    // The prompts: what is added, the name and the words, and not the unsigned model. The first
    // is wrong and the last is right.
    let words = w.owner.screen.lock().unwrap().clone().unwrap();
    let asked = w.owner.presence.asked();
    let asked: Vec<&String> = asked.iter().filter(|a| a.contains("the words: ")).collect();
    assert!(asked.len() == 2 || asked.len() == 3, "{asked:?}");
    for (i, reason) in asked.iter().enumerate() {
        assert!(reason.starts_with("add an approver device \"tablet\" with the words: "));
        assert!(reason.contains("wrong on purpose") && !reason.contains("Model-X"));
        assert_eq!(reason.contains(&words), i == asked.len() - 1, "{reason}");
    }
    assert!(steps.iter().all(|s| !s.to_string().contains("Model-X")));

    // It can decide now.
    let (g, request) = w.strong().await;
    w.hub
        .deliver(&request.id, &new.approve(&request, w.clock.now_ms()));
    w.sync().await;
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn the_prompt_names_what_the_owner_must_know() {
    let w = World::new();
    // A name that tries to pass for the words stays inside its quotes.
    let sly = "x\" with the words: able about";
    let options = PairOptions {
        name: Some("tablet".to_owned()),
        ..PairOptions::default()
    };
    pair(&w, &w.owner, &options, phone_claim(5, sly)).await;
    let asked = w.owner.presence.asked();
    let reason = asked.last().unwrap();
    assert!(
        reason.starts_with("add an approver device \"tablet\" with the words: "),
        "{reason}"
    );
    assert!(
        reason.contains("; it calls itself \"x\\\" with the words: able about\". Confirm only if"),
        "{reason}"
    );
    assert_eq!(roster(&w).devices[1].name, "tablet");
}

#[tokio::test]
async fn a_claim_with_a_wrong_mac_is_rejected() {
    let w = World::new();
    let before = roster(&w);
    let asked = w.owner.presence.asked().len();
    let (end, steps) = pair(&w, &w.owner, &PairOptions::default(), |link| {
        // Someone who saw the id, but not the secret.
        let mut offer = Offer::parse(link).unwrap();
        offer.secret = Secret([0; 32]);
        phone_claim(5, "phone")(&offer.link())
    })
    .await;
    assert!(matches!(end, PairEnd::Rejected(_)));
    assert_eq!(step(&steps, "rejected")["reason"], "mac");
    assert_eq!(w.hub.with(|s| s.rejected), Some(RejectReason::Mac));

    let (_, steps) = pair(&w, &w.owner, &PairOptions::default(), |link| {
        let mut claim = phone_claim(5, "phone")(link)?;
        std::mem::swap(&mut claim.auth_sig, &mut claim.decide_sig);
        Some(claim)
    })
    .await;
    assert_eq!(step(&steps, "rejected")["reason"], "signature");
    assert_eq!(roster(&w), before);
    assert_eq!(w.owner.presence.asked().len(), asked, "nobody was asked");
}

#[tokio::test]
async fn a_declined_prompt_rejects() {
    let w = World::new();
    let before = roster(&w);
    let no = TestOwner::declining();
    let (end, steps) = pair(&w, &no, &PairOptions::default(), phone_claim(5, "tablet")).await;
    assert!(matches!(end, PairEnd::Rejected(_)));
    assert_eq!(no.presence.asked().len(), 3);
    assert_eq!(step(&steps, "rejected")["reason"], "declined");
    assert_eq!(w.hub.with(|s| s.rejected), Some(RejectReason::Declined));
    assert_eq!(roster(&w), before);
}

/// Whoever confirms without a look at the device adds nothing, and nothing says which words were
/// right.
#[tokio::test]
async fn confirming_at_once_adds_nothing() {
    let w = World::new();
    let before = roster(&w);
    for _ in 0..5 {
        let blind = TestOwner::blind();
        let (end, steps) = pair(
            &w,
            &blind,
            &PairOptions::default(),
            phone_claim(5, "tablet"),
        )
        .await;
        assert_eq!(
            blind.presence.asked().len(),
            1,
            "it is over after the first"
        );
        assert_eq!(step(&steps, "rejected")["reason"], "declined");
        assert_eq!(w.hub.with(|s| s.rejected), Some(RejectReason::Declined));
        assert_eq!(roster(&w), before);

        let words = blind.screen.lock().unwrap().clone().unwrap();
        for text in [
            format!("{end:?}"),
            json!(steps).to_string(),
            format!("{:?}", w.env.audit()),
        ] {
            assert!(!text.contains(&words), "{text}");
        }
    }
}

#[tokio::test]
async fn the_right_words_too_late_add_nothing() {
    let w = World::new();
    let before = roster(&w);
    let slow = TestOwner {
        takes: Some((w.clock.clone(), 6 * MINUTE)),
        ..TestOwner::new()
    };
    let (end, steps) = pair(&w, &slow, &PairOptions::default(), phone_claim(5, "tablet")).await;
    assert_eq!(end, PairEnd::Expired);
    assert_eq!(steps.last().unwrap()["step"], "expired");
    assert_eq!(roster(&w), before);
}

#[tokio::test]
async fn a_mac_device_needs_presence() {
    let w = World::new();
    let before = roster(&w);
    let mac = |link: &str| Some(Phone::new(5).claim(link, "desk", Platform::Macos, Presence::None));
    let (_, steps) = pair(&w, &w.owner, &PairOptions::default(), mac).await;
    assert_eq!(step(&steps, "rejected")["reason"], "presence");
    assert_eq!(roster(&w), before);
    let options = PairOptions {
        allow_no_presence: true,
        ..PairOptions::default()
    };
    pair(&w, &w.owner, &options, mac).await;
    assert!(
        w.owner.presence.asked().last().unwrap().contains(
            "; it approves WITHOUT a presence check (--allow-no-presence). Confirm only if"
        )
    );
    assert_eq!(roster(&w).devices[1].tiers, [Tier::Word]);
}

#[tokio::test]
async fn presence_none_gets_word_only() {
    let w = World::new();
    let options = PairOptions::default();
    pair(&w, &w.owner, &options, |link| {
        Some(Phone::new(5).claim(link, "old phone", Platform::Ios, Presence::None))
    })
    .await;
    assert_eq!(roster(&w).devices[1].tiers, [Tier::Word]);
    // `--tiers word` holds back a device that could do more.
    let options = PairOptions {
        word_only: true,
        ..PairOptions::default()
    };
    pair(&w, &w.owner, &options, phone_claim(6, "kitchen")).await;
    assert_eq!(roster(&w).devices[2].tiers, [Tier::Word]);
}

#[tokio::test]
async fn the_same_name_replaces() {
    let w = World::new();
    let old = w.phone.id();
    let options = PairOptions::default();
    let (_, steps) = pair(&w, &w.owner, &options, phone_claim(5, "phone")).await;
    assert_eq!(step(&steps, "claimed")["replaces"], old.as_str());
    assert!(
        w.owner
            .presence
            .asked()
            .last()
            .unwrap()
            .contains("; it replaces the device \"phone\". Confirm only if")
    );
    let held = roster(&w);
    let names: Vec<_> = held.devices.iter().map(|d| (&d.name, &d.id)).collect();
    assert_eq!(names, [(&"phone".to_owned(), &Phone::new(5).id())]);
}

#[tokio::test]
async fn a_removed_device_is_refused() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let e = owner::remove_device(&w.app, &w.owner, "nobody").unwrap_err();
    assert_eq!(e.code, "device.not_found");
    owner::remove_device(&w.app, &w.owner, "phone").unwrap();
    let asked = w.owner.presence.asked();
    assert_eq!(
        asked.last().unwrap(),
        "remove the approver device \"phone\""
    );
    assert_eq!(roster(&w).devices, []);
    let listed = device_cli::list(&w.app).unwrap();
    assert_eq!(listed.json["devices"].as_array().unwrap().len(), 0);
    w.hub
        .deliver(&request.id, &w.phone.approve(&request, w.clock.now_ms()));
    let report = w.sync().await;
    assert!(report.refused[0].ends_with("device"), "{report:?}");
    assert_eq!(w.grant(&g).state, State::Pending);
}

const REMOVE: OffOptions = OffOptions {
    remove_devices: true,
    without_hub: false,
};

fn files(w: &World) -> [bool; 2] {
    [store::KEY_FILE, store::ROSTER_FILE].map(|f| w.app.state_dir.join(f).exists())
}

#[tokio::test]
async fn off_needs_the_owner_and_names_paired_devices() {
    let w = World::new();
    let before = roster(&w);
    let asked = w.owner.presence.asked().len();
    let e = approvals_cli::off(&w.app, &w.owner, &w.hub, OffOptions::default())
        .await
        .unwrap_err();
    assert_eq!(e.code, "approval.devices_paired");
    assert!(e.message.contains("\"phone\""), "{}", e.message);
    assert_eq!(w.owner.presence.asked().len(), asked, "nobody was asked");
    let no = TestOwner::declining();
    let e = approvals_cli::off(&w.app, &no, &w.hub, REMOVE)
        .await
        .unwrap_err();
    assert_eq!(e.code, "approval.not_confirmed");
    assert_eq!(
        no.presence.asked(),
        ["turn off remote approvals on this box; these devices lose access: \"phone\""]
    );
    assert_eq!(roster(&w), before);
    assert_eq!(files(&w), [true, true]);
}

#[tokio::test]
async fn off_removes_the_devices_and_keeps_pending_grants() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.sync().await;
    let late = w.phone.approve(&request, w.clock.now_ms());
    w.hub.deliver(&request.id, &late);
    let report = approvals_cli::off(&w.app, &w.owner, &w.hub, REMOVE)
        .await
        .unwrap();
    assert_eq!(files(&w), [false, false]);
    assert_eq!(report.json["devices"][0], "phone");
    assert_eq!(report.json["open_requests"], 1);
    assert!(report.text.contains("cylinder-hub"), "{}", report.text);
    // The hub has the last roster and does not list the request any longer.
    assert_eq!(
        w.hub.with(|s| s.roster.as_ref().unwrap().devices.clone()),
        []
    );
    let told = w.hub.with(|s| s.bodies.clone());
    assert!(
        told.iter()
            .flat_map(|b| &b.resolutions)
            .any(|r| r.request == request.id),
        "the hub heard that it was withdrawn"
    );
    // The decision that waited there did not count, and the owner decides here.
    assert_eq!(w.grant(&g).state, State::Pending);
    assert_eq!(w.audited("approval.off").len(), 1);
    assert_eq!(w.audited("approval.device.removed").len(), 1);
    grant::deny(&w.app, &g, DecidedBy::Orchestrator, Some("no")).unwrap();
    assert_eq!(w.grant(&g).state, State::Denied);
    // Again: nothing to do, and nobody is asked.
    let asked = w.owner.presence.asked().len();
    let again = approvals_cli::off(&w.app, &w.owner, &w.hub, REMOVE)
        .await
        .unwrap();
    assert_eq!(again.json["changed"], false);
    assert_eq!(w.owner.presence.asked().len(), asked);
}

#[tokio::test]
async fn init_after_off_goes_on_from_the_last_version() {
    let w = World::new();
    let (old, _) = w.strong().await;
    let key = roster(&w).boxes[0].key.clone();
    let last = roster(&w).version + 1;
    approvals_cli::off(&w.app, &w.owner, &w.hub, REMOVE)
        .await
        .unwrap();
    w.init();
    let new = roster(&w);
    assert_eq!(new.version, last + 1);
    assert_eq!(new.devices, []);
    assert_ne!(new.boxes[0].key, key, "a new approval key");
    // The hub kept its folder and takes the new roster, and new requests under the new key. It is
    // not offered anything the old key signed.
    let (_, request) = w.strong().await;
    let report = w.sync().await;
    assert!(report.reached, "{report:?}");
    assert_eq!(w.hub.with(|s| s.roster.as_ref().unwrap().version), last + 1);
    assert_eq!(w.hub.last().requests.len(), 1);
    assert_eq!(w.request(&request.id).id, request.id);
    // The grant from before is still decided here.
    assert_eq!(approval::open_request(&w.app, &old).unwrap(), None);
    assert_eq!(w.grant(&old).state, State::Pending);
}

#[tokio::test]
async fn off_waits_for_the_hub_when_other_boxes_are_on_the_roster() {
    let w = World::new();
    w.publish(|r| {
        let mut other = r.boxes[0].clone();
        other.name = "devbox".to_owned();
        other.key = ed25519_from_seed(&[9; 32]).public_key();
        r.boxes.push(other);
    });
    w.hub.with(|s| s.away = true);
    let e = approvals_cli::off(&w.app, &w.owner, &w.hub, REMOVE)
        .await
        .unwrap_err();
    assert_eq!(e.code, "approval.hub");
    assert!(e.message.contains("devbox"), "{}", e.message);
    // Still on, but without the device; and the same command goes on from there.
    assert_eq!(files(&w), [true, true]);
    assert_eq!(roster(&w).devices, []);
    let forced = OffOptions {
        without_hub: true,
        ..REMOVE
    };
    let report = approvals_cli::off(&w.app, &w.owner, &w.hub, forced)
        .await
        .unwrap();
    assert_eq!(files(&w), [false, false]);
    assert!(report.json["hub_error"].is_string());
    assert!(
        report.text.contains("can still approve there"),
        "{}",
        report.text
    );
}

/// The answer to a sync that was on its way when approvals were turned off.
#[tokio::test]
async fn a_late_answer_does_not_turn_approvals_on_again() {
    let w = World::new();
    let sent = sync_out(&w.app, &Scope::All, None).unwrap().unwrap();
    let carried = sync_call(&sent.signed, std::time::Duration::from_secs(1)).unwrap();
    approvals_cli::off(&w.app, &w.owner, &w.hub, REMOVE)
        .await
        .unwrap();
    let answer = w.hub.call(carried).await.unwrap();
    assert!(String::from_utf8_lossy(&answer).contains("roster"));
    let e = sync_in(&w.app, &sent.signed, &answer).await.unwrap_err();
    assert_eq!(e.code, "approval.off");
    assert_eq!(files(&w), [false, false]);
}
