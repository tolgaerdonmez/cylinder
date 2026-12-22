//! workspace: layout, stable `cy` path, secret-free environment, the gh shim, pull-request
//! attribution and doctor warnings.

mod support;

use std::io::Write as _;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use support::{Env, show};

fn id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

/// A fake `gh` that records its arguments, `GH_TOKEN` and core-file limit, and answers
/// `pr create` with a pull request URL.
fn fake_gh(env: &Env) -> std::path::PathBuf {
    let log = env.dir.path().join("gh.log");
    env.fake_bin(
        "gh",
        &format!(
            "#!/bin/sh\nprintf 'args=%s\\ntoken=%s\\ncore=%s\\n' \"$*\" \"$GH_TOKEN\" \"$(ulimit -c)\" >> '{}'\n\
             if [ \"$1 $2\" = \"pr create\" ]; then echo https://github.com/acme/app/pull/5; fi\n\
             if [ \"$1 $2\" = \"auth token\" ]; then echo gho_ownerBROADtoken000; fi\nexit 0\n",
            log.display()
        ),
    );
    log
}

fn shim(env: &Env, grant: &str, args: &[&str], cwd: &Path) -> std::process::Output {
    env.cmd(env.ws.join(grant).join("bin").join("gh").to_str().unwrap())
        .envs(env.workspace_env(grant))
        .env(
            "PATH",
            format!(
                "{}:{}",
                env.ws.join(grant).join("bin").display(),
                env.path()
            ),
        )
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

#[test]
fn layout_and_permissions() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let ws = env.ws.join(&g);
    let mode = std::fs::metadata(&ws).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    for f in [
        "env",
        "bin/gh",
        "hooks/prepare-commit-msg",
        "hooks/pre-push",
        "lease",
    ] {
        assert!(ws.join(f).exists(), "{f}");
    }
    assert_eq!(
        std::fs::metadata(ws.join("lease"))
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
}

#[test]
fn survives_an_upgrade_of_the_stable_cy_path() {
    let env = Env::new();
    let profile = env.dir.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let stable = profile.join("cy");
    let v1 = env.dir.path().join("v1-cy");
    std::fs::copy(assert_cmd::cargo::cargo_bin("cy"), &v1).unwrap();
    std::os::unix::fs::symlink(&v1, &stable).unwrap();
    env.write_config_with_cy("", &stable);
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    // "Upgrade": a new binary, the profile link repointed, the old one garbage-collected.
    let v2 = env.dir.path().join("v2-cy");
    std::fs::copy(assert_cmd::cargo::cargo_bin("cy"), &v2).unwrap();
    std::fs::remove_file(&stable).unwrap();
    std::os::unix::fs::symlink(&v2, &stable).unwrap();
    std::fs::remove_file(&v1).unwrap();
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let mut cmd = env.cmd("git");
    cmd.envs(env.workspace_env(&g))
        .args(["credential", "fill"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("protocol=http\nhost={host}\npath=acme/app.git\n\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("password=ghu_"),
        "{}",
        show(&out)
    );
}

#[test]
fn environment_never_holds_the_token() {
    let env = Env::new();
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
    let file = std::fs::read_to_string(env.ws.join(&g).join("env")).unwrap();
    assert!(!file.contains(&token));
    let child = env
        .cy()
        .args(["run", "--grant", &g, "--", "env"])
        .output()
        .unwrap();
    assert!(child.status.success(), "{}", show(&child));
    let seen = String::from_utf8_lossy(&child.stdout);
    assert!(!seen.contains(&token));
    assert!(seen.contains(&format!("CYLINDER_GRANT={g}")));
    assert!(seen.contains("GIT_TERMINAL_PROMPT=0"));
}

#[test]
fn shim_passes_the_grant_token_and_disables_core_dumps() {
    let env = Env::new();
    let log = fake_gh(&env);
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let out = shim(&env, &g, &["api", "repos/acme/app/pulls"], env.dir.path());
    assert!(out.status.success(), "{}", show(&out));
    let text = std::fs::read_to_string(&log).unwrap();
    let token = env
        .fake
        .state()
        .tokens
        .keys()
        .find(|t| t.starts_with("ghu_"))
        .cloned()
        .unwrap();
    assert!(text.contains(&format!("token={token}")), "{text}");
    assert!(text.contains("core=0"), "{text}");
}

#[test]
fn shim_refuses_ungranted_and_ambiguous_calls() {
    let env = Env::new();
    fake_gh(&env);
    let g = id(&env.grant(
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
    let out = shim(&env, &g, &["api", "user"], env.dir.path());
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("shim.ambiguous"),
        "{}",
        show(&out)
    );
    let out = shim(&env, &g, &["pr", "list", "-R", "acme/lib"], env.dir.path());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("shim.repo_not_granted"),
        "{}",
        show(&out)
    );
    let out = shim(
        &env,
        &g,
        &["pr", "list", "-R", "other/site"],
        env.dir.path(),
    );
    assert!(out.status.success(), "{}", show(&out));
}

#[test]
fn pull_requests_name_the_agent() {
    let env = Env::new();
    fake_gh(&env);
    env.fake.state().prs.insert(
        ("acme/app".to_owned(), 5),
        support::fake_github::Pr {
            body: "Fix the parser.".to_owned(),
            labels: Vec::new(),
        },
    );
    let g = id(&env.grant(
        &["caselaw-w1", "--repo", "acme/app", "--harness", "claude"],
        0,
    ));
    let out = shim(
        &env,
        &g,
        &["pr", "create", "-R", "acme/app", "--fill"],
        env.dir.path(),
    );
    assert!(out.status.success(), "{}", show(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("/pull/5"));
    let st = env.fake.state();
    let pr = &st.prs[&("acme/app".to_owned(), 5)];
    assert!(
        pr.body.ends_with("Agent: caselaw-w1 (claude, mac)"),
        "{}",
        pr.body
    );
    assert!(pr.labels.contains(&"agent:caselaw-w1".to_owned()));
    drop(st);
    // Editing again keeps a single footer.
    let out = shim(
        &env,
        &g,
        &["pr", "edit", "5", "-R", "acme/app", "--title", "t"],
        env.dir.path(),
    );
    assert!(out.status.success(), "{}", show(&out));
    let st = env.fake.state();
    assert_eq!(
        st.prs[&("acme/app".to_owned(), 5)]
            .body
            .matches("Agent:")
            .count(),
        1
    );
}

#[test]
fn doctor_warns_about_a_broad_gh_login_and_separation() {
    let env = Env::new();
    fake_gh(&env);
    let (code, v, out) = env.json(&["doctor"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    let warnings = v["warnings"].to_string();
    assert!(warnings.contains("broad gh login"), "{warnings}");
    if cfg!(target_os = "macos") {
        assert_eq!(v["separation"], "none");
        assert!(warnings.contains("separation: none"));
    }
    assert_eq!(v["github"]["online"]["reachable"], true, "{v}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("gho_ownerBROADtoken000"));
}

#[test]
fn org_only_shim_falls_back_to_its_owner_outside_repository() {
    let env = Env::with(&support::Setup {
        mode: "app-bot",
        extra_config: "[profiles.org]\ncapabilities = [\"github:acme#members=read\"]\n".to_owned(),
        ..support::Setup::default()
    });
    let log = fake_gh(&env);
    let g = id(&env.grant(&["org", "--profile", "org"], 0));
    let out = shim(&env, &g, &["api", "user"], env.dir.path());
    assert!(out.status.success(), "{}", show(&out));
    assert!(std::fs::read_to_string(log).unwrap().contains("token=ghs_"));
    assert_eq!(env.fake.state().mints, 1);
}

#[test]
fn organization_api_targets_override_cwd_and_refuse_ungranted_owners() {
    let env = Env::with(&support::Setup {
        mode: "app-bot",
        extra_config: "[profiles.org]\ncapabilities = [\"github:acme#members=read\", \"github:other#members=read\"]\n".to_owned(),
        ..support::Setup::default()
    });
    fake_gh(&env);
    let g = id(&env.grant(&["org", "--profile", "org"], 0));
    let app = env.app();
    let grant = cylinder::grant::get(&app.journal().unwrap(), &g).unwrap();
    let args = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
    for values in [
        vec!["api", "orgs/ACME/actions/runner-groups"],
        vec![
            "api",
            "-X",
            "POST",
            "/orgs/ACME/actions/runners/registration-token",
        ],
        vec!["api", "--method", "GET", "orgs/ACME/actions/runner-groups"],
    ] {
        assert_eq!(
            cylinder::commands::gh::resolve_owner(
                &grant.id,
                grant.request.targets(),
                &args(&values),
                Some("ungranted/repo".to_owned())
            )
            .unwrap(),
            "acme"
        );
    }
    let out = shim(
        &env,
        &g,
        &["api", "--method", "GET", "orgs/other/actions/runner-groups"],
        env.dir.path(),
    );
    assert!(out.status.success(), "{}", show(&out));
    let st = env.fake.state();
    let mint = st
        .requests
        .iter()
        .find(|r| r.path.ends_with("/access_tokens"))
        .unwrap();
    assert_eq!(mint.path, "/app/installations/22/access_tokens");
    drop(st);
    let out = shim(
        &env,
        &g,
        &["api", "orgs/stranger/actions/runner-groups"],
        env.dir.path(),
    );
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("shim.owner_not_granted"),
        "{}",
        show(&out)
    );
    assert_eq!(env.fake.state().mints, 1);
}
