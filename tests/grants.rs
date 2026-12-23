//! grants and approvals: results, lifetimes, pending records, ending, lifecycle cleanup.

mod support;

use std::sync::Arc;

use cylinder::clock::{DAY, HOUR, MINUTE, ManualClock};
use cylinder::github::Mode;
use cylinder::grant::wait::{NoSync, Syncer, wait};
use cylinder::grant::{self, DecidedBy, NewGrant, Scope, State};
use cylinder::kernel::Requester;
use cylinder::redact::Secret;
use support::{Env, show};

fn id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

#[test]
fn auto_request_is_active_and_audited() {
    let env = Env::new();
    let v = env.grant(&["w1", "--repo", "acme/app"], 0);
    assert_eq!(v["state"], "active");
    assert_eq!(v["verdict"], "auto");
    assert_eq!(v["capabilities"][0], "github:acme/app#contents=write");
    let g = id(&v);
    assert!(env.ws.join(&g).join("env").exists());
    let audit = env.audit();
    assert!(
        audit
            .iter()
            .any(|r| r["action"] == "grant.issued" && r["subject"] == g.as_str())
    );
    if cfg!(target_os = "macos") {
        assert!(
            v["warnings"][0]
                .as_str()
                .unwrap()
                .starts_with("separation: none")
        );
    }
}

#[test]
fn denied_request_exits_4_and_issues_nothing() {
    let env = Env::new();
    std::fs::write(
        env.config.join("cylinder.toml"),
        std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap()
            + "\n[profiles.admin]\ncapabilities = [\"github:{repo}#administration=write\"]\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "admin", "--repo", "acme/app"], 4);
    assert_eq!(v["state"], "denied");
    assert!(!env.ws.join(id(&v)).exists());
    assert_eq!(
        env.fake.state().count("GET", "/repos/"),
        0,
        "nothing issued"
    );
}

#[test]
fn an_orchestrator_approves_a_word_grant_in_its_own_name() {
    let env = Env::new();
    let pending = env.grant(&["w1", "--repo", "acme/app", "--repo", "acme/lib"], 3);
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["needs"], "word");
    assert!(pending.get("code").is_none(), "{pending}");
    let gid = id(&pending);
    let shown = env.cy().args(["grant", "show", &gid]).output().unwrap();
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(
        shown.contains(&format!("cy approve {gid} --reason")),
        "{shown}"
    );
    // Without a word of its own it approves nothing.
    let long = "x".repeat(201);
    for (reason, error) in [
        (" \u{200b} ", "approval.reason_missing"),
        (long.as_str(), "approval.note_too_long"),
    ] {
        let (status, refused, _) = env.json(&["approve", &gid, "--reason", reason]);
        assert_eq!(status, Some(2));
        assert_eq!(refused["error"]["code"], error);
    }
    // Without a reason the owner is asked, and there is no terminal here.
    let (status, waiting, out) = env.json(&["approve", &gid]);
    assert_eq!(status, Some(3), "{}", show(&out));
    assert_eq!(waiting["needs"], "word");
    assert_eq!(env.json(&["grant", "show", &gid]).1["state"], "pending");
    // Approved by a second process; the record says who and why, and claims no owner.
    let reason = "both belong to\nthe release";
    let (status, approved, out) = env.json(&["approve", &gid, "--reason", reason]);
    assert_eq!(status, Some(3), "{}", show(&out));
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["decided_by"], "orchestrator");
    assert_eq!(approved["note"], "both belong to the release");
    let audit = records(&env, "grant.approved", &gid);
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["decided_by"], "orchestrator");
    assert_eq!(audit[0]["reason"], "both belong to the release");
    assert!(audit[0]["factor"].is_null() && audit[0].get("quote").is_none());
    assert!(
        audit[0]["summary"]
            .as_str()
            .unwrap()
            .contains("writes to 2 repositories")
    );
    let shown = env.cy().args(["grant", "show", &gid]).output().unwrap();
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(
        shown.contains("orchestrator says: \"both belong to the release\""),
        "{shown}"
    );
    assert!(!shown.contains("owner says"), "{shown}");
    let (status, resumed, out) = env.json(&["grant", "resume", &gid]);
    assert_eq!(status, Some(0), "{}", show(&out));
    assert_eq!(resumed["state"], "active");
}

#[test]
fn quote_is_recorded_as_the_orchestrators() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let (_, v, out) = env.json(&["approve", &g, "--quote", "yes K7QX2M"]);
    assert_eq!(v["state"], "approved", "{}", show(&out));
    assert_eq!(v["decided_by"], "orchestrator");
    let audit = records(&env, "grant.approved", &g);
    assert_eq!(audit[0]["reason"], "yes K7QX2M");
}

#[test]
fn an_orchestrator_denies_in_its_own_name() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let (status, e, _) = env.json(&["deny", &g]);
    assert_eq!(status, Some(2));
    assert_eq!(e["error"]["code"], "approval.reason_missing");
    let (status, v, out) = env.json(&["deny", &g, "--reason", "one is enough"]);
    assert_eq!(status, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "denied");
    assert_eq!(v["decided_by"], "orchestrator");
    let audit = records(&env, "grant.denied", &g);
    assert_eq!(audit[0]["by"], "orchestrator");
    assert_eq!(audit[0]["reason"], "one is enough");
}

#[test]
fn expired_pending_request_cannot_be_approved() {
    let env = Env::new();
    let clock = Arc::new(ManualClock::at(jiff::Timestamp::now().as_millisecond()));
    let app = env.app_with(clock.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let report = rt
        .block_on(grant::request(
            &app,
            NewGrant {
                subject: "w1".into(),
                profile: "github-worker".into(),
                repos: vec!["acme/app".into(), "acme/lib".into()],
                what: Some("Change both".into()),
                why: Some("They belong together".into()),
                ..NewGrant::default()
            },
        ))
        .unwrap();
    let g = report.json["grant"].as_str().unwrap().to_owned();
    clock.advance(HOUR + 1);
    let reason = grant::approve::Evidence::Reason("fine".into());
    let e = grant::approve::approve(&app, &g, &reason).unwrap_err();
    assert_eq!(e.code, "approval.expired");
    let journal = app.journal().unwrap();
    assert_eq!(grant::get(&journal, &g).unwrap().state, State::Expired);
}

#[test]
fn strong_request_stays_pending_without_a_terminal_and_checks_the_passphrase() {
    let env = Env::new();
    std::fs::write(
        env.config.join("cylinder.toml"),
        std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap()
            + "\n[profiles.deployer]\ncapabilities = [\"k8s:web#deploy\"]\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "deployer"], 3);
    assert_eq!(v["needs"], "strong");
    let g = id(&v);
    // No terminal: stays pending, exit 3, nothing waits.
    let (status, p, _) = env.json(&["approve", &g]);
    assert_eq!(status, Some(3));
    assert_eq!(p["state"], "pending");
    // No reason is enough for strong.
    for flag in ["--reason", "--quote"] {
        let (status, e, _) = env.json(&["approve", &g, flag, "the owner said yes"]);
        assert_eq!(status, Some(3));
        assert_eq!(e["error"]["code"], "approval.insufficient");
        assert_eq!(env.json(&["grant", "show", &g]).1["state"], "pending");
    }
    let app = env.app();
    app.rootstore()
        .set_passphrase(&Secret::new("correct horse battery"))
        .unwrap();
    let wrong = grant::approve::passphrase_factor(&app, &Secret::new("wrong horse battery"));
    assert_eq!(wrong.unwrap_err().code, "approval.wrong_passphrase");
    let factor =
        grant::approve::passphrase_factor(&app, &Secret::new("correct horse battery")).unwrap();
    let r = grant::approve::approve(&app, &g, &grant::approve::Evidence::Factor(factor)).unwrap();
    assert_eq!(r.json["state"], "approved");
}

#[test]
fn sliding_lifetime_and_maximum() {
    let env = Env::new();
    let start = jiff::Timestamp::now().as_millisecond();
    let clock = Arc::new(ManualClock::at(start));
    let app = env.app_with(clock.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let request = |subject: &str| {
        let r = rt
            .block_on(grant::request(
                &app,
                NewGrant {
                    subject: subject.into(),
                    profile: "github-worker".into(),
                    repos: vec!["acme/app".into()],
                    ..NewGrant::default()
                },
            ))
            .unwrap();
        r.json["grant"].as_str().unwrap().to_owned()
    };
    let journal = app.journal().unwrap();
    let busy = request("busy");
    let idle = request("idle");
    let mint = |g: &str| {
        let grant = grant::get(&journal, g).unwrap();
        rt.block_on(cylinder::cache::token(&app, &journal, &grant, "acme", None))
            .unwrap();
    };
    let live =
        |g: &str| grant::live(&journal, &grant::get(&journal, g).unwrap(), clock.now()).is_ok();
    mint(&idle);
    // Re-minted every 50 minutes for 30 hours: still active.
    for _ in 0..36 {
        clock.advance(50 * MINUTE);
        mint(&busy);
    }
    assert!(live(&busy), "busy grant alive after 30 h");
    // The idle grant expired 24 h after its last mint.
    assert!(!live(&idle), "idle grant expired");
    // The maximum lifetime holds even with steady use.
    while clock.now() < start + 7 * DAY - 50 * MINUTE {
        clock.advance(50 * MINUTE);
        mint(&busy);
    }
    assert!(live(&busy));
    clock.advance(HOUR);
    assert!(!live(&busy), "not alive past 7 days");
}

trait Now {
    fn now(&self) -> i64;
}

impl Now for ManualClock {
    fn now(&self) -> i64 {
        cylinder::clock::Clock::now_ms(self)
    }
}

#[test]
fn end_in_app_bot_mode_revokes_wipes_and_audits() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let out = env
        .cy()
        .args(["git-credential", "get", "--grant", &g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    let token = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("password=").map(str::to_owned))
        .unwrap();
    let (code, v, out) = env.json(&["grant", "end", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "ended");
    let st = env.fake.state();
    assert_eq!(
        st.revoked,
        vec![token.clone()],
        "DELETE /installation/token with that token"
    );
    assert_eq!(st.count("DELETE", "/installation/token"), 1);
    drop(st);
    assert!(!env.ws.join(&g).exists(), "workspace gone");
    assert!(!env.state.join("tokens").join(&g).exists(), "cache gone");
    assert!(
        env.audit()
            .iter()
            .any(|r| r["action"] == "grant.ended" && r["subject"] == g.as_str())
    );
    // Ending again does nothing and succeeds.
    let (code, v, _) = env.json(&["grant", "end", &g]);
    assert_eq!(code, Some(0));
    assert_eq!(v["ended"], false);
    // The journal row holds no usable token: it was sealed, then erased on disposal.
    let db = std::fs::read(env.state.join("cylinder.db")).unwrap();
    assert!(!String::from_utf8_lossy(&db).contains(&token));
}

#[test]
fn worker_exit_ends_the_grant() {
    let env = Env::new();
    for script in ["exit 0", "exit 7", "kill -9 $$"] {
        let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
        let out = env
            .cy()
            .args([
                "run",
                "--grant",
                &g,
                "--end-on-exit",
                "--",
                "sh",
                "-c",
                script,
            ])
            .output()
            .unwrap();
        let expected = match script {
            "exit 0" => 0,
            "exit 7" => 7,
            _ => 128 + 9,
        };
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{script}: {}",
            show(&out)
        );
        assert_eq!(
            env.json(&["grant", "show", &g]).1["state"],
            "ended",
            "{script}"
        );
        assert!(!env.ws.join(&g).exists());
    }
}

#[test]
fn killed_wrapper_is_reaped_by_the_next_call() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("cy"))
        .env_clear()
        .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
        .env("CYLINDER_STATE_DIR", &env.state)
        .env("CYLINDER_CONFIG_DIR", &env.config)
        .env("HOME", &env.home)
        .env("PATH", env.path())
        .args(["run", "--grant", &g, "--end-on-exit", "--", "sleep", "30"])
        .spawn()
        .unwrap();
    // Wait (by watching the record, bounded) until the wrapper holds the grant.
    let journal = cylinder::state::open_with(&env.state, &env.ws).unwrap();
    for _ in 0..200 {
        if grant::get(&journal, &g).unwrap().end_on_exit {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(grant::get(&journal, &g).unwrap().state, State::Active);
    // `cy git-credential get` is the hot path: it does not reap.
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    env.cy()
        .args(["git-credential", "get", "--grant", &g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    assert_eq!(grant::get(&journal, &g).unwrap().state, State::Active);
    let (code, v, out) = env.json(&["gc"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["reaped"][0], g.as_str());
    assert_eq!(grant::get(&journal, &g).unwrap().state, State::Ended);
}

#[test]
fn hot_path_does_not_collect_expired_grants() {
    let env = Env::new();
    let a = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let b = id(&env.grant(&["w2", "--repo", "acme/app"], 0));
    let journal = cylinder::state::open_with(&env.state, &env.ws).unwrap();
    let fiber = grant::get(&journal, &a).unwrap().fiber_id.unwrap();
    journal
        .set_expiry(&cylinder_core::Cause::new("test"), &fiber, Some(1))
        .unwrap();
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let out = env
        .cy()
        .args(["git-credential", "get", "--grant", &b])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("active")
    );
    // The expired grant itself is refused, and `cy gc` disposes it.
    let out = env
        .cy()
        .args(["git-credential", "get", "--grant", &a])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).is_empty());
    env.json(&["gc"]);
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("disposed")
    );
    assert_eq!(grant::get(&journal, &a).unwrap().state, State::Expired);
}

#[test]
fn job_requests_use_the_job_table() {
    let env = Env::new();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let mut cmd = env.cy();
    cmd.envs(env.workspace_env(&parent));
    let out = cmd
        .args([
            "--json",
            "grant",
            "w1-more",
            "--profile",
            "github-reader",
            "--repo",
            "acme/lib",
        ])
        .args(support::EXPLAINED)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", show(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["requester"], "job");
    assert_eq!(v["verdict"], "word");
    // A job cannot approve.
    let mut cmd = env.cy();
    cmd.envs(env.workspace_env(&parent));
    let out = cmd
        .args([
            "--json",
            "approve",
            v["grant"].as_str().unwrap(),
            "--reason",
            "I need it",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// Two repositories: `word`.
const WIDE: [&str; 5] = ["w1", "--repo", "acme/app", "--repo", "acme/lib"];

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn records(env: &Env, action: &str, grant: &str) -> Vec<serde_json::Value> {
    env.audit()
        .into_iter()
        .filter(|r| r["action"] == action && r["subject"] == grant)
        .map(|r| r["data"].clone())
        .collect()
}

fn later(env: &Env, ms: i64) -> cylinder::app::App {
    let now = jiff::Timestamp::now().as_millisecond();
    env.app_with(Arc::new(ManualClock::at(now + ms)))
}

fn device(max_ttl_ms: Option<i64>) -> grant::approve::Applied {
    grant::approve::Applied {
        held: None,
        factor: "approver-device".into(),
        decided_by: DecidedBy::Device,
        device: Some("dv_1".into()),
        max_ttl_ms,
        scope: None,
        only: None,
        note: Some("ok for today".into()),
        audit: serde_json::json!({ "decision": { "sig": "abc" }, "verdict": "forged" }),
    }
}

#[test]
fn an_overdue_pending_grant_is_expired_by_list() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    // Three weeks ago, as an older `cy` left it.
    let journal = cylinder::state::open_with(&env.state, &env.ws).unwrap();
    journal
        .store()
        .write(|tx| {
            tx.conn().execute(
                "UPDATE grants SET pending_until = pending_until - ?1",
                [21 * DAY],
            )?;
            Ok(())
        })
        .unwrap();
    for _ in 0..2 {
        let (_, v, _) = env.json(&["grant", "list"]);
        assert_eq!(v["grants"][0]["state"], "expired");
    }
    let expired = records(&env, "grant.expired", &g);
    assert_eq!(expired.len(), 1, "{expired:?}");
    assert_eq!(expired[0]["pending"], true);
    assert_eq!(expired[0]["decided_by"], "system");
    let (code, v, _) = env.json(&["approve", &g, "--reason", "yes"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "approval.expired");
}

#[test]
fn a_report_never_shows_an_overdue_grant_as_pending() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let app = later(&env, HOUR + 1);
    let stale = grant::get(&app.journal().unwrap(), &g).unwrap();
    assert_eq!(stale.state, State::Pending);
    assert_eq!(grant::result(&app, &stale).json["state"], "expired");
}

#[test]
fn an_unused_approval_expires() {
    let env = Env::new();
    let v = env.grant(&WIDE, 3);
    let g = id(&v);
    env.json(&["approve", &g, "--reason", "fine"]);
    let app = later(&env, 2 * HOUR);
    let e = runtime().block_on(grant::resume(&app, &g)).unwrap_err();
    assert_eq!(e.code, "grant.expired");
    assert!(e.message.contains("not issued in time"), "{}", e.message);
    assert_eq!(env.json(&["grant", "show", &g]).1["state"], "expired");
    assert_eq!(records(&env, "grant.expired", &g)[0]["pending"], false);
    assert!(!env.ws.join(&g).exists());
}

#[test]
fn an_older_database_gains_the_new_columns() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let db = env.state.join("cylinder.db");
    let columns = [
        "explanation",
        "prompt",
        "note",
        "decided_by",
        "device",
        "approved_until",
        "scope",
        "command",
        "run_started_at",
    ];
    let conn = rusqlite::Connection::open(&db).unwrap();
    for column in columns {
        conn.execute_batch(&format!("ALTER TABLE grants DROP COLUMN {column}"))
            .unwrap();
    }
    drop(conn);
    let (code, v, out) = env.json(&["grant", "show", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "active");
    env.grant(&WIDE, 3);
}

#[test]
fn an_explanation_is_stored_and_shown_last() {
    let env = Env::new();
    let args = [
        "grant",
        "w1",
        "--repo",
        "acme/app",
        "--repo",
        "acme/lib",
        "--what",
        "Push the parser fix",
        "--why",
        "The release\nbuild fails",
    ];
    let (code, v, out) = env.json(&args);
    assert_eq!(code, Some(3), "{}", show(&out));
    let g = id(&v);
    let said = serde_json::json!({
        "what": "Push the parser fix", "why": "The release build fails",
    });
    assert_eq!(v["explanation"], said);
    assert_eq!(v["prompt"]["explanation"], said);
    assert_eq!(v["prompt"]["severity"], "elevated");
    assert!(
        v["prompt"]["risk"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["text"] == "escalated: writes to 2 repositories")
    );
    assert_eq!(records(&env, "grant.pending", &g)[0]["explanation"], said);
    let app = env.app();
    let grant = grant::get(&app.journal().unwrap(), &g).unwrap();
    let stored = grant::stored_prompt(&grant).unwrap();
    assert_eq!(stored.explanation.what, "Push the parser fix");
    let text = env.cy().args(["grant", "show", &g]).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&text.stdout).lines().last(),
        Some("requester says: \"Push the parser fix\" - why: \"The release build fails\"")
    );
}

#[test]
fn an_unexplained_request_is_refused() {
    let env = Env::new();
    let mut args = vec!["grant"];
    args.extend(WIDE);
    args.extend([
        "--max-ttl",
        "2d",
        "--what",
        "Fix it's name",
        "--why",
        " \n ",
    ]);
    let (code, v, _) = env.json(&args);
    assert_eq!(code, Some(2));
    assert_eq!(v["error"]["code"], "grant.explanation_missing");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("`--why` is missing"), "{message}");
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(
        hint.contains("--what:") && hint.contains("--why:"),
        "{hint}"
    );
    // The example is the same call, completed: running it works.
    let example = hint.split("own words): cy ").nth(1).unwrap();
    assert!(
        example.starts_with(
            "grant w1 --profile github-worker --repo acme/app --repo acme/lib --max-ttl 2d \
             --what 'Fix it'\\''s name' --why '"
        ),
        "{example}"
    );
    let out = env
        .cmd("sh")
        .env("CYLINDER_STATE_DIR", &env.state)
        .env("CYLINDER_CONFIG_DIR", &env.config)
        .args([
            "-c",
            &format!(
                "'{}' {example}",
                assert_cmd::cargo::cargo_bin("cy").display()
            ),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", show(&out));
    // Only that one was stored.
    let (_, v, _) = env.json(&["grant", "list"]);
    assert_eq!(v["grants"].as_array().unwrap().len(), 1);
    // Too long is refused, not cut.
    let long = "x".repeat(161);
    let mut args = vec!["grant"];
    args.extend(WIDE);
    args.extend(["--what", &long, "--why", "y"]);
    let (code, v, _) = env.json(&args);
    assert_eq!(code, Some(2));
    assert_eq!(v["error"]["code"], "grant.explanation_too_long");
}

#[test]
fn unseen_characters_never_reach_a_stored_request() {
    let env = Env::new();
    let ask = |what: &str, why: &str, harness: &str| {
        let mut args = vec!["grant"];
        args.extend(WIDE);
        args.extend(["--what", what, "--why", why, "--harness", harness]);
        let (code, v, _) = env.json(&args);
        (code, v)
    };
    // Characters that change the writing direction are dropped, and only then is it measured.
    let long = format!("\u{202e}{}\u{2069}", "é".repeat(160));
    let (code, v) = ask(&long, "It\u{202e} fails\u{061c}\u{200f}", "claude");
    assert_eq!(code, Some(3), "{v}");
    assert_eq!(v["explanation"]["what"], "é".repeat(160));
    assert_eq!(v["explanation"]["why"], "It fails");
    assert_eq!(v["prompt"]["explanation"], v["explanation"]);
    // Text nobody can see is no explanation.
    for blank in ["\u{200b}", "\u{200b} \u{feff}\u{2060}", "\u{202e}"] {
        let (code, e) = ask("Fix it", blank, "claude");
        assert_eq!(code, Some(2), "{e}");
        assert_eq!(e["error"]["code"], "grant.explanation_missing");
    }
    // The harness is a plain name.
    let (code, e) = ask("Fix it", "It fails", "clau\u{202e}de");
    assert_eq!(code, Some(2), "{e}");
    assert_eq!(e["error"]["code"], "grant.bad_harness");
    // The owner's note goes through the same cleaning.
    let (code, denied, _) = env.json(&["deny", &id(&v), "--note", "not\u{202e} today"]);
    assert_eq!(code, Some(0));
    assert_eq!(denied["note"], "not today");
}

#[test]
fn an_auto_grant_needs_no_explanation() {
    let env = Env::new();
    let v = env.grant(&["w1", "--repo", "acme/app"], 0);
    assert_eq!(v["state"], "active");
    assert!(v["explanation"].is_null());
    assert!(v["prompt"].is_null());
    let mut args = vec!["w2", "--repo", "acme/app"];
    args.extend(support::EXPLAINED);
    let v = env.grant(&args, 0);
    assert_eq!(v["explanation"]["what"], "Change the parser");
}

#[test]
fn a_pending_result_names_the_wait_command() {
    let env = Env::new();
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*#contents=write\"\nverdict = \"strong\"\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--repo", "acme/app"], 3);
    assert_eq!(v["state"], "pending");
    assert_eq!(v["needs"], "strong");
    assert!(v["pending_until"].is_string());
    assert!(v.get("request").is_some_and(serde_json::Value::is_null));
    assert_eq!(v["wait"], format!("cy grant wait {}", id(&v)));
}

#[test]
fn deny_moves_to_denied() {
    let env = Env::new();
    let v = env.grant(&WIDE, 3);
    let g = id(&v);
    let (code, denied, out) = env.json(&["deny", &g, "--note", "not\ntoday"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(denied["state"], "denied");
    assert_eq!(denied["note"], "not today");
    let audit = records(&env, "grant.denied", &g);
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["reason"], "not today");
    assert_eq!(audit[0]["by"], "orchestrator");
    // Decided once.
    let (_, e, _) = env.json(&["approve", &g, "--reason", "fine"]);
    assert_eq!(e["error"]["code"], "approval.not_pending");
    let e = grant::approve::apply_factor(&env.app(), &g, device(None)).unwrap_err();
    assert_eq!(e.code, "approval.not_pending");
    assert_eq!(
        env.json(&["deny", &g]).1["error"]["code"],
        "approval.not_pending"
    );
    let text = env.cy().args(["grant", "show", &g]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("orchestrator says: \"not today\""),
        "{}",
        show(&text)
    );
}

#[test]
fn a_job_cannot_deny() {
    let env = Env::new();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let g = id(&env.grant(&["w2", "--repo", "acme/app", "--repo", "acme/lib"], 3));
    let out = env
        .cy()
        .envs(env.workspace_env(&parent))
        .args(["--json", "deny", &g])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "approval.job");
    assert_eq!(env.json(&["grant", "show", &g]).1["state"], "pending");
}

#[test]
fn a_factor_approves_word_and_shortens_the_lifetime() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let app = env.app();
    let e = grant::approve::apply_factor(&app, &g, device(Some(8 * DAY))).unwrap_err();
    assert_eq!(e.code, "approval.constraints");
    let r = grant::approve::apply_factor(&app, &g, device(Some(HOUR))).unwrap();
    assert_eq!(r.json["state"], "approved");
    assert_eq!(r.json["decided_by"], "device");
    assert_eq!(r.json["device"], "dv_1");
    assert_eq!(r.json["note"], "ok for today");
    let audit = &records(&env, "grant.approved", &g)[0];
    assert_eq!(audit["decision"]["sig"], "abc");
    assert_eq!(audit["verdict"], "word", "cylinder's own fields win");
    assert_eq!(audit["factor"], "approver-device");
    assert_eq!(audit["decided_by"], "device");
    runtime().block_on(grant::resume(&app, &g)).unwrap();
    let issued = grant::get(&app.journal().unwrap(), &g).unwrap();
    assert_eq!(
        issued.max_expires_at.unwrap() - issued.issued_at.unwrap(),
        HOUR
    );
}

#[test]
fn wait_shows_the_owners_note() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    env.json(&["deny", &g, "--note", "use the reader profile"]);
    let out = env.cy().args(["grant", "wait", &g]).output().unwrap();
    assert_eq!(out.status.code(), Some(4), "{}", show(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("orchestrator says: \"use the reader profile\""),
        "{}",
        show(&out)
    );
}

#[test]
fn wait_times_out_pending() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let (code, v, out) = env.json(&["grant", "wait", &g, "--timeout", "1s"]);
    assert_eq!(code, Some(3), "{}", show(&out));
    assert_eq!(v["state"], "pending");
}

#[test]
fn wait_names_what_ended_the_request() {
    let env = Env::new();
    let withdrawn = id(&env.grant(&WIDE, 3));
    env.json(&["grant", "end", &withdrawn]);
    let (code, v, _) = env.json(&["grant", "wait", &withdrawn]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "grant.withdrawn");
    let old = id(&env.grant(&WIDE, 3));
    let app = later(&env, HOUR + 1);
    let e = runtime()
        .block_on(wait(&app, &old, MINUTE, &NoSync))
        .unwrap_err();
    assert_eq!(e.code, "grant.expired");
}

/// A hub that hands over the owner's approval on the first sync.
struct Approves<'a> {
    app: &'a cylinder::app::App,
    grant: &'a str,
    asked: std::cell::RefCell<Vec<Option<(String, u32)>>>,
}

impl Syncer for Approves<'_> {
    fn sync(&self, wait_on: Option<(&str, u32)>) -> cylinder::output::CyResult<bool> {
        self.asked
            .borrow_mut()
            .push(wait_on.map(|(r, s)| (r.to_owned(), s)));
        grant::approve::apply_factor(self.app, self.grant, device(None))?;
        Ok(true)
    }
}

#[test]
fn waiters_issue_an_approved_grant_once() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let app = env.app();
    // The table of the approval requests, as a box with a roster has it.
    app.journal()
        .unwrap()
        .store()
        .write(|tx| {
            tx.conn().execute_batch(&format!(
                "CREATE TABLE approval_requests (id TEXT PRIMARY KEY, grant_id TEXT);
                 INSERT INTO approval_requests VALUES ('ar_1', '{g}');"
            ))?;
            Ok(())
        })
        .unwrap();
    let hub = Approves {
        app: &app,
        grant: &g,
        asked: std::cell::RefCell::default(),
    };
    let other = env.app();
    let (a, b) = runtime().block_on(async {
        tokio::join!(
            wait(&app, &g, MINUTE, &hub),
            wait(&other, &g, MINUTE, &NoSync)
        )
    });
    for r in [a.unwrap(), b.unwrap()] {
        assert_eq!(r.json["state"], "active");
        assert_eq!(r.json["request"], "ar_1");
    }
    assert_eq!(*hub.asked.borrow(), [Some(("ar_1".to_owned(), 25))]);
    assert_eq!(records(&env, "grant.issued", &g).len(), 1);
    assert!(env.ws.join(&g).join("env").exists());
}

/// `cy --json grant <subject> --repo acme/lib` as a job in `parent`'s workspace.
fn ask_as_job(env: &Env, parent: &str, subject: &str, profile: &str) -> (i32, serde_json::Value) {
    let out = env
        .cy()
        .envs(env.workspace_env(parent))
        .args(["--json", "grant", subject, "--profile", profile])
        .args(["--repo", "acme/lib"])
        .args(support::EXPLAINED)
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", show(&out))),
    )
}

fn child_of(parent: &str) -> NewGrant {
    NewGrant {
        subject: "more".into(),
        profile: "github-reader".into(),
        repos: vec!["acme/lib".into()],
        requester: Some((Requester::Job, Some(parent.to_owned()))),
        what: Some("Read the parser".into()),
        why: Some("The bug is in its error path".into()),
        ..NewGrant::default()
    }
}

/// An active parent that may live two hours, on a clock the test moves.
fn short_parent(env: &Env) -> (Arc<ManualClock>, cylinder::app::App, String) {
    let clock = Arc::new(ManualClock::at(jiff::Timestamp::now().as_millisecond()));
    let app = env.app_with(clock.clone());
    let new = NewGrant {
        subject: "w1".into(),
        profile: "github-worker".into(),
        repos: vec!["acme/app".into()],
        max_ttl: Some("2h".into()),
        ..NewGrant::default()
    };
    let parent = id(&runtime().block_on(grant::request(&app, new)).unwrap().json);
    (clock, app, parent)
}

fn issued_child(app: &cylinder::app::App, parent: &str) -> String {
    let child = id(&runtime()
        .block_on(grant::request(app, child_of(parent)))
        .unwrap()
        .json);
    grant::approve::apply_factor(app, &child, device(None)).unwrap();
    let r = runtime().block_on(grant::resume(app, &child)).unwrap();
    assert_eq!(r.json["state"], "active");
    child
}

#[test]
fn a_job_asks_for_a_child_grant() {
    let env = Env::new();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let (code, v) = ask_as_job(&env, &parent, "w1-read", "github-reader");
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["needs"], "word");
    assert_eq!(v["requester"], "job");
    let stored = grant::get(&env.app().journal().unwrap(), &id(&v)).unwrap();
    assert_eq!(stored.request.parent.as_deref(), Some(parent.as_str()));
    // Writing needs an owner factor, although an orchestrator would get it at once.
    let (code, v) = ask_as_job(&env, &parent, "w1-write", "github-worker");
    assert_eq!((code, v["needs"].as_str()), (3, Some("strong")), "{v}");
    // Raw capabilities are not a thing a job can name; a profile that does not exist is refused.
    let (code, v) = ask_as_job(&env, &parent, "w1-x", "github:acme/lib#contents=write");
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["code"], "grant.unknown_profile");
}

#[test]
fn a_fourth_open_request_is_refused() {
    let env = Env::new();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let first = id(&ask_as_job(&env, &parent, "a", "github-reader").1);
    for subject in ["b", "c"] {
        assert_eq!(ask_as_job(&env, &parent, subject, "github-reader").0, 3);
    }
    let (code, v) = ask_as_job(&env, &parent, "d", "github-reader");
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "grant.request.limit");
    let refused = records(&env, "grant.request.refused", &parent);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["reason"], "grant.request.limit");
    assert_eq!(refused[0]["subject"], "d");
    // An approved one is still open; a withdrawn one makes room.
    grant::approve::apply_factor(&env.app(), &first, device(None)).unwrap();
    assert_eq!(ask_as_job(&env, &parent, "d", "github-reader").0, 1);
    env.json(&["grant", "end", &first]);
    assert_eq!(ask_as_job(&env, &parent, "d", "github-reader").0, 3);
    // Another job has its own three.
    let other = id(&env.grant(&["w2", "--repo", "acme/app"], 0));
    assert_eq!(ask_as_job(&env, &other, "e", "github-reader").0, 3);
}

#[test]
fn a_child_cannot_ask() {
    let env = Env::new();
    let app = env.app();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let child = issued_child(&app, &parent);
    let (code, v) = ask_as_job(&env, &child, "deeper", "github-reader");
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "grant.request.depth");
    assert_eq!(
        records(&env, "grant.request.refused", &child)[0]["reason"],
        "grant.request.depth"
    );
}

#[test]
fn a_job_keeps_the_mode_of_its_grant() {
    // This box's own default is `user`.
    let env = Env::new();
    let app = env.app();
    let ask = |parent: &str, mode: Option<Mode>| {
        let new = NewGrant {
            mode,
            ..child_of(parent)
        };
        runtime().block_on(grant::request(&app, new))
    };
    let bot = id(&env.grant(&["w1", "--repo", "acme/app", "--mode", "app-bot"], 0));
    let e = ask(&bot, Some(Mode::User)).unwrap_err();
    assert_eq!(e.code, "grant.request.mode");
    assert!(e.hint.unwrap().contains("orchestrator"));
    assert_eq!(
        records(&env, "grant.request.refused", &bot)[0]["reason"],
        "grant.request.mode"
    );
    for mode in [None, Some(Mode::AppBot)] {
        assert_eq!(ask(&bot, mode).unwrap().json["mode"], "app-bot", "{mode:?}");
    }
    let user = id(&env.grant(&["w2", "--repo", "acme/app"], 0));
    for (mode, gets) in [
        (None, "user"),
        (Some(Mode::User), "user"),
        (Some(Mode::AppBot), "app-bot"),
    ] {
        assert_eq!(ask(&user, mode).unwrap().json["mode"], gets, "{mode:?}");
    }
}

#[test]
fn a_job_whose_grant_is_over_cannot_ask() {
    let env = Env::new();
    let (clock, app, parent) = short_parent(&env);
    let ask = |parent: &str| {
        runtime()
            .block_on(grant::request(&app, child_of(parent)))
            .unwrap_err()
            .code
    };
    assert_eq!(ask("g_missing"), "grant.request.parent");
    // Past its end, although no command has marked it expired yet.
    clock.advance(2 * HOUR + 1);
    assert_eq!(ask(&parent), "grant.request.parent");
    env.json(&["grant", "end", &parent]);
    assert_eq!(ask(&parent), "grant.request.parent");
    assert_eq!(records(&env, "grant.request.refused", &parent).len(), 2);
}

#[test]
fn ending_a_parent_ends_its_children() {
    let env = Env::new();
    let app = env.app();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let active = issued_child(&app, &parent);
    let (_, v) = ask_as_job(&env, &parent, "waiting", "github-reader");
    let waiting = id(&v);
    let unrelated = id(&env.grant(&["w2", "--repo", "acme/app"], 0));
    let (code, v, out) = env.json(&["grant", "end", &parent]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["children"].as_array().unwrap().len(), 2);
    for child in [&active, &waiting] {
        assert_eq!(env.json(&["grant", "show", child]).1["state"], "ended");
        assert_eq!(
            records(&env, "grant.ended", child)[0]["reason"],
            "parent ended"
        );
    }
    assert!(!env.ws.join(&active).exists());
    assert_eq!(
        env.json(&["grant", "show", &unrelated]).1["state"],
        "active"
    );
}

#[test]
fn an_expired_parent_ends_its_children() {
    let env = Env::new();
    let (clock, app, parent) = short_parent(&env);
    let child = issued_child(&app, &parent);
    let journal = app.journal().unwrap();
    // The parent goes idle while its child would live on.
    let fiber = grant::get(&journal, &parent).unwrap().fiber_id.unwrap();
    let now = clock.now();
    journal
        .set_expiry(
            &cylinder_core::Cause::new("test"),
            &fiber,
            Some(now + MINUTE),
        )
        .unwrap();
    let record = || grant::get(&journal, &child).unwrap();
    grant::live(&journal, &record(), clock.now()).unwrap();
    clock.advance(2 * MINUTE);
    assert_eq!(
        grant::live(&journal, &record(), clock.now())
            .unwrap_err()
            .code,
        "grant.expired",
        "not alive without its parent, before any command noticed"
    );
    // What a later command finds: the parent is expired, the child follows.
    journal
        .set_expiry(&cylinder_core::Cause::new("test"), &fiber, Some(1))
        .unwrap();
    let (code, v, out) = env.json(&["gc"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["orphaned"][0], child.as_str());
    assert_eq!(grant::get(&journal, &parent).unwrap().state, State::Expired);
    assert_eq!(record().state, State::Ended);
    let ended = &records(&env, "grant.ended", &child)[0];
    assert_eq!(ended["reason"], "parent ended");
    assert_eq!(ended["decided_by"], "system");
}

#[test]
fn a_child_is_capped_by_its_parent() {
    let env = Env::new();
    let (clock, app, parent) = short_parent(&env);
    let journal = app.journal().unwrap();
    let ends = grant::get(&journal, &parent)
        .unwrap()
        .max_expires_at
        .unwrap();
    let child = issued_child(&app, &parent);
    let child = grant::get(&journal, &child).unwrap();
    assert!(child.max_expires_at.unwrap() <= ends);
    // The owner is told the lifetime it can really have.
    assert!(child.request.max_ttl_ms <= 2 * HOUR);
    // Nor may the request wait longer than the parent lives; issuing late gives what is left.
    clock.advance(HOUR + 30 * MINUTE);
    let late = id(&runtime()
        .block_on(grant::request(&app, child_of(&parent)))
        .unwrap()
        .json);
    assert_eq!(
        grant::get(&journal, &late).unwrap().pending_until,
        Some(ends)
    );
    grant::approve::apply_factor(&app, &late, device(None)).unwrap();
    clock.advance(20 * MINUTE);
    runtime().block_on(grant::resume(&app, &late)).unwrap();
    assert_eq!(
        grant::get(&journal, &late).unwrap().max_expires_at,
        Some(ends)
    );
}

/// A child of `parent` for `acme/lib` with write access, approved with `scope` and issued.
fn scoped_child(
    app: &cylinder::app::App,
    parent: &str,
    scope: Option<Scope>,
    command: &[&str],
) -> String {
    let new = NewGrant {
        profile: "github-worker".into(),
        command: command.iter().map(|a| (*a).to_owned()).collect(),
        max_ttl: Some("3d".into()),
        ..child_of(parent)
    };
    let child = id(&runtime().block_on(grant::request(app, new)).unwrap().json);
    let applied = grant::approve::Applied {
        scope,
        ..device(None)
    };
    grant::approve::apply_factor(app, &child, applied).unwrap();
    runtime().block_on(grant::resume(app, &child)).unwrap();
    child
}

/// What git gets for `repo` with the lease of `grant`: the password, or what was said instead.
fn credential(env: &Env, grant: &str, repo: &str) -> Result<String, String> {
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let out = env
        .cy()
        .args(["git-credential", "get", "--grant", grant])
        .write_stdin(format!("protocol=http\nhost={host}\npath={repo}.git\n"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("password=").map(str::to_owned))
        .ok_or_else(|| String::from_utf8_lossy(&out.stderr).into_owned())
}

fn worker(env: &Env) -> String {
    id(&env.grant(&["w1", "--repo", "acme/app"], 0))
}

fn run_error(out: &std::process::Output) -> String {
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", show(out)));
    v["error"]["code"].as_str().unwrap().to_owned()
}

#[test]
fn a_named_command_is_stored() {
    let env = Env::new();
    let parent = worker(&env);
    let ask = |command: &[&str]| {
        env.cy()
            .envs(env.workspace_env(&parent))
            .args(["--json", "grant", "more", "--repo", "acme/lib"])
            .args(support::EXPLAINED)
            .arg("--")
            .args(command)
            .output()
            .unwrap()
    };
    let out = ask(&["git", "push", "origin", "fix it"]);
    assert_eq!(out.status.code(), Some(3), "{}", show(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let command = serde_json::json!(["git", "push", "origin", "fix it"]);
    assert_eq!(v["command"], command);
    assert!(v["scope"].is_null(), "the owner has not picked yet");
    assert_eq!(
        records(&env, "grant.pending", &id(&v))[0]["command"],
        command
    );
    let text = env.cy().args(["grant", "show", &id(&v)]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .contains("requester names the command: git push origin 'fix it'"),
        "{}",
        show(&text)
    );
    // Only a job has something to name one for.
    let mut args = vec!["grant"];
    args.extend(WIDE);
    args.extend(support::EXPLAINED);
    args.extend(["--", "true"]);
    let (code, v, _) = env.json(&args);
    assert_eq!(code, Some(2));
    assert_eq!(v["error"]["code"], "grant.command_invalid");
}

#[test]
fn a_command_with_a_line_break_is_refused() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let too_many = vec!["a"; 33];
    for bad in [
        &["git", "commit", "-m", "a\nb"][..],
        &["git", "a\u{202e}b"],
        &too_many,
    ] {
        let new = NewGrant {
            command: bad.iter().map(|a| (*a).to_owned()).collect(),
            ..child_of(&parent)
        };
        let e = runtime().block_on(grant::request(&app, new)).unwrap_err();
        assert_eq!(e.code, "grant.command_invalid");
    }
    assert_eq!(grant::list(&app.journal().unwrap()).unwrap().len(), 1);
}

/// `cy approve` by the owner, with the passphrase; returns the grant's state too.
fn approve_as_owner(
    env: &Env,
    grant: &str,
    scope: Option<Scope>,
) -> (cylinder::output::CyResult<cylinder::output::Report>, String) {
    let app = env.app();
    app.rootstore()
        .set_passphrase(&Secret::new("correct horse battery"))
        .unwrap();
    let factor =
        grant::approve::passphrase_factor(&app, &Secret::new("correct horse battery")).unwrap();
    let evidence = grant::approve::Evidence::Factor(factor);
    let r = grant::approve::approve_with(&app, grant, &evidence, scope.into());
    let state = env.json(&["grant", "show", grant]).1["state"]
        .as_str()
        .unwrap()
        .to_owned();
    (r, state)
}

#[test]
fn cy_approve_takes_the_scope() {
    let env = Env::new();
    let parent = worker(&env);
    let (_, v) = ask_as_job(&env, &parent, "more", "github-reader");
    let g = id(&v);
    // `word`, by an orchestrator: the flag of the command line.
    let (_, r, out) = env.json(&["approve", &g, "--reason", "fine", "--scope", "job"]);
    assert_eq!(r["state"], "approved", "{}", show(&out));
    assert_eq!(r["scope"], "job");
    assert_eq!(records(&env, "grant.approved", &g)[0]["scope"], "job");
    // `strong`, with an owner factor.
    let (_, v) = ask_as_job(&env, &parent, "write", "github-worker");
    let (r, _) = approve_as_owner(&env, &id(&v), Some(Scope::Job));
    assert_eq!(r.unwrap().json["scope"], "job");
    // Only a job's request has one.
    let v = env.grant(&["w2", "--repo", "acme/app", "--repo", "acme/lib"], 3);
    let (r, state) = approve_as_owner(&env, &id(&v), Some(Scope::Once));
    assert_eq!(r.unwrap_err().code, "approval.constraints");
    assert_eq!(state, "pending");
    let (code, e, _) = env.json(&["approve", &id(&v), "--scope", "job"]);
    assert_eq!(code, Some(1));
    assert_eq!(e["error"]["code"], "approval.constraints");
    let (r, _) = approve_as_owner(&env, &id(&v), None);
    assert!(r.unwrap().json["scope"].is_null());
}

#[test]
fn cy_approve_without_a_terminal_takes_once() {
    let env = Env::new();
    let parent = worker(&env);
    let (_, v) = ask_as_job(&env, &parent, "more", "github-reader");
    let g = id(&v);
    let (_, r, _) = env.json(&["approve", &g, "--reason", "fine"]);
    assert_eq!(r["state"], "approved");
    assert_eq!(r["scope"], "once");
    assert_eq!(records(&env, "grant.approved", &g)[0]["scope"], "once");
    let (_, v) = ask_as_job(&env, &parent, "write", "github-worker");
    let (r, _) = approve_as_owner(&env, &id(&v), None);
    assert_eq!(r.unwrap().json["scope"], "once");
}

#[test]
fn an_automatic_child_is_for_one_run() {
    let env = Env::new();
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*#*=read\"\nverdict = \"auto\"\nrequester = \"job\"\n",
    )
    .unwrap();
    let parent = worker(&env);
    let (code, v) = ask_as_job(&env, &parent, "more", "github-reader");
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["scope"], "once");
}

#[test]
fn a_once_grant_is_capped() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let journal = app.journal().unwrap();
    let life = |g: &str| {
        let g = grant::get(&journal, g).unwrap();
        g.max_expires_at.unwrap() - g.issued_at.unwrap()
    };
    let once = scoped_child(&app, &parent, None, &[]);
    assert_eq!(life(&once), HOUR);
    let job = scoped_child(&app, &parent, Some(Scope::Job), &[]);
    assert_eq!(life(&job), 3 * DAY);
}

#[test]
fn a_once_grant_runs_once() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let g = scoped_child(&app, &parent, Some(Scope::Once), &[]);
    // A second run while the first one lives, from inside it.
    let cy = assert_cmd::cargo::cargo_bin("cy");
    let again = format!("'{}' --json run --grant {g} -- true", cy.display());
    let out = env
        .cy()
        .args(["run", "--grant", &g, "--", "sh", "-c", &again])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", show(&out));
    assert_eq!(run_error(&out), "grant.once.used");
    // And of two that start together only one marks the run.
    let g = scoped_child(&app, &parent, Some(Scope::Once), &[]);
    let journal = app.journal().unwrap();
    let record = grant::get(&journal, &g).unwrap();
    let start = || grant::scope::start_run(&journal, &record, &["true".into()], 1);
    start().unwrap();
    assert_eq!(start().unwrap_err().code, "grant.once.used");
}

#[test]
fn a_once_grant_ends_with_its_run() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    // Whatever the exit, although nobody said --end-on-exit; also when nothing could start.
    for (command, code) in [
        (&["true"][..], 0),
        (&["sh", "-c", "exit 7"], 7),
        (&["/does/not/exist"], 1),
    ] {
        let g = scoped_child(&app, &parent, None, &[]);
        let out = env
            .cy()
            .args(["run", "--grant", &g, "--"])
            .args(command)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{}", show(&out));
        assert_eq!(env.json(&["grant", "show", &g]).1["state"], "ended");
        assert!(!env.ws.join(&g).exists());
    }
    assert_eq!(env.json(&["grant", "show", &parent]).1["state"], "active");
}

#[test]
fn a_once_grant_mints_only_while_it_runs() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let g = scoped_child(&app, &parent, None, &[]);
    let refused = credential(&env, &g, "acme/lib").unwrap_err();
    assert!(refused.contains("grant.once.not_running"), "{refused}");
    // Holding the lock is not enough: no run has started.
    let lock = env.state.join("run").join(&g).join("lock");
    let held = cylinder::fsutil::lock(&lock).unwrap();
    let refused = credential(&env, &g, "acme/lib").unwrap_err();
    assert!(refused.contains("grant.once.not_running"), "{refused}");
    drop(held);
    // Inside the run git gets its token.
    let cy = assert_cmd::cargo::cargo_bin("cy");
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let script = format!(
        "printf 'protocol=http\\nhost={host}\\npath=acme/lib.git\\n' | \
         '{}' git-credential get --grant \"$CYLINDER_GRANT\"",
        cy.display()
    );
    let out = env
        .cy()
        .args(["run", "--grant", &g, "--", "sh", "-c", &script])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("password="),
        "{}",
        show(&out)
    );
    // A run whose wrapper died: started, nobody holds the lock, a token in the cache or not.
    let g = scoped_child(&app, &parent, None, &[]);
    let journal = app.journal().unwrap();
    let record = grant::get(&journal, &g).unwrap();
    let held = cylinder::fsutil::lock(&env.state.join("run").join(&g).join("lock")).unwrap();
    grant::scope::start_run(&journal, &record, &["true".into()], 1).unwrap();
    credential(&env, &g, "acme/lib").unwrap();
    drop(held);
    let refused = credential(&env, &g, "acme/lib").unwrap_err();
    assert!(refused.contains("grant.once.not_running"), "{refused}");
    env.json(&["gc"]);
    assert_eq!(env.json(&["grant", "show", &g]).1["state"], "ended");
}

#[test]
fn a_once_grant_runs_the_named_command() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let named = ["sh", "-c", "echo ran as $CYLINDER_GRANT"];
    // Without a command, and with the same one.
    for given in [&[][..], &named[..]] {
        let g = scoped_child(&app, &parent, None, &named);
        let mut cmd = env.cy();
        cmd.args(["run", "--grant", &g]);
        if !given.is_empty() {
            cmd.arg("--").args(given);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", show(&out));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!("ran as {g}")
        );
        let started = records(&env, "grant.run.started", &g);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0]["command"], serde_json::json!(named));
        assert_eq!(started[0]["named"], true);
    }
    // Without a named command there is nothing to start by itself.
    let g = scoped_child(&app, &parent, None, &[]);
    let out = env
        .cy()
        .args(["--json", "run", "--grant", &g])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", show(&out));
    assert_eq!(run_error(&out), "run.no_command");
}

#[test]
fn another_command_is_refused() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let g = scoped_child(&app, &parent, None, &["echo", "fix"]);
    let out = env
        .cy()
        .args(["--json", "run", "--grant", &g, "--", "echo", "other"])
        .output()
        .unwrap();
    assert_eq!(run_error(&out), "run.command_differs");
    // The run is not used.
    let out = env.cy().args(["run", "--grant", &g]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", show(&out));
}

#[test]
fn an_extension_is_served_through_the_parents_lease() {
    let env = Env::app_bot();
    let app = env.app();
    let parent = worker(&env);
    let refused = credential(&env, &parent, "acme/lib").unwrap_err();
    assert!(refused.contains("does not cover acme/lib"), "{refused}");
    let child = scoped_child(&app, &parent, Some(Scope::Job), &[]);
    let token = credential(&env, &parent, "acme/lib").unwrap();
    let minted = records(&env, "lease.minted", &child);
    assert_eq!(minted.len(), 1);
    assert_eq!(minted[0]["parent"], parent.as_str());
    // The job's own repository is still served by its own grant, with another token.
    assert_ne!(credential(&env, &parent, "acme/app").unwrap(), token);
    assert_eq!(records(&env, "lease.minted", &parent).len(), 1);
    // gh takes the same way.
    let seen = env.dir.path().join("gh-token");
    env.fake_bin(
        "gh",
        &format!(
            "#!/bin/sh\nprintf '%s' \"$GH_TOKEN\" > '{}'\n",
            seen.display()
        ),
    );
    let out = env
        .cy()
        .args(["gh-shim", "--grant", &parent, "--"])
        .args(["pr", "list", "-R", "acme/lib"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", show(&out));
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), token);
    // Ended alone, it serves nothing more.
    env.json(&["grant", "end", &child]);
    assert!(credential(&env, &parent, "acme/lib").is_err());
    credential(&env, &parent, "acme/app").unwrap();
}

#[test]
fn an_extension_leaves_the_parent_unchanged() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let journal = app.journal().unwrap();
    let before = grant::get(&journal, &parent).unwrap();
    let expiry = || {
        let fiber = before.fiber_id.as_deref().unwrap();
        journal.fiber(fiber).unwrap().expires_at
    };
    let expires = expiry();
    scoped_child(&app, &parent, Some(Scope::Job), &[]);
    credential(&env, &parent, "acme/lib").unwrap();
    assert_eq!(grant::get(&journal, &parent).unwrap(), before);
    assert_eq!(expiry(), expires);
}

#[test]
fn a_once_child_is_not_an_extension() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let g = scoped_child(&app, &parent, Some(Scope::Once), &[]);
    let refused = credential(&env, &parent, "acme/lib").unwrap_err();
    assert!(refused.contains("does not cover acme/lib"), "{refused}");
    // Also not while its run lives.
    let journal = app.journal().unwrap();
    let _held = cylinder::fsutil::lock(&env.state.join("run").join(&g).join("lock")).unwrap();
    let record = grant::get(&journal, &g).unwrap();
    grant::scope::start_run(&journal, &record, &["true".into()], 1).unwrap();
    assert!(credential(&env, &parent, "acme/lib").is_err());
}

#[test]
fn the_result_says_how_to_run_a_once_grant() {
    let env = Env::new();
    let app = env.app();
    let parent = worker(&env);
    let shown = |g: &str| env.json(&["grant", "show", g]).1;
    let named = scoped_child(&app, &parent, None, &["echo", "fix"]);
    let v = shown(&named);
    assert_eq!(v["scope"], "once");
    assert_eq!(v["command"], serde_json::json!(["echo", "fix"]));
    let help = v["help"].as_str().unwrap();
    assert!(
        help.contains(&format!("`cy run --grant {named}`")),
        "{help}"
    );
    let any = scoped_child(&app, &parent, None, &[]);
    let v = shown(&any);
    let help = v["help"].as_str().unwrap();
    assert!(
        help.contains(&format!("`cy run --grant {any} -- <command>`")),
        "{help}"
    );
    let job = scoped_child(&app, &parent, Some(Scope::Job), &[]);
    let v = shown(&job);
    assert_eq!(v["scope"], "job");
    let help = v["help"].as_str().unwrap();
    assert!(help.contains("own workspace now reach acme/lib"), "{help}");
    let (_, list, _) = env.json(&["grant", "list"]);
    let listed = list["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["grant"] == named.as_str())
        .unwrap();
    assert_eq!(listed["scope"], "once");
    assert_eq!(listed["command"], serde_json::json!(["echo", "fix"]));
}

// Approving in part

const APP_CODE: &str = "github:acme/app#contents=write";
const APP_ISSUES: &str = "github:acme/app#issues=write";
const APP_META: &str = "github:acme/app#metadata=read";
const LIB_CODE: &str = "github:acme/lib#contents=write";
const LIB_ISSUES: &str = "github:acme/lib#issues=write";
const LIB_META: &str = "github:acme/lib#metadata=read";

fn only(capabilities: &[&str]) -> Vec<String> {
    capabilities.iter().map(|c| (*c).to_owned()).collect()
}

/// The bodies of every mint of an installation token so far.
fn mints(env: &Env) -> Vec<serde_json::Value> {
    let st = env.fake.state();
    let minted =
        |r: &&support::fake_github::Req| r.method == "POST" && r.path.ends_with("/access_tokens");
    st.requests
        .iter()
        .filter(minted)
        .map(support::fake_github::Req::json)
        .collect()
}

#[test]
fn a_partial_approval_leaves_only_what_was_allowed() {
    let env = Env::new();
    let pending = env.grant(&WIDE, 3);
    assert_eq!(
        (&pending["mode"], &pending["partial"]),
        (&"user".into(), &true.into())
    );
    let g = id(&pending);
    let reason = "only the code of app";
    let (code, v, out) = env.json(&["approve", &g, "--only", APP_CODE, "--reason", reason]);
    assert_eq!(code, Some(3), "{}", show(&out));
    assert_eq!(v["state"], "approved");
    // What comes along is added; the level the request needed stays.
    assert_eq!(v["capabilities"], serde_json::json!([APP_CODE, APP_META]));
    assert_eq!(v["refused"].as_array().unwrap().len(), 6, "{v}");
    assert_eq!(
        (&v["verdict"], &v["partial"]),
        (&"word".into(), &false.into())
    );
    assert!(v["decided_at"].is_string());
    let audit = &records(&env, "grant.approved", &g)[0];
    assert_eq!(audit["refused"], v["refused"]);
    assert_eq!(audit["capabilities"], v["capabilities"]);
    let summary = v["summary"].as_str().unwrap();
    assert!(
        !summary.contains("acme/lib") && !summary.contains("issues"),
        "{summary}"
    );

    let (code, v, out) = env.json(&["grant", "resume", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    // GitHub cannot narrow the user token, so it is the App's.
    assert_eq!(
        (&v["mode"], &v["repos"]),
        (&"app-bot".into(), &serde_json::json!(["acme/app"]))
    );
    let token = credential(&env, &g, "acme/app").unwrap();
    assert!(token.starts_with("ghs_"));
    assert_eq!(
        mints(&env),
        [serde_json::json!({
            "repositories": ["app"], "permissions": { "contents": "write", "metadata": "read" },
        })]
    );
    let refused = credential(&env, &g, "acme/lib").unwrap_err();
    assert!(refused.contains("does not cover acme/lib"), "{refused}");
}

#[test]
fn a_partial_approval_that_does_not_fit_changes_nothing() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let other = "github:acme/app#administration=write";
    for wrong in [
        &[other][..],
        &[APP_CODE, other],
        &[APP_META],
        &["contents"],
        &[""],
    ] {
        let mut args = vec!["approve", &g, "--reason", "fine"];
        args.extend(wrong.iter().flat_map(|c| ["--only", c]));
        let (_, v, _) = env.json(&args);
        assert_eq!(v["error"]["code"], "approval.constraints", "{wrong:?}: {v}");
    }
    // A decision that comes in another way is checked in the transaction too, and completes nothing.
    let app = env.app();
    for wrong in [
        &[][..],
        &[APP_CODE],
        &[APP_CODE, APP_META, LIB_META],
        &[APP_META, other],
    ] {
        let applied = grant::approve::Applied {
            only: Some(only(wrong)),
            ..device(None)
        };
        let e = grant::approve::apply_factor(&app, &g, applied).unwrap_err();
        assert_eq!(e.code, "approval.constraints", "{wrong:?}");
    }
    let v = env.json(&["grant", "show", &g]).1;
    assert_eq!(
        (&v["state"], &v["refused"]),
        (&"pending".into(), &serde_json::json!([]))
    );
    assert_eq!(v["capabilities"].as_array().unwrap().len(), 8);
    // A list with everything is no list.
    let all: Vec<&str> = v["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.as_str())
        .collect();
    let applied = grant::approve::Applied {
        only: Some(only(&all)),
        ..device(None)
    };
    grant::approve::apply_factor(&app, &g, applied).unwrap();
    let v = env.json(&["grant", "show", &g]).1;
    assert_eq!(
        (&v["mode"], &v["refused"]),
        (&"user".into(), &serde_json::json!([]))
    );
}

#[test]
fn an_orchestrator_approves_no_part_of_a_strong_request() {
    let env = Env::new();
    let parent = worker(&env);
    let (_, v) = ask_as_job(&env, &parent, "more", "github-worker");
    assert_eq!(
        (&v["needs"], &v["partial"]),
        (&"strong".into(), &true.into())
    );
    let g = id(&v);
    let (code, v, _) = env.json(&["approve", &g, "--only", LIB_ISSUES, "--reason", "harmless"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (Some(3), Some("approval.insufficient"))
    );
    assert_eq!(env.json(&["grant", "show", &g]).1["state"], "pending");
}

#[test]
fn the_agent_is_told_what_was_refused() {
    let env = Env::new();
    let g = id(&env.grant(&WIDE, 3));
    let app = env.app();
    let applied = grant::approve::Applied {
        only: Some(only(&[APP_CODE, APP_META])),
        note: Some("no issues, please".into()),
        ..device(None)
    };
    grant::approve::apply_factor(&app, &g, applied).unwrap();
    let out = env.cy().args(["grant", "wait", &g]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", show(&out));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    for part in [
        "approved in part",
        &format!("allowed: {APP_CODE}, {APP_META}"),
        &format!("refused: {LIB_CODE}, "),
        APP_ISSUES,
        "owner says: \"no issues, please\"",
        "ask again with a better reason: cy grant w1 --profile github-worker --repo acme/app --repo acme/lib --what",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let v = env.json(&["grant", "show", &g]).1;
    assert!(v["help"].as_str().unwrap().contains("ask again"), "{v}");
    // Over is over.
    env.json(&["grant", "end", &g]);
    assert!(env.json(&["grant", "show", &g]).1["help"].is_null());
}

#[test]
fn a_refused_capability_is_not_given_to_the_job_by_a_rule() {
    let env = Env::with(&support::Setup {
        extra_config: "[profiles.issues]\ncapabilities = [\"github:{repo}#issues=write\"]\n"
            .to_owned(),
        ..support::Setup::default()
    });
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*#issues=write\"\nverdict = \"auto\"\nrequester = \"job\"\n",
    )
    .unwrap();
    let app = env.app();
    let parent = worker(&env);
    let ask = |subject: &str| ask_as_job(&env, &parent, subject, "issues").1;
    assert_eq!(ask("before")["verdict"], "auto");
    let (_, v) = ask_as_job(&env, &parent, "more", "github-worker");
    let applied = grant::approve::Applied {
        only: Some(only(&[LIB_CODE, LIB_META])),
        ..device(None)
    };
    grant::approve::apply_factor(&app, &id(&v), applied).unwrap();
    let v = ask("again");
    assert_eq!(
        (&v["state"], &v["verdict"]),
        (&"pending".into(), &"strong".into()),
        "{v}"
    );
    // The approver can change his mind.
    grant::approve::apply_factor(&app, &id(&v), device(None)).unwrap();
    // Another job is not held back.
    let other = id(&env.grant(&["w2", "--repo", "acme/app"], 0));
    assert_eq!(
        ask_as_job(&env, &other, "more", "issues").1["verdict"],
        "auto"
    );
}

/// A child of `parent` for `acme/lib`, of which `allowed` was approved with `scope`.
fn partial_child(app: &cylinder::app::App, parent: &str, scope: Scope, allowed: &[&str]) -> String {
    let new = NewGrant {
        profile: "github-worker".into(),
        ..child_of(parent)
    };
    let child = id(&runtime().block_on(grant::request(app, new)).unwrap().json);
    let applied = grant::approve::Applied {
        scope: Some(scope),
        only: Some(only(allowed)),
        ..device(None)
    };
    grant::approve::apply_factor(app, &child, applied).unwrap();
    runtime().block_on(grant::resume(app, &child)).unwrap();
    child
}

#[test]
fn a_partial_extension_takes_nothing_from_the_job() {
    let env = Env::app_bot();
    let app = env.app();
    // The job may read the library; the owner lets it write issues there, but not code.
    let parent = id(&env.grant(
        &["w1", "--profile", "github-reader", "--repo", "acme/lib"],
        0,
    ));
    let child = partial_child(&app, &parent, Scope::Job, &[LIB_ISSUES, LIB_META]);
    assert_eq!(
        grant::get(&app.journal().unwrap(), &child).unwrap().scope,
        Some(Scope::Job)
    );
    credential(&env, &parent, "acme/lib").unwrap();
    let minted = mints(&env).pop().unwrap();
    assert_eq!(minted["permissions"]["issues"], "write");
    assert_eq!(minted["permissions"]["contents"], "read", "{minted}");
}

#[test]
fn a_partial_once_grant_mints_only_what_was_allowed() {
    let env = Env::app_bot();
    let app = env.app();
    let parent = worker(&env);
    let child = partial_child(&app, &parent, Scope::Once, &[LIB_ISSUES, LIB_META]);
    assert!(
        credential(&env, &child, "acme/lib").is_err(),
        "not before its run"
    );
    let _held = cylinder::fsutil::lock(&env.state.join("run").join(&child).join("lock")).unwrap();
    let journal = app.journal().unwrap();
    let record = grant::get(&journal, &child).unwrap();
    grant::scope::start_run(&journal, &record, &["true".into()], 1).unwrap();
    credential(&env, &child, "acme/lib").unwrap();
    assert_eq!(
        mints(&env).pop().unwrap()["permissions"],
        serde_json::json!({ "issues": "write", "metadata": "read" })
    );
}

#[test]
fn a_part_is_offered_only_when_the_app_can_give_it() {
    let env = Env::new();
    // The App may not write issues: a token with less than all would still not be sure.
    env.fake.state().app_permissions["issues"] = "read".into();
    let v = env.grant(&WIDE, 3);
    assert_eq!(v["partial"], false);
    let audit = &records(&env, "grant.pending", &id(&v))[0];
    assert_eq!(audit["not_partial"], "github.permission_missing");
    let (_, e, _) = env.json(&["approve", &id(&v), "--only", APP_CODE, "--reason", "code"]);
    assert_eq!(e["error"]["code"], "approval.constraints");
    // As a whole it goes on with the user token, as before.
    env.json(&["approve", &id(&v), "--reason", "both"]);
    assert_eq!(env.json(&["grant", "resume", &id(&v)]).1["mode"], "user");
    // A repository without the App, and an account the owner did not list.
    env.fake.state().app_permissions["issues"] = "write".into();
    for (repo, why) in [
        ("acme/web", "github.repo_not_covered"),
        ("stranger/x", "github.account_not_allowed"),
    ] {
        let v = env.grant(&["w1", "--repo", "acme/app", "--repo", repo], 3);
        assert_eq!(v["partial"], false, "{repo}");
        assert_eq!(
            records(&env, "grant.pending", &id(&v))[0]["not_partial"],
            why
        );
    }
    // One thing to approve is nothing to pick from.
    let v = env
        .json(&[
            "grant",
            "w1",
            "--profile",
            "github-reader",
            "--repo",
            "acme/app",
        ])
        .1;
    assert_eq!(v["partial"], false);
}

#[test]
fn a_partial_grant_never_falls_back_to_the_user_token() {
    let env = Env::new();
    for lost in ["permission", "installation"] {
        let g = id(&env.grant(&WIDE, 3));
        env.json(&["approve", &g, "--only", APP_CODE, "--reason", "code"]);
        let installations = env.fake.state().installations.clone();
        if lost == "permission" {
            env.fake.state().app_permissions["contents"] = "read".into();
        } else {
            env.fake.state().installations.clear();
        }
        let (code, v, _) = env.json(&["grant", "resume", &g]);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (Some(1), Some("grant.partial.app")),
            "{v}"
        );
        let v = env.json(&["grant", "show", &g]).1;
        assert_eq!(v["state"], "approved", "the approval still counts");
        let error = v["error"].as_str().unwrap();
        assert!(error.contains("not issued with the user token"), "{error}");
        assert!(records(&env, "grant.issue_failed", &g)[0]["error"].is_string());
        assert_eq!(records(&env, "lease.minted", &g).len(), 0);
        assert!(credential(&env, &g, "acme/app").is_err());
        let mut st = env.fake.state();
        st.app_permissions["contents"] = "write".into();
        st.installations = installations;
    }
}
