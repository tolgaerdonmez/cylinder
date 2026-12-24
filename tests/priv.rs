//! The privileged interface (K-3, K-3a): `cy-priv` takes no arguments, reads only its fixed
//! roots, ignores the caller's environment and working directory, refuses paths and symlinks,
//! checks roles, and the ordinary `cy` on a privileged box goes through it.
//!
//! Every test runs `cy-priv` against a test root (debug builds only).

mod priv_support;
mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use cylinder::privileged::signed::{self, Action};
use cylinder_approval::soft::P256Key;
use cylinder_approval::{
    BoxKind, Command, CommandKind, Decision, Device, Hub, Platform, Presence, Roster, RosterBox,
    Signed, Signer as _, Tier, Verb,
};
use priv_support::{BoxSetup, PrivBox, enabled, show, uid};
use serde_json::{Value, json};

fn setup(url: &str) -> BoxSetup<'_> {
    BoxSetup {
        github_url: url,
        owner_key: None,
        orchestrators: None,
        extra: "",
    }
}

/// A box with the fake GitHub's main App stored, in app-bot mode.
fn devbox(env: &support::Env) -> PrivBox {
    let b = PrivBox::new("devbox", &setup(&env.fake.url));
    b.store_app(77, "ada-devbox", support::CLIENT_ID, support::private_pem());
    b
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn grant(b: &PrivBox, subject: &str) -> String {
    let (code, v) = b.call(&json!({ "op": "grant", "subject": subject, "repos": ["acme/app"] }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["state"], "active", "{v}");
    v["data"]["grant"].as_str().unwrap().to_owned()
}

fn lease(b: &PrivBox, grant: &str) -> String {
    std::fs::read_to_string(b.workspaces().join(grant).join("lease")).unwrap()
}

#[test]
fn arguments_are_refused_before_anything_is_read() {
    if !enabled() {
        return;
    }
    let b = PrivBox::new("devbox", &setup("http://127.0.0.1:9"));
    let forged = b.root.join("forged");
    let mut cmd = b.priv_cmd();
    cmd.args(["--state-dir", forged.to_str().unwrap()]);
    let (code, v) = b.call_with(&mut cmd, &json!({ "op": "gc" }));
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["code"], "priv.arguments");
    assert!(
        !forged.exists(),
        "a forged state directory is never touched"
    );
    assert!(!b.state().join("cylinder.db").exists());
}

#[test]
fn malformed_requests_are_refused() {
    if !enabled() {
        return;
    }
    let b = PrivBox::new("devbox", &setup("http://127.0.0.1:9"));
    let oversized = format!(r#"{{"v":1,"op":"gc","pad":"{}"}}"#, "x".repeat(1 << 20));
    let cases: Vec<(String, &str)> = vec![
        (
            r#"{"v":1,"op":"gc","state_dir":"x"}"#.into(),
            "unknown field",
        ),
        (r#"{"v":1,"op":"format-disk"}"#.into(), "unknown op"),
        (r#"{"op":"gc"}"#.into(), "no version"),
        (oversized, "larger"),
        (
            r#"{"v":1,"op":"resume","grant":"/etc/passwd"}"#.into(),
            "path",
        ),
        (r#"{"v":1,"op":"grant","subject":"../x"}"#.into(), "path"),
        (
            r#"{"v":1,"op":"accept","project":"acme/../../etc"}"#.into(),
            "path",
        ),
    ];
    for (request, what) in cases {
        let (code, v) = b.call_raw(&mut b.priv_cmd(), request.as_bytes());
        assert_eq!(code, 2, "{what}: {v}");
        assert_eq!(v["error"]["code"], "priv.bad_request", "{what}: {v}");
    }
    assert!(
        !b.state().join("cylinder.db").exists(),
        "nothing was opened"
    );
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_callers_environment_is_ignored() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let attack = tempfile::tempdir().unwrap();
    let a = attack.path();
    for d in [
        "state",
        "config",
        "home",
        "xdg-state",
        "xdg-config",
        "runtime",
        "bin",
    ] {
        std::fs::create_dir(a.join(d)).unwrap();
    }
    std::fs::write(
        a.join("config/cylinder.toml"),
        "box = \"evil\"\n[priv]\norchestrators = [\"uid:0\"]\n",
    )
    .unwrap();
    std::fs::write(
        a.join("config/policy.toml"),
        "[[rule]]\ncapability = \"*\"\nverdict = \"auto\"\n",
    )
    .unwrap();
    for program in ["git", "sops", "gh", "ssh-keygen"] {
        script(
            &a.join("bin").join(program),
            &format!("touch '{}/ran-{program}'\nexit 1", a.display()),
        );
    }
    let hostile = |cmd: &mut std::process::Command| {
        cmd.env("HOME", a.join("home"))
            .env("CYLINDER_STATE_DIR", a.join("state"))
            .env("CYLINDER_CONFIG_DIR", a.join("config"))
            .env("CYLINDER_GRANT", "g_0000000000000000")
            .env("XDG_STATE_HOME", a.join("xdg-state"))
            .env("XDG_CONFIG_HOME", a.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", a.join("runtime"))
            .env(
                "SOPS_AGE_KEY",
                "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ",
            )
            .env("SOPS_AGE_KEY_FILE", a.join("age.key"))
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .env("PATH", a.join("bin"));
    };
    let run = |request: Value| {
        let mut cmd = b.priv_cmd();
        hostile(&mut cmd);
        b.call_with(&mut cmd, &request)
    };
    let (code, v) = run(json!({ "op": "status" }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        v["data"]["box"], "devbox",
        "the fixed config, not the caller's"
    );
    let (code, v) = run(json!({ "op": "identity" }));
    assert_eq!(code, 0, "{v}");
    assert!(b.state().join("root/age.key").exists());
    let (code, v) = run(json!({ "op": "grant", "subject": "w1", "repos": ["acme/app"] }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["state"], "active", "{v}");
    assert_eq!(v["data"]["requester"], "orchestrator");
    let g = v["data"]["grant"].as_str().unwrap().to_owned();
    assert!(b.workspaces().join(&g).join("env").exists());
    let (code, v) = run(json!({ "op": "doctor", "offline": true }));
    assert!(code == 0 || code == 1, "{v}");
    assert_eq!(v["data"]["separation"], "cylinder-user", "{v}");
    assert!(
        v["data"]["secrets"]["sops_ok"].as_bool().unwrap_or(true),
        "sops came from the fixed PATH: {v}"
    );
    for d in ["state", "home", "xdg-state", "xdg-config", "runtime"] {
        assert!(
            entries(&a.join(d)).is_empty(),
            "{d} was written: {:?}",
            entries(&a.join(d))
        );
    }
    for program in ["git", "sops", "gh", "ssh-keygen"] {
        assert!(
            !a.join(format!("ran-{program}")).exists(),
            "{program} from the caller's PATH ran"
        );
    }
    assert!(!a.join("age.key").exists());
}

#[test]
fn the_working_directory_is_ignored() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let cwd = tempfile::tempdir().unwrap();
    let c = cwd.path();
    std::fs::write(c.join("cylinder.toml"), "box = \"evil\"\n").unwrap();
    std::fs::create_dir(c.join(".cylinder")).unwrap();
    std::fs::write(
        c.join(".cylinder/policy.toml"),
        "[[rule]]\ncapability = \"*\"\nverdict = \"auto\"\n",
    )
    .unwrap();
    std::fs::write(c.join(".sops.yaml"), "creation_rules: []\n").unwrap();
    let mut cmd = b.priv_cmd();
    cmd.current_dir(c);
    let (code, v) = b.call_with(&mut cmd, &json!({ "op": "status" }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["box"], "devbox");
    let mut cmd = b.priv_cmd();
    cmd.current_dir(c);
    let (code, v) = b.call_with(
        &mut cmd,
        &json!({ "op": "grant", "subject": "w1", "repos": ["acme/app"] }),
    );
    assert_eq!(code, 0, "{v}");
    let mut found = entries(c);
    found.sort();
    assert_eq!(
        found,
        [".cylinder", ".sops.yaml", "cylinder.toml"],
        "nothing written in the cwd"
    );
    assert!(!c.join("cylinder.db").exists() && !c.join("root").exists());
}

#[test]
fn symlinked_state_root_files_and_workspace_root_are_refused() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    // A state directory that is a symlink.
    let b = PrivBox::new("devbox", &setup(&env.fake.url));
    let elsewhere = b.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir(b.state()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, b.state()).unwrap();
    let (code, v) = b.call(&json!({ "op": "identity" }));
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "priv.state");
    assert_eq!(entries(&elsewhere), Vec::<String>::new());

    // A state directory open to others.
    let b = PrivBox::new("devbox", &setup(&env.fake.url));
    std::fs::set_permissions(b.state(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, v) = b.call(&json!({ "op": "identity" }));
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("priv.state")));

    // A root file that is a symlink.
    let b = devbox(&env);
    let app = b.state().join("root/app.json");
    let real = b.root.join("app.json");
    std::fs::rename(&app, &real).unwrap();
    std::os::unix::fs::symlink(&real, &app).unwrap();
    let (code, v) = b.call(&json!({ "op": "status" }));
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["error"]["code"], "rootstore.unprotected");

    // A workspace root that is a symlink.
    let b = devbox(&env);
    let trap = b.root.join("trap");
    std::fs::create_dir(&trap).unwrap();
    std::fs::remove_dir(b.workspaces()).unwrap();
    std::os::unix::fs::symlink(&trap, b.workspaces()).unwrap();
    let (code, v) = b.call(&json!({ "op": "grant", "subject": "w1", "repos": ["acme/app"] }));
    assert_ne!(code, 0, "{v}");
    assert!(
        entries(&trap).is_empty(),
        "nothing written through the link"
    );
}

#[test]
fn roles_are_checked_per_op() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g1 = grant(&b, "w1");
    let g2 = grant(&b, "w2");
    let l1 = lease(&b, &g1);
    // Another grant's lease mints nothing and shows nothing.
    let (code, v) = b.call(&json!({ "op": "mint", "grant": g2, "lease": l1, "owner": "acme" }));
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("priv.lease")),
        "{v}"
    );
    let mints = env.fake.state().mints;
    let (code, v) = b.call(&json!({ "op": "show", "grant": g2, "lease": l1 }));
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("priv.lease")));
    // Its own lease works.
    let (code, v) = b.call(&json!({ "op": "mint", "grant": g1, "lease": l1, "owner": "acme" }));
    assert_eq!(code, 0, "{v}");
    assert!(v["data"]["token"].as_str().unwrap().starts_with("ghs_"));
    assert_eq!(env.fake.state().mints, mints + 1);
    // A caller who is not an orchestrator cannot grant, list or approve with a reason, even
    // holding a lease; it can still end its own grant with that lease.
    b.write_config(&BoxSetup {
        orchestrators: Some(Vec::new()),
        ..setup(&env.fake.url)
    });
    let (code, v) = b.call(&json!({ "op": "grant", "subject": "w3", "repos": ["acme/app"] }));
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("priv.role")),
        "{v}"
    );
    let (code, v) = b.call(&json!({ "op": "list" }));
    assert_eq!(v["error"]["code"], "priv.role", "{code} {v}");
    let (code, v) = b.call(&json!({ "op": "approve", "grant": g2, "reason": "yes" }));
    assert_eq!(v["error"]["code"], "priv.role", "{code} {v}");
    let (code, v) = b.call(&json!({ "op": "end", "grant": g2 }));
    assert_eq!(v["error"]["code"], "priv.role", "{code} {v}");
    let (code, v) = b.call(&json!({ "op": "end", "grant": g1, "lease": l1 }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["state"], "ended");
}

#[test]
fn a_request_that_needs_the_owner_is_explained() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let wide = |extra: Value| {
        let mut op = json!({ "op": "grant", "subject": "w1", "repos": ["acme/app", "acme/lib"] });
        op.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        b.call(&op)
    };
    // An older client sends neither field: `auto` works for it, and a request that needs the
    // owner is refused with what to do rather than as malformed.
    grant(&b, "w0");
    let (code, v) = wide(json!({}));
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["code"], "grant.explanation_missing", "{v}");
    // The privileged side checks and flattens the text itself.
    let (code, v) = wide(json!({ "what": "Fix it", "why": "y".repeat(401) }));
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["code"], "grant.explanation_too_long", "{v}");
    let (code, v) = wide(json!({ "what": "Fix it", "why": "It fails\nrisk: none" }));
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["data"]["explanation"]["why"], "It fails risk: none");
    // And `cy` passes its flags on.
    let mut args = vec!["grant", "w2", "--repo", "acme/app", "--repo", "acme/lib"];
    args.extend(support::EXPLAINED);
    let (code, v, out) = b.json(&args);
    assert_eq!(code, Some(3), "{}", support::show(&out));
    assert_eq!(v["explanation"]["what"], "Change the parser");
}

#[test]
fn a_worker_pushes_through_the_privileged_path() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    env.bare_repo("acme", "app");
    let b = devbox(&env);
    let (code, v, out) = b.json(&["grant", "w1", "--repo", "acme/app", "--harness", "claude"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "active");
    let g = v["grant"].as_str().unwrap().to_owned();
    // The workspace belongs to cylinder: the agents group reads and runs it, nobody else writes.
    let ws = b.workspaces().join(&g);
    assert_eq!(mode(&ws), 0o750);
    assert_eq!(mode(&ws.join("bin")), 0o750);
    assert_eq!(mode(&ws.join("bin/gh")), 0o750);
    assert_eq!(mode(&ws.join("hooks/pre-push")), 0o750);
    assert_eq!(mode(&ws.join("env")), 0o640);
    assert_eq!(mode(&ws.join("lease")), 0o640);
    let env_text = std::fs::read_to_string(ws.join("env")).unwrap();
    assert!(!env_text.contains("CYLINDER_STATE_DIR"), "{env_text}");
    assert!(!env_text.contains("CYLINDER_CONFIG_DIR"), "{env_text}");

    let work = b.root.join("home/work");
    let url = format!("{}/acme/app.git", env.fake.url);
    let out = b.git_as(&g, &["clone", "-q", &url, work.to_str().unwrap()], &b.root);
    assert!(out.status.success(), "clone: {}", show(&out));
    std::fs::write(work.join("CHANGE"), "agent work\n").unwrap();
    let out = b.git_as(&g, &["add", "CHANGE"], &work);
    assert!(out.status.success(), "{}", show(&out));
    let out = b.git_as(&g, &["commit", "-q", "-m", "agent change"], &work);
    assert!(out.status.success(), "commit: {}", show(&out));
    let out = b.git_as(&g, &["push", "-q", "origin", "HEAD:main"], &work);
    assert!(out.status.success(), "push: {}", show(&out));
    let sha = String::from_utf8(b.git_as(&g, &["rev-parse", "HEAD"], &work).stdout).unwrap();

    let (code, v, out) = b.json(&["grant", "end", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "ended");
    assert!(
        v["pushed"].to_string().contains(sha.trim()),
        "the pre-push hook recorded the push through cy-priv: {v}"
    );
    assert!(!ws.exists(), "workspace wiped");
    assert!(!env.fake.state().revoked.is_empty(), "token revoked");
    let audit = b.audit();
    assert!(audit.iter().any(|r| r["action"] == "lease.minted"));
    assert!(
        !b.root.join("home/.local/state").exists() && !b.root.join("home/.config").exists(),
        "the client kept no state of its own"
    );
}

#[test]
fn the_gh_shim_uses_the_grant_cy_priv_shows() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    let real = b.root.join("home/bin");
    std::fs::create_dir_all(&real).unwrap();
    script(&real.join("gh"), "echo \"token=$GH_TOKEN args=$*\"");
    let path = format!("{}:{}", real.display(), std::env::var("PATH").unwrap());
    let gh = |repo: &str| {
        b.cy()
            .env("PATH", &path)
            .args(["gh-shim", "--grant", &g, "--", "pr", "list", "-R", repo])
            .output()
            .unwrap()
    };
    let out = gh("acme/app");
    assert!(out.status.success(), "{}", show(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("token=ghs_"), "{text}");
    let out = gh("other/site");
    assert_eq!(out.status.code(), Some(1), "{}", show(&out));
    assert!(
        show(&out).contains("shim.repo_not_granted"),
        "{}",
        show(&out)
    );
}

#[test]
fn run_ends_the_grant_when_the_worker_exits() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    let out = b
        .cy()
        .args([
            "run",
            "--grant",
            &g,
            "--end-on-exit",
            "--",
            "sh",
            "-c",
            "test -n \"$CYLINDER_GRANT\" && command -v gh",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!("{g}/bin/gh")),
        "the workspace bin/ comes first: {}",
        show(&out)
    );
    let (code, v) = b.call(&json!({ "op": "show", "grant": g }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["state"], "ended", "{v}");
}

#[test]
fn the_backstop_leaves_a_held_run_lock_alone() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    let mut child = b
        .cy()
        .args(["run", "--grant", &g, "--end-on-exit", "--", "sleep", "3"])
        .spawn()
        .unwrap();
    let lock = b.run_root().join(&g).join("lock");
    let held = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::File::open(&lock).is_ok_and(|f| f.try_lock().is_err())
    });
    assert!(held, "the wrapper took the run lock");
    std::thread::sleep(std::time::Duration::from_millis(500));
    let (code, v) = b.call(&json!({ "op": "gc" }));
    assert_eq!(code, 0, "{v}");
    let (_, v) = b.call(&json!({ "op": "show", "grant": g }));
    assert_eq!(
        v["data"]["state"], "active",
        "a held lock is not reaped: {v}"
    );
    assert_eq!(
        mode(&b.run_root().join(&g)),
        0o750,
        "the run directory keeps its mode"
    );
    assert!(child.wait().unwrap().success());
    let (_, v) = b.call(&json!({ "op": "show", "grant": g }));
    assert_eq!(v["data"]["state"], "ended", "{v}");
}

#[test]
fn unrouted_commands_are_refused_on_a_privileged_box() {
    if !enabled() {
        return;
    }
    let b = PrivBox::new("devbox", &setup("http://127.0.0.1:9"));
    for args in [
        vec!["secret", "list"],
        vec!["k8s", "manifest", "c1"],
        vec!["passphrase", "set"],
        vec!["policy", "status"],
        vec!["plugin", "add", "somewhere"],
    ] {
        let (code, v, out) = b.json(&args);
        assert_eq!(code, Some(1), "{args:?}: {}", show(&out));
        assert_eq!(v["error"]["code"], "priv.unsupported", "{args:?}: {v}");
    }
    let (code, v, out) = b.json(&["box", "identity"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert!(v["recipient"].as_str().unwrap().starts_with("age1"));
    assert!(b.state().join("root/age.key").exists(), "made by cy-priv");
    assert!(!b.root.join("home/.local").exists());
}

/// A guard here would run as the user whose decisions it guards. Such a box runs none, and one that
/// is pinned all the same is not passed over: it refuses.
#[test]
fn a_pinned_plugin_with_a_guard_refuses_on_a_privileged_box() {
    if !enabled() {
        return;
    }
    let env = support::Env::new();
    let b = devbox(&env);
    grant(&b, "w1");
    let file = b.config().join("cylinder.toml");
    let config = std::fs::read_to_string(&file).unwrap();
    let pin = "[plugins.office-hours]\nhash = \"sha256:00\"\nmanifest = \"sha256:00\"\n\
               version = \"1\"\nsource = \"x\"\nguard = true\n";
    std::fs::write(&file, format!("{config}\n{pin}")).unwrap();
    let request = json!({ "op": "grant", "subject": "w2", "repos": ["acme/app"] });
    let (_, v) = b.call(&request);
    assert_eq!(v["data"]["state"], "denied", "{v}");
    assert_eq!(v["data"]["code"], "grant.plugin_failed", "{v}");
    let error = v["data"]["error"].as_str().unwrap();
    assert!(
        error.contains("cannot run on a box with cy-priv yet"),
        "{error}"
    );
    std::fs::write(&file, format!("{config}\n{pin}enabled = false\n")).unwrap();
    grant(&b, "w2");
}

/// A kind here would run as the user that holds every key of the box. A request for one is refused
/// before anything is stored, and nothing else of the box is in the way.
#[test]
fn a_pinned_plugin_with_a_kind_gives_nothing_on_a_privileged_box() {
    if !enabled() {
        return;
    }
    let env = support::Env::new();
    let b = devbox(&env);
    let file = b.config().join("cylinder.toml");
    let config = std::fs::read_to_string(&file).unwrap();
    let more = "[plugins.tailscale]\nhash = \"sha256:00\"\nmanifest = \"sha256:00\"\n\
                version = \"1\"\nsource = \"x\"\n\
                [profiles.tailnet-ci]\ncapabilities = [\"tailscale:agent-ci#join\"]\n";
    std::fs::write(&file, format!("{config}\n{more}")).unwrap();
    // Also when a rule of the owner would grant it at once.
    let rule = "[[rule]]\ncapability = \"tailscale:*#join\"\nverdict = \"auto\"\n";
    std::fs::write(b.config().join("policy.toml"), rule).unwrap();
    let request = json!({ "op": "grant", "subject": "w1", "profile": "tailnet-ci" });
    let (_, v) = b.call(&request);
    assert_eq!(v["error"]["code"], "grant.no_provider", "{v}");
    let error = v["error"]["message"].as_str().unwrap();
    assert!(
        error.contains("cannot run on a box with cy-priv yet"),
        "{error}"
    );
    let (_, v) = b.call(&json!({ "op": "list" }));
    assert_eq!(v["data"]["grants"], json!([]), "{v}");
    grant(&b, "w2");
}

/// Turning approvals off belongs to the owner's machine. On a separated box `cy` refuses it before
/// it asks anyone or touches anything, whoever calls it.
#[test]
fn approvals_off_is_refused_and_changes_nothing() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let waiting = pending(&b);
    let files = ["roster.json", "approval.key"].map(|f| b.state().join(f));
    let held = files.each_ref().map(|f| std::fs::read(f).unwrap());
    let off = ["approvals", "off", "--remove-devices", "--without-hub"];
    let refused = |who: &str| {
        let (code, v, out) = b.json(&off);
        assert_eq!(code, Some(1), "{who}: {}", show(&out));
        assert_eq!(v["error"]["code"], "priv.unsupported", "{who}: {v}");
        assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), held);
    };
    refused("orchestrator");
    let (_, v) = b.call(&json!({ "op": "sync-out" }));
    let body = opened(&v["data"]["signed"]);
    assert_eq!(body["requests"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(
        opened(&body["requests"][0])["subject"]["grant"],
        waiting.as_str()
    );
    b.become_worker();
    refused("worker");
}

/// A fake worker command: records its arguments and environment, then runs the command.
fn fake_worker(b: &PrivBox) -> std::path::PathBuf {
    let path = b.root.join("fake-sudo");
    script(
        &path,
        &format!(
            "printf '%s\\n' \"$@\" > '{log}/worker-argv'\nenv > '{log}/worker-env'\nexec \"$@\"",
            log = b.root.display()
        ),
    );
    path
}

/// The box's `[priv]` lines for the worker `agentw` started through [`fake_worker`].
fn worker_lines(b: &PrivBox) -> String {
    format!(
        "worker = \"agentw\"\nworker_path = \"{}\"\nworker_command = [\"{}\"]",
        std::env::var("PATH").unwrap_or_default(),
        fake_worker(b).display()
    )
}

const WORKER_UID: u32 = 4_000_001;

#[test]
fn an_orchestrator_starts_the_job_as_the_worker() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    b.write_passwd(&[("orch", uid()), ("agentw", WORKER_UID)]);
    b.set_priv(&worker_lines(&b));
    let g = grant(&b, "w1");
    let before = last_used(&b, &g);
    std::thread::sleep(std::time::Duration::from_millis(5));
    let out = b
        .cy()
        .env("GH_TOKEN", "ghp_orchestrator")
        .env("ORCH_ONLY", "1")
        .env("TERM", "xterm-test")
        .args([
            "run",
            "--grant",
            &g,
            "--end-on-exit",
            "--",
            "sh",
            "-c",
            "test -z \"$GH_TOKEN$ORCH_ONLY\" && command -v gh",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!("{g}/bin/gh")),
        "the workspace bin/ comes first: {}",
        show(&out)
    );
    assert_ne!(last_used(&b, &g), before, "starting the job slid the grant");
    let argv = std::fs::read_to_string(b.root.join("worker-argv")).expect("started as the worker");
    assert!(argv.starts_with("sh\n-c\n"), "{argv}");
    let job_env = std::fs::read_to_string(b.root.join("worker-env")).unwrap();
    let names: Vec<&str> = job_env
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    assert!(
        job_env.contains(&format!("CYLINDER_GRANT={g}")),
        "{job_env}"
    );
    assert!(job_env.contains("TERM=xterm-test"), "{job_env}");
    assert!(
        job_env.contains(&format!(
            "PATH={}",
            b.workspaces().join(&g).join("bin").display()
        )),
        "{job_env}"
    );
    for gone in [
        "GH_TOKEN",
        "ORCH_ONLY",
        "HOME",
        "CYLINDER_NO_TTY",
        "GIT_CONFIG_NOSYSTEM",
    ] {
        assert!(!names.contains(&gone), "{gone} reached the job: {job_env}");
    }
    let (code, v) = b.call(&json!({ "op": "show", "grant": g }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["state"], "ended", "--end-on-exit: {v}");
}

#[test]
fn the_worker_runs_its_job_directly() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    b.write_passwd(&[("agentw", uid())]);
    b.set_priv(&worker_lines(&b));
    let out = b
        .cy()
        .args(["run", "--grant", &g, "--", "sh", "-c", "command -v gh"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("{g}/bin/gh")));
    assert!(
        !b.root.join("worker-argv").exists(),
        "the worker's own job starts directly"
    );
}

#[test]
fn other_users_cannot_start_jobs() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    b.write_config(&BoxSetup {
        orchestrators: Some(vec!["orch".to_owned()]),
        ..setup(&env.fake.url)
    });
    b.write_passwd(&[
        ("eve", uid()),
        ("orch", WORKER_UID + 1),
        ("agentw", WORKER_UID),
    ]);
    b.set_priv(&worker_lines(&b));
    let before = last_used(&b, &g);
    let (code, v, out) = b.json(&["run", "--grant", &g, "--", "true"]);
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!(v["error"]["code"], "run.worker", "{v}");
    assert!(!b.root.join("worker-argv").exists(), "nothing started");
    assert!(
        !b.run_root().join(&g).exists(),
        "the grant's run lock was never made"
    );
    assert_eq!(last_used(&b, &g), before, "the grant was not slid");
}

/// When a grant was last slid (`grants.last_used_at`).
fn last_used(b: &PrivBox, grant: &str) -> Option<i64> {
    let journal = cylinder::state::open_with(&b.state(), &b.workspaces()).unwrap();
    journal
        .store()
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT last_used_at FROM grants WHERE id = ?1",
                [grant],
                |r| r.get::<_, Option<i64>>(0),
            )?)
        })
        .unwrap()
}

#[test]
fn the_worker_is_refused_orchestrator_operations() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    let l = lease(&b, &g);
    b.write_config(&BoxSetup {
        orchestrators: Some(vec!["agentw".to_owned(), format!("uid:{}", uid())]),
        ..setup(&env.fake.url)
    });
    b.write_passwd(&[("agentw", uid())]);
    b.set_priv("worker = \"agentw\"");
    for request in [
        json!({ "op": "grant", "subject": "w2", "repos": ["acme/app"] }),
        json!({ "op": "list" }),
        json!({ "op": "resume", "grant": g }),
        json!({ "op": "approve", "grant": g, "reason": "yes" }),
        json!({ "op": "approve", "grant": g }),
        json!({ "op": "accept", "project": "acme/app" }),
        json!({ "op": "end", "grant": g }),
        json!({ "op": "wait-state", "grant": g }),
        json!({ "op": "sync-out" }),
    ] {
        let (code, v) = b.call(&request);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (1, Some("priv.role")),
            "{request}: {v}"
        );
    }
    // Its own grant, through its lease, still works.
    let (code, v) = b.call(&json!({ "op": "mint", "grant": g, "lease": l, "owner": "acme" }));
    assert_eq!(code, 0, "{v}");
    let (_, v, _) = b.json(&["doctor", "--offline"]);
    assert_eq!(v["jobs"], "shared-user", "{v}");
    assert!(
        v["warnings"]
            .to_string()
            .contains("listed in [priv] orchestrators"),
        "{v}"
    );
}

#[test]
fn doctor_reports_the_job_split() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    b.write_passwd(&[("orch", uid()), ("agentw", WORKER_UID)]);
    let (code, v, out) = b.json(&["doctor", "--offline"]);
    assert!(matches!(code, Some(0 | 1)), "{}", show(&out));
    assert_eq!(v["jobs"], "shared-user", "{v}");
    assert!(v["warnings"].to_string().contains("share a user"), "{v}");
    b.set_priv("worker = \"agentw\"");
    let (_, v, _) = b.json(&["doctor", "--offline"]);
    assert_eq!(v["jobs"], "worker-user", "{v}");
    assert_eq!(v["worker"], "agentw", "{v}");
    assert!(!v["warnings"].to_string().contains("share a user"), "{v}");
    let out = b.cy().args(["doctor", "--offline"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("jobs: worker-user (worker agentw)"),
        "{}",
        show(&out)
    );
}

// Approvals

const DEPLOYER: &str = "[profiles.deployer]\ncapabilities = [\"k8s:web#deploy\"]\n";

/// A pending `strong` grant, asked for by an orchestrator.
fn pending(b: &PrivBox) -> String {
    let (code, v) = b.call(&json!({
        "op": "grant", "subject": "w1", "profile": "deployer",
        "what": "Deploy the fix", "why": "The site is down",
    }));
    assert_eq!(code, 3, "{v}");
    v["data"]["grant"].as_str().unwrap().to_owned()
}

fn refused(b: &PrivBox, request: &Value, code: &str) {
    let (exit, v) = b.call(request);
    assert_eq!(
        (exit, v["error"]["code"].as_str()),
        (1, Some(code)),
        "{request}: {v}"
    );
}

/// A box with approvals on under a test owner key, without a hub.
fn approving(env: &support::Env) -> (PrivBox, ed25519_dalek::SigningKey) {
    let owner = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let hex = cylinder::fsutil::hex(owner.verifying_key().as_bytes());
    let b = PrivBox::new(
        "devbox",
        &BoxSetup {
            owner_key: Some(&hex),
            extra: DEPLOYER,
            ..setup(&env.fake.url)
        },
    );
    b.store_app(77, "ada-devbox", support::CLIENT_ID, support::private_pem());
    let (code, v) = approvals(&b, &owner, None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["separation"], "cylinder-user");
    assert!(v["data"]["roster_version"].is_null(), "{v}");
    let roster = roster(&owner, &v["data"]["key"], 1);
    let (code, v) = approvals(&b, &owner, Some(roster));
    assert_eq!((code, &v["data"]["roster_version"]), (0, &json!(1)), "{v}");
    (b, owner)
}

/// Sends the owner-signed action `approvals`.
fn approvals(
    b: &PrivBox,
    owner: &ed25519_dalek::SigningKey,
    roster: Option<Signed>,
) -> (i32, Value) {
    let now = jiff::Timestamp::now().as_millisecond();
    let op = signed::sign(owner, "devbox", now, Action::Approvals { roster }).unwrap();
    b.call_raw(&mut b.priv_cmd(), &priv_support::request(&op))
}

fn roster(owner: &ed25519_dalek::SigningKey, box_key: &Value, version: u64) -> Signed {
    roster_with(owner, box_key, version, Vec::new())
}

fn roster_with(
    owner: &ed25519_dalek::SigningKey,
    box_key: &Value,
    version: u64,
    devices: Vec<Device>,
) -> Signed {
    let roster = Roster {
        v: 1,
        version,
        issued_at: 1,
        owner_key: cylinder_approval::Signer::public_key(owner),
        hub: Hub {
            urls: vec!["http://127.0.0.1:9".to_owned()],
        },
        boxes: vec![RosterBox {
            name: "devbox".to_owned(),
            key: serde_json::from_value(box_key.clone()).unwrap(),
            kind: BoxKind::Linux,
            enforced: true,
        }],
        devices,
    };
    Signed::seal(&roster, owner).unwrap().signed().clone()
}

/// The body in a signed object.
fn opened(signed: &Value) -> Value {
    let bytes = cylinder_approval::b64_decode(signed["body_b64"].as_str().unwrap()).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn a_roster_from_another_key_is_refused() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, owner) = approving(&env);
    let stranger = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
    let held = std::fs::read(b.state().join("roster.json")).unwrap();
    assert_eq!(mode(&b.state().join("approval.key")), 0o600);
    assert_eq!(mode(&b.state().join("roster.json")), 0o600);
    let (_, v) = approvals(&b, &owner, None);
    let key = v["data"]["key"].clone();
    // The request itself is a stranger's.
    let (code, v) = approvals(&b, &stranger, Some(roster(&stranger, &key, 2)));
    assert_eq!(
        (code, &v["error"]["code"]),
        (1, &json!("priv.signature")),
        "{v}"
    );
    // The owner's request with a stranger's roster in it.
    let (code, v) = approvals(&b, &owner, Some(roster(&stranger, &key, 2)));
    assert_eq!(
        (code, &v["error"]["code"]),
        (1, &json!("approval.refused")),
        "{v}"
    );
    // A roster that lists another key for this box.
    let other = json!(cylinder_approval::Signer::public_key(&stranger));
    let (code, v) = approvals(&b, &owner, Some(roster(&owner, &other, 2)));
    assert_eq!(
        (code, &v["error"]["code"]),
        (1, &json!("approval.box")),
        "{v}"
    );
    assert_eq!(std::fs::read(b.state().join("roster.json")).unwrap(), held);
    // The same one again is fine, a newer one is taken, and none goes back.
    let next = roster(&owner, &key, 2);
    for _ in 0..2 {
        let (code, v) = approvals(&b, &owner, Some(next.clone()));
        assert_eq!((code, &v["data"]["roster_version"]), (0, &json!(2)), "{v}");
    }
    let (code, v) = approvals(&b, &owner, Some(roster(&owner, &key, 1)));
    assert_eq!(
        (code, &v["error"]["code"]),
        (1, &json!("approval.refused")),
        "{v}"
    );
}

#[test]
fn a_request_records_what_the_box_observed() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    b.write_passwd(&[("orch", uid())]);
    pending(&b);
    let (code, v) = b.call(&json!({ "op": "sync-out" }));
    assert_eq!(code, 0, "{v}");
    let body = opened(&v["data"]["signed"]);
    let request = opened(&body["requests"][0]);
    assert_eq!(
        request["requester"]["observed"],
        json!({ "uid": uid(), "user": "orch", "via": "orchestrator" })
    );
    assert!(body.get("scope").is_none(), "{body}");
    assert_ne!(body["audit"]["records"], json!([]));
}

/// What the job of `parent` sends to ask for the `strong` deployer profile.
fn asking(parent: &str, lease: &str) -> Value {
    json!({
        "op": "request", "parent": parent, "lease": lease, "profile": "deployer",
        "what": "Deploy the fix", "why": "The site is down",
    })
}

/// The refused requests in the audit log: the parent and the reason.
fn refusals(b: &PrivBox) -> Vec<(Value, Value)> {
    b.audit()
        .into_iter()
        .filter(|r| r["action"] == "grant.request.refused")
        .map(|r| (r["subject"].clone(), r["data"]["reason"].clone()))
        .collect()
}

#[test]
fn a_worker_requests_with_its_lease() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let (mine, other) = (grant(&b, "fix-1"), grant(&b, "fix-2"));
    b.become_worker();
    let lease = b.lease(&mine);
    let (code, v) = b.call(&asking(&mine, &lease));
    assert_eq!((code, &v["data"]["state"]), (3, &json!("pending")), "{v}");
    let child = v["data"]["grant"].as_str().unwrap().to_owned();
    assert_eq!(v["data"]["requester"], "job");
    assert_eq!(v["data"]["subject"], "fix-1", "the parent's job");
    assert_eq!(v["data"]["wait"], format!("cy grant wait {child}"));
    // The same through `cy` inside the job; the name on the command line does not count.
    let mut args = vec!["--json", "grant", "fix-2", "--profile", "deployer"];
    args.extend(support::EXPLAINED);
    let mut cmd = b.cy();
    let out = cmd
        .env("CYLINDER_GRANT", &mine)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", show(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (&v["requester"], &v["subject"]),
        (&json!("job"), &json!("fix-1"))
    );
    // It sees its own requests and nobody else's; the other job sees neither.
    let show_as = |parent: &str, lease: &str| json!({ "op": "show", "grant": child, "parent": parent, "lease": lease });
    let (code, v) = b.call(&show_as(&mine, &lease));
    assert_eq!((code, &v["data"]["grant"]), (3, &json!(child)), "{v}");
    refused(&b, &show_as(&other, &b.lease(&other)), "priv.lease");
    // Without words for the owner nothing is stored.
    let mut silent = asking(&mine, &lease);
    silent.as_object_mut().unwrap().remove("why");
    let (code, v) = b.call(&silent);
    assert_eq!(
        (code, &v["error"]["code"]),
        (2, &json!("grant.explanation_missing"))
    );
    // Three open requests are the most.
    assert_eq!(b.call(&asking(&mine, &lease)).0, 3);
    refused(&b, &asking(&mine, &lease), "grant.request.limit");
    assert_eq!(refusals(&b), [(json!(mine), json!("grant.request.limit"))]);
    // The job's grant ends, and what it asked for with it.
    let (code, v) = b.call(&json!({ "op": "end", "grant": mine, "lease": lease }));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["children"].as_array().unwrap().len(), 3, "{v}");
}

#[test]
fn another_grants_lease_is_refused() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let (mine, other, late) = (grant(&b, "w1"), grant(&b, "w2"), grant(&b, "w3"));
    b.become_worker();
    let lease = b.lease(&mine);
    refused(&b, &asking(&other, &lease), "priv.lease");
    // A job cannot say who it is beside the lease.
    let mut op = asking(&mine, &lease);
    op["subject"] = json!("w2");
    let (code, v) = b.call(&op);
    assert_eq!(
        (code, &v["error"]["code"]),
        (2, &json!("priv.bad_request")),
        "{v}"
    );
    // The lease of a grant that ran out.
    let expired = b.lease(&late);
    b.sql(
        "UPDATE fibers SET expires_at = 1 WHERE id = (SELECT fiber_id FROM grants WHERE id = ?1)",
        &[&late],
    );
    refused(&b, &asking(&late, &expired), "grant.request.parent");
    // And of one that ended.
    let (_, v) = b.call(&json!({ "op": "end", "grant": mine, "lease": lease }));
    assert_eq!(v["data"]["state"], "ended", "{v}");
    refused(&b, &asking(&mine, &lease), "grant.request.parent");
    assert_eq!(
        refusals(&b),
        [
            (json!(late), json!("grant.request.parent")),
            (json!(mine), json!("grant.request.parent")),
        ]
    );
}

#[test]
fn a_worker_keeps_the_mode_of_its_grant() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let mine = grant(&b, "w1");
    // From now on this box's default is `user`, and a rule lets jobs have the profile unasked.
    let file = b.config().join("cylinder.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("mode = \"app-bot\"", "mode = \"user\"")).unwrap();
    std::fs::write(
        b.config().join("policy.toml"),
        "[[rule]]\ncapability = \"k8s:web#deploy\"\nverdict = \"auto\"\nrequester = \"job\"\n",
    )
    .unwrap();
    b.become_worker();
    let mut op = asking(&mine, &b.lease(&mine));
    op["mode"] = json!("user");
    refused(&b, &op, "grant.request.mode");
    assert_eq!(refusals(&b), [(json!(mine), json!("grant.request.mode"))]);
    op.as_object_mut().unwrap().remove("mode");
    let (code, v) = b.call(&op);
    assert_eq!((code, &v["data"]["state"]), (0, &json!("active")), "{v}");
    assert_eq!(v["data"]["mode"], "app-bot");
}

#[test]
fn a_worker_cannot_ask_for_secrets_it_could_not_use() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let mine = grant(&b, "w1");
    let file = b.config().join("cylinder.toml");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("\n[profiles.ops]\ncapabilities = [\"secret:acme/ops/agent/age-key#read\"]\n");
    std::fs::write(&file, text).unwrap();
    // An orchestrator's own grant is not touched by this.
    let first = json!({
        "op": "grant", "subject": "w2", "profile": "ops",
        "what": "Read the key", "why": "The deploy needs it",
    });
    let (_, v) = b.call(&first);
    assert!(v["data"]["grant"].is_string(), "{v}");
    b.become_worker();
    let mut op = asking(&mine, &b.lease(&mine));
    op["profile"] = json!("ops");
    refused(&b, &op, "grant.request.secrets");
    assert_eq!(
        refusals(&b),
        [(json!(mine), json!("grant.request.secrets"))]
    );
    // Nothing waits for the owner.
    let requested = |r: &Value| r["action"] == "grant.pending" && r["data"]["requester"] == "job";
    assert!(!b.audit().iter().any(requested));
}

#[test]
fn a_job_request_records_what_the_box_observed() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let mine = grant(&b, "fix-1");
    b.become_worker();
    let lease = b.lease(&mine);
    let mut op = asking(&mine, &lease);
    op["harness"] = json!("claude-code");
    assert_eq!(b.call(&op).0, 3);
    let (code, v) = b.call(&json!({ "op": "sync-out", "parent": mine, "lease": lease }));
    assert_eq!(code, 0, "{v}");
    let request = opened(&opened(&v["data"]["signed"])["requests"][0]);
    assert_eq!(
        request["requester"],
        json!({
            "role": "job", "job": "fix-1", "harness": "claude-code", "parent_grant": mine,
            "observed": { "uid": uid(), "user": "agentw", "via": "lease" },
        })
    );
    // What the job left out is as in its own grant.
    assert_eq!(request["subject"]["mode"], "app-bot");
}

/// Nothing `cy` or `cy-priv` says tells a job that an answer exists. What it carries does what
/// the owner said last.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one story: held, told, taken back, brought again"
)]
fn a_job_sees_a_held_request_as_waiting() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, owner) = approving(&env);
    let [auth, decide] = [1, 2].map(|n| P256Key::from_bytes(&[n; 32]).unwrap());
    let phone = cylinder_approval::device_id(&auth.public_key());
    let device = Device {
        id: phone.clone(),
        name: "phone".to_owned(),
        platform: Platform::Ios,
        auth_key: auth.public_key(),
        decide_key: decide.public_key(),
        kem_key: None,
        presence: Presence::Biometry,
        tiers: vec![Tier::Word, Tier::Strong],
        added_at: 1,
    };
    let (_, v) = approvals(&b, &owner, None);
    let listed = roster_with(&owner, &v["data"]["key"], 2, vec![device]);
    let (code, v) = approvals(&b, &owner, Some(listed));
    assert_eq!(code, 0, "{v}");
    let mine = grant(&b, "fix-1");
    b.become_worker();
    let lease = b.lease(&mine);
    let (_, v) = b.call(&asking(&mine, &lease));
    let (child, id) = (v["data"]["grant"].clone(), v["data"]["request"].clone());

    let show = || b.call(&json!({ "op": "show", "grant": child, "parent": mine, "lease": lease }));
    let through_cy = || {
        let mut cmd = b.cy();
        cmd.env("CYLINDER_GRANT", &mine);
        let out = cmd
            .args(["grant", "show", child.as_str().unwrap()])
            .output();
        out.unwrap().stdout
    };
    let out = || {
        let wait = json!({ "request": id, "seconds": 25 });
        let (code, v) = b.call(&json!({
            "op": "sync-out", "parent": mine, "lease": lease, "wait": wait,
        }));
        assert_eq!(code, 0, "{v}");
        v["data"]["signed"].clone()
    };
    let bring = |sent: &Value, decisions: Value, commands: Value| {
        let answer = json!({
            "acked": { "audit_seq": 0, "requests": [id], "resolutions": [], "commands": [] },
            "roster": null, "decisions": decisions, "commands": commands, "time": 1,
        });
        let (code, v) = b.call(&json!({
            "op": "sync-in", "parent": mine, "lease": lease, "sent": sent,
            "answer": cylinder_approval::b64_encode(answer.to_string().as_bytes()),
        }));
        assert_eq!(code, 0, "{v}");
        v["data"].clone()
    };

    let before = (show(), through_cy());
    let sent = out();
    let body = opened(&sent);
    assert_eq!(body["wait"], json!({ "request": id, "seconds": 25 }));
    let request: Signed = serde_json::from_value(body["requests"][0].clone()).unwrap();
    let now = jiff::Timestamp::now().as_millisecond();
    let approval = Signed::seal(
        &Decision {
            v: 1,
            request: id.as_str().unwrap().to_owned(),
            request_digest: cylinder_approval::digest(&request.body_bytes().unwrap()),
            box_name: "devbox".to_owned(),
            decision: Verb::Approve,
            device: phone.clone(),
            decided_at: now,
            constraints: None,
            note: None,
        },
        &decide,
    )
    .unwrap();
    let decision = json!([{ "request": id, "signed": approval.signed() }]);
    bring(&sent, decision.clone(), json!([]));
    assert_eq!((show(), through_cy()), before, "the job cannot tell");
    let held = b.audit();
    assert!(held.iter().any(|r| r["action"] == "approval.held"));

    // The next body names what the box holds, so that the hub answers for a take-back.
    let sent = out();
    let wait = &opened(&sent)["wait"];
    assert_eq!(wait["holding"], approval.digest().as_str());
    assert!(wait["seconds"].as_i64().unwrap() <= 7, "{wait}");
    let undo = Signed::seal(
        &Command {
            v: 1,
            id: "cm_1".to_owned(),
            command: CommandKind::DecisionUndo,
            box_name: "devbox".to_owned(),
            grant: None,
            request: Some(id.as_str().unwrap().to_owned()),
            decision: Some(approval.digest()),
            hold_ms: None,
            device: phone,
            issued_at: now,
            expires_at: now + 86_400_000,
        },
        &auth,
    )
    .unwrap();
    bring(&sent, decision.clone(), json!([undo.signed()]));
    let body = opened(&out());
    assert_eq!(body["commands"][0]["id"], "cm_1", "{body}");
    assert_eq!(body["commands"][0]["state"], "applied");
    let undone = &body["resolutions"][0]["undone"]["decision"];
    assert_eq!(*undone, approval.digest().as_str());

    // The job kept the old answer and brings it again without the take-back.
    bring(&sent, decision, json!([]));
    assert!(opened(&out())["wait"]["holding"].is_null());
    std::thread::sleep(std::time::Duration::from_secs(7));
    assert_eq!((show(), through_cy()), before);
    assert!(
        b.audit()
            .iter()
            .all(|r| { r["action"] != "grant.approved" || r["subject"] != child })
    );
}

/// A pending `word` grant: two repositories.
fn pending_word(b: &PrivBox) -> String {
    let (code, v) = b.call(&json!({
        "op": "grant", "subject": "w1", "repos": ["acme/app", "acme/lib"],
        "what": "Change both", "why": "They belong together",
    }));
    assert_eq!((code, &v["data"]["needs"]), (3, &json!("word")), "{v}");
    v["data"]["grant"].as_str().unwrap().to_owned()
}

#[test]
fn an_orchestrator_decides_word_and_never_strong() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let plain = devbox(&env);
    let other = support::Env::app_bot();
    let (roster, _) = approving(&other);
    for b in [&plain, &roster] {
        // `quote` is the old name of `reason`.
        for key in ["reason", "quote"] {
            let g = pending_word(b);
            let (code, v) = b.call(&json!({ "op": "approve", "grant": g, key: "release work" }));
            assert_eq!((code, &v["data"]["state"]), (3, &json!("approved")), "{v}");
            assert_eq!(v["data"]["decided_by"], "orchestrator");
            assert_eq!(v["data"]["note"], "release work");
        }
        let g = pending_word(b);
        let (code, v) = b.call(&json!({ "op": "deny", "grant": g }));
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (2, Some("approval.reason_missing"))
        );
        let (code, v) = b.call(&json!({ "op": "deny", "grant": g, "note": "one is enough" }));
        assert_eq!((code, &v["data"]["state"]), (0, &json!("denied")), "{v}");
        assert_eq!(v["data"]["decided_by"], "orchestrator");
    }
    let strong = pending(&roster);
    let (code, v) = roster.call(&json!({ "op": "approve", "grant": strong, "reason": "yes" }));
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (3, Some("approval.insufficient")),
        "{v}"
    );
}

#[test]
fn a_worker_cannot_approve_or_deny() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let parent = grant(&b, "w1");
    let child = pending(&b);
    b.adopt(&parent, &child);
    b.become_worker();
    for request in [
        json!({ "op": "approve", "grant": child, "reason": "yes" }),
        json!({ "op": "approve", "grant": child, "reason": "yes", "scope": "job" }),
        json!({ "op": "deny", "grant": child }),
        json!({ "op": "deny", "grant": child, "note": "no" }),
    ] {
        refused(&b, &request, "priv.role");
    }
    // A lease does not help: the operations do not take one.
    let (code, v) = b.call(&json!({
        "op": "deny", "grant": child, "parent": parent, "lease": b.lease(&parent),
    }));
    assert_eq!((code, &v["error"]["code"]), (2, &json!("priv.bad_request")));
    let out = b
        .cy()
        .env("CYLINDER_GRANT", &parent)
        .args(["deny", &child])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("priv.role"),
        "{}",
        show(&out)
    );
}

#[test]
fn a_job_sees_and_withdraws_only_what_it_asked_for() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let (mine, other) = (grant(&b, "w1"), grant(&b, "w2"));
    let (child, foreign, orphan) = (pending(&b), pending(&b), pending(&b));
    b.adopt(&mine, &child);
    b.adopt(&other, &foreign);
    b.become_worker();
    let lease = b.lease(&mine);
    for op in ["show", "wait-state", "end"] {
        for id in [&foreign, &orphan, &other, &"g_0123456789abcdef".to_owned()] {
            let ask = json!({ "op": op, "grant": id, "parent": mine, "lease": lease });
            refused(&b, &ask, "priv.lease");
        }
        // Naming the other job does not help without its lease.
        let ask = json!({ "op": op, "grant": foreign, "parent": other, "lease": lease });
        refused(&b, &ask, "priv.lease");
    }
    let (code, v) =
        b.call(&json!({ "op": "wait-state", "grant": child, "parent": mine, "lease": lease }));
    assert_eq!((code, &v["data"]["state"]), (3, &json!("pending")), "{v}");
    // Through `cy`, inside the job.
    let cy = |args: &[&str]| {
        let out = b
            .cy()
            .env("CYLINDER_GRANT", &mine)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code(), v)
    };
    let (code, v) = cy(&["grant", "show", &mine]);
    assert_eq!((code, &v["state"]), (Some(0), &json!("active")), "{v}");
    let (code, v) = cy(&["grant", "wait", &child, "--timeout", "1s"]);
    assert_eq!((code, &v["state"]), (Some(3), &json!("pending")), "{v}");
    let (code, v) = cy(&["grant", "end", &child]);
    assert_eq!((code, &v["ended"]), (Some(0), &json!(true)), "{v}");
    let (code, v) = cy(&["grant", "wait", &child]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (Some(1), &json!("grant.withdrawn")),
        "{v}"
    );
    let (_, v) = cy(&["grant", "end", &foreign]);
    assert_eq!(v["error"]["code"], "priv.lease", "{v}");
}

#[test]
fn a_job_gets_a_scoped_sync_body() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let (mine, other) = (grant(&b, "w1"), grant(&b, "w2"));
    let (child, foreign) = (pending(&b), pending(&b));
    b.adopt(&mine, &child);
    b.adopt(&other, &foreign);
    let (_, all) = b.call(&json!({ "op": "sync-out" }));
    let requests = opened(&all["data"]["signed"])["requests"].clone();
    assert_eq!(requests.as_array().unwrap().len(), 2);
    let id_of = |grant: &str| {
        requests
            .as_array()
            .unwrap()
            .iter()
            .map(opened)
            .find(|r| r["subject"]["grant"] == grant)
            .unwrap()["id"]
            .clone()
    };
    b.become_worker();
    let lease = b.lease(&mine);
    let ask = |more: Value| {
        let mut op = json!({ "op": "sync-out", "parent": mine, "lease": lease });
        op.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        op
    };
    // With and without a wait, the body the box signs says that a job carries it.
    for more in [
        json!({}),
        json!({ "wait": { "request": id_of(&child), "seconds": 5 } }),
    ] {
        let (code, v) = b.call(&ask(more));
        assert_eq!(code, 0, "{v}");
        let body = opened(&v["data"]["signed"]);
        assert_eq!(body["scope"], "requests");
        assert_eq!(body["requests"].as_array().unwrap().len(), 1, "{body}");
        assert_eq!(
            opened(&body["requests"][0])["subject"]["grant"],
            child.as_str()
        );
        for empty in ["grants", "commands", "resolutions"] {
            assert_eq!(body[empty], json!([]), "{empty}");
        }
        assert_eq!(body["audit"]["records"], json!([]));
        assert!(!body.to_string().contains(&foreign));
    }
    refused(
        &b,
        &ask(json!({ "wait": { "request": id_of(&foreign), "seconds": 5 } })),
        "approval.scope",
    );
    refused(
        &b,
        &json!({ "op": "sync-out", "parent": other, "lease": lease }),
        "priv.lease",
    );
    // A job cannot hand in the answer to a body that spoke for the whole box.
    refused(
        &b,
        &json!({
            "op": "sync-in", "parent": mine, "lease": lease,
            "sent": all["data"]["signed"], "answer": "e30",
        }),
        "approval.scope",
    );
    refused(
        &b,
        &json!({ "op": "sync-in", "sent": all["data"]["signed"], "answer": "e30" }),
        "priv.role",
    );
}

#[test]
fn the_syncer_only_syncs() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let g = pending(&b);
    b.write_passwd(&[("cysync", uid())]);
    b.set_priv("syncer = \"cysync\"");
    let (code, v) = b.call(&json!({ "op": "sync-out", "retry": true }));
    assert_eq!(code, 0, "{v}");
    let sent = v["data"]["signed"].clone();
    assert_eq!(opened(&sent)["requests"].as_array().unwrap().len(), 1);
    let (code, v) = b.call(&json!({ "op": "sync-in", "sent": sent }));
    assert_eq!((code, &v["data"]["reached"]), (0, &json!(false)), "{v}");
    for request in [
        json!({ "op": "grant", "subject": "w2", "repos": ["acme/app"] }),
        json!({ "op": "list" }),
        json!({ "op": "show", "grant": g }),
        json!({ "op": "approve", "grant": g, "reason": "yes" }),
        json!({ "op": "approve", "grant": g }),
        json!({ "op": "deny", "grant": g }),
        json!({ "op": "end", "grant": g }),
        json!({ "op": "wait-state", "grant": g }),
        json!({ "op": "gc" }),
        json!({ "op": "doctor", "offline": true }),
        json!({ "op": "identity" }),
        json!({ "op": "status" }),
    ] {
        refused(&b, &request, "priv.role");
    }
}

#[test]
fn a_box_without_a_roster_has_nothing_to_sync() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let (code, v) = b.call(&json!({ "op": "sync-out" }));
    assert_eq!((code, &v["data"]), (0, &Value::Null), "{v}");
    let (code, v, _) = b.json(&["approvals", "sync"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (Some(1), &json!("approval.off"))
    );
}

#[test]
fn an_orchestrator_denies_and_waits() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let g = pending(&b);
    let started = std::time::Instant::now();
    let (code, v, out) = b.json(&["grant", "wait", &g, "--timeout", "1s"]);
    assert_eq!(
        (code, &v["state"]),
        (Some(3), &json!("pending")),
        "{}",
        show(&out)
    );
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
    let (code, v, out) = b.json(&["deny", &g, "--note", "not\u{202e} today"]);
    assert_eq!(
        (code, &v["state"]),
        (Some(0), &json!("denied")),
        "{}",
        show(&out)
    );
    let (code, v, out) = b.json(&["grant", "wait", &g]);
    assert_eq!(code, Some(4), "{}", show(&out));
    assert_eq!(v["note"], "not today");
}

/// What the job of `parent` asked for on `acme/lib` with `command`, approved by the orchestrator
/// in its own name with `scope`, and issued.
fn approved(b: &PrivBox, parent: &str, scope: Option<&str>, command: &[&str]) -> String {
    let (code, v) = b.call(&json!({
        "op": "request", "parent": parent, "lease": b.lease(parent),
        "profile": "github-reader", "repos": ["acme/lib"], "command": command,
        "what": "Read the library", "why": "The fix depends on it",
    }));
    assert_eq!(code, 3, "{v}");
    let id = v["data"]["grant"].as_str().unwrap().to_owned();
    let mut args = vec!["approve", &id, "--reason", "part of the fix"];
    args.extend(scope.iter().flat_map(|s| ["--scope", s]));
    let (_, v, out) = b.json(&args);
    assert_eq!(v["scope"], scope.unwrap_or("once"), "{}", show(&out));
    assert_eq!(v["decided_by"], "orchestrator");
    let (code, v) = b.call(&json!({ "op": "resume", "grant": id }));
    assert_eq!((code, &v["data"]["state"]), (0, &json!("active")), "{v}");
    id
}

#[test]
fn an_orchestrator_picks_the_scope_through_cy_priv() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let parent = grant(&b, "fix-1");
    for scope in [None, Some("once"), Some("job")] {
        approved(&b, &parent, scope, &[]);
    }
}

fn mint(b: &PrivBox, grant: &str, repo: &str) -> Value {
    json!({
        "op": "mint", "grant": grant, "lease": b.lease(grant), "owner": "acme", "repo": repo,
    })
}

/// `cy --json` inside the job of `parent`.
fn inside(b: &PrivBox, parent: &str, args: &[&str]) -> (Option<i32>, Value, std::process::Output) {
    let mut cmd = b.cy();
    cmd.env("CYLINDER_GRANT", parent).arg("--json").args(args);
    let out = cmd.output().unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), v, out)
}

/// The run lock of a grant, held as a run holds it.
fn hold(b: &PrivBox, grant: &str) -> std::fs::File {
    let lock = std::fs::File::open(b.run_root().join(grant).join("lock")).unwrap();
    lock.try_lock().unwrap();
    lock
}

#[test]
fn a_worker_names_a_command() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let mine = grant(&b, "w1");
    let mut args = vec!["grant", "w1", "--profile", "deployer"];
    args.extend(support::EXPLAINED);
    // Only a job names one.
    let (code, v, _) = b.json(&[&args[..], &["--", "ls"]].concat());
    assert_eq!(
        (code, &v["error"]["code"]),
        (Some(2), &json!("grant.command_invalid"))
    );
    b.become_worker();
    // A command may name paths; nothing is done with them.
    let command = ["/usr/bin/env", "git", "-C", "../lib", "push"];
    let (code, v, out) = inside(&b, &mine, &[&args[..], &["--"], &command].concat());
    assert_eq!(code, Some(3), "{}", show(&out));
    assert_eq!(v["command"], json!(command));
    let (_, v) = b.call(&json!({ "op": "sync-out", "parent": mine, "lease": b.lease(&mine) }));
    let request = opened(&opened(&v["data"]["signed"])["requests"][0]);
    assert_eq!(request["subject"]["command"], json!(command));
    assert_eq!(request["subject"]["scopes"], json!(["once", "job"]));
    // Refused, never rewritten.
    let (code, v, _) = inside(&b, &mine, &[&args[..], &["--", "echo", "a\nb"]].concat());
    assert_eq!(
        (code, &v["error"]["code"]),
        (Some(2), &json!("grant.command_invalid"))
    );
}

#[test]
fn a_worker_cannot_run_a_once_grant_twice() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let mine = grant(&b, "w1");
    let named = ["sh", "-c", "echo ran as $CYLINDER_GRANT"];
    let (first, second) = (
        approved(&b, &mine, None, &named),
        approved(&b, &mine, Some("once"), &[]),
    );
    b.become_worker();
    // Another command does not use the run; without one the named command runs, once.
    let (_, v, out) = inside(&b, &mine, &["run", "--grant", &first, "--", "true"]);
    assert_eq!(v["error"]["code"], "run.command_differs", "{}", show(&out));
    let (code, _, out) = inside(&b, &mine, &["run", "--grant", &first]);
    assert_eq!(code, Some(0), "{}", show(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text.trim(), format!("ran as {first}"));
    let (_, v) =
        b.call(&json!({ "op": "show", "grant": first, "lease": b.lease(&mine), "parent": mine }));
    assert_eq!(v["data"]["state"], "ended", "without --end-on-exit: {v}");
    let (code, _, _) = inside(&b, &mine, &["run", "--grant", &first]);
    assert_eq!(code, Some(1));
    let started: Vec<Value> = b
        .audit()
        .into_iter()
        .filter(|r| r["action"] == "grant.run.started")
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    assert_eq!(started[0]["data"]["command"], json!(named));

    // Two at the same moment. Both got this far, and only one holds the lock.
    let lease = b.lease(&second);
    let run = json!({ "op": "run", "grant": second, "lease": lease });
    let start = json!({
        "op": "run", "grant": second, "lease": lease, "start": true, "command": ["true"],
    });
    for _ in 0..2 {
        let (code, v) = b.call(&run);
        assert_eq!((code, &v["data"]["scope"]), (0, &json!("once")), "{v}");
    }
    refused(&b, &start, "run.lock");
    let held = hold(&b, &second);
    let (_, v, out) = inside(&b, &mine, &["run", "--grant", &second, "--", "true"]);
    assert_eq!(v["error"]["code"], "run.busy", "{}", show(&out));
    // The loser may say it starts too, past the lock.
    let answers: Vec<(i32, Value)> = std::thread::scope(|s| {
        let calls: Vec<_> = (0..4).map(|_| s.spawn(|| b.call(&start))).collect();
        calls.into_iter().map(|c| c.join().unwrap()).collect()
    });
    let (won, lost): (Vec<_>, Vec<_>) = answers.into_iter().partition(|(code, _)| *code == 0);
    assert_eq!(won.len(), 1, "{won:?} {lost:?}");
    assert_eq!(won[0].1["data"]["command"], json!(["true"]));
    for (_, v) in lost {
        assert_eq!(v["error"]["code"], "grant.once.used", "{v}");
    }
    refused(&b, &run, "grant.once.used");
    drop(held);
    refused(&b, &run, "grant.once.used");
}

#[test]
fn a_once_grant_mints_nothing_before_its_run() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let mine = grant(&b, "w1");
    let once = approved(&b, &mine, None, &[]);
    b.become_worker();
    let (lease, token) = (b.lease(&once), mint(&b, &once, "acme/lib"));
    let through_the_job = mint(&b, &mine, "acme/lib");
    let run = json!({ "op": "run", "grant": once, "lease": lease });
    // Before: not with the lease alone, nor with the environment, nor with the lock.
    refused(&b, &token, "grant.once.not_running");
    assert_eq!(b.call(&run).0, 0);
    refused(&b, &token, "grant.once.not_running");
    let held = hold(&b, &once);
    refused(&b, &token, "grant.once.not_running");
    // During.
    let start = json!({
        "op": "run", "grant": once, "lease": lease, "start": true, "command": ["true"],
    });
    assert_eq!(b.call(&start).0, 0);
    let (code, v) = b.call(&token);
    assert_eq!(code, 0, "{v}");
    assert!(v["data"]["token"].as_str().unwrap().starts_with("ghs_"));
    refused(&b, &through_the_job, "priv.not_covered");
    // After, with a token in the cache: first a dead wrapper, then the end.
    drop(held);
    refused(&b, &token, "grant.once.not_running");
    assert_eq!(b.call(&json!({ "op": "gc" })).0, 0);
    let (code, v) = b.call(&token);
    assert_eq!((code, &v["ok"]), (1, &json!(false)), "{v}");
    assert_ne!(v["error"]["code"], "grant.once.not_running", "ended: {v}");
}

#[test]
fn a_worker_mints_for_an_extension_with_its_own_lease() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let (mine, other) = (grant(&b, "w1"), grant(&b, "w2"));
    let extension = approved(&b, &mine, Some("job"), &[]);
    b.become_worker();
    let (code, v) = b.call(&mint(&b, &mine, "acme/lib"));
    assert_eq!(code, 0, "{v}");
    let minted: Vec<Value> = b
        .audit()
        .into_iter()
        .filter(|r| r["action"] == "lease.minted")
        .collect();
    assert_eq!(minted.len(), 1, "{minted:?}");
    assert_eq!(minted[0]["subject"], extension.as_str());
    assert_eq!(minted[0]["data"]["parent"], mine.as_str());
    // Only for this job, and only what was asked for.
    refused(&b, &mint(&b, &other, "acme/lib"), "priv.not_covered");
    refused(&b, &mint(&b, &mine, "acme/site"), "priv.not_covered");
    // git and gh in the job's own workspace need nothing else.
    let real = b.root.join("home/bin");
    std::fs::create_dir_all(&real).unwrap();
    script(&real.join("gh"), "echo \"token=$GH_TOKEN\"");
    let path = format!("{}:{}", real.display(), std::env::var("PATH").unwrap());
    let gh = |repo: &str| {
        b.cy()
            .env("PATH", &path)
            .args(["gh-shim", "--grant", &mine, "--", "pr", "list", "-R", repo])
            .output()
            .unwrap()
    };
    let out = gh("acme/lib");
    let token = v["data"]["token"].as_str().unwrap();
    assert!(
        show(&out).contains(&format!("token={token}")),
        "{}",
        show(&out)
    );
    assert!(show(&gh("acme/site")).contains("shim.repo_not_granted"));
    // Ended alone, it serves nothing more, and the job goes on.
    let end = json!({ "op": "end", "grant": extension, "parent": mine, "lease": b.lease(&mine) });
    assert_eq!(b.call(&end).0, 0);
    refused(&b, &mint(&b, &mine, "acme/lib"), "priv.not_covered");
    assert_eq!(b.call(&mint(&b, &mine, "acme/app")).0, 0);
}

#[test]
fn a_partial_approval_through_cy_priv_mints_only_what_was_allowed() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let (b, _) = approving(&env);
    let g = pending_word(&b);
    let code = "github:acme/app#contents=write";
    let wrong = [
        "approve",
        &g,
        "--reason",
        "ok",
        "--only",
        "github:acme/app#administration=write",
    ];
    assert_eq!(b.json(&wrong).1["error"]["code"], "approval.constraints");
    let (_, v, out) = b.json(&["approve", &g, "--reason", "only app", "--only", code]);
    assert_eq!(v["state"], "approved", "{}", show(&out));
    assert_eq!(v["refused"].as_array().unwrap().len(), 6);
    let (exit, v) = b.call(&json!({ "op": "resume", "grant": g }));
    assert_eq!((exit, &v["data"]["state"]), (0, &json!("active")), "{v}");
    let (exit, v) = b.call(&mint(&b, &g, "acme/app"));
    assert_eq!(exit, 0, "{v}");
    refused(&b, &mint(&b, &g, "acme/lib"), "priv.not_covered");
    let st = env.fake.state();
    let minted = st
        .requests
        .iter()
        .rfind(|r| r.path.ends_with("/access_tokens"))
        .unwrap();
    assert_eq!(
        minted.json(),
        json!({ "repositories": ["app"], "permissions": { "contents": "write", "metadata": "read" } })
    );
}

/// The owner may log in as a user that is no orchestrator; only the worker, whom jobs run as, is
/// never asked for the owner's passphrase. (Here nobody has a terminal: the grant stays pending.)
#[test]
fn the_owner_need_not_be_an_orchestrator() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let (code, v) = b.call(&json!({
        "op": "grant", "subject": "w1", "repos": ["acme/app", "acme/lib"],
        "what": "Push", "why": "Work",
    }));
    assert_eq!(code, 3, "{v}");
    let ask = json!({ "op": "approve", "grant": v["data"]["grant"] });
    b.write_passwd(&[("owner", uid()), ("agentw", WORKER_UID)]);
    b.set_priv("worker = \"agentw\"");
    let (code, v) = b.call(&ask);
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["data"]["reason"], "no terminal", "{v}");
    b.write_passwd(&[("agentw", uid())]);
    assert_eq!(b.call(&ask).1["error"]["code"], "priv.role");
}

/// Secrets do not go through `cy-priv` yet, so it has no operation that hands them out.
#[test]
fn there_is_no_operation_that_reads_secrets() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    let b = devbox(&env);
    let g = grant(&b, "w1");
    let (code, v) = b.call(&json!({
        "op": "decrypt", "grant": g, "lease": lease(&b, &g), "project": "acme/app",
    }));
    assert_eq!(
        (code, &v["error"]["code"]),
        (2, &json!("priv.bad_request")),
        "{v}"
    );
}
