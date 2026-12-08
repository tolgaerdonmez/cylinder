//! grants and approvals: results, lifetimes, pending records, ending, lifecycle cleanup.

mod support;

use std::sync::Arc;

use cylinder::clock::{DAY, HOUR, MINUTE, ManualClock};
use cylinder::grant::{self, NewGrant, State};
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
fn word_grant_approved_by_another_process_then_resumed() {
    let env = Env::new();
    let pending = env.grant(&["w1", "--repo", "acme/app", "--repo", "acme/lib"], 3);
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["needs"], "word");
    let gid = id(&pending);
    let code = pending["code"].as_str().unwrap().to_owned();
    // A quote without the code leaves it pending.
    let (status, refused, _) = env.json(&["approve", &gid, "--quote", "yes go ahead"]);
    assert_eq!(status, Some(1));
    assert_eq!(refused["error"]["code"], "approval.code_missing");
    assert_eq!(env.json(&["grant", "show", &gid]).1["state"], "pending");
    // With the code (any case), approved by a second process; audit has summary, code, quote.
    let quote = format!("evet {} tamam", code.to_lowercase());
    let (status, approved, out) = env.json(&["approve", &gid, "--quote", &quote]);
    assert_eq!(status, Some(3), "{}", show(&out));
    assert_eq!(approved["state"], "approved");
    let rec = env
        .audit()
        .into_iter()
        .find(|r| r["action"] == "grant.approved" && r["subject"] == gid.as_str())
        .unwrap();
    assert_eq!(rec["data"]["code"], code.as_str());
    assert_eq!(rec["data"]["quote"], quote.as_str());
    assert!(
        rec["data"]["summary"]
            .as_str()
            .unwrap()
            .contains("writes to 2 repositories")
    );
    let (status, resumed, out) = env.json(&["grant", "resume", &gid]);
    assert_eq!(status, Some(0), "{}", show(&out));
    assert_eq!(resumed["state"], "active");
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
                ..NewGrant::default()
            },
        ))
        .unwrap();
    let g = report.json["grant"].as_str().unwrap().to_owned();
    let code = report.json["code"].as_str().unwrap().to_owned();
    clock.advance(HOUR + 1);
    let e = grant::approve::approve(&app, &g, &grant::approve::Evidence::Quote(code)).unwrap_err();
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
            + "\n[profiles.deployer]\ncapabilities = [\"deploy:web#run\"]\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "deployer"], 3);
    assert_eq!(v["needs"], "strong");
    let g = id(&v);
    // No terminal: stays pending, exit 3, nothing waits.
    let (status, p, _) = env.json(&["approve", &g]);
    assert_eq!(status, Some(3));
    assert_eq!(p["state"], "pending");
    // A quote is not enough for strong.
    let (status, _, _) = env.json(&["approve", &g, "--quote", "yes"]);
    assert_eq!(status, Some(3));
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
        rt.block_on(cylinder::cache::token(&app, &journal, &grant, "acme"))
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
            "--quote",
            v["code"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}
