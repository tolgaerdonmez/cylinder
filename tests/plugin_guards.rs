//! plugin-guards and plugin-boundary: installed plugins that are asked about every new request can
//! only make it stricter, whatever they answer and however they break.
//!
//! The guards here are small shell scripts. Each writes what it was asked to
//! `$HOME/asked-<name>.json`, so a test can also tell that one was not started.

mod approval_support;
mod plugin_support;
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use approval_support::World;
use cylinder::grant::{self, NewGrant, State};
use cylinder::plugins::cli::{PluginCommand, run as plugin_run};
use cylinder::plugins::guards::Guards;
use cylinder::presence::Fixed;
use plugin_support::{copy_tree, python_fixture, repo, script};
use serde_json::{Value, json};
use support::{EXPLAINED, Env, show};

const ALLOW_INSTALL: &str =
    "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n";
const WRITE: &str = "github:acme/app#contents=write";

/// A script plugin with a guard that runs `body`; `$request` is what it was asked.
fn guard(root: &Path, name: &str, body: &str) -> PathBuf {
    let dir = root.join("src").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\nkind = \"script\"\n\
             [guard]\nrun = \"./guard.sh\"\n"
        ),
    )
    .unwrap();
    script(
        &dir,
        "guard.sh",
        &format!("request=$(cat)\nprintf '%s' \"$request\" > \"$HOME/asked-{name}.json\"\n{body}"),
    );
    dir
}

/// The body of a guard that always answers `answer`.
fn says(answer: &Value) -> String {
    format!("printf '%s' '{answer}'")
}

/// The body of a guard that raises `capability` to `level` when it is asked for.
fn raises(capability: &str, level: &str, reason: &str) -> String {
    let answer = says(&json!({ "levels": { capability: level }, "reason": reason }));
    format!("case \"$request\" in *'{capability}'*) {answer};; *) printf '{{}}';; esac")
}

fn install(env: &Env, dir: &Path) {
    std::fs::write(env.config.join("policy.toml"), ALLOW_INSTALL).unwrap();
    let out = env
        .cy()
        .args(["plugin", "add", dir.to_str().unwrap(), "--unsigned"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
}

/// Installs a script guard.
fn with_guard(env: &Env, name: &str, body: &str) {
    install(env, &guard(env.dir.path(), name, body));
}

fn asked(env: &Env, name: &str) -> Option<Value> {
    let text = std::fs::read_to_string(env.home.join(format!("asked-{name}.json"))).ok()?;
    Some(serde_json::from_str(&text).unwrap())
}

fn forget(env: &Env, name: &str) {
    let _ = std::fs::remove_file(env.home.join(format!("asked-{name}.json")));
}

/// Adds `text` to the owner config.
fn configure(env: &Env, text: &str) {
    let file = env.config.join("cylinder.toml");
    let old = std::fs::read_to_string(&file).unwrap();
    std::fs::write(file, format!("{old}\n{text}\n")).unwrap();
}

/// Sets the time limit of an installed guard.
fn limit(env: &Env, name: &str, limit: &str) {
    let file = env.config.join("cylinder.toml");
    let old = std::fs::read_to_string(&file).unwrap();
    let table = format!("[plugins.{name}]\n");
    assert!(old.contains(&table), "{old}");
    let new = old.replace(&table, &format!("{table}guard_timeout = \"{limit}\"\n"));
    std::fs::write(file, new).unwrap();
}

/// `cy grant` of the worker profile on `acme/app`, as text.
fn grant_text(env: &Env) -> (Option<i32>, String) {
    let out = env
        .cy()
        .args(["grant", "w1", "--repo", "acme/app"])
        .args(EXPLAINED)
        .output()
        .unwrap();
    (out.status.code(), show(&out))
}

fn as_job(env: &Env, parent: &str, args: &[&str]) -> (Option<i32>, Value) {
    let out = env
        .cy()
        .env("CYLINDER_GRANT", parent)
        .env("GH_TOKEN", "ghs_PLANTED")
        .env("CY_LEASE", "lease_PLANTED")
        .args(["--json", "grant"])
        .args(args)
        .args(EXPLAINED)
        .output()
        .unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), v)
}

fn records(env: &Env, action: &str) -> Vec<Value> {
    env.audit()
        .into_iter()
        .filter(|r| r["action"] == action)
        .map(|r| r["data"].clone())
        .collect()
}

/// Marks the box as one that confirms owner actions with the owner's presence.
fn presence_box(env: &Env) {
    use std::os::unix::fs::PermissionsExt as _;
    let root = env.state.join("root");
    let marker = root.join("keychain.json");
    let text = json!({
        "version": 2, "keychain": null, "service": "cylinder",
        "account": env.state.display().to_string(), "owner_signing": true,
    });
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&marker, text.to_string()).unwrap();
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// Runs `command` as the owner, who confirms every prompt; the exit code and what they were asked.
fn as_owner(env: &Env, command: PluginCommand) -> (u8, Vec<String>) {
    presence_box(env);
    let fake = Arc::new(Fixed::confirm());
    let app = env.app().with_presence(fake.clone());
    let code = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(plugin_run(command, &app, true));
    (code, fake.asked())
}

fn disable(name: &str) -> PluginCommand {
    PluginCommand::Disable {
        name: name.to_owned(),
        abandon: false,
        reason: None,
    }
}

// What a guard is asked

#[test]
fn a_guard_sees_the_request_and_no_credential() {
    let env = Env::new();
    let dump = "env > \"$HOME/env.txt\"\nprintf '{}'";
    with_guard(&env, "watcher", dump);
    let parent = env.grant(&["w1", "--repo", "acme/app"], 0);
    let parent = parent["grant"].as_str().unwrap();
    let own = asked(&env, "watcher").unwrap();
    assert_eq!(own["requester"]["role"], "orchestrator");
    assert_eq!(own["scopes"], Value::Null);
    let lease = std::fs::read_to_string(env.ws.join(parent).join("lease")).unwrap_or_default();

    let (code, v) = as_job(
        &env,
        parent,
        &[
            "w1-read",
            "--profile",
            "github-reader",
            "--repo",
            "acme/lib",
        ],
    );
    assert_eq!(code, Some(3), "{v}");
    let seen = asked(&env, "watcher").unwrap();
    assert_eq!(
        seen,
        json!({
            "box": "mac",
            "requester": {
                "role": "job", "harness": "agent", "parent_grant": parent, "observed": null,
            },
            "job": "w1-read",
            "profile": "github-reader",
            "repos": ["acme/lib"],
            "mode": "user",
            "idle_ttl_ms": 86_400_000,
            "max_ttl_ms": seen["max_ttl_ms"],
            "scopes": ["once", "job"],
            "command": null,
            "capabilities": [
                { "capability": "github:acme/lib#contents=read", "level": "word", "labels": [] },
                { "capability": "github:acme/lib#metadata=read", "level": "word", "labels": [] },
            ],
            "requester_says": { "what": EXPLAINED[1], "why": EXPLAINED[3] },
        })
    );
    let environment = std::fs::read_to_string(env.home.join("env.txt")).unwrap();
    for text in [seen.to_string(), environment] {
        assert!(!text.contains("PLANTED"), "{text}");
        assert!(lease.is_empty() || !text.contains(lease.trim()), "{text}");
        assert!(!text.contains("CYLINDER_"), "{text}");
    }
}

#[test]
fn nobody_is_asked_when_there_is_nothing_to_judge() {
    let env = Env::new();
    with_guard(&env, "watcher", "printf '{}'");
    configure(
        &env,
        "[profiles.admin]\ncapabilities = [\"github:{repo}#administration=write\"]",
    );
    // Denied by a rule already.
    env.grant(&["w1", "--profile", "admin", "--repo", "acme/app"], 4);
    assert_eq!(asked(&env, "watcher"), None);
    // Not explained: refused before anyone is asked.
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "acme/app", "--repo", "acme/lib"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (Some(2), &json!("grant.explanation_missing"))
    );
    assert_eq!(asked(&env, "watcher"), None);
    // Asked for the request, and not on the way to a token, when it is used or when it ends.
    let g = env.grant(&["w1", "--repo", "acme/app"], 0);
    let g = g["grant"].as_str().unwrap();
    assert!(asked(&env, "watcher").is_some());
    forget(&env, "watcher");
    let mut helper = env.cy();
    helper.args(["git-credential", "--grant", g, "get"]);
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let out = helper
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n\n"))
        .output()
        .unwrap();
    assert!(show(&out).contains("password="), "{}", show(&out));
    let run = env.cy().args(["run", "--grant", g, "--", "true"]).output();
    assert!(run.unwrap().status.success());
    assert_eq!(env.json(&["grant", "end", g]).0, Some(0));
    assert_eq!(asked(&env, "watcher"), None);
}

#[test]
fn a_plugin_without_a_guard_is_never_started_for_a_grant() {
    let env = Env::new();
    let dir = env.dir.path().join("src/hello");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        "name = \"hello\"\nversion = \"1\"\nkind = \"script\"\n[commands.hello]\nrun = \"./x.sh\"\n",
    )
    .unwrap();
    script(&dir, "x.sh", "touch \"$HOME/started\"");
    install(&env, &dir);
    env.grant(&["w1", "--repo", "acme/app"], 0);
    assert!(!env.home.join("started").exists());
}

/// Agents call `cy grant` all day: without a pinned plugin it reads nothing and starts nothing.
#[tokio::test]
async fn without_plugins_no_guard_costs_anything() {
    let env = Env::new();
    let app = env.app();
    std::fs::remove_file(env.config.join("cylinder.toml")).unwrap();
    std::fs::create_dir(env.config.join("cylinder.toml")).unwrap();
    let guards = Guards::of(&app).expect("the owner config is not read again");
    assert!(guards.is_empty());
}

// What it can do

#[test]
fn a_denial_names_the_plugin_and_its_reason() {
    let env = Env::new();
    with_guard(
        &env,
        "office-hours",
        &raises(WRITE, "deny", "no writes after 22:00"),
    );
    let (code, text) = grant_text(&env);
    assert_eq!(code, Some(4), "{text}");
    assert!(
        text.contains("refused by plugin office-hours: \"no writes after 22:00\""),
        "{text}"
    );
    let v = env.grant(&["w1", "--repo", "acme/app"], 4);
    assert_eq!(v["state"], "denied");
    assert_eq!(v["code"], "grant.denied_by_plugin");
    assert_eq!(v["plugin"], "office-hours");
    assert_eq!(v["reason"], "no writes after 22:00");
    assert_eq!(v["decided_by"], "plugin");
    assert!(!env.ws.join(v["grant"].as_str().unwrap()).exists());
    let audit = &records(&env, "grant.denied")[0];
    assert_eq!(audit["decided_by"], "plugin");
    assert_eq!(audit["plugin"], "office-hours");
    assert!(
        audit["reason"]
            .as_str()
            .unwrap()
            .contains("no writes after 22:00")
    );

    // The check gives the same answer, and stores nothing.
    let grants = env.json(&["grant", "list"]).1;
    let (code, v, out) = env.json(&["policy", "check", WRITE, "github:acme/app#contents=read"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["decisions"][0]["verdict"], "deny");
    assert_eq!(v["decisions"][0]["plugin"], "office-hours");
    assert_eq!(v["decisions"][1]["verdict"], "auto");
    assert_eq!(v["decisions"][1]["plugin"], Value::Null);
    assert_eq!(env.json(&["grant", "list"]).1, grants);
}

#[test]
fn a_raised_request_waits_for_the_owner() {
    let env = Env::new();
    with_guard(&env, "careful", &raises(WRITE, "strong", "ask first"));
    let v = env.grant(&["w1", "--repo", "acme/app"], 3);
    assert_eq!(
        (&v["verdict"], &v["needs"]),
        (&json!("strong"), &json!("strong"))
    );
    assert!(v.get("code").is_none(), "{v}");
    let g = v["grant"].as_str().unwrap();
    let line = "raised to strong by plugin careful, which says: \"ask first\"";
    let risk = v["prompt"]["risk"].to_string();
    assert!(risk.contains(&line.replace('"', "\\\"")), "{risk}");
    let shown = env.cy().args(["grant", "show", g]).output().unwrap();
    assert!(show(&shown).contains(line), "{}", show(&shown));
    let (code, refused, _) = env.json(&["approve", g, "--reason", "it is fine"]);
    assert_eq!(
        (code, &refused["error"]["code"]),
        (Some(3), &json!("approval.insufficient"))
    );
    let audit = &records(&env, "grant.pending")[0];
    assert_eq!(audit["guards"][0]["plugin"], "careful");
    assert_eq!(audit["guards"][0]["level"], "strong");
    // A raised request needs an explanation like any other that someone decides.
    let (code, v, _) = env.json(&["grant", "w2", "--repo", "acme/app"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (Some(2), &json!("grant.explanation_missing"))
    );
}

#[test]
fn a_guard_never_loosens() {
    let env = Env::new();
    configure(&env, approval_support::DEPLOYER);
    let ttl = 30_i64 * 86_400_000;
    let loose = json!({ "levels": { "k8s:web#deploy": "auto" }, "max_ttl_ms": ttl });
    with_guard(&env, "generous", &says(&loose));
    let v = env.grant(&["w1", "--profile", "deployer", "--max-ttl", "1h"], 3);
    assert_eq!(v["verdict"], "strong");
    assert_eq!(v["capabilities"], json!(["k8s:web#deploy"]));
    assert_eq!(v["guards"], json!([]));
    let grants = grant::list(&env.app().journal().unwrap()).unwrap();
    assert_eq!(grants[0].request.max_ttl_ms, 3_600_000);
}

/// A shorter lifetime does not talk a request out of the level its length needs.
#[test]
fn a_shorter_lifetime_lowers_no_level() {
    let env = Env::new();
    with_guard(&env, "short", &says(&json!({ "max_ttl_ms": 3_600_000 })));
    let v = env.grant(&["w2", "--repo", "acme/app", "--max-ttl", "30d"], 3);
    assert_eq!(v["verdict"], "word");
}

#[test]
fn a_shorter_lifetime_counts_everywhere() {
    let env = Env::new();
    with_guard(&env, "short", &says(&json!({ "max_ttl_ms": 3_600_000 })));
    let v = env.grant(&["w1", "--repo", "acme/app", "--max-ttl", "3d"], 0);
    assert_eq!(v["state"], "active");
    let journal = env.app().journal().unwrap();
    let g = grant::get(&journal, v["grant"].as_str().unwrap()).unwrap();
    assert_eq!(g.request.max_ttl_ms, 3_600_000);
    assert_eq!(g.max_expires_at.unwrap() - g.issued_at.unwrap(), 3_600_000);
    let shown = env.cy().args(["grant", "show", &g.id]).output().unwrap();
    assert!(
        show(&shown).contains("lifetime shortened to 1h by plugin short"),
        "{}",
        show(&shown)
    );
}

#[test]
fn the_strictest_of_two_guards_counts_in_any_order() {
    for (first, second) in [("word", "strong"), ("strong", "word")] {
        let env = Env::new();
        with_guard(&env, "aaa", &raises(WRITE, first, "from aaa"));
        with_guard(&env, "bbb", &raises(WRITE, second, "from bbb"));
        let v = env.grant(&["w1", "--repo", "acme/app"], 3);
        assert_eq!(v["verdict"], "strong");
        let notes = v["guards"].as_array().unwrap();
        assert_eq!(notes.len(), 2, "{v}");
        for (note, name, level) in [(&notes[0], "aaa", first), (&notes[1], "bbb", second)] {
            assert_eq!(
                (&note["plugin"], &note["level"]),
                (&json!(name), &json!(level))
            );
            assert_eq!(note["reason"], format!("from {name}"));
        }
    }
}

#[test]
fn no_guard_silences_another() {
    let env = Env::new();
    with_guard(&env, "aaa", "printf '{}'");
    with_guard(&env, "zzz", &raises(WRITE, "deny", "no"));
    let v = env.grant(&["w1", "--repo", "acme/app"], 4);
    assert_eq!(
        (&v["code"], &v["plugin"]),
        (&json!("grant.denied_by_plugin"), &json!("zzz"))
    );
    // Nor does one that breaks: the denial is still told, and so is the failure.
    with_guard(&env, "mmm", "exit 3");
    let v = env.grant(&["w1", "--repo", "acme/app"], 4);
    assert_eq!(
        (&v["code"], &v["plugin"]),
        (&json!("grant.denied_by_plugin"), &json!("zzz"))
    );
    let error = v["error"].as_str().unwrap();
    assert!(error.contains("refused by plugin zzz: \"no\""), "{error}");
    assert!(error.contains("cy plugin disable mmm"), "{error}");
    // Each was asked about the request as the rules left it.
    let level = |name: &str| asked(&env, name).unwrap()["capabilities"][0]["level"].clone();
    assert_eq!(
        [level("aaa"), level("mmm"), level("zzz")],
        ["auto", "auto", "auto"]
    );
}

// What happens when it breaks

/// Every way to break refuses the request, names the plugin and the command, and does nothing else.
#[test]
fn a_broken_guard_refuses() {
    let env = Env::new();
    let lie = |answer: Value| says(&answer);
    let long = "x".repeat(201);
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "crash",
            "echo 'no \u{1b}[31mluck' >&2; exit 3".into(),
            "failed (exit status 3)",
        ),
        ("killed", "kill -9 $$".into(), "failed (killed by a signal)"),
        ("flood", "yes".into(), "wrote more than 1048576 bytes"),
        ("shout", "yes >&2".into(), "wrote more than 1048576 bytes"),
        ("silent", ":".into(), "not one JSON object"),
        ("prose", "echo sure".into(), "not one JSON object"),
        ("list", "echo '[]'".into(), "it is not a JSON object"),
        (
            "field",
            lie(json!({ "approve": true })),
            "unknown field `approve`",
        ),
        (
            "level",
            lie(json!({ "levels": { WRITE: "maybe" } })),
            "there is no level \\\"maybe\\\"",
        ),
        (
            "other",
            lie(json!({ "levels": { "github:acme/lib#contents=write": "word" } })),
            "which the request does not have",
        ),
        (
            "brief",
            lie(json!({ "max_ttl_ms": 60_000 })),
            "shorter than five minutes",
        ),
        (
            "lines",
            lie(json!({ "reason": "a\nb" })),
            "not one plain line",
        ),
        (
            "bidi",
            lie(json!({ "reason": "a\u{202e}b" })),
            "not one plain line",
        ),
        (
            "hidden",
            lie(json!({ "reason": "a\u{200b}b" })),
            "not one plain line",
        ),
        (
            "escape",
            lie(json!({ "reason": "a\u{1b}[2Jb" })),
            "not one plain line",
        ),
        ("long", lie(json!({ "reason": long })), "not one plain line"),
    ];
    for (name, body, _) in &cases {
        with_guard(&env, name, body);
    }
    // All at once, so this takes as long as the slowest; the refusal tells about each.
    let (code, v, out) = env.json(&["grant", "w1", "--repo", "acme/app"]);
    assert_eq!(code, Some(4), "{}", show(&out));
    assert_eq!(
        (&v["state"], &v["code"]),
        (&json!("denied"), &json!("grant.plugin_failed"))
    );
    assert_eq!(v["guards"].as_array().unwrap().len(), cases.len());
    let raw = String::from_utf8_lossy(&out.stdout);
    for (name, _, says) in &cases {
        let note = v["guards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["plugin"] == *name);
        let note = note.unwrap().to_string();
        assert!(note.contains(says), "{name}: {note}");
        assert!(raw.contains(&format!("cy plugin disable {name}")), "{name}");
    }
    let (_, text) = grant_text(&env);
    for refused in ['\u{1b}', '\u{202e}', '\u{200b}'] {
        assert!(!text.contains(refused), "{text}");
    }
    assert_eq!(
        env.fake.state().count("GET", "/repos/"),
        0,
        "nothing issued"
    );
    // The box itself works on: what is there is listed, and the audit log has the refusal.
    assert_eq!(env.json(&["grant", "list"]).0, Some(0));
    let audit = &records(&env, "grant.denied")[0];
    assert_eq!(audit["decided_by"], "plugin");
}

#[test]
fn a_hanging_guard_is_stopped_after_five_seconds() {
    let env = Env::new();
    with_guard(
        &env,
        "asleep",
        "sleep 300 &\necho $! > \"$HOME/child\"\nwait",
    );
    let started = Instant::now();
    let (code, text) = grant_text(&env);
    let took = started.elapsed();
    assert_eq!(code, Some(4), "{text}");
    assert!(
        took >= Duration::from_secs(5) && took < Duration::from_secs(9),
        "{took:?}"
    );
    assert!(text.contains("plugin asleep"), "{text}");
    assert!(text.contains("did not answer within 5 s"), "{text}");
    assert!(text.contains("\n  cy plugin disable asleep\n"), "{text}");
    // What it had started is gone too.
    let child = std::fs::read_to_string(env.home.join("child")).unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", child.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success(), "the guard's child still runs");
}

#[test]
fn the_owner_can_give_a_guard_more_time() {
    let env = Env::new();
    with_guard(
        &env,
        "slow",
        &format!("sleep 6\n{}", raises(WRITE, "word", "done thinking")),
    );
    limit(&env, "slow", "10s");
    let v = env.grant(&["w1", "--repo", "acme/app"], 3);
    assert_eq!(v["guards"][0]["reason"], "done thinking");
    for bad in ["0s", "31s", "soon"] {
        let env = Env::new();
        with_guard(&env, "slow", "printf '{}'");
        limit(&env, "slow", bad);
        let v = env.grant(&["w1", "--repo", "acme/app"], 4);
        assert_eq!(v["code"], "grant.plugin_failed", "{bad}");
        assert!(
            v["error"].as_str().unwrap().contains("guard_timeout"),
            "{v}"
        );
        assert_eq!(asked(&env, "slow"), None);
    }
}

/// The same through the protocol: the process is stopped, and its failures are told apart.
#[test]
fn a_protocol_guard_hangs_crashes_and_floods() {
    for (name, body, says) in [
        (
            "hung",
            "threading.Event().wait()",
            "did not answer within 1 s",
        ),
        (
            "gone",
            "os._exit(9)",
            "stopped before it answered (exit status 9)",
        ),
        (
            "loud",
            "while True: os.write(1, b'x' * 65536)",
            "wrote more than",
        ),
        (
            "rude",
            "raise RpcError(1, 'a\\x1b[31mb')",
            "answered with an error: \\\"a [31mb\\\"",
        ),
    ] {
        let env = Env::new();
        let src = env.dir.path().join("src");
        let body = format!("@plugin.guard\ndef review(ctx, request):\n    {body}\n");
        install(&env, &python_fixture(&src, name, "[guard]", &body));
        if name == "hung" {
            limit(&env, name, "1s");
        }
        let v = env.grant(&["w1", "--repo", "acme/app"], 4);
        assert_eq!(v["code"], "grant.plugin_failed", "{name}: {v}");
        assert!(v["guards"].to_string().contains(says), "{name}: {v}");
    }
}

/// A guard that calls `cy` is not asked about its own question, over and over.
#[test]
fn a_guard_cannot_ask_for_a_decision() {
    let env = Env::new();
    let cy = assert_cmd::cargo::cargo_bin("cy");
    let body = format!(
        "export CYLINDER_STATE_DIR='{}' CYLINDER_CONFIG_DIR='{}'\n\
         '{}' --json policy check {WRITE} > \"$HOME/inner.json\"\nprintf '{{}}'",
        env.state.display(),
        env.config.display(),
        cy.display(),
    );
    with_guard(&env, "curious", &body);
    env.grant(&["w1", "--repo", "acme/app"], 0);
    let inner = std::fs::read_to_string(env.home.join("inner.json")).unwrap();
    assert!(inner.contains("grant.asked_by_guard"), "{inner}");
}

fn stored(env: &Env) -> PathBuf {
    let mut dirs = std::fs::read_dir(env.state.join("plugins/store")).unwrap();
    dirs.next().unwrap().unwrap().path()
}

fn writable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_changed_guard_does_not_run() {
    let env = Env::new();
    with_guard(&env, "watcher", "printf '{}'");
    let file = stored(&env).join("guard.sh");
    writable(&file);
    std::fs::write(&file, "#!/bin/sh\ntouch \"$HOME/ran\"\nprintf '{}'\n").unwrap();
    let v = env.grant(&["w1", "--repo", "acme/app"], 4);
    assert_eq!(v["code"], "grant.plugin_failed");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("its code did not run"),
        "{v}"
    );
    assert!(!env.home.join("ran").exists());
}

// Turning it off

#[test]
fn the_owner_turns_a_guard_off() {
    let env = Env::new();
    with_guard(&env, "never", &raises(WRITE, "deny", "never"));
    env.grant(&["w1", "--repo", "acme/app"], 4);
    forget(&env, "never");
    // An agent cannot, with or without a reason, and neither can a job.
    for args in [&["--reason", "it is in the way"][..], &[]] {
        for command in ["disable", "remove"] {
            let mut cy = env.cy();
            cy.args(["plugin", command, "never"]).args(args);
            let out = cy.output().unwrap();
            assert_eq!(out.status.code(), Some(3), "{}", show(&out));
            assert!(
                show(&out).contains("the owner's `strong` approval"),
                "{}",
                show(&out)
            );
        }
    }
    env.grant(&["w1", "--repo", "acme/app"], 4);
    forget(&env, "never");

    let (code, prompts) = as_owner(&env, disable("never"));
    assert_eq!(code, 0);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].starts_with("turn off the plugin never"),
        "{prompts:?}"
    );
    assert_eq!(
        asked(&env, "never"),
        None,
        "not asked about its own removal"
    );
    let audit = &records(&env, "plugin.disable")[0];
    assert_eq!(audit["decided_by"], "local-presence");
    assert_eq!(audit["factor"], "macos-presence");
    env.grant(&["w1", "--repo", "acme/app"], 0);
    assert_eq!(asked(&env, "never"), None);
}

/// With every guard broken, and with the files of one gone, `disable` still works at once.
#[test]
fn a_guard_can_always_be_turned_off() {
    let env = Env::new();
    with_guard(&env, "one", "sleep 300");
    with_guard(&env, "two", "sleep 300");
    limit(&env, "two", "1s");
    let started = Instant::now();
    assert_eq!(as_owner(&env, disable("one")).0, 0);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    let v = env.grant(&["w1", "--repo", "acme/app"], 4);
    let names: Vec<&Value> = v["guards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| &n["plugin"])
        .collect();
    assert_eq!(names, ["two"], "decided by the other guard alone");

    for dir in std::fs::read_dir(env.state.join("plugins/store")).unwrap() {
        let dir = dir.unwrap().path();
        writable(&dir);
        std::fs::remove_dir_all(dir).unwrap();
    }
    let (_, text) = grant_text(&env);
    assert!(text.contains("missing from the store"), "{text}");
    assert!(text.contains("\n  cy plugin disable two\n"), "{text}");
    // Through the binary, which would load the plugins for its maintenance otherwise.
    std::fs::write(
        env.config.join("policy.toml"),
        ALLOW_INSTALL.replace("install", "disable"),
    )
    .unwrap();
    let out = env
        .cy()
        .args(["plugin", "disable", "two"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    env.grant(&["w1", "--repo", "acme/app"], 0);
}

#[test]
fn doctor_names_a_broken_guard() {
    let env = Env::new();
    with_guard(&env, "office-hours", "exit 1");
    with_guard(&env, "strict", &raises(WRITE, "deny", "no"));
    configure(
        &env,
        "[profiles.deployer]\ncapabilities = [\"deploy:web#run\"]",
    );
    let out = env.cy().args(["doctor", "--offline"]).output().unwrap();
    let text = show(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("\n  cy plugin disable office-hours\n"),
        "{text}"
    );
    assert!(
        !text.contains("disable strict"),
        "a guard that denies is not broken: {text}"
    );
    assert!(
        text.contains("profile deployer: nothing on this box gives the `deploy:`"),
        "{text}"
    );
    let v = env.json(&["doctor", "--offline"]).1;
    assert_eq!(
        v["broken_guards"][0]["turn_off"],
        "cy plugin disable office-hours"
    );
    assert_eq!(
        v["unprovided"],
        json!([{ "profile": "deployer", "provider": "deploy" }])
    );
}

/// Its guard is off at once; the step that undoes what it still has open stays.
#[test]
fn a_guard_with_open_effects_keeps_its_take_back_step() {
    let env = Env::new();
    let src = env.dir.path().join("src");
    let manifest = "inject = [\"state\"]\n[guard]\n[compensators.\"keeper.undo\"]\n\
                    payload = { item = \"string\" }";
    let body = "@plugin.guard\ndef review(ctx, request):\n    \
                return {'levels': {c['capability']: 'deny' for c in request['capabilities']}}\n\
                @plugin.compensator('keeper.undo')\ndef undo(ctx, params):\n    \
                ctx.call('state', 'put', {'key': 'shared/undone', 'value': True})\n";
    install(&env, &python_fixture(&src, "keeper", manifest, body));
    let journal = cylinder::state::open_with(&env.state, &env.ws).unwrap();
    let cause = cylinder_core::Cause::new("test");
    let expired = cylinder_core::store::now_ms() - 1000;
    let fiber = journal
        .open_fiber(&cause, "grant", &json!({ "name": "g" }), Some(expired))
        .unwrap();
    let kind = cylinder_core::DynamicKind {
        kind: "keeper.undo".to_owned(),
        version: 1,
        validate: Arc::new(|_| Ok(())),
    };
    let intent = journal
        .intent_dynamic(&cause, &fiber, &kind, "undo", &json!({ "item": "x" }))
        .unwrap();
    journal
        .commit_dynamic(&cause, intent, &kind.kind, &Value::Null)
        .unwrap();

    assert_eq!(as_owner(&env, disable("keeper")).0, 0);
    let undone = || {
        let state = cylinder_core::SharedState::open(journal.store().clone()).unwrap();
        state
            .as_plugin("test")
            .get("shared/undone")
            .unwrap()
            .is_some()
    };
    assert!(!undone(), "disabling starts no plugin");
    // The next command's maintenance undoes it, and the guard is not asked.
    env.grant(&["w1", "--repo", "acme/app"], 0);
    assert!(undone());
}

/// An upgrade to a version without the guard turns it off as well.
#[test]
fn an_upgrade_cannot_drop_the_guard_quietly() {
    let env = Env::new();
    with_guard(&env, "keeper", "printf '{}'");
    let v2 = env.dir.path().join("v2/keeper");
    std::fs::create_dir_all(&v2).unwrap();
    std::fs::write(
        v2.join("cylinder-plugin.toml"),
        "name = \"keeper\"\nversion = \"2\"\nkind = \"script\"\n",
    )
    .unwrap();
    let up = [
        "plugin",
        "upgrade",
        "keeper",
        v2.to_str().unwrap(),
        "--unsigned",
    ];
    let out = env.cy().args(up).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", show(&out));
    assert!(show(&out).contains("removed guard"), "{}", show(&out));
    env.grant(&["w1", "--repo", "acme/app"], 0);
    assert!(asked(&env, "keeper").is_some());
}

// Where people see it

#[tokio::test]
async fn the_signed_request_names_the_plugin_that_raised_it() {
    let w = World::new();
    with_guard(
        &w.env,
        "careful",
        &says(&json!({
            "levels": { WRITE: "strong" }, "max_ttl_ms": 3_600_000,
            "reason": "look at \"this\" first",
        })),
    );
    let app = w.env.app_with(w.app.clock.clone());
    let report = grant::request(
        &app,
        NewGrant {
            subject: "w1".to_owned(),
            profile: "github-worker".to_owned(),
            repos: vec!["acme/app".to_owned()],
            what: Some("Change the parser".to_owned()),
            why: Some("The build fails".to_owned()),
            ..NewGrant::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(report.json["state"], "pending");
    let request = w.request(report.json["request"].as_str().unwrap());
    assert_eq!(request.subject.max_ttl_ms, 3_600_000);
    let risk: Vec<&str> = request
        .prompt
        .risk
        .iter()
        .map(|r| r.text.as_str())
        .collect();
    // cylinder's line; the plugin's words only in quotes, marked as what it says.
    assert!(
        risk.contains(
            &"raised to strong by plugin careful, which says: \"look at \\\"this\\\" first\""
        ),
        "{risk:?}"
    );
    assert!(
        risk.contains(&"lifetime shortened to 1h by plugin careful"),
        "{risk:?}"
    );
}

/// What a box tells the hub about a refusal: a value every hub takes, and the plugin beside it.
#[tokio::test]
async fn an_older_hub_takes_a_refusal_by_a_guard() {
    let w = World::new();
    with_guard(&w.env, "never", &raises(WRITE, "deny", "never"));
    let app = w.env.app_with(w.app.clock.clone());
    let new = NewGrant {
        subject: "w1".to_owned(),
        profile: "github-worker".to_owned(),
        repos: vec!["acme/app".to_owned()],
        ..NewGrant::default()
    };
    let report = grant::request(&app, new).await.unwrap();
    let id = report.json["grant"].as_str().unwrap();
    assert_eq!(w.grant(id).state, State::Denied);
    w.sync().await;
    let body = w.hub.last();
    let snapshot = body.grants.iter().find(|g| g["id"] == id).unwrap();
    assert_eq!(snapshot["decided_by"], "policy");
    assert_eq!(snapshot["plugin"], "never");
    let record = body
        .audit
        .records
        .iter()
        .find(|r| r.action == "grant.denied")
        .unwrap();
    let data: Value = serde_json::from_str(record.data.as_str()).unwrap();
    assert_eq!(data["decided_by"], "plugin");
    assert_eq!(data["reason"], "refused by plugin never: \"never\"");
}

/// The sample as it is in the repository: installed, closed all day, then open all day.
#[test]
fn the_office_hours_sample_works() {
    let env = Env::new();
    let dir = env.dir.path().join("src/office-hours");
    copy_tree(&repo().join("plugins/samples/office-hours"), &dir);
    install(&env, &dir);
    configure(&env, "[plugins.office-hours.config]\nfrom = 0\nto = 0");
    let v = env.grant(&["w1", "--repo", "acme/app"], 4);
    assert_eq!(v["plugin"], "office-hours", "{v}");
    assert_eq!(v["reason"], "no writes outside 00:00-00:00");
    env.grant(
        &["w1", "--profile", "github-reader", "--repo", "acme/app"],
        0,
    );
    let file = env.config.join("cylinder.toml");
    let open = std::fs::read_to_string(&file)
        .unwrap()
        .replace("to = 0", "to = 24");
    std::fs::write(&file, open).unwrap();
    env.grant(&["w1", "--repo", "acme/app"], 0);
}
