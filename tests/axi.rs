//! `cy axi` (C-4): the axi plugin in `plugins/axi` (a Rust binary), bundled with `cy-axi bundle`,
//! installed with `cy plugin add` and run through the real `cy` binary - TOON output, the home view,
//! counts and empty states, grant requests, structured errors and exit codes, help, secret names
//! only, the session hooks (Claude Code, Codex, `OpenCode`) and the skill. The TOON encoder's
//! reference vectors are checked in the plugin crate (`plugins/axi/tests/toon.rs`).

mod plugin_support;
mod secret_fixture;
mod support;

use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::OnceLock;

use serde_json::Value;
use support::{Env, show};

const ALLOW_INSTALL: &str =
    "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n";

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The plugin's source directory.
fn plugin_src() -> PathBuf {
    repo().join("plugins/axi")
}

/// The installable plugin directory: `cy-axi bundle` of a fresh build of `plugins/axi`.
///
/// The plugin is its own workspace member, so its binary is built here, into a target directory of
/// its own (the outer `cargo test` may hold the lock on the main one, as for trybuild).
fn plugin_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let cy = assert_cmd::cargo::cargo_bin("cy");
        let target = cy.parent().unwrap().parent().unwrap().join("axi-plugin");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = std::process::Command::new(cargo)
            .args(["build", "--locked", "--quiet", "--message-format=json"])
            .args(["--package", "cylinder-axi", "--bin", "cy-axi"])
            .env("CARGO_TARGET_DIR", &target)
            .current_dir(repo())
            .output()
            .unwrap();
        assert!(out.status.success(), "build cy-axi: {}", show(&out));
        let exe = text(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find_map(|m| {
                (m["target"]["name"] == "cy-axi")
                    .then(|| m["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("cargo reported no cy-axi executable");
        let dir = target.join(format!("bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out = std::process::Command::new(exe)
            .arg("bundle")
            .arg(&dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "cy-axi bundle: {}", show(&out));
        dir
    })
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Installs the axi plugin with `cy` (the install tier lowered in the owner policy).
fn install(config: &Path, mut cy: assert_cmd::Command) {
    let policy = config.join("policy.toml");
    let rules = std::fs::read_to_string(&policy).unwrap_or_default();
    std::fs::write(&policy, rules + ALLOW_INSTALL).unwrap();
    let out = cy
        .args([
            "plugin",
            "add",
            plugin_dir().to_str().unwrap(),
            "--unsigned",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "install: {}", show(&out));
}

/// Points the axi plugin at the built `cy` in the owner config; returns its path.
fn configure_cy(config: &Path) -> PathBuf {
    let cy = assert_cmd::cargo::cargo_bin("cy");
    let file = config.join("cylinder.toml");
    let mut text = std::fs::read_to_string(&file).unwrap();
    let _ = write!(text, "\n[plugins.axi.config]\ncy = \"{}\"\n", cy.display());
    std::fs::write(&file, text).unwrap();
    cy
}

/// A box with the axi plugin, finding `cy` through `PATH` (a link in the fake-bin directory).
fn axi_box() -> Env {
    let env = Env::new();
    install(&env.config, env.cy());
    std::os::unix::fs::symlink(assert_cmd::cargo::cargo_bin("cy"), env.bin.join("cy")).unwrap();
    env
}

/// `cy axi <args>`; asserts that no token the fake GitHub issued is printed.
fn axi(env: &Env, args: &[&str]) -> Output {
    axi_with(env, args, &[])
}

fn axi_with(env: &Env, args: &[&str], vars: &[(String, String)]) -> Output {
    let out = env
        .cy()
        .arg("axi")
        .args(args)
        .envs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .output()
        .unwrap();
    let (o, e) = (text(&out.stdout), text(&out.stderr));
    let state = env.fake.state();
    for token in state.tokens.keys() {
        assert!(
            !o.contains(token.as_str()) && !e.contains(token.as_str()),
            "token printed: {o}{e}"
        );
    }
    out
}

/// Asserts exit `code` and an empty stderr; returns stdout.
fn ok(out: &Output, code: i32) -> String {
    assert_eq!(out.status.code(), Some(code), "{}", show(out));
    assert_eq!(text(&out.stderr), "", "{}", show(out));
    text(&out.stdout)
}

fn id(v: &Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

/// The value of the top-level or indented `key: value` line in TOON `out`.
fn field(out: &str, key: &str) -> Option<String> {
    out.lines().find_map(|l| {
        l.trim_start()
            .strip_prefix(&format!("{key}: "))
            .map(str::to_owned)
    })
}

#[test]
fn not_installed_is_unknown_command() {
    let env = Env::new();
    let out = env.cy().arg("axi").output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", show(&out));
    assert!(text(&out.stderr).contains("unknown command `axi`"));
}

#[test]
fn home_view_on_a_fresh_box() {
    let env = axi_box();
    // HOME above the fake-bin directory: `bin:` is shown with `~`.
    let home = env.bin.parent().unwrap().to_str().unwrap().to_owned();
    let out = ok(&axi_with(&env, &[], &[("HOME".into(), home)]), 0);
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("bin: ~/bin/cy"), "{out}");
    assert!(
        lines
            .next()
            .unwrap()
            .starts_with("description: \"Scoped keys, secrets and permissions"),
        "{out}"
    );
    assert!(
        out.contains("\ngrants:\n  active: 0\n  pending: 0\n"),
        "{out}"
    );
    assert!(field(&out, "separation").is_some(), "{out}");
    assert!(
        field(&out, "doctor").unwrap().starts_with("\"healthy"),
        "{out}"
    );
    assert!(out.contains("\nhelp["), "{out}");
    assert!(
        out.contains("Run `cy axi grant <subject> --profile github-worker --repo <owner/name>`"),
        "{out}"
    );
    assert!(!out.contains("expiring"), "{out}");
    let (_, plugins, _) = env.json(&["plugin", "list"]);
    assert!(
        plugins["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "axi"),
        "{plugins}"
    );
}

#[test]
fn configured_cy_is_used_without_path() {
    let env = Env::new();
    install(&env.config, env.cy());
    let cy = configure_cy(&env.config);
    let out = ok(&axi(&env, &[]), 0);
    assert_eq!(
        out.lines().next().unwrap(),
        format!("bin: {}", cy.display())
    );
}

#[test]
fn missing_cy_is_a_structured_error() {
    let env = Env::new();
    install(&env.config, env.cy());
    let out = axi_with(
        &env,
        &["grants"],
        &[("PATH".into(), env.bin.display().to_string())],
    );
    // The plugin is a binary of its own: nothing else needs to be on PATH.
    let stdout = ok(&out, 1);
    assert!(
        stdout.starts_with("error: cannot find the `cy` executable\ncode: CY_NOT_FOUND\n"),
        "{stdout}"
    );
}

#[test]
fn home_view_counts_and_workspace_grant() {
    let env = axi_box();
    let active = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let pending = id(&env.grant(&["w2", "--repo", "acme/app", "--repo", "acme/lib"], 3));
    let out = ok(&axi(&env, &[]), 0);
    assert!(
        out.contains("\ngrants:\n  active: 1\n  pending: 1\n"),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "\nexpiring[1]{{id,subject,expires_in}}:\n  {active},w1,23h59m\n"
        )) || out.contains(&format!(
            "\nexpiring[1]{{id,subject,expires_in}}:\n  {active},w1,1d\n"
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "\nwaiting[1]{{id,subject,needs}}:\n  {pending},w2,word\n"
        )),
        "{out}"
    );
    // Inside the active grant's workspace: that grant.
    let out = ok(&axi_with(&env, &[], &env.workspace_env(&active)), 0);
    assert!(
        out.contains(&format!(
            "\ngrant:\n  id: {active}\n  state: active\n  subject: w1\n"
        )),
        "{out}"
    );
    assert!(
        out.contains("  capabilities[4]: \"github:acme/app#contents=write\","),
        "{out}"
    );
    assert!(field(&out, "expires_in").is_some(), "{out}");
    assert!(!out.contains("\ngrants:"), "{out}");
    assert!(
        out.contains(&format!(
            "Run `cy axi grant view {active}` for the whole grant"
        )),
        "{out}"
    );
}

#[test]
fn grants_list_fields_states_and_empty() {
    let env = axi_box();
    let out = ok(&axi(&env, &["grants", "--state", "pending"]), 0);
    assert!(
        out.starts_with("count: 0 of 0 total\ngrants: 0 pending grants\nhelp["),
        "{out}"
    );
    let g1 = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let g2 = id(&env.grant(&["w2", "--repo", "acme/app", "--repo", "acme/lib"], 3));
    let out = ok(&axi(&env, &["grants"]), 0);
    assert!(
        out.starts_with("count: 2 of 2 total\ngrants[2]{id,state,subject,expires_in}:\n"),
        "{out}"
    );
    assert!(
        out.contains(&format!("\n  {g2},pending,w2,null\n")),
        "{out}"
    );
    assert!(out.contains(&format!("\n  {g1},active,w1,")), "{out}");
    let out = ok(&axi(&env, &["grants", "--fields", "id,repos"]), 0);
    assert!(out.contains("grants[2]{id,repos}:\n"), "{out}");
    assert!(
        out.contains(&format!("\n  {g2},acme/app acme/lib\n")),
        "{out}"
    );
    let out = ok(&axi(&env, &["grants", "--state=pending"]), 0);
    assert!(out.starts_with("count: 1 of 2 total\n"), "{out}");
    let out = ok(&axi(&env, &["grants", "--limit", "1"]), 0);
    assert!(out.starts_with("count: 1 of 2 total\n"), "{out}");
    assert!(
        out.contains("Run `cy axi grants --limit 2` to see all 2"),
        "{out}"
    );
    let out = ok(&axi(&env, &["grants", "--full"]), 0);
    assert!(
        out.contains("grants[2]{id,state,subject,verdict,repos,created_at,expires_in}:"),
        "{out}"
    );
    // Unknown field: usage error naming the allowed ones.
    let out = ok(&axi(&env, &["grants", "--fields", "id,secret"]), 2);
    assert!(
        out.starts_with(
            "error: \"unknown field secret; use any of id,state,subject,verdict,repos,created_at,expires_in\"\ncode: VALIDATION_ERROR\n"
        ),
        "{out}"
    );
    // Ended grants leave the default view and stay under --state all.
    ok(&axi(&env, &["grant", "end", &g1]), 0);
    let out = ok(&axi(&env, &["grants"]), 0);
    assert!(out.starts_with("count: 1 of 2 total\n"), "{out}");
    let out = ok(&axi(&env, &["grants", "--state", "all"]), 0);
    assert!(out.contains(&format!("\n  {g1},ended,w1,null\n")), "{out}");
}

#[test]
fn grant_requests_are_idempotent_and_pending_is_a_result() {
    let env = axi_box();
    let out = ok(&axi(&env, &["grant", "w1", "--repo", "acme/app"]), 0);
    assert!(
        out.starts_with("existing: false\ngrant:\n  id: g_"),
        "{out}"
    );
    let gid = field(&out, "id").unwrap();
    assert_eq!(field(&out, "state").as_deref(), Some("active"));
    assert!(
        out.contains(&format!("Run `cy run --grant {gid} -- <command>`")),
        "{out}"
    );
    let again = ok(
        &axi(
            &env,
            &[
                "grant",
                "w1",
                "--repo=acme/app",
                "--profile",
                "github-worker",
            ],
        ),
        0,
    );
    assert!(again.starts_with("existing: true\n"), "{again}");
    assert_eq!(field(&again, "id"), Some(gid.clone()));
    // Another profile is another grant.
    let reader = ok(
        &axi(
            &env,
            &[
                "grant",
                "w1",
                "--repo",
                "acme/app",
                "--profile",
                "github-reader",
            ],
        ),
        0,
    );
    assert!(reader.starts_with("existing: false\n"), "{reader}");
    assert_ne!(field(&reader, "id"), Some(gid.clone()));
    // `word`: a normal result with what to do.
    let out = ok(
        &axi(
            &env,
            &[
                "grant",
                "w2",
                "--repo",
                "acme/app",
                "--repo",
                "acme/lib",
                "--what",
                "Rename the option in both",
                "--why",
                "They must change together",
            ],
        ),
        0,
    );
    assert_eq!(field(&out, "state").as_deref(), Some("pending"));
    assert_eq!(field(&out, "needs").as_deref(), Some("word"));
    let pending = field(&out, "id").unwrap();
    assert!(field(&out, "summary").is_some(), "{out}");
    assert!(
        out.contains(&format!(
            "Run `cy approve {pending} --reason \\\"<why>\\\"`, then `cy axi grant resume {pending}`"
        )),
        "{out}"
    );
    let again = ok(
        &axi(
            &env,
            &["grant", "w2", "--repo", "acme/lib", "--repo", "acme/app"],
        ),
        0,
    );
    assert!(again.starts_with("existing: true\n"), "{again}");
    // Approved by the orchestrator in its own name, then resumed through cy axi.
    let (status, _, o) = env.json(&["approve", &pending, "--reason", "fine"]);
    assert_eq!(status, Some(3), "{}", show(&o));
    let out = ok(&axi(&env, &["grant", "view", &pending]), 0);
    assert_eq!(field(&out, "state").as_deref(), Some("approved"));
    assert!(
        out.contains(&format!("Run `cy axi grant resume {pending}` to issue it")),
        "{out}"
    );
    let out = ok(&axi(&env, &["grant", "resume", &pending]), 0);
    assert_eq!(field(&out, "state").as_deref(), Some("active"));
    // View: the full summary on request.
    let out = ok(&axi(&env, &["grant", "view", &pending, "--full"]), 0);
    assert!(
        field(&out, "summary").is_some_and(|s| !s.contains("truncated")),
        "{out}"
    );
}

/// What a job sends for more access.
const ASK: [&str; 9] = [
    "request",
    "--profile",
    "github-reader",
    "--repo",
    "acme/lib",
    "--what",
    "Read the parser",
    "--why",
    "The bug is in its error path",
];

#[test]
fn request_prints_how_to_wait() {
    let env = axi_box();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let job = env.workspace_env(&parent);
    let out = ok(&axi_with(&env, &ASK, &job), 0);
    assert_eq!(field(&out, "state").as_deref(), Some("pending"), "{out}");
    assert_eq!(field(&out, "needs").as_deref(), Some("word"), "{out}");
    assert_eq!(field(&out, "subject").as_deref(), Some("w1"), "{out}");
    assert_eq!(field(&out, "requester").as_deref(), Some("job"), "{out}");
    assert!(field(&out, "pending_until").is_some(), "{out}");
    let child = field(&out, "id").unwrap();
    assert_ne!(child, parent);
    assert!(
        out.contains(&format!("Run `cy axi grant {child} --wait`")),
        "{out}"
    );
    let shown = env.json(&["grant", "show", &child]).1;
    assert_eq!(shown["explanation"]["what"], "Read the parser");
    // Approved while nobody waits: the next wait issues it.
    env.json(&["approve", &child, "--reason", "it needs the parser"]);
    let out = ok(&axi_with(&env, &["grant", &child, "--wait"], &job), 0);
    assert_eq!(field(&out, "state").as_deref(), Some("active"), "{out}");
}

#[test]
fn request_passes_the_command() {
    let env = axi_box();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let job = env.workspace_env(&parent);
    // Its flags are its own, also those `cy axi` knows.
    let command = ["sh", "-c", "exit 0", "--help", "--repo", "--", "x"];
    let ask = |command: &[&str]| {
        let mut call = ASK.to_vec();
        call.push("--");
        call.extend(command);
        ok(&axi_with(&env, &call, &job), 0)
    };
    let child = field(&ask(&command), "id").unwrap();
    let shown = env.json(&["grant", "show", &child]).1;
    assert_eq!(shown["command"], serde_json::json!(command));
    // The orchestrator is told that it decides, and for how long.
    let out = ok(&axi(&env, &["grant", "view", &child]), 0);
    assert!(out.contains("You decide this one"), "{out}");
    assert!(out.contains("--scope job"), "{out}");
    // The job is told how to use what it got.
    env.json(&["approve", &child, "--reason", "one push"]);
    let out = ok(&axi_with(&env, &["grant", &child, "--wait"], &job), 0);
    assert_eq!(field(&out, "scope").as_deref(), Some("once"), "{out}");
    assert!(
        out.contains(&format!("for one run: `cy run --grant {child}`")),
        "{out}"
    );
    let child = field(&ask(&["git", "push"]), "id").unwrap();
    env.json(&["approve", &child, "--reason", "all day", "--scope", "job"]);
    let out = ok(&axi_with(&env, &["grant", &child, "--wait"], &job), 0);
    assert_eq!(field(&out, "scope").as_deref(), Some("job"), "{out}");
    assert!(out.contains("until the job ends"), "{out}");
    // cy refuses a command it would have to change.
    let mut call = ASK.to_vec();
    call.extend(["--", "sh", "a\nb"]);
    let out = ok(&axi_with(&env, &call, &job), 2);
    assert!(out.contains("\ncode: grant.command_invalid\n"), "{out}");
}

#[test]
fn a_partial_grant_names_what_was_refused() {
    let env = axi_box();
    let wide = [
        &["grant", "w1", "--repo", "acme/app", "--repo", "acme/lib"][..],
        &support::EXPLAINED,
    ]
    .concat();
    let out = ok(&axi(&env, &wide), 0);
    assert!(out.contains("--only <capability>"), "{out}");
    let g = field(&out, "id").unwrap();
    assert!(!out.contains("refused["), "{out}");
    let code = "github:acme/app#contents=write";
    env.json(&["approve", &g, "--only", code, "--reason", "only the code"]);
    let out = ok(&axi(&env, &["grant", &g, "--wait"]), 0);
    assert_eq!(field(&out, "mode").as_deref(), Some("app-bot"), "{out}");
    for part in [
        "capabilities[2]",
        "refused[6]",
        "github:acme/lib#contents=write",
        "only the code",
        "cy run --grant",
        "ask again with a better reason: cy grant w1",
    ] {
        assert!(out.contains(part), "{part}: {out}");
    }
    // The same request again is this grant, not a new question to whoever approves.
    let out = ok(&axi(&env, &wide), 0);
    assert_eq!(field(&out, "existing").as_deref(), Some("true"), "{out}");
    assert_eq!(field(&out, "id"), Some(g));
}

#[test]
fn a_request_shows_who_denied_it_and_why() {
    let env = axi_box();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let job = env.workspace_env(&parent);
    let child = field(&ok(&axi_with(&env, &ASK, &job), 0), "id").unwrap();
    let (status, _, o) = env.json(&["deny", &child, "--note", "read the docs instead"]);
    assert_eq!(status, Some(0), "{}", show(&o));
    let out = ok(&axi_with(&env, &["grant", &child, "--wait"], &job), 1);
    assert!(out.contains("\ncode: denied\n"), "{out}");
    assert!(
        out.contains("orchestrator says: read the docs instead"),
        "{out}"
    );
}

/// A refusal by a plugin is told apart from a rule's, and a broken plugin from both.
#[test]
fn a_refusal_by_a_plugin_names_it() {
    for (name, body, code, says) in [
        (
            "office-hours",
            r#"printf '{"levels":{"github:acme/app#contents=write":"deny"},"reason":"not now"}'"#,
            "grant.denied_by_plugin",
            "refused by plugin office-hours: ",
        ),
        (
            "broken-one",
            "exit 1",
            "grant.plugin_failed",
            "cy plugin disable broken-one",
        ),
    ] {
        let env = axi_box();
        let dir = env.dir.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(
            "name = \"{name}\"\nversion = \"1\"\nkind = \"script\"\n[guard]\nrun = \"./guard.sh\"\n"
        );
        std::fs::write(dir.join("cylinder-plugin.toml"), manifest).unwrap();
        plugin_support::script(&dir, "guard.sh", &format!("cat > /dev/null\n{body}"));
        let added = env
            .cy()
            .args(["plugin", "add", dir.to_str().unwrap(), "--unsigned"])
            .output()
            .unwrap();
        assert!(added.status.success(), "{}", show(&added));
        let out = ok(&axi(&env, &["grant", "w1", "--repo", "acme/app"]), 1);
        assert!(out.contains(&format!("\ncode: {code}\n")), "{out}");
        assert!(out.contains(says), "{out}");
        assert!(!out.contains("cy policy check"), "{out}");
    }
}

#[test]
fn a_request_needs_a_grant_and_an_explanation() {
    let env = axi_box();
    let out = ok(&axi(&env, &ASK), 1);
    assert!(out.contains("\ncode: request.no_grant\n"), "{out}");
    assert!(out.contains("cy axi grant <subject>"), "{out}");
    let out = ok(&axi(&env, &ASK[..7]), 2);
    assert!(out.contains("cy axi request needs --why"), "{out}");
    assert!(out.contains("\ncode: VALIDATION_ERROR\n"), "{out}");
}

/// Longer than one plugin call may take is never tried: a pending answer comes back in time.
#[test]
fn a_wait_without_an_answer_stays_pending() {
    let env = axi_box();
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let job = env.workspace_env(&parent);
    let child = field(&ok(&axi_with(&env, &ASK, &job), 0), "id").unwrap();
    let out = ok(&axi_with(&env, &["grant", &child, "--wait"], &job), 0);
    assert_eq!(field(&out, "state").as_deref(), Some("pending"), "{out}");
    assert!(
        out.contains(&format!("cy grant wait {child} --timeout 10m")),
        "{out}"
    );
}

#[test]
fn an_unexplained_request_says_what_to_add() {
    let env = axi_box();
    // Without an explanation the owner is not asked, and the error says what to add.
    let out = ok(
        &axi(
            &env,
            &["grant", "w4", "--repo", "acme/app", "--repo", "acme/lib"],
        ),
        2,
    );
    assert!(out.contains("grant.explanation_missing"), "{out}");
    assert!(out.contains("--what") && out.contains("--why"), "{out}");
}

#[test]
fn denied_requests_are_errors_and_end_is_idempotent() {
    let env = axi_box();
    let gid = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let mut config = std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap();
    config
        .push_str("\n[profiles.admin]\ncapabilities = [\"github:{repo}#administration=write\"]\n");
    std::fs::write(env.config.join("cylinder.toml"), config).unwrap();
    let out = ok(
        &axi(
            &env,
            &["grant", "w3", "--profile", "admin", "--repo", "acme/app"],
        ),
        1,
    );
    assert!(out.starts_with("error: \"grant g_"), "{out}");
    assert!(
        out.contains("#administration=write` is denied\"\n"),
        "{out}"
    );
    assert!(out.contains("\ncode: denied\n"), "{out}");
    // Ending: through cy, and idempotent.
    let out = ok(&axi(&env, &["grant", "end", &gid]), 0);
    assert!(out.contains("\n  state: ended\n"), "{out}");
    ok(&axi(&env, &["grant", "end", &gid]), 0);
}

#[test]
fn strong_requests_never_prompt() {
    let env = axi_box();
    let policy = env.config.join("policy.toml");
    let rules = std::fs::read_to_string(&policy).unwrap();
    std::fs::write(
        &policy,
        rules + "[[rule]]\ncapability = \"github:*#contents=write\"\nverdict = \"strong\"\n",
    )
    .unwrap();
    let mut request = vec!["grant", "w1", "--repo", "acme/app"];
    request.extend(support::EXPLAINED);
    let out = ok(&axi(&env, &request), 0);
    assert_eq!(field(&out, "state").as_deref(), Some("pending"));
    assert_eq!(field(&out, "needs").as_deref(), Some("strong"));
    assert!(
        out.contains("Only the owner approves this: on a paired device or with `cy approve g_"),
        "{out}"
    );
}

#[test]
fn errors_are_structured_on_stdout() {
    let env = axi_box();
    let out = ok(&axi(&env, &["grant", "view", "g_missing"]), 1);
    assert_eq!(
        out,
        "error: no grant `g_missing`\ncode: grant.not_found\nhelp[1]: list grants with `cy grant list`\n"
    );
    let out = ok(&axi(&env, &["grants", "--bogus"]), 2);
    assert_eq!(
        out,
        "error: \"unknown flag for cy axi grants: --bogus\"\ncode: VALIDATION_ERROR\nhelp[2]: \"cy axi grants [flags]\",Run `cy axi grants --help` for usage\n"
    );
    for (args, message) in [
        (&["nope"][..], "unknown command: nope"),
        (&["--bogus"][..], "unknown flag for cy axi: --bogus"),
        (&["grants", "--state"][..], "flag --state needs a value"),
        (&["grants", "--state", "open"][..], "unknown state open"),
        (
            &["grants", "--limit", "0"][..],
            "--limit needs a positive number",
        ),
        (&["grants", "--full=yes"][..], "flag --full takes no value"),
        (
            &["grants", "extra"][..],
            "unexpected argument for cy axi grants: extra",
        ),
        (
            &["grant", "view"][..],
            "missing argument for cy axi grant view",
        ),
        (&["grant"][..], "missing argument for cy axi grant"),
        (
            &[
                "grant",
                "w1",
                "--repo",
                "a/b",
                "--profile",
                "x",
                "--profile",
                "y",
            ][..],
            "flag --profile given more than once",
        ),
        (&["setup"][..], "missing argument for cy axi setup"),
        (&["setup", "nope"][..], "unknown setup action: nope"),
        (
            &["setup", "hooks", "--agent", "vim"][..],
            "unknown agent vim",
        ),
        (
            &["doctor", "--online"][..],
            "unknown flag for cy axi doctor: --online",
        ),
    ] {
        let out = ok(&axi(&env, args), 2);
        assert!(out.contains(message), "{args:?}: {out}");
        assert!(
            out.contains("\ncode: VALIDATION_ERROR\nhelp[2]: "),
            "{args:?}: {out}"
        );
    }
    // cy's own usage errors keep cy's code and exit 2.
    let out = ok(&axi(&env, &["grant", "w1", "--repo", "not-a-repo"]), 2);
    assert!(out.contains("\ncode: grant.bad_repo\n"), "{out}");
    let out = ok(
        &axi(
            &env,
            &["grant", "w1", "--profile", "nope", "--repo", "acme/app"],
        ),
        2,
    );
    assert!(out.contains("\ncode: grant.unknown_profile\n"), "{out}");
}

#[test]
fn help_is_concise_per_command() {
    let env = axi_box();
    let out = ok(&axi(&env, &["--help"]), 0);
    assert!(
        out.starts_with("usage: cy axi [command] [args] [flags]\ncommands[8]:\n"),
        "{out}"
    );
    for command in [
        "grants", "grant", "request", "whoami", "secrets", "doctor", "setup",
    ] {
        let out = ok(&axi(&env, &[command, "--help"]), 0);
        assert!(
            out.starts_with(&format!("usage: cy axi {command}")),
            "{out}"
        );
        assert!(out.lines().count() <= 18, "{command}: {out}");
    }
    let out = ok(&axi(&env, &["grant", "view", "--help"]), 0);
    assert!(out.starts_with("usage: cy axi grant"), "{out}");
}

#[test]
fn whoami_and_doctor_aggregate() {
    let env = axi_box();
    let out = ok(&axi(&env, &["whoami"]), 0);
    assert!(
        out.starts_with("role: orchestrator\nbox: mac\nmode: user\napp: dev-mac\n"),
        "{out}"
    );
    assert!(out.contains("accounts[2]: acme,other\n"), "{out}");
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let out = ok(&axi_with(&env, &["whoami"], &env.workspace_env(&g)), 0);
    assert!(
        out.starts_with(&format!("role: job\ngrant: {g}\n")),
        "{out}"
    );
    let out = ok(&axi(&env, &["doctor", "--offline"]), 0);
    assert!(out.starts_with("healthy: true\nseparation: "), "{out}");
    assert!(out.contains("\nproblems: 0 problems\n"), "{out}");
    assert!(field(&out, "plugins").unwrap().contains("active"), "{out}");
}

#[test]
fn secrets_lists_names_only() {
    let env = secret_fixture::Env::new();
    env.owner(
        &[
            "box",
            "add",
            "mac",
            "--recipient",
            &env.mac,
            "--file",
            "agent",
        ],
        None,
    );
    env.set("agent", "bedesten", secret_fixture::PLANTED);
    env.set("agent", "hetzner-read", "hetzner-value-2");
    env.publish("add agent secrets");
    install(&env.config_dir(), env.cy());
    configure_cy(&env.config_dir());
    let pwd = env.work().join(".cylinder");
    let run = |args: &[&str]| {
        let out = env
            .cy()
            .env("PWD", &pwd)
            .current_dir(&pwd)
            .arg("axi")
            .args(args)
            .output()
            .unwrap();
        let (o, e) = (text(&out.stdout), text(&out.stderr));
        for value in [secret_fixture::PLANTED, "hetzner-value-2"] {
            assert!(
                !o.contains(value) && !e.contains(value),
                "value printed: {o}{e}"
            );
        }
        out
    };
    let out = ok(&run(&["secrets"]), 0);
    assert!(
        out.starts_with("project: acme/app\ncount: 2 keys in 1 file\n"),
        "{out}"
    );
    assert!(
        out.contains("secrets[2]{file,key}:\n  agent,bedesten\n  agent,hetzner-read\n"),
        "{out}"
    );
    assert!(
        out.contains("files[1]{file,boxes,manifest}:\n  agent,mac,"),
        "{out}"
    );
    // The home view in the checkout carries the counts.
    let out = ok(&run(&[]), 0);
    assert!(
        out.contains("\nproject: acme/app\nsecrets: 2 keys in 1 file\n"),
        "{out}"
    );
    // An explicit directory without a project: cy's error, structured.
    let out = ok(&run(&["secrets", "--repo-dir", "/"]), 1);
    assert!(out.starts_with("error: "), "{out}");
}

fn settings(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn managed(v: &Value) -> Vec<Value> {
    v["hooks"]["SessionStart"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["hooks"].as_array().unwrap().clone())
        .filter(|h| h["command"].as_str().unwrap_or("").ends_with(" axi"))
        .collect()
}

#[test]
fn setup_hooks_keeps_other_hooks_and_is_idempotent() {
    let env = axi_box();
    let claude = env.home.join(".claude/settings.json");
    let codex = env.home.join(".codex");
    std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(
        &claude,
        r#"{"model":"x","hooks":{"SessionStart":[{"matcher":"*","hooks":[{"type":"command","command":"other-axi"}]}],"Stop":[{"hooks":[{"type":"command","command":"bye"}]}]}}"#,
    )
    .unwrap();
    std::fs::write(
        codex.join("config.toml"),
        "model = \"m\"\n\n[features]\nother = true\n\n[tools]\nx = 1\n",
    )
    .unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--yes"]), 0);
    assert!(
        out.starts_with("hooks[3]{agent,status,path}:\n  claude-code,installed,"),
        "{out}"
    );
    assert!(out.contains("\n  codex,installed,"), "{out}");
    assert!(out.contains("\n  opencode,skipped,"), "{out}");
    assert!(out.contains("\ncommand: cy axi\n"), "{out}");
    let v = settings(&claude);
    assert_eq!(v["model"], "x");
    assert_eq!(v["hooks"]["Stop"][0]["hooks"][0]["command"], "bye");
    assert_eq!(
        v["hooks"]["SessionStart"][0]["hooks"][0]["command"],
        "other-axi"
    );
    assert_eq!(
        managed(&v),
        vec![serde_json::json!({"type": "command", "command": "cy axi", "timeout": 10})]
    );
    assert_eq!(managed(&settings(&codex.join("hooks.json"))).len(), 1);
    assert_eq!(
        std::fs::read_to_string(codex.join("config.toml")).unwrap(),
        "model = \"m\"\n\n[features]\nother = true\n\nhooks = true\n[tools]\nx = 1\n"
    );
    // Again: nothing changes.
    let before = std::fs::read_to_string(&claude).unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--yes"]), 0);
    assert!(
        out.contains("claude-code,unchanged,") && out.contains("codex,unchanged,"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), before);
    // A stale entry (old path, other timeout) is repaired in place.
    std::fs::write(
        &claude,
        before
            .replace("\"cy axi\"", "\"'/old/nix store/bin/cy' axi\"")
            .replace("\"timeout\": 10", "\"timeout\": 3"),
    )
    .unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "claude"]), 0);
    assert!(
        out.starts_with("hooks[1]{agent,status,path}:\n  claude-code,updated,"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), before);
    // A symlinked file (a home-manager link) is left alone and the command reported.
    let elsewhere = env.home.join("managed.json");
    std::fs::write(&elsewhere, "{}").unwrap();
    std::fs::remove_file(&claude).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &claude).unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "claude"]), 0);
    assert!(out.contains("claude-code,skipped,"), "{out}");
    assert!(
        out.contains("is a symlink; add a SessionStart hook running `cy axi`"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "{}");
    // Settings that are not JSON are never overwritten.
    std::fs::remove_file(&claude).unwrap();
    std::fs::write(&claude, "{ not json").unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "claude"]), 0);
    assert!(
        out.contains("claude-code,skipped,") && out.contains("is not valid settings"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), "{ not json");
}

#[test]
fn setup_hooks_skips_agents_that_are_not_there() {
    let env = axi_box();
    let out = ok(&axi(&env, &["setup", "hooks", "--yes"]), 0);
    assert!(
        out.contains("  claude-code,skipped,")
            && out.contains("  codex,skipped,")
            && out.contains("  opencode,skipped,"),
        "{out}"
    );
    assert!(
        out.contains("~/.config/opencode not found; run `cy axi setup hooks --agent opencode`"),
        "{out}"
    );
    assert!(
        out.contains("run `cy axi setup hooks --agent claude` to install anyway"),
        "{out}"
    );
    assert!(!env.home.join(".claude").exists() && !env.home.join(".codex").exists());
    // Named explicitly, it is installed, and a new settings file is private.
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "codex"]), 0);
    assert!(out.contains("  codex,installed,"), "{out}");
    let mode = std::fs::metadata(env.home.join(".codex/hooks.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        std::fs::read_to_string(env.home.join(".codex/config.toml")).unwrap(),
        "[features]\nhooks = true\n"
    );
}

#[test]
fn setup_skill_matches_shipped_skill() {
    let env = axi_box();
    let dir = env.home.join("skills");
    let out = ok(
        &axi(&env, &["setup", "skill", "--dir", dir.to_str().unwrap()]),
        0,
    );
    assert!(
        out.starts_with("skill:\n  name: cy-axi\n  status: installed\n"),
        "{out}"
    );
    let shipped = std::fs::read_to_string(plugin_src().join("skills/cy-axi/SKILL.md")).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("cy-axi/SKILL.md")).unwrap(),
        shipped
    );
    assert_eq!(
        std::fs::read_to_string(plugin_dir().join("skills/cy-axi/SKILL.md")).unwrap(),
        shipped
    );
    assert!(shipped.starts_with("---\nname: cy-axi\ndescription: "));
    let out = ok(
        &axi(&env, &["setup", "skill", "--dir", dir.to_str().unwrap()]),
        0,
    );
    assert!(out.contains("  status: unchanged\n"), "{out}");
    // Default: ~/.claude/skills.
    ok(&axi(&env, &["setup", "skill"]), 0);
    assert!(env.home.join(".claude/skills/cy-axi/SKILL.md").exists());
}

/// The `OpenCode` plugin file under the test home.
fn opencode_file(env: &Env) -> PathBuf {
    env.home.join(".config/opencode/plugins/cy-axi.js")
}

#[test]
fn setup_hooks_installs_the_opencode_plugin() {
    let env = axi_box();
    std::fs::create_dir_all(env.home.join(".config/opencode")).unwrap();
    let file = opencode_file(&env);
    let out = ok(&axi(&env, &["setup", "hooks", "--yes"]), 0);
    assert!(
        out.contains("\n  opencode,installed,~/.config/opencode/plugins/cy-axi.js\n"),
        "{out}"
    );
    assert!(out.contains("  claude-code,skipped,"), "{out}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\nconst PROGRAM = \"cy\"\n"), "{text}");
    assert!(text.contains("Written by `cy axi setup hooks`"), "{text}");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Again: unchanged. A plugin of the user's own under that name is never overwritten.
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "opencode"]), 0);
    assert!(out.contains("opencode,unchanged,"), "{out}");
    std::fs::write(&file, "export default {}\n").unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "opencode"]), 0);
    assert!(
        out.contains("opencode,skipped,") && out.contains("was not written by cy axi"),
        "{out}"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "export default {}\n"
    );
    // An older copy of ours (another cy path) is repaired in place.
    std::fs::write(&file, text.replace("\"cy\"", "\"/old/bin/cy\"")).unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "opencode"]), 0);
    assert!(out.contains("opencode,updated,"), "{out}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    // A symlinked file is left alone.
    let elsewhere = env.home.join("managed.js");
    std::fs::write(&elsewhere, "// mine\n").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
    let out = ok(&axi(&env, &["setup", "hooks", "--agent", "opencode"]), 0);
    assert!(
        out.contains("opencode,skipped,")
            && out.contains("is a symlink; add an OpenCode plugin running `cy axi`"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "// mine\n");
}

#[test]
fn setup_hooks_follows_xdg_config_home_for_opencode() {
    let env = axi_box();
    let xdg = env.home.join("xdg");
    let vars = [("XDG_CONFIG_HOME".to_owned(), xdg.display().to_string())];
    let out = ok(
        &axi_with(&env, &["setup", "hooks", "--agent", "opencode"], &vars),
        0,
    );
    assert!(
        out.starts_with(
            "hooks[1]{agent,status,path}:\n  opencode,installed,~/xdg/opencode/plugins/cy-axi.js\n"
        ),
        "{out}"
    );
    assert!(xdg.join("opencode/plugins/cy-axi.js").is_file());
    assert!(!env.home.join(".config").exists());
}

/// Loads the generated `OpenCode` plugin under Bun (`OpenCode`'s runtime) against a fake `cy` and
/// drives both plugin APIs: v2's `context` hook and v1's `experimental.chat.system.transform`.
#[test]
fn the_opencode_plugin_adds_the_home_view_once_per_session() {
    let env = axi_box();
    ok(&axi(&env, &["setup", "hooks", "--agent", "opencode"]), 0);
    let fake = env.home.join("fake-bin");
    std::fs::create_dir_all(&fake).unwrap();
    let log = env.home.join("calls.log");
    let cy = fake.join("cy");
    std::fs::write(
        &cy,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nprintf 'bin: ~/cy\\nhelp[1]: x\\n'\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cy, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = env.home.join("drive.mjs");
    std::fs::write(
        &script,
        "const plugin = (await import(process.argv[2])).default\n\
         let hook\n\
         await plugin.setup({ session: { hook: async (name, cb) => { if (name === 'context') hook = cb } } })\n\
         const first = { sessionID: 's1', system: [] }\n\
         const again = { sessionID: 's1', system: [] }\n\
         await hook(first)\n\
         await hook(again)\n\
         const v1 = await plugin.server()\n\
         const output = { system: [] }\n\
         await v1['experimental.chat.system.transform']({ sessionID: 's2' }, output)\n\
         console.log(JSON.stringify({ id: plugin.id, first: first.system, again: again.system, v1: output.system }))\n",
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        fake.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = std::process::Command::new("bun")
        .arg(&script)
        .arg(opencode_file(&env))
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let view = serde_json::json!({"type": "text", "text": "bin: ~/cy\nhelp[1]: x"});
    assert_eq!(v["id"], "cy-axi");
    assert_eq!(v["first"], serde_json::json!([view]));
    assert_eq!(v["again"], serde_json::json!([view]));
    assert_eq!(v["v1"], serde_json::json!(["bin: ~/cy\nhelp[1]: x"]));
    // Once per session: s1 and s2.
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "axi\naxi\n");
}

#[test]
fn the_bundle_is_an_installable_plugin_without_python() {
    let dir = plugin_dir();
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(
        files,
        ["LICENSE-toon", "cy-axi", "cylinder-plugin.toml", "skills"]
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("cylinder-plugin.toml")).unwrap(),
        std::fs::read_to_string(plugin_src().join("cylinder-plugin.toml")).unwrap()
    );
    assert!(
        std::fs::read_to_string(dir.join("LICENSE-toon"))
            .unwrap()
            .contains("Copyright (c) 2025-PRESENT Johann Schopplich")
    );
}
