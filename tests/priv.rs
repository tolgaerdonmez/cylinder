//! The privileged interface (K-3, K-3a): `cy-priv` takes no arguments, reads only its fixed
//! roots, ignores the caller's environment and working directory, refuses paths and symlinks,
//! checks roles, and the ordinary `cy` on a privileged box goes through it.
//!
//! Every test runs `cy-priv` against a test root (debug builds only).

mod priv_support;
mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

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
    // A caller who is not an orchestrator cannot grant, list or approve with a quote, even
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
    let (code, v) = b.call(&json!({ "op": "approve", "grant": g2, "quote": "yes ABCDEF" }));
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
        json!({ "op": "approve", "grant": g, "quote": "yes ABCDEF" }),
        json!({ "op": "end", "grant": g }),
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
