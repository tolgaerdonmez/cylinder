//! git-integration: the credential helper, environment-only git config, re-minting, agent
//! attribution on commits, hook chaining and the pushed-SHA audit.

mod support;

use std::os::unix::fs::PermissionsExt as _;

use std::path::{Path, PathBuf};

use support::{Env, show};

fn clone(env: &Env, grant: &str, owner: &str, name: &str) -> PathBuf {
    let dest = env.dir.path().join(format!("work-{grant}-{owner}-{name}"));
    let url = format!("{}/{owner}/{name}.git", env.fake.url);
    let out = env.git_as(
        grant,
        &["clone", "-q", &url, dest.to_str().unwrap()],
        env.dir.path(),
    );
    assert!(out.status.success(), "clone: {}", show(&out));
    dest
}

fn commit(env: &Env, grant: &str, repo: &Path, file: &str) {
    std::fs::write(repo.join(file), format!("{file}\n")).unwrap();
    let out = env.git_as(grant, &["add", file], repo);
    assert!(out.status.success(), "{}", show(&out));
    let out = env.git_as(grant, &["commit", "-q", "-m", &format!("add {file}")], repo);
    assert!(out.status.success(), "commit: {}", show(&out));
}

fn push(env: &Env, grant: &str, repo: &Path) -> std::process::Output {
    env.git_as(
        grant,
        &["push", "-q", "origin", "HEAD:refs/heads/work"],
        repo,
    )
}

fn grant_id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

#[test]
fn three_pushes_two_mints_in_app_bot_mode() {
    let env = Env::app_bot();
    env.bare_repo("acme", "app");
    let g = grant_id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let repo = clone(&env, &g, "acme", "app");
    commit(&env, &g, &repo, "a");
    assert!(push(&env, &g, &repo).status.success());
    commit(&env, &g, &repo, "b");
    assert!(push(&env, &g, &repo).status.success());
    // Force the cached token near expiry: the next push must re-mint transparently.
    let cache = env.state.join("tokens").join(&g).join("acme.json");
    let mut entry: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    entry["expires_at"] = (jiff::Timestamp::now().as_millisecond() + 60_000).into();
    std::fs::write(&cache, entry.to_string()).unwrap();
    commit(&env, &g, &repo, "c");
    let out = push(&env, &g, &repo);
    assert!(out.status.success(), "third push: {}", show(&out));
    assert_eq!(env.fake.state().mints, 2, "exactly two mints");
}

#[test]
fn user_mode_push_uses_the_user_token_and_names_the_agent() {
    let env = Env::new();
    env.bare_repo("acme", "app");
    let g = grant_id(&env.grant(
        &["caselaw-w1", "--repo", "acme/app", "--harness", "claude"],
        0,
    ));
    let repo = clone(&env, &g, "acme", "app");
    commit(&env, &g, &repo, "a");
    let out = push(&env, &g, &repo);
    assert!(out.status.success(), "push: {}", show(&out));
    let st = env.fake.state();
    assert!(
        st.git_auth.iter().all(|(_, t)| t.starts_with("ghu_")),
        "user token used"
    );
    assert_eq!(st.mints, 0, "no installation token in user mode");
    drop(st);
    let log = env.git_as(&g, &["log", "-1", "--format=%an|%ae|%cn|%B"], &repo);
    let text = String::from_utf8_lossy(&log.stdout);
    assert!(
        text.starts_with(
            "Ada Dev (agent: caselaw-w1)|ada@example.com|Ada Dev (agent: caselaw-w1)|"
        ),
        "{text}"
    );
    assert!(text.contains("Agent: caselaw-w1 (claude, mac)"), "{text}");
    // Environment-only configuration: the repository's own config has nothing of cylinder.
    let config = std::fs::read_to_string(repo.join(".git").join("config")).unwrap();
    assert!(
        !config.contains("cy") || !config.contains("credential"),
        "{config}"
    );
    assert!(!config.contains("credential"), "{config}");
    // Pushed SHAs are audited when the grant ends.
    let sha = String::from_utf8(env.git_as(&g, &["rev-parse", "HEAD"], &repo).stdout).unwrap();
    let (code, _, out) = env.json(&["grant", "end", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    let ended = env
        .audit()
        .into_iter()
        .find(|r| r["action"] == "grant.ended" && r["subject"] == g.as_str())
        .unwrap();
    assert_eq!(ended["data"]["pushed"][0]["sha"], sha.trim(), "{ended}");
}

#[test]
fn helper_answers_only_its_host_and_repositories() {
    let env = Env::new();
    let g = grant_id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let ask = |input: &str| {
        let out = env
            .cy()
            .args(["git-credential", "get", "--grant", &g])
            .write_stdin(input.to_owned())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let host = env.fake.url.trim_start_matches("http://");
    assert_eq!(
        ask("protocol=https\nhost=example.com\npath=acme/app.git\n"),
        ""
    );
    assert_eq!(
        ask(&format!("protocol=http\nhost={host}\npath=acme/lib.git\n")),
        "",
        "uncovered repository"
    );
    let answer = ask(&format!("protocol=http\nhost={host}\npath=acme/app.git\n"));
    assert!(answer.contains("password=ghu_"), "{answer}");
}

#[test]
fn two_owners_get_their_own_installation_tokens() {
    let env = Env::app_bot();
    let g = grant_id(&env.grant(
        &[
            "w1",
            "--profile",
            "github-reader",
            "--repo",
            "acme/app",
            "--repo",
            "other/site",
        ],
        0,
    ));
    let host = env.fake.url.trim_start_matches("http://");
    let token_for = |path: &str| {
        let out = env
            .cy()
            .args(["git-credential", "get", "--grant", &g])
            .write_stdin(format!("protocol=http\nhost={host}\npath={path}\n"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines()
            .find_map(|l| l.strip_prefix("password="))
            .unwrap()
            .to_owned()
    };
    let a = token_for("acme/app.git");
    let o = token_for("other/site.git");
    assert_ne!(a, o);
    let st = env.fake.state();
    assert_eq!(st.tokens[&a].installation, Some(11));
    assert_eq!(st.tokens[&o].installation, Some(22));
}

#[test]
fn ended_grant_fails_fast_without_prompt() {
    let env = Env::new();
    env.bare_repo("acme", "app");
    let g = grant_id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let repo = clone(&env, &g, "acme", "app");
    commit(&env, &g, &repo, "a");
    let (code, _, out) = env.json(&["grant", "end", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    // The workspace is gone; use its environment as captured before (a worker would still have it).
    let started = std::time::Instant::now();
    let mut cmd = env.cmd("git");
    let helper = format!(
        "!'{}' git-credential --grant {g}",
        assert_cmd::cargo::cargo_bin("cy").display()
    );
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("CYLINDER_STATE_DIR", &env.state)
        .env("CYLINDER_CONFIG_DIR", &env.config)
        .args(["-c", "credential.helper=", "-c"])
        .arg(format!("credential.{}.helper={helper}", env.fake.url))
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "push",
            "-q",
            "origin",
            "HEAD:refs/heads/x",
        ])
        .current_dir(&repo)
        .stdin(std::process::Stdio::null());
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(started.elapsed().as_secs() < 20, "no prompt, no hang");
}

#[test]
fn husky_style_repository_hooks_still_run() {
    let env = Env::new();
    env.bare_repo("acme", "app");
    let g = grant_id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let repo = clone(&env, &g, "acme", "app");
    let husky = repo.join(".husky");
    std::fs::create_dir_all(&husky).unwrap();
    let marker = env.dir.path().join("husky-ran");
    let hook = husky.join("pre-commit");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = env.git_as(&g, &["config", "core.hooksPath", ".husky"], &repo);
    assert!(out.status.success());
    commit(&env, &g, &repo, "a");
    assert!(marker.exists(), "the repository's own pre-commit ran");
    let msg = env.git_as(&g, &["log", "-1", "--format=%B"], &repo);
    assert!(String::from_utf8_lossy(&msg.stdout).contains("Agent: w1 (agent, mac)"));
}

#[test]
fn signing_uses_the_configured_agent_key() {
    let env = Env::new();
    let key = env.dir.path().join("agent_key");
    let out = env
        .cmd("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    std::fs::write(
        env.config.join("cylinder.toml"),
        std::fs::read_to_string(env.config.join("cylinder.toml"))
            .unwrap()
            .replace(
                "email = \"ada@example.com\"",
                &format!(
                    "email = \"ada@example.com\"\nsigning_key = \"{}\"",
                    key.display()
                ),
            ),
    )
    .unwrap();
    env.bare_repo("acme", "app");
    let g = grant_id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let repo = clone(&env, &g, "acme", "app");
    commit(&env, &g, &repo, "a");
    let raw = env.git_as(&g, &["cat-file", "commit", "HEAD"], &repo);
    assert!(String::from_utf8_lossy(&raw.stdout).contains("-----BEGIN SSH SIGNATURE-----"));
}
