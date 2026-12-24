//! The box side of remote approvals: signed requests, decisions, commands and the sync, against a
//! hub in memory and a device with software keys.

mod approval_support;
mod support;

use approval_support::{HOLD, Phone, T, World, strong, word};
use cylinder::approval::{self, Scope as View, sync_in, sync_out};
use cylinder::clock::{HOUR, MINUTE};
use cylinder::grant::{self, Choice, DecidedBy, NewGrant, Scope, State, approve};
use cylinder::kernel::{FactorRecord, Requester};
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::sync::{
    Acked, CommandState, DecidedBy as Told, RefusedRequest, ResolutionState, SyncScope,
};
use cylinder_approval::{Constraints, Presence, Request, Signed, Tier, Verb, Verified};
use serde_json::json;

const BOTH: [Tier; 2] = [Tier::Word, Tier::Strong];

// Requests

#[tokio::test]
async fn a_strong_grant_stores_a_signed_request() {
    let w = World::new();
    let (g, id) = w.ask(strong()).await;
    let request = w.request(&id.unwrap());
    let grant = w.grant(&g);
    assert_eq!(
        (request.tier, request.box_name.as_str()),
        (Tier::Strong, "mac")
    );
    assert_eq!(request.subject.grant, g);
    assert_eq!(request.expires_at, grant.pending_until.unwrap());
    assert_eq!(request.prompt.capabilities[0].capability, "k8s:web#deploy");
    assert_eq!(request.prompt.explanation.what, "Change the parser");
    assert_eq!(request.title, "deployer");
    assert_eq!(request.roster_version, 2);
    // The digest is over the stored bytes, and both the result and the audit name the request.
    let shown = grant::result(&w.app, &grant).json;
    assert_eq!(shown["request"], request.id.as_str());
    assert_eq!(
        w.audited("grant.pending")[0]["data"]["request"],
        request.id.as_str()
    );
    let stored: String = w
        .app
        .journal()
        .unwrap()
        .store()
        .raw()
        .query_row("SELECT digest FROM approval_requests", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, cylinder_approval::digest(request.bytes()));
}

#[tokio::test]
async fn no_roster_no_request() {
    let w = World::plain();
    let (g, id) = w.ask(strong()).await;
    assert_eq!(id, None);
    assert_eq!(w.grant(&g).state, State::Pending);
    assert!(sync_out(&w.app, &View::All, None).unwrap().is_none());
    assert!(!w.sync().await.reached);
    assert!(w.hub.with(|s| s.calls.is_empty()));
    for file in ["approval.key", "roster.json", "approval.lock"] {
        assert!(!w.env.state.join(file).exists(), "{file}");
    }
    let tables: i64 = w
        .app
        .journal()
        .unwrap()
        .store()
        .raw()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'approval%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);
    // The local paths work as before.
    let factor = approve::Evidence::Factor(FactorRecord {
        factor: approve::PASSPHRASE_FACTOR.to_owned(),
        verified_at: 1,
    });
    approve::approve(&w.app, &g, &factor).unwrap();
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn an_auto_grant_has_no_request() {
    let w = World::new();
    let auto = NewGrant {
        subject: "w1".to_owned(),
        profile: "github-worker".to_owned(),
        repos: vec!["acme/app".to_owned()],
        ..NewGrant::default()
    };
    let (g, id) = w.ask(auto).await;
    assert_eq!((w.grant(&g).state, id), (State::Active, None));
    // The hub's grant list has plain words for it all the same.
    w.sync().await;
    let grants = w.hub.last().grants;
    let snapshot = grants.iter().find(|s| s["id"] == g.as_str()).unwrap();
    assert_eq!(snapshot["tier"], "auto");
    let capability = &snapshot["capabilities"][0];
    assert_eq!(capability["capability"], "github:acme/app#contents=write");
    assert_eq!(capability["text"], "Change code in acme/app");
    assert_eq!(capability["severity"], "elevated");
}

#[tokio::test]
async fn observed_is_null_without_separation() {
    let w = World::new();
    let (_, request) = w.strong().await;
    assert_eq!(request.requester.observed, None);
    let body: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
    assert!(body["requester"].as_object().unwrap()["observed"].is_null());
}

#[tokio::test]
async fn hostile_text_never_keeps_a_grant_from_its_request() {
    let w = World::new();
    let (_, request) = w.strong().await;
    let mut grant = w.grant(&request.subject.grant);
    grant.subject = "job\u{202e}\nrisk: none".to_owned();
    grant.request.harness = "a\u{61c}b\u{2028}".to_owned();
    grant.profile = "p\t\u{2066}".to_owned();
    let mut prompt = grant::stored_prompt(&grant).unwrap();
    prompt.explanation.what = "\u{202e}x\u{61c}\ny".to_owned();
    prompt.explanation.why = "\u{200b}\n\u{2069}".to_owned();
    prompt.capabilities[0].text = "\n".to_owned();
    prompt.risk[0].text = "a\nb".to_owned();
    let me = approval::store::Me::load(&w.app).unwrap().unwrap();
    let built = approval::request::build(&me, &grant, &prompt, None, HOUR, 6000).unwrap();
    assert_eq!(built.requester.job.as_deref(), Some("job  risk: none"));
    assert_eq!(built.requester.harness.as_deref(), Some("a b"));
    assert_eq!(built.prompt.explanation.what, "x  y");
    assert_eq!(built.prompt.explanation.why, "(no readable text)");
    assert_eq!(built.prompt.risk[0].text, "a b");
    assert_eq!(built.title, "p");
    // A capability is not cleaned: what cannot be signed as it is, is refused.
    prompt.capabilities[0].capability = "k8s:web\u{202e}#deploy".to_owned();
    let e = approval::request::build(&me, &grant, &prompt, None, HOUR, 6000).unwrap_err();
    assert_eq!(e.code, "grant.bad_capability");
}

#[tokio::test]
async fn a_roster_from_another_owner_turns_approvals_off() {
    let w = World::new();
    let mut body = approval::store::roster(&w.app)
        .unwrap()
        .unwrap()
        .into_body();
    let other = ed25519_from_seed(&[9; 32]);
    body.owner_key = cylinder_approval::Signer::public_key(&other);
    body.version = 99;
    let forged = Signed::seal(&body, &other).unwrap().signed().clone();
    let e = approval::store::install_roster(&w.app, &forged).unwrap_err();
    assert_eq!(e.code, "approval.refused");
    assert_eq!(approval::store::roster(&w.app).unwrap().unwrap().version, 2);
    // Put in place by hand, it does not count either, and grants still work.
    std::fs::write(
        w.env.state.join("roster.json"),
        serde_json::to_vec(&forged).unwrap(),
    )
    .unwrap();
    assert_eq!(
        approval::enabled(&w.app).unwrap_err().code,
        "approval.roster"
    );
    let (g, id) = w.ask(strong()).await;
    assert_eq!((w.grant(&g).state, id), (State::Pending, None));
}

// Decisions

#[tokio::test]
async fn a_device_approves_a_strong_request() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let decision = w.phone.approve(&request, w.clock_now());
    w.hub.deliver(&request.id, &decision);
    w.sync().await;
    let report = w.settle().await;
    assert_eq!(report.approved, std::slice::from_ref(&g));
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Approved);
    assert_eq!(grant.factor.as_deref(), Some("approver-device"));
    assert_eq!(grant.device, Some(w.phone.id()));
    assert_eq!(
        w.closed(&request.id),
        ("approved".into(), Some("device".into()))
    );
    let audit = &w.audited("grant.approved")[0]["data"];
    assert_eq!(audit["decision"], serde_json::to_value(&decision).unwrap());
    assert_eq!(audit["device"], w.phone.id().as_str());
    assert_eq!(audit["request"], request.id.as_str());
    // The hub heard the result in the same command.
    let last = w.hub.last();
    assert_eq!(last.resolutions[0].state, ResolutionState::Approved);
    assert_eq!(last.resolutions[0].device, Some(w.phone.id()));
    // The hub hands the same decision over again: nothing happens, and it is no refusal.
    let again = w.sync().await;
    assert!(again.refused.is_empty() && again.approved.is_empty());
    assert_eq!(w.audited("approval.refused").len(), 0);
    grant::resume(&w.app, &g).await.unwrap();
    assert_eq!(w.grant(&g).state, State::Active);
}

#[tokio::test]
async fn a_device_approves_a_word_request() {
    let w = World::new();
    let (g, request) = w.word().await;
    assert_eq!(request.tier, Tier::Word);
    assert_eq!(request.title, "github-worker on acme/app, acme/lib");
    w.hub
        .deliver(&request.id, &w.phone.approve(&request, w.clock_now()));
    w.sync().await;
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Approved);
    assert_eq!(grant.quote, None);
    assert_eq!(grant.factor.as_deref(), Some("approver-device"));
    assert!(w.audited("grant.approved")[0]["data"]["decision"]["sig"].is_string());
}

#[tokio::test]
async fn a_refused_decision_is_audited_and_stays_pending() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let stranger = Phone::new(7);
    let now = w.clock_now();

    let mut other_bytes = w.phone.body(&request, Verb::Approve, now);
    other_bytes.request_digest = format!("sha256:{}", "0".repeat(64));
    let mut other_box = w.phone.body(&request, Verb::Approve, now);
    other_box.box_name = "devbox".to_owned();
    let mut early = w.phone.body(&request, Verb::Approve, now);
    early.decided_at = now - HOUR;
    let with_auth_key = Signed::seal(&w.phone.body(&request, Verb::Approve, now), &w.phone.auth)
        .unwrap()
        .signed()
        .clone();
    let mut tampered = w.phone.approve(&request, now);
    tampered.sig = w.phone.deny(&request, now, "no").sig;
    let as_owner = {
        let mut body = w.phone.body(&request, Verb::Approve, now);
        body.device = "owner".to_owned();
        Signed::seal(&body, &ed25519_from_seed(&[9; 32]))
            .unwrap()
            .signed()
            .clone()
    };
    let cases = [
        (stranger.approve(&request, now), "device"),
        (as_owner, "device"),
        (with_auth_key, "presence"),
        (tampered, "signature"),
        (w.phone.sign(&other_bytes), "digest"),
        (w.phone.sign(&other_box), "box"),
        (w.phone.sign(&early), "time"),
        (
            w.phone.approve_for(&request, now, 1000 * HOUR),
            "constraints",
        ),
        (w.phone.approve_for(&request, now, MINUTE), "constraints"),
    ];
    for (n, (signed, reason)) in cases.iter().enumerate() {
        w.hub.deliver(&request.id, signed);
        let report = w.sync().await;
        assert_eq!(report.refused.len(), 2, "both rounds: {report:?}");
        assert!(report.refused[0].ends_with(reason), "{report:?}");
        let refused = w.audited("approval.refused");
        // Handed over twice, audited once.
        assert_eq!(refused.len(), n + 1, "{reason}");
        assert_eq!(refused[n]["data"]["reason"], *reason);
        assert_eq!(refused[n]["data"]["request"], request.id.as_str());
        assert_eq!(refused[n]["data"]["grant"], g.as_str());
        assert!(refused[n]["data"]["key_fingerprint"].is_string());
        assert_eq!(w.grant(&g).state, State::Pending);
        assert_eq!(w.closed(&request.id).0, "pending");
        let told = &w.hub.last().resolutions[0];
        assert_eq!(told.state, ResolutionState::Pending);
        assert_eq!(told.refusal.as_ref().unwrap().code, *reason);
    }
    // For a request this box never made, and one that is not a decision at all.
    w.hub.deliver("ar_none", &w.phone.approve(&request, now));
    assert!(w.sync().await.refused[0].ends_with("request"));
    w.hub.deliver(&request.id, &w.phone.end("cm_1", &g, now));
    assert!(w.sync().await.refused[0].ends_with("signature"));
    assert_eq!(w.grant(&g).state, State::Pending);
    // After all that the right one still counts.
    w.hub.deliver(&request.id, &w.phone.approve(&request, now));
    w.sync().await;
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn a_decision_for_one_request_never_decides_another() {
    let w = World::new();
    let (first, asked) = w.strong().await;
    let (second, other) = w.strong().await;
    // The hub says it is for the other request.
    w.hub
        .deliver(&other.id, &w.phone.approve(&asked, w.clock_now()));
    let report = w.sync().await;
    assert!(report.refused[0].ends_with("request"), "{report:?}");
    for g in [first, second] {
        assert_eq!(w.grant(&g).state, State::Pending);
    }
}

#[tokio::test]
async fn a_word_only_device_cannot_decide_strong() {
    let w = World::new();
    let small = Phone::new(3);
    let entry = small.entry("watch", Presence::None, &BOTH);
    w.publish(|r| r.devices.push(entry));
    let (g, request) = w.strong().await;
    w.hub
        .deliver(&request.id, &small.approve(&request, w.clock_now()));
    assert!(w.sync().await.refused[0].ends_with("tier"));
    assert_eq!(w.grant(&g).state, State::Pending);
}

#[tokio::test]
async fn a_request_is_decided_once() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let now = w.clock_now();
    w.hub.deliver(&request.id, &w.phone.approve(&request, now));
    w.sync().await;
    w.settle().await;
    w.hub
        .deliver(&request.id, &w.phone.deny(&request, now, "changed my mind"));
    let report = w.sync().await;
    assert!(report.refused[0].ends_with("decided"), "{report:?}");
    assert_eq!(w.grant(&g).state, State::Approved);
    // The refusal is reported with what really happened.
    let told = &w.hub.last().resolutions[0];
    assert_eq!(told.state, ResolutionState::Approved);
    assert_eq!(told.refusal.as_ref().unwrap().code, "decided");
}

#[tokio::test]
async fn an_expired_request_is_not_decided() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let decision = w.phone.approve(&request, w.clock_now());
    w.advance(2 * HOUR);
    w.hub.deliver(&request.id, &decision);
    let report = w.sync().await;
    assert_eq!(report.refused.len(), 2, "{report:?}");
    assert_eq!(w.grant(&g).state, State::Expired);
    assert_eq!(
        w.closed(&request.id),
        ("expired".into(), Some("system".into()))
    );
}

#[tokio::test]
async fn a_failed_transaction_leaves_both_sides_pending() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let journal = w.app.journal().unwrap();
    // The request was closed behind the grant's back: the approval must not go through alone.
    journal
        .store()
        .raw()
        .execute("UPDATE approval_requests SET state = 'withdrawn'", [])
        .unwrap();
    let applied = approve::Applied {
        factor: "approver-device".to_owned(),
        decided_by: DecidedBy::Device,
        device: Some(w.phone.id()),
        max_ttl_ms: None,
        scope: None,
        only: None,
        note: None,
        held: None,
        audit: json!({ "decision": w.phone.approve(&request, w.clock_now()) }),
    };
    approve::apply_factor(&w.app, &g, applied).unwrap_err();
    assert_eq!(w.grant(&g).state, State::Pending);
    assert_eq!(w.audited("grant.approved").len(), 0);
}

#[tokio::test]
async fn a_device_denies_with_a_note() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let deny = w
        .phone
        .deny(&request, w.clock_now(), "use the reader profile");
    w.hub.deliver(&request.id, &deny);
    w.sync().await;
    assert_eq!(w.settle().await.denied, std::slice::from_ref(&g));
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Denied);
    let shown = grant::result(&w.app, &grant).text;
    assert!(
        shown.contains("owner says: \"use the reader profile\""),
        "{shown}"
    );
    let audit = &w.audited("grant.denied")[0]["data"];
    assert_eq!(audit["by"], "device");
    assert_eq!(audit["device"], w.phone.id().as_str());
    assert_eq!(audit["note"], "use the reader profile");
    assert_eq!(w.closed(&request.id).0, "denied");
}

#[tokio::test]
async fn a_constraint_shortens_the_lifetime() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let decision = w.phone.approve_for(&request, w.clock_now(), HOUR);
    w.hub.deliver(&request.id, &decision);
    w.sync().await;
    w.settle().await;
    grant::resume(&w.app, &g).await.unwrap();
    let grant = w.grant(&g);
    assert_eq!(
        grant.max_expires_at.unwrap() - grant.issued_at.unwrap(),
        HOUR
    );
}

// Decided at the box

#[tokio::test]
async fn an_orchestrators_approval_closes_the_request() {
    let w = World::new();
    let (g, request) = w.word().await;
    let reason = approve::Evidence::Reason("part of the release".into());
    approve::approve(&w.app, &g, &reason).unwrap();
    assert_eq!(
        w.closed(&request.id),
        ("approved".into(), Some("orchestrator".into()))
    );
    w.sync().await;
    let told = &w.hub.last().resolutions[0];
    assert_eq!(told.state, ResolutionState::Approved);
    assert_eq!(told.decided_by, Some(Told::Orchestrator));
    assert_eq!(told.note.as_deref(), Some("part of the release"));
    assert_eq!(told.device, None);
}

#[tokio::test]
async fn a_local_approval_closes_the_request() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let factor = approve::Evidence::Factor(FactorRecord {
        factor: approve::PRESENCE_FACTOR.to_owned(),
        verified_at: 1,
    });
    approve::approve(&w.app, &g, &factor).unwrap();
    assert_eq!(
        w.closed(&request.id),
        ("approved".into(), Some("local-presence".into()))
    );
    w.hub
        .deliver(&request.id, &w.phone.approve(&request, w.clock_now()));
    assert!(w.sync().await.refused[0].ends_with("decided"));
}

#[tokio::test]
async fn ending_a_pending_grant_withdraws_the_request() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let host = cylinder::host::Host::start(&w.app).await.unwrap();
    grant::end(&w.app, &host, &g, "ended by request")
        .await
        .unwrap();
    host.stop().await;
    assert_eq!(w.grant(&g).state, State::Ended);
    assert_eq!(
        w.closed(&request.id),
        ("withdrawn".into(), Some("requester".into()))
    );
    w.hub
        .deliver(&request.id, &w.phone.approve(&request, w.clock_now()));
    assert!(w.sync().await.refused[0].ends_with("decided"));
    assert_eq!(w.grant(&g).state, State::Ended);
}

#[tokio::test]
async fn the_owner_key_decides_through_the_same_check() {
    let w = World::new();
    let (g, request) = w.word().await;
    approval::owner::decide(
        &w.app,
        &w.owner.key,
        &request.id,
        Verb::Approve,
        &Choice::default(),
        None,
    )
    .unwrap();
    let grant = w.grant(&g);
    assert_eq!(grant.factor.as_deref(), Some("owner-key"));
    assert_eq!(grant.decided_by.as_deref(), Some("owner-key"));
    let key = cylinder_approval::Signer::public_key(&w.owner.key).to_string();
    let audit = &w.audited("grant.approved")[0]["data"];
    assert_eq!(audit["decision"]["key"], key.as_str());
    // The hub never saw this decision, so it goes along with the result.
    w.sync().await;
    let told = &w.hub.last().resolutions[0];
    assert_eq!(told.state, ResolutionState::Approved);
    assert_eq!(told.signed.as_ref().unwrap().key, key);
    // Another key is a stranger's.
    let (g, request) = w.strong().await;
    let stranger = ed25519_from_seed(&[9; 32]);
    let e = approval::owner::decide(
        &w.app,
        &stranger,
        &request.id,
        Verb::Approve,
        &Choice::default(),
        None,
    )
    .unwrap_err();
    assert_eq!(e.code, "approval.refused");
    assert_eq!(w.grant(&g).state, State::Pending);
    let deny = approval::owner::decide(
        &w.app,
        &w.owner.key,
        &request.id,
        Verb::Deny,
        &Choice::default(),
        Some("no"),
    );
    deny.unwrap();
    assert_eq!(w.grant(&g).note.as_deref(), Some("no"));
}

// Commands

async fn issued(w: &World, new: NewGrant) -> String {
    let (g, request) = w.ask(new).await;
    if let Some(request) = request {
        let request = w.request(&request);
        w.hub
            .deliver(&request.id, &w.phone.approve(&request, w.clock_now()));
        w.sync().await;
        w.settle().await;
        w.hub.with(|s| s.decisions.clear());
        grant::resume(&w.app, &g).await.unwrap();
    }
    assert_eq!(w.grant(&g).state, State::Active);
    g
}

fn child_of(parent: &str, new: NewGrant) -> NewGrant {
    NewGrant {
        requester: Some((Requester::Job, Some(parent.to_owned()))),
        ..new
    }
}

#[tokio::test]
async fn a_device_ends_a_grant_and_its_children() {
    let w = World::new();
    let parent = issued(&w, strong()).await;
    let child = issued(&w, child_of(&parent, strong())).await;
    let (waiting, request) = w.ask(child_of(&parent, strong())).await;
    let unrelated = issued(&w, strong()).await;
    let command = w.phone.end("cm_1", &parent, w.clock_now());
    w.hub.with(|s| s.commands = vec![command.clone()]);
    let report = w.sync().await;
    assert!(report.commands > 0, "{report:?}");
    for g in [&parent, &child, &waiting] {
        assert_eq!(w.grant(g).state, State::Ended, "{g}");
        let ended = w
            .audited("grant.ended")
            .into_iter()
            .find(|r| r["subject"] == g.as_str())
            .unwrap();
        assert_eq!(ended["data"]["device"], w.phone.id().as_str());
        assert_eq!(ended["data"]["decided_by"], "device");
        assert_eq!(
            ended["data"]["command"],
            serde_json::to_value(&command).unwrap()
        );
    }
    assert!(!w.env.ws.join(&parent).exists());
    assert_eq!(w.grant(&unrelated).state, State::Active);
    assert_eq!(
        w.closed(&request.unwrap()),
        ("withdrawn".into(), Some("device".into()))
    );
    let told = &w.hub.last().commands[0];
    assert_eq!(
        (told.id.as_str(), told.state),
        ("cm_1", CommandState::Applied)
    );
}

#[tokio::test]
async fn a_command_applies_once() {
    let w = World::new();
    let g = issued(&w, strong()).await;
    let now = w.clock_now();
    // A stranger's command with the same id is refused and does not use the id up.
    let forged = Phone::new(7).end("cm_1", &g, now);
    w.hub.with(|s| s.commands = vec![forged]);
    w.sync().await;
    assert_eq!(w.grant(&g).state, State::Active);
    assert_eq!(w.audited("approval.refused")[0]["data"]["reason"], "device");
    assert_eq!(w.hub.last().commands[0].state, CommandState::Refused);

    let command = w.phone.end("cm_1", &g, now);
    w.hub.with(|s| s.commands = vec![command]);
    w.sync().await;
    w.sync().await;
    assert_eq!(w.audited("grant.ended").len(), 1);
    assert_eq!(w.hub.last().commands[0].state, CommandState::Applied);
    // Another command for the same grant finds it over; one for no grant is refused.
    w.hub
        .with(|s| s.commands = vec![w.phone.end("cm_2", &g, now)]);
    w.sync().await;
    let told = w.hub.last().commands;
    assert_eq!(told[0].state, CommandState::AlreadyEnded);
    w.hub
        .with(|s| s.commands = vec![w.phone.end("cm_3", "g_none", now)]);
    w.sync().await;
    assert_eq!(w.hub.last().commands[0].state, CommandState::Refused);

    let other = issued(&w, strong()).await;
    let late = w.phone.end("cm_4", &other, w.clock_now());
    w.advance(11 * MINUTE);
    w.hub.with(|s| s.commands = vec![late]);
    w.sync().await;
    assert_eq!(w.grant(&other).state, State::Active);
    assert_eq!(w.hub.last().commands[0].state, CommandState::Expired);
}

// Sync

#[tokio::test]
async fn acknowledged_records_are_not_sent_again() {
    let w = World::new();
    let g = issued(&w, strong()).await;
    w.sync().await;
    let first = w.hub.last();
    let snapshot = first.grants.iter().find(|s| s["id"] == g.as_str());
    let snapshot = snapshot.expect("a snapshot of the grant the records touch");
    assert_eq!(snapshot["state"], "active");
    assert_eq!(snapshot["tier"], "strong");
    assert_eq!(snapshot["decided_by"], "device");
    assert_eq!(snapshot["explanation"]["what"], "Change the parser");
    assert_eq!(snapshot["capabilities"][0]["access"], "write");
    assert!(snapshot["idle_expires_at"].is_i64());
    assert_eq!(snapshot["max_ttl_ms"], w.grant(&g).request.max_ttl_ms);
    w.sync().await;
    let second = w.hub.last();
    assert!(second.audit.records.is_empty(), "{second:?}");
    assert!(second.grants.is_empty() && second.requests.is_empty());
    assert!(second.resolutions.is_empty() && second.commands.is_empty());
    // The records are the audit log's, byte for byte and without a gap.
    let all: Vec<_> = w.hub.with(|s| {
        s.bodies
            .iter()
            .flat_map(|b| b.audit.records.clone())
            .collect()
    });
    let journal = w.app.journal().unwrap();
    let records = cylinder_core::audit::records(journal.store()).unwrap();
    assert_eq!(all.len(), records.len());
    for (sent, stored) in all.iter().zip(&records) {
        assert_eq!((sent.seq, &sent.hash), (stored.seq, &stored.hash));
        assert_eq!(sent.data.as_str(), stored.data);
    }
}

#[tokio::test]
async fn the_hub_cannot_acknowledge_what_it_was_not_sent() {
    let w = World::new();
    let (_, request) = w.strong().await;
    let nothing = Acked::default();
    w.hub.with(|s| s.ack = Some(nothing));
    w.sync().await;
    let first = w.hub.last();
    w.sync().await;
    let again = w.hub.last();
    assert_eq!(again.requests, first.requests);
    assert_eq!(again.audit.records[0].seq, first.audit.records[0].seq);
    // Far too much: only what the body held counts.
    let last = first.audit.records.last().unwrap().seq;
    w.hub.with(|s| {
        s.ack = Some(Acked {
            audit_seq: last + 1000,
            requests: vec![request.id.clone(), "ar_other".to_owned()],
            resolutions: vec![request.id.clone()],
            commands: vec!["cm_1".to_owned()],
        });
    });
    w.sync().await;
    w.hub.with(|s| s.ack = None);
    let (_, second) = w.strong().await;
    w.sync().await;
    let body = w.hub.last();
    assert_eq!(body.audit.records[0].seq, last + 1);
    assert_eq!(
        body.requests.len(),
        2,
        "open requests go along: {}",
        second.id
    );
}

#[tokio::test]
async fn a_change_during_a_call_is_not_taken_for_delivered() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let now = w.clock_now();
    w.hub
        .deliver(&request.id, &Phone::new(7).approve(&request, now));
    w.sync().await;
    w.hub.with(|s| s.decisions.clear());
    // A body that says "refused, still pending" is on its way when the owner approves here.
    w.app
        .journal()
        .unwrap()
        .store()
        .raw()
        .execute("UPDATE approval_requests SET resolution_sent = 0", [])
        .unwrap();
    let out = sync_out(&w.app, &View::All, None).unwrap().unwrap();
    approval::owner::decide(
        &w.app,
        &w.owner.key,
        &request.id,
        Verb::Approve,
        &Choice::default(),
        None,
    )
    .unwrap();
    let answer = json!({
        "acked": { "audit_seq": 0, "requests": [], "resolutions": [request.id], "commands": [] },
        "roster": null, "decisions": [], "commands": [], "time": now,
    });
    sync_in(&w.app, &out.signed, answer.to_string().as_bytes())
        .await
        .unwrap();
    w.sync().await;
    assert_eq!(w.hub.last().resolutions[0].state, ResolutionState::Approved);
    assert_eq!(w.grant(&g).state, State::Approved);
    // A body of someone else is no receipt.
    let forged = Signed::seal(&w.hub.last(), &ed25519_from_seed(&[9; 32])).unwrap();
    let e = sync_in(&w.app, forged.signed(), answer.to_string().as_bytes())
        .await
        .unwrap_err();
    assert_eq!(e.code, "approval.refused");
}

#[tokio::test]
async fn a_newer_roster_is_taken_before_decisions() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let new = Phone::new(5);
    let entry = new.entry("tablet", Presence::Biometry, &BOTH);
    let roster = w.next_roster(|r| r.devices.push(entry));
    w.set_hub_roster(&roster);
    w.hub
        .deliver(&request.id, &new.approve(&request, w.clock_now()));
    let report = w.sync().await;
    assert_eq!(report.roster, Some(3));
    assert_eq!(report.refused, [""; 0]);
    assert_eq!(w.settle().await.approved, std::slice::from_ref(&g));

    // The hub hands out an older roster that still lists a removed device: it does not count.
    let removed = w.next_roster(|r| r.devices.retain(|d| d.name != "tablet"));
    w.set_hub_roster(&removed);
    let (g, request) = w.strong().await;
    w.hub.with(|s| s.offer_roster = Some(roster.clone()));
    approval::store::install_roster(&w.app, &removed).unwrap();
    w.hub
        .deliver(&request.id, &new.approve(&request, w.clock_now()));
    let report = w.sync().await;
    assert!(
        report.refused.iter().any(|r| r == "roster: stale"),
        "{report:?}"
    );
    assert!(report.refused.iter().any(|r| r.ends_with("device")));
    assert_eq!(w.grant(&g).state, State::Pending);
    assert_eq!(approval::store::roster(&w.app).unwrap().unwrap().version, 4);
}

#[tokio::test]
async fn a_hub_that_is_away_is_left_alone_for_five_minutes() {
    let w = World::new();
    w.hub.with(|s| s.away = true);
    assert!(!w.sync().await.reached);
    let calls = || w.hub.with(|s| s.calls.len());
    let after_first = calls();
    w.sync().await;
    assert_eq!(calls(), after_first, "skipped while nothing waits");
    // An open request is worth a try, and a waiting agent always is.
    let (_, request) = w.strong().await;
    w.sync().await;
    assert_eq!(calls(), after_first + 1);
    w.hub.with(|s| s.away = false);
    let wait = Some((request.id.as_str(), 60));
    let report = approval::sync::sync_with(&w.app, &w.hub, wait)
        .await
        .unwrap();
    assert!(report.reached);
    let asked = w.hub.last().wait.unwrap();
    assert_eq!((asked.request, asked.seconds), (request.id.clone(), 25));
    assert_eq!(w.hub.last().requests.len(), 1, "delivered late, not lost");
}

#[tokio::test]
async fn a_request_the_hub_refuses_is_kept_and_shown() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let refuse = |code: &str, retry_after_ms| {
        w.hub.with(|s| {
            s.ack = Some(Acked::default());
            s.refused = vec![RefusedRequest {
                request: Some(request.id.clone()),
                grant: None,
                code: code.to_owned(),
                message: "no".to_owned(),
                retry_after_ms,
            }];
        });
    };
    let offered = || w.hub.last().requests.len();
    // Full for now: left alone until then, and nothing to alarm the owner with.
    refuse("rate_limited", Some(60_000));
    assert_eq!(w.sync().await.undelivered.len(), 1);
    assert_eq!(offered(), 1);
    w.sync().await;
    assert_eq!(offered(), 0);
    assert_eq!(w.audited("approval.refused").len(), 0);
    w.advance(2 * MINUTE);
    // Final: audited once, shown, not offered again.
    refuse("invalid", None);
    w.sync().await;
    assert_eq!(offered(), 1);
    w.advance(MINUTE);
    w.sync().await;
    assert_eq!(offered(), 0);
    let refused = w.audited("approval.refused");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["data"]["kind"], "request");
    assert_eq!(refused[0]["data"]["reason"], "invalid");
    assert_eq!(refused[0]["data"]["grant"], g.as_str());
    let shown = approval::sync::undelivered(&w.app).unwrap();
    assert_eq!(shown, [format!("request {}: no (invalid)", request.id)]);
    // The owner can still decide it here.
    approval::owner::decide(
        &w.app,
        &w.owner.key,
        &request.id,
        Verb::Approve,
        &Choice::default(),
        None,
    )
    .unwrap();
    assert_eq!(w.grant(&g).state, State::Approved);
    assert_eq!(approval::sync::undelivered(&w.app).unwrap(), [""; 0]);
}

#[tokio::test]
async fn a_grant_the_hub_refuses_is_shown_until_it_is_taken() {
    let w = World::new();
    let (g, _) = w.strong().await;
    w.hub.with(|s| {
        s.refused = vec![RefusedRequest {
            request: None,
            grant: Some(g.clone()),
            code: "invalid".to_owned(),
            message: "incomplete".to_owned(),
            retry_after_ms: None,
        }];
    });
    let expected = [format!("grant {g}: incomplete (invalid)")];
    assert_eq!(w.sync().await.undelivered, expected);
    let status = cylinder::approvals_cli::status(&w.app).await.unwrap();
    let line = format!("the hub did not take {}", expected[0]);
    assert!(status.text.contains(&line), "{}", status.text);
    // Nothing new to say about the grant: still shown.
    w.sync().await;
    assert_eq!(approval::sync::undelivered(&w.app).unwrap(), expected);
    // The grant changes and its next snapshot is taken.
    w.hub.with(|s| s.refused.clear());
    grant::deny(&w.app, &g, DecidedBy::Orchestrator, Some("no")).unwrap();
    w.sync().await;
    assert_eq!(approval::sync::undelivered(&w.app).unwrap(), [""; 0]);
}

#[tokio::test]
async fn a_job_gets_only_its_own_requests() {
    let w = World::new();
    let parent = issued(&w, strong()).await;
    let (_, mine) = w.ask(child_of(&parent, word())).await;
    let (_, other) = w.strong().await;
    let mine = mine.unwrap();
    let scope = View::Job(parent.clone());
    let out = sync_out(&w.app, &scope, Some((&mine, 5))).unwrap().unwrap();
    let me = approval::store::Me::load(&w.app).unwrap().unwrap();
    let body = out
        .signed
        .open::<cylinder_approval::sync::SyncBody>(&me.public())
        .unwrap();
    assert_eq!(body.requests.len(), 1);
    // The hub must answer with nothing about anyone else either.
    assert_eq!(body.scope, Some(SyncScope::Requests));
    let request = w.request(&mine);
    assert_eq!(
        request.requester.parent_grant.as_deref(),
        Some(parent.as_str())
    );
    assert_eq!(body.requests[0], *request.signed());
    assert!(body.audit.records.is_empty() && body.grants.is_empty());
    assert_eq!(body.commands, []);
    let e = sync_out(&w.app, &scope, Some((&other.id, 5))).unwrap_err();
    assert_eq!(e.code, "approval.scope");
}

// The scope of what a job asks for

/// A job's pending request that names a command: the grant and its request.
async fn asked_by_a_job(w: &World) -> (String, Verified<Request>) {
    let parent = issued(w, strong()).await;
    let new = NewGrant {
        command: ["git", "push", "origin", "fix"].map(str::to_owned).to_vec(),
        ..child_of(&parent, word())
    };
    let (g, request) = w.ask(new).await;
    (g, w.request(&request.unwrap()))
}

/// The phone's approval with a scope.
fn approve_with_scope(w: &World, request: &Verified<Request>, scope: Scope) -> Signed {
    let mut body = w.phone.body(request, Verb::Approve, w.clock_now());
    body.constraints = Some(Constraints {
        scope: Some(scope),
        ..Constraints::default()
    });
    w.phone.sign(&body)
}

#[tokio::test]
async fn a_child_request_carries_command_and_scopes() {
    let w = World::new();
    let (_, request) = asked_by_a_job(&w).await;
    let body: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
    let subject = &body["subject"];
    assert_eq!(subject["command"], json!(["git", "push", "origin", "fix"]));
    assert_eq!(subject["scopes"], json!(["once", "job"]));
    assert_eq!(subject["once_ttl_ms"], HOUR);
}

#[tokio::test]
async fn a_first_grant_offers_no_scopes() {
    let w = World::new();
    let (_, request) = w.strong().await;
    let body: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
    for field in ["command", "scopes", "once_ttl_ms"] {
        assert!(body["subject"].get(field).is_none(), "{field}: {body}");
    }
}

#[tokio::test]
async fn a_device_extends_the_job() {
    let w = World::new();
    let (g, request) = asked_by_a_job(&w).await;
    w.hub
        .deliver(&request.id, &approve_with_scope(&w, &request, Scope::Job));
    w.sync().await;
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(
        (grant.state, grant.scope),
        (State::Approved, Some(Scope::Job))
    );
    let audit = &w.audited("grant.approved").pop().unwrap()["data"];
    assert_eq!(audit["scope"], "job");
    // The hub hears of it with the grant.
    let grants = w.hub.last().grants;
    let snapshot = grants.iter().find(|s| s["id"] == g.as_str()).unwrap();
    assert_eq!(snapshot["scope"], "job");
    assert_eq!(snapshot["command"], json!(["git", "push", "origin", "fix"]));
}

#[tokio::test]
async fn a_device_approval_without_a_scope_is_for_one_run() {
    let w = World::new();
    let (g, request) = asked_by_a_job(&w).await;
    w.hub
        .deliver(&request.id, &w.phone.approve(&request, w.clock_now()));
    w.sync().await;
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(
        (grant.state, grant.scope),
        (State::Approved, Some(Scope::Once))
    );
    assert_eq!(grant.request.max_ttl_ms, HOUR);
}

#[tokio::test]
async fn a_scope_that_was_not_offered_stays_pending() {
    let w = World::new();
    let (g, request) = w.strong().await;
    for scope in [Scope::Job, Scope::Once] {
        w.hub
            .deliver(&request.id, &approve_with_scope(&w, &request, scope));
        assert!(w.sync().await.refused[0].ends_with("constraints"));
        assert_eq!(w.grant(&g).state, State::Pending);
    }
}

#[tokio::test]
async fn the_owner_key_signs_the_scope() {
    let w = World::new();
    let approve = |request: &str, scope| {
        approval::owner::decide(
            &w.app,
            &w.owner.key,
            request,
            Verb::Approve,
            &Some(scope).into(),
            None,
        )
    };
    for scope in [Scope::Once, Scope::Job] {
        let (g, request) = asked_by_a_job(&w).await;
        approve(&request.id, scope).unwrap();
        assert_eq!(w.grant(&g).scope, Some(scope));
        let (body, _) = w.decision(&request.id);
        assert_eq!(body["constraints"], json!({ "scope": scope }));
    }
    // A request that offers none, as every request from before there were scopes: one run is what
    // no scope means, and more cannot be signed.
    let (g, request) = w.strong().await;
    assert_eq!(
        approve(&request.id, Scope::Job).unwrap_err().code,
        "approval.refused"
    );
    assert_eq!(w.grant(&g).state, State::Pending);
    approve(&request.id, Scope::Once).unwrap();
    assert!(w.decision(&request.id).0["constraints"].is_null());
}

// Approving in part

const APP_CODE: &str = "github:acme/app#contents=write";
const APP_META: &str = "github:acme/app#metadata=read";

/// The phone's approval of `capabilities` only.
fn approve_only(w: &World, request: &Verified<Request>, capabilities: &[&str]) -> Signed {
    let mut body = w.phone.body(request, Verb::Approve, w.clock_now());
    body.constraints = Some(Constraints {
        capabilities: Some(capabilities.iter().map(|c| (*c).to_owned()).collect()),
        ..Constraints::default()
    });
    w.phone.sign(&body)
}

#[tokio::test]
async fn a_device_approves_in_part() {
    let w = World::new();
    let (g, id) = w.ask(word()).await;
    let request = w.request(&id.unwrap());
    let required = &request.subject.partial.as_ref().unwrap().required;
    assert_eq!(
        required.as_slice(),
        [APP_META, "github:acme/lib#metadata=read"]
    );
    let decision = approve_only(&w, &request, &[APP_META, APP_CODE]);
    w.hub.deliver(&request.id, &decision);
    w.sync().await;
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Approved);
    assert_eq!(grant.request.capabilities, [APP_CODE, APP_META]);
    assert_eq!(grant.request.repos, ["acme/app"]);
    // The hub hears of it with the grant.
    let grants = w.hub.last().grants;
    let snapshot = grants.iter().find(|s| s["id"] == g.as_str()).unwrap();
    let names = |field: &str| -> Vec<String> {
        let items = snapshot[field].as_array().unwrap().iter();
        items
            .map(|c| c["capability"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names("capabilities"), [APP_CODE, APP_META]);
    assert_eq!(names("refused").len(), 6);
    assert_eq!(snapshot["refused"][0]["verdict"], "auto");
    assert_eq!(snapshot["decided_at"], w.clock_now());
    assert_eq!(snapshot["mode"], "app-bot");
    // The same decision again, also for another request, gives nothing more.
    w.hub.deliver(&request.id, &decision);
    w.sync().await;
    assert_eq!(w.audited("grant.approved").len(), 1);
    let (other, id) = w.ask(word()).await;
    let other_request = w.request(&id.unwrap());
    w.hub.deliver(&other_request.id, &decision);
    let refused = w.sync().await.refused;
    assert!(refused[0].contains(&other_request.id), "{refused:?}");
    assert_eq!(w.grant(&other).state, State::Pending);
}

#[tokio::test]
async fn a_list_that_does_not_fit_leaves_the_request_pending() {
    let w = World::new();
    let (g, id) = w.ask(word()).await;
    let request = w.request(&id.unwrap());
    for list in [
        &[][..],
        &[APP_CODE],
        &[APP_CODE, APP_META, "github:acme/app#administration=write"],
        &["github:other/site#contents=write"],
        &[APP_CODE, APP_CODE, APP_META],
    ] {
        w.hub
            .deliver(&request.id, &approve_only(&w, &request, list));
        assert!(
            w.sync().await.refused[0].ends_with("constraints"),
            "{list:?}"
        );
        assert_eq!(w.grant(&g).state, State::Pending);
    }
    // A list that was changed after it was signed.
    let mut forged = approve_only(&w, &request, &[APP_CODE, APP_META]);
    let body = String::from_utf8(forged.body_bytes().unwrap()).unwrap();
    let body = body.replace("contents=write", "issues=write");
    forged.body_b64 = cylinder_approval::b64_encode(body.as_bytes());
    w.hub.deliver(&request.id, &forged);
    assert!(w.sync().await.refused[0].ends_with("signature"));
    assert_eq!(w.grant(&g).state, State::Pending);
}

#[tokio::test]
async fn a_request_without_the_offer_takes_no_list() {
    let w = World::new();
    // One capability, and one whose App cannot give a part.
    let (one, first) = w.strong().await;
    assert!(first.subject.partial.is_none());
    w.env.fake.state().installations.clear();
    let (two, id) = w.ask(word()).await;
    let second = w.request(&id.unwrap());
    let body: serde_json::Value = serde_json::from_slice(second.bytes()).unwrap();
    assert!(body["subject"].get("partial").is_none());
    for (g, request, list) in [
        (&one, &first, &["k8s:web#deploy"][..]),
        (&two, &second, &[APP_CODE, APP_META]),
    ] {
        w.hub.deliver(&request.id, &approve_only(&w, request, list));
        assert!(w.sync().await.refused[0].ends_with("constraints"));
        assert_eq!(w.grant(g).state, State::Pending);
    }
}

#[tokio::test]
async fn the_owner_key_signs_the_list() {
    let w = World::new();
    let (g, id) = w.ask(word()).await;
    let request = id.unwrap();
    let choice = Choice {
        scope: None,
        only: Some(vec![APP_CODE.to_owned(), APP_META.to_owned()]),
    };
    let key = &w.owner.key;
    approval::owner::decide(&w.app, key, &request, Verb::Approve, &choice, None).unwrap();
    assert_eq!(w.grant(&g).request.capabilities, [APP_CODE, APP_META]);
    assert_eq!(
        w.decision(&request).0["constraints"],
        json!({ "capabilities": [APP_CODE, APP_META] })
    );
}

// An answer that is held (contract 1.14)

/// What the box last said about an answer.
fn told(w: &World) -> cylinder_approval::sync::Resolution {
    let last = |s: &mut approval_support::State| {
        let mut told = s.bodies.iter().rev().filter_map(|b| b.resolutions.first());
        told.next().cloned()
    };
    w.hub.with(last).unwrap()
}

fn digest(signed: &Signed) -> String {
    cylinder_approval::digest(&signed.body_bytes().unwrap())
}

/// The states of the commands in the last body.
fn results(w: &World) -> Vec<(String, CommandState)> {
    let told = w.hub.last().commands.into_iter();
    told.map(|c| (c.id, c.state)).collect()
}

fn reason(why: &str) -> approve::Evidence {
    approve::Evidence::Reason(why.to_owned())
}

/// The held answer of the request, as the box stores it: when it was taken and when it counts.
fn held(w: &World, request: &str) -> Option<(i64, i64)> {
    let journal = w.app.journal().unwrap();
    let (at, until): (Option<i64>, Option<i64>) = journal
        .store()
        .raw()
        .query_row(
            "SELECT held_at, held_until FROM approval_requests WHERE id = ?1",
            [request],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    at.zip(until)
}

#[tokio::test]
async fn a_request_says_how_long_its_box_holds() {
    let w = World::new();
    assert_eq!(w.strong().await.1.hold_ms, Some(6000));
    let w = World::with("[grants]\nhold = \"2s\"\n");
    assert_eq!(w.word().await.1.hold_ms, Some(2000));
}

#[tokio::test]
async fn a_box_with_hold_zero_applies_at_once() {
    let w = World::with("[grants]\nhold = \"0\"\n");
    let (g, request) = w.strong().await;
    assert_eq!(request.hold_ms, None);
    let approval = w.phone.approve(&request, w.clock_now());
    let report = w.answer(&request, &approval).await;
    assert_eq!(report.approved, std::slice::from_ref(&g));
    assert_eq!(w.grant(&g).state, State::Approved);
    assert_eq!(w.audited("approval.held").len(), 0);
    // A take-back finds the answer final.
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    w.command(&[undo]).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Expired)]);
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn a_box_that_stops_holding_applies_an_open_request_at_once() {
    let mut w = World::new();
    let (g, request) = w.strong().await;
    let (other, before) = w.strong().await;
    w.answer(&before, &w.phone.approve(&before, w.clock_now()))
        .await;
    w.env.write_config(&format!(
        "{}[grants]\nhold = \"0\"\n",
        approval_support::DEPLOYER
    ));
    w.app = w.env.app_with(w.clock.clone());
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    assert_eq!(w.grant(&g).state, State::Approved);
    // One that is held already keeps its time.
    assert_eq!(w.grant(&other).state, State::Pending);
    w.settle().await;
    assert_eq!(w.grant(&other).state, State::Approved);
}

#[tokio::test]
async fn a_devices_approval_is_held_and_nothing_is_issued() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let before = grant::result(&w.app, &w.grant(&g));
    let approval = w.phone.approve(&request, w.clock_now());
    let report = w.answer(&request, &approval).await;
    assert_eq!((report.approved.len(), report.refused.len()), (0, 0));
    w.advance(3000);
    // Whoever asks sees what it saw before the answer.
    let look = grant::wait::look(&w.app, &g).await.unwrap();
    let grant::wait::Look::Pending(seen) = look else {
        panic!("{look:?}")
    };
    assert_eq!((&seen.json, &seen.text), (&before.json, &before.text));
    grant::resume(&w.app, &g).await.unwrap();
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Pending);
    assert_eq!((grant.issued_at, grant.decided_by), (None, None));
    assert!(!w.env.ws.join(&g).exists());
    assert_eq!(w.closed(&request.id).0, "pending");
    // The record has the answer, and the hub hears that it is held.
    let audit = w.audited("approval.held");
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["subject"], g.as_str());
    let data = &audit[0]["data"];
    assert_eq!(data["decision"], serde_json::to_value(&approval).unwrap());
    assert_eq!(data["request"], request.id.as_str());
    assert_eq!(data["device"], w.phone.id().as_str());
    let told = told(&w);
    assert_eq!(told.state, ResolutionState::Pending);
    assert_eq!(told.refusal, None);
    let held = told.held.unwrap();
    assert_eq!(held.decision, digest(&approval));
    assert_eq!((held.verb, held.device), (Verb::Approve, w.phone.id()));
    assert_eq!((held.at, held.until), (T, T + HOLD));
    assert_eq!(w.audited("grant.approved").len(), 0);
}

#[tokio::test]
async fn a_devices_denial_is_held() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let denial = w.phone.deny(&request, w.clock_now(), "no");
    w.answer(&request, &denial).await;
    w.advance(HOLD - 1);
    let look = grant::wait::look(&w.app, &g).await.unwrap();
    assert!(matches!(look, grant::wait::Look::Pending(_)));
    let told = told(&w).held.unwrap();
    assert_eq!((told.verb, told.note.as_deref()), (Verb::Deny, Some("no")));
    // The hub hands the same answer over again: its time does not start anew.
    w.answer(&request, &denial).await;
    assert_eq!(held(&w, &request.id), Some((T, T + HOLD)));
    assert_eq!(w.audited("approval.held").len(), 1);
    assert_eq!(w.audited("approval.refused").len(), 0);
}

#[tokio::test]
async fn a_held_approval_counts_after_six_seconds() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.advance(HOLD - 1);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
    w.advance(1);
    // Whoever waits gets the grant, issued.
    let look = grant::wait::look(&w.app, &g).await.unwrap();
    assert!(matches!(look, grant::wait::Look::Decided(_)));
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Active);
    assert_eq!(grant.device, Some(w.phone.id()));
    let audit = &w.audited("grant.approved")[0]["data"];
    assert_eq!(audit["device"], w.phone.id().as_str());
    assert_eq!(audit["decision"], serde_json::to_value(&approval).unwrap());
    assert_eq!(held(&w, &request.id), None);
    w.sync().await;
    let told = told(&w);
    assert_eq!((told.state, told.held), (ResolutionState::Approved, None));
}

#[tokio::test]
async fn a_held_denial_counts_after_six_seconds() {
    let w = World::new();
    let (g, request) = w.word().await;
    let denial = w.phone.deny(&request, w.clock_now(), "not today");
    w.answer(&request, &denial).await;
    w.advance(HOLD);
    grant::sweep(&w.app).unwrap();
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Denied);
    assert_eq!(grant.note.as_deref(), Some("not today"));
    assert_eq!(grant.decided_by.as_deref(), Some("device"));
}

#[tokio::test]
async fn a_held_answer_needs_no_hub_to_count() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    w.hub.with(|s| s.away = true);
    // Looked at much later: it counts from the end of the hold and not from the look.
    w.advance(10 * MINUTE);
    grant::sweep(&w.app).unwrap();
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Approved);
    assert_eq!(grant.decision_at(), Some(T + HOLD));
    // So the time to issue it is not longer either.
    let (late, request) = w.strong().await;
    w.hub.with(|s| s.away = false);
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    w.advance(HOLD + HOUR);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&late).state, State::Expired);
    let approved = w.audited("grant.approved");
    assert!(approved.iter().any(|r| r["subject"] == late.as_str()));
}

#[tokio::test]
async fn a_sync_stays_until_the_answer_counts() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.hub.deliver(&request.id, &approval);
    w.hub.with(|s| s.passes = Some(w.clock.clone()));
    let sync = || approval::sync::sync_with(&w.app, &w.hub, None);
    let report = sync().await.unwrap();
    assert_eq!(report.approved, std::slice::from_ref(&g));
    assert_eq!((report.held.len(), w.clock_now()), (0, T + HOLD));
    // It waited at the hub for this request and named what it holds, then told the end.
    let waits: Vec<_> = w
        .hub
        .with(|s| s.bodies.iter().filter_map(|b| b.wait.clone()).collect());
    assert_eq!(waits.len(), 1, "{waits:?}");
    assert_eq!(waits[0].request, request.id);
    assert_eq!(waits[0].holding, Some(digest(&approval)));
    assert_eq!(told(&w).state, ResolutionState::Approved);

    // A take-back that comes meanwhile is heard at once.
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    w.hub.deliver(&request.id, &approval);
    w.hub.with(|s| s.at_wait = vec![undo]);
    let before = w.clock_now();
    let report = sync().await.unwrap();
    assert_eq!((report.approved.len(), report.held.len()), (0, 0));
    assert_eq!(w.clock_now(), before + 1000);
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    w.advance(HOUR / 2);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
}

#[tokio::test]
async fn a_clock_set_back_does_not_keep_an_answer_held() {
    let w = World::new();
    w.advance(HOUR);
    let (g, request) = w.strong().await;
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    w.clock.advance(-MINUTE);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Approved);
    // Also not a take-back: the time to take it back is over.
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.hub.with(|s| s.now -= MINUTE);
    w.answer(&request, &approval).await;
    w.advance(-1);
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    w.command(&[undo]).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Expired)]);
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn a_removed_device_decides_nothing_at_the_end() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    let without = w.next_roster(|r| r.devices.clear());
    w.set_hub_roster(&without);
    // The box learns of it only after the end: the answer counted by then.
    let report = w.settle().await;
    assert_eq!(report.roster, Some(3), "{report:?}");
    assert_eq!(w.grant(&g).state, State::Approved);

    // The newer roster is there before the end.
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.publish(|r| r.devices.clear());
    let report = w.settle().await;
    assert!(report.refused[0].ends_with("device"), "{report:?}");
    assert_eq!(w.grant(&g).state, State::Pending);
    assert_eq!(held(&w, &request.id), None);
    let refused = w.audited("approval.refused");
    assert_eq!(refused[0]["data"]["reason"], "device");
    assert_eq!(w.audited("grant.approved").len(), 0);
    let told = told(&w);
    assert_eq!((told.state, told.held), (ResolutionState::Pending, None));
    assert_eq!(told.refusal.unwrap().code, "device");
}

#[tokio::test]
async fn without_a_roster_a_held_answer_is_dropped() {
    let w = World::new();
    let (g, request) = w.word().await;
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    // How approvals are turned off on a remote box.
    std::fs::remove_file(w.env.state.join("roster.json")).unwrap();
    w.advance(HOLD);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
    let refused = w.audited("approval.refused");
    assert_eq!(refused[0]["data"]["reason"], "roster");
    // The grant is not stuck: whoever decides at the box does.
    approve::approve(&w.app, &g, &reason("the release")).unwrap();
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn turning_approvals_off_drops_a_held_answer() {
    let w = World::new();
    let (g, request) = w.word().await;
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    let options = approval::owner::OffOptions {
        remove_devices: true,
        without_hub: false,
    };
    w.hub.with(|s| s.decisions.clear());
    cylinder::approvals_cli::off(&w.app, &w.owner, &w.hub, options)
        .await
        .unwrap();
    w.advance(HOLD);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
    assert_eq!(held(&w, &request.id), None);
    grant::deny(&w.app, &g, DecidedBy::Orchestrator, Some("no")).unwrap();
}

#[tokio::test]
async fn an_orchestrator_cannot_answer_a_held_request() {
    let w = World::new();
    let (g, request) = w.word().await;
    w.answer(&request, &w.phone.deny(&request, w.clock_now(), "no"))
        .await;
    w.advance(2000);
    let e = approve::approve(&w.app, &g, &reason("the release")).unwrap_err();
    assert_eq!(e.code, "approval.held");
    assert!(e.message.contains(" 5 s"), "{e}");
    let e = grant::deny(&w.app, &g, DecidedBy::Orchestrator, Some("mine")).unwrap_err();
    assert_eq!(e.code, "approval.held");
    w.advance(4000);
    let e = approve::approve(&w.app, &g, &reason("the release")).unwrap_err();
    // Nobody looked yet, but the time is over: still not the orchestrator's.
    assert_eq!(e.code, "approval.held");
    grant::sweep(&w.app).unwrap();
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Denied);
    assert_eq!(grant.note.as_deref(), Some("no"));
}

#[tokio::test]
async fn the_owner_at_the_box_is_told_an_answer_is_held() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.answer(&request, &w.phone.deny(&request, w.clock_now(), "no"))
        .await;
    // Before anybody is asked for anything.
    for e in [
        approve::approve_here(&w.app, &g, Choice::default()).unwrap_err(),
        approve::deny_here(&w.app, &g, Some("no")).unwrap_err(),
    ] {
        assert_eq!(e.code, "approval.held");
        assert!(e.message.contains(" 7 s"), "{e}");
    }
    // A decision signed before the answer came is no way around it, and no refused stranger's.
    let e = approval::owner::decide(
        &w.app,
        &w.owner.key,
        &request.id,
        Verb::Approve,
        &Choice::default(),
        None,
    )
    .unwrap_err();
    assert_eq!(e.code, "approval.held");
    assert_eq!(w.audited("approval.refused").len(), 0);
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Denied);
}

/// A second phone that may decide everything.
fn second_phone(w: &World) -> Phone {
    let other = Phone::new(5);
    let entry = other.entry("tablet", Presence::Biometry, &BOTH);
    w.publish(|r| r.devices.push(entry));
    other
}

#[tokio::test]
async fn a_second_device_cannot_answer_a_held_request() {
    let w = World::new();
    let tablet = second_phone(&w);
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.advance(1000);
    let denial = tablet.deny(&request, w.clock_now(), "no");
    let report = w.answer(&request, &denial).await;
    assert!(report.refused[0].ends_with("decided"), "{report:?}");
    // The hub hears both: what was refused, and what is held all the same.
    let told = told(&w);
    assert_eq!(told.refusal.unwrap().code, "decided");
    assert_eq!(told.held.unwrap().decision, digest(&approval));
    // Nor the same device with another answer.
    let changed = w.phone.deny(&request, w.clock_now(), "changed my mind");
    let report = w.answer(&request, &changed).await;
    assert!(report.refused[0].ends_with("decided"), "{report:?}");
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Approved);
    assert_eq!(grant.device, Some(w.phone.id()));
}

#[tokio::test]
async fn an_approval_taken_back_waits_again() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let before = grant::result(&w.app, &w.grant(&g));
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.advance(3000);
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    let report = w.command(std::slice::from_ref(&undo)).await;
    assert_eq!(report.over, std::slice::from_ref(&request.id));
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    let undone = told(&w).undone.unwrap();
    assert_eq!(undone.decision, digest(&approval));
    assert_eq!((undone.device, undone.at), (w.phone.id(), T + 3000));
    let audit = w.audited("approval.undone");
    assert_eq!(audit.len(), 1);
    assert_eq!(
        audit[0]["data"]["command"],
        serde_json::to_value(&undo).unwrap()
    );
    // Exactly as before the answer, also long after.
    w.hub.with(|s| s.decisions.clear());
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Pending);
    assert_eq!(grant.issued_at, None);
    let after = grant::result(&w.app, &grant);
    assert_eq!((after.json, after.text), (before.json, before.text));
    assert_eq!(w.request(&request.id).bytes(), request.bytes());
    assert_eq!(w.audited("grant.approved").len(), 0);
    // A new answer is a new decision, and nobody is shut out.
    let again = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &again).await;
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
    let kept = &w.audited("grant.approved")[0]["data"]["decision"];
    assert_eq!(*kept, serde_json::to_value(&again).unwrap());
}

#[tokio::test]
async fn a_denial_taken_back_waits_again() {
    let w = World::new();
    let (g, request) = w.word().await;
    let denial = w.phone.deny(&request, w.clock_now(), "no");
    w.answer(&request, &denial).await;
    let undo = w.phone.undo("cm_1", &request, &denial, w.clock_now());
    w.command(&[undo]).await;
    w.hub.with(|s| s.decisions.clear());
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!((grant.state, grant.note), (State::Pending, None));
    // Open to everyone who could decide it before, an orchestrator included.
    approve::approve(&w.app, &g, &reason("the release")).unwrap();
    assert_eq!(w.grant(&g).decided_by.as_deref(), Some("orchestrator"));
}

#[tokio::test]
async fn a_decision_taken_back_never_counts_again() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    // Both lie at the hub, and the box hears of them in one answer.
    w.hub.with(|s| s.commands = vec![undo.clone()]);
    w.answer(&request, &approval).await;
    assert_eq!(held(&w, &request.id), None);
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    // The hub did not hear it and hands both over again, or a job hands over an old answer
    // without the take-back.
    for commands in [vec![undo], vec![]] {
        w.hub.with(|s| s.commands = commands);
        for _ in 0..3 {
            w.sync().await;
            assert_eq!(held(&w, &request.id), None);
            w.advance(HOLD);
        }
        // It is told again that it was taken back.
        assert_eq!(told(&w).undone.unwrap().decision, digest(&approval));
    }
    assert_eq!(w.grant(&g).state, State::Pending);
    assert_eq!(w.audited("grant.approved").len(), 0);
    assert_eq!(w.audited("approval.undone").len(), 1);
}

#[tokio::test]
async fn a_take_back_that_comes_first_counts() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    // Whoever carries the answer left the decision out.
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    w.command(&[undo]).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    w.answer(&request, &approval).await;
    assert_eq!(held(&w, &request.id), None);
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Pending);
}

#[tokio::test]
async fn an_undo_of_a_box_that_was_away_still_counts() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    w.hub.with(|s| s.commands = vec![undo]);
    w.advance(50 * MINUTE);
    w.answer(&request, &approval).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Pending);
}

#[tokio::test]
async fn any_device_that_may_decide_takes_back() {
    let w = World::new();
    let tablet = second_phone(&w);
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.command(&[tablet.undo("cm_1", &request, &approval, w.clock_now())])
        .await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    assert_eq!(told(&w).undone.unwrap().device, tablet.id());
    // The second one finds nothing.
    w.command(&[w.phone.undo("cm_2", &request, &approval, w.clock_now())])
        .await;
    assert_eq!(results(&w), [("cm_2".to_owned(), CommandState::Refused)]);
    w.hub.with(|s| s.decisions.clear());
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Pending);
}

#[tokio::test]
async fn a_word_device_cannot_take_back_strong() {
    let w = World::new();
    let watch = Phone::new(3);
    let entry = watch.entry("watch", Presence::Biometry, &[Tier::Word]);
    w.publish(|r| r.devices.push(entry));
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.command(&[watch.undo("cm_1", &request, &approval, w.clock_now())])
        .await;
    let told = &w.hub.last().commands[0];
    assert_eq!(told.state, CommandState::Refused);
    assert_eq!(
        told.message.as_deref(),
        Some("this device may not decide this tier")
    );
    assert_eq!(w.audited("approval.refused")[0]["data"]["reason"], "tier");
    assert!(held(&w, &request.id).is_some());
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn a_strangers_undo_is_refused_once() {
    let w = World::new();
    let (_, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    let forged = Phone::new(7).undo("cm_1", &request, &approval, w.clock_now());
    w.command(std::slice::from_ref(&forged)).await;
    w.command(&[forged]).await;
    let refused = w.audited("approval.refused");
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0]["data"]["reason"], "device");
    assert!(held(&w, &request.id).is_some());
    // It did not use the id up.
    w.command(&[w.phone.undo("cm_1", &request, &approval, w.clock_now())])
        .await;
    assert_eq!(held(&w, &request.id), None);
}

#[tokio::test]
async fn an_undo_after_the_end_is_expired() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    // It was sent in time and comes one moment too late.
    w.hub.with(|s| s.commands = vec![undo]);
    let report = w.settle().await;
    assert_eq!(report.approved, std::slice::from_ref(&g));
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Expired)]);
    assert_eq!(w.grant(&g).state, State::Approved);
    assert_eq!(w.audited("approval.undone").len(), 0);
    assert_eq!(told(&w).undone, None);

    // The same for a no.
    let (g, request) = w.strong().await;
    let denial = w.phone.deny(&request, w.clock_now(), "no");
    w.answer(&request, &denial).await;
    let undo = w.phone.undo("cm_2", &request, &denial, w.clock_now());
    w.hub.with(|s| s.commands = vec![undo]);
    w.settle().await;
    assert_eq!(results(&w), [("cm_2".to_owned(), CommandState::Expired)]);
    assert_eq!(w.grant(&g).state, State::Denied);
}

#[tokio::test]
async fn an_undo_names_its_decision() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let (_, other) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    let another = w.phone.deny(&request, w.clock_now(), "no");
    w.answer(&request, &approval).await;
    w.command(&[
        w.phone.undo("cm_1", &request, &another, w.clock_now()),
        // The right digest for another request.
        w.phone.undo("cm_2", &other, &approval, w.clock_now()),
    ])
    .await;
    let told = results(&w);
    assert_eq!(told[0], ("cm_1".to_owned(), CommandState::Refused));
    assert!(held(&w, &request.id).is_some());
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn an_undo_applies_once() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    w.command(std::slice::from_ref(&undo)).await;
    // Another answer is held when the same command comes again.
    w.advance(1000);
    let denial = w.phone.deny(&request, w.clock_now(), "no");
    w.answer(&request, &denial).await;
    w.command(&[undo]).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    assert_eq!(w.audited("approval.undone").len(), 1);
    assert!(held(&w, &request.id).is_some());
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Denied);
}

#[tokio::test]
async fn taken_back_after_the_deadline_expires() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.advance(HOUR - 2000);
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.advance(4000);
    let undo = w.phone.undo("cm_1", &request, &approval, w.clock_now());
    let out = w.command(&[undo]).await;
    assert_eq!(out.approved.len(), 0);
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Expired);
    assert_eq!(w.closed(&request.id).0, "expired");
    assert_eq!(w.audited("grant.approved").len(), 0);
}

#[tokio::test]
async fn a_held_request_does_not_run_out() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.advance(HOUR - 2000);
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    w.advance(4000);
    // After its deadline, before the end of the hold.
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
    w.advance(2000);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn once_counts_from_the_end_of_the_hold() {
    let w = World::new();
    let (g, request) = asked_by_a_job(&w).await;
    let taken = w.clock_now();
    w.answer(&request, &approve_with_scope(&w, &request, Scope::Once))
        .await;
    w.advance(HOLD);
    let look = grant::wait::look(&w.app, &g).await.unwrap();
    assert!(matches!(look, grant::wait::Look::Decided(_)));
    let grant = w.grant(&g);
    assert_eq!(
        (grant.state, grant.scope),
        (State::Active, Some(Scope::Once))
    );
    assert_eq!(grant.issued_at, Some(taken + HOLD));
    assert_eq!(grant.max_expires_at, Some(taken + HOLD + HOUR));
}

#[tokio::test]
async fn a_partial_approval_taken_back_narrows_nothing() {
    let w = World::new();
    let (g, request) = w.word().await;
    let before = w.grant(&g);
    let approval = approve_only(&w, &request, &[APP_META, APP_CODE]);
    w.answer(&request, &approval).await;
    // Not even while it is held.
    assert_eq!(w.grant(&g).request, before.request);
    w.command(&[w.phone.undo("cm_1", &request, &approval, w.clock_now())])
        .await;
    w.hub.with(|s| s.decisions.clear());
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Pending);
    assert_eq!(grant.request, before.request);
    assert_eq!((grant.refused, grant.summary), (vec![], before.summary));
    // The whole request can still be approved.
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.request.capabilities, before.request.capabilities);
    assert_eq!(grant.request.mode, before.request.mode);
}

#[tokio::test]
async fn a_held_partial_approval_narrows_at_the_end() {
    let w = World::new();
    let (g, request) = w.word().await;
    w.answer(&request, &approve_only(&w, &request, &[APP_META, APP_CODE]))
        .await;
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Approved);
    assert_eq!(grant.request.capabilities, [APP_CODE, APP_META]);
    assert_eq!(grant.refused.len(), 6);
}

#[tokio::test]
async fn ending_a_held_request_drops_the_answer() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    let report = w.command(&[w.phone.end("cm_1", &g, w.clock_now())]).await;
    assert!(report.commands > 0);
    assert_eq!(w.grant(&g).state, State::Ended);
    assert_eq!(held(&w, &request.id), None);
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Ended);
    assert_eq!(
        w.closed(&request.id),
        ("withdrawn".into(), Some("device".into()))
    );
    assert_eq!(w.audited("grant.approved").len(), 0);
    // Taking back what is gone is no "too late": nothing was allowed.
    w.command(&[w.phone.undo("cm_2", &request, &approval, w.clock_now())])
        .await;
    assert_eq!(results(&w), [("cm_2".to_owned(), CommandState::Refused)]);
}

#[tokio::test]
async fn a_note_follows_a_held_denial() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let first = w.phone.deny(&request, w.clock_now(), "");
    w.answer(&request, &first).await;
    w.advance(2000);
    let hold = w.phone.hold("cm_1", &request, &first, w.clock_now());
    w.command(&[hold]).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    assert_eq!(held(&w, &request.id), Some((T, T + 120_000)));
    assert_eq!(told(&w).held.unwrap().until, T + 120_000);
    w.advance(30_000);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
    let noted = w.phone.deny(&request, w.clock_now(), "use the reader");
    w.answer(&request, &noted).await;
    // Its own six seconds, and it can be taken back like the first.
    let now = w.clock_now();
    assert_eq!(held(&w, &request.id), Some((now, now + HOLD)));
    let audit = w.audited("approval.held");
    assert_eq!(audit[1]["data"]["replaces"], digest(&first).as_str());
    assert_eq!(
        told(&w).held.unwrap().note.as_deref(),
        Some("use the reader")
    );
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Denied);
    let shown = grant::result(&w.app, &grant).text;
    assert!(shown.contains("owner says: \"use the reader\""), "{shown}");
}

#[tokio::test]
async fn a_denial_held_longer_counts_without_a_note() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let first = w.phone.deny(&request, w.clock_now(), "");
    w.hub.with(|s| {
        s.commands = vec![w.phone.hold("cm_1", &request, &first, T)];
    });
    w.answer(&request, &first).await;
    w.advance(120_000 - 1);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).state, State::Pending);
    w.advance(1);
    grant::sweep(&w.app).unwrap();
    let grant = w.grant(&g);
    assert_eq!((grant.state, grant.note), (State::Denied, None));
}

#[tokio::test]
async fn a_note_after_the_end_is_refused() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let first = w.phone.deny(&request, w.clock_now(), "");
    w.answer(&request, &first).await;
    w.advance(HOLD);
    let noted = w.phone.deny(&request, w.clock_now(), "too late");
    let report = w.answer(&request, &noted).await;
    assert!(
        report.refused.iter().any(|r| r.ends_with("decided")),
        "{report:?}"
    );
    let grant = w.grant(&g);
    assert_eq!((grant.state, grant.note), (State::Denied, None));
    assert_eq!(told(&w).state, ResolutionState::Denied);
}

#[tokio::test]
async fn an_older_denial_does_not_replace_a_newer_one() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let first = w.phone.deny(&request, w.clock_now(), "");
    w.answer(&request, &first).await;
    w.advance(1000);
    let noted = w.phone.deny(&request, w.clock_now(), "the note");
    w.answer(&request, &noted).await;
    let before = held(&w, &request.id);
    // Somebody hands the first one over again, and again.
    for _ in 0..3 {
        w.advance(1000);
        w.answer(&request, &first).await;
        assert_eq!(held(&w, &request.id), before);
    }
    w.advance(3000);
    grant::sweep(&w.app).unwrap();
    assert_eq!(w.grant(&g).note.as_deref(), Some("the note"));
}

#[tokio::test]
async fn a_replaced_denial_does_not_come_back_after_the_undo() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let first = w.phone.deny(&request, w.clock_now(), "");
    w.answer(&request, &first).await;
    let mut last = first.clone();
    for note in ["the note", "a better note"] {
        w.advance(1000);
        last = w.phone.deny(&request, w.clock_now(), note);
        w.answer(&request, &last).await;
    }
    let undo = w.phone.undo("cm_1", &request, &last, w.clock_now());
    w.command(&[undo]).await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Applied)]);
    // A job kept the first one and hands it over now.
    w.answer(&request, &first).await;
    assert_eq!(held(&w, &request.id), None);
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Pending);
    // A new denial counts as ever.
    let new = w.phone.deny(&request, w.clock_now(), "");
    w.answer(&request, &new).await;
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Denied);
}

#[tokio::test]
async fn a_note_may_come_after_the_deadline() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.advance(HOUR - 2000);
    let first = w.phone.deny(&request, w.clock_now(), "");
    w.hub.with(|s| {
        s.commands = vec![w.phone.hold("cm_1", &request, &first, w.clock_now())];
    });
    w.answer(&request, &first).await;
    w.advance(20_000);
    let noted = w.phone.deny(&request, w.clock_now(), "the note");
    let report = w.answer(&request, &noted).await;
    assert_eq!(report.refused, [""; 0]);
    w.settle().await;
    let grant = w.grant(&g);
    assert_eq!(grant.state, State::Denied);
    assert_eq!(grant.note.as_deref(), Some("the note"));
}

#[tokio::test]
async fn an_approval_is_not_held_longer() {
    let w = World::new();
    let (g, request) = w.strong().await;
    let approval = w.phone.approve(&request, w.clock_now());
    w.answer(&request, &approval).await;
    w.command(&[w.phone.hold("cm_1", &request, &approval, w.clock_now())])
        .await;
    assert_eq!(results(&w), [("cm_1".to_owned(), CommandState::Refused)]);
    assert_eq!(held(&w, &request.id), Some((T, T + HOLD)));
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
}

#[tokio::test]
async fn no_approval_over_a_held_denial() {
    let w = World::new();
    let (g, request) = w.strong().await;
    w.answer(&request, &w.phone.deny(&request, w.clock_now(), "no"))
        .await;
    w.advance(1000);
    let approval = w.phone.approve(&request, w.clock_now());
    let report = w.answer(&request, &approval).await;
    assert!(report.refused[0].ends_with("decided"), "{report:?}");
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Denied);
}

#[tokio::test]
async fn tables_of_an_older_cy_get_the_new_columns() {
    let mut w = World::new();
    let (g, request) = w.strong().await;
    {
        let journal = w.app.journal().unwrap();
        let conn = journal.store().raw();
        for (table, column) in [
            ("approval_requests", "held_body"),
            ("approval_requests", "held_sig"),
            ("approval_requests", "held_key"),
            ("approval_requests", "held_at"),
            ("approval_requests", "held_until"),
            ("approval_requests", "undone"),
            ("approval_commands", "request"),
            ("approval_commands", "undone"),
        ] {
            conn.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column}"))
                .unwrap();
        }
    }
    w.app = w.env.app_with(w.clock.clone());
    w.answer(&request, &w.phone.approve(&request, w.clock_now()))
        .await;
    assert!(held(&w, &request.id).is_some());
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
    // An older `cy` that decides a held request leaves the columns as they were.
    let (g, request) = w.word().await;
    w.answer(&request, &w.phone.deny(&request, w.clock_now(), "no"))
        .await;
    w.app
        .journal()
        .unwrap()
        .store()
        .raw()
        .execute_batch(&format!(
            "UPDATE grants SET state = 'approved', decided_by = 'orchestrator' WHERE id = '{g}';
             UPDATE approval_requests SET state = 'approved', decided_by = 'orchestrator'
             WHERE grant_id = '{g}';"
        ))
        .unwrap();
    w.settle().await;
    assert_eq!(w.grant(&g).state, State::Approved);
    let told = told(&w);
    assert_eq!((told.state, told.held), (ResolutionState::Approved, None));
}

/// `cy approve` and `cy deny` with the owner key in a Keychain root: a throwaway keychain file that
/// only this test program may read, and a fixed answer instead of Touch ID.
#[cfg(target_os = "macos")]
mod keychain {
    use std::process::Command;
    use std::sync::Arc;

    use std::sync::Mutex;
    use std::time::Duration;

    use cylinder::approval::compare::{Answer, Question};
    use cylinder::approval::owner::{LocalOwner, OwnerKey as _};
    use cylinder::presence::{Fixed, Presence, PresenceError};

    use super::*;

    struct Keychain(String);

    impl Keychain {
        fn new(dir: &std::path::Path) -> Self {
            let path = dir.join("cylinder-test.keychain-db");
            let path = path.to_str().unwrap().to_owned();
            for args in [
                vec!["create-keychain", "-p", "test-only", &path],
                vec!["set-keychain-settings", &path],
                vec!["unlock-keychain", "-p", "test-only", &path],
            ] {
                assert!(security(&args).0, "{args:?}");
            }
            Self(path)
        }
    }

    impl Drop for Keychain {
        fn drop(&mut self) {
            security(&["delete-keychain", &self.0]);
        }
    }

    fn security(args: &[&str]) -> (bool, String) {
        let out = Command::new("/usr/bin/security")
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out.status.success(), text)
    }

    /// An owner who confirms only one set of words, and how long each prompt could wait.
    struct Looks(&'static str, Mutex<Vec<Duration>>);

    impl Presence for Looks {
        fn confirm(&self, reason: &str) -> Result<(), PresenceError> {
            if reason.contains(self.0) {
                Ok(())
            } else {
                Err(PresenceError::Declined("other words".to_owned()))
            }
        }

        fn confirm_within(&self, reason: &str, timeout: Duration) -> Result<(), PresenceError> {
            self.1.lock().unwrap().push(timeout);
            self.confirm(reason)
        }
    }

    /// The words of a new device with the real owner key in a Keychain root.
    #[test]
    fn the_prompts_ask_for_the_words() {
        const WORDS: [&str; 6] = ["cushion", "fury", "foam", "depth", "pair", "traffic"];
        if std::env::var_os("CYLINDER_SKIP_MACOS_SECURITY_TESTS").is_some() {
            return;
        }
        let w = World::plain();
        let keychain = Keychain::new(&std::fs::canonicalize(w.env.dir.path()).unwrap());
        cylinder::secrets::root::init(&w.env.state, Some(keychain.0.clone().into())).unwrap();
        let question = |left: i64| {
            let ends_at = approval_support::T + left;
            Question::new("add it".to_owned(), String::new(), WORDS, ends_at)
        };
        let ask = |presence: Arc<dyn Presence>, left: i64| {
            let app = w.env.app_with(w.clock.clone()).with_presence(presence);
            LocalOwner::new(&app, None).compare(&question(left))
        };

        let looks = Arc::new(Looks(
            "cushion fury foam depth pair traffic",
            Mutex::default(),
        ));
        assert!(matches!(
            ask(looks.clone(), 10 * MINUTE),
            Ok(Answer::Right(_))
        ));
        let waits = looks.1.lock().unwrap().clone();
        assert!(waits.len() == 2 || waits.len() == 3);
        assert!(waits.iter().all(|w| *w == Duration::from_mins(3)));
        // No longer than the offer, and not at all after it.
        looks.1.lock().unwrap().clear();
        assert!(matches!(ask(looks.clone(), 5000), Ok(Answer::Right(_))));
        assert_eq!(looks.1.lock().unwrap()[0], Duration::from_secs(5));
        looks.1.lock().unwrap().clear();
        assert!(matches!(ask(looks.clone(), 0), Ok(Answer::None)));
        assert_eq!(looks.1.lock().unwrap().len(), 0);

        let at_once = Arc::new(Fixed::confirm());
        assert!(matches!(
            ask(at_once.clone(), 10 * MINUTE),
            Ok(Answer::Wrong)
        ));
        assert_eq!(at_once.asked().len(), 1);
        // Where no prompt can be shown it is an error, not three noes.
        let none = Arc::new(Fixed::new(Err(PresenceError::Unavailable("x".to_owned()))));
        let Err(e) = ask(none.clone(), 10 * MINUTE) else {
            panic!("nobody was asked")
        };
        assert_eq!((e.code, none.asked().len()), ("approval.no_presence", 1));
    }

    #[tokio::test]
    async fn cy_approve_signs_with_the_owner_key() {
        if std::env::var_os("CYLINDER_SKIP_MACOS_SECURITY_TESTS").is_some() {
            return;
        }
        let mut w = World::plain();
        let keychain = Keychain::new(&std::fs::canonicalize(w.env.dir.path()).unwrap());
        cylinder::secrets::root::init(&w.env.state, Some(keychain.0.clone().into())).unwrap();
        let yes = Arc::new(Fixed::confirm());
        w.app = w.env.app_with(w.clock.clone()).with_presence(yes.clone());
        let options = approval::owner::InitOptions {
            hub_urls: vec!["https://mac.example.ts.net".to_owned()],
            local_url: None,
        };
        let owner = approval::owner::LocalOwner::new(&w.app, None);
        let roster = approval::owner::init(&w.app, &owner, &options).unwrap();
        assert_eq!(yes.asked().len(), 1);

        // Both tiers, without a reason.
        for new in [strong(), word()] {
            let (g, id) = w.ask(new).await;
            let asked = yes.asked().len();
            let report = approve::approve_strong(&w.app, &g).unwrap();
            assert_eq!(report.json["state"], "approved");
            assert_eq!(yes.asked().len(), asked + 1);
            assert!(yes.asked()[asked].starts_with(&format!("approve grant {g}: ")));
            let grant = w.grant(&g);
            assert_eq!(grant.factor.as_deref(), Some("owner-key"));
            assert_eq!(
                w.closed(&id.unwrap()),
                ("approved".into(), Some("owner-key".into()))
            );
            let audit = w.audited("grant.approved").pop().unwrap();
            assert_eq!(
                audit["data"]["decision"]["key"],
                roster.owner_key.to_string().as_str()
            );
        }
        // What a job asked for, until it ends: the prompt says so and the signature covers it.
        let (parent, _) = w.ask(strong()).await;
        approve::approve_strong(&w.app, &parent).unwrap();
        grant::resume(&w.app, &parent).await.unwrap();
        let (g, id) = w.ask(child_of(&parent, word())).await;
        let report = approve::approve_here(&w.app, &g, Some(Scope::Job).into()).unwrap();
        assert_eq!(report.json["scope"], "job");
        let asked = yes.asked().pop().unwrap();
        let prompt = format!("approve grant {g} until the job ends: ");
        assert!(asked.starts_with(&prompt), "{asked}");
        assert_eq!(
            w.decision(&id.unwrap()).0["constraints"],
            json!({ "scope": "job" })
        );

        // Only a part: the prompt says which, and what is refused.
        let (g, _) = w.ask(word()).await;
        let choice = Choice {
            scope: None,
            only: Some(vec![APP_CODE.to_owned()]),
        };
        approve::approve_here(&w.app, &g, choice).unwrap();
        assert_eq!(w.grant(&g).request.capabilities, [APP_CODE, APP_META]);
        let asked = yes.asked().pop().unwrap();
        let prompt = format!(
            "approve grant {g} only in part: allow {APP_CODE}, {APP_META}; refuse \
             github:acme/lib#contents=write, "
        );
        assert!(asked.starts_with(&prompt), "{asked}");

        let (g, _) = w.ask(strong()).await;
        approve::deny_here(&w.app, &g, Some("not today")).unwrap();
        let grant = w.grant(&g);
        assert_eq!(grant.state, State::Denied);
        assert_eq!(grant.decided_by.as_deref(), Some("owner-key"));
        assert_eq!(grant.note.as_deref(), Some("not today"));

        // A declined prompt changes nothing; where none can be shown it stays pending.
        let (g, _) = w.ask(strong()).await;
        for (answer, code) in [
            (
                PresenceError::Declined("no".to_owned()),
                Some("approval.not_confirmed"),
            ),
            (PresenceError::Unavailable("no GUI".to_owned()), None),
        ] {
            let app = w
                .env
                .app_with(w.clock.clone())
                .with_presence(Arc::new(Fixed::new(Err(answer))));
            match (approve::approve_strong(&app, &g), code) {
                (Err(e), Some(code)) => assert_eq!(e.code, code),
                (Ok(report), None) => assert_eq!(report.json["reason"], "no presence prompt"),
                (other, _) => panic!("{other:?}"),
            }
            assert_eq!(w.grant(&g).state, State::Pending);
        }
    }
}

impl World {
    /// The signed decision kept with a request, and its key.
    fn decision(&self, request: &str) -> (serde_json::Value, String) {
        let audit = self.audited("grant.approved");
        let data = audit
            .iter()
            .map(|r| &r["data"])
            .find(|d| d["request"] == request)
            .unwrap();
        let signed: Signed = serde_json::from_value(data["decision"].clone()).unwrap();
        let body = serde_json::from_slice(&signed.body_bytes().unwrap()).unwrap();
        (body, signed.key)
    }

    fn clock_now(&self) -> i64 {
        cylinder::clock::Clock::now_ms(&*self.clock)
    }
}
