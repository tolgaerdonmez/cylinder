//! cli-contract: typed results, error shape, exit codes, no prompts, redaction, browser and
//! token rules.

mod support;

use support::{Env, show};

fn id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

#[test]
fn error_shape_and_exit_codes() {
    let env = Env::new();
    let (code, v, _) = env.json(&["grant", "end", "g_missing"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "grant.not_found");
    assert!(v["error"]["message"].is_string());
    assert!(v["error"]["hint"].is_string());
    let text = env
        .cy()
        .args(["grant", "end", "g_missing"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&text.stderr);
    assert!(
        stderr.contains("error: no grant `g_missing`") && stderr.contains("code: grant.not_found"),
        "{stderr}"
    );
    assert_eq!(
        env.cy()
            .args(["grant", "--bogus"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "not-a-repo"]);
    assert_eq!(code, Some(2));
    assert_eq!(v["error"]["code"], "grant.bad_repo");
}

#[test]
fn every_command_prints_one_json_document() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    for args in [
        vec!["gc"],
        vec!["doctor", "--offline"],
        vec!["grant", "list"],
        vec!["grant", "show", g.as_str()],
        vec!["github", "status"],
        vec!["grant", "end", g.as_str()],
    ] {
        let (code, v, out) = env.json(&args);
        assert_eq!(code, Some(0), "{args:?}: {}", show(&out));
        assert!(v.is_object(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).lines().count(),
            1,
            "{args:?}"
        );
    }
}

#[test]
fn strong_request_never_waits_for_input() {
    let env = Env::with(&support::Setup {
        extra_config: "[profiles.deployer]\ncapabilities = [\"k8s:web#deploy\"]\n".to_owned(),
        ..support::Setup::default()
    });
    let started = std::time::Instant::now();
    let v = env.grant(&["w1", "--profile", "deployer"], 3);
    assert_eq!(v["state"], "pending");
    assert!(started.elapsed().as_secs() < 10);
}

#[test]
fn planted_secret_never_reaches_stdout_or_stderr() {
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
    // GitHub fails the revocation with a message that contains the token.
    env.fake.state().revoke_echo_error = true;
    let check = |out: &std::process::Output| {
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!all.contains(&token), "token printed: {all}");
    };
    let end = env.cy().args(["grant", "end", &g]).output().unwrap();
    assert_eq!(end.status.code(), Some(1), "{}", show(&end));
    check(&end);
    check(
        &env.cy()
            .args(["--json", "grant", "end", &g])
            .output()
            .unwrap(),
    );
    let doctor = env.cy().args(["doctor", "--offline"]).output().unwrap();
    check(&doctor);
    assert!(
        String::from_utf8_lossy(&doctor.stdout).contains("failed: effect"),
        "{}",
        show(&doctor)
    );
    check(
        &env.cy()
            .args(["--json", "doctor", "--offline"])
            .output()
            .unwrap(),
    );
    let db = std::fs::read(env.state.join("cylinder.db")).unwrap();
    assert!(
        !String::from_utf8_lossy(&db).contains(&token),
        "token stored in the journal"
    );
    // Once GitHub recovers, gc finishes the revocation.
    env.fake.state().revoke_echo_error = false;
    let (code, _, out) = env.json(&["gc"]);
    assert_eq!(code, Some(0), "{}", show(&out));
}

#[test]
fn panic_output_is_scrubbed() {
    // The panic trigger is a debug-build test hook; release builds (the nix check) have none.
    if !cfg!(debug_assertions) {
        return;
    }
    let env = Env::new();
    let planted = "ghs_PLANTEDpanicSECRET0123456789";
    let out = env
        .cy()
        .env("CYLINDER_DEBUG_PANIC_WITH", planted)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("internal error"), "{stderr}");
    assert!(!stderr.contains(planted), "{stderr}");
}

#[test]
fn no_browser_without_a_terminal() {
    let env = Env::new();
    let marker = env.dir.path().join("browser-opened");
    for name in ["open", "xdg-open"] {
        env.fake_bin(name, &format!("#!/bin/sh\ntouch '{}'\n", marker.display()));
    }
    let out = env
        .cy()
        .args(["github", "login", "--box", "mac", "--open", "--force"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert!(!marker.exists(), "no browser launched without a terminal");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("/login/device"),
        "URL printed"
    );
}

#[test]
fn cy_token_refuses_a_shell() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    for args in [
        vec!["token", "--grant", g.as_str(), "--owner", "acme"],
        vec![
            "token",
            "--grant",
            g.as_str(),
            "--owner",
            "acme",
            "--for-shim",
        ],
    ] {
        let out = env.cy().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("token.refused"));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("ghu_"));
    }
}

#[test]
fn secret_has_no_debug_or_display() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/secret_debug.rs");
}
