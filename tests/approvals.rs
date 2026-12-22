//! The box side of remote approvals: signed requests, decisions, commands and the sync, against a
//! hub in memory and a device with software keys.

mod approval_support;
mod support;

use approval_support::{Phone, World, strong, word};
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
    assert_eq!(request.prompt.capabilities[0].capability, "deploy:web#run");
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
    let built = approval::request::build(&me, &grant, &prompt, None, HOUR).unwrap();
    assert_eq!(built.requester.job.as_deref(), Some("job  risk: none"));
    assert_eq!(built.requester.harness.as_deref(), Some("a b"));
    assert_eq!(built.prompt.explanation.what, "x  y");
    assert_eq!(built.prompt.explanation.why, "(no readable text)");
    assert_eq!(built.prompt.risk[0].text, "a b");
    assert_eq!(built.title, "p");
    // A capability is not cleaned: what cannot be signed as it is, is refused.
    prompt.capabilities[0].capability = "deploy:web\u{202e}#run".to_owned();
    let e = approval::request::build(&me, &grant, &prompt, None, HOUR).unwrap_err();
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
    let report = w.sync().await;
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
    assert_eq!(w.sync().await.denied, std::slice::from_ref(&g));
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
    assert_eq!(report.approved, std::slice::from_ref(&g));
    assert_eq!(report.refused, [""; 0]);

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
        (&one, &first, &["deploy:web#run"][..]),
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
