//! github-app: per-box App, import, setup, login, JWT clock skew, allowlist and coverage,
//! downscoping, token types and refresh rotation.

mod support;

use std::os::unix::fs::PermissionsExt as _;

use std::sync::Arc;

use cylinder::clock::{HOUR, MINUTE, ManualClock};
use cylinder_core::Cause;
use serde_json::json;
use support::{CLIENT_ID, CLIENT_SECRET, Env, Setup, show};

fn id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

#[test]
fn import_status_prints_no_secret() {
    let env = Env::new();
    let (code, v, out) = env.json(&["github", "status"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["app"]["app_id"], 77);
    assert_eq!(v["app"]["box"], "mac");
    assert_eq!(v["user_token"]["expired"], false);
    let token: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&env.user_token).unwrap()).unwrap();
    let key = std::fs::read_to_string(&env.key).unwrap();
    let key_line = key.lines().nth(1).unwrap();
    for out in [
        out,
        env.cy().args(["github", "status"]).output().unwrap(),
        env.cy().args(["doctor", "--offline"]).output().unwrap(),
    ] {
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for secret in [
            token["access_token"].as_str().unwrap(),
            token["refresh_token"].as_str().unwrap(),
            CLIENT_SECRET,
            key_line,
        ] {
            assert!(!all.contains(secret), "secret printed: {all}");
        }
    }
    // Root material is in 0600 files; the sources are untouched.
    for f in ["app.json", "user.json"] {
        let mode = std::fs::metadata(env.state.join("root").join(f))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{f}");
    }
    assert!(env.key.exists() && env.meta.exists() && env.user_token.exists());
}

#[test]
fn another_boxs_app_is_refused() {
    let env = Env::new();
    let text = std::fs::read_to_string(env.config.join("cylinder.toml"))
        .unwrap()
        .replace("box = \"mac\"", "box = \"devbox\"");
    std::fs::write(env.config.join("cylinder.toml"), text).unwrap();
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "acme/app"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.wrong_box", "{v}");
    let (code, v, _) = env.json(&[
        "github",
        "import",
        "--box",
        "mac",
        "--metadata",
        env.meta.to_str().unwrap(),
        "--key",
        env.key.to_str().unwrap(),
    ]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.wrong_box");
}

#[test]
fn non_allowlisted_account_and_uncovered_repository_are_refused() {
    let env = Env::new();
    // `stranger` has an installation but is not in the allowlist.
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "stranger/x"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.account_not_allowed");
    // `acme/secret` is not covered by acme's installation.
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "acme/secret"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.repo_not_covered");
    // An allowlisted login whose installation reports another numeric id is refused too.
    env.fake.state().installations[0].account_id = 9999;
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "acme/app"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.account_not_allowed");
}

#[test]
fn clock_ahead_by_90_seconds_retries_with_the_date_header() {
    let env = Env::app_bot();
    env.fake.state().offset_secs = -90;
    let v = env.grant(&["w1", "--repo", "acme/app"], 0);
    let g = id(&v);
    let st = env.fake.state();
    assert!(
        st.count("GET", "/repos/acme/app/installation") >= 2,
        "first try rejected, retried"
    );
    drop(st);
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let out = env
        .cy()
        .args(["git-credential", "get", "--grant", &g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("password=ghs_"),
        "{}",
        show(&out)
    );
    assert_eq!(env.fake.state().mints, 1);
}

#[test]
fn installation_tokens_are_downscoped() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    env.cy()
        .args(["git-credential", "get", "--grant", &g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    let st = env.fake.state();
    let mint = st
        .requests
        .iter()
        .find(|r| r.method == "POST" && r.path.ends_with("/access_tokens"))
        .unwrap();
    assert_eq!(
        mint.json(),
        json!({
            "repositories": ["app"],
            "permissions": { "contents": "write", "issues": "write", "metadata": "read", "pull_requests": "write" }
        })
    );
    assert_eq!(mint.path, "/app/installations/11/access_tokens");
}

#[test]
fn workflows_permission_only_when_granted() {
    let env = Env::with(&Setup {
        mode: "app-bot",
        extra_config: "[profiles.ci]\ncapabilities = [\"github:{repo}#contents=write\", \"github:{repo}#workflows=write\"]\n".to_owned(),
        ..Setup::default()
    });
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*#workflows=write\"\nverdict = \"auto\"\n",
    )
    .unwrap();
    let g = id(&env.grant(&["w1", "--profile", "ci", "--repo", "acme/app"], 0));
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    env.cy()
        .args(["git-credential", "get", "--grant", &g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    let st = env.fake.state();
    let mint = st
        .requests
        .iter()
        .find(|r| r.path.ends_with("/access_tokens"))
        .unwrap();
    assert_eq!(mint.json()["permissions"]["workflows"], "write");
}

#[test]
fn mints_audit_the_token_type_without_the_value() {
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
    let audit = env.audit();
    let minted = audit
        .iter()
        .find(|r| r["action"] == "lease.minted")
        .unwrap();
    assert_eq!(minted["data"]["token_type"], "user-to-server");
    assert_eq!(minted["plugin"], "github-app");
    assert!(!serde_json::to_string(&audit).unwrap().contains(&token));
}

#[test]
fn login_runs_the_device_flow_once_per_box() {
    let env = Env::with(&Setup {
        import_user_token: false,
        ..Setup::default()
    });
    let (code, v, out) = env.json(&["github", "login", "--box", "mac"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["login"], "dev");
    assert!(String::from_utf8_lossy(&out.stderr).contains("ABCD-1234"));
    let stored = std::fs::read(env.state.join("root").join("user.json")).unwrap();
    let (code, v, _) = env.json(&["github", "login", "--box", "mac"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.already_logged_in");
    assert_eq!(
        std::fs::read(env.state.join("root").join("user.json")).unwrap(),
        stored
    );
    assert_eq!(env.fake.state().count("POST", "/login/device/code"), 1);
}

#[test]
fn manifest_setup_stores_the_converted_app() {
    let env = Env::with(&Setup {
        import_user_token: false,
        ..Setup::default()
    });
    std::fs::remove_dir_all(env.state.join("root")).unwrap();
    env.fake.state().conversions.insert(
        "code123".to_owned(),
        json!({
            "id": 99, "slug": "ada-mac", "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET,
            "pem": support::private_pem(), "html_url": format!("{}/apps/ada-mac", env.fake.url),
        }),
    );
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let child = env
        .cy_process()
        .args([
            "--json",
            "github",
            "setup",
            "--box",
            "mac",
            "--port",
            &port.to_string(),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let get = |path: &str| -> String {
        for _ in 0..200 {
            if let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                use std::io::{Read as _, Write as _};
                s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                    .unwrap();
                let mut body = String::new();
                let _ = s.read_to_string(&mut body);
                return body;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("setup server never listened");
    };
    let page = get("/");
    assert!(page.contains("settings/apps/new?state="), "{page}");
    assert!(page.contains("ada-mac"), "App named <owner>-<box>");
    assert!(
        page.contains("&quot;public&quot;:true"),
        "public, any account can install"
    );
    let state = page
        .split("state=")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    let done = get(&format!("/callback?code=code123&state={state}"));
    assert!(done.contains("installations/new"), "{done}");
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["app_id"], 99);
    let (_, s, _) = env.json(&["github", "status"]);
    assert_eq!(s["app"]["slug"], "ada-mac");
}

#[test]
fn refresh_persists_the_rotation_first() {
    let env = Env::new();
    let clock = Arc::new(ManualClock::at(jiff::Timestamp::now().as_millisecond()));
    let app = env.app_with(clock.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let before = app.rootstore().user().unwrap().unwrap();
    // 8 h minus 5 min later the token is within the margin: the next use refreshes it.
    clock.advance(8 * HOUR - 5 * MINUTE);
    rt.block_on(async {
        let host = cylinder::host::Host::start(&app).await.unwrap();
        let gh = host.github().unwrap();
        let next = gh.user_token(&Cause::new("test")).await.unwrap();
        assert_ne!(next.access_token.expose(), before.access_token.expose());
        // What the root store holds is what was returned: rotation persisted.
        let stored = app.rootstore().user().unwrap().unwrap();
        assert_eq!(stored.access_token.expose(), next.access_token.expose());
        assert_ne!(
            stored.refresh_token.as_ref().unwrap().expose(),
            before.refresh_token.as_ref().unwrap().expose()
        );
        host.stop().await;
    });
    assert_eq!(env.fake.state().refreshes, 1);
    // The spent refresh token no longer works at the fake: single use.
    assert!(
        !env.fake
            .state()
            .refresh_tokens
            .contains(before.refresh_token.as_ref().unwrap().expose())
    );
}

fn org_env(capabilities: &[&str]) -> Env {
    let env = Env::with(&Setup {
        mode: "app-bot",
        extra_config: format!(
            "[profiles.runners]\ncapabilities = {}\n",
            json!(capabilities)
        ),
        ..Setup::default()
    });
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*\"\nverdict = \"auto\"\n",
    )
    .unwrap();
    // Only the transport is fake: the workspace shim still resolves owners and mints tokens.
    // `/bin/sh` rather than `/usr/bin/env`, which the Linux build sandbox does not have.
    env.fake_bin("gh", &format!(
        "#!/bin/sh\nexec python3 - \"$@\" <<'PY'\nimport os, urllib.request\nrequest = urllib.request.Request('{}/orgs/acme/actions/runner-groups', headers={{'Authorization': 'Bearer ' + os.environ['GH_TOKEN']}})\nprint(urllib.request.urlopen(request).read().decode())\nPY\n",
        env.fake.url,
    ));
    env
}

fn runner_groups(env: &Env, grant: &str) -> std::process::Output {
    env.cy()
        .args([
            "run",
            "--grant",
            grant,
            "--",
            "gh",
            "api",
            "orgs/acme/actions/runner-groups",
        ])
        .current_dir(env.dir.path())
        .output()
        .unwrap()
}

#[test]
fn organization_only_grant_reaches_runner_groups_and_revokes() {
    let env = org_env(&["github:acme#organization-self-hosted-runners=write"]);
    let g = id(&env.grant(&["runners", "--profile", "runners"], 0));
    let out = runner_groups(&env, &g);
    assert!(out.status.success(), "{}", show(&out));
    let groups: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(groups["runner_groups"][0]["name"], "Default");
    {
        let st = env.fake.state();
        assert_eq!(st.count("GET", "/orgs/acme/installation"), 1);
        let mint = st
            .requests
            .iter()
            .find(|r| r.path.ends_with("/access_tokens"))
            .unwrap();
        assert_eq!(
            mint.json(),
            json!({"permissions": {"organization_self_hosted_runners": "write"}})
        );
    }
    let out = env.cy().args(["grant", "end", &g]).output().unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert_eq!(env.fake.state().revoked.len(), 1);
}

#[test]
fn mixed_grant_omits_repositories_only_for_organization_owner() {
    let env = org_env(&[
        "github:acme#organization-self-hosted-runners=write",
        "github:acme/app#metadata=read",
        "github:other/site#contents=read",
    ]);
    let g = id(&env.grant(
        &[
            "runners",
            "--profile",
            "runners",
            "--repo",
            "acme/app",
            "--repo",
            "other/site",
        ],
        0,
    ));
    let out = runner_groups(&env, &g);
    assert!(out.status.success(), "{}", show(&out));
    let host = env.fake.url.trim_start_matches("http://");
    let out = env
        .cy()
        .args(["git-credential", "get", "--grant", &g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=other/site.git\n"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let st = env.fake.state();
    let mints: Vec<_> = st
        .requests
        .iter()
        .filter(|r| r.path.ends_with("/access_tokens"))
        .collect();
    assert_eq!(mints.len(), 2);
    assert_eq!(
        mints[0].json(),
        json!({"permissions": {"organization_self_hosted_runners": "write", "metadata": "read"}})
    );
    assert_eq!(
        mints[1].json(),
        json!({"repositories": ["site"], "permissions": {"contents": "read"}})
    );
    assert_eq!(st.count("GET", "/repos/acme/app/installation"), 1);
    assert_eq!(st.count("GET", "/orgs/acme/installation"), 0);
}

#[test]
fn organization_grants_still_check_repository_coverage() {
    let env = org_env(&[
        "github:acme#organization-self-hosted-runners=write",
        "github:acme/secret#metadata=read",
    ]);
    let (code, v, _) = env.json(&[
        "grant",
        "runners",
        "--profile",
        "runners",
        "--repo",
        "acme/secret",
    ]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.repo_not_covered");
    assert_eq!(env.fake.state().mints, 0);
}

#[test]
fn organization_only_grants_validate_installation_and_allowlist() {
    let env = org_env(&["github:stranger#organization-self-hosted-runners=write"]);
    let (code, v, _) = env.json(&["grant", "runners", "--profile", "runners"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.account_not_allowed");
    assert_eq!(
        env.fake.state().count("GET", "/orgs/stranger/installation"),
        0
    );

    let env = org_env(&["github:acme#organization-self-hosted-runners=write"]);
    env.fake.state().installations[0].account_id = 9999;
    let (code, v, _) = env.json(&["grant", "runners", "--profile", "runners"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.account_not_allowed");

    env.fake.state().installations.remove(0);
    let (code, v, _) = env.json(&["grant", "missing", "--profile", "runners"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "github.org_not_covered");
    assert_eq!(env.fake.state().mints, 0);
}

#[test]
fn repository_restricted_token_cannot_reach_organization_endpoint() {
    let env = org_env(&["github:acme/app#organization-self-hosted-runners=write"]);
    let g = id(&env.grant(
        &["runners", "--profile", "runners", "--repo", "acme/app"],
        0,
    ));
    let out = runner_groups(&env, &g);
    assert!(!out.status.success(), "{}", show(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("403"),
        "{}",
        show(&out)
    );
    let st = env.fake.state();
    let mint = st
        .requests
        .iter()
        .find(|r| r.path.ends_with("/access_tokens"))
        .unwrap();
    assert_eq!(mint.json()["repositories"], json!(["app"]));
}

#[test]
fn a_partial_grant_mints_per_repository() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app", "--repo", "acme/lib"], 3));
    // Writing to app, only issues on lib; `metadata=read` comes along on both.
    let (_, v, out) = env.json(&[
        "approve",
        &g,
        "--reason",
        "enough",
        "--only",
        "github:acme/app#contents=write",
        "--only",
        "github:acme/app#issues=write",
        "--only",
        "github:acme/lib#issues=write",
    ]);
    assert_eq!(v["state"], "approved", "{}", show(&out));
    env.json(&["grant", "resume", &g]);
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let credential = |repo: &str| {
        let out = env
            .cy()
            .args(["git-credential", "get", "--grant", &g])
            .write_stdin(format!("protocol=http\nhost={host}\npath={repo}.git\n"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (app, lib) = (credential("acme/app"), credential("acme/lib"));
    assert!(app.contains("ghs_") && lib.contains("ghs_"));
    assert_ne!(app, lib);
    assert_eq!(credential("acme/app"), app, "cached");
    assert_eq!(credential("ACME/App"), app, "one entry whatever the case");
    // A call that names no repository gets what both have.
    env.fake_bin("gh", "#!/bin/sh\nexit 0\n");
    let out = env
        .cy()
        .current_dir(env.dir.path())
        .args(["gh-shim", "--grant", &g, "--", "api", "user"])
        .output()
        .unwrap();
    let minted: Vec<_> = {
        let st = env.fake.state();
        st.requests
            .iter()
            .filter(|r| r.method == "POST" && r.path.ends_with("/access_tokens"))
            .map(support::fake_github::Req::json)
            .collect()
    };
    assert_eq!(
        minted,
        [
            json!({ "repositories": ["app"],
                    "permissions": { "contents": "write", "issues": "write", "metadata": "read" } }),
            json!({ "repositories": ["lib"],
                    "permissions": { "issues": "write", "metadata": "read" } }),
            json!({ "repositories": ["app", "lib"],
                    "permissions": { "issues": "write", "metadata": "read" } }),
        ],
        "{}",
        show(&out)
    );
}

#[test]
fn a_partial_grant_keeps_organization_and_repository_access_apart() {
    let env = Env::with(&Setup {
        mode: "app-bot",
        extra_config: "[profiles.mixed]\ncapabilities = [\"github:{repo}#contents=write\", \
                       \"github:{repo}#issues=write\", \
                       \"github:acme#organization-self-hosted-runners=write\"]\n"
            .to_owned(),
        ..Setup::default()
    });
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*#*\"\nverdict = \"word\"\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "mixed", "--repo", "acme/app"], 3);
    let g = id(&v);
    let (_, v, out) = env.json(&[
        "approve",
        &g,
        "--reason",
        "no issues",
        "--only",
        "github:acme/app#contents=write",
        "--only",
        "github:acme#organization-self-hosted-runners=write",
    ]);
    assert_eq!(v["state"], "approved", "{}", show(&out));
    env.json(&["grant", "resume", &g]);
    env.fake_bin("gh", "#!/bin/sh\nexit 0\n");
    for args in [
        ["pr", "list", "-R", "acme/app"],
        ["api", "orgs/acme/actions/runner-groups", "-X", "GET"],
    ] {
        let out = env
            .cy()
            .args(["gh-shim", "--grant", &g, "--"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", show(&out));
    }
    let st = env.fake.state();
    let minted: Vec<_> = st
        .requests
        .iter()
        .filter(|r| r.method == "POST" && r.path.ends_with("/access_tokens"))
        .map(support::fake_github::Req::json)
        .collect();
    assert_eq!(
        minted,
        [
            json!({ "repositories": ["app"], "permissions": { "contents": "write" } }),
            json!({ "permissions": { "organization_self_hosted_runners": "write" } }),
        ]
    );
}
